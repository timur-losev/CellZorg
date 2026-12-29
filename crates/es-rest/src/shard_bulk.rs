// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/replication/TransportReplicationAction.java
//     (ReroutePhase: the index's blocks, closed state and primary, then
//     the primary action on this node; the reroute initiated by no node
//     client marks no primary bytes)
//   action/support/replication/TransportWriteAction.java
//     (checkPrimaryLimits, the WRITE blocks)
//   action/support/replication/ReplicationOperation.java (the shard info:
//     the primary, the skipped and the replicated copies)
//   action/bulk/TransportShardBulkAction.java (the primary's operation
//     expansion)
//   action/bulk/BulkPrimaryExecutionContext.java (markOperationAsExecuted:
//     an item's response with an empty shard info, its failure naming the
//     index as requested)
//   action/index/IndexRequest.java (getExecutedPipelines)
//   action/admin/indices/refresh/TransportShardRefreshAction.java
//
// The replication actions a node that joined this one sends to the node
// holding a shard's primary: a shard bulk request (its index and delete
// items) and a shard refresh, each run as the shard part of this node's
// own bulk and refresh.

use std::sync::Arc;

use es_codec::stream::StreamOut;
use es_codec::translog_ops::UNASSIGNED_SEQ_NO;
use es_data::document::RequestTemplates;
use es_index::blocks::{index_blocked_exception, BlockLevel};
use es_index::engine::DocResult;
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_transport::bulk::{
    write_bulk_shard_response, BulkItemFailure, BulkItemResponse, BulkShardRequest, DocWriteRequest, DocWriteResponse, OP_CREATE,
    OP_DELETE, OP_INDEX, RESULT_CREATED, RESULT_DELETED, RESULT_NOOP, RESULT_NOT_FOUND, RESULT_UPDATED,
};
use es_transport::exception::{from_es_exception, WireException};
use es_transport::get::ShardId;
use es_transport::replication::{BasicReplicationRequest, ReplicationHeader, ShardInfo, WireRefreshPolicy};
use es_transport::search::WireError;
use es_transport::server::RequestHandler;
use es_transport::version::TransportVersion;

use crate::action::Node;
use crate::documents::{
    active_shard_count_failure, shard_bulk, unavailable_shards, ActiveShardWait, RefreshPolicy, ShardBulk, WriteItem,
    UNASSIGNED_PRIMARY_TERM,
};
use crate::shard_get::{index_service_safe, shard_of, version_type};

/// A request that could not be read: one that holds what this node does
/// not handle yet fails as not supported, a malformed one as an illegal
/// state
fn unreadable(e: WireError) -> WireException {
    match e {
        WireError::NotSupported(_) => from_es_exception(&EsException::not_supported(e.to_string())),
        WireError::Stream(e) => WireException::illegal_state(e.0),
    }
}

/// TransportShardBulkAction's reroute handler (the action's own name):
/// the reroute phase, then the primary operation on this node
pub fn bulk_shard_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = BulkShardRequest::read(body, version).map_err(unreadable)?;
        bulk_shard(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

fn refresh_policy(p: WireRefreshPolicy) -> RefreshPolicy {
    match p {
        WireRefreshPolicy::None => RefreshPolicy::None,
        WireRefreshPolicy::Immediate => RefreshPolicy::Immediate,
        WireRefreshPolicy::WaitUntil => RefreshPolicy::WaitUntil,
    }
}

/// The active shard count of a replication request: -2 (DEFAULT) the
/// index's, which is one copy here
fn wait_count(wire: i32) -> Option<i32> {
    (wire != -2).then_some(wire)
}

/// ReroutePhase.doRun on this node: the index's blocks (a global or index
/// WRITE block fails the request), a closed index, the primary that must
/// be active (and enough active copies), else the shard's primary stage
fn reroute_checks(
    svc: &IndexService,
    shard: &ShardId,
    header: &ReplicationHeader,
    level: Option<BlockLevel>,
) -> Result<Option<String>, EsException> {
    if let Some(level) = level {
        if let Some(e) = index_blocked_exception(level, svc.name(), &svc.blocks()) {
            return Err(e);
        }
    }
    if svc.is_closed() {
        return Err(EsException::index_closed(svc.name(), svc.uuid()));
    }
    let id = shard.shard as u32;
    if !svc.primary_active(id) {
        return Ok(Some("primary shard is not active".to_string()));
    }
    Ok(active_shard_count_failure(wait_count(header.wait_for_active_shards), 1 + svc.number_of_replicas()))
}

fn bulk_shard(node: &Node, r: &BulkShardRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    if r.is_simulated {
        return Err(EsException::not_supported("a simulated shard bulk request over the transport protocol is not supported yet"));
    }
    let shard = shard_of(&r.header.shard_id)?;
    let svc = index_service_safe(node, shard)?;
    let id = shard.shard as u32;
    let refresh = refresh_policy(r.refresh_policy);
    // the items as this node's bulk writes them; an item that holds what
    // this node does not handle yet fails on its own
    let mut items: Vec<(i32, u8, String, Result<WriteItem, EsException>, i64)> = Vec::new();
    for item in r.items.iter().flatten() {
        items.push(match &item.request {
            DocWriteRequest::Index(i) => {
                (item.id, i.op_type, i.header.index.clone(), index_item(svc.name(), i), i.auto_generated_timestamp)
            }
            DocWriteRequest::Delete(d) => {
                let mut w = WriteItem::new(svc.name().to_string());
                w.id = Some(d.id.clone());
                w.routing = d.routing.clone();
                w.delete = true;
                w.version = d.version;
                w.version_type = version_type(d.version_type);
                w.if_seq_no = d.if_seq_no;
                w.if_primary_term = d.if_primary_term;
                (item.id, OP_DELETE, d.header.index.clone(), Ok(w), -1)
            }
        });
    }
    let ok: Vec<(&WriteItem, i64)> = items.iter().filter_map(|(_, _, _, w, t)| w.as_ref().ok().map(|w| (w, *t))).collect();
    let short = reroute_checks(&svc, shard, &r.header, Some(BlockLevel::Write))?;
    if let Some(reason) = short {
        let wait = ActiveShardWait {
            count: wait_count(r.header.wait_for_active_shards),
            timeout_ms: r.header.timeout.millis(),
            timeout: r.header.timeout.string_rep(),
        };
        if wait.timeout_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(wait.timeout_ms as u64));
        }
        let list: Vec<(usize, WriteItem, i64, String)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, (_, _, requested, w, t))| w.as_ref().ok().map(|w| (i, w.clone(), *t, requested.clone())))
            .collect();
        return Err(unavailable_shards(svc.name(), id, &reason, &wait, &list, refresh));
    }
    // the primary operation: the memory its operations may expand to
    let written: Vec<&WriteItem> = ok.iter().map(|(w, _)| *w).collect();
    let _expansion = crate::write_pressure::track_primary_expansion(&written, svc.is_system())?;
    let indices = node.indices.as_ref().ok_or_else(|| EsException::internal("a managed index without the indices service"))?;
    let ShardBulk { results, parsed_ids, forced, refresh_error } = shard_bulk(indices, &svc, id, &ok, refresh);
    let mut results = results.into_iter().zip(parsed_ids);
    let mut responses = Vec::with_capacity(items.len());
    for (location, op_type, requested, item, _) in items {
        let (outcome, item_id) = match item {
            Err(e) => (Err(e), None),
            Ok(w) => {
                let (result, parsed) = results.next().expect("a result for each item written");
                let result = match (&refresh_error, result) {
                    (Some(e), Ok(_)) => Err(e.clone()),
                    (_, r) => r,
                };
                let id = w.id.clone().or(parsed);
                (result.map(|(r, _)| (r, w)), id)
            }
        };
        responses.push(BulkItemResponse {
            id: location,
            op_type,
            outcome: match outcome {
                Ok((r, w)) => Ok(DocWriteResponse {
                    // the coordinating node gives each item the shard
                    // response's shard info
                    shard_info: ShardInfo { total: 0, successful: 0 },
                    id: r.id,
                    version: r.version,
                    seq_no: r.seq_no,
                    primary_term: r.primary_term,
                    forced_refresh: forced,
                    result: match r.result {
                        DocResult::Created => RESULT_CREATED,
                        DocResult::Updated => RESULT_UPDATED,
                        DocResult::Deleted => RESULT_DELETED,
                        DocResult::NotFound => RESULT_NOT_FOUND,
                        DocResult::Noop => RESULT_NOOP,
                    },
                    index: (!w.delete).then(|| (w.list_executed_pipelines.then(|| w.executed_pipelines.clone()), 0)),
                }),
                Err(e) => Err(BulkItemFailure {
                    index: requested,
                    id: item_id,
                    cause: from_es_exception(&e),
                    seq_no: UNASSIGNED_SEQ_NO,
                    term: UNASSIGNED_PRIMARY_TERM,
                    aborted: false,
                    failure_store_status: 0,
                }),
            },
        });
    }
    let shard_info = ShardInfo { total: 1 + svc.number_of_replicas() as i32, successful: 1 };
    let mut out = StreamOut::new();
    write_bulk_shard_response(shard_info, shard, &responses, &mut out, version);
    Ok(out.into_bytes())
}

/// An index or create item as this node's bulk writes it
fn index_item(index: &str, i: &es_transport::bulk::IndexRequest) -> Result<WriteItem, EsException> {
    // XContentType ordinals: JSON 0, VND_JSON 4 (no content type: detected
    // from the bytes, as the REST layer's JSON)
    if i.content_type.is_some_and(|t| t != 0 && t != 4) {
        return Err(EsException::not_supported("a source that is not JSON over the transport protocol is not supported yet"));
    }
    if !i.include_source_on_error {
        return Err(EsException::not_supported("[include_source_on_error=false] is not supported yet"));
    }
    if i.op_type != OP_INDEX && i.op_type != OP_CREATE {
        return Err(EsException::java("illegal_state_exception", format!("an index request of op type [{}]", i.op_type)));
    }
    let mut w = WriteItem::new(index.to_string());
    w.id = i.id.clone();
    w.routing = i.routing.clone();
    w.create = i.op_type == OP_CREATE;
    w.version = i.version;
    w.version_type = version_type(i.version_type);
    w.if_seq_no = i.if_seq_no;
    w.if_primary_term = i.if_primary_term;
    w.require_alias = i.require_alias;
    w.require_data_stream = i.require_data_stream;
    w.list_executed_pipelines = i.list_executed_pipelines;
    w.executed_pipelines = i.executed_pipelines.clone().unwrap_or_default();
    w.templates = RequestTemplates {
        names: i.dynamic_templates.iter().cloned().collect(),
        params: i.dynamic_template_params.iter().map(|(k, v)| (k.clone(), v.iter().cloned().collect())).collect(),
    };
    w.source = i.source.clone();
    Ok(w)
}

/// TransportShardRefreshAction's reroute handler: the shard refreshed on
/// this node (an unassigned replica counted, not refreshed)
pub fn refresh_shard_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = BasicReplicationRequest::read(body, version).map_err(unreadable)?;
        refresh_shard(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn refresh_shard(node: &Node, r: &BasicReplicationRequest) -> Result<Vec<u8>, EsException> {
    let shard = shard_of(&r.header.shard_id)?;
    let svc = index_service_safe(node, shard)?;
    // TransportShardRefreshAction checks no index blocks
    if let Some(reason) = reroute_checks(&svc, shard, &r.header, None)? {
        let message = format!(
            "[{}][{}] {reason} Timeout: [{}], request: [BasicReplicationRequest{{[{}][{}]}}]",
            svc.name(),
            shard.shard,
            r.header.timeout.string_rep(),
            svc.name(),
            shard.shard
        );
        return Err(EsException::new("unavailable_shards_exception", message, 503));
    }
    svc.refresh_primary(shard.shard as u32)?;
    let mut out = StreamOut::new();
    ShardInfo { total: 1 + svc.number_of_replicas() as i32, successful: 1 }.write(&mut out);
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn the_default_active_shard_count_is_the_index_one() {
        assert_eq!(wait_count(-2), None);
        assert_eq!(wait_count(-1), Some(-1));
        assert_eq!(wait_count(2), Some(2));
    }
}
