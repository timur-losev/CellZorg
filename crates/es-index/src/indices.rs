// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/env/NodeEnvironment.java (node.lock, loadNodeMetadata)
//   server/src/main/java/org/elasticsearch/gateway/GatewayMetaState.java (legacy node metadata write)
//   server/src/main/java/org/elasticsearch/gateway/PersistedClusterStateService.java (node_id commit key)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (validateIndexName, validateIndexOrAliasName, aggregateIndexSettings, calculateNumRoutingShards)
//   server/src/main/java/org/elasticsearch/indices/IndicesService.java (createIndex, removeIndex)
//   server/src/main/java/org/elasticsearch/index/IndexService.java
//     (writeDanglingIndicesInfo, AsyncRefreshTask, AsyncTrimTranslogTask, AsyncRetentionLeaseSyncTask)
//   server/src/main/java/org/elasticsearch/indices/IndexingMemoryController.java (inactivity check)
//   server/src/main/java/org/elasticsearch/index/shard/RefreshListeners.java (wait_for, max listeners)
//   server/src/main/java/org/elasticsearch/action/bulk/TransportShardBulkAction.java (one sync per shard request)
//   server/src/main/java/org/elasticsearch/ResourceAlreadyExistsException.java,
//   server/src/main/java/org/elasticsearch/indices/InvalidIndexNameException.java (messages)
//
// The indices this node holds. Without a cluster-state writer yet, an index
// created here is persisted the way a data node persists every index it
// holds besides the global state: `indices/<uuid>/_state/state-N.st` (the
// "dangling indices info") next to its shard. At startup those files bring
// the index back, with the primary term bumped as a restarted primary gets.
// Indices recorded in an existing persisted cluster state (`_state`, written
// by Elasticsearch) are served read-only until that state can be written.
//
// The node lock, metadata versions and file layout follow Elasticsearch; the
// periodic tasks (refresh, retention lease sync, idle flush, translog trim)
// run on one scheduler thread instead of thread pools (JVM artifact: the
// executor zoo exists to isolate GC-heavy work).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

use core_codec_lucene::segment_infos;
use es_codec::index_metadata::{
    IndexMetadata, IndexState, NodeMetadata, SettingValue, INDEX_STATE_PREFIX, INDEX_VERSION_CURRENT,
    NODE_STATE_PREFIX, NODE_VERSION_CURRENT, TRANSPORT_VERSION,
};
use es_codec::state_format;
use es_data::mapping::{Mapping, MappingError};
use es_data::mapping_source::mapping_source_bytes;
use serde_json::Value;

use crate::engine::{BoxErr, EngineSettings, WriteOp, WriteResult};
use crate::errors::EsException;
use crate::settings::{
    parse_time_value, validate_create_settings, SettingRaw, INDEX_NUMBER_OF_REPLICAS, INDEX_NUMBER_OF_SHARDS,
    INDEX_REFRESH_INTERVAL,
};
use crate::shard::{now_millis, IndexShard, SHARD_INACTIVE_TIME};
use crate::uuids::random_base64_uuid;

/// MetadataCreateIndexService.MAX_INDEX_NAME_BYTES
pub const MAX_INDEX_NAME_BYTES: usize = 255;
/// Strings.INVALID_FILENAME_CHARS (sorted, as printed)
const INVALID_FILENAME_CHARS: &str = "[' ','\"','*',',','/','<','>','?','\\','|']";
/// index.max_refresh_listeners default
pub const MAX_REFRESH_LISTENERS: usize = 1000;
/// IndexService.RETENTION_LEASE_SYNC_INTERVAL_SETTING default
const RETENTION_LEASE_SYNC_INTERVAL: Duration = Duration::from_secs(30);
/// IndexingMemoryController.SHARD_INACTIVE_INTERVAL_TIME_SETTING default
const SHARD_INACTIVE_INTERVAL: Duration = Duration::from_secs(5);
/// index.translog.retention.check_interval default
const TRANSLOG_RETENTION_CHECK_INTERVAL: Duration = Duration::from_secs(600);
/// MetadataCreateIndexService.calculateNumRoutingShards for one shard
const ROUTING_NUM_SHARDS_FOR_ONE: i32 = 1024;
const SCHEDULER_TICK: Duration = Duration::from_millis(25);

// ---------------------------------------------------------------- node env

/// NodeEnvironment: the locked data path and the persistent node id.
pub struct NodeEnvironment {
    pub data: PathBuf,
    pub node_id: String,
    _lock: File,
}

impl NodeEnvironment {
    pub fn open(data: &Path) -> Result<NodeEnvironment, BoxErr> {
        std::fs::create_dir_all(data)?;
        let lock_path = data.join("node.lock");
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path)?;
        lock.try_lock().map_err(|_| {
            format!(
                "failed to obtain node locks, tried [{}]; maybe these locations are not writable or multiple nodes were started on the same data path?",
                data.display()
            )
        })?;
        let state_dir = data.join("_state");
        // PersistedClusterStateService.nodeMetadata, then the legacy file,
        // then a fresh id
        let node_id = match global_state_node_id(&state_dir)? {
            Some(id) => id,
            None => match state_format::load_latest(NODE_STATE_PREFIX, data)? {
                Some((_, _, doc)) => NodeMetadata::from_document(&doc)?.node_id,
                None => random_base64_uuid(),
            },
        };
        Ok(NodeEnvironment { data: data.to_path_buf(), node_id, _lock: lock })
    }

    pub fn index_path(&self, uuid: &str) -> PathBuf {
        self.data.join("indices").join(uuid)
    }
}

/// The node_id commit user data key of the global state's Lucene index.
fn global_state_node_id(state_dir: &Path) -> Result<Option<String>, BoxErr> {
    let Ok(entries) = std::fs::read_dir(state_dir) else {
        return Ok(None);
    };
    let names: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let Some((file, generation)) = segment_infos::latest_segments_file(&names) else {
        return Ok(None);
    };
    let bytes = std::fs::read(state_dir.join(&file))?;
    let infos = segment_infos::read_commit(&bytes, generation).map_err(|e| e.to_string())?;
    Ok(infos.user_data.get("node_id").cloned())
}

// ------------------------------------------------------------- validation

fn invalid_index_name(name: &str, desc: &str) -> EsException {
    EsException::new("invalid_index_name_exception", format!("Invalid index name [{name}], {desc}"), 400).with_index(name, "_na_")
}

/// MetadataCreateIndexService.validateIndexOrAliasName + the lowercase rule
/// of validateIndexName.
pub fn validate_index_name(name: &str) -> Result<(), EsException> {
    if name.is_empty() {
        return Err(invalid_index_name(name, "must not be empty"));
    }
    if name.chars().any(|c| matches!(c, '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',')) {
        return Err(invalid_index_name(name, &format!("must not contain the following characters {INVALID_FILENAME_CHARS}")));
    }
    if name.contains('#') {
        return Err(invalid_index_name(name, "must not contain '#'"));
    }
    if name.contains(':') {
        return Err(invalid_index_name(name, "must not contain ':'"));
    }
    if name.starts_with(['_', '-', '+']) {
        return Err(invalid_index_name(name, "must not start with '_', '-', or '+'"));
    }
    if name.len() > MAX_INDEX_NAME_BYTES {
        return Err(invalid_index_name(name, &format!("index name is too long, ({} > {MAX_INDEX_NAME_BYTES})", name.len())));
    }
    if name == "." || name == ".." {
        return Err(invalid_index_name(name, "must not be '.' or '..'"));
    }
    if name.to_lowercase() != name {
        return Err(invalid_index_name(name, "must be lowercase"));
    }
    Ok(())
}

fn already_exists(name: &str, uuid: &str) -> EsException {
    EsException::new("resource_already_exists_exception", format!("index [{name}/{uuid}] already exists"), 400)
        .with_index(name, uuid)
}

/// A mapping parse failure as MapperService reports it: the
/// "Failed to parse mapping: ..." exception caused by the parser's own.
pub fn mapping_exception(e: MappingError) -> EsException {
    if e.error_type == "feature_not_supported" {
        return EsException::not_supported(e.reason);
    }
    let inner = e.reason.strip_prefix("Failed to parse mapping: ").unwrap_or(&e.reason).to_string();
    let mut cause = EsException::new(e.cause_type, inner, 400);
    cause.is_elasticsearch = !crate::errors::is_java_exception(e.cause_type);
    EsException::new(e.error_type, e.reason, 400).with_cause(cause)
}

// ---------------------------------------------------------- index service

/// An index created through the persisted cluster state Elasticsearch wrote
/// (read-only on this node for now).
#[derive(Debug, Clone)]
pub struct ForeignIndex {
    pub uuid: String,
    pub path: PathBuf,
    /// decoded IndexMetadata body
    pub metadata: Value,
    /// resolved mapping source
    pub mapping: Option<Value>,
    pub number_of_shards: u32,
}

struct Timers {
    next_refresh: Option<Instant>,
    next_lease_sync: Instant,
    next_idle_check: Instant,
    next_trim: Instant,
}

/// One index held by this node: its metadata and its single shard.
pub struct IndexService {
    name: String,
    uuid: String,
    path: PathBuf,
    replicas: u32,
    refresh_interval: Option<Duration>,
    explicit_refresh: bool,
    mapping: Arc<Mapping>,
    mapping_source: Option<Value>,
    metadata: Mutex<IndexMetadata>,
    shard: Mutex<Option<IndexShard>>,
    refreshed: Condvar,
    waiters: AtomicUsize,
    timers: Mutex<Timers>,
}

impl std::fmt::Debug for IndexService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IndexService[{}/{}]", self.name, self.uuid)
    }
}

/// The locked shard of an index; waking refresh waiters on release.
pub struct ShardGuard<'a> {
    guard: MutexGuard<'a, Option<IndexShard>>,
    svc: &'a IndexService,
}

impl std::ops::Deref for ShardGuard<'_> {
    type Target = IndexShard;
    fn deref(&self) -> &IndexShard {
        self.guard.as_ref().expect("checked when locked")
    }
}

impl std::ops::DerefMut for ShardGuard<'_> {
    fn deref_mut(&mut self) -> &mut IndexShard {
        self.guard.as_mut().expect("checked when locked")
    }
}

impl Drop for ShardGuard<'_> {
    fn drop(&mut self) {
        if self.svc.waiters.load(Ordering::SeqCst) > 0 {
            self.svc.refreshed.notify_all();
        }
    }
}

impl IndexService {
    fn new(
        metadata: IndexMetadata,
        path: PathBuf,
        mapping: Arc<Mapping>,
        shard: IndexShard,
    ) -> Result<IndexService, BoxErr> {
        let refresh = metadata.setting(INDEX_REFRESH_INTERVAL).map(str::to_string);
        let refresh_ms = match &refresh {
            Some(text) => parse_time_value(text, INDEX_REFRESH_INTERVAL).map_err(|e| e.reason)?,
            None => crate::settings::DEFAULT_REFRESH_INTERVAL_MS as i64,
        };
        let refresh_interval = (refresh_ms > 0).then(|| Duration::from_millis(refresh_ms as u64));
        let mapping_source = match &metadata.mapping {
            Some(bytes) => Some(serde_json::from_slice(bytes)?),
            None => None,
        };
        let now = Instant::now();
        Ok(IndexService {
            name: metadata.name.clone(),
            uuid: metadata.uuid().to_string(),
            path,
            replicas: metadata.number_of_replicas(),
            refresh_interval,
            explicit_refresh: refresh.is_some(),
            mapping,
            mapping_source,
            metadata: Mutex::new(metadata),
            shard: Mutex::new(Some(shard)),
            refreshed: Condvar::new(),
            waiters: AtomicUsize::new(0),
            timers: Mutex::new(Timers {
                next_refresh: refresh_interval.map(|d| now + d),
                next_lease_sync: now + RETENTION_LEASE_SYNC_INTERVAL,
                next_idle_check: now + SHARD_INACTIVE_INTERVAL,
                next_trim: now + TRANSLOG_RETENTION_CHECK_INTERVAL,
            }),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn number_of_replicas(&self) -> u32 {
        self.replicas
    }

    pub fn mapping(&self) -> &Arc<Mapping> {
        &self.mapping
    }

    /// The stored mapping source (`{"_doc":{...}}`), if the index has one.
    pub fn mapping_source(&self) -> Option<&Value> {
        self.mapping_source.as_ref()
    }

    pub fn metadata(&self) -> IndexMetadata {
        self.metadata.lock().unwrap().clone()
    }

    /// Lock the shard; an index removed meanwhile is not found.
    pub fn shard(&self) -> Result<ShardGuard<'_>, EsException> {
        let guard = self.shard.lock().unwrap();
        if guard.is_none() {
            return Err(EsException::index_not_found(&self.name));
        }
        Ok(ShardGuard { guard, svc: self })
    }

    fn engine_error(&self, e: crate::engine::EngineError) -> EsException {
        EsException::from_engine(e, &self.name, &self.uuid)
    }

    /// TransportShardBulkAction on the primary: every operation of the
    /// request in order, then one translog fsync (durability=request) and
    /// the after-write flush/roll check.
    pub fn write(&self, ops: &[WriteOp]) -> Result<Vec<Result<WriteResult, EsException>>, EsException> {
        let mut shard = self.shard()?;
        let results: Vec<Result<WriteResult, EsException>> =
            ops.iter().map(|op| shard.write(op).map_err(|e| self.engine_error(e))).collect();
        shard.engine.sync_translog().map_err(|e| self.engine_error(e))?;
        shard.after_write_operation().map_err(|e| self.engine_error(e))?;
        Ok(results)
    }

    /// refresh=true / the refresh API.
    pub fn refresh(&self) -> Result<(), EsException> {
        let mut shard = self.shard()?;
        shard.refresh().map_err(|e| self.engine_error(e))?;
        Ok(())
    }

    /// The flush API (force=false, wait_if_ongoing=true).
    pub fn flush(&self) -> Result<(), EsException> {
        let mut shard = self.shard()?;
        shard.engine.flush(false).map_err(|e| self.engine_error(e))?;
        Ok(())
    }

    /// refresh=wait_for (RefreshListeners.addOrNotify): block until the
    /// operation at `seq_no` is searchable. Returns forced_refresh: true
    /// when too many listeners wait and the request refreshed itself.
    pub fn wait_for_refresh(&self, seq_no: i64) -> Result<bool, EsException> {
        let mut guard = self.shard.lock().unwrap();
        {
            let Some(shard) = guard.as_mut() else {
                return Ok(false); // closed: listeners are released unforced
            };
            if shard.engine.external_refreshed_checkpoint() >= seq_no {
                return Ok(false);
            }
            if self.waiters.load(Ordering::SeqCst) >= MAX_REFRESH_LISTENERS {
                shard.refresh().map_err(|e| self.engine_error(e))?;
                self.refreshed.notify_all();
                return Ok(true);
            }
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        loop {
            guard = self.refreshed.wait(guard).unwrap();
            match guard.as_ref() {
                None => break,
                Some(s) if s.engine.external_refreshed_checkpoint() >= seq_no => break,
                Some(_) => {}
            }
        }
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        Ok(false)
    }

    /// One scheduler pass: the index's periodic tasks that are due.
    fn tick(&self, now: Instant) {
        let mut timers = self.timers.lock().unwrap();
        let due = |t: &mut Instant, every: Duration| {
            if now >= *t {
                *t = now + every;
                true
            } else {
                false
            }
        };
        let refresh_due = match (timers.next_refresh.as_mut(), self.refresh_interval) {
            (Some(t), Some(every)) => due(t, every),
            _ => false,
        };
        let lease_due = due(&mut timers.next_lease_sync, RETENTION_LEASE_SYNC_INTERVAL);
        let idle_due = due(&mut timers.next_idle_check, SHARD_INACTIVE_INTERVAL);
        let trim_due = due(&mut timers.next_trim, TRANSLOG_RETENTION_CHECK_INTERVAL);
        drop(timers);
        if !(refresh_due || lease_due || idle_due || trim_due) {
            return;
        }
        let Ok(mut shard) = self.shard() else {
            return;
        };
        let report = |task: &str, e: &dyn std::fmt::Display| eprintln!("[{}][0] failed to execute {task}: {e}", self.name);
        if refresh_due {
            let listeners = self.waiters.load(Ordering::SeqCst) > 0;
            if let Err(e) = shard.scheduled_refresh(self.explicit_refresh, listeners) {
                report("refresh", &e);
            }
        }
        if lease_due {
            if let Err(e) = shard.sync_retention_leases() {
                report("retention lease sync", &e);
            }
        }
        if idle_due {
            if let Err(e) = shard.flush_on_idle(SHARD_INACTIVE_TIME) {
                report("flush on idle", &e);
            }
        }
        if trim_due {
            if let Err(e) = shard.engine.trim_unreferenced_translog_files() {
                report("trim translog", &e);
            }
        }
    }

    /// Close the shard (releasing its files) and wake every waiter.
    fn close(&self) {
        let mut guard = self.shard.lock().unwrap();
        *guard = None;
        drop(guard);
        self.refreshed.notify_all();
    }
}

// --------------------------------------------------------- indices service

/// A parsed create-index request (CreateIndexRequest after the REST layer).
#[derive(Debug, Clone, Default)]
pub struct CreateIndexRequest {
    pub name: String,
    /// flattened request settings (not yet "index."-normalized)
    pub settings: BTreeMap<String, SettingRaw>,
    /// the mapping definition (`{"properties": ...}`), None when absent or empty
    pub mapping: Option<Value>,
}

pub struct IndicesService {
    env: NodeEnvironment,
    foreign: BTreeMap<String, ForeignIndex>,
    indices: RwLock<BTreeMap<String, Arc<IndexService>>>,
    /// serialises creation and deletion (the master's cluster-state update thread)
    admin: Mutex<()>,
    stopped: AtomicBool,
}

impl IndicesService {
    /// Open the node's data path: lock it, read the persisted cluster state
    /// (if any), reopen the indices this node created, and write the legacy
    /// node metadata file as Elasticsearch does at every start.
    pub fn open(data: &Path) -> Result<Arc<IndicesService>, BoxErr> {
        let env = NodeEnvironment::open(data)?;
        let mut foreign = BTreeMap::new();
        let state_dir = data.join("_state");
        if global_state_node_id(&state_dir)?.is_some() {
            let state = es_codec::cluster_state::read(&state_dir)?;
            for idx in state.indices {
                let number_of_shards = idx
                    .metadata
                    .pointer("/settings/index.number_of_shards")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                foreign.insert(
                    idx.name.clone(),
                    ForeignIndex {
                        uuid: idx.uuid.clone(),
                        path: env.index_path(&idx.uuid),
                        metadata: idx.metadata,
                        mapping: idx.mapping,
                        number_of_shards,
                    },
                );
            }
        }
        let svc = IndicesService {
            env,
            foreign,
            indices: RwLock::new(BTreeMap::new()),
            admin: Mutex::new(()),
            stopped: AtomicBool::new(false),
        };
        svc.load_own_indices()?;
        svc.write_node_metadata()?;
        Ok(Arc::new(svc))
    }

    pub fn node_id(&self) -> &str {
        &self.env.node_id
    }

    pub fn data_path(&self) -> &Path {
        &self.env.data
    }

    /// Indices of the persisted cluster state (served read-only).
    pub fn foreign(&self) -> &BTreeMap<String, ForeignIndex> {
        &self.foreign
    }

    pub fn get(&self, name: &str) -> Option<Arc<IndexService>> {
        self.indices.read().unwrap().get(name).cloned()
    }

    pub fn all(&self) -> Vec<Arc<IndexService>> {
        self.indices.read().unwrap().values().cloned().collect()
    }

    /// GatewayMetaState: legacy NodeMetadata with the oldest index version.
    fn write_node_metadata(&self) -> Result<(), BoxErr> {
        let mut oldest = INDEX_VERSION_CURRENT;
        for f in self.foreign.values() {
            if let Some(v) = f.metadata.pointer("/settings/index.version.created").and_then(Value::as_str) {
                oldest = oldest.min(v.parse().unwrap_or(INDEX_VERSION_CURRENT));
            }
        }
        for idx in self.all() {
            if let Some(v) = idx.metadata().setting("index.version.created") {
                oldest = oldest.min(v.parse().unwrap_or(INDEX_VERSION_CURRENT));
            }
        }
        let meta = NodeMetadata {
            node_id: self.env.node_id.clone(),
            node_version: NODE_VERSION_CURRENT,
            oldest_index_version: oldest,
        };
        state_format::write_and_cleanup(NODE_STATE_PREFIX, &self.env.data, &meta.to_state_bytes())?;
        Ok(())
    }

    /// Reopen every index under `indices/` that the persisted cluster state
    /// does not hold, as its restarted primary: primary term + 1, metadata
    /// version + 1, same allocation id.
    fn load_own_indices(&self) -> Result<(), BoxErr> {
        let indices_dir = self.env.data.join("indices");
        let Ok(entries) = std::fs::read_dir(&indices_dir) else {
            return Ok(());
        };
        let foreign_uuids: Vec<&str> = self.foreign.values().map(|f| f.uuid.as_str()).collect();
        let mut map = self.indices.write().unwrap();
        for entry in entries {
            let entry = entry?;
            let uuid = entry.file_name().to_string_lossy().into_owned();
            if foreign_uuids.contains(&uuid.as_str()) || !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let Some((_, _, doc)) = state_format::load_latest(INDEX_STATE_PREFIX, &path)? else {
                eprintln!("skipping [{}]: no index metadata", path.display());
                continue;
            };
            let mut meta = IndexMetadata::from_document(&doc)?;
            if meta.uuid() != uuid {
                return Err(format!("index metadata in [{}] names uuid [{}]", path.display(), meta.uuid()).into());
            }
            if map.contains_key(&meta.name) || self.foreign.contains_key(&meta.name) {
                return Err(format!("two indices named [{}] under [{}]", meta.name, indices_dir.display()).into());
            }
            if meta.state != IndexState::Open || meta.number_of_shards() != 1 {
                return Err(format!("index [{}]: only open single-shard indices can be reopened", meta.name).into());
            }
            let allocation_id = meta
                .in_sync_allocations
                .get(&0)
                .and_then(|ids| ids.first())
                .cloned()
                .ok_or_else(|| format!("index [{}] has no in-sync copy of shard 0", meta.name))?;
            let mapping = Arc::new(load_mapping(&meta)?);
            meta.primary_terms[0] += 1;
            meta.version += 1;
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            let shard = IndexShard::open(
                &path.join("0"),
                &uuid,
                &self.env.node_id,
                &allocation_id,
                meta.primary_terms[0],
                mapping.clone(),
                EngineSettings::default(),
            )?;
            let svc = IndexService::new(meta, path, mapping, shard)?;
            map.insert(svc.name.clone(), Arc::new(svc));
        }
        Ok(())
    }

    /// MetadataCreateIndexService + IndicesService.createIndex for a new
    /// one-shard index whose primary starts on this node.
    pub fn create_index(&self, req: &CreateIndexRequest) -> Result<Arc<IndexService>, EsException> {
        let _admin = self.admin.lock().unwrap();
        validate_index_name(&req.name)?;
        if let Some(existing) = self.get(&req.name) {
            return Err(already_exists(&req.name, existing.uuid()));
        }
        if let Some(f) = self.foreign.get(&req.name) {
            return Err(already_exists(&req.name, &f.uuid));
        }
        let settings = validate_create_settings(&crate::settings::normalize_index_prefix(req.settings.clone()))?;
        let (mapping, mapping_bytes) = match &req.mapping {
            Some(def) => {
                let m = Mapping::parse(def).map_err(mapping_exception)?;
                let bytes = mapping_source_bytes(&m);
                (m, Some(bytes))
            }
            None => (Mapping::parse(&serde_json::json!({})).map_err(mapping_exception)?, None),
        };
        let mapping = Arc::new(mapping);

        let uuid = random_base64_uuid();
        let allocation_id = random_base64_uuid();
        let mut index_settings: BTreeMap<String, SettingValue> = BTreeMap::new();
        let mut put = |k: &str, v: String| {
            index_settings.insert(k.to_string(), SettingValue::Str(v));
        };
        put("index.creation_date", now_millis().to_string());
        put(INDEX_NUMBER_OF_REPLICAS, settings.number_of_replicas.clone().unwrap_or_else(|| "1".into()));
        put(INDEX_NUMBER_OF_SHARDS, settings.number_of_shards.clone().unwrap_or_else(|| "1".into()));
        put("index.provided_name", req.name.clone());
        if let Some(r) = &settings.refresh_interval {
            put(INDEX_REFRESH_INTERVAL, r.clone());
        }
        put("index.routing.allocation.include._tier_preference", "data_content".into());
        put("index.uuid", uuid.clone());
        put("index.version.created", INDEX_VERSION_CURRENT.to_string());
        // the version the data node first sees: created (1), put into the
        // project (2), primary assigned with term 1 (3)
        let mut meta = IndexMetadata {
            name: req.name.clone(),
            version: 3,
            transport_version: TRANSPORT_VERSION.to_string(),
            mapping_version: 1,
            settings_version: 1,
            aliases_version: 1,
            routing_num_shards: ROUTING_NUM_SHARDS_FOR_ONE,
            state: IndexState::Open,
            settings: index_settings,
            mapping: mapping_bytes,
            primary_terms: vec![1],
            in_sync_allocations: BTreeMap::from([(0, Vec::new())]),
            mappings_updated_version: INDEX_VERSION_CURRENT,
            system: false,
        };
        let path = self.env.index_path(&uuid);
        let created = (|| -> Result<IndexService, BoxErr> {
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            let shard = IndexShard::create(
                &path.join("0"),
                &uuid,
                &self.env.node_id,
                &allocation_id,
                mapping.clone(),
                EngineSettings::default(),
            )?;
            // the started shard joins the in-sync set (4)
            meta.version += 1;
            meta.in_sync_allocations.insert(0, vec![allocation_id.clone()]);
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            IndexService::new(meta.clone(), path.clone(), mapping.clone(), shard)
        })();
        match created {
            Ok(svc) => {
                let svc = Arc::new(svc);
                self.indices.write().unwrap().insert(req.name.clone(), svc.clone());
                Ok(svc)
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&path);
                Err(EsException::internal(format!("failed to create index [{}]: {e}", req.name)))
            }
        }
    }

    /// MetadataDeleteIndexService + IndicesService.removeIndex(DELETED).
    pub fn delete_index(&self, name: &str) -> Result<(), EsException> {
        let _admin = self.admin.lock().unwrap();
        let removed = self.indices.write().unwrap().remove(name);
        let Some(svc) = removed else {
            if self.foreign.contains_key(name) {
                return Err(EsException::not_supported(format!(
                    "deleting index [{name}] of the persisted cluster state is not supported yet"
                )));
            }
            return Err(EsException::index_not_found(name));
        };
        svc.close();
        // a concurrent reader may hold a file for a moment (Windows)
        let mut last = None;
        for _ in 0..50 {
            match std::fs::remove_dir_all(&svc.path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(EsException::internal(format!(
            "failed to delete index [{name}] files: {}",
            last.map(|e| e.to_string()).unwrap_or_default()
        )))
    }

    /// Run the periodic index tasks until `stop` is called or the service
    /// is dropped.
    pub fn start_scheduler(self: &Arc<Self>) -> std::thread::JoinHandle<()> {
        let weak: Weak<IndicesService> = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("cz-scheduler".into())
            .spawn(move || loop {
                std::thread::sleep(SCHEDULER_TICK);
                let Some(svc) = weak.upgrade() else {
                    return;
                };
                if svc.stopped.load(Ordering::SeqCst) {
                    return;
                }
                let now = Instant::now();
                for idx in svc.all() {
                    idx.tick(now);
                }
            })
            .expect("spawn scheduler")
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

/// The mapping an index was created with (empty when it has none).
fn load_mapping(meta: &IndexMetadata) -> Result<Mapping, BoxErr> {
    let v: Value = match &meta.mapping {
        Some(bytes) => serde_json::from_slice(bytes)?,
        None => serde_json::json!({}),
    };
    Mapping::parse(&v).map_err(|e| format!("index [{}] mapping: {}", meta.name, e.reason).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::translog_ops::UNSET_AUTO_GENERATED_TIMESTAMP;

    use crate::engine::{IndexOp, OpType};

    #[test]
    fn index_names_validate_like_elasticsearch() {
        let reason = |n: &str| validate_index_name(n).unwrap_err().reason;
        assert_eq!(reason("PC-A"), "Invalid index name [PC-A], must be lowercase");
        assert_eq!(reason("_pc"), "Invalid index name [_pc], must not start with '_', '-', or '+'");
        assert_eq!(
            reason("pc,a"),
            "Invalid index name [pc,a], must not contain the following characters [' ','\"','*',',','/','<','>','?','\\','|']"
        );
        assert_eq!(reason(".."), "Invalid index name [..], must not be '.' or '..'");
        assert_eq!(reason(&"a".repeat(256)), format!("Invalid index name [{}], index name is too long, (256 > 255)", "a".repeat(256)));
        let e = validate_index_name("pc#a").unwrap_err();
        let keys: Vec<&str> = e.metadata.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["index_uuid", "index"]);
        assert!(validate_index_name("ok-index.1").is_ok());
    }

    #[test]
    fn indices_persist_and_reopen() {
        let data = std::env::temp_dir().join(format!("cz-indices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let node_id = svc.node_id().to_string();
        assert!(data.join("_state").join("node-0.st").exists());
        let req = CreateIndexRequest {
            name: "t1".into(),
            settings: BTreeMap::from([("refresh_interval".into(), SettingRaw::Str("-1".into()))]),
            mapping: Some(serde_json::json!({"properties": {"k": {"type": "keyword"}}})),
        };
        let idx = svc.create_index(&req).unwrap();
        let e = svc.create_index(&req).unwrap_err();
        assert_eq!(e.reason, format!("index [t1/{}] already exists", idx.uuid()));
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.primary_terms.clone()), (4, vec![1]));
        assert_eq!(meta.mapping.as_deref(), Some(&br#"{"_doc":{"properties":{"k":{"type":"keyword"}}}}"#[..]));
        let path = data.join("indices").join(idx.uuid());
        assert!(path.join("_state").join("state-1.st").exists());
        let op = IndexOp {
            id: "1",
            source: br#"{"k":"v"}"#,
            routing: None,
            op_type: OpType::Create,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
        };
        let r = idx.write(&[WriteOp::Index(op)]).unwrap();
        assert_eq!(r[0].as_ref().unwrap().seq_no, 0);
        // refresh_interval -1: nothing refreshes until asked
        assert_eq!(idx.shard().unwrap().engine.external_refreshed_checkpoint(), -1);
        idx.refresh().unwrap();
        assert!(!idx.wait_for_refresh(0).unwrap());
        let uuid = idx.uuid().to_string();
        drop(idx);
        drop(svc);

        let svc = IndicesService::open(&data).unwrap();
        assert_eq!(svc.node_id(), node_id);
        let idx = svc.get("t1").unwrap();
        assert_eq!(idx.uuid(), uuid);
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.primary_terms.clone()), (5, vec![2]));
        assert!(path.join("_state").join("state-2.st").exists() && !path.join("_state").join("state-1.st").exists());
        assert_eq!(idx.shard().unwrap().engine.max_seq_no(), 0);
        drop(idx);
        svc.delete_index("t1").unwrap();
        assert!(!path.exists());
        assert_eq!(svc.delete_index("t1").unwrap_err().status, 404);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
