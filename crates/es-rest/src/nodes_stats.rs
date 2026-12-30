// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestNodesStatsAction.java (routes, FLAGS, prepareRequest, RESPONSE_PARAMS)
//   action/admin/cluster/node/stats/NodesStatsRequestParameters.java (Metric)
//   action/NodeStatsLevel.java (of)
//   action/admin/cluster/node/stats/TransportNodesStatsAction.java (the allocation statistics and disk
//     threshold settings fetched from the master for fs and allocations)
//   action/admin/cluster/node/stats/NodesStatsResponse.java (xContentChunks: include_off_heap)
//   action/admin/cluster/node/stats/NodeStats.java (toXContentChunked: the node header and section order)
//   action/support/nodes/BaseNodesXContentResponse.java, rest/action/RestActions.java (buildNodesHeader)
//   indices/NodeIndicesStats.java (toXContentChunked, createCommonStatsByIndex, xContentKey)
//   index/Index.java (hashCode: the HashMap order of the per-index sections)
//   monitor/os/OsStats.java, monitor/process/ProcessStats.java, monitor/fs/FsInfo.java (toXContent, total,
//     Path.setEffectiveWatermarks), monitor/fs/FsService.java (the refresh interval cache)
//   cluster/routing/allocation/DiskThresholdSettings.java (the watermark defaults, getFreeBytesThreshold*),
//   common/unit/RelativeByteSizeValue.java (calculateValue)
//   cluster/routing/allocation/NodeAllocationStats.java (toXContent)
//   (the http, script and ingest sections: http_stats.rs, cluster_info.rs; indexing_pressure:
//   es_index::indexing_pressure)
//   repositories/RepositoriesStats.java (toXContent)
//   transport/TransportStats.java (toXContentChunked, histogramToXContent)
//   transport/TransportActionStats.java (toXContent, histogramToXContent)
//   for a joined node's answer: action/support/nodes/TransportNodesAction.java (the node level
//   requests, the failures), NodeStats.java (withNodeAllocationStats, the script cache derived on read),
//   monitor/jvm/JvmStats.java (toXContent), script/ScriptStats.java, script/ScriptContextStats.java,
//   script/TimeSeries.java, script/ScriptCacheStats.java (toXContent, sortedContextStats, sum),
//   discovery/DiscoveryStats.java, cluster/coordination/PendingClusterStateStats.java,
//   cluster/coordination/PublishClusterStateStats.java, cluster/coordination/ClusterStateSerializationStats.java,
//   cluster/service/ClusterStateUpdateStats.java (toXContent), ingest/IngestStats.java (toXContentChunked,
//   PIPELINE_STAT_COMPARATOR), node/AdaptiveSelectionStats.java (toXContent),
//   node/ResponseCollectorService.java (ComputedNodeStats.innerRank), common/util/set/Sets.java (union),
//   common/io/stream/StreamInput.java (readMap: a HashMap sized for its entries)
//   for this node's answer to another: node/NodeService.java (stats), ingest/IngestService.java (stats),
//   repositories/RepositoriesService.java (getRepositoriesThrottlingStats), index/IndexingPressure.java
//   (stats), http/AbstractHttpServerTransport.java (stats), cluster/coordination/Coordinator.java (stats)
//
// GET /_nodes[/{nodeId}]/stats[/{metric}[/{index_metric}]]: the statistics
// of this node and of the nodes that joined it (every section they
// answer, the statistics by shard included). The sections this
// node reports of its own, and answers to a node that joined it: indices
// (at the node, indices or shards level), os, process, thread_pool (the
// work done under each pool's name, DIVERGENCES D-0069), fs, transport
// (es_transport::stats), http (D-0071), breakers (D-0070), script and
// script_cache (all zero), discovery (the master's update statistics, D-0139), ingest,
// indexing_pressure (D-0072), repositories and allocations; jvm, from this
// process's own figures (local_jvm_stats). The adaptive_selection metric
// is accepted and its section left out: the node sends no search to rank
// (DIVERGENCES D-0034).
//
// The disk watermarks of the fs section are the node's (its `-E`
// watermark settings, else DiskThresholdSettings' defaults; the cluster
// settings API refuses them).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::disk_watermarks::DiskWatermarks;

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
use es_index::errors::EsException;
use es_index::node_stats::NodeIndicesStats;
use es_index::stats::{CommonStats, CommonStatsFlags, Flag, StatsParams, XContentBuilder};

use crate::action::Node;
use crate::cat_allocation::{allocation_figures, AllocationFigures, NodeFigures};
use crate::fs_probe::{file_store_names, fs_info};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::os_probe::{calculate_percentage, os_stats, process_stats, used, OsStats, ProcessStats};
use es_transport::node_stats::{BreakerStats, FsPath, ThreadPoolStats};
use es_transport::node_stats_answer::{
    AdaptiveSelectionSection, DiscoverySection, FsSection, IndexingPressureSection, IngestCounts, IngestPipeline, IngestSection,
    JvmSection, NodeStatsAnswer, OsSection, ProcessSection, PublishStats, ScriptContext, ScriptSection, SnapshotStats, TimeSeries,
};
use crate::rest::{unrecognized_names, RestRequest};

/// NodesStatsRequestParameters.Metric, in declaration order.
pub const METRICS: [&str; 16] = [
    "os",
    "process",
    "jvm",
    "thread_pool",
    "fs",
    "transport",
    "http",
    "breaker",
    "script",
    "discovery",
    "ingest",
    "adaptive_selection",
    "script_cache",
    "indexing_pressure",
    "repositories",
    "allocations",
];

/// monitor.fs.refresh_interval default (FsService's cache)
const FS_REFRESH_INTERVAL: Duration = Duration::from_secs(1);


/// NodeStatsLevel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Node,
    Indices,
    Shards,
}

impl Level {
    /// NodeStatsLevel.of: case-insensitive.
    fn of(level: &str) -> Result<Level, EsException> {
        for (name, value) in [("node", Level::Node), ("indices", Level::Indices), ("shards", Level::Shards)] {
            if level.eq_ignore_ascii_case(name) {
                return Ok(value);
            }
        }
        Err(EsException::illegal_argument(format!(
            "level parameter must be one of [node] or [indices] or [shards] but was [{level}]"
        )))
    }
}

/// A NodesStatsRequest as RestNodesStatsAction builds it.
struct StatsRequest {
    node_ids: Vec<String>,
    metrics: BTreeSet<&'static str>,
    /// the index statistics asked for (none set: no indices section)
    indices: CommonStatsFlags,
    level: Level,
}

/// Strings.tokenizeByCommaToSet: trimmed, empty tokens dropped.
fn tokenize_by_comma_to_set(s: &str) -> BTreeSet<String> {
    s.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// RestRequest.paramAsStringArray
fn param_as_string_array(req: &RestRequest, key: &str, default: Vec<String>) -> Vec<String> {
    match req.param(key) {
        Some(v) => split_string_by_comma(&v),
        None => default,
    }
}

/// RestNodesStatsAction.prepareRequest.
fn parse_request(req: &RestRequest) -> Result<StatsRequest, EsException> {
    let node_ids = req.param("nodeId").map(|n| split_string_by_comma(&n)).unwrap_or_default();
    let metric_param = req.param("metric");
    let metric_names = tokenize_by_comma_to_set(metric_param.as_deref().unwrap_or("_all"));
    let _timeout = req.param_as_time("timeout")?;
    // level parameter validation (a response parameter: read again when
    // rendering)
    let level = Level::of(&req.param("level").unwrap_or_else(|| "node".to_string()))?;

    let mut metrics = BTreeSet::new();
    let mut indices = CommonStatsFlags::none();
    if metric_names.len() == 1 && metric_names.contains("_all") {
        if req.has_param("index_metric") {
            return Err(EsException::illegal_argument(format!(
                "request [{}] contains index metrics [{}] but all stats requested",
                req.path,
                req.param("index_metric").unwrap_or_default()
            )));
        }
        metrics.extend(METRICS);
        indices = CommonStatsFlags::all();
    } else if metric_names.contains("_all") {
        return Err(EsException::illegal_argument(format!(
            "request [{}] contains _all and individual metrics [{}]",
            req.path,
            metric_param.unwrap_or_default()
        )));
    } else {
        // a sorted set, so the unrecognized ones appear in a reliable order
        let mut invalid: BTreeSet<&String> = BTreeSet::new();
        for name in &metric_names {
            match METRICS.iter().find(|m| **m == name.as_str()) {
                Some(metric) => {
                    metrics.insert(*metric);
                }
                // the indices metric has different implications, see below
                None if name == "indices" => {}
                None => {
                    invalid.insert(name);
                }
            }
        }
        if !invalid.is_empty() {
            let candidates: BTreeSet<&str> = METRICS.iter().copied().collect();
            return Err(EsException::illegal_argument(unrecognized_names(&req.path, &invalid, &candidates, "metric")));
        }
        // index specific metrics
        if metric_names.contains("indices") {
            let index_metrics = tokenize_by_comma_to_set(req.param("index_metric").as_deref().unwrap_or("_all"));
            if index_metrics.len() == 1 && index_metrics.contains("_all") {
                indices = CommonStatsFlags::all();
            } else {
                let mut invalid: BTreeSet<&String> = BTreeSet::new();
                for name in &index_metrics {
                    match Flag::from_rest_name(name) {
                        Some(flag) => {
                            indices.set(flag, true);
                        }
                        None => {
                            invalid.insert(name);
                        }
                    }
                }
                if !invalid.is_empty() {
                    let candidates: BTreeSet<&str> = Flag::ALL.iter().map(|f| f.rest_name()).collect();
                    return Err(EsException::illegal_argument(unrecognized_names(
                        &req.path,
                        &invalid,
                        &candidates,
                        "index metric",
                    )));
                }
            }
        } else if req.has_param("index_metric") {
            return Err(EsException::illegal_argument(format!(
                "request [{}] contains index metrics [{}] but indices stats not requested",
                req.path,
                req.param("index_metric").unwrap_or_default()
            )));
        }
    }

    if indices.is_set(Flag::FieldData) && (req.has_param("fields") || req.has_param("fielddata_fields")) {
        let fields = param_as_string_array(req, "fields", Vec::new());
        indices.field_data_fields = param_as_string_array(req, "fielddata_fields", fields);
    }
    if indices.is_set(Flag::Completion) && (req.has_param("fields") || req.has_param("completion_fields")) {
        let fields = param_as_string_array(req, "fields", Vec::new());
        indices.completion_data_fields = param_as_string_array(req, "completion_fields", fields);
    }
    if indices.is_set(Flag::Search) && req.has_param("groups") {
        indices.groups = param_as_string_array(req, "groups", Vec::new());
    }
    if indices.is_set(Flag::Segments) {
        indices.include_segment_file_sizes = req.param_as_bool("include_segment_file_sizes", false)?;
        indices.include_unloaded_segments = req.param_as_bool("include_unloaded_segments", false)?;
    }
    Ok(StatsRequest { node_ids, metrics, indices, level })
}

static FS_CACHE: Mutex<Option<(Instant, FsSection)>> = Mutex::new(None);

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// FsService.stats: FsProbe.stats over the data paths, refreshed at most
/// once a second.
fn fs_stats(data_path: Option<&Path>) -> FsSection {
    let mut guard = FS_CACHE.lock().unwrap();
    if let Some((at, stats)) = guard.as_ref() {
        if at.elapsed() <= FS_REFRESH_INTERVAL {
            return stats.clone();
        }
    }
    let mut paths = Vec::new();
    // a node without a data path has no node file: no paths
    if let Some(data) = data_path {
        // the data path as Environment holds it: absolute and normalized
        let path = std::path::absolute(data).unwrap_or_else(|_| data.to_path_buf());
        let space = fs_info(&path);
        let names = file_store_names(&path);
        paths.push(FsPath {
            path: Some(path.display().to_string()),
            mount: names.mount,
            fs_type: names.fs_type,
            total: space.map_or(-1, |s| s.total),
            free: space.map_or(-1, |s| s.free),
            available: space.map_or(-1, |s| s.available),
        });
    }
    // no IO statistics
    let stats = FsSection { timestamp: now_millis(), io_stats: None, paths };
    *guard = Some((Instant::now(), stats.clone()));
    stats
}


/// The statistics of the node, gathered before any of them is rendered.
struct NodeStatsData {
    timestamp: i64,
    indices: Option<NodeIndicesStats>,
    os: Option<OsSection>,
    process: Option<ProcessSection>,
    jvm: Option<JvmSection>,
    fs: Option<FsSection>,
    /// NodeAllocationStats: a data node's
    allocations: Option<NodeFigures>,
    /// the registered repositories' names
    repositories: Option<Vec<String>>,
    thread_pool: Option<Vec<ThreadPoolStats>>,
    breakers: Option<Vec<BreakerStats>>,
}

/// OsStats of this node, in its wire form (no cgroup)
fn wire_os(o: OsStats) -> OsSection {
    OsSection {
        timestamp: o.timestamp,
        cpu_percent: o.cpu_percent,
        load_average: o.load_average.map(|l| l.to_vec()),
        available_processors: o.available_processors,
        mem_total: o.mem_total,
        mem_adjusted_total: o.mem_adjusted_total,
        mem_free: o.mem_free,
        swap_total: o.swap_total,
        swap_free: o.swap_free,
        cgroup: None,
    }
}

/// ProcessStats of this node, in its wire form
fn wire_process(p: ProcessStats) -> ProcessSection {
    ProcessSection {
        timestamp: p.timestamp,
        open_file_descriptors: p.open_file_descriptors,
        max_file_descriptors: p.max_file_descriptors,
        cpu: Some((p.cpu_percent, p.cpu_total_millis)),
        total_virtual: Some(p.total_virtual),
    }
}

/// ThreadPoolStats of this node's pools, in their wire form
pub(crate) fn wire_pools(pools: &[crate::thread_pool::PoolStats]) -> Vec<ThreadPoolStats> {
    pools
        .iter()
        .map(|p| ThreadPoolStats {
            name: p.name.to_string(),
            threads: p.threads as i32,
            queue: p.queue as i32,
            active: p.active as i32,
            rejected: p.rejected,
            largest: p.largest as i32,
            completed: p.completed,
        })
        .collect()
}

/// CircuitBreakerStats of this node's breakers, in their wire form
fn wire_breakers(breakers: &[es_index::breaker::BreakerStats]) -> Vec<BreakerStats> {
    breakers
        .iter()
        .map(|b| BreakerStats { name: b.name.to_string(), limit: b.limit, estimated: b.estimated, overhead: b.overhead, tripped: b.tripped })
        .collect()
}

/// NodeService.stats with the request's flags, then the master's
/// allocation statistics (TransportNodesStatsAction).
/// Coordinator.stats: no received-state queue (this node follows no other
/// master), no serialized or received states counted, the master's update
/// statistics and the applier's recordings
fn wire_discovery(node: &Node) -> Option<DiscoverySection> {
    let (updates, recordings) = node.indices_service().ok()?.discovery_figures();
    Some(DiscoverySection {
        queue: Some([0; 3]),
        publish: Some(PublishStats {
            full_states_received: 0,
            incompatible_diffs_received: 0,
            compatible_diffs_received: 0,
            serialization: [0; 6],
        }),
        cluster_state_update: Some(updates),
        applier: Some(recordings),
    })
}

/// IngestService.stats: the total, then each stored pipeline of the
/// default project with its top-level processors' metrics, in id order
/// (IngestStats' reader and renderer sort them)
fn wire_ingest(node: &Node) -> IngestSection {
    let counts = |m: &crate::ingest::IngestMetric| [m.count, m.time_millis(), m.current, m.failed];
    let stored = crate::cluster_info::pipeline_ids(node);
    let ids: Vec<String> = stored.iter().map(|(id, _)| id.clone()).collect();
    let (total, metrics) = crate::ingest::ingest_metrics(&ids);
    IngestSection {
        total: counts(&total),
        pipelines: stored
            .into_iter()
            .zip(metrics)
            .map(|((id, processors), m)| IngestPipeline {
                project: "default".to_string(),
                id,
                stats: counts(&m),
                bytes: [m.bytes_ingested, m.bytes_produced],
                processors: processors.iter().map(|(name, kind, p)| (name.clone(), kind.to_string(), counts(p))).collect(),
            })
            .collect(),
    }
}

/// ScriptService.stats: this node compiles no script, all zero
fn wire_script() -> ScriptSection {
    ScriptSection { compilations_history: [0; 4], cache_evictions_history: [0; 4], compilation_limit_triggered: 0, contexts: Vec::new() }
}

/// IndexingPressure.stats: the node never splits a bulk request
fn wire_indexing_pressure() -> IndexingPressureSection {
    IndexingPressureSection {
        stats: es_index::indexing_pressure::service().stats(),
        low_water_mark_splits: 0,
        high_water_mark_splits: 0,
    }
}

/// RepositoriesService.getRepositoriesThrottlingStats: every registered
/// repository, nothing snapshotted or throttled through this node's
/// counters
fn wire_repositories(node: &Node) -> Result<Vec<(String, SnapshotStats)>, EsException> {
    Ok(crate::repositories::repository_names(node)?
        .into_iter()
        .map(|(name, _)| {
            let zero = SnapshotStats {
                shard_snapshots_started: 0,
                shard_snapshots_completed: 0,
                shard_snapshots_in_progress: 0,
                total_read_throttled_nanos: 0,
                total_write_throttled_nanos: 0,
                blobs_uploaded: 0,
                bytes_uploaded: 0,
                total_upload_time_millis: 0,
                total_upload_read_time_millis: 0,
            };
            (name, zero)
        })
        .collect())
}

fn gather(node: &Node, r: &StatsRequest, figures: Option<&AllocationFigures>) -> Result<NodeStatsData, EsException> {
    let timestamp = now_millis();
    let indices = if r.indices.any_set() { Some(node.indices_service()?.node_indices_stats(&r.indices)?) } else { None };
    let os = r.metrics.contains("os").then(|| wire_os(os_stats()));
    let process = r.metrics.contains("process").then(|| wire_process(process_stats()));
    let jvm = r.metrics.contains("jvm").then(local_jvm_stats);
    let fs = r.metrics.contains("fs").then(|| fs_stats(node.indices_service().ok().map(|i| i.data_path())));
    let allocations = figures.and_then(|f| f.of(&node.local.id)).cloned();
    let repositories = if r.metrics.contains("repositories") {
        Some(crate::repositories::repository_names(node)?.into_iter().map(|(n, _)| n).collect())
    } else {
        None
    };
    let thread_pool = r.metrics.contains("thread_pool").then(|| wire_pools(&node.thread_pools.stats()));
    let breakers = r.metrics.contains("breaker").then(|| wire_breakers(&es_index::breaker::service().stats()));
    Ok(NodeStatsData { timestamp, indices, os, process, jvm, fs, allocations, repositories, thread_pool, breakers })
}

/// TransportNodesStatsAction.nodeOperation (NodeService.stats) for the
/// node level request of a node that joined this one: the statistics
/// GET /_nodes/stats gathers, in their wire form
pub fn transport_handler(node: std::sync::Arc<Node>, local: es_transport::discovery::DiscoveryNode) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], version| {
        let request = es_transport::node_stats::NodeStatsRequest::read(body)
            .map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        wire_node_stats(&node, &local, &request, version).map_err(|e| es_transport::exception::from_es_exception(&e))
    })
}

fn wire_node_stats(
    node: &Node,
    local: &es_transport::discovery::DiscoveryNode,
    r: &es_transport::node_stats::NodeStatsRequest,
    version: es_transport::version::TransportVersion,
) -> Result<Vec<u8>, EsException> {
    let stats = wire_node_stats_answer(node, local, r)?;
    let mut out = es_codec::stream::StreamOut::new();
    stats.write(&mut out, version).map_err(|e| EsException::java("illegal_state_exception", e.0))?;
    Ok(out.into_bytes())
}

/// NodeService.stats: the node's statistics the request names, in their
/// wire form
pub(crate) fn wire_node_stats_answer(
    node: &Node,
    local: &es_transport::discovery::DiscoveryNode,
    r: &es_transport::node_stats::NodeStatsRequest,
) -> Result<NodeStatsAnswer, EsException> {
    use es_transport::node_stats_answer as answer;
    let wants = |m: &str| r.metrics.contains(&m);
    let timestamp = now_millis();
    let indices = if r.flags.any_set() { Some(node.indices_service()?.node_indices_stats(&r.flags)?) } else { None };
    // IndicesService.stats: the statistics by shard only when asked for
    let by_shard = match &indices {
        Some(i) if r.include_shards_stats => wire_by_shard(node, &i.by_shard)?,
        _ => Vec::new(),
    };
    let copies: Vec<(String, String)> =
        indices.iter().flat_map(|i| i.by_shard.iter().map(|s| (s.name.clone(), s.uuid.clone()))).collect();
    let os = wants("os").then(|| wire_os(os_stats()));
    let process = wants("process").then(|| wire_process(process_stats()));
    let thread_pool = wants("thread_pool").then(|| wire_pools(&node.thread_pools.stats()));
    let fs = wants("fs").then(|| fs_stats(node.indices_service().ok().map(|i| i.data_path())));
    let breakers = wants("breaker").then(|| wire_breakers(&es_index::breaker::service().stats()));
    let index = |name: &String, uuid: &String| es_transport::routing_table::Index { name: name.clone(), uuid: uuid.clone() };
    let stats = answer::NodeStatsAnswer {
        node: local.clone(),
        timestamp,
        indices: indices.as_ref().map(|i| answer::IndicesSection {
            stats: i.stats.clone(),
            by_shard,
            by_index: i.by_index.iter().map(|(name, uuid, s)| (index(name, uuid), s.clone())).collect(),
            // every index of the default project
            projects: copies.iter().map(|(name, uuid)| (index(name, uuid), "default".to_string())).collect(),
        }),
        os,
        process,
        jvm: wants("jvm").then(local_jvm_stats),
        thread_pool,
        fs,
        transport: wants("transport").then(es_transport::stats::stats),
        http: wants("http").then(|| crate::http_stats::tracker().wire()),
        breakers,
        script: wants("script").then(wire_script),
        discovery: if wants("discovery") { wire_discovery(node) } else { None },
        ingest: wants("ingest").then(|| wire_ingest(node)),
        // ResponseCollectorService: this node sends no search to rank
        adaptive_selection: None,
        indexing_pressure: wants("indexing_pressure").then(wire_indexing_pressure),
        repositories: if wants("repositories") { Some(wire_repositories(node)?) } else { None },
        allocations: None,
    };
    Ok(stats)
}

/// statsByShard of this node in its wire form: per index, an
/// IndexShardStats per shard with its copies here, each with its routing
/// as the published routing table holds it
fn wire_by_shard(
    node: &Node,
    by_shard: &[es_index::node_stats::IndexShards],
) -> Result<Vec<(es_transport::routing_table::Index, Vec<es_transport::node_stats_answer::IndexShardStats>)>, EsException> {
    use es_transport::node_stats_answer::IndexShardStats;
    let tables = crate::cluster_state::wire_routing_tables(node)?;
    let mut out = Vec::new();
    for index_shards in by_shard {
        let index = es_transport::routing_table::Index { name: index_shards.name.clone(), uuid: index_shards.uuid.clone() };
        let table = tables.iter().find(|t| t.index.uuid == index_shards.uuid);
        let mut shards: Vec<IndexShardStats> = Vec::new();
        for (id, s) in &index_shards.shards {
            let routing = table
                .and_then(|t| t.shards.get(*id as usize))
                .and_then(|copies| {
                    copies.iter().find(|c| {
                        c.primary == s.shard_routing.primary && c.current_node_id == s.shard_routing.current_node_id
                    })
                })
                .cloned()
                .ok_or_else(|| {
                    EsException::java("illegal_state_exception", format!("no routing for the copy of [{}][{id}] on this node", index_shards.name))
                })?;
            let copy = wire_shard_stats(index.clone(), *id as i32, routing, s);
            match shards.last_mut() {
                Some(last) if last.shard == *id as i32 => last.copies.push(copy),
                _ => shards.push(IndexShardStats { index: index.clone(), shard: *id as i32, copies: vec![copy] }),
            }
        }
        out.push((index, shards));
    }
    Ok(out)
}

/// A copy's ShardStats in its wire form, with its routing as the
/// published routing table holds it
pub(crate) fn wire_shard_stats(
    index: es_transport::routing_table::Index,
    id: i32,
    routing: es_transport::routing_table::ShardRouting,
    s: &es_index::stats::ShardStats,
) -> es_transport::node_stats_answer::WireShardStats {
    use es_transport::node_stats_answer::{WireCommitStats, WireShardStats};
    WireShardStats {
        routing_shard: (index, id),
        routing,
        stats: s.common_stats.clone(),
        commit: s.commit_stats.as_ref().map(|c| WireCommitStats {
            user_data: c.user_data.clone(),
            generation: c.generation,
            id: Some(c.id.clone()),
            num_docs: c.num_docs,
            num_leaves: c.num_leaves,
        }),
        state_path: s.state_path.clone(),
        data_path: (s.data_path != s.state_path).then(|| s.data_path.clone()),
        custom_data_path: s.is_custom_data_path,
        seq_no: s.seq_no_stats.clone(),
        retention_leases: s.retention_lease_stats.as_ref().map(|r| r.retention_leases.clone()),
        search_idle: s.is_search_idle,
        search_idle_time: s.search_idle_time,
    }
}

/// A ShardStats a joined node sent, with the routing fields it prints
/// (`what` names the answer it came in, for a failure to read it)
pub(crate) fn shard_stats_from_wire(
    node_id: &str,
    what: &str,
    c: &es_transport::node_stats_answer::WireShardStats,
) -> Result<es_index::stats::ShardStats, EsException> {
    use es_index::stats::{CommitStats, RetentionLeaseStats, ShardStats, ShardStatsRouting};
    let commit_stats = match &c.commit {
        None => None,
        Some(commit) => Some(CommitStats {
            user_data: commit.user_data.clone(),
            generation: commit.generation,
            id: commit.id.clone().ok_or_else(|| {
                crate::node_fanout::unreadable(
                    node_id,
                    what,
                    es_codec::stream::StreamError("a commit without an id is not supported yet".to_string()),
                )
            })?,
            num_docs: commit.num_docs,
            num_leaves: commit.num_leaves,
        }),
    };
    Ok(ShardStats {
        shard_routing: ShardStatsRouting {
            state: c.routing.state.name().to_string(),
            primary: c.routing.primary,
            current_node_id: c.routing.current_node_id.clone(),
            relocating_node_id: c.routing.relocating_node_id.clone(),
        },
        common_stats: c.stats.clone(),
        commit_stats,
        seq_no_stats: c.seq_no.clone(),
        retention_lease_stats: c.retention_leases.clone().map(|r| RetentionLeaseStats { retention_leases: r }),
        // requireNonNullElse(dataPath, statePath)
        data_path: c.data_path.clone().unwrap_or_else(|| c.state_path.clone()),
        state_path: c.state_path.clone(),
        is_custom_data_path: c.custom_data_path,
        is_search_idle: c.search_idle,
        search_idle_time: c.search_idle_time,
    })
}

/// A joined node's NodeIndicesStats for rendering: its copies by index,
/// each with the routing fields ShardStats prints
pub(crate) fn joined_indices(node_id: &str, i: &es_transport::node_stats_answer::IndicesSection) -> Result<NodeIndicesStats, EsException> {
    let mut by_shard = Vec::new();
    for (index, shards) in &i.by_shard {
        let mut copies = Vec::new();
        for s in shards {
            for c in &s.copies {
                copies.push((s.shard as u32, shard_stats_from_wire(node_id, "node statistics", c)?));
            }
        }
        by_shard.push(es_index::node_stats::IndexShards { name: index.name.clone(), uuid: index.uuid.clone(), shards: copies });
    }
    Ok(NodeIndicesStats {
        stats: i.stats.clone(),
        by_shard,
        by_index: i.by_index.iter().map(|(x, s)| (x.name.clone(), x.uuid.clone(), s.clone())).collect(),
    })
}

/// GET /_nodes[/{nodeId}]/stats[/{metric}[/{index_metric}]]: this node's
/// statistics and those of the nodes that joined it, each asked with the
/// node level request (TransportNodesStatsAction)
pub fn nodes_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = parse_request(req)?;
    let timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let followers = crate::node_fanout::followers(node);
    let others: Vec<_> = followers.iter().map(|(n, _)| n.clone()).collect();
    let (selected, others_selected) = crate::nodes_info::resolve_cluster_nodes(&node.local, &others, &r.node_ids)?;
    let targets: Vec<_> = followers.into_iter().zip(others_selected).filter(|(_, s)| *s).map(|(f, _)| f).collect();
    // NodeAllocationStats come from the master (TransportGetAllocationStatsAction): this node
    let figures = if r.metrics.contains("allocations") { Some(allocation_figures(node)?) } else { None };
    let data = if selected { Some(gather(node, &r, figures.as_ref())?) } else { None };
    let mut answers = Vec::new();
    let mut failures = Vec::new();
    if !targets.is_empty() {
        let mut out = es_codec::stream::StreamOut::new();
        wire_request(&r).write(&mut out);
        let body = out.into_bytes();
        let timeout = crate::node_fanout::timeout_of(timeout.filter(|t| *t >= 0).map(|t| Duration::from_millis(t as u64)));
        let replies = crate::node_fanout::send_to_nodes(&targets, es_transport::node_stats::NODE_ACTION_NAME, &body, timeout);
        for ((n, connection), reply) in targets.iter().zip(replies) {
            match reply.and_then(|bytes| {
                let answer = NodeStatsAnswer::read(&bytes, connection.version())
                    .map_err(|e| crate::node_fanout::unreadable(&n.id, "node statistics", e))?;
                let indices = answer.indices.as_ref().map(|i| joined_indices(&n.id, i)).transpose()?;
                Ok((answer, indices))
            }) {
                Ok(answer) => answers.push(answer),
                Err(e) => failures.push(e),
            }
        }
    }
    let human = req.human();
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    if let Some(data) = &data {
        render_node(&mut b, node, &r, data);
    }
    for (answer, indices) in &answers {
        let allocations = figures.as_ref().and_then(|f| f.of(&answer.node.id));
        render_joined(&mut b, answer, indices.as_ref(), &r, &node.settings.disk_watermarks, allocations);
    }
    b.end_object();
    let total = usize::from(selected) + targets.len();
    let successful = usize::from(selected) + answers.len();
    let body = format!(
        r#"{{{},"cluster_name":{},"nodes":{}}}"#,
        crate::node_fanout::nodes_header(total, successful, &failures),
        crate::json::string(&node.settings.cluster_name),
        b.into_string()
    );
    Ok(Response::json(200, body))
}

/// NodesStatsRequestParameters of the node level request: the index
/// statistics and metrics asked for, the shards' statistics unless the
/// level is node (RestNodesStatsAction)
fn wire_request(r: &StatsRequest) -> es_transport::node_stats::NodeStatsRequest {
    es_transport::node_stats::NodeStatsRequest {
        flags: r.indices.clone(),
        metrics: r.metrics.iter().copied().collect(),
        include_shards_stats: r.level != Level::Node,
    }
}

/// NodeStats.toXContentChunked of a node that joined this one, from its
/// answer: the effective watermarks are this master's
/// (withNodeAllocationStats), the allocations those of the master's
/// routing, where only a data node has an entry.
fn render_joined(
    b: &mut XContentBuilder,
    a: &NodeStatsAnswer,
    indices: Option<&NodeIndicesStats>,
    r: &StatsRequest,
    watermarks: &DiskWatermarks,
    allocations: Option<&NodeFigures>,
) {
    let n = &a.node;
    b.start_object(Some(&n.id));
    b.field_i64("timestamp", a.timestamp);
    b.field_str("name", &n.name);
    b.field_str("transport_address", &n.address.describe());
    b.field_str("host", &n.host_name);
    b.field_str("ip", &n.address.describe());
    b.start_array("roles");
    for role in &n.roles {
        b.value_str(role);
    }
    b.end_array();
    if !n.attributes.is_empty() {
        b.start_object(Some("attributes"));
        for (k, v) in &n.attributes {
            b.field_str(k, v);
        }
        b.end_object();
    }
    let params = StatsParams { human: b.human_readable(), include_off_heap: true, include_per_field_stats: false, include_auto_calibration: false };
    if let Some(indices) = indices {
        render_indices(b, indices, r.level, &params);
    }
    if let Some(os) = &a.os {
        render_os(b, os);
    }
    if let Some(process) = &a.process {
        render_process(b, process);
    }
    if let Some(jvm) = &a.jvm {
        render_jvm(b, jvm);
    }
    if let Some(pools) = &a.thread_pool {
        render_thread_pool(b, pools);
    }
    if let Some(fs) = &a.fs {
        render_fs(b, fs, watermarks);
    }
    if let Some(transport) = &a.transport {
        render_transport(b, transport);
    }
    if let Some(http) = &a.http {
        crate::http_stats::http_section_xcontent(b, http);
    }
    if let Some(breakers) = &a.breakers {
        render_breakers(b, breakers);
    }
    if let Some(script) = &a.script {
        render_script_section(b, script);
    }
    if let Some(discovery) = &a.discovery {
        render_discovery(b, discovery);
    }
    if let Some(ingest) = &a.ingest {
        render_ingest_section(b, ingest);
    }
    if let Some(adaptive) = &a.adaptive_selection {
        render_adaptive_selection(b, adaptive);
    }
    if let Some(script) = &a.script {
        // ScriptStats.toScriptCacheStats: read with the script statistics,
        // whether script_cache was asked for or not
        render_script_cache(b, script);
    }
    if let Some(pressure) = &a.indexing_pressure {
        pressure.stats.to_xcontent(b);
    }
    if let Some(repositories) = &a.repositories {
        render_snapshot_stats(b, repositories);
    }
    if let Some(a) = allocations.filter(|_| r.metrics.contains("allocations")) {
        render_allocations(b, a);
    }
    b.end_object();
}

/// JvmStats.toXContent
/// JvmStats of this node, which runs no JVM (DIVERGENCES D-0034): the
/// process's uptime, its resident memory as the heap used and committed,
/// the memory the node sizes its breakers from as the heap's maximum, and
/// its operating system threads. It has no memory pools, garbage
/// collectors or classes, and no NIO buffers (the direct and mapped pools
/// are empty: index files are read, not mapped).
pub(crate) fn local_jvm_stats() -> JvmSection {
    let r = crate::os_probe::runtime_stats();
    let resident = r.resident_memory.max(0);
    let pool = |name: &str| es_transport::node_stats_answer::BufferPool { name: name.into(), count: 0, total_capacity: 0, used: 0 };
    JvmSection {
        timestamp: r.timestamp,
        uptime_millis: r.uptime_millis,
        heap_committed: resident,
        heap_used: resident,
        non_heap_committed: 0,
        non_heap_used: 0,
        heap_max: crate::nodes_info::heap_basis(),
        pools: Vec::new(),
        threads: r.threads.max(0),
        peak_threads: r.peak_threads.max(0),
        collectors: Vec::new(),
        buffer_pools: vec![pool("mapped"), pool("direct")],
        loaded_classes: 0,
        total_loaded_classes: 0,
        unloaded_classes: 0,
    }
}

fn render_jvm(b: &mut XContentBuilder, j: &JvmSection) {
    b.start_object(Some("jvm"));
    b.field_i64("timestamp", j.timestamp);
    b.human_readable_time_millis("uptime_in_millis", "uptime", j.uptime_millis);
    b.start_object(Some("mem"));
    b.human_readable_bytes("heap_used_in_bytes", "heap_used", j.heap_used);
    if j.heap_used_percent() >= 0 {
        b.field_i64("heap_used_percent", i64::from(j.heap_used_percent()));
    }
    b.human_readable_bytes("heap_committed_in_bytes", "heap_committed", j.heap_committed);
    b.human_readable_bytes("heap_max_in_bytes", "heap_max", j.heap_max);
    b.human_readable_bytes("non_heap_used_in_bytes", "non_heap_used", j.non_heap_used);
    b.human_readable_bytes("non_heap_committed_in_bytes", "non_heap_committed", j.non_heap_committed);
    b.start_object(Some("pools"));
    for p in &j.pools {
        b.start_object(Some(&p.name));
        b.human_readable_bytes("used_in_bytes", "used", p.used);
        b.human_readable_bytes("max_in_bytes", "max", p.max);
        b.human_readable_bytes("peak_used_in_bytes", "peak_used", p.peak_used);
        b.human_readable_bytes("peak_max_in_bytes", "peak_max", p.peak_max);
        b.end_object();
    }
    b.end_object();
    b.end_object();
    b.start_object(Some("threads"));
    b.field_i64("count", i64::from(j.threads));
    b.field_i64("peak_count", i64::from(j.peak_threads));
    b.end_object();
    b.start_object(Some("gc"));
    b.start_object(Some("collectors"));
    for c in &j.collectors {
        b.start_object(Some(&c.name));
        b.field_i64("collection_count", c.collection_count);
        b.human_readable_time_millis("collection_time_in_millis", "collection_time", c.collection_time_millis);
        b.end_object();
    }
    b.end_object();
    b.end_object();
    b.start_object(Some("buffer_pools"));
    for p in &j.buffer_pools {
        b.start_object(Some(&p.name));
        b.field_i64("count", p.count);
        b.human_readable_bytes("used_in_bytes", "used", p.used);
        b.human_readable_bytes("total_capacity_in_bytes", "total_capacity", p.total_capacity);
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("classes"));
    b.field_i64("current_loaded_count", j.loaded_classes);
    b.field_i64("total_loaded_count", j.total_loaded_classes);
    b.field_i64("total_unloaded_count", j.unloaded_classes);
    b.end_object();
    b.end_object();
}

/// TimeSeries.toXContent: the three windows, the total rendered apart
fn time_series(b: &mut XContentBuilder, name: &str, series: &TimeSeries) {
    // areTimingsEmpty
    if series[..3].iter().any(|v| *v != 0) {
        b.start_object(Some(name));
        b.field_i64("5m", series[0]);
        b.field_i64("15m", series[1]);
        b.field_i64("24h", series[2]);
        b.end_object();
    }
}

/// ScriptStats.toXContentChunked: the totals are the histories' totals
fn render_script_section(b: &mut XContentBuilder, s: &ScriptSection) {
    b.start_object(Some("script"));
    b.field_i64("compilations", s.compilations_history[3]);
    b.field_i64("cache_evictions", s.cache_evictions_history[3]);
    b.field_i64("compilation_limit_triggered", s.compilation_limit_triggered);
    time_series(b, "compilations_history", &s.compilations_history);
    time_series(b, "cache_evictions_history", &s.cache_evictions_history);
    b.start_array("contexts");
    for c in &s.contexts {
        b.start_object(None);
        b.field_str("context", &c.context);
        b.field_i64("compilations", c.compilations);
        time_series(b, "compilations_history", &c.compilations_history);
        b.field_i64("cache_evictions", c.cache_evictions);
        time_series(b, "cache_evictions_history", &c.cache_evictions_history);
        b.field_i64("compilation_limit_triggered", c.compilation_limit_triggered);
        b.end_object();
    }
    b.end_array();
    b.end_object();
}

/// ScriptCacheStats.toXContent of ScriptStats.toScriptCacheStats: the
/// general cache's figures without contexts, else their sum and each
/// context's, by name
fn render_script_cache(b: &mut XContentBuilder, s: &ScriptSection) {
    let figures = |b: &mut XContentBuilder, (compilations, evictions, limit): (i64, i64, i64)| {
        b.field_i64("compilations", compilations);
        b.field_i64("cache_evictions", evictions);
        b.field_i64("compilation_limit_triggered", limit);
    };
    b.start_object(Some("script_cache"));
    b.start_object(Some("sum"));
    if s.contexts.is_empty() {
        figures(b, (s.compilations_history[3], s.cache_evictions_history[3], s.compilation_limit_triggered));
        b.end_object();
        b.end_object();
        return;
    }
    let sum = s.contexts.iter().fold((0, 0, 0), |(c, e, l), x| (c + x.compilations, e + x.cache_evictions, l + x.compilation_limit_triggered));
    figures(b, sum);
    b.end_object();
    let mut contexts: Vec<&ScriptContext> = s.contexts.iter().collect();
    contexts.sort_by(|x, y| x.context.cmp(&y.context));
    b.start_array("contexts");
    for c in contexts {
        b.start_object(None);
        b.field_str("context", &c.context);
        figures(b, (c.compilations, c.cache_evictions, c.compilation_limit_triggered));
        b.end_object();
    }
    b.end_array();
    b.end_object();
}

/// DiscoveryStats.toXContent: the sections the node sent
fn render_discovery(b: &mut XContentBuilder, d: &DiscoverySection) {
    let ms = |b: &mut XContentBuilder, name: &str, millis: i64| {
        b.human_readable_time_millis(&format!("{name}_time_millis"), &format!("{name}_time"), millis);
    };
    b.start_object(Some("discovery"));
    if let Some([total, pending, committed]) = d.queue {
        b.start_object(Some("cluster_state_queue"));
        b.field_i64("total", i64::from(total));
        b.field_i64("pending", i64::from(pending));
        b.field_i64("committed", i64::from(committed));
        b.end_object();
    }
    if let Some(p) = &d.publish {
        b.start_object(Some("serialized_cluster_states"));
        for (name, s) in [("full_states", &p.serialization[..3]), ("diffs", &p.serialization[3..])] {
            b.start_object(Some(name));
            b.field_i64("count", s[0]);
            b.human_readable_bytes("uncompressed_size_in_bytes", "uncompressed_size", s[1]);
            b.human_readable_bytes("compressed_size_in_bytes", "compressed_size", s[2]);
            b.end_object();
        }
        b.end_object();
        b.start_object(Some("published_cluster_states"));
        b.field_i64("full_states", p.full_states_received);
        b.field_i64("incompatible_diffs", p.incompatible_diffs_received);
        b.field_i64("compatible_diffs", p.compatible_diffs_received);
        b.end_object();
    }
    if let Some(u) = &d.cluster_state_update {
        // the counts, the unchanged times, then the successful and the
        // failed updates' seven times each
        b.start_object(Some("cluster_state_update"));
        b.start_object(Some("unchanged"));
        b.field_i64("count", u[0]);
        ms(b, "computation", u[3]);
        ms(b, "notification", u[4]);
        b.end_object();
        for (name, count, at) in [("success", u[1], 5), ("failure", u[2], 12)] {
            b.start_object(Some(name));
            b.field_i64("count", count);
            for (k, phase) in
                ["computation", "publication", "context_construction", "commit", "completion", "master_apply", "notification"].iter().enumerate()
            {
                ms(b, phase, u[at + k]);
            }
            b.end_object();
        }
        b.end_object();
    }
    if let Some(recordings) = &d.applier {
        b.start_object(Some("cluster_applier_stats"));
        b.start_array("recordings");
        for (name, count, millis) in recordings {
            b.start_object(None);
            b.field_str("name", name);
            b.field_i64("cumulative_execution_count", *count);
            b.human_readable_time_millis("cumulative_execution_time_millis", "cumulative_execution_time", *millis);
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    b.end_object();
}

/// IngestStats.toXContentChunked of a node's answer: the pipelines
/// sorted as IngestStats' constructor sorts them (a stable sort by
/// ingest time, count and bytes produced), keyed by id
fn render_ingest_section(b: &mut XContentBuilder, s: &IngestSection) {
    let counts = |b: &mut XContentBuilder, c: &IngestCounts| {
        b.field_i64("count", c[0]);
        b.human_readable_time_millis("time_in_millis", "time", c[1]);
        b.field_i64("current", c[2]);
        b.field_i64("failed", c[3]);
    };
    b.start_object(Some("ingest"));
    b.start_object(Some("total"));
    counts(b, &s.total);
    b.end_object();
    let mut pipelines: Vec<&IngestPipeline> = s.pipelines.iter().collect();
    pipelines.sort_by_key(|p| (p.stats[1], p.stats[0], p.bytes[1]));
    b.start_object(Some("pipelines"));
    for p in pipelines {
        b.start_object(Some(&p.id));
        counts(b, &p.stats);
        b.human_readable_bytes("ingested_as_first_pipeline_in_bytes", "ingested_as_first_pipeline", p.bytes[0]);
        b.human_readable_bytes("produced_as_first_pipeline_in_bytes", "produced_as_first_pipeline", p.bytes[1]);
        b.start_array("processors");
        for (name, kind, c) in &p.processors {
            b.start_object(None);
            b.start_object(Some(name));
            b.field_str("type", kind);
            b.start_object(Some("stats"));
            counts(b, c);
            b.end_object();
            b.end_object();
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    b.end_object();
    b.end_object();
}

/// AdaptiveSelectionStats.toXContent: the node ids of both maps (read
/// as HashMaps sized for their entries), as Sets.union's HashSet holds
/// them; only a node with computed statistics has figures
fn render_adaptive_selection(b: &mut XContentBuilder, s: &AdaptiveSelectionSection) {
    let outgoing: Vec<&str> = s.outgoing_searches.iter().map(|(id, _)| id.as_str()).collect();
    let computed: Vec<&str> = s.computed.iter().map(|(id, _)| id.as_str()).collect();
    let mut union =
        core_codec_lucene::java_hash::JavaHashSet::from_collection(crate::ccs::sized_map_order(&outgoing).into_iter().map(|i| outgoing[i]));
    for i in crate::ccs::sized_map_order(&computed) {
        union.insert(computed[i]);
    }
    let human = b.human_readable();
    b.start_object(Some("adaptive_selection"));
    for id in union.iter() {
        b.start_object(Some(id));
        if let Some((_, stats)) = s.computed.iter().find(|(k, _)| k == id) {
            let outgoing_searches = s.outgoing_searches.iter().find(|(k, _)| k == id).map_or(0, |(_, v)| *v);
            b.field_i64("outgoing_searches", outgoing_searches);
            b.field_i64("avg_queue_size", i64::from(stats.queue_size));
            let nanos = |v: f64| es_index::settings::human_readable_time(v as i64, 1);
            if human {
                b.field_str("avg_service_time", &nanos(stats.service_time));
            }
            b.field_i64("avg_service_time_ns", stats.service_time as i64);
            if human {
                b.field_str("avg_response_time", &nanos(stats.response_time));
            }
            b.field_i64("avg_response_time_ns", stats.response_time as i64);
            // ComputedNodeStats.innerRank, the cubic queue adjustment
            let q_hat = 1.0 + (outgoing_searches as f64) * f64::from(stats.client_num) + f64::from(stats.queue_size);
            let rank = q_hat.powi(3) * (stats.service_time / 1_000_000.0);
            b.field_str("rank", &format!("{rank:.1}"));
        }
        b.end_object();
    }
    b.end_object();
}

/// RepositoriesStats.toXContent: the map read from the wire, in its
/// HashMap's order
fn render_snapshot_stats(b: &mut XContentBuilder, repositories: &[(String, SnapshotStats)]) {
    let names: Vec<&str> = repositories.iter().map(|(n, _)| n.as_str()).collect();
    let human = b.human_readable();
    b.start_object(Some("repositories"));
    for i in crate::ccs::sized_map_order(&names) {
        let (name, s) = &repositories[i];
        b.start_object(Some(name));
        if human {
            b.field_str("total_read_throttled_time", &es_index::settings::human_readable_time(s.total_read_throttled_nanos, 1));
            b.field_str("total_write_throttled_time", &es_index::settings::human_readable_time(s.total_write_throttled_nanos, 1));
        }
        b.field_i64("total_read_throttled_time_nanos", s.total_read_throttled_nanos);
        b.field_i64("total_write_throttled_time_nanos", s.total_write_throttled_nanos);
        b.field_i64("shard_snapshots_started", s.shard_snapshots_started);
        b.field_i64("shard_snapshots_completed", s.shard_snapshots_completed);
        b.field_i64("shard_snapshots_in_progress", s.shard_snapshots_in_progress);
        b.field_i64("uploaded_blobs", s.blobs_uploaded);
        b.human_readable_bytes("uploaded_size_in_bytes", "uploaded_size", s.bytes_uploaded);
        b.human_readable_time_millis("total_upload_time_in_millis", "total_upload_time", s.total_upload_time_millis);
        b.human_readable_time_millis("total_read_time_in_millis", "total_read_time", s.total_upload_read_time_millis);
        b.end_object();
    }
    b.end_object();
}

/// NodesStatsResponse.xContentChunks for one node, then NodeStats.
fn render_node(b: &mut XContentBuilder, node: &Node, r: &StatsRequest, data: &NodeStatsData) {
    let local = &node.local;
    b.start_object(Some(&local.id));
    b.field_i64("timestamp", data.timestamp);
    b.field_str("name", &local.name);
    b.field_str("transport_address", &local.transport_address);
    b.field_str("host", &local.host_name);
    // the transport address, as a TransportAddress renders
    b.field_str("ip", &local.transport_address);
    b.start_array("roles");
    for role in &local.roles {
        b.value_str(role);
    }
    b.end_array();
    if !local.attributes.is_empty() {
        b.start_object(Some("attributes"));
        for (k, v) in &local.attributes {
            b.field_str(k, v);
        }
        b.end_object();
    }
    // the sections render with include_off_heap set
    let params = StatsParams { human: b.human_readable(), include_off_heap: true, include_per_field_stats: false, include_auto_calibration: false };
    if let Some(indices) = &data.indices {
        render_indices(b, indices, r.level, &params);
    }
    if let Some(os) = &data.os {
        render_os(b, os);
    }
    if let Some(process) = &data.process {
        render_process(b, process);
    }
    if let Some(jvm) = &data.jvm {
        render_jvm(b, jvm);
    }
    if let Some(pools) = &data.thread_pool {
        render_thread_pool(b, pools);
    }
    if let Some(fs) = &data.fs {
        render_fs(b, fs, &node.settings.disk_watermarks);
    }
    if r.metrics.contains("transport") {
        render_transport(b, &es_transport::stats::stats());
    }
    if r.metrics.contains("http") {
        crate::http_stats::tracker().to_xcontent(b);
    }
    if let Some(breakers) = &data.breakers {
        render_breakers(b, breakers);
    }
    if r.metrics.contains("script") {
        crate::cluster_info::render_script(b);
    }
    if r.metrics.contains("discovery") {
        if let Some(d) = wire_discovery(node) {
            render_discovery(b, &d);
        }
    }
    if r.metrics.contains("ingest") {
        render_ingest_section(b, &wire_ingest(node));
    }
    if r.metrics.contains("script_cache") {
        // ScriptService.cacheStats: the general cache's statistics
        render_script_cache(b, &wire_script());
    }
    if r.metrics.contains("indexing_pressure") {
        es_index::indexing_pressure::service().stats().to_xcontent(b);
    }
    if r.metrics.contains("repositories") {
        // RepositoriesStats: one entry per registered repository
        crate::repositories::render_repositories_stats(b, data.repositories.as_deref().unwrap_or_default());
    }
    if let Some(a) = &data.allocations {
        render_allocations(b, a);
    }
    b.end_object();
}

/// NodeAllocationStats.toXContent: every copy where the desired balance
/// wants it; no write load forecaster, no forecasted shard size (the
/// forecast is the size)
fn render_allocations(b: &mut XContentBuilder, a: &NodeFigures) {
    b.start_object(Some("allocations"));
    b.field_i64("shards", i64::from(a.shards));
    b.field_i64("undesired_shards", 0);
    b.field_f64("forecasted_ingest_load", 0.0);
    b.human_readable_bytes("forecasted_disk_usage_in_bytes", "forecasted_disk_usage", a.disk_bytes);
    b.human_readable_bytes("current_disk_usage_in_bytes", "current_disk_usage", a.disk_bytes);
    b.end_object();
}

/// Index.hashCode
fn index_hash(name: &str, uuid: &str) -> i32 {
    string_hash_code(name).wrapping_mul(31).wrapping_add(string_hash_code(uuid))
}

/// NodeIndicesStats.toXContentChunked.
fn render_indices(b: &mut XContentBuilder, indices: &NodeIndicesStats, level: Level, params: &StatsParams) {
    b.start_object(Some("indices"));
    indices.stats.to_xcontent(b, params);
    // statsByShard: a HashMap keyed by Index
    let shard_hashes: Vec<i32> = indices.by_shard.iter().map(|i| index_hash(&i.name, &i.uuid)).collect();
    let shard_order = hash_code_order(&shard_hashes);
    match level {
        Level::Node => {}
        Level::Indices => {
            // createCommonStatsByIndex: a new HashMap, filled from
            // statsByShard in its order, then with the indices of
            // statsByIndex without a copy here (this node has none: every
            // index holds its primaries)
            let mut keys: Vec<(&str, &str)> =
                shard_order.iter().map(|&i| (indices.by_shard[i].name.as_str(), indices.by_shard[i].uuid.as_str())).collect();
            for (name, uuid, _) in &indices.by_index {
                if !keys.iter().any(|(n, u)| n == name && u == uuid) {
                    keys.push((name, uuid));
                }
            }
            let hashes: Vec<i32> = keys.iter().map(|(n, u)| index_hash(n, u)).collect();
            b.start_object(Some("indices"));
            for i in hash_code_order(&hashes) {
                let (name, uuid) = keys[i];
                let mut stats = CommonStats::default();
                for index in indices.by_shard.iter().filter(|x| x.name == name && x.uuid == uuid) {
                    for (_, shard) in &index.shards {
                        stats.add(&shard.common_stats);
                    }
                }
                for (_, _, index_stats) in indices.by_index.iter().filter(|(n, u, _)| n == name && u == uuid) {
                    stats.add(index_stats);
                }
                b.start_object(Some(name));
                stats.to_xcontent(b, params);
                b.end_object();
            }
            b.end_object();
        }
        Level::Shards => {
            // each ShardStats renders with its chunk's params, the
            // request's, without the include_off_heap that
            // NodesStatsResponse adds to the outer params
            let params = &StatsParams { include_off_heap: false, ..*params };
            b.start_object(Some("shards"));
            for i in shard_order {
                let index = &indices.by_shard[i];
                b.start_array(&index.name);
                // IndexShardStats: one copy each, keyed by the shard id
                for (id, shard) in &index.shards {
                    b.start_object(None);
                    b.start_object(Some(&id.to_string()));
                    shard.to_xcontent(b, params);
                    b.end_object();
                    b.end_object();
                }
                b.end_array();
            }
            b.end_object();
        }
    }
    b.end_object();
}

/// OsStats.toXContent (no cgroup section).
fn render_os(b: &mut XContentBuilder, os: &OsSection) {
    b.start_object(Some("os"));
    b.field_i64("timestamp", os.timestamp);
    b.start_object(Some("cpu"));
    b.field_i64("percent", i64::from(os.cpu_percent));
    if let Some(load) = os.load_average.as_ref().filter(|l| l.iter().any(|v| *v != -1.0)) {
        b.start_object(Some("load_average"));
        for (name, value) in ["1m", "5m", "15m"].into_iter().zip(load.iter().copied()) {
            if value != -1.0 {
                b.field_f64(name, value);
            }
        }
        b.end_object();
    }
    b.field_i64("available_processors", i64::from(os.available_processors));
    b.end_object();
    let mem_used = used(os.mem_total, os.mem_free);
    b.start_object(Some("mem"));
    b.human_readable_bytes("total_in_bytes", "total", os.mem_total);
    b.human_readable_bytes("adjusted_total_in_bytes", "adjusted_total", os.mem_adjusted_total);
    b.human_readable_bytes("free_in_bytes", "free", os.mem_free);
    b.human_readable_bytes("used_in_bytes", "used", mem_used);
    b.field_i64("free_percent", i64::from(calculate_percentage(os.mem_free, os.mem_total)));
    b.field_i64("used_percent", i64::from(calculate_percentage(mem_used, os.mem_total)));
    b.end_object();
    b.start_object(Some("swap"));
    b.human_readable_bytes("total_in_bytes", "total", os.swap_total);
    b.human_readable_bytes("free_in_bytes", "free", os.swap_free);
    b.human_readable_bytes("used_in_bytes", "used", used(os.swap_total, os.swap_free));
    b.end_object();
    if let Some(c) = &os.cgroup {
        // Cgroup.toXContent: the BigIntegers as numbers
        b.start_object(Some("cgroup"));
        b.start_object(Some("cpuacct"));
        b.field_str("control_group", &c.cpuacct_control_group);
        b.field_raw("usage_nanos", &c.cpuacct_usage_nanos);
        b.end_object();
        b.start_object(Some("cpu"));
        b.field_str("control_group", &c.cpu_control_group);
        b.field_i64("cfs_period_micros", c.cpu_cfs_period_micros);
        b.field_i64("cfs_quota_micros", c.cpu_cfs_quota_micros);
        b.start_object(Some("stat"));
        b.field_raw("number_of_elapsed_periods", &c.cpu_stat.number_of_elapsed_periods);
        b.field_raw("number_of_times_throttled", &c.cpu_stat.number_of_times_throttled);
        b.field_raw("time_throttled_nanos", &c.cpu_stat.time_throttled_nanos);
        b.end_object();
        b.end_object();
        if let Some(group) = &c.memory_control_group {
            b.start_object(Some("memory"));
            b.field_str("control_group", group);
            if let Some(v) = &c.memory_limit_in_bytes {
                b.field_str("limit_in_bytes", v);
            }
            if let Some(v) = &c.memory_usage_in_bytes {
                b.field_str("usage_in_bytes", v);
            }
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();
}

/// TransportStats.toXContentChunked
fn render_transport(b: &mut XContentBuilder, s: &es_transport::stats::TransportStats) {
    let millis = |v: i64| es_index::settings::human_readable_time(v, 1_000_000);
    b.start_object(Some("transport"));
    b.field_i64("server_open", s.server_open);
    b.field_i64("total_outbound_connections", s.total_outbound_connections);
    b.field_i64("rx_count", s.rx_count);
    b.human_readable_bytes("rx_size_in_bytes", "rx_size", s.rx_size);
    b.field_i64("tx_count", s.tx_count);
    b.human_readable_bytes("tx_size_in_bytes", "tx_size", s.tx_size);
    crate::http_stats::histogram_to_xcontent(b, "inbound_handling_time_histogram", "millis", &millis, &s.inbound_handling_time);
    crate::http_stats::histogram_to_xcontent(b, "outbound_handling_time_histogram", "millis", &millis, &s.outbound_handling_time);
    b.start_object(Some("actions"));
    for (action, stats) in &s.actions {
        b.start_object(Some(action));
        for (name, side) in [("requests", &stats.requests), ("responses", &stats.responses)] {
            b.start_object(Some(name));
            b.field_i64("count", side.count);
            b.human_readable_bytes("total_size_in_bytes", "total_size", side.total_size);
            size_histogram(b, &side.histogram);
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();
    b.end_object();
}

/// TransportActionStats.histogramToXContent: from the first bucket with a
/// count to the last, bounds 8 << i
fn size_histogram(b: &mut XContentBuilder, histogram: &[i64]) {
    let bytes = |v: i64| es_index::byte_size::ByteSizeValue::of_bytes(v).to_java_string();
    b.start_array("histogram");
    let mut first = 0;
    let mut remaining = 0i64;
    for (i, count) in histogram.iter().enumerate() {
        if remaining == 0 {
            first = i;
        }
        remaining += count;
    }
    let bounds = histogram.len() - 1;
    let mut i = first;
    while i < histogram.len() && remaining > 0 {
        b.start_object(None);
        if i > 0 {
            let bound = es_transport::stats::size_bucket_upper_bound(i - 1);
            if b.human_readable() {
                b.field_str("ge", &bytes(bound));
            }
            b.field_i64("ge_bytes", bound);
        }
        if i < bounds {
            let bound = es_transport::stats::size_bucket_upper_bound(i);
            if b.human_readable() {
                b.field_str("lt", &bytes(bound));
            }
            b.field_i64("lt_bytes", bound);
        }
        b.field_i64("count", histogram[i]);
        b.end_object();
        remaining -= histogram[i];
        i += 1;
    }
    b.end_array();
}

/// ProcessStats.toXContent
/// ThreadPoolStats: each pool, by name; a figure of -1 is left out
/// AllCircuitBreakerStats.toXContent: each breaker's limit and estimate,
/// in bytes and as a ByteSizeValue whatever `human` says
/// (addBytesFieldsSafe), its overhead and trips.
fn render_breakers(b: &mut XContentBuilder, breakers: &[BreakerStats]) {
    let bytes = |b: &mut XContentBuilder, raw: &str, human: &str, v: i64| {
        b.field_i64(raw, v);
        if v >= -1 {
            b.field_str(human, &es_index::byte_size::ByteSizeValue::of_bytes(v).to_java_string());
        } else {
            b.field_str(human, "");
        }
    };
    b.start_object(Some("breakers"));
    for s in breakers {
        b.start_object(Some(&s.name));
        bytes(b, "limit_size_in_bytes", "limit_size", s.limit);
        bytes(b, "estimated_size_in_bytes", "estimated_size", s.estimated);
        b.field_f64("overhead", s.overhead);
        b.field_i64("tripped", s.tripped);
        b.end_object();
    }
    b.end_object();
}

pub(crate) fn render_thread_pool(b: &mut XContentBuilder, pools: &[ThreadPoolStats]) {
    b.start_object(Some("thread_pool"));
    for s in pools {
        b.start_object(Some(&s.name));
        for (name, v) in [
            ("threads", i64::from(s.threads)),
            ("queue", i64::from(s.queue)),
            ("active", i64::from(s.active)),
            ("rejected", s.rejected),
            ("largest", i64::from(s.largest)),
            ("completed", s.completed),
        ] {
            if v != -1 {
                b.field_i64(name, v);
            }
        }
        b.end_object();
    }
    b.end_object();
}

fn render_process(b: &mut XContentBuilder, p: &ProcessSection) {
    b.start_object(Some("process"));
    b.field_i64("timestamp", p.timestamp);
    b.field_i64("open_file_descriptors", p.open_file_descriptors);
    b.field_i64("max_file_descriptors", p.max_file_descriptors);
    if let Some((percent, total)) = p.cpu {
        b.start_object(Some("cpu"));
        b.field_i64("percent", i64::from(percent));
        b.human_readable_time_millis("total_in_millis", "total", total);
        b.end_object();
    }
    if let Some(total_virtual) = p.total_virtual {
        b.start_object(Some("mem"));
        b.human_readable_bytes("total_virtual_in_bytes", "total_virtual", total_virtual);
        b.end_object();
    }
    b.end_object();
}

/// FsInfo.Path.toXContent: the figures the probe knows, then the free
/// space each watermark leaves (for the data paths, from the master's
/// disk threshold settings).
fn render_fs_path(b: &mut XContentBuilder, p: &FsPath, watermarks: Option<&DiskWatermarks>) {
    b.start_object(None);
    if let Some(path) = &p.path {
        b.field_str("path", path);
    }
    if let Some(mount) = &p.mount {
        b.field_str("mount", mount);
    }
    if let Some(fs_type) = &p.fs_type {
        b.field_str("type", fs_type);
    }
    if p.total != -1 {
        b.human_readable_bytes("total_in_bytes", "total", p.total);
    }
    if p.free != -1 {
        b.human_readable_bytes("free_in_bytes", "free", p.free);
    }
    if p.available != -1 {
        b.human_readable_bytes("available_in_bytes", "available", p.available);
    }
    if let Some(w) = watermarks.filter(|_| p.total != -1) {
        for (raw, readable, stage) in [
            ("low_watermark_free_space_in_bytes", "low_watermark_free_space", &w.low),
            ("high_watermark_free_space_in_bytes", "high_watermark_free_space", &w.high),
            ("flood_stage_free_space_in_bytes", "flood_stage_free_space", &w.flood_stage),
        ] {
            b.human_readable_bytes(raw, readable, stage.free_bytes_threshold(p.total));
        }
    }
    b.end_object();
}

/// FsInfo.addLong: unknown (-1) figures add as nothing.
fn add_long(current: i64, other: i64) -> i64 {
    match (current, other) {
        (-1, -1) => 0,
        (-1, o) => o,
        (c, -1) => c,
        (c, o) => c.saturating_add(o),
    }
}

/// FsInfo.toXContent: the total over the distinct mounts, then each path
/// (no io_stats: DIVERGENCES D-0034).
/// FsInfo.getTotal
pub(crate) fn fs_total(fs: &FsSection) -> FsPath {
    let mut total = FsPath { path: None, mount: None, fs_type: None, total: -1, free: -1, available: -1 };
    let mut seen_devices: Vec<&str> = Vec::new();
    for p in &fs.paths {
        if let Some(mount) = &p.mount {
            if seen_devices.contains(&mount.as_str()) {
                // already added numbers for this device
                continue;
            }
            seen_devices.push(mount);
        }
        total.total = add_long(total.total, p.total);
        total.free = add_long(total.free, p.free);
        total.available = add_long(total.available, p.available);
    }
    total
}

/// FsInfo.Path.add: a path's figures added into a total (FsProbe
/// adjusting an overflow to Long.MAX_VALUE)
pub(crate) fn add_fs_path(total: &FsPath, p: &FsPath) -> FsPath {
    let adjust = |bytes: i64| if bytes < 0 { i64::MAX } else { bytes };
    FsPath {
        path: total.path.clone(),
        mount: total.mount.clone(),
        fs_type: total.fs_type.clone(),
        total: adjust(add_long(total.total, p.total)),
        free: adjust(add_long(total.free, p.free)),
        available: adjust(add_long(total.available, p.available)),
    }
}

/// ClusterFsStatsDeduplicator.getTotal: the total added into a new path
/// (figures nothing added to are zero), then FsInfo.Path.toXContent
pub(crate) fn render_fs_total(b: &mut XContentBuilder, total: &FsPath) {
    let empty = FsPath { path: None, mount: None, fs_type: None, total: -1, free: -1, available: -1 };
    render_fs_path(b, &add_fs_path(&empty, total), None);
}

fn render_fs(b: &mut XContentBuilder, fs: &FsSection, watermarks: &DiskWatermarks) {
    let total = fs_total(fs);
    b.start_object(Some("fs"));
    b.field_i64("timestamp", fs.timestamp);
    b.field_name("total");
    render_fs_path(b, &total, None);
    b.start_array("data");
    for p in &fs.paths {
        render_fs_path(b, p, Some(watermarks));
    }
    b.end_array();
    if let Some(io) = &fs.io_stats {
        // IoStats.toXContent: nothing without devices
        b.start_object(Some("io_stats"));
        if !io.devices.is_empty() {
            // DeviceStats: a figure is -1 without a previous sample
            let delta = |current: i64, previous: i64| if previous == -1 { -1 } else { current - previous };
            b.start_array("devices");
            for d in &io.devices {
                let c = &d.counters;
                b.start_object(None);
                b.field_str("device_name", &d.device_name);
                let operations = if c[1] == -1 || c[3] == -1 { -1 } else { (c[0] - c[1]) + (c[2] - c[3]) };
                b.field_i64("operations", operations);
                b.field_i64("read_operations", delta(c[0], c[1]));
                b.field_i64("write_operations", delta(c[2], c[3]));
                b.field_i64("read_kilobytes", if c[5] == -1 { -1 } else { (c[4] - c[5]) / 2 });
                b.field_i64("write_kilobytes", if c[7] == -1 { -1 } else { (c[6] - c[7]) / 2 });
                b.field_i64("io_time_in_millis", delta(c[8], c[9]));
                b.end_object();
            }
            b.end_array();
            b.start_object(Some("total"));
            b.field_i64("operations", io.total_operations);
            b.field_i64("read_operations", io.total_read_operations);
            b.field_i64("write_operations", io.total_write_operations);
            b.field_i64("read_kilobytes", io.total_read_kilobytes);
            b.field_i64("write_kilobytes", io.total_write_kilobytes);
            b.field_i64("io_time_in_millis", io.total_io_time_millis);
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_joined_node_s_statistics_render_in_es_s_section_order() {
        let bytes = include_bytes!("../../es-transport/testdata/node_stats_response.bin");
        let a = NodeStatsAnswer::read(bytes, es_transport::version::TransportVersion::current()).unwrap();
        let r = StatsRequest {
            node_ids: vec!["_all".into()],
            metrics: METRICS.iter().copied().collect(),
            indices: CommonStatsFlags::from_flags(&[Flag::Docs]),
            level: Level::Node,
        };
        let mut b = XContentBuilder::new(true);
        b.start_object(None);
        let indices = a.indices.as_ref().map(|i| joined_indices("es3", i).unwrap());
        // es3 is a data node: an entry in this master's allocations
        let figures = NodeFigures { node_id: a.node.id.clone(), assigned: 1, shards: 1, disk_bytes: 300 };
        render_joined(&mut b, &a, indices.as_ref(), &r, &DiskWatermarks::default(), Some(&figures));
        b.end_object();
        let out = b.into_string();
        let doc: serde_json::Value = serde_json::from_str(&out).unwrap();
        let node = doc.as_object().unwrap().values().next().unwrap().as_object().unwrap();
        let keys: Vec<&str> = node.keys().map(String::as_str).collect();
        let sections: Vec<&str> = keys.iter().copied().skip_while(|k| *k != "indices").collect();
        // the script cache comes with the script statistics
        assert_eq!(
            sections,
            [
                "indices", "os", "process", "jvm", "thread_pool", "fs", "transport", "http", "breakers", "script",
                "discovery", "ingest", "adaptive_selection", "script_cache", "indexing_pressure", "repositories", "allocations"
            ]
        );
        assert_eq!(node["name"], "es3");
        assert_eq!(node["jvm"]["mem"]["heap_max_in_bytes"], 536870912);
        assert_eq!(node["jvm"]["mem"]["heap_max"], "512mb");
        let collectors: Vec<&String> = node["jvm"]["gc"]["collectors"].as_object().unwrap().keys().collect();
        assert_eq!(collectors, ["young", "G1 Concurrent GC", "old"]);
        // this master's watermarks on every data path
        assert!(node["fs"]["data"][0].get("low_watermark_free_space_in_bytes").is_some());
        assert_eq!((&node["allocations"]["shards"], &node["allocations"]["current_disk_usage_in_bytes"]), (&serde_json::json!(1), &serde_json::json!(300)));
    }

    #[test]
    fn watermarks_follow_the_headroom_on_large_disks() {
        // a 1.8tb disk: the low and high headrooms bound the free space;
        // 5% of it is less than the flood stage's 100gb headroom
        const GB: i64 = 1024 * 1024 * 1024;
        let w = DiskWatermarks::default();
        let total = 2_000_381_014_016;
        assert_eq!(w.low.free_bytes_threshold(total), 200 * GB);
        assert_eq!(w.high.free_bytes_threshold(total), 150 * GB);
        assert_eq!(w.flood_stage.free_bytes_threshold(total), 100_019_050_700);
        // a 100gb disk: the percentages do (ceil of the used share)
        let small = 100 * GB + 1;
        assert_eq!(w.low.free_bytes_threshold(small), small - (small as f64 * 0.85).ceil() as i64);
        assert_eq!(w.flood_stage.free_bytes_threshold(100), 5);
    }

    #[test]
    fn levels_parse_case_insensitively() {
        assert_eq!(Level::of("INDICES").unwrap(), Level::Indices);
        assert_eq!(
            Level::of("cluster").unwrap_err().reason,
            "level parameter must be one of [node] or [indices] or [shards] but was [cluster]"
        );
    }

    #[test]
    fn unknown_figures_add_as_nothing() {
        assert_eq!(add_long(-1, -1), 0);
        assert_eq!(add_long(-1, 7), 7);
        assert_eq!(add_long(5, 7), 12);
    }
}
