// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/shard/IndexShard.java
//     (persistMetadata, scheduledRefresh, isSearchIdle, ensureShardSearchActive,
//      afterWriteOperation, flushOnIdle, syncRetentionLeases, postRecovery,
//      triggerPendingMerges)
//   server/src/main/java/org/elasticsearch/indices/PostRecoveryMerger.java
//     (maybeMergeAfterRecovery: which recovered copies merge)
//   server/src/main/java/org/elasticsearch/index/seqno/ReplicationTracker.java
//     (addPeerRecoveryRetentionLeaseForSolePrimary, renewPeerRecoveryRetentionLeases,
//      renewRetentionLease, getRetentionLeases(expire), persistRetentionLeases)
//   server/src/main/java/org/elasticsearch/index/seqno/RetentionLeases.java (EMPTY, supersedes)
//   server/src/main/java/org/elasticsearch/index/shard/StoreRecovery.java (empty store: persist leases;
//     recoverFromLocalShards)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (search idle, lease period defaults)
//   server/src/main/java/org/elasticsearch/index/engine/NoOpEngine.java (trimUnreferencedTranslogFiles),
//   server/src/main/java/org/elasticsearch/index/engine/ReadOnlyEngine.java (translogStats,
//     getHistoryUUID, getMaxSeqNoOfUpdatesOrDeletes): closed shards
//   server/src/main/java/org/elasticsearch/indices/IndexingMemoryController.java (shard_inactive_time)
//   server/src/main/java/org/elasticsearch/index/seqno/RetentionLeaseBackgroundSyncAction.java (a
//     replication action: the global checkpoint updated after the sync)
//   server/src/main/java/org/elasticsearch/index/shard/InternalIndexingStats.java (postIndex on a failed IndexResult)
//
// One primary shard copy on this node: the engine plus the state around it
// that Elasticsearch keeps per shard. The shard writes `_state/state-N.st`
// (primary flag, index UUID, allocation id) whenever it is (re)assigned,
// persists `retention-leases-N.st` when the leases change, and decides when
// to refresh (a scheduled refresh is skipped while the shard is search idle
// unless the refresh interval was set explicitly) and when to flush (after
// writes when the translog thresholds are crossed, and once when the shard
// turns inactive).
//
// The copies on other nodes, and the leases kept for them, are followed by
// replication_tracker.rs. Scope limit: the timers are driven by the node's
// scheduler (indices.rs) instead of thread pools.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_codec::state_format::{
    self, RetentionLease, RetentionLeases, ShardStateMetadata, RETENTION_LEASES_PREFIX, SHARD_STATE_PREFIX,
};
use core_codec_lucene::segment_infos;
use es_data::mapping::Mapping;

use crate::engine::{
    lock_index_dir, BoxErr, Engine, EngineError, EngineSettings, IndexOp, IndexResult, Scope, WriteOp, WriteResult,
    INDEX_DIR, LOCAL_CHECKPOINT_KEY, TRANSLOG_DIR, TRANSLOG_UUID_KEY,
};
use crate::recovery_state::{RecoverySourceType, RecoveryState, Stage, SnapshotSource};
use crate::shard_metrics::{OpOutcome, ShardMetrics};
use crate::translog::Translog;

/// IndexingOperationListener.postIndex / postDelete for an operation on
/// the primary (operations replayed from the translog never come here:
/// their recovery origin is not counted). The time runs from before the
/// document's parse, as from Engine.Operation.startTime.
fn record_write(metrics: &ShardMetrics, delete: bool, took: Duration, result: Result<(), &EngineError>) {
    if delete {
        metrics.post_delete(took, result.is_ok());
        return;
    }
    match result {
        Ok(()) => metrics.post_index(took, OpOutcome::Success),
        Err(EngineError::VersionConflict { .. }) => metrics.post_index(took, OpOutcome::Failure { version_conflict: true }),
        // an IndexResult failure (InternalEngine.IndexingStrategy.failAsOCCNotSupported)
        Err(EngineError::Internal(_) | EngineError::OccNotSupported | EngineError::Analysis(_)) => {
            metrics.post_index(took, OpOutcome::Failure { version_conflict: false })
        }
        // IndexShard.applyIndexOperation returns before index(engine, op)
        // when the parse fails or asks for a mapping update: no listener
        // sees the operation
        Err(_) => metrics.indexing.index_current.dec(1),
    }
}

/// IndexSettings.INDEX_SEARCH_IDLE_AFTER default
pub const SEARCH_IDLE_AFTER: Duration = Duration::from_secs(30);
/// index.soft_deletes.retention_lease.period default
pub const RETENTION_LEASE_PERIOD_MS: i64 = 12 * 60 * 60 * 1000;
/// indices.memory.shard_inactive_time default
pub const SHARD_INACTIVE_TIME: Duration = Duration::from_secs(5 * 60);
pub use crate::replication_tracker::{peer_recovery_lease_id, PEER_RECOVERY_RETENTION_LEASE_SOURCE};
use crate::errors::EsException;
pub use crate::replication_tracker::{AssignedCopy, InSync, ReplicationTracker};
use crate::replication_tracker::add_sole_primary_lease;

pub fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// RetentionLeases.supersedes
fn supersedes(a: &RetentionLeases, b: &RetentionLeases) -> bool {
    a.primary_term > b.primary_term || (a.primary_term == b.primary_term && a.version > b.version)
}

pub struct IndexShard {
    pub engine: Engine,
    shard_path: PathBuf,
    node_id: String,
    allocation_id: String,
    leases: RetentionLeases,
    persisted_leases: RetentionLeases,
    /// the copies on other nodes
    tracker: ReplicationTracker,
    last_searcher_access: Instant,
    /// index.search.idle.after
    search_idle_after: Duration,
    /// pendingRefreshLocation: a scheduled refresh was skipped while the
    /// writes up to this sequence number were not searchable yet (the last
    /// write location then, kept as its seq_no)
    refresh_pending: Option<i64>,
    /// IndexShard.active: set by writes, cleared by flushOnIdle
    active: bool,
    last_write: Instant,
    /// the store recovery that started the copy
    recovery: RecoveryState,
}

thread_local! {
    static FLUSH_AFTER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REPLICATED_WRITES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While held, this thread's writes are replicated by the caller to the
/// copies on other nodes (the shard bulk's replication operation), so a
/// shard with tracked copies takes them; every other write to such a
/// shard is refused.
pub struct ReplicatedWrites {
    before: bool,
}

pub fn replicated_writes() -> ReplicatedWrites {
    ReplicatedWrites { before: REPLICATED_WRITES.with(|r| r.replace(true)) }
}

impl Drop for ReplicatedWrites {
    fn drop(&mut self) {
        REPLICATED_WRITES.with(|r| r.set(self.before));
    }
}

/// Asks the shard this thread writes to for a flush once the request's
/// operations are written: a document whose parse fetched other
/// documents (a percolator query's terms lookup or indexed shape) is
/// committed at once, so that no translog replay, which runs before the
/// node can serve the fetch, parses it again. (ES fetches again on
/// replay, and fails the shard's recovery when the fetch fails.)
pub fn request_flush_after_write() {
    FLUSH_AFTER_WRITE.with(|f| f.set(true));
}

impl IndexShard {
    /// A new, empty primary (StoreRecovery from an empty store).
    /// `merge_after_recovery`: PostRecoveryMerger applies (see
    /// trigger_pending_merges).
    pub fn create(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
    ) -> Result<IndexShard, BoxErr> {
        Self::create_with_term(shard_path, index_uuid, node_id, allocation_id, 1, mapping, settings, merge_after_recovery, "UNASSIGNED_NEW_PRIMARY")
    }

    /// A new, empty primary under `primary_term` (an empty-store primary
    /// allocated after its earlier attempts failed or were not allowed),
    /// `priority` its routing's RecoveryPriority.
    #[allow(clippy::too_many_arguments)]
    pub fn create_with_term(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
        priority: &'static str,
    ) -> Result<IndexShard, BoxErr> {
        // the primary of a new index (IndexRoutingTable.initializeAsNew)
        let mut recovery = RecoveryState::start(RecoverySourceType::EmptyStore, priority);
        std::fs::create_dir_all(shard_path)?;
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        // prepareForIndexRecovery; an empty store has no file details
        recovery.set_stage(Stage::Index);
        // maybeCheckIndex, then the translog stage: Engine::create makes
        // the empty store and translog and opens the engine on them
        recovery.set_stage(Stage::VerifyIndex);
        recovery.set_stage(Stage::Translog);
        let engine = Engine::create(shard_path, primary_term, mapping, settings)?;
        let replayed = engine.translog_recovery();
        recovery.set_translog(replayed.total_operations, replayed.recovered_operations);
        // RetentionLeases.EMPTY, persisted by the empty-store recovery
        let empty = RetentionLeases { primary_term, version: 0, leases: Vec::new() };
        state_format::write_and_cleanup(RETENTION_LEASES_PREFIX, shard_path, &empty.to_bytes())?;
        let mut shard = Self::with_engine(engine, shard_path, node_id, allocation_id, empty.clone(), empty, recovery);
        shard.finish_recovery(merge_after_recovery)?;
        Ok(shard)
    }

    /// StoreRecovery.recoverFromRepository for a primary restored from a
    /// snapshot under `primary_term`: `restore_files` fills the copy's
    /// (empty) index directory from the repository and returns the files it
    /// wrote (physical name, length); then the files the snapshot does not
    /// hold go (FileRestoreContext.afterRestore), the store gets a new
    /// history and an empty translog (bootstrap), empty retention leases are
    /// persisted, and the engine opens as after a store recovery.
    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
        source: SnapshotSource,
        restore_files: &mut dyn FnMut(&Path) -> Result<Vec<(String, i64)>, BoxErr>,
    ) -> Result<IndexShard, BoxErr> {
        // the primary of a restored index (addAsNewRestore / addAsRestore):
        // its unassigned info is a restore's, not a new index's
        let mut recovery = RecoveryState::start(RecoverySourceType::Snapshot, "UNASSIGNED_EXPECTED");
        recovery.snapshot = Some(source);
        Self::recover_filled(
            shard_path,
            index_uuid,
            node_id,
            allocation_id,
            primary_term,
            mapping,
            settings,
            merge_after_recovery,
            recovery,
            restore_files,
        )
    }

    /// StoreRecovery.recoverFromLocalShards for the primary of a shrunk,
    /// split or cloned index under `primary_term`: `add_indices` fills the
    /// copy's (empty) index directory from the source shards (addIndices:
    /// their segments, the split's deletes, a commit with the sources'
    /// maximum sequence number) and returns the files it wrote; then the
    /// store gets a new history and an empty translog (bootstrap), empty
    /// retention leases are persisted, the engine opens, and a merge does
    /// the housekeeping on the copied segments (forceMerge(false, -1):
    /// IndexWriter.maybeMerge).
    #[allow(clippy::too_many_arguments)]
    pub fn recover_from_local_shards(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        add_indices: &mut dyn FnMut(&Path) -> Result<Vec<(String, i64)>, BoxErr>,
    ) -> Result<IndexShard, BoxErr> {
        // IndexRoutingTable.initializeAsNew of an index recovering from
        // another (LocalShardsRecoverySource)
        let mut recovery = RecoveryState::start(RecoverySourceType::LocalShards, "UNASSIGNED_NEW_PRIMARY");
        let index_dir = shard_path.join(INDEX_DIR);
        if shard_path.exists() {
            std::fs::remove_dir_all(shard_path)?;
        }
        std::fs::create_dir_all(&index_dir)?;
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        recovery.set_stage(Stage::Index);
        let copied = add_indices(&index_dir)?;
        recovery.add_reused_files(&copied);
        Self::bootstrapped(shard_path, node_id, allocation_id, primary_term, mapping, settings, true, recovery)
    }

    /// A primary whose empty store `fill` fills: the files it does not
    /// list go, the store is bootstrapped (new history, empty translog),
    /// empty retention leases are persisted and the engine opens.
    #[allow(clippy::too_many_arguments)]
    fn recover_filled(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
        mut recovery: RecoveryState,
        restore_files: &mut dyn FnMut(&Path) -> Result<Vec<(String, i64)>, BoxErr>,
    ) -> Result<IndexShard, BoxErr> {
        let index_dir = shard_path.join(INDEX_DIR);
        if shard_path.exists() {
            std::fs::remove_dir_all(shard_path)?;
        }
        std::fs::create_dir_all(&index_dir)?;
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        // prepareForIndexRecovery
        recovery.set_stage(Stage::Index);
        let files = restore_files(&index_dir)?;
        recovery.add_restored_files(&files);
        // afterRestore: what the snapshot does not hold goes
        for e in std::fs::read_dir(&index_dir)? {
            let name = e?.file_name().to_string_lossy().into_owned();
            if name != "write.lock" && !files.iter().any(|(f, _)| *f == name) {
                std::fs::remove_file(index_dir.join(&name))?;
            }
        }
        Self::bootstrapped(shard_path, node_id, allocation_id, primary_term, mapping, settings, merge_after_recovery, recovery)
    }

    /// StoreRecovery.bootstrap of a filled store (a new history, an empty
    /// translog), empty retention leases, then the engine opens.
    #[allow(clippy::too_many_arguments)]
    fn bootstrapped(
        shard_path: &Path,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
        mut recovery: RecoveryState,
    ) -> Result<IndexShard, BoxErr> {
        Engine::bootstrap_restored(shard_path, primary_term, mapping.clone(), &settings)?;
        // writeEmptyRetentionLeasesFile
        let empty = RetentionLeases { primary_term, version: 0, leases: Vec::new() };
        state_format::write_and_cleanup(RETENTION_LEASES_PREFIX, shard_path, &empty.to_bytes())?;
        recovery.set_stage(Stage::VerifyIndex);
        recovery.set_stage(Stage::Translog);
        let engine = Engine::open(shard_path, primary_term, mapping, settings)?;
        let replayed = engine.translog_recovery();
        recovery.set_translog(replayed.total_operations, replayed.recovered_operations);
        let loaded = load_leases(shard_path)?;
        let mut shard = Self::with_engine(engine, shard_path, node_id, allocation_id, loaded.clone(), loaded, recovery);
        shard.finish_recovery(merge_after_recovery)?;
        Ok(shard)
    }

    /// Reopen an existing copy as primary under `primary_term` (a node
    /// restart or an index opened again: the copy keeps its allocation id).
    /// `merge_after_recovery`: PostRecoveryMerger applies (see
    /// trigger_pending_merges). `priority`: the RecoveryPriority of the
    /// copy's routing.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
        merge_after_recovery: bool,
        priority: &'static str,
    ) -> Result<IndexShard, BoxErr> {
        let mut recovery = RecoveryState::start(RecoverySourceType::ExistingStore, priority);
        check_shard_state(shard_path, index_uuid)?;
        // a fresh IndexShard persists its routing (currentRouting == null)
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        recovery.set_stage(Stage::Index);
        recovery.add_commit_files(&shard_path.join(INDEX_DIR))?;
        recovery.set_stage(Stage::VerifyIndex);
        recovery.set_stage(Stage::Translog);
        let engine = Engine::open(shard_path, primary_term, mapping, settings)?;
        let replayed = engine.translog_recovery();
        recovery.set_translog(replayed.total_operations, replayed.recovered_operations);
        let loaded = load_leases(shard_path)?;
        let mut shard = Self::with_engine(engine, shard_path, node_id, allocation_id, loaded.clone(), loaded, recovery);
        shard.finish_recovery(merge_after_recovery)?;
        Ok(shard)
    }

    /// The end of a store recovery as Elasticsearch sequences it:
    /// IndexShard.postRecovery refreshes; the recovery listener then queues
    /// the post-recovery merge (PostRecoveryMerger, run at once on the
    /// force_merge pool) and reports the copy started; the master marks it
    /// started, and applying that state activates primary mode, which adds
    /// the copy's peer-recovery lease when the leases read from disk lack
    /// it. The merge normally runs before that cluster state is applied, so
    /// it sees only the leases read from disk (none after an empty-store
    /// recovery): a soft delete only that new lease would retain can be
    /// merged away. This node takes that order every time.
    fn finish_recovery(&mut self, merge_after_recovery: bool) -> Result<(), EngineError> {
        self.publish_leases_to_engine();
        // IndexShard.finalizeRecovery ("recovery_finalization")
        self.recovery.set_stage(Stage::Finalize);
        self.engine.refresh(Scope::External)?;
        self.post_recovery()?;
        // postRecovery: the recovery is done once the shard is refreshed
        self.recovery.set_stage(Stage::Done);
        if merge_after_recovery {
            self.trigger_pending_merges();
        }
        self.activate_primary_mode();
        // the copy is started: load metrics count from here
        self.engine.metrics().shard_started();
        Ok(())
    }

    fn with_engine(
        engine: Engine,
        shard_path: &Path,
        node_id: &str,
        allocation_id: &str,
        leases: RetentionLeases,
        persisted_leases: RetentionLeases,
        recovery: RecoveryState,
    ) -> IndexShard {
        let now = Instant::now();
        IndexShard {
            engine,
            shard_path: shard_path.to_path_buf(),
            node_id: node_id.to_string(),
            allocation_id: allocation_id.to_string(),
            leases,
            persisted_leases,
            tracker: ReplicationTracker::default(),
            last_searcher_access: now,
            search_idle_after: SEARCH_IDLE_AFTER,
            refresh_pending: None,
            active: true,
            last_write: now,
            recovery,
        }
    }

    /// The shard's directory (ShardPath.getDataPath).
    pub fn path(&self) -> &Path {
        &self.shard_path
    }

    /// IndexShard.recoveryState: the store recovery that started the copy.
    pub fn recovery_state(&self) -> &RecoveryState {
        &self.recovery
    }

    /// The id of the node holding the copy.
    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    /// IndexShard.searchIdleTime: milliseconds since a searcher was last
    /// acquired.
    pub fn search_idle_time_millis(&self) -> i64 {
        self.last_searcher_access.elapsed().as_millis() as i64
    }

    pub fn allocation_id(&self) -> &str {
        &self.allocation_id
    }

    pub fn retention_leases(&self) -> &RetentionLeases {
        &self.leases
    }

    /// A write that its caller does not replicate (outside
    /// replicated_writes) is refused while the primary tracks a copy on
    /// another node, so that no copy silently misses it.
    fn refuse_unreplicated_write(&self) -> Result<(), EngineError> {
        if self.tracker.tracked().next().is_some() && !REPLICATED_WRITES.with(|r| r.get()) {
            return Err(EngineError::NotSupported(
                "this write to a shard with a copy on another node is not supported yet: only the writes of a bulk shard request are replicated".into(),
            ));
        }
        Ok(())
    }

    /// The primary's view of the shard's copies on other nodes
    pub fn tracker(&self) -> &ReplicationTracker {
        &self.tracker
    }

    /// ReplicationTracker.updateFromMaster for the copies on other nodes
    pub fn update_copies_from_master(
        &mut self,
        cluster_state_version: i64,
        in_sync_ids: &std::collections::BTreeSet<String>,
        assigned: Vec<AssignedCopy>,
        all_started: bool,
    ) {
        let first = self.tracker.applied_cluster_state_version() == 0;
        if first && cluster_state_version > 0 {
            self.tracker.seed_in_sync(in_sync_ids, &self.allocation_id);
        }
        if self.tracker.update_from_master(cluster_state_version, in_sync_ids, assigned, all_started) || first {
            self.engine.set_remote_copies_floor(self.tracker.floor());
        }
    }

    /// The leases changed by the primary: the engine retains history for
    /// them, and they are persisted (RetentionLeaseSyncAction on the
    /// primary; the copies on other nodes get them with the operations they
    /// replay)
    fn leases_changed(&mut self) -> Result<(), EsException> {
        self.publish_leases_to_engine();
        persist_leases_if_superseded(&self.shard_path, &self.leases, &mut self.persisted_leases)
            .map_err(|e| EsException::internal(format!("failed to persist the retention leases: {e}")))
    }

    /// RetentionLeaseSyncAction replicates a lease change to the tracked
    /// copies, which this port does not do yet: a change while one is
    /// tracked is refused before it is made
    fn ensure_no_lease_sync_needed(&self) -> Result<(), EsException> {
        if self.tracker.tracked().next().is_some() {
            return Err(EsException::not_supported(
                "syncing retention leases to the copies of a shard on other nodes is not supported yet",
            ));
        }
        Ok(())
    }

    /// RecoverySourceHandler.deleteRetentionLease: the peer-recovery lease
    /// of the copy on `node_id` removed, if it holds one
    pub fn remove_peer_recovery_lease(&mut self, node_id: &str) -> Result<(), EsException> {
        self.ensure_no_lease_sync_needed()?;
        let term = self.engine.primary_term();
        match crate::replication_tracker::remove_peer_recovery_lease(&mut self.leases, node_id, term) {
            Ok(()) => self.leases_changed(),
            // RetentionLeaseNotFoundException: nothing to remove
            Err(_) => Ok(()),
        }
    }

    /// RecoverySourceHandler.createRetentionLease: the primary's own
    /// peer-recovery lease cloned for the copy on `node_id`, else (none to
    /// clone) a lease retaining from `starting_seq_no`
    pub fn create_peer_recovery_lease(&mut self, node_id: &str, starting_seq_no: i64) -> Result<RetentionLease, EsException> {
        self.ensure_no_lease_sync_needed()?;
        let (own, term, now) = (self.node_id.clone(), self.engine.primary_term(), now_millis());
        let lease = match crate::replication_tracker::clone_local_peer_recovery_lease(&mut self.leases, &own, node_id, term, now) {
            Ok(lease) => lease,
            Err(e) if e.error_type == "retention_lease_not_found_exception" => {
                crate::replication_tracker::add_peer_recovery_lease(&mut self.leases, node_id, starting_seq_no - 1, term, now)?
            }
            Err(e) => return Err(e),
        };
        self.leases_changed()?;
        Ok(lease)
    }

    /// ReplicationTracker.initiateTracking
    pub fn initiate_tracking(&mut self, allocation_id: &str) -> Result<(), EsException> {
        self.tracker.initiate_tracking(allocation_id)?;
        self.engine.set_remote_copies_floor(self.tracker.floor());
        Ok(())
    }

    /// ReplicationTracker.markAllocationIdAsInSync against the primary's
    /// global checkpoint
    pub fn mark_allocation_in_sync(&mut self, allocation_id: &str, local_checkpoint: i64) -> Result<InSync, EsException> {
        let outcome = self.tracker.mark_in_sync(allocation_id, local_checkpoint, self.engine.global_checkpoint())?;
        self.engine.set_remote_copies_floor(self.tracker.floor());
        Ok(outcome)
    }

    /// ReplicationGroup.getReplicationTargets without the primary: the
    /// copies on other nodes the routing table assigns and the primary
    /// tracks, as (allocation id, node id)
    pub fn replication_targets(&self) -> Vec<(String, String)> {
        let checkpoints = self.tracker.checkpoints();
        self.tracker
            .assigned()
            .iter()
            .filter(|c| checkpoints.get(&c.allocation_id).is_some_and(|cps| cps.tracked))
            .map(|c| (c.allocation_id.clone(), c.node_id.clone()))
            .collect()
    }

    /// ReplicationTracker.updateLocalCheckpoint for a copy on another node
    /// (a replica's response), then the global checkpoint it allows
    pub fn update_local_checkpoint_for_shard(&mut self, allocation_id: &str, local_checkpoint: i64) {
        self.tracker.update_local_checkpoint(allocation_id, local_checkpoint, self.engine.global_checkpoint());
        self.engine.set_remote_copies_floor(self.tracker.floor());
    }

    /// ReplicationTracker.trackedGlobalCheckpointsNeedSync: an in-sync copy
    /// knows a global checkpoint below the primary's
    pub fn tracked_global_checkpoints_need_sync(&self) -> bool {
        let gcp = self.engine.global_checkpoint();
        self.tracker.checkpoints().values().any(|c| c.in_sync && c.global_checkpoint < gcp)
    }

    /// IndexShard.maybeSyncGlobalCheckpoint's test: no operation in
    /// flight (or async durability) and a copy lagging the primary
    pub fn global_checkpoint_sync_needed(&self) -> bool {
        let gcp = self.engine.global_checkpoint();
        let max_seq_no = self.engine.max_seq_no();
        let async_durability = self.engine.async_durability();
        if max_seq_no != gcp && !async_durability {
            return false;
        }
        (async_durability && (gcp < max_seq_no || self.tracker.pending_in_sync())) || self.tracked_global_checkpoints_need_sync()
    }

    /// ReplicationGroup.getUnavailableInSyncShards: the in-sync copies on
    /// other nodes the routing table no longer assigns
    pub fn unavailable_in_sync_copies(&self) -> Vec<String> {
        let assigned = self.tracker.assigned();
        self.tracker
            .checkpoints()
            .iter()
            .filter(|(aid, c)| c.in_sync && !assigned.iter().any(|a| &a.allocation_id == *aid))
            .map(|(aid, _)| aid.clone())
            .collect()
    }

    /// ReplicationTracker.updateGlobalCheckpointForShard
    pub fn update_global_checkpoint_for_shard(&mut self, allocation_id: &str, global_checkpoint: i64) {
        self.tracker.update_global_checkpoint_for_shard(allocation_id, global_checkpoint);
    }

    /// IndexShard.postRecovery: make the recovered operations searchable.
    fn post_recovery(&mut self) -> Result<(), EngineError> {
        self.engine.refresh(Scope::External)?;
        Ok(())
    }

    /// IndexShard.triggerPendingMerges: IndexWriter.maybeMerge through the
    /// engine's force merge, without a flush or a force-merge UUID.
    /// PostRecoveryMerger runs it once a copy has recovered, on a data node,
    /// for a copy that can be primary of an index created on Lucene 10 or
    /// later (`merge_after_recovery`): merges the policy wants then (for
    /// example over soft deletes no lease retains any more) happen without
    /// waiting for the next flush. Best effort: a failure is only reported.
    /// Elasticsearch runs it on the force_merge pool right after the
    /// recovery completes (immediately by default:
    /// indices.recovery.post_recovery_merger.delay is unset); here it runs
    /// before the shard is handed out (finish_recovery).
    fn trigger_pending_merges(&mut self) {
        if let Err(e) = self.engine.force_merge(false, -1, false, "") {
            eprintln!("failed to execute post-recovery merge of [{}]: {e}", self.shard_path.display());
        }
    }

    /// ReplicationTracker.activatePrimaryMode ->
    /// addPeerRecoveryRetentionLeaseForSolePrimary
    fn activate_primary_mode(&mut self) {
        add_sole_primary_lease(&mut self.leases, &self.node_id, self.engine.primary_term(), now_millis());
        self.publish_leases_to_engine();
    }

    /// SoftDeletesPolicy reads the minimum retaining sequence number of the
    /// current leases.
    fn publish_leases_to_engine(&mut self) {
        let min = self.leases.leases.iter().map(|l| l.retaining_sequence_number).min().unwrap_or(i64::MAX);
        self.engine.set_min_lease_retaining_seq_no(min);
    }

    /// An index operation on the primary; marks the shard active.
    pub fn index(&mut self, op: &IndexOp) -> Result<IndexResult, EngineError> {
        self.refuse_unreplicated_write()?;
        self.active = true;
        self.last_write = Instant::now();
        let metrics = self.engine.metrics().clone();
        metrics.pre_index();
        let started = Instant::now();
        let result = self.engine.index(op);
        record_write(&metrics, false, started.elapsed(), result.as_ref().map(|_| ()));
        result
    }

    /// One bulk item on the primary; marks the shard active.
    pub fn write(&mut self, op: &WriteOp) -> Result<WriteResult, EngineError> {
        self.refuse_unreplicated_write()?;
        self.active = true;
        self.last_write = Instant::now();
        let metrics = self.engine.metrics().clone();
        let delete = matches!(op, WriteOp::Delete(_));
        if delete {
            metrics.pre_delete();
        } else {
            metrics.pre_index();
        }
        let started = Instant::now();
        let result = self.engine.write(op);
        record_write(&metrics, delete, started.elapsed(), result.as_ref().map(|_| ()));
        result
    }

    /// IndexShard.afterWriteOperation (run inline instead of on the flush
    /// pool); a flush the request's parse asked for
    /// (request_flush_after_write) runs first.
    pub fn after_write_operation(&mut self) -> Result<(), EngineError> {
        if FLUSH_AFTER_WRITE.with(|f| f.replace(false)) {
            self.flush(false)?;
        }
        if self.engine.should_periodically_flush() {
            self.flush(false)?;
            self.engine.metrics().periodic_flush.inc(1);
        } else if self.engine.should_roll_translog_generation() {
            self.engine.roll_translog_generation()?;
        }
        Ok(())
    }

    /// IndexShard.flush: every request counts in the flush statistics,
    /// whether or not it committed anything.
    pub fn flush(&mut self, force: bool) -> Result<bool, EngineError> {
        let started = Instant::now();
        let flushed = self.engine.flush(force);
        self.engine.metrics().flushed(started.elapsed());
        flushed
    }

    /// IndexShard.isSearchIdle
    pub fn is_search_idle(&self) -> bool {
        self.last_searcher_access.elapsed() >= self.search_idle_after
    }

    /// IndexSettings.setSearchIdleAfter: index.search.idle.after as the
    /// index's settings have it.
    pub fn set_search_idle_after(&mut self, after: Duration) {
        self.search_idle_after = after;
    }

    /// IndexShard.scheduledRefresh. `listener_needs_refresh`: a
    /// refresh=wait_for request is waiting. Returns whether it refreshed.
    pub fn scheduled_refresh(&mut self, explicit_refresh: bool, listener_needs_refresh: bool) -> Result<bool, EngineError> {
        if listener_needs_refresh || self.engine.has_pending_refresh() {
            if !listener_needs_refresh && self.is_search_idle() && !explicit_refresh && self.active {
                // search idle: skip, the next search refreshes
                // (setRefreshPending keeps the furthest location)
                let at = self.engine.max_seq_no();
                self.refresh_pending = Some(self.refresh_pending.map_or(at, |p| p.max(at)));
                return Ok(false);
            }
            let refreshed = self.engine.refresh(Scope::External)?;
            return Ok(refreshed);
        }
        Ok(false)
    }

    /// An explicit refresh (refresh API, refresh=true).
    pub fn refresh(&mut self) -> Result<bool, EngineError> {
        self.engine.refresh(Scope::External)
    }

    /// IndexShard.hasRefreshPending: a scheduled refresh was skipped while
    /// search idle and no search has made its writes searchable since.
    pub fn has_refresh_pending(&self) -> bool {
        self.refresh_pending.is_some()
    }

    /// IndexShard.markSearcherAccessed, as acquiring a searcher does (the
    /// can_match phase): the shard leaves search idle, without the refresh
    /// ensureShardSearchActive would wait for.
    pub fn mark_searcher_accessed(&mut self) {
        self.last_searcher_access = Instant::now();
    }

    /// IndexShard.ensureShardSearchActive followed by acquiring the
    /// searcher: leaves search idle and, when a skipped scheduled refresh
    /// left writes that no refresh has made searchable since, refreshes
    /// (Elasticsearch waits on a refresh listener at that location, which
    /// the next scheduled refresh fires). Returns whether it refreshed.
    pub fn ensure_search_active(&mut self) -> Result<bool, EngineError> {
        self.last_searcher_access = Instant::now();
        if let Some(at) = self.refresh_pending.take() {
            if self.engine.external_refreshed_checkpoint() < at {
                return self.engine.refresh(Scope::External);
            }
        }
        Ok(false)
    }

    /// IndexShard.flushOnIdle via IndexingMemoryController's inactivity
    /// check.
    pub fn flush_on_idle(&mut self, inactive_time: Duration) -> Result<(), EngineError> {
        if self.last_write.elapsed() >= inactive_time && self.active {
            self.active = false;
            self.flush(false)?;
            self.engine.metrics().periodic_flush.inc(1);
        }
        Ok(())
    }

    /// IndexShard.syncRetentionLeases on the primary: renew the
    /// peer-recovery lease when due, expire leases, persist when changed
    /// (the background sync's primary-side persistRetentionLeases).
    pub fn sync_retention_leases(&mut self) -> Result<(), BoxErr> {
        let now = now_millis();
        let (gcp, term) = (self.engine.global_checkpoint(), self.engine.primary_term());
        let period = RETENTION_LEASE_PERIOD_MS;
        self.tracker.renew_peer_recovery_leases(&mut self.leases, &self.node_id, gcp, term, now, period);
        let safe_commit = self.engine.safe_commit_info();
        self.tracker.expire_leases(&mut self.leases, &self.node_id, term, now, period, safe_commit);
        self.publish_leases_to_engine();
        persist_leases_if_superseded(&self.shard_path, &self.leases, &mut self.persisted_leases)?;
        // RetentionLeaseBackgroundSyncAction is a replication action: it
        // ends with updateCheckPoints
        self.engine.update_global_checkpoint_on_primary();
        Ok(())
    }
}


/// The background sync's primary-side persistRetentionLeases: written
/// when they supersede the persisted ones.
fn persist_leases_if_superseded(
    shard_path: &Path,
    leases: &RetentionLeases,
    persisted: &mut RetentionLeases,
) -> Result<(), BoxErr> {
    if supersedes(leases, persisted) {
        state_format::write_and_cleanup(RETENTION_LEASES_PREFIX, shard_path, &leases.to_bytes())?;
        *persisted = leases.clone();
    }
    Ok(())
}

/// The latest persisted leases of a shard copy (RetentionLeases.EMPTY when
/// none were written).
fn load_leases(shard_path: &Path) -> Result<RetentionLeases, BoxErr> {
    Ok(match state_format::load_latest(RETENTION_LEASES_PREFIX, shard_path)? {
        Some((_, _, doc)) => RetentionLeases::from_document(&doc)?,
        None => RetentionLeases { primary_term: 1, version: 0, leases: Vec::new() },
    })
}

/// A shard state left by another index (a reused folder) is refused.
fn check_shard_state(shard_path: &Path, index_uuid: &str) -> Result<(), BoxErr> {
    if let Some((_, _, doc)) = state_format::load_latest(SHARD_STATE_PREFIX, shard_path)? {
        let state = ShardStateMetadata::from_document(&doc)?;
        if state.index_uuid != index_uuid {
            return Err(format!(
                "shard state at {} belongs to index uuid [{}], expected [{index_uuid}]",
                shard_path.display(),
                state.index_uuid
            )
            .into());
        }
    }
    Ok(())
}

/// A started primary of a closed index (NoOpEngine over the commit the
/// close verification force-flushed): it serves no reads or writes, holds
/// the index directory's write lock, and keeps renewing its retention
/// leases and trimming its translog, as the index's periodic tasks still
/// run over it.
pub struct ClosedShard {
    shard_path: PathBuf,
    node_id: String,
    allocation_id: String,
    /// the user data of the commit the NoOpEngine serves
    user_data: std::collections::BTreeMap<String, String>,
    primary_term: i64,
    translog_uuid: String,
    local_checkpoint: i64,
    leases: RetentionLeases,
    persisted_leases: RetentionLeases,
    /// the copies on other nodes
    tracker: ReplicationTracker,
    /// SegmentInfos.totalMaxDoc of the commit
    total_max_doc: i64,
    /// translogStats: the translog holds bytes besides its uncommitted ones
    trimmable: bool,
    /// ReadOnlyEngine.translogStats, taken when the translog was opened
    translog_stats: crate::translog::TranslogFigures,
    /// when the copy was assigned (IndexShard's lastSearcherAccess starts
    /// then)
    created: Instant,
    /// the store recovery into the NoOpEngine
    recovery: RecoveryState,
    _lock: std::fs::File,
}

impl ClosedShard {
    /// Assign a copy of a closed index (an existing-store recovery into a
    /// NoOpEngine): persist the routing, take the write lock, and open the
    /// translog once for its stats (ReadOnlyEngine.translogStats), which
    /// rolls a new generation as every Translog construction does.
    pub fn open(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        priority: &'static str,
    ) -> Result<ClosedShard, BoxErr> {
        let mut recovery = RecoveryState::start(RecoverySourceType::ExistingStore, priority);
        check_shard_state(shard_path, index_uuid)?;
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        let index_dir = shard_path.join(INDEX_DIR);
        recovery.set_stage(Stage::Index);
        recovery.add_commit_files(&index_dir)?;
        recovery.set_stage(Stage::VerifyIndex);
        recovery.set_stage(Stage::Translog);
        let lock = lock_index_dir(&index_dir)?;
        let user_data = latest_commit_user_data(&index_dir)?;
        let get = |k: &str| user_data.get(k).cloned().ok_or_else(|| format!("commit has no [{k}] user data"));
        let translog_uuid = get(TRANSLOG_UUID_KEY)?;
        let local_checkpoint: i64 = get(LOCAL_CHECKPOINT_KEY)?.parse()?;
        let translog = Translog::open(&shard_path.join(TRANSLOG_DIR), &translog_uuid, primary_term, local_checkpoint)?;
        let trimmable = translog.size_in_bytes_by_min_gen(i64::MIN) > translog.uncommitted_size_in_bytes();
        let translog_stats = translog.stats();
        drop(translog);
        let mut leases = load_leases(shard_path)?;
        let persisted_leases = leases.clone();
        add_sole_primary_lease(&mut leases, node_id, primary_term, now_millis());
        let total_max_doc = crate::store_metadata::latest_commit_total_max_doc(&index_dir).map_err(|e| e.reason)?;
        // ReadOnlyEngine.recoverFromTranslog replays an empty snapshot
        recovery.set_translog(0, 0);
        recovery.set_stage(Stage::Finalize);
        recovery.set_stage(Stage::Done);
        Ok(ClosedShard {
            shard_path: shard_path.to_path_buf(),
            node_id: node_id.to_string(),
            allocation_id: allocation_id.to_string(),
            user_data: user_data.clone(),
            primary_term,
            translog_uuid,
            local_checkpoint,
            leases,
            persisted_leases,
            tracker: ReplicationTracker::default(),
            total_max_doc,
            trimmable,
            translog_stats,
            created: Instant::now(),
            recovery,
            _lock: lock,
        })
    }

    /// IndexShard.recoveryState: the store recovery into the NoOpEngine.
    pub fn recovery_state(&self) -> &RecoveryState {
        &self.recovery
    }

    /// The shard's directory.
    pub fn path(&self) -> &Path {
        &self.shard_path
    }

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    pub fn retention_leases(&self) -> &RetentionLeases {
        &self.leases
    }

    /// The copy's Lucene index directory.
    pub fn index_dir(&self) -> PathBuf {
        self.shard_path.join(INDEX_DIR)
    }

    /// The commit's local checkpoint, which a verified close left equal to
    /// the max seq_no and the global checkpoint.
    pub fn local_checkpoint(&self) -> i64 {
        self.local_checkpoint
    }

    /// ReadOnlyEngine.getTranslogStats: the figures of the translog as the
    /// engine opened it.
    pub fn translog_stats(&self) -> crate::translog::TranslogFigures {
        self.translog_stats
    }

    /// IndexShard.searchIdleTime: no searcher has been acquired since the
    /// copy was assigned.
    pub fn search_idle_time_millis(&self) -> i64 {
        self.created.elapsed().as_millis() as i64
    }

    /// IndexShard.syncRetentionLeases (the background sync carries no
    /// block level, so it runs on closed indices too). A verified close
    /// left max_seq_no == global checkpoint == the committed local
    /// checkpoint.
    pub fn sync_retention_leases(&mut self) -> Result<(), BoxErr> {
        let now = now_millis();
        let period = RETENTION_LEASE_PERIOD_MS;
        self.tracker.renew_peer_recovery_leases(&mut self.leases, &self.node_id, self.local_checkpoint, self.primary_term, now, period);
        // ReadOnlyEngine.getSafeCommitInfo
        let safe_commit = (self.local_checkpoint, self.total_max_doc);
        self.tracker.expire_leases(&mut self.leases, &self.node_id, self.primary_term, now, period, safe_commit);
        persist_leases_if_superseded(&self.shard_path, &self.leases, &mut self.persisted_leases)
    }

    /// ReadOnlyEngine.getHistoryUUID: the commit's
    pub fn history_uuid(&self) -> Option<&str> {
        self.user_data.get("history_uuid").map(String::as_str)
    }

    /// ReadOnlyEngine's seqNoStats max seq_no: the commit's (also its max
    /// seq_no of updates or deletes)
    pub fn max_seq_no(&self) -> i64 {
        self.user_data.get("max_seq_no").and_then(|v| v.parse().ok()).unwrap_or(self.local_checkpoint)
    }

    /// The commit's user data
    pub fn commit_user_data(&self) -> &std::collections::BTreeMap<String, String> {
        &self.user_data
    }

    pub fn primary_term(&self) -> i64 {
        self.primary_term
    }

    /// The global checkpoint: a verified close left it at the commit's
    /// local checkpoint
    pub fn global_checkpoint(&self) -> i64 {
        self.local_checkpoint
    }

    pub fn tracker(&self) -> &ReplicationTracker {
        &self.tracker
    }

    /// ReplicationTracker.updateFromMaster for the copies on other nodes
    pub fn update_copies_from_master(
        &mut self,
        cluster_state_version: i64,
        in_sync_ids: &std::collections::BTreeSet<String>,
        assigned: Vec<AssignedCopy>,
        all_started: bool,
    ) {
        if self.tracker.applied_cluster_state_version() == 0 && cluster_state_version > 0 {
            self.tracker.seed_in_sync(in_sync_ids, &self.allocation_id);
        }
        self.tracker.update_from_master(cluster_state_version, in_sync_ids, assigned, all_started);
    }

    /// ReplicationTracker.initiateTracking
    pub fn initiate_tracking(&mut self, allocation_id: &str) -> Result<(), EsException> {
        self.tracker.initiate_tracking(allocation_id)
    }

    /// ReplicationTracker.markAllocationIdAsInSync against the global
    /// checkpoint
    pub fn mark_allocation_in_sync(&mut self, allocation_id: &str, local_checkpoint: i64) -> Result<InSync, EsException> {
        self.tracker.mark_in_sync(allocation_id, local_checkpoint, self.local_checkpoint)
    }

    /// ReplicationTracker.updateGlobalCheckpointForShard
    pub fn update_global_checkpoint_for_shard(&mut self, allocation_id: &str, global_checkpoint: i64) {
        self.tracker.update_global_checkpoint_for_shard(allocation_id, global_checkpoint);
    }

    /// RecoverySourceHandler's removal of the target's earlier lease
    /// before a file-based recovery
    pub fn remove_peer_recovery_lease(&mut self, node_id: &str) -> Result<(), EsException> {
        if crate::replication_tracker::remove_peer_recovery_lease(&mut self.leases, node_id, self.primary_term).is_ok() {
            persist_leases_if_superseded(&self.shard_path, &self.leases, &mut self.persisted_leases)
                .map_err(|e| EsException::internal(e.to_string()))?;
        }
        Ok(())
    }

    /// RecoverySourceHandler.createRetentionLease: the primary's own lease
    /// cloned for the copy on `node_id`, else one from `starting_seq_no`
    pub fn create_peer_recovery_lease(&mut self, node_id: &str, starting_seq_no: i64) -> Result<RetentionLease, EsException> {
        let (own, term, now) = (self.node_id.clone(), self.primary_term, now_millis());
        let lease = match crate::replication_tracker::clone_local_peer_recovery_lease(&mut self.leases, &own, node_id, term, now) {
            Ok(lease) => lease,
            Err(e) if e.error_type == "retention_lease_not_found_exception" => {
                crate::replication_tracker::add_peer_recovery_lease(&mut self.leases, node_id, starting_seq_no - 1, term, now)?
            }
            Err(e) => return Err(e),
        };
        persist_leases_if_superseded(&self.shard_path, &self.leases, &mut self.persisted_leases)
            .map_err(|e| EsException::internal(e.to_string()))?;
        Ok(lease)
    }

    /// NoOpEngine.trimUnreferencedTranslogFiles: with a single commit and
    /// translog bytes besides the uncommitted ones, a translog opened over
    /// the safe commit drops every generation before its new one.
    pub fn trim_unreferenced_translog_files(&mut self) -> Result<(), BoxErr> {
        let index_dir = self.shard_path.join(INDEX_DIR);
        let commits = std::fs::read_dir(&index_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("segments_"))
            .count();
        if commits == 1 && self.trimmable {
            let dir = self.shard_path.join(TRANSLOG_DIR);
            let mut translog = Translog::open(&dir, &self.translog_uuid, self.primary_term, self.local_checkpoint)?;
            translog.trim_unreferenced_readers()?;
            self.trimmable = translog.size_in_bytes_by_min_gen(i64::MIN) > translog.uncommitted_size_in_bytes();
        }
        Ok(())
    }
}

/// The user data of the latest commit of an index directory.
fn latest_commit_user_data(index_dir: &Path) -> Result<std::collections::BTreeMap<String, String>, BoxErr> {
    let names: Vec<String> =
        std::fs::read_dir(index_dir)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let (name, generation) =
        segment_infos::latest_segments_file(&names).ok_or_else(|| format!("no commit in {}", index_dir.display()))?;
    let infos = segment_infos::read_commit(&std::fs::read(index_dir.join(name))?, generation)?;
    Ok(infos.user_data)
}

/// IndexShard.persistMetadata: ShardStateMetadata for a started primary.
fn persist_shard_state(shard_path: &Path, index_uuid: &str, allocation_id: &str) -> Result<(), BoxErr> {
    let state = ShardStateMetadata {
        primary: true,
        index_uuid: index_uuid.to_string(),
        allocation_id: Some((allocation_id.to_string(), None)),
    };
    state_format::write_and_cleanup(SHARD_STATE_PREFIX, shard_path, &state.to_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::translog_ops::UNSET_AUTO_GENERATED_TIMESTAMP;

    use crate::engine::OpType;

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn shard_files_and_leases_follow_elasticsearch() {
        let path = std::env::temp_dir().join(format!("cz-shard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let mapping = Arc::new(Mapping::parse(&serde_json::json!({"properties": {"t": {"type": "keyword"}}})).unwrap());
        let mut s = IndexShard::create(&path, "uuid1", "node1", "alloc1", mapping.clone(), EngineSettings::default(), true).unwrap();
        assert_eq!(files(&path.join("_state")), ["retention-leases-0.st", "state-0.st"]);
        // an empty-store recovery: no files, an empty translog replayed
        let created = s.recovery_state();
        assert_eq!((created.source, created.stage, created.priority), (RecoverySourceType::EmptyStore, Stage::Done, "UNASSIGNED_NEW_PRIMARY"));
        assert_eq!(created.index.figures().total_file_count(), 0);
        assert_eq!((created.translog.total, created.translog.recovered, created.translog.total_on_start), (0, 0, 0));
        assert!(created.timer.stop_time() >= created.timer.start_time());
        // the sole primary's lease exists in memory only until the first sync
        assert_eq!(s.retention_leases().version, 1);
        assert_eq!(s.retention_leases().leases[0].id, "peer_recovery/node1");
        assert_eq!(s.retention_leases().leases[0].retaining_sequence_number, 0);
        let op = IndexOp {
            id: Some("1"),
            source: br#"{"t":"a"}"#,
            routing: None,
            op_type: OpType::Index,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
            templates: None,
            version: crate::version_type::MATCH_ANY,
            version_type: crate::version_type::VersionType::Internal,
        };
        s.index(&op).unwrap();
        s.engine.sync_translog().unwrap(); // durability=request: synced before the response
        // the lease falls behind the global checkpoint and is renewed to gcp + 1
        s.sync_retention_leases().unwrap();
        assert_eq!(files(&path.join("_state")), ["retention-leases-1.st", "state-0.st"]);
        assert_eq!(s.retention_leases().leases[0].retaining_sequence_number, 1);
        assert_eq!(s.retention_leases().version, 2);
        // a fresh shard is not search idle: a scheduled refresh runs
        assert!(s.scheduled_refresh(false, false).unwrap());
        drop(s);
        let s = IndexShard::open(&path, "uuid1", "node1", "alloc1", 2, mapping, EngineSettings::default(), true, "UNASSIGNED_UNEXPECTED")
                .unwrap();
        assert_eq!(files(&path.join("_state")), ["retention-leases-1.st", "state-1.st"]);
        assert_eq!(s.engine.max_seq_no(), 0);
        // an existing-store recovery: the commit's files reused (only the
        // empty commit: the operation was never flushed), the operation
        // replayed from the translog
        let reopened = s.recovery_state();
        assert_eq!((reopened.source, reopened.stage, reopened.priority), (RecoverySourceType::ExistingStore, Stage::Done, "UNASSIGNED_UNEXPECTED"));
        let names: Vec<&str> = reopened.index.file_details().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["segments_2"]);
        assert_eq!(reopened.index.figures().reused_file_count(), 1);
        assert_eq!((reopened.translog.total, reopened.translog.recovered, reopened.translog.total_on_start), (1, 1, 1));
        drop(s);
        std::fs::remove_dir_all(&path).unwrap();
    }
}
