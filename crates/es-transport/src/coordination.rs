// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   discovery/PeerFinder.java (REQUEST_PEERS_ACTION_NAME, handlePeersRequest)
//   discovery/PeersRequest.java (StreamInput constructor, writeTo)
//   cluster/coordination/PeersResponse.java (StreamInput constructor,
//     writeTo)
//   transport/TransportRequest.java (the parent task id)
//
// The cluster coordination actions between nodes, as the transport
// protocol carries them. This node is the elected master of a cluster it
// alone is master-eligible in; the actions here are what other nodes
// send it to find it and follow it.

use es_codec::stream::{Result, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;

/// PeerFinder.REQUEST_PEERS_ACTION_NAME
pub const REQUEST_PEERS_ACTION_NAME: &str = "internal:discovery/request_peers";

/// TransportRequest(StreamInput): the parent task (a node id, empty for
/// none, then the task's id)
fn read_parent_task_id(input: &mut StreamIn<'_>) -> Result<()> {
    if !input.read_string()?.is_empty() {
        input.read_long()?;
    }
    Ok(())
}

/// PeersRequest: the node asking and the peers it knows
#[derive(Debug, Clone, PartialEq)]
pub struct PeersRequest {
    pub source_node: DiscoveryNode,
    pub known_peers: Vec<DiscoveryNode>,
}

impl PeersRequest {
    /// new PeersRequest(StreamInput)
    pub fn read(body: &[u8]) -> Result<PeersRequest> {
        let mut input = StreamIn::new(body);
        read_parent_task_id(&mut input)?;
        let source_node = DiscoveryNode::read(&mut input)?;
        let n = input.read_count()?;
        let mut known_peers = Vec::with_capacity(n);
        for _ in 0..n {
            known_peers.push(DiscoveryNode::read(&mut input)?);
        }
        Ok(PeersRequest { source_node, known_peers })
    }

    /// PeersRequest.writeTo (no parent task)
    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        self.source_node.write_to(out);
        out.write_vint(self.known_peers.len() as i32);
        for n in &self.known_peers {
            n.write_to(out);
        }
    }
}

/// PeersResponse: the master the node knows of, its known peers, its term
#[derive(Debug, Clone, PartialEq)]
pub struct PeersResponse {
    pub master_node: Option<DiscoveryNode>,
    pub known_peers: Vec<DiscoveryNode>,
    pub term: i64,
}

impl PeersResponse {
    /// PeersResponse.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        match &self.master_node {
            Some(n) => {
                out.write_bool(true);
                n.write_to(out);
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.known_peers.len() as i32);
        for n in &self.known_peers {
            n.write_to(out);
        }
        out.write_long(self.term);
    }

    /// new PeersResponse(StreamInput)
    pub fn read(body: &[u8]) -> Result<PeersResponse> {
        let mut input = StreamIn::new(body);
        let master_node = if input.read_bool()? { Some(DiscoveryNode::read(&mut input)?) } else { None };
        let n = input.read_count()?;
        let mut known_peers = Vec::with_capacity(n);
        for _ in 0..n {
            known_peers.push(DiscoveryNode::read(&mut input)?);
        }
        let term = input.read_long()?;
        Ok(PeersResponse { master_node, known_peers, term })
    }
}

/// PeerFinder.handlePeersRequest on the elected master: the finder is
/// inactive, so the answer is the leader, no peers, and the current term.
pub fn handle_peers_request(body: &[u8], local: &DiscoveryNode, current_term: i64) -> Result<Vec<u8>> {
    let _request = PeersRequest::read(body)?;
    let mut out = StreamOut::new();
    PeersResponse { master_node: Some(local.clone()), known_peers: Vec::new(), term: current_term }.write(&mut out);
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 9.6.0 coordinating-only node asking a 9.6.0 master for peers, and
    /// the master's answer (captured on the wire).
    #[test]
    fn elasticsearch_peers_messages_read_and_rewrite() {
        let request = PeersRequest::read(include_bytes!("../testdata/peers_request.bin")).unwrap();
        assert_eq!(request.source_node.name, "es4");
        assert!(request.source_node.roles.is_empty());
        // the master it found at its seed address
        let known: Vec<&str> = request.known_peers.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(known, ["es3"]);

        let bytes = include_bytes!("../testdata/peers_response.bin");
        let response = PeersResponse::read(bytes).unwrap();
        let master = response.master_node.clone().unwrap();
        assert_eq!((master.name.as_str(), response.term, response.known_peers.len()), ("es3", 1, 0));
        let mut out = StreamOut::new();
        response.write(&mut out);
        assert_eq!(out.into_bytes(), bytes.to_vec());

        // the elected master's answer
        let ours = handle_peers_request(include_bytes!("../testdata/peers_request.bin"), &master, 1).unwrap();
        assert_eq!(ours, bytes.to_vec());
    }
}
