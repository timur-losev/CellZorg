// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestClusterStatsAction.java (prepareRequest)
//   rest/action/RestActions.java (nodesResponseToXContent, buildNodesHeader)
//   action/admin/cluster/stats/TransportClusterStatsAction.java (nodeOperation,
//     SHARD_STATS_FLAGS, newResponseAsync, AdditionalStats)
//   action/admin/cluster/stats/{ClusterStatsResponse,ClusterStatsIndices,
//     ClusterStatsNodes,MappingStats,MappingVisitor,AnalysisStats,VersionStats,
//     IndexFeatureStats,FieldStats,DenseVectorFieldStats,RuntimeFieldStats,
//     FieldScriptStats,SynonymsStats,CCSTelemetrySnapshot,LongMetric,
//     RepositoryUsageStats}.java
//   cluster/ClusterSnapshotStats.java (of, toXContent, PerRepositoryStats.toXContent)
//   cluster/SnapshotsInProgress.java (ShardState)
//   action/admin/cluster/stats/TransportRemoteClusterStatsAction.java,
//     TransportClusterStatsAction.java (RemoteStatsFanout)
//   repositories/RepositoriesService.java (getUsageStats)
//   repositories/blobstore/BlobStoreRepository.java (getUsageFeatures)
//   cluster/node/DiscoveryNodeRole.java (the built-in roles)
//   index/stats/IndexingPressureStats.java (toXContent)
//   monitor/os/OsStats.java (Mem.toXContent)
//
// `GET /_cluster/stats[/nodes/{nodeId}]` on this one-node cluster: the
// node answers its part (its shards' statistics, what its node info and
// stats report, its search usage) unless the node filter leaves it out,
// and the response adds what the cluster state gives (the mapping,
// analysis and version statistics, the snapshots in progress).
//
// What this node reports of itself follows the node info and stats APIs
// (DIVERGENCES D-0054, as D-0034): no JVM (no jvm versions, zero heap, threads and
// uptime), no plugins, no network module types (no transport layer; the
// HTTP server is not a pluggable type), no ingest pipelines (none can be
// stored), no indexing pressure accounting (zero, as for a node without
// it). Snapshot operations run to their end within their request: each
// registered repository is reported with no operation in progress (its
// oldest start time the current time), and by its type's usage (read_only
// or read_write, and count). The cross-cluster search telemetry is the
// node's (ccs_telemetry.rs); `include_remotes` asks each registered remote
// cluster for its statistics (cluster:monitor/stats/remote), which this
// node also answers for a cluster that has it as a remote cluster.
//
// The analysis statistics visit the indices in name order; Elasticsearch
// visits them in the order of the cluster state's index map, which only
// matters when one index names a custom analysis component like a
// built-in one another index uses (DIVERGENCES D-0052). The mapping size
// is the length of the compressed mappings, compressed here as D-0005
// describes.

use std::collections::{BTreeMap, BTreeSet};

use core_codec_lucene::java_hash::JavaHashSet;
use es_codec::index_metadata::{IndexMetadata, SettingValue};
use es_index::errors::EsException;
use es_index::stats::{
    CommonStatsFlags, CompletionStats, DenseVectorStats, DocsStats, FieldDataStats, Flag, JavaHashMap, QueryCacheStats,
    SegmentsStats, SparseVectorStats, StatsParams, StoreStats, XContentBuilder,
};
use serde_json::Value;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::nodes_info::resolve_nodes;
use crate::os_probe::{calculate_percentage, os_stats, process_stats, used};
use crate::rest::RestRequest;

/// DiscoveryNodeRole.roles(): every role the server defines.
const ALL_ROLES: [&str; 14] = [
    "data",
    "data_cold",
    "data_content",
    "data_frozen",
    "data_hot",
    "data_warm",
    "index",
    "ingest",
    "master",
    "ml",
    "remote_cluster_client",
    "search",
    "transform",
    "voting_only",
];

/// GET /_cluster/stats, GET /_cluster/stats/nodes/{nodeId}
pub fn cluster_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let include_remotes = req.param_as_bool("include_remotes", false)?;
    let node_ids = req.param("nodeId").map(|n| split_string_by_comma(&n)).unwrap_or_default();
    let _timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let indices = node.indices_service()?;
    if !node.statics.is_empty() || !indices.foreign().is_empty() {
        return Err(EsException::not_supported(
            "cluster statistics of indices served read-only from their directory are not supported yet",
        ));
    }
    let answers = resolve_nodes(&node.local, &node_ids)?;
    let services = indices.all();
    let mut metadata: Vec<IndexMetadata> = services.iter().map(|s| s.metadata()).collect();
    metadata.sort_by(|a, b| a.name.cmp(&b.name));

    let human = req.human();
    let params = StatsParams { human, include_off_heap: false, include_per_field_stats: false, include_auto_calibration: false };
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    let n = i64::from(answers);
    b.start_object(Some("_nodes"));
    b.field_i64("total", n);
    b.field_i64("successful", n);
    b.field_i64("failed", 0);
    b.end_object();
    b.field_str("cluster_name", &node.settings.cluster_name);
    b.field_str("cluster_uuid", &indices.cluster_uuid());
    b.field_i64("timestamp", now_millis());
    // only the master node's answer carries the status
    if answers {
        b.field_str("status", crate::health::cluster_health_summary(node).status);
    }

    // the node's shards: every started copy of each index
    let flags = CommonStatsFlags {
        flags: [
            Flag::Docs,
            Flag::Store,
            Flag::FieldData,
            Flag::QueryCache,
            Flag::Completion,
            Flag::Segments,
            Flag::DenseVector,
            Flag::SparseVector,
        ]
        .into_iter()
        .collect(),
        ..CommonStatsFlags::none()
    };
    let mut shards: Vec<(String, Vec<es_index::stats::ShardStats>)> = Vec::new();
    if answers {
        for svc in &services {
            let stats = svc.shard_stats(&flags)?;
            if !stats.is_empty() {
                shards.push((svc.name().to_string(), stats.into_iter().map(|(_, s)| s).collect()));
            }
        }
    }

    b.start_object(Some("indices"));
    indices_section(&mut b, &params, &shards, &metadata, node, answers);
    b.end_object();
    b.start_object(Some("nodes"));
    nodes_section(&mut b, node, answers);
    b.end_object();
    // ClusterSnapshotStats: no snapshot, deletion or cleanup in progress;
    // each registered repository in the metadata's order
    let repositories = node.indices_service()?.repositories()?;
    let now = now_millis();
    b.start_object(Some("snapshots"));
    b.start_object(Some("current_counts"));
    for k in ["snapshots", "shard_snapshots", "snapshot_deletions", "concurrent_operations", "cleanups"] {
        b.field_i64(k, 0);
    }
    b.end_object();
    b.start_object(Some("repositories"));
    for repository in &repositories {
        b.start_object(Some(&repository.name));
        b.field_str("type", &repository.repo_type);
        b.start_object(Some("current_counts"));
        for k in ["snapshots", "clones", "finalizations", "deletions", "snapshot_deletions", "active_deletions"] {
            b.field_i64(k, 0);
        }
        b.start_object(Some("shards"));
        for k in ["total", "complete", "incomplete"] {
            b.field_i64(k, 0);
        }
        // SnapshotsInProgress.ShardState, in declaration order (EnumMap)
        b.start_object(Some("states"));
        for k in ["INIT", "SUCCESS", "FAILED", "ABORTED", "MISSING", "WAITING", "QUEUED", "PAUSED_FOR_NODE_REMOVAL"] {
            b.field_i64(k, 0);
        }
        b.end_object();
        b.end_object();
        b.end_object();
        crate::recovery::timestamp_fields(&mut b, "oldest_start_time_millis", "oldest_start_time", now);
        b.end_object();
    }
    b.end_object();
    b.end_object();
    // RepositoryUsageStats: per type (a HashMap), the count and the
    // read_only or read_write features (Map.copyOf: an order that varies
    // per JVM; written here as the features, then the count)
    b.start_object(Some("repositories"));
    let mut types: Vec<&str> = Vec::new();
    for r in &repositories {
        if !types.contains(&r.repo_type.as_str()) {
            types.push(&r.repo_type);
        }
    }
    for i in core_codec_lucene::java_hash::hash_map_order(&types) {
        let of_type: Vec<_> = repositories.iter().filter(|r| r.repo_type == types[i]).collect();
        let read_only = of_type.iter().filter(|r| es_index::repositories_metadata::is_read_only(&r.settings)).count() as i64;
        let read_write = of_type.len() as i64 - read_only;
        b.start_object(Some(types[i]));
        if read_write > 0 {
            b.field_i64("read_write", read_write);
        }
        if read_only > 0 {
            b.field_i64("read_only", read_only);
        }
        b.field_i64("count", of_type.len() as i64);
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("ccs"));
    if include_remotes {
        remote_clusters_stats(&mut b, node);
    }
    // the answering node's telemetry added into an empty snapshot
    b.start_object(Some("_search"));
    if answers {
        node.ccs_usage.to_xcontent(&mut b);
    } else {
        crate::ccs_telemetry::CcsUsageTelemetry::default().to_xcontent(&mut b);
    }
    b.end_object();
    b.end_object();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// ClusterStatsResponse.RemoteClusterStats of each registered remote
/// cluster (RemoteStatsFanout): the static part from its settings, the
/// rest from its answer to cluster:monitor/stats/remote, "unavailable"
/// when it gives none; in the ConcurrentHashMap's order.
fn remote_clusters_stats(b: &mut XContentBuilder, node: &Node) {
    use es_transport::remote::Mode;
    use es_transport::remote_cluster_stats::{RemoteClusterStatsRequest, RemoteClusterStatsResponse, ACTION_NAME};
    let aliases = node.remote_clusters.aliases();
    let parent_task = crate::tasks::current().map(|t| (node.local.id.clone(), t.id));
    let ask = |alias: &str| -> Option<RemoteClusterStatsResponse> {
        // RECONNECT_IF_DISCONNECTED; a failure is logged and leaves the
        // cluster unavailable
        let cluster = node.remote_clusters.get(alias)?;
        cluster.ensure_connected().ok()?;
        let connection = cluster.any_connection().ok()?;
        let mut out = es_codec::stream::StreamOut::new();
        RemoteClusterStatsRequest { parent_task: parent_task.clone() }.write(&mut out);
        let reply = connection.request(ACTION_NAME, &out.into_bytes(), std::time::Duration::MAX).ok()?;
        let mut input = es_codec::stream::StreamIn::new(&reply);
        RemoteClusterStatsResponse::read(&mut input).ok()
    };
    let answers: Vec<Option<RemoteClusterStatsResponse>> = std::thread::scope(|scope| {
        let handles: Vec<_> = aliases
            .iter()
            .map(|alias| {
                let ask = &ask;
                std::thread::Builder::new()
                    .name("search_coordination".into())
                    .spawn_scoped(scope, move || ask(alias))
                    .expect("thread")
            })
            .collect();
        handles.into_iter().map(|h| h.join().ok().flatten()).collect()
    });
    b.start_object(Some("clusters"));
    for i in crate::remote_clusters::concurrent_hash_map_order(&aliases) {
        let alias = &aliases[i];
        let Some(cluster) = node.remote_clusters.get(alias) else { continue };
        let info = cluster.info();
        b.start_object(Some(alias));
        let answer = answers[i].as_ref();
        b.field_str("cluster_uuid", answer.map_or("unavailable", |a| a.cluster_uuid.as_str()));
        b.field_str("mode", match info.mode {
            Mode::Sniff { .. } => "sniff",
            Mode::Proxy { .. } => "proxy",
        });
        b.field_bool("skip_unavailable", info.skip_unavailable);
        b.field_str("transport.compress", &crate::remote_clusters::compression(node, alias));
        b.field_str("status", answer.map_or("unavailable", |a| a.status.name()));
        b.start_array("version");
        for v in answer.map(|a| a.versions.as_slice()).unwrap_or_default() {
            b.value_str(v);
        }
        b.end_array();
        let n = |f: fn(&RemoteClusterStatsResponse) -> i64| answer.map_or(0, f);
        b.field_i64("nodes_count", n(|a| a.nodes_count));
        b.field_i64("shards_count", n(|a| a.shards_count));
        b.field_i64("indices_count", n(|a| a.indices_count));
        b.human_readable_bytes("indices_total_size_in_bytes", "indices_total_size", n(|a| a.indices_bytes));
        b.human_readable_bytes("max_heap_in_bytes", "max_heap", n(|a| a.heap_bytes));
        b.human_readable_bytes("mem_total_in_bytes", "mem_total", n(|a| a.mem_bytes));
        b.end_object();
    }
    b.end_object();
}

/// The handler of cluster:monitor/stats/remote for the transport server
/// (TransportRemoteClusterStatsAction): this cluster's statistics, as a
/// remote cluster's coordinator asks for them.
pub fn remote_stats_handler(node: std::sync::Arc<Node>) -> es_transport::server::RequestHandler {
    use es_transport::exception::{from_es_exception, WireException};
    use es_transport::remote_cluster_stats::{RemoteClusterStatsRequest, ACTION_NAME};
    std::sync::Arc::new(move |body: &[u8], _version| {
        let mut input = es_codec::stream::StreamIn::new(body);
        RemoteClusterStatsRequest::read(&mut input).map_err(|e| WireException::illegal_state(e.0))?;
        if input.remaining() != 0 {
            return Err(WireException::illegal_state(format!(
                "Message not fully read (request) for action [{ACTION_NAME}], available [{}]",
                input.remaining() - 1
            )));
        }
        let response = remote_stats(&node).map_err(|e| from_es_exception(&e))?;
        let mut out = es_codec::stream::StreamOut::new();
        response.write(&mut out);
        Ok(out.into_bytes())
    })
}

/// ClusterStatsRequest.newRemoteClusterStatsRequest's response, as
/// RemoteClusterStatsResponse takes it: the cluster's UUID and health, the
/// nodes' versions and count, the shards and indices with their store
/// size, the heap (none here, D-0054) and memory.
fn remote_stats(node: &Node) -> Result<es_transport::remote_cluster_stats::RemoteClusterStatsResponse, EsException> {
    use es_transport::remote_cluster_stats::{HealthStatus, RemoteClusterStatsResponse};
    let indices = node.indices_service()?;
    let flags = CommonStatsFlags { flags: [Flag::Store].into_iter().collect(), ..CommonStatsFlags::none() };
    let (mut shards, mut index_count, mut store) = (0i64, 0i64, StoreStats::default());
    for svc in indices.all() {
        let stats = svc.shard_stats(&flags)?;
        if stats.is_empty() {
            continue;
        }
        index_count += 1;
        for (_, s) in stats {
            shards += 1;
            if let Some(x) = &s.common_stats.store {
                store.add(x);
            }
        }
    }
    let status = crate::health::cluster_health_summary(node).status;
    Ok(RemoteClusterStatsResponse {
        cluster_uuid: indices.cluster_uuid(),
        status: HealthStatus::of_name(status).unwrap_or(HealthStatus::Red),
        versions: vec![crate::root::VERSION_NUMBER.to_string()],
        nodes_count: 1,
        shards_count: shards,
        indices_count: index_count,
        indices_bytes: store.size_in_bytes,
        heap_bytes: 0,
        mem_bytes: os_stats().mem_total.max(0),
    })
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

// ----------------------------------------------------------------- indices

/// ClusterStatsIndices.ShardStats: the shard counts of one index, then of
/// the cluster.
#[derive(Default)]
struct ShardCounts {
    indices: i32,
    total: i32,
    primaries: i32,
    min_index_shards: i32,
    max_index_shards: i32,
    min_index_primary_shards: i32,
    max_index_primary_shards: i32,
    min_index_replication: f64,
    total_index_replication: f64,
    max_index_replication: f64,
}

impl ShardCounts {
    fn replication(&self) -> f64 {
        if self.primaries == 0 {
            0.0
        } else {
            f64::from(self.total - self.primaries) / f64::from(self.primaries)
        }
    }

    fn add_index_shard_count(&mut self, index: &ShardCounts) {
        self.indices += 1;
        self.primaries += index.primaries;
        self.total += index.total;
        self.total_index_replication += index.replication();
        if self.indices == 1 {
            self.min_index_primary_shards = index.primaries;
            self.max_index_primary_shards = index.primaries;
            self.min_index_shards = index.total;
            self.max_index_shards = index.total;
            self.min_index_replication = index.replication();
            self.max_index_replication = self.min_index_replication;
        } else {
            self.min_index_shards = self.min_index_shards.min(index.total);
            self.min_index_primary_shards = self.min_index_primary_shards.min(index.primaries);
            self.min_index_replication = self.min_index_replication.min(index.replication());
            self.max_index_shards = self.max_index_shards.max(index.total);
            self.max_index_primary_shards = self.max_index_primary_shards.max(index.primaries);
            self.max_index_replication = self.max_index_replication.max(index.replication());
        }
    }

    fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.start_object(Some("shards"));
        if self.indices > 0 {
            b.field_i64("total", i64::from(self.total));
            b.field_i64("primaries", i64::from(self.primaries));
            b.field_f64("replication", self.replication());
            let indices = f64::from(self.indices);
            b.start_object(Some("index"));
            b.start_object(Some("shards"));
            b.field_i64("min", i64::from(self.min_index_shards));
            b.field_i64("max", i64::from(self.max_index_shards));
            b.field_f64("avg", f64::from(self.total) / indices);
            b.end_object();
            b.start_object(Some("primaries"));
            b.field_i64("min", i64::from(self.min_index_primary_shards));
            b.field_i64("max", i64::from(self.max_index_primary_shards));
            b.field_f64("avg", f64::from(self.primaries) / indices);
            b.end_object();
            b.start_object(Some("replication"));
            b.field_f64("min", self.min_index_replication);
            b.field_f64("max", self.max_index_replication);
            b.field_f64("avg", self.total_index_replication / indices);
            b.end_object();
            b.end_object();
        }
        b.end_object();
    }
}

/// ClusterStatsIndices: built from the node's shards, then toXContent.
fn indices_section(
    b: &mut XContentBuilder,
    params: &StatsParams,
    shards: &[(String, Vec<es_index::stats::ShardStats>)],
    metadata: &[IndexMetadata],
    node: &Node,
    answers: bool,
) {
    let mut docs = DocsStats::default();
    let mut store = StoreStats::default();
    let mut field_data = FieldDataStats::default();
    let mut query_cache = QueryCacheStats::default();
    let mut completion = CompletionStats::default();
    let mut segments = SegmentsStats::default();
    let mut dense = DenseVectorStats::default();
    let mut sparse = SparseVectorStats::default();
    let mut counts = ShardCounts::default();
    for (_, copies) in shards {
        let mut index = ShardCounts::default();
        for s in copies {
            index.total += 1;
            let c = &s.common_stats;
            if s.shard_routing.primary {
                index.primaries += 1;
                if let Some(d) = &c.docs {
                    docs.add(d);
                }
                if let Some(d) = &c.dense_vector_stats {
                    dense.add(d);
                }
                if let Some(d) = &c.sparse_vector_stats {
                    sparse.add(d);
                }
            }
            if let Some(x) = &c.store {
                store.add(x);
            }
            if let Some(x) = &c.field_data {
                field_data.add(x);
            }
            if let Some(x) = &c.query_cache {
                query_cache.add(x);
            }
            if let Some(x) = &c.completion {
                completion.add(x);
            }
            if let Some(x) = &c.segments {
                segments.add(x);
            }
        }
        counts.add_index_shard_count(&index);
    }
    b.field_i64("count", shards.len() as i64);
    counts.to_xcontent(b);
    docs.to_xcontent(b, params);
    store.to_xcontent(b, params);
    field_data.to_xcontent(b, params);
    query_cache.to_xcontent(b, params);
    completion.to_xcontent(b, params);
    segments.to_xcontent(b, params);
    mapping_stats(b, metadata);
    analysis_stats(b, metadata);
    version_stats(b, metadata, shards);
    if answers {
        node.search_usage.cluster_stats().to_xcontent(b);
    } else {
        crate::search_usage::SearchUsageHolder::new().cluster_stats().to_xcontent(b);
    }
    dense.to_xcontent(b, params);
    sparse.to_xcontent(b, params);
}

/// MappingMetadata.getSourceAsMap: the mapping under its type.
fn source_as_map(mapping: &[u8]) -> Option<serde_json::Map<String, Value>> {
    let v: Value = serde_json::from_slice(mapping).ok()?;
    let mut map = v.as_object()?.clone();
    if map.len() == 1 && map.contains_key("_doc") {
        map = map.get("_doc")?.as_object()?.clone();
    }
    Some(map)
}

/// MappingVisitor.visitMapping: each field of `properties`, the objects
/// below it, and each multi-field.
fn visit_mapping(mapping: &serde_json::Map<String, Value>, path: &str, f: &mut dyn FnMut(&str, &serde_json::Map<String, Value>)) {
    let Some(Value::Object(properties)) = mapping.get("properties") else { return };
    for (name, v) in properties {
        let Value::Object(field) = v else { continue };
        let prefix = format!("{path}{name}");
        f(&prefix, field);
        visit_mapping(field, &format!("{prefix}."), f);
        if let Some(Value::Object(fields)) = field.get("fields") {
            for (sub, v2) in fields {
                if let Value::Object(m) = v2 {
                    f(&format!("{prefix}.{sub}"), m);
                }
            }
        }
    }
}

/// Object.toString of a mapping value.
fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// FieldScriptStats
#[derive(Default)]
struct ScriptStats {
    max_lines: i64,
    total_lines: i64,
    max_chars: i64,
    total_chars: i64,
    max_source: i64,
    total_source: i64,
    max_doc: i64,
    total_doc: i64,
}

impl ScriptStats {
    /// MappingStats.updateScriptParams
    fn update(&mut self, source: &str, count: i64) {
        // String.length (UTF-16 units), String.lines().count()
        let chars = source.encode_utf16().count() as i64;
        let lines = java_line_count(source);
        let doc = count_doc_usages(source);
        let src = source.matches("params._source").count() as i64;
        self.max_chars = self.max_chars.max(chars);
        self.total_chars += chars * count;
        self.max_lines = self.max_lines.max(lines);
        self.total_lines += lines * count;
        self.total_source += src * count;
        self.max_source = self.max_source.max(src);
        self.total_doc += doc * count;
        self.max_doc = self.max_doc.max(doc);
    }

    fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.field_i64("lines_max", self.max_lines);
        b.field_i64("lines_total", self.total_lines);
        b.field_i64("chars_max", self.max_chars);
        b.field_i64("chars_total", self.total_chars);
        b.field_i64("source_max", self.max_source);
        b.field_i64("source_total", self.total_source);
        b.field_i64("doc_max", self.max_doc);
        b.field_i64("doc_total", self.total_doc);
    }
}

/// String.lines().count(): lines end at \n, \r or \r\n; an empty last
/// line is no line.
fn java_line_count(s: &str) -> i64 {
    let mut count = 0;
    let mut rest = s;
    while !rest.is_empty() {
        count += 1;
        match rest.find(['\n', '\r']) {
            Some(i) => {
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
            }
            None => break,
        }
    }
    count
}

/// Occurrences of `doc[\[.]`.
fn count_doc_usages(s: &str) -> i64 {
    s.match_indices("doc").filter(|(i, _)| matches!(s.as_bytes().get(i + 3), Some(b'[') | Some(b'.'))).count() as i64
}

/// FieldStats, DenseVectorFieldStats
#[derive(Default)]
struct FieldTypeStats {
    count: i64,
    index_count: i64,
    script_count: i64,
    script_langs: JavaHashSet,
    script: ScriptStats,
    /// a dense_vector's: index type, similarity and element type counts
    dense: Option<DenseFieldStats>,
}

struct DenseFieldStats {
    index_types: JavaHashMap<i64>,
    similarities: JavaHashMap<i64>,
    element_types: JavaHashMap<i64>,
    indexed_count: i64,
    dim_min: i64,
    dim_max: i64,
}

/// RuntimeFieldStats
#[derive(Default)]
struct RuntimeTypeStats {
    count: i64,
    index_count: i64,
    scriptless_count: i64,
    shadowed_count: i64,
    langs: JavaHashSet,
    script: ScriptStats,
}

/// compute(key, (t, c) -> c == null ? n : c + n) on a HashMap: like
/// merge, a new key goes to the head of its bucket.
fn count_into(map: &mut JavaHashMap<i64>, key: &str, n: i64) {
    map.merge(key, n, |a, b| a + b);
}

/// MappingStats.of, then toXContent.
fn mapping_stats(b: &mut XContentBuilder, metadata: &[IndexMetadata]) {
    // AnalysisStats.countMapping: the indices sharing a mapping (Elasticsearch
    // deduplicates equal mappings into one instance)
    let mut mapping_counts: BTreeMap<&[u8], i64> = BTreeMap::new();
    let mut source_modes: BTreeMap<String, i64> = BTreeMap::new();
    let mut distinct: BTreeSet<&[u8]> = BTreeSet::new();
    for meta in metadata {
        if let Some(m) = &meta.mapping {
            // getMappingsByHash: system indices included
            distinct.insert(m);
        }
        if meta.system {
            continue;
        }
        if let Some(m) = &meta.mapping {
            *mapping_counts.entry(m).or_default() += 1;
        }
        let get = |k: &str| meta.setting(k).map(str::to_string);
        let mode = es_index::settings::source_config(&get)
            .map(|c| c.mode.name().to_lowercase())
            .unwrap_or_else(|_| "stored".to_string());
        *source_modes.entry(mode).or_default() += 1;
    }
    let total_mapping_size: i64 =
        distinct.iter().map(|m| es_codec::index_metadata::compress(m).len() as i64).sum();

    let mut field_types: BTreeMap<String, FieldTypeStats> = BTreeMap::new();
    let mut runtime_types: BTreeMap<String, RuntimeTypeStats> = BTreeMap::new();
    let mut concrete: BTreeSet<String> = BTreeSet::new();
    let (mut total_fields, mut dedup_fields) = (0i64, 0i64);
    for (mapping, &count) in &mapping_counts {
        let Some(map) = source_as_map(mapping) else { continue };
        let mut index_types: BTreeSet<String> = BTreeSet::new();
        let mut index_runtime_types: BTreeSet<String> = BTreeSet::new();
        visit_mapping(&map, "", &mut |field, m| {
            concrete.insert(field.to_string());
            let ty = match m.get("type") {
                Some(t) => value_text(t),
                None if m.contains_key("properties") => "object".to_string(),
                None => return,
            };
            dedup_fields += 1;
            total_fields += count;
            let stats = field_types.entry(ty.clone()).or_default();
            if ty == "dense_vector" {
                let d = stats.dense.get_or_insert_with(|| DenseFieldStats {
                    index_types: JavaHashMap::new(),
                    similarities: JavaHashMap::new(),
                    element_types: JavaHashMap::new(),
                    indexed_count: 0,
                    dim_min: -1,
                    dim_max: -1,
                });
                if let Some(s) = m.get("similarity") {
                    count_into(&mut d.similarities, &value_text(s), count);
                }
                let element = m.get("element_type").map(value_text).unwrap_or_else(|| "float".to_string());
                count_into(&mut d.element_types, &element, count);
                if m.get("index").and_then(Value::as_bool) == Some(true) {
                    // a truly missing index_options means hnsw
                    let index_type = m
                        .get("index_options")
                        .and_then(Value::as_object)
                        .and_then(|o| o.get("type"))
                        .map(value_text)
                        .unwrap_or_else(|| "hnsw".to_string());
                    count_into(&mut d.index_types, &index_type, count);
                    d.indexed_count += count;
                    if let Some(dims) = m.get("dims").and_then(Value::as_i64) {
                        if d.dim_min == -1 || dims < d.dim_min {
                            d.dim_min = dims;
                        }
                        // (Elasticsearch tests the minimum's unset value
                        // here, which the line above has just set)
                        if d.dim_min == -1 || dims > d.dim_max {
                            d.dim_max = dims;
                        }
                    }
                } else {
                    // counted once, whatever the number of indices
                    count_into(&mut d.index_types, "not_indexed", 1);
                }
            }
            stats.count += count;
            if index_types.insert(ty) {
                stats.index_count += count;
            }
            if let Some(Value::Object(script)) = m.get("script") {
                stats.script_count += count;
                if let Some(src) = script.get("source") {
                    stats.script.update(&value_text(src), count);
                }
                if let Some(lang) = script.get("lang") {
                    stats.script_langs.insert(&value_text(lang));
                }
            }
        });
        // MappingVisitor.visitRuntimeMapping
        if let Some(Value::Object(runtime)) = map.get("runtime") {
            for (field, v) in runtime {
                let Value::Object(m) = v else { continue };
                let Some(t) = m.get("type") else { continue };
                let ty = value_text(t);
                let stats = runtime_types.entry(ty.clone()).or_default();
                stats.count += count;
                if index_runtime_types.insert(ty) {
                    stats.index_count += count;
                }
                if concrete.contains(field) {
                    stats.shadowed_count += count;
                }
                match m.get("script") {
                    None => stats.scriptless_count += count,
                    Some(Value::Object(script)) => {
                        if let Some(src) = script.get("source") {
                            stats.script.update(&value_text(src), count);
                        }
                        if let Some(lang) = script.get("lang") {
                            stats.langs.insert(&value_text(lang));
                        }
                    }
                    Some(_) => {}
                }
            }
        }
    }

    b.start_object(Some("mappings"));
    b.field_i64("total_field_count", total_fields);
    b.field_i64("total_deduplicated_field_count", dedup_fields);
    b.human_readable_bytes("total_deduplicated_mapping_size_in_bytes", "total_deduplicated_mapping_size", total_mapping_size);
    b.start_array("field_types");
    for (name, s) in java_sorted(&field_types) {
        b.start_object(None);
        b.field_str("name", name);
        b.field_i64("count", s.count);
        b.field_i64("index_count", s.index_count);
        match &s.dense {
            Some(d) => {
                b.field_i64("indexed_vector_count", d.indexed_count);
                b.field_i64("indexed_vector_dim_min", d.dim_min);
                b.field_i64("indexed_vector_dim_max", d.dim_max);
                for (key, map) in [
                    ("vector_index_type_count", &d.index_types),
                    ("vector_similarity_type_count", &d.similarities),
                    ("vector_element_type_count", &d.element_types),
                ] {
                    if !map.is_empty() {
                        b.start_object(Some(key));
                        for (k, v) in map.iter() {
                            b.field_i64(k, *v);
                        }
                        b.end_object();
                    }
                }
            }
            None => {
                b.field_i64("script_count", s.script_count);
                if s.script_count > 0 {
                    b.start_array("lang");
                    for l in s.script_langs.iter() {
                        b.value_str(l);
                    }
                    b.end_array();
                    s.script.to_xcontent(b);
                }
            }
        }
        b.end_object();
    }
    b.end_array();
    b.start_array("runtime_field_types");
    for (name, s) in java_sorted(&runtime_types) {
        b.start_object(None);
        b.field_str("name", name);
        b.field_i64("count", s.count);
        b.field_i64("index_count", s.index_count);
        b.field_i64("scriptless_count", s.scriptless_count);
        b.field_i64("shadowed_count", s.shadowed_count);
        b.start_array("lang");
        for l in s.langs.iter() {
            b.value_str(l);
        }
        b.end_array();
        s.script.to_xcontent(b);
        b.end_object();
    }
    b.end_array();
    b.start_object(Some("source_modes"));
    for (mode, n) in java_sorted(&source_modes) {
        b.field_i64(mode, *n);
    }
    b.end_object();
    b.end_object();
}

/// A map's entries in String.compareTo order (UTF-16 code units).
fn java_sorted<V>(map: &BTreeMap<String, V>) -> Vec<(&str, &V)> {
    let mut v: Vec<(&str, &V)> = map.iter().map(|(k, v)| (k.as_str(), v)).collect();
    v.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    v
}

/// IndexFeatureStats: name, count, index_count
#[derive(Default)]
struct FeatureStats {
    count: i64,
    index_count: i64,
}

/// Settings.getGroups(prefix): the settings below each name after the
/// prefix, keyed by what follows the name.
fn groups(meta: &IndexMetadata, prefix: &str) -> BTreeMap<String, BTreeMap<String, SettingValue>> {
    let mut out: BTreeMap<String, BTreeMap<String, SettingValue>> = BTreeMap::new();
    let p = format!("{prefix}.");
    for (k, v) in &meta.settings {
        if let Some(rest) = k.strip_prefix(&p) {
            if let Some((name, key)) = rest.split_once('.') {
                out.entry(name.to_string()).or_default().insert(key.to_string(), v.clone());
            }
        }
    }
    out
}

/// Settings.get: a list's values are no single value.
fn get_str<'a>(s: &'a BTreeMap<String, SettingValue>, key: &str) -> Option<&'a str> {
    match s.get(key)? {
        SettingValue::Str(v) => Some(v),
        SettingValue::List(_) => None,
    }
}

/// Settings.getAsList: a list as it is, a value split at its commas.
fn get_list(s: &BTreeMap<String, SettingValue>, key: &str) -> Vec<String> {
    match s.get(key) {
        Some(SettingValue::List(l)) => l.clone(),
        Some(SettingValue::Str(v)) => split_string_by_comma(v).iter().map(|t| t.trim().to_string()).collect(),
        None => Vec::new(),
    }
}

/// countFeature: `stats.computeIfAbsent(name).count++`, the index counted
/// once per index.
fn count_feature(map: &mut BTreeMap<String, FeatureStats>, seen: &mut BTreeSet<String>, name: &str) {
    let s = map.entry(name.to_string()).or_default();
    s.count += 1;
    if seen.insert(name.to_string()) {
        s.index_count += 1;
    }
}

/// AnalysisStats.of, then toXContent.
fn analysis_stats(b: &mut XContentBuilder, metadata: &[IndexMetadata]) {
    let mut char_filter_types = BTreeMap::new();
    let mut tokenizer_types = BTreeMap::new();
    let mut filter_types = BTreeMap::new();
    let mut analyzer_types = BTreeMap::new();
    let mut built_in_char_filters: BTreeMap<String, FeatureStats> = BTreeMap::new();
    let mut built_in_tokenizers: BTreeMap<String, FeatureStats> = BTreeMap::new();
    let mut built_in_filters: BTreeMap<String, FeatureStats> = BTreeMap::new();
    let mut built_in_analyzers: BTreeMap<String, FeatureStats> = BTreeMap::new();
    let mut synonyms: BTreeMap<&'static str, FeatureStats> = BTreeMap::new();
    let mut synonym_ids_in_indices: BTreeSet<String> = BTreeSet::new();
    let mut synonym_ids_used: BTreeSet<String> = BTreeSet::new();
    let (mut analyzers_multi, mut indices_multi) = (0i64, 0i64);
    let mut mapping_counts: BTreeMap<&[u8], i64> = BTreeMap::new();
    for meta in metadata.iter().filter(|m| !m.system) {
        let (mut index_char_filters, mut index_tokenizers, mut index_filters) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let (mut index_analyzer_types, mut index_char_filter_types, mut index_tokenizer_types, mut index_filter_types) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let analyzers = groups(meta, "index.analysis.analyzer");
        let filters = groups(meta, "index.analysis.filter");
        let synonym_graph_filters: BTreeSet<&String> =
            filters.iter().filter(|(_, s)| get_str(s, "type") == Some("synonym_graph")).map(|(n, _)| n).collect();
        // (the built-in analyzers are only counted after the indices)
        for name in analyzers.keys() {
            built_in_analyzers.remove(name);
        }
        let mut index_has_multi = false;
        for a in analyzers.values() {
            let ty = get_str(a, "type").unwrap_or("custom");
            count_feature(&mut analyzer_types, &mut index_analyzer_types, ty);
            let mut graph_filters = 0;
            for cf in get_list(a, "char_filter") {
                count_feature(&mut built_in_char_filters, &mut index_char_filters, &cf);
            }
            if let Some(t) = get_str(a, "tokenizer") {
                count_feature(&mut built_in_tokenizers, &mut index_tokenizers, t);
            }
            for f in get_list(a, "filter") {
                count_feature(&mut built_in_filters, &mut index_filters, &f);
                if synonym_graph_filters.contains(&f) {
                    graph_filters += 1;
                }
            }
            if graph_filters > 1 {
                analyzers_multi += 1;
                index_has_multi = true;
            }
        }
        if index_has_multi {
            indices_multi += 1;
        }
        let char_filters = groups(meta, "index.analysis.char_filter");
        for name in char_filters.keys() {
            built_in_char_filters.remove(name);
        }
        for s in char_filters.values() {
            if let Some(t) = get_str(s, "type") {
                count_feature(&mut char_filter_types, &mut index_char_filter_types, t);
            }
        }
        let tokenizers = groups(meta, "index.analysis.tokenizer");
        for name in tokenizers.keys() {
            built_in_tokenizers.remove(name);
        }
        for s in tokenizers.values() {
            if let Some(t) = get_str(s, "type") {
                count_feature(&mut tokenizer_types, &mut index_tokenizer_types, t);
            }
        }
        for name in filters.keys() {
            built_in_filters.remove(name);
        }
        for s in filters.values() {
            if let Some(t) = get_str(s, "type") {
                count_feature(&mut filter_types, &mut index_filter_types, t);
            }
        }
        // aggregateSynonymsStats
        for s in filters.values() {
            if !matches!(get_str(s, "type"), Some("synonym" | "synonym_graph")) {
                continue;
            }
            let (rule_type, id, inline) = if let Some(id) = get_str(s, "synonyms_set") {
                ("synonyms_set", Some(id), false)
            } else if let Some(id) = get_str(s, "synonyms_path") {
                ("synonyms_path", Some(id), false)
            } else {
                ("synonyms", None, true)
            };
            let key = match rule_type {
                "synonyms_set" => "sets",
                "synonyms_path" => "paths",
                _ => "inline",
            };
            let stat = synonyms.entry(key).or_default();
            if synonym_ids_in_indices.insert(format!("{rule_type}{}", meta.name)) {
                stat.index_count += 1;
            }
            // String concatenation of a null id reads "null"
            if inline || synonym_ids_used.insert(format!("{rule_type}{}", id.unwrap_or("null"))) {
                stat.count += 1;
            }
        }
        if let Some(m) = &meta.mapping {
            *mapping_counts.entry(m).or_default() += 1;
        }
    }
    for (mapping, &count) in &mapping_counts {
        let Some(map) = source_as_map(mapping) else { continue };
        let mut index_analyzers: BTreeSet<String> = BTreeSet::new();
        visit_mapping(&map, "", &mut |_, m| {
            for key in ["analyzer", "search_analyzer", "search_quote_analyzer"] {
                if let Some(a) = m.get(key) {
                    let a = value_text(a);
                    let s = built_in_analyzers.entry(a.clone()).or_default();
                    s.count += count;
                    if index_analyzers.insert(a) {
                        s.index_count += count;
                    }
                }
            }
        });
    }

    let features = |b: &mut XContentBuilder, name: &str, map: &BTreeMap<String, FeatureStats>| {
        b.start_array(name);
        for (k, s) in java_sorted(map) {
            b.start_object(None);
            b.field_str("name", k);
            b.field_i64("count", s.count);
            b.field_i64("index_count", s.index_count);
            b.end_object();
        }
        b.end_array();
    };
    b.start_object(Some("analysis"));
    features(b, "char_filter_types", &char_filter_types);
    features(b, "tokenizer_types", &tokenizer_types);
    features(b, "filter_types", &filter_types);
    features(b, "analyzer_types", &analyzer_types);
    features(b, "built_in_char_filters", &built_in_char_filters);
    features(b, "built_in_tokenizers", &built_in_tokenizers);
    features(b, "built_in_filters", &built_in_filters);
    features(b, "built_in_analyzers", &built_in_analyzers);
    // a TreeMap: inline, paths, sets
    b.start_object(Some("synonyms"));
    for (k, s) in &synonyms {
        b.start_object(Some(k));
        b.field_i64("count", s.count);
        b.field_i64("index_count", s.index_count);
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("multiple_synonym_graph_filters"));
    b.field_i64("analyzer_count", analyzers_multi);
    b.field_i64("index_count", indices_multi);
    b.end_object();
    b.end_object();
}

/// VersionStats.of, then toXContent: per index creation version, the
/// indices (system ones included), their primary shards and the store
/// size of the primaries.
fn version_stats(b: &mut XContentBuilder, metadata: &[IndexMetadata], shards: &[(String, Vec<es_index::stats::ShardStats>)]) {
    let mut by_version: BTreeMap<i32, (i64, i64, i64)> = BTreeMap::new();
    for meta in metadata {
        let version = meta.setting("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let bytes: i64 = shards
            .iter()
            .filter(|(name, _)| *name == meta.name)
            .flat_map(|(_, copies)| copies.iter())
            .filter(|s| s.shard_routing.primary)
            .map(|s| s.common_stats.store.as_ref().map_or(0, |st| st.size_in_bytes))
            .sum();
        let e = by_version.entry(version).or_default();
        e.0 += 1;
        e.1 += i64::from(meta.number_of_shards());
        e.2 += bytes;
    }
    b.start_array("versions");
    for (version, (indices, primaries, bytes)) in by_version {
        b.start_object(None);
        b.field_str("version", &crate::index_versions::to_release_version(version));
        b.field_i64("index_count", indices);
        b.field_i64("primary_shard_count", primaries);
        b.human_readable_bytes("total_primary_bytes", "total_primary_size", bytes);
        b.end_object();
    }
    b.end_array();
}

// ------------------------------------------------------------------- nodes

/// ClusterStatsNodes.toXContent for this node's answer (or none).
fn nodes_section(b: &mut XContentBuilder, node: &Node, answers: bool) {
    // Counts: coordinating_only and every role, zero or not, by name
    b.start_object(Some("count"));
    b.field_i64("total", i64::from(answers));
    let mut roles: BTreeMap<&str, i64> = BTreeMap::new();
    roles.insert("coordinating_only", 0);
    for r in ALL_ROLES {
        roles.insert(r, 0);
    }
    if answers {
        if node.local.roles.is_empty() {
            *roles.get_mut("coordinating_only").unwrap() += 1;
        }
        for r in &node.local.roles {
            *roles.entry(r).or_default() += 1;
        }
    }
    for (r, n) in roles {
        b.field_i64(r, n);
    }
    b.end_object();
    b.start_array("versions");
    if answers {
        b.value_str(crate::root::VERSION_NUMBER);
    }
    b.end_array();

    let os = answers.then(os_stats);
    let process = answers.then(process_stats);
    // OsStats: the processors and the names of the node's OS
    b.start_object(Some("os"));
    let (available, allocated) = if answers {
        (i64::from(crate::thread_pool::available_processors()), i64::from(crate::thread_pool::allocated_processors()))
    } else {
        (0, 0)
    };
    b.field_i64("available_processors", available);
    b.field_i64("allocated_processors", allocated);
    let names = answers.then(crate::nodes_info::os_names);
    for (array, key, value) in [
        ("names", "name", names.as_ref().map(|n| n.0.as_str())),
        ("pretty_names", "pretty_name", names.as_ref().map(|n| n.1.as_str())),
        ("architectures", "arch", names.as_ref().map(|n| n.2.as_str())),
    ] {
        b.start_array(array);
        if let Some(v) = value {
            b.start_object(None);
            b.field_str(key, v);
            b.field_i64("count", 1);
            b.end_object();
        }
        b.end_array();
    }
    // Mem: the positive figures summed
    let (total, adjusted, free) = os.as_ref().map_or((0, 0, 0), |o| (o.mem_total.max(0), o.mem_adjusted_total.max(0), o.mem_free.max(0)));
    let mem_used = used(total, free);
    b.start_object(Some("mem"));
    b.human_readable_bytes("total_in_bytes", "total", total);
    b.human_readable_bytes("adjusted_total_in_bytes", "adjusted_total", adjusted);
    b.human_readable_bytes("free_in_bytes", "free", free);
    b.human_readable_bytes("used_in_bytes", "used", mem_used);
    b.field_i64("free_percent", i64::from(calculate_percentage(free, total)));
    b.field_i64("used_percent", i64::from(calculate_percentage(mem_used, total)));
    b.end_object();
    b.end_object();

    // ProcessStats: the cpu percents summed; the descriptors' min, max and
    // average over the nodes (-1 where the platform has none; only
    // positive counts are averaged)
    b.start_object(Some("process"));
    b.start_object(Some("cpu"));
    b.field_i64("percent", process.as_ref().map_or(0, |p| i64::from(p.cpu_percent)));
    b.end_object();
    if let Some(p) = &process {
        let fd = p.open_file_descriptors;
        b.start_object(Some("open_file_descriptors"));
        b.field_i64("min", fd);
        b.field_i64("max", fd);
        b.field_i64("avg", fd.max(0));
        b.end_object();
    }
    b.end_object();

    // JvmStats: no JVM
    b.start_object(Some("jvm"));
    b.human_readable_time_millis("max_uptime_in_millis", "max_uptime", 0);
    b.start_array("versions");
    b.end_array();
    b.start_object(Some("mem"));
    b.human_readable_bytes("heap_used_in_bytes", "heap_used", 0);
    b.human_readable_bytes("heap_max_in_bytes", "heap_max", 0);
    b.end_object();
    b.field_i64("threads", 0);
    b.end_object();

    b.field_name("fs");
    crate::nodes_stats::render_cluster_fs_total(b, node.indices.as_ref().map(|i| i.data_path()), answers);

    // ClusterStatsNodes.plugins: the nodes' plugin infos (one node here)
    b.start_array("plugins");
    for p in crate::plugins::loaded() {
        b.value_raw(&p.to_json());
    }
    b.end_array();
    b.start_object(Some("network_types"));
    b.start_object(Some("transport_types"));
    b.end_object();
    b.start_object(Some("http_types"));
    b.end_object();
    b.end_object();
    // DiscoveryModule.DISCOVERY_TYPE_SETTING
    b.start_object(Some("discovery_types"));
    if answers {
        let ty = match node.settings.given.get("discovery.type") {
            Some(SettingValue::Str(s)) => s.clone(),
            _ => "multi-node".to_string(),
        };
        b.field_i64(&ty, 1);
    }
    b.end_object();
    b.start_array("packaging_types");
    if answers {
        b.start_object(None);
        b.field_str("flavor", "default");
        b.field_str("type", crate::root::BUILD_TYPE);
        b.field_i64("count", 1);
        b.end_object();
    }
    b.end_array();
    b.start_object(Some("ingest"));
    b.field_i64("number_of_pipelines", 0);
    b.start_object(Some("processor_stats"));
    b.end_object();
    b.end_object();
    // IndexingPressureStats of zeros: TransportClusterStatsAction gathers
    // the node statistics without indexing pressure, so every node adds none
    b.start_object(Some("indexing_pressure"));
    b.start_object(Some("memory"));
    let bytes = |b: &mut XContentBuilder| {
        b.human_readable_bytes("combined_coordinating_and_primary_in_bytes", "combined_coordinating_and_primary", 0);
        b.human_readable_bytes("coordinating_in_bytes", "coordinating", 0);
        b.human_readable_bytes("primary_in_bytes", "primary", 0);
        b.human_readable_bytes("replica_in_bytes", "replica", 0);
        b.human_readable_bytes("all_in_bytes", "all", 0);
    };
    b.start_object(Some("current"));
    bytes(b);
    b.end_object();
    b.start_object(Some("total"));
    bytes(b);
    for k in [
        "coordinating_rejections",
        "primary_rejections",
        "replica_rejections",
        "primary_document_rejections",
        "large_operation_rejections",
    ] {
        b.field_i64(k, 0);
    }
    b.end_object();
    b.human_readable_bytes("limit_in_bytes", "limit", 0);
    b.end_object();
    b.end_object();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_figures_count_as_java_does() {
        assert_eq!(java_line_count(""), 0);
        assert_eq!(java_line_count("a"), 1);
        assert_eq!(java_line_count("a\n"), 1);
        assert_eq!(java_line_count("a\r\nb\rc"), 3);
        assert_eq!(java_line_count("\n\n"), 2);
        assert_eq!(count_doc_usages("doc['a'].value + doc.b + docs + doc"), 2);
    }

    #[test]
    fn shard_counts_take_min_max_and_average() {
        let mut c = ShardCounts::default();
        c.add_index_shard_count(&ShardCounts { total: 2, primaries: 2, ..Default::default() });
        c.add_index_shard_count(&ShardCounts { total: 1, primaries: 1, ..Default::default() });
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        c.to_xcontent(&mut b);
        b.end_object();
        assert_eq!(
            b.into_string(),
            r#"{"shards":{"total":3,"primaries":3,"replication":0.0,"index":{"shards":{"min":1,"max":2,"avg":1.5},"primaries":{"min":1,"max":2,"avg":1.5},"replication":{"min":0.0,"max":0.0,"avg":0.0}}}}"#
        );
    }
}
