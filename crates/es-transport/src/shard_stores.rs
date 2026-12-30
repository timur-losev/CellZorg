// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/shards/TransportIndicesShardStoresAction.java (TYPE)
//   action/admin/indices/shards/IndicesShardStoresRequest.java
//     (StreamInput constructor, writeTo)
//   action/admin/indices/shards/IndicesShardStoresResponse.java (writeTo,
//     StoreStatus.writeTo, AllocationStatus, Failure.writeTo)
//   action/support/master/MasterNodeReadRequest.java (the local flag)
//   action/support/DefaultShardOperationFailedException.java (writeTo)
//   cluster/health/ClusterHealthStatus.java (the byte values)
//   rest/RestStatus.java (writeTo: the name)
//
// The shard stores request a node forwards to the elected master, and the
// master's answer: per index and shard the copies found on the nodes'
// disks, and the nodes that failed to answer.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
use crate::master_node::MasterNodeHeader;
use crate::search::IndicesOptions;
use crate::version::TransportVersion;

/// TransportIndicesShardStoresAction.TYPE
pub const ACTION_NAME: &str = "indices:monitor/shard_stores";

/// IndicesShardStoresRequest
#[derive(Debug, Clone, PartialEq)]
pub struct ShardStoresRequest {
    pub header: MasterNodeHeader,
    pub local: bool,
    pub indices: Vec<String>,
    /// ClusterHealthStatus values: 0 green, 1 yellow, 2 red
    pub statuses: Vec<u8>,
    pub indices_options: IndicesOptions,
    pub max_concurrent_shard_requests: i32,
}

impl ShardStoresRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<ShardStoresRequest> {
        let mut input = StreamIn::new(body);
        let header = MasterNodeHeader::read(&mut input)?;
        let local = input.read_bool()?;
        let indices = input.read_string_collection()?;
        let n = input.read_count()?;
        let mut statuses = Vec::with_capacity(n.min(3));
        for _ in 0..n {
            let s = input.read_byte()?;
            if s > 2 {
                return Err(StreamError(format!("No cluster health status for value [{s}]")));
            }
            statuses.push(s);
        }
        let indices_options = IndicesOptions::read(&mut input, version).map_err(|e| StreamError(e.to_string()))?;
        let max_concurrent_shard_requests = input.read_vint()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the shard stores request has {} bytes left after its end", input.remaining())));
        }
        Ok(ShardStoresRequest { header, local, indices, statuses, indices_options, max_concurrent_shard_requests })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        out.write_bool(self.local);
        out.write_string_collection(&self.indices);
        out.write_vint(self.statuses.len() as i32);
        for s in &self.statuses {
            out.write_byte(*s);
        }
        self.indices_options.write(out, version);
        out.write_vint(self.max_concurrent_shard_requests);
    }
}

/// StoreStatus: the node, the allocation id found on its disk, the
/// AllocationStatus id (0 primary, 1 replica, 2 unused) and the failure
/// reading the store
#[derive(Debug, Clone)]
pub struct StoreStatus {
    pub node: DiscoveryNode,
    pub allocation_id: Option<String>,
    pub allocation: u8,
    pub store_exception: Option<WireException>,
}

/// IndicesShardStoresResponse.Failure: DefaultShardOperationFailedException
/// and the node
#[derive(Debug, Clone)]
pub struct StoreFailure {
    pub index: String,
    pub shard: i32,
    pub cause: WireException,
    /// RestStatus name
    pub status: String,
    pub node_id: String,
}

/// IndicesShardStoresResponse.writeTo: per index (in the order given),
/// per shard (an int key), the store statuses; then the failures
pub fn write_response(out: &mut StreamOut, indices: &[(String, Vec<(i32, Vec<StoreStatus>)>)], failures: &[StoreFailure]) {
    out.write_vint(indices.len() as i32);
    for (name, shards) in indices {
        out.write_string(name);
        out.write_vint(shards.len() as i32);
        for (shard, statuses) in shards {
            out.write_int(*shard);
            out.write_vint(statuses.len() as i32);
            for s in statuses {
                s.node.write_to(out);
                out.write_optional_string(s.allocation_id.as_deref());
                out.write_byte(s.allocation);
                match &s.store_exception {
                    Some(e) => {
                        out.write_bool(true);
                        e.write(out);
                    }
                    None => out.write_bool(false),
                }
            }
        }
    }
    out.write_vint(failures.len() as i32);
    for f in failures {
        out.write_optional_string(Some(&f.index));
        out.write_vint(f.shard);
        f.cause.write(out);
        out.write_string(&f.status);
        out.write_string(&f.node_id);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn the_request_reads_back() {
        let version = TransportVersion::current();
        let request = ShardStoresRequest {
            header: MasterNodeHeader {
                master_node_timeout: es_index::rollover::TimeValue::parse("30s", "t").unwrap(),
                master_term: 3,
            },
            local: false,
            indices: vec!["i".to_string()],
            statuses: vec![1, 2],
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: true,
                match_open: true,
                match_closed: true,
                include_hidden: true,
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
            max_concurrent_shard_requests: 100,
        };
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        assert_eq!(ShardStoresRequest::read(&out.into_bytes(), version).unwrap(), request);
    }
}
