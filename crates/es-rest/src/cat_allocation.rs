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

/// DiscoveryNodeRole.canContainData
pub(crate) fn is_data_role(role: &str) -> bool {
    matches!(role, "data" | "data_content" | "data_hot" | "data_warm" | "data_cold" | "data_frozen" | "index" | "search")
}

/// A data node's figures: the copies the routing table assigns to it
/// (`assigned`, the count RestAllocationAction makes), those
/// NodeAllocationStatsAndWeightsCalculator counts (`shards`: less the
/// copies relocating away), and the sum of their ClusterInfo shard sizes.
#[derive(Debug, Clone)]
pub(crate) struct NodeFigures {
    pub node_id: String,
    pub assigned: i32,
    pub shards: i32,
    pub disk_bytes: i64,
}

/// The routing table's figures: per data node (this one, then those that
/// joined it), and the copies assigned to no node.
pub(crate) struct AllocationFigures {
    pub nodes: Vec<NodeFigures>,
    pub unassigned: i32,
}

impl AllocationFigures {
    pub(crate) fn of(&self, node_id: &str) -> Option<&NodeFigures> {
        self.nodes.iter().find(|n| n.node_id == node_id)
    }
}

/// AllocationStatsService over the routing table. A copy's size is its
/// ClusterInfo shard size, keyed by shard and whether the copy is the
/// primary (a replica's is that of one of the shard's replicas): the
/// store sizes of the copies, here and on the joined nodes, at the
/// request.
pub(crate) fn allocation_figures(node: &Node) -> Result<AllocationFigures, EsException> {
    let indices = node.indices_service()?;
    if let Some(name) = indices.foreign().keys().next() {
        return Err(EsException::not_supported(format!(
            "statistics of index [{name}], served read-only from its directory, are not supported yet"
        )));
    }
    let store_flags = CommonStatsFlags::from_flags(&[Flag::Store]);
    // InternalClusterInfoService.buildShardLevelInfo: each copy's store
    // size, by index uuid, shard and primary
    let mut sizes: Vec<((String, u32, bool), i64)> = Vec::new();
    let mut names = Vec::new();
    for svc in indices.all() {
        names.push(svc.name().to_string());
        for (id, stats) in svc.shard_stats(&store_flags)? {
            let size = stats.common_stats.store.as_ref().map_or(0, |s| s.size_in_bytes);
            sizes.push(((svc.uuid().to_string(), id, stats.shard_routing.primary), size));
        }
    }
    let (remote, _) = crate::indices_stats::remote_shard_stats(
        node,
        &names,
        &names,
        crate::indices_options::IndicesOptions::LENIENT_EXPAND_OPEN_CLOSED_HIDDEN,
        &store_flags,
    )?;
    for (uuid, id, stats) in remote {
        let size = stats.common_stats.store.as_ref().map_or(0, |s| s.size_in_bytes);
        sizes.push(((uuid, id, stats.shard_routing.primary), size));
    }
    // ClusterInfo.getShardSize(shardId, primary, 0)
    let size_of = |uuid: &str, shard: u32, primary: bool| {
        sizes.iter().rev().find(|((u, s, p), _)| u == uuid && *s == shard && *p == primary).map_or(0, |(_, size)| *size)
    };

    // the routing nodes: the data nodes
    let mut figures = AllocationFigures { nodes: Vec::new(), unassigned: 0 };
    let blank = |id: &str| NodeFigures { node_id: id.to_string(), assigned: 0, shards: 0, disk_bytes: 0 };
    if node.local.roles.iter().any(|r| is_data_role(r)) {
        figures.nodes.push(blank(&node.local.id));
    }
    for (n, _) in crate::node_fanout::followers(node) {
        if n.roles.iter().any(|r| is_data_role(r)) {
            figures.nodes.push(blank(&n.id));
        }
    }
    for table in crate::cluster_state::wire_routing_tables(node)? {
        for (shard, copies) in table.shards.iter().enumerate() {
            for copy in copies {
                let Some(id) = copy.current_node_id.as_deref() else {
                    figures.unassigned += 1;
                    continue;
                };
                let Some(n) = figures.nodes.iter_mut().find(|n| n.node_id == id) else { continue };
                n.assigned += 1;
                // a copy relocating away counts on the node recovering it
                if copy.relocating_node_id.is_some() && copy.state == es_transport::routing_table::ShardState::Relocating {
                    continue;
                }
                n.shards += 1;
                n.disk_bytes += size_of(&table.index.uuid, shard as u32, copy.primary);
            }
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
        let figures = allocation_figures(node)?;

        let local = &node.local;
        let mut table = allocation_table(req);
        // NodesStatsRequest(nodes) with fs, allocations and the store
        // statistics: this node, then the selected nodes that joined it
        let followers = crate::node_fanout::followers(node);
        let others: Vec<_> = followers.iter().map(|(n, _)| n.clone()).collect();
        let (selected, others_selected) = crate::nodes_info::resolve_cluster_nodes(local, &others, &nodes)?;
        let row = |table: &mut Table, id: &str, fs: (i64, i64), store: i64, host: &str, ip: &str, name: &str, roles: String| {
            let (total, avail) = fs;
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
            let stats = figures.of(id);
            table.start_row();
            table.add_cell(stats.map_or(0, |s| s.assigned));
            // NodeAllocationStats: absent for a node that is no data node
            table.add_cell(stats.map_or(Value::Null, |_| Value::Int(0)));
            table.add_cell(stats.map_or(Value::Null, |_| Value::from(0.0f64)));
            table.add_cell(stats.map_or(Value::Null, |s| Value::Bytes(s.disk_bytes)));
            table.add_cell(Value::Bytes(store));
            table.add_cell(if used < 0 { Value::Null } else { Value::Bytes(used) });
            table.add_cell(if avail < 0 { Value::Null } else { Value::Bytes(avail) });
            table.add_cell(if total < 0 { Value::Null } else { Value::Bytes(total) });
            table.add_cell(if disk_percent < 0 { Value::Null } else { Value::Int(disk_percent) });
            table.add_cell(host);
            table.add_cell(ip);
            table.add_cell(name);
            table.add_cell(roles);
            table.end_row();
        };
        if selected {
            let fs = crate::fs_probe::fs_info(indices.data_path()).map_or((-1, -1), |f| (f.total, f.available));
            let store_flags = CommonStatsFlags::from_flags(&[Flag::Store]);
            let store = indices.node_indices_stats(&store_flags)?.stats.store.as_ref().map_or(0, |s| s.size_in_bytes);
            row(&mut table, &local.id, fs, store, &local.host_name, &local.host_address, &local.name, role_abbreviations(&local.roles));
        }
        let targets: Vec<_> = followers.into_iter().zip(others_selected).filter(|(_, s)| *s).map(|(f, _)| f).collect();
        if !targets.is_empty() {
            let request = es_transport::node_stats::NodeStatsRequest {
                flags: CommonStatsFlags::from_flags(&[Flag::Store]),
                metrics: vec!["fs", "allocations"],
                include_shards_stats: false,
            };
            let mut out = es_codec::stream::StreamOut::new();
            request.write(&mut out);
            let body = out.into_bytes();
            let timeout = crate::node_fanout::timeout_of(None);
            let replies = crate::node_fanout::send_to_nodes(&targets, es_transport::node_stats::NODE_ACTION_NAME, &body, timeout);
            for ((n, connection), reply) in targets.iter().zip(replies) {
                // a node that failed is left out of the table
                let Ok(bytes) = reply else { continue };
                let answer = es_transport::node_stats_answer::NodeStatsAnswer::read(&bytes, connection.version())
                    .map_err(|e| crate::node_fanout::unreadable(&n.id, "node statistics", e))?;
                let fs = answer.fs.as_ref().map(crate::nodes_stats::fs_total).map_or((-1, -1), |t| (t.total, t.available));
                let indices_stats = answer.indices.as_ref().map(|i| crate::nodes_stats::joined_indices(&n.id, i)).transpose()?;
                let store = indices_stats.as_ref().and_then(|i| i.stats.store.as_ref()).map_or(0, |s| s.size_in_bytes);
                let roles: Vec<&str> = n.roles.iter().map(String::as_str).collect();
                row(&mut table, &n.id, fs, store, &n.host_name, &n.host_address, &n.name, role_abbreviations(&roles));
            }
        }
        if figures.unassigned > 0 {
            table.start_row();
            table.add_cell(figures.unassigned);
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
