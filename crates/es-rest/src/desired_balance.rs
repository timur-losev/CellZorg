// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/{RestGetDesiredBalanceAction,
//     RestDeleteDesiredBalanceAction}.java,
//   action/admin/cluster/allocation/{TransportGetDesiredBalanceAction,
//     TransportDeleteDesiredBalanceAction, DesiredBalanceResponse}.java,
//   cluster/routing/allocation/allocator/{ClusterBalanceStats,
//     DesiredBalanceStats, BalancedShardsAllocator
//     (collectAndRecordNodeWeightStats)}.java (the weights: balancer.rs),
//   cluster/routing/IndexShardRoutingTable.java (the copies' order),
//   cluster/node/DiscoveryNodeRole.java (canContainData)
//
// GET /_internal/desired_balance: the desired balance the allocator
// computed, how the current routing stands against it, and the cluster
// info it was computed with. DELETE /_internal/desired_balance: start the
// desired balance again from nothing.
//
// The data nodes are this node and the Elasticsearch data nodes that
// joined it. This node's allocator does not compute a desired balance
// (DIVERGENCES D-0140): each copy is desired where it is assigned, the
// unassigned copies are unassigned and ignored, nothing is undesired and
// nothing moves, which is the desired balance Elasticsearch reports once
// its computation converged on a cluster in balance. The computations
// counted are the reroutes this node ran (es-index desired_balance.rs).
//
// The cluster info is read at the request (DIVERGENCES D-0059), and so are
// the node weights the computation records: Elasticsearch's are those of
// the last computation, which saw the cluster info of its time.

use core_codec_lucene::java_hash::{hash_code_order, hash_map_order, JavaHashSet};
use es_index::errors::EsException;
use es_index::indices::ReplicaCopy;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::allocation_explain::{
    add_followers, cluster_info, cluster_info_xcontent, data_nodes, routing_indices, IndexRouting, Limits, Routing,
};
use crate::cat::text;
use crate::http::Response;
use crate::rest::RestRequest;

const TIER_PREFERENCE: &str = "index.routing.allocation.include._tier_preference";

/// DiscoveryNodeRole.canContainData: data and its tiers
fn can_contain_data(role: &str) -> bool {
    role == "data" || role.starts_with("data_")
}

/// NodeBalanceStats of a data node
struct NodeBalance<'a> {
    name: &'a str,
    id: &'a str,
    roles: &'a [String],
    shards: i32,
    forecast_shard_size: i64,
    actual_shard_size: i64,
    node_weight: Option<f64>,
}

/// NodeBalanceStats.createFrom over each routing node with a data role
fn node_balances<'a>(r: &'a Routing<'_>) -> Vec<NodeBalance<'a>> {
    let balancer = r.balancer();
    let weights = balancer.node_weights();
    r.nodes
        .iter()
        .filter(|n| n.roles.iter().any(|role| can_contain_data(role)))
        .map(|n| {
            let mut shards = 0i32;
            let mut actual = 0i64;
            for (index, shard, replica) in r.copies_on(&n.id) {
                shards += 1;
                // ClusterInfo.getShardSize(shardRouting, 0); no forecast
                actual += match replica {
                    None => r.info.primary_size(&index.name, shard),
                    Some(_) => r.info.replica_size(&index.name, shard),
                }
                .unwrap_or(0);
            }
            NodeBalance {
                name: &n.name,
                id: &n.id,
                roles: &n.roles,
                shards,
                forecast_shard_size: actual,
                actual_shard_size: actual,
                node_weight: weights.iter().find(|(id, _)| *id == n.id).map(|(_, w)| *w as f64),
            }
        })
        .collect()
}

/// ClusterBalanceStats.MetricStats.createFrom and toXContent
fn metric_stats(b: &mut XContentBuilder, name: &str, values: impl Iterator<Item = f64>) {
    let (mut total, mut total2, mut min, mut max, mut count) = (0.0f64, 0.0f64, f64::INFINITY, f64::NEG_INFINITY, 0);
    for value in values.filter(|v| !v.is_nan()) {
        total += value;
        total2 += value.powi(2);
        min = min.min(value);
        max = max.max(value);
        count += 1;
    }
    let average = if count == 0 { f64::NAN } else { total / count as f64 };
    let std_dev = if count == 0 { f64::NAN } else { (total2 / count as f64 - average.powi(2)).sqrt() };
    b.start_object(Some(name));
    b.field_f64("total", total);
    b.field_f64("min", min);
    b.field_f64("max", max);
    b.field_f64("average", average);
    b.field_f64("std_dev", std_dev);
    b.end_object();
}

/// ClusterBalanceStats.createFrom and toXContent
fn cluster_balance_stats(b: &mut XContentBuilder, nodes: &[NodeBalance]) {
    b.start_object(Some("cluster_balance_stats"));
    b.field_i64("shard_count", nodes.iter().map(|n| n.shards as i64).sum());
    b.field_i64("undesired_shard_allocation_count", 0);
    // the tiers of a HashMap filled node by node, each node's data roles
    // in their order, copied by Maps.transformValues into a map sized for
    // them
    let mut tiers = JavaHashSet::new();
    for n in nodes {
        for r in n.roles.iter().filter(|r| can_contain_data(r)) {
            tiers.compute_if_absent(r);
        }
    }
    let names: Vec<&str> = tiers.iter().collect();
    let capacity = if names.len() < 2 { names.len() + 1 } else { (names.len() as f64 / 0.75 + 1.0) as usize };
    let mut copy = JavaHashSet::with_capacity(capacity);
    for n in &names {
        copy.insert(n);
    }
    b.start_object(Some("tiers"));
    for tier in copy.iter() {
        let members: Vec<&NodeBalance> = nodes.iter().filter(|n| n.roles.iter().any(|r| r == tier)).collect();
        b.start_object(Some(tier));
        metric_stats(b, "shard_count", members.iter().map(|n| n.shards as f64));
        metric_stats(b, "undesired_shard_allocation_count", members.iter().map(|_| 0.0));
        metric_stats(b, "forecast_write_load", members.iter().map(|_| 0.0));
        metric_stats(b, "forecast_disk_usage", members.iter().map(|n| n.forecast_shard_size as f64));
        metric_stats(b, "actual_disk_usage", members.iter().map(|n| n.actual_shard_size as f64));
        b.end_object();
    }
    b.end_object();
    // a HashMap of the node names
    b.start_object(Some("nodes"));
    let names: Vec<&str> = nodes.iter().map(|n| n.name).collect();
    for i in hash_map_order(&names) {
        let n = &nodes[i];
        b.start_object(Some(n.name));
        b.field_str("node_id", n.id);
        b.start_array("roles");
        for r in n.roles {
            b.value_str(r);
        }
        b.end_array();
        b.field_i64("shard_count", n.shards as i64);
        b.field_i64("undesired_shard_allocation_count", 0);
        b.field_f64("forecast_write_load", 0.0);
        b.human_readable_bytes("forecast_disk_usage_bytes", "forecast_disk_usage", n.forecast_shard_size);
        b.human_readable_bytes("actual_disk_usage_bytes", "actual_disk_usage", n.actual_shard_size);
        match n.node_weight {
            Some(w) => {
                b.field_f64("node_weight", w);
            }
            None => {
                b.field_null("node_weight");
            }
        }
        b.end_object();
    }
    b.end_object();
    b.end_object();
}

/// A copy of a shard as the routing table lists it: its state, whether it
/// is the primary, its node
struct ShardCopy<'a> {
    state: &'static str,
    primary: bool,
    node: Option<&'a str>,
}

/// IndexShardRoutingTable's copies: those on a node, node by node in
/// RoutingNodes' order, then the unassigned ones (the primary first)
fn shard_copies<'a>(r: &'a Routing<'_>, index: &'a IndexRouting, shard: u32) -> Vec<ShardCopy<'a>> {
    let primary_started = index.unassigned_primary(shard).is_none();
    let copies = &index.copies[shard as usize];
    let mut out = Vec::new();
    for n in &r.nodes {
        if n.id == r.local.id && primary_started {
            out.push(ShardCopy { state: "STARTED", primary: true, node: Some(&n.id) });
        } else if let Some(a) = copies.iter().filter_map(ReplicaCopy::assigned).find(|a| a.node_id == n.id) {
            out.push(ShardCopy { state: if a.started { "STARTED" } else { "INITIALIZING" }, primary: false, node: Some(&a.node_id) });
        }
    }
    if !primary_started {
        out.push(ShardCopy { state: "UNASSIGNED", primary: true, node: None });
    }
    out.extend(copies.iter().filter(|c| c.unassigned().is_some()).map(|_| ShardCopy { state: "UNASSIGNED", primary: false, node: None }));
    out
}

/// DesiredBalanceResponse.ShardView.toXContent
fn shard_view(b: &mut XContentBuilder, index: &str, shard: u32, copy: &ShardCopy, tiers: &[String]) {
    b.start_object(None);
    b.field_str("index", index);
    b.field_i64("shard_id", shard as i64);
    b.field_str("state", copy.state);
    b.field_bool("primary", copy.primary);
    b.field_opt_str("node", copy.node);
    // every assigned copy is where its shard wants it
    b.field_bool("node_is_desired", copy.node.is_some());
    b.field_null("relocating_node");
    b.field_null("relocating_node_is_desired");
    b.field_null("forecast_write_load");
    b.field_null("forecast_shard_size_in_bytes");
    b.start_array("tier_preference");
    for t in tiers {
        b.value_str(t);
    }
    b.end_array();
    b.end_object();
}

/// GET /_internal/desired_balance
pub fn get_desired_balance(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    let svc = node.indices_service()?;
    let local = &node.local;
    let nodes = data_nodes(node);
    let mut info = cluster_info(svc, local)?;
    add_followers(node, svc, &mut info, &nodes)?;
    let routing = Routing {
        local,
        indices: routing_indices(svc, &nodes)?,
        nodes,
        enable: svc.cluster_settings().allocation_enable(),
        limits: Limits::of(&svc.cluster_settings()),
        watermarks: node.settings.disk_watermarks,
        info,
        include_yes: false,
        ignore_disable: false,
    };
    let stats = svc.desired_balance_computations();

    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);

    // DesiredBalanceStats.toXContent
    b.start_object(Some("stats"));
    b.field_i64("computation_converged_index", stats.last_converged_index as i64);
    b.field_bool("computation_active", false);
    b.field_i64("computation_submitted", stats.submitted as i64);
    b.field_i64("computation_executed", stats.executed as i64);
    b.field_i64("computation_converged", stats.converged as i64);
    b.field_i64("computation_iterations", stats.iterations as i64);
    b.field_i64("computed_shard_movements", 0);
    b.human_readable_time_millis("computation_time_in_millis", "computation_time", 0);
    b.human_readable_time_millis("reconciliation_time_in_millis", "reconciliation_time", 0);
    b.field_i64("unassigned_shards", stats.unassigned_shards as i64);
    b.field_i64("total_allocations", stats.total_allocations as i64);
    b.field_i64("undesired_allocations", 0);
    // undesiredAllocationsRatio: none undesired
    b.field_f64("undesired_allocations_ratio", 0.0);
    b.end_object();

    cluster_balance_stats(&mut b, &node_balances(&routing));

    // TransportGetDesiredBalanceAction.createRoutingTable: a HashMap of
    // the index names (routing_indices gives that order), each a HashMap
    // of the shard numbers (ascending)
    b.start_object(Some("routing_table"));
    for index in &routing.indices {
        let tiers: Vec<String> = svc
            .get(&index.name)
            .and_then(|i| i.setting_text(TIER_PREFERENCE))
            .filter(|t| !t.is_empty())
            .map(|t| t.split(',').map(str::to_string).collect())
            .unwrap_or_default();
        let shards: Vec<i32> = (0..index.primaries.len() as i32).collect();
        b.start_object(Some(&index.name));
        for i in hash_code_order(&shards) {
            let shard = shards[i] as u32;
            let copies = shard_copies(&routing, index, shard);
            b.start_object(Some(&shard.to_string()));
            b.start_array("current");
            for copy in &copies {
                shard_view(&mut b, &index.name, shard, copy, &tiers);
            }
            b.end_array();
            // ShardAssignmentView: the assigned copies' nodes; the others
            // unassigned and ignored
            let assigned: Vec<&str> = copies.iter().filter_map(|c| c.node).collect();
            let total = 1 + index.replicas as i64;
            let unassigned = total - assigned.len() as i64;
            b.start_object(Some("desired"));
            b.start_array("node_ids");
            for id in &assigned {
                b.value_str(id);
            }
            b.end_array();
            b.field_i64("total", total);
            b.field_i64("unassigned", unassigned);
            b.field_i64("ignored", unassigned);
            b.end_object();
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();

    cluster_info_xcontent(&mut b, &routing.info);
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// DELETE /_internal/desired_balance: TransportDeleteDesiredBalanceAction
/// resets the desired balance and reroutes; EmptyResponseListener answers
/// (plain_text_empty_response): 200, no body.
pub fn delete_desired_balance(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    node.indices_service()?.reset_desired_balance();
    Ok(text(String::new()))
}
