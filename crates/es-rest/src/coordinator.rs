// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/cluster/):
//   coordination/Coordinator.java (handleJoinRequest: connectToNode, then
//     validateJoinRequest: the state validation and the pings over both
//     channel types, then processJoinRequest; handleJoin as an elected
//     master, ensureTermAtLeast; the single-node discovery refusal)
//   coordination/NodeJoinExecutor.java (execute: an existing node with the
//     same roles, ensureVersionBarrier, ensureNodesCompatibility, the
//     node-join log line; the post-join reroute)
//   version/CompatibilityVersions.java (ensureVersionsCompatibility)
//   node/DiscoveryNodes.java (Builder.validateAdd, nodeExistsWithSameRoles,
//     nodeLeftGeneration)
//   coordination/JoinValidationService.java (validateJoin: the state for
//     the joining node's transport version)
//   coordination/PublicationTransportHandler.java, Publication.java (a full
//     state sent to each node, the commit sent to those that accepted it)
//   service/MasterService.java (a task's listener told once its state is
//     published: the wait for the nodes to apply it)
//   coordination/FollowersChecker.java (the checks, their interval,
//     timeout and retry count, the reasons a node is failed)
//   coordination/LeaderChecker.java (handleLeaderCheck)
//   coordination/NodeLeftExecutor.java (the node-left log line)
//   coordination/Reconfigurator.java (reconfigure: the voting
//     configuration a set of live master-eligible nodes would have)
//   coordination/StatefulPreVoteCollector.java (handlePreVoteRequest: a
//     leader refuses the pre-votes of other candidates)
//   ../indices/ShardLimitValidator.java (LimitGroup.NORMAL.numberOfNodes,
//     hasNonFrozen: the data nodes the shard limit counts)
//
// The node as the elected master of a cluster whose voting configuration
// is this node alone: other nodes join it, master-eligible ones too while
// the Reconfigurator keeps that configuration, follow the states it
// publishes and are checked until they leave. JVM artifact: the thread pools,
// listeners and scheduled tasks; here a transport thread waits for the
// join it handles, a thread publishes each new state and a thread runs
// the follower checks.

use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use es_codec::stream::StreamOut;
use es_transport::client::{transport_handshake, Connection, RequestError};
use es_transport::cluster_state::{CompatibilityVersions, RemoteClusterStateRequest, ServedState};
use es_transport::coordination::{self as wire, JoinRequest, PublishWithJoinResponse};
use es_transport::discovery::DiscoveryNode;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::search::IndicesOptions;

use crate::action::Node;

/// cluster.fault_detection.follower_check.interval (default)
const FOLLOWER_CHECK_INTERVAL: Duration = Duration::from_millis(1000);
/// cluster.fault_detection.follower_check.timeout (default)
const FOLLOWER_CHECK_TIMEOUT: Duration = Duration::from_millis(10000);
/// cluster.fault_detection.follower_check.retry_count (default)
const FOLLOWER_CHECK_RETRY_COUNT: u32 = 3;
/// cluster.publish.timeout (default)
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(30);
/// transport.connect_timeout (default)
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The join validation and pings carry no timeout in Elasticsearch; a
/// bound here keeps a joining node that stops answering from holding the
/// transport thread that waits for it.
const VALIDATION_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a join waits for the state that adds the node to be
/// committed on it: the publication's own timeouts, and a margin.
const JOIN_COMMIT_TIMEOUT: Duration = Duration::from_secs(75);
/// The channels of a connection to a node that follows this one.
const CHANNELS_PER_FOLLOWER: usize = 4;

/// A node that joined the cluster.
struct Follower {
    node: DiscoveryNode,
    versions: CompatibilityVersions,
    features: Vec<String>,
    connection: Arc<Connection>,
    /// the version of the last state committed on it (0 before the first)
    applied: i64,
    /// why the last publication to it failed
    failure: Option<String>,
    /// FollowerChecker.failureCountSinceLastSuccess,
    /// timeoutCountSinceLastSuccess
    failures: u32,
    timeouts: u32,
}

#[derive(Default)]
struct Inner {
    followers: Vec<Follower>,
    /// DiscoveryNodes.nodeLeftGeneration
    node_left_generation: i64,
    /// a state was published that the followers have not been sent
    pending: bool,
}

/// The nodes of the cluster state: this node, then its followers.
pub struct NodesPart {
    pub nodes: Vec<DiscoveryNode>,
    pub versions: Vec<(String, CompatibilityVersions)>,
    pub features: Vec<(String, Vec<String>)>,
    pub node_left_generation: i64,
}

impl NodesPart {
    /// The nodes after this one (those that joined it), each with its
    /// compatibility versions and features.
    pub fn nodes_after_local(self) -> Vec<(DiscoveryNode, CompatibilityVersions, Vec<String>)> {
        self.nodes
            .into_iter()
            .zip(self.versions)
            .zip(self.features)
            .skip(1)
            .map(|((n, (_, v)), (_, f))| (n, v, f))
            .collect()
    }
}

/// The cluster coordination of the elected master.
pub struct Coordinator {
    node: Weak<Node>,
    local: DiscoveryNode,
    inner: Mutex<Inner>,
    changed: Condvar,
}

fn rejected(message: String) -> WireException {
    WireException::plain("CoordinationStateRejectedException", message)
}

impl Coordinator {
    /// The coordinator of the node, with its publisher and follower
    /// checker running.
    pub fn start(node: &Arc<Node>, local: DiscoveryNode) -> Arc<Coordinator> {
        let coordinator =
            Arc::new(Coordinator { node: Arc::downgrade(node), local, inner: Mutex::new(Inner::default()), changed: Condvar::new() });
        if let Ok(svc) = node.indices_service() {
            let weak = Arc::downgrade(&coordinator);
            svc.set_publication_listener(Arc::new(move || {
                if let Some(c) = weak.upgrade() {
                    c.lock().pending = true;
                    c.changed.notify_all();
                }
            }));
            let weak = Arc::downgrade(&coordinator);
            svc.set_publication_waiter(Arc::new(move |version| {
                if let Some(c) = weak.upgrade() {
                    c.await_applied(version, PUBLISH_TIMEOUT);
                }
            }));
            let weak = Arc::downgrade(&coordinator);
            svc.set_data_node_counter(Arc::new(move || {
                weak.upgrade().map_or(0, |c| {
                    c.followers()
                        .iter()
                        .filter(|(n, _)| {
                            n.roles.iter().any(|r| crate::cat_allocation::is_data_role(r) && r != "data_frozen")
                        })
                        .count() as i64
                })
            }));
        }
        let weak = Arc::downgrade(&coordinator);
        std::thread::Builder::new()
            .name("cluster-publisher".into())
            .spawn(move || publisher(weak))
            .expect("the publisher thread starts");
        let weak = Arc::downgrade(&coordinator);
        std::thread::Builder::new()
            .name("followers-checker".into())
            .spawn(move || followers_checker(weak))
            .expect("the followers checker thread starts");
        coordinator
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn node(&self) -> Result<Arc<Node>, WireException> {
        self.node.upgrade().ok_or_else(|| WireException::illegal_state("the node is closed"))
    }

    /// The nodes of the cluster state: this node (with its transport
    /// version and no features, DIVERGENCES D-0034), then the nodes that
    /// joined it.
    pub fn nodes_part(&self) -> NodesPart {
        let inner = self.lock();
        let mut part = NodesPart {
            nodes: vec![self.local.clone()],
            versions: vec![(self.local.id.clone(), CompatibilityVersions::of(es_transport::version::TransportVersion::current().id()))],
            features: vec![(self.local.id.clone(), Vec::new())],
            node_left_generation: inner.node_left_generation,
        };
        for f in &inner.followers {
            part.nodes.push(f.node.clone());
            part.versions.push((f.node.id.clone(), f.versions.clone()));
            part.features.push((f.node.id.clone(), f.features.clone()));
        }
        part
    }

    /// A cluster state update task's wait for its publication: until
    /// every node that joined this one applied the version (or left), at
    /// most `timeout`
    pub fn await_applied(&self, version: i64, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut inner = self.lock();
        loop {
            if inner.followers.iter().all(|f| f.applied >= version) {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            inner = self.changed.wait_timeout(inner, deadline - now).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    /// The nodes that joined this one, each with its connection.
    pub fn followers(&self) -> Vec<(DiscoveryNode, Arc<Connection>)> {
        self.lock().followers.iter().map(|f| (f.node.clone(), f.connection.clone())).collect()
    }

    /// The whole cluster state, as published to the nodes.
    fn full_state(&self, node: &Node) -> Result<ServedState, String> {
        let request = RemoteClusterStateRequest {
            routing_table: true,
            nodes: true,
            metadata: true,
            blocks: true,
            customs: true,
            indices: Vec::new(),
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: true,
                match_open: true,
                match_closed: true,
                include_hidden: true,
                allow_alias_to_multiple_indices: true,
                allow_closed_indices: true,
                allow_selectors: false,
                include_failure_indices: true,
                ignore_throttled: false,
                ignore_aliases: false,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
            wait_for_metadata_version: None,
        };
        crate::local_node::served_state(node, &self.local, &request, self.nodes_part()).map_err(|e| e.reason.clone())
    }

    /// ClusterState.writeTo of the state for a connection's version.
    fn serialize(state: &ServedState, connection: &Connection) -> Result<Vec<u8>, String> {
        let mut out = StreamOut::new();
        es_transport::cluster_state::write_cluster_state(&mut out, state, true, connection.version()).map_err(|e| e.0)?;
        Ok(out.into_bytes())
    }

    /// Coordinator.handleJoinRequest on the elected master: the node is
    /// connected to, validated, added to the cluster state, and answered
    /// once the state that adds it is committed on it.
    pub fn handle_join(self: &Arc<Self>, body: &[u8]) -> Result<Vec<u8>, WireException> {
        let request = JoinRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        let node = self.node()?;
        let svc = node.indices_service().map_err(|e| from_es_exception(&e))?;
        let joining = request.source_node.clone();
        if let Some(es_codec::index_metadata::SettingValue::Str(ty)) = node.settings.given.get("discovery.type") {
            if ty == "single-node" {
                return Err(WireException::illegal_state("cannot join node with [discovery.type] set to [single-node] discovery"));
            }
        }
        // processJoinRequest: updateMaxTermSeen, then the vote's
        // ensureTermAtLeast, which in a higher term would start an
        // election this node does not hold (DIVERGENCES D-0135); a vote in
        // the current term is ignored, the election being won
        let term = svc.current_term();
        if request.term() > term {
            return Err(rejected(format!("incoming term {} does not match current term {term}", request.term())));
        }
        if joining.has_role("master") {
            // the election is won: the vote does not count, then
            // scheduleReconfigurationIfNeeded; this node publishes with a
            // voting configuration of itself only, so a node whose
            // joining would change it is refused
            let live: Vec<DiscoveryNode> = std::iter::once(self.local.clone())
                .chain(self.lock().followers.iter().map(|f| f.node.clone()))
                .filter(|n| n.id != joining.id)
                .chain(std::iter::once(joining.clone()))
                .collect();
            let current = vec![self.local.id.clone()];
            let config = reconfigure(&live, &svc.voting_config_exclusion_ids(), &self.local.id, &current);
            if config != current {
                return Err(WireException::illegal_state(format!(
                    "node [{}] is master-eligible and its joining would make the voting configuration {config:?}; a voting configuration of several nodes is not supported yet",
                    joining.describe_without_attributes()
                )));
            }
        }

        let existing = {
            let mut inner = self.lock();
            match inner.followers.iter_mut().find(|f| f.node.id == joining.id && f.node.ephemeral_id == joining.ephemeral_id) {
                // nodeExistsWithSameRoles: the node's features updated
                Some(f) if f.node.roles == joining.roles => {
                    f.features = request.features.clone();
                    true
                }
                _ => false,
            }
        };
        if !existing {
            self.check_join(&request)?;
            let connection = self.connect(&joining)?;
            self.validate(&node, &joining, &connection)?;
            let connection = Arc::new(connection);
            {
                let mut inner = self.lock();
                let nodes: Vec<DiscoveryNode> =
                    std::iter::once(self.local.clone()).chain(inner.followers.iter().map(|f| f.node.clone())).collect();
                if let Some(message) = validate_add(&nodes, &joining) {
                    return Err(WireException::illegal_argument(message));
                }
                inner.followers.push(Follower {
                    node: joining.clone(),
                    versions: request.compatibility_versions.clone(),
                    features: request.features.clone(),
                    connection: connection.clone(),
                    applied: 0,
                    failure: None,
                    failures: 0,
                    timeouts: 0,
                });
            }
            let weak = Arc::downgrade(self);
            let (id, ephemeral) = (joining.id.clone(), joining.ephemeral_id.clone());
            connection.add_close_listener(Box::new(move || {
                std::thread::spawn(move || {
                    if let Some(c) = weak.upgrade() {
                        c.remove(&id, &ephemeral, "disconnected");
                    }
                });
            }));
            eprintln!(
                "[INFO ][o.e.c.c.NodeJoinExecutor] [{}] node-join: [{}] with reason [joining]",
                self.local.name,
                joining.describe_without_attributes()
            );
        }

        // the state with the node, and the post-join reroute
        svc.publish_nodes_changed().map_err(|e| from_es_exception(&e))?;
        let target = svc.state_view().version;
        let deadline = Instant::now() + JOIN_COMMIT_TIMEOUT;
        let mut inner = self.lock();
        loop {
            let Some(f) = inner.followers.iter_mut().find(|f| f.node.ephemeral_id == joining.ephemeral_id) else {
                return Err(WireException::illegal_state(format!(
                    "node [{}] left the cluster before its join completed",
                    joining.describe_without_attributes()
                )));
            };
            if f.applied >= target {
                return Ok(Vec::new());
            }
            if let Some(failure) = f.failure.take() {
                drop(inner);
                self.remove(&joining.id, &joining.ephemeral_id, "lagging");
                return Err(WireException::illegal_state(format!(
                    "failed to publish the cluster state adding node [{}]: {failure}",
                    joining.describe_without_attributes()
                )));
            }
            let now = Instant::now();
            if now >= deadline {
                drop(inner);
                self.remove(&joining.id, &joining.ephemeral_id, "lagging");
                return Err(WireException::illegal_state(format!(
                    "timed out waiting for the cluster state adding node [{}] to be committed on it",
                    joining.describe_without_attributes()
                )));
            }
            inner = self.changed.wait_timeout(inner, deadline - now).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    /// NodeJoinExecutor.execute's checks of a new node: the version
    /// barrier, the compatibility versions, the nodes' compatibility (the
    /// feature barrier passes: this node has no features, D-0034; the
    /// index compatibility the joining node checks itself on the state it
    /// validates)
    fn check_join(&self, request: &JoinRequest) -> Result<(), WireException> {
        check_join(&self.nodes_part(), request)
    }

    /// TransportService.connectToNode: the connection, the handshake, and
    /// the node it answers as checked
    fn connect(&self, joining: &DiscoveryNode) -> Result<Connection, WireException> {
        let node = self.node()?;
        let connection = Connection::open(joining, CHANNELS_PER_FOLLOWER, CONNECT_TIMEOUT).map_err(WireException::illegal_state)?;
        let response = transport_handshake(
            &connection,
            CONNECT_TIMEOUT,
            Some(&node.settings.cluster_name),
            crate::local_node::VERSION_ID,
            crate::root::BUILD_HASH,
        )
        .map_err(WireException::illegal_state)?;
        if response.node.ephemeral_id != joining.ephemeral_id {
            connection.close();
            return Err(WireException::illegal_state(format!(
                "[{}][{}] handshake failed. unexpected remote node {}",
                joining.name,
                joining.address.describe(),
                response.node.describe()
            )));
        }
        Ok(connection)
    }

    /// validateJoinRequest: the current state sent for the node to check,
    /// then a ping over each channel type
    fn validate(&self, node: &Node, joining: &DiscoveryNode, connection: &Connection) -> Result<(), WireException> {
        let failed = |e: String| {
            connection.close();
            WireException::illegal_state(format!(
                "failed to validate incoming join request from node [{}]: {e}",
                joining.describe_without_attributes()
            ))
        };
        let state = self.full_state(node).map_err(failed)?;
        let bytes = Self::serialize(&state, connection).map_err(failed)?;
        let request = wire::join_validate_request(&bytes);
        connection.request(wire::JOIN_VALIDATE_ACTION_NAME, &request, VALIDATION_TIMEOUT).map_err(|e| failed(e.describe()))?;
        for _ in 0..2 {
            connection
                .request(wire::JOIN_PING_ACTION_NAME, &wire::empty_request(), VALIDATION_TIMEOUT)
                .map_err(|e| failed(e.describe()))?;
        }
        Ok(())
    }

    /// LeaderChecker.handleLeaderCheck: a node of the cluster is answered,
    /// another refused
    /// StatefulPreVoteCollector.handlePreVoteRequest on the elected master:
    /// a candidate is refused, there being a leader. (updateMaxTermSeen
    /// would bump the term of a leader that sees a higher one: an
    /// election this node does not hold, DIVERGENCES D-0135.)
    pub fn handle_pre_vote(&self, body: &[u8]) -> Result<Vec<u8>, WireException> {
        let (source, term) = wire::read_pre_vote_request(body).map_err(|e| WireException::illegal_state(e.0))?;
        Err(rejected(format!(
            "rejecting PreVoteRequest{{sourceNode={}, currentTerm={term}}} as there is already a leader",
            source.describe()
        )))
    }

    pub fn handle_leader_check(&self, body: &[u8]) -> Result<Vec<u8>, WireException> {
        let sender = wire::read_leader_check_request(body).map_err(|e| WireException::illegal_state(e.0))?;
        let known = self.lock().followers.iter().any(|f| f.node.id == sender.id && f.node.ephemeral_id == sender.ephemeral_id);
        if known {
            Ok(Vec::new())
        } else {
            Err(rejected(format!("rejecting check since [{}] has been removed from the cluster", sender.describe_without_attributes())))
        }
    }

    /// The node-left task: the node removed, the next state published
    fn remove(&self, id: &str, ephemeral_id: &str, reason: &str) {
        let removed = {
            let mut inner = self.lock();
            let Some(i) = inner.followers.iter().position(|f| f.node.id == id && f.node.ephemeral_id == ephemeral_id) else { return };
            inner.node_left_generation += 1;
            inner.followers.remove(i)
        };
        self.changed.notify_all();
        removed.connection.close();
        eprintln!(
            "[INFO ][o.e.c.c.NodeLeftExecutor] [{}] node-left: [{}] with reason [{reason}]",
            self.local.name,
            removed.node.describe_without_attributes()
        );
        if let Some(node) = self.node.upgrade() {
            node.health_info.node_left(&id);
            // the state without the node, its copies unassigned
            if let Err(e) = crate::replica_allocation::node_left(&node, &id) {
                eprintln!("[WARN ][o.e.c.c.NodeLeftExecutor] [{}] unexpected failure during [node-left]: {}", self.local.name, e.reason);
            }
        }
    }

    /// The publication of the current state: sent whole to each follower
    /// that has not committed it, then the commit to each that accepted it.
    /// A follower that fails it leaves the cluster (once it has joined;
    /// a joining node's join fails).
    fn publish(&self) {
        let Some(node) = self.node.upgrade() else { return };
        if self.lock().followers.is_empty() {
            return;
        }
        // the current state, which a publication triggered by an earlier
        // one may already have sent: a follower that has it would reject
        // it again (CoordinationState.handlePublishRequest: "incoming
        // version [..] lower or equal to current version [..]")
        let state = self.full_state(&node);
        let version = state.as_ref().map_or(i64::MAX, |s| s.version);
        let targets: Vec<(String, String, Arc<Connection>)> = {
            let inner = self.lock();
            inner
                .followers
                .iter()
                .filter(|f| f.applied < version)
                .map(|f| (f.node.id.clone(), f.node.ephemeral_id.clone(), f.connection.clone()))
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let results: Vec<(String, String, Result<i64, String>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .map(|(id, ephemeral, connection)| {
                    let state = &state;
                    scope.spawn(move || {
                        let result = match state {
                            Ok(state) => self.publish_to(state, connection),
                            Err(e) => Err(e.clone()),
                        };
                        (id.clone(), ephemeral.clone(), result)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("a publication thread does not panic")).collect()
        });
        let mut lagging = Vec::new();
        {
            let mut inner = self.lock();
            for (id, ephemeral, result) in results {
                let Some(f) = inner.followers.iter_mut().find(|f| f.node.id == id && f.node.ephemeral_id == ephemeral) else { continue };
                match result {
                    Ok(version) => {
                        f.applied = f.applied.max(version);
                        f.failure = None;
                    }
                    Err(e) if f.applied == 0 => f.failure = Some(e),
                    Err(e) => lagging.push((id, ephemeral, e)),
                }
            }
        }
        self.changed.notify_all();
        for (id, ephemeral, e) in lagging {
            eprintln!("[WARN ][o.e.c.c.Coordinator] [{}] failed to publish the cluster state to node [{id}]: {e}", self.local.name);
            self.remove(&id, &ephemeral, "lagging");
        }
    }

    /// The state to one follower: the publish request, its response
    /// checked, then the commit. Returns the version committed.
    fn publish_to(&self, state: &ServedState, connection: &Connection) -> Result<i64, String> {
        let term = state.metadata.coordination.term;
        let version = state.version;
        let bytes = Self::serialize(state, connection)?;
        let reply = connection
            .request(wire::PUBLISH_STATE_ACTION_NAME, &wire::full_publish_request(&bytes), PUBLISH_TIMEOUT)
            .map_err(|e| e.describe())?;
        let response = PublishWithJoinResponse::read(&reply).map_err(|e| e.0)?;
        if (response.term, response.version) != (term, version) {
            return Err(format!(
                "the node accepted term [{}] version [{}] for the publication of term [{term}] version [{version}]",
                response.term, response.version
            ));
        }
        connection
            .request(wire::COMMIT_STATE_ACTION_NAME, &wire::apply_commit_request(&self.local, term, version), PUBLISH_TIMEOUT)
            .map_err(|e| e.describe())?;
        Ok(version)
    }

    /// One round of FollowersChecker: each follower that committed a state
    /// is checked; a failed node is removed
    fn check_followers(&self) {
        let Some(node) = self.node.upgrade() else { return };
        let Ok(svc) = node.indices_service() else { return };
        let term = svc.current_term();
        let targets: Vec<(String, String, Arc<Connection>)> = {
            let inner = self.lock();
            inner
                .followers
                .iter()
                .filter(|f| f.applied > 0)
                .map(|f| (f.node.id.clone(), f.node.ephemeral_id.clone(), f.connection.clone()))
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let request = wire::follower_check_request(term, &self.local);
        let results: Vec<(String, String, Result<Vec<u8>, RequestError>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .map(|(id, ephemeral, connection)| {
                    let request = &request;
                    scope.spawn(move || {
                        (id.clone(), ephemeral.clone(), connection.request(wire::FOLLOWER_CHECK_ACTION_NAME, request, FOLLOWER_CHECK_TIMEOUT))
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("a check thread does not panic")).collect()
        });
        let mut failed = Vec::new();
        {
            let mut inner = self.lock();
            for (id, ephemeral, result) in results {
                let Some(f) = inner.followers.iter_mut().find(|f| f.node.id == id && f.node.ephemeral_id == ephemeral) else { continue };
                let error = match result {
                    Ok(_) => {
                        f.failures = 0;
                        f.timeouts = 0;
                        continue;
                    }
                    Err(e) => e,
                };
                if matches!(error, RequestError::Timeout(_)) {
                    f.timeouts += 1;
                } else {
                    f.failures += 1;
                }
                let reason = match &error {
                    // NodeDisconnectedException, ConnectTransportException
                    RequestError::Transport(_) => "disconnected".to_string(),
                    RequestError::Remote(e) if e.root().class == "NodeHealthCheckFailureException" => "health check failed".to_string(),
                    _ if f.failures + f.timeouts >= FOLLOWER_CHECK_RETRY_COUNT => {
                        format!("followers check retry count exceeded [timeouts={}, failures={}]", f.timeouts, f.failures)
                    }
                    _ => continue,
                };
                failed.push((id, ephemeral, reason));
            }
        }
        for (id, ephemeral, reason) in failed {
            self.remove(&id, &ephemeral, &reason);
        }
    }
}

/// NodeJoinExecutor.execute's checks of a new node against the cluster's
/// nodes (see Coordinator::check_join)
fn check_join(part: &NodesPart, request: &JoinRequest) -> Result<(), WireException> {
    let node = &request.source_node;
    let min_version = part.nodes.iter().map(|n| n.version).min().unwrap_or(node.version);
    if node.version < min_version {
        return Err(WireException::illegal_state(format!(
            "node version [{}] may not join a cluster comprising only nodes of version [{}] or greater",
            es_transport::discovery::version_string(node.version),
            es_transport::discovery::version_string(min_version)
        )));
    }
    let min_transport = part.versions.iter().map(|(_, v)| v.transport_version).min().unwrap_or(0);
    let candidate = request.compatibility_versions.transport_version;
    if candidate < min_transport {
        return Err(WireException::illegal_state(format!(
            "node with version [{}] may not join a cluster with minimum version [{}]",
            es_transport::version::TransportVersion::from_id(candidate).to_release_version(),
            es_transport::version::TransportVersion::from_id(min_transport).to_release_version()
        )));
    }
    let mut candidate_invalid = Vec::new();
    let mut existing_invalid = Vec::new();
    for (name, version, hash) in &request.compatibility_versions.system_index_mappings {
        let minimum = part
            .versions
            .iter()
            .flat_map(|(_, v)| v.system_index_mappings.iter())
            .filter(|(n, _, _)| n == name)
            .min_by_key(|(_, v, _)| *v);
        if let Some((_, min_version, min_hash)) = minimum {
            if min_version > version {
                candidate_invalid.push(format!("{name}=MappingsVersion[version={version}, hash={hash}]"));
                existing_invalid.push(format!("{name}=MappingsVersion[version={min_version}, hash={min_hash}]"));
            }
        }
    }
    if !candidate_invalid.is_empty() {
        return Err(WireException::illegal_state(format!(
            "node with system index mappings versions [{{{}}}] may not join a cluster with minimum system index mappings versions [{{{}}}]",
            candidate_invalid.join(", "),
            existing_invalid.join(", ")
        )));
    }
    if !es_transport::discovery::is_compatible_version(node.version) {
        return Err(WireException::illegal_state(format!(
            "node version [{}] is not supported. The cluster contains nodes with version [{}], which is incompatible.",
            es_transport::discovery::version_string(node.version),
            es_transport::RELEASE_VERSION
        )));
    }
    if let Some(message) = validate_add(&part.nodes, node) {
        return Err(WireException::illegal_argument(message));
    }
    Ok(())
}

/// How many nodes the cluster has, and how many of them can hold data:
/// this node and the nodes that joined it.
pub fn node_counts(node: &Node) -> (usize, usize) {
    match node.coordinator.get() {
        Some(c) => {
            let part = c.nodes_part();
            (part.nodes.len(), part.nodes.iter().filter(|n| n.can_contain_data()).count())
        }
        None => (1, 1),
    }
}

/// DiscoveryNodes.Builder.validateAdd against the cluster's nodes
/// Reconfigurator.reconfigure with cluster.auto_shrink_voting_configuration
/// (its default): the live master-eligible nodes and the absent members
/// of the current configuration, not retired, ordered (the master, the
/// live, the current members first, then by id), the first of them up to
/// the largest odd number of live ones (at least one, three once the
/// configuration has three); the current configuration kept when the new
/// one has no quorum of live nodes. Sorted ids.
fn reconfigure(live: &[DiscoveryNode], retired: &[String], master: &str, current: &[String]) -> Vec<String> {
    // VotingConfigNode: id, live, currentMaster, inCurrentConfig
    let mut candidates: Vec<(&str, bool, bool, bool)> = live
        .iter()
        .filter(|n| n.has_role("master") && !retired.contains(&n.id))
        .map(|n| (n.id.as_str(), true, n.id == master, current.contains(&n.id)))
        .collect();
    let live_ids: Vec<&str> = live.iter().filter(|n| n.has_role("master")).map(|n| n.id.as_str()).collect();
    for id in current {
        if !live_ids.contains(&id.as_str()) && !retired.contains(id) && !candidates.iter().any(|c| c.0 == id) {
            candidates.push((id.as_str(), false, false, true));
        }
    }
    // VotingConfigNode.compareTo, in a TreeSet
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)).then(b.3.cmp(&a.3)).then(a.0.cmp(b.0)));
    candidates.dedup_by(|a, b| a.0 == b.0);
    let round_down_to_odd = |n: usize| if n % 2 == 0 { n.saturating_sub(1) } else { n };
    let in_config = candidates.iter().filter(|c| c.3).count();
    let minimum = if in_config < 3 { 1 } else { 3 };
    let live_count = candidates.iter().filter(|c| c.1).count();
    let target = round_down_to_odd(live_count).max(minimum);
    let mut config: Vec<String> = candidates.iter().take(target).map(|c| c.0.to_string()).collect();
    config.sort();
    // VotingConfiguration.hasQuorum(liveNodeIds)
    let voted = config.iter().filter(|id| live_ids.contains(&id.as_str())).count();
    if voted * 2 > config.len() {
        config
    } else {
        let mut current = current.to_vec();
        current.sort();
        current
    }
}

fn validate_add(nodes: &[DiscoveryNode], node: &DiscoveryNode) -> Option<String> {
    for existing in nodes {
        if node.address == existing.address && node.id != existing.id {
            return Some(format!("can't add node {}, found existing node {} with same address", node.describe(), existing.describe()));
        }
        if node.id == existing.id && node.ephemeral_id != existing.ephemeral_id {
            return Some(format!(
                "can't add node {}, found existing node {} with the same id but is a different node instance",
                node.describe(),
                existing.describe()
            ));
        }
    }
    None
}

/// The publisher: each published state, sent to the followers in turn
/// (a state published while one is sent is sent after it; states in
/// between are skipped, as each publication carries the whole state)
fn publisher(weak: Weak<Coordinator>) {
    loop {
        let Some(c) = weak.upgrade() else { return };
        let pending = {
            let mut inner = c.lock();
            if !inner.pending {
                // a bounded wait, so the thread ends once the node is gone
                inner = c.changed.wait_timeout(inner, Duration::from_secs(5)).unwrap_or_else(|p| p.into_inner()).0;
            }
            std::mem::take(&mut inner.pending)
        };
        if pending {
            c.publish();
            // the state applied on this node: its primaries learn of their
            // copies on other nodes
            if let Some(node) = c.node.upgrade() {
                if let Ok(svc) = node.indices_service() {
                    svc.apply_copies_to_trackers();
                }
            }
        }
        // the reroute after a published state (and, each round, the
        // delayed copies whose delay passed: DelayedAllocationService),
        // published as a state of its own
        if let Some(node) = c.node.upgrade() {
            if let Err(e) = crate::replica_allocation::reroute(&node) {
                eprintln!("[WARN ][o.e.c.r.a.AllocationService] [{}] failed to reroute: {}", c.local.name, e.reason);
            }
        }
    }
}

/// FollowersChecker's schedule: a round every interval
fn followers_checker(weak: Weak<Coordinator>) {
    loop {
        std::thread::sleep(FOLLOWER_CHECK_INTERVAL);
        let Some(c) = weak.upgrade() else { return };
        c.check_followers();
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn node(name: &str, id: &str, ephemeral: &str, port: i32, version: i32) -> DiscoveryNode {
        DiscoveryNode {
            name: name.into(),
            id: id.into(),
            ephemeral_id: ephemeral.into(),
            host_name: "127.0.0.1".into(),
            host_address: "127.0.0.1".into(),
            address: es_transport::discovery::TransportAddress { address: vec![127, 0, 0, 1], host_string: "127.0.0.1".into(), port },
            attributes: Vec::new(),
            roles: Vec::new(),
            version,
            min_index_version: 8_000_099,
            min_read_only_index_version: 7_000_099,
            max_index_version: 9_127_000,
            external_id: name.into(),
        }
    }

    fn eligible(id: &str) -> DiscoveryNode {
        let mut n = node(id, id, id, 9300, crate::local_node::VERSION_ID);
        n.roles = vec!["data".into(), "master".into()];
        n
    }

    #[test]
    fn the_voting_configuration_grows_and_shrinks_as_the_reconfigurator_says() {
        let me = vec!["m".to_string()];
        // two master-eligible nodes: one voter, the master
        assert_eq!(reconfigure(&[eligible("m"), eligible("a")], &[], "m", &me), me);
        // a node that is not master-eligible does not count
        assert_eq!(reconfigure(&[eligible("m"), node("c", "c", "c", 9301, 0)], &[], "m", &me), me);
        // three: all of them
        assert_eq!(reconfigure(&[eligible("m"), eligible("b"), eligible("a")], &[], "m", &me), ["a", "b", "m"]);
        // four live: three, the master first, then by id
        assert_eq!(reconfigure(&[eligible("m"), eligible("c"), eligible("b"), eligible("a")], &[], "m", &me), ["a", "b", "m"]);
        // a retired master: the other live node alone
        assert_eq!(reconfigure(&[eligible("m"), eligible("a")], &["m".to_string()], "m", &me), ["a"]);
        // once three, never fewer than three: an absent member stays
        let three = vec!["a".to_string(), "b".to_string(), "m".to_string()];
        assert_eq!(reconfigure(&[eligible("m"), eligible("a")], &[], "m", &three), three);
        // the master, the live, then current members: a quorum of live ones
        let five: Vec<String> = ["a", "b", "c", "d", "m"].iter().map(|s| s.to_string()).collect();
        assert_eq!(reconfigure(&[eligible("m"), eligible("e")], &[], "m", &five), ["a", "e", "m"]);
        // no quorum of live nodes in the new configuration: unchanged
        assert_eq!(reconfigure(&[eligible("m")], &[], "m", &three), three);
    }

    fn cluster(nodes: Vec<DiscoveryNode>, transport_version: i32) -> NodesPart {
        NodesPart {
            versions: nodes.iter().map(|n| (n.id.clone(), CompatibilityVersions::of(transport_version))).collect(),
            features: nodes.iter().map(|n| (n.id.clone(), Vec::new())).collect(),
            nodes,
            node_left_generation: 0,
        }
    }

    fn join(node: DiscoveryNode, transport_version: i32) -> JoinRequest {
        JoinRequest {
            source_node: node,
            compatibility_versions: CompatibilityVersions::of(transport_version),
            features: Vec::new(),
            minimum_term: 1,
            optional_join: None,
        }
    }

    fn message(e: WireException) -> String {
        e.message.unwrap_or_default()
    }

    #[test]
    fn a_node_joins_unless_it_conflicts_or_is_older() {
        let current = es_transport::version::TransportVersion::current().id();
        let master = node("m", "mid", "me", 9300, crate::local_node::VERSION_ID);
        let part = cluster(vec![master.clone()], current);
        assert!(check_join(&part, &join(node("a", "aid", "ae", 9301, crate::local_node::VERSION_ID), current)).is_ok());

        let same_address = node("b", "bid", "be", 9300, crate::local_node::VERSION_ID);
        assert!(message(check_join(&part, &join(same_address, current)).unwrap_err()).ends_with(" with same address"));
        let same_id = node("m", "mid", "other", 9301, crate::local_node::VERSION_ID);
        assert!(message(check_join(&part, &join(same_id, current)).unwrap_err())
            .ends_with(" with the same id but is a different node instance"));

        // the version barrier: 9.5.0 below the cluster's 9.6.0
        let older = node("o", "oid", "oe", 9302, 9_05_00_99);
        assert_eq!(
            message(check_join(&part, &join(older, current)).unwrap_err()),
            "node version [9.5.0] may not join a cluster comprising only nodes of version [9.6.0] or greater"
        );
        let older_transport = check_join(&part, &join(node("t", "tid", "te", 9303, crate::local_node::VERSION_ID), current - 1));
        assert!(message(older_transport.unwrap_err()).starts_with("node with version ["));
    }

    #[test]
    fn older_system_index_mappings_may_not_join() {
        let current = es_transport::version::TransportVersion::current().id();
        let mut part = cluster(vec![node("m", "mid", "me", 9300, crate::local_node::VERSION_ID)], current);
        part.versions[0].1.system_index_mappings.push((".tasks".into(), 2, 7));
        let mut request = join(node("a", "aid", "ae", 9301, crate::local_node::VERSION_ID), current);
        request.compatibility_versions.system_index_mappings.push((".tasks".into(), 1, 5));
        assert_eq!(
            message(check_join(&part, &request).unwrap_err()),
            "node with system index mappings versions [{.tasks=MappingsVersion[version=1, hash=5]}] may not join a cluster \
             with minimum system index mappings versions [{.tasks=MappingsVersion[version=2, hash=7]}]"
        );
    }
}
