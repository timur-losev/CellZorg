// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestCreateSnapshotAction.java
//   action/admin/cluster/snapshots/create/CreateSnapshotRequest.java
//     (source, validate, metadataSize), TransportCreateSnapshotAction.java,
//     CreateSnapshotResponse.java
//   action/support/IndicesOptions.java (fromMap,
//     STRICT_EXPAND_OPEN_CLOSED_HIDDEN_FAILURE_NO_SELECTORS)
//   snapshots/SnapshotsService.java (createSnapshot, CreateSnapshotTask,
//     the feature states, finalizeSnapshotEntry's SnapshotInfo and index
//     details)
//   snapshots/SnapshotsServiceUtils.java (validate,
//     ensureSnapshotNameAvailableInRepo)
//   snapshots/SnapshotShardsService.java (getShardStateId)
//   snapshots/InvalidSnapshotNameException.java,
//     SnapshotNameAlreadyInUseException.java, SnapshotException.java
//   repositories/blobstore/BlobStoreRepository.java (doSnapshotShard,
//     snapshotFile, buildBlobStoreIndexShardSnapshots, finalizeSnapshot,
//     writeIndexGen, updateRepositoryData, maybeWriteIndexLatest,
//     cleanupOldMetadata, getSegmentInfoFileCount)
//   repositories/RepositoryData.java (addSnapshot, withClusterUuid,
//     resolveNewIndices, SnapshotDetails.fromSnapshotInfo)
//   repositories/IndexMetaDataGenerations.java (buildUniqueIdentifier)
//   repositories/ShardGenerations.java (obsoleteShardGenerations)
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshots.java
//     (findPhysicalIndexFile, withAddedSnapshot)
//
// Creating a snapshot in a shared file system repository. The cluster
// state task, the shard snapshots on the data nodes and the finalization
// run here one after the other while the request waits: each shard is
// flushed and its last commit copied while the shard stays locked, then
// the index and global metadata, the SnapshotInfo and the new repository
// data are written, and the repository's generation moves on. A request
// that does not wait for completion is answered once the snapshot is done.
//
// A data stream the request names is snapshotted with its backing (and
// failure store) indices; the global metadata holds it as the snapshot's
// indices reconcile it (es-index snapshot_metadata).
//
// Not supported yet (explicit errors): indices this node serves read-only
// from an adopted state, indices whose primaries are unassigned, repositories written by versions before shard generations, and
// cluster state customs whose snapshot form is unknown here. A shard that
// fails to snapshot fails the request rather than recording a PARTIAL or
// FAILED snapshot.
//
// JVM artifact: the shard snapshot task runner, the SNAPSHOT thread pool and
// the listener chains only spread blocking work over threads.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use es_index::blob_store_format::{
    deserialize, serialize, GLOBAL_METADATA_CODEC, INDEX_METADATA_CODEC, INDEX_SHARD_SNAPSHOTS_CODEC, SNAPSHOT_CODEC,
};
use es_index::errors::{repository, EsException};
use es_index::indices::IndexService;
use es_index::repository_data::{RepositoryData, RepositoryIndex, SnapshotDetails, SnapshotId, MISSING_UUID};
use es_index::shard_snapshot::{
    FileInfo, ShardSnapshot, ShardSnapshots, SnapshotFiles, UPLOADED_DATA_BLOB_PREFIX, VIRTUAL_DATA_BLOB_PREFIX,
};
use es_index::snapshot_info::{IndexSnapshotDetails, SnapshotFeatureInfo, SnapshotInfo, SnapshotState};
use es_index::stats::XContentBuilder;
use es_index::store_metadata::{computed_checksum, load_latest_commit, StoreFileMetadata};
use es_index::uuids::{base64_uuid, random_base64_uuid};
use serde_json::{Map, Value};

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::http::Response;
use crate::indices_options::{node_boolean_value, split_string_by_comma, IndicesOptions};
use crate::repositories::{create_repository, get_repository_data, io_cause, registered, FsRepository};
use crate::resolver::{concrete_index_names, data_stream_names, resolve_date_math, Project};
use crate::rest::RestRequest;
use crate::snapshots::{render_snapshot, Listed, RenderParams};

/// CreateSnapshotRequest.MAXIMUM_METADATA_BYTES
const MAXIMUM_METADATA_BYTES: usize = 1024;
/// SnapshotsService.NO_FEATURE_STATES_VALUE
const NO_FEATURE_STATES_VALUE: &str = "none";
/// ShardGenerations.NEW_SHARD_GEN
const NEW_SHARD_GEN: &str = "_new";
/// IndexMetadata.SETTING_HISTORY_UUID
const SETTING_HISTORY_UUID: &str = "index.history.uuid";
/// Strings.INVALID_FILENAME_CHARS as their toString prints them
const INVALID_FILENAME_CHARS: &str = r#"[' ','"','*',',','/','<','>','?','\','|']"#;

/// SnapshotsService's master task queue: one snapshot operation at a time.
pub(crate) static SNAPSHOT_OPERATIONS: Mutex<()> = Mutex::new(());

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED_HIDDEN_FAILURE_NO_SELECTORS
/// (strictExpandHiddenFailureNoSelectors(), the request's default)
const STRICT_EXPAND_HIDDEN_FAILURE_NO_SELECTORS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: true,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: true,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// CreateSnapshotRequest
#[derive(Debug, Clone)]
pub(crate) struct CreateSnapshotRequest {
    pub repository: String,
    pub snapshot: String,
    pub indices: Vec<String>,
    pub feature_states: Vec<String>,
    pub indices_options: IndicesOptions,
    pub partial: bool,
    pub include_global_state: bool,
    pub user_metadata: Option<Map<String, Value>>,
}

/// A body value as Object.toString gives it to the boolean and wildcard
/// parsers; null has no text (a NullPointerException in Elasticsearch).
pub(crate) fn scalar_text(v: &Value, field: &str) -> Result<String, EsException> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Null => Err(EsException::not_supported(format!("a null [{field}] in a snapshot request is not supported yet"))),
        other => Ok(other.to_string()),
    }
}

pub(crate) fn string_list(items: &[Value], field: &str) -> Result<Vec<String>, EsException> {
    items
        .iter()
        .map(|x| match x {
            Value::String(s) => Ok(s.clone()),
            _ => Err(EsException::not_supported(format!("a [{field}] entry that is not a string is not supported yet"))),
        })
        .collect()
}

/// IndicesOptions.fromMap: each option under its snake_case or camelCase
/// name, over the defaults.
pub(crate) fn indices_options_from_map(source: &Map<String, Value>, defaults: IndicesOptions) -> Result<IndicesOptions, EsException> {
    let get = |a: &str, b: &str| if source.contains_key(a) { source.get(a) } else { source.get(b) };
    let wildcards = match get("expand_wildcards", "expandWildcards") {
        None | Some(Value::Null) => None,
        // XContentMapValues.nodeStringArrayValue
        Some(Value::Array(items)) => Some(items.iter().map(|x| scalar_text(x, "expand_wildcards")).collect::<Result<Vec<_>, _>>()?),
        Some(v) => Some(split_string_by_comma(&scalar_text(v, "expand_wildcards")?)),
    };
    let text = |v: Option<&Value>, field: &str| -> Result<Option<String>, EsException> {
        match v {
            None | Some(Value::Null) => Ok(None),
            Some(v) => scalar_text(v, field).map(Some),
        }
    };
    let ignore_unavailable = text(get("ignore_unavailable", "ignoreUnavailable"), "ignore_unavailable")?;
    let allow_no_indices = text(get("allow_no_indices", "allowNoIndices"), "allow_no_indices")?;
    let ignore_throttled = text(get("ignore_throttled", "ignoreThrottled"), "ignore_throttled")?;
    IndicesOptions::from_parameters(
        wildcards.as_deref(),
        ignore_unavailable.as_deref(),
        allow_no_indices.as_deref(),
        ignore_throttled.as_deref(),
        defaults,
    )
}

impl CreateSnapshotRequest {
    fn new(repository: String, snapshot: String) -> CreateSnapshotRequest {
        CreateSnapshotRequest {
            repository,
            snapshot,
            indices: Vec::new(),
            feature_states: Vec::new(),
            indices_options: STRICT_EXPAND_HIDDEN_FAILURE_NO_SELECTORS,
            partial: false,
            include_global_state: true,
            user_metadata: None,
        }
    }

    /// CreateSnapshotRequest.source(Map): fields it does not know are
    /// ignored, as Elasticsearch ignores them.
    fn source(&mut self, source: &Map<String, Value>) -> Result<(), EsException> {
        for (name, value) in source {
            match name.as_str() {
                "indices" => match value {
                    Value::String(s) => self.indices = split_string_by_comma(s),
                    Value::Array(items) => self.indices = string_list(items, "indices")?,
                    _ => return Err(EsException::illegal_argument("malformed indices section, should be an array of strings")),
                },
                "feature_states" => match value {
                    Value::Array(items) => self.feature_states = string_list(items, "feature_states")?,
                    _ => return Err(EsException::illegal_argument("malformed feature_states section, should be an array of strings")),
                },
                "partial" => self.partial = node_boolean_value(&scalar_text(value, "partial")?, "partial")?,
                "include_global_state" => {
                    self.include_global_state = node_boolean_value(&scalar_text(value, "include_global_state")?, "include_global_state")?
                }
                "metadata" => match value {
                    Value::Null => self.user_metadata = None,
                    Value::Object(m) => self.user_metadata = Some(m.clone()),
                    _ => return Err(EsException::illegal_argument("malformed metadata, should be an object")),
                },
                _ => {}
            }
        }
        self.indices_options = indices_options_from_map(source, self.indices_options)?;
        Ok(())
    }

    /// CreateSnapshotRequest.validate
    fn validate(&self) -> Result<(), EsException> {
        // metadataSize: the metadata rendered as JSON
        let size = self.user_metadata.as_ref().map_or(0, |m| serde_json::to_vec(m).map_or(0, |b| b.len()));
        if size > MAXIMUM_METADATA_BYTES {
            return Err(EsException::validation(&[format!("metadata must be smaller than 1024 bytes, but was [{size}]")]));
        }
        Ok(())
    }
}

pub(crate) fn snapshot_exception(error_type: &str, repository: &str, snapshot: &str, msg: &str, status: u16) -> EsException {
    EsException::new(error_type, format!("[{repository}:{snapshot}] {msg}"), status)
}

/// SnapshotsServiceUtils.validate(repositoryName, snapshotName)
pub(crate) fn validate_name(repository: &str, snapshot: &str) -> Result<(), EsException> {
    let invalid = |desc: &str| {
        snapshot_exception(
            "invalid_snapshot_name_exception",
            repository,
            snapshot,
            &format!("Invalid snapshot name [{snapshot}], {desc}"),
            400,
        )
    };
    if snapshot.is_empty() {
        return Err(invalid("cannot be empty"));
    }
    if snapshot.contains(' ') {
        return Err(invalid("must not contain whitespace"));
    }
    if snapshot.contains(',') {
        return Err(invalid("must not contain ','"));
    }
    if snapshot.contains('#') {
        return Err(invalid("must not contain '#'"));
    }
    if snapshot.starts_with('_') {
        return Err(invalid("must not start with '_'"));
    }
    if snapshot.to_lowercase() != snapshot {
        return Err(invalid("must be lowercase"));
    }
    // Strings.validFileName
    if snapshot.chars().any(|c| matches!(c, '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',')) {
        return Err(invalid(&format!("must not contain the following characters {INVALID_FILENAME_CHARS}")));
    }
    Ok(())
}

pub(crate) fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A blob of the repository could not be written or read.
pub(crate) fn blob_io(repo: &FsRepository, what: &str) -> impl Fn(std::io::Error) -> EsException {
    let (name, what) = (repo.name.clone(), what.to_string());
    move |e| repository(Some(&name), &what, Some(io_cause(e)))
}

// ------------------------------------------------------------ shards

/// ShardSnapshotResult
struct ShardSnapshotResult {
    generation: String,
    size: i64,
    segment_count: i32,
}

/// The shard's snapshots in the repository
/// (buildBlobStoreIndexShardSnapshots): none for a new shard, else the
/// index-<generation> blob.
pub(crate) fn shard_snapshots(repo: &FsRepository, shard_dir: &Path, generation: &str) -> Result<ShardSnapshots, EsException> {
    if generation == NEW_SHARD_GEN {
        return Ok(ShardSnapshots::default());
    }
    let blob = fs::read(shard_dir.join(format!("index-{generation}"))).map_err(blob_io(repo, "failed to read shard generation"))?;
    let body = deserialize(INDEX_SHARD_SNAPSHOTS_CODEC, &blob)
        .map_err(|e| repository(Some(&repo.name), &format!("failed to read shard generation [{generation}]: {e:?}"), None))?;
    ShardSnapshots::from_xcontent(&body)
}

/// FileInfo(name, md, chunkSize)
fn file_info(name: String, md: &StoreFileMetadata, chunk_size: i64) -> FileInfo {
    FileInfo {
        name,
        physical_name: md.name.clone(),
        length: md.length,
        checksum: md.checksum.clone(),
        part_size: Some(if chunk_size > 0 { chunk_size } else { i64::MAX }),
        written_by: md.written_by.clone(),
        meta_hash: md.hash.clone(),
        writer_uuid: md.writer_uuid.clone(),
    }
}

/// snapshotFile: the file's parts written as blobs (each must not exist
/// yet), its footer checksum verified as it is read.
fn snapshot_file(repo: &FsRepository, shard_dir: &Path, lucene_dir: &Path, file: &FileInfo) -> Result<(), EsException> {
    let bytes = fs::read(lucene_dir.join(&file.physical_name)).map_err(blob_io(repo, "failed to read a shard file"))?;
    let len = bytes.len();
    // Store.verify: the CRC of all but the footer's checksum
    let actual = if len >= 8 { computed_checksum(&bytes) } else { String::new() };
    if len as i64 != file.length || actual != file.checksum {
        return Err(EsException::java(
            "corrupt_index_exception",
            format!("checksum failed (hardware problem?) : expected={} actual={actual} (resource={})", file.checksum, file.physical_name),
        ));
    }
    let mut offset = 0usize;
    for part in 0..file.number_of_parts() {
        let n = file.part_bytes(part) as usize;
        FsRepository::write_blob(shard_dir, &file.part_name(part), &bytes[offset..offset + n])
            .map_err(blob_io(repo, "failed to write a shard file"))?;
        offset += n;
    }
    Ok(())
}

/// SnapshotShardsService.getShardStateId: the commit identifies the shard's
/// state when every operation up to its max seq_no is in it and synced.
fn shard_state_id(user_data: &std::collections::BTreeMap<String, String>, global_checkpoint: i64) -> Option<String> {
    let max_seq_no: i64 = user_data.get("max_seq_no")?.parse().ok()?;
    let local_checkpoint: i64 = user_data.get("local_checkpoint")?.parse().ok()?;
    if max_seq_no != local_checkpoint || max_seq_no != global_checkpoint {
        return None;
    }
    let history = user_data.get("history_uuid").map_or("null", String::as_str);
    let force_merge = user_data.get("force_merge_uuid").map_or("na", String::as_str);
    Some(format!("{history}-{force_merge}-{max_seq_no}"))
}

/// BlobStoreRepository.doSnapshotShard with shard generations.
fn snapshot_shard(
    repo: &FsRepository,
    svc: &IndexService,
    index_id: &str,
    shard: u32,
    snapshot: &SnapshotId,
    generation: &str,
) -> Result<ShardSnapshotResult, EsException> {
    let start_time = now_millis();
    let shard_dir = repo.container(Some(&format!("indices/{index_id}/{shard}"))).map_err(blob_io(repo, "failed to create a shard container"))?;
    let snapshots = shard_snapshots(repo, &shard_dir, generation)?;
    if snapshots.snapshots.iter().any(|s| s.snapshot == snapshot.name) {
        return Err(EsException::new(
            "index_shard_snapshot_failed_exception",
            format!("[{}][{shard}] Duplicate snapshot name [{}] detected, aborting", svc.name(), snapshot.name),
            500,
        ));
    }
    let chunk_size = repo.chunk_size;
    let (files, state_id, incremental_count, incremental_size) = svc.with_snapshot_commit(shard, |lucene_dir, global_checkpoint| {
        let commit = load_latest_commit(lucene_dir)?;
        let state_id = shard_state_id(&commit.user_data, global_checkpoint);
        // an equivalent commit already in the repository
        let from_state = state_id.as_ref().and_then(|id| {
            snapshots.snapshots.iter().find(|s| s.shard_state_id.as_deref() == Some(id.as_str())).map(|s| {
                s.files.iter().filter_map(|name| snapshots.file(name).cloned()).collect::<Vec<FileInfo>>()
            })
        });
        if let Some(files) = from_state {
            return Ok((files, state_id, 0, 0));
        }
        let mut files = Vec::with_capacity(commit.files.len());
        let mut incremental_count = 0;
        let mut incremental_size = 0;
        for md in &commit.files {
            let candidate = file_info(String::new(), md, chunk_size);
            // findPhysicalIndexFile: a stored file the same as this one
            if let Some(existing) = snapshots.find_physical(&md.name).find(|f| candidate.is_same(f)) {
                files.push(existing.clone());
                continue;
            }
            incremental_count += 1;
            incremental_size += md.length;
            let needs_write = !candidate.hash_equals_contents();
            let prefix = if needs_write { UPLOADED_DATA_BLOB_PREFIX } else { VIRTUAL_DATA_BLOB_PREFIX };
            let info = FileInfo { name: format!("{prefix}{}", random_base64_uuid()), ..candidate };
            if needs_write {
                snapshot_file(repo, &shard_dir, lucene_dir, &info)?;
            }
            files.push(info);
        }
        Ok((files, state_id, incremental_count, incremental_size))
    })?;
    // the new shard generation, then the shard's snapshot blob
    let new_generation = random_base64_uuid();
    let updated = snapshots.with_added(
        SnapshotFiles { snapshot: snapshot.name.clone(), files: files.iter().map(|f| f.name.clone()).collect(), shard_state_id: state_id },
        &files,
    );
    let blob = serialize(INDEX_SHARD_SNAPSHOTS_CODEC, &updated.to_smile(), repo.compress);
    FsRepository::write_blob(&shard_dir, &format!("index-{new_generation}"), &blob).map_err(|e| {
        EsException::new(
            "index_shard_snapshot_failed_exception",
            format!(
                "[{}][{shard}] Failed to write shard level snapshot metadata for [{}/{}] to [index-{new_generation}]",
                svc.name(),
                snapshot.name,
                snapshot.uuid
            ),
            500,
        )
        .with_cause(io_cause(e))
    })?;
    let shard_snapshot = ShardSnapshot {
        snapshot: snapshot.name.clone(),
        start_time,
        time: now_millis() - start_time,
        incremental_file_count: incremental_count,
        incremental_size,
        files,
    };
    let blob = serialize(SNAPSHOT_CODEC, &shard_snapshot.to_smile(), repo.compress);
    FsRepository::write_blob_atomic_as(&shard_dir, &format!("snap-{}.dat", snapshot.uuid), &blob, false).map_err(|e| {
        EsException::new("index_shard_snapshot_failed_exception", format!("[{}][{shard}] Failed to write commit point", svc.name()), 500)
            .with_cause(io_cause(e))
    })?;
    // getSegmentInfoFileCount
    let segment_count = shard_snapshot.files.iter().filter(|f| f.physical_name.ends_with(".si")).count() as i32;
    Ok(ShardSnapshotResult { generation: new_generation, size: shard_snapshot.total_size(), segment_count })
}

// ------------------------------------------------------------ the snapshot

/// The indices and feature states a snapshot holds (CreateSnapshotTask).
struct Plan {
    indices: Vec<String>,
    feature_states: Vec<SnapshotFeatureInfo>,
    /// the request's data streams (dataStreamNames), whose backing indices
    /// the concrete indices hold
    data_streams: Vec<String>,
}

/// CreateSnapshotTask: the concrete indices, the system indices only
/// through feature states.
fn plan(node: &Node, request: &CreateSnapshotRequest) -> Result<Plan, EsException> {
    let project = Project::from_node(node)?;
    let concrete = concrete_index_names(&project, request.indices_options, true, &request.indices)?;
    let (system, mut indices): (Vec<String>, Vec<String>) = concrete.into_iter().partition(|n| crate::features::is_system_name(n));
    let explicit: Vec<&String> = system.iter().filter(|n| request.indices.contains(n)).collect();
    if !explicit.is_empty() {
        let names: Vec<&str> = explicit.iter().map(|s| s.as_str()).collect();
        let set = core_codec_lucene::java_hash::hash_map_order(&names).into_iter().map(|i| names[i]).collect::<Vec<_>>().join(", ");
        return Err(EsException::illegal_argument(format!(
            "the [indices] parameter includes system indices [{set}]; to include or exclude system indices from a snapshot, use the [include_global_state] or [feature_states] parameters"
        )));
    }
    let requested = &request.feature_states;
    let feature_names: Vec<&str> = crate::features::FEATURES.iter().map(|(n, _)| *n).collect();
    let selected: Vec<&str> = if request.include_global_state || !requested.is_empty() {
        if request.include_global_state && requested.is_empty() {
            feature_names.clone()
        } else if requested.len() == 1 && requested[0].eq_ignore_ascii_case(NO_FEATURE_STATES_VALUE) {
            Vec::new()
        } else {
            if requested.iter().any(|r| r == NO_FEATURE_STATES_VALUE) {
                return Err(EsException::illegal_argument(format!(
                    "the feature_states value [{NO_FEATURE_STATES_VALUE}] indicates that no feature states should be snapshotted, but other feature states were requested: [{}]",
                    requested.join(", ")
                )));
            }
            feature_names.iter().copied().filter(|f| requested.iter().any(|r| r == f)).collect()
        }
    } else {
        Vec::new()
    };
    let mut feature_states = Vec::new();
    for feature in selected {
        let pattern = crate::features::FEATURES.iter().find(|(n, _)| *n == feature).map(|(_, p)| *p).expect("a known feature");
        let matching: Vec<String> = project.indices.keys().filter(|n| es_data::glob::glob_match(pattern, n)).cloned().collect();
        if !matching.is_empty() {
            for m in &matching {
                if !indices.contains(m) {
                    indices.push(m.clone());
                }
            }
            feature_states.push(SnapshotFeatureInfo { feature_name: feature.to_string(), indices: matching });
        }
    }
    // the request's data streams (dataStreamNames); no system data stream
    // is registered here, so feature states add none
    let data_streams = data_stream_names(&project, request.indices_options, &request.indices)?;
    Ok(Plan { indices, feature_states, data_streams })
}

/// IndexMetaDataGenerations.buildUniqueIdentifier
fn metadata_identifier(meta: &es_codec::index_metadata::IndexMetadata) -> String {
    format!(
        "{}-{}-{}-{}-{}",
        meta.uuid(),
        meta.setting(SETTING_HISTORY_UUID).unwrap_or("_na_"),
        meta.settings_version,
        meta.mapping_version,
        meta.aliases_version
    )
}

/// SnapshotsService.createSnapshot through finalizeSnapshot: the completed
/// snapshot's info.
fn create_snapshot(node: &Node, request: &CreateSnapshotRequest) -> Result<SnapshotInfo, EsException> {
    let repository_name = request.repository.as_str();
    let snapshot_name = resolve_date_math(&request.snapshot)?;
    validate_name(repository_name, &snapshot_name)?;
    let snapshot = SnapshotId { name: snapshot_name.clone(), uuid: random_base64_uuid() };
    let meta = registered(node, repository_name)?;
    let repo = create_repository(node, &meta)?;
    if repo.read_only {
        return Err(EsException::illegal_argument(format!("[{repository_name}] cannot create snapshot in a readonly repository")));
    }
    let _operations = SNAPSHOT_OPERATIONS.lock().unwrap_or_else(|p| p.into_inner());
    let data = get_repository_data(node, &meta, &repo)?;
    if data.snapshot_named(&snapshot_name).is_some() {
        return Err(snapshot_exception(
            "snapshot_name_already_in_use_exception",
            repository_name,
            &snapshot_name,
            // an InvalidSnapshotNameException
            &format!("Invalid snapshot name [{snapshot_name}], snapshot with the same name already exists"),
            400,
        ));
    }
    let plan = plan(node, request)?;
    let indices_service = node.indices_service()?;
    let start_time = now_millis();

    // the shards, index by index (resolveNewIndices: a known index keeps
    // its id)
    let mut services = Vec::with_capacity(plan.indices.len());
    for name in &plan.indices {
        let svc = indices_service.get(name).ok_or_else(|| {
            EsException::not_supported(format!("snapshots of index [{name}], which this node serves read-only, are not supported yet"))
        })?;
        if svc.has_unassigned_primary() {
            // a partial snapshot (or its failure) over the missing shards
            return Err(EsException::not_supported(format!(
                "snapshots of index [{name}], some of whose primaries are unassigned, are not supported yet"
            )));
        }
        services.push(svc);
    }
    let mut updated: Vec<(RepositoryIndex, Vec<String>)> = Vec::new();
    let mut index_details: Vec<(String, IndexSnapshotDetails)> = Vec::new();
    let mut total_shards = 0;
    for svc in &services {
        let name = svc.name().to_string();
        let known = data.indices.iter().find(|i| i.name == name);
        let index_id = known.map_or_else(random_base64_uuid, |i| i.id.clone());
        let mut generations = Vec::new();
        let mut details = IndexSnapshotDetails { shard_count: 0, size_in_bytes: 0, max_segments_per_shard: 0 };
        for shard in 0..svc.number_of_shards() {
            total_shards += 1;
            let generation = match known {
                None => NEW_SHARD_GEN.to_string(),
                Some(i) => match i.shard_generations.get(shard as usize) {
                    Some(Some(g)) => g.clone(),
                    Some(None) => {
                        return Err(EsException::not_supported(format!(
                            "[{repository_name}] snapshotting into a repository without shard generations is not supported yet"
                        )))
                    }
                    None => NEW_SHARD_GEN.to_string(),
                },
            };
            let result = snapshot_shard(&repo, svc, &index_id, shard, &snapshot, &generation)?;
            details.shard_count += 1;
            details.size_in_bytes += result.size;
            details.max_segments_per_shard = details.max_segments_per_shard.max(result.segment_count);
            generations.push(result.generation);
        }
        if details.shard_count > 0 {
            index_details.push((name.clone(), details));
        }
        let index = RepositoryIndex { name, id: index_id, snapshots: Vec::new(), shard_generations: Vec::new() };
        updated.push((index, generations));
    }

    // metadataForSnapshot: the data streams whose backing indices made it
    // into the snapshot
    let (data_streams, data_stream_names) = es_index::snapshot_metadata::data_streams_for_snapshot(
        indices_service.data_stream_custom().as_ref(),
        &plan.data_streams,
        &plan.indices,
    )?;
    // finalizeSnapshot: the SnapshotInfo
    let end_time = now_millis();
    let info = SnapshotInfo {
        name: snapshot.name.clone(),
        uuid: snapshot.uuid.clone(),
        version_id: es_codec::index_metadata::INDEX_VERSION_CURRENT,
        indices: plan.indices.clone(),
        data_streams: data_stream_names,
        state: SnapshotState::Success,
        reason: None,
        include_global_state: Some(request.include_global_state),
        user_metadata: request.user_metadata.clone(),
        start_time,
        end_time,
        total_shards,
        successful_shards: total_shards,
        shard_failures: Vec::new(),
        feature_states: plan.feature_states.clone(),
        index_details,
    };
    let failed = |e: EsException| {
        snapshot_exception("snapshot_exception", repository_name, &format!("{}/{}", snapshot.name, snapshot.uuid), "failed to update snapshot in repository", 500)
            .with_cause(e)
    };
    finalize(node, &repo, &data, &snapshot, &info, &services, &updated, request.include_global_state, &data_streams).map_err(failed)?;
    Ok(info)
}

/// BlobStoreRepository.writeIndexGen over `next`, the repository data
/// written on top of generation `expected_gen`: the pending generation, the
/// root blob (updateRepositoryData: the cluster's uuid, a repository uuid
/// once there is one) and index.latest, then the safe generation. Returns
/// the generation written.
pub(crate) fn write_index_gen(node: &Node, repo: &FsRepository, next: &mut RepositoryData, expected_gen: i64) -> Result<i64, EsException> {
    let indices_service = node.indices_service()?;
    let root = repo.container(None).map_err(blob_io(repo, "failed to create the repository root"))?;
    let new_gen = indices_service.set_pending_repository_generation(&repo.name, expected_gen)?;
    let cluster_uuid = indices_service.cluster_uuid();
    if next.cluster_uuid != cluster_uuid {
        if next.uuid == MISSING_UUID {
            next.uuid = random_base64_uuid();
        }
        next.cluster_uuid = cluster_uuid;
    }
    next.gen_id = new_gen;
    FsRepository::write_blob_atomic(&root, &format!("index-{new_gen}"), &next.to_json())
        .map_err(blob_io(repo, "failed to write the repository data"))?;
    if repo.support_url_repo {
        // index.latest: failures are only logged
        let _ = FsRepository::write_blob_atomic_as(&root, "index.latest", &new_gen.to_be_bytes(), false);
    }
    indices_service.set_safe_repository_generation(&repo.name, expected_gen, new_gen, &next.uuid)?;
    Ok(new_gen)
}

/// BlobStoreRepository.finalizeSnapshot: the metadata blobs, the
/// SnapshotInfo, the new root blob, then the now unreferenced blobs
/// removed.
#[allow(clippy::too_many_arguments)]
fn finalize(
    node: &Node,
    repo: &FsRepository,
    data: &RepositoryData,
    snapshot: &SnapshotId,
    info: &SnapshotInfo,
    services: &[std::sync::Arc<IndexService>],
    updated: &[(RepositoryIndex, Vec<String>)],
    include_global_state: bool,
    data_streams: &es_codec::smile::SmileValue,
) -> Result<(), EsException> {
    let indices_service = node.indices_service()?;
    let root = repo.container(None).map_err(blob_io(repo, "failed to create the repository root"))?;
    // the global metadata (metadataForSnapshot)
    let view = indices_service.state_view();
    let global = es_index::snapshot_metadata::snapshot_global_metadata(view.global.as_ref(), &view.project, include_global_state, data_streams)?;
    FsRepository::write_blob_atomic_as(&root, &format!("meta-{}.dat", snapshot.uuid), &serialize(GLOBAL_METADATA_CODEC, &global, repo.compress), false)
        .map_err(blob_io(repo, "failed to write the global metadata"))?;
    // each index's metadata, once per identifier
    let mut lookup = Vec::new();
    let mut new_identifiers: Vec<(String, String)> = Vec::new();
    for (svc, (index, _)) in services.iter().zip(updated) {
        let identifier = write_index_metadata(repo, data, &index.id, &svc.metadata(), &mut new_identifiers)?;
        lookup.push((index.id.clone(), identifier));
    }
    // the SnapshotInfo
    FsRepository::write_blob_atomic_as(&root, &format!("snap-{}.dat", snapshot.uuid), &serialize(SNAPSHOT_CODEC, &info.to_smile(), repo.compress), false)
        .map_err(blob_io(repo, "failed to write the snapshot info"))?;

    let mut next = add_snapshot(data, snapshot, info, updated, lookup, new_identifiers);
    let obsolete_generations = obsolete_shard_generations(data, updated);
    commit_snapshot(node, repo, data, &mut next, &obsolete_generations)?;
    Ok(())
}

/// The index's metadata blob, written once per identifier
/// (IndexMetaDataGenerations): returns the identifier, recording a new one
/// in `new_identifiers`.
pub(crate) fn write_index_metadata(
    repo: &FsRepository,
    data: &RepositoryData,
    index_id: &str,
    meta: &es_codec::index_metadata::IndexMetadata,
    new_identifiers: &mut Vec<(String, String)>,
) -> Result<String, EsException> {
    let identifier = metadata_identifier(meta);
    let known = data.index_metadata_identifiers.iter().chain(new_identifiers.iter()).any(|(k, _)| *k == identifier);
    if !known {
        let blob_uuid = base64_uuid();
        let dir = repo.container(Some(&format!("indices/{index_id}"))).map_err(blob_io(repo, "failed to create an index container"))?;
        let blob = serialize(INDEX_METADATA_CODEC, &meta.to_snapshot_smile(), repo.compress);
        FsRepository::write_blob_atomic_as(&dir, &format!("meta-{blob_uuid}.dat"), &blob, false)
            .map_err(blob_io(repo, "failed to write the index metadata"))?;
        new_identifiers.push((identifier.clone(), blob_uuid));
    }
    Ok(identifier)
}

/// RepositoryData.addSnapshot: the snapshot, its details and index
/// metadata, and the shard generations of its indices.
pub(crate) fn add_snapshot(
    data: &RepositoryData,
    snapshot: &SnapshotId,
    info: &SnapshotInfo,
    updated: &[(RepositoryIndex, Vec<String>)],
    lookup: Vec<(String, String)>,
    new_identifiers: Vec<(String, String)>,
) -> RepositoryData {
    let mut next = data.clone();
    next.snapshots.push(snapshot.clone());
    // SnapshotDetails.fromSnapshotInfo: the SLM policy from the metadata
    let slm_policy = match info.user_metadata.as_ref().and_then(|m| m.get("policy")) {
        Some(Value::String(p)) => p.clone(),
        _ => String::new(),
    };
    next.details.insert(
        snapshot.uuid.clone(),
        SnapshotDetails {
            state: Some(info.state.value()),
            version: Some(i64::from(info.version_id)),
            start_time_millis: info.start_time,
            end_time_millis: info.end_time,
            slm_policy: Some(slm_policy),
        },
    );
    for (index, generations) in updated {
        match next.indices.iter_mut().find(|i| i.name == index.name) {
            Some(existing) => {
                existing.snapshots.push(snapshot.uuid.clone());
                for (shard, g) in generations.iter().enumerate() {
                    if shard < existing.shard_generations.len() {
                        existing.shard_generations[shard] = Some(g.clone());
                    } else {
                        existing.shard_generations.push(Some(g.clone()));
                    }
                }
            }
            None => next.indices.push(RepositoryIndex {
                name: index.name.clone(),
                id: index.id.clone(),
                snapshots: vec![snapshot.uuid.clone()],
                shard_generations: generations.iter().map(|g| Some(g.clone())).collect(),
            }),
        }
    }
    next.index_metadata_lookup.insert(snapshot.uuid.clone(), lookup);
    next.index_metadata_identifiers.extend(new_identifiers);
    next
}

/// ShardGenerations.obsoleteShardGenerations: (index id, shard, generation)
/// of each shard generation the snapshot replaced with a different one.
pub(crate) fn obsolete_shard_generations(data: &RepositoryData, updated: &[(RepositoryIndex, Vec<String>)]) -> Vec<(String, u32, String)> {
    let mut obsolete = Vec::new();
    for (index, generations) in updated {
        if let Some(existing) = data.indices.iter().find(|i| i.name == index.name) {
            for (shard, g) in generations.iter().enumerate() {
                if let Some(Some(old)) = existing.shard_generations.get(shard) {
                    if old != g {
                        obsolete.push((existing.id.clone(), shard as u32, old.clone()));
                    }
                }
            }
        }
    }
    obsolete
}

/// The end of BlobStoreRepository.finalizeSnapshot: the new root blob over
/// `data`'s generation, then cleanupOldMetadata: the root blobs of up to
/// 1000 generations back and the replaced shard generations (failures are
/// only logged).
pub(crate) fn commit_snapshot(
    node: &Node,
    repo: &FsRepository,
    data: &RepositoryData,
    next: &mut RepositoryData,
    obsolete_generations: &[(String, u32, String)],
) -> Result<(), EsException> {
    let root = repo.container(None).map_err(blob_io(repo, "failed to create the repository root"))?;
    let expected_gen = data.gen_id;
    let new_gen = write_index_gen(node, repo, next, expected_gen)?;
    let from = (expected_gen - 1).max(0).max(new_gen - 1000);
    for gen in from..new_gen {
        let _ = fs::remove_file(root.join(format!("index-{gen}")));
    }
    for (index_id, shard, old) in obsolete_generations {
        let _ = fs::remove_file(root.join(format!("indices/{index_id}/{shard}/index-{old}")));
    }
    Ok(())
}

/// RestCreateSnapshotAction: PUT|POST /_snapshot/{repository}/{snapshot}
pub fn create_snapshot_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let repository = req.param("repository").unwrap_or_default();
    let snapshot = req.param("snapshot").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let mut request = CreateSnapshotRequest::new(repository, snapshot);
    if req.has_content() {
        // applyContentParser(p -> source(p.mapOrdered()))
        let (root, _) = es_data::json::parse_prefix(req.content()).map_err(body_parse_error)?;
        let Value::Object(source) = to_value(&root) else {
            return Err(EsException::not_supported("a snapshot request body that is not an object is not supported yet"));
        };
        request.source(&source)?;
    }
    let wait_for_completion = req.param_as_bool("wait_for_completion", false)?;
    req.finish_prepare()?;
    request.validate()?;
    let info = create_snapshot(node, &request)?;
    if !wait_for_completion {
        return Ok(Response::json(200, r#"{"accepted":true}"#.to_string()));
    }
    // CreateSnapshotResponse: toXContentExternal with the default
    // parameters
    let listed = Listed { repository: request.repository.clone(), version: Some(info.version_id), state: Some(info.state), info };
    let params = RenderParams { verbose: true, include_repository: true, index_names: true, index_details: false };
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.field_name("snapshot");
    render_snapshot(&mut b, &listed, &params);
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_names_are_validated_in_order() {
        let reason = |n: &str| validate_name("r", n).unwrap_err().reason;
        assert_eq!(reason(""), "[r:] Invalid snapshot name [], cannot be empty");
        assert_eq!(reason("a b"), "[r:a b] Invalid snapshot name [a b], must not contain whitespace");
        assert_eq!(reason("_a"), "[r:_a] Invalid snapshot name [_a], must not start with '_'");
        assert_eq!(reason("A"), "[r:A] Invalid snapshot name [A], must be lowercase");
        assert!(reason("a*").ends_with(r#"must not contain the following characters [' ','"','*',',','/','<','>','?','\','|']"#));
        assert!(validate_name("r", "ok-1").is_ok());
    }

    #[test]
    fn the_request_source_reads_known_fields() {
        let mut r = CreateSnapshotRequest::new("r".into(), "s".into());
        let source: Map<String, Value> =
            serde_json::from_str(r#"{"indices":"a,b","include_global_state":"false","ignore_unavailable":true,"x":1}"#).unwrap();
        r.source(&source).unwrap();
        assert_eq!(r.indices, ["a", "b"]);
        assert!(!r.include_global_state && r.indices_options.ignore_unavailable);
        let bad: Map<String, Value> = serde_json::from_str(r#"{"metadata":1}"#).unwrap();
        assert_eq!(r.source(&bad).unwrap_err().reason, "malformed metadata, should be an object");
        let mut state = std::collections::BTreeMap::new();
        state.insert("max_seq_no".to_string(), "2".to_string());
        state.insert("local_checkpoint".to_string(), "2".to_string());
        state.insert("history_uuid".to_string(), "h".to_string());
        assert_eq!(shard_state_id(&state, 2).as_deref(), Some("h-na-2"));
        assert_eq!(shard_state_id(&state, 1), None);
    }
}
