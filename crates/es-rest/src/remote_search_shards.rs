// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/TransportSearchShardsAction.java (searchShards, toGroups)
//   action/search/TransportSearchAction.java (buildIndexAliasFilters)
//   action/search/CanMatchPreFilterSearchPhase.java (getResult: the shards
//     that cannot match left out and counted)
//   action/search/SearchShardIterator.java, index/shard/ShardId.java
//     (compareTo: shard number, index name, index uuid)
//   indices/IndicesService.java (buildAliasFilter: AliasFilter.EMPTY
//     without filtering aliases)
//   search/SearchService.java (canRewriteToMatchNone)
//   transport/TransportActionProxy.java (ProxyRequestHandler: the request
//     forwarded to the node it names), transport/TransportService.java
//     (DirectResponseChannel: a local failure wrapped in a
//     RemoteTransportException naming the node and the action)
//
// The search_shards action of a remote cluster's coordinator, and the
// proxies of the search phases it then sends through the node it is
// connected to. search_shards resolves the request's indices as a search
// of this node does, runs the can-match phase on the shards when the query
// can rewrite to match_none, and lists the shards that can match, in shard
// order, each on this node when a copy of it is active; the shards left
// out are counted. The cluster's nodes are this node and the nodes that
// joined it; every index has an empty alias filter (a filtering alias is
// refused).

use std::sync::Arc;

use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_transport::action_proxy::ProxyRequest;
use es_transport::discovery::DiscoveryNode;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::get::ShardId;
use es_transport::search::{SearchRequest, SearchSource, WireError};
use es_transport::search_phases::AliasFilter;
use es_transport::search_shards::{SearchShardsGroup, SearchShardsRequest, SearchShardsResponse};
use es_transport::server::RequestHandler;
use es_transport::version::TransportVersion;

use crate::action::{Node, Resolved};

fn unreadable(e: WireError) -> WireException {
    match e {
        WireError::NotSupported(_) => from_es_exception(&EsException::not_supported(e.to_string())),
        WireError::Stream(e) => WireException::illegal_state(e.0),
    }
}

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// The handler of indices:admin/search/search_shards; `nodes` gives the
/// cluster's nodes
pub fn handler(node: Arc<Node>, nodes: Arc<dyn Fn() -> Vec<DiscoveryNode> + Send + Sync>) -> RequestHandler {
    Arc::new(move |body: &[u8], version: TransportVersion| {
        let request = SearchShardsRequest::read_request(body, version).map_err(unreadable)?;
        let response = search_shards(&node, &request, nodes()).map_err(|e| from_es_exception(&e))?;
        let mut out = StreamOut::new();
        response.write(&mut out, version);
        Ok(out.into_bytes())
    })
}

fn search_shards(node: &Node, r: &SearchShardsRequest, nodes: Vec<DiscoveryNode>) -> Result<SearchShardsResponse, EsException> {
    if r.routing_from_slice {
        return Err(not_supported("the routing of a slice"));
    }
    // the search the shards are resolved for: the request's query alone
    let search = SearchRequest {
        parent_task: None,
        search_type: es_transport::search::QUERY_THEN_FETCH,
        indices: r.indices.clone(),
        routing: r.routing.clone(),
        preference: r.preference.clone(),
        scroll: None,
        source: r.query.clone().map(|q| SearchSource { query: Some(q), ..SearchSource::default() }),
        indices_options: r.indices_options,
        request_cache: None,
        batched_reduce_size: 512,
        max_concurrent_shard_requests: 5,
        pre_filter_shard_size: None,
        allow_partial_search_results: Some(r.allow_partial_search_results),
        local_cluster_alias: r.cluster_alias.clone(),
        absolute_start_millis: es_transport::search::DEFAULT_ABSOLUTE_START_MILLIS,
        final_reduce: true,
        ccs_minimize_roundtrips: false,
        wait_for_checkpoints: Vec::new(),
        // SearchRequest.DEFAULT_WAIT_FOR_CHECKPOINTS_TIMEOUT: 30 seconds
        wait_for_checkpoints_timeout: es_transport::search::TimeValue { duration: 30, unit: 3 },
        force_synthetic_source: false,
        project_routing: None,
        routing_from_slice: false,
    };
    let shards = crate::remote_search::resolve_shards(node, &search)?;
    check_filters(&shards)?;
    Ok(response(node, shards, nodes))
}

/// The response for the resolved shards
fn response(node: &Node, mut shards: Vec<crate::remote_search::WireShard>, nodes: Vec<DiscoveryNode>) -> SearchShardsResponse {
    let uuid = |index: &str| crate::remote_search::index_uuid(node, index);
    let shard_count = |index: &str| match node.resolve(index) {
        Some(Resolved::Managed(svc)) => svc.number_of_shards() as i32,
        _ => 0,
    };
    build(&node.local.id, &mut shards, nodes, &uuid, &shard_count)
}

fn build(
    local_id: &str,
    shards: &mut [crate::remote_search::WireShard],
    nodes: Vec<DiscoveryNode>,
    uuid: &dyn Fn(&str) -> String,
    shard_count: &dyn Fn(&str) -> i32,
) -> SearchShardsResponse {
    // the concrete indices, in the order the search resolved them, each
    // with an empty alias filter, in a HashMap's order of their uuids
    let mut indices: Vec<(String, String)> = Vec::new();
    for s in shards.iter() {
        if !indices.iter().any(|(name, _)| *name == s.index) {
            indices.push((s.index.clone(), uuid(&s.index)));
        }
    }
    let uuids: Vec<&str> = indices.iter().map(|(_, u)| u.as_str()).collect();
    let alias_filters = core_codec_lucene::java_hash::hash_map_order(&uuids)
        .into_iter()
        .map(|i| (indices[i].1.clone(), AliasFilter { aliases: Vec::new(), filter: None }))
        .collect();
    let mut groups: Vec<(SearchShardsGroup, bool)> = shards
        .iter()
        .map(|s| {
            let group = SearchShardsGroup {
                shard_id: ShardId { index: s.index.clone(), index_uuid: uuid(&s.index), shard: s.shard as i32 },
                allocated_nodes: if s.available { vec![local_id.to_string()] } else { Vec::new() },
                skipped: false,
                split_shard_count_summary: shard_count(&s.index),
            };
            (group, s.can_match)
        })
        .collect();
    groups.sort_by(|(a, _), (b, _)| {
        (a.shard_id.shard, &a.shard_id.index, &a.shard_id.index_uuid).cmp(&(b.shard_id.shard, &b.shard_id.index, &b.shard_id.index_uuid))
    });
    let num_skipped_shards = groups.iter().filter(|(_, can)| !can).count() as i32;
    SearchShardsResponse {
        groups: groups.into_iter().filter(|(_, can)| *can).map(|(g, _)| g).collect(),
        nodes,
        alias_filters,
        num_skipped_shards,
    }
}

/// A search_shards request that reached an index through a filtering
/// alias is refused (the filter would have to go on the wire)
pub(crate) fn check_filters(shards: &[crate::remote_search::WireShard]) -> Result<(), EsException> {
    if shards.iter().any(|s| s.filtered) {
        return Err(not_supported("the filter of an alias"));
    }
    Ok(())
}

/// The proxy of an action (TransportActionProxy.ProxyRequestHandler): the
/// wrapped request runs here when it is for this node, a failure wrapped
/// as the local channel wraps it; a request for another node is refused
pub fn proxy_handler(local: DiscoveryNode, action: &'static str, inner: RequestHandler) -> RequestHandler {
    Arc::new(move |body: &[u8], version: TransportVersion| {
        let request = ProxyRequest::read_request(body).map_err(unreadable)?;
        if request.target_node.id != local.id {
            return Err(from_es_exception(&not_supported(&format!(
                "forwarding [{action}] to node [{}]",
                request.target_node.name
            ))));
        }
        inner(request.wrapped, version).map_err(|e| {
            let address = format!("{}:{}", local.host_address, local.address.port);
            WireException::remote_transport(&local.name, &address, action, e)
        })
    })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::remote_search::WireShard;

    fn shard(index: &str, shard: u32, can_match: bool) -> WireShard {
        WireShard { index: index.into(), shard, available: true, can_match, filtered: false }
    }

    #[test]
    fn shards_are_listed_in_shard_order_without_the_ones_that_cannot_match() {
        let mut shards = vec![shard("b", 0, true), shard("b", 1, false), shard("a", 0, true), shard("a", 1, true)];
        shards.push(WireShard { available: false, ..shard("c", 0, true) });
        let uuid = |i: &str| format!("u-{i}");
        let r = build("n1", &mut shards, Vec::new(), &uuid, &|_| 2);
        let order: Vec<(String, i32, Vec<String>)> =
            r.groups.iter().map(|g| (g.shard_id.index.clone(), g.shard_id.shard, g.allocated_nodes.clone())).collect();
        assert_eq!(
            order,
            vec![
                ("a".into(), 0, vec!["n1".to_string()]),
                ("b".into(), 0, vec!["n1".to_string()]),
                ("c".into(), 0, vec![]),
                ("a".into(), 1, vec!["n1".to_string()]),
            ]
        );
        assert_eq!(r.num_skipped_shards, 1);
        assert!(r.groups.iter().all(|g| !g.skipped && g.split_shard_count_summary == 2));
        // every index has an alias filter, even one whose shards were left out
        let mut uuids: Vec<&str> = r.alias_filters.iter().map(|(u, _)| u.as_str()).collect();
        uuids.sort_unstable();
        assert_eq!(uuids, vec!["u-a", "u-b", "u-c"]);
    }

    #[test]
    fn a_filtering_alias_is_refused() {
        let shards = vec![WireShard { filtered: true, ..shard("a", 0, true) }];
        assert_eq!(check_filters(&shards).unwrap_err().error_type, "feature_not_supported");
    }
}
