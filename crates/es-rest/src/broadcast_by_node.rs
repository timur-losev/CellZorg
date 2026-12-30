// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java
//     (doExecuteForked: the copies grouped by the node they are assigned
//     to, those on no known node unavailable; executeAsCoordinatingNode:
//     the node requests, onItemResponse, onItemFailure)
//   action/support/DefaultShardOperationFailedException.java
//   action/FailedNodeException.java
//   ExceptionsHelper.java (unwrapCause, groupBy)
//   rest/action/RestActions.java (buildBroadcastShardsHeader)
//
// The coordinating side of the actions that run once per shard copy, for
// the copies on the nodes that joined this one: a node request to each
// node holding some, and their results and failures as the response
// counts them. The copies on this node are answered by the callers
// themselves.

use std::sync::Arc;
use std::time::Duration;

use es_codec::stream::{StreamIn, StreamOut};
use es_index::errors::EsException;
use es_transport::broadcast_by_node::{node_action, write_node_request, NodeResponse, ShardCopy};
use es_transport::client::Connection;
use es_transport::discovery::DiscoveryNode;
use es_transport::search::WireError;
use es_transport::version::TransportVersion;

use crate::action::Node;

/// DefaultShardOperationFailedException: the index, the shard and the
/// cause (unwrapped, as ExceptionsHelper.unwrapCause gives it)
#[derive(Debug, Clone)]
pub(crate) struct ShardFailure {
    pub index: String,
    pub shard: u32,
    pub cause: EsException,
}

/// The copies of the given indices assigned to the nodes that joined this
/// one, by node, in the order of the nodes
pub(crate) fn remote_copies(node: &Node, indices: &[String]) -> Result<Vec<(DiscoveryNode, Arc<Connection>, Vec<ShardCopy>)>, EsException> {
    let followers = crate::node_fanout::followers(node);
    if followers.is_empty() {
        return Ok(Vec::new());
    }
    let tables = crate::cluster_state::wire_routing_tables(node)?;
    let mut out: Vec<(DiscoveryNode, Arc<Connection>, Vec<ShardCopy>)> = Vec::new();
    for (n, connection) in followers {
        let mut copies = Vec::new();
        for table in tables.iter().filter(|t| indices.contains(&t.index.name)) {
            for (shard, routings) in table.shards.iter().enumerate() {
                for routing in routings.iter().filter(|r| r.current_node_id.as_deref() == Some(n.id.as_str())) {
                    copies.push(ShardCopy { index: table.index.clone(), shard: shard as i32, routing: routing.clone() });
                }
            }
        }
        if !copies.is_empty() {
            out.push((n, connection, copies));
        }
    }
    Ok(out)
}

/// What the nodes answered: the results of the copies that succeeded, and
/// the failures of the others
pub(crate) struct Answers<T> {
    pub results: Vec<T>,
    pub failures: Vec<ShardFailure>,
}

/// executeAsCoordinatingNode for the nodes holding `targets`: the node
/// request (`request` writes the indices level request in the node's
/// transport version) sent to each at once, with the request's timeout;
/// a node's results and its failures, or, when the node fails, a
/// FailedNodeException for each of its copies.
pub(crate) fn send<T: Send>(
    action: &str,
    targets: &[(DiscoveryNode, Arc<Connection>, Vec<ShardCopy>)],
    request: &(dyn Fn(&mut StreamOut, TransportVersion) + Sync),
    result: &(dyn Fn(&mut StreamIn<'_>, TransportVersion) -> Result<T, WireError> + Sync),
    timeout: Duration,
) -> Answers<T> {
    let node_action = node_action(action);
    let replies: Vec<Result<NodeResponse<T>, EsException>> = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|(n, connection, copies)| {
                let node_action = node_action.as_str();
                scope.spawn(move || {
                    let version = connection.version();
                    let mut out = StreamOut::new();
                    write_node_request(&mut out, &None, |o| request(o, version), copies, &n.id, version)
                        .map_err(|e| EsException::internal(format!("the [{node_action}] request could not be written: {e}")))?;
                    let bytes = connection
                        .request(node_action, &out.into_bytes(), timeout)
                        .map_err(|e| crate::node_fanout::failed_node(&n.id, e))?;
                    NodeResponse::read(&bytes, |i| result(i, version)).map_err(|e| {
                        crate::node_fanout::unreadable(&n.id, &format!("[{node_action}] answer"), es_codec::stream::StreamError(e.to_string()))
                    })
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err(EsException::internal("the node request failed"))))
            .collect()
    });
    let mut answers = Answers { results: Vec::new(), failures: Vec::new() };
    for ((_, _, copies), reply) in targets.iter().zip(replies) {
        match reply {
            Ok(r) => {
                answers.results.extend(r.results);
                for e in &r.exceptions {
                    // nodes of 8.7.0 and later send no shard-not-available
                    // failure; the shard is the exception's metadata
                    let meta = |key: &str| e.metadata.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.first()).cloned();
                    answers.failures.push(ShardFailure {
                        index: meta("es.index").unwrap_or_default(),
                        shard: meta("es.shard").and_then(|s| s.parse().ok()).unwrap_or(0),
                        cause: crate::ccs::es_exception(e.unwrap_cause()),
                    });
                }
            }
            // onItemFailure: each copy of the node failed
            Err(e) => {
                for c in copies {
                    answers.failures.push(ShardFailure { index: c.index.name.clone(), shard: c.shard as u32, cause: e.clone() });
                }
            }
        }
    }
    answers
}

/// The actions whose copies answer with EmptyResult (force merge, cache
/// clearing): the node requests to the nodes holding copies of `names`;
/// the copies that answered, and the failures.
pub(crate) fn send_empty(
    node: &Node,
    action: &str,
    names: &[String],
    request: &(dyn Fn(&mut StreamOut, TransportVersion) + Sync),
) -> Result<(u32, Vec<ShardFailure>), EsException> {
    let targets = remote_copies(node, names)?;
    if targets.is_empty() {
        return Ok((0, Vec::new()));
    }
    // TransportRequestOptions.timeout(request.timeout()): none
    let answers = send(action, &targets, request, &|_, _| Ok(()), Duration::MAX);
    Ok((answers.results.len() as u32, answers.failures))
}

/// RestActions.buildBroadcastShardsHeader: the counts and, with failures,
/// one per index and cause (ExceptionsHelper.groupBy), each a
/// DefaultShardOperationFailedException (the `_shards` object's content)
pub(crate) fn shards_header(total: u32, successful: u32, failures: &[ShardFailure]) -> String {
    let mut header = format!(r#"{{"total":{total},"successful":{successful},"failed":{}"#, failures.len());
    if !failures.is_empty() {
        let mut grouped: Vec<&ShardFailure> = Vec::new();
        for f in failures {
            let same = |g: &&ShardFailure| g.index == f.index && g.cause.error_type == f.cause.error_type && g.cause.reason == f.cause.reason;
            if !grouped.iter().any(same) {
                grouped.push(f);
            }
        }
        let rendered: Vec<String> = grouped
            .iter()
            .map(|f| {
                format!(
                    r#"{{"shard":{},"index":{},"status":"{}","reason":{{{}}}}}"#,
                    f.shard,
                    crate::json::string(&f.index),
                    es_index::errors::status_name(f.cause.status),
                    crate::rest::exception_fields(&f.cause, false)
                )
            })
            .collect();
        header.push_str(&format!(r#","failures":[{}]"#, rendered.join(",")));
    }
    header.push('}');
    header
}
