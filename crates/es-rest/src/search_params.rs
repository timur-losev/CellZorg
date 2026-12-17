// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/search/RestSearchAction.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources: RestSearchAction (prepareRequest, parseSearchRequest,
//   parseSearchSource, parseSuggestUrlParameters, validateSearchRequest),
//   RestCountAction.prepareRequest, RestActions.urlParamsToQueryBuilder,
//   StoredFieldsContext.fromRestRequest, FetchSourceContext.parseFromRestRequest,
//   SliceIndexing.parseSearchRoutingOrSliceWithProvenance,
//   IndicesOptions.fromRequest, SearchParamsParser.parseCcsMinimizeRoundtrips,
//   SearchType.fromString, Operator.fromString (server/, same release),
//   RestRequest.contentOrSourceParam and parseContentType,
//   libs/x-content/.../ParsedMediaType.parseMediaType, XContentType (media type registry)
//
// The URL parameters of _search and _count, read in the handlers' order.
// The order is a contract twice over: the first invalid value is the error
// reported, and a name counts as a "did you mean" candidate for an
// unrecognized parameter only if the handler read it — ES reads many search
// parameters behind hasParam, which does not consume, so `?siz=1` gets no
// suggestion while `?typed_key=1` does. Parameters this port does not run
// yet are collected and refused only after the unrecognized-parameter check,
// the point where ES would have gone on to execute them.

use es_index::errors::EsException;

use crate::rest::RestRequest;

/// The URL parameters a search or count request carries.
#[derive(Debug, Default)]
pub struct SearchParams {
    pub q: Option<String>,
    pub size: Option<i32>,
    pub from: Option<i32>,
    /// SearchSourceBuilder.trackTotalHitsUpTo set from the URL (None: unset,
    /// i32::MAX: accurate, -1: disabled)
    pub track_total_hits_up_to: Option<i32>,
    /// rest_total_hits_as_int: hits.total rendered as a number
    pub total_hits_as_int: bool,
    /// the routing values (comma-separated) that pick the shards searched
    pub routing: Option<String>,
    /// accepted by ES, not run here yet (first one is reported)
    pub not_yet: Vec<&'static str>,
    /// the request body, from the content or the `source` parameter
    pub body: Vec<u8>,
}

impl SearchParams {
    /// The refusal for the first parameter this port cannot run yet.
    pub fn check_supported(&self, api: &str) -> Result<(), EsException> {
        match self.not_yet.first() {
            Some(p) => Err(EsException::not_supported(format!("parameter [{p}] of [{api}] is not supported yet"))),
            None => Ok(()),
        }
    }
}

/// SearchContext.TRACK_TOTAL_HITS_ACCURATE / TRACK_TOTAL_HITS_DISABLED /
/// DEFAULT_TRACK_TOTAL_HITS_UP_TO
pub const TRACK_TOTAL_HITS_ACCURATE: i32 = i32::MAX;
pub const TRACK_TOTAL_HITS_DISABLED: i32 = -1;
pub const DEFAULT_TRACK_TOTAL_HITS_UP_TO: i32 = 10_000;

/// RestActions.queryStringParams
const QUERY_STRING_PARAMS: [&str; 5] = ["df", "analyzer", "analyze_wildcard", "lenient", "default_operator"];

/// RestSearchAction.suggestQueryStringParams
const SUGGEST_QUERY_STRING_PARAMS: [&str; 3] = ["suggest_text", "suggest_size", "suggest_mode"];

fn mark(not_yet: &mut Vec<&'static str>, key: &'static str, present: bool) {
    if present {
        not_yet.push(key);
    }
}

/// Java Enum.valueOf on the upper-cased value.
fn enum_value_of(class: &str, constants: &[&str], value: &str) -> Result<(), EsException> {
    let upper = value.to_uppercase();
    if constants.contains(&upper.as_str()) {
        Ok(())
    } else {
        Err(EsException::illegal_argument(format!("No enum constant {class}.{upper}")))
    }
}

/// paramAsBoolean(key, Boolean): read (consumes), validate, report presence.
fn opt_bool(req: &RestRequest, key: &str) -> Result<bool, EsException> {
    Ok(req.param_as_opt_bool(key)?.is_some())
}

/// RestActions.urlParamsToQueryBuilder
fn url_query(req: &RestRequest, not_yet: &mut Vec<&'static str>) -> Result<Option<String>, EsException> {
    let q = req.param("q");
    if q.is_none() {
        let given: Vec<&str> = QUERY_STRING_PARAMS.iter().copied().filter(|k| req.param(k).is_some()).collect();
        if !given.is_empty() {
            return Err(EsException::illegal_argument(format!(
                "request [{}] contains parameters [{}] but missing query string parameter 'q'.",
                req.path,
                given.join(", ")
            )));
        }
        return Ok(None);
    }
    mark(not_yet, "df", req.param("df").is_some());
    mark(not_yet, "analyzer", req.param("analyzer").is_some());
    let analyze_wildcard = req.has_param("analyze_wildcard");
    req.param_as_bool("analyze_wildcard", false)?;
    mark(not_yet, "analyze_wildcard", analyze_wildcard);
    mark(not_yet, "lenient", opt_bool(req, "lenient")?);
    if let Some(op) = req.param("default_operator") {
        enum_value_of("org.elasticsearch.index.query.Operator", &["OR", "AND"], &op)?;
        not_yet.push("default_operator");
    }
    Ok(q)
}

/// IndicesOptions.fromRequest (the values are validated when the options
/// are resolved, which this port does not do yet).
fn indices_options(req: &RestRequest, not_yet: &mut Vec<&'static str>) {
    for key in ["expand_wildcards", "ignore_unavailable", "allow_no_indices", "ignore_throttled"] {
        mark(not_yet, key, req.param(key).is_some());
    }
}

/// SliceIndexing.parseSearchRoutingOrSliceWithProvenance(request, true):
/// the routing values, which pick the shards searched.
fn search_routing(req: &RestRequest) -> Result<Option<String>, EsException> {
    let routing = req.param("routing");
    if req.has_param("_slice") {
        // the slice feature flag is off in release builds
        return Err(EsException::illegal_argument("request does not support [_slice]"));
    }
    Ok(routing)
}

/// The XContent types (XContentType's media type registry, the
/// vnd.elasticsearch+ variants folded into their base type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XContentKind {
    Json,
    Smile,
    Yaml,
    Cbor,
}

/// ParsedMediaType's token characters (RFC 7230 tchar)
fn is_tchars(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
}

/// Java String.split: the pieces, trailing empty ones dropped.
fn java_split<'a>(s: &'a str, pieces: Vec<&'a str>) -> Vec<&'a str> {
    let mut v = pieces;
    if s.is_empty() {
        return vec![""];
    }
    while v.len() > 1 && v.last() == Some(&"") {
        v.pop();
    }
    if v.len() == 1 && v[0].is_empty() {
        v.clear();
    }
    v
}

/// RestRequest.parseContentType for one header value: None when no XContent
/// type is registered for it (or it is a media range).
pub fn parse_content_type(raw: &str) -> Result<Option<XContentKind>, EsException> {
    let invalid = || EsException::illegal_argument(format!("invalid Content-Type header [{raw}]"));
    // split("[ \t]*;")
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in raw.char_indices() {
        if c == ';' {
            parts.push(raw[start..i].trim_end_matches([' ', '\t']));
            start = i + 1;
        }
    }
    parts.push(&raw[start..]);
    let elements = java_split(raw, parts);
    let Some(first) = elements.first() else {
        return Err(EsException::illegal_argument("empty Content-Type header"));
    };
    let split = java_split(first, first.split('/').collect());
    if !(split.len() == 2 && is_tchars(split[0]) && is_tchars(split[1].trim())) {
        return Err(invalid());
    }
    // XContentType.fromMediaType(elements[0]): ParsedMediaType.parseMediaType
    // (its media-range test cannot fire here: a ',' already failed above)
    if *first == "*/*" {
        return Ok(None);
    }
    let lower = first.to_lowercase();
    let typ: Vec<&str> = lower.split('/').collect();
    let (t, sub) = (typ[0].trim(), typ[1].trim());
    if !(is_tchars(t) && is_tchars(sub)) {
        return Err(EsException::illegal_argument(format!("invalid media-type [{first}]")));
    }
    Ok(match (t, sub) {
        ("application", "json" | "x-ndjson" | "*" | "vnd.elasticsearch+json" | "vnd.elasticsearch+x-ndjson") => Some(XContentKind::Json),
        ("application", "smile" | "vnd.elasticsearch+smile") => Some(XContentKind::Smile),
        ("application", "yaml" | "vnd.elasticsearch+yaml") => Some(XContentKind::Yaml),
        ("application", "cbor" | "vnd.elasticsearch+cbor") => Some(XContentKind::Cbor),
        _ => None,
    })
}

/// RestRequest.contentOrSourceParam, for handlers that read it: the body,
/// else the `source` parameter as the XContent type `source_content_type`
/// names (both required). With a body, `source` is not read, so it is then
/// an unrecognized parameter. Empty: neither was given.
pub fn content_or_source_param(req: &RestRequest) -> Result<Vec<u8>, EsException> {
    if req.has_content() {
        return Ok(req.content().to_vec());
    }
    if !req.has_param("source") {
        return Ok(Vec::new());
    }
    let source = req.param("source");
    let type_param = req.param("source_content_type");
    let (Some(source), Some(type_param)) = (source, type_param) else {
        return Err(EsException::validation_base(&["source and source_content_type parameters are required".to_string()]));
    };
    match parse_content_type(&type_param)? {
        Some(XContentKind::Json) => Ok(source.into_bytes()),
        Some(kind) => {
            let name = match kind {
                XContentKind::Smile => "smile",
                XContentKind::Yaml => "yaml",
                XContentKind::Cbor => "cbor",
                XContentKind::Json => unreachable!("handled above"),
            };
            Err(EsException::not_supported(format!("{name} request bodies are not supported yet")))
        }
        None => Err(EsException::validation_base(&[format!("Unknown value for source_content_type [{type_param}]")])),
    }
}

/// RestSearchAction.prepareRequest up to the unconsumed-parameter check.
pub fn read_search_params(req: &RestRequest) -> Result<SearchParams, EsException> {
    let mut p = SearchParams::default();
    // the BwC parameter is read and dropped, as ES does
    req.param("min_compatible_shard_node");
    // withContentOrSourceParamParserOrNull, then parseSearchRequest, which
    // parses the body first: a `source` holding no token fails there
    p.body = content_or_source_param(req)?;
    if !req.has_content() && req.has_param("source") && p.body.iter().all(u8::is_ascii_whitespace) {
        return Err(EsException::parsing(1, 0, "Expected [START_OBJECT] but found [null]"));
    }
    let nv = &mut p.not_yet;
    req.param("index");
    mark(nv, "batched_reduce_size", req.param_as_int("batched_reduce_size")?.is_some());
    if req.has_param("pre_filter_shard_size") {
        req.param_as_int("pre_filter_shard_size")?;
        nv.push("pre_filter_shard_size");
    }
    if req.has_param("enable_fields_emulation") {
        // a no-op since 8.0, consumed so that its presence is no error
        req.param_as_bool("enable_fields_emulation", false)?;
    }
    if req.has_param("max_concurrent_shard_requests") {
        req.param_as_int("max_concurrent_shard_requests")?;
        nv.push("max_concurrent_shard_requests");
    }
    if req.has_param("allow_partial_search_results") {
        req.param_as_opt_bool("allow_partial_search_results")?;
        nv.push("allow_partial_search_results");
    }
    if let Some(t) = req.param("search_type") {
        if t != "dfs_query_then_fetch" && t != "query_then_fetch" {
            return Err(EsException::illegal_argument(format!("No search type for [{t}]")));
        }
        nv.push("search_type");
    }
    // parseSearchSource
    p.q = url_query(req, nv)?;
    let nv = &mut p.not_yet;
    if req.has_param("from") {
        let from = req.param_as_int("from")?.unwrap_or(0);
        if from < 0 {
            return Err(EsException::illegal_argument(format!("[from] parameter cannot be negative but was [{from}]")));
        }
        p.from = Some(from);
    }
    if req.has_param("size") {
        let size = req.param_as_int("size")?.unwrap_or(10);
        if size < 0 {
            return Err(EsException::illegal_argument(format!("[size] parameter cannot be negative, found [{size}]")));
        }
        p.size = Some(size);
    }
    for key in ["explain", "version", "seq_no_primary_term"] {
        if req.has_param(key) {
            req.param_as_opt_bool(key)?;
            nv.push(key);
        }
    }
    if req.has_param("timeout") {
        req.param_as_time("timeout")?;
        nv.push("timeout");
    }
    if req.has_param("terminate_after") {
        req.param_as_int("terminate_after")?;
        nv.push("terminate_after");
    }
    mark(nv, "stored_fields", req.param("stored_fields").is_some());
    mark(nv, "docvalue_fields", req.param("docvalue_fields").is_some());
    // FetchSourceContext.parseFromRestRequest
    for key in ["_source", "_source_includes", "_source_excludes"] {
        mark(nv, key, req.param(key).is_some());
    }
    mark(nv, "_source_exclude_vectors", opt_bool(req, "_source_exclude_vectors")?);
    if req.has_param("track_scores") {
        req.param_as_bool("track_scores", false)?;
        nv.push("track_scores");
    }
    if req.has_param("track_total_hits") {
        let v = req.param("track_total_hits").unwrap_or_default();
        // Booleans.isBoolean: exactly "true" or "false"
        p.track_total_hits_up_to = Some(if v == "true" || v == "false" {
            if req.param_as_bool("track_total_hits", true)? {
                TRACK_TOTAL_HITS_ACCURATE
            } else {
                TRACK_TOTAL_HITS_DISABLED
            }
        } else {
            // SearchSourceBuilder.trackTotalHitsUpTo
            let n = req.param_as_int("track_total_hits")?.unwrap_or(DEFAULT_TRACK_TOTAL_HITS_UP_TO);
            if n < TRACK_TOTAL_HITS_DISABLED {
                return Err(EsException::illegal_argument(format!(
                    "[track_total_hits] parameter must be positive or equals to -1, got {n}"
                )));
            }
            n
        });
    }
    mark(nv, "sort", req.param("sort").is_some());
    mark(nv, "stats", req.param("stats").is_some());
    // parseSuggestUrlParameters
    if req.param("suggest_field").is_some() {
        req.param("suggest_text");
        req.param_as_int("suggest_size")?;
        if let Some(mode) = req.param("suggest_mode") {
            enum_value_of(
                "org.elasticsearch.search.suggest.term.TermSuggestionBuilder.SuggestMode",
                &["MISSING", "POPULAR", "ALWAYS"],
                &mode,
            )?;
        }
        nv.push("suggest_field");
    } else {
        let given: Vec<&str> = SUGGEST_QUERY_STRING_PARAMS.iter().copied().filter(|k| req.param(k).is_some()).collect();
        if !given.is_empty() {
            return Err(EsException::illegal_argument(format!(
                "request [{}] contains parameters [{}] but missing 'suggest_field' parameter.",
                req.path,
                given.join(", ")
            )));
        }
    }
    // back in parseSearchRequest
    mark(nv, "request_cache", opt_bool(req, "request_cache")?);
    if req.param("scroll").is_some() {
        req.param_as_time("scroll")?;
        nv.push("scroll");
    }
    p.routing = search_routing(req)?;
    let nv = &mut p.not_yet;
    mark(nv, "preference", req.param("preference").is_some());
    indices_options(req, nv);
    // validateSearchRequest: checkRestTotalHits
    p.total_hits_as_int = req.param_as_bool("rest_total_hits_as_int", false)?;
    if p.total_hits_as_int {
        match p.track_total_hits_up_to {
            None => p.track_total_hits_up_to = Some(TRACK_TOTAL_HITS_ACCURATE),
            Some(n) if n != TRACK_TOTAL_HITS_ACCURATE && n != TRACK_TOTAL_HITS_DISABLED => {
                return Err(EsException::illegal_argument(format!(
                    "[rest_total_hits_as_int] cannot be used if the tracking of total hits is not accurate, got {n}"
                )))
            }
            Some(_) => {}
        }
    }
    let nv = &mut p.not_yet;
    let named_scores = req.has_param("include_named_queries_score");
    req.param_as_bool("include_named_queries_score", false)?;
    mark(nv, "include_named_queries_score", named_scores);
    // SearchParamsParser.parseCcsMinimizeRoundtrips: decides how remote
    // clusters are queried; a local-only search is the same either way.
    req.param_as_bool("ccs_minimize_roundtrips", true)?;
    let synthetic = req.has_param("force_synthetic_source");
    req.param_as_bool("force_synthetic_source", false)?;
    mark(nv, "force_synthetic_source", synthetic);
    // the remaining response parameter, consumed by rendering
    mark(nv, "typed_keys", req.param("typed_keys").is_some());
    Ok(p)
}

/// RestCountAction.prepareRequest up to the unconsumed-parameter check.
/// With a body the query comes from it and `q` is not read at all.
pub fn read_count_params(req: &RestRequest) -> Result<SearchParams, EsException> {
    let mut p = SearchParams::default();
    req.param("index");
    indices_options(req, &mut p.not_yet);
    p.body = content_or_source_param(req)?;
    // RestActions.getQueryContent: a body holding no token is no query
    if p.body.iter().all(u8::is_ascii_whitespace) {
        p.body.clear();
    }
    if !req.has_content() && !req.has_param("source") {
        p.q = url_query(req, &mut p.not_yet)?;
    }
    p.routing = search_routing(req)?;
    let nv = &mut p.not_yet;
    mark(nv, "min_score", req.param_as_float("min_score")?.is_some_and(|s| s != -1.0));
    mark(nv, "preference", req.param("preference").is_some());
    mark(nv, "stats", req.param("stats").is_some());
    mark(nv, "terminate_after", req.param_as_int("terminate_after")?.is_some_and(|t| t != 0));
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Request;

    fn req(method: &str, uri: &str, body: &[u8]) -> RestRequest {
        let r = RestRequest::from_http(Request {
            method: method.into(),
            raw_uri: uri.into(),
            headers: vec![],
            body: body.to_vec(),
        })
        .unwrap();
        r.read_channel_params().unwrap();
        r
    }

    fn unrecognized(uri: &str, search: bool) -> String {
        let r = req("GET", uri, b"");
        if search {
            read_search_params(&r).unwrap();
        } else {
            read_count_params(&r).unwrap();
        }
        r.finish_prepare().unwrap_err().reason
    }

    #[test]
    fn only_parameters_read_unconditionally_are_suggested() {
        // size is read behind hasParam: no suggestion, as in ES
        assert_eq!(unrecognized("/i/_search?siz=1", true), "request [/i/_search] contains unrecognized parameter: [siz]");
        assert_eq!(
            unrecognized("/i/_search?typed_key=1", true),
            "request [/i/_search] contains unrecognized parameter: [typed_key] -> did you mean [typed_keys]?"
        );
        assert_eq!(
            unrecognized("/i/_search?batched_reduce_siz=1", true),
            "request [/i/_search] contains unrecognized parameter: [batched_reduce_siz] -> did you mean [batched_reduce_size]?"
        );
        assert_eq!(
            unrecognized("/i/_count?min_scor=1", false),
            "request [/i/_count] contains unrecognized parameter: [min_scor] -> did you mean [min_score]?"
        );
    }

    #[test]
    fn values_are_checked_in_read_order() {
        let r = req("GET", "/i/_search?df=f&size=-1", b"");
        assert_eq!(
            read_search_params(&r).unwrap_err().reason,
            "request [/i/_search] contains parameters [df] but missing query string parameter 'q'."
        );
        let r = req("GET", "/i/_search?size=-1&from=-2", b"");
        assert_eq!(read_search_params(&r).unwrap_err().reason, "[from] parameter cannot be negative but was [-2]");
        let r = req("GET", "/i/_search?q=a&default_operator=xor", b"");
        assert_eq!(
            read_search_params(&r).unwrap_err().reason,
            "No enum constant org.elasticsearch.index.query.Operator.XOR"
        );
        let r = req("GET", "/i/_count?min_score=abc", b"");
        let e = read_count_params(&r).unwrap_err();
        assert_eq!(e.reason, "Failed to parse float parameter [min_score] with value [abc]");
        assert_eq!(e.caused_by.unwrap().error_type, "number_format_exception");
    }

    #[test]
    fn total_hits_tracking_follows_elasticsearch() {
        let track = |uri: &str| read_search_params(&req("GET", uri, b"")).map(|p| (p.track_total_hits_up_to, p.total_hits_as_int));
        assert_eq!(track("/i/_search").unwrap(), (None, false));
        assert_eq!(track("/i/_search?track_total_hits=true").unwrap(), (Some(TRACK_TOTAL_HITS_ACCURATE), false));
        assert_eq!(track("/i/_search?track_total_hits=false").unwrap(), (Some(TRACK_TOTAL_HITS_DISABLED), false));
        assert_eq!(track("/i/_search?track_total_hits=7").unwrap(), (Some(7), false));
        // rest_total_hits_as_int turns an unset tracking accurate
        assert_eq!(track("/i/_search?rest_total_hits_as_int").unwrap(), (Some(TRACK_TOTAL_HITS_ACCURATE), true));
        assert_eq!(
            track("/i/_search?rest_total_hits_as_int=true&track_total_hits=false").unwrap(),
            (Some(TRACK_TOTAL_HITS_DISABLED), true)
        );
        assert_eq!(
            track("/i/_search?track_total_hits=-2").unwrap_err().reason,
            "[track_total_hits] parameter must be positive or equals to -1, got -2"
        );
        assert_eq!(
            track("/i/_search?track_total_hits=TRUE").unwrap_err().reason,
            "Failed to parse int parameter [track_total_hits] with value [TRUE]"
        );
        assert_eq!(
            track("/i/_search?rest_total_hits_as_int=true&track_total_hits=3").unwrap_err().reason,
            "[rest_total_hits_as_int] cannot be used if the tracking of total hits is not accurate, got 3"
        );
    }

    #[test]
    fn supported_and_refused_parameters() {
        let r = req("GET", "/i/_search?q=a&size=3&from=1&routing=r&ccs_minimize_roundtrips=false", b"");
        let p = read_search_params(&r).unwrap();
        r.finish_prepare().unwrap();
        assert_eq!((p.q.as_deref(), p.size, p.from, p.routing.as_deref()), (Some("a"), Some(3), Some(1), Some("r")));
        p.check_supported("_search").unwrap();

        let r = req("GET", "/i/_search?sort=a&explain=true", b"");
        let p = read_search_params(&r).unwrap();
        r.finish_prepare().unwrap();
        assert_eq!(p.not_yet, ["explain", "sort"]);
        assert_eq!(p.check_supported("_search").unwrap_err().error_type, "feature_not_supported");

        // with a body, _count does not read q at all
        let r = req("POST", "/i/_count?q=a", br#"{"query":{"match_all":{}}}"#);
        read_count_params(&r).unwrap();
        let _ = r.content();
        assert_eq!(
            r.finish_prepare().unwrap_err().reason,
            "request [/i/_count] contains unrecognized parameter: [q]"
        );
    }

    #[test]
    fn content_types_follow_parsed_media_type() {
        use XContentKind::*;
        let kind = |raw: &str| parse_content_type(raw).map_err(|e| e.reason);
        assert_eq!(kind("application/json"), Ok(Some(Json)));
        assert_eq!(kind("Application/JSON; charset=UTF-8"), Ok(Some(Json)));
        assert_eq!(kind("application/vnd.elasticsearch+json;compatible-with=9"), Ok(Some(Json)));
        assert_eq!(kind("application/*"), Ok(Some(Json)));
        assert_eq!(kind("application/yaml"), Ok(Some(Yaml)));
        assert_eq!(kind("*/*"), Ok(None));
        assert_eq!(kind("text/plain"), Ok(None));
        assert_eq!(kind("application/json,text/plain"), Err("invalid Content-Type header [application/json,text/plain]".to_string()));
        // Java's split keeps a lone empty piece but drops trailing ones
        assert_eq!(kind(""), Err("invalid Content-Type header []".to_string()));
        assert_eq!(kind(" ;"), Err("empty Content-Type header".to_string()));
        assert_eq!(kind("application/"), Err("invalid Content-Type header [application/]".to_string()));
        assert_eq!(kind("a/b/c"), Err("invalid Content-Type header [a/b/c]".to_string()));
    }

    #[test]
    fn source_parameter_stands_in_for_the_body() {
        let body = |uri: &str| {
            let r = req("GET", uri, b"");
            read_search_params(&r).map(|p| String::from_utf8(p.body).unwrap()).map_err(|e| e.reason)
        };
        assert_eq!(body("/i/_search?source=%7B%7D&source_content_type=application/json"), Ok("{}".to_string()));
        assert_eq!(body("/i/_search"), Ok(String::new()));
        let missing = Err("Validation Failed: 1: source and source_content_type parameters are required;".to_string());
        assert_eq!(body("/i/_search?source=%7B%7D"), missing);
        assert_eq!(body("/i/_search?source_content_type=application/json"), Ok(String::new()));
        assert_eq!(
            body("/i/_search?source=%7B%7D&source_content_type=text/plain"),
            Err("Validation Failed: 1: Unknown value for source_content_type [text/plain];".to_string())
        );
        // the search parser meets no token
        assert_eq!(
            body("/i/_search?source=%20&source_content_type=application/json"),
            Err("Expected [START_OBJECT] but found [null]".to_string())
        );
        // _count reads a blank body as no query
        let r = req("GET", "/i/_count?source=&source_content_type=application/json", b"");
        assert!(read_count_params(&r).unwrap().body.is_empty());
        // with a body, source is not read
        let r = req("POST", "/i/_search?source=%7B%7D&source_content_type=application/json", b"{}");
        read_search_params(&r).unwrap();
        assert_eq!(
            r.finish_prepare().unwrap_err().reason,
            "request [/i/_search] contains unrecognized parameters: [source] -> did you mean [_source]?, [source_content_type]"
        );
    }
}
