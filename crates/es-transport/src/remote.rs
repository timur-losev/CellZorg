// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/transport/:
//   RemoteClusterService.java (updateRemoteCluster, remove,
//     getRemoteConnectionInfos, ensureConnected, getConnection)
//   RemoteClusterConnection.java (ensureConnected, getConnectionInfo,
//     isSkipUnavailable, setSkipUnavailable)
//   RemoteConnectionStrategy.java (ConnectionStrategy and its channels per
//     connection, buildConnectionProfile, parseHost, parsePort,
//     parseConfiguredAddress, connect, isRetryableException,
//     shouldRebuildConnection, onNodeDisconnected)
//   SniffConnectionStrategy.java (collectRemoteNodes, the sniff response
//     handler's handleNodes, resolveSeedNode, maybeAddProxyAddress,
//     getRemoteClusterNamePredicate, seedsChanged, proxyChanged,
//     SniffModeInfo)
//   ProxyConnectionStrategy.java (openConnections, MAX_CONNECT_ATTEMPTS_PER_RUN,
//     the cluster name validator, getNoSeedNodeLeftException, ProxyModeInfo)
//   RemoteConnectionManager.java (connectToRemoteClusterNode,
//     getAnyRemoteConnection)
//   RemoteConnectionInfo.java (toXContent's fields)
//   RemoteClusterSettings.java (DEFAULT_NODE_PREDICATE, getNodePredicate)
//   TransportService.java (connectionValidator: the node a connection
//     reaches must be the node it was opened for)
//
// The connections of this node to remote clusters, one set per cluster
// alias, opened as the cluster.remote.<alias>.* settings say: in sniff
// mode to nodes found through a seed node's cluster state, in proxy mode
// as sockets to one address. JVM artifact: the listener queue of a connect
// round and the management executor; a round here runs on the calling
// thread, under a lock a second caller waits on.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use es_codec::stream::StreamOut;

use crate::client::{transport_handshake, Connection};
use crate::cluster_state::{read_sniff_response, RemoteClusterStateRequest};
use crate::discovery::{is_compatible_version, DiscoveryNode, TransportAddress};

/// SniffConnectionStrategy.CHANNELS_PER_CONNECTION
pub const SNIFF_CHANNELS_PER_CONNECTION: usize = 6;
/// ProxyConnectionStrategy.CHANNELS_PER_CONNECTION
pub const PROXY_CHANNELS_PER_CONNECTION: usize = 1;
/// ProxyConnectionStrategy.MAX_CONNECT_ATTEMPTS_PER_RUN
const MAX_CONNECT_ATTEMPTS_PER_RUN: usize = 3;
/// SniffConnectionStrategy.SNIFF_REQUEST_TIMEOUT
const SNIFF_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// RemoteConnectionStrategy.ConnectionStrategy, with its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Sniff { seeds: Vec<String>, proxy: String, node_connections: usize },
    Proxy { address: String, server_name: String, socket_connections: usize },
}

/// A remote cluster's settings (LinkedProjectConfig).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConfig {
    pub alias: String,
    pub mode: Mode,
    pub skip_unavailable: bool,
    /// transport.connect_timeout: connecting and each handshake
    pub connect_timeout: Duration,
    /// cluster.remote.initial_connect_timeout, as the info renders it
    pub initial_connect_timeout: String,
    /// cluster.remote.node.attr: the attribute a node must have true
    pub node_attribute: Option<String>,
}

/// What this node tells the nodes it connects to about itself.
#[derive(Debug, Clone)]
pub struct LocalIdentity {
    pub version_id: i32,
    pub build_hash: String,
    /// IndexVersions.MINIMUM_COMPATIBLE, MINIMUM_READONLY_COMPATIBLE and
    /// IndexVersion.current(): what a node known by its address alone is
    /// given
    pub min_index_version: i32,
    pub min_read_only_index_version: i32,
    pub max_index_version: i32,
}

/// RemoteConnectionInfo
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub alias: String,
    pub mode: Mode,
    pub connected_count: usize,
    pub initial_connect_timeout: String,
    pub skip_unavailable: bool,
}

impl ConnectionInfo {
    /// ModeInfo.isConnected
    pub fn connected(&self) -> bool {
        self.connected_count > 0
    }
}

/// RemoteClusterService.RemoteClusterConnectionStatus
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected,
    Reconnected,
    Updated,
    Unchanged,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Connected => "CONNECTED",
            Status::Reconnected => "RECONNECTED",
            Status::Updated => "UPDATED",
            Status::Unchanged => "UNCHANGED",
        }
    }
}

/// RemoteConnectionStrategy.parseHost / indexOfPortSeparator
pub fn parse_host(address: &str) -> Result<&str, String> {
    Ok(&address[..port_separator(address)?])
}

fn port_separator(address: &str) -> Result<usize, String> {
    match address.rfind(':') {
        Some(i) if i != address.len() => Ok(i),
        _ => Err(format!("remote hosts need to be configured as [host:port], found [{address}] instead")),
    }
}

/// RemoteConnectionStrategy.parsePort: Integer.parseInt of what follows
/// the last colon, above zero.
pub fn parse_port(address: &str) -> Result<i32, String> {
    let text = &address[port_separator(address)? + 1..];
    let port: i32 = parse_java_int(text).ok_or_else(|| "failed to parse port".to_string())?;
    if port <= 0 {
        return Err(format!("port number must be > 0 but was: [{port}]"));
    }
    Ok(port)
}

/// Integer.parseInt: an optional sign then decimal digits, within an int.
fn parse_java_int(text: &str) -> Option<i32> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()
}

/// RemoteConnectionStrategy.parseConfiguredAddress: InetAddress.getByName
/// of the host (the first address it resolves to, IPv4 preferred as the
/// JDK prefers it) and the port.
pub fn resolve_address(address: &str) -> Result<TransportAddress, String> {
    let host = parse_host(address)?;
    let port = parse_port(address)?;
    let literal = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    if let Ok(ip) = literal.parse::<IpAddr>() {
        return Ok(TransportAddress::of(&SocketAddr::new(ip, port as u16)));
    }
    let unknown = || format!("unknown host [{host}]");
    let resolved: Vec<SocketAddr> = (literal, port as u16).to_socket_addrs().map_err(|_| unknown())?.collect();
    let first = resolved.iter().find(|a| a.is_ipv4()).or(resolved.first()).ok_or_else(unknown)?;
    let mut t = TransportAddress::of(first);
    // InetSocketAddress.getHostString: the name it was resolved from
    t.host_string = literal.to_string();
    Ok(t)
}

/// DiscoveryNodeRole.roles(): every built-in role.
const ALL_ROLES: [&str; 14] = [
    "data",
    "data_cold",
    "data_content",
    "data_frozen",
    "data_hot",
    "data_warm",
    "index",
    "ingest",
    "master",
    "ml",
    "remote_cluster_client",
    "search",
    "transform",
    "voting_only",
];

/// A node to connect to that only its address identifies (the seed node
/// of resolveSeedNode, the proxy node of openConnections): versions of
/// the oldest compatible node.
fn address_node(
    identity: &LocalIdentity,
    id: String,
    address: TransportAddress,
    host_name: String,
    host_address: String,
    attributes: Vec<(String, String)>,
) -> DiscoveryNode {
    DiscoveryNode {
        name: String::new(),
        id,
        ephemeral_id: es_index::uuids::random_base64_uuid(),
        host_name,
        host_address,
        address,
        attributes,
        roles: ALL_ROLES.iter().map(|r| r.to_string()).collect(),
        // Version.CURRENT.minimumCompatibilityVersion()
        version: 8_19_00_99,
        min_index_version: identity.min_index_version,
        min_read_only_index_version: identity.min_read_only_index_version,
        max_index_version: identity.max_index_version,
        external_id: String::new(),
    }
}

/// SniffConnectionStrategy.resolveSeedNode
fn resolve_seed_node(identity: &LocalIdentity, alias: &str, seed: &str, proxy: &str) -> Result<DiscoveryNode, String> {
    if proxy.is_empty() {
        let address = resolve_address(seed)?;
        let host_name = address.host_string.clone();
        let host_address = address.socket_addr().ip().to_string();
        Ok(address_node(identity, format!("{alias}#{}", address.describe()), address, host_name, host_address, Vec::new()))
    } else {
        let address = resolve_address(proxy)?;
        let host_name = parse_host(proxy)?.to_string();
        Ok(address_node(
            identity,
            format!("{alias}#{seed}"),
            address,
            host_name.clone(),
            seed.to_string(),
            vec![("server_name".to_string(), host_name)],
        ))
    }
}

/// SniffConnectionStrategy.maybeAddProxyAddress
fn maybe_add_proxy_address(proxy: &str, node: &DiscoveryNode) -> Result<DiscoveryNode, String> {
    if proxy.is_empty() {
        return Ok(node.clone());
    }
    let mut n = node.clone();
    n.address = resolve_address(proxy)?;
    Ok(n)
}

/// One remote cluster's connections (RemoteClusterConnection and its
/// strategy).
pub struct RemoteCluster {
    config: RemoteConfig,
    identity: LocalIdentity,
    skip_unavailable: AtomicBool,
    /// the managed connections, each with the node it reaches
    connections: Mutex<Vec<(DiscoveryNode, Arc<Connection>)>>,
    remote_cluster_name: Mutex<Option<String>>,
    round: Mutex<()>,
    closed: AtomicBool,
    me: Weak<RemoteCluster>,
}

impl RemoteCluster {
    fn new(config: RemoteConfig, identity: LocalIdentity) -> Arc<RemoteCluster> {
        Arc::new_cyclic(|me| RemoteCluster {
            skip_unavailable: AtomicBool::new(config.skip_unavailable),
            config,
            identity,
            connections: Mutex::new(Vec::new()),
            remote_cluster_name: Mutex::new(None),
            round: Mutex::new(()),
            closed: AtomicBool::new(false),
            me: me.clone(),
        })
    }

    fn alias(&self) -> &str {
        &self.config.alias
    }

    fn max_connections(&self) -> usize {
        match &self.config.mode {
            Mode::Sniff { node_connections, .. } => *node_connections,
            Mode::Proxy { socket_connections, .. } => *socket_connections,
        }
    }

    fn size(&self) -> usize {
        self.connections.lock().unwrap().len()
    }

    /// shouldOpenMoreConnections
    fn should_open_more(&self) -> bool {
        self.size() < self.max_connections()
    }

    pub fn skip_unavailable(&self) -> bool {
        self.skip_unavailable.load(Ordering::Relaxed)
    }

    /// RemoteClusterConnection.getConnectionInfo
    pub fn info(&self) -> ConnectionInfo {
        ConnectionInfo {
            alias: self.config.alias.clone(),
            mode: self.config.mode.clone(),
            connected_count: self.size(),
            initial_connect_timeout: self.config.initial_connect_timeout.clone(),
            skip_unavailable: self.skip_unavailable(),
        }
    }

    /// RemoteClusterConnection.ensureConnected: nothing to do when a
    /// connection is open, else a connect round (one at a time).
    pub fn ensure_connected(&self) -> Result<(), String> {
        if self.size() > 0 {
            return Ok(());
        }
        self.connect()
    }

    /// RemoteConnectionStrategy.connect: a round of connectImpl, logged as
    /// connectionAttemptCompleted logs it.
    fn connect(&self) -> Result<(), String> {
        let _round = self.round.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) {
            return Err("connect handler is already closed".into());
        }
        let result = match &self.config.mode {
            Mode::Sniff { seeds, proxy, .. } => self.collect_remote_nodes(seeds, proxy),
            Mode::Proxy { address, server_name, .. } => self.open_proxy_connections(address, server_name),
        };
        if let Err(e) = &result {
            if !self.closed.load(Ordering::SeqCst) {
                eprintln!(
                    "[WARN ][o.e.t.SniffConnectionStrategy] Origin project [default] failed to connect to linked project [default] with alias [{}] on the initial connection attempt: {e}",
                    self.alias()
                );
            }
        }
        result
    }

    /// DEFAULT_NODE_PREDICATE, and the node attribute of getNodePredicate
    fn node_predicate(&self, node: &DiscoveryNode) -> bool {
        let eligible = is_compatible_version(node.version)
            && (!node.has_role("master") || node.can_contain_data() || node.has_role("ingest"));
        eligible
            && match &self.config.node_attribute {
                None => true,
                Some(attr) => node
                    .attributes
                    .iter()
                    .find(|(k, _)| k == attr)
                    .is_some_and(|(_, v)| v.eq_ignore_ascii_case("true")),
            }
    }

    /// RemoteConnectionManager.connectToRemoteClusterNode: nothing when the
    /// node is connected, else a connection of the strategy's channels and
    /// its validation.
    fn connect_to_node(&self, node: &DiscoveryNode, channels: usize, validate: impl Fn(&Connection) -> Result<(), String>) -> Result<(), String> {
        if self.connections.lock().unwrap().iter().any(|(n, _)| n.ephemeral_id == node.ephemeral_id && n.id == node.id) {
            return Ok(());
        }
        let connection = Arc::new(Connection::open(node, channels, self.config.connect_timeout)?);
        if let Err(e) = validate(&connection) {
            connection.close();
            return Err(e);
        }
        let me = self.me.clone();
        let ephemeral = node.ephemeral_id.clone();
        let weak = Arc::downgrade(&connection);
        self.connections.lock().unwrap().push((node.clone(), connection.clone()));
        connection.add_close_listener(Box::new(move || {
            if let Some(cluster) = me.upgrade() {
                cluster.on_node_disconnected(&ephemeral, &weak);
            }
        }));
        Ok(())
    }

    /// RemoteConnectionStrategy.onNodeDisconnected: the connection leaves
    /// the set, and a round fills its place in the background.
    fn on_node_disconnected(&self, ephemeral_id: &str, connection: &Weak<Connection>) {
        self.connections
            .lock()
            .unwrap()
            .retain(|(n, c)| !(n.ephemeral_id == ephemeral_id && connection.upgrade().is_none_or(|x| Arc::ptr_eq(&x, c))));
        if self.closed.load(Ordering::SeqCst) || !self.should_open_more() {
            return;
        }
        if let Some(cluster) = self.me.upgrade() {
            std::thread::spawn(move || {
                // a round that fails is logged, as the reconnect's listener logs it
                let _ = cluster.connect();
            });
        }
    }

    /// TransportService.connectionValidator: the handshake over the new
    /// connection must reach the node it was opened for (the cluster name
    /// is not checked, for cross-cluster connections).
    fn validate_node(&self, connection: &Connection, expected: &DiscoveryNode) -> Result<(), String> {
        let response = transport_handshake(connection, self.config.connect_timeout, None, self.identity.version_id, &self.identity.build_hash)?;
        if response.node.ephemeral_id != expected.ephemeral_id || response.node.id != expected.id {
            return Err(format!(
                "[{}][{}] handshake failed. unexpected remote node {}",
                expected.name,
                expected.address.describe(),
                response.node.describe()
            ));
        }
        Ok(())
    }

    /// SniffConnectionStrategy.collectRemoteNodes over the seeds in order:
    /// a transient connection to the seed, the handshake, a managed
    /// connection to the node it reaches, then the nodes of its cluster
    /// state, connected to until there are enough.
    fn collect_remote_nodes(&self, seeds: &[String], proxy: &str) -> Result<(), String> {
        let alias = self.alias().to_string();
        let mut last_error = None;
        for (i, seed) in seeds.iter().enumerate() {
            let has_next = i + 1 < seeds.len();
            match self.sniff_seed(seed, proxy) {
                Ok(()) => return Ok(()),
                Err((e, retryable)) => {
                    if !(retryable && has_next) {
                        return Err(e);
                    }
                    last_error = Some(e);
                }
            }
        }
        Err(last_error
            .map(|_| format!("no seed node left for cluster: [{alias}]"))
            .unwrap_or_else(|| format!("no seed node left for cluster: [{alias}]")))
    }

    /// One seed of collectRemoteNodes: the error, and whether the next seed
    /// is tried (isRetryableException).
    fn sniff_seed(&self, seed: &str, proxy: &str) -> Result<(), (String, bool)> {
        let alias = self.alias().to_string();
        let seed_node = resolve_seed_node(&self.identity, &alias, seed, proxy).map_err(|e| (e, false))?;
        let transient = Connection::open(&seed_node, SNIFF_CHANNELS_PER_CONNECTION, self.config.connect_timeout).map_err(|e| (e, true))?;
        let expected = self.remote_cluster_name.lock().unwrap().clone();
        let handshake = match transport_handshake(&transient, self.config.connect_timeout, expected.as_deref(), self.identity.version_id, &self.identity.build_hash) {
            Ok(h) => h,
            Err(e) => {
                transient.close();
                return Err((e, true));
            }
        };
        if self.node_predicate(&handshake.node) && self.should_open_more() {
            let node = maybe_add_proxy_address(proxy, &handshake.node).map_err(|e| (e, false))?;
            let validated = self.connect_to_node(&node, SNIFF_CHANNELS_PER_CONNECTION, |c| self.validate_node(c, &node));
            if let Err(e) = validated {
                transient.close();
                return Err((e, true));
            }
        }
        {
            let mut name = self.remote_cluster_name.lock().unwrap();
            if name.is_none() {
                *name = Some(handshake.cluster_name.clone());
            }
        }
        let mut body = StreamOut::new();
        RemoteClusterStateRequest::write_sniff_request(&mut body, transient.version());
        let reply = transient.request(crate::cluster_state::ACTION_NAME, &body.into_bytes(), SNIFF_REQUEST_TIMEOUT);
        let nodes = match reply.map_err(|e| e.describe()).and_then(|b| read_sniff_response(&b, transient.version()).map_err(|e| e.0)) {
            Ok(state) => state.nodes,
            Err(e) => {
                eprintln!("[WARN ][o.e.t.SniffConnectionStrategy] fetching nodes from external cluster {alias} failed: {e}");
                transient.close();
                return Err((e, true));
            }
        };
        // handleNodes
        for node in &nodes {
            if self.node_predicate(node) && self.should_open_more() {
                let with_proxy = maybe_add_proxy_address(proxy, node).map_err(|e| (e, false))?;
                if let Err(e) = self.connect_to_node(&with_proxy, SNIFF_CHANNELS_PER_CONNECTION, |c| self.validate_node(c, node)) {
                    eprintln!(
                        "[WARN ][o.e.t.SniffConnectionStrategy] [{alias}] failed to open managed connection to node [{}]: {e}",
                        node.describe()
                    );
                }
            }
        }
        transient.close();
        if self.size() == 0 {
            return Err((format!("Unable to open any connections to remote cluster [{alias}]"), true));
        }
        Ok(())
    }

    /// ProxyConnectionStrategy.openConnections: up to the configured
    /// sockets to the address, in up to three attempts, each validated by
    /// a handshake whose cluster name the first one fixes.
    fn open_proxy_connections(&self, configured: &str, server_name: &str) -> Result<(), String> {
        let alias = self.alias().to_string();
        let mut errors: Vec<String> = Vec::new();
        for attempt in 1..=MAX_CONNECT_ATTEMPTS_PER_RUN {
            let resolved = resolve_address(configured)?;
            let remaining = self.max_connections().saturating_sub(self.size());
            let attributes =
                if server_name.is_empty() { Vec::new() } else { vec![("server_name".to_string(), server_name.to_string())] };
            let nodes: Vec<DiscoveryNode> = (0..remaining)
                .map(|_| {
                    address_node(
                        &self.identity,
                        format!("{alias}#{}", resolved.describe()),
                        resolved.clone(),
                        resolved.host_string.clone(),
                        resolved.socket_addr().ip().to_string(),
                        attributes.clone(),
                    )
                })
                .collect();
            // the connections of an attempt open at once, each reporting
            // to the attempt's composite listener
            let results: Vec<Result<(), String>> = std::thread::scope(|scope| {
                let handles: Vec<_> = nodes
                    .iter()
                    .map(|node| {
                        scope.spawn(move || {
                            self.connect_to_node(node, PROXY_CHANNELS_PER_CONNECTION, |c| {
                                let response = transport_handshake(
                                    c,
                                    self.config.connect_timeout,
                                    None,
                                    self.identity.version_id,
                                    &self.identity.build_hash,
                                )?;
                                let mut name = self.remote_cluster_name.lock().unwrap();
                                match name.as_deref() {
                                    None => {
                                        *name = Some(response.cluster_name);
                                        Ok(())
                                    }
                                    Some(n) if n == response.cluster_name => Ok(()),
                                    Some(_) => Err(format!(
                                        "[{}][{}] handshake failed. unexpected remote cluster name {}",
                                        node.name,
                                        node.address.describe(),
                                        response.cluster_name
                                    )),
                                }
                            })
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("a connection attempt panicked".to_string()))).collect()
            });
            // deduplicated by their text
            for e in results.into_iter().filter_map(Result::err) {
                if !errors.contains(&e) {
                    errors.push(e);
                }
            }
            if !self.should_open_more() {
                return Ok(());
            }
            if attempt == MAX_CONNECT_ATTEMPTS_PER_RUN && self.size() == 0 {
                return Err(format!(
                    "Unable to open any proxy connections to cluster [{alias}] at address [{}], configuredAddress=[{configured}], configuredServerName=[{}]{}",
                    resolved.describe(),
                    server_name,
                    errors.iter().map(|e| format!("; suppressed: {e}")).collect::<String>()
                ));
            }
        }
        Ok(())
    }

    /// RemoteConnectionManager.getAnyRemoteConnection
    pub fn any_connection(&self) -> Result<Arc<Connection>, String> {
        let connections = self.connections.lock().unwrap();
        connections
            .iter()
            .map(|(_, c)| c)
            .find(|c| !c.is_closed())
            .cloned()
            .ok_or_else(|| format!("[null][null] Unable to connect to [{}]", self.alias()))
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let connections: Vec<_> = self.connections.lock().unwrap().drain(..).collect();
        for (_, c) in connections {
            c.close();
        }
    }

    /// RemoteConnectionStrategy.shouldRebuildConnection: another mode, or
    /// another strategy configuration (the compression and ping settings
    /// are not modelled).
    fn should_rebuild(&self, config: &RemoteConfig) -> bool {
        match (&self.config.mode, &config.mode) {
            (
                Mode::Sniff { seeds: a, proxy: pa, node_connections: na },
                Mode::Sniff { seeds: b, proxy: pb, node_connections: nb },
            ) => {
                // seedsChanged compares the seeds as sets
                let sa: std::collections::BTreeSet<&String> = a.iter().collect();
                let sb: std::collections::BTreeSet<&String> = b.iter().collect();
                na != nb || a.len() != b.len() || sa != sb || pa != pb
            }
            (
                Mode::Proxy { address: a, server_name: sa, socket_connections: na },
                Mode::Proxy { address: b, server_name: sb, socket_connections: nb },
            ) => na != nb || a != b || sa != sb,
            _ => true,
        }
    }
}

impl Drop for RemoteCluster {
    fn drop(&mut self) {
        self.close();
    }
}

/// RemoteClusterService: the remote clusters, in the order they were
/// added.
pub struct RemoteClusters {
    identity: LocalIdentity,
    clusters: Mutex<Vec<Arc<RemoteCluster>>>,
}

impl RemoteClusters {
    pub fn new(identity: LocalIdentity) -> RemoteClusters {
        RemoteClusters { identity, clusters: Mutex::new(Vec::new()) }
    }

    /// updateRemoteCluster: a new cluster connects, a changed strategy
    /// reconnects, a changed skip_unavailable only updates. The caller
    /// waits for the connect round (as updateLinkedProject waits up to ten
    /// seconds; a round is bounded by its connect timeouts).
    pub fn update(&self, config: RemoteConfig) -> Result<Status, String> {
        let (cluster, status) = {
            let mut clusters = self.clusters.lock().unwrap();
            match clusters.iter().position(|c| c.config.alias == config.alias) {
                None => {
                    let c = RemoteCluster::new(config, self.identity.clone());
                    clusters.push(c.clone());
                    (c, Status::Connected)
                }
                Some(i) if clusters[i].should_rebuild(&config) => {
                    let old = clusters.remove(i);
                    old.close();
                    let c = RemoteCluster::new(config, self.identity.clone());
                    clusters.push(c.clone());
                    (c, Status::Reconnected)
                }
                Some(i) if clusters[i].skip_unavailable() != config.skip_unavailable => {
                    clusters[i].skip_unavailable.store(config.skip_unavailable, Ordering::Relaxed);
                    return Ok(Status::Updated);
                }
                Some(_) => return Ok(Status::Unchanged),
            }
        };
        cluster.ensure_connected().map(|()| status)
    }

    /// remove: the connections close.
    pub fn remove(&self, alias: &str) -> bool {
        let removed = {
            let mut clusters = self.clusters.lock().unwrap();
            clusters.iter().position(|c| c.config.alias == alias).map(|i| clusters.remove(i))
        };
        match removed {
            Some(c) => {
                c.close();
                true
            }
            None => false,
        }
    }

    pub fn aliases(&self) -> Vec<String> {
        self.clusters.lock().unwrap().iter().map(|c| c.config.alias.clone()).collect()
    }

    pub fn get(&self, alias: &str) -> Option<Arc<RemoteCluster>> {
        self.clusters.lock().unwrap().iter().find(|c| c.config.alias == alias).cloned()
    }

    /// getRemoteConnectionInfos, in the order the clusters were added
    pub fn infos(&self) -> Vec<ConnectionInfo> {
        self.clusters.lock().unwrap().iter().map(|c| c.info()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> LocalIdentity {
        LocalIdentity {
            version_id: 9_06_00_99,
            build_hash: "h".into(),
            min_index_version: 8_00_00_99,
            min_read_only_index_version: 7_00_00_99,
            max_index_version: 9_000_000,
        }
    }

    #[test]
    fn addresses_parse_as_the_strategy_parses_them() {
        assert_eq!(parse_port("127.0.0.1:9300"), Ok(9300));
        assert_eq!(parse_port("[::1]:9300"), Ok(9300));
        assert_eq!(parse_host("[::1]:9300"), Ok("[::1]"));
        assert_eq!(parse_port("h:0"), Err("port number must be > 0 but was: [0]".into()));
        assert_eq!(parse_port("h:x"), Err("failed to parse port".into()));
        assert_eq!(parse_port("h"), Err("remote hosts need to be configured as [host:port], found [h] instead".into()));
        let a = resolve_address("[::1]:9300").unwrap();
        assert_eq!(a.describe(), "[::1]:9300");
        let seed = resolve_seed_node(&identity(), "c1", "127.0.0.1:9300", "").unwrap();
        assert_eq!(seed.id, "c1#127.0.0.1:9300");
        assert_eq!(seed.host_name, "127.0.0.1");
    }

    #[test]
    fn a_cluster_without_a_listening_seed_fails_to_connect() {
        let clusters = RemoteClusters::new(identity());
        // a port nothing listens on
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let config = RemoteConfig {
            alias: "c1".into(),
            mode: Mode::Sniff { seeds: vec![free.to_string()], proxy: String::new(), node_connections: 3 },
            skip_unavailable: true,
            connect_timeout: Duration::from_secs(2),
            initial_connect_timeout: "30s".into(),
            node_attribute: None,
        };
        assert!(clusters.update(config.clone()).is_err());
        let infos = clusters.infos();
        assert_eq!(infos.len(), 1);
        assert!(!infos[0].connected());
        assert_eq!(clusters.update(config).unwrap(), Status::Unchanged);
        assert!(clusters.remove("c1"));
        assert!(clusters.infos().is_empty());
    }
}
