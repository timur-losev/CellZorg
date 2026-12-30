// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   health/{RestGetHealthAction, GetHealthAction (Response.toXContentChunked), HealthService (getHealth),
//     HealthIndicatorService (createIndicator), HealthIndicatorResult, HealthIndicatorImpact, Diagnosis,
//     HealthStatus, ImpactArea}.java, health/node/HealthIndicatorDisplayValues.java
//   cluster/coordination/{StableMasterHealthIndicatorService, CoordinationDiagnosticsService
//     (getMasterIsStableResult, getDetails), MasterHistory}.java
//   snapshots/RepositoryIntegrityHealthIndicatorService.java (calculate,
//     RepositoryHealthAnalyzer), health/node/tracker/RepositoriesHealthTracker.java
//   health/node/DiskHealthIndicatorService.java, health/node/tracker/DiskHealthTracker.java,
//     health/metadata/HealthMetadata.java (Disk.getFreeBytes)
//   health/node/ShardsCapacityHealthIndicatorService.java, indices/ShardLimitValidator.java (LimitGroup)
//   reservedstate/service/FileSettingsService.java (FileSettingsHealthIndicatorService)
//   cluster/routing/allocation/shards/{ShardsAvailabilityHealthIndicatorService,
//     StatefulShardsAvailabilityHealthIndicatorService}.java, cluster/routing/UnassignedInfo.java (Reason)
//   cluster/routing/allocation/DataTier.java (parseTierList), common/ReferenceDocs.java,
//   node/NodeConstruction.java (the indicators' order)
// and modules/data-streams/src/main/java/org/elasticsearch/datastreams/lifecycle/health/
//   DataStreamLifecycleHealthIndicatorService.java,
// modules/health-shards-availability/src/main/java/org/elasticsearch/health/plugin/ShardsAvailabilityPlugin.java
//
// GET /_health_report[/{indicator}] on a single node, which is the master,
// the health node and the only data node:
//
// * master_is_stable, the preflight indicator, is green: this node has
//   been the master since it started, the only one in its history;
// * repository_integrity: the registered repositories, as this node finds
//   them and as the other nodes report them to it, the health node
//   (health_node.rs);
// * disk: Elasticsearch's nodes report their disk health to the health
//   node every `health.reporting.local.monitor.interval` (30s), and so do
//   the nodes joined to this one; this node reads its own at the request,
//   the report its monitor would send next (DIVERGENCES D-0060);
// * shards_capacity: the shard limit groups over this one data node;
// * file_settings: this node runs no file-based settings service
//   (D-0060);
// * data_stream_lifecycle: this node runs no data stream lifecycle
//   service, so the health node never receives its health info (D-0060);
// * shards_availability: every primary is started here, every replica
//   copy unassigned. A replica is diagnosed by the allocation explain
//   port, over the server's deciders; the default distribution's x-pack
//   data tier decider is not among them (DIVERGENCES D-0058), so an index
//   with a tier preference gets the diagnosis Elasticsearch gives when no
//   node of the tier says YES (D-0061).
//
// The default distribution adds x-pack indicators (cluster_state_encryption,
// slm, ilm, dlm_frozen_transitions) this repository may not port: they are
// not listed (DIVERGENCES D-0061).
//
// The indicators' settings (health.shards_availability.*_buffer_time,
// health.shard_capacity.unhealthy_threshold.*,
// cluster.max_shards_per_node.frozen) cannot be set here: their defaults
// apply.

use std::collections::{BTreeMap, BTreeSet};

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
use es_index::errors::EsException;
use es_index::indices::{IndicesService, ReplicaCopy, UnassignedReplica};
use es_index::stats::XContentBuilder;
use serde_json::Value;

use crate::action::Node;
use crate::allocation_explain::{HealthDecisions, HealthNodeResult, HealthRouting};
use crate::http::Response;
use crate::rest::RestRequest;

/// HealthService.HEALTH_API_ID_PREFIX
const HEALTH_API_ID_PREFIX: &str = "elasticsearch:health:";

/// ShardsAvailabilityHealthIndicatorService.REPLICA_INACTIVE_BUFFER_TIME
/// default (every primary is active here: the primaries' buffer never
/// applies)
const REPLICA_INACTIVE_BUFFER_MILLIS: i64 = 25_000;
/// health.shard_capacity.unhealthy_threshold.{yellow,red}: the health
/// metadata's, which cannot be set here
const SHARD_CAPACITY_THRESHOLD_YELLOW: i64 = crate::health_metadata::SHARD_CAPACITY_UNHEALTHY_THRESHOLD_YELLOW as i64;
const SHARD_CAPACITY_THRESHOLD_RED: i64 = crate::health_metadata::SHARD_CAPACITY_UNHEALTHY_THRESHOLD_RED as i64;

/// ReferenceDocs.CLUSTER_SHARD_LIMIT as a 9.6 release renders it
const CLUSTER_SHARD_LIMIT_DOCS: &str = "https://www.elastic.co/docs/reference/elasticsearch/configuration-reference/\
                                        miscellaneous-cluster-settings?version=9.6#cluster-shard-limit";

// ------------------------------------------------------------ the model

/// HealthStatus, in the order of its values
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HealthStatus {
    Green,
    Unknown,
    Yellow,
    Red,
}

impl HealthStatus {
    const VALUES: [HealthStatus; 4] = [HealthStatus::Green, HealthStatus::Unknown, HealthStatus::Yellow, HealthStatus::Red];

    fn x_content_value(self) -> &'static str {
        match self {
            HealthStatus::Green => "green",
            HealthStatus::Unknown => "unknown",
            HealthStatus::Yellow => "yellow",
            HealthStatus::Red => "red",
        }
    }

    fn indicates_health_problem(self) -> bool {
        self > HealthStatus::Unknown
    }

    /// HealthStatus.writeTo's byte value
    pub(crate) fn value(self) -> u8 {
        self as u8
    }

    /// HealthStatus.from
    fn from_value(value: u8) -> HealthStatus {
        match value {
            0 => HealthStatus::Green,
            2 => HealthStatus::Yellow,
            3 => HealthStatus::Red,
            _ => HealthStatus::Unknown,
        }
    }
}

/// ImpactArea
#[derive(Clone, Copy, Debug)]
enum ImpactArea {
    Search,
    Ingest,
    Backup,
    DeploymentManagement,
}

impl ImpactArea {
    fn display_value(self) -> &'static str {
        match self {
            ImpactArea::Search => "search",
            ImpactArea::Ingest => "ingest",
            ImpactArea::Backup => "backup",
            ImpactArea::DeploymentManagement => "deployment_management",
        }
    }
}

/// HealthIndicatorImpact
#[derive(Debug)]
struct Impact {
    indicator: &'static str,
    id: &'static str,
    severity: i64,
    description: String,
    areas: &'static [ImpactArea],
}

/// Diagnosis.Definition
#[derive(Clone, Debug, PartialEq, Eq)]
struct Definition {
    indicator: &'static str,
    id: String,
    cause: String,
    action: String,
    help_url: String,
}

impl Definition {
    fn new(indicator: &'static str, id: impl Into<String>, cause: impl Into<String>, action: impl Into<String>, help_url: &str) -> Self {
        Definition { indicator, id: id.into(), cause: cause.into(), action: action.into(), help_url: help_url.to_string() }
    }

    fn unique_id(&self) -> String {
        format!("{HEALTH_API_ID_PREFIX}{}:diagnosis:{}", self.indicator, self.id)
    }

    /// The record's hashCode: its components' hash codes combined as
    /// 31 * h + hash, in declaration order (what orders it in a HashMap).
    fn hash_code(&self) -> i32 {
        [self.indicator, &self.id, &self.cause, &self.action, &self.help_url]
            .iter()
            .fold(0i32, |h, s| h.wrapping_mul(31).wrapping_add(string_hash_code(s)))
    }
}

/// Diagnosis.Resource
#[derive(Debug)]
enum Resource {
    Indices(Vec<String>),
    /// the nodes' id and name
    Nodes(Vec<(String, String)>),
    SnapshotRepositories(Vec<String>),
}

/// Diagnosis
#[derive(Debug)]
struct Diagnosis {
    definition: Definition,
    resources: Vec<Resource>,
}

/// HealthIndicatorResult
#[derive(Debug)]
struct IndicatorResult {
    name: &'static str,
    status: HealthStatus,
    symptom: String,
    /// the details object, rendered (None: HealthIndicatorDetails.EMPTY)
    details: Option<String>,
    impacts: Vec<Impact>,
    diagnosis: Vec<Diagnosis>,
}

/// HealthIndicatorService.createIndicator: the three most severe impacts
fn create_indicator(
    name: &'static str,
    status: HealthStatus,
    symptom: impl Into<String>,
    details: Option<String>,
    mut impacts: Vec<Impact>,
    diagnosis: Vec<Diagnosis>,
) -> IndicatorResult {
    // a stable sort, as Stream.sorted is on an ordered stream
    impacts.sort_by_key(|i| i.severity);
    impacts.truncate(3);
    IndicatorResult { name, status, symptom: symptom.into(), details, impacts, diagnosis }
}

/// A details object built by `f`.
fn details(f: impl FnOnce(&mut XContentBuilder)) -> Option<String> {
    let mut b = XContentBuilder::new(false);
    b.start_object(None);
    f(&mut b);
    b.end_object();
    Some(b.into_string())
}

impl IndicatorResult {
    /// HealthIndicatorResult.toXContentChunked
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.start_object(Some(self.name));
        b.field_str("status", self.status.x_content_value());
        b.field_str("symptom", &self.symptom);
        if let Some(d) = &self.details {
            b.field_raw("details", d);
        }
        if !self.impacts.is_empty() {
            b.start_array("impacts");
            for i in &self.impacts {
                b.start_object(None);
                b.field_str("id", &format!("{HEALTH_API_ID_PREFIX}{}:impact:{}", i.indicator, i.id));
                b.field_i64("severity", i.severity);
                b.field_str("description", &i.description);
                b.start_array("impact_areas");
                for a in i.areas {
                    b.value_str(a.display_value());
                }
                b.end_array();
                b.end_object();
            }
            b.end_array();
        }
        if !self.diagnosis.is_empty() {
            b.start_array("diagnosis");
            for d in &self.diagnosis {
                b.start_object(None);
                b.field_str("id", &d.definition.unique_id());
                b.field_str("cause", &d.definition.cause);
                b.field_str("action", &d.definition.action);
                b.field_str("help_url", &d.definition.help_url);
                if !d.resources.is_empty() {
                    b.start_object(Some("affected_resources"));
                    for r in &d.resources {
                        match r {
                            Resource::SnapshotRepositories(values) => {
                                b.start_array("snapshot_repositories");
                                for v in values {
                                    b.value_str(v);
                                }
                                b.end_array();
                            }
                            Resource::Indices(values) => {
                                b.start_array("indices");
                                for v in values {
                                    b.value_str(v);
                                }
                                b.end_array();
                            }
                            Resource::Nodes(nodes) => {
                                b.start_array("nodes");
                                for (id, name) in nodes {
                                    b.start_object(None);
                                    b.field_str("id", id);
                                    b.field_str("name", name);
                                    b.end_object();
                                }
                                b.end_array();
                            }
                        }
                    }
                    b.end_object();
                }
                b.end_object();
            }
            b.end_array();
        }
        b.end_object();
    }
}

// ------------------------------------------------------------ display values

fn indices_noun(count: usize) -> &'static str {
    if count == 1 { "index" } else { "indices" }
}

fn are(count: usize) -> &'static str {
    if count == 1 { "is" } else { "are" }
}

fn these(count: usize) -> &'static str {
    if count == 1 { "this" } else { "these" }
}

fn regular_noun(noun: &str, count: usize) -> String {
    if count == 1 { noun.to_string() } else { format!("{noun}s") }
}

fn regular_verb(verb: &str, count: usize) -> String {
    if count == 1 { format!("{verb}s") } else { verb.to_string() }
}

/// IndexMetadata.priority (index.priority, 1 by default); -1 for an index
/// the metadata does not hold
fn index_priority(svc: &IndicesService, name: &str) -> i32 {
    let text = match svc.get(name) {
        Some(index) => index.setting_text("index.priority"),
        None => match svc.foreign().get(name) {
            Some(f) => f.metadata.pointer("/settings/index.priority").and_then(Value::as_str).map(str::to_string),
            None => return -1,
        },
    };
    text.and_then(|t| t.parse().ok()).unwrap_or(1)
}

/// indicesComparatorByPriorityAndProjectIndex: the higher index.priority
/// first, then by name
fn sorted_by_priority(svc: &IndicesService, indices: &BTreeSet<String>) -> Vec<String> {
    let mut v: Vec<(i32, &String)> = indices.iter().map(|n| (index_priority(svc, n), n)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    v.into_iter().map(|(_, n)| n.clone()).collect()
}

/// getTruncatedProjectIndices: the first ten, sorted by priority
fn truncated_indices(svc: &IndicesService, indices: &BTreeSet<String>) -> String {
    let sorted = sorted_by_priority(svc, indices);
    let mut s = sorted.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    if indices.len() > 10 {
        s.push_str(", ...");
    }
    s
}

/// An index resource: the indices sorted by priority, at most `size`
fn index_resource(svc: &IndicesService, indices: &BTreeSet<String>, size: usize) -> Resource {
    Resource::Indices(sorted_by_priority(svc, indices).into_iter().take(size).collect())
}

// ------------------------------------------------------------ master_is_stable

/// StableMasterHealthIndicatorService over CoordinationDiagnosticsService:
/// this node has been the master since it started, and its master history
/// holds it alone.
fn master_is_stable(node: &Node, verbose: bool) -> IndicatorResult {
    let details = verbose.then(|| {
        details(|b| {
            b.start_object(Some("current_master"));
            b.field_str("node_id", &node.local.id);
            b.field_str("name", &node.local.name);
            b.end_object();
            b.start_array("recent_masters");
            b.start_object(None);
            b.field_str("node_id", &node.local.id);
            b.field_str("name", &node.local.name);
            b.end_object();
            b.end_array();
        })
    });
    create_indicator(
        "master_is_stable",
        HealthStatus::Green,
        "The cluster has a stable master node",
        details.flatten(),
        Vec::new(),
        Vec::new(),
    )
}

// ------------------------------------------------------------ repository_integrity

/// RepositoryIntegrityHealthIndicatorService.calculate: the registered
/// repositories, corrupted ones from their generation, unknown and invalid
/// ones as this node (the only one reporting repository health) finds them
/// (RepositoriesHealthTracker): a type it does not implement is unknown, an
/// fs repository it cannot create is invalid.
fn repository_integrity(node: &Node, svc: &IndicesService, verbose: bool, size: usize) -> Result<IndicatorResult, EsException> {
    const NAME: &str = "repository_integrity";
    const HELP_URL: &str = "https://ela.st/fix-repository-integrity";
    let repos = svc.repositories()?;
    if repos.is_empty() {
        return Ok(create_indicator(NAME, HealthStatus::Green, "No snapshot repositories configured.", None, Vec::new(), Vec::new()));
    }
    let corrupted: Vec<String> = repos
        .iter()
        .filter(|r| r.generation == es_index::repositories_metadata::CORRUPTED_REPO_GEN)
        .map(|r| r.name.clone())
        .collect();
    // RepositoryHealthAnalyzer: the repositories health information of
    // every node, this one's and what the others sent the health node
    let mut by_node = vec![(node.local.id.clone(), crate::health_node::local_repositories_health(node)?)];
    by_node.extend(crate::health_node::repositories_info_by_node(node));
    let names: BTreeMap<String, String> =
        crate::node_fanout::followers(node).into_iter().map(|(n, _)| (n.id.clone(), n.name.clone())).collect();
    let name_of = |id: &str| if id == node.local.id { Some(node.local.name.clone()) } else { names.get(id).cloned() };
    let mut unknown = BTreeSet::new();
    let mut invalid = BTreeSet::new();
    let mut nodes_with_unknown = Vec::new();
    let mut nodes_with_invalid = Vec::new();
    for (id, info) in &by_node {
        // a node no longer in the cluster is not resolved
        let Some(name) = name_of(id) else { continue };
        unknown.extend(info.unknown.iter().cloned());
        if !info.unknown.is_empty() {
            nodes_with_unknown.push((id.clone(), name.clone()));
        }
        invalid.extend(info.invalid.iter().cloned());
        if !info.invalid.is_empty() {
            nodes_with_invalid.push((id.clone(), name));
        }
    }
    // DISCOVERY_NODE_COMPARATOR: by name, then id
    for nodes in [&mut nodes_with_unknown, &mut nodes_with_invalid] {
        nodes.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        nodes.truncate(size);
    }
    let status = if corrupted.is_empty() && unknown.is_empty() && invalid.is_empty() { HealthStatus::Green } else { HealthStatus::Yellow };
    let symptom = if status == HealthStatus::Green {
        "All repositories are healthy.".to_string()
    } else {
        let part = |kind: &str, n: usize| {
            (n > 0).then(|| format!("[{n}] {kind} snapshot repositor{}", if n > 1 { "ies" } else { "y" }))
        };
        let parts: Vec<String> =
            [part("corrupted", corrupted.len()), part("unknown", unknown.len()), part("invalid", invalid.len())].into_iter().flatten().collect();
        format!("Detected {}.", parts.join(", and "))
    };
    let details = verbose.then(|| {
        // a HashMap of the counts (and the first corrupted names)
        let total = repos.len().to_string();
        let corrupted_count = corrupted.len().to_string();
        let corrupted_names = format!("[{}]", corrupted.iter().take(10).map(|n| crate::json::string(n)).collect::<Vec<_>>().join(","));
        let unknown_count = unknown.len().to_string();
        let invalid_count = invalid.len().to_string();
        let mut members: Vec<(&str, &str)> = vec![("total_repositories", &total)];
        if status != HealthStatus::Green {
            members.extend([
                ("corrupted_repositories", corrupted_count.as_str()),
                ("corrupted", corrupted_names.as_str()),
                ("unknown_repositories", unknown_count.as_str()),
                ("invalid_repositories", invalid_count.as_str()),
            ]);
        }
        let keys: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
        let body: Vec<String> = core_codec_lucene::java_hash::hash_map_order(&keys)
            .into_iter()
            .map(|i| format!("{}:{}", crate::json::string(members[i].0), members[i].1))
            .collect();
        format!("{{{}}}", body.join(","))
    });
    let impacts = if status == HealthStatus::Green {
        Vec::new()
    } else {
        vec![Impact {
            indicator: NAME,
            id: "backups_at_risk",
            severity: 2,
            description: "Data in the affected snapshot repositories may be lost and cannot be restored.".into(),
            areas: &[ImpactArea::Backup],
        }]
    };
    let mut diagnosis = Vec::new();
    if verbose {
        if !corrupted.is_empty() {
            diagnosis.push(Diagnosis {
                definition: Definition::new(
                    NAME,
                    "corrupt_repo_integrity",
                    "Multiple clusters are writing to the same repository.",
                    "Remove the repository from the other cluster(s), or mark it as read-only in the other cluster(s), and then re-add the repository to this cluster.",
                    HELP_URL,
                ),
                resources: vec![Resource::SnapshotRepositories(corrupted.iter().take(size).cloned().collect())],
            });
        }
        if !unknown.is_empty() {
            diagnosis.push(Diagnosis {
                definition: Definition::new(
                    NAME,
                    "unknown_repository",
                    "The repository uses an unknown type.",
                    "Ensure that all required plugins are installed on the affected nodes.",
                    HELP_URL,
                ),
                resources: vec![
                    Resource::SnapshotRepositories(unknown.iter().take(size).cloned().collect()),
                    Resource::Nodes(nodes_with_unknown.clone()),
                ],
            });
        }
        if !invalid.is_empty() {
            diagnosis.push(Diagnosis {
                definition: Definition::new(
                    NAME,
                    "invalid_repository",
                    "An exception occurred while trying to initialize the repository.",
                    "Make sure all nodes in the cluster are in sync with each other.Refer to the nodes\u{2019} logs for detailed information on why the repository initialization failed.",
                    HELP_URL,
                ),
                resources: vec![
                    Resource::SnapshotRepositories(invalid.iter().take(size).cloned().collect()),
                    Resource::Nodes(nodes_with_invalid.clone()),
                ],
            });
        }
    }
    Ok(create_indicator(NAME, status, symptom, details, impacts, diagnosis))
}

// ------------------------------------------------------------ disk

/// DiskHealthTracker.determineCurrentHealth for this node: its least
/// available data path against the watermarks (no shard relocates here).
pub(crate) fn node_disk_health(node: &Node, svc: &IndicesService) -> (HealthStatus, Option<i32>) {
    use es_transport::health_info::{
        CAUSE_NODE_HAS_NO_DISK_STATS, CAUSE_NODE_OVER_HIGH_THRESHOLD, CAUSE_NODE_OVER_THE_FLOOD_STAGE_THRESHOLD,
    };
    let path = std::path::absolute(svc.data_path()).unwrap_or_else(|_| svc.data_path().to_path_buf());
    let Some(usage) = crate::fs_probe::fs_info(&path).filter(|fs| fs.total >= 0) else {
        return (HealthStatus::Unknown, Some(CAUSE_NODE_HAS_NO_DISK_STATS));
    };
    let w = &node.settings.disk_watermarks;
    if usage.available < w.flood_stage.free_bytes_threshold(usage.total) {
        (HealthStatus::Red, Some(CAUSE_NODE_OVER_THE_FLOOD_STAGE_THRESHOLD))
    } else if usage.available < w.high.free_bytes_threshold(usage.total) {
        // a data node with no relocating shard (no shard relocates here)
        (HealthStatus::Yellow, Some(CAUSE_NODE_OVER_HIGH_THRESHOLD))
    } else {
        (HealthStatus::Green, None)
    }
}

/// A node of the cluster as DiskHealthAnalyzer reads it: its disk health
/// info (None when the health node holds none for it) and the indices with
/// a shard copy on it (RoutingNode.copyIndices).
struct NodeDisk {
    id: String,
    name: String,
    roles: Vec<String>,
    health: Option<HealthStatus>,
    indices: BTreeSet<String>,
}

impl NodeDisk {
    fn can_contain_data(&self) -> bool {
        self.roles.iter().any(|r| role_can_contain_data(r))
    }
}

/// The cluster's nodes with their disk health info: this node's from its
/// own disk, each other node's as it sent it to this node, the health node
/// (health_node.rs)
fn nodes_disk(node: &Node, svc: &IndicesService) -> Vec<NodeDisk> {
    let mut local_indices = BTreeSet::new();
    for index in svc.all() {
        local_indices.insert(index.name().to_string());
    }
    for name in svc.foreign().keys() {
        local_indices.insert(name.clone());
    }
    let mut nodes = vec![NodeDisk {
        id: node.local.id.clone(),
        name: node.local.name.clone(),
        roles: node.local.roles.iter().map(|r| r.to_string()).collect(),
        health: Some(node_disk_health(node, svc).0),
        indices: local_indices,
    }];
    let reported = crate::health_node::disk_info_by_node(node);
    for (n, _) in crate::node_fanout::followers(node) {
        let mut indices = BTreeSet::new();
        for index in svc.all() {
            let on_node = index.replica_copies().iter().flatten().any(|c| c.assigned().is_some_and(|a| a.node_id == n.id));
            if on_node {
                indices.insert(index.name().to_string());
            }
        }
        let health = reported.iter().find(|(id, _)| *id == n.id).map(|(_, d)| HealthStatus::from_value(d.status));
        nodes.push(NodeDisk { id: n.id.clone(), name: n.name.clone(), roles: n.roles.clone(), health, indices });
    }
    nodes
}

/// DiskHealthIndicatorService.calculate: DiskHealthAnalyzer over the disk
/// health info of the cluster's nodes (this node's always known).
fn disk(node: &Node, svc: &IndicesService, verbose: bool, size: usize) -> IndicatorResult {
    const NAME: &str = "disk";
    let nodes = nodes_disk(node, svc);
    // the indices with an INDEX_READ_ONLY_ALLOW_DELETE_BLOCK
    let mut blocked = BTreeSet::new();
    for index in svc.all() {
        if index.setting_text("index.blocks.read_only_allow_delete").as_deref() == Some("true") {
            blocked.insert(index.name().to_string());
        }
    }
    for (name, f) in svc.foreign() {
        if f.metadata.pointer("/settings/index.blocks.read_only_allow_delete").and_then(Value::as_str) == Some("true") {
            blocked.insert(name.clone());
        }
    }
    // the unhealthy nodes: data nodes, master nodes (that cannot contain
    // data) and the others, by status
    let mut status = if blocked.is_empty() { HealthStatus::Green } else { HealthStatus::Red };
    let mut data_nodes: Vec<&NodeDisk> = Vec::new();
    let mut master_nodes: Vec<(HealthStatus, &NodeDisk)> = Vec::new();
    let mut other_nodes: Vec<(HealthStatus, &NodeDisk)> = Vec::new();
    let mut affected_roles: BTreeSet<&str> = BTreeSet::new();
    for n in &nodes {
        let Some(h) = n.health.filter(|h| h.indicates_health_problem()) else { continue };
        status = status.max(h);
        affected_roles.extend(n.roles.iter().map(String::as_str));
        if n.can_contain_data() {
            data_nodes.push(n);
        } else if n.roles.iter().any(|r| r == "master") {
            master_nodes.push((h, n));
        } else {
            other_nodes.push((h, n));
        }
    }
    // DISCOVERY_NODE_COMPARATOR: by name, then id
    let by_name = |a: &&NodeDisk, b: &&NodeDisk| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id));
    data_nodes.sort_by(by_name);
    master_nodes.sort_by(|a, b| by_name(&a.1, &b.1));
    other_nodes.sort_by(|a, b| by_name(&a.1, &b.1));
    let at_risk: BTreeSet<String> = data_nodes.iter().flat_map(|n| n.indices.iter().cloned()).collect();
    let non_data = master_nodes.len() + other_nodes.len();
    let symptom = if status == HealthStatus::Green {
        "The cluster has enough available disk space.".to_string()
    } else if !blocked.is_empty() {
        let mut s = format!("{} {} {} not allowed to be updated.", blocked.len(), indices_noun(blocked.len()), are(blocked.len()));
        if !data_nodes.is_empty() {
            let n = data_nodes.len();
            s.push_str(&format!(" {n} {} {} out of disk or running low on disk space.", regular_noun("node", n), are(n)));
        } else {
            s.push_str(" The cluster is recovering and ingest capabilities should be restored within a few minutes.");
        }
        if non_data > 0 {
            let roles: BTreeSet<&str> =
                master_nodes.iter().chain(&other_nodes).flat_map(|(_, n)| n.roles.iter().map(String::as_str)).collect();
            s.push_str(&format!(
                " {non_data} {} with roles: [{}] {} out of disk or running low on disk space.",
                regular_noun("node", non_data),
                roles.into_iter().collect::<Vec<_>>().join(", "),
                are(non_data)
            ));
        }
        s
    } else {
        let n = data_nodes.len() + non_data;
        format!(
            "{n} {} with roles: [{}] {} out of disk or running low on disk space.",
            regular_noun("node", n),
            affected_roles.iter().copied().collect::<Vec<_>>().join(", "),
            are(n)
        )
    };
    let mut impacts = Vec::new();
    if status != HealthStatus::Green {
        if !blocked.is_empty() {
            impacts.push(Impact {
                indicator: NAME,
                id: "ingest_capability_unavailable",
                severity: 1,
                description: format!(
                    "Cannot insert or update documents in the affected indices [{}].",
                    truncated_indices(svc, &blocked)
                ),
                areas: &[ImpactArea::Ingest],
            });
        } else {
            if !at_risk.is_empty() {
                impacts.push(Impact {
                    indicator: NAME,
                    id: "ingest_capability_at_risk",
                    severity: 1,
                    description: format!(
                        "The cluster is at risk of not being able to insert or update documents in the affected indices [{}].",
                        truncated_indices(svc, &at_risk)
                    ),
                    areas: &[ImpactArea::Ingest],
                });
            }
            if !data_nodes.is_empty() {
                let n = data_nodes.len();
                impacts.push(Impact {
                    indicator: NAME,
                    id: "ingest_capability_at_risk",
                    severity: 2,
                    description: format!(
                        "{n} {} {} out of disk or running low on disk space. {} {} cannot be used to store data anymore.",
                        regular_noun("node", n),
                        are(n),
                        these(n),
                        regular_noun("node", n)
                    ),
                    areas: &[ImpactArea::DeploymentManagement],
                });
            }
        }
        if affected_roles.contains("master") {
            impacts.push(Impact {
                indicator: NAME,
                id: "cluster_stability_at_risk",
                severity: 1,
                description: "Cluster stability might be impaired.".to_string(),
                areas: &[ImpactArea::DeploymentManagement],
            });
        }
        let other: Vec<&str> = affected_roles.iter().copied().filter(|r| !role_can_contain_data(r) && *r != "master").collect();
        if !other.is_empty() {
            impacts.push(Impact {
                indicator: NAME,
                id: "cluster_functionality_unavailable",
                severity: 3,
                description: format!("The [{}] functionality might be impaired.", other.join(", ")),
                areas: &[ImpactArea::DeploymentManagement],
            });
        }
    }
    let mut diagnosis = Vec::new();
    if verbose && status != HealthStatus::Green {
        if !blocked.is_empty() || !data_nodes.is_empty() {
            let affected: BTreeSet<String> = blocked.union(&at_risk).cloned().collect();
            let mut resources = Vec::new();
            if !data_nodes.is_empty() {
                resources.push(Resource::Nodes(data_nodes.iter().take(size).map(|n| (n.id.clone(), n.name.clone())).collect()));
            }
            if !affected.is_empty() {
                resources.push(index_resource(svc, &affected, size));
            }
            let n = affected.len();
            let cause = if n == 0 {
                "Disk is almost full.".to_string()
            } else {
                format!(
                    "{n} {} {} on nodes that have run or are likely to run out of disk space, this can temporarily disable \
                     writing on {} {}.",
                    indices_noun(n),
                    regular_verb("reside", n),
                    these(n),
                    indices_noun(n)
                )
            };
            diagnosis.push(Diagnosis {
                definition: Definition::new(
                    NAME,
                    "add_disk_capacity_data_nodes",
                    cause,
                    "Enable autoscaling (if applicable), add disk capacity or free up disk space to resolve this. If you have \
                     already taken action please wait for the rebalancing to complete.",
                    "https://ela.st/fix-data-disk",
                ),
                resources,
            });
        }
        // createNonDataNodeDiagnosis: master nodes then the others, RED
        // before YELLOW
        for (group, master) in [(&master_nodes, true), (&other_nodes, false)] {
            for s in [HealthStatus::Red, HealthStatus::Yellow] {
                let of: Vec<(String, String)> =
                    group.iter().filter(|(h, _)| *h == s).take(size).map(|(_, n)| (n.id.clone(), n.name.clone())).collect();
                if of.is_empty() {
                    continue;
                }
                diagnosis.push(Diagnosis {
                    definition: Definition::new(
                        NAME,
                        if master { "add_disk_capacity_master_nodes" } else { "add_disk_capacity" },
                        if s == HealthStatus::Red { "Disk is full." } else { "The cluster is running low on disk space." },
                        "Please add capacity to the current nodes, or replace them with ones with higher capacity.",
                        if master { "https://ela.st/fix-master-disk" } else { "https://ela.st/fix-disk-space" },
                    ),
                    resources: vec![Resource::Nodes(of)],
                });
            }
        }
    }
    // countNodesByHealthStatus over the cluster's nodes: a node without
    // disk health info counts as UNKNOWN
    let details = if verbose {
        details(|b| {
            b.field_i64("indices_with_readonly_block", blocked.len() as i64);
            for s in HealthStatus::VALUES {
                let key = match s {
                    HealthStatus::Green => "nodes_with_enough_disk_space",
                    HealthStatus::Unknown => "nodes_with_unknown_disk_status",
                    HealthStatus::Yellow => "nodes_over_high_watermark",
                    HealthStatus::Red => "nodes_over_flood_stage_watermark",
                };
                let count = nodes.iter().filter(|n| n.health.unwrap_or(HealthStatus::Unknown) == s).count();
                b.field_i64(key, count as i64);
            }
        })
    } else {
        None
    };
    create_indicator(NAME, status, symptom, details, impacts, diagnosis)
}

/// DiscoveryNodeRole.canContainData
fn role_can_contain_data(role: &str) -> bool {
    role == "data" || role.starts_with("data_") || role == "index" || role == "search"
}

// ------------------------------------------------------------ shards_capacity

/// ShardLimitValidator.Result of a limit group
struct LimitResult {
    can_add_shards: bool,
    current_used_shards: Option<i64>,
    max_shards_in_cluster: i64,
}

/// ShardLimitValidator.LimitGroup.checkShardLimit with `threshold` new
/// shards of one replica, over the group's `nodes` data nodes.
/// `group_shards` is the group's open shard count (every index here is in
/// the normal group).
fn check_shard_limit(max_per_node: i64, nodes: i64, threshold: i64, current_open: i64, group_shards: i64) -> LimitResult {
    let new_shards = threshold * 2;
    let max_shards_in_cluster = max_per_node * nodes;
    // no data node of the group: the limit is not enforced
    if nodes == 0 {
        return LimitResult { can_add_shards: true, current_used_shards: None, max_shards_in_cluster };
    }
    if current_open + new_shards > max_shards_in_cluster && group_shards + new_shards > max_shards_in_cluster {
        return LimitResult { can_add_shards: false, current_used_shards: Some(group_shards), max_shards_in_cluster };
    }
    LimitResult { can_add_shards: true, current_used_shards: None, max_shards_in_cluster }
}

/// ShardsCapacityHealthIndicatorService.calculateFrom
fn capacity_status(max_per_node: i64, nodes: i64, current_open: i64, group_shards: i64) -> (HealthStatus, LimitResult) {
    let red = check_shard_limit(max_per_node, nodes, SHARD_CAPACITY_THRESHOLD_RED, current_open, group_shards);
    if !red.can_add_shards {
        return (HealthStatus::Red, red);
    }
    let yellow = check_shard_limit(max_per_node, nodes, SHARD_CAPACITY_THRESHOLD_YELLOW, current_open, group_shards);
    if !yellow.can_add_shards {
        return (HealthStatus::Yellow, yellow);
    }
    (HealthStatus::Green, yellow)
}

/// ShardsCapacityHealthIndicatorService.calculate and mergeIndicators
fn shards_capacity(node: &Node, svc: &IndicesService, verbose: bool) -> IndicatorResult {
    const NAME: &str = "shards_capacity";
    // the shard limits of the state's health metadata
    let limits = crate::health_metadata::health_metadata(node).shard_limits;
    let (max_per_node, max_per_node_frozen) = limits.map_or((0, 0), |l| {
        (i64::from(l.max_shards_per_node), i64::from(l.max_shards_per_node_frozen))
    });
    let current_open = svc.total_open_shards();
    // LimitGroup.FROZEN.numberOfNodes: the data nodes with data_frozen
    let frozen_nodes = i64::from(node.local.roles.contains(&"data_frozen"))
        + crate::node_fanout::followers(node)
            .iter()
            .filter(|(n, _)| n.roles.iter().any(|r| r == "data_frozen"))
            .count() as i64;
    // LimitGroup.NORMAL and FROZEN, in applicableLimitGroups' order
    let groups = [
        (
            "data",
            capacity_status(max_per_node, svc.normal_data_nodes(), current_open, current_open),
        ),
        ("frozen", capacity_status(max_per_node_frozen, frozen_nodes, current_open, 0)),
    ];
    let status = groups.iter().map(|(_, (s, _))| *s).max().unwrap_or(HealthStatus::Green);
    let mut symptom = String::new();
    let mut diagnosis = Vec::new();
    if status == HealthStatus::Green {
        symptom.push_str("The cluster has enough room to add new shards.");
    }
    if status.indicates_health_problem() {
        symptom.push_str("Cluster is close to reaching the configured maximum number of shards for ");
        let names: Vec<&str> =
            groups.iter().filter(|(_, (s, _))| s.indicates_health_problem()).map(|(n, _)| *n).collect();
        symptom.push_str(names[0]);
        for n in names.iter().take(names.len().saturating_sub(1)).skip(1) {
            symptom.push_str(", ");
            symptom.push_str(n);
        }
        if names.len() > 1 {
            symptom.push_str(" and ");
            symptom.push_str(names[names.len() - 1]);
        }
        symptom.push_str(" nodes.");
        for n in names {
            let (id, setting, kind) = match n {
                "data" => ("decrease_shards_per_non_frozen_node", "cluster.max_shards_per_node", "non-frozen"),
                _ => ("decrease_shards_per_frozen_node", "cluster.max_shards_per_node.frozen", "frozen"),
            };
            diagnosis.push(Diagnosis {
                definition: Definition::new(
                    NAME,
                    id,
                    format!("Elasticsearch is about to reach the maximum number of shards it can host as set by [{setting}]."),
                    format!(
                        "Increase the number of nodes in your cluster or remove some {kind} indices to reduce the number of \
                         shards in the cluster."
                    ),
                    CLUSTER_SHARD_LIMIT_DOCS,
                ),
                resources: Vec::new(),
            });
        }
    }
    let impacts = match status {
        HealthStatus::Red => vec![
            Impact {
                indicator: NAME,
                id: "upgrade_blocked",
                severity: 1,
                description: "The cluster has too many used shards to be able to upgrade.".to_string(),
                areas: &[ImpactArea::DeploymentManagement],
            },
            Impact {
                indicator: NAME,
                id: "creation_of_new_indices_blocked",
                severity: 1,
                description: "The cluster is running low on room to add new shards. Adding data to new indices is at risk"
                    .to_string(),
                areas: &[ImpactArea::Ingest],
            },
        ],
        HealthStatus::Yellow => vec![
            Impact {
                indicator: NAME,
                id: "upgrade_at_risk",
                severity: 2,
                description: "The cluster is running low on room to add new shard. Upgrading to a new version is at risk."
                    .to_string(),
                areas: &[ImpactArea::DeploymentManagement],
            },
            Impact {
                indicator: NAME,
                id: "creation_of_new_indices_at_risk",
                severity: 2,
                description: "The cluster is running low on room to add new shards. Adding data to new indices might soon \
                              fail."
                    .to_string(),
                areas: &[ImpactArea::Ingest],
            },
        ],
        _ => Vec::new(),
    };
    let details = if verbose {
        details(|b| {
            for (name, (_, result)) in &groups {
                b.start_object(Some(name));
                b.field_i64("max_shards_in_cluster", result.max_shards_in_cluster);
                if let Some(used) = result.current_used_shards {
                    b.field_i64("current_used_shards", used);
                }
                b.end_object();
            }
        })
    } else {
        None
    };
    create_indicator(NAME, status, symptom, details, impacts, if verbose { diagnosis } else { Vec::new() })
}

// ------------------------------------------------------------ file_settings

/// FileSettingsHealthIndicatorService: FileSettingsHealthInfo.INDETERMINATE
/// (no file-based settings service runs here)
fn file_settings() -> IndicatorResult {
    create_indicator("file_settings", HealthStatus::Green, "File-based settings are inactive", None, Vec::new(), Vec::new())
}

// ------------------------------------------------------------ data_stream_lifecycle

/// DataStreamLifecycleHealthIndicatorService: no data stream lifecycle
/// health info has been reported
fn data_stream_lifecycle() -> IndicatorResult {
    create_indicator(
        "data_stream_lifecycle",
        HealthStatus::Green,
        "No data stream lifecycle health data available yet. Health information will be reported after the first run.",
        None,
        Vec::new(),
        Vec::new(),
    )
}

// ------------------------------------------------------------ shards_availability

const SHARDS_AVAILABILITY: &str = "shards_availability";

/// ShardsAvailabilityHealthIndicatorService.ACTION_CHECK_ALLOCATION_EXPLAIN_API
fn action_check_allocation_explain_api() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "explain_allocations",
        "Elasticsearch isn't allowed to allocate some shards from these indices to any of the nodes in the cluster.",
        "Diagnose the issue by calling the allocation explain API for an index [GET _cluster/allocation/explain]. Choose a \
         node to which you expect a shard to be allocated, find this node in the node-by-node explanation, and address the \
         reasons which prevent Elasticsearch from allocating the shard.",
        "https://ela.st/diagnose-shards",
    )
}

/// DIAGNOSIS_WAIT_FOR_OR_FIX_DELAYED_SHARDS
fn diagnosis_wait_for_or_fix_delayed_shards() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "delayed_shard_allocations",
        "Elasticsearch is not allocating some shards because they are marked for delayed allocation. Shards that have become \
         unavailable are usually marked for delayed allocation because it is more efficient to wait and see if the shards return \
         on their own than to recover the shard immediately.",
        "Elasticsearch will reallocate the shards when the delay has elapsed. No action is required by the user.",
        "https://ela.st/fix-delayed-shard-allocation",
    )
}

/// DIAGNOSIS_WAIT_FOR_INITIALIZATION
fn diagnosis_wait_for_initialization() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "initializing_shards",
        "Elasticsearch is currently initializing the unavailable shards. Please wait for the initialization to finish.",
        "The shards will become available when the initialization completes. No action is required by the user, you can \
         monitor the progress of the initializing shards at https://ela.st/wait-for-shard-initialization.",
        "https://ela.st/wait-for-shard-initialization",
    )
}

/// ACTION_ENABLE_CLUSTER_ROUTING_ALLOCATION
fn action_enable_cluster_routing_allocation() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "enable_cluster_allocations",
        "Elasticsearch isn't allowed to allocate some shards from these indices because allocation for those shards has been \
         disabled at the cluster level.",
        "Check that the [cluster.routing.allocation.enable] cluster setting is set to [all].",
        "https://ela.st/fix-cluster-allocation",
    )
}

/// ACTION_ENABLE_INDEX_ROUTING_ALLOCATION
fn action_enable_index_routing_allocation() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "enable_index_allocations",
        "Elasticsearch isn't allowed to allocate some shards from these indices because allocation for those shards has been \
         disabled at the index level.",
        "Check that the [index.routing.allocation.enable] index settings are set to [all].",
        "https://ela.st/fix-index-allocation",
    )
}

/// StatefulShardsAvailabilityHealthIndicatorService.ACTION_ENABLE_TIERS_LOOKUP
fn action_enable_tier(tier: &str) -> Option<Definition> {
    // DataTier.ALL_DATA_TIERS
    if !["data_content", "data_hot", "data_warm", "data_cold", "data_frozen"].contains(&tier) {
        return None;
    }
    Some(Definition::new(
        SHARDS_AVAILABILITY,
        format!("enable_data_tiers:tier:{tier}"),
        "Elasticsearch isn't allowed to allocate some shards from these indices because the indices expect to be allocated \
         to data tier nodes, but there were not any nodes with the expected tiers found in the cluster.",
        format!("Add nodes with the [{tier}] role to the cluster."),
        "https://ela.st/enable-tier",
    ))
}

/// ACTION_INCREASE_TIER_CAPACITY_LOOKUP
fn action_increase_tier_capacity(tier: &str) -> Option<Definition> {
    // DataTier.ALL_DATA_TIERS
    if !["data_content", "data_hot", "data_warm", "data_cold", "data_frozen"].contains(&tier) {
        return None;
    }
    Some(Definition::new(
        SHARDS_AVAILABILITY,
        format!("increase_tier_capacity_for_allocations:tier:{tier}"),
        format!(
            "Elasticsearch isn't allowed to allocate some shards from these indices to any of the nodes in the desired data tier \
             because there are not enough nodes in the [{tier}] tier to allocate each shard copy on a different node."
        ),
        "Increase the number of nodes in this tier or decrease the number of replica shards in the affected indices.",
        "https://ela.st/tier-capacity",
    ))
}

/// ACTION_INCREASE_SHARD_LIMIT_{INDEX,CLUSTER}_SETTING_LOOKUP: a tier's
fn action_increase_shard_limit(tier: &str, index_setting: bool) -> Option<Definition> {
    // DataTier.ALL_DATA_TIERS
    if !["data_content", "data_hot", "data_warm", "data_cold", "data_frozen"].contains(&tier) {
        return None;
    }
    Some(if index_setting {
        Definition::new(
            SHARDS_AVAILABILITY,
            format!("increase_shard_limit_index_setting:tier:{tier}"),
            format!(
                "Elasticsearch isn't allowed to allocate some shards from these indices because each node in the [{tier}] tier \
                 has reached the index shard limit."
            ),
            "Increase the values for the [index.routing.allocation.total_shards_per_node] index setting on each index or add \
             more nodes to the target tiers.",
            "https://ela.st/index-total-shards",
        )
    } else {
        Definition::new(
            SHARDS_AVAILABILITY,
            format!("increase_shard_limit_cluster_setting:tier:{tier}"),
            format!(
                "Elasticsearch isn't allowed to allocate some shards from these indices because each node in the [{tier}] tier \
                 has reached the cluster shard limit."
            ),
            "Increase the values for the [cluster.routing.allocation.total_shards_per_node] cluster setting or add more nodes \
             to the target tiers.",
            "https://ela.st/cluster-total-shards",
        )
    })
}

/// ACTION_INCREASE_SHARD_LIMIT_{INDEX,CLUSTER}_SETTING
fn action_increase_shard_limit_setting(index_setting: bool) -> Definition {
    if index_setting {
        Definition::new(
            SHARDS_AVAILABILITY,
            "increase_shard_limit_index_setting",
            "Elasticsearch isn't allowed to allocate some shards from these indices to any data nodes because each node has \
             reached the index shard limit.",
            "Increase the values for the [index.routing.allocation.total_shards_per_node] index setting on each index or add \
             more nodes to the target tiers.",
            "https://ela.st/index-total-shards",
        )
    } else {
        Definition::new(
            SHARDS_AVAILABILITY,
            "increase_shard_limit_cluster_setting",
            "Elasticsearch isn't allowed to allocate some shards from these indices to any data nodes because each node has \
             reached the cluster shard limit.",
            "Increase the values for the [cluster.routing.allocation.total_shards_per_node] cluster setting or add more nodes \
             to the target tiers.",
            "https://ela.st/cluster-total-shards",
        )
    }
}

/// ACTION_INCREASE_NODE_CAPACITY
fn action_increase_node_capacity() -> Definition {
    Definition::new(
        SHARDS_AVAILABILITY,
        "increase_node_capacity_for_allocations",
        "Elasticsearch isn't allowed to allocate some shards from these indices because there are not enough nodes in the \
         cluster to allocate each shard copy on a different node.",
        "Increase the number of nodes in the cluster or decrease the number of replica shards in the affected indices.",
        "https://ela.st/tier-capacity",
    )
}

/// The index requires or includes a `data` node attribute
/// (INDEX_ROUTING_REQUIRE_GROUP_SETTING, INDEX_ROUTING_INCLUDE_GROUP_SETTING):
/// checkDataTierShouldMigrate's migrate-tiers diagnoses, which are not
/// ported, then apply; the generic one stands for them.
fn has_data_attribute_filter(svc: &IndicesService, index: &str) -> bool {
    svc.get(index).is_some_and(|i| {
        i.setting_text("index.routing.allocation.require.data").is_some()
            || i.setting_text("index.routing.allocation.include.data").is_some()
    })
}

/// UnassignedInfo.Reason.isExpectedTransient
fn is_expected_transient(reason: &str) -> bool {
    matches!(
        reason,
        "INDEX_CREATED"
            | "INDEX_REOPENED"
            | "DANGLING_INDEX_IMPORTED"
            | "NEW_INDEX_RESTORED"
            | "EXISTING_INDEX_RESTORED"
            | "REPLICA_ADDED"
            | "REROUTE_CANCELLED"
            | "FORCED_EMPTY_PRIMARY"
            | "MANUAL_ALLOCATION"
            | "INDEX_CLOSED"
            | "RESHARD_ADDED"
            | "RECOVERY_CANCELLED"
    )
}

/// ShardsAvailabilityHealthIndicatorService.ShardAllocationCounts
#[derive(Default)]
struct ShardAllocationCounts {
    unassigned: usize,
    unassigned_provisional: usize,
    initializing: usize,
    started: usize,
    indices_with_unavailable_shards: BTreeSet<String>,
    indices_with_provisionally_unavailable_shards: BTreeSet<String>,
    /// the diagnosis definitions with their indices, in insertion order
    diagnosis_definitions: Vec<(Definition, BTreeSet<String>)>,
}

impl ShardAllocationCounts {
    fn add_definition(&mut self, definition: Definition, index: &str) {
        match self.diagnosis_definitions.iter_mut().find(|(d, _)| *d == definition) {
            Some((_, set)) => {
                set.insert(index.to_string());
            }
            None => self.diagnosis_definitions.push((definition, BTreeSet::from([index.to_string()]))),
        }
    }

    fn are_all_available_or_provisionally_unavailable(&self) -> bool {
        self.indices_with_unavailable_shards.is_empty()
    }
}

/// hasDeciderResult: a node decision with the decider's decision of that type
fn has_decider_result(node: &[(&'static str, &'static str)], decider: &str, ty: &str) -> bool {
    node.iter().any(|(l, t)| *l == decider && *t == ty)
}

/// diagnoseAllocationResults over the node decisions' (decider, type)
/// pairs: checkIsAllocationDisabled, then the stateful
/// checkNodeRoleRelatedIssues.
fn diagnose_allocation_results(svc: &IndicesService, index: &str, decisions: &HealthDecisions) -> Vec<Definition> {
    let nodes = &decisions.nodes;
    let mut defs = Vec::new();
    // checkIsAllocationDisabled: the index setting (ALL by default), then
    // the cluster setting
    if nodes.iter().all(|n| has_decider_result(&n.deciders, "enable", "NO")) {
        let index_level = svc
            .get(index)
            .and_then(|i| i.setting_text(es_index::settings::INDEX_ROUTING_ALLOCATION_ENABLE))
            .and_then(|t| es_index::cluster_settings::parse_allocation(&t).ok())
            .unwrap_or(es_index::cluster_settings::Allocation::All);
        if index_level != es_index::cluster_settings::Allocation::All {
            defs.push(action_enable_index_routing_allocation());
        }
        if svc.cluster_settings().allocation_enable() != es_index::cluster_settings::Allocation::All {
            defs.push(action_enable_cluster_routing_allocation());
        }
    }
    // checkNodeRoleRelatedIssues: the tier preference, parsed as
    // DataTier.parseTierList
    let preference = svc
        .get(index)
        .and_then(|i| i.setting_text("index.routing.allocation.include._tier_preference"))
        .unwrap_or_default();
    if !preference.trim().is_empty() {
        let tiers: Vec<&str> = preference.split(',').map(str::trim).collect();
        // the default distribution's data_tier decider (x-pack, not ported:
        // DIVERGENCES D-0058) says YES on a node with the generic data role
        // or a role of a preferred tier, as observed (D-0061)
        let data_tier_yes = |n: &HealthNodeResult| {
            has_decider_result(&n.deciders, "data_tier", "YES")
                || n.roles.iter().any(|r| r == "data" || tiers.contains(&r.as_str()))
        };
        let tier_nodes: Vec<&HealthNodeResult> = nodes.iter().filter(|n| data_tier_yes(n)).collect();
        if tier_nodes.is_empty() {
            for tier in &tiers {
                defs.extend(action_enable_tier(tier));
            }
        } else {
            // the tier this index would most prefer to live on, among the
            // roles of those nodes
            let preferred = tiers.iter().copied().find(|t| tier_nodes.iter().any(|n| n.roles.iter().any(|r| r == t)));
            // checkNodesWithRoleAtShardLimit
            if tier_nodes.iter().all(|n| has_decider_result(&n.deciders, "shards_limit", "NO")) {
                let cluster_limit = decisions.cluster_shards_per_node;
                let index_limit = decisions.index_shards_per_node;
                let min = |f: fn(&HealthNodeResult) -> i32| tier_nodes.iter().map(|n| f(n)).min().unwrap_or(-1);
                let cluster_change = cluster_limit > 0 && min(|n| n.shards) >= cluster_limit;
                let index_change = index_limit > 0 && min(|n| n.index_shards) >= index_limit;
                match preferred {
                    Some(tier) => {
                        if cluster_change {
                            defs.extend(action_increase_shard_limit(tier, false));
                        }
                        if index_change {
                            defs.extend(action_increase_shard_limit(tier, true));
                        }
                    }
                    None => {
                        if cluster_change {
                            defs.push(action_increase_shard_limit_setting(false));
                        }
                        if index_change {
                            defs.push(action_increase_shard_limit_setting(true));
                        }
                    }
                }
            }
            // checkDataTierShouldMigrate needs every node's filter decider
            // to say NO and a `data` attribute filter
            if tier_nodes.iter().all(|n| has_decider_result(&n.deciders, "filter", "NO")) && has_data_attribute_filter(svc, index) {
                defs.push(action_check_allocation_explain_api());
            }
            // checkNotEnoughNodesWithRole
            if tier_nodes.iter().all(|n| has_decider_result(&n.deciders, "same_shard", "NO")) {
                match preferred {
                    Some(tier) => defs.extend(action_increase_tier_capacity(tier)),
                    None => defs.push(action_increase_node_capacity()),
                }
            }
        }
    }
    if defs.is_empty() {
        defs.push(action_check_allocation_explain_api());
    }
    defs
}

/// ShardsAvailabilityHealthIndicatorService.calculate with the stateful
/// ShardAllocationStatus.
fn shards_availability(node: &Node, svc: &IndicesService, verbose: bool, size: usize) -> Result<IndicatorResult, EsException> {
    let routing = HealthRouting::new(node)?;
    let mut primaries = ShardAllocationCounts::default();
    let mut replicas = ShardAllocationCounts::default();
    let now = es_index::shard::now_millis();
    for (i, index) in routing.indices().enumerate() {
        for shard in 0..index.shards {
            let primary = index.unassigned_primaries.get(shard as usize).and_then(Option::as_ref);
            // an inactive primary whose health is only yellow makes its
            // copies provisionally inactive
            let primary_yellow = primary.is_some_and(|p| !p.inactive_health_red());
            match primary {
                None => primaries.started += 1,
                Some(p) => {
                    // isProvisionallyInactive
                    let provisional = primary_yellow
                        || (p.failed_attempts == 0
                            && p.allocation_status != "deciders_no"
                            && is_expected_transient(p.reason)
                            && REPLICA_INACTIVE_BUFFER_MILLIS > 0
                            && now - p.at_millis <= REPLICA_INACTIVE_BUFFER_MILLIS);
                    if provisional {
                        primaries.indices_with_provisionally_unavailable_shards.insert(index.name.to_string());
                        primaries.unassigned_provisional += 1;
                    } else {
                        primaries.indices_with_unavailable_shards.insert(index.name.to_string());
                        primaries.unassigned += 1;
                    }
                    if verbose && primaries.unassigned + primaries.unassigned_provisional <= size {
                        // diagnoseUnassignedShardRouting: NO_ATTEMPT (never
                        // delayed here) or DECIDERS_NO
                        let defs = match routing.primary_no_decisions(i, shard)? {
                            Some(nodes) => diagnose_allocation_results(svc, index.name, &nodes),
                            None => Vec::new(),
                        };
                        let defs = if defs.is_empty() { vec![action_check_allocation_explain_api()] } else { defs };
                        for d in defs {
                            primaries.add_definition(d, index.name);
                        }
                    }
                }
            }
            // the replica copies in the routing table's order; `unassigned`
            // counts the unassigned ones, the index of each among them
            let mut unassigned = 0;
            for copy in &index.copies[shard as usize] {
                // isProvisionallyInactive: the primary is inactive but only
                // yellow; or the copy's unassigned info shows no failed
                // allocation, a last status other than DECIDERS_NO and an
                // expected transient reason, within the buffer time
                let provisional = |u: &UnassignedReplica| {
                    primary_yellow
                        || (u.failed_allocations == 0
                            && u.allocation_status != "deciders_no"
                            && is_expected_transient(u.reason)
                            && REPLICA_INACTIVE_BUFFER_MILLIS > 0
                            && now - u.at_millis <= REPLICA_INACTIVE_BUFFER_MILLIS)
                };
                let u = match copy {
                    ReplicaCopy::Assigned(a) if a.started => {
                        replicas.started += 1;
                        continue;
                    }
                    ReplicaCopy::Assigned(a) => {
                        // INITIALIZING: inactive, it keeps its unassigned info
                        if a.unassigned_info.as_ref().is_some_and(provisional) || primary_yellow {
                            replicas.indices_with_provisionally_unavailable_shards.insert(index.name.to_string());
                        } else {
                            replicas.indices_with_unavailable_shards.insert(index.name.to_string());
                        }
                        replicas.initializing += 1;
                        if verbose {
                            replicas.add_definition(diagnosis_wait_for_initialization(), index.name);
                        }
                        continue;
                    }
                    ReplicaCopy::Unassigned(u) => u,
                };
                let at = unassigned;
                unassigned += 1;
                if provisional(u) {
                    replicas.indices_with_provisionally_unavailable_shards.insert(index.name.to_string());
                    replicas.unassigned_provisional += 1;
                } else {
                    replicas.indices_with_unavailable_shards.insert(index.name.to_string());
                    replicas.unassigned += 1;
                }
                if verbose && replicas.unassigned + replicas.unassigned_provisional <= size {
                    // diagnoseUnassignedShardRouting by the last allocation
                    // status: a delayed copy waits; otherwise
                    // explainAllocationsAndDiagnoseDeciders
                    let defs = match u.allocation_status {
                        "no_attempt" if u.delayed => vec![diagnosis_wait_for_or_fix_delayed_shards()],
                        "delayed_allocation" => vec![diagnosis_wait_for_or_fix_delayed_shards()],
                        "no_attempt" | "deciders_no" => {
                            match routing.replica_no_decisions(i, shard, at)? {
                                Some(nodes) => diagnose_allocation_results(svc, index.name, &nodes),
                                None => Vec::new(),
                            }
                        }
                        _ => Vec::new(),
                    };
                    let defs = if defs.is_empty() { vec![action_check_allocation_explain_api()] } else { defs };
                    for d in defs {
                        replicas.add_definition(d, index.name);
                    }
                }
            }
        }
    }

    // StatefulShardAllocationStatus.getStatus
    let status = if !primaries.are_all_available_or_provisionally_unavailable() {
        HealthStatus::Red
    } else if !replicas.are_all_available_or_provisionally_unavailable() {
        HealthStatus::Yellow
    } else {
        HealthStatus::Green
    };

    // getSymptom
    let message = |count: usize, singular: &str, plural: &str| match count {
        0 => None,
        1 => Some(format!("1 {singular}")),
        n => Some(format!("{n} {plural}")),
    };
    let mut symptom = String::from("This cluster has ");
    if primaries.unassigned + primaries.unassigned_provisional + replicas.unassigned + replicas.unassigned_provisional > 0 {
        let parts: Vec<String> = [
            message(primaries.unassigned, "unavailable primary shard", "unavailable primary shards"),
            message(primaries.unassigned_provisional, "creating primary shard", "creating primary shards"),
            message(replicas.unassigned, "unavailable replica shard", "unavailable replica shards"),
            message(replicas.unassigned_provisional, "creating replica shard", "creating replica shards"),
        ]
        .into_iter()
        .flatten()
        .collect();
        symptom.push_str(&parts.join(", "));
        symptom.push('.');
    } else {
        symptom.push_str("all shards available.");
    }

    // getDetails
    let details = if verbose {
        details(|b| {
            b.field_i64("unassigned_primaries", primaries.unassigned as i64);
            b.field_i64("initializing_primaries", 0);
            b.field_i64("creating_primaries", primaries.unassigned_provisional as i64);
            b.field_i64("restarting_primaries", 0);
            b.field_i64("started_primaries", primaries.started as i64);
            b.field_i64("unassigned_replicas", replicas.unassigned as i64);
            b.field_i64("initializing_replicas", replicas.initializing as i64);
            b.field_i64("creating_replicas", replicas.unassigned_provisional as i64);
            b.field_i64("restarting_replicas", 0);
            b.field_i64("started_replicas", replicas.started as i64);
        })
    } else {
        None
    };

    // getImpacts
    let mut impacts = Vec::new();
    if !primaries.indices_with_unavailable_shards.is_empty() {
        let n = primaries.indices_with_unavailable_shards.len();
        impacts.push(Impact {
            indicator: SHARDS_AVAILABILITY,
            id: "primary_unassigned",
            severity: 1,
            description: format!(
                "Cannot add data to {n} {} [{}]. Searches might return incomplete results.",
                indices_noun(n),
                truncated_indices(svc, &primaries.indices_with_unavailable_shards)
            ),
            areas: &[ImpactArea::Ingest, ImpactArea::Search],
        });
    }
    let replicas_only: BTreeSet<String> = replicas
        .indices_with_unavailable_shards
        .difference(&primaries.indices_with_unavailable_shards)
        .cloned()
        .collect();
    if !replicas_only.is_empty() {
        let n = replicas_only.len();
        impacts.push(Impact {
            indicator: SHARDS_AVAILABILITY,
            id: "replica_unassigned",
            severity: 2,
            description: format!(
                "Searches might be slower than usual. Fewer redundant copies of the data exist on {n} {} [{}].",
                indices_noun(n),
                truncated_indices(svc, &replicas_only)
            ),
            areas: &[ImpactArea::Search],
        });
    }

    // getDiagnosis: a HashMap of the definitions, the primaries' first
    let mut merged = primaries.diagnosis_definitions;
    for (d, set) in replicas.diagnosis_definitions {
        match merged.iter_mut().find(|(m, _)| *m == d) {
            Some((_, s)) => s.extend(set),
            None => merged.push((d, set)),
        }
    }
    let mut diagnosis = Vec::new();
    if verbose {
        let hashes: Vec<i32> = merged.iter().map(|(d, _)| d.hash_code()).collect();
        let mut slots: Vec<Option<(Definition, BTreeSet<String>)>> = merged.into_iter().map(Some).collect();
        for i in hash_code_order(&hashes) {
            let (definition, indices) = slots[i].take().expect("each slot is taken once");
            // (ACTION_RESTORE_FROM_SNAPSHOT is never diagnosed here)
            diagnosis.push(Diagnosis { definition, resources: vec![index_resource(svc, &indices, size)] });
        }
    }
    Ok(create_indicator(SHARDS_AVAILABILITY, status, symptom, details, impacts, diagnosis))
}

// ------------------------------------------------------------ the action

/// The indicators, in NodeConstruction's order: the server's, then the
/// health plugins'.
const INDICATORS: [&str; 7] = [
    "master_is_stable",
    "repository_integrity",
    "disk",
    "shards_capacity",
    "file_settings",
    "data_stream_lifecycle",
    "shards_availability",
];

fn calculate(node: &Node, svc: &IndicesService, name: &str, verbose: bool, size: usize) -> Result<IndicatorResult, EsException> {
    Ok(match name {
        "master_is_stable" => master_is_stable(node, verbose),
        "repository_integrity" => repository_integrity(node, svc, verbose, size)?,
        "disk" => disk(node, svc, verbose, size),
        "shards_capacity" => shards_capacity(node, svc, verbose),
        "file_settings" => file_settings(),
        "data_stream_lifecycle" => data_stream_lifecycle(),
        _ => shards_availability(node, svc, verbose, size)?,
    })
}

/// RestGetHealthAction and TransportGetHealthAction over HealthService.getHealth
pub fn health_report(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let indicator = req.param("indicator");
    let verbose = req.param_as_bool("verbose", true)?;
    let size = req.param_as_int("size")?.unwrap_or(1000);
    req.finish_prepare()?;
    // GetHealthAction.Request.validate (before HealthService.getHealth
    // could reject it)
    if size < 0 {
        return Err(EsException::validation(&["The size parameter must be a positive integer".to_string()]));
    }
    let svc = node.indices_service()?;
    // the preflight indicator (master_is_stable) is green: every indicator
    // is calculated
    let mut results = Vec::new();
    for name in INDICATORS {
        if indicator.as_deref().is_none_or(|i| i == name) {
            results.push(calculate(node, svc, name, verbose, size as usize)?);
        }
    }
    if results.is_empty() {
        if let Some(name) = &indicator {
            return Err(EsException::new("resource_not_found_exception", format!("Did not find indicator {name}"), 404));
        }
    }

    // GetHealthAction.Response.toXContentChunked
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    if indicator.is_none() {
        // HealthStatus.merge
        let status = results.iter().map(|r| r.status).max().unwrap_or(HealthStatus::Green);
        b.field_str("status", status.x_content_value());
    }
    b.field_str("cluster_name", &node.settings.cluster_name);
    b.start_object(Some("indicators"));
    for r in &results {
        r.to_xcontent(&mut b);
    }
    b.end_object();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_merge_by_value() {
        let merged = [HealthStatus::Green, HealthStatus::Red, HealthStatus::Unknown].into_iter().max();
        assert_eq!(merged, Some(HealthStatus::Red));
        assert!(!HealthStatus::Unknown.indicates_health_problem());
        assert!(HealthStatus::Yellow.indicates_health_problem());
    }

    #[test]
    fn shard_capacity_turns_yellow_then_red() {
        assert_eq!(capacity_status(1000, 1, 970, 970).0, HealthStatus::Green);
        assert_eq!(capacity_status(1000, 1, 981, 981).0, HealthStatus::Yellow);
        let (status, result) = capacity_status(1000, 1, 991, 991);
        assert_eq!(status, HealthStatus::Red);
        assert_eq!(result.current_used_shards, Some(991));
        // the frozen group holds no shard
        assert_eq!(capacity_status(3000, 1, 2995, 0).0, HealthStatus::Green);
        // two data nodes double the room
        let (status, result) = capacity_status(1000, 2, 991, 991);
        assert_eq!(status, HealthStatus::Green);
        assert_eq!(result.max_shards_in_cluster, 2000);
        // no data node of the group: the limit is not enforced
        let (status, result) = capacity_status(1000, 0, 991, 991);
        assert_eq!(status, HealthStatus::Green);
        assert_eq!(result.max_shards_in_cluster, 0);
    }

    #[test]
    fn impacts_keep_the_three_most_severe_in_order() {
        let impact = |id, severity| Impact { indicator: "disk", id, severity, description: String::new(), areas: &[] };
        let r = create_indicator(
            "disk",
            HealthStatus::Red,
            "",
            None,
            vec![impact("a", 3), impact("b", 1), impact("c", 2), impact("d", 1)],
            Vec::new(),
        );
        let ids: Vec<&str> = r.impacts.iter().map(|i| i.id).collect();
        assert_eq!(ids, ["b", "d", "c"]);
    }

    #[test]
    fn transient_reasons() {
        assert!(is_expected_transient("INDEX_CREATED"));
        assert!(is_expected_transient("REPLICA_ADDED"));
        assert!(!is_expected_transient("CLUSTER_RECOVERED"));
        assert!(!is_expected_transient("NODE_LEFT"));
    }
}
