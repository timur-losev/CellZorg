// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestListTasksAction.java,
//   rest/action/admin/cluster/RestGetTaskAction.java,
//   rest/action/admin/cluster/RestCancelTasksAction.java,
//   rest/action/cat/RestTasksAction.java,
//   action/support/tasks/BaseTasksRequest.java (match, validate),
//   action/support/tasks/TransportTasksAction.java (doExecute,
//     resolveNodes, processTasks, the [n] node request),
//   action/admin/cluster/node/tasks/list/TransportListTasksAction.java,
//   action/admin/cluster/node/tasks/list/ListTasksResponse.java,
//   action/admin/cluster/node/tasks/list/TaskGroup.java,
//   action/admin/cluster/node/tasks/get/TransportGetTaskAction.java,
//   action/admin/cluster/node/tasks/get/GetTaskRequest.java (validate),
//   action/admin/cluster/node/tasks/cancel/TransportCancelTasksAction.java,
//   action/admin/cluster/node/tasks/cancel/CancelTasksRequest.java,
//   action/support/tasks/BaseTasksResponse.java (toXContentCommon),
//   tasks/TaskResult.java (innerToXContent)
//
// GET /_tasks, GET /_tasks/{task_id}, POST /_tasks[/{task_id}]/_cancel and
// GET /_cat/tasks over this node's task manager.
//
// A task that is not running is looked up in the `.tasks` index, where
// the tasks run with wait_for_completion=false store their results
// (task_results.rs).

use std::sync::Arc;
use std::time::Duration;

use es_data::glob::simple_match_any;
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;
use crate::tasks::{NewTask, Task, TaskId, TaskInfo};

/// TransportListTasksAction.TYPE
const LIST_ACTION: &str = "cluster:monitor/tasks/lists";
/// TransportCancelTasksAction.NAME
const CANCEL_ACTION: &str = "cluster:admin/tasks/cancel";
/// TransportListTasksAction.RELOCATABLE_ACTIONS: ReindexAction.NAME
const RELOCATABLE_ACTIONS: &[&str] = &["indices:data/write/reindex"];
/// DEFAULT_WAIT_FOR_COMPLETION_TIMEOUT
const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// CancelTasksRequest.DEFAULT_REASON
const DEFAULT_REASON: &str = "by user request";

/// The fields of a BaseTasksRequest the REST handlers set.
struct TasksRequest {
    nodes: Vec<String>,
    actions: Vec<String>,
    target: TaskId,
    parent: TaskId,
    detailed: bool,
    wait_for_completion: bool,
    timeout: Option<Duration>,
    /// CancelTasksRequest.excludeChildTasks: no task with a parent matches
    exclude_child_tasks: bool,
}

impl TasksRequest {
    /// BaseTasksRequest.canMatchAction
    fn can_match_action(&self, action: &str) -> bool {
        self.actions.is_empty() || simple_match_any(&self.actions, action)
    }

    /// BaseTasksRequest.matchesActionAndParent
    fn matches_action_and_parent(&self, task: &Task) -> bool {
        self.can_match_action(&task.action) && (!self.parent.is_set() || self.parent == task.parent)
    }

    /// BaseTasksRequest.match: with a target, its id too
    fn matches(&self, task: &Task) -> bool {
        self.matches_action_and_parent(task) && (!self.target.is_set() || self.target.id == task.id)
    }

    /// BaseTasksRequest.validate
    fn validate(&self) -> Result<(), EsException> {
        if self.target.is_set() && !self.nodes.is_empty() {
            return Err(EsException::validation(&["task id cannot be used together with node ids".to_string()]));
        }
        Ok(())
    }
}

fn split(req: &RestRequest, name: &str) -> Vec<String> {
    req.param(name).map(|v| split_string_by_comma(&v)).unwrap_or_default()
}

/// RestUtils.getTimeout
pub(crate) fn timeout(req: &RestRequest) -> Result<Option<Duration>, EsException> {
    Ok(req.param_as_time("timeout")?.map(|t| Duration::from_millis(t.max(0) as u64)))
}

/// RestListTasksAction.generateListTasksRequest
fn list_request(req: &RestRequest) -> Result<TasksRequest, EsException> {
    let detailed = req.param_as_bool("detailed", false)?;
    let nodes = split(req, "nodes");
    let actions = split(req, "actions");
    let parent = TaskId::parse(req.param("parent_task_id").as_deref())?;
    let wait_for_completion = req.param_as_bool("wait_for_completion", false)?;
    let timeout = timeout(req)?;
    Ok(TasksRequest { nodes, actions, target: TaskId::empty(), parent, detailed, wait_for_completion, timeout, exclude_child_tasks: false })
}

/// What the nodes answered: task infos, the tasks the operation failed
/// on (TaskOperationFailure: the task's id and the failure), and the
/// nodes that failed.
#[derive(Default)]
pub(crate) struct TasksResponse {
    pub(crate) tasks: Vec<TaskInfo>,
    pub(crate) task_failures: Vec<(i64, EsException)>,
    pub(crate) node_failures: Vec<EsException>,
}

/// FailedNodeException
pub(crate) fn failed_node(node_id: &str, cause: EsException) -> EsException {
    EsException::new("failed_node_exception", format!("Failed node [{node_id}]"), 500)
        .with_meta("node_id", node_id)
        .with_cause(cause)
}

/// TransportTasksAction.resolveNodes: the target's node, else the nodes
/// requested. Whether this node is one of them; a target on another node
/// is a node that is not in the cluster.
fn resolve_nodes(node: &Node, request: &TasksRequest) -> Result<Result<bool, EsException>, EsException> {
    if request.target.is_set() {
        return Ok(match target_node_failure(node, &request.target) {
            None => Ok(true),
            Some(failure) => Err(failure),
        });
    }
    Ok(Ok(crate::nodes_info::resolve_nodes(&node.local, &request.nodes)?))
}

/// A target task on a node other than this one: the node is not in the
/// cluster.
pub(crate) fn target_node_failure(node: &Node, target: &TaskId) -> Option<EsException> {
    if target.node_id == node.local.id {
        return None;
    }
    let id = &target.node_id;
    Some(failed_node(
        id,
        EsException::new("no_such_node_exception", format!("No such node [{id}]"), 404).with_meta("node_id", id),
    ))
}

/// The node request (`<action>[n]`): a cancellable child of the current
/// task with its headers, registered on this node by the transport
/// handler of the node request (type `transport`).
pub(crate) fn node_task<'m>(node: &'m Node, action: &str) -> crate::tasks::TaskGuard<'m> {
    let parent = crate::tasks::current().map_or_else(TaskId::empty, |t| TaskId::new(&node.local.id, t.id));
    let headers = crate::tasks::current().map(|t| t.headers.clone()).unwrap_or_default();
    node.tasks.register(NewTask {
        kind: "transport",
        action: &format!("{action}[n]"),
        description: String::new(),
        parent,
        headers,
        cancellable: true,
    })
}

/// One pass of TransportListTasksAction over this node.
fn list_pass(node: &Node, request: &TasksRequest) -> TasksResponse {
    let mut response = TasksResponse::default();
    match resolve_nodes(node, request) {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return response,
        Ok(Err(failure)) | Err(failure) => {
            response.node_failures.push(failure);
            return response;
        }
    }
    let _node_task = node_task(node, LIST_ACTION);
    let tasks: Vec<Arc<Task>> = node.tasks.tasks().into_iter().filter(|t| request.matches(t)).collect();
    if request.wait_for_completion {
        // it makes no sense to wait for list tasks: it would wait for itself
        let waited: Vec<i64> = tasks.iter().filter(|t| !t.action.starts_with(LIST_ACTION)).map(|t| t.id).collect();
        let timeout = request.timeout.unwrap_or(DEFAULT_WAIT_TIMEOUT);
        if !node.tasks.wait_removed(&waited, timeout) {
            response.node_failures.push(failed_node(&node.local.id, timed_out(timeout)));
            return response;
        }
    }
    response.tasks = tasks.iter().map(|t| t.info(&node.local.id, request.detailed)).collect();
    response
}

/// ElasticsearchTimeoutException of SubscribableListener.addTimeout
fn timed_out(timeout: Duration) -> EsException {
    let millis = timeout.as_millis() as i64;
    let text = es_index::settings::human_readable_time(millis, 1_000_000);
    EsException::new("timeout_exception", format!("timed out after [{text}/{millis}ms]"), 429)
}

/// TransportListTasksAction.doExecute: a request that can match a
/// relocatable action (reindex) lists twice, the second pass winning
/// (tasks keyed by id in its order; no task here relocates).
fn list(node: &Node, request: &TasksRequest) -> TasksResponse {
    if !RELOCATABLE_ACTIONS.iter().any(|a| request.can_match_action(a)) {
        return list_pass(node, request);
    }
    let first = TasksRequest { wait_for_completion: false, ..request.clone_fields() };
    let _ = list_pass(node, &first);
    list_pass(node, request)
}

impl TasksRequest {
    fn clone_fields(&self) -> TasksRequest {
        TasksRequest {
            nodes: self.nodes.clone(),
            actions: self.actions.clone(),
            target: self.target.clone(),
            parent: self.parent.clone(),
            detailed: self.detailed,
            wait_for_completion: self.wait_for_completion,
            timeout: self.timeout,
            exclude_child_tasks: self.exclude_child_tasks,
        }
    }
}

// ---------------------------------------------------------- rendering

/// BaseTasksResponse.toXContentCommon: the task failures
/// (TaskOperationFailure.toXContent), then the node failures
pub(crate) fn common(b: &mut XContentBuilder, response: &TasksResponse, local_node_id: &str) {
    if !response.task_failures.is_empty() {
        b.start_array("task_failures");
        for (task_id, e) in &response.task_failures {
            b.start_object(None);
            b.field_i64("task_id", *task_id);
            b.field_str("node_id", local_node_id);
            b.field_str("status", crate::index_block::status_name(e.status));
            b.field_name("reason");
            b.value_raw(&format!("{{{}}}", crate::rest::exception_fields(e, false)));
            b.end_object();
        }
        b.end_array();
    }
    if !response.node_failures.is_empty() {
        b.start_array("node_failures");
        for e in &response.node_failures {
            b.value_raw(&format!("{{{}}}", crate::rest::exception_fields(e, false)));
        }
        b.end_array();
    }
}

fn task_object(b: &mut XContentBuilder, info: &TaskInfo) {
    b.start_object(None);
    info.to_xcontent(b, true);
    b.end_object();
}

/// A group built by ListTasksResponse.buildTaskGroups.
struct Group {
    info: TaskInfo,
    children: Vec<Group>,
}

/// ListTasksResponse.buildTaskGroups: the tasks put into a
/// HashMap<TaskId, Builder>, then each (in that map's order) added to its
/// parent's children, or made top-level when its parent is not listed.
fn task_groups(tasks: &[TaskInfo]) -> Vec<Group> {
    let hashes: Vec<i32> = tasks.iter().map(|t| t.task_id.java_hash()).collect();
    let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
    let parent_of = |i: usize| -> Option<usize> {
        let p = &tasks[i].parent;
        if p.is_set() {
            tasks.iter().position(|t| &t.task_id == p)
        } else {
            None
        }
    };
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); tasks.len()];
    let mut top: Vec<usize> = Vec::new();
    for &i in &order {
        match parent_of(i) {
            Some(p) => children[p].push(i),
            None => top.push(i),
        }
    }
    fn build(i: usize, tasks: &[TaskInfo], children: &[Vec<usize>]) -> Group {
        Group { info: tasks[i].clone(), children: children[i].iter().map(|&c| build(c, tasks, children)).collect() }
    }
    top.into_iter().map(|i| build(i, tasks, &children)).collect()
}

/// TaskGroup.toXContent
fn group_xcontent(b: &mut XContentBuilder, g: &Group) {
    b.start_object(None);
    g.info.to_xcontent(b, true);
    if !g.children.is_empty() {
        b.start_array("children");
        for c in &g.children {
            group_xcontent(b, c);
        }
        b.end_array();
    }
    b.end_object();
}

/// RestListTasksAction.listTasksResponseListener: the response grouped
/// by node, by parent or not at all.
pub(crate) fn render(node: &Node, response: &TasksResponse, group_by: &str, human: bool) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    common(&mut b, response, &node.local.id);
    match group_by {
        "nodes" => {
            // ListTasksResponse.groupedByNode: getPerNodeTasks
            b.start_object(Some("nodes"));
            if !response.tasks.is_empty() {
                let local = &node.local;
                b.start_object(Some(&local.id));
                b.field_str("name", &local.name);
                b.field_str("transport_address", &local.transport_address);
                b.field_str("host", &local.host_name);
                b.field_str("ip", &local.transport_address);
                b.start_array("roles");
                for role in &local.roles {
                    b.value_str(role);
                }
                b.end_array();
                if !local.attributes.is_empty() {
                    b.start_object(Some("attributes"));
                    for (k, v) in &local.attributes {
                        b.field_str(k, v);
                    }
                    b.end_object();
                }
                b.start_object(Some("tasks"));
                for t in &response.tasks {
                    b.field_name(&t.task_id.to_string());
                    task_object(&mut b, t);
                }
                b.end_object();
                b.end_object();
            }
            b.end_object();
        }
        "parents" => {
            b.start_object(Some("tasks"));
            for g in task_groups(&response.tasks) {
                b.field_name(&g.info.task_id.to_string());
                group_xcontent(&mut b, &g);
            }
            b.end_object();
        }
        _ => {
            b.start_array("tasks");
            for t in &response.tasks {
                task_object(&mut b, t);
            }
            b.end_array();
        }
    }
    b.end_object();
    b.into_string()
}

/// The group_by parameter (default nodes), checked once the request is
/// prepared.
fn group_by(req: &RestRequest) -> String {
    req.param("group_by").unwrap_or_else(|| "nodes".to_string())
}

pub(crate) fn check_group_by(group_by: &str) -> Result<(), EsException> {
    match group_by {
        "nodes" | "parents" | "none" => Ok(()),
        other => Err(EsException::illegal_argument(format!(
            "[group_by] must be one of [nodes], [parents] or [none] but was [{other}]"
        ))),
    }
}

/// GET /_tasks
pub fn list_tasks(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let request = list_request(req)?;
    let group_by = group_by(req);
    req.finish_prepare()?;
    check_group_by(&group_by)?;
    request.validate()?;
    let response = list(node, &request);
    Ok(Response::json(200, render(node, &response, &group_by, req.human())))
}

/// POST /_tasks/_cancel and /_tasks/{task_id}/_cancel
pub fn cancel_tasks(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let nodes = split(req, "nodes");
    let target = TaskId::parse(req.param("task_id").as_deref())?;
    let actions = split(req, "actions");
    let parent = TaskId::parse(req.param("parent_task_id").as_deref())?;
    let group_by = group_by(req);
    let wait_for_completion = req.param_as_bool("wait_for_completion", false)?;
    req.finish_prepare()?;
    check_group_by(&group_by)?;
    let request = TasksRequest {
        nodes,
        actions,
        target,
        parent,
        detailed: false,
        wait_for_completion,
        timeout: None,
        exclude_child_tasks: false,
    };
    request.validate()?;
    let response = cancel(node, &request);
    Ok(Response::json(200, render(node, &response, &group_by, req.human())))
}

/// TransportCancelTasksAction.doExecute: a request that can match a
/// relocatable action runs twice, the first time without waiting, and the
/// passes are merged (the second wins).
fn cancel(node: &Node, request: &TasksRequest) -> TasksResponse {
    let mut response = if RELOCATABLE_ACTIONS.iter().any(|a| request.can_match_action(a)) {
        let first = cancel_pass(node, &TasksRequest { wait_for_completion: false, ..request.clone_fields() });
        let second = cancel_pass(node, &request);
        merge(first, second)
    } else {
        cancel_pass(node, &request)
    };
    // newResponse: a target that no node found
    if request.target.is_set() && response.tasks.is_empty() && response.node_failures.is_empty() {
        let target = &request.target;
        response.node_failures.push(failed_node(
            &target.node_id,
            EsException::new("resource_not_found_exception", format!("task [{target}] is not found"), 404),
        ));
    }
    response
}

/// TransportListTasksAction for the tasks of `actions`, detailed or not,
/// without waiting.
pub(crate) fn list_actions(node: &Node, actions: &[&str], detailed: bool) -> TasksResponse {
    let request = TasksRequest {
        nodes: Vec::new(),
        actions: actions.iter().map(|a| a.to_string()).collect(),
        target: TaskId::empty(),
        parent: TaskId::empty(),
        detailed,
        wait_for_completion: false,
        timeout: None,
        exclude_child_tasks: false,
    };
    list(node, &request)
}

/// TransportCancelTasksAction for one target task of `actions`, its child
/// tasks excluded, without waiting.
pub(crate) fn cancel_target(node: &Node, target: &TaskId, actions: &[&str]) -> TasksResponse {
    let request = TasksRequest {
        nodes: Vec::new(),
        actions: actions.iter().map(|a| a.to_string()).collect(),
        target: target.clone(),
        parent: TaskId::empty(),
        detailed: false,
        wait_for_completion: false,
        timeout: None,
        exclude_child_tasks: true,
    };
    cancel(node, &request)
}

/// mergeResponses: the second pass's tasks, then those only the first
/// found; node failures once per node, the second pass's first.
fn merge(first: TasksResponse, second: TasksResponse) -> TasksResponse {
    let mut tasks = second.tasks;
    for t in first.tasks {
        if !tasks.iter().any(|s| s.task_id == t.task_id) {
            tasks.push(t);
        }
    }
    let node_of = |e: &EsException| e.metadata.iter().find(|(k, _)| k == "node_id").map(|(_, v)| v.clone());
    let mut node_failures: Vec<EsException> = Vec::new();
    for f in second.node_failures.into_iter().chain(first.node_failures) {
        if !node_failures.iter().any(|g| node_of(g) == node_of(&f)) {
            node_failures.push(f);
        }
    }
    TasksResponse { tasks, task_failures: Vec::new(), node_failures }
}

/// One fan-out of TransportCancelTasksAction over the nodes requested
/// (every node when none is: a target is looked for everywhere).
fn cancel_pass(node: &Node, request: &TasksRequest) -> TasksResponse {
    let mut response = TasksResponse::default();
    match crate::nodes_info::resolve_nodes(&node.local, &request.nodes) {
        Ok(true) => {}
        Ok(false) => return response,
        Err(e) => {
            response.node_failures.push(e);
            return response;
        }
    }
    let node_task = node_task(node, CANCEL_ACTION);
    let tasks = match cancellable_targets(node, request) {
        Ok(tasks) => tasks,
        Err(e) => {
            response.node_failures.push(failed_node(&node.local.id, e));
            return response;
        }
    };
    let mut infos = Vec::new();
    for task in tasks {
        // TransportCancelTasksAction.taskOperation
        node.tasks.cancel_task_and_descendants(&task, DEFAULT_REASON, request.wait_for_completion);
        infos.push(task.info(&node.local.id, false));
    }
    // a node request that cancelled itself fails as cancelled
    if let Err(e) = node_task.task.ensure_not_cancelled() {
        response.node_failures.push(failed_node(&node.local.id, e));
        return response;
    }
    response.tasks = infos;
    response
}

/// TransportCancelTasksAction.processTasks: the target (when it is a
/// cancellable task the request matches), else every cancellable task the
/// request matches.
fn cancellable_targets(node: &Node, request: &TasksRequest) -> Result<Vec<Arc<Task>>, EsException> {
    // CancelTasksRequest.match: cancellable and matching action and parent
    let matches = |t: &Task| {
        t.cancellable && request.matches_action_and_parent(t) && !(request.exclude_child_tasks && t.parent.is_set())
    };
    if request.target.is_set() {
        let target = &request.target;
        // a task of this node: another node's task is never found here
        // (no task relocates)
        let found = if target.node_id == node.local.id { node.tasks.get(target.id) } else { None };
        if let Some(task) = found {
            if !task.cancellable {
                return Err(EsException::illegal_argument(format!("task [{target}] doesn't support cancellation")));
            }
            if !matches(&task) {
                return Err(EsException::illegal_argument(format!("task [{target}] doesn't support this operation")));
            }
            return Ok(vec![task]);
        }
        return Ok(Vec::new());
    }
    Ok(node.tasks.cancellable_tasks().into_iter().filter(|t| matches(t)).collect())
}

/// GET /_tasks/{task_id}
pub fn get_task(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let task_id = TaskId::parse(req.param("task_id").as_deref())?;
    let wait_for_completion = req.param_as_bool("wait_for_completion", false)?;
    let _follow_relocations = req.param_as_bool("follow_relocations", true)?;
    let timeout = timeout(req)?;
    req.finish_prepare()?;
    // GetTaskRequest.validate
    if !task_id.is_set() {
        return Err(EsException::validation(&["task id is required".to_string()]));
    }
    task_result_body(node, &task_id, wait_for_completion, timeout, req.human()).map(|body| Response::json(200, body))
}

/// TransportGetTaskAction.doExecute for a set task id: the TaskResult as
/// GetTaskResponse renders it.
pub(crate) fn task_result_body(
    node: &Node,
    task_id: &TaskId,
    wait_for_completion: bool,
    timeout: Option<Duration>,
    human: bool,
) -> Result<String, EsException> {
    let task_id = task_id.clone();
    if task_id.node_id != node.local.id {
        // the node is not part of the cluster: look the task up in the
        // results index
        return match crate::task_results::finished_task(node, &task_id, human) {
            Ok(body) => Ok(body),
            Err(e) if e.error_type == "resource_not_found_exception" => Err(EsException::new(
                "resource_not_found_exception",
                format!(
                    "task [{task_id}] belongs to the node [{}] which isn't part of the cluster and there is no record of the task",
                    task_id.node_id
                ),
                404,
            )
            .with_cause(e)),
            Err(e) => Err(e),
        };
    }
    let Some(running) = node.tasks.get(task_id.id) else {
        return crate::task_results::finished_task(node, &task_id, human);
    };
    if wait_for_completion {
        let timeout = timeout.unwrap_or(DEFAULT_WAIT_TIMEOUT);
        if !node.tasks.wait_removed(&[running.id], timeout) {
            return Err(timed_out(timeout));
        }
        // waitedForCompletion: the stored result, else the snapshot taken
        // when the wait ended, completed
        let info = running.info(&node.local.id, true);
        return match crate::task_results::finished_task(node, &task_id, human) {
            Ok(body) => Ok(body),
            Err(e) if e.error_type == "resource_not_found_exception" => Ok(task_result(true, &info, human)),
            Err(e) => Err(e),
        };
    }
    let info = running.info(&node.local.id, true);
    Ok(task_result(false, &info, human))
}

/// TaskResult.innerToXContent of a result without error or response
fn task_result(completed: bool, info: &TaskInfo, human: bool) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_bool("completed", completed);
    b.start_object(Some("task"));
    info.to_xcontent(&mut b, true);
    b.end_object();
    b.end_object();
    b.into_string()
}

// ---------------------------------------------------------- cat

/// RestTasksAction.getTableWithHeader
fn cat_table(req: &RestRequest) -> Table {
    let detailed = req.param_as_bool("detailed", false).unwrap_or(false);
    let mut t = Table::new();
    t.start_headers();
    t.add_cell_attr("id", "default:false;desc:id of the task with the node");
    t.add_cell_attr("action", "alias:ac;desc:task action");
    t.add_cell_attr("task_id", "alias:ti;desc:unique task id");
    t.add_cell_attr("parent_task_id", "alias:pti;desc:parent task id");
    t.add_cell_attr("type", "alias:ty;desc:task type");
    t.add_cell_attr("start_time", "alias:start;desc:start time in ms");
    t.add_cell_attr("timestamp", "alias:ts,hms,hhmmss;desc:start time in HH:MM:SS");
    t.add_cell_attr("running_time_ns", "default:false;alias:time;desc:running time ns");
    t.add_cell_attr("running_time", "default:true;alias:time;desc:running time");
    t.add_cell_attr("node_id", "default:false;alias:ni;desc:unique node id");
    t.add_cell_attr("ip", "default:true;alias:i;desc:ip address");
    t.add_cell_attr("port", "default:false;alias:po;desc:bound transport port");
    t.add_cell_attr("node", "default:true;alias:n;desc:node name");
    t.add_cell_attr("version", "default:false;alias:v;desc:es version");
    t.add_cell_attr("x_opaque_id", "default:false;alias:x;desc:X-Opaque-ID header");
    if detailed {
        t.add_cell_attr("description", "default:true;alias:desc;desc:task action");
    }
    t.end_headers();
    t
}

/// RestTasksAction.FORMATTER: HH:mm:ss in UTC
fn hh_mm_ss(millis: i64) -> String {
    let secs = millis.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// RestTasksAction.buildRow
fn cat_row(t: &mut Table, node: &Node, full_id: bool, detailed: bool, info: &TaskInfo) {
    let local = &node.local;
    t.start_row();
    t.add_cell(Value::Long(info.task_id.id));
    t.add_cell(info.action.as_str());
    t.add_cell(info.task_id.to_string());
    if info.parent.is_set() {
        t.add_cell(info.parent.to_string());
    } else {
        t.add_cell("-");
    }
    t.add_cell(info.kind);
    t.add_cell(Value::Long(info.start_time));
    t.add_cell(hh_mm_ss(info.start_time));
    t.add_cell(Value::Long(info.running_time_nanos));
    t.add_cell(Value::Time { duration: info.running_time_nanos, nanos_per_unit: 1 });
    let node_id = &info.task_id.node_id;
    t.add_cell(if full_id { node_id.clone() } else { node_id.chars().take(4).collect() });
    t.add_cell(local.host_address.as_str());
    let port = local.transport_address.rsplit_once(':').and_then(|(_, p)| p.parse::<i32>().ok());
    t.add_cell(Value::opt_int(port));
    t.add_cell(local.name.as_str());
    t.add_cell(crate::root::VERSION_NUMBER);
    t.add_cell(info.headers.iter().find(|(k, _)| k == crate::tasks::X_OPAQUE_ID).map_or("-", |(_, v)| v.as_str()));
    if detailed {
        t.add_cell(Value::opt_str(info.description.as_deref()));
    }
    t.end_row();
}

/// RestTasksAction.buildGroups: each level sorted by start time (stable)
fn cat_groups(t: &mut Table, node: &Node, full_id: bool, detailed: bool, groups: &[Group]) {
    let mut sorted: Vec<&Group> = groups.iter().collect();
    sorted.sort_by_key(|g| g.info.start_time);
    for g in sorted {
        cat_row(t, node, full_id, detailed, &g.info);
        cat_groups(t, node, full_id, detailed, &g.children);
    }
}

/// GET /_cat/tasks
pub fn cat_tasks(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // RESPONSE_PARAMS: the cat parameters and `detailed`
    req.param("detailed");
    cat_request(req, cat_table, |req| {
        let request = list_request(req)?;
        req.finish_prepare()?;
        request.validate()?;
        let response = list(node, &request);
        // read after the request is prepared, as buildTable reads it
        let full_id = req.param_as_bool("full_id", false)?;
        let mut table = cat_table(req);
        cat_groups(&mut table, node, full_id, request.detailed, &task_groups(&response.tasks));
        build_response(&table, req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_print_in_utc() {
        assert_eq!(hh_mm_ss(0), "00:00:00");
        assert_eq!(hh_mm_ss(3_723_000), "01:02:03");
        assert_eq!(hh_mm_ss(86_400_000 + 1_000), "00:00:01");
    }

    #[test]
    fn group_by_takes_three_values() {
        assert!(check_group_by("parents").is_ok());
        assert_eq!(
            check_group_by("x").unwrap_err().reason,
            "[group_by] must be one of [nodes], [parents] or [none] but was [x]"
        );
    }
}
