// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestClusterAllocationExplainAction.java,
//   action/admin/cluster/allocation/{ClusterAllocationExplainRequest,
//     ClusterAllocationExplanation, TransportClusterAllocationExplainAction}.java,
//   cluster/routing/allocation/{AllocationService (explainShardAllocation),
//     AbstractAllocationDecision, AllocateUnassignedDecision, MoveDecision,
//     NodeAllocationResult, AllocationDecision, ShardAllocationDecision,
//     Explanations, DiskThresholdSettings}.java,
//   cluster/routing/allocation/decider/{Decision, AllocationDeciders,
//     MaxRetryAllocationDecider, ResizeAllocationDecider,
//     ReplicaAfterPrimaryActiveAllocationDecider,
//     RebalanceOnlyWhenActiveAllocationDecider,
//     ClusterRebalanceAllocationDecider, ConcurrentRebalanceAllocationDecider,
//     EnableAllocationDecider, IndexVersionAllocationDecider,
//     NodeVersionAllocationDecider, SnapshotInProgressAllocationDecider,
//     RestoreInProgressAllocationDecider, NodeShutdownAllocationDecider,
//     WriteLoadConstraintDecider, NodeReplacementAllocationDecider,
//     FilterAllocationDecider, SameShardAllocationDecider,
//     DiskThresholdDecider, ThrottlingAllocationDecider,
//     ShardsLimitAllocationDecider, AwarenessAllocationDecider,
//     IndexBalanceAllocationDecider}.java,
//   cluster/routing/allocation/allocator/BalancedShardsAllocator.java
//     (explainShardAllocation, decideMove, explainRebalanceDecision),
//   cluster/node/DiscoveryNodes.java (resolveNode),
//   gateway/{GatewayAllocator, ReplicaShardAllocator}.java
//     (makeAllocationDecision, canBeAllocatedToAtLeastOneNode),
//   cluster/{ClusterInfo, DiskUsage, InternalClusterInfoService}.java,
//   cluster/routing/{ShardRouting (shortSummary), RoutingTable
//     (shardRoutingTable), RoutingNodes (allShardsActive),
//     ExpectedShardSizeEstimator}.java,
//   cluster/ClusterModule.java (the deciders' order),
//   common/ReferenceDocs.java, common/Strings.java (format1Decimals),
//   index/IndexNotFoundException.java, index/shard/ShardNotFoundException.java
//
// GET|POST /_cluster/allocation/explain: why a shard copy is where it is,
// or why it is unassigned.
//
// The data nodes are this node and the Elasticsearch data nodes that
// joined it: primaries are started here, replica copies are assigned to
// the joined nodes or unassigned (IndicesService). The explanation follows
// the allocators and deciders over that routing:
//
// * an unassigned replica goes to the GatewayAllocator's
//   ReplicaShardAllocator, which is not responsible for a replica
//   unassigned since its index was created: the BalancedShardsAllocator
//   then decides, over every data node ranked by weight (balancer.rs).
//   For any other replica, the allocator's pre-check asks every data node
//   whether the replica could go there; when none could, the allocator
//   returns its early NO (in explain mode it fetches shard stores only
//   after fetching was initiated, which a NO pre-check never does);
// * an assigned copy goes to the BalancedShardsAllocator: canRemain on its
//   node, then the move decision over the other nodes in weight order when
//   it may not remain, or else the rebalance explanation, each node placed
//   in the better, the same or a worse balance than the current node;
// * a copy still recovering is not explained: it waits for its
//   initialization.
//
// The allocator only decides what the explanation says: it never moves or
// rebalances a started copy (DIVERGENCES D-0140).
//
// The deciders are the server's, in ClusterModule's order, as they decide
// on this node. Their settings are the defaults except where this node
// models a setting (cluster.routing.allocation.enable;
// index.routing.rebalance.enable; the disk watermarks, node settings
// here): no other allocation setting can be set
// here (DIVERGENCES D-0036, D-0004). The default distribution adds the
// x-pack deciders (data tiers and others) this repository may not port:
// their decisions are not listed (DIVERGENCES D-0058). The joined nodes'
// file systems and shard sizes are read from their node stats.
//
// ClusterInfo (`include_disk_info`, and what DiskThresholdDecider reads):
// Elasticsearch polls the nodes' file systems and the shards' store sizes
// every `cluster.info.update.interval` (30s); here they are read at the
// request, the figures ClusterInfo holds after its next poll. Its maps are
// Map.copyOf copies, whose iteration order is salted per JVM: they render
// sorted here (DIVERGENCES D-0059).

use std::collections::BTreeMap;

use es_data::json::parse_prefix;
use es_index::byte_size::format_1_decimals;
use es_index::cluster_settings::Allocation;
use es_index::errors::EsException;
use es_index::allocation_filters::NodeView;
use es_index::indices::{AssignedReplica, IndicesService, ReplicaCopy, UnassignedPrimary, UnassignedReplica};
use es_index::stats::{CommonStatsFlags, Flag, XContentBuilder};

use es_transport::discovery::{version_string, DiscoveryNode};

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::balancer::{Balancer, ModelIndexMetadata, ModelShard};
use crate::disk_watermarks::DiskWatermarks;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::http::Response;
use crate::local_node::LocalNode;
use crate::rest::RestRequest;
use crate::search_params::content_or_source_param;

/// ReferenceDocs.ALLOCATION_EXPLAIN_API as a 9.6 release renders it
const ALLOCATION_EXPLAIN_API_DOCS: &str =
    "https://www.elastic.co/docs/api/doc/elasticsearch/v9/operation/operation-cluster-allocation-explain?version=9.6";

/// ClusterAllocationExplanation.NO_SHARD_SPECIFIED_MESSAGE
fn no_shard_specified_message() -> String {
    format!(
        "No shard was specified in the explain API request, so this response explains a randomly chosen unassigned shard. \
         There may be other unassigned shards in this cluster which cannot be assigned for different reasons. It may not be \
         possible to assign this shard until one of the other shards is assigned correctly. To explain the allocation of other \
         shards (whether assigned or unassigned) you must specify the target shard in the request to this API. See \
         {ALLOCATION_EXPLAIN_API_DOCS} for more information."
    )
}

/// Explanations.Allocation.ALL_NODES_FORBIDDEN
const ALLOCATION_ALL_NODES_FORBIDDEN: &str = "Elasticsearch isn't allowed to allocate this shard to any of the nodes in the \
     cluster. Choose a node to which you expect this shard to be allocated, find this node in the node-by-node explanation, \
     and address the reasons which prevent Elasticsearch from allocating this shard there.";
/// Explanations.Allocation.THROTTLED
const ALLOCATION_THROTTLED: &str = "Elasticsearch is currently busy with other activities. It expects to be able to allocate \
     this shard when those activities finish. Please wait.";
/// Explanations.Rebalance.NOT_PREFERRED
const REBALANCE_NOT_PREFERRED: &str = "Elasticsearch will not rebalance this shard to another node because it could lead to \
     poorer performance. The total cluster balance weights might improve, were the shard relocated, but it would push one \
     resource usage dimension too high and threaten performance. See the node-by-node explanation to understand what resource \
     usage is high.";
/// Explanations.Rebalance.ALREADY_BALANCED
const REBALANCE_ALREADY_BALANCED: &str = "This shard is in a well-balanced location and satisfies all allocation rules so it \
     will remain on this node. Elasticsearch cannot improve the cluster balance by moving it to another node. If you expect \
     this shard to be rebalanced to another node, find the other node in the node-by-node explanation and address the reasons \
     which prevent Elasticsearch from rebalancing this shard there.";
/// Explanations.Rebalance.CLUSTER_THROTTLE
const REBALANCE_CLUSTER_THROTTLE: &str =
    "Elasticsearch is currently busy with other activities. It will rebalance this shard when those activities finish. Please \
     wait.";
/// Explanations.Rebalance.CANNOT_REBALANCE_CANNOT_ALLOCATE
const REBALANCE_CANNOT_REBALANCE_CANNOT_ALLOCATE: &str = "Elasticsearch is not allowed to allocate or rebalance this shard to \
     another node. If you expect this shard to be rebalanced to another node, find this node in the node-by-node explanation \
     and address the reasons which prevent Elasticsearch from rebalancing this shard there.";
/// Explanations.Rebalance.YES
const REBALANCE_YES: &str = "Elasticsearch can rebalance this shard to another node.";
/// Explanations.Rebalance.NODE_THROTTLE
const REBALANCE_NODE_THROTTLE: &str = "Elasticsearch is attempting to rebalance this shard to another node, but the nodes \
     involved are currently busy with other activities. The shard will be rebalanced when those activities finish. Please wait.";
/// Explanations.Rebalance.CANNOT_REBALANCE_CAN_ALLOCATE
const REBALANCE_CANNOT_REBALANCE_CAN_ALLOCATE: &str = "Elasticsearch is allowed to allocate this shard on another node, and \
     there is at least one node to which it could move this shard that would improve the overall cluster balance, but it isn't \
     allowed to rebalance this shard there. If you expect this shard to be rebalanced to another node, check the cluster-wide \
     rebalancing settings and address any reasons preventing Elasticsearch from rebalancing shards within the cluster, and then \
     find the expected node in the node-by-node explanation and address the reasons which prevent Elasticsearch from moving this \
     shard there.";
/// Explanations.Move.YES
const MOVE_YES: &str = "This shard may not remain on its current node. Elasticsearch will move it to another node.";
/// Explanations.Move.NOT_PREFERRED
const MOVE_NOT_PREFERRED: &str = "This shard may not remain on its current node. Elasticsearch can only move it to cluster \
     nodes where performance could be made worse, but will do so anyway.";
/// Explanations.Move.THROTTLED
const MOVE_THROTTLED: &str = "This shard may not remain on its current node. Elasticsearch is currently busy with other \
     activities and will move this shard to another node when those activities finish. Please wait.";
/// Explanations.Move.NOT_PREFERRED_TO_YES
const MOVE_NOT_PREFERRED_TO_YES: &str =
    "This shard should not remain on its current node for resource usage reasons. Elasticsearch will move it to another node.";
/// Explanations.Move.NOT_PREFERRED_TO_NOT_PREFERRED
const MOVE_NOT_PREFERRED_TO_NOT_PREFERRED: &str = "This shard should not remain on its current node for resource usage \
     reasons, but there are no other eligible nodes that would lead to better resource availability.";
/// Explanations.Move.NOT_PREFERRED_TO_THROTTLED
const MOVE_NOT_PREFERRED_TO_THROTTLED: &str = "This shard should not remain on its current node for resource usage reasons. \
     Elasticsearch is currently busy with other activities and will move this shard to another node when those activities \
     finish. Please wait.";
/// Explanations.Move.NO
const MOVE_NO: &str = "This shard may not remain on its current node, but Elasticsearch isn't allowed to move it to another \
     node. Choose a node to which you expect this shard to be allocated, find this node in the node-by-node explanation, and \
     address the reasons which prevent Elasticsearch from allocating this shard there.";
/// Explanations.Move.NOT_PREFERRED_TO_NO
const MOVE_NOT_PREFERRED_TO_NO: &str = "This shard should not remain on its current node for resource usage reasons, but \
     Elasticsearch isn't allowed to move it to another node. Choose a node to which you expect this shard to be allocated, \
     find this node in the node-by-node explanation, and address the reasons which prevent Elasticsearch from allocating this \
     shard there.";

/// cluster.routing.allocation.node_concurrent_{incoming,outgoing}_recoveries
/// (both default to node_concurrent_recoveries, 2)
const CONCURRENT_RECOVERIES: i32 = 2;
/// cluster.routing.allocation.cluster_concurrent_rebalance default
const CLUSTER_CONCURRENT_REBALANCE: i32 = 2;
/// cluster.routing.allocation.total_shards_per_node and
/// index.routing.allocation.total_shards_per_node defaults (disabled)
const TOTAL_SHARDS_PER_NODE: i32 = -1;


// ------------------------------------------------------------ request

/// ClusterAllocationExplainRequest
#[derive(Debug, Default)]
struct ExplainRequest {
    index: Option<String>,
    shard: Option<i32>,
    primary: Option<bool>,
    current_node: Option<String>,
    include_yes_decisions: bool,
    include_disk_info: bool,
}

impl ExplainRequest {
    fn use_any_unassigned_shard(&self) -> bool {
        self.index.is_none() && self.shard.is_none() && self.primary.is_none() && self.current_node.is_none()
    }

    fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if !self.use_any_unassigned_shard() {
            if self.index.is_none() {
                errors.push("index must be specified".to_string());
            }
            if self.shard.is_none() {
                errors.push("shard must be specified".to_string());
            }
            if self.primary.is_none() {
                errors.push("primary must be specified".to_string());
            }
        }
        errors
    }
}

const BODY_FIELDS: [&str; 4] = ["index", "shard", "primary", "current_node"];

/// ClusterAllocationExplainRequest.PARSER, the ObjectParser
/// "cluster/allocation/explain".
fn parse_body(c: &mut Cursor, r: &mut ExplainRequest) -> Result<(), EsException> {
    const PARSER: &str = "cluster/allocation/explain";
    expect_start_object(c, PARSER)?;
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (kind, text, loc, node) = (t.kind, t.text.clone(), t.loc, t.node);
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, format!("[{PARSER}] no field found")));
                };
                if !BODY_FIELDS.contains(&name.as_str()) {
                    return Err(xcp(name_loc, unknown_field(PARSER, &name, &BODY_FIELDS)));
                }
                // ObjectParser.ValueType: STRING, INT, BOOLEAN, STRING
                let supported = match name.as_str() {
                    "index" | "current_node" => kind == Kind::String,
                    "shard" => matches!(kind, Kind::Number { .. } | Kind::String),
                    _ => matches!(kind, Kind::Boolean | Kind::String),
                };
                if !supported {
                    return Err(xcp(loc, format!("[{PARSER}] {name} doesn't support values of type: {}", kind.name())));
                }
                let set = (|| -> Result<(), EsException> {
                    match name.as_str() {
                        "index" => r.index = Some(c.text()?),
                        "shard" => r.shard = Some(crate::documents::int_value(node)?),
                        "primary" => r.primary = Some(c.boolean_value()?),
                        _ => r.current_node = Some(c.text()?),
                    }
                    Ok(())
                })();
                set.map_err(|e| xcp(c.loc(), format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e))?;
            }
        }
    }
    Ok(())
}

/// RestClusterAllocationExplainAction.prepareRequest
fn read_request(req: &RestRequest) -> Result<ExplainRequest, EsException> {
    // RestUtils.getMasterNodeTimeout
    let _master_timeout = req.param_as_time("master_timeout")?;
    let mut r = ExplainRequest::default();
    if req.has_content() || req.has_param("source") {
        // a request body: the shard comes from it alone
        let body = content_or_source_param(req)?;
        let root = parse_prefix(&body).map_err(body_parse_error)?.0;
        parse_body(&mut Cursor::new(&root), &mut r)?;
    } else {
        r.index = req.param("index");
        r.shard = req.param_as_int("shard")?;
        r.primary = req.param_as_opt_bool("primary")?;
        r.current_node = req.param("current_node");
    }
    r.include_yes_decisions = req.param_as_bool("include_yes_decisions", false)?;
    r.include_disk_info = req.param_as_bool("include_disk_info", false)?;
    Ok(r)
}

// ------------------------------------------------------------ decisions

/// Decision.Type
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Type {
    No,
    NotPreferred,
    Throttle,
    Yes,
}

impl Type {
    /// the order between nodes (compareToBetweenNodes)
    fn node_ordinal(self) -> u8 {
        match self {
            Type::No => 0,
            Type::NotPreferred => 1,
            Type::Throttle => 2,
            Type::Yes => 3,
        }
    }

    /// the order between deciders (compareToBetweenDecisions)
    fn decision_ordinal(self) -> u8 {
        match self {
            Type::No => 0,
            Type::Throttle => 1,
            Type::NotPreferred => 2,
            Type::Yes => 3,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Type::No => "NO",
            Type::NotPreferred => "NOT_PREFERRED",
            Type::Throttle => "THROTTLE",
            Type::Yes => "YES",
        }
    }

    fn assignment_allowed(self) -> bool {
        matches!(self, Type::NotPreferred | Type::Yes)
    }
}

/// Decision.Single with its label and explanation
#[derive(Debug)]
pub(crate) struct Single {
    pub(crate) ty: Type,
    pub(crate) label: &'static str,
    pub(crate) explanation: String,
}

pub(crate) fn yes(label: &'static str, explanation: impl Into<String>) -> Option<Single> {
    Some(Single { ty: Type::Yes, label, explanation: explanation.into() })
}

pub(crate) fn no(label: &'static str, explanation: impl Into<String>) -> Option<Single> {
    Some(Single { ty: Type::No, label, explanation: explanation.into() })
}

/// Decision.Multi, as AllocationDeciders collects it in debug mode: every
/// decider's decision but Decision.ALWAYS (a decider that does not decide,
/// None here), and without the YES ones unless they are asked for.
#[derive(Debug, Default)]
pub(crate) struct Multi(pub(crate) Vec<Single>);

impl Multi {
    pub(crate) fn add(&mut self, include_yes: bool, decision: Option<Single>) {
        if let Some(d) = decision {
            if include_yes || d.ty != Type::Yes {
                self.0.push(d);
            }
        }
    }

    /// the worst decision's type, YES when there is none
    pub(crate) fn ty(&self) -> Type {
        let mut worst: Option<Type> = None;
        for d in &self.0 {
            if worst.is_none_or(|w| d.ty.decision_ordinal() < w.decision_ordinal()) {
                worst = Some(d.ty);
            }
        }
        worst.unwrap_or(Type::Yes)
    }

    /// Decision.Multi.toXContent: each decision as an object
    pub(crate) fn to_xcontent(&self, b: &mut XContentBuilder) {
        for d in &self.0 {
            b.start_object(None);
            b.field_str("decider", d.label);
            b.field_str("decision", d.ty.name());
            b.field_str("explanation", &d.explanation);
            b.end_object();
        }
    }
}

/// AllocationDecision (its toString: the name in lower case)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AllocationDecision {
    Yes,
    Throttled,
    NotPreferred,
    No,
    WorseBalance,
}

impl AllocationDecision {
    fn from_type(t: Type) -> AllocationDecision {
        match t {
            Type::Yes => AllocationDecision::Yes,
            Type::NotPreferred => AllocationDecision::NotPreferred,
            Type::Throttle => AllocationDecision::Throttled,
            Type::No => AllocationDecision::No,
        }
    }

    fn name(self) -> &'static str {
        match self {
            AllocationDecision::Yes => "yes",
            AllocationDecision::Throttled => "throttled",
            AllocationDecision::NotPreferred => "not_preferred",
            AllocationDecision::No => "no",
            AllocationDecision::WorseBalance => "worse_balance",
        }
    }
}

// ------------------------------------------------------------ routing

/// A data node as the deciders weigh it: a RoutingNode of RoutingNodes and
/// its DiscoveryNode.
pub(crate) struct DataNode {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) transport_address: String,
    /// its attributes, in the order its DiscoveryNode holds them
    pub(crate) attributes: Vec<(String, String)>,
    pub(crate) roles: Vec<String>,
    /// what the allocation filters match
    pub(crate) view: NodeView,
    /// its Version id and its max IndexVersion id
    pub(crate) version: i32,
    pub(crate) index_version: i32,
}

impl DataNode {
    fn of(n: &DiscoveryNode, view: NodeView) -> DataNode {
        DataNode {
            id: n.id.clone(),
            name: n.name.clone(),
            transport_address: n.address.describe(),
            attributes: n.attributes.clone(),
            roles: n.roles.clone(),
            view,
            version: n.version,
            index_version: n.max_index_version,
        }
    }
}

/// This node as a data node
pub(crate) fn local_data_node(node: &Node) -> DataNode {
    let local = &node.local;
    DataNode::of(
        &crate::local_node::wire_discovery_node(node),
        NodeView {
            id: local.id.clone(),
            name: local.name.clone(),
            host_name: local.host_name.clone(),
            host_address: local.host_address.clone(),
            publish_address: local.host_address.clone(),
            attributes: local.attributes.clone(),
        },
    )
}

/// The routing nodes: this node and the data nodes that joined it, in the
/// order of RoutingNodes' node map (a HashMap of their ids)
pub(crate) fn data_nodes(node: &Node) -> Vec<DataNode> {
    let followers = crate::node_fanout::followers(node);
    crate::cluster_state::data_node_order(node)
        .into_iter()
        .filter_map(|id| {
            if id == node.local.id {
                return Some(local_data_node(node));
            }
            let (n, _) = followers.iter().find(|(n, _)| n.id == id)?;
            Some(DataNode::of(
                n,
                NodeView {
                    id: n.id.clone(),
                    name: n.name.clone(),
                    host_name: n.host_name.clone(),
                    host_address: n.host_address.clone(),
                    publish_address: n.host_address.clone(),
                    attributes: n.attributes.iter().cloned().collect(),
                },
            ))
        })
        .collect()
}

/// An index of the routing table.
pub(crate) struct IndexRouting {
    pub(crate) name: String,
    pub(crate) uuid: String,
    /// IndexMetadata.getNumberOfReplicas
    pub(crate) replicas: u32,
    /// each shard's primary allocation id
    pub(crate) primaries: Vec<String>,
    /// by shard, its unassigned replica copies
    pub(crate) unassigned: Vec<Vec<UnassignedReplica>>,
    /// by shard, all its replica copies in the routing table's order
    pub(crate) copies: Vec<Vec<ReplicaCopy>>,
    /// by shard: the primary's UnassignedInfo when it has not started
    pub(crate) unassigned_primaries: Vec<Option<UnassignedPrimary>>,
    /// index.routing.allocation.enable, if set
    allocation_enable: Option<Allocation>,
    /// index.routing.rebalance.enable, if set
    rebalance_enable: Option<String>,
    /// index.routing.allocation.total_shards_per_node
    shards_per_node: i32,
    /// why the index's allocation filters refuse this node, if they do
    pub(crate) filter_refusal: Option<String>,
    /// why they refuse each data node, by node id
    filter_refusals: Vec<(String, Option<String>)>,
}

impl IndexRouting {
    /// The UnassignedInfo of the primary of `shard`, when it has not
    /// started.
    pub(crate) fn unassigned_primary(&self, shard: u32) -> Option<&UnassignedPrimary> {
        self.unassigned_primaries.get(shard as usize).and_then(Option::as_ref)
    }

    /// FilterAllocationDecider.shouldFilter for this node (no cluster
    /// filter can be set here)
    pub(crate) fn filter_decision(&self) -> Option<Single> {
        filter_single(&self.filter_refusal)
    }

    /// FilterAllocationDecider.shouldFilter for a data node
    fn filter_decision_on(&self, node_id: &str) -> Option<Single> {
        match self.filter_refusals.iter().find(|(id, _)| id == node_id) {
            Some((_, refusal)) => filter_single(refusal),
            None => filter_single(&self.filter_refusal),
        }
    }

    /// The replica copies of `shard` assigned to a node
    fn assigned_replicas(&self, shard: u32) -> impl Iterator<Item = &AssignedReplica> {
        self.copies.get(shard as usize).into_iter().flatten().filter_map(ReplicaCopy::assigned)
    }

    /// RoutingNodes.allShardsActive: every copy of the shard assigned and
    /// started
    fn all_copies_active(&self, shard: u32) -> bool {
        let replicas: Vec<&ReplicaCopy> = self.copies.get(shard as usize).into_iter().flatten().collect();
        self.unassigned_primary(shard).is_none()
            && replicas.len() == self.replicas as usize
            && replicas.iter().all(|c| c.assigned().is_some_and(|a| a.started))
    }
}

fn filter_single(refusal: &Option<String>) -> Option<Single> {
    match refusal {
        None => yes("filter", "node passes include/exclude/require filters"),
        Some(why) => no("filter", why.clone()),
    }
}

/// A ShardRouting of the routing table: a primary (started here, or
/// unassigned) or a replica copy (unassigned, or assigned to a node).
pub(crate) struct Copy<'a> {
    pub(crate) index: &'a IndexRouting,
    pub(crate) shard: u32,
    /// the unassigned replica copy's info; None for the primary
    pub(crate) unassigned: Option<&'a UnassignedReplica>,
    /// the unassigned primary's info; None for a started primary and a
    /// replica
    pub(crate) primary_info: Option<&'a UnassignedPrimary>,
    /// the assigned replica copy
    pub(crate) assigned: Option<&'a AssignedReplica>,
}

impl Copy<'_> {
    fn primary(&self) -> bool {
        self.unassigned.is_none() && self.assigned.is_none()
    }

    /// a started primary or a started replica copy
    fn started(&self) -> bool {
        match self.assigned {
            Some(a) => a.started,
            None => self.primary() && self.primary_info.is_none(),
        }
    }

    /// ShardId.toString
    pub(crate) fn shard_id(&self) -> String {
        format!("[{}][{}]", self.index.name, self.shard)
    }
}

/// ShardRouting.shortSummary of a started primary on `node_id` (a started
/// shard keeps no recovery source, priority or unassigned info).
pub(crate) fn started_summary(index: &IndexRouting, shard: u32, node_id: &str) -> String {
    format!(
        "[{}][{shard}], node[{node_id}], [P], s[STARTED], a[id={}], failed_attempts[0]",
        index.name, index.primaries[shard as usize]
    )
}

/// ReferenceDocs.ALLOCATION_EXPLAIN_MAX_RETRY as a 9.6 release renders it
const MAX_RETRY_DOCS: &str =
    "https://www.elastic.co/docs/troubleshoot/elasticsearch/diagnose-unassigned-shards?version=9.6#maximum-retries-exceeded";

/// ThrottlingAllocationDecider: cluster.routing.allocation.node_initial_primaries_recoveries
/// (its default; it cannot be set here)
const INITIAL_PRIMARIES_RECOVERIES: i32 = 4;

/// ClusterInfo's figures as InternalClusterInfoService gathers them.
pub(crate) struct ClusterInfo {
    /// by node id: its name, its least and its most available data path
    usages: BTreeMap<String, (String, DiskUsage, DiskUsage)>,
    /// shardIdentifierFromRouting -> store size
    shard_sizes: BTreeMap<String, i64>,
    /// ShardId -> total data set size
    data_set_sizes: BTreeMap<String, i64>,
    /// NodeAndShard -> the shard's data path
    shard_paths: BTreeMap<String, String>,
    /// the reserved space by node and data path: (total, shard ids)
    reserved: BTreeMap<(String, String), (i64, Vec<String>)>,
}

impl ClusterInfo {
    /// ClusterInfo.getShardSize(shardId, true): the primary's store size,
    /// if known
    pub(crate) fn primary_size(&self, index: &str, shard: u32) -> Option<i64> {
        self.shard_sizes.get(&format!("[{index}][{shard}][p]")).copied()
    }

    /// ClusterInfo.getShardSize(shardId, false)
    fn replica_size(&self, index: &str, shard: u32) -> Option<i64> {
        self.shard_sizes.get(&format!("[{index}][{shard}][r]")).copied()
    }

    /// DiskThresholdDecider.getDiskUsage's usage of a node (the least or
    /// the most available path), the average of the others' when the node
    /// reports none; None when no node reports any (earlyTerminate)
    fn usage_of(&self, node: &DataNode, most: bool) -> Option<DiskUsage> {
        if self.usages.is_empty() {
            return None;
        }
        if let Some((_, least, most_available)) = self.usages.get(&node.id) {
            return Some(if most { most_available.clone() } else { least.clone() });
        }
        // averageUsage
        let n = self.usages.len() as i64;
        let pick = |u: &(String, DiskUsage, DiskUsage)| if most { u.2.clone() } else { u.1.clone() };
        let (total, free) = self.usages.values().map(pick).fold((0, 0), |(t, f), u| (t + u.total, f + u.free));
        Some(DiskUsage { path: "_na_".into(), total: total / n, free: free / n })
    }

    /// ClusterInfo.getReservedSpace(nodeId, path)
    fn reserved(&self, node_id: &str, path: &str) -> Option<&(i64, Vec<String>)> {
        self.reserved.get(&(node_id.to_string(), path.to_string()))
    }
}

/// DiskUsage
#[derive(Clone)]
struct DiskUsage {
    path: String,
    total: i64,
    /// the usable bytes (FsInfo.Path.getAvailable)
    free: i64,
}

impl DiskUsage {
    fn free_disk_as_percentage(&self) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            100.0 * self.free as f64 / self.total as f64
        }
    }

    /// DiskUsage.toShortXContent
    fn to_short_xcontent(&self, b: &mut XContentBuilder) {
        // truncatePercent: Math.round(pct * 10.0) / 10.0
        let truncate = |pct: f64| (pct * 10.0 + 0.5).floor() / 10.0;
        b.field_str("path", &self.path);
        b.human_readable_bytes("total_bytes", "total", self.total);
        b.human_readable_bytes("used_bytes", "used", self.total - self.free);
        b.human_readable_bytes("free_bytes", "free", self.free);
        b.field_f64("free_disk_percent", truncate(self.free_disk_as_percentage()));
        b.field_f64("used_disk_percent", truncate(100.0 - self.free_disk_as_percentage()));
    }
}

/// The allocation settings the deciders read (cluster settings)
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// cluster.routing.allocation.node_concurrent_{incoming,outgoing}_recoveries
    incoming: i32,
    outgoing: i32,
    /// cluster.routing.allocation.total_shards_per_node
    cluster_shards_per_node: i32,
}

impl Limits {
    pub(crate) fn of(settings: &es_index::cluster_settings::ClusterSettings) -> Limits {
        let int = |key: &str, default: i32| settings.get(key).and_then(|v| v.parse::<i32>().ok()).unwrap_or(default);
        let fallback = int("cluster.routing.allocation.node_concurrent_recoveries", CONCURRENT_RECOVERIES);
        Limits {
            incoming: int("cluster.routing.allocation.node_concurrent_incoming_recoveries", fallback),
            outgoing: int("cluster.routing.allocation.node_concurrent_outgoing_recoveries", fallback),
            cluster_shards_per_node: int("cluster.routing.allocation.total_shards_per_node", TOTAL_SHARDS_PER_NODE),
        }
    }
}

/// What the explanation reads of the cluster: the routing table, the
/// settings the deciders read, ClusterInfo.
pub(crate) struct Routing<'a> {
    pub(crate) local: &'a LocalNode,
    /// the routing nodes, in RoutingNodes' order (this one among them)
    pub(crate) nodes: Vec<DataNode>,
    /// the routing table's indices, in its iteration order
    pub(crate) indices: Vec<IndexRouting>,
    /// cluster.routing.allocation.enable
    pub(crate) enable: Allocation,
    pub(crate) limits: Limits,
    /// the disk watermarks (DiskThresholdSettings)
    pub(crate) watermarks: DiskWatermarks,
    pub(crate) info: ClusterInfo,
    /// DebugMode.ON (else EXCLUDE_YES_DECISIONS)
    pub(crate) include_yes: bool,
    /// RoutingAllocation.ignoreDisable: set while the reroute API's
    /// commands run
    pub(crate) ignore_disable: bool,
}

/// ByteSizeValue.ofBytes(bytes).toString()
fn bytes(n: i64) -> String {
    es_index::byte_size::ByteSizeValue { bytes: n, desired_unit: es_index::byte_size::Unit::Bytes }.to_java_string()
}

pub(crate) fn throttle(label: &'static str, explanation: impl Into<String>) -> Option<Single> {
    Some(Single { ty: Type::Throttle, label, explanation: explanation.into() })
}

/// ShardRouting.shortSummary of an assigned replica copy
fn replica_summary(index: &IndexRouting, shard: u32, copy: &AssignedReplica) -> String {
    let mut s = format!("[{}][{shard}], node[{}], [R]", index.name, copy.node_id);
    if !copy.started {
        s.push_str(", recovery_source[peer recovery]");
        if let Some(u) = &copy.unassigned_info {
            s.push_str(&format!(", recovery_priority[{}]", u.priority));
        }
    }
    s.push_str(if copy.started { ", s[STARTED]" } else { ", s[INITIALIZING]" });
    s.push_str(&format!(", a[id={}]", copy.allocation_id));
    if let Some(u) = copy.unassigned_info.as_ref().filter(|_| !copy.started) {
        s.push_str(&format!(", {}", crate::write_replication::unassigned_info_string(u)));
    }
    s.push_str(", failed_attempts[0]");
    if copy.expected_shard_size != -1 {
        s.push_str(&format!(", expected_shard_size[{}]", copy.expected_shard_size));
    }
    s
}

impl Routing<'_> {
    pub(crate) fn node_id(&self) -> &str {
        &self.local.id
    }

    /// this node among the routing nodes
    fn local_node(&self) -> &DataNode {
        self.nodes.iter().find(|n| n.id == self.local.id).expect("this node is a data node")
    }

    fn node(&self, id: &str) -> Option<&DataNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The copies a node holds: (index, shard, primary, the replica copy)
    fn copies_on<'a>(&'a self, node_id: &'a str) -> impl Iterator<Item = (&'a IndexRouting, u32, Option<&'a AssignedReplica>)> + 'a {
        let local = node_id == self.local.id;
        self.indices.iter().flat_map(move |index| {
            (0..index.primaries.len() as u32).flat_map(move |shard| {
                let primary = (local && index.unassigned_primary(shard).is_none()).then_some((index, shard, None));
                let replicas = index.assigned_replicas(shard).filter(move |a| a.node_id == node_id).map(move |a| (index, shard, Some(a)));
                primary.into_iter().chain(replicas)
            })
        })
    }

    /// RoutingNodes.getIncomingRecoveries: the copies recovering onto a
    /// node from a peer
    fn incoming_recoveries(&self, node_id: &str) -> i32 {
        self.copies_on(node_id).filter(|(_, _, a)| a.is_some_and(|a| !a.started)).count() as i32
    }

    /// RoutingNodes.getOutgoingRecoveries of the primaries' node (this
    /// one): every replica copy recovering
    fn outgoing_recoveries(&self) -> i32 {
        self.indices
            .iter()
            .flat_map(|i| i.copies.iter().flatten())
            .filter(|c| c.assigned().is_some_and(|a| !a.started))
            .count() as i32
    }

    /// SameShardAllocationDecider: the copy of the shard a node holds
    fn copy_summary_on(&self, copy: &Copy, node_id: &str) -> Option<String> {
        if node_id == self.local.id && copy.index.unassigned_primary(copy.shard).is_none() {
            return Some(started_summary(copy.index, copy.shard, node_id));
        }
        copy.index
            .assigned_replicas(copy.shard)
            .find(|a| a.node_id == node_id)
            .map(|a| replica_summary(copy.index, copy.shard, a))
    }

    // ---- the deciders, in ClusterModule.createAllocationDeciders' order

    /// AllocationDeciders.canAllocate(shard, node) on this node, in debug
    /// mode.
    pub(crate) fn can_allocate(&self, copy: &Copy) -> Multi {
        self.can_allocate_on(copy, self.local_node())
    }

    /// AllocationDeciders.canAllocate(shard, node): an unassigned copy, or
    /// a started one to relocate.
    fn can_allocate_on(&self, copy: &Copy, target: &DataNode) -> Multi {
        let y = self.include_yes;
        let index = copy.index;
        let primary = copy.primary();
        let started = copy.started();
        let primary_active = index.unassigned_primary(copy.shard).is_none();
        let mut m = Multi::default();
        // MaxRetryAllocationDecider
        m.add(y, self.max_retry(copy));
        // ResizeAllocationDecider: no resize source (Decision.ALWAYS)
        // ReplicaAfterPrimaryActiveAllocationDecider
        if primary {
            m.add(y, yes("replica_after_primary_active", "shard is primary and can be allocated"));
        } else if primary_active {
            m.add(y, yes("replica_after_primary_active", "primary shard for this replica is already active"));
        } else {
            m.add(y, no("replica_after_primary_active", "primary shard for this replica is not yet active"));
        }
        // RebalanceOnlyWhenActive, ClusterRebalance, ConcurrentRebalance:
        // rebalancing deciders (Decision.ALWAYS)
        // EnableAllocationDecider: a new primary is an inactive one of an
        // empty store
        let new_primary = copy.primary_info.is_some_and(|p| !p.existing_store);
        m.add(y, self.enable_can_allocate(index, primary, new_primary));
        // IndexVersionAllocationDecider, NodeVersionAllocationDecider
        let source = self.local_node();
        if primary && !started {
            m.add(y, yes("index_version", "no existing allocation, assuming compatible"));
            m.add(y, yes("node_version", "the primary shard is new or already existed on the node"));
        } else if primary {
            // a relocating primary, from this node
            let (from, to) = (index_release(source.index_version), index_release(target.index_version));
            m.add(
                y,
                if target.index_version >= source.index_version {
                    yes(
                        "index_version",
                        format!("can relocate primary shard from a node with index version [{from}] to a node with equal-or-newer index version [{to}]"),
                    )
                } else {
                    no(
                        "index_version",
                        format!("cannot relocate primary shard from a node with index version [{from}] to a node with older index version [{to}]"),
                    )
                },
            );
            let (from, to) = (version_string(source.version), version_string(target.version));
            m.add(
                y,
                if target.version >= source.version {
                    yes("node_version", format!("can relocate primary shard from a node with version [{from}] to a node with equal-or-newer version [{to}]"))
                } else {
                    no("node_version", format!("cannot relocate primary shard from a node with version [{from}] to a node with older version [{to}]"))
                },
            );
        } else if primary_active {
            // a replica: the primary's node is this one
            let (target_v, primary_v) = (index_release(target.index_version), index_release(source.index_version));
            m.add(
                y,
                if target.index_version >= source.index_version {
                    yes(
                        "index_version",
                        format!(
                            "can allocate replica shard to a node with index version [{target_v}] since this is equal-or-newer \
                             than the primary index version [{primary_v}]"
                        ),
                    )
                } else {
                    no(
                        "index_version",
                        format!(
                            "cannot allocate replica shard to a node with index version [{target_v}] since this is older than \
                             the primary index version [{primary_v}]"
                        ),
                    )
                },
            );
            let (target_v, primary_v) = (version_string(target.version), version_string(source.version));
            m.add(
                y,
                if target.version >= source.version {
                    yes(
                        "node_version",
                        format!(
                            "can allocate replica shard to a node with version [{target_v}] since this is equal-or-newer than \
                             the primary version [{primary_v}]"
                        ),
                    )
                } else {
                    no(
                        "node_version",
                        format!(
                            "cannot allocate replica shard to a node with version [{target_v}] since this is older than the \
                             primary version [{primary_v}]"
                        ),
                    )
                },
            );
        } else {
            m.add(y, yes("index_version", "no active primary shard yet"));
            m.add(y, yes("node_version", "no active primary shard yet"));
        }
        // SnapshotInProgressAllocationDecider: a started primary is checked
        // against the running snapshots (none here)
        if primary && started {
            m.add(y, yes("snapshot_in_progress", "no snapshots are currently running"));
        } else {
            m.add(y, yes("snapshot_in_progress", "the shard is not being snapshotted"));
        }
        // RestoreInProgressAllocationDecider: not a snapshot recovery
        m.add(y, yes("restore_in_progress", "ignored as shard is not being recovered from a snapshot"));
        // NodeShutdownAllocationDecider: no shutdown can be registered here
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        // WriteLoadConstraintDecider: its feature flag is off in a release
        m.add(y, yes("write_load", "Decider is disabled"));
        // NodeReplacementAllocationDecider
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        // FilterAllocationDecider (the tier preference is trimmed off)
        m.add(y, index.filter_decision_on(&target.id));
        // SameShardAllocationDecider
        m.add(
            y,
            match self.copy_summary_on(copy, &target.id) {
                Some(summary) => no("same_shard", format!("a copy of this shard is already allocated to this node [{summary}]")),
                None => yes("same_shard", "this node does not hold a copy of this shard"),
            },
        );
        // DiskThresholdDecider
        m.add(y, self.disk_can_allocate_on(copy, target));
        // ThrottlingAllocationDecider
        m.add(y, self.throttling(copy, target, primary_active));
        // ShardsLimitAllocationDecider
        m.add(y, self.shards_limit_on(copy, target, false));
        // AwarenessAllocationDecider: no awareness attribute can be set here
        m.add(y, awareness());
        // IndexBalanceAllocationDecider: not a stateless node
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
    }

    /// MaxRetryAllocationDecider.canAllocate
    fn max_retry(&self, copy: &Copy) -> Option<Single> {
        let max = es_index::indices::MAX_RETRIES;
        let (failed, info) = if let Some(p) = copy.primary_info {
            (p.failed_attempts, Some(unassigned_info_string(p, self.node_id())))
        } else if let Some(u) = copy.unassigned {
            (u.failed_allocations, Some(crate::write_replication::unassigned_info_string(u)))
        } else {
            (0, None)
        };
        if failed == 0 {
            yes("max_retry", "shard has no previous failures")
        } else if failed >= max {
            no(
                "max_retry",
                format!(
                    "shard has exceeded the maximum number of retries [{max}] on failed allocation attempts - manually call \
                     [POST /_cluster/reroute?retry_failed] to retry, and for more information, see [{MAX_RETRY_DOCS}] [{}]",
                    info.unwrap_or_default()
                ),
            )
        } else {
            yes("max_retry", format!("shard has failed allocating [{failed}] times but [{max}] retries are allowed"))
        }
    }

    /// ThrottlingAllocationDecider.canAllocate
    fn throttling(&self, copy: &Copy, target: &DataNode, primary_active: bool) -> Option<Single> {
        const NAME: &str = "throttling";
        if copy.primary() && copy.primary_info.is_some() {
            // an initial primary: none initializes on any node here
            return yes(NAME, format!("below primary recovery limit of [{INITIAL_PRIMARIES_RECOVERIES}]"));
        }
        let Limits { incoming: in_limit, outgoing: out_limit, .. } = self.limits;
        let incoming = self.incoming_recoveries(&target.id);
        if incoming >= in_limit {
            return throttle(
                NAME,
                format!(
                    "reached the limit of incoming shard recoveries [{incoming}], cluster setting \
                     [cluster.routing.allocation.node_concurrent_incoming_recoveries={in_limit}] (can also be set via \
                     [cluster.routing.allocation.node_concurrent_recoveries])"
                ),
            );
        }
        if !primary_active {
            return no(NAME, "primary shard for this replica is not yet active");
        }
        let outgoing = self.outgoing_recoveries();
        if outgoing >= out_limit {
            return throttle(
                NAME,
                format!(
                    "reached the limit of outgoing shard recoveries [{outgoing}] on the node [{}] which holds the primary, \
                     cluster setting [cluster.routing.allocation.node_concurrent_outgoing_recoveries={out_limit}] (can also \
                     be set via [cluster.routing.allocation.node_concurrent_recoveries])",
                    self.local.id
                ),
            );
        }
        yes(NAME, format!("below shard recovery limit of outgoing: [{outgoing} < {out_limit}] incoming: [{incoming} < {in_limit}]"))
    }

    /// ShardsLimitAllocationDecider.doDecide: `remain` (canRemain: over the
    /// limit) or canAllocate (at the limit)
    fn shards_limit_on(&self, copy: &Copy, node: &DataNode, remain: bool) -> Option<Single> {
        const NAME: &str = "shards_limit";
        let index_limit = copy.index.shards_per_node;
        let cluster_limit = self.limits.cluster_shards_per_node;
        if index_limit <= 0 && cluster_limit <= 0 {
            return yes(NAME, format!("total shard limits are disabled: [index: {index_limit}, cluster: {cluster_limit}] <= 0"));
        }
        let decide = |count: i32, limit: i32| if remain { count > limit } else { count >= limit };
        // RoutingNode.numberOfOwningShards: nothing relocates here
        let node_count = self.copies_on(&node.id).count() as i32;
        if cluster_limit > 0 && decide(node_count, cluster_limit) {
            return no(
                NAME,
                format!(
                    "too many shards [{node_count}] allocated to this node, cluster setting \
                     [cluster.routing.allocation.total_shards_per_node={cluster_limit}]"
                ),
            );
        }
        if index_limit > 0 {
            let index_count = self.copies_on(&node.id).filter(|(i, _, _)| i.name == copy.index.name).count() as i32;
            if decide(index_count, index_limit) {
                return no(
                    NAME,
                    format!(
                        "too many shards [{index_count}] allocated to this node for index [{}], index setting \
                         [index.routing.allocation.total_shards_per_node={index_limit}]",
                        copy.index.name
                    ),
                );
            }
        }
        yes(
            NAME,
            format!(
                "the shard count [{node_count}] for this node is under the index limit [{index_limit}] and cluster level node \
                 limit [{cluster_limit}]"
            ),
        )
    }

    /// EnableAllocationDecider.canAllocate: the index setting when the
    /// index has it, else the cluster setting; `new_primary`: an inactive
    /// primary that does not recover an existing store.
    pub(crate) fn enable_can_allocate(&self, index: &IndexRouting, primary: bool, new_primary: bool) -> Option<Single> {
        if self.ignore_disable {
            return yes(
                "enable",
                "explicitly ignoring any disabling of allocation due to manual allocation commands via the reroute API",
            );
        }
        let (enable, used_index_setting) = match index.allocation_enable {
            Some(enable) => (enable, true),
            None => (self.enable, false),
        };
        let setting = |v: &str| {
            if used_index_setting {
                format!("index setting [index.routing.allocation.enable={v}]")
            } else {
                format!("cluster setting [cluster.routing.allocation.enable={v}]")
            }
        };
        match enable {
            Allocation::All => yes("enable", "all allocations are allowed"),
            Allocation::None => no("enable", format!("no allocations are allowed due to {}", setting("none"))),
            Allocation::NewPrimaries if primary && new_primary => yes("enable", "new primary allocations are allowed"),
            Allocation::NewPrimaries => {
                no("enable", format!("non-new primary allocations are forbidden due to {}", setting("new_primaries")))
            }
            Allocation::Primaries if primary => yes("enable", "primary allocations are allowed"),
            Allocation::Primaries => no("enable", format!("replica allocations are forbidden due to {}", setting("primaries"))),
        }
    }

    /// AllocationDeciders.canRemain(shard, node) for a started copy on its
    /// node.
    fn can_remain(&self, copy: &Copy, node: &DataNode) -> Multi {
        let y = self.include_yes;
        let mut m = Multi::default();
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        m.add(y, yes("write_load", "canRemain() is not enabled"));
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        m.add(y, copy.index.filter_decision_on(&node.id));
        m.add(y, self.disk_can_remain(copy, node));
        m.add(y, self.shards_limit_on(copy, node, true));
        m.add(y, awareness());
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
    }

    /// AllocationDeciders.canRebalance(shard) for a started copy.
    fn can_rebalance(&self, copy: &Copy) -> Multi {
        let y = self.include_yes;
        let index = copy.index;
        let mut m = Multi::default();
        // RebalanceOnlyWhenActiveAllocationDecider
        m.add(
            y,
            if index.all_copies_active(copy.shard) {
                yes("rebalance_only_when_active", "rebalancing is allowed as all copies of this shard are active")
            } else {
                no("rebalance_only_when_active", "rebalancing is not allowed until all copies of this shard are active")
            },
        );
        // ClusterRebalanceAllocationDecider: `always` under the desired
        // balance allocator
        m.add(y, yes("cluster_rebalance", "all shards are active"));
        // ConcurrentRebalanceAllocationDecider: nothing relocates
        m.add(
            y,
            yes(
                "concurrent_rebalance",
                format!(
                    "below threshold [{CLUSTER_CONCURRENT_REBALANCE}] for concurrent rebalances, current rebalance shard count [0]"
                ),
            ),
        );
        // EnableAllocationDecider.canRebalance(shard): the index setting,
        // else cluster.routing.rebalance.enable (`all`: it cannot be set here)
        let (enable, used_index) = match &index.rebalance_enable {
            Some(v) => (v.to_ascii_lowercase(), true),
            None => ("all".to_string(), false),
        };
        let setting = |v: &str| {
            if used_index {
                format!("index setting [index.routing.rebalance.enable={v}]")
            } else {
                format!("cluster setting [cluster.routing.rebalance.enable={v}]")
            }
        };
        let primary = copy.primary();
        m.add(
            y,
            match enable.as_str() {
                "none" => no("enable", format!("no rebalancing is allowed due to {}", setting("none"))),
                "primaries" if primary => yes("enable", "primary rebalancing is allowed"),
                "primaries" => no("enable", format!("replica rebalancing is forbidden due to {}", setting("primaries"))),
                "replicas" if primary => no("enable", format!("primary rebalancing is forbidden due to {}", setting("replicas"))),
                "replicas" => yes("enable", "replica rebalancing is allowed"),
                _ => yes("enable", "all rebalancing is allowed"),
            },
        );
        // SnapshotInProgressAllocationDecider: a started primary; no
        // snapshot runs
        m.add(
            y,
            if primary {
                yes("snapshot_in_progress", "no snapshots are currently running")
            } else {
                yes("snapshot_in_progress", "the shard is not being snapshotted")
            },
        );
        m
    }

    /// DiskThresholdDecider.sizeOfUnaccountedShards(node, false, path): the
    /// reserved space on the path, and the expected size of the copies
    /// initializing on the node it does not account for
    fn unaccounted(&self, node: &DataNode, path: &str) -> i64 {
        let reserved = self.info.reserved(&node.id, path);
        let mut total = reserved.map_or(0, |r| r.0);
        for (index, shard, copy) in self.copies_on(&node.id) {
            let Some(copy) = copy.filter(|c| !c.started) else { continue };
            let shard_id = format!("[{}][{shard}]", index.name);
            if reserved.is_some_and(|r| r.1.contains(&shard_id)) {
                continue;
            }
            let actual = self.info.shard_paths.get(&node_and_shard(&node.id, &shard_id));
            if actual.is_none_or(|p| p == path) {
                // ExpectedShardSizeEstimator: a peer recovery's replica size
                let estimate = self.info.replica_size(&index.name, shard).unwrap_or(0);
                total += copy.expected_shard_size.max(estimate);
            }
        }
        total
    }

    /// DiskThresholdDecider.canAllocate on this node
    pub(crate) fn disk_can_allocate(&self, copy: &Copy) -> Option<Single> {
        self.disk_can_allocate_on(copy, self.local_node())
    }

    /// DiskThresholdDecider.canAllocate
    fn disk_can_allocate_on(&self, copy: &Copy, target: &DataNode) -> Option<Single> {
        const NAME: &str = "disk_threshold";
        // earlyTerminate: the decider is enabled; usages may be unknown
        let Some(usage) = self.info.usage_of(target, true) else {
            return yes(NAME, "disk usages are unavailable");
        };
        let unaccounted = self.unaccounted(target, &usage.path);
        let total = usage.total;
        let free = usage.free - unaccounted;
        let free_pct = if total == 0 { 100.0 } else { 100.0 * free as f64 / total as f64 };
        let used = format_1_decimals(100.0 - free_pct, "%");
        if free < 0 {
            return no(
                NAME,
                format!(
                    "the node has fewer free bytes remaining than the total size of all incoming shards: free space [{}B], \
                     relocating shards [{unaccounted}B]",
                    free + unaccounted
                ),
            );
        }
        let (low, high) = (&self.watermarks.low, &self.watermarks.high);
        // skipLowThresholdChecks: an inactive primary of an empty store
        let new_primary = copy.primary_info.is_some_and(|p| !p.existing_store);
        if free < low.free_bytes_threshold(total) && new_primary {
            if free > high.free_bytes_threshold(total) {
                return yes(
                    NAME,
                    "the node is above the low watermark, but less than the high watermark, and this primary shard has never \
                     been allocated before",
                );
            }
            return no(
                NAME,
                format!(
                    "the node is above the high watermark cluster setting [{}], having less than the minimum required [{}] free \
                     space, actual free: [{}], actual used: [{used}]",
                    high.describe(total),
                    bytes(high.free_bytes_threshold(total)),
                    bytes(free)
                ),
            );
        }
        if free < low.free_bytes_threshold(total) {
            // a replica, or a primary that existed, never skips the low
            // watermark
            return no(
                NAME,
                format!(
                    "the node is above the low watermark cluster setting [{}], having less than the minimum required [{}] \
                     free space, actual free: [{}], actual used: [{used}]",
                    low.describe(total),
                    bytes(low.free_bytes_threshold(total)),
                    bytes(free)
                ),
            );
        }
        // ExpectedShardSizeEstimator: the copy's own size, a replica's
        // else its primary's
        let own = if copy.primary() {
            self.info.primary_size(&copy.index.name, copy.shard)
        } else {
            self.info.replica_size(&copy.index.name, copy.shard).or_else(|| self.info.primary_size(&copy.index.name, copy.shard))
        };
        let shard_size = own.unwrap_or(0);
        let free_after = free - shard_size;
        if free_after < high.free_bytes_threshold(total) {
            return no(
                NAME,
                format!(
                    "allocating the shard to this node will bring the node above the high watermark cluster setting [{}] \
                     and cause it to have less than the minimum required [{}] of free space (free: [{}], used: [{used}], \
                     estimated shard size: [{}])",
                    high.describe(total),
                    bytes(high.free_bytes_threshold(total)),
                    bytes(free),
                    bytes(shard_size)
                ),
            );
        }
        yes(
            NAME,
            format!(
                "enough disk for shard on node, free: [{}], used: [{used}], shard size: [{}], free after allocating shard: [{}]",
                bytes(free),
                bytes(shard_size),
                bytes(free_after)
            ),
        )
    }

    /// DiskThresholdDecider.canRemain for a started copy on its node
    fn disk_can_remain(&self, copy: &Copy, node: &DataNode) -> Option<Single> {
        const NAME: &str = "disk_threshold";
        let Some(usage) = self.info.usage_of(node, false) else {
            return yes(NAME, "disk usages are unavailable");
        };
        let path = self.info.shard_paths.get(&node_and_shard(&node.id, &copy.shard_id()));
        if path != Some(&usage.path) {
            return yes(NAME, "this shard is not allocated on the most utilized disk and can remain");
        }
        // subtractLeavingShards: nothing relocates away here
        let unaccounted = self.unaccounted(node, &usage.path);
        let total = usage.total;
        let free = usage.free - unaccounted;
        let free_pct = if total == 0 { 100.0 } else { 100.0 * free as f64 / total as f64 };
        if free < 0 {
            return no(
                NAME,
                format!(
                    "the shard cannot remain on this node because the node has fewer free bytes remaining than the total size \
                     of all incoming shards: free space [{}], relocating shards [{unaccounted}]",
                    free + unaccounted
                ),
            );
        }
        let high = &self.watermarks.high;
        if free < high.free_bytes_threshold(total) {
            return no(
                NAME,
                format!(
                    "the shard cannot remain on this node because it is above the high watermark cluster setting [{}] and \
                     there is less than the required [{}] free space on node, actual free: [{}], actual used: [{}]",
                    high.describe(total),
                    bytes(high.free_bytes_threshold(total)),
                    bytes(free),
                    format_1_decimals(100.0 - free_pct, "%")
                ),
            );
        }
        yes(NAME, format!("there is enough disk on this node for the shard to remain, free: [{}]", bytes(free)))
    }

    // ---- the balancer

    /// BalancedShardsAllocator.Balancer over the routing nodes
    fn balancer(&self) -> Balancer {
        let ids: Vec<String> = self.nodes.iter().map(|n| n.id.clone()).collect();
        let mut shards = Vec::new();
        for n in &self.nodes {
            for (index, shard, replica) in self.copies_on(&n.id) {
                let primary = replica.is_none();
                // getShardDiskUsageInBytes: ClusterInfo.getShardSize(shard, 0)
                let size = if primary { self.info.primary_size(&index.name, shard) } else { self.info.replica_size(&index.name, shard) };
                shards.push((n.id.clone(), ModelShard { index: index.name.clone(), shard, primary, disk_usage: size.unwrap_or(0) }));
            }
        }
        let indices = self
            .indices
            .iter()
            .map(|i| {
                let n = i.primaries.len() as u32;
                ModelIndexMetadata {
                    name: i.name.clone(),
                    number_of_shards: n,
                    number_of_replicas: i.replicas,
                    primary_sizes: (0..n).map(|s| self.info.primary_size(&i.name, s)).collect(),
                    replica_sizes: (0..n).map(|s| self.info.replica_size(&i.name, s)).collect(),
                }
            })
            .collect();
        Balancer::new(&ids, &shards, indices)
    }

    // ---- the explanations

    /// AllocationService.explainShardAllocation for an unassigned copy.
    ///
    /// ReplicaShardAllocator is not responsible for a replica unassigned
    /// since its index was created (there is no copy to find): it is
    /// BalancedShardsAllocator.decideAllocateUnassigned that explains
    /// those, and an unassigned primary of an empty store, and it ranks the
    /// nodes by their weights. Any other replica gets
    /// canBeAllocatedToAtLeastOneNode's early NO when no node may take it
    /// (no store fetch begins), its nodes unranked.
    fn explain_unassigned(&self, copy: &Copy) -> Result<ShardDecision<'_>, EsException> {
        let reason = copy.unassigned.map(|u| u.reason).or(copy.primary_info.map(|p| p.reason));
        let balanced = copy.primary() || reason == Some("INDEX_CREATED");
        let mut decisions: Vec<(&DataNode, Multi)> = self.nodes.iter().map(|n| (n, self.can_allocate_on(copy, n))).collect();
        let best = decisions.iter().map(|(_, d)| d.ty()).max_by_key(|t| t.node_ordinal()).unwrap_or(Type::No);
        let made = if best.node_ordinal() > Type::No.node_ordinal() { best } else { Type::No };
        if made.assignment_allowed() {
            // a copy the deciders allow is allocated by the reroute that
            // follows any change
            return Err(EsException::internal(format!("unassigned shard {} could be allocated", copy.shard_id())));
        }
        let (can_allocate, explanation) = match made {
            // AllocationStatus.DECIDERS_THROTTLED
            Type::Throttle => (AllocationDecision::Throttled, ALLOCATION_THROTTLED),
            // AllocationStatus.DECIDERS_NO, no store to reuse
            _ => (AllocationDecision::No, ALLOCATION_ALL_NODES_FORBIDDEN),
        };
        let nodes = if balanced {
            // decideAllocateUnassigned: the nodes sorted by their weights
            // (a stable sort of the node map's order), ranked from 1
            let balancer = self.balancer();
            let weight = |id: &str| {
                let m = balancer.nodes.iter().find(|m| m.id == id).expect("a model node");
                let w = balancer.weight(m, &copy.index.name);
                if crate::balancer::weight_is_invalid(w) { f32::MAX } else { w }
            };
            decisions.sort_by(|a, b| weight(&a.0.id).partial_cmp(&weight(&b.0.id)).unwrap_or(std::cmp::Ordering::Equal));
            decisions.into_iter().enumerate().map(|(i, (n, d))| (n, AllocationDecision::from_type(d.ty()), i as i64 + 1, d)).collect()
        } else {
            decisions.into_iter().map(|(n, d)| (n, AllocationDecision::from_type(d.ty()), 0, d)).collect()
        };
        Ok(ShardDecision::Allocate { can_allocate, explanation, nodes })
    }

    /// BalancedShardsAllocator.explainShardAllocation for a started copy:
    /// decideMove, then (it may remain) explainRebalanceDecision.
    fn explain_started(&self, copy: &Copy, current: &DataNode) -> ShardDecision<'_> {
        let can_remain = self.can_remain(copy, current);
        let remain = can_remain.ty();
        let balancer = self.balancer();
        let (sorted, valid) = balancer.sorted(&copy.index.name);
        if remain == Type::No || remain == Type::NotPreferred {
            // decideMove: every other node in the sorter's order
            let mut best = Type::No;
            let mut nodes = Vec::new();
            let mut target = None;
            for (rank, (i, _)) in sorted.iter().filter(|(i, _)| balancer.nodes[*i].id != current.id).enumerate() {
                let Some(node) = self.node(&balancer.nodes[*i].id) else { continue };
                let d = self.can_allocate_on(copy, node);
                let ty = d.ty();
                if ty.node_ordinal() > best.node_ordinal() {
                    best = ty;
                    target = match ty {
                        Type::Yes => Some(node),
                        Type::NotPreferred if remain != Type::NotPreferred => Some(node),
                        Type::NotPreferred | Type::Throttle => None,
                        Type::No => target,
                    };
                }
                nodes.push((node, AllocationDecision::from_type(ty), rank as i64 + 1, d));
            }
            let can_move = AllocationDecision::from_type(best);
            return ShardDecision::Move { can_remain, can_move, target, nodes };
        }
        // explainRebalanceDecision
        let can_rebalance = self.can_rebalance(copy);
        let current_weight = balancer.weight(
            balancer.nodes.iter().find(|m| m.id == current.id).expect("the current node is a model node"),
            &copy.index.name,
        );
        let threshold = balancer.min_weight_delta(&copy.index.name) * crate::balancer::THRESHOLD;
        let mut best = Type::No;
        let mut target = None;
        let mut better = Vec::new();
        let mut same = Vec::new();
        let mut worse = Vec::new();
        for (i, node_weight) in sorted.iter().take(valid) {
            let model = &balancer.nodes[*i];
            if model.id == current.id {
                continue;
            }
            let Some(node) = self.node(&model.id) else { continue };
            let d = self.can_allocate_on(copy, node);
            let ty = d.ty();
            let better_weight = *node_weight <= current_weight;
            let mut conditions_met = false;
            if better_weight {
                let delta = (current_weight - node_weight).abs();
                let above_threshold = !crate::balancer::less_than(delta, threshold);
                let better_with_shard = node_weight + threshold < current_weight;
                conditions_met = above_threshold && better_with_shard;
                if conditions_met && ty.node_ordinal() > best.node_ordinal() {
                    best = ty;
                    if ty.node_ordinal() > Type::NotPreferred.node_ordinal() {
                        target = Some(node);
                    }
                }
            }
            if conditions_met {
                better.push((node, d));
            } else if better_weight {
                same.push((node, d));
            } else {
                worse.push((node, d));
            }
        }
        let mut ranking = 0i64;
        let mut nodes = Vec::new();
        for (n, d) in better {
            ranking += 1;
            nodes.push((n, AllocationDecision::from_type(d.ty()), ranking, d));
        }
        ranking += 1;
        let current_ranking = ranking;
        let worse_or_no = |d: &Multi| if d.ty() == Type::No { AllocationDecision::No } else { AllocationDecision::WorseBalance };
        for (n, d) in same {
            nodes.push((n, worse_or_no(&d), current_ranking, d));
        }
        for (n, d) in worse {
            ranking += 1;
            nodes.push((n, worse_or_no(&d), ranking, d));
        }
        let (can_move, target) = if can_rebalance.ty() != Type::Yes {
            (AllocationDecision::from_type(can_rebalance.ty()), None)
        } else {
            (AllocationDecision::from_type(best), target)
        };
        ShardDecision::Rebalance { can_remain, can_rebalance, can_move, target, current_ranking, nodes }
    }
}

/// IndexVersion of an id, as the release it ships in
fn index_release(id: i32) -> String {
    crate::index_versions::to_release_version(id)
}

/// ShardsLimitAllocationDecider with both limits disabled (their
/// defaults)
pub(crate) fn shards_limit() -> Option<Single> {
    yes(
        "shards_limit",
        format!("total shard limits are disabled: [index: {TOTAL_SHARDS_PER_NODE}, cluster: {TOTAL_SHARDS_PER_NODE}] <= 0"),
    )
}

/// AwarenessAllocationDecider.underCapacity: no awareness attribute can
/// be set here (checked before the index's auto-expansion)
pub(crate) fn awareness() -> Option<Single> {
    yes(
        "awareness",
        "allocation awareness is not enabled, set cluster setting [cluster.routing.allocation.awareness.attributes] to enable it",
    )
}

fn node_and_shard(node_id: &str, shard_id: &str) -> String {
    format!("NodeAndShard[nodeId={node_id}, shardId={shard_id}]")
}

/// A node's decision: its decision, its weight ranking (0: unranked) and
/// the deciders' decisions
type NodeDecision<'a> = (&'a DataNode, AllocationDecision, i64, Multi);

/// ShardAllocationDecision, the part taken
enum ShardDecision<'a> {
    /// AllocateUnassignedDecision
    Allocate { can_allocate: AllocationDecision, explanation: &'static str, nodes: Vec<NodeDecision<'a>> },
    /// MoveDecision.move: may not remain
    Move { can_remain: Multi, can_move: AllocationDecision, target: Option<&'a DataNode>, nodes: Vec<NodeDecision<'a>> },
    /// MoveDecision.rebalance
    Rebalance {
        can_remain: Multi,
        can_rebalance: Multi,
        can_move: AllocationDecision,
        target: Option<&'a DataNode>,
        current_ranking: i64,
        nodes: Vec<NodeDecision<'a>>,
    },
}

// ------------------------------------------------------------ the action

/// The allocation decisions of the reroute API and the desired balance
/// weigh this node alone: with data nodes that joined it, they are refused.
pub(crate) fn refuse_other_data_nodes(node: &crate::action::Node) -> Result<(), EsException> {
    if let Some((data, _)) = crate::node_fanout::followers(node)
        .into_iter()
        .find(|(n, _)| n.roles.iter().any(|r| crate::cat_allocation::is_data_role(r)))
    {
        return Err(EsException::not_supported(format!(
            "the allocation decisions of a cluster with data node [{}] besides this one are not supported yet",
            data.name
        )));
    }
    Ok(())
}

/// The routing table's indices, in RoutingTable's iteration order (a
/// HashMap of the index names), their filters weighed on each data node.
pub(crate) fn routing_indices(svc: &IndicesService, nodes: &[DataNode]) -> Result<Vec<IndexRouting>, EsException> {
    if let Some(name) = svc.foreign().keys().next() {
        return Err(EsException::not_supported(format!(
            "explaining the allocation with index [{name}], served read-only from its directory, is not supported yet"
        )));
    }
    let mut out = Vec::new();
    for index in svc.all() {
        let md = index.metadata();
        let primaries = index.primary_allocation_ids();
        out.push(IndexRouting {
            name: index.name().to_string(),
            uuid: index.uuid().to_string(),
            replicas: index.number_of_replicas(),
            primaries,
            unassigned: (0..index.number_of_shards()).map(|s| index.unassigned_replicas_of(s)).collect(),
            copies: index.replica_copies(),
            unassigned_primaries: index.unassigned_primaries(),
            allocation_enable: index
                .setting_text(es_index::settings::INDEX_ROUTING_ALLOCATION_ENABLE)
                .and_then(|t| es_index::cluster_settings::parse_allocation(&t).ok()),
            rebalance_enable: index.setting_text(es_index::settings::INDEX_ROUTING_REBALANCE_ENABLE),
            shards_per_node: index
                .setting_text("index.routing.allocation.total_shards_per_node")
                .and_then(|t| t.parse().ok())
                .unwrap_or(TOTAL_SHARDS_PER_NODE),
            filter_refusal: svc.allocation_filter_refusal(&md.settings),
            filter_refusals: nodes
                .iter()
                .map(|n| (n.id.clone(), es_index::allocation_filters::index_filter_refusal(&md.settings, &n.view)))
                .collect(),
        });
    }
    let hashes: Vec<i32> =
        out.iter().map(|i| core_codec_lucene::java_hash::string_hash_code(&i.name)).collect();
    let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
    let mut slots: Vec<Option<IndexRouting>> = out.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

/// InternalClusterInfoService: this node's file system and its shards'
/// store statistics.
pub(crate) fn cluster_info(svc: &IndicesService, local: &LocalNode) -> Result<ClusterInfo, EsException> {
    // the node's one data path as Environment holds it (absolute and
    // normalized): FsInfo's path and every shard's ShardPath root
    let path = std::path::absolute(svc.data_path()).unwrap_or_else(|_| svc.data_path().to_path_buf());
    let data_path = path.display().to_string();
    let mut info = ClusterInfo {
        usages: BTreeMap::new(),
        shard_sizes: BTreeMap::new(),
        data_set_sizes: BTreeMap::new(),
        shard_paths: BTreeMap::new(),
        reserved: BTreeMap::new(),
    };
    if let Some(fs) = crate::fs_probe::fs_info(&path).filter(|fs| fs.total >= 0) {
        let usage = DiskUsage { path: data_path.clone(), total: fs.total, free: fs.available };
        info.usages.insert(local.id.clone(), (local.name.clone(), usage.clone(), usage));
    }
    let flags = CommonStatsFlags::from_flags(&[Flag::Store]);
    for index in svc.all() {
        for (shard, stats) in index.shard_stats(&flags)? {
            add_shard(&mut info, &local.id, &index.name(), shard, true, &data_path, &stats.common_stats.store);
        }
    }
    Ok(info)
}

/// InternalClusterInfoService.buildShardLevelInfo for one shard copy
fn add_shard(
    info: &mut ClusterInfo,
    node_id: &str,
    index: &str,
    shard: u32,
    primary: bool,
    data_path: &str,
    store: &Option<es_index::stats::StoreStats>,
) {
    let shard_id = format!("[{index}][{shard}]");
    info.shard_paths.insert(node_and_shard(node_id, &shard_id), data_path.to_string());
    let Some(store) = store else { return };
    info.shard_sizes.insert(format!("{shard_id}[{}]", if primary { "p" } else { "r" }), store.size_in_bytes);
    // the largest data set size of the shard's copies
    let data_set = info.data_set_sizes.entry(shard_id.clone()).or_insert(store.total_data_set_size_in_bytes);
    *data_set = (*data_set).max(store.total_data_set_size_in_bytes);
    if store.reserved_size_in_bytes != es_index::stats::StoreStats::UNKNOWN_RESERVED_BYTES {
        let entry = info.reserved.entry((node_id.to_string(), data_path.to_string())).or_insert((0, Vec::new()));
        entry.0 += store.reserved_size_in_bytes;
        entry.1.push(shard_id);
    }
}

/// InternalClusterInfoService over the data nodes that joined this one:
/// their file systems (nodes stats `fs`) and their shard copies' store
/// statistics (indices stats `store`).
fn add_followers(node: &Node, svc: &IndicesService, info: &mut ClusterInfo, nodes: &[DataNode]) -> Result<(), EsException> {
    let followers: Vec<_> =
        crate::node_fanout::followers(node).into_iter().filter(|(n, _)| nodes.iter().any(|d| d.id == n.id)).collect();
    if followers.is_empty() {
        return Ok(());
    }
    let request = es_transport::node_stats::NodeStatsRequest {
        flags: CommonStatsFlags::from_flags(&[]),
        metrics: vec!["fs"],
        include_shards_stats: false,
    };
    let mut out = es_codec::stream::StreamOut::new();
    request.write(&mut out);
    let body = out.into_bytes();
    let replies = crate::node_fanout::send_to_nodes(
        &followers,
        es_transport::node_stats::NODE_ACTION_NAME,
        &body,
        crate::node_fanout::timeout_of(None),
    );
    for ((n, connection), reply) in followers.iter().zip(replies) {
        // a node that failed reports no usage
        let Ok(bytes) = reply else { continue };
        let answer = es_transport::node_stats_answer::NodeStatsAnswer::read(&bytes, connection.version())
            .map_err(|e| crate::node_fanout::unreadable(&n.id, "node statistics", e))?;
        let Some(fs) = answer.fs else { continue };
        // DiskUsage.findLeastAvailablePath, findMostAvailable
        let mut least: Option<&es_transport::node_stats::FsPath> = None;
        let mut most: Option<&es_transport::node_stats::FsPath> = None;
        for p in &fs.paths {
            if least.is_none_or(|l| l.available > p.available) {
                least = Some(p);
            }
            if most.is_none_or(|m| m.available < p.available) {
                most = Some(p);
            }
        }
        let usage = |p: &es_transport::node_stats::FsPath| {
            (p.total >= 0).then(|| DiskUsage { path: p.path.clone().unwrap_or_default(), total: p.total, free: p.available })
        };
        if let (Some(l), Some(m)) = (least.and_then(usage), most.and_then(usage)) {
            info.usages.insert(n.id.clone(), (n.name.clone(), l, m));
        }
    }
    let names: Vec<String> = svc.all().iter().map(|i| i.name().to_string()).collect();
    let (remote, _) = crate::indices_stats::remote_shard_stats(
        node,
        &names,
        &names,
        crate::indices_options::IndicesOptions::LENIENT_EXPAND_OPEN_CLOSED_HIDDEN,
        &CommonStatsFlags::from_flags(&[Flag::Store]),
    )?;
    for (uuid, shard, stats) in remote {
        let Some(index) = svc.all().into_iter().find(|i| i.uuid() == uuid) else { continue };
        let Some(node_id) = stats.shard_routing.current_node_id.clone() else { continue };
        add_shard(info, &node_id, index.name(), shard, stats.shard_routing.primary, &stats.data_path, &stats.common_stats.store);
    }
    Ok(())
}

/// TransportClusterAllocationExplainAction.findShardToExplain
fn find_shard<'a>(r: &ExplainRequest, a: &'a Routing, node: &Node) -> Result<Copy<'a>, EsException> {
    if r.use_any_unassigned_shard() {
        // the first unassigned primary, else the first unassigned replica
        for index in &a.indices {
            for shard in 0..index.primaries.len() as u32 {
                if let Some(p) = index.unassigned_primary(shard) {
                    if p.existing_store {
                        return Err(existing_store_refusal(index, shard));
                    }
                    return Ok(Copy { index, shard, unassigned: None, primary_info: Some(p), assigned: None });
                }
            }
        }
        for index in &a.indices {
            for shard in 0..index.primaries.len() as u32 {
                if let Some(u) = index.unassigned[shard as usize].first() {
                    return Ok(Copy { index, shard, unassigned: Some(u), primary_info: None, assigned: None });
                }
            }
        }
        return Err(EsException::illegal_argument(format!(
            "There are no unassigned shards in this cluster. Specify an assigned shard in the request body to explain its \
             allocation. See {ALLOCATION_EXPLAIN_API_DOCS} for more information."
        )));
    }
    let name = r.index.as_deref().unwrap_or_default();
    let shard = r.shard.unwrap_or_default();
    // RoutingTable.shardRoutingTable(index, shard)
    let Some(index) = a.indices.iter().find(|i| i.name == name) else {
        return Err(EsException::new("index_not_found_exception", format!("no such index [{name}]"), 404)
            .with_index(name, "_na_"));
    };
    // IndexRoutingTable.shard: a negative id indexes its shard array
    // out of bounds (an unhandled exception, answered with a 500)
    if shard < 0 {
        return Err(EsException::new(
            "array_index_out_of_bounds_exception",
            format!("Index {shard} out of bounds for length {}", index.primaries.len()),
            500,
        ));
    }
    if shard as usize >= index.primaries.len() {
        return Err(EsException::new("shard_not_found_exception", "no such shard", 404)
            .with_index(&index.name, &index.uuid)
            .with_meta("shard", &shard.to_string()));
    }
    let shard = shard as u32;
    // DiscoveryNodes.resolveNode: the node selector must select one node
    let followers: Vec<DiscoveryNode> = crate::node_fanout::followers(node).into_iter().map(|(n, _)| n).collect();
    let resolve = |current: &str| -> Result<String, EsException> {
        let (local, others) = crate::nodes_info::resolve_cluster_nodes(&node.local, &followers, &[current.to_string()])?;
        let mut ids: Vec<&str> = Vec::new();
        if local {
            ids.push(&node.local.id);
        }
        ids.extend(followers.iter().zip(others).filter(|(_, s)| *s).map(|(n, _)| n.id.as_str()));
        match ids.as_slice() {
            [id] => Ok(id.to_string()),
            [] => Err(EsException::illegal_argument(format!("failed to resolve [{current}], no matching nodes"))),
            _ => Err(EsException::illegal_argument(format!(
                "resolved [{current}] into [{}] nodes, where expected to be resolved to a single node",
                ids.len()
            ))),
        }
    };
    if r.primary == Some(true) {
        let primary_info = index.unassigned_primary(shard);
        if let Some(p) = primary_info {
            if p.existing_store {
                return Err(existing_store_refusal(index, shard));
            }
        }
        if let Some(current) = &r.current_node {
            let id = resolve(current)?;
            // the primary is assigned to a node other than the one named
            if primary_info.is_some() || id != node.local.id {
                return Err(EsException::illegal_argument(format!(
                    "unable to find primary shard assigned to node [{current}]"
                )));
            }
        }
        return Ok(Copy { index, shard, unassigned: None, primary_info, assigned: None });
    }
    let copies: &[ReplicaCopy] = index.copies.get(shard as usize).map(Vec::as_slice).unwrap_or_default();
    let copy_of = |c: &'a ReplicaCopy| Copy {
        index,
        shard,
        unassigned: c.unassigned(),
        primary_info: None,
        assigned: c.assigned(),
    };
    if let Some(current) = &r.current_node {
        // the replica copy assigned to the node named
        let id = resolve(current)?;
        return match copies.iter().find(|c| c.assigned().is_some_and(|a| a.node_id == id)) {
            Some(c) => Ok(copy_of(c)),
            None => Err(EsException::illegal_argument(format!("unable to find a replica shard assigned to node [{current}]"))),
        };
    }
    // the first unassigned replica copy, else the first one
    match copies.iter().find(|c| c.unassigned().is_some()).or(copies.first()) {
        Some(c) => Ok(copy_of(c)),
        None => Err(EsException::illegal_argument(format!(
            "unable to find any shards to explain [{}] in the routing table",
            request_string(r)
        ))),
    }
}

/// An unassigned primary with a store here is decided by the gateway
/// allocator (PrimaryShardAllocator), whose explanation is not ported.
fn existing_store_refusal(index: &IndexRouting, shard: u32) -> EsException {
    EsException::not_supported(format!(
        "explaining the allocation of unassigned primary [{}][{shard}], which has a store on this node, is not supported yet",
        index.name
    ))
}

/// UnassignedInfo.toString of an unassigned primary (its failed and last
/// node: this one)
fn unassigned_info_string(p: &UnassignedPrimary, node_id: &str) -> String {
    let mut s = format!("[reason={}], at[{}]", p.reason, crate::aggs::format_date_millis(p.at_millis));
    if p.failed_attempts > 0 {
        s.push_str(&format!(", failed_attempts[{}], failed_nodes[[{node_id}]]", p.failed_attempts));
    }
    s.push_str(", delayed=false");
    if p.failed_attempts > 0 {
        s.push_str(&format!(", last_node[{node_id}]"));
    }
    if let Some(details) = &p.details {
        s.push_str(&format!(", details[{details}]"));
    }
    s.push_str(&format!(", allocation_status[{}]", p.allocation_status));
    format!("unassigned_info[{s}]")
}

/// ClusterAllocationExplainRequest.toString
fn request_string(r: &ExplainRequest) -> String {
    let mut s = String::from("ClusterAllocationExplainRequest[");
    if r.use_any_unassigned_shard() {
        s.push_str("useAnyUnassignedShard=true");
    } else {
        let opt = |v: Option<String>| v.unwrap_or_else(|| "null".to_string());
        s.push_str(&format!(
            "index={},shard={},primary?={}",
            opt(r.index.clone()),
            opt(r.shard.map(|n| n.to_string())),
            opt(r.primary.map(|b| b.to_string()))
        ));
        if let Some(c) = &r.current_node {
            s.push_str(&format!(",current_node={c}"));
        }
    }
    s.push_str(&format!(",include_yes_decisions?={}", r.include_yes_decisions));
    s.push_str(&format!(",include_disk_info?={}", r.include_disk_info));
    s
}

/// AbstractAllocationDecision.discoveryNodeToXContent
fn node_xcontent(b: &mut XContentBuilder, node: &DataNode, outer_object_written: bool) {
    b.field_str(if outer_object_written { "id" } else { "node_id" }, &node.id);
    b.field_str(if outer_object_written { "name" } else { "node_name" }, &node.name);
    b.field_str("transport_address", &node.transport_address);
    if !node.attributes.is_empty() {
        b.start_object(Some(if outer_object_written { "attributes" } else { "node_attributes" }));
        for (k, v) in &node.attributes {
            b.field_str(k, v);
        }
        b.end_object();
    }
    b.start_array("roles");
    let mut roles = node.roles.clone();
    roles.sort_unstable();
    for role in roles {
        b.value_str(&role);
    }
    b.end_array();
}

/// ClusterInfo.toXContentChunked
pub(crate) fn cluster_info_xcontent(b: &mut XContentBuilder, info: &ClusterInfo) {
    b.start_object(Some("cluster_info"));
    b.start_object(Some("nodes"));
    for (id, (name, least, most)) in &info.usages {
        b.start_object(Some(id));
        b.field_str("node_name", name);
        b.start_object(Some("least_available"));
        least.to_short_xcontent(b);
        b.end_object();
        b.start_object(Some("most_available"));
        most.to_short_xcontent(b);
        b.end_object();
        b.end_object();
    }
    b.end_object();
    b.start_object(Some("shard_sizes"));
    for (k, v) in &info.shard_sizes {
        b.human_readable_bytes(&format!("{k}_bytes"), k, *v);
    }
    b.end_object();
    b.start_object(Some("shard_data_set_sizes"));
    for (k, v) in &info.data_set_sizes {
        b.human_readable_bytes(&format!("{k}_bytes"), k, *v);
    }
    b.end_object();
    b.start_object(Some("shard_paths"));
    for (k, v) in &info.shard_paths {
        b.field_str(k, v);
    }
    b.end_object();
    b.start_array("reserved_sizes");
    for ((node_id, path), (total, shards)) in &info.reserved {
        b.start_object(None);
        b.field_str("node_id", node_id);
        b.field_str("path", path);
        b.field_i64("total", *total);
        b.start_array("shards");
        for s in shards {
            b.value_str(s);
        }
        b.end_array();
        b.end_object();
    }
    b.end_array();
    b.end_object();
}

/// NodeAllocationResult.toXContent of each node decision
fn node_decisions_xcontent(b: &mut XContentBuilder, nodes: &[NodeDecision]) {
    if nodes.is_empty() {
        return;
    }
    b.start_array("node_allocation_decisions");
    for (node, decision, weight_ranking, deciders) in nodes {
        b.start_object(None);
        node_xcontent(b, node, false);
        b.field_str("node_decision", decision.name());
        if *weight_ranking > 0 {
            b.field_i64("weight_ranking", *weight_ranking);
        }
        if !deciders.0.is_empty() {
            b.start_array("deciders");
            deciders.to_xcontent(b);
            b.end_array();
        }
        b.end_object();
    }
    b.end_array();
}

/// GET|POST /_cluster/allocation/explain
pub fn allocation_explain(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = read_request(req)?;
    req.finish_prepare()?;
    let errors = r.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let svc = node.indices_service()?;
    let local = &node.local;
    let nodes = data_nodes(node);
    if !nodes.iter().any(|n| n.id == local.id) {
        return Err(EsException::not_supported("explaining the allocation on a node that is not a data node is not supported yet"));
    }
    let mut info = cluster_info(svc, local)?;
    add_followers(node, svc, &mut info, &nodes)?;
    let a = Routing {
        local,
        indices: routing_indices(svc, &nodes)?,
        nodes,
        enable: svc.cluster_settings().allocation_enable(),
        limits: Limits::of(&svc.cluster_settings()),
        watermarks: node.settings.disk_watermarks,
        info,
        include_yes: r.include_yes_decisions,
        ignore_disable: false,
    };
    let copy = find_shard(&r, &a, node)?;
    // the copy's node, if it is assigned to one
    let current = match copy.assigned {
        Some(c) => Some(a.node(&c.node_id).ok_or_else(|| {
            EsException::not_supported(format!("explaining a copy on node [{}], not a data node, is not supported yet", c.node_id))
        })?),
        None => copy.started().then(|| a.local_node()),
    };
    let initializing = copy.assigned.is_some_and(|c| !c.started);
    let decision = if initializing {
        // ShardAllocationDecision.NOT_TAKEN
        None
    } else if let Some(current) = current {
        Some(a.explain_started(&copy, current))
    } else {
        Some(a.explain_unassigned(&copy)?)
    };

    // ClusterAllocationExplanation.toXContentChunked
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    if r.use_any_unassigned_shard() {
        b.field_str("note", &no_shard_specified_message());
    }
    b.field_str("index", &copy.index.name);
    b.field_i64("shard", copy.shard as i64);
    b.field_bool("primary", copy.primary());
    let state = if copy.started() {
        "started"
    } else if initializing {
        "initializing"
    } else {
        "unassigned"
    };
    b.field_str("current_state", state);
    if let Some(p) = copy.primary_info {
        b.start_object(Some("unassigned_info"));
        b.field_str("reason", p.reason);
        b.field_str("at", &crate::aggs::format_date_millis(p.at_millis));
        if p.failed_attempts > 0 {
            b.field_i64("failed_allocation_attempts", p.failed_attempts as i64);
        }
        if let Some(details) = &p.details {
            b.field_str("details", details);
        }
        // AllocationDecision.fromAllocationStatus
        b.field_str("last_allocation_status", allocation_status_name(p.allocation_status));
        b.end_object();
    } else if let Some(u) = copy.unassigned.or_else(|| copy.assigned.and_then(|c| c.unassigned_info.as_ref().filter(|_| !c.started))) {
        b.start_object(Some("unassigned_info"));
        b.field_str("reason", u.reason);
        // UnassignedInfo.DATE_TIME_FORMATTER
        b.field_str("at", &crate::aggs::format_date_millis(u.at_millis));
        if u.failed_allocations > 0 {
            b.field_i64("failed_allocation_attempts", u.failed_allocations as i64);
        }
        if let Some(details) = crate::cluster_state::unassigned_details(u) {
            b.field_str("details", &details);
        }
        b.field_str("last_allocation_status", allocation_status_name(u.allocation_status));
        b.end_object();
    }
    if let Some(current) = current {
        b.start_object(Some("current_node"));
        node_xcontent(&mut b, current, true);
        if let Some(ShardDecision::Rebalance { current_ranking, .. }) = &decision {
            if *current_ranking > 0 {
                b.field_i64("weight_ranking", *current_ranking);
            }
        }
        b.end_object();
    }
    if r.include_disk_info {
        cluster_info_xcontent(&mut b, &a.info);
    }
    match &decision {
        None => {
            let name = current.map_or("", |n| n.name.as_str());
            b.field_str(
                "explanation",
                &format!("the shard is in the process of initializing on node [{name}], wait until initialization has completed"),
            );
        }
        Some(ShardDecision::Allocate { can_allocate, explanation, nodes }) => {
            b.field_str("can_allocate", can_allocate.name());
            b.field_str("allocate_explanation", explanation);
            node_decisions_xcontent(&mut b, nodes);
        }
        Some(ShardDecision::Move { can_remain, can_move, target, nodes }) => {
            if let Some(t) = target {
                b.start_object(Some("target_node"));
                node_xcontent(&mut b, t, true);
                b.end_object();
            }
            b.field_str("can_remain_on_current_node", "no");
            if !can_remain.0.is_empty() {
                b.start_array("can_remain_decisions");
                can_remain.to_xcontent(&mut b);
                b.end_array();
            }
            let not_preferred = can_remain.ty() == Type::NotPreferred;
            // cannotRemainAndCanMove: a node to move to
            let movable = target.is_some();
            b.field_str("can_move_to_other_node", if movable { can_move.name() } else { "no" });
            let explanation = match (can_move, not_preferred) {
                (AllocationDecision::Yes, false) => MOVE_YES,
                (AllocationDecision::Yes, true) => MOVE_NOT_PREFERRED_TO_YES,
                (AllocationDecision::NotPreferred, false) => MOVE_NOT_PREFERRED,
                (AllocationDecision::NotPreferred, true) => MOVE_NOT_PREFERRED_TO_NOT_PREFERRED,
                (AllocationDecision::Throttled, false) => MOVE_THROTTLED,
                (AllocationDecision::Throttled, true) => MOVE_NOT_PREFERRED_TO_THROTTLED,
                (_, false) => MOVE_NO,
                (_, true) => MOVE_NOT_PREFERRED_TO_NO,
            };
            b.field_str("move_explanation", explanation);
            node_decisions_xcontent(&mut b, nodes);
        }
        Some(ShardDecision::Rebalance { can_remain, can_rebalance, can_move, target, nodes, .. }) => {
            if let Some(t) = target {
                b.start_object(Some("target_node"));
                node_xcontent(&mut b, t, true);
                b.end_object();
            }
            b.field_str("can_remain_on_current_node", "yes");
            if !can_remain.0.is_empty() {
                b.start_array("can_remain_decisions");
                can_remain.to_xcontent(&mut b);
                b.end_array();
            }
            let cluster = AllocationDecision::from_type(can_rebalance.ty());
            b.field_str("can_rebalance_cluster", cluster.name());
            if cluster != AllocationDecision::Yes && !can_rebalance.0.is_empty() {
                b.start_array("can_rebalance_cluster_decisions");
                can_rebalance.to_xcontent(&mut b);
                b.end_array();
            }
            b.field_str("can_rebalance_to_other_node", can_move.name());
            // MoveDecision.getExplanation
            let any_yes = nodes.iter().any(|(_, d, _, _)| *d == AllocationDecision::Yes);
            let explanation = match can_rebalance.ty() {
                Type::No if any_yes => REBALANCE_CANNOT_REBALANCE_CAN_ALLOCATE,
                Type::No => REBALANCE_CANNOT_REBALANCE_CANNOT_ALLOCATE,
                Type::Throttle => REBALANCE_CLUSTER_THROTTLE,
                Type::NotPreferred => REBALANCE_NOT_PREFERRED,
                Type::Yes if target.is_some() && *can_move == AllocationDecision::Throttled => REBALANCE_NODE_THROTTLE,
                Type::Yes if target.is_some() => REBALANCE_YES,
                Type::Yes if *can_move == AllocationDecision::NotPreferred => REBALANCE_NOT_PREFERRED,
                Type::Yes => REBALANCE_ALREADY_BALANCED,
            };
            b.field_str("rebalance_explanation", explanation);
            node_decisions_xcontent(&mut b, nodes);
        }
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// AllocationDecision.fromAllocationStatus, its name
fn allocation_status_name(status: &str) -> &str {
    match status {
        "deciders_no" => "no",
        "deciders_throttled" => "throttled",
        "fetching_shard_data" => "awaiting_info",
        "delayed_allocation" => "allocation_delayed",
        "no_valid_shard_copy" => "no_valid_shard_copy",
        other => other,
    }
}

// ------------------------------------------------------------ the health report

/// The routing table as the health report's shards availability indicator
/// walks it: AllocationService.explainShardAllocation in DebugMode.ON for
/// the unassigned replica copies it diagnoses.
pub(crate) struct HealthRouting<'a>(Routing<'a>);

/// A node's decision as explainAllocationsAndDiagnoseDeciders reads it
pub(crate) struct HealthNodeResult {
    pub roles: Vec<String>,
    /// RoutingNode.numberOfOwningShards, and those of the index
    pub shards: i32,
    pub index_shards: i32,
    /// the deciders' (label, Decision.Type name)
    pub deciders: Vec<(&'static str, &'static str)>,
}

/// The node decisions of an allocate decision taken and NO, and the shard
/// limits the deciders read
pub(crate) struct HealthDecisions {
    pub nodes: Vec<HealthNodeResult>,
    /// cluster.routing.allocation.total_shards_per_node and the index's
    /// index.routing.allocation.total_shards_per_node
    pub cluster_shards_per_node: i32,
    pub index_shards_per_node: i32,
}

/// An index of the routing table, as the health report reads it.
pub(crate) struct HealthIndex<'a> {
    pub name: &'a str,
    /// the number of shards
    pub shards: u32,
    /// by shard, its replica copies in the routing table's order
    pub copies: &'a [Vec<ReplicaCopy>],
    /// by shard: the primary's UnassignedInfo when it has not started
    pub unassigned_primaries: &'a [Option<UnassignedPrimary>],
}

impl<'a> HealthRouting<'a> {
    pub(crate) fn new(node: &'a Node) -> Result<HealthRouting<'a>, EsException> {
        let svc = node.indices_service()?;
        let mut nodes = data_nodes(node);
        if !nodes.iter().any(|n| n.id == node.local.id) {
            nodes.push(local_data_node(node));
        }
        let mut info = cluster_info(svc, &node.local)?;
        add_followers(node, svc, &mut info, &nodes)?;
        Ok(HealthRouting(Routing {
            local: &node.local,
            indices: routing_indices(svc, &nodes)?,
            nodes,
            enable: svc.cluster_settings().allocation_enable(),
            limits: Limits::of(&svc.cluster_settings()),
            watermarks: node.settings.disk_watermarks,
            info,
            include_yes: true,
            ignore_disable: false,
        }))
    }

    /// The routing table's indices, in its iteration order.
    pub(crate) fn indices(&self) -> impl Iterator<Item = HealthIndex<'_>> {
        self.0.indices.iter().map(|i| HealthIndex {
            name: &i.name,
            shards: i.primaries.len() as u32,
            copies: &i.copies,
            unassigned_primaries: &i.unassigned_primaries,
        })
    }

    /// The allocate decision of a copy, when taken and NO
    fn no_decisions(&self, c: &Copy) -> Result<Option<HealthDecisions>, EsException> {
        let r = &self.0;
        Ok(match r.explain_unassigned(c)? {
            ShardDecision::Allocate { can_allocate: AllocationDecision::No, nodes, .. } => Some(HealthDecisions {
                nodes: nodes
                    .iter()
                    .map(|(n, _, _, m)| HealthNodeResult {
                        roles: n.roles.clone(),
                        shards: r.copies_on(&n.id).count() as i32,
                        index_shards: r.copies_on(&n.id).filter(|(i, _, _)| i.name == c.index.name).count() as i32,
                        deciders: m.0.iter().map(|d| (d.label, d.ty.name())).collect(),
                    })
                    .collect(),
                cluster_shards_per_node: r.limits.cluster_shards_per_node,
                index_shards_per_node: c.index.shards_per_node,
            }),
            _ => None,
        })
    }

    /// An unassigned primary (of the `index`-th index's `shard`) as
    /// explainAllocationsAndDiagnoseDeciders reads its allocate decision.
    pub(crate) fn primary_no_decisions(&self, index: usize, shard: u32) -> Result<Option<HealthDecisions>, EsException> {
        let index = &self.0.indices[index];
        let c = Copy { index, shard, unassigned: None, primary_info: index.unassigned_primary(shard), assigned: None };
        self.no_decisions(&c)
    }

    /// An unassigned replica copy (of the `index`-th index's `shard`, its
    /// `copy`-th unassigned one) as explainAllocationsAndDiagnoseDeciders reads its
    /// allocate decision: when the decision is taken and NO, every node
    /// decision's deciders as (label, Decision.Type name); else None.
    pub(crate) fn replica_no_decisions(
        &self,
        index: usize,
        shard: u32,
        copy: usize,
    ) -> Result<Option<HealthDecisions>, EsException> {
        let index = &self.0.indices[index];
        let c = Copy { index, shard, unassigned: Some(&index.unassigned[shard as usize][copy]), primary_info: None, assigned: None };
        self.no_decisions(&c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_takes_the_worst_decision() {
        let mut m = Multi::default();
        assert_eq!(m.ty(), Type::Yes);
        m.add(true, yes("a", "x"));
        m.add(true, Some(Single { ty: Type::NotPreferred, label: "b", explanation: String::new() }));
        assert_eq!(m.ty(), Type::NotPreferred);
        m.add(true, Some(Single { ty: Type::Throttle, label: "c", explanation: String::new() }));
        assert_eq!(m.ty(), Type::Throttle);
        m.add(true, no("d", "y"));
        assert_eq!(m.ty(), Type::No);
        // EXCLUDE_YES_DECISIONS
        let mut m = Multi::default();
        m.add(false, yes("a", "x"));
        assert!(m.0.is_empty());
    }

    #[test]
    fn request_validation_needs_all_three() {
        let r = ExplainRequest { index: Some("i".into()), ..ExplainRequest::default() };
        assert_eq!(r.validate(), vec!["shard must be specified", "primary must be specified"]);
        assert!(ExplainRequest::default().validate().is_empty());
        assert_eq!(
            request_string(&ExplainRequest { shard: Some(0), ..ExplainRequest::default() }),
            "ClusterAllocationExplainRequest[index=null,shard=0,primary?=null,include_yes_decisions?=false,include_disk_info?=false"
        );
    }
}
