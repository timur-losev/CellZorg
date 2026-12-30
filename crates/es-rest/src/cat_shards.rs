// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/cat/RestShardsAction.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Also: cluster/routing/RoutingTable.java (allShards), cluster/routing/ShardRoutingState.java,
//   cluster/routing/RecoverySource.java (Type), cluster/routing/UnassignedInfo.java (details),
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java (the stats of copies on other nodes).
//
// GET /_cat/shards[/{index}]: a row per shard copy of the routing table,
// with its node, why it is unassigned, and its statistics.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::stats::{CommonStatsFlags, ShardStats};
use es_transport::routing_table::{RecoverySource, ShardState};

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::cat_indices::{long, stat_cell};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED_HIDDEN (strictExpandHidden())
pub(crate) const STRICT_EXPAND_HIDDEN: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: true,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: true,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// getTableWithHeader: name and attributes of each column (the
/// compatible API's sync_id column is not: this node refuses version 8
/// requests)
const HEADERS: &[(&str, &str)] = &[
    ("index", "default:true;alias:i,idx;desc:index name"),
    ("shard", "default:true;alias:s,sh;desc:shard name"),
    ("prirep", "alias:p,pr,primaryOrReplica;default:true;desc:primary or replica"),
    ("state", "default:true;alias:st;desc:shard state"),
    ("docs", "alias:d,dc;text-align:right;desc:number of docs in shard"),
    ("store", "alias:sto;text-align:right;desc:store size of shard (how much disk it uses)"),
    ("dataset", "text-align:right;desc:total size of dataset"),
    ("ip", "default:true;desc:ip of node where it lives"),
    ("id", "default:false;desc:unique id of node where it lives"),
    ("node", "default:true;alias:n;desc:name of node where it lives"),
    ("unassigned.reason", "alias:ur;default:false;desc:reason shard became unassigned"),
    ("unassigned.at", "alias:ua;default:false;desc:time shard became unassigned (UTC)"),
    ("unassigned.for", "alias:uf;default:false;text-align:right;desc:time has been unassigned"),
    ("unassigned.details", "alias:ud;default:false;desc:additional details as to why the shard became unassigned"),
    ("recoverysource.type", "alias:rs;default:false;desc:recovery source type"),
    ("completion.size", "alias:cs,completionSize;default:false;text-align:right;desc:size of completion"),
    ("fielddata.memory_size", "alias:fm,fielddataMemory;default:false;text-align:right;desc:used fielddata cache"),
    ("fielddata.evictions", "alias:fe,fielddataEvictions;default:false;text-align:right;desc:fielddata evictions"),
    ("query_cache.memory_size", "alias:qcm,queryCacheMemory;default:false;text-align:right;desc:used query cache"),
    ("query_cache.evictions", "alias:qce,queryCacheEvictions;default:false;text-align:right;desc:query cache evictions"),
    ("flush.total", "alias:ft,flushTotal;default:false;text-align:right;desc:number of flushes"),
    ("flush.total_time", "alias:ftt,flushTotalTime;default:false;text-align:right;desc:time spent in flush"),
    ("get.current", "alias:gc,getCurrent;default:false;text-align:right;desc:number of current get ops"),
    ("get.time", "alias:gti,getTime;default:false;text-align:right;desc:time spent in get"),
    ("get.total", "alias:gto,getTotal;default:false;text-align:right;desc:number of get ops"),
    ("get.exists_time", "alias:geti,getExistsTime;default:false;text-align:right;desc:time spent in successful gets"),
    ("get.exists_total", "alias:geto,getExistsTotal;default:false;text-align:right;desc:number of successful gets"),
    ("get.missing_time", "alias:gmti,getMissingTime;default:false;text-align:right;desc:time spent in failed gets"),
    ("get.missing_total", "alias:gmto,getMissingTotal;default:false;text-align:right;desc:number of failed gets"),
    ("indexing.delete_current", "alias:idc,indexingDeleteCurrent;default:false;text-align:right;desc:number of current deletions"),
    ("indexing.delete_time", "alias:idti,indexingDeleteTime;default:false;text-align:right;desc:time spent in deletions"),
    ("indexing.delete_total", "alias:idto,indexingDeleteTotal;default:false;text-align:right;desc:number of delete ops"),
    ("indexing.index_current", "alias:iic,indexingIndexCurrent;default:false;text-align:right;desc:number of current indexing ops"),
    ("indexing.index_time", "alias:iiti,indexingIndexTime;default:false;text-align:right;desc:time spent in indexing"),
    ("indexing.index_total", "alias:iito,indexingIndexTotal;default:false;text-align:right;desc:number of indexing ops"),
    ("indexing.index_failed", "alias:iif,indexingIndexFailed;default:false;text-align:right;desc:number of failed indexing ops"),
    ("indexing.index_failed_due_to_version_conflict", "alias:iifvc,indexingIndexFailedDueToVersionConflict;default:false;text-align:right;desc:number of failed indexing ops due to version conflict"),
    ("merges.current", "alias:mc,mergesCurrent;default:false;text-align:right;desc:number of current merges"),
    ("merges.current_docs", "alias:mcd,mergesCurrentDocs;default:false;text-align:right;desc:number of current merging docs"),
    ("merges.current_size", "alias:mcs,mergesCurrentSize;default:false;text-align:right;desc:size of current merges"),
    ("merges.total", "alias:mt,mergesTotal;default:false;text-align:right;desc:number of completed merge ops"),
    ("merges.total_docs", "alias:mtd,mergesTotalDocs;default:false;text-align:right;desc:docs merged"),
    ("merges.total_size", "alias:mts,mergesTotalSize;default:false;text-align:right;desc:size merged"),
    ("merges.total_time", "alias:mtt,mergesTotalTime;default:false;text-align:right;desc:time spent in merges"),
    ("refresh.total", "alias:rto,refreshTotal;default:false;text-align:right;desc:total refreshes"),
    ("refresh.time", "alias:rti,refreshTime;default:false;text-align:right;desc:time spent in refreshes"),
    ("refresh.external_total", "alias:rto,refreshTotal;default:false;text-align:right;desc:total external refreshes"),
    ("refresh.external_time", "alias:rti,refreshTime;default:false;text-align:right;desc:time spent in external refreshes"),
    ("refresh.listeners", "alias:rli,refreshListeners;default:false;text-align:right;desc:number of pending refresh listeners"),
    ("search.fetch_current", "alias:sfc,searchFetchCurrent;default:false;text-align:right;desc:current fetch phase ops"),
    ("search.fetch_time", "alias:sfti,searchFetchTime;default:false;text-align:right;desc:time spent in fetch phase"),
    ("search.fetch_total", "alias:sfto,searchFetchTotal;default:false;text-align:right;desc:total fetch ops"),
    ("search.open_contexts", "alias:so,searchOpenContexts;default:false;text-align:right;desc:open search contexts"),
    ("search.query_current", "alias:sqc,searchQueryCurrent;default:false;text-align:right;desc:current query phase ops"),
    ("search.query_time", "alias:sqti,searchQueryTime;default:false;text-align:right;desc:time spent in query phase"),
    ("search.query_total", "alias:sqto,searchQueryTotal;default:false;text-align:right;desc:total query phase ops"),
    ("search.scroll_current", "alias:scc,searchScrollCurrent;default:false;text-align:right;desc:open scroll contexts"),
    ("search.scroll_time", "alias:scti,searchScrollTime;default:false;text-align:right;desc:time scroll contexts held open"),
    ("search.scroll_total", "alias:scto,searchScrollTotal;default:false;text-align:right;desc:completed scroll contexts"),
    ("segments.count", "alias:sc,segmentsCount;default:false;text-align:right;desc:number of segments"),
    ("segments.memory", "alias:sm,segmentsMemory;default:false;text-align:right;desc:memory used by segments"),
    ("segments.index_writer_memory", "alias:siwm,segmentsIndexWriterMemory;default:false;text-align:right;desc:memory used by index writer"),
    ("segments.version_map_memory", "alias:svmm,segmentsVersionMapMemory;default:false;text-align:right;desc:memory used by version map"),
    ("segments.fixed_bitset_memory", "alias:sfbm,fixedBitsetMemory;default:false;text-align:right;desc:memory used by fixed bit sets for nested object field types and type filters for types referred in _parent fields"),
    ("seq_no.max", "alias:sqm,maxSeqNo;default:false;text-align:right;desc:max sequence number"),
    ("seq_no.local_checkpoint", "alias:sql,localCheckpoint;default:false;text-align:right;desc:local checkpoint"),
    ("seq_no.global_checkpoint", "alias:sqg,globalCheckpoint;default:false;text-align:right;desc:global checkpoint"),
    ("warmer.current", "alias:wc,warmerCurrent;default:false;text-align:right;desc:current warmer ops"),
    ("warmer.total", "alias:wto,warmerTotal;default:false;text-align:right;desc:total warmer ops"),
    ("warmer.total_time", "alias:wtt,warmerTotalTime;default:false;text-align:right;desc:time spent in warmers"),
    ("path.data", "alias:pd,dataPath;default:false;text-align:right;desc:shard data path"),
    ("path.state", "alias:ps,statsPath;default:false;text-align:right;desc:shard state path"),
    ("bulk.total_operations", "alias:bto,bulkTotalOperations;default:false;text-align:right;desc:number of bulk shard ops"),
    ("bulk.total_time", "alias:btti,bulkTotalTime;default:false;text-align:right;desc:time spend in shard bulk"),
    ("bulk.total_size_in_bytes", "alias:btsi,bulkTotalSizeInBytes;default:false;text-align:right;desc:total size in bytes of shard bulk"),
    ("bulk.avg_time", "alias:bati,bulkAvgTime;default:false;text-align:right;desc:average time spend in shard bulk"),
    ("bulk.avg_size_in_bytes", "alias:basi,bulkAvgSizeInBytes;default:false;text-align:right;desc:avg size in bytes of shard bulk"),
    ("dense_vector.value_count", "alias:dvc,denseVectorCount;default:false;text-align:right;desc:number of indexed dense vectors in shard"),
    ("sparse_vector.value_count", "alias:svc,sparseVectorCount;default:false;text-align:right;desc:number of indexed sparse vectors in shard"),
];

fn table_with_header(req: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    for (name, attrs) in HEADERS {
        // REST API version 8 keeps the sync_id column, before the
        // unassigned ones
        if *name == "unassigned.reason" && req.media.rest_api_version == Some(8) {
            table.add_cell_attr("sync_id", "alias:sync_id;default:false;desc:sync id");
        }
        table.add_cell_attr(*name, attrs);
    }
    table.end_headers();
    table
}

/// RecoverySource.Type, lower-cased
fn recovery_source_type(source: &RecoverySource) -> &'static str {
    match source {
        RecoverySource::EmptyStore => "empty_store",
        RecoverySource::ExistingStore { .. } => "existing_store",
        RecoverySource::Peer => "peer",
        RecoverySource::Snapshot { .. } => "snapshot",
        RecoverySource::LocalShards => "local_shards",
        RecoverySource::ReshardSplit { .. } => "reshard_split",
    }
}

/// ShardRoutingState
fn state(name: &'static str) -> Value {
    let ordinal = match name {
        "UNASSIGNED" => 0,
        "INITIALIZING" => 1,
        "STARTED" => 2,
        _ => 3,
    };
    Value::Enum { name, ordinal }
}

/// RestShardsAction: GET /_cat/shards[/{index}]
pub fn cat_shards(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, table_with_header, |req| {
        let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
        let _master_timeout = req.param_as_time("master_timeout")?;
        req.finish_prepare()?;

        // the indices stats request (strictExpandHidden): its concrete
        // indices, METADATA_READ blocks
        let project = Project::from_node(node)?;
        let mut names = concrete_index_names(&project, STRICT_EXPAND_HIDDEN, true, &expressions)?;
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
        // the routing table's indices: an HPPC map's order in
        // Elasticsearch, name order here (DIVERGENCES D-0042)
        names.sort();
        names.dedup();

        let indices = node.indices_service()?;
        // the routing table, and the nodes it names: this one and those
        // that joined it (their address and name)
        let routing = crate::cluster_state::wire_routing_tables(node)?;
        let followers = crate::node_fanout::followers(node);
        let node_of = |id: &str| -> Option<(String, String)> {
            if id == node.local.id {
                return Some((node.local.host_address.clone(), node.local.name.clone()));
            }
            followers.iter().find(|(n, _)| n.id == id).map(|(n, _)| (n.host_address.clone(), n.name.clone()))
        };
        // the indices stats response: the copies on this node, then those
        // on the nodes that joined it, by index uuid, shard and node
        let mut stats: Vec<(String, u32, ShardStats)> = Vec::new();
        for name in &names {
            let Some(svc) = indices.get(name) else {
                return Err(EsException::not_supported(format!(
                    "statistics of index [{name}], served read-only from its directory, are not supported yet"
                )));
            };
            stats.extend(svc.shard_stats(&CommonStatsFlags::all())?.into_iter().map(|(s, st)| (svc.uuid().to_string(), s, st)));
        }
        let (remote, _) = crate::indices_stats::remote_shard_stats(node, &names, &expressions, STRICT_EXPAND_HIDDEN, &CommonStatsFlags::all())?;
        stats.extend(remote);

        let mut table = table_with_header(req);
        for name in &names {
            let svc = indices.get(name).expect("checked above");
            let Some(table_of_index) = routing.iter().find(|r| r.index.name == *name) else { continue };
            for (shard, copies) in table_of_index.shards.iter().enumerate() {
                let shard = shard as u32;
                // UnassignedInfo.details of the unassigned replicas (their
                // failure included), in the routing table's order
                let mut replica_details = svc.unassigned_replicas_of(shard).into_iter().map(|r| crate::cluster_state::unassigned_details(&r));
                for copy in copies {
                    let on_node = copy.current_node_id.as_deref();
                    let copy_stats = on_node.and_then(|id| {
                        stats
                            .iter()
                            .find(|(uuid, s, st)| {
                                *uuid == table_of_index.index.uuid && *s == shard && st.shard_routing.current_node_id.as_deref() == Some(id)
                            })
                            .map(|(_, _, st)| st)
                    });
                    table.start_row();
                    table.add_cell(name.as_str());
                    table.add_cell(shard as i32);
                    table.add_cell(if copy.primary { "p" } else { "r" });
                    table.add_cell(state(copy.state.name()));
                    let common = copy_stats.map(|c| &c.common_stats);
                    table.add_cell(long(common.and_then(|c| c.docs.as_ref()).map(|d| d.count)));
                    table.add_cell(crate::cat_indices::bytes(common.and_then(|c| c.store.as_ref()).map(|s| s.size_in_bytes)));
                    table.add_cell(crate::cat_indices::bytes(
                        common.and_then(|c| c.store.as_ref()).map(|s| s.total_data_set_size_in_bytes),
                    ));
                    match on_node.and_then(|id| node_of(id).map(|n| (id, n))) {
                        Some((id, (ip, node_name))) => {
                            let mut shown = node_name;
                            if let Some(to) = copy.relocating_node_id.as_deref() {
                                let (to_ip, to_name) = node_of(to).unwrap_or_default();
                                shown.push_str(&format!(" -> {to_ip} {to} {to_name}"));
                            }
                            table.add_cell(ip);
                            table.add_cell(id);
                            table.add_cell(shown);
                        }
                        None => {
                            table.add_cell(Value::Null);
                            table.add_cell(Value::Null);
                            table.add_cell(Value::Null);
                        }
                    }
                    if req.media.rest_api_version == Some(8) {
                        table.add_cell(Value::Null);
                    }
                    match &copy.unassigned_info {
                        Some(info) => {
                            table.add_cell(info.reason);
                            // UnassignedInfo.DATE_TIME_FORMATTER: date_optional_time, UTC
                            table.add_cell(crate::aggs::format_date_millis(info.at_millis));
                            let now = es_index::shard::now_millis();
                            table.add_cell(Value::millis((now - info.at_millis).max(0)));
                            // UnassignedInfo.details: the message, then the
                            // failure (kept by the index's copies)
                            let details = if copy.primary || copy.state != ShardState::Unassigned {
                                info.message.clone()
                            } else {
                                replica_details.next().flatten().or_else(|| info.message.clone())
                            };
                            table.add_cell(Value::opt_str(details.as_deref()));
                        }
                        None => {
                            for _ in 0..4 {
                                table.add_cell(Value::Null);
                            }
                        }
                    }
                    table.add_cell(copy.recovery_source.as_ref().map_or(Value::Null, |s| Value::from(recovery_source_type(s))));
                    for (column, _) in &HEADERS[15..] {
                        let value = match *column {
                            "seq_no.max" => long(copy_stats.and_then(|c| c.seq_no_stats.as_ref()).map(|s| s.max_seq_no)),
                            "seq_no.local_checkpoint" => {
                                long(copy_stats.and_then(|c| c.seq_no_stats.as_ref()).map(|s| s.local_checkpoint))
                            }
                            "seq_no.global_checkpoint" => {
                                long(copy_stats.and_then(|c| c.seq_no_stats.as_ref()).map(|s| s.global_checkpoint))
                            }
                            "path.data" => Value::opt_str(copy_stats.map(|c| c.data_path.as_str())),
                            "path.state" => Value::opt_str(copy_stats.map(|c| c.state_path.as_str())),
                            _ => common.map_or(Value::Null, |c| stat_cell(column, c)),
                        };
                        table.add_cell(value);
                    }
                    table.end_row();
                }
            }
        }
        build_response(&table, req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistic_columns_are_known() {
        assert_eq!(HEADERS[15].0, "completion.size");
        let common = es_index::stats::CommonStats::default();
        for (column, _) in &HEADERS[15..] {
            if !column.starts_with("seq_no.") && !column.starts_with("path.") {
                stat_cell(column, &common);
            }
        }
    }
}
