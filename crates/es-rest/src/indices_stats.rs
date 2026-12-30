// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestIndicesStatsAction.java (routes, METRICS, prepareRequest,
//     RESPONSE_PARAMS)
//   rest/BaseRestHandler.java (unrecognized), action/ClusterStatsLevel.java (of)
//   action/admin/indices/stats/IndicesStatsRequest.java, action/support/broadcast/BroadcastRequest.java
//     (DEFAULT_INDICES_OPTIONS, includeDataStreams)
//   action/admin/indices/stats/TransportIndicesStatsAction.java (shards, checkGlobalBlock,
//     checkRequestBlock, shardOperation)
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java (shard counting)
//   action/admin/indices/stats/IndicesStatsResponse.java (getIndices, getPrimaries, getTotal,
//     customXContentChunks, commonStats), IndexStats.java (IndexStatsBuilder, getPrimaries,
//     getTotal, getIndexShards)
//   action/support/broadcast/ChunkedBroadcastResponse.java (toXContentChunked: the shards header)
//   cluster/health/ClusterIndexHealth.java (the index status on a single node)
//
// GET [/{index}]/_stats[/{metric}]: the statistics of every started shard
// copy of the target indices, summed per index (primaries and all copies)
// and over the whole request.

use std::collections::BTreeSet;

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::stats::{CommonStats, CommonStatsFlags, Flag, JavaHashMap, ShardStats, StatsParams, XContentBuilder};

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::{unrecognized_names, RestRequest};

/// ClusterStatsLevel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Cluster,
    Indices,
    Shards,
}

impl Level {
    /// ClusterStatsLevel.of: case-insensitive.
    pub fn of(level: &str) -> Result<Level, EsException> {
        if level.eq_ignore_ascii_case("cluster") {
            Ok(Level::Cluster)
        } else if level.eq_ignore_ascii_case("indices") {
            Ok(Level::Indices)
        } else if level.eq_ignore_ascii_case("shards") {
            Ok(Level::Shards)
        } else {
            Err(EsException::illegal_argument(format!(
                "level parameter must be one of [cluster] or [indices] or [shards] but was [{level}]"
            )))
        }
    }
}

/// An IndicesStatsRequest as RestIndicesStatsAction builds it.
pub struct StatsRequest {
    pub options: IndicesOptions,
    pub indices: Vec<String>,
    pub flags: CommonStatsFlags,
    pub level: Level,
    /// include_auto_calibration, a response parameter: only the per-field
    /// off-heap sizes of dense vectors read it, which this node does not
    /// compute (DIVERGENCES D-0040), so it never shapes the response
    pub include_auto_calibration: bool,
}

/// Strings.tokenizeByCommaToSet: trimmed, empty tokens dropped.
fn tokenize_by_comma_to_set(s: &str) -> BTreeSet<String> {
    s.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// RestRequest.paramAsStringArray: the comma-separated values, or the
/// default when the parameter is absent.
fn param_as_string_array(req: &RestRequest, key: &str, default: Vec<String>) -> Vec<String> {
    match req.param(key) {
        Some(v) => split_string_by_comma(&v),
        None => default,
    }
}

/// RestIndicesStatsAction.prepareRequest.
pub fn parse_request(req: &RestRequest) -> Result<StatsRequest, EsException> {
    let forbid_closed_indices = req.param_as_bool("forbid_closed_indices", true)?;
    let defaults =
        if forbid_closed_indices { IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED } else { IndicesOptions::STRICT_EXPAND_OPEN };
    let options = IndicesOptions::from_request(req, defaults)?;
    let indices = req.param("index").map(|i| split_string_by_comma(&i)).unwrap_or_default();
    // level parameter validation (a response parameter: read again when
    // rendering)
    let level = Level::of(&req.param("level").unwrap_or_else(|| "indices".to_string()))?;

    let metric_param = req.param("metric");
    let metrics = tokenize_by_comma_to_set(metric_param.as_deref().unwrap_or("_all"));
    let mut flags = CommonStatsFlags::all();
    if metrics.len() == 1 && metrics.contains("_all") {
        // the shortcut: every metric
    } else if metrics.contains("_all") {
        return Err(EsException::illegal_argument(format!(
            "request [{}] contains _all and individual metrics [{}]",
            req.path,
            metric_param.unwrap_or_default()
        )));
    } else {
        flags = CommonStatsFlags::none();
        // a sorted set, so the unrecognized ones appear in a reliable order
        let mut invalid: BTreeSet<&String> = BTreeSet::new();
        for metric in &metrics {
            match Flag::from_rest_name(metric) {
                Some(flag) => {
                    flags.set(flag, true);
                }
                None => {
                    invalid.insert(metric);
                }
            }
        }
        if !invalid.is_empty() {
            let candidates: BTreeSet<&str> = Flag::ALL.iter().map(|f| f.rest_name()).collect();
            return Err(EsException::illegal_argument(unrecognized_names(&req.path, &invalid, &candidates, "metric")));
        }
    }

    if req.has_param("groups") {
        flags.groups = split_string_by_comma(&req.param("groups").unwrap_or_default());
    }
    if flags.is_set(Flag::Completion) && (req.has_param("fields") || req.has_param("completion_fields")) {
        let fields = param_as_string_array(req, "fields", Vec::new());
        flags.completion_data_fields = param_as_string_array(req, "completion_fields", fields);
    }
    if flags.is_set(Flag::FieldData) && (req.has_param("fields") || req.has_param("fielddata_fields")) {
        let fields = param_as_string_array(req, "fields", Vec::new());
        flags.field_data_fields = param_as_string_array(req, "fielddata_fields", fields);
    }
    if flags.is_set(Flag::Segments) {
        flags.include_segment_file_sizes = req.param_as_bool("include_segment_file_sizes", false)?;
        flags.include_unloaded_segments = req.param_as_bool("include_unloaded_segments", false)?;
    }
    // RESPONSE_PARAMS: level (read above) and include_auto_calibration
    let include_auto_calibration = req.param("include_auto_calibration").as_deref() == Some("true");
    Ok(StatsRequest { options, indices, flags, level, include_auto_calibration })
}

/// One index of the response (IndexStats): its shard copies' stats by
/// shard id, and its health and state from the cluster state.
struct IndexEntry {
    name: String,
    uuid: String,
    health: &'static str,
    state: &'static str,
    shards: Vec<(u32, ShardStats)>,
}

impl IndexEntry {
    /// IndexStats.getPrimaries / getTotal: the copies' stats added up.
    fn sum(&self, primaries_only: bool) -> CommonStats {
        let mut stats = CommonStats::default();
        for (_, s) in &self.shards {
            if !primaries_only || s.shard_routing.primary {
                stats.add(&s.common_stats);
            }
        }
        stats
    }
}

/// GET [/{index}]/_stats[/{metric}]
pub fn indices_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = parse_request(req)?;
    req.finish_prepare()?;
    let indices = node.indices_service()?;
    // TransportBroadcastByNodeAction: the concrete indices (data streams
    // name their backing indices), then METADATA_READ blocks on them (no
    // global block exists on this node)
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, r.options, true, &r.indices)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;

    // shards(): every copy of the indices; the assigned ones answer
    let (mut total_shards, mut successful) = (0u32, 0u32);
    let mut entries: Vec<IndexEntry> = Vec::with_capacity(names.len());
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "statistics of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        total_shards += svc.number_of_shards() * (1 + svc.number_of_replicas());
        let shards = svc.shard_stats(&r.flags)?;
        successful += shards.len() as u32;
        if shards.is_empty() {
            continue;
        }
        // ClusterIndexHealth: the primaries unless they are unassigned,
        // the replicas started on other nodes
        let health = svc.health();
        let state = if svc.is_closed() { "close" } else { "open" };
        entries.push(IndexEntry { name: name.clone(), uuid: svc.uuid().to_string(), health, state, shards });
    }
    // the copies on the nodes that joined this one
    let (remote, failures) = remote_shard_stats(node, &names, &r.indices, r.options, &r.flags)?;
    for (uuid, shard, stats) in remote {
        let Some(entry) = entries.iter_mut().find(|e| e.uuid == uuid) else { continue };
        entry.shards.push((shard, stats));
        successful += 1;
    }
    Ok(Response::json(200, render(&r, req.human(), total_shards, successful, &failures, entries)))
}

/// The statistics of the copies of the indices `names` on the nodes that
/// joined this one (TransportIndicesStatsAction's node requests, with the
/// request's indices as given, options and flags): each copy's statistics
/// by index uuid and shard, and the failures
#[allow(clippy::type_complexity)]
pub(crate) fn remote_shard_stats(
    node: &Node,
    names: &[String],
    indices: &[String],
    options: IndicesOptions,
    flags: &CommonStatsFlags,
) -> Result<(Vec<(String, u32, ShardStats)>, Vec<crate::broadcast_by_node::ShardFailure>), EsException> {
    let remote = crate::broadcast_by_node::remote_copies(node, names)?;
    if remote.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let request = es_transport::broadcast_by_node::IndicesStatsRequest {
        broadcast: es_transport::broadcast_by_node::BroadcastRequest {
            parent_task: None,
            indices: indices.to_vec(),
            indices_options: options.to_wire(),
            // no timeout: TransportRequestOptions.timeout(null)
            timeout: None,
        },
        flags: flags.clone(),
    };
    let answers = crate::broadcast_by_node::send(
        es_transport::broadcast_by_node::INDICES_STATS_ACTION_NAME,
        &remote,
        &|out, version| request.write(out, version),
        &|input, version| es_transport::node_stats_answer::read_shard_stats(input, version).map_err(Into::into),
        std::time::Duration::MAX,
    );
    let mut shards = Vec::with_capacity(answers.results.len());
    for s in answers.results {
        let node_id = s.routing.current_node_id.clone().unwrap_or_default();
        let stats = crate::nodes_stats::shard_stats_from_wire(&node_id, "shard statistics", &s)?;
        shards.push((s.routing_shard.0.uuid.clone(), s.routing_shard.1 as u32, stats));
    }
    Ok((shards, answers.failures))
}

/// The order IndicesStatsResponse.getIndices iterates the indices in: a
/// HashMap filled by computeIfAbsent over the shards, collected by
/// Collectors.toMap into another (putIfAbsent in the first one's order).
fn index_order(entries: &[IndexEntry]) -> Vec<usize> {
    let mut builders: JavaHashMap<usize> = JavaHashMap::new();
    for (i, e) in entries.iter().enumerate() {
        builders.merge(&e.name, i, |old, _| old);
    }
    let mut collected: JavaHashMap<usize> = JavaHashMap::new();
    for (name, i) in builders.iter() {
        collected.put_if_absent(name, *i);
    }
    collected.iter().map(|(_, i)| *i).collect()
}

/// ChunkedBroadcastResponse.toXContentChunked: the shards header, then
/// IndicesStatsResponse.customXContentChunks.
fn render(
    r: &StatsRequest,
    human: bool,
    total_shards: u32,
    successful: u32,
    failures: &[crate::broadcast_by_node::ShardFailure],
    entries: Vec<IndexEntry>,
) -> String {
    // the request's own parameters (it cannot carry include_off_heap)
    let raw = StatsParams {
        human,
        include_off_heap: false,
        include_per_field_stats: false,
        include_auto_calibration: r.include_auto_calibration,
    };
    // customXContentChunks defaults include_off_heap to true for the
    // sections it renders with its own params
    let params = StatsParams { include_off_heap: true, ..raw };
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_raw("_shards", &crate::broadcast_by_node::shards_header(total_shards, successful, failures));
    // getPrimaries / getTotal over every shard copy, in the shards' order
    let mut primaries = CommonStats::default();
    let mut total = CommonStats::default();
    for e in &entries {
        for (_, s) in &e.shards {
            if s.shard_routing.primary {
                primaries.add(&s.common_stats);
            }
            total.add(&s.common_stats);
        }
    }
    // commonStats: with the defaulted params, except at level=cluster,
    // whose chunk renders with the request's
    let all_params = if r.level == Level::Cluster { raw } else { params };
    b.start_object(Some("_all"));
    b.start_object(Some("primaries"));
    primaries.to_xcontent(&mut b, &all_params);
    b.end_object();
    b.start_object(Some("total"));
    total.to_xcontent(&mut b, &all_params);
    b.end_object();
    b.end_object();
    if r.level != Level::Cluster {
        let per_index = StatsParams { include_per_field_stats: true, ..params };
        b.start_object(Some("indices"));
        for i in index_order(&entries) {
            let e = &entries[i];
            b.start_object(Some(&e.name));
            b.field_str("uuid", &e.uuid);
            b.field_str("health", e.health);
            b.field_str("status", e.state);
            b.start_object(Some("primaries"));
            e.sum(true).to_xcontent(&mut b, &per_index);
            b.end_object();
            b.start_object(Some("total"));
            e.sum(false).to_xcontent(&mut b, &per_index);
            b.end_object();
            if r.level == Level::Shards {
                // IndexStats.getIndexShards: by shard id (a HashMap of
                // small ints iterates in ascending order); each array is
                // the shard's copies, rendered with the request's params
                b.start_object(Some("shards"));
                let mut ids: Vec<u32> = e.shards.iter().map(|(id, _)| *id).collect();
                ids.sort_unstable();
                ids.dedup();
                for id in ids {
                    b.start_array(&id.to_string());
                    for (_, s) in e.shards.iter().filter(|(sid, _)| *sid == id) {
                        b.start_object(None);
                        s.to_xcontent(&mut b, &raw);
                        b.end_object();
                    }
                    b.end_array();
                }
                b.end_object();
            }
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();
    b.into_string()
}
