// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/reindex-management/src/main/java/org/elasticsearch/reindex/management/
//     RestGetReindexAction.java, RestListReindexAction.java, RestCancelReindexAction.java,
//     GetReindexRequest.java, CancelReindexRequest.java,
//     TransportGetReindexAction.java, TransportListReindexAction.java,
//     TransportCancelReindexAction.java,
//     GetReindexResponse.java, ListReindexResponse.java, CancelReindexResponse.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_reindex/{task_id}, GET /_reindex and POST /_reindex/{task_id}/_cancel:
// the reindex tasks (parent tasks of the reindex action only) through the
// tasks APIs, each rendered with the fields GetReindexResponse exposes and
// its description reduced to the source and destination. No task
// relocates here, so a task's original id is its id.

use std::sync::OnceLock;

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::tasks::TaskId;

/// ReindexAction.NAME
const REINDEX_ACTION: &str = "indices:data/write/reindex";

/// GetReindexResponse.DESCRIPTION_PATTERN
fn description_pattern() -> &'static regex::Regex {
    static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        regex::Regex::new(concat!(
            r"(?s)^reindex from ",
            r"(?:\[((?:scheme=\S+ )?host=\S+ port=\d+(?:\s+pathPrefix=\S+)?)(?: .+)?\])?",
            r"\[([^\]]*)].*",
            r"to \[([^\]]*)]$"
        ))
        .expect("a valid pattern")
    })
}

/// GetReindexResponse.sanitizeDescription: the remote's address, the
/// source indices and the destination, else nothing
fn sanitize_description(description: &str) -> Option<String> {
    let m = description_pattern().captures(description)?;
    let mut out = String::from("reindex from ");
    if let Some(remote) = m.get(1) {
        out.push('[');
        out.push_str(remote.as_str());
        out.push(']');
    }
    out.push_str(&format!("[{}] to [{}]", &m[2], &m[3]));
    Some(out)
}

/// TransportGetReindexAction.notFoundException
fn get_not_found(task_id: &TaskId) -> EsException {
    EsException::new("resource_not_found_exception", format!("Reindex operation [{task_id}] not found"), 404)
}

/// TransportCancelReindexAction.notFoundException
fn cancel_not_found(task_id: &TaskId) -> EsException {
    EsException::new("resource_not_found_exception", format!("reindex task [{task_id}] either not found or completed"), 404)
}

/// A TaskResult as the get task API renders it, read back.
struct TaskResultText {
    text: String,
    root: JNode,
}

impl TaskResultText {
    fn parse(text: String) -> Result<TaskResultText, EsException> {
        let root = es_data::json::parse(text.as_bytes()).map_err(|e| EsException::internal(format!("a task result that is not JSON: {e:?}")))?;
        Ok(TaskResultText { text, root })
    }

    fn field(&self, key: &str) -> Option<&JNode> {
        match &self.root.val {
            JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn task_field(&self, key: &str) -> Option<&JNode> {
        match &self.field("task")?.val {
            JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn task_str(&self, key: &str) -> Option<&str> {
        match &self.task_field(key)?.val {
            JVal::Str(s) => Some(s),
            _ => None,
        }
    }

    fn task_long(&self, key: &str) -> i64 {
        match self.task_field(key).map(|n| &n.val) {
            Some(JVal::Num { raw, .. }) => raw.parse().unwrap_or_default(),
            _ => 0,
        }
    }

    fn raw(&self, n: &JNode) -> Result<String, EsException> {
        crate::task_results::raw_text(&self.text, n)
    }

    /// GetReindexResponse.toXContent (cancelled forced true by a cancel)
    fn render(&self, human: bool, force_cancelled: bool) -> Result<String, EsException> {
        let mut b = XContentBuilder::new(human);
        b.start_object(None);
        b.field_bool("completed", matches!(self.field("completed").map(|n| &n.val), Some(JVal::Bool(true))));
        self.task_info(&mut b, force_cancelled)?;
        for key in ["error", "response"] {
            if let Some(n) = self.field(key).filter(|n| !matches!(n.val, JVal::Null)) {
                b.field_name(key);
                b.value_raw(&self.raw(n)?);
            }
        }
        b.end_object();
        Ok(b.into_string())
    }

    /// GetReindexResponse.taskInfoToXContent
    fn task_info(&self, b: &mut XContentBuilder, force_cancelled: bool) -> Result<(), EsException> {
        let id = format!("{}:{}", self.task_str("node").unwrap_or_default(), self.task_long("id"));
        b.field_str("id", &id);
        if let Some(description) = self.task_str("description").and_then(sanitize_description) {
            b.field_str("description", &description);
        }
        crate::recovery::timestamp_fields(b, "start_time_in_millis", "start_time", self.task_long("start_time_in_millis"));
        let running = self.task_long("running_time_in_nanos");
        if b.human_readable() {
            b.field_str("running_time", &es_index::settings::human_readable_time(running, 1));
        }
        b.field_i64("running_time_in_nanos", running);
        let cancelled = force_cancelled || matches!(self.task_field("cancelled").map(|n| &n.val), Some(JVal::Bool(true)));
        b.field_bool("cancelled", cancelled);
        if let Some(status) = self.task_field("status").filter(|n| !matches!(n.val, JVal::Null)) {
            b.field_name("status");
            b.value_raw(&self.raw(status)?);
        }
        Ok(())
    }
}

/// TransportGetReindexAction.getTask: the get task API, a missing task
/// reported as a missing reindex
fn get_task(node: &Node, task_id: &TaskId, wait: bool, timeout: Option<std::time::Duration>) -> Result<TaskResultText, EsException> {
    match crate::tasks_api::task_result_body(node, task_id, wait, timeout, false) {
        Ok(text) => TaskResultText::parse(text),
        Err(e) if e.error_type == "resource_not_found_exception" => Err(get_not_found(task_id)),
        Err(e) => Err(e),
    }
}

/// TransportGetReindexAction.doExecute: a probe that the task is a reindex
/// parent task, then its result (waited for when asked).
fn get_reindex_result(
    node: &Node,
    task_id: &TaskId,
    wait: bool,
    timeout: Option<std::time::Duration>,
) -> Result<TaskResultText, EsException> {
    let probe = get_task(node, task_id, false, None)?;
    if probe.task_str("action") != Some(REINDEX_ACTION) || probe.task_str("parent_task_id").is_some() {
        return Err(get_not_found(task_id));
    }
    get_task(node, task_id, wait, timeout)
}

/// GET /_reindex/{task_id}
pub fn get_reindex(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let task_id = TaskId::parse(req.param("task_id").as_deref())?;
    let wait = req.param_as_bool("wait_for_completion", false)?;
    let timeout = crate::tasks_api::timeout(req)?;
    req.finish_prepare()?;
    // GetReindexRequest.validate
    if !task_id.is_set() {
        return Err(EsException::validation(&["id is required".to_string()]));
    }
    let result = get_reindex_result(node, &task_id, wait, timeout)?;
    Ok(Response::json(200, result.render(req.human(), false)?))
}

/// GET /_reindex: the running reindex parent tasks
/// (ListReindexResponse.toXContentChunked)
pub fn list_reindex(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let detailed = req.param_as_bool("detailed", false)?;
    req.finish_prepare()?;
    let response = crate::tasks_api::list_actions(node, &[REINDEX_ACTION], detailed);
    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    crate::tasks_api::common(&mut b, &response, &node.local.id);
    b.start_array("reindex");
    for info in response.tasks.iter().filter(|t| !t.parent.is_set()) {
        b.start_object(None);
        b.field_str("id", &info.task_id.to_string());
        if let Some(description) = info.description.as_deref().and_then(sanitize_description) {
            b.field_str("description", &description);
        }
        crate::recovery::timestamp_fields(&mut b, "start_time_in_millis", "start_time", info.start_time);
        if b.human_readable() {
            b.field_str("running_time", &es_index::settings::human_readable_time(info.running_time_nanos, 1));
        }
        b.field_i64("running_time_in_nanos", info.running_time_nanos);
        b.field_bool("cancelled", info.cancelled);
        if let Some(status) = &info.status {
            b.start_object(Some("status"));
            status.0.to_xcontent(&mut b);
            b.end_object();
        }
        b.end_object();
    }
    b.end_array();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// TransportCancelReindexAction.isTaskValidationFailure: a missing task,
/// or one the cancel does not apply to
fn is_task_validation_failure(failure: &EsException) -> bool {
    let mut e = Some(failure);
    while let Some(cur) = e {
        if cur.error_type == "resource_not_found_exception" {
            return true;
        }
        if cur.error_type == "illegal_argument_exception" {
            return cur.reason.contains("doesn't support this operation") || cur.reason.contains("doesn't support cancellation");
        }
        e = cur.caused_by.as_deref();
    }
    false
}

/// POST /_reindex/{task_id}/_cancel
pub fn cancel_reindex(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let param = req.param("task_id");
    let task_id = TaskId::parse(param.as_deref())?;
    if !task_id.is_set() {
        return Err(EsException::illegal_argument(format!("invalid taskId provided: {}", param.unwrap_or_else(|| "null".into()))));
    }
    let wait = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    let response = crate::tasks_api::cancel_target(node, &task_id, &[REINDEX_ACTION]);
    // shouldTreatAsNotFound: only validation failures of the nodes
    if response.task_failures.is_empty()
        && !response.node_failures.is_empty()
        && response.node_failures.iter().all(is_task_validation_failure)
    {
        return Err(cancel_not_found(&task_id));
    }
    // cancelFailureFrom: the other failures, the first with the others
    // suppressed
    let mut head: Option<EsException> = None;
    let failures = response
        .node_failures
        .iter()
        .filter(|f| !is_task_validation_failure(f))
        .cloned()
        .chain(response.task_failures.iter().map(|(_, e)| e.clone()));
    for f in failures {
        match head.as_mut() {
            None => head = Some(f),
            Some(h) => h.suppressed.push(f),
        }
    }
    if let Some(e) = head {
        return Err(e);
    }
    if response.tasks.is_empty() {
        return Err(cancel_not_found(&task_id));
    }
    if !wait {
        return Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()));
    }
    let result = get_reindex_result(node, &task_id, true, None)?;
    Ok(Response::json(200, result.render(req.human(), true)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_keep_only_safe_fields() {
        assert_eq!(sanitize_description("reindex from [source] to [dest]").as_deref(), Some("reindex from [source] to [dest]"));
        assert_eq!(
            sanitize_description("reindex from [host=h port=9200 query={}][a, b] updated with Script{} to [d]").as_deref(),
            Some("reindex from [host=h port=9200][a, b] to [d]")
        );
        assert_eq!(
            sanitize_description("reindex from [scheme=http host=h port=1 pathPrefix=/p username=u password=<<>>][s] to [d]").as_deref(),
            Some("reindex from [scheme=http host=h port=1 pathPrefix=/p][s] to [d]")
        );
        assert_eq!(sanitize_description("delete-by-query [s]"), None);
    }
}
