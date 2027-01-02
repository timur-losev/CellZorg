// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/search/RestMultiSearchAction.java
//     (prepareRequest, parseRequest, parseMultiLineRequest, RESPONSE_PARAMS)
//   server/src/main/java/org/elasticsearch/action/search/MultiSearchRequest.java
//     (readMultiLineFormat, findNextMarker, maxConcurrentSearchRequests, validate)
//   server/src/main/java/org/elasticsearch/action/search/MultiSearchResponse.java (toXContentChunked)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (nodeStringValue, nodeStringArrayValue, nodeBooleanValue)
//   server/src/main/java/org/elasticsearch/action/search/TransportMultiSearchAction.java
//     (doExecuteSearch, accountFailureItemOrAbort, MultiSearchBreakerAccounting)
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/RestMultiSearchTemplateAction.java
//     (parseRequest)
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MultiSearchTemplateRequest.java
//     (validate)
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/TransportMultiSearchTemplateAction.java
//     (doExecute: each item rendered, a render failure the item's)
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MultiSearchTemplateResponse.java
//     (Item.toXContentChunked)
//
// Multi-search: newline-delimited pairs of a header (the item's indices,
// search type, routing and indices options) and a search body. Every item
// is parsed and checked before any runs: a header or body that fails to
// parse, or a request that fails validation, fails the whole request;
// what fails while an item runs (an index that does not exist, a shard
// failure) is that item's response. The items run one after another;
// max_concurrent_searches only bounds how many may run at once, which a
// sequential run honours whatever its value. Each item's response (or
// failure) stays reserved on the request circuit breaker until the whole
// response is sent; an item the breaker refuses aborts the multi-search,
// which fails with that refusal (crate::msearch_breaker).

use std::collections::BTreeMap;
use std::time::Instant;

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::admin::body_parse_error;
use crate::msearch_breaker::{estimate_actual_bytes, estimate_failure_bytes, MSEARCH_FAILURE_BREAKER_LABEL, MSEARCH_RESPONSE_BREAKER_LABEL};
use crate::http::Response;
use crate::indices_options::{node_boolean_value, split_string_by_comma, IndicesOptions};
use crate::action::Node;
use crate::rest::{failure_xcontent, parse_boolean, RestRequest};
use crate::search_params::{
    content_or_source_param, max_concurrent_shard_requests, read_search_params, search_routing_or_slice, SearchParams,
    DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS, DEFAULT_PRE_FILTER_SHARD_SIZE,
};

/// One item, parsed: what its search runs with.
struct Item {
    /// the index expressions (comma-joined, as the search reads them)
    index: Option<String>,
    request: RestRequest,
    params: SearchParams,
    /// a multi-search template's item: its template request
    template: Option<crate::search_template::TemplateRequest>,
}

/// MultiSearchRequest.ROUTING_AND_SLICE_COMBINATION_ERROR
const ROUTING_AND_SLICE_COMBINATION_ERROR: &str = "[routing] and [_slice] cannot be combined in the same _msearch request";

/// The parameters an item's header can set, over the outer request's.
#[derive(Clone, Default)]
struct Header {
    indices: Option<Vec<String>>,
    search_type: Option<String>,
    routing: Option<String>,
    /// SearchRequest.isRoutingFromSlice: the routing is the `_slice`
    routing_from_slice: bool,
    preference: Option<String>,
    request_cache: Option<bool>,
    allow_partial_search_results: Option<bool>,
}

/// Object.toString of a value XContentParser.map() reads: a string as
/// itself, numbers as Integer/Long/Double print, lists and maps as the
/// JDK prints them. None for null.
fn java_string(n: &JNode) -> Option<String> {
    Some(match &n.val {
        JVal::Null => return None,
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => s.clone(),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(v) => v.to_string(),
            // BigInteger.toString
            Err(_) => raw.clone(),
        },
        JVal::Num { raw, .. } => es_data::java_fmt::java_double(raw.parse::<f64>().unwrap_or(f64::NAN)),
        JVal::Arr(items) => {
            let parts: Vec<String> = items.iter().map(|i| java_string(i).unwrap_or_else(|| "null".into())).collect();
            format!("[{}]", parts.join(", "))
        }
        JVal::Obj(fields) => {
            let parts: Vec<String> =
                fields.iter().map(|(k, v)| format!("{k}={}", java_string(v).unwrap_or_else(|| "null".into()))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    })
}

/// XContentMapValues.nodeStringArrayValue: a list's elements, else the
/// value's text split at commas.
fn node_string_array(n: &JNode) -> Result<Vec<String>, EsException> {
    match &n.val {
        JVal::Null => Err(EsException::new("parse_exception", "Expected a list of strings but got null", 400)),
        JVal::Arr(items) => Ok(items.iter().map(|i| java_string(i).unwrap_or_else(|| "null".into())).collect()),
        _ => Ok(split_string_by_comma(&java_string(n).unwrap_or_default())),
    }
}

/// XContentMapValues.nodeBooleanValue(node, name); a null fails on its
/// toString.
fn node_boolean(n: &JNode, name: &str) -> Result<bool, EsException> {
    match java_string(n) {
        Some(text) => node_boolean_value(&text, name),
        None => Err(null_to_string()),
    }
}

/// The NullPointerException of `node.toString()` on a null header value.
fn null_to_string() -> EsException {
    EsException {
        status: 500,
        ..EsException::java("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"node\" is null")
    }
}

/// x_content_parse_exception "Unexpected token after end of object" at a
/// byte offset of a line.
fn unexpected_token_after(line: &[u8], offset: usize) -> EsException {
    let before = &line[..offset];
    let line_no = 1 + before.iter().filter(|&&b| b == b'\n').count();
    let line_start = before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let reason = format!("[{line_no}:{}] Unexpected token after end of object", offset - line_start + 1);
    EsException::java("x_content_parse_exception", reason)
}

/// The offset of a token past the first value of `bytes`, if any (the
/// next token XContentParser.nextToken would read).
fn trailing_token(bytes: &[u8], end: usize) -> Result<Option<usize>, EsException> {
    let next = es_data::json::skip_insignificant(bytes, end).map_err(body_parse_error)?;
    Ok((next < bytes.len()).then_some(next))
}

/// The header line, read as XContentParser.map() reads it: an object's
/// fields; any other value yields none (an array stops at its first
/// token, which then follows the "object").
fn header_fields(line: &[u8]) -> Result<Vec<(String, JNode)>, EsException> {
    // no token at all: an empty map
    if es_data::json::skip_insignificant(line, 0).map_err(body_parse_error)? == line.len() {
        return Ok(Vec::new());
    }
    let (root, end) = es_data::json::parse_prefix(line).map_err(body_parse_error)?;
    let (fields, next) = match root.val {
        JVal::Obj(fields) => (fields, trailing_token(line, end)?),
        JVal::Arr(items) => {
            // the token after the array's start
            let (l, c) = items.first().map_or(root.end, |i| (i.line, i.column));
            return Err(EsException::java(
                "x_content_parse_exception",
                format!("[{l}:{c}] Unexpected token after end of object"),
            ));
        }
        _ => (Vec::new(), trailing_token(line, end)?),
    };
    if let Some(next) = next {
        return Err(unexpected_token_after(line, next));
    }
    Ok(fields)
}

/// MultiSearchRequest.findNextMarker: the next newline at or after
/// `from`; None at the end of the data, which must end with one.
fn find_next_marker(data: &[u8], from: usize) -> Result<Option<usize>, EsException> {
    match data[from.min(data.len())..].iter().position(|&b| b == b'\n') {
        Some(i) => Ok(Some(from + i)),
        None if from != data.len() => {
            Err(EsException::illegal_argument("The msearch request must be terminated by a newline [\n]"))
        }
        None => Ok(None),
    }
}

impl Node {
    /// RestMultiSearchAction, then TransportMultiSearchAction.
    pub(crate) fn msearch(&self, req: &RestRequest) -> Result<Response, EsException> {
        self.multi_search(req, false)
    }

    /// RestMultiSearchTemplateAction: each item's body a search template
    /// request (TransportMultiSearchTemplateAction renders each, then runs
    /// the searches; an item whose template fails is that item's failure)
    pub(crate) fn msearch_template(&self, req: &RestRequest) -> Result<Response, EsException> {
        self.multi_search(req, true)
    }

    fn multi_search(&self, req: &RestRequest, template: bool) -> Result<Response, EsException> {
        let started = Instant::now();
        // parseRequest (a template's reads neither the URL's indices
        // options nor its shard request settings)
        let options = if template {
            IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED
        } else {
            IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED)?
        };
        if req.has_param("max_concurrent_searches") {
            // MultiSearchRequest.maxConcurrentSearchRequests
            if req.param_as_int("max_concurrent_searches")?.unwrap_or(0) < 1 {
                return Err(EsException::illegal_argument("maxConcurrentSearchRequests must be positive"));
            }
        }
        let pre_filter_shard_size = if !template && req.has_param("pre_filter_shard_size") {
            Some(req.param_as_int("pre_filter_shard_size")?.unwrap_or(DEFAULT_PRE_FILTER_SHARD_SIZE))
        } else {
            None
        };
        let max_shard_requests = if !template && req.has_param("max_concurrent_shard_requests") {
            Some(req.param_as_int("max_concurrent_shard_requests")?.unwrap_or(i32::MIN))
        } else {
            None
        };
        // parseMultiLineRequest
        let indices = req.param("index").map(|i| split_string_by_comma(&i));
        let search_type = req.param("search_type");
        // SearchParamsParser.parseCcsMinimizeRoundtrips: how remote
        // clusters are queried; a local-only search is the same either way
        req.param_as_bool("ccs_minimize_roundtrips", true)?;
        // SliceIndexing.parseParamRoutingOrSliceWithProvenance
        let (routing, routing_from_slice) = search_routing_or_slice(req)?;
        if !req.has_content() && !req.has_param("source") {
            return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
        }
        let data = content_or_source_param(req)?;
        // the response parameters, which every item renders with
        let total_hits_as_int = req.param("rest_total_hits_as_int");
        let typed_keys = req.param("typed_keys");
        let outer = Header { indices, search_type, routing, routing_from_slice, ..Header::default() };
        let top_level_has_routing = !outer.routing_from_slice && outer.routing.is_some();

        let mut items: Vec<Item> = Vec::new();
        // each item's SearchRequest.validate errors, gathered
        let mut validation: Vec<String> = Vec::new();
        let mut from = 0;
        loop {
            let Some(next) = find_next_marker(&data, from)? else { break };
            let mut header = outer.clone();
            // SearchRequest.searchType(String) on the outer value
            if let Some(t) = &header.search_type {
                search_type_of(t)?;
            }
            let mut wildcards: Option<Vec<String>> = None;
            let (mut ignore_unavailable, mut allow_no_indices, mut ignore_throttled) = (None, None, None);
            let (mut routing_provided, mut slice_provided) = (false, false);
            if next > from {
                for (key, value) in header_fields(&data[from..next])? {
                    match key.as_str() {
                        "index" | "indices" => header.indices = Some(node_string_array(&value)?),
                        "search_type" | "searchType" => {
                            header.search_type = java_string(&value);
                            if let Some(t) = &header.search_type {
                                search_type_of(t)?;
                            }
                        }
                        "ccs_minimize_roundtrips" | "ccsMinimizeRoundtrips" => {
                            // nodeBooleanValue(value): Booleans.parseBoolean
                            if !matches!(value.val, JVal::Bool(_)) {
                                parse_boolean(&java_string(&value).ok_or_else(null_to_string)?)?;
                            }
                        }
                        "request_cache" | "requestCache" => header.request_cache = Some(node_boolean(&value, &key)?),
                        "preference" => header.preference = java_string(&value),
                        "routing" => {
                            if slice_provided || outer.routing_from_slice {
                                return Err(EsException::illegal_argument(ROUTING_AND_SLICE_COMBINATION_ERROR));
                            }
                            header.routing = java_string(&value);
                            routing_provided = true;
                        }
                        // parseSearchRoutingOrSlice
                        "_slice" => {
                            if routing_provided || top_level_has_routing {
                                return Err(EsException::illegal_argument(ROUTING_AND_SLICE_COMBINATION_ERROR));
                            }
                            if !es_data::feature_flags::slice_indexing() {
                                return Err(EsException::illegal_argument("request does not support [_slice]"));
                            }
                            let slice = java_string(&value).unwrap_or_default();
                            header.routing = es_data::slice::parse_search_slice(&slice).map_err(EsException::illegal_argument)?;
                            header.routing_from_slice = true;
                            slice_provided = true;
                        }
                        "allow_partial_search_results" => {
                            // nodeBooleanValue(value, null): the name prints as null
                            header.allow_partial_search_results = Some(node_boolean(&value, "null")?);
                        }
                        "expand_wildcards" | "expandWildcards" => {
                            wildcards = if matches!(value.val, JVal::Null) { None } else { Some(node_string_array(&value)?) };
                        }
                        "ignore_unavailable" | "ignoreUnavailable" => ignore_unavailable = java_string(&value),
                        "allow_no_indices" | "allowNoIndices" => allow_no_indices = java_string(&value),
                        "ignore_throttled" | "ignoreThrottled" => ignore_throttled = java_string(&value),
                        _ => {
                            return Err(EsException::illegal_argument(format!(
                                "key [{key}] is not supported in the metadata section"
                            )))
                        }
                    }
                }
            }
            let item_options = IndicesOptions::from_parameters(
                wildcards.as_deref(),
                ignore_unavailable.as_deref(),
                allow_no_indices.as_deref(),
                ignore_throttled.as_deref(),
                options,
            )?;
            from = next + 1;
            // the body
            let Some(next) = find_next_marker(&data, from)? else { break };
            let line = &data[from..next];
            if line.is_empty() {
                // SearchSourceBuilder.parseXContent over no token
                return Err(EsException::parsing(1, 0, "Expected [START_OBJECT] but found [null]"));
            }
            // the search source is parsed first, then the parser must be
            // at its end
            let (mut body, trailing) = match es_data::json::parse_prefix(line) {
                Ok((_, end)) => match trailing_token(line, end)? {
                    Some(at) => (line[..end].to_vec(), Some(at)),
                    None => (line.to_vec(), None),
                },
                Err(_) => (line.to_vec(), None),
            };
            // a template's body is its SearchTemplateRequest; its search
            // request has no source until the template renders
            let template_request = if template {
                let root = es_data::json::parse_prefix(&body).map_err(body_parse_error)?.0;
                let r = crate::search_template::parse_template(&root)?;
                if r.project_routing.is_some() {
                    return Err(EsException::illegal_argument("Unknown key for a VALUE_STRING in [project_routing]"));
                }
                if r.script.is_none() {
                    return Err(EsException::illegal_argument("Malformed search template"));
                }
                body = Vec::new();
                Some(r)
            } else {
                None
            };
            let mut params = BTreeMap::new();
            if let Some(t) = &header.search_type {
                params.insert("search_type".to_string(), t.clone());
            }
            match header.routing_from_slice {
                true => {
                    let slice = header.routing.clone().unwrap_or_else(|| es_data::slice::SLICE_ALL.to_string());
                    params.insert(es_data::slice::FIELD_NAME.to_string(), slice);
                }
                false => {
                    if let Some(r) = &header.routing {
                        params.insert("routing".to_string(), r.clone());
                    }
                }
            }
            if let Some(p) = &header.preference {
                params.insert("preference".to_string(), p.clone());
            }
            if let Some(c) = header.request_cache {
                params.insert("request_cache".to_string(), c.to_string());
            }
            if let Some(a) = header.allow_partial_search_results {
                params.insert("allow_partial_search_results".to_string(), a.to_string());
            }
            if let Some(v) = &total_hits_as_int {
                params.insert("rest_total_hits_as_int".to_string(), v.clone());
            }
            if let Some(v) = &typed_keys {
                params.insert("typed_keys".to_string(), v.clone());
            }
            // validateSearchRequest consumes it from the outer request
            if let Some(v) = req.param("include_named_queries_score") {
                params.insert("include_named_queries_score".to_string(), v);
            }
            let request = req.item(params, body);
            let mut item_params = read_search_params(&request)?;
            item_params.indices_options = Some(item_options);
            // RestMultiSearchAction renders its items without
            // RestSearchAction.serializationParams
            item_params.seq_no_render = Some(false);
            // RestSearchAction.checkSearchType reads the outer request's
            item_params.search_type_param = outer.search_type.is_some();
            // parseSearchSource and validateSearchRequest, then the parser's end
            let index = header.indices.as_ref().map(|i| i.join(","));
            let errors = crate::search::rest_checks(&item_params, index.as_deref())?;
            if let Some(at) = trailing {
                return Err(unexpected_token_after(line, at));
            }
            item_params.pre_filter_shard_size = None;
            // SearchTemplateRequest.validate: its own errors, then its
            // search request's
            if let Some(r) = &template_request {
                validation.extend(crate::search_template::validation_errors(r));
            }
            validation.extend(errors);
            items.push(Item { index, request, params: item_params, template: template_request });
            from = next + 1;
        }
        // parseRequest: the outer shard settings, over each request's
        if let Some(n) = pre_filter_shard_size {
            if n < 1 {
                return Err(EsException::illegal_argument("preFilterShardSize must be >= 1"));
            }
        }
        if let Some(n) = max_shard_requests {
            max_concurrent_shard_requests(if n == i32::MIN { DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS } else { n })?;
        }
        // the outer request's parameters are all read
        req.finish_prepare()?;
        // MultiSearchRequest.validate
        let mut errors: Vec<String> = Vec::new();
        if items.is_empty() {
            errors.push("no requests added".to_string());
        }
        errors.extend(validation);
        if !errors.is_empty() {
            return Err(EsException::validation(&errors));
        }
        let mut out = String::from("[");
        // MultiSearchBreakerAccounting: the bytes reserved for the
        // buffered items, released once the response is built
        let accounting = Reserved(std::cell::Cell::new(0));
        let breakers = es_index::breaker::service();
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let mut params = item.params;
            params.pre_filter_shard_size = pre_filter_shard_size;
            let run = match &item.template {
                Some(r) => self.run_search_template(&item.request, item.index, params, r, Instant::now()),
                None => self.run_search_or_count(&item.request, true, item.index, params, Instant::now()),
            };
            let (bytes, label) = match run {
                Ok(response) => {
                    // the search response's fields, then its status
                    let body = response.body.trim();
                    let inner = body.strip_prefix('{').and_then(|b| b.strip_suffix('}')).unwrap_or(body);
                    out.push_str(&format!(r#"{{{inner},"status":{}}}"#, response.status));
                    (estimate_actual_bytes(body), MSEARCH_RESPONSE_BREAKER_LABEL)
                }
                Err(e) => {
                    out.push_str(&format!(r#"{{{},"status":{}}}"#, failure_xcontent(&e), e.status));
                    (estimate_failure_bytes(&e), MSEARCH_FAILURE_BREAKER_LABEL)
                }
            };
            // a refusal aborts the multi-search: the items after it are
            // cancelled, and the whole request fails with it
            breakers.add_estimate_bytes_and_maybe_break(es_index::breaker::REQUEST, bytes, label)?;
            accounting.0.set(accounting.0.get() + bytes);
        }
        out.push(']');
        let took = started.elapsed().as_millis();
        Ok(Response::json(200, format!(r#"{{"took":{took},"responses":{out}}}"#)))
    }
}

/// SearchType.fromString's check.
/// The bytes a multi-search holds on the request breaker, given back when
/// it ends (MultiSearchBreakerAccounting.releaseAll).
struct Reserved(std::cell::Cell<i64>);

impl Drop for Reserved {
    fn drop(&mut self) {
        es_index::breaker::service().add_without_breaking(es_index::breaker::REQUEST, -self.0.get());
    }
}

fn search_type_of(t: &str) -> Result<(), EsException> {
    if t != "dfs_query_then_fetch" && t != "query_then_fetch" {
        return Err(EsException::illegal_argument(format!("No search type for [{t}]")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_need_a_final_newline() {
        let data = b"{}\n{}\n";
        assert_eq!(find_next_marker(data, 0).unwrap(), Some(2));
        assert_eq!(find_next_marker(data, 3).unwrap(), Some(5));
        assert_eq!(find_next_marker(data, 6).unwrap(), None);
        let e = find_next_marker(b"{}\n{}", 3).unwrap_err();
        assert_eq!(e.reason, "The msearch request must be terminated by a newline [\n]");
    }

    #[test]
    fn headers_read_as_a_map() {
        assert!(header_fields(b"  ").unwrap().is_empty());
        assert!(header_fields(b"\"a\"").unwrap().is_empty());
        assert_eq!(header_fields(br#"{"index":"a"}"#).unwrap().len(), 1);
        assert_eq!(header_fields(b"{} {}").unwrap_err().reason, "[1:4] Unexpected token after end of object");
        assert_eq!(header_fields(b"[]").unwrap_err().reason, "[1:2] Unexpected token after end of object");
        assert_eq!(header_fields(b"[1]").unwrap_err().reason, "[1:2] Unexpected token after end of object");
    }

    #[test]
    fn header_values_print_as_java_objects() {
        let text = |s: &str| java_string(&es_data::json::parse(s.as_bytes()).unwrap());
        assert_eq!(text("1").as_deref(), Some("1"));
        assert_eq!(text("1.5e3").as_deref(), Some("1500.0"));
        assert_eq!(text("true").as_deref(), Some("true"));
        assert_eq!(text(r#"["a",1]"#).as_deref(), Some("[a, 1]"));
        assert_eq!(text("null"), None);
        let arr = es_data::json::parse(br#"["a,b","c"]"#).unwrap();
        assert_eq!(node_string_array(&arr).unwrap(), ["a,b", "c"]);
        let s = es_data::json::parse(br#""a,b""#).unwrap();
        assert_eq!(node_string_array(&s).unwrap(), ["a", "b"]);
        let e = node_boolean(&es_data::json::parse(b"null").unwrap(), "request_cache").unwrap_err();
        assert_eq!(e.error_type, "null_pointer_exception");
    }
}
