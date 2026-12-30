// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   indices/recovery/PeerRecoverySourceService.java (recover,
//     recoverWithFreshClusterState, ensureNoDuplicateAllocationId)
//   indices/recovery/RecoveryClusterStateDelay.java (ensureClusterStateVersion)
//   indices/recovery/RecoverySourceHandler.java (recoverToTarget, phase1,
//     sendFiles, createRetentionLease, deleteRetentionLease, cleanFiles,
//     prepareTargetForTranslog, phase2, OperationBatchSender, finalizeRecovery)
//   indices/recovery/RemoteRecoveryTargetHandler.java (the requests and
//     their timeouts, the rate limiter's pauses)
//   indices/recovery/plan/PeerOnlyRecoveryPlannerService.java
//   indices/recovery/RecoverySettings.java (the defaults)
//   indices/recovery/StartRecoveryRequest.java (getDescription)
//   index/engine/ReadOnlyEngine.java (hasCompleteOperationHistory,
//     newChangesSnapshot, acquireSafeIndexCommit), index/engine/Engine.java
//     (getMaxSeenAutoIdTimestamp): the recovery from a closed index's copy
// and Apache Lucene 10.5.2 lucene/core/src/java/org/apache/lucene/store/RateLimiter.java
//   (SimpleRateLimiter.pause), Apache-2.0, notice in THIRD_PARTY_LICENSES.md
//
// The primary's side of a peer recovery: a copy of one of this node's
// shards that the master assigned to another node asks for the shard's
// files and history with internal:index/shard/recovery/start_recovery,
// and this handler drives the copy through the target's recovery actions.
//
// JVM artifacts, replaced: the listener chains (SubscribableListener,
// runUnderPrimaryPermit) run as one blocking sequence on the request's
// thread, with the shard locked for each step that needs it; the chunk
// buffers (recycled byte arrays) are plain reads of the held commit's
// files; MultiChunkTransfer's two concurrent chunks are sent one after
// the other (the target takes chunks in any order). Not ported: the
// retries of executeRetryableAction (a failed request fails the
// recovery), the outgoing recovery queue (the master allocates at most
// cluster.routing.allocation.node_concurrent_outgoing_recoveries anyway),
// snapshot-based file recovery (needs x-pack's planner), primary
// relocation (this node's primaries never move).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use es_codec::state_format::RetentionLease;
use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::store_metadata::{self, StoreFileMetadata};
use es_transport::client::Connection;
use es_transport::discovery::DiscoveryNode;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::recovery::{
    MetadataSnapshot, RecoveryHeader, RecoveryRequest, RecoveryResponse, StartRecoveryRequest, START_RECOVERY,
};

use crate::action::Node;
use crate::tasks::{NewTask, TaskId};

/// RecoverySettings.DEFAULT_CHUNK_SIZE (indices.recovery.chunk_size)
const CHUNK_SIZE: usize = 512 * 1024;
/// indices.recovery.max_bytes_per_sec on a node with hot or content data
const MAX_BYTES_PER_SEC: f64 = 40.0 * 1024.0 * 1024.0;
/// indices.recovery.internal_action_timeout
const INTERNAL_ACTION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// indices.recovery.internal_action_long_timeout: twice the above
const INTERNAL_ACTION_LONG_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// SequenceNumbers.UNASSIGNED_SEQ_NO
const UNASSIGNED_SEQ_NO: i64 = -2;

/// The handler of internal:index/shard/recovery/start_recovery
pub fn handler(node: Arc<Node>) -> es_transport::server::RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let request = StartRecoveryRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        let response = recover(&node, &request).map_err(|e| from_es_exception(&e))?;
        let mut out = StreamOut::new();
        response.write(&mut out);
        Ok(out.into_bytes())
    })
}

fn delay(reason: impl Into<String>) -> EsException {
    EsException::new("delay_recovery_exception", reason, 500)
}

/// RecoveryEngineException: "Phase[phase] message", on the shard
fn recovery_engine(shard: &es_transport::get::ShardId, phase: i32, msg: &str, cause: EsException) -> EsException {
    EsException::new("recovery_engine_exception", format!("Phase[{phase}] {msg}"), cause.status)
        .with_shard(&shard.index, &shard.index_uuid, shard.shard as u32)
        .with_cause(cause)
}

/// The target allocation ids of the recoveries this node sources
fn ongoing() -> &'static Mutex<BTreeSet<String>> {
    static ONGOING: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    ONGOING.get_or_init(Default::default)
}

/// A recovery registered in ongoing(), removed when dropped
struct Registered(String);

impl Drop for Registered {
    fn drop(&mut self) {
        ongoing().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// OngoingRecoveries.ensureNoDuplicateAllocationId, then the registration
fn register(target_allocation_id: &str) -> Result<Registered, EsException> {
    let mut ongoing = ongoing().lock().unwrap_or_else(|e| e.into_inner());
    if !ongoing.insert(target_allocation_id.to_string()) {
        return Err(delay(
            "recovery with same target already registered, waiting for previous recovery attempt to be cancelled or completed",
        ));
    }
    Ok(Registered(target_allocation_id.to_string()))
}

/// A history retention lock on a shard, released when dropped
struct RetentionLock<'a> {
    svc: &'a IndexService,
    shard: u32,
    held: bool,
}

impl RetentionLock<'_> {
    fn release(&mut self) {
        if std::mem::take(&mut self.held) {
            if let Ok(mut shard) = self.svc.shard(self.shard) {
                shard.engine.release_history_retention_lock();
            }
        }
    }
}

impl Drop for RetentionLock<'_> {
    fn drop(&mut self) {
        self.release();
    }
}

/// PeerRecoverySourceService.recover: once this node has applied the
/// cluster state the target recovers from, the shard's primary sends the
/// copy what it lacks.
fn recover(node: &Node, request: &StartRecoveryRequest) -> Result<RecoveryResponse, EsException> {
    let task = node.tasks.register(NewTask {
        kind: "transport",
        action: START_RECOVERY,
        description: description(request),
        parent: request.parent_task.as_ref().map_or_else(TaskId::empty, |(n, id)| TaskId::new(n, *id)),
        headers: Vec::new(),
        cancellable: false,
    });
    ensure_cluster_state_version(node, request.cluster_state_version)?;
    let svc = crate::shard_get::index_service_safe(node, &request.shard_id)?;
    let shard_number = request.shard_id.shard as u32;
    // recoverWithFreshClusterState: this node's copies are started
    // primaries; none of them relocates
    if request.primary_relocation {
        return Err(delay(format!("source shard is not marked yet as relocating to [{}]", request.target_node.describe())));
    }
    let _registered = register(&request.target_allocation_id)?;
    let connection = target_connection(node, &request.target_node)?;
    let mut source = Source {
        svc: &svc,
        shard: shard_number,
        request,
        connection,
        parent: Some((node.local.id.clone(), task.task.id)),
        request_seq_no: 0,
        limiter: RateLimiter::new(MAX_BYTES_PER_SEC),
    };
    if svc.is_closed() {
        source.recover_closed()
    } else {
        source.recover_to_target()
    }
}

/// StartRecoveryRequest.getDescription
fn description(r: &StartRecoveryRequest) -> String {
    format!(
        "recovery of [{}][{}] to {} [recoveryId={}, targetAllocationId={}, clusterStateVersion={}, startingSeqNo={}, primaryRelocation={}, canDownloadSnapshotFiles={}]",
        r.shard_id.index,
        r.shard_id.shard,
        r.target_node.describe_without_attributes(),
        r.recovery_id,
        r.target_allocation_id,
        r.cluster_state_version,
        r.starting_seq_no,
        r.primary_relocation,
        r.can_download_snapshot_files
    )
}

/// RecoveryClusterStateDelay.ensureClusterStateVersion: wait, without a
/// timeout, until the cluster state the target saw is applied here
fn ensure_cluster_state_version(node: &Node, version: i64) -> Result<(), EsException> {
    let indices = node.indices_service()?;
    while indices.state_view().version < version {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The connection to the recovering node, which joined this cluster
fn target_connection(node: &Node, target: &DiscoveryNode) -> Result<Arc<Connection>, EsException> {
    crate::node_fanout::followers(node)
        .into_iter()
        .find(|(n, _)| n.id == target.id && n.ephemeral_id == target.ephemeral_id)
        .map(|(_, c)| c)
        .ok_or_else(|| {
            EsException::new(
                "node_not_connected_exception",
                format!("[{}][{}] Node not connected", target.name, target.address.describe()),
                500,
            )
        })
}

/// Lucene's SimpleRateLimiter, paused every few milliseconds' worth of
/// bytes (RemoteRecoveryTargetHandler.writeFileChunk)
struct RateLimiter {
    bytes_per_sec: f64,
    min_pause_check_bytes: i64,
    last: Instant,
    bytes_since_last_pause: i64,
}

impl RateLimiter {
    fn new(bytes_per_sec: f64) -> RateLimiter {
        // MIN_PAUSE_CHECK_MSEC = 5
        let min_pause_check_bytes = (0.005 * bytes_per_sec) as i64;
        RateLimiter { bytes_per_sec, min_pause_check_bytes, last: Instant::now(), bytes_since_last_pause: 0 }
    }

    /// The nanoseconds this chunk waited
    fn maybe_pause(&mut self, bytes: usize) -> i64 {
        self.bytes_since_last_pause += bytes as i64;
        if self.bytes_since_last_pause <= self.min_pause_check_bytes {
            return 0;
        }
        let bytes = std::mem::take(&mut self.bytes_since_last_pause);
        let start = Instant::now();
        let target = self.last + Duration::from_secs_f64(bytes as f64 / self.bytes_per_sec);
        if start >= target {
            // the instant rate, not the average over all history
            self.last = start;
            return 0;
        }
        self.last = target;
        std::thread::sleep(target - start);
        start.elapsed().as_nanos() as i64
    }
}

/// SendFileResult
#[derive(Default)]
struct SendFileResult {
    names: Vec<String>,
    sizes: Vec<i64>,
    total_size: i64,
    existing_names: Vec<String>,
    existing_sizes: Vec<i64>,
    existing_total_size: i64,
    took_millis: i64,
}

/// One recovery: RecoverySourceHandler with its RemoteRecoveryTargetHandler
struct Source<'a> {
    svc: &'a IndexService,
    shard: u32,
    request: &'a StartRecoveryRequest,
    connection: Arc<Connection>,
    /// the start_recovery task, parent of the requests to the target
    parent: Option<(String, i64)>,
    request_seq_no: i64,
    limiter: RateLimiter,
}

impl Source<'_> {
    fn engine_error(&self, e: es_index::engine::EngineError) -> EsException {
        let s = &self.request.shard_id;
        EsException::from_engine(e, &s.index, &s.index_uuid, self.shard)
    }

    /// RemoteRecoveryTargetHandler: one request of the recovery, with the
    /// next request seq_no
    fn send(&mut self, request: &RecoveryRequest, timeout: Duration) -> Result<Vec<u8>, EsException> {
        let header = RecoveryHeader {
            parent_task: self.parent.clone(),
            request_seq_no: self.request_seq_no,
            recovery_id: self.request.recovery_id,
            shard_id: self.request.shard_id.clone(),
        };
        self.request_seq_no += 1;
        let mut out = StreamOut::new();
        request.write(&header, &mut out);
        let action = request.action();
        self.connection.request(action, &out.into_bytes(), timeout).map_err(|e| remote_failure(action, e))
    }

    /// recoverToTarget
    fn recover_to_target(&mut self) -> Result<RecoveryResponse, EsException> {
        let request = self.request;
        // under a primary permit: the target is a copy the routing table
        // assigns, and its peer-recovery lease if it holds one
        let (lease, mut retention_lock) = {
            let mut shard = self.svc.shard(self.shard)?;
            if !shard.tracker().assigned().iter().any(|c| c.allocation_id == request.target_allocation_id) {
                return Err(delay("source node does not have the shard listed in its state as allocated on the node"));
            }
            let lease_id = es_index::shard::peer_recovery_lease_id(&request.target_node.id);
            let lease: Option<RetentionLease> = shard.retention_leases().leases.iter().find(|l| l.id == lease_id).cloned();
            shard.engine.acquire_history_retention_lock();
            (lease, RetentionLock { svc: self.svc, shard: self.shard, held: true })
        };

        // a sequence-number-based recovery when the target's history is
        // this one and every operation it lacks is still here
        let seq_no_based = request.starting_seq_no != UNASSIGNED_SEQ_NO && {
            let mut shard = self.svc.shard(self.shard)?;
            request.metadata_snapshot.user_data("history_uuid") == Some(shard.engine.history_uuid())
                && shard.engine.has_complete_history_operations(request.starting_seq_no)
                && lease.as_ref().is_some_and(|l| l.retaining_sequence_number <= request.starting_seq_no)
        };
        let (starting_seq_no, files) = if seq_no_based {
            // the lease retains the history: the lock is not needed
            retention_lock.release();
            (request.starting_seq_no, SendFileResult::default())
        } else {
            self.file_based()?
        };

        // prepareTargetForTranslog
        let estimate = self.count_changes(starting_seq_no)?;
        let started = Instant::now();
        self.send(&RecoveryRequest::PrepareTranslog { total_translog_ops: estimate }, INTERNAL_ACTION_TIMEOUT)
            .map_err(|e| recovery_engine(&request.shard_id, 1, "prepare target for translog failed", e))?;
        let prepare_millis = started.elapsed().as_millis() as i64;

        // phase2: the target is tracked from here on, so the operations up
        // to the max seq_no taken next are all it misses
        let (snapshot, ending_seq_no, figures) = {
            let mut shard = self.svc.shard(self.shard)?;
            shard.initiate_tracking(&request.target_allocation_id)?;
            let ending_seq_no = shard.engine.max_seq_no();
            let total = shard.engine.count_changes(starting_seq_no, i64::MAX).map_err(|e| self.engine_error(e))?;
            let ops = shard.engine.changes_snapshot(starting_seq_no, i64::MAX, false).map_err(|e| self.engine_error(e))?;
            let figures = (
                total,
                shard.engine.max_seen_auto_id_timestamp(),
                shard.engine.max_seq_no_of_updates_or_deletes(),
                shard.retention_leases().clone(),
                self.svc.metadata().mapping_version,
            );
            (ops, ending_seq_no, figures)
        };
        retention_lock.release();
        let started = Instant::now();
        let (sent, target_local_checkpoint) = self
            .phase2(starting_seq_no, ending_seq_no, snapshot, figures)
            .map_err(|e| recovery_engine(&request.shard_id, 2, "failed to send/replay operations", e))?;
        let phase2_millis = started.elapsed().as_millis() as i64;

        self.finalize(target_local_checkpoint, starting_seq_no - 1)?;
        Ok(RecoveryResponse {
            file_names: files.names,
            file_sizes: files.sizes,
            existing_file_names: files.existing_names,
            existing_file_sizes: files.existing_sizes,
            total_size: files.total_size,
            existing_total_size: files.existing_total_size,
            phase1_time: files.took_millis,
            // "TODO: return the actual throttle time" in Elasticsearch
            phase1_throttling_wait_time: 0,
            start_time: prepare_millis,
            phase2_operations: sent,
            phase2_time: phase2_millis,
        })
    }

    /// recoverToTarget from this node's copy of a closed index, on a
    /// NoOpEngine: its history is empty (ReadOnlyEngine: complete only when
    /// no operation is missing, an empty changes snapshot, no auto-id
    /// timestamp, its max seq_no that of updates or deletes too), its
    /// last commit its safe commit
    fn recover_closed(&mut self) -> Result<RecoveryResponse, EsException> {
        let request = self.request;
        let lease_id = es_index::shard::peer_recovery_lease_id(&request.target_node.id);
        let (lease, history_uuid, max_seq_no) = self.svc.with_closed_shard(self.shard, |s| {
            if !s.tracker().assigned().iter().any(|c| c.allocation_id == request.target_allocation_id) {
                return Err(delay("source node does not have the shard listed in its state as allocated on the node"));
            }
            let lease: Option<RetentionLease> = s.retention_leases().leases.iter().find(|l| l.id == lease_id).cloned();
            Ok((lease, s.history_uuid().map(str::to_string), s.max_seq_no()))
        })??;
        let seq_no_based = request.starting_seq_no != UNASSIGNED_SEQ_NO
            && request.metadata_snapshot.user_data("history_uuid") == history_uuid.as_deref()
            && request.starting_seq_no > max_seq_no
            && lease.as_ref().is_some_and(|l| l.retaining_sequence_number <= request.starting_seq_no);
        let (starting_seq_no, files) =
            if seq_no_based { (request.starting_seq_no, SendFileResult::default()) } else { self.file_based_closed()? };

        let started = Instant::now();
        self.send(&RecoveryRequest::PrepareTranslog { total_translog_ops: 0 }, INTERNAL_ACTION_TIMEOUT)
            .map_err(|e| recovery_engine(&request.shard_id, 1, "prepare target for translog failed", e))?;
        let prepare_millis = started.elapsed().as_millis() as i64;

        let mapping_version = self.svc.metadata().mapping_version;
        let figures = self.svc.with_closed_shard(self.shard, |s| -> Result<_, EsException> {
            s.initiate_tracking(&request.target_allocation_id)?;
            // IndexRequest.UNSET_AUTO_GENERATED_TIMESTAMP
            Ok((0, -1, s.max_seq_no(), s.retention_leases().clone(), mapping_version))
        })??;
        let started = Instant::now();
        let (sent, target_local_checkpoint) = self
            .phase2(starting_seq_no, max_seq_no, Vec::new(), figures)
            .map_err(|e| recovery_engine(&request.shard_id, 2, "failed to send/replay operations", e))?;
        let phase2_millis = started.elapsed().as_millis() as i64;

        self.finalize(target_local_checkpoint, starting_seq_no - 1)?;
        Ok(RecoveryResponse {
            file_names: files.names,
            file_sizes: files.sizes,
            existing_file_names: files.existing_names,
            existing_file_sizes: files.existing_sizes,
            total_size: files.total_size,
            existing_total_size: files.existing_total_size,
            phase1_time: files.took_millis,
            phase1_throttling_wait_time: 0,
            start_time: prepare_millis,
            phase2_operations: sent,
            phase2_time: phase2_millis,
        })
    }

    /// The file-based part of recoverToTarget from a NoOpEngine copy: its
    /// last commit, the target's lease removed, then phase1 (no operation
    /// to estimate)
    fn file_based_closed(&mut self) -> Result<(i64, SendFileResult), EsException> {
        let (dir, local_checkpoint) = self.svc.with_closed_shard(self.shard, |s| (s.index_dir(), s.local_checkpoint()))?;
        let names: Vec<String> = std::fs::read_dir(&dir)
            .map_err(|e| EsException::java("i_o_exception", e.to_string()))?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let (segments_file, _) = core_codec_lucene::segment_infos::latest_segments_file(&names)
            .ok_or_else(|| EsException::java("index_not_found_exception", format!("no segments* file found in {}", dir.display())))?;
        let starting_seq_no = local_checkpoint + 1;
        let target = self.request.target_node.id.clone();
        self.svc.with_closed_shard(self.shard, |s| s.remove_peer_recovery_lease(&target))??;
        let result = self.phase1(&dir, &segments_file, starting_seq_no, 0)?;
        Ok((starting_seq_no, result))
    }

    /// estimateNumberOfHistoryOperations
    fn count_changes(&self, starting_seq_no: i64) -> Result<i32, EsException> {
        let mut shard = self.svc.shard(self.shard)?;
        shard.engine.count_changes(starting_seq_no, i64::MAX).map_err(|e| self.engine_error(e))
    }

    /// The file-based part of recoverToTarget: the safe commit held, the
    /// target's lease removed, then phase1. Returns the starting seq_no.
    fn file_based(&mut self) -> Result<(i64, SendFileResult), EsException> {
        let shard_id = &self.request.shard_id;
        let (held, dir) = {
            let mut shard = self.svc.shard(self.shard)?;
            let held = shard
                .engine
                .acquire_safe_commit()
                .map_err(|e| recovery_engine(shard_id, 1, "snapshot failed", self.engine_error(e)))?;
            (held, shard.engine.index_dir().to_path_buf())
        };
        let local_checkpoint: i64 = held
            .user_data
            .get("local_checkpoint")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| EsException::java("illegal_state_exception", "the safe commit has no local checkpoint"))?;
        let starting_seq_no = local_checkpoint + 1;
        let estimate = self.count_changes(starting_seq_no)?;
        // the target's earlier copy may have a lease ahead of this commit
        self.svc.shard(self.shard)?.remove_peer_recovery_lease(&self.request.target_node.id)?;
        let result = self.phase1(&dir, &held.segments_file, starting_seq_no, estimate);
        // the commit stays held until its files are sent and cleaned
        drop(held);
        Ok((starting_seq_no, result?))
    }

    /// phase1: the commit's files the target lacks, then its lease, then
    /// every other file removed on the target
    fn phase1(&mut self, dir: &Path, segments_file: &str, starting_seq_no: i64, ops: i32) -> Result<SendFileResult, EsException> {
        let started = Instant::now();
        let shard_id = self.request.shard_id.clone();
        let wrap = |e: EsException| {
            EsException::new("recover_files_recovery_exception", "Failed to transfer [0] files with total size of [0b]", e.status)
                .with_shard(&shard_id.index, &shard_id.index_uuid, shard_id.shard as u32)
                .with_cause(e)
        };
        let commit = store_metadata::load_commit(dir, segments_file).map_err(wrap)?;
        let source_files = store_metadata::hash_map_ordered(&commit.files);
        // PeerOnlyRecoveryPlannerService: the missing and different files
        // from this node, none from a snapshot
        let diff = store_metadata::recovery_diff(&source_files, &self.request.metadata_snapshot.files);
        let to_recover: Vec<StoreFileMetadata> = diff.missing.iter().chain(&diff.different).cloned().collect();
        let mut result = SendFileResult {
            names: to_recover.iter().map(|f| f.name.clone()).collect(),
            sizes: to_recover.iter().map(|f| f.length).collect(),
            total_size: to_recover.iter().chain(&diff.identical).map(|f| f.length).sum(),
            existing_names: diff.identical.iter().map(|f| f.name.clone()).collect(),
            existing_sizes: diff.identical.iter().map(|f| f.length).collect(),
            existing_total_size: diff.identical.iter().map(|f| f.length).sum(),
            took_millis: 0,
        };
        let files_info = RecoveryRequest::FilesInfo {
            file_names: result.names.clone(),
            file_sizes: result.sizes.clone(),
            existing_file_names: result.existing_names.clone(),
            existing_file_sizes: result.existing_sizes.clone(),
            total_translog_ops: ops,
        };
        self.send(&files_info, INTERNAL_ACTION_TIMEOUT)?;
        self.send_files(dir, to_recover, ops)?;
        // createRetentionLease: the primary's own lease cloned for the
        // target, else one from the starting seq_no
        let target = &self.request.target_node.id;
        let global_checkpoint = if self.svc.is_closed() {
            self.svc.with_closed_shard(self.shard, |s| s.create_peer_recovery_lease(target, starting_seq_no))??;
            self.svc.with_closed_shard(self.shard, |s| s.global_checkpoint())?
        } else {
            self.svc.shard(self.shard)?.create_peer_recovery_lease(target, starting_seq_no)?;
            self.svc.shard(self.shard)?.engine.global_checkpoint()
        };
        let snapshot = MetadataSnapshot {
            files: source_files,
            commit_user_data: commit.user_data.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            num_docs: commit.num_docs,
        };
        let clean = RecoveryRequest::CleanFiles { snapshot, total_translog_ops: ops, global_checkpoint };
        self.send(&clean, Duration::MAX)?;
        result.took_millis = started.elapsed().as_millis() as i64;
        Ok(result)
    }

    /// sendFiles: smallest first, each in chunks of the chunk size; a file
    /// whose hash is its contents is sent from the hash in one chunk
    fn send_files(&mut self, dir: &Path, mut files: Vec<StoreFileMetadata>, ops: i32) -> Result<(), EsException> {
        files.sort_by_key(|f| f.length);
        for md in files {
            if md.hash_equals_contents() {
                let throttle = self.limiter.maybe_pause(md.hash.len());
                let chunk = RecoveryRequest::FileChunk {
                    content: md.hash.clone(),
                    metadata: md,
                    position: 0,
                    last_chunk: true,
                    total_translog_ops: ops,
                    source_throttle_time_nanos: throttle,
                };
                self.send(&chunk, INTERNAL_ACTION_TIMEOUT)?;
                continue;
            }
            let bytes = std::fs::read(dir.join(&md.name))
                .map_err(|e| EsException::java("no_such_file_exception", format!("{}: {e}", md.name)))?;
            if bytes.len() as i64 != md.length {
                return Err(EsException::java(
                    "corrupt_index_exception",
                    format!("the length of [{}] is [{}], its metadata says [{}]", md.name, bytes.len(), md.length),
                ));
            }
            let mut position = 0usize;
            loop {
                let end = (position + CHUNK_SIZE).min(bytes.len());
                let throttle = self.limiter.maybe_pause(end - position);
                let chunk = RecoveryRequest::FileChunk {
                    metadata: md.clone(),
                    position: position as i64,
                    content: bytes[position..end].to_vec(),
                    last_chunk: end == bytes.len(),
                    total_translog_ops: ops,
                    source_throttle_time_nanos: throttle,
                };
                self.send(&chunk, INTERNAL_ACTION_TIMEOUT)?;
                position = end;
                if position == bytes.len() {
                    break;
                }
            }
        }
        Ok(())
    }

    /// phase2 (OperationBatchSender): the operations from the starting
    /// seq_no to the ending one in batches of about the chunk size, at
    /// least one (empty when there is nothing to send). Returns the
    /// operations sent and the target's local checkpoint.
    fn phase2(
        &mut self,
        starting_seq_no: i64,
        ending_seq_no: i64,
        snapshot: Vec<es_codec::translog_ops::Operation>,
        figures: (i32, i64, i64, es_codec::state_format::RetentionLeases, i64),
    ) -> Result<(i32, i64), EsException> {
        let (total, max_seen_auto_id_timestamp, max_seq_no_of_updates_or_deletes, retention_leases, mapping_version) = figures;
        let mut ops = snapshot.into_iter().filter(|op| (starting_seq_no..=ending_seq_no).contains(&op.seq_no())).peekable();
        let (mut sent, mut target_local_checkpoint) = (0i32, -1i64);
        loop {
            let mut batch = Vec::new();
            let mut size = 0i64;
            while let Some(op) = ops.next() {
                size += op.estimate_size();
                batch.push(op);
                if size >= CHUNK_SIZE as i64 {
                    break;
                }
            }
            sent += batch.len() as i32;
            let request = RecoveryRequest::TranslogOps {
                operations: batch,
                total_translog_ops: total,
                max_seen_auto_id_timestamp,
                max_seq_no_of_updates_or_deletes,
                retention_leases: retention_leases.clone(),
                mapping_version,
            };
            let response = self.send(&request, INTERNAL_ACTION_LONG_TIMEOUT)?;
            let checkpoint = es_transport::recovery::read_translog_ops_response(&response)
                .map_err(|e| EsException::java("illegal_state_exception", e.0))?;
            target_local_checkpoint = target_local_checkpoint.max(checkpoint);
            if ops.peek().is_none() {
                return Ok((sent, target_local_checkpoint));
            }
        }
    }

    /// finalizeRecovery: the target in sync, told the global checkpoint,
    /// which the primary then records for it
    fn finalize(&mut self, target_local_checkpoint: i64, trim_above_seq_no: i64) -> Result<(), EsException> {
        let aid = &self.request.target_allocation_id;
        if self.svc.is_closed() {
            let global_checkpoint = self.svc.with_closed_shard(self.shard, |s| -> Result<i64, EsException> {
                if s.mark_allocation_in_sync(aid, target_local_checkpoint)? == es_index::shard::InSync::Pending {
                    return Err(EsException::not_supported(format!(
                        "the local checkpoint [{target_local_checkpoint}] of the recovered copy is below the global checkpoint \
                         [{}], and waiting for it is not supported yet",
                        s.global_checkpoint()
                    )));
                }
                Ok(s.global_checkpoint())
            })??;
            self.send(&RecoveryRequest::Finalize { global_checkpoint, trim_above_seq_no }, INTERNAL_ACTION_LONG_TIMEOUT)?;
            self.svc.with_closed_shard(self.shard, |s| s.update_global_checkpoint_for_shard(aid, global_checkpoint))?;
            return Ok(());
        }
        let global_checkpoint = {
            let mut shard = self.svc.shard(self.shard)?;
            if shard.mark_allocation_in_sync(aid, target_local_checkpoint)? == es_index::shard::InSync::Pending {
                // Elasticsearch waits for the copy's local checkpoint to
                // reach the global checkpoint through replication, which
                // this node does not do yet
                return Err(EsException::not_supported(format!(
                    "the local checkpoint [{target_local_checkpoint}] of the recovered copy is below the global checkpoint \
                     [{}], and waiting for it is not supported yet",
                    shard.engine.global_checkpoint()
                )));
            }
            shard.engine.global_checkpoint()
        };
        self.send(&RecoveryRequest::Finalize { global_checkpoint, trim_above_seq_no }, INTERNAL_ACTION_LONG_TIMEOUT)?;
        self.svc.shard(self.shard)?.update_global_checkpoint_for_shard(aid, global_checkpoint);
        Ok(())
    }
}

/// A failed request to the target, as the transport layer reports it
pub(crate) fn remote_failure(action: &str, error: es_transport::client::RequestError) -> EsException {
    use es_transport::client::RequestError;
    match error {
        RequestError::Remote(r) => match r.full {
            Some(full) => crate::ccs::es_exception(&full),
            None => EsException::java("exception", r.describe()),
        },
        RequestError::Transport(m) => EsException::new("node_disconnected_exception", m, 500),
        RequestError::Timeout(m) => {
            EsException::new("receive_timeout_transport_exception", format!("[{action}] {m}"), 500)
        }
    }
}
