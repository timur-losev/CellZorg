// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/RestRequest.java
//     (param consumption, paramAsBoolean/Long/Time, requiredContent, path,
//     request/requestWithoutParameters, BadParameterException)
//   server/src/main/java/org/elasticsearch/http/AbstractHttpServerTransport.java
//     (handleIncomingRequest, requestWithoutFailedHeader)
//   server/src/main/java/org/elasticsearch/rest/RestUtils.java (decodeQueryString, decodeComponent,
//     consumeDeprecatedLocalParameter)
//   server/src/main/java/org/elasticsearch/rest/RequestParams.java (last value wins)
//   server/src/main/java/org/elasticsearch/rest/BaseRestHandler.java
//     (unconsumed parameters, unrecognized(), body-not-consumed check)
//   server/src/main/java/org/elasticsearch/rest/AbstractRestChannel.java (format, filter_path, pretty,
//     human, newBuilder's response type)
//   server/src/main/java/org/elasticsearch/rest/RestController.java (error_trace, no handler found)
//   server/src/main/java/org/elasticsearch/ElasticsearchException.java
//     (generateFailureXContent, generateThrowableXContent, innerToXContent)
//   server/src/main/java/org/elasticsearch/action/bulk/IndexDocFailureStoreStatus.java
//     (ExceptionWithFailureStoreStatus: toXContent, guessRootCauses)
//   libs/core/src/main/java/org/elasticsearch/core/Booleans.java, Strings.java (truncateForError)
//
// A request as REST handlers see it: decoded path components, query
// parameters whose use is tracked (an unused parameter is an error, as in
// Elasticsearch, never silently ignored), and the error body Elasticsearch
// renders for a failed request.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use core_analysis_lucene::string_distance::levenshtein_similarity;
use es_index::errors::EsException;
use es_index::settings::{java_parses_as_double, parse_time_value, TimeMillis};

use crate::http::{Request, Response};
use crate::json::string;
use crate::media_type::{parse_request_media_types, HeaderFailure, RequestMediaTypes, XContentType};

/// RestUtils.decodeComponent
pub fn decode_component(s: &str, plus_as_space: bool) -> Result<String, EsException> {
    if !s.contains('%') && !(plus_as_space && s.contains('+')) {
        return Ok(s.to_string());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let nibble = |c: u8| (c as char).to_digit(16);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(if plus_as_space { b' ' } else { b'+' }),
            b'%' => {
                if i == b.len() - 1 {
                    return Err(EsException::illegal_argument(format!("unterminated escape sequence at end of string: {s}")));
                }
                i += 1;
                if b[i] == b'%' {
                    out.push(b'%');
                } else {
                    if i == b.len() - 1 {
                        return Err(EsException::illegal_argument(format!("partial escape sequence at end of string: {s}")));
                    }
                    let (hi, lo) = (b[i], b[i + 1]);
                    i += 1;
                    match (nibble(hi), nibble(lo)) {
                        (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
                        _ => {
                            return Err(EsException::illegal_argument(format!(
                                "invalid escape sequence `%{}{}' at index {} of: {s}",
                                hi as char,
                                lo as char,
                                i - 2
                            )))
                        }
                    }
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// RestUtils.decodeQueryString: '&' and ';' separate, a name without '='
/// has an empty value, the last value of a name wins. The names come back
/// in the order they were first put.
fn decode_query_string(q: &str) -> Result<(BTreeMap<String, String>, Vec<String>), EsException> {
    let mut params = BTreeMap::new();
    let mut order = Vec::new();
    for part in q.split(['&', ';']) {
        if part.is_empty() {
            continue;
        }
        let (name, value) = match part.split_once('=') {
            Some(("", _)) => continue,
            Some((n, v)) => (n, v),
            None => (part, ""),
        };
        let name = decode_component(name, true)?;
        if !params.contains_key(&name) {
            order.push(name.clone());
        }
        params.insert(name, decode_component(value, true)?);
    }
    Ok((params, order))
}

/// Strings.truncateForError
pub fn truncate_for_error(s: &str) -> String {
    const MAX: usize = 1024;
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() <= MAX {
        return s.to_string();
    }
    let mut end = MAX;
    if (0xD800..0xDC00).contains(&units[end - 1]) {
        end -= 1;
    }
    format!("{}...", String::from_utf16_lossy(&units[..end]))
}

/// Character.isWhitespace
pub(crate) fn java_is_whitespace(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}' | ' ' | '\u{1680}'
        | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}')
}

/// Booleans.hasText
pub(crate) fn has_text(s: &str) -> bool {
    s.chars().any(|c| !java_is_whitespace(c))
}

/// RestRequest.paramAsBoolean(key, boolean) over a parameter's value: an
/// empty value is true, a blank one the default.
pub fn value_as_bool(value: Option<&str>, default: bool) -> Result<bool, EsException> {
    match value {
        Some("") => Ok(true),
        Some(v) if has_text(v) => parse_boolean(v),
        _ => Ok(default),
    }
}

/// Booleans.parseBoolean(String)
pub fn parse_boolean(value: &str) -> Result<bool, EsException> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(EsException::illegal_argument(format!(
            "Failed to parse value [{}] as only [true] or [false] are allowed.",
            truncate_for_error(value)
        ))),
    }
}

pub struct RestRequest {
    pub method: String,
    /// RestRequest.path(): the decoded path
    pub path: String,
    /// decoded path components
    pub segments: Vec<String>,
    params: BTreeMap<String, String>,
    /// the query parameters' names in the order the request's params map
    /// (a HashMap) first received them, for the HashMap's bucket order
    param_order: Vec<String>,
    consumed: RefCell<BTreeSet<String>>,
    /// the headers, less any whose media type failed to parse
    pub headers: Vec<(String, String)>,
    body: Vec<u8>,
    content_consumed: Cell<bool>,
    /// the Accept and Content-Type media types and the REST API version
    pub media: RequestMediaTypes,
    /// why the request is a bad request (MediaTypeHeaderException), to be
    /// answered before any routing (AbstractHttpServerTransport)
    pub bad_request: Option<EsException>,
    /// the headers failed in a way that escapes the HTTP layer: the
    /// connection is closed without a response
    pub close_connection: bool,
    /// the origin of a request a node service sends itself
    /// (ThreadContext.ACTION_ORIGIN_TRANSIENT_NAME, e.g. "synonyms"): such
    /// a request may reach system indices. HTTP requests have none.
    pub origin: Option<&'static str>,
}

/// AbstractHttpServerTransport.handleIncomingRequest's retries: a header
/// whose media type fails is removed and the request built again, each
/// failure a MediaTypeHeaderException, the first carrying the others as
/// suppressed (ExceptionsHelper.useOrSuppress). None: a failure escaped.
fn parse_headers(headers: &mut Vec<(String, String)>, has_content: bool) -> Option<(RequestMediaTypes, Option<EsException>)> {
    let mut bad: Option<EsException> = None;
    loop {
        match parse_request_media_types(headers, has_content) {
            Ok(media) => return Some((media, bad)),
            Err(HeaderFailure::NumberFormat) => return None,
            Err(HeaderFailure::MediaType(names, cause)) => {
                let e = EsException::java(
                    "media_type_header_exception",
                    format!("Invalid media-type value on headers [{}]", names.join(", ")),
                )
                .with_cause(cause);
                match &mut bad {
                    None => bad = Some(e),
                    Some(first) => first.suppressed.push(e),
                }
                headers.retain(|(k, _)| !names.iter().any(|n| k.eq_ignore_ascii_case(n)));
            }
        }
    }
}

impl RestRequest {
    pub fn from_http(req: Request) -> Result<RestRequest, EsException> {
        let (raw_path, query) = req.raw_uri.split_once('?').unwrap_or((req.raw_uri.as_str(), ""));
        let mut headers = req.headers;
        let has_content = !req.body.is_empty();
        let ((params, param_order), params_failed) = match decode_query_string(query) {
            Ok(decoded) => (decoded, false),
            // RestRequest.requestWithoutParameters builds the request again
            // without parameters, its header parse outside the retries: a
            // header failure there escapes the HTTP layer
            // (RestRequest.BadParameterException wraps the cause, its
            // message the cause's toString)
            Err(e) if parse_request_media_types(&headers, has_content).is_ok() => {
                let reason = format!("java.lang.IllegalArgumentException: {}", e.reason);
                return Err(EsException::java("bad_parameter_exception", reason).with_cause(e));
            }
            Err(_) => ((BTreeMap::new(), Vec::new()), true),
        };
        // a path that does not decode fails in routing (router::route),
        // before any handler can see it
        let decoded = |s: &str| decode_component(s, false).unwrap_or_else(|_| s.to_string());
        let path = decoded(raw_path);
        let segments = raw_path.split('/').filter(|s| !s.is_empty()).map(decoded).collect();
        let parsed = parse_headers(&mut headers, has_content);
        let close_connection = params_failed || parsed.is_none();
        let (media, bad_request) = parsed.unwrap_or_default();
        Ok(RestRequest {
            method: req.method,
            path,
            segments,
            params,
            param_order,
            consumed: RefCell::new(BTreeSet::new()),
            headers,
            body: req.body,
            content_consumed: Cell::new(false),
            media,
            bad_request,
            close_connection,
            origin: None,
        })
    }

    /// One request of a multi-request body (an `_msearch` item) as the
    /// handler of single requests reads it: the parameters the item's
    /// header and the outer request give, and the item's body. It shares
    /// the outer request's method and path; its parameters are its own, so
    /// reading them consumes nothing of the outer request's.
    pub(crate) fn item(&self, params: BTreeMap<String, String>, body: Vec<u8>) -> RestRequest {
        RestRequest {
            method: self.method.clone(),
            path: self.path.clone(),
            segments: self.segments.clone(),
            param_order: params.keys().cloned().collect(),
            params,
            consumed: RefCell::new(BTreeSet::new()),
            headers: Vec::new(),
            body,
            content_consumed: Cell::new(false),
            media: RequestMediaTypes::default(),
            bad_request: None,
            close_connection: false,
            origin: self.origin,
        }
    }

    /// A copy of the request, its parameters, headers and body, for work
    /// that goes on after the response is sent (a task run with
    /// wait_for_completion=false).
    pub(crate) fn detached(&self) -> RestRequest {
        let mut copy = self.item(self.params.clone(), self.body.clone());
        copy.param_order = self.param_order.clone();
        copy.headers = self.headers.clone();
        copy
    }

    /// A request with only a method and a (decoded) path: what the
    /// capabilities API asks the dispatch about, no handler running.
    pub(crate) fn probe(method: &str, path: &str) -> RestRequest {
        let mut req = RestRequest::internal(method, "/", &[], None, "capabilities");
        req.origin = None;
        req.path = path.to_string();
        req.segments = path.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
        req
    }

    /// A request a node service sends itself on behalf of `origin`
    /// (OriginSettingClient): a JSON body, if any, the URI's query
    /// parameters, read as a channel reads them, and the path parameters
    /// the route would bind.
    pub(crate) fn internal(
        method: &str,
        uri: &str,
        path_params: &[(&str, &str)],
        body: Option<String>,
        origin: &'static str,
    ) -> RestRequest {
        let headers = if body.is_some() { vec![("content-type".to_string(), "application/json".to_string())] } else { Vec::new() };
        let mut req = RestRequest::from_http(crate::http::Request {
            method: method.into(),
            raw_uri: uri.into(),
            headers,
            body: body.map(String::into_bytes).unwrap_or_default(),
        })
        .expect("an internal request parses");
        req.read_channel_params().expect("an internal request has valid channel parameters");
        // what the router binds from the path
        for (k, v) in path_params {
            req.set_path_param(k, v);
        }
        req.origin = Some(origin);
        req
    }

    /// AbstractRestChannel.newBuilder: the response's XContent type (the
    /// format parameter, else the Accept header, else the request's
    /// Content-Type, else JSON), whether the format parameter chose it,
    /// and its Content-Type header (the type's media type with the Accept
    /// header's parameters).
    pub fn response_media_type(&self) -> (XContentType, bool, String) {
        let from_format =
            self.params.get("format").filter(|f| has_text(f)).and_then(|f| XContentType::from_format(f));
        let chosen = from_format
            .or_else(|| self.media.accept.as_ref().and_then(XContentType::from_parsed))
            .or(self.media.xcontent_type)
            .unwrap_or(XContentType::Json);
        let mut header = chosen.media_type_without_parameters().to_string();
        for (k, v) in self.media.accept.iter().flat_map(|a| &a.params) {
            header.push_str(&format!(";{k}={v}"));
        }
        (chosen, from_format.is_some(), header)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// A path parameter (the route's {name}), which overrides a query
    /// parameter of the same name.
    pub fn set_path_param(&mut self, name: &str, value: &str) {
        if !self.params.contains_key(name) {
            self.param_order.push(name.to_string());
        }
        self.params.insert(name.to_string(), value.to_string());
    }

    /// RestRequest.param: reading a parameter consumes it.
    /// Every parameter, without consuming any.
    /// The query parameters' names in the order they first came.
    pub fn param_order(&self) -> &[String] {
        &self.param_order
    }

    pub fn params(&self) -> &BTreeMap<String, String> {
        &self.params
    }

    pub fn param(&self, key: &str) -> Option<String> {
        self.consumed.borrow_mut().insert(key.to_string());
        self.params.get(key).cloned()
    }

    /// A parameter's value, without consuming it.
    pub fn peek_param(&self, key: &str) -> Option<String> {
        self.params.get(key).cloned()
    }

    /// RestRequest.hasParam (does not consume).
    pub fn has_param(&self, key: &str) -> bool {
        self.params.contains_key(key)
    }

    /// paramAsBoolean(key, boolean): an empty value means true.
    pub fn param_as_bool(&self, key: &str, default: bool) -> Result<bool, EsException> {
        value_as_bool(self.param(key).as_deref(), default)
    }

    /// RestUtils.consumeDeprecatedLocalParameter: `local` is validated as
    /// a boolean and has no effect; outside REST API version 8 it is a
    /// critical deprecation.
    pub fn consume_deprecated_local_parameter(&self) -> Result<(), EsException> {
        if !self.has_param("local") {
            return Ok(());
        }
        self.param_as_bool("local", false)?;
        if self.media.rest_api_version != Some(8) {
            es_data::header_warning::add_warning(
                "the [?local] query parameter to this API has no effect, is now deprecated, and will be removed in a future version",
            );
        }
        Ok(())
    }

    /// paramAsBoolean(key, Boolean): no empty-means-true rule.
    pub fn param_as_opt_bool(&self, key: &str) -> Result<Option<bool>, EsException> {
        match self.param(key) {
            Some(v) if has_text(&v) => parse_boolean(&v).map(Some),
            _ => Ok(None),
        }
    }

    /// paramAsLong
    pub fn param_as_long(&self, key: &str, default: i64) -> Result<i64, EsException> {
        match self.param(key) {
            None => Ok(default),
            Some(v) => java_parse_long(&v).ok_or_else(|| {
                EsException::illegal_argument(format!("Failed to parse long parameter [{key}] with value [{v}]"))
                    .with_cause(number_format(&v))
            }),
        }
    }

    /// paramAsInt (Integer.parseInt): None when absent.
    pub fn param_as_int(&self, key: &str) -> Result<Option<i32>, EsException> {
        match self.param(key) {
            None => Ok(None),
            Some(v) => java_parse_long(&v).and_then(|n| i32::try_from(n).ok()).map(Some).ok_or_else(|| {
                EsException::illegal_argument(format!("Failed to parse int parameter [{key}] with value [{v}]"))
                    .with_cause(number_format(&v))
            }),
        }
    }

    /// paramAsFloat (Float.parseFloat): None when absent.
    pub fn param_as_float(&self, key: &str) -> Result<Option<f32>, EsException> {
        match self.param(key) {
            None => Ok(None),
            Some(v) => {
                let t = v.trim_matches(|c: char| c <= ' ');
                let parsed = if java_parses_as_double(&t.to_lowercase()) {
                    t.trim_end_matches(['f', 'F', 'd', 'D']).parse::<f32>().ok()
                } else {
                    match t.strip_prefix(['+', '-']).unwrap_or(t) {
                        "NaN" => Some(f32::NAN),
                        "Infinity" => Some(if t.starts_with('-') { f32::NEG_INFINITY } else { f32::INFINITY }),
                        _ => None,
                    }
                };
                parsed.map(Some).ok_or_else(|| {
                    let cause = if t.is_empty() {
                        EsException::java("number_format_exception", "empty String")
                    } else {
                        number_format(&v)
                    };
                    EsException::illegal_argument(format!("Failed to parse float parameter [{key}] with value [{v}]"))
                        .with_cause(cause)
                })
            }
        }
    }

    /// paramAsTime: None when absent.
    pub fn param_as_time(&self, key: &str) -> Result<Option<TimeMillis>, EsException> {
        match self.param(key) {
            None => Ok(None),
            Some(v) => parse_time_value(&v, key).map(Some),
        }
    }

    pub fn has_content(&self) -> bool {
        !self.body.is_empty()
    }

    /// RestRequest.contentLength(): the body's length in bytes
    pub fn content_length(&self) -> i64 {
        self.body.len() as i64
    }

    /// RestRequest.content(): the body, marked consumed.
    pub fn content(&self) -> &[u8] {
        self.content_consumed.set(true);
        &self.body
    }

    /// RestRequest.requiredContent
    pub fn required_content(&self) -> Result<&[u8], EsException> {
        if !self.has_content() {
            return Err(EsException::new("parse_exception", "request body is required", 400));
        }
        Ok(self.content())
    }

    /// AbstractRestChannel and RestController read the response-shaping
    /// parameters before any handler runs. `pretty` and `human` are
    /// rendered; the other non-default values change the response format
    /// in ways this node cannot render yet.
    pub fn read_channel_params(&self) -> Result<(), EsException> {
        // the response type it picks is checked before dispatch
        // (response_media_type)
        self.param("format");
        // `filter_path` is applied to the response as it is sent
        // (crate::filter_path)
        self.param("filter_path");
        self.param_as_bool("pretty", false)?;
        // `human` adds human-readable variants of the fields that have one;
        // a handler with such fields reads it through human()
        self.param_as_bool("human", false)?;
        // RestController.validateErrorTrace consumes error_trace first; it
        // fails only with http.detailed_errors.enabled=false, a setting this
        // node does not offer (detailed errors are always on). A true value
        // makes Elasticsearch add each exception's Java stack trace as
        // `stack_trace`; there is no Java stack here, so the error body is
        // the same as without it (DIVERGENCES D-0012).
        self.param_as_bool("error_trace", false)?;
        Ok(())
    }

    /// The channel's humanReadable flag (validated in read_channel_params).
    pub fn human(&self) -> bool {
        matches!(self.params.get("human").map(String::as_str), Some("" | "true"))
    }

    /// Whether the channel pretty-prints (paramAsBoolean("pretty", false);
    /// a value that does not parse fails in read_channel_params first).
    pub fn pretty_requested(&self) -> bool {
        matches!(self.params.get("pretty").map(String::as_str), Some("" | "true"))
    }

    /// BaseRestHandler.handleRequest after prepareRequest: every query
    /// parameter must have been read, and a body must have been used.
    /// The parameters a request derived from this one read count as read
    /// here (a handler that parses part of its request as another API's).
    pub(crate) fn absorb_consumed(&self, derived: &RestRequest) {
        let read = derived.consumed.borrow();
        self.consumed.borrow_mut().extend(read.iter().filter(|k| derived.params.contains_key(*k)).cloned());
    }

    pub fn finish_prepare(&self) -> Result<(), EsException> {
        let consumed = self.consumed.borrow();
        let unconsumed: BTreeSet<&String> =
            self.params.keys().filter(|k| !consumed.contains(*k) && k.as_str() != "error_trace").collect();
        if !unconsumed.is_empty() {
            let candidates: BTreeSet<&str> = consumed.iter().map(String::as_str).collect();
            return Err(EsException::illegal_argument(unrecognized(&self.path, &unconsumed, &candidates)));
        }
        if self.has_content() && !self.content_consumed.get() {
            return Err(EsException::illegal_argument(format!(
                "request [{} {}] does not support having a body",
                self.method, self.path
            )));
        }
        Ok(())
    }
}

/// The candidates more similar than 0.5 to an unknown name (Lucene
/// LevenshteinDistance), most similar first, then by name.
pub fn suggestions<'c>(unknown: &str, candidates: impl Iterator<Item = &'c str>) -> Vec<(f32, &'c str)> {
    let mut scored: Vec<(f32, &str)> =
        candidates.map(|c| (levenshtein_similarity(unknown, c), c)).filter(|(d, _)| *d > 0.5).collect();
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.encode_utf16().cmp(b.1.encode_utf16()))
    });
    scored
}

/// BaseRestHandler.unrecognized for parameters.
fn unrecognized(path: &str, invalids: &BTreeSet<&String>, candidates: &BTreeSet<&str>) -> String {
    unrecognized_names(path, invalids, candidates, "parameter")
}

/// BaseRestHandler.unrecognized: `detail` names what was not recognized
/// (a parameter, a metric).
pub fn unrecognized_names(path: &str, invalids: &BTreeSet<&String>, candidates: &BTreeSet<&str>, detail: &str) -> String {
    let mut message = format!(
        "request [{path}] contains unrecognized {detail}{}: ",
        if invalids.len() > 1 { "s" } else { "" }
    );
    let parts: Vec<String> = invalids
        .iter()
        .map(|invalid| {
            let scored = suggestions(invalid, candidates.iter().copied());
            let mut s = format!("[{invalid}]");
            if !scored.is_empty() {
                s.push_str(" -> did you mean ");
                if scored.len() > 1 {
                    s.push_str("any of ");
                }
                let names: Vec<&str> = scored.iter().map(|(_, c)| *c).collect();
                s.push_str(&format!("[{}]", names.join(", ")));
                s.push('?');
            }
            s
        })
        .collect();
    message.push_str(&parts.join(", "));
    message
}

/// Long.parseLong over ASCII digits.
pub fn java_parse_long(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

pub fn number_format(s: &str) -> EsException {
    EsException::java("number_format_exception", format!("For input string: \"{s}\""))
}

// ------------------------------------------------------------ rendering

/// ElasticsearchException.innerToXContent fields: type, reason, the
/// metadata, the cause unless skipped, then the suppressed exceptions
/// (rendered with the same params: a root cause's suppressed exceptions
/// skip their causes too).
pub fn exception_fields(e: &EsException, skip_cause: bool) -> String {
    let mut s = exception_head(e, skip_cause);
    if !e.suppressed.is_empty() || e.failure_store_cause.is_some() {
        let all: Vec<String> = e
            .suppressed
            .iter()
            .chain(e.failure_store_cause.as_deref())
            .map(|x| format!("{{{}}}", exception_fields(x, skip_cause)))
            .collect();
        s.push_str(&format!(r#","suppressed":[{}]"#, all.join(",")));
    }
    // ExceptionWithFailureStoreStatus.toXContent: the cause, then the status
    if let Some(status) = e.failure_store {
        s.push_str(&format!(r#","failure_store":"{status}""#));
    }
    s
}

/// exception_fields without the suppressed exceptions.
fn exception_head(e: &EsException, skip_cause: bool) -> String {
    let reason = if e.null_reason { "null".to_string() } else { string(&e.reason) };
    let mut s = format!(r#""type":{},"reason":{}"#, string(&e.error_type), reason);
    // ElasticsearchException.headerToXContent
    for (k, v) in &e.metadata {
        match v.as_slice() {
            [] => {}
            [one] => s.push_str(&format!(",{}:{}", string(k), string(one))),
            many => s.push_str(&format!(
                ",{}:[{}]",
                string(k),
                many.iter().map(|x| string(x)).collect::<Vec<_>>().join(",")
            )),
        }
    }
    if let Some(own) = &e.own_xcontent {
        s.push(',');
        s.push_str(own);
    }
    // ParsingException.metadataToXContent
    if let Some((line, col)) = e.parse_location {
        s.push_str(&format!(r#","line":{line},"col":{col}"#));
    }
    if !skip_cause {
        if let Some(c) = &e.caused_by {
            s.push_str(&format!(r#","caused_by":{{{}}}"#, exception_fields(c, false)));
        }
    }
    s
}

/// The body of a failed request (ElasticsearchException.generateFailureXContent
/// plus the status RestResponse adds). A root cause that is a plain Java
/// exception is rendered through the ElasticsearchException that
/// guessRootCauses wraps it in, which suppresses nothing.
pub fn error_response(e: &EsException) -> Response {
    Response::error_json(e.status, format!(r#"{{{},"status":{}}}"#, failure_xcontent(e), e.status))
}

/// ElasticsearchException.generateFailureXContent(detailed): the `error`
/// field, root causes first.
pub fn failure_xcontent(e: &EsException) -> String {
    if e.no_root_cause {
        return format!(r#""error":{{"root_cause":[],{}}}"#, exception_fields(e, false));
    }
    // SearchPhaseExecutionException.guessRootCauses: each grouped shard
    // failure's root causes
    if !e.root_causes.is_empty() {
        let roots: Vec<String> = e
            .root_causes
            .iter()
            .map(|r| {
                let r = r.root_cause();
                format!("{{{}}}", if r.is_elasticsearch { exception_fields(r, true) } else { exception_head(r, true) })
            })
            .collect();
        return format!(r#""error":{{"root_cause":[{}],{}}}"#, roots.join(","), exception_fields(e, false));
    }
    // ExceptionWithFailureStoreStatus.guessRootCauses: the root causes of
    // an ElasticsearchException cause, which carry no status; otherwise
    // the wrapper itself (the cause, then the status)
    if let Some(status) = e.failure_store.filter(|_| !e.is_elasticsearch) {
        return format!(
            r#""error":{{"root_cause":[{{{},"failure_store":"{status}"}}],{}}}"#,
            exception_head(e, true),
            exception_fields(e, false)
        );
    }
    let unwrapped;
    let root = match e.root_cause() {
        r if r.failure_store.is_some() || r.failure_store_cause.is_some() => {
            unwrapped = EsException { failure_store: None, failure_store_cause: None, ..r.clone() };
            &unwrapped
        }
        r => r,
    };
    let root_json = if root.is_elasticsearch { exception_fields(root, true) } else { exception_head(root, true) };
    format!(r#""error":{{"root_cause":[{{{}}}],{}}}"#, root_json, exception_fields(e, false))
}

/// RestController.handleBadRequest
pub fn no_handler(path_and_query: &str, method: &str) -> Response {
    Response::error_json(
        400,
        format!(r#"{{"error":{}}}"#, string(&format!("no handler found for uri [{path_and_query}] and method [{method}]"))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(uri: &str) -> RestRequest {
        RestRequest::from_http(Request { method: "PUT".into(), raw_uri: uri.into(), headers: vec![], body: vec![] }).unwrap()
    }

    #[test]
    fn unconsumed_parameters_are_errors_with_suggestions() {
        let r = req("/wt1/_doc/11?bogus=1&refres=true");
        r.read_channel_params().unwrap();
        for p in ["index", "id", "refresh", "routing", "timeout"] {
            let _ = r.param(p);
        }
        let e = r.finish_prepare().unwrap_err();
        assert_eq!(
            e.reason,
            "request [/wt1/_doc/11] contains unrecognized parameters: [bogus], [refres] -> did you mean [refresh]?"
        );
    }

    #[test]
    fn params_decode_like_elasticsearch() {
        let r = req("/a%2Cb/_doc/x+y?q=a+b&flag;v=1&v=2");
        assert_eq!(r.segments, ["a,b", "_doc", "x+y"]);
        assert_eq!(r.param("q").as_deref(), Some("a b"));
        assert_eq!(r.param_as_bool("flag", false).unwrap(), true);
        assert_eq!(r.param("v").as_deref(), Some("2"));
        let r = req("/x?refresh=yes&n=1x");
        assert_eq!(
            r.param_as_bool("refresh", false).unwrap_err().reason,
            "Failed to parse value [yes] as only [true] or [false] are allowed."
        );
        let e = r.param_as_long("n", 0).unwrap_err();
        assert_eq!(e.reason, "Failed to parse long parameter [n] with value [1x]");
    }

    #[test]
    fn errors_render_like_elasticsearch() {
        let e = EsException::new("mapper_parsing_exception", "Failed to parse mapping: x", 400)
            .with_cause(EsException::new("mapper_parsing_exception", "x", 400));
        assert_eq!(
            error_response(&e).body,
            r#"{"error":{"root_cause":[{"type":"mapper_parsing_exception","reason":"x"}],"type":"mapper_parsing_exception","reason":"Failed to parse mapping: x","caused_by":{"type":"mapper_parsing_exception","reason":"x"}},"status":400}"#
        );
        let e = EsException::illegal_argument("bad").with_cause(number_format("x"));
        assert_eq!(
            error_response(&e).body,
            r#"{"error":{"root_cause":[{"type":"illegal_argument_exception","reason":"bad"}],"type":"illegal_argument_exception","reason":"bad","caused_by":{"type":"number_format_exception","reason":"For input string: \"x\""}},"status":400}"#
        );
    }
}
