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
//
// GET /_nodes[/{nodeId}]/stats[/{metric}[/{index_metric}]]: the statistics
// of this node. The sections it reports: indices (at the node, indices or
// shards level), os, process, thread_pool (the work done under each pool's
// name, DIVERGENCES D-0069), fs, transport (es_transport::stats),
// breakers (D-0070), repositories (none
// can be registered) and allocations. The other metrics are accepted and
// their sections left out: the node has no JVM, no
// scripting, no ingest pipelines, no adaptive replica selection and no
// indexing pressure accounting, and keeps no HTTP
// connection or cluster coordination statistics (DIVERGENCES D-0034).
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
use crate::cat_allocation::{allocation_figures, AllocationFigures};
use crate::fs_probe::{file_store_names, fs_info};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::nodes_info::resolve_nodes;
use crate::os_probe::{calculate_percentage, os_stats, process_stats, used, OsStats, ProcessStats};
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

/// FsInfo.Path of a data path.
#[derive(Clone, Debug)]
struct FsDataPath {
    path: String,
    mount: Option<String>,
    fs_type: Option<String>,
    total: i64,
    free: i64,
    available: i64,
}

/// FsInfo
#[derive(Clone, Debug)]
struct FsStats {
    timestamp: i64,
    paths: Vec<FsDataPath>,
}

static FS_CACHE: Mutex<Option<(Instant, FsStats)>> = Mutex::new(None);

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// FsService.stats: FsProbe.stats over the data paths, refreshed at most
/// once a second.
fn fs_stats(data_path: Option<&Path>) -> FsStats {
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
        paths.push(FsDataPath {
            path: path.display().to_string(),
            mount: names.mount,
            fs_type: names.fs_type,
            total: space.map_or(-1, |s| s.total),
            free: space.map_or(-1, |s| s.free),
            available: space.map_or(-1, |s| s.available),
        });
    }
    let stats = FsStats { timestamp: now_millis(), paths };
    *guard = Some((Instant::now(), stats.clone()));
    stats
}


/// The statistics of the node, gathered before any of them is rendered.
struct NodeStatsData {
    timestamp: i64,
    indices: Option<NodeIndicesStats>,
    os: Option<OsStats>,
    process: Option<ProcessStats>,
    fs: Option<FsStats>,
    allocations: Option<AllocationFigures>,
    /// the registered repositories' names
    repositories: Option<Vec<String>>,
    thread_pool: Option<Vec<crate::thread_pool::PoolStats>>,
    breakers: Option<Vec<es_index::breaker::BreakerStats>>,
}

/// NodeService.stats with the request's flags, then the master's
/// allocation statistics (TransportNodesStatsAction).
fn gather(node: &Node, r: &StatsRequest) -> Result<NodeStatsData, EsException> {
    let timestamp = now_millis();
    let indices = if r.indices.any_set() { Some(node.indices_service()?.node_indices_stats(&r.indices)?) } else { None };
    let os = r.metrics.contains("os").then(os_stats);
    let process = r.metrics.contains("process").then(process_stats);
    let fs = r.metrics.contains("fs").then(|| fs_stats(node.indices_service().ok().map(|i| i.data_path())));
    let allocations =
        if r.metrics.contains("allocations") { Some(allocation_figures(node.indices_service()?)?) } else { None };
    let repositories = if r.metrics.contains("repositories") {
        Some(crate::repositories::repository_names(node)?.into_iter().map(|(n, _)| n).collect())
    } else {
        None
    };
    let thread_pool = r.metrics.contains("thread_pool").then(|| node.thread_pools.stats());
    let breakers = r.metrics.contains("breaker").then(|| es_index::breaker::service().stats());
    Ok(NodeStatsData { timestamp, indices, os, process, fs, allocations, repositories, thread_pool, breakers })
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
    use es_transport::node_stats as wire;
    let wants = |m: &str| r.metrics.contains(&m);
    let timestamp = now_millis();
    let indices = if r.flags.any_set() {
        if r.include_shards_stats {
            return Err(EsException::not_supported(
                "node statistics by index or shard (level=indices or level=shards) over the transport protocol are not supported yet",
            ));
        }
        Some(node.indices_service()?.node_indices_stats(&r.flags)?)
    } else {
        None
    };
    let copies: Vec<(String, String)> =
        indices.iter().flat_map(|i| i.by_shard.iter().map(|s| (s.name.clone(), s.uuid.clone()))).collect();
    let os = wants("os").then(|| {
        let o = os_stats();
        wire::OsStats {
            timestamp: o.timestamp,
            cpu_percent: o.cpu_percent,
            load_average: o.load_average,
            available_processors: o.available_processors,
            mem_total: o.mem_total,
            mem_adjusted_total: o.mem_adjusted_total,
            mem_free: o.mem_free,
            swap_total: o.swap_total,
            swap_free: o.swap_free,
        }
    });
    let process = wants("process").then(|| {
        let p = process_stats();
        wire::ProcessStats {
            timestamp: p.timestamp,
            open_file_descriptors: p.open_file_descriptors,
            max_file_descriptors: p.max_file_descriptors,
            cpu_percent: p.cpu_percent,
            cpu_total_millis: p.cpu_total_millis,
            total_virtual: p.total_virtual,
        }
    });
    let thread_pool = wants("thread_pool").then(|| {
        node.thread_pools
            .stats()
            .iter()
            .map(|p| wire::ThreadPoolStats {
                name: p.name.to_string(),
                threads: p.threads as i32,
                queue: p.queue as i32,
                active: p.active as i32,
                rejected: p.rejected,
                largest: p.largest as i32,
                completed: p.completed,
            })
            .collect()
    });
    let fs = wants("fs").then(|| {
        let f = fs_stats(node.indices_service().ok().map(|i| i.data_path()));
        wire::FsStats {
            timestamp: f.timestamp,
            paths: f
                .paths
                .iter()
                .map(|p| wire::FsPath {
                    path: Some(p.path.clone()),
                    mount: p.mount.clone(),
                    fs_type: p.fs_type.clone(),
                    total: p.total,
                    free: p.free,
                    available: p.available,
                })
                .collect(),
        }
    });
    let breakers = wants("breaker").then(|| {
        es_index::breaker::service()
            .stats()
            .iter()
            .map(|b| wire::BreakerStats {
                name: b.name.to_string(),
                limit: b.limit,
                estimated: b.estimated,
                overhead: b.overhead,
                tripped: b.tripped,
            })
            .collect()
    });
    let stats = wire::NodeStats {
        node: local,
        timestamp,
        indices: indices.as_ref().map(|i| wire::IndicesStats { stats: &i.stats, by_index: &i.by_index, indices: &copies }),
        os,
        process,
        thread_pool,
        fs,
        breakers,
        script: wants("script"),
    };
    let mut out = es_codec::stream::StreamOut::new();
    stats.write(&mut out, version);
    Ok(out.into_bytes())
}

/// GET /_nodes[/{nodeId}]/stats[/{metric}[/{index_metric}]]
pub fn nodes_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = parse_request(req)?;
    req.finish_prepare()?;
    let data = if resolve_nodes(&node.local, &r.node_ids)? { Some(gather(node, &r)?) } else { None };
    let human = req.human();
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    let n = i64::from(data.is_some());
    b.start_object(Some("_nodes"));
    b.field_i64("total", n);
    b.field_i64("successful", n);
    b.field_i64("failed", 0);
    b.end_object();
    b.field_str("cluster_name", &node.settings.cluster_name);
    b.start_object(Some("nodes"));
    if let Some(data) = &data {
        render_node(&mut b, node, &r, data);
    }
    b.end_object();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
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
        // Coordinator.stats: the master's update queue and applier
        if let Ok(indices) = node.indices_service() {
            indices.discovery_xcontent(b);
        }
    }
    if r.metrics.contains("ingest") {
        crate::cluster_info::render_ingest(b, &crate::cluster_info::pipeline_ids(node));
    }
    if r.metrics.contains("indexing_pressure") {
        es_index::indexing_pressure::service().stats().to_xcontent(b);
    }
    if r.metrics.contains("repositories") {
        // RepositoriesStats: one entry per registered repository
        crate::repositories::render_repositories_stats(b, data.repositories.as_deref().unwrap_or_default());
    }
    if let Some(a) = &data.allocations {
        // NodeAllocationStats: every copy where the desired balance wants
        // it; no write load forecaster
        b.start_object(Some("allocations"));
        b.field_i64("shards", i64::from(a.shards));
        b.field_i64("undesired_shards", 0);
        b.field_f64("forecasted_ingest_load", 0.0);
        b.human_readable_bytes("forecasted_disk_usage_in_bytes", "forecasted_disk_usage", a.store_bytes);
        b.human_readable_bytes("current_disk_usage_in_bytes", "current_disk_usage", a.store_bytes);
        b.end_object();
    }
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
fn render_os(b: &mut XContentBuilder, os: &OsStats) {
    b.start_object(Some("os"));
    b.field_i64("timestamp", os.timestamp);
    b.start_object(Some("cpu"));
    b.field_i64("percent", i64::from(os.cpu_percent));
    if let Some(load) = os.load_average.filter(|l| l.iter().any(|v| *v != -1.0)) {
        b.start_object(Some("load_average"));
        for (name, value) in [("1m", load[0]), ("5m", load[1]), ("15m", load[2])] {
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
fn render_breakers(b: &mut XContentBuilder, breakers: &[es_index::breaker::BreakerStats]) {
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
        b.start_object(Some(s.name));
        bytes(b, "limit_size_in_bytes", "limit_size", s.limit);
        bytes(b, "estimated_size_in_bytes", "estimated_size", s.estimated);
        b.field_f64("overhead", s.overhead);
        b.field_i64("tripped", s.tripped);
        b.end_object();
    }
    b.end_object();
}

pub(crate) fn render_thread_pool(b: &mut XContentBuilder, pools: &[crate::thread_pool::PoolStats]) {
    b.start_object(Some("thread_pool"));
    for s in pools {
        b.start_object(Some(s.name));
        for (name, v) in [
            ("threads", s.threads),
            ("queue", s.queue),
            ("active", s.active),
            ("rejected", s.rejected),
            ("largest", s.largest),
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

fn render_process(b: &mut XContentBuilder, p: &ProcessStats) {
    b.start_object(Some("process"));
    b.field_i64("timestamp", p.timestamp);
    b.field_i64("open_file_descriptors", p.open_file_descriptors);
    b.field_i64("max_file_descriptors", p.max_file_descriptors);
    b.start_object(Some("cpu"));
    b.field_i64("percent", i64::from(p.cpu_percent));
    b.human_readable_time_millis("total_in_millis", "total", p.cpu_total_millis);
    b.end_object();
    b.start_object(Some("mem"));
    b.human_readable_bytes("total_virtual_in_bytes", "total_virtual", p.total_virtual);
    b.end_object();
    b.end_object();
}

/// FsInfo.Path.toXContent: the figures the probe knows, then the free
/// space each watermark leaves (for the data paths, from the master's
/// disk threshold settings).
fn render_fs_path(b: &mut XContentBuilder, p: &FsDataPath, watermarks: Option<&DiskWatermarks>) {
    b.start_object(None);
    if !p.path.is_empty() {
        b.field_str("path", &p.path);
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
fn fs_total(fs: &FsStats) -> FsDataPath {
    let mut total = FsDataPath { path: String::new(), mount: None, fs_type: None, total: -1, free: -1, available: -1 };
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

/// ClusterStatsNodes: the total of the node's data paths (FsInfo.Path
/// add of each answering node's total; nothing answering, none).
pub(crate) fn render_cluster_fs_total(b: &mut XContentBuilder, data_path: Option<&Path>, answers: bool) {
    let total = if answers {
        fs_total(&fs_stats(data_path))
    } else {
        FsDataPath { path: String::new(), mount: None, fs_type: None, total: -1, free: -1, available: -1 }
    };
    render_fs_path(b, &total, None);
}

fn render_fs(b: &mut XContentBuilder, fs: &FsStats, watermarks: &DiskWatermarks) {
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
    b.end_object();
}

#[cfg(test)]
mod tests {
    use super::*;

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
