// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestSnapshotsStatusAction.java
//   action/admin/cluster/snapshots/status/TransportSnapshotsStatusAction.java
//     (masterOperation, buildResponse, loadRepositoryData, snapshotShards,
//     findShardFailure)
//   action/admin/cluster/snapshots/status/SnapshotsStatusResponse.java
//   action/admin/cluster/snapshots/status/SnapshotStatus.java
//   action/admin/cluster/snapshots/status/SnapshotIndexStatus.java
//   action/admin/cluster/snapshots/status/SnapshotIndexShardStatus.java
//   action/admin/cluster/snapshots/status/SnapshotIndexShardStage.java
//   action/admin/cluster/snapshots/status/SnapshotShardsStats.java
//   action/admin/cluster/snapshots/status/SnapshotStats.java
//   index/snapshots/IndexShardSnapshotStatus.java (newDone, newFailed)
//   repositories/blobstore/BlobStoreRepository.java (getShardSnapshotStatus,
//     loadShardSnapshot)
//   snapshots/SnapshotsServiceUtils.java (currentSnapshots)
//
// The snapshot status API: per snapshot, per index and per shard, the
// stage and the file statistics of its shard snapshots, read back from
// the repository. Snapshots on this node finish before their create
// request answers, so no snapshot is ever in progress: the in-progress
// part of the response (shard statuses from the data nodes) is always
// empty, and a request without snapshot names answers an empty list.

use std::fs;

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code, JavaHashSet};
use es_index::blob_store_format::{deserialize, SNAPSHOT_CODEC};
use es_index::errors::EsException;
use es_index::repository_data::{RepositoryData, SnapshotId};
use es_index::shard_snapshot::ShardSnapshot;
use es_index::snapshot_info::{SnapshotInfo, SnapshotState};
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::recovery::timestamp_fields;
use crate::repositories::{create_repository, get_repository_data, io_cause, registered, FsRepository};
use crate::rest::RestRequest;
use crate::snapshot_restore::snapshot_index_metadata;

/// SnapshotIndexShardStage
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShardStage {
    Init,
    Started,
    Finalize,
    Done,
    Failure,
}

impl ShardStage {
    fn name(self) -> &'static str {
        match self {
            ShardStage::Init => "INIT",
            ShardStage::Started => "STARTED",
            ShardStage::Finalize => "FINALIZE",
            ShardStage::Done => "DONE",
            ShardStage::Failure => "FAILURE",
        }
    }
}

/// SnapshotStats
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stats {
    start_time: i64,
    time: i64,
    incremental_file_count: i32,
    total_file_count: i32,
    processed_file_count: i32,
    incremental_size: i64,
    total_size: i64,
    processed_size: i64,
}

impl Stats {
    /// SnapshotStats.isMissingStats
    fn is_missing(&self) -> bool {
        self.incremental_file_count == -1
    }

    /// SnapshotStats.add
    fn add(&mut self, stats: &Stats, update_timestamps: bool) {
        if stats.is_missing() {
            return;
        }
        self.incremental_file_count += stats.incremental_file_count;
        self.total_file_count += stats.total_file_count;
        self.processed_file_count += stats.processed_file_count;
        self.incremental_size += stats.incremental_size;
        self.total_size += stats.total_size;
        self.processed_size += stats.processed_size;
        if self.start_time == 0 {
            self.start_time = stats.start_time;
            self.time = stats.time;
        } else if update_timestamps {
            let end_time = (self.start_time + self.time).max(stats.start_time + stats.time);
            self.start_time = self.start_time.min(stats.start_time);
            self.time = end_time - self.start_time;
        }
    }

    /// SnapshotStats.toXContent
    fn render(&self, b: &mut XContentBuilder) {
        b.start_object(Some("stats"));
        b.start_object(Some("incremental"));
        b.field_i64("file_count", self.incremental_file_count as i64);
        b.human_readable_bytes("size_in_bytes", "size", self.incremental_size);
        b.end_object();
        if self.processed_file_count != self.incremental_file_count {
            b.start_object(Some("processed"));
            b.field_i64("file_count", self.processed_file_count as i64);
            b.human_readable_bytes("size_in_bytes", "size", self.processed_size);
            b.end_object();
        }
        b.start_object(Some("total"));
        b.field_i64("file_count", self.total_file_count as i64);
        b.human_readable_bytes("size_in_bytes", "size", self.total_size);
        b.end_object();
        timestamp_fields(b, "start_time_in_millis", "start_time", self.start_time);
        b.human_readable_time_millis("time_in_millis", "time", self.time);
        b.end_object();
    }
}

/// SnapshotIndexShardStatus, built from an IndexShardSnapshotStatus copy
#[derive(Debug, Clone)]
struct ShardStatus {
    index: String,
    shard: i32,
    stage: ShardStage,
    stats: Stats,
    failure: Option<String>,
}

impl ShardStatus {
    /// IndexShardSnapshotStatus.newFailed
    fn failed(index: &str, shard: i32, failure: Option<&str>) -> Result<ShardStatus, EsException> {
        let failure = failure.ok_or_else(|| {
            EsException::illegal_argument("A failure description is required for a failed IndexShardSnapshotStatus")
        })?;
        Ok(ShardStatus { index: index.to_string(), shard, stage: ShardStage::Failure, stats: Stats::default(), failure: Some(failure.to_string()) })
    }

    /// IndexShardSnapshotStatus.newDone, from the shard's snapshot blob:
    /// the snapshot is done, so its processed files are its incremental ones
    fn done(index: &str, shard: i32, s: &ShardSnapshot) -> ShardStatus {
        let stats = Stats {
            start_time: s.start_time,
            time: s.time,
            incremental_file_count: s.incremental_file_count,
            total_file_count: s.files.len() as i32,
            processed_file_count: s.incremental_file_count,
            incremental_size: s.incremental_size,
            total_size: s.total_size(),
            processed_size: s.incremental_size,
        };
        ShardStatus { index: index.to_string(), shard, stage: ShardStage::Done, stats, failure: None }
    }

    /// SnapshotIndexShardStatus.toXContent (no node and no description for
    /// shard statuses read from the repository)
    fn render(&self, b: &mut XContentBuilder) {
        b.start_object(Some(&self.shard.to_string()));
        b.field_str("stage", self.stage.name());
        self.stats.render(b);
        if let Some(failure) = &self.failure {
            b.field_str("reason", failure);
        }
        b.end_object();
    }
}

/// SnapshotShardsStats
fn render_shards_stats(b: &mut XContentBuilder, shards: &[&ShardStatus]) {
    let count = |stage: ShardStage| shards.iter().filter(|s| s.stage == stage).count() as i64;
    b.start_object(Some("shards_stats"));
    b.field_i64("initializing", count(ShardStage::Init));
    b.field_i64("started", count(ShardStage::Started));
    b.field_i64("finalizing", count(ShardStage::Finalize));
    b.field_i64("done", count(ShardStage::Done));
    b.field_i64("failed", count(ShardStage::Failure));
    b.field_i64("total", shards.len() as i64);
    b.end_object();
}

/// SnapshotStatus
struct SnapshotStatus {
    repository: String,
    id: SnapshotId,
    /// a SnapshotsInProgress.State name
    state: &'static str,
    include_global_state: Option<bool>,
    /// in the order of the HashMap<ShardId, ...> they came from
    shards: Vec<ShardStatus>,
    stats: Stats,
}

impl SnapshotStatus {
    /// SnapshotStatus(snapshot, state, shards, includeGlobalState,
    /// startTime, time), with updateShardStats
    fn new(repository: &str, id: &SnapshotId, state: &'static str, include_global_state: Option<bool>, shards: Vec<ShardStatus>, start_time: i64, time: i64) -> SnapshotStatus {
        let mut stats = Stats { start_time, time, ..Stats::default() };
        for shard in &shards {
            stats.add(&shard.stats, start_time == 0);
        }
        SnapshotStatus { repository: repository.to_string(), id: id.clone(), state, include_global_state, shards, stats }
    }

    /// SnapshotStatus.toXContentChunked: the indices in the order of
    /// getIndices(), a map sized for them (Maps.newMapWithExpectedSize)
    /// filled from a HashMap the shards were grouped into
    fn render(&self, b: &mut XContentBuilder) {
        b.start_object(None);
        b.field_str("snapshot", &self.id.name);
        b.field_str("repository", &self.repository);
        b.field_str("uuid", &self.id.uuid);
        b.field_str("state", self.state);
        if let Some(include) = self.include_global_state {
            b.field_bool("include_global_state", include);
        }
        let all: Vec<&ShardStatus> = self.shards.iter().collect();
        render_shards_stats(b, &all);
        self.stats.render(b);
        let mut grouped = JavaHashSet::new();
        for shard in &self.shards {
            grouped.compute_if_absent(&shard.index);
        }
        let mut indices = JavaHashSet::with_capacity(expected_size_capacity(grouped.len()));
        for index in grouped.iter() {
            indices.insert(index);
        }
        b.start_object(Some("indices"));
        for index in indices.iter() {
            // SnapshotIndexStatus: its shards in a HashMap<Integer, ...>,
            // whose small non-negative keys iterate in ascending order
            let mut shards: Vec<&ShardStatus> = self.shards.iter().filter(|s| s.index == index).collect();
            shards.sort_by_key(|s| s.shard);
            let mut stats = Stats::default();
            for shard in &shards {
                stats.add(&shard.stats, true);
            }
            b.start_object(Some(index));
            render_shards_stats(b, &shards);
            stats.render(b);
            b.start_object(Some("shards"));
            for shard in &shards {
                shard.render(b);
            }
            b.end_object();
            b.end_object();
        }
        b.end_object();
        b.end_object();
    }
}

/// Maps.capacity: the initial capacity Maps.newMapWithExpectedSize asks for
fn expected_size_capacity(expected_size: usize) -> usize {
    if expected_size < 2 {
        expected_size + 1
    } else {
        (expected_size as f64 / 0.75 + 1.0) as usize
    }
}

/// BlobStoreRepository.loadShardSnapshot
fn load_shard_snapshot(repo: &FsRepository, index_id: &str, shard: i32, id: &SnapshotId) -> Result<ShardSnapshot, EsException> {
    let container = repo.root.join("indices").join(index_id).join(shard.to_string());
    let path = container.join(format!("snap-{}.dat", id.uuid));
    let failed = |cause: EsException| {
        EsException::new(
            "snapshot_exception",
            format!("[{}:{}/{}] failed to read shard snapshot file for [[indices][{index_id}][{shard}]]", repo.name, id.name, id.uuid),
            500,
        )
        .with_cause(cause)
    };
    let blob = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let cause = EsException::java("no_such_file_exception", path.display().to_string());
            return Err(EsException::new("snapshot_missing_exception", format!("[{}:{}/{}] is missing", repo.name, id.name, id.uuid), 404)
                .with_cause(cause));
        }
        Err(e) => return Err(failed(io_cause(e))),
    };
    let body = deserialize(SNAPSHOT_CODEC, &blob).map_err(|e| failed(EsException::java("corrupt_state_exception", format!("{e:?}"))))?;
    ShardSnapshot::from_xcontent(&body).map_err(failed)
}

/// TransportSnapshotsStatusAction.snapshotShards: the shard statuses in
/// the order a HashMap<ShardId, ...> filled index by index iterates
fn snapshot_shards(repo: &FsRepository, data: &RepositoryData, info: &SnapshotInfo, id: &SnapshotId) -> Result<Vec<ShardStatus>, EsException> {
    let mut shards: Vec<ShardStatus> = Vec::new();
    let mut hashes: Vec<i32> = Vec::new();
    for index in &info.indices {
        // RepositoryData.resolveIndexId
        let index_id = data.indices.iter().find(|i| i.name == *index).map(|i| i.id.clone()).ok_or_else(|| {
            EsException::java("null_pointer_exception", format!("Tried to resolve unknown index [{index}]"))
        })?;
        let meta = snapshot_index_metadata(repo, data, id, &index_id)?;
        // ShardId.hashCode over Index.hashCode
        let index_hash = string_hash_code(&meta.name).wrapping_mul(31).wrapping_add(string_hash_code(meta.uuid()));
        for shard in 0..meta.number_of_shards() as i32 {
            // findShardFailure: by index name and shard id
            let failure = info.shard_failures.iter().find(|f| f.index == meta.name && f.shard_id == shard);
            let status = if let Some(f) = failure {
                ShardStatus::failed(&meta.name, shard, f.reason.as_deref())?
            } else if info.state == SnapshotState::Failed {
                ShardStatus::failed(&meta.name, shard, Some("skipped"))?
            } else {
                ShardStatus::done(&meta.name, shard, &load_shard_snapshot(repo, &index_id, shard, id)?)
            };
            // a shard listed twice keeps its first place, with the last value
            let hash = index_hash.wrapping_mul(31).wrapping_add(shard);
            if let Some(i) = shards.iter().position(|s| s.index == status.index && s.shard == shard) {
                shards[i] = status;
            } else {
                shards.push(status);
                hashes.push(hash);
            }
        }
    }
    let order = hash_code_order(&hashes);
    let mut slots: Vec<Option<ShardStatus>> = shards.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

/// TransportSnapshotsStatusAction.loadRepositoryData: the statuses of the
/// requested snapshots, read from the repository (a missing one fails
/// the request unless unavailable snapshots are ignored). Elasticsearch
/// loads the snapshots concurrently, so their order in its response is
/// not fixed; here they follow the request.
fn load_repository_data(node: &Node, repository: &str, snapshots: &[String], ignore_unavailable: bool) -> Result<Vec<SnapshotStatus>, EsException> {
    let meta = registered(node, repository)?;
    let repo = create_repository(node, &meta)?;
    let data = get_repository_data(node, &meta, &repo)?;
    let mut to_load: Vec<SnapshotId> = Vec::new();
    for name in snapshots {
        match data.snapshots.iter().find(|s| s.name == *name) {
            Some(id) => to_load.push(id.clone()),
            None if ignore_unavailable => {}
            None => return Err(EsException::new("snapshot_missing_exception", format!("[{repository}:{name}] is missing"), 404)),
        }
    }
    let mut statuses = Vec::with_capacity(to_load.len());
    for id in &to_load {
        let info = repo.snapshot_info(id)?;
        let shards = snapshot_shards(&repo, &data, &info, id)?;
        let state = match info.state {
            SnapshotState::Failed => "FAILED",
            SnapshotState::Success | SnapshotState::Partial => "SUCCESS",
            other => return Err(EsException::illegal_argument(format!("Unexpected snapshot state {}", other.name()))),
        };
        let end_time = if info.end_time == 0 { now_millis() } else { info.end_time };
        statuses.push(SnapshotStatus::new(repository, id, state, info.include_global_state, shards, info.start_time, end_time - info.start_time));
    }
    Ok(statuses)
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// RestSnapshotsStatusAction: GET /_snapshot/_status,
/// /_snapshot/{repository}/_status, /_snapshot/{repository}/{snapshot}/_status
pub fn snapshots_status_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut snapshots = split_string_by_comma(&req.param("snapshot").unwrap_or_default());
    if snapshots.len() == 1 && snapshots[0].eq_ignore_ascii_case("_all") {
        snapshots.clear();
    }
    let _master_timeout = req.param_as_time("master_timeout")?;
    let repository = req.param("repository").unwrap_or_else(|| "_all".to_string());
    let ignore_unavailable = req.param_as_bool("ignore_unavailable", false)?;
    req.finish_prepare()?;
    // buildResponse: no snapshot is in progress here (currentSnapshots is
    // empty), so only named snapshots are read from the repository
    let statuses = if !repository.trim().is_empty() && !snapshots.is_empty() {
        load_repository_data(node, &repository, &snapshots, ignore_unavailable)?
    } else {
        Vec::new()
    };
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.start_array("snapshots");
    for s in &statuses {
        s.render(&mut b);
    }
    b.end_array();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_add_widens_the_time_window_when_asked() {
        let a = Stats { start_time: 100, time: 10, incremental_file_count: 2, total_file_count: 3, processed_file_count: 2, incremental_size: 20, total_size: 30, processed_size: 20 };
        let b = Stats { start_time: 90, time: 5, incremental_file_count: 1, total_file_count: 1, processed_file_count: 1, incremental_size: 5, total_size: 5, processed_size: 5 };
        let mut index = Stats::default();
        index.add(&a, true);
        index.add(&b, true);
        assert_eq!((index.start_time, index.time), (90, 20));
        assert_eq!((index.incremental_file_count, index.total_file_count, index.total_size), (3, 4, 35));
        let mut snapshot = Stats { start_time: 50, time: 7, ..Stats::default() };
        snapshot.add(&a, false);
        assert_eq!((snapshot.start_time, snapshot.time), (50, 7));
        let missing = Stats { incremental_file_count: -1, ..Stats::default() };
        snapshot.add(&missing, false);
        assert_eq!(snapshot.incremental_file_count, 2);
    }

    #[test]
    fn expected_size_capacity_follows_maps() {
        assert_eq!(expected_size_capacity(0), 1);
        assert_eq!(expected_size_capacity(1), 2);
        assert_eq!(expected_size_capacity(3), 5);
        assert_eq!(expected_size_capacity(12), 17);
    }
}
