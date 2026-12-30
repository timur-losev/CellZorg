// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   gateway/TransportNodesListGatewayStartedShards.java (ACTION_NAME,
//     NodeRequest and NodeGatewayStartedShards: StreamInput constructors,
//     writeTo)
//   action/support/nodes/BaseNodeResponse.java (the node first)
//   transport/AbstractTransportRequest.java (the parent task)
//   index/shard/ShardId.java (writeTo)
//
// The node level request a node sends each data node to learn what it
// holds on disk of one shard (the shard stores API, the gateway's
// allocation of primaries): the allocation id of the copy whose state it
// finds, whether that copy was a primary, and the failure reading its
// store, if any.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::{read_full_exception, FullException, WireException};
use crate::get::ShardId;

/// TransportNodesListGatewayStartedShards.ACTION_NAME
pub const ACTION_NAME: &str = "internal:gateway/local/started_shards";

/// The node level action (TransportNodesAction: the name with [n])
pub const NODE_ACTION_NAME: &str = "internal:gateway/local/started_shards[n]";

/// TransportNodesListGatewayStartedShards.NodeRequest: no parent task,
/// the shard, and the index's custom data path ("" for none)
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRequest {
    pub shard_id: ShardId,
    pub custom_data_path: String,
}

impl NodeRequest {
    pub fn read(body: &[u8]) -> Result<NodeRequest> {
        let mut input = StreamIn::new(body);
        // TaskId: a node id, then the task's id when there is one
        if !input.read_string()?.is_empty() {
            input.read_long()?;
        }
        let shard_id = ShardId {
            index: input.read_string()?,
            index_uuid: input.read_string()?,
            shard: input.read_vint()?,
        };
        let custom_data_path = input.read_string()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the started shards request has {} bytes left after its end", input.remaining())));
        }
        Ok(NodeRequest { shard_id, custom_data_path })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        self.shard_id.write(out);
        out.write_string(&self.custom_data_path);
    }
}

/// NodeGatewayStartedShards as a node answers it
#[derive(Debug, Clone)]
pub struct NodeGatewayStartedShards {
    pub node: DiscoveryNode,
    /// the allocation id of the copy found on the node (none: no copy)
    pub allocation_id: Option<String>,
    pub primary: bool,
    pub store_exception: Option<FullException>,
}

impl NodeGatewayStartedShards {
    pub fn read(body: &[u8]) -> Result<NodeGatewayStartedShards> {
        let mut input = StreamIn::new(body);
        let node = DiscoveryNode::read(&mut input)?;
        let allocation_id = input.read_optional_string()?;
        let primary = input.read_bool()?;
        let store_exception = if input.read_bool()? { read_full_exception(&mut input)? } else { None };
        if input.remaining() > 0 {
            return Err(StreamError(format!("the started shards answer has {} bytes left after its end", input.remaining())));
        }
        Ok(NodeGatewayStartedShards { node, allocation_id, primary, store_exception })
    }
}

/// NodeGatewayStartedShards.writeTo of this node's answer
pub fn write_answer(out: &mut StreamOut, node: &DiscoveryNode, allocation_id: Option<&str>, primary: bool, store_exception: Option<&WireException>) {
    node.write_to(out);
    out.write_optional_string(allocation_id);
    out.write_bool(primary);
    match store_exception {
        Some(e) => {
            out.write_bool(true);
            e.write(out);
        }
        None => out.write_bool(false),
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn the_request_and_the_answer_read_back() {
        let request = NodeRequest {
            shard_id: ShardId { index: "i".to_string(), index_uuid: "u".to_string(), shard: 2 },
            custom_data_path: String::new(),
        };
        let mut out = StreamOut::new();
        request.write(&mut out);
        assert_eq!(NodeRequest::read(&out.into_bytes()).unwrap(), request);

        let node = DiscoveryNode {
            name: "n".into(),
            id: "n1".into(),
            ephemeral_id: "e".into(),
            host_name: "127.0.0.1".into(),
            host_address: "127.0.0.1".into(),
            address: crate::discovery::TransportAddress::of(&"127.0.0.1:9300".parse().unwrap()),
            attributes: Vec::new(),
            roles: vec!["data".into()],
            version: 9_06_00_99,
            min_index_version: 8_00_00_99,
            min_read_only_index_version: 7_00_00_99,
            max_index_version: 9_000_000,
            external_id: "n".into(),
        };
        let mut out = StreamOut::new();
        write_answer(&mut out, &node, Some("aid"), true, Some(&WireException::illegal_state("corrupt")));
        let read = NodeGatewayStartedShards::read(&out.into_bytes()).unwrap();
        assert_eq!((read.node.id.as_str(), read.allocation_id.as_deref(), read.primary), ("n1", Some("aid"), true));
        assert_eq!(read.store_exception.unwrap().message.as_deref(), Some("corrupt"));
    }
}
