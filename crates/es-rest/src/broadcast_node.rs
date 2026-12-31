// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/ unless named):
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java
//     (BroadcastByNodeTransportRequestHandler, executeAsDataNode,
//     NodeResponse)
//   action/support/TransportActions.java (isShardNotAvailableException)
//   action/admin/indices/stats/TransportIndicesStatsAction.java (shardOperation)
//   action/admin/indices/segments/TransportIndicesSegmentsAction.java (shardOperation)
//   action/admin/indices/forcemerge/TransportForceMergeAction.java (shardOperation)
//   action/admin/indices/cache/clear/TransportClearIndicesCacheAction.java (shardOperation)
//   action/admin/indices/recovery/TransportRecoveryAction.java (shardOperation)
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportDataStreamsStatsAction.java
//     (shardOperation)
//
// The data node side of the actions that run once per shard copy: a node
// coordinating one of them (an Elasticsearch node of the cluster) sends
// this node a node request naming the copies it holds; each copy's
// operation runs here, and the answer carries each result and the
// failures. A copy that is not here (no such index, or not the copy this
// node holds) is not available: it is left out of both, as the
// coordinating node counts it failed by itself.

use std::sync::Arc;

use es_codec::stream::{StreamIn, StreamOut};
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_index::stats::CommonStatsFlags;
use es_transport::broadcast_by_node::{
    node_action, read_node_request, write_node_response, BroadcastRequest, ClearIndicesCacheRequest, DataStreamShardStats,
    ForceMergeRequest, IndicesStatsRequest, ShardCopy, ShardOperationFailure, CLEAR_CACHE_ACTION_NAME,
    DATA_STREAMS_STATS_ACTION_NAME, FORCE_MERGE_ACTION_NAME, INDICES_STATS_ACTION_NAME,
};
use es_transport::exception::{from_es_exception, WireException};
use es_transport::indices_segments::{IndicesSegmentsRequest, ShardSegments, WireSegment, INDICES_SEGMENTS_ACTION_NAME};
use es_transport::recovery_state::{RecoveryRequest, RECOVERY_ACTION_NAME};
use es_transport::search::WireError;
use es_transport::server::RequestHandler;
use es_transport::version::TransportVersion;

use crate::action::Node;

/// The node actions this node serves, with their handlers
pub(crate) fn handlers(node: &Arc<Node>) -> Vec<(&'static str, RequestHandler)> {
    vec![
        (leak(node_action(INDICES_STATS_ACTION_NAME)), handler(node.clone(), INDICES_STATS_ACTION_NAME, IndicesStatsRequest::read, stats)),
        (
            leak(node_action(INDICES_SEGMENTS_ACTION_NAME)),
            handler(node.clone(), INDICES_SEGMENTS_ACTION_NAME, IndicesSegmentsRequest::read, segments),
        ),
        (leak(node_action(FORCE_MERGE_ACTION_NAME)), handler(node.clone(), FORCE_MERGE_ACTION_NAME, ForceMergeRequest::read, force_merge)),
        (
            leak(node_action(CLEAR_CACHE_ACTION_NAME)),
            handler(node.clone(), CLEAR_CACHE_ACTION_NAME, ClearIndicesCacheRequest::read, clear_cache),
        ),
        (leak(node_action(RECOVERY_ACTION_NAME)), handler(node.clone(), RECOVERY_ACTION_NAME, RecoveryRequest::read, recovery)),
        (
            leak(node_action(DATA_STREAMS_STATS_ACTION_NAME)),
            handler(node.clone(), DATA_STREAMS_STATS_ACTION_NAME, BroadcastRequest::read, data_stream_stats),
        ),
    ]
}

/// The handlers are registered once for the node's life, by name
fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

type ShardOperation<R> = fn(&Node, &R, &IndexService, &ShardCopy, TransportVersion) -> Result<Vec<u8>, EsException>;

/// BroadcastByNodeTransportRequestHandler: the node request read, then
/// executeAsDataNode
fn handler<R: 'static>(
    node: Arc<Node>,
    action: &'static str,
    read: fn(&mut StreamIn<'_>, TransportVersion) -> Result<R, WireError>,
    operation: ShardOperation<R>,
) -> RequestHandler {
    let node_action = node_action(action);
    Arc::new(move |body: &[u8], version| {
        let (_parent, request, copies, node_id) = read_node_request(body, version, |i| read(i, version))
            .map_err(|e| WireException::illegal_state(format!("the [{node_action}] request could not be read: {e}")))?;
        let mut results = Vec::new();
        let mut failures = Vec::new();
        for copy in &copies {
            let outcome = held(&node, copy).and_then(|svc| operation(&node, &request, &svc, copy, version));
            match outcome {
                Ok(bytes) => results.push(bytes),
                // onItemFailure: a copy not available is left out
                Err(e) if shard_not_available(&e) => {}
                Err(e) => failures.push(ShardOperationFailure {
                    index: copy.index.clone(),
                    shard: copy.shard,
                    cause: from_es_exception(&e),
                }),
            }
        }
        let mut out = StreamOut::new();
        write_node_response(&mut out, &node_id, copies.len() as i32, &results, &node_action, &failures);
        Ok(out.into_bytes())
    })
}

/// IndicesService.indexServiceSafe and IndexService.getShard: the index
/// of the copy (by name and uuid) and the copy itself, which must be the
/// one this node holds (its primary)
fn held(node: &Node, copy: &ShardCopy) -> Result<Arc<IndexService>, EsException> {
    let indices = node.indices_service()?;
    let svc = indices
        .get(&copy.index.name)
        .filter(|svc| svc.uuid() == copy.index.uuid)
        .ok_or_else(|| EsException::index_not_found(&copy.index.name))?;
    let here = copy.routing.current_node_id.as_deref() == Some(node.local.id.as_str());
    if !here || !copy.routing.primary || copy.shard < 0 || copy.shard as u32 >= svc.number_of_shards() {
        return Err(EsException::new("shard_not_found_exception", "no such shard", 404).with_shard(
            &copy.index.name,
            &copy.index.uuid,
            copy.shard.max(0) as u32,
        ));
    }
    Ok(svc)
}

/// TransportActions.isShardNotAvailableException (on the unwrapped cause)
fn shard_not_available(e: &EsException) -> bool {
    matches!(
        e.error_type.as_str(),
        "shard_not_found_exception"
            | "index_not_found_exception"
            | "illegal_index_shard_state_exception"
            | "index_shard_closed_exception"
            | "index_shard_not_recovering_exception"
            | "index_shard_not_started_exception"
            | "index_shard_recovering_exception"
            | "index_shard_relocated_exception"
            | "index_shard_started_exception"
            | "shard_not_in_primary_mode_exception"
            | "no_shard_available_action_exception"
            | "unavailable_shards_exception"
            | "already_closed_exception"
    )
}

fn wire_error(e: impl std::fmt::Display) -> EsException {
    EsException::internal(format!("the shard's result could not be written: {e}"))
}

/// TransportIndicesStatsAction.shardOperation: the copy's statistics of
/// the flags asked for
fn stats(_: &Node, request: &IndicesStatsRequest, svc: &IndexService, copy: &ShardCopy, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let flags: &CommonStatsFlags = &request.flags;
    let all = svc.shard_stats(flags)?;
    let (_, s) = all.iter().find(|(id, _)| *id as i32 == copy.shard).ok_or_else(|| not_started(copy))?;
    let wire = crate::nodes_stats::wire_shard_stats(copy.index.clone(), copy.shard, copy.routing.clone(), s);
    let mut out = StreamOut::new();
    es_transport::node_stats_answer::write_shard_stats_with_routing(&mut out, &wire, version).map_err(wire_error)?;
    Ok(out.into_bytes())
}

/// TransportRecoveryAction.shardOperation: the copy's recovery state (no
/// recovery here waits behind a recovery gate)
fn recovery(node: &Node, _: &RecoveryRequest, svc: &IndexService, copy: &ShardCopy, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let (id, state) = svc.recovery_states().into_iter().find(|(id, _)| *id as i32 == copy.shard).ok_or_else(|| not_started(copy))?;
    let info = crate::recovery::wire_info(node, &copy.index.name, svc.uuid(), id, &state);
    let mut out = StreamOut::new();
    info.write(&mut out, version).map_err(wire_error)?;
    Ok(out.into_bytes())
}

/// TransportIndicesSegmentsAction.shardOperation: the copy's segments
fn segments(_: &Node, request: &IndicesSegmentsRequest, svc: &IndexService, copy: &ShardCopy, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    if (request.include_vector_formats_info || request.include_auto_calibration) && !svc.mapping().vector_fields(false).is_empty() {
        return Err(EsException::not_supported(format!(
            "the vector formats of the segments of index [{}], which maps dense_vector fields, are not supported yet",
            copy.index.name
        )));
    }
    let all = svc.shard_segments()?;
    let (_, list) = all.into_iter().find(|(id, _)| *id as i32 == copy.shard).ok_or_else(|| not_started(copy))?;
    let segments = list
        .into_iter()
        .map(|s| WireSegment {
            name: s.name,
            committed: s.committed,
            search: s.search,
            doc_count: s.num_docs,
            del_doc_count: s.deleted_docs,
            size_in_bytes: s.size_in_bytes,
            version: Some(s.version.to_string()),
            compound: Some(s.compound),
            // no merge of the segment is running when it is listed
            merge_id: None,
            sort: s.sort,
            attributes: Some(s.attributes),
        })
        .collect();
    let answer = ShardSegments { index: copy.index.clone(), shard: copy.shard, routing: copy.routing.clone(), segments };
    let mut out = StreamOut::new();
    answer.write(&mut out, version).map_err(wire_error)?;
    Ok(out.into_bytes())
}

/// TransportForceMergeAction.shardOperation: IndexShard.forceMerge;
/// EmptyResult
fn force_merge(_: &Node, request: &ForceMergeRequest, svc: &IndexService, copy: &ShardCopy, _: TransportVersion) -> Result<Vec<u8>, EsException> {
    svc.force_merge_shard(
        copy.shard as u32,
        request.flush,
        request.max_num_segments,
        request.only_expunge_deletes,
        &request.force_merge_uuid,
    )?;
    Ok(Vec::new())
}

/// TransportClearIndicesCacheAction.shardOperation:
/// IndicesService.clearIndexShardCache; EmptyResult
fn clear_cache(node: &Node, request: &ClearIndicesCacheRequest, svc: &IndexService, copy: &ShardCopy, _: TransportVersion) -> Result<Vec<u8>, EsException> {
    crate::admin::clear_shard_caches(
        node,
        svc,
        copy.shard as u32,
        request.query_cache,
        request.field_data_cache,
        request.request_cache,
        &request.fields,
    )?;
    Ok(Vec::new())
}

/// TransportDataStreamsStatsAction.shardOperation: the copy's store
/// statistics and its largest @timestamp
fn data_stream_stats(_: &Node, _: &BroadcastRequest, svc: &IndexService, copy: &ShardCopy, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let all = svc.data_stream_shard_stats()?;
    let (_, store, max_timestamp) = all.into_iter().find(|(id, _, _)| *id as i32 == copy.shard).ok_or_else(|| not_started(copy))?;
    let answer = DataStreamShardStats { index: copy.index.clone(), shard: copy.shard, routing: copy.routing.clone(), store, max_timestamp };
    let mut out = StreamOut::new();
    answer.write(&mut out, version).map_err(wire_error)?;
    Ok(out.into_bytes())
}

/// IndexShardNotStartedException: the copy has no engine here
fn not_started(copy: &ShardCopy) -> EsException {
    EsException::new("index_shard_not_started_exception", "CurrentState[CLOSED] Shard not started", 500).with_shard(
        &copy.index.name,
        &copy.index.uuid,
        copy.shard as u32,
    )
}
