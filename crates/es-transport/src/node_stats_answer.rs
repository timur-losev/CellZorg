// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/), the StreamInput
// constructors and writeTo of:
//   action/admin/cluster/node/stats/NodeStats.java
//   indices/NodeIndicesStats.java, action/admin/indices/stats/CommonStats.java
//   action/admin/indices/stats/IndexShardStats.java, action/admin/indices/stats/ShardStats.java,
//   index/shard/ShardId.java, cluster/routing/ShardRouting.java (ShardRouting(StreamInput), writeTo),
//   index/engine/CommitStats.java, index/seqno/SeqNoStats.java, index/seqno/RetentionLeaseStats.java,
//   index/seqno/RetentionLeases.java, index/seqno/RetentionLease.java
//   and the sections of CommonStats (as node_stats.rs lists them;
//   common/FieldMemoryStats.java, index/search/stats/SearchStats.java,
//   index/engine/SegmentsStats.java, index/fielddata/FieldDataStats.java,
//   index/shard/DenseVectorStats.java: readMap into a HashMap sized for
//   the entries)
//   monitor/os/OsStats.java (Cpu, Mem, Swap, Cgroup, CpuStat),
//   monitor/process/ProcessStats.java, monitor/jvm/JvmStats.java (Mem,
//   MemoryPool, Threads, GarbageCollectors, BufferPool, Classes),
//   threadpool/ThreadPoolStats.java, monitor/fs/FsInfo.java (Path,
//   IoStats, DeviceStats), transport/TransportStats.java,
//   transport/TransportActionStats.java, http/HttpStats.java (ClientStats),
//   http/HttpRouteStats.java, indices/breaker/AllCircuitBreakerStats.java,
//   indices/breaker/CircuitBreakerStats.java, script/ScriptStats.java,
//   script/ScriptContextStats.java, script/TimeSeries.java,
//   discovery/DiscoveryStats.java,
//   cluster/coordination/PendingClusterStateStats.java,
//   cluster/coordination/PublishClusterStateStats.java,
//   cluster/coordination/ClusterStateSerializationStats.java,
//   cluster/service/ClusterStateUpdateStats.java,
//   cluster/service/ClusterApplierRecordingService.java (Stats, Recording),
//   ingest/IngestStats.java (read, writeTo, the pipelines' order),
//   node/AdaptiveSelectionStats.java,
//   node/ResponseCollectorService.java (ComputedNodeStats),
//   index/stats/IndexingPressureStats.java,
//   repositories/RepositoriesStats.java (SnapshotStats),
//   cluster/routing/allocation/NodeAllocationStats.java
//
// A node's statistics as the node level nodes stats action answers them:
// every section, read off the wire and written back the same way.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::indexing_pressure::IndexingPressureStats;
use es_index::stats::{
    BulkStats, CommonStats, CompletionStats, DenseVectorStats, DenseVectorStatsAutoCalibrationEntry, DocsStats,
    FieldDataStats, FieldDataStatsGlobalOrdinalFieldStats, FieldDataStatsGlobalOrdinalsStats, FieldMemoryStats, FlushStats,
    GetStats, IndexingStats, IndexingStatsTotals, JavaHashMap, MergeStats, NodeMappingStats, QuantEncoding, QueryCacheStats,
    RecoveryStats, RefreshStats, RequestCacheStats, SearchStats, SeqNoStats, SearchStatsTotals, SegmentCalibrationParameters,
    SegmentsStats, SegmentsStatsFileStats, SharedFieldOrdinalStats, ShardCountStats, SparseVectorStats, StoreStats,
    TranslogStats, WarmerStats,
};

use crate::discovery::DiscoveryNode;
use crate::node_stats::{write_common_stats, BreakerStats, FsPath, ThreadPoolStats};
use crate::routing_table::{Index, ShardRouting};
use es_codec::state_format::{RetentionLease, RetentionLeases};
use crate::stats::{ActionStats, SizeStats, TransportStats, SIZE_BUCKETS, TIME_BUCKETS};
use crate::version::TransportVersion;

fn supports(version: TransportVersion, name: &str) -> bool {
    version.supports(TransportVersion::from_name(name))
}

fn err<T>(message: String) -> Result<T> {
    Err(StreamError(message))
}

fn read_optional<T>(input: &mut StreamIn<'_>, read: impl FnOnce(&mut StreamIn<'_>) -> Result<T>) -> Result<Option<T>> {
    if input.read_bool()? {
        Ok(Some(read(input)?))
    } else {
        Ok(None)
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

fn read_list<T>(input: &mut StreamIn<'_>, mut read: impl FnMut(&mut StreamIn<'_>) -> Result<T>) -> Result<Vec<T>> {
    let n = input.read_count()?;
    let mut items = Vec::with_capacity(n.min(1 << 16));
    for _ in 0..n {
        items.push(read(input)?);
    }
    Ok(items)
}

fn write_list<T>(out: &mut StreamOut, items: &[T], mut write: impl FnMut(&mut StreamOut, &T)) {
    out.write_vint(items.len() as i32);
    for item in items {
        write(out, item);
    }
}

/// StreamInput.readVLongArray
fn read_vlong_array(input: &mut StreamIn<'_>) -> Result<Vec<i64>> {
    read_list(input, |i| i.read_vlong())
}

fn write_vlong_array(out: &mut StreamOut, values: &[i64]) {
    write_list(out, values, |out, v| out.write_vlong(*v));
}

/// A histogram of a known bucket count
fn read_buckets<const N: usize>(input: &mut StreamIn<'_>, what: &str) -> Result<[i64; N]> {
    let values = read_vlong_array(input)?;
    values.try_into().or_else(|v: Vec<i64>| err(format!("the {what} histogram has {} buckets, not {N}", v.len())))
}

// ---- CommonStats

fn read_field_memory(input: &mut StreamIn<'_>) -> Result<FieldMemoryStats> {
    let n = input.read_count()?;
    let mut stats = JavaHashMap::with_expected_size(n);
    for _ in 0..n {
        let field = input.read_string()?;
        stats.put(&field, input.read_vlong()?);
    }
    Ok(FieldMemoryStats { stats })
}

fn read_search_totals(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchStatsTotals> {
    let mut v = [0i64; 14];
    for x in v.iter_mut() {
        *x = input.read_vlong()?;
    }
    let recent_search_load = if supports(version, "search_load_per_index_stats") { input.read_double()? } else { 0.0 };
    Ok(SearchStatsTotals {
        query_count: v[0],
        query_time_in_millis: v[1],
        query_current: v[2],
        fetch_count: v[3],
        fetch_time_in_millis: v[4],
        fetch_current: v[5],
        scroll_count: v[6],
        scroll_time_in_millis: v[7],
        scroll_current: v[8],
        suggest_count: v[9],
        suggest_time_in_millis: v[10],
        suggest_current: v[11],
        query_failure: v[12],
        fetch_failure: v[13],
        recent_search_load,
    })
}

fn read_search(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchStats> {
    let total = read_search_totals(input, version)?;
    let open_contexts = input.read_vlong()?;
    let group_stats = read_optional(input, |i| {
        let n = i.read_count()?;
        let mut groups = JavaHashMap::with_expected_size(n);
        for _ in 0..n {
            let group = i.read_string()?;
            groups.put(&group, read_search_totals(i, version)?);
        }
        Ok(groups)
    })?;
    Ok(SearchStats { total, open_contexts, group_stats })
}

fn read_field_data(input: &mut StreamIn<'_>) -> Result<FieldDataStats> {
    let memory_size = input.read_vlong()?;
    let evictions = input.read_vlong()?;
    let fields = read_optional(input, read_field_memory)?;
    let build_time_millis = input.read_vlong()?;
    let field_global_ordinals_stats = read_optional(input, |i| {
        let n = i.read_count()?;
        let mut fields = JavaHashMap::with_expected_size(n);
        for _ in 0..n {
            let field = i.read_string()?;
            let total_building_time = i.read_vlong()?;
            let value_count = i.read_vlong()?;
            fields.put(&field, FieldDataStatsGlobalOrdinalFieldStats { total_building_time, value_count });
        }
        Ok(SharedFieldOrdinalStats::new(fields))
    })?;
    Ok(FieldDataStats {
        memory_size,
        evictions,
        fields,
        global_ordinals_stats: FieldDataStatsGlobalOrdinalsStats { build_time_millis, field_global_ordinals_stats },
    })
}

fn read_segments(input: &mut StreamIn<'_>) -> Result<SegmentsStats> {
    let count = input.read_vlong()?;
    let index_writer_memory_in_bytes = input.read_long()?;
    let version_map_memory_in_bytes = input.read_long()?;
    let bitset_memory_in_bytes = input.read_long()?;
    let max_unsafe_auto_id_timestamp = input.read_long()?;
    // readMapValues: keyed by extension, sized for the entries
    let n = input.read_count()?;
    let mut files = JavaHashMap::with_expected_size(n);
    for _ in 0..n {
        let ext = input.read_string()?;
        let f = SegmentsStatsFileStats {
            total: input.read_vlong()?,
            count: input.read_vlong()?,
            min: input.read_vlong()?,
            max: input.read_vlong()?,
            ext: ext.clone(),
        };
        files.put(&ext, f);
    }
    Ok(SegmentsStats {
        count,
        index_writer_memory_in_bytes,
        version_map_memory_in_bytes,
        max_unsafe_auto_id_timestamp,
        bitset_memory_in_bytes,
        files,
    })
}

/// QuantEncoding by its ordinal
fn quant_encoding(ordinal: i32) -> Result<QuantEncoding> {
    Ok(match ordinal {
        0 => QuantEncoding::OneBit4BitQuery,
        1 => QuantEncoding::TwoBit4BitQuery,
        2 => QuantEncoding::FourBitSymmetric,
        3 => QuantEncoding::SevenBitSymmetric,
        4 => QuantEncoding::OneBit1BitQuery,
        other => return err(format!("unknown quantization encoding ordinal [{other}]")),
    })
}

fn read_dense_vector(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<DenseVectorStats> {
    let value_count = input.read_vlong()?;
    let off_heap_stats = if supports(version, "dense_vector_off_heap_stats") {
        read_optional(input, |i| {
            let n = i.read_count()?;
            let mut fields = std::collections::BTreeMap::new();
            for _ in 0..n {
                let field = i.read_string()?;
                let m = i.read_count()?;
                let mut by_ext = std::collections::BTreeMap::new();
                for _ in 0..m {
                    let ext = i.read_string()?;
                    by_ext.insert(ext, i.read_long()?);
                }
                fields.insert(field, by_ext);
            }
            Ok(fields)
        })?
    } else {
        None
    };
    let calibration_stats = if supports(version, "dense_vector_auto_calibration_stats") {
        read_optional(input, |i| {
            let n = i.read_count()?;
            let mut fields = std::collections::BTreeMap::new();
            for _ in 0..n {
                let field = i.read_string()?;
                let entries = read_list(i, |i| {
                    let parameters = if i.read_bool()? {
                        let kind = i.read_byte()?;
                        if kind != 0 {
                            return err(format!("unknown calibration parameters type [{kind}]"));
                        }
                        let encoding = Some(quant_encoding(i.read_vint()?)?);
                        let precondition = i.read_bool()?;
                        let oversample = i.read_float()?;
                        SegmentCalibrationParameters::Osq { encoding, precondition, oversample }
                    } else {
                        SegmentCalibrationParameters::default()
                    };
                    Ok(DenseVectorStatsAutoCalibrationEntry {
                        parameters,
                        number_of_vectors: i.read_vlong()?,
                        size_in_bytes: i.read_vlong()?,
                        number_of_segments: i.read_vint()?,
                    })
                })?;
                fields.insert(field, entries);
            }
            Ok(fields)
        })?
    } else {
        None
    };
    Ok(DenseVectorStats { value_count, off_heap_stats, calibration_stats })
}

/// CommonStats(StreamInput)
pub fn read_common_stats(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<CommonStats> {
    let docs = read_optional(input, |i| {
        Ok(DocsStats { count: i.read_vlong()?, deleted: i.read_vlong()?, total_size_in_bytes: i.read_vlong()? })
    })?;
    let store = read_optional(input, |i| {
        Ok(StoreStats {
            size_in_bytes: i.read_vlong()?,
            total_data_set_size_in_bytes: i.read_vlong()?,
            reserved_size_in_bytes: i.read_zlong()?,
        })
    })?;
    let indexing = read_optional(input, |i| {
        let mut v = [0i64; 9];
        for x in v.iter_mut() {
            *x = i.read_vlong()?;
        }
        let is_throttled = i.read_bool()?;
        let throttle_time_in_millis = i.read_long()?;
        let total_indexing_time_since_shard_started_in_nanos = i.read_long()?;
        let total_active_time_in_nanos = i.read_long()?;
        let recent_indexing_load =
            if supports(version, "indexing_stats_includes_recent_write_load") { i.read_double()? } else { 0.0 };
        let peak_indexing_load =
            if supports(version, "index_stats_and_metadata_include_peak_write_load") { i.read_double()? } else { 0.0 };
        let total_indexing_execution_time_since_shard_started_in_nanos =
            if supports(version, "write_load_includes_buffer_writes") { i.read_long()? } else { 0 };
        Ok(IndexingStats {
            total: IndexingStatsTotals {
                index_count: v[0],
                index_time_in_millis: v[1],
                index_current: v[2],
                index_failed_count: v[3],
                index_failed_due_to_version_conflict_count: v[4],
                delete_count: v[5],
                delete_time_in_millis: v[6],
                delete_current: v[7],
                noop_update_count: v[8],
                throttle_time_in_millis,
                is_throttled,
                total_indexing_time_since_shard_started_in_nanos,
                total_indexing_execution_time_since_shard_started_in_nanos,
                total_active_time_in_nanos,
                recent_indexing_load,
                peak_indexing_load,
            },
        })
    })?;
    let get = read_optional(input, |i| {
        Ok(GetStats {
            exists_count: i.read_vlong()?,
            exists_time_in_millis: i.read_vlong()?,
            missing_count: i.read_vlong()?,
            missing_time_in_millis: i.read_vlong()?,
            current: i.read_vlong()?,
        })
    })?;
    let search = read_optional(input, |i| read_search(i, version))?;
    let merge = read_optional(input, |i| {
        Ok(MergeStats {
            total: i.read_vlong()?,
            total_time_in_millis: i.read_vlong()?,
            total_num_docs: i.read_vlong()?,
            total_size_in_bytes: i.read_vlong()?,
            current: i.read_vlong()?,
            current_num_docs: i.read_vlong()?,
            current_size_in_bytes: i.read_vlong()?,
            total_stopped_time_in_millis: i.read_vlong()?,
            total_throttled_time_in_millis: i.read_vlong()?,
            total_bytes_per_sec_auto_throttle: i.read_vlong()?,
        })
    })?;
    let refresh = read_optional(input, |i| {
        Ok(RefreshStats {
            total: i.read_vlong()?,
            total_time_in_millis: i.read_vlong()?,
            external_total: i.read_vlong()?,
            external_total_time_in_millis: i.read_vlong()?,
            listeners: i.read_vint()?,
        })
    })?;
    let flush = read_optional(input, |i| {
        Ok(FlushStats {
            total: i.read_vlong()?,
            total_time_in_millis: i.read_vlong()?,
            periodic: i.read_vlong()?,
            total_time_excluding_waiting_on_lock_in_millis: i.read_vlong()?,
        })
    })?;
    let warmer = read_optional(input, |i| {
        Ok(WarmerStats { current: i.read_vlong()?, total: i.read_vlong()?, total_time_in_millis: i.read_vlong()? })
    })?;
    let query_cache = read_optional(input, |i| {
        Ok(QueryCacheStats {
            ram_bytes_used: i.read_long()?,
            hit_count: i.read_long()?,
            miss_count: i.read_long()?,
            cache_count: i.read_long()?,
            cache_size: i.read_long()?,
        })
    })?;
    let field_data = read_optional(input, read_field_data)?;
    let completion = read_optional(input, |i| {
        Ok(CompletionStats { size_in_bytes: i.read_vlong()?, fields: read_optional(i, read_field_memory)? })
    })?;
    let segments = read_optional(input, read_segments)?;
    let translog = read_optional(input, |i| {
        Ok(TranslogStats {
            number_of_operations: i.read_vint()?,
            translog_size_in_bytes: i.read_vlong()?,
            uncommitted_operations: i.read_vint()?,
            uncommitted_size_in_bytes: i.read_vlong()?,
            earliest_last_modified_age: i.read_vlong()?,
        })
    })?;
    let request_cache = read_optional(input, |i| {
        Ok(RequestCacheStats {
            memory_size: i.read_vlong()?,
            evictions: i.read_vlong()?,
            hit_count: i.read_vlong()?,
            miss_count: i.read_vlong()?,
        })
    })?;
    let recovery_stats = read_optional(input, |i| {
        let mut r = RecoveryStats::default();
        if supports(version, "recovery_source_queued_stats") {
            r.current_as_source = i.read_vint()?;
            r.current_as_source_queued = i.read_vint()?;
        } else {
            r.current_as_source = i.read_vint()?;
        }
        if supports(version, "recovery_store_and_target_queued_stats") {
            r.current_as_target = i.read_vint()?;
            r.current_as_target_queued = i.read_vint()?;
            r.current_from_store = i.read_vint()?;
            r.current_from_store_queued = i.read_vint()?;
        } else {
            r.current_as_target = i.read_vint()?;
        }
        r.throttle_time_in_nanos = i.read_long()?;
        Ok(r)
    })?;
    let bulk = read_optional(input, |i| {
        Ok(BulkStats {
            total_operations: i.read_vlong()?,
            total_time_in_millis: i.read_vlong()?,
            total_size_in_bytes: i.read_vlong()?,
            avg_time_in_millis: i.read_vlong()?,
            avg_size_in_bytes: i.read_vlong()?,
        })
    })?;
    let shards = read_optional(input, |i| Ok(ShardCountStats { total_count: i.read_vlong()? }))?;
    let node_mappings = read_optional(input, |i| {
        Ok(NodeMappingStats {
            total_count: i.read_vlong()?,
            total_estimated_overhead: i.read_vlong()?,
            total_segments: i.read_vlong()?,
            total_segment_fields: i.read_vlong()?,
        })
    })?;
    let dense_vector_stats = read_optional(input, |i| read_dense_vector(i, version))?;
    let sparse_vector_stats = read_optional(input, |i| Ok(SparseVectorStats { value_count: i.read_vlong()? }))?;
    Ok(CommonStats {
        docs,
        store,
        indexing,
        get,
        search,
        merge,
        refresh,
        flush,
        warmer,
        query_cache,
        field_data,
        completion,
        segments,
        translog,
        request_cache,
        recovery_stats,
        bulk,
        shards,
        node_mappings,
        dense_vector_stats,
        sparse_vector_stats,
    })
}

// ---- the node's sections

/// ShardStats: a shard copy's routing and statistics
#[derive(Debug, Clone, PartialEq)]
pub struct WireShardStats {
    /// the routing's ShardId
    pub routing_shard: (Index, i32),
    pub routing: ShardRouting,
    pub stats: CommonStats,
    /// CommitStats, its user data in the order read
    pub commit: Option<WireCommitStats>,
    pub state_path: String,
    /// the data path when it differs from the state path
    pub data_path: Option<String>,
    pub custom_data_path: bool,
    pub seq_no: Option<SeqNoStats>,
    pub retention_leases: Option<RetentionLeases>,
    pub search_idle: bool,
    pub search_idle_time: i64,
}

/// CommitStats as the wire carries it: the id may be absent
#[derive(Debug, Clone, PartialEq)]
pub struct WireCommitStats {
    pub user_data: Vec<(String, String)>,
    pub generation: i64,
    pub id: Option<String>,
    pub num_docs: i32,
    pub num_leaves: i32,
}

/// IndexShardStats: the copies of one shard on the node
#[derive(Debug, Clone, PartialEq)]
pub struct IndexShardStats {
    pub index: Index,
    pub shard: i32,
    pub copies: Vec<WireShardStats>,
}

/// NodeIndicesStats: the node's totals, by shard, by index and the
/// indices' projects.
#[derive(Debug, Clone, PartialEq)]
pub struct IndicesSection {
    pub stats: CommonStats,
    /// statsByShard, in the order read
    pub by_shard: Vec<(Index, Vec<IndexShardStats>)>,
    /// in the order read
    pub by_index: Vec<(Index, CommonStats)>,
    /// each index's project, in the order read
    pub projects: Vec<(Index, String)>,
}

/// OsStats.Cgroup.CpuStat: BigIntegers, as their decimal strings
#[derive(Debug, Clone, PartialEq)]
pub struct CgroupCpuStat {
    pub number_of_elapsed_periods: String,
    pub number_of_times_throttled: String,
    pub time_throttled_nanos: String,
}

/// OsStats.Cgroup
#[derive(Debug, Clone, PartialEq)]
pub struct Cgroup {
    pub cpuacct_control_group: String,
    pub cpuacct_usage_nanos: String,
    pub cpu_control_group: String,
    pub cpu_cfs_period_micros: i64,
    pub cpu_cfs_quota_micros: i64,
    pub cpu_stat: CgroupCpuStat,
    pub memory_control_group: Option<String>,
    pub memory_limit_in_bytes: Option<String>,
    pub memory_usage_in_bytes: Option<String>,
}

/// OsStats
#[derive(Debug, Clone, PartialEq)]
pub struct OsSection {
    pub timestamp: i64,
    pub cpu_percent: i16,
    pub load_average: Option<Vec<f64>>,
    pub available_processors: i32,
    pub mem_total: i64,
    pub mem_adjusted_total: i64,
    pub mem_free: i64,
    pub swap_total: i64,
    pub swap_free: i64,
    pub cgroup: Option<Cgroup>,
}

/// ProcessStats
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessSection {
    pub timestamp: i64,
    pub open_file_descriptors: i64,
    pub max_file_descriptors: i64,
    /// percent, total millis
    pub cpu: Option<(i16, i64)>,
    pub total_virtual: Option<i64>,
}

/// JvmStats.MemoryPool
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryPool {
    pub name: String,
    pub used: i64,
    pub max: i64,
    pub peak_used: i64,
    pub peak_max: i64,
}

/// JvmStats.GarbageCollector
#[derive(Debug, Clone, PartialEq)]
pub struct GarbageCollector {
    pub name: String,
    pub collection_count: i64,
    pub collection_time_millis: i64,
}

/// JvmStats.BufferPool
#[derive(Debug, Clone, PartialEq)]
pub struct BufferPool {
    pub name: String,
    pub count: i64,
    pub total_capacity: i64,
    pub used: i64,
}

/// JvmStats
#[derive(Debug, Clone, PartialEq)]
pub struct JvmSection {
    pub timestamp: i64,
    pub uptime_millis: i64,
    pub heap_committed: i64,
    pub heap_used: i64,
    pub non_heap_committed: i64,
    pub non_heap_used: i64,
    pub heap_max: i64,
    pub pools: Vec<MemoryPool>,
    pub threads: i32,
    pub peak_threads: i32,
    pub collectors: Vec<GarbageCollector>,
    pub buffer_pools: Vec<BufferPool>,
    pub loaded_classes: i64,
    pub total_loaded_classes: i64,
    pub unloaded_classes: i64,
}

impl JvmSection {
    /// JvmStats.Mem.getHeapUsedPercent: -1 without a maximum
    pub fn heap_used_percent(&self) -> i16 {
        if self.heap_max == 0 {
            -1
        } else {
            (self.heap_used * 100 / self.heap_max) as i16
        }
    }
}

/// FsInfo.DeviceStats
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceStats {
    pub major_device_number: i32,
    pub minor_device_number: i32,
    pub device_name: String,
    /// current and previous reads completed, writes completed, sectors
    /// read, sectors written, IO time
    pub counters: [i64; 10],
}

/// FsInfo.IoStats
#[derive(Debug, Clone, PartialEq)]
pub struct IoStats {
    pub devices: Vec<DeviceStats>,
    pub total_operations: i64,
    pub total_read_operations: i64,
    pub total_write_operations: i64,
    pub total_read_kilobytes: i64,
    pub total_write_kilobytes: i64,
    pub total_io_time_millis: i64,
}

/// FsInfo
#[derive(Debug, Clone, PartialEq)]
pub struct FsSection {
    pub timestamp: i64,
    pub io_stats: Option<IoStats>,
    pub paths: Vec<FsPath>,
}

/// HttpStats.ClientStats
#[derive(Debug, Clone, PartialEq)]
pub struct HttpClient {
    pub id: i32,
    pub agent: Option<String>,
    pub local_address: Option<String>,
    pub remote_address: Option<String>,
    pub last_uri: Option<String>,
    pub forwarded_for: Option<String>,
    pub opaque_id: Option<String>,
    pub opened_time_millis: i64,
    pub closed_time_millis: i64,
    pub last_request_time_millis: i64,
    pub request_count: i64,
    pub request_size_bytes: i64,
}

/// HttpRouteStats
#[derive(Debug, Clone, PartialEq)]
pub struct HttpRoute {
    pub request_count: i64,
    pub total_request_size: i64,
    pub request_size_histogram: Vec<i64>,
    pub response_count: i64,
    pub total_response_size: i64,
    pub response_size_histogram: Vec<i64>,
    pub response_time_histogram: Vec<i64>,
}

/// HttpStats
#[derive(Debug, Clone, PartialEq)]
pub struct HttpSection {
    pub server_open: i64,
    pub total_open: i64,
    pub clients: Vec<HttpClient>,
    /// in the order read
    pub routes: Vec<(String, HttpRoute)>,
}

/// TimeSeries: five minutes, fifteen minutes, a day, the total
pub type TimeSeries = [i64; 4];

/// ScriptContextStats
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptContext {
    pub context: String,
    pub compilations: i64,
    pub cache_evictions: i64,
    pub compilation_limit_triggered: i64,
    pub compilations_history: TimeSeries,
    pub cache_evictions_history: TimeSeries,
}

/// ScriptStats
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptSection {
    pub compilations_history: TimeSeries,
    pub cache_evictions_history: TimeSeries,
    pub compilation_limit_triggered: i64,
    pub contexts: Vec<ScriptContext>,
}

/// PublishClusterStateStats with its ClusterStateSerializationStats
#[derive(Debug, Clone, PartialEq)]
pub struct PublishStats {
    pub full_states_received: i64,
    pub incompatible_diffs_received: i64,
    pub compatible_diffs_received: i64,
    /// full state count, uncompressed and compressed bytes; diff count,
    /// uncompressed and compressed bytes
    pub serialization: [i64; 6],
}

/// DiscoveryStats
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoverySection {
    /// PendingClusterStateStats: total, pending, committed
    pub queue: Option<[i32; 3]>,
    pub publish: Option<PublishStats>,
    /// ClusterStateUpdateStats, its nineteen figures in wire order
    pub cluster_state_update: Option<[i64; 19]>,
    /// ClusterApplierRecordingService.Stats: (name, count, sum millis)
    pub applier: Option<Vec<(String, i64, i64)>>,
}

/// IngestStats.Stats: count, time millis, current, failed
pub type IngestCounts = [i64; 4];

/// IngestStats.PipelineStat with its processors
#[derive(Debug, Clone, PartialEq)]
pub struct IngestPipeline {
    pub project: String,
    pub id: String,
    pub stats: IngestCounts,
    /// bytes ingested, bytes produced
    pub bytes: [i64; 2],
    /// (name, type, stats)
    pub processors: Vec<(String, String, IngestCounts)>,
}

/// IngestStats
#[derive(Debug, Clone, PartialEq)]
pub struct IngestSection {
    pub total: IngestCounts,
    /// sorted as IngestStats keeps them
    pub pipelines: Vec<IngestPipeline>,
}

/// ResponseCollectorService.ComputedNodeStats
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedNodeStats {
    pub node_id: String,
    pub client_num: i32,
    pub queue_size: i32,
    pub response_time: f64,
    pub service_time: f64,
}

/// AdaptiveSelectionStats
#[derive(Debug, Clone, PartialEq)]
pub struct AdaptiveSelectionSection {
    /// in the order read
    pub outgoing_searches: Vec<(String, i64)>,
    pub computed: Vec<(String, ComputedNodeStats)>,
}

/// IndexingPressureStats with the splits the wire carries
#[derive(Debug, Clone, PartialEq)]
pub struct IndexingPressureSection {
    pub stats: IndexingPressureStats,
    pub low_water_mark_splits: i64,
    pub high_water_mark_splits: i64,
}

/// RepositoriesStats.SnapshotStats
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotStats {
    pub shard_snapshots_started: i64,
    pub shard_snapshots_completed: i64,
    pub shard_snapshots_in_progress: i64,
    pub total_read_throttled_nanos: i64,
    pub total_write_throttled_nanos: i64,
    pub blobs_uploaded: i64,
    pub bytes_uploaded: i64,
    pub total_upload_time_millis: i64,
    pub total_upload_read_time_millis: i64,
}

/// NodeAllocationStats
#[derive(Debug, Clone, PartialEq)]
pub struct AllocationSection {
    pub shards: i32,
    pub undesired_shards: i32,
    pub forecasted_ingest_load: f64,
    pub forecasted_disk_usage: i64,
    pub current_disk_usage: i64,
}

/// NodeStats: a node's answer, the sections not asked for None
#[derive(Debug, Clone, PartialEq)]
pub struct NodeStatsAnswer {
    pub node: DiscoveryNode,
    pub timestamp: i64,
    pub indices: Option<IndicesSection>,
    pub os: Option<OsSection>,
    pub process: Option<ProcessSection>,
    pub jvm: Option<JvmSection>,
    pub thread_pool: Option<Vec<ThreadPoolStats>>,
    pub fs: Option<FsSection>,
    pub transport: Option<TransportStats>,
    pub http: Option<HttpSection>,
    pub breakers: Option<Vec<BreakerStats>>,
    pub script: Option<ScriptSection>,
    pub discovery: Option<DiscoverySection>,
    pub ingest: Option<IngestSection>,
    pub adaptive_selection: Option<AdaptiveSelectionSection>,
    pub indexing_pressure: Option<IndexingPressureSection>,
    /// in the order read
    pub repositories: Option<Vec<(String, SnapshotStats)>>,
    pub allocations: Option<AllocationSection>,
}

/// IndexShardStats(StreamInput): the ShardId, then its copies
fn read_index_shard_stats(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndexShardStats> {
    let index = Index::read(input)?;
    let shard = input.read_vint()?;
    let copies = read_list(input, |i| read_shard_stats(i, version))?;
    Ok(IndexShardStats { index, shard, copies })
}

/// ShardStats(StreamInput)
pub fn read_shard_stats(i: &mut StreamIn<'_>, version: TransportVersion) -> Result<WireShardStats> {
    {
        // new ShardRouting(in): its ShardId, then the routing
        let routing_shard = (Index::read(i)?, i.read_vint()?);
        let routing = ShardRouting::read(i, version)?;
        let stats = read_common_stats(i, version)?;
        let commit = read_optional(i, |i| {
            let user_data = read_list(i, |i| Ok((i.read_string()?, i.read_string()?)))?;
            Ok(WireCommitStats {
                user_data,
                generation: i.read_long()?,
                id: i.read_optional_string()?,
                num_docs: i.read_int()?,
                num_leaves: i.read_vint()?,
            })
        })?;
        let state_path = i.read_string()?;
        let data_path = i.read_optional_string()?;
        let custom_data_path = i.read_bool()?;
        let seq_no = read_optional(i, |i| {
            Ok(SeqNoStats { max_seq_no: i.read_zlong()?, local_checkpoint: i.read_zlong()?, global_checkpoint: i.read_zlong()? })
        })?;
        let retention_leases = read_optional(i, |i| {
            let primary_term = i.read_vlong()?;
            let version = i.read_vlong()?;
            let leases = read_list(i, |i| {
                Ok(RetentionLease {
                    id: i.read_string()?,
                    retaining_sequence_number: i.read_zlong()?,
                    timestamp: i.read_vlong()?,
                    source: i.read_string()?,
                })
            })?;
            Ok(RetentionLeases { primary_term, version, leases })
        })?;
        Ok(WireShardStats {
            routing_shard,
            routing,
            stats,
            commit,
            state_path,
            data_path,
            custom_data_path,
            seq_no,
            retention_leases,
            search_idle: i.read_bool()?,
            search_idle_time: i.read_vlong()?,
        })
    }
}

/// ShardStats.writeTo: the routing (ShardRouting.writeTo, which may
/// refuse the version), then the statistics
pub fn write_shard_stats_with_routing(out: &mut StreamOut, c: &WireShardStats, version: TransportVersion) -> Result<()> {
    let mut routing = StreamOut::new();
    c.routing_shard.0.write(&mut routing);
    routing.write_vint(c.routing_shard.1);
    c.routing.write(&mut routing, version)?;
    out.write_bytes(&routing.into_bytes());
    write_shard_stats(out, c, version);
    Ok(())
}

/// ShardStats.writeTo after the routing
fn write_shard_stats(out: &mut StreamOut, c: &WireShardStats, version: TransportVersion) {
    write_common_stats(out, &c.stats, version);
    write_optional(out, c.commit.as_ref(), |out, commit| {
        write_list(out, &commit.user_data, |out, (k, v)| {
            out.write_string(k);
            out.write_string(v);
        });
        out.write_long(commit.generation);
        out.write_optional_string(commit.id.as_deref());
        out.write_int(commit.num_docs);
        out.write_vint(commit.num_leaves);
    });
    out.write_string(&c.state_path);
    out.write_optional_string(c.data_path.as_deref());
    out.write_bool(c.custom_data_path);
    write_optional(out, c.seq_no.as_ref(), |out, s| {
        out.write_zlong(s.max_seq_no);
        out.write_zlong(s.local_checkpoint);
        out.write_zlong(s.global_checkpoint);
    });
    write_optional(out, c.retention_leases.as_ref(), |out, r| {
        out.write_vlong(r.primary_term);
        out.write_vlong(r.version);
        write_list(out, &r.leases, |out, l| {
            out.write_string(&l.id);
            out.write_zlong(l.retaining_sequence_number);
            out.write_vlong(l.timestamp);
            out.write_string(&l.source);
        });
    });
    out.write_bool(c.search_idle);
    out.write_vlong(c.search_idle_time);
}

fn read_time_series(input: &mut StreamIn<'_>) -> Result<TimeSeries> {
    Ok([input.read_vlong()?, input.read_vlong()?, input.read_vlong()?, input.read_vlong()?])
}

fn write_vlongs(out: &mut StreamOut, values: &[i64]) {
    for v in values {
        out.write_vlong(*v);
    }
}

fn read_ingest_counts(input: &mut StreamIn<'_>) -> Result<IngestCounts> {
    read_time_series(input)
}

fn read_size_stats(input: &mut StreamIn<'_>, what: &str) -> Result<SizeStats> {
    let count = input.read_vlong()?;
    let total_size = input.read_vlong()?;
    let histogram = read_buckets::<SIZE_BUCKETS>(input, what)?;
    Ok(SizeStats { count, total_size, histogram })
}

fn write_size_stats(out: &mut StreamOut, s: &SizeStats) {
    out.write_vlong(s.count);
    out.write_vlong(s.total_size);
    write_vlong_array(out, &s.histogram);
}

impl NodeStatsAnswer {
    /// NodeStats(StreamInput) of a node's answer read over a connection
    /// of the given version
    pub fn read(body: &[u8], version: TransportVersion) -> Result<NodeStatsAnswer> {
        let mut input = StreamIn::new(body);
        let answer = Self::read_from(&mut input, version)?;
        if input.remaining() > 0 {
            return err(format!("the node statistics of [{}] have {} bytes left after their end", answer.node.name, input.remaining()));
        }
        Ok(answer)
    }

    /// NodeStats(StreamInput) within a message
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<NodeStatsAnswer> {
        let node = DiscoveryNode::read(input)?;
        let timestamp = input.read_vlong()?;
        let indices = read_optional(input, |i| {
            let stats = read_common_stats(i, version)?;
            let by_shard = read_list(i, |i| {
                let index = Index::read(i)?;
                let shards = read_list(i, |i| read_index_shard_stats(i, version))?;
                Ok((index, shards))
            })?;
            let by_index = read_list(i, |i| Ok((Index::read(i)?, read_common_stats(i, version)?)))?;
            let projects = if supports(version, "nodes_stats_supports_multi_project") {
                read_list(i, |i| Ok((Index::read(i)?, i.read_string()?)))?
            } else {
                Vec::new()
            };
            Ok(IndicesSection { stats, by_shard, by_index, projects })
        })?;
        let os = read_optional(input, |i| {
            let timestamp = i.read_vlong()?;
            let cpu_percent = i.read_short()?;
            let load_average = read_optional(i, |i| read_list(i, |i| i.read_double()))?;
            let available_processors = if supports(version, "available_processors_in_os_stats") { i.read_int()? } else { 0 };
            Ok(OsSection {
                timestamp,
                cpu_percent,
                load_average,
                available_processors,
                mem_total: i.read_long()?.max(0),
                mem_adjusted_total: i.read_long()?.max(0),
                mem_free: i.read_long()?.max(0),
                swap_total: i.read_long()?,
                swap_free: i.read_long()?,
                cgroup: read_optional(i, |i| {
                    Ok(Cgroup {
                        cpuacct_control_group: i.read_string()?,
                        cpuacct_usage_nanos: i.read_string()?,
                        cpu_control_group: i.read_string()?,
                        cpu_cfs_period_micros: i.read_long()?,
                        cpu_cfs_quota_micros: i.read_long()?,
                        cpu_stat: CgroupCpuStat {
                            number_of_elapsed_periods: i.read_string()?,
                            number_of_times_throttled: i.read_string()?,
                            time_throttled_nanos: i.read_string()?,
                        },
                        memory_control_group: i.read_optional_string()?,
                        memory_limit_in_bytes: i.read_optional_string()?,
                        memory_usage_in_bytes: i.read_optional_string()?,
                    })
                })?,
            })
        })?;
        let process = read_optional(input, |i| {
            Ok(ProcessSection {
                timestamp: i.read_vlong()?,
                open_file_descriptors: i.read_long()?,
                max_file_descriptors: i.read_long()?,
                cpu: read_optional(i, |i| Ok((i.read_short()?, i.read_long()?)))?,
                total_virtual: read_optional(i, |i| i.read_long())?,
            })
        })?;
        let jvm = read_optional(input, |i| {
            let timestamp = i.read_vlong()?;
            let uptime_millis = i.read_vlong()?;
            let heap_committed = i.read_vlong()?;
            let heap_used = i.read_vlong()?;
            let non_heap_committed = i.read_vlong()?;
            let non_heap_used = i.read_vlong()?;
            let heap_max = i.read_vlong()?;
            let pools = read_list(i, |i| {
                Ok(MemoryPool {
                    name: i.read_string()?,
                    used: i.read_vlong()?,
                    max: i.read_vlong()?,
                    peak_used: i.read_vlong()?,
                    peak_max: i.read_vlong()?,
                })
            })?;
            let threads = i.read_vint()?;
            let peak_threads = i.read_vint()?;
            let collectors = read_list(i, |i| {
                Ok(GarbageCollector {
                    name: i.read_string()?,
                    collection_count: i.read_vlong()?,
                    collection_time_millis: i.read_vlong()?,
                })
            })?;
            let buffer_pools = read_list(i, |i| {
                Ok(BufferPool { name: i.read_string()?, count: i.read_long()?, total_capacity: i.read_long()?, used: i.read_long()? })
            })?;
            Ok(JvmSection {
                timestamp,
                uptime_millis,
                heap_committed,
                heap_used,
                non_heap_committed,
                non_heap_used,
                heap_max,
                pools,
                threads,
                peak_threads,
                collectors,
                buffer_pools,
                loaded_classes: i.read_long()?,
                total_loaded_classes: i.read_long()?,
                unloaded_classes: i.read_long()?,
            })
        })?;
        let thread_pool = read_optional(input, |i| {
            read_list(i, |i| {
                Ok(ThreadPoolStats {
                    name: i.read_string()?,
                    threads: i.read_int()?,
                    queue: i.read_int()?,
                    active: i.read_int()?,
                    rejected: i.read_long()?,
                    largest: i.read_int()?,
                    completed: i.read_long()?,
                })
            })
        })?;
        let fs = read_optional(input, |i| {
            let timestamp = i.read_vlong()?;
            let io_stats = read_optional(i, |i| {
                let devices = read_list(i, |i| {
                    let major_device_number = i.read_vint()?;
                    let minor_device_number = i.read_vint()?;
                    let device_name = i.read_string()?;
                    let mut counters = [0i64; 10];
                    for c in counters.iter_mut() {
                        *c = i.read_long()?;
                    }
                    Ok(DeviceStats { major_device_number, minor_device_number, device_name, counters })
                })?;
                Ok(IoStats {
                    devices,
                    total_operations: i.read_long()?,
                    total_read_operations: i.read_long()?,
                    total_write_operations: i.read_long()?,
                    total_read_kilobytes: i.read_long()?,
                    total_write_kilobytes: i.read_long()?,
                    total_io_time_millis: i.read_long()?,
                })
            })?;
            let paths = read_list(i, |i| {
                Ok(FsPath {
                    path: i.read_optional_string()?,
                    mount: i.read_optional_string()?,
                    fs_type: i.read_optional_string()?,
                    total: i.read_long()?,
                    free: i.read_long()?,
                    available: i.read_long()?,
                })
            })?;
            Ok(FsSection { timestamp, io_stats, paths })
        })?;
        let transport = read_optional(input, |i| {
            let server_open = i.read_vlong()?;
            let total_outbound_connections = i.read_vlong()?;
            let rx_count = i.read_vlong()?;
            let rx_size = i.read_vlong()?;
            let tx_count = i.read_vlong()?;
            let tx_size = i.read_vlong()?;
            if !supports(version, "transport_stats_handling_time_required") {
                i.read_bool()?;
            }
            let mut inbound_handling_time = [0i64; TIME_BUCKETS];
            for v in inbound_handling_time.iter_mut() {
                *v = i.read_vlong()?;
            }
            let mut outbound_handling_time = [0i64; TIME_BUCKETS];
            for v in outbound_handling_time.iter_mut() {
                *v = i.read_vlong()?;
            }
            let actions = read_list(i, |i| {
                let name = i.read_string()?;
                let requests = read_size_stats(i, "request size")?;
                let responses = read_size_stats(i, "response size")?;
                Ok((name, ActionStats { requests, responses }))
            })?;
            Ok(TransportStats {
                server_open,
                total_outbound_connections,
                rx_count,
                rx_size,
                tx_count,
                tx_size,
                inbound_handling_time,
                outbound_handling_time,
                actions,
            })
        })?;
        let http = read_optional(input, |i| {
            let server_open = i.read_vlong()?;
            let total_open = i.read_vlong()?;
            let clients = read_list(i, |i| {
                Ok(HttpClient {
                    id: i.read_int()?,
                    agent: i.read_optional_string()?,
                    local_address: i.read_optional_string()?,
                    remote_address: i.read_optional_string()?,
                    last_uri: i.read_optional_string()?,
                    forwarded_for: i.read_optional_string()?,
                    opaque_id: i.read_optional_string()?,
                    opened_time_millis: i.read_long()?,
                    closed_time_millis: i.read_long()?,
                    last_request_time_millis: i.read_long()?,
                    request_count: i.read_long()?,
                    request_size_bytes: i.read_long()?,
                })
            })?;
            let routes = read_list(i, |i| {
                let name = i.read_string()?;
                Ok((
                    name,
                    HttpRoute {
                        request_count: i.read_vlong()?,
                        total_request_size: i.read_vlong()?,
                        request_size_histogram: read_vlong_array(i)?,
                        response_count: i.read_vlong()?,
                        total_response_size: i.read_vlong()?,
                        response_size_histogram: read_vlong_array(i)?,
                        response_time_histogram: read_vlong_array(i)?,
                    },
                ))
            })?;
            Ok(HttpSection { server_open, total_open, clients, routes })
        })?;
        let breakers = read_optional(input, |i| {
            read_list(i, |i| {
                let limit = i.read_long()?;
                let estimated = i.read_long()?;
                let overhead = i.read_double()?;
                let tripped = i.read_long()?;
                Ok(BreakerStats { name: i.read_string()?, limit, estimated, overhead, tripped })
            })
        })?;
        let script = read_optional(input, |i| {
            Ok(ScriptSection {
                compilations_history: read_time_series(i)?,
                cache_evictions_history: read_time_series(i)?,
                compilation_limit_triggered: i.read_vlong()?,
                contexts: read_list(i, |i| {
                    Ok(ScriptContext {
                        context: i.read_string()?,
                        compilations: i.read_vlong()?,
                        cache_evictions: i.read_vlong()?,
                        compilation_limit_triggered: i.read_vlong()?,
                        compilations_history: read_time_series(i)?,
                        cache_evictions_history: read_time_series(i)?,
                    })
                })?,
            })
        })?;
        let discovery = read_optional(input, |i| {
            let queue = read_optional(i, |i| Ok([i.read_vint()?, i.read_vint()?, i.read_vint()?]))?;
            let publish = read_optional(i, |i| {
                let full_states_received = i.read_vlong()?;
                let incompatible_diffs_received = i.read_vlong()?;
                let compatible_diffs_received = i.read_vlong()?;
                let mut serialization = [0i64; 6];
                for v in serialization.iter_mut() {
                    *v = i.read_vlong()?;
                }
                Ok(PublishStats { full_states_received, incompatible_diffs_received, compatible_diffs_received, serialization })
            })?;
            let cluster_state_update = read_optional(i, |i| {
                let mut v = [0i64; 19];
                for x in v.iter_mut() {
                    *x = i.read_vlong()?;
                }
                Ok(v)
            })?;
            let applier = read_optional(i, |i| read_list(i, |i| Ok((i.read_string()?, i.read_vlong()?, i.read_vlong()?))))?;
            Ok(DiscoverySection { queue, publish, cluster_state_update, applier })
        })?;
        let ingest = read_optional(input, |i| {
            let total = read_ingest_counts(i)?;
            let mut pipelines = read_list(i, |i| {
                let project = if supports(version, "nodes_stats_supports_multi_project") {
                    i.read_string()?
                } else {
                    "default".to_string()
                };
                let id = i.read_string()?;
                let stats = read_ingest_counts(i)?;
                let bytes = [i.read_vlong()?, i.read_vlong()?];
                let processors = read_list(i, |i| Ok((i.read_string()?, i.read_string()?, read_ingest_counts(i)?)))?;
                Ok(IngestPipeline { project, id, stats, bytes, processors })
            })?;
            // PIPELINE_STAT_COMPARATOR: ingest time, then count, then
            // bytes produced (a stable sort)
            pipelines.sort_by_key(|p| (p.stats[1], p.stats[0], p.bytes[1]));
            Ok(IngestSection { total, pipelines })
        })?;
        let adaptive_selection = read_optional(input, |i| {
            let outgoing_searches = read_list(i, |i| Ok((i.read_string()?, i.read_long()?)))?;
            let computed = read_list(i, |i| {
                let key = i.read_string()?;
                Ok((
                    key,
                    ComputedNodeStats {
                        node_id: i.read_string()?,
                        client_num: i.read_int()?,
                        queue_size: i.read_int()?,
                        response_time: i.read_double()?,
                        service_time: i.read_double()?,
                    },
                ))
            })?;
            Ok(AdaptiveSelectionSection { outgoing_searches, computed })
        })?;
        let indexing_pressure = read_optional(input, |i| {
            let mut v = [0i64; 12];
            for x in v.iter_mut() {
                *x = i.read_vlong()?;
            }
            let primary_document_rejections = i.read_vlong()?;
            let total_coordinating_requests = i.read_vlong()?;
            let low_water_mark_splits = i.read_vlong()?;
            let high_water_mark_splits = i.read_vlong()?;
            let (large_operation_rejections, total_rejected_large_operation_bytes) =
                if supports(version, "max_operation_size_rejections_added") { (i.read_vlong()?, i.read_vlong()?) } else { (-1, -1) };
            Ok(IndexingPressureSection {
                stats: IndexingPressureStats {
                    total_combined_coordinating_and_primary_bytes: v[0],
                    total_coordinating_bytes: v[1],
                    total_primary_bytes: v[2],
                    total_replica_bytes: v[3],
                    current_combined_coordinating_and_primary_bytes: v[4],
                    current_coordinating_bytes: v[5],
                    current_primary_bytes: v[6],
                    current_replica_bytes: v[7],
                    coordinating_rejections: v[8],
                    primary_rejections: v[9],
                    replica_rejections: v[10],
                    memory_limit: v[11],
                    // not on the wire
                    total_coordinating_ops: 0,
                    total_primary_ops: 0,
                    total_replica_ops: 0,
                    current_coordinating_ops: 0,
                    current_primary_ops: 0,
                    current_replica_ops: 0,
                    primary_document_rejections,
                    total_coordinating_requests,
                    large_operation_rejections,
                    total_rejected_large_operation_bytes,
                },
                low_water_mark_splits,
                high_water_mark_splits,
            })
        })?;
        let repositories = read_optional(input, |i| {
            read_list(i, |i| {
                let name = i.read_string()?;
                let total_read_throttled_nanos = i.read_vlong()?;
                let total_write_throttled_nanos = i.read_vlong()?;
                let mut s = SnapshotStats {
                    shard_snapshots_started: 0,
                    shard_snapshots_completed: 0,
                    shard_snapshots_in_progress: 0,
                    total_read_throttled_nanos,
                    total_write_throttled_nanos,
                    blobs_uploaded: 0,
                    bytes_uploaded: 0,
                    total_upload_time_millis: 0,
                    total_upload_read_time_millis: 0,
                };
                if supports(version, "extended_snapshot_stats_in_node_info") {
                    s.shard_snapshots_started = i.read_vlong()?;
                    s.shard_snapshots_completed = i.read_vlong()?;
                    s.shard_snapshots_in_progress = i.read_vlong()?;
                    s.blobs_uploaded = i.read_vlong()?;
                    s.bytes_uploaded = i.read_vlong()?;
                    s.total_upload_time_millis = i.read_vlong()?;
                    s.total_upload_read_time_millis = i.read_vlong()?;
                }
                Ok((name, s))
            })
        })?;
        let allocations = read_optional(input, |i| {
            Ok(AllocationSection {
                shards: i.read_vint()?,
                undesired_shards: i.read_vint()?,
                forecasted_ingest_load: i.read_double()?,
                forecasted_disk_usage: i.read_vlong()?,
                current_disk_usage: i.read_vlong()?,
            })
        })?;
        Ok(NodeStatsAnswer {
            node,
            timestamp,
            indices,
            os,
            process,
            jvm,
            thread_pool,
            fs,
            transport,
            http,
            breakers,
            script,
            discovery,
            ingest,
            adaptive_selection,
            indexing_pressure,
            repositories,
            allocations,
        })
    }

    /// NodeStats.writeTo; a shard routing this version cannot carry fails
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        // the shard copies' routings, written ahead (ShardRouting.writeTo
        // may refuse a version)
        let mut routings = Vec::new();
        for (_, shards) in self.indices.iter().flat_map(|i| i.by_shard.iter()) {
            for copy in shards.iter().flat_map(|s| s.copies.iter()) {
                // ShardRouting.writeTo: the ShardId, then writeToThin
                let mut routing = StreamOut::new();
                copy.routing_shard.0.write(&mut routing);
                routing.write_vint(copy.routing_shard.1);
                copy.routing.write(&mut routing, version)?;
                routings.push(routing.into_bytes());
            }
        }
        let mut routings = routings.into_iter();
        self.node.write_to(out);
        out.write_vlong(self.timestamp);
        write_optional(out, self.indices.as_ref(), |out, i| {
            write_common_stats(out, &i.stats, version);
            write_list(out, &i.by_shard, |out, (index, shards)| {
                index.write(out);
                write_list(out, shards, |out, s| {
                    s.index.write(out);
                    out.write_vint(s.shard);
                    write_list(out, &s.copies, |out, c| {
                        out.write_bytes(&routings.next().expect("a routing per copy"));
                        write_shard_stats(out, c, version);
                    });
                });
            });
            write_list(out, &i.by_index, |out, (index, stats)| {
                out.write_string(&index.name);
                out.write_string(&index.uuid);
                write_common_stats(out, stats, version);
            });
            if supports(version, "nodes_stats_supports_multi_project") {
                write_list(out, &i.projects, |out, (index, project)| {
                    out.write_string(&index.name);
                    out.write_string(&index.uuid);
                    out.write_string(project);
                });
            }
        });
        write_optional(out, self.os.as_ref(), |out, os| {
            out.write_vlong(os.timestamp);
            out.write_short(os.cpu_percent);
            write_optional(out, os.load_average.as_ref(), |out, load| write_list(out, load, |out, v| out.write_double(*v)));
            if supports(version, "available_processors_in_os_stats") {
                out.write_int(os.available_processors);
            }
            for v in [os.mem_total, os.mem_adjusted_total, os.mem_free, os.swap_total, os.swap_free] {
                out.write_long(v);
            }
            write_optional(out, os.cgroup.as_ref(), |out, c| {
                out.write_string(&c.cpuacct_control_group);
                out.write_string(&c.cpuacct_usage_nanos);
                out.write_string(&c.cpu_control_group);
                out.write_long(c.cpu_cfs_period_micros);
                out.write_long(c.cpu_cfs_quota_micros);
                out.write_string(&c.cpu_stat.number_of_elapsed_periods);
                out.write_string(&c.cpu_stat.number_of_times_throttled);
                out.write_string(&c.cpu_stat.time_throttled_nanos);
                out.write_optional_string(c.memory_control_group.as_deref());
                out.write_optional_string(c.memory_limit_in_bytes.as_deref());
                out.write_optional_string(c.memory_usage_in_bytes.as_deref());
            });
        });
        write_optional(out, self.process.as_ref(), |out, p| {
            out.write_vlong(p.timestamp);
            out.write_long(p.open_file_descriptors);
            out.write_long(p.max_file_descriptors);
            write_optional(out, p.cpu.as_ref(), |out, (percent, total)| {
                out.write_short(*percent);
                out.write_long(*total);
            });
            write_optional(out, p.total_virtual.as_ref(), |out, v| out.write_long(*v));
        });
        write_optional(out, self.jvm.as_ref(), |out, j| {
            write_vlongs(
                out,
                &[j.timestamp, j.uptime_millis, j.heap_committed, j.heap_used, j.non_heap_committed, j.non_heap_used, j.heap_max],
            );
            write_list(out, &j.pools, |out, p| {
                out.write_string(&p.name);
                write_vlongs(out, &[p.used, p.max, p.peak_used, p.peak_max]);
            });
            out.write_vint(j.threads);
            out.write_vint(j.peak_threads);
            write_list(out, &j.collectors, |out, c| {
                out.write_string(&c.name);
                write_vlongs(out, &[c.collection_count, c.collection_time_millis]);
            });
            write_list(out, &j.buffer_pools, |out, b| {
                out.write_string(&b.name);
                for v in [b.count, b.total_capacity, b.used] {
                    out.write_long(v);
                }
            });
            for v in [j.loaded_classes, j.total_loaded_classes, j.unloaded_classes] {
                out.write_long(v);
            }
        });
        write_optional(out, self.thread_pool.as_ref(), |out, pools| {
            write_list(out, pools, |out, p| {
                out.write_string(&p.name);
                out.write_int(p.threads);
                out.write_int(p.queue);
                out.write_int(p.active);
                out.write_long(p.rejected);
                out.write_int(p.largest);
                out.write_long(p.completed);
            });
        });
        write_optional(out, self.fs.as_ref(), |out, fs| {
            out.write_vlong(fs.timestamp);
            write_optional(out, fs.io_stats.as_ref(), |out, io| {
                write_list(out, &io.devices, |out, d| {
                    out.write_vint(d.major_device_number);
                    out.write_vint(d.minor_device_number);
                    out.write_string(&d.device_name);
                    for v in d.counters {
                        out.write_long(v);
                    }
                });
                for v in [
                    io.total_operations,
                    io.total_read_operations,
                    io.total_write_operations,
                    io.total_read_kilobytes,
                    io.total_write_kilobytes,
                    io.total_io_time_millis,
                ] {
                    out.write_long(v);
                }
            });
            write_list(out, &fs.paths, |out, p| {
                out.write_optional_string(p.path.as_deref());
                out.write_optional_string(p.mount.as_deref());
                out.write_optional_string(p.fs_type.as_deref());
                out.write_long(p.total);
                out.write_long(p.free);
                out.write_long(p.available);
            });
        });
        write_optional(out, self.transport.as_ref(), |out, t| {
            write_vlongs(out, &[t.server_open, t.total_outbound_connections, t.rx_count, t.rx_size, t.tx_count, t.tx_size]);
            if !supports(version, "transport_stats_handling_time_required") {
                out.write_bool(true);
            }
            write_vlongs(out, &t.inbound_handling_time);
            write_vlongs(out, &t.outbound_handling_time);
            write_list(out, &t.actions, |out, (name, a)| {
                out.write_string(name);
                write_size_stats(out, &a.requests);
                write_size_stats(out, &a.responses);
            });
        });
        write_optional(out, self.http.as_ref(), |out, h| {
            out.write_vlong(h.server_open);
            out.write_vlong(h.total_open);
            write_list(out, &h.clients, |out, c| {
                out.write_int(c.id);
                for s in [&c.agent, &c.local_address, &c.remote_address, &c.last_uri, &c.forwarded_for, &c.opaque_id] {
                    out.write_optional_string(s.as_deref());
                }
                for v in [c.opened_time_millis, c.closed_time_millis, c.last_request_time_millis, c.request_count, c.request_size_bytes] {
                    out.write_long(v);
                }
            });
            write_list(out, &h.routes, |out, (name, r)| {
                out.write_string(name);
                out.write_vlong(r.request_count);
                out.write_vlong(r.total_request_size);
                write_vlong_array(out, &r.request_size_histogram);
                out.write_vlong(r.response_count);
                out.write_vlong(r.total_response_size);
                write_vlong_array(out, &r.response_size_histogram);
                write_vlong_array(out, &r.response_time_histogram);
            });
        });
        write_optional(out, self.breakers.as_ref(), |out, breakers| {
            write_list(out, breakers, |out, b| {
                out.write_long(b.limit);
                out.write_long(b.estimated);
                out.write_double(b.overhead);
                out.write_long(b.tripped);
                out.write_string(&b.name);
            });
        });
        write_optional(out, self.script.as_ref(), |out, s| {
            write_vlongs(out, &s.compilations_history);
            write_vlongs(out, &s.cache_evictions_history);
            out.write_vlong(s.compilation_limit_triggered);
            write_list(out, &s.contexts, |out, c| {
                out.write_string(&c.context);
                write_vlongs(out, &[c.compilations, c.cache_evictions, c.compilation_limit_triggered]);
                write_vlongs(out, &c.compilations_history);
                write_vlongs(out, &c.cache_evictions_history);
            });
        });
        write_optional(out, self.discovery.as_ref(), |out, d| {
            write_optional(out, d.queue.as_ref(), |out, q| {
                for v in q {
                    out.write_vint(*v);
                }
            });
            write_optional(out, d.publish.as_ref(), |out, p| {
                write_vlongs(out, &[p.full_states_received, p.incompatible_diffs_received, p.compatible_diffs_received]);
                write_vlongs(out, &p.serialization);
            });
            write_optional(out, d.cluster_state_update.as_ref(), |out, u| write_vlongs(out, u));
            write_optional(out, d.applier.as_ref(), |out, recordings| {
                write_list(out, recordings, |out, (name, count, sum)| {
                    out.write_string(name);
                    write_vlongs(out, &[*count, *sum]);
                });
            });
        });
        write_optional(out, self.ingest.as_ref(), |out, ingest| {
            write_vlongs(out, &ingest.total);
            write_list(out, &ingest.pipelines, |out, p| {
                if supports(version, "nodes_stats_supports_multi_project") {
                    out.write_string(&p.project);
                }
                out.write_string(&p.id);
                write_vlongs(out, &p.stats);
                write_vlongs(out, &p.bytes);
                write_list(out, &p.processors, |out, (name, kind, stats)| {
                    out.write_string(name);
                    out.write_string(kind);
                    write_vlongs(out, stats);
                });
            });
        });
        write_optional(out, self.adaptive_selection.as_ref(), |out, a| {
            write_list(out, &a.outgoing_searches, |out, (node, n)| {
                out.write_string(node);
                out.write_long(*n);
            });
            write_list(out, &a.computed, |out, (key, c)| {
                out.write_string(key);
                out.write_string(&c.node_id);
                out.write_int(c.client_num);
                out.write_int(c.queue_size);
                out.write_double(c.response_time);
                out.write_double(c.service_time);
            });
        });
        write_optional(out, self.indexing_pressure.as_ref(), |out, p| {
            let s = &p.stats;
            write_vlongs(
                out,
                &[
                    s.total_combined_coordinating_and_primary_bytes,
                    s.total_coordinating_bytes,
                    s.total_primary_bytes,
                    s.total_replica_bytes,
                    s.current_combined_coordinating_and_primary_bytes,
                    s.current_coordinating_bytes,
                    s.current_primary_bytes,
                    s.current_replica_bytes,
                    s.coordinating_rejections,
                    s.primary_rejections,
                    s.replica_rejections,
                    s.memory_limit,
                    s.primary_document_rejections,
                    s.total_coordinating_requests,
                    p.low_water_mark_splits,
                    p.high_water_mark_splits,
                ],
            );
            if supports(version, "max_operation_size_rejections_added") {
                write_vlongs(out, &[s.large_operation_rejections, s.total_rejected_large_operation_bytes]);
            }
        });
        write_optional(out, self.repositories.as_ref(), |out, repositories| {
            write_list(out, repositories, |out, (name, s)| {
                out.write_string(name);
                write_vlongs(out, &[s.total_read_throttled_nanos, s.total_write_throttled_nanos]);
                if supports(version, "extended_snapshot_stats_in_node_info") {
                    write_vlongs(
                        out,
                        &[
                            s.shard_snapshots_started,
                            s.shard_snapshots_completed,
                            s.shard_snapshots_in_progress,
                            s.blobs_uploaded,
                            s.bytes_uploaded,
                            s.total_upload_time_millis,
                            s.total_upload_read_time_millis,
                        ],
                    );
                }
            });
        });
        write_optional(out, self.allocations.as_ref(), |out, a| {
            out.write_vint(a.shards);
            out.write_vint(a.undesired_shards);
            out.write_double(a.forecasted_ingest_load);
            out.write_vlong(a.forecasted_disk_usage);
            out.write_vlong(a.current_disk_usage);
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // A 9.6.0 node's answer to the node level stats request of
    // GET /_nodes/stats (every metric, the indices at the node level).
    // The answer was read, stripped of extension names, host paths and
    // HTTP clients, its pipelines renamed, and written back: writing the
    // answer as read gave its bytes unchanged.
    #[test]
    fn a_node_s_statistics_by_shard_read_and_write_back() {
        let request = crate::node_stats::NodeStatsRequest::read(include_bytes!("../testdata/node_stats_shards_request.bin")).unwrap();
        assert!(request.include_shards_stats && request.metrics.is_empty());
        let bytes = include_bytes!("../testdata/node_stats_shards_response.bin");
        let a = NodeStatsAnswer::read(bytes, TransportVersion::current()).unwrap();
        let i = a.indices.as_ref().unwrap();
        let names: Vec<&str> = i.by_shard.iter().map(|(x, _)| x.name.as_str()).collect();
        assert_eq!(names, ["zz-g", "zz-n", "zz-t"]);
        // zz-g has three shards, each copy started on the node, its
        // routing's ShardId its own
        let (_, g) = &i.by_shard[0];
        assert_eq!(g.len(), 3);
        for s in g {
            let c = &s.copies[0];
            assert_eq!(c.routing_shard, (s.index.clone(), s.shard));
            assert_eq!(c.routing.state, crate::routing_table::ShardState::Started);
            assert!(c.commit.as_ref().is_some_and(|commit| commit.id.is_some()));
            assert_eq!(c.retention_leases.as_ref().map(|r| r.leases.len()), Some(1));
            assert_eq!(c.data_path, None);
        }
        let mut out = StreamOut::new();
        a.write(&mut out, TransportVersion::current()).unwrap();
        assert_eq!(out.into_bytes(), bytes);
    }

    #[test]
    fn a_node_s_statistics_read_and_write_back() {
        let bytes = include_bytes!("../testdata/node_stats_response.bin");
        let a = NodeStatsAnswer::read(bytes, TransportVersion::current()).unwrap();
        assert_eq!(a.node.name, "es3");
        let indices = a.indices.as_ref().unwrap();
        assert!(indices.stats.docs.is_some() && indices.stats.dense_vector_stats.is_some());
        // the statistics by index are sent whatever the level
        assert!(!indices.by_index.is_empty() && indices.by_index.iter().all(|(i, _)| i.name.starts_with("zz-")));
        assert!(indices.projects.iter().all(|(_, p)| p == "default"));
        let os = a.os.as_ref().unwrap();
        assert!(os.load_average.is_none() && os.cgroup.is_none());
        assert!(os.mem_total > 0);
        let jvm = a.jvm.as_ref().unwrap();
        assert_eq!(jvm.heap_max, 536_870_912);
        assert_eq!(jvm.collectors.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["young", "G1 Concurrent GC", "old"]);
        assert!(jvm.heap_used_percent() > 0);
        assert_eq!(a.fs.as_ref().unwrap().paths[0].path.as_deref(), Some("/data/nodes/0"));
        let transport = a.transport.as_ref().unwrap();
        assert!(transport.actions.iter().any(|(n, s)| n == "cluster:monitor/nodes/stats[n]" && s.requests.count > 0));
        let http = a.http.as_ref().unwrap();
        assert!(http.routes.iter().all(|(_, r)| r.response_time_histogram.len() == TIME_BUCKETS));
        assert_eq!(a.breakers.as_ref().unwrap().len(), 4);
        assert!(a.script.is_some());
        let discovery = a.discovery.as_ref().unwrap();
        assert!(discovery.queue.is_some() && discovery.publish.is_some() && discovery.cluster_state_update.is_some());
        assert_eq!(a.ingest.as_ref().unwrap().pipelines.len(), 2);
        assert!(a.adaptive_selection.is_some() && a.indexing_pressure.is_some());
        assert_eq!(a.repositories.as_ref().unwrap().len(), 0);
        // the coordinator asks the master for the allocation statistics
        assert!(a.allocations.is_none());
        let mut out = StreamOut::new();
        a.write(&mut out, TransportVersion::current()).unwrap();
        assert!(out.into_bytes() == bytes.to_vec());
    }

    #[test]
    fn the_node_level_stats_request_reads() {
        let request = crate::node_stats::NodeStatsRequest::read(include_bytes!("../testdata/node_stats_request.bin")).unwrap();
        assert_eq!(request.metrics.len(), 16);
        assert!(!request.include_shards_stats);
    }
}
