// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java
//     (index/planIndexingAsPrimary, refresh scopes, refreshIfNeeded,
//      flushHoldingLock, shouldPeriodicallyFlush, commitIndexWriter,
//      recoverFromTranslogInternal, realtime get)
//   server/src/main/java/org/elasticsearch/index/engine/LiveVersionMap.java
//   server/src/main/java/org/elasticsearch/index/seqno/LocalCheckpointTracker.java
//   server/src/main/java/org/elasticsearch/index/engine/SoftDeletesPolicy.java (getMinRetainedSeqNo)
//   server/src/main/java/org/elasticsearch/index/store/Store.java (createEmpty, associateIndexWithNewTranslog)
//   server/src/main/java/org/elasticsearch/index/VersionType.java, VersionConflictEngineException.java (messages)
//
// One shard's write path. Documents are parsed by es-data and buffered in an
// in-memory IndexingChain (Lucene's DocumentsWriterPerThread). A refresh
// flushes the buffer into a new Elasticsearch96 segment on disk and makes
// it visible to one of two reader scopes: INTERNAL (version lookups,
// realtime get) or EXTERNAL (search). A flush rolls the translog, writes
// the next segments_N with Elasticsearch's commit user data, and trims the
// translog generations the new safe commit no longer needs. Opening an
// existing shard replays the translog operations above the commit's local
// checkpoint.
//
// Explicit limits (feature_not_supported, never silent): overwriting or
// deleting an existing document (soft-delete doc-values updates are not
// ported yet), external versioning, translog delete operations on replay,
// shards holding deleted documents written by Elasticsearch.
//
// JVM artifacts not carried over: the engine/flush/refresh lock zoo and
// ReferenceManager reader handoff (one mutex serialises a shard here), the
// version map's archive/tombstone pruning (all live ids are tracked),
// the indexing memory controller's buffer accounting.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::indexing_chain::{DocField, DocValue, IndexingChain};
use core_codec_lucene::java_hash::hash_map_order;
use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use core_codec_lucene::segment_infos;
use core_codec_lucene::segment_writer::{
    build_segments_n, long_to_sortable_bytes, new_segment_id, to_base36, CommitParams, CommitSegment,
};
use core_codec_lucene::stored_fields::StoredValue;
use es_codec::translog_ops::{Operation, NO_OPS_PERFORMED, UNASSIGNED_SEQ_NO, UNSET_AUTO_GENERATED_TIMESTAMP};
use es_data::document::{es_norm, parse_routed_document, DocError, SeqNos};
use es_data::mapping::Mapping;

use crate::translog::Translog;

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
pub const ES_VERSION_KEY: &str = "es_version";

const INDEX_DIR: &str = "index";
const TRANSLOG_DIR: &str = "translog";
const WRITE_LOCK: &str = "write.lock";

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone)]
pub enum EngineError {
    /// version_conflict_engine_exception (409); `reason` is the full message
    VersionConflict { reason: String },
    /// a document / mapping error rendered as Elasticsearch renders it
    Document(DocError),
    /// a valid request this port does not handle yet (400 feature_not_supported)
    NotSupported(String),
    /// unexpected failure (500)
    Internal(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::VersionConflict { reason } => write!(f, "version_conflict_engine_exception: {reason}"),
            EngineError::Document(e) => write!(f, "{}: {}", e.error_type, e.reason),
            EngineError::NotSupported(r) => write!(f, "feature_not_supported: {r}"),
            EngineError::Internal(r) => write!(f, "{r}"),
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
    pub id: &'a str,
    pub source: &'a [u8],
    pub routing: Option<&'a str>,
    pub op_type: OpType,
    /// if_seq_no / if_primary_term (both or neither)
    pub if_seq_no: Option<(i64, i64)>,
    /// set for auto-generated ids (append-only optimisation)
    pub auto_generated_id_timestamp: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexResult {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Internal,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocLoc {
    /// docID within the in-memory buffer
    Buffer(i32),
    /// (index into segments, docID within the segment)
    Segment(usize, i32),
}

/// LiveVersionMap entry (every live id is tracked here).
#[derive(Debug, Clone, Copy)]
struct VersionValue {
    version: i64,
    seq_no: i64,
    term: i64,
    loc: DocLoc,
}

#[derive(Debug, Clone)]
struct SegmentEntry {
    name: String,
    id: [u8; ID_LENGTH],
    sci_id: [u8; ID_LENGTH],
    max_doc: i32,
}

/// A realtime get result.
#[derive(Debug, Clone)]
pub struct GetResult {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub routing: Option<String>,
    pub source: Vec<u8>,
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
}

impl Default for EngineSettings {
    fn default() -> Self {
        EngineSettings {
            compound: true,
            flush_threshold_size: 10 * 1024 * 1024 * 1024,
            flush_threshold_age_ms: 60_000,
            generation_threshold_size: 64 * 1024 * 1024,
        }
    }
}

pub struct Engine {
    shard_path: PathBuf,
    index_dir: PathBuf,
    mapping: Arc<Mapping>,
    settings: EngineSettings,
    primary_term: i64,
    translog: Translog,
    history_uuid: String,
    _lock: std::fs::File,

    // LocalCheckpointTracker (one writer: processed == persisted == max)
    max_seq_no: i64,
    processed_checkpoint: i64,
    max_unsafe_auto_id_timestamp: i64,
    global_checkpoint: i64,

    // IndexWriter state
    segments: Vec<SegmentEntry>,
    committed_segments: usize,
    counter: u64,
    sis_version: i64,
    commit_generation: u64,
    committed_local_checkpoint: i64,
    buffer: IndexingChain,
    internal_visible: usize,
    external_visible: usize,
    last_refreshed_checkpoint: i64,
    /// processed checkpoint at the last EXTERNAL refresh: every operation at
    /// or below it is searchable (RefreshListeners' last refreshed location)
    external_refreshed_checkpoint: i64,

    versions: HashMap<String, VersionValue>,
    /// SoftDeletesPolicy
    min_retained_seq_no: i64,
    /// minimum retaining seq_no over the retention leases (set by the shard)
    min_lease_retaining_seq_no: i64,
    last_flush: Instant,
    stored_cache: HashMap<usize, Arc<Vec<StoredDoc>>>,
}

#[derive(Debug, Clone, Default)]
struct StoredDoc {
    routing: Option<String>,
    source: Vec<u8>,
}

/// IOUtils.fsync for a file: opened for writing (Windows' FlushFileBuffers
/// requires write access), never truncated.
fn fsync_file(path: &Path) -> std::io::Result<()> {
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Commit user data in the order Lucene writes it: IndexWriter copies the
/// live commit data into a fresh java.util.HashMap.
fn hash_map_ordered(entries: Vec<(&str, String)>) -> Vec<(String, String)> {
    let keys: Vec<&str> = entries.iter().map(|(k, _)| *k).collect();
    hash_map_order(&keys).into_iter().map(|i| (entries[i].0.to_string(), entries[i].1.clone())).collect()
}

fn lock_index_dir(index_dir: &Path) -> Result<std::fs::File, BoxErr> {
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(index_dir.join(WRITE_LOCK))?;
    f.try_lock().map_err(|_| format!("Lock held by another program: {}", index_dir.join(WRITE_LOCK).display()))?;
    Ok(f)
}

/// Write one commit point: pending_segments_N, fsync, rename (Lucene's
/// two-phase commit), then drop older segments_N files.
fn write_commit(
    index_dir: &Path,
    generation: u64,
    sis_version: i64,
    counter: u64,
    segments: &[CommitSegment],
    user_data: Vec<(String, String)>,
) -> Result<(), BoxErr> {
    let commit_id = new_segment_id(0x5A);
    let (name, bytes) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation,
        sis_version,
        counter,
        segments,
        user_data,
    });
    let pending = index_dir.join(format!("pending_{name}"));
    {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&pending)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&pending, index_dir.join(&name))?;
    es_codec::state_format::fsync_dir(index_dir)?;
    for e in std::fs::read_dir(index_dir)? {
        let f = e?.file_name().to_string_lossy().into_owned();
        if f.starts_with("segments_") && f != name {
            let _ = std::fs::remove_file(index_dir.join(&f));
        }
    }
    Ok(())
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
            write_commit(&index_dir, 1, 2, 0, &[], hash_map_ordered(data.clone()))?;
            let translog_uuid = Translog::create_empty(&shard_path.join(TRANSLOG_DIR), NO_OPS_PERFORMED, primary_term)?;
            data.push((TRANSLOG_UUID_KEY, translog_uuid));
            write_commit(&index_dir, 2, 5, 0, &[], hash_map_ordered(data))?;
        }
        Self::open(shard_path, primary_term, mapping, settings)
    }

    /// Open an existing shard copy: last commit, translog recovery, then the
    /// post-recovery flush.
    pub fn open(
        shard_path: &Path,
        primary_term: i64,
        mapping: Arc<Mapping>,
        settings: EngineSettings,
    ) -> Result<Engine, BoxErr> {
        let index_dir = shard_path.join(INDEX_DIR);
        let lock = lock_index_dir(&index_dir)?;
        let names: Vec<String> = std::fs::read_dir(&index_dir)?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        let (segments_file, generation) =
            segment_infos::latest_segments_file(&names).ok_or("no segments_N file in the shard's index directory")?;
        let commit = segment_infos::read_commit(&std::fs::read(index_dir.join(&segments_file))?, generation)?;
        let ud = &commit.user_data;
        let get = |k: &str| ud.get(k).cloned().ok_or_else(|| format!("commit has no [{k}] user data"));
        let translog_uuid = get(TRANSLOG_UUID_KEY)?;
        let history_uuid = get(HISTORY_UUID_KEY)?;
        let local_checkpoint: i64 = get(LOCAL_CHECKPOINT_KEY)?.parse()?;
        let max_seq_no: i64 = get(MAX_SEQ_NO)?.parse()?;
        let max_unsafe: i64 = get(MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID)?.parse()?;
        let min_retained: i64 = ud.get(MIN_RETAINED_SEQNO).map(|v| v.parse()).transpose()?.unwrap_or(0);
        for sci in &commit.segments {
            if sci.del_count > 0 || sci.soft_del_count > 0 || sci.del_gen != -1 || sci.dv_gen != -1 {
                return Err(format!(
                    "segment [{}] holds deleted or updated documents; opening such shards for writing is not supported yet",
                    sci.name
                )
                .into());
            }
        }

        // IndexFileDeleter: drop files no commit references, keep the name
        // counter ahead of any segment name already used on disk
        let mut referenced: std::collections::HashSet<String> = std::collections::HashSet::new();
        referenced.insert(segments_file.clone());
        referenced.insert(WRITE_LOCK.to_string());
        let committed: Vec<&str> = commit.segments.iter().map(|s| s.name.as_str()).collect();
        let mut counter = commit.counter;
        for name in &names {
            if let Some(rest) = name.strip_prefix('_') {
                let seg = &name[..1 + rest.find(|c: char| c == '.' || c == '_').unwrap_or(rest.len())];
                if let Ok(n) = i64::from_str_radix(&seg[1..], 36) {
                    counter = counter.max(n + 1);
                }
                if committed.contains(&seg) {
                    referenced.insert(name.clone());
                }
            }
        }
        for name in &names {
            if !referenced.contains(name) {
                let _ = std::fs::remove_file(index_dir.join(name));
            }
        }

        let translog = Translog::open(&shard_path.join(TRANSLOG_DIR), &translog_uuid, primary_term, local_checkpoint)?;
        let mut segments = Vec::new();
        for sci in &commit.segments {
            let handle = SegmentHandle::open(&index_dir, &sci.name, &sci.id, -1, -1)?;
            segments.push(SegmentEntry {
                name: sci.name.clone(),
                id: sci.id,
                sci_id: sci.sci_id.unwrap_or_else(|| new_segment_id(0x11)),
                max_doc: handle.max_doc,
            });
        }
        let mut engine = Engine {
            shard_path: shard_path.to_path_buf(),
            index_dir,
            mapping,
            settings,
            primary_term,
            translog,
            history_uuid,
            _lock: lock,
            max_seq_no,
            processed_checkpoint: local_checkpoint,
            max_unsafe_auto_id_timestamp: max_unsafe,
            global_checkpoint: local_checkpoint,
            committed_segments: segments.len(),
            internal_visible: segments.len(),
            external_visible: segments.len(),
            segments,
            counter: counter as u64,
            sis_version: commit.version,
            commit_generation: generation,
            committed_local_checkpoint: local_checkpoint,
            buffer: IndexingChain::new(),
            last_refreshed_checkpoint: local_checkpoint,
            external_refreshed_checkpoint: local_checkpoint,
            versions: HashMap::new(),
            min_retained_seq_no: min_retained,
            min_lease_retaining_seq_no: i64::MAX,
            last_flush: Instant::now(),
            stored_cache: HashMap::new(),
        };
        engine.load_versions()?;
        engine.recover_from_translog()?;
        Ok(engine)
    }

    /// Fill the version map from the committed segments.
    fn load_versions(&mut self) -> Result<(), BoxErr> {
        for (seg_idx, entry) in self.segments.iter().enumerate() {
            let handle = SegmentHandle::open(&self.index_dir, &entry.name, &entry.id, -1, -1)?;
            let id_field = handle.field("_id").map(|f| f.number);
            let docs = handle.stored_documents()?;
            let col = |name: &str| -> Result<Vec<i64>, BoxErr> {
                Ok(handle
                    .numeric_dv_by_doc(name)?
                    .map(|v| v.into_iter().map(|d| d.first().copied().unwrap_or(0)).collect())
                    .unwrap_or_else(|| vec![0; docs.len()]))
            };
            let (versions, seq_nos, terms) = (col("_version")?, col("_seq_no")?, col("_primary_term")?);
            for (doc, fields) in docs.iter().enumerate() {
                let Some(id) = fields.iter().find_map(|f| match (&f.value, Some(f.field_number) == id_field) {
                    (StoredValue::Binary(b), true) => Some(es_codec::uid::decode_id(b)),
                    _ => None,
                }) else {
                    continue; // nested/child docs carry no _id
                };
                self.versions.insert(
                    id,
                    VersionValue {
                        version: versions[doc],
                        seq_no: seq_nos[doc],
                        term: terms[doc],
                        loc: DocLoc::Segment(seg_idx, doc as i32),
                    },
                );
            }
        }
        Ok(())
    }

    /// InternalEngine.recoverFromTranslogInternal (LOCAL_TRANSLOG_RECOVERY).
    fn recover_from_translog(&mut self) -> Result<(), BoxErr> {
        let ops = self.translog.snapshot(self.processed_checkpoint + 1, i64::MAX)?;
        for op in ops {
            let seq_no = op.seq_no();
            match op {
                Operation::Index { uid, seq_no, primary_term, version, source, routing, auto_generated_id_timestamp } => {
                    let id = es_codec::uid::decode_id(&uid);
                    if self.versions.contains_key(&id) {
                        return Err(format!(
                            "translog replays an update of [{id}]; document updates are not supported yet"
                        )
                        .into());
                    }
                    let seq = SeqNos { version, seq_no, primary_term };
                    let fields = parse_routed_document(&self.mapping, &id, routing.as_deref(), &source, &seq)
                        .map_err(|e| format!("translog replay of [{id}]: {}: {}", e.error_type, e.reason))?;
                    let doc = self.buffer.max_doc();
                    self.buffer.add_document(&fields, &es_norm)?;
                    self.versions.insert(id, VersionValue { version, seq_no, term: primary_term, loc: DocLoc::Buffer(doc) });
                    if auto_generated_id_timestamp != UNSET_AUTO_GENERATED_TIMESTAMP {
                        self.max_unsafe_auto_id_timestamp = self.max_unsafe_auto_id_timestamp.max(auto_generated_id_timestamp);
                    }
                }
                Operation::Delete { .. } => {
                    return Err("translog replays a delete; document deletes are not supported yet".into());
                }
                Operation::NoOp { .. } => {}
            }
            // markSeqNoAsProcessed: the snapshot is in seq_no order
            self.max_seq_no = self.max_seq_no.max(seq_no);
            self.processed_checkpoint = self.processed_checkpoint.max(seq_no);
        }
        self.global_checkpoint = self.processed_checkpoint;
        self.translog.set_global_checkpoint(self.global_checkpoint);
        self.flush(false)?;
        self.translog.trim_unreferenced_readers()?;
        Ok(())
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

    /// Number of live documents visible to `scope`.
    pub fn doc_count(&self, scope: Scope) -> usize {
        let visible = match scope {
            Scope::Internal => self.internal_visible,
            Scope::External => self.external_visible,
        };
        self.segments[..visible].iter().map(|s| s.max_doc as usize).sum()
    }

    /// Highest sequence number known to be searchable (EXTERNAL scope).
    pub fn external_refreshed_checkpoint(&self) -> i64 {
        self.external_refreshed_checkpoint
    }

    pub fn has_pending_refresh(&self) -> bool {
        self.buffer.max_doc() > 0 || self.external_visible < self.segments.len()
    }

    /// Segments of the `scope` reader: (name, id).
    pub fn searchable_segments(&self, scope: Scope) -> Vec<(String, [u8; ID_LENGTH])> {
        let visible = match scope {
            Scope::Internal => self.internal_visible,
            Scope::External => self.external_visible,
        };
        self.segments[..visible].iter().map(|s| (s.name.clone(), s.id)).collect()
    }

    pub fn open_reader(&self, scope: Scope) -> Result<IndexReader, BoxErr> {
        IndexReader::open_segments(&self.index_dir, &self.searchable_segments(scope), Some(SOFT_DELETES_FIELD))
            .map_err(|e| e.to_string().into())
    }

    /// InternalEngine.index for an operation on the primary.
    pub fn index(&mut self, op: &IndexOp) -> Result<IndexResult, EngineError> {
        // IndexShard.prepareIndex: parse before any sequence number is used;
        // the metadata values are filled in once assigned (updateSeqID)
        let placeholder = SeqNos { version: 1, seq_no: UNASSIGNED_SEQ_NO, primary_term: self.primary_term };
        let mut fields = parse_routed_document(&self.mapping, op.id, op.routing, op.source, &placeholder)
            .map_err(EngineError::Document)?;

        // planIndexingAsPrimary
        let current = self.versions.get(op.id).copied();
        if let Some((if_seq_no, if_term)) = op.if_seq_no {
            match current {
                None => {
                    return Err(EngineError::VersionConflict {
                        reason: format!(
                            "[{}]: version conflict, required seqNo [{if_seq_no}], primary term [{if_term}]. but no document was found",
                            op.id
                        ),
                    })
                }
                Some(v) if v.seq_no != if_seq_no || v.term != if_term => {
                    return Err(EngineError::VersionConflict {
                        reason: format!(
                            "[{}]: version conflict, required seqNo [{if_seq_no}], primary term [{if_term}]. current document has seqNo [{}] and primary term [{}]",
                            op.id, v.seq_no, v.term
                        ),
                    })
                }
                Some(_) => {}
            }
        }
        if let Some(v) = current {
            if op.op_type == OpType::Create {
                return Err(EngineError::VersionConflict {
                    reason: format!(
                        "[{}]: version conflict, document already exists (current version [{}])",
                        op.id, v.version
                    ),
                });
            }
            return Err(EngineError::NotSupported(format!(
                "overwriting existing document [{}] is not supported yet (soft-delete doc-values updates are not ported)",
                op.id
            )));
        }

        let seq_no = self.max_seq_no + 1;
        let version = 1;
        set_seq_id(&mut fields, version, seq_no, self.primary_term);
        let doc = self.buffer.max_doc();
        if let Err(e) = self.buffer.add_document(&fields, &es_norm) {
            // a Lucene-level failure after the seq_no was assigned becomes a
            // no-op in the translog, as Elasticsearch records it
            self.translog.add(&Operation::NoOp {
                seq_no,
                primary_term: self.primary_term,
                reason: format!("Document failed to index: {e}"),
            })?;
            self.advance(seq_no);
            return Err(EngineError::Document(DocError {
                error_type: "illegal_argument_exception".into(),
                reason: e,
                caused_by: None,
            }));
        }
        self.translog.add(&Operation::Index {
            uid: es_codec::uid::encode_id(op.id),
            seq_no,
            primary_term: self.primary_term,
            version,
            source: op.source.to_vec(),
            routing: op.routing.map(str::to_string),
            auto_generated_id_timestamp: op.auto_generated_id_timestamp,
        })?;
        self.versions.insert(
            op.id.to_string(),
            VersionValue { version, seq_no, term: self.primary_term, loc: DocLoc::Buffer(doc) },
        );
        self.advance(seq_no);
        Ok(IndexResult { version, seq_no, primary_term: self.primary_term, created: true })
    }

    fn advance(&mut self, seq_no: i64) {
        self.max_seq_no = self.max_seq_no.max(seq_no);
        // single writer: every seq_no below is processed already
        self.processed_checkpoint = seq_no;
        // no replicas: the global checkpoint follows the local one
        self.global_checkpoint = self.processed_checkpoint;
        self.translog.set_global_checkpoint(self.global_checkpoint);
    }

    /// IndexShard.sync for durability=request: fsync the translog once per
    /// request.
    pub fn sync_translog(&mut self) -> Result<(), EngineError> {
        self.translog.sync()?;
        Ok(())
    }

    /// Flush the in-memory buffer into a new segment (DWPT flush).
    fn flush_buffer(&mut self) -> Result<(), BoxErr> {
        if self.buffer.max_doc() == 0 {
            return Ok(());
        }
        let chain = std::mem::take(&mut self.buffer);
        let inverted = chain.finish();
        let name = format!("_{}", to_base36(self.counter));
        self.counter += 1;
        let id = new_segment_id(0x21);
        let files = es_codec::es_writer::write_es96_segment(&inverted, &name, &id, self.settings.compound);
        for (file, bytes) in &files {
            std::fs::write(self.index_dir.join(file), bytes)?;
        }
        let seg_idx = self.segments.len();
        self.segments.push(SegmentEntry { name, id, sci_id: new_segment_id(0x22), max_doc: inverted.max_doc });
        self.sis_version += 1;
        for v in self.versions.values_mut() {
            if let DocLoc::Buffer(doc) = v.loc {
                v.loc = DocLoc::Segment(seg_idx, doc);
            }
        }
        Ok(())
    }

    /// InternalEngine.refresh(source, scope): flush the buffer and widen the
    /// scope's view. Returns whether the view changed.
    pub fn refresh(&mut self, scope: Scope) -> Result<bool, EngineError> {
        let pending_checkpoint = self.processed_checkpoint;
        self.flush_buffer()?;
        let n = self.segments.len();
        let changed = match scope {
            Scope::Internal => std::mem::replace(&mut self.internal_visible, n) != n,
            Scope::External => {
                let c = self.external_visible != n;
                self.external_visible = n;
                self.internal_visible = n;
                self.external_refreshed_checkpoint = self.external_refreshed_checkpoint.max(pending_checkpoint);
                c
            }
        };
        self.last_refreshed_checkpoint = self.last_refreshed_checkpoint.max(pending_checkpoint);
        Ok(changed)
    }

    /// InternalEngine.refreshIfNeeded
    fn refresh_if_needed(&mut self, requesting_seq_no: i64) -> Result<(), EngineError> {
        if self.last_refreshed_checkpoint < requesting_seq_no {
            self.refresh(Scope::Internal)?;
        }
        Ok(())
    }

    fn has_uncommitted_changes(&self) -> bool {
        self.buffer.max_doc() > 0 || self.segments.len() > self.committed_segments
    }

    /// InternalEngine.shouldPeriodicallyFlush
    pub fn should_periodically_flush(&self) -> bool {
        let gen_of_last_commit = self.translog.min_generation_for_seq_no(self.committed_local_checkpoint + 1);
        if self.translog.size_in_bytes_by_min_gen(gen_of_last_commit) < self.settings.flush_threshold_size
            && (self.last_flush.elapsed().as_millis() as u64) < self.settings.flush_threshold_age_ms
        {
            return false;
        }
        let gen_of_new_commit = self.translog.min_generation_for_seq_no(self.processed_checkpoint + 1);
        gen_of_last_commit < gen_of_new_commit || self.processed_checkpoint == self.max_seq_no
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
        self.translog.trim_unreferenced_readers()?;
        Ok(())
    }

    /// SoftDeletesPolicy.getMinRetainedSeqNo (no retention locks, no
    /// retained operations beyond the leases)
    fn min_retained_seq_no(&mut self) -> i64 {
        let for_changes = (1 + self.committed_local_checkpoint).min(self.min_lease_retaining_seq_no);
        let to_retain = for_changes.min(1 + self.global_checkpoint);
        self.min_retained_seq_no = self.min_retained_seq_no.max(to_retain);
        self.min_retained_seq_no
    }

    /// InternalEngine.flushHoldingLock. Returns whether a commit was made.
    pub fn flush(&mut self, force: bool) -> Result<bool, EngineError> {
        if !(self.has_uncommitted_changes()
            || force
            || self.should_periodically_flush()
            || self.processed_checkpoint > self.committed_local_checkpoint)
        {
            return Ok(false);
        }
        self.translog.roll_generation(self.primary_term)?;
        // commitIndexWriter: the commit flushes buffered documents first
        let local_checkpoint = self.processed_checkpoint;
        self.flush_buffer()?;
        let min_retained = self.min_retained_seq_no();
        let user_data = hash_map_ordered(vec![
            (TRANSLOG_UUID_KEY, self.translog.uuid().to_string()),
            (LOCAL_CHECKPOINT_KEY, local_checkpoint.to_string()),
            (MAX_SEQ_NO, self.max_seq_no.to_string()),
            (MAX_UNSAFE_AUTO_ID_TIMESTAMP_COMMIT_ID, self.max_unsafe_auto_id_timestamp.to_string()),
            (HISTORY_UUID_KEY, self.history_uuid.clone()),
            (MIN_RETAINED_SEQNO, min_retained.to_string()),
            (ES_VERSION_KEY, ES_VERSION.to_string()),
        ]);
        // Lucene fsyncs every file of the new commit before publishing it
        for seg in &self.segments[self.committed_segments..] {
            for e in std::fs::read_dir(&self.index_dir)? {
                let name = e?.file_name().to_string_lossy().into_owned();
                if name.starts_with(&format!("{}.", seg.name)) || name.starts_with(&format!("{}_", seg.name)) {
                    fsync_file(&self.index_dir.join(&name))?;
                }
            }
        }
        self.sis_version += 2; // setLiveCommitData + commit
        let generation = self.commit_generation + 1;
        let commit_segments: Vec<CommitSegment> = self
            .segments
            .iter()
            .map(|s| CommitSegment { name: s.name.clone(), id: s.id, sci_id: s.sci_id, codec: CODEC_NAME.into() })
            .collect();
        write_commit(&self.index_dir, generation, self.sis_version, self.counter, &commit_segments, user_data)?;
        self.commit_generation = generation;
        self.committed_segments = self.segments.len();
        self.committed_local_checkpoint = local_checkpoint;
        self.refresh(Scope::Internal)?; // "version_table_flush"
        // with no replicas the new commit is the safe commit at once
        self.translog.set_local_checkpoint_of_safe_commit(local_checkpoint);
        self.translog.trim_unreferenced_readers()?;
        self.last_flush = Instant::now();
        Ok(true)
    }

    /// Realtime get (InternalEngine.get with realtime=true): an id found in
    /// the version map whose operation is not yet in the internal reader
    /// triggers an internal refresh, then the document is read from the
    /// internal searcher.
    pub fn get(&mut self, id: &str) -> Result<Option<GetResult>, EngineError> {
        let Some(v) = self.versions.get(id).copied() else {
            return Ok(None);
        };
        self.refresh_if_needed(v.seq_no)?;
        let v = self.versions[id];
        let DocLoc::Segment(seg_idx, doc) = v.loc else {
            return Err(EngineError::Internal(format!("document [{id}] is not in a segment after refresh")));
        };
        let docs = self.stored_docs(seg_idx)?;
        let d = &docs[doc as usize];
        Ok(Some(GetResult {
            version: v.version,
            seq_no: v.seq_no,
            primary_term: v.term,
            routing: d.routing.clone(),
            source: d.source.clone(),
        }))
    }

    /// Non-realtime get (realtime=false): the document as the EXTERNAL
    /// searcher sees it, without refreshing.
    pub fn get_from_searcher(&mut self, id: &str) -> Result<Option<GetResult>, EngineError> {
        let Some(v) = self.versions.get(id).copied() else {
            return Ok(None);
        };
        let DocLoc::Segment(seg_idx, doc) = v.loc else {
            return Ok(None);
        };
        if seg_idx >= self.external_visible {
            return Ok(None);
        }
        let docs = self.stored_docs(seg_idx)?;
        let d = &docs[doc as usize];
        Ok(Some(GetResult {
            version: v.version,
            seq_no: v.seq_no,
            primary_term: v.term,
            routing: d.routing.clone(),
            source: d.source.clone(),
        }))
    }

    fn stored_docs(&mut self, seg_idx: usize) -> Result<Arc<Vec<StoredDoc>>, BoxErr> {
        if let Some(c) = self.stored_cache.get(&seg_idx) {
            return Ok(c.clone());
        }
        let entry = &self.segments[seg_idx];
        let handle = SegmentHandle::open(&self.index_dir, &entry.name, &entry.id, -1, -1)?;
        let number = |n: &str| handle.field(n).map(|f| f.number);
        let (routing_no, source_no) = (number("_routing"), number("_source"));
        let docs: Vec<StoredDoc> = handle
            .stored_documents()?
            .into_iter()
            .map(|fields| {
                let mut d = StoredDoc::default();
                for f in fields {
                    match f.value {
                        StoredValue::Binary(b) if Some(f.field_number) == source_no => d.source = b,
                        StoredValue::Str(s) if Some(f.field_number) == routing_no => d.routing = Some(s),
                        _ => {}
                    }
                }
                d
            })
            .collect();
        let docs = Arc::new(docs);
        self.stored_cache.insert(seg_idx, docs.clone());
        Ok(docs)
    }
}

/// ParsedDocument.updateSeqID / version.setLongValue: fill the metadata
/// fields once the engine assigned them.
fn set_seq_id(fields: &mut [DocField], version: i64, seq_no: i64, primary_term: i64) {
    for f in fields.iter_mut() {
        match f.name.as_str() {
            "_version" => f.doc_value = Some(DocValue::Numeric(version)),
            "_seq_no" => {
                f.point = Some(long_to_sortable_bytes(seq_no));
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
            id,
            source,
            routing: None,
            op_type: OpType::Index,
            if_seq_no: None,
            auto_generated_id_timestamp: UNSET_AUTO_GENERATED_TIMESTAMP,
        }
    }

    #[test]
    fn write_path_lifecycle() {
        let shard = temp_shard("life");
        let mut e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert_eq!(files(&shard.join("index")), ["segments_2", "write.lock"]);
        assert_eq!(files(&shard.join("translog")), ["translog-2.tlog", "translog.ckp"]);

        let r = e.index(&op("1", br#"{"t":"a","n":1}"#)).unwrap();
        assert_eq!(r, IndexResult { version: 1, seq_no: 0, primary_term: 1, created: true });
        let mut routed = op("2", br#"{"t":"b"}"#);
        routed.routing = Some("r1");
        assert_eq!(e.index(&routed).unwrap().seq_no, 1);
        e.sync_translog().unwrap();

        // create on an existing id conflicts; overwriting is not ported yet
        let mut create = op("1", br#"{"t":"x"}"#);
        create.op_type = OpType::Create;
        match e.index(&create) {
            Err(EngineError::VersionConflict { reason }) => {
                assert_eq!(reason, "[1]: version conflict, document already exists (current version [1])")
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(e.index(&op("1", br#"{"t":"x"}"#)), Err(EngineError::NotSupported(_))));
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
        let commit =
            segment_infos::read_commit(&std::fs::read(shard.join("index/segments_3")).unwrap(), 3).unwrap();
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

    #[test]
    fn a_second_engine_cannot_open_a_locked_shard() {
        let shard = temp_shard("lock");
        let e = Engine::create(&shard, 1, mapping(), EngineSettings::default()).unwrap();
        assert!(Engine::open(&shard, 1, mapping(), EngineSettings::default()).is_err());
        drop(e);
        assert!(Engine::open(&shard, 1, mapping(), EngineSettings::default()).is_ok());
        std::fs::remove_dir_all(&shard).unwrap();
    }
}
