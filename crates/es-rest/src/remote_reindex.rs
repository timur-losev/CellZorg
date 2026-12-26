// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   remote/RemoteRequestBuilders.java (initialSearch, openPit, closePit,
//     pitSearch, scroll, clearScroll, addIndices, sortToUri),
//   remote/RemoteResponseParsers.java (HIT_PARSER, HITS_PARSER,
//     SEARCH_FAILURE_PARSER, SHARDS_PARSER, RESPONSE_PARSER,
//     ThrowableBuilder, OPEN_PIT_PARSER, MAIN_ACTION_PARSER),
//   remote/RemoteReindexingUtils.java (lookupRemoteVersion, openPit,
//     closePit, lookupRemoteVersionWithRetries, execute,
//     wrapExceptionToPreserveStatus, bodyMessage),
//   remote/RemoteScrollablePaginatedHitSource.java,
//   remote/RemotePitPaginatedHitSource.java,
//   Reindexer.java (buildRestClient, lookupRemoteVersionAndExecute,
//     openRemotePitAndExecute, closeRemotePitAndRestClient),
//   ReindexValidator.java (checkAllowedRemote, buildAllowedRemotes),
//   TransportReindexAction.java (REMOTE_CLUSTER_WHITELIST,
//     REMOTE_CLUSTER_BLOCKLIST),
//   AbstractAsyncBulkByPaginatedSearchAction.java (REMOTE_SHARD_DOC_SUPPORTED)
// and under server/src/main/java/org/elasticsearch/:
//   index/reindex/RemoteInfo.java (toString, queryForRemote,
//     DEFAULT_SOCKET_TIMEOUT, DEFAULT_CONNECT_TIMEOUT),
//   index/reindex/RetryListener.java, common/BackoffPolicy.java
//     (exponentialBackoff), index/reindex/PaginatedSearchFailure.java,
//   Version.java (fromString, fromStringSlow), rest/RestStatus.java (the
//     codes fromCode knows),
//   search/sort/{FieldSortBuilder,ScoreSortBuilder}.java (toXContent),
//   search/fetch/subphase/FetchSourceContext.java (toXContent)
//
// A reindex whose source is `remote` reads the documents over HTTP from
// another cluster: `GET /` for its version (retried on 429), then for 7.10
// and later a point in time (`POST /{indices}/_pit`) read with search_after
// and closed when done (`DELETE /_pit`), else a scroll (`POST
// /{indices}/_search?scroll=...`, `POST /_search/scroll`, cleared with
// `DELETE /_search/scroll`). Each search is retried on a 429 with an
// exponential backoff and counted as a search retry. A response the remote
// fails becomes a status_exception carrying the remote's body, with the
// response_exception the low-level client raised as its cause; a failure
// to connect is the connect_exception it is.
//
// JVM artifact: the asynchronous RestClient with its IO reactor thread and
// the breaker-aware response consumers (the response is read whole before
// it is parsed) -- replaced by blocking requests on the worker's thread
// (http_client.rs). Not served: an https remote (no TLS in this node: an
// explicit refusal), responses in another content type than JSON.

use std::sync::Arc;
use std::time::Duration;

use core_codec_lucene::java_hash::{hash_map_copy_order, hash_map_order};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::rollover::TimeValue;

use crate::bulk_by_query::{Hit, Page};
use crate::http_client::{HttpError, HttpResponse};
use crate::json::string;
use crate::sort::{FieldSort, MissingParam, Mode, Order, SortSpec};
use crate::source_filter::FetchSourceContext;

/// TransportReindexAction.REMOTE_CLUSTER_WHITELIST's key
pub(crate) const WHITELIST_KEY: &str = "reindex.remote.whitelist";
/// TransportReindexAction.REMOTE_CLUSTER_BLOCKLIST's key
pub(crate) const BLOCKLIST_KEY: &str = "reindex.remote.blocklist";

/// Settings.getAsList over a comma separated value: split on commas
/// (trailing empty parts dropped, as String.split drops them), each part
/// trimmed.
pub(crate) fn parse_list_setting(value: &str) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&str> = value.split(',').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts.into_iter().map(|p| p.trim().to_string()).collect()
}

/// ReindexValidator.checkAllowedRemote over buildAllowedRemotes: `host:port`
/// must match a whitelist pattern (none: nothing is allowed) and no
/// blocklist pattern.
pub(crate) fn check_allowed_remote(whitelist: &[String], blocklist: &[String], host: &str, port: i32) -> Result<(), EsException> {
    let check = format!("{host}:{port}");
    let allowed = !whitelist.is_empty()
        && es_data::glob::simple_match_any(whitelist, &check)
        && !es_data::glob::simple_match_any(blocklist, &check);
    if allowed {
        return Ok(());
    }
    Err(EsException::illegal_argument(if blocklist.is_empty() {
        format!("[{check}] not whitelisted in {WHITELIST_KEY}")
    } else {
        format!("[{check}] either not whitelisted in {WHITELIST_KEY} or blocked in {BLOCKLIST_KEY}")
    }))
}

/// A Version id (major * 1000000 + minor * 10000 + revision * 100 + build).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version(pub(crate) i32);

impl Version {
    const fn of(major: i32, minor: i32, revision: i32) -> Version {
        Version(major * 1_000_000 + minor * 10_000 + revision * 100 + 99)
    }
}

/// Version.CURRENT
const CURRENT: Version = Version::of(9, 6, 0);
const V_7_10_0: Version = Version::of(7, 10, 0);
/// AbstractAsyncBulkByPaginatedSearchAction.REMOTE_SHARD_DOC_SUPPORTED
const V_7_12_0: Version = Version::of(7, 12, 0);
/// REMOTE_ALLOW_PARTIAL_SEARCH_RESULTS_SUPPORTED (on opening a point in time)
const V_8_16_0: Version = Version::of(8, 16, 0);
const V_9_1_0: Version = Version::of(9, 1, 0);
/// the ids RemoteRequestBuilders spells out for old versions
const V_1_0_0: Version = Version(1_000_099);
const V_2_0_0: Version = Version(2_000_099);
const V_2_1_0: Version = Version(2_010_099);
const V_5_0_0: Version = Version(5_000_099);
const V_6_3_0: Version = Version(6_030_099);

/// MAIN_ACTION_PARSER's version: `-SNAPSHOT` and the first pre-release
/// qualifier taken out, then Version.fromString.
fn version_from_string(number: &str) -> Result<Version, String> {
    let mut v = number.replace("-SNAPSHOT", "");
    // replaceFirst("-(alpha\\d+|beta\\d+|rc\\d+)", ""): the leftmost match
    let first = (0..v.len()).find_map(|i| {
        ["-alpha", "-beta", "-rc"].iter().find_map(|p| {
            let rest = v.get(i..)?.strip_prefix(p)?;
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0).then_some((i, i + p.len() + digits))
        })
    });
    if let Some((start, end)) = first {
        v.replace_range(start..end, "");
    }
    if v.is_empty() {
        return Ok(CURRENT);
    }
    let parts: Vec<&str> = v.split(['.', '-']).collect();
    // String.split drops trailing empty strings
    let mut parts = parts;
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    if parts.len() != 3 {
        return Err(format!("the version needs to contain major, minor, and revision, and optionally the build: {v}"));
    }
    let int = |s: &str| s.parse::<i32>().map_err(|_| format!("unable to parse version {v}"));
    let major = int(parts[0])?;
    if parts[1].len() > 2 {
        return Err(format!("illegal minor version format - only one or two digit numbers are supported but found {}", parts[1]));
    }
    if parts[2].len() > 2 {
        return Err(format!("illegal revision version format - only one or two digit numbers are supported but found {}", parts[2]));
    }
    let (minor, revision) = (int(parts[1])?, int(parts[2])?);
    Ok(Version(major.wrapping_mul(1_000_000).wrapping_add(minor * 10_000).wrapping_add(revision * 100).wrapping_add(99)))
}

/// RemoteInfo: where the remote is and how to talk to it.
#[derive(Clone, Debug)]
pub(crate) struct RemoteInfo {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: i32,
    pub(crate) path_prefix: Option<String>,
    /// queryForRemote: the source's query (match_all without one), written
    /// from the map XContentParser.map() read it into
    pub(crate) query: String,
    pub(crate) username: Option<String>,
    pub(crate) password: Option<String>,
    /// the headers (with an api key's Authorization), in HashMap order
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) socket_timeout: TimeValue,
    pub(crate) connect_timeout: TimeValue,
}

impl RemoteInfo {
    /// RemoteInfo.DEFAULT_SOCKET_TIMEOUT and DEFAULT_CONNECT_TIMEOUT: 30s
    pub(crate) fn default_timeout() -> TimeValue {
        TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }
    }

    /// RemoteInfo.toString
    pub(crate) fn description(&self) -> String {
        let mut b = String::new();
        if self.scheme != "http" {
            b.push_str(&format!("scheme={} ", self.scheme));
        }
        b.push_str(&format!("host={} port={}", self.host, self.port));
        if let Some(p) = &self.path_prefix {
            b.push_str(&format!(" pathPrefix={p}"));
        }
        b
    }
}

/// What the remote reads take from the reindex request.
#[derive(Clone, Debug)]
pub(crate) struct RemoteRequest {
    pub(crate) info: RemoteInfo,
    /// the source indices
    pub(crate) indices: Vec<String>,
    /// the search's sorts (none: the default prepareSearchRequest adds)
    pub(crate) sorts: Vec<SortSpec>,
    /// the search's track_total_hits, if it sets one
    pub(crate) track_total_hits: Option<i32>,
    /// the scroll keep alive (the `scroll` parameter, else 5m)
    pub(crate) scroll: TimeValue,
    /// ReindexSettings.pitKeepAlive
    pub(crate) pit_keep_alive: TimeValue,
    /// AbstractBulkByPaginatedSearchRequest's retry backoff: 500ms, 11 times
    pub(crate) retry_backoff_initial_ms: i64,
    pub(crate) max_retries: i32,
}

/// BackoffPolicy.exponentialBackoff(initialDelay, maxNumberOfRetries)
struct Backoff {
    start: i64,
    count: i32,
    consumed: i32,
}

impl Iterator for Backoff {
    type Item = Duration;

    fn next(&mut self) -> Option<Duration> {
        if self.consumed >= self.count {
            return None;
        }
        let result = self.start + 10 * ((0.8f64 * self.consumed as f64).exp() as i32 as i64 - 1);
        self.consumed += 1;
        Some(Duration::from_millis(result.max(0) as u64))
    }
}

/// RestStatus.fromCode: the statuses RestStatus names.
const REST_STATUSES: [u16; 46] = [
    100, 101, 200, 201, 202, 203, 204, 205, 206, 207, 300, 301, 302, 303, 304, 305, 307, 400, 401, 402, 403, 404, 405, 406,
    407, 408, 409, 410, 411, 412, 413, 414, 415, 416, 417, 422, 423, 424, 429, 500, 501, 502, 503, 504, 505, 507,
];

/// A plain Java exception of status 500.
fn java500(error_type: &str, reason: impl Into<String>) -> EsException {
    EsException { status: 500, ..EsException::java(error_type, reason) }
}

/// String.format("%,d"): digits grouped by threes.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// URLEncoder.encode(s, UTF_8) (form encoding, which URLEncodedUtils also
/// applies to query parameters).
fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One request of the low-level client.
struct Request {
    method: &'static str,
    endpoint: String,
    /// addParameter: kept in a HashMap
    params: Vec<(&'static str, String)>,
    /// setJsonEntity
    json: Option<String>,
    /// a plain text entity (pre-2.0 scroll ids)
    text: Option<String>,
}

impl Request {
    fn new(method: &'static str, endpoint: impl Into<String>) -> Request {
        Request { method, endpoint: endpoint.into(), params: Vec::new(), json: None, text: None }
    }

    fn param(&mut self, name: &'static str, value: impl Into<String>) {
        self.params.retain(|(n, _)| *n != name);
        self.params.push((name, value.into()));
    }
}

/// How a request to the remote failed: rejected (429, worth a retry) or
/// otherwise.
enum Failure {
    Rejected(EsException),
    Failed(EsException),
}

impl Failure {
    fn into_exception(self) -> EsException {
        match self {
            Failure::Rejected(e) | Failure::Failed(e) => e,
        }
    }
}

/// Reindexer.buildRestClient: the remote's address, its default headers
/// (and basic credentials), its timeouts and path prefix.
pub(crate) struct Client {
    info: Arc<RemoteInfo>,
}

impl Client {
    pub(crate) fn new(info: Arc<RemoteInfo>) -> Client {
        Client { info }
    }

    /// RestClientBuilder.setPathPrefix: a leading slash, no trailing one;
    /// none for "/" or empty.
    fn path_prefix(&self) -> Option<String> {
        let p = self.info.path_prefix.as_deref().filter(|p| !p.is_empty() && *p != "/")?;
        let mut p = if p.starts_with('/') { p.to_string() } else { format!("/{p}") };
        while p.ends_with('/') {
            p.pop();
        }
        Some(p)
    }

    /// The request line's URI: the path prefix, the endpoint, the
    /// parameters form encoded, in the order of the pre-sized copy the
    /// client makes of the request's parameter map.
    fn uri(&self, request: &Request) -> String {
        let mut uri = match self.path_prefix() {
            Some(prefix) => format!("{prefix}{}", request.endpoint),
            None => request.endpoint.clone(),
        };
        if !request.params.is_empty() {
            let names: Vec<&str> = request.params.iter().map(|(n, _)| *n).collect();
            let source: Vec<usize> = hash_map_order(&names);
            let in_source: Vec<&str> = source.iter().map(|&i| names[i]).collect();
            let query: Vec<String> = hash_map_copy_order(&in_source)
                .into_iter()
                .map(|i| source[i])
                .map(|i| format!("{}={}", form_encode(request.params[i].0), form_encode(&request.params[i].1)))
                .collect();
            uri.push('?');
            uri.push_str(&query.join("&"));
        }
        uri
    }

    /// HttpHost.toURI
    fn host_uri(&self) -> String {
        format!("{}://{}:{}", self.info.scheme, self.info.host, self.info.port)
    }

    /// RestClient.performRequest: the response of a 2xx status; any other
    /// status a ResponseException, wrapped as
    /// wrapExceptionToPreserveStatus wraps it.
    fn perform(&self, request: &Request) -> Result<HttpResponse, Failure> {
        if self.info.scheme != "http" {
            return Err(Failure::Failed(EsException::not_supported(format!(
                "reindex from a remote cluster over [{}] is not supported yet",
                self.info.scheme
            ))));
        }
        let uri = self.uri(request);
        let mut headers: Vec<(String, String)> = self.info.headers.clone();
        if let (Some(user), Some(password)) = (&self.info.username, &self.info.password) {
            let token = crate::fetch_fields::base64_encode(format!("{user}:{password}").as_bytes());
            headers.push(("Authorization".to_string(), format!("Basic {token}")));
        }
        let body = if let Some(json) = &request.json {
            headers.push(("Content-Type".to_string(), "application/json; charset=UTF-8".to_string()));
            Some(json.as_bytes())
        } else if let Some(text) = &request.text {
            headers.push(("Content-Type".to_string(), "text/plain; charset=ISO-8859-1".to_string()));
            Some(text.as_bytes())
        } else {
            None
        };
        let millis = |t: &TimeValue| Duration::from_millis(t.millis().max(0) as u64);
        let port = u16::try_from(self.info.port).unwrap_or(0);
        let response = crate::http_client::send(
            &self.info.host,
            port,
            request.method,
            &uri,
            &headers,
            body,
            millis(&self.info.connect_timeout),
            millis(&self.info.socket_timeout),
        )
        .map_err(|e| {
            Failure::Failed(match e {
                HttpError::Connect(e) => java500(
                    "connect_exception",
                    match e.kind() {
                        // nothing listens there (a connection to port 0 too,
                        // as the JDK reports it)
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::AddrNotAvailable => {
                            "Connection refused".to_string()
                        }
                        std::io::ErrorKind::TimedOut => "Connection timed out".to_string(),
                        _ => e.to_string(),
                    },
                ),
                HttpError::SocketTimeout { timeout_ms, connection } => java500(
                    "socket_timeout_exception",
                    format!("{} milliseconds timeout on connection http-outgoing-{connection} [ACTIVE]", grouped(timeout_ms)),
                ),
                HttpError::Io(message) => java500("i_o_exception", message),
            })
        })?;
        if response.status < 300 {
            return Ok(response);
        }
        // ResponseException's message, then wrapExceptionToPreserveStatus
        let text = response.body.as_ref().map(|b| entity_string(&response, b));
        let mut message = format!(
            "method [{}], host [{}], URI [{uri}], status line [{}]",
            request.method,
            self.host_uri(),
            response.status_line
        );
        if let Some(text) = &text {
            message.push('\n');
            message.push_str(text);
        }
        let cause = java500("response_exception", message);
        let body_message = match &text {
            None => "No error body.".to_string(),
            Some(t) => format!("body={t}"),
        };
        let (status, prefix) = if REST_STATUSES.contains(&response.status) {
            (response.status, String::new())
        } else {
            (500, format!("Couldn't extract status [{}]. ", response.status))
        };
        let e = EsException::new("status_exception", format!("{prefix}{body_message}"), status).with_cause(cause);
        Err(if response.status == 429 { Failure::Rejected(e) } else { Failure::Failed(e) })
    }

    /// RemoteReindexingUtils.execute up to the parser: the response's
    /// content type checked, its body parsed as JSON.
    fn execute(&self, request: &Request) -> Result<JNode, Failure> {
        let response = self.perform(request)?;
        let body = response.body.clone().unwrap_or_default();
        let mime = response.header("content-type").map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase());
        let json = match mime.as_deref() {
            Some("application/json" | "application/x-ndjson" | "application/vnd.elasticsearch+json" | "application/vnd.elasticsearch+x-ndjson") => true,
            Some(
                "application/smile"
                | "application/yaml"
                | "application/cbor"
                | "application/vnd.elasticsearch+smile"
                | "application/vnd.elasticsearch+yaml"
                | "application/vnd.elasticsearch+cbor",
            ) => false,
            _ => {
                return Err(Failure::Failed(EsException::internal(format!(
                    "Response didn't include Content-Type: body={}",
                    entity_string(&response, &body)
                ))))
            }
        };
        if !json {
            return Err(Failure::Failed(EsException::not_supported(format!(
                "a [{}] response from a remote cluster is not supported yet",
                mime.unwrap_or_default()
            ))));
        }
        es_data::json::parse(&body).map_err(|e| Failure::Failed(not_elasticsearch(crate::admin::body_parse_error(e))))
    }
}

/// EntityUtils.toString: the content type's charset, JSON's UTF-8, else
/// ISO-8859-1.
fn entity_string(response: &HttpResponse, body: &[u8]) -> String {
    let content_type = response.header("content-type").unwrap_or_default().to_ascii_lowercase();
    let utf8 = content_type.contains("charset=utf-8") || (content_type.contains("json") && !content_type.contains("charset="));
    if utf8 {
        String::from_utf8_lossy(body).into_owned()
    } else {
        body.iter().map(|&c| c as char).collect()
    }
}

/// The failure a response the parser cannot read becomes.
fn not_elasticsearch(cause: EsException) -> EsException {
    EsException::internal("Error parsing the response, remote is likely not an Elasticsearch instance").with_cause(cause)
}

/// XContentParseException(location, message)
fn xcp(n: &JNode, message: impl std::fmt::Display) -> EsException {
    java500("x_content_parse_exception", format!("[{}:{}] {message}", n.line, n.column))
}

fn member<'a>(n: &'a JNode, key: &str) -> Option<&'a JNode> {
    match &n.val {
        // the last of repeated keys
        JVal::Obj(entries) => entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// The token name XContentParser reports for a value.
fn token_name(v: &JVal) -> &'static str {
    match v {
        JVal::Null => "VALUE_NULL",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        JVal::Num { .. } => "VALUE_NUMBER",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Obj(_) => "START_OBJECT",
    }
}

/// MAIN_ACTION_PARSER: the version of `GET /`.
fn parse_main(root: &JNode) -> Result<Version, EsException> {
    if !matches!(root.val, JVal::Obj(_)) {
        return Err(not_elasticsearch(xcp(root, format!("[/] Expected START_OBJECT but was: {}", token_name(&root.val)))));
    }
    let Some(version) = member(root, "version").filter(|v| v.val != JVal::Null) else {
        return Err(EsException::illegal_argument("Required [version]"));
    };
    let field_failure = |at: &JNode, cause: EsException| not_elasticsearch(xcp(at, "[/] failed to parse field [version]").with_cause(cause));
    if !matches!(version.val, JVal::Obj(_)) {
        return Err(field_failure(version, xcp(version, format!("[version] Expected START_OBJECT but was: {}", token_name(&version.val)))));
    }
    let Some(number) = member(version, "number").filter(|v| v.val != JVal::Null) else {
        return Err(field_failure(version, EsException::illegal_argument("Required [number]")));
    };
    let text = match &number.val {
        JVal::Str(s) => s.clone(),
        JVal::Num { raw, .. } => raw.clone(),
        JVal::Bool(b) => b.to_string(),
        other => {
            return Err(field_failure(
                number,
                xcp(number, format!("[version] number doesn't support values of type: {}", token_name(other))),
            ))
        }
    };
    version_from_string(&text).map_err(|message| {
        field_failure(
            number,
            xcp(number, "[version] failed to parse field [number]").with_cause(
                java500("x_content_parse_exception", "Failed to build [version] after last required field arrived")
                    .with_cause(EsException::illegal_argument(message)),
            ),
        )
    })
}

/// RemoteResponseParsers.ThrowableBuilder: the exception a remote's error
/// object describes.
fn throwable(n: &JNode) -> EsException {
    let text = |k: &str| match member(n, k).map(|v| &v.val) {
        Some(JVal::Str(s)) => Some(s.clone()),
        Some(JVal::Num { raw, .. }) => Some(raw.clone()),
        _ => None,
    };
    let int = |k: &str| match member(n, k).map(|v| &v.val) {
        Some(JVal::Num { raw, is_int: true }) => raw.parse::<usize>().ok(),
        _ => None,
    };
    let Some(error_type) = text("type") else {
        return java500("null_pointer_exception", "[type] is required");
    };
    let Some(reason) = text("reason") else {
        return java500("null_pointer_exception", "[reason] is required");
    };
    let mut e = match error_type.as_str() {
        "es_rejected_execution_exception" => EsException::new("es_rejected_execution_exception", reason, 429),
        "parsing_exception" => match (int("line"), int("col")) {
            (Some(line), Some(col)) => EsException::parsing(line, col, reason),
            _ => EsException::new("parsing_exception", reason, 400),
        },
        _ => java500("runtime_exception", format!("{error_type}: {reason}")),
    };
    if let Some(cause) = member(n, "caused_by").filter(|c| matches!(c.val, JVal::Obj(_))) {
        e = e.with_cause(throwable(cause));
    }
    e
}

/// PaginatedSearchFailure.toXContent of a remote's shard failure (or a
/// catastrophic failure: no index, shard or node).
fn search_failure(index: Option<&str>, shard: Option<i64>, node: Option<&str>, reason: &EsException) -> String {
    let mut fields = Vec::new();
    if let Some(i) = index {
        fields.push(format!(r#""index":{}"#, string(i)));
    }
    if let Some(s) = shard {
        fields.push(format!(r#""shard":{s}"#));
    }
    if let Some(n) = node {
        fields.push(format!(r#""node":{}"#, string(n)));
    }
    fields.push(format!(r#""status":{}"#, reason.status));
    fields.push(format!(r#""reason":{{{}}}"#, crate::rest::exception_fields(reason, false)));
    format!("{{{}}}", fields.join(","))
}

/// What RESPONSE_PARSER reads of a search response, beyond the page.
struct Parsed {
    page: Page,
    scroll_id: Option<String>,
    pit_id: Option<Vec<u8>>,
    /// the last hit's sort values, as JSON (search_after's array)
    last_sort: Option<String>,
}

/// HIT_PARSER over one hit.
fn parse_hit(h: &JNode) -> Result<(Hit, Option<String>), EsException> {
    let text = |k: &str| match member(h, k).map(|v| &v.val) {
        Some(JVal::Str(s)) => Some(s.clone()),
        _ => None,
    };
    let (Some(index), Some(id)) = (text("_index"), text("_id")) else {
        let missing: Vec<&str> = ["_index", "_id"].into_iter().filter(|k| text(k).is_none()).collect();
        return Err(not_elasticsearch(
            xcp(h, "[hits] failed to parse field [hits]").with_cause(EsException::illegal_argument(format!("Required [{}]", missing.join(", ")))),
        ));
    };
    let version = match member(h, "_version").map(|v| &v.val) {
        Some(JVal::Num { raw, .. }) => raw.parse::<i64>().unwrap_or(-1),
        _ => -1,
    };
    let source = member(h, "_source").filter(|s| matches!(s.val, JVal::Obj(_))).map(|s| {
        let mut out = String::new();
        es_data::json::copy_structure(s, &mut out);
        out
    });
    // _routing, or (before 2.0) fields._routing: whichever comes last
    let mut routing = None;
    if let JVal::Obj(entries) = &h.val {
        for (k, v) in entries {
            match (k.as_str(), &v.val) {
                ("_routing", JVal::Str(s)) => routing = Some(s.clone()),
                ("fields", JVal::Obj(fields)) => {
                    let mut fields_routing = None;
                    for (fk, fv) in fields {
                        match fk.as_str() {
                            "_routing" => fields_routing = fv.val_str(),
                            "_ttl" | "_parent" => {}
                            _ => {
                                return Err(not_elasticsearch(
                                    xcp(v, "[hit] failed to parse field [fields]")
                                        .with_cause(xcp(fv, format!("[fields] unknown field [{fk}]"))),
                                ))
                            }
                        }
                    }
                    routing = fields_routing;
                }
                _ => {}
            }
        }
    }
    let sort = match member(h, "sort").map(|s| &s.val) {
        Some(JVal::Arr(values)) if !values.is_empty() => {
            let mut out = String::from("[");
            for (i, v) in values.iter().enumerate() {
                if matches!(v.val, JVal::Obj(_) | JVal::Arr(_)) {
                    return Err(not_elasticsearch(
                        xcp(h, "[hit] failed to parse field [sort]").with_cause(EsException::parsing(v.line, v.column, "Expected value in sort array")),
                    ));
                }
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&es_data::json::copy_scalar(&v.val));
            }
            out.push(']');
            Some(out)
        }
        _ => None,
    };
    let hit = Hit {
        index,
        id,
        routing,
        seq_no: es_codec::translog_ops::UNASSIGNED_SEQ_NO,
        primary_term: 0,
        version,
        sort: None,
        source,
    };
    Ok((hit, sort))
}

trait ValStr {
    fn val_str(&self) -> Option<String>;
}

impl ValStr for JNode {
    fn val_str(&self) -> Option<String> {
        match &self.val {
            JVal::Str(s) => Some(s.clone()),
            _ => None,
        }
    }
}

/// RESPONSE_PARSER: a catastrophic `error`, else the hits, the shard
/// failures, timed_out, the scroll id and the point in time's id.
fn parse_search(root: &JNode) -> Result<Parsed, EsException> {
    if !matches!(root.val, JVal::Obj(_)) {
        return Err(not_elasticsearch(xcp(root, format!("[search_response] Expected START_OBJECT but was: {}", token_name(&root.val)))));
    }
    let empty = |failures: Vec<String>, status: u16| Page {
        hits: Vec::new(),
        total: 0,
        failures,
        failure_status: status,
        timed_out: false,
        scroll_id: None,
        pit_id: None,
        last_sort: None,
    };
    if let Some(error) = member(root, "error").filter(|e| matches!(e.val, JVal::Obj(_))) {
        let e = throwable(error);
        let status = e.status;
        return Ok(Parsed { page: empty(vec![search_failure(None, None, None, &e)], status), scroll_id: None, pit_id: None, last_sort: None });
    }
    let timed_out = matches!(member(root, "timed_out").map(|v| &v.val), Some(JVal::Bool(true)));
    let scroll_id = member(root, "_scroll_id").and_then(JNode::val_str);
    let pit_id = match member(root, "pit_id").and_then(JNode::val_str) {
        None => None,
        Some(id) if id.is_empty() => None,
        Some(id) => Some(crate::pit::decode_base64(&id).map_err(|e| {
            not_elasticsearch(xcp(root, "[search_response] failed to parse field [pit_id]").with_cause(e))
        })?),
    };
    let mut total = 0i64;
    let mut hits = Vec::new();
    let mut last_sort = None;
    if let Some(h) = member(root, "hits").filter(|h| matches!(h.val, JVal::Obj(_))) {
        total = match member(h, "total").map(|t| &t.val) {
            Some(JVal::Obj(_)) => match member(member(h, "total").expect("present"), "value").map(|v| &v.val) {
                Some(JVal::Num { raw, .. }) => raw.parse().unwrap_or(0),
                _ => 0,
            },
            Some(JVal::Num { raw, .. }) => raw.parse().unwrap_or(0),
            _ => 0,
        };
        if let Some(JVal::Arr(items)) = member(h, "hits").map(|v| &v.val) {
            for item in items {
                let (hit, sort) = parse_hit(item)?;
                last_sort = sort;
                hits.push(hit);
            }
        }
    }
    // SHARDS_PARSER: the failures; a response without `_shards` has none,
    // and onPaginatedSearchResponse reads their size
    let Some(shards) = member(root, "_shards") else {
        return Err(java500(
            "null_pointer_exception",
            "Cannot invoke \"java.util.List.size()\" because the return value of \"org.elasticsearch.reindex.PaginatedHitSource$Response.getFailures()\" is null",
        ));
    };
    let mut failures = Vec::new();
    let mut failure_status = 0u16;
    if let Some(JVal::Arr(items)) = member(shards, "failures").map(|v| &v.val) {
        for f in items {
            let reason = match member(f, "reason") {
                Some(r) if matches!(r.val, JVal::Obj(_)) => throwable(r),
                Some(r) => java500(
                    "runtime_exception",
                    format!("Unknown remote exception with reason=[{}]", r.val_str().unwrap_or_else(|| es_data::json::copy_scalar(&r.val))),
                ),
                None => java500("null_pointer_exception", "Required [reason]"),
            };
            let shard = match member(f, "shard").map(|v| &v.val) {
                Some(JVal::Num { raw, .. }) => raw.parse::<i64>().ok(),
                _ => None,
            };
            failure_status = failure_status.max(reason.status);
            failures.push(search_failure(
                member(f, "index").and_then(JNode::val_str).as_deref(),
                shard,
                member(f, "node").and_then(JNode::val_str).as_deref(),
                &reason,
            ));
        }
    }
    let page = Page { hits, total, failures, failure_status, timed_out, scroll_id: None, pit_id: None, last_sort: None };
    Ok(Parsed { page, scroll_id, pit_id, last_sort })
}

/// FieldSortBuilder / ScoreSortBuilder.toXContent
fn sort_xcontent(sort: &SortSpec) -> Result<String, EsException> {
    let order = |o: &Order| match o {
        Order::Asc => "asc",
        Order::Desc => "desc",
    };
    match sort {
        SortSpec::Score(o) => Ok(format!(r#"{{"_score":{{"order":"{}"}}}}"#, order(o))),
        SortSpec::Field(f) => Ok(field_sort_xcontent(f, order(&f.order))),
        SortSpec::GeoDistance(_) => {
            Err(EsException::not_supported("a [_geo_distance] sort in a reindex from a remote cluster is not supported yet"))
        }
        SortSpec::Script(_) => Err(EsException::not_supported("a [_script] sort in a reindex from a remote cluster is not supported yet")),
    }
}

fn field_sort_xcontent(f: &FieldSort, order: &str) -> String {
    let mut fields = vec![format!(r#""order":"{order}""#)];
    if let Some(m) = &f.missing {
        fields.push(format!(
            r#""missing":{}"#,
            match m {
                MissingParam::Text(t) => string(t),
                MissingParam::Num { raw, .. } => raw.clone(),
                MissingParam::Bool(b) => b.to_string(),
            }
        ));
    }
    if let Some(t) = &f.unmapped_type {
        fields.push(format!(r#""unmapped_type":{}"#, string(t)));
    }
    if let Some(m) = &f.mode {
        let name = match m {
            Mode::Min => "min",
            Mode::Max => "max",
            Mode::Sum => "sum",
            Mode::Avg => "avg",
            Mode::Median => "median",
        };
        fields.push(format!(r#""mode":"{name}""#));
    }
    if let Some(t) = &f.numeric_type {
        fields.push(format!(r#""numeric_type":{}"#, string(t)));
    }
    if let Some(t) = &f.format {
        fields.push(format!(r#""format":{}"#, string(t)));
    }
    format!("{{{}:{{{}}}}}", string(&f.field), fields.join(","))
}

/// RemoteRequestBuilders.sortToUri
fn sort_to_uri(sort: &SortSpec) -> Result<String, EsException> {
    match sort {
        SortSpec::Field(f) => Ok(format!("{}:{}", f.field, if f.order == Order::Asc { "asc" } else { "desc" })),
        other => {
            let compact = sort_xcontent(other)?;
            Err(EsException::illegal_argument(format!("Unsupported sort [{}]", crate::json::pretty(&compact).trim_end())))
        }
    }
}

/// The `_source` member of a search to a remote of `version`: the fetch
/// source context, or for a remote before 9.1.0 one without its
/// exclude_vectors (`true` when it lists no fields).
fn source_member(fetch: Option<&FetchSourceContext>, version: Version) -> Option<String> {
    let array = |items: &[String]| format!("[{}]", items.iter().map(|s| string(s)).collect::<Vec<_>>().join(","));
    match fetch {
        None => (version >= V_1_0_0).then(|| "true".to_string()),
        Some(f) if !f.fetch => Some("false".to_string()),
        Some(f) if version >= V_9_1_0 || f.exclude_vectors.is_none() => {
            let mut fields = Vec::new();
            if let Some(ev) = f.exclude_vectors {
                fields.push(format!(r#""exclude_vectors":{ev}"#));
            }
            fields.push(format!(r#""includes":{}"#, array(&f.includes)));
            fields.push(format!(r#""excludes":{}"#, array(&f.excludes)));
            Some(format!("{{{}}}", fields.join(",")))
        }
        Some(f) if f.includes.is_empty() && f.excludes.is_empty() => (version >= V_1_0_0).then(|| "true".to_string()),
        Some(f) => {
            let mut fields = Vec::new();
            if !f.includes.is_empty() {
                fields.push(format!(r#""includes":{}"#, array(&f.includes)));
            }
            if !f.excludes.is_empty() {
                fields.push(format!(r#""excludes":{}"#, array(&f.excludes)));
            }
            Some(format!("{{{}}}", fields.join(",")))
        }
    }
}

/// RemoteRequestBuilders.addIndices: each index URL encoded, a trailing
/// slash.
fn indices_path(indices: &[String]) -> String {
    if indices.is_empty() {
        return "/".to_string();
    }
    format!("/{}/", indices.iter().map(|i| form_encode(i)).collect::<Vec<_>>().join(","))
}

/// The keep alive of a scroll to a remote before 5.0: milliseconds,
/// rounded up.
fn before_5_keep_alive(nanos: i128) -> String {
    format!("{}ms", (nanos as f64 / 1_000_000.0).ceil() as i64)
}

/// RemoteReindexingUtils.lookupRemoteVersionWithRetries
pub(crate) fn lookup_version(client: &Client, request: &RemoteRequest) -> Result<Version, EsException> {
    let mut backoff = Backoff { start: request.retry_backoff_initial_ms, count: request.max_retries, consumed: 0 };
    loop {
        match client.execute(&Request::new("GET", "/")) {
            Ok(root) => return parse_main(&root),
            Err(Failure::Rejected(e)) => match backoff.next() {
                Some(delay) => std::thread::sleep(delay),
                None => return Err(e),
            },
            Err(Failure::Failed(e)) => return Err(e),
        }
    }
}

/// How the remote is paged: a point in time with search_after, or a scroll.
enum Cursor {
    Pit { id: Vec<u8>, total: Option<i64>, search_after: Option<String> },
    Scroll { keep_alive: Option<TimeValue>, id: Option<String> },
}

/// RemotePitPaginatedHitSource / RemoteScrollablePaginatedHitSource: the
/// pages of a reindex from a remote cluster.
pub(crate) struct RemoteSource {
    client: Client,
    request: Arc<RemoteRequest>,
    version: Version,
    cursor: Cursor,
    /// the search's batch size, version flag and fetch source
    size: i32,
    fetch_version: bool,
    fetch_source: Option<FetchSourceContext>,
    /// the searches retried after a rejection
    pub(crate) search_retries: i64,
}

impl RemoteSource {
    /// Reindexer.openRemotePitAndExecute for a remote of 7.10 or later
    /// (`POST /{indices}/_pit`), else the scroll the search request keeps
    /// (none when its first batch holds every document to process).
    pub(crate) fn open(
        client: Client,
        request: Arc<RemoteRequest>,
        version: Version,
        size: i32,
        fetch_version: bool,
        fetch_source: Option<FetchSourceContext>,
        scroll: bool,
    ) -> Result<RemoteSource, EsException> {
        let cursor = if version >= V_7_10_0 {
            let mut open = Request::new("POST", format!("{}_pit", indices_path(&request.indices)));
            open.param("keep_alive", request.pit_keep_alive.string_rep());
            if version >= V_8_16_0 {
                open.param("allow_partial_search_results", "false");
            }
            let root = client.execute(&open).map_err(Failure::into_exception)?;
            let id = match member(&root, "id").and_then(JNode::val_str).filter(|id| !id.is_empty()) {
                Some(id) => crate::pit::decode_base64(&id).map_err(|e| {
                    not_elasticsearch(xcp(&root, "[open_pit_response] failed to parse field [id]").with_cause(e))
                })?,
                None => {
                    return Err(not_elasticsearch(
                        java500("x_content_parse_exception", "Failed to build [open_pit_response] after last required field arrived")
                            .with_cause(EsException::illegal_argument("open point-in-time response must contain [id] field")),
                    ))
                }
            };
            Cursor::Pit { id, total: None, search_after: None }
        } else {
            Cursor::Scroll { keep_alive: scroll.then(|| request.scroll), id: None }
        };
        Ok(RemoteSource { client, request, version, cursor, size, fetch_version, fetch_source, search_retries: 0 })
    }

    /// The sorts the search sends: the request's, else prepareSearchRequest's
    /// default (`_shard_doc` over a point in time of 7.12 or later, else
    /// `_doc`).
    fn sorts(&self) -> Vec<SortSpec> {
        if !self.request.sorts.is_empty() {
            return self.request.sorts.clone();
        }
        let shard_doc = matches!(self.cursor, Cursor::Pit { .. }) && self.version >= V_7_12_0;
        let field = if shard_doc { crate::sort::SHARD_DOC } else { "_doc" };
        vec![SortSpec::Field(FieldSort::new(field))]
    }

    /// RemoteRequestBuilders.pitSearch
    fn pit_search(&self, keep_alive: &str, first: bool) -> Result<Request, EsException> {
        let Cursor::Pit { id, total, search_after } = &self.cursor else { unreachable!("a point in time") };
        let mut request = Request::new("POST", "/_search");
        request.param("allow_partial_search_results", "false");
        let mut body = format!(
            r#"{{"pit":{{"id":{},"keep_alive":{}}},"size":{},"version":{}"#,
            string(&crate::scroll::base64_url_encode(id)),
            string(keep_alive),
            self.size,
            self.fetch_version
        );
        let sorts = self.sorts();
        if !sorts.is_empty() {
            let rendered: Result<Vec<String>, EsException> = sorts.iter().map(sort_xcontent).collect();
            body.push_str(&format!(r#","sort":[{}]"#, rendered?.join(",")));
        }
        body.push_str(&format!(r#","query":{}"#, self.request.info.query));
        if let Some(source) = source_member(self.fetch_source.as_ref(), self.version.max(V_1_0_0)) {
            body.push_str(&format!(r#","_source":{source}"#));
        }
        if let (false, Some(after)) = (first, search_after) {
            body.push_str(&format!(r#","search_after":{after}"#));
        }
        // the first batch counts every hit (prepareSearchRequest); later ones,
        // the total cached, count none
        let track = if total.is_some() { Some(-1) } else { Some(self.request.track_total_hits.unwrap_or(i32::MAX)) };
        if let Some(t) = track {
            body.push_str(&format!(r#","track_total_hits":{t}"#));
        }
        body.push('}');
        request.json = Some(body);
        Ok(request)
    }

    /// RemoteRequestBuilders.initialSearch
    fn initial_search(&self) -> Result<Request, EsException> {
        let Cursor::Scroll { keep_alive, .. } = &self.cursor else { unreachable!("a scroll") };
        let v = self.version;
        let mut request = Request::new("POST", format!("{}_search", indices_path(&self.request.indices)));
        if let Some(k) = keep_alive {
            let rep = if v < V_5_0_0 { before_5_keep_alive(k.duration as i128 * k.nanos_per_unit) } else { k.string_rep() };
            request.param("scroll", rep);
        }
        request.param("size", self.size.to_string());
        request.param("version", self.fetch_version.to_string());
        let sorts = self.sorts();
        let scan = v < V_2_1_0 && sorts.iter().any(|s| matches!(s, SortSpec::Field(f) if f.field == "_doc"));
        if scan {
            request.param("search_type", "scan");
        } else {
            let uris: Result<Vec<String>, EsException> = sorts.iter().map(sort_to_uri).collect();
            request.param("sort", uris?.join(","));
        }
        let mut stored_fields: Vec<&str> = Vec::new();
        if v < V_2_0_0 {
            stored_fields.extend(["_parent", "_routing", "_ttl"]);
            if v < V_1_0_0 {
                stored_fields.push("_source");
            }
        }
        if !stored_fields.is_empty() {
            request.param(if v < V_5_0_0 { "fields" } else { "stored_fields" }, stored_fields.join(","));
        }
        if v >= V_6_3_0 {
            request.param("allow_partial_search_results", "false");
        }
        let mut body = format!(r#"{{"query":{}"#, self.request.info.query);
        if let Some(source) = source_member(self.fetch_source.as_ref(), v) {
            body.push_str(&format!(r#","_source":{source}"#));
        }
        body.push('}');
        request.json = Some(body);
        Ok(request)
    }

    /// RemoteRequestBuilders.scroll
    fn scroll_request(&self, id: &str, extra: Duration) -> Request {
        let Cursor::Scroll { keep_alive, .. } = &self.cursor else { unreachable!("a scroll") };
        let base = keep_alive.map(|k| k.duration as i128 * k.nanos_per_unit).unwrap_or(0);
        let nanos = base + extra.as_nanos() as i128;
        let mut request = Request::new("POST", "/_search/scroll");
        request.param(
            "scroll",
            if self.version < V_5_0_0 { before_5_keep_alive(nanos) } else { format!("{nanos}nanos") },
        );
        if self.version < V_2_0_0 {
            request.text = Some(id.to_string());
        } else {
            request.json = Some(format!(r#"{{"scroll_id":{}}}"#, string(id)));
        }
        request
    }

    /// A search, retried on a rejection with the backoff (RetryListener,
    /// each retry counted), and parsed.
    fn search(&mut self, request: &Request) -> Result<Parsed, EsException> {
        let mut backoff = Backoff { start: self.request.retry_backoff_initial_ms, count: self.request.max_retries, consumed: 0 };
        loop {
            match self.client.execute(request) {
                Ok(root) => return parse_search(&root),
                Err(Failure::Rejected(e)) => match backoff.next() {
                    Some(delay) => {
                        std::thread::sleep(delay);
                        self.search_retries += 1;
                    }
                    None => return Err(e),
                },
                Err(Failure::Failed(e)) => return Err(e),
            }
        }
    }

    /// The parsed response's cursor taken in: the point in time's new id,
    /// the next search_after and the cached total, or the scroll id.
    fn take(&mut self, parsed: Parsed) -> Page {
        let mut page = parsed.page;
        match &mut self.cursor {
            Cursor::Pit { id, total, search_after } => {
                if let Some(new_id) = parsed.pit_id {
                    *id = new_id;
                }
                *search_after = parsed.last_sort;
                page.total = *total.get_or_insert(page.total);
            }
            Cursor::Scroll { id, .. } => {
                if parsed.scroll_id.as_deref().is_some_and(|s| !s.is_empty()) {
                    *id = parsed.scroll_id;
                }
            }
        }
        page
    }

    /// doFirstSearch
    pub(crate) fn first_page(&mut self) -> Result<Page, EsException> {
        match &self.cursor {
            Cursor::Pit { .. } => {
                let keep_alive = self.request.pit_keep_alive.string_rep();
                let request = self.pit_search(&keep_alive, true)?;
                let parsed = self.search(&request)?;
                Ok(self.take(parsed))
            }
            Cursor::Scroll { .. } => {
                let request = self.initial_search()?;
                let parsed = self.search(&request)?;
                // onStartResponse: a scan's first response has no hits; the
                // second is the first page
                let scan = parsed.scroll_id.as_deref().is_some_and(|s| !s.is_empty()) && parsed.page.hits.is_empty();
                let page = self.take(parsed);
                if scan {
                    return self.next_page(Duration::ZERO);
                }
                Ok(page)
            }
        }
    }

    /// PaginatedHitSource.hasMoreBatches
    pub(crate) fn has_more(&self) -> bool {
        match &self.cursor {
            Cursor::Pit { search_after, .. } => search_after.is_some(),
            Cursor::Scroll { id, .. } => id.is_some(),
        }
    }

    /// doNextPitSearch / doNextScrollSearch: the keep alive extended by
    /// `extra` (the throttle's wait).
    pub(crate) fn next_page(&mut self, extra: Duration) -> Result<Page, EsException> {
        let request = match &self.cursor {
            Cursor::Pit { .. } => {
                let k = self.request.pit_keep_alive;
                let nanos = k.duration as i128 * k.nanos_per_unit + extra.as_nanos() as i128;
                self.pit_search(&format!("{nanos}nanos"), false)?
            }
            Cursor::Scroll { id, .. } => {
                let id = id.clone().expect("a scroll to continue");
                self.scroll_request(&id, extra)
            }
        };
        let parsed = self.search(&request)?;
        Ok(self.take(parsed))
    }

    /// releaseSearchContext (the scroll cleared) or
    /// closeRemotePitAndRestClient (the point in time closed); a failure is
    /// only logged.
    pub(crate) fn release(self) {
        let request = match &self.cursor {
            Cursor::Pit { id, .. } => {
                let mut r = Request::new("DELETE", "/_pit");
                r.json = Some(format!(r#"{{"id":{}}}"#, string(&crate::scroll::base64_url_encode(id))));
                r
            }
            Cursor::Scroll { id: Some(id), .. } => {
                let mut r = Request::new("DELETE", "/_search/scroll");
                if self.version < V_2_0_0 {
                    r.text = Some(id.clone());
                } else {
                    r.json = Some(format!(r#"{{"scroll_id":[{}]}}"#, string(id)));
                }
                r
            }
            Cursor::Scroll { id: None, .. } => return,
        };
        if let Err(e) = self.client.perform(&request) {
            eprintln!("Failed to release the remote search context: {}", e.into_exception().reason);
        }
    }
}

/// queryForRemote: the source map's query written back from its HashMap,
/// or match_all.
pub(crate) fn query_for_remote(query: Option<&JNode>) -> String {
    match query {
        None => r#"{"match_all":{"boost":1.0}}"#.to_string(),
        Some(q) => {
            let mut out = String::new();
            crate::bulk_by_query::write_as_java_map(&q.val, &mut out);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_as_the_main_action_parser_reads_them() {
        assert_eq!(version_from_string("9.6.0"), Ok(Version::of(9, 6, 0)));
        assert_eq!(version_from_string("9.6.0-SNAPSHOT"), Ok(Version::of(9, 6, 0)));
        assert_eq!(version_from_string("8.0.0-rc2"), Ok(Version::of(8, 0, 0)));
        assert_eq!(version_from_string("7.0.0-alpha1-SNAPSHOT"), Ok(Version::of(7, 0, 0)));
        assert_eq!(version_from_string("4.9.9"), Ok(Version(4_090_999)));
        assert_eq!(
            version_from_string("x.y").unwrap_err(),
            "the version needs to contain major, minor, and revision, and optionally the build: x.y"
        );
        assert!(version_from_string("7.10.0") >= Ok(V_7_10_0));
        assert!(version_from_string("7.9.0") < Ok(V_7_10_0));
    }

    #[test]
    fn the_backoff_grows_exponentially() {
        let delays: Vec<u128> = Backoff { start: 500, count: 4, consumed: 0 }.map(|d| d.as_millis()).collect();
        assert_eq!(delays, vec![500, 510, 530, 600]);
    }

    #[test]
    fn parameters_go_out_in_hash_map_order() {
        let client = Client::new(Arc::new(RemoteInfo {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: 9200,
            path_prefix: Some("/pre/fix/".into()),
            query: String::new(),
            username: None,
            password: None,
            headers: Vec::new(),
            socket_timeout: RemoteInfo::default_timeout(),
            connect_timeout: RemoteInfo::default_timeout(),
        }));
        let mut r = Request::new("POST", "/zz-rr-src/_search");
        for (k, v) in [("scroll", "5m"), ("size", "2"), ("version", "false"), ("sort", "_doc:asc"), ("allow_partial_search_results", "false")] {
            r.param(k, v);
        }
        assert_eq!(
            client.uri(&r),
            "/pre/fix/zz-rr-src/_search?scroll=5m&sort=_doc%3Aasc&size=2&allow_partial_search_results=false&version=false"
        );
        let mut pit = Request::new("POST", "/zz-rr-src/_pit");
        pit.param("keep_alive", "15m");
        pit.param("allow_partial_search_results", "false");
        assert!(client.uri(&pit).ends_with("_pit?allow_partial_search_results=false&keep_alive=15m"));
    }

    #[test]
    fn the_whitelist_allows_matching_hosts_unless_blocked() {
        let white = parse_list_setting("127.0.0.1:*,[::1]:*");
        assert_eq!(white, vec!["127.0.0.1:*", "[::1]:*"]);
        assert!(check_allowed_remote(&white, &[], "127.0.0.1", 9200).is_ok());
        assert!(check_allowed_remote(&white, &[], "[::1]", 9200).is_ok());
        assert_eq!(
            check_allowed_remote(&white, &[], "10.1.2.3", 9200).unwrap_err().reason,
            "[10.1.2.3:9200] not whitelisted in reindex.remote.whitelist"
        );
        assert_eq!(
            check_allowed_remote(&white, &["127.0.0.1:9201".to_string()], "127.0.0.1", 9201).unwrap_err().reason,
            "[127.0.0.1:9201] either not whitelisted in reindex.remote.whitelist or blocked in reindex.remote.blocklist"
        );
        assert!(check_allowed_remote(&[], &[], "127.0.0.1", 9200).is_err());
    }

    #[test]
    fn grouping_and_sources() {
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1234567), "1,234,567");
        let ev = FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, Vec::new(), Vec::new()) };
        assert_eq!(source_member(Some(&ev), CURRENT).unwrap(), r#"{"exclude_vectors":false,"includes":[],"excludes":[]}"#);
        assert_eq!(source_member(Some(&ev), Version::of(8, 11, 0)).unwrap(), "true");
        let inc = FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, vec!["text".into()], Vec::new()) };
        assert_eq!(source_member(Some(&inc), Version::of(7, 9, 0)).unwrap(), r#"{"includes":["text"]}"#);
    }
}
