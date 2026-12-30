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
// for that project, no blocks and no customs. The customs this node
// models: HealthMetadata.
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

use crate::blocks::ClusterBlocks;
use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
pub use crate::metadata::Coordination;
use crate::metadata::{Metadata, Project, ProjectCustom, DEFAULT_PROJECT};
use crate::routing_table::{write_routing_table, IndexRoutingTable};
use crate::search::IndicesOptions;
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
    pub indices_options: IndicesOptions,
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
        let indices_options = IndicesOptions::read(input, version).map_err(|e| es_codec::stream::StreamError(e.to_string()))?;
        read_time_value(input)?;
        let wait_for_metadata_version = input.read_optional_long()?;
        Ok(RemoteClusterStateRequest {
            routing_table,
            nodes,
            metadata,
            blocks,
            customs,
            indices,
            indices_options,
            wait_for_metadata_version,
        })
    }
}

/// What a cluster state response holds, shaped by the node as
/// TransportClusterStateAction.buildResponse shapes it for the request.
#[derive(Debug, Clone)]
pub struct ServedState {
    pub cluster_name: String,
    pub version: i64,
    pub state_uuid: String,
    /// the metadata: the whole of it, that of the requested indices, or
    /// (metadata not asked for) the cluster UUID, the coordination metadata
    /// and an empty default project
    pub metadata: Metadata,
    pub master_node_id: Option<String>,
    /// DiscoveryNodes.nodeLeftGeneration: how many times a node left
    pub node_left_generation: i64,
    pub nodes: Vec<DiscoveryNode>,
    /// each node's CompatibilityVersions
    pub node_versions: Vec<(String, CompatibilityVersions)>,
    /// each node's features
    pub node_features: Vec<(String, Vec<String>)>,
    /// the default project's routing table (empty unless asked for)
    pub routing: Vec<IndexRoutingTable>,
    /// the blocks (empty unless asked for)
    pub blocks: ClusterBlocks,
    /// the state's customs (empty unless asked for)
    pub customs: Vec<StateCustom>,
}

/// The cluster state customs this node models (ClusterState.Custom)
#[derive(Debug, Clone, PartialEq)]
pub enum StateCustom {
    /// HealthMetadata ("health")
    Health(crate::health_metadata::HealthMetadata),
}

impl StateCustom {
    /// getWriteableName
    pub fn name(&self) -> &'static str {
        match self {
            StateCustom::Health(_) => crate::health_metadata::TYPE,
        }
    }

    /// StreamOutput.writeNamedWriteable: the name, then the custom (each
    /// supports every compatible version)
    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string(self.name());
        match self {
            StateCustom::Health(h) => h.write(out, version),
        }
    }

    /// StreamInput.readNamedWriteable of a custom this node models
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> es_codec::stream::Result<StateCustom> {
        let name = input.read_string()?;
        match name.as_str() {
            crate::health_metadata::TYPE => {
                Ok(StateCustom::Health(crate::health_metadata::HealthMetadata::read(input, version)?))
            }
            _ => Err(es_codec::stream::StreamError(format!("the cluster state custom [{name}] is not supported yet"))),
        }
    }
}

/// CompatibilityVersions: a node's transport version and the mappings
/// versions (version, hash) of its system indices, by index name
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityVersions {
    pub transport_version: i32,
    pub system_index_mappings: Vec<(String, i32, i32)>,
}

impl CompatibilityVersions {
    /// a node's versions with no system index mappings versions
    pub fn of(transport_version: i32) -> CompatibilityVersions {
        CompatibilityVersions { transport_version, system_index_mappings: Vec::new() }
    }

    /// CompatibilityVersions.readVersion
    pub fn read(input: &mut StreamIn<'_>) -> es_codec::stream::Result<CompatibilityVersions> {
        let transport_version = input.read_vint()?;
        let n = input.read_count()?;
        let mut system_index_mappings = Vec::with_capacity(n);
        for _ in 0..n {
            // SystemIndexDescriptor.MappingsVersion: vint version, int hash
            system_index_mappings.push((input.read_string()?, input.read_vint()?, input.read_int()?));
        }
        Ok(CompatibilityVersions { transport_version, system_index_mappings })
    }

    /// CompatibilityVersions.writeTo (the mappings in the order read)
    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.transport_version);
        out.write_vint(self.system_index_mappings.len() as i32);
        for (name, version, hash) in &self.system_index_mappings {
            out.write_string(name);
            out.write_vint(*version);
            out.write_int(*hash);
        }
    }
}

/// The metadata of a response that does not ask for it: the cluster UUID,
/// the coordination metadata, and the default project with no index and
/// an empty index graveyard (ProjectMetadata.builder(id)).
pub fn bare_metadata(cluster_uuid: &str, coordination: Coordination) -> Metadata {
    Metadata {
        cluster_uuid: cluster_uuid.to_string(),
        coordination,
        project: Project { customs: vec![ProjectCustom::IndexGraveyard(Vec::new())], ..Default::default() },
        ..Default::default()
    }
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
/// a state from: the CCS minimum is past it).
pub fn read_sniff_response(body: &[u8], version: TransportVersion) -> es_codec::stream::Result<SniffedState> {
    let state = read_state_response(body, version)?;
    Ok(SniffedState {
        cluster_name: state.cluster_name,
        cluster_uuid: state.metadata.cluster_uuid,
        master_node_id: state.master_node_id,
        nodes: state.nodes,
    })
}

/// A ClusterStateResponse read back
#[derive(Debug, Clone)]
pub struct ReadState {
    pub cluster_name: String,
    pub version: i64,
    pub state_uuid: String,
    pub metadata: Metadata,
    pub master_node_id: Option<String>,
    pub nodes: Vec<DiscoveryNode>,
    pub routing: Vec<IndexRoutingTable>,
    pub blocks: ClusterBlocks,
    pub customs: Vec<StateCustom>,
}

/// ClusterStateResponse(StreamInput) of a state whose parts this node
/// models (Metadata::read says which).
pub fn read_state_response(body: &[u8], version: TransportVersion) -> es_codec::stream::Result<ReadState> {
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
    let state_version = input.read_long()?;
    let state_uuid = input.read_string()?;
    let metadata = Metadata::read(input, version)?;
    // GlobalRoutingTable: each project's routing table
    let mut routing = Vec::new();
    let tables = input.read_vint()?;
    for _ in 0..tables.max(0) {
        input.read_string()?;
        routing.extend(crate::routing_table::read_routing_table(input, version)?);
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
        CompatibilityVersions::read(input)?;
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
    let blocks = ClusterBlocks::read(input, version)?;
    let n = input.read_vint()?;
    let mut customs = Vec::new();
    for _ in 0..n.max(0) {
        customs.push(StateCustom::read(input, version)?);
    }
    // waitForTimedOut
    input.read_bool()?;
    if input.remaining() > 0 {
        return Err(es_codec::stream::StreamError(format!(
            "the cluster state response has {} bytes left after its end",
            input.remaining()
        )));
    }
    Ok(ReadState { cluster_name, version: state_version, state_uuid, metadata, master_node_id, nodes, routing, blocks, customs })
}

/// ClusterStateResponse.writeTo of the state the node shaped for the
/// request.
pub fn respond(request: &RemoteClusterStateRequest, state: &ServedState, version: TransportVersion) -> Result<Vec<u8>, WireException> {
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
    let to_wire = |e: es_codec::stream::StreamError| WireException::illegal_state(e.0);
    let mut out = StreamOut::new();
    // ClusterStateResponse: the cluster name, the optional state
    out.write_string(&state.cluster_name);
    out.write_bool(true);
    write_cluster_state(&mut out, state, request.nodes, version).map_err(to_wire)?;
    // waitForTimedOut
    out.write_bool(false);
    Ok(out.into_bytes())
}

/// ClusterState.writeTo of the state the node shaped, with its nodes or
/// (`with_nodes` false, a response that does not ask for them) none.
pub fn write_cluster_state(
    out: &mut StreamOut,
    state: &ServedState,
    with_nodes: bool,
    version: TransportVersion,
) -> es_codec::stream::Result<()> {
    // ClusterState.writeTo
    out.write_string(&state.cluster_name);
    out.write_long(state.version);
    out.write_string(&state.state_uuid);
    state.metadata.write(out, version)?;
    // GlobalRoutingTable: the default project's routing table
    out.write_vint(1);
    out.write_string(DEFAULT_PROJECT);
    write_routing_table(&state.routing, out, version)?;
    if with_nodes {
        // DiscoveryNodes.writeTo
        out.write_optional_string(state.master_node_id.as_deref());
        out.write_vlong(state.node_left_generation);
        out.write_vint(state.nodes.len() as i32);
        for n in &state.nodes {
            n.write_to(out);
        }
        // the nodes' CompatibilityVersions
        out.write_vint(state.node_versions.len() as i32);
        for (id, versions) in &state.node_versions {
            out.write_string(id);
            versions.write(out);
        }
        write_features(out, &state.node_features);
    } else {
        out.write_optional_string(None);
        out.write_vlong(0);
        out.write_vint(0);
        out.write_vint(0);
        write_features(out, &[]);
    }
    state.blocks.write(out, version)?;
    // VersionedNamedWriteable.writeVersionedWriteables of the customs
    out.write_vint(state.customs.len() as i32);
    for c in &state.customs {
        c.write(out, version);
    }
    Ok(())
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
        let state = ServedState {
            cluster_name: "c".into(),
            version: 3,
            state_uuid: "u".into(),
            metadata: bare_metadata(
                "cu",
                Coordination { term: 1, last_committed_config: vec!["id1".into()], last_accepted_config: vec!["id1".into()], voting_config_exclusions: vec![] },
            ),
            master_node_id: Some("id1".into()),
            nodes: vec![node.clone()],
            node_left_generation: 0,
            node_versions: vec![("id1".into(), CompatibilityVersions::of(9_610_006))],
            node_features: vec![("id1".into(), vec!["f".into()])],
            routing: vec![],
            blocks: ClusterBlocks::default(),
            customs: vec![],
        };
        let r = RemoteClusterStateRequest::read(&mut StreamIn::new(&sniff_request()), TransportVersion::current()).unwrap();
        let body = respond(&r, &state, TransportVersion::current()).unwrap();
        let read = read_sniff_response(&body, TransportVersion::current()).unwrap();
        assert_eq!((read.cluster_name.as_str(), read.cluster_uuid.as_str()), ("c", "cu"));
        assert_eq!(read.master_node_id.as_deref(), Some("id1"));
        assert_eq!(read.nodes, vec![node]);
    }

    /// An Elasticsearch 9.6.0 node's response to a request of the
    /// routing table, metadata and blocks of three indices (one with two
    /// shards, an unassigned replica, a filtered routing alias and a
    /// read_only block; one rolled over through a write alias; one closed).
    #[test]
    fn an_elasticsearch_indices_response_reads() {
        let bytes = include_bytes!("../testdata/indices_state_response.bin");
        let version = TransportVersion::current();
        let state = read_state_response(bytes, version).unwrap();
        assert_eq!((state.cluster_name.as_str(), state.version, state.metadata.version), ("yaml", 264306, 262285));
        assert_eq!(state.metadata.project.customs, [ProjectCustom::IndexGraveyard(Vec::new())]);
        let indices = &state.metadata.project.indices;
        let names: Vec<&str> = indices.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["zz-t4r-000001", "zz-t4c", "zz-t4b"]);
        let rolled = &indices[0].rollover_infos["zz-t4r-w"];
        assert_eq!(rolled.time, 1798499541567);
        let conditions: Vec<String> = rolled.met_conditions.iter().map(|(n, v)| format!("{n}={v:?}")).collect();
        assert_eq!(
            conditions,
            ["max_age=Text(\"0ms\")", "min_docs=Long(0)", "min_size=Text(\"0\")", "min_age=Text(\"0d\")", "max_docs=Long(0)", "max_size=Text(\"0\")"]
        );
        assert_eq!(indices[1].state, es_codec::index_metadata::IndexState::Close);
        let b = &indices[2];
        assert_eq!(b.mapping.as_deref(), Some(&br#"{"_doc":{"_routing":{"required":true},"properties":{"f":{"type":"keyword"}}}}"#[..]));
        let alias = &b.aliases["zz-t4b-a"];
        assert_eq!(alias.filter.as_deref(), Some(&br#"{"term":{"f":"x"}}"#[..]));
        assert_eq!((alias.index_routing.as_deref(), alias.search_routing.as_deref(), alias.write_index), (Some("1"), Some("1,2"), Some(true)));
        let replica = &state.routing[2].shards[1][1];
        assert_eq!(replica.state, crate::routing_table::ShardState::Unassigned);
        assert_eq!(replica.recovery_priority, Some("UNASSIGNED_EXPECTED"));
        assert_eq!(replica.unassigned_info.as_ref().map(|i| (i.reason, i.at_millis)), Some(("INDEX_CREATED", 1798499540869)));
        let blocks = &state.blocks.projects[0].1.indices;
        assert_eq!(blocks.iter().map(|(n, b)| (n.as_str(), b[0].id)).collect::<Vec<_>>(), [("zz-t4c", 4), ("zz-t4b", 5)]);

        // written again, each part is the bytes Elasticsearch wrote (the
        // index with a mapping aside: its compressed bytes are this node's
        // deflate encoder's, D-0005, and it travels as a hash here anyway)
        let contains = |part: &[u8]| bytes.windows(part.len()).any(|w| w == part);
        for md in indices {
            let mut out = StreamOut::new();
            crate::index_metadata::write_index_metadata(md, &mut out, version, true).unwrap();
            assert!(contains(&out.into_bytes()), "the metadata of [{}] as Elasticsearch wrote it", md.name);
        }
        let mut out = StreamOut::new();
        write_routing_table(&state.routing, &mut out, version).unwrap();
        assert!(contains(&out.into_bytes()), "the routing table as Elasticsearch wrote it");
        let mut out = StreamOut::new();
        state.blocks.write(&mut out, version).unwrap();
        assert!(contains(&out.into_bytes()), "the blocks as Elasticsearch wrote them");

        // and the whole response, written by this node, reads back the same
        let request = RemoteClusterStateRequest {
            routing_table: true,
            nodes: false,
            metadata: true,
            blocks: true,
            customs: false,
            indices: names.iter().map(|n| n.to_string()).collect(),
            indices_options: IndicesOptions::read(&mut StreamIn::new(&[0, 0, 0]), version).unwrap(),
            wait_for_metadata_version: None,
        };
        let served = ServedState {
            cluster_name: state.cluster_name.clone(),
            version: state.version,
            state_uuid: state.state_uuid.clone(),
            metadata: state.metadata.clone(),
            master_node_id: None,
            nodes: vec![],
            node_left_generation: 0,
            node_versions: vec![],
            node_features: vec![],
            routing: state.routing.clone(),
            blocks: state.blocks.clone(),
            customs: vec![],
        };
        let ours = respond(&request, &served, version).unwrap();
        let back = read_state_response(&ours, version).unwrap();
        assert_eq!(back.metadata, state.metadata);
        assert_eq!(back.routing, state.routing);
        assert_eq!(back.blocks, state.blocks);
    }

    /// An Elasticsearch 9.6.0 node's response to a request of the
    /// metadata, routing table and blocks of a data stream (two backing
    /// indices, a data stream lifecycle with downsampling, a failure store
    /// with its own lifecycle, data stream settings, a filtered data stream
    /// alias). Elasticsearch adds the data stream with every backing index,
    /// and its alias does not come along.
    #[test]
    fn an_elasticsearch_data_stream_response_reads() {
        let bytes = include_bytes!("../testdata/data_stream_state_response.bin");
        let version = TransportVersion::current();
        let state = read_state_response(bytes, version).unwrap();
        let customs = &state.metadata.project.customs;
        // in the order of a HashMap of their names
        assert_eq!(customs.len(), 2);
        assert!(matches!(&customs[1], ProjectCustom::IndexGraveyard(t) if t.is_empty()));
        let ProjectCustom::DataStreams(streams, aliases) = &customs[0] else { panic!("no data stream custom: {customs:?}") };
        assert!(aliases.is_empty());
        let ds = &streams[0];
        assert_eq!((ds.name.as_str(), ds.generation, ds.indices.len()), ("zz-ds-a", 2, 2));
        assert_eq!(ds.metadata, Some(serde_json::json!({"owner": "t"})));
        let lifecycle = ds.lifecycle.as_ref().unwrap();
        assert_eq!((lifecycle.data_retention.unwrap().duration, lifecycle.downsampling.as_ref().unwrap()[0].fixed_interval.as_str()), (30, "1h"));
        let failure_store = ds.failure_store.as_ref().unwrap();
        assert_eq!(failure_store.enabled, Some(true));
        assert_eq!(failure_store.lifecycle.as_ref().unwrap().data_retention.unwrap().duration, 5);
        assert!(ds.failure_rollover_on_write && !ds.rollover_on_write);
        assert_eq!(ds.settings.get("index.number_of_shards"), Some(&es_codec::index_metadata::SettingValue::Str("2".into())));
        let names: Vec<&str> = state.metadata.project.indices.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names.len(), 2);
        // the data stream custom re-encoded is Elasticsearch's bytes
        let mut out = StreamOut::new();
        crate::data_stream_metadata::write_data_streams(streams, aliases, &mut out, version).unwrap();
        let part = out.into_bytes();
        assert!(bytes.windows(part.len()).any(|w| w == part), "the data streams as Elasticsearch wrote them");
        // and the whole response written by this node reads back the same
        let request = RemoteClusterStateRequest {
            routing_table: true,
            nodes: false,
            metadata: true,
            blocks: true,
            customs: false,
            indices: vec!["zz-ds-a".into()],
            indices_options: IndicesOptions::read(&mut StreamIn::new(&[0, 0, 0]), version).unwrap(),
            wait_for_metadata_version: None,
        };
        let served = ServedState {
            cluster_name: state.cluster_name.clone(),
            version: state.version,
            state_uuid: state.state_uuid.clone(),
            metadata: state.metadata.clone(),
            master_node_id: None,
            nodes: vec![],
            node_left_generation: 0,
            node_versions: vec![],
            node_features: vec![],
            routing: state.routing.clone(),
            blocks: state.blocks.clone(),
            customs: vec![],
        };
        let back = read_state_response(&respond(&request, &served, version).unwrap(), version).unwrap();
        assert_eq!(back.metadata, state.metadata);
    }

    #[test]
    fn the_customs_round_trip() {
        use crate::health_metadata::{Disk, HealthMetadata};
        use es_index::byte_size::ByteSizeValue;
        let mut r = RemoteClusterStateRequest::read(&mut StreamIn::new(&sniff_request()), TransportVersion::current()).unwrap();
        r.customs = true;
        let health = StateCustom::Health(HealthMetadata {
            disk: Disk {
                high_watermark: "1b".into(),
                high_max_headroom: ByteSizeValue::MINUS_ONE,
                flood_stage_watermark: "1b".into(),
                flood_stage_max_headroom: ByteSizeValue::MINUS_ONE,
                frozen_flood_stage_watermark: "95%".into(),
                frozen_flood_stage_max_headroom: ByteSizeValue::MINUS_ONE,
            },
            shard_limits: None,
        });
        let state = ServedState {
            cluster_name: "c".into(),
            version: 1,
            state_uuid: "u".into(),
            metadata: bare_metadata("cu", Coordination::default()),
            master_node_id: None,
            nodes: vec![],
            node_left_generation: 0,
            node_versions: vec![],
            node_features: vec![],
            routing: vec![],
            blocks: ClusterBlocks::default(),
            customs: vec![health.clone()],
        };
        let version = TransportVersion::current();
        let back = read_state_response(&respond(&r, &state, version).unwrap(), version).unwrap();
        assert_eq!(back.customs, [health]);
    }
}
