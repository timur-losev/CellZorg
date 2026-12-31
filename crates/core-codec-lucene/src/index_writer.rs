// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/IndexWriter.java
//   lucene/core/src/java/org/apache/lucene/index/SegmentCommitInfo.java
//   lucene/core/src/java/org/apache/lucene/index/PendingSoftDeletes.java
//   lucene/core/src/java/org/apache/lucene/index/IndexFileDeleter.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90LiveDocsFormat.java (writeLiveDocs)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Also: IndexFileNames.java (parseGeneration), SoftDeletesRetentionMergePolicy
// .java (keepFullyDeletedSegment, numDeletesToMerge, applyRetentionQuery),
// StandardDirectoryReader.java (nrtIsCurrent), SegmentInfos.java
// (applyMergeChanges), IndexWriter.validateIndexSort, IndexingChain
// .maybeSortSegment, DocumentsWriterPerThread.updateDocuments (the parent
// field a sorted block needs), IndexFileDeleter (commits, deleteCommits)
// and KeepOnlyLastCommitDeletionPolicy (the default IndexDeletionPolicy),
// IndexWriter.addIndexes(Directory...) and copySegmentAsIs.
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
// * addDocuments / softUpdateDocuments: a block of documents kept
//   contiguous, its last document the parent; the previous copy of a block
//   is passed as the address of its last document and the number of
//   documents before it (every document of a block carries the term, and a
//   block is only ever deleted whole, so merges keep it contiguous);
// * an index sort (IndexWriterConfig.setIndexSort, with its parent field):
//   a flush sorts the buffer's documents (index_sort.rs) before writing
//   them, so the addresses handed out for it move; each sorted flush is
//   reported as a MergeRemap of the segment onto itself, ahead of any merge
//   of the same call (take_flush_remaps and the merge calls' `remaps`);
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
//   a live View (held by readers) references it;
// * forceMerge/maybeMerge: flush(true, true), then the merges the policy
//   picks, run one after the other (mergeInit takes the merged segment's
//   name, mergeMiddle wraps each reader for the merge, merges and writes
//   the segment, commitMerge puts it where its first input was), asking the
//   policy again once they are done, until it picks no more.
//
// SegmentInfos.version moves exactly where Lucene calls checkpoint()/
// changed(): one per new segment name (a buffer's first document), one per
// published segment, one per dropped batch, one per doc-values write at
// refresh, setLiveCommitData plus commit.
//
// JVM artifacts not carried over: ReaderPool/ReadersAndUpdates reference
// counting and pooled SegmentReaders, the delete queue and frozen packets
// (updates are attached to their target segment at once), DWPT pools and
// flush control, the merge scheduler's threads (merges run in the calling
// thread, in the order the policy lists them; Lucene names a merged
// segment when its merge starts, which with one merge at a time is that
// order).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use crate::codec_util::ID_LENGTH;
use crate::dv_updates;
use crate::field_numbers::FieldNumbers;
use crate::indexing_chain::{DocField, IndexOptions, IndexingChain, InvertState, InvertedSegment, VectorSchema};
use crate::java_hash::JavaHashSet;
use crate::merge::{MergeInput, MergedSegment, NotSupported};
use crate::merge_policy::{OneMerge, SegmentStat};
use crate::reader::{BoxErr, CentroidResolver, IndexReader, KnnResolver, PostingsResolver, SegmentHandle, SegmentRef};
use crate::segment_infos::{self, SegmentInfos};
use crate::segment_writer::{build_segments_n, new_segment_id, to_base36, CommitParams, CommitSegment, LUCENE_VERSION};

pub const WRITE_LOCK: &str = "write.lock";

/// The codec that writes a flushed buffer as a segment (Codec SPI).
pub trait SegmentCodec: Send + Sync {
    fn name(&self) -> &str;
    /// All files of the segment, `.si` included.
    fn write_segment(&self, seg: &InvertedSegment, name: &str, id: &[u8; ID_LENGTH]) -> Vec<(String, Vec<u8>)>;
    /// How a merge reads the postings formats this codec writes beside
    /// Lucene's (PostingsFormat SPI lookups).
    fn postings_resolver(&self) -> Option<PostingsResolver> {
        None
    }
    /// How a merge reads the vectors formats this codec writes.
    fn knn_resolver(&self) -> Option<KnnResolver> {
        None
    }
    /// Which of this codec's vectors readers expose a centroid to a merge.
    fn centroid_resolver(&self) -> Option<CentroidResolver> {
        None
    }
    /// Which of this codec's vectors readers hand a merge an HNSW graph.
    fn graph_resolver(&self) -> Option<crate::reader::GraphResolver> {
        None
    }
    /// The stored-fields mode this codec writes (a merge copies chunks only
    /// from segments written with the same).
    fn stored_fields_mode(&self) -> crate::stored_fields::StoredFieldsMode {
        crate::stored_fields::LUCENE_BEST_SPEED
    }
    /// Refuse a merged segment this codec cannot write yet; asked before
    /// the merge takes its name.
    fn check_merged(&self, merged: &MergedSegment) -> Result<(), BoxErr> {
        let _ = merged;
        Err(Box::new(crate::merge::NotSupported(format!("merging segments of codec [{}]", self.name()))))
    }
    /// All files of a merged segment, `.si` included. `details`: the
    /// diagnostics IndexWriter and the merge policy add for the merge;
    /// `compound` decides from the merged files' total size (before any
    /// packing) whether they go into a compound file.
    fn write_merged(
        &self,
        merged: &MergedSegment,
        name: &str,
        id: &[u8; ID_LENGTH],
        details: &[(String, String)],
        compound: &dyn Fn(i64) -> bool,
    ) -> Vec<(String, Vec<u8>)> {
        let _ = (merged, name, id, details, compound);
        unreachable!("check_merged refuses every merge of this codec")
    }
}

/// A merge policy as IndexWriter consults it (MergePolicy and the
/// OneMerges it returns). Segments are described by SegmentStat; the
/// writer applies soft-deletes retention itself (WriterConfig).
/// The soft-deletes retention minimum (SoftDeletesRetentionMergePolicy's
/// retention query supplier: documents whose retention field is at or
/// above it stay). The writer asks for it only where Lucene builds the
/// retention query: keepFullyDeletedSegment for a fully deleted segment,
/// numDeletesToMerge for a segment with soft deletes, and wrapForMerge for a
/// merging segment with deletes. Elasticsearch's supplier
/// (SoftDeletesPolicy.getMinRetainedSeqNo) raises a minimum that never
/// moves back, on every call, so when it is asked shows in later commits.
pub type MinRetained<'a> = dyn FnMut() -> i64 + 'a;

pub trait MergePolicy {
    /// findMerges: natural merges; `merging`: segments a running merge
    /// holds (MergeContext.getMergingSegments)
    fn find_merges(&self, infos: &[SegmentStat], merging: &HashSet<String>) -> Vec<PolicyMerge>;
    /// findForcedMerges; `segments_to_merge`: name -> whether the segment
    /// was in the index when the forced merge started
    fn find_forced_merges(
        &self,
        infos: &[SegmentStat],
        max_segment_count: i32,
        segments_to_merge: &HashMap<String, bool>,
    ) -> Vec<PolicyMerge>;
    /// findForcedDeletesMerges
    fn find_forced_deletes_merges(&self, infos: &[SegmentStat]) -> Vec<PolicyMerge>;
    /// useCompoundFile for the merged segment `merged` among `infos`
    fn use_compound_file(&self, infos: &[SegmentStat], merged: &SegmentStat) -> bool;
    /// A field whose postings a merge keeps for the reader's live
    /// documents only (OneMerge.wrapForMerge, before retention).
    fn prune_postings_field(&self) -> Option<&str> {
        None
    }
    /// The numeric doc-values fields a merge keeps for the documents the
    /// retention query matches in the merge reader only (a OneMerge
    /// wrapper over the retention-wrapped reader, as Elasticsearch's
    /// PruningMergePolicy is): the reader is wrapped when any of them has
    /// a value, all of them filtered by the same documents.
    fn prune_numeric_dv_fields(&self) -> Vec<&str> {
        Vec::new()
    }
    /// A stored field the same merge reader drops from the documents it
    /// does not keep the numeric doc values of (PruningMergePolicy's
    /// stored-fields filter, over the same documents).
    fn prune_stored_field(&self) -> Option<&str> {
        None
    }
}

/// One merge a policy picked: its segments in merge order, and the
/// diagnostics OneMerge.setMergeInfo adds to the merged segment.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyMerge {
    pub segments: OneMerge,
    pub diagnostics: Vec<(String, String)>,
}

/// What a merge did to document addresses: the documents of the segments
/// `merged` (ordinals) moved to segment `new_ord` (None: the merged
/// segment was dropped), doc_maps[i][old doc] the new doc (-1: dropped).
#[derive(Debug, Clone)]
pub struct MergeRemap {
    pub merged: Vec<u64>,
    pub doc_maps: Vec<Vec<i32>>,
    pub new_ord: Option<u64>,
}

/// A merge this writer ran: OneMerge.totalNumDocs (the merged segments'
/// maxDoc) and totalBytesSize (their SegmentCommitInfo.sizeInBytes), and
/// how long it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRecord {
    pub total_num_docs: i64,
    pub total_bytes_size: i64,
    pub took: std::time::Duration,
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
    /// IndexWriterConfig.setIndexSort (empty: no index sort)
    pub index_sort: Vec<crate::index_sort::SortField>,
    /// IndexWriterConfig.setParentField
    pub parent_field: Option<String>,
    /// IndexWriterConfig.setIndexDeletionPolicy with a policy of the
    /// owner's: each commit stays until delete_commits_before lets it go
    /// (false: KeepOnlyLastCommitDeletionPolicy, Lucene's default)
    pub keep_commits: bool,
}

impl WriterConfig {
    /// A fresh global field-number map of this configuration.
    fn field_numbers(&self) -> FieldNumbers {
        FieldNumbers::new(self.soft_deletes_field.as_deref()).with_parent_field(self.parent_field.as_deref())
    }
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
    /// SegmentInfo.getVersion: the Lucene version that wrote the segment
    pub version: crate::LuceneVersion,
    /// SegmentInfo.getUseCompoundFile
    pub compound: bool,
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

    /// The live documents a reader of the last written generation sees
    /// (hard and soft deletes); None without deletes.
    fn live_docs(&self) -> Option<Vec<bool>> {
        if self.del_count + self.soft_del_count == 0 {
            return None;
        }
        Some(
            (0..self.max_doc as usize)
                .map(|d| !self.soft_values[d] && self.hard_live.as_ref().is_none_or(|l| l[d]))
                .collect(),
        )
    }

    /// The segment as a reader of its current generation reports it.
    fn figures(&self) -> SegmentFigures {
        SegmentFigures {
            name: self.name.clone(),
            id: self.id,
            max_doc: self.max_doc,
            deleted: self.del_count + self.soft_del_count,
            info_files: self.base_files.clone(),
            generation_files: self.generation_files(),
            version: self.version,
            compound: self.compound,
        }
    }

    pub fn segment_ref(&self) -> SegmentRef {
        SegmentRef {
            name: self.name.clone(),
            id: self.id,
            del_gen: self.del_gen,
            field_infos_gen: self.field_infos_gen,
        }
    }

    /// The files SegmentCommitInfo.files() adds to the SegmentInfo's, in
    /// the order it adds them: live docs, doc values updates, field infos.
    fn generation_files(&self) -> Vec<String> {
        let mut files = Vec::new();
        if self.del_gen != -1 {
            files.push(format!("{}_{}.liv", self.name, to_base36(self.del_gen as u64)));
        }
        for (_, fs) in &self.dv_update_files {
            files.extend(fs.iter().cloned());
        }
        files.extend(self.field_infos_files.iter().cloned());
        files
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
    /// each segment's document counts and files as the view saw them
    pub segment_figures: Vec<SegmentFigures>,
}

/// One segment of a view as an NRT SegmentReader reports it: maxDoc, the
/// documents its live docs hide (hard and soft deletes), and the files of
/// SegmentCommitInfo.files(): the SegmentInfo's own, then the live docs,
/// doc values update and field infos files, in the order that method adds
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentFigures {
    pub name: String,
    /// SegmentInfo.getId: the id its .si file is checked against
    pub id: [u8; ID_LENGTH],
    pub max_doc: i32,
    pub deleted: i32,
    pub info_files: Vec<String>,
    pub generation_files: Vec<String>,
    /// SegmentInfo.getVersion
    pub version: crate::LuceneVersion,
    /// SegmentInfo.getUseCompoundFile
    pub compound: bool,
}

impl SegmentFigures {
    /// SegmentCommitInfo.files() in its iteration order: a HashSet copy of
    /// SegmentInfo.files() (itself a HashSet filled in .si order) with the
    /// generation files added.
    pub fn files_in_iteration_order(&self) -> Vec<String> {
        let mut info = crate::java_hash::JavaHashSet::new();
        for f in &self.info_files {
            info.insert(f);
        }
        let mut files = crate::java_hash::JavaHashSet::from_collection(info.iter());
        for f in &self.generation_files {
            files.insert(f);
        }
        files.iter().map(str::to_string).collect()
    }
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
    /// IndexWriter.maybeMerge (the flag): a reader open or a commit flushed
    /// documents or applied deletes, so the policy is asked for merges
    merge_pending: bool,
    /// segments of natural merges this writer refused to write
    /// (NotSupported); triggered merges leave them out of the policy's view
    refused: HashSet<String>,
    /// how sorted flushes renumbered their documents, not yet handed to
    /// the caller (MergeRemap with the flushed segment as its own target)
    flush_remaps: Vec<MergeRemap>,
    /// the merges run since the last take_merge_records, for the merge
    /// scheduler's statistics
    merge_records: Vec<MergeRecord>,
    counter: u64,
    version: i64,
    generation: u64,
    next_write_generation: u64,
    change_count: u64,
    last_commit_change_count: u64,
    /// the commits the deletion policy keeps, oldest first (IndexFileDeleter
    /// .commits); the last is the latest commit
    commits: Vec<KeptCommit>,
    unsynced: HashSet<String>,
    views: Vec<Weak<View>>,
    /// commits held while their files are read
    held: Vec<Weak<HeldCommit>>,
}

/// A commit held while its files are read (an IndexCommit the deletion
/// policy snapshotted): its files stay on disk until it is dropped, also
/// once the policy no longer keeps the commit.
#[derive(Debug)]
pub struct HeldCommit {
    /// its segments_N file
    pub segments_file: String,
    pub files: Vec<String>,
    pub user_data: BTreeMap<String, String>,
}

/// An index commit the deletion policy keeps: its segments_N, the files it
/// references and its user data.
#[derive(Debug, Clone)]
struct KeptCommit {
    files: HashSet<String>,
    user_data: BTreeMap<String, String>,
    /// SegmentInfos.totalMaxDoc
    total_max_doc: i64,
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
    let name = publish_commit_point(dir, generation, version, counter, segments, user_data)?;
    for e in std::fs::read_dir(dir)? {
        let f = e?.file_name().to_string_lossy().into_owned();
        if f.starts_with("segments_") && f != name {
            let _ = std::fs::remove_file(dir.join(&f));
        }
    }
    Ok(name)
}

/// pending_segments_N, fsync, rename: the commit point alone, the older
/// ones left to the writer's file deleter.
fn publish_commit_point(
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
                let numbers = config.field_numbers();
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
                    merge_pending: false,
                    refused: HashSet::new(),
                    flush_remaps: Vec::new(),
                    merge_records: Vec::new(),
                    counter: (max_segment_name + 1) as u64,
                    version: 0,
                    generation: 0,
                    next_write_generation: max_segment_gen,
                    change_count: 0,
                    last_commit_change_count: 0,
                    commits: Vec::new(),
                    unsynced: HashSet::new(),
                    views: Vec::new(),
                    held: Vec::new(),
                };
                w.delete_unreferenced_files();
                w
            }
        };
        // changed(): the cleared segment list
        writer.checkpoint();
        Ok(writer)
    }

    /// The writer's state of a committed segment (IndexWriter's
    /// SegmentInfos and ReaderPool entry): `disk_gen` is the highest
    /// generation of its files on disk.
    fn writer_segment(
        config: &WriterConfig,
        sci: &segment_infos::SegmentCommitInfo,
        handle: &SegmentHandle,
        si: &crate::segment_info::SegmentInfo,
        disk_gen: i64,
    ) -> Result<WriterSegment, BoxErr> {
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
        let next_gen = |g: i64| (if g == -1 { 1 } else { g + 1 }).max(disk_gen + 1);
        Ok(WriterSegment {
            ord: u64::from_str_radix(&sci.name[1..], 36)?,
            name: sci.name.clone(),
            id: sci.id,
            sci_id: sci.sci_id.unwrap_or_else(|| new_segment_id(0x11)),
            codec: sci.codec.clone(),
            max_doc,
            base_files: si.files.clone(),
            version: si.version,
            compound: si.is_compound_file,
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
        })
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

        let mut numbers = config.field_numbers();
        let mut segments = Vec::new();
        for sci in &commit.segments {
            let handle = SegmentHandle::open(dir, &sci.name, &sci.id, sci.del_gen, sci.field_infos_gen)?;
            // IndexWriter.getFieldNumberMap: committed numbers are preferred
            for f in &handle.fields {
                numbers.add_or_get(&f.name, f.number);
            }
            let si = crate::segment_info::read(&std::fs::read(dir.join(format!("{}.si", sci.name)))?, &sci.id, &sci.name)?;
            // IndexWriter.validateIndexSort
            if !create
                && !config.index_sort.is_empty()
                && !crate::index_sort::is_congruent_sort(&config.index_sort, &si.index_sort)
            {
                let previous = if si.index_sort.is_empty() {
                    "null".to_string()
                } else {
                    crate::index_sort::sort_to_string(&si.index_sort)
                };
                return Err(format!(
                    "cannot change previous indexSort={previous} (from segment={}) to new indexSort={}",
                    sci.name,
                    crate::index_sort::sort_to_string(&config.index_sort)
                )
                .into());
            }
            let disk_gen = max_per_segment_gen.get(&sci.name).copied().unwrap_or(0);
            segments.push(Self::writer_segment(&config, sci, &handle, &si, disk_gen)?);
        }

        let committed: HashSet<String> = segments.iter().flat_map(|s| s.files()).collect();
        let (segments, numbers) = if create {
            // a fresh SegmentInfos: no segments, a fresh field number map
            (Vec::new(), config.field_numbers())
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
            merge_pending: false,
            refused: HashSet::new(),
            flush_remaps: Vec::new(),
            merge_records: Vec::new(),
            counter,
            version: commit.version,
            generation,
            next_write_generation: max_segment_gen,
            change_count: 0,
            last_commit_change_count: 0,
            commits: Vec::new(),
            unsynced: HashSet::new(),
            views: Vec::new(),
            held: Vec::new(),
        };
        let mut files = committed;
        files.insert(segments_file.to_string());
        let total_max_doc = writer.segments.iter().map(|s| s.max_doc as i64).sum();
        writer.commits.push(KeptCommit { files, user_data: commit.user_data.clone(), total_max_doc });
        writer.delete_unreferenced_files();
        Ok(writer)
    }

    /// IndexWriter.addIndexes(Directory...) without buffered documents:
    /// the segments of each directory's latest commit, in order, join this
    /// index under new names (newSegmentName), their files hard-linked,
    /// else copied, byte for byte under the new names (copySegmentAsIs: a
    /// segment keeps its ids, generations and deletes; its .si lists its
    /// files by the old name). Returns each directory's (old, new) segment
    /// names. No merge follows here: the caller runs its merges.
    pub fn add_indexes(&mut self, sources: &[&Path]) -> Result<Vec<Vec<(String, String)>>, BoxErr> {
        if self.buffer.max_doc() > 0 {
            return Err("addIndexes(Directory...) over buffered documents is not supported".into());
        }
        let mut commits = Vec::with_capacity(sources.len());
        for dir in sources {
            let names = list_files(dir)?;
            let (file, generation) = segment_infos::latest_segments_file(&names)
                .ok_or_else(|| format!("no segments* file found in {}", dir.display()))?;
            let sis = segment_infos::read_commit(&std::fs::read(dir.join(&file))?, generation)?;
            if sis.index_created_version_major != LUCENE_VERSION.0 as i32 {
                return Err(format!(
                    "Cannot use addIndexes(Directory) with indexes that have been created by a different Lucene version. \
                     The current index was generated by Lucene {} while one of the directories contains an index that was \
                     generated with Lucene {}",
                    LUCENE_VERSION.0, sis.index_created_version_major
                )
                .into());
            }
            commits.push((dir, sis));
        }
        let mut renamed = Vec::with_capacity(commits.len());
        let mut added = Vec::new();
        for (dir, sis) in &commits {
            let mut names = Vec::with_capacity(sis.segments.len());
            for sci in &sis.segments {
                let source = SegmentHandle::open(dir, &sci.name, &sci.id, sci.del_gen, sci.field_infos_gen)?;
                let si = crate::segment_info::read(&std::fs::read(dir.join(format!("{}.si", sci.name)))?, &sci.id, &sci.name)?;
                if !self.config.index_sort.is_empty() && !crate::index_sort::is_congruent_sort(&self.config.index_sort, &si.index_sort) {
                    let previous = if si.index_sort.is_empty() {
                        "null".to_string()
                    } else {
                        crate::index_sort::sort_to_string(&si.index_sort)
                    };
                    return Err(format!(
                        "cannot change index sort from {previous} to {}",
                        crate::index_sort::sort_to_string(&self.config.index_sort)
                    )
                    .into());
                }
                // newSegmentName
                let ord = self.counter;
                self.counter += 1;
                self.change_count += 1;
                self.version += 1;
                let name = format!("_{}", to_base36(ord));
                // globalFieldNumberMap.addOrGet
                let numbers = self.buffer.field_numbers_mut();
                for f in &source.fields {
                    numbers.add_or_get(&f.name, f.number);
                }
                let mut files: Vec<String> = si.files.clone();
                if sci.del_gen != -1 {
                    files.push(format!("{}_{}.liv", sci.name, to_base36(sci.del_gen as u64)));
                }
                files.extend(sci.field_infos_files.iter().cloned());
                for fs in sci.dv_update_files.values() {
                    files.extend(fs.iter().cloned());
                }
                for file in &files {
                    let target = self.dir.join(crate::segment_info::named_for_this_segment(&name, file));
                    if std::fs::hard_link(dir.join(file), &target).is_err() {
                        std::fs::copy(dir.join(file), &target)?;
                    }
                    self.unsynced.insert(crate::segment_info::named_for_this_segment(&name, file));
                }
                let copied = segment_infos::SegmentCommitInfo {
                    name: name.clone(),
                    id: sci.id,
                    codec: sci.codec.clone(),
                    del_gen: sci.del_gen,
                    del_count: sci.del_count,
                    field_infos_gen: sci.field_infos_gen,
                    dv_gen: sci.dv_gen,
                    soft_del_count: sci.soft_del_count,
                    sci_id: sci.sci_id,
                    field_infos_files: sci.field_infos_files.iter().map(|f| crate::segment_info::named_for_this_segment(&name, f)).collect(),
                    dv_update_files: sci
                        .dv_update_files
                        .iter()
                        .map(|(k, fs)| (*k, fs.iter().map(|f| crate::segment_info::named_for_this_segment(&name, f)).collect()))
                        .collect(),
                };
                let handle = SegmentHandle::open(&self.dir, &name, &sci.id, sci.del_gen, sci.field_infos_gen)?;
                let si = crate::segment_info::read(&std::fs::read(self.dir.join(format!("{name}.si")))?, &sci.id, &name)?;
                let disk_gen = sci.del_gen.max(sci.field_infos_gen).max(sci.dv_gen).max(0);
                added.push(Self::writer_segment(&self.config, &copied, &handle, &si, disk_gen)?);
                names.push((sci.name.clone(), name));
            }
            renamed.push(names);
        }
        // segmentInfos.addAll, checkpoint
        self.segments.extend(added);
        self.checkpoint();
        Ok(renamed)
    }

    /// IndexWriter.deleteDocuments for the documents a query matched in
    /// one segment, applied at once: they leave the segment's live docs,
    /// written as its next live docs generation (Lucene90LiveDocsFormat).
    /// Returns how many were newly deleted.
    pub fn delete_documents_hard(&mut self, segment: &str, docs: &[i32]) -> Result<i32, BoxErr> {
        let i = self.segments.iter().position(|s| s.name == segment).ok_or_else(|| format!("no segment [{segment}]"))?;
        let seg = &mut self.segments[i];
        let mut live = seg.hard_live.clone().unwrap_or_else(|| vec![true; seg.max_doc as usize]);
        let mut newly = 0;
        for &d in docs {
            let d = d as usize;
            // a soft-deleted document counts once, as a hard delete
            if d < live.len() && live[d] {
                live[d] = false;
                newly += 1;
                if seg.soft_values[d] {
                    seg.soft_del_count -= 1;
                }
            }
        }
        if newly == 0 {
            return Ok(0);
        }
        // SegmentCommitInfo.getNextDelGen
        let gen = if seg.del_gen == -1 { 1 } else { seg.del_gen + 1 };
        let mut out = crate::output::Output::new();
        out.write_index_header("Lucene90LiveDocs", 0, &seg.id, &to_base36(gen as u64));
        let mut deleted = 0;
        for word in live.chunks(64) {
            let mut w = 0u64;
            for (bit, l) in word.iter().enumerate() {
                if *l {
                    w |= 1 << bit;
                } else {
                    deleted += 1;
                }
            }
            out.write_le_i64(w as i64);
        }
        out.write_footer();
        let file = format!("{}_{}.liv", seg.name, to_base36(gen as u64));
        std::fs::write(self.dir.join(&file), &out.buf)?;
        self.unsynced.insert(file);
        seg.del_gen = gen;
        seg.del_count = deleted;
        seg.hard_live = Some(live);
        // advanceDelGen: a new SegmentCommitInfo id
        seg.sci_id = new_segment_id(0x37);
        self.checkpoint();
        Ok(newly)
    }

    /// IndexWriter.deleteAll: buffered documents are discarded (the name
    /// their segment took stays consumed), every segment is dropped, field
    /// numbering starts over; the files of the last commit stay until the
    /// next commit.
    pub fn delete_all(&mut self) {
        self.buffer = IndexingChain::with_field_numbers(self.config.field_numbers());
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

    /// IndexWriter.ramBytesUsed: the bytes the buffered documents hold,
    /// with the buffered documents an update soft-deleted
    pub fn ram_bytes_used(&self) -> i64 {
        self.buffer.ram_bytes_used() + (self.buffer_soft_deletes.len() * size_of::<i32>()) as i64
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
        self.add_document_in_block(doc, norm, true)
    }

    /// One document of a block (`last`: the block's last document, which
    /// gets the parent field).
    fn add_document_in_block(&mut self, doc: &[DocField], norm: NormFn, last: bool) -> Result<DocAddress, String> {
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
        self.buffer.add_document_in_block(doc, norm, last)?;
        Ok(DocAddress { segment: ord, doc: docid })
    }

    /// addDocuments: the block's documents get consecutive docIDs; the
    /// address returned is the last one's. A document the indexing chain
    /// refuses leaves the documents of the block added before it deleted
    /// (DocumentsWriterPerThread.deleteLastDocs; marked through the soft
    /// deletes here, a failure only a schema conflict the caller's mapping
    /// prevents can cause).
    pub fn add_documents(&mut self, docs: &[Vec<DocField>], norm: NormFn) -> Result<DocAddress, String> {
        let block: Vec<&[DocField]> = docs.iter().map(Vec::as_slice).collect();
        self.add_block(&block, norm)
    }

    fn add_block(&mut self, docs: &[&[DocField]], norm: NormFn) -> Result<DocAddress, String> {
        // DocumentsWriterPerThread.updateDocuments
        if self.config.parent_field.is_none() && !self.config.index_sort.is_empty() && docs.len() > 1 {
            return Err("a parent field must be set in order to use document blocks with index sorting; \
                        see IndexWriterConfig#setParentField"
                .to_string());
        }
        let mut last = None;
        for (i, doc) in docs.iter().enumerate() {
            match self.add_document_in_block(doc, norm, i + 1 == docs.len()) {
                Ok(addr) => last = Some(addr),
                Err(e) => {
                    if let (Some(at), Some(soft)) = (last, self.config.soft_deletes_field.clone()) {
                        self.buffer.field_numbers_mut().verify_or_create_dv_only_field(&soft);
                        self.pending_packet = true;
                        self.soft_delete_block(at, i as u32 - 1);
                    }
                    return Err(e);
                }
            }
        }
        // DocumentsWriterPerThread.updateDocuments: set once the whole block
        // is in, not for a block that failed part way
        if docs.len() > 1 {
            self.buffer.set_has_blocks();
        }
        last.ok_or_else(|| "a block holds at least one document".to_string())
    }

    /// softUpdateDocument(term, doc, softDeletes) where the term matches the
    /// live document at `prior` (None: no live document carries the term).
    pub fn soft_update_document(
        &mut self,
        prior: Option<DocAddress>,
        doc: &[DocField],
        norm: NormFn,
    ) -> Result<DocAddress, String> {
        self.soft_update_block(prior.map(|p| (p, 0)), &[doc], norm)
    }

    /// softUpdateDocuments(term, docs, softDeletes) where the term matches
    /// the live block whose last document is at `prior.0`, with `prior.1`
    /// documents before it.
    pub fn soft_update_documents(
        &mut self,
        prior: Option<(DocAddress, u32)>,
        docs: &[Vec<DocField>],
        norm: NormFn,
    ) -> Result<DocAddress, String> {
        let block: Vec<&[DocField]> = docs.iter().map(Vec::as_slice).collect();
        self.soft_update_block(prior, &block, norm)
    }

    fn soft_update_block(
        &mut self,
        prior: Option<(DocAddress, u32)>,
        docs: &[&[DocField]],
        norm: NormFn,
    ) -> Result<DocAddress, String> {
        // buildDocValuesUpdate registers the field before the documents
        let soft = self
            .config
            .soft_deletes_field
            .clone()
            .ok_or("softUpdateDocument can only be used with soft deletes enabled")?;
        self.buffer.field_numbers_mut().verify_or_create_dv_only_field(&soft);
        let addr = self.add_block(docs, norm)?;
        // the buffered update reaches the term's live documents before the block
        self.pending_packet = true;
        if let Some((p, before)) = prior {
            self.soft_delete_block(p, before);
        }
        Ok(addr)
    }

    /// The soft deletes of the documents `last.doc - before ..= last.doc`.
    fn soft_delete_block(&mut self, last: DocAddress, before: u32) {
        let first = last.doc - before as i32;
        if Some(last.segment) == self.buffer_ord {
            for doc in first..=last.doc {
                if !self.buffer_soft_deletes.contains(&doc) {
                    self.buffer_soft_deletes.push(doc);
                }
            }
        } else if let Some(seg) = self.segments.iter_mut().find(|s| s.ord == last.segment) {
            for doc in first..=last.doc {
                if seg.is_live(doc) {
                    seg.pending.push(doc);
                }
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
    fn keep_fully_deleted(seg: &WriterSegment, min_retained: &mut MinRetained) -> bool {
        seg.retention_max >= min_retained()
    }

    /// DocumentsWriterPerThread flush + IndexWriter.publishFlushedSegment.
    fn flush_buffer(&mut self, min_retained: &mut MinRetained) -> Result<(), BoxErr> {
        let Some(ord) = self.buffer_ord.take() else {
            return Ok(());
        };
        let private_updates = std::mem::take(&mut self.buffer_soft_deletes);
        if self.buffer.max_doc() == 0 {
            return Ok(()); // the name stays consumed
        }
        let numbers = self.buffer.field_numbers().clone();
        let chain = std::mem::replace(&mut self.buffer, IndexingChain::with_field_numbers(numbers));
        let (mut inverted, numbers) = chain.into_parts();
        *self.buffer.field_numbers_mut() = numbers;
        let mut private_updates = private_updates;
        if !self.config.index_sort.is_empty() {
            // IndexingChain.maybeSortSegment
            let parents = if inverted.has_blocks { inverted.parent_docs() } else { None };
            if inverted.has_blocks && parents.is_none() {
                return Err("parent field is not set but the index has blocks and uses index sorting. \
                            indexCreatedVersionMajor: 10"
                    .into());
            }
            let mut keys = Vec::with_capacity(self.config.index_sort.len());
            for f in &self.config.index_sort {
                keys.push((inverted.sort_keys(f)?, f.reverse()));
            }
            if let Some(old_to_new) =
                crate::index_sort::sort_doc_map(&keys, inverted.max_doc as usize, parents.as_deref())
            {
                inverted.sort_docs(&old_to_new);
                // the segment-private deletes follow their documents
                for d in &mut private_updates {
                    *d = old_to_new[*d as usize];
                }
                self.flush_remaps.push(MergeRemap { merged: vec![ord], doc_maps: vec![old_to_new], new_ord: Some(ord) });
            }
            inverted.index_sort = self.config.index_sort.clone();
        }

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
            compound: base_files.iter().any(|f| f.ends_with(".cfs")),
            base_files,
            version: crate::LuceneVersion {
                major: LUCENE_VERSION.0 as i32,
                minor: LUCENE_VERSION.1 as i32,
                bugfix: LUCENE_VERSION.2 as i32,
            },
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
    fn drop_fully_deleted(&mut self, min_retained: &mut MinRetained) -> bool {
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
        self.write_doc_values_updates_of(&|_| true)
    }

    /// The doc-values updates of the segments `which` selects
    /// (writeDocValuesUpdatesForMerge for a merge's segments).
    fn write_doc_values_updates_of(&mut self, which: &dyn Fn(&WriterSegment) -> bool) -> Result<bool, BoxErr> {
        let mut any = false;
        for i in 0..self.segments.len() {
            if self.segments[i].pending.is_empty() || !which(&self.segments[i]) {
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
    fn flush_and_apply(&mut self, min_retained: &mut MinRetained, at_commit: bool) -> Result<(), BoxErr> {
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
            segment_figures: self.segments.iter().map(WriterSegment::figures).collect(),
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
    /// A reader open that flushed documents or applied deletes asks for
    /// merges afterwards (take_merge_pending).
    pub fn get_reader(&mut self, current: &View, min_retained: &mut MinRetained) -> Result<Option<Arc<View>>, BoxErr> {
        if self.is_current(current) {
            return Ok(None);
        }
        self.merge_pending |= self.any_changes();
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
    /// A commit that flushed documents or applied deletes asks for merges
    /// afterwards (take_merge_pending).
    pub fn commit(&mut self, user_data: Vec<(String, String)>, min_retained: &mut MinRetained) -> Result<(), BoxErr> {
        // prepareCommitInternal: anyChanges sets maybeMerge
        self.merge_pending |= self.any_changes();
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
        let user_map: BTreeMap<String, String> = user_data.iter().cloned().collect();
        let name = publish_commit_point(&self.dir, generation, self.version, self.counter, &commit_segments, user_data)?;
        self.generation = generation;
        self.next_write_generation = generation;
        self.last_commit_change_count = self.change_count;
        let mut files: HashSet<String> = files.into_iter().collect();
        files.insert(name);
        // IndexFileDeleter.checkpoint(isCommit): the policy sees the new
        // commit; Lucene's default keeps only it
        if !self.config.keep_commits {
            self.commits.clear();
        }
        let total_max_doc = self.segments.iter().map(|s| s.max_doc as i64).sum();
        self.commits.push(KeptCommit { files, user_data: user_map, total_max_doc });
        self.delete_unreferenced_files();
        Ok(())
    }

    /// The user data of the commits the deletion policy keeps, oldest
    /// first (what IndexDeletionPolicy.onCommit is shown).
    pub fn commit_user_data(&self) -> Vec<&BTreeMap<String, String>> {
        self.commits.iter().map(|c| &c.user_data).collect()
    }

    /// The user data and SegmentInfos.totalMaxDoc of the oldest commit the
    /// deletion policy keeps (the safe commit once the policy deleted those
    /// before it).
    pub fn oldest_commit_info(&self) -> Option<(&BTreeMap<String, String>, i64)> {
        self.commits.first().map(|c| (&c.user_data, c.total_max_doc))
    }

    /// Hold the oldest commit the deletion policy keeps (the safe commit
    /// once the policy deleted those before it): CombinedDeletionPolicy
    /// .acquireIndexCommit(true).
    pub fn hold_oldest_commit(&mut self) -> Option<Arc<HeldCommit>> {
        let c = self.commits.first()?;
        let mut files: Vec<String> = c.files.iter().cloned().collect();
        files.sort();
        let segments_file = files.iter().find(|f| f.starts_with("segments_"))?.clone();
        let held = Arc::new(HeldCommit { segments_file, files, user_data: c.user_data.clone() });
        self.held.push(Arc::downgrade(&held));
        Some(held)
    }

    /// IndexCommit.delete for the commits before `kept` (the policy's
    /// choice), then IndexFileDeleter.deleteCommits: the files no kept
    /// commit, segment or open view references go.
    pub fn delete_commits_before(&mut self, kept: usize) {
        if kept > 0 {
            self.commits.drain(..kept.min(self.commits.len() - 1));
            self.delete_unreferenced_files();
        }
    }

    /// IndexWriter.forceMerge(maxNumSegments, doWait = true): flush and
    /// apply every update, then the policy's forced merges until it picks
    /// no more. `vector_schema`: the vectors format a merged vector field is
    /// written with; `min_retained`: the soft-deletes retention minimum
    /// (see MinRetained). `remaps` receives how each finished merge moved
    /// documents, also when a later one fails.
    pub fn force_merge(
        &mut self,
        max_num_segments: i32,
        policy: &dyn MergePolicy,
        vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
        min_retained: &mut MinRetained,
        remaps: &mut Vec<MergeRemap>,
    ) -> Result<(), BoxErr> {
        if max_num_segments < 1 {
            return Err(format!("maxNumSegments must be >= 1; got {max_num_segments}").into());
        }
        // flush(true, true): merges the flush calls for run first
        let flushed = self.flush_for_merge(min_retained);
        remaps.append(&mut self.flush_remaps);
        if flushed? {
            self.run_natural_merges(policy, vector_schema, min_retained, remaps, true)?;
        }
        let mut segments_to_merge: HashMap<String, bool> =
            self.segments.iter().map(|s| (s.name.clone(), true)).collect();
        loop {
            let stats = self.segment_stats(min_retained)?;
            let merges = policy.find_forced_merges(&stats, max_num_segments, &segments_to_merge);
            if merges.is_empty() {
                return Ok(());
            }
            for m in &merges {
                // commitMerge cascades the forced merge to the result
                if let Some(name) = self.run_merge(m, max_num_segments, policy, vector_schema, min_retained, remaps)? {
                    segments_to_merge.entry(name).or_insert(false);
                }
            }
        }
    }

    /// IndexWriter.forceMergeDeletes(doWait = true): flush and apply every
    /// update, run the merges findForcedDeletesMerges picks, then (as each
    /// finished merge asks the policy again) the natural merges.
    pub fn force_merge_deletes(
        &mut self,
        policy: &dyn MergePolicy,
        vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
        min_retained: &mut MinRetained,
        remaps: &mut Vec<MergeRemap>,
    ) -> Result<(), BoxErr> {
        let flushed = self.flush_for_merge(min_retained);
        remaps.append(&mut self.flush_remaps);
        if flushed? {
            self.run_natural_merges(policy, vector_schema, min_retained, remaps, true)?;
        }
        let stats = self.segment_stats(min_retained)?;
        let merges = policy.find_forced_deletes_merges(&stats);
        if merges.is_empty() {
            return Ok(());
        }
        for m in &merges {
            self.run_merge(m, -1, policy, vector_schema, min_retained, remaps)?;
        }
        self.run_natural_merges(policy, vector_schema, min_retained, remaps, true)
    }

    /// IndexWriter.maybeMerge(): flush nothing, run the natural merges the
    /// policy picks until it picks no more. `explicit`: a merge this
    /// writer cannot write fails the call (a requested merge); otherwise
    /// (a triggered merge, as a background merge thread runs it) its
    /// segments are left out of later triggered merges and the others go
    /// on, and the refusal is returned once they are done.
    pub fn maybe_merge(
        &mut self,
        policy: &dyn MergePolicy,
        vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
        min_retained: &mut MinRetained,
        remaps: &mut Vec<MergeRemap>,
        explicit: bool,
    ) -> Result<(), BoxErr> {
        remaps.append(&mut self.flush_remaps);
        self.run_natural_merges(policy, vector_schema, min_retained, remaps, explicit)
    }

    /// How the sorted flushes since the last call renumbered their
    /// segments' documents (each a MergeRemap of the segment onto itself),
    /// in flush order; the merge calls hand them out first in `remaps`.
    pub fn take_flush_remaps(&mut self) -> Vec<MergeRemap> {
        std::mem::take(&mut self.flush_remaps)
    }

    /// The merges run since the last call, oldest first.
    pub fn take_merge_records(&mut self) -> Vec<MergeRecord> {
        std::mem::take(&mut self.merge_records)
    }

    /// Whether a reader open or a commit asked for merges since the last
    /// call (IndexWriter.maybeMerge.getAndSet(false)); the caller then runs
    /// maybe_merge with its policy.
    pub fn take_merge_pending(&mut self) -> bool {
        std::mem::take(&mut self.merge_pending)
    }

    /// DocumentsWriter.flushAllThreads < 0 (documents to flush) or deletes
    /// to apply (whose application sets maybeMerge when it deletes).
    fn any_changes(&self) -> bool {
        self.buffer.max_doc() > 0 || self.pending_packet
    }

    /// flush(triggerMerge, applyAllDeletes = true) without its merges:
    /// the buffer is flushed, updates are applied and written as at a
    /// commit (writeReaderPool(true)). Returns doFlush's anyChanges, or a
    /// merge request still pending.
    fn flush_for_merge(&mut self, min_retained: &mut MinRetained) -> Result<bool, BoxErr> {
        let any_changes = self.any_changes() | std::mem::take(&mut self.merge_pending);
        self.flush_and_apply(min_retained, true)?;
        self.delete_unreferenced_files();
        Ok(any_changes)
    }

    fn run_natural_merges(
        &mut self,
        policy: &dyn MergePolicy,
        vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
        min_retained: &mut MinRetained,
        remaps: &mut Vec<MergeRemap>,
        explicit: bool,
    ) -> Result<(), BoxErr> {
        let mut refusal: Option<BoxErr> = None;
        loop {
            let live: HashSet<&str> = self.segments.iter().map(|s| s.name.as_str()).collect();
            self.refused.retain(|n| live.contains(n.as_str()));
            let stats = self.segment_stats(min_retained)?;
            // refused segments count as segments a merge thread still holds
            let none = HashSet::new();
            let merges = policy.find_merges(&stats, if explicit { &none } else { &self.refused });
            if merges.is_empty() {
                return refusal.map_or(Ok(()), Err);
            }
            for m in &merges {
                match self.run_merge(m, -1, policy, vector_schema, min_retained, remaps) {
                    Ok(_) => {}
                    Err(e) if !explicit && e.is::<NotSupported>() => {
                        self.refused.extend(m.segments.iter().cloned());
                        refusal = Some(e);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }

    /// What the merge policy reads of each segment.
    fn segment_stats(&self, min_retained: &mut MinRetained) -> Result<Vec<SegmentStat>, BoxErr> {
        let mut out = Vec::with_capacity(self.segments.len());
        for s in &self.segments {
            let mut size = 0i64;
            let files = s.files();
            for f in &files {
                size += std::fs::metadata(self.dir.join(f)).map_err(|e| format!("size of [{f}]: {e}"))?.len() as i64;
            }
            out.push(SegmentStat {
                name: s.name.clone(),
                size_in_bytes: size,
                max_doc: s.max_doc,
                del_to_merge: self.num_deletes_to_merge(s, min_retained)?,
                compound: s.base_files.iter().any(|f| f.ends_with(".cfs")),
            });
        }
        Ok(out)
    }

    /// IndexWriter.numDeletesToMerge with SoftDeletesRetentionMergePolicy:
    /// the deleted documents, less the soft-deleted ones the retention
    /// query keeps.
    fn num_deletes_to_merge(&self, s: &WriterSegment, min_retained: &mut MinRetained) -> Result<i32, BoxErr> {
        let deletes = s.del_count + s.soft_del_count + s.pending.len() as i32;
        if deletes == 0 || s.soft_del_count == 0 {
            return Ok(deletes);
        }
        let retained = self.retained(s, min_retained)?;
        let live = |d: usize| s.is_live(d as i32);
        Ok(deletes - (0..s.max_doc as usize).filter(|&d| retained[d] && !live(d)).count() as i32)
    }

    /// Per document: carries the soft-deletes field and matches the
    /// retention query (retention field >= min_retained).
    fn retained(&self, s: &WriterSegment, min_retained: &mut MinRetained) -> Result<Vec<bool>, BoxErr> {
        // the retention query is built (its supplier asked) before anything
        // is matched
        let min_retained = min_retained();
        let mut out = vec![false; s.max_doc as usize];
        let Some(field) = &self.config.retention_field else {
            return Ok(out);
        };
        if s.retention_max < min_retained {
            return Ok(out);
        }
        let handle = SegmentHandle::open(&self.dir, &s.name, &s.id, s.del_gen, s.field_infos_gen)?;
        if let Some(col) = handle.numeric_dv_by_doc(field)? {
            for (d, values) in col.iter().enumerate() {
                out[d] = s.soft_values[d] && values.iter().any(|&v| v >= min_retained);
            }
        }
        Ok(out)
    }

    /// PruningMergePolicy.wrapReader: the documents of a merging segment
    /// that keep `field`'s values, those the retention query matches (its
    /// scorer, which does not apply live documents); None when nothing is
    /// pruned (no document has a value, or the query matches every
    /// document). The retention query is asked for again here.
    fn numeric_dv_keep(&self, s: &WriterSegment, fields: &[&str], min_retained: &mut MinRetained) -> Result<Option<Vec<bool>>, BoxErr> {
        if fields.is_empty() {
            return Ok(None);
        }
        let handle = SegmentHandle::open(&self.dir, &s.name, &s.id, s.del_gen, s.field_infos_gen)?;
        let mut has_values = false;
        for field in fields {
            has_values |= handle.numeric_dv_by_doc(field)?.is_some_and(|col| col.iter().any(|v| !v.is_empty()));
        }
        if !has_values {
            return Ok(None);
        }
        let min_retained = min_retained();
        let Some(retention) = &self.config.retention_field else {
            return Ok(Some(vec![false; s.max_doc as usize]));
        };
        let mut keep = vec![false; s.max_doc as usize];
        if let Some(col) = handle.numeric_dv_by_doc(retention)? {
            for (d, values) in col.iter().enumerate() {
                keep[d] = values.iter().any(|&v| v >= min_retained);
            }
        }
        // the cardinality check: when every document is retained the
        // reader stays as it is
        if keep.iter().all(|&k| k) {
            return Ok(None);
        }
        Ok(Some(keep))
    }

    /// mergeInit + mergeMiddle + commitMerge for one merge. Returns the
    /// merged segment's name unless it was dropped.
    fn run_merge(
        &mut self,
        merge: &PolicyMerge,
        max_num_segments: i32,
        policy: &dyn MergePolicy,
        vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
        min_retained: &mut MinRetained,
        remaps: &mut Vec<MergeRemap>,
    ) -> Result<Option<String>, BoxErr> {
        let names: HashSet<&str> = merge.segments.iter().map(String::as_str).collect();
        for n in &merge.segments {
            if !self.segments.iter().any(|s| &s.name == n) {
                return Err(format!("merge of segment [{n}], which is not in the index").into());
            }
        }
        // mergeInit: pending doc-values updates of the merging segments go
        // to disk first, so the merged segment sees them
        if self.write_doc_values_updates_of(&|s| names.contains(s.name.as_str()))? {
            self.checkpoint();
        }
        let idx: Vec<usize> = merge
            .segments
            .iter()
            .map(|n| self.segments.iter().position(|s| &s.name == n).expect("checked"))
            .collect();
        // OneMerge.totalNumDocs and totalBytesSize, taken as the merge starts
        let started = std::time::Instant::now();
        let mut record = MergeRecord { total_num_docs: 0, total_bytes_size: 0, took: Default::default() };
        for &i in &idx {
            let s = &self.segments[i];
            record.total_num_docs += s.max_doc as i64;
            for f in s.files() {
                record.total_bytes_size += std::fs::metadata(self.dir.join(&f)).map_or(0, |m| m.len() as i64);
            }
        }

        // mergeMiddle: each reader wrapped for the merge
        let mut handles = Vec::with_capacity(idx.len());
        for &i in &idx {
            let s = &self.segments[i];
            let mut h = SegmentHandle::open(&self.dir, &s.name, &s.id, s.del_gen, s.field_infos_gen)?;
            if let Some(r) = self.codec.postings_resolver() {
                h.set_postings_resolver(r);
            }
            if let Some(r) = self.codec.knn_resolver() {
                h.set_knn_resolver(r);
            }
            if let Some(r) = self.codec.centroid_resolver() {
                h.set_centroid_resolver(r);
            }
            if let Some(r) = self.codec.graph_resolver() {
                h.set_graph_resolver(r);
            }
            handles.push(h);
        }
        let mut lives = Vec::with_capacity(idx.len());
        let mut filters = Vec::with_capacity(idx.len());
        let mut dv_filters = Vec::with_capacity(idx.len());
        let mut stored_filters = Vec::with_capacity(idx.len());
        let mut soft_del_count = 0i32;
        for &i in &idx {
            let s = &self.segments[i];
            let (live, filter) = match s.live_docs() {
                None => (None, None),
                Some(live) => {
                    // PrunePostingsMergePolicy-style wrappers see the
                    // reader's own live documents
                    let filter = policy.prune_postings_field().map(|f| (f.to_string(), live.clone()));
                    // SoftDeletesRetentionMergePolicy.applyRetentionQuery:
                    // deleted documents the retention query matches come
                    // back; hard deletes stay deleted (IndexWriter wraps
                    // the reader again with the hard live docs)
                    let retained = self.retained(s, min_retained)?;
                    let merge_live: Vec<bool> = (0..s.max_doc as usize)
                        .map(|d| (live[d] || retained[d]) && s.hard_live.as_ref().is_none_or(|h| h[d]))
                        .collect();
                    (Some(merge_live), filter)
                }
            };
            if let Some(l) = &live {
                soft_del_count += (0..s.max_doc as usize).filter(|&d| l[d] && s.soft_values[d]).count() as i32;
            }
            let dv_fields = policy.prune_numeric_dv_fields();
            let dv_filter = self
                .numeric_dv_keep(s, &dv_fields, min_retained)?
                .map(|keep| (dv_fields.iter().map(|f| f.to_string()).collect::<Vec<_>>(), keep));
            let stored_filter = match (policy.prune_stored_field(), &dv_filter) {
                (Some(field), Some((_, keep))) => Some((field.to_string(), keep.clone())),
                _ => None,
            };
            lives.push(live);
            filters.push(filter);
            dv_filters.push(dv_filter);
            stored_filters.push(stored_filter);
        }
        let mut inputs: Vec<MergeInput> = handles
            .iter_mut()
            .zip(lives)
            .zip(filters)
            .zip(dv_filters)
            .zip(stored_filters)
            .map(|((((seg, live), postings_filter), numeric_dv_filter), stored_filter)| MergeInput {
                seg,
                live,
                postings_filter,
                numeric_dv_filter,
                stored_filter,
            })
            .collect();
        let stored_mode = self.codec.stored_fields_mode();
        let merged = crate::merge::merge(
            &mut inputs,
            vector_schema,
            &self.config.index_sort,
            &stored_mode,
            self.buffer.field_numbers_mut(),
        )?;
        drop(inputs);
        drop(handles);
        self.codec.check_merged(&merged)?;

        // mergeInit: the merged segment's name (newSegmentName)
        let ord = self.counter;
        self.counter += 1;
        self.change_count += 1;
        self.version += 1;
        let name = format!("_{}", to_base36(ord));
        let merged_ords: Vec<u64> = idx.iter().map(|&i| self.segments[i].ord).collect();

        if merged.segment.max_doc == 0 {
            // a merge of nothing but deleted documents writes no segment;
            // commitMerge drops its inputs
            self.apply_merge_changes(&idx, None);
            self.checkpoint();
            self.delete_unreferenced_files();
            remaps.push(MergeRemap { merged: merged_ords, doc_maps: merged.doc_maps, new_ord: None });
            self.merge_records.push(MergeRecord { took: started.elapsed(), ..record });
            return Ok(None);
        }

        let id = new_segment_id(0x31);
        let stats = self.segment_stats(min_retained)?;
        let mut details = vec![
            ("mergeMaxNumSegments".to_string(), max_num_segments.to_string()),
            ("mergeFactor".to_string(), idx.len().to_string()),
        ];
        details.extend(merge.diagnostics.iter().cloned());
        let max_doc = merged.segment.max_doc;
        let compound = |size: i64| {
            // the merged segment is not pooled yet: its hard deletes only
            let me = SegmentStat { name: name.clone(), size_in_bytes: size, max_doc, del_to_merge: 0, compound: false };
            policy.use_compound_file(&stats, &me)
        };
        let files = self.codec.write_merged(&merged, &name, &id, &details, &compound);
        for (file, bytes) in &files {
            std::fs::write(self.dir.join(file), bytes).map_err(|e| format!("writing [{file}]: {e}"))?;
            self.unsynced.insert(file.clone());
        }

        let mut soft_values = vec![false; max_doc as usize];
        if let Some(f) = merged.segment.fields.iter().find(|f| Some(&f.name) == self.config.soft_deletes_field.as_ref()) {
            for (doc, _) in f.dv_numbers.iter() {
                soft_values[doc as usize] = true;
            }
        }
        debug_assert_eq!(soft_values.iter().filter(|v| **v).count() as i32, soft_del_count);
        let retention_max = merged
            .segment
            .fields
            .iter()
            .find(|f| Some(&f.name) == self.config.retention_field.as_ref())
            .and_then(|f| f.dv_numbers.iter().flat_map(|(_, vs)| vs.iter().copied()).max())
            .unwrap_or(i64::MIN);
        let seg = WriterSegment {
            ord,
            name: name.clone(),
            id,
            sci_id: new_segment_id(0x32),
            codec: self.codec.name().to_string(),
            max_doc,
            base_files: files.iter().map(|(n, _)| n.clone()).collect(),
            version: crate::LuceneVersion {
                major: LUCENE_VERSION.0 as i32,
                minor: LUCENE_VERSION.1 as i32,
                bugfix: LUCENE_VERSION.2 as i32,
            },
            compound: files.iter().any(|(n, _)| n.ends_with(".cfs")),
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
        // commitMerge: a merged segment of retained deletes only is
        // dropped unless the retention policy keeps it
        let dropped = seg.is_fully_deleted() && !Self::keep_fully_deleted(&seg, min_retained);
        self.apply_merge_changes(&idx, if dropped { None } else { Some(seg) });
        self.checkpoint();
        self.delete_unreferenced_files();
        remaps.push(MergeRemap { merged: merged_ords, doc_maps: merged.doc_maps, new_ord: (!dropped).then_some(ord) });
        self.merge_records.push(MergeRecord { took: started.elapsed(), ..record });
        Ok((!dropped).then_some(name))
    }

    /// SegmentInfos.applyMergeChanges: the merged segment takes the place
    /// of the first merged one; the others go.
    fn apply_merge_changes(&mut self, merged_away: &[usize], mut merged: Option<WriterSegment>) {
        let away: HashSet<usize> = merged_away.iter().copied().collect();
        let old = std::mem::take(&mut self.segments);
        let mut inserted = false;
        for (i, s) in old.into_iter().enumerate() {
            if away.contains(&i) {
                if !inserted {
                    if let Some(m) = merged.take() {
                        self.segments.push(m);
                        inserted = true;
                    }
                }
            } else {
                self.segments.push(s);
            }
        }
        if let Some(m) = merged {
            self.segments.insert(0, m);
        }
    }

    /// IndexFileDeleter: delete index files referenced by neither the last
    /// commit, the current segments nor a live view. A file still open
    /// elsewhere is retried at the next checkpoint.
    pub fn delete_unreferenced_files(&mut self) {
        let mut keep: HashSet<String> = self.commits.iter().flat_map(|c| c.files.iter().cloned()).collect();
        keep.extend(self.segments.iter().flat_map(WriterSegment::files));
        self.views.retain(|w| match w.upgrade() {
            Some(v) => {
                keep.extend(v.files.iter().cloned());
                true
            }
            None => false,
        });
        self.held.retain(|w| match w.upgrade() {
            Some(c) => {
                keep.extend(c.files.iter().cloned());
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

    fn text_doc(text: &str) -> Vec<DocField> {
        let tokens = vec![crate::indexing_chain::InvertToken {
            term: text.as_bytes().to_vec(),
            position_increment: 1,
            start_offset: 0,
            end_offset: text.len(),
            payload: None,
        }];
        let mut f = DocField::new("t");
        f.invert = Some((
            IndexOptions::DocsAndFreqs,
            false,
            crate::indexing_chain::InvertValue::Tokens {
                tokens,
                final_offset: text.len(),
                final_position_increment: 0,
                position_increment_gap: 100,
                offset_gap: 1,
            },
        ));
        vec![f]
    }

    #[test]
    fn the_buffer_counts_its_bytes_until_flushed() {
        let dir = std::env::temp_dir().join(format!("cz-ram-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = WriterConfig { soft_deletes_field: None, retention_field: None, index_sort: Vec::new(), parent_field: None, keep_commits: false };
        let norm = |_: &str, o: IndexOptions, st: &InvertState| crate::indexing_chain::compute_norm(o, st);
        let mut w = IndexWriter::create(&dir, Box::new(crate::lucene104_codec::Lucene104Codec { compound: false }), config).unwrap();
        assert_eq!(w.ram_bytes_used(), 0);
        w.add_document(&text_doc("alpha"), &norm).unwrap();
        let one = w.ram_bytes_used();
        assert!(one > "alpha".len() as i64, "{one}");
        // the same term again: a posting, no new term
        w.add_document(&text_doc("alpha"), &norm).unwrap();
        let two = w.ram_bytes_used();
        assert!(two > one && two - one < one, "{one} {two}");
        w.commit(Vec::new(), &mut || 0).unwrap();
        assert_eq!(w.ram_bytes_used(), 0);
        drop(w);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn added_indexes_keep_their_segments_and_take_hard_deletes() {
        let base = std::env::temp_dir().join(format!("cz-add-indexes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = || WriterConfig { soft_deletes_field: None, retention_field: None, index_sort: Vec::new(), parent_field: None, keep_commits: false };
        let codec = || Box::new(crate::lucene104_codec::Lucene104Codec { compound: false });
        let norm = |_: &str, o: IndexOptions, st: &InvertState| crate::indexing_chain::compute_norm(o, st);
        let (a, b, target) = (base.join("a"), base.join("b"), base.join("target"));
        for (dir, words) in [(&a, ["x", "y", "z"]), (&b, ["u", "v", "w"])] {
            let mut w = IndexWriter::create(dir, codec(), config()).unwrap();
            for word in words {
                w.add_document(&text_doc(word), &norm).unwrap();
            }
            w.commit(Vec::new(), &mut || 0).unwrap();
        }
        let mut w = IndexWriter::create(&target, codec(), config()).unwrap();
        let names = w.add_indexes(&[&a, &b]).unwrap();
        assert_eq!(names, vec![vec![("_0".to_string(), "_0".to_string())], vec![("_0".to_string(), "_1".to_string())]]);
        assert_eq!(w.delete_documents_hard("_1", &[0, 2]).unwrap(), 2);
        assert_eq!(w.delete_documents_hard("_1", &[2]).unwrap(), 0);
        w.commit(vec![("k".into(), "v".into())], &mut || 0).unwrap();
        drop(w);
        let reader = IndexReader::open(&target, None).unwrap();
        assert_eq!(reader.leaves.len(), 2);
        assert_eq!(reader.num_docs(), 4);
        assert!(target.join("_1_1.liv").exists() && target.join("_1.si").exists());
        drop(reader);
        // the writer reopens what it committed
        let w = IndexWriter::create(&target, codec(), config()).unwrap();
        drop(w);
        let (w, _) = IndexWriter::open(&target, codec(), config()).unwrap();
        assert_eq!(w.segments().iter().map(|s| (s.name.clone(), s.num_docs())).collect::<Vec<_>>(), vec![("_0".into(), 3), ("_1".into(), 1)]);
        drop(w);
        let _ = std::fs::remove_dir_all(&base);
    }
}
