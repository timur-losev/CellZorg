// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestSegmentsAction.java
//   action/admin/indices/segments/TransportIndicesSegmentsAction.java (blocks)
//   action/admin/indices/segments/IndicesSegmentResponse.java (getIndices),
//   action/admin/indices/segments/IndexSegments.java (the shards by id)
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
        // (its deprecation warning header is DIVERGENCES D-0006)
        if req.has_param("local") {
            req.param_as_bool("local", false)?;
        }
        let allow_closed = req.param_as_bool("allow_closed", false)?;
        let defaults = if allow_closed { STRICT_EXPAND_HIDDEN } else { IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED };
        let options = IndicesOptions::from_request(req, defaults)?;
        req.finish_prepare()?;

        // TransportIndicesSegmentsAction: the concrete indices, then
        // METADATA_READ blocks
        let project = Project::from_node(node)?;
        let names = concrete_index_names(&project, options, true, &expressions)?;
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
        let indices = node.indices_service()?;
        // getIndices: HashMaps of the index names (each index's shards by
        // id, an Integer-keyed HashMap)
        let mut answered: Vec<(String, Vec<(u32, Vec<es_index::shard_segments::Segment>)>)> = Vec::new();
        for name in &names {
            let Some(svc) = indices.get(name) else {
                return Err(EsException::not_supported(format!(
                    "segments of index [{name}], served read-only from its directory, are not supported yet"
                )));
            };
            let shards = svc.shard_segments()?;
            if !shards.is_empty() {
                answered.push((name.clone(), shards));
            }
        }
        let mut by_index = JavaHashSet::new();
        for (name, _) in &answered {
            by_index.insert(name);
        }
        let local = &node.local;
        let mut table = table_with_header(req);
        for name in by_index.iter() {
            let (_, shards) = answered.iter().find(|(n, _)| n == name).expect("inserted");
            let mut shards: Vec<&(u32, Vec<es_index::shard_segments::Segment>)> = shards.iter().collect();
            shards.sort_by_key(|(id, _)| *id);
            for (id, segments) in shards {
                for segment in segments {
                    table.start_row();
                    table.add_cell(name);
                    table.add_cell(*id as i32);
                    // the started copy on this node is the primary
                    table.add_cell("p");
                    table.add_cell(local.host_address.as_str());
                    table.add_cell(local.id.as_str());
                    table.add_cell(segment.name.as_str());
                    table.add_cell(Value::Long(segment.generation));
                    table.add_cell(segment.num_docs);
                    table.add_cell(segment.deleted_docs);
                    table.add_cell(Value::Bytes(segment.size_in_bytes));
                    table.add_cell(Value::Long(0));
                    table.add_cell(segment.committed);
                    table.add_cell(segment.search);
                    // org.apache.lucene.util.Version: not Comparable, so
                    // its string sorts
                    table.add_cell(segment.version.to_string());
                    table.add_cell(segment.compound);
                    table.end_row();
                }
            }
        }
        build_response(&table, req)
    })
}
