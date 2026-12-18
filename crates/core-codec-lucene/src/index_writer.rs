// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/IndexWriter.java
//   lucene/core/src/java/org/apache/lucene/index/SegmentCommitInfo.java
//   lucene/core/src/java/org/apache/lucene/index/PendingSoftDeletes.java
//   lucene/core/src/java/org/apache/lucene/index/IndexFileDeleter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Also: IndexFileNames.java (parseGeneration), SoftDeletesRetentionMergePolicy
// .java (keepFullyDeletedSegment), StandardDirectoryReader.java (nrtIsCurrent).
//
// The part of IndexWriter a single-threaded soft-deletes engine needs:
//
// * one in-memory buffer (a DocumentsWriterPerThread) whose segment name is
//   taken from the counter when its first document arrives; documents are
//   addressed as (segment ordinal, docID) from that moment on, so callers
//   never relocate addresses when the buffer is flushed;
// * softUpdateDocument: registers the soft-deletes field (global number
//   first), adds the document, then soft-deletes the previous live copy.
//   Lucene resolves the previous copy by term at apply time; callers here
//   pass its address (they track the one live document per id), which marks
//   the same document Lucene's term lookup over live docs would;
// * getReader (refresh): flush and publish the buffer (dropping a segment
//   that is born fully deleted unless retained), apply buffered updates,
//   write every pending doc-values update generation (dv_updates.rs), drop
//   fully deleted segments the retention policy no longer keeps, and hand
//   out an immutable point-in-time View;
// * commit: the same flush, updates written as at a commit (no version bump
//   for them), segments_N with each SegmentCommitInfo's generations, counts
//   and update file sets;
// * IndexFileDeleter: on open, generations are inflated past any file on
//   disk and files no commit references are deleted; afterwards a file is
//   deleted once neither the last commit, the writer's current segments nor
//   a live View (held by readers) references it.
//
// SegmentInfos.version moves exactly where Lucene calls checkpoint()/
// changed(): one per new segment name (a buffer's first document), one per
// published segment, one per dropped batch, one per doc-values write at
// refresh, setLiveCommitData plus commit.
//
// JVM artifacts not carried over: ReaderPool/ReadersAndUpdates reference
// counting and pooled SegmentReaders, the delete queue and frozen packets
// (updates are attached to their target segment at once), DWPT pools and
// flush control, merge scheduling (no merges are run).

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use crate::codec_util::ID_LENGTH;
use crate::dv_updates;
use crate::field_numbers::FieldNumbers;
use crate::indexing_chain::{DocField, IndexOptions, IndexingChain, InvertState, InvertedSegment};
use crate::java_hash::JavaHashSet;
use crate::reader::{BoxErr, IndexReader, SegmentHandle, SegmentRef};
use crate::segment_infos::{self, SegmentInfos};
use crate::segment_writer::{build_segments_n, new_segment_id, to_base36, CommitParams, CommitSegment};

pub const WRITE_LOCK: &str = "write.lock";

/// The codec that writes a flushed buffer as a segment (Codec SPI).
pub trait SegmentCodec: Send + Sync {
    fn name(&self) -> &str;
    /// All files of the segment, `.si` included.
    fn write_segment(&self, seg: &InvertedSegment, name: &str, id: &[u8; ID_LENGTH]) -> Vec<(String, Vec<u8>)>;
}

/// A document of this writer: segment ordinal (the counter value its
/// segment name was made from) and docID within the segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocAddress {
    pub segment: u64,
    pub doc: i32,
}

pub type NormFn<'a> = &'a dyn Fn(&str, IndexOptions, &InvertState) -> i64;

#[derive(Debug, Clone)]
pub struct WriterConfig {
    /// IndexWriterConfig.softDeletesField (None: soft deletes are off)
    pub soft_deletes_field: Option<String>,
    /// SoftDeletesRetentionMergePolicy with a `field >= minimum` retention
    /// query: a fully deleted segment holding a document whose value of this
    /// NUMERIC doc-values field reaches the minimum is kept (None: no
    /// retention policy, fully deleted segments are always dropped)
    pub retention_field: Option<String>,
}

/// SegmentCommitInfo plus the soft-deletes state of its ReadersAndUpdates.
#[derive(Debug, Clone)]
pub struct WriterSegment {
    pub ord: u64,
    pub name: String,
    pub id: [u8; ID_LENGTH],
    pub sci_id: [u8; ID_LENGTH],
    pub codec: String,
    pub max_doc: i32,
    /// SegmentInfo.files() (the .si's file set, itself included)
    base_files: Vec<String>,
    pub del_gen: i64,
    pub del_count: i32,
    pub field_infos_gen: i64,
    pub dv_gen: i64,
    next_field_infos_gen: i64,
    next_dv_gen: i64,
    pub soft_del_count: i32,
    field_infos_files: Vec<String>,
    dv_update_files: Vec<(i32, Vec<String>)>,
    /// highest value of the retention field over all documents
    retention_max: i64,
    /// docs holding a value in the soft-deletes field on disk
    soft_values: Vec<bool>,
    /// hard deletes (.liv), None when there are none
    hard_live: Option<Vec<bool>>,
    /// docs soft-deleted since the last written generation
    pending: Vec<i32>,
}

impl WriterSegment {
    pub fn is_live(&self, doc: i32) -> bool {
        let d = doc as usize;
        d < self.soft_values.len()
            && !self.soft_values[d]
            && self.hard_live.as_ref().is_none_or(|l| l[d])
            && !self.pending.contains(&doc)
    }

    /// Live documents as of the last written generation (numDocs).
    pub fn num_docs(&self) -> i64 {
        (self.max_doc - self.del_count - self.soft_del_count) as i64
    }

    fn is_fully_deleted(&self) -> bool {
        self.del_count + self.soft_del_count == self.max_doc
    }

    pub fn segment_ref(&self) -> SegmentRef {
        SegmentRef {
            name: self.name.clone(),
            id: self.id,
            del_gen: self.del_gen,
            field_infos_gen: self.field_infos_gen,
        }
    }

    /// SegmentCommitInfo.files()
    pub fn files(&self) -> Vec<String> {
        let mut files = self.base_files.clone();
        if self.del_gen != -1 {
            files.push(format!("{}_{}.liv", self.name, to_base36(self.del_gen as u64)));
        }
        files.extend(self.field_infos_files.iter().cloned());
        for (_, fs) in &self.dv_update_files {
            files.extend(fs.iter().cloned());
        }
        files
    }

    fn commit_segment(&self) -> CommitSegment {
        CommitSegment {
            name: self.name.clone(),
            id: self.id,
            sci_id: self.sci_id,
            codec: self.codec.clone(),
            del_gen: self.del_gen,
            del_count: self.del_count,
            field_infos_gen: self.field_infos_gen,
            dv_gen: self.dv_gen,
            soft_del_count: self.soft_del_count,
            field_infos_files: self.field_infos_files.clone(),
            dv_update_files: self.dv_update_files.clone(),
        }
    }
}

/// A point-in-time view of the writer (the segment state an NRT reader
/// opened at that moment sees). Its files stay on disk while it is alive.
#[derive(Debug)]
pub struct View {
    pub version: i64,
    pub segments: Vec<SegmentRef>,
    pub num_docs: i64,
    files: Vec<String>,
}

pub struct IndexWriter {
    dir: PathBuf,
    codec: Box<dyn SegmentCodec>,
    config: WriterConfig,
    segments: Vec<WriterSegment>,
    buffer: IndexingChain,
    /// segment ordinal of the buffer (taken with its first document)
    buffer_ord: Option<u64>,
    /// buffered docs soft-deleted by later updates (segment-private updates)
    buffer_soft_deletes: Vec<i32>,
    /// updates were buffered since the last flush (a frozen global packet)
    pending_packet: bool,
    counter: u64,
    version: i64,
    generation: u64,
    next_write_generation: u64,
    change_count: u64,
    last_commit_change_count: u64,
    committed_files: HashSet<String>,
    unsynced: HashSet<String>,
    views: Vec<Weak<View>>,
}

fn list_files(dir: &Path) -> Result<Vec<String>, BoxErr> {
    Ok(std::fs::read_dir(dir)?.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
}

/// IndexFileDeleter.inflateGens: the highest segments_N generation, the
/// highest segment name number and each segment's highest file generation
/// among the files in the directory.
fn inflate_gens(names: &[String]) -> (u64, i64, HashMap<String, i64>) {
    let mut max_segment_gen = 0;
    let mut max_segment_name: i64 = -1;
    let mut max_per_segment_gen: HashMap<String, i64> = HashMap::new();
    for name in names {
        if name == WRITE_LOCK {
            continue;
        } else if let Some(g) = name.strip_prefix("segments_") {
            if let Ok(g) = u64::from_str_radix(g, 36) {
                max_segment_gen = max_segment_gen.max(g);
            }
        } else if let Some(g) = name.strip_prefix("pending_segments_") {
            if let Ok(g) = u64::from_str_radix(g, 36) {
                max_segment_gen = max_segment_gen.max(g);
            }
        } else if name.starts_with('_') && !name.ends_with(".tmp") {
            let seg = segment_name_of(name);
            if let Ok(n) = i64::from_str_radix(&seg[1..], 36) {
                max_segment_name = max_segment_name.max(n);
            }
            let g = max_per_segment_gen.entry(seg.to_string()).or_insert(0);
            *g = (*g).max(parse_generation(name));
        }
    }
    (max_segment_gen, max_segment_name, max_per_segment_gen)
}

/// IndexFileNames.parseGeneration
fn parse_generation(file: &str) -> i64 {
    let stem = file.split('.').next().unwrap_or(file);
    let parts: Vec<&str> = stem.get(1..).unwrap_or("").split('_').collect();
    if parts.len() == 2 || parts.len() == 4 {
        i64::from_str_radix(parts[1], 36).unwrap_or(0)
    } else {
        0
    }
}

/// IndexFileNames.parseSegmentName ("_0_1.fnm" -> "_0")
fn segment_name_of(file: &str) -> &str {
    let end = file[1..].find(['_', '.']).map(|i| i + 1).unwrap_or(file.len());
    &file[..end]
}

/// Files this writer owns (IndexFileNames.CODEC_FILE_PATTERN and commits).
fn is_index_file(name: &str) -> bool {
    (name.starts_with('_') && name.contains('.'))
        || name.starts_with("segments_")
        || name.starts_with("pending_segments_")
}

/// IOUtils.fsync for a file: opened for writing (Windows' FlushFileBuffers
/// requires write access), never truncated.
fn fsync_file(path: &Path) -> std::io::Result<()> {
    OpenOptions::new().write(true).open(path)?.sync_all()
}

fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Write one commit point: pending_segments_N, fsync, rename (Lucene's
/// two-phase commit), then drop the older segments_N files (a keep-last
/// deletion policy). Returns the segments file name.
pub fn write_commit_point(
    dir: &Path,
    generation: u64,
    version: i64,
    counter: u64,
    segments: &[CommitSegment],
    user_data: Vec<(String, String)>,
) -> Result<String, BoxErr> {
    let commit_id = new_segment_id(0x5A);
    let (name, bytes) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation,
        sis_version: version,
        counter,
        segments,
        user_data,
    });
    let pending = dir.join(format!("pending_{name}"));
    {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&pending)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&pending, dir.join(&name))?;
    fsync_dir(dir)?;
    for e in std::fs::read_dir(dir)? {
        let f = e?.file_name().to_string_lossy().into_owned();
        if f.starts_with("segments_") && f != name {
            let _ = std::fs::remove_file(dir.join(&f));
        }
    }
    Ok(name)
}

/// Order of an Integer-keyed java.util.HashMap holding `keys` (inserted in
/// the given order).
fn int_hash_map_order(keys: &[i32]) -> Vec<usize> {
    let mut capacity = 16usize;
    while keys.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    let mut idx: Vec<usize> = (0..keys.len()).collect();
    idx.sort_by_key(|&i| {
        let h = keys[i] as u32;
        ((h ^ (h >> 16)) as usize & (capacity - 1), i)
    });
    idx
}

impl IndexWriter {
    /// Open a writer on the latest commit of `dir` (OpenMode.APPEND).
    /// Returns the writer and the commit it starts from.
    pub fn open(dir: &Path, codec: Box<dyn SegmentCodec>, config: WriterConfig) -> Result<(IndexWriter, SegmentInfos), BoxErr> {
        let names = list_files(dir)?;
        let (segments_file, generation) =
            segment_infos::latest_segments_file(&names).ok_or("no segments_N file in the index directory")?;
        let commit = segment_infos::read_commit(&std::fs::read(dir.join(&segments_file))?, generation)?;
        let writer = Self::init(dir, codec, config, &names, &segments_file, generation, &commit, false)?;
        Ok((writer, commit))
    }

    /// Open a writer that starts empty (OpenMode.CREATE), creating `dir` if
    /// needed. An existing commit lends its generation, version and name
    /// counter (SegmentInfos.updateGenerationVersionAndCounter) and stays the
    /// last commit, files included, until this writer commits; the empty
    /// segment list is a pending change.
    pub fn create(dir: &Path, codec: Box<dyn SegmentCodec>, config: WriterConfig) -> Result<IndexWriter, BoxErr> {
        std::fs::create_dir_all(dir)?;
        let names = list_files(dir)?;
        let mut writer = match segment_infos::latest_segments_file(&names) {
            Some((segments_file, generation)) => {
                let commit = segment_infos::read_commit(&std::fs::read(dir.join(&segments_file))?, generation)?;
                Self::init(dir, codec, config, &names, &segments_file, generation, &commit, true)?
            }
            None => {
                let numbers = FieldNumbers::new(config.soft_deletes_field.as_deref());
                // IndexFileDeleter.inflateGens over leftovers of a crashed writer
                let (max_segment_gen, max_segment_name, _) = inflate_gens(&names);
                let mut w = IndexWriter {
                    dir: dir.to_path_buf(),
                    codec,
                    config,
                    segments: Vec::new(),
                    buffer: IndexingChain::with_field_numbers(numbers),
                    buffer_ord: None,
                    buffer_soft_deletes: Vec::new(),
                    pending_packet: false,
                    counter: (max_segment_name + 1) as u64,
                    version: 0,
                    generation: 0,
                    next_write_generation: max_segment_gen,
                    change_count: 0,
                    last_commit_change_count: 0,
                    committed_files: HashSet::new(),
                    unsynced: HashSet::new(),
                    views: Vec::new(),
                };
                w.delete_unreferenced_files();
                w
            }
        };
        // changed(): the cleared segment list
        writer.checkpoint();
        Ok(writer)
    }

    #[allow(clippy::too_many_arguments)]
    fn init(
        dir: &Path,
        codec: Box<dyn SegmentCodec>,
        config: WriterConfig,
        names: &[String],
        segments_file: &str,
        generation: u64,
        commit: &SegmentInfos,
        create: bool,
    ) -> Result<IndexWriter, BoxErr> {

        // IndexFileDeleter.inflateGens
        let (max_segment_gen, max_segment_name, max_per_segment_gen) = inflate_gens(names);
        let max_segment_gen = max_segment_gen.max(generation);
        let counter = (commit.counter as u64).max((max_segment_name + 1) as u64);

        let mut numbers = FieldNumbers::new(config.soft_deletes_field.as_deref());
        let mut segments = Vec::new();
        for sci in &commit.segments {
            let handle = SegmentHandle::open(dir, &sci.name, &sci.id, sci.del_gen, sci.field_infos_gen)?;
            // IndexWriter.getFieldNumberMap: committed numbers are preferred
            for f in &handle.fields {
                numbers.add_or_get(&f.name, f.number);
            }
            let si = crate::segment_info::read(&std::fs::read(dir.join(format!("{}.si", sci.name)))?, &sci.id)?;
            let max_doc = handle.max_doc;
            let mut soft_values = vec![false; max_doc as usize];
            if let Some(soft) = &config.soft_deletes_field {
                for d in handle.numeric_dv_docs(soft)?.unwrap_or_default() {
                    soft_values[d as usize] = true;
                }
            }
            let retention_max = match &config.retention_field {
                Some(field) => handle
                    .numeric_dv_by_doc(field)?
                    .map(|col| col.iter().flatten().copied().max().unwrap_or(i64::MIN))
                    .unwrap_or(i64::MIN),
                None => i64::MIN,
            };
            let disk_gen = max_per_segment_gen.get(&sci.name).copied().unwrap_or(0);
            let next_gen = |g: i64| (if g == -1 { 1 } else { g + 1 }).max(disk_gen + 1);
            segments.push(WriterSegment {
                ord: u64::from_str_radix(&sci.name[1..], 36)?,
                name: sci.name.clone(),
                id: sci.id,
                sci_id: sci.sci_id.unwrap_or_else(|| new_segment_id(0x11)),
                codec: sci.codec.clone(),
                max_doc,
                base_files: si.files.clone(),
                del_gen: sci.del_gen,
                del_count: sci.del_count,
                field_infos_gen: sci.field_infos_gen,
                dv_gen: sci.dv_gen,
                next_field_infos_gen: next_gen(sci.field_infos_gen),
                next_dv_gen: next_gen(sci.dv_gen),
                soft_del_count: sci.soft_del_count,
                field_infos_files: sci.field_infos_files.clone(),
                dv_update_files: sci.dv_update_files.iter().map(|(k, v)| (*k, v.clone())).collect(),
                retention_max,
                soft_values,
                hard_live: handle.hard_live_docs()?,
                pending: Vec::new(),
            });
        }

        let committed: HashSet<String> = segments.iter().flat_map(|s| s.files()).collect();
        let (segments, numbers) = if create {
            // a fresh SegmentInfos: no segments, a fresh field number map
            (Vec::new(), FieldNumbers::new(config.soft_deletes_field.as_deref()))
        } else {
            (segments, numbers)
        };
        let mut writer = IndexWriter {
            dir: dir.to_path_buf(),
            codec,
            config,
            segments,
            buffer: IndexingChain::with_field_numbers(numbers),
            buffer_ord: None,
            buffer_soft_deletes: Vec::new(),
            pending_packet: false,
            counter,
            version: commit.version,
            generation,
            next_write_generation: max_segment_gen,
            change_count: 0,
            last_commit_change_count: 0,
            committed_files: HashSet::new(),
            unsynced: HashSet::new(),
            views: Vec::new(),
        };
        writer.committed_files = committed;
        writer.committed_files.insert(segments_file.to_string());
        writer.delete_unreferenced_files();
        Ok(writer)
    }

    /// IndexWriter.deleteAll: buffered documents are discarded (the name
    /// their segment took stays consumed), every segment is dropped, field
    /// numbering starts over; the files of the last commit stay until the
    /// next commit.
    pub fn delete_all(&mut self) {
        self.buffer = IndexingChain::with_field_numbers(FieldNumbers::new(self.config.soft_deletes_field.as_deref()));
        self.buffer_ord = None;
        self.buffer_soft_deletes.clear();
        self.pending_packet = false;
        self.segments.clear();
        // deleter.checkpoint(segmentInfos, false) leaves the version alone;
        // changeCount and segmentInfos.changed() move once
        self.delete_unreferenced_files();
        self.checkpoint();
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn segments(&self) -> &[WriterSegment] {
        &self.segments
    }

    pub fn segment(&self, ord: u64) -> Option<&WriterSegment> {
        self.segments.iter().find(|s| s.ord == ord)
    }

    /// Documents in the in-memory buffer.
    /// The vectors of field `name` in the documents buffered for the next
    /// segment.
    pub fn pending_vectors(&self, name: &str) -> usize {
        self.buffer.pending_vectors(name)
    }

    pub fn buffered_docs(&self) -> i32 {
        self.buffer.max_doc()
    }

    pub fn version(&self) -> i64 {
        self.version
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn counter(&self) -> u64 {
        self.counter
    }

    pub fn field_numbers(&self) -> &FieldNumbers {
        self.buffer.field_numbers()
    }

    fn checkpoint(&mut self) {
        self.change_count += 1;
        self.version += 1;
    }

    fn any_pending_updates(&self) -> bool {
        self.pending_packet || self.segments.iter().any(|s| !s.pending.is_empty())
    }

    /// IndexWriter.hasUncommittedChanges
    pub fn has_uncommitted_changes(&self) -> bool {
        self.change_count != self.last_commit_change_count || self.buffer.max_doc() > 0 || self.any_pending_updates()
    }

    /// StandardDirectoryReader.isCurrent for a view of this writer
    /// (IndexWriter.nrtIsCurrent).
    pub fn is_current(&self, view: &View) -> bool {
        view.version == self.version && self.buffer.max_doc() == 0 && !self.any_pending_updates()
    }

    /// addDocument. The buffer takes its segment name with its first
    /// document; a failed document consumes no docID.
    pub fn add_document(&mut self, doc: &[DocField], norm: NormFn) -> Result<DocAddress, String> {
        let ord = match self.buffer_ord {
            Some(o) => o,
            None => {
                // newSegmentName: changeCount and the version move with the counter
                let o = self.counter;
                self.counter += 1;
                self.change_count += 1;
                self.version += 1;
                self.buffer_ord = Some(o);
                o
            }
        };
        let docid = self.buffer.max_doc();
        self.buffer.add_document(doc, norm)?;
        Ok(DocAddress { segment: ord, doc: docid })
    }

    /// softUpdateDocument(term, doc, softDeletes) where the term matches the
    /// live document at `prior` (None: no live document carries the term).
    pub fn soft_update_document(
        &mut self,
        prior: Option<DocAddress>,
        doc: &[DocField],
        norm: NormFn,
    ) -> Result<DocAddress, String> {
        // buildDocValuesUpdate registers the field before the document
        let soft = self
            .config
            .soft_deletes_field
            .clone()
            .ok_or("softUpdateDocument can only be used with soft deletes enabled")?;
        self.buffer.field_numbers_mut().verify_or_create_dv_only_field(&soft);
        let addr = self.add_document(doc, norm)?;
        // the buffered update reaches the term's live documents before `addr`
        self.pending_packet = true;
        if let Some(p) = prior {
            self.soft_delete(p);
        }
        Ok(addr)
    }

    fn soft_delete(&mut self, at: DocAddress) {
        if Some(at.segment) == self.buffer_ord {
            if !self.buffer_soft_deletes.contains(&at.doc) {
                self.buffer_soft_deletes.push(at.doc);
            }
        } else if let Some(seg) = self.segments.iter_mut().find(|s| s.ord == at.segment) {
            if seg.is_live(at.doc) {
                seg.pending.push(at.doc);
            }
        }
    }

    /// Whether the document at `at` is live in the writer's current state.
    pub fn is_live(&self, at: DocAddress) -> bool {
        if Some(at.segment) == self.buffer_ord {
            return at.doc < self.buffer.max_doc() && !self.buffer_soft_deletes.contains(&at.doc);
        }
        self.segment(at.segment).is_some_and(|s| s.is_live(at.doc))
    }

    /// SoftDeletesRetentionMergePolicy.keepFullyDeletedSegment
    fn keep_fully_deleted(seg: &WriterSegment, min_retained: i64) -> bool {
        seg.retention_max >= min_retained
    }

    /// DocumentsWriterPerThread flush + IndexWriter.publishFlushedSegment.
    fn flush_buffer(&mut self, min_retained: i64) -> Result<(), BoxErr> {
        let Some(ord) = self.buffer_ord.take() else {
            return Ok(());
        };
        let private_updates = std::mem::take(&mut self.buffer_soft_deletes);
        if self.buffer.max_doc() == 0 {
            return Ok(()); // the name stays consumed
        }
        let numbers = self.buffer.field_numbers().clone();
        let chain = std::mem::replace(&mut self.buffer, IndexingChain::with_field_numbers(numbers));
        let (inverted, numbers) = chain.into_parts();
        *self.buffer.field_numbers_mut() = numbers;

        let name = format!("_{}", to_base36(ord));
        let id = new_segment_id(0x21);
        let files = self.codec.write_segment(&inverted, &name, &id);
        for (file, bytes) in &files {
            std::fs::write(self.dir.join(file), bytes).map_err(|e| format!("writing [{file}]: {e}"))?;
            self.unsynced.insert(file.clone());
        }
        let max_doc = inverted.max_doc;
        let mut soft_values = vec![false; max_doc as usize];
        let mut soft_del_count = 0;
        if let Some(f) = inverted.fields.iter().find(|f| Some(&f.name) == self.config.soft_deletes_field.as_ref()) {
            for (doc, _) in f.dv_numbers.iter() {
                soft_values[doc as usize] = true;
                soft_del_count += 1;
            }
        }
        let retention_max = inverted
            .fields
            .iter()
            .find(|f| Some(&f.name) == self.config.retention_field.as_ref())
            .and_then(|f| f.dv_numbers.iter().flat_map(|(_, vs)| vs.iter().copied()).max())
            .unwrap_or(i64::MIN);
        let si_name = format!("{name}.si");
        let base_files: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        debug_assert!(base_files.contains(&si_name));
        let seg = WriterSegment {
            ord,
            name,
            id,
            sci_id: new_segment_id(0x22),
            codec: self.codec.name().to_string(),
            max_doc,
            base_files,
            del_gen: -1,
            del_count: 0,
            field_infos_gen: -1,
            dv_gen: -1,
            next_field_infos_gen: 1,
            next_dv_gen: 1,
            soft_del_count,
            field_infos_files: Vec::new(),
            dv_update_files: Vec::new(),
            retention_max,
            soft_values,
            hard_live: None,
            pending: Vec::new(),
        };
        self.segments.push(seg);
        self.checkpoint();
        // a segment whose documents all delete themselves (tombstones)
        let seg = self.segments.last_mut().expect("just pushed");
        if seg.soft_del_count > 0 && seg.is_fully_deleted() && !Self::keep_fully_deleted(seg, min_retained) {
            self.segments.pop();
            self.checkpoint();
            return Ok(());
        }
        let mut updates: Vec<i32> = private_updates.into_iter().filter(|d| seg.is_live(*d)).collect();
        updates.sort_unstable();
        updates.dedup();
        seg.pending = updates;
        Ok(())
    }

    /// Drop fully deleted segments the retention policy no longer keeps
    /// (finishApply / writeReaderPool). Returns whether any was dropped.
    fn drop_fully_deleted(&mut self, min_retained: i64) -> bool {
        let before = self.segments.len();
        self.segments.retain(|s| !(s.is_fully_deleted() && !Self::keep_fully_deleted(s, min_retained)));
        let dropped = self.segments.len() != before;
        if dropped {
            self.checkpoint();
        }
        dropped
    }

    /// ReaderPool.writeAllDocValuesUpdates. Returns whether files were written.
    fn write_doc_values_updates(&mut self) -> Result<bool, BoxErr> {
        let mut any = false;
        for i in 0..self.segments.len() {
            if self.segments[i].pending.is_empty() {
                continue;
            }
            // pending soft deletes exist only with a soft-deletes field
            let soft = self.config.soft_deletes_field.clone().ok_or("soft deletes without a soft-deletes field")?;
            let seg = &self.segments[i];
            let handle = SegmentHandle::open(&self.dir, &seg.name, &seg.id, seg.del_gen, seg.field_infos_gen)?;
            let mut pending = seg.pending.clone();
            pending.sort_unstable();
            let merged: Vec<(i32, i64)> = (0..seg.max_doc)
                .filter(|d| seg.soft_values[*d as usize] || pending.binary_search(d).is_ok())
                .map(|d| (d, 1))
                .collect();
            let w = dv_updates::write_numeric_update(
                &seg.name,
                &seg.id,
                seg.max_doc,
                &handle.fields,
                &soft,
                true,
                &merged,
                seg.next_dv_gen,
                seg.next_field_infos_gen,
            );
            for (file, bytes) in &w.files {
                std::fs::write(self.dir.join(file), bytes)?;
                self.unsynced.insert(file.clone());
            }
            let seg = &mut self.segments[i];
            // PendingSoftDeletes.onDocValuesUpdate: live docs that now carry a value
            seg.soft_del_count += pending.len() as i32;
            for d in pending {
                seg.soft_values[d as usize] = true;
            }
            seg.pending.clear();
            seg.dv_gen = seg.next_dv_gen;
            seg.next_dv_gen += 1;
            seg.field_infos_gen = seg.next_field_infos_gen;
            seg.next_field_infos_gen += 1;
            seg.sci_id = new_segment_id(0x23); // generationAdvanced
            seg.field_infos_files = vec![w.field_infos_file.clone()];
            let mut set = JavaHashSet::new();
            for f in &w.dv_files {
                set.insert(f);
            }
            let files: Vec<String> = set.iter().map(str::to_string).collect();
            let mut entries: Vec<(i32, Vec<String>)> = vec![(w.field_number, files)];
            entries.extend(seg.dv_update_files.iter().filter(|(k, _)| *k != w.field_number).cloned());
            let keys: Vec<i32> = entries.iter().map(|(k, _)| *k).collect();
            seg.dv_update_files = int_hash_map_order(&keys).into_iter().map(|i| entries[i].clone()).collect();
            any = true;
        }
        Ok(any)
    }

    /// Flush the buffer and apply/write every buffered update: the work
    /// getReader and prepareCommit share. `at_commit`: updates are written
    /// by ReaderPool.commit (checkpointNoSIS) instead of writeReaderPool.
    fn flush_and_apply(&mut self, min_retained: i64, at_commit: bool) -> Result<(), BoxErr> {
        let had_packet = self.pending_packet;
        self.flush_buffer(min_retained)?;
        if had_packet {
            // finishApply of the frozen updates: already fully deleted
            // segments the policy no longer keeps
            self.drop_fully_deleted(min_retained);
            self.pending_packet = false;
        }
        if self.write_doc_values_updates()? {
            if at_commit {
                self.change_count += 1;
            } else {
                self.checkpoint();
            }
        }
        self.drop_fully_deleted(min_retained);
        Ok(())
    }

    fn snapshot(&mut self) -> Arc<View> {
        let view = Arc::new(View {
            version: self.version,
            segments: self.segments.iter().map(WriterSegment::segment_ref).collect(),
            num_docs: self.segments.iter().map(WriterSegment::num_docs).sum(),
            files: self.segments.iter().flat_map(WriterSegment::files).collect(),
        });
        self.views.push(Arc::downgrade(&view));
        view
    }

    /// The current state as a view without flushing (the reader a writer
    /// opened on a commit starts with).
    pub fn current_view(&mut self) -> Arc<View> {
        self.snapshot()
    }

    /// IndexWriter.getReader(applyAllDeletes = true, writeAllDeletes =
    /// false) when `current` is not current any more; None when it is.
    pub fn get_reader(&mut self, current: &View, min_retained: i64) -> Result<Option<Arc<View>>, BoxErr> {
        if self.is_current(current) {
            return Ok(None);
        }
        self.flush_and_apply(min_retained, false)?;
        let view = self.snapshot();
        self.delete_unreferenced_files();
        Ok(Some(view))
    }

    /// An NRT reader over `view`; the view's files stay while it lives.
    pub fn open_reader(&self, view: &Arc<View>) -> Result<IndexReader, BoxErr> {
        IndexReader::open_view(&self.dir, &view.segments, self.config.soft_deletes_field.as_deref(), Some(view.clone()))
    }

    /// setLiveCommitData + commit: flush, write pending updates, fsync and
    /// publish segments_N with `user_data` (written in the given order).
    pub fn commit(&mut self, user_data: Vec<(String, String)>, min_retained: i64) -> Result<(), BoxErr> {
        // setLiveCommitData(data, doIncrementVersion = true)
        self.checkpoint();
        self.flush_and_apply(min_retained, true)?;
        if self.change_count != self.last_commit_change_count {
            self.checkpoint();
        }
        let files: Vec<String> = self.segments.iter().flat_map(WriterSegment::files).collect();
        for f in &files {
            if self.unsynced.remove(f) {
                fsync_file(&self.dir.join(f)).map_err(|e| format!("fsync of [{f}]: {e}"))?;
            }
        }
        let generation = self.next_write_generation.max(self.generation) + 1;
        let commit_segments: Vec<CommitSegment> = self.segments.iter().map(WriterSegment::commit_segment).collect();
        let name = write_commit_point(&self.dir, generation, self.version, self.counter, &commit_segments, user_data)?;
        self.generation = generation;
        self.next_write_generation = generation;
        self.last_commit_change_count = self.change_count;
        self.committed_files = files.into_iter().collect();
        self.committed_files.insert(name);
        self.delete_unreferenced_files();
        Ok(())
    }

    /// IndexFileDeleter: delete index files referenced by neither the last
    /// commit, the current segments nor a live view. A file still open
    /// elsewhere is retried at the next checkpoint.
    pub fn delete_unreferenced_files(&mut self) {
        let mut keep: HashSet<String> = self.committed_files.clone();
        keep.extend(self.segments.iter().flat_map(WriterSegment::files));
        self.views.retain(|w| match w.upgrade() {
            Some(v) => {
                keep.extend(v.files.iter().cloned());
                true
            }
            None => false,
        });
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name != WRITE_LOCK && is_index_file(&name) && !keep.contains(&name) && std::fs::remove_file(e.path()).is_ok() {
                self.unsynced.remove(&name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_parsing() {
        assert_eq!(parse_generation("_0_2_Lucene90_0.dvd"), 2);
        assert_eq!(parse_generation("_0_Lucene90_0.dvd"), 0);
        assert_eq!(parse_generation("_0_a.fnm"), 10);
        assert_eq!(parse_generation("_0.cfs"), 0);
        assert_eq!(parse_generation("_1_ES87BloomFilter_0.bfi"), 0);
        assert_eq!(parse_generation("_3_1.liv"), 1);
        assert_eq!(segment_name_of("_0_2_Lucene90_0.dvd"), "_0");
        assert_eq!(segment_name_of("_1z.cfs"), "_1z");
        assert!(is_index_file("_0.si") && is_index_file("segments_3") && !is_index_file("write.lock"));
        // buckets 1, 3, 1: same-bucket keys keep insertion order
        assert_eq!(int_hash_map_order(&[17, 3, 1]), vec![0, 2, 1]);
    }
}
