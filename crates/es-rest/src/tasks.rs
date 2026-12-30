// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   tasks/Task.java, tasks/CancellableTask.java, tasks/TaskId.java,
//   tasks/TaskInfo.java (toXContent), tasks/TaskCancelledException.java,
//   tasks/TaskManager.java (register, unregister, getTasks,
//     getCancellableTasks), tasks/TaskCancellationService.java
//     (cancelTaskAndDescendants on one node),
//   action/ActionModule.java (copyRequestHeadersToThreadContext),
//   rest/RestUtils.java (extractTraceId)
//
// The node's task manager: every action a request runs is a task while it
// runs, with an id unique on the node, its action name, its type (the
// channel it came in on), its parent, the request headers that identify it
// and its start. A cancellable task can be cancelled; the work checks the
// flag where Elasticsearch checks it and gives up with
// task_cancelled_exception.
//
// JVM artifacts: the listeners Elasticsearch registers to hear of removed
// tasks become a condition variable; the cancellable-task tracker and its
// channel bookkeeping (a closed HTTP channel cancels its tasks) are not
// modelled, as this node answers a request on the thread that reads it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use core_codec_lucene::java_hash::{hash_code_order, hash_map_order, string_hash_code};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

/// Task.X_OPAQUE_ID_HTTP_HEADER
pub const X_OPAQUE_ID: &str = "X-Opaque-Id";
/// Task.TRACE_PARENT_HTTP_HEADER
const TRACE_PARENT: &str = "traceparent";
/// Task.TRACE_ID
const TRACE_ID: &str = "trace.id";
/// Task.X_ELASTIC_PRODUCT_ORIGIN_HTTP_HEADER
const PRODUCT_ORIGIN: &str = "X-elastic-product-origin";
/// http.max_header_size (default 16kb): TaskManager's bound on the
/// headers a task keeps
const MAX_HEADER_SIZE: i64 = 16 * 1024;

/// TaskId: a node id and a task number; "unset" (EMPTY_TASK_ID) when there
/// is none.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskId {
    pub node_id: String,
    pub id: i64,
}

impl TaskId {
    /// TaskId.EMPTY_TASK_ID
    pub fn empty() -> TaskId {
        TaskId { node_id: String::new(), id: -1 }
    }

    pub fn new(node_id: &str, id: i64) -> TaskId {
        TaskId { node_id: node_id.to_string(), id }
    }

    /// new TaskId(String): `node:number`, or unset when empty or "unset".
    /// Strings.split cuts at the first ':' only.
    pub fn parse(s: Option<&str>) -> Result<TaskId, EsException> {
        match s {
            Some(s) if !s.is_empty() && s != "unset" => {
                let malformed = || EsException::illegal_argument(format!("malformed task id {s}"));
                let (node, id) = s.split_once(':').ok_or_else(malformed)?;
                // Long.parseLong's NumberFormatException is the cause
                let id = crate::rest::java_parse_long(id)
                    .ok_or_else(|| malformed().with_cause(crate::rest::number_format(id)))?;
                Ok(TaskId { node_id: node.to_string(), id })
            }
            _ => Ok(TaskId::empty()),
        }
    }

    pub fn is_set(&self) -> bool {
        self.id != -1
    }
}

impl std::fmt::Display for TaskId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_set() {
            write!(f, "{}:{}", self.node_id, self.id)
        } else {
            f.write_str("unset")
        }
    }
}

/// Long.hashCode
fn long_hash(v: i64) -> i32 {
    (v ^ ((v as u64) >> 32) as i64) as i32
}

impl TaskId {
    /// TaskId.hashCode
    pub fn java_hash(&self) -> i32 {
        string_hash_code(&self.node_id).wrapping_mul(31).wrapping_add(long_hash(self.id))
    }
}

/// A running task (Task, or CancellableTask when `cancellable`).
#[derive(Debug)]
pub struct Task {
    pub id: i64,
    /// the channel type: `transport`, or `direct` for a request the node
    /// sent itself
    pub kind: &'static str,
    pub action: String,
    pub description: String,
    pub parent: TaskId,
    /// the headers it was registered with, in java.util.HashMap order
    pub headers: Vec<(String, String)>,
    /// System.currentTimeMillis() at registration
    pub start_millis: i64,
    start: Instant,
    pub cancellable: bool,
    reason: OnceLock<String>,
    /// the description of a request parsed once the task runs
    /// (Task.getDescription of the action's request)
    described: OnceLock<String>,
    /// Task.getStatus: a running action's status
    status: Mutex<Option<StatusRef>>,
}

/// A task's status, rendered as the tasks API asks (Task.Status.toXContent:
/// the object's fields).
pub trait TaskStatus: Send + Sync {
    fn to_xcontent(&self, b: &mut XContentBuilder);

    /// The status as the action's own type, for an action that works on
    /// a running task of its kind (the task's class, in Elasticsearch).
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// A task's status in a TaskInfo snapshot.
#[derive(Clone)]
pub struct StatusRef(pub Arc<dyn TaskStatus>);

impl std::fmt::Debug for StatusRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StatusRef")
    }
}

impl Task {
    /// The description of the action's request, once it is parsed.
    pub fn set_description(&self, description: String) {
        let _ = self.described.set(description);
    }

    /// The status the action reports while it runs.
    pub fn set_status(&self, status: Arc<dyn TaskStatus>) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = Some(StatusRef(status));
    }

    /// The status, once the action set one.
    pub fn status(&self) -> Option<StatusRef> {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }


    pub fn is_cancelled(&self) -> bool {
        self.reason.get().is_some()
    }

    /// CancellableTask.getReasonCancelled: None until cancelled
    pub fn reason_cancelled(&self) -> Option<&str> {
        self.reason.get().map(String::as_str)
    }

    /// CancellableTask.ensureNotCancelled
    pub fn ensure_not_cancelled(&self) -> Result<(), EsException> {
        match self.reason.get() {
            Some(reason) => Err(task_cancelled(reason)),
            None => Ok(()),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Task.taskInfo: the description (and status) only when detailed
    pub fn info(&self, node_id: &str, detailed: bool) -> TaskInfo {
        TaskInfo {
            task_id: TaskId::new(node_id, self.id),
            kind: self.kind,
            node: node_id.to_string(),
            action: self.action.clone(),
            description: detailed.then(|| self.described.get().unwrap_or(&self.description).clone()),
            status: if detailed { self.status.lock().unwrap_or_else(|e| e.into_inner()).clone() } else { None },
            start_time: self.start_millis,
            running_time_nanos: self.start.elapsed().as_nanos().min(i64::MAX as u128) as i64,
            cancellable: self.cancellable,
            cancelled: self.is_cancelled(),
            parent: self.parent.clone(),
            headers: self.headers.clone(),
        }
    }
}

/// TaskCancelledException (400)
pub fn task_cancelled(reason: &str) -> EsException {
    EsException::new("task_cancelled_exception", format!("task cancelled [{reason}]"), 400)
}

/// TaskInfo: a snapshot of a task.
#[derive(Clone, Debug)]
pub struct TaskInfo {
    pub task_id: TaskId,
    pub kind: &'static str,
    pub node: String,
    pub action: String,
    pub description: Option<String>,
    pub status: Option<StatusRef>,
    pub start_time: i64,
    pub running_time_nanos: i64,
    pub cancellable: bool,
    pub cancelled: bool,
    pub parent: TaskId,
    pub headers: Vec<(String, String)>,
}

impl TaskInfo {
    /// TaskInfo.toXContent (a fragment: the caller opens the object).
    /// `include_cancelled` is the include_cancelled param (default true).
    pub fn to_xcontent(&self, b: &mut XContentBuilder, include_cancelled: bool) {
        b.field_str("node", &self.node);
        b.field_i64("id", self.task_id.id);
        b.field_str("type", self.kind);
        b.field_str("action", &self.action);
        if let Some(status) = &self.status {
            b.start_object(Some("status"));
            status.0.to_xcontent(b);
            b.end_object();
        }
        if let Some(description) = &self.description {
            b.field_str("description", description);
        }
        crate::recovery::timestamp_fields(b, "start_time_in_millis", "start_time", self.start_time);
        if b.human_readable() {
            b.field_str("running_time", &es_index::settings::human_readable_time(self.running_time_nanos, 1));
        }
        b.field_i64("running_time_in_nanos", self.running_time_nanos);
        b.field_bool("cancellable", self.cancellable);
        if include_cancelled && self.cancellable {
            b.field_bool("cancelled", self.cancelled);
        }
        if self.parent.is_set() {
            b.field_str("parent_task_id", &self.parent.to_string());
        }
        b.start_object(Some("headers"));
        for (k, v) in &self.headers {
            b.field_str(k, v);
        }
        b.end_object();
    }
}

/// The headers of the request a task keeps
/// (ActionModule.copyRequestHeadersToThreadContext, then
/// TaskManager.register): X-Opaque-Id, the trace id of a `traceparent`
/// header (when it is 55 characters or more) and X-elastic-product-origin,
/// in java.util.HashMap order. A header given twice with different values
/// is an error; repeats of one value count once.
pub fn task_headers(request_headers: &[(String, String)]) -> Result<Vec<(String, String)>, EsException> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for name in [X_OPAQUE_ID, TRACE_PARENT, PRODUCT_ORIGIN] {
        let mut values: Vec<&str> = Vec::new();
        for (k, v) in request_headers {
            if k.eq_ignore_ascii_case(name) && !values.contains(&v.as_str()) {
                values.push(v);
            }
        }
        if values.is_empty() {
            continue;
        }
        if values.len() > 1 {
            return Err(EsException::illegal_argument(format!("multiple values for single-valued header [{name}].")));
        }
        if name == TRACE_PARENT {
            // RestUtils.extractTraceId: characters 3 to 35
            let units: Vec<u16> = values[0].encode_utf16().collect();
            if units.len() >= 55 {
                headers.push((TRACE_ID.to_string(), String::from_utf16_lossy(&units[3..35])));
            }
        } else {
            headers.push((name.to_string(), values[0].to_string()));
        }
    }
    // TaskManager.register: the headers kept are bounded by
    // http.max_header_size, two bytes a character
    let mut size = 0i64;
    for (k, v) in &headers {
        size += k.encode_utf16().count() as i64 * 2 + v.encode_utf16().count() as i64 * 2;
        if size > MAX_HEADER_SIZE {
            return Err(EsException::illegal_argument("Request exceeded the maximum size of task headers 16kb"));
        }
    }
    let keys: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    let order = hash_map_order(&keys);
    Ok(order.into_iter().map(|i| headers[i].clone()).collect())
}

thread_local! {
    /// The task the request this thread answers runs under.
    static CURRENT: std::cell::RefCell<Option<Arc<Task>>> = const { std::cell::RefCell::new(None) };
}

/// The current task, if the thread answers a request that runs one.
pub fn current() -> Option<Arc<Task>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Makes `task` the current task until the returned value is dropped.
pub fn enter(task: Option<Arc<Task>>) -> CurrentGuard {
    CurrentGuard { previous: CURRENT.with(|c| c.replace(task)) }
}

pub struct CurrentGuard {
    previous: Option<Arc<Task>>,
}

impl Drop for CurrentGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT.with(|c| *c.borrow_mut() = previous);
    }
}

/// CancellableTask.ensureNotCancelled of the current task: the error its
/// work gives up with once the task is cancelled.
pub fn ensure_not_cancelled() -> Result<(), EsException> {
    match current() {
        Some(task) => task.ensure_not_cancelled(),
        None => Ok(()),
    }
}

/// TaskManager
#[derive(Debug)]
pub struct TaskManager {
    node_id: String,
    next_id: AtomicI64,
    tasks: Mutex<BTreeMap<i64, Arc<Task>>>,
    /// notified whenever a task is unregistered
    removed: Condvar,
}

/// A registered task; it is unregistered when this is dropped.
#[derive(Debug)]
pub struct TaskGuard<'a> {
    manager: &'a TaskManager,
    pub task: Arc<Task>,
}

impl Drop for TaskGuard<'_> {
    fn drop(&mut self) {
        self.manager.unregister(self.task.id);
    }
}

/// A task to register.
pub struct NewTask<'h> {
    pub kind: &'static str,
    pub action: &'h str,
    pub description: String,
    pub parent: TaskId,
    pub headers: Vec<(String, String)>,
    pub cancellable: bool,
}

impl TaskManager {
    pub fn new(node_id: &str) -> TaskManager {
        TaskManager {
            node_id: node_id.to_string(),
            next_id: AtomicI64::new(0),
            tasks: Mutex::new(BTreeMap::new()),
            removed: Condvar::new(),
        }
    }

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<i64, Arc<Task>>> {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// TaskManager.register: the next id (taskIdGenerator.incrementAndGet)
    pub fn register(&self, new: NewTask<'_>) -> TaskGuard<'_> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let task = Arc::new(Task {
            id,
            kind: new.kind,
            action: new.action.to_string(),
            description: new.description,
            parent: new.parent,
            headers: new.headers,
            start_millis: es_index::shard::now_millis(),
            start: Instant::now(),
            cancellable: new.cancellable,
            reason: OnceLock::new(),
            described: OnceLock::new(),
            status: Mutex::new(None),
        });
        self.lock().insert(id, task.clone());
        TaskGuard { manager: self, task }
    }

    fn unregister(&self, id: i64) {
        self.lock().remove(&id);
        self.removed.notify_all();
    }

    /// TaskManager.register of a task that outlives any request (a
    /// persistent task's local task): unregistered by `unregister_detached`
    pub fn register_detached(&self, new: NewTask<'_>) -> Arc<Task> {
        let guard = self.register(new);
        let task = guard.task.clone();
        std::mem::forget(guard);
        task
    }

    /// TaskManager.unregister of a task registered detached
    pub fn unregister_detached(&self, id: i64) {
        self.unregister(id);
    }

    /// TaskManager.getTask
    pub fn get(&self, id: i64) -> Option<Arc<Task>> {
        self.lock().get(&id).cloned()
    }

    /// TaskManager.getTasks: `new HashMap<>(tasks)` over the plain tasks,
    /// then a put per cancellable task, iterated as java.util.HashMap
    /// iterates Long keys. Within a bucket the plain tasks come first, each
    /// group by id (the order the source maps give for ids this close).
    pub fn tasks(&self) -> Vec<Arc<Task>> {
        let all: Vec<Arc<Task>> = self.lock().values().cloned().collect();
        let plain = all.iter().filter(|t| !t.cancellable).count();
        let mut ordered: Vec<Arc<Task>> = all.iter().filter(|t| !t.cancellable).cloned().collect();
        ordered.extend(all.iter().filter(|t| t.cancellable).cloned());
        let hashes: Vec<i32> = ordered.iter().map(|t| long_hash(t.id)).collect();
        let order = copy_then_put_order(&hashes, plain);
        order.into_iter().map(|i| ordered[i].clone()).collect()
    }

    /// TaskManager.getCancellableTasks: a `new HashMap<>()` filled one put
    /// per cancellable task.
    pub fn cancellable_tasks(&self) -> Vec<Arc<Task>> {
        let tasks: Vec<Arc<Task>> = self.lock().values().filter(|t| t.cancellable).cloned().collect();
        let hashes: Vec<i32> = tasks.iter().map(|t| long_hash(t.id)).collect();
        hash_code_order(&hashes).into_iter().map(|i| tasks[i].clone()).collect()
    }

    /// TaskCancellationService.cancelTaskAndDescendants on a single node:
    /// the task is cancelled with its reason (a second cancellation keeps
    /// the first reason), then its children, theirs, and so on; with
    /// `wait_for_completion`, until they have all finished.
    pub fn cancel_task_and_descendants(&self, task: &Arc<Task>, reason: &str, wait_for_completion: bool) {
        let _ = task.reason.set(reason.to_string());
        let mut family = vec![task.id];
        let mut i = 0;
        while i < family.len() {
            let parent = TaskId::new(&self.node_id, family[i]);
            let children: Vec<Arc<Task>> = self.lock().values().filter(|t| t.parent == parent).cloned().collect();
            for child in children {
                if child.cancellable {
                    let _ = child.reason.set(reason.to_string());
                }
                family.push(child.id);
            }
            i += 1;
        }
        if wait_for_completion {
            // the task itself completes once its caller has its answer:
            // wait for its descendants
            let descendants: Vec<i64> = family.into_iter().skip(1).collect();
            let mut tasks = self.lock();
            while descendants.iter().any(|id| tasks.contains_key(id)) {
                tasks = self.removed.wait(tasks).unwrap_or_else(|e| e.into_inner());
            }
        }
    }

    /// Waits until none of `ids` is registered or the deadline passes;
    /// false on timeout.
    pub fn wait_removed(&self, ids: &[i64], timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut tasks = self.lock();
        loop {
            if !ids.iter().any(|id| tasks.contains_key(id)) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            tasks = self.removed.wait_timeout(tasks, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// HashMap.tableSizeFor
fn table_size_for(cap: usize) -> usize {
    cap.max(1).next_power_of_two()
}

/// The iteration order of `new HashMap<>(source)` with the first
/// `copied` keys, then a put of each further key (keys given by their
/// hashCode, in that order): putMapEntries sizes the table to
/// tableSizeFor((int) (n / 0.75f + 1.0f)); every put past 3/4 of the
/// capacity doubles it.
fn copy_then_put_order(hashes: &[i32], copied: usize) -> Vec<usize> {
    let mut capacity = if copied > 0 { table_size_for((copied as f32 / 0.75f32 + 1.0f32) as usize) } else { 16 };
    while hashes.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    let bucket = |h: i32| {
        let h = h as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    };
    let mut idx: Vec<usize> = (0..hashes.len()).collect();
    idx.sort_by_key(|&i| (bucket(hashes[i]), i));
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_ids_parse_as_elasticsearch_parses_them() {
        assert_eq!(TaskId::parse(Some("foo:1")).unwrap(), TaskId::new("foo", 1));
        assert!(!TaskId::parse(None).unwrap().is_set());
        assert!(!TaskId::parse(Some("unset")).unwrap().is_set());
        assert!(!TaskId::parse(Some("")).unwrap().is_set());
        for bad in ["foo", "foo:", "foo:1:2", "foo:x"] {
            assert_eq!(TaskId::parse(Some(bad)).unwrap_err().reason, format!("malformed task id {bad}"));
        }
        assert_eq!(TaskId::parse(Some(":5")).unwrap().to_string(), ":5");
        assert_eq!(TaskId::empty().to_string(), "unset");
    }

    #[test]
    fn headers_keep_the_opaque_id_and_the_trace_id() {
        let h = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        let tp = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let got = task_headers(&h(&[("x-opaque-id", "me"), ("traceparent", tp)])).unwrap();
        assert!(got.contains(&("X-Opaque-Id".to_string(), "me".to_string())));
        assert!(got.contains(&("trace.id".to_string(), "0af7651916cd43dd8448eb211c80319c".to_string())));
        assert_eq!(task_headers(&h(&[("X-Opaque-Id", "a"), ("X-Opaque-Id", "a")])).unwrap().len(), 1);
        assert_eq!(
            task_headers(&h(&[("X-Opaque-Id", "a"), ("X-Opaque-Id", "b")])).unwrap_err().reason,
            "multiple values for single-valued header [X-Opaque-Id]."
        );
        assert!(task_headers(&h(&[("traceparent", "short")])).unwrap().is_empty());
    }

    #[test]
    fn tasks_register_and_unregister() {
        let m = TaskManager::new("n1");
        let new = |action: &'static str, cancellable| NewTask {
            kind: "transport",
            action,
            description: String::new(),
            parent: TaskId::empty(),
            headers: Vec::new(),
            cancellable,
        };
        let a = m.register(new("a", false));
        let b = m.register(new("b", true));
        assert_eq!((a.task.id, b.task.id), (1, 2));
        assert_eq!(m.tasks().len(), 2);
        assert_eq!(m.cancellable_tasks().len(), 1);
        m.cancel_task_and_descendants(&b.task, "by user request", false);
        assert_eq!(b.task.ensure_not_cancelled().unwrap_err().reason, "task cancelled [by user request]");
        drop(a);
        assert!(m.get(1).is_none());
        assert!(m.wait_removed(&[1], Duration::from_millis(1)));
        assert!(!m.wait_removed(&[2], Duration::from_millis(1)));
    }

    #[test]
    fn get_tasks_iterates_as_a_java_hash_map() {
        // ids 15, 16, 17 in a 16-bucket table: 16 first (bucket 0)
        let order = copy_then_put_order(&[15, 16, 17], 3);
        assert_eq!(order, vec![1, 2, 0]);
    }
}
