// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/cluster/shards/TransportClusterSearchShardsAction.java (TYPE)
//   action/admin/cluster/shards/ClusterSearchShardsRequest.java
//     (StreamInput constructor, writeTo)
//   action/admin/cluster/shards/ClusterSearchShardsResponse.java (writeTo,
//     CLUSTER_SEARCH_SHARDS_RESOLVED_INDEX_EXPRESSIONS)
//   action/admin/cluster/shards/ClusterSearchShardsGroup.java (writeTo)
//   action/support/master/MasterNodeReadRequest.java (the local flag)
//   index/SliceIndexing.java (CLUSTER_SEARCH_SHARDS_SLICE_ROUTING_STATE_VERSION,
//     SLICE_ROUTING_STATE_DERIVED_VERSION)
//
// The search shards request a node forwards to the elected master, and
// the master's answer: the groups of shard copies a search would reach,
// the nodes holding them, and the aliases and filter of each index.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::get::ShardId;
use crate::master_node::MasterNodeHeader;
use crate::routing_table::ShardRouting;
use crate::search::IndicesOptions;
use crate::search_phases::AliasFilter;
use crate::version::TransportVersion;

/// TransportClusterSearchShardsAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/shards/search_shards";

fn version(name: &str) -> TransportVersion {
    TransportVersion::from_name(name)
}

/// ClusterSearchShardsRequest
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterSearchShardsRequest {
    pub header: MasterNodeHeader,
    pub local: bool,
    pub indices: Vec<String>,
    pub routing: Option<String>,
    pub routing_from_slice: bool,
    pub preference: Option<String>,
    pub indices_options: IndicesOptions,
}

impl ClusterSearchShardsRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<ClusterSearchShardsRequest> {
        let mut input = StreamIn::new(body);
        let header = MasterNodeHeader::read(&mut input)?;
        let local = input.read_bool()?;
        let indices = input.read_string_collection()?;
        let routing = input.read_optional_string()?;
        let routing_from_slice = if version.supports(self::version("cluster_search_shards_slice_routing_state")) {
            if !version.supports(self::version("slice_routing_state_derived")) {
                // the slice an older peer also sends, derived here
                input.read_optional_string()?;
            }
            input.read_bool()?
        } else {
            false
        };
        let preference = input.read_optional_string()?;
        let indices_options = IndicesOptions::read(&mut input, version).map_err(|e| StreamError(e.to_string()))?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the search shards request has {} bytes left after its end", input.remaining())));
        }
        Ok(ClusterSearchShardsRequest { header, local, indices, routing, routing_from_slice, preference, indices_options })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        out.write_bool(self.local);
        out.write_string_collection(&self.indices);
        out.write_optional_string(self.routing.as_deref());
        if version.supports(self::version("cluster_search_shards_slice_routing_state")) {
            if !version.supports(self::version("slice_routing_state_derived")) {
                // SliceIndexing.toSearchSlice: the routing when it came from a slice
                out.write_optional_string(if self.routing_from_slice { self.routing.as_deref() } else { None });
            }
            out.write_bool(self.routing_from_slice);
        }
        out.write_optional_string(self.preference.as_deref());
        self.indices_options.write(out, version);
    }
}

/// ClusterSearchShardsGroup: a shard and its copies
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterSearchShardsGroup {
    pub shard_id: ShardId,
    pub shards: Vec<ShardRouting>,
}

/// ClusterSearchShardsResponse.writeTo: the groups, the nodes, and
/// indicesAndFilters in the order given; no resolved index expressions
pub fn write_response(
    out: &mut StreamOut,
    version: TransportVersion,
    groups: &[ClusterSearchShardsGroup],
    nodes: &[DiscoveryNode],
    indices_and_filters: &[(String, AliasFilter)],
) -> Result<()> {
    out.write_vint(groups.len() as i32);
    for g in groups {
        g.shard_id.write(out);
        out.write_vint(g.shards.len() as i32);
        for s in &g.shards {
            s.write(out, version)?;
        }
    }
    out.write_vint(nodes.len() as i32);
    for n in nodes {
        n.write_to(out);
    }
    out.write_vint(indices_and_filters.len() as i32);
    for (index, filter) in indices_and_filters {
        out.write_string(index);
        filter.write(out);
    }
    if version.supports(self::version("cluster_search_shards_resolved_index_expressions")) {
        out.write_bool(false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn the_request_reads_back_what_it_writes() {
        let version = TransportVersion::current();
        let request = ClusterSearchShardsRequest {
            header: MasterNodeHeader {
                master_node_timeout: es_index::rollover::TimeValue::parse("30s", "t").unwrap(),
                master_term: 4,
            },
            local: false,
            indices: vec!["a".into(), "b*".into()],
            routing: Some("r".into()),
            routing_from_slice: false,
            preference: Some("_local".into()),
            indices_options: IndicesOptions {
                ignore_unavailable: true,
                allow_no_indices: true,
                match_open: true,
                match_closed: false,
                include_hidden: false,
                allow_alias_to_multiple_indices: true,
                allow_closed_indices: true,
                allow_selectors: true,
                include_failure_indices: false,
                ignore_throttled: false,
                ignore_aliases: false,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
        };
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        assert_eq!(ClusterSearchShardsRequest::read(&out.into_bytes(), version).unwrap(), request);
    }
}
