// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   tasks/TaskResultsService.java (TASK_INDEX, TASKS_DESCRIPTOR's settings
//     and mappings, storeResult, buildIndexRequest),
//   tasks/TaskResult.java (innerToXContent, PARSER),
//   tasks/TaskInfo.java (toXContent, PARSER),
//   tasks/TaskManager.java (storeResult), tasks/Task.java (result),
//   action/support/TransportAction.java (TaskResultStoringActionListener),
//   action/admin/cluster/node/tasks/get/TransportGetTaskAction.java
//     (getFinishedTaskFromIndex, onGetFinishedTaskFromIndex),
//   indices/SystemIndexDescriptor.java (DEFAULT_SETTINGS)
//
// The results of the tasks that store them (a request run with
// wait_for_completion=false): when such a task ends, its TaskResult (the
// task's info, then the response or the error) is indexed into the
// `.tasks` system index under the task's id, created on first use with
// the descriptor's settings and mappings; GET /_tasks/{task_id} reads a
// task that no longer runs from there.
//
// JVM artifacts: the backoff that retries a store rejected by a full
// write queue (this node's writes are not rejected that way) and the
// listener wrapping; here the task's thread stores its result before it
// unregisters.

use std::collections::BTreeMap;

use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::indices::CreateIndexRequest;
use es_index::settings::SettingRaw;
use es_index::stats::XContentBuilder;
use serde_json::{json, Value};

use crate::action::{Node, Resolved};
use crate::documents::{execute_writes, shard_get, ActiveShardWait, RefreshPolicy, VersionType, WriteItem, MATCH_ANY};
use crate::tasks::{Task, TaskId};

/// TaskResultsService.TASK_INDEX
pub const TASK_INDEX: &str = ".tasks";
/// TaskResultsService.TASK_RESULTS_INDEX_MAPPINGS_VERSION
const MAPPINGS_VERSION: i64 = 1;
/// Build.current().version(), the mappings' `_meta.version`
const BUILD_VERSION: &str = "9.6.0";

/// TASKS_DESCRIPTOR's mappings (getTaskResultIndexMappings).
fn mappings() -> Value {
    let keyword = || json!({"type": "keyword"});
    let long = || json!({"type": "long"});
    let disabled = || json!({"type": "object", "enabled": false});
    json!({"_doc": {
        "_meta": {"version": BUILD_VERSION, "managed_index_mappings_version": MAPPINGS_VERSION},
        "dynamic": "strict",
        "properties": {
            "completed": {"type": "boolean"},
            "task": {"properties": {
                "action": keyword(),
                "cancellable": {"type": "boolean"},
                "id": long(),
                "parent_task_id": keyword(),
                "node": keyword(),
                "running_time_in_nanos": long(),
                "start_time_in_millis": long(),
                "type": keyword(),
                "status": disabled(),
                "description": {"type": "text"},
                "headers": disabled(),
                "original_task_id": keyword(),
                "original_start_time_in_millis": long()
            }},
            "response": disabled(),
            "error": disabled()
        }
    }})
}

/// The `.tasks` index, if it exists.
fn tasks_index(node: &Node) -> Option<Resolved<'_>> {
    node.resolve(TASK_INDEX)
}

/// AutoCreateAction for the write to `.tasks`: the descriptor's primary
/// index with its settings (and index.hidden, SystemIndexDescriptor's
/// DEFAULT_SETTINGS) and mappings, waiting for all shard copies.
fn ensure_index(node: &Node) -> Result<(), EsException> {
    if tasks_index(node).is_some() {
        return Ok(());
    }
    let req = descriptor_request(TASK_INDEX);
    let indices = node.indices_service()?;
    match indices.create_index(&req, &crate::aliases::validate_alias_filter, &|n: &str| Ok(n.to_string())) {
        // a concurrent store created it first
        Err(e) if e.error_type == "resource_already_exists_exception" => Ok(()),
        r => r.map(|_| ()),
    }
}

/// The tasks descriptor's creation (buildManagedSystemIndexUpdateRequest):
/// its primary index with its settings (and index.hidden,
/// SystemIndexDescriptor's DEFAULT_SETTINGS) and mappings, waiting for all
/// shard copies; `provided_name` the name the request gave.
pub(crate) fn descriptor_request(provided_name: &str) -> CreateIndexRequest {
    let settings: BTreeMap<String, SettingRaw> = [
        ("index.number_of_shards", "1"),
        ("index.auto_expand_replicas", "0-1"),
        ("index.priority", "2147483647"),
        ("index.hidden", "true"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), SettingRaw::Str(v.to_string())))
    .collect();
    CreateIndexRequest {
        name: TASK_INDEX.to_string(),
        provided_name: Some(provided_name.to_string()),
        settings,
        // the descriptor's mappings string, read into a java.util.HashMap
        mapping: Some(crate::admin::java_hash_map_order(mappings())),
        wait_for_active_shards: Some(-1),
        system: true,
        ..Default::default()
    }
}

/// TaskManager.storeResult: the task's TaskResult (its detailed info as it
/// ends, without the cancelled flag, then the response's JSON or the
/// error's fields) indexed into `.tasks` under the task's id.
pub(crate) fn store(node: &Node, task: &Task, outcome: &Result<String, EsException>) -> Result<(), EsException> {
    let info = task.info(&node.local.id, true);
    let mut b = XContentBuilder::new(false);
    b.start_object(None);
    b.field_bool("completed", true);
    b.start_object(Some("task"));
    info.to_xcontent(&mut b, false);
    b.end_object();
    match outcome {
        Ok(response) => {
            b.field_raw("response", response);
        }
        // TaskResult(TaskInfo, Exception): generateThrowableXContent
        Err(e) => {
            b.field_raw("error", &format!("{{{}}}", crate::rest::exception_fields(e, false)));
        }
    }
    b.end_object();
    ensure_index(node)?;
    let mut item = WriteItem::new(TASK_INDEX.to_string());
    item.id = Some(info.task_id.to_string());
    item.source = b.into_string().into_bytes();
    let wait = ActiveShardWait { count: None, timeout_ms: 60_000, timeout: "1m".to_string() };
    let outcomes = execute_writes(node, vec![item], RefreshPolicy::None, &wait, crate::write_pressure::CoordinatingCharge::Request)?;
    match outcomes.into_iter().next().map(|o| o.result) {
        Some(Err(e)) => Err(e),
        _ => Ok(()),
    }
}

/// TransportGetTaskAction.getFinishedTaskFromIndex: the stored result of
/// the task, rendered as GetTaskResponse renders it, or
/// resource_not_found_exception.
pub(crate) fn finished_task(node: &Node, task_id: &TaskId, human: bool) -> Result<String, EsException> {
    let not_stored = || EsException::new("resource_not_found_exception", format!("task [{task_id}] isn't running and hasn't stored its results"), 404);
    let svc = match tasks_index(node) {
        Some(Resolved::Managed(svc)) => svc,
        Some(Resolved::Static(_)) => {
            return Err(EsException::not_supported(format!("task results in a [{TASK_INDEX}] index this node does not serve are not read yet")))
        }
        None => return Err(not_stored().with_cause(EsException::index_not_found(TASK_INDEX))),
    };
    let id = task_id.to_string();
    // a realtime get of the document
    let Some(found) = shard_get(&svc, &id, None, true, false, MATCH_ANY, VersionType::Internal, false)? else {
        return Err(not_stored());
    };
    let source = found.source;
    if source.is_empty() {
        return Err(EsException::new("exception", format!("Stored task status for [{id}] didn't contain any source!"), 500));
    }
    render(&source, human)
}

/// TaskResult.PARSER, then GetTaskResponse.toXContent: `completed`, the
/// task re-rendered from its parsed TaskInfo (with its cancelled flag,
/// false unless stored), and the error or response as stored.
fn render(source: &[u8], human: bool) -> Result<String, EsException> {
    let text = std::str::from_utf8(source).map_err(|e| EsException::internal(format!("a stored task result that is not UTF-8: {e}")))?;
    let root = parse_json(source).map_err(|e| EsException::internal(format!("an unreadable stored task result: {e:?}")))?;
    let JVal::Obj(fields) = &root.val else {
        return Err(EsException::internal("a stored task result that is not an object"));
    };
    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let raw = |n: &JNode| raw_text(text, n);
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_bool("completed", matches!(field("completed").map(|n| &n.val), Some(JVal::Bool(true))));
    if let Some(task) = field("task") {
        b.start_object(Some("task"));
        task_info(&mut b, task, text)?;
        b.end_object();
    }
    if let Some(error) = field("error").filter(|n| n.val != JVal::Null) {
        b.field_raw("error", &raw(error)?);
    }
    if let Some(response) = field("response").filter(|n| n.val != JVal::Null) {
        b.field_raw("response", &raw(response)?);
    }
    b.end_object();
    Ok(b.into_string())
}

/// TaskInfo.PARSER then TaskInfo.toXContent (include_cancelled: the REST
/// default): the stored fields in TaskInfo's order, its status as stored
/// (RawTaskStatus), its headers in java.util.HashMap order.
fn task_info(b: &mut XContentBuilder, task: &JNode, text: &str) -> Result<(), EsException> {
    let JVal::Obj(fields) = &task.val else {
        return Err(EsException::internal("a stored task that is not an object"));
    };
    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v).filter(|n| n.val != JVal::Null);
    let string = |name: &str| field(name).and_then(|n| match &n.val {
        JVal::Str(s) => Some(s.clone()),
        _ => None,
    });
    let long = |name: &str| field(name).and_then(|n| match &n.val {
        JVal::Num { raw, .. } => raw.parse::<i64>().ok(),
        _ => None,
    });
    let boolean = |name: &str| matches!(field(name).map(|n| &n.val), Some(JVal::Bool(true)));
    b.field_str("node", &string("node").unwrap_or_default());
    b.field_i64("id", long("id").unwrap_or(0));
    b.field_str("type", &string("type").unwrap_or_default());
    b.field_str("action", &string("action").unwrap_or_default());
    if let Some(status) = field("status") {
        b.field_raw("status", &raw_text(text, status)?);
    }
    if let Some(description) = string("description") {
        b.field_str("description", &description);
    }
    let start = long("start_time_in_millis").unwrap_or(0);
    crate::recovery::timestamp_fields(b, "start_time_in_millis", "start_time", start);
    let running = long("running_time_in_nanos").unwrap_or(0);
    if b.human_readable() {
        b.field_str("running_time", &es_index::settings::human_readable_time(running, 1));
    }
    b.field_i64("running_time_in_nanos", running);
    let cancellable = boolean("cancellable");
    b.field_bool("cancellable", cancellable);
    if cancellable {
        b.field_bool("cancelled", boolean("cancelled"));
    }
    if let Some(parent) = string("parent_task_id") {
        b.field_str("parent_task_id", &parent);
    }
    b.start_object(Some("headers"));
    if let Some(JVal::Obj(headers)) = field("headers").map(|n| &n.val) {
        let keys: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
        for at in core_codec_lucene::java_hash::hash_map_order(&keys) {
            if let JVal::Str(v) = &headers[at].1.val {
                b.field_str(&headers[at].0, v);
            }
        }
    }
    b.end_object();
    if let Some(original) = string("original_task_id") {
        b.field_str("original_task_id", &original);
    }
    if let Some(original_start) = long("original_start_time_in_millis") {
        crate::recovery::timestamp_fields(b, "original_start_time_in_millis", "original_start_time", original_start);
    }
    Ok(())
}

/// The JSON text of a parsed value, as the source holds it.
pub(crate) fn raw_text(text: &str, n: &JNode) -> Result<String, EsException> {
    let mut line_starts = vec![0usize];
    line_starts.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    let offset = |line: usize, column: usize| line_starts.get(line.checked_sub(1)?).map(|s| s + column - 1);
    let span = offset(n.line, n.column).zip(offset(n.end.0, n.end.1)).and_then(|(start, end)| text.get(start..end + 1));
    span.map(str::to_string).ok_or_else(|| EsException::internal("a stored task result value out of the source's bounds"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_result_renders_as_get_task_does() {
        let stored = br#"{"completed":true,"task":{"node":"n","id":7,"type":"transport","action":"indices:data/write/delete/byquery","status":{"total":1,"deleted":1},"description":"delete-by-query [i]","start_time_in_millis":5,"running_time_in_nanos":9,"cancellable":true,"headers":{}},"response":{"took":1,"failures":[]}}"#;
        assert_eq!(
            render(stored, false).expect("renders"),
            concat!(
                r#"{"completed":true,"task":{"node":"n","id":7,"type":"transport","action":"indices:data/write/delete/byquery","#,
                r#""status":{"total":1,"deleted":1},"description":"delete-by-query [i]","start_time_in_millis":5,"running_time_in_nanos":9,"#,
                r#""cancellable":true,"cancelled":false,"headers":{}},"response":{"took":1,"failures":[]}}"#
            )
        );
    }
}
