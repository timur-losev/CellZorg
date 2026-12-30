// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/nodes/TransportNodesAction.java (the node level request
//     sent to each node at once; a node's failure as a
//     FailedNodeException)
//   action/FailedNodeException.java (its message, metadataToXContent)
//   rest/action/RestActions.java (buildNodesHeader)
//   ElasticsearchException.java (generateThrowableXContent: the cause
//     unwrapped)
//
// The nodes actions of the elected master over the nodes that joined it:
// the node level request to each node, and the `_nodes` header of the
// answers.

use std::sync::Arc;
use std::time::Duration;

use es_index::errors::EsException;
use es_transport::client::{Connection, RequestError};
use es_transport::discovery::DiscoveryNode;

use crate::action::Node;

/// The nodes that joined this one, with their connections (none when
/// no node did).
/// A node that joined this one, and the connection to it
pub(crate) type Follower = (DiscoveryNode, Arc<Connection>);

pub(crate) fn followers(node: &Node) -> Vec<(DiscoveryNode, Arc<Connection>)> {
    node.coordinator.get().map(|c| c.followers()).unwrap_or_default()
}

/// A nodes request's timeout: none unless the request gives one.
pub(crate) fn timeout_of(given: Option<Duration>) -> Duration {
    given.unwrap_or(Duration::MAX)
}

/// TransportNodesAction: the node level request sent to each node at
/// once; each node's answer or its failure, in the order of the nodes.
pub(crate) fn send_to_nodes(
    targets: &[(DiscoveryNode, Arc<Connection>)],
    action: &str,
    body: &[u8],
    timeout: Duration,
) -> Vec<Result<Vec<u8>, EsException>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|(n, connection)| {
                let connection = connection.clone();
                scope.spawn(move || connection.request(action, body, timeout).map_err(|e| failed_node(&n.id, e)))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err(EsException::internal("the node request failed"))))
            .collect()
    })
}

/// A node's answer that could not be read, as its failure.
pub(crate) fn unreadable(node_id: &str, what: &str, e: es_codec::stream::StreamError) -> EsException {
    failed(node_id, EsException::java("illegal_state_exception", format!("the {what} of node [{node_id}] could not be read: {}", e.0)))
}

/// FailedNodeException("Failed node [id]", cause)
fn failed(node_id: &str, cause: EsException) -> EsException {
    let mut e = EsException::new("failed_node_exception", format!("Failed node [{node_id}]"), 500).with_cause(cause);
    e.own_xcontent = Some(format!(r#""node_id":{}"#, crate::json::string(node_id)));
    e
}

/// A node level request's failure as TransportNodesAction reports it
pub(crate) fn failed_node(node_id: &str, error: RequestError) -> EsException {
    failed(node_id, request_cause(error))
}

/// A request's failure as the exception that caused it: the remote one
/// (unwrapped from its RemoteTransportException), or the transport's
pub(crate) fn request_cause(error: RequestError) -> EsException {
    match error {
        RequestError::Remote(r) => match r.full {
            Some(full) => crate::ccs::es_exception(&full),
            None => EsException::java("exception", r.describe()),
        },
        RequestError::Transport(m) => EsException::new("node_disconnected_exception", m, 500),
        RequestError::Timeout(m) => EsException::new("receive_timeout_transport_exception", m, 500),
    }
}

/// RestActions.buildNodesHeader: the counts, then the failures if any
pub(crate) fn nodes_header(total: usize, successful: usize, failures: &[EsException]) -> String {
    let mut header = format!(r#""_nodes":{{"total":{total},"successful":{successful},"failed":{}"#, failures.len());
    if !failures.is_empty() {
        let items: Vec<String> = failures.iter().map(|f| format!("{{{}}}", crate::rest::exception_fields(f, false))).collect();
        header.push_str(&format!(r#","failures":[{}]"#, items.join(",")));
    }
    header.push('}');
    header
}
