// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/replication/ReplicationRequest.java (StreamInput
//     constructors, the thin read of a shard request's item, writeTo,
//     writeThin, the reshard split summaries)
//   action/support/replication/ReplicatedWriteRequest.java (the refresh
//     policy)
//   action/support/replication/BasicReplicationRequest.java
//   action/support/replication/ReplicationResponse.java (ShardInfo)
//   action/support/WriteRequest.java (RefreshPolicy ordinals)
//   action/support/ActiveShardCount.java (an int)
//   action/admin/indices/refresh/TransportShardRefreshAction.java (NAME)
//   action/support/replication/TransportReplicationAction.java
//     (ConcreteShardRequest, ConcreteReplicaRequest, ReplicaResponse)
//   action/bulk/TransportShardBulkAction.java (the replica action's name)
//   index/seqno/GlobalCheckpointSyncAction.java (ACTION_NAME)
//   index/seqno/RetentionLeaseBackgroundSyncAction.java (ACTION_NAME, Request)
//   index/seqno/RetentionLeases.java, RetentionLease.java (writeTo)
//   action/admin/indices/flush/TransportShardFlushAction.java (NAME)
//   action/admin/indices/flush/ShardFlushRequest.java
//   action/admin/indices/flush/FlushRequest.java
//   action/support/broadcast/BroadcastRequest.java (StreamInput constructor,
//     writeTo)
//   action/admin/indices/close/TransportVerifyShardBeforeCloseAction.java
//     (NAME, ShardRequest)
//
// What the replication actions' requests start with, the shard info
// their responses carry, and the shard refresh request.

use es_codec::stream::{StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::exception::WireException;
use crate::get::ShardId;
use crate::search::{read_parent_task, write_parent_task, IndicesOptions, ParentTask, WireError};
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// TransportShardRefreshAction.NAME: RefreshAction.NAME with [s]
pub const REFRESH_SHARD_ACTION_NAME: &str = "indices:admin/refresh[s]";

/// The transport version since which a replication request no longer
/// carries the legacy split shard count summary (its subclass writes it)
fn reshard_removed() -> TransportVersion {
    TransportVersion::from_name("index_reshard_shardcount_removed")
}

fn reshard_small() -> TransportVersion {
    TransportVersion::from_name("index_reshard_shardcount_small")
}

fn reshard_summary() -> TransportVersion {
    TransportVersion::from_name("index_reshard_shardcount_summary")
}

/// A ReplicationRequest's fields: the parent task, the shard (absent from
/// a shard request's items, which take their request's), the active shard
/// count to wait for (-2 the index default, -1 all), the timeout, the
/// index and the cluster state version the sender routed by.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicationHeader {
    pub parent_task: ParentTask,
    pub shard_id: Option<ShardId>,
    pub wait_for_active_shards: i32,
    pub timeout: TimeValue,
    pub index: String,
    pub routed_based_on_cluster_version: i64,
}

impl ReplicationHeader {
    /// ReplicationRequest(null, in): the full read, with the legacy split
    /// summary an older sender writes (read and dropped: no index of this
    /// node is resharded in place)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ReplicationHeader> {
        let parent_task = read_parent_task(input)?;
        let shard_id = if input.read_bool()? { Some(ShardId::read(input)?) } else { None };
        let wait_for_active_shards = input.read_int()?;
        let timeout = read_time_value(input)?;
        let index = input.read_string()?;
        let routed_based_on_cluster_version = input.read_vlong()?;
        if version.supports(reshard_removed()) {
        } else if version.supports(reshard_small()) {
            input.read_vint()?;
        } else if version.supports(reshard_summary()) {
            input.read_int()?;
        }
        Ok(ReplicationHeader { parent_task, shard_id, wait_for_active_shards, timeout, index, routed_based_on_cluster_version })
    }

    /// ReplicationRequest(shardId, in): the thin read of an item of a
    /// shard request, whose index defaults to the shard's
    pub fn read_thin(input: &mut StreamIn<'_>, shard: &ShardId) -> Result<ReplicationHeader> {
        let parent_task = read_parent_task(input)?;
        let wait_for_active_shards = input.read_int()?;
        let timeout = read_time_value(input)?;
        let index = if input.read_bool()? { input.read_string()? } else { shard.index.clone() };
        let routed_based_on_cluster_version = input.read_vlong()?;
        Ok(ReplicationHeader {
            parent_task,
            shard_id: Some(shard.clone()),
            wait_for_active_shards,
            timeout,
            index,
            routed_based_on_cluster_version,
        })
    }

    /// ReplicationRequest.writeTo (the legacy summary UNSET for an older
    /// peer)
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_parent_task(&self.parent_task, out);
        match &self.shard_id {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_int(self.wait_for_active_shards);
        write_time_value(&self.timeout, out);
        out.write_string(&self.index);
        out.write_vlong(self.routed_based_on_cluster_version);
        if version.supports(reshard_removed()) {
        } else if version.supports(reshard_small()) {
            out.write_vint(0);
        } else if version.supports(reshard_summary()) {
            out.write_int(0);
        }
    }

    /// ReplicationRequest.writeThin: the index only when it is not the
    /// shard's
    pub fn write_thin(&self, out: &mut StreamOut) {
        write_parent_task(&self.parent_task, out);
        out.write_int(self.wait_for_active_shards);
        write_time_value(&self.timeout, out);
        match &self.shard_id {
            Some(s) if s.index == self.index => out.write_bool(false),
            _ => {
                out.write_bool(true);
                out.write_string(&self.index);
            }
        }
        out.write_vlong(self.routed_based_on_cluster_version);
    }
}

/// WriteRequest.RefreshPolicy by its ordinal
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireRefreshPolicy {
    None,
    Immediate,
    WaitUntil,
}

impl WireRefreshPolicy {
    pub fn read(input: &mut StreamIn<'_>) -> Result<WireRefreshPolicy> {
        match input.read_byte()? {
            0 => Ok(WireRefreshPolicy::None),
            1 => Ok(WireRefreshPolicy::Immediate),
            2 => Ok(WireRefreshPolicy::WaitUntil),
            b => Err(StreamError(format!("Index {b} out of bounds for length 3")).into()),
        }
    }

    pub fn write(self, out: &mut StreamOut) {
        out.write_byte(match self {
            WireRefreshPolicy::None => 0,
            WireRefreshPolicy::Immediate => 1,
            WireRefreshPolicy::WaitUntil => 2,
        });
    }
}

/// The split shard count summary a request aware of in-place resharding
/// writes after its fields (readReshardSplitAwareSummary)
pub(crate) fn read_split_summary(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<i32>> {
    Ok(match version.supports(reshard_removed()) {
        true => Some(input.read_vint()?),
        false => None,
    })
}

pub(crate) fn write_split_summary(summary: Option<i32>, out: &mut StreamOut, version: TransportVersion) {
    if version.supports(reshard_removed()) {
        out.write_vint(summary.unwrap_or(0));
    }
}

/// BasicReplicationRequest (the shard refresh's)
#[derive(Debug, Clone, PartialEq)]
pub struct BasicReplicationRequest {
    pub header: ReplicationHeader,
    pub split_shard_count_summary: Option<i32>,
}

impl BasicReplicationRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<BasicReplicationRequest> {
        let mut input = StreamIn::new(body);
        let request = Self::read_from(&mut input, version)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the replication request has {} bytes left after its end", input.remaining())).into());
        }
        Ok(request)
    }

    /// The request, from a stream it may not end
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<BasicReplicationRequest> {
        let header = ReplicationHeader::read(input, version)?;
        let split_shard_count_summary = read_split_summary(input, version)?;
        Ok(BasicReplicationRequest { header, split_shard_count_summary })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        write_split_summary(self.split_shard_count_summary, out, version);
    }
}

/// TransportShardFlushAction.NAME: FlushAction.NAME with [s]
pub const FLUSH_SHARD_ACTION_NAME: &str = "indices:admin/flush[s]";

/// FlushRequest, a BroadcastRequest: the parent task, the indices as
/// requested (written nullable, read as an array: none reads as empty),
/// the indices options, the timeout, then force and wait_if_ongoing
#[derive(Debug, Clone, PartialEq)]
pub struct FlushRequest {
    pub parent_task: ParentTask,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    pub timeout: Option<TimeValue>,
    pub force: bool,
    pub wait_if_ongoing: bool,
}

impl FlushRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<FlushRequest> {
        let parent_task = read_parent_task(input)?;
        let count = input.read_vint()?;
        let mut indices = Vec::with_capacity(count.clamp(0, 1024) as usize);
        for _ in 0..count {
            indices.push(input.read_string()?);
        }
        let indices_options = IndicesOptions::read(input, version)?;
        let timeout = if input.read_bool()? { Some(read_time_value(input)?) } else { None };
        let force = input.read_bool()?;
        let wait_if_ongoing = input.read_bool()?;
        Ok(FlushRequest { parent_task, indices, indices_options, timeout, force, wait_if_ongoing })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_parent_task(&self.parent_task, out);
        out.write_vint(self.indices.len() as i32);
        for index in &self.indices {
            out.write_string(index);
        }
        self.indices_options.write(out, version);
        match &self.timeout {
            Some(t) => {
                out.write_bool(true);
                write_time_value(t, out);
            }
            None => out.write_bool(false),
        }
        out.write_bool(self.force);
        out.write_bool(self.wait_if_ongoing);
    }
}

/// ShardFlushRequest: the replication request of one shard, the flush
/// request it came of, and the split shard count summary (the replica
/// request is the same request)
#[derive(Debug, Clone, PartialEq)]
pub struct ShardFlushRequest {
    pub header: ReplicationHeader,
    pub request: FlushRequest,
    pub split_shard_count_summary: Option<i32>,
}

impl ShardFlushRequest {
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardFlushRequest> {
        let header = ReplicationHeader::read(input, version)?;
        let request = FlushRequest::read(input, version)?;
        let split_shard_count_summary = read_split_summary(input, version)?;
        Ok(ShardFlushRequest { header, request, split_shard_count_summary })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        self.request.write(out, version);
        write_split_summary(self.split_shard_count_summary, out, version);
    }
}

/// GlobalCheckpointSyncAction.ACTION_NAME: the primary's global checkpoint
/// sent to its copies (a ReplicationRequest without a split summary: its
/// header alone)
pub const GLOBAL_CHECKPOINT_SYNC_ACTION_NAME: &str = "indices:admin/seq_no/global_checkpoint_sync";
/// RetentionLeaseBackgroundSyncAction.ACTION_NAME: the primary's retention
/// leases sent to its copies
pub const RETENTION_LEASE_BACKGROUND_SYNC_ACTION_NAME: &str = "indices:admin/seq_no/retention_lease_background_sync";

/// TransportReplicationAction.transportReplicaAction: the action name
/// with [r]
pub fn replica_action(action: &str) -> String {
    format!("{action}[r]")
}

/// RetentionLeaseBackgroundSyncAction.Request: the replication request and
/// the retention leases (RetentionLeases.writeTo: the primary term, the
/// version, then each lease's id, retaining sequence number, timestamp
/// and source)
#[derive(Debug, Clone, PartialEq)]
pub struct RetentionLeaseSyncRequest {
    pub header: ReplicationHeader,
    pub leases: es_codec::state_format::RetentionLeases,
}

impl RetentionLeaseSyncRequest {
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<RetentionLeaseSyncRequest> {
        let header = ReplicationHeader::read(input, version)?;
        let primary_term = input.read_vlong()?;
        let lease_version = input.read_vlong()?;
        let n = input.read_vint()?;
        let mut leases = Vec::new();
        for _ in 0..n.max(0) {
            leases.push(es_codec::state_format::RetentionLease {
                id: input.read_string()?,
                retaining_sequence_number: input.read_zlong()?,
                timestamp: input.read_vlong()?,
                source: input.read_string()?,
            });
        }
        let leases = es_codec::state_format::RetentionLeases { primary_term, version: lease_version, leases };
        Ok(RetentionLeaseSyncRequest { header, leases })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        out.write_vlong(self.leases.primary_term);
        out.write_vlong(self.leases.version);
        out.write_vint(self.leases.leases.len() as i32);
        for lease in &self.leases.leases {
            out.write_string(&lease.id);
            out.write_zlong(lease.retaining_sequence_number);
            out.write_vlong(lease.timestamp);
            out.write_string(&lease.source);
        }
    }
}

/// TransportShardBulkAction's replica action: ACTION_NAME with [r]
pub const BULK_REPLICA_ACTION_NAME: &str = "indices:data/write/bulk[s][r]";

/// TransportReplicationAction.ConcreteReplicaRequest: the replica request,
/// for the copy with the target allocation id, in the primary's term,
/// with the primary's global checkpoint and its max sequence number of
/// updates or deletes
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaTarget {
    pub target_allocation_id: String,
    pub primary_term: i64,
    pub global_checkpoint: i64,
    pub max_seq_no_of_updates_or_deletes: i64,
}

impl ReplicaTarget {
    /// writeTo: ConcreteShardRequest's fields, the request, then its own
    pub fn write(&self, out: &mut StreamOut, request: impl FnOnce(&mut StreamOut)) {
        out.write_string(&self.target_allocation_id);
        out.write_vlong(self.primary_term);
        request(out);
        out.write_zlong(self.global_checkpoint);
        out.write_zlong(self.max_seq_no_of_updates_or_deletes);
    }

    /// The StreamInput constructor, the request read by `request`
    pub fn read<R>(body: &[u8], request: impl FnOnce(&mut StreamIn<'_>) -> Result<R>) -> Result<(ReplicaTarget, R)> {
        let mut input = StreamIn::new(body);
        let target_allocation_id = input.read_string()?;
        let primary_term = input.read_vlong()?;
        let r = request(&mut input)?;
        let global_checkpoint = input.read_zlong()?;
        let max_seq_no_of_updates_or_deletes = input.read_zlong()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the replica request has {} bytes left after its end", input.remaining())).into());
        }
        Ok((ReplicaTarget { target_allocation_id, primary_term, global_checkpoint, max_seq_no_of_updates_or_deletes }, r))
    }
}

/// TransportReplicationAction.ReplicaResponse: the replica's local and
/// global checkpoints
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaResponse {
    pub local_checkpoint: i64,
    pub global_checkpoint: i64,
}

impl ReplicaResponse {
    pub fn read(body: &[u8]) -> Result<ReplicaResponse> {
        let mut input = StreamIn::new(body);
        let local_checkpoint = input.read_zlong()?;
        let global_checkpoint = input.read_zlong()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the replica response has {} bytes left after its end", input.remaining())).into());
        }
        Ok(ReplicaResponse { local_checkpoint, global_checkpoint })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_zlong(self.local_checkpoint);
        out.write_zlong(self.global_checkpoint);
    }
}

/// ReplicationResponse.ShardInfo: the shard copies the operation was
/// meant for, those it succeeded on, and the failures of the others (read
/// without failures only: this node reads a replication response only
/// from a shard request it forwarded, which no replica failed)
#[derive(Debug, Clone, PartialEq)]
pub struct ShardInfo {
    pub total: i32,
    pub successful: i32,
    pub failures: Vec<ShardInfoFailure>,
}

/// ReplicationResponse.ShardInfo.Failure
#[derive(Debug, Clone, PartialEq)]
pub struct ShardInfoFailure {
    pub shard_id: ShardId,
    pub node_id: Option<String>,
    pub cause: WireException,
    /// the RestStatus constant's name
    pub status: String,
    pub primary: bool,
}

impl ShardInfo {
    /// No copy failed
    pub fn new(total: i32, successful: i32) -> ShardInfo {
        ShardInfo { total, successful, failures: Vec::new() }
    }

    pub fn read(input: &mut StreamIn<'_>) -> Result<ShardInfo> {
        let total = input.read_vint()?;
        let successful = input.read_vint()?;
        if input.read_vint()? != 0 {
            return Err(WireError::NotSupported("the shard copy failures of a replication response".to_string()));
        }
        Ok(ShardInfo::new(total, successful))
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.total);
        out.write_vint(self.successful);
        out.write_vint(self.failures.len() as i32);
        for f in &self.failures {
            f.shard_id.write(out);
            out.write_optional_string(f.node_id.as_deref());
            f.cause.write(out);
            out.write_string(&f.status);
            out.write_bool(f.primary);
        }
    }
}

/// TransportVerifyShardBeforeCloseAction.NAME
pub const VERIFY_SHARD_BEFORE_CLOSE_ACTION_NAME: &str = "indices:admin/close[s]";

/// TransportVerifyShardBeforeCloseAction.ShardRequest: the replication
/// request, the index's closing block, and whether phase 1 (the translog
/// synced) or phase 2 (verified and flushed)
#[derive(Debug, Clone, PartialEq)]
pub struct VerifyShardBeforeCloseRequest {
    pub header: ReplicationHeader,
    pub block: crate::blocks::WireBlock,
    pub phase1: bool,
}

impl VerifyShardBeforeCloseRequest {
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<VerifyShardBeforeCloseRequest> {
        let header = ReplicationHeader::read(input, version)?;
        let block = crate::blocks::WireBlock::read(input)?;
        let phase1 = input.read_bool()?;
        Ok(VerifyShardBeforeCloseRequest { header, block, phase1 })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        self.block.write(out);
        out.write_bool(self.phase1);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn shard() -> ShardId {
        ShardId { index: "i".to_string(), index_uuid: "u".to_string(), shard: 1 }
    }

    #[test]
    fn a_verify_before_close_request_reads_back() {
        let v = TransportVersion::current();
        let r = VerifyShardBeforeCloseRequest {
            header: ReplicationHeader {
                parent_task: Some(("n".to_string(), 4)),
                shard_id: Some(shard()),
                wait_for_active_shards: -2,
                timeout: TimeValue::parse("30s", "timeout").unwrap(),
                index: "i".to_string(),
                routed_based_on_cluster_version: 0,
            },
            block: crate::blocks::WireBlock {
                uuid: Some("b".to_string()),
                ..crate::blocks::WireBlock::of_index_block(&es_index::blocks::INDEX_CLOSING_BLOCK)
            },
            phase1: true,
        };
        let mut out = StreamOut::new();
        r.write(&mut out, v);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(VerifyShardBeforeCloseRequest::read_from(&mut input, v).unwrap(), r);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn a_shard_refresh_request_reads_back() {
        let v = TransportVersion::current();
        let r = BasicReplicationRequest {
            header: ReplicationHeader {
                parent_task: Some(("n".to_string(), 3)),
                shard_id: Some(shard()),
                wait_for_active_shards: -2,
                timeout: TimeValue::parse("1m", "timeout").unwrap(),
                index: "i".to_string(),
                routed_based_on_cluster_version: 12,
            },
            split_shard_count_summary: Some(1),
        };
        let mut out = StreamOut::new();
        r.write(&mut out, v);
        assert_eq!(BasicReplicationRequest::read(&out.into_bytes(), v).unwrap(), r);
    }

    #[test]
    fn a_thin_header_names_its_index_only_when_it_is_not_the_shards() {
        let h = ReplicationHeader {
            parent_task: None,
            shard_id: Some(shard()),
            wait_for_active_shards: 1,
            timeout: TimeValue::parse("30s", "timeout").unwrap(),
            index: "i".to_string(),
            routed_based_on_cluster_version: 0,
        };
        for index in ["i", "alias"] {
            let h = ReplicationHeader { index: index.to_string(), ..h.clone() };
            let mut out = StreamOut::new();
            h.write_thin(&mut out);
            let bytes = out.into_bytes();
            assert_eq!(ReplicationHeader::read_thin(&mut StreamIn::new(&bytes), &shard()).unwrap(), h);
        }
    }

    #[test]
    fn shard_info_reads_back() {
        let mut out = StreamOut::new();
        ShardInfo::new(2, 1).write(&mut out);
        let bytes = out.into_bytes();
        assert_eq!(bytes, [2, 1, 0]);
        assert_eq!(ShardInfo::read(&mut StreamIn::new(&bytes)).unwrap(), ShardInfo::new(2, 1));
    }

    // An Elasticsearch 9.6.0 primary syncing its global checkpoint (10) and
    // its retention leases (two peer recovery leases, version 3) to a copy
    // on another node, and the copy's answers.
    #[test]
    fn the_sync_requests_to_a_replica_read_and_write_back() {
        let version = TransportVersion::current();
        let body = include_bytes!("../testdata/global_checkpoint_sync_replica.bin");
        let (target, request) = ReplicaTarget::read(body, |i| ReplicationHeader::read(i, version)).unwrap();
        assert_eq!((target.target_allocation_id.as_str(), target.global_checkpoint), ("ErSJPhbMRradq8GknO8OkQ", 10));
        assert_eq!(request.index, "zz-rc");
        let mut out = StreamOut::new();
        target.write(&mut out, |out| request.write(out, version));
        assert_eq!(out.into_bytes(), body);

        let body = include_bytes!("../testdata/retention_lease_sync_replica.bin");
        let (target, request) = ReplicaTarget::read(body, |i| RetentionLeaseSyncRequest::read_from(i, version)).unwrap();
        assert_eq!((target.global_checkpoint, request.leases.primary_term, request.leases.version), (9, 1, 3));
        let ids: Vec<&str> = request.leases.leases.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["peer_recovery/9te8MqE7Qai1KV47-HnRyA", "peer_recovery/l2nXnyQPSkCyv80Lbj150A"]);
        assert!(request.leases.leases.iter().all(|l| l.retaining_sequence_number == 10 && l.source == "peer recovery"));
        let mut out = StreamOut::new();
        target.write(&mut out, |out| request.write(out, version));
        assert_eq!(out.into_bytes(), body);
        assert_eq!(ReplicaResponse::read(&[0x12, 0x12]).unwrap(), ReplicaResponse { local_checkpoint: 9, global_checkpoint: 9 });
    }

    // An Elasticsearch 9.6.0 primary replicating two flushes to a copy on
    // another node: POST zz-rc/_flush?force=true&ignore_unavailable=true and
    // POST zz-rc,zz-rc*/_flush.
    #[test]
    fn the_flush_requests_to_a_replica_read_and_write_back() {
        let version = TransportVersion::current();
        let body = include_bytes!("../testdata/flush_replica_force.bin");
        let (target, request) = ReplicaTarget::read(body, |i| ShardFlushRequest::read_from(i, version)).unwrap();
        assert_eq!(target.target_allocation_id, "bPhlqeKZT2KQ7cIbPfQ-nQ");
        assert_eq!((request.header.index.as_str(), request.header.wait_for_active_shards), ("zz-rc", 0));
        let flush = &request.request;
        assert_eq!((flush.indices.as_slice(), flush.force, flush.wait_if_ongoing, flush.timeout.is_some()), (&["zz-rc".to_string()][..], true, true, false));
        assert!(flush.indices_options.ignore_unavailable);
        assert_eq!(request.split_shard_count_summary, Some(1));
        let mut out = StreamOut::new();
        target.write(&mut out, |out| request.write(out, version));
        assert_eq!(out.into_bytes(), body);

        let body = include_bytes!("../testdata/flush_replica_plain.bin");
        let (target, request) = ReplicaTarget::read(body, |i| ShardFlushRequest::read_from(i, version)).unwrap();
        let flush = &request.request;
        assert_eq!(flush.indices, ["zz-rc", "zz-rc*"]);
        assert_eq!((flush.force, flush.wait_if_ongoing, flush.indices_options.ignore_unavailable), (false, true, false));
        let mut out = StreamOut::new();
        target.write(&mut out, |out| request.write(out, version));
        assert_eq!(out.into_bytes(), body);
    }
}
