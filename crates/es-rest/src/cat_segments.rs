// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestSegmentsAction.java
//   action/admin/indices/segments/TransportIndicesSegmentsAction.java (blocks)
//   action/admin/indices/segments/IndicesSegmentResponse.java (getIndices),
//   action/admin/indices/segments/IndexSegments.java (the shards by id),
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java (the copies on other nodes)
//
// GET /_cat/segments[/{index}]: a row per segment of each shard copy.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::cat_shards::STRICT_EXPAND_HIDDEN;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use core_codec_lucene::java_hash::JavaHashSet;

fn table_with_header(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("index", "default:true;alias:i,idx;desc:index name");
    table.add_cell_attr("shard", "default:true;alias:s,sh;desc:shard name");
    table.add_cell_attr("prirep", "alias:p,pr,primaryOrReplica;default:true;desc:primary or replica");
    table.add_cell_attr("ip", "default:true;desc:ip of node where it lives");
    table.add_cell_attr("id", "default:false;desc:unique id of node where it lives");
    table.add_cell_attr("segment", "default:true;alias:seg;desc:segment name");
    table.add_cell_attr("generation", "default:true;alias:g,gen;text-align:right;desc:segment generation");
    table.add_cell_attr("docs.count", "default:true;alias:dc,docsCount;text-align:right;desc:number of docs in segment");
    table.add_cell_attr("docs.deleted", "default:true;alias:dd,docsDeleted;text-align:right;desc:number of deleted docs in segment");
    table.add_cell_attr("size", "default:true;alias:si;text-align:right;desc:segment size in bytes");
    table.add_cell_attr("size.memory", "default:true;alias:sm,sizeMemory;text-align:right;desc:segment memory in bytes");
    table.add_cell_attr("committed", "default:true;alias:ic,isCommitted;desc:is segment committed");
    table.add_cell_attr("searchable", "default:true;alias:is,isSearchable;desc:is segment searched");
    table.add_cell_attr("version", "default:true;alias:v,ver;desc:version");
    table.add_cell_attr("compound", "default:true;alias:ico,isCompound;desc:is segment compound");
    table.end_headers();
    table
}

/// RestSegmentsAction: GET /_cat/segments[/{index}]
pub fn cat_segments(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, table_with_header, |req| {
        let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
        let _master_timeout = req.param_as_time("master_timeout")?;
        // RestUtils.consumeDeprecatedLocalParameter: validated, no effect
        // (and a deprecation warning)
        req.consume_deprecated_local_parameter()?;
        let allow_closed = req.param_as_bool("allow_closed", false)?;
        let defaults = if allow_closed { STRICT_EXPAND_HIDDEN } else { IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED };
        let options = IndicesOptions::from_request(req, defaults)?;
        req.finish_prepare()?;

        // TransportIndicesSegmentsAction: the concrete indices, then
        // METADATA_READ blocks
        let project = Project::from_node(node)?;
        let names = concrete_index_names(&project, options, true, &expressions)?;
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
        // the segments of every answering copy (this node's, then those of
        // the nodes that joined it), without the vector formats
        let collected = crate::indices_segments::collect(node, &names, &expressions, options, false, false)?;
        // getIndices: HashMaps of the index names (each index's shards by
        // id, an Integer-keyed HashMap; each shard's copies in the order
        // they answered)
        let mut by_index = JavaHashSet::new();
        for (name, _, _) in &collected.indices {
            by_index.insert(name);
        }
        let followers = crate::node_fanout::followers(node);
        // DiscoveryNode.getHostAddress of the copy's node
        let host_address = |id: &str| -> Value {
            if id == node.local.id {
                return Value::from(node.local.host_address.as_str());
            }
            followers.iter().find(|(n, _)| n.id == id).map_or(Value::Null, |(n, _)| Value::from(n.host_address.as_str()))
        };
        let mut table = table_with_header(req);
        for name in by_index.iter() {
            let (_, _, copies) = collected.indices.iter().find(|(n, _, _)| n == name).expect("inserted");
            let mut ids: Vec<u32> = copies.iter().map(|c| c.shard).collect();
            ids.sort_unstable();
            ids.dedup();
            for id in ids {
                for copy in copies.iter().filter(|c| c.shard == id) {
                    for segment in &copy.segments {
                        table.start_row();
                        table.add_cell(name);
                        table.add_cell(id as i32);
                        table.add_cell(if copy.primary { "p" } else { "r" });
                        table.add_cell(host_address(&copy.node));
                        table.add_cell(copy.node.as_str());
                        table.add_cell(segment.name.as_str());
                        table.add_cell(Value::Long(segment.generation));
                        table.add_cell(segment.num_docs);
                        table.add_cell(segment.deleted_docs);
                        table.add_cell(Value::Bytes(segment.size_in_bytes));
                        table.add_cell(Value::Long(0));
                        table.add_cell(segment.committed);
                        table.add_cell(segment.search);
                        // org.apache.lucene.util.Version: not Comparable,
                        // so its string sorts
                        table.add_cell(segment.version.clone().map_or(Value::Null, Value::from));
                        table.add_cell(segment.compound.map_or(Value::Null, Value::from));
                        table.end_row();
                    }
                }
            }
        }
        build_response(&table, req)
    })
}
