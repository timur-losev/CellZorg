// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/action/shard/ShardStateAction.java (the transport handlers)
//   cluster/action/shard/ShardStartedTaskExecutor.java
//   cluster/action/shard/ShardFailedTaskExecutor.java
//   cluster/routing/allocation/AllocationService.java (applyFailedShards,
//     disassociateDeadNodes, removeDelayMarkers)
//   cluster/routing/allocation/allocator/BalancedShardsAllocator.java
//     (allocateUnassigned: the order, the rounds of copies of a shard)
//   gateway/PriorityComparator.java (the order of the indices)
//   cluster/routing/allocation/decider/ReplicaAfterPrimaryActiveAllocationDecider.java,
//     EnableAllocationDecider.java, MaxRetryAllocationDecider.java,
//     SameShardAllocationDecider.java, FilterAllocationDecider.java,
//     ShardsLimitAllocationDecider.java, ThrottlingAllocationDecider.java
//   cluster/routing/ExpectedShardSizeEstimator.java (a replica's: the
//     primary's size)
//
// The master's side of the replica copies of this node's primaries on the
// data nodes that joined it: their allocation (a reroute after each
// published state), the shard-started and shard-failed tasks the data
// nodes send once a recovery ends or a copy fails, and the copies of a
// node that left.
//
// The allocation is the deciders' subset that applies to replicas whose
// primaries are all on this node; the node is the eligible one with the
// lowest shard-count weight (BalancedShardsAllocator's WeightFunction
// without its disk and write-load terms) rather than the desired balance's
// (DIVERGENCES D-0140). Cluster-level allocation filters and awareness are
// not modelled: with any set, no copy is allocated. Disk watermarks are
// not consulted for the data nodes (their disk usage is not collected).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use es_index::allocation_filters::{index_filter_refusal, NodeView};
use es_index::cluster_settings::{Allocation, ClusterSettings};
use es_index::errors::EsException;
use es_index::indices::{IndexService, ReplicaCopy, RoutingChange};
use es_index::stats::{CommonStatsFlags, Flag};
use es_transport::exception::{from_es_exception, ReadException, WireException};
use es_transport::server::RequestHandler;
use es_transport::shard_state::{FailedShardEntry, StartedShardEntry};

use crate::action::Node;

/// MaxRetryAllocationDecider.SETTING_ALLOCATION_MAX_RETRY's default
const DEFAULT_MAX_RETRIES: i64 = 5;
/// ThrottlingAllocationDecider.DEFAULT_CLUSTER_ROUTING_ALLOCATION_NODE_CONCURRENT_RECOVERIES
const DEFAULT_CONCURRENT_RECOVERIES: i64 = 2;
/// BalancedShardsAllocator's default shard and index balance factors
const SHARD_BALANCE: f32 = 0.45;
const INDEX_BALANCE: f32 = 0.55;

/// A data node the copies may go to
pub(crate) struct Target {
    pub id: String,
    pub view: NodeView,
}

/// The data nodes that joined this one, in the routing nodes' order
pub(crate) fn targets(node: &Node) -> Vec<Target> {
    let followers = crate::node_fanout::followers(node);
    crate::cluster_state::data_node_order(node)
        .into_iter()
        .filter_map(|id| followers.iter().find(|(n, _)| n.id == id).map(|(n, _)| n.clone()))
        .map(|n| Target {
            id: n.id.clone(),
            view: NodeView {
                id: n.id.clone(),
                name: n.name.clone(),
                host_name: n.host_name.clone(),
                host_address: n.host_address.clone(),
                publish_address: n.host_address.clone(),
                attributes: n.attributes.iter().cloned().collect(),
            },
        })
        .collect()
}

/// The reroute after a published state: the unassigned copies allocated,
/// and the delays that passed removed. Whether a state was published.
pub(crate) fn reroute(node: &Node) -> Result<bool, EsException> {
    let targets = targets(node);
    if targets.is_empty() {
        return Ok(false);
    }
    let svc = node.indices_service()?;
    let settings = svc.cluster_settings();
    svc.update_replica_routing(|all| Ok(RoutingChange { routing: allocate(all, &targets, &settings, &[]) }))
}

/// AllocationService.reroute with commands: the commands' change to the
/// replica copies, then the allocation, in one state.
pub(crate) fn reroute_with(
    node: &Node,
    change: impl FnOnce(&[Arc<IndexService>]) -> Result<(), EsException>,
) -> Result<(), EsException> {
    let targets = targets(node);
    let svc = node.indices_service()?;
    let settings = svc.cluster_settings();
    svc.update_replica_routing(|all| {
        change(all)?;
        allocate(all, &targets, &settings, &[]);
        Ok(RoutingChange { routing: true })
    })?;
    // the master applies the state it published before it answers
    svc.apply_copies_to_trackers();
    Ok(())
}

/// NodeLeftExecutor and AllocationService.disassociateDeadNodes: the state
/// without the node, its copies unassigned, then the reroute.
pub(crate) fn node_left(node: &Node, node_id: &str) -> Result<(), EsException> {
    let targets = targets(node);
    let svc = node.indices_service()?;
    let settings = svc.cluster_settings();
    svc.update_replica_routing(|all| {
        for index in all {
            index.disassociate_node(node_id);
        }
        allocate(all, &targets, &settings, &[]);
        // the node's removal is a new state, whatever the copies
        Ok(RoutingChange { routing: true })
    })?;
    Ok(())
}

/// ShardStateAction.ShardStartedTransportHandler
pub(crate) fn started_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let entry = StartedShardEntry::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        shard_started(&node, &entry).map_err(|e| from_es_exception(&e))?;
        // ActionResponse.Empty
        Ok(Vec::new())
    })
}

/// ShardStateAction.ShardFailedTransportHandler
pub(crate) fn failed_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let entry = FailedShardEntry::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        shard_failed(&node, &entry).map_err(|e| from_es_exception(&e))?;
        Ok(Vec::new())
    })
}

/// ShardStartedTaskExecutor: an initializing copy of the routing table
/// starts (its allocation id joins the in-sync ones), then the reroute;
/// an entry of a copy that is gone or already started is acknowledged and
/// changes nothing. The time ranges of the entry extend the index's
/// timestamp ranges, which this node keeps UNKNOWN (an unknown range stays
/// unknown: IndexLongFieldRange.extendWithShardRange).
fn shard_started(node: &Node, entry: &StartedShardEntry) -> Result<(), EsException> {
    let svc = node.indices_service()?;
    let targets = targets(node);
    let settings = svc.cluster_settings();
    let shard = entry.shard_id.shard as u32;
    svc.update_replica_routing(|all| {
        let Some(index) = find(all, &entry.shard_id) else { return Ok(RoutingChange::default()) };
        if !index.start_replica(shard, &entry.allocation_id) {
            return Ok(RoutingChange::default());
        }
        allocate(all, &targets, &settings, &[]);
        Ok(RoutingChange { routing: true })
    })?;
    Ok(())
}

/// ShardFailedTaskExecutor: an entry of a primary term that is not the
/// shard's fails (NoLongerPrimaryShardException); an assigned copy fails
/// (AllocationService.applyFailedShards), its node not considered for it
/// in the reroute that follows; an in-sync id without a copy, sent by the
/// primary, is removed; anything else is acknowledged.
fn shard_failed(node: &Node, entry: &FailedShardEntry) -> Result<(), EsException> {
    let failure = entry.failure.as_ref().map(ReadException::describe);
    // ExceptionsHelper.unwrap(cause, RecoveryCancelledException.class)
    let cancelled = {
        let mut e = entry.failure.as_ref();
        let mut found = false;
        while let Some(x) = e {
            found |= x.class == "RecoveryCancelledException";
            e = x.cause.as_deref();
        }
        found
    };
    let failed = FailedCopy {
        shard_id: &entry.shard_id,
        allocation_id: &entry.allocation_id,
        primary_term: entry.primary_term,
        message: &entry.message,
        failure,
        mark_as_stale: entry.mark_as_stale,
        cancelled,
    };
    fail_copy(node, &failed)
}

/// What a shard-failed task says of a copy
pub(crate) struct FailedCopy<'a> {
    pub shard_id: &'a es_transport::get::ShardId,
    pub allocation_id: &'a str,
    pub primary_term: i64,
    pub message: &'a str,
    /// the failure's description
    pub failure: Option<String>,
    pub mark_as_stale: bool,
    /// the master cancelled the copy's recovery
    pub cancelled: bool,
}

/// The shard-failed task on this node, the master: what the handler of
/// internal:cluster/shard/failure runs, and what this node's primaries
/// run for a copy that failed a replicated operation
/// (ShardStateAction.remoteShardFailed with the master local)
pub(crate) fn fail_copy(node: &Node, entry: &FailedCopy<'_>) -> Result<(), EsException> {
    let svc = node.indices_service()?;
    let targets = targets(node);
    let settings = svc.cluster_settings();
    let shard = entry.shard_id.shard as u32;
    let failure = entry.failure.clone();
    let cancelled = entry.cancelled;
    svc.update_replica_routing(|all| {
        let Some(index) = find(all, entry.shard_id) else { return Ok(RoutingChange::default()) };
        let shard_id = entry.shard_id;
        if entry.primary_term > 0 {
            let current = index.metadata().primary_terms.get(shard as usize).copied().unwrap_or(0);
            if current != entry.primary_term {
                return Err(EsException::new(
                    "no_longer_primary_shard_exception",
                    format!("primary term [{}] did not match current primary term [{current}]", entry.primary_term),
                    500,
                )
                .with_shard(&shard_id.index, &shard_id.index_uuid, shard));
            }
        }
        if index.primary_allocation_ids().get(shard as usize).is_some_and(|id| id == entry.allocation_id) {
            return Err(EsException::not_supported(format!(
                "failing the primary of shard [{}][{shard}], which has copies on other nodes, is not supported yet",
                shard_id.index
            )));
        }
        match index.assigned_replica(shard, entry.allocation_id) {
            Some(failed) => {
                index.fail_replica(shard, entry.allocation_id, entry.message, failure.clone(), entry.mark_as_stale, cancelled);
                let ignored = [(index.uuid().to_string(), shard, failed.node_id)];
                allocate(all, &targets, &settings, &ignored);
                Ok(RoutingChange { routing: true })
            }
            None => {
                if entry.primary_term > 0 {
                    index.remove_in_sync_id(shard, entry.allocation_id);
                }
                Ok(RoutingChange::default())
            }
        }
    })?;
    // the master applies the state it published before it answers
    // (ClusterApplierService): the primary's tracker drops the copy now
    svc.apply_copies_to_trackers();
    Ok(())
}

fn find<'a>(all: &'a [Arc<IndexService>], id: &es_transport::get::ShardId) -> Option<&'a Arc<IndexService>> {
    all.iter().find(|s| s.uuid() == id.index_uuid && s.name() == id.index)
}

fn int_setting(value: Option<String>, default: i64) -> i64 {
    value.and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(default)
}

fn index_int_setting(index: &IndexService, key: &str, default: i64) -> i64 {
    int_setting(index.metadata().setting(key).map(str::to_string), default)
}

/// A cluster setting this allocation does not model, set
fn unmodelled_cluster_setting(settings: &ClusterSettings) -> Option<String> {
    const PREFIXES: [&str; 4] = [
        "cluster.routing.allocation.require.",
        "cluster.routing.allocation.include.",
        "cluster.routing.allocation.exclude.",
        "cluster.routing.allocation.awareness.",
    ];
    let merged = settings.merged();
    merged.keys().find(|k| PREFIXES.iter().any(|p| k.starts_with(p))).cloned()
}

/// PriorityComparator over the indices: system first, then by
/// index.priority, then the newer, then the name, each descending
fn index_order(a: &IndexService, b: &IndexService) -> Ordering {
    let (ma, mb) = (a.metadata(), b.metadata());
    let priority = |m: &es_codec::index_metadata::IndexMetadata| int_setting(m.setting("index.priority").map(str::to_string), 1);
    let created = |m: &es_codec::index_metadata::IndexMetadata| int_setting(m.setting("index.creation_date").map(str::to_string), 0);
    mb.system
        .cmp(&ma.system)
        .then(priority(&mb).cmp(&priority(&ma)))
        .then(created(&mb).cmp(&created(&ma)))
        .then(b.name().cmp(a.name()))
}

/// The copies on each node: (all of them, per index uuid, initializing)
#[derive(Default)]
struct NodeLoad {
    shards: usize,
    per_index: BTreeMap<String, usize>,
    initializing: usize,
}

/// AllocationService.reroute over the replica copies: the delays that
/// passed removed (removeDelayMarkers), then each unassigned copy, in
/// BalancedShardsAllocator's order (by index, PriorityComparator, then
/// shard; a shard's other copies wait for the next round once one is
/// allocated, and are left once one is not), allocated to the eligible
/// node of least weight. `ignored` holds the (index uuid, shard, node) a
/// copy just failed on (RoutingAllocation.addIgnoreShardForNode). Whether
/// anything changed.
fn allocate(all: &[Arc<IndexService>], targets: &[Target], settings: &ClusterSettings, ignored: &[(String, u32, String)]) -> bool {
    let now = es_index::shard::now_millis();
    let mut changed = false;
    for index in all {
        let timeout = index.node_left_delayed_timeout();
        for (shard, copies) in index.replica_copies().iter().enumerate() {
            for (i, copy) in copies.iter().enumerate() {
                if copy.unassigned().is_some_and(|u| u.delayed && u.at_millis.saturating_add(timeout) <= now) {
                    changed |= index.update_unassigned(shard as u32, i, |u| u.delayed = false);
                }
            }
        }
    }
    if targets.is_empty() {
        return changed;
    }
    if let Some(key) = unmodelled_cluster_setting(settings) {
        eprintln!("[WARN ][o.e.c.r.a.AllocationService] replica copies are not allocated while [{key}] is set: not supported yet");
        return changed;
    }
    // the nodes' copies
    let mut load: BTreeMap<String, NodeLoad> = targets.iter().map(|t| (t.id.clone(), NodeLoad::default())).collect();
    let mut outgoing = 0usize;
    for index in all {
        for copy in index.replica_copies().iter().flatten().filter_map(ReplicaCopy::assigned) {
            if !copy.started {
                outgoing += 1;
            }
            if let Some(l) = load.get_mut(&copy.node_id) {
                l.shards += 1;
                *l.per_index.entry(index.uuid().to_string()).or_default() += 1;
                if !copy.started {
                    l.initializing += 1;
                }
            }
        }
    }
    let fallback = int_setting(settings.get("cluster.routing.allocation.node_concurrent_recoveries"), DEFAULT_CONCURRENT_RECOVERIES);
    let incoming_limit = int_setting(settings.get("cluster.routing.allocation.node_concurrent_incoming_recoveries"), fallback);
    let outgoing_limit = int_setting(settings.get("cluster.routing.allocation.node_concurrent_outgoing_recoveries"), fallback);
    let cluster_limit = int_setting(settings.get("cluster.routing.allocation.total_shards_per_node"), -1);
    let cluster_enable = settings.allocation_enable();

    let mut order: Vec<&Arc<IndexService>> = all.iter().collect();
    order.sort_by(|a, b| index_order(a, b));
    // (index, shard, copy) of each unassigned copy
    let mut queue: Vec<(&Arc<IndexService>, u32, usize)> = Vec::new();
    for index in order {
        for (shard, copies) in index.replica_copies().iter().enumerate() {
            for (i, copy) in copies.iter().enumerate() {
                if copy.unassigned().is_some() {
                    queue.push((index, shard as u32, i));
                }
            }
        }
    }
    let mut sizes: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    while !queue.is_empty() {
        let mut next = Vec::new();
        let mut i = 0;
        while i < queue.len() {
            let (index, shard, copy) = queue[i];
            let same = |j: usize| j < queue.len() && Arc::ptr_eq(queue[j].0, index) && queue[j].1 == shard;
            let chosen = decide(index, shard, copy, targets, &load, outgoing, ignored, Limits {
                incoming: incoming_limit,
                outgoing: outgoing_limit,
                cluster_shards: cluster_limit,
                cluster_enable,
            });
            match chosen {
                Some(node_id) => {
                    let size = sizes
                        .entry(index.uuid().to_string())
                        .or_insert_with(|| primary_sizes(index))
                        .get(shard as usize)
                        .copied()
                        .unwrap_or(-1);
                    if index.initialize_replica(shard, copy, &node_id, size).is_some() {
                        changed = true;
                        outgoing += 1;
                        let l = load.get_mut(&node_id).expect("a target's load");
                        l.shards += 1;
                        l.initializing += 1;
                        *l.per_index.entry(index.uuid().to_string()).or_default() += 1;
                    }
                    while same(i + 1) {
                        next.push(queue[i + 1]);
                        i += 1;
                    }
                }
                None => {
                    while same(i + 1) {
                        i += 1;
                    }
                }
            }
            i += 1;
        }
        queue = next;
    }
    changed
}

struct Limits {
    incoming: i64,
    outgoing: i64,
    cluster_shards: i64,
    cluster_enable: Allocation,
}

/// The deciders over one unassigned copy, then the node of least weight
/// among those that say YES. None when no node does (NO or THROTTLE).
#[allow(clippy::too_many_arguments)]
fn decide(
    index: &IndexService,
    shard: u32,
    copy: usize,
    targets: &[Target],
    load: &BTreeMap<String, NodeLoad>,
    outgoing: usize,
    ignored: &[(String, u32, String)],
    limits: Limits,
) -> Option<String> {
    let copies = index.replica_copies();
    let shard_copies = copies.get(shard as usize)?;
    let info = shard_copies.get(copy)?.unassigned()?;
    let meta = index.metadata();
    // ReplicaAfterPrimaryActiveAllocationDecider
    if !index.primary_active(shard) {
        return None;
    }
    // EnableAllocationDecider: the index's setting, else the cluster's
    let enable = match meta.setting("index.routing.allocation.enable") {
        Some(v) => es_index::cluster_settings::parse_allocation(v).unwrap_or(Allocation::All),
        None => limits.cluster_enable,
    };
    if enable != Allocation::All {
        return None;
    }
    // MaxRetryAllocationDecider
    if info.failed_allocations as i64 >= index_int_setting(index, "index.allocation.max_retries", DEFAULT_MAX_RETRIES) {
        return None;
    }
    // ThrottlingAllocationDecider: the primary's node (this one) sends
    // every recovery
    if outgoing as i64 >= limits.outgoing {
        return None;
    }
    let index_limit = index_int_setting(index, "index.routing.allocation.total_shards_per_node", -1);
    let on_node = |id: &str| shard_copies.iter().filter_map(ReplicaCopy::assigned).any(|a| a.node_id == id);
    let eligible = |t: &&Target| {
        let l = &load[&t.id];
        let per_index = l.per_index.get(index.uuid()).copied().unwrap_or(0);
        // SameShardAllocationDecider
        !on_node(&t.id)
            && !ignored.iter().any(|(uuid, s, n)| uuid == index.uuid() && *s == shard && *n == t.id)
            // FilterAllocationDecider: the index's filters
            && index_filter_refusal(&meta.settings, &t.view).is_none()
            // ShardsLimitAllocationDecider
            && (index_limit <= 0 || (per_index as i64) < index_limit)
            && (limits.cluster_shards <= 0 || (l.shards as i64) < limits.cluster_shards)
            // ThrottlingAllocationDecider: incoming recoveries
            && (l.initializing as i64) < limits.incoming
    };
    // a copy of a node that left, delayed: only that node, back (its data
    // is there: ReplicaShardAllocator)
    if info.delayed {
        let last = info.last_node.as_deref()?;
        return targets.iter().filter(|t| t.id == last).find(eligible).map(|t| t.id.clone());
    }
    let weight = |t: &Target| {
        let l = &load[&t.id];
        SHARD_BALANCE * l.shards as f32 + INDEX_BALANCE * l.per_index.get(index.uuid()).copied().unwrap_or(0) as f32
    };
    let mut best: Option<(&Target, f32)> = None;
    for t in targets.iter().filter(eligible) {
        let w = weight(t);
        if best.is_none_or(|(_, b)| w < b) {
            best = Some((t, w));
        }
    }
    best.map(|(t, _)| t.id.clone())
}

/// ExpectedShardSizeEstimator of a replica: its primary's size as the
/// cluster info has it (this node's store statistics), -1 when unknown
pub(crate) fn primary_sizes(index: &IndexService) -> Vec<i64> {
    let flags = CommonStatsFlags::from_flags(&[Flag::Store]);
    let mut sizes = vec![-1; index.number_of_shards() as usize];
    if let Ok(stats) = index.shard_stats(&flags) {
        for (shard, stats) in stats {
            if let (Some(store), Some(slot)) = (&stats.common_stats.store, sizes.get_mut(shard as usize)) {
                *slot = store.size_in_bytes;
            }
        }
    }
    sizes
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_index::indices::{CreateIndexRequest, IndicesService};
    use es_index::settings::SettingRaw;

    fn target(id: &str) -> Target {
        Target {
            id: id.into(),
            view: NodeView {
                id: id.into(),
                name: format!("name-{id}"),
                host_name: "127.0.0.1".into(),
                host_address: "127.0.0.1".into(),
                publish_address: "127.0.0.1".into(),
                attributes: Default::default(),
            },
        }
    }

    fn create(svc: &IndicesService, name: &str, settings: &[(&str, &str)]) -> Arc<IndexService> {
        let req = CreateIndexRequest {
            name: name.into(),
            provided_name: None,
            settings: settings.iter().map(|(k, v)| (k.to_string(), SettingRaw::Str(v.to_string()))).collect(),
            mapping: None,
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let no_filters = |_: &es_codec::index_metadata::IndexMetadata, _: &str, _: &[u8]| -> Result<(), EsException> {
            unreachable!("no alias filters here")
        };
        svc.create_index(&req, &no_filters, &|n: &str| Ok(n.to_string())).unwrap()
    }

    /// (node, started) of each assigned copy of each shard
    fn placed(index: &IndexService) -> Vec<Vec<(String, bool)>> {
        index
            .replica_copies()
            .iter()
            .map(|c| c.iter().filter_map(ReplicaCopy::assigned).map(|a| (a.node_id.clone(), a.started)).collect())
            .collect()
    }

    fn start_all(index: &IndexService) {
        for (shard, copies) in index.replica_copies().iter().enumerate() {
            for a in copies.iter().filter_map(ReplicaCopy::assigned) {
                index.start_replica(shard as u32, &a.allocation_id);
            }
        }
    }

    #[test]
    fn copies_go_newest_index_first_to_the_lightest_node_two_recoveries_at_a_time() {
        let data = std::env::temp_dir().join(format!("cz-replica-allocation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let a = create(&svc, "a", &[("number_of_shards", "2"), ("number_of_replicas", "1")]);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = create(&svc, "b", &[("number_of_replicas", "2")]);
        let settings = ClusterSettings::default();
        let targets = [target("n1"), target("n2")];
        let all = [a.clone(), b.clone()];
        // no data node: nothing
        assert!(!allocate(&all, &[], &settings, &[]));
        // b first (the newer), one copy of its shard a round; two outgoing
        // recoveries at most from this node (the primaries')
        assert!(allocate(&all, &targets, &settings, &[]));
        assert_eq!(placed(&b), vec![vec![("n1".to_string(), false)]]);
        assert_eq!(placed(&a), vec![vec![("n2".to_string(), false)], vec![]]);
        // the expected size: the primary's store size
        let copy = a.replica_copies()[0][0].assigned().unwrap().clone();
        assert!(copy.expected_shard_size > 0);
        // throttled until those start
        assert!(!allocate(&all, &targets, &settings, &[]));
        start_all(&a);
        start_all(&b);
        assert!(allocate(&all, &targets, &settings, &[]));
        // b's second copy cannot go where its first is; a's shard 1 goes to
        // the node with fewer copies
        assert_eq!(placed(&b), vec![vec![("n1".to_string(), true), ("n2".to_string(), false)]]);
        assert_eq!(placed(&a), vec![vec![("n2".to_string(), true)], vec![("n1".to_string(), false)]]);
        start_all(&a);
        start_all(&b);
        // every copy assigned: nothing to do
        assert!(!allocate(&all, &targets, &settings, &[]));
        // a copy that failed: not on the node it failed on in this round
        let failed = a.replica_copies()[1][0].assigned().unwrap().clone();
        assert!(a.fail_replica(1, &failed.allocation_id, "boom", None, true, false));
        let ignored = [(a.uuid().to_string(), 1, "n1".to_string())];
        assert!(allocate(&all, &targets, &settings, &ignored));
        assert_eq!(placed(&a)[1], vec![("n2".to_string(), false)]);
        // once it failed index.allocation.max_retries times, nowhere
        let again = a.replica_copies()[1][0].assigned().unwrap().clone();
        assert!(a.fail_replica(1, &again.allocation_id, "boom", None, true, false));
        assert!(a.update_unassigned(1, 0, |u| u.failed_allocations = 5));
        assert!(!allocate(&all, &targets, &settings, &[]));
        assert!(a.update_unassigned(1, 0, |u| u.failed_allocations = 0));
        // a node the index's filters exclude
        let filtered = create(&svc, "c", &[("number_of_replicas", "1"), ("routing.allocation.exclude._name", "name-n1,name-n2,name-n3")]);
        let all = [a.clone(), b.clone(), filtered.clone()];
        assert!(allocate(&all, &targets, &settings, &[]));
        assert_eq!(placed(&filtered), vec![vec![]]);
        assert_eq!(placed(&a)[1].len(), 1);
        start_all(&a);
        // the copies of a node that left wait for it while delayed, then go
        // anywhere once the delay is removed
        assert!(b.disassociate_node("n2"));
        assert!(!allocate(&all, &[target("n1"), target("n3")], &settings, &[]));
        assert!(allocate(&all, &targets, &settings, &[]));
        assert_eq!(placed(&b)[0].iter().filter(|c| c.0 == "n2").count(), 1, "back on the node that returned");
        assert!(b.disassociate_node("n2"));
        let at = b.replica_copies()[0].iter().position(|c| c.unassigned().is_some()).unwrap();
        assert!(b.update_unassigned(0, at, |u| u.at_millis -= 60_000));
        assert!(allocate(&all, &[target("n1"), target("n3")], &settings, &[]));
        assert_eq!(placed(&b)[0].iter().filter(|c| c.0 == "n3").count(), 1);
        // a cancelled copy (reroute's cancel command): unassigned after the
        // other unassigned copies, out of the in-sync ids
        start_all(&b);
        let cancelled = b.replica_copies()[0].iter().filter_map(ReplicaCopy::assigned).next().unwrap().clone();
        assert!(b.in_sync_ids(0).contains(&cancelled.allocation_id));
        assert!(b.cancel_replica(0, &cancelled.allocation_id));
        assert!(!b.cancel_replica(0, &cancelled.allocation_id));
        let last = b.replica_copies()[0].last().and_then(ReplicaCopy::unassigned).cloned().unwrap();
        assert_eq!((last.reason, last.failed_allocations, last.message), ("REROUTE_CANCELLED", 0, None));
        assert!(!b.in_sync_ids(0).contains(&cancelled.allocation_id));
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
