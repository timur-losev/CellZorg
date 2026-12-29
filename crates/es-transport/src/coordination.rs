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
//   transport/BytesTransportRequest.java (writeThin: the bytes' length,
//     then the bytes)
//   cluster/coordination/JoinHelper.java (JOIN_ACTION_NAME,
//     JOIN_PING_ACTION_NAME, JoinPingRequest)
//   cluster/coordination/JoinRequest.java, Join.java (StreamInput
//     constructors, writeTo)
//   cluster/coordination/JoinValidationService.java
//     (JOIN_VALIDATE_ACTION_NAME, maybeSerializeClusterState: the state
//     compressed, readClusterState)
//   cluster/coordination/PublicationTransportHandler.java
//     (PUBLISH_STATE_ACTION_NAME, COMMIT_STATE_ACTION_NAME,
//     serializeFullClusterState: a true flag then the state, compressed)
//   cluster/coordination/PublishResponse.java, PublishWithJoinResponse.java,
//     ApplyCommitRequest.java, TermVersionRequest.java (wire forms)
//   cluster/coordination/StatefulPreVoteCollector.java
//     (REQUEST_PRE_VOTE_ACTION_NAME), PreVoteRequest.java (StreamInput
//     constructor)
//   cluster/coordination/FollowersChecker.java (FOLLOWER_CHECK_ACTION_NAME,
//     FollowerCheckRequest)
//   cluster/coordination/LeaderChecker.java (LEADER_CHECK_ACTION_NAME,
//     LeaderCheckRequest)
//
// The cluster coordination actions between nodes, as the transport
// protocol carries them. This node is the elected master of a cluster it
// alone is master-eligible in; the actions here are what other nodes
// send it to find it and follow it.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::cluster_state::CompatibilityVersions;
use crate::discovery::DiscoveryNode;

/// PeerFinder.REQUEST_PEERS_ACTION_NAME
pub const REQUEST_PEERS_ACTION_NAME: &str = "internal:discovery/request_peers";

/// JoinHelper.JOIN_ACTION_NAME
pub const JOIN_ACTION_NAME: &str = "internal:cluster/coordination/join";
/// JoinHelper.JOIN_PING_ACTION_NAME
pub const JOIN_PING_ACTION_NAME: &str = "internal:cluster/coordination/join/ping";
/// JoinValidationService.JOIN_VALIDATE_ACTION_NAME
pub const JOIN_VALIDATE_ACTION_NAME: &str = "internal:cluster/coordination/join/validate";
/// PublicationTransportHandler.PUBLISH_STATE_ACTION_NAME
pub const PUBLISH_STATE_ACTION_NAME: &str = "internal:cluster/coordination/publish_state";
/// PublicationTransportHandler.COMMIT_STATE_ACTION_NAME
pub const COMMIT_STATE_ACTION_NAME: &str = "internal:cluster/coordination/commit_state";
/// StatefulPreVoteCollector.REQUEST_PRE_VOTE_ACTION_NAME
pub const REQUEST_PRE_VOTE_ACTION_NAME: &str = "internal:cluster/request_pre_vote";
/// FollowersChecker.FOLLOWER_CHECK_ACTION_NAME
pub const FOLLOWER_CHECK_ACTION_NAME: &str = "internal:coordination/fault_detection/follower_check";
/// LeaderChecker.LEADER_CHECK_ACTION_NAME
pub const LEADER_CHECK_ACTION_NAME: &str = "internal:coordination/fault_detection/leader_check";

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

/// Join: a vote of `voting_node` for `master_candidate_node` in `term`,
/// with the state the voter last accepted
#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    pub voting_node: DiscoveryNode,
    pub master_candidate_node: DiscoveryNode,
    pub term: i64,
    pub last_accepted_term: i64,
    pub last_accepted_version: i64,
}

impl Join {
    /// new Join(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> Result<Join> {
        Ok(Join {
            voting_node: DiscoveryNode::read(input)?,
            master_candidate_node: DiscoveryNode::read(input)?,
            term: input.read_long()?,
            last_accepted_term: input.read_long()?,
            last_accepted_version: input.read_long()?,
        })
    }

    /// Join.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        self.voting_node.write_to(out);
        self.master_candidate_node.write_to(out);
        out.write_long(self.term);
        out.write_long(self.last_accepted_term);
        out.write_long(self.last_accepted_version);
    }
}

fn read_optional_join(input: &mut StreamIn<'_>) -> Result<Option<Join>> {
    Ok(if input.read_bool()? { Some(Join::read(input)?) } else { None })
}

fn write_optional_join(join: &Option<Join>, out: &mut StreamOut) {
    match join {
        Some(j) => {
            out.write_bool(true);
            j.write(out);
        }
        None => out.write_bool(false),
    }
}

/// JoinRequest: the joining node, its compatibility versions and features,
/// the lowest term it accepts, and its vote, if it is master-eligible
#[derive(Debug, Clone, PartialEq)]
pub struct JoinRequest {
    pub source_node: DiscoveryNode,
    pub compatibility_versions: CompatibilityVersions,
    pub features: Vec<String>,
    pub minimum_term: i64,
    pub optional_join: Option<Join>,
}

impl JoinRequest {
    /// new JoinRequest(StreamInput)
    pub fn read(body: &[u8]) -> Result<JoinRequest> {
        let mut input = StreamIn::new(body);
        read_parent_task_id(&mut input)?;
        let source_node = DiscoveryNode::read(&mut input)?;
        let compatibility_versions = CompatibilityVersions::read(&mut input)?;
        let n = input.read_count()?;
        let mut features = Vec::with_capacity(n);
        for _ in 0..n {
            features.push(input.read_string()?);
        }
        let minimum_term = input.read_long()?;
        let optional_join = read_optional_join(&mut input)?;
        expect_end(&input, "join request")?;
        Ok(JoinRequest { source_node, compatibility_versions, features, minimum_term, optional_join })
    }

    /// JoinRequest.writeTo (no parent task)
    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        self.source_node.write_to(out);
        self.compatibility_versions.write(out);
        out.write_string_collection(&self.features);
        out.write_long(self.minimum_term);
        write_optional_join(&self.optional_join, out);
    }

    /// JoinRequest.getTerm: the vote's term, else the minimum term
    pub fn term(&self) -> i64 {
        self.optional_join.as_ref().map_or(self.minimum_term, |j| j.term)
    }
}

fn expect_end(input: &StreamIn<'_>, what: &str) -> Result<()> {
    if input.remaining() > 0 {
        return Err(StreamError(format!("the {what} has {} bytes left after its end", input.remaining())));
    }
    Ok(())
}

/// A request with no parent task and no field of its own (JoinPingRequest)
pub fn empty_request() -> Vec<u8> {
    let mut out = StreamOut::new();
    out.write_string("");
    out.into_bytes()
}

/// BytesTransportRequest.writeThin, then its bytes: no parent task, the
/// length, the bytes
fn bytes_request(bytes: &[u8]) -> Vec<u8> {
    let mut out = StreamOut::new();
    out.write_string("");
    out.write_vint(bytes.len() as i32);
    let mut v = out.into_bytes();
    v.extend_from_slice(bytes);
    v
}

/// The join validation request: the cluster state (ClusterState.writeTo
/// bytes) compressed
pub fn join_validate_request(state: &[u8]) -> Vec<u8> {
    bytes_request(&es_codec::index_metadata::compress(state))
}

/// The publish request of a full cluster state: a true flag (full, not a
/// diff) then the state, compressed
pub fn full_publish_request(state: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(state.len() + 1);
    raw.push(1);
    raw.extend_from_slice(state);
    bytes_request(&es_codec::index_metadata::compress(&raw))
}

/// The payload of a BytesTransportRequest, uncompressed: the bytes after
/// the parent task and the length
pub fn read_bytes_request(body: &[u8]) -> Result<Vec<u8>> {
    let mut input = StreamIn::new(body);
    read_parent_task_id(&mut input)?;
    let bytes = input.read_byte_array()?;
    expect_end(&input, "bytes request")?;
    es_codec::cluster_state::uncompress(&bytes).map_err(|e| StreamError(format!("can't uncompress the request: {e}")))
}

/// PublishWithJoinResponse: the term and version the node accepted, and
/// its vote for the master in that term, if it gives one
#[derive(Debug, Clone, PartialEq)]
pub struct PublishWithJoinResponse {
    pub term: i64,
    pub version: i64,
    pub optional_join: Option<Join>,
}

impl PublishWithJoinResponse {
    /// new PublishWithJoinResponse(StreamInput)
    pub fn read(body: &[u8]) -> Result<PublishWithJoinResponse> {
        let mut input = StreamIn::new(body);
        let term = input.read_long()?;
        let version = input.read_long()?;
        let optional_join = read_optional_join(&mut input)?;
        expect_end(&input, "publish response")?;
        Ok(PublishWithJoinResponse { term, version, optional_join })
    }

    /// PublishWithJoinResponse.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_long(self.term);
        out.write_long(self.version);
        write_optional_join(&self.optional_join, out);
    }
}

/// ApplyCommitRequest (a TermVersionRequest): the master, the term and
/// version to commit, no parent task
pub fn apply_commit_request(source: &DiscoveryNode, term: i64, version: i64) -> Vec<u8> {
    let mut out = StreamOut::new();
    out.write_string("");
    source.write_to(&mut out);
    out.write_long(term);
    out.write_long(version);
    out.into_bytes()
}

/// FollowerCheckRequest: the master's term and the master, no parent task
pub fn follower_check_request(term: i64, sender: &DiscoveryNode) -> Vec<u8> {
    let mut out = StreamOut::new();
    out.write_string("");
    out.write_long(term);
    sender.write_to(&mut out);
    out.into_bytes()
}

/// LeaderCheckRequest(StreamInput): the node checking its leader
/// PreVoteRequest(StreamInput): the candidate and its current term
pub fn read_pre_vote_request(body: &[u8]) -> Result<(DiscoveryNode, i64)> {
    let mut input = StreamIn::new(body);
    read_parent_task_id(&mut input)?;
    let source = DiscoveryNode::read(&mut input)?;
    let term = input.read_long()?;
    expect_end(&input, "pre-vote request")?;
    Ok((source, term))
}

pub fn read_leader_check_request(body: &[u8]) -> Result<DiscoveryNode> {
    let mut input = StreamIn::new(body);
    read_parent_task_id(&mut input)?;
    let sender = DiscoveryNode::read(&mut input)?;
    expect_end(&input, "leader check request")?;
    Ok(sender)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 9.6.0 master-eligible node's pre-vote request (captured on the
    /// wire, its attribute names replaced by names of the same length).
    #[test]
    fn a_pre_vote_request_reads() {
        let (source, term) = read_pre_vote_request(include_bytes!("../testdata/pre_vote_request.bin")).unwrap();
        assert_eq!(source.name, "es6");
        assert_eq!(source.roles, ["master"]);
        assert_eq!(term, 36);
    }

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

    /// The join of that node, the checks and the publication's response
    /// and commit between it and its master (captured on the wire).
    #[test]
    fn elasticsearch_join_messages_read_and_rewrite() {
        let bytes = include_bytes!("../testdata/join_request.bin");
        let join = JoinRequest::read(bytes).unwrap();
        assert_eq!(join.source_node.name, "es4");
        assert_eq!(join.compatibility_versions.transport_version, 9_610_006);
        assert!(join.compatibility_versions.system_index_mappings.iter().any(|(n, _, _)| n == ".tasks"));
        assert!(!join.features.is_empty());
        // even a node that is not master-eligible joins with a vote in the
        // master's term
        assert_eq!((join.minimum_term, join.term()), (1, 1));
        let vote = join.optional_join.clone().unwrap();
        assert_eq!((vote.voting_node.name.as_str(), vote.master_candidate_node.name.as_str()), ("es4", "es3"));
        let mut out = StreamOut::new();
        join.write(&mut out);
        assert_eq!(out.into_bytes(), bytes.to_vec());

        let es4 = join.source_node;
        assert_eq!(read_leader_check_request(include_bytes!("../testdata/leader_check_request.bin")).unwrap(), es4);

        let bytes = include_bytes!("../testdata/publish_response.bin");
        let response = PublishWithJoinResponse::read(bytes).unwrap();
        assert_eq!((response.term, response.version), (1, 26));
        // the follower's join in the master's term, which a master that is
        // not collecting votes ignores
        let vote = response.optional_join.clone().unwrap();
        assert_eq!((vote.voting_node.name.as_str(), vote.master_candidate_node.name.as_str(), vote.term), ("es4", "es3", 1));
        let mut out = StreamOut::new();
        response.write(&mut out);
        assert_eq!(out.into_bytes(), bytes.to_vec());

        // the master as it writes itself (a node's attributes are an
        // immutable map whose iteration order differs between JVMs, so the
        // follower writes them in another order)
        let commit = include_bytes!("../testdata/commit_request.bin");
        let es3 = DiscoveryNode::read(&mut StreamIn::new(&commit[1..])).unwrap();
        assert_eq!((es3.id.as_str(), es3.ephemeral_id.as_str()), (vote.master_candidate_node.id.as_str(), vote.master_candidate_node.ephemeral_id.as_str()));
        assert_eq!(apply_commit_request(&es3, 1, 26), commit.to_vec());
        assert_eq!(follower_check_request(1, &es3), include_bytes!("../testdata/follower_check_request.bin").to_vec());
        assert_eq!(empty_request(), vec![0]);
    }

    #[test]
    fn a_published_state_reads_back() {
        let state = b"the state".to_vec();
        let request = full_publish_request(&state);
        let payload = read_bytes_request(&request).unwrap();
        assert_eq!((payload[0], &payload[1..]), (1, &state[..]));
        assert_eq!(read_bytes_request(&join_validate_request(&state)).unwrap(), state);
    }
}
