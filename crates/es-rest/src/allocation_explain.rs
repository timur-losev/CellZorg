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
// The routing this node keeps is a single node's: every primary started
// here, every replica copy unassigned (IndicesService). The explanation
// follows the allocators and deciders over that routing:
//
// * an unassigned replica goes to the GatewayAllocator's
//   ReplicaShardAllocator, which is not responsible for a replica
//   unassigned since its index was created: the BalancedShardsAllocator
//   then decides, over every node ranked by weight (this one, ranked 1).
//   For any other replica, the allocator's pre-check asks every data node
//   (this one) whether the replica could go there; SameShardAllocationDecider
//   always answers NO here, since the primary is on the node, so the
//   allocator returns its early NO (in explain mode it fetches shard stores
//   only after fetching was initiated, which a NO pre-check never does);
// * a started primary goes to the BalancedShardsAllocator: canRemain on
//   its node, then (it may remain) the rebalance explanation, which has
//   no other node to weigh: no node decisions, the current node ranked 1.
//
// The deciders are the server's, in ClusterModule's order, as they decide
// on this node. Their settings are the defaults except where this node
// models a setting (cluster.routing.allocation.enable;
// index.routing.rebalance.enable; the disk watermarks, node settings
// here): no other allocation setting can be set
// here (DIVERGENCES D-0036, D-0004). The default distribution adds the
// x-pack deciders (data tiers and others) this repository may not port:
// their decisions are not listed (DIVERGENCES D-0058).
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
use es_index::indices::{IndicesService, ReplicaCopy, UnassignedPrimary, UnassignedReplica};
use es_index::stats::{CommonStatsFlags, Flag, XContentBuilder};

use crate::action::Node;
use crate::admin::body_parse_error;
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
    /// no decider throttles on this node (nothing recovers or relocates)
    #[allow(dead_code)]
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
        }
    }
}

// ------------------------------------------------------------ routing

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
    /// why the index's allocation filters refuse this node, if they do
    pub(crate) filter_refusal: Option<String>,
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
        match &self.filter_refusal {
            None => yes("filter", "node passes include/exclude/require filters"),
            Some(why) => no("filter", why.clone()),
        }
    }
}

/// A ShardRouting of the routing table: a primary (started, or
/// unassigned) or an unassigned replica copy.
pub(crate) struct Copy<'a> {
    pub(crate) index: &'a IndexRouting,
    pub(crate) shard: u32,
    /// the unassigned replica copy's info; None for the primary
    pub(crate) unassigned: Option<&'a UnassignedReplica>,
    /// the unassigned primary's info; None for a started primary and a
    /// replica
    pub(crate) primary_info: Option<&'a UnassignedPrimary>,
}

impl Copy<'_> {
    fn primary(&self) -> bool {
        self.unassigned.is_none()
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
    /// the node's least and most available data path (it has one)
    usage: Option<DiskUsage>,
    /// shardIdentifierFromRouting -> store size
    shard_sizes: BTreeMap<String, i64>,
    /// ShardId -> total data set size
    data_set_sizes: BTreeMap<String, i64>,
    /// NodeAndShard -> the shard's data path
    shard_paths: BTreeMap<String, String>,
    /// the reserved space by data path: (total, shard ids)
    reserved: BTreeMap<String, (i64, Vec<String>)>,
}

impl ClusterInfo {
    /// ClusterInfo.getShardSize(shardId, true): the primary's store size,
    /// if known
    pub(crate) fn primary_size(&self, index: &str, shard: u32) -> Option<i64> {
        self.shard_sizes.get(&format!("[{index}][{shard}][p]")).copied()
    }
}

/// DiskUsage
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

/// What the explanation reads of the cluster: the routing table, the
/// settings the deciders read, ClusterInfo.
pub(crate) struct Routing<'a> {
    pub(crate) local: &'a LocalNode,
    /// the routing table's indices, in its iteration order
    pub(crate) indices: Vec<IndexRouting>,
    /// cluster.routing.allocation.enable
    pub(crate) enable: Allocation,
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

impl Routing<'_> {
    pub(crate) fn node_id(&self) -> &str {
        &self.local.id
    }

    // ---- the deciders, in ClusterModule.createAllocationDeciders' order

    /// AllocationDeciders.canAllocate(shard, node) for an unassigned replica
    /// copy on this node, in debug mode.
    pub(crate) fn can_allocate(&self, copy: &Copy) -> Multi {
        if copy.primary_info.is_some() {
            return self.can_allocate_primary(copy);
        }
        let y = self.include_yes;
        let index = copy.index;
        let primary_active = index.unassigned_primary(copy.shard).is_none();
        let mut m = Multi::default();
        // MaxRetryAllocationDecider: no copy here has failed allocating
        m.add(y, yes("max_retry", "shard has no previous failures"));
        // ResizeAllocationDecider: a replica recovers from its primary
        // (Decision.ALWAYS)
        // ReplicaAfterPrimaryActiveAllocationDecider
        if !primary_active {
            m.add(y, no("replica_after_primary_active", "primary shard for this replica is not yet active"));
            return self.replica_of_inactive_primary(copy, m);
        }
        m.add(y, yes("replica_after_primary_active", "primary shard for this replica is already active"));
        // RebalanceOnlyWhenActive, ClusterRebalance, ConcurrentRebalance:
        // rebalancing deciders (Decision.ALWAYS)
        // EnableAllocationDecider
        m.add(y, self.enable_can_allocate(index, copy.primary(), false));
        // IndexVersionAllocationDecider, NodeVersionAllocationDecider: the
        // primary is on this node, as new as itself
        let index_version = crate::index_versions::to_release_version(crate::local_node::MAX_INDEX_VERSION);
        m.add(
            y,
            yes(
                "index_version",
                format!(
                    "can allocate replica shard to a node with index version [{index_version}] since this is equal-or-newer \
                     than the primary index version [{index_version}]"
                ),
            ),
        );
        let version = crate::root::VERSION_NUMBER;
        m.add(
            y,
            yes(
                "node_version",
                format!(
                    "can allocate replica shard to a node with version [{version}] since this is equal-or-newer than the \
                     primary version [{version}]"
                ),
            ),
        );
        // SnapshotInProgressAllocationDecider: a replica
        m.add(y, yes("snapshot_in_progress", "the shard is not being snapshotted"));
        // RestoreInProgressAllocationDecider: a peer recovery
        m.add(y, yes("restore_in_progress", "ignored as shard is not being recovered from a snapshot"));
        // NodeShutdownAllocationDecider: no shutdown can be registered here
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        // WriteLoadConstraintDecider: its feature flag is off in a release
        m.add(y, yes("write_load", "Decider is disabled"));
        // NodeReplacementAllocationDecider
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        // FilterAllocationDecider (the tier preference is trimmed off)
        m.add(y, copy.index.filter_decision());
        // SameShardAllocationDecider: the primary is on this node
        m.add(
            y,
            no(
                "same_shard",
                format!(
                    "a copy of this shard is already allocated to this node [{}]",
                    started_summary(index, copy.shard, self.node_id())
                ),
            ),
        );
        // DiskThresholdDecider
        m.add(y, self.disk_can_allocate(copy));
        // ThrottlingAllocationDecider: a peer recovery; nothing recovers here
        m.add(
            y,
            yes(
                "throttling",
                format!(
                    "below shard recovery limit of outgoing: [0 < {CONCURRENT_RECOVERIES}] incoming: [0 < {CONCURRENT_RECOVERIES}]"
                ),
            ),
        );
        // ShardsLimitAllocationDecider
        m.add(y, shards_limit());
        // AwarenessAllocationDecider: no awareness attribute can be set here
        m.add(y, awareness());
        // IndexBalanceAllocationDecider: not a stateless node
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
    }

    /// The deciders after ReplicaAfterPrimaryActiveAllocationDecider for a
    /// replica whose primary is not active.
    fn replica_of_inactive_primary(&self, copy: &Copy, mut m: Multi) -> Multi {
        let y = self.include_yes;
        m.add(y, self.enable_can_allocate(copy.index, false, false));
        // IndexVersionAllocationDecider, NodeVersionAllocationDecider
        m.add(y, yes("index_version", "no active primary shard yet"));
        m.add(y, yes("node_version", "no active primary shard yet"));
        m.add(y, yes("snapshot_in_progress", "the shard is not being snapshotted"));
        m.add(y, yes("restore_in_progress", "ignored as shard is not being recovered from a snapshot"));
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        m.add(y, yes("write_load", "Decider is disabled"));
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        m.add(y, copy.index.filter_decision());
        // SameShardAllocationDecider: no copy of the shard is on this node
        m.add(y, yes("same_shard", "this node does not hold a copy of this shard"));
        m.add(y, self.disk_can_allocate(copy));
        // ThrottlingAllocationDecider: no active primary to recover from
        m.add(y, no("throttling", "primary shard for this replica is not yet active"));
        m.add(y, shards_limit());
        m.add(y, awareness());
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
    }

    /// AllocationDeciders.canAllocate(shard, node) for an unassigned
    /// primary of an empty store on this node.
    fn can_allocate_primary(&self, copy: &Copy) -> Multi {
        let y = self.include_yes;
        let info = copy.primary_info.expect("an unassigned primary");
        let mut m = Multi::default();
        // MaxRetryAllocationDecider
        let failed = info.failed_attempts;
        let max = es_index::indices::MAX_RETRIES;
        if failed == 0 {
            m.add(y, yes("max_retry", "shard has no previous failures"));
        } else if failed >= max {
            m.add(
                y,
                no(
                    "max_retry",
                    format!(
                        "shard has exceeded the maximum number of retries [{max}] on failed allocation attempts - manually call                          [POST /_cluster/reroute?retry_failed] to retry, and for more information, see [{MAX_RETRY_DOCS}] [{}]",
                        unassigned_info_string(info, self.node_id())
                    ),
                ),
            );
        } else {
            m.add(y, yes("max_retry", format!("shard has failed allocating [{failed}] times but [{max}] retries are allowed")));
        }
        // ReplicaAfterPrimaryActiveAllocationDecider
        m.add(y, yes("replica_after_primary_active", "shard is primary and can be allocated"));
        // EnableAllocationDecider: an inactive primary of an empty store
        m.add(y, self.enable_can_allocate(copy.index, true, !info.existing_store));
        // IndexVersionAllocationDecider, NodeVersionAllocationDecider: no
        // copy assigned yet
        m.add(y, yes("index_version", "no existing allocation, assuming compatible"));
        m.add(y, yes("node_version", "the primary shard is new or already existed on the node"));
        m.add(y, yes("snapshot_in_progress", "the shard is not being snapshotted"));
        m.add(y, yes("restore_in_progress", "ignored as shard is not being recovered from a snapshot"));
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        m.add(y, yes("write_load", "Decider is disabled"));
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        m.add(y, copy.index.filter_decision());
        m.add(y, yes("same_shard", "this node does not hold a copy of this shard"));
        m.add(y, self.disk_can_allocate(copy));
        // ThrottlingAllocationDecider: no primary initializes here
        m.add(y, yes("throttling", format!("below primary recovery limit of [{INITIAL_PRIMARIES_RECOVERIES}]")));
        m.add(y, shards_limit());
        m.add(y, awareness());
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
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

    /// AllocationDeciders.canRemain(shard, node) for a started primary.
    fn can_remain(&self, copy: &Copy) -> Multi {
        let y = self.include_yes;
        let mut m = Multi::default();
        m.add(y, yes("node_shutdown", "no nodes are shutting down"));
        m.add(y, yes("write_load", "canRemain() is not enabled"));
        m.add(y, yes("node_replacement", "there are no ongoing node replacements"));
        m.add(y, copy.index.filter_decision());
        m.add(y, self.disk_can_remain(copy));
        m.add(y, shards_limit());
        m.add(y, awareness());
        m.add(y, yes("index_balance", "Decider is disabled."));
        m
    }

    /// AllocationDeciders.canRebalance(shard) for a started primary.
    fn can_rebalance(&self, copy: &Copy) -> Multi {
        let y = self.include_yes;
        let index = copy.index;
        let mut m = Multi::default();
        // RebalanceOnlyWhenActiveAllocationDecider: RoutingNodes
        // .allShardsActive needs every copy assigned
        m.add(
            y,
            if index.replicas == 0 {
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
        m.add(
            y,
            match enable.as_str() {
                "none" => no("enable", format!("no rebalancing is allowed due to {}", setting("none"))),
                "primaries" => yes("enable", "primary rebalancing is allowed"),
                "replicas" => no("enable", format!("primary rebalancing is forbidden due to {}", setting("replicas"))),
                _ => yes("enable", "all rebalancing is allowed"),
            },
        );
        // SnapshotInProgressAllocationDecider: a primary; no snapshot runs
        m.add(y, yes("snapshot_in_progress", "no snapshots are currently running"));
        m
    }

    /// DiskThresholdDecider.canAllocate for an unassigned replica
    pub(crate) fn disk_can_allocate(&self, copy: &Copy) -> Option<Single> {
        const NAME: &str = "disk_threshold";
        // earlyTerminate: the decider is enabled; usages may be unknown
        let Some(usage) = &self.info.usage else {
            return yes(NAME, "disk usages are unavailable");
        };
        // nothing relocates or initializes here: no unaccounted shards
        let free = usage.free;
        let total = usage.total;
        let used_percentage = 100.0 - usage.free_disk_as_percentage();
        let used = format_1_decimals(used_percentage, "%");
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
            // a replica never skips the low watermark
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
        // ExpectedShardSizeEstimator: the replica's size, else its primary's
        let shard_size = self
            .info
            .shard_sizes
            .get(&format!("{}[r]", copy.shard_id()))
            .or_else(|| self.info.shard_sizes.get(&format!("{}[p]", copy.shard_id())))
            .copied()
            .unwrap_or(0);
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

    /// DiskThresholdDecider.canRemain for a started primary
    fn disk_can_remain(&self, copy: &Copy) -> Option<Single> {
        const NAME: &str = "disk_threshold";
        let Some(usage) = &self.info.usage else {
            return yes(NAME, "disk usages are unavailable");
        };
        let path = self.info.shard_paths.get(&node_and_shard(self.node_id(), &copy.shard_id()));
        if path != Some(&usage.path) {
            return yes(NAME, "this shard is not allocated on the most utilized disk and can remain");
        }
        let (free, total) = (usage.free, usage.total);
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
                    format_1_decimals(100.0 - usage.free_disk_as_percentage(), "%")
                ),
            );
        }
        yes(NAME, format!("there is enough disk on this node for the shard to remain, free: [{}]", bytes(free)))
    }

    // ---- the explanations

    /// ReplicaShardAllocator.makeAllocationDecision for an unassigned
    /// replica copy, in explain mode: canBeAllocatedToAtLeastOneNode over
    /// the data nodes (this one), then its early NO.
    ///
    /// ReplicaShardAllocator is not responsible for a replica unassigned
    /// since its index was created (there is no copy to find): it is
    /// BalancedShardsAllocator.decideAllocateUnassigned that explains
    /// those, and it ranks the node by its weight. Any other replica gets
    /// canBeAllocatedToAtLeastOneNode's early NO (no store fetch begins
    /// while no node can take the copy), its nodes unranked.
    fn explain_unassigned(&self, copy: &Copy) -> Result<ShardDecision, EsException> {
        let reason = copy.unassigned.map(|u| u.reason).or(copy.primary_info.map(|p| p.reason));
        let balanced = reason == Some("INDEX_CREATED");
        // canAllocateReplicaWhenThereIsRetentionLease: canAllocate for
        // every decider here (no node replacement target)
        let decision = self.can_allocate(copy);
        let made = if decision.ty().node_ordinal() > Type::No.node_ordinal() { decision.ty() } else { Type::No };
        if made.assignment_allowed() {
            // SameShardAllocationDecider forbids the node holding the
            // primary; a primary the deciders allow is allocated by the
            // reroute that follows any change
            return Err(EsException::internal(format!("unassigned shard {} could be allocated", copy.shard_id())));
        }
        let node_decision = AllocationDecision::from_type(decision.ty());
        let (can_allocate, explanation) = match made {
            // AllocationStatus.DECIDERS_THROTTLED
            Type::Throttle => (AllocationDecision::Throttled, ALLOCATION_THROTTLED),
            // AllocationStatus.DECIDERS_NO, no store to reuse
            _ => (AllocationDecision::No, ALLOCATION_ALL_NODES_FORBIDDEN),
        };
        let weight_ranking = if balanced { 1 } else { 0 };
        Ok(ShardDecision::Allocate { can_allocate, explanation, nodes: vec![(node_decision, weight_ranking, decision)] })
    }

    /// BalancedShardsAllocator.explainShardAllocation for a started primary:
    /// decideMove, then (it may remain) explainRebalanceDecision.
    fn explain_started(&self, copy: &Copy) -> ShardDecision {
        let can_remain = self.can_remain(copy);
        let remain = can_remain.ty();
        if remain == Type::No || remain == Type::NotPreferred {
            // decideMove: no other node to move to
            return ShardDecision::Move { can_remain };
        }
        // explainRebalanceDecision: no other node to weigh, so no node
        // decisions; the current node ranks first
        let can_rebalance = self.can_rebalance(copy);
        let can_move = if can_rebalance.ty() != Type::Yes {
            AllocationDecision::from_type(can_rebalance.ty())
        } else {
            // the best rebalance decision found over the other nodes
            AllocationDecision::No
        };
        ShardDecision::Rebalance { can_remain, can_rebalance, can_move }
    }
}

/// ShardsLimitAllocationDecider: both limits disabled by default (neither
/// can be set here)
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

/// ClusterInfo.NodeAndShard's record toString
fn node_and_shard(node_id: &str, shard_id: &str) -> String {
    format!("NodeAndShard[nodeId={node_id}, shardId={shard_id}]")
}

/// ShardAllocationDecision, the part taken
enum ShardDecision {
    /// AllocateUnassignedDecision
    /// the node decisions: the node's decision, its weight ranking (0:
    /// unranked) and the deciders' decisions
    Allocate { can_allocate: AllocationDecision, explanation: &'static str, nodes: Vec<(AllocationDecision, i64, Multi)> },
    /// MoveDecision.move: may not remain, no node to move to
    Move { can_remain: Multi },
    /// MoveDecision.rebalance
    Rebalance { can_remain: Multi, can_rebalance: Multi, can_move: AllocationDecision },
}

// ------------------------------------------------------------ the action

/// The allocation decisions here weigh this node alone: with data nodes
/// that joined it, explaining, rerouting and the desired balance are
/// refused.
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
/// HashMap of the index names).
pub(crate) fn routing_indices(svc: &IndicesService) -> Result<Vec<IndexRouting>, EsException> {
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
            filter_refusal: svc.allocation_filter_refusal(&md.settings),
        });
    }
    let hashes: Vec<i32> =
        out.iter().map(|i| core_codec_lucene::java_hash::string_hash_code(&i.name)).collect();
    let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
    let mut slots: Vec<Option<IndexRouting>> = out.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

/// InternalClusterInfoService: the node's file system and the shards'
/// store statistics.
pub(crate) fn cluster_info(svc: &IndicesService, node_id: &str) -> Result<ClusterInfo, EsException> {
    // the node's one data path as Environment holds it (absolute and
    // normalized): FsInfo's path and every shard's ShardPath root
    let path = std::path::absolute(svc.data_path()).unwrap_or_else(|_| svc.data_path().to_path_buf());
    let data_path = path.display().to_string();
    let usage = crate::fs_probe::fs_info(&path)
        .filter(|fs| fs.total >= 0)
        .map(|fs| DiskUsage { path: data_path.clone(), total: fs.total, free: fs.available });
    let mut info = ClusterInfo {
        usage,
        shard_sizes: BTreeMap::new(),
        data_set_sizes: BTreeMap::new(),
        shard_paths: BTreeMap::new(),
        reserved: BTreeMap::new(),
    };
    let flags = CommonStatsFlags::from_flags(&[Flag::Store]);
    for index in svc.all() {
        for (shard, stats) in index.shard_stats(&flags)? {
            let shard_id = format!("[{}][{shard}]", index.name());
            info.shard_paths.insert(node_and_shard(node_id, &shard_id), data_path.clone());
            if let Some(store) = &stats.common_stats.store {
                info.shard_sizes.insert(format!("{shard_id}[p]"), store.size_in_bytes);
                info.data_set_sizes.insert(shard_id.clone(), store.total_data_set_size_in_bytes);
                if store.reserved_size_in_bytes != es_index::stats::StoreStats::UNKNOWN_RESERVED_BYTES {
                    let entry = info.reserved.entry(data_path.clone()).or_insert((0, Vec::new()));
                    entry.0 += store.reserved_size_in_bytes;
                    entry.1.push(shard_id);
                }
            }
        }
    }
    Ok(info)
}

/// TransportClusterAllocationExplainAction.findShardToExplain
fn find_shard<'a>(r: &ExplainRequest, a: &'a Routing, node: &LocalNode) -> Result<Copy<'a>, EsException> {
    if r.use_any_unassigned_shard() {
        // the first unassigned primary, else the first unassigned replica
        for index in &a.indices {
            for shard in 0..index.primaries.len() as u32 {
                if let Some(p) = index.unassigned_primary(shard) {
                    if p.existing_store {
                        return Err(existing_store_refusal(index, shard));
                    }
                    return Ok(Copy { index, shard, unassigned: None, primary_info: Some(p) });
                }
            }
        }
        for index in &a.indices {
            for shard in 0..index.primaries.len() as u32 {
                if let Some(u) = index.unassigned[shard as usize].first() {
                    return Ok(Copy { index, shard, unassigned: Some(u), primary_info: None });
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
    let resolve = |current: &str| -> Result<(), EsException> {
        if crate::nodes_info::resolve_nodes(node, &[current.to_string()])? {
            Ok(())
        } else {
            Err(EsException::illegal_argument(format!("failed to resolve [{current}], no matching nodes")))
        }
    };
    if r.primary == Some(true) {
        if let Some(p) = index.unassigned_primary(shard) {
            if r.current_node.is_some() {
                return Err(EsException::not_supported(format!(
                    "explaining unassigned primary [{name}][{shard}] on a current node is not supported yet"
                )));
            }
            if p.existing_store {
                return Err(existing_store_refusal(index, shard));
            }
        }
        if let Some(current) = &r.current_node {
            resolve(current)?;
        }
        return Ok(Copy { index, shard, unassigned: None, primary_info: index.unassigned_primary(shard) });
    }
    if let Some(current) = &r.current_node {
        // no replica copy is assigned to a node
        resolve(current)?;
        return Err(EsException::illegal_argument(format!("unable to find a replica shard assigned to node [{current}]")));
    }
    // the first unassigned replica copy
    match index.unassigned.get(shard as usize).and_then(|u| u.first()) {
        Some(u) => Ok(Copy { index, shard, unassigned: Some(u), primary_info: None }),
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
fn node_xcontent(b: &mut XContentBuilder, node: &LocalNode, outer_object_written: bool) {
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
        b.value_str(role);
    }
    b.end_array();
}

/// ClusterInfo.toXContentChunked
pub(crate) fn cluster_info_xcontent(b: &mut XContentBuilder, info: &ClusterInfo, node: &LocalNode) {
    b.start_object(Some("cluster_info"));
    b.start_object(Some("nodes"));
    if let Some(usage) = &info.usage {
        b.start_object(Some(&node.id));
        b.field_str("node_name", &node.name);
        b.start_object(Some("least_available"));
        usage.to_short_xcontent(b);
        b.end_object();
        b.start_object(Some("most_available"));
        usage.to_short_xcontent(b);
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
    for (path, (total, shards)) in &info.reserved {
        b.start_object(None);
        b.field_str("node_id", &node.id);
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

/// GET|POST /_cluster/allocation/explain
pub fn allocation_explain(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = read_request(req)?;
    req.finish_prepare()?;
    let errors = r.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let svc = node.indices_service()?;
    refuse_other_data_nodes(node)?;
    let local = &node.local;
    let a = Routing {
        local,
        indices: routing_indices(svc)?,
        enable: svc.cluster_settings().allocation_enable(),
        watermarks: node.settings.disk_watermarks,
        info: cluster_info(svc, &local.id)?,
        include_yes: r.include_yes_decisions,
        ignore_disable: false,
    };
    let copy = find_shard(&r, &a, local)?;
    let decision = match (copy.unassigned, copy.primary_info) {
        (None, None) => a.explain_started(&copy),
        _ => a.explain_unassigned(&copy)?,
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
    let started = copy.unassigned.is_none() && copy.primary_info.is_none();
    b.field_str("current_state", if started { "started" } else { "unassigned" });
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
        b.field_str("last_allocation_status", if p.allocation_status == "deciders_no" { "no" } else { p.allocation_status });
        b.end_object();
    } else if let Some(u) = copy.unassigned {
        b.start_object(Some("unassigned_info"));
        b.field_str("reason", u.reason);
        // UnassignedInfo.DATE_TIME_FORMATTER
        b.field_str("at", &crate::aggs::format_date_millis(u.at_millis));
        // AllocationDecision.fromAllocationStatus(NO_ATTEMPT)
        b.field_str("last_allocation_status", "no_attempt");
        b.end_object();
    } else {
        b.start_object(Some("current_node"));
        node_xcontent(&mut b, local, true);
        if matches!(decision, ShardDecision::Rebalance { .. }) {
            // the current node's weight ranking among the nodes
            b.field_i64("weight_ranking", 1);
        }
        b.end_object();
    }
    if r.include_disk_info {
        cluster_info_xcontent(&mut b, &a.info, local);
    }
    match &decision {
        ShardDecision::Allocate { can_allocate, explanation, nodes } => {
            b.field_str("can_allocate", can_allocate.name());
            b.field_str("allocate_explanation", explanation);
            if !nodes.is_empty() {
                b.start_array("node_allocation_decisions");
                for (node_decision, weight_ranking, deciders) in nodes {
                    b.start_object(None);
                    node_xcontent(&mut b, local, false);
                    b.field_str("node_decision", node_decision.name());
                    if *weight_ranking > 0 {
                        b.field_i64("weight_ranking", *weight_ranking);
                    }
                    if !deciders.0.is_empty() {
                        b.start_array("deciders");
                        deciders.to_xcontent(&mut b);
                        b.end_array();
                    }
                    b.end_object();
                }
                b.end_array();
            }
        }
        ShardDecision::Move { can_remain } => {
            b.field_str("can_remain_on_current_node", "no");
            if !can_remain.0.is_empty() {
                b.start_array("can_remain_decisions");
                can_remain.to_xcontent(&mut b);
                b.end_array();
            }
            b.field_str("can_move_to_other_node", "no");
            let explanation = if can_remain.ty() == Type::NotPreferred { MOVE_NOT_PREFERRED_TO_NO } else { MOVE_NO };
            b.field_str("move_explanation", explanation);
        }
        ShardDecision::Rebalance { can_remain, can_rebalance, can_move } => {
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
            // MoveDecision.getExplanation: no node to rebalance to
            let explanation = match can_rebalance.ty() {
                Type::No => REBALANCE_CANNOT_REBALANCE_CANNOT_ALLOCATE,
                Type::Throttle => REBALANCE_CLUSTER_THROTTLE,
                Type::NotPreferred => REBALANCE_NOT_PREFERRED,
                Type::Yes if *can_move == AllocationDecision::NotPreferred => REBALANCE_NOT_PREFERRED,
                Type::Yes => REBALANCE_ALREADY_BALANCED,
            };
            b.field_str("rebalance_explanation", explanation);
        }
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

// ------------------------------------------------------------ the health report

/// The routing table as the health report's shards availability indicator
/// walks it: AllocationService.explainShardAllocation in DebugMode.ON for
/// the unassigned replica copies it diagnoses.
pub(crate) struct HealthRouting<'a>(Routing<'a>);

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
        Ok(HealthRouting(Routing {
            local: &node.local,
            indices: routing_indices(svc)?,
            enable: svc.cluster_settings().allocation_enable(),
            watermarks: node.settings.disk_watermarks,
            info: cluster_info(svc, &node.local.id)?,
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

    /// An unassigned primary (of the `index`-th index's `shard`) as
    /// explainAllocationsAndDiagnoseDeciders reads its allocate decision.
    pub(crate) fn primary_no_decisions(
        &self,
        index: usize,
        shard: u32,
    ) -> Result<Option<Vec<Vec<(&'static str, &'static str)>>>, EsException> {
        let index = &self.0.indices[index];
        let c = Copy { index, shard, unassigned: None, primary_info: index.unassigned_primary(shard) };
        Ok(match self.0.explain_unassigned(&c)? {
            ShardDecision::Allocate { can_allocate: AllocationDecision::No, nodes, .. } => Some(
                nodes.iter().map(|(_, _, m)| m.0.iter().map(|d| (d.label, d.ty.name())).collect()).collect(),
            ),
            _ => None,
        })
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
    ) -> Result<Option<Vec<Vec<(&'static str, &'static str)>>>, EsException> {
        let index = &self.0.indices[index];
        let c = Copy { index, shard, unassigned: Some(&index.unassigned[shard as usize][copy]), primary_info: None };
        Ok(match self.0.explain_unassigned(&c)? {
            ShardDecision::Allocate { can_allocate: AllocationDecision::No, nodes, .. } => Some(
                nodes.iter().map(|(_, _, m)| m.0.iter().map(|d| (d.label, d.ty.name())).collect()).collect(),
            ),
            _ => None,
        })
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
