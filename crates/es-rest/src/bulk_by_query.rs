// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   RestDeleteByQueryAction.java, RestUpdateByQueryAction.java,
//   AbstractBulkByQueryRestHandler.java,
//   AbstractBaseReindexRestHandler.java (doPrepareRequest with
//     wait_for_completion=false, sendTask, setCommonOptions, parseSlices,
//     parseRequestsPerSecond, setMaxDocsValidateIdentical),
//   AbstractAsyncBulkByPaginatedSearchAction.java (prepareSearchRequest,
//     onPaginatedSearchResponse, prepareBulkRequest, onBulkResponse,
//     recordFailure, notifyDone, refreshAndFinish, finishHim),
//   AsyncDeleteByQueryAction.java, TransportDeleteByQueryAction.java,
//   TransportUpdateByQueryAction.java (AsyncIndexBySearchAction),
//   BulkByPaginatedSearchParallelizationHelper.java (countSlicesBasedOnShards,
//     sendSubRequests, sliceIntoSubRequests),
//   ClientScrollablePaginatedHitSource.java, ScrollablePaginatedHitSource.java,
//   ClientHit.java (getRouting: a slice-enabled index's `_slice`),
//   ClientPitPaginatedHitSource.java, PitPaginatedHitSource.java (the reindex's
//     point in time: search_after, the cached total, the keep alive),
//   Reindexer.java (AsyncIndexBySearchAction.buildRequest, copyRouting,
//     openPitAndExecute and the shared point in time of its slices),
//   BulkIndexByPaginatedSearchResponseContentListener.java (getStatus)
// and under server/src/main/java/org/elasticsearch/index/reindex/:
//   AbstractBulkByPaginatedSearchRequest.java (defaults, validate, setters,
//     doForSlice),
//   DeleteByQueryRequest.java, UpdateByQueryRequest.java,
//   AbstractBulkIndexByPaginatedSearchRequest.java,
//   BulkByPaginatedSearchResponse.java (toXContent, the merge of slices),
//   BulkByPaginatedSearchTask.java (Status.innerXContent, the merged Status),
//   LeaderBulkByPaginatedSearchTaskState.java (getStatus, the slices' results,
//     the leader's requests per second, runningSliceSubTasks),
//   BulkByPaginatedSearchTask.java (taskInfoGivenSubtaskInfo),
//   WorkerBulkByPaginatedSearchTaskState.java (getStatus, handleCancel),
//   PaginatedSearchFailure.java; action/bulk/BulkItemResponse.java (Failure);
// and modules/reindex TransportRethrottleAction.java (rethrottle,
//   rethrottleParentTask, rethrottleChildTask)
//
// `POST /{index}/_delete_by_query` and `POST /{index}/_update_by_query`:
// the documents a search matches, deleted or indexed again from their
// source, batch by batch. The search is this node's own (a scroll over the
// request's search, sorted by `_doc` unless it sorts, with each hit's
// sequence number and primary term), each batch a bulk of writes that
// only succeed while the document is the one the search saw. `_reindex`
// (reindex.rs) runs the same batches over a point in time, each hit indexed
// into its destination.
//
// JVM artifacts: the listener chain, the generic thread pool hops and the
// circuit breaker reservations of a batch's hits exist to run the action
// asynchronously without holding hits on the heap; here one thread runs
// the batches in turn, and the throttle delay is a wait (rethrottle.rs). The slices of a
// sliced request run one after the other on that thread too (their
// results, merged, do not depend on the order).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::JVal;
use es_index::errors::EsException;
use es_index::settings::parse_active_shard_count;
use es_index::stats::XContentBuilder;
use serde_json::Value;

use crate::action::{Node, Resolved};
use crate::documents::{execute_writes, request_timeout, ActiveShardWait, ItemOutcome, RefreshPolicy, WriteItem};
use crate::http::Response;
use crate::json::string;
use crate::rest::{exception_fields, RestRequest};
use crate::rethrottle::Throttle;
use crate::search_params::{
    body_root, content_or_source_param, read_search_params, SearchParams, TRACK_TOTAL_HITS_ACCURATE, TRACK_TOTAL_HITS_DISABLED,
};
use crate::source_filter::FetchSourceContext;

/// AbstractBulkByPaginatedSearchRequest.DEFAULT_SCROLL_TIMEOUT (5m)
pub(crate) const DEFAULT_SCROLL_TIMEOUT_MS: i64 = 5 * 60 * 1000;
/// AbstractBulkByPaginatedSearchRequest.DEFAULT_PAGINATED_SEARCH_BATCH_SIZE
pub(crate) const DEFAULT_BATCH_SIZE: i32 = 1000;
pub(crate) const MAX_DOCS_ALL_MATCHES: i32 = -1;
/// AbstractBulkByPaginatedSearchRequest.AUTO_SLICES ("auto")
pub(crate) const AUTO_SLICES: i32 = 0;
pub(crate) const DEFAULT_SLICES: i32 = 1;
/// BulkByPaginatedSearchParallelizationHelper.AUTO_SLICE_CEILING
const AUTO_SLICE_CEILING: usize = 20;

/// The request parameters RestDeleteByQueryAction reads itself, or that
/// the search it builds does not read: they are not handed to the search.
const NOT_SEARCH_PARAMS: [&str; 5] = ["typed_keys", "min_compatible_shard_node", "timeout", "source", "source_content_type"];

/// The action: delete-by-query or update-by-query.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    DeleteByQuery,
    UpdateByQuery,
    Reindex,
}

impl Kind {
    /// the request's toString prefix
    fn name(self) -> &'static str {
        match self {
            Kind::DeleteByQuery => "delete-by-query",
            Kind::UpdateByQuery => "update-by-query",
            Kind::Reindex => "reindex",
        }
    }

    /// DeleteByQueryAction / UpdateByQueryAction / ReindexAction.NAME
    fn action(self) -> &'static str {
        match self {
            Kind::DeleteByQuery => "indices:data/write/delete/byquery",
            Kind::UpdateByQuery => "indices:data/write/update/byquery",
            Kind::Reindex => "indices:data/write/reindex",
        }
    }

    /// the REST API's name, in errors
    fn api(self) -> &'static str {
        match self {
            Kind::DeleteByQuery => "_delete_by_query",
            Kind::UpdateByQuery => "_update_by_query",
            Kind::Reindex => "_reindex",
        }
    }
}

/// ReindexRequest's destination: the IndexRequest each hit's write copies.
#[derive(Clone)]
pub(crate) struct Dest {
    pub(crate) index: String,
    /// unset, `keep`, `discard` or `=<routing>`; or a slice
    pub(crate) routing: Option<String>,
    /// IndexRequest.isRoutingFromSlice: `dest._slice`
    pub(crate) routing_from_slice: bool,
    /// Reindexer.destinationSliceEnabled
    pub(crate) slice_enabled: bool,
    /// op_type create
    pub(crate) create: bool,
    pub(crate) pipeline: Option<String>,
    pub(crate) version_type: es_index::version_type::VersionType,
    pub(crate) require_alias: bool,
    /// IndexMode.idTransformerForReindex: a time_series destination
    /// computes each document's _id again
    pub(crate) drop_id: bool,
}

/// How the worker pages through the search: a scroll, or (reindex) a
/// point in time read with search_after.
pub(crate) enum Pager {
    Scroll { id: Option<String> },
    /// the point in time's id and keep alive, the total of the first
    /// batch (PitPaginatedHitSource caches it), the next search_after
    Pit { id: String, keep_alive_ms: i64, total: Option<i64>, search_after: Option<Value> },
    /// a reindex from a remote cluster (remote_reindex.rs)
    Remote(Box<crate::remote_reindex::RemoteSource>),
}

impl Pager {
    /// PaginatedHitSource.hasMoreBatches
    fn has_more(&self) -> bool {
        match self {
            Pager::Scroll { id } => id.is_some(),
            Pager::Pit { search_after, .. } => search_after.is_some(),
            Pager::Remote(source) => source.has_more(),
        }
    }
}

/// DeleteByQueryRequest / UpdateByQueryRequest: the search and the
/// options of the bulk writes.
#[derive(Clone)]
pub(crate) struct Request {
    pub(crate) kind: Kind,
    pub(crate) index: Option<String>,
    /// UpdateByQueryRequest / ReindexRequest: the script; the pipeline of
    /// an update-by-query's writes
    pub(crate) script: Option<crate::script::Script>,
    pub(crate) pipeline: Option<String>,
    pub(crate) search: SearchParams,
    /// the body the search parses: the request's, without the fields the
    /// handler consumed
    pub(crate) body_has_query: bool,
    pub(crate) max_docs: i32,
    pub(crate) abort_on_version_conflict: bool,
    pub(crate) refresh: bool,
    pub(crate) timeout_ms: i64,
    pub(crate) timeout: String,
    pub(crate) wait_for_active_shards: Option<i32>,
    pub(crate) requests_per_second: f32,
    pub(crate) slices: i32,
    /// the search's batch size (its source's size)
    pub(crate) batch_size: i32,
    /// the source's from, stored_fields and slice were given
    pub(crate) has_from: bool,
    pub(crate) has_stored_fields: bool,
    pub(crate) has_slice: bool,
    /// the id of the source's slice (a manual slice, or the one the leader
    /// of a sliced request gave this worker): the worker's status names it
    pub(crate) slice_id: Option<i32>,
    /// ReindexRequest: the destination
    pub(crate) dest: Option<Dest>,
    /// Reindexer.openPitAndExecute: the search reads a point in time of
    /// this keep alive, opened with this index filter (the query)
    pub(crate) pit_keep_alive_ms: Option<i64>,
    pub(crate) index_filter: Option<Value>,
    /// ReindexRequest.getRemoteInfo: the source is a remote cluster
    pub(crate) remote: Option<Arc<crate::remote_reindex::RemoteRequest>>,
}

impl Request {
    /// AbstractBulkByPaginatedSearchRequest's defaults
    pub(crate) fn new(kind: Kind, index: Option<String>) -> Request {
        Request {
            kind,
            index,
            script: None,
            pipeline: None,
            search: SearchParams::default(),
            body_has_query: false,
            max_docs: MAX_DOCS_ALL_MATCHES,
            abort_on_version_conflict: true,
            refresh: false,
            timeout_ms: 60_000,
            timeout: "1m".to_string(),
            wait_for_active_shards: None,
            requests_per_second: f32::INFINITY,
            slices: DEFAULT_SLICES,
            batch_size: DEFAULT_BATCH_SIZE,
            has_from: false,
            has_stored_fields: false,
            has_slice: false,
            slice_id: None,
            dest: None,
            pit_keep_alive_ms: None,
            index_filter: None,
            remote: None,
        }
    }

    /// AbstractBulkByPaginatedSearchRequest.setMaxDocs
    fn set_max_docs(&mut self, max_docs: i32) -> Result<(), EsException> {
        if max_docs < 0 {
            return Err(EsException::illegal_argument(format!(
                "[max_docs] parameter cannot be negative, found [{max_docs}]"
            )));
        }
        if max_docs < self.slices {
            return Err(EsException::illegal_argument("[max_docs] should be >= [slices]"));
        }
        self.max_docs = max_docs;
        Ok(())
    }

    /// BulkByPaginatedSearchParallelizationHelper.sliceIntoSubRequests and
    /// AbstractBulkByPaginatedSearchRequest.doForSlice: the worker request
    /// of slice `slice` of `total`: its search sliced on the default field,
    /// a share of the requests per second and of max_docs (the first
    /// max_docs % total slices one more), no slices of its own.
    fn for_slice(&self, slice: i32, total: i32) -> Request {
        let mut worker = self.clone();
        let mut body = match serde_json::from_slice::<Value>(&self.search.body) {
            Ok(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        body.insert("slice".to_string(), serde_json::json!({ "id": slice, "max": total }));
        worker.search.body = serde_json::to_vec(&Value::Object(body)).expect("json");
        worker.has_slice = true;
        worker.slice_id = Some(slice);
        worker.slices = DEFAULT_SLICES;
        worker.requests_per_second = self.requests_per_second / total as f32;
        if self.max_docs != MAX_DOCS_ALL_MATCHES {
            worker.max_docs = self.max_docs / total + i32::from(slice < self.max_docs % total);
        }
        worker
    }

    /// AbstractBaseReindexRestHandler.setMaxDocsValidateIdentical
    pub(crate) fn set_max_docs_validate_identical(&mut self, max_docs: i32) -> Result<(), EsException> {
        if self.max_docs != MAX_DOCS_ALL_MATCHES && self.max_docs != max_docs {
            return Err(EsException::illegal_argument(format!(
                "[max_docs] set to two different values [{}] and [{max_docs}]",
                self.max_docs
            )));
        }
        self.set_max_docs(max_docs)
    }

    /// AbstractBulkByPaginatedSearchRequest.setConflicts
    pub(crate) fn set_conflicts(&mut self, conflicts: &str) -> Result<(), EsException> {
        self.abort_on_version_conflict = match conflicts {
            "proceed" => false,
            "abort" => true,
            _ => {
                return Err(EsException::illegal_argument(format!(
                    "conflicts may only be \"proceed\" or \"abort\" but was [{conflicts}]"
                )))
            }
        };
        Ok(())
    }

    /// DeleteByQueryRequest.validate (UpdateByQueryRequest has no checks of
    /// its own), over AbstractBulkByPaginatedSearchRequest.validate and the
    /// search's own
    fn validate(&self) -> Result<(), EsException> {
        let mut errors = crate::search::rest_checks(&self.search, self.index.as_deref())?;
        if self.has_from {
            errors.push("from is not supported in this context".to_string());
        }
        if self.has_stored_fields {
            errors.push("stored_fields is not supported in this context".to_string());
        }
        if !(self.max_docs == -1 || self.max_docs > 0) {
            errors.push(format!(
                "maxDocs should be greater than 0 if the request is limited to some number of documents or -1 if it isn't but it was [{}]",
                self.max_docs
            ));
        }
        if self.has_slice && self.slices != DEFAULT_SLICES {
            errors.push("can't specify both manual and automatic slicing at the same time".to_string());
        }
        let indices: Vec<String> = crate::indices_options::split_string_by_comma(self.index.as_deref().unwrap_or(""));
        let remote: Vec<&str> =
            indices.iter().map(String::as_str).filter(|e| crate::resolver::is_remote_index_name(e)).collect();
        if !remote.is_empty() {
            errors.push(format!(
                "Cross-cluster calls are not supported in this context but remote indices were requested: [{}]",
                remote.join(", ")
            ));
        }
        if self.kind == Kind::DeleteByQuery {
            if indices.is_empty() {
                errors.push("use _all if you really want to delete from all existing indexes".to_string());
            }
            if !self.body_has_query && self.search.q.is_none() {
                errors.push("query is missing".to_string());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(EsException::validation(&errors))
        }
    }
}

/// The Java class XContentParser.map() reads a value as.
fn java_class(v: &JVal) -> &'static str {
    match v {
        JVal::Null => "null",
        JVal::Bool(_) => "java.lang.Boolean",
        JVal::Str(_) => "java.lang.String",
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(n) if i32::try_from(n).is_ok() => "java.lang.Integer",
            Ok(_) => "java.lang.Long",
            Err(_) => "java.math.BigInteger",
        },
        JVal::Num { .. } => "java.lang.Double",
        JVal::Arr(_) => "java.util.ArrayList",
        JVal::Obj(_) => "java.util.HashMap",
    }
}

/// The ClassCastException of a cast of a body value to `target`.
pub(crate) fn class_cast(v: &JVal, target: &str) -> EsException {
    let class = java_class(v);
    let mut e = EsException::java(
        "class_cast_exception",
        format!("class {class} cannot be cast to class {target} ({class} and {target} are in module java.base of loader 'bootstrap')"),
    );
    e.status = 500;
    e
}

/// A body value cast to Number, then intValue: a long or big integer
/// keeps its low 32 bits, a double saturates.
fn number_int_value(v: &JVal) -> Result<i32, EsException> {
    match v {
        JVal::Num { raw, is_int: true } => match raw.parse::<i128>() {
            Ok(n) => Ok(n as i32),
            Err(_) => Ok(raw.parse::<f64>().map(|d| d as i32).unwrap_or(0)),
        },
        JVal::Num { raw, .. } => Ok(raw.parse::<f64>().map(|d| d as i32).unwrap_or(0)),
        other => Err(class_cast(other, "java.lang.Number")),
    }
}

/// A JSON value written back from the map XContentParser.map() reads it
/// into: every object a HashMap, its members in that map's order.
pub(crate) fn write_as_java_map(v: &JVal, out: &mut String) {
    match v {
        JVal::Null => out.push_str("null"),
        JVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JVal::Num { raw, is_int: true } => out.push_str(raw),
        JVal::Num { raw, .. } => out.push_str(&crate::json::java_double(raw.parse::<f64>().unwrap_or(0.0))),
        JVal::Str(s) => out.push_str(&string(s)),
        JVal::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_as_java_map(&item.val, out);
            }
            out.push(']');
        }
        JVal::Obj(entries) => {
            let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
            out.push('{');
            for (i, at) in hash_map_order(&keys).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let (k, v) = &entries[at];
                out.push_str(&string(k));
                out.push(':');
                write_as_java_map(&v.val, out);
            }
            out.push('}');
        }
    }
}

/// AbstractBulkByQueryRestHandler.extractRequestSpecificFields: the body
/// read as a map (a root that is no object reads as an empty one), the
/// fields of `consumers` taken out of it in the consumers' HashMap order
/// and handed to `consume`, and the rest written back. Empty when the
/// request has no body.
fn extract_request_specific_fields(
    req: &RestRequest,
    consumers: &[&str],
    mut consume: impl FnMut(&str, &es_data::json::Node) -> Result<(), EsException>,
) -> Result<Vec<u8>, EsException> {
    if !(req.has_content() || req.has_param("source")) {
        return Ok(Vec::new());
    }
    let body = content_or_source_param(req)?;
    let blank = es_data::json::skip_insignificant(&body, 0).map_err(crate::admin::body_parse_error)? == body.len();
    let mut entries = if blank {
        Vec::new()
    } else {
        match es_data::json::parse(&body).map_err(crate::admin::body_parse_error)?.val {
            JVal::Obj(entries) => entries,
            _ => Vec::new(),
        }
    };
    for at in hash_map_order(consumers) {
        let name = consumers[at];
        if let Some(i) = entries.iter().position(|(k, _)| k == name) {
            let (_, v) = entries.remove(i);
            if v.val != JVal::Null {
                consume(name, &v)?;
            }
        }
    }
    let mut out = String::new();
    write_as_java_map(&JVal::Obj(entries), &mut out);
    Ok(out.into_bytes())
}

/// AbstractBaseReindexRestHandler.parseSlices
pub(crate) fn parse_slices(req: &RestRequest) -> Result<Option<i32>, EsException> {
    let Some(text) = req.param("slices") else {
        return Ok(None);
    };
    if text == "auto" {
        return Ok(Some(AUTO_SLICES));
    }
    let bad = || {
        EsException::illegal_argument(format!(
            "[slices] must be a positive integer or the string \"auto\", but was [{text}]"
        ))
    };
    // Integer.parseInt's NumberFormatException is the cause
    let slices: i32 = text
        .parse()
        .map_err(|_| bad().with_cause(EsException::java("number_format_exception", format!("For input string: \"{text}\""))))?;
    if slices < 1 {
        return Err(bad());
    }
    Ok(Some(slices))
}

/// AbstractBaseReindexRestHandler.parseRequestsPerSecond: None when absent;
/// -1 is no throttle.
pub(crate) fn parse_requests_per_second(req: &RestRequest) -> Result<Option<f32>, EsException> {
    if req.param("requests_per_second").is_none() {
        return Ok(None);
    }
    let error = || EsException::illegal_argument("[requests_per_second] must be a float greater than 0. Use -1 to disable throttling.");
    // Float.parseFloat's NumberFormatException is the cause
    let rps = req
        .param_as_float("requests_per_second")
        .map_err(|e| match e.caused_by {
            Some(cause) => error().with_cause(*cause),
            None => error(),
        })?
        .unwrap_or(f32::INFINITY);
    if rps == -1.0 {
        return Ok(Some(f32::INFINITY));
    }
    if rps <= 0.0 {
        return Err(error());
    }
    Ok(Some(rps))
}

/// The body's `sort` holds a sort (SearchSourceBuilder.sorts() is not
/// empty), and its `size`.
pub(crate) fn body_sort_and_size(body: &[u8]) -> Result<(bool, Option<i32>), EsException> {
    let Some(root) = body_root(body)? else {
        return Ok((false, None));
    };
    let JVal::Obj(entries) = &root.val else {
        return Ok((false, None));
    };
    let mut sorts = false;
    let mut size = None;
    for (k, v) in entries {
        match k.as_str() {
            "sort" => sorts = !matches!(&v.val, JVal::Arr(items) if items.is_empty()),
            "size" => size = Some(crate::documents::int_value(v)?),
            _ => {}
        }
    }
    Ok((sorts, size))
}

/// The body names a key (SearchSourceBuilder: from, query, slice).
pub(crate) fn body_has(body: &[u8], key: &str) -> Result<bool, EsException> {
    Ok(match body_root(body)?.map(|n| n.val) {
        Some(JVal::Obj(entries)) => entries.iter().any(|(k, v)| k == key && v.val != JVal::Null),
        _ => false,
    })
}

/// The id of the body's slice, as the search parses it (an invalid slice
/// fails the search).
pub(crate) fn body_slice_id(body: &[u8]) -> Option<i32> {
    let root: Value = serde_json::from_slice(body).ok()?;
    root.get("slice")?.get("id")?.as_i64().and_then(|id| i32::try_from(id).ok())
}

/// RestDeleteByQueryAction / RestUpdateByQueryAction.buildRequest and
/// AbstractBaseReindexRestHandler.setCommonOptions: the request, with its
/// parameters all read (`search` the request the search runs as).
fn build_request(req: &RestRequest, kind: Kind) -> Result<(Request, RestRequest), EsException> {
    let mut r = Request::new(kind, req.param("index"));
    // the body's conflicts, max_docs and (update-by-query) script
    let consumers: &[&str] = match kind {
        Kind::DeleteByQuery => &["conflicts", "max_docs"],
        Kind::UpdateByQuery | Kind::Reindex => &["conflicts", "script", "max_docs"],
    };
    let mut script = None;
    let body = extract_request_specific_fields(req, consumers, |k, v| match (k, &v.val) {
        ("conflicts", JVal::Str(s)) => r.set_conflicts(s),
        ("conflicts", other) => Err(class_cast(other, "java.lang.String")),
        ("script", _) => {
            script = Some(crate::script::parse_script_object(v)?);
            Ok(())
        }
        (_, value) => r.set_max_docs_validate_identical(number_int_value(value)?),
    })?;
    r.script = script;
    // RestSearchAction.parseSearchRequest, over the search's parameters
    let params: BTreeMap<String, String> =
        req.params().iter().filter(|(k, _)| !NOT_SEARCH_PARAMS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let search_req = req.item(params, body.clone());
    let mut p = read_search_params(&search_req)?;
    // the size consumer: the URL's size is not the batch size
    if p.size.is_some() {
        return Err(EsException::illegal_argument("invalid parameter [size], use [max_docs] instead"));
    }
    req.absorb_consumed(&search_req);
    if kind == Kind::UpdateByQuery {
        r.pipeline = req.param("pipeline");
    }
    let (body_sorts, body_size) = body_sort_and_size(&body)?;
    r.batch_size = body_size.unwrap_or(DEFAULT_BATCH_SIZE);
    if let Some(n) = req.param_as_int("scroll_size")? {
        // SearchSourceBuilder.size
        if n < 0 {
            return Err(EsException::illegal_argument(format!("[size] parameter cannot be negative, found [{n}]")));
        }
        r.batch_size = n;
    }
    if let Some(c) = req.param("conflicts") {
        r.set_conflicts(&c)?;
    }
    // search_timeout: the search's timeout, as `timeout` is too
    // (parseSearchSource reads it); a local search ends within any
    // timeout, as a body's timeout does
    if req.has_param("search_timeout") {
        req.param_as_time("search_timeout")?;
    }
    // setCommonOptions
    r.refresh = req.param_as_bool("refresh", false)?;
    (r.timeout_ms, r.timeout) = request_timeout(req)?;
    if let Some(s) = parse_slices(req)? {
        r.slices = s;
    }
    if let Some(w) = req.param("wait_for_active_shards") {
        r.wait_for_active_shards = Some(parse_active_shard_count(&w)?);
    }
    if let Some(rps) = parse_requests_per_second(req)? {
        r.requests_per_second = rps;
    }
    if req.has_param("max_docs") {
        let n = req.param_as_int("max_docs")?.unwrap_or(-1);
        r.set_max_docs_validate_identical(n)?;
    }
    // the defaults of the request's search: a scroll, the batch size, and
    // for delete-by-query no _source; prepareSearchRequest: the vectors of
    // the source an update-by-query writes back (needsVectors)
    if p.scroll.is_none() {
        p.scroll = Some(DEFAULT_SCROLL_TIMEOUT_MS);
    }
    match (kind, &mut p.fetch_source) {
        (Kind::DeleteByQuery, None) => p.fetch_source = Some(FetchSourceContext::of(false, Vec::new(), Vec::new())),
        // FETCH_ALL_SOURCE_EXCLUDE_INFERENCE_FIELDS: no inference fields here
        (Kind::UpdateByQuery, None) => {
            p.fetch_source = Some(FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, Vec::new(), Vec::new()) })
        }
        (Kind::UpdateByQuery, Some(f)) if f.exclude_vectors.is_none() => f.exclude_vectors = Some(false),
        _ => {}
    }
    p.size = Some(r.batch_size);
    // RestSearchAction.parseSearchSource gives the scroll search the
    // `timeout` too (read above as the request's), but a scroll's query
    // phase has no timeout check (QueryPhase.getTimeoutCheck)
    p.timeout = None;
    r.has_from = p.from.is_some() || body_has(&body, "from")?;
    r.has_stored_fields = p.stored_fields.is_some();
    r.has_slice = body_has(&body, "slice")?;
    r.slice_id = if r.has_slice { body_slice_id(&body) } else { None };
    r.body_has_query = body_has(&body, "query")?;
    // prepareSearchRequest: sorted by _doc unless the search sorts, each
    // hit's sequence number and primary term; ClientScrollablePaginated
    // HitSource: no partial results
    if p.sort.is_none() && !body_sorts {
        p.sort = Some("_doc".to_string());
    }
    // needsSourceDocumentVersions: an update-by-query's when it asks
    if kind == Kind::DeleteByQuery {
        p.version = Some(false);
    }
    p.seq_no_primary_term = Some(true);
    p.allow_partial_search_results = Some(false);
    r.search = p;
    Ok((r, search_req))
}

/// BulkByPaginatedSearchTask.Status, as a worker keeps it.
#[derive(Default, Clone)]
struct Status {
    total: i64,
    updated: i64,
    created: i64,
    deleted: i64,
    batches: i64,
    version_conflicts: i64,
    noops: i64,
    throttled: Duration,
    /// the searches retried after a rejection
    search_retries: i64,
    requests_per_second: f32,
    canceled: Option<String>,
    /// what is left of the throttle delay (a slice's, in a leader's status)
    throttled_until: Duration,
    /// a worker's slice
    slice_id: Option<i32>,
    /// a leader's: each slice's status, its failure (the exception's
    /// fields), or None while it runs
    slices: Option<Vec<Option<Result<Status, String>>>>,
}

impl Status {
    /// getSuccessfullyProcessed: created + updated + deleted
    fn successfully_processed(&self) -> i64 {
        self.created + self.updated + self.deleted
    }
}

/// Status.innerXContent: the fields of a worker's status (updated and
/// created as the include_updated and include_created parameters ask).
fn status_fields(
    b: &mut XContentBuilder,
    s: &Status,
    canceled: Option<&str>,
    throttled_until: Duration,
    include_updated: bool,
    include_created: bool,
) {
    if let Some(id) = s.slice_id {
        b.field_i64("slice_id", i64::from(id));
    }
    b.field_i64("total", s.total);
    if include_updated {
        b.field_i64("updated", s.updated);
    }
    if include_created {
        b.field_i64("created", s.created);
    }
    b.field_i64("deleted", s.deleted);
    b.field_i64("batches", s.batches);
    b.field_i64("version_conflicts", s.version_conflicts);
    b.field_i64("noops", s.noops);
    b.start_object(Some("retries"));
    b.field_i64("bulk", 0);
    b.field_i64("search", s.search_retries);
    b.end_object();
    b.human_readable_time_nanos("throttled_millis", "throttled", s.throttled.as_nanos().min(i64::MAX as u128) as i64);
    // WorkerBulkByPaginatedSearchTaskState.handleCancel rethrottles a
    // cancelled worker to no throttle (a leader keeps its own)
    let rps = if s.requests_per_second == f32::INFINITY || (canceled.is_some() && s.slices.is_none()) {
        -1.0
    } else {
        s.requests_per_second
    };
    b.field_f32("requests_per_second", rps);
    if let Some(reason) = canceled {
        b.field_str("canceled", reason);
    }
    b.human_readable_time_nanos(
        "throttled_until_millis",
        "throttled_until",
        throttled_until.as_nanos().min(i64::MAX as u128) as i64,
    );
    if let Some(slices) = s.slices.as_ref().filter(|s| !s.is_empty()) {
        b.start_array("slices");
        for slice in slices {
            match slice {
                None => {
                    b.value_null();
                }
                Some(Ok(status)) => {
                    b.start_object(None);
                    status_fields(b, status, status.canceled.as_deref(), status.throttled_until, include_updated, include_created);
                    b.end_object();
                }
                Some(Err(fields)) => {
                    b.value_raw(&format!("{{{fields}}}"));
                }
            }
        }
        b.end_array();
    }
}

/// BulkByPaginatedSearchTask.Status(sliceStatuses, ...): the slices'
/// counts summed (a failed or running slice counts for nothing), the
/// leader's requests per second, the soonest throttle end.
fn merged_status(slices: Vec<Option<Result<Status, String>>>, canceled: Option<String>, requests_per_second: f32) -> Status {
    let mut merged = Status { requests_per_second, canceled, ..Status::default() };
    merged.throttled_until = slices.iter().flatten().flatten().map(|s| s.throttled_until).min().unwrap_or(Duration::ZERO);
    for status in slices.iter().flatten().flatten() {
        merged.total += status.total;
        merged.updated += status.updated;
        merged.created += status.created;
        merged.deleted += status.deleted;
        merged.batches += status.batches;
        merged.version_conflicts += status.version_conflicts;
        merged.noops += status.noops;
        merged.throttled += status.throttled;
        merged.search_retries += status.search_retries;
    }
    merged.slices = Some(slices);
    merged
}

/// A sliced request's leader (LeaderBulkByPaginatedSearchTaskState): its
/// requests per second, and its slices: each one's result once it is done,
/// the one that runs, and the rate a slice starts with.
pub(crate) struct LeaderStatus {
    task: Option<Arc<crate::tasks::Task>>,
    state: Mutex<LeaderState>,
}

struct LeaderState {
    /// the leader's requests per second (the source of truth after a
    /// rethrottle; the slices' rates are its share)
    requests_per_second: f32,
    /// each slice's status, its failure (the exception's fields), or None
    /// while it has not finished
    slices: Vec<Option<Result<Status, String>>>,
    /// the slice that runs and its worker
    running: Option<(usize, Arc<SharedStatus>)>,
    /// the requests per second of a slice that starts
    slice_requests_per_second: f32,
}

impl LeaderStatus {
    fn new(task: Option<Arc<crate::tasks::Task>>, requests_per_second: f32, slices: i32) -> LeaderStatus {
        let state = LeaderState {
            requests_per_second,
            slices: vec![None; slices as usize],
            running: None,
            slice_requests_per_second: requests_per_second / slices as f32,
        };
        LeaderStatus { task, state: Mutex::new(state) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LeaderState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn canceled(&self) -> Option<String> {
        self.task.as_ref().and_then(|t| t.reason_cancelled()).map(str::to_string)
    }

    /// TransportRethrottleAction.rethrottleParentTask: the leader's rate,
    /// then the slices that have not finished, each given its share (the
    /// one that runs rethrottled, the others starting with it). The status
    /// of taskInfoGivenSubtaskInfo: the slices done and the ones that have
    /// not finished, as they stand; None when every slice is done.
    fn rethrottle(&self, requests_per_second: f32) -> Option<Status> {
        let mut state = self.lock();
        state.requests_per_second = requests_per_second;
        let running = state.slices.iter().filter(|s| s.is_none()).count();
        if running == 0 {
            return None;
        }
        let share = requests_per_second / running as f32;
        state.slice_requests_per_second = share;
        if let Some((_, worker)) = &state.running {
            worker.throttle.rethrottle(share);
        }
        let mut slices = state.slices.clone();
        for (i, slice) in slices.iter_mut().enumerate() {
            if slice.is_none() {
                let status = match &state.running {
                    Some((r, worker)) if *r == i => worker.snapshot(),
                    _ => Status { slice_id: Some(i as i32), requests_per_second: share, ..Status::default() },
                };
                *slice = Some(Ok(status));
            }
        }
        Some(merged_status(slices, self.canceled(), requests_per_second))
    }
}

impl crate::tasks::TaskStatus for LeaderStatus {
    // LeaderBulkByPaginatedSearchTaskState.getStatus: the slices done so far
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        let (slices, requests_per_second) = {
            let state = self.lock();
            (state.slices.clone(), state.requests_per_second)
        };
        let canceled = self.canceled();
        let status = merged_status(slices, canceled.clone(), requests_per_second);
        status_fields(b, &status, canceled.as_deref(), status.throttled_until, true, true);
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

/// A worker's status as the tasks API reads it while the task runs
/// (BulkByPaginatedSearchTask.getStatus), and its throttle.
pub(crate) struct SharedStatus {
    task: Option<Arc<crate::tasks::Task>>,
    current: Mutex<Status>,
    throttle: Throttle,
}

impl SharedStatus {
    fn new(task: Option<Arc<crate::tasks::Task>>, status: Status) -> SharedStatus {
        let throttle = Throttle::new(status.requests_per_second);
        SharedStatus { task, current: Mutex::new(status), throttle }
    }

    fn publish(&self, status: &Status) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = status.clone();
    }

    /// WorkerBulkByPaginatedSearchTaskState.getStatus: the counts, the
    /// rate and the throttle delay as they stand
    fn snapshot(&self) -> Status {
        let mut status = self.current.lock().unwrap_or_else(|e| e.into_inner()).clone();
        status.requests_per_second = self.throttle.requests_per_second();
        status.throttled_until = self.throttle.throttled_until();
        status
    }
}

impl crate::tasks::TaskStatus for SharedStatus {
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        let status = self.snapshot();
        let canceled = self.task.as_ref().and_then(|t| t.reason_cancelled());
        status_fields(b, &status, canceled, status.throttled_until, true, true);
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

/// A status as it stood (the leader's status a rethrottle answers with).
struct FixedStatus(Status);

impl crate::tasks::TaskStatus for FixedStatus {
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        status_fields(b, &self.0, self.0.canceled.as_deref(), self.0.throttled_until, true, true);
    }
}

/// The task state BulkByPaginatedSearchParallelizationHelper.initTaskState
/// gives a task: a worker's, or a leader's for a sliced request.
enum TaskState {
    Worker(Arc<SharedStatus>),
    Leader(Arc<LeaderStatus>),
}

/// TransportRethrottleAction.rethrottle: a worker rethrottled
/// (rethrottleChildTask), or a leader (rethrottleParentTask); the task's
/// info with its status after the change. A reindex, update-by-query or
/// delete-by-query that has no state yet cannot be rethrottled; any other
/// task is not a BulkByPaginatedSearchTask.
pub(crate) fn rethrottle_task(
    node_id: &str,
    task: &Arc<crate::tasks::Task>,
    requests_per_second: f32,
) -> Result<crate::tasks::TaskInfo, EsException> {
    let status = task.status();
    let any = status.as_ref().and_then(|s| s.0.as_any());
    if let Some(worker) = any.and_then(|a| a.downcast_ref::<SharedStatus>()) {
        worker.throttle.rethrottle(requests_per_second);
        return Ok(task.info(node_id, true));
    }
    if let Some(leader) = any.and_then(|a| a.downcast_ref::<LeaderStatus>()) {
        let mut info = task.info(node_id, true);
        if let Some(status) = leader.rethrottle(requests_per_second) {
            info.status = Some(crate::tasks::StatusRef(Arc::new(FixedStatus(status))));
        }
        return Ok(info);
    }
    if [Kind::DeleteByQuery, Kind::UpdateByQuery, Kind::Reindex].iter().any(|k| k.action() == task.action) {
        return Err(EsException::illegal_argument(format!(
            "task [{}] has not yet been initialized to the point where it knows how to rethrottle itself",
            task.id
        )));
    }
    // the ClassCastException of the operation's cast, the task's class a
    // CancellableTask or a Task (the classes of particular actions' tasks
    // are not told apart)
    let class = if task.cancellable { "org.elasticsearch.tasks.CancellableTask" } else { "org.elasticsearch.tasks.Task" };
    let target = "org.elasticsearch.index.reindex.BulkByPaginatedSearchTask";
    let reason = format!(
        "class {class} cannot be cast to class {target} ({class} and {target} are in module org.elasticsearch.server@9.6.0 of loader 'app')"
    );
    Err(EsException { status: 500, ..EsException::java("class_cast_exception", reason) })
}

/// A hit of a search response.
pub(crate) struct Hit {
    pub(crate) index: String,
    pub(crate) id: String,
    pub(crate) routing: Option<String>,
    pub(crate) seq_no: i64,
    pub(crate) primary_term: i64,
    /// the hit's version (asked for when the writes use it)
    pub(crate) version: i64,
    /// the hit's sort values (a point in time's search_after)
    pub(crate) sort: Option<Value>,
    /// the hit's _source as the response holds it (None without one)
    pub(crate) source: Option<String>,
}

/// The `_source` of each hit of a search response, as its bytes stand in
/// the response (the document's source, copied as Elasticsearch copies a
/// hit's source bytes into the request it builds).
fn raw_sources(body: &str) -> Vec<Option<String>> {
    let Ok(root) = es_data::json::parse(body.as_bytes()) else {
        return Vec::new();
    };
    let mut line_starts = vec![0usize];
    line_starts.extend(body.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    let offset = |line: usize, column: usize| line_starts.get(line - 1).map(|s| s + column - 1);
    let member = |n: &es_data::json::Node, key: &str| -> Option<es_data::json::Node> {
        match &n.val {
            JVal::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            _ => None,
        }
    };
    let Some(JVal::Arr(hits)) = member(&root, "hits").and_then(|h| member(&h, "hits")).map(|h| h.val) else {
        return Vec::new();
    };
    hits.iter()
        .map(|hit| {
            let source = member(hit, "_source")?;
            let start = offset(source.line, source.column)?;
            let end = offset(source.end.0, source.end.1)? + 1;
            body.get(start..end).map(str::to_string)
        })
        .collect()
}

/// ClientScrollablePaginatedHitSource.wrapSearchResponse: the hits, the
/// total, the shard failures, whether it timed out, the scroll id.
pub(crate) struct Page {
    pub(crate) hits: Vec<Hit>,
    pub(crate) total: i64,
    /// each failure as PaginatedSearchFailure.toXContent writes it
    pub(crate) failures: Vec<String>,
    pub(crate) failure_status: u16,
    pub(crate) timed_out: bool,
    pub(crate) scroll_id: Option<String>,
    /// ClientPitPaginatedHitSource: the point in time's id the response
    /// returns, the last hit's sort values
    pub(crate) pit_id: Option<String>,
    pub(crate) last_sort: Option<Value>,
}

fn read_page(response: &Response) -> Result<Page, EsException> {
    let body: Value = serde_json::from_str(&response.body)
        .map_err(|e| EsException::internal(format!("an unreadable search response: {e}")))?;
    let total = match &body["hits"]["total"] {
        Value::Object(o) => o.get("value").and_then(Value::as_i64).unwrap_or(-1),
        Value::Number(n) => n.as_i64().unwrap_or(-1),
        _ => -1,
    };
    let mut hits = Vec::new();
    let mut sources = raw_sources(&response.body).into_iter();
    for h in body["hits"]["hits"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        hits.push(Hit {
            source: sources.next().flatten(),
            index: h["_index"].as_str().unwrap_or_default().to_string(),
            id: h["_id"].as_str().unwrap_or_default().to_string(),
            // ClientHit.getRouting: a slice-enabled index shows `_slice`
            routing: h["_routing"]
                .as_str()
                .or_else(|| h["_slice"].as_str())
                .or_else(|| h["fields"]["_slice"][0].as_str())
                .map(str::to_string),
            seq_no: h["_seq_no"].as_i64().unwrap_or(es_codec::translog_ops::UNASSIGNED_SEQ_NO),
            primary_term: h["_primary_term"].as_i64().unwrap_or(0),
            version: h["_version"].as_i64().unwrap_or(-1),
            sort: h.get("sort").filter(|v| !v.is_null()).cloned(),
        });
    }
    // PaginatedSearchFailure.toXContent of each shard failure
    let mut failures = Vec::new();
    let mut failure_status = 0;
    for f in body["_shards"]["failures"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let status = f["status"].as_u64().unwrap_or(500) as u16;
        failure_status = failure_status.max(status);
        let mut fields = Vec::new();
        if let Some(i) = f["index"].as_str() {
            fields.push(format!(r#""index":{}"#, string(i)));
        }
        if let Some(s) = f["shard"].as_i64() {
            fields.push(format!(r#""shard":{s}"#));
        }
        if let Some(n) = f["node"].as_str() {
            fields.push(format!(r#""node":{}"#, string(n)));
        }
        fields.push(format!(r#""status":{status}"#));
        fields.push(format!(r#""reason":{}"#, f["reason"]));
        failures.push(format!("{{{}}}", fields.join(",")));
    }
    let last_sort = hits.last().and_then(|h| h.sort.clone());
    Ok(Page {
        pit_id: body["pit_id"].as_str().map(str::to_string),
        last_sort,
        hits,
        total,
        failures,
        failure_status,
        timed_out: body["timed_out"].as_bool().unwrap_or(false),
        scroll_id: body["_scroll_id"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
    })
}

/// How the worker finished (finishHim's arguments when it did not fail).
struct Finish {
    bulk_failures: Vec<String>,
    search_failures: Vec<String>,
    /// the highest status among the failures
    failure_status: u16,
    timed_out: bool,
}

/// The current task's cancellation reason.
fn cancelled() -> Option<String> {
    crate::tasks::current().and_then(|t| t.reason_cancelled().map(str::to_string))
}

/// Waits the throttle delay (delayPrepareBulkRequest), as a rethrottle
/// moves it; a cancellation ends it. The delay that ran counts as
/// throttled time.
fn throttle(status: &mut Status, shared: &SharedStatus, delay: Duration) {
    shared.publish(status);
    status.throttled += shared.throttle.delay(delay, || cancelled().is_some());
    status.requests_per_second = shared.throttle.requests_per_second();
    shared.publish(status);
}

/// AbstractAsyncBulkByPaginatedSearchAction with AsyncDeleteByQueryAction:
/// the batches, until the hits run out, max_docs documents are deleted, a
/// batch fails or the task is cancelled.
fn run_batches(
    node: &Node,
    r: &Request,
    search_req: &RestRequest,
    status: &mut Status,
    shared: &SharedStatus,
    pager: &mut Pager,
    destinations: &mut BTreeSet<String>,
) -> Result<Finish, EsException> {
    let done = |bulk_failures: Vec<String>, failure_status: u16| Finish {
        bulk_failures,
        search_failures: Vec::new(),
        failure_status,
        timed_out: false,
    };
    let scroll_ms = r.search.scroll;
    let first = match pager {
        Pager::Scroll { .. } => read_page(&node.run_search_or_count(search_req, true, r.index.clone(), r.search.clone(), Instant::now())?),
        Pager::Pit { id, keep_alive_ms, .. } => {
            // prepareSearchRequest: an accurate total for the first batch
            let mut p = r.search.clone();
            p.body = pit_body(&r.search.body, id, *keep_alive_ms, None);
            if p.track_total_hits_up_to.is_none() {
                p.track_total_hits_up_to = Some(TRACK_TOTAL_HITS_ACCURATE);
            }
            read_page(&node.run_search_or_count(search_req, true, None, p, Instant::now())?)
        }
        Pager::Remote(source) => {
            let page = source.first_page();
            status.search_retries = source.search_retries;
            page
        }
    };
    let mut next_page = Some(first);
    let mut last_batch_size = 0usize;
    // the script applier, its script compiled for the first hit it reads
    let mut applier: Option<crate::write_script::Applier> = None;
    loop {
        let mut page = next_page.take().expect("a page")?;
        match pager {
            Pager::Scroll { id } => {
                if page.scroll_id.is_some() {
                    *id = page.scroll_id.clone();
                }
            }
            Pager::Pit { id, total, search_after, .. } => {
                if let Some(new_id) = page.pit_id.take() {
                    *id = new_id;
                }
                *search_after = page.last_sort.take();
                // later batches report the first batch's total
                page.total = *total.get_or_insert(page.total);
            }
            // the remote source keeps its own cursor
            Pager::Remote(_) => {}
        }
        // onPaginatedSearchResponse
        if let Some(reason) = cancelled() {
            status.canceled = Some(reason);
            return Ok(done(Vec::new(), 0));
        }
        if !page.failures.is_empty() || page.timed_out {
            return Ok(Finish {
                bulk_failures: Vec::new(),
                search_failures: page.failures,
                failure_status: page.failure_status,
                timed_out: page.timed_out,
            });
        }
        status.total = if r.max_docs > 0 { page.total.min(r.max_docs as i64) } else { page.total };
        shared.publish(status);
        let mut remaining: &[Hit] = &page.hits;
        // the batches of this response
        let mut response_batch_size = 0usize;
        loop {
            // delayPrepareBulkRequest, then prepareBulkRequest
            throttle(status, shared, shared.throttle.wait_time(last_batch_size));
            if let Some(reason) = cancelled() {
                status.canceled = Some(reason);
                return Ok(done(Vec::new(), 0));
            }
            if remaining.is_empty() {
                return Ok(done(Vec::new(), 0));
            }
            status.batches += 1;
            shared.publish(status);
            let take = if r.max_docs != MAX_DOCS_ALL_MATCHES {
                let left = (r.max_docs as i64 - status.successfully_processed()).max(0) as usize;
                left.min(remaining.len())
            } else {
                remaining.len()
            };
            let (batch, rest) = remaining.split_at(take);
            remaining = rest;
            // buildBulk: for each hit (accept: an update needs its source)
            // a delete (AsyncDeleteByQueryAction) or an index request of its
            // source (AsyncIndexBySearchAction), if the document is still the
            // version the search saw, with the hit's routing (copyMetadata)
            let mut items: Vec<WriteItem> = Vec::with_capacity(batch.len());
            for hit in batch {
                // accept: a write of the source needs one
                let source = match (r.kind, &hit.source) {
                    (Kind::DeleteByQuery, _) => None,
                    (_, Some(source)) => Some(source.clone().into_bytes()),
                    (_, None) => {
                        return Err(EsException::illegal_argument(format!(
                            "[{}][{}] didn't store _source",
                            hit.index, hit.id
                        )))
                    }
                };
                let item = match (r.kind, &r.dest) {
                    (Kind::Reindex, Some(dest)) => reindex_item(dest, r.search.routing_from_slice, hit, source.unwrap_or_default()),
                    _ => {
                        let mut item = WriteItem::new(hit.index.clone());
                        item.id = Some(hit.id.clone());
                        match source {
                            None => item.delete = true,
                            Some(source) => {
                                item.source = source;
                                item.pipeline = r.pipeline.clone();
                            }
                        }
                        // copyRouting: the slice provenance of the search's
                        item.routing = hit.routing.clone();
                        item.routing_from_slice = r.search.routing_from_slice;
                        item.if_seq_no = hit.seq_no;
                        item.if_primary_term = hit.primary_term;
                        item
                    }
                };
                // ScriptApplier.apply: the script's write, if any
                let item = match &r.script {
                    None => Some(item),
                    Some(script) => {
                        let flavor = match r.kind {
                            Kind::Reindex => crate::write_script::Flavor::Reindex,
                            _ => crate::write_script::Flavor::UpdateByQuery,
                        };
                        if applier.is_none() {
                            applier = Some(crate::write_script::Applier::compile(flavor, script)?);
                        }
                        let hit_meta = crate::write_script::HitMeta {
                            index: &hit.index,
                            id: &hit.id,
                            version: hit.version,
                            routing: hit.routing.as_deref(),
                        };
                        applier.as_ref().expect("compiled").apply(&hit_meta, item)?
                    }
                };
                match item {
                    Some(item) => items.push(item),
                    None => status.noops += 1,
                }
            }
            let deletes: Vec<bool> = items.iter().map(|i| i.delete).collect();
            let batch_size = items.len();
            if batch_size > 0 {
                let wait = ActiveShardWait {
                    count: r.wait_for_active_shards,
                    timeout_ms: r.timeout_ms,
                    timeout: r.timeout.clone(),
                };
                let outcomes = execute_writes(node, items, RefreshPolicy::None, &wait, crate::write_pressure::CoordinatingCharge::Request)?;
                // onBulkResponse
                let mut failures = Vec::new();
                let mut failure_status = 0u16;
                for (o, delete) in outcomes.iter().zip(deletes) {
                    match &o.result {
                        Err(e) => {
                            // recordFailure: a version conflict is counted, and
                            // only fails the request when it aborts on them
                            if e.status == 409 {
                                status.version_conflicts += 1;
                                if !r.abort_on_version_conflict {
                                    continue;
                                }
                            }
                            failure_status = failure_status.max(e.status);
                            failures.push(bulk_failure(o, e));
                        }
                        Ok((result, _)) => {
                            match (delete, result.result) {
                                (true, _) => status.deleted += 1,
                                (false, es_index::engine::DocResult::Created) => status.created += 1,
                                (false, _) => status.updated += 1,
                            }
                            destinations.insert(o.index.clone());
                        }
                    }
                }
                shared.publish(status);
                if let Some(reason) = cancelled() {
                    status.canceled = Some(reason);
                    return Ok(done(Vec::new(), 0));
                }
                if !failures.is_empty() {
                    return Ok(done(failures, failure_status));
                }
                if r.max_docs != MAX_DOCS_ALL_MATCHES && status.successfully_processed() >= r.max_docs as i64 {
                    return Ok(done(Vec::new(), 0));
                }
                if !pager.has_more() {
                    return Ok(done(Vec::new(), 0));
                }
            }
            // notifyDone
            last_batch_size = batch_size;
            response_batch_size += batch_size;
            if remaining.is_empty() {
                break;
            }
        }
        // the next page, the search context kept alive through the
        // throttle delay
        let wait = shared.throttle.wait_time(response_batch_size);
        let extra = wait.as_millis() as i64;
        next_page = Some(match pager {
            Pager::Scroll { id: None } | Pager::Pit { search_after: None, .. } => return Ok(done(Vec::new(), 0)),
            Pager::Scroll { id: Some(id) } => {
                let keep_alive = scroll_ms.unwrap_or(DEFAULT_SCROLL_TIMEOUT_MS) + extra;
                let body = serde_json::json!({ "scroll_id": id, "scroll": format!("{keep_alive}ms") }).to_string();
                read_page(&node.search_scroll(&search_req.item(BTreeMap::new(), body.into_bytes()))?)
            }
            Pager::Pit { id, keep_alive_ms, search_after: Some(after), .. } => {
                // ClientPitPaginatedHitSource.doNextPitSearch: the cached
                // total stands in for counting the hits again
                let mut p = r.search.clone();
                p.body = pit_body(&r.search.body, id, *keep_alive_ms + extra, Some(after));
                p.track_total_hits_up_to = Some(TRACK_TOTAL_HITS_DISABLED);
                read_page(&node.run_search_or_count(search_req, true, None, p, Instant::now())?)
            }
            Pager::Remote(source) if !source.has_more() => return Ok(done(Vec::new(), 0)),
            Pager::Remote(source) => {
                let page = source.next_page(wait);
                status.search_retries = source.search_retries;
                page
            }
        });
    }
}

/// The search body of a point in time's page: the request's search, over
/// the point in time, after the last hit read.
fn pit_body(base: &[u8], id: &str, keep_alive_ms: i64, search_after: Option<&Value>) -> Vec<u8> {
    let mut body = match serde_json::from_slice::<Value>(base) {
        Ok(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    body.insert("pit".to_string(), serde_json::json!({ "id": id, "keep_alive": format!("{keep_alive_ms}ms") }));
    if let Some(after) = search_after {
        body.insert("search_after".to_string(), after.clone());
    }
    serde_json::to_vec(&Value::Object(body)).expect("json")
}

/// Reindexer.AsyncIndexBySearchAction.buildRequest with copyRouting: the
/// hit's source indexed into the destination, under its id, with the
/// destination's options. `source_slice_mode`: the source is read with
/// `_slice`.
fn reindex_item(dest: &Dest, source_slice_mode: bool, hit: &Hit, source: Vec<u8>) -> WriteItem {
    use es_index::version_type::VersionType;
    let mut item = WriteItem::new(dest.index.clone());
    // internal versioning copies the destination's version (any); else
    // the document's own
    item.version_type = dest.version_type;
    if dest.version_type != VersionType::Internal {
        item.version = hit.version;
    }
    item.id = (!dest.drop_id).then(|| hit.id.clone());
    item.source = source;
    item.pipeline = dest.pipeline.clone();
    item.create = dest.create;
    item.require_alias = dest.require_alias;
    (item.routing, item.routing_from_slice) = if dest.routing_from_slice {
        // a destination `_slice` routes every document to it
        (dest.routing.clone(), true)
    } else if source_slice_mode && dest.routing.is_none() {
        // read by slice with no routing asked for: a slice-enabled
        // destination keeps each document's slice, another drops it (ids
        // of several slices may then collide)
        if dest.slice_enabled {
            (hit.routing.clone(), true)
        } else {
            (None, false)
        }
    } else {
        let routing = match dest.routing.as_deref() {
            None | Some("keep") => hit.routing.clone(),
            Some("discard") => None,
            Some(spec) => spec.strip_prefix('=').map(str::to_string),
        };
        (routing, false)
    };
    item
}

/// BulkItemResponse.Failure.toXContent: index, id, cause, status (a delete
/// has no failure store status).
fn bulk_failure(o: &ItemOutcome, e: &EsException) -> String {
    format!(
        r#"{{"index":{}{},"cause":{{{}}},"status":{}}}"#,
        string(&o.index),
        o.id.as_deref().map(|id| format!(r#","id":{}"#, string(id))).unwrap_or_default(),
        exception_fields(e, false),
        e.status
    )
}

/// BulkByPaginatedSearchResponse.toXContent with Status.innerXContent
/// (include_created false, include_updated for update-by-query only:
/// AbstractBaseReindexRestHandler.doPrepareRequest's arguments).
fn render(took_ms: u128, status: &Status, finish: &Finish, human: bool, include_updated: bool, include_created: bool) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_i64("took", took_ms.min(i64::MAX as u128) as i64);
    b.field_bool("timed_out", finish.timed_out);
    status_fields(&mut b, status, status.canceled.as_deref(), Duration::ZERO, include_updated, include_created);
    b.start_array("failures");
    for f in finish.bulk_failures.iter().chain(&finish.search_failures) {
        b.value_raw(f);
    }
    b.end_array();
    b.end_object();
    b.into_string()
}

/// BulkByPaginatedSearchParallelizationHelper.countSlicesBasedOnShards:
/// the fewest shards of the request's indices (20 at most).
fn auto_slices(node: &Node, r: &Request) -> Result<i32, EsException> {
    let project = crate::resolver::Project::from_node(node)?;
    let options = r.search.indices_options.unwrap_or(crate::indices_options::IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
    let expressions = crate::indices_options::split_string_by_comma(r.index.as_deref().unwrap_or(""));
    let names = crate::resolver::concrete_index_names(&project, options, true, &expressions)?;
    let mut least: Option<usize> = None;
    for name in names {
        let shards = match node.resolve(&name) {
            Some(Resolved::Managed(svc)) => svc.number_of_shards() as usize,
            Some(Resolved::Static(entry)) => entry.number_of_shards as usize,
            None => continue,
        };
        least = Some(least.map_or(shards, |l| l.min(shards)));
    }
    let mut least = least.unwrap_or(1);
    if r.search.routing.is_some() || r.search.routing_from_slice {
        // the shards the routing (or the slices) selects: the groups of
        // a search shards request with it
        let (_, targets) = node.search_shard_ids(r.index.as_deref(), r.search.routing.as_deref(), r.search.routing_from_slice, options)?;
        least = targets.iter().map(|(_, shards)| shards.len()).min().unwrap_or(1);
    }
    Ok(least.min(AUTO_SLICE_CEILING) as i32)
}

/// RestDeleteByQueryAction + TransportDeleteByQueryAction.
pub fn delete_by_query(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    by_query(node, req, Kind::DeleteByQuery)
}

/// RestUpdateByQueryAction + TransportUpdateByQueryAction.
pub fn update_by_query(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    by_query(node, req, Kind::UpdateByQuery)
}

fn by_query(node: &Node, req: &RestRequest, kind: Kind) -> Result<Response, EsException> {
    let (r, search_req) = build_request(req, kind)?;
    let wait_for_completion = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    r.validate()?;
    // DeleteByQueryRequest.toString / UpdateByQueryRequest.toString
    let indices = crate::indices_options::split_string_by_comma(r.index.as_deref().unwrap_or(""));
    let mut description = format!("{} {}", kind.name(), indices_string(&indices));
    // AbstractBulkIndexByPaginatedSearchRequest.searchToString
    if let Some(script) = &r.script {
        description.push_str(&format!(" updated with {}", script.description_string()));
    }
    execute(node, req, r, &search_req, wait_for_completion, description)
}

/// AbstractBulkByPaginatedSearchRequest.searchToString: the indices as
/// Arrays.toString prints them.
pub(crate) fn indices_string(indices: &[String]) -> String {
    if indices.is_empty() {
        "[all indices]".to_string()
    } else {
        format!("[{}]", indices.join(", "))
    }
}

/// The validated request run as the transport action runs it: the task's
/// description and status, the batches over a scroll or a point in time,
/// the search context released, the destinations refreshed, the response.
pub(crate) fn execute(
    node: &Node,
    req: &RestRequest,
    r: Request,
    search_req: &RestRequest,
    wait_for_completion: bool,
    description: String,
) -> Result<Response, EsException> {
    let kind = r.kind;
    if !wait_for_completion {
        return execute_in_background(node, r, search_req, description);
    }
    let mut r = r;
    let task = crate::tasks::current();
    let state = init_task_state(node, &mut r, description, task.clone())?;
    let outcome = run(node, r, search_req, state, task)?;
    // BulkIndexByPaginatedSearchResponseContentListener: the response with
    // the counts the API reports, its HTTP status the highest failure
    // status (408 for a timeout)
    let mut http_status = if outcome.finish.timed_out { 408 } else { 200 };
    http_status = http_status.max(outcome.finish.failure_status);
    let body = render(
        outcome.took.as_millis(),
        &outcome.status,
        &outcome.finish,
        req.human(),
        kind != Kind::DeleteByQuery,
        kind == Kind::Reindex,
    );
    Ok(Response::json(http_status, body))
}

/// AbstractBaseReindexRestHandler.doPrepareRequest with
/// wait_for_completion=false: the request (validated already) runs as a
/// task of its own, which stores its result in `.tasks` when it ends
/// (setShouldStoreResult); the response names the task.
fn execute_in_background(node: &Node, r: Request, search_req: &RestRequest, description: String) -> Result<Response, EsException> {
    let shared = node.this.client().node().ok_or_else(|| {
        EsException::not_supported(format!("[wait_for_completion=false] on [{}] where the node is not shared", r.kind.api()))
    })?;
    // the task the action runs as: the request's action and headers
    let request_task = crate::tasks::current();
    let action = request_task.as_ref().map(|t| t.action.clone()).unwrap_or_else(|| r.kind.action().to_string());
    let headers = request_task.as_ref().map(|t| t.headers.clone()).unwrap_or_default();
    let search_req = search_req.detached();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(format!("{}-task", r.kind.api().trim_start_matches('_')))
        .stack_size(crate::http::CONNECTION_STACK_SIZE)
        .spawn(move || {
            let node = shared;
            let guard = node.tasks.register(crate::tasks::NewTask {
                kind: "transport",
                action: &action,
                description: String::new(),
                parent: crate::tasks::TaskId::empty(),
                headers,
                cancellable: true,
            });
            let _current = crate::tasks::enter(Some(guard.task.clone()));
            // the task's state set before its id is answered, so that a
            // rethrottle that follows finds it
            let mut r = r;
            let state = init_task_state(&node, &mut r, description, Some(guard.task.clone()));
            let _ = sender.send(guard.task.id);
            // TaskResultStoringActionListener: the response as
            // XContentHelper.toXContent writes it (human readable, every
            // count), or the failure, stored before the task unregisters
            let outcome = state
                .and_then(|state| run(&node, r, &search_req, state, Some(guard.task.clone())))
                .map(|o| render(o.took.as_millis(), &o.status, &o.finish, true, true, true));
            if let Err(e) = crate::task_results::store(&node, &guard.task, &outcome) {
                eprintln!("couldn't store the result of task [{}:{}]: {}", node.local.id, guard.task.id, e.reason);
            }
            drop(guard);
        })
        .map_err(|e| EsException::internal(format!("could not start the task's thread: {e}")))?;
    let id = receiver.recv().map_err(|_| EsException::internal("the task's thread ended before it registered"))?;
    // sendTask
    let body = format!(r#"{{"task":{}}}"#, crate::json::string(&format!("{}:{id}", node.local.id)));
    Ok(Response::json(200, body))
}

/// What a request leaves: its run time, status and failures.
struct Outcome {
    took: Duration,
    status: Status,
    finish: Finish,
}

/// The task's description (the request's toString), then
/// BulkByPaginatedSearchParallelizationHelper.initTaskState: the slices
/// resolved, the task a leader of its slices or a worker.
fn init_task_state(
    node: &Node,
    r: &mut Request,
    description: String,
    task: Option<Arc<crate::tasks::Task>>,
) -> Result<TaskState, EsException> {
    if let Some(task) = &task {
        task.set_description(description);
    }
    if r.slices == AUTO_SLICES {
        r.slices = auto_slices(node, r)?;
    }
    if r.slices > 1 {
        let leader = Arc::new(LeaderStatus::new(task.clone(), r.requests_per_second, r.slices));
        if let Some(task) = &task {
            task.set_status(leader.clone());
        }
        return Ok(TaskState::Leader(leader));
    }
    let status = Status { requests_per_second: r.requests_per_second, slice_id: r.slice_id, ..Status::default() };
    let shared = Arc::new(SharedStatus::new(task.clone(), status));
    if let Some(task) = &task {
        task.set_status(shared.clone());
    }
    Ok(TaskState::Worker(shared))
}

/// The validated request run as the transport action runs it: one worker
/// or, sliced, a worker per slice.
fn run(
    node: &Node,
    r: Request,
    search_req: &RestRequest,
    state: TaskState,
    task: Option<Arc<crate::tasks::Task>>,
) -> Result<Outcome, EsException> {
    let shared = match state {
        TaskState::Leader(leader) => return execute_sliced(node, r, search_req, &leader, task),
        TaskState::Worker(shared) => shared,
    };
    let started = Instant::now();
    if let Some(remote) = r.remote.clone() {
        // Reindexer.lookupRemoteVersionAndExecute: the remote's version
        // decides how it is read
        let client = crate::remote_reindex::Client::new(Arc::new(remote.info.clone()));
        let version = crate::remote_reindex::lookup_version(&client, &remote)?;
        let worker = run_worker(node, r, search_req, &shared, None, true, Some((client, version)))?;
        return Ok(Outcome { took: started.elapsed(), status: worker.status, finish: worker.finish });
    }
    // Reindexer.openPitAndExecute: a point in time over the source
    // indices, pruned by the query
    let pit = match r.pit_keep_alive_ms {
        Some(keep_alive_ms) => Some(open_pit(node, search_req, &r, keep_alive_ms)?),
        None => None,
    };
    let worker = run_worker(node, r, search_req, &shared, pit, true, None)?;
    Ok(Outcome { took: started.elapsed(), status: worker.status, finish: worker.finish })
}

/// What a worker leaves: its status, failures and run time, and the
/// point in time it read last (a shared one is the leader's to close).
struct Worker {
    took: Duration,
    status: Status,
    finish: Finish,
    pit: Option<String>,
}

/// A worker (an unsliced request, or one slice of a sliced one): the
/// batches over a scroll or the point in time given, the scroll cleared
/// (the point in time closed when the worker owns it), the destinations
/// refreshed.
fn run_worker(
    node: &Node,
    mut r: Request,
    search_req: &RestRequest,
    shared: &SharedStatus,
    pit: Option<String>,
    owns_pit: bool,
    remote: Option<(crate::remote_reindex::Client, crate::remote_reindex::Version)>,
) -> Result<Worker, EsException> {
    // prepareSearchRequest: no scroll when the first batch holds every
    // document to process
    if r.pit_keep_alive_ms.is_none()
        && !r.has_slice
        && r.max_docs != MAX_DOCS_ALL_MATCHES
        && r.max_docs <= r.batch_size
        && r.abort_on_version_conflict
    {
        r.search.scroll = None;
    }
    let started = Instant::now();
    let mut status = Status { requests_per_second: r.requests_per_second, slice_id: r.slice_id, ..Status::default() };
    let mut pager = match (remote, pit, r.pit_keep_alive_ms) {
        (Some((client, version)), _, _) => {
            // the remote's scroll, unless its first batch holds every
            // document to process
            let scroll = !(!r.has_slice
                && r.max_docs != MAX_DOCS_ALL_MATCHES
                && r.max_docs <= r.batch_size
                && r.abort_on_version_conflict);
            let request = r.remote.clone().expect("a remote request");
            Pager::Remote(Box::new(crate::remote_reindex::RemoteSource::open(
                client,
                request,
                version,
                r.batch_size,
                r.search.version.unwrap_or(false),
                r.search.fetch_source.clone(),
                scroll,
            )?))
        }
        (None, Some(id), Some(keep_alive_ms)) => Pager::Pit { id, keep_alive_ms, total: None, search_after: None },
        _ => Pager::Scroll { id: None },
    };
    let mut destinations = BTreeSet::new();
    let result = run_batches(node, &r, search_req, &mut status, shared, &mut pager, &mut destinations);
    // finishHim: the scroll is cleared (the point in time closed) whatever
    // the outcome
    let mut last_pit = None;
    match pager {
        Pager::Scroll { id: Some(id) } => {
            let body = serde_json::json!({ "scroll_id": [id] }).to_string();
            let _ = node.clear_scroll(&search_req.item(BTreeMap::new(), body.into_bytes()));
        }
        Pager::Pit { id, .. } if owns_pit => {
            let body = serde_json::json!({ "id": id }).to_string();
            let _ = node.close_point_in_time(&search_req.item(BTreeMap::new(), body.into_bytes()));
        }
        Pager::Pit { id, .. } => last_pit = Some(id),
        Pager::Remote(source) => source.release(),
        Pager::Scroll { id: None } => {}
    }
    let finish = result?;
    status.requests_per_second = shared.throttle.requests_per_second();
    // refreshAndFinish: the indices written to, unless cancelled
    if r.refresh && status.canceled.is_none() && !destinations.is_empty() {
        for name in &destinations {
            if let Some(Resolved::Managed(svc)) = node.resolve(name) {
                svc.refresh()?;
            }
        }
    }
    Ok(Worker { took: started.elapsed(), status, finish, pit: last_pit })
}

/// BulkByPaginatedSearchParallelizationHelper.sendSubRequests and
/// LeaderBulkByPaginatedSearchTaskState: a worker per slice (run one
/// after the other on this node), a reindex's over one point in time they
/// share, closed when the last is done; the responses merged as
/// BulkByPaginatedSearchResponse(toMerge) merges them, or the first
/// slice's failure with the others' suppressed.
fn execute_sliced(
    node: &Node,
    r: Request,
    search_req: &RestRequest,
    leader: &LeaderStatus,
    task: Option<Arc<crate::tasks::Task>>,
) -> Result<Outcome, EsException> {
    let total = r.slices;
    let mut pit = match r.pit_keep_alive_ms {
        Some(keep_alive_ms) => Some(open_pit(node, search_req, &r, keep_alive_ms)?),
        None => None,
    };
    let mut workers: Vec<Worker> = Vec::new();
    let mut failure: Option<EsException> = None;
    for slice in 0..total {
        let mut worker_request = r.for_slice(slice, total);
        // the slice starts at its share of the leader's rate
        let shared = {
            let mut state = leader.lock();
            worker_request.requests_per_second = state.slice_requests_per_second;
            let status = Status { requests_per_second: worker_request.requests_per_second, slice_id: Some(slice), ..Status::default() };
            let shared = Arc::new(SharedStatus::new(None, status));
            state.running = Some((slice as usize, shared.clone()));
            shared
        };
        let result = run_worker(node, worker_request, search_req, &shared, pit.clone(), false, None);
        let outcome = match result {
            Ok(worker) => {
                if worker.pit.is_some() {
                    pit = worker.pit.clone();
                }
                let status = worker.status.clone();
                workers.push(worker);
                Ok(status)
            }
            Err(e) => {
                let fields = crate::rest::exception_fields(&e, false);
                match &mut failure {
                    None => failure = Some(e),
                    Some(first) => first.suppressed.push(e),
                }
                Err(fields)
            }
        };
        let mut state = leader.lock();
        state.slices[slice as usize] = Some(outcome);
        state.running = None;
    }
    // Reindexer.wrapListenerWithClosePit: the leader closes the shared
    // point in time
    if let Some(id) = pit {
        let body = serde_json::json!({ "id": id }).to_string();
        let _ = node.close_point_in_time(&search_req.item(BTreeMap::new(), body.into_bytes()));
    }
    if let Some(e) = failure {
        return Err(e);
    }
    let mut took = Duration::ZERO;
    let mut finish = Finish { bulk_failures: Vec::new(), search_failures: Vec::new(), failure_status: 0, timed_out: false };
    let mut statuses = Vec::new();
    for worker in workers {
        took = took.max(Duration::from_millis(worker.took.as_millis() as u64));
        finish.bulk_failures.extend(worker.finish.bulk_failures);
        finish.search_failures.extend(worker.finish.search_failures);
        finish.failure_status = finish.failure_status.max(worker.finish.failure_status);
        finish.timed_out |= worker.finish.timed_out;
        statuses.push(Some(Ok(worker.status)));
    }
    let canceled = task.as_ref().and_then(|t| t.reason_cancelled()).map(str::to_string);
    let status = merged_status(statuses, canceled, leader.lock().requests_per_second);
    Ok(Outcome { took, status, finish })
}

/// TransportOpenPointInTimeAction over the source indices (their indices
/// options, no partial results, the query as index filter): the id.
fn open_pit(node: &Node, search_req: &RestRequest, r: &Request, keep_alive_ms: i64) -> Result<String, EsException> {
    let mut params = BTreeMap::new();
    params.insert("index".to_string(), r.index.clone().unwrap_or_default());
    params.insert("keep_alive".to_string(), format!("{keep_alive_ms}ms"));
    params.insert("allow_partial_search_results".to_string(), "false".to_string());
    // a source `_slice` opens the point in time over its shards
    if let Some(slice) = es_data::slice::to_search_slice(r.search.routing.as_deref(), r.search.routing_from_slice) {
        params.insert("_slice".to_string(), slice);
    }
    let body = match &r.index_filter {
        Some(query) => serde_json::json!({ "index_filter": query }).to_string().into_bytes(),
        None => Vec::new(),
    };
    let response = node.open_point_in_time(&search_req.item(params, body))?;
    let opened: Value = serde_json::from_str(&response.body)
        .map_err(|e| EsException::internal(format!("an unreadable open point in time response: {e}")))?;
    opened["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| EsException::internal("an open point in time response without an id"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_renders_like_elasticsearch() {
        let status = Status { total: 3, deleted: 2, batches: 1, version_conflicts: 1, requests_per_second: f32::INFINITY, ..Status::default() };
        let finish = Finish { bulk_failures: Vec::new(), search_failures: Vec::new(), failure_status: 0, timed_out: false };
        assert_eq!(
            render(5, &status, &finish, false, false, false),
            r#"{"took":5,"timed_out":false,"total":3,"deleted":2,"batches":1,"version_conflicts":1,"noops":0,"retries":{"bulk":0,"search":0},"throttled_millis":0,"requests_per_second":-1.0,"throttled_until_millis":0,"failures":[]}"#
        );
    }

    #[test]
    fn slices_split_the_request_and_merge_their_statuses() {
        let mut r = Request::new(Kind::DeleteByQuery, Some("i".into()));
        r.slices = 3;
        r.max_docs = 10;
        r.requests_per_second = 6.0;
        r.search.body = br#"{"query":{"match_all":{}}}"#.to_vec();
        let shares: Vec<i32> = (0..3).map(|s| r.for_slice(s, 3).max_docs).collect();
        assert_eq!(shares, vec![4, 3, 3]);
        let second = r.for_slice(1, 3);
        assert_eq!((second.slices, second.slice_id, second.has_slice, second.requests_per_second), (1, Some(1), true, 2.0));
        let body: Value = serde_json::from_slice(&second.search.body).expect("json");
        assert_eq!(body["slice"], serde_json::json!({ "id": 1, "max": 3 }));
        assert_eq!(body["query"], serde_json::json!({ "match_all": {} }));
        let slice = |id, deleted| Status { deleted, total: deleted, batches: 1, slice_id: Some(id), requests_per_second: f32::INFINITY, ..Status::default() };
        let merged = merged_status(vec![Some(Ok(slice(0, 2))), Some(Ok(slice(1, 1)))], None, f32::INFINITY);
        let finish = Finish { bulk_failures: Vec::new(), search_failures: Vec::new(), failure_status: 0, timed_out: false };
        assert_eq!(
            render(1, &merged, &finish, false, false, false),
            concat!(
                r#"{"took":1,"timed_out":false,"total":3,"deleted":3,"batches":2,"version_conflicts":0,"noops":0,"retries":{"bulk":0,"search":0},"#,
                r#""throttled_millis":0,"requests_per_second":-1.0,"throttled_until_millis":0,"slices":["#,
                r#"{"slice_id":0,"total":2,"deleted":2,"batches":1,"version_conflicts":0,"noops":0,"retries":{"bulk":0,"search":0},"throttled_millis":0,"requests_per_second":-1.0,"throttled_until_millis":0},"#,
                r#"{"slice_id":1,"total":1,"deleted":1,"batches":1,"version_conflicts":0,"noops":0,"retries":{"bulk":0,"search":0},"throttled_millis":0,"requests_per_second":-1.0,"throttled_until_millis":0}"#,
                r#"],"failures":[]}"#
            )
        );
    }

    #[test]
    fn reindex_writes_follow_the_destination() {
        use es_index::version_type::VersionType;
        let hit = Hit {
            index: "src".into(),
            id: "1".into(),
            routing: Some("r".into()),
            seq_no: 4,
            primary_term: 1,
            version: 7,
            sort: None,
            source: None,
        };
        let dest = |routing: Option<&str>, version_type| Dest {
            index: "dst".into(),
            routing: routing.map(str::to_string),
            create: false,
            pipeline: None,
            version_type,
            require_alias: false,
            drop_id: false,
            routing_from_slice: false,
            slice_enabled: false,
        };
        let item = reindex_item(&dest(None, VersionType::Internal), false, &hit, b"{}".to_vec());
        assert_eq!((item.index.as_str(), item.id.as_deref(), item.routing.as_deref()), ("dst", Some("1"), Some("r")));
        assert_eq!(item.version, es_index::version_type::MATCH_ANY);
        assert_eq!(item.if_seq_no, es_codec::translog_ops::UNASSIGNED_SEQ_NO);
        assert_eq!(reindex_item(&dest(Some("keep"), VersionType::Internal), false, &hit, Vec::new()).routing.as_deref(), Some("r"));
        assert_eq!(reindex_item(&dest(Some("discard"), VersionType::Internal), false, &hit, Vec::new()).routing, None);
        assert_eq!(reindex_item(&dest(Some("=x"), VersionType::Internal), false, &hit, Vec::new()).routing.as_deref(), Some("x"));
        let external = reindex_item(&dest(None, VersionType::External), false, &hit, Vec::new());
        assert_eq!((external.version, external.version_type), (7, VersionType::External));
        // Reindexer.copyRouting with slices
        let sliced = |d: Dest, source_slice_mode| {
            let i = reindex_item(&d, source_slice_mode, &hit, Vec::new());
            (i.routing, i.routing_from_slice)
        };
        let to_slice = Dest { routing_from_slice: true, slice_enabled: true, ..dest(Some("s"), VersionType::Internal) };
        assert_eq!(sliced(to_slice, true), (Some("s".into()), true));
        let slice_enabled = Dest { slice_enabled: true, ..dest(None, VersionType::Internal) };
        assert_eq!(sliced(slice_enabled, true), (Some("r".into()), true));
        assert_eq!(sliced(dest(None, VersionType::Internal), true), (None, false));
        assert_eq!(sliced(dest(Some("keep"), VersionType::Internal), true), (Some("r".into()), false));
    }
}
