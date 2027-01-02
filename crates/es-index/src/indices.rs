// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/env/NodeEnvironment.java (node.lock, loadNodeMetadata)
//   server/src/main/java/org/elasticsearch/gateway/GatewayMetaState.java (legacy node metadata write)
//   server/src/main/java/org/elasticsearch/gateway/PersistedClusterStateService.java (node_id commit key)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (validateIndexName, validateIndexOrAliasName, aggregateIndexSettings, calculateNumRoutingShards,
//      applyCreateIndexRequest, buildAndValidateTemporaryIndexMetadata, validateActiveShardCount)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardCount.java (validate)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateDataStreamService.java
//     (createDataStream: the template's aliases put as data stream aliases)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexAliasesService.java
//     (applyAliasActions: the data stream aliases published with the indices)
//   server/src/main/java/org/elasticsearch/indices/IndicesService.java (createIndex, removeIndex, stats,
//     statsByIndex, statsByShard, OldShardsStats.beforeIndexShardClosed)
//   server/src/main/java/org/elasticsearch/indices/PostRecoveryMerger.java (index version gate)
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportDataStreamsStatsAction.java
//     (shardOperation, getMaxTimestamp)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataDataStreamsService.java
//     (modifyDataStream, addBackingIndex, removeBackingIndex, deleteBackingIndex,
//      validateDataStream, validateIndex)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataMigrateToDataStreamService.java
//     (prepareBackingIndex, TIMESTAMP_MAPPING)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (validateDoesNotShadow)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldAliasMapper.java (validate)
//   server/src/main/java/org/elasticsearch/action/support/AutoCreateIndex.java (shouldAutoCreate: the template step)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexTemplateService.java
//     (resolveSettings: the setting a new index takes from its templates)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperService.java (reloadSearchAnalyzers),
//     index/analysis/AnalysisRegistry.java (reloadAnalyzerInPlace), and the load of search analyzers
//     before a shard recovers (IndicesService's beforeIndexShardRecovery listener)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataDeleteIndexService.java (deleteIndices, tombstones,
//     the backing indices removed from their data streams)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexGraveyard.java, index/Index.java (hashCode: tombstone order)
//   server/src/main/java/org/elasticsearch/index/IndexService.java
//     (writeDanglingIndicesInfo, AsyncRefreshTask, AsyncTrimTranslogTask, AsyncRetentionLeaseSyncTask,
//      AsyncTranslogFSync, maybeFSyncTranslogs, updateFsyncTaskIfNecessary, AsyncGlobalCheckpointTask,
//      GLOBAL_CHECKPOINT_SYNC_INTERVAL_SETTING)
//   server/src/main/java/org/elasticsearch/action/support/replication/TransportWriteAction.java
//     (syncAfterWrite with request durability only), ReplicationOperation.java (updateCheckPoints
//     after write, refresh, flush and close-verification shard requests)
//   server/src/main/java/org/elasticsearch/indices/IndexingMemoryController.java (inactivity check)
//   server/src/main/java/org/elasticsearch/index/shard/RefreshListeners.java (wait_for, max listeners)
//   server/src/main/java/org/elasticsearch/action/bulk/TransportShardBulkAction.java (one sync per shard request)
//   server/src/main/java/org/elasticsearch/ResourceAlreadyExistsException.java,
//   server/src/main/java/org/elasticsearch/indices/InvalidIndexNameException.java (messages)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (resolveAndValidateAliases), IndexMetadata.java (Builder.build: alias self-conflict, routing partition size),
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexAliasesService.java
//     (the cluster state update around applyAliasActions)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexStateService.java
//     (addIndexClosedBlocks, closeRoutingTable, openIndices, VERIFIED_BEFORE_CLOSE_SETTING,
//      isIndexVerifiedBeforeClosed)
//   server/src/main/java/org/elasticsearch/action/admin/indices/close/TransportVerifyShardBeforeCloseAction.java
//     (phase 1 syncs the translog, phase 2 flushes)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (aggregateIndexSettings: validateSoftDeleteSettings, validateTranslogRetentionSettings)
//   server/src/main/java/org/elasticsearch/indices/ShardLimitValidator.java (validateShardLimit for opening)
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/AllocationService.java
//     (adaptAutoExpandReplicas), cluster/metadata/AutoExpandReplicas.java (getAutoExpandReplicaChanges,
//     getDesiredNumberOfReplicas)
//   server/src/main/java/org/elasticsearch/index/IndexService.java, index/engine/InternalEngine.java
//     (the index sort and parent field a shard's writer gets)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (updateIndexMappingsAndBuildSortOrder: the index mode's default mapping merged first)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (metadata field
//     mappers first: fields and objects defined more than once), DocumentMapper.java (validate)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java (ExtractFromSource:
//     getShard, updateShard, collectSearchShards, error; shouldUseTimeBasedId;
//     IdAndRoutingOnly.checkRoutingRequired)
//   server/src/main/java/org/elasticsearch/action/RoutingMissingException.java
//   server/src/main/java/org/elasticsearch/index/IndexMode.java (LOGSDB.getDefaultMapping)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (sequenceNumbersDisabled)
//
// The indices this node holds. The persisted cluster state (gateway.rs) is
// the list of indices: at startup each of its indices this node can serve is
// reopened as a restarted primary (primary term and metadata version + 1,
// published with the next term), a closed one on a NoOpEngine; the others
// (other shard counts, closed without verification, mappings or metadata
// this port cannot carry) are served read-only from their latest commit and
// written back to the state unchanged. Creating, deleting, closing and
// opening an index publishes new cluster states first, as the master does,
// then the data-node side follows: `indices/<uuid>/_state/state-N.st` (the
// dangling indices info) and the shards.
//
// The node lock, metadata versions and file layout follow Elasticsearch; the
// periodic tasks (refresh, retention lease sync, idle flush, translog trim)
// run on one scheduler thread instead of thread pools (JVM artifact: the
// executor zoo exists to isolate GC-heavy work).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
use core_codec_lucene::segment_infos;
use es_codec::index_metadata::{
    aliases_from_value, AliasMetadata, IndexMetadata, IndexState, NodeMetadata, SettingValue, INDEX_STATE_PREFIX,
    INDEX_VERSION_CURRENT, NODE_STATE_PREFIX, NODE_VERSION_CURRENT, TRANSPORT_VERSION,
};
use es_codec::state_format;
use es_data::mapping::{DynamicUpdate, Mapping, MappingError, TimeSeriesSettings};
use es_data::mapping_merge::MergeError;
use es_data::mapping_source::mapping_source_bytes;
use serde_json::Value;

use crate::blocks::ClusterBlock;
use crate::cluster_settings::{Allocation, ClusterSettings, ClusterSettingsUpdate, ALLOCATION_ENABLE};
use crate::aliases::{
    apply_alias_actions, check_new_index_aliases, check_not_system_name, validate_alias, validate_project, AliasAction,
    AliasHolder, AliasProject,
};
use crate::engine::{BoxErr, EngineError, EngineSettings, WriteOp, WriteResult};
use crate::errors::EsException;
use crate::gateway::{DataStreams, GatewayState, LoadedIndex};
use crate::index_templates::{
    aggregate_settings, check_not_data_stream_template, compose_mappings, creation_templates, resolve_template_aliases,
    ComposableIndexTemplate, CreationTemplates,
};
use crate::routing::{calculate_num_routing_shards, IndexRouting};
use crate::settings::{
    parse_bool_setting, parse_int_setting, parse_time_value, validate_create_settings, SettingRaw, BLOCK_SETTINGS,
    INDEX_NUMBER_OF_REPLICAS, INDEX_NUMBER_OF_SHARDS, INDEX_REFRESH_INTERVAL,
};

mod index_blocks;
mod resize;
mod migrate;
mod past_time_series;
mod rollover;
mod time_series_range;
mod update_settings;
mod unassigned;
pub use index_blocks::{AddBlockResult, VERIFIED_READ_ONLY};
pub use resize::ResizeRequest;
pub use rollover::{RolloverOutcome, RolloverRequest};
pub use update_settings::SettingsUpdate;
pub use unassigned::{enable_allows_primary, MAX_RETRIES};
use crate::shard::{now_millis, ClosedShard, IndexShard};
use crate::recovery_state::SnapshotSource;
use crate::shard_metrics::ShardMetrics;
use crate::node_stats::{IndexShards, NodeIndicesStats, OldShardsStats};
use crate::stats::{CommonStats, CommonStatsFlags, Flag, NodeMappingStats, ShardStats, StoreStats};
use crate::uuids::random_base64_uuid;

/// MetadataCreateIndexService.MAX_INDEX_NAME_BYTES
pub const MAX_INDEX_NAME_BYTES: usize = 255;
/// Strings.INVALID_FILENAME_CHARS (sorted, as printed)
pub(crate) const INVALID_FILENAME_CHARS: &str = "[' ','\"','*',',','/','<','>','?','\\','|']";
/// index.max_refresh_listeners default
pub const MAX_REFRESH_LISTENERS: usize = 1000;
/// MetadataIndexStateService.VERIFIED_BEFORE_CLOSE_SETTING
pub const VERIFIED_BEFORE_CLOSE: &str = "index.verified_before_close";
/// IndexService.RETENTION_LEASE_SYNC_INTERVAL_SETTING default
const RETENTION_LEASE_SYNC_INTERVAL: Duration = Duration::from_secs(30);
/// index.translog.retention.check_interval default
const TRANSLOG_RETENTION_CHECK_INTERVAL: Duration = Duration::from_secs(600);
/// IndexService.GLOBAL_CHECKPOINT_SYNC_INTERVAL_SETTING default (the
/// setting is registered in tests only)
const GLOBAL_CHECKPOINT_SYNC_INTERVAL: Duration = Duration::from_secs(30);
/// ReferenceDocs.MAX_SHARDS_PER_NODE as a 9.6 release renders it
const MAX_SHARDS_PER_NODE_DOCS: &str =
    "https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/size-shards?version=9.6#troubleshooting-max-shards-open";
/// IndexSettings.RETAINS_UNMAPPED_FIELDS_SETTING
const RETAINS_UNMAPPED_FIELDS: &str = "index.mapping.retains_unmapped_fields";
/// IndexVersions.UPGRADE_TO_LUCENE_10_0_0
const UPGRADE_TO_LUCENE_10_0_0: i32 = 9_000_000;
/// IndexVersions.TRACKS_UNMAPPED_FIELD_RETENTION
const TRACKS_UNMAPPED_FIELD_RETENTION: i32 = 9_122_000;
/// mapping updates one operation may need before it fails (each update
/// adds what the operation needs; another is only needed when a concurrent
/// update changed the mapping in between)
const MAX_MAPPING_UPDATE_RETRIES: usize = 8;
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
    EsException::invalid_index_name(name, desc)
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

/// MetadataMappingService.applyRequest's IndexMetadata.Builder for a
/// changed mapping: a new mapping version recorded with the version that
/// wrote it, index.retains_unmapped_fields once the mapping can keep
/// unmapped fields (never cleared), the settings the index setting
/// providers give on a mapping update (`dimensions`: a new
/// index.dimensions), one settings version bump for both, and the
/// implicit metadata version bump.
fn mapping_updated(mut meta: IndexMetadata, source: Vec<u8>, merged: &Mapping, dimensions: Option<Vec<String>>) -> IndexMetadata {
    meta.mapping = Some(source);
    meta.mapping_version += 1;
    meta.mappings_updated_version = INDEX_VERSION_CURRENT;
    let mut updated_settings = false;
    if tracks_unmapped_field_retention(&meta)
        && meta.setting(RETAINS_UNMAPPED_FIELDS) != Some("true")
        && merged.can_retain_unmapped_fields()
    {
        meta.settings.insert(RETAINS_UNMAPPED_FIELDS.to_string(), SettingValue::Str("true".into()));
        updated_settings = true;
    }
    if let Some(dimensions) = dimensions {
        meta.settings.insert(crate::settings::INDEX_DIMENSIONS.to_string(), SettingValue::List(dimensions));
        updated_settings = true;
    }
    if updated_settings {
        meta.settings_version += 1;
    }
    meta.version += 1;
    meta
}

/// TimeSeriesIndexSettingsProvider.onUpdateMappings over an index's
/// metadata and its merged mapping: the new index.dimensions, if it
/// changes, also set on the merged mapping's time_series settings.
fn dimensions_update(meta: &IndexMetadata, merged: &mut Mapping) -> Result<Option<Vec<String>>, EsException> {
    let Some((dimensions, version)) = meta_tsid_dimensions(meta) else {
        return Ok(None);
    };
    let updated = crate::time_series_provider::on_update_mappings(&dimensions, merged)?;
    if let (Some(new), Some(ts)) = (&updated, merged.time_series.as_mut()) {
        ts.tsid_dimensions = Some((new.clone(), version));
    }
    Ok(updated)
}

/// A refused mapping update as MapperService reports it: the merge's own
/// exceptions as they are, parse and build failures wrapped.
pub fn merge_exception(e: MergeError) -> EsException {
    match e {
        MergeError::IllegalArgument(m) => EsException::illegal_argument(m),
        // MapperException: an ElasticsearchException without a status of its own
        MergeError::Mapper(m) => EsException::new("mapper_exception", m, 500),
        MergeError::MapperParsing(m) => EsException::new("mapper_parsing_exception", m, 400),
        MergeError::Parse(e) => mapping_exception(e),
        MergeError::NullPointer(m) => EsException::new("null_pointer_exception", m, 500),
    }
}

/// A mapping parse failure as MapperService reports it: the
/// "Failed to parse mapping: ..." exception caused by the parser's own.
pub fn mapping_exception(e: MappingError) -> EsException {
    if e.error_type == "feature_not_supported" {
        return EsException::not_supported(e.reason);
    }
    // thrown while the parsed mapping is built: reported alone (a
    // MapperException has no status of its own)
    if e.cause_type.is_empty() {
        let status = if matches!(e.error_type, "mapper_exception" | "illegal_state_exception") { 500 } else { 400 };
        return EsException::new(e.error_type, e.reason, status);
    }
    if let Some(detail) = e.detail {
        return EsException::new(e.error_type, e.reason, 400).with_cause(error_cause(*detail));
    }
    let inner = e.reason.strip_prefix("Failed to parse mapping: ").unwrap_or(&e.reason).to_string();
    // a NullPointerException without a message: "Failed to parse mapping: null"
    let null_reason = e.cause_type == "null_pointer_exception" && inner == "null";
    let mut cause = EsException::new(e.cause_type, inner, 400);
    cause.is_elasticsearch = !crate::errors::is_java_exception(e.cause_type);
    cause.null_reason = null_reason;
    if let Some(chain) = e.nested.into_iter().rev().fold(None, |inner: Option<EsException>, (ty, reason)| {
        let mut ex = EsException::new(ty, reason, 400);
        ex.is_elasticsearch = !crate::errors::is_java_exception(ty);
        Some(match inner {
            Some(i) => ex.with_cause(i),
            None => ex,
        })
    }) {
        cause = cause.with_cause(chain);
    }
    EsException::new(e.error_type, e.reason, 400).with_cause(cause)
}

/// An exception the mapping parser carries in full.
fn error_cause(c: es_data::mapping::ErrorCause) -> EsException {
    let mut ex = EsException::new(&c.error_type, c.reason.clone().unwrap_or_else(|| "null".into()), 400);
    ex.null_reason = c.reason.is_none();
    ex.is_elasticsearch = c.is_elasticsearch;
    ex.own_xcontent = c.own_xcontent;
    match c.caused_by {
        Some(inner) => ex.with_cause(error_cause(*inner)),
        None => ex,
    }
}

// ---------------------------------------------------------- index service

/// An index of the persisted cluster state this node cannot serve as a
/// writable primary (see `servable`): served read-only from its latest
/// commit, its state documents kept unchanged.
#[derive(Debug, Clone)]
pub struct ForeignIndex {
    pub uuid: String,
    pub path: PathBuf,
    /// decoded IndexMetadata body
    pub metadata: Value,
    /// resolved mapping source
    pub mapping: Option<Value>,
    pub number_of_shards: u32,
    /// the aliases of the metadata (none when they cannot be decoded)
    pub aliases: BTreeMap<String, AliasMetadata>,
    pub system: bool,
    /// index.version.created
    pub created: i32,
    /// how its documents are spread over its shards (search routing picks
    /// shards with it); the reason when that routing is not supported
    pub routing: Result<IndexRouting, String>,
    /// IndexShard's isTimeBasedIndex (the ReadOnlyEngine's leaf sorter);
    /// the reason when the mapping cannot be read
    pub time_based: Result<bool, String>,
    /// the per-field similarity its searchers score with
    /// (Mapping::similarity; None: the default BM25 for every field); the
    /// reason when the mapping cannot be read
    pub similarity: Result<Option<Arc<core_codec_lucene::search::PerFieldSimilarity>>, String>,
}

/// Validates an alias filter against the index it is added to (the query
/// parser lives in the REST layer).
pub type FilterValidator<'a> = dyn Fn(&IndexMetadata, &str, &[u8]) -> Result<(), EsException> + 'a;

struct Timers {
    /// index.refresh_interval (None: never scheduled), and whether the
    /// index sets it explicitly (a shard then never goes search idle)
    refresh_interval: Option<Duration>,
    explicit_refresh: bool,
    next_refresh: Option<Instant>,
    next_lease_sync: Instant,
    next_trim: Instant,
    /// index.translog.durability async: the AsyncTranslogFSync task on
    /// index.translog.sync_interval (None: request durability, no task)
    sync_interval: Duration,
    next_fsync: Option<Instant>,
    /// the global checkpoint sync task (AsyncGlobalCheckpointTask)
    next_global_checkpoint_sync: Instant,
}

/// One shard of an index on this node (its primary; None once closed) and
/// the refresh=wait_for listeners waiting on it.
struct ShardCell {
    shard: Mutex<Option<IndexShard>>,
    refreshed: Condvar,
    waiters: AtomicUsize,
}

impl ShardCell {
    fn new(shard: IndexShard) -> ShardCell {
        ShardCell { shard: Mutex::new(Some(shard)), refreshed: Condvar::new(), waiters: AtomicUsize::new(0) }
    }

    fn empty() -> ShardCell {
        ShardCell { shard: Mutex::new(None), refreshed: Condvar::new(), waiters: AtomicUsize::new(0) }
    }
}

/// One index held by this node: its metadata and its shards, all primaries
/// here.
pub struct IndexService {
    name: String,
    uuid: String,
    path: PathBuf,
    replicas: AtomicU32,
    routing: IndexRouting,
    /// the mapping and its source (`{"_doc":{...}}`, None when the index
    /// has none); replaced by dynamic mapping updates
    mapping: RwLock<(Arc<Mapping>, Option<Value>)>,
    metadata: Mutex<IndexMetadata>,
    /// by shard id; every cell empty when the index is closed
    shards: Vec<ShardCell>,
    /// the index was closed: its shards answer index_closed_exception
    closed: AtomicBool,
    /// the copies of a closed index (NoOpEngine), by shard id
    closed_shards: Mutex<Vec<ClosedShard>>,
    /// the UUID of the temporary block of a closing that has not closed
    /// the index (MetadataIndexStateService.createIndexClosingBlock)
    closing_block: Mutex<Option<String>>,
    /// each shard's Store size cache, by shard id (the service is built
    /// anew whenever its copies are, at creation, recovery, close and open)
    store_sizes: Vec<crate::shard_stats::StoreSizeCache>,
    timers: Mutex<Timers>,
    /// by shard, each replica copy: unassigned (why), or assigned to a
    /// node other than this one
    copies: Mutex<Vec<Vec<ReplicaCopy>>>,
    /// by shard id: why the primary has no started copy here (its cell
    /// is empty), None for a started primary (and every copy of a closed
    /// index)
    primaries: Mutex<Vec<Option<UnassignedPrimary>>>,
}

/// The UnassignedInfo of a primary without a started copy: the enable
/// decider has not let it be allocated, or it failed to start as often as
/// MaxRetryAllocationDecider allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnassignedPrimary {
    /// UnassignedInfo.Reason
    pub reason: &'static str,
    /// unassignedTimeMillis
    pub at_millis: i64,
    /// UnassignedInfo.failedAllocations
    pub failed_attempts: u32,
    /// UnassignedInfo.message of the last failure
    pub details: Option<String>,
    /// UnassignedInfo.AllocationStatus
    pub allocation_status: &'static str,
    /// ShardRouting.RecoveryPriority
    pub priority: &'static str,
    /// the recovery source: EXISTING_STORE (the copy has a store here),
    /// else EMPTY_STORE
    pub existing_store: bool,
}

/// The UnassignedInfo and RecoveryPriority of an unassigned replica copy.
/// On a single node only primaries are assigned: every replica stays
/// unassigned with the info IndexRoutingTable.Builder gave it when the
/// index routing was initialized (initializeAsNew, initializeAsRecovery,
/// initializeAsFromCloseToOpen, initializeAsFromOpenToClose) or the
/// replica added (MetadataUpdateSettingsService: REPLICA_ADDED).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnassignedReplica {
    /// UnassignedInfo.Reason
    pub reason: &'static str,
    /// unassignedTimeMillis
    pub at_millis: i64,
    /// ShardRouting.RecoveryPriority
    pub priority: &'static str,
    /// UnassignedInfo.failedAllocations: the copy's failed recoveries in
    /// a row
    pub failed_allocations: u32,
    /// UnassignedInfo.message ("failed shard on node [..]: ..."), and the
    /// failure's description (its details)
    pub message: Option<String>,
    pub failure: Option<String>,
    /// UnassignedInfo.failedNodeIds and lastAllocatedNodeId
    pub failed_node_ids: Vec<String>,
    pub last_node: Option<String>,
    /// UnassignedInfo.delayed: a copy of a node that left, not allocated
    /// before index.unassigned.node_left.delayed_timeout passes
    pub delayed: bool,
    /// UnassignedInfo.lastAllocationStatus, its lower-case name
    pub allocation_status: &'static str,
}

/// A replica copy the routing table assigns to another node
/// (ShardRouting of an initializing or started replica)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedReplica {
    pub node_id: String,
    pub allocation_id: String,
    /// STARTED, else INITIALIZING (recovering from the primary)
    pub started: bool,
    /// the UnassignedInfo an initializing copy keeps until it starts
    pub unassigned_info: Option<UnassignedReplica>,
    /// ExpectedShardSizeEstimator: the primary's size when the copy was
    /// assigned, -1 when unknown
    pub expected_shard_size: i64,
}

/// One replica copy of a shard
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaCopy {
    Unassigned(UnassignedReplica),
    Assigned(AssignedReplica),
}

impl ReplicaCopy {
    pub fn assigned(&self) -> Option<&AssignedReplica> {
        match self {
            ReplicaCopy::Assigned(a) => Some(a),
            ReplicaCopy::Unassigned(_) => None,
        }
    }

    pub fn unassigned(&self) -> Option<&UnassignedReplica> {
        match self {
            ReplicaCopy::Unassigned(u) => Some(u),
            ReplicaCopy::Assigned(_) => None,
        }
    }
}

impl UnassignedReplica {
    fn now(reason: &'static str, priority: &'static str) -> UnassignedReplica {
        UnassignedReplica::at(reason, now_millis(), priority)
    }

    /// An unassigned copy with no failure
    pub fn at(reason: &'static str, at_millis: i64, priority: &'static str) -> UnassignedReplica {
        UnassignedReplica {
            reason,
            at_millis,
            priority,
            failed_allocations: 0,
            message: None,
            failure: None,
            failed_node_ids: Vec::new(),
            last_node: None,
            delayed: false,
            allocation_status: "no_attempt",
        }
    }
}

/// What a change of IndicesService.update_replica_routing changed besides
/// the in-sync ids (which it finds itself)
#[derive(Debug, Clone, Copy, Default)]
pub struct RoutingChange {
    /// the routing table: a copy assigned, started, failed or updated
    pub routing: bool,
}

/// What IndicesService.state_view reads of the cluster state.
#[derive(Debug, Clone)]
pub struct StateView {
    /// ClusterState.version
    pub version: i64,
    /// ClusterState.stateUUID
    pub state_uuid: String,
    /// the global metadata as stored (`meta-data`)
    pub global: Option<es_codec::smile::SmileValue>,
    /// the default project's fields as stored, without its id
    pub project: Vec<(String, es_codec::smile::SmileValue)>,
}

impl std::fmt::Debug for IndexService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IndexService[{}/{}]", self.name, self.uuid)
    }
}

thread_local! {
    /// The shards this thread holds locked (their cells' addresses): an
    /// action run while one is held (a percolator query's fetch, made
    /// while the shard parses the document) must not lock it again
    static HELD: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The index whose shard request this thread runs (the index a
    /// document parses for)
    static WRITING: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The name of the index whose operations this thread writes, while it
/// writes them (SearchExecutionContext.index() of the document parse).
pub fn writing_index() -> Option<String> {
    WRITING.with(|w| w.borrow().clone())
}

/// Sets the index being written for its scope.
struct Writing(Option<String>);

impl Writing {
    fn set(name: &str) -> Writing {
        Writing(WRITING.with(|w| w.replace(Some(name.to_string()))))
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        let previous = self.0.take();
        WRITING.with(|w| *w.borrow_mut() = previous);
    }
}

/// A locked shard of an index; waking its refresh waiters on release.
pub struct ShardGuard<'a> {
    guard: MutexGuard<'a, Option<IndexShard>>,
    cell: &'a ShardCell,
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
        let addr = self.cell as *const ShardCell as usize;
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(i) = h.iter().rposition(|a| *a == addr) {
                h.swap_remove(i);
            }
        });
        if self.cell.waiters.load(Ordering::SeqCst) > 0 {
            self.cell.refreshed.notify_all();
        }
    }
}

impl IndexService {
    fn new(
        metadata: IndexMetadata,
        path: PathBuf,
        mapping: Arc<Mapping>,
        shards: Vec<IndexShard>,
    ) -> Result<IndexService, BoxErr> {
        assert_eq!(shards.len(), metadata.number_of_shards() as usize, "one shard per shard id");
        Self::build(metadata, path, mapping, shards.into_iter().map(ShardCell::new).collect(), Vec::new())
    }

    /// A closed index whose copies are assigned here (replicated closed
    /// indices: every copy of an index closed by a verified close is
    /// allocated, on a NoOpEngine).
    fn new_closed(
        metadata: IndexMetadata,
        path: PathBuf,
        mapping: Arc<Mapping>,
        closed_shards: Vec<ClosedShard>,
    ) -> Result<IndexService, BoxErr> {
        assert_eq!(closed_shards.len(), metadata.number_of_shards() as usize, "one copy per shard id");
        let cells = closed_shards.iter().map(|_| ShardCell::empty()).collect();
        Self::build(metadata, path, mapping, cells, closed_shards)
    }

    fn build(
        metadata: IndexMetadata,
        path: PathBuf,
        mapping: Arc<Mapping>,
        shards: Vec<ShardCell>,
        closed_shards: Vec<ClosedShard>,
    ) -> Result<IndexService, BoxErr> {
        let routing = IndexRouting::from_metadata(&metadata)?;
        let (refresh_interval, explicit_refresh) = refresh_schedule(&metadata)?;
        let translog = crate::translog_settings::translog_settings(&|k| metadata.setting(k).map(str::to_string))
            .map_err(|e| e.reason)?;
        let sync_interval = Duration::from_millis(translog.sync_interval_ms as u64);
        let mapping_source = match &metadata.mapping {
            Some(bytes) => Some(serde_json::from_slice(bytes)?),
            None => None,
        };
        let now = Instant::now();
        // initializeAsRecovery: the routing of an index of the recovered
        // state (creation, close and open replace it)
        let recovered = UnassignedReplica::now("CLUSTER_RECOVERED", "UNASSIGNED_UNEXPECTED");
        let copies = Mutex::new(vec![
            vec![ReplicaCopy::Unassigned(recovered); metadata.number_of_replicas() as usize];
            metadata.number_of_shards() as usize
        ]);
        let primaries = Mutex::new(vec![None; metadata.number_of_shards() as usize]);
        let store_interval = crate::settings::store_stats_refresh_interval(&|k| metadata.setting(k).map(str::to_string))
            .map_err(|e| e.reason)?;
        let store_sizes =
            (0..metadata.number_of_shards()).map(|_| crate::shard_stats::StoreSizeCache::new(store_interval)).collect();
        let idle_after = crate::settings::search_idle_after(&|k| metadata.setting(k).map(str::to_string));
        for cell in &shards {
            if let Some(shard) = cell.shard.lock().unwrap().as_mut() {
                shard.set_search_idle_after(idle_after);
            }
        }
        Ok(IndexService {
            name: metadata.name.clone(),
            uuid: metadata.uuid().to_string(),
            path,
            replicas: AtomicU32::new(metadata.number_of_replicas()),
            routing,
            mapping: RwLock::new((mapping, mapping_source)),
            metadata: Mutex::new(metadata),
            shards,
            closed: AtomicBool::new(!closed_shards.is_empty()),
            closed_shards: Mutex::new(closed_shards),
            closing_block: Mutex::new(None),
            store_sizes,
            timers: Mutex::new(Timers {
                refresh_interval,
                explicit_refresh,
                next_refresh: refresh_interval.map(|d| now + d),
                next_lease_sync: now + RETENTION_LEASE_SYNC_INTERVAL,
                next_trim: now + TRANSLOG_RETENTION_CHECK_INTERVAL,
                sync_interval,
                next_fsync: (translog.durability == crate::translog_settings::Durability::Async)
                    .then(|| now + sync_interval),
                next_global_checkpoint_sync: now + GLOBAL_CHECKPOINT_SYNC_INTERVAL,
            }),
            copies,
            primaries,
        })
    }

    /// Why each primary has no started copy, by shard id (None: started).
    pub fn unassigned_primaries(&self) -> Vec<Option<UnassignedPrimary>> {
        self.primaries.lock().unwrap().clone()
    }

    /// Whether the primary of shard `id` is active (a closed index's
    /// copies are).
    pub fn primary_active(&self, id: u32) -> bool {
        self.primaries.lock().unwrap().get(id as usize).is_none_or(Option::is_none)
    }

    /// Whether some primary of the index has no started copy.
    pub fn has_unassigned_primary(&self) -> bool {
        self.primaries.lock().unwrap().iter().any(Option::is_some)
    }

    /// The number of active primaries.
    pub fn active_primaries(&self) -> u32 {
        self.primaries.lock().unwrap().iter().filter(|p| p.is_none()).count() as u32
    }

    /// The replica copies of each shard, by shard, in copy order.
    pub fn replica_copies(&self) -> Vec<Vec<ReplicaCopy>> {
        self.copies.lock().unwrap().clone()
    }

    /// Whether a replica copy is assigned to another node
    pub fn has_assigned_replicas(&self) -> bool {
        self.copies.lock().unwrap().iter().flatten().any(|c| c.assigned().is_some())
    }

    /// The unassigned replica copies of shard `shard`
    pub fn unassigned_replicas_of(&self, shard: u32) -> Vec<UnassignedReplica> {
        let copies = self.copies.lock().unwrap();
        copies.get(shard as usize).map_or_else(Vec::new, |c| c.iter().filter_map(|c| c.unassigned().cloned()).collect())
    }

    /// The in-sync allocation id of each shard's primary: the in-sync id
    /// that is not a replica copy's ("" when there is none)
    pub fn primary_allocation_ids(&self) -> Vec<String> {
        let meta = self.metadata.lock().unwrap();
        let copies = self.copies.lock().unwrap();
        (0..meta.number_of_shards() as usize)
            .map(|s| {
                let replica_ids: Vec<&str> = copies
                    .get(s)
                    .map(|c| c.iter().filter_map(|c| c.assigned().map(|a| a.allocation_id.as_str())).collect())
                    .unwrap_or_default();
                meta.in_sync_allocations
                    .get(&(s as i32))
                    .and_then(|ids| ids.iter().find(|id| !replica_ids.contains(&id.as_str())))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// RoutingNodes.initializeShard of the unassigned replica copy
    /// `copy` of `shard` on `node_id`: the copy, with a new allocation id,
    /// keeps its UnassignedInfo while it initializes. The allocation id,
    /// or None when that copy is not unassigned.
    pub fn initialize_replica(&self, shard: u32, copy: usize, node_id: &str, expected_shard_size: i64) -> Option<String> {
        let mut copies = self.copies.lock().unwrap();
        let copy = copies.get_mut(shard as usize)?.get_mut(copy)?;
        let info = copy.unassigned().cloned()?;
        let allocation_id = crate::uuids::random_base64_uuid();
        *copy = ReplicaCopy::Assigned(AssignedReplica {
            node_id: node_id.to_string(),
            allocation_id: allocation_id.clone(),
            started: false,
            unassigned_info: Some(info),
            expected_shard_size,
        });
        Some(allocation_id)
    }

    /// The unassigned replica copy `copy` of `shard`, updated in place
    /// (UnassignedIterator.updateUnassigned). Whether it changed.
    pub fn update_unassigned(&self, shard: u32, copy: usize, update: impl FnOnce(&mut UnassignedReplica)) -> bool {
        let mut copies = self.copies.lock().unwrap();
        let Some(ReplicaCopy::Unassigned(info)) = copies.get_mut(shard as usize).and_then(|c| c.get_mut(copy)) else {
            return false;
        };
        let before = info.clone();
        update(info);
        *info != before
    }

    /// RoutingNodes.startShard of an initializing replica, and
    /// IndexMetadataUpdater.shardStarted: its allocation id joins the
    /// in-sync ones. Whether the copy was initializing.
    pub fn start_replica(&self, shard: u32, allocation_id: &str) -> bool {
        let mut copies = self.copies.lock().unwrap();
        let Some(copy) = copies.get_mut(shard as usize).and_then(|c| {
            c.iter_mut().find(|c| c.assigned().is_some_and(|a| a.allocation_id == allocation_id && !a.started))
        }) else {
            return false;
        };
        if let ReplicaCopy::Assigned(a) = copy {
            a.started = true;
            a.unassigned_info = None;
            // RoutingNodes.startShard: UNAVAILABLE_EXPECTED_SHARD_SIZE
            a.expected_shard_size = -1;
        }
        let mut meta = self.metadata.lock().unwrap();
        let ids = meta.in_sync_allocations.entry(shard as i32).or_default();
        if !ids.iter().any(|id| id == allocation_id) {
            ids.push(allocation_id.to_string());
        }
        true
    }

    /// The replica copy of `shard` with `allocation_id`, if assigned
    pub fn assigned_replica(&self, shard: u32, allocation_id: &str) -> Option<AssignedReplica> {
        let copies = self.copies.lock().unwrap();
        copies.get(shard as usize)?.iter().filter_map(ReplicaCopy::assigned).find(|a| a.allocation_id == allocation_id).cloned()
    }

    /// AllocationService.applyFailedShards of an assigned replica copy:
    /// unassigned (ALLOCATION_FAILED, or RECOVERY_CANCELLED when the master
    /// cancelled its recovery) with "failed shard on node [..]: message",
    /// one more failed allocation and its node among the failed ones (both
    /// carried over from the UnassignedInfo an initializing copy keeps),
    /// and out of the in-sync ids when `mark_as_stale`. Whether the copy
    /// was assigned.
    pub fn fail_replica(
        &self,
        shard: u32,
        allocation_id: &str,
        message: &str,
        failure: Option<String>,
        mark_as_stale: bool,
        cancelled: bool,
    ) -> bool {
        let mut copies = self.copies.lock().unwrap();
        let Some(copy) = copies
            .get_mut(shard as usize)
            .and_then(|c| c.iter_mut().find(|c| c.assigned().is_some_and(|a| a.allocation_id == allocation_id)))
        else {
            return false;
        };
        let Some(failed) = copy.assigned().cloned() else { return false };
        let current = failed.unassigned_info.as_ref();
        let failed_allocations = current.map_or(0, |i| i.failed_allocations);
        let failed_node_ids = match current {
            Some(i) if !cancelled => {
                let mut ids = i.failed_node_ids.clone();
                if !ids.contains(&failed.node_id) {
                    ids.push(failed.node_id.clone());
                }
                ids
            }
            Some(i) => i.failed_node_ids.clone(),
            None => Vec::new(),
        };
        let mut info = UnassignedReplica::now(
            if cancelled { "RECOVERY_CANCELLED" } else { "ALLOCATION_FAILED" },
            // RoutingNodes.failShard: moveToUnassigned
            "UNASSIGNED_UNEXPECTED",
        );
        info.message = Some(format!("failed shard on node [{}]: {message}", failed.node_id));
        info.failure = if cancelled { None } else { failure };
        info.failed_allocations = if cancelled { failed_allocations } else { failed_allocations + 1 };
        info.failed_node_ids = failed_node_ids;
        info.last_node = Some(failed.node_id.clone());
        *copy = ReplicaCopy::Unassigned(info);
        drop(copies);
        if mark_as_stale {
            self.remove_in_sync_id(shard, allocation_id);
        }
        true
    }

    /// CancelAllocationCommand.execute of an assigned replica copy:
    /// RoutingNodes.failShard with UnassignedInfo(REROUTE_CANCELLED, null),
    /// then RoutingAllocation.removeAllocationId. Whether the copy was
    /// assigned.
    pub fn cancel_replica(&self, shard: u32, allocation_id: &str) -> bool {
        let mut all = self.copies.lock().unwrap();
        let Some(copies) = all.get_mut(shard as usize) else { return false };
        let Some(at) = copies.iter().position(|c| c.assigned().is_some_and(|a| a.allocation_id == allocation_id)) else {
            return false;
        };
        // RoutingNodes.failShard: moveToUnassigned, which adds the copy
        // after the unassigned ones (the allocation takes them in order)
        copies.remove(at);
        copies.push(ReplicaCopy::Unassigned(UnassignedReplica::now("REROUTE_CANCELLED", "UNASSIGNED_UNEXPECTED")));
        drop(all);
        self.remove_in_sync_id(shard, allocation_id);
        true
    }

    /// IndexMetadataUpdater.removeStaleIdsWithoutRoutings and
    /// RoutingAllocation.removeAllocationId: `allocation_id` leaves the
    /// in-sync ids of `shard`. Whether it was one.
    pub fn remove_in_sync_id(&self, shard: u32, allocation_id: &str) -> bool {
        let mut meta = self.metadata.lock().unwrap();
        let Some(ids) = meta.in_sync_allocations.get_mut(&(shard as i32)) else { return false };
        let before = ids.len();
        ids.retain(|id| id != allocation_id);
        ids.len() != before
    }

    /// AllocationService.disassociateDeadNodes: the replica copies on a
    /// node that left, unassigned (NODE_LEFT, "node_left [id]", delayed
    /// while index.unassigned.node_left.delayed_timeout is positive). Whether
    /// any was.
    pub fn disassociate_node(&self, node_id: &str) -> bool {
        let delayed = self.node_left_delayed_timeout() > 0;
        let mut copies = self.copies.lock().unwrap();
        let mut changed = false;
        for copy in copies.iter_mut().flatten() {
            if copy.assigned().is_some_and(|a| a.node_id == node_id) {
                let mut info = UnassignedReplica::now("NODE_LEFT", "UNASSIGNED_UNEXPECTED");
                info.message = Some(format!("node_left [{node_id}]"));
                info.last_node = Some(node_id.to_string());
                info.delayed = delayed;
                *copy = ReplicaCopy::Unassigned(info);
                changed = true;
            }
        }
        changed
    }

    /// index.unassigned.node_left.delayed_timeout, in milliseconds
    pub fn node_left_delayed_timeout(&self) -> i64 {
        const SETTING: &str = "index.unassigned.node_left.delayed_timeout";
        let meta = self.metadata.lock().unwrap();
        // validated when set
        meta.setting(SETTING).and_then(|v| crate::settings::parse_time_value(v, SETTING).ok()).unwrap_or(60_000)
    }

    /// The in-sync allocation ids of `shard`
    pub fn in_sync_ids(&self, shard: u32) -> std::collections::BTreeSet<String> {
        let meta = self.metadata.lock().unwrap();
        meta.in_sync_allocations.get(&(shard as i32)).map(|ids| ids.iter().cloned().collect()).unwrap_or_default()
    }

    /// IndexRoutingTable.Builder.initializeEmpty: every replica copy
    /// unassigned for `reason` from now on.
    fn initialize_routing(&self, reason: &'static str, priority: &'static str) {
        let mut copies = self.copies.lock().unwrap();
        for shard in copies.iter_mut() {
            let n = shard.len();
            *shard = vec![ReplicaCopy::Unassigned(UnassignedReplica::now(reason, priority)); n];
        }
    }

    /// The index is closed (IndexMetadata.State.CLOSE).
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn number_of_replicas(&self) -> u32 {
        self.replicas.load(Ordering::SeqCst)
    }

    pub fn mapping(&self) -> Arc<Mapping> {
        self.mapping.read().unwrap().0.clone()
    }

    /// The mapping built anew for changed static settings, which no shard
    /// holds: the index is closed, or its shards were unassigned to be
    /// assigned again with it.
    pub(crate) fn replace_mapping(&self, mapping: Arc<Mapping>) {
        self.mapping.write().unwrap().0 = mapping;
    }

    /// The stored mapping source (`{"_doc":{...}}`), if the index has one.
    pub fn mapping_source(&self) -> Option<Value> {
        self.mapping.read().unwrap().1.clone()
    }

    /// An index setting's text as Settings.get gives it (None: unset).
    pub fn setting_text(&self, key: &str) -> Option<String> {
        match self.metadata.lock().unwrap().settings.get(key)? {
            SettingValue::Str(s) => Some(s.clone()),
            SettingValue::List(l) => Some(format!("[{}]", l.join(", "))),
        }
    }

    pub fn metadata(&self) -> IndexMetadata {
        self.metadata.lock().unwrap().clone()
    }

    /// IndexSortConfig.hasPrimarySortOnField: the field the index sort
    /// (configured, or the index mode's default) sorts by first
    pub fn primary_sort_field(&self) -> Option<String> {
        let meta = self.metadata.lock().unwrap();
        index_sort_specs(&meta).ok()?.into_iter().next().map(|s| s.field)
    }

    /// IndexMetadata.isSystem
    pub fn is_system(&self) -> bool {
        self.metadata.lock().unwrap().system
    }

    /// The index's cluster blocks (ClusterBlocks.Builder.addBlocks over its
    /// state and index.blocks.* settings).
    pub fn blocks(&self) -> Vec<&'static ClusterBlock> {
        let meta = self.metadata.lock().unwrap();
        let mut blocks = crate::blocks::index_blocks(self.is_closed(), |k| meta.setting(k));
        if self.closing_block().is_some() {
            blocks.insert(0, &crate::blocks::INDEX_CLOSING_BLOCK);
        }
        blocks
    }

    /// The UUID of the index's temporary closing block, while it has one
    pub fn closing_block(&self) -> Option<String> {
        self.closing_block.lock().unwrap().clone()
    }

    pub fn number_of_shards(&self) -> u32 {
        self.shards.len() as u32
    }

    /// IndexRouting.ExtractFromSource for a time_series index, before an
    /// index, get or delete operation is routed: a routing value fails as
    /// Elasticsearch fails it; the operation itself is not supported yet
    /// (documents are not routed by their dimensions here).
    pub fn check_document_routing(&self, routing: Option<&str>) -> Result<(), EsException> {
        if self.routing.is_extract_from_source() && routing.is_some() {
            return Err(crate::time_series::routing_error(&self.name, self.routing.mode_name(), "specifying routing"));
        }
        Ok(())
    }

    /// IndexRouting.getShard / deleteShard: the shard of the document an
    /// operation names by id (a time_series index: the routing hash the id
    /// carries; an invalid id is not found), routing checked against a
    /// required _routing first.
    pub fn id_shard(&self, id: &str, routing: Option<&str>) -> Result<u32, EsException> {
        self.check_routing_required(id, routing)?;
        self.routing.id_shard(&self.name, id, routing)
    }

    /// IndexRouting.IdAndRoutingOnly.checkRoutingRequired: an index whose
    /// mapping requires _routing refuses an operation by id without one
    /// (RoutingMissingException, SliceMissingException in a slice-enabled
    /// index; a time_series index never requires it).
    pub fn check_routing_required(&self, id: &str, routing: Option<&str>) -> Result<(), EsException> {
        let mapping = self.mapping();
        if routing.is_none() && mapping.slice_enabled && mapping.routing_required() {
            return Err(EsException::new("slice_missing_exception", format!("slice is required for [{}]/[{id}]", self.name), 400)
                .with_index(&self.name, "_na_"));
        }
        if routing.is_none() && mapping.routing_required() {
            return Err(EsException::new("routing_missing_exception", format!("routing is required for [{}]/[{id}]", self.name), 400)
                .with_index(&self.name, "_na_"));
        }
        Ok(())
    }

    /// The shard of a time_series document whose routing fields hash to
    /// `hash` (ExtractFromSource.indexShard).
    pub fn hash_shard(&self, hash: i32) -> u32 {
        self.routing.shard_num(hash)
    }

    /// IndexMetadata.getRoutingPaths: index.routing_path as a list.
    pub fn routing_paths(&self) -> Vec<String> {
        meta_routing_paths(&self.metadata.lock().unwrap())
    }

    /// IndexRouting.ForIndexDimensions: the dimension paths a document's
    /// tsid is built from while it is routed, and the index version that
    /// lays the tsid out; None when the index routes by its routing path.
    pub fn tsid_dimensions(&self) -> Option<(Vec<String>, i32)> {
        meta_tsid_dimensions(&self.metadata.lock().unwrap())
    }

    /// IndexRouting.IdAndRoutingIndexRouting.shouldUseTimeBasedId: the
    /// documents of a logsdb, logsdb_columnar or columnar index created on
    /// or after TIME_BASED_K_ORDERED_DOC_ID (or between its backport and
    /// UPGRADE_TO_LUCENE_10_0_0) get K-ordered ids
    /// (IndexRequest.autoGenerateTimeBasedId).
    pub fn uses_time_based_ids(&self) -> bool {
        const TIME_BASED_K_ORDERED_DOC_ID: i32 = 9_002_000;
        const TIME_BASED_K_ORDERED_DOC_ID_BACKPORT: i32 = 8_520_000;
        const UPGRADE_TO_LUCENE_10_0_0: i32 = 9_000_000;
        let meta = self.metadata.lock().unwrap();
        let get = |k: &str| meta.setting(k).map(str::to_string);
        let mode = crate::settings::settings_index_mode(&get);
        let created = get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        matches!(mode, crate::settings::IndexMode::Logsdb | crate::settings::IndexMode::LogsdbColumnar | crate::settings::IndexMode::Columnar)
            && ((TIME_BASED_K_ORDERED_DOC_ID_BACKPORT..UPGRADE_TO_LUCENE_10_0_0).contains(&created)
                || created >= TIME_BASED_K_ORDERED_DOC_ID)
    }

    /// IndexRouting.ExtractFromSource.updateShard: a time_series index
    /// takes no updates.
    pub fn check_update_routing(&self) -> Result<(), EsException> {
        if self.routing.is_extract_from_source() {
            return Err(crate::time_series::routing_error(&self.name, self.routing.mode_name(), "update"));
        }
        Ok(())
    }

    /// IndexRouting.ExtractFromSource.collectSearchShards: a time_series
    /// index is not searched by routing value.
    pub fn check_search_routing(&self) -> Result<(), EsException> {
        if self.routing.is_extract_from_source() {
            return Err(crate::time_series::routing_error(&self.name, self.routing.mode_name(), "searching with a specified routing"));
        }
        Ok(())
    }

    /// The shard of a document with this id and routing (IndexRouting; a
    /// partitioned index refuses a missing routing).
    pub fn shard_for(&self, id: &str, routing: Option<&str>) -> Result<u32, EsException> {
        self.routing.shard_id(id, routing)
    }

    /// The routing of this index, for search routing values.
    pub fn routing(&self) -> IndexRouting {
        self.routing
    }

    /// Lock one shard; an index removed meanwhile is not found.
    pub fn shard(&self, id: u32) -> Result<ShardGuard<'_>, EsException> {
        let cell = &self.shards[id as usize];
        let guard = cell.shard.lock().unwrap();
        if guard.is_none() {
            if self.is_closed() {
                return Err(EsException::index_closed(&self.name, &self.uuid));
            }
            if !self.primary_active(id) {
                // the shard has no active copy to send the request to
                return Err(no_shard_available());
            }
            return Err(EsException::index_not_found(&self.name));
        }
        HELD.with(|h| h.borrow_mut().push(cell as *const ShardCell as usize));
        Ok(ShardGuard { guard, cell })
    }

    /// `f` over the copy of shard `id` of a closed index (its NoOpEngine
    /// copy here); index_closed_exception's absence: the index is open
    pub fn with_closed_shard<R>(&self, id: u32, f: impl FnOnce(&mut ClosedShard) -> R) -> Result<R, EsException> {
        let mut copies = self.closed_shards.lock().unwrap();
        match copies.get_mut(id as usize) {
            Some(copy) => Ok(f(copy)),
            None if self.is_closed() => Err(EsException::new("shard_not_found_exception", "no such shard", 404)
                .with_shard(&self.name, &self.uuid, id)),
            None => Err(EsException::illegal_argument(format!("index [{}] is not closed", self.name))),
        }
    }

    /// Whether this thread holds the shard locked (locking it again would
    /// never return).
    pub fn shard_held_here(&self, id: u32) -> bool {
        let addr = &self.shards[id as usize] as *const ShardCell as usize;
        HELD.with(|h| h.borrow().contains(&addr))
    }

    fn engine_error(&self, shard: u32, e: crate::engine::EngineError) -> EsException {
        EsException::from_engine(e, &self.name, &self.uuid, shard)
    }

    /// TransportShardBulkAction on the primary of one shard: every
    /// operation of the shard request in order, then one translog fsync
    /// (durability=request) and the after-write flush/roll check. An
    /// operation that introduces fields has `update_mapping` merge and
    /// publish its mapping update (MappingUpdatedAction, waiting for the
    /// master) and runs again; the shard is released meanwhile, as the
    /// update takes the cluster state lock, which is never taken while
    /// holding a shard.
    fn write(
        &self,
        shard_id: u32,
        ops: &[WriteOp],
        update_mapping: &dyn Fn(&IndexService, &DynamicUpdate) -> Result<(), EsException>,
    ) -> Result<Vec<Result<WriteResult, EsException>>, EsException> {
        let results = self.write_ops(shard_id, ops, update_mapping)?;
        self.finish_shard_request(shard_id)?;
        Ok(results.into_iter().map(|(r, _)| r).collect())
    }

    /// The operations of `write`, without the translog fsync and the
    /// after-write check that end a shard request (a bulk request reads
    /// the shard between them for its update items).
    fn write_ops(
        &self,
        shard_id: u32,
        ops: &[WriteOp],
        update_mapping: &dyn Fn(&IndexService, &DynamicUpdate) -> Result<(), EsException>,
    ) -> Result<Vec<(Result<WriteResult, EsException>, Option<String>)>, EsException> {
        let _writing = Writing::set(&self.name);
        let mut shard = self.shard(shard_id)?;
        let mut results = Vec::with_capacity(ops.len());
        for op in ops {
            let mut updates = 0;
            let result = loop {
                let written = shard.write(op);
                let parsed_id = shard.engine.take_parsed_id();
                match written {
                    Err(EngineError::MappingUpdateRequired(update)) if updates < MAX_MAPPING_UPDATE_RETRIES => {
                        updates += 1;
                        drop(shard);
                        let applied = update_mapping(self, &update);
                        shard = self.shard(shard_id)?;
                        if let Err(e) = applied {
                            break (Err(e), None);
                        }
                    }
                    other => break (other.map_err(|e| self.engine_error(shard_id, e)), parsed_id),
                }
            };
            results.push(result);
        }
        Ok(results)
    }

    /// The end of a shard request: one translog fsync (request
    /// durability: TransportWriteAction's syncAfterWrite), the after-write
    /// flush/roll check, and the global checkpoint the replication
    /// operation reports (updateCheckPoints).
    fn finish_shard_request(&self, shard_id: u32) -> Result<(), EsException> {
        let mut shard = self.shard(shard_id)?;
        if !shard.engine.async_durability() {
            shard.engine.sync_translog().map_err(|e| self.engine_error(shard_id, e))?;
        }
        shard.after_write_operation().map_err(|e| self.engine_error(shard_id, e))?;
        shard.engine.update_global_checkpoint_on_primary();
        Ok(())
    }

    /// IndexService.updateMetadata for new settings: the replica count, and
    /// a changed refresh interval, which refreshes every shard at once
    /// (maybeRefreshEngine(force), so documents become visible whichever
    /// way the interval moved) and restarts the refresh task.
    fn apply_settings(&self, metadata: IndexMetadata) -> Result<(), BoxErr> {
        let (interval, explicit) = refresh_schedule(&metadata)?;
        let translog = crate::translog_settings::translog_settings(&|k| metadata.setting(k).map(str::to_string))
            .map_err(|e| e.reason)?;
        // IndexShard.onSettingsChanged: the engines read the translog
        // and merge scheduler settings anew
        let auto_throttle = crate::merge_scheduler::auto_throttle(&|k| metadata.setting(k).map(str::to_string));
        for id in 0..self.number_of_shards() {
            if let Ok(mut shard) = self.shard(id) {
                shard.engine.set_translog_settings(&translog);
                shard.engine.set_auto_throttle(auto_throttle);
            }
        }
        // TimestampBounds.updateEndTime: documents take the new bounds;
        // the total fields settings' update consumers
        let get = |k: &str| metadata.setting(k).map(str::to_string);
        let idle_after = crate::settings::search_idle_after(&get);
        for id in 0..self.number_of_shards() {
            if let Ok(mut shard) = self.shard(id) {
                shard.set_search_idle_after(idle_after);
            }
        }
        let bounds = time_series_settings(&metadata.name, &get, meta_routing_paths(&metadata), meta_tsid_dimensions(&metadata))
            .map_err(|e| e.reason)?;
        let limits = crate::settings::field_limits(&get).map_err(|e| e.reason)?;
        let strings = crate::settings::dynamic_strings(&get).map_err(|e| e.reason)?;
        let current = self.mapping();
        if current.time_series != bounds || current.field_limits != limits || current.dynamic_strings != strings {
            let mut mapping = (*current).clone();
            mapping.time_series = bounds;
            mapping.field_limits = limits;
            mapping.dynamic_strings = strings;
            let mapping = Arc::new(mapping);
            self.mapping.write().unwrap().0 = mapping.clone();
            for id in 0..self.number_of_shards() {
                if let Ok(mut shard) = self.shard(id) {
                    shard.engine.set_mapping(mapping.clone());
                }
            }
        }
        self.replicas.store(metadata.number_of_replicas(), Ordering::SeqCst);
        {
            // RoutingTable.Builder.updateNumberOfReplicas: added copies are
            // unassigned as REPLICA_ADDED; IndexRoutingTable.removeReplica
            // removes the first unassigned copy, else the first
            // initializing one, else the first
            let mut copies = self.copies.lock().unwrap();
            let n = metadata.number_of_replicas() as usize;
            for shard in copies.iter_mut() {
                while shard.len() > n {
                    let at = shard
                        .iter()
                        .position(|c| c.unassigned().is_some())
                        .or_else(|| shard.iter().position(|c| c.assigned().is_some_and(|a| !a.started)))
                        .unwrap_or(0);
                    shard.remove(at);
                }
                while shard.len() < n {
                    shard.push(ReplicaCopy::Unassigned(UnassignedReplica::now("REPLICA_ADDED", "UNASSIGNED_EXPECTED")));
                }
            }
        }
        *self.metadata.lock().unwrap() = metadata;
        let mut timers = self.timers.lock().unwrap();
        // updateFsyncTaskIfNecessary: no task with request durability; a
        // new one, or the running one rescheduled when its interval
        // changed, with async durability
        let sync_interval = Duration::from_millis(translog.sync_interval_ms as u64);
        if translog.durability == crate::translog_settings::Durability::Request {
            timers.next_fsync = None;
        } else if timers.next_fsync.is_none() || timers.sync_interval != sync_interval {
            timers.next_fsync = Some(Instant::now() + sync_interval);
        }
        timers.sync_interval = sync_interval;
        let changed = timers.refresh_interval != interval;
        timers.refresh_interval = interval;
        timers.explicit_refresh = explicit;
        if !changed {
            return Ok(());
        }
        timers.next_refresh = interval.map(|d| Instant::now() + d);
        drop(timers);
        for id in 0..self.number_of_shards() {
            let Ok(mut shard) = self.shard(id) else {
                break; // closed: a NoOpEngine does not refresh
            };
            let listeners = self.shards[id as usize].waiters.load(Ordering::SeqCst) > 0;
            if let Err(e) = shard.scheduled_refresh(explicit, listeners) {
                eprintln!("[{}][{id}] forced refresh failed after interval change: {e}", self.name);
            }
        }
        Ok(())
    }

    /// MapperService.reloadSearchAnalyzers: the names of the reloadable
    /// search analyzers that use `resource` (every one for none), rebuilt
    /// with the synonyms sets `sets` reads unless `preview`. The index's
    /// mapping and its shards' engines take the rebuilt analyzers (the
    /// in-place reload of ReloadableCustomAnalyzer, which every reference
    /// to the analyzer observes).
    pub fn reload_search_analyzers(
        &self,
        resource: Option<&str>,
        preview: bool,
        sets: &dyn es_data::analysis::SynonymSetsReader,
    ) -> Result<Vec<String>, EsException> {
        let current = self.mapping().analysis.clone();
        let outcome = current.reload(resource, preview, sets);
        if let Some(reloaded) = outcome.analyzers {
            let reloaded = Arc::new(reloaded);
            let mapping = {
                let mut guard = self.mapping.write().unwrap();
                let mut mapping = (*guard.0).clone();
                mapping.analysis = reloaded;
                let mapping = Arc::new(mapping);
                guard.0 = mapping.clone();
                mapping
            };
            for id in 0..self.number_of_shards() {
                if let Ok(mut shard) = self.shard(id) {
                    shard.engine.set_mapping(mapping.clone());
                }
            }
        }
        match outcome.failure {
            Some(e) => Err(crate::settings::analysis_exception(e)),
            None => Ok(outcome.names),
        }
    }

    /// Take a merged mapping and the index metadata that records it.
    fn apply_mapping(&self, mapping: Mapping, metadata: IndexMetadata) -> Result<(), BoxErr> {
        let source = match &metadata.mapping {
            Some(bytes) => Some(serde_json::from_slice(bytes)?),
            None => None,
        };
        let mapping = Arc::new(mapping);
        *self.mapping.write().unwrap() = (mapping.clone(), source);
        *self.metadata.lock().unwrap() = metadata;
        for id in 0..self.number_of_shards() {
            if let Ok(mut shard) = self.shard(id) {
                shard.engine.set_mapping(mapping.clone());
            }
        }
        Ok(())
    }

    /// The refresh API: every shard (TransportShardRefreshAction per shard);
    /// a shard without an active primary is neither refreshed nor failed.
    pub fn refresh(&self) -> Result<(), EsException> {
        for id in 0..self.number_of_shards() {
            if !self.primary_active(id) {
                continue;
            }
            self.refresh_primary(id)?;
        }
        Ok(())
    }

    /// TransportShardRefreshAction on a shard's primary: refreshed, then
    /// its checkpoints updated as after any replication action
    /// (updateCheckPoints)
    pub fn refresh_primary(&self, id: u32) -> Result<(), EsException> {
        let mut shard = self.shard(id)?;
        shard.refresh().map_err(|e| self.engine_error(id, e))?;
        shard.engine.update_global_checkpoint_on_primary();
        Ok(())
    }

    /// refresh=true after a write: the shard the shard request wrote to
    /// (PostWriteRefresh), not the index's other shards.
    pub fn refresh_shard(&self, id: u32) -> Result<(), EsException> {
        let mut shard = self.shard(id)?;
        shard.refresh().map_err(|e| self.engine_error(id, e))?;
        Ok(())
    }

    /// IndexService.getNodeMappingStats: the mappers of the mapping (none
    /// without a mapping: MappingLookup.EMPTY) and the segments of the
    /// copies' last commits.
    pub fn node_mapping_stats(&self) -> NodeMappingStats {
        let num_fields = {
            let guard = self.mapping.read().unwrap();
            let (mapping, source) = &*guard;
            match source {
                None => 0,
                Some(_) => {
                    // MappingLookup.getTotalMapperCount: the metadata mappers, then
                    // the object and field mappers below the root (multi-fields
                    // and aliases included; runtime fields cannot be mapped here)
                    let metadata = crate::node_stats::BUILT_IN_METADATA_MAPPERS
                        + if mapping.time_series.is_some() { crate::node_stats::TIME_SERIES_METADATA_MAPPERS } else { 0 };
                    metadata + mapping.total_fields_count() as i64
                }
            }
        };
        let mut num_leaves = 0i64;
        if self.is_closed() {
            for copy in self.closed_shards.lock().unwrap().iter() {
                num_leaves += crate::shard_stats::commit_num_leaves(copy.path()).unwrap_or(0);
            }
        } else {
            for cell in &self.shards {
                let guard = cell.shard.lock().unwrap();
                if let Some(shard) = guard.as_ref() {
                    num_leaves += crate::shard_stats::commit_num_leaves(shard.path()).unwrap_or(0);
                }
            }
        }
        crate::node_stats::node_mapping_stats(num_fields, num_leaves)
    }

    /// The statistics OldShardsStats.beforeIndexShardClosed reads off copy
    /// `id` as it closes.
    fn closing_shard_stats(&self, id: usize, shard: &IndexShard) -> Option<CommonStats> {
        crate::shard_stats::shard_level_stats(shard, &self.store_sizes[id], &OldShardsStats::flags(), 0).ok()
    }

    /// The closing statistics of every started copy (a closed index's
    /// NoOpEngine copies have a new shard's counters: nothing to keep).
    fn closing_stats(&self) -> Vec<CommonStats> {
        let mut out = Vec::new();
        for (id, cell) in self.shards.iter().enumerate() {
            let guard = cell.shard.lock().unwrap();
            if let Some(stats) = guard.as_ref().and_then(|shard| self.closing_shard_stats(id, shard)) {
                out.push(stats);
            }
        }
        out
    }

    /// TransportDataStreamsStatsAction.shardOperation on each copy this
    /// node holds, by shard id: the copy's store statistics and the largest @timestamp of its searcher (getMaxTimestamp: the
    /// points' maximum, else the doc values skippers' global maximum, not
    /// below 0). A closed index's NoOpEngine copies search no segment.
    pub fn data_stream_shard_stats(&self) -> Result<Vec<(u32, StoreStats, i64)>, EsException> {
        let flags = CommonStatsFlags::from_flags(&[Flag::Store]);
        let stats = self.shard_stats(&flags)?;
        let store = |s: &ShardStats| s.common_stats.store.clone().unwrap_or_default();
        if self.is_closed() {
            return Ok(stats.iter().map(|(id, s)| (*id, store(s), 0)).collect());
        }
        let mut out = Vec::with_capacity(stats.len());
        for (id, s) in &stats {
            let guard = self.shards[*id as usize].shard.lock().unwrap();
            let max = match guard.as_ref() {
                Some(shard) => {
                    let reader = shard.engine.open_reader(crate::engine::Scope::External).map_err(|e| EsException::internal(e.to_string()))?;
                    max_timestamp(&reader).map_err(|e| EsException::internal(e.to_string()))?
                }
                None => 0,
            };
            out.push((*id, store(s), max));
        }
        Ok(out)
    }

    /// TransportIndicesStatsAction.shardOperation on each copy this node
    /// holds, by shard id: the started copies of an open index, the
    /// NoOpEngine copies of a closed one.
    pub fn shard_stats(&self, flags: &CommonStatsFlags) -> Result<Vec<(u32, ShardStats)>, EsException> {
        if self.is_closed() {
            let copies = self.closed_shards.lock().unwrap();
            return copies
                .iter()
                .enumerate()
                .map(|(id, c)| Ok((id as u32, crate::shard_stats::closed_shard_stats(c, &self.store_sizes[id], flags)?)))
                .collect();
        }
        let mut out = Vec::with_capacity(self.shards.len());
        for (id, cell) in self.shards.iter().enumerate() {
            let guard = cell.shard.lock().unwrap();
            if let Some(shard) = guard.as_ref() {
                // RefreshListeners.pendingCount
                let listeners = cell.waiters.load(Ordering::SeqCst) as i32;
                out.push((id as u32, crate::shard_stats::shard_stats(shard, &self.store_sizes[id], flags, listeners)?));
            }
        }
        Ok(out)
    }

    /// IndicesSegmentsRequest on each copy this node holds, by shard id:
    /// the started copies of an open index, the NoOpEngine copies of a
    /// closed one.
    pub fn shard_segments(&self) -> Result<Vec<(u32, Vec<crate::shard_segments::Segment>)>, EsException> {
        if self.is_closed() {
            let copies = self.closed_shards.lock().unwrap();
            return copies
                .iter()
                .enumerate()
                .map(|(id, c)| Ok((id as u32, crate::shard_segments::closed_shard_segments(c)?)))
                .collect();
        }
        let mut out = Vec::with_capacity(self.shards.len());
        for (id, cell) in self.shards.iter().enumerate() {
            let guard = cell.shard.lock().unwrap();
            if let Some(shard) = guard.as_ref() {
                out.push((id as u32, crate::shard_segments::shard_segments(shard)?));
            }
        }
        Ok(out)
    }

    /// The RecoveryState of each copy this node holds, by shard id: the
    /// started copies of an open index, the NoOpEngine copies of a closed
    /// one.
    pub fn recovery_states(&self) -> Vec<(u32, crate::recovery_state::RecoveryState)> {
        if self.is_closed() {
            let copies = self.closed_shards.lock().unwrap();
            return copies.iter().enumerate().map(|(id, c)| (id as u32, c.recovery_state().clone())).collect();
        }
        let mut out = Vec::with_capacity(self.shards.len());
        for (id, cell) in self.shards.iter().enumerate() {
            let guard = cell.shard.lock().unwrap();
            if let Some(shard) = guard.as_ref() {
                out.push((id as u32, shard.recovery_state().clone()));
            }
        }
        out
    }

    /// The statistics counters of one shard.
    pub fn shard_metrics(&self, id: u32) -> Result<Arc<ShardMetrics>, EsException> {
        Ok(self.shard(id)?.engine.metrics().clone())
    }

    /// The flush API on every shard (wait_if_ongoing=true).
    pub fn flush(&self, force: bool) -> Result<(), EsException> {
        for id in 0..self.number_of_shards() {
            if self.primary_active(id) {
                self.flush_shard(id, force)?;
            }
        }
        Ok(())
    }

    /// TransportShardFlushAction's primary operation on one shard
    pub fn flush_shard(&self, id: u32, force: bool) -> Result<(), EsException> {
        let mut shard = self.shard(id)?;
        shard.flush(force).map_err(|e| self.engine_error(id, e))?;
        // a replication action: updateCheckPoints
        shard.engine.update_global_checkpoint_on_primary();
        Ok(())
    }

    /// IndexShard.acquireIndexCommitForSnapshot then the snapshot of one
    /// shard: an open copy is flushed and stays locked while `f` reads its
    /// last commit, so no write or merge changes its files meanwhile; a
    /// closed copy's files do not change. `f` gets the Lucene directory and
    /// the copy's last synced global checkpoint.
    pub fn with_snapshot_commit<T>(
        &self,
        id: u32,
        f: impl FnOnce(&std::path::Path, i64) -> Result<T, EsException>,
    ) -> Result<T, EsException> {
        if self.is_closed() {
            let copies = self.closed_shards.lock().unwrap();
            let copy = copies.get(id as usize).ok_or_else(|| EsException::index_closed(&self.name, &self.uuid))?;
            return f(&copy.index_dir(), copy.local_checkpoint());
        }
        let mut shard = self.shard(id)?;
        shard.flush(true).map_err(|e| self.engine_error(id, e))?;
        shard.engine.update_global_checkpoint_on_primary();
        let checkpoint = shard.engine.global_checkpoint();
        let dir = shard.engine.index_dir().to_path_buf();
        f(&dir, checkpoint)
    }

    /// TransportAnalyzeIndexDiskUsageAction.shardOperation on every copy
    /// this node holds: IndexShard.acquireLastIndexCommit (flushed first
    /// when `flush`), its commit analyzed while the copy stays locked, so
    /// no write or merge changes its files meanwhile. A closed copy's
    /// NoOpEngine serves its last commit, which does not change (its flush
    /// does nothing).
    pub fn analyze_disk_usage(&self, flush: bool) -> Result<Vec<(u32, crate::disk_usage::IndexDiskUsageStats)>, EsException> {
        if self.is_closed() {
            let copies = self.closed_shards.lock().unwrap();
            return copies
                .iter()
                .enumerate()
                .map(|(id, c)| {
                    let stats = crate::disk_usage::analyze(&c.index_dir()).map_err(|e| EsException::internal(e.to_string()))?;
                    Ok((id as u32, stats))
                })
                .collect();
        }
        let mut out = Vec::new();
        for id in 0..self.number_of_shards() {
            let mut shard = self.shard(id)?;
            if flush {
                shard.flush(false).map_err(|e| self.engine_error(id, e))?;
            }
            let stats = crate::disk_usage::analyze(shard.engine.index_dir()).map_err(|e| EsException::internal(e.to_string()))?;
            out.push((id, stats));
        }
        Ok(out)
    }

    /// The force merge API on every shard (TransportForceMergeAction's
    /// shard operation, IndexShard.forceMerge), one shard after the other
    /// as on the force_merge thread pool of one thread.
    pub fn force_merge(
        &self,
        flush: bool,
        max_num_segments: i32,
        only_expunge_deletes: bool,
        force_merge_uuid: &str,
    ) -> Result<(), EsException> {
        for id in 0..self.number_of_shards() {
            self.force_merge_shard(id, flush, max_num_segments, only_expunge_deletes, force_merge_uuid)?;
        }
        Ok(())
    }

    /// IndexShard.forceMerge on one shard
    pub fn force_merge_shard(
        &self,
        id: u32,
        flush: bool,
        max_num_segments: i32,
        only_expunge_deletes: bool,
        force_merge_uuid: &str,
    ) -> Result<(), EsException> {
        let mut shard = self.shard(id)?;
        shard
            .engine
            .force_merge(flush, max_num_segments, only_expunge_deletes, force_merge_uuid)
            .map_err(|e| self.engine_error(id, e))
    }

    /// refresh=wait_for (RefreshListeners.addOrNotify) on one shard: block
    /// until the operation at `seq_no` is searchable. Returns
    /// forced_refresh: true when too many listeners wait and the request
    /// refreshed itself.
    pub fn wait_for_refresh(&self, shard_id: u32, seq_no: i64) -> Result<bool, EsException> {
        let cell = &self.shards[shard_id as usize];
        let mut guard = cell.shard.lock().unwrap();
        {
            let Some(shard) = guard.as_mut() else {
                return Ok(false); // closed: listeners are released unforced
            };
            if shard.engine.external_refreshed_checkpoint() >= seq_no {
                return Ok(false);
            }
            if cell.waiters.load(Ordering::SeqCst) >= MAX_REFRESH_LISTENERS {
                shard.refresh().map_err(|e| self.engine_error(shard_id, e))?;
                cell.refreshed.notify_all();
                return Ok(true);
            }
        }
        cell.waiters.fetch_add(1, Ordering::SeqCst);
        loop {
            guard = cell.refreshed.wait(guard).unwrap();
            match guard.as_ref() {
                None => break,
                Some(s) if s.engine.external_refreshed_checkpoint() >= seq_no => break,
                Some(_) => {}
            }
        }
        cell.waiters.fetch_sub(1, Ordering::SeqCst);
        Ok(false)
    }

    /// One scheduler pass: the index's periodic tasks that are due, each
    /// over every shard (the IndexService tasks iterate its shards). Gives
    /// the replication actions due on shards with copies on other nodes.
    fn tick(&self, now: Instant) -> Vec<(u32, ReplicaSync)> {
        let mut timers = self.timers.lock().unwrap();
        let due = |t: &mut Instant, every: Duration| {
            if now >= *t {
                *t = now + every;
                true
            } else {
                false
            }
        };
        let (interval, explicit_refresh) = (timers.refresh_interval, timers.explicit_refresh);
        let refresh_due = match (timers.next_refresh.as_mut(), interval) {
            (Some(t), Some(every)) => due(t, every),
            _ => false,
        };
        let lease_due = due(&mut timers.next_lease_sync, RETENTION_LEASE_SYNC_INTERVAL);
        let trim_due = due(&mut timers.next_trim, TRANSLOG_RETENTION_CHECK_INTERVAL);
        let sync_interval = timers.sync_interval;
        let fsync_due = match timers.next_fsync.as_mut() {
            Some(t) => due(t, sync_interval),
            None => false,
        };
        let gcp_due = due(&mut timers.next_global_checkpoint_sync, GLOBAL_CHECKPOINT_SYNC_INTERVAL);
        drop(timers);
        let mut replica_syncs = Vec::new();
        if !(refresh_due || lease_due || trim_due || fsync_due || gcp_due) {
            return replica_syncs;
        }
        if self.is_closed() {
            // a NoOpEngine neither refreshes nor flushes; the lease sync
            // and translog trim tasks still run over it
            let mut copies = self.closed_shards.lock().unwrap();
            for (id, copy) in copies.iter_mut().enumerate() {
                let report = |task: &str, e: &dyn std::fmt::Display| eprintln!("[{}][{id}] failed to execute {task}: {e}", self.name);
                if lease_due {
                    if let Err(e) = copy.sync_retention_leases() {
                        report("retention lease sync", &e);
                    }
                }
                if trim_due {
                    if let Err(e) = copy.trim_unreferenced_translog_files() {
                        report("trim translog", &e);
                    }
                }
            }
            return replica_syncs;
        }
        for id in 0..self.number_of_shards() {
            let Ok(mut shard) = self.shard(id) else {
                return replica_syncs;
            };
            let copies_elsewhere = shard.tracker().tracked().next().is_some();
            let report = |task: &str, e: &dyn std::fmt::Display| eprintln!("[{}][{id}] failed to execute {task}: {e}", self.name);
            if refresh_due {
                let listeners = self.shards[id as usize].waiters.load(Ordering::SeqCst) > 0;
                if let Err(e) = shard.scheduled_refresh(explicit_refresh, listeners) {
                    report("refresh", &e);
                }
            }
            if lease_due {
                if let Err(e) = shard.sync_retention_leases() {
                    report("retention lease sync", &e);
                }
                if copies_elsewhere {
                    replica_syncs.push((id, ReplicaSync::RetentionLeases));
                }
            }
            if trim_due {
                if let Err(e) = shard.engine.trim_unreferenced_translog_files() {
                    report("trim translog", &e);
                }
            }
            // IndexService.maybeFSyncTranslogs
            if fsync_due && shard.engine.async_durability() && shard.engine.translog_sync_needed() {
                if let Err(e) = shard.engine.sync_translog() {
                    report("translog_sync", &e);
                }
            }
            if gcp_due {
                if copies_elsewhere {
                    // IndexShard.maybeSyncGlobalCheckpoint("background")
                    if shard.global_checkpoint_sync_needed() {
                        replica_syncs.push((id, ReplicaSync::GlobalCheckpoint));
                    }
                } else {
                    shard.engine.maybe_sync_global_checkpoint();
                }
            }
        }
        replica_syncs
    }

    /// Close every shard (releasing its files) and wake every waiter.
    fn close(&self) {
        for cell in &self.shards {
            let mut guard = cell.shard.lock().unwrap();
            *guard = None;
            drop(guard);
            cell.refreshed.notify_all();
        }
        self.closed_shards.lock().unwrap().clear();
    }
}

/// IndexSettings.getRefreshInterval: the scheduled interval (None for -1
/// or 0, which AbstractAsyncTask never schedules) and whether the index sets
/// it explicitly.
fn refresh_schedule(metadata: &IndexMetadata) -> Result<(Option<Duration>, bool), BoxErr> {
    let refresh = metadata.setting(INDEX_REFRESH_INTERVAL);
    let refresh_ms = match refresh {
        Some(text) => parse_time_value(text, INDEX_REFRESH_INTERVAL).map_err(|e| e.reason)?,
        None => crate::settings::DEFAULT_REFRESH_INTERVAL_MS as i64,
    };
    Ok(((refresh_ms > 0).then(|| Duration::from_millis(refresh_ms as u64)), refresh.is_some()))
}

// --------------------------------------------------------- indices service

/// An index to delete: (name, uuid, the service when served here)
type DeletionTarget = (String, String, Option<Arc<IndexService>>);

/// IndexGraveyard tombstones for deleted indices
fn tombstones(targets: &[DeletionTarget]) -> Vec<(String, String)> {
    targets.iter().map(|(n, u, _)| (n.clone(), u.clone())).collect()
}

/// A parsed create-index request (CreateIndexRequest after the REST layer).
#[derive(Debug, Clone, Default)]
pub struct CreateIndexRequest {
    /// the index name, date math resolved
    pub name: String,
    /// the name as the request gave it (index.provided_name), when it
    /// differs from `name`
    pub provided_name: Option<String>,
    /// flattened request settings (not yet "index."-normalized)
    pub settings: BTreeMap<String, SettingRaw>,
    /// the mapping definition (`{"properties": ...}`), None when absent or empty
    pub mapping: Option<Value>,
    /// the request's aliases (names resolved), in request order
    pub aliases: Vec<(String, AliasMetadata)>,
    /// wait_for_active_shards: None for the default, -1 for all
    pub wait_for_active_shards: Option<i32>,
    /// the request's ack timeout in milliseconds (None: the default), which
    /// also bounds the wait for active shards
    pub ack_timeout: Option<i64>,
    /// a system index created from its descriptor
    /// (CreateIndexClusterStateUpdateRequest.systemIndexDescriptor): no
    /// template applies (the descriptor does not allow templates) and the
    /// index metadata is flagged system
    pub system: bool,
    /// the data stream whose backing index this is
    /// (CreateIndexClusterStateUpdateRequest.dataStreamName): its template
    /// applies (lookupTemplateForDataStream, by the data stream's name), the
    /// index setting providers run for a data stream, and the data stream
    /// is published with the index
    pub data_stream: Option<String>,
    /// with `data_stream`, the new index is the generation of an existing
    /// data stream a rollover gives it (MetadataRolloverService.
    /// rolloverDataStream) rather than a new data stream's first index
    pub data_stream_generation: Option<u64>,
    /// with `data_stream` and `data_stream_generation`, the new index is a
    /// past backing index of a time_series data stream
    /// (MetadataCreateDataStreamService.createPastBackingIndex): it joins
    /// the data stream first in its indices (DataStream.unsafeAddBackingIndex)
    pub past_backing_index: bool,
    /// with `data_stream` and `data_stream_generation`, the new index is a
    /// failure store index (CreateIndexClusterStateUpdateRequest
    /// .isFailureIndex): the template's settings pass
    /// filterUserDefinedSettings, its mappings are the failure store's,
    /// and the index joins the data stream's failure indices
    pub failure_index: bool,
    /// a data stream this request auto-creates initializes its failure
    /// store (CreateIndexRequest.initializeFailureStore: a document headed
    /// for the failure store creates it)
    pub initialize_failure_store: bool,
}

/// A change create_index_locked publishes with the new index: given the
/// new index's metadata, the metadata of the indices served here and the
/// data streams, the other indices' new metadata.
pub(crate) type AlsoChange<'a> =
    dyn Fn(&mut IndexMetadata, &[IndexMetadata], &DataStreams) -> Result<Vec<IndexMetadata>, EsException> + 'a;

/// AutoCreateAction's decision for an index to create, given the composable
/// template (name, template) that matches it, if any.
pub type AutoCreateCheck<'a> = dyn Fn(Option<(&str, &ComposableIndexTemplate)>) -> Result<(), EsException> + 'a;

pub struct IndicesService {
    env: NodeEnvironment,
    foreign: BTreeMap<String, ForeignIndex>,
    indices: RwLock<BTreeMap<String, Arc<IndexService>>>,
    /// the persisted cluster state; its lock serialises creation and
    /// deletion (the master's cluster-state update thread)
    pub(crate) gateway: crate::master_service::MasterQueue,
    /// the metadata's cluster settings (the persistent ones are the
    /// gateway's too); written under the gateway lock
    pub(crate) cluster_settings: RwLock<ClusterSettings>,
    /// the counters of the copies closed on this node (IndicesService's
    /// OldShardsStats index event listener)
    old_shards_stats: Mutex<OldShardsStats>,
    stopped: AtomicBool,
    /// this node as the allocation filters see it (DiscoveryNode)
    local_node: RwLock<crate::allocation_filters::NodeView>,
    /// what loads an index's search-time resources once its shards start
    shard_start_hook: RwLock<Option<ShardStartHook>>,
    /// what replicates a primary's periodic syncs to its copies on other
    /// nodes
    replica_sync_hook: RwLock<Option<ReplicaSyncHook>>,
    /// what verifies a shard's copies on other nodes before it closes
    close_verify_hook: RwLock<Option<CloseVerifyHook>>,
    /// what waits for the other nodes to apply a published state version
    publication_waiter: RwLock<Option<PublicationWaiter>>,
    /// what counts the other non-frozen data nodes of the cluster
    data_node_counter: RwLock<Option<DataNodeCounter>>,
}

/// The periodic replication actions of a primary with copies on other
/// nodes (IndexService's global checkpoint and retention lease tasks)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplicaSync {
    /// GlobalCheckpointSyncAction
    GlobalCheckpoint,
    /// RetentionLeaseBackgroundSyncAction
    RetentionLeases,
}

/// What runs a ReplicaSync of an index's shard (given the index and the
/// shard), outside any shard lock
pub type ReplicaSyncHook = Arc<dyn Fn(&Arc<IndexService>, u32, ReplicaSync) + Send + Sync>;

/// The wait of a cluster state update task's listener for its publication:
/// until the other nodes of the cluster applied the state version (or
/// failed to)
pub type PublicationWaiter = Arc<dyn Fn(i64) + Send + Sync>;

/// The number of nodes besides this one in the cluster state with a role
/// that can contain data other than data_frozen (ShardLimitValidator's
/// hasNonFrozen)
pub type DataNodeCounter = Arc<dyn Fn() -> i64 + Send + Sync>;

/// TransportVerifyShardBeforeCloseAction's replication: a phase (phase 1:
/// the translog synced; phase 2: verified and flushed) run on the copies
/// on other nodes of a primary held here (the index, the shard id, the
/// primary, the closing block's UUID, whether phase 1, the close request's
/// ack timeout in milliseconds)
pub type CloseVerifyHook =
    Arc<dyn Fn(&IndexService, u32, &mut IndexShard, &str, bool, Option<i64>) -> Result<(), EsException> + Send + Sync>;

/// IndicesService's beforeIndexShardRecovery listener: what an index's
/// shards do before they recover (MapperService.reloadSearchAnalyzers with
/// no resource: the synonyms sets of its search analyzers are read).
pub type ShardStartHook = Arc<dyn Fn(&IndexService) -> Result<(), EsException> + Send + Sync>;

/// Why an index of the cluster state is not reopened as a writable primary
/// here (it is then served read-only).
fn servable(idx: &LoadedIndex, env: &NodeEnvironment) -> Result<(IndexMetadata, Mapping), String> {
    let meta = idx.parse().map_err(|e| e.to_string())?;
    // a closed index has its copies assigned only when a verified close
    // closed it (MetadataIndexStateService.isIndexVerifiedBeforeClosed)
    if meta.state != IndexState::Open && meta.setting(VERIFIED_BEFORE_CLOSE) != Some("true") {
        return Err("closed indices not verified before closing are not supported yet".into());
    }
    let shards = meta.number_of_shards();
    if meta.primary_terms.len() != shards as usize {
        return Err(format!("{} primary terms for {shards} shards", meta.primary_terms.len()));
    }
    // every shard's in-sync copy must be here: this node is the only one
    // (an open index's shard without one never started: it recovers an
    // empty store once allocated)
    for shard in 0..shards {
        if meta.in_sync_allocations.get(&(shard as i32)).and_then(|ids| ids.first()).is_none() {
            if meta.state == IndexState::Open {
                continue;
            }
            return Err(format!("no in-sync copy of shard {shard}"));
        }
        if !env.index_path(&idx.uuid).join(shard.to_string()).is_dir() {
            return Err(format!("shard {shard} is not on this node"));
        }
    }
    let mapping = servable_metadata(&meta)?;
    Ok((meta, mapping))
}

/// What an index's metadata needs for this node to serve it: its
/// index.mapping.* settings, routing, mapping and source modes. Returns its
/// mapping, or why it cannot be served.
pub(crate) fn servable_metadata(meta: &IndexMetadata) -> Result<Mapping, String> {
    // the index.mapping.* settings change how documents are parsed and
    // mapped (limits, parameter defaults, dynamic strings); those this node
    // does not implement leave the index read-only
    if let Some(key) = meta.settings.keys().find(|k| {
        k.starts_with("index.mapping.")
            && k.as_str() != RETAINS_UNMAPPED_FIELDS
            && k.as_str() != crate::time_series::INDEX_MAPPING_SYNTHETIC_ID
            && !crate::settings::is_supported_index_setting(k)
    }) {
        return Err(format!("index setting [{key}] is not supported yet"));
    }
    IndexRouting::from_metadata(meta)?;
    let mapping = load_mapping(meta).map_err(|e| e.to_string())?;
    if mapping.source.mode.rebuilt() {
        // synthetic source reads the _ignored_source layout and fallback
        // copies of the version this node writes
        if meta.setting("index.version.created") != Some(INDEX_VERSION_CURRENT.to_string().as_str()) {
            return Err("synthetic _source of an index created by another version is not supported yet".into());
        }
        if let Some(reason) = es_data::synthetic::unsupported_reason(&mapping) {
            return Err(reason);
        }
    }
    Ok(mapping)
}

fn foreign_entry(idx: &LoadedIndex, env: &NodeEnvironment) -> ForeignIndex {
    let number_of_shards = idx
        .metadata
        .pointer("/settings/index.number_of_shards")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let aliases = match idx.metadata.get("aliases").map(aliases_from_value).transpose() {
        Ok(a) => a.unwrap_or_default(),
        Err(e) => {
            eprintln!("[{}] aliases cannot be decoded, the index is served without them: {e}", idx.name);
            BTreeMap::new()
        }
    };
    ForeignIndex {
        uuid: idx.uuid.clone(),
        path: env.index_path(&idx.uuid),
        metadata: idx.metadata.clone(),
        mapping: idx.mapping_source.as_ref().and_then(|s| serde_json::from_slice(s).ok()),
        number_of_shards,
        aliases,
        system: idx.metadata.get("system").and_then(Value::as_bool).unwrap_or(false),
        created: idx
            .metadata
            .pointer("/settings/index.version.created")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        routing: idx.parse().map_err(|e| e.to_string()).and_then(|meta| IndexRouting::from_metadata(&meta)),
        time_based: idx
            .parse()
            .and_then(|meta| load_mapping(&meta))
            .map(|mapping| crate::merge_policy::is_time_based(&mapping))
            .map_err(|e| e.to_string()),
        similarity: match idx.parse().and_then(|meta| load_mapping(&meta)) {
            Ok(mapping) => Ok(mapping.similarity().map(Arc::new)),
            // without a mapping to read: the default, unless the settings
            // define a similarity or a field names boolean
            Err(e) if configures_similarity(&idx.metadata, idx.mapping_source.as_deref()) => Err(e.to_string()),
            Err(_) => Ok(None),
        },
    }
}

/// Whether an index's metadata defines a similarity (index.similarity.*)
/// or its mapping source names the boolean one (the only one besides BM25
/// that needs no definition).
fn configures_similarity(metadata: &Value, mapping_source: Option<&[u8]>) -> bool {
    fn names_boolean(v: &Value) -> bool {
        match v {
            Value::Object(m) => m.iter().any(|(k, v)| (k == "similarity" && v.as_str() == Some("boolean")) || names_boolean(v)),
            Value::Array(a) => a.iter().any(names_boolean),
            _ => false,
        }
    }
    let defines = metadata
        .get("settings")
        .and_then(Value::as_object)
        .is_some_and(|s| s.keys().any(|k| k.starts_with(crate::settings::INDEX_SIMILARITY_PREFIX)));
    let mapping: Option<Value> = mapping_source.and_then(|s| serde_json::from_slice(s).ok());
    defines || mapping.as_ref().is_some_and(names_boolean)
}

impl IndicesService {
    /// Open the node's data path (GatewayMetaState.start + the first
    /// cluster state this node publishes as the elected master): lock it,
    /// load the persisted cluster state or bootstrap one, reopen the indices
    /// it can serve as restarted primaries, publish, and write the legacy
    /// node metadata and empty manifest as Elasticsearch does at every start.
    pub fn open(data: &Path) -> Result<Arc<IndicesService>, BoxErr> {
        let env = NodeEnvironment::open(data)?;
        let (mut gateway, loaded) = GatewayState::load(data, &env.node_id)?;
        let mut foreign = BTreeMap::new();
        let mut candidates = Vec::new();
        for idx in loaded {
            match servable(&idx, &env) {
                Ok((mut meta, mapping)) => {
                    // the restarted primaries: new primary terms, metadata
                    // version + 1 (a primary that never started keeps its
                    // term until it is allocated)
                    let mut restarted = false;
                    for (shard, term) in meta.primary_terms.iter_mut().enumerate() {
                        if meta.in_sync_allocations.get(&(shard as i32)).is_some_and(|ids| !ids.is_empty()) {
                            *term += 1;
                            restarted = true;
                        }
                    }
                    if restarted {
                        meta.version += 1;
                    }
                    candidates.push((meta, mapping, idx));
                }
                Err(reason) => {
                    eprintln!("[{}] served read-only: {reason}", idx.name);
                    gateway.keep_foreign(&idx);
                    foreign.insert(idx.name.clone(), foreign_entry(&idx, &env));
                }
            }
        }
        let owned: Vec<IndexMetadata> = candidates.iter().map(|(m, ..)| m.clone()).collect();
        gateway.elect_and_publish(&owned)?;

        // the data node applies the state: dangling info, then the shard
        let mut map = BTreeMap::new();
        let mut failed = false;
        for (meta, mapping, idx) in candidates {
            let path = env.index_path(&idx.uuid);
            let opened = (|| -> Result<IndexService, BoxErr> {
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
                // IndexRoutingTable.initializeAsRecovery
                open_copies(&env.node_id, meta.clone(), path.clone(), Arc::new(mapping), "UNASSIGNED_UNEXPECTED")
            })();
            match opened {
                Ok(svc) => {
                    map.insert(svc.name.clone(), Arc::new(svc));
                }
                Err(e) => {
                    eprintln!("[{}] failed to open its shard, served read-only: {e}", idx.name);
                    gateway.keep_foreign_metadata(&meta);
                    foreign.insert(idx.name.clone(), foreign_entry(&idx, &env));
                    failed = true;
                }
            }
        }
        if failed {
            let owned: Vec<IndexMetadata> = map.values().map(|s| s.metadata()).collect();
            gateway.publish(&owned, &[])?;
        }
        gateway.unreference_legacy_files()?;
        // DanglingIndicesState: index folders the cluster state does not
        // list stay out of the cluster (importing them is the dangling
        // indices API, not implemented)
        if let Ok(entries) = std::fs::read_dir(env.data.join("indices")) {
            for e in entries.flatten() {
                let uuid = e.file_name().to_string_lossy().into_owned();
                if !map.values().any(|s| s.uuid() == uuid) && !foreign.values().any(|f| f.uuid == uuid) {
                    eprintln!("dangling index [{uuid}] found on disk is not part of the cluster state; it is not imported");
                }
            }
        }
        let owned: Vec<IndexMetadata> = map.values().map(|s| s.metadata()).collect();
        let oldest = gateway.oldest_index_version(&owned);
        let cluster_settings = ClusterSettings { persistent: gateway.persistent_settings(), transient: Default::default() };
        for key in cluster_settings.persistent.keys().filter(|k| !crate::cluster_settings::is_modelled(k)) {
            eprintln!("persistent cluster setting [{key}] is kept in the cluster state but not applied by this node");
        }
        crate::breaker::service().apply(&cluster_settings);
        let svc = IndicesService {
            env,
            foreign,
            indices: RwLock::new(map),
            gateway: crate::master_service::MasterQueue::new(gateway),
            cluster_settings: RwLock::new(cluster_settings),
            old_shards_stats: Mutex::new(OldShardsStats::default()),
            stopped: AtomicBool::new(false),
            shard_start_hook: RwLock::new(None),
            replica_sync_hook: RwLock::new(None),
            close_verify_hook: RwLock::new(None),
            publication_waiter: RwLock::new(None),
            data_node_counter: RwLock::new(None),
            local_node: RwLock::new(crate::allocation_filters::NodeView::default()),
        };
        svc.local_node.write().unwrap().id = svc.env.node_id.clone();
        svc.write_node_metadata(oldest)?;
        Ok(Arc::new(svc))
    }

    /// This node's name, addresses and attributes, as the transport layer
    /// publishes them (the id is the node environment's).
    /// FilterAllocationDecider.shouldIndexFilter for this node and an
    /// index's settings: why the node is refused (None: it passes).
    pub fn allocation_filter_refusal(&self, settings: &BTreeMap<String, SettingValue>) -> Option<String> {
        crate::allocation_filters::index_filter_refusal(settings, &self.local_node.read().unwrap())
    }

    pub(crate) fn local_node(&self) -> crate::allocation_filters::NodeView {
        self.local_node.read().unwrap().clone()
    }

    pub fn set_local_node(&self, mut node: crate::allocation_filters::NodeView) {
        node.id = self.env.node_id.clone();
        *self.local_node.write().unwrap() = node;
    }

    /// FilterAllocationDecider for the primaries of a new index: an index
    /// whose filters keep its copies off this node would stay unassigned,
    /// which this node does not model.
    pub(crate) fn check_allocation_filters(&self, index: &str, settings: &BTreeMap<String, SettingValue>) -> Result<(), EsException> {
        match crate::allocation_filters::index_filter_refusal(settings, &self.local_node.read().unwrap()) {
            None => Ok(()),
            Some(why) => Err(EsException::not_supported(format!(
                "creating index [{index}] whose allocation filters keep its primaries off this node is not supported yet: {why}"
            ))),
        }
    }

    /// Install what an index's shards run before they recover, and run it
    /// for the open indices whose shards recovered as the node started: the
    /// failures, by index (their shards serve without what failed to load).
    /// Install what replicates the periodic syncs of the primaries
    pub fn set_replica_sync_hook(&self, hook: ReplicaSyncHook) {
        *self.replica_sync_hook.write().unwrap() = Some(hook);
    }

    pub fn set_close_verify_hook(&self, hook: CloseVerifyHook) {
        *self.close_verify_hook.write().unwrap() = Some(hook);
    }

    pub fn set_publication_waiter(&self, waiter: PublicationWaiter) {
        *self.publication_waiter.write().unwrap() = Some(waiter);
    }

    pub fn set_data_node_counter(&self, counter: DataNodeCounter) {
        *self.data_node_counter.write().unwrap() = Some(counter);
    }

    /// ShardLimitValidator.LimitGroup.NORMAL.numberOfNodes: this node
    /// (where every primary is) and the other non-frozen data nodes
    pub fn normal_data_nodes(&self) -> i64 {
        let counter = self.data_node_counter.read().unwrap().clone();
        1 + counter.map_or(0, |c| c())
    }

    /// The current state version applied on the other nodes of the cluster
    fn await_published(&self) {
        let waiter = self.publication_waiter.read().unwrap().clone();
        if let Some(waiter) = waiter {
            waiter(self.state_view().version);
        }
    }

    pub fn set_shard_start_hook(&self, hook: ShardStartHook) -> Vec<(String, EsException)> {
        *self.shard_start_hook.write().unwrap() = Some(hook);
        let mut failures = Vec::new();
        for svc in self.all() {
            if let Err(e) = self.run_shard_start_hook(&svc) {
                failures.push((svc.name().to_string(), e));
            }
        }
        // the reroute after recovery: the primaries that never started
        if let Err(e) = self.reroute_unassigned(false) {
            failures.push((String::new(), e));
        }
        failures
    }

    /// The shard-start hook of an open index.
    fn run_shard_start_hook(&self, svc: &IndexService) -> Result<(), EsException> {
        if svc.is_closed() {
            return Ok(());
        }
        let hook = self.shard_start_hook.read().unwrap().clone();
        match hook {
            Some(hook) => hook(svc),
            None => Ok(()),
        }
    }

    /// The failure of a new index whose shards could not start: a shard
    /// that fails to start is not modelled here.
    fn shards_failed_to_start(name: &str, e: EsException) -> EsException {
        EsException::not_supported(format!(
            "a restored or resized index whose shards fail to start is not supported yet: the search analyzers of [{name}] fail to load: {}",
            e.reason
        ))
    }

    /// The metadata's cluster settings.
    pub fn cluster_settings(&self) -> ClusterSettings {
        self.cluster_settings.read().unwrap().clone()
    }

    /// TransportClusterUpdateSettingsAction: the update task (SettingsUpdater),
    /// and the state it publishes when the settings changed (an update that
    /// changes nothing publishes nothing). The reroute that follows a change
    /// moves no shard here: every primary is on this node and no replica
    /// can be.
    pub fn update_cluster_settings(
        &self,
        transient: &BTreeMap<String, crate::settings::SettingRaw>,
        persistent: &BTreeMap<String, crate::settings::SettingRaw>,
    ) -> Result<ClusterSettingsUpdate, EsException> {
        let mut gateway = self.gateway.task();
        let current = self.cluster_settings();
        let update = crate::cluster_settings::update(&current, transient, persistent)?;
        // the update consumers' validators that read the cluster state
        // (Setting.Updater.getValue wraps their failures)
        let (previous, default_repository) = (current.default_repository(), update.settings.default_repository());
        if default_repository != previous && !default_repository.is_empty() {
            IndicesService::validate_default_repository(&gateway, &default_repository).map_err(|e| {
                EsException::illegal_argument(format!(
                    "illegal value can't update [{}] from [{previous}] to [{default_repository}]",
                    crate::cluster_settings::DEFAULT_REPOSITORY
                ))
                .with_cause(e)
            })?;
        }
        if update.changed {
            let publish_failed = |e: BoxErr| EsException::internal(format!("failed to publish the cluster state: {e}"));
            gateway.set_persistent_settings(&update.settings.persistent).map_err(publish_failed)?;
            gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
            *self.cluster_settings.write().unwrap() = update.settings.clone();
            crate::breaker::service().apply(&update.settings);
            // TransportClusterUpdateSettingsAction reroutes after an update
            // that changed the state, acknowledged or not: primaries the
            // enable decider kept unassigned may be allocated now
            gateway.balance.submit();
            drop(gateway);
            self.reroute_unassigned(false)?;
        }
        Ok(update)
    }

    /// DesiredBalanceShardsAllocator.getStats: the computations counted
    pub fn desired_balance_computations(&self) -> crate::desired_balance::ComputationStats {
        self.gateway.lock().unwrap().balance.stats()
    }

    /// TransportDeleteDesiredBalanceAction: the desired balance starts
    /// again from nothing and a reroute computes it (over one node, the
    /// same balance)
    pub fn reset_desired_balance(&self) {
        self.gateway.lock().unwrap().balance.submit();
    }

    /// AllocationService.reroute after the reroute API's commands: the
    /// routing is rebuilt and published, the next cluster state version,
    /// even when no shard moves (none can here).
    /// The discovery statistics of the master's update queue (DiscoveryStats).
    pub fn discovery_figures(&self) -> ([i64; 19], Vec<(String, i64, i64)>) {
        self.gateway.discovery_figures()
    }

    /// IndexShard.updateShardState on this node's primaries, for the
    /// published cluster state: each primary's tracker takes the copies
    /// the routing table assigns to other nodes and the in-sync ids
    /// (ReplicationTracker.updateFromMaster)
    pub fn apply_copies_to_trackers(&self) {
        let version = self.state_view().version;
        for svc in self.all() {
            let copies = svc.replica_copies();
            for shard in 0..svc.number_of_shards() {
                let shard_copies = copies.get(shard as usize).map(Vec::as_slice).unwrap_or_default();
                let assigned: Vec<crate::replication_tracker::AssignedCopy> = shard_copies
                    .iter()
                    .filter_map(ReplicaCopy::assigned)
                    .map(|a| crate::replication_tracker::AssignedCopy {
                        node_id: a.node_id.clone(),
                        allocation_id: a.allocation_id.clone(),
                        started: a.started,
                    })
                    .collect();
                // IndexShardRoutingTable.allShardsStarted: the primary (this
                // copy) and every replica
                let all_started = shard_copies.iter().all(|c| c.assigned().is_some_and(|a| a.started));
                let in_sync = svc.in_sync_ids(shard);
                if svc.is_closed() {
                    let _ = svc.with_closed_shard(shard, |s| s.update_copies_from_master(version, &in_sync, assigned, all_started));
                } else if let Ok(mut s) = svc.shard(shard) {
                    s.update_copies_from_master(version, &in_sync, assigned, all_started);
                }
            }
        }
    }

    pub fn publish_reroute(&self) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        gateway.publish_routing(&self.owned_metadata(None, &[])).map_err(publish_failed)
    }

    /// One cluster state update of the replica copies (a reroute, started
    /// or failed shards, a node that left): `change` updates the copies
    /// of the indices this node serves and says what changed. Each
    /// index whose in-sync ids changed gets the next metadata version
    /// (Metadata.Builder.put of an updated IndexMetadata.Builder); the
    /// state is published when anything changed. A publication that fails
    /// leaves the copies and the metadata as they were. Whether a state
    /// was published.
    pub fn update_replica_routing(
        &self,
        change: impl FnOnce(&[Arc<IndexService>]) -> Result<RoutingChange, EsException>,
    ) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        // the copies of every index, closed ones included (a verified
        // close keeps them allocated)
        let all: Vec<Arc<IndexService>> = self.all();
        let before: Vec<(Vec<Vec<ReplicaCopy>>, IndexMetadata)> = all.iter().map(|s| (s.replica_copies(), s.metadata())).collect();
        let restore = |all: &[Arc<IndexService>]| {
            for (svc, (copies, meta)) in all.iter().zip(&before) {
                *svc.copies.lock().unwrap() = copies.clone();
                *svc.metadata.lock().unwrap() = meta.clone();
            }
        };
        let changed = match change(&all) {
            Ok(changed) => changed,
            Err(e) => {
                restore(&all);
                return Err(e);
            }
        };
        let metadata_changed: Vec<&Arc<IndexService>> = all
            .iter()
            .zip(&before)
            .filter(|(svc, (_, meta))| svc.metadata.lock().unwrap().in_sync_allocations != meta.in_sync_allocations)
            .map(|(svc, _)| svc)
            .collect();
        if metadata_changed.is_empty() && !changed.routing {
            return Ok(false);
        }
        for svc in &metadata_changed {
            svc.metadata.lock().unwrap().version += 1;
        }
        let published = if metadata_changed.is_empty() {
            gateway.publish_routing(&self.owned_metadata(None, &[]))
        } else {
            gateway.publish(&self.owned_metadata(None, &[]), &[])
        };
        if let Err(e) = published {
            restore(&all);
            return Err(publish_failed(e));
        }
        // the data node applies the new metadata
        for svc in metadata_changed {
            let meta = svc.metadata();
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())
                .map_err(|e| EsException::internal(format!("failed to write the metadata of [{}]: {e}", svc.name())))?;
        }
        Ok(true)
    }

    pub fn node_id(&self) -> &str {
        &self.env.node_id
    }

    pub fn data_path(&self) -> &Path {
        &self.env.data
    }

    /// The UUID of the cluster this node leads.
    /// The cluster state's version, state UUID, the stored global metadata
    /// and the default project's fields, read together.
    pub fn state_view(&self) -> StateView {
        let gateway = self.gateway.lock().unwrap();
        StateView {
            version: gateway.version(),
            state_uuid: gateway.state_uuid().to_string(),
            global: gateway.global_metadata().cloned(),
            project: gateway.project_fields(),
        }
    }

    pub fn cluster_uuid(&self) -> String {
        self.gateway.lock().unwrap().cluster_uuid().to_string()
    }

    /// The node's current term (CoordinationState.getCurrentTerm)
    pub fn current_term(&self) -> i64 {
        self.gateway.lock().unwrap().current_term()
    }

    /// The ids of the nodes excluded from the voting configuration (the
    /// Reconfigurator's retired nodes)
    pub fn voting_config_exclusion_ids(&self) -> Vec<String> {
        self.gateway.lock().unwrap().voting_config_exclusions().into_iter().map(|(id, _)| id).collect()
    }

    /// Tell `listener` of every cluster state published from now on.
    pub fn set_publication_listener(&self, listener: crate::master_service::PublicationListener) {
        self.gateway.set_publication_listener(listener);
    }

    /// The cluster state update of a node joining or leaving: the next
    /// cluster state version, with the post-join (or node-left) reroute
    /// (the routing rebuilt; no shard moves to a node that holds none).
    pub fn publish_nodes_changed(&self) -> Result<(), EsException> {
        self.publish_reroute()
    }

    /// The data streams of the cluster state (this node creates none; an
    /// adopted state may hold some, over indices served read-only).
    pub fn data_streams(&self) -> Result<crate::gateway::DataStreams, EsException> {
        self.gateway.lock().unwrap().data_streams().map_err(|e| EsException::internal(e.to_string()))
    }

    /// Indices of the persisted cluster state served read-only.
    pub fn foreign(&self) -> &BTreeMap<String, ForeignIndex> {
        &self.foreign
    }

    pub fn get(&self, name: &str) -> Option<Arc<IndexService>> {
        self.indices.read().unwrap().get(name).cloned()
    }

    /// OldShardsStats.beforeIndexShardClosed for each closing copy.
    fn record_closed_copies(&self, closing: Vec<CommonStats>) {
        let mut old = self.old_shards_stats.lock().unwrap();
        for stats in &closing {
            old.before_index_shard_closed(stats);
        }
    }

    /// IndicesService.stats(flags, includeShardsStats): the old copies'
    /// counters, each index's mapping statistics when asked for
    /// (statsByIndex), and every copy's statistics (statsByShard). The
    /// copies of indices served read-only have none: not supported.
    pub fn node_indices_stats(&self, flags: &CommonStatsFlags) -> Result<NodeIndicesStats, EsException> {
        if let Some(name) = self.foreign.keys().next() {
            return Err(EsException::not_supported(format!(
                "statistics of index [{name}], served read-only from its directory, are not supported yet"
            )));
        }
        let mut common = CommonStats::new(flags);
        // the cumulative statistics also account for shards that are no
        // longer on this node
        self.old_shards_stats.lock().unwrap().add_to(&mut common, flags);
        let services = self.all();
        // statsByIndex: only the Mappings flag is index-level
        let mut by_index = Vec::new();
        if flags.is_set(Flag::Mappings) {
            for svc in &services {
                let stats = CommonStats { node_mappings: Some(svc.node_mapping_stats()), ..CommonStats::default() };
                by_index.push((svc.name().to_string(), svc.uuid().to_string(), stats));
            }
        }
        let mut by_shard = Vec::new();
        for svc in &services {
            let shards = svc.shard_stats(flags)?;
            if !shards.is_empty() {
                by_shard.push(IndexShards { name: svc.name().to_string(), uuid: svc.uuid().to_string(), shards });
            }
        }
        Ok(NodeIndicesStats::new(common, by_index, by_shard))
    }

    pub fn all(&self) -> Vec<Arc<IndexService>> {
        self.indices.read().unwrap().values().cloned().collect()
    }

    /// GatewayMetaState: the legacy NodeMetadata file with the oldest index
    /// version, against accidental downgrades.
    fn write_node_metadata(&self, oldest_index_version: i32) -> Result<(), BoxErr> {
        let meta = NodeMetadata {
            node_id: self.env.node_id.clone(),
            node_version: NODE_VERSION_CURRENT,
            oldest_index_version,
        };
        state_format::write_and_cleanup(NODE_STATE_PREFIX, &self.env.data, &meta.to_state_bytes())?;
        Ok(())
    }

    /// The metadata of every index this node serves except `without`, plus
    /// `extra`.
    pub(crate) fn owned_metadata(&self, extra: Option<&IndexMetadata>, without: &[&str]) -> Vec<IndexMetadata> {
        let mut out: Vec<IndexMetadata> =
            self.all().iter().filter(|s| !without.contains(&s.name())).map(|s| s.metadata()).collect();
        out.extend(extra.cloned());
        out
    }

    /// The aliases of every index of the project: `owned` stands for the
    /// indices this node serves, then the read-only ones.
    pub(crate) fn alias_holders<'a>(&'a self, owned: &'a [IndexMetadata]) -> Vec<AliasHolder<'a>> {
        let mut holders: Vec<AliasHolder> = owned.iter().map(AliasHolder::of).collect();
        for (name, f) in &self.foreign {
            holders.push(AliasHolder { index: name, uuid: &f.uuid, system: f.system, created: f.created, aliases: &f.aliases });
        }
        holders
    }

    /// ProjectMetadata.hasAlias: an index alias or a data stream alias
    fn has_alias(&self, name: &str, streams: &DataStreams) -> bool {
        self.all().iter().any(|s| s.metadata.lock().unwrap().aliases.contains_key(name))
            || self.foreign.values().any(|f| f.aliases.contains_key(name))
            || streams.has_alias(name)
    }

    /// An index or a data stream of that name exists (AliasValidator's lookup).
    pub(crate) fn name_taken(&self, name: &str, streams: &DataStreams) -> bool {
        self.get(name).is_some() || self.foreign.contains_key(name) || streams.streams.iter().any(|s| s.name == name)
    }

    /// The shard copies of the open indices of the cluster state
    /// (Metadata.getTotalOpenIndexShards: primaries and replicas, assigned
    /// or not); read-only indices count too.
    pub fn total_open_shards(&self) -> i64 {
        let mut total = 0i64;
        for svc in self.all().iter().filter(|s| !s.is_closed()) {
            total += svc.number_of_shards() as i64 * (1 + svc.number_of_replicas() as i64);
        }
        for f in self.foreign.values() {
            if f.metadata.get("state").and_then(Value::as_str).is_none_or(|s| s == "open") {
                let replicas = f
                    .metadata
                    .pointer("/settings/index.number_of_replicas")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(1);
                total += f.number_of_shards as i64 * (1 + replicas);
            }
        }
        total
    }

    /// ShardLimitValidator.validateShardLimit for a new index: the normal
    /// group's cluster.max_shards_per_node times its data nodes. A new
    /// index is in the normal group, which alone limits it.
    fn validate_shard_limit(&self, shards: u32, replicas: u32) -> Result<(), EsException> {
        self.validate_new_shards(shards as i64 * (1 + replicas as i64))
    }

    /// ShardLimitValidator.checkShardLimit for `new_shards` shard copies
    /// (nothing to add always passes).
    fn validate_new_shards(&self, new_shards: i64) -> Result<(), EsException> {
        if new_shards <= 0 {
            return Ok(());
        }
        let max_shards_in_cluster = self.cluster_settings().max_shards_per_node() * self.normal_data_nodes();
        let current = self.total_open_shards();
        if current + new_shards > max_shards_in_cluster {
            return Err(EsException::validation_base(&[format!(
                "this action would add [{new_shards}] shards, but this cluster currently has [{current}]/[{max_shards_in_cluster}] \
                 maximum normal shards open; for more information, see {MAX_SHARDS_PER_NODE_DOCS}"
            )]));
        }
        Ok(())
    }

    /// MetadataCreateIndexService + IndicesService.createIndex for a new
    /// index whose primaries all start on this node, with the composable
    /// template that matches its name applied. `resolve_alias_name` resolves
    /// date math in the templates' alias names (the request's come resolved).
    pub fn create_index(
        &self,
        req: &CreateIndexRequest,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<Arc<IndexService>, EsException> {
        self.create_index_with(req, validate_filter, resolve_alias_name, None)
    }

    /// create_index for AutoCreateAction: `check` decides, against the
    /// composable template that matches (looked up in the same cluster state
    /// the index is created in), whether the index may be created.
    pub fn auto_create_index(
        &self,
        req: &CreateIndexRequest,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
        check: &AutoCreateCheck,
    ) -> Result<Arc<IndexService>, EsException> {
        self.create_index_with(req, validate_filter, resolve_alias_name, Some(check))
    }

    /// AutoCreateIndex.shouldAutoCreate's template step on its own: `check`
    /// against the composable template that `name` matches (the update
    /// API matches the name as requested, date math and all, before its
    /// create index request resolves it).
    pub fn check_auto_create(&self, name: &str, check: &AutoCreateCheck) -> Result<(), EsException> {
        let gateway = self.gateway.lock().unwrap();
        check(crate::index_templates::creation_templates(&gateway, name)?.composable())
    }

    /// The `index.mode` the composable template findV2Template picks for a
    /// new index of this name sets (Reindexer.destinationIndexMode's
    /// resolveSettings), None without one.
    pub fn v2_template_index_mode(&self, name: &str) -> Result<Option<String>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let Some(winner) = crate::index_templates::find_v2_template(&templates, &templates.index, name, false)? else {
            return Ok(None);
        };
        let template = templates.index_template(&winner).expect("the winner is a template");
        let settings = crate::index_templates::resolve_settings(template, &templates)?;
        Ok(match settings.get("index.mode") {
            Some(Some(es_codec::index_metadata::SettingValue::Str(mode))) => Some(mode.clone()),
            _ => None,
        })
    }

    /// The value of setting `key` a new index of this name takes from its
    /// templates (MetadataIndexTemplateService.resolveSettings of the
    /// composable template, else of the legacy ones, the highest order
    /// winning): ReindexValidator.isDestinationSliceEnabled's lookup.
    pub fn creation_template_setting(&self, name: &str, key: &str) -> Result<Option<SettingValue>, EsException> {
        use crate::index_templates::CreationTemplates;
        let gateway = self.gateway.lock().unwrap();
        Ok(match crate::index_templates::creation_templates(&gateway, name)? {
            CreationTemplates::Composable { template, templates, .. } => {
                crate::index_templates::resolve_settings(&template, &templates)?.get(key).cloned().flatten()
            }
            CreationTemplates::Legacy(list) => list.iter().find_map(|(_, t)| t.settings.get(key)).cloned().flatten(),
            CreationTemplates::None => None,
        })
    }

    fn create_index_with(
        &self,
        req: &CreateIndexRequest,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
        auto_create: Option<&AutoCreateCheck>,
    ) -> Result<Arc<IndexService>, EsException> {
        let gateway = self.gateway.task();
        self.create_index_locked(gateway, req, validate_filter, resolve_alias_name, auto_create, None)
    }

    /// MetadataCreateIndexService.validateIndexName: a valid name that no
    /// index or alias has.
    pub(crate) fn check_new_index_name(&self, name: &str, streams: &DataStreams) -> Result<(), EsException> {
        validate_index_name(name)?;
        if let Some(existing) = self.get(name) {
            return Err(already_exists(name, existing.uuid()));
        }
        if let Some(f) = self.foreign.get(name) {
            return Err(already_exists(name, &f.uuid));
        }
        if self.has_alias(name, streams) {
            return Err(invalid_index_name(name, "already exists as alias"));
        }
        Ok(())
    }

    /// create_index_with under the cluster state lock the caller holds.
    /// `also`, given the new index's metadata (before the reroute assigns
    /// its primaries) and the metadata of the indices served here, changes
    /// the new index and returns the other indices it changes, all
    /// published with the new index (a rollover's alias swap).
    /// The data stream `name` as TimeSeriesIndexSettingsProvider sees it:
    /// absent or standard, time_series with its write index's end time, or
    /// in another mode.
    pub(crate) fn existing_data_stream(&self, streams: &DataStreams, name: &str) -> crate::time_series_provider::ExistingDataStream {
        use crate::time_series_provider::ExistingDataStream;
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else { return ExistingDataStream::None };
        match ds.index_mode.as_deref() {
            None | Some("standard") => ExistingDataStream::None,
            Some("time_series") => {
                let write_index = ds.indices.last().cloned().unwrap_or_default();
                let end_ms = self
                    .get(&write_index)
                    .and_then(|svc| svc.setting_text(crate::time_series::INDEX_TIME_SERIES_END_TIME))
                    .and_then(|t| crate::time_series::parse_date_setting(crate::time_series::INDEX_TIME_SERIES_END_TIME, &t).ok());
                ExistingDataStream::TimeSeries { write_index, end_ms }
            }
            Some(_) => ExistingDataStream::Other,
        }
    }

    pub(crate) fn create_index_locked(
        &self,
        mut gateway: crate::master_service::MasterGuard<'_>,
        req: &CreateIndexRequest,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
        auto_create: Option<&AutoCreateCheck>,
        also: Option<&AlsoChange>,
    ) -> Result<Arc<IndexService>, EsException> {
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        self.check_new_index_name(&req.name, &streams)?;
        let request_settings = crate::settings::normalize_index_prefix(req.settings.clone());
        // validateIndexSettings: a private setting the request gives (an
        // IndexCreationException, a wrapper: its validation failure answers)
        let private = crate::settings::private_setting_errors(request_settings.keys());
        if !private.is_empty() {
            return Err(EsException::validation_base(&private));
        }
        let mut settings = validate_create_settings(&request_settings)?;
        // findV2Template, else findV1Templates
        // applyCreateIndexRequestForSystemIndex: a descriptor that does not
        // allow templates ignores them all
        let creation = match &req.data_stream {
            _ if req.system => CreationTemplates::None,
            // setMatchingTemplate: the data stream's template
            Some(ds) => {
                let templates = gateway.templates();
                let (name, mut template) = crate::data_streams::lookup_template_for_data_stream(&templates, ds)?;
                // DataStream.getEffectiveIndexTemplate: the data stream's own
                // settings, then mappings, merged into it (a new data stream
                // has none)
                if let Some(stream) = streams.streams.iter().find(|s| &s.name == ds) {
                    template = crate::index_templates::merge_settings(&template, &stream.settings);
                    if let Some(own) = stream.mappings.as_ref() {
                        template = crate::index_templates::merge_mappings(&template, own)?;
                    }
                }
                CreationTemplates::Composable { name, template, templates }
            }
            None => creation_templates(&gateway, &req.name)?,
        };
        // applyCreateIndexRequest: several legacy templates matching is a
        // deprecation warning
        if let CreationTemplates::Legacy(legacy) = &creation {
            if legacy.len() > 1 {
                let mut names: Vec<&str> = legacy.iter().map(|(n, _)| n.as_str()).collect();
                names.sort_unstable();
                es_data::header_warning::add_warning(&format!(
                    "index [{}] matches multiple legacy templates [{}], composable templates will only match a single template",
                    req.name,
                    names.join(", ")
                ));
            }
        }
        if let Some(check) = auto_create {
            check(creation.composable())?;
        }
        if let CreationTemplates::Composable { name, template, .. } = &creation {
            if req.data_stream.is_none() {
                check_not_data_stream_template(&req.name, name, template)?;
            }
            template.modelled(name)?;
        }
        let templated = !matches!(creation, CreationTemplates::None);
        // aggregateIndexSettings: the index setting providers act on every
        // creation but a resize; outside data streams that is the index
        // mode's (IndexModeSettingsProvider), with or without a template
        let index_mode_template = creation.composable_index_mode()?;
        let template_settings = match creation.settings()? {
            None if req.data_stream.is_none() && !req.failure_index && !index_mode_defaults(None, &request_settings)?.is_empty() => {
                Some(crate::templates::TemplateSettings::new())
            }
            other => other,
        };
        match template_settings {
            // aggregateIndexSettings: the shard limit, before the mapping is
            // parsed
            None => self.validate_shard_limit(settings.shards, settings.replicas)?,
            Some(template_settings) => {
                let mut combined = aggregate_settings(&template_settings, &request_settings);
                if req.failure_index {
                    // aggregateIndexSettings for a failure index: the
                    // template's settings filtered, the provider (no index
                    // mode: only the tier preference) filtered too, the
                    // request's settings over them
                    combined.retain(|k, _| crate::data_streams::failure_store_setting_supported(k));
                    for (k, v) in crate::simulate_templates::default_hot_allocation(&template_settings, true) {
                        if let (true, Some(SettingValue::Str(v))) = (crate::data_streams::failure_store_setting_supported(&k), v) {
                            combined.entry(k).or_insert(SettingRaw::Str(v));
                        }
                    }
                    combined.extend(request_settings.iter().map(|(k, v)| (k.clone(), v.clone())));
                } else if let Some(ds) = &req.data_stream {
                    // the index setting providers of a data stream's index: their
                    // settings are defaults under the template's and the request's
                    let mappings = creation.mapping_sources(&req.name, req.mapping.as_ref())?;
                    let inputs = crate::index_templates::ProviderInputs {
                        index: &req.name,
                        existing: self.existing_data_stream(&streams, ds),
                        resolved_at_ms: crate::shard::now_millis(),
                        mappings: &mappings,
                    };
                    for (k, v) in crate::index_templates::data_stream_creation_defaults(&template_settings, &inputs)? {
                        combined.entry(k).or_insert(v);
                    }
                } else {
                    // IndexSettingProviders.AdditionalSettings.applyTo: the
                    // provided settings under the template's and the request's
                    for (k, v) in index_mode_defaults(index_mode_template.as_deref(), &combined)? {
                        combined.entry(k).or_insert(v);
                    }
                }
                // the shard limit, then getIndexNumberOfRoutingShards reads
                // the routing shards (validating them against the shards)
                let mut without_routing = combined.clone();
                without_routing.remove(crate::settings::INDEX_NUMBER_OF_ROUTING_SHARDS);
                let shards = validate_create_settings(&without_routing)?;
                self.validate_shard_limit(shards.shards, shards.replicas)?;
                settings = validate_create_settings(&combined)?;
            }
        }
        // the end of aggregateIndexSettings: validateSoftDeleteSettings,
        // validateTranslogRetentionSettings
        {
            let given = |k: &str| settings.limit_settings.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            crate::translog_settings::validate_soft_deletes(&given)?;
            crate::translog_settings::validate_translog_retention(&|k| given(k).is_some())?;
            // and validateStoreTypeSetting
            crate::store_type::validate_store_type_setting(given(crate::store_type::INDEX_STORE_TYPE).as_deref());
        }
        // buildAndValidateTemporaryIndexMetadata: validateDotIndex with
        // index.hidden as the templates leave it
        if req.name.starts_with('.') && !req.system {
            let aggregated = match creation.settings()? {
                Some(template_settings) => aggregate_settings(&template_settings, &request_settings),
                None => request_settings.clone(),
            };
            let hidden = matches!(aggregated.get(crate::settings::INDEX_HIDDEN), Some(SettingRaw::Str(v)) if v == "true");
            if !hidden {
                es_data::header_warning::add_warning(&format!(
                    "index name [{}] starts with a dot '.', in the next major version, index names starting with a dot are \
                     reserved for hidden indices and system indices",
                    req.name
                ));
            }
        }
        let number_of_shards = settings.shards;
        // buildAndValidateTemporaryIndexMetadata: IndexMetadata.Builder
        // .build checks the partition size against the routing shards
        let routing_num_shards = match settings.routing_shards {
            Some(explicit) => explicit as i32,
            None => calculate_num_routing_shards(number_of_shards as i32, INDEX_VERSION_CURRENT),
        };
        check_partition_size(&req.name, settings.routing_partition_size(), routing_num_shards)?;
        // then validateActiveShardCount (ALL, -1, always validates)
        if let Some(wait_for) = req.wait_for_active_shards {
            if wait_for > settings.replicas as i32 + 1 {
                return Err(EsException::illegal_argument(format!(
                    "invalid wait_for_active_shards[{wait_for}]: cannot be greater than number of shard copies [{}]",
                    settings.replicas + 1
                )));
            }
        }
        // createIndexWithTemporaryService: IndexModule.newIndexService
        // resolves the directory factory, then builds the index's analyzers
        // (AnalysisRegistry.build) before the mapping is merged
        settings.check_directory_factory()?;
        let analysis_settings = settings.analysis_settings_map();
        let analysis = crate::settings::index_analyzers(&analysis_settings, &req.name)?;
        let mode = ModeContext::of(&settings);
        let time_series = mode.time_series();
        // the request's mapping alone, or merged with the templates' as
        // MapperService.merge does for INDEX_TEMPLATE; a time_series or
        // logsdb index's mappings merge over its mode's default mapping
        // (a logsdb index adds no host.name: the private
        // index.logsdb.add_host_name_field is never set here)
        let parsed = match (templated, &req.mapping) {
            _ if time_series || mode.mode.logsdb_like() => {
                let temporality = if time_series { mode.temporality.as_deref() } else { None };
                let mut sources = vec![crate::time_series::default_mapping(temporality)];
                if templated {
                    sources.extend(creation.mapping_sources(&req.name, req.mapping.as_ref())?);
                } else if let Some(def) = &req.mapping {
                    sources.push(serde_json::to_vec(def).expect("a JSON value always serializes"));
                }
                compose_mappings(&sources, &analysis, mode.columnar, mode.vectordb)?
            }
            (true, _) => {
                compose_mappings(&creation.mapping_sources(&req.name, req.mapping.as_ref())?, &analysis, mode.columnar, mode.vectordb)?
            }
            (false, Some(def)) => {
                let mut m = Mapping::parse_in_mode(def, &analysis, mode.columnar, mode.vectordb).map_err(mapping_exception)?;
                m.merge_dynamic_templates_by_name();
                Some(m)
            }
            (false, None) => None,
        };
        // RootObjectMapper.parseDynamicTemplates on the request's mapping;
        // with templates the sources are merged first (templates of the
        // same name replace each other), so nothing repeats
        if let (false, Some(m)) = (templated, &req.mapping) {
            es_data::mapping::dynamic_template::warn_duplicate_dynamic_templates(m, &format!("index [{}]", req.name));
        }
        let (mapping, mapping_bytes) = match parsed {
            Some(m) => {
                let bytes = mapping_source_bytes(&m);
                (m, Some(bytes))
            }
            None => {
                let empty = Mapping::parse_in_mode(&serde_json::json!({}), &analysis, mode.columnar, mode.vectordb);
                (empty.map_err(mapping_exception)?, None)
            }
        };
        let mut mapping = mapping;
        mapping.source = settings.source;
        // the settings the mappers' builders read: the index mode's
        // parameter defaults, the time series bounds and id format, the
        // doc values skippers
        let given_setting = |k: &str| -> Option<String> {
            if k == crate::settings::INDEX_MODE {
                return settings.mode.clone();
            }
            if let Some((_, v)) = settings.codec_settings.iter().chain(&settings.limit_settings).find(|(n, _)| n == k) {
                return Some(v.clone());
            }
            settings.mode_settings.iter().find(|(n, _)| n == k).and_then(|(_, raw)| raw.as_text())
        };
        mapping.doc_values_skipper = crate::settings::doc_values_skipper(&given_setting)?;
        mapping.seq_no_doc_values_only = crate::settings::seq_no_doc_values_only(&given_setting)?;
        mapping.seq_no_disabled = crate::settings::sequence_numbers_disabled(&given_setting)?;
        mapping.slice_enabled = crate::settings::slice_enabled(&given_setting);
        let routing_paths = crate::time_series::routing_paths(
            settings.mode_settings.iter().find(|(n, _)| n == crate::settings::INDEX_ROUTING_PATH).map(|(_, raw)| raw),
        );
        // a new index is of the current version: index.dimensions selects
        // the tsid built while routing
        let dimensions = crate::time_series::routing_paths(
            settings.mode_settings.iter().find(|(n, _)| n == crate::settings::INDEX_DIMENSIONS).map(|(_, raw)| raw),
        );
        let tsid_dimensions = (!dimensions.is_empty()).then_some((dimensions, INDEX_VERSION_CURRENT));
        // ParentJoinFieldMapper.PARSER: checkIndexCompatibility
        check_join_compatibility(&req.name, settings.routing_partition_size() != 1, !routing_paths.is_empty(), &mapping)?;
        mapping.time_series = time_series_settings(&req.name, &given_setting, routing_paths, tsid_dimensions)?;
        // IdFieldMapper.PARSER: a time_series index's _id is not configurable
        if mapping.time_series.is_some() && mapping.metadata.id_mode.is_some() {
            return Err(mapping_exception(es_data::mapping::MappingError::parse(
                "Failed to parse mapping: _id is not configurable if index mode is time_series",
            )));
        }
        mapping.field_limits = crate::settings::field_limits(&given_setting)?;
        // MappingParserContext's ParseFieldLimits: the names within the
        // index's field name length limit
        mapping.check_field_name_lengths(&mapping.field_limits).map_err(mapping_exception)?;
        mapping.dynamic_strings = crate::settings::dynamic_strings(&given_setting)?;
        mapping.param_defaults = crate::settings::param_defaults(&given_setting)?;
        mapping.mode = crate::settings::mode_defaults(&given_setting, &settings.index_sort)?;
        mapping.apply_index_defaults();
        let mapping_bytes = mapping_bytes.map(|_| mapping_source_bytes(&mapping));
        // MapperService.mergeBuilders (INDEX_TEMPLATE, no mapper yet): the
        // mapping within the index's total fields limit
        if mapping_bytes.is_some() {
            Mapping::first_update(&mapping).map_err(merge_exception)?;
        }
        // updateIndexMappingsAndBuildSortOrder: the merge validates the
        // mapping (DocumentMapper.validate), the index mode's timestamp
        // field is checked, then the sort is built
        crate::index_sort::validate_runtime_shadowing(&settings.index_sort, &mapping)?;
        check_new_mapping(&mode, settings.source.mode, &mapping)?;
        if mapping_bytes.is_some() {
            check_partitioned_mapping(&req.name, settings.routing_partition_size(), &mapping)?;
        }
        // a data stream's index: MetadataCreateDataStreamService
        // .validateTimestampFieldMapping
        if time_series || req.data_stream.is_some() {
            crate::time_series::validate_timestamp_mapping(&mapping)?;
        }
        crate::index_sort::validate_sort_mapping(&settings.index_sort, &mapping)?;
        check_synthetic_mapping(&mapping)?;
        // no mapping given in a standard index: an empty lookup
        let standard = settings.mode.as_deref().is_none_or(|m| m.eq_ignore_ascii_case("standard"));
        let empty_lookup = mapping_bytes.is_none() && standard;
        let index_sort = crate::index_sort::build_index_sort(&settings.index_sort, &mapping, &req.name, empty_lookup)?;
        let mut engine_settings = sorted_engine_settings(index_sort);
        // the codec reads the mode too (the time series doc values format,
        // the synthetic _id's bloom filter)
        engine_settings.codec = crate::settings::codec_options(&given_setting)?;
        engine_settings.apply_translog(&crate::translog_settings::translog_settings(&given_setting)?);
        engine_settings.auto_throttle = crate::merge_scheduler::auto_throttle(&given_setting);
        let mapping = Arc::new(mapping);

        let uuid = random_base64_uuid();
        let mut index_settings: BTreeMap<String, SettingValue> = BTreeMap::new();
        let mut put = |k: &str, v: String| {
            index_settings.insert(k.to_string(), SettingValue::Str(v));
        };
        put("index.creation_date", now_millis().to_string());
        put(INDEX_NUMBER_OF_REPLICAS, settings.number_of_replicas.clone().unwrap_or_else(|| "1".into()));
        put(INDEX_NUMBER_OF_SHARDS, settings.number_of_shards.clone().unwrap_or_else(|| "1".into()));
        put("index.provided_name", req.provided_name.clone().unwrap_or_else(|| req.name.clone()));
        if let Some(r) = &settings.refresh_interval {
            put(INDEX_REFRESH_INTERVAL, r.clone());
        }
        for (k, v) in settings.blocks.iter().chain(&settings.source_settings) {
            put(k, v.clone());
        }
        // MetadataCreateIndexService.buildIndexMetadata
        if mapping.can_retain_unmapped_fields() {
            put(RETAINS_UNMAPPED_FIELDS, "true".into());
        }
        put("index.routing.allocation.include._tier_preference", "data_content".into());
        put("index.uuid", uuid.clone());
        put("index.version.created", INDEX_VERSION_CURRENT.to_string());
        for (k, v) in &settings.allocation_settings {
            index_settings.insert(k.clone(), SettingValue::Str(v.clone()));
        }
        for (k, v) in settings.limit_settings.iter().chain(&settings.codec_settings) {
            index_settings.insert(k.clone(), SettingValue::Str(v.clone()));
        }
        if let Some(mode) = &settings.mode {
            index_settings.insert(crate::settings::INDEX_MODE.to_string(), SettingValue::Str(mode.clone()));
        }
        for (k, raw) in &settings.mode_settings {
            let value = match raw {
                SettingRaw::List(l) => SettingValue::List(l.clone()),
                other => SettingValue::Str(other.as_text().expect("not null")),
            };
            index_settings.insert(k.clone(), value);
        }
        index_settings.extend(analysis_settings);
        for (k, raw) in settings.sort_settings.iter().chain(&settings.filter_settings) {
            let value = match raw {
                SettingRaw::List(l) => SettingValue::List(l.clone()),
                other => SettingValue::Str(other.as_text().expect("not null")),
            };
            index_settings.insert(k.clone(), value);
        }
        self.check_allocation_filters(&req.name, &index_settings)?;
        // the version the data node first sees: created (1), put into the
        // project (2), primaries assigned with term 1 (3)
        let mut meta = IndexMetadata {
            name: req.name.clone(),
            version: 3,
            transport_version: TRANSPORT_VERSION.to_string(),
            mapping_version: 1,
            settings_version: 1,
            aliases_version: 1,
            routing_num_shards,
            state: IndexState::Open,
            settings: index_settings,
            mapping: mapping_bytes,
            aliases: BTreeMap::new(),
            primary_terms: vec![1; number_of_shards as usize],
            in_sync_allocations: (0..number_of_shards as i32).map(|s| (s, Vec::new())).collect(),
            mappings_updated_version: INDEX_VERSION_CURRENT,
            system: req.system,
            rollover_infos: BTreeMap::new(),
            stats: None,
            write_load_forecast: None,
            shard_size_forecast: None,
        };
        // the creation's reroute adapts the replicas before it assigns
        // the primaries
        adapt_auto_expand_replicas(&mut meta, &self.local_node());
        // EnableAllocationDecider: the new primaries (an empty store each)
        // may stay unassigned; the index is then published as created
        // (version 1), its primaries without a term
        let allocate = self.new_primaries_allowed(&meta);
        if !allocate {
            meta.version = 1;
            meta.primary_terms = vec![0; number_of_shards as usize];
        }
        // resolveAndValidateAliases: the request's aliases, then the
        // templates' (validated against the index with its mapping)
        for (alias, alias_meta) in &req.aliases {
            // a system index's descriptor names its own alias
            if !req.system {
                check_not_system_name(alias)?;
            }
            validate_alias(alias, &req.name, alias_meta.index_routing.as_deref(), |n| self.name_taken(n, &streams))?;
            if let Some(filter) = alias_meta.filter.as_deref().filter(|f| !f.is_empty()) {
                validate_filter(&meta, alias, filter)?;
            }
            meta.aliases.insert(alias.clone(), alias_meta.clone());
        }
        // applyCreateIndexRequestWithV2Template: a data stream's index takes
        // neither the request's nor the template's aliases (the data stream
        // aliases are createDataStream's)
        if templated && req.data_stream.is_none() {
            let request_names: Vec<String> = req.aliases.iter().map(|(n, _)| n.clone()).collect();
            let checked = meta.clone();
            let mut validate = |alias: &str, alias_meta: &AliasMetadata| -> Result<(), EsException> {
                validate_alias(alias, &req.name, alias_meta.index_routing.as_deref(), |n| self.name_taken(n, &streams))?;
                if let Some(filter) = alias_meta.filter.as_deref() {
                    validate_filter(&checked, alias, filter)?;
                }
                Ok(())
            };
            let maps = creation.alias_maps()?;
            for (alias, alias_meta) in resolve_template_aliases(&req.name, &request_names, &maps, resolve_alias_name, &mut validate)? {
                meta.aliases.insert(alias, alias_meta);
            }
        }
        // IndexMetadata.Builder.build
        if meta.aliases.contains_key(&req.name) {
            return Err(EsException::illegal_argument(format!("alias name [{}] self-conflicts with index name", req.name)));
        }
        // ProjectMetadata.withAddedIndex
        check_new_index_aliases(&meta, |n| self.get(n).is_some() || self.foreign.contains_key(n), &streams)?;
        let changed = match also {
            Some(change) => change(&mut meta, &self.owned_metadata(None, &[]), &streams)?,
            None => Vec::new(),
        };
        let changed_names: Vec<&str> = changed.iter().map(|m| m.name.as_str()).collect();
        let mut first_state = self.owned_metadata(Some(&meta), &changed_names);
        first_state.extend(changed.iter().cloned());
        // createDataStream: the template's aliases become data stream
        // aliases of the new data stream (ProjectMetadata.Builder.put, no
        // validation beyond the project's)
        let mut streams_after = streams.clone();
        let mut new_ds_aliases = None;
        if let (Some(ds), None, Some((_, template))) = (&req.data_stream, req.data_stream_generation, creation.composable()) {
            let CreationTemplates::Composable { templates, .. } = &creation else { unreachable!("a composable template") };
            let mut aliases = streams.aliases.clone();
            for map in crate::index_templates::resolve_aliases(template, templates)? {
                for (alias, alias_meta) in map {
                    let at = aliases.iter().position(|a| a.name == alias);
                    let updated =
                        crate::data_streams::alias_with(at.map(|i| &aliases[i]), &alias, ds, alias_meta.write_index, alias_meta.filter.as_deref());
                    match (at, updated) {
                        (Some(i), Some(u)) => aliases[i] = u,
                        (None, Some(u)) => aliases.push(u),
                        (_, None) => {}
                    }
                }
            }
            if aliases != streams.aliases {
                streams_after.aliases = aliases.clone();
                new_ds_aliases = Some(aliases);
            }
        }
        validate_project(&self.alias_holders(&first_state), &streams_after)?;
        let path = self.env.index_path(&uuid);
        let publish_failed = |e: BoxErr| EsException::internal(format!("failed to publish the cluster state: {e}"));
        // createDataStream puts the data stream with its first backing
        // index; a rollover puts it with its new write index
        if let (Some(ds), Some((_, template))) = (&req.data_stream, creation.composable()) {
            let CreationTemplates::Composable { templates, .. } = &creation else { unreachable!("a composable template") };
            let entry = match req.data_stream_generation {
                None => crate::data_streams::new_data_stream(ds, template, templates, (&req.name, &uuid))?,
                Some(generation) => {
                    let current = gateway
                        .project()
                        .and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM))
                        .and_then(|c| c.get(crate::data_streams::DATA_STREAM_CUSTOM))
                        .and_then(|s| s.get(ds))
                        .cloned()
                        .ok_or_else(|| EsException::internal(format!("data stream [{ds}] is gone")))?;
                    if req.failure_index {
                        crate::data_streams::rolled_over_failure_store(&current, (&req.name, &uuid), generation)
                    } else if req.past_backing_index {
                        crate::data_streams::with_past_backing_index(&current, (&req.name, &uuid), generation)
                    } else {
                        let mode = crate::data_streams::template_index_mode(template, templates)?;
                        crate::data_streams::rolled_over_data_stream(&current, (&req.name, &uuid), generation, mode)
                    }
                }
            };
            crate::data_streams::put_data_stream(&mut gateway, ds, entry)?;
            if let Some(aliases) = &new_ds_aliases {
                let custom = crate::data_streams::with_data_stream_aliases(
                    gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)),
                    aliases,
                );
                gateway
                    .set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, custom)
                    .map_err(|e| EsException::internal(e.to_string()))?;
            }
        }
        // the master publishes the new index (3) before any shard exists
        gateway.publish(&first_state, &[]).map_err(publish_failed)?;
        // the data node applies the other indices' changes
        let mut previous: Vec<(Arc<IndexService>, IndexMetadata)> = Vec::new();
        for m in &changed {
            let svc = self.get(&m.name).expect("a changed index is served here");
            previous.push((svc.clone(), svc.metadata()));
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &m.to_state_bytes())
                .map_err(|e| EsException::internal(format!("failed to apply the metadata of [{}]: {e}", m.name)))?;
            *svc.metadata.lock().unwrap() = m.clone();
        }
        let created = (|| -> Result<IndexService, BoxErr> {
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            if !allocate {
                let cells = (0..number_of_shards).map(|_| ShardCell::empty()).collect();
                let svc = IndexService::build(meta.clone(), path.clone(), mapping.clone(), cells, Vec::new())?;
                svc.initialize_routing("INDEX_CREATED", "UNASSIGNED_EXPECTED");
                svc.mark_new_primaries_unassigned();
                return Ok(svc);
            }
            let mut shards = Vec::with_capacity(number_of_shards as usize);
            let mut allocation_ids = Vec::with_capacity(number_of_shards as usize);
            for shard in 0..number_of_shards {
                let allocation_id = random_base64_uuid();
                shards.push(IndexShard::create(
                    &path.join(shard.to_string()),
                    &uuid,
                    &self.env.node_id,
                    &allocation_id,
                    mapping.clone(),
                    engine_settings.clone(),
                    // PostRecoveryMerger: an index created now is on Lucene 10
                    true,
                )?);
                allocation_ids.push(allocation_id);
            }
            // started shards join the in-sync sets as the master processes
            // their shard-started tasks, one metadata version per
            // publication: ES batches the tasks by timing; this node
            // publishes shard 0 alone (4), then the others together (5),
            // what ES does for indices of two to four shards
            let batches: Vec<std::ops::Range<u32>> =
                if number_of_shards == 1 { vec![0..1] } else { vec![0..1, 1..number_of_shards] };
            for batch in batches {
                meta.version += 1;
                for shard in batch {
                    meta.in_sync_allocations.insert(shard as i32, vec![allocation_ids[shard as usize].clone()]);
                }
                gateway.publish(&self.owned_metadata(Some(&meta), &[]), &[])?;
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            }
            let svc = IndexService::new(meta.clone(), path.clone(), mapping.clone(), shards)?;
            svc.initialize_routing("INDEX_CREATED", "UNASSIGNED_EXPECTED");
            Ok(svc)
        })();
        match created {
            Ok(svc) => {
                let svc = Arc::new(svc);
                self.indices.write().unwrap().insert(req.name.clone(), svc.clone());
                drop(gateway);
                // the shards' recovery loads the search analyzers' resources;
                // a shard that cannot fails, and stays unassigned once its
                // retries are spent
                if allocate {
                    if let Err(e) = self.run_shard_start_hook(&svc) {
                        self.fail_started_primaries(&svc, &e, false)?;
                    }
                }
                Ok(svc)
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&path);
                // the index leaves the cluster state again, the other
                // indices' changes undone
                for (svc, before) in previous {
                    let _ = state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &before.to_state_bytes());
                    *svc.metadata.lock().unwrap() = before;
                }
                gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
                Err(EsException::internal(format!("failed to create index [{}]: {e}", req.name)))
            }
        }
    }

    /// Delete one index; a name that is not in the cluster state is
    /// index_not_found.
    pub fn delete_index(&self, name: &str) -> Result<(), EsException> {
        if self.get(name).is_none() && !self.foreign.contains_key(name) {
            return Err(EsException::index_not_found(name));
        }
        self.delete_indices(&[name.to_string()]).map(|_| ())
    }

    /// MetadataDeleteIndexService.deleteIndices + IndicesService.removeIndex(DELETED)
    /// (whether a cluster state was published):
    /// one cluster state update removes every index and adds a tombstone
    /// for each, or fails before removing any. A name no longer in the
    /// state (deleted by a concurrent request after resolution) is skipped.
    pub fn delete_indices(&self, names: &[String]) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        let targets = self.deletion_targets(&gateway, names)?;
        if targets.is_empty() {
            return Ok(false);
        }
        // the deleted backing and failure indices leave their data streams
        let before = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        let names: Vec<String> = targets.iter().map(|t| t.0.clone()).collect();
        let streams_after = data_streams_without_indices(&gateway, before.as_ref(), &names)?;
        if let Some(after) = &streams_after {
            gateway
                .set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, after.clone())
                .map_err(|e| EsException::internal(e.to_string()))?;
        }
        // the master publishes the deletion with the tombstones, then the
        // data node removes the indices
        let without: Vec<&str> = targets.iter().map(|t| t.0.as_str()).collect();
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &without), &tombstones(&targets)) {
            if let (Some(before), Some(_)) = (before, &streams_after) {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        self.remove_indices(targets)?;
        Ok(true)
    }

    /// MetadataDataStreamsService.modifyDataStream: the actions applied in
    /// order to the project as the previous ones left it, in one cluster
    /// state update (a failing action fails them all), then the indices the
    /// delete actions took out of their data streams deleted
    /// (MetadataDeleteIndexService.deleteIndices).
    pub fn modify_data_stream(&self, actions: &[crate::data_streams::DataStreamAction]) -> Result<(), EsException> {
        use crate::data_streams::{stored_index_names, DataStreamActionType, DATA_STREAM_CUSTOM};
        let mut gateway = self.gateway.task();
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let mut custom = before.clone();
        // the indices whose metadata the actions change, with the merged
        // mapping of those whose mapping changes
        let mut changed: Vec<(Arc<IndexService>, Option<Mapping>, IndexMetadata)> = Vec::new();
        let mut deleted: Vec<String> = Vec::new();
        let stored = |custom: &Option<es_codec::smile::SmileValue>, name: &str| {
            custom.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|m| m.get(name)).cloned()
        };
        for action in actions {
            // validateDataStream (a null name is no data stream)
            let Some(ds) = action.data_stream.as_deref().and_then(|name| stored(&custom, name)) else {
                return Err(EsException::illegal_argument(format!(
                    "data stream [{}] not found",
                    action.data_stream.as_deref().unwrap_or("null")
                )));
            };
            let data_stream = action.data_stream.as_deref().expect("found above");
            match action.kind {
                DataStreamActionType::AddBackingIndex => {
                    // validateIndex: a concrete index of the project
                    let svc = match self.get(&action.index) {
                        Some(svc) if !deleted.contains(&action.index) => svc,
                        _ if self.foreign.contains_key(&action.index) => {
                            return Err(EsException::not_supported(format!(
                                "adding index [{}], which this node serves read-only, to a data stream is not supported yet",
                                action.index
                            )));
                        }
                        _ => return Err(EsException::illegal_argument(format!("index [{}] not found", action.index))),
                    };
                    let at = changed.iter().position(|c| c.0.name() == svc.name());
                    let current = at.map_or_else(|| svc.metadata(), |i| changed[i].2.clone());
                    // MetadataMigrateToDataStreamService.prepareBackingIndex
                    let empty = match &current.mapping {
                        None => true,
                        Some(bytes) => serde_json::from_slice::<Value>(bytes).is_ok_and(|v| v == serde_json::json!({"_doc": {}})),
                    };
                    if empty {
                        return Err(EsException::illegal_argument(format!(
                            "backing index [{}] must have mappings for a timestamp field",
                            action.index
                        )));
                    }
                    let timestamp_mapping = serde_json::json!({"_doc": {"_data_stream_timestamp": {"enabled": true}}});
                    let (merged, mut meta) = merge_mapping_update(&svc, &timestamp_mapping, true)?.expect("a forced update");
                    meta.settings = current.settings.clone();
                    meta.settings_version = current.settings_version;
                    meta.version = current.version + 1;
                    if meta.setting(crate::settings::INDEX_HIDDEN) != Some("true") {
                        meta.settings.insert(crate::settings::INDEX_HIDDEN.to_string(), SettingValue::Str("true".into()));
                        meta.settings_version += 1;
                    }
                    // a failure store index takes the failure store's
                    // refresh interval, which no node setting gives here
                    meta.system = ds.get("system").is_some_and(|v| matches!(v, es_codec::smile::SmileValue::Bool(true)));
                    // DataStream.addBackingIndex / addFailureStoreIndex
                    let parent = custom.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|m| match m {
                        es_codec::smile::SmileValue::Object(streams) => streams.iter().find_map(|(name, other)| {
                            if stored_index_names(other, false).contains(&action.index) {
                                Some((name.clone(), false))
                            } else if stored_index_names(other, true).contains(&action.index) {
                                Some((name.clone(), true))
                            } else {
                                None
                            }
                        }),
                        _ => None,
                    });
                    let updated = match parent {
                        Some((parent, in_failure_store)) => {
                            if parent != data_stream || in_failure_store != action.failure_store {
                                return Err(EsException::illegal_argument(format!(
                                    "cannot add index [{}] to data stream [{}] because it is already a {} index on data stream [{parent}]",
                                    action.index,
                                    data_stream,
                                    if in_failure_store { "failure store" } else { "backing" },
                                )));
                            }
                            None
                        }
                        None => {
                            // ensureNoAliasesOnIndex (the index as the
                            // previous actions left it)
                            let aliases: Vec<&String> = current.aliases.keys().collect();
                            if !aliases.is_empty() {
                                let many = aliases.len() > 1;
                                return Err(EsException::illegal_argument(format!(
                                    "cannot add index [{}] to data stream [{}] until its {} [{}] {} removed",
                                    action.index,
                                    data_stream,
                                    if many { "aliases" } else { "alias" },
                                    aliases.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(","),
                                    if many { "are" } else { "is" },
                                )));
                            }
                            Some(crate::data_streams::with_index_added(&ds, (&action.index, svc.uuid()), action.failure_store))
                        }
                    };
                    match at {
                        Some(i) => changed[i] = (svc.clone(), Some(merged), meta),
                        None => changed.push((svc.clone(), Some(merged), meta)),
                    }
                    if let Some(updated) = updated {
                        custom = Some(crate::data_streams::with_data_stream(custom.as_ref(), data_stream, updated));
                    }
                }
                DataStreamActionType::RemoveBackingIndex | DataStreamActionType::DeleteBackingIndex => {
                    let list = stored_index_names(&ds, action.failure_store);
                    if !list.contains(&action.index) {
                        return Err(EsException::illegal_argument(format!(
                            "index [{}] not found in data stream [{}]",
                            action.index, data_stream
                        )));
                    }
                    // DataStream.removeBackingIndex refuses the write index
                    if !action.failure_store && list.last() == Some(&action.index) {
                        return Err(EsException::illegal_argument(format!(
                            "cannot remove backing index [{}] of data stream [{}] because it is the write index",
                            action.index, data_stream
                        )));
                    }
                    let updated = crate::data_streams::without_index(&ds, &action.index, action.failure_store);
                    custom = Some(crate::data_streams::with_data_stream(custom.as_ref(), data_stream, updated));
                    if action.kind == DataStreamActionType::DeleteBackingIndex {
                        if !deleted.contains(&action.index) {
                            deleted.push(action.index.clone());
                        }
                        continue;
                    }
                    // the index is shown again
                    let Some(svc) = self.get(&action.index).filter(|_| !deleted.contains(&action.index)) else { continue };
                    let at = changed.iter().position(|c| c.0.name() == svc.name());
                    let mut meta = at.map_or_else(|| svc.metadata(), |i| changed[i].2.clone());
                    meta.settings.insert(crate::settings::INDEX_HIDDEN.to_string(), SettingValue::Str("false".into()));
                    meta.settings_version += 1;
                    meta.version += 1;
                    match at {
                        Some(i) => changed[i].2 = meta,
                        None => changed.push((svc.clone(), None, meta)),
                    }
                }
            }
        }
        // MetadataDeleteIndexService.deleteIndices over the indices the
        // delete actions took out (their data streams no longer hold them)
        let targets = self.deletion_targets_in(&gateway, &deleted, false)?;
        changed.retain(|c| !deleted.iter().any(|d| d == c.0.name()));
        let mut without: Vec<&str> = targets.iter().map(|t| t.0.as_str()).collect();
        without.extend(changed.iter().map(|c| c.0.name()));
        let mut owned = self.owned_metadata(None, &without);
        owned.extend(changed.iter().map(|c| c.2.clone()));
        if let Some(after) = &custom {
            gateway.set_project_custom(DATA_STREAM_CUSTOM, after.clone()).map_err(|e| EsException::internal(e.to_string()))?;
        }
        if let Err(e) = gateway.publish(&owned, &tombstones(&targets)) {
            if let Some(before) = before {
                let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        // the data node applies the new metadata and removes the indices
        for (svc, merged, meta) in changed {
            let applied = (|| -> Result<(), BoxErr> {
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())?;
                match merged {
                    Some(merged) => svc.apply_mapping(merged, meta),
                    None => {
                        *svc.metadata.lock().unwrap() = meta;
                        Ok(())
                    }
                }
            })();
            applied.map_err(|e| EsException::internal(format!("failed to apply the data stream update of [{}]: {e}", svc.name())))?;
        }
        self.remove_indices(targets)
    }

    /// MetadataDataStreamsService.deleteDataStreams: each data stream
    /// removed from the project, then its backing and failure indices
    /// deleted (MetadataDeleteIndexService.deleteIndices), all in one
    /// cluster state update. A data stream alias that points to one of them
    /// is refused explicitly: rewriting the alias (DataStreamAlias
    /// .removeDataStream) is not modelled.
    pub fn delete_data_streams(&self, names: &[String]) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let mut backing: Vec<String> = Vec::new();
        for name in names {
            let Some(ds) = streams.streams.iter().find(|s| &s.name == name) else {
                return Err(EsException::new("resource_not_found_exception", format!("data stream [{name}] not found"), 404));
            };
            backing.extend(ds.indices.iter().chain(&ds.failure_indices).cloned());
        }
        let before = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        let after = crate::data_streams::without_data_streams(before.as_ref(), names)?;
        let restore = |gateway: &mut GatewayState| {
            if let Some(before) = &before {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before.clone());
            }
        };
        gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        let targets = match self.deletion_targets(&gateway, &backing) {
            Ok(t) => t,
            Err(e) => {
                restore(&mut gateway);
                return Err(e);
            }
        };
        let without: Vec<&str> = targets.iter().map(|t| t.0.as_str()).collect();
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &without), &tombstones(&targets)) {
            restore(&mut gateway);
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        self.remove_indices(targets)
    }

    /// The checks of MetadataDeleteIndexService.deleteIndices: the indices
    /// still in the state, in the order its HashSet<Index> walks them
    /// (Index.hashCode: 31 * name + uuid), which decides which write index
    /// is reported and the order of the tombstones.
    fn deletion_targets(&self, gateway: &GatewayState, names: &[String]) -> Result<Vec<DeletionTarget>, EsException> {
        self.deletion_targets_in(gateway, names, true)
    }

    /// deletion_targets, checking the data streams' write indices or not
    /// (the indices a modify data stream request deletes have left their
    /// data streams already).
    fn deletion_targets_in(&self, gateway: &GatewayState, names: &[String], check_write: bool) -> Result<Vec<DeletionTarget>, EsException> {
        let mut targets: Vec<DeletionTarget> = Vec::new();
        for name in names {
            if targets.iter().any(|t| &t.0 == name) {
                continue;
            }
            if let Some(svc) = self.get(name) {
                targets.push((name.clone(), svc.uuid().to_string(), Some(svc)));
            } else if let Some(f) = self.foreign.get(name) {
                targets.push((name.clone(), f.uuid.clone(), None));
            }
        }
        if targets.is_empty() {
            return Ok(targets);
        }
        let hashes: Vec<i32> = targets
            .iter()
            .map(|(n, u, _)| string_hash_code(n).wrapping_mul(31).wrapping_add(string_hash_code(u)))
            .collect();
        let targets: Vec<_> = hash_code_order(&hashes).into_iter().map(|i| targets[i].clone()).collect();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        for (name, _, _) in targets.iter().filter(|_| check_write) {
            for ds in &streams.streams {
                let failure_write = ds.failure_indices.last() == Some(name);
                if failure_write || ds.indices.last() == Some(name) {
                    return Err(EsException::illegal_argument(format!(
                        "index [{name}] is the {}write index for data stream [{}] and cannot be deleted",
                        if failure_write { "failure store " } else { "" },
                        ds.name
                    )));
                }
            }
        }
        if let Some((name, _, _)) = targets.iter().find(|t| t.2.is_none()) {
            return Err(EsException::not_supported(format!(
                "deleting index [{name}], which this node serves read-only, is not supported yet"
            )));
        }
        Ok(targets)
    }

    /// IndicesService.removeIndex(DELETED) on the data node, after the
    /// deletion was published.
    fn remove_indices(&self, targets: Vec<DeletionTarget>) -> Result<(), EsException> {
        let mut failed = Vec::new();
        for (name, _, svc) in targets {
            let svc = svc.expect("read-only targets were refused");
            self.indices.write().unwrap().remove(&name);
            self.record_closed_copies(svc.closing_stats());
            svc.close();
            // a concurrent reader may hold a file for a moment (Windows)
            let mut last = None;
            for _ in 0..50 {
                match std::fs::remove_dir_all(&svc.path) {
                    Ok(()) => {
                        last = None;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        last = None;
                        break;
                    }
                    Err(e) => last = Some(e),
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if let Some(e) = last {
                failed.push(format!("[{name}]: {e}"));
            }
        }
        if !failed.is_empty() {
            return Err(EsException::internal(format!("failed to delete index files {}", failed.join(", "))));
        }
        Ok(())
    }

    /// MetadataIndexAliasesService: one cluster state update for the alias
    /// actions of a request (indices removed by remove_index actions go with
    /// it, with their tombstones), then the data node applies the new index
    /// metadata. A request that changes nothing publishes nothing (whether
    /// a cluster state was published).
    pub fn update_aliases(&self, actions: &[AliasAction], validate_filter: &FilterValidator) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        for action in actions {
            if let AliasAction::Add { alias, .. } = action {
                check_not_system_name(alias)?;
            }
        }
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let project = AliasProject {
            indices: self.all().iter().map(|s| (s.name().to_string(), s.metadata())).collect(),
            read_only: self.foreign.keys().cloned().collect(),
            streams: &streams,
        };
        let update = apply_alias_actions(&project, actions, validate_filter)?;
        if update.is_noop() {
            return Ok(false);
        }
        let targets = self.deletion_targets(&gateway, &update.removed)?;
        let mut without: Vec<&str> = targets.iter().map(|t| t.0.as_str()).collect();
        without.extend(update.changed.iter().map(|m| m.name.as_str()));
        let mut owned = self.owned_metadata(None, &without);
        owned.extend(update.changed.iter().cloned());
        let mut after = streams.clone();
        if let Some(aliases) = &update.data_stream_aliases {
            after.aliases = aliases.clone();
        }
        validate_project(&self.alias_holders(&owned), &after)?;
        let before = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        if let Some(aliases) = &update.data_stream_aliases {
            let custom = crate::data_streams::with_data_stream_aliases(before.as_ref(), aliases);
            gateway
                .set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, custom)
                .map_err(|e| EsException::internal(e.to_string()))?;
        }
        if let Err(e) = gateway.publish(&owned, &tombstones(&targets)) {
            if let (Some(before), Some(_)) = (before, &update.data_stream_aliases) {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        self.remove_indices(targets)?;
        // the data node records the new metadata with each index (dangling
        // indices info)
        for meta in update.changed {
            let svc = self.get(&meta.name).expect("a changed index is served here");
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())
                .map_err(|e| EsException::internal(format!("failed to apply the alias update of [{}]: {e}", meta.name)))?;
            *svc.metadata.lock().unwrap() = meta;
        }
        Ok(true)
    }

    /// The write operations of a shard request (one shard of one index),
    /// each in order (TransportShardBulkAction), with dynamic mapping
    /// updates published as the operations need them.
    pub fn write(
        &self,
        svc: &IndexService,
        shard_id: u32,
        ops: &[WriteOp],
    ) -> Result<Vec<Result<WriteResult, EsException>>, EsException> {
        let results = svc.write(shard_id, ops, &|svc, update| self.update_mapping(svc, update))?;
        self.indexing_bytes_written(ops, results.iter());
        Ok(results)
    }

    /// IndexingMemoryController.postIndex and postDelete for the
    /// operations of a shard request that succeeded (their
    /// estimatedSizeInBytes), once the copy is released
    fn indexing_bytes_written<'r>(&self, ops: &[WriteOp], results: impl Iterator<Item = &'r Result<WriteResult, EsException>>) {
        let bytes: i64 = ops
            .iter()
            .zip(results)
            .map(|(op, r)| match (op, r) {
                (WriteOp::Index(op), Ok(w)) => crate::indexing_memory::estimated_index_bytes(&w.id, op.source),
                (WriteOp::Delete(op), Ok(_)) => crate::indexing_memory::estimated_delete_bytes(op.id),
                _ => 0,
            })
            .sum();
        crate::indexing_memory::controller().bytes_written(bytes, self);
    }

    /// `write` in steps: operations of the shard request, as many calls
    /// as needed, then finish_shard_request once.
    pub fn write_ops(
        &self,
        svc: &IndexService,
        shard_id: u32,
        ops: &[WriteOp],
    ) -> Result<Vec<Result<WriteResult, EsException>>, EsException> {
        Ok(self.write_ops_with_ids(svc, shard_id, ops)?.into_iter().map(|(r, _)| r).collect())
    }

    /// write_ops, each result with the _id the operation's parse derived
    /// (a time_series document's, which a failure after the parse names).
    pub fn write_ops_with_ids(
        &self,
        svc: &IndexService,
        shard_id: u32,
        ops: &[WriteOp],
    ) -> Result<Vec<(Result<WriteResult, EsException>, Option<String>)>, EsException> {
        let results = svc.write_ops(shard_id, ops, &|svc, update| self.update_mapping(svc, update))?;
        self.indexing_bytes_written(ops, results.iter().map(|(r, _)| r));
        Ok(results)
    }

    /// The translog fsync and after-write check ending a shard request run
    /// through write_ops.
    pub fn finish_shard_request(&self, svc: &IndexService, shard_id: u32) -> Result<(), EsException> {
        svc.finish_shard_request(shard_id)
    }

    /// MetadataMappingService for a dynamic mapping update (the master's
    /// put-mapping task) and the data node applying the resulting state.
    /// An update that leaves the mapping source unchanged (another
    /// operation added the same fields first) publishes nothing.
    fn update_mapping(&self, svc: &IndexService, update: &DynamicUpdate) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        // the index may have been deleted, or deleted and created again
        match self.get(svc.name()) {
            Some(current) if std::ptr::eq(current.as_ref(), svc) => {}
            _ => return Err(EsException::index_not_found(svc.name())),
        }
        let mut merged = svc.mapping().merge_dynamic(update).map_err(merge_exception)?;
        check_merged_mapping(&svc.metadata(), &merged)?;
        check_synthetic_mapping(&merged)?;
        check_sort_mapping(&svc.metadata(), &merged)?;
        let source = mapping_source_bytes(&merged);
        let meta = svc.metadata();
        if meta.mapping.as_deref() == Some(source.as_slice()) {
            return Ok(());
        }
        let dimensions = dimensions_update(&meta, &mut merged)?;
        let meta = mapping_updated(meta, source, &merged, dimensions);
        self.publish_mapping_updates(&mut gateway, vec![(svc, merged, meta)])
    }

    /// TransportPutMappingAction + MetadataMappingService.PutMappingExecutor
    /// for an explicit update (MergeReason.MAPPING_UPDATE) of the given
    /// indices, in order. One task: the first index that refuses the update
    /// fails it and nothing is published; an index whose mapping source the
    /// update leaves unchanged is not touched (whether a cluster state was
    /// published).
    pub fn put_mapping(&self, names: &[String], body: &Value) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        let mut services = Vec::new();
        for name in names {
            let svc = self.get(name).ok_or_else(|| EsException::index_not_found(name))?;
            if svc.metadata().system {
                // checkForSystemIndexViolations compares with the descriptors
                return Err(EsException::not_supported(format!("updating the mapping of system index [{name}] is not supported yet")));
            }
            services.push(svc);
        }
        let mut changes = Vec::new();
        for svc in &services {
            if let Some((merged, meta)) = merge_mapping_update(svc, body, false)? {
                changes.push((svc.as_ref(), merged, meta));
            }
        }
        if changes.is_empty() {
            return Ok(false);
        }
        self.publish_mapping_updates(&mut gateway, changes).map(|()| true)
    }

    /// Publish the new metadata of indices whose mapping changed, then have
    /// each apply it: the data node records it with the index (dangling
    /// indices info) and its mapper service takes the merged mapping.
    fn publish_mapping_updates(
        &self,
        gateway: &mut GatewayState,
        changes: Vec<(&IndexService, Mapping, IndexMetadata)>,
    ) -> Result<(), EsException> {
        let names: Vec<&str> = changes.iter().map(|c| c.0.name()).collect();
        let mut owned = self.owned_metadata(None, &names);
        owned.extend(changes.iter().map(|c| c.2.clone()));
        gateway
            .publish(&owned, &[])
            .map_err(|e| EsException::internal(format!("failed to publish the cluster state: {e}")))?;
        for (svc, merged, meta) in changes {
            let applied = (|| -> Result<(), BoxErr> {
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())?;
                svc.apply_mapping(merged, meta)
            })();
            applied.map_err(|e| EsException::internal(format!("failed to apply the mapping update of [{}]: {e}", svc.name())))?;
        }
        Ok(())
    }

    /// The metadata of every index this node serves, `changed` standing in
    /// for the indices of the same names.
    fn owned_with(&self, changed: &[IndexMetadata]) -> Vec<IndexMetadata> {
        self.all()
            .iter()
            .map(|s| changed.iter().find(|m| m.name == s.name).cloned().unwrap_or_else(|| s.metadata()))
            .collect()
    }

    /// TransportCloseIndexAction.masterOperation +
    /// MetadataIndexStateService.closeIndices over concrete indices: the
    /// indices it closed (name, uuid) in the order CloseIndexResponse lists
    /// them, none when every index was closed already.
    ///
    /// The cluster states Elasticsearch publishes, in order: the closing
    /// blocks (metadata unchanged); the closed indices (state CLOSE,
    /// `index.verified_before_close`, settings version + 1, version + 1);
    /// then the reroute that assigns the closed copies and their started
    /// tasks (`reassign`). Between the first two, each shard is verified and
    /// force-flushed under the block; here the shards stay locked from their
    /// flush until they close, which keeps writes out as the block does.
    pub fn close_indices(&self, names: &[String]) -> Result<Vec<(String, String)>, EsException> {
        self.close_indices_with(names, None)
    }

    /// close_indices, with the close request's ack timeout (milliseconds),
    /// the timeout of the verification of the copies on other nodes
    pub fn close_indices_with(&self, names: &[String], ack_timeout: Option<i64>) -> Result<Vec<(String, String)>, EsException> {
        let mut gateway = self.gateway.task();
        // addIndexClosedBlocks: the indices not closed yet
        let mut targets: Vec<Arc<IndexService>> = Vec::new();
        for name in names {
            if let Some(svc) = self.get(name) {
                if svc.has_unassigned_primary() {
                    return Err(EsException::not_supported(format!(
                        "closing index [{name}], some of whose primaries are unassigned, is not supported yet"
                    )));
                }
                if !svc.is_closed() && !targets.iter().any(|t| t.name() == name) {
                    targets.push(svc);
                }
            } else if let Some(f) = self.foreign.get(name) {
                if f.metadata.get("state").and_then(Value::as_str) != Some("close") {
                    return Err(EsException::not_supported(format!(
                        "closing index [{name}], which this node serves read-only, is not supported yet"
                    )));
                }
            }
        }
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        // addIndexClosedBlocks: a closing block of its own for each index
        for svc in &targets {
            *svc.closing_block.lock().unwrap() = Some(random_base64_uuid());
        }
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        // that task ends once its state is applied on the other nodes,
        // whose copies the verification checks for the block; the next
        // closes
        drop(gateway);
        self.await_published();
        let mut gateway = self.gateway.task();
        // TransportVerifyShardBeforeCloseAction on every shard, its
        // operations blocked: phase 1 syncs the translog of each copy
        // (async durability may have left it behind), which moves the
        // global checkpoint up to the max seq_no; phase 2 checks that they
        // are equal, then flushes each copy
        let verify = self.close_verify_hook.read().unwrap().clone();
        let mut locked = Vec::with_capacity(targets.len());
        let verified = (|| -> Result<(), EsException> {
            for svc in &targets {
                let block = svc.closing_block().unwrap_or_default();
                let mut guards = Vec::with_capacity(svc.shards.len());
                for (id, cell) in svc.shards.iter().enumerate() {
                    let mut guard = cell.shard.lock().unwrap();
                    let shard = guard.as_mut().ok_or_else(|| EsException::index_not_found(svc.name()))?;
                    shard.engine.sync_translog().map_err(|e| svc.engine_error(id as u32, e))?;
                    if let Some(verify) = &verify {
                        verify(svc, id as u32, shard, &block, true, ack_timeout)?;
                    }
                    shard.engine.update_global_checkpoint_on_primary();
                    // Engine.verifyEngineBeforeIndexClosing
                    let (global_checkpoint, max_seq_no) = (shard.engine.global_checkpoint(), shard.engine.max_seq_no());
                    if global_checkpoint != max_seq_no {
                        return Err(EsException::java(
                            "illegal_state_exception",
                            format!(
                                "Global checkpoint [{global_checkpoint}] mismatches maximum sequence number [{max_seq_no}] on index shard [{}][{id}]",
                                svc.name()
                            ),
                        ));
                    }
                    shard.flush(true).map_err(|e| svc.engine_error(id as u32, e))?;
                    if let Some(verify) = &verify {
                        verify(svc, id as u32, shard, &block, false, ack_timeout)?;
                    }
                    guards.push(guard);
                }
                locked.push(guards);
            }
            Ok(())
        })();
        if let Err(e) = verified {
            // a failed verification leaves the indices open, without
            // their closing blocks
            drop(locked);
            for svc in &targets {
                *svc.closing_block.lock().unwrap() = None;
            }
            gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
            return Err(e);
        }
        // closeRoutingTable; ProjectMetadata.put bumps the version
        let closed: Vec<IndexMetadata> = targets
            .iter()
            .map(|svc| {
                let mut meta = svc.metadata();
                meta.state = IndexState::Close;
                meta.settings.insert(VERIFIED_BEFORE_CLOSE.to_string(), SettingValue::Str("true".into()));
                meta.settings_version += 1;
                meta.version += 1;
                meta
            })
            .collect();
        gateway.publish(&self.owned_with(&closed), &[]).map_err(publish_failed)?;
        // the data node removes the open shards (IndexService closed)
        let mut closing = Vec::new();
        for (svc, guards) in targets.iter().zip(locked) {
            svc.closed.store(true, Ordering::SeqCst);
            for (id, (cell, mut guard)) in svc.shards.iter().zip(guards).enumerate() {
                closing.extend(guard.as_ref().and_then(|shard| svc.closing_shard_stats(id, shard)));
                *guard = None;
                drop(guard);
                cell.refreshed.notify_all();
            }
        }
        self.record_closed_copies(closing);
        let result: Vec<(String, String)> = targets.iter().map(|s| (s.name().to_string(), s.uuid().to_string())).collect();
        self.reassign(&mut gateway, &targets, closed)?;
        // closingResults: a HashMap<Index, IndexResult> (Index.hashCode:
        // 31 * name + uuid)
        let hashes: Vec<i32> =
            result.iter().map(|(n, u)| string_hash_code(n).wrapping_mul(31).wrapping_add(string_hash_code(u))).collect();
        Ok(hash_code_order(&hashes).into_iter().map(|i| result[i].clone()).collect())
    }

    /// TransportOpenIndexAction.masterOperation +
    /// MetadataIndexStateService.openIndices over concrete indices: the
    /// shard limit for the closed ones, then one cluster state with them
    /// open (verified_before_close removed, settings version + 1, version
    /// + 1) and the reroute that assigns their copies (`reassign`). Indices
    /// already open are left alone (whether a cluster state was published).
    pub fn open_indices(&self, names: &[String]) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        let mut targets: Vec<Arc<IndexService>> = Vec::new();
        for name in names {
            if let Some(svc) = self.get(name) {
                if svc.is_closed() && !targets.iter().any(|t| t.name() == name) {
                    targets.push(svc);
                }
            } else if let Some(f) = self.foreign.get(name) {
                if f.metadata.get("state").and_then(Value::as_str) == Some("close") {
                    return Err(EsException::not_supported(format!(
                        "opening index [{name}], which this node serves read-only, is not supported yet"
                    )));
                }
            }
        }
        // ShardLimitValidator.validateShardLimit(nodes, metadata, indicesToOpen)
        let new_shards: i64 =
            targets.iter().map(|s| s.number_of_shards() as i64 * (1 + s.number_of_replicas() as i64)).sum();
        self.validate_new_shards(new_shards)?;
        if targets.is_empty() {
            return Ok(false);
        }
        let opened: Vec<IndexMetadata> = targets
            .iter()
            .map(|svc| {
                let mut meta = svc.metadata();
                meta.state = IndexState::Open;
                meta.settings.remove(VERIFIED_BEFORE_CLOSE);
                meta.settings_version += 1;
                meta.version += 1;
                meta
            })
            .collect();
        gateway.publish(&self.owned_with(&opened), &[]).map_err(publish_failed)?;
        // the data node removes the closed copies (IndexService closed);
        // their counters are a new shard's, so OldShardsStats keeps nothing
        for svc in &targets {
            svc.closed_shards.lock().unwrap().clear();
        }
        self.reassign(&mut gateway, &targets, opened)?;
        drop(gateway);
        for target in &targets {
            if let Some(svc) = self.get(target.name()) {
                // a recovery that fails leaves the primaries unassigned
                // (their stores kept) once the retries are spent
                if let Err(e) = self.run_shard_start_hook(&svc) {
                    self.fail_started_primaries(&svc, &e, true)?;
                }
            }
        }
        Ok(true)
    }

    /// MetadataCreateIndexService.validateIndexName for an index about to
    /// be created: a valid name that no index or alias takes.
    pub fn validate_new_index_name(&self, name: &str) -> Result<(), EsException> {
        let streams = self.gateway.lock().unwrap().data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        self.check_new_index_name(name, &streams)
    }

    /// RestoreSnapshotStateTask.execute, the reroute that assigns the
    /// restored primaries here and their recoveries from the snapshot
    /// (StoreRecovery.recoverFromRepository): each target's metadata, as the
    /// restore computed it, is published with its primaries assigned (a new
    /// primary term), each shard is filled by `restore_files` (index name,
    /// shard, the copy's index directory) and opened, and the started copies
    /// join the in-sync sets. A target that names a closed index replaces
    /// it, keeping its uuid; any other target is a new index.
    pub fn restore_indices(
        &self,
        targets: Vec<(IndexMetadata, SnapshotSource)>,
        restore_files: &mut dyn FnMut(&str, u32, &Path) -> Result<Vec<(String, i64)>, BoxErr>,
    ) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let mut prepared = Vec::with_capacity(targets.len());
        let mut new_shards = 0i64;
        for (mut meta, source) in targets {
            let mapping = servable_metadata(&meta).map_err(|reason| {
                EsException::not_supported(format!("restoring index [{}] is not supported yet: {reason}", meta.name))
            })?;
            let engine_settings = index_engine_settings(&meta, &mapping)?;
            // an open one only when the request restores over it (the
            // caller's validateExistingOpenIndexForRestore)
            let replaced = match self.get(&meta.name) {
                Some(svc) => Some(svc),
                None if self.foreign.contains_key(&meta.name) => {
                    return Err(EsException::not_supported(format!(
                        "restoring over index [{}], which this node serves read-only, is not supported yet",
                        meta.name
                    )))
                }
                None => {
                    // MetadataCreateIndexService.validateIndexName
                    validate_index_name(&meta.name)?;
                    if self.has_alias(&meta.name, &streams) {
                        return Err(invalid_index_name(&meta.name, "already exists as alias"));
                    }
                    None
                }
            };
            new_shards += meta.number_of_shards() as i64 * (1 + meta.number_of_replicas() as i64);
            // the reroute assigns each primary: a new primary term, and the
            // copies of before are no longer in sync
            for term in &mut meta.primary_terms {
                *term += 1;
            }
            meta.in_sync_allocations = (0..meta.number_of_shards() as i32).map(|s| (s, Vec::new())).collect();
            prepared.push((meta, source, Arc::new(mapping), engine_settings, replaced));
        }
        self.validate_new_shards(new_shards)?;
        let metas: Vec<IndexMetadata> = prepared.iter().map(|(m, ..)| m.clone()).collect();
        let replaced_names: Vec<&str> = prepared.iter().filter(|p| p.4.is_some()).map(|p| p.0.name.as_str()).collect();
        let mut owned = self.owned_metadata(None, &replaced_names);
        owned.extend(metas.iter().cloned());
        validate_project(&self.alias_holders(&owned), &streams)?;
        gateway.publish(&owned, &[]).map_err(publish_failed)?;
        let mut services = Vec::with_capacity(prepared.len());
        for (mut meta, source, mapping, engine_settings, replaced) in prepared {
            let uuid = meta.uuid().to_string();
            let path = self.env.index_path(&uuid);
            let opened = (|| -> Result<IndexService, BoxErr> {
                if let Some(old) = &replaced {
                    if old.is_closed() {
                        // the closed copies are removed before the restored ones start
                        old.closed_shards.lock().unwrap().clear();
                    } else {
                        // an open index restored over in place: its index
                        // service is removed (the open shards with it) and
                        // recreated for the restored copies
                        let mut closing = Vec::new();
                        old.closed.store(true, Ordering::SeqCst);
                        for (id, cell) in old.shards.iter().enumerate() {
                            let mut guard = cell.shard.lock().unwrap();
                            closing.extend(guard.as_ref().and_then(|shard| old.closing_shard_stats(id, shard)));
                            *guard = None;
                            drop(guard);
                            cell.refreshed.notify_all();
                        }
                        self.record_closed_copies(closing);
                    }
                }
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
                let merge_after_recovery = merges_after_recovery(&meta);
                let mut shards = Vec::with_capacity(meta.number_of_shards() as usize);
                for shard in 0..meta.number_of_shards() {
                    let allocation_id = random_base64_uuid();
                    let mut fill = |dir: &Path| restore_files(&meta.name, shard, dir);
                    shards.push(IndexShard::restore(
                        &path.join(shard.to_string()),
                        &uuid,
                        &self.env.node_id,
                        &allocation_id,
                        meta.primary_terms[shard as usize],
                        mapping.clone(),
                        engine_settings.clone(),
                        merge_after_recovery,
                        source.clone(),
                        &mut fill,
                    )?);
                    meta.in_sync_allocations.insert(shard as i32, vec![allocation_id]);
                }
                // the started shards join the in-sync sets
                meta.version += 1;
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
                let svc = IndexService::new(meta.clone(), path.clone(), mapping.clone(), shards)?;
                let reason = if replaced.is_some() { "EXISTING_INDEX_RESTORED" } else { "NEW_INDEX_RESTORED" };
                svc.initialize_routing(reason, "UNASSIGNED_EXPECTED");
                Ok(svc)
            })();
            match opened {
                Ok(svc) => services.push(Arc::new(svc)),
                Err(e) => {
                    if replaced.is_none() {
                        let _ = std::fs::remove_dir_all(&path);
                    }
                    let _ = gateway.publish(&self.owned_metadata(None, &[meta.name.as_str()]), &[]);
                    if replaced.is_some() {
                        self.indices.write().unwrap().remove(&meta.name);
                    }
                    return Err(EsException::internal(format!("failed to restore index [{}]: {e}", meta.name)));
                }
            }
        }
        {
            let mut map = self.indices.write().unwrap();
            for svc in &services {
                map.insert(svc.name.clone(), svc.clone());
            }
        }
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        drop(gateway);
        for svc in &services {
            self.run_shard_start_hook(svc).map_err(|e| Self::shards_failed_to_start(svc.name(), e))?;
        }
        Ok(())
    }

    /// The reroute after indices changed state, and the data node following
    /// it: every copy is assigned again (primary term + 1, version + 1,
    /// published); the data node records the metadata with the index
    /// (dangling indices info) and opens the copies, on a NoOpEngine when
    /// the index is closed; then the master processes the shard-started
    /// tasks: shard 0 alone (version + 1, as the timestamp ranges become
    /// unknown), then the other shards together (nothing changes), the
    /// batching Elasticsearch shows for indices of two to four shards. The
    /// new services replace `old`.
    fn reassign(
        &self,
        gateway: &mut GatewayState,
        old: &[Arc<IndexService>],
        mut metas: Vec<IndexMetadata>,
    ) -> Result<(), EsException> {
        for meta in &mut metas {
            for term in &mut meta.primary_terms {
                *term += 1;
            }
            meta.version += 1;
        }
        gateway.publish(&self.owned_with(&metas), &[]).map_err(publish_failed)?;
        let mut services = Vec::with_capacity(old.len());
        for (svc, meta) in old.iter().zip(&metas) {
            let opened = (|| -> Result<IndexService, BoxErr> {
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())?;
                // initializeAsFromOpenToClose / initializeAsFromCloseToOpen
                let opened =
                    open_copies(&self.env.node_id, meta.clone(), svc.path.clone(), svc.mapping(), "UNASSIGNED_EXPECTED")?;
                match meta.state {
                    IndexState::Close => opened.initialize_routing("INDEX_CLOSED", "UNASSIGNED_EXPECTED"),
                    IndexState::Open => opened.initialize_routing("INDEX_REOPENED", "UNASSIGNED_EXPECTED"),
                }
                Ok(opened)
            })();
            let opened = opened.map_err(|e| EsException::internal(format!("failed to assign the shards of [{}]: {e}", svc.name())))?;
            services.push(opened);
        }
        for svc in &services {
            let mut meta = svc.metadata.lock().unwrap();
            meta.version += 1;
            metas.iter_mut().find(|m| m.name == meta.name).expect("same indices").version = meta.version;
        }
        gateway.publish(&self.owned_with(&metas), &[]).map_err(publish_failed)?;
        for svc in &services {
            let meta = svc.metadata();
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())
                .map_err(|e| EsException::internal(format!("failed to record the metadata of [{}]: {e}", svc.name())))?;
        }
        if services.iter().any(|s| s.number_of_shards() > 1) {
            gateway.publish(&self.owned_with(&metas), &[]).map_err(publish_failed)?;
        }
        let mut map = self.indices.write().unwrap();
        for svc in services {
            map.insert(svc.name.clone(), Arc::new(svc));
        }
        Ok(())
    }

    /// Run the periodic index tasks until `stop` is called or the service
    /// is dropped.
    pub fn start_scheduler(self: &Arc<Self>) -> std::thread::JoinHandle<()> {
        let weak: Weak<IndicesService> = Arc::downgrade(self);
        // UpdateTimeSeriesRangeService.onMaster: once at once, then with a
        // fixed delay of the poll interval
        let mut next_range_update = Instant::now();
        // IndexingMemoryController's status checker, with a fixed delay of
        // its interval
        let memory = crate::indexing_memory::controller();
        let mut next_memory_check = Instant::now() + memory.interval();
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
                let hook = svc.replica_sync_hook.read().unwrap().clone();
                for idx in svc.all() {
                    for (shard, sync) in idx.tick(now) {
                        if let Some(hook) = &hook {
                            hook(&idx, shard, sync);
                        }
                    }
                }
                if now >= next_memory_check {
                    memory.run(&svc);
                    next_memory_check = Instant::now() + memory.interval();
                }
                if now >= next_range_update {
                    if let Err(e) = svc.update_time_series_ranges(crate::shard::now_millis()) {
                        eprintln!("failed to update tsdb data stream end times: {}", e.reason);
                    }
                    let interval = crate::time_series_provider::TIME_SERIES_POLL_INTERVAL_MS as u64;
                    next_range_update = Instant::now() + Duration::from_millis(interval);
                }
            })
            .expect("spawn scheduler")
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

/// Open the copies of an index this node holds, as their in-sync
/// allocations, under the metadata's primary terms; `priority` is the
/// RecoveryPriority their routing gives the primaries.
fn open_copies(
    node_id: &str,
    meta: IndexMetadata,
    path: PathBuf,
    mapping: Arc<Mapping>,
    priority: &'static str,
) -> Result<IndexService, BoxErr> {
    let uuid = meta.uuid().to_string();
    let in_sync: Vec<Option<String>> = (0..meta.number_of_shards() as i32)
        .map(|shard| meta.in_sync_allocations.get(&shard).and_then(|ids| ids.first()).cloned())
        .collect();
    if meta.state == IndexState::Open && in_sync.iter().any(Option::is_none) {
        // initializeAsRecovery: a primary that never started recovers an
        // empty store, once the reroute after recovery allocates it
        return open_copies_with_new_primaries(node_id, meta, path, mapping, priority, in_sync);
    }
    let mut allocation_ids = Vec::with_capacity(in_sync.len());
    for (shard, id) in in_sync.into_iter().enumerate() {
        allocation_ids.push(id.ok_or_else(|| format!("no in-sync copy of shard {shard}"))?);
    }
    if meta.state == IndexState::Close {
        let mut copies = Vec::with_capacity(allocation_ids.len());
        for (shard, allocation_id) in allocation_ids.iter().enumerate() {
            copies.push(ClosedShard::open(
                &path.join(shard.to_string()),
                &uuid,
                node_id,
                allocation_id,
                meta.primary_terms[shard],
                priority,
            )?);
        }
        return IndexService::new_closed(meta, path, mapping, copies);
    }
    let merge_after_recovery = merges_after_recovery(&meta);
    let engine_settings = index_engine_settings(&meta, &mapping).map_err(|e| format!("index [{}]: {}", meta.name, e.reason))?;
    let mut shards = Vec::with_capacity(allocation_ids.len());
    for (shard, allocation_id) in allocation_ids.iter().enumerate() {
        shards.push(IndexShard::open(
            &path.join(shard.to_string()),
            &uuid,
            node_id,
            allocation_id,
            meta.primary_terms[shard],
            mapping.clone(),
            engine_settings.clone(),
            merge_after_recovery,
            priority,
        )?);
    }
    IndexService::new(meta, path, mapping, shards)
}

/// NoShardAvailableActionException without a message: the failure of a
/// shard that has no active copy (a 503).
pub fn no_shard_available() -> EsException {
    let mut e = EsException::new("no_shard_available_action_exception", "", 503);
    e.null_reason = true;
    e
}

/// open_copies for an open index some of whose primaries never started:
/// the started ones open, the others stay unassigned (empty cells).
fn open_copies_with_new_primaries(
    node_id: &str,
    meta: IndexMetadata,
    path: PathBuf,
    mapping: Arc<Mapping>,
    priority: &'static str,
    in_sync: Vec<Option<String>>,
) -> Result<IndexService, BoxErr> {
    let uuid = meta.uuid().to_string();
    let merge_after_recovery = merges_after_recovery(&meta);
    let engine_settings = index_engine_settings(&meta, &mapping).map_err(|e| format!("index [{}]: {}", meta.name, e.reason))?;
    let mut cells = Vec::with_capacity(in_sync.len());
    let mut unassigned = Vec::new();
    for (shard, allocation_id) in in_sync.iter().enumerate() {
        match allocation_id {
            Some(allocation_id) => cells.push(ShardCell::new(IndexShard::open(
                &path.join(shard.to_string()),
                &uuid,
                node_id,
                allocation_id,
                meta.primary_terms[shard],
                mapping.clone(),
                engine_settings.clone(),
                merge_after_recovery,
                priority,
            )?)),
            None => {
                cells.push(ShardCell::empty());
                unassigned.push(shard as u32);
            }
        }
    }
    let svc = IndexService::build(meta, path, mapping, cells, Vec::new())?;
    svc.mark_recovered_primaries_unassigned(&unassigned);
    Ok(svc)
}

fn publish_failed(e: BoxErr) -> EsException {
    EsException::internal(format!("failed to publish the cluster state: {e}"))
}

impl IndicesService {
    /// The data node applying the published metadata of one of `services`:
    /// recorded with the index (its state file), then applied to it.
    /// ShardRouting.moveToUnassigned of every shard of an open index (to
    /// update its static settings): the data node removes each shard, its
    /// engine closed (the translog synced, nothing flushed) and its stats
    /// kept as a removed shard's.
    fn unassign_shards(&self, svc: &IndexService) -> Result<(), EsException> {
        let mut closing = Vec::new();
        for (id, cell) in svc.shards.iter().enumerate() {
            let mut guard = cell.shard.lock().unwrap();
            if let Some(shard) = guard.as_mut() {
                shard.engine.sync_translog().map_err(|e| svc.engine_error(id as u32, e))?;
                closing.extend(svc.closing_shard_stats(id, shard));
            }
            *guard = None;
            drop(guard);
            cell.refreshed.notify_all();
        }
        self.record_closed_copies(closing);
        Ok(())
    }

    fn record_and_apply(&self, services: &[Arc<IndexService>], meta: IndexMetadata) -> Result<(), EsException> {
        let svc = services.iter().find(|s| s.name() == meta.name).expect("an index of the request");
        let applied = (|| -> Result<(), BoxErr> {
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())?;
            svc.apply_settings(meta)
        })();
        applied.map_err(|e| EsException::internal(format!("failed to apply the settings update of [{}]: {e}", svc.name())))
    }
}

/// PostRecoveryMerger.maybeMergeAfterRecovery: copies of indices created
/// before UPGRADE_TO_LUCENE_10_0_0 do not merge after recovery (this node
/// always has a data role and holds primaries only).
fn merges_after_recovery(meta: &IndexMetadata) -> bool {
    meta.setting("index.version.created").and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v >= UPGRADE_TO_LUCENE_10_0_0)
}

/// Whether the index records if its mapping can keep unmapped fields
/// (IndexSettings.retainsUnmappedFields): created on or after
/// TRACKS_UNMAPPED_FIELD_RETENTION.
fn tracks_unmapped_field_retention(meta: &IndexMetadata) -> bool {
    meta.setting("index.version.created").and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v >= TRACKS_UNMAPPED_FIELD_RETENTION)
}

/// DocumentMapper.validate's walk of the field mappers (Mapping.validate:
/// FieldMapper.doValidate): a time series dimension inside a nested object
/// is refused, as is a geo context whose path is not a geo_point.
pub(crate) fn check_field_mappers(mapping: &Mapping) -> Result<(), EsException> {
    // Mapping.validate: the metadata mappers', then the fields'
    crate::time_series::validate_timestamp_field(mapping)?;
    // MappingLookup's checks of the field aliases, then
    // FieldAliasMapper.validate
    if let Some((error_type, message)) = mapping.field_alias_error(&|name| mapping.is_runtime_field(name)) {
        return Err(EsException::new(error_type, message, 400));
    }
    if let Some(message) = mapping.copy_to_error() {
        return Err(EsException::illegal_argument(message));
    }
    if let Some(message) = es_data::mapping::join::more_than_one_join_field(mapping) {
        return Err(EsException::illegal_argument(message));
    }
    if let Some(message) = mapping.dimension_in_nested() {
        return Err(EsException::illegal_argument(message));
    }
    match mapping.geo_context_reference_error() {
        Some(message) => Err(EsException::new("parse_exception", message, 400)),
        None => Ok(()),
    }
}

/// MappingLookup: the index's metadata field mappers come first among its
/// field mappers (after its object mappers), so an object or a field
/// mapped under a metadata field's name fails.
pub(crate) fn check_metadata_field_names(mapping: &Mapping, time_series: bool) -> Result<(), EsException> {
    let metadata = crate::time_series::metadata_fields(time_series);
    let objects = mapping.object_paths();
    let mpe = |m: String| EsException::new("mapper_parsing_exception", m, 400);
    if let Some(name) = metadata.iter().find(|n| objects.contains(n)) {
        return Err(mpe(format!("Field [{name}] is defined both as an object and a field")));
    }
    let is_field = |n: &str| matches!(mapping.root.properties.get(n), Some(es_data::mapping::Mapper::Leaf(_)));
    if let Some(name) = metadata.iter().find(|n| is_field(n)) {
        return Err(mpe(format!("Field [{name}] is defined more than once")));
    }
    Ok(())
}

/// An index's mapping update merged: its MappingLookup, then
/// DocumentMapper.validate with the index mode's checks (a time_series
/// index's IndexMode.validateMapping and routing paths).
fn check_merged_mapping(meta: &IndexMetadata, mapping: &Mapping) -> Result<(), EsException> {
    let partition = crate::routing::partition_size(meta).map_err(EsException::internal)?;
    check_join_compatibility(&meta.name, partition != 1, !meta_routing_paths(meta).is_empty(), mapping)?;
    crate::index_sort::validate_runtime_shadowing(&index_sort_specs(meta)?, mapping)?;
    let get = |k: &str| meta.setting(k).map(str::to_string);
    let time_series = crate::settings::settings_index_mode(&get) == crate::settings::IndexMode::TimeSeries;
    check_metadata_field_names(mapping, time_series)?;
    check_field_mappers(mapping)?;
    check_partitioned_mapping(&meta.name, partition, mapping)?;
    let index_mode = crate::settings::settings_index_mode(&get);
    if index_mode.is_strict_columnar() {
        check_columnar_mapping(index_mode.name(), mapping)?;
    }
    if !time_series {
        return Ok(());
    }
    check_runtime_shadowing(mapping)?;
    crate::time_series::validate_mapping(mapping, get(crate::time_series::INDEX_TIME_SERIES_TEMPORALITY_FIELD).as_deref())?;
    crate::time_series::validate_routing_paths(mapping, &meta_routing_paths(meta))
}

/// ParentJoinFieldMapper.checkIndexCompatibility, as its type parser runs:
/// no join field in a partitioned index, nor in one with a routing path
/// (an IllegalStateException MapperService wraps).
fn check_join_compatibility(index: &str, partitioned: bool, routing_path: bool, mapping: &Mapping) -> Result<(), EsException> {
    let join = mapping.root.properties.values().find_map(|m| match m {
        es_data::mapping::Mapper::Leaf(f) if matches!(f.kind, es_data::mapping::LeafKind::Join(_)) => Some(f.full_path.as_str()),
        _ => None,
    });
    let (Some(field), true) = (join, partitioned || routing_path) else {
        return Ok(());
    };
    let message = match partitioned {
        true => format!("cannot create join field [{field}] for the partitioned index [{index}]"),
        false => format!("cannot create join field [{field}] for the index [{index}] with routing_path"),
    };
    Err(mapping_exception(es_data::mapping::MappingError {
        cause_type: "illegal_state_exception",
        ..es_data::mapping::MappingError::parse(format!("Failed to parse mapping: {message}"))
    }))
}

/// IndexMetadata.Builder.build: a partition size other than 1 must stay
/// below the routing shards.
pub(crate) fn check_partition_size(index: &str, partition: i32, routing_num_shards: i32) -> Result<(), EsException> {
    if partition != 1 && partition >= routing_num_shards {
        return Err(EsException::illegal_argument(format!(
            "routing partition size [{partition}] should be a positive number less than the number of routing shards \
             [{routing_num_shards}] for [{index}]"
        )));
    }
    Ok(())
}

/// DocumentMapper.validate: a partitioned index's mapping requires
/// _routing.
pub(crate) fn check_partitioned_mapping(index: &str, partition: i32, mapping: &Mapping) -> Result<(), EsException> {
    if partition != 1 && !mapping.routing_required() {
        return Err(EsException::illegal_argument(format!(
            "mapping type [_doc] must have routing required for partitioned index [{index}]"
        )));
    }
    Ok(())
}

/// IndexMetadata.getRoutingPaths: index.routing_path as a list.
/// IndexRouting.create: a time_series index with index.dimensions created
/// on or after TSID_CREATED_DURING_ROUTING builds its tsid while routing
/// (ForIndexDimensions): the dimensions and the index version.
pub(crate) fn meta_tsid_dimensions(meta: &IndexMetadata) -> Option<(Vec<String>, i32)> {
    if !meta.setting(crate::settings::INDEX_MODE).is_some_and(|m| m.eq_ignore_ascii_case("time_series")) {
        return None;
    }
    let dimensions = match meta.settings.get(crate::settings::INDEX_DIMENSIONS) {
        Some(SettingValue::List(l)) => l.clone(),
        Some(SettingValue::Str(s)) => crate::time_series::routing_paths(Some(&SettingRaw::Str(s.clone()))),
        None => Vec::new(),
    };
    let created: i32 = meta.setting("index.version.created").and_then(|v| v.parse().ok()).unwrap_or(0);
    (!dimensions.is_empty() && created >= es_data::tsid::TSID_CREATED_DURING_ROUTING).then_some((dimensions, created))
}

pub(crate) fn meta_routing_paths(meta: &IndexMetadata) -> Vec<String> {
    match meta.settings.get(crate::settings::INDEX_ROUTING_PATH) {
        Some(SettingValue::List(l)) => l.clone(),
        Some(SettingValue::Str(s)) => crate::time_series::routing_paths(Some(&SettingRaw::Str(s.clone()))),
        None => Vec::new(),
    }
}

/// The index mode of an index's settings, with the settings its mapping
/// checks read.
pub(crate) struct ModeContext {
    pub mode: crate::settings::IndexMode,
    /// index.time_series.temporality_field
    pub temporality: Option<String>,
    /// index.routing_path
    pub routing_paths: Vec<String>,
    /// what a strictly columnar index mode changes in the mappers
    pub columnar: Option<es_data::mapping::ColumnarDefaults>,
    /// IndexMode.isVectorDb: what the vectordb modes change in the mappers
    pub vectordb: bool,
}

impl ModeContext {
    pub(crate) fn of(settings: &crate::settings::CreateIndexSettings) -> ModeContext {
        let given = |k: &str| settings.mode_settings.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let get = |k: &str| match k {
            crate::settings::INDEX_MODE => settings.mode.clone(),
            _ => given(k).and_then(SettingRaw::as_text),
        };
        ModeContext {
            mode: crate::settings::settings_index_mode(&get),
            temporality: get(crate::time_series::INDEX_TIME_SERIES_TEMPORALITY_FIELD),
            routing_paths: crate::time_series::routing_paths(given(crate::settings::INDEX_ROUTING_PATH)),
            // the settings were validated with the index's (validate_create_settings)
            columnar: crate::settings::columnar_defaults(&get).ok().flatten(),
            vectordb: crate::settings::is_vectordb(&get),
        }
    }

    pub(crate) fn time_series(&self) -> bool {
        self.mode == crate::settings::IndexMode::TimeSeries
    }
}

/// A mapping merged into an index of these settings (one being created,
/// or a template's throwaway index): the _source mapper as built for the
/// index (a parse failure), then DocumentMapper.validate with the index
/// mode's checks (IndexMode.validateMapping, the routing paths).
pub(crate) fn check_new_mapping(
    mode: &ModeContext,
    source_mode: es_data::mapping::SourceMode,
    mapping: &Mapping,
) -> Result<(), EsException> {
    crate::time_series::check_source_params(mapping.metadata.source.as_ref(), mode.mode, source_mode)?;
    check_metadata_field_names(mapping, mode.time_series())?;
    check_field_mappers(mapping)?;
    if let Some(c) = mode.columnar {
        check_columnar_mapping(c.mode_name, mapping)?;
    }
    if mode.time_series() {
        check_runtime_shadowing(mapping)?;
        crate::time_series::validate_mapping(mapping, mode.temporality.as_deref())?;
        crate::time_series::validate_routing_paths(mapping, &mode.routing_paths)?;
    }
    Ok(())
}

/// MappingLookup.validateDoesNotShadow in a time_series index: no runtime
/// field may shadow a dimension or a metric.
fn check_runtime_shadowing(mapping: &Mapping) -> Result<(), EsException> {
    match mapping.runtime_shadowing() {
        Some(message) => Err(EsException::new("mapper_parsing_exception", message, 400)),
        None => Ok(()),
    }
}

/// The strictly columnar modes' IndexMode.validateMapping after the runtime
/// fields (refused as the mapping builds): every field's _source rebuilt
/// from its doc values.
fn check_columnar_mapping(mode_name: &str, mapping: &Mapping) -> Result<(), EsException> {
    match mapping.first_field_not_reconstructable() {
        Some(field) => Err(EsException::illegal_argument(format!(
            "field [{field}] cannot reconstruct _source from doc values; every field must be reconstructable from doc values in index using [{mode_name}] index mode"
        ))),
        None => Ok(()),
    }
}

/// A mapping whose synthetic _source this node cannot write or rebuild yet
/// is refused.
fn check_synthetic_mapping(mapping: &Mapping) -> Result<(), EsException> {
    if let Some(reason) = es_data::synthetic::unsupported_reason(mapping) {
        return Err(EsException::not_supported(reason));
    }
    Ok(())
}

/// The data nodes an index may auto-expand to (AutoExpandReplicas
/// .getDesiredNumberOfReplicas): this node, which holds every role,
/// unless the index's allocation filters exclude it
/// (FilterAllocationDecider.shouldAutoExpandToNode).
fn matching_data_nodes(meta: &IndexMetadata, node: &crate::allocation_filters::NodeView) -> i32 {
    match crate::allocation_filters::index_filter_refusal(&meta.settings, node) {
        None => 1,
        Some(_) => 0,
    }
}

/// AllocationService.adaptAutoExpandReplicas for one open (or verified
/// closed) index: replicas set to the desired number when they differ,
/// through ProjectMetadata.Builder.updateNumberOfReplicas and a settings
/// version bump (two metadata puts). Whether they changed.
pub(crate) fn adapt_auto_expand_replicas(meta: &mut IndexMetadata, node: &crate::allocation_filters::NodeView) -> bool {
    if meta.state != IndexState::Open && meta.setting(VERIFIED_BEFORE_CLOSE) != Some("true") {
        return false;
    }
    let Some(Ok(Some(ae))) = meta.setting(crate::settings::INDEX_AUTO_EXPAND_REPLICAS).map(crate::settings::parse_auto_expand_replicas)
    else {
        return false;
    };
    let desired = ae.desired_replicas(matching_data_nodes(meta, node));
    if desired == meta.number_of_replicas() as i32 {
        return false;
    }
    meta.settings.insert(INDEX_NUMBER_OF_REPLICAS.to_string(), SettingValue::Str(desired.to_string()));
    meta.version += 2;
    meta.settings_version += 1;
    true
}

/// The index sort an index's settings give (they validated when it was
/// created).
fn index_sort_specs(meta: &IndexMetadata) -> Result<Vec<crate::index_sort::SortSpec>, EsException> {
    use crate::index_sort::RawSetting;
    crate::index_sort::sort_specs(&|k| {
        meta.settings.get(k).map(|v| match v {
            SettingValue::Str(s) => RawSetting::Str(s),
            SettingValue::List(l) => RawSetting::List(l),
        })
    })
}

/// The engine settings of a sorted (or unsorted) index's shards: the
/// writer sorts, with the parent field InternalEngine gives indices
/// created on or after INDEX_SORTING_ON_NESTED.
fn sorted_engine_settings(index_sort: Vec<core_codec_lucene::index_sort::SortField>) -> EngineSettings {
    let parent_field = (!index_sort.is_empty()).then(|| crate::index_sort::ROOT_DOC_FIELD_NAME.to_string());
    EngineSettings { index_sort, parent_field, ..EngineSettings::default() }
}

/// The engine settings of an existing index's shards.
fn index_engine_settings(meta: &IndexMetadata, mapping: &Mapping) -> Result<EngineSettings, EsException> {
    let specs = index_sort_specs(meta)?;
    let mut settings = sorted_engine_settings(crate::index_sort::build_index_sort(&specs, mapping, &meta.name, false)?);
    settings.codec = crate::settings::codec_options(&|k| meta.setting(k).map(str::to_string))?;
    settings.apply_translog(&crate::translog_settings::translog_settings(&|k| meta.setting(k).map(str::to_string))?);
    settings.auto_throttle = crate::merge_scheduler::auto_throttle(&|k| meta.setting(k).map(str::to_string));
    Ok(settings)
}

/// DocumentMapper.validate of a merged mapping against the index's sort.
fn check_sort_mapping(meta: &IndexMetadata, mapping: &Mapping) -> Result<(), EsException> {
    let specs = index_sort_specs(meta)?;
    crate::index_sort::validate_sort_mapping(&specs, mapping)
}

/// The mapping an index was created with (empty when it has none).
fn load_mapping(meta: &IndexMetadata) -> Result<Mapping, BoxErr> {
    build_mapping(meta).map_err(|(e, part)| format!("index [{}] {part}: {}", meta.name, e.reason).into())
}

/// The index mode's provided settings for an index created outside a data
/// stream (index_templates::creation_index_mode_defaults), of which the
/// forced `index.mapping.exclude_source_vectors` only: the vectordb modes'
/// preload, intra-merge parallelism and auto-throttle defaults are not
/// added (DIVERGENCES D-0087).
fn index_mode_defaults(
    template_mode: Option<&str>,
    combined: &BTreeMap<String, SettingRaw>,
) -> Result<Vec<(String, SettingRaw)>, EsException> {
    let mut defaults = crate::index_templates::creation_index_mode_defaults(template_mode, combined)?;
    defaults.retain(|(k, _)| k == crate::settings::INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS);
    Ok(defaults)
}

/// IndicesService.createIndexService + MapperService.merge(metadata,
/// MAPPING_RECOVERY): the index's analyzers built from its settings, then
/// its mapping parsed with them and the settings the mappers read (a
/// failure with the part that failed: analysis, settings or mapping).
pub(crate) fn build_mapping(meta: &IndexMetadata) -> Result<Mapping, (EsException, &'static str)> {
    let v: Value = match &meta.mapping {
        Some(bytes) => serde_json::from_slice(bytes).map_err(|e| (EsException::internal(e.to_string()), "mapping"))?,
        None => serde_json::json!({}),
    };
    // newIndexService: the directory factory first
    crate::store_type::check_directory_factory(meta.setting(crate::store_type::INDEX_STORE_TYPE)).map_err(|e| (e, "settings"))?;
    let analysis = crate::settings::index_analyzers(&meta.settings, &meta.name)
        .map_err(|e| (e, "analysis"))?;
    let columnar = crate::settings::columnar_defaults(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    let vectordb = crate::settings::is_vectordb(&|k| meta.setting(k).map(str::to_string));
    let mut mapping = Mapping::parse_in_mode(&v, &analysis, columnar, vectordb)
        .map_err(|e| (mapping_exception(e), "mapping"))?;
    mapping.source = crate::settings::source_config(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.doc_values_skipper = crate::settings::doc_values_skipper(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.seq_no_doc_values_only = crate::settings::seq_no_doc_values_only(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.seq_no_disabled = crate::settings::sequence_numbers_disabled(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.slice_enabled = crate::settings::slice_enabled(&|k| meta.setting(k).map(str::to_string));
    mapping.time_series =
        time_series_settings(&meta.name, &|k| meta.setting(k).map(str::to_string), meta_routing_paths(meta), meta_tsid_dimensions(meta))
            .map_err(|e| (e, "settings"))?;
    mapping.field_limits = crate::settings::field_limits(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.dynamic_strings = crate::settings::dynamic_strings(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    mapping.param_defaults = crate::settings::param_defaults(&|k| meta.setting(k).map(str::to_string))
        .map_err(|e| (e, "settings"))?;
    let sort = index_sort_specs(meta).map_err(|e| (e, "settings"))?;
    mapping.mode = crate::settings::mode_defaults(&|k| meta.setting(k).map(str::to_string), &sort)
        .map_err(|e| (e, "settings"))?;
    mapping.apply_index_defaults();
    Ok(mapping)
}

/// The time_series settings documents of the index `name` are parsed with
/// (TimestampBounds, IndexSettings.useTimeSeriesSyntheticId, the routing
/// paths, the dimensions of a tsid built while routing); None outside that
/// mode.
fn time_series_settings(
    name: &str,
    get: &dyn Fn(&str) -> Option<String>,
    routing_paths: Vec<String>,
    tsid_dimensions: Option<(Vec<String>, i32)>,
) -> Result<Option<TimeSeriesSettings>, EsException> {
    if crate::settings::settings_index_mode(get) != crate::settings::IndexMode::TimeSeries {
        return Ok(None);
    }
    Ok(Some(TimeSeriesSettings {
        index: name.to_string(),
        start_ms: crate::time_series::date_setting(crate::time_series::INDEX_TIME_SERIES_START_TIME, get)?,
        end_ms: crate::time_series::date_setting(crate::time_series::INDEX_TIME_SERIES_END_TIME, get)?,
        synthetic_id: crate::settings::synthetic_id(get)?.is_some(),
        routing_paths,
        tsid_dimensions,
    }))
}

/// MetadataDeleteIndexService.deleteIndices: each deleted index a data
/// stream holds (never its write index, refused before) taken out of it
/// (DataStream.removeBackingIndex or removeFailureStoreIndex, one
/// generation each); the project's data stream custom after that, or None
/// when no deleted index belongs to a data stream.
fn data_streams_without_indices(
    gateway: &GatewayState,
    custom: Option<&es_codec::smile::SmileValue>,
    names: &[String],
) -> Result<Option<es_codec::smile::SmileValue>, EsException> {
    let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
    let mut custom = custom.cloned();
    let mut changed = false;
    for name in names {
        for ds in &streams.streams {
            let failure_store = ds.failure_indices.contains(name);
            if !failure_store && !ds.indices.contains(name) {
                continue;
            }
            let Some(stored) = custom.as_ref().and_then(|c| c.get(crate::data_streams::DATA_STREAM_CUSTOM)).and_then(|m| m.get(&ds.name))
            else {
                return Err(EsException::internal(format!("data stream [{}] is not in the project", ds.name)));
            };
            let updated = crate::data_streams::without_index(stored, name, failure_store);
            custom = Some(crate::data_streams::with_data_stream(custom.as_ref(), &ds.name, updated));
            changed = true;
        }
    }
    Ok(if changed { custom } else { None })
}

/// MapperService.merge(MAPPING_UPDATE) of a mapping update into an
/// index's mapping, as MetadataMappingService.PutMappingExecutor applies
/// it: the merged mapping and the index metadata that records it (its
/// mapping version incremented), None when the update leaves the mapping
/// source as it was (unless `force`: the metadata records it all the same).
fn merge_mapping_update(svc: &IndexService, body: &Value, force: bool) -> Result<Option<(Mapping, IndexMetadata)>, EsException> {
    let meta = svc.metadata();
    // MapperService.merge(MAPPING_UPDATE): the update parsed with
    // the index's analyzers
    let (incoming, build_failure) =
        Mapping::parse_put_builders_into(body, &svc.mapping().analysis, Some(&svc.mapping()))
            .map_err(mapping_exception)?;
    es_data::mapping::dynamic_template::warn_duplicate_dynamic_templates(body, &format!("index [{}]", meta.name));
    // ParseFieldLimits.parseFieldLimits(MAPPING_UPDATE): the update's
    // names within the index's field name length limit
    incoming.check_field_name_lengths(&svc.mapping().field_limits).map_err(mapping_exception)?;
    let incoming = &incoming;
    // IdFieldMapper.PARSER: a time_series index's _id is not configurable
    if svc.mapping().time_series.is_some() && incoming.metadata.id_mode.is_some() {
        return Err(mapping_exception(es_data::mapping::MappingError::parse(
            "Failed to parse mapping: _id is not configurable if index mode is time_series",
        )));
    }
    // the update's _source mapper as built for the index
    let index_mode = crate::settings::settings_index_mode(&|k| meta.setting(k).map(str::to_string));
    crate::time_series::check_source_params(incoming.metadata.source.as_ref(), index_mode, svc.mapping().source.mode)?;
    // the update's mappers as the index's settings build them
    let mut update = incoming.clone();
    update.take_index_settings(&svc.mapping());
    update.apply_index_defaults();
    let mut merged = match meta.mapping {
        Some(_) => svc.mapping().merge_update(&update),
        None => Mapping::first_update(&update),
    }
    .map_err(merge_exception)?;
    // buildMapping: the merged builders build
    if let Some(e) = build_failure {
        return Err(mapping_exception(e));
    }
    merged.take_index_settings(&svc.mapping());
    // the merged builders build with the index (the update parses
    // with the index's metadata mappers: DateFieldMapper.Builder
    // .build's data stream @timestamp rule sees the merged value)
    merged.apply_index_defaults();
    check_merged_mapping(&meta, &merged)?;
    check_synthetic_mapping(&merged)?;
    check_sort_mapping(&meta, &merged)?;
    let source = mapping_source_bytes(&merged);
    if !force && meta.mapping.as_deref() == Some(source.as_slice()) {
        return Ok(None);
    }
    let dimensions = dimensions_update(&meta, &mut merged)?;
    let meta = mapping_updated(meta, source, &merged, dimensions);
    Ok(Some((merged, meta)))
}

/// TransportDataStreamsStatsAction.getMaxTimestamp: PointValues.getMaxPackedValue
/// over the leaves decoded as a LongPoint, else
/// DocValuesSkipper.globalMaxValue (Long.MAX_VALUE when a leaf holding the
/// field has no skipper, Long.MIN_VALUE when none holds it) floored at 0.
fn max_timestamp(reader: &core_codec_lucene::reader::IndexReader) -> Result<i64, BoxErr> {
    const FIELD: &str = "@timestamp";
    let mut max_packed: Option<Vec<u8>> = None;
    for leaf in &reader.leaves {
        if let Some((_, max)) = leaf.seg.point_bounds(FIELD)? {
            if max_packed.as_ref().is_none_or(|m| max > *m) {
                max_packed = Some(max);
            }
        }
    }
    if let Some(packed) = max_packed {
        // LongPoint.decodeDimension: big-endian with the sign bit flipped
        let bytes: [u8; 8] = packed.get(..8).and_then(|b| b.try_into().ok()).ok_or("a @timestamp point is not a long")?;
        return Ok((u64::from_be_bytes(bytes) ^ (1 << 63)) as i64);
    }
    let mut max = i64::MIN;
    for leaf in &reader.leaves {
        if leaf.seg.field(FIELD).is_none() {
            continue;
        }
        match leaf.seg.dv_skipper(FIELD)? {
            Some(skipper) => max = max.max(skipper.max_value),
            None => {
                max = i64::MAX;
                break;
            }
        }
    }
    Ok(max.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_filters(_: &IndexMetadata, _: &str, _: &[u8]) -> Result<(), EsException> {
        unreachable!("no alias filters here")
    }
    fn same_name(n: &str) -> Result<String, EsException> {
        Ok(n.to_string())
    }
    use es_codec::translog_ops::UNSET_AUTO_GENERATED_TIMESTAMP;

    use crate::engine::{IndexOp, OpType};
    use es_codec::cluster_state::{self, CommitData, DocKind};

    /// (current term, accepted version, coordination term, metadata
    /// version, global JSON, index docs by uuid) of the persisted state.
    fn persisted(data: &Path) -> (CommitData, serde_json::Value, BTreeMap<String, Vec<u8>>, usize) {
        let state = cluster_state::load(&data.join("_state")).unwrap().unwrap();
        let commit = CommitData::from_user_data(&state.user_data).unwrap();
        let mut global = None;
        let mut indices = BTreeMap::new();
        let mut mappings = 0;
        for d in state.docs {
            match d.kind {
                DocKind::Global => global = Some(es_codec::smile::decode(&d.smile).unwrap()),
                DocKind::Mapping => mappings += 1,
                DocKind::Index => {
                    indices.insert(d.key, d.smile);
                }
            }
        }
        (commit, global.unwrap(), indices, mappings)
    }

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
    fn a_columnar_index_finds_documents_by_id_in_its_readers() {
        let data = std::env::temp_dir().join(format!("cz-indices-col-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "c1".into(),
            provided_name: None,
            settings: BTreeMap::from([
                ("refresh_interval".into(), SettingRaw::Str("-1".into())),
                ("index.mode".into(), SettingRaw::Str("columnar".into())),
            ]),
            mapping: Some(serde_json::json!({"properties": {"k": {"type": "keyword"}}})),
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let op = |id: &'static str, source: &'static [u8]| {
            WriteOp::Index(IndexOp {
                id: Some(id),
                source,
                routing: None,
                op_type: OpType::Index,
                if_seq_no: None,
                auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
                templates: None,
                version: crate::version_type::MATCH_ANY,
                version_type: crate::version_type::VersionType::Internal,
            })
        };
        svc.write(&idx, 0, &[op("a", br#"{"k":"x"}"#), op("b", br#"{"k":"y"}"#)]).unwrap();
        idx.refresh().unwrap();
        // _id lives in binary doc values only: the reader side get (and the
        // term vectors' get) finds the document through them
        let mut shard = idx.shard(0).unwrap();
        let got = shard.engine.get_from_searcher("b").unwrap().unwrap();
        assert_eq!((got.seq_no, got.source.as_slice()), (1, &br#"{"k":"y"}"#[..]));
        assert!(shard.engine.get_for_term_vectors("a", false).unwrap().is_some());
        assert!(shard.engine.get_from_searcher("z").unwrap().is_none());
        drop(shard);
        drop(idx);
        drop(svc);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn indices_persist_and_reopen() {
        let data = std::env::temp_dir().join(format!("cz-indices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let node_id = svc.node_id().to_string();
        assert!(data.join("_state").join("node-0.st").exists());
        assert!(data.join("_state").join("manifest-0.st").exists());
        // bootstrapped and elected: term 1, one published version
        let (commit, global, indices, _) = persisted(&data);
        assert_eq!((commit.current_term, commit.last_accepted_version), (1, 1));
        assert_eq!(commit.node_id, node_id);
        assert!(commit.cluster_uuid_committed && commit.cluster_uuid == svc.cluster_uuid());
        let md = &global["meta-data"];
        assert_eq!(md["cluster_coordination"]["term"], 1);
        assert_eq!(md["cluster_coordination"]["last_committed_config"], serde_json::json!([node_id]));
        assert_eq!(md["version"], 1);
        assert!(indices.is_empty());
        let req = CreateIndexRequest {
            name: "t1".into(),
            provided_name: None,
            settings: BTreeMap::from([("refresh_interval".into(), SettingRaw::Str("-1".into()))]),
            mapping: Some(serde_json::json!({"properties": {"k": {"type": "keyword"}}})),
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let e = svc.create_index(&req, &no_filters, &same_name).unwrap_err();
        assert_eq!(e.reason, format!("index [t1/{}] already exists", idx.uuid()));
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.primary_terms.clone()), (4, vec![1]));
        assert_eq!(meta.mapping.as_deref(), Some(&br#"{"_doc":{"properties":{"k":{"type":"keyword"}}}}"#[..]));
        let path = data.join("indices").join(idx.uuid());
        assert!(path.join("_state").join("state-1.st").exists());
        // published twice: created, then started in sync
        let (commit, _, indices, mappings) = persisted(&data);
        assert_eq!(commit.last_accepted_version, 3);
        assert_eq!(indices.get(idx.uuid()), Some(&meta.to_gateway_smile()));
        assert_eq!(mappings, 1);
        let op = IndexOp {
            id: Some("1"),
            source: br#"{"k":"v"}"#,
            routing: None,
            op_type: OpType::Create,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
            templates: None,
            version: crate::version_type::MATCH_ANY,
            version_type: crate::version_type::VersionType::Internal,
        };
        let r = svc.write(&idx, 0, &[WriteOp::Index(op)]).unwrap();
        assert_eq!(r[0].as_ref().unwrap().seq_no, 0);
        // refresh_interval -1: nothing refreshes until asked
        assert_eq!(idx.shard(0).unwrap().engine.external_refreshed_checkpoint(), -1);
        idx.refresh().unwrap();
        assert!(!idx.wait_for_refresh(0, 0).unwrap());
        // a new field: the mapping update is published before the document
        // is indexed, once per update
        let dynamic = |id: &'static str, source: &'static [u8]| {
            WriteOp::Index(IndexOp {
                id: Some(id),
                source,
                routing: None,
                op_type: OpType::Index,
                if_seq_no: None,
                auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
                templates: None,
                version: crate::version_type::MATCH_ANY,
                version_type: crate::version_type::VersionType::Internal,
            })
        };
        let r = svc.write(&idx, 0, &[dynamic("2", br#"{"k":"v","n":5}"#), dynamic("3", br#"{"n":6}"#)]).unwrap();
        assert_eq!(r.iter().map(|r| r.as_ref().unwrap().seq_no).collect::<Vec<_>>(), [1, 2]);
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.mapping_version), (5, 2));
        assert_eq!(
            meta.mapping.as_deref(),
            Some(&br#"{"_doc":{"properties":{"k":{"type":"keyword"},"n":{"type":"long"}}}}"#[..])
        );
        assert!(path.join("_state").join("state-2.st").exists() && !path.join("_state").join("state-1.st").exists());
        let (commit, _, indices, _) = persisted(&data);
        assert_eq!(commit.last_accepted_version, 4);
        assert_eq!(indices.get(idx.uuid()), Some(&meta.to_gateway_smile()));
        // a mapping that can keep unmapped fields records it at creation
        let req = CreateIndexRequest {
            name: "t2".into(),
            provided_name: None,
            settings: BTreeMap::new(),
            mapping: Some(serde_json::json!({"properties": {"o": {"type": "object", "enabled": false}}})),
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let t2 = svc.create_index(&req, &no_filters, &same_name).unwrap();
        assert_eq!(t2.metadata().setting(RETAINS_UNMAPPED_FIELDS), Some("true"));
        drop(t2);
        svc.delete_index("t2").unwrap();
        let uuid = idx.uuid().to_string();
        drop(idx);
        drop(svc);

        let svc = IndicesService::open(&data).unwrap();
        assert_eq!(svc.node_id(), node_id);
        let idx = svc.get("t1").unwrap();
        assert_eq!(idx.uuid(), uuid);
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.primary_terms.clone()), (6, vec![2]));
        assert!(path.join("_state").join("state-3.st").exists() && !path.join("_state").join("state-2.st").exists());
        assert_eq!(idx.shard(0).unwrap().engine.max_seq_no(), 2);
        // the next term, published with the reopened primary
        let (commit, global, indices, _) = persisted(&data);
        assert_eq!((commit.current_term, commit.last_accepted_version), (2, 8));
        assert_eq!(global["meta-data"]["cluster_coordination"]["term"], 2);
        assert_eq!(indices.get(&uuid), Some(&meta.to_gateway_smile()));
        drop(idx);
        svc.delete_index("t1").unwrap();
        assert!(!path.exists());
        assert_eq!(svc.delete_index("t1").unwrap_err().status, 404);
        let (_, global, indices, mappings) = persisted(&data);
        assert!(indices.is_empty() && mappings == 0);
        let tombstones = &global["meta-data"]["projects"][0]["index-graveyard"]["tombstones"];
        // t2's tombstone, then t1's
        assert_eq!(tombstones[1]["index"], serde_json::json!({"index_name": "t1", "index_uuid": uuid}));
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn explicit_routing_shards_become_routing_num_shards() {
        let data = std::env::temp_dir().join(format!("cz-routing-shards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "r".into(),
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("5".into())),
                ("number_of_routing_shards".into(), SettingRaw::Str("10".into())),
            ]),
            ..Default::default()
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let meta = idx.metadata();
        // MetadataCreateIndexService keeps the value as routing_num_shards,
        // not as an index setting
        assert_eq!(meta.routing_num_shards, 10);
        assert!(!meta.settings.contains_key("index.number_of_routing_shards"));
        drop(idx);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn composable_templates_apply_at_creation() {
        use crate::index_templates::ComposableIndexTemplate;
        use crate::templates::Template;
        let data = std::env::temp_dir().join(format!("cz-template-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let settings = BTreeMap::from([
            ("index.number_of_shards".to_string(), Some(SettingValue::Str("2".into()))),
            ("index.refresh_interval".to_string(), Some(SettingValue::Str("5s".into()))),
            ("index.number_of_replicas".to_string(), None),
        ]);
        let template = ComposableIndexTemplate {
            index_patterns: vec!["t-*".into()],
            template: Some(Template {
                settings: Some(settings.clone()),
                mappings: Some(br#"{"_doc":{"properties":{"k":{"type":"keyword"},"o":{"properties":{"x":{"type":"long"}}}}}}"#.to_vec()),
                mappings_compressed: None,
                aliases: Some(vec![
                    ("t-alias".into(), AliasMetadata { search_routing: Some("s".into()), ..Default::default() }),
                    ("t-shared".into(), AliasMetadata { index_routing: Some("tpl".into()), ..Default::default() }),
                ]),
                lifecycle: None,
                data_stream_options: Default::default(),
            }),
            ..Default::default()
        };
        svc.put_index_template("t", true, template, Some(&settings), &no_filters, &same_name).unwrap();
        // the request's settings over the template's (whose null is dropped),
        // the mappings merged, the request's alias over the template's
        let req = CreateIndexRequest {
            name: "t-1".into(),
            settings: BTreeMap::from([("number_of_replicas".into(), SettingRaw::Str("0".into()))]),
            mapping: Some(serde_json::json!({"properties": {"o": {"properties": {"y": {"type": "keyword"}}}}})),
            aliases: vec![("t-shared".into(), AliasMetadata { index_routing: Some("req".into()), ..Default::default() })],
            ..Default::default()
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let meta = idx.metadata();
        assert_eq!(meta.setting("index.number_of_shards"), Some("2"));
        assert_eq!(meta.setting("index.number_of_replicas"), Some("0"));
        assert_eq!(meta.setting("index.refresh_interval"), Some("5s"));
        let mapping: Value = serde_json::from_slice(meta.mapping.as_deref().unwrap()).unwrap();
        assert_eq!(
            mapping["_doc"]["properties"]["o"]["properties"],
            serde_json::json!({"x": {"type": "long"}, "y": {"type": "keyword"}})
        );
        assert_eq!(meta.aliases["t-shared"].index_routing.as_deref(), Some("req"));
        assert_eq!(meta.aliases["t-alias"].search_routing.as_deref(), Some("s"));
        drop(idx);
        // the template's routing shards are checked against the request's shards
        let e = svc
            .create_index(
                &CreateIndexRequest {
                    name: "t-2".into(),
                    settings: BTreeMap::from([("number_of_routing_shards".into(), SettingRaw::Str("3".into()))]),
                    ..Default::default()
                },
                &no_filters,
                &same_name,
            )
            .unwrap_err();
        assert_eq!(e.reason, "the number of source shards [2] must be a factor of [3]");
        // more copies to wait for than the template's replicas give
        let e = svc
            .create_index(&CreateIndexRequest { name: "t-3".into(), wait_for_active_shards: Some(3), ..Default::default() }, &no_filters, &same_name)
            .unwrap_err();
        assert_eq!(e.reason, "invalid wait_for_active_shards[3]: cannot be greater than number of shard copies [2]");
        // auto-create sees the template that matches
        let seen = std::cell::RefCell::new(None);
        svc.auto_create_index(&CreateIndexRequest { name: "t-4".into(), ..Default::default() }, &no_filters, &same_name, &|t| {
            *seen.borrow_mut() = t.map(|(n, _)| n.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen.borrow().as_deref(), Some("t"));
        // a data stream template (put by Elasticsearch: this node refuses to
        // put one) creates data streams only
        let ds = ComposableIndexTemplate {
            index_patterns: vec!["ds-*".into()],
            data_stream: Some(Default::default()),
            created_date_millis: Some(1),
            modified_date_millis: Some(1),
            ..Default::default()
        };
        svc.gateway.lock().unwrap().put_template_entry(crate::templates::INDEX_TEMPLATE_CUSTOM, "ds", ds.to_gateway()).unwrap();
        let e = svc.create_index(&CreateIndexRequest { name: "ds-1".into(), ..Default::default() }, &no_filters, &same_name).unwrap_err();
        assert_eq!(
            e.reason,
            "cannot create index with name [ds-1], because it matches with template [ds] that creates data streams only, use create data stream api instead"
        );
        assert!(svc.get("ds-1").is_none());
        // auto-create makes a data stream of the name as requested when its
        // template has a data stream template, an index otherwise
        let refuse = |_: Option<(&str, &ComposableIndexTemplate)>| Err(EsException::illegal_argument("refused"));
        let e = svc.auto_create("ds-2", &CreateIndexRequest { name: "ds-2".into(), ..Default::default() }, &no_filters, &same_name, &refuse);
        assert_eq!(e.unwrap_err().reason, "refused");
        let made = svc
            .auto_create("ds-2", &CreateIndexRequest { name: "ds-2".into(), ..Default::default() }, &no_filters, &same_name, &|t| {
                assert_eq!(t.map(|(n, _)| n), Some("ds"));
                Ok(())
            })
            .unwrap();
        assert_eq!(made, crate::data_streams::AutoCreated::DataStream);
        let streams = svc.gateway.lock().unwrap().data_streams().unwrap();
        assert_eq!(streams.streams.len(), 1);
        assert_eq!(streams.streams[0].name, "ds-2");
        let backing = &streams.streams[0].indices[0];
        assert!(backing.starts_with(".ds-ds-2-") && backing.ends_with("-000001"), "{backing}");
        assert!(svc.get(backing).is_some());
        let made = svc
            .auto_create("t-5", &CreateIndexRequest { name: "t-5".into(), ..Default::default() }, &no_filters, &same_name, &|_| Ok(()))
            .unwrap();
        assert_eq!(made, crate::data_streams::AutoCreated::Index);
        assert!(svc.get("t-5").is_some());
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn multi_shard_indices_route_persist_and_reopen() {
        let data = std::env::temp_dir().join(format!("cz-shards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "s3".into(),
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("3".into())),
                ("number_of_replicas".into(), SettingRaw::Str("0".into())),
            ]),
            ..Default::default()
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        assert_eq!(idx.number_of_shards(), 3);
        let meta = idx.metadata();
        // created (3), shard 0 in sync (4), shards 1 and 2 in sync (5), as
        // ES 9.6.0 publishes a three-shard index
        assert_eq!((meta.version, meta.routing_num_shards, meta.primary_terms.clone()), (5, 768, vec![1, 1, 1]));
        assert_eq!(meta.in_sync_allocations.len(), 3);
        assert!(meta.in_sync_allocations.values().all(|ids| ids.len() == 1));
        let path = data.join("indices").join(idx.uuid());
        assert!(path.join("_state").join("state-2.st").exists());
        for shard in ["0", "1", "2"] {
            assert!(path.join(shard).join("_state").join("state-0.st").exists());
            assert!(path.join(shard).join("index").is_dir() && path.join(shard).join("translog").is_dir());
        }
        // GET /{index}/_search_shards?routing=v on ES: "1" -> 2, "8" -> 1, "abc" -> 0
        assert_eq!((idx.shard_for("1", None).unwrap(), idx.shard_for("x", Some("8")).unwrap(), idx.shard_for("abc", None).unwrap()), (2, 1, 0));
        let op = |id: &'static str| {
            WriteOp::Index(IndexOp {
                id: Some(id),
                source: br#"{}"#,
                routing: None,
                op_type: OpType::Create,
                if_seq_no: None,
                auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
                templates: None,
                version: crate::version_type::MATCH_ANY,
                version_type: crate::version_type::VersionType::Internal,
            })
        };
        // each shard numbers its own operations
        assert_eq!(svc.write(&idx, 2, &[op("1")]).unwrap()[0].as_ref().unwrap().seq_no, 0);
        assert_eq!(svc.write(&idx, 0, &[op("abc")]).unwrap()[0].as_ref().unwrap().seq_no, 0);
        assert_eq!(svc.write(&idx, 2, &[op("4")]).unwrap()[0].as_ref().unwrap().seq_no, 1);
        idx.refresh_shard(2).unwrap();
        assert_eq!(idx.shard(2).unwrap().engine.external_refreshed_checkpoint(), 1);
        assert_eq!(idx.shard(0).unwrap().engine.external_refreshed_checkpoint(), -1);
        idx.flush(false).unwrap();
        let uuid = idx.uuid().to_string();
        drop(idx);
        drop(svc);

        let svc = IndicesService::open(&data).unwrap();
        let idx = svc.get("s3").unwrap();
        assert_eq!(idx.uuid(), uuid);
        let meta = idx.metadata();
        assert_eq!((meta.version, meta.primary_terms.clone()), (6, vec![2, 2, 2]));
        assert_eq!(idx.shard(2).unwrap().engine.max_seq_no(), 1);
        assert_eq!(idx.shard(1).unwrap().engine.max_seq_no(), -1);
        drop(idx);
        // ShardLimitValidator: 600 primaries with one replica each
        let e = svc
            .create_index(
                &CreateIndexRequest {
                    name: "big".into(),
                    settings: BTreeMap::from([("number_of_shards".into(), SettingRaw::Str("600".into()))]),
                    ..Default::default()
                },
                &no_filters,
                &same_name,
            )
            .unwrap_err();
        assert_eq!(e.error_type, "validation_exception");
        assert!(e.reason.starts_with(
            "Validation Failed: 1: this action would add [1200] shards, but this cluster currently has [3]/[1000] maximum normal shards open;"
        ));
        svc.delete_index("s3").unwrap();
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn indices_this_node_cannot_serve_are_kept_unchanged() {
        let data = std::env::temp_dir().join(format!("cz-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "two".into(),
            provided_name: None,
            settings: BTreeMap::new(),
            mapping: Some(serde_json::json!({"properties": {"k": {"type": "keyword"}}})),
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let uuid = svc.create_index(&req, &no_filters, &same_name).unwrap().uuid().to_string();
        drop(svc);
        // turn it into a two-shard index in the persisted state only
        let state = cluster_state::load(&data.join("_state")).unwrap().unwrap();
        let commit = CommitData::from_user_data(&state.user_data).unwrap();
        let mut docs = state.docs;
        let doc = docs.iter_mut().find(|d| d.kind == DocKind::Index).unwrap();
        let mut v = es_codec::smile::decode(&doc.smile).unwrap();
        let mut mappings = BTreeMap::new();
        let source = br#"{"_doc":{"properties":{"k":{"type":"keyword"}}}}"#.to_vec();
        mappings.insert(es_codec::index_metadata::mapping_sha256(&source), source);
        v["two"]["settings"]["index.number_of_shards"] = "2".into();
        let mut meta = IndexMetadata::from_gateway_document(&v, &mappings).unwrap();
        meta.primary_terms.push(1);
        // shard 1's in-sync copy is not on this node
        meta.in_sync_allocations.insert(1, vec!["elsewhere".into()]);
        doc.smile = meta.to_gateway_smile();
        let foreign = doc.smile.clone();
        cluster_state::StateWriter::open(&data.join("_state")).unwrap().write_full_state(&docs, &commit).unwrap();

        let svc = IndicesService::open(&data).unwrap();
        assert!(svc.get("two").is_none());
        assert_eq!(svc.foreign()["two"].number_of_shards, 2);
        let e = svc.create_index(&req, &no_filters, &same_name).unwrap_err();
        assert_eq!(e.reason, format!("index [two/{uuid}] already exists"));
        assert_eq!(svc.delete_index("two").unwrap_err().status, 400);
        let (commit2, _, indices, mappings) = persisted(&data);
        assert_eq!(commit2.current_term, commit.current_term + 1);
        assert_eq!(indices[&uuid], foreign);
        assert_eq!(mappings, 1);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn indices_close_open_and_reopen_closed() {
        let data = std::env::temp_dir().join(format!("cz-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "c2".into(),
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("2".into())),
                ("number_of_replicas".into(), SettingRaw::Str("0".into())),
            ]),
            ..Default::default()
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let op = WriteOp::Index(IndexOp {
            id: Some("1"),
            source: br#"{"n":1}"#,
            routing: None,
            op_type: OpType::Create,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
            templates: None,
            version: crate::version_type::MATCH_ANY,
            version_type: crate::version_type::VersionType::Internal,
        });
        let shard = idx.shard_for("1", None).unwrap();
        svc.write(&idx, shard, &[op]).unwrap();
        let path = data.join("indices").join(idx.uuid());
        let (before, _, _, _) = persisted(&data);
        // created (3), shards started (4, 5), the dynamic mapping update (6)
        assert_eq!(idx.metadata().version, 6);

        // blocks, closed, copies assigned (term + 1), shard 0 started, the
        // other shard started: five cluster states, metadata version + 3
        let closed = svc.close_indices(&["c2".into()]).unwrap();
        assert_eq!(closed, vec![("c2".to_string(), idx.uuid().to_string())]);
        let (after, _, _, _) = persisted(&data);
        assert_eq!(after.last_accepted_version - before.last_accepted_version, 5);
        let c = svc.get("c2").unwrap();
        assert!(c.is_closed());
        let meta = c.metadata();
        assert_eq!((meta.state, meta.version, meta.settings_version, meta.primary_terms.clone()), (IndexState::Close, 9, 2, vec![2, 2]));
        assert_eq!(meta.setting(VERIFIED_BEFORE_CLOSE), Some("true"));
        assert_eq!(c.shard(0).err().unwrap().error_type, "index_closed_exception");
        // the old service answers closed too
        assert_eq!(idx.shard(shard).err().unwrap().error_type, "index_closed_exception");
        // two index state writes: the copies assigned, then started
        assert_eq!(listing(&path.join("_state")), vec!["state-5.st"]);
        let written = path.join(shard.to_string());
        // flushed (gen 2 trimmed, gen 3 current), then gen 4 rolled by the
        // closed copy's translog stats
        assert_eq!(listing(&written.join("translog")), vec!["translog-3.ckp", "translog-3.tlog", "translog-4.tlog", "translog.ckp"]);
        assert_eq!(listing(&written.join("_state")), vec!["retention-leases-0.st", "state-1.st"]);
        assert!(written.join("index").join("segments_3").exists());
        // closing again does nothing
        assert!(svc.close_indices(&["c2".into()]).unwrap().is_empty());
        assert_eq!(persisted(&data).0.last_accepted_version, after.last_accepted_version);
        // a closed copy's trim keeps only a new generation
        c.closed_shards.lock().unwrap()[shard as usize].trim_unreferenced_translog_files().unwrap();
        assert_eq!(listing(&written.join("translog")), vec!["translog-5.tlog", "translog.ckp"]);
        c.closed_shards.lock().unwrap()[shard as usize].trim_unreferenced_translog_files().unwrap();
        assert_eq!(listing(&written.join("translog")), vec!["translog-5.tlog", "translog.ckp"]);

        // a restart keeps it closed, its copies reassigned
        drop((idx, c));
        drop(svc);
        let svc = IndicesService::open(&data).unwrap();
        let c = svc.get("c2").unwrap();
        assert!(c.is_closed());
        assert_eq!((c.metadata().version, c.metadata().primary_terms.clone()), (10, vec![3, 3]));
        assert_eq!(listing(&written.join("translog")), vec!["translog-5.ckp", "translog-5.tlog", "translog-6.tlog", "translog.ckp"]);

        // opened, copies assigned, shard 0 started, the other started
        let (before, _, _, _) = persisted(&data);
        svc.open_indices(&["c2".into()]).unwrap();
        let (after, _, _, _) = persisted(&data);
        assert_eq!(after.last_accepted_version - before.last_accepted_version, 4);
        let o = svc.get("c2").unwrap();
        assert!(!o.is_closed());
        let meta = o.metadata();
        assert_eq!((meta.state, meta.version, meta.settings_version, meta.primary_terms.clone()), (IndexState::Open, 13, 3, vec![4, 4]));
        assert_eq!(meta.setting(VERIFIED_BEFORE_CLOSE), None);
        assert_eq!(o.shard(shard).unwrap().engine.max_seq_no(), 0);
        assert_eq!(listing(&written.join("translog")), vec!["translog-7.tlog", "translog.ckp"]);
        // opening an open index does nothing
        svc.open_indices(&["c2".into()]).unwrap();
        assert_eq!(persisted(&data).0.last_accepted_version, after.last_accepted_version);
        // a closed index can be deleted
        svc.close_indices(&["c2".into()]).unwrap();
        drop(o);
        svc.delete_index("c2").unwrap();
        assert!(!path.exists());
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn static_settings_on_closed_and_reopened_indices() {
        use super::update_settings::SettingsUpdate;
        let data = std::env::temp_dir().join(format!("cz-static-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "s1".into(),
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("1".into())),
                ("number_of_replicas".into(), SettingRaw::Str("0".into())),
            ]),
            ..Default::default()
        };
        svc.create_index(&req, &no_filters, &same_name).unwrap();
        let update = |pairs: &[(&str, &str)], reopen: bool| SettingsUpdate {
            settings: pairs.iter().map(|(k, v)| (k.to_string(), SettingRaw::Str(v.to_string()))).collect(),
            preserve_existing: false,
            reopen,
        };
        let analyzer = [("index.analysis.analyzer.my.type", "custom"), ("index.analysis.analyzer.my.tokenizer", "keyword")];
        // an open index takes no static setting
        let e = svc.update_settings(&["s1".into()], &update(&analyzer, false)).unwrap_err();
        assert!(e.reason.starts_with("Can't update non dynamic setting(s)"), "{}", e.reason);
        // a closed one takes it, its index service verified first
        svc.close_indices(&["s1".into()]).unwrap();
        let bad = [("index.analysis.filter.f.type", "nosuchfilter")];
        let e = svc.update_settings(&["s1".into()], &update(&bad, false)).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("illegal_argument_exception", "Unknown filter type [nosuchfilter] for [f]"));
        assert!(svc.update_settings(&["s1".into()], &update(&analyzer, false)).unwrap());
        svc.open_indices(&["s1".into()]).unwrap();
        assert!(svc.get("s1").unwrap().mapping().analysis.configures("my"));
        // ?reopen=true: the shards are unassigned and assigned again with it
        let term = svc.get("s1").unwrap().metadata().primary_terms[0];
        assert!(svc.update_settings(&["s1".into()], &update(&[("index.codec", "best_compression")], true)).unwrap());
        let o = svc.get("s1").unwrap();
        assert!(!o.is_closed());
        assert_eq!(o.metadata().setting("index.codec"), Some("best_compression"));
        assert_eq!(o.metadata().primary_terms[0], term + 1);
        assert!(o.shard(0).is_ok());
        // the same value again reopens nothing
        assert!(!svc.update_settings(&["s1".into()], &update(&[("index.codec", "best_compression")], true)).unwrap());
        assert_eq!(svc.get("s1").unwrap().metadata().primary_terms[0], term + 1);
        drop(o);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn index_blocks_added_and_removed() {
        use crate::blocks::{INDEX_READ_BLOCK, INDEX_WRITE_BLOCK};
        let data = std::env::temp_dir().join(format!("cz-blocks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "b1".into(),
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("1".into())),
                ("number_of_replicas".into(), SettingRaw::Str("0".into())),
            ]),
            ..Default::default()
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let op = WriteOp::Index(IndexOp {
            id: Some("1"),
            source: br#"{"n":1}"#,
            routing: None,
            op_type: OpType::Create,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
            templates: None,
            version: crate::version_type::MATCH_ANY,
            version_type: crate::version_type::VersionType::Internal,
        });
        svc.write(&idx, 0, &[op]).unwrap();
        let commit = data.join("indices").join(idx.uuid()).join("0").join("index");
        let state = |svc: &IndicesService| {
            let m = svc.get("b1").unwrap().metadata();
            (m.version, m.settings_version, m.setting(VERIFIED_READ_ONLY).map(str::to_string))
        };
        let published = || persisted(&data).0.last_accepted_version;
        assert_eq!(state(&svc), (5, 1, None));
        let names = ["b1".to_string()];

        // the block (setting + 1), then the verification's flush and the
        // verified mark (+ 1): two cluster states
        let before = published();
        let added = svc.add_index_block(&names, &INDEX_WRITE_BLOCK, "index.blocks.write", true).unwrap();
        assert_eq!(added.len(), 1);
        assert!(added[0].failed_shards.is_empty());
        assert_eq!(published() - before, 2);
        assert_eq!(state(&svc), (7, 3, Some("true".into())));
        assert!(svc.get("b1").unwrap().blocks().contains(&&INDEX_WRITE_BLOCK));
        assert!(commit.join("segments_3").exists());
        // verified already: nothing to do, nothing published
        let before = published();
        assert!(svc.add_index_block(&names, &INDEX_WRITE_BLOCK, "index.blocks.write", true).unwrap().is_empty());
        assert_eq!(published(), before);
        // a read block is applied again each time, without a flush
        svc.add_index_block(&names, &INDEX_READ_BLOCK, "index.blocks.read", true).unwrap();
        let before = published();
        assert_eq!(svc.add_index_block(&names, &INDEX_READ_BLOCK, "index.blocks.read", true).unwrap().len(), 1);
        assert_eq!(published() - before, 2);
        assert_eq!(state(&svc), (8, 4, Some("true".into())));
        assert!(!commit.join("segments_4").exists());

        // removing: one cluster state each time, changed or not
        let removed = svc.remove_index_block(&names, &INDEX_READ_BLOCK, "index.blocks.read").unwrap();
        assert!(matches!(removed.as_slice(), [(n, None)] if n == "b1"));
        let before = published();
        svc.remove_index_block(&names, &INDEX_READ_BLOCK, "index.blocks.read").unwrap();
        assert_eq!(published() - before, 1);
        assert_eq!(state(&svc), (9, 5, Some("true".into())));
        // the last write-level block takes the verified mark with it
        svc.remove_index_block(&names, &INDEX_WRITE_BLOCK, "index.blocks.write").unwrap();
        assert_eq!(state(&svc), (10, 6, None));
        assert!(svc.get("b1").unwrap().blocks().is_empty());

        // update settings keeps the verified mark with the blocks
        // (maybeUpdateClusterBlock): dropped with the last write-level block,
        // one more metadata put without a settings version
        let set = |key: &str, value: &str| {
            let settings = BTreeMap::from([(key.to_string(), SettingRaw::Str(value.into()))]);
            svc.update_settings(&names, &SettingsUpdate { settings, ..Default::default() }).unwrap();
        };
        set("index.blocks.write", "true");
        assert_eq!(state(&svc), (12, 7, None));
        svc.add_index_block(&names, &crate::blocks::INDEX_READ_ONLY_BLOCK, "index.blocks.read_only", true).unwrap();
        assert_eq!(state(&svc), (14, 9, Some("true".into())));
        set("index.blocks.read_only", "false");
        assert_eq!(state(&svc), (16, 10, Some("true".into())));
        set("index.blocks.write", "false");
        assert_eq!(state(&svc), (19, 11, None));

        // a closed index takes a block, but does not give one up
        drop(idx);
        svc.close_indices(&names).unwrap();
        let added = svc.add_index_block(&names, &INDEX_WRITE_BLOCK, "index.blocks.write", true).unwrap();
        assert!(added[0].failed_shards.is_empty());
        assert_eq!(svc.get("b1").unwrap().metadata().setting(VERIFIED_READ_ONLY), Some("true"));
        let removed = svc.remove_index_block(&names, &INDEX_WRITE_BLOCK, "index.blocks.write").unwrap();
        assert_eq!(removed[0].1.as_ref().unwrap().error_type, "index_closed_exception");
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn primaries_the_enable_decider_refuses_stay_unassigned() {
        let data = std::env::temp_dir().join(format!("cz-red-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "r1".into(),
            provided_name: None,
            settings: BTreeMap::from([
                ("number_of_shards".into(), SettingRaw::Str("2".into())),
                ("number_of_replicas".into(), SettingRaw::Str("0".into())),
                ("routing.allocation.enable".into(), SettingRaw::Str("none".into())),
            ]),
            mapping: None,
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        // created unassigned: no primary term, no in-sync copy, red
        let meta = idx.metadata();
        assert_eq!(meta.primary_terms, vec![0, 0]);
        assert!(meta.in_sync_allocations.values().all(|ids| ids.is_empty()));
        assert_eq!(idx.health(), "red");
        assert!(idx.has_unassigned_primary() && !idx.primary_active(0) && !idx.primary_active(1));
        assert_eq!(idx.shard(0).err().map(|e| e.status), Some(503));
        let unassigned = idx.unassigned_primaries();
        let first = unassigned[0].as_ref().unwrap();
        assert_eq!((first.reason, first.failed_attempts, first.existing_store), ("INDEX_CREATED", 0, false));
        drop(idx);
        drop(svc);

        // a restart keeps them unassigned, recovered from the cluster state
        let svc = IndicesService::open(&data).unwrap();
        let idx = svc.get("r1").unwrap();
        assert_eq!(idx.unassigned_primaries()[1].as_ref().unwrap().reason, "CLUSTER_RECOVERED");
        // no allocation attempt yet: yellow, then refused by the deciders
        assert_eq!(idx.health(), "yellow");
        svc.reroute_unassigned(false).unwrap();
        assert_eq!(idx.health(), "red");
        drop(idx);
        // removing the index setting allocates them, with an empty store
        let settings = BTreeMap::from([("index.routing.allocation.enable".to_string(), SettingRaw::Null)]);
        svc.update_settings(&["r1".to_string()], &SettingsUpdate { settings, ..Default::default() }).unwrap();
        let idx = svc.get("r1").unwrap();
        assert_eq!(idx.health(), "green");
        assert_eq!(idx.metadata().primary_terms, vec![1, 1]);
        assert!(idx.metadata().in_sync_allocations.values().all(|ids| ids.len() == 1));
        assert_eq!(idx.shard(1).unwrap().engine.max_seq_no(), -1);
        drop(idx);
        svc.delete_index("r1").unwrap();
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn replica_copies_initialize_start_fail_and_leave_with_their_node() {
        let data = std::env::temp_dir().join(format!("cz-replica-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let req = CreateIndexRequest {
            name: "rc".into(),
            provided_name: None,
            settings: BTreeMap::from([("number_of_replicas".into(), SettingRaw::Str("2".into()))]),
            mapping: None,
            aliases: Vec::new(),
            wait_for_active_shards: None,
            ack_timeout: None,
            system: false,
            data_stream: None,
            data_stream_generation: None,
            failure_index: false,
            initialize_failure_store: false,
            past_backing_index: false,
        };
        let idx = svc.create_index(&req, &no_filters, &same_name).unwrap();
        let primary = idx.primary_allocation_ids()[0].clone();
        let version = idx.metadata().version;
        let state = svc.state_view().version;
        // a routing change alone: the next state, the metadata unchanged
        let mut ids = Vec::new();
        let published = svc
            .update_replica_routing(|all| {
                ids.push(all[0].initialize_replica(0, 0, "n1", 42).unwrap());
                ids.push(all[0].initialize_replica(0, 1, "n2", 42).unwrap());
                // a copy already assigned is not initialized again
                assert!(all[0].initialize_replica(0, 0, "n3", 42).is_none());
                Ok(RoutingChange { routing: true })
            })
            .unwrap();
        assert!(published);
        assert_eq!((svc.state_view().version, idx.metadata().version), (state + 1, version));
        let copies = idx.replica_copies();
        let a = copies[0][0].assigned().unwrap();
        assert_eq!((a.node_id.as_str(), a.started, a.expected_shard_size), ("n1", false, 42));
        assert_eq!(a.unassigned_info.as_ref().map(|i| i.reason), Some("INDEX_CREATED"));
        // nothing changed: nothing published
        assert!(!svc.update_replica_routing(|_| Ok(RoutingChange::default())).unwrap());
        // a copy started: its id in sync, the next metadata version, persisted
        assert!(svc.update_replica_routing(|all| Ok(RoutingChange { routing: all[0].start_replica(0, &ids[0]) })).unwrap());
        assert!(!idx.start_replica(0, &ids[0]), "started once");
        assert_eq!(idx.in_sync_ids(0), std::collections::BTreeSet::from([primary.clone(), ids[0].clone()]));
        assert_eq!(idx.metadata().version, version + 1);
        let (_, _, indices, _) = persisted(&data);
        assert_eq!(indices.get(idx.uuid()), Some(&idx.metadata().to_gateway_smile()));
        assert_eq!(idx.primary_allocation_ids(), vec![primary.clone()]);
        // an initializing copy fails: its UnassignedInfo carried over
        assert!(idx.fail_replica(0, &ids[1], "recovery failed", Some("boom".into()), true, false));
        let failed = idx.unassigned_replicas_of(0).remove(0);
        assert_eq!((failed.reason, failed.priority, failed.failed_allocations), ("ALLOCATION_FAILED", "UNASSIGNED_UNEXPECTED", 1));
        assert_eq!(failed.message.as_deref(), Some("failed shard on node [n2]: recovery failed"));
        assert_eq!((failed.failure.as_deref(), failed.failed_node_ids.clone(), failed.last_node.as_deref()), (Some("boom"), vec!["n2".to_string()], Some("n2")));
        // again on the same node: two failures, the node once
        let again = idx.initialize_replica(0, 1, "n2", -1).unwrap();
        assert!(idx.fail_replica(0, &again, "again", None, false, false));
        let failed = idx.unassigned_replicas_of(0).remove(0);
        assert_eq!((failed.failed_allocations, failed.failed_node_ids.clone()), (2, vec!["n2".to_string()]));
        // a cancelled recovery: no failure counted, none kept
        let third = idx.initialize_replica(0, 1, "n4", -1).unwrap();
        assert!(idx.fail_replica(0, &third, "cancelled", Some("x".into()), false, true));
        let cancelled = idx.unassigned_replicas_of(0).remove(0);
        assert_eq!((cancelled.reason, cancelled.failed_allocations, cancelled.failure.clone()), ("RECOVERY_CANCELLED", 2, None));
        assert_eq!(cancelled.failed_node_ids, vec!["n2".to_string()]);
        // a started copy fails, marked stale: out of the in-sync ids; it
        // kept no UnassignedInfo, so no failed nodes
        assert!(idx.fail_replica(0, &ids[0], "stale", None, true, false));
        assert_eq!(idx.in_sync_ids(0), std::collections::BTreeSet::from([primary.clone()]));
        let stale = idx.unassigned_replicas_of(0).remove(0);
        assert_eq!((stale.failed_allocations, stale.failed_node_ids.is_empty()), (1, true));
        assert!(!idx.fail_replica(0, &ids[0], "gone", None, false, false), "no longer assigned");
        // a node leaves: its copies unassigned, delayed (the 1m default)
        let on_n5 = idx.initialize_replica(0, 0, "n5", -1).unwrap();
        assert!(idx.assigned_replica(0, &on_n5).is_some());
        assert!(idx.disassociate_node("n5") && !idx.disassociate_node("n5"));
        let left = idx.unassigned_replicas_of(0).into_iter().find(|u| u.reason == "NODE_LEFT").unwrap();
        assert_eq!((left.message.as_deref(), left.last_node.as_deref(), left.delayed), (Some("node_left [n5]"), Some("n5"), true));
        assert_eq!(idx.node_left_delayed_timeout(), 60_000);
        assert!(idx.update_unassigned(0, 0, |u| u.delayed = false) && !idx.update_unassigned(0, 0, |u| u.delayed = false));
        // a change that fails leaves the copies and the in-sync ids as they were
        let before = (idx.replica_copies(), idx.in_sync_ids(0));
        let e = svc
            .update_replica_routing(|all| {
                all[0].initialize_replica(0, 0, "n6", -1);
                all[0].remove_in_sync_id(0, &primary);
                Err(EsException::internal("no"))
            })
            .unwrap_err();
        assert_eq!(e.reason, "no");
        assert_eq!((idx.replica_copies(), idx.in_sync_ids(0)), before);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
