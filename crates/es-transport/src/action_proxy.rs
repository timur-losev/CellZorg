// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/TransportActionProxy.java (ProxyRequest(StreamInput),
//     getProxyAction, ProxyRequestHandler)
//   action/search/SearchTransportService.java (registerRequestHandler: the
//     search actions registered with a proxy)
//   action/search/SearchQueryThenFetchAsyncAction.java
//     (registerNodeSearchAction: the proxy of the batched query)
//
// A coordinator that reaches a node through another one (a remote cluster
// in proxy mode reaches every node of it through the one it connected to)
// sends `internal:transport/proxy/<action>`: the parent task, the node the
// request is for, then the request itself. The node forwards the request
// to that node and passes the answer back unchanged when both speak the
// same transport version.

use es_codec::stream::StreamIn;

use crate::discovery::DiscoveryNode;
use crate::search::{read_parent_task, ParentTask, WireError};

/// TransportActionProxy.PROXY_ACTION_PREFIX
pub const PROXY_ACTION_PREFIX: &str = "internal:transport/proxy/";

/// The proxies of the search actions this node answers
pub const CAN_MATCH_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[can_match][n]";
pub const NODE_QUERY_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[query][n]";
pub const QUERY_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/query]";
pub const DFS_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/dfs]";
pub const QUERY_ID_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/query/id]";
pub const FETCH_ID_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/fetch/id]";
pub const OPEN_READER_CONTEXT_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/open_reader_context";
pub const QUERY_SCROLL_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/query/scroll]";
pub const QUERY_FETCH_SCROLL_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/query+fetch/scroll]";
pub const FETCH_ID_SCROLL_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[phase/fetch/id/scroll]";
pub const FREE_CONTEXT_SCROLL_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[free_context/scroll]";
pub const FREE_CONTEXT_PROXY_ACTION_NAME: &str = "internal:transport/proxy/indices:data/read/search[free_context]";

/// TransportActionProxy.getProxyAction
pub fn proxy_action(action: &str) -> String {
    format!("{PROXY_ACTION_PREFIX}{action}")
}

/// A ProxyRequest: its parent task, the node the wrapped request is for,
/// and the wrapped request's bytes (which carry its own parent task)
#[derive(Debug, Clone, PartialEq)]
pub struct ProxyRequest<'a> {
    pub parent_task: ParentTask,
    pub target_node: DiscoveryNode,
    pub wrapped: &'a [u8],
}

impl<'a> ProxyRequest<'a> {
    pub fn read_request(body: &'a [u8]) -> Result<ProxyRequest<'a>, WireError> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let target_node = DiscoveryNode::read(&mut input)?;
        let wrapped = &body[input.position()..];
        Ok(ProxyRequest { parent_task, target_node, wrapped })
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::version::TransportVersion;

    #[test]
    fn proxy_actions_prefix_the_actions_they_forward() {
        use crate::search_phases::*;
        for (proxy, action) in [
            (CAN_MATCH_PROXY_ACTION_NAME, CAN_MATCH_ACTION_NAME),
            (NODE_QUERY_PROXY_ACTION_NAME, NODE_QUERY_ACTION_NAME),
            (QUERY_PROXY_ACTION_NAME, QUERY_ACTION_NAME),
            (DFS_PROXY_ACTION_NAME, crate::dfs::DFS_ACTION_NAME),
            (QUERY_ID_PROXY_ACTION_NAME, crate::dfs::QUERY_ID_ACTION_NAME),
            (FETCH_ID_PROXY_ACTION_NAME, FETCH_ID_ACTION_NAME),
            (OPEN_READER_CONTEXT_PROXY_ACTION_NAME, OPEN_READER_CONTEXT_ACTION_NAME),
            (QUERY_SCROLL_PROXY_ACTION_NAME, QUERY_SCROLL_ACTION_NAME),
            (QUERY_FETCH_SCROLL_PROXY_ACTION_NAME, QUERY_FETCH_SCROLL_ACTION_NAME),
            (FETCH_ID_SCROLL_PROXY_ACTION_NAME, FETCH_ID_SCROLL_ACTION_NAME),
            (FREE_CONTEXT_SCROLL_PROXY_ACTION_NAME, FREE_CONTEXT_SCROLL_ACTION_NAME),
            (FREE_CONTEXT_PROXY_ACTION_NAME, FREE_CONTEXT_ACTION_NAME),
        ] {
            assert_eq!(proxy, proxy_action(action));
        }
    }

    #[test]
    fn a_proxy_request_names_its_node_and_wraps_the_request() {
        // a coordinator's fetch through the node it connected to
        let frame = include_bytes!("../testdata/proxy_fetch_request.bin");
        let version = i32::from_be_bytes(frame[15..19].try_into().unwrap());
        let header = i32::from_be_bytes(frame[19..23].try_into().unwrap()) as usize;
        let body = &frame[23 + header..];
        let r = ProxyRequest::read_request(body).unwrap();
        assert_eq!(r.target_node.name, "es3");
        let fetch = crate::search_phases::FetchRequest::read_request(r.wrapped, TransportVersion::from_id(version)).unwrap();
        assert!(!fetch.doc_ids.is_empty());
    }
}
