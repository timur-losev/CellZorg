// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestPutRepositoryAction.java,
//     RestGetRepositoriesAction.java, RestDeleteRepositoryAction.java,
//     RestVerifyRepositoryAction.java, RestCleanupRepositoryAction.java
//   action/admin/cluster/repositories/put/PutRepositoryRequest.java (source,
//     validate), get/TransportGetRepositoriesAction.java,
//     get/GetRepositoriesResponse.java, verify/VerifyRepositoryResponse.java,
//     cleanup/TransportCleanupRepositoryAction.java,
//     cleanup/CleanupRepositoryResponse.java
//   repositories/RepositoriesService.java (registerRepository,
//     validatePutRepositoryRequest, createRepository,
//     throwRepositoryTypeDoesNotExists, validateRepositoryName, isReadOnly,
//     rejectInvalidReadonlyFlagChange, canUpdateInPlace, verifyRepository,
//     getRepositoriesThrottlingStats)
//   repositories/ResolvedRepositories.java (resolve)
//   repositories/RepositoryCleanupResult.java, RepositoriesStats.java
//     (SnapshotStats.toXContent)
//   repositories/fs/FsRepository.java (the location, path.repo, chunk_size)
//   repositories/blobstore/BlobStoreRepository.java (the settings its
//     constructor reads, startVerification, verify, endVerification,
//     latestIndexBlobId, getRepositoryData's generation tracking,
//     canUpdateInPlace, createSnapshotsDeletion, runCleanup, staleRootBlobs)
//   common/blobstore/fs/FsBlobStore.java, FsBlobContainer.java (directories
//     created for writable stores, atomic writes through "pending-" blobs,
//     listing a missing directory as empty)
//   cluster/metadata/RepositoryMetadata.java (the response layout)
//   env/Environment.java (path.repo), core/PathUtils.java (get(roots, path))
//   snapshots/SnapshotsServiceUtils.java (ensureNotReadOnly)
//   rest/action/admin/cluster/RestDeleteSnapshotAction.java,
//     action/admin/cluster/snapshots/delete/DeleteSnapshotRequest.java
//     (validate), snapshots/SnapshotDeletionStartBatcher.java
//     (resolveCompletedSnapshots, the unmatched-name failure),
//     snapshots/SnapshotMissingException.java, SnapshotException.java
//
// Snapshot repositories: registering, listing, verifying, cleaning up and
// removing them. The node implements the shared file system type ("fs"),
// rooted under path.repo. A repository's root (its latest index-N blob,
// repository_data.rs) is read here; snapshots are listed (snapshots.rs) and
// created (snapshot_create.rs); deleting snapshots that exist, and a
// cleanup with anything to remove, answer feature_not_supported
// (DIVERGENCES D-0062).
//
// The repositories a cluster state lists are instantiated per request from
// their metadata (Elasticsearch keeps live instances per cluster state).
// A snapshot runs within its request, so no repository is in use between
// requests, the throttling stats stay zero, and the cluster setting repositories.default_repository
// (not supported by this node) is always empty.
//
// JVM artifact: the SubscribableListener chains and the SNAPSHOT thread pool
// sequence blocking file operations; here they run in order on the
// request's thread.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use es_codec::index_metadata::SettingValue;
use es_codec::settings_tree::flatten;
use es_index::byte_size::{parse_bytes_size_value, ByteSizeValue, Unit};
use es_index::errors::{repository, repository_missing, repository_verification, EsException};
use es_index::repositories_metadata::{RepositoryMetadata, RepositorySettings, EMPTY_REPO_GEN, UNKNOWN_REPO_GEN};
use es_index::repository_data::{RepositoryData, SnapshotId};
use es_index::snapshot_info::SnapshotInfo;
use es_index::settings::{parse_bool_setting, parse_int_setting};
use es_index::stats::XContentBuilder;
use es_index::uuids::random_base64_uuid;
use serde_json::Value;

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::string;
use crate::rest::RestRequest;
use crate::settings_xcontent::to_xcontent_nullable;

/// The repository types of the default distribution's modules this node
/// does not implement (repository-url, repository-s3, repository-azure,
/// repository-gcs).
const UNSUPPORTED_TYPES: [&str; 4] = ["url", "s3", "azure", "gcs"];

/// Strings.INVALID_FILENAME_CHARS as their toString prints them
const INVALID_FILENAME_CHARS: &str = r#"[' ','"','*',',','/','<','>','?','\','|']"#;

/// ResolvedRepositories.ALL_PATTERN
pub(crate) const ALL_PATTERN: &str = "_all";

// ------------------------------------------------------------ the fs type

/// An FsRepository over its blob store.
pub(crate) struct FsRepository {
    pub(crate) name: String,
    /// the location resolved against path.repo
    pub(crate) root: PathBuf,
    /// BlobStoreRepository.isReadOnly
    pub(crate) read_only: bool,
    /// BlobStoreRepository.COMPRESS_SETTING
    pub(crate) compress: bool,
    /// BlobStoreRepository.SUPPORT_URL_REPO (index.latest is written)
    pub(crate) support_url_repo: bool,
    /// FsRepository.chunkSize (CHUNK_SIZE_SETTING, unbounded by default)
    pub(crate) chunk_size: i64,
}


/// RepositoriesService.isReadOnly: Settings.getAsBoolean("readonly", null)
fn is_read_only(settings: &RepositorySettings) -> Result<bool, EsException> {
    match settings.get("readonly") {
        Some(Some(SettingValue::Str(v))) => parse_bool_setting(v),
        Some(Some(SettingValue::List(l))) => parse_bool_setting(&l.join(",")),
        _ => Ok(false),
    }
}

/// A setting's text as Settings.get gives it (a list prints as its
/// toString).
fn text<'a>(settings: &'a RepositorySettings, key: &str) -> Option<std::borrow::Cow<'a, str>> {
    match settings.get(key) {
        Some(Some(SettingValue::Str(s))) => Some(s.as_str().into()),
        Some(Some(SettingValue::List(l))) => Some(format!("[{}]", l.join(", ")).into()),
        _ => None,
    }
}

/// Setting.boolSetting(key, default).get(settings)
fn bool_setting(settings: &RepositorySettings, key: &str, default: bool) -> Result<bool, EsException> {
    text(settings, key).map_or(Ok(default), |v| parse_bool_setting(&v))
}

/// Setting.byteSizeSetting(key, ...).get(settings): a parse failure becomes
/// an IllegalArgumentException with its message, bounds fail on their own.
fn byte_size_setting(
    settings: &RepositorySettings,
    key: &str,
    bounds: Option<(ByteSizeValue, ByteSizeValue)>,
) -> Result<Option<ByteSizeValue>, EsException> {
    let Some(v) = text(settings, key) else { return Ok(None) };
    let value = parse_bytes_size_value(&v, key).map_err(|e| EsException::illegal_argument(e.reason.clone()).with_cause(e))?;
    if let Some((min, max)) = bounds {
        if value.bytes < min.bytes {
            return Err(EsException::illegal_argument(format!(
                "failed to parse value [{v}] for setting [{key}], must be >= [{}]",
                min.string_rep()
            )));
        }
        if value.bytes > max.bytes {
            return Err(EsException::illegal_argument(format!(
                "failed to parse value [{v}] for setting [{key}], must be <= [{}]",
                max.string_rep()
            )));
        }
    }
    Ok(Some(value))
}

fn size(n: i64, unit: Unit) -> ByteSizeValue {
    ByteSizeValue::of(n, unit).expect("a valid size")
}

/// Path.normalize: `.` dropped, `..` removing the name before it.
fn normalize(p: &Path) -> PathBuf {
    let mut out: Vec<Component> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                _ => out.push(c),
            },
            other => out.push(other),
        }
    }
    out.iter().collect()
}

/// Path.startsWith: whole names (case-insensitive on Windows, as
/// WindowsPath compares them).
fn starts_with(path: &Path, root: &Path) -> bool {
    let mut p = path.components();
    for r in root.components() {
        let Some(c) = p.next() else { return false };
        let (a, b) = (c.as_os_str().to_string_lossy(), r.as_os_str().to_string_lossy());
        let same = if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b };
        if !same {
            return false;
        }
    }
    true
}

/// Environment.resolveRepoDir (PathUtils.get(roots, path)): the location
/// resolved against the first path.repo root that contains it.
fn resolve_repo_dir(repo_dirs: &[PathBuf], location: &str) -> Option<PathBuf> {
    for root in repo_dirs {
        let normalized_root = normalize(root);
        let path = normalize(&normalized_root.join(location));
        if starts_with(&path, &normalized_root) {
            return Some(path);
        }
    }
    None
}

/// path.repo (Environment): each entry absolute and normalized.
pub fn repo_dirs(value: &str) -> Vec<PathBuf> {
    // Settings.getAsList: comma-delimited, trimmed
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p = Path::new(s);
            let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf()) };
            normalize(&abs)
        })
        .collect()
}

/// The fs factory: BlobStoreRepository's constructor, then FsRepository's.
fn fs_repository(node: &Node, meta: &RepositoryMetadata) -> Result<FsRepository, EsException> {
    let s = &meta.settings;
    let name = meta.name.as_str();
    // BlobStoreRepository(...)
    let compress = bool_setting(s, "compress", true)?;
    let support_url_repo = bool_setting(s, "support_url_repo", true)?;
    byte_size_setting(s, "max_snapshot_bytes_per_sec", None)?;
    byte_size_setting(s, "max_restore_bytes_per_sec", None)?;
    let read_only = is_read_only(s)?;
    if text(s, "cache_repository_data").is_some() {
        // a DeprecatedWarning setting: Elasticsearch answers with a warning
        // header, which this node cannot send
        return Err(EsException::not_supported(
            "the repository setting [cache_repository_data] is not supported yet: it is deprecated and its deprecation warning cannot be sent",
        ));
    }
    byte_size_setting(s, "io_buffer_size", Some((size(8, Unit::Kb), size(16, Unit::Mb))))?;
    if let Some(v) = text(s, "max_number_of_snapshots") {
        parse_int_setting(&v, 1, i64::from(i32::MAX), "max_number_of_snapshots")?;
    }
    // FsRepository(...): repositories.fs.location falls back to location
    let location = text(s, "repositories.fs.location").or_else(|| text(s, "location")).unwrap_or_default();
    if location.is_empty() {
        return Err(repository(Some(name), "missing location", None));
    }
    let repo_dirs = &node.settings.repo_dirs;
    let Some(root) = resolve_repo_dir(repo_dirs, &location) else {
        let msg = if repo_dirs.is_empty() {
            format!("location [{location}] doesn't match any of the locations specified by path.repo because this setting is empty")
        } else {
            format!("location [{location}] doesn't match any of the locations specified by path.repo")
        };
        return Err(repository(Some(name), &msg, None));
    };
    let mut chunk_size = i64::MAX;
    if text(s, "chunk_size").is_some() {
        let bounds = Some((ByteSizeValue::of(5, Unit::Bytes)?, ByteSizeValue::of(i64::MAX, Unit::Bytes)?));
        if let Some(v) = byte_size_setting(s, "chunk_size", bounds)? {
            chunk_size = v.bytes;
        }
    }
    Ok(FsRepository { name: name.to_string(), root, read_only, compress, support_url_repo, chunk_size })
}

/// RepositoriesService.createRepository: the type's factory, its failures
/// wrapped; an unregistered type does not exist.
pub(crate) fn create_repository(node: &Node, meta: &RepositoryMetadata) -> Result<FsRepository, EsException> {
    match meta.repo_type.as_str() {
        "fs" => fs_repository(node, meta).map_err(|e| repository(Some(&meta.name), "failed to create repository", Some(e))),
        t if UNSUPPORTED_TYPES.contains(&t) => {
            Err(EsException::not_supported(format!("the snapshot repository type [{t}] is not supported yet")))
        }
        t => Err(repository(Some(&meta.name), &format!("repository type [{t}] does not exist for project [default]"), None)),
    }
}

pub(crate) fn io_cause(e: std::io::Error) -> EsException {
    EsException::java("i_o_exception", e.to_string())
}

impl FsRepository {
    /// FsBlobStore(path, readOnly) then blobContainer(path): a writable
    /// store creates its directories.
    pub(crate) fn container(&self, sub: Option<&str>) -> Result<PathBuf, std::io::Error> {
        let dir = match sub {
            Some(s) => self.root.join(s),
            None => self.root.clone(),
        };
        if !self.read_only {
            fs::create_dir_all(&dir)?;
        }
        Ok(dir)
    }

    /// FsBlobContainer.writeBlobAtomic: a "pending-" temporary blob moved
    /// into place; an existing blob fails.
    pub(crate) fn write_blob_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), std::io::Error> {
        Self::write_blob_atomic_as(dir, name, bytes, true)
    }

    /// FsBlobContainer.writeBlobAtomic(..., failIfAlreadyExists): without
    /// the flag the move replaces an existing blob.
    pub(crate) fn write_blob_atomic_as(dir: &Path, name: &str, bytes: &[u8], fail_if_exists: bool) -> Result<(), std::io::Error> {
        let target = dir.join(name);
        if fail_if_exists && target.exists() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, target.display().to_string()));
        }
        let tmp = dir.join(format!("pending-{name}-{}", random_base64_uuid()));
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &target)
    }

    /// FsBlobContainer.writeBlob with failIfAlreadyExists
    pub(crate) fn write_blob(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), std::io::Error> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name))?;
        f.write_all(bytes)
    }

    /// BlobStoreRepository.startVerification: a read-only repository is
    /// only listed; otherwise a seed is written to tests-<seed>/master.dat.
    fn start_verification(&self) -> Result<String, EsException> {
        let fail = |e: std::io::Error| repository_verification(&self.name, "path  is not accessible on master node", Some(io_cause(e)));
        if self.read_only {
            self.latest_index_blob_id_io().map_err(fail)?;
            return Ok("read-only".into());
        }
        let seed = random_base64_uuid();
        let dir = self.container(Some(&format!("tests-{seed}"))).map_err(fail)?;
        Self::write_blob_atomic(&dir, "master.dat", seed.as_bytes()).map_err(fail)?;
        Ok(seed)
    }

    /// BlobStoreRepository.verify on this node
    fn verify(&self, seed: &str, node_id: &str, node_name: &str) -> Result<(), EsException> {
        if self.read_only {
            return self.latest_index_blob_id_io().map(|_| ()).map_err(|e| {
                repository_verification(&self.name, &format!("path  is not accessible on node {{{node_name}}}{{{node_id}}}"), Some(io_cause(e)))
            });
        }
        let store = format!("store location [{}] is not accessible on the node [{{{node_name}}}{{{node_id}}}]", self.root.display());
        let dir = self.container(Some(&format!("tests-{seed}"))).map_err(|e| repository_verification(&self.name, &store, Some(io_cause(e))))?;
        Self::write_blob(&dir, &format!("data-{node_id}.dat"), seed.as_bytes())
            .map_err(|e| repository_verification(&self.name, &store, Some(io_cause(e))))?;
        match fs::read(dir.join("master.dat")) {
            Ok(bytes) => {
                let read = String::from_utf8_lossy(&bytes);
                if read != seed {
                    return Err(repository_verification(
                        &self.name,
                        &format!("Seed read from master.dat was [{read}] but expected seed [{seed}]"),
                        None,
                    ));
                }
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(repository_verification(
                &self.name,
                &format!(
                    "a file written by master to the store [{}] cannot be accessed on the node [{{{node_name}}}{{{node_id}}}]. This might indicate that the store [{}] is not shared between this node and the master node or that permissions on the store don't allow reading files written by the master node",
                    self.root.display(),
                    self.root.display()
                ),
                Some(io_cause(e)),
            )),
            Err(e) => Err(repository_verification(&self.name, "Failed to verify repository", Some(io_cause(e)))),
        }
    }

    /// BlobStoreRepository.endVerification: the test container deleted.
    fn end_verification(&self, seed: &str) -> Result<(), EsException> {
        if self.read_only {
            return Ok(());
        }
        let dir = self.root.join(format!("tests-{seed}"));
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(repository_verification(&self.name, "cannot delete test data at ", Some(io_cause(e)))),
        }
    }

    /// FsBlobContainer.listBlobsByPrefix(prefix) over the root: the regular
    /// files; a missing directory holds none.
    pub(crate) fn root_blobs(&self, prefix: &str) -> Result<Vec<(String, u64)>, std::io::Error> {
        let entries = match fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) {
                continue;
            }
            match entry.metadata() {
                Ok(m) if m.is_file() => out.push((name, m.len())),
                _ => {}
            }
        }
        Ok(out)
    }

    /// BlobStoreRepository.latestIndexBlobId: the highest N of the index-N
    /// blobs, -1 for none.
    fn latest_index_blob_id_io(&self) -> Result<i64, std::io::Error> {
        let mut latest = EMPTY_REPO_GEN;
        for (name, _) in self.root_blobs("index-")? {
            if let Ok(n) = name["index-".len()..].parse::<i64>() {
                latest = latest.max(n);
            }
        }
        Ok(latest)
    }

    /// BlobStoreRepository.getRepositoryData: the latest index-N blob read
    /// (RepositoryData.EMPTY for none).
    fn repository_data(&self) -> Result<RepositoryData, EsException> {
        let gen_id = self.latest_index_blob_id_io().map_err(|e| {
            repository(Some(&self.name), "Could not determine repository generation from root blobs", Some(io_cause(e)))
        })?;
        if gen_id == EMPTY_REPO_GEN {
            return Ok(RepositoryData::empty());
        }
        let read = |e: EsException| repository(Some(&self.name), "could not read repository data from index blob", Some(e));
        let body = fs::read(self.root.join(format!("index-{gen_id}"))).map_err(|e| read(io_cause(e)))?;
        es_index::repository_data::from_json(&body, gen_id).map_err(read)
    }

    /// BlobStoreRepository.getSnapshotInfo: SNAPSHOT_FORMAT read from the
    /// snap-<uuid>.dat blob.
    pub(crate) fn snapshot_info(&self, id: &SnapshotId) -> Result<SnapshotInfo, EsException> {
        use es_index::blob_store_format::{deserialize, BlobFormatError, SNAPSHOT_CODEC};
        // SnapshotException: "[repo:name/uuid] msg"
        let failed = |msg: &str, status: u16, error_type: &str, cause: EsException| {
            EsException::new(error_type, format!("[{}:{}/{}] {msg}", self.name, id.name, id.uuid), status).with_cause(cause)
        };
        let path = self.root.join(format!("snap-{}.dat", id.uuid));
        let blob = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cause = EsException::java("no_such_file_exception", path.display().to_string());
                return Err(failed("is missing", 404, "snapshot_missing_exception", cause));
            }
            Err(e) => return Err(failed(&format!("failed to get snapshot info{}/{}", id.name, id.uuid), 500, "snapshot_exception", io_cause(e))),
        };
        // the blob's own failures are IOExceptions
        let body = deserialize(SNAPSHOT_CODEC, &blob).map_err(|e| {
            let cause = match e {
                BlobFormatError::Corrupt(m) => EsException::new("corrupt_state_exception", m, 500),
                BlobFormatError::Content(m) => EsException::java("i_o_exception", m),
            };
            failed(&format!("failed to get snapshot info{}/{}", id.name, id.uuid), 500, "snapshot_exception", cause)
        })?;
        SnapshotInfo::from_xcontent(&body).map_err(|e| failed("Snapshot could not be read", 500, "snapshot_exception", e))
    }
}

/// Repository.getRepositoryData through the registered repository: a
/// writable repository whose generation the cluster state does not know
/// yet records the generation it found (initializeRepoGenerationTracking).
pub(crate) fn get_repository_data(node: &Node, meta: &RepositoryMetadata, repo: &FsRepository) -> Result<RepositoryData, EsException> {
    let data = repo.repository_data()?;
    if meta.generation == UNKNOWN_REPO_GEN && !repo.read_only {
        node.indices_service()?.initialize_repository_generation(&meta.name, data.gen_id)?;
    }
    Ok(data)
}

/// RepositoriesService.verifyRepository on this one-node cluster: the
/// nodes that verified it.
fn verify_repository(node: &Node, repo: &FsRepository) -> Result<(), EsException> {
    let token = repo.start_verification()?;
    let verified = repo.verify(&token, &node.local.id, &node.local.name);
    if let Err(e) = verified {
        let mut e = e;
        if let Err(inner) = repo.end_verification(&token) {
            e.suppressed.push(inner);
        }
        return Err(e);
    }
    repo.end_verification(&token)
}

// ------------------------------------------------------------ the registry

/// RepositoriesService.validateRepositoryName
fn validate_repository_name(name: &str) -> Result<(), EsException> {
    if name.is_empty() {
        return Err(repository(Some(name), "cannot be empty", None));
    }
    if name.contains('#') {
        return Err(repository(Some(name), "must not contain '#'", None));
    }
    // Strings.validFileName
    if name.chars().any(|c| matches!(c, '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',')) {
        return Err(repository(Some(name), &format!("must not contain the following characters {INVALID_FILENAME_CHARS}"), None));
    }
    Ok(())
}

/// The registered repository of that name (RepositoriesService.repository).
pub(crate) fn registered(node: &Node, name: &str) -> Result<RepositoryMetadata, EsException> {
    node.indices_service()?.repositories()?.into_iter().find(|r| r.name == name).ok_or_else(|| repository_missing(name))
}

/// PutRepositoryRequest.source over the body's map: the type as its text,
/// the settings an object flattened to keys.
fn parse_put_source(body: &[u8]) -> Result<(Option<String>, RepositorySettings), EsException> {
    let (root, _) = es_data::json::parse_prefix(body).map_err(body_parse_error)?;
    let Value::Object(map) = to_value(&root) else {
        return Err(EsException::not_supported("a repository definition that is not an object is not supported yet"));
    };
    let mut repo_type = None;
    let mut settings = RepositorySettings::new();
    for (k, v) in &map {
        match k.as_str() {
            "type" => {
                repo_type = Some(match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => return Err(EsException::not_supported("a repository type that is not a plain value is not supported yet")),
                })
            }
            "settings" => {
                if !v.is_object() {
                    return Err(EsException::illegal_argument("Malformed settings section, should include an inner object"));
                }
                settings = flatten(v).ok_or_else(|| {
                    EsException::not_supported("repository settings holding arrays of objects or arrays are not supported yet")
                })?;
            }
            _ => {}
        }
    }
    Ok((repo_type, settings))
}

/// RestPutRepositoryAction: PUT|POST /_snapshot/{repository}
pub fn put_repository(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("repository").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let (repo_type, settings) = parse_put_source(req.required_content()?)?;
    let verify = req.param_as_bool("verify", true)?;
    req.finish_prepare()?;
    let Some(repo_type) = repo_type else {
        return Err(EsException::validation(&["type is missing".to_string()]));
    };
    validate_repository_name(&name)?;
    let indices = node.indices_service()?;
    // validatePutRepositoryRequest: the repository created and, verifying,
    // checked on this node
    let proposed = RepositoryMetadata::new(&name, &repo_type, settings.clone());
    let repo = create_repository(node, &proposed)?;
    if verify {
        verify_repository(node, &repo)?;
    }
    let started = Instant::now();
    let new_read_only = is_read_only(&settings)?;
    let result = indices.register_repository(
        &name,
        &repo_type,
        settings,
        // canUpdateInPlace: the same type and only the dynamic settings changed
        &|updated, existing| {
            updated.repo_type == existing.repo_type && {
                let keys: std::collections::BTreeSet<&String> = updated.settings.keys().chain(existing.settings.keys()).collect();
                keys.into_iter()
                    .filter(|k| updated.settings.get(*k) != existing.settings.get(*k))
                    .all(|k| k == "max_snapshot_bytes_per_sec" || k == "max_restore_bytes_per_sec")
            }
        },
        // rejectInvalidReadonlyFlagChange (the default repository is never
        // set here)
        &|existing| {
            if new_read_only
                && !is_read_only(&existing.settings)?
                && existing.generation >= EMPTY_REPO_GEN
                && existing.generation != existing.pending_generation
            {
                return Err(EsException::new(
                    "repository_conflict_exception",
                    format!(
                        "[{}] trying to modify or unregister repository that is currently used (currently updating root blob generation from [{}] to [{}], cannot update readonly flag)",
                        existing.name, existing.generation, existing.pending_generation
                    ),
                    409,
                ));
            }
            Ok(())
        },
        &|| Ok(()),
    )?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, result.changed, started.elapsed());
    if verify {
        let meta = registered(node, &name)?;
        let repo = create_repository(node, &meta)?;
        if acknowledged && result.changed {
            verify_repository(node, &repo)?;
        }
        let data = get_repository_data(node, &meta, &repo)?;
        indices.update_repository_uuid(&name, &data.uuid)?;
    }
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// ResolvedRepositories.isMatchAll
pub(crate) fn is_match_all(patterns: &[String]) -> bool {
    patterns.is_empty() || (patterns.len() == 1 && (patterns[0].eq_ignore_ascii_case(ALL_PATTERN) || patterns[0] == "*"))
}

/// ResolvedRepositories.resolve over the registered repositories: the
/// matching ones in registration order, and the concrete names that name
/// none. A `-pattern` after a wildcard excludes.
pub(crate) fn resolve_repositories<T: AsRef<str>>(registered: &[T], patterns: &[String]) -> (Vec<usize>, Vec<String>) {
    if is_match_all(patterns) {
        return ((0..registered.len()).collect(), Vec::new());
    }
    let mut missing = Vec::new();
    let mut includes: Vec<&str> = Vec::new();
    let mut excludes: Vec<&str> = Vec::new();
    let mut seen_wildcard = false;
    for pattern in patterns {
        if seen_wildcard && pattern.len() > 1 && pattern.starts_with('-') {
            excludes.push(&pattern[1..]);
        } else {
            if is_simple_match_pattern(pattern) {
                seen_wildcard = true;
            } else if !registered.iter().any(|r| r.as_ref() == pattern) {
                missing.push(pattern.clone());
            }
            includes.push(pattern);
        }
    }
    let mut found: Vec<usize> = Vec::new();
    for pattern in includes {
        for (i, repository) in registered.iter().enumerate() {
            let repository = repository.as_ref();
            if !found.contains(&i) && glob_match(pattern, repository) && !excludes.iter().any(|e| glob_match(e, repository)) {
                found.push(i);
            }
        }
    }
    (found, missing)
}

/// The registered repositories the patterns resolve to; missing concrete
/// names fail (RepositoryMissingException(String.join(", ", missing))).
pub(crate) fn resolve_registered(node: &Node, patterns: &[String]) -> Result<Vec<RepositoryMetadata>, EsException> {
    let repos = node.indices_service().map(|s| s.repositories()).unwrap_or_else(|_| Ok(Vec::new()))?;
    let names: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
    let (found, missing) = resolve_repositories(&names, patterns);
    if !missing.is_empty() {
        return Err(repository_missing(&missing.join(", ")));
    }
    Ok(found.into_iter().map(|i| repos[i].clone()).collect())
}

/// RestGetRepositoriesAction: GET /_snapshot[/{repository}]
pub fn get_repositories(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let patterns = req.param("repository").map(|v| split_string_by_comma(&v)).unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _local = req.param_as_bool("local", false)?;
    let flat = req.param_as_bool("flat_settings", false)?;
    req.finish_prepare()?;
    let repos = resolve_registered(node, &patterns)?;
    // GetRepositoriesResponse: hide_generations
    let members: Vec<String> = repos
        .iter()
        .map(|r| {
            let fields = r.to_xcontent_members(true, &|s| to_xcontent_nullable(s.iter().map(|(k, v)| (k, v.as_ref())), flat));
            let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{v}", string(k))).collect();
            format!("{}:{{{}}}", string(&r.name), body.join(","))
        })
        .collect();
    Ok(Response::json(200, format!("{{{}}}", members.join(","))))
}

/// RestDeleteRepositoryAction: DELETE /_snapshot/{repository}
pub fn delete_repository(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("repository").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let started = Instant::now();
    // UnregisterRepositoryTask: Regex.simpleMatch(name, repository)
    let deleted = node.indices_service()?.unregister_repositories(&name, &|r| glob_match(&name, r))?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, !deleted.is_empty(), started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// RestVerifyRepositoryAction: POST /_snapshot/{repository}/_verify
pub fn verify_repository_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("repository").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let meta = registered(node, &name)?;
    let repo = create_repository(node, &meta)?;
    verify_repository(node, &repo)?;
    // VerifyRepositoryResponse: the nodes that verified it
    Ok(Response::json(200, format!(r#"{{"nodes":{{{}:{{"name":{}}}}}}}"#, string(&node.local.id), string(&node.local.name))))
}

/// RestCleanupRepositoryAction: POST /_snapshot/{repository}/_cleanup. An
/// empty repository with nothing stale is clean; removing stale blobs
/// rewrites the repository data, which this node does not write yet.
pub fn cleanup_repository(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("repository").unwrap_or_default();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let meta = registered(node, &name)?;
    let repo = create_repository(node, &meta)?;
    let data = get_repository_data(node, &meta, &repo)?;
    // ensureNotReadOnly
    if is_read_only(&meta.settings)? {
        return Err(EsException::illegal_argument(format!("[{name}] repository is readonly")));
    }
    // createSnapshotsDeletion: the root blobs and the index containers
    let io = |e: std::io::Error| repository(Some(&name), "Could not list the repository's blobs", Some(io_cause(e)));
    let root_blobs = repo.root_blobs("").map_err(io)?;
    let indices = repo.container(Some("indices")).map_err(io)?;
    let names: Vec<String> = match fs::read_dir(&indices) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter(|e| e.metadata().is_ok_and(|m| m.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    let index_containers: std::collections::BTreeSet<&str> = names.iter().map(String::as_str).collect();
    // runCleanup: the surviving index ids are the containers, and no root
    // blob is stale (staleRootBlobs)
    let snapshot_uuids: std::collections::HashSet<&str> = data.snapshots.iter().map(|s| s.uuid.as_str()).collect();
    let stale = root_blobs.iter().any(|(blob, _)| {
        if blob.starts_with("pending-") {
            return true;
        }
        if let Some(rest) = blob.strip_suffix(".dat") {
            let uuid = rest.strip_prefix("snap-").or_else(|| rest.strip_prefix("meta-"));
            return uuid.is_some_and(|u| !snapshot_uuids.contains(u));
        }
        blob.strip_prefix("index-").and_then(|n| n.parse::<i64>().ok()).is_some_and(|n| data.gen_id > n)
    });
    let surviving: std::collections::BTreeSet<&str> = data.indices.iter().map(|i| i.id.as_str()).collect();
    if stale || index_containers != surviving {
        return Err(EsException::not_supported(format!(
            "[{name}] cleaning up a repository with unreferenced blobs is not supported yet (it rewrites the repository data)"
        )));
    }
    // RepositoryCleanupResult(DeleteResult.ZERO)
    Ok(Response::json(200, r#"{"results":{"deleted_bytes":0,"deleted_blobs":0}}"#.to_string()))
}

/// RestDeleteSnapshotAction: DELETE /_snapshot/{repository}/{snapshot}.
/// The names resolve against the repository's snapshots (no snapshot is
/// ever in progress here); a concrete name that matches none is missing,
/// nothing matched completes at once, and deleting a snapshot is not
/// supported yet.
pub fn delete_snapshots(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("repository").unwrap_or_default();
    let snapshots = split_string_by_comma(&req.param("snapshot").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _wait_for_completion = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    if snapshots.is_empty() {
        return Err(EsException::validation(&["snapshots are missing".to_string()]));
    }
    let meta = registered(node, &name)?;
    let repo = create_repository(node, &meta)?;
    let data = get_repository_data(node, &meta, &repo)?;
    // resolveCompletedSnapshots: the item's matched snapshots and its
    // unmatched names, a HashSet whose first name fails
    let mut matched = 0;
    let mut unmatched = core_codec_lucene::java_hash::JavaHashSet::new();
    for s in &snapshots {
        if is_simple_match_pattern(s) {
            matched += data.snapshots.iter().filter(|id| glob_match(s, &id.name)).count();
        } else if data.snapshot_named(s).is_some() {
            matched += 1;
        } else {
            unmatched.insert(s);
        }
    }
    if let Some(first) = unmatched.iter().next() {
        return Err(EsException::new("snapshot_missing_exception", format!("[{name}:{first}] is missing"), 404));
    }
    if matched > 0 {
        return Err(EsException::not_supported(format!("[{name}] deleting snapshots is not supported yet")));
    }
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

// ------------------------------------------------------------ reports

/// The registered repositories' names, in registration order.
pub(crate) fn repository_names(node: &Node) -> Result<Vec<(String, String)>, EsException> {
    match node.indices_service() {
        Ok(s) => Ok(s.repositories()?.into_iter().map(|r| (r.name, r.repo_type)).collect()),
        Err(_) => Ok(Vec::new()),
    }
}

/// RepositoriesStats in the nodes stats: each repository's SnapshotStats
/// (nothing snapshotted or throttled here). getRepositoriesThrottlingStats
/// collects them into a HashMap (Collectors.toMap) the constructor copies
/// (`new HashMap<>(map)`, sized for its entries): that copy's order.
pub(crate) fn render_repositories_stats(b: &mut XContentBuilder, names: &[String]) {
    use core_codec_lucene::java_hash::{hash_map_copy_order, hash_map_order};
    let human = b.is_human();
    let keys: Vec<&str> = names.iter().map(String::as_str).collect();
    let collected: Vec<&str> = hash_map_order(&keys).into_iter().map(|i| keys[i]).collect();
    b.start_object(Some("repositories"));
    for i in hash_map_copy_order(&collected) {
        b.start_object(Some(collected[i]));
        if human {
            b.field_str("total_read_throttled_time", "0s");
            b.field_str("total_write_throttled_time", "0s");
        }
        b.field_i64("total_read_throttled_time_nanos", 0);
        b.field_i64("total_write_throttled_time_nanos", 0);
        b.field_i64("shard_snapshots_started", 0);
        b.field_i64("shard_snapshots_completed", 0);
        b.field_i64("shard_snapshots_in_progress", 0);
        b.field_i64("uploaded_blobs", 0);
        b.human_readable_bytes("uploaded_size_in_bytes", "uploaded_size", 0);
        b.human_readable_time_millis("total_upload_time_in_millis", "total_upload_time", 0);
        b.human_readable_time_millis("total_read_time_in_millis", "total_read_time", 0);
        b.end_object();
    }
    b.end_object();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_against_path_repo() {
        let root = if cfg!(windows) { PathBuf::from(r"C:\repos") } else { PathBuf::from("/repos") };
        let dirs = vec![root.clone()];
        assert_eq!(resolve_repo_dir(&dirs, "a/b"), Some(root.join("a").join("b")));
        assert_eq!(resolve_repo_dir(&dirs, "a/../b"), Some(root.join("b")));
        assert_eq!(resolve_repo_dir(&dirs, "../x"), None);
        assert_eq!(resolve_repo_dir(&[], "a"), None);
        let inside = root.join("c");
        assert_eq!(resolve_repo_dir(&dirs, inside.to_str().unwrap()), Some(inside));
    }

    #[test]
    fn resolution_keeps_registration_order() {
        let names = ["a1", "b", "a2"];
        let p = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(resolve_repositories(&names, &p(&["b", "a*"])), (vec![1, 0, 2], vec![]));
        assert_eq!(resolve_repositories(&names, &p(&["a*", "-a2"])), (vec![0], vec![]));
        assert_eq!(resolve_repositories(&names, &p(&["x", "y", "b"])), (vec![1], vec!["x".to_string(), "y".to_string()]));
        assert_eq!(resolve_repositories(&names, &p(&["_ALL"])).0, vec![0, 1, 2]);
        assert_eq!(resolve_repositories(&names, &p(&["*"])).0, vec![0, 1, 2]);
        // an exclusion before any wildcard names a repository
        assert_eq!(resolve_repositories(&names, &p(&["-b", "b"])), (vec![1], vec!["-b".to_string()]));
    }

    #[test]
    fn stats_follow_the_copied_map() {
        // ES 9.6.0 printed these in this order (8 buckets for 5 entries)
        let names: Vec<String> = ["zz-rp1", "zz-rp2", "zz-rp3", "ZZ-rp4", "zz-ro"].iter().map(|s| s.to_string()).collect();
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        render_repositories_stats(&mut b, &names);
        b.end_object();
        let out = b.into_string();
        let at = |n: &str| out.find(&format!("\"{n}\":{{")).unwrap();
        assert!(at("zz-rp1") < at("zz-rp2") && at("zz-rp2") < at("zz-rp3") && at("zz-rp3") < at("zz-ro") && at("zz-ro") < at("ZZ-rp4"));
    }

    #[test]
    fn names_are_validated() {
        assert_eq!(validate_repository_name("").unwrap_err().reason, "[] cannot be empty");
        assert_eq!(validate_repository_name("a#b").unwrap_err().reason, "[a#b] must not contain '#'");
        assert!(validate_repository_name("a?b").unwrap_err().reason.ends_with(INVALID_FILENAME_CHARS));
        assert!(validate_repository_name("ZZ-r_1.x").is_ok());
    }
}
