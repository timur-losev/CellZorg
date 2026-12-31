// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/node/DiscoveryNode.java (toXContent, toString, getRolesFromSettings)
//   cluster/node/DiscoveryNodeRole.java (the built-in roles, isEnabledByDefault)
//   node/Node.java, node/NodeConstruction.java (node.attr.* attributes)
//   common/network/NetworkAddress.java (format of a socket address)
//   index/IndexVersions.java (MINIMUM_COMPATIBLE, current)
//
// The local node as the cluster state and the nodes info API describe it:
// its persistent id, a new ephemeral id each start, its addresses, roles
// and attributes.
//
// Its transport address is the transport layer's publish address. A node
// built in process without a transport layer (the tests) takes the host
// it serves HTTP on at the first port of the default transport.port range.

use std::collections::BTreeMap;

use crate::json::string;

/// DiscoveryNodeRole.roles() enabled by default (isEnabledByDefault): every
/// built-in role but voting_only, index and search, in role-name order (the
/// node's roles are a sorted set).
pub const DEFAULT_ROLES: [&str; 11] = [
    "data",
    "data_cold",
    "data_content",
    "data_frozen",
    "data_hot",
    "data_warm",
    "ingest",
    "master",
    "ml",
    "remote_cluster_client",
    "transform",
];

/// The first port of TransportSettings.PORT's default range "9300-9399":
/// the transport port of a node built without a transport layer
pub const TRANSPORT_PORT: u16 = 9300;
/// Version.CURRENT's id: 9.6.0
pub const VERSION_ID: i32 = 9_06_00_99;
/// IndexVersions.MINIMUM_READONLY_COMPATIBLE of 9.6.0 (V_7_0_0)
pub const MIN_READ_ONLY_INDEX_VERSION: i32 = 7_00_00_99;
/// IndexVersions.MINIMUM_COMPATIBLE of 9.6.0
pub const MIN_INDEX_VERSION: i32 = 8_000_099;
/// IndexVersion.current() of 9.6.0
pub const MAX_INDEX_VERSION: i32 = es_codec::index_metadata::INDEX_VERSION_CURRENT;
/// Build.current().version()
pub const VERSION: &str = crate::root::VERSION_NUMBER;

#[derive(Debug, Clone)]
pub struct LocalNode {
    /// the persistent node id (NodeEnvironment's node metadata)
    pub id: String,
    pub name: String,
    /// DiscoveryNode.getExternalId: node.external_id, falling back to
    /// node.name
    pub external_id: String,
    /// UUIDs.randomBase64UUID at each start
    pub ephemeral_id: String,
    /// InetSocketAddress.getHostString of the publish address
    pub host_name: String,
    /// InetAddress.getHostAddress of the publish address
    pub host_address: String,
    /// TransportAddress.toString
    pub transport_address: String,
    /// the transport layer's bound addresses and TransportInfo's
    /// publish_address; None for a node without a transport layer
    pub transport_info: Option<(Vec<String>, String)>,
    /// NetworkAddress.format of the HTTP publish address
    pub http_address: String,
    /// TransportAddress.toString of each bound HTTP socket
    pub http_bound: Vec<String>,
    /// HttpInfo's publish_address
    pub http_publish: String,
    /// node.attr.* settings, without the prefix
    pub attributes: BTreeMap<String, String>,
    pub roles: Vec<&'static str>,
    /// when the node started (epoch millis): when it recovered the state
    pub start_millis: i64,
}

/// The host and port of a socket address as given (`127.0.0.1:9200`,
/// `[::1]:9200`, `localhost:9200`).
fn split_host_port(addr: &str) -> (String, Option<u16>) {
    if let Some(rest) = addr.strip_prefix('[') {
        if let Some((host, port)) = rest.split_once(']') {
            return (host.to_string(), port.strip_prefix(':').and_then(|p| p.parse().ok()));
        }
    }
    match addr.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host.to_string(), port.parse().ok()),
        _ => (addr.to_string(), None),
    }
}

/// NetworkAddress.format(InetSocketAddress): an IPv6 address in brackets.
pub fn format_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The transport layer's publish address, else the HTTP host at the
/// default transport port.
fn transport_address(settings: &crate::action::NodeSettings, http_host: &str) -> String {
    match &settings.transport_addresses {
        Some(t) => t.publish_address.clone(),
        None => format_address(http_host, TRANSPORT_PORT),
    }
}

fn transport_info(settings: &crate::action::NodeSettings) -> Option<(Vec<String>, String)> {
    settings.transport_addresses.as_ref().map(|t| (t.bound.clone(), t.publish.clone()))
}

/// The node's DiscoveryNode, as the transport layer publishes it
pub(crate) fn wire_discovery_node(node: &crate::action::Node) -> es_transport::discovery::DiscoveryNode {
    let local = &node.local;
    let address = match local.host_address.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.octets().to_vec(),
        Ok(std::net::IpAddr::V6(v6)) => v6.octets().to_vec(),
        Err(_) => vec![127, 0, 0, 1],
    };
    es_transport::discovery::DiscoveryNode {
        name: local.name.clone(),
        id: local.id.clone(),
        ephemeral_id: local.ephemeral_id.clone(),
        host_name: local.host_name.clone(),
        host_address: local.host_address.clone(),
        address: es_transport::discovery::TransportAddress {
            address,
            host_string: local.host_name.clone(),
            port: transport_port(&local.transport_address).unwrap_or(i32::from(TRANSPORT_PORT)),
        },
        attributes: local.attributes.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        roles: local.roles.iter().map(|r| r.to_string()).collect(),
        version: VERSION_ID,
        min_index_version: MIN_INDEX_VERSION,
        min_read_only_index_version: MIN_READ_ONLY_INDEX_VERSION,
        max_index_version: MAX_INDEX_VERSION,
        external_id: local.external_id.clone(),
    }
}

/// What the transport layer serves about the node: its DiscoveryNode (for
/// TransportService's handshake), cluster name, version and build hash.
pub fn transport_context(node: &std::sync::Arc<crate::action::Node>) -> es_transport::server::ServerContext {
    let discovery = wire_discovery_node(node);
    let coordinator = crate::coordinator::Coordinator::start(node, discovery.clone());
    let _ = node.coordinator.set(coordinator.clone());
    let state_node = node.clone();
    let state_local = discovery.clone();
    let state_coordinator = coordinator.clone();
    let join_coordinator = coordinator.clone();
    let join_handler: es_transport::server::RequestHandler =
        std::sync::Arc::new(move |body: &[u8], _version| join_coordinator.handle_join(body));
    let check_coordinator = coordinator.clone();
    let leader_check_handler: es_transport::server::RequestHandler =
        std::sync::Arc::new(move |body: &[u8], _version| check_coordinator.handle_leader_check(body));
    let pre_vote_coordinator = coordinator.clone();
    let pre_vote_handler: es_transport::server::RequestHandler =
        std::sync::Arc::new(move |body: &[u8], _version| pre_vote_coordinator.handle_pre_vote(body));
    let peers_node = node.clone();
    let peers_local = discovery.clone();
    // PeerFinder on the elected master: this node, no peers, its term
    let peers_handler: es_transport::server::RequestHandler = std::sync::Arc::new(move |body: &[u8], _version| {
        let term = peers_node.indices_service().map_err(|e| es_transport::exception::from_es_exception(&e))?.current_term();
        es_transport::coordination::handle_peers_request(body, &peers_local, term)
            .map_err(|e| es_transport::exception::WireException::illegal_state(e.0))
    });
    // NamedWriteableRegistry: the query builders es-transport does not model
    es_transport::search::register_foreign_queries(crate::query_wire::read_foreign);
    // search_shards: the cluster's nodes, this one and those that joined it
    let shards_coordinator = coordinator.clone();
    let shards_nodes: std::sync::Arc<dyn Fn() -> Vec<es_transport::discovery::DiscoveryNode> + Send + Sync> =
        std::sync::Arc::new(move || shards_coordinator.nodes_part().nodes);
    // the search phases a coordinator sends through this node, for this node
    // (TransportActionProxy.registerProxyAction in SearchTransportService)
    use es_transport::action_proxy as proxy;
    use es_transport::search_phases as phases;
    let free_scroll = phases::FREE_CONTEXT_SCROLL_ACTION_NAME;
    let free = phases::FREE_CONTEXT_ACTION_NAME;
    let query_scroll = phases::QUERY_SCROLL_ACTION_NAME;
    let query_fetch_scroll = phases::QUERY_FETCH_SCROLL_ACTION_NAME;
    let proxies: Vec<(&'static str, es_transport::server::RequestHandler)> = [
        (proxy::CAN_MATCH_PROXY_ACTION_NAME, phases::CAN_MATCH_ACTION_NAME, crate::search_phases::can_match_handler(node.clone())),
        (proxy::NODE_QUERY_PROXY_ACTION_NAME, phases::NODE_QUERY_ACTION_NAME, crate::search_phases::node_query_handler(node.clone())),
        (proxy::QUERY_PROXY_ACTION_NAME, phases::QUERY_ACTION_NAME, crate::search_phases::query_handler(node.clone())),
        (proxy::DFS_PROXY_ACTION_NAME, es_transport::dfs::DFS_ACTION_NAME, crate::search_phases::dfs_handler(node.clone())),
        (proxy::QUERY_ID_PROXY_ACTION_NAME, es_transport::dfs::QUERY_ID_ACTION_NAME, crate::search_phases::query_id_handler(node.clone())),
        (proxy::FETCH_ID_PROXY_ACTION_NAME, phases::FETCH_ID_ACTION_NAME, crate::search_phases::fetch_handler(node.clone())),
        (proxy::OPEN_READER_CONTEXT_PROXY_ACTION_NAME, phases::OPEN_READER_CONTEXT_ACTION_NAME, crate::search_phases::open_reader_handler(node.clone())),
        (proxy::QUERY_SCROLL_PROXY_ACTION_NAME, query_scroll, crate::search_phases::query_scroll_handler(node.clone(), query_scroll)),
        (proxy::QUERY_FETCH_SCROLL_PROXY_ACTION_NAME, query_fetch_scroll, crate::search_phases::query_scroll_handler(node.clone(), query_fetch_scroll)),
        (proxy::FETCH_ID_SCROLL_PROXY_ACTION_NAME, phases::FETCH_ID_SCROLL_ACTION_NAME, crate::search_phases::fetch_scroll_handler(node.clone())),
        (proxy::FREE_CONTEXT_SCROLL_PROXY_ACTION_NAME, free_scroll, crate::search_phases::free_context_handler(node.clone(), free_scroll)),
        (proxy::FREE_CONTEXT_PROXY_ACTION_NAME, free, crate::search_phases::free_context_handler(node.clone(), free)),
    ]
    .into_iter()
    .map(|(name, action, inner)| (name, crate::remote_search_shards::proxy_handler(discovery.clone(), action, inner)))
    .collect();
    es_transport::server::ServerContext {
        served_state: std::sync::Arc::new(move |request: &es_transport::cluster_state::RemoteClusterStateRequest| {
            served_state(&state_node, &state_local, request, state_coordinator.nodes_part())
                .map_err(|e| es_transport::exception::from_es_exception(&e))
        }),
        node_name: node.local.name.clone(),
        local_node: discovery.clone(),
        cluster_name: node.settings.cluster_name.clone(),
        version_id: VERSION_ID,
        build_hash: crate::root::BUILD_HASH.to_string(),
        handlers: vec![
            (es_transport::search::ACTION_NAME, crate::remote_search::handler(node.clone())),
            (es_transport::remote_cluster_stats::ACTION_NAME, crate::cluster_stats::remote_stats_handler(node.clone())),
            (es_transport::recovery::START_RECOVERY, crate::recovery_source::handler(node.clone())),
            (es_transport::shard_state::SHARD_STARTED_ACTION_NAME, crate::replica_allocation::started_handler(node.clone())),
            (es_transport::shard_state::SHARD_FAILED_ACTION_NAME, crate::replica_allocation::failed_handler(node.clone())),
            (
                es_transport::started_shards::NODE_ACTION_NAME,
                crate::shard_stores::started_shards_handler(node.clone(), discovery.clone()),
            ),
            (es_transport::shard_stores::ACTION_NAME, crate::shard_stores::master_handler(node.clone(), discovery.clone())),
            (es_transport::cluster_search_shards::ACTION_NAME, crate::search_shards::master_handler(node.clone(), discovery.clone())),
            (es_transport::health_info::UPDATE_ACTION_NAME, crate::health_node::update_handler(node.clone())),
            (es_transport::health_info::FETCH_ACTION_NAME, crate::health_node::fetch_handler(node.clone())),
            (es_transport::coordination::REQUEST_PEERS_ACTION_NAME, peers_handler),
            (es_transport::coordination::JOIN_ACTION_NAME, join_handler),
            (es_transport::coordination::LEADER_CHECK_ACTION_NAME, leader_check_handler),
            (es_transport::coordination::REQUEST_PRE_VOTE_ACTION_NAME, pre_vote_handler),
            (es_transport::cluster_health::ACTION_NAME, crate::health::transport_handler(node.clone())),
            (es_transport::create_index::ACTION_NAME, crate::master_actions::create_index_handler(node.clone())),
            (es_transport::delete_index::ACTION_NAME, crate::master_actions::delete_index_handler(node.clone())),
            (es_transport::put_mapping::ACTION_NAME, crate::master_actions::put_mapping_handler(node.clone())),
            (es_transport::update_settings::ACTION_NAME, crate::master_actions::update_settings_handler(node.clone())),
            (es_transport::indices_aliases::ACTION_NAME, crate::master_actions::indices_aliases_handler(node.clone())),
            (es_transport::open_close::OPEN_ACTION_NAME, crate::master_actions::open_index_handler(node.clone())),
            (es_transport::open_close::CLOSE_ACTION_NAME, crate::master_actions::close_index_handler(node.clone())),
            (es_transport::allocation_stats::ACTION_NAME, crate::master_actions::allocation_stats_handler(node.clone())),
            (es_transport::node_info::NODE_ACTION_NAME, crate::nodes_info::transport_handler(node.clone(), discovery.clone())),
            (es_transport::node_stats::NODE_ACTION_NAME, crate::nodes_stats::transport_handler(node.clone(), discovery.clone())),
            (es_transport::cluster_stats::NODE_ACTION_NAME, crate::cluster_stats::node_handler(node.clone(), discovery.clone())),
            (es_transport::get::GET_SHARD_ACTION_NAME, crate::shard_get::get_shard_handler(node.clone())),
            (es_transport::get::MULTI_GET_SHARD_ACTION_NAME, crate::shard_get::multi_get_shard_handler(node.clone())),
            (es_transport::bulk::BULK_SHARD_ACTION_NAME, crate::shard_bulk::bulk_shard_handler(node.clone())),
            (es_transport::replication::REFRESH_SHARD_ACTION_NAME, crate::shard_bulk::refresh_shard_handler(node.clone())),
            (es_transport::update::UPDATE_SHARD_ACTION_NAME, crate::shard_bulk::update_shard_handler(node.clone())),
            (es_transport::search_phases::CAN_MATCH_ACTION_NAME, crate::search_phases::can_match_handler(node.clone())),
            (es_transport::search_phases::NODE_QUERY_ACTION_NAME, crate::search_phases::node_query_handler(node.clone())),
            (es_transport::search_phases::QUERY_ACTION_NAME, crate::search_phases::query_handler(node.clone())),
            (es_transport::dfs::DFS_ACTION_NAME, crate::search_phases::dfs_handler(node.clone())),
            (es_transport::dfs::QUERY_ID_ACTION_NAME, crate::search_phases::query_id_handler(node.clone())),
            (es_transport::search_phases::FETCH_ID_ACTION_NAME, crate::search_phases::fetch_handler(node.clone())),
            (query_scroll, crate::search_phases::query_scroll_handler(node.clone(), query_scroll)),
            (query_fetch_scroll, crate::search_phases::query_scroll_handler(node.clone(), query_fetch_scroll)),
            (es_transport::search_phases::FETCH_ID_SCROLL_ACTION_NAME, crate::search_phases::fetch_scroll_handler(node.clone())),
            (free_scroll, crate::search_phases::free_context_handler(node.clone(), free_scroll)),
            (free, crate::search_phases::free_context_handler(node.clone(), free)),
            (phases::CLEAR_SCROLL_CONTEXTS_ACTION_NAME, crate::search_phases::clear_scroll_contexts_handler(node.clone())),
            (phases::OPEN_READER_CONTEXT_ACTION_NAME, crate::search_phases::open_reader_handler(node.clone())),
            (es_transport::search_shards::ACTION_NAME, crate::remote_search_shards::handler(node.clone(), shards_nodes)),
        ]
        .into_iter()
        .chain(proxies)
        .chain(crate::broadcast_node::handlers(&node))
        .collect(),
    }
}

/// The cluster state a transport request asks for: its version, UUIDs and
/// coordination metadata as stored, this node as the master and only
/// node, and the metadata, routing table and blocks the request asks for.
pub(crate) fn served_state(
    node: &crate::action::Node,
    local: &es_transport::discovery::DiscoveryNode,
    request: &es_transport::cluster_state::RemoteClusterStateRequest,
    nodes: crate::coordinator::NodesPart,
) -> Result<es_transport::cluster_state::ServedState, es_index::errors::EsException> {
    let svc = node.indices_service()?;
    let view = svc.state_view();
    let global = view.global.as_ref();
    let get = |k: &str| global.and_then(|g| g.get(k));
    let cluster_uuid = get("cluster_uuid").and_then(es_codec::smile::SmileValue::as_str).unwrap_or("_na_").to_string();
    let coordination = get("cluster_coordination").map(es_codec::smile::SmileValue::to_json).unwrap_or_default();
    let ids = |k: &str| -> Vec<String> {
        coordination.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    let exclusions = coordination
        .get("voting_config_exclusions")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|e| {
                    let s = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
                    (s("node_id"), s("node_name"))
                })
                .collect()
        })
        .unwrap_or_default();
    let coordination = es_transport::cluster_state::Coordination {
        term: coordination.get("term").and_then(|v| v.as_i64()).unwrap_or(0),
        last_committed_config: ids("last_committed_config"),
        last_accepted_config: ids("last_accepted_config"),
        voting_config_exclusions: exclusions,
    };
    let parts = crate::cluster_state::transport_parts(node, request, &cluster_uuid, coordination)?;
    Ok(es_transport::cluster_state::ServedState {
        cluster_name: node.settings.cluster_name.clone(),
        version: view.version,
        state_uuid: view.state_uuid.clone(),
        metadata: parts.metadata,
        master_node_id: Some(local.id.clone()),
        node_left_generation: nodes.node_left_generation,
        nodes: nodes.nodes,
        node_versions: nodes.versions,
        node_features: nodes.features,
        routing: parts.routing,
        blocks: parts.blocks,
        customs: if request.customs {
            vec![es_transport::cluster_state::StateCustom::Health(crate::health_metadata::health_metadata(node))]
        } else {
            Vec::new()
        },
    })
}

/// The port of a `host:port` transport address.
pub fn transport_port(address: &str) -> Option<i32> {
    address.rsplit_once(':').and_then(|(_, p)| p.parse::<i32>().ok())
}

impl LocalNode {
    /// DiscoveryNode of the local node: its host name and host address are
    /// those of its transport address, when it has a transport layer.
    pub fn new(id: String, settings: &crate::action::NodeSettings) -> LocalNode {
        let mut node = Self::from_http(id, settings);
        if let Some(t) = &settings.transport_addresses {
            node.host_name = t.host_name.clone();
            node.host_address = t.host_address.clone();
        }
        node
    }

    fn from_http(id: String, settings: &crate::action::NodeSettings) -> LocalNode {
        if let Some(a) = &settings.http_addresses {
            return LocalNode {
                id,
                name: settings.node_name.clone(),
                external_id: settings.external_id.clone().unwrap_or_else(|| settings.node_name.clone()),
                ephemeral_id: es_index::uuids::random_base64_uuid(),
                host_name: a.host_name.clone(),
                host_address: a.host_address.clone(),
                transport_address: transport_address(settings, &a.host_address),
                transport_info: transport_info(settings),
                http_address: a.publish_address.clone(),
                http_bound: a.bound.clone(),
                http_publish: a.publish.clone(),
                attributes: settings.attributes.clone(),
                roles: DEFAULT_ROLES.to_vec(),
                start_millis: es_index::shard::now_millis(),
            };
        }
        // the test form's listen address, bound and published as given
        let (host, port) = split_host_port(&settings.http_address);
        let host_address = match host.as_str() {
            "localhost" => "127.0.0.1".to_string(),
            h => h.to_string(),
        };
        LocalNode {
            id,
            name: settings.node_name.clone(),
            external_id: settings.external_id.clone().unwrap_or_else(|| settings.node_name.clone()),
            ephemeral_id: es_index::uuids::random_base64_uuid(),
            host_name: host.clone(),
            transport_address: transport_address(settings, &host_address),
            transport_info: transport_info(settings),
            http_address: format_address(&host_address, port.unwrap_or(9200)),
            http_bound: vec![format_address(&host_address, port.unwrap_or(9200))],
            http_publish: format_address(&host_address, port.unwrap_or(9200)),
            host_address,
            attributes: settings.attributes.clone(),
            roles: DEFAULT_ROLES.to_vec(),
            start_millis: es_index::shard::now_millis(),
        }
    }

    /// DiscoveryNode.toString: the description without attributes, then
    /// the attributes as a Java map prints them (Map.copyOf's iteration
    /// order is salted per JVM: sorted here).
    pub fn description(&self) -> String {
        let mut s = String::new();
        if !self.name.is_empty() {
            s.push_str(&format!("{{{}}}", self.name));
        }
        s.push_str(&format!("{{{}}}{{{}}}", self.id, self.ephemeral_id));
        if !self.external_id.is_empty() {
            s.push_str(&format!("{{{}}}", self.external_id));
        }
        s.push_str(&format!("{{{}}}{{{}}}", self.host_name, self.transport_address));
        if !self.roles.is_empty() {
            s.push_str(&format!("{{{}}}", crate::cat_allocation::role_abbreviations(&self.roles)));
        }
        s.push_str(&format!("{{{VERSION}}}{{{MIN_INDEX_VERSION}-{MAX_INDEX_VERSION}}}"));
        if !self.attributes.is_empty() {
            let pairs: Vec<String> = self.attributes.iter().map(|(k, v)| format!("{k}={v}")).collect();
            s.push_str(&format!("{{{}}}", pairs.join(", ")));
        }
        s
    }

    /// DiscoveryNode.toXContent: `"<id>":{...}`
    pub fn to_xcontent(&self) -> String {
        let attributes: Vec<String> = self.attributes.iter().map(|(k, v)| format!("{}:{}", string(k), string(v))).collect();
        let roles: Vec<String> = self.roles.iter().map(|r| string(r)).collect();
        format!(
            r#"{}:{{"name":{},"ephemeral_id":{},"transport_address":{},"external_id":{},"attributes":{{{}}},"roles":[{}],"version":{},"min_index_version":{},"max_index_version":{}}}"#,
            string(&self.id),
            string(&self.name),
            string(&self.ephemeral_id),
            string(&self.transport_address),
            string(&self.external_id),
            attributes.join(","),
            roles.join(","),
            string(VERSION),
            MIN_INDEX_VERSION,
            MAX_INDEX_VERSION,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_and_format_as_network_address_does() {
        assert_eq!(split_host_port("127.0.0.1:9203"), ("127.0.0.1".into(), Some(9203)));
        assert_eq!(split_host_port("[::1]:9200"), ("::1".into(), Some(9200)));
        assert_eq!(format_address("::1", 9300), "[::1]:9300");
        assert_eq!(format_address("127.0.0.1", 9300), "127.0.0.1:9300");
    }

    #[test]
    fn default_roles_are_sorted() {
        let mut sorted = DEFAULT_ROLES.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, DEFAULT_ROLES.to_vec());
    }
}
