// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentLeafReader.java (the document a field script reads)
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java
//     (index/planIndexingAsPrimary, delete/planDeletionAsPrimary/deleteInLucene,
//      innerNoOp, resolveDocVersion, refresh scopes, refreshIfNeeded,
//      maybePruneDeletes/pruneDeletedTombstones, flushHoldingLock,
//      shouldPeriodicallyFlush, commitIndexWriter, recoverFromTranslogInternal,
//      planIndexingAsNonPrimary/planDeletionAsNonPrimary, realtime get)
//   server/src/main/java/org/elasticsearch/index/engine/LiveVersionMap.java
//     (putIndex/putDelete, tombstones, canRemoveTombstone, refresh rotation)
//   server/src/main/java/org/elasticsearch/index/engine/DeleteVersionValue.java
//   server/src/main/java/org/elasticsearch/index/seqno/LocalCheckpointTracker.java (processed and
//     persisted checkpoints)
//   server/src/main/java/org/elasticsearch/action/support/replication/ReplicationOperation.java
//     (updateCheckPoints), index/seqno/ReplicationTracker.java (updateGlobalCheckpointOnPrimary),
//     index/shard/IndexShard.java (maybeSyncGlobalCheckpoint, onSettingsChanged),
//     index/seqno/GlobalCheckpointSyncAction.java (maybeSyncTranslog): async durability
//   server/src/main/java/org/elasticsearch/index/engine/SoftDeletesPolicy.java (getMinRetainedSeqNo,
//     acquireRetentionLock)
//   server/src/main/java/org/elasticsearch/index/engine/CombinedDeletionPolicy.java (onCommit,
//     indexOfKeptCommits, updateRetentionPolicy, hasUnreferencedCommits), InternalEngine.java
//     (syncTranslog, revisitIndexDeletionPolicyOnTranslogSynced): the safe commit;
//     CombinedDeletionPolicy.acquireIndexCommit, InternalEngine.acquireSafeIndexCommit
//   server/src/main/java/org/elasticsearch/index/engine/{LuceneChangesSnapshot,
//     SearchBasedChangesSnapshot}.java (the history operations by seq_no)
//   server/src/main/java/org/elasticsearch/index/store/Store.java (createEmpty, associateIndexWithNewTranslog)
//   server/src/main/java/org/elasticsearch/index/shard/StoreRecovery.java (addIndices)
//   server/src/main/java/org/elasticsearch/index/VersionType.java, VersionConflictEngineException.java (messages)
//   server/src/main/java/org/elasticsearch/common/lucene/uid/VersionsAndSeqNoResolver.java (loadDocIdAndVersion)
//   server/src/main/java/org/elasticsearch/index/engine/TranslogDirectoryReader.java (stored fields read directly;
//     a synthetic source rebuilt from the operation indexed in memory)
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java (resolveFieldContext,
//     toPipelineDataType, toMetricRole, useBloomFilter: the codec asks the current mapping)
//   server/src/main/java/org/elasticsearch/index/IndexWarmer.java (warm, FieldDataWarmer.warmReader)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (columnarStringOptions,
//     syntheticVectorsLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (syntheticVectorsLoader: a
//     stored field's features, from the term vectors or the translog's document)
//   server/src/main/java/org/elasticsearch/index/engine/OCCNotSupportedException.java (InternalEngine IndexingStrategy/DeletionStrategy failAsOCCNotSupported)
//   server/src/main/java/org/elasticsearch/index/engine/PruningMergePolicy.java (_seq_no pruned when sequence numbers are disabled)
//
// One shard's write path over Lucene's IndexWriter (core-codec-lucene
// index_writer.rs) with the soft-deletes field `__soft_deletes`. A new id is
// added; an existing live id is soft-updated (the new copy is added and the
// old one gets a soft-deletes doc value); a delete writes a tombstone the
// same way; a document that fails inside Lucene after its sequence number was
// assigned leaves a no-op tombstone. Refreshes open point-in-time views for
// the INTERNAL (version lookups, realtime get) and EXTERNAL (search) scopes;
// a flush commits segments_N with Elasticsearch's user data and trims the
// translog. Fully deleted segments are kept while SoftDeletesPolicy retains
// any of their operations. Opening a shard replays the translog above the
// commit's local checkpoint, deletes and no-ops included.
//
// A document with nested objects is one block of Lucene documents (the
// nested ones, then the root) added and soft-updated whole, as
// InternalEngine's addDocs/updateDocs do with docs.size() > 1. ES deletes
// the old block by its _id term, which every document of the block
// carries; here the version map remembers how many nested documents
// precede the root, and the old block is soft-deleted by address.
//
// A sorted index (index.sort.*) hands its sort and the parent field
// __root_doc_for_nested to the writer, as InternalEngine does; the version
// map follows the documents each sorted flush moves.
//
// Explicit limits (feature_not_supported, never silent): external
// versioning.
//
// The version map's safe-access modes are kept because they decide when
// internal refreshes write segments: appends with fresh auto-generated ids
// outside safe access turn the map unsafe, and the next explicit-id write,
// delete or realtime get refreshes first. Realtime gets read unrefreshed
// documents from the translog once the first get has switched location
// tracking on.
//
// JVM artifacts not carried over: the engine/flush/refresh lock zoo and
// ReferenceManager reader handoff (one mutex serialises a shard here); the
// version map keeps every live id instead of only the unrefreshed ones and
// falling back to an _id lookup in the internal reader (same answers: a live
// document of the internal reader is always in the map; which ids
// Elasticsearch's map would hold is tracked separately), its RAM accounting;
// the indexing memory controller.

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::index_writer::{self, DocAddress, IndexWriter, MergeRemap, SegmentCodec, View, WriterConfig};
use core_codec_lucene::merge::{MergedSegment, NotSupported};
use core_codec_lucene::indexing_chain::{DocField, DocValue, IndexOptions, InvertState, InvertValue, InvertedSegment};
use core_codec_lucene::java_hash::hash_map_order;
use core_codec_lucene::reader::{IndexReader, SegmentHandle, SegmentRef};
use core_codec_lucene::segment_writer::{long_to_sortable_bytes, StoredW};
use core_codec_lucene::stored_fields::StoredValue;
use es_codec::translog_ops::{Operation, NO_OPS_PERFORMED, UNASSIGNED_SEQ_NO, UNSET_AUTO_GENERATED_TIMESTAMP};
use es_data::document::{
    delete_tombstone_in, noop_tombstone, parse_request_document, parse_routed_document, DocError, RequestTemplates,
    SeqNos,
};
use es_data::mapping::{DynamicUpdate, LeafKind, Mapping, SourceMode};
use es_data::synthetic::{DocView, SegmentColumns, SynthError, SyntheticSource};
use es_data::vector_value::{NestedDocs, VectorValue, VectorsError};

use crate::shard_metrics::ShardMetrics;
use crate::translog::{Location, Translog};

pub const SOFT_DELETES_FIELD: &str = "__soft_deletes";
pub const CODEC_NAME: &str = "Elasticsearch96";
/// IndexVersion.current() of 9.6.0, written as the es_version commit key.
pub const ES_VERSION: &str = "9127000";

pub const HISTORY_UUID_KEY: &str = "history_uuid";
pub const TRANSLOG_UUID_KEY: &str = "translog_uuid";
pub const LOCAL_CHECKPOINT_KEY: &str = "local_checkpoint";
pub const MAX_SEQ_NO: &str = "max_seq_no";
pub const MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID: &str = "max_unsafe_auto_id_timestamp";
pub const MIN_RETAINED_SEQNO: &str = "min_retained_seq_no";
/// Engine.FORCE_MERGE_UUID_KEY
pub const FORCE_MERGE_UUID_KEY: &str = "force_merge_uuid";

/// SoftDeletesPolicy.getMinRetainedSeqNo: keep the operations above the
/// global checkpoint that the retention leases still hold, and those above
/// the safe commit's local checkpoint (index.soft_deletes.retention.operations
/// is 0); the minimum (`floor`, from the commit at start) never moves back.
/// What the in-sync copies of the shard on other nodes allow its global
/// checkpoint: nothing (no such copy), no move (a copy's local checkpoint
/// is unknown, or a copy waits to be marked in sync), or at most their
/// lowest local checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteCopiesFloor {
    None,
    Unknown,
    At(i64),
}

fn advance_min_retained(floor: &mut i64, global_checkpoint: i64, min_lease: i64, safe_commit_local_checkpoint: i64, locked: bool) -> i64 {
    // not advanced while a retention lock is held
    if locked {
        return *floor;
    }
    let for_changes = (1 + global_checkpoint).min(min_lease);
    let to_retain = for_changes.min(1 + safe_commit_local_checkpoint);
    *floor = (*floor).max(to_retain);
    *floor
}
pub const ES_VERSION_KEY: &str = "es_version";

use crate::version_type::{VersionType, MATCH_DELETED, NOT_FOUND};

pub(crate) const INDEX_DIR: &str = "index";
pub(crate) const TRANSLOG_DIR: &str = "translog";
const WRITE_LOCK: &str = "write.lock";

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone)]
pub enum EngineError {
    /// version_conflict_engine_exception (409); `reason` is the full message
    VersionConflict { reason: String },
    /// a document / mapping error rendered as Elasticsearch renders it
    Document(DocError),
    /// Engine.Result.Type.MAPPING_UPDATE_REQUIRED: the document introduces
    /// fields; nothing was assigned or written, and the operation is retried
    /// once the update is part of the mapping
    MappingUpdateRequired(DynamicUpdate),
    /// OCCNotSupportedException (400): if_seq_no and if_primary_term on an
    /// index whose sequence numbers are disabled
    OccNotSupported,
    /// a valid request this port does not handle yet (400 feature_not_supported)
    NotSupported(String),
    /// unexpected failure (500)
    Internal(String),
    /// a failure of the document's analysis (an analysis script's) while
    /// Lucene inverted it, after the seq_no was assigned
    Analysis(es_data::analysis::AnalysisError),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::VersionConflict { reason } => write!(f, "version_conflict_engine_exception: {reason}"),
            EngineError::Document(e) => write!(f, "{}: {}", e.error_type, e.reason),
            EngineError::MappingUpdateRequired(u) => write!(f, "a mapping update is required for {} new mappers", u.mappers.len()),
            EngineError::OccNotSupported => write!(f, "o_c_c_not_supported_exception: {OCC_NOT_SUPPORTED}"),
            EngineError::NotSupported(r) => write!(f, "feature_not_supported: {r}"),
            EngineError::Internal(r) => write!(f, "{r}"),
            EngineError::Analysis(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<BoxErr> for EngineError {
    fn from(e: BoxErr) -> Self {
        EngineError::Internal(e.to_string())
    }
}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Internal(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpType {
    Index,
    Create,
}

/// An index operation on the primary (IndexRequest after routing).
#[derive(Debug, Clone)]
pub struct IndexOp<'a> {
    /// None for a time_series index, whose documents are named by the
    /// _id their parse derives
    pub id: Option<&'a str>,
    pub source: &'a [u8],
    pub routing: Option<&'a str>,
    pub op_type: OpType,
    /// if_seq_no / if_primary_term (both or neither)
    pub if_seq_no: Option<(i64, i64)>,
    /// set for auto-generated ids (append-only optimisation)
    pub auto_generated_id_timestamp: i64,
    /// the dynamic templates the request names (IndexRequest
    /// .getDynamicTemplates, getDynamicTemplateParams), if any
    pub templates: Option<&'a RequestTemplates>,
    /// the version the request expects or gives, and how it compares
    /// (a create is INTERNAL with MATCH_DELETED)
    pub version: i64,
    pub version_type: VersionType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexResult {
    /// the document's _id (a time_series index derives it)
    pub id: String,
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub created: bool,
}

/// A delete operation on the primary (DeleteRequest after routing).
#[derive(Debug, Clone)]
pub struct DeleteOp<'a> {
    pub id: &'a str,
    /// the request's routing (a slice-enabled index's slice, part of the
    /// document's uid)
    pub routing: Option<&'a str>,
    /// if_seq_no / if_primary_term (both or neither)
    pub if_seq_no: Option<(i64, i64)>,
    pub version: i64,
    pub version_type: VersionType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeleteResult {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub found: bool,
}

/// One operation of a shard-level bulk request.
#[derive(Debug, Clone)]
pub enum WriteOp<'a> {
    Index(IndexOp<'a>),
    Delete(DeleteOp<'a>),
}

/// DocWriteResponse.Result
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocResult {
    Created,
    Updated,
    Deleted,
    NotFound,
    /// DocWriteResponse.Result.NOOP: an update that changed nothing (never
    /// an engine result)
    Noop,
}

impl DocResult {
    pub fn lowercase(self) -> &'static str {
        match self {
            DocResult::Created => "created",
            DocResult::Updated => "updated",
            DocResult::Deleted => "deleted",
            DocResult::NotFound => "not_found",
            DocResult::Noop => "noop",
        }
    }

    /// DocWriteResponse.status / DeleteResponse.status
    pub fn status(self) -> u16 {
        match self {
            DocResult::Created => 201,
            DocResult::Updated | DocResult::Deleted | DocResult::Noop => 200,
            DocResult::NotFound => 404,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WriteResult {
    /// the document's _id (a time_series index derives it)
    pub id: String,
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub result: DocResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Internal,
    External,
}

/// LiveVersionMap entry: IndexVersionValue (a live document at `loc`) or
/// DeleteVersionValue (`loc` None, `time` the relative time of the delete).
#[derive(Debug, Clone, Copy)]
struct VersionValue {
    version: i64,
    seq_no: i64,
    term: i64,
    loc: Option<DocAddress>,
    /// the nested documents of the block whose last document is at `loc`
    /// (they come right before it)
    nested: u32,
    time: i64,
    /// the operation's translog location, recorded once realtime gets
    /// track locations (IndexVersionValue.getOperationLocation)
    tlog: Option<Location>,
}

/// LiveVersionMap's safe-access bookkeeping. Elasticsearch skips the map
/// for appends with auto-generated ids unless safe access is required, and
/// marks the map unsafe instead; a later lookup of an unsafe map refreshes
/// the internal reader first. The refresh writes a segment, so when it
/// happens is part of the on-disk contract.
#[derive(Debug, Default)]
struct SafeAccess {
    /// Maps.needsSafeAccess
    needs: bool,
    /// Maps.previousMapsNeededSafeAccess
    previous: bool,
    /// the current VersionLookup was marked unsafe
    current_unsafe: bool,
    /// ids of the index entries in the current VersionLookup (what
    /// Elasticsearch's map holds; this engine's map keeps every live id)
    current_ids: HashSet<String>,
    /// VersionLookup.ramBytesUsed: the bytes of those entries
    current_bytes: i64,
}

/// The bytes a version map entry holds besides its id: the id's string,
/// the entry, its hash slot (LiveVersionMap counts the JVM's objects for
/// the same: BASE_BYTES_PER_CHM_ENTRY, the BytesRef, the VersionValue)
const VERSION_ENTRY_BYTES: i64 = (size_of::<String>() + size_of::<VersionValue>() + size_of::<u64>()) as i64;

impl SafeAccess {
    /// Maps.isSafeAccessMode
    fn safe_access_mode(&self) -> bool {
        self.needs || self.previous
    }

    /// LiveVersionMap.isUnsafe (the old lookup is empty between refreshes)
    fn is_unsafe(&self) -> bool {
        self.current_unsafe
    }

    /// LiveVersionMap.enforceSafeAccess
    fn enforce(&mut self) {
        self.needs = true;
    }

    /// beforeRefresh (buildTransitionMap) and afterRefresh
    /// (invalidateOldMap): a fresh current lookup inherits safe access if
    /// the last one needed it, or saw nothing and its predecessor needed it.
    fn rotate(&mut self) {
        let saw_nothing = self.current_ids.is_empty() && !self.current_unsafe;
        self.previous = self.needs || (saw_nothing && self.previous);
        self.needs = false;
        self.current_unsafe = false;
        self.current_ids.clear();
        self.current_bytes = 0;
    }

    fn put_current(&mut self, id: &str) {
        if self.current_ids.insert(id.to_string()) {
            self.current_bytes += id.len() as i64 + VERSION_ENTRY_BYTES;
        }
    }

    fn remove_current(&mut self, id: &str) {
        if self.current_ids.remove(id) {
            self.current_bytes -= id.len() as i64 + VERSION_ENTRY_BYTES;
        }
    }
}

impl VersionValue {
    /// The live block the version map points at: its last document and
    /// the number of documents before it.
    fn prior(self) -> Option<(DocAddress, u32)> {
        self.loc.map(|loc| (loc, self.nested))
    }

    fn is_delete(&self) -> bool {
        self.loc.is_none()
    }
}

/// A get result.
#[derive(Debug, Clone)]
pub struct GetResult {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub routing: Option<String>,
    /// a slice-enabled index's slice (ShardGetService: the _routing doc
    /// values surfaced as `_slice`, never as `_routing`)
    pub slice: Option<String>,
    pub source: Vec<u8>,
    /// the document's vectors of the mapping's dense_vector fields (full
    /// path, the nested objects they sit in, bytes in the binary doc
    /// value's layout), in the mapping's order: the vectors the stored
    /// source leaves out. Err for a field whose vectors the segment holds
    /// in a format this node cannot read yet: only a read that puts them
    /// back fails.
    pub vectors: Vec<VectorValue>,
    /// the document's stored fields other than _id and _source, in stored
    /// order (read for the `stored_fields` of a get; empty from the
    /// translog unless asked for)
    pub stored: Vec<(String, StoredValue)>,
    /// the document's _ignored doc values, in term order
    pub ignored: Vec<String>,
    /// the source was rebuilt by the mapping's synthetic loader (a
    /// synthetic source index, or a forced synthetic source) under the
    /// request's filter: its vectors are neither put back nor filtered out
    pub synthesized: bool,
}

/// How a get loads the source (ShardGetService.innerGetFetch): rebuilt by
/// the mapping's synthetic loader whatever the index's source mode when
/// `force_synthetic` (GetRequest.forceSyntheticSource), the synthetic
/// loader built under a filter excluding `synthetic_excludes` (the vector
/// fields the get leaves out: maybeExcludeVectorFields).
#[derive(Debug, Clone, Default)]
pub struct SourceRequest {
    pub force_synthetic: bool,
    pub synthetic_excludes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EngineSettings {
    /// index.use_compound_file
    pub compound: bool,
    /// index.translog.flush_threshold_size
    pub flush_threshold_size: i64,
    /// index.translog.flush_threshold_age
    pub flush_threshold_age_ms: u64,
    /// index.translog.generation_threshold_size
    pub generation_threshold_size: i64,
    /// index.translog.durability: async (synced on an interval, the
    /// global checkpoint following the persisted local checkpoint)
    pub async_durability: bool,
    /// index.gc_deletes
    pub gc_deletes_ms: i64,
    /// the index sort (IndexSortConfig.buildIndexSort; empty: none)
    pub index_sort: Vec<core_codec_lucene::index_sort::SortField>,
    /// the writer's parent field (InternalEngine: a sorted index's)
    pub parent_field: Option<String>,
    /// the formats the index's settings choose in the codec (index.codec,
    /// index.use_time_series_doc_values_format)
    pub codec: es_codec::es_writer::CodecOptions,
    /// index.merge.scheduler.auto_throttle (MergeSchedulerConfig)
    pub auto_throttle: bool,
}

impl EngineSettings {
    /// The translog settings of the index (IndexSettings' translog
    /// getters).
    pub fn apply_translog(&mut self, s: &crate::translog_settings::TranslogSettings) {
        self.flush_threshold_size = s.flush_threshold_size;
        self.flush_threshold_age_ms = s.flush_threshold_age_ms as u64;
        self.generation_threshold_size = s.generation_threshold_size;
        self.async_durability = s.durability == crate::translog_settings::Durability::Async;
    }
}

impl Default for EngineSettings {
    fn default() -> Self {
        EngineSettings {
            compound: true,
            flush_threshold_size: 10 * 1024 * 1024 * 1024,
            flush_threshold_age_ms: 60_000,
            generation_threshold_size: 64 * 1024 * 1024,
            async_durability: false,
            gc_deletes_ms: 60_000,
            index_sort: Vec::new(),
            parent_field: None,
            codec: es_codec::es_writer::CodecOptions::default(),
            auto_throttle: true,
        }
    }
}

/// The Elasticsearch96 codec as IndexWriter's codec.
struct Es96Codec {
    compound: bool,
    options: es_codec::es_writer::CodecOptions,
    /// the engine's current mapping: PerFieldFormatSupplier asks the
    /// MapperService at each flush and merge
    mapping: Arc<RwLock<Arc<Mapping>>>,
}

/// The codec of a writer outside any shard (PainlessExecuteAction's
/// in-memory index): the Elasticsearch96 formats for `mapping`, with the
/// default codec options and compound files.
pub(crate) fn standalone_codec(mapping: Arc<Mapping>) -> Box<dyn SegmentCodec> {
    Box::new(Es96Codec {
        compound: true,
        options: es_codec::es_writer::CodecOptions::default(),
        mapping: Arc::new(RwLock::new(mapping)),
    })
}

impl Es96Codec {
    fn current_mapping(&self) -> Arc<Mapping> {
        self.mapping.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// PerFieldFormatSupplier.resolveFieldContext: a numeric field's data type
/// (integers collapse to LONG) and metric role, a date field's LONG, else
/// nothing.
fn field_context(mapping: &Mapping, name: &str) -> es_codec::tsdb_pipeline::FieldContext {
    use es_codec::tsdb_pipeline::{DataType, FieldContext, MetricRole};
    use es_data::mapping::FloatType;
    let Some(f) = mapping.lookup(name) else {
        return FieldContext::default();
    };
    let metric_role = match f.time_series_metric {
        Some("gauge") => Some(MetricRole::Gauge),
        Some("counter") => Some(MetricRole::Counter),
        Some("histogram") => Some(MetricRole::Histogram),
        Some("position") => Some(MetricRole::Position),
        _ => None,
    };
    match &f.kind {
        LeafKind::Number { .. } => FieldContext { data_type: Some(DataType::Long), metric_role, ..FieldContext::default() },
        LeafKind::FloatingPoint { ty: FloatType::Double, .. } => FieldContext { data_type: Some(DataType::Double), metric_role, ..FieldContext::default() },
        LeafKind::FloatingPoint { .. } => FieldContext { data_type: Some(DataType::Float), metric_role, ..FieldContext::default() },
        LeafKind::Date { .. } => FieldContext { data_type: Some(DataType::Long), metric_role: None, ..FieldContext::default() },
        LeafKind::Completion(_) => FieldContext { completion: true, ..FieldContext::default() },
        LeafKind::Keyword { .. } => FieldContext { columnar_string: f.columnar_string(), ..FieldContext::default() },
        LeafKind::Binary if f.columnar_binary().is_some() => {
            FieldContext { columnar_string: f.columnar_binary(), columnar_binary: true, ..FieldContext::default() }
        }
        LeafKind::Text { .. } | LeafKind::MatchOnlyText if f.columnar_text() => {
            FieldContext { columnar_string: Some(false), columnar_text: true, ..FieldContext::default() }
        }
        _ => FieldContext::default(),
    }
}

/// The index's codec options with what PerFieldFormatSupplier reads from
/// the mapping when a segment is written: useBloomFilter, false for `_id`
/// when the mapping enables _data_stream_timestamp outside time_series (a
/// logsdb index, a data stream's standard index; a time_series index keeps
/// it, its ids being derived from the document).
fn codec_options_for(options: es_codec::es_writer::CodecOptions, mapping: &Mapping) -> es_codec::es_writer::CodecOptions {
    es_codec::es_writer::CodecOptions {
        plain_id_postings: mapping.metadata.data_stream_timestamp_enabled() && mapping.time_series.is_none(),
        ..options
    }
}

/// DocumentLeafReader: the document being parsed as a segment of its own,
/// held in memory, which its index-time scripts read (written with the
/// Elasticsearch96 formats; JVM artifact: Elasticsearch reads the
/// document's fields in place, a LeafReader over the LuceneDocument)
pub fn document_segment(mapping: &Mapping, fields: &[DocField]) -> Result<SegmentHandle, String> {
    es_codec::register_formats();
    let mut chain = core_codec_lucene::indexing_chain::IndexingChain::new();
    let similarity = mapping.similarity();
    chain.add_document(fields, &|f, o, st| es_data::document::similarity_norm(similarity.as_ref(), f, o, st))?;
    let inverted = chain.finish();
    let name = "_0";
    let id = core_codec_lucene::segment_writer::new_segment_id(0x23);
    let options = codec_options_for(es_codec::es_writer::CodecOptions::default(), mapping);
    let files = es_codec::es_writer::write_es96_segment(&inverted, name, &id, false, options, &|f| field_context(mapping, f));
    let mut seg = SegmentHandle::open_in_memory(files.into_iter().collect(), name, &id).map_err(|e| e.to_string())?;
    seg.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
    seg.set_knn_resolver(es_codec::flat_vectors::knn_resolver);
    Ok(seg)
}

impl SegmentCodec for Es96Codec {
    fn name(&self) -> &str {
        CODEC_NAME
    }

    fn write_segment(&self, seg: &InvertedSegment, name: &str, id: &[u8; ID_LENGTH]) -> Vec<(String, Vec<u8>)> {
        let mapping = self.current_mapping();
        let options = codec_options_for(self.options, &mapping);
        es_codec::es_writer::write_es96_segment(seg, name, id, self.compound, options, &|f| field_context(&mapping, f))
    }

    fn postings_resolver(&self) -> Option<core_codec_lucene::reader::PostingsResolver> {
        Some(es_codec::synthetic_id::postings_resolver)
    }

    fn knn_resolver(&self) -> Option<core_codec_lucene::reader::KnnResolver> {
        Some(es_codec::flat_vectors::knn_resolver)
    }
    fn centroid_resolver(&self) -> Option<core_codec_lucene::reader::CentroidResolver> {
        Some(es_codec::quantized_vectors::centroid_resolver)
    }
    fn graph_resolver(&self) -> Option<core_codec_lucene::reader::GraphResolver> {
        Some(es_codec::flat_vectors::graph_resolver)
    }

    fn stored_fields_mode(&self) -> core_codec_lucene::stored_fields::StoredFieldsMode {
        self.options.stored_fields_mode()
    }

    fn check_merged(&self, merged: &MergedSegment) -> Result<(), BoxErr> {
        es_codec::es_writer::check_merged_segment(merged, self.options).map_err(|e| Box::new(NotSupported(e)) as BoxErr)
    }

    fn write_merged(
        &self,
        merged: &MergedSegment,
        name: &str,
        id: &[u8; ID_LENGTH],
        details: &[(String, String)],
        compound: &dyn Fn(i64) -> bool,
    ) -> Vec<(String, Vec<u8>)> {
        let mapping = self.current_mapping();
        let options = codec_options_for(self.options, &mapping);
        es_codec::es_writer::write_es96_merged_segment(merged, name, id, details, compound, options, &|f| {
            field_context(&mapping, f)
        })
    }
}

/// Per-segment data the get paths read (stored fields and the metadata
/// doc values never change over a segment's life).
#[derive(Debug, Default)]
struct SegmentDocs {
    stored: Vec<StoredDoc>,
    /// docs carrying each _id (tombstones included)
    ids: HashMap<String, Vec<i32>>,
    version: Vec<i64>,
    seq_no: Vec<i64>,
    term: Vec<i64>,
    /// docs with a _primary_term: root documents and tombstones, the
    /// parents of the nested documents before them
    /// (Queries.newNonNestedFilter)
    parent: Vec<bool>,
    /// the vectors of the mapping's dense_vector fields the segment holds,
    /// by doc (Err: in a format this node cannot read yet)
    vectors: Vec<(String, Result<Vec<Option<Vec<u8>>>, String>)>,
    /// the segment's nested documents, when it has vectors and nested
    /// documents
    nested: Option<NestedDocs>,
    /// the _ignored doc values, by doc
    ignored: Option<Vec<Vec<String>>>,
    /// the delete and no-op tombstones (SeqNoFieldMapper's _tombstone doc
    /// values), by doc
    tombstone: Vec<bool>,
    /// a slice-enabled index's slices (its _routing doc values), by doc;
    /// empty in other indices
    slices: Vec<Option<String>>,
}

/// TsidExtractingIdFieldMapper.createSyntheticId over a segment's doc
/// values, by doc: the _id of each document that has a _tsid, an
/// @timestamp and a _ts_routing_hash (a root document, a nested one or a
/// tombstone of a time_series index with synthetic ids, which stores no
/// _id). None: the segment has none of them.
pub fn synthesized_ids(handle: &SegmentHandle) -> Result<Option<Vec<Option<String>>>, BoxErr> {
    use es_data::document::{TIMESTAMP_FIELD, TSID_FIELD, TS_ROUTING_HASH_FIELD};
    let (Some((tsid_ords, tsids)), Some((hash_ords, hashes)), Some(timestamps)) = (
        handle.ordinal_dv_by_doc(TSID_FIELD)?,
        handle.ordinal_dv_by_doc(TS_ROUTING_HASH_FIELD)?,
        handle.numeric_dv_by_doc(TIMESTAMP_FIELD)?,
    ) else {
        return Ok(None);
    };
    let mut ids = Vec::with_capacity(tsid_ords.len());
    for doc in 0..tsid_ords.len() {
        let (Some(&tsid), Some(&hash), Some(&timestamp)) =
            (tsid_ords[doc].first(), hash_ords[doc].first(), timestamps[doc].first())
        else {
            ids.push(None);
            continue;
        };
        // the routing hash's text, Uid-encoded
        let routing = es_codec::uid::decode_id(&hashes[hash as usize]);
        let hash = es_data::time_series::decode_routing_hash(&routing)?;
        ids.push(Some(es_data::time_series::synthetic_id(&tsids[tsid as usize], timestamp, hash)));
    }
    Ok(Some(ids))
}

/// ProvidedIdFieldMapper in Mode.COLUMNAR keeps `_id` in binary doc
/// values rather than a stored field: the _id of each document of a
/// segment that has them, by doc. None: the segment keeps no such values.
pub fn columnar_ids(handle: &SegmentHandle) -> Result<Option<Vec<Option<String>>>, BoxErr> {
    let has_binary_id = handle
        .fields
        .iter()
        .any(|f| f.name == "_id" && f.doc_values == core_codec_lucene::field_infos::DocValuesType::Binary);
    if !has_binary_id {
        return Ok(None);
    }
    Ok(handle.binary_dv_by_doc("_id")?.map(|ids| ids.into_iter().map(|uid| uid.map(|u| es_codec::uid::decode_id(&u))).collect()))
}

impl SegmentDocs {
    /// The nested documents of the block whose parent is `doc`.
    fn nested_before(&self, doc: i32) -> u32 {
        let mut first = doc;
        while first > 0 && !self.parent[first as usize - 1] {
            first -= 1;
        }
        (doc - first) as u32
    }

    fn ignored_of(&self, doc: usize) -> Vec<String> {
        self.ignored.as_ref().map(|by_doc| by_doc[doc].clone()).unwrap_or_default()
    }

    fn vectors_of(&self, mapping: &Mapping, doc: usize) -> Vec<VectorValue> {
        es_data::vector_value::doc_vectors(&|f| es_data::vector_value::nested_chain(mapping, f), &self.vectors, self.nested.as_ref(), doc)
    }
}

#[derive(Debug, Clone, Default)]
struct StoredDoc {
    routing: Option<String>,
    source: Vec<u8>,
    /// the other stored fields (_routing included), in stored order
    others: Vec<(String, StoredValue)>,
    /// why a synthetic source cannot be rebuilt (only a read of it fails)
    source_error: Option<SynthError>,
}

impl StoredDoc {
    fn source(&self) -> Result<Vec<u8>, EngineError> {
        match &self.source_error {
            None => Ok(self.source.clone()),
            Some(e) => Err(synth_error(e.clone())),
        }
    }
}

fn synth_error(e: SynthError) -> EngineError {
    match e {
        SynthError::Unsupported(reason) => EngineError::NotSupported(reason),
        SynthError::Corrupt(reason) => EngineError::Internal(format!("synthetic _source: {reason}")),
    }
}

pub struct Engine {
    shard_path: PathBuf,
    index_dir: PathBuf,
    mapping: Arc<Mapping>,
    /// the mapping the codec sees (set_mapping keeps it current)
    codec_mapping: Arc<RwLock<Arc<Mapping>>>,
    /// the mapping's per-field similarity (Mapping::similarity): the norms
    /// the indexing chain writes, and the similarity of the searchers of
    /// its readers (EngineConfig.getSimilarity)
    similarity: Option<Arc<core_codec_lucene::search::PerFieldSimilarity>>,
    settings: EngineSettings,
    primary_term: i64,
    translog: Translog,
    history_uuid: String,
    _lock: std::fs::File,

    // LocalCheckpointTracker (one writer: processed == persisted == max)
    max_seq_no: i64,
    processed_checkpoint: i64,
    max_unsafe_auto_id_timestamp: i64,
    /// maxSeenAutoIdTimestamp: the newest auto-generated id timestamp seen,
    /// unsafe or not (a recovering copy takes it from the primary)
    max_seen_auto_id_timestamp: i64,
    /// maxSeqNoOfUpdatesOrDeletes: the newest seq_no of an operation that
    /// replaced or deleted a document; at opening, the commit's and the
    /// translog's max seq_no (every operation may be one)
    max_seq_no_of_updates_or_deletes: i64,
    /// the _id the last index operation's parse derived (a time_series
    /// document's): a failure after the parse reports it
    /// (Engine.IndexResult's id)
    last_parsed_id: Option<String>,
    global_checkpoint: i64,
    /// LocalCheckpointTracker's persisted checkpoint: the operations the
    /// last translog fsync made durable (one writer: every one processed
    /// by then)
    persisted_checkpoint: i64,

    /// CombinedDeletionPolicy: the max_seq_no of the commit after the safe
    /// one (i64::MAX when the last commit is safe); a translog synced with
    /// a global checkpoint reaching it lets the safe commit move
    max_seq_no_of_next_safe_commit: i64,

    writer: IndexWriter,
    committed_local_checkpoint: i64,
    /// the local checkpoint of the safe commit (CombinedDeletionPolicy
    /// .updateRetentionPolicy: SoftDeletesPolicy's view of it)
    safe_commit_local_checkpoint: i64,
    /// the in-sync copies on other nodes, for the global checkpoint
    remote_copies_floor: RemoteCopiesFloor,
    internal_view: Arc<View>,
    external_view: Arc<View>,
    last_refreshed_checkpoint: i64,
    /// processed checkpoint at the last EXTERNAL refresh: every operation at
    /// or below it is searchable (RefreshListeners' last refreshed location)
    external_refreshed_checkpoint: i64,

    versions: HashMap<String, VersionValue>,
    vm: SafeAccess,
    /// IndexThrottle: the requests to throttle indexing (the indexing
    /// memory controller's), since when it is throttled, and the millis it
    /// was throttled before
    throttle_requests: u32,
    throttled_since: Option<Instant>,
    throttled_millis: i64,
    /// InternalEngine.trackTranslogLocation: switched on by the first
    /// realtime get that finds its id in the map without a location
    track_translog_location: bool,
    /// LiveVersionMap maps' minimum delete timestamp: deletes not yet through
    /// a refresh cannot be pruned
    min_unrefreshed_delete_time: i64,
    last_delete_prune: i64,
    clock: Instant,
    /// SoftDeletesPolicy
    min_retained_seq_no: i64,
    /// SoftDeletesPolicy.retentionLockCount
    history_retention_locks: usize,
    /// minimum retaining seq_no over the retention leases (set by the shard)
    min_lease_retaining_seq_no: i64,
    /// IndexShard's isTimeBasedIndex when the engine was configured (from
    /// the mapping then): picks the merge policy and the readers' leaf
    /// sorter
    time_based_merges: bool,
    last_flush: Instant,
    seg_cache: HashMap<String, Arc<SegmentDocs>>,
    live_cache: HashMap<(String, i64, i64), Arc<Vec<bool>>>,
    /// the force_merge_uuid of the last forced merge, carried into every
    /// later commit
    force_merge_uuid: Option<String>,
    /// the shard's statistics counters (IndexShard's metrics, shared with
    /// the shard and the actions that time operations)
    metrics: Arc<ShardMetrics>,
    /// ExternalReaderManager.isWarmedUp
    warmed_up: bool,
    /// what the translog recovery at open replayed
    translog_recovery: TranslogRecovery,
}

/// The figures of the translog recovery that opened an engine, as
/// IndexShard reports them in its RecoveryState.Translog.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TranslogRecovery {
    /// Translog.Snapshot.totalOperations of the recovery's snapshot
    pub total_operations: i32,
    /// the operations replayed (each one onOperationRecovered)
    pub recovered_operations: i32,
}

/// Commit user data in the order Lucene writes it: IndexWriter copies the
/// live commit data into a fresh java.util.HashMap.
fn hash_map_ordered(entries: Vec<(&str, String)>) -> Vec<(String, String)> {
    let keys: Vec<&str> = entries.iter().map(|(k, _)| *k).collect();
    hash_map_order(&keys).into_iter().map(|i| (entries[i].0.to_string(), entries[i].1.clone())).collect()
}

pub(crate) fn lock_index_dir(index_dir: &Path) -> Result<std::fs::File, BoxErr> {
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(index_dir.join(WRITE_LOCK))?;
    f.try_lock().map_err(|_| format!("Lock held by another program: {}", index_dir.join(WRITE_LOCK).display()))?;
    Ok(f)
}

/// Lucene.newSoftDeletesField()
fn soft_deletes_field() -> DocField {
    let mut f = DocField::new(SOFT_DELETES_FIELD);
    f.doc_value = Some(DocValue::Numeric(1));
    f
}

/// OCCNotSupportedException's message
pub const OCC_NOT_SUPPORTED: &str = "Optimistic concurrency control is not supported on indices with sequence numbers disabled";

fn version_conflict_no_doc(id: &str, if_seq_no: i64, if_term: i64) -> EngineError {
    EngineError::VersionConflict {
        reason: format!(
            "[{id}]: version conflict, required seqNo [{if_seq_no}], primary term [{if_term}]. but no document was found"
        ),
    }
}

fn version_conflict_seq_no(id: &str, if_seq_no: i64, if_term: i64, v: &VersionValue) -> EngineError {
    EngineError::VersionConflict {
        reason: format!(
            "[{id}]: version conflict, required seqNo [{if_seq_no}], primary term [{if_term}]. current document has seqNo [{}] and primary term [{}]",
            v.seq_no, v.term
        ),
    }
}

/// The compare-and-set checks of planIndexingAsPrimary /
/// planDeletionAsPrimary.
fn check_if_seq_no(id: &str, if_seq_no: Option<(i64, i64)>, current: Option<VersionValue>) -> Result<(), EngineError> {
    let Some((seq_no, term)) = if_seq_no else {
        return Ok(());
    };
    match current {
        Some(v) if !v.is_delete() => {
            if v.seq_no != seq_no || v.term != term {
                return Err(version_conflict_seq_no(id, seq_no, term, &v));
            }
            Ok(())
        }
        _ => Err(version_conflict_no_doc(id, seq_no, term)),
    }
}

impl Engine {
    /// Store.createEmpty + Translog.createEmptyTranslog +
    /// Store.associateIndexWithNewTranslog for a new empty shard copy, then
    /// open it. Leaves segments_2, translog-2.tlog and translog.ckp, as a
    /// new Elasticsearch shard does.
    pub fn create(
        shard_path: &Path,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
    ) -> Result<Engine, BoxErr> {
        let index_dir = shard_path.join(INDEX_DIR);
        std::fs::create_dir_all(&index_dir)?;
        {
            let _lock = lock_index_dir(&index_dir)?;
            for e in std::fs::read_dir(&index_dir)? {
                let name = e?.file_name().to_string_lossy().into_owned();
                if name != WRITE_LOCK {
                    std::fs::remove_file(index_dir.join(name))?;
                }
            }
            // createEmpty: an empty commit with fresh history
            let history = crate::uuids::random_base64_uuid();
            let mut data = vec![
                (HISTORY_UUID_KEY, history.clone()),
                (LOCAL_CHECKPOINT_KEY, NO_OPS_PERFORMED.to_string()),
                (MAX_SEQ_NO, NO_OPS_PERFORMED.to_string()),
                (MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID, "-1".to_string()),
                (ES_VERSION_KEY, ES_VERSION.to_string()),
            ];
            index_writer::write_commit_point(&index_dir, 1, 2, 0, &[], hash_map_ordered(data.clone()))?;
            let translog_uuid = Translog::create_empty(&shard_path.join(TRANSLOG_DIR), NO_OPS_PERFORMED, primary_term)?;
            data.push((TRANSLOG_UUID_KEY, translog_uuid));
            index_writer::write_commit_point(&index_dir, 2, 5, 0, &[], hash_map_ordered(data))?;
        }
        Self::open(shard_path, primary_term, mapping, settings)
    }

    /// StoreRecovery.addIndices: a writer on the empty `index_dir`
    /// (OpenMode.CREATE, no merges, soft deletes, the index's sort) adds
    /// the source shards' last commits (IndexWriter.addIndexes: their
    /// segments hard-linked or copied, under new names), a split deletes
    /// the documents `split_deletes` names in each added segment
    /// (ShardSplittingQuery, hard deletes), and the commit records the
    /// largest of the sources' maximum sequence numbers as both maximum
    /// and local checkpoint, so history after it can advance. Returns the
    /// files addIndexes copied (name, length).
    pub fn add_indices(
        index_dir: &Path,
        sources: &[&Path],
        max_seq_no: i64,
        max_unsafe_auto_id_timestamp: i64,
        mapping: Arc<Mapping>,
        settings: &EngineSettings,
        split_deletes: Option<&dyn Fn(&mut SegmentHandle) -> Result<Vec<i32>, BoxErr>>,
    ) -> Result<Vec<(String, i64)>, BoxErr> {
        es_codec::register_formats();
        std::fs::create_dir_all(index_dir)?;
        let lock = lock_index_dir(index_dir)?;
        let config = WriterConfig {
            soft_deletes_field: Some(SOFT_DELETES_FIELD.to_string()),
            retention_field: Some("_seq_no".to_string()),
            index_sort: settings.index_sort.clone(),
            parent_field: settings.parent_field.clone(),
            keep_commits: false,
        };
        let codec = Box::new(Es96Codec {
            compound: settings.compound,
            options: settings.codec,
            mapping: Arc::new(RwLock::new(mapping)),
        });
        let mut writer = IndexWriter::create(index_dir, codec, config)?;
        writer.add_indexes(sources)?;
        // StatsDirectoryWrapper: the files addIndexes copied, reported as
        // reused (setFileDetailsComplete)
        let mut copied = Vec::new();
        for e in std::fs::read_dir(index_dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name != WRITE_LOCK && !name.starts_with("segments") && !name.starts_with("pending_segments") {
                copied.push((name, e.metadata()?.len() as i64));
            }
        }
        if let Some(deletes) = split_deletes {
            let added: Vec<SegmentRef> = writer.segments().iter().map(|s| s.segment_ref()).collect();
            for r in added {
                let mut handle = SegmentHandle::open(index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)?;
                let docs = deletes(&mut handle)?;
                if !docs.is_empty() {
                    writer.delete_documents_hard(&r.name, &docs)?;
                }
            }
        }
        let data = vec![
            (MAX_SEQ_NO, max_seq_no.to_string()),
            (LOCAL_CHECKPOINT_KEY, max_seq_no.to_string()),
            (MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID, max_unsafe_auto_id_timestamp.to_string()),
            (ES_VERSION_KEY, ES_VERSION.to_string()),
        ];
        // NoMergePolicy keeps no fully deleted segment: a split drops the
        // segments none of whose documents route to its shard
        let mut keep_none = || i64::MAX;
        writer.commit(hash_map_ordered(data), &mut keep_none)?;
        drop(writer);
        drop(lock);
        Ok(copied)
    }

    /// StoreRecovery.bootstrap for a copy restored from a snapshot:
    /// Store.bootstrapNewHistory (a new history uuid, with the local
    /// checkpoint and max seq no of the restored commit), then
    /// Translog.createEmptyTranslog from that local checkpoint and
    /// Store.associateIndexWithNewTranslog. Each is a commit of a temporary
    /// appending writer (Lucene's default policy keeps only the last), with
    /// the commit's user data as a HashMap holds it.
    pub fn bootstrap_restored(shard_path: &Path, primary_term: i64, mapping: Arc<Mapping>, settings: &EngineSettings) -> Result<(), BoxErr> {
        es_codec::register_formats();
        let index_dir = shard_path.join(INDEX_DIR);
        let _lock = lock_index_dir(&index_dir)?;
        let config = WriterConfig {
            soft_deletes_field: Some(SOFT_DELETES_FIELD.to_string()),
            retention_field: Some("_seq_no".to_string()),
            index_sort: settings.index_sort.clone(),
            parent_field: settings.parent_field.clone(),
            keep_commits: false,
        };
        let codec = Box::new(Es96Codec {
            compound: settings.compound,
            options: settings.codec,
            mapping: Arc::new(RwLock::new(mapping)),
        });
        let (mut writer, commit) = IndexWriter::open(&index_dir, codec, config)?;
        let mut data: Vec<(String, String)> = commit.user_data.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let get = |data: &[(String, String)], k: &str| {
            data.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).ok_or_else(|| format!("commit has no [{k}] user data"))
        };
        let max_seq_no = get(&data, MAX_SEQ_NO)?;
        let local_checkpoint = get(&data, LOCAL_CHECKPOINT_KEY)?;
        let put = |data: &mut Vec<(String, String)>, k: &str, v: String| match data.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => data.push((k.to_string(), v)),
        };
        put(&mut data, HISTORY_UUID_KEY, crate::uuids::random_base64_uuid());
        put(&mut data, LOCAL_CHECKPOINT_KEY, local_checkpoint.clone());
        put(&mut data, MAX_SEQ_NO, max_seq_no);
        // nothing is buffered: no segment is dropped or merged
        let mut keep_all = || 0i64;
        let ordered = |data: &[(String, String)]| hash_map_ordered(data.iter().map(|(k, v)| (k.as_str(), v.clone())).collect());
        writer.commit(ordered(&data), &mut keep_all)?;
        let translog_uuid = Translog::create_empty(&shard_path.join(TRANSLOG_DIR), local_checkpoint.parse()?, primary_term)?;
        if get(&data, TRANSLOG_UUID_KEY).ok().as_deref() == Some(translog_uuid.as_str()) {
            return Err(format!("a new [{TRANSLOG_UUID_KEY}] can't be equal to existing one. got [{translog_uuid}]").into());
        }
        put(&mut data, TRANSLOG_UUID_KEY, translog_uuid);
        writer.commit(ordered(&data), &mut keep_all)?;
        Ok(())
    }

    /// Open an existing shard copy: last commit, translog recovery, then the
    /// post-recovery flush.
    pub fn open(
        shard_path: &Path,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
    ) -> Result<Engine, BoxErr> {
        // the formats the codec writes beside Lucene's (SPI)
        es_codec::register_formats();
        let index_dir = shard_path.join(INDEX_DIR);
        let lock = lock_index_dir(&index_dir)?;
        let config = WriterConfig {
            soft_deletes_field: Some(SOFT_DELETES_FIELD.to_string()),
            retention_field: Some("_seq_no".to_string()),
            index_sort: settings.index_sort.clone(),
            parent_field: settings.parent_field.clone(),
            // CombinedDeletionPolicy decides which commits go
            keep_commits: true,
        };
        let codec_mapping = Arc::new(RwLock::new(mapping.clone()));
        let codec =
            Box::new(Es96Codec { compound: settings.compound, options: settings.codec, mapping: codec_mapping.clone() });
        let (mut writer, commit) = IndexWriter::open(&index_dir, codec, config)?;
        let ud = &commit.user_data;
        let get = |k: &str| ud.get(k).cloned().ok_or_else(|| format!("commit has no [{k}] user data"));
        let translog_uuid = get(TRANSLOG_UUID_KEY)?;
        let history_uuid = get(HISTORY_UUID_KEY)?;
        let local_checkpoint: i64 = get(LOCAL_CHECKPOINT_KEY)?.parse()?;
        let max_seq_no: i64 = get(MAX_SEQ_NO)?.parse()?;
        let max_unsafe: i64 = get(MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID)?.parse()?;
        let min_retained: i64 = ud.get(MIN_RETAINED_SEQNO).map(|v| v.parse()).transpose()?.unwrap_or(0);
        let force_merge_uuid = ud.get(FORCE_MERGE_UUID_KEY).cloned();

        let translog = Translog::open(&shard_path.join(TRANSLOG_DIR), &translog_uuid, primary_term, local_checkpoint)?;
        let view = writer.current_view();
        let time_based_merges = crate::merge_policy::is_time_based(&mapping);
        let mut engine = Engine {
            shard_path: shard_path.to_path_buf(),
            index_dir,
            similarity: mapping.similarity().map(Arc::new),
            mapping,
            codec_mapping,
            settings,
            primary_term,
            translog,
            history_uuid,
            _lock: lock,
            max_seq_no,
            processed_checkpoint: local_checkpoint,
            max_unsafe_auto_id_timestamp: max_unsafe,
            max_seen_auto_id_timestamp: max_unsafe,
            max_seq_no_of_updates_or_deletes: max_seq_no,
            last_parsed_id: None,
            global_checkpoint: local_checkpoint,
            persisted_checkpoint: local_checkpoint,
            max_seq_no_of_next_safe_commit: i64::MAX,
            writer,
            committed_local_checkpoint: local_checkpoint,
            safe_commit_local_checkpoint: local_checkpoint,
            remote_copies_floor: RemoteCopiesFloor::None,
            internal_view: view.clone(),
            external_view: view,
            throttle_requests: 0,
            throttled_since: None,
            throttled_millis: 0,
            last_refreshed_checkpoint: local_checkpoint,
            external_refreshed_checkpoint: local_checkpoint,
            versions: HashMap::new(),
            vm: SafeAccess::default(),
            track_translog_location: false,
            min_unrefreshed_delete_time: i64::MAX,
            last_delete_prune: 0,
            clock: Instant::now(),
            min_retained_seq_no: min_retained,
            history_retention_locks: 0,
            min_lease_retaining_seq_no: i64::MAX,
            time_based_merges,
            last_flush: Instant::now(),
            seg_cache: HashMap::new(),
            live_cache: HashMap::new(),
            force_merge_uuid,
            metrics: Arc::new(ShardMetrics::default()),
            warmed_up: false,
            translog_recovery: TranslogRecovery::default(),
        };
        engine.load_versions()?;
        engine.recover_from_translog()?;
        Ok(engine)
    }

    /// ThreadPool.relativeTimeInMillis
    fn now_ms(&self) -> i64 {
        self.clock.elapsed().as_millis() as i64
    }

    /// Fill the version map with the live documents of the committed
    /// segments (deletes older than the commit are not remembered, as in
    /// Elasticsearch, whose map starts empty).
    fn load_versions(&mut self) -> Result<(), BoxErr> {
        let segments: Vec<(u64, SegmentRef)> =
            self.writer.segments().iter().map(|s| (s.ord, s.segment_ref())).collect();
        for (ord, r) in segments {
            let docs = self.segment_docs(&r)?;
            let seg = self.writer.segment(ord).expect("listed");
            for (id, list) in &docs.ids {
                for &doc in list {
                    if seg.is_live(doc) {
                        let d = doc as usize;
                        self.versions.insert(
                            id.clone(),
                            VersionValue {
                                version: docs.version[d],
                                seq_no: docs.seq_no[d],
                                term: docs.term[d],
                                loc: Some(DocAddress { segment: ord, doc }),
                                nested: docs.nested_before(doc),
                                time: 0,
                                tlog: None,
                            },
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// InternalEngine.recoverFromTranslogInternal (LOCAL_TRANSLOG_RECOVERY):
    /// operations are applied as on a replica (planIndexingAsNonPrimary /
    /// planDeletionAsNonPrimary): an id the version map knows, live or
    /// deleted, is soft-updated, any other is added.
    fn recover_from_translog(&mut self) -> Result<(), BoxErr> {
        let from = self.processed_checkpoint + 1;
        let total_operations = self.translog.snapshot_total_operations(from, i64::MAX)?;
        let ops = self.translog.snapshot(from, i64::MAX)?;
        self.translog_recovery = TranslogRecovery { total_operations, recovered_operations: ops.len() as i32 };
        for op in ops {
            let seq_no = op.seq_no();
            // the opening's maxSeqNoOfUpdatesOrDeletes covers the translog
            self.max_seq_no_of_updates_or_deletes = self.max_seq_no_of_updates_or_deletes.max(seq_no);
            match op {
                Operation::Index { uid, seq_no, primary_term, version, source, routing, auto_generated_id_timestamp } => {
                    let id = es_codec::uid::decode_id(&uid);
                    let seq = SeqNos { version, seq_no, primary_term };
                    // the id without a slice-enabled index's slice
                    let user_id = self.user_id_of(&id).to_string();
                    let parsed = parse_routed_document(&self.mapping, Some(&user_id), routing.as_deref(), &source, &seq)
                        .map_err(|e| format!("translog replay of [{id}]: {}: {}", e.error_type, e.reason))?;
                    // the mapping update of an operation is persisted before
                    // the operation is written, so a replay never needs one
                    if parsed.dynamic_update.is_some() {
                        return Err(format!("translog replay of [{id}]: the operation needs a mapping update").into());
                    }
                    let block = parsed.into_block();
                    let nested = block.len() as u32 - 1;
                    // planIndexingAsNonPrimary: the replayed operations are at or
                    // below maxSeqNoOfUpdatesOrDeletes (the translog's max), so
                    // each one is compared against the document in safe access
                    self.vm.enforce();
                    let addr = match self.versions.get(&id).copied() {
                        Some(v) => self.writer.soft_update_documents(v.prior(), &block, &self.norms())?,
                        None => self.writer.add_documents(&block, &self.norms())?,
                    };
                    self.put_index(
                        id,
                        VersionValue { version, seq_no, term: primary_term, loc: Some(addr), nested, time: 0, tlog: None },
                    );
                    if auto_generated_id_timestamp != UNSET_AUTO_GENERATED_TIMESTAMP {
                        self.max_unsafe_auto_id_timestamp = self.max_unsafe_auto_id_timestamp.max(auto_generated_id_timestamp);
                        self.max_seen_auto_id_timestamp = self.max_seen_auto_id_timestamp.max(auto_generated_id_timestamp);
                    }
                }
                Operation::Delete { uid, seq_no, primary_term, version } => {
                    let id = es_codec::uid::decode_id(&uid);
                    let mut fields = delete_tombstone_in(&self.mapping, &id, &SeqNos { version, seq_no, primary_term })
                        .map_err(|e| format!("translog replay of the delete of [{id}]: {}", e.reason))?;
                    fields.push(soft_deletes_field());
                    self.vm.enforce();
                    match self.versions.get(&id).copied() {
                        Some(v) => self.writer.soft_update_documents(v.prior(), &[fields], &self.norms())?,
                        None => self.writer.add_document(&fields, &self.norms())?,
                    };
                    self.put_delete(id, version, seq_no, primary_term);
                }
                Operation::NoOp { seq_no, primary_term, reason } => {
                    self.add_noop_tombstone(seq_no, primary_term, &reason)?;
                }
            }
            // markSeqNoAsProcessed: the snapshot is in seq_no order
            self.max_seq_no = self.max_seq_no.max(seq_no);
            self.processed_checkpoint = self.processed_checkpoint.max(seq_no);
        }
        self.global_checkpoint = self.processed_checkpoint;
        self.persisted_checkpoint = self.processed_checkpoint;
        self.translog.set_global_checkpoint(self.global_checkpoint);
        self.flush(false)?;
        self.translog.trim_unreferenced_readers()?;
        Ok(())
    }

    /// What the translog recovery at open replayed.
    pub fn translog_recovery(&self) -> TranslogRecovery {
        self.translog_recovery
    }

    /// The shard's statistics counters.
    pub fn metrics(&self) -> &Arc<ShardMetrics> {
        &self.metrics
    }

    /// The mapping the engine indexes with.
    pub fn mapping(&self) -> &Arc<Mapping> {
        &self.mapping
    }

    /// The views of the internal and the external reader managers, which
    /// the statistics read (docStats and segmentsStats).
    pub fn reader_views(&self) -> (&Arc<View>, &Arc<View>) {
        (&self.internal_view, &self.external_view)
    }

    /// Translog.stats
    pub fn translog_stats(&self) -> crate::translog::TranslogFigures {
        self.translog.stats()
    }

    /// InternalEngine's maxUnsafeAutoIdTimestamp, as segmentsStats reports
    /// it.
    pub fn max_unsafe_auto_id_timestamp(&self) -> i64 {
        self.max_unsafe_auto_id_timestamp
    }

    /// getMaxSeenAutoIdTimestamp
    pub fn max_seen_auto_id_timestamp(&self) -> i64 {
        self.max_seen_auto_id_timestamp
    }

    /// getMaxSeqNoOfUpdatesOrDeletes
    pub fn max_seq_no_of_updates_or_deletes(&self) -> i64 {
        self.max_seq_no_of_updates_or_deletes
    }

    pub fn shard_path(&self) -> &Path {
        &self.shard_path
    }

    pub fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    pub fn primary_term(&self) -> i64 {
        self.primary_term
    }

    pub fn max_seq_no(&self) -> i64 {
        self.max_seq_no
    }

    pub fn local_checkpoint(&self) -> i64 {
        self.processed_checkpoint
    }

    pub fn global_checkpoint(&self) -> i64 {
        self.global_checkpoint
    }

    pub fn history_uuid(&self) -> &str {
        &self.history_uuid
    }

    pub fn translog_uuid(&self) -> &str {
        self.translog.uuid()
    }

    pub fn set_min_lease_retaining_seq_no(&mut self, v: i64) {
        self.min_lease_retaining_seq_no = v;
    }

    fn view(&self, scope: Scope) -> &Arc<View> {
        match scope {
            Scope::Internal => &self.internal_view,
            Scope::External => &self.external_view,
        }
    }

    /// Number of live documents visible to `scope`.
    pub fn doc_count(&self, scope: Scope) -> usize {
        self.view(scope).num_docs as usize
    }

    /// Highest sequence number known to be searchable (EXTERNAL scope).
    pub fn external_refreshed_checkpoint(&self) -> i64 {
        self.external_refreshed_checkpoint
    }

    /// InternalEngine.refreshNeeded: the external reader is not current.
    pub fn has_pending_refresh(&self) -> bool {
        !self.writer.is_current(&self.external_view)
    }

    pub fn open_reader(&self, scope: Scope) -> Result<IndexReader, BoxErr> {
        let mut reader = self.writer.open_reader(self.view(scope))?;
        // EngineConfig.leafSorter: a time-based index's readers sort their
        // segments by their latest @timestamp
        if self.time_based_merges {
            reader.sort_leaves(crate::merge_policy::timeseries_leaf_key)?;
        }
        reader.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
        reader.set_knn_resolver(es_codec::flat_vectors::knn_resolver);
        reader.similarity = self.similarity.clone();
        Ok(reader)
    }

    /// getVersionForWrite: an unsafe map is made safe by an internal
    /// refresh ("unsafe_version_map") before it is read.
    fn make_safe_for_write(&mut self) -> Result<(), EngineError> {
        if self.vm.is_unsafe() {
            self.refresh(Scope::Internal)?;
            self.vm.enforce();
        }
        Ok(())
    }

    /// resolveDocVersion: the version map entry, a delete older than
    /// index.gc_deletes counting as not found.
    fn resolve_doc_version(&mut self, id: &str) -> Result<Option<VersionValue>, EngineError> {
        self.make_safe_for_write()?;
        let Some(v) = self.versions.get(id).copied() else {
            return Ok(None);
        };
        if v.is_delete() && self.now_ms() - v.time > self.settings.gc_deletes_ms {
            return Ok(None);
        }
        Ok(Some(v))
    }

    /// mayHaveBeenIndexedBefore on the primary (requests are never retries
    /// here: there is no replication to retry): an auto-generated id is
    /// fresh unless its timestamp is at or below the newest unsafe one.
    fn may_have_been_indexed_before(&self, auto_generated_id_timestamp: i64) -> bool {
        self.max_unsafe_auto_id_timestamp >= auto_generated_id_timestamp
    }

    /// LiveVersionMap.maybePutIndexUnderLock: outside safe access the entry
    /// is not kept by Elasticsearch (any tombstone of the id is dropped) and
    /// the map turns unsafe. This engine keeps the entry either way.
    fn put_index(&mut self, id: String, v: VersionValue) {
        if self.vm.safe_access_mode() {
            self.vm.put_current(&id);
        } else {
            self.vm.current_unsafe = true;
        }
        self.versions.insert(id, v);
    }

    /// One bulk item on the primary.
    pub fn write(&mut self, op: &WriteOp) -> Result<WriteResult, EngineError> {
        match op {
            WriteOp::Index(op) => self.index(op).map(|r| WriteResult {
                id: r.id,
                version: r.version,
                seq_no: r.seq_no,
                primary_term: r.primary_term,
                result: if r.created { DocResult::Created } else { DocResult::Updated },
            }),
            WriteOp::Delete(op) => self.delete(op).map(|r| WriteResult {
                id: op.id.to_string(),
                version: r.version,
                seq_no: r.seq_no,
                primary_term: r.primary_term,
                result: if r.found { DocResult::Deleted } else { DocResult::NotFound },
            }),
        }
    }

    /// The mapping later operations parse with (MapperService.merge applied
    /// a mapping update).
    pub fn set_mapping(&mut self, mapping: Arc<Mapping>) {
        *self.codec_mapping.write().unwrap_or_else(|e| e.into_inner()) = mapping.clone();
        self.similarity = mapping.similarity().map(Arc::new);
        self.mapping = mapping;
    }

    /// The norms of the documents it indexes: each field's similarity's.
    fn norms(&self) -> impl Fn(&str, IndexOptions, &InvertState) -> i64 + 'static {
        let similarity = self.similarity.clone();
        move |field, options, state| es_data::document::similarity_norm(similarity.as_deref(), field, options, state)
    }

    /// InternalEngine.index for an operation on the primary.
    pub fn index(&mut self, op: &IndexOp) -> Result<IndexResult, EngineError> {
        // IndexShard.prepareIndex: parse before any sequence number is used;
        // the metadata values are filled in once assigned (updateSeqID)
        let placeholder = SeqNos { version: 1, seq_no: UNASSIGNED_SEQ_NO, primary_term: self.primary_term };
        self.last_parsed_id = None;
        let _ = es_data::analysis_filters::take_failure();
        let mut parsed = match op.templates {
            Some(t) => parse_request_document(&self.mapping, op.id, op.routing, op.source, &placeholder, t),
            None => parse_routed_document(&self.mapping, op.id, op.routing, op.source, &placeholder),
        }
        .map_err(EngineError::Document)?;
        // the fields are analyzed as the document is parsed here; in
        // Lucene's inversion a failing analysis script throws out of
        // addDocument, once the operation has its seq_no
        let analysis_failure = es_data::analysis_filters::take_failure();
        // IndexShard.applyIndexOperation returns before the engine sees an
        // operation whose parse produced a dynamic mappings update
        if let Some(update) = parsed.dynamic_update.take() {
            return Err(EngineError::MappingUpdateRequired(update));
        }
        // Engine.Index names the parsed document's id; its uid is the
        // compound of id and slice in a slice-enabled index
        let user_id = std::mem::take(&mut parsed.id);
        let id = self.uid_key(&user_id, op.routing)?;
        let description = std::mem::take(&mut parsed.description);
        self.last_parsed_id = Some(user_id.clone());
        let mut block = parsed.into_block();
        let nested = block.len() as u32 - 1;

        // planIndexingAsPrimary: an append with a fresh auto-generated id
        // skips the version lookup (optimizedAppendOnly)
        let auto_id = op.auto_generated_id_timestamp != UNSET_AUTO_GENERATED_TIMESTAMP;
        let optimize_append_only = auto_id && !self.may_have_been_indexed_before(op.auto_generated_id_timestamp);
        if auto_id {
            // updateAutoIdTimestamp(timestamp, unsafe: false)
            self.max_seen_auto_id_timestamp = self.max_seen_auto_id_timestamp.max(op.auto_generated_id_timestamp);
        }
        // planIndexingAsPrimaryWithVersion: compare-and-set is refused
        // where sequence numbers are disabled
        if !optimize_append_only && self.mapping.seq_no_disabled && op.if_seq_no.is_some() {
            return Err(EngineError::OccNotSupported);
        }
        let current = if optimize_append_only {
            None
        } else {
            self.vm.enforce();
            self.resolve_doc_version(&id)?
        };
        let current_version = current.map_or(NOT_FOUND, |v| v.version);
        let not_found_or_deleted = current.is_none_or(|v| v.is_delete());
        check_if_seq_no(&id, op.if_seq_no, current)?;
        // IndexRequest.opType(CREATE): an INTERNAL write expecting
        // MATCH_DELETED
        let expected = if op.op_type == OpType::Create { MATCH_DELETED } else { op.version };
        if op.version_type.is_version_conflict_for_writes(current_version, expected, not_found_or_deleted) {
            let explanation = op.version_type.explain_conflict_for_writes(current_version, expected);
            // ParsedDocument.documentDescription
            return Err(EngineError::VersionConflict { reason: format!("{description}: version conflict, {explanation}") });
        }
        // canOptimizeAddDocument ? 1 : versionType.updateVersion
        let version = if auto_id { 1 } else { op.version_type.update_version(current_version, expected) };

        let seq_no = self.max_seq_no + 1;
        // advanceMaxSeqNoOfUpdatesOnPrimary unless the plan appends
        if !not_found_or_deleted {
            self.max_seq_no_of_updates_or_deletes = self.max_seq_no_of_updates_or_deletes.max(seq_no);
        }
        // ParsedDocument.updateSeqID and version.setLongValue: the nested
        // documents share the root's fields
        for doc in &mut block {
            set_seq_id(doc, version, seq_no, self.primary_term);
        }
        if let Some(e) = analysis_failure {
            // a document failure: a no-op whose reason is the failure's
            // toString() (Throwable's: the class, then the message)
            let class = match &e {
                es_data::analysis::AnalysisError::Rendered { kind, .. } if kind == "number_format_exception" => {
                    "java.lang.NumberFormatException"
                }
                // an annotated_text value's markup (AnnotatedText.parse)
                es_data::analysis::AnalysisError::Rendered { kind, .. } if kind == "parse_exception" => {
                    "org.elasticsearch.ElasticsearchParseException"
                }
                es_data::analysis::AnalysisError::IllegalArgument(_) => "java.lang.IllegalArgumentException",
                _ => "org.elasticsearch.script.ScriptException",
            };
            let reason = format!("{class}: {}", e.reason());
            self.add_noop_tombstone(seq_no, self.primary_term, &reason)?;
            self.translog.add(&Operation::NoOp { seq_no, primary_term: self.primary_term, reason })?;
            self.advance(seq_no);
            return Err(EngineError::Analysis(e));
        }
        // useLuceneUpdateDocument = !currentNotFoundOrDeleted
        let added = if not_found_or_deleted {
            self.writer.add_documents(&block, &self.norms())
        } else {
            self.writer.soft_update_documents(current.and_then(VersionValue::prior), &block, &self.norms())
        };
        let addr = match added {
            Ok(a) => a,
            Err(e) => {
                // a Lucene-level failure after the seq_no was assigned: a
                // no-op whose reason is the failure's toString()
                let reason = format!("java.lang.IllegalArgumentException: {e}");
                self.add_noop_tombstone(seq_no, self.primary_term, &reason)?;
                self.translog.add(&Operation::NoOp { seq_no, primary_term: self.primary_term, reason })?;
                self.advance(seq_no);
                let caused_by = core_codec_lucene::indexing_chain::immense_term_cause(&e).map(|cause| {
                    Box::new(DocError {
                        error_type: "max_bytes_length_exceeded_exception".into(),
                        reason: cause.to_string(),
                        caused_by: None,
                        java: true,
                        parse_location: None,
                        metadata: Vec::new(),
                    })
                });
                return Err(EngineError::Document(DocError {
                    error_type: "illegal_argument_exception".into(),
                    reason: e,
                    caused_by,
                    java: true,
                    parse_location: None,
                    metadata: Vec::new(),
                }));
            }
        };
        let location = self.translog.add(&Operation::Index {
            uid: es_codec::uid::encode_id(&id),
            seq_no,
            primary_term: self.primary_term,
            version,
            source: op.source.to_vec(),
            routing: op.routing.map(str::to_string),
            auto_generated_id_timestamp: op.auto_generated_id_timestamp,
        })?;
        let tlog = self.track_translog_location.then_some(location);
        self.put_index(id.clone(), VersionValue { version, seq_no, term: self.primary_term, loc: Some(addr), nested, time: 0, tlog });
        self.advance(seq_no);
        Ok(IndexResult { id: user_id, version, seq_no, primary_term: self.primary_term, created: not_found_or_deleted })
    }

    /// The key of document `id` in the version map, the translog and the
    /// _id terms (Engine.Operation.uid, as a string): `id#slice` in a
    /// slice-enabled index (Uid.create), else the id.
    pub fn uid_key(&self, id: &str, routing: Option<&str>) -> Result<String, EngineError> {
        if !self.mapping.slice_enabled {
            return Ok(id.to_string());
        }
        match routing {
            Some(slice) if !slice.is_empty() => Ok(es_data::slice::compound_id(id, slice)),
            Some(_) => Err(EngineError::Document(es_data::document::DocError::iae(
                "slice must not be empty for compound _id encoding",
            ))),
            None => Err(EngineError::Document(es_data::document::DocError::iae(
                "unable to create _id as slice is enabled but slice is null",
            ))),
        }
    }

    /// The id of a uid key (Uid.fromTerm(term, sliceEnabled).id()).
    fn user_id_of<'k>(&self, key: &'k str) -> &'k str {
        if self.mapping.slice_enabled {
            es_data::slice::split_compound(key).0
        } else {
            key
        }
    }

    /// The _id the last index operation's parse derived, if it parsed (the
    /// id of its result, failed or not).
    pub fn take_parsed_id(&mut self) -> Option<String> {
        self.last_parsed_id.take()
    }

    /// InternalEngine.delete for an operation on the primary.
    pub fn delete(&mut self, op: &DeleteOp) -> Result<DeleteResult, EngineError> {
        // planDeletionAsPrimary: compare-and-set is refused where sequence
        // numbers are disabled
        if self.mapping.seq_no_disabled && op.if_seq_no.is_some() {
            return Err(EngineError::OccNotSupported);
        }
        let key = self.uid_key(op.id, op.routing)?;
        self.vm.enforce();
        // planDeletionAsPrimary
        let current = self.resolve_doc_version(&key)?;
        let current_version = current.map_or(NOT_FOUND, |v| v.version);
        let currently_deleted = current.is_none_or(|v| v.is_delete());
        check_if_seq_no(op.id, op.if_seq_no, current)?;
        if op.version_type.is_version_conflict_for_writes(current_version, op.version, currently_deleted) {
            let explanation = op.version_type.explain_conflict_for_writes(current_version, op.version);
            return Err(EngineError::VersionConflict { reason: format!("[{}]: version conflict, {explanation}", op.id) });
        }
        let version = op.version_type.update_version(current_version, op.version);
        let seq_no = self.max_seq_no + 1;
        // advanceMaxSeqNoOfDeletesOnPrimary
        self.max_seq_no_of_updates_or_deletes = self.max_seq_no_of_updates_or_deletes.max(seq_no);

        // deleteInLucene: the tombstone, soft-updating a live document
        let mut fields = delete_tombstone_in(&self.mapping, &key, &SeqNos { version, seq_no, primary_term: self.primary_term })
            .map_err(EngineError::Document)?;
        fields.push(soft_deletes_field());
        let added = if currently_deleted {
            self.writer.add_document(&fields, &self.norms())
        } else {
            self.writer.soft_update_documents(current.and_then(VersionValue::prior), &[fields], &self.norms())
        };
        added.map_err(|e| {
            EngineError::Internal(format!(
                "delete id[{}] origin [PRIMARY] seq#[{seq_no}] failed at the document level: {e}",
                op.id
            ))
        })?;
        self.put_delete(key.clone(), version, seq_no, self.primary_term);
        self.translog.add(&Operation::Delete {
            uid: es_codec::uid::encode_id(&key),
            seq_no,
            primary_term: self.primary_term,
            version,
        })?;
        self.advance(seq_no);
        self.maybe_prune_deletes();
        Ok(DeleteResult { version, seq_no, primary_term: self.primary_term, found: !currently_deleted })
    }

    /// LiveVersionMap.putDeleteUnderLock: a tombstone, and the id leaves the
    /// current lookup
    fn put_delete(&mut self, id: String, version: i64, seq_no: i64, term: i64) {
        let time = self.now_ms();
        self.vm.remove_current(&id);
        self.versions.insert(id, VersionValue { version, seq_no, term, loc: None, nested: 0, time, tlog: None });
        self.min_unrefreshed_delete_time = self.min_unrefreshed_delete_time.min(time);
    }

    /// applyNoOpToLucene: ParsedDocument.noopTombstone with version 1.
    fn add_noop_tombstone(&mut self, seq_no: i64, primary_term: i64, reason: &str) -> Result<(), EngineError> {
        let mut fields = noop_tombstone(&self.mapping, reason, seq_no, primary_term);
        fields.push(soft_deletes_field());
        self.writer
            .add_document(&fields, &self.norms())
            .map_err(|e| EngineError::Internal(format!("no-op seq#[{seq_no}] failed at document level: {e}")))?;
        Ok(())
    }

    fn advance(&mut self, seq_no: i64) {
        self.max_seq_no = self.max_seq_no.max(seq_no);
        // single writer: every seq_no below is processed already
        self.processed_checkpoint = seq_no;
        // no replicas: with request durability the global checkpoint
        // follows the local one (the request's fsync persists it before
        // it answers); with async durability it follows the persisted
        // checkpoint, as replication actions report it
        // (update_global_checkpoint_on_primary)
        if !self.settings.async_durability {
            self.global_checkpoint = self.processed_checkpoint;
            self.translog.set_global_checkpoint(self.global_checkpoint);
        }
    }

    /// InternalEngine.maybePruneDeletes: at most every gc_deletes / 4.
    fn maybe_prune_deletes(&mut self) {
        if (self.now_ms() - self.last_delete_prune) as f64 > self.settings.gc_deletes_ms as f64 * 0.25 {
            self.prune_deleted_tombstones();
        }
    }

    /// InternalEngine.pruneDeletedTombstones / LiveVersionMap.pruneTombstones
    fn prune_deleted_tombstones(&mut self) {
        let now = self.now_ms();
        let max_timestamp_to_prune = now - self.settings.gc_deletes_ms;
        let max_seq_no_to_prune = self.processed_checkpoint;
        let min_unrefreshed = self.min_unrefreshed_delete_time;
        self.versions.retain(|_, v| {
            !(v.is_delete() && v.time < max_timestamp_to_prune && v.seq_no <= max_seq_no_to_prune && v.time < min_unrefreshed)
        });
        self.last_delete_prune = now;
    }

    /// IndexShard.sync: fsync the translog (once per request with request
    /// durability, on the sync interval with async durability); the
    /// operations written so far are persisted.
    pub fn sync_translog(&mut self) -> Result<(), EngineError> {
        self.translog.sync()?;
        self.persisted_checkpoint = self.processed_checkpoint;
        self.revisit_deletion_policy_on_translog_synced()?;
        Ok(())
    }

    /// InternalEngine.revisitIndexDeletionPolicyOnTranslogSynced: a
    /// global checkpoint now persisted past the next commit's max_seq_no
    /// moves the safe commit (IndexWriter.deleteUnusedFiles revisits the
    /// policy); the translog then lets go of what no commit needs.
    fn revisit_deletion_policy_on_translog_synced(&mut self) -> Result<(), EngineError> {
        if self.max_seq_no_of_next_safe_commit <= self.translog.last_synced_global_checkpoint() {
            self.on_commit();
        }
        self.translog.trim_unreferenced_readers()?;
        Ok(())
    }

    /// CombinedDeletionPolicy.onCommit over the kept commits: the safe
    /// commit is the newest whose max_seq_no the translog's last synced
    /// global checkpoint covers (a commit of another translog ends the
    /// search; with none, the oldest); the commits before it go, and the
    /// translog and soft-deletes retention follow its local checkpoint.
    fn on_commit(&mut self) {
        let gcp = self.translog.last_synced_global_checkpoint();
        let commits = self.writer.commit_user_data();
        let seq_no = |c: &std::collections::BTreeMap<String, String>, key: &str| -> i64 {
            c.get(key).and_then(|v| v.parse().ok()).unwrap_or(NO_OPS_PERFORMED)
        };
        let expected = commits.last().and_then(|c| c.get(TRANSLOG_UUID_KEY)).cloned();
        let mut kept = 0;
        for i in (0..commits.len()).rev() {
            if commits[i].get(TRANSLOG_UUID_KEY) != expected.as_ref() {
                kept = i + 1;
                break;
            }
            if seq_no(commits[i], MAX_SEQ_NO) <= gcp {
                kept = i;
                break;
            }
        }
        let safe_local_checkpoint = seq_no(commits[kept], LOCAL_CHECKPOINT_KEY);
        self.max_seq_no_of_next_safe_commit =
            if kept + 1 == commits.len() { i64::MAX } else { seq_no(commits[kept + 1], MAX_SEQ_NO) };
        self.writer.delete_commits_before(kept);
        // updateRetentionPolicy
        self.safe_commit_local_checkpoint = safe_local_checkpoint;
        self.translog.set_local_checkpoint_of_safe_commit(safe_local_checkpoint);
    }

    /// IndexShard.isSyncNeeded
    pub fn translog_sync_needed(&self) -> bool {
        self.translog.sync_needed()
    }

    /// ReplicationOperation.updateCheckPoints on the only copy at the end
    /// of a replication action (a write, refresh or flush shard request,
    /// a retention lease or global checkpoint sync): the tracker takes
    /// the persisted local checkpoint, and the global checkpoint
    /// (ReplicationTracker.updateGlobalCheckpointOnPrimary) only moves
    /// forward. With request durability it is there already.
    pub fn update_global_checkpoint_on_primary(&mut self) {
        // ReplicationTracker.computeGlobalCheckpoint: the lowest local
        // checkpoint of the in-sync copies, this one's being its persisted
        // checkpoint; unchanged while a copy's is unknown
        let computed = match self.remote_copies_floor {
            RemoteCopiesFloor::None => self.persisted_checkpoint,
            RemoteCopiesFloor::Unknown => return,
            RemoteCopiesFloor::At(floor) => self.persisted_checkpoint.min(floor),
        };
        if computed > self.global_checkpoint {
            self.global_checkpoint = computed;
            self.translog.set_global_checkpoint(self.global_checkpoint);
        }
    }

    /// What the in-sync copies on other nodes allow the global checkpoint
    /// (replication_tracker.rs).
    pub fn set_remote_copies_floor(&mut self, floor: RemoteCopiesFloor) {
        self.remote_copies_floor = floor;
        self.update_global_checkpoint_on_primary();
    }

    /// CombinedDeletionPolicy.getSafeCommitInfo: the safe commit's local
    /// checkpoint and SegmentInfos.totalMaxDoc.
    pub fn safe_commit_info(&self) -> (i64, i64) {
        let docs = self.writer.oldest_commit_info().map(|(_, d)| d).unwrap_or(0);
        (self.safe_commit_local_checkpoint, docs)
    }

    /// IndexShard.onSettingsChanged for the translog settings: the flush
    /// and roll thresholds are read at the next check, the durability at
    /// the next operation.
    pub fn set_translog_settings(&mut self, s: &crate::translog_settings::TranslogSettings) {
        self.settings.apply_translog(s);
    }

    /// IndexShard.onSettingsChanged for the merge scheduler:
    /// MergeSchedulerConfig.setAutoThrottle.
    pub fn set_auto_throttle(&mut self, auto_throttle: bool) {
        self.settings.auto_throttle = auto_throttle;
    }

    /// MergeSchedulerConfig.isAutoThrottle
    pub fn auto_throttle(&self) -> bool {
        self.settings.auto_throttle
    }

    /// Whether the translog is synced on an interval rather than per
    /// request (index.translog.durability: async).
    pub fn async_durability(&self) -> bool {
        self.settings.async_durability
    }

    /// GlobalCheckpointSyncAction.maybeSyncTranslog on the primary: with
    /// request durability, a global checkpoint the translog has not
    /// persisted yet is synced
    pub fn sync_global_checkpoint_to_translog(&mut self) -> Result<(), EngineError> {
        if !self.settings.async_durability && self.translog.last_synced_global_checkpoint() < self.global_checkpoint {
            self.sync_translog()?;
        }
        Ok(())
    }

    /// IndexShard.maybeSyncGlobalCheckpoint on the only copy: with async
    /// durability a global checkpoint behind the max seq_no is synced
    /// (GlobalCheckpointSyncAction leaves an async translog alone; the
    /// action's updateCheckPoints moves the global checkpoint).
    pub fn maybe_sync_global_checkpoint(&mut self) {
        if self.settings.async_durability && self.global_checkpoint < self.max_seq_no {
            self.update_global_checkpoint_on_primary();
        }
    }

    /// InternalEngine.refresh(source, scope). Returns whether the scope's
    /// reader changed.
    pub fn refresh(&mut self, scope: Scope) -> Result<bool, EngineError> {
        // RefreshMetricUpdater: beforeRefresh takes the time, afterRefresh
        // counts the refresh whether or not it opened a reader or failed
        let started = Instant::now();
        let result = self.refresh_readers(scope);
        self.metrics.refreshed(started.elapsed(), scope == Scope::External);
        result
    }

    fn refresh_readers(&mut self, scope: Scope) -> Result<bool, EngineError> {
        let pending_checkpoint = self.processed_checkpoint;
        let mut changed = false;
        let (gcp, lease, lcp) = (self.global_checkpoint, self.min_lease_retaining_seq_no, self.safe_commit_local_checkpoint);
        let locked = self.history_retention_locks > 0;
        let floor = &mut self.min_retained_seq_no;
        let mut min_retained = || advance_min_retained(floor, gcp, lease, lcp, locked);
        let opened = self.writer.get_reader(&self.internal_view, &mut min_retained);
        // a sorted flush renumbered the buffered documents
        self.apply_merge_remaps(&[]);
        if let Some(view) = opened? {
            self.internal_view = view;
            changed = true;
        }
        // getReader ends with maybeMerge(FULL_FLUSH) when it flushed changes
        // (or a commit before it did): the merges land after the reader
        // was opened, as a background merge does
        self.run_pending_merges();
        if scope == Scope::External {
            changed = !Arc::ptr_eq(&self.external_view, &self.internal_view);
            let warm = changed || !self.warmed_up;
            self.external_view = self.internal_view.clone();
            if warm {
                // ExternalReaderManager hands a new reader (or the first
                // one) to the warmer before searches see it
                self.warmed_up = true;
                let started = Instant::now();
                self.warm_global_ordinals();
                self.metrics.warmed(started.elapsed());
            }
            self.external_refreshed_checkpoint = self.external_refreshed_checkpoint.max(pending_checkpoint);
        }
        self.last_refreshed_checkpoint = self.last_refreshed_checkpoint.max(pending_checkpoint);
        // LiveVersionMap.beforeRefresh/afterRefresh: the maps holding the
        // deletes made so far are gone once the reader includes them
        self.min_unrefreshed_delete_time = i64::MAX;
        self.vm.rotate();
        if changed {
            // the replaced reader is closed: its files are released
            self.drop_stale_caches();
            self.writer.delete_unreferenced_files();
        }
        self.maybe_prune_deletes();
        Ok(changed)
    }

    /// IndexWriter.maybeMerge(FULL_FLUSH, ...) after a reader open or a
    /// commit that flushed documents or applied deletes. Elasticsearch's
    /// merge scheduler runs these merges on its merge threads, finishing
    /// after the call that triggered them; here they run at once. As on a
    /// merge thread, a failure does not fail the triggering call: a merge
    /// this node cannot write yet is reported and its segments are not
    /// offered again.
    fn run_pending_merges(&mut self) {
        if !self.writer.take_merge_pending() {
            return;
        }
        let policy = crate::merge_policy::EsMergePolicy::new(self.time_based_merges)
            .with_synthetic_recovery_source(self.mapping.source.mode.rebuilt() && self.mapping.source.synthetic_recovery)
            .with_seq_no_pruning(self.mapping.seq_no_disabled && self.mapping.seq_no_doc_values_only);
        let mapping = self.mapping.clone();
        let schema = |name: &str| es_data::document::mapped_vector_schema(&mapping, name);
        let (gcp, lease, lcp) = (self.global_checkpoint, self.min_lease_retaining_seq_no, self.safe_commit_local_checkpoint);
        let locked = self.history_retention_locks > 0;
        let floor = &mut self.min_retained_seq_no;
        let mut min_retained = || advance_min_retained(floor, gcp, lease, lcp, locked);
        let mut remaps = Vec::new();
        let merged = self.writer.maybe_merge(&policy, &schema, &mut min_retained, &mut remaps, false);
        self.apply_merge_remaps(&remaps);
        if let Err(e) = merged {
            eprintln!("[{}] merge skipped: {e}", self.index_dir.display());
        }
    }

    fn drop_stale_caches(&mut self) {
        let mut names: HashSet<String> = self.writer.segments().iter().map(|s| s.name.clone()).collect();
        names.extend(self.external_view.segments.iter().map(|s| s.name.clone()));
        self.seg_cache.retain(|n, _| names.contains(n));
        // IndexFieldCache.onClose: the closed segments' field data
        let open_reader: Arc<dyn std::any::Any + Send + Sync> = self.external_view.clone();
        self.metrics.field_data.retain_open(&names, &open_reader);
        let current: HashSet<(String, i64, i64)> = self
            .external_view
            .segments
            .iter()
            .chain(self.internal_view.segments.iter())
            .map(|s| (s.name.clone(), s.del_gen, s.field_infos_gen))
            .collect();
        self.live_cache.retain(|k, _| current.contains(k));
    }

    /// IndexWarmer's FieldDataWarmer on the new external reader: the global
    /// ordinals of every field with eager_global_ordinals, built into the
    /// field data cache, then the first leaf's field data loaded through
    /// them (which caches a text field's when the reader has one leaf). A
    /// field whose field data cannot load (a keyword without doc values, a
    /// text field without fielddata) is skipped: the warmer logs the
    /// failure and goes on.
    fn warm_global_ordinals(&self) {
        let mapping = self.mapping.clone();
        let fields = mapping.eager_global_ordinals_fields();
        if fields.is_empty() {
            return;
        }
        let Ok(mut reader) = self.open_reader(Scope::External) else {
            return;
        };
        let cache = &self.metrics.field_data;
        for f in fields {
            let name = f.full_path.as_str();
            let source = crate::fielddata::GlobalSource::of(&reader, name);
            let _ = match &f.kind {
                // SortedSetOrdinalsIndexFieldData: a flattened root reads
                // its own doc values, as a keyword field does
                LeafKind::Keyword { .. } | LeafKind::Flattened(_) if f.doc_values => cache
                    .load_global(source, name, |i| Ok(reader.leaves[i].seg.ordinal_dv_by_doc(name)?.map(|(_, terms)| terms))),
                LeafKind::Text { .. } if f.echo.fielddata => {
                    let filter = match f.echo.fielddata_frequency_filter {
                        Some((min, max, min_segment_size)) => crate::fielddata::FrequencyFilter { min, max, min_segment_size },
                        None => crate::fielddata::FrequencyFilter::default(),
                    };
                    let leaves = &mut reader.leaves;
                    match leaves.len() {
                        0 => Ok(false),
                        1 => cache.load(&mut leaves[0].seg, name, filter).map(|_| false),
                        _ => cache.load_global(source, name, |i| Ok(Some(cache.load(&mut leaves[i].seg, name, filter)?.terms.clone()))),
                    }
                }
                _ => Ok(false),
            };
        }
    }

    /// InternalEngine.refreshIfNeeded
    fn refresh_if_needed(&mut self, requesting_seq_no: i64) -> Result<(), EngineError> {
        if self.last_refreshed_checkpoint < requesting_seq_no {
            self.refresh(Scope::Internal)?;
        }
        Ok(())
    }

    /// InternalEngine.shouldPeriodicallyFlush
    pub fn should_periodically_flush(&self) -> bool {
        self.should_periodically_flush_at(self.settings.flush_threshold_size, self.settings.flush_threshold_age_ms)
    }

    /// shouldPeriodicallyFlush(flushThresholdSizeInBytes, flushThresholdAgeInNanos)
    fn should_periodically_flush_at(&self, size_threshold: i64, age_threshold_ms: u64) -> bool {
        let gen_of_last_commit = self.translog.min_generation_for_seq_no(self.committed_local_checkpoint + 1);
        if self.translog.size_in_bytes_by_min_gen(gen_of_last_commit) < size_threshold
            && (self.last_flush.elapsed().as_millis() as u64) < age_threshold_ms
        {
            return false;
        }
        let gen_of_new_commit = self.translog.min_generation_for_seq_no(self.processed_checkpoint + 1);
        gen_of_last_commit < gen_of_new_commit || self.processed_checkpoint == self.max_seq_no
    }

    /// InternalEngine.getIndexBufferRAMBytesUsed: the writer's buffered
    /// documents and the version map's entries since the last refresh
    pub fn index_buffer_ram_bytes_used(&self) -> i64 {
        self.writer.ram_bytes_used() + self.vm.current_bytes
    }

    /// IndexWriter.ramBytesUsed (the segments statistics)
    pub fn index_writer_ram_bytes_used(&self) -> i64 {
        self.writer.ram_bytes_used()
    }

    /// LiveVersionMap.ramBytesUsed (the segments statistics): the entries
    /// since the last refresh and the tombstones
    pub fn version_map_ram_bytes_used(&self) -> i64 {
        let tombstones: i64 =
            self.versions.iter().filter(|(_, v)| v.is_delete()).map(|(id, _)| id.len() as i64 + VERSION_ENTRY_BYTES).sum();
        self.vm.current_bytes + tombstones
    }

    /// InternalEngine.writeIndexingBuffer: when the version map holds as
    /// much as the writer's buffer, reclaimVersionMapMemory (a flush when
    /// half the flush thresholds are reached, else a refresh of the
    /// internal reader); else Lucene writes its largest buffer as a
    /// segment, which here is the one buffer, written by the same refresh
    /// of the internal reader (DIVERGENCES D-0145).
    pub fn write_indexing_buffer(&mut self) -> Result<(), EngineError> {
        let reclaimable = self.vm.current_bytes;
        if reclaimable >= self.writer.ram_bytes_used() {
            // Translog.DEFAULT_HEADER_SIZE_IN_BYTES + 1 at the least
            let size = (crate::translog_settings::DEFAULT_HEADER_SIZE_IN_BYTES + 1).max(self.settings.flush_threshold_size / 2);
            if self.should_periodically_flush_at(size, self.settings.flush_threshold_age_ms / 2) {
                self.flush(false)?;
                return Ok(());
            }
        }
        self.refresh(Scope::Internal)?;
        Ok(())
    }

    /// Engine.activateThrottling: the first request throttles indexing
    pub fn activate_throttling(&mut self) {
        self.throttle_requests += 1;
        if self.throttle_requests == 1 {
            self.throttled_since = Some(Instant::now());
        }
    }

    /// Engine.deactivateThrottling: the last request ends it, adding the
    /// time it lasted
    pub fn deactivate_throttling(&mut self) {
        debug_assert!(self.throttle_requests > 0, "throttling deactivated but not active");
        self.throttle_requests = self.throttle_requests.saturating_sub(1);
        if self.throttle_requests == 0 {
            if let Some(since) = self.throttled_since.take() {
                self.throttled_millis += since.elapsed().as_millis() as i64;
            }
        }
    }

    /// IndexThrottle.isThrottled
    pub fn is_throttled(&self) -> bool {
        self.throttled_since.is_some()
    }

    /// IndexThrottle.getThrottleTimeInMillis: the time throttled so far,
    /// the current throttling included
    pub fn throttle_time_millis(&self) -> i64 {
        self.throttled_millis + self.throttled_since.map_or(0, |s| s.elapsed().as_millis() as i64)
    }

    /// IndexShard.shouldRollTranslogGeneration
    pub fn should_roll_translog_generation(&self) -> bool {
        self.translog.current_size_in_bytes() > self.settings.generation_threshold_size
    }

    /// InternalEngine.trimUnreferencedTranslogFiles (AsyncTrimTranslogTask)
    pub fn trim_unreferenced_translog_files(&mut self) -> Result<(), EngineError> {
        self.translog.trim_unreferenced_readers()?;
        Ok(())
    }

    pub fn roll_translog_generation(&mut self) -> Result<(), EngineError> {
        self.translog.roll_generation(self.primary_term)?;
        self.persisted_checkpoint = self.processed_checkpoint;
        self.translog.trim_unreferenced_readers()?;
        Ok(())
    }

    /// SoftDeletesPolicy.getMinRetainedSeqNo (no retained operations
    /// beyond the leases)
    fn min_retained_seq_no(&mut self) -> i64 {
        advance_min_retained(
            &mut self.min_retained_seq_no,
            self.global_checkpoint,
            self.min_lease_retaining_seq_no,
            self.safe_commit_local_checkpoint,
            self.history_retention_locks > 0,
        )
    }

    /// SoftDeletesPolicy.acquireRetentionLock: the history kept from now
    /// on stays until the lock is released with
    /// release_history_retention_lock
    pub fn acquire_history_retention_lock(&mut self) {
        self.history_retention_locks += 1;
    }

    pub fn release_history_retention_lock(&mut self) {
        debug_assert!(self.history_retention_locks > 0, "no retention lock is held");
        self.history_retention_locks = self.history_retention_locks.saturating_sub(1);
    }

    /// InternalEngine.flushHoldingLock. Returns whether a commit was made.
    pub fn flush(&mut self, force: bool) -> Result<bool, EngineError> {
        // InternalEngine.totalFlushTimeExcludingWaitingOnLock: the time
        // under the flush lock, flushed or not
        let started = Instant::now();
        let flushed = self.flush_holding_lock(force);
        self.metrics.flush_excluding_lock.inc(started.elapsed().as_nanos() as i64);
        flushed
    }

    fn flush_holding_lock(&mut self, force: bool) -> Result<bool, EngineError> {
        if !(self.writer.has_uncommitted_changes()
            || force
            || self.should_periodically_flush()
            || self.processed_checkpoint > self.committed_local_checkpoint)
        {
            return Ok(false);
        }
        self.translog.roll_generation(self.primary_term)?;
        self.persisted_checkpoint = self.processed_checkpoint;
        // commitIndexWriter: the commit flushes buffered documents first
        let local_checkpoint = self.processed_checkpoint;
        let min_retained = self.min_retained_seq_no();
        let mut data = vec![
            (TRANSLOG_UUID_KEY, self.translog.uuid().to_string()),
            (LOCAL_CHECKPOINT_KEY, local_checkpoint.to_string()),
            (MAX_SEQ_NO, self.max_seq_no.to_string()),
            (MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID, self.max_unsafe_auto_id_timestamp.to_string()),
            (HISTORY_UUID_KEY, self.history_uuid.clone()),
        ];
        if let Some(uuid) = &self.force_merge_uuid {
            data.push((FORCE_MERGE_UUID_KEY, uuid.clone()));
        }
        data.push((MIN_RETAINED_SEQNO, min_retained.to_string()));
        data.push((ES_VERSION_KEY, ES_VERSION.to_string()));
        let user_data = hash_map_ordered(data);
        // the commit's own retention checks see the value just recorded
        let committed = self.writer.commit(user_data, &mut || min_retained);
        self.apply_merge_remaps(&[]);
        committed?;
        self.committed_local_checkpoint = local_checkpoint;
        self.refresh(Scope::Internal)?; // "version_table_flush"
        // the deletion policy sees the new commit: it is the safe commit
        // once the synced global checkpoint covers it (always with request
        // durability on one copy)
        self.on_commit();
        self.translog.trim_unreferenced_readers()?;
        self.last_flush = Instant::now();
        // afterFlush: prune regardless of the last prune time
        self.prune_deleted_tombstones();
        Ok(true)
    }

    /// InternalEngine.forceMerge(flush, maxNumSegments, onlyExpungeDeletes,
    /// forceMergeUUID): forced-deletes merges, natural merges
    /// (maxNumSegments <= 0) or a forced merge down to maxNumSegments; then,
    /// with `flush`, a commit and an external refresh ("force-merge").
    pub fn force_merge(
        &mut self,
        flush: bool,
        max_num_segments: i32,
        only_expunge_deletes: bool,
        force_merge_uuid: &str,
    ) -> Result<(), EngineError> {
        if only_expunge_deletes && max_num_segments >= 0 {
            return Err(EngineError::Document(DocError {
                error_type: "illegal_argument_exception".into(),
                reason: "only_expunge_deletes and max_num_segments are mutually exclusive".into(),
                caused_by: None,
                java: true,
                parse_location: None,
                metadata: Vec::new(),
            }));
        }
        let policy = crate::merge_policy::EsMergePolicy::new(self.time_based_merges)
            .with_synthetic_recovery_source(self.mapping.source.mode.rebuilt() && self.mapping.source.synthetic_recovery)
            .with_seq_no_pruning(self.mapping.seq_no_disabled && self.mapping.seq_no_doc_values_only);
        let mapping = self.mapping.clone();
        let schema = |name: &str| es_data::document::mapped_vector_schema(&mapping, name);
        // asked only when a segment's deletes call for the retention query
        let (gcp, lease, lcp) = (self.global_checkpoint, self.min_lease_retaining_seq_no, self.safe_commit_local_checkpoint);
        let locked = self.history_retention_locks > 0;
        let floor = &mut self.min_retained_seq_no;
        let mut min_retained = || advance_min_retained(floor, gcp, lease, lcp, locked);
        let mut remaps = Vec::new();
        let merged = if only_expunge_deletes {
            self.writer.force_merge_deletes(&policy, &schema, &mut min_retained, &mut remaps)
        } else if max_num_segments <= 0 {
            self.writer.maybe_merge(&policy, &schema, &mut min_retained, &mut remaps, true)
        } else {
            self.writer.force_merge(max_num_segments, &policy, &schema, &mut min_retained, &mut remaps)
        };
        // the merges that finished moved documents, whatever came after
        self.apply_merge_remaps(&remaps);
        merged.map_err(|e| match e.downcast_ref::<NotSupported>() {
            Some(ns) => EngineError::NotSupported(ns.0.clone()),
            None => EngineError::Internal(e.to_string()),
        })?;
        if only_expunge_deletes || max_num_segments > 0 {
            self.force_merge_uuid = Some(force_merge_uuid.to_string());
        }
        if flush {
            self.flush(false)?;
            self.refresh(Scope::External)?; // "force-merge"
        }
        Ok(())
    }

    /// Documents the merges moved: the version map follows them to the
    /// merged segments (Lucene resolves ids by term, so its map holds no
    /// addresses).
    /// Move the version map's document addresses as the writer's sorted
    /// flushes (still unclaimed) and then these merges moved the documents,
    /// one after the other: a merged segment can be merged again, and a
    /// sorted flush renumbers a segment in place.
    fn apply_merge_remaps(&mut self, remaps: &[MergeRemap]) {
        // MergeTracking, as each merge finished
        for m in self.writer.take_merge_records() {
            self.metrics.merged(m.total_num_docs, m.total_bytes_size, m.took);
        }
        let flushed = self.writer.take_flush_remaps();
        for r in flushed.iter().chain(remaps) {
            let moved: HashMap<u64, &Vec<i32>> = r.merged.iter().copied().zip(&r.doc_maps).collect();
            for v in self.versions.values_mut() {
                let Some(at) = v.loc else { continue };
                let Some(map) = moved.get(&at.segment) else { continue };
                v.loc = match map.get(at.doc as usize) {
                    Some(&doc) if doc >= 0 => r.new_ord.map(|segment| DocAddress { segment, doc }),
                    _ => None,
                };
            }
        }
    }

    /// Stored fields, ids and metadata doc values of a segment (cached by
    /// segment name: none of them change over the segment's life).
    fn segment_docs(&mut self, r: &SegmentRef) -> Result<Arc<SegmentDocs>, BoxErr> {
        if let Some(c) = self.seg_cache.get(&r.name) {
            return Ok(c.clone());
        }
        let mut handle = SegmentHandle::open(&self.index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)?;
        // the nested paths a synthetic source reads are postings, which a
        // logsdb index keeps in ES812Postings
        handle.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
        let number = |n: &str| handle.field(n).map(|f| f.number);
        let (id_no, routing_no, source_no) = (number("_id"), number("_routing"), number("_source"));
        let mut docs = SegmentDocs::default();
        let stored = handle.stored_documents().map_err(|e| format!("stored fields of segment [{}]: {e}", r.name))?;
        // a synthetic source is rebuilt from the doc values and stored
        // fields (SourceLoader.Synthetic)
        let synthetic = match self.synthetic_source()? {
            Some(loader) => {
                let columns = SegmentColumns::load(&loader, &mut handle)
                    .map_err(|e| format!("synthetic source doc values of segment [{}]: {e}", r.name))?;
                Some((loader, columns))
            }
            None => None,
        };
        // a root's source reads the nested documents of its block, which
        // come before it (a nested document has no source of its own)
        let mut sources: Vec<Option<Result<Vec<u8>, SynthError>>> = Vec::new();
        if let Some((loader, columns)) = &synthetic {
            sources = (0..stored.len())
                .map(|doc| (!columns.is_nested(doc)).then(|| columns.source_of(loader, doc, &stored, &handle.fields)))
                .collect();
        }
        for (doc, fields) in stored.into_iter().enumerate() {
            let mut d = StoredDoc::default();
            match sources.get_mut(doc).and_then(Option::take) {
                Some(Ok(source)) => d.source = source,
                Some(Err(e)) => d.source_error = Some(e),
                None => {}
            }
            for f in fields {
                match f.value {
                    StoredValue::Binary(b) if Some(f.field_number) == source_no => d.source = b,
                    StoredValue::Binary(b) if Some(f.field_number) == id_no => {
                        docs.ids.entry(es_codec::uid::decode_id(&b)).or_default().push(doc as i32)
                    }
                    value => {
                        if let (StoredValue::Str(s), true) = (&value, Some(f.field_number) == routing_no) {
                            d.routing = Some(s.clone());
                        }
                        if let Some(info) = handle.fields.iter().find(|i| i.number == f.field_number) {
                            d.others.push((info.name.clone(), value));
                        }
                    }
                }
            }
            docs.stored.push(d);
        }
        let max_doc = handle.max_doc as usize;
        let col = |name: &str| -> Result<Vec<i64>, BoxErr> {
            Ok(handle
                .numeric_dv_by_doc(name)
                .map_err(|e| format!("doc values [{name}] of segment [{}]: {e}", r.name))?
                .map(|v| v.into_iter().map(|d| d.first().copied().unwrap_or(0)).collect())
                .unwrap_or_else(|| vec![0; max_doc]))
        };
        docs.version = col("_version")?;
        docs.seq_no = col("_seq_no")?;
        // VersionsAndSeqNoResolver.loadDocIdAndSeqNo(allowMissingSeqNo):
        // where sequence numbers are disabled a merge prunes _seq_no, read
        // back as UNASSIGNED_SEQ_NO
        if self.mapping.seq_no_disabled {
            if let Some(by_doc) = handle
                .numeric_dv_by_doc("_seq_no")
                .map_err(|e| format!("doc values [_seq_no] of segment [{}]: {e}", r.name))?
            {
                for (d, values) in by_doc.iter().enumerate() {
                    if values.is_empty() {
                        docs.seq_no[d] = UNASSIGNED_SEQ_NO;
                    }
                }
            } else {
                docs.seq_no.iter_mut().for_each(|s| *s = UNASSIGNED_SEQ_NO);
            }
        }
        docs.term = col("_primary_term")?;
        docs.tombstone = col("_tombstone")?.into_iter().map(|v| v == 1).collect();
        docs.parent = match handle
            .numeric_dv_by_doc("_primary_term")
            .map_err(|e| format!("doc values [_primary_term] of segment [{}]: {e}", r.name))?
        {
            Some(by_doc) => by_doc.iter().map(|v| !v.is_empty()).collect(),
            None => vec![false; max_doc],
        };
        // a time_series index with synthetic ids stores no _id: it is put
        // back from the doc values it was derived from (the root documents
        // and delete tombstones carry them)
        if self.mapping.time_series.as_ref().is_some_and(|t| t.synthetic_id) {
            let by_doc = synthesized_ids(&handle).map_err(|e| format!("synthetic _id of segment [{}]: {e}", r.name))?;
            for (doc, id) in by_doc.unwrap_or_default().into_iter().enumerate() {
                if let (Some(id), true) = (id, docs.parent[doc]) {
                    docs.ids.entry(id).or_default().push(doc as i32);
                }
            }
        }
        // the columnar modes keep _id in binary doc values, not a stored
        // field (ProvidedIdFieldMapper in Mode.COLUMNAR)
        if let Some(by_doc) = columnar_ids(&handle).map_err(|e| format!("columnar _id of segment [{}]: {e}", r.name))? {
            for (doc, id) in by_doc.into_iter().enumerate() {
                if let (Some(id), true) = (id, docs.parent[doc]) {
                    docs.ids.entry(id).or_default().push(doc as i32);
                }
            }
        }
        // a _routing kept in sorted doc values (RoutingFieldMapper with
        // doc values) is not read here: ShardGetService visits stored
        // fields only, so a get shows no _routing for it; a slice-enabled
        // index reads it as the `_slice`
        if self.mapping.slice_enabled {
            docs.slices = match handle
                .ordinal_dv_by_doc("_routing")
                .map_err(|e| format!("doc values [_routing] of segment [{}]: {e}", r.name))?
            {
                Some((ords, terms)) => ords
                    .iter()
                    .map(|o| o.first().map(|&o| String::from_utf8_lossy(&terms[o as usize]).into_owned()))
                    .collect(),
                None => vec![None; max_doc],
            };
        }
        docs.ignored = handle
            .ordinal_dv_by_doc("_ignored")
            .map_err(|e| format!("doc values [_ignored] of segment [{}]: {e}", r.name))?
            .map(|(ords, terms)| {
                ords.iter()
                    .map(|o| o.iter().map(|&o| String::from_utf8_lossy(&terms[o as usize]).into_owned()).collect())
                    .collect()
            });
        // the mapping only grows, so it names every vector field the
        // segment can hold
        for name in self.mapping.synthetic_vector_field_list() {
            let Some(f) = self.mapping.lookup(&name).cloned() else {
                continue;
            };
            match es_data::vector_value::field_vectors_by_doc(&mut handle, &f) {
                Ok(Some(by_doc)) => docs.vectors.push((name, Ok(by_doc))),
                Ok(None) => {}
                // a format this node cannot read yet fails only the reads
                // that put these vectors back
                Err(VectorsError::NotSupported(reason)) => docs.vectors.push((name, Err(reason))),
                Err(e) => return Err(format!("vectors [{name}] of segment [{}]: {e}", r.name).into()),
            }
        }
        if !docs.vectors.is_empty() {
            docs.nested = NestedDocs::load(&mut handle).map_err(|e| format!("nested documents of segment [{}]: {e}", r.name))?;
        }
        let docs = Arc::new(docs);
        self.seg_cache.insert(r.name.clone(), docs.clone());
        Ok(docs)
    }

    /// Live docs of a segment as a view sees it (hard and soft deletes).
    fn live_docs(&mut self, r: &SegmentRef) -> Result<Arc<Vec<bool>>, BoxErr> {
        let key = (r.name.clone(), r.del_gen, r.field_infos_gen);
        if let Some(c) = self.live_cache.get(&key) {
            return Ok(c.clone());
        }
        let handle = SegmentHandle::open(&self.index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)?;
        let mut live = handle.hard_live_docs()?.unwrap_or_else(|| vec![true; handle.max_doc as usize]);
        for d in handle.numeric_dv_docs(SOFT_DELETES_FIELD)?.unwrap_or_default() {
            live[d as usize] = false;
        }
        let live = Arc::new(live);
        self.live_cache.insert(key, live.clone());
        Ok(live)
    }

    /// The safe commit, held: its files stay while it is (InternalEngine
    /// .acquireSafeIndexCommit; the deletion policy keeps no commit older
    /// than the safe one).
    pub fn acquire_safe_commit(&mut self) -> Result<Arc<index_writer::HeldCommit>, EngineError> {
        self.writer.hold_oldest_commit().ok_or_else(|| EngineError::Internal("the shard has no commit to hold".into()))
    }

    /// countChanges (LuceneChangesSnapshot.countOperations): the root
    /// documents and tombstones with seq_no in [from, to], soft-deleted or
    /// not (only hard deletes hide one), each copy of a seq_no counted
    pub fn count_changes(&mut self, from_seq_no: i64, to_seq_no: i64) -> Result<i32, EngineError> {
        if from_seq_no < 0 || to_seq_no < 0 || from_seq_no > to_seq_no {
            return Err(EngineError::Document(DocError {
                error_type: "illegal_argument_exception".into(),
                reason: format!("Invalid range; from_seqno [{from_seq_no}], to_seqno [{to_seq_no}]"),
                caused_by: None,
                java: true,
                parse_location: None,
                metadata: Vec::new(),
            }));
        }
        self.refresh_if_needed(to_seq_no)?;
        let view = self.internal_view.clone();
        let mut count = 0i32;
        for r in &view.segments {
            let docs = self.segment_docs(r)?;
            let handle = SegmentHandle::open(&self.index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)?;
            let hard_live = handle.hard_live_docs()?;
            for d in 0..docs.seq_no.len() {
                if docs.parent[d]
                    && hard_live.as_ref().is_none_or(|l| l[d])
                    && (from_seq_no..=to_seq_no).contains(&docs.seq_no[d])
                {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    /// hasCompleteHistoryOperations with soft deletes: the history from
    /// `starting_seq_no` on is retained (getMinRetainedSeqNo)
    pub fn has_complete_history_operations(&mut self, starting_seq_no: i64) -> bool {
        self.min_retained_seq_no() <= starting_seq_no
    }

    /// The history operations with seq_no in [from, to], oldest first
    /// (InternalEngine.newChangesSnapshot over the internal reader,
    /// refreshed first when it does not hold `to` yet; LuceneChangesSnapshot
    /// over SearchBasedChangesSnapshot): every root document and tombstone
    /// the segments still hold, soft-deleted or not (Lucene.wrapAllDocsLive:
    /// only hard deletes hide one), sorted by seq_no with ties in document
    /// order, the first of each seq_no taken. A tombstone with an _id is a
    /// delete, one without a no-op (its _source the reason); any other
    /// document an index operation, with no auto-generated id timestamp.
    /// With `required_full_range`, a seq_no missing from the range (or a
    /// document without a source) fails the snapshot as
    /// MissingHistoryOperationsException; otherwise sourceless documents are
    /// skipped.
    ///
    /// An index whose source is rebuilt with a synthetic recovery source
    /// reads its history as LuceneSyntheticSourceChangesSnapshot: a
    /// document's source is the synthetic one, present while the document
    /// keeps its `_recovery_source_size`, and a no-op's reason is "null".
    /// Otherwise (LuceneChangesSnapshot) a document marked with a
    /// `_recovery_source` reads that stored field, any other its `_source`.
    /// A time_series index with synthetic ids puts each _id back from the
    /// doc values it was derived from.
    pub fn changes_snapshot(&mut self, from_seq_no: i64, to_seq_no: i64, required_full_range: bool) -> Result<Vec<Operation>, EngineError> {
        let synthetic = self.mapping.source.mode.rebuilt() && self.mapping.source.synthetic_recovery;
        self.refresh_if_needed(to_seq_no)?;
        let view = self.internal_view.clone();
        // (seq_no, segment, doc) of the documents in range, in document order
        let mut found: Vec<(i64, usize, usize)> = Vec::new();
        let mut segments: Vec<Arc<SegmentDocs>> = Vec::with_capacity(view.segments.len());
        // by segment and doc: whether the document keeps its recovery
        // source (the size of a synthetic one, or the stored field's marker)
        let mut retained: Vec<Vec<bool>> = Vec::with_capacity(view.segments.len());
        for (i, r) in view.segments.iter().enumerate() {
            let docs = self.segment_docs(r)?;
            let handle = SegmentHandle::open(&self.index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)?;
            let marker = match synthetic {
                true => es_data::synthetic::RECOVERY_SOURCE_SIZE,
                false => es_data::document::RECOVERY_SOURCE,
            };
            retained.push(match handle.numeric_dv_by_doc(marker)? {
                Some(by_doc) => by_doc.iter().map(|v| !v.is_empty()).collect(),
                None => vec![false; docs.seq_no.len()],
            });
            let hard_live = handle.hard_live_docs()?;
            for d in 0..docs.seq_no.len() {
                if docs.parent[d]
                    && hard_live.as_ref().is_none_or(|l| l[d])
                    && (from_seq_no..=to_seq_no).contains(&docs.seq_no[d])
                {
                    found.push((docs.seq_no[d], i, d));
                }
            }
            segments.push(docs);
        }
        found.sort_by_key(|&(seq_no, segment, doc)| (seq_no, segment, doc));
        let missing = |reason: String| {
            EngineError::Document(DocError {
                error_type: "missing_history_operations_exception".into(),
                reason,
                caused_by: None,
                java: true,
                parse_location: None,
                metadata: Vec::new(),
            })
        };
        let mut ops = Vec::new();
        let mut last_seen = from_seq_no - 1;
        let mut ids: Vec<Option<HashMap<i32, &str>>> = vec![None; segments.len()];
        for &(seq_no, segment, doc) in &found {
            if seq_no == last_seen {
                // only the first seen seq_no
                continue;
            }
            let docs = &segments[segment];
            let id_of = ids[segment].get_or_insert_with(|| {
                docs.ids.iter().flat_map(|(id, ds)| ds.iter().map(move |&d| (d, id.as_str()))).collect()
            });
            let (primary_term, version) = (docs.term[doc], docs.version[doc]);
            let stored = &docs.stored[doc];
            let op = match (docs.tombstone[doc], id_of.get(&(doc as i32))) {
                (true, None) if synthetic => Operation::NoOp { seq_no, primary_term, reason: "null".to_string() },
                (true, None) => {
                    Operation::NoOp { seq_no, primary_term, reason: String::from_utf8_lossy(&stored.source).into_owned() }
                }
                (true, Some(id)) => Operation::Delete { uid: es_codec::uid::encode_id(id), seq_no, primary_term, version },
                (false, id) => {
                    let keeps = retained[segment][doc];
                    // the recovery source when the document keeps one, else
                    // (a stored source) its _source
                    let source: Vec<u8> = match (synthetic, keeps) {
                        (true, true) => stored.source()?,
                        (true, false) => Vec::new(),
                        (false, true) => stored
                            .others
                            .iter()
                            .find_map(|(name, v)| match v {
                                StoredValue::Binary(b) if name == es_data::document::RECOVERY_SOURCE => Some(b.clone()),
                                _ => None,
                            })
                            .unwrap_or_default(),
                        (false, false) if self.mapping.source.mode.rebuilt() => Vec::new(),
                        (false, false) => stored.source.clone(),
                    };
                    if source.is_empty() {
                        if required_full_range {
                            return Err(missing(format!(
                                "source not found for seqno={seq_no} from_seqno={from_seq_no} to_seqno={to_seq_no}"
                            )));
                        }
                        continue;
                    }
                    let Some(id) = id else {
                        return Err(EngineError::Internal(format!("the document of seq_no [{seq_no}] has no _id")));
                    };
                    Operation::Index {
                        uid: es_codec::uid::encode_id(id),
                        seq_no,
                        primary_term,
                        version,
                        source,
                        routing: stored.routing.clone(),
                        auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
                    }
                }
            };
            if required_full_range && seq_no != last_seen + 1 {
                return Err(missing(format!(
                    "Not all operations between from_seqno [{from_seq_no}] and to_seqno [{to_seq_no}] found; expected seqno [{}]; found [{}]",
                    last_seen + 1,
                    es_codec::translog_ops::describe(&op)
                )));
            }
            last_seen = seq_no;
            ops.push(op);
        }
        if required_full_range && last_seen < to_seq_no {
            return Err(missing(format!(
                "Not all operations between from_seqno [{from_seq_no}] and to_seqno [{to_seq_no}] found; prematurely terminated last_seen_seqno [{last_seen}]"
            )));
        }
        Ok(ops)
    }

    /// Realtime get (InternalEngine.get with realtime=true, which REST gets
    /// always read from the translog when they can). getVersionForRead
    /// refreshes an unsafe map first. An id in the map: a tombstone is not
    /// found; a live entry with a translog location is answered from the
    /// translog operation, one without switches location tracking on and
    /// refreshes the internal reader if it does not hold the operation yet.
    /// Everything else is read from the internal reader as it is.
    pub fn get(&mut self, id: &str) -> Result<Option<GetResult>, EngineError> {
        self.get_with(id, false)
    }

    /// `get`, with the stored fields of a document read from the translog
    /// when `stored` (TranslogDirectoryReader indexes the operation parsed
    /// again in memory when fields other than _id, _routing and _source
    /// are asked for).
    pub fn get_with(&mut self, id: &str, stored: bool) -> Result<Option<GetResult>, EngineError> {
        self.get_with_source(id, stored, &SourceRequest::default())
    }

    /// A realtime get whose source is loaded as `request` asks.
    pub fn get_with_source(&mut self, id: &str, stored: bool, request: &SourceRequest) -> Result<Option<GetResult>, EngineError> {
        if self.vm.is_unsafe() {
            self.refresh(Scope::Internal)?; // "realtime_get"
            self.vm.enforce();
        }
        let Some(v) = self.versions.get(id).copied() else {
            return Ok(None);
        };
        // Elasticsearch's map: the tombstones, and the index entries put in
        // safe access since the last refresh
        if v.is_delete() {
            return Ok(None);
        }
        if self.vm.current_ids.contains(id) {
            match v.tlog {
                Some(location) => {
                    if let Some(Operation::Index { version, seq_no, primary_term, source, routing, .. }) =
                        self.translog.read_operation(location)?
                    {
                        // TranslogDirectoryReader: the source as sent (vector
                        // values included: a fetch's source loader filters
                        // them out or puts the doc values back over them),
                        // the doc values from the operation parsed again; a
                        // synthetic source rebuilt from the operation parsed
                        // (the vectors from the operation's source as sent:
                        // a columnar_stored source leaves them out)
                        let vectors = self.translog_vectors(id, routing.as_deref(), &source);
                        let source = match self.source_loader(request)? {
                            Some(loader) => self.translog_synthetic_source(&loader, id, routing.as_deref(), &source)?,
                            None => self.translog_stored_source(source)?,
                        };
                        let (stored, ignored) = match stored {
                            true => self.translog_stored(id, routing.as_deref(), &source)?,
                            false => (Vec::new(), Vec::new()),
                        };
                        let synthesized = self.synthesizes(request);
                        let (routing, slice) = match self.mapping.slice_enabled {
                            true => (None, routing),
                            false => (routing, None),
                        };
                        return Ok(Some(GetResult {
                            version,
                            seq_no,
                            primary_term,
                            routing,
                            slice,
                            source,
                            vectors,
                            stored,
                            ignored,
                            synthesized,
                        }));
                    }
                }
                None => self.track_translog_location = true,
            }
            self.refresh_if_needed(v.seq_no)?;
        }
        let v = self.versions[id];
        let loc = v.loc.expect("a live entry");
        let r = self
            .writer
            .segment(loc.segment)
            .map(|s| s.segment_ref())
            .ok_or_else(|| EngineError::Internal(format!("document [{id}] is not in a segment after refresh")))?;
        let docs = self.segment_docs(&r)?;
        let d = &docs.stored[loc.doc as usize];
        let source = match self.rebuilds(request) {
            true => self.requested_synthetic_source(&r, loc.doc as usize, request)?,
            false => d.source()?,
        };
        Ok(Some(GetResult {
            version: v.version,
            seq_no: v.seq_no,
            primary_term: v.term,
            routing: d.routing.clone(),
            slice: docs.slices.get(loc.doc as usize).cloned().flatten(),
            source,
            vectors: docs.vectors_of(&self.mapping, loc.doc as usize),
            stored: d.others.clone(),
            ignored: docs.ignored_of(loc.doc as usize),
            synthesized: self.synthesizes(request),
        }))
    }

    /// A get forces a synthetic source the index does not rebuild already.
    fn forcing(&self, force_synthetic: bool) -> bool {
        force_synthetic && !self.mapping.source.mode.rebuilt()
    }

    /// Whether a get's source comes from the synthetic loader under the
    /// request's filter (MappingLookup.newSourceLoader of a synthetic
    /// source, or a forced one); a COLUMNAR_STORED source is its stored
    /// entry with the vectors put back.
    fn synthesizes(&self, request: &SourceRequest) -> bool {
        self.mapping.source.mode == SourceMode::Synthetic || self.forcing(request.force_synthetic)
    }

    /// Whether a segment document's source is rebuilt for the request
    /// rather than read from the segment's cached documents (which hold
    /// the index's own source, unfiltered).
    fn rebuilds(&self, request: &SourceRequest) -> bool {
        self.forcing(request.force_synthetic) || (self.synthesizes(request) && !request.synthetic_excludes.is_empty())
    }

    /// The loader a get reads the source with: the mapping's synthetic one
    /// when forced (SourceLoader.Synthetic over the mapping), else the
    /// index's own; a synthetic one under the request's filter.
    fn source_loader(&self, request: &SourceRequest) -> Result<Option<SyntheticSource>, EngineError> {
        let loader = match self.forcing(request.force_synthetic) {
            true => Some(SyntheticSource::new(&self.mapping).map_err(EngineError::NotSupported)?),
            false => self.synthetic_source()?,
        };
        Ok(match self.synthesizes(request) {
            true => loader.map(|l| l.without(&request.synthetic_excludes)),
            false => loader,
        })
    }

    /// The synthetic source of a segment's document (its block's nested
    /// documents included) as the request loads it, rebuilt from the
    /// segment's doc values and stored fields; the segment's cached
    /// documents keep the index's own source.
    fn requested_synthetic_source(&self, r: &SegmentRef, doc: usize, request: &SourceRequest) -> Result<Vec<u8>, EngineError> {
        let Some(loader) = self.source_loader(request)? else {
            return Err(EngineError::Internal("no synthetic source loader".into()));
        };
        let mut handle = SegmentHandle::open(&self.index_dir, &r.name, &r.id, r.del_gen, r.field_infos_gen)
            .map_err(|e| EngineError::Internal(format!("segment [{}]: {e}", r.name)))?;
        handle.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
        let stored = handle
            .stored_documents()
            .map_err(|e| EngineError::Internal(format!("stored fields of segment [{}]: {e}", r.name)))?;
        let columns = SegmentColumns::load(&loader, &mut handle)
            .map_err(|e| EngineError::Internal(format!("synthetic source doc values of segment [{}]: {e}", r.name)))?;
        columns.source_of(&loader, doc, &stored, &handle.fields).map_err(synth_error)
    }

    /// The loader of the mapping's synthetic source (none when the index
    /// stores its source).
    fn synthetic_source(&self) -> Result<Option<SyntheticSource>, EngineError> {
        if !self.mapping.source.mode.rebuilt() {
            return Ok(None);
        }
        SyntheticSource::new(&self.mapping).map(Some).map_err(EngineError::NotSupported)
    }

    /// The source a get reads of a translog operation's document
    /// (TranslogDirectoryReader.readStoredFieldsDirectly):
    /// SourceFieldMapper.applyFilters over the source as sent - none
    /// (empty) when the source is not stored, else filtered by the
    /// _source includes and excludes.
    fn translog_stored_source(&self, source: Vec<u8>) -> Result<Vec<u8>, EngineError> {
        if !self.mapping.source_stored() {
            return Ok(Vec::new());
        }
        match self.mapping.source_filter() {
            Some(filter) => filter
                .filter_bytes(&source)
                .map_err(|e| EngineError::Internal(format!("Failed to reapply filters after reading from translog: {e:?}"))),
            None => Ok(source),
        }
    }

    /// The synthetic source of a translog operation's document, rebuilt from
    /// the operation parsed again with the current mapping.
    fn translog_synthetic_source(
        &self,
        loader: &SyntheticSource,
        id: &str,
        routing: Option<&str>,
        source: &[u8],
    ) -> Result<Vec<u8>, EngineError> {
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 0 };
        // a translog operation names its document by its uid key
        let parsed = parse_routed_document(&self.mapping, Some(self.user_id_of(id)), routing, source, &seq)
            .map_err(|e| EngineError::Internal(format!("translog operation [{id}] does not parse again: {}", e.reason)))?;
        loader.synthesize(&DocView::from_block(&parsed.fields, &parsed.nested)).map_err(synth_error)
    }

    /// The stored fields (other than _id and _source, in the order the
    /// document adds them) and the _ignored doc values (sorted, distinct)
    /// of a translog operation's document, parsed again with the current
    /// mapping as TranslogDirectoryReader indexes it.
    fn translog_stored(
        &self,
        id: &str,
        routing: Option<&str>,
        source: &[u8],
    ) -> Result<(Vec<(String, StoredValue)>, Vec<String>), EngineError> {
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 0 };
        // a translog operation names its document by its uid key
        let parsed = parse_routed_document(&self.mapping, Some(self.user_id_of(id)), routing, source, &seq)
            .map_err(|e| EngineError::Internal(format!("translog operation [{id}] does not parse again: {}", e.reason)))?;
        let mut stored = Vec::new();
        let mut ignored: Vec<Vec<u8>> = Vec::new();
        for f in &parsed.fields {
            if f.name == "_ignored" {
                if let Some(DocValue::SortedSet(term)) = &f.doc_value {
                    ignored.push(term.clone());
                }
            }
            let Some(value) = &f.stored else { continue };
            if f.name == "_id" || f.name == "_source" {
                continue;
            }
            stored.push((
                f.name.clone(),
                match value {
                    StoredW::Str(s) => StoredValue::Str(s.clone()),
                    StoredW::Bin(b) => StoredValue::Binary(b.clone()),
                    StoredW::Int(n) => StoredValue::Int(*n),
                    StoredW::Float(x) => StoredValue::Float(*x),
                    StoredW::Long(n) => StoredValue::Long(*n),
                    StoredW::Double(x) => StoredValue::Double(*x),
                },
            ));
        }
        ignored.sort();
        ignored.dedup();
        Ok((stored, ignored.into_iter().map(|t| String::from_utf8_lossy(&t).into_owned()).collect()))
    }

    /// The vectors of a translog operation's document: TranslogDirectoryReader
    /// indexes the operation into an in-memory index, whose doc values the
    /// synthetic vectors loader reads.
    fn translog_vectors(&self, id: &str, routing: Option<&str>, source: &[u8]) -> Vec<VectorValue> {
        let names = self.mapping.synthetic_vector_field_list();
        if names.is_empty() {
            return Vec::new();
        }
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 0 };
        let Ok(parsed) = parse_routed_document(&self.mapping, Some(self.user_id_of(id)), routing, source, &seq) else {
            return Vec::new();
        };
        // the block: the nested documents, then the root
        let block: Vec<&[DocField]> =
            parsed.nested.iter().map(Vec::as_slice).chain(std::iter::once(parsed.fields.as_slice())).collect();
        let value_in = |doc: &[DocField], name: &str| -> Option<Vec<u8>> {
            if let Some(LeafKind::SparseVector(_)) = self.mapping.lookup(name).map(|m| &m.kind) {
                // the features as the term vectors give them: in term order
                let mut terms: Vec<(Vec<u8>, u32)> = doc
                    .iter()
                    .filter(|f| f.name == name)
                    .filter_map(|f| match &f.invert {
                        Some((_, _, InvertValue::Feature { term, freq })) => Some((term.clone(), *freq)),
                        _ => None,
                    })
                    .collect();
                // a document holds a value when _field_names names the field
                let named = doc.iter().any(|f| {
                    f.name == "_field_names"
                        && matches!(&f.invert, Some((_, _, InvertValue::Term(t))) if t == name.as_bytes())
                });
                if terms.is_empty() && !named {
                    return None;
                }
                terms.sort();
                return Some(es_data::vector_value::sparse_vector_json(&terms).into_bytes());
            }
            // a binary field's ColumNAR doc value, as its synthetic vectors
            // loader writes it
            if let Some(m) = self.mapping.lookup(name).filter(|m| matches!(m.kind, LeafKind::Binary)) {
                let single_valued = m.columnar_binary()?;
                let raw = doc.iter().find_map(|f| match &f.doc_value {
                    Some(DocValue::Binary(b)) if f.name == name => Some(b),
                    _ => None,
                })?;
                return es_data::vector_value::binary_value_json(single_valued, raw).ok().flatten().map(String::into_bytes);
            }
            let f = doc.iter().find(|f| f.name == name)?;
            if let Some(knn) = &f.vector {
                let Some(LeafKind::DenseVector(dv)) = self.mapping.lookup(name).map(|m| &m.kind) else {
                    return None;
                };
                let magnitude_field = format!("{name}{}", es_data::vector_value::COSINE_MAGNITUDE_FIELD_SUFFIX);
                let magnitude = doc.iter().find(|m| m.name == magnitude_field).and_then(|m| match m.doc_value {
                    Some(DocValue::Numeric(bits)) => Some(bits),
                    _ => None,
                });
                return Some(es_data::vector_value::indexed_value(dv, &knn.data, magnitude));
            }
            match &f.doc_value {
                Some(DocValue::Binary(b)) => Some(b.clone()),
                _ => None,
            }
        };
        let fields: Vec<(String, Result<Vec<Option<Vec<u8>>>, String>)> =
            names.into_iter().map(|name| {
                let by_doc = block.iter().map(|doc| value_in(doc, &name)).collect();
                (name, Ok(by_doc))
            }).collect();
        let paths: Vec<Option<String>> = block
            .iter()
            .enumerate()
            .map(|(i, doc)| {
                if i + 1 == block.len() {
                    return None;
                }
                doc.iter().find(|f| f.name == es_data::document::NESTED_PATH).and_then(|f| match &f.invert {
                    Some((_, _, InvertValue::Term(t))) => Some(String::from_utf8_lossy(t).into_owned()),
                    _ => None,
                })
            })
            .collect();
        let nested = NestedDocs::of_block(&paths);
        es_data::vector_value::doc_vectors(
            &|f| es_data::vector_value::nested_chain(&self.mapping, f),
            &fields,
            Some(&nested),
            block.len() - 1,
        )
    }

    /// Non-realtime get (realtime=false): VersionsAndSeqNoResolver over the
    /// EXTERNAL reader without refreshing: leaves newest first, the last live
    /// document carrying the _id; version, seq_no and term from its doc
    /// values.
    pub fn get_from_searcher(&mut self, id: &str) -> Result<Option<GetResult>, EngineError> {
        self.get_from_searcher_with_source(id, &SourceRequest::default())
    }

    /// getFromSearcher, the source loaded as `request` asks.
    pub fn get_from_searcher_with_source(&mut self, id: &str, request: &SourceRequest) -> Result<Option<GetResult>, EngineError> {
        let Some(found) = self.lookup(Scope::External, id)? else { return Ok(None) };
        let mut get = found.get;
        get.synthesized = self.synthesizes(request);
        if self.rebuilds(request) {
            let r = self
                .view(found.scope)
                .segments
                .iter()
                .find(|r| r.name == found.segment)
                .cloned()
                .ok_or_else(|| EngineError::Internal(format!("segment [{}] left the reader", found.segment)))?;
            get.source = self.requested_synthetic_source(&r, found.doc as usize, request)?;
        }
        Ok(Some(get))
    }

    /// getFromSearcher over the reader of `scope`: the last live document
    /// carrying the _id, leaves newest first, with where it is.
    fn lookup(&mut self, scope: Scope, id: &str) -> Result<Option<FoundDoc>, EngineError> {
        let view = self.view(scope).clone();
        for r in view.segments.iter().rev() {
            let docs = self.segment_docs(r)?;
            let Some(candidates) = docs.ids.get(id) else {
                continue;
            };
            let live = self.live_docs(r)?;
            if let Some(&doc) = candidates.iter().rev().find(|&&d| live[d as usize]) {
                let d = doc as usize;
                let get = GetResult {
                    version: docs.version[d],
                    seq_no: docs.seq_no[d],
                    primary_term: docs.term[d],
                    routing: docs.stored[d].routing.clone(),
                    slice: docs.slices.get(d).cloned().flatten(),
                    source: docs.stored[d].source()?,
                    vectors: docs.vectors_of(&self.mapping, d),
                    stored: docs.stored[d].others.clone(),
                    ignored: docs.ignored_of(d),
                    synthesized: self.mapping.source.mode == SourceMode::Synthetic,
                };
                return Ok(Some(FoundDoc { scope, segment: r.name.clone(), doc, get }));
            }
        }
        Ok(None)
    }

    /// The get of a term vectors request (TermVectorsService: an
    /// Engine.Get that never reads from the translog). Realtime: an
    /// unsafe map is made safe first; a tombstone is not found; an id
    /// indexed since the last refresh refreshes the internal reader
    /// (realtimeGetUnderLock's refreshIfNeeded, translog locations left
    /// untracked); the document is then read from the INTERNAL reader.
    /// Otherwise from the EXTERNAL reader as it is. The found document
    /// names the reader whose statistics the response reports.
    pub fn get_for_term_vectors(&mut self, id: &str, realtime: bool) -> Result<Option<FoundDoc>, EngineError> {
        if !realtime {
            return self.lookup(Scope::External, id);
        }
        if self.vm.is_unsafe() {
            self.refresh(Scope::Internal)?; // "realtime_get"
            self.vm.enforce();
        }
        if let Some(v) = self.versions.get(id).copied() {
            if v.is_delete() {
                return Ok(None);
            }
            if self.vm.current_ids.contains(id) {
                self.refresh_if_needed(v.seq_no)?;
            }
        }
        self.lookup(Scope::Internal, id)
    }
}

/// A document a get found in a reader: the reader's scope, the segment
/// and the document within it, and what the get returns.
pub struct FoundDoc {
    pub scope: Scope,
    pub segment: String,
    pub doc: i32,
    pub get: GetResult,
}

/// ParsedDocument.updateSeqID / version.setLongValue: fill the metadata
/// fields once the engine assigned them. Field.setLongValue changes the
/// value only: a _seq_no without a point (DOC_VALUES_ONLY) stays without.
fn set_seq_id(fields: &mut [DocField], version: i64, seq_no: i64, primary_term: i64) {
    for f in fields.iter_mut() {
        match f.name.as_str() {
            "_version" => f.doc_value = Some(DocValue::Numeric(version)),
            "_seq_no" => {
                if f.point.is_some() {
                    f.point = Some(long_to_sortable_bytes(seq_no));
                }
                f.doc_value = Some(DocValue::Numeric(seq_no));
            }
            "_primary_term" => f.doc_value = Some(DocValue::Numeric(primary_term)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::segment_infos;

    fn temp_shard(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cz-engine-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    fn mapping() -> Arc<Mapping> {
        let m = serde_json::json!({"properties": {"t": {"type": "keyword"}, "n": {"type": "long"}}});
        Arc::new(Mapping::parse(&m).unwrap())
    }

    fn op<'a>(id: &'a str, source: &'a [u8]) -> IndexOp<'a> {
        IndexOp {
            id: Some(id),
            source,
            routing: None,
            op_type: OpType::Index,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
            templates: None,
            version: crate::version_type::MATCH_ANY,
            version_type: crate::version_type::VersionType::Internal,
        }
    }

    fn del(id: &str) -> DeleteOp<'_> {
        DeleteOp { id, routing: None, if_seq_no: None, version: crate::version_type::MATCH_ANY, version_type: VersionType::Internal }
    }

    fn commit_of(shard: &Path, generation: u64) -> segment_infos::SegmentInfos {
        let name = format!("segments_{generation}");
        segment_infos::read_commit(&std::fs::read(shard.join("index").join(name)).unwrap(), generation).unwrap()
    }

    #[test]
    fn write_path_lifecycle() {
        let shard = temp_shard("life");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert_eq!(files(&shard.join("index")), ["segments_2", "write.lock"]);
        assert_eq!(files(&shard.join("translog")), ["translog-2.tlog", "translog.ckp"]);

        let r = e.index(&op("1", br#"{"t":"a","n":1}"#)).unwrap();
        assert_eq!(r, IndexResult { id: "1".into(), version: 1, seq_no: 0, primary_term: 1, created: true });
        let mut routed = op("2", br#"{"t":"b"}"#);
        routed.routing = Some("r1");
        assert_eq!(e.index(&routed).unwrap().seq_no, 1);
        e.sync_translog().unwrap();

        // create on an existing id conflicts
        let mut create = op("1", br#"{"t":"x"}"#);
        create.op_type = OpType::Create;
        match e.index(&create) {
            Err(EngineError::VersionConflict { reason }) => {
                assert_eq!(reason, "[1]: version conflict, document already exists (current version [1])")
            }
            other => panic!("{other:?}"),
        }
        // parse failures consume no sequence number
        assert!(matches!(e.index(&op("3", br#"{"n":"abc"}"#)), Err(EngineError::Document(_))));

        // realtime get refreshes the internal reader only
        assert_eq!(e.doc_count(Scope::External), 0);
        let g = e.get("2").unwrap().unwrap();
        assert_eq!((g.seq_no, g.routing.as_deref(), &g.source[..]), (1, Some("r1"), &br#"{"t":"b"}"#[..]));
        assert_eq!(e.doc_count(Scope::Internal), 2);
        assert_eq!(e.doc_count(Scope::External), 0);
        assert!(e.get("nope").unwrap().is_none());
        assert!(e.refresh(Scope::External).unwrap());
        assert_eq!(e.open_reader(Scope::External).unwrap().num_docs(), 2);

        // flush: commit segments_3, translog rolled and trimmed
        assert!(e.flush(false).unwrap());
        assert_eq!(files(&shard.join("index")), ["_0.cfe", "_0.cfs", "_0.si", "segments_3", "write.lock"]);
        assert_eq!(files(&shard.join("translog")), ["translog-3.tlog", "translog.ckp"]);
        let commit = commit_of(&shard, 3);
        assert_eq!(commit.user_data[LOCAL_CHECKPOINT_KEY], "1");
        assert_eq!(commit.user_data[MAX_SEQ_NO], "1");
        assert_eq!(commit.user_data[MIN_RETAINED_SEQNO], "0");
        assert_eq!(commit.user_data[ES_VERSION_KEY], ES_VERSION);
        assert!(!e.flush(false).unwrap(), "nothing to commit");

        // more writes, then a crash: the translog brings them back
        e.index(&op("4", br#"{"t":"d"}"#)).unwrap();
        e.index(&op("5", br#"{"t":"e"}"#)).unwrap();
        e.sync_translog().unwrap();
        drop(e);
        let mut e = Engine::open(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert_eq!((e.max_seq_no(), e.local_checkpoint()), (3, 3));
        assert_eq!(e.get("5").unwrap().unwrap().seq_no, 3);
        assert_eq!(e.get("1").unwrap().unwrap().source, br#"{"t":"a","n":1}"#);
        // the post-recovery flush committed the replayed operations
        let names = files(&shard.join("index"));
        assert!(names.contains(&"segments_4".to_string()), "{names:?}");
        // replayed operations are not re-added, so the empty generation 4 is not rolled
        assert_eq!(files(&shard.join("translog")), ["translog-4.tlog", "translog.ckp"]);
        assert_eq!(e.index(&op("6", br#"{"t":"f"}"#)).unwrap().seq_no, 4);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    // Method: original.
    #[test]
    fn the_changes_snapshot_reads_the_history_back() {
        let shard = temp_shard("changes");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        // a retention lease holds the whole history (without one, the
        // operations the global checkpoint covers go with their segments,
        // as in Elasticsearch)
        e.set_min_lease_retaining_seq_no(0);
        e.index(&op("1", br#"{"t":"a"}"#)).unwrap();
        let mut routed = op("2", br#"{"t":"b"}"#);
        routed.routing = Some("r1");
        e.index(&routed).unwrap();
        e.flush(true).unwrap();
        // an overwrite and a delete soft-delete the copies they replace,
        // which the snapshot still reads
        e.index(&op("1", br#"{"t":"c"}"#)).unwrap();
        e.delete(&del("2")).unwrap();
        let ops = e.changes_snapshot(0, 3, true).unwrap();
        let described: Vec<String> = ops.iter().map(es_codec::translog_ops::describe).collect();
        assert_eq!(
            described,
            [
                "Index{id='1', seqNo=0, primaryTerm=1, version=1, autoGeneratedIdTimestamp=-1}",
                "Index{id='2', seqNo=1, primaryTerm=1, version=1, autoGeneratedIdTimestamp=-1}",
                "Index{id='1', seqNo=2, primaryTerm=1, version=2, autoGeneratedIdTimestamp=-1}",
                "Delete{id='2', seqNo=3, primaryTerm=1, version=2}",
            ]
        );
        match &ops[1] {
            Operation::Index { source, routing, .. } => {
                assert_eq!((source.as_slice(), routing.as_deref()), (br#"{"t":"b"}"#.as_slice(), Some("r1")));
            }
            other => panic!("{other:?}"),
        }
        // a sub-range, and one the history does not hold
        assert_eq!(e.changes_snapshot(2, 2, true).unwrap().len(), 1);
        match e.changes_snapshot(1, 5, true) {
            Err(EngineError::Document(d)) => {
                assert_eq!(d.error_type, "missing_history_operations_exception");
                assert_eq!(
                    d.reason,
                    "Not all operations between from_seqno [1] and to_seqno [5] found; prematurely terminated last_seen_seqno [3]"
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(e.changes_snapshot(1, 5, false).unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&shard);
    }

    // Method: original.
    #[test]
    fn a_held_safe_commit_keeps_its_files() {
        let shard = temp_shard("held");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"t":"a"}"#)).unwrap();
        e.flush(true).unwrap();
        let held = e.acquire_safe_commit().unwrap();
        assert_eq!(held.user_data.get(LOCAL_CHECKPOINT_KEY).map(String::as_str), Some("0"));
        let metadata = crate::store_metadata::load_commit(&shard.join("index"), &held.segments_file).unwrap();
        assert_eq!(metadata.num_docs, 1);
        // a newer safe commit: the policy lets go of the held one, whose
        // files stay until it is dropped
        e.index(&op("2", br#"{"t":"b"}"#)).unwrap();
        e.flush(true).unwrap();
        assert_ne!(e.acquire_safe_commit().unwrap().segments_file, held.segments_file);
        assert!(held.files.iter().all(|f| shard.join("index").join(f).exists()));
        let old = held.segments_file.clone();
        drop(held);
        e.index(&op("3", br#"{"t":"c"}"#)).unwrap();
        e.flush(true).unwrap();
        assert!(!shard.join("index").join(old).exists());
        let _ = std::fs::remove_dir_all(&shard);
    }

    #[test]
    fn async_durability_moves_the_global_checkpoint_on_sync() {
        let shard = temp_shard("async");
        let settings = EngineSettings { async_durability: true, ..EngineSettings::default() };
        let mut e = Engine::create(&shard, 1, mapping(), settings).unwrap();
        e.index(&op("1", br#"{"t":"a"}"#)).unwrap();
        e.index(&op("2", br#"{"t":"b"}"#)).unwrap();
        // nothing persisted yet: the replication action reports -1
        assert!(e.translog_sync_needed());
        e.update_global_checkpoint_on_primary();
        assert_eq!((e.local_checkpoint(), e.global_checkpoint()), (1, -1));
        // the fsync task persists both; the next action moves the checkpoint
        e.sync_translog().unwrap();
        assert!(!e.translog_sync_needed());
        assert_eq!(e.global_checkpoint(), -1);
        e.maybe_sync_global_checkpoint();
        assert_eq!(e.global_checkpoint(), 1);
        // request durability: the global checkpoint follows each operation
        let mut request = crate::translog_settings::TranslogSettings::default();
        request.durability = crate::translog_settings::Durability::Request;
        e.set_translog_settings(&request);
        assert!(!e.async_durability());
        e.index(&op("3", br#"{"t":"c"}"#)).unwrap();
        assert_eq!(e.global_checkpoint(), 2);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn a_get_can_force_a_synthetic_source() {
        let shard = temp_shard("force-synthetic");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"t":"a","n":[3,1]}"#)).unwrap();
        let forced = SourceRequest { force_synthetic: true, ..SourceRequest::default() };
        // from the translog: the operation parsed again
        assert_eq!(e.get_with_source("1", false, &forced).unwrap().unwrap().source, br#"{"n":[1,3],"t":"a"}"#);
        assert_eq!(e.get("1").unwrap().unwrap().source, br#"{"t":"a","n":[3,1]}"#);
        assert!(e.refresh(Scope::External).unwrap());
        // from the segment's doc values; the cached stored source is kept
        assert_eq!(e.get_with_source("1", false, &forced).unwrap().unwrap().source, br#"{"n":[1,3],"t":"a"}"#);
        assert_eq!(e.get_from_searcher_with_source("1", &forced).unwrap().unwrap().source, br#"{"n":[1,3],"t":"a"}"#);
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, br#"{"t":"a","n":[3,1]}"#);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn slices_scope_the_uid() {
        let shard = temp_shard("slices");
        let mut m = (*mapping()).clone();
        m.slice_enabled = true;
        let mut e = Engine::create(&shard, 1, Arc::new(m), EngineSettings::default()).unwrap();
        let a = e.index(&IndexOp { routing: Some("a"), ..op("1", br#"{"t":"a"}"#) }).unwrap();
        let b = e.index(&IndexOp { routing: Some("b"), ..op("1", br#"{"t":"b"}"#) }).unwrap();
        assert_eq!((a.id.as_str(), a.created, b.id.as_str(), b.created), ("1", true, "1", true));
        assert_eq!(e.get("1#a").unwrap().unwrap().slice.as_deref(), Some("a"));
        assert!(e.get("1#a").unwrap().unwrap().routing.is_none());
        assert!(e.index(&op("1", b"{}")).is_err());
        let d = e.delete(&DeleteOp { routing: Some("b"), ..del("1") }).unwrap();
        assert!(d.found);
        assert!(e.get("1#b").unwrap().is_none());
        assert!(e.refresh(Scope::External).unwrap());
        let got = e.get_from_searcher("1#a").unwrap().unwrap();
        assert_eq!((got.source.as_slice(), got.slice.as_deref()), (br#"{"t":"a"}"#.as_slice(), Some("a")));
        assert!(e.get_from_searcher("1#b").unwrap().is_none());
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn overwrite_and_delete_follow_elasticsearch() {
        let shard = temp_shard("del");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"t":"a"}"#)).unwrap();
        e.index(&op("2", br#"{"t":"b"}"#)).unwrap();
        assert!(e.refresh(Scope::External).unwrap());

        // overwrite: version 2, "updated"
        let r = e.index(&op("1", br#"{"t":"a2"}"#)).unwrap();
        assert_eq!(r, IndexResult { id: "1".into(), version: 2, seq_no: 2, primary_term: 1, created: false });
        // the searcher still sees the first copy until a refresh
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().version, 1);
        let g = e.get("1").unwrap().unwrap();
        assert_eq!((g.version, &g.source[..]), (2, &br#"{"t":"a2"}"#[..]));
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, br#"{"t":"a"}"#);
        // the realtime get's internal refresh wrote the first soft-delete generation
        let names = files(&shard.join("index"));
        for f in ["_0_1.fnm", "_0_1_Lucene90_0.dvd", "_0_1_Lucene90_0.dvm"] {
            assert!(names.contains(&f.to_string()), "{f} missing from {names:?}");
        }
        assert!(e.refresh(Scope::External).unwrap());
        let g = e.get_from_searcher("1").unwrap().unwrap();
        assert_eq!((g.version, g.seq_no), (2, 2));
        assert_eq!(e.doc_count(Scope::External), 2);

        // delete, delete of a missing id, compare-and-set on a deleted id
        let d = e.delete(&del("2")).unwrap();
        assert_eq!(d, DeleteResult { version: 2, seq_no: 3, primary_term: 1, found: true });
        let d = e.delete(&del("3")).unwrap();
        assert_eq!(d, DeleteResult { version: 1, seq_no: 4, primary_term: 1, found: false });
        assert!(e.get("2").unwrap().is_none());
        match e.delete(&DeleteOp { if_seq_no: Some((3, 1)), ..del("2") }) {
            Err(EngineError::VersionConflict { reason }) => assert_eq!(
                reason,
                "[2]: version conflict, required seqNo [3], primary term [1]. but no document was found"
            ),
            other => panic!("{other:?}"),
        }
        match e.index(&IndexOp { if_seq_no: Some((0, 1)), ..op("1", br#"{"t":"z"}"#) }) {
            Err(EngineError::VersionConflict { reason }) => assert_eq!(
                reason,
                "[1]: version conflict, required seqNo [0], primary term [1]. current document has seqNo [2] and primary term [1]"
            ),
            other => panic!("{other:?}"),
        }
        // a create after the delete continues the deleted document's versions
        let mut create = op("2", br#"{"t":"b2"}"#);
        create.op_type = OpType::Create;
        assert_eq!(e.index(&create).unwrap(), IndexResult { id: "2".into(), version: 3, seq_no: 5, primary_term: 1, created: true });
        assert!(e.refresh(Scope::External).unwrap());
        assert_eq!(e.doc_count(Scope::External), 2);
        assert_eq!(e.open_reader(Scope::External).unwrap().num_docs(), 2);
        // generation 1 went away with the reader that used it
        let names = files(&shard.join("index"));
        assert!(names.contains(&"_0_2.fnm".to_string()) && !names.contains(&"_0_1.fnm".to_string()), "{names:?}");

        // the commit records the update generations; _0 is fully deleted
        // but retained (the retention lease still covers its operations)
        assert!(e.flush(false).unwrap());
        let commit = commit_of(&shard, 3);
        let s0 = &commit.segments[0];
        assert_eq!((s0.name.as_str(), s0.dv_gen, s0.field_infos_gen, s0.soft_del_count), ("_0", 2, 2, 2));
        assert_eq!(s0.field_infos_files, ["_0_2.fnm"]);
        let names: Vec<&str> = commit.segments.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["_0", "_1", "_2"]);
        assert_eq!(commit.segments[2].soft_del_count, 2, "two tombstones");

        // a crash after more writes: deletes replay from the translog
        e.delete(&del("1")).unwrap();
        e.index(&op("7", br#"{"t":"g"}"#)).unwrap();
        e.sync_translog().unwrap();
        drop(e);
        let mut e = Engine::open(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert!(e.get("1").unwrap().is_none());
        assert_eq!(e.get("2").unwrap().unwrap().version, 3);
        assert_eq!(e.get("7").unwrap().unwrap().seq_no, 7);
        e.refresh(Scope::External).unwrap();
        assert_eq!(e.doc_count(Scope::External), 2);
        // once the lease and the safe commit move past them, fully deleted
        // segments are dropped at the next commit
        e.set_min_lease_retaining_seq_no(e.global_checkpoint() + 1);
        e.index(&op("8", br#"{"t":"h"}"#)).unwrap();
        e.flush(false).unwrap();
        e.index(&op("9", br#"{"t":"i"}"#)).unwrap();
        e.flush(false).unwrap();
        let names = files(&shard.join("index"));
        assert!(!names.iter().any(|n| n.starts_with("_0.") || n.starts_with("_0_")), "{names:?}");
        e.refresh(Scope::External).unwrap();
        assert_eq!(e.doc_count(Scope::External), 4);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    /// Segment names on disk: which operations refreshed (checked against
    /// Elasticsearch 9.6.0 step by step).
    fn segments_on_disk(shard: &Path) -> Vec<String> {
        files(&shard.join("index")).into_iter().filter_map(|f| f.strip_suffix(".si").map(str::to_string)).collect()
    }

    #[test]
    fn external_versions_come_from_the_request() {
        let shard = temp_shard("extver");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        let ext = |v: i64| IndexOp { version: v, version_type: VersionType::External, ..op("1", br#"{"t":"a"}"#) };
        assert_eq!(e.index(&ext(0)).unwrap().version, 0);
        assert_eq!(e.index(&ext(5)).unwrap().version, 5);
        for stale in [5, 0] {
            match e.index(&ext(stale)) {
                Err(EngineError::VersionConflict { reason }) => assert_eq!(
                    reason,
                    format!("[1]: version conflict, current version [5] is higher or equal to the one provided [{stale}]")
                ),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(e.index(&ext(6)).unwrap().version, 6);
        // an internal write after them bumps the external version
        assert_eq!(e.index(&op("1", br#"{"t":"a"}"#)).unwrap().version, 7);

        // external_gte: equal versions pass, a deleted document's version
        // still guards
        let gte = |v: i64| IndexOp { version: v, version_type: VersionType::ExternalGte, ..op("2", br#"{"t":"b"}"#) };
        let gte_del = |v: i64| DeleteOp { version: v, version_type: VersionType::ExternalGte, ..del("2") };
        assert_eq!(e.index(&gte(5)).unwrap().version, 5);
        match e.delete(&gte_del(4)) {
            Err(EngineError::VersionConflict { reason }) => {
                assert_eq!(reason, "[2]: version conflict, current version [5] is higher than the one provided [4]")
            }
            other => panic!("{other:?}"),
        }
        let d = e.delete(&gte_del(6)).unwrap();
        assert_eq!((d.version, d.found), (6, true));
        let r = e.index(&gte(6)).unwrap();
        assert_eq!((r.version, r.created), (6, true));
        let d = e.delete(&gte_del(6)).unwrap();
        assert_eq!((d.version, d.found), (6, true));
        // a delete of a missing document takes the version it gives
        let d = e.delete(&DeleteOp { version: 9, version_type: VersionType::External, ..del("3") }).unwrap();
        assert_eq!((d.version, d.found), (9, false));
        match e.index(&IndexOp { version: 8, version_type: VersionType::External, ..op("3", b"{}") }) {
            Err(EngineError::VersionConflict { reason }) => {
                assert_eq!(reason, "[3]: version conflict, current version [9] is higher or equal to the one provided [8]")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn synthetic_source_is_rebuilt_and_merges_prune_its_recovery_size() {
        use es_data::mapping::{SourceConfig, SourceKeepMode, SourceMode};
        let shard = temp_shard("synth");
        let mut m = Mapping::parse(&serde_json::json!({"properties": {"t": {"type": "keyword"}, "n": {"type": "long"}}})).unwrap();
        m.source = SourceConfig { mode: SourceMode::Synthetic, keep: SourceKeepMode::None, synthetic_recovery: true };
        let mut e = Engine::create(&shard, 1, Arc::new(m), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"t": "a", "n": [2, 1]}"#)).unwrap();
        // from the refreshed segment, then from the translog operation
        assert_eq!(e.get("1").unwrap().unwrap().source, br#"{"n":[1,2],"t":"a"}"#);
        e.index(&op("2", br#"{"t": "b"}"#)).unwrap();
        assert_eq!(e.get("2").unwrap().unwrap().source, br#"{"t":"b"}"#);
        assert_eq!(segments_on_disk(&shard), ["_0"], "served from the translog");
        // the history reads each document's synthetic source
        assert_eq!(history_sources(&mut e, 0, 1, true), [(0, r#"{"n":[1,2],"t":"a"}"#.to_string()), (1, r#"{"t":"b"}"#.to_string())]);
        e.flush(false).unwrap();
        e.set_min_lease_retaining_seq_no(e.global_checkpoint() + 1);
        e.index(&op("3", br#"{"n":3}"#)).unwrap();
        e.flush(false).unwrap();
        // the retention query keeps seq_no >= 2: only the last document
        // keeps its _recovery_source_size
        e.force_merge(true, 1, false, "u").unwrap();
        let reader = e.open_reader(Scope::External).unwrap();
        assert_eq!(reader.leaves.len(), 1);
        let sizes = reader.leaves[0].seg.numeric_dv_by_doc(es_data::synthetic::RECOVERY_SOURCE_SIZE).unwrap().unwrap();
        let kept: Vec<i64> = sizes.into_iter().flatten().collect();
        assert_eq!(kept, [br#"{"n":3}"#.len() as i64]);
        drop(reader);
        // the documents without a recovery source size are left out of the
        // history, or fail a full range
        assert_eq!(history_sources(&mut e, 0, 2, false), [(2, r#"{"n":3}"#.to_string())]);
        match e.changes_snapshot(0, 2, true) {
            Err(EngineError::Document(d)) => assert_eq!(d.reason, "source not found for seqno=0 from_seqno=0 to_seqno=2"),
            other => panic!("{other:?}"),
        }
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, br#"{"n":[1,2],"t":"a"}"#);
        assert_eq!(e.get_from_searcher("3").unwrap().unwrap().source, br#"{"n":3}"#);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn writing_the_indexing_buffer_empties_it() {
        let shard = temp_shard("membuf");
        let m = serde_json::json!({"properties": {"a": {"type": "long"}, "t": {"type": "keyword"}}});
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), EngineSettings::default()).unwrap();
        assert_eq!(e.index_buffer_ram_bytes_used(), 0);
        e.index(&op("1", br#"{"a": 1, "t": "x"}"#)).unwrap();
        e.index(&op("2", br#"{"a": 2, "t": "y"}"#)).unwrap();
        let used = e.index_buffer_ram_bytes_used();
        assert!(used > e.index_writer_ram_bytes_used() && e.index_writer_ram_bytes_used() > 0, "{used}");
        e.write_indexing_buffer().unwrap();
        assert_eq!(e.index_buffer_ram_bytes_used(), 0);
        // the documents left the buffer for a segment of the internal reader
        assert_eq!(segments_on_disk(&shard).len(), 1);
        e.activate_throttling();
        e.activate_throttling();
        assert!(e.is_throttled());
        e.deactivate_throttling();
        assert!(e.is_throttled());
        e.deactivate_throttling();
        assert!(!e.is_throttled());
        assert!(e.throttle_time_millis() >= 0);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    /// The seq_no and source of each index operation of the history
    fn history_sources(e: &mut Engine, from: i64, to: i64, full: bool) -> Vec<(i64, String)> {
        e.changes_snapshot(from, to, full)
            .unwrap()
            .into_iter()
            .filter_map(|o| match o {
                Operation::Index { seq_no, source, .. } => Some((seq_no, String::from_utf8(source).unwrap())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_filtered_or_disabled_source_keeps_a_recovery_source_until_merged_away() {
        let read = |e: &mut Engine| -> Vec<(Option<String>, Option<String>, Option<i64>)> {
            e.refresh(Scope::External).unwrap();
            let r = e.open_reader(Scope::External).unwrap();
            let mut out = Vec::new();
            for l in &r.leaves {
                let markers = l.seg.numeric_dv_by_doc(es_data::document::RECOVERY_SOURCE).unwrap();
                for (d, doc) in l.seg.stored_documents().unwrap().iter().enumerate() {
                    let field = |name: &str| {
                        doc.iter().find_map(|f| match &f.value {
                            StoredValue::Binary(b) if l.seg.fields[f.field_number as usize].name == name => {
                                Some(String::from_utf8(b.clone()).unwrap())
                            }
                            _ => None,
                        })
                    };
                    let marker = markers.as_ref().and_then(|m| m[d].first().copied());
                    out.push((field("_source"), field(es_data::document::RECOVERY_SOURCE), marker));
                }
            }
            out
        };
        // includes: the filtered source is stored, the source as sent kept
        // for recovery
        let shard = temp_shard("srcfilter");
        let m = serde_json::json!({"_source": {"includes": ["a"]}, "properties": {"a": {"type": "long"}, "b": {"type": "long"}}});
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"a": 1, "b": 2}"#)).unwrap();
        // a realtime get from the translog filters as the stored field is
        assert_eq!(e.get("1").unwrap().unwrap().source, br#"{"a":1}"#);
        assert_eq!(read(&mut e), [(Some(r#"{"a":1}"#.into()), Some(r#"{"a": 1, "b": 2}"#.into()), Some(1))]);
        // the history reads the recovery source, the source as sent
        assert_eq!(history_sources(&mut e, 0, 0, true), [(0, r#"{"a": 1, "b": 2}"#.to_string())]);
        e.flush(false).unwrap();
        e.set_min_lease_retaining_seq_no(e.global_checkpoint() + 1);
        e.index(&op("2", br#"{"b": 3}"#)).unwrap();
        e.flush(false).unwrap();
        // the retention query keeps seq_no >= 1: the first document loses
        // its recovery source, stored field and marker alike (the forced
        // merge interleaves the segments, the smaller first)
        e.force_merge(true, 1, false, "u").unwrap();
        assert_eq!(
            read(&mut e),
            [(Some("{}".into()), Some(r#"{"b": 3}"#.into()), Some(1)), (Some(r#"{"a":1}"#.into()), None, None)]
        );
        // a document whose recovery source was pruned reads its _source
        assert_eq!(history_sources(&mut e, 0, 1, true), [(0, r#"{"a":1}"#.to_string()), (1, r#"{"b": 3}"#.to_string())]);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();

        // enabled false: no _source, the source as sent kept for recovery
        let shard = temp_shard("srcoff");
        let m = serde_json::json!({"_source": {"enabled": false}, "properties": {"a": {"type": "long"}}});
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"a": 1}"#)).unwrap();
        assert_eq!(e.get("1").unwrap().unwrap().source, b"");
        assert_eq!(read(&mut e), [(None, Some(r#"{"a": 1}"#.into()), Some(1))]);
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, b"");
        assert_eq!(history_sources(&mut e, 0, 0, true), [(0, r#"{"a": 1}"#.to_string())]);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn merged_fields_take_their_index_wide_numbers() {
        let shard = temp_shard("mergenum");
        let m = Mapping::parse(&serde_json::json!({"properties": {"foo": {"type": "keyword"}, "a": {"type": "long"}}})).unwrap();
        let mut e = Engine::create(&shard, 1, Arc::new(m), EngineSettings::default()).unwrap();
        // the soft-deleted copy stays (the first segment, and its field
        // infos, would be dropped otherwise)
        e.set_min_lease_retaining_seq_no(0);
        e.index(&op("1", br#"{"foo": "bar"}"#)).unwrap();
        e.flush(false).unwrap();
        // `a`, then the soft-deletes field, take the next numbers of the
        // index; the update generation of the first segment numbers the
        // soft-deletes field after that segment's own fields, as `a` is
        e.index(&op("2", br#"{"a": 1}"#)).unwrap();
        e.index(&op("1", br#"{"foo": "baz"}"#)).unwrap();
        e.flush(false).unwrap();
        e.force_merge(true, 1, false, "u").unwrap();
        let reader = e.open_reader(Scope::Internal).unwrap();
        assert_eq!(reader.leaves.len(), 1);
        let numbers: Vec<(String, i32)> = reader.leaves[0].seg.fields.iter().map(|f| (f.name.clone(), f.number)).collect();
        let a = numbers.iter().find(|(n, _)| n == "a").unwrap().1;
        let soft = numbers.iter().find(|(n, _)| n == "__soft_deletes").unwrap().1;
        assert_eq!(soft, a + 1, "{numbers:?}");
        let mut unique: Vec<i32> = numbers.iter().map(|(_, n)| *n).collect();
        unique.dedup();
        assert_eq!(unique.len(), numbers.len(), "{numbers:?}");
        drop(reader);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn time_based_readers_sort_their_segments_by_latest_timestamp() {
        // DataStream.TIMESERIES_LEAF_READERS_SORTER: newest @timestamp
        // first, a segment without one last, ties in segment order
        let leaf_ids = |mapping: serde_json::Value, docs: &[&[u8]]| -> Vec<String> {
            let shard = temp_shard("leaf_sort");
            let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&mapping).unwrap()), EngineSettings::default()).unwrap();
            for (i, d) in docs.iter().enumerate() {
                e.index(&op(&i.to_string(), d)).unwrap();
                e.refresh(Scope::External).unwrap();
            }
            let r = e.open_reader(Scope::External).unwrap();
            let ids = r
                .leaves
                .iter()
                .map(|l| {
                    let stored = l.seg.stored_documents().unwrap();
                    stored[0]
                        .iter()
                        .find_map(|f| match &f.value {
                            StoredValue::Binary(b) if l.seg.fields[f.field_number as usize].name == "_id" => Some(es_codec::uid::decode_id(b)),
                            _ => None,
                        })
                        .unwrap()
                })
                .collect();
            assert_eq!(r.leaves.iter().map(|l| l.doc_base).collect::<Vec<_>>(), [0, 1, 2, 3]);
            drop(e);
            std::fs::remove_dir_all(&shard).unwrap();
            ids
        };
        let docs: &[&[u8]] =
            &[br#"{"@timestamp": "2021-08-01"}"#, br#"{"@timestamp": "2021-08-03"}"#, br#"{"x": 1}"#, br#"{"@timestamp": "2021-08-02"}"#];
        let dated = serde_json::json!({"properties": {"@timestamp": {"type": "date"}, "x": {"type": "long"}}});
        assert_eq!(leaf_ids(dated, docs), ["1", "3", "0", "2"]);
        // not a date (or not mapped when the engine started): segment order
        let long = serde_json::json!({"properties": {"@timestamp": {"type": "long"}, "x": {"type": "long"}}});
        let docs: &[&[u8]] = &[br#"{"@timestamp": 1}"#, br#"{"@timestamp": 3}"#, br#"{"x": 1}"#, br#"{"@timestamp": 2}"#];
        assert_eq!(leaf_ids(long, docs), ["0", "1", "2", "3"]);
    }

    #[test]
    fn nested_blocks_are_updated_and_deleted_whole() {
        use core_codec_lucene::search::{self, Query, ScoreMode};
        let shard = temp_shard("nested");
        let m = serde_json::json!({"properties": {"t": {"type": "keyword"}, "n": {"type": "nested", "properties": {"k": {"type": "keyword"}}}}});
        let mapping = Arc::new(Mapping::parse(&m).unwrap());
        let live_docs = |e: &mut Engine| -> usize {
            e.refresh(Scope::External).unwrap();
            let r = e.open_reader(Scope::External).unwrap();
            r.leaves.iter().map(|l| (0..l.seg.max_doc).filter(|d| l.live.as_ref().is_none_or(|b| b[*d as usize])).count()).sum()
        };
        let joined = |e: &mut Engine, k: &str| -> Vec<String> {
            e.refresh(Scope::External).unwrap();
            let mut r = e.open_reader(Scope::External).unwrap();
            let q = Query::ToParentBlockJoin {
                child: Box::new(Query::Term { field: "n.k".into(), term: k.as_bytes().to_vec() }),
                parents: Box::new(Query::FieldExists { field: "_primary_term".into() }),
                score_mode: ScoreMode::Avg,
            };
            let mut ids: Vec<String> = search::matching_docs(&mut r, &q)
                .unwrap()
                .iter()
                .enumerate()
                .flat_map(|(leaf, docs)| docs.iter().map(move |d| (leaf, *d)))
                .map(|(leaf, d)| {
                    let stored = r.leaves[leaf].seg.stored_documents().unwrap();
                    let id = stored[d as usize].iter().find_map(|f| match &f.value {
                        StoredValue::Binary(b) if r.leaves[leaf].seg.fields[f.field_number as usize].name == "_id" => {
                            Some(es_codec::uid::decode_id(b))
                        }
                        _ => None,
                    });
                    id.expect("a root document")
                })
                .collect();
            ids.sort();
            ids
        };
        let mut e = Engine::create(&shard, 1, mapping.clone(), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"t": "a", "n": [{"k": "x"}, {"k": "y"}]}"#)).unwrap();
        e.index(&op("2", br#"{"t": "b", "n": {"k": "x"}}"#)).unwrap();
        assert_eq!(live_docs(&mut e), 5);
        assert_eq!(joined(&mut e, "x"), ["1", "2"]);
        // the buffered block of "1" is soft-deleted whole
        e.index(&op("1", br#"{"t": "a", "n": [{"k": "z"}]}"#)).unwrap();
        assert_eq!(live_docs(&mut e), 4);
        assert_eq!(joined(&mut e, "x"), ["2"]);
        assert_eq!(joined(&mut e, "z"), ["1"]);
        e.flush(false).unwrap();
        drop(e);
        // reopened: the version map learns the blocks from _primary_term
        let mut e = Engine::open(&shard, 1, mapping.clone(), EngineSettings::default()).unwrap();
        e.delete(&del("2")).unwrap();
        assert_eq!(live_docs(&mut e), 2);
        e.index(&op("1", br#"{"t": "a", "n": [{"k": "x"}, {"k": "x"}, {"k": "w"}]}"#)).unwrap();
        assert_eq!(live_docs(&mut e), 4);
        assert_eq!(joined(&mut e, "x"), ["1"]);
        // a merge keeps the blocks together
        e.force_merge(true, 1, false, "u").unwrap();
        // SegmentInfo.hasBlocks: set by a block of more than one document
        // and carried through the merge; a segment of single documents
        // has none
        let has_blocks = |e: &mut Engine| -> Vec<bool> {
            e.refresh(Scope::External).unwrap();
            e.open_reader(Scope::External).unwrap().leaves.iter().map(|l| l.seg.has_blocks).collect()
        };
        assert_eq!(has_blocks(&mut e), [true]);
        e.index(&op("1", br#"{"t": "a"}"#)).unwrap();
        assert_eq!(live_docs(&mut e), 1);
        assert!(joined(&mut e, "x").is_empty());
        assert_eq!(has_blocks(&mut e).last(), Some(&false));
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn sorted_flushes_move_the_version_map() {
        use core_codec_lucene::index_sort::{NumericMissing, NumericSelector, NumericType, SortField};
        let shard = temp_shard("sorted");
        let m = serde_json::json!({"properties": {"rank": {"type": "long"}, "n": {"type": "nested"}}});
        let mapping = Arc::new(Mapping::parse(&m).unwrap());
        let settings = EngineSettings {
            index_sort: vec![SortField::SortedNumeric {
                field: "rank".into(),
                numeric_type: NumericType::Long,
                reverse: false,
                selector: NumericSelector::Min,
                missing: Some(NumericMissing::Long(i64::MAX)),
            }],
            parent_field: Some(crate::index_sort::ROOT_DOC_FIELD_NAME.into()),
            ..EngineSettings::default()
        };
        // the live root documents' ids and sources, in index order
        let live = |e: &mut Engine| -> Vec<(String, String)> {
            e.refresh(Scope::External).unwrap();
            let r = e.open_reader(Scope::External).unwrap();
            let mut out = Vec::new();
            for l in &r.leaves {
                let stored = l.seg.stored_documents().unwrap();
                for (d, doc) in stored.iter().enumerate() {
                    if !l.live.as_ref().is_none_or(|b| b[d]) {
                        continue;
                    }
                    let field = |name: &str| {
                        doc.iter().find_map(|f| match &f.value {
                            StoredValue::Binary(b) if l.seg.fields[f.field_number as usize].name == name => Some(b.clone()),
                            _ => None,
                        })
                    };
                    if let (Some(id), Some(src)) = (field("_id"), field("_source")) {
                        out.push((es_codec::uid::decode_id(&id), String::from_utf8(src).unwrap()));
                    }
                }
            }
            out
        };
        let mut e = Engine::create(&shard, 1, mapping.clone(), settings.clone()).unwrap();
        e.index(&op("1", br#"{"rank": 3}"#)).unwrap();
        e.index(&op("2", br#"{"rank": 1}"#)).unwrap();
        // a soft delete inside the buffer follows its document through the sort
        e.index(&op("1", br#"{"rank": 5}"#)).unwrap();
        e.index(&op("3", br#"{"rank": 2, "n": [{}, {}]}"#)).unwrap();
        let ids = |v: Vec<(String, String)>| v.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(live(&mut e)), ["2", "3", "1"]);
        // the version map points at the sorted documents: these updates
        // soft-delete "1" (last) and the block of "3" (in the middle)
        e.index(&op("1", br#"{"rank": 0}"#)).unwrap();
        e.delete(&del("3")).unwrap();
        e.index(&op("4", br#"{}"#)).unwrap();
        let docs = live(&mut e);
        assert_eq!(docs, [("2".into(), r#"{"rank": 1}"#.into()), ("1".into(), r#"{"rank": 0}"#.into()), ("4".into(), "{}".into())]);
        // a merge interleaves the sorted segments
        e.force_merge(true, 1, false, "u").unwrap();
        assert_eq!(ids(live(&mut e)), ["1", "2", "4"]);
        let sorts = |e: &mut Engine| -> Vec<usize> {
            e.refresh(Scope::External).unwrap();
            e.open_reader(Scope::External).unwrap().leaves.iter().map(|l| l.seg.index_sort.len()).collect()
        };
        assert_eq!(sorts(&mut e), [1]);
        e.flush(false).unwrap();
        drop(e);
        // reopened with the same sort, and refused with another
        let mut e = Engine::open(&shard, 1, mapping.clone(), settings.clone()).unwrap();
        e.index(&op("2", br#"{"rank": 9}"#)).unwrap();
        assert_eq!(ids(live(&mut e)), ["1", "4", "2"]);
        e.flush(false).unwrap();
        drop(e);
        let mut other = settings.clone();
        if let SortField::SortedNumeric { reverse, .. } = &mut other.index_sort[0] {
            *reverse = true;
        }
        let err = Engine::open(&shard, 1, mapping.clone(), other).err().expect("a changed sort").to_string();
        assert!(err.starts_with("cannot change previous indexSort=<sortednumeric: \"rank\">"), "{err}");
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn realtime_gets_read_tracked_operations_from_the_translog() {
        let shard = temp_shard("gets");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        e.index(&op("1", br#"{"n":1}"#)).unwrap();
        // the first get finds no location: tracking starts, the reader refreshes
        assert_eq!(e.get("1").unwrap().unwrap().source, br#"{"n":1}"#);
        assert_eq!(segments_on_disk(&shard), ["_0"]);
        e.index(&op("2", br#"{"n":2}"#)).unwrap();
        let g = e.get("2").unwrap().unwrap();
        assert_eq!((g.seq_no, g.version, g.source.as_slice()), (1, 1, br#"{"n":2}"#.as_slice()));
        assert_eq!(segments_on_disk(&shard), ["_0"], "served from the translog");
        e.index(&op("1", br#"{"n":3}"#)).unwrap();
        let g = e.get("1").unwrap().unwrap();
        assert_eq!((g.seq_no, g.version, g.source.as_slice()), (2, 2, br#"{"n":3}"#.as_slice()));
        assert!(e.get("7").unwrap().is_none());
        assert_eq!(segments_on_disk(&shard), ["_0"]);
        e.refresh(Scope::External).unwrap();
        assert_eq!(segments_on_disk(&shard), ["_0", "_1"]);
        assert_eq!(e.get("1").unwrap().unwrap().version, 2);
        e.delete(&del("2")).unwrap();
        assert!(e.get("2").unwrap().is_none());
        assert_eq!(segments_on_disk(&shard), ["_0", "_1"]);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn auto_id_appends_make_the_version_map_unsafe() {
        let shard = temp_shard("autoid");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        let ids: Vec<String> = (0..9).map(|i| format!("auto{i}")).collect();
        let auto = |i: usize| {
            let mut o = op(&ids[i], br#"{"n":1}"#);
            o.op_type = OpType::Create;
            o.auto_generated_id_timestamp = 1_000 + i as i64;
            o
        };
        e.index(&auto(1)).unwrap();
        e.index(&auto(2)).unwrap();
        assert!(segments_on_disk(&shard).is_empty());
        // an explicit id on an unsafe map: refresh first
        e.index(&op("x", br#"{"n":3}"#)).unwrap();
        assert_eq!(segments_on_disk(&shard), ["_0"]);
        e.index(&auto(3)).unwrap(); // safe access now: recorded
        e.get("x").unwrap().unwrap(); // in the map, no location: refresh
        assert_eq!(segments_on_disk(&shard), ["_0", "_1"]);
        e.index(&auto(4)).unwrap(); // still safe (inherited)
        e.refresh(Scope::External).unwrap(); // the map saw an op: safe access lapses
        assert_eq!(segments_on_disk(&shard), ["_0", "_1", "_2"]);
        e.index(&auto(5)).unwrap(); // unsafe again
        e.get("x").unwrap().unwrap(); // unsafe map: refresh
        assert_eq!(segments_on_disk(&shard), ["_0", "_1", "_2", "_3"]);
        e.index(&auto(6)).unwrap();
        e.refresh(Scope::External).unwrap();
        e.refresh(Scope::External).unwrap(); // nothing seen: safe access inherited
        e.index(&auto(7)).unwrap();
        assert_eq!(e.delete(&del("zz")).unwrap().found, false);
        e.index(&auto(8)).unwrap();
        assert!(e.get("zz").unwrap().is_none());
        assert_eq!(segments_on_disk(&shard), ["_0", "_1", "_2", "_3", "_4"]);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn a_second_engine_cannot_open_a_locked_shard() {
        let shard = temp_shard("lock");
        let e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert!(Engine::open(&shard, 1, mapping(), EngineSettings::default()).is_err());
        drop(e);
        assert!(Engine::open(&shard, 1, mapping(), EngineSettings::default()).is_ok());
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn time_series_doc_values_format_round_trips_through_flush_and_merge() {
        let shard = temp_shard("tsdbdv");
        let m = serde_json::json!({"properties": {
            "t": {"type": "keyword"}, "n": {"type": "long"}, "b": {"type": "binary", "doc_values": true}
        }});
        let settings = EngineSettings {
            compound: false,
            codec: es_codec::es_writer::CodecOptions {
                tsdb_doc_values: Some(es_codec::tsdb_dv_writer::TsdbFormat::es819(
                    es_codec::tsdb_dv_writer::NUMERIC_BLOCK_SHIFT,
                    true,
                )),
                zstd_stored_fields: false,
                synthetic_id: None,
                es812_postings: false,
                plain_id_postings: false,
                vectordb_columnar: false,
            },
            ..EngineSettings::default()
        };
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), settings).unwrap();
        e.index(&op("1", br#"{"t": "b", "n": [3, 1]}"#)).unwrap();
        e.index(&op("2", br#"{"t": "a", "b": "AQI="}"#)).unwrap();
        e.flush(false).unwrap();
        e.index(&op("3", br#"{"n": -7}"#)).unwrap();
        e.flush(false).unwrap();
        let on_disk = files(&shard.join("index"));
        for name in ["_0_ES8193TSDB_0.dvd", "_0_ES8193TSDB_0.dvm", "_0_ES8193TSDB_0.dvs", "_0_Lucene90_0.dvm"] {
            assert!(on_disk.iter().any(|f| f == name), "{name} in {on_disk:?}");
        }
        type Columns = (Vec<Vec<i64>>, Vec<Vec<i64>>, Vec<Vec<String>>);
        let read = |e: &mut Engine| -> Vec<Columns> {
            e.refresh(Scope::External).unwrap();
            let reader = e.open_reader(Scope::External).unwrap();
            let mut out = Vec::new();
            for leaf in &reader.leaves {
                let format = |name: &str| {
                    let f = leaf.seg.fields.iter().find(|f| f.name == name).unwrap();
                    f.attributes["PerFieldDocValuesFormat.format"].clone()
                };
                assert_eq!(format("n"), "ES8193TSDB");
                assert_eq!(format("_seq_no"), "ES8193TSDB");
                assert_eq!(format("_primary_term"), "Lucene90");
                let n = leaf.seg.numeric_dv_by_doc("n").unwrap().unwrap();
                let seq = leaf.seg.numeric_dv_by_doc("_seq_no").unwrap().unwrap();
                let t = match leaf.seg.ordinal_dv_by_doc("t").unwrap() {
                    Some((ords, terms)) => ords
                        .iter()
                        .map(|o| o.iter().map(|&i| String::from_utf8(terms[i as usize].clone()).unwrap()).collect())
                        .collect(),
                    None => vec![Vec::new(); leaf.seg.max_doc as usize],
                };
                out.push((n, seq, t));
            }
            out
        };
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            read(&mut e),
            [
                (vec![vec![1, 3], vec![]], vec![vec![0], vec![1]], vec![s(&["b"]), s(&["a"])]),
                (vec![vec![-7]], vec![vec![2]], vec![s(&[])]),
            ]
        );
        // the default merge reads both formats and writes them again (the
        // forced merge's shuffle puts the newer segment first)
        e.force_merge(true, 1, false, "u").unwrap();
        assert_eq!(
            read(&mut e),
            [(vec![vec![-7], vec![1, 3], vec![]], vec![vec![2], vec![0], vec![1]], vec![s(&[]), s(&["b"]), s(&["a"])])]
        );
        // the binary field's ZSTD block (CustomBinaryDocValuesField: count,
        // then length and bytes per value) survives the merge
        let reader = e.open_reader(Scope::External).unwrap();
        let leaf = &reader.leaves[0];
        assert_eq!(leaf.seg.fields.iter().find(|f| f.name == "b").unwrap().attributes["PerFieldDocValuesFormat.format"], "ES8193TSDB");
        assert_eq!(leaf.seg.binary_dv_by_doc("b").unwrap().unwrap(), [None, None, Some(vec![1, 2, 1, 2])]);
        drop(reader);
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, br#"{"t": "b", "n": [3, 1]}"#);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn a_synthetic_source_reads_nested_paths_from_legacy_postings() {
        use es_data::mapping::{SourceConfig, SourceKeepMode, SourceMode};
        // a logsdb index keeps _nested_path in ES812Postings, which the
        // get path reads to find a root's nested documents
        let shard = temp_shard("es812nested");
        let m = serde_json::json!({"properties": {"a": {"type": "nested", "properties": {"b": {"type": "long"}}}}});
        let mut m = Mapping::parse(&m).unwrap();
        m.source = SourceConfig { mode: SourceMode::Synthetic, keep: SourceKeepMode::None, synthetic_recovery: true };
        let settings = EngineSettings {
            codec: es_codec::es_writer::CodecOptions { es812_postings: true, ..Default::default() },
            ..EngineSettings::default()
        };
        let mut e = Engine::create(&shard, 1, Arc::new(m), settings).unwrap();
        e.index(&op("1", br#"{"a": [{"b": 1}, {"b": 2}]}"#)).unwrap();
        e.flush(false).unwrap();
        e.refresh(Scope::External).unwrap();
        assert_eq!(e.get_from_searcher("1").unwrap().unwrap().source, br#"{"a":[{"b":1},{"b":2}]}"#);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn legacy_postings_format_round_trips_through_flush_and_merge() {
        let shard = temp_shard("es812");
        let m = serde_json::json!({"properties": {"body": {"type": "text"}, "tag": {"type": "keyword"}}});
        let settings = EngineSettings {
            compound: false,
            codec: es_codec::es_writer::CodecOptions { es812_postings: true, ..Default::default() },
            ..EngineSettings::default()
        };
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), settings).unwrap();
        // a term in more than a block of documents (skip data) and with
        // more than a block of positions
        for i in 0..300 {
            let doc = format!(r#"{{"body": "w{} common common", "tag": "t{}"}}"#, i % 3, i % 2);
            e.index(&op(&i.to_string(), doc.as_bytes())).unwrap();
            if i == 149 {
                e.flush(false).unwrap();
            }
        }
        e.flush(false).unwrap();
        let on_disk = files(&shard.join("index"));
        for name in ["_0_ES812Postings_0.doc", "_0_ES812Postings_0.pos", "_0_0.tim", "_1_ES812Postings_0.tmd"] {
            assert!(on_disk.iter().any(|f| f == name), "{name} in {on_disk:?}");
        }
        assert!(!on_disk.iter().any(|f| f.ends_with(".psm")), "{on_disk:?}");
        let read = |e: &mut Engine| -> Vec<(usize, Vec<i32>, usize)> {
            e.refresh(Scope::External).unwrap();
            let mut reader = e.open_reader(Scope::External).unwrap();
            let mut out = Vec::new();
            for leaf in &mut reader.leaves {
                let format = |name: &str| leaf.seg.field(name).unwrap().attributes["PerFieldPostingsFormat.format"].clone();
                assert_eq!(format("body"), "ES812Postings");
                assert_eq!(format("_id"), "ES87BloomFilter");
                let body = leaf.seg.all_postings("body").unwrap().unwrap();
                let common = &body.iter().find(|(t, _)| t == b"common").unwrap().1;
                assert!(common.iter().all(|(_, freq, positions, _)| *freq == 2 && positions == &[1, 2]));
                let ids = leaf.seg.all_postings("_id").unwrap().unwrap();
                let tag = leaf.seg.all_postings("tag").unwrap().unwrap();
                out.push((common.len(), tag.iter().map(|(_, p)| p.len() as i32).collect(), ids.len()));
            }
            out
        };
        assert_eq!(read(&mut e), [(150, vec![75, 75], 150), (150, vec![75, 75], 150)]);
        e.force_merge(true, 1, false, "u").unwrap();
        assert_eq!(read(&mut e), [(300, vec![150, 150], 300)]);
        assert_eq!(e.get_from_searcher("7").unwrap().unwrap().source, br#"{"body": "w1 common common", "tag": "t1"}"#);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }

    #[test]
    fn legacy_postings_format_keeps_offsets_through_flush_and_merge() {
        let shard = temp_shard("es812off");
        let m = serde_json::json!({"properties": {"body": {"type": "text", "index_options": "offsets"}}});
        let settings = EngineSettings {
            compound: false,
            codec: es_codec::es_writer::CodecOptions { es812_postings: true, ..Default::default() },
            ..EngineSettings::default()
        };
        let mut e = Engine::create(&shard, 1, Arc::new(Mapping::parse(&m).unwrap()), settings).unwrap();
        // more than a block of documents and of positions: the offsets go
        // to .pay in blocks and to .pos in the tail, the skip data points
        // into .pay
        for i in 0..300 {
            let doc = format!(r#"{{"body": "w{} common commonx common"}}"#, i % 3);
            e.index(&op(&i.to_string(), doc.as_bytes())).unwrap();
            if i == 149 {
                e.flush(false).unwrap();
            }
        }
        e.flush(false).unwrap();
        let on_disk = files(&shard.join("index"));
        assert!(on_disk.iter().any(|f| f == "_0_ES812Postings_0.pay"), "{on_disk:?}");
        let read = |e: &mut Engine| -> Vec<usize> {
            e.refresh(Scope::External).unwrap();
            let mut reader = e.open_reader(Scope::External).unwrap();
            let mut out = Vec::new();
            for leaf in &mut reader.leaves {
                let body = leaf.seg.all_postings("body").unwrap().unwrap();
                let common = &body.iter().find(|(t, _)| t == b"common").unwrap().1;
                for (_, freq, positions, offsets) in common {
                    assert_eq!((*freq, positions.as_slice()), (2, &[1, 3][..]));
                    // "wN common commonx common": the second word starts
                    // after "wN "
                    assert_eq!(offsets.as_slice(), &[(3, 9), (18, 24)][..]);
                }
                out.push(common.len());
            }
            out
        };
        assert_eq!(read(&mut e), [150, 150]);
        e.force_merge(true, 1, false, "u").unwrap();
        assert_eq!(read(&mut e), [300]);
        drop(e);
        std::fs::remove_dir_all(&shard).unwrap();
    }
}
