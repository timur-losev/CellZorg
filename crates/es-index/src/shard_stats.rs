// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/stats/CommonStats.java (getShardLevelStats)
//   action/admin/indices/stats/TransportIndicesStatsAction.java (shardOperation: the ShardStats)
//   index/shard/IndexShard.java (docStats, storeStats, indexingStats, refreshStats, flushStats,
//     segmentStats, commitStats, seqNoStats, getRetentionLeaseStats, searchIdleTime)
//   index/shard/InternalIndexingStats.java (StatsHolder.stats), index/get/ShardGetService.java
//     (stats), index/search/stats/ShardSearchStats.java (stats, StatsHolder.stats),
//   index/bulk/stats/ShardBulkStats.java (StatsHolder.stats), index/engine/MergeTracking.java (stats),
//   index/engine/ThreadPoolMergeScheduler.java (the auto-throttle rate),
//   index/engine/ThreadPoolMergeExecutorService.java (MIN_IO_RATE),
//   index/warmer/ShardIndexWarmerService.java (stats)
//   index/engine/Engine.java (docsStats, segmentsStats, fillSegmentStats, getSegmentFileSizes,
//     writerSegmentStats, denseVectorStats, getDenseVectorValueCount, sparseVectorStats)
//   index/engine/DenseVectorStatsCache.java (get, offHeapByteSize)
//   index/engine/InternalEngine.java (segmentsStats), index/engine/NoOpEngine.java (the
//     constructor's figures, segmentsStats, docStats), index/engine/ReadOnlyEngine.java
//     (translogStats, seqNoStats, getMergeStats)
//   index/store/ByteSizeDirectory.java (estimateSizeInBytes), index/store/Store.java (stats)
//   index/store/ByteSizeCachingDirectory.java, common/util/SingleObjectCache.java
//   index/engine/CommitStats.java (the constructor), common/lucene/Lucene.java (getNumDocs)
//   index/shard/ShardPath.java (getRootDataPath, getRootStatePath)
//   (from the repository root, Apache-2.0 Lucene 10.5.2) lucene/core/src/java/org/apache/lucene/index/
//     IndexFileNames.java (getExtension)
//
// One shard copy's statistics: its live counters (crate::shard_metrics)
// as the stats sections Elasticsearch builds from them, and the figures
// read from its readers, store directory, translog and last commit.

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use core_codec_lucene::index_writer::{SegmentFigures, View};
use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use core_codec_lucene::segment_infos;
use es_data::glob::simple_match_any;

use crate::engine::{BoxErr, Engine, Scope, INDEX_DIR};
use crate::errors::EsException;
use crate::shard::{ClosedShard, IndexShard};
use crate::shard_metrics::{SearchCounters, ShardMetrics};
use crate::stats::*;
use crate::translog::TranslogFigures;

/// TimeUnit.NANOSECONDS.toMillis
fn millis(nanos: i64) -> i64 {
    nanos / 1_000_000
}

/// Math.max over doubles: NaN wins.
fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// The merge scheduler's target IO rate in MB/s while it auto-throttles
/// (index.merge.scheduler.auto_throttle defaults to true):
/// ThreadPoolMergeExecutorService starts it at START_IO_RATE and moves it
/// with the merges the node runs, down to MIN_IO_RATE once they are done.
/// Merges run inline here, never queued, so the rate is the floor
/// (DIVERGENCES D-0039).
const MERGE_IO_RATE_MB_PER_SEC: f64 = 5.0;

// ---------------------------------------------------------------- figures

/// IndexFileNames.getExtension: the text after the last dot.
fn extension(file_name: &str) -> Option<&str> {
    file_name.rfind('.').map(|i| &file_name[i + 1..])
}

fn file_length(dir: &Path, name: &str) -> Option<i64> {
    std::fs::metadata(dir.join(name)).ok().map(|m| m.len() as i64)
}

/// SegmentCommitInfo.sizeInBytes: the bytes of the segment's files.
fn segment_size(dir: &Path, s: &SegmentFigures) -> i64 {
    s.info_files.iter().chain(&s.generation_files).filter_map(|f| file_length(dir, f)).sum()
}

/// Engine.docsStats over a reader's segments.
fn docs_stats(dir: &Path, segments: &[SegmentFigures]) -> DocsStats {
    let mut d = DocsStats::default();
    for s in segments {
        d.count += (s.max_doc - s.deleted) as i64;
        d.deleted += s.deleted as i64;
        d.total_size_in_bytes += segment_size(dir, s);
    }
    d
}

/// Engine.getSegmentFileSizes: a HashMap of the segment's files by
/// extension, put in SegmentCommitInfo.files() order (a second file of an
/// extension replaces the first).
fn segment_file_sizes(dir: &Path, s: &SegmentFigures) -> JavaHashMap<SegmentsStatsFileStats> {
    let mut files = JavaHashMap::new();
    for name in s.files_in_iteration_order() {
        let Some(ext) = extension(&name) else { continue };
        let Some(len) = file_length(dir, &name) else { continue };
        files.put(ext, SegmentsStatsFileStats { ext: ext.to_string(), total: len, count: 1, min: len, max: len });
    }
    files
}

/// Engine.fillSegmentStats for each segment.
fn fill_segment_stats(dir: &Path, segments: &[&SegmentFigures], include_file_sizes: bool, stats: &mut SegmentsStats) {
    for s in segments {
        stats.add_count(1);
        if include_file_sizes {
            stats.add_files(&segment_file_sizes(dir, s));
        }
    }
}

/// InternalEngine.segmentsStats and IndexShard.segmentStats: the segments
/// of the internal reader, then those only the external reader still
/// holds. The version map's and the index writer's memory are the bytes
/// their structures hold here; the bitset cache's is a JVM heap estimate
/// this node does not keep (DIVERGENCES D-0040): none is added.
fn segments_stats(dir: &Path, engine: &Engine, internal: &View, external: &View, include_file_sizes: bool) -> SegmentsStats {
    let mut stats = SegmentsStats::default();
    let internal_segments: Vec<&SegmentFigures> = internal.segment_figures.iter().collect();
    fill_segment_stats(dir, &internal_segments, include_file_sizes, &mut stats);
    let external_only: Vec<&SegmentFigures> =
        external.segment_figures.iter().filter(|s| !internal.segment_figures.iter().any(|i| i.name == s.name)).collect();
    fill_segment_stats(dir, &external_only, include_file_sizes, &mut stats);
    stats.add_version_map_memory_in_bytes(engine.version_map_ram_bytes_used());
    stats.add_index_writer_memory_in_bytes(engine.index_writer_ram_bytes_used());
    stats.update_max_unsafe_auto_id_timestamp(engine.max_unsafe_auto_id_timestamp());
    stats.add_bitset_memory_in_bytes(0);
    stats
}

/// ByteSizeDirectory.estimateSizeInBytes: the length of every file the
/// directory lists (files gone meanwhile count nothing).
/// The files of a directory with their lengths, by name.
fn directory_listing(dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, u64)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?)))
        .filter(|(_, m)| m.is_file())
        .map(|(name, m)| (name, m.len()))
        .collect();
    files.sort_unstable();
    files
}

/// ByteSizeDirectory.estimateSizeInBytes: the lengths of the files added up.
fn directory_size(listing: &[(String, u64)]) -> i64 {
    listing.iter().map(|(_, len)| *len as i64).sum()
}

/// A shard store's size as Store.stats reads it, through its
/// ByteSizeCachingDirectory: the size is measured again only once
/// index.store.stats_refresh_interval passed since it last was
/// (SingleObjectCache; 0 measures every time) and the directory changed
/// since then. A store built anew (a shard created, a copy assigned at
/// open or close) measures its first size afresh.
///
/// JVM artifact: the caching directory learns of changes from a count
/// of the outputs it closed and the files it deleted, and from the
/// outputs still open; the listing of the directory (names and lengths)
/// stands in for that count here, and tells the same: a directory whose
/// listing did not change has the size measured last.
pub struct StoreSizeCache {
    interval_ms: AtomicI64,
    measured: Mutex<Option<MeasuredSize>>,
}

struct MeasuredSize {
    size: i64,
    listing: Vec<(String, u64)>,
    /// lastRefreshTimestamp: kept while the directory did not change
    at: Instant,
}

impl StoreSizeCache {
    pub fn new(interval_ms: i64) -> StoreSizeCache {
        StoreSizeCache { interval_ms: AtomicI64::new(interval_ms), measured: Mutex::new(None) }
    }

    /// ByteSizeCachingDirectory.estimateSizeInBytes
    pub fn size(&self, dir: &Path) -> i64 {
        let interval = self.interval_ms.load(Ordering::Relaxed);
        let mut measured = self.measured.lock().unwrap();
        let now = Instant::now();
        match measured.as_mut() {
            // the first read: the initial entry counts as written while
            // outputs were open, which always needs a measure
            None => {
                let listing = directory_listing(dir);
                let size = directory_size(&listing);
                *measured = Some(MeasuredSize { size, listing, at: now });
                size
            }
            Some(m) => {
                // SingleObjectCache.needsRefresh (a negative interval,
                // as -1, is always past)
                let elapsed = now.duration_since(m.at).as_millis() as i64;
                if interval != 0 && elapsed <= interval {
                    return m.size;
                }
                let listing = directory_listing(dir);
                if listing != m.listing {
                    m.size = directory_size(&listing);
                    m.listing = listing;
                    m.at = now;
                }
                m.size
            }
        }
    }
}

/// IndexShard.storeStats: a started copy recovered every byte it reserved;
/// the data set is the directory's size (ByteSizeDirectory's default).
fn store_stats(cache: &StoreSizeCache, index_dir: &Path) -> StoreStats {
    let size = cache.size(index_dir);
    StoreStats { size_in_bytes: size, total_data_set_size_in_bytes: size, reserved_size_in_bytes: 0 }
}

fn translog_stats(t: TranslogFigures) -> Result<TranslogStats, EsException> {
    TranslogStats::new(
        t.operations as i32,
        t.size_in_bytes,
        t.uncommitted_operations as i32,
        t.uncommitted_size_in_bytes,
        t.earliest_last_modified_age,
    )
}

/// The segments of the latest commit of an index directory, as the
/// segment readers a DirectoryReader opens report them.
struct CommitSegments {
    infos: segment_infos::SegmentInfos,
    segments: Vec<SegmentFigures>,
}

fn read_latest_commit(index_dir: &Path) -> Result<CommitSegments, BoxErr> {
    let names: Vec<String> =
        std::fs::read_dir(index_dir)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let (name, generation) =
        segment_infos::latest_segments_file(&names).ok_or_else(|| format!("no commit in {}", index_dir.display()))?;
    let infos = segment_infos::read_commit(&std::fs::read(index_dir.join(name))?, generation)?;
    let mut segments = Vec::with_capacity(infos.segments.len());
    for s in &infos.segments {
        let si = std::fs::read(index_dir.join(format!("{}.si", s.name)))?;
        let info = core_codec_lucene::segment_info::read(&si, &s.id, &s.name)?;
        let mut generation_files = Vec::new();
        if s.del_gen != -1 {
            generation_files.push(format!("{}_{}.liv", s.name, core_codec_lucene::segment_writer::to_base36(s.del_gen as u64)));
        }
        for fs in s.dv_update_files.values() {
            generation_files.extend(fs.iter().cloned());
        }
        generation_files.extend(s.field_infos_files.iter().cloned());
        segments.push(SegmentFigures {
            name: s.name.clone(),
            id: s.id,
            max_doc: info.max_doc,
            deleted: s.del_count + s.soft_del_count,
            info_files: info.files.clone(),
            generation_files,
            version: info.version,
            compound: info.is_compound_file,
        });
    }
    Ok(CommitSegments { infos, segments })
}

/// The segments of the latest commit in a shard's index directory
/// (lastCommittedSegmentInfos).
pub(crate) fn read_latest_commit_segments(index_dir: &Path) -> Result<Vec<SegmentFigures>, BoxErr> {
    Ok(read_latest_commit(index_dir)?.segments)
}

/// CommitStats.getNumLeaves of a copy's last commit: its segments; None
/// when the commit cannot be read (the copy is going away).
pub(crate) fn commit_num_leaves(shard_path: &Path) -> Option<i64> {
    read_latest_commit(&shard_path.join(INDEX_DIR)).ok().map(|c| c.segments.len() as i64)
}

/// CommitStats of a commit. Its user data is Map.copyOf's, whose order is
/// salted per JVM run; it is written in key order (DIVERGENCES D-0040).
fn commit_stats(c: &CommitSegments) -> CommitStats {
    CommitStats {
        user_data: c.infos.user_data.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        generation: c.infos.generation as i64,
        id: es_codec::smile::base64_std(&c.infos.id),
        // Lucene.getNumDocs
        num_docs: c.segments.iter().map(|s| s.max_doc - s.deleted).sum(),
        num_leaves: c.segments.len() as i32,
    }
}

/// Engine.denseVectorStats over the internal reader: the vectors each
/// segment holds for the mapping's dense_vector fields, and
/// (DenseVectorStatsCache.get) each segment's off-heap sizes of every
/// such field it indexes, summed per field and file extension. A segment
/// whose sizes cannot be read adds none of them, as Elasticsearch only
/// logs the IOException.
fn dense_vector_stats(engine: &Engine) -> Result<DenseVectorStats, EsException> {
    let fields = engine.mapping().vector_fields(false);
    if fields.is_empty() {
        return Ok(DenseVectorStats::default());
    }
    let reader = engine.open_reader(Scope::Internal).map_err(|e| EsException::internal(e.to_string()))?;
    let mut stats = DenseVectorStats::default();
    for leaf in &reader.leaves {
        let mut off_heap = std::collections::BTreeMap::new();
        let mut readable = true;
        for field in &fields {
            let Some(info) = leaf.seg.fields.iter().find(|f| &f.name == field) else { continue };
            if info.vector_dimension <= 0 {
                continue;
            }
            match es_codec::flat_vectors::off_heap_byte_size(&leaf.seg, info) {
                Ok(sizes) => {
                    off_heap.insert(field.clone(), sizes);
                }
                Err(_) => readable = false,
            }
        }
        if readable {
            stats.add(&DenseVectorStats { value_count: 0, off_heap_stats: Some(off_heap), calibration_stats: None });
        }
    }
    stats.value_count = dense_vector_value_count(&reader, &fields);
    Ok(stats)
}

/// Engine.sparseVectorStats over the internal reader: per segment and
/// sparse_vector field, the documents holding a feature
/// (Terms.getDocCount); a segment that cannot be read counts nothing, as
/// Elasticsearch's IOException is only logged.
fn sparse_vector_stats(engine: &Engine) -> Result<SparseVectorStats, EsException> {
    let mut fields = engine.mapping().vector_fields(true);
    if fields.is_empty() {
        return Ok(SparseVectorStats::default());
    }
    fields.sort();
    let mut reader = engine.open_reader(Scope::Internal).map_err(|e| EsException::internal(e.to_string()))?;
    let mut value_count = 0i64;
    for leaf in &mut reader.leaves {
        for field in &fields {
            if let Ok(Some(data)) = leaf.seg.field_data(field) {
                value_count += data.doc_count as i64;
            }
        }
    }
    Ok(SparseVectorStats { value_count })
}

/// Engine.getDenseVectorValueCount summed over the leaves (a segment the
/// vectors of which cannot be read counts nothing, as Elasticsearch's
/// IOException is only logged).
fn dense_vector_value_count(reader: &IndexReader, fields: &[String]) -> i64 {
    let mut count = 0i64;
    for leaf in &reader.leaves {
        for field in fields {
            let Some(info) = leaf.seg.fields.iter().find(|f| &f.name == field) else { continue };
            if info.vector_dimension > 0 {
                if let Ok(vectors) = leaf.seg.knn_vectors(info) {
                    count += vectors.docs.len() as i64;
                }
            }
        }
    }
    count
}

/// ShardPath.getRootDataPath (and getRootStatePath, the same path): the
/// node data path the shard directory `<root>/indices/<uuid>/<id>` is in.
fn root_path(shard_path: &Path) -> String {
    shard_path.parent().and_then(Path::parent).and_then(Path::parent).unwrap_or(shard_path).display().to_string()
}

// --------------------------------------------------------------- counters

/// InternalIndexingStats.StatsHolder.stats with IndexShard.indexingStats'
/// arguments (the engine's throttling).
fn indexing_stats(m: &ShardMetrics, engine: &Engine) -> IndexingStats {
    let now = ShardMetrics::now_nanos();
    // IndexShard keeps 0 (and a time since start of 0) until it starts
    let (before, before_execution, since_started, load_at_start) = match m.started() {
        Some(s) => (s.indexing_time_nanos, s.indexing_execution_time_nanos, now - s.relative_time_nanos, s.recent_indexing_load),
        None => (0, 0, 0, 0.0),
    };
    let i = &m.indexing;
    let total_indexing_time = i.index.sum();
    let total_execution_time = total_indexing_time + i.write_indexing_buffer_time.count();
    let recent = {
        let rate = i.recent_index.lock().unwrap();
        rate.calculate_rate_since(now, rate.get_rate(now), now - since_started, load_at_start)
    };
    let peak = {
        let mut peak = i.peak_index.lock().unwrap();
        *peak = java_max(*peak, recent);
        *peak
    };
    IndexingStats {
        total: IndexingStatsTotals {
            index_count: i.index.count(),
            index_time_in_millis: millis(total_indexing_time),
            index_current: i.index_current.count(),
            index_failed_count: i.index_failed.count(),
            index_failed_due_to_version_conflict_count: i.index_failed_due_to_version_conflicts.count(),
            delete_count: i.delete.count(),
            delete_time_in_millis: millis(i.delete.sum()),
            delete_current: i.delete_current.count(),
            noop_update_count: i.noop_updates.count(),
            throttle_time_in_millis: engine.throttle_time_millis(),
            is_throttled: engine.is_throttled(),
            total_indexing_time_since_shard_started_in_nanos: total_indexing_time - before,
            total_indexing_execution_time_since_shard_started_in_nanos: total_execution_time - before_execution,
            total_active_time_in_nanos: since_started,
            recent_indexing_load: recent,
            peak_indexing_load: peak,
        },
    }
}

/// ShardSearchStats.StatsHolder.stats
fn search_totals(h: &SearchCounters, now: i64) -> SearchStatsTotals {
    SearchStatsTotals {
        query_count: h.query.count(),
        query_time_in_millis: millis(h.query.sum()),
        query_current: h.query_current.count(),
        fetch_count: h.fetch.count(),
        fetch_time_in_millis: millis(h.fetch.sum()),
        fetch_current: h.fetch_current.count(),
        scroll_count: h.scroll.count(),
        // TimeUnit.MICROSECONDS.toMillis
        scroll_time_in_millis: h.scroll.sum() / 1000,
        scroll_current: h.scroll_current.count(),
        suggest_count: h.suggest.count(),
        suggest_time_in_millis: millis(h.suggest.sum()),
        suggest_current: h.suggest_current.count(),
        query_failure: h.query_failure.count(),
        fetch_failure: h.fetch_failure.count(),
        recent_search_load: h.recent_search_load.lock().unwrap().get_rate(now),
    }
}

/// ShardSearchStats.stats: the totals, and with groups asked for, the
/// groups the shard has seen that match them (`_all` alone: every one).
fn search_stats(m: &ShardMetrics, groups: &[String]) -> SearchStats {
    let now = ShardMetrics::now_nanos();
    let group_stats = (!groups.is_empty()).then(|| {
        let known = m.search_groups.lock().unwrap();
        let mut map = JavaHashMap::with_expected_size(known.len());
        let all = groups.len() == 1 && groups[0] == "_all";
        for (name, holder) in known.iter() {
            if all || simple_match_any(groups, name) {
                map.put(name, search_totals(holder, now));
            }
        }
        map
    });
    SearchStats { total: search_totals(&m.search, now), open_contexts: m.open_contexts.count(), group_stats }
}

fn get_stats(m: &ShardMetrics) -> GetStats {
    let g = &m.get;
    GetStats {
        exists_count: g.exists.count(),
        exists_time_in_millis: millis(g.exists.sum()),
        missing_count: g.missing.count(),
        missing_time_in_millis: millis(g.missing.sum()),
        current: g.current.count(),
    }
}

fn merge_stats(m: &ShardMetrics, auto_throttle: bool) -> MergeStats {
    let g = &m.merges;
    let mut stats = MergeStats::default();
    stats.add_merges(
        g.total_merges.count(),
        g.total_merges.sum(),
        g.total_merges_num_docs.count(),
        g.total_merges_size_in_bytes.count(),
        g.current_merges.count(),
        g.current_merges_num_docs.count(),
        g.current_merges_size_in_bytes.count(),
        g.total_merge_stopped_time.count(),
        g.total_merge_throttled_time.count(),
        // ThreadPoolMergeScheduler's MergeTracking: unlimited without auto
        // throttle
        if auto_throttle { MERGE_IO_RATE_MB_PER_SEC } else { f64::INFINITY },
    );
    stats
}

fn refresh_stats(m: &ShardMetrics, listeners: i32) -> RefreshStats {
    RefreshStats {
        total: m.refresh.count(),
        total_time_in_millis: millis(m.refresh.sum()),
        external_total: m.external_refresh.count(),
        external_total_time_in_millis: millis(m.external_refresh.sum()),
        listeners,
    }
}

fn flush_stats(m: &ShardMetrics) -> FlushStats {
    let mut stats = FlushStats::default();
    stats.add_flushes(m.flush.count(), m.periodic_flush.count(), millis(m.flush.sum()), millis(m.flush_excluding_lock.sum()));
    stats
}

fn warmer_stats(m: &ShardMetrics) -> WarmerStats {
    WarmerStats { current: m.warmer_current.count(), total: m.warmer.count(), total_time_in_millis: millis(m.warmer.sum()) }
}

fn bulk_stats(m: &ShardMetrics) -> BulkStats {
    let b = &m.bulk;
    BulkStats {
        total_operations: b.shard_bulk.count(),
        total_time_in_millis: millis(b.shard_bulk.sum()),
        total_size_in_bytes: b.total_size_in_bytes.count(),
        avg_time_in_millis: millis(b.time_in_nanos.average() as i64),
        avg_size_in_bytes: b.size_in_bytes.average() as i64,
    }
}

/// FieldDataStats of a closed index's copy: a fresh ShardFieldData,
/// nothing loaded; the per-field map when fields were named.
fn closed_field_data_stats(flags: &CommonStatsFlags) -> FieldDataStats {
    FieldDataStats {
        fields: (!flags.field_data_fields.is_empty()).then(FieldMemoryStats::default),
        ..FieldDataStats::default()
    }
}

/// CompletionStatsCache.get: over the searcher's segments, the RAM each
/// completion field's suggester takes once loaded (summed by field in a
/// HashMap), then the fields matching the requested patterns (a HashMap
/// sized by their count; no map when none were named).
fn completion_stats(segments: &[SegmentHandle], flags: &CommonStatsFlags) -> Result<CompletionStats, EsException> {
    let mut size_in_bytes = 0i64;
    let mut fields: JavaHashMap<i64> = JavaHashMap::new();
    for seg in segments {
        for (name, meta) in seg.completion_fields().map_err(|e| EsException::internal(e.to_string()))? {
            let Some(_) = meta else {
                // CompletionTerms.suggester() without a stored suggester
                return Err(EsException::not_supported(format!(
                    "completion stats of field [{name}], which has no suggester in segment [{}], are not supported yet",
                    seg.seg_name
                )));
            };
            fields.merge(&name, SUGGESTER_RAM_BYTES_USED, i64::wrapping_add);
            size_in_bytes += SUGGESTER_RAM_BYTES_USED;
        }
    }
    let patterns = &flags.completion_data_fields;
    let fields = (!patterns.is_empty()).then(|| {
        let mut filtered: JavaHashMap<i64> = JavaHashMap::with_capacity(patterns.len());
        for (name, value) in fields.iter() {
            if simple_match_any(patterns, name) {
                filtered.merge(name, *value, i64::wrapping_add);
            }
        }
        FieldMemoryStats { stats: filtered }
    });
    Ok(CompletionStats { size_in_bytes, fields })
}

/// NRTSuggester.ramBytesUsed of a loaded suggester: its FST's
/// (FST.ramBytesUsed: the shallow size of an FST, 3 references, plus its
/// OffHeapFSTStore's, a reference and 2 longs, under a 64-bit JVM with
/// compressed oops), whatever the FST holds.
const SUGGESTER_RAM_BYTES_USED: i64 = 24 + 32;

/// The segments of a writer's view as a searcher opens them.
fn view_segments(index_dir: &Path, view: &View) -> Result<Vec<SegmentHandle>, EsException> {
    view.segments
        .iter()
        .map(|s| SegmentHandle::open(index_dir, &s.name, &s.id, s.del_gen, s.field_infos_gen))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| EsException::internal(e.to_string()))
}

// ------------------------------------------------------------ the shards

/// CommonStats.getShardLevelStats for a started copy. `refresh_listeners`
/// is the number of requests waiting for a refresh of the shard.
pub fn shard_level_stats(
    shard: &IndexShard,
    store_size: &StoreSizeCache,
    flags: &CommonStatsFlags,
    refresh_listeners: i32,
) -> Result<CommonStats, EsException> {
    let flags_shard = flags.filtered_to_shard_level();
    let engine = &shard.engine;
    let m = engine.metrics();
    let index_dir = engine.index_dir();
    let (internal, external) = engine.reader_views();
    let mut stats = CommonStats::new(&flags_shard);
    for flag in flags_shard.get_flags() {
        match flag {
            Flag::Docs => stats.docs = Some(docs_stats(index_dir, &internal.segment_figures)),
            Flag::Store => stats.store = Some(store_stats(store_size, index_dir)),
            Flag::Indexing => stats.indexing = Some(indexing_stats(m, engine)),
            Flag::Get => stats.get = Some(get_stats(m)),
            Flag::Search => stats.search = Some(search_stats(m, &flags.groups)),
            Flag::Merge => stats.merge = Some(merge_stats(m, engine.auto_throttle())),
            Flag::Refresh => stats.refresh = Some(refresh_stats(m, refresh_listeners)),
            Flag::Flush => stats.flush = Some(flush_stats(m)),
            Flag::Warmer => stats.warmer = Some(warmer_stats(m)),
            // no query cache: nothing cached, nothing looked up
            Flag::QueryCache => stats.query_cache = Some(QueryCacheStats::default()),
            Flag::FieldData => stats.field_data = Some(m.field_data.stats(&flags.field_data_fields)),
            // InternalEngine's CompletionStatsCache: acquireSearcher's
            // default (external) scope
            Flag::Completion => stats.completion = Some(completion_stats(&view_segments(index_dir, external)?, flags)?),
            Flag::Segments => {
                stats.segments = Some(segments_stats(index_dir, engine, internal, external, flags.include_segment_file_sizes))
            }
            Flag::Translog => stats.translog = Some(translog_stats(engine.translog_stats())?),
            Flag::RequestCache => stats.request_cache = Some(m.request_cache.stats()),
            // recoveries run inline when a copy is assigned: none current
            Flag::Recovery => stats.recovery_stats = Some(RecoveryStats::default()),
            Flag::Bulk => stats.bulk = Some(bulk_stats(m)),
            Flag::Shards => stats.shards = Some(ShardCountStats { total_count: 1 }),
            Flag::DenseVector => stats.dense_vector_stats = Some(dense_vector_stats(engine)?),
            Flag::SparseVector => stats.sparse_vector_stats = Some(sparse_vector_stats(engine)?),
            Flag::Mappings => {}
        }
    }
    Ok(stats)
}

fn started_primary(node_id: &str) -> ShardStatsRouting {
    ShardStatsRouting { state: "STARTED".to_string(), primary: true, current_node_id: Some(node_id.to_string()), relocating_node_id: None }
}

/// TransportIndicesStatsAction.shardOperation for a started copy.
pub fn shard_stats(
    shard: &IndexShard,
    store_size: &StoreSizeCache,
    flags: &CommonStatsFlags,
    refresh_listeners: i32,
) -> Result<ShardStats, EsException> {
    let common_stats = shard_level_stats(shard, store_size, flags, refresh_listeners)?;
    let engine = &shard.engine;
    let commit = read_latest_commit(engine.index_dir()).map_err(|e| EsException::internal(e.to_string()))?;
    let root = root_path(shard.path());
    Ok(ShardStats {
        shard_routing: started_primary(shard.node_id()),
        common_stats,
        commit_stats: Some(commit_stats(&commit)),
        seq_no_stats: Some(SeqNoStats {
            max_seq_no: engine.max_seq_no(),
            local_checkpoint: engine.local_checkpoint(),
            global_checkpoint: engine.global_checkpoint(),
        }),
        retention_lease_stats: Some(RetentionLeaseStats { retention_leases: shard.retention_leases().clone() }),
        data_path: root.clone(),
        state_path: root,
        is_custom_data_path: false,
        is_search_idle: shard.is_search_idle(),
        search_idle_time: shard.search_idle_time_millis(),
    })
}

/// The ShardStats of a copy of a closed index (a NoOpEngine): its docs and
/// unloaded segments as the engine read them from the last commit, the
/// translog as it was opened, no searchable segment and no activity.
pub fn closed_shard_stats(
    shard: &ClosedShard,
    store_size: &StoreSizeCache,
    flags: &CommonStatsFlags,
) -> Result<ShardStats, EsException> {
    let index_dir = shard.path().join(INDEX_DIR);
    let commit = read_latest_commit(&index_dir).map_err(|e| EsException::internal(e.to_string()))?;
    // ReadOnlyEngine.openDirectory: soft deletes applied, segments without
    // a live document dropped
    let readable: Vec<SegmentFigures> = commit.segments.iter().filter(|s| s.max_doc > s.deleted).cloned().collect();
    let flags_shard = flags.filtered_to_shard_level();
    let mut stats = CommonStats::new(&flags_shard);
    for flag in flags_shard.get_flags() {
        match flag {
            Flag::Docs => stats.docs = Some(docs_stats(&index_dir, &readable)),
            Flag::Store => stats.store = Some(store_stats(store_size, &index_dir)),
            Flag::FieldData => stats.field_data = Some(closed_field_data_stats(flags)),
            Flag::Completion => {
                let all = SegmentHandle::open_all(&index_dir).map_err(|e| EsException::internal(e.to_string()))?;
                let open: Vec<SegmentHandle> =
                    all.into_iter().filter(|h| readable.iter().any(|s| s.name == h.seg_name)).collect();
                stats.completion = Some(completion_stats(&open, flags)?)
            }
            Flag::Segments => {
                let mut segments = SegmentsStats::default();
                if flags.include_unloaded_segments {
                    let refs: Vec<&SegmentFigures> = readable.iter().collect();
                    fill_segment_stats(&index_dir, &refs, true, &mut segments);
                    if !flags.include_segment_file_sizes {
                        segments.clear_files();
                    }
                }
                stats.segments = Some(segments);
            }
            Flag::Translog => stats.translog = Some(translog_stats(shard.translog_stats())?),
            Flag::Shards => stats.shards = Some(ShardCountStats { total_count: 1 }),
            // the rest: the empty sections CommonStats starts with (a new
            // IndexShard's counters; NoOpEngine's merge stats are empty)
            _ => {}
        }
    }
    let lcp = shard.local_checkpoint();
    let root = root_path(shard.path());
    Ok(ShardStats {
        shard_routing: started_primary(shard.node_id()),
        common_stats: stats,
        commit_stats: Some(commit_stats(&commit)),
        seq_no_stats: Some(SeqNoStats { max_seq_no: lcp, local_checkpoint: lcp, global_checkpoint: lcp }),
        retention_lease_stats: Some(RetentionLeaseStats { retention_leases: shard.retention_leases().clone() }),
        data_path: root.clone(),
        state_path: root,
        is_custom_data_path: false,
        is_search_idle: false,
        search_idle_time: shard.search_idle_time_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_follow_the_last_dot() {
        assert_eq!(extension("_0.cfs"), Some("cfs"));
        assert_eq!(extension("_0_Lucene90_0.dvd"), Some("dvd"));
        assert_eq!(extension("_0_1.liv"), Some("liv"));
        assert_eq!(extension("write"), None);
    }

    #[test]
    fn the_root_path_is_three_levels_up() {
        let p = Path::new("data").join("indices").join("uuid").join("0");
        assert_eq!(root_path(&p), "data");
    }

    #[test]
    fn java_max_lets_nan_win() {
        assert!(java_max(f64::NAN, 1.0).is_nan());
        assert!(java_max(1.0, f64::NAN).is_nan());
        assert_eq!(java_max(1.0, 2.0), 2.0);
    }
}
