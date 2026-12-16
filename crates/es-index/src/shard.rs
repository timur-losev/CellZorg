// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/shard/IndexShard.java
//     (persistMetadata, scheduledRefresh, isSearchIdle, ensureShardSearchActive,
//      afterWriteOperation, flushOnIdle, syncRetentionLeases, postRecovery)
//   server/src/main/java/org/elasticsearch/index/seqno/ReplicationTracker.java
//     (addPeerRecoveryRetentionLeaseForSolePrimary, renewPeerRecoveryRetentionLeases,
//      renewRetentionLease, getRetentionLeases(expire), persistRetentionLeases)
//   server/src/main/java/org/elasticsearch/index/seqno/RetentionLeases.java (EMPTY, supersedes)
//   server/src/main/java/org/elasticsearch/index/shard/StoreRecovery.java (empty store: persist leases)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (search idle, lease period defaults)
//   server/src/main/java/org/elasticsearch/indices/IndexingMemoryController.java (shard_inactive_time)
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
// Scope limits: one copy per shard (replicas stay unassigned, so the
// primary's own lease is the only peer-recovery lease); the timers are
// driven by the node's scheduler (indices.rs) instead of thread pools.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_codec::state_format::{
    self, RetentionLease, RetentionLeases, ShardStateMetadata, RETENTION_LEASES_PREFIX, SHARD_STATE_PREFIX,
};
use es_data::mapping::Mapping;

use crate::engine::{BoxErr, Engine, EngineError, EngineSettings, IndexOp, IndexResult, Scope, WriteOp, WriteResult};

/// IndexSettings.INDEX_SEARCH_IDLE_AFTER default
pub const SEARCH_IDLE_AFTER: Duration = Duration::from_secs(30);
/// index.soft_deletes.retention_lease.period default
pub const RETENTION_LEASE_PERIOD_MS: i64 = 12 * 60 * 60 * 1000;
/// indices.memory.shard_inactive_time default
pub const SHARD_INACTIVE_TIME: Duration = Duration::from_secs(5 * 60);
/// ReplicationTracker.PEER_RECOVERY_RETENTION_LEASE_SOURCE
pub const PEER_RECOVERY_RETENTION_LEASE_SOURCE: &str = "peer recovery";

pub fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// ReplicationTracker.getPeerRecoveryRetentionLeaseId
pub fn peer_recovery_lease_id(node_id: &str) -> String {
    format!("peer_recovery/{node_id}")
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
    last_searcher_access: Instant,
    /// pendingRefreshLocation != null: a scheduled refresh was skipped
    refresh_pending: bool,
    /// IndexShard.active: set by writes, cleared by flushOnIdle
    active: bool,
    last_write: Instant,
}

impl IndexShard {
    /// A new, empty primary (StoreRecovery from an empty store).
    pub fn create(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
    ) -> Result<IndexShard, BoxErr> {
        std::fs::create_dir_all(shard_path)?;
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        let engine = Engine::create(shard_path, 1, mapping, settings)?;
        // RetentionLeases.EMPTY, persisted by the empty-store recovery
        let empty = RetentionLeases { primary_term: 1, version: 0, leases: Vec::new() };
        state_format::write_and_cleanup(RETENTION_LEASES_PREFIX, shard_path, &empty.to_bytes())?;
        let mut shard = Self::with_engine(engine, shard_path, node_id, allocation_id, empty.clone(), empty);
        shard.activate_primary_mode();
        shard.post_recovery()?;
        Ok(shard)
    }

    /// Reopen an existing copy as primary under `primary_term` (a node
    /// restart: the copy keeps its allocation id).
    pub fn open(
        shard_path: &Path,
        index_uuid: &str,
        node_id: &str,
        allocation_id: &str,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
    ) -> Result<IndexShard, BoxErr> {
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
        // a fresh IndexShard persists its routing (currentRouting == null)
        persist_shard_state(shard_path, index_uuid, allocation_id)?;
        let engine = Engine::open(shard_path, primary_term, mapping, settings)?;
        let loaded = match state_format::load_latest(RETENTION_LEASES_PREFIX, shard_path)? {
            Some((_, _, doc)) => RetentionLeases::from_document(&doc)?,
            None => RetentionLeases { primary_term: 1, version: 0, leases: Vec::new() },
        };
        let mut shard = Self::with_engine(engine, shard_path, node_id, allocation_id, loaded.clone(), loaded);
        shard.activate_primary_mode();
        shard.post_recovery()?;
        Ok(shard)
    }

    fn with_engine(
        engine: Engine,
        shard_path: &Path,
        node_id: &str,
        allocation_id: &str,
        leases: RetentionLeases,
        persisted_leases: RetentionLeases,
    ) -> IndexShard {
        let now = Instant::now();
        IndexShard {
            engine,
            shard_path: shard_path.to_path_buf(),
            node_id: node_id.to_string(),
            allocation_id: allocation_id.to_string(),
            leases,
            persisted_leases,
            last_searcher_access: now,
            refresh_pending: false,
            active: true,
            last_write: now,
        }
    }

    pub fn allocation_id(&self) -> &str {
        &self.allocation_id
    }

    pub fn retention_leases(&self) -> &RetentionLeases {
        &self.leases
    }

    /// IndexShard.postRecovery: make the recovered operations searchable.
    fn post_recovery(&mut self) -> Result<(), EngineError> {
        self.engine.refresh(Scope::External)?;
        Ok(())
    }

    /// ReplicationTracker.activatePrimaryMode ->
    /// addPeerRecoveryRetentionLeaseForSolePrimary
    fn activate_primary_mode(&mut self) {
        let id = peer_recovery_lease_id(&self.node_id);
        if !self.leases.leases.iter().any(|l| l.id == id) {
            let lease = RetentionLease {
                id,
                retaining_sequence_number: (self.engine.global_checkpoint() + 1).max(0),
                timestamp: now_millis(),
                source: PEER_RECOVERY_RETENTION_LEASE_SOURCE.to_string(),
            };
            self.leases.leases.push(lease);
            self.leases.version += 1;
            self.leases.primary_term = self.engine.primary_term();
        }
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
        self.active = true;
        self.last_write = Instant::now();
        self.engine.index(op)
    }

    /// One bulk item on the primary; marks the shard active.
    pub fn write(&mut self, op: &WriteOp) -> Result<WriteResult, EngineError> {
        self.active = true;
        self.last_write = Instant::now();
        self.engine.write(op)
    }

    /// IndexShard.afterWriteOperation (run inline instead of on the flush
    /// pool).
    pub fn after_write_operation(&mut self) -> Result<(), EngineError> {
        if self.engine.should_periodically_flush() {
            self.engine.flush(false)?;
        } else if self.engine.should_roll_translog_generation() {
            self.engine.roll_translog_generation()?;
        }
        Ok(())
    }

    /// IndexShard.isSearchIdle
    pub fn is_search_idle(&self) -> bool {
        self.last_searcher_access.elapsed() >= SEARCH_IDLE_AFTER
    }

    /// IndexShard.scheduledRefresh. `listener_needs_refresh`: a
    /// refresh=wait_for request is waiting. Returns whether it refreshed.
    pub fn scheduled_refresh(&mut self, explicit_refresh: bool, listener_needs_refresh: bool) -> Result<bool, EngineError> {
        if listener_needs_refresh || self.engine.has_pending_refresh() {
            if !listener_needs_refresh && self.is_search_idle() && !explicit_refresh && self.active {
                // search idle: skip, the next search refreshes
                self.refresh_pending = true;
                return Ok(false);
            }
            let refreshed = self.engine.refresh(Scope::External)?;
            self.refresh_pending = false;
            return Ok(refreshed);
        }
        Ok(false)
    }

    /// An explicit refresh (refresh API, refresh=true).
    pub fn refresh(&mut self) -> Result<bool, EngineError> {
        let r = self.engine.refresh(Scope::External)?;
        self.refresh_pending = false;
        Ok(r)
    }

    /// IndexShard.ensureShardSearchActive followed by acquiring the
    /// searcher: leaves search idle and runs the refresh a skipped
    /// scheduled refresh left pending. Returns whether it refreshed.
    pub fn ensure_search_active(&mut self) -> Result<bool, EngineError> {
        self.last_searcher_access = Instant::now();
        if self.refresh_pending {
            let r = self.engine.refresh(Scope::External)?;
            self.refresh_pending = false;
            return Ok(r);
        }
        Ok(false)
    }

    /// IndexShard.flushOnIdle via IndexingMemoryController's inactivity
    /// check.
    pub fn flush_on_idle(&mut self, inactive_time: Duration) -> Result<(), EngineError> {
        if self.last_write.elapsed() >= inactive_time && self.active {
            self.active = false;
            self.engine.flush(false)?;
        }
        Ok(())
    }

    /// IndexShard.syncRetentionLeases on the primary: renew the
    /// peer-recovery lease when due, expire leases, persist when changed
    /// (the background sync's primary-side persistRetentionLeases).
    pub fn sync_retention_leases(&mut self) -> Result<(), BoxErr> {
        let now = now_millis();
        self.renew_peer_recovery_retention_leases(now);
        self.expire_leases(now);
        self.publish_leases_to_engine();
        if supersedes(&self.leases, &self.persisted_leases) {
            state_format::write_and_cleanup(RETENTION_LEASES_PREFIX, &self.shard_path, &self.leases.to_bytes())?;
            self.persisted_leases = self.leases.clone();
        }
        Ok(())
    }

    /// ReplicationTracker.renewPeerRecoveryRetentionLeases for the only
    /// assigned copy.
    fn renew_peer_recovery_retention_leases(&mut self, now: i64) {
        let renewal_time = now - RETENTION_LEASE_PERIOD_MS / 2;
        let gcp = self.engine.global_checkpoint();
        let id = peer_recovery_lease_id(&self.node_id);
        let Some(lease) = self.leases.leases.iter().find(|l| l.id == id).cloned() else {
            return;
        };
        let renewal_needed = lease.timestamp <= renewal_time || lease.retaining_sequence_number <= gcp;
        if !renewal_needed {
            return;
        }
        let new_retained = (gcp + 1).max(0);
        if lease.retaining_sequence_number <= new_retained {
            // renewRetentionLease: the renewed lease moves to the end
            self.leases.leases.retain(|l| l.id != id);
            self.leases.leases.push(RetentionLease {
                id,
                retaining_sequence_number: new_retained,
                timestamp: now,
                source: PEER_RECOVERY_RETENTION_LEASE_SOURCE.to_string(),
            });
            self.leases.version += 1;
            self.leases.primary_term = self.engine.primary_term();
        }
    }

    /// ReplicationTracker.getRetentionLeases(expireLeases = true) with every
    /// shard copy started: peer-recovery leases of other copies expire, as
    /// do other leases older than the lease period.
    fn expire_leases(&mut self, now: i64) {
        let own = peer_recovery_lease_id(&self.node_id);
        let before = self.leases.leases.len();
        self.leases.leases.retain(|l| {
            if l.source == PEER_RECOVERY_RETENTION_LEASE_SOURCE {
                l.id == own
            } else {
                now - l.timestamp <= RETENTION_LEASE_PERIOD_MS
            }
        });
        if self.leases.leases.len() != before {
            self.leases.version += 1;
            self.leases.primary_term = self.engine.primary_term();
        }
    }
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
        let mut s = IndexShard::create(&path, "uuid1", "node1", "alloc1", mapping.clone(), EngineSettings::default()).unwrap();
        assert_eq!(files(&path.join("_state")), ["retention-leases-0.st", "state-0.st"]);
        // the sole primary's lease exists in memory only until the first sync
        assert_eq!(s.retention_leases().version, 1);
        assert_eq!(s.retention_leases().leases[0].id, "peer_recovery/node1");
        assert_eq!(s.retention_leases().leases[0].retaining_sequence_number, 0);
        let op = IndexOp {
            id: "1",
            source: br#"{"t":"a"}"#,
            routing: None,
            op_type: OpType::Index,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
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
        let s = IndexShard::open(&path, "uuid1", "node1", "alloc1", 2, mapping, EngineSettings::default()).unwrap();
        assert_eq!(files(&path.join("_state")), ["retention-leases-1.st", "state-1.st"]);
        assert_eq!(s.engine.max_seq_no(), 0);
        drop(s);
        std::fs::remove_dir_all(&path).unwrap();
    }
}
