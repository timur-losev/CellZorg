// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   persistent/ClusterPersistentTasksCustomMetadata.java (TYPE, the cluster
//     scoped tasks)
//   persistent/PersistentTasksCustomMetadata.java (PersistentTask, Assignment,
//     INITIAL_ASSIGNMENT, toXContent in the gateway and API contexts, the
//     parser of the stored form)
//   persistent/PersistentTasks.java (Builder.addTask, reassignTask,
//     getNextAllocationId; doToXContentChunked)
//   persistent/PersistentTasksClusterService.java (createPersistentTask,
//     reassignTasks: a task without an executor node is assigned again)
//   persistent/PersistentTasksExecutor.java (doGetAssignment: the least
//     loaded data node, with an empty explanation)
//   persistent/PersistentTaskLifecycleManager.java,
//   health/node/selection/HealthNodeTaskExecutor.java,
//   health/node/selection/HealthNode.java (TASK_NAME: the health node task
//     the elected master starts)
//
// The cluster's persistent tasks. The one this node runs is the health
// node task: the elected master creates it once the state is recovered and
// assigns it to the least loaded data node. This node is the master and a
// data node, alone in the cluster when the state recovers, so the task is
// assigned here, with allocation id one past the last. The gateway keeps
// the tasks without their allocation ids and assignments (those are API
// context only), so a restarted node reads the task back unassigned and
// assigns it again under the next allocation id, as Elasticsearch does.

use es_codec::smile::SmileValue;

use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::indices::IndicesService;

/// ClusterPersistentTasksCustomMetadata.TYPE
pub const TYPE: &str = "cluster_persistent_tasks";
/// HealthNode.TASK_NAME, also the task's id
pub const HEALTH_NODE_TASK: &str = "health-node";
/// PersistentTasksCustomMetadata.INITIAL_ASSIGNMENT's explanation
const INITIAL_ASSIGNMENT_EXPLANATION: &str = "waiting for initial assignment";

/// PersistentTasksCustomMetadata.PersistentTask
#[derive(Debug, Clone, PartialEq)]
pub struct PersistentTask {
    pub id: String,
    pub task_name: String,
    /// the params as stored (the health node task's are empty)
    pub params: SmileValue,
    pub allocation_id: i64,
    /// Assignment: the executor node, if any, and why
    pub executor_node: Option<String>,
    pub explanation: String,
    pub allocation_id_on_last_status_update: Option<i64>,
}

/// ClusterPersistentTasksCustomMetadata: the last allocation id and the
/// tasks
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClusterPersistentTasks {
    pub last_allocation_id: i64,
    pub tasks: Vec<PersistentTask>,
}

impl ClusterPersistentTasks {
    /// The stored form (Metadata.XContentContext.GATEWAY): no allocation ids
    /// or assignments
    pub fn to_gateway(&self) -> SmileValue {
        let tasks = self
            .tasks
            .iter()
            .map(|t| {
                SmileValue::Object(vec![
                    ("id".into(), SmileValue::String(t.id.clone())),
                    (
                        "task".into(),
                        SmileValue::Object(vec![(
                            t.task_name.clone(),
                            SmileValue::Object(vec![("params".into(), t.params.clone())]),
                        )]),
                    ),
                ])
            })
            .collect();
        SmileValue::Object(vec![
            ("last_allocation_id".into(), SmileValue::Long(self.last_allocation_id)),
            ("tasks".into(), SmileValue::Array(tasks)),
        ])
    }

    /// PersistentTasksCustomMetadata's parser over the stored form: each
    /// task with the initial assignment (allocation id 0)
    pub fn from_gateway(v: &SmileValue) -> Result<ClusterPersistentTasks, EsException> {
        let bad = |what: &str| EsException::internal(format!("the stored [{TYPE}] custom has {what}"));
        let last_allocation_id = v.get("last_allocation_id").and_then(SmileValue::as_i64).unwrap_or(0);
        let mut tasks = Vec::new();
        if let Some(SmileValue::Array(stored)) = v.get("tasks") {
            for t in stored {
                let id = t.get("id").and_then(SmileValue::as_str).ok_or_else(|| bad("a task without an id"))?;
                let Some(SmileValue::Object(task)) = t.get("task") else { return Err(bad("a task without its [task]")) };
                let [(task_name, body)] = task.as_slice() else { return Err(bad("a task that is not one named task")) };
                if body.get("state").is_some() {
                    return Err(EsException::not_supported(format!(
                        "the persistent task [{id}] with a state is not supported yet"
                    )));
                }
                tasks.push(PersistentTask {
                    id: id.to_string(),
                    task_name: task_name.clone(),
                    params: body.get("params").cloned().unwrap_or(SmileValue::Object(Vec::new())),
                    allocation_id: 0,
                    executor_node: None,
                    explanation: INITIAL_ASSIGNMENT_EXPLANATION.to_string(),
                    allocation_id_on_last_status_update: None,
                });
            }
        }
        Ok(ClusterPersistentTasks { last_allocation_id, tasks })
    }

    /// The API form (Metadata.CONTEXT_MODE_API): with the allocation ids
    /// and the assignments
    pub fn api_json(&self) -> serde_json::Value {
        let tasks: Vec<serde_json::Value> = self
            .tasks
            .iter()
            .map(|t| {
                let mut task = serde_json::Map::new();
                task.insert("id".into(), t.id.clone().into());
                let mut named = serde_json::Map::new();
                named.insert(t.task_name.clone(), serde_json::json!({ "params": t.params.to_json() }));
                task.insert("task".into(), serde_json::Value::Object(named));
                task.insert("allocation_id".into(), t.allocation_id.into());
                task.insert(
                    "assignment".into(),
                    serde_json::json!({ "executor_node": t.executor_node, "explanation": t.explanation }),
                );
                if let Some(a) = t.allocation_id_on_last_status_update {
                    task.insert("allocation_id_on_last_status_update".into(), a.into());
                }
                serde_json::Value::Object(task)
            })
            .collect();
        serde_json::json!({ "last_allocation_id": self.last_allocation_id, "tasks": tasks })
    }

    /// PersistentTasks.Builder.getNextAllocationId
    fn next_allocation_id(&mut self) -> i64 {
        self.last_allocation_id += 1;
        self.last_allocation_id
    }
}

/// The tasks as the live state holds them, else as stored
fn current(gateway: &GatewayState) -> Result<ClusterPersistentTasks, EsException> {
    if let Some(live) = &gateway.persistent_tasks {
        return Ok(live.clone());
    }
    match gateway.cluster_custom(TYPE) {
        None => Ok(ClusterPersistentTasks::default()),
        Some(v) => ClusterPersistentTasks::from_gateway(v),
    }
}

impl IndicesService {
    /// The cluster's persistent tasks, with their assignments
    pub fn cluster_persistent_tasks(&self) -> Result<ClusterPersistentTasks, EsException> {
        current(&self.gateway.lock().unwrap())
    }

    /// The elected master once the state is recovered: the health node task
    /// created (PersistentTaskLifecycleManager) and every task without an
    /// executor node assigned (reassignTasks) to `local`, the least loaded
    /// data node; a new state published when they changed. Returns the
    /// tasks assigned to this node, each with its allocation id.
    pub fn assign_persistent_tasks(&self, local: &str) -> Result<Vec<PersistentTask>, EsException> {
        let mut gateway = self.gateway.task();
        let mut tasks = current(&gateway)?;
        let initial = tasks.clone();
        if !tasks.tasks.iter().any(|t| t.id == HEALTH_NODE_TASK) {
            let allocation_id = tasks.next_allocation_id();
            tasks.tasks.push(PersistentTask {
                id: HEALTH_NODE_TASK.to_string(),
                task_name: HEALTH_NODE_TASK.to_string(),
                params: SmileValue::Object(Vec::new()),
                allocation_id,
                executor_node: Some(local.to_string()),
                explanation: String::new(),
                allocation_id_on_last_status_update: None,
            });
        }
        for i in 0..tasks.tasks.len() {
            if tasks.tasks[i].executor_node.is_none() {
                if tasks.tasks[i].task_name != HEALTH_NODE_TASK {
                    return Err(EsException::not_supported(format!(
                        "running the persistent task [{}] is not supported yet",
                        tasks.tasks[i].task_name
                    )));
                }
                // PersistentTask(task, allocationId, assignment): the last
                // status update is the previous allocation's
                let allocation_id = tasks.next_allocation_id();
                let t = &mut tasks.tasks[i];
                t.allocation_id_on_last_status_update = Some(t.allocation_id);
                t.allocation_id = allocation_id;
                t.executor_node = Some(local.to_string());
                t.explanation = String::new();
            }
        }
        if tasks != initial {
            gateway.set_cluster_custom(TYPE, Some(tasks.to_gateway())).map_err(|e| EsException::internal(e.to_string()))?;
            gateway.persistent_tasks = Some(tasks.clone());
            gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(e.to_string()))?;
        }
        Ok(tasks.tasks.into_iter().filter(|t| t.executor_node.as_deref() == Some(local)).collect())
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn the_stored_form_drops_the_assignments() {
        let mut tasks = ClusterPersistentTasks::default();
        let allocation_id = tasks.next_allocation_id();
        tasks.tasks.push(PersistentTask {
            id: HEALTH_NODE_TASK.into(),
            task_name: HEALTH_NODE_TASK.into(),
            params: SmileValue::Object(Vec::new()),
            allocation_id,
            executor_node: Some("n1".into()),
            explanation: String::new(),
            allocation_id_on_last_status_update: None,
        });
        let back = ClusterPersistentTasks::from_gateway(&tasks.to_gateway()).unwrap();
        assert_eq!(back.last_allocation_id, 1);
        assert_eq!(back.tasks[0].allocation_id, 0);
        assert_eq!(back.tasks[0].executor_node, None);
        assert_eq!(back.tasks[0].explanation, "waiting for initial assignment");
        assert_eq!(
            tasks.api_json(),
            serde_json::json!({
                "last_allocation_id": 1,
                "tasks": [{
                    "id": "health-node",
                    "task": {"health-node": {"params": {}}},
                    "allocation_id": 1,
                    "assignment": {"executor_node": "n1", "explanation": ""}
                }]
            })
        );
    }
}
