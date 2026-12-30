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
// `GET /_cluster/stats[/nodes/{nodeId}]`: this node answers its part (its
// shards' statistics, what its node info and stats report, its search
// usage) unless the node filter leaves it out, each selected node that
// joined it answers the node level request (cluster:monitor/stats[n]),
// and the response adds what the cluster state gives (the mapping,
// analysis and version statistics, the snapshots in progress). A joined
// node's failure is listed in the `_nodes` header; the copies it holds
// count with this node's. This node answers the node level request of a
// joined node that coordinates the statistics in turn (the elected
// master's answer carries the cluster's status).
//
// The nodes section adds every answer as ClusterStatsNodes does (counts,
// versions, OS, process, JVM, file systems deduplicated by address and
// mount, plugins, network, discovery and packaging types, ingest). What
// this node reports of itself follows the node info and stats APIs
// (DIVERGENCES D-0054, as D-0034): its own figures in place of a JVM's,
// no network module types (no transport type setting; the HTTP server is
// not a pluggable type). Indexing pressure is
// zero, as the node level request gathers none. Snapshot operations run
// to their end within their request: each registered repository is
// reported with no operation in progress (its oldest start time the
// current time), and by its type's usage (read_only or read_write, and
// count); a joined node's repository usage stands in only when this
// node has none. The cross-cluster search telemetry is each answering
// node's (ccs_telemetry.rs) added into one snapshot, the ES|QL one shown
// once a node counted a query; `include_remotes` asks each registered
// remote cluster for its statistics (cluster:monitor/stats/remote),
// which this node also answers for a cluster that has it as a remote
// cluster.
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
use crate::os_probe::{calculate_percentage, used};
use es_transport::cluster_stats::ClusterStatsNodeResponse;
use es_transport::node_info::NodeInfo;
use es_transport::node_stats_answer::NodeStatsAnswer;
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
    // TransportNodesAction: this node's part, and each joined node's
    // answer to the node level request
    let followers = crate::node_fanout::followers(node);
    let others: Vec<_> = followers.iter().map(|(n, _)| n.clone()).collect();
    let (answers, others_selected) = crate::nodes_info::resolve_cluster_nodes(&node.local, &others, &node_ids)?;
    let targets: Vec<_> = followers.into_iter().zip(others_selected).filter(|(_, s)| *s).map(|(f, _)| f).collect();
    let mut joined: Vec<ClusterStatsNodeResponse> = Vec::new();
    let mut failures = Vec::new();
    if !targets.is_empty() {
        let mut out = es_codec::stream::StreamOut::new();
        es_transport::cluster_stats::write_request(&mut out);
        let body = out.into_bytes();
        let timeout = crate::node_fanout::timeout_of(_timeout.filter(|t| *t >= 0).map(|t| std::time::Duration::from_millis(t as u64)));
        let replies = crate::node_fanout::send_to_nodes(&targets, es_transport::cluster_stats::NODE_ACTION_NAME, &body, timeout);
        for ((n, connection), reply) in targets.iter().zip(replies) {
            match reply.and_then(|bytes| {
                ClusterStatsNodeResponse::read(&bytes, connection.version())
                    .map_err(|e| crate::node_fanout::unreadable(&n.id, "cluster statistics", e))
            }) {
                Ok(r) => joined.push(r),
                Err(e) => failures.push(e),
            }
        }
    }
    // ClusterStatsNodes: each answering node's information and statistics,
    // as TransportClusterStatsAction.nodeOperation asks NodeService for them
    let mut parts: Vec<(NodeInfo, NodeStatsAnswer)> = Vec::new();
    if answers {
        let local = crate::local_node::wire_discovery_node(node);
            parts.push(node_info_and_stats(node, &local)?);
    }
    for r in &joined {
        parts.push((r.node_info.clone(), r.node_stats.clone()));
    }
    let services = indices.all();
    let mut metadata: Vec<IndexMetadata> = services.iter().map(|s| s.metadata()).collect();
    metadata.sort_by(|a, b| a.name.cmp(&b.name));

    let human = req.human();
    let params = StatsParams { human, include_off_heap: false, include_per_field_stats: false, include_auto_calibration: false };
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    let total = usize::from(answers) + targets.len();
    let successful = usize::from(answers) + joined.len();
    let header = crate::node_fanout::nodes_header(total, successful, &failures);
    b.field_raw("_nodes", header.strip_prefix(r#""_nodes":"#).unwrap_or(&header));
    b.field_str("cluster_name", &node.settings.cluster_name);
    b.field_str("cluster_uuid", &indices.cluster_uuid());
    b.field_i64("timestamp", now_millis());
    // only the master node's answer carries the status
    if answers {
        b.field_str("status", crate::health::cluster_health_summary(node).status);
    }

    // the node's shards: every started copy of each index
    let flags = shard_stats_flags();
    let mut shards: Vec<(String, Vec<es_index::stats::ShardStats>)> = Vec::new();
    if answers {
        for svc in &services {
            let stats = svc.shard_stats(&flags)?;
            if !stats.is_empty() {
                shards.push((svc.name().to_string(), stats.into_iter().map(|(_, s)| s).collect()));
            }
        }
    }
    // the copies each joined node holds (ClusterStatsIndices counts them
    // by index uuid)
    for r in &joined {
        for s in &r.shards_stats {
            let stats = crate::nodes_stats::shard_stats_from_wire(&r.node.id, "cluster statistics", s)?;
            let name = &s.routing_shard.0.name;
            match shards.iter_mut().find(|(n, _)| n == name) {
                Some((_, copies)) => copies.push(stats),
                None => shards.push((name.clone(), vec![stats])),
            }
        }
    }

    b.start_object(Some("indices"));
    indices_section(&mut b, &params, &shards, &metadata, node, answers, &joined);
    b.end_object();
    b.start_object(Some("nodes"));
    nodes_section(&mut b, &parts);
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
    // per JVM; written here as the features, then the count). Any
    // answering node's that is not empty (only master and data nodes
    // fill it): this node's when it answers, else a joined node's.
    b.start_object(Some("repositories"));
    let repositories = if answers { repositories } else { Vec::new() };
    let joined_usage = joined.iter().map(|r| &r.repository_usage).find(|u| !u.is_empty());
    if let Some(usage) = joined_usage.filter(|_| repositories.is_empty()) {
        for (repo_type, figures) in usage {
            b.start_object(Some(repo_type));
            for (name, n) in figures {
                b.field_i64(name, *n);
            }
            b.end_object();
        }
    }
    for (repo_type, features) in repository_usage(&repositories) {
        b.start_object(Some(&repo_type));
        for (name, n) in &features {
            b.field_i64(name, *n);
        }
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("ccs"));
    if include_remotes {
        remote_clusters_stats(&mut b, node);
    }
    // each answering node's telemetry added into an empty snapshot; the
    // ES|QL telemetry only once it counted a query (this node runs none)
    let mut search = crate::ccs_telemetry::Snapshot::new(true);
    let mut esql = crate::ccs_telemetry::Snapshot::new(false);
    if answers {
        search.add(&node.ccs_usage.node_snapshot());
    }
    let mut project_routing = [0i64; 15];
    for r in &joined {
        let unreadable = |e: es_codec::stream::StreamError| crate::node_fanout::unreadable(&r.node.id, "cluster statistics", e);
        search.add(&crate::ccs_telemetry::NodeSnapshot::from_wire(&r.search_ccs).map_err(unreadable)?);
        esql.add(&crate::ccs_telemetry::NodeSnapshot::from_wire(&r.esql_ccs).map_err(unreadable)?);
        for (sum, v) in project_routing.iter_mut().zip(r.project_routing_usage) {
            *sum += v;
        }
    }
    b.start_object(Some("_search"));
    search.to_xcontent(&mut b);
    b.end_object();
    if esql.total() > 0 {
        b.start_object(Some("_esql"));
        esql.to_xcontent(&mut b);
        b.end_object();
    }
    b.end_object();
    if project_routing.iter().any(|v| *v != 0) {
        // ProjectRoutingUsageSnapshot counts only in a project with linked
        // projects, which this cluster is not
        return Err(EsException::not_supported("project routing usage statistics are not supported yet"));
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// TransportClusterStatsAction.SHARD_STATS_FLAGS
fn shard_stats_flags() -> CommonStatsFlags {
    CommonStatsFlags {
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
    }
}

/// nodeOperation's NodeService.info and NodeService.stats of this node
fn node_info_and_stats(node: &Node, local: &es_transport::discovery::DiscoveryNode) -> Result<(NodeInfo, NodeStatsAnswer), EsException> {
    let metrics: Vec<String> = ["settings", "os", "jvm", "transport", "plugins"].iter().map(|m| m.to_string()).collect();
    let request = es_transport::node_stats::NodeStatsRequest {
        flags: CommonStatsFlags::none(),
        metrics: vec!["os", "process", "jvm", "fs", "ingest"],
        include_shards_stats: false,
    };
    Ok((
        crate::nodes_info::wire_node_info(node, local, &metrics)?,
        crate::nodes_stats::wire_node_stats_answer(node, local, &request)?,
    ))
}

/// RepositoriesService.getUsageStats: by repository type, the features of
/// its repositories (read_only or read_write) and their count
fn repository_usage(repositories: &[es_index::repositories_metadata::RepositoryMetadata]) -> Vec<(String, Vec<(String, i64)>)> {
    let mut types: Vec<&str> = Vec::new();
    for r in repositories {
        if !types.contains(&r.repo_type.as_str()) {
            types.push(&r.repo_type);
        }
    }
    core_codec_lucene::java_hash::hash_map_order(&types)
        .into_iter()
        .map(|i| {
            let of_type: Vec<_> = repositories.iter().filter(|r| r.repo_type == types[i]).collect();
            let read_only = of_type.iter().filter(|r| es_index::repositories_metadata::is_read_only(&r.settings)).count() as i64;
            let read_write = of_type.len() as i64 - read_only;
            let mut features = Vec::new();
            if read_write > 0 {
                features.push(("read_write".to_string(), read_write));
            }
            if read_only > 0 {
                features.push(("read_only".to_string(), read_only));
            }
            features.push(("count".to_string(), of_type.len() as i64));
            (types[i].to_string(), features)
        })
        .collect()
}

/// TransportClusterStatsAction's handler of the node level request
/// (cluster:monitor/stats[n]), for a joined node that coordinates the
/// cluster statistics
pub fn node_handler(
    node: std::sync::Arc<Node>,
    local: es_transport::discovery::DiscoveryNode,
) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], version| {
        es_transport::cluster_stats::read_request(body).map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        node_operation(&node, &local, version).map_err(|e| es_transport::exception::from_es_exception(&e))
    })
}

/// TransportClusterStatsAction.nodeOperation
fn node_operation(
    node: &Node,
    local: &es_transport::discovery::DiscoveryNode,
    version: es_transport::version::TransportVersion,
) -> Result<Vec<u8>, EsException> {
    let indices = node.indices_service()?;
    if !node.statics.is_empty() || !indices.foreign().is_empty() {
        return Err(EsException::not_supported(
            "cluster statistics of indices served read-only from their directory are not supported yet",
        ));
    }
    let (node_info, node_stats) = node_info_and_stats(node, local)?;
    // the started copies here, each with its routing as the published
    // routing table holds it
    let tables = crate::cluster_state::wire_routing_tables(node)?;
    let flags = shard_stats_flags();
    let mut shards_stats = Vec::new();
    for svc in indices.all() {
        let index = es_transport::routing_table::Index { name: svc.name().to_string(), uuid: svc.uuid().to_string() };
        for (id, s) in svc.shard_stats(&flags)? {
            let routing = tables
                .iter()
                .find(|t| t.index.uuid == index.uuid)
                .and_then(|t| t.shards.get(id as usize))
                .and_then(|copies| {
                    copies.iter().find(|c| c.primary == s.shard_routing.primary && c.current_node_id.as_deref() == Some(local.id.as_str()))
                })
                .cloned()
                .ok_or_else(|| {
                    EsException::java("illegal_state_exception", format!("no routing for the copy of [{}][{id}] on this node", index.name))
                })?;
            shards_stats.push(crate::nodes_stats::wire_shard_stats(index.clone(), id as i32, routing, &s));
        }
    }
    let unwritable = |e: es_codec::stream::StreamError| EsException::java("illegal_state_exception", e.0);
    let response = ClusterStatsNodeResponse {
        node: local.clone(),
        // this node is the elected master of the nodes that join it
        cluster_status: es_transport::remote_cluster_stats::HealthStatus::of_name(crate::health::cluster_health_summary(node).status),
        node_info,
        node_stats,
        shards_stats,
        search_usage: node.search_usage.cluster_stats().to_wire(),
        repository_usage: repository_usage(&indices.repositories()?),
        search_ccs: node.ccs_usage.node_snapshot().to_wire().map_err(unwritable)?,
        // this node runs no ES|QL query
        esql_ccs: crate::ccs_telemetry::CcsUsageTelemetry::default().node_snapshot().to_wire().map_err(unwritable)?,
        project_routing_usage: [0; 15],
    };
    let mut out = es_codec::stream::StreamOut::new();
    response.write(&mut out, version).map_err(unwritable)?;
    Ok(out.into_bytes())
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
        // ClusterStatsNodes.JvmStats heapMax over this node
        heap_bytes: crate::nodes_info::heap_basis(),
        mem_bytes: crate::os_probe::os_stats().mem_total.max(0),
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
    joined: &[ClusterStatsNodeResponse],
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
    // SearchUsageStats.add of each answering node's
    let mut usage = if answers {
        node.search_usage.cluster_stats()
    } else {
        crate::search_usage::SearchUsageHolder::new().cluster_stats()
    };
    for r in joined {
        usage.add_node(&r.search_usage);
    }
    usage.to_xcontent(b);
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
/// A setting of a node's information as a string (Settings.get)
fn setting<'a>(info: &'a NodeInfo, key: &str) -> Option<&'a str> {
    match info.settings.as_ref()?.get(key)? {
        SettingValue::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

/// PluginRuntimeInfo.hashCode, a record's: each component's hash in turn,
/// times 31 (PluginDescriptor's the name's; Boolean's; PluginApiInfo's
/// again a record's of its two lists)
fn plugin_runtime_hash(p: &es_transport::node_info::PluginRuntimeInfo) -> i32 {
    use core_codec_lucene::java_hash::string_hash_code;
    let list_hash = |l: &[String]| l.iter().fold(1i32, |h, s| h.wrapping_mul(31).wrapping_add(string_hash_code(s)));
    let api = p.api.as_ref().map_or(0, |a| {
        list_hash(&a.legacy_interfaces).wrapping_mul(31).wrapping_add(list_hash(&a.legacy_methods))
    });
    let official = if p.official { 1231 } else { 1237 };
    string_hash_code(&p.descriptor.name).wrapping_mul(31).wrapping_add(official).wrapping_mul(31).wrapping_add(api)
}

/// Counts of names as a HashMap merges them (computeIfAbsent and merge
/// put a new key at the head of its bucket)
fn count_names<'a>(names: impl IntoIterator<Item = &'a str>) -> JavaHashMap<i64> {
    let mut map = JavaHashMap::new();
    for name in names {
        map.merge(name, 1, |a, b| a + b);
    }
    map
}

/// ClusterStatsNodes.toXContent of the answering nodes' information and
/// statistics (this node's first)
fn nodes_section(b: &mut XContentBuilder, parts: &[(NodeInfo, NodeStatsAnswer)]) {
    // Counts: coordinating_only and every role, zero or not, by name
    b.start_object(Some("count"));
    b.field_i64("total", parts.len() as i64);
    let mut roles: BTreeMap<&str, i64> = BTreeMap::new();
    roles.insert("coordinating_only", 0);
    for r in ALL_ROLES {
        roles.insert(r, 0);
    }
    for (info, _) in parts {
        if info.node.roles.is_empty() {
            *roles.get_mut("coordinating_only").unwrap() += 1;
        }
        for r in &info.node.roles {
            *roles.entry(r).or_default() += 1;
        }
    }
    for (r, n) in roles {
        b.field_i64(r, n);
    }
    b.end_object();
    // the nodes' versions, a HashSet
    let versions = JavaHashSet::from_collection(parts.iter().map(|(info, _)| info.version.as_str()));
    b.start_array("versions");
    for v in versions.iter() {
        b.value_str(v);
    }
    b.end_array();

    // OsStats: the processors and the OS names of the nodes' information
    // (HashMaps), the positive memory figures of their statistics summed
    let os: Vec<&es_transport::node_info::OsInfo> = parts.iter().filter_map(|(info, _)| info.os.as_ref()).collect();
    b.start_object(Some("os"));
    b.field_i64("available_processors", os.iter().map(|o| i64::from(o.available_processors)).sum());
    // Processors.roundUp
    b.field_i64("allocated_processors", os.iter().map(|o| o.allocated_processors.ceil() as i64).sum());
    for (array, key, names) in [
        ("names", "name", count_names(os.iter().filter_map(|o| o.name.as_deref()))),
        ("pretty_names", "pretty_name", count_names(os.iter().filter_map(|o| o.pretty_name.as_deref()))),
        ("architectures", "arch", count_names(os.iter().filter_map(|o| o.arch.as_deref()))),
    ] {
        b.start_array(array);
        for (name, n) in names.iter() {
            b.start_object(None);
            b.field_str(key, name);
            b.field_i64("count", *n);
            b.end_object();
        }
        b.end_array();
    }
    let (mut total, mut adjusted, mut free) = (0i64, 0i64, 0i64);
    for o in parts.iter().filter_map(|(_, stats)| stats.os.as_ref()) {
        total += o.mem_total.max(0);
        adjusted += o.mem_adjusted_total.max(0);
        free += o.mem_free.max(0);
    }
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
    let processes: Vec<_> = parts.iter().filter_map(|(_, stats)| stats.process.as_ref()).collect();
    b.start_object(Some("process"));
    b.start_object(Some("cpu"));
    b.field_i64("percent", processes.iter().filter_map(|p| p.cpu.map(|(percent, _)| i64::from(percent))).sum());
    b.end_object();
    if !processes.is_empty() {
        let fds: Vec<i64> = processes.iter().map(|p| p.open_file_descriptors).collect();
        b.start_object(Some("open_file_descriptors"));
        b.field_i64("min", *fds.iter().min().expect("a node"));
        b.field_i64("max", *fds.iter().max().expect("a node"));
        b.field_i64("avg", fds.iter().filter(|fd| **fd > 0).sum::<i64>() / fds.len() as i64);
        b.end_object();
    }
    b.end_object();

    // JvmStats: the JVM versions of the nodes running in one (a HashMap
    // keyed by the VM version and vendor, hashed by the VM version), their
    // threads, longest uptime and heaps
    let mut jvm_versions: Vec<(&es_transport::node_info::JvmInfo, i64)> = Vec::new();
    for jvm in parts.iter().filter_map(|(info, _)| info.jvm.as_ref()) {
        match jvm_versions.iter_mut().find(|(v, _)| v.vm_version == jvm.vm_version && v.vm_vendor == jvm.vm_vendor) {
            Some(e) => e.1 += 1,
            None => jvm_versions.push((jvm, 1)),
        }
    }
    let hashes: Vec<i32> =
        jvm_versions.iter().map(|(v, _)| core_codec_lucene::java_hash::string_hash_code(&v.vm_version)).collect();
    let (mut threads, mut max_uptime, mut heap_used, mut heap_max) = (0i64, 0i64, 0i64, 0i64);
    for j in parts.iter().filter_map(|(_, stats)| stats.jvm.as_ref()) {
        threads += i64::from(j.threads);
        max_uptime = max_uptime.max(j.uptime_millis);
        heap_used += j.heap_used;
        heap_max += j.heap_max;
    }
    b.start_object(Some("jvm"));
    b.human_readable_time_millis("max_uptime_in_millis", "max_uptime", max_uptime);
    b.start_array("versions");
    // HashMap.merge: a new key at the head of its bucket
    for i in core_codec_lucene::java_hash::compute_if_absent_hash_order(&hashes) {
        let (v, n) = jvm_versions[i];
        b.start_object(None);
        b.field_str("version", &v.version);
        b.field_str("vm_name", &v.vm_name);
        b.field_str("vm_version", &v.vm_version);
        b.field_str("vm_vendor", &v.vm_vendor);
        b.field_bool("bundled_jdk", true);
        match v.using_bundled_jdk {
            Some(using) => b.field_bool("using_bundled_jdk", using),
            None => b.field_null("using_bundled_jdk"),
        };
        b.field_i64("count", n);
        b.end_object();
    }
    b.end_array();
    b.start_object(Some("mem"));
    b.human_readable_bytes("heap_used_in_bytes", "heap_used", heap_used);
    b.human_readable_bytes("heap_max_in_bytes", "heap_max", heap_max);
    b.end_object();
    b.field_i64("threads", threads);
    b.end_object();

    // ClusterFsStatsDeduplicator: each node's data paths, a path counted
    // unless its publish address and mount were seen with another path
    let mut seen: Vec<(Vec<u8>, Option<&str>, Option<&str>)> = Vec::new();
    let mut fs_total = es_transport::node_stats::FsPath { path: None, mount: None, fs_type: None, total: -1, free: -1, available: -1 };
    for (info, stats) in parts {
        let address = info.transport.as_ref().map(|t| t.address.publish.address.clone()).unwrap_or_default();
        for p in stats.fs.iter().flat_map(|f| f.paths.iter()) {
            let mount = p.mount.as_deref();
            let address_mount = (address.clone(), mount, None);
            let seen_address_mount = seen.contains(&address_mount);
            if !seen_address_mount {
                seen.push(address_mount);
            }
            let address_mount_path = (address.clone(), mount, Some(p.path.as_deref().unwrap_or("")));
            let seen_address_mount_path = seen.contains(&address_mount_path);
            if !seen_address_mount_path {
                seen.push(address_mount_path);
            }
            if !seen_address_mount || seen_address_mount_path {
                fs_total = crate::nodes_stats::add_fs_path(&fs_total, p);
            }
        }
    }
    b.field_name("fs");
    crate::nodes_stats::render_fs_total(b, &fs_total);

    // ClusterStatsNodes.plugins: the nodes' plugin infos in a HashSet (a
    // record equal by the descriptor's name, the official flag and the API
    // info; the first added is kept)
    let mut plugins: Vec<&es_transport::node_info::PluginRuntimeInfo> = Vec::new();
    for p in parts.iter().flat_map(|(info, _)| info.plugins.iter().flat_map(|pm| pm.plugins.iter())) {
        if !plugins.iter().any(|q| q.descriptor.name == p.descriptor.name && q.official == p.official && q.api == p.api) {
            plugins.push(p);
        }
    }
    let hashes: Vec<i32> = plugins.iter().map(|p| plugin_runtime_hash(p)).collect();
    b.start_array("plugins");
    for i in core_codec_lucene::java_hash::hash_code_order(&hashes) {
        crate::nodes_info::plugin_runtime_xcontent(b, plugins[i]);
    }
    b.end_array();
    // NetworkTypes: the transport and HTTP types of the nodes' settings
    // (NetworkModule's type settings, else their defaults)
    let types = |key: &str, default_key: &str| {
        count_names(parts.iter().filter_map(|(info, _)| setting(info, key).or_else(|| setting(info, default_key))).filter(|t| t.chars().any(|c| !c.is_whitespace())))
    };
    b.start_object(Some("network_types"));
    for (name, map) in [
        ("transport_types", types("transport.type", "transport.type.default")),
        ("http_types", types("http.type", "http.type.default")),
    ] {
        b.start_object(Some(name));
        for (t, n) in map.iter() {
            b.field_i64(t, *n);
        }
        b.end_object();
    }
    b.end_object();
    // DiscoveryModule.DISCOVERY_TYPE_SETTING
    b.start_object(Some("discovery_types"));
    for (t, n) in count_names(parts.iter().map(|(info, _)| setting(info, "discovery.type").unwrap_or("multi-node"))).iter() {
        b.field_i64(t, *n);
    }
    b.end_object();
    b.start_array("packaging_types");
    // Build.Type.fromDisplayName, lenient: an unknown type is "unknown"
    let build_type = |t: &str| if ["deb", "docker", "rpm", "tar", "zip"].contains(&t) { t.to_string() } else { "unknown".to_string() };
    let packaging: Vec<String> = parts.iter().map(|(info, _)| build_type(&info.build.build_type)).collect();
    for (t, n) in count_names(packaging.iter().map(String::as_str)).iter() {
        b.start_object(None);
        b.field_str("flavor", "default");
        b.field_str("type", t);
        b.field_i64("count", *n);
        b.end_object();
    }
    b.end_array();
    // IngestStats: the pipelines of each project, and each processor
    // type's count, failures, current count and time summed (a TreeMap)
    let mut pipelines: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut processors: BTreeMap<String, [i64; 4]> = BTreeMap::new();
    for ingest in parts.iter().filter_map(|(_, stats)| stats.ingest.as_ref()) {
        for p in &ingest.pipelines {
            pipelines.insert((p.project.as_str(), p.id.as_str()));
            for (_, kind, c) in &p.processors {
                let v = processors.entry(kind.clone()).or_insert([0; 4]);
                // IngestStats.Stats: count, time, current, failed
                v[0] += c[0];
                v[1] += c[3];
                v[2] += c[2];
                v[3] += c[1];
            }
        }
    }
    b.start_object(Some("ingest"));
    b.field_i64("number_of_pipelines", pipelines.len() as i64);
    b.start_object(Some("processor_stats"));
    let mut kinds: Vec<(&String, &[i64; 4])> = processors.iter().collect();
    // TreeMap: String.compareTo
    kinds.sort_by(|x, y| x.0.encode_utf16().cmp(y.0.encode_utf16()));
    for (kind, v) in kinds {
        b.start_object(Some(kind));
        b.field_i64("count", v[0]);
        b.field_i64("failed", v[1]);
        b.field_i64("current", v[2]);
        b.human_readable_time_millis("time_in_millis", "time", v[3]);
        b.end_object();
    }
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
