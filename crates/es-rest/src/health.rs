// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestClusterHealthAction.java (fromRequest)
//   action/admin/cluster/health/ClusterHealthRequest.java (defaults)
//   action/admin/cluster/health/TransportClusterHealthAction.java
//     (getWaitCount, prepareResponse, executeHealth, sendResponse, clusterHealth)
//   action/admin/cluster/health/ClusterHealthResponse.java (toXContent, status)
//   cluster/health/ClusterStateHealth.java, ClusterIndexHealth.java, ClusterShardHealth.java
//   action/admin/cluster/stats/ClusterStatsLevel.java (of)
//   action/support/ActiveShardCount.java (enoughShardsActive)
//   action/support/IndicesOptions.java (lenientExpandHidden, strictExpand)
//   action/support/master/TransportMasterNodeAction.java (the elected
//     master runs the action a node of the cluster forwards)
//
// `GET /_cluster/health[/{index}]`, and the action as the elected master
// answers it for a node that joined it: every primary of an index of the
// cluster state is on this node and active (indices served read-only
// too); a replica is unassigned, or assigned to a data node that joined
// (initializing while it recovers from the primary, then started). A
// shard is green when every copy is active; nothing relocates or waits in
// the master's queue.
//
// The wait conditions are evaluated as the transport action evaluates
// them, against the indices as they are at each check; index creation and
// deletion are the only changes a check can observe here.

use std::time::{Duration, Instant};

use core_codec_lucene::java_hash::JavaHashSet;
use es_index::errors::EsException;
use es_index::settings::parse_active_shard_count;

use crate::action::Node;
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, Project};
use crate::http::Response;
use crate::json::{java_double, string};
use crate::rest::{java_parse_long, number_format, RestRequest};

/// ClusterHealthRequest.timeout / REST_MASTER_TIMEOUT_DEFAULT
const DEFAULT_TIMEOUT_MS: i64 = 30_000;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// IndicesOptions.LENIENT_EXPAND_OPEN_CLOSED_HIDDEN (lenientExpandHidden()),
/// ClusterHealthRequest's default.
const LENIENT_EXPAND_OPEN_CLOSED_HIDDEN: IndicesOptions = IndicesOptions {
    ignore_unavailable: true,
    ..IndicesOptions::STRICT_EXPAND_OPEN_CLOSED_HIDDEN
};

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED (strictExpand()), the check of
/// prepareResponse that every name of the request exists.
const STRICT_EXPAND_OPEN_CLOSED: IndicesOptions =
    IndicesOptions { include_hidden: false, ..IndicesOptions::STRICT_EXPAND_OPEN_CLOSED_HIDDEN };

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Status {
    Green = 0,
    Yellow = 1,
    Red = 2,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Green => "green",
            Status::Yellow => "yellow",
            Status::Red => "red",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Cluster,
    Indices,
    Shards,
}

struct HealthRequest {
    indices: Vec<String>,
    options: IndicesOptions,
    timeout_ms: i64,
    wait_for_status: Option<Status>,
    wait_for_no_relocating_shards: bool,
    wait_for_no_initializing_shards: bool,
    /// None = ActiveShardCount.NONE, Some(-1) = ALL
    wait_for_active_shards: Option<i32>,
    wait_for_nodes: String,
    level: Level,
}

/// One index of the cluster state as health sees it.
struct IndexShards {
    name: String,
    shards: u32,
    replicas: u32,
    /// the shards whose primary is not active (unassigned)
    unassigned_primaries: Vec<u32>,
    /// those whose inactive primary health is red
    red_primaries: Vec<u32>,
    /// by shard, its started replica copies (on other nodes); empty when
    /// none is assigned
    active_replicas: Vec<u32>,
    /// by shard, its initializing replica copies
    initializing_replicas: Vec<u32>,
}

impl IndexShards {
    fn status(&self) -> Status {
        (0..self.shards).map(|s| self.shard_status(s)).max().unwrap_or(Status::Green)
    }

    fn primary_active(&self, shard: u32) -> bool {
        !self.unassigned_primaries.contains(&shard)
    }

    /// ClusterShardHealth.getStatus of one shard: green when every copy
    /// is active
    fn shard_status(&self, shard: u32) -> Status {
        if self.red_primaries.contains(&shard) {
            Status::Red
        } else if !self.primary_active(shard) || self.active_replicas_of(shard) < self.replicas {
            Status::Yellow
        } else {
            Status::Green
        }
    }

    fn active_replicas_of(&self, shard: u32) -> u32 {
        self.active_replicas.get(shard as usize).copied().unwrap_or(0)
    }

    fn initializing_of(&self, shard: u32) -> u32 {
        self.initializing_replicas.get(shard as usize).copied().unwrap_or(0)
    }

    /// the active copies of one shard
    fn active_shards_of(&self, shard: u32) -> u32 {
        u32::from(self.primary_active(shard)) + self.active_replicas_of(shard)
    }

    /// the unassigned copies of one shard
    fn unassigned_of(&self, shard: u32) -> u32 {
        (self.replicas - self.active_replicas_of(shard) - self.initializing_of(shard)) + u32::from(!self.primary_active(shard))
    }

    fn active_primaries(&self) -> u64 {
        (self.shards as u64).saturating_sub(self.unassigned_primaries.len() as u64)
    }

    fn active_shards(&self) -> u64 {
        (0..self.shards).map(|s| self.active_shards_of(s) as u64).sum()
    }

    fn initializing(&self) -> u64 {
        (0..self.shards).map(|s| self.initializing_of(s) as u64).sum()
    }

    fn unassigned(&self) -> u64 {
        (0..self.shards).map(|s| self.unassigned_of(s) as u64).sum()
    }
}

/// ClusterStateHealth over the resolved indices.
struct StateHealth {
    status: Status,
    active_primary_shards: u64,
    active_shards: u64,
    initializing_shards: u64,
    unassigned_shards: u64,
    unassigned_primary_shards: u64,
    active_shards_percent: f64,
    indices: Vec<IndexShards>,
}

impl StateHealth {
    fn compute(indices: Vec<IndexShards>) -> StateHealth {
        let mut status = Status::Green;
        let (mut primaries, mut unassigned, mut unassigned_primaries, mut total) = (0u64, 0u64, 0u64, 0u64);
        let (mut active, mut initializing) = (0u64, 0u64);
        for i in &indices {
            primaries += i.active_primaries();
            active += i.active_shards();
            initializing += i.initializing();
            unassigned += i.unassigned();
            unassigned_primaries += i.unassigned_primaries.len() as u64;
            total += i.shards as u64 * (1 + i.replicas as u64);
            status = status.max(i.status());
        }
        // shortcut on green
        let active_shards_percent = if status == Status::Green { 100.0 } else { active as f64 / total as f64 * 100.0 };
        StateHealth {
            status,
            active_primary_shards: primaries,
            active_shards: active,
            initializing_shards: initializing,
            unassigned_shards: unassigned,
            unassigned_primary_shards: unassigned_primaries,
            active_shards_percent,
            indices,
        }
    }
}

fn enum_constant(class: &str, value: &str) -> EsException {
    EsException::illegal_argument(format!("No enum constant org.elasticsearch.{class}.{}", value.to_uppercase()))
}

/// RestClusterHealthAction.fromRequest, in its order of reading parameters.
fn from_request(req: &RestRequest) -> Result<HealthRequest, EsException> {
    let indices: Vec<String> = req
        .param("index")
        .map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    // the master node timeout: there is always a master here, so it only
    // needs to be valid
    if req.has_param("master_timeout") {
        req.param_as_time("master_timeout")?;
    }
    let options = IndicesOptions::from_request(req, LENIENT_EXPAND_OPEN_CLOSED_HIDDEN)?;
    req.param_as_bool("local", false)?;
    let timeout_ms = req.param_as_time("timeout")?.unwrap_or(DEFAULT_TIMEOUT_MS);
    let wait_for_status = match req.param("wait_for_status") {
        None => None,
        Some(s) => Some(match s.to_uppercase().as_str() {
            "GREEN" => Status::Green,
            "YELLOW" => Status::Yellow,
            "RED" => Status::Red,
            _ => return Err(enum_constant("cluster.health.ClusterHealthStatus", &s)),
        }),
    };
    let wait_for_no_relocating_shards = req.param_as_bool("wait_for_no_relocating_shards", false)?;
    let wait_for_no_initializing_shards = req.param_as_bool("wait_for_no_initializing_shards", false)?;
    if req.has_param("wait_for_relocating_shards") {
        return Err(EsException::illegal_argument(
            "wait_for_relocating_shards has been removed, use wait_for_no_relocating_shards [true/false] instead",
        ));
    }
    // ActiveShardCount.DEFAULT is NONE for this request
    let wait_for_active_shards = match req.param("wait_for_active_shards") {
        None => None,
        Some(s) => Some(parse_active_shard_count(&s)?).filter(|&n| n != 0),
    };
    let wait_for_nodes = req.param("wait_for_nodes").unwrap_or_default();
    if let Some(p) = req.param("wait_for_events") {
        // Priority: the master runs a task at this priority first; nothing
        // is ever pending here, so it completes at once
        if !matches!(p.to_uppercase().as_str(), "IMMEDIATE" | "URGENT" | "HIGH" | "NORMAL" | "LOW" | "LANGUID") {
            return Err(enum_constant("common.Priority", &p));
        }
    }
    let level = match req.param("level").as_deref() {
        None | Some("cluster") => Level::Cluster,
        Some("indices") => Level::Indices,
        Some("shards") => Level::Shards,
        Some(other) => {
            return Err(EsException::illegal_argument(format!(
                "level parameter must be one of [cluster] or [indices] or [shards] but was [{other}]"
            )))
        }
    };
    Ok(HealthRequest {
        indices,
        options,
        timeout_ms,
        wait_for_status,
        wait_for_no_relocating_shards,
        wait_for_no_initializing_shards,
        wait_for_active_shards,
        wait_for_nodes,
        level,
    })
}

/// TransportClusterHealthAction.getWaitCount
fn wait_count(r: &HealthRequest) -> usize {
    [
        r.wait_for_status.is_some(),
        r.wait_for_no_relocating_shards,
        r.wait_for_no_initializing_shards,
        r.wait_for_active_shards.is_some(),
        !r.wait_for_nodes.is_empty(),
        !r.indices.is_empty(),
    ]
    .iter()
    .filter(|&&b| b)
    .count()
}

/// UnassignedInfo.getNumberOfDelayedUnassigned: the unassigned copies of
/// the whole cluster whose allocation is delayed (a node left)
fn delayed_unassigned(node: &Node) -> u64 {
    let Some(indices) = &node.indices else { return 0 };
    indices
        .all()
        .iter()
        .map(|svc| svc.replica_copies().iter().flatten().filter(|c| c.unassigned().is_some_and(|u| u.delayed)).count() as u64)
        .sum()
}

/// Every index of the cluster state: hidden and closed ones included
/// (IndicesOptions.lenientExpandHidden).
fn all_indices(node: &Node) -> Vec<IndexShards> {
    let mut out: Vec<IndexShards> = Vec::new();
    if let Some(indices) = &node.indices {
        for svc in indices.all() {
            let primaries = svc.unassigned_primaries();
            let unassigned = |red: bool| -> Vec<u32> {
                (0..primaries.len() as u32)
                    .filter(|&s| primaries[s as usize].as_ref().is_some_and(|p| !red || p.inactive_health_red()))
                    .collect()
            };
            let copies = svc.replica_copies();
            let count = |started: bool| -> Vec<u32> {
                copies.iter().map(|c| c.iter().filter(|c| c.assigned().is_some_and(|a| a.started == started)).count() as u32).collect()
            };
            out.push(IndexShards {
                name: svc.name().to_string(),
                shards: svc.number_of_shards(),
                replicas: svc.number_of_replicas(),
                unassigned_primaries: unassigned(false),
                red_primaries: unassigned(true),
                active_replicas: count(true),
                initializing_replicas: count(false),
            });
        }
    }
    for (name, e) in &node.statics {
        out.push(IndexShards {
            name: name.clone(),
            shards: e.number_of_shards,
            replicas: e.replicas,
            unassigned_primaries: Vec::new(),
            red_primaries: Vec::new(),
            active_replicas: Vec::new(),
            initializing_replicas: Vec::new(),
        });
    }
    out
}

/// What the request's indices resolve to.
struct Resolution {
    /// clusterHealth's concrete indices (empty when they failed to resolve)
    indices: Vec<IndexShards>,
    /// clusterHealth found an index missing: the response is red
    not_found: bool,
    /// prepareResponse's strictExpand check: every name of the request
    /// exists (true for a request without names, which skips the check)
    all_found: bool,
}

fn is_index_not_found(e: &EsException) -> bool {
    e.error_type == "index_not_found_exception"
}

/// clusterHealth's concreteIndexNames under the request's options, and
/// prepareResponse's check under strictExpand: an index that is not found
/// turns the status red rather than failing the request.
fn resolve(node: &Node, r: &HealthRequest) -> Result<Resolution, EsException> {
    let mut all = all_indices(node);
    if node.indices.is_none() {
        // indices served read-only from a directory, named exactly
        let names = &r.indices;
        if names.is_empty() || names.iter().all(|n| n == "_all") {
            return Ok(Resolution { indices: all, not_found: false, all_found: true });
        }
        let mut out = Vec::new();
        let mut all_found = true;
        for name in names {
            if name.contains('*') || name.starts_with('-') || name.starts_with('<') || name == "_all" {
                return Err(EsException::not_supported(format!("index expression [{name}] is not supported yet")));
            }
            match all.iter().position(|i| &i.name == name) {
                Some(p) => out.push(all.swap_remove(p)),
                None => all_found = all_found && out.iter().any(|i: &IndexShards| &i.name == name),
            }
        }
        return Ok(Resolution { indices: out, not_found: false, all_found });
    }
    let project = Project::from_node(node)?;
    let (indices, not_found) = match concrete_index_names(&project, r.options, true, &r.indices) {
        Ok(names) => {
            let mut out = Vec::with_capacity(names.len());
            for name in names {
                if let Some(p) = all.iter().position(|i| i.name == name) {
                    out.push(all.swap_remove(p));
                }
            }
            (out, false)
        }
        Err(e) if is_index_not_found(&e) => (Vec::new(), true),
        Err(e) => return Err(e),
    };
    let all_found = if r.indices.is_empty() {
        true
    } else {
        match concrete_index_names(&project, STRICT_EXPAND_OPEN_CLOSED, true, &r.indices) {
            Ok(_) => true,
            Err(e) if is_index_not_found(&e) => false,
            Err(e) => return Err(e),
        }
    };
    Ok(Resolution { indices, not_found, all_found })
}

/// Integer.parseInt
fn parse_int(s: &str) -> Result<i64, EsException> {
    java_parse_long(s).filter(|v| i32::try_from(*v).is_ok()).ok_or_else(|| number_format(s))
}

/// prepareResponse's wait_for_nodes check against the cluster's nodes.
fn nodes_condition(expr: &str, nodes: usize) -> Result<bool, EsException> {
    let nodes = nodes as i64;
    let inner = |s: &str, prefix: usize| parse_int(&s[prefix..s.len() - 1]);
    Ok(if let Some(n) = expr.strip_prefix(">=") {
        nodes >= parse_int(n)?
    } else if expr.starts_with("ge(") {
        nodes >= inner(expr, 3)?
    } else if let Some(n) = expr.strip_prefix("<=") {
        nodes <= parse_int(n)?
    } else if expr.starts_with("le(") {
        nodes <= inner(expr, 3)?
    } else if let Some(n) = expr.strip_prefix('>') {
        nodes > parse_int(n)?
    } else if expr.starts_with("gt(") {
        nodes > inner(expr, 3)?
    } else if let Some(n) = expr.strip_prefix('<') {
        nodes < parse_int(n)?
    } else if expr.starts_with("lt(") {
        nodes < inner(expr, 3)?
    } else {
        nodes == parse_int(expr)?
    })
}

/// clusterHealth + prepareResponse: the health and how many conditions
/// hold (a name that does not exist turns the status red).
fn evaluate(node: &Node, r: &HealthRequest) -> Result<(StateHealth, Status, usize), EsException> {
    let Resolution { indices, not_found, all_found } = resolve(node, r)?;
    let health = StateHealth::compute(indices);
    let mut status = if not_found { Status::Red } else { health.status };
    let mut ready = 0;
    if r.wait_for_status.is_some_and(|w| status <= w) {
        ready += 1;
    }
    // nothing relocates or initializes
    ready += r.wait_for_no_relocating_shards as usize + r.wait_for_no_initializing_shards as usize;
    if let Some(n) = r.wait_for_active_shards {
        let ok = if n == -1 { health.unassigned_shards == 0 } else { n as u64 <= health.active_shards };
        ready += ok as usize;
    }
    if !r.indices.is_empty() {
        if all_found {
            ready += 1;
        } else {
            status = Status::Red;
        }
    }
    if !r.wait_for_nodes.is_empty() && nodes_condition(&r.wait_for_nodes, crate::coordinator::node_counts(node).0)? {
        ready += 1;
    }
    Ok((health, status, ready))
}

/// ClusterHealthResponse of a request with no index and no wait
/// condition: what RestHealthAction tabulates.
pub(crate) struct ClusterHealthSummary {
    pub status: &'static str,
    pub active_primary_shards: u64,
    pub active_shards: u64,
    pub initializing_shards: u64,
    pub unassigned_shards: u64,
    pub active_shards_percent: f64,
}

pub(crate) fn cluster_health_summary(node: &Node) -> ClusterHealthSummary {
    let health = StateHealth::compute(all_indices(node));
    ClusterHealthSummary {
        status: health.status.name(),
        active_primary_shards: health.active_primary_shards,
        active_shards: health.active_shards,
        initializing_shards: health.initializing_shards,
        unassigned_shards: health.unassigned_shards,
        active_shards_percent: health.active_shards_percent,
    }
}

/// String.format("%1.1f", v): HALF_UP on the exact value of the double.
fn format_one_decimal(v: f64) -> String {
    let tenths = v * 10.0;
    // a tie is exact only for values with a .x5 part a double holds exactly
    if (tenths - tenths.trunc()).abs() == 0.5 {
        let r = (tenths.abs().ceil() * tenths.signum()) / 10.0;
        return format!("{r:.1}");
    }
    format!("{v:.1}")
}

fn render(node: &Node, req: &RestRequest, r: &HealthRequest, health: &StateHealth, status: Status, timed_out: bool) -> String {
    let human = req.human();
    let (nodes, data_nodes) = crate::coordinator::node_counts(node);
    let mut s = format!(
        concat!(
            r#"{{"cluster_name":{},"status":"{}","timed_out":{},"number_of_nodes":{},"number_of_data_nodes":{},"#,
            r#""active_primary_shards":{},"active_shards":{},"relocating_shards":0,"initializing_shards":{},"#,
            r#""unassigned_shards":{},"unassigned_primary_shards":{},"delayed_unassigned_shards":{},"#,
            r#""number_of_pending_tasks":0,"number_of_in_flight_fetch":0,"#
        ),
        string(&node.settings.cluster_name),
        status.name(),
        timed_out,
        nodes,
        data_nodes,
        health.active_primary_shards,
        health.active_shards,
        health.initializing_shards,
        health.unassigned_shards,
        health.unassigned_primary_shards,
        delayed_unassigned(node),
    );
    if human {
        s.push_str(r#""task_max_waiting_in_queue":"0s","#);
    }
    s.push_str(r#""task_max_waiting_in_queue_millis":0,"#);
    if human {
        s.push_str(&format!(r#""active_shards_percent":"{}%","#, format_one_decimal(health.active_shards_percent)));
    }
    s.push_str(&format!(r#""active_shards_percent_as_number":{}"#, java_double(health.active_shards_percent)));
    if r.level != Level::Cluster {
        // ClusterStateHealth keeps its indices in a java.util.HashMap. Its
        // insertion order (the project's index iteration order) is not
        // stable in Elasticsearch, so names that share a bucket come in
        // name order here, one of the orders Elasticsearch produces.
        let mut names: Vec<&str> = health.indices.iter().map(|i| i.name.as_str()).collect();
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let mut set = JavaHashSet::new();
        for n in &names {
            set.insert(n);
        }
        s.push_str(r#","indices":{"#);
        let mut first = true;
        for name in set.iter() {
            let i = health.indices.iter().find(|i| i.name == name).expect("inserted");
            if !first {
                s.push(',');
            }
            first = false;
            s.push_str(&format!(
                concat!(
                    r#"{}:{{"status":"{}","number_of_shards":{},"number_of_replicas":{},"active_primary_shards":{},"#,
                    r#""active_shards":{},"relocating_shards":0,"initializing_shards":{},"unassigned_shards":{},"#,
                    r#""unassigned_primary_shards":{}"#
                ),
                string(&i.name),
                i.status().name(),
                i.shards,
                i.replicas,
                i.active_primaries(),
                i.active_shards(),
                i.initializing(),
                i.unassigned(),
                i.unassigned_primaries.len(),
            ));
            if r.level == Level::Shards {
                s.push_str(r#","shards":{"#);
                for shard in 0..i.shards {
                    if shard > 0 {
                        s.push(',');
                    }
                    s.push_str(&format!(
                        concat!(
                            r#""{}":{{"status":"{}","primary_active":{},"active_shards":{},"relocating_shards":0,"#,
                            r#""initializing_shards":{},"unassigned_shards":{},"unassigned_primary_shards":{}}}"#
                        ),
                        shard,
                        i.shard_status(shard).name(),
                        i.primary_active(shard),
                        i.active_shards_of(shard),
                        i.initializing_of(shard),
                        i.unassigned_of(shard),
                        u32::from(!i.primary_active(shard)),
                    ));
                }
                s.push('}');
            }
            s.push('}');
        }
        s.push('}');
    }
    s.push('}');
    s
}

/// RestClusterHealthAction + TransportClusterHealthAction.executeHealth.
pub fn cluster_health(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let r = from_request(req)?;
    req.finish_prepare()?;
    let (health, status, timed_out) = execute_health(node, &r)?;
    let body = render(node, req, &r, &health, status, timed_out);
    // ClusterHealthResponse.status: 408 when timed out
    Ok(Response::json(if timed_out { 408 } else { 200 }, body))
}

/// executeHealth: the health once every wait condition holds or the
/// timeout passes (whether it did)
fn execute_health(node: &Node, r: &HealthRequest) -> Result<(StateHealth, Status, bool), EsException> {
    let waits = wait_count(r);
    let (health, status, ready) = evaluate(node, r)?;
    if r.timeout_ms == 0 || ready == waits {
        return Ok((health, status, ready != waits));
    }
    // a negative timeout waits without a deadline
    let deadline = (r.timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(r.timeout_ms as u64));
    loop {
        let now = Instant::now();
        if let Some(d) = deadline {
            if now >= d {
                let (health, status, _) = evaluate(node, r)?;
                return Ok((health, status, true));
            }
            std::thread::sleep(POLL_INTERVAL.min(d - now));
        } else {
            std::thread::sleep(POLL_INTERVAL);
        }
        let (health, status, ready) = evaluate(node, r)?;
        if ready == waits {
            return Ok((health, status, false));
        }
    }
}

/// TimeValue.millis()
fn millis(t: &es_index::rollover::TimeValue) -> i64 {
    (t.duration as i128 * t.nanos_per_unit / 1_000_000) as i64
}

fn status_of(value: u8) -> Result<Status, EsException> {
    match value {
        0 => Ok(Status::Green),
        1 => Ok(Status::Yellow),
        2 => Ok(Status::Red),
        v => Err(EsException::illegal_argument(format!("No cluster health status for value [{v}]"))),
    }
}

/// The action as the elected master runs it for a node of the cluster:
/// the forwarded ClusterHealthRequest, answered with the
/// ClusterHealthResponse (every index's and shard's health; the node that
/// asked renders the level)
pub fn transport_handler(node: std::sync::Arc<Node>) -> es_transport::server::RequestHandler {
    use es_transport::cluster_health::{ClusterHealthRequest, ClusterHealthResponse, IndexHealth, ShardHealth};
    use es_transport::exception::{from_es_exception, WireException};
    std::sync::Arc::new(move |body: &[u8], version| {
        let request = ClusterHealthRequest::read(body, version).map_err(|e| WireException::illegal_state(e.0))?;
        let wire = |e: EsException| from_es_exception(&e);
        let r = HealthRequest {
            indices: request.indices.clone(),
            options: crate::cluster_state::indices_options_from_wire(&request.indices_options).map_err(wire)?,
            timeout_ms: millis(&request.timeout),
            wait_for_status: request.wait_for_status.map(status_of).transpose().map_err(wire)?,
            wait_for_no_relocating_shards: request.wait_for_no_relocating_shards,
            wait_for_no_initializing_shards: request.wait_for_no_initializing_shards,
            // ActiveShardCount: NONE (or DEFAULT, which the request never
            // carries) waits for nothing
            wait_for_active_shards: match request.wait_for_active_shards {
                0 | -2 => None,
                n => Some(n),
            },
            wait_for_nodes: request.wait_for_nodes.clone(),
            level: Level::Shards,
        };
        let (health, status, timed_out) = execute_health(&node, &r).map_err(wire)?;
        let (nodes, data_nodes) = crate::coordinator::node_counts(&node);
        let n = |v: u64| v as i32;
        let response = ClusterHealthResponse {
            cluster_name: node.settings.cluster_name.clone(),
            status: status as u8,
            active_primary_shards: n(health.active_primary_shards),
            active_shards: n(health.active_shards),
            relocating_shards: 0,
            initializing_shards: n(health.initializing_shards),
            unassigned_shards: n(health.unassigned_shards),
            number_of_nodes: nodes as i32,
            number_of_data_nodes: data_nodes as i32,
            state_status: health.status as u8,
            indices: health
                .indices
                .iter()
                .map(|i| IndexHealth {
                    index: i.name.clone(),
                    number_of_shards: i.shards as i32,
                    number_of_replicas: i.replicas as i32,
                    active_primary_shards: n(i.active_primaries()),
                    active_shards: n(i.active_shards()),
                    relocating_shards: 0,
                    initializing_shards: n(i.initializing()),
                    unassigned_shards: n(i.unassigned()),
                    status: i.status() as u8,
                    shards: (0..i.shards)
                        .map(|shard| ShardHealth {
                            shard_id: shard as i32,
                            status: i.shard_status(shard) as u8,
                            active_shards: i.active_shards_of(shard) as i32,
                            relocating_shards: 0,
                            initializing_shards: i.initializing_of(shard) as i32,
                            unassigned_shards: i.unassigned_of(shard) as i32,
                            primary_active: i.primary_active(shard),
                            unassigned_primary_shards: i32::from(!i.primary_active(shard)),
                        })
                        .collect(),
                    unassigned_primary_shards: i.unassigned_primaries.len() as i32,
                })
                .collect(),
            active_shards_percent: health.active_shards_percent,
            unassigned_primary_shards: n(health.unassigned_primary_shards),
            number_of_pending_tasks: 0,
            timed_out,
            number_of_in_flight_fetch: 0,
            delayed_unassigned_shards: delayed_unassigned(&node) as i32,
            // MasterService.getMaxTaskWaitTime with no task waiting
            task_max_waiting_time: es_index::rollover::TimeValue { duration: 0, nanos_per_unit: 1_000_000 },
        };
        let mut out = es_codec::stream::StreamOut::new();
        response.write(&mut out);
        Ok(out.into_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_round_half_up() {
        assert_eq!(format_one_decimal(100.0), "100.0");
        assert_eq!(format_one_decimal(12.25), "12.3");
        assert_eq!(format_one_decimal(12.75), "12.8");
        assert_eq!(format_one_decimal(66.66666666666666), "66.7");
        assert_eq!(format_one_decimal(50.0), "50.0");
    }

    #[test]
    fn node_conditions_follow_prepare_response() {
        assert!(nodes_condition("1", 1).unwrap());
        assert!(!nodes_condition("2", 1).unwrap() && nodes_condition("2", 2).unwrap());
        assert!(nodes_condition(">=1", 1).unwrap() && nodes_condition("ge(1)", 1).unwrap());
        assert!(!nodes_condition(">1", 1).unwrap() && nodes_condition("lt(2)", 1).unwrap());
        assert_eq!(nodes_condition("x", 1).unwrap_err().reason, "For input string: \"x\"");
    }
}
