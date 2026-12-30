// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestAllocationAction.java,
//   cluster/routing/allocation/NodeAllocationStatsAndWeightsCalculator.java (the node's figures),
//   cluster/routing/allocation/NodeAllocationStats.java,
//   cluster/node/DiscoveryNode.java (getRoleAbbreviationString),
//   cluster/node/DiscoveryNodeRole.java (the abbreviations)
//
// GET /_cat/allocation[/{nodes}]: per selected node, the shards it holds,
// the disk its indices use and the disk of its data path; then the
// unassigned shards.
//
// The allocation figures follow NodeAllocationStatsAndWeightsCalculator on
// a single node: every assigned shard is where the desired balance wants
// it (none undesired); no write load forecaster is licensed or installed
// (forecasted write load 0.0); an index carries no forecasted shard size,
// so a shard's forecast is its size. Elasticsearch reads that size from
// its ClusterInfo, the shards' store sizes polled every
// `cluster.info.update.interval` (30s); here it is the store size at the
// request, the figure ClusterInfo holds after its next poll.

use es_index::errors::EsException;
use es_index::indices::IndicesService;
use es_index::stats::{CommonStatsFlags, Flag};

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
/// deprecation warning).
fn consume_deprecated_local(req: &RestRequest) -> Result<(), EsException> {
    req.consume_deprecated_local_parameter()?;
    Ok(())
}

fn allocation_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("shards", "alias:s;text-align:right;desc:number of shards on node");
    table.add_cell_attr(
        "shards.undesired",
        "text-align:right;desc:number of shards that are scheduled to be moved elsewhere in the cluster",
    );
    table.add_cell_attr(
        "write_load.forecast",
        "alias:wlf,writeLoadForecast;text-align:right;desc:sum of index write load forecasts",
    );
    table.add_cell_attr(
        "disk.indices.forecast",
        "alias:dif,diskIndicesForecast;text-align:right;desc:sum of shard size forecasts",
    );
    table.add_cell_attr("disk.indices", "alias:di,diskIndices;text-align:right;desc:disk used by ES indices");
    table.add_cell_attr("disk.used", "alias:du,diskUsed;text-align:right;desc:disk used (total, not just ES)");
    table.add_cell_attr("disk.avail", "alias:da,diskAvail;text-align:right;desc:disk available");
    table.add_cell_attr("disk.total", "alias:dt,diskTotal;text-align:right;desc:total capacity of all volumes");
    table.add_cell_attr("disk.percent", "alias:dp,diskPercent;text-align:right;desc:percent disk used");
    table.add_cell_attr("host", "alias:h;desc:host of node");
    table.add_cell_attr("ip", "desc:ip of node");
    table.add_cell_attr("node", "alias:n;desc:name of node");
    table.add_cell_attr("node.role", "alias:r,role,nodeRole;desc:node roles");
    table.end_headers();
    table
}

/// DiscoveryNodeRole.roleNameAbbreviation
fn role_abbreviation(role: &str) -> &'static str {
    match role {
        "data" => "d",
        "data_content" => "s",
        "data_hot" => "h",
        "data_warm" => "w",
        "data_cold" => "c",
        "data_frozen" => "f",
        "ingest" => "i",
        "master" => "m",
        "voting_only" => "v",
        "remote_cluster_client" => "r",
        "ml" => "l",
        "transform" => "t",
        "index" => "I",
        "search" => "S",
        _ => "-",
    }
}

/// DiscoveryNode.getRoleAbbreviationString: the roles' abbreviations,
/// sorted and joined; "-" for a node without roles.
pub(crate) fn role_abbreviations(roles: &[&str]) -> String {
    if roles.is_empty() {
        return "-".to_string();
    }
    let mut abbreviations: Vec<&str> = roles.iter().map(|r| role_abbreviation(r)).collect();
    abbreviations.sort_unstable();
    abbreviations.concat()
}

/// The routing table's figures on this node: the copies started here
/// (each index's primaries, closed indices included), the replica copies
/// left unassigned, and the store size of the started copies (the
/// ClusterInfo shard sizes NodeAllocationStatsAndWeightsCalculator sums).
pub(crate) struct AllocationFigures {
    pub shards: i32,
    pub unassigned: i32,
    pub store_bytes: i64,
}

pub(crate) fn allocation_figures(indices: &IndicesService) -> Result<AllocationFigures, EsException> {
    if let Some(name) = indices.foreign().keys().next() {
        return Err(EsException::not_supported(format!(
            "statistics of index [{name}], served read-only from its directory, are not supported yet"
        )));
    }
    let store_flags = CommonStatsFlags::from_flags(&[Flag::Store]);
    let mut figures = AllocationFigures { shards: 0, unassigned: 0, store_bytes: 0 };
    for svc in indices.all() {
        // each shard's primary (here unless it is unassigned), and its
        // unassigned replica copies, alike for every shard
        let primaries = svc.number_of_shards() as i32;
        let active = svc.active_primaries() as i32;
        figures.shards += active;
        if svc.has_assigned_replicas() {
            return Err(EsException::not_supported(format!(
                "the allocation of index [{}], which has copies on other nodes, is not supported yet",
                svc.name()
            )));
        }
        let unassigned_replicas: usize = (0..svc.number_of_shards()).map(|s| svc.unassigned_replicas_of(s).len()).sum();
        figures.unassigned += primaries - active + unassigned_replicas as i32;
        for (_, stats) in svc.shard_stats(&store_flags)? {
            figures.store_bytes += stats.common_stats.store.as_ref().map_or(0, |s| s.size_in_bytes);
        }
    }
    Ok(figures)
}

/// RestAllocationAction.
pub fn cat_allocation(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, allocation_table, |req| {
        let nodes = split_string_by_comma(&req.param("nodes").unwrap_or_else(|| "data:true".to_string()));
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;

        let indices = node.indices_service()?;
        let AllocationFigures { shards, unassigned, store_bytes } = allocation_figures(indices)?;

        let local = &node.local;
        let mut table = allocation_table(req);
        // NodesStatsRequest(nodes): the selected nodes
        if crate::nodes_info::resolve_nodes(local, &nodes)? {
            let fs = crate::fs_probe::fs_info(indices.data_path());
            let (total, avail) = fs.map_or((-1, -1), |f| (f.total, f.available));
            // if we don't know how much we use (non data nodes), it means 0
            let mut used = 0i64;
            let mut disk_percent = -1i32;
            if total > 0 {
                used = total - avail;
                if used >= 0 && avail >= 0 {
                    // (short) (used * 100 / (used + avail))
                    disk_percent = i32::from((used.wrapping_mul(100) / (used + avail)) as i16);
                }
            }
            table.start_row();
            table.add_cell(shards);
            table.add_cell(0i32);
            table.add_cell(0.0f64);
            table.add_cell(Value::Bytes(store_bytes));
            table.add_cell(Value::Bytes(store_bytes));
            table.add_cell(if used < 0 { Value::Null } else { Value::Bytes(used) });
            table.add_cell(if avail < 0 { Value::Null } else { Value::Bytes(avail) });
            table.add_cell(if total < 0 { Value::Null } else { Value::Bytes(total) });
            table.add_cell(if disk_percent < 0 { Value::Null } else { Value::Int(disk_percent) });
            table.add_cell(local.host_name.as_str());
            table.add_cell(local.host_address.as_str());
            table.add_cell(local.name.as_str());
            table.add_cell(role_abbreviations(&local.roles));
            table.end_row();
        }
        if unassigned > 0 {
            table.start_row();
            table.add_cell(unassigned);
            for _ in 0..10 {
                table.add_cell(Value::Null);
            }
            table.add_cell("UNASSIGNED");
            table.add_cell(Value::Null);
            table.end_row();
        }
        build_response(&table, req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_abbreviate_sorted() {
        assert_eq!(role_abbreviations(&crate::local_node::DEFAULT_ROLES), "cdfhilmrstw");
        assert_eq!(role_abbreviations(&["master", "index", "search"]), "ISm");
        assert_eq!(role_abbreviations(&[]), "-");
    }
}
