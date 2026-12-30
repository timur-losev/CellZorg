// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/decider/EnableAllocationDecider.java
//     (INDEX_ROUTING_ALLOCATION_ENABLE_SETTING over the cluster setting, canAllocate)
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/decider/MaxRetryAllocationDecider.java
//     (SETTING_ALLOCATION_MAX_RETRY: 5 by default)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRoutingTable.java
//     (initializeAsNew, initializeAsRecovery: the primaries' recovery source and priority)
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/AllocationService.java
//     (applyFailedShards: the failed shard's UnassignedInfo, "failed shard on node [...]: ...")
//   server/src/main/java/org/elasticsearch/cluster/routing/RoutingNodes.java (resetFailedCounter)
//   server/src/main/java/org/elasticsearch/indices/cluster/IndicesClusterStateService.java
//     (the "failed recovery" shard failure)
//
// Primaries without a started copy. A primary stays unassigned while the
// enable decider refuses it (index.routing.allocation.enable, else
// cluster.routing.allocation.enable), and becomes unassigned when its
// recovery fails: Elasticsearch fails the shard, the master assigns it
// again under a new primary term, and after MaxRetryAllocationDecider's
// five attempts it stays unassigned (ALLOCATION_FAILED) until a reroute
// with retry_failed resets the count. A recovery fails here only when the
// shard start hook (the search analyzers' resources) fails, for every shard
// of the index alike, so the attempts are taken together: each one a new
// primary term and metadata version, as the master's shard-failed tasks
// publish them. The shard's cell stays empty meanwhile; requests to it fail
// with no_shard_available_action_exception.

use super::*;
use crate::cluster_settings::parse_allocation;
use crate::settings::INDEX_ROUTING_ALLOCATION_ENABLE;

/// MaxRetryAllocationDecider.SETTING_ALLOCATION_MAX_RETRY's default (the
/// setting cannot be set here)
pub const MAX_RETRIES: u32 = 5;

/// EnableAllocationDecider.canAllocate for an unassigned primary on this
/// node: NEW_PRIMARIES takes only a primary of a new store.
pub fn enable_allows_primary(enable: Allocation, existing_store: bool) -> bool {
    match enable {
        Allocation::All | Allocation::Primaries => true,
        Allocation::NewPrimaries => !existing_store,
        Allocation::None => false,
    }
}

impl UnassignedPrimary {
    /// ClusterShardHealth.getInactivePrimaryHealth is RED: the deciders
    /// said no, an allocation failed, or the copy had a store; an empty
    /// store's primary not yet tried is only YELLOW.
    pub fn inactive_health_red(&self) -> bool {
        self.allocation_status == "deciders_no" || self.failed_attempts != 0 || self.existing_store
    }
}

impl IndexService {
    /// EnableAllocationDecider: the index setting when the index has it
    /// (true), else the cluster setting (false).
    pub fn allocation_enable(&self, cluster: &ClusterSettings) -> (Allocation, bool) {
        match self.setting_text(INDEX_ROUTING_ALLOCATION_ENABLE).and_then(|t| parse_allocation(&t).ok()) {
            Some(enable) => (enable, true),
            None => (cluster.allocation_enable(), false),
        }
    }

    /// ClusterIndexHealth's status: red with a primary whose inactive
    /// health is red, yellow with another unassigned primary or a shard
    /// with fewer started replicas (on other nodes) than the index asks
    /// for, else green.
    pub fn health(&self) -> &'static str {
        let primaries = self.unassigned_primaries();
        if primaries.iter().flatten().any(UnassignedPrimary::inactive_health_red) {
            return "red";
        }
        // ClusterShardHealth: green when the primary and every replica is
        // active (the replicas started on other nodes)
        let copies = self.replica_copies();
        let replicas = self.number_of_replicas() as usize;
        let all_active = primaries.iter().enumerate().all(|(shard, primary)| {
            let started = copies.get(shard).map_or(0, |c| c.iter().filter(|c| c.assigned().is_some_and(|a| a.started)).count());
            primary.is_none() && started >= replicas
        });
        if all_active {
            "green"
        } else {
            "yellow"
        }
    }

    /// IndexRoutingTable.initializeAsNew of an index whose primaries the
    /// enable decider keeps unassigned.
    pub(super) fn mark_new_primaries_unassigned(&self) {
        let now = now_millis();
        let mut primaries = self.primaries.lock().unwrap();
        for p in primaries.iter_mut() {
            *p = Some(UnassignedPrimary {
                reason: "INDEX_CREATED",
                at_millis: now,
                failed_attempts: 0,
                details: None,
                allocation_status: "deciders_no",
                priority: "UNASSIGNED_NEW_PRIMARY",
                existing_store: false,
            });
        }
    }

    /// IndexRoutingTable.initializeAsRecovery for the primaries that never
    /// started (no in-sync copy): unassigned, of an empty store, until the
    /// reroute after recovery allocates them.
    pub(super) fn mark_recovered_primaries_unassigned(&self, shards: &[u32]) {
        let now = now_millis();
        let mut primaries = self.primaries.lock().unwrap();
        for &id in shards {
            primaries[id as usize] = Some(UnassignedPrimary {
                reason: "CLUSTER_RECOVERED",
                at_millis: now,
                failed_attempts: 0,
                details: None,
                allocation_status: "no_attempt",
                priority: "UNASSIGNED_UNEXPECTED",
                existing_store: false,
            });
        }
    }
}

impl IndicesService {
    /// Whether the enable decider lets the new primaries of an index with
    /// these settings be allocated.
    pub(super) fn new_primaries_allowed(&self, meta: &IndexMetadata) -> bool {
        let enable = match meta.setting(INDEX_ROUTING_ALLOCATION_ENABLE).and_then(|t| parse_allocation(t).ok()) {
            Some(enable) => enable,
            None => self.cluster_settings().allocation_enable(),
        };
        enable_allows_primary(enable, false)
    }

    /// AllocationService.applyFailedShards for the started primaries of
    /// `svc` whose recovery failed with `e`, and the attempts that follow
    /// until MaxRetryAllocationDecider refuses: the copies go (an empty
    /// store's with its files), each attempt is a new primary term, and
    /// the primaries stay unassigned (ALLOCATION_FAILED). A copy of an
    /// empty store never joins the in-sync set.
    pub(super) fn fail_started_primaries(&self, svc: &IndexService, e: &EsException, existing_store: bool) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        let mut failed = Vec::new();
        for (id, cell) in svc.shards.iter().enumerate() {
            let mut guard = cell.shard.lock().unwrap();
            if guard.take().is_some() {
                failed.push(id as u32);
            }
            drop(guard);
            cell.refreshed.notify_all();
            if !existing_store {
                let _ = std::fs::remove_dir_all(svc.path.join(id.to_string()));
            }
        }
        let mut meta = svc.metadata();
        // the attempt that failed took a primary term; the retries take
        // the others
        for _ in 1..MAX_RETRIES {
            meta.version += 1;
            for &id in &failed {
                meta.primary_terms[id as usize] += 1;
            }
        }
        if !existing_store {
            for id in &failed {
                meta.in_sync_allocations.insert(*id as i32, Vec::new());
            }
        }
        meta.version += 1;
        self.mark_failed(svc, &failed, e, existing_store);
        self.publish_index_metadata(&mut gateway, svc, meta)
    }

    /// The failed primaries' UnassignedInfo once the retries are spent.
    fn mark_failed(&self, svc: &IndexService, shards: &[u32], e: &EsException, existing_store: bool) {
        let now = now_millis();
        let mut primaries = svc.primaries.lock().unwrap();
        for &id in shards {
            primaries[id as usize] = Some(UnassignedPrimary {
                reason: "ALLOCATION_FAILED",
                at_millis: now,
                failed_attempts: MAX_RETRIES,
                details: Some(failure_details(&self.env.node_id, svc.name(), id, e)),
                allocation_status: "deciders_no",
                priority: "UNASSIGNED_UNEXPECTED",
                existing_store,
            });
        }
    }

    fn publish_index_metadata(&self, gateway: &mut GatewayState, svc: &IndexService, meta: IndexMetadata) -> Result<(), EsException> {
        state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())
            .map_err(|e| EsException::internal(format!("failed to apply the metadata of [{}]: {e}", svc.name())))?;
        *svc.metadata.lock().unwrap() = meta.clone();
        gateway.publish(&self.owned_with(&[meta]), &[]).map_err(publish_failed)
    }

    /// AllocationService.reroute over every index with unassigned
    /// primaries; `retry_failed` resets their failure counts first
    /// (RoutingNodes.resetFailedCounter).
    pub fn reroute_unassigned(&self, retry_failed: bool) -> Result<(), EsException> {
        for svc in self.all() {
            if svc.has_unassigned_primary() {
                self.allocate_unassigned(&svc, retry_failed)?;
            }
        }
        Ok(())
    }

    /// The reroute for the unassigned primaries of `svc`: each one the
    /// deciders let this node take is initialized under a new primary term
    /// and recovers, from its store here or an empty one; a recovery that
    /// fails leaves it ALLOCATION_FAILED once the retries are spent.
    pub fn allocate_unassigned(&self, svc: &Arc<IndexService>, retry_failed: bool) -> Result<(), EsException> {
        if svc.is_closed() {
            return Ok(());
        }
        let (enable, _) = svc.allocation_enable(&self.cluster_settings());
        let mut candidates: Vec<(u32, bool, &'static str)> = Vec::new();
        {
            let mut primaries = svc.primaries.lock().unwrap();
            for (id, p) in primaries.iter_mut().enumerate() {
                let Some(u) = p else { continue };
                if retry_failed {
                    u.failed_attempts = 0;
                }
                if u.failed_attempts >= MAX_RETRIES || !enable_allows_primary(enable, u.existing_store) {
                    u.allocation_status = "deciders_no";
                    continue;
                }
                candidates.push((id as u32, u.existing_store, u.priority));
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        // the shards load their search analyzers' resources before they
        // recover (without the cluster state lock: the hook searches)
        let hook = self.run_shard_start_hook(svc);
        let mut gateway = self.gateway.task();
        let mut meta = svc.metadata();
        if let Err(e) = hook {
            for _ in 0..MAX_RETRIES {
                meta.version += 1;
                for &(id, _, _) in &candidates {
                    meta.primary_terms[id as usize] += 1;
                }
            }
            let ids: Vec<u32> = candidates.iter().map(|c| c.0).collect();
            let existing = candidates.iter().all(|c| c.1);
            self.mark_failed(svc, &ids, &e, existing);
            return self.publish_index_metadata(&mut gateway, svc, meta);
        }
        // the primaries initialize under a new term
        meta.version += 1;
        for &(id, _, _) in &candidates {
            meta.primary_terms[id as usize] += 1;
        }
        self.publish_index_metadata(&mut gateway, svc, meta.clone())?;
        let mapping = svc.mapping();
        let engine_settings = index_engine_settings(&meta, &mapping)?;
        let merge_after_recovery = merges_after_recovery(&meta);
        let idle_after = crate::settings::search_idle_after(&|k| meta.setting(k).map(str::to_string));
        for &(id, existing_store, priority) in &candidates {
            let shard_path = svc.path.join(id.to_string());
            let term = meta.primary_terms[id as usize];
            let opened = if existing_store {
                let allocation_id = meta.in_sync_allocations.get(&(id as i32)).and_then(|ids| ids.first()).cloned();
                match allocation_id {
                    Some(allocation_id) => IndexShard::open(
                        &shard_path,
                        svc.uuid(),
                        &self.env.node_id,
                        &allocation_id,
                        term,
                        mapping.clone(),
                        engine_settings.clone(),
                        merge_after_recovery,
                        priority,
                    )
                    .map(|s| (s, None)),
                    None => Err(format!("no in-sync copy of shard {id}").into()),
                }
            } else {
                let allocation_id = random_base64_uuid();
                let _ = std::fs::remove_dir_all(&shard_path);
                IndexShard::create_with_term(
                    &shard_path,
                    svc.uuid(),
                    &self.env.node_id,
                    &allocation_id,
                    term,
                    mapping.clone(),
                    engine_settings.clone(),
                    true,
                    priority,
                )
                .map(|s| (s, Some(allocation_id)))
            };
            let (mut shard, allocation_id) =
                opened.map_err(|e| EsException::internal(format!("failed to recover [{}][{id}]: {e}", svc.name())))?;
            shard.set_search_idle_after(idle_after);
            *svc.shards[id as usize].shard.lock().unwrap() = Some(shard);
            svc.primaries.lock().unwrap()[id as usize] = None;
            if let Some(allocation_id) = allocation_id {
                meta.in_sync_allocations.insert(id as i32, vec![allocation_id]);
            }
        }
        // the shard-started task
        meta.version += 1;
        self.publish_index_metadata(&mut gateway, svc, meta)
    }
}

/// UnassignedInfo.details of a primary whose recovery failed: the shard
/// failure's message, then the failure (Elasticsearch renders its Java
/// stack trace; DIVERGENCES D-0126).
fn failure_details(node_id: &str, index: &str, shard: u32, e: &EsException) -> String {
    format!(
        "failed shard on node [{node_id}]: failed recovery, failure [{index}][{shard}]: Recovery failed; \
         failed to recover from gateway; {}: {}",
        e.error_type, e.reason
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_enable_decider_on_primaries() {
        assert!(enable_allows_primary(Allocation::All, true));
        assert!(enable_allows_primary(Allocation::Primaries, true));
        assert!(enable_allows_primary(Allocation::NewPrimaries, false));
        assert!(!enable_allows_primary(Allocation::NewPrimaries, true));
        assert!(!enable_allows_primary(Allocation::None, false));
    }
}
