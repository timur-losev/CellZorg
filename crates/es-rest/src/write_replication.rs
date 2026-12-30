// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/support/replication/ReplicationOperation.java (handlePrimaryResult,
//     markUnavailableShardsAsStale, performOnReplicas, performOnReplica,
//     updateCheckPoints, the replica failure's handling)
//   action/support/replication/ReplicationResponse.java (ShardInfo, Failure)
//   action/support/replication/TransportReplicationAction.java
//     (ReplicasProxy.performOn, executePrimaryRequest's post-operation sync)
//   action/support/replication/TransportWriteAction.java
//     (WriteActionReplicasProxy.failShardIfNeeded, markShardCopyAsStaleIfNeeded)
//   action/support/TransportActions.java (isShardNotAvailableException)
//   action/bulk/TransportShardBulkAction.java (the replica request: the shard
//     request with each item's primary response)
//   action/bulk/BulkPrimaryExecutionContext.java (markAsCompleted: an update
//     item that wrote carries the request it was translated to)
//   action/update/UpdateHelper.java (the translated requests' fields)
//   index/shard/IndexShard.java (maybeSyncGlobalCheckpoint)
//   index/seqno/GlobalCheckpointSyncAction.java
//   index/seqno/RetentionLeaseBackgroundSyncAction.java
//   action/admin/indices/refresh/TransportShardRefreshAction.java
//     (ShardRefreshReplicaRequest)
//   action/admin/indices/flush/TransportFlushAction.java (newShardRequest)
//   action/admin/indices/flush/ShardFlushRequest.java (ActiveShardCount.NONE)
//   action/admin/indices/close/TransportVerifyShardBeforeCloseAction.java
//     (the replica's phases; ReplicasProxy fails no copy)
//   action/support/master/AcknowledgedRequest.java (DEFAULT_ACK_TIMEOUT)
//   cluster/routing/ShardRouting.java (shortSummary)
//   cluster/routing/UnassignedInfo.java (shortSummary)
//   cluster/routing/SplitShardCountSummary.java (forIndexing)
//
// The primary's side of write replication: once this node's primary ran a
// shard request, the same request, with what the primary did, goes to the
// copies the primary tracks on other nodes; each copy's answer moves its
// checkpoints, and a copy that fails is failed at the master (this node)
// and reported in the response's shard info.
//
// JVM artifacts, replaced: the listener chains (PendingReplicationActions,
// the RefCountingListener over the replicas) are one blocking round of
// requests sent in parallel threads. Not ported: the retries of a replica
// request on a retryable failure (RetryableAction: a rejected or circuit-
// broken replica request fails the copy here), the replica request's
// cancellation when the replication group changes (the copy is failed by
// the master anyway).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use es_codec::stream::StreamOut;
use es_index::errors::{status_name, EsException};
use es_index::indices::{IndexService, ReplicaCopy, ReplicaSync, ReplicaSyncHook, UnassignedReplica};
use es_transport::client::{Connection, RequestError};
use es_transport::exception::from_es_exception;
use es_transport::get::ShardId;
use es_transport::version::TransportVersion;
use es_transport::replication::{replica_action, ReplicaResponse, ReplicaTarget, ShardInfo, ShardInfoFailure};

use es_codec::translog_ops::UNASSIGNED_SEQ_NO;
use es_index::engine::WriteResult;
use es_index::rollover::TimeValue;
use es_index::version_type::VersionType;
use es_transport::bulk::{
    BulkItemFailure, BulkItemRequest, BulkItemResponse, BulkShardRequest, DeleteRequest, DocWriteRequest, DocWriteResponse, IndexRequest,
    ResponseKind, BULK_SHARD_ACTION_NAME, OP_CREATE, OP_DELETE, OP_INDEX, OP_UPDATE,
};
use es_transport::get::WireVersionType;
use es_transport::replication::{
    FlushRequest, ReplicationHeader, RetentionLeaseSyncRequest, ShardFlushRequest, WireRefreshPolicy, FLUSH_SHARD_ACTION_NAME,
    GLOBAL_CHECKPOINT_SYNC_ACTION_NAME, REFRESH_SHARD_ACTION_NAME, RETENTION_LEASE_BACKGROUND_SYNC_ACTION_NAME,
};
use es_transport::update::UpdateRequest as WireUpdateRequest;

use crate::action::Node;
use crate::documents::{RefreshPolicy, WriteItem};
use crate::replica_allocation::{fail_copy, FailedCopy};
use crate::json::string;

/// ReplicationResponse.ShardInfo: the copies an operation was meant for,
/// those it succeeded on, and the failures of the others
#[derive(Debug, Clone)]
pub(crate) struct ShardsInfo {
    pub total: u32,
    pub successful: u32,
    pub failures: Vec<CopyFailure>,
}

/// ReplicationResponse.ShardInfo.Failure of a replica
#[derive(Debug, Clone)]
pub(crate) struct CopyFailure {
    pub index: String,
    pub index_uuid: String,
    pub shard: u32,
    pub node_id: String,
    /// the failure as ExceptionsHelper.unwrapCause gives it
    pub cause: EsException,
}

impl ShardsInfo {
    /// The primary alone succeeded (no copy on another node took part)
    pub(crate) fn primary_only(total: u32) -> ShardsInfo {
        ShardsInfo { total, successful: 1, failures: Vec::new() }
    }

    /// ShardInfo.toXContent
    pub(crate) fn json(&self) -> String {
        let mut out = format!(
            r#"{{"total":{},"successful":{},"failed":{}"#,
            self.total,
            self.successful,
            self.failures.len()
        );
        if !self.failures.is_empty() {
            let failures: Vec<String> = self
                .failures
                .iter()
                .map(|f| {
                    format!(
                        r#"{{"_index":{},"_shard":{},"_node":{},"reason":{{{}}},"status":"{}","primary":false}}"#,
                        string(&f.index),
                        f.shard,
                        string(&f.node_id),
                        crate::rest::exception_fields(&f.cause, false),
                        status_name(f.cause.status)
                    )
                })
                .collect();
            out.push_str(&format!(r#","failures":[{}]"#, failures.join(",")));
        }
        out.push('}');
        out
    }

    /// ShardInfo.writeTo
    pub(crate) fn wire(&self) -> ShardInfo {
        ShardInfo {
            total: self.total as i32,
            successful: self.successful as i32,
            failures: self
                .failures
                .iter()
                .map(|f| ShardInfoFailure {
                    shard_id: ShardId { index: f.index.clone(), index_uuid: f.index_uuid.clone(), shard: f.shard as i32 },
                    node_id: Some(f.node_id.clone()),
                    cause: from_es_exception(&f.cause),
                    status: status_name(f.cause.status).to_string(),
                    primary: false,
                })
                .collect(),
        }
    }
}

/// TransportActions.isShardNotAvailableException, of an unwrapped failure
fn shard_not_available(e: &EsException) -> bool {
    matches!(
        e.error_type.as_str(),
        "shard_not_found_exception"
            | "index_not_found_exception"
            | "illegal_index_shard_state_exception"
            | "index_shard_closed_exception"
            | "index_shard_not_recovering_exception"
            | "index_shard_not_started_exception"
            | "index_shard_recovering_exception"
            | "index_shard_relocated_exception"
            | "index_shard_started_exception"
            | "shard_not_in_primary_mode_exception"
            | "no_shard_available_action_exception"
            | "unavailable_shards_exception"
            | "already_closed_exception"
    )
}

/// One copy the primary replicates to
struct Target {
    allocation_id: String,
    node_id: String,
    connection: Option<Arc<Connection>>,
}

/// ReplicationOperation.handlePrimaryResult for a primary operation that
/// replicates (`action` is the shard action, e.g. indices:data/write/bulk[s];
/// `request` writes the replica request after the target's header, in
/// the connection's transport version): the request sent to every tracked
/// copy, each answer applied to the copy's checkpoints. A write
/// (TransportWriteAction's WriteActionReplicasProxy) first marks the
/// unavailable in-sync copies stale and fails each copy that fails it;
/// any other operation (ReplicasProxy: a refresh, a sync) leaves both be.
pub(crate) fn replicate(
    node: &Node,
    svc: &IndexService,
    shard: u32,
    action: &str,
    write: bool,
    request: &(dyn Fn(&mut StreamOut, TransportVersion) + Sync),
) -> ShardsInfo {
    let total = 1 + svc.number_of_replicas();
    let shard_id = ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 };
    let (targets, unavailable, primary_term, global_checkpoint, max_seq_no_of_updates_or_deletes) = match svc.shard(shard) {
        Ok(s) => (
            s.replication_targets(),
            if write { s.unavailable_in_sync_copies() } else { Vec::new() },
            s.engine.primary_term(),
            s.engine.global_checkpoint(),
            s.engine.max_seq_no_of_updates_or_deletes(),
        ),
        Err(_) => return ShardsInfo::primary_only(total),
    };
    if targets.is_empty() && unavailable.is_empty() {
        return ShardsInfo::primary_only(total);
    }
    // markUnavailableShardsAsStale
    for allocation_id in &unavailable {
        let stale = FailedCopy {
            shard_id: &shard_id,
            allocation_id,
            primary_term,
            message: "mark copy as stale",
            failure: None,
            mark_as_stale: true,
            cancelled: false,
        };
        if let Err(e) = fail_copy(node, &stale) {
            eprintln!("[WARN ][o.e.a.s.r.ReplicationOperation] [{}][{shard}] failed to mark [{allocation_id}] as stale: {}", svc.name(), e.reason);
        }
    }
    let header = (primary_term, global_checkpoint, max_seq_no_of_updates_or_deletes);
    let (targets, answers) = send_to_copies(node, targets, header, &replica_action(action), request);
    let mut info = ShardsInfo::primary_only(total);
    let mut failed = Vec::new();
    for (target, answer) in targets.iter().zip(answers) {
        match answer {
            Ok(r) => {
                info.successful += 1;
                // ReplicationOperation.updateCheckPoints
                if let Ok(mut s) = svc.shard(shard) {
                    s.update_local_checkpoint_for_shard(&target.allocation_id, r.local_checkpoint);
                    s.update_global_checkpoint_for_shard(&target.allocation_id, r.global_checkpoint);
                }
            }
            Err((cause, described)) => {
                if !shard_not_available(&cause) {
                    info.failures.push(CopyFailure {
                        index: svc.name().to_string(),
                        index_uuid: svc.uuid().to_string(),
                        shard,
                        node_id: target.node_id.clone(),
                        cause: cause.clone(),
                    });
                }
                if write {
                    failed.push((target, cause, described));
                }
            }
        }
    }
    // WriteActionReplicasProxy.failShardIfNeeded
    for (target, cause, described) in failed {
        let message = format!("failed to perform {action} on replica {}", routing_summary(svc, shard, &target.allocation_id));
        if !shard_not_available(&cause) {
            eprintln!("[WARN ][o.e.a.b.TransportShardBulkAction] [{}][{shard}] {message}: {}", svc.name(), cause.reason);
        }
        let failure = described.unwrap_or_else(|| format!("{}: {}", cause.error_type, cause.reason));
        let entry = FailedCopy {
            shard_id: &shard_id,
            allocation_id: &target.allocation_id,
            primary_term,
            message: &message,
            failure: Some(failure),
            mark_as_stale: true,
            cancelled: false,
        };
        if let Err(e) = fail_copy(node, &entry) {
            eprintln!("[WARN ][o.e.a.s.r.ReplicationOperation] [{}][{shard}] failed to fail the replica: {}", svc.name(), e.reason);
        }
    }
    info
}

/// ReplicasProxy.performOn for each copy, in parallel: the replica
/// request (`request` written after the target's header) sent to the
/// copies of `targets` (allocation id, node id) with the primary's term,
/// global checkpoint and max seq_no of updates or deletes; their answers
/// in the same order (a failure with its remote description)
#[allow(clippy::type_complexity)]
fn send_to_copies(
    node: &Node,
    targets: Vec<(String, String)>,
    (primary_term, global_checkpoint, max_seq_no_of_updates_or_deletes): (i64, i64, i64),
    replica_action: &str,
    request: &(dyn Fn(&mut StreamOut, TransportVersion) + Sync),
) -> (Vec<Target>, Vec<Result<ReplicaResponse, (EsException, Option<String>)>>) {
    let followers = crate::node_fanout::followers(node);
    let targets: Vec<Target> = targets
        .into_iter()
        .map(|(allocation_id, node_id)| {
            let connection = followers.iter().find(|(n, _)| n.id == node_id).map(|(_, c)| c.clone());
            Target { allocation_id, node_id, connection }
        })
        .collect();
    // ReplicasProxy.performOn: no timeout (TransportRequestOptions.EMPTY)
    let answers: Vec<Result<ReplicaResponse, (EsException, Option<String>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|t| {
                scope.spawn(move || {
                    let Some(connection) = &t.connection else {
                        let e = EsException::new(
                            "node_not_connected_exception",
                            format!("[{}] Node not connected", t.node_id),
                            500,
                        );
                        return Err((e, None));
                    };
                    let header = ReplicaTarget {
                        target_allocation_id: t.allocation_id.clone(),
                        primary_term,
                        global_checkpoint,
                        max_seq_no_of_updates_or_deletes,
                    };
                    let mut out = StreamOut::new();
                    header.write(&mut out, |out| request(out, connection.version()));
                    match connection.request(replica_action, &out.into_bytes(), Duration::MAX) {
                        Ok(bytes) => ReplicaResponse::read(&bytes).map_err(|e| {
                            (EsException::internal(format!("an unreadable [{replica_action}] response: {e}")), None)
                        }),
                        Err(error) => {
                            let described = match &error {
                                RequestError::Remote(r) => Some(r.describe()),
                                _ => None,
                            };
                            Err((crate::recovery_source::remote_failure(replica_action, error), described))
                        }
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("a replica request thread")).collect()
    });
    (targets, answers)
}

/// TransportShardBulkAction's replica request: the shard request with
/// each item's primary response (an update item that wrote as the request
/// it was translated to, `translated`), replicated to the copies on other
/// nodes; the replicas skip the failed items and the noops.
#[allow(clippy::too_many_arguments)]
pub(crate) fn replicate_bulk(
    node: &Node,
    svc: &IndexService,
    shard: u32,
    items: &[(&WriteItem, i64)],
    translated: &[Option<WriteItem>],
    results: &[Result<(WriteResult, Option<String>), EsException>],
    refresh: RefreshPolicy,
    split_summary: Option<i32>,
) -> ShardsInfo {
    let shard_id = ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 };
    let request = BulkShardRequest {
        header: ReplicationHeader {
            parent_task: None,
            shard_id: Some(shard_id.clone()),
            // the active shard count ReroutePhase resolved (the index's
            // default, one copy, is the only one this node waits for)
            wait_for_active_shards: 1,
            timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
            index: svc.name().to_string(),
            routed_based_on_cluster_version: node.indices.as_ref().map_or(0, |i| i.state_view().version),
        },
        refresh_policy: match refresh {
            RefreshPolicy::None => WireRefreshPolicy::None,
            RefreshPolicy::Immediate => WireRefreshPolicy::Immediate,
            RefreshPolicy::WaitUntil => WireRefreshPolicy::WaitUntil,
        },
        items: items
            .iter()
            .zip(translated)
            .zip(results)
            .enumerate()
            .map(|(i, (((item, auto_generated_timestamp), translated), result))| {
                Some(replica_item(svc.name(), i as i32, item, translated.as_ref(), *auto_generated_timestamp, result))
            })
            .collect(),
        is_simulated: false,
        // SplitShardCountSummary.forIndexing: the shard count (no index of
        // this node is resharded in place)
        split_shard_count_summary: split_summary.or(Some(svc.number_of_shards() as i32)),
    };
    replicate(node, svc, shard, BULK_SHARD_ACTION_NAME, true, &|out, version| request.write(out, version))
}

/// TransportShardRefreshAction's replication: the refresh of the
/// primary's copies on other nodes (ShardRefreshReplicaRequest, a plain
/// ReplicationRequest of the shard)
pub(crate) fn replicate_refresh(node: &Node, svc: &IndexService, shard: u32) -> ShardsInfo {
    let header = ReplicationHeader {
        parent_task: None,
        shard_id: Some(ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 }),
        wait_for_active_shards: -2,
        timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
        index: svc.name().to_string(),
        routed_based_on_cluster_version: 0,
    };
    replicate(node, svc, shard, REFRESH_SHARD_ACTION_NAME, false, &|out, version| header.write(out, version))
}

/// TransportShardFlushAction's replication: the flush of the primary's
/// copies on other nodes (the shard request of TransportFlushAction,
/// which waits for no active copy; its timeout the flush request's, if
/// it has one)
pub(crate) fn replicate_flush(node: &Node, svc: &IndexService, shard: u32, flush: &FlushRequest) -> ShardsInfo {
    let request = ShardFlushRequest {
        header: ReplicationHeader {
            parent_task: None,
            shard_id: Some(ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 }),
            wait_for_active_shards: 0,
            timeout: flush.timeout.clone().unwrap_or_else(|| TimeValue::parse("1m", "timeout").expect("a time value")),
            index: svc.name().to_string(),
            routed_based_on_cluster_version: 0,
        },
        request: flush.clone(),
        // SplitShardCountSummary.forIndexing
        split_shard_count_summary: Some(svc.number_of_shards() as i32),
    };
    replicate(node, svc, shard, FLUSH_SHARD_ACTION_NAME, false, &|out, version| request.write(out, version))
}

/// A BulkItemRequest of the replica request: the item's request as the
/// coordinating node resolved it (the _id the primary gave it, the
/// pipelines run), with the primary's response. An update item that wrote
/// carries the index or delete request it was translated to
/// (BulkPrimaryExecutionContext.markAsCompleted), with the UPDATE response.
fn replica_item(
    index: &str,
    id: i32,
    item: &WriteItem,
    translated: Option<&WriteItem>,
    auto_generated_timestamp: i64,
    result: &Result<(WriteResult, Option<String>), EsException>,
) -> BulkItemRequest {
    let header = ReplicationHeader {
        parent_task: None,
        // never read thin on this node: the index is written
        shard_id: None,
        wait_for_active_shards: -2,
        timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
        index: index.to_string(),
        routed_based_on_cluster_version: 0,
    };
    let doc_id = match result {
        Ok((w, _)) => Some(w.id.clone()),
        Err(_) => item.id.clone(),
    };
    let wire_version_type = |v: VersionType| match v {
        VersionType::Internal => WireVersionType::Internal,
        VersionType::External => WireVersionType::External,
        VersionType::ExternalGte => WireVersionType::ExternalGte,
    };
    // the request the replicas run: the item's own, or, for an update
    // that wrote, the one it was translated to; a noop or failed update
    // keeps its update request
    let (written, translated_from) = match (&item.update, translated, result) {
        (None, _, _) => (Some(item), None),
        (Some(update), Some(t), Ok(_)) => (Some(t), Some(update)),
        (Some(_), _, _) => (None, None),
    };
    let request = match written {
        None => {
            let update = item.update.as_ref().expect("an update item");
            // the replicas skip it: only its identity travels (see
            // DIVERGENCES.md)
            let request = WireUpdateRequest {
                parent_task: None,
                index: index.to_string(),
                shard_id: None,
                timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
                concrete_index: None,
                wait_for_active_shards: -2,
                id: update.id.clone(),
                routing: item.routing.clone(),
                script: None,
                retry_on_conflict: update.retry_on_conflict,
                refresh_policy: WireRefreshPolicy::None,
                doc: None,
                fetch_source: None,
                upsert: None,
                doc_as_upsert: false,
                if_seq_no: update.if_seq_no,
                if_primary_term: update.if_primary_term,
                detect_noop: true,
                scripted_upsert: false,
                require_alias: item.require_alias,
                split_shard_count_summary: None,
            };
            DocWriteRequest::Update(Box::new(request))
        }
        Some(r) if r.delete => DocWriteRequest::Delete(DeleteRequest {
            header,
            refresh_policy: WireRefreshPolicy::None,
            id: r.id.clone().or(doc_id.clone()).unwrap_or_default(),
            routing: r.routing.clone(),
            version: r.version,
            version_type: wire_version_type(r.version_type),
            if_seq_no: r.if_seq_no,
            if_primary_term: r.if_primary_term,
        }),
        Some(r) => {
            // the pipelines of the request: an index request the ingest
            // phase resolved (and ran) reads "_none"; UpdateHelper's new
            // index request of a merged or scripted source (a scripted
            // upsert's too) never went through it. An upsert writes the
            // update's own upsert (or doc_as_upsert) request.
            let resolved = match translated_from {
                None => true,
                Some(u) => r.create && !u.is_scripted_upsert(),
            };
            let none = || resolved.then(|| "_none".to_string());
            DocWriteRequest::Index(IndexRequest {
                header,
                refresh_policy: WireRefreshPolicy::None,
                id: r.id.clone().or(doc_id.clone()),
                routing: r.routing.clone(),
                content_type: Some(0),
                source: r.source.clone(),
                op_type: if r.create { OP_CREATE } else { OP_INDEX },
                // the version as requested (IndexRequest.writeTo writes
                // the field, not resolveVersionDefaults)
                version: r.version,
                version_type: wire_version_type(r.version_type),
                pipeline: none(),
                final_pipeline: none(),
                is_pipeline_resolved: resolved,
                is_retry: false,
                auto_generated_timestamp: if translated_from.is_some() { -1 } else { auto_generated_timestamp },
                if_seq_no: r.if_seq_no,
                if_primary_term: r.if_primary_term,
                require_alias: r.require_alias,
                dynamic_templates: r.templates.names.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                list_executed_pipelines: r.list_executed_pipelines,
                executed_pipelines: r.list_executed_pipelines.then(|| r.executed_pipelines.clone()),
                require_data_stream: r.require_data_stream,
                include_source_on_error: true,
                tsid: None,
                dynamic_template_params: r
                    .templates
                    .params
                    .iter()
                    .map(|(k, v)| (k.clone(), v.iter().map(|(a, b)| (a.clone(), b.clone())).collect()))
                    .collect(),
            })
        }
    };
    let op_type = match () {
        _ if item.update.is_some() => OP_UPDATE,
        _ if item.delete => OP_DELETE,
        _ if item.create => OP_CREATE,
        _ => OP_INDEX,
    };
    let outcome = match result {
        Ok((w, get)) => Ok(DocWriteResponse {
            shard_info: ShardInfo::new(0, 0),
            id: w.id.clone(),
            version: w.version,
            seq_no: w.seq_no,
            primary_term: w.primary_term,
            forced_refresh: false,
            result: crate::shard_bulk::wire_result(w.result),
            kind: match op_type {
                // processUpdateResponse: the get result over the source
                // written (UpdateHelper's, for a noop)
                OP_UPDATE => ResponseKind::Update {
                    get: crate::shard_bulk::wire_get(index, &w.id, w.version, w.seq_no, w.primary_term, get.clone()),
                },
                OP_DELETE => ResponseKind::Delete,
                _ => ResponseKind::Index { executed_pipelines: None, failure_store_status: 0 },
            },
        }),
        // a failure before a sequence number was generated, which the
        // replicas skip
        Err(e) => Err(BulkItemFailure {
            index: index.to_string(),
            id: doc_id,
            cause: from_es_exception(e),
            seq_no: UNASSIGNED_SEQ_NO,
            term: 0,
            aborted: false,
            failure_store_status: 0,
        }),
    };
    BulkItemRequest { id, request, primary_response: Some(BulkItemResponse { id, op_type, outcome }) }
}

/// TransportVerifyShardBeforeCloseAction's replication: a phase run on the
/// copies on other nodes of a primary held here (its operations blocked),
/// with the index's closing block; the close request's ack timeout is the
/// request's (AcknowledgedRequest.DEFAULT_ACK_TIMEOUT, 30s, without one).
/// ReplicasProxy fails no copy: a copy that fails, unless the shard is
/// not available there, fails the closing of the index.
fn verify_before_close(
    node: &Node,
    svc: &IndexService,
    shard: u32,
    primary: &mut es_index::shard::IndexShard,
    block: &str,
    phase1: bool,
    ack_timeout: Option<i64>,
) -> Result<(), EsException> {
    use es_transport::replication::{VerifyShardBeforeCloseRequest, VERIFY_SHARD_BEFORE_CLOSE_ACTION_NAME};
    let targets = primary.replication_targets();
    if targets.is_empty() {
        return Ok(());
    }
    let timeout = match ack_timeout {
        Some(ms) => TimeValue::parse(&format!("{ms}ms"), "timeout")?,
        None => TimeValue::parse("30s", "timeout")?,
    };
    let request = VerifyShardBeforeCloseRequest {
        header: ReplicationHeader {
            parent_task: None,
            shard_id: Some(ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 }),
            wait_for_active_shards: -2,
            timeout,
            index: svc.name().to_string(),
            routed_based_on_cluster_version: 0,
        },
        block: es_transport::blocks::WireBlock {
            uuid: Some(block.to_string()),
            ..es_transport::blocks::WireBlock::of_index_block(&es_index::blocks::INDEX_CLOSING_BLOCK)
        },
        phase1,
    };
    let header =
        (primary.engine.primary_term(), primary.engine.global_checkpoint(), primary.engine.max_seq_no_of_updates_or_deletes());
    let action = replica_action(VERIFY_SHARD_BEFORE_CLOSE_ACTION_NAME);
    let (targets, answers) = send_to_copies(node, targets, header, &action, &|out, version| request.write(out, version));
    for (target, answer) in targets.iter().zip(answers) {
        match answer {
            // ReplicationOperation.updateCheckPoints
            Ok(r) => {
                primary.update_local_checkpoint_for_shard(&target.allocation_id, r.local_checkpoint);
                primary.update_global_checkpoint_for_shard(&target.allocation_id, r.global_checkpoint);
            }
            Err((cause, _)) if shard_not_available(&cause) => {}
            Err((cause, _)) => return Err(cause),
        }
    }
    Ok(())
}

/// Install the replication of the primaries' periodic syncs (the index
/// scheduler's global checkpoint and retention lease tasks)
pub fn install(node: &Arc<Node>) {
    let Some(indices) = node.indices.clone() else { return };
    let weak = Arc::downgrade(node);
    let hook: ReplicaSyncHook = Arc::new(move |svc: &Arc<IndexService>, shard: u32, sync: ReplicaSync| {
        if let Some(node) = weak.upgrade() {
            spawn_sync(node, svc.clone(), shard, sync);
        }
    });
    indices.set_replica_sync_hook(hook);
    let weak = Arc::downgrade(node);
    indices.set_close_verify_hook(Arc::new(move |svc, shard, primary, block, phase1, ack_timeout| match weak.upgrade() {
        Some(node) => verify_before_close(&node, svc, shard, primary, block, phase1, ack_timeout),
        None => Ok(()),
    }));
    // the state the node started with, applied: its primaries learn of
    // their in-sync copies on other nodes before the first write
    indices.apply_copies_to_trackers();
}

/// The syncs running, by index uuid and shard: one of a kind at a time
/// per shard (a sync asked for while one runs is covered by it)
fn running() -> &'static Mutex<HashSet<(String, u32, ReplicaSync)>> {
    static RUNNING: OnceLock<Mutex<HashSet<(String, u32, ReplicaSync)>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// A primary's sync, run in the background
fn spawn_sync(node: Arc<Node>, svc: Arc<IndexService>, shard: u32, sync: ReplicaSync) {
    let key = (svc.uuid().to_string(), shard, sync);
    if !running().lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone()) {
        return;
    }
    let started = key.clone();
    let spawned = std::thread::Builder::new().name("replica-sync".into()).spawn(move || {
        let failed = match sync {
            ReplicaSync::GlobalCheckpoint => sync_global_checkpoint(&node, &svc, shard),
            ReplicaSync::RetentionLeases => sync_retention_leases(&node, &svc, shard),
        };
        if let Err(e) = failed {
            eprintln!("[WARN ][o.e.i.s.IndexShard] [{}][{shard}] failed to execute {sync:?} sync: {}", svc.name(), e.reason);
        }
        running().lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
    });
    if let Err(e) = spawned {
        eprintln!("[WARN ][o.e.i.s.IndexShard] failed to start a replica sync: {e}");
        running().lock().unwrap_or_else(|p| p.into_inner()).remove(&started);
    }
}

/// TransportReplicationAction.executePrimaryRequest's post-operation
/// sync (IndexShard.maybeSyncGlobalCheckpoint("post-operation")): after a
/// write, copies that know a global checkpoint behind the primary's learn
/// it in the background
pub(crate) fn maybe_sync_global_checkpoint(node: &Node, svc: &Arc<IndexService>, shard: u32) {
    let needed = svc
        .shard(shard)
        .map(|s| s.tracker().tracked().next().is_some() && s.global_checkpoint_sync_needed())
        .unwrap_or(false);
    if !needed {
        return;
    }
    if let Some(node) = node.this.client().node() {
        spawn_sync(node, svc.clone(), shard, ReplicaSync::GlobalCheckpoint);
    }
}

/// GlobalCheckpointSyncAction: the primary's translog persists its global
/// checkpoint, then each copy learns it
fn sync_global_checkpoint(node: &Node, svc: &IndexService, shard: u32) -> Result<(), EsException> {
    svc.shard(shard)?
        .engine
        .sync_global_checkpoint_to_translog()
        .map_err(|e| EsException::internal(format!("failed to sync the translog: {e}")))?;
    let header = ReplicationHeader {
        parent_task: None,
        shard_id: Some(ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 }),
        // ReroutePhase.resolveRequest: the index's default active shard
        // count, one copy
        wait_for_active_shards: 1,
        timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
        index: svc.name().to_string(),
        routed_based_on_cluster_version: 0,
    };
    replicate(node, svc, shard, GLOBAL_CHECKPOINT_SYNC_ACTION_NAME, false, &|out, version| header.write(out, version));
    Ok(())
}

/// RetentionLeaseBackgroundSyncAction: the primary's retention leases
/// (persisted by the index scheduler's sync) sent to each copy
fn sync_retention_leases(node: &Node, svc: &IndexService, shard: u32) -> Result<(), EsException> {
    let leases = svc.shard(shard)?.retention_leases().clone();
    let request = RetentionLeaseSyncRequest {
        header: ReplicationHeader {
            parent_task: None,
            shard_id: Some(ShardId { index: svc.name().to_string(), index_uuid: svc.uuid().to_string(), shard: shard as i32 }),
            // the Request's own: ActiveShardCount.NONE
            wait_for_active_shards: 0,
            timeout: TimeValue::parse("1m", "timeout").expect("a time value"),
            index: svc.name().to_string(),
            routed_based_on_cluster_version: 0,
        },
        leases,
    };
    replicate(node, svc, shard, RETENTION_LEASE_BACKGROUND_SYNC_ACTION_NAME, false, &|out, version| request.write(out, version));
    Ok(())
}

/// ShardRouting.shortSummary of an assigned replica
fn routing_summary(svc: &IndexService, shard: u32, allocation_id: &str) -> String {
    let copies = svc.replica_copies();
    let copy = copies
        .get(shard as usize)
        .and_then(|c| c.iter().filter_map(ReplicaCopy::assigned).find(|a| a.allocation_id == allocation_id));
    let Some(copy) = copy else {
        return format!("[{}][{shard}], [R], a[id={allocation_id}]", svc.name());
    };
    let mut s = format!("[{}][{shard}], node[{}], [R]", svc.name(), copy.node_id);
    if !copy.started {
        s.push_str(", recovery_source[peer recovery]");
        if let Some(u) = &copy.unassigned_info {
            s.push_str(&format!(", recovery_priority[{}]", u.priority));
        }
    }
    s.push_str(if copy.started { ", s[STARTED]" } else { ", s[INITIALIZING]" });
    s.push_str(&format!(", a[id={allocation_id}]"));
    if let Some(u) = copy.unassigned_info.as_ref().filter(|_| !copy.started) {
        s.push_str(&format!(", {}", unassigned_info_string(u)));
    }
    s.push_str(", failed_attempts[0]");
    if copy.expected_shard_size != -1 {
        s.push_str(&format!(", expected_shard_size[{}]", copy.expected_shard_size));
    }
    s
}

/// UnassignedInfo.toString
pub(crate) fn unassigned_info_string(u: &UnassignedReplica) -> String {
    let mut s = format!("[reason={}], at[{}]", u.reason, crate::aggs::format_date_millis(u.at_millis));
    if u.failed_allocations > 0 {
        s.push_str(&format!(", failed_attempts[{}]", u.failed_allocations));
    }
    if !u.failed_node_ids.is_empty() {
        s.push_str(&format!(", failed_nodes[[{}]]", u.failed_node_ids.join(", ")));
    }
    s.push_str(&format!(", delayed={}", u.delayed));
    if let Some(last) = &u.last_node {
        s.push_str(&format!(", last_node[{last}]"));
    }
    if let Some(details) = crate::cluster_state::unassigned_details(u) {
        s.push_str(&format!(", details[{details}]"));
    }
    s.push_str(&format!(", allocation_status[{}]", u.allocation_status));
    format!("unassigned_info[{s}]")
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::documents::MATCH_ANY;
    use es_index::engine::DocResult;

    #[test]
    fn an_index_item_replicates_as_elasticsearch_sends_it() {
        // a document a primary of Elasticsearch 9.6.0 replicated (the
        // replica request it sent, captured)
        let version = TransportVersion::current();
        let body = include_bytes!("../../es-transport/testdata/bulk_replica_request.bin");
        let (_, captured) = ReplicaTarget::read(body, |input| BulkShardRequest::read_from(input, version)).unwrap();
        let mut expected = captured.items[0].clone().unwrap();
        if let DocWriteRequest::Index(r) = &mut expected.request {
            r.header.shard_id = None;
        }
        let mut item = WriteItem::new("zz-rc".to_string());
        item.id = Some("10".to_string());
        item.source = br#"{"t":"d10","n":10}"#.to_vec();
        let written = WriteResult { id: "10".to_string(), version: 1, seq_no: 10, primary_term: 1, result: DocResult::Created };
        assert_eq!(replica_item("zz-rc", 0, &item, None, -1, &Ok((written, None))), expected);
        assert_eq!(captured.split_shard_count_summary, Some(1));
    }

    #[test]
    fn an_update_that_wrote_replicates_as_its_translated_request() {
        let update = crate::update::UpdateRequest::from_wire(
            "zz-rc".to_string(),
            "7".to_string(),
            None,
            None,
            false,
            Some((br#"{"n":0}"#.as_slice(), MATCH_ANY)),
            Some((br#"{"n":1}"#.as_slice(), MATCH_ANY, None)),
            false,
            true,
            None,
            0,
            UNASSIGNED_SEQ_NO,
            0,
            false,
        )
        .unwrap();
        let mut item = WriteItem::new("zz-rc".to_string());
        item.id = Some("7".to_string());
        item.update = Some(Box::new(update));
        // the merge: a new index request conditioned on the document read
        let mut merged = WriteItem::new("zz-rc".to_string());
        merged.id = Some("7".to_string());
        merged.if_seq_no = 3;
        merged.if_primary_term = 1;
        merged.source = br#"{"n":1}"#.to_vec();
        let written = WriteResult { id: "7".to_string(), version: 2, seq_no: 4, primary_term: 1, result: DocResult::Updated };
        let r = replica_item("zz-rc", 0, &item, Some(&merged), -1, &Ok((written.clone(), None)));
        let DocWriteRequest::Index(request) = &r.request else { panic!("an index request: {:?}", r.request) };
        assert_eq!((request.op_type, request.version, request.if_seq_no, request.if_primary_term), (OP_INDEX, MATCH_ANY, 3, 1));
        assert_eq!((request.pipeline.as_deref(), request.is_pipeline_resolved, request.auto_generated_timestamp), (None, false, -1));
        let response = r.primary_response.unwrap();
        assert_eq!(response.op_type, OP_UPDATE);
        assert!(matches!(response.outcome, Ok(DocWriteResponse { kind: ResponseKind::Update { get: None }, seq_no: 4, .. })));
        // the upsert: the update's own upsert request, a create
        let mut upsert = WriteItem::new("zz-rc".to_string());
        upsert.id = Some("7".to_string());
        upsert.create = true;
        upsert.source = br#"{"n":0}"#.to_vec();
        let created = WriteResult { result: DocResult::Created, ..written.clone() };
        let r = replica_item("zz-rc", 0, &item, Some(&upsert), -1, &Ok((created, None)));
        let DocWriteRequest::Index(request) = &r.request else { panic!("an index request") };
        assert_eq!((request.op_type, request.version, request.pipeline.as_deref(), request.is_pipeline_resolved), (OP_CREATE, MATCH_ANY, Some("_none"), true));
        // a noop keeps its update request, which the replicas skip
        let noop = WriteResult { result: DocResult::Noop, ..written };
        let r = replica_item("zz-rc", 0, &item, None, -1, &Ok((noop, None)));
        assert!(matches!(r.request, DocWriteRequest::Update(_)));
        assert_eq!(r.primary_response.unwrap().op_type, OP_UPDATE);
    }

    #[test]
    fn a_failed_copy_renders_in_the_shard_info() {
        let mut info = ShardsInfo::primary_only(2);
        assert_eq!(info.json(), r#"{"total":2,"successful":1,"failed":0}"#);
        info.failures.push(CopyFailure {
            index: "i".to_string(),
            index_uuid: "u".to_string(),
            shard: 0,
            node_id: "n".to_string(),
            cause: EsException::new("node_disconnected_exception", "gone", 500),
        });
        assert_eq!(
            info.json(),
            r#"{"total":2,"successful":1,"failed":1,"failures":[{"_index":"i","_shard":0,"_node":"n","reason":{"type":"node_disconnected_exception","reason":"gone"},"status":"INTERNAL_SERVER_ERROR","primary":false}]}"#
        );
        let wire = info.wire();
        assert_eq!((wire.total, wire.successful, wire.failures.len()), (2, 1, 1));
        assert_eq!(wire.failures[0].status, "INTERNAL_SERVER_ERROR");
        assert!(shard_not_available(&EsException::new("index_shard_closed_exception", "closed", 403)));
        assert!(!shard_not_available(&EsException::new("node_disconnected_exception", "gone", 500)));
    }
}
