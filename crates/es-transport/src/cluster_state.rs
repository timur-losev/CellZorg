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

use es_codec::index_metadata::IndexMetadata;

use crate::blocks::ClusterBlocks;
use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
use crate::index_metadata::{write_index_metadata, write_mapping};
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
pub struct ServedState {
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
    /// what the request asks of the indices, when it asks for metadata,
    /// the routing table or the blocks
    pub parts: Option<IndicesParts>,
}

/// The parts of the state a request names indices for (or, for the
/// routing table and the blocks, asks of every index).
#[derive(Debug, Clone, Default)]
pub struct IndicesParts {
    /// Metadata.version
    pub metadata_version: i64,
    /// the metadata of the requested indices (none unless the request names
    /// indices and asks for metadata)
    pub indices: Vec<IndexMetadata>,
    /// the routing of the requested indices, or of all
    pub routing: Vec<IndexRoutingTable>,
    /// every block of the cluster
    pub blocks: ClusterBlocks,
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
    let state = read_state_response(body, version)?;
    Ok(SniffedState {
        cluster_name: state.cluster_name,
        cluster_uuid: state.cluster_uuid,
        master_node_id: state.master_node_id,
        nodes: state.nodes,
    })
}

/// A ClusterStateResponse read back: what identifies the cluster, its
/// nodes, and the parts of its indices it holds.
#[derive(Debug, Clone)]
pub struct ReadState {
    pub cluster_name: String,
    pub version: i64,
    pub state_uuid: String,
    pub cluster_uuid: String,
    pub master_node_id: Option<String>,
    pub nodes: Vec<DiscoveryNode>,
    pub parts: IndicesParts,
}

/// ClusterStateResponse(StreamInput) of a state without customs, cluster
/// settings, templates or reserved state: what this node can read.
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
    let mut parts = IndicesParts::default();
    // Metadata.readFrom
    parts.metadata_version = input.read_long()?;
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
        // ProjectMetadata.readFrom: the mappings by SHA-256, the indices
        input.read_string()?;
        let mut mappings = std::collections::BTreeMap::new();
        for _ in 0..input.read_count()? {
            let source = crate::index_metadata::read_mapping(input)?;
            mappings.insert(es_codec::index_metadata::mapping_sha256(&source), source);
        }
        for _ in 0..input.read_count()? {
            let lookup = (!mappings.is_empty()).then_some(&mappings);
            parts.indices.push(crate::index_metadata::read_index_metadata(input, version, lookup)?);
        }
        expect_none(input, "templates")?;
        let customs = input.read_vint()?;
        for _ in 0..customs.max(0) {
            let name = input.read_string()?;
            if name != "index-graveyard" {
                return Err(es_codec::stream::StreamError(format!(
                    "a cluster state with the project custom [{name}] is not supported yet"
                )));
            }
            expect_none(input, "index tombstones")?;
        }
    }
    // GlobalRoutingTable: each project's routing table
    let tables = input.read_vint()?;
    for _ in 0..tables.max(0) {
        input.read_string()?;
        parts.routing.extend(crate::routing_table::read_routing_table(input, version)?);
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
    parts.blocks = ClusterBlocks::read(input, version)?;
    expect_none(input, "state customs")?;
    // waitForTimedOut
    input.read_bool()?;
    if input.remaining() > 0 {
        return Err(es_codec::stream::StreamError(format!(
            "the cluster state response has {} bytes left after its end",
            input.remaining()
        )));
    }
    Ok(ReadState { cluster_name, version: state_version, state_uuid, cluster_uuid, master_node_id, nodes, parts })
}

/// TransportClusterStateAction.buildResponse, written as
/// ClusterStateResponse.writeTo writes it: the nodes, the routing table,
/// the blocks, and the metadata of the indices a request names. The
/// customs and the metadata of the whole cluster are refused (DIVERGENCES
/// D-0135).
pub fn respond(request: &RemoteClusterStateRequest, state: &ServedState, version: TransportVersion) -> Result<Vec<u8>, WireException> {
    let mut refused = Vec::new();
    if request.metadata && request.indices.is_empty() {
        refused.push("metadata");
    }
    if request.customs {
        refused.push("customs");
    }
    if !refused.is_empty() {
        return Err(WireException::illegal_argument(format!(
            "the cluster state's [{}] over the transport protocol is not supported yet",
            refused.join(", ")
        )));
    }
    let empty = IndicesParts::default();
    let parts = match &state.parts {
        Some(p) => p,
        None if request.metadata || request.routing_table || request.blocks => {
            return Err(WireException::illegal_state("the cluster state's parts were not read"));
        }
        None => &empty,
    };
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
    let to_wire = |e: es_codec::stream::StreamError| WireException::illegal_state(e.0);
    write_metadata(&mut out, state, if request.metadata { Some(parts) } else { None }, version).map_err(to_wire)?;
    // GlobalRoutingTable: the default project's routing table
    out.write_vint(1);
    out.write_string(DEFAULT_PROJECT);
    if request.routing_table {
        write_routing_table(&parts.routing, &mut out, version).map_err(to_wire)?;
    } else {
        out.write_vint(0);
    }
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
    if request.blocks {
        parts.blocks.write(&mut out, version).map_err(to_wire)?;
    } else {
        // ClusterBlocks: no global block, no project blocks
        out.write_vint(0);
        out.write_vint(0);
    }
    // the state's customs
    out.write_vint(0);
    // waitForTimedOut
    out.write_bool(false);
    Ok(out.into_bytes())
}

/// ProjectId.DEFAULT
const DEFAULT_PROJECT: &str = "default";

/// Metadata.writeTo of Metadata.builder() with the cluster UUID and the
/// coordination metadata, and the default project: empty, or with the
/// metadata version and the requested indices.
fn write_metadata(
    out: &mut StreamOut,
    state: &ServedState,
    indices: Option<&IndicesParts>,
    version: TransportVersion,
) -> es_codec::stream::Result<()> {
    out.write_long(indices.map_or(0, |p| p.metadata_version));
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
    let indices: &[IndexMetadata] = indices.map_or(&[], |p| &p.indices);
    // the mappings once each, by SHA-256 (a HashMap in Elasticsearch, by
    // hash here), then the indices referring to them
    let mut mappings = std::collections::BTreeMap::new();
    for md in indices {
        if let Some(source) = &md.mapping {
            mappings.insert(es_codec::index_metadata::mapping_sha256(source), source.as_slice());
        }
    }
    out.write_vint(mappings.len() as i32);
    for source in mappings.values() {
        write_mapping(source, out)?;
    }
    out.write_vint(indices.len() as i32);
    for md in indices {
        write_index_metadata(md, out, version, true)?;
    }
    out.write_vint(0);
    // the index graveyard every project has, without tombstones
    out.write_vint(1);
    out.write_string("index-graveyard");
    out.write_vint(0);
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
            cluster_uuid: "cu".into(),
            coordination: Coordination { term: 1, last_committed_config: vec!["id1".into()], last_accepted_config: vec!["id1".into()], voting_config_exclusions: vec![] },
            master_node_id: Some("id1".into()),
            nodes: vec![node.clone()],
            node_transport_versions: vec![("id1".into(), 9_610_006)],
            node_features: vec![("id1".into(), vec!["f".into()])],
            parts: None,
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
        assert_eq!((state.cluster_name.as_str(), state.version, state.parts.metadata_version), ("yaml", 264306, 262285));
        let parts = &state.parts;
        let names: Vec<&str> = parts.indices.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["zz-t4r-000001", "zz-t4c", "zz-t4b"]);
        let rolled = &parts.indices[0].rollover_infos["zz-t4r-w"];
        assert_eq!(rolled.time, 1798499541567);
        let conditions: Vec<String> = rolled.met_conditions.iter().map(|(n, v)| format!("{n}={v:?}")).collect();
        assert_eq!(
            conditions,
            ["max_age=Text(\"0ms\")", "min_docs=Long(0)", "min_size=Text(\"0\")", "min_age=Text(\"0d\")", "max_docs=Long(0)", "max_size=Text(\"0\")"]
        );
        assert_eq!(parts.indices[1].state, es_codec::index_metadata::IndexState::Close);
        let b = &parts.indices[2];
        assert_eq!(b.mapping.as_deref(), Some(&br#"{"_doc":{"_routing":{"required":true},"properties":{"f":{"type":"keyword"}}}}"#[..]));
        let alias = &b.aliases["zz-t4b-a"];
        assert_eq!(alias.filter.as_deref(), Some(&br#"{"term":{"f":"x"}}"#[..]));
        assert_eq!((alias.index_routing.as_deref(), alias.search_routing.as_deref(), alias.write_index), (Some("1"), Some("1,2"), Some(true)));
        let replica = &parts.routing[2].shards[1][1];
        assert_eq!(replica.state, crate::routing_table::ShardState::Unassigned);
        assert_eq!(replica.recovery_priority, Some("UNASSIGNED_EXPECTED"));
        assert_eq!(replica.unassigned_info.as_ref().map(|i| (i.reason, i.at_millis)), Some(("INDEX_CREATED", 1798499540869)));
        let blocks = &parts.blocks.projects[0].1.indices;
        assert_eq!(blocks.iter().map(|(n, b)| (n.as_str(), b[0].id)).collect::<Vec<_>>(), [("zz-t4c", 4), ("zz-t4b", 5)]);

        // written again, each part is the bytes Elasticsearch wrote (the
        // index with a mapping aside: its compressed bytes are this node's
        // deflate encoder's, D-0005, and it travels as a hash here anyway)
        let contains = |part: &[u8]| bytes.windows(part.len()).any(|w| w == part);
        for md in &parts.indices {
            let mut out = StreamOut::new();
            crate::index_metadata::write_index_metadata(md, &mut out, version, true).unwrap();
            assert!(contains(&out.into_bytes()), "the metadata of [{}] as Elasticsearch wrote it", md.name);
        }
        let mut out = StreamOut::new();
        write_routing_table(&parts.routing, &mut out, version).unwrap();
        assert!(contains(&out.into_bytes()), "the routing table as Elasticsearch wrote it");
        let mut out = StreamOut::new();
        parts.blocks.write(&mut out, version).unwrap();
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
            cluster_uuid: state.cluster_uuid.clone(),
            coordination: Coordination::default(),
            master_node_id: None,
            nodes: vec![],
            node_transport_versions: vec![],
            node_features: vec![],
            parts: Some(state.parts.clone()),
        };
        let ours = respond(&request, &served, version).unwrap();
        let back = read_state_response(&ours, version).unwrap();
        assert_eq!(back.parts.indices, state.parts.indices);
        assert_eq!(back.parts.routing, state.parts.routing);
        assert_eq!(back.parts.blocks, state.parts.blocks);
        assert_eq!(back.parts.metadata_version, state.parts.metadata_version);
    }

    #[test]
    fn other_parts_are_refused() {
        let mut r = RemoteClusterStateRequest::read(&mut StreamIn::new(&sniff_request()), TransportVersion::current()).unwrap();
        r.metadata = true;
        r.customs = false;
        let state = ServedState {
            cluster_name: "c".into(),
            version: 1,
            state_uuid: "u".into(),
            cluster_uuid: "cu".into(),
            coordination: Coordination::default(),
            master_node_id: None,
            nodes: vec![],
            node_transport_versions: vec![],
            node_features: vec![],
            parts: None,
        };
        let e = respond(&r, &state, TransportVersion::current()).unwrap_err();
        assert_eq!(e.message.as_deref(), Some("the cluster state's [metadata] over the transport protocol is not supported yet"));
    }
}
