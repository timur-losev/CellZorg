// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchShardsRequest.java (SearchShardsRequest(StreamInput),
//     writeTo)
//   action/search/SearchShardsResponse.java (writeTo)
//   action/search/SearchShardsGroup.java (writeTo)
//   action/search/TransportSearchShardsAction.java (TYPE)
//   search/internal/AliasFilter.java (writeTo)
//   cluster/routing/SplitShardCountSummary.java (writeTo)
//   index/SliceIndexing.java (SEARCH_SLICE_ROUTING_STATE_VERSION,
//     SLICE_ROUTING_STATE_DERIVED_VERSION)
//
// The search_shards action a remote cluster's coordinator sends before it
// searches the shards of this cluster itself (cross-cluster search without
// minimized round trips): the request names the indices, their options,
// the query, routing and preference; the response lists the shards (each
// with the nodes holding an active copy, and whether the query cannot match
// there), the cluster's nodes and the alias filters by index uuid.

use es_codec::stream::{StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::get::ShardId;
use crate::search::{read_parent_task, read_strings, write_parent_task, IndicesOptions, ParentTask, Query, WireError};
use crate::search_phases::AliasFilter;
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// TransportSearchShardsAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/search/search_shards";

fn version(name: &str) -> TransportVersion {
    TransportVersion::from_name(name)
}

/// A SearchShardsRequest
#[derive(Debug, Clone, PartialEq)]
pub struct SearchShardsRequest {
    pub parent_task: ParentTask,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    pub query: Option<Query>,
    pub routing: Option<String>,
    pub routing_from_slice: bool,
    pub preference: Option<String>,
    pub allow_partial_search_results: bool,
    pub cluster_alias: Option<String>,
}

impl SearchShardsRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<SearchShardsRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let indices = read_strings(&mut input)?;
        let indices_options = IndicesOptions::read(&mut input, version)?;
        let query = if input.read_bool()? { Some(Query::read(&mut input, version)?) } else { None };
        let routing = input.read_optional_string()?;
        let routing_from_slice = if version.supports(self::version("search_slice_routing_state")) {
            if !version.supports(self::version("slice_routing_state_derived")) {
                // the slice an older peer also sends, derived here
                input.read_optional_string()?;
            }
            input.read_bool()?
        } else {
            false
        };
        let preference = input.read_optional_string()?;
        let allow_partial_search_results = input.read_bool()?;
        let cluster_alias = input.read_optional_string()?;
        if input.remaining() != 0 {
            return Err(StreamError(format!(
                "Message not fully read (request) for action [{ACTION_NAME}], available [{}]",
                input.remaining() - 1
            ))
            .into());
        }
        Ok(SearchShardsRequest {
            parent_task,
            indices,
            indices_options,
            query,
            routing,
            routing_from_slice,
            preference,
            allow_partial_search_results,
            cluster_alias,
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_parent_task(&self.parent_task, out);
        out.write_vint(self.indices.len() as i32);
        for i in &self.indices {
            out.write_string(i);
        }
        self.indices_options.write(out, version);
        out.write_bool(self.query.is_some());
        if let Some(q) = &self.query {
            q.write(out);
        }
        out.write_optional_string(self.routing.as_deref());
        if version.supports(self::version("search_slice_routing_state")) {
            if !version.supports(self::version("slice_routing_state_derived")) {
                out.write_optional_string(if self.routing_from_slice { self.routing.as_deref() } else { None });
            }
            out.write_bool(self.routing_from_slice);
        }
        out.write_optional_string(self.preference.as_deref());
        out.write_bool(self.allow_partial_search_results);
        out.write_optional_string(self.cluster_alias.as_deref());
    }
}

/// A SearchShardsGroup: a shard, the nodes its active copies are on, and
/// whether the query cannot match there; the split shard count summary is
/// the index's shard count (no split runs here)
#[derive(Debug, Clone, PartialEq)]
pub struct SearchShardsGroup {
    pub shard_id: ShardId,
    pub allocated_nodes: Vec<String>,
    pub skipped: bool,
    pub split_shard_count_summary: i32,
}

impl SearchShardsGroup {
    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.shard_id.write(out);
        out.write_vint(self.allocated_nodes.len() as i32);
        for n in &self.allocated_nodes {
            out.write_string(n);
        }
        out.write_bool(self.skipped);
        if version.supports(self::version("resharding_shard_summary_in_esql")) {
            out.write_vint(self.split_shard_count_summary);
        }
    }
}

/// A SearchShardsResponse: the groups, the cluster's nodes, the alias
/// filters by index uuid (in their map's order), no resolved index
/// expressions, and the number of shards the can-match phase left out
#[derive(Debug, Clone, PartialEq)]
pub struct SearchShardsResponse {
    pub groups: Vec<SearchShardsGroup>,
    pub nodes: Vec<DiscoveryNode>,
    pub alias_filters: Vec<(String, AliasFilter)>,
    pub num_skipped_shards: i32,
}

impl SearchShardsResponse {
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_vint(self.groups.len() as i32);
        for g in &self.groups {
            g.write(out, version);
        }
        out.write_vint(self.nodes.len() as i32);
        for n in &self.nodes {
            n.write_to(out);
        }
        out.write_vint(self.alias_filters.len() as i32);
        for (uuid, filter) in &self.alias_filters {
            out.write_string(uuid);
            filter.write(out);
        }
        if version.supports(self::version("search_shards_resolved_index_expressions")) {
            // ResolvedIndexExpressions: set by the security layer only
            out.write_bool(false);
        }
        if version.supports(self::version("search_shards_num_skipped2")) {
            out.write_vint(self.num_skipped_shards);
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn frame_body(bytes: &[u8]) -> (TransportVersion, &[u8]) {
        // a captured frame: 'ES', length, request id, status, version,
        // variable header size and header, then the message
        let version = i32::from_be_bytes(bytes[15..19].try_into().unwrap());
        let header = i32::from_be_bytes(bytes[19..23].try_into().unwrap()) as usize;
        (TransportVersion::from_id(version), &bytes[23 + header..])
    }

    #[test]
    fn a_search_shards_request_reads_and_writes_as_a_coordinator_writes_it() {
        let frame = include_bytes!("../testdata/search_shards_request.bin");
        let (version, body) = frame_body(frame);
        let r = SearchShardsRequest::read_request(body, version).unwrap();
        assert_eq!(r.indices, vec!["zz-g".to_string()]);
        assert!(r.query.is_some());
        assert_eq!((r.routing.as_deref(), r.routing_from_slice, r.preference.as_deref()), (None, false, None));
        assert!(r.allow_partial_search_results);
        assert_eq!(r.cluster_alias.as_deref(), Some("es"));
        let mut out = StreamOut::new();
        r.write(&mut out, version);
        assert_eq!(out.into_bytes(), body);
    }

    #[test]
    fn a_search_shards_response_is_written_as_a_remote_cluster_writes_it() {
        let frame = include_bytes!("../testdata/search_shards_response.bin");
        let (version, body) = frame_body(frame);
        let shard = |n| SearchShardsGroup {
            shard_id: ShardId { index: "zz-g".into(), index_uuid: "_UW76DfhSVaDXJh72amSQQ".into(), shard: n },
            allocated_nodes: vec!["vUSK-CEBRHi-cwUOVjFk4w".into()],
            skipped: false,
            split_shard_count_summary: 3,
        };
        // the nodes as the response carries them
        let mut input = StreamIn::new(body);
        for _ in 0..input.read_vint().unwrap() {
            ShardId::read(&mut input).unwrap();
            read_strings(&mut input).unwrap();
            input.read_bool().unwrap();
            input.read_vint().unwrap();
        }
        let nodes = (0..input.read_vint().unwrap()).map(|_| DiscoveryNode::read(&mut input).unwrap()).collect();
        let response = SearchShardsResponse {
            groups: vec![shard(0), shard(1), shard(2)],
            nodes,
            alias_filters: vec![("_UW76DfhSVaDXJh72amSQQ".into(), AliasFilter { aliases: Vec::new(), filter: None })],
            num_skipped_shards: 0,
        };
        let mut out = StreamOut::new();
        response.write(&mut out, version);
        assert_eq!(out.into_bytes(), body);
    }
}
