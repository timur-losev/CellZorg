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
//
// What the replication actions' requests start with, the shard info
// their responses carry, and the shard refresh request.

use es_codec::stream::{StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::get::ShardId;
use crate::search::{read_parent_task, write_parent_task, ParentTask, WireError};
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
        let input = &mut input;
        let header = ReplicationHeader::read(input, version)?;
        let split_shard_count_summary = read_split_summary(input, version)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the replication request has {} bytes left after its end", input.remaining())).into());
        }
        Ok(BasicReplicationRequest { header, split_shard_count_summary })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        write_split_summary(self.split_shard_count_summary, out, version);
    }
}

/// ReplicationResponse.ShardInfo without failures: the shard copies the
/// operation was meant for and those it succeeded on
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardInfo {
    pub total: i32,
    pub successful: i32,
}

impl ShardInfo {
    pub fn read(input: &mut StreamIn<'_>) -> Result<ShardInfo> {
        let total = input.read_vint()?;
        let successful = input.read_vint()?;
        if input.read_vint()? != 0 {
            return Err(WireError::NotSupported("the shard copy failures of a replication response".to_string()));
        }
        Ok(ShardInfo { total, successful })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.total);
        out.write_vint(self.successful);
        out.write_vint(0);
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
        ShardInfo { total: 2, successful: 1 }.write(&mut out);
        let bytes = out.into_bytes();
        assert_eq!(bytes, [2, 1, 0]);
        assert_eq!(ShardInfo::read(&mut StreamIn::new(&bytes)).unwrap(), ShardInfo { total: 2, successful: 1 });
    }
}
