// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestCloneSnapshotAction.java
//   action/admin/cluster/snapshots/clone/CloneSnapshotRequest.java (validate)
//   action/admin/cluster/snapshots/clone/TransportCloneSnapshotAction.java
//   snapshots/SnapshotsService.java (cloneSnapshot, startCloning,
//     runReadyClone, finalizeSnapshotEntry for clones, metadataForSnapshot)
//   snapshots/SnapshotsServiceUtils.java (minCompatibleVersion,
//     buildGenerations, projectForSnapshot)
//   cluster/SnapshotsInProgress.java (startClone, Entry.createClone)
//   snapshots/RestoreService.java (failed)
//   repositories/blobstore/BlobStoreRepository.java (cloneShardSnapshot,
//     getSegmentInfoFileCount)
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshot.java (asClone)
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshots.java (withClone)
//   common/xcontent/support/XContentMapValues.java (nodeStringArrayValue)
//
// Cloning a snapshot within its repository: a new snapshot of some of the
// source snapshot's indices that shares all of its files. Each shard gets
// a new generation listing the clone with the source's files and a shard
// snapshot blob with no incremental files; the clone's index metadata is
// the source's (the same blobs), its global metadata the source's without
// data streams. A clone keeps the global state, carries no feature states
// and empty user metadata, as a clone entry does. The clone runs to
// completion before the answer.

use std::fs;

use es_codec::smile::SmileValue;
use es_index::blob_store_format::{
    deserialize, deserialize_tree, serialize, GLOBAL_METADATA_CODEC, INDEX_SHARD_SNAPSHOTS_CODEC, SNAPSHOT_CODEC,
};
use es_index::errors::{repository, EsException};
use es_index::repository_data::{RepositoryData, RepositoryIndex, SnapshotId};
use es_index::shard_snapshot::{ShardSnapshot, SnapshotFiles};
use es_index::snapshot_info::{IndexSnapshotDetails, SnapshotInfo, SnapshotShardFailure, SnapshotState};
use es_index::snapshot_metadata::{empty_data_streams, DATA_STREAM_CUSTOM};
use es_index::uuids::random_base64_uuid;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::repositories::{create_repository, get_repository_data, registered, FsRepository};
use crate::resolver::resolve_date_math;
use crate::rest::RestRequest;
use crate::snapshot_create::{
    add_snapshot, blob_io, commit_snapshot, indices_options_from_map, now_millis, obsolete_shard_generations, shard_snapshots,
    snapshot_exception, validate_name, write_index_metadata, SNAPSHOT_OPERATIONS,
};
use crate::snapshot_restore::{filter_indices, snapshot_index_metadata};

/// CloneSnapshotRequest
struct CloneSnapshotRequest {
    repository: String,
    source: String,
    target: String,
    /// None for a null entry
    indices: Vec<Option<String>>,
    indices_options: IndicesOptions,
}

impl CloneSnapshotRequest {
    /// CloneSnapshotRequest.validate (the names always come from the path)
    fn validate(&self) -> Result<(), EsException> {
        if self.indices.is_empty() {
            return Err(EsException::validation(&["indices patterns are empty".to_string()]));
        }
        if self.indices.iter().any(Option::is_none) {
            return Err(EsException::validation(&["index is null".to_string()]));
        }
        Ok(())
    }

    fn index_patterns(&self) -> Vec<String> {
        self.indices.iter().flatten().cloned().collect()
    }
}

/// XContentMapValues.nodeStringArrayValue: a list item by its text, a
/// single value split at commas
fn node_string_array_value(node: &Value) -> Result<Vec<Option<String>>, EsException> {
    let text = |v: &Value| -> Result<Option<String>, EsException> {
        match v {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s.clone())),
            Value::Bool(b) => Ok(Some(b.to_string())),
            Value::Number(n) if n.is_i64() || n.is_u64() => Ok(Some(n.to_string())),
            _ => Err(EsException::not_supported("a non-string, non-integer [indices] entry in a clone request is not supported yet")),
        }
    };
    match node {
        Value::Null => Err(EsException::new("parse_exception", "Expected a list of strings but got null", 400)),
        Value::Array(items) => items.iter().map(text).collect(),
        other => Ok(split_string_by_comma(&text(other)?.unwrap_or_default()).into_iter().map(Some).collect()),
    }
}

/// SnapshotsServiceUtils.minCompatibleVersion over the repository's
/// snapshots, from this node's current index version
fn min_compatible_version(data: &RepositoryData) -> Result<i32, EsException> {
    let mut version = es_codec::index_metadata::INDEX_VERSION_CURRENT;
    for id in &data.snapshots {
        match data.details.get(&id.uuid).and_then(|d| d.version) {
            Some(known) => version = version.min(known as i32),
            None => {
                return Err(EsException::not_supported(
                    "cloning in a repository holding snapshots of the old format (without versions) is not supported yet",
                ))
            }
        }
    }
    Ok(version)
}

/// The result of cloning one shard (ShardSnapshotResult), or its failure
enum ShardClone {
    Done { generation: String, size: i64, segment_count: i32 },
    Failed { generation: String },
}

/// BlobStoreRepository.cloneShardSnapshot with a shard generation
fn clone_shard_snapshot(
    repo: &FsRepository,
    source: &SnapshotId,
    target: &SnapshotId,
    index_id: &str,
    shard: u32,
    generation: &str,
) -> Result<(String, i64, i32), EsException> {
    let start_time = now_millis();
    let shard_dir = repo.container(Some(&format!("indices/{index_id}/{shard}"))).map_err(blob_io(repo, "failed to create a shard container"))?;
    let existing = shard_snapshots(repo, &shard_dir, generation)?;
    let source_files = existing.snapshots.iter().find(|s| s.snapshot == source.name);
    let target_files = existing.snapshots.iter().find(|s| s.snapshot == target.name);
    let Some(source_files) = source_files else {
        return Err(repository(
            Some(&repo.name),
            &format!("Can't create clone of [{index_id}][{shard}] for snapshot [{target}]. The source snapshot [{source}] was not found in the shard metadata."),
            None,
        ));
    };
    let segment_count = |names: &[String]| {
        names.iter().filter_map(|n| existing.file(n)).filter(|f| f.physical_name.ends_with(".si")).count() as i32
    };
    let total_size = |names: &[String]| names.iter().filter_map(|n| existing.file(n)).map(|f| f.length).sum::<i64>();
    if let Some(target_files) = target_files {
        // SnapshotFiles.isSame: the same files
        if target_files.files == source_files.files {
            return Ok((generation.to_string(), total_size(&target_files.files), segment_count(&target_files.files)));
        }
        return Err(repository(
            Some(&repo.name),
            &format!("Can't create clone of [{index_id}][{shard}] for snapshot [{target}]. A snapshot by that name already exists for this shard."),
            None,
        ));
    }
    // loadShardSnapshot, then asClone: no incremental files
    let blob = fs::read(shard_dir.join(format!("snap-{}.dat", source.uuid))).map_err(blob_io(repo, "failed to read shard snapshot file"))?;
    let body = deserialize(SNAPSHOT_CODEC, &blob)
        .map_err(|e| repository(Some(&repo.name), &format!("failed to read shard snapshot file: {e:?}"), None))?;
    let source_meta = ShardSnapshot::from_xcontent(&body)?;
    let clone = ShardSnapshot {
        snapshot: target.name.clone(),
        start_time,
        time: now_millis() - start_time,
        incremental_file_count: 0,
        incremental_size: 0,
        files: source_meta.files.clone(),
    };
    let blob = serialize(SNAPSHOT_CODEC, &clone.to_smile(), repo.compress);
    FsRepository::write_blob_atomic_as(&shard_dir, &format!("snap-{}.dat", target.uuid), &blob, false)
        .map_err(blob_io(repo, "failed to write the shard snapshot file"))?;
    // withClone: the source's files under the target's name
    let new_generation = random_base64_uuid();
    let mut updated = existing.clone();
    updated.snapshots.push(SnapshotFiles { snapshot: target.name.clone(), ..source_files.clone() });
    let blob = serialize(INDEX_SHARD_SNAPSHOTS_CODEC, &updated.to_smile(), repo.compress);
    FsRepository::write_blob(&shard_dir, &format!("index-{new_generation}"), &blob).map_err(blob_io(repo, "failed to write the shard generation"))?;
    let segments = source_meta.files.iter().filter(|f| f.physical_name.ends_with(".si")).count() as i32;
    Ok((new_generation, source_meta.total_size(), segments))
}

/// metadataForSnapshot of a clone entry (it includes the global state):
/// the source's global metadata with the clone's data streams, none (a
/// clone entry names no data streams), in place of the source's
fn clone_global_metadata(repo: &FsRepository, source: &SnapshotId) -> Result<Vec<u8>, EsException> {
    let blob = fs::read(repo.root.join(format!("meta-{}.dat", source.uuid))).map_err(blob_io(repo, "failed to read global metadata"))?;
    let mut tree = deserialize_tree(GLOBAL_METADATA_CODEC, &blob)
        .map_err(|e| repository(Some(&repo.name), &format!("failed to read global metadata: {e:?}"), None))?;
    let Some(SmileValue::Object(fields)) = tree.get_mut("meta-data") else {
        return Err(repository(Some(&repo.name), "the global metadata holds no [meta-data]", None));
    };
    match fields.iter_mut().find(|(k, _)| k == DATA_STREAM_CUSTOM) {
        Some((_, v)) => *v = empty_data_streams(),
        None => {
            // ProjectMetadata.Builder.dataStreams always puts the custom
            let at = fields.iter().position(|(k, _)| k == "reserved_state").unwrap_or(fields.len());
            fields.insert(at, (DATA_STREAM_CUSTOM.to_string(), empty_data_streams()));
        }
    }
    let mut g = es_codec::smile_gen::SmileGenerator::new();
    g.tree(&tree);
    Ok(g.finish())
}

/// SnapshotsService.cloneSnapshot through the clone's finalization
fn clone_snapshot(node: &Node, request: &CloneSnapshotRequest) -> Result<(), EsException> {
    let repository_name = request.repository.as_str();
    let meta = registered(node, repository_name)?;
    let repo = create_repository(node, &meta)?;
    if repo.read_only {
        return Err(repository(Some(repository_name), "cannot create snapshot in a readonly repository", None));
    }
    let snapshot_name = resolve_date_math(&request.target)?;
    validate_name(repository_name, &snapshot_name)?;
    let target = SnapshotId { name: snapshot_name.clone(), uuid: random_base64_uuid() };
    let _operations = SNAPSHOT_OPERATIONS.lock().unwrap_or_else(|p| p.into_inner());
    let data = get_repository_data(node, &meta, &repo)?;
    // ensureSnapshotNameAvailableInRepo
    if data.snapshot_named(&snapshot_name).is_some() {
        return Err(snapshot_exception(
            "snapshot_name_already_in_use_exception",
            repository_name,
            &snapshot_name,
            &format!("Invalid snapshot name [{snapshot_name}], snapshot with the same name already exists"),
            400,
        ));
    }
    let source = data.snapshots.iter().find(|s| s.name == request.source).cloned().ok_or_else(|| {
        EsException::new("snapshot_missing_exception", format!("[{repository_name}:{}] is missing", request.source), 404)
    })?;
    let in_source: Vec<String> = data.indices.iter().filter(|i| i.snapshots.contains(&source.uuid)).map(|i| i.name.clone()).collect();
    let patterns = request.index_patterns();
    let matching = filter_indices(&in_source, &patterns, &request.indices_options)?;
    if matching.is_empty() {
        // SnapshotException(Snapshot): the project's id leads
        return Err(EsException::new(
            "snapshot_exception",
            format!(
                "[default:{repository_name}:{source}] No indices in the source snapshot [{source}] matched requested pattern [{}]",
                patterns.join(",")
            ),
            500,
        ));
    }
    let version = min_compatible_version(&data)?;
    let start_time = now_millis();
    let indices: Vec<&RepositoryIndex> =
        matching.iter().map(|n| data.indices.iter().find(|i| i.name == *n).expect("an index of the repository")).collect();

    // startCloning: the source must have every cloned index whole
    let source_info = repo.snapshot_info(&source)?;
    for index in &indices {
        if source_info.shard_failures.iter().any(|f| f.index == index.name) {
            return Err(EsException::new(
                "snapshot_exception",
                format!(
                    "[default:{repository_name}:{target}] Can't clone index [[{}/{}]] because its snapshot was not successful.",
                    index.name, index.id
                ),
                500,
            ));
        }
    }
    let mut counts = Vec::with_capacity(indices.len());
    for index in &indices {
        counts.push(snapshot_index_metadata(&repo, &data, &source, &index.id)?.number_of_shards());
    }

    // runReadyClone for each shard; a failed shard keeps its generation
    let local_node = node.indices_service()?.node_id().to_string();
    let mut updated: Vec<(RepositoryIndex, Vec<String>)> = Vec::new();
    let mut shard_failures: Vec<SnapshotShardFailure> = Vec::new();
    let mut index_details: Vec<(String, IndexSnapshotDetails)> = Vec::new();
    let mut total_shards = 0;
    for (index, count) in indices.iter().zip(&counts) {
        let mut generations = Vec::with_capacity(*count as usize);
        let mut details = Some(IndexSnapshotDetails { shard_count: 0, size_in_bytes: 0, max_segments_per_shard: 0 });
        for shard in 0..*count {
            total_shards += 1;
            let generation = match index.shard_generations.get(shard as usize) {
                Some(Some(g)) => g.clone(),
                _ => {
                    return Err(EsException::not_supported(format!(
                        "[{repository_name}] cloning in a repository without shard generations is not supported yet"
                    )))
                }
            };
            let result = match clone_shard_snapshot(&repo, &source, &target, &index.id, shard, &generation) {
                Ok((generation, size, segment_count)) => ShardClone::Done { generation, size, segment_count },
                Err(_) => ShardClone::Failed { generation },
            };
            match result {
                ShardClone::Done { generation, size, segment_count } => {
                    if let Some(d) = details.as_mut() {
                        d.shard_count += 1;
                        d.size_in_bytes += size;
                        d.max_segments_per_shard = d.max_segments_per_shard.max(segment_count);
                    }
                    generations.push(generation);
                }
                ShardClone::Failed { generation } => {
                    // an index with an unsuccessful shard has no details
                    details = None;
                    shard_failures.push(SnapshotShardFailure {
                        index: index.name.clone(),
                        index_uuid: "_na_".to_string(),
                        shard_id: shard as i32,
                        reason: Some("failed to clone shard snapshot".to_string()),
                        node_id: Some(local_node.clone()),
                        status: "INTERNAL_SERVER_ERROR".to_string(),
                    });
                    generations.push(generation);
                }
            }
        }
        if let Some(d) = details.filter(|d| d.shard_count > 0) {
            index_details.push((index.name.clone(), d));
        }
        updated.push(((*index).clone(), generations));
    }

    // finalizeSnapshotEntry for a clone
    let end_time = now_millis();
    let info = SnapshotInfo {
        name: target.name.clone(),
        uuid: target.uuid.clone(),
        version_id: version,
        indices: matching.clone(),
        data_streams: Vec::new(),
        state: if shard_failures.is_empty() { SnapshotState::Success } else { SnapshotState::Partial },
        reason: None,
        include_global_state: Some(true),
        user_metadata: Some(Map::new()),
        start_time,
        end_time,
        total_shards,
        successful_shards: total_shards - shard_failures.len() as i32,
        shard_failures,
        feature_states: Vec::new(),
        index_details,
    };
    let failed = |e: EsException| {
        snapshot_exception("snapshot_exception", repository_name, &format!("{}/{}", target.name, target.uuid), "failed to update snapshot in repository", 500)
            .with_cause(e)
    };
    finalize_clone(node, &repo, &data, &source, &target, &info, &updated).map_err(failed)
}

/// BlobStoreRepository.finalizeSnapshot of a clone: the global metadata,
/// the index metadata (the source's, so the same blobs), the
/// SnapshotInfo, then the new root blob
fn finalize_clone(
    node: &Node,
    repo: &FsRepository,
    data: &RepositoryData,
    source: &SnapshotId,
    target: &SnapshotId,
    info: &SnapshotInfo,
    updated: &[(RepositoryIndex, Vec<String>)],
) -> Result<(), EsException> {
    let root = repo.container(None).map_err(blob_io(repo, "failed to create the repository root"))?;
    let global = clone_global_metadata(repo, source)?;
    FsRepository::write_blob_atomic_as(&root, &format!("meta-{}.dat", target.uuid), &serialize(GLOBAL_METADATA_CODEC, &global, repo.compress), false)
        .map_err(blob_io(repo, "failed to write the global metadata"))?;
    let mut lookup = Vec::new();
    let mut new_identifiers: Vec<(String, String)> = Vec::new();
    for (index, _) in updated {
        let meta = snapshot_index_metadata(repo, data, source, &index.id)?;
        let identifier = write_index_metadata(repo, data, &index.id, &meta, &mut new_identifiers)?;
        lookup.push((index.id.clone(), identifier));
    }
    FsRepository::write_blob_atomic_as(&root, &format!("snap-{}.dat", target.uuid), &serialize(SNAPSHOT_CODEC, &info.to_smile(), repo.compress), false)
        .map_err(blob_io(repo, "failed to write the snapshot info"))?;
    let mut next = add_snapshot(data, target, info, updated, lookup, new_identifiers);
    let obsolete = obsolete_shard_generations(data, updated);
    commit_snapshot(node, repo, data, &mut next, &obsolete)
}

/// RestCloneSnapshotAction: PUT /_snapshot/{repository}/{snapshot}/_clone/{target_snapshot}
pub fn clone_snapshot_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let repository = req.param("repository").unwrap_or_default();
    let source = req.param("snapshot").unwrap_or_default();
    let target = req.param("target_snapshot").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    // request.contentParser(): the body is required
    let content = req.required_content()?;
    let (root, _) = es_data::json::parse_prefix(content).map_err(body_parse_error)?;
    let Value::Object(body) = to_value(&root) else {
        return Err(EsException::not_supported("a clone request body that is not an object is not supported yet"));
    };
    let indices = match body.get("indices") {
        Some(v) => node_string_array_value(v)?,
        None => Vec::new(),
    };
    let indices_options = indices_options_from_map(&body, IndicesOptions::STRICT_EXPAND_OPEN_CLOSED_HIDDEN)?;
    req.finish_prepare()?;
    let request = CloneSnapshotRequest { repository, source, target, indices, indices_options };
    request.validate()?;
    clone_snapshot(node, &request)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_patterns_follow_node_string_array_value() {
        let v: Value = serde_json::json!("a,b");
        assert_eq!(node_string_array_value(&v).unwrap(), vec![Some("a".to_string()), Some("b".to_string())]);
        let v: Value = serde_json::json!(["x", null, 3]);
        assert_eq!(node_string_array_value(&v).unwrap(), vec![Some("x".to_string()), None, Some("3".to_string())]);
        assert!(node_string_array_value(&Value::Null).is_err());
    }

    #[test]
    fn requests_need_index_patterns() {
        let request = |indices: Vec<Option<String>>| CloneSnapshotRequest {
            repository: "r".into(),
            source: "s".into(),
            target: "t".into(),
            indices,
            indices_options: IndicesOptions::STRICT_EXPAND_OPEN_CLOSED_HIDDEN,
        };
        assert!(request(vec![]).validate().unwrap_err().reason.contains("indices patterns are empty"));
        assert!(request(vec![None]).validate().unwrap_err().reason.contains("index is null"));
        assert!(request(vec![Some("i".into())]).validate().is_ok());
    }
}
