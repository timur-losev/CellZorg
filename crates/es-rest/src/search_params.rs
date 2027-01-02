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
//   RestRequest.contentOrSourceParam, RestActions.getQueryContent,
//   SearchSourceBuilder.parseXContent (the root token, the `_source` and `fields` keys),
//   CompoundRetrieverBuilder.rewrite (the inner searches' requests)
//
// The URL parameters of _search and _count, read in the handlers' order.
// The order is a contract twice over: the first invalid value is the error
// reported, and a name counts as a "did you mean" candidate for an
// unrecognized parameter only if the handler read it — ES reads many search
// parameters behind hasParam, which does not consume, so `?siz=1` gets no
// suggestion while `?typed_key=1` does. Parameters this port does not run
// yet are collected and refused only after the unrecognized-parameter check,
// the point where ES would have gone on to execute them.

use es_data::json::{JVal, Node};
use es_index::errors::EsException;

use crate::admin::body_parse_error;
use crate::fetch_doc_fields::StoredFieldsContext;
use crate::fetch_fields::{parse_field_list, parse_fields, FieldAndFormat};
use crate::media_type::XContentType;
use crate::indices_options::IndicesOptions;
use crate::rest::RestRequest;
use crate::source_filter::FetchSourceContext;

/// The URL parameters a search or count request carries.
#[derive(Debug, Default, Clone)]
pub struct SearchParams {
    /// the query_string query the URL's `q` and its parameters build, as
    /// its builder's body
    pub q: Option<serde_json::Value>,
    pub size: Option<i32>,
    pub from: Option<i32>,
    /// SearchSourceBuilder.trackTotalHitsUpTo set from the URL (None: unset,
    /// i32::MAX: accurate, -1: disabled)
    pub track_total_hits_up_to: Option<i32>,
    /// rest_total_hits_as_int: hits.total rendered as a number
    pub total_hits_as_int: bool,
    /// the routing values (comma-separated) that pick the shards searched
    pub routing: Option<String>,
    /// SearchRequest.isRoutingFromSlice: the routing values are the slices
    /// `_slice` named (with no values: every slice)
    pub routing_from_slice: bool,
    /// the `preference` of the shard copies searched (`_shards:` picks
    /// shards too)
    pub preference: Option<String>,
    /// the request has the `search_type` parameter (RestSearchAction's knn
    /// check reads it)
    pub search_type_param: bool,
    /// search_type=dfs_query_then_fetch: term statistics gathered from
    /// every shard first
    pub dfs: bool,
    /// how the index expressions resolve (SearchRequest.indicesOptions;
    /// None: SearchRequest.DEFAULT_INDICES_OPTIONS)
    pub indices_options: Option<IndicesOptions>,
    /// accepted by ES, not run here yet (first one is reported)
    pub not_yet: Vec<&'static str>,
    /// the request body, from the content or the `source` parameter
    pub body: Vec<u8>,
    /// the body's `_source`, replaced by the URL's when one is given
    pub fetch_source: Option<FetchSourceContext>,
    /// the body's `fields` (SearchSourceBuilder.fetchFields)
    pub fetch_fields: Option<Vec<FieldAndFormat>>,
    /// the body's `stored_fields`, replaced by the URL's
    pub stored_fields: Option<StoredFieldsContext>,
    /// the body's `docvalue_fields`, then the URL's
    pub docvalue_fields: Option<Vec<FieldAndFormat>>,
    /// the `sort` URL parameter (appended to the body's sort entries)
    pub sort: Option<String>,
    /// the `stats` URL parameter (replaces the body's stats groups)
    pub stats: Option<Vec<String>>,
    /// the `track_scores` URL parameter (replaces the body's)
    pub track_scores: Option<bool>,
    /// the `explain` URL parameter (replaces the body's; no text: unset)
    pub explain: Option<bool>,
    /// a search template's profile, which replaces its source's
    pub profile: Option<bool>,
    /// include_named_queries_score: matched queries with their scores
    pub named_queries_score: bool,
    /// the `version` and `seq_no_primary_term` URL parameters (replace the
    /// body's)
    pub version: Option<bool>,
    pub seq_no_primary_term: Option<bool>,
    /// RestSearchAction.serializationParams: the hits render an unassigned
    /// _seq_no and _primary_term (-2 and 0) when the source asks for them.
    /// None: as the request's own source says (a search); Some: fixed by
    /// the action (false for a multi search's items, the outer search's
    /// for a collapse's group searches)
    pub seq_no_render: Option<bool>,
    /// typed_keys, a response parameter: read (as a boolean) only when
    /// aggregations or suggestions are rendered
    pub typed_keys: Option<String>,
    /// the `terminate_after` URL parameter (replaces the body's; a count
    /// always sets it, 0 being none)
    pub terminate_after: Option<i32>,
    /// the `min_score` URL parameter of a count
    pub min_score: Option<f32>,
    /// the `timeout` URL parameter of a search (replaces the body's)
    pub timeout: Option<es_index::settings::TimeMillis>,
    /// the `scroll` keep alive (ms): the search opens a scroll
    pub scroll: Option<es_index::settings::TimeMillis>,
    /// the `request_cache` URL parameter: whether the search uses the
    /// shard request cache (by default, a search without hits does when
    /// its index lets it)
    pub request_cache: Option<bool>,
    /// SearchRequest.preFilterShardSize, when the URL sets it
    pub pre_filter_shard_size: Option<i32>,
    /// SearchRequest.batchedReduceSize, when the URL sets it (512
    /// otherwise)
    pub batched_reduce_size: Option<i32>,
    /// SearchRequest.allowPartialSearchResults, when the URL sets it (the
    /// cluster's default, true, otherwise)
    pub allow_partial_search_results: Option<bool>,
    /// a search the node runs itself (a collapse's group searches): not
    /// one the REST layer parsed, its usage not counted
    pub internal: bool,
    /// SearchSourceBuilder.fetchEmbeddingsFields: the field whose dense
    /// vector embeddings a compound retriever's inner search fetches
    pub fetch_embeddings: Option<String>,
    /// SearchRequest.forceSyntheticSource: the hits' source rebuilt by the
    /// mapping's synthetic loader, whatever the index's source mode
    pub force_synthetic_source: bool,
    /// SearchSourceBuilder.skipInnerHits: the query's inner hits are not
    /// built (a compound retriever's inner search)
    pub skip_inner_hits: bool,
    /// the rank docs of a compound retriever's final search, which its
    /// query (RankDocsQueryBuilder) matches and scores
    pub(crate) rank_docs: Option<std::sync::Arc<crate::compound_retriever::RankDocsPlan>>,
    /// the search runs over a point in time a compound retriever opened,
    /// whose id the response leaves out (a keep alive of -1)
    pub hide_pit_id: bool,
    /// each hit names its shard and node (as an explained hit does): what a
    /// search a remote cluster's coordinator sent answers with (internal)
    pub shard_targets: bool,
    /// a joined node's shard search: the shard's index among the
    /// coordinator's shards (ShardSearchRequest.shardRequestIndex), which
    /// its _shard_doc sort values encode
    pub shard_request_index: Option<usize>,
    /// ccs_minimize_roundtrips (true unless the URL says false): how a
    /// cross-cluster search queries its remote clusters
    pub ccs_minimize_roundtrips: bool,
    /// SearchRequest.maxConcurrentShardRequests, when the URL sets it (a
    /// cross-cluster search passes it on)
    pub max_concurrent_shard_requests: Option<i32>,
    /// the query phase of a node that joined this one, searching one shard:
    /// where a sorted search leaves the shard's sort and its sorted hits
    pub(crate) wire_sort: Option<std::sync::Arc<std::sync::Mutex<Option<crate::sort::WireSorted>>>>,
    /// the can-match phase of a node that joined this one, for one shard:
    /// where the search leaves whether the request can match there and the
    /// bounds of its primary sort field, in place of running it
    pub(crate) wire_can_match: Option<std::sync::Arc<std::sync::Mutex<Option<crate::sort::CanMatch>>>>,
    /// the query phase of a node that joined this one, searching one shard:
    /// where the search leaves the shard's aggregation results, unreduced
    /// (the node reduces them with its other shards')
    pub(crate) wire_aggs: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<crate::aggs::ShardAgg>>>>>,
    /// the query phase of a node that joined this one, searching one shard:
    /// where the search leaves the Lucene doc ids of its window's hits
    pub(crate) wire_docs: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<i32>>>>>,
    /// each rescorer's rescored documents (RescoreDocIds), for the query
    /// phase of a joined node
    pub(crate) wire_rescored: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<(i32, Vec<i32>)>>>>>,
    /// the query phase of a node that joined this one: the shard's
    /// suggestions, unreduced
    pub(crate) wire_suggest: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<crate::suggest::ShardSuggestion>>>>>,
    /// the query phase of a node that joined this one: the aliases the
    /// shard request's AliasFilter names, whose filters the search applies
    /// as a search through them does
    pub(crate) wire_filtering: Option<Vec<String>>,
    /// the shard failures of the response, each with its shard and index,
    /// as the search raised them (not grouped), for a remote cluster's
    /// search of this node
    pub(crate) wire_failures: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<(u32, String, EsException)>>>>>,
    /// a search_shards request's: the resolved shards, without running
    /// the search
    pub(crate) wire_shards: Option<std::sync::Arc<std::sync::Mutex<Option<Vec<crate::remote_search::WireShard>>>>>,
    /// the DFS phase of a coordinating node, for one shard: where the
    /// search leaves the statistics its queries read and the shard's
    /// document count, in place of running the query
    pub(crate) wire_dfs: Option<std::sync::Arc<std::sync::Mutex<Option<(core_codec_lucene::statistics::SearcherStatistics, i32)>>>>,
    /// the query phase after a coordinating node's DFS phase: the
    /// statistics of every shard, summed, that the query scores with
    pub(crate) given_statistics: Option<std::sync::Arc<core_codec_lucene::statistics::SearcherStatistics>>,
    /// a collapsed search's groups, for the query phase of a joined node
    pub(crate) wire_groups: Option<std::sync::Arc<std::sync::Mutex<Option<crate::collapse::WireGroups>>>>,
    /// the query phase of a node that joined this one, searching one shard:
    /// where the fetch leaves each explained hit's explanation, by its
    /// place in the window
    pub(crate) wire_explanations: Option<std::sync::Arc<std::sync::Mutex<Vec<(usize, core_codec_lucene::explain::Explanation)>>>>,
}

impl SearchParams {
    /// paramAsBoolean(typed_keys, false), as InternalAggregation and
    /// Suggestion.toXContent read it
    pub fn typed_keys(&self) -> Result<bool, EsException> {
        crate::rest::value_as_bool(self.typed_keys.as_deref(), false)
    }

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
/// SearchRequest.DEFAULT_PRE_FILTER_SHARD_SIZE
pub const DEFAULT_PRE_FILTER_SHARD_SIZE: i32 = 128;
/// SearchRequest.DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS
pub const DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS: i32 = 5;

/// SearchRequest.setMaxConcurrentShardRequests's check.
pub fn max_concurrent_shard_requests(n: i32) -> Result<(), EsException> {
    if n < 1 {
        return Err(EsException::illegal_argument("maxConcurrentShardRequests must be >= 1"));
    }
    Ok(())
}

/// RestActions.queryStringParams
const QUERY_STRING_PARAMS: [&str; 5] = ["df", "analyzer", "analyze_wildcard", "lenient", "default_operator"];

/// RestSearchAction.suggestQueryStringParams
const SUGGEST_QUERY_STRING_PARAMS: [&str; 3] = ["suggest_text", "suggest_size", "suggest_mode"];

/// SearchSourceBuilder.terminateAfter
pub fn terminate_after(t: i32) -> Result<i32, EsException> {
    if t < 0 {
        return Err(EsException::illegal_argument("terminateAfter must be > 0"));
    }
    Ok(t)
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

/// RestActions.urlParamsToQueryBuilder: the query_string query of `q`
/// (its default field, analyzer, analyze_wildcard, lenient and default
/// operator from the URL), as the body of its builder.
pub(crate) fn url_query(req: &RestRequest) -> Result<Option<serde_json::Value>, EsException> {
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
    let mut body = serde_json::Map::new();
    body.insert("query".into(), q.into());
    if let Some(df) = req.param("df") {
        body.insert("default_field".into(), df.into());
    }
    if let Some(analyzer) = req.param("analyzer") {
        body.insert("analyzer".into(), analyzer.into());
    }
    body.insert("analyze_wildcard".into(), req.param_as_bool("analyze_wildcard", false)?.into());
    if let Some(lenient) = req.param_as_opt_bool("lenient")? {
        body.insert("lenient".into(), lenient.into());
    }
    if let Some(op) = req.param("default_operator") {
        enum_value_of("org.elasticsearch.index.query.Operator", &["OR", "AND"], &op)?;
        body.insert("default_operator".into(), op.into());
    }
    Ok(Some(serde_json::Value::Object(body)))
}

/// IndicesOptions.fromRequest over the search's defaults
/// (SearchRequest.DEFAULT_INDICES_OPTIONS).
fn indices_options(req: &RestRequest) -> Result<IndicesOptions, EsException> {
    IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED)
}

/// The routing of a search-family API whose `_slice` is not served yet.
pub(crate) fn search_routing(req: &RestRequest) -> Result<Option<String>, EsException> {
    let routing = req.param("routing");
    if req.has_param("_slice") {
        return Err(crate::documents::slice_not_served(&format!("[{}]", req.path)));
    }
    Ok(routing)
}

/// SliceIndexing.parseSearchRoutingOrSliceWithProvenance(request, true)
/// (parseParamRoutingOrSliceWithProvenance likewise): the routing values,
/// which pick the shards searched, and whether they came from `_slice` (a
/// path segment or the parameter).
pub(crate) fn search_routing_or_slice(req: &RestRequest) -> Result<(Option<String>, bool), EsException> {
    let routing = req.param("routing");
    if !req.has_param("_slice") {
        return Ok((routing, false));
    }
    if !es_data::feature_flags::slice_indexing() {
        return Err(EsException::illegal_argument("request does not support [_slice]"));
    }
    if routing.is_some() {
        return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
    }
    let slice = req.param("_slice").unwrap_or_default();
    let routing = es_data::slice::parse_search_slice(&slice).map_err(EsException::illegal_argument)?;
    Ok((routing, true))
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
    match crate::media_type::parse_content_type(&type_param)? {
        Some(t) if t.canonical() == XContentType::Json => Ok(source.into_bytes()),
        Some(t) => Err(EsException::not_supported(format!("{} request bodies are not supported yet", t.name()))),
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
    if (req.has_content() || req.has_param("source")) && body_is_blank(&p.body)? {
        return Err(EsException::parsing(1, 0, "Expected [START_OBJECT] but found [null]"));
    }
    // the body's track_total_hits, which the URL parameter replaces
    let keys = body_source_and_fields(&p.body)?;
    (p.fetch_source, p.fetch_fields, p.track_total_hits_up_to) = (keys.source, keys.fields, keys.track_total_hits);
    (p.stored_fields, p.docvalue_fields) = (keys.stored_fields, keys.docvalue_fields);
    req.param("index");
    // setBatchedReduceSize(paramAsInt("batched_reduce_size", 512))
    if let Some(size) = req.param_as_int("batched_reduce_size")? {
        if size <= 1 {
            return Err(EsException::illegal_argument("batchedReduceSize must be >= 2"));
        }
        p.batched_reduce_size = Some(size);
    }
    if req.has_param("pre_filter_shard_size") {
        // SearchRequest.setPreFilterShardSize
        let size = req.param_as_int("pre_filter_shard_size")?.unwrap_or(DEFAULT_PRE_FILTER_SHARD_SIZE);
        if size < 1 {
            return Err(EsException::illegal_argument("preFilterShardSize must be >= 1"));
        }
        p.pre_filter_shard_size = Some(size);
    }
    if req.has_param("enable_fields_emulation") {
        // a no-op since 8.0, consumed so that its presence is no error
        req.param_as_bool("enable_fields_emulation", false)?;
    }
    if req.has_param("max_concurrent_shard_requests") {
        // SearchRequest.setMaxConcurrentShardRequests: how many shard
        // requests run at once; the shards run one after another here,
        // which every limit allows
        let n = req.param_as_int("max_concurrent_shard_requests")?.unwrap_or(DEFAULT_MAX_CONCURRENT_SHARD_REQUESTS);
        max_concurrent_shard_requests(n)?;
        p.max_concurrent_shard_requests = Some(n);
    }
    if req.has_param("allow_partial_search_results") {
        p.allow_partial_search_results = req.param_as_opt_bool("allow_partial_search_results")?;
    }
    if let Some(t) = req.param("search_type") {
        if t != "dfs_query_then_fetch" && t != "query_then_fetch" {
            return Err(EsException::illegal_argument(format!("No search type for [{t}]")));
        }
        p.search_type_param = true;
        // query_then_fetch is the default
        p.dfs = t == "dfs_query_then_fetch";
    }
    // parseSearchSource
    p.q = url_query(req)?;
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
    if req.has_param("explain") {
        p.explain = Some(req.param_as_opt_bool("explain")?.unwrap_or(false));
    }
    // paramAsBoolean(key, null) replaces the body's value even when the
    // parameter has no text (a null source value, the same as false)
    if req.has_param("version") {
        p.version = Some(req.param_as_opt_bool("version")?.unwrap_or(false));
    }
    if req.has_param("seq_no_primary_term") {
        p.seq_no_primary_term = Some(req.param_as_opt_bool("seq_no_primary_term")?.unwrap_or(false));
        // the hits render with the REST request as their parameters: its
        // paramAsBoolean(key, false) reads an empty value as true, while
        // the source was given null
        if req.param("seq_no_primary_term").is_some_and(|v| v.is_empty()) {
            p.seq_no_render = Some(true);
        }
    }
    // RestSearchAction: the URL's timeout replaces the body's
    p.timeout = req.param_as_time("timeout")?;
    if req.has_param("terminate_after") {
        let t = req.param_as_int("terminate_after")?.unwrap_or(0);
        p.terminate_after = Some(terminate_after(t)?);
    }
    // RestSearchAction: the URL's stored_fields replace the body's, its
    // docvalue_fields (comma-separated names) add to the body's
    if let Some(sfc) = StoredFieldsContext::from_rest_request(req.param("stored_fields"))? {
        p.stored_fields = Some(sfc);
    }
    if let Some(s) = req.param("docvalue_fields").filter(|s| !s.trim().is_empty()) {
        let list = p.docvalue_fields.get_or_insert_with(Vec::new);
        for field in crate::indices_options::split_string_by_comma(&s) {
            list.push(FieldAndFormat { field, format: None, include_unmapped: None });
        }
    }
    // FetchSourceContext.parseFromRestRequest: replaces the body's
    if let Some(fetch) = FetchSourceContext::parse_from_rest_request(req)? {
        p.fetch_source = Some(fetch);
    }
    let nv = &mut p.not_yet;
    if req.has_param("track_scores") {
        p.track_scores = Some(req.param_as_bool("track_scores", false)?);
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
    p.sort = req.param("sort");
    // RestSearchAction: the source's stats groups, from the comma list
    p.stats = req.param("stats").map(|s| crate::indices_options::split_string_by_comma(&s));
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
    p.request_cache = req.param_as_opt_bool("request_cache")?;
    p.scroll = req.param_as_time("scroll")?;
    (p.routing, p.routing_from_slice) = search_routing_or_slice(req)?;
    // a point-in-time search takes its slice from the `pit` object
    // (SliceIndexing.parsePitSearchSlice)
    if let Some(slice) = crate::pit::body_pit(&p.body).and_then(|pit| pit.slice) {
        if p.routing.is_some() {
            return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
        }
        if !es_data::feature_flags::slice_indexing() {
            return Err(EsException::illegal_argument("request does not support [_slice]"));
        }
        p.routing = es_data::slice::parse_search_slice(&slice).map_err(EsException::illegal_argument)?;
        p.routing_from_slice = true;
    }
    p.preference = req.param("preference");
    p.indices_options = Some(indices_options(req)?);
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
    // validateSearchRequest consumes it; SearchHit renders with it
    p.named_queries_score = req.param_as_bool("include_named_queries_score", false)?;
    // SearchParamsParser.parseCcsMinimizeRoundtrips: decides how remote
    // clusters are queried; a local-only search is the same either way.
    p.ccs_minimize_roundtrips = req.param_as_bool("ccs_minimize_roundtrips", true)?;
    p.force_synthetic_source = req.param_as_bool("force_synthetic_source", false)?;
    // the remaining response parameter, consumed by rendering
    p.typed_keys = req.param("typed_keys");
    Ok(p)
}

/// The body holds no token: only whitespace and comments.
fn body_is_blank(body: &[u8]) -> Result<bool, EsException> {
    Ok(es_data::json::skip_insignificant(body, 0).map_err(body_parse_error)? == body.len())
}

/// The body read as JSON: None when it holds no token; a syntax error is
/// an x_content_parse_exception, a root that is not an object the
/// ParsingException of SearchSourceBuilder.parseXContent and
/// RestActions.getQueryContent (both word it alike).
pub(crate) fn body_root(body: &[u8]) -> Result<Option<Node>, EsException> {
    if body_is_blank(body)? {
        return Ok(None);
    }
    let root = es_data::json::parse(body).map_err(body_parse_error)?;
    if !matches!(root.val, JVal::Obj(_)) {
        let reason = format!("Expected [START_OBJECT] but found [{}]", root.val.token_name());
        return Err(EsException::parsing(root.line, root.column, reason));
    }
    Ok(Some(root))
}

/// The fetch keys of the body, and its track_total_hits.
#[derive(Default)]
pub(crate) struct FetchKeys {
    pub(crate) source: Option<FetchSourceContext>,
    pub(crate) fields: Option<Vec<FieldAndFormat>>,
    pub(crate) track_total_hits: Option<i32>,
    pub(crate) stored_fields: Option<StoredFieldsContext>,
    pub(crate) docvalue_fields: Option<Vec<FieldAndFormat>>,
}

/// SearchSourceBuilder.parseXContent's `_source`, `fields` and
/// `track_total_hits` keys, in the body's order (the other keys are parsed
/// by the query translator, search.rs). For `_source` a null is no value,
/// the builder's unknown key; anything else is
/// FetchSourceContext.fromXContent. `fields` must be an array
/// (fetch_fields.rs).
pub(crate) fn body_source_and_fields(body: &[u8]) -> Result<FetchKeys, EsException> {
    let Some(JVal::Obj(entries)) = body_root(body)?.map(|n| n.val) else {
        return Ok(FetchKeys::default());
    };
    let mut keys = FetchKeys::default();
    let FetchKeys { source, fields, track_total_hits, stored_fields, docvalue_fields } = &mut keys;
    for (k, v) in &entries {
        match k.as_str() {
            "_source" if v.val == JVal::Null => {
                return Err(EsException::parsing(v.line, v.column, "Unknown key for a VALUE_NULL in [_source]."))
            }
            "_source" => *source = Some(FetchSourceContext::from_xcontent(v)?),
            "fields" => *fields = Some(parse_fields(v)?),
            "track_total_hits" => *track_total_hits = Some(body_track_total_hits(v)?),
            "stored_fields" => *stored_fields = Some(StoredFieldsContext::from_xcontent(v)?),
            "docvalue_fields" => *docvalue_fields = Some(parse_field_list("docvalue_fields", v)?),
            _ => {}
        }
    }
    Ok(keys)
}

/// The body's `track_total_hits`: a boolean (or the string "true" /
/// "false") tracks accurately or not at all, any other value is
/// XContentParser.intValue through trackTotalHitsUpTo. A null, object or
/// array is a key the builder does not know for that token.
fn body_track_total_hits(v: &Node) -> Result<i32, EsException> {
    let tracked = match &v.val {
        JVal::Bool(b) => *b,
        JVal::Str(s) if s == "true" || s == "false" => s == "true",
        JVal::Num { .. } | JVal::Str(_) => {
            let n = crate::documents::int_value(v)?;
            if n < TRACK_TOTAL_HITS_DISABLED {
                return Err(EsException::illegal_argument(format!(
                    "[track_total_hits] parameter must be positive or equals to -1, got {n}"
                )));
            }
            return Ok(n);
        }
        other => {
            let reason = format!("Unknown key for a {} in [track_total_hits].", other.token_name());
            return Err(EsException::parsing(v.line, v.column, reason));
        }
    };
    Ok(if tracked { TRACK_TOTAL_HITS_ACCURATE } else { TRACK_TOTAL_HITS_DISABLED })
}

/// RestCountAction.prepareRequest up to the unconsumed-parameter check.
/// With a body the query comes from it and `q` is not read at all.
/// ExpandSearchPhase's group search: `new SearchRequest(searchRequest)`
/// with a source of its own. The request's options carry over (indices
/// options, routing, partial results, the pre-filter size, the request
/// cache) and so do the response parameters the hits render with
/// (rest_total_hits_as_int, include_named_queries_score and the outer
/// source's seq_no_primary_term, `seq_no_render`); the source's, and the
/// URL's that RestSearchAction set on the source, do not.
pub fn group_search_params(outer: &SearchParams, body: Vec<u8>, seq_no_render: bool) -> Result<SearchParams, EsException> {
    let keys = body_source_and_fields(&body)?;
    Ok(SearchParams {
        body,
        fetch_source: keys.source,
        fetch_fields: keys.fields,
        track_total_hits_up_to: keys.track_total_hits,
        stored_fields: keys.stored_fields,
        docvalue_fields: keys.docvalue_fields,
        total_hits_as_int: outer.total_hits_as_int,
        routing: outer.routing.clone(),
        // new SearchRequest(searchRequest): the preference copied
        preference: outer.preference.clone(),
        search_type_param: outer.search_type_param,
        // ExpandSearchPhase's group searches keep the search type
        dfs: outer.dfs,
        indices_options: outer.indices_options,
        named_queries_score: outer.named_queries_score,
        seq_no_render: Some(seq_no_render),
        request_cache: outer.request_cache,
        pre_filter_shard_size: outer.pre_filter_shard_size,
        allow_partial_search_results: outer.allow_partial_search_results,
        force_synthetic_source: outer.force_synthetic_source,
        internal: true,
        ..SearchParams::default()
    })
}

/// CompoundRetrieverBuilder's inner search: `new SearchRequest()` with
/// the source it built (its own options all defaults), the shards kept in
/// their order (setPreFilterShardSize(Integer.MAX_VALUE)).
pub fn compound_search_params(body: Vec<u8>) -> Result<SearchParams, EsException> {
    let keys = body_source_and_fields(&body)?;
    Ok(SearchParams {
        body,
        fetch_source: keys.source,
        fetch_fields: keys.fields,
        track_total_hits_up_to: keys.track_total_hits,
        stored_fields: keys.stored_fields,
        docvalue_fields: keys.docvalue_fields,
        pre_filter_shard_size: Some(i32::MAX),
        internal: true,
        ..SearchParams::default()
    })
}

/// The search KnnSearchRequestParser.toSearchRequest builds: a new
/// SearchRequest of the source (its options all defaults).
pub fn knn_search_params(body: Vec<u8>) -> Result<SearchParams, EsException> {
    let keys = body_source_and_fields(&body)?;
    Ok(SearchParams {
        body,
        fetch_source: keys.source,
        fetch_fields: keys.fields,
        track_total_hits_up_to: keys.track_total_hits,
        stored_fields: keys.stored_fields,
        docvalue_fields: keys.docvalue_fields,
        ..SearchParams::default()
    })
}

pub fn read_count_params(req: &RestRequest) -> Result<SearchParams, EsException> {
    let mut p = SearchParams::default();
    req.param("index");
    p.indices_options = Some(indices_options(req)?);
    p.body = content_or_source_param(req)?;
    // RestActions.getQueryContent: a body holding no token is no query;
    // an object of the query alone (project_routing goes on to the
    // translator, which refuses it as not supported)
    if body_is_blank(&p.body)? {
        p.body.clear();
    }
    if let Some(JVal::Obj(entries)) = body_root(&p.body)?.map(|n| n.val) {
        if let Some((k, v)) = entries.iter().find(|(k, _)| k != "query" && k != "project_routing") {
            let (line, column) = v.key.unwrap_or((v.line, v.column));
            return Err(EsException::parsing(line, column, format!("request does not support [{k}]")));
        }
    }
    if !req.has_content() && !req.has_param("source") {
        p.q = url_query(req)?;
    }
    (p.routing, p.routing_from_slice) = search_routing_or_slice(req)?;
    // paramAsFloat("min_score", -1f): -1 is none
    p.min_score = req.param_as_float("min_score")?.filter(|s| *s != -1.0);
    p.preference = req.param("preference");
    // RestCountAction: the source's stats groups, as a search's
    p.stats = req.param("stats").map(|s| crate::indices_options::split_string_by_comma(&s));
    p.terminate_after = Some(terminate_after(req.param_as_int("terminate_after")?.unwrap_or(0))?);
    Ok(p)
}

/// cat RestCountAction: the indices, and the query of the body
/// (RestActions.getQueryContent) or of the URL (urlParamsToQueryBuilder);
/// a count's other parameters are not read.
pub fn read_cat_count_params(req: &RestRequest) -> Result<SearchParams, EsException> {
    let mut p = SearchParams::default();
    req.param("index");
    p.body = content_or_source_param(req)?;
    if body_is_blank(&p.body)? {
        p.body.clear();
    }
    if let Some(JVal::Obj(entries)) = body_root(&p.body)?.map(|n| n.val) {
        if let Some((k, v)) = entries.iter().find(|(k, _)| k != "query" && k != "project_routing") {
            let (line, column) = v.key.unwrap_or((v.line, v.column));
            return Err(EsException::parsing(line, column, format!("request does not support [{k}]")));
        }
    }
    if !req.has_content() && !req.has_param("source") {
        p.q = url_query(req)?;
    }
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
        let body_track = |uri: &str, body: &str| {
            read_search_params(&req("POST", uri, body.as_bytes())).map(|p| p.track_total_hits_up_to).map_err(|e| (e.error_type, e.reason))
        };
        assert_eq!(body_track("/i/_search", r#"{"track_total_hits":"false"}"#), Ok(Some(TRACK_TOTAL_HITS_DISABLED)));
        assert_eq!(body_track("/i/_search", r#"{"track_total_hits":2.7}"#), Ok(Some(2)));
        assert_eq!(body_track("/i/_search", r#"{"track_total_hits":"3"}"#), Ok(Some(3)));
        assert_eq!(body_track("/i/_search?track_total_hits=true", r#"{"track_total_hits":2}"#), Ok(Some(TRACK_TOTAL_HITS_ACCURATE)));
        assert_eq!(
            body_track("/i/_search", r#"{"track_total_hits":"TRUE"}"#),
            Err(("number_format_exception".into(), r#"For input string: "TRUE""#.into()))
        );
        assert_eq!(
            body_track("/i/_search", r#"{"track_total_hits":null}"#),
            Err(("parsing_exception".into(), "Unknown key for a VALUE_NULL in [track_total_hits].".into()))
        );
        assert_eq!(
            body_track("/i/_search?rest_total_hits_as_int=true", r#"{"track_total_hits":2}"#).unwrap_err().1,
            "[rest_total_hits_as_int] cannot be used if the tracking of total hits is not accurate, got 2"
        );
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
        assert_eq!(p.q, Some(serde_json::json!({"query": "a", "analyze_wildcard": false})));
        assert_eq!((p.size, p.from, p.routing.as_deref()), (Some(3), Some(1), Some("r")));
        p.check_supported("_search").unwrap();

        let r = req("GET", "/i/_search?sort=a&explain=true&track_scores=true&search_type=dfs_query_then_fetch", b"");
        let p = read_search_params(&r).unwrap();
        r.finish_prepare().unwrap();
        assert!(p.not_yet.is_empty() && p.dfs);
        assert_eq!((p.sort.as_deref(), p.track_scores, p.explain), (Some("a"), Some(true), Some(true)));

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
