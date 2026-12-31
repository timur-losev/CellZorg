// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestRestoreSnapshotAction.java
//   action/admin/cluster/snapshots/restore/RestoreSnapshotRequest.java
//     (source, validate)
//   action/admin/cluster/snapshots/restore/TransportRestoreSnapshotAction.java
//   action/admin/cluster/snapshots/restore/RestoreSnapshotResponse.java
//   snapshots/RestoreInfo.java
//   repositories/blobstore/BlobStoreRepository.java (getSnapshotGlobalMetadata)
//   snapshots/RestoreService.java (restoreSnapshot, startRestore,
//     validateSnapshotRestorable, getFeatureStatesToRestore,
//     getDataStreamsToRestore, validateDataStreamTemplatesExistAndWarnIfMissing,
//     renamedIndices, renameIndex, safeRenameIndex, the data stream targets
//     of a restore over existing data streams,
//     updateIndexSettings, RestoreSnapshotStateTask.execute, checkPartial,
//     validateExistingClosedIndex, ensureNoAliasNameConflicts,
//     restoreToCreateNewIndex, restoreOverExistingIndex)
//   snapshots/SnapshotUtils.java (filterIndices)
//   repositories/blobstore/BlobStoreRepository.java (getSnapshotIndexMetaData,
//     restoreShard, loadShardSnapshot)
//   repositories/blobstore/FileRestoreContext.java (restore)
//   index/shard/StoreRecovery.java (recoverFromRepository)
//
// Restoring the indices of a snapshot from a shared file system
// repository: each index the request selects is created (or replaces a
// closed index of the same name) from the snapshot's index metadata, with
// the request's renames and settings, and its shards are filled with the
// snapshot's files, then recover as in Elasticsearch (a new history, an
// empty translog). The restore runs to completion before the answer.
//
// With the global state, the persistent settings, legacy templates and
// component and composable index templates are restored after the
// indices (es-index global_state_restore).
//
// A data stream the request selects brings its backing and failure store
// indices (renamed keeping their .ds- and .fs- prefixes); once they are
// restored, the data stream and its aliases are put into the cluster
// (es-index data_stream_restore). With restore_over_existing, a data
// stream of the same name is deleted with its indices first.
//
// Not supported yet, each an explicit feature_not_supported: restoring
// the global state of a snapshot holding customs this node does not model,
// feature states (system indices, system data streams), a partial restore
// of an index with failed shards, and searchable snapshot indices.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use core_codec_lucene::java_hash::JavaHashSet;
use es_codec::index_metadata::{IndexMetadata, IndexState, SettingValue};
use es_index::blob_store_format::{deserialize, deserialize_tree, GLOBAL_METADATA_CODEC, INDEX_METADATA_CODEC, SNAPSHOT_CODEC};
use es_index::data_stream_restore::{
    intersect_alias, snapshot_data_stream_template_patterns, snapshot_data_streams, DataStreamToRestore, SnapshotDataStream,
};
use es_index::gateway::DataStreamAliasInfo;
use es_index::global_state_restore::{global_state_from_snapshot, GlobalStateToRestore};
use es_index::errors::{repository, EsException};
use es_index::recovery_state::SnapshotSource;
use es_index::repository_data::{RepositoryData, SnapshotId};
use es_index::settings::{flatten_settings, SettingRaw};
use es_index::shard_snapshot::{ShardSnapshot, VIRTUAL_DATA_BLOB_PREFIX};
use es_index::snapshot_info::{SnapshotInfo, SnapshotState};
use es_index::stats::XContentBuilder;
use es_index::store_metadata::computed_checksum;
use es_index::uuids::random_base64_uuid;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::{node_boolean_value, split_string_by_comma, IndicesOptions};
use crate::repositories::{create_repository, get_repository_data, registered, FsRepository};
use crate::rest::RestRequest;
use crate::snapshot_create::{blob_io, indices_options_from_map, scalar_text, string_list, SNAPSHOT_OPERATIONS};

/// DataStream.BACKING_INDEX_PREFIX
const BACKING_INDEX_PREFIX: &str = ".ds-";
/// DataStream.FAILURE_STORE_PREFIX
const FAILURE_STORE_PREFIX: &str = ".fs-";
/// SnapshotsService.NO_FEATURE_STATES_VALUE
const NO_FEATURE_STATES_VALUE: &str = "none";
/// MetadataCreateIndexService.MAX_INDEX_NAME_BYTES
const MAX_INDEX_NAME_BYTES: usize = 255;
/// MetadataIndexStateService.VERIFIED_BEFORE_CLOSE_SETTING
const VERIFIED_BEFORE_CLOSE: &str = "index.verified_before_close";

/// RestoreService.UNMODIFIABLE_SETTINGS
const UNMODIFIABLE_SETTINGS: [&str; 13] = [
    "index.number_of_shards",
    "index.version.created",
    "index.uuid",
    "index.creation_date",
    "index.history.uuid",
    "index.mode",
    "index.mapping.source.mode",
    "index.mapping.retains_unmapped_fields",
    "index.recovery.use_synthetic_source",
    "index.sort.field",
    "index.sort.order",
    "index.sort.mode",
    "index.sort.missing",
];

/// RestoreService.UNREMOVABLE_SETTINGS: the unmodifiable ones and the
/// replica settings
fn unremovable(key: &str) -> bool {
    UNMODIFIABLE_SETTINGS.contains(&key) || key == "index.number_of_replicas" || key == "index.auto_expand_replicas"
}

/// IndicesOptions.STRICT_EXPAND_OPEN_FAILURE_NO_SELECTOR (the request's
/// default)
const STRICT_EXPAND_OPEN_FAILURE_NO_SELECTORS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: false,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: true,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// RestoreSnapshotRequest
#[derive(Debug, Clone)]
pub(crate) struct RestoreSnapshotRequest {
    pub repository: String,
    pub snapshot: String,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    pub feature_states: Vec<String>,
    pub rename_pattern: Option<String>,
    pub rename_replacement: Option<String>,
    pub include_global_state: bool,
    pub partial: bool,
    pub include_aliases: bool,
    pub restore_over_existing: bool,
    /// flattened, not yet "index."-normalized
    pub index_settings: BTreeMap<String, SettingRaw>,
    pub ignore_index_settings: Vec<String>,
}

impl RestoreSnapshotRequest {
    fn new(repository: String, snapshot: String) -> RestoreSnapshotRequest {
        RestoreSnapshotRequest {
            repository,
            snapshot,
            indices: Vec::new(),
            indices_options: STRICT_EXPAND_OPEN_FAILURE_NO_SELECTORS,
            feature_states: Vec::new(),
            rename_pattern: None,
            rename_replacement: None,
            include_global_state: false,
            partial: false,
            include_aliases: true,
            restore_over_existing: false,
            index_settings: BTreeMap::new(),
            ignore_index_settings: Vec::new(),
        }
    }

    /// RestoreSnapshotRequest.source(Map)
    fn source(&mut self, source: &Map<String, Value>) -> Result<(), EsException> {
        let boolean = |v: &Value, name: &str| node_boolean_value(&scalar_text(v, name)?, name);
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
                "partial" => self.partial = boolean(value, "partial")?,
                "include_global_state" => self.include_global_state = boolean(value, "include_global_state")?,
                "include_aliases" => self.include_aliases = boolean(value, "include_aliases")?,
                "restore_over_existing" => self.restore_over_existing = boolean(value, "restore_over_existing")?,
                "rename_pattern" => match value {
                    Value::String(s) => self.rename_pattern = Some(s.clone()),
                    _ => return Err(EsException::illegal_argument("malformed rename_pattern")),
                },
                "rename_replacement" => match value {
                    Value::String(s) => self.rename_replacement = Some(s.clone()),
                    _ => return Err(EsException::illegal_argument("malformed rename_replacement")),
                },
                "index_settings" => match value {
                    Value::Object(m) => self.index_settings = flatten_settings(m)?,
                    _ => return Err(EsException::illegal_argument("malformed index_settings section")),
                },
                "ignore_index_settings" => match value {
                    Value::String(s) => self.ignore_index_settings = split_string_by_comma(s),
                    Value::Array(items) => self.ignore_index_settings = string_list(items, "ignore_index_settings")?,
                    _ => {
                        return Err(EsException::illegal_argument(
                            "malformed ignore_index_settings section, should be an array of strings",
                        ))
                    }
                },
                other if is_indices_options(other) => {}
                other => return Err(EsException::illegal_argument(format!("Unknown parameter {other}"))),
            }
        }
        self.indices_options = indices_options_from_map(source, self.indices_options)?;
        Ok(())
    }

    /// RestoreSnapshotRequest.validate (the selector check: these options
    /// allow none, and no name here is a selector expression)
    fn validate(&self) -> Result<(), EsException> {
        let mut errors = Vec::new();
        if let Some(replacement) = &self.rename_replacement {
            let len = replacement.len();
            if len > MAX_INDEX_NAME_BYTES + 10 {
                errors.push(format!(
                    "rename_replacement UTF-8 byte length [{len}] exceeds maximum allowed length [{}] bytes",
                    MAX_INDEX_NAME_BYTES + 10
                ));
            }
        }
        if self.restore_over_existing && (self.rename_pattern.is_some() || self.rename_replacement.is_some()) {
            errors.push("restore_over_existing is not supported together with rename_pattern or rename_replacement".to_string());
        }
        if self.restore_over_existing && self.include_global_state {
            errors.push("restore_over_existing is not supported together with include_global_state".to_string());
        }
        if self.restore_over_existing && self.partial {
            errors.push("restore_over_existing is not supported together with partial".to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(EsException::validation(&errors))
        }
    }
}

/// IndicesOptions.isIndicesOptions
fn is_indices_options(name: &str) -> bool {
    matches!(
        name,
        "expand_wildcards"
            | "expandWildcards"
            | "ignore_unavailable"
            | "ignoreUnavailable"
            | "ignore_throttled"
            | "ignoreThrottled"
            | "allow_no_indices"
            | "allowNoIndices"
    )
}

/// SnapshotRestoreException: "[repository:snapshot] msg"
fn restore_exception(repository: &str, snapshot: &str, msg: &str) -> EsException {
    EsException::new("snapshot_restore_exception", format!("[{repository}:{snapshot}] {msg}"), 500)
}

/// SnapshotRestoreException(Snapshot, msg): "[project:repository:snapshot/uuid] msg"
/// (Snapshot.toString names the default project)
fn restore_failure(repository: &str, id: &SnapshotId, msg: &str) -> EsException {
    EsException::new("snapshot_restore_exception", format!("[default:{repository}:{}/{}] {msg}", id.name, id.uuid), 500)
}

/// IndexNotFoundException(String) for a name the snapshot does not hold:
/// no resource fields
fn index_not_found(name: &str) -> EsException {
    EsException::new("index_not_found_exception", format!("no such index [{name}]"), 404).with_index(name, "_na_")
}

/// IndexNameExpressionResolver.isAllIndices
fn is_all_indices(names: &[String]) -> bool {
    names.is_empty() || (names.len() == 1 && names[0] == "_all")
}

/// SnapshotUtils.filterIndices: the available names the selection picks,
/// in the order Elasticsearch lists them (its HashSet's, when a set was
/// built).
pub(crate) fn filter_indices(available: &[String], selected: &[String], options: &IndicesOptions) -> Result<Vec<String>, EsException> {
    if is_all_indices(selected) {
        return Ok(available.to_vec());
    }
    let from_prefix = |n: usize| JavaHashSet::from_collection(available[..n.min(available.len())].iter().map(String::as_str));
    let mut result: Option<JavaHashSet> = None;
    for (i, selected_name) in selected.iter().enumerate() {
        let mut pattern = selected_name.as_str();
        let mut add = true;
        if !pattern.is_empty() {
            if available.iter().any(|a| a == pattern) {
                result.get_or_insert_with(JavaHashSet::new).insert(pattern);
                continue;
            }
            if let Some(rest) = pattern.strip_prefix('+') {
                pattern = rest;
                if i == 0 {
                    result = Some(JavaHashSet::new());
                }
            } else if let Some(rest) = pattern.strip_prefix('-') {
                if i == 0 {
                    result = Some(JavaHashSet::from_collection(available.iter().map(String::as_str)));
                }
                add = false;
                pattern = rest;
            }
        }
        if pattern.is_empty() || !is_simple_match_pattern(pattern) {
            if !available.iter().any(|a| a == pattern) {
                if !options.ignore_unavailable {
                    return Err(index_not_found(pattern));
                }
                if result.is_none() {
                    result = Some(from_prefix(i));
                }
            } else if let Some(r) = result.as_mut() {
                if add {
                    r.insert(pattern);
                } else {
                    r.remove(pattern);
                }
            }
            continue;
        }
        if result.is_none() {
            result = Some(from_prefix(i));
        }
        let r = result.as_mut().expect("set above");
        let mut found = false;
        for index in available {
            if glob_match(pattern, index) {
                found = true;
                if add {
                    r.insert(index);
                } else {
                    r.remove(index);
                }
            }
        }
        if !found && !options.allow_no_indices {
            return Err(index_not_found(pattern));
        }
    }
    Ok(match result {
        None => selected.to_vec(),
        Some(r) => r.iter().map(str::to_string).collect(),
    })
}

/// java.util.regex.Matcher.appendReplacement's replacement syntax: `$n`
/// (the longest group number that exists), `${name}`, and `\` escapes.
fn expand_replacement(caps: &regex::Captures<'_>, re: &regex::Regex, replacement: &str, out: &mut String) -> Result<(), EsException> {
    let illegal = |m: &str| EsException::illegal_argument(m.to_string());
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(next) => out.push(next),
                None => return Err(illegal("character to be escaped is missing")),
            },
            '$' => match chars.peek() {
                None => return Err(illegal("Illegal group reference: group index is missing")),
                Some('{') => {
                    chars.next();
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(ch) if ch.is_ascii_alphanumeric() => name.push(ch),
                            _ => return Err(illegal("named capturing group is missing trailing '}'")),
                        }
                    }
                    if name.is_empty() {
                        return Err(illegal("named capturing group has 0 length name"));
                    }
                    if name.starts_with(|ch: char| ch.is_ascii_digit()) {
                        return Err(illegal(&format!("capturing group name {{{name}}} starts with digit character")));
                    }
                    if !re.capture_names().any(|n| n == Some(name.as_str())) {
                        return Err(illegal(&format!("No group with name {{{name}}}")));
                    }
                    out.push_str(caps.name(&name).map_or("", |m| m.as_str()));
                }
                Some(d) if d.is_ascii_digit() => {
                    let mut group = d.to_digit(10).expect("digit") as usize;
                    chars.next();
                    if group >= re.captures_len() {
                        return Err(EsException::new("index_out_of_bounds_exception", format!("No group {group}"), 500));
                    }
                    // the longest group number that exists
                    while let Some(next) = chars.peek().and_then(|ch| ch.to_digit(10)) {
                        let longer = group * 10 + next as usize;
                        if longer >= re.captures_len() {
                            break;
                        }
                        group = longer;
                        chars.next();
                    }
                    out.push_str(caps.get(group).map_or("", |m| m.as_str()));
                }
                Some(_) => return Err(illegal("Illegal group reference")),
            },
            other => out.push(other),
        }
    }
    Ok(())
}

/// RestoreService.safeRenameIndex over the request's pattern, which
/// java.util.regex compiles: a pattern whose meaning this node's regex
/// engine could change (class shorthands, which java.util.regex reads as
/// ASCII, line anchors and line terminators) answers feature_not_supported.
fn safe_rename_index(index: &str, pattern: &str, replacement: &str) -> Result<String, EsException> {
    let unsupported = || {
        EsException::not_supported(format!("the rename_pattern [{pattern}] uses regular expression syntax that is not supported yet"))
    };
    let mut escaped = false;
    for c in pattern.chars() {
        if escaped {
            if c.is_ascii_alphabetic() && !matches!(c, 't' | 'n' | 'r' | 'f' | 'e' | 'a') {
                return Err(unsupported());
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        }
    }
    if pattern.contains("(?") || pattern.contains("[:") || pattern.contains("\\p") {
        return Err(unsupported());
    }
    let re = regex::Regex::new(pattern).map_err(|_| unsupported())?;
    let mut out = String::new();
    let mut last = 0;
    let mut found = false;
    for caps in re.captures_iter(index) {
        found = true;
        let m = caps.get(0).expect("group 0");
        out.push_str(&index[last..m.start()]);
        expand_replacement(&caps, &re, replacement, &mut out)?;
        last = m.end();
        if out.len() > MAX_INDEX_NAME_BYTES {
            return Err(EsException::illegal_argument(format!("index name would exceed {MAX_INDEX_NAME_BYTES} bytes after rename")));
        }
    }
    if !found {
        return Ok(index.to_string());
    }
    out.push_str(&index[last..]);
    Ok(out)
}

/// RestoreService.renameIndex: a data stream's backing (.ds-) or failure
/// store (.fs-) index keeps its prefix, the rest renamed.
fn rename_data_stream_index(index: &str, request: &RestoreSnapshotRequest, backing: bool, failure_store: bool) -> Result<String, EsException> {
    let (Some(pattern), Some(replacement)) = (&request.rename_pattern, &request.rename_replacement) else {
        return Ok(index.to_string());
    };
    let prefix = if failure_store && index.starts_with(FAILURE_STORE_PREFIX) {
        Some(FAILURE_STORE_PREFIX)
    } else if backing && index.starts_with(BACKING_INDEX_PREFIX) {
        Some(BACKING_INDEX_PREFIX)
    } else {
        None
    };
    match prefix {
        Some(prefix) => Ok(format!("{prefix}{}", safe_rename_index(&index[prefix.len()..], pattern, replacement)?)),
        None => safe_rename_index(index, pattern, replacement),
    }
}

/// IndexMetaDataGenerations.indexMetaBlobId, and the snapshot's own uuid
/// for repositories from before index metadata deduplication
pub(crate) fn index_meta_blob_id(data: &RepositoryData, snapshot: &SnapshotId, index_id: &str) -> String {
    let identifier = data
        .index_metadata_lookup
        .get(&snapshot.uuid)
        .and_then(|l| l.iter().find(|(i, _)| i == index_id).map(|(_, k)| k.clone()));
    identifier
        .and_then(|k| data.index_metadata_identifiers.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()))
        .unwrap_or_else(|| snapshot.uuid.clone())
}

/// BlobStoreRepository.getSnapshotIndexMetaData
pub(crate) fn snapshot_index_metadata(repo: &FsRepository, data: &RepositoryData, snapshot: &SnapshotId, index_id: &str) -> Result<IndexMetadata, EsException> {
    let blob_id = index_meta_blob_id(data, snapshot, index_id);
    let path = repo.root.join("indices").join(index_id).join(format!("meta-{blob_id}.dat"));
    let failed = |e: String| repository(Some(&repo.name), &format!("failed to read index metadata [{blob_id}]: {e}"), None);
    let blob = fs::read(&path).map_err(blob_io(repo, "failed to read index metadata"))?;
    let body = deserialize(INDEX_METADATA_CODEC, &blob).map_err(|e| failed(format!("{e:?}")))?;
    IndexMetadata::from_snapshot_document(&body).map_err(|e| failed(e.to_string()))
}

/// BlobStoreRepository.getSnapshotGlobalMetadata: the snapshot's global
/// metadata blob, decoded
fn snapshot_global_tree(repo: &FsRepository, id: &SnapshotId) -> Result<es_codec::smile::SmileValue, EsException> {
    let failed = |e: String| repository(Some(&repo.name), &format!("failed to read global metadata for {id}: {e}"), None);
    let blob = fs::read(repo.root.join(format!("meta-{}.dat", id.uuid))).map_err(blob_io(repo, "failed to read global metadata"))?;
    deserialize_tree(GLOBAL_METADATA_CODEC, &blob).map_err(|e| failed(format!("{e:?}")))
}

/// getSnapshotGlobalMetadata, read for restoring the global state
fn snapshot_global_state(repo: &FsRepository, id: &SnapshotId) -> Result<GlobalStateToRestore, EsException> {
    global_state_from_snapshot(&snapshot_global_tree(repo, id)?)
}

/// RestoreService.updateIndexSettings
fn update_index_settings(
    repository: &str,
    id: &SnapshotId,
    mut meta: IndexMetadata,
    change: &BTreeMap<String, SettingRaw>,
    ignore: &[String],
) -> Result<IndexMetadata, EsException> {
    let failure = |msg: String| restore_failure(repository, id, &msg);
    let normalized: BTreeMap<String, SettingRaw> = es_index::settings::normalize_index_prefix(change.clone());
    let soft_deletes = meta.setting("index.soft_deletes.enabled").is_none_or(|v| v == "true");
    if soft_deletes && change.get("index.soft_deletes.enabled").and_then(SettingRaw::as_text).is_some_and(|v| v == "false") {
        return Err(failure("cannot disable setting [index.soft_deletes.enabled] on restore".to_string()));
    }
    if meta.setting("index.store.type") == Some("snapshot") {
        return Err(EsException::not_supported(format!(
            "restoring searchable snapshot index [{}] is not supported yet",
            meta.name
        )));
    }
    let mut keys = Vec::new();
    let mut patterns = Vec::new();
    for ignored in ignore {
        if !is_simple_match_pattern(ignored) {
            if unremovable(ignored) {
                return Err(failure(format!("cannot remove setting [{ignored}] on restore")));
            }
            keys.push(ignored.as_str());
        } else {
            patterns.push(ignored.as_str());
        }
    }
    meta.settings.retain(|k, _| unremovable(k) || (!keys.contains(&k.as_str()) && !patterns.iter().any(|p| glob_match(p, k))));
    for (k, v) in &normalized {
        if UNMODIFIABLE_SETTINGS.contains(&k.as_str()) {
            return Err(failure(format!("cannot modify setting [{k}] on restore")));
        }
        match v {
            SettingRaw::Str(s) => {
                meta.settings.insert(k.clone(), SettingValue::Str(s.clone()));
            }
            SettingRaw::List(l) => {
                meta.settings.insert(k.clone(), SettingValue::List(l.clone()));
            }
            SettingRaw::Null => {
                meta.settings.remove(k);
            }
        }
    }
    meta.settings.remove(VERIFIED_BEFORE_CLOSE);
    Ok(meta)
}

/// What one shard restore reads: where its snapshot's files are.
struct IndexToRestore {
    /// the name in the snapshot
    snapshot_name: String,
    index_id: String,
}

/// BlobStoreRepository.restoreShard: the shard snapshot's files written
/// into `index_dir` (a virtual file from its hash, the others from their
/// part blobs), each checked against its length and checksum.
fn restore_shard_files(
    repo: &FsRepository,
    snapshot: &SnapshotId,
    index_id: &str,
    shard: u32,
    index_dir: &Path,
) -> Result<Vec<(String, i64)>, es_index::engine::BoxErr> {
    let container = repo.root.join("indices").join(index_id).join(shard.to_string());
    let blob = fs::read(container.join(format!("snap-{}.dat", snapshot.uuid)))
        .map_err(|e| format!("failed to read shard snapshot file for [{snapshot}]: {e}", snapshot = snapshot.name))?;
    let body = deserialize(SNAPSHOT_CODEC, &blob).map_err(|e| format!("failed to read shard snapshot: {e:?}"))?;
    let shard_snapshot = ShardSnapshot::from_xcontent(&body).map_err(|e| format!("failed to read shard snapshot: {}", e.reason))?;
    if !shard_snapshot.files.iter().any(|f| f.physical_name.starts_with("segments_")) {
        return Err("Snapshot has no segments file".into());
    }
    let mut written = Vec::with_capacity(shard_snapshot.files.len());
    for f in &shard_snapshot.files {
        let bytes = if f.name.starts_with(VIRTUAL_DATA_BLOB_PREFIX) {
            f.meta_hash.clone()
        } else {
            let mut bytes = Vec::with_capacity(f.length.max(0) as usize);
            for part in 0..f.number_of_parts() {
                bytes.extend(fs::read(container.join(f.part_name(part)))?);
            }
            bytes
        };
        // Store.verify: the length and footer checksum the snapshot recorded
        if bytes.len() as i64 != f.length || computed_checksum(&bytes) != f.checksum {
            return Err(format!(
                "verification failed (hardware problem?) : expected=[{}] actual=[{}] writtenLength=[{}] expectedLength=[{}] (resource={})",
                f.checksum,
                computed_checksum(&bytes),
                bytes.len(),
                f.length,
                f.physical_name
            )
            .into());
        }
        fs::write(index_dir.join(&f.physical_name), &bytes)?;
        written.push((f.physical_name.clone(), f.length));
    }
    Ok(written)
}

/// RestoreInfo
struct RestoreInfo {
    snapshot: String,
    indices: Vec<String>,
    total_shards: i64,
    successful_shards: i64,
}

/// RestoreService.restoreSnapshot through RestoreSnapshotStateTask and the
/// shard recoveries it starts.
fn restore_snapshot(node: &Node, request: &RestoreSnapshotRequest) -> Result<RestoreInfo, EsException> {
    let meta = registered(node, &request.repository)?;
    let repo = create_repository(node, &meta)?;
    let _operations = SNAPSHOT_OPERATIONS.lock().unwrap_or_else(|p| p.into_inner());
    let data = get_repository_data(node, &meta, &repo)?;
    let id = data
        .snapshots
        .iter()
        .find(|s| s.name == request.snapshot)
        .cloned()
        .ok_or_else(|| restore_exception(&request.repository, &request.snapshot, "snapshot does not exist"))?;
    let info = repo.snapshot_info(&id)?;
    validate_snapshot_restorable(request, &id, &info)?;
    // getSnapshotGlobalMetadata: the global state to restore, read (and
    // checked against what this node can restore) before anything changes
    let global_state = if request.include_global_state {
        node.indices_service()?.check_global_state_restorable()?;
        Some(snapshot_global_state(&repo, &id)?)
    } else {
        None
    };
    let mut request_indices: Vec<String> = if request.indices.is_empty() { vec!["*".to_string()] } else { request.indices.clone() };
    // getFeatureStatesToRestore
    let feature_states = feature_states_to_restore(request, &id, &info)?;
    if let Some(feature) = feature_states.first() {
        return Err(EsException::not_supported(format!(
            "[{}:{}] restoring the feature state [{feature}] is not supported yet",
            request.repository, request.snapshot
        )));
    }
    // getDataStreamsToRestore: the data streams the request selects, from
    // the snapshot's global metadata (no system data stream is registered
    // here, so a system one is never restored through a feature state)
    let lenient = IndicesOptions::LENIENT_EXPAND_OPEN_CLOSED;
    let requested_streams = filter_indices(&info.data_streams, &request_indices, &lenient)?;
    let mut streams_to_restore: Vec<SnapshotDataStream> = Vec::new();
    let mut stream_aliases: Vec<DataStreamAliasInfo> = Vec::new();
    if !requested_streams.is_empty() {
        let in_snapshot = snapshot_data_streams(&snapshot_global_tree(&repo, &id)?)?;
        for name in &requested_streams {
            let ds = in_snapshot.streams.iter().find(|s| &s.name == name).ok_or_else(|| {
                EsException::internal(format!("data stream [{name}] of snapshot [{}] is not in its global metadata", id.name))
            })?;
            if !ds.is_system() {
                streams_to_restore.push(ds.clone());
            } else if request_indices.contains(name) {
                return Err(EsException::illegal_argument(format!(
                    "requested system data stream [{name}], but system data streams can only be restored as part of a feature state"
                )));
            }
        }
        if request.include_aliases {
            for alias in &in_snapshot.aliases {
                let copy = intersect_alias(alias, &|d| streams_to_restore.iter().any(|s| s.name == d));
                if !copy.data_streams.is_empty() {
                    stream_aliases.push(copy);
                }
            }
        }
    }
    // validateDataStreamTemplatesExistAndWarnIfMissing
    if !streams_to_restore.is_empty() {
        let mut patterns = node.indices_service()?.data_stream_template_patterns();
        if let Some(state) = &global_state {
            patterns.extend(snapshot_data_stream_template_patterns(&state.customs));
        }
        for ds in &streams_to_restore {
            if !patterns.iter().any(|p| es_data::glob::glob_match(p, &ds.name)) {
                es_data::header_warning::add_warning(&format!(
                    "Snapshot [default:{}:{}/{}] contains data stream [{}] but custer does not have a matching index template. This will cause \
                     rollover to fail until a matching index template is created",
                    request.repository, id.name, id.uuid, ds.name
                ));
            }
        }
    }
    // the data streams' backing and failure store indices in their place
    request_indices.retain(|i| !streams_to_restore.iter().any(|s| &s.name == i));
    let backing: Vec<String> = streams_to_restore.iter().flat_map(|s| s.backing_indices()).collect();
    let failure: Vec<String> = streams_to_restore.iter().flat_map(|s| s.failure_indices()).collect();
    for set in [&backing, &failure] {
        let ordered = JavaHashSet::from_collection(set.iter().map(String::as_str));
        request_indices.extend(ordered.iter().map(str::to_string));
    }
    // system indices come from feature states only
    let system_in_snapshot: Vec<&String> = info.feature_states.iter().flat_map(|f| f.indices.iter()).collect();
    let mut explicit = JavaHashSet::from_collection(request_indices.iter().map(String::as_str));
    let names: Vec<String> = explicit.iter().map(str::to_string).collect();
    for name in names {
        if !system_in_snapshot.iter().any(|s| **s == name) {
            explicit.remove(&name);
        }
    }
    if !explicit.is_empty() {
        let list: Vec<&str> = explicit.iter().collect();
        return Err(EsException::illegal_argument(format!(
            "requested system indices [{}], but system indices can only be restored as part of a feature state",
            list.join(", ")
        )));
    }
    let available: Vec<String> = info.indices.iter().filter(|i| !system_in_snapshot.contains(i)).cloned().collect();
    let requested = filter_indices(&available, &request_indices, &request.indices_options)?;
    // renamedIndices: a HashMap of the new names
    let mut renamed: Vec<(String, IndexToRestore)> = Vec::new();
    for index in &requested {
        let new_name = rename_data_stream_index(index, request, backing.contains(index), failure.contains(index))?;
        let index_id = data
            .indices
            .iter()
            .find(|i| i.name == *index)
            .map(|i| i.id.clone())
            .ok_or_else(|| EsException::illegal_argument(format!("Unknown index {index}")))?;
        if let Some((_, previous)) = renamed.iter().find(|(n, _)| *n == new_name) {
            return Err(restore_exception(
                &request.repository,
                &request.snapshot,
                &format!("indices [{index}] and [{}] are renamed into the same index [{new_name}]", previous.snapshot_name),
            ));
        }
        renamed.push((new_name, IndexToRestore { snapshot_name: index.clone(), index_id }));
    }
    // new HashMap<>() filled in the selection's order
    let mut order = JavaHashSet::new();
    for (n, _) in &renamed {
        order.insert(n);
    }
    let ordered: Vec<&(String, IndexToRestore)> =
        order.iter().map(|n| renamed.iter().find(|(r, _)| r == n).expect("same names")).collect();

    // restore_over_existing: the cluster's data streams of the restored
    // names are deleted with their indices, then restored from the snapshot
    let indices_service = node.indices_service()?;
    let mut streams_over: Vec<String> = Vec::new();
    let mut replaced_indices: Vec<String> = Vec::new();
    if request.restore_over_existing {
        let current = indices_service.data_streams()?;
        for ds in &streams_to_restore {
            if let Some(name) = indices_service.data_stream_to_restore_over(&ds.name)? {
                let existing = current.streams.iter().find(|s| s.name == name).expect("checked");
                replaced_indices.extend(existing.indices.iter().chain(&existing.failure_indices).cloned());
                streams_over.push(name);
            }
        }
    }
    let stream_owned: Vec<&String> = backing.iter().chain(&failure).collect();

    // RestoreSnapshotStateTask.execute
    let restore_uuid = random_base64_uuid();
    let version = crate::index_versions::to_release_version(info.version_id);
    let mut targets = Vec::with_capacity(ordered.len());
    let mut total_shards = 0i64;
    for (new_name, index) in &ordered {
        let original = snapshot_index_metadata(&repo, &data, &id, &index.index_id)?;
        let snapshot_meta =
            update_index_settings(&request.repository, &id, original, &request.index_settings, &request.ignore_index_settings)?;
        // checkPartial: the index's shards all made it into the snapshot
        if info.shard_failures.iter().any(|f| f.index == index.snapshot_name) {
            if request.partial {
                return Err(EsException::not_supported(format!(
                    "partially restoring index [{}], which has failed shards in the snapshot, is not supported yet",
                    index.snapshot_name
                )));
            }
            return Err(restore_failure(
                &request.repository,
                &id,
                &format!("index [{}] wasn't fully snapshotted - cannot restore", index.snapshot_name),
            ));
        }
        // an index of a data stream restored over is deleted first
        let replaced = replaced_indices.contains(new_name);
        let current = if replaced { None } else { indices_service.get(new_name).map(|svc| svc.metadata()) };
        let mut updated = match &current {
            None => {
                if replaced {
                    // its name was the deleted index's
                } else if indices_service.foreign().contains_key(new_name.as_str()) {
                    return Err(EsException::not_supported(format!(
                        "restoring over index [{new_name}], which this node serves read-only, is not supported yet"
                    )));
                } else {
                    // ensureValidIndexName, then restoreToCreateNewIndex
                    indices_service.validate_new_index_name(new_name)?;
                }
                let mut m = snapshot_meta.clone();
                m.state = IndexState::Open;
                m.name = new_name.clone();
                m.settings.insert("index.uuid".to_string(), SettingValue::Str(random_base64_uuid()));
                m
            }
            Some(current) => {
                // validateExistingClosedIndex (an open index is restored
                // over only when the request asks to)
                if current.state != IndexState::Close {
                    // a data stream's index is restored over with its data
                    // stream only
                    if request.restore_over_existing && !stream_owned.contains(&new_name) {
                        // validateExistingOpenIndexForRestore (no
                        // resharding, snapshot or other restore of it runs
                        // here at the same time)
                        if request.partial {
                            return Err(restore_failure(
                                &request.repository,
                                &id,
                                &format!("cannot restore partial index [{new_name}] because such index already exists"),
                            ));
                        }
                        restore_over_existing_index(&snapshot_meta, current)
                    } else {
                        return Err(restore_failure(
                            &request.repository,
                            &id,
                            &format!(
                                "cannot restore index [{new_name}] because an open index with same name already exists in the cluster. \
                                 Either close or delete the existing index or restore the index under a different name by providing \
                                 a rename pattern and replacement name"
                            ),
                        ));
                    }
                } else {
                    restore_over_existing_index(&snapshot_meta, current)
                }
            }
        };
        if !request.include_aliases && !snapshot_meta.aliases.is_empty() && !snapshot_meta.system {
            match &current {
                // removeAllAliases, then the existing index's aliases
                Some(current) => updated.aliases = current.aliases.clone(),
                None => updated.aliases.clear(),
            }
        } else {
            // ensureNoAliasNameConflicts
            for alias in snapshot_meta.aliases.keys() {
                if let Some((_, conflicting)) = ordered.iter().find(|(n, _)| n == alias) {
                    return Err(restore_failure(
                        &request.repository,
                        &id,
                        &format!(
                            "cannot rename index [{}] into [{alias}] because of conflict with an alias with the same name",
                            index_id_text(&conflicting.snapshot_name, &conflicting.index_id)
                        ),
                    ));
                }
            }
        }
        // ProjectMetadata.Builder.put(indexMetadata, incrementVersion = true)
        updated.version += 1;
        total_shards += updated.number_of_shards() as i64;
        let source = SnapshotSource {
            restore_uuid: restore_uuid.clone(),
            repository: request.repository.clone(),
            snapshot: id.name.clone(),
            version: version.clone(),
            version_id: info.version_id,
            snapshot_uuid: id.uuid.clone(),
            index: index.snapshot_name.clone(),
            index_id: index.index_id.clone(),
        };
        targets.push((updated, source));
    }
    let by_name: BTreeMap<&str, &IndexToRestore> = ordered.iter().map(|(n, i)| (n.as_str(), i)).collect();
    let mut fill = |name: &str, shard: u32, dir: &Path| -> Result<Vec<(String, i64)>, es_index::engine::BoxErr> {
        let index = by_name.get(name).ok_or("not a restored index")?;
        restore_shard_files(&repo, &id, &index.index_id, shard, dir)
    };
    // the data streams' renames (String.replaceAll)
    let renamer = |name: &str| -> Result<String, EsException> {
        match (&request.rename_pattern, &request.rename_replacement) {
            (Some(pattern), Some(replacement)) => safe_rename_index(name, pattern, replacement),
            _ => Ok(name.to_string()),
        }
    };
    let rename: Option<&dyn Fn(&str) -> Result<String, EsException>> =
        if request.rename_pattern.is_some() && request.rename_replacement.is_some() { Some(&renamer) } else { None };
    // applyDataStreamRestores' alias merges, checked before anything changes
    indices_service.check_data_stream_alias_restores(&stream_aliases, rename, &streams_over)?;
    if !streams_over.is_empty() {
        indices_service.delete_data_streams(&streams_over)?;
    }
    if !targets.is_empty() {
        indices_service.restore_indices(targets, &mut fill)?;
    }
    // applyDataStreamRestores (updateDataStream: renamed, on the restored
    // indices)
    let mut restored_streams = Vec::with_capacity(streams_to_restore.len());
    for ds in &streams_to_restore {
        let indices = ds.backing_indices().iter().map(|i| rename_data_stream_index(i, request, true, false)).collect::<Result<_, _>>()?;
        let failure_indices =
            ds.failure_indices().iter().map(|i| rename_data_stream_index(i, request, false, true)).collect::<Result<_, _>>()?;
        restored_streams.push(DataStreamToRestore { name: renamer(&ds.name)?, snapshot: ds.clone(), indices, failure_indices });
    }
    indices_service.restore_data_streams(&restored_streams, &stream_aliases, rename)?;
    // applyGlobalStateRestore
    if let Some(state) = &global_state {
        indices_service.restore_global_state(state)?;
        // the restored persistent tasks assigned and run
        crate::health_node::assign_and_run(node)?;
    }
    Ok(RestoreInfo {
        snapshot: id.name.clone(),
        indices: ordered.iter().map(|(n, _)| n.clone()).collect(),
        total_shards,
        successful_shards: total_shards,
    })
}

/// IndexId.toString
fn index_id_text(name: &str, id: &str) -> String {
    format!("[{name}/{id}]")
}

/// RestoreService.restoreOverExistingIndex
fn restore_over_existing_index(snapshot: &IndexMetadata, current: &IndexMetadata) -> IndexMetadata {
    let mut m = snapshot.clone();
    m.state = IndexState::Open;
    m.version = snapshot.version.max(1 + current.version);
    m.mapping_version = snapshot.mapping_version.max(1 + current.mapping_version);
    m.settings_version = snapshot.settings_version.max(1 + current.settings_version);
    m.aliases_version = snapshot.aliases_version.max(1 + current.aliases_version);
    m.name = current.name.clone();
    m.settings.insert("index.uuid".to_string(), SettingValue::Str(current.uuid().to_string()));
    m.settings.insert("index.history.uuid".to_string(), SettingValue::Str(random_base64_uuid()));
    let max_current = current.primary_terms.iter().copied().max().unwrap_or(0);
    for term in &mut m.primary_terms {
        *term = (*term).max(max_current);
    }
    m
}

/// RestoreService.validateSnapshotRestorable
fn validate_snapshot_restorable(request: &RestoreSnapshotRequest, id: &SnapshotId, info: &SnapshotInfo) -> Result<(), EsException> {
    if !matches!(info.state, SnapshotState::Success | SnapshotState::Partial) {
        return Err(restore_failure(&request.repository, id, &format!("unsupported snapshot state [{}]", info.state.name())));
    }
    if info.version_id > crate::index_versions::CURRENT_ID {
        return Err(restore_failure(
            &request.repository,
            id,
            &format!(
                "the snapshot was created with version [{}] which is higher than the version of this node [{}]",
                crate::index_versions::to_release_version(info.version_id),
                crate::index_versions::CURRENT_RELEASE
            ),
        ));
    }
    if request.include_global_state && info.include_global_state == Some(false) {
        return Err(restore_failure(
            &request.repository,
            id,
            "cannot restore global state since the snapshot was created without global state",
        ));
    }
    Ok(())
}

/// RestoreService.getFeatureStatesToRestore: the names of the feature
/// states to restore
fn feature_states_to_restore(request: &RestoreSnapshotRequest, id: &SnapshotId, info: &SnapshotInfo) -> Result<Vec<String>, EsException> {
    let in_snapshot: Vec<&str> = info.feature_states.iter().map(|f| f.feature_name.as_str()).collect();
    let requested = &request.feature_states;
    let states: Vec<String> = if requested.is_empty() {
        if request.include_global_state {
            in_snapshot.iter().map(|s| s.to_string()).collect()
        } else {
            Vec::new()
        }
    } else if requested.len() == 1 && requested[0].eq_ignore_ascii_case(NO_FEATURE_STATES_VALUE) {
        Vec::new()
    } else {
        let set = JavaHashSet::from_collection(requested.iter().map(String::as_str));
        if set.contains(NO_FEATURE_STATES_VALUE) {
            let list: Vec<&str> = set.iter().collect();
            return Err(restore_failure(
                &request.repository,
                id,
                &format!(
                    "the feature_states value [{NO_FEATURE_STATES_VALUE}] indicates that no feature states should be restored, \
                     but other feature states were requested: [{}]",
                    list.join(", ")
                ),
            ));
        }
        let missing: Vec<&str> = set.iter().filter(|s| !in_snapshot.contains(s)).collect();
        if !missing.is_empty() {
            return Err(restore_failure(
                &request.repository,
                id,
                &format!("requested feature states [[{}]] are not present in snapshot", missing.join(", ")),
            ));
        }
        set.iter().map(str::to_string).collect()
    };
    let not_here: Vec<&str> =
        states.iter().map(String::as_str).filter(|s| !crate::features::FEATURES.iter().any(|(f, _)| f == s)).collect();
    if !not_here.is_empty() {
        return Err(restore_failure(
            &request.repository,
            id,
            &format!(
                "requested feature states [{}] are present in snapshot but those features are not installed on the current master node",
                not_here.join(", ")
            ),
        ));
    }
    Ok(states)
}

/// RestRestoreSnapshotAction: POST /_snapshot/{repository}/{snapshot}/_restore
pub fn restore_snapshot_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let repository = req.param("repository").unwrap_or_default();
    let snapshot = req.param("snapshot").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let mut request = RestoreSnapshotRequest::new(repository, snapshot);
    let wait_for_completion = req.param_as_bool("wait_for_completion", false)?;
    if req.has_content() {
        let (root, _) = es_data::json::parse_prefix(req.content()).map_err(body_parse_error)?;
        let Value::Object(source) = to_value(&root) else {
            return Err(EsException::not_supported("a restore request body that is not an object is not supported yet"));
        };
        request.source(&source)?;
    }
    req.finish_prepare()?;
    request.validate()?;
    let info = restore_snapshot(node, &request)?;
    // TransportRestoreSnapshotAction: without waiting, the answer is the
    // restore's start, complete only when it had no shards to recover
    // (RestToXContentListener answers 200 either way)
    if !wait_for_completion && info.total_shards > 0 {
        return Ok(Response::json(200, r#"{"accepted":true}"#.to_string()));
    }
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.start_object(Some("snapshot"));
    b.field_str("snapshot", &info.snapshot);
    b.start_array("indices");
    for index in &info.indices {
        b.value_str(index);
    }
    b.end_array();
    b.start_object(Some("shards"));
    b.field_i64("total", info.total_shards);
    b.field_i64("failed", info.total_shards - info.successful_shards);
    b.field_i64("successful", info.successful_shards);
    b.end_object();
    b.end_object();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_follow_java_replacement_syntax() {
        assert_eq!(safe_rename_index("logs-1", "(.+)", "restored-$1").unwrap(), "restored-logs-1");
        assert_eq!(safe_rename_index("logs-1", "logs", "x").unwrap(), "x-1");
        assert_eq!(safe_rename_index("abc", "z", "x").unwrap(), "abc");
        assert_eq!(safe_rename_index("ab", "(a)(b)", "$2$1\\$").unwrap(), "ba$");
        assert_eq!(safe_rename_index("ab", "(a)", "$12").unwrap(), "a2b");
        assert!(safe_rename_index("ab", "(a)", "$").is_err());
        assert!(safe_rename_index("ab", "\\w+", "x").is_err());
    }

    #[test]
    fn filter_indices_follows_the_selection() {
        let available: Vec<String> = ["a1", "a2", "b1"].iter().map(|s| s.to_string()).collect();
        let strict = STRICT_EXPAND_OPEN_FAILURE_NO_SELECTORS;
        let sel = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut got = filter_indices(&available, &sel(&["a*"]), &strict).unwrap();
        got.sort();
        assert_eq!(got, ["a1", "a2"]);
        assert_eq!(filter_indices(&available, &sel(&["_all"]), &strict).unwrap(), available);
        assert!(filter_indices(&available, &sel(&["zz"]), &strict).is_err());
        let mut got = filter_indices(&available, &sel(&["-a1"]), &strict).unwrap();
        got.sort();
        assert_eq!(got, ["a2", "b1"]);
    }
}
