// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   persistent/PersistentTasksNodeService.java (clusterChanged: a task
//     assigned here starts as a local task, one no longer assigned here is
//     cancelled; Status), persistent/AllocatedPersistentTask.java (the local
//     task: type "persistent", action <name>[c], its parent the cluster's
//     allocation id), persistent/NodePersistentTasksExecutor.java
//   health/node/selection/HealthNodeTaskExecutor.java (nodeOperation: the
//     selected node's log line), health/node/selection/HealthNode.java
//   health/node/HealthInfoCache.java, health/node/LocalHealthMonitor.java,
//   health/node/UpdateHealthInfoCacheAction.java,
//   health/node/FetchHealthInfoCacheAction.java,
//   health/node/tracker/RepositoriesHealthTracker.java
//
// The node's persistent tasks: as the elected master it assigns them (the
// health node task, es-index persistent_tasks.rs), and as the node they are
// assigned to it runs each as a local task in the task manager until its
// allocation changes. As the health node, it keeps the health information
// the other nodes send it, and answers with it and its own.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use es_codec::stream::{StreamIn, StreamOut};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::health_info::{
    DiskHealthInfo, FileSettingsHealthInfo, HealthInfo, RepositoriesHealthInfo, UpdateRequest,
};
use es_transport::server::RequestHandler;

use crate::action::Node;
use crate::tasks::{NewTask, TaskId, TaskStatus};

/// AllocatedPersistentTask's task type
const PERSISTENT_TASK_TYPE: &str = "persistent";

/// PersistentTasksNodeService.Status of a started task
struct Started;

impl TaskStatus for Started {
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.field_str("state", "STARTED");
    }
}

/// The node starting: its persistent tasks assigned and run.
pub fn install(node: &Arc<Node>) {
    if node.indices.is_none() {
        return;
    }
    if let Err(e) = assign_and_run(node) {
        eprintln!("failed to assign the persistent tasks: {}", e.reason);
    }
}

/// PersistentTasksClusterService's assignment, then
/// PersistentTasksNodeService.clusterChanged on this node: a local task for
/// each allocation assigned here, the tasks of other allocations
/// unregistered.
pub(crate) fn assign_and_run(node: &Node) -> Result<(), EsException> {
    let svc = node.indices_service()?;
    let assigned = svc.assign_persistent_tasks(&node.local.id)?;
    let running: Vec<Arc<crate::tasks::Task>> =
        node.tasks.tasks().into_iter().filter(|t| t.kind == PERSISTENT_TASK_TYPE).collect();
    for task in &running {
        let current = assigned.iter().any(|a| task.parent == TaskId { node_id: "cluster".into(), id: a.allocation_id });
        if !current {
            node.tasks.unregister_detached(task.id);
        }
    }
    for a in assigned {
        let parent = TaskId { node_id: "cluster".into(), id: a.allocation_id };
        if running.iter().any(|t| t.parent == parent) {
            continue;
        }
        let action = format!("{}[c]", a.task_name);
        let task = node.tasks.register_detached(NewTask {
            kind: PERSISTENT_TASK_TYPE,
            action: &action,
            description: format!("id={}", a.id),
            parent,
            headers: Vec::new(),
            cancellable: true,
        });
        task.set_status(Arc::new(Started));
        if a.task_name == es_index::persistent_tasks::HEALTH_NODE_TASK {
            eprintln!("Node [{{{}}}{{{}}}] is selected as the current health node.", node.local.name, node.local.id);
        }
    }
    Ok(())
}

/// HealthInfoCache: by node, the disk and repositories health information
/// it last sent (the cluster-wide parts only the master's are kept; this
/// node is the master and computes them itself)
#[derive(Default)]
pub struct HealthInfoCache {
    nodes: Mutex<BTreeMap<String, NodeHealth>>,
}

#[derive(Default, Clone)]
struct NodeHealth {
    disk: Option<DiskHealthInfo>,
    repositories: Option<RepositoriesHealthInfo>,
}

impl HealthInfoCache {
    /// HealthInfoCache.updateNodeHealth
    fn update(&self, node_id: &str, disk: Option<DiskHealthInfo>, repositories: Option<RepositoriesHealthInfo>) {
        let mut nodes = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        let entry = nodes.entry(node_id.to_string()).or_default();
        if disk.is_some() {
            entry.disk = disk;
        }
        if repositories.is_some() {
            entry.repositories = repositories;
        }
    }

    /// HealthInfoCache.clusterChanged: the information of a node that left
    /// dropped
    pub(crate) fn node_left(&self, node_id: &str) {
        self.nodes.lock().unwrap_or_else(|e| e.into_inner()).remove(node_id);
    }

    fn snapshot(&self) -> BTreeMap<String, NodeHealth> {
        self.nodes.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The disk health information of the other nodes, as they sent it
pub(crate) fn disk_info_by_node(node: &Node) -> Vec<(String, DiskHealthInfo)> {
    node.health_info.snapshot().into_iter().filter_map(|(id, h)| h.disk.map(|d| (id, d))).collect()
}

/// The repositories health information of the other nodes, as they sent it
pub(crate) fn repositories_info_by_node(node: &Node) -> Vec<(String, RepositoriesHealthInfo)> {
    node.health_info.snapshot().into_iter().filter_map(|(id, h)| h.repositories.map(|r| (id, r))).collect()
}

/// RepositoriesHealthTracker.determineCurrentHealth: the repositories of an
/// unknown type and those this node cannot create
pub(crate) fn local_repositories_health(node: &Node) -> Result<RepositoriesHealthInfo, EsException> {
    let svc = node.indices_service()?;
    let mut info = RepositoriesHealthInfo::default();
    for r in svc.repositories()? {
        if r.repo_type != "fs" {
            info.unknown.push(r.name.clone());
        } else if crate::repositories::create_repository(node, &r).is_err() {
            info.invalid.push(r.name.clone());
        }
    }
    Ok(info)
}

/// UpdateHealthInfoCacheAction's transport handler on the health node
pub(crate) fn update_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let mut input = StreamIn::new(body);
        let request = UpdateRequest::read(&mut input, version).map_err(|e| WireException::illegal_state(e.0))?;
        // only the master sends the cluster-wide parts, and it is this node
        node.health_info.update(&request.node_id, request.disk, request.repositories);
        Ok(es_transport::health_info::acknowledged())
    })
}

/// FetchHealthInfoCacheAction's transport handler on the health node: the
/// information of every node, this one's included, which LocalHealthMonitor
/// would have sent it
pub(crate) fn fetch_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        es_transport::health_info::read_fetch_request(&mut StreamIn::new(body))
            .map_err(|e| WireException::illegal_state(e.0))?;
        let svc = node.indices_service().map_err(|e| from_es_exception(&e))?;
        let (status, cause) = crate::health_report::node_disk_health(&node, &svc);
        let mut disk = BTreeMap::new();
        let mut repositories = BTreeMap::new();
        disk.insert(node.local.id.clone(), DiskHealthInfo { status: status.value(), cause });
        repositories.insert(node.local.id.clone(), local_repositories_health(&node).map_err(|e| from_es_exception(&e))?);
        for (id, h) in node.health_info.snapshot() {
            if let Some(d) = h.disk {
                disk.insert(id.clone(), d);
            }
            if let Some(r) = h.repositories {
                repositories.insert(id, r);
            }
        }
        let info = HealthInfo {
            disk_by_node: disk.into_iter().collect(),
            repositories_by_node: repositories.into_iter().collect(),
            // FileSettingsHealthIndicatorService: no file settings service runs
            file_settings: FileSettingsHealthInfo::INDETERMINATE,
        };
        let mut out = StreamOut::new();
        info.write(&mut out, version);
        Ok(out.into_bytes())
    })
}
