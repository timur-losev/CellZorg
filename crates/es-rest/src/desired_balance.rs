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
//     DesiredBalanceStats, WeightFunction, BalancedShardsAllocator
//     (collectAndRecordNodeWeightStats, getShardDiskUsageInBytes),
//     BalancerSettings (the balance factors' defaults)}.java,
//   cluster/node/DiscoveryNodeRole.java (canContainData)
//
// GET /_internal/desired_balance: the desired balance the allocator
// computed, how the current routing stands against it, and the cluster
// info it was computed with. DELETE /_internal/desired_balance: start the
// desired balance again from nothing.
//
// Over this single node the desired balance is the routing itself: each
// shard wants its copies on this node, which holds the primary; the
// replica copies cannot be assigned anywhere (SameShardAllocationDecider)
// and are ignored. So every current copy is where it is desired, nothing
// is undesired, nothing moves. The computations counted are the reroutes
// this node ran (es-index desired_balance.rs).
//
// The cluster info is read at the request (DIVERGENCES D-0059), and so are
// the node weights the computation records: Elasticsearch's are those of
// the last computation, which saw the cluster info of its time.

use core_codec_lucene::java_hash::{hash_code_order, JavaHashSet};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::allocation_explain::{cluster_info, cluster_info_xcontent, routing_indices, ClusterInfo, IndexRouting};
use crate::cat::text;
use crate::http::Response;
use crate::local_node::LocalNode;
use crate::rest::RestRequest;

const TIER_PREFERENCE: &str = "index.routing.allocation.include._tier_preference";

/// BalancerSettings: cluster.routing.allocation.balance.{shard, index,
/// write_load, disk_usage} defaults (this node takes no other values: the
/// settings are not registered here, so setting them is refused)
const SHARD_BALANCE_FACTOR: f32 = 0.45;
const INDEX_BALANCE_FACTOR: f32 = 0.55;
const WRITE_LOAD_BALANCE_FACTOR: f32 = 10.0;
const DISK_USAGE_BALANCE_FACTOR: f32 = 2e-11;

/// WeightFunction's thetas over the balance factors
struct WeightFunction {
    theta0: f32,
    theta2: f32,
    theta3: f32,
}

impl WeightFunction {
    fn new(shard: f32, index: f32, write_load: f32, disk_usage: f32) -> Self {
        let sum = shard + index + write_load + disk_usage;
        WeightFunction { theta0: shard / sum, theta2: write_load / sum, theta3: disk_usage / sum }
    }

    /// calculateNodeWeight, float arithmetic as Java evaluates it
    fn node_weight(
        &self,
        node_shards: i32,
        avg_shards_per_node: f32,
        node_write_load: f64,
        avg_write_load_per_node: f64,
        disk_usage: f64,
        avg_disk_usage_per_node: f64,
    ) -> f32 {
        let weight_shard = node_shards as f32 - avg_shards_per_node;
        let ingest_load = (node_write_load - avg_write_load_per_node) as f32;
        let disk = (disk_usage - avg_disk_usage_per_node) as f32;
        self.theta0 * weight_shard + self.theta2 * ingest_load + self.theta3 * disk
    }
}

/// WeightFunction.getIndexDiskUsageInBytes: no forecast here (an index
/// metadata carrying one is refused at load), and the replica copies have
/// no size (they are unassigned); an index whose copies are not all known
/// counts the average known copy for each.
fn index_disk_usage(index: &IndexRouting, info: &ClusterInfo) -> i64 {
    let copies = index.primaries.len() as i64 * (1 + index.replicas as i64);
    let mut total = 0i64;
    let mut count = 0i64;
    for shard in 0..index.primaries.len() as u32 {
        if let Some(size) = info.primary_size(&index.name, shard).filter(|s| *s != -1) {
            total += size;
            count += 1;
        }
    }
    if count == copies {
        total
    } else if count == 0 {
        0
    } else {
        (total / count) * copies
    }
}

/// NodeBalanceStats of this node
struct NodeBalance {
    shards: i32,
    forecast_shard_size: i64,
    actual_shard_size: i64,
    node_weight: f64,
}

fn node_balance(indices: &[IndexRouting], info: &ClusterInfo) -> NodeBalance {
    // the copies on this node: every primary
    let mut shards = 0i32;
    let mut actual = 0i64;
    for index in indices {
        for shard in 0..index.primaries.len() as u32 {
            shards += 1;
            // ClusterInfo.getShardSize(shardRouting, 0)
            actual += info.primary_size(&index.name, shard).unwrap_or(0);
        }
    }
    // Metadata.getTotalNumberOfShards over one node
    let total_shards: i64 = indices.iter().map(|i| i.primaries.len() as i64 * (1 + i.replicas as i64)).sum();
    let avg_shards = total_shards as f32 / 1.0;
    // Balancer.getShardDiskUsageInBytes: max(forecast or 0, size or 0)
    let node_disk = actual.max(0);
    let avg_disk = indices.iter().map(|i| index_disk_usage(i, info)).sum::<i64>() as f64 / 1.0;
    let weights = WeightFunction::new(
        SHARD_BALANCE_FACTOR,
        INDEX_BALANCE_FACTOR,
        WRITE_LOAD_BALANCE_FACTOR,
        DISK_USAGE_BALANCE_FACTOR,
    );
    let node_weight = weights.node_weight(shards, avg_shards, 0.0, 0.0, node_disk as f64, avg_disk);
    NodeBalance { shards, forecast_shard_size: actual, actual_shard_size: actual, node_weight: node_weight as f64 }
}

/// ClusterBalanceStats.MetricStats.toXContent over one node's value
fn metric_stats(b: &mut XContentBuilder, name: &str, value: f64) {
    let (mut total, mut total2, mut min, mut max, mut count) = (0.0f64, 0.0f64, f64::INFINITY, f64::NEG_INFINITY, 0);
    if !value.is_nan() {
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

/// ClusterBalanceStats.toXContent
fn cluster_balance_stats(b: &mut XContentBuilder, local: &LocalNode, node: &NodeBalance) {
    let mut roles: Vec<&str> = local.roles.to_vec();
    roles.sort_unstable();
    // DiscoveryNodeRole.canContainData: data and its tiers
    let data_roles: Vec<&str> = roles.iter().copied().filter(|r| *r == "data" || r.starts_with("data_")).collect();
    let has_data = !data_roles.is_empty();
    b.start_object(Some("cluster_balance_stats"));
    b.field_i64("shard_count", if has_data { node.shards as i64 } else { 0 });
    b.field_i64("undesired_shard_allocation_count", 0);
    // the tiers of a HashMap filled in role order, copied by
    // Maps.transformValues into a map sized for them
    let mut tiers = JavaHashSet::new();
    for r in &data_roles {
        tiers.compute_if_absent(r);
    }
    let names: Vec<&str> = tiers.iter().collect();
    let capacity = if names.len() < 2 { names.len() + 1 } else { (names.len() as f64 / 0.75 + 1.0) as usize };
    let mut copy = JavaHashSet::with_capacity(capacity);
    for n in &names {
        copy.insert(n);
    }
    b.start_object(Some("tiers"));
    for tier in copy.iter() {
        b.start_object(Some(tier));
        metric_stats(b, "shard_count", node.shards as f64);
        metric_stats(b, "undesired_shard_allocation_count", 0.0);
        metric_stats(b, "forecast_write_load", 0.0);
        metric_stats(b, "forecast_disk_usage", node.forecast_shard_size as f64);
        metric_stats(b, "actual_disk_usage", node.actual_shard_size as f64);
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("nodes"));
    if has_data {
        b.start_object(Some(&local.name));
        b.field_str("node_id", &local.id);
        b.start_array("roles");
        for r in &roles {
            b.value_str(r);
        }
        b.end_array();
        b.field_i64("shard_count", node.shards as i64);
        b.field_i64("undesired_shard_allocation_count", 0);
        b.field_f64("forecast_write_load", 0.0);
        b.human_readable_bytes("forecast_disk_usage_bytes", "forecast_disk_usage", node.forecast_shard_size);
        b.human_readable_bytes("actual_disk_usage_bytes", "actual_disk_usage", node.actual_shard_size);
        b.field_f64("node_weight", node.node_weight);
        b.end_object();
    }
    b.end_object();
    b.end_object();
}

/// DesiredBalanceResponse.ShardView.toXContent
fn shard_view(b: &mut XContentBuilder, index: &str, shard: u32, node: Option<&str>, tiers: &[String]) {
    b.start_object(None);
    b.field_str("index", index);
    b.field_i64("shard_id", shard as i64);
    b.field_str("state", if node.is_some() { "STARTED" } else { "UNASSIGNED" });
    b.field_bool("primary", node.is_some());
    b.field_opt_str("node", node);
    // the started primary is on the node its shard wants
    b.field_bool("node_is_desired", node.is_some());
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
    crate::allocation_explain::refuse_other_data_nodes(node)?;
    let indices = routing_indices(svc, &[crate::allocation_explain::local_data_node(node)])?;
    let info = cluster_info(svc, local)?;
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

    cluster_balance_stats(&mut b, local, &node_balance(&indices, &info));

    // TransportGetDesiredBalanceAction.createRoutingTable: a HashMap of
    // the index names (routing_indices gives that order), each a HashMap
    // of the shard numbers (ascending)
    b.start_object(Some("routing_table"));
    for index in &indices {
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
            b.start_object(Some(&shard.to_string()));
            b.start_array("current");
            shard_view(&mut b, &index.name, shard, Some(&local.id), &tiers);
            for _ in 0..index.replicas {
                shard_view(&mut b, &index.name, shard, None, &tiers);
            }
            b.end_array();
            // ShardAssignmentView: the primary's node; the replicas
            // unassigned and ignored
            b.start_object(Some("desired"));
            b.start_array("node_ids");
            b.value_str(&local.id);
            b.end_array();
            b.field_i64("total", 1 + index.replicas as i64);
            b.field_i64("unassigned", index.replicas as i64);
            b.field_i64("ignored", index.replicas as i64);
            b.end_object();
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();

    cluster_info_xcontent(&mut b, &info);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_weight_matches_the_float_math() {
        let w = WeightFunction::new(
            SHARD_BALANCE_FACTOR,
            INDEX_BALANCE_FACTOR,
            WRITE_LOAD_BALANCE_FACTOR,
            DISK_USAGE_BALANCE_FACTOR,
        );
        // 3 copies on the node, 5 in the metadata (Elasticsearch's answer)
        assert_eq!(w.node_weight(3, 5.0, 0.0, 0.0, 0.0, 0.0) as f64, -0.08181817829608917);
        assert_eq!(w.node_weight(0, 0.0, 0.0, 0.0, 0.0, 0.0) as f64, 0.0);
    }
}
