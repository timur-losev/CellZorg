// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/cluster/state/RemoteClusterStateRequest.java (the request
//     a remote cluster connection sniffs nodes with)
//   action/admin/cluster/state/TransportRemoteClusterStateAction.java,
//   action/admin/cluster/state/TransportClusterStateAction.java
//     (buildResponse: what a response holds when only the nodes are asked)
//   action/admin/cluster/state/ClusterStateResponse.java (writeTo)
//   action/support/master/MasterNodeRequest.java,
//   action/support/master/MasterNodeReadRequest.java (their fields)
//   action/support/IndicesOptions.java (readIndicesOptions, the options'
//     ordinals)
//   cluster/ClusterState.java (writeTo)
//   cluster/metadata/Metadata.java, cluster/metadata/ProjectMetadata.java,
//   cluster/metadata/ProjectId.java, cluster/metadata/IndexGraveyard.java,
//   cluster/metadata/DiffableStringMap.java,
//   cluster/coordination/CoordinationMetadata.java,
//   common/settings/Settings.java (writeTo)
//   cluster/routing/GlobalRoutingTable.java, cluster/routing/RoutingTable.java,
//   cluster/node/DiscoveryNodes.java, cluster/version/CompatibilityVersions.java,
//   cluster/ClusterFeatures.java (writeCanonicalSets), cluster/block/ClusterBlocks.java
//     (writeTo)
//
// `cluster:monitor/state` as a remote cluster connection uses it in sniff
// mode: a cluster state with the nodes and nothing else but what a state
// cannot be without - the cluster UUID, the coordination metadata and an
// empty default project (with its index graveyard), an empty routing table
// for that project, no blocks and no customs.
//
// The other side, a remote cluster connection's sniff (SniffConnectionStrategy
// sends RemoteClusterStateRequest(SNIFF_REQUEST_TIMEOUT).clear().nodes(true)
// and reads the nodes of the ClusterStateResponse), reads such a response
// back: what a nodes-only state can hold and nothing else, since reading
// the other parts would need their readers.
//
// Golden bytes: the response of an Elasticsearch 9.6.0 node to the same
// request, decoded field by field.

use es_codec::stream::{StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
use crate::version::TransportVersion;

/// ClusterStateAction.NAME
pub const ACTION_NAME: &str = "cluster:monitor/state";

/// The parts of the cluster state a request asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteClusterStateRequest {
    pub routing_table: bool,
    pub nodes: bool,
    pub metadata: bool,
    pub blocks: bool,
    pub customs: bool,
    pub indices: Vec<String>,
    pub wait_for_metadata_version: Option<i64>,
}

/// StreamInput.readTimeValue: a zig-zag long and the TimeUnit ordinal.
fn read_time_value(input: &mut StreamIn<'_>) -> es_codec::stream::Result<()> {
    input.read_zlong()?;
    let unit = input.read_byte()?;
    if unit > 6 {
        return Err(es_codec::stream::StreamError(format!("Index {unit} out of bounds for length 7")));
    }
    Ok(())
}

/// StreamInput.readEnumSet: a count, then each ordinal.
fn read_enum_set(input: &mut StreamIn<'_>, values: usize) -> es_codec::stream::Result<()> {
    let n = input.read_vint()?;
    for _ in 0..n.max(0) {
        input.read_enum(values)?;
    }
    Ok(())
}

/// StreamOutput.writeTimeValue: the duration and the TimeUnit ordinal
/// (SECONDS 3, MINUTES 4).
fn write_time_value(out: &mut StreamOut, duration: i64, unit: u8) {
    out.write_zlong(duration);
    out.write_byte(unit);
}

impl RemoteClusterStateRequest {
    /// What SniffConnectionStrategy sends: a 30 second master node timeout,
    /// clear() then nodes(true), IndicesOptions.lenientExpandOpen() and the
    /// one minute DEFAULT_WAIT_FOR_NODE_TIMEOUT.
    pub fn write_sniff_request(out: &mut StreamOut, version: TransportVersion) {
        // TransportRequest: no parent task
        out.write_string("");
        // MasterNodeRequest: SNIFF_REQUEST_TIMEOUT, then the master term
        write_time_value(out, 30, 3);
        out.write_vlong(0);
        // MasterNodeReadRequest: local
        out.write_bool(false);
        for part in [false, true, false, false, false] {
            out.write_bool(part);
        }
        // no indices
        out.write_vint(0);
        // IndicesOptions.writeIndicesOptions of lenientExpandOpen:
        // ALLOW_UNAVAILABLE_CONCRETE_TARGETS, ALLOW_EMPTY_WILDCARD_EXPRESSIONS,
        // ALLOW_SELECTORS; the OPEN wildcard state; no cross-project
        // resolution
        out.write_vint(3);
        for ordinal in [0, 2, 7] {
            out.write_vint(ordinal);
        }
        out.write_vint(1);
        out.write_vint(0);
        if version.supports(TransportVersion::from_name("indices_options_resolution_mode")) {
            out.write_bool(false);
        }
        write_time_value(out, 1, 4);
        // no metadata version to wait for
        out.write_bool(false);
    }

    /// RemoteClusterStateRequest(StreamInput)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> es_codec::stream::Result<RemoteClusterStateRequest> {
        // TransportRequest: the parent task
        let node = input.read_string()?;
        if !node.is_empty() {
            input.read_long()?;
        }
        // MasterNodeRequest: the master node timeout and term
        read_time_value(input)?;
        input.read_vlong()?;
        // MasterNodeReadRequest: local
        input.read_bool()?;
        let routing_table = input.read_bool()?;
        let nodes = input.read_bool()?;
        let metadata = input.read_bool()?;
        let blocks = input.read_bool()?;
        let customs = input.read_bool()?;
        let n = input.read_vint()?;
        let mut indices = Vec::new();
        for _ in 0..n.max(0) {
            indices.push(input.read_string()?);
        }
        // IndicesOptions.readIndicesOptions: 11 options, 3 wildcard states,
        // then the cross-project mode from INDICES_OPTIONS_RESOLUTION_MODE
        read_enum_set(input, 11)?;
        read_enum_set(input, 3)?;
        if version.supports(TransportVersion::from_name("indices_options_resolution_mode")) {
            input.read_bool()?;
        }
        read_time_value(input)?;
        let wait_for_metadata_version = input.read_optional_long()?;
        Ok(RemoteClusterStateRequest { routing_table, nodes, metadata, blocks, customs, indices, wait_for_metadata_version })
    }
}

/// The coordination metadata (CoordinationMetadata).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coordination {
    pub term: i64,
    pub last_committed_config: Vec<String>,
    pub last_accepted_config: Vec<String>,
    /// (node id, node name)
    pub voting_config_exclusions: Vec<(String, String)>,
}

/// What a nodes-only cluster state response needs from the node.
#[derive(Debug, Clone)]
pub struct NodesState {
    pub cluster_name: String,
    pub version: i64,
    pub state_uuid: String,
    pub cluster_uuid: String,
    pub coordination: Coordination,
    pub master_node_id: Option<String>,
    pub nodes: Vec<DiscoveryNode>,
    /// each node's transport version (its system index mapping versions:
    /// none)
    pub node_transport_versions: Vec<(String, i32)>,
    /// each node's features
    pub node_features: Vec<(String, Vec<String>)>,
}

/// The nodes of a ClusterStateResponse to a sniff request, and what
/// identifies the cluster.
#[derive(Debug, Clone)]
pub struct SniffedState {
    pub cluster_name: String,
    pub cluster_uuid: String,
    pub master_node_id: Option<String>,
    pub nodes: Vec<DiscoveryNode>,
}

fn unexpected(what: &str, n: i64) -> es_codec::stream::StreamError {
    es_codec::stream::StreamError(format!(
        "a nodes-only cluster state with {n} {what} is not supported yet"
    ))
}

/// Requires a count of zero: what a nodes-only state does not hold.
fn expect_none(input: &mut StreamIn<'_>, what: &str) -> es_codec::stream::Result<()> {
    let n = input.read_vint()?;
    if n != 0 {
        return Err(unexpected(what, n as i64));
    }
    Ok(())
}

fn read_string_list(input: &mut StreamIn<'_>) -> es_codec::stream::Result<Vec<String>> {
    let n = input.read_vint()?;
    let mut out = Vec::new();
    for _ in 0..n.max(0) {
        out.push(input.read_string()?);
    }
    Ok(out)
}

/// ClusterStateResponse(StreamInput) of a peer that supports the
/// multi-project wire form (every peer a remote cluster connection reads
/// a state from: the CCS minimum is past it), over what a nodes-only
/// state holds.
pub fn read_sniff_response(body: &[u8], version: TransportVersion) -> es_codec::stream::Result<SniffedState> {
    if !version.supports(TransportVersion::from_name("multi_project")) {
        return Err(es_codec::stream::StreamError(format!(
            "reading the cluster state of transport version [{version}] is not supported yet"
        )));
    }
    let mut input = StreamIn::new(body);
    let input = &mut input;
    let cluster_name = input.read_string()?;
    if !input.read_bool()? {
        return Err(es_codec::stream::StreamError("the cluster state response holds no state".into()));
    }
    // ClusterState.readFrom
    input.read_string()?;
    input.read_long()?;
    input.read_string()?;
    // Metadata.readFrom
    input.read_long()?;
    let cluster_uuid = input.read_string()?;
    input.read_bool()?;
    input.read_long()?;
    read_string_list(input)?;
    read_string_list(input)?;
    let exclusions = input.read_vint()?;
    for _ in 0..exclusions.max(0) {
        input.read_string()?;
        input.read_string()?;
    }
    expect_none(input, "transient settings")?;
    expect_none(input, "persistent settings")?;
    // the hashes of consistent settings: a generic map
    let kind = input.read_byte()?;
    if kind != 10 {
        return Err(es_codec::stream::StreamError(format!("can't read hashes of consistent settings of type [{kind}]")));
    }
    expect_none(input, "hashes of consistent settings")?;
    expect_none(input, "cluster customs")?;
    expect_none(input, "reserved states")?;
    let projects = input.read_vint()?;
    for _ in 0..projects.max(0) {
        input.read_string()?;
        // ProjectMetadata.readFrom
        input.read_string()?;
        expect_none(input, "mappings")?;
        expect_none(input, "indices")?;
        expect_none(input, "templates")?;
        let customs = input.read_vint()?;
        for _ in 0..customs.max(0) {
            let name = input.read_string()?;
            if name != "index-graveyard" {
                return Err(es_codec::stream::StreamError(format!(
                    "a nodes-only cluster state with the project custom [{name}] is not supported yet"
                )));
            }
            expect_none(input, "index tombstones")?;
        }
    }
    // GlobalRoutingTable: each project's routing table, empty
    let tables = input.read_vint()?;
    for _ in 0..tables.max(0) {
        input.read_string()?;
        expect_none(input, "routed indices")?;
    }
    // DiscoveryNodes.readFrom
    let master_node_id = input.read_optional_string()?;
    input.read_vlong()?;
    let n = input.read_vint()?;
    let mut nodes = Vec::new();
    for _ in 0..n.max(0) {
        nodes.push(DiscoveryNode::read(input)?);
    }
    // each node's CompatibilityVersions
    let n = input.read_vint()?;
    for _ in 0..n.max(0) {
        input.read_string()?;
        input.read_vint()?;
        let mappings = input.read_vint()?;
        for _ in 0..mappings.max(0) {
            input.read_string()?;
            input.read_vint()?;
            input.read_int()?;
        }
    }
    // ClusterFeatures.readCanonicalSets
    let sets = input.read_vint()?;
    for _ in 0..sets.max(0) {
        read_string_list(input)?;
    }
    let n = input.read_vint()?;
    for _ in 0..n.max(0) {
        input.read_string()?;
        input.read_vint()?;
    }
    expect_none(input, "global blocks")?;
    expect_none(input, "project blocks")?;
    expect_none(input, "state customs")?;
    // waitForTimedOut
    input.read_bool()?;
    if input.remaining() > 0 {
        return Err(es_codec::stream::StreamError(format!(
            "the cluster state response has {} bytes left after its end",
            input.remaining()
        )));
    }
    Ok(SniffedState { cluster_name, cluster_uuid, master_node_id, nodes })
}

/// TransportClusterStateAction.buildResponse for a request of the nodes
/// alone, written as ClusterStateResponse.writeTo writes it. Other parts
/// of the state are refused (DIVERGENCES D-0135).
pub fn respond(request: &RemoteClusterStateRequest, state: &NodesState, version: TransportVersion) -> Result<Vec<u8>, WireException> {
    let asked: Vec<&str> = [
        (request.routing_table, "routing_table"),
        (request.metadata, "metadata"),
        (request.blocks, "blocks"),
        (request.customs, "customs"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    if !asked.is_empty() {
        return Err(WireException::illegal_argument(format!(
            "the cluster state's [{}] over the transport protocol is not supported yet",
            asked.join(", ")
        )));
    }
    if request.wait_for_metadata_version.is_some() {
        return Err(WireException::illegal_argument(
            "waiting for a metadata version over the transport protocol is not supported yet",
        ));
    }
    if !version.supports(TransportVersion::from_name("multi_project")) {
        return Err(WireException::illegal_argument(format!(
            "a cluster state for transport version [{version}] is not supported yet"
        )));
    }
    let mut out = StreamOut::new();
    // ClusterStateResponse: the cluster name, the optional state
    out.write_string(&state.cluster_name);
    out.write_bool(true);
    // ClusterState.writeTo
    out.write_string(&state.cluster_name);
    out.write_long(state.version);
    out.write_string(&state.state_uuid);
    write_metadata(&mut out, state);
    // GlobalRoutingTable: the default project's empty routing table
    out.write_vint(1);
    out.write_string(DEFAULT_PROJECT);
    out.write_vint(0);
    if request.nodes {
        // DiscoveryNodes.writeTo
        out.write_optional_string(state.master_node_id.as_deref());
        out.write_vlong(0);
        out.write_vint(state.nodes.len() as i32);
        for n in &state.nodes {
            n.write_to(&mut out);
        }
        // the nodes' CompatibilityVersions
        out.write_vint(state.node_transport_versions.len() as i32);
        for (id, tv) in &state.node_transport_versions {
            out.write_string(id);
            out.write_vint(*tv);
            out.write_vint(0);
        }
        write_features(&mut out, &state.node_features);
    } else {
        out.write_optional_string(None);
        out.write_vlong(0);
        out.write_vint(0);
        out.write_vint(0);
        write_features(&mut out, &[]);
    }
    // ClusterBlocks: no global block, no project blocks
    out.write_vint(0);
    out.write_vint(0);
    // the state's customs
    out.write_vint(0);
    // waitForTimedOut
    out.write_bool(false);
    Ok(out.into_bytes())
}

/// ProjectId.DEFAULT
const DEFAULT_PROJECT: &str = "default";

/// Metadata.writeTo of Metadata.builder() with the cluster UUID and the
/// coordination metadata, and an empty default project.
fn write_metadata(out: &mut StreamOut, state: &NodesState) {
    out.write_long(0);
    out.write_string(&state.cluster_uuid);
    out.write_bool(false);
    let c = &state.coordination;
    out.write_long(c.term);
    out.write_string_collection(&c.last_committed_config);
    out.write_string_collection(&c.last_accepted_config);
    out.write_vint(c.voting_config_exclusions.len() as i32);
    for (id, name) in &c.voting_config_exclusions {
        out.write_string(id);
        out.write_string(name);
    }
    // the transient and persistent settings
    out.write_vint(0);
    out.write_vint(0);
    // the hashes of consistent settings: an empty generic map
    out.write_byte(10);
    out.write_vint(0);
    // the cluster customs, the reserved state
    out.write_vint(0);
    out.write_vint(0);
    // the projects: the default one
    out.write_vint(1);
    out.write_string(DEFAULT_PROJECT);
    // ProjectMetadata.writeTo: id, mappings, indices, templates, customs
    out.write_string(DEFAULT_PROJECT);
    out.write_vint(0);
    out.write_vint(0);
    out.write_vint(0);
    // the index graveyard every project has, without tombstones
    out.write_vint(1);
    out.write_string("index-graveyard");
    out.write_vint(0);
}

/// ClusterFeatures.writeCanonicalSets: each distinct feature set once,
/// then each node's set by index.
fn write_features(out: &mut StreamOut, features: &[(String, Vec<String>)]) {
    let mut sets: Vec<&Vec<String>> = Vec::new();
    let mut index = Vec::new();
    for (node, set) in features {
        let i = match sets.iter().position(|s| *s == set) {
            Some(i) => i,
            None => {
                sets.push(set);
                sets.len() - 1
            }
        };
        index.push((node, i));
    }
    out.write_vint(sets.len() as i32);
    for s in &sets {
        out.write_string_collection(s);
    }
    out.write_vint(index.len() as i32);
    for (node, i) in index {
        out.write_string(node);
        out.write_vint(i as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sniff_request() -> Vec<u8> {
        let mut out = StreamOut::new();
        RemoteClusterStateRequest::write_sniff_request(&mut out, TransportVersion::current());
        out.into_bytes()
    }

    #[test]
    fn the_sniff_request_reads_to_its_end() {
        let bytes = sniff_request();
        let mut input = StreamIn::new(&bytes);
        let r = RemoteClusterStateRequest::read(&mut input, TransportVersion::current()).unwrap();
        assert!(r.nodes && !r.metadata && !r.routing_table && !r.blocks && !r.customs);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn a_response_reads_back() {
        let node = DiscoveryNode {
            name: "n".into(),
            id: "id1".into(),
            ephemeral_id: "e".into(),
            host_name: "h".into(),
            host_address: "127.0.0.1".into(),
            address: crate::discovery::TransportAddress::of(&"127.0.0.1:9300".parse().unwrap()),
            attributes: vec![],
            roles: vec!["master".into()],
            version: 9_06_00_99,
            min_index_version: 1,
            min_read_only_index_version: 1,
            max_index_version: 1,
            external_id: "n".into(),
        };
        let state = NodesState {
            cluster_name: "c".into(),
            version: 3,
            state_uuid: "u".into(),
            cluster_uuid: "cu".into(),
            coordination: Coordination { term: 1, last_committed_config: vec!["id1".into()], last_accepted_config: vec!["id1".into()], voting_config_exclusions: vec![] },
            master_node_id: Some("id1".into()),
            nodes: vec![node.clone()],
            node_transport_versions: vec![("id1".into(), 9_610_006)],
            node_features: vec![("id1".into(), vec!["f".into()])],
        };
        let r = RemoteClusterStateRequest::read(&mut StreamIn::new(&sniff_request()), TransportVersion::current()).unwrap();
        let body = respond(&r, &state, TransportVersion::current()).unwrap();
        let read = read_sniff_response(&body, TransportVersion::current()).unwrap();
        assert_eq!((read.cluster_name.as_str(), read.cluster_uuid.as_str()), ("c", "cu"));
        assert_eq!(read.master_node_id.as_deref(), Some("id1"));
        assert_eq!(read.nodes, vec![node]);
    }

    #[test]
    fn other_parts_are_refused() {
        let mut r = RemoteClusterStateRequest::read(&mut StreamIn::new(&sniff_request()), TransportVersion::current()).unwrap();
        r.metadata = true;
        r.blocks = true;
        let state = NodesState {
            cluster_name: "c".into(),
            version: 1,
            state_uuid: "u".into(),
            cluster_uuid: "cu".into(),
            coordination: Coordination::default(),
            master_node_id: None,
            nodes: vec![],
            node_transport_versions: vec![],
            node_features: vec![],
        };
        let e = respond(&r, &state, TransportVersion::current()).unwrap_err();
        assert_eq!(e.message.as_deref(), Some("the cluster state's [metadata, blocks] over the transport protocol is not supported yet"));
    }
}
