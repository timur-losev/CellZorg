// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/routing/allocation/allocator/{DesiredBalanceShardsAllocator
//     (allocate, the computation counters, resetDesiredBalance),
//     DesiredBalanceStats, DesiredBalance (shardMovements)}.java
//
// The desired balance computations of this node's single-node routing.
//
// Elasticsearch's DesiredBalanceShardsAllocator submits a computation at
// every reroute (AllocationService.reroute: after a cluster state change
// that touches the routing table, a reroute API call, a reset of the
// desired balance) and computes it on a separate thread, where a newer
// input may supersede one still waiting. Over one node the computation is
// immediate and always converges in one iteration: every primary stays on
// the node, every replica stays unassigned (and ignored), nothing moves.
// So each reroute here is one computation submitted, executed and
// converged, with no shard movement and no measurable time.
//
// The primaries a published state adds (an index created, opened,
// restored) start at once on this node; in Elasticsearch their start is a
// cluster state update of its own (ShardStateAction's shard-started task,
// AllocationService.applyStartedShards), which reroutes again: one more
// computation.
//
// The reroutes are counted where this node publishes: a published state
// whose routing table differs from the last one's (indices created,
// deleted, opened, closed, their replicas changed, restored) or a reroute
// of the routing alone (the reroute API). A reroute that changes nothing
// publishes nothing in Elasticsearch either, but still computes: those
// that do not publish here (cluster settings updates, a desired balance
// reset) are counted where they happen.

use es_codec::index_metadata::{IndexMetadata, IndexState};

/// One index of the routing table, as far as the desired balance sees it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RoutedIndex {
    uuid: String,
    shards: u32,
    replicas: u32,
    open: bool,
}

/// DesiredBalanceShardsAllocator's counters on this node.
#[derive(Debug, Default)]
pub struct Computations {
    /// the routing table of the last published state (None before the
    /// first: the election's state)
    routing: Option<(Vec<RoutedIndex>, usize)>,
    /// computationsSubmitted (= executed = converged here)
    submitted: u64,
    /// DesiredBalanceMetrics.lastReconciliationAllocationStats: the
    /// unassigned and the assigned copies of the last reconciliation that
    /// had a desired balance to reconcile (a routing table with shards; an
    /// empty one leaves the last figures in place)
    allocation: (u64, u64),
}

impl Computations {
    /// A cluster state is being published: a computation when its routing
    /// table changed, or when the publication is a reroute's.
    pub(crate) fn on_publish(&mut self, owned: &[IndexMetadata], foreign: usize, reroute: bool) {
        let mut routing: Vec<RoutedIndex> = owned
            .iter()
            .map(|m| RoutedIndex {
                uuid: m.uuid().to_string(),
                shards: m.number_of_shards(),
                replicas: m.number_of_replicas(),
                open: m.state == IndexState::Open,
            })
            .collect();
        routing.sort();
        let previous_open: Vec<&str> = match &self.routing {
            Some((r, _)) => r.iter().filter(|i| i.open).map(|i| i.uuid.as_str()).collect(),
            None => Vec::new(),
        };
        let starting = routing.iter().any(|i| i.open && !previous_open.contains(&i.uuid.as_str()));
        if !routing.is_empty() {
            // every primary assigned to this node, every replica copy
            // unassigned (closed indices keep their routing table)
            let primaries: u64 = routing.iter().map(|i| i.shards as u64).sum();
            let replicas: u64 = routing.iter().map(|i| i.shards as u64 * i.replicas as u64).sum();
            self.allocation = (replicas, primaries);
        }
        let current = Some((routing, foreign));
        if reroute || self.routing != current {
            self.submitted += 1;
            if starting {
                self.submitted += 1;
            }
        }
        self.routing = current;
    }

    /// DesiredBalanceShardsAllocator.allocate for a reroute that publishes
    /// nothing
    pub(crate) fn submit(&mut self) {
        self.submitted += 1;
    }

    pub fn stats(&self) -> ComputationStats {
        ComputationStats {
            // indexGenerator starts at -1 when the node becomes master: the
            // first input is index 0
            last_converged_index: self.submitted.saturating_sub(1),
            submitted: self.submitted,
            executed: self.submitted,
            converged: self.submitted,
            iterations: self.submitted,
            unassigned_shards: self.allocation.0,
            total_allocations: self.allocation.1,
        }
    }
}

/// The counting part of DesiredBalanceStats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputationStats {
    pub last_converged_index: u64,
    pub submitted: u64,
    pub executed: u64,
    pub converged: u64,
    pub iterations: u64,
    /// DesiredBalanceMetrics.unassignedShards
    pub unassigned_shards: u64,
    /// DesiredBalanceMetrics.totalAllocations
    pub total_allocations: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_routing_changes_and_reroutes() {
        let mut c = Computations::default();
        c.on_publish(&[], 0, false);
        assert_eq!(c.stats().submitted, 1);
        c.on_publish(&[], 0, false);
        assert_eq!(c.stats().submitted, 1);
        c.on_publish(&[], 0, true);
        c.submit();
        let s = c.stats();
        assert_eq!((s.submitted, s.last_converged_index, s.iterations), (3, 2, 3));
        assert_eq!((s.unassigned_shards, s.total_allocations), (0, 0));
    }
}
