// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   RestDeleteByQueryAction.java, RestUpdateByQueryAction.java,
//   AbstractBulkByQueryRestHandler.java,
//   AbstractBaseReindexRestHandler.java (setCommonOptions, parseSlices,
//     parseRequestsPerSecond, setMaxDocsValidateIdentical),
//   AbstractAsyncBulkByPaginatedSearchAction.java (prepareSearchRequest,
//     onPaginatedSearchResponse, prepareBulkRequest, onBulkResponse,
//     recordFailure, notifyDone, refreshAndFinish, finishHim),
//   AsyncDeleteByQueryAction.java, TransportDeleteByQueryAction.java,
//   TransportUpdateByQueryAction.java (AsyncIndexBySearchAction),
//   BulkByPaginatedSearchParallelizationHelper.java (countSlicesBasedOnShards),
//   ClientScrollablePaginatedHitSource.java, ScrollablePaginatedHitSource.java,
//   BulkIndexByPaginatedSearchResponseContentListener.java (getStatus)
// and under server/src/main/java/org/elasticsearch/index/reindex/:
//   AbstractBulkByPaginatedSearchRequest.java (defaults, validate, setters),
//   DeleteByQueryRequest.java, UpdateByQueryRequest.java,
//   AbstractBulkIndexByPaginatedSearchRequest.java,
//   BulkByPaginatedSearchResponse.java (toXContent),
//   BulkByPaginatedSearchTask.java (Status.innerXContent),
//   WorkerBulkByPaginatedSearchTaskState.java (throttleWaitTime),
//   PaginatedSearchFailure.java; action/bulk/BulkItemResponse.java (Failure)
//
// `POST /{index}/_delete_by_query` and `POST /{index}/_update_by_query`:
// the documents a search matches, deleted or indexed again from their
// source, batch by batch. The search is this node's own (a scroll over the
// request's search, sorted by `_doc` unless it sorts, with each hit's
// sequence number and primary term), each batch a bulk of writes that
// only succeed while the document is the one the search saw.
//
// JVM artifacts: the listener chain, the generic thread pool hops and the
// circuit breaker reservations of a batch's hits exist to run the action
// asynchronously without holding hits on the heap; here one thread runs
// the batches in turn, and the throttle delay is a sleep.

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
use crate::search_params::{body_root, content_or_source_param, read_search_params, SearchParams};
use crate::source_filter::FetchSourceContext;

/// AbstractBulkByPaginatedSearchRequest.DEFAULT_SCROLL_TIMEOUT (5m)
const DEFAULT_SCROLL_TIMEOUT_MS: i64 = 5 * 60 * 1000;
/// AbstractBulkByPaginatedSearchRequest.DEFAULT_PAGINATED_SEARCH_BATCH_SIZE
const DEFAULT_BATCH_SIZE: i32 = 1000;
const MAX_DOCS_ALL_MATCHES: i32 = -1;
/// AbstractBulkByPaginatedSearchRequest.AUTO_SLICES ("auto")
const AUTO_SLICES: i32 = 0;
const DEFAULT_SLICES: i32 = 1;
/// BulkByPaginatedSearchParallelizationHelper.AUTO_SLICE_CEILING
const AUTO_SLICE_CEILING: usize = 20;
/// WorkerBulkByPaginatedSearchTaskState.MAX_THROTTLE_WAIT_TIME (1h)
const MAX_THROTTLE_WAIT: Duration = Duration::from_secs(3600);

/// The request parameters RestDeleteByQueryAction reads itself, or that
/// the search it builds does not read: they are not handed to the search.
const NOT_SEARCH_PARAMS: [&str; 5] = ["typed_keys", "min_compatible_shard_node", "timeout", "source", "source_content_type"];

/// The action: delete-by-query or update-by-query.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    DeleteByQuery,
    UpdateByQuery,
}

impl Kind {
    /// the request's toString prefix
    fn name(self) -> &'static str {
        match self {
            Kind::DeleteByQuery => "delete-by-query",
            Kind::UpdateByQuery => "update-by-query",
        }
    }
}

/// DeleteByQueryRequest / UpdateByQueryRequest: the search and the
/// options of the bulk writes.
struct Request {
    kind: Kind,
    index: Option<String>,
    /// UpdateByQueryRequest: the script and the pipeline of the writes
    script: Option<crate::script::Script>,
    pipeline: Option<String>,
    search: SearchParams,
    /// the body the search parses: the request's, without the fields the
    /// handler consumed
    body_has_query: bool,
    max_docs: i32,
    abort_on_version_conflict: bool,
    refresh: bool,
    timeout_ms: i64,
    timeout: String,
    wait_for_active_shards: Option<i32>,
    requests_per_second: f32,
    slices: i32,
    /// the search's batch size (its source's size)
    batch_size: i32,
    /// the source's from, stored_fields and slice were given
    has_from: bool,
    has_stored_fields: bool,
    has_slice: bool,
}

impl Request {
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

    /// AbstractBaseReindexRestHandler.setMaxDocsValidateIdentical
    fn set_max_docs_validate_identical(&mut self, max_docs: i32) -> Result<(), EsException> {
        if self.max_docs != MAX_DOCS_ALL_MATCHES && self.max_docs != max_docs {
            return Err(EsException::illegal_argument(format!(
                "[max_docs] set to two different values [{}] and [{max_docs}]",
                self.max_docs
            )));
        }
        self.set_max_docs(max_docs)
    }

    /// AbstractBulkByPaginatedSearchRequest.setConflicts
    fn set_conflicts(&mut self, conflicts: &str) -> Result<(), EsException> {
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
fn class_cast(v: &JVal, target: &str) -> EsException {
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
fn write_as_java_map(v: &JVal, out: &mut String) {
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
fn parse_slices(req: &RestRequest) -> Result<Option<i32>, EsException> {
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
    let slices: i32 = text.parse().map_err(|_| bad())?;
    if slices < 1 {
        return Err(bad());
    }
    Ok(Some(slices))
}

/// AbstractBaseReindexRestHandler.parseRequestsPerSecond: None when absent;
/// -1 is no throttle.
fn parse_requests_per_second(req: &RestRequest) -> Result<Option<f32>, EsException> {
    if req.param("requests_per_second").is_none() {
        return Ok(None);
    }
    let error = || EsException::illegal_argument("[requests_per_second] must be a float greater than 0. Use -1 to disable throttling.");
    let rps = req.param_as_float("requests_per_second").map_err(|_| error())?.unwrap_or(f32::INFINITY);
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
fn body_sort_and_size(body: &[u8]) -> Result<(bool, Option<i32>), EsException> {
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
fn body_has(body: &[u8], key: &str) -> Result<bool, EsException> {
    Ok(match body_root(body)?.map(|n| n.val) {
        Some(JVal::Obj(entries)) => entries.iter().any(|(k, v)| k == key && v.val != JVal::Null),
        _ => false,
    })
}

/// RestDeleteByQueryAction / RestUpdateByQueryAction.buildRequest and
/// AbstractBaseReindexRestHandler.setCommonOptions: the request, with its
/// parameters all read (`search` the request the search runs as).
fn build_request(req: &RestRequest, kind: Kind) -> Result<(Request, RestRequest), EsException> {
    let mut r = Request {
        kind,
        index: req.param("index"),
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
    };
    // the body's conflicts, max_docs and (update-by-query) script
    let consumers: &[&str] = match kind {
        Kind::DeleteByQuery => &["conflicts", "max_docs"],
        Kind::UpdateByQuery => &["conflicts", "script", "max_docs"],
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
    // the search timeout comes from `timeout` (read above)
    p.not_yet.retain(|n| *n != "timeout");
    r.has_from = p.from.is_some() || body_has(&body, "from")?;
    r.has_stored_fields = p.stored_fields.is_some();
    r.has_slice = body_has(&body, "slice")?;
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
    throttled: Duration,
    requests_per_second: f32,
    canceled: Option<String>,
}

impl Status {
    /// getSuccessfullyProcessed: created + updated + deleted
    fn successfully_processed(&self) -> i64 {
        self.created + self.updated + self.deleted
    }

    /// perfectlyThrottledBatchTime and throttleWaitTime
    fn throttle_wait_time(&self, last_batch_size: usize) -> Duration {
        if self.requests_per_second == f32::INFINITY {
            return Duration::ZERO;
        }
        let seconds = last_batch_size as f32 / self.requests_per_second;
        Duration::from_nanos((1_000_000_000f32 * seconds) as u64).min(MAX_THROTTLE_WAIT)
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
    b.field_i64("noops", 0);
    b.start_object(Some("retries"));
    b.field_i64("bulk", 0);
    b.field_i64("search", 0);
    b.end_object();
    b.human_readable_time_nanos("throttled_millis", "throttled", s.throttled.as_nanos().min(i64::MAX as u128) as i64);
    // WorkerBulkByPaginatedSearchTaskState.handleCancel rethrottles a
    // cancelled task to no throttle
    let rps = if s.requests_per_second == f32::INFINITY || canceled.is_some() { -1.0 } else { s.requests_per_second };
    b.field_f32("requests_per_second", rps);
    if let Some(reason) = canceled {
        b.field_str("canceled", reason);
    }
    b.human_readable_time_nanos(
        "throttled_until_millis",
        "throttled_until",
        throttled_until.as_nanos().min(i64::MAX as u128) as i64,
    );
}

/// The worker's status as the tasks API reads it while the task runs
/// (BulkByPaginatedSearchTask.getStatus), with when its throttle delay
/// ends.
struct SharedStatus {
    task: Option<Arc<crate::tasks::Task>>,
    current: Mutex<(Status, Option<Instant>)>,
}

impl SharedStatus {
    fn publish(&self, status: &Status, throttled_until: Option<Instant>) {
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = (status.clone(), throttled_until);
    }
}

impl crate::tasks::TaskStatus for SharedStatus {
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        let (status, until) = self.current.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let throttled_until = until.map(|t| t.saturating_duration_since(Instant::now())).unwrap_or(Duration::ZERO);
        let canceled = self.task.as_ref().and_then(|t| t.reason_cancelled());
        status_fields(b, &status, canceled, throttled_until, true, true);
    }
}

/// A hit of a search response.
struct Hit {
    index: String,
    id: String,
    routing: Option<String>,
    seq_no: i64,
    primary_term: i64,
    /// the hit's _source as the response holds it (None without one)
    source: Option<String>,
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
struct Page {
    hits: Vec<Hit>,
    total: i64,
    failures: Vec<String>,
    failure_status: u16,
    timed_out: bool,
    scroll_id: Option<String>,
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
            routing: h["_routing"].as_str().map(str::to_string),
            seq_no: h["_seq_no"].as_i64().unwrap_or(es_codec::translog_ops::UNASSIGNED_SEQ_NO),
            primary_term: h["_primary_term"].as_i64().unwrap_or(0),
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
    Ok(Page {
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

/// Sleeps the throttle delay (DelayedPrepareBulkRequest); a
/// cancellation ends it early.
fn throttle(status: &mut Status, shared: &SharedStatus, delay: Duration) {
    if delay.is_zero() {
        return;
    }
    let start = Instant::now();
    shared.publish(status, Some(start + delay));
    while start.elapsed() < delay && cancelled().is_none() {
        std::thread::sleep((delay - start.elapsed()).min(Duration::from_millis(50)));
    }
    status.throttled += delay;
    shared.publish(status, None);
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
    scroll_id: &mut Option<String>,
    destinations: &mut BTreeSet<String>,
) -> Result<Finish, EsException> {
    let done = |bulk_failures: Vec<String>, failure_status: u16| Finish {
        bulk_failures,
        search_failures: Vec::new(),
        failure_status,
        timed_out: false,
    };
    let scroll_ms = r.search.scroll;
    let mut response = node.run_search_or_count(search_req, true, r.index.clone(), r.search.clone(), Instant::now())?;
    let mut last_batch_size = 0usize;
    loop {
        let page = read_page(&response)?;
        if page.scroll_id.is_some() {
            *scroll_id = page.scroll_id.clone();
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
        shared.publish(status, None);
        let mut remaining: &[Hit] = &page.hits;
        // the batches of this response
        let mut response_batch_size = 0usize;
        loop {
            // delayPrepareBulkRequest, then prepareBulkRequest
            throttle(status, shared, status.throttle_wait_time(last_batch_size));
            if let Some(reason) = cancelled() {
                status.canceled = Some(reason);
                return Ok(done(Vec::new(), 0));
            }
            if remaining.is_empty() {
                return Ok(done(Vec::new(), 0));
            }
            status.batches += 1;
            shared.publish(status, None);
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
                let mut item = WriteItem::new(hit.index.clone());
                item.id = Some(hit.id.clone());
                match r.kind {
                    Kind::DeleteByQuery => item.delete = true,
                    Kind::UpdateByQuery => {
                        let Some(source) = &hit.source else {
                            return Err(EsException::illegal_argument(format!(
                                "[{}][{}] didn't store _source",
                                hit.index, hit.id
                            )));
                        };
                        item.source = source.clone().into_bytes();
                        item.pipeline = r.pipeline.clone();
                    }
                }
                item.routing = hit.routing.clone();
                item.if_seq_no = hit.seq_no;
                item.if_primary_term = hit.primary_term;
                items.push(item);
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
                shared.publish(status, None);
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
                if scroll_id.is_none() {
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
        // the next page, the scroll kept alive through the throttle delay
        let Some(id) = scroll_id.clone() else {
            return Ok(done(Vec::new(), 0));
        };
        let extra = status.throttle_wait_time(response_batch_size).as_millis() as i64;
        let keep_alive = scroll_ms.unwrap_or(DEFAULT_SCROLL_TIMEOUT_MS) + extra;
        let body = serde_json::json!({ "scroll_id": id, "scroll": format!("{keep_alive}ms") }).to_string();
        response = node.search_scroll(&search_req.item(BTreeMap::new(), body.into_bytes()))?;
    }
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
fn render(kind: Kind, took_ms: u128, status: &Status, finish: &Finish, human: bool) -> String {
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_i64("took", took_ms.min(i64::MAX as u128) as i64);
    b.field_bool("timed_out", finish.timed_out);
    status_fields(&mut b, status, status.canceled.as_deref(), Duration::ZERO, kind == Kind::UpdateByQuery, false);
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
    let least = least.unwrap_or(1);
    if r.search.routing.is_some() && least > 1 {
        // the search shards a routing selects
        return Err(EsException::not_supported("[slices=auto] with [routing] over indices of several shards is not supported yet"));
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
    let api = match kind {
        Kind::DeleteByQuery => "_delete_by_query",
        Kind::UpdateByQuery => "_update_by_query",
    };
    let (mut r, search_req) = build_request(req, kind)?;
    let wait_for_completion = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    r.validate()?;
    if !wait_for_completion {
        return Err(EsException::not_supported(format!(
            "[wait_for_completion=false] on [{api}] is not supported yet: task results are not stored"
        )));
    }
    if let Some(script) = &r.script {
        // UpdateByQueryScriptApplier: the update_by_query script context
        return Err(EsException::not_supported(format!(
            "a script on [{api}] (running {}) is not supported yet",
            script.describe()
        )));
    }
    // BulkByPaginatedSearchParallelizationHelper.initTaskState
    if r.slices == AUTO_SLICES {
        r.slices = auto_slices(node, &r)?;
    }
    if r.slices > 1 {
        return Err(EsException::not_supported(format!(
            "[slices] above 1 on [{api}] is not supported yet, but was [{}]",
            r.slices
        )));
    }
    // prepareSearchRequest: no scroll when the first batch holds every
    // document to delete
    if !r.has_slice && r.max_docs != MAX_DOCS_ALL_MATCHES && r.max_docs <= r.batch_size && r.abort_on_version_conflict {
        r.search.scroll = None;
    }
    let started = Instant::now();
    let mut status = Status { requests_per_second: r.requests_per_second, ..Status::default() };
    // the task's description (DeleteByQueryRequest.toString) and status
    let task = crate::tasks::current();
    let shared = Arc::new(SharedStatus { task: task.clone(), current: Mutex::new((status.clone(), None)) });
    if let Some(task) = &task {
        let indices = crate::indices_options::split_string_by_comma(r.index.as_deref().unwrap_or(""));
        task.set_description(if indices.is_empty() {
            format!("{} [all indices]", kind.name())
        } else {
            format!("{} [{}]", kind.name(), indices.join(", "))
        });
        task.set_status(shared.clone());
    }
    let mut scroll_id = None;
    let mut destinations = BTreeSet::new();
    let result = run_batches(node, &r, &search_req, &mut status, &shared, &mut scroll_id, &mut destinations);
    // finishHim: the scroll is cleared whatever the outcome
    if let Some(id) = scroll_id {
        let body = serde_json::json!({ "scroll_id": [id] }).to_string();
        let _ = node.clear_scroll(&search_req.item(BTreeMap::new(), body.into_bytes()));
    }
    let finish = result?;
    // refreshAndFinish: the indices written to, unless cancelled
    if r.refresh && status.canceled.is_none() && !destinations.is_empty() {
        for name in &destinations {
            if let Some(Resolved::Managed(svc)) = node.resolve(name) {
                svc.refresh()?;
            }
        }
    }
    // BulkIndexByPaginatedSearchResponseContentListener.getStatus: the
    // highest failure status, 408 for a timeout
    let mut http_status = if finish.timed_out { 408 } else { 200 };
    http_status = http_status.max(finish.failure_status);
    Ok(Response::json(http_status, render(kind, started.elapsed().as_millis(), &status, &finish, req.human())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_renders_like_elasticsearch() {
        let status = Status { total: 3, deleted: 2, batches: 1, version_conflicts: 1, requests_per_second: f32::INFINITY, ..Status::default() };
        let finish = Finish { bulk_failures: Vec::new(), search_failures: Vec::new(), failure_status: 0, timed_out: false };
        assert_eq!(
            render(Kind::DeleteByQuery, 5, &status, &finish, false),
            r#"{"took":5,"timed_out":false,"total":3,"deleted":2,"batches":1,"version_conflicts":1,"noops":0,"retries":{"bulk":0,"search":0},"throttled_millis":0,"requests_per_second":-1.0,"throttled_until_millis":0,"failures":[]}"#
        );
    }

    #[test]
    fn throttle_waits_a_batch_over_the_rate() {
        let status = Status { requests_per_second: 2.0, ..Status::default() };
        assert_eq!(status.throttle_wait_time(3), Duration::from_millis(1500));
        assert_eq!(status.throttle_wait_time(0), Duration::ZERO);
        let unthrottled = Status { requests_per_second: f32::INFINITY, ..Status::default() };
        assert_eq!(unthrottled.throttle_wait_time(1000), Duration::ZERO);
    }
}
