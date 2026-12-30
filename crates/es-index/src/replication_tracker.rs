// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/seqno/ReplicationTracker.java (primary mode: CheckpointState,
//     updateFromMaster, initiateTracking, markAllocationIdAsInSync,
//     updateLocalCheckpoint, updateGlobalCheckpointForShard,
//     computeGlobalCheckpoint, getRetentionLeases(expireLeases),
//     getMinimumReasonableRetainedSeqNo, renewPeerRecoveryRetentionLeases,
//     addRetentionLease, cloneRetentionLease, removeRetentionLease,
//     renewRetentionLease, addPeerRecoveryRetentionLeaseForSolePrimary)
//   index/seqno/RetentionLeaseNotFoundException.java,
//     RetentionLeaseAlreadyExistsException.java (messages)
//   index/IndexSettings.java (index.recovery.file_based_threshold default)
//
// What the primary knows about the shard's copies on other nodes: their
// local and global checkpoints, whether the primary replicates to them
// (tracked) and whether they count for the global checkpoint (in sync),
// and the retention leases of every copy. The primary's own checkpoints
// stay with its engine, which takes the floor the other in-sync copies
// put under the global checkpoint (engine.rs RemoteCopiesFloor).
//
// JVM artifact: the waiting of markAllocationIdAsInSync on the monitor
// until the copy's local checkpoint reaches the global checkpoint is
// replaced by the pending state the caller sees; the replication group
// listeners become the copies' state read back by the shard's users.

use std::collections::{BTreeMap, BTreeSet};

use es_codec::state_format::{RetentionLease, RetentionLeases};
use es_codec::translog_ops::UNASSIGNED_SEQ_NO;

use crate::engine::RemoteCopiesFloor;
use crate::errors::EsException;

/// ReplicationTracker.PEER_RECOVERY_RETENTION_LEASE_SOURCE
pub const PEER_RECOVERY_RETENTION_LEASE_SOURCE: &str = "peer recovery";
/// index.recovery.file_based_threshold default
pub const FILE_BASED_RECOVERY_THRESHOLD: f64 = 0.1;

/// ReplicationTracker.getPeerRecoveryRetentionLeaseId
pub fn peer_recovery_lease_id(node_id: &str) -> String {
    format!("peer_recovery/{node_id}")
}

/// RetentionLeaseNotFoundException
pub fn lease_not_found(id: &str) -> EsException {
    EsException::new("retention_lease_not_found_exception", format!("retention lease with ID [{id}] not found"), 404)
}

/// ReplicationTracker.CheckpointState
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointState {
    pub local_checkpoint: i64,
    pub global_checkpoint: i64,
    pub in_sync: bool,
    pub tracked: bool,
}

/// A copy of the shard as the routing table lists it, for the leases:
/// the node it is on and whether it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedCopy {
    pub node_id: String,
    pub allocation_id: String,
    pub started: bool,
}

/// The outcome of markAllocationIdAsInSync
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InSync {
    /// the copy counts for the global checkpoint from now on
    Marked,
    /// its local checkpoint is below the global checkpoint: it is marked
    /// once it reaches it (Elasticsearch waits for that)
    Pending,
}

/// The primary's view of the shard's copies on other nodes
#[derive(Debug, Clone, Default)]
pub struct ReplicationTracker {
    /// by allocation id: the copies initializing or in sync
    checkpoints: BTreeMap<String, CheckpointState>,
    /// copies waiting for their local checkpoint to reach the global one
    pending_in_sync: BTreeSet<String>,
    applied_cluster_state_version: i64,
    /// the copies on other nodes the routing table assigns, with this
    /// shard's started flag of the unassigned ones (allShardsStarted)
    assigned: Vec<AssignedCopy>,
    all_shards_started: bool,
    /// ReplicationGroup.version: bumped whenever the in-sync or tracked
    /// copies change
    replication_group_version: i64,
}

impl ReplicationTracker {
    pub fn checkpoints(&self) -> &BTreeMap<String, CheckpointState> {
        &self.checkpoints
    }

    pub fn replication_group_version(&self) -> i64 {
        self.replication_group_version
    }

    /// The copies on other nodes the routing table assigns
    pub fn assigned(&self) -> &[AssignedCopy] {
        &self.assigned
    }

    /// The version of the cluster state the copies were last taken from
    pub fn applied_cluster_state_version(&self) -> i64 {
        self.applied_cluster_state_version
    }

    /// ReplicationTracker.pendingInSync: a copy waits for its local
    /// checkpoint to reach the global one
    pub fn pending_in_sync(&self) -> bool {
        !self.pending_in_sync.is_empty()
    }

    /// The tracked copies: those the primary replicates to
    pub fn tracked(&self) -> impl Iterator<Item = &String> {
        self.checkpoints.iter().filter(|(_, c)| c.tracked).map(|(id, _)| id)
    }

    /// updateFromMaster before activatePrimaryMode (the first state a
    /// primary applies): every other in-sync copy enters in sync, untracked,
    /// its checkpoints unknown until it answers or is marked stale
    pub fn seed_in_sync(&mut self, in_sync_ids: &BTreeSet<String>, own_allocation_id: &str) {
        for id in in_sync_ids.iter().filter(|id| *id != own_allocation_id) {
            self.checkpoints.entry(id.clone()).or_insert(CheckpointState {
                local_checkpoint: UNASSIGNED_SEQ_NO,
                global_checkpoint: UNASSIGNED_SEQ_NO,
                in_sync: true,
                tracked: false,
            });
        }
    }

    /// updateFromMaster in primary mode, for the copies on other nodes:
    /// entries no longer initializing or in sync are dropped, new
    /// initializing ones start untracked with unknown checkpoints.
    /// `assigned` lists the copies on other nodes the routing table
    /// assigns; `all_started` is IndexShardRoutingTable.allShardsStarted.
    pub fn update_from_master(
        &mut self,
        cluster_state_version: i64,
        in_sync_ids: &BTreeSet<String>,
        assigned: Vec<AssignedCopy>,
        all_started: bool,
    ) -> bool {
        if cluster_state_version <= self.applied_cluster_state_version {
            return false;
        }
        let initializing: BTreeSet<String> =
            assigned.iter().filter(|c| !c.started).map(|c| c.allocation_id.clone()).collect();
        let before = self.checkpoints.len();
        self.checkpoints.retain(|aid, _| in_sync_ids.contains(aid) || initializing.contains(aid));
        let removed = self.checkpoints.len() != before;
        for id in &initializing {
            if !self.checkpoints.contains_key(id) {
                let in_sync = in_sync_ids.contains(id);
                self.checkpoints.insert(
                    id.clone(),
                    CheckpointState {
                        local_checkpoint: UNASSIGNED_SEQ_NO,
                        global_checkpoint: UNASSIGNED_SEQ_NO,
                        in_sync,
                        tracked: in_sync,
                    },
                );
            }
        }
        if removed {
            let checkpoints = &self.checkpoints;
            self.pending_in_sync.retain(|id| checkpoints.contains_key(id));
        }
        self.applied_cluster_state_version = cluster_state_version;
        self.assigned = assigned;
        self.all_shards_started = all_started;
        self.replication_group_version += 1;
        removed
    }

    /// initiateTracking: the primary replicates to the copy from now on
    pub fn initiate_tracking(&mut self, allocation_id: &str) -> Result<(), EsException> {
        let cps = self.checkpoints.get_mut(allocation_id).ok_or_else(|| {
            EsException::java("illegal_state_exception", "no local checkpoint tracking information available")
        })?;
        cps.tracked = true;
        self.replication_group_version += 1;
        Ok(())
    }

    /// markAllocationIdAsInSync against the primary's current global
    /// checkpoint
    pub fn mark_in_sync(&mut self, allocation_id: &str, local_checkpoint: i64, global_checkpoint: i64) -> Result<InSync, EsException> {
        let cps = self.checkpoints.get_mut(allocation_id).ok_or_else(|| {
            EsException::java(
                "illegal_state_exception",
                format!("no local checkpoint tracking information available for {allocation_id}"),
            )
        })?;
        if local_checkpoint > cps.local_checkpoint {
            cps.local_checkpoint = local_checkpoint;
        }
        if cps.local_checkpoint < global_checkpoint {
            self.pending_in_sync.insert(allocation_id.to_string());
            return Ok(InSync::Pending);
        }
        cps.in_sync = true;
        self.replication_group_version += 1;
        Ok(InSync::Marked)
    }

    /// updateLocalCheckpoint for a copy on another node: a pending copy
    /// whose local checkpoint reached the global checkpoint is in sync
    pub fn update_local_checkpoint(&mut self, allocation_id: &str, local_checkpoint: i64, global_checkpoint: i64) {
        let Some(cps) = self.checkpoints.get_mut(allocation_id) else { return };
        if local_checkpoint > cps.local_checkpoint {
            cps.local_checkpoint = local_checkpoint;
        }
        if self.pending_in_sync.contains(allocation_id) && cps.local_checkpoint >= global_checkpoint {
            self.pending_in_sync.remove(allocation_id);
            cps.in_sync = true;
            self.replication_group_version += 1;
        }
    }

    /// updateGlobalCheckpointForShard: what the primary knows of a copy's
    /// global checkpoint
    pub fn update_global_checkpoint_for_shard(&mut self, allocation_id: &str, global_checkpoint: i64) {
        if let Some(cps) = self.checkpoints.get_mut(allocation_id) {
            if global_checkpoint > cps.global_checkpoint {
                cps.global_checkpoint = global_checkpoint;
            }
        }
    }

    /// computeGlobalCheckpoint over the copies on other nodes: the floor
    /// they put under the primary's own local checkpoint
    pub fn floor(&self) -> RemoteCopiesFloor {
        if !self.pending_in_sync.is_empty() {
            return RemoteCopiesFloor::Unknown;
        }
        let mut floor = None;
        for cps in self.checkpoints.values().filter(|c| c.in_sync) {
            if cps.local_checkpoint == UNASSIGNED_SEQ_NO {
                return RemoteCopiesFloor::Unknown;
            }
            floor = Some(floor.map_or(cps.local_checkpoint, |f: i64| f.min(cps.local_checkpoint)));
        }
        floor.map_or(RemoteCopiesFloor::None, RemoteCopiesFloor::At)
    }

    /// getRetentionLeases(expireLeases = true): peer-recovery leases of
    /// copies no longer assigned expire once every copy started, or when
    /// they retain history from before what a file-based recovery would
    /// copy anyway; every other lease expires after the lease period.
    /// `own_node_id` is the primary's node; `safe_commit` its safe
    /// commit's local checkpoint and SegmentInfos.totalMaxDoc.
    pub fn expire_leases(
        &self,
        leases: &mut RetentionLeases,
        own_node_id: &str,
        primary_term: i64,
        now: i64,
        lease_period_ms: i64,
        safe_commit: (i64, i64),
    ) -> bool {
        let current: BTreeSet<String> = std::iter::once(peer_recovery_lease_id(own_node_id))
            .chain(self.assigned.iter().map(|c| peer_recovery_lease_id(&c.node_id)))
            .collect();
        let minimum_reasonable = if self.all_shards_started {
            0
        } else {
            // getMinimumReasonableRetainedSeqNo
            let (local_checkpoint, doc_count) = safe_commit;
            local_checkpoint + 1 - (doc_count as f64 * FILE_BASED_RECOVERY_THRESHOLD).ceil().round() as i64
        };
        let before = leases.leases.len();
        leases.leases.retain(|l| {
            if l.source == PEER_RECOVERY_RETENTION_LEASE_SOURCE {
                if current.contains(&l.id) {
                    return true;
                }
                if self.all_shards_started || l.retaining_sequence_number < minimum_reasonable {
                    return false;
                }
            }
            now - l.timestamp <= lease_period_ms
        });
        if leases.leases.len() == before {
            return false;
        }
        leases.version += 1;
        leases.primary_term = primary_term;
        true
    }

    /// renewPeerRecoveryRetentionLeases: when any assigned copy's lease is
    /// half the lease period old or retains no more than that copy's
    /// global checkpoint, each assigned copy's lease moves up to its
    /// global checkpoint + 1. The primary's own global checkpoint is
    /// `own_global_checkpoint`.
    pub fn renew_peer_recovery_leases(
        &self,
        leases: &mut RetentionLeases,
        own_node_id: &str,
        own_global_checkpoint: i64,
        primary_term: i64,
        now: i64,
        lease_period_ms: i64,
    ) {
        let renewal_time = now - lease_period_ms / 2;
        let copies: Vec<(String, i64)> = std::iter::once((own_node_id.to_string(), own_global_checkpoint))
            .chain(self.assigned.iter().map(|c| {
                let gcp = self.checkpoints.get(&c.allocation_id).map_or(UNASSIGNED_SEQ_NO, |s| s.global_checkpoint);
                (c.node_id.clone(), gcp)
            }))
            .collect();
        let renewal_needed = copies.iter().any(|(node, gcp)| {
            let id = peer_recovery_lease_id(node);
            leases.leases.iter().find(|l| l.id == id).is_some_and(|l| l.timestamp <= renewal_time || l.retaining_sequence_number <= *gcp)
        });
        if !renewal_needed {
            return;
        }
        for (node, gcp) in copies {
            let id = peer_recovery_lease_id(&node);
            let Some(lease) = leases.leases.iter().find(|l| l.id == id).cloned() else { continue };
            let new_retained = (gcp + 1).max(0);
            if lease.retaining_sequence_number <= new_retained {
                // renewRetentionLease: the renewed lease moves to the end
                leases.leases.retain(|l| l.id != id);
                leases.leases.push(RetentionLease {
                    id,
                    retaining_sequence_number: new_retained,
                    timestamp: now,
                    source: PEER_RECOVERY_RETENTION_LEASE_SOURCE.to_string(),
                });
                leases.version += 1;
                leases.primary_term = primary_term;
            }
        }
    }
}

/// innerAddRetentionLease
pub fn add_lease(
    leases: &mut RetentionLeases,
    id: String,
    retaining_sequence_number: i64,
    source: &str,
    primary_term: i64,
    now: i64,
) -> Result<RetentionLease, EsException> {
    if leases.leases.iter().any(|l| l.id == id) {
        // RetentionLeaseAlreadyExistsException
        return Err(EsException::new(
            "retention_lease_already_exists_exception",
            format!("retention lease with ID [{id}] already exists"),
            409,
        ));
    }
    let lease = RetentionLease { id, retaining_sequence_number, timestamp: now, source: source.to_string() };
    leases.leases.push(lease.clone());
    leases.version += 1;
    leases.primary_term = primary_term;
    Ok(lease)
}

/// addPeerRecoveryRetentionLease: a lease for the copy on `node_id`
/// retaining from `global_checkpoint` + 1
pub fn add_peer_recovery_lease(
    leases: &mut RetentionLeases,
    node_id: &str,
    global_checkpoint: i64,
    primary_term: i64,
    now: i64,
) -> Result<RetentionLease, EsException> {
    let id = peer_recovery_lease_id(node_id);
    add_lease(leases, id, global_checkpoint + 1, PEER_RECOVERY_RETENTION_LEASE_SOURCE, primary_term, now)
}

/// cloneLocalPeerRecoveryRetentionLease: the primary's own peer-recovery
/// lease copied for the copy on `node_id`
pub fn clone_local_peer_recovery_lease(
    leases: &mut RetentionLeases,
    own_node_id: &str,
    node_id: &str,
    primary_term: i64,
    now: i64,
) -> Result<RetentionLease, EsException> {
    let source_id = peer_recovery_lease_id(own_node_id);
    let source = leases.leases.iter().find(|l| l.id == source_id).cloned().ok_or_else(|| lease_not_found(&source_id))?;
    add_lease(leases, peer_recovery_lease_id(node_id), source.retaining_sequence_number, &source.source, primary_term, now)
}

/// removePeerRecoveryRetentionLease
pub fn remove_peer_recovery_lease(leases: &mut RetentionLeases, node_id: &str, primary_term: i64) -> Result<(), EsException> {
    let id = peer_recovery_lease_id(node_id);
    if !leases.leases.iter().any(|l| l.id == id) {
        return Err(lease_not_found(&id));
    }
    leases.leases.retain(|l| l.id != id);
    leases.version += 1;
    leases.primary_term = primary_term;
    Ok(())
}

/// addPeerRecoveryRetentionLeaseForSolePrimary: the copy's own
/// peer-recovery lease, unless it holds one. It retains from the copy's
/// known persisted global checkpoint + 1, and at activation (the end of
/// recovery, before any replication response) that knowledge is still
/// UNASSIGNED_SEQ_NO: the lease retains from 0, also when a restarted or
/// reopened copy has operations.
pub fn add_sole_primary_lease(leases: &mut RetentionLeases, node_id: &str, primary_term: i64, now: i64) {
    let id = peer_recovery_lease_id(node_id);
    if !leases.leases.iter().any(|l| l.id == id) {
        leases.leases.push(RetentionLease {
            id,
            retaining_sequence_number: (UNASSIGNED_SEQ_NO + 1).max(0),
            timestamp: now,
            source: PEER_RECOVERY_RETENTION_LEASE_SOURCE.to_string(),
        });
        leases.version += 1;
        leases.primary_term = primary_term;
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn leases() -> RetentionLeases {
        RetentionLeases { primary_term: 1, version: 0, leases: Vec::new() }
    }

    fn copy(node: &str, aid: &str, started: bool) -> AssignedCopy {
        AssignedCopy { node_id: node.into(), allocation_id: aid.into(), started }
    }

    #[test]
    fn a_primary_starts_with_its_in_sync_copies_unknown_until_they_answer() {
        let mut t = ReplicationTracker::default();
        let in_sync: BTreeSet<String> = ["p", "gone", "back"].iter().map(|s| s.to_string()).collect();
        t.seed_in_sync(&in_sync, "p");
        t.update_from_master(5, &in_sync, vec![copy("n1", "back", true)], false);
        assert_eq!(t.checkpoints().keys().collect::<Vec<_>>(), ["back", "gone"]);
        assert!(t.checkpoints().values().all(|c| c.in_sync && !c.tracked && c.local_checkpoint == UNASSIGNED_SEQ_NO));
        // an in-sync copy with an unknown checkpoint holds the global one
        assert_eq!(t.floor(), RemoteCopiesFloor::Unknown);
        assert_eq!(t.tracked().count(), 0);
        // marked stale: the master's next state drops it
        let in_sync: BTreeSet<String> = ["p", "back"].iter().map(|s| s.to_string()).collect();
        t.update_from_master(6, &in_sync, vec![copy("n1", "back", true)], false);
        t.update_local_checkpoint("back", 7, 7);
        assert_eq!(t.floor(), RemoteCopiesFloor::At(7));
    }

    #[test]
    fn a_recovering_copy_is_tracked_then_in_sync_and_holds_the_global_checkpoint() {
        let mut t = ReplicationTracker::default();
        assert_eq!(t.floor(), RemoteCopiesFloor::None);
        t.update_from_master(1, &BTreeSet::new(), vec![copy("n2", "r1", false)], false);
        assert!(!t.checkpoints()["r1"].tracked && t.floor() == RemoteCopiesFloor::None);
        t.initiate_tracking("r1").unwrap();
        assert_eq!(t.tracked().collect::<Vec<_>>(), ["r1"]);
        // below the global checkpoint: pending, which holds the checkpoint
        assert_eq!(t.mark_in_sync("r1", 3, 5).unwrap(), InSync::Pending);
        assert_eq!(t.floor(), RemoteCopiesFloor::Unknown);
        t.update_local_checkpoint("r1", 5, 5);
        assert!(t.checkpoints()["r1"].in_sync);
        assert_eq!(t.floor(), RemoteCopiesFloor::At(5));
        assert_eq!(t.mark_in_sync("r1", 9, 5).unwrap(), InSync::Marked);
        assert_eq!(t.floor(), RemoteCopiesFloor::At(9));
        // an older cluster state is ignored; a copy no longer listed drops
        assert!(!t.update_from_master(1, &BTreeSet::new(), Vec::new(), true));
        assert!(t.update_from_master(2, &BTreeSet::new(), Vec::new(), true));
        assert!(t.checkpoints().is_empty());
        let e = t.initiate_tracking("r1").unwrap_err();
        assert_eq!(e.reason, "no local checkpoint tracking information available");
    }

    #[test]
    fn peer_recovery_leases_are_added_cloned_and_removed() {
        let mut l = leases();
        add_sole_primary_lease(&mut l, "n1", 1, 10);
        let lease = add_peer_recovery_lease(&mut l, "n2", 6, 1, 20).unwrap();
        assert_eq!((lease.id.as_str(), lease.retaining_sequence_number), ("peer_recovery/n2", 7));
        let e = add_peer_recovery_lease(&mut l, "n2", 6, 1, 20).unwrap_err();
        assert_eq!(e.reason, "retention lease with ID [peer_recovery/n2] already exists");
        remove_peer_recovery_lease(&mut l, "n2", 1).unwrap();
        assert_eq!(remove_peer_recovery_lease(&mut l, "n2", 1).unwrap_err().reason, "retention lease with ID [peer_recovery/n2] not found");
        let cloned = clone_local_peer_recovery_lease(&mut l, "n1", "n3", 1, 30).unwrap();
        assert_eq!((cloned.retaining_sequence_number, cloned.timestamp), (0, 30));
        assert_eq!(l.version, 4);
    }

    #[test]
    fn unused_peer_recovery_leases_expire_as_the_routing_allows() {
        let period = 1000;
        let mut t = ReplicationTracker::default();
        let mut l = leases();
        add_sole_primary_lease(&mut l, "n1", 1, 0);
        add_peer_recovery_lease(&mut l, "gone", 10, 1, 0).unwrap();
        add_peer_recovery_lease(&mut l, "n2", -1, 1, 0).unwrap();
        // a replica unassigned: the lease of a copy no longer assigned
        // stays while it retains a reasonable history (safe commit at 9 of
        // 20 documents: from 10 - 2 = 8 on)
        t.update_from_master(1, &BTreeSet::new(), vec![copy("n2", "r1", false)], false);
        assert!(!t.expire_leases(&mut l, "n1", 1, 10, period, (9, 20)));
        assert!(t.expire_leases(&mut l, "n1", 1, 10, period, (30, 20)));
        assert_eq!(l.leases.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["peer_recovery/n1", "peer_recovery/n2"]);
        // every copy started: unused peer-recovery leases go at once
        add_peer_recovery_lease(&mut l, "gone", 50, 1, 10).unwrap();
        t.update_from_master(2, &BTreeSet::from(["r1".to_string()]), vec![copy("n2", "r1", true)], true);
        assert!(t.expire_leases(&mut l, "n1", 1, 10, period, (0, 0)));
        assert_eq!(l.leases.len(), 2);
    }

    #[test]
    fn peer_recovery_leases_renew_up_to_each_copy_s_global_checkpoint() {
        let mut t = ReplicationTracker::default();
        let mut l = leases();
        add_sole_primary_lease(&mut l, "n1", 1, 100);
        add_peer_recovery_lease(&mut l, "n2", 4, 1, 100).unwrap();
        t.update_from_master(1, &BTreeSet::new(), vec![copy("n2", "r1", false)], false);
        t.update_global_checkpoint_for_shard("r1", 7);
        // the replica's lease retains no more than its global checkpoint
        t.renew_peer_recovery_leases(&mut l, "n1", 9, 1, 200, 1000);
        let retained: Vec<(&str, i64, i64)> =
            l.leases.iter().map(|x| (x.id.as_str(), x.retaining_sequence_number, x.timestamp)).collect();
        assert_eq!(retained, [("peer_recovery/n1", 10, 200), ("peer_recovery/n2", 8, 200)]);
    }
}
