// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestClusterRerouteAction.java,
//   action/admin/cluster/reroute/{ClusterRerouteRequest,
//     ClusterRerouteResponse, TransportClusterRerouteAction}.java,
//   cluster/routing/allocation/command/{AllocationCommands,
//     AbstractAllocateAllocationCommand, BasePrimaryAllocationCommand,
//     AllocateReplicaAllocationCommand, AllocateEmptyPrimaryAllocationCommand,
//     AllocateStalePrimaryAllocationCommand, CancelAllocationCommand,
//     MoveAllocationCommand}.java,
//   cluster/routing/allocation/{AllocationService (reroute with commands),
//     RoutingExplanations, RerouteExplanation, RoutingAllocation
//     (decision)}.java,
//   cluster/routing/allocation/allocator/ShardsAllocator.java (execute),
//   cluster/routing/allocation/decider/{Decision, the deciders'
//     canAllocate for a started primary}.java,
//   cluster/node/{DiscoveryNodes (resolveNode), DiscoveryNode (toString)}.java,
//   cluster/routing/RoutingNodes.java (failShard),
//   action/admin/indices/shards/TransportIndicesShardStoresAction.java
//     (the statuses the stale primary verification reads)
//
// POST /_cluster/reroute: run allocation commands against the routing
// table, explain them, retry failed allocations.
//
// The routing is this node's and that of the data nodes that joined it
// (allocation_explain.rs): every primary started here, each replica copy
// assigned to a joined node or unassigned. Over it the commands decide as
// Elasticsearch's do, with the deciders of each target node. Two of their
// changes are carried out: allocating an unassigned replica copy to a node
// and cancelling a replica copy (it fails with REROUTE_CANCELLED and the
// allocation that follows may assign it again), each in one state with
// the allocation of the replica copies that follows the commands. Moving a
// copy (a relocation) and cancelling a started primary (it fails and
// recovers from its store) are explained on a dry run and answer
// feature_not_supported otherwise; a command after one that changes the
// routing is not supported yet either. The commands run with debug
// decisions and allocation enabling ignored, as ShardsAllocator.execute
// sets them.
//
// The REST layer forces `?metric=none` (the V9 API): no cluster state in
// the answer; a `metric` parameter only adds a critical deprecation
// warning, once the request has been built.

use es_data::json::{parse_prefix, Node as JNode};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;
use es_transport::discovery::DiscoveryNode;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::allocation_explain::{
    add_followers, cluster_info, data_nodes, local_data_node, resolve_node, routing_indices, Copy, IndexRouting, Limits,
    Multi, Routing, Single, Type,
};
use crate::http::Response;
use crate::rest::RestRequest;

// ------------------------------------------------------------ commands

#[derive(Debug, Clone, PartialEq)]
enum Command {
    /// CancelAllocationCommand
    Cancel { index: String, shard: i32, node: String, allow_primary: bool },
    /// MoveAllocationCommand
    Move { index: String, shard: i32, from_node: String, to_node: String },
    /// AllocateReplicaAllocationCommand
    AllocateReplica { index: String, shard: i32, node: String },
    /// AllocateEmptyPrimaryAllocationCommand
    AllocateEmptyPrimary { index: String, shard: i32, node: String, accept_data_loss: bool },
    /// AllocateStalePrimaryAllocationCommand
    AllocateStalePrimary { index: String, shard: i32, node: String, accept_data_loss: bool },
}

impl Command {
    /// AllocationCommand.name
    fn name(&self) -> &'static str {
        match self {
            Command::Cancel { .. } => "cancel",
            Command::Move { .. } => "move",
            Command::AllocateReplica { .. } => "allocate_replica",
            Command::AllocateEmptyPrimary { .. } => "allocate_empty_primary",
            Command::AllocateStalePrimary { .. } => "allocate_stale_primary",
        }
    }

    /// the command's toXContent
    fn parameters(&self, b: &mut XContentBuilder) {
        b.start_object(Some("parameters"));
        match self {
            Command::Cancel { index, shard, node, allow_primary } => {
                b.field_str("index", index);
                b.field_i64("shard", *shard as i64);
                b.field_str("node", node);
                b.field_bool("allow_primary", *allow_primary);
            }
            Command::Move { index, shard, from_node, to_node } => {
                b.field_str("index", index);
                b.field_i64("shard", *shard as i64);
                b.field_str("from_node", from_node);
                b.field_str("to_node", to_node);
            }
            Command::AllocateReplica { index, shard, node } => {
                b.field_str("index", index);
                b.field_i64("shard", *shard as i64);
                b.field_str("node", node);
            }
            Command::AllocateEmptyPrimary { index, shard, node, accept_data_loss }
            | Command::AllocateStalePrimary { index, shard, node, accept_data_loss } => {
                b.field_str("index", index);
                b.field_i64("shard", *shard as i64);
                b.field_str("node", node);
                b.field_bool("accept_data_loss", *accept_data_loss);
            }
        }
        b.end_object();
    }
}

/// IndexNotFoundException(String), as RoutingTable and Metadata throw it
fn index_not_found(index: &str) -> EsException {
    EsException::new("index_not_found_exception", format!("no such index [{index}]"), 404).with_index(index, "_na_")
}

/// ElasticsearchParseException
fn parse_exception(reason: impl Into<String>) -> EsException {
    EsException::new("parse_exception", reason, 400)
}

/// CancelAllocationCommand.fromXContent and MoveAllocationCommand
/// .fromXContent: hand-written loops over the command's object.
fn parse_simple(c: &mut Cursor, name: &'static str) -> Result<Command, EsException> {
    let mut index = None;
    let mut shard = -1;
    let mut node = None;
    let mut from_node = None;
    let mut to_node = None;
    let mut allow_primary = false;
    let mut field: Option<String> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (kind, text, node_ref) = (t.kind, t.text.clone(), t.node);
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => field = text,
            k if k.is_value() => {
                let f = field.clone().unwrap_or_else(|| "null".to_string());
                match (name, f.as_str()) {
                    (_, "index") => index = Some(c.text()?),
                    (_, "shard") => shard = crate::documents::int_value(node_ref)?,
                    ("cancel", "node") => node = Some(c.text()?),
                    ("cancel", "allow_primary" | "allowPrimary") => allow_primary = c.boolean_value()?,
                    ("move", "from_node" | "fromNode") => from_node = Some(c.text()?),
                    ("move", "to_node" | "toNode") => to_node = Some(c.text()?),
                    _ => return Err(parse_exception(format!("[{name}] command does not support field [{f}]"))),
                }
            }
            k => return Err(parse_exception(format!("[{name}] command does not support complex json tokens [{}]", k.name()))),
        }
    }
    let Some(index) = index else {
        return Err(parse_exception(format!("[{name}] command missing the index parameter")));
    };
    if shard == -1 {
        return Err(parse_exception(format!("[{name}] command missing the shard parameter")));
    }
    if name == "cancel" {
        let Some(node) = node else {
            return Err(parse_exception(format!("[{name}] command missing the node parameter")));
        };
        return Ok(Command::Cancel { index, shard, node, allow_primary });
    }
    let Some(from_node) = from_node else {
        return Err(parse_exception(format!("[{name}] command missing the from_node parameter")));
    };
    let Some(to_node) = to_node else {
        return Err(parse_exception(format!("[{name}] command missing the to_node parameter")));
    };
    Ok(Command::Move { index, shard, from_node, to_node })
}

/// AbstractAllocateAllocationCommand.createAllocateParser (and
/// BasePrimaryAllocationCommand's, with accept_data_loss): an ObjectParser
/// named after the command, then Builder.build's validation.
fn parse_allocate(c: &mut Cursor, name: &'static str) -> Result<Command, EsException> {
    let primary = name != "allocate_replica";
    let fields: &[&str] = if primary { &["index", "shard", "node", "accept_data_loss"] } else { &["index", "shard", "node"] };
    expect_start_object(c, name)?;
    let mut index = None;
    let mut shard = -1;
    let mut node = None;
    let mut accept_data_loss = false;
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (kind, text, loc, node_ref) = (t.kind, t.text.clone(), t.loc, t.node);
        match kind {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((f, f_loc)) = field.take() else {
                    return Err(xcp(loc, format!("[{name}] no field found")));
                };
                if !fields.contains(&f.as_str()) {
                    return Err(xcp(f_loc, unknown_field(name, &f, fields)));
                }
                // ObjectParser.ValueType: STRING, INT, STRING, BOOLEAN
                let supported = match f.as_str() {
                    "index" | "node" => kind == Kind::String,
                    "shard" => matches!(kind, Kind::Number { .. } | Kind::String),
                    _ => matches!(kind, Kind::Boolean | Kind::String),
                };
                if !supported {
                    return Err(xcp(loc, format!("[{name}] {f} doesn't support values of type: {}", kind.name())));
                }
                let set = (|| -> Result<(), EsException> {
                    match f.as_str() {
                        "index" => index = Some(c.text()?),
                        "shard" => shard = crate::documents::int_value(node_ref)?,
                        "node" => node = Some(c.text()?),
                        _ => accept_data_loss = c.boolean_value()?,
                    }
                    Ok(())
                })();
                set.map_err(|e| xcp(c.loc(), format!("[{name}] failed to parse field [{f}]")).with_cause(e))?;
            }
        }
    }
    // Builder.validate
    let Some(index) = index else {
        return Err(EsException::illegal_argument("Argument [index] must be defined"));
    };
    if shard < 0 {
        return Err(EsException::illegal_argument("Argument [shard] must be defined and non-negative"));
    }
    let Some(node) = node else {
        return Err(EsException::illegal_argument("Argument [node] must be defined"));
    };
    Ok(match name {
        "allocate_replica" => Command::AllocateReplica { index, shard, node },
        "allocate_empty_primary" => Command::AllocateEmptyPrimary { index, shard, node, accept_data_loss },
        _ => Command::AllocateStalePrimary { index, shard, node, accept_data_loss },
    })
}

/// AllocationCommands.fromXContent, from the `commands` field's value.
fn parse_commands(c: &mut Cursor) -> Result<Vec<Command>, EsException> {
    match c.kind() {
        Some(Kind::StartArray) => {}
        Some(k) => {
            return Err(parse_exception(format!(
                "expected either field name [commands], or start array, got [{}] instead",
                k.name()
            )))
        }
        None => return Err(parse_exception("No commands")),
    }
    let mut commands = Vec::new();
    loop {
        let Some(t) = c.next() else { break };
        match t.kind {
            Kind::EndArray => break,
            Kind::StartObject => {
                // to the command's name, then its value
                let name_tok = c.next().map(|t| (t.kind, t.text.clone(), t.loc));
                let name = match &name_tok {
                    Some((Kind::FieldName, Some(n), _)) => n.clone(),
                    _ => "null".to_string(),
                };
                let value = c.next().map(|t| (t.kind, t.loc));
                let value_kind = value.map(|v| v.0);
                // NamedXContentRegistry.parseNamedObject
                let command = match name.as_str() {
                    "cancel" => parse_simple(c, "cancel")?,
                    "move" => parse_simple(c, "move")?,
                    "allocate_replica" => parse_allocate(c, "allocate_replica")?,
                    "allocate_empty_primary" => parse_allocate(c, "allocate_empty_primary")?,
                    "allocate_stale_primary" => parse_allocate(c, "allocate_stale_primary")?,
                    other => {
                        let loc = value.map_or(c.loc(), |v| v.1);
                        return Err(EsException::java(
                            "named_object_not_found_exception",
                            format!("[{}:{}] unknown field [{other}]", loc.0, loc.1),
                        ));
                    }
                };
                commands.push(command);
                // the command's object is done: the next token must close
                // the array item (the message names the token read before
                // the command was parsed)
                if c.next().map(|t| t.kind) != Some(Kind::EndObject) {
                    return Err(parse_exception(format!(
                        "allocation command is malformed, done parsing a command, but didn't get END_OBJECT, got [{}] instead",
                        value_kind.map_or("null", Kind::name)
                    )));
                }
            }
            k => return Err(parse_exception(format!("allocation command is malformed, got [{}] instead", k.name()))),
        }
    }
    Ok(commands)
}

/// ClusterRerouteRequest as RestClusterRerouteAction.createRequest builds it
#[derive(Debug, Default)]
struct RerouteRequest {
    commands: Vec<Command>,
    dry_run: bool,
    explain: bool,
    retry_failed: bool,
}

const BODY_FIELDS: [&str; 2] = ["commands", "dry_run"];

/// RestClusterRerouteAction.PARSER, the ObjectParser "cluster_reroute"
fn parse_body(c: &mut Cursor, r: &mut RerouteRequest) -> Result<(), EsException> {
    const PARSER: &str = "cluster_reroute";
    expect_start_object(c, PARSER)?;
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (kind, text, loc) = (t.kind, t.text.clone(), t.loc);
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
                // ValueType.OBJECT_ARRAY and BOOLEAN
                let supported = match name.as_str() {
                    "commands" => matches!(kind, Kind::StartObject | Kind::StartArray),
                    _ => matches!(kind, Kind::Boolean | Kind::String),
                };
                if !supported {
                    return Err(xcp(loc, format!("[{PARSER}] {name} doesn't support values of type: {}", kind.name())));
                }
                let set = match name.as_str() {
                    "commands" => parse_commands(c).map(|cmds| r.commands = cmds),
                    _ => c.boolean_value().map(|v| r.dry_run = v),
                };
                set.map_err(|e| xcp(c.loc(), format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e))?;
            }
        }
    }
    Ok(())
}

/// RestClusterRerouteAction.createRequest
fn read_request(req: &RestRequest) -> Result<RerouteRequest, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let mut r = RerouteRequest {
        dry_run: req.param_as_bool("dry_run", false)?,
        explain: req.param_as_bool("explain", false)?,
        retry_failed: req.param_as_bool("retry_failed", false)?,
        ..RerouteRequest::default()
    };
    let metric = req.param("metric");
    if req.has_content() {
        let root: JNode = parse_prefix(req.content()).map_err(body_parse_error)?.0;
        parse_body(&mut Cursor::new(&root), &mut r)?;
    }
    // the V9 API forces `?metric=none`; a `metric` given is a critical
    // deprecation (requests of REST API version 8 are refused before this)
    if metric.is_some() {
        es_data::header_warning::add_warning(
            "the [?metric] query parameter to the [POST /_cluster/reroute] API has no effect; its use will be forbidden in a future version",
        );
    }
    Ok(r)
}

// ------------------------------------------------------------ execution

/// Decision.Single.toString
fn single_string(d: &Single) -> String {
    format!("{}({})", d.ty.name(), d.explanation)
}

/// Decision.Multi.toString
fn multi_string(m: &Multi) -> String {
    m.0.iter().map(|d| format!("[{}]", single_string(d))).collect()
}

/// A command's RerouteExplanation: its decision, one or many.
struct Explanation<'c> {
    command: &'c Command,
    decisions: Multi,
}

/// What a command did.
enum Outcome {
    /// it decided without changing the routing (a NO, explained)
    Explained(Multi),
    /// it changes the routing
    Changes(Multi, Change),
}

/// A command's change to the routing
enum Change {
    /// a started primary cancelled: it fails and recovers from its store
    CancelPrimary { index: String, shard: i32 },
    /// a replica copy cancelled (RoutingNodes.failShard, REROUTE_CANCELLED)
    CancelReplica { index: String, shard: u32, allocation_id: String },
    /// an unassigned replica copy initialized on a node
    AllocateReplica { index: String, shard: u32, copy: usize, node_id: String },
    /// a started copy relocated
    Move { index: String, shard: i32 },
}

struct Allocation<'a> {
    routing: Routing<'a>,
    explain: bool,
    /// the cluster's nodes: this one, then those that joined it
    cluster: Vec<DiscoveryNode>,
}

impl Allocation<'_> {
    /// DiscoveryNodes.resolveNode: the node selector must select one node
    /// of the cluster
    fn resolve_node(&self, selector: &str) -> Result<&DiscoveryNode, EsException> {
        let id = resolve_node(self.routing.local, &self.cluster[1..], selector)?;
        Ok(self.cluster.iter().find(|n| n.id == id).expect("a resolved node is a node of the cluster"))
    }

    fn index(&self, name: &str) -> Option<&IndexRouting> {
        self.routing.indices.iter().find(|i| i.name == name)
    }

    /// RoutingAllocation.decision in debug mode
    fn single(ty: Type, label: &'static str, explanation: String) -> Multi {
        Multi(vec![Single { ty, label, explanation }])
    }

    /// AbstractAllocateAllocationCommand.explainOrThrowRejectedCommand
    fn rejected(&self, name: &str, reason: String) -> Result<Outcome, EsException> {
        if self.explain {
            let label: &'static str = match name {
                "allocate_replica" => "allocate_replica (allocation command)",
                "allocate_empty_primary" => "allocate_empty_primary (allocation command)",
                _ => "allocate_stale_primary (allocation command)",
            };
            return Ok(Outcome::Explained(Self::single(Type::No, label, reason)));
        }
        Err(EsException::illegal_argument(format!("[{name}] {reason}")))
    }

    /// explainOrThrowRejectedCommand with the exception itself
    fn rejected_by(&self, name: &str, e: EsException) -> Result<Outcome, EsException> {
        if self.explain {
            let label: &'static str = match name {
                "allocate_replica" => "allocate_replica (allocation command)",
                "allocate_empty_primary" => "allocate_empty_primary (allocation command)",
                _ => "allocate_stale_primary (allocation command)",
            };
            return Ok(Outcome::Explained(Self::single(Type::No, label, e.reason.clone())));
        }
        Err(e)
    }

    /// RoutingTable.shardRoutingTable(index, shard): the index and the
    /// shard must exist
    fn shard_table(&self, index: &str, shard: i32) -> Result<&IndexRouting, EsException> {
        let Some(routing) = self.index(index) else {
            return Err(index_not_found(index));
        };
        if shard < 0 || shard as usize >= routing.primaries.len() {
            return Err(EsException::new("shard_not_found_exception", "no such shard", 404)
                .with_index(&routing.name, &routing.uuid)
                .with_meta("shard", &shard.to_string()));
        }
        Ok(routing)
    }

    /// RoutingNode.getByShardId: the copy of [index][shard] a data node
    /// holds, if any
    fn copy_on<'r>(&'r self, routing: &'r IndexRouting, shard: i32, node_id: &str) -> Option<Copy<'r>> {
        if shard < 0 || shard as usize >= routing.primaries.len() {
            return None;
        }
        let shard = shard as u32;
        if node_id == self.routing.local.id && routing.unassigned_primary(shard).is_none() {
            return Some(Copy { index: routing, shard, unassigned: None, primary_info: None, assigned: None });
        }
        routing
            .assigned_replicas(shard)
            .find(|a| a.node_id == node_id)
            .map(|a| Copy { index: routing, shard, unassigned: None, primary_info: None, assigned: Some(a) })
    }

    fn execute(&self, command: &Command) -> Result<Outcome, EsException> {
        match command {
            Command::Cancel { index, shard, node, allow_primary } => {
                let target = self.resolve_node(node)?;
                let description = target.describe();
                // the index metadata must exist before a data node is
                // searched
                let copy = match self.routing.node(&target.id) {
                    Some(_) => {
                        let Some(routing) = self.index(index) else {
                            return Err(index_not_found(index));
                        };
                        self.copy_on(routing, *shard, &target.id)
                    }
                    None => None,
                };
                const LABEL: &str = "cancel_allocation_command";
                let Some(copy) = copy else {
                    let reason = format!("can't cancel [{index}][{shard}], failed to find it on node {description}");
                    if self.explain {
                        return Ok(Outcome::Explained(Self::single(Type::No, LABEL, reason)));
                    }
                    return Err(EsException::illegal_argument(format!("[cancel_allocation] {reason}")));
                };
                // a primary here is started: none relocates
                if copy.primary() && !allow_primary {
                    let reason = format!("can't cancel [{index}][{shard}] on node {description}, shard is primary and started");
                    if self.explain {
                        return Ok(Outcome::Explained(Self::single(Type::No, LABEL, reason)));
                    }
                    return Err(EsException::illegal_argument(format!("[cancel_allocation] {reason}")));
                }
                let change = match copy.assigned {
                    Some(a) => Change::CancelReplica { index: index.clone(), shard: copy.shard, allocation_id: a.allocation_id.clone() },
                    None => Change::CancelPrimary { index: index.clone(), shard: *shard },
                };
                Ok(Outcome::Changes(
                    Self::single(Type::Yes, LABEL, format!("shard [{index}][{shard}] on node {description} can be cancelled")),
                    change,
                ))
            }
            Command::Move { index, shard, from_node, to_node } => {
                let from = self.resolve_node(from_node)?;
                let to = self.resolve_node(to_node)?;
                let (from_description, to_description) = (from.describe(), to.describe());
                let from_data = self.routing.node(&from.id);
                if from_data.is_none() && !from.can_contain_data() {
                    return Err(EsException::illegal_argument(format!(
                        "[move_allocation] can't move [{index}][{shard}] from {from_description} to {to_description}: source [{}] \
                         is not a data node.",
                        from.name
                    )));
                }
                let to_data = self.routing.node(&to.id);
                if to_data.is_none() && !to.can_contain_data() {
                    // the message names the target as the source
                    return Err(EsException::illegal_argument(format!(
                        "[move_allocation] can't move [{index}][{shard}] from {from_description} to {to_description}: source [{}] \
                         is not a data node.",
                        to.name
                    )));
                }
                const LABEL: &str = "move_allocation_command";
                let copy = from_data.and_then(|_| self.index(index)).and_then(|r| self.copy_on(r, *shard, &from.id));
                let Some(copy) = copy else {
                    if self.explain {
                        return Ok(Outcome::Explained(Self::single(Type::No, LABEL, format!("shard [{index}][{shard}] not found"))));
                    }
                    return Err(EsException::illegal_argument(format!(
                        "[move_allocation] can't move [{index}][{shard}], failed to find it on node {from_description}"
                    )));
                };
                if !copy.started() {
                    if self.explain {
                        return Ok(Outcome::Explained(Self::single(
                            Type::No,
                            LABEL,
                            format!("shard [{index}][{shard}] has not been started"),
                        )));
                    }
                    return Err(EsException::illegal_argument(format!(
                        "[move_allocation] can't move [{index}][{shard}], shard is not started (state = INITIALIZING]"
                    )));
                }
                let Some(to_data) = to_data else {
                    return Err(EsException::internal(format!("data node [{}] is not a routing node", to.id)));
                };
                let decision = self.routing.can_allocate_on(&copy, to_data);
                if decision.ty() == Type::No {
                    if self.explain {
                        return Ok(Outcome::Explained(decision));
                    }
                    return Err(EsException::illegal_argument(format!(
                        "[move_allocation] can't move [{index}][{shard}], from {from_description}, to {to_description}, \
                         since its not allowed, reason: {}",
                        multi_string(&decision)
                    )));
                }
                // THROTTLE: the move runs anyway, as the user wants it
                Ok(Outcome::Changes(decision, Change::Move { index: index.clone(), shard: *shard }))
            }
            Command::AllocateReplica { index, shard, node } => {
                let name = command.name();
                let target = match self.resolve_node(node) {
                    Ok(t) => t,
                    Err(e) => return self.rejected_by(name, e),
                };
                let Some(data) = self.routing.node(&target.id) else {
                    return self.rejected(name, missing_routing_node(target, node));
                };
                let routing = match self.shard_table(index, *shard) {
                    Ok(r) => r,
                    Err(e) => return self.rejected_by(name, e),
                };
                let s = *shard as u32;
                if routing.unassigned_primary(s).is_some() {
                    return self.rejected(
                        name,
                        format!(
                            "trying to allocate a replica shard [{index}][{shard}], while corresponding primary shard is still unassigned"
                        ),
                    );
                }
                // the first of the shard's unassigned replica copies
                let Some((at, unassigned)) =
                    routing.copies[s as usize].iter().enumerate().find_map(|(i, c)| c.unassigned().map(|u| (i, u)))
                else {
                    return self.rejected(
                        name,
                        format!(
                            "all copies of [{index}][{shard}] are already assigned. Use the move allocation command instead"
                        ),
                    );
                };
                let copy = Copy { index: routing, shard: s, unassigned: Some(unassigned), primary_info: None, assigned: None };
                let decision = self.routing.can_allocate_on(&copy, data);
                if decision.ty() == Type::No {
                    // the original NO decision, not a rejection
                    if self.explain {
                        return Ok(Outcome::Explained(decision));
                    }
                    return Err(EsException::illegal_argument(format!(
                        "[{name}] allocation of [{index}][{shard}] on node {} is not allowed, reason: {}",
                        target.describe(),
                        multi_string(&decision)
                    )));
                }
                Ok(Outcome::Changes(
                    decision,
                    Change::AllocateReplica { index: index.clone(), shard: s, copy: at, node_id: target.id.clone() },
                ))
            }
            Command::AllocateEmptyPrimary { index, shard, node, .. }
            | Command::AllocateStalePrimary { index, shard, node, .. } => {
                let name = command.name();
                let target = match self.resolve_node(node) {
                    Ok(t) => t,
                    Err(e) => return self.rejected_by(name, e),
                };
                if self.routing.node(&target.id).is_none() {
                    return self.rejected(name, missing_routing_node(target, node));
                }
                let routing = match self.shard_table(index, *shard) {
                    Ok(r) => r,
                    Err(e) => return self.rejected_by(name, e),
                };
                if routing.unassigned_primary(*shard as u32).is_some() {
                    return Err(EsException::not_supported(format!(
                        "the [{name}] command on unassigned primary [{index}][{shard}] is not supported yet"
                    )));
                }
                self.rejected(name, format!("primary [{index}][{shard}] is already assigned"))
            }
        }
    }
}

/// explainOrThrowMissingRoutingNode's reason
fn missing_routing_node(target: &DiscoveryNode, node: &str) -> String {
    if target.can_contain_data() {
        format!("could not find [{node}] among the routing nodes")
    } else {
        format!("allocation can only be done on data nodes, not [{node}]")
    }
}

/// TransportClusterRerouteAction.verifyThenSubmitUpdate: before an
/// allocate_stale_primary command runs, the shard stores of its index
/// (IndicesShardStoresRequest: IndicesOptions.strictExpand, the yellow and
/// red shards) must show the shard's data on the command's node. Here a
/// shard is yellow while a replica copy is unassigned, and its stores are
/// those of the primary, on this node, and of its assigned replica copies;
/// a green index is left out of the statuses (the command then fails on
/// its own).
fn verify_stale_primaries(a: &Allocation, commands: &[Command]) -> Result<(), EsException> {
    // the commands by index: a HashMap of the index names
    let mut indices: Vec<&str> = Vec::new();
    let mut by_index: Vec<Vec<(&str, i32)>> = Vec::new();
    for command in commands {
        if let Command::AllocateStalePrimary { index, shard, node, .. } = command {
            match indices.iter().position(|i| i == index) {
                Some(at) => by_index[at].push((node, *shard)),
                None => {
                    indices.push(index);
                    by_index.push(vec![(node, *shard)]);
                }
            }
        }
    }
    if indices.is_empty() {
        return Ok(());
    }
    let order = core_codec_lucene::java_hash::hash_map_order(&indices);
    // the shard stores request resolves its indices (keySet order) strictly
    for &i in &order {
        let name = indices[i];
        if !name.contains('*') && a.index(name).is_none() {
            return Err(EsException::index_not_found(name));
        }
    }
    let local = a.routing.local;
    let mut failures = Vec::new();
    for &i in &order {
        let name = indices[i];
        // not in the statuses: a green index (or a wildcard expression,
        // which no status is keyed by)
        let Some(routing) = a.index(name).filter(|r| r.unassigned.iter().any(|u| !u.is_empty())) else {
            continue;
        };
        for &(node, shard) in &by_index[i] {
            // the shard's statuses: none for a green shard
            let stores: Vec<(&str, &str)> = if shard < 0 || routing.unassigned.get(shard as usize).is_none_or(|u| u.is_empty()) {
                Vec::new()
            } else {
                let replicas = routing.assigned_replicas(shard as u32).filter_map(|r| {
                    a.cluster.iter().find(|n| n.id == r.node_id).map(|n| (n.name.as_str(), n.id.as_str()))
                });
                std::iter::once((local.name.as_str(), local.id.as_str())).chain(replicas).collect()
            };
            if stores.is_empty() {
                failures.push(EsException::illegal_argument(format!(
                    "No data for shard [{shard}] of index [{name}] found on any node"
                )));
            } else if !stores.iter().any(|(n, id)| node == *n || node == *id) {
                failures.push(EsException::illegal_argument(format!(
                    "No data for shard [{shard}] of index [{name}] found on node [{node}]"
                )));
            }
        }
    }
    match EsException::first_suppressing_others(failures) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub fn cluster_reroute(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = read_request(req)?;
    req.finish_prepare()?;
    let svc = node.indices_service()?;
    let local = &node.local;
    let mut nodes = data_nodes(node);
    if !nodes.iter().any(|n| n.id == local.id) {
        nodes.push(local_data_node(node));
    }
    let mut info = cluster_info(svc, local)?;
    add_followers(node, svc, &mut info, &nodes)?;
    let mut cluster = vec![crate::local_node::wire_discovery_node(node)];
    cluster.extend(crate::node_fanout::followers(node).into_iter().map(|(n, _)| n));
    let allocation = Allocation {
        routing: Routing {
            local,
            indices: routing_indices(svc, &nodes)?,
            nodes,
            enable: svc.cluster_settings().allocation_enable(),
            limits: Limits::of(&svc.cluster_settings()),
            watermarks: node.settings.disk_watermarks,
            info,
            // ShardsAllocator.execute: debug decisions, enabling ignored
            include_yes: true,
            ignore_disable: true,
        },
        explain: r.explain,
        cluster,
    };
    verify_stale_primaries(&allocation, &r.commands)?;
    let mut explanations = Vec::new();
    let mut change: Option<(&Command, Change)> = None;
    for command in &r.commands {
        if let Some((changed, _)) = change {
            return Err(EsException::not_supported(format!(
                "an allocation command after the [{}] command, which changes the routing, is not supported yet",
                changed.name()
            )));
        }
        match allocation.execute(command)? {
            Outcome::Explained(decisions) => explanations.push(Explanation { command, decisions }),
            Outcome::Changes(decisions, c) => {
                change = Some((command, c));
                explanations.push(Explanation { command, decisions });
            }
        }
    }

    // the task's new state (AllocationService.reroute) is published unless
    // this is a dry run
    if !r.dry_run {
        match change.map(|(_, c)| c) {
            Some(Change::CancelPrimary { index, shard }) => {
                return Err(EsException::not_supported(format!(
                    "cancelling the allocation of started primary shard [{index}][{shard}] is not supported yet"
                )));
            }
            Some(Change::Move { index, shard }) => {
                return Err(EsException::not_supported(format!(
                    "moving shard [{index}][{shard}] to another node is not supported yet"
                )));
            }
            Some(Change::CancelReplica { index, shard, allocation_id }) => {
                crate::replica_allocation::reroute_with(node, |all| {
                    if let Some(s) = all.iter().find(|s| s.name() == index) {
                        s.cancel_replica(shard, &allocation_id);
                    }
                    Ok(())
                })?;
            }
            Some(Change::AllocateReplica { index, shard, copy, node_id }) => {
                crate::replica_allocation::reroute_with(node, |all| {
                    if let Some(s) = all.iter().find(|s| s.name() == index) {
                        // ExpectedShardSizeEstimator: a replica's is its
                        // primary's size
                        let size = crate::replica_allocation::primary_sizes(s).get(shard as usize).copied().unwrap_or(-1);
                        s.initialize_replica(shard, copy, &node_id, size);
                    }
                    Ok(())
                })?;
            }
            None => svc.publish_reroute()?,
        }
        // retry_failed: RoutingNodes.resetFailedCounter, then the
        // unassigned primaries the deciders allow are allocated
        svc.reroute_unassigned(r.retry_failed)?;
    }

    // ClusterRerouteResponse.toXContentChunked with ?metric=none
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.field_bool("acknowledged", true);
    if r.explain {
        b.start_array("explanations");
        for e in &explanations {
            b.start_object(None);
            b.field_str("command", e.command.name());
            e.command.parameters(&mut b);
            b.start_array("decisions");
            e.decisions.to_xcontent(&mut b);
            b.end_array();
            b.end_object();
        }
        b.end_array();
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(body: &str) -> Result<Vec<Command>, EsException> {
        let root = parse_prefix(body.as_bytes()).unwrap().0;
        let mut r = RerouteRequest::default();
        parse_body(&mut Cursor::new(&root), &mut r)?;
        Ok(r.commands)
    }

    #[test]
    fn parses_every_command() {
        let c = commands(
            r#"{"commands":[{"cancel":{"index":"i","shard":1,"node":"n","allow_primary":true}},
                {"move":{"index":"i","shard":"2","fromNode":"a","to_node":"b"}},
                {"allocate_replica":{"index":"i","shard":0,"node":"n"}},
                {"allocate_empty_primary":{"index":"i","shard":0,"node":"n","accept_data_loss":true}}]}"#,
        )
        .unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(c[0], Command::Cancel { index: "i".into(), shard: 1, node: "n".into(), allow_primary: true });
        assert_eq!(c[1], Command::Move { index: "i".into(), shard: 2, from_node: "a".into(), to_node: "b".into() });
    }

    #[test]
    fn rejects_malformed_commands() {
        let e = commands(r#"{"commands":[{"cancel":{"index":"i","node":"n"}}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:47] [cluster_reroute] failed to parse field [commands]");
        let e = commands(r#"{"commands":[{"allocate_replica":{"index":"i","shard":0}}]}"#).unwrap_err();
        assert!(e.reason.ends_with("failed to parse field [commands]"));
        let e = commands(r#"{"commands":[{"nope":{}}]}"#).unwrap_err();
        assert!(e.reason.ends_with("failed to parse field [commands]"));
    }
}
