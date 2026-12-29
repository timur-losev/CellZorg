// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/cluster/node/stats/TransportNodesStatsAction.java (TYPE,
//     NodeStatsRequest)
//   action/admin/cluster/node/stats/NodesStatsRequestParameters.java
//     (StreamInput constructor)
//   action/admin/indices/stats/CommonStatsFlags.java (StreamInput
//     constructor, writeTo, Flag)
//   action/admin/cluster/node/stats/NodeStats.java (writeTo)
//   indices/NodeIndicesStats.java (writeTo)
//   action/admin/indices/stats/CommonStats.java (writeTo)
//   index/shard/DocsStats.java, index/store/StoreStats.java,
//   index/shard/IndexingStats.java, index/get/GetStats.java,
//   index/search/stats/SearchStats.java, index/merge/MergeStats.java,
//   index/refresh/RefreshStats.java, index/flush/FlushStats.java,
//   index/warmer/WarmerStats.java, index/cache/query/QueryCacheStats.java,
//   index/fielddata/FieldDataStats.java, common/FieldMemoryStats.java,
//   search/suggest/completion/CompletionStats.java,
//   index/engine/SegmentsStats.java, index/translog/TranslogStats.java,
//   index/cache/request/RequestCacheStats.java,
//   index/recovery/RecoveryStats.java, index/bulk/stats/BulkStats.java,
//   index/shard/ShardCountStats.java, index/mapper/NodeMappingStats.java,
//   index/shard/DenseVectorStats.java, index/shard/SparseVectorStats.java,
//   index/codec/vectors/diskbbq/SegmentCalibrationParameters.java,
//   index/codec/vectors/diskbbq/QuantEncoding.java (writeTo)
//   monitor/os/OsStats.java, monitor/process/ProcessStats.java,
//   monitor/fs/FsInfo.java, script/ScriptStats.java,
//   script/TimeSeries.java, threadpool/ThreadPoolStats.java,
//   indices/breaker/AllCircuitBreakerStats.java,
//   indices/breaker/CircuitBreakerStats.java (writeTo)
//   cluster/metadata/ProjectId.java (writeTo)
//
// The node level nodes stats request a node sends every node of the
// cluster, and this node's statistics in their wire form.

use std::collections::BTreeSet;

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::stats::{
    CommonStats, CommonStatsFlags, DenseVectorStats, FieldDataStats, FieldMemoryStats, Flag, SearchStats, SearchStatsTotals,
    SegmentCalibrationParameters, SegmentsStats,
};

use crate::discovery::DiscoveryNode;
use crate::version::TransportVersion;

/// TransportNodesStatsAction.TYPE, and its node level action
pub const ACTION_NAME: &str = "cluster:monitor/nodes/stats";
pub const NODE_ACTION_NAME: &str = "cluster:monitor/nodes/stats[n]";

fn supports(version: TransportVersion, name: &str) -> bool {
    version.supports(TransportVersion::from_name(name))
}

/// NodeStatsRequest: NodesStatsRequestParameters
#[derive(Debug, Clone, PartialEq)]
pub struct NodeStatsRequest {
    pub flags: CommonStatsFlags,
    pub metrics: Vec<&'static str>,
    pub include_shards_stats: bool,
}

/// CommonStatsFlags(StreamInput): a flag per bit of a long
fn read_flags(input: &mut StreamIn<'_>) -> Result<CommonStatsFlags> {
    let bits = input.read_long()?;
    let flags: BTreeSet<Flag> = Flag::ALL.iter().copied().filter(|f| bits & (1i64 << f.index()) != 0).collect();
    Ok(CommonStatsFlags {
        flags,
        groups: input.read_string_collection()?,
        field_data_fields: input.read_string_collection()?,
        completion_data_fields: input.read_string_collection()?,
        include_segment_file_sizes: input.read_bool()?,
        include_unloaded_segments: input.read_bool()?,
    })
}

fn write_flags(out: &mut StreamOut, flags: &CommonStatsFlags) {
    let bits = flags.flags.iter().fold(0i64, |b, f| b | (1i64 << f.index()));
    out.write_long(bits);
    out.write_string_collection(&flags.groups);
    out.write_string_collection(&flags.field_data_fields);
    out.write_string_collection(&flags.completion_data_fields);
    out.write_bool(flags.include_segment_file_sizes);
    out.write_bool(flags.include_unloaded_segments);
}

impl NodeStatsRequest {
    /// The parent task, then NodesStatsRequestParameters
    pub fn read(body: &[u8]) -> Result<NodeStatsRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        if !input.read_string()?.is_empty() {
            input.read_long()?;
        }
        let flags = read_flags(input)?;
        let metrics = crate::allocation_stats::read_metrics(input)?;
        let include_shards_stats = input.read_bool()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the node stats request has {} bytes left after its end", input.remaining())));
        }
        Ok(NodeStatsRequest { flags, metrics, include_shards_stats })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        write_flags(out, &self.flags);
        crate::allocation_stats::write_metrics(out, &self.metrics);
        out.write_bool(self.include_shards_stats);
    }
}

fn write_optional<T>(out: &mut StreamOut, value: Option<&T>, write: impl FnOnce(&mut StreamOut, &T)) {
    match value {
        Some(v) => {
            out.write_bool(true);
            write(out, v);
        }
        None => out.write_bool(false),
    }
}

fn write_field_memory(out: &mut StreamOut, fields: &FieldMemoryStats) {
    out.write_vint(fields.stats.len() as i32);
    for (field, bytes) in fields.stats.iter() {
        out.write_string(field);
        out.write_vlong(*bytes);
    }
}

fn write_search_totals(out: &mut StreamOut, t: &SearchStatsTotals, version: TransportVersion) {
    for v in [
        t.query_count,
        t.query_time_in_millis,
        t.query_current,
        t.fetch_count,
        t.fetch_time_in_millis,
        t.fetch_current,
        t.scroll_count,
        t.scroll_time_in_millis,
        t.scroll_current,
        t.suggest_count,
        t.suggest_time_in_millis,
        t.suggest_current,
        t.query_failure,
        t.fetch_failure,
    ] {
        out.write_vlong(v);
    }
    if supports(version, "search_load_per_index_stats") {
        out.write_double(t.recent_search_load);
    }
}

fn write_search(out: &mut StreamOut, s: &SearchStats, version: TransportVersion) {
    write_search_totals(out, &s.total, version);
    out.write_vlong(s.open_contexts);
    match s.group_stats.as_ref().filter(|g| !g.is_empty()) {
        Some(groups) => {
            out.write_bool(true);
            out.write_vint(groups.len() as i32);
            for (group, totals) in groups.iter() {
                out.write_string(group);
                write_search_totals(out, totals, version);
            }
        }
        None => out.write_bool(false),
    }
}

fn write_field_data(out: &mut StreamOut, f: &FieldDataStats) {
    out.write_vlong(f.memory_size);
    out.write_vlong(f.evictions);
    write_optional(out, f.fields.as_ref(), write_field_memory);
    out.write_vlong(f.global_ordinals_stats.build_time_millis);
    match &f.global_ordinals_stats.field_global_ordinals_stats {
        Some(shared) => {
            let fields = shared.snapshot();
            out.write_bool(true);
            out.write_vint(fields.len() as i32);
            for (field, s) in fields.iter() {
                out.write_string(field);
                out.write_vlong(s.total_building_time);
                out.write_vlong(s.value_count);
            }
        }
        None => out.write_bool(false),
    }
}

fn write_segments(out: &mut StreamOut, s: &SegmentsStats) {
    out.write_vlong(s.count);
    out.write_long(s.index_writer_memory_in_bytes);
    out.write_long(s.version_map_memory_in_bytes);
    out.write_long(s.bitset_memory_in_bytes);
    out.write_long(s.max_unsafe_auto_id_timestamp);
    // files.values(), in the map's order
    out.write_vint(s.files.len() as i32);
    for (_, f) in s.files.iter() {
        out.write_string(&f.ext);
        out.write_vlong(f.total);
        out.write_vlong(f.count);
        out.write_vlong(f.min);
        out.write_vlong(f.max);
    }
}

fn write_dense_vector(out: &mut StreamOut, d: &DenseVectorStats, version: TransportVersion) {
    out.write_vlong(d.value_count);
    if supports(version, "dense_vector_off_heap_stats") {
        write_optional(out, d.off_heap_stats.as_ref(), |out, fields| {
            out.write_vint(fields.len() as i32);
            for (field, by_ext) in fields {
                out.write_string(field);
                out.write_vint(by_ext.len() as i32);
                for (ext, bytes) in by_ext {
                    out.write_string(ext);
                    out.write_long(*bytes);
                }
            }
        });
    }
    if supports(version, "dense_vector_auto_calibration_stats") {
        write_optional(out, d.calibration_stats.as_ref(), |out, fields| {
            out.write_vint(fields.len() as i32);
            for (field, entries) in fields {
                out.write_string(field);
                out.write_vint(entries.len() as i32);
                for e in entries {
                    let SegmentCalibrationParameters::Osq { encoding, precondition, oversample } = &e.parameters;
                    // calibrated(): an oversample that is a number
                    let calibrated = !oversample.is_nan();
                    out.write_bool(calibrated);
                    if calibrated {
                        // Osq.writeTo: TYPE_OSQ, then writeEnum(encoding)
                        out.write_byte(0);
                        out.write_vint(encoding.map_or(0, |q| q as i32));
                        out.write_bool(*precondition);
                        out.write_float(*oversample);
                    }
                    out.write_vlong(e.number_of_vectors);
                    out.write_vlong(e.size_in_bytes);
                    out.write_vint(e.number_of_segments);
                }
            }
        });
    }
}

/// CommonStats.writeTo
pub fn write_common_stats(out: &mut StreamOut, s: &CommonStats, version: TransportVersion) {
    write_optional(out, s.docs.as_ref(), |out, d| {
        out.write_vlong(d.count);
        out.write_vlong(d.deleted);
        out.write_vlong(d.total_size_in_bytes);
    });
    write_optional(out, s.store.as_ref(), |out, st| {
        out.write_vlong(st.size_in_bytes);
        out.write_vlong(st.total_data_set_size_in_bytes);
        out.write_zlong(st.reserved_size_in_bytes);
    });
    write_optional(out, s.indexing.as_ref(), |out, i| {
        let t = &i.total;
        for v in [
            t.index_count,
            t.index_time_in_millis,
            t.index_current,
            t.index_failed_count,
            t.index_failed_due_to_version_conflict_count,
            t.delete_count,
            t.delete_time_in_millis,
            t.delete_current,
            t.noop_update_count,
        ] {
            out.write_vlong(v);
        }
        out.write_bool(t.is_throttled);
        out.write_long(t.throttle_time_in_millis);
        out.write_long(t.total_indexing_time_since_shard_started_in_nanos);
        out.write_long(t.total_active_time_in_nanos);
        if supports(version, "indexing_stats_includes_recent_write_load") {
            out.write_double(t.recent_indexing_load);
        }
        if supports(version, "index_stats_and_metadata_include_peak_write_load") {
            out.write_double(t.peak_indexing_load);
        }
        if supports(version, "write_load_includes_buffer_writes") {
            out.write_long(t.total_indexing_execution_time_since_shard_started_in_nanos);
        }
    });
    write_optional(out, s.get.as_ref(), |out, g| {
        for v in [g.exists_count, g.exists_time_in_millis, g.missing_count, g.missing_time_in_millis, g.current] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.search.as_ref(), |out, se| write_search(out, se, version));
    write_optional(out, s.merge.as_ref(), |out, m| {
        for v in [
            m.total,
            m.total_time_in_millis,
            m.total_num_docs,
            m.total_size_in_bytes,
            m.current,
            m.current_num_docs,
            m.current_size_in_bytes,
            m.total_stopped_time_in_millis,
            m.total_throttled_time_in_millis,
            m.total_bytes_per_sec_auto_throttle,
        ] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.refresh.as_ref(), |out, r| {
        for v in [r.total, r.total_time_in_millis, r.external_total, r.external_total_time_in_millis] {
            out.write_vlong(v);
        }
        out.write_vint(r.listeners);
    });
    write_optional(out, s.flush.as_ref(), |out, f| {
        for v in [f.total, f.total_time_in_millis, f.periodic, f.total_time_excluding_waiting_on_lock_in_millis] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.warmer.as_ref(), |out, w| {
        for v in [w.current, w.total, w.total_time_in_millis] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.query_cache.as_ref(), |out, q| {
        for v in [q.ram_bytes_used, q.hit_count, q.miss_count, q.cache_count, q.cache_size] {
            out.write_long(v);
        }
    });
    write_optional(out, s.field_data.as_ref(), write_field_data);
    write_optional(out, s.completion.as_ref(), |out, c| {
        out.write_vlong(c.size_in_bytes);
        write_optional(out, c.fields.as_ref(), write_field_memory);
    });
    write_optional(out, s.segments.as_ref(), write_segments);
    write_optional(out, s.translog.as_ref(), |out, t| {
        out.write_vint(t.number_of_operations);
        out.write_vlong(t.translog_size_in_bytes);
        out.write_vint(t.uncommitted_operations);
        out.write_vlong(t.uncommitted_size_in_bytes);
        out.write_vlong(t.earliest_last_modified_age);
    });
    write_optional(out, s.request_cache.as_ref(), |out, r| {
        for v in [r.memory_size, r.evictions, r.hit_count, r.miss_count] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.recovery_stats.as_ref(), |out, r| {
        if supports(version, "recovery_source_queued_stats") {
            out.write_vint(r.current_as_source);
            out.write_vint(r.current_as_source_queued);
        } else {
            out.write_vint(r.current_as_source + r.current_as_source_queued);
        }
        if supports(version, "recovery_store_and_target_queued_stats") {
            out.write_vint(r.current_as_target);
            out.write_vint(r.current_as_target_queued);
            out.write_vint(r.current_from_store);
            out.write_vint(r.current_from_store_queued);
        } else {
            out.write_vint(r.current_as_target + r.current_as_target_queued);
        }
        out.write_long(r.throttle_time_in_nanos);
    });
    write_optional(out, s.bulk.as_ref(), |out, b| {
        for v in [b.total_operations, b.total_time_in_millis, b.total_size_in_bytes, b.avg_time_in_millis, b.avg_size_in_bytes] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.shards.as_ref(), |out, sh| out.write_vlong(sh.total_count));
    write_optional(out, s.node_mappings.as_ref(), |out, m| {
        for v in [m.total_count, m.total_estimated_overhead, m.total_segments, m.total_segment_fields] {
            out.write_vlong(v);
        }
    });
    write_optional(out, s.dense_vector_stats.as_ref(), |out, d| write_dense_vector(out, d, version));
    write_optional(out, s.sparse_vector_stats.as_ref(), |out, sv| out.write_vlong(sv.value_count));
}

/// OsStats, without a cgroup
#[derive(Debug, Clone, PartialEq)]
pub struct OsStats {
    pub timestamp: i64,
    pub cpu_percent: i16,
    pub load_average: Option<[f64; 3]>,
    pub available_processors: i32,
    pub mem_total: i64,
    pub mem_adjusted_total: i64,
    pub mem_free: i64,
    pub swap_total: i64,
    pub swap_free: i64,
}

/// ProcessStats
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessStats {
    pub timestamp: i64,
    pub open_file_descriptors: i64,
    pub max_file_descriptors: i64,
    pub cpu_percent: i16,
    pub cpu_total_millis: i64,
    pub total_virtual: i64,
}

/// FsInfo.Path
#[derive(Debug, Clone, PartialEq)]
pub struct FsPath {
    pub path: Option<String>,
    pub mount: Option<String>,
    pub fs_type: Option<String>,
    pub total: i64,
    pub free: i64,
    pub available: i64,
}

/// FsInfo, without IO statistics
#[derive(Debug, Clone, PartialEq)]
pub struct FsStats {
    pub timestamp: i64,
    pub paths: Vec<FsPath>,
}

/// ThreadPoolStats.Stats
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadPoolStats {
    pub name: String,
    pub threads: i32,
    pub queue: i32,
    pub active: i32,
    pub rejected: i64,
    pub largest: i32,
    pub completed: i64,
}

/// CircuitBreakerStats
#[derive(Debug, Clone, PartialEq)]
pub struct BreakerStats {
    pub name: String,
    pub limit: i64,
    pub estimated: i64,
    pub overhead: f64,
    pub tripped: i64,
}

/// NodeIndicesStats: the node's totals and the index level statistics.
/// The statistics by shard go out empty: a request including them is
/// refused before (the shard statistics' wire form is not written here
/// yet).
pub struct IndicesStats<'a> {
    pub stats: &'a CommonStats,
    /// (name, uuid, statistics)
    pub by_index: &'a [(String, String, CommonStats)],
    /// every index with a copy here (name, uuid), all of the default
    /// project
    pub indices: &'a [(String, String)],
}

/// NodeStats, the sections not asked for None. The JVM, transport, HTTP,
/// discovery, ingest, adaptive selection, indexing pressure, repositories
/// and allocation sections are not sent.
pub struct NodeStats<'a> {
    pub node: &'a DiscoveryNode,
    pub timestamp: i64,
    pub indices: Option<IndicesStats<'a>>,
    pub os: Option<OsStats>,
    pub process: Option<ProcessStats>,
    pub thread_pool: Option<Vec<ThreadPoolStats>>,
    pub fs: Option<FsStats>,
    pub breakers: Option<Vec<BreakerStats>>,
    /// ScriptStats: this node compiles no script, all zero
    pub script: bool,
}

impl NodeStats<'_> {
    /// NodeStats.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.node.write_to(out);
        out.write_vlong(self.timestamp);
        write_optional(out, self.indices.as_ref(), |out, i| {
            write_common_stats(out, i.stats, version);
            // statsByShard
            out.write_vint(0);
            out.write_vint(i.by_index.len() as i32);
            for (name, uuid, stats) in i.by_index {
                out.write_string(name);
                out.write_string(uuid);
                write_common_stats(out, stats, version);
            }
            if supports(version, "nodes_stats_supports_multi_project") {
                out.write_vint(i.indices.len() as i32);
                for (name, uuid) in i.indices {
                    out.write_string(name);
                    out.write_string(uuid);
                    out.write_string("default");
                }
            }
        });
        write_optional(out, self.os.as_ref(), |out, os| {
            out.write_vlong(os.timestamp);
            out.write_short(os.cpu_percent);
            match &os.load_average {
                Some(load) => {
                    out.write_bool(true);
                    out.write_vint(3);
                    for v in load {
                        out.write_double(*v);
                    }
                }
                None => out.write_bool(false),
            }
            if supports(version, "available_processors_in_os_stats") {
                out.write_int(os.available_processors);
            }
            out.write_long(os.mem_total);
            out.write_long(os.mem_adjusted_total);
            out.write_long(os.mem_free);
            out.write_long(os.swap_total);
            out.write_long(os.swap_free);
            // no cgroup
            out.write_bool(false);
        });
        write_optional(out, self.process.as_ref(), |out, p| {
            out.write_vlong(p.timestamp);
            out.write_long(p.open_file_descriptors);
            out.write_long(p.max_file_descriptors);
            out.write_bool(true);
            out.write_short(p.cpu_percent);
            out.write_long(p.cpu_total_millis);
            out.write_bool(true);
            out.write_long(p.total_virtual);
        });
        // JvmStats
        out.write_bool(false);
        write_optional(out, self.thread_pool.as_ref(), |out, pools| {
            out.write_vint(pools.len() as i32);
            for p in pools {
                out.write_string(&p.name);
                out.write_int(p.threads);
                out.write_int(p.queue);
                out.write_int(p.active);
                out.write_long(p.rejected);
                out.write_int(p.largest);
                out.write_long(p.completed);
            }
        });
        write_optional(out, self.fs.as_ref(), |out, fs| {
            out.write_vlong(fs.timestamp);
            // no IO statistics
            out.write_bool(false);
            out.write_vint(fs.paths.len() as i32);
            for p in &fs.paths {
                out.write_optional_string(p.path.as_deref());
                out.write_optional_string(p.mount.as_deref());
                out.write_optional_string(p.fs_type.as_deref());
                out.write_long(p.total);
                out.write_long(p.free);
                out.write_long(p.available);
            }
        });
        // TransportStats, HttpStats
        out.write_bool(false);
        out.write_bool(false);
        write_optional(out, self.breakers.as_ref(), |out, breakers| {
            out.write_vint(breakers.len() as i32);
            for b in breakers {
                out.write_long(b.limit);
                out.write_long(b.estimated);
                out.write_double(b.overhead);
                out.write_long(b.tripped);
                out.write_string(&b.name);
            }
        });
        if self.script {
            out.write_bool(true);
            // the compilations and cache evictions histories (TimeSeries:
            // five, fifteen minutes, a day, the total), the compilation
            // limit triggered, no context
            for _ in 0..8 {
                out.write_vlong(0);
            }
            out.write_vlong(0);
            out.write_vint(0);
        } else {
            out.write_bool(false);
        }
        // DiscoveryStats, IngestStats, AdaptiveSelectionStats,
        // IndexingPressureStats, RepositoriesStats, NodeAllocationStats
        for _ in 0..6 {
            out.write_bool(false);
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_node_stats_request_reads_back() {
        let request = NodeStatsRequest {
            flags: CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Store, Flag::RequestCache, Flag::SparseVector]),
            metrics: vec!["os", "fs", "script"],
            include_shards_stats: false,
        };
        let mut out = StreamOut::new();
        request.write(&mut out);
        let bytes = out.into_bytes();
        let read = NodeStatsRequest::read(&bytes).unwrap();
        assert_eq!(read, request);
        // RequestCache is bit 15 (14 was Suggest's)
        assert_eq!(bytes[1..9], (1i64 << 9 | 1 | 1 << 15 | 1 << 21).to_be_bytes());
    }

    #[test]
    fn empty_common_stats_are_all_absent() {
        let mut out = StreamOut::new();
        write_common_stats(&mut out, &CommonStats::default(), TransportVersion::current());
        assert_eq!(out.into_bytes(), vec![0u8; 21]);
    }
}
