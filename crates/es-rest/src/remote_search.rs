// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/TransportSearchAction.java (the search a remote cluster
//     runs for a coordinating cluster: its local cluster alias on the
//     shard targets of its hits)
//   search/builder/SearchSourceBuilder.java (innerToXContent: the source's
//     parts as JSON)
//   index/query/MatchAllQueryBuilder.java, MatchNoneQueryBuilder.java,
//     MatchQueryBuilder.java, BaseTermQueryBuilder.java, TermQueryBuilder.java,
//     TermsQueryBuilder.java, RangeQueryBuilder.java, BoolQueryBuilder.java,
//     ExistsQueryBuilder.java, IdsQueryBuilder.java (doXContent)
//   index/query/AbstractQueryBuilder.java (boostAndQueryNameToXContent,
//     maybeConvertToString)
//   common/unit/Fuzziness.java (toXContent)
//   search/sort/FieldSortBuilder.java, search/sort/ScoreSortBuilder.java (toXContent)
//   search/aggregations/AggregatorFactories.java (Builder.toXContent),
//     search/aggregations/AbstractAggregationBuilder.java (toXContent: meta,
//     the sub-aggregations), search/aggregations/support/ValuesSourceAggregationBuilder.java
//     (internalXContent), search/aggregations/bucket/terms/TermsAggregationBuilder.java
//     (doXContentBody), search/aggregations/bucket/terms/IncludeExclude.java
//     (toXContent), search/aggregations/InternalOrder.java (toXContent)
//   search/aggregations/bucket/histogram/{HistogramAggregationBuilder,
//     DateHistogramAggregationBuilder}.java (doXContentBody),
//     bucket/histogram/{DateIntervalWrapper,DoubleBounds,LongBounds}.java (toXContent)
//   search/aggregations/bucket/range/{AbstractRangeBuilder,RangeAggregator}.java
//     (doXContentBody, Range.toXContent)
//   search/aggregations/bucket/filter/{FilterAggregationBuilder,
//     FiltersAggregationBuilder}.java, metrics/{ExtendedStats,Cardinality}AggregationBuilder.java,
//     metrics/{AbstractPercentilesAggregationBuilder,MedianAbsoluteDeviationAggregationBuilder,
//     PercentilesConfig}.java
//     (doXContentBody)
//   search/aggregations/bucket/range/IpRangeAggregationBuilder.java,
//     bucket/prefix/IpPrefixAggregationBuilder.java,
//     bucket/range/GeoDistanceAggregationBuilder.java,
//     bucket/geogrid/GeoGridAggregationBuilder.java,
//     metrics/{GeoBoundsAggregationBuilder,GeoCentroidAggregationBuilder}.java
//     (the fields their parsers read)
//   search/aggregations/bucket/terms/{SignificantTermsAggregationBuilder,
//     SignificantTextAggregationBuilder,RareTermsAggregationBuilder}.java (doXContentBody),
//     and from the repository root modules/aggregations/src/main/java/org/
//     elasticsearch/aggregations/metric/{ArrayValuesSourceAggregationBuilder,
//     MatrixStatsAggregationBuilder}.java (internalXContent, doXContentBody) and
//     elasticsearch/aggregations/bucket/histogram/AutoDateHistogramAggregationBuilder.java
//     (doXContentBody), search/aggregations/bucket/terms/IncludeExclude.java (toXContent)
//   search/aggregations/bucket/histogram/VariableWidthHistogramAggregationBuilder.java
//     (the state its stream form carries),
//     search/aggregations/bucket/sampler/random/RandomSamplerAggregationBuilder.java
//     and search/aggregations/metrics/ScriptedMetricAggregationBuilder.java
//     (internalXContent); from the repository root
//     modules/aggregations/src/main/java/org/elasticsearch/aggregations/bucket/
//     timeseries/TimeSeriesAggregationBuilder.java (internalXContent) and
//     modules/parent-join/src/main/java/org/elasticsearch/join/aggregations/
//     {ChildrenAggregationBuilder,ParentAggregationBuilder}.java (doXContentBody)
//   search/SearchHit.java, action/search/SearchResponse.java,
//     action/search/ShardSearchFailure.java (what a hit and a response hold)
//   search/rescore/{RescorerBuilder,QueryRescorerBuilder,ScriptRescorerBuilder}.java,
//     search/collapse/CollapseBuilder.java, index/query/InnerHitBuilder.java (toXContent),
//     search/suggest/{SuggestBuilder,SuggestionBuilder}.java, search/suggest/term/TermSuggestionBuilder.java
//
// The search a remote cluster's coordinator sends this node
// (indices:data/read/search): the request read from the wire becomes the
// search this node runs for a REST request - its source printed as the
// JSON body Elasticsearch prints for it, its options set as the search's
// parameters - and the search's response is read back into the wire form,
// each hit naming the shard it came from and the coordinator's alias for
// this cluster. What the wire form of the search does not handle yet
// (es-transport search.rs) fails as not supported, and so do the parts of
// a request that have no REST form here: scrolls, checkpoints to wait for,
// project routing and the views and datasets of indices options.

use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::statistics::SearcherStatistics;
use es_codec::stream::{Generic, StreamIn, StreamOut};
use es_index::errors::EsException;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::search::{self, Query, QueryKind, SearchRequest, SearchSource, WireError};
use es_transport::version::TransportVersion;
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use crate::action::{Node, Resolved};
use crate::rest::RestRequest;

/// The handler of the search action for the transport server.
pub fn handler(node: Arc<Node>) -> es_transport::server::RequestHandler {
    Arc::new(move |body: &[u8], version: TransportVersion| handle(&node, body, version))
}

fn wire_failure(e: WireError) -> WireException {
    match e {
        WireError::Stream(s) => WireException {
            kind: es_transport::exception::Kind::Jdk(es_transport::exception::JdkKind::Io),
            message: Some(s.0),
            cause: None,
        },
        WireError::NotSupported(_) => from_es_exception(&EsException::not_supported(e.to_string())),
    }
}

fn handle(node: &Node, body: &[u8], version: TransportVersion) -> Result<Vec<u8>, WireException> {
    let mut input = StreamIn::new(body);
    let request = SearchRequest::read(&mut input, version).map_err(wire_failure)?;
    if input.remaining() != 0 {
        return Err(WireException::illegal_state(format!(
            "Message not fully read (request) for action [{}], available [{}]",
            search::ACTION_NAME,
            input.remaining() - 1
        )));
    }
    let response = run(node, &request).map_err(|e| from_es_exception(&e))?;
    let mut out = StreamOut::new();
    response.write(&mut out, version);
    Ok(out.into_bytes())
}

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// The search of a request, run as this node runs a REST search, and its
/// response in the wire form.
/// The search a SearchRequest asks for, run on this node, as SearchResponse
/// holds its response.
pub(crate) fn run(node: &Node, request: &SearchRequest) -> Result<search::SearchResponse, EsException> {
    // a sorted search's hits carry sort values the response does not write
    // yet
    if request.source.as_ref().is_some_and(|s| !s.sorts.is_empty()) {
        return Err(not_supported("the [sort] section of a search source"));
    }
    // nor the aggregations
    if request.source.as_ref().is_some_and(|s| s.aggregations.is_some()) {
        return Err(not_supported("the [aggregations] section of a search source"));
    }
    // nor a collapse's field and group values
    if request.source.as_ref().is_some_and(|s| s.collapse.is_some()) {
        return Err(not_supported("the [collapse] section of a search source"));
    }
    // nor the suggestions
    if request.source.as_ref().is_some_and(|s| s.suggest.is_some()) {
        return Err(not_supported("the [suggest] section of a search source"));
    }
    let explanations = Arc::new(std::sync::Mutex::new(Vec::new()));
    let failures = Arc::new(std::sync::Mutex::new(None));
    let slots = Slots { explanations: Some(explanations.clone()), failures: Some(failures.clone()), ..Slots::default() };
    let response = execute(node, request, slots)?;
    let alias = request.local_cluster_alias.as_deref();
    let mut response = response_of(node, &response.body, alias, false)?;
    // ExplainPhase: each explained hit's explanation, as the search made it
    for (place, e) in std::mem::take(&mut *explanations.lock().unwrap()) {
        let Some(hit) = response.hits.hits.get_mut(place) else {
            return Err(EsException::internal(format!("an explanation for hit {place} of {}", response.hits.hits.len())));
        };
        hit.explanation = Some(wire_explanation(&e));
    }
    // the shard failures as the search raised them: each one (the response
    // printed them grouped) with its exception's own class and fields
    if let Some(list) = failures.lock().unwrap().take() {
        response.shard_failures = list.into_iter().map(|(shard, index, e)| shard_failure(node, shard, &index, e, alias)).collect();
    }
    Ok(response)
}

/// A shard's failure as ShardSearchFailure holds it: its shard (on this
/// node, none when the shard has no active copy), the cause's message and
/// status, and the cause
fn shard_failure(node: &Node, shard: u32, index: &str, e: EsException, alias: Option<&str>) -> search::ShardFailure {
    wire_shard_failure(&node.local.id, index_uuid(node, index), shard, index, e, alias)
}

fn wire_shard_failure(node_id: &str, uuid: String, shard: u32, index: &str, mut e: EsException, alias: Option<&str>) -> search::ShardFailure {
    qualify(&mut e, alias);
    let node_id = (e.error_type != "no_shard_available_action_exception").then(|| node_id.to_string());
    search::ShardFailure {
        shard: Some(search::ShardTarget {
            node_id,
            index: index.to_string(),
            index_uuid: uuid,
            shard: shard as i32,
            cluster_alias: alias.map(str::to_string),
        }),
        reason: e.reason.clone(),
        status: es_index::errors::status_name(e.status).to_string(),
        cause: from_es_exception(&e),
    }
}

/// The search of one shard a node that joined this one asks for in its
/// query phase: its response, a sorted search's sort and sort values
/// (which the hits of the response then go without) and the shard's
/// aggregation results, unreduced
pub(crate) struct ShardRun {
    pub response: search::SearchResponse,
    pub sorted: Option<crate::sort::WireSorted>,
    pub aggs: Option<Vec<crate::aggs::ShardAgg>>,
    /// the Lucene doc id of each hit of the response
    pub docs: Vec<i32>,
    /// a collapsed search's groups (the hits of the response, in order)
    pub groups: Option<crate::collapse::WireGroups>,
    /// each rescorer's rescored documents (RescoreDocIds)
    pub rescored: Vec<(i32, Vec<i32>)>,
    /// the shard's suggestions, unreduced, when the search suggests
    pub suggest: Option<Vec<search::SuggestionResult>>,
    /// the hits of its completion options, each with its document, in the
    /// order of the options
    pub suggest_hits: Vec<(i32, search::SearchHit)>,
    /// the shard's scroll context, when the search keeps one
    pub scroll: Option<es_transport::search_phases::ContextId>,
}

/// What a shard's search for a joined node's query phase leaves for it
#[derive(Default)]
struct ShardSlots {
    sort: Arc<std::sync::Mutex<Option<crate::sort::WireSorted>>>,
    aggs: Arc<std::sync::Mutex<Option<Vec<crate::aggs::ShardAgg>>>>,
    docs: Arc<std::sync::Mutex<Option<Vec<i32>>>>,
    explanations: Arc<std::sync::Mutex<Vec<(usize, core_codec_lucene::explain::Explanation)>>>,
    groups: Arc<std::sync::Mutex<Option<crate::collapse::WireGroups>>>,
    rescored: Arc<std::sync::Mutex<Option<Vec<(i32, Vec<i32>)>>>>,
    suggest: Arc<std::sync::Mutex<Option<Vec<crate::suggest::ShardSuggestion>>>>,
}

impl ShardSlots {
    fn slots(&self, statistics: Option<Arc<SearcherStatistics>>, filtering: Option<Vec<String>>) -> Slots {
        Slots {
            sort: Some(self.sort.clone()),
            can_match: None,
            aggs: Some(self.aggs.clone()),
            docs: Some(self.docs.clone()),
            explanations: Some(self.explanations.clone()),
            groups: Some(self.groups.clone()),
            rescored: Some(self.rescored.clone()),
            suggest: Some(self.suggest.clone()),
            failures: None,
            shards: None,
            dfs: None,
            given: statistics,
            filtering,
            scroll: false,
            pit: None,
            shard_request_index: None,
        }
    }

    /// The shard's run, from its printed response and what the search
    /// left in the slots; `suggests`: the search asked for suggestions
    fn run(self, node: &Node, printed: &crate::http::Response, alias: Option<&str>, suggests: bool) -> Result<ShardRun, EsException> {
        let mut response = response_of(node, &printed.body, alias, true)?;
        // ExplainPhase: each explained hit's explanation, as the search made it
        for (place, e) in std::mem::take(&mut *self.explanations.lock().unwrap()) {
            let Some(hit) = response.hits.hits.get_mut(place) else {
                return Err(EsException::internal(format!("an explanation for hit {place} of {}", response.hits.hits.len())));
            };
            hit.explanation = Some(wire_explanation(&e));
        }
        let sorted = self.sort.lock().unwrap().take();
        let aggs = self.aggs.lock().unwrap().take();
        let docs = self.docs.lock().unwrap().take().unwrap_or_default();
        if docs.len() != response.hits.hits.len() {
            return Err(EsException::internal(format!("{} doc ids for {} hits", docs.len(), response.hits.hits.len())));
        }
        let groups = self.groups.lock().unwrap().take();
        if let Some(g) = &groups {
            if g.keys.len() != response.hits.hits.len() || g.sorted.hits.len() != g.keys.len() {
                return Err(EsException::internal(format!("{} groups for {} hits", g.keys.len(), response.hits.hits.len())));
            }
        }
        let rescored = self.rescored.lock().unwrap().take().unwrap_or_default();
        let suggest = match self.suggest.lock().unwrap().take() {
            Some(list) if suggests => Some(crate::suggest::wire_suggestions(list)),
            _ => None,
        };
        let suggest_hits = match &suggest {
            Some(list) => completion_hits(&printed.body, list)?,
            None => Vec::new(),
        };
        let scroll = scroll_context_of(&printed.body)?;
        Ok(ShardRun { response, sorted, aggs, docs, groups, rescored, suggest, suggest_hits, scroll })
    }
}

/// The scroll context a search of one shard opened or continued, as its
/// response's scroll id names it
fn scroll_context_of(body: &str) -> Result<Option<es_transport::search_phases::ContextId>, EsException> {
    if !body.contains("\"_scroll_id\"") {
        return Ok(None);
    }
    let top: RawMap = serde_json::from_str(body).map_err(internal)?;
    let Some(raw) = top.get("_scroll_id") else { return Ok(None) };
    let id: String = serde_json::from_str(raw.get()).map_err(internal)?;
    let parsed = crate::scroll::parse_scroll_id(&id)?;
    match parsed.contexts.as_slice() {
        [c] => Ok(Some(es_transport::search_phases::ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: None })),
        list => Err(internal(format!("a search of one shard kept {} scroll contexts", list.len()))),
    }
}

/// A shard's search for a joined node's query phase; `filtering`: the
/// aliases its index was reached through, when their filters apply. A
/// search with a scroll keeps the shard's scroll context, which the
/// response's scroll id names
pub(crate) fn run_shard(
    node: &Node,
    request: &SearchRequest,
    statistics: Option<Arc<SearcherStatistics>>,
    filtering: Option<Vec<String>>,
    pit: Option<(String, Option<i64>)>,
    shard_request_index: usize,
) -> Result<ShardRun, EsException> {
    let holders = ShardSlots::default();
    let mut slots = holders.slots(statistics, filtering);
    slots.scroll = request.scroll.is_some();
    slots.pit = pit;
    slots.shard_request_index = Some(shard_request_index);
    let printed = execute(node, request, slots)?;
    let suggests = request.source.as_ref().is_some_and(|s| s.suggest.is_some());
    holders.run(node, &printed, request.local_cluster_alias.as_deref(), suggests)
}

/// The next round of a shard's scroll context for a joined node's query
/// phase (SearchService.executeQueryPhase of an InternalScrollSearchRequest),
/// its keep alive renewed
pub(crate) fn run_shard_round(
    node: &Node,
    context: &es_transport::search_phases::ContextId,
    keep_alive_ms: Option<i64>,
    alias: Option<&str>,
    suggests: bool,
) -> Result<ShardRun, EsException> {
    let holders = ShardSlots::default();
    let slots = holders.slots(None, None);
    let printed = node
        .shard_scroll_round(&context.session_id, context.id, keep_alive_ms, |params| {
            // the statistics and filtering the opening search had stay
            let (given, filtering) = (params.given_statistics.take(), params.wire_filtering.take());
            apply_slots(params, Slots { given, filtering, ..slots });
        })
        .map_err(|mut e| {
            qualify(&mut e, alias);
            e
        })?;
    holders.run(node, &printed, alias, suggests)
}

/// The hits of a shard's completion options as its search printed them in
/// its suggest section (each option's text and contexts around the hit's
/// own fields), with the options' documents, in order
fn completion_hits(body: &str, suggestions: &[search::SuggestionResult]) -> Result<Vec<(i32, search::SearchHit)>, EsException> {
    let completions: Vec<&search::SuggestionResult> =
        suggestions.iter().filter(|s| matches!(s.kind, search::SuggestionKind::Completion { .. })).collect();
    if completions.is_empty() {
        return Ok(Vec::new());
    }
    let top: RawMap = serde_json::from_str(body).map_err(internal)?;
    let suggest = raw_map(top.get("suggest").ok_or_else(|| internal("no suggest section"))?)?;
    let mut out = Vec::new();
    for s in completions {
        let raw = suggest
            .get(&s.name)
            .or_else(|| suggest.get(&format!("completion#{}", s.name)))
            .ok_or_else(|| internal(format!("no suggestion [{}]", s.name)))?;
        let entries: Vec<Box<RawValue>> = serde_json::from_str(raw.get()).map_err(internal)?;
        let mut options = Vec::new();
        for e in &entries {
            if let Some(list) = raw_map(e)?.get("options") {
                options.extend(serde_json::from_str::<Vec<Box<RawValue>>>(list.get()).map_err(internal)?);
            }
        }
        let docs: Vec<i32> = s.entries.iter().flat_map(|e| e.options.iter().map(|o| o.doc)).collect();
        if docs.len() != options.len() {
            return Err(internal(format!("{} printed options for the {} of suggestion [{}]", options.len(), docs.len(), s.name)));
        }
        for (doc, raw) in docs.into_iter().zip(&options) {
            let mut map = raw_map(raw)?;
            map.remove("text");
            map.remove("contexts");
            out.push((doc, parse_hit_map(map, false)?.0));
        }
    }
    Ok(out)
}

/// Whether the search can match on the one shard it names (the can-match
/// phase of a node that joined this one)
pub(crate) fn can_match(node: &Node, request: &SearchRequest) -> Result<crate::sort::CanMatch, EsException> {
    let slot = Arc::new(std::sync::Mutex::new(None));
    execute(node, request, Slots { can_match: Some(slot.clone()), ..Slots::default() })?;
    let can_match = slot.lock().unwrap().take();
    Ok(can_match.unwrap_or((true, None)))
}

/// The DFS phase of the one shard the search names: the statistics its
/// queries read and the shard's document count
pub(crate) fn dfs_shard(node: &Node, request: &SearchRequest, filtering: Option<Vec<String>>) -> Result<(SearcherStatistics, i32), EsException> {
    let slot = Arc::new(std::sync::Mutex::new(None));
    execute(node, request, Slots { dfs: Some(slot.clone()), filtering, ..Slots::default() })?;
    let dfs = slot.lock().unwrap().take();
    dfs.ok_or_else(|| EsException::internal("the search gathered no statistics"))
}

/// A shard of a search_shards request: its index and number, whether a
/// copy of it is active, whether the query can match there, and whether
/// the request reached its index through a filtering alias
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WireShard {
    pub index: String,
    pub shard: u32,
    pub available: bool,
    pub can_match: bool,
    pub filtered: bool,
}

/// The shards a search request resolves to, as search_shards lists them
pub(crate) fn resolve_shards(node: &Node, request: &SearchRequest) -> Result<Vec<WireShard>, EsException> {
    let slot = Arc::new(std::sync::Mutex::new(None));
    execute(node, request, Slots { shards: Some(slot.clone()), ..Slots::default() })?;
    let shards = slot.lock().unwrap().take();
    shards.ok_or_else(|| EsException::internal("the search resolved no shards"))
}

/// Where a search of one shard leaves what a phase of a joined node needs
#[derive(Default)]
struct Slots {
    sort: Option<Arc<std::sync::Mutex<Option<crate::sort::WireSorted>>>>,
    can_match: Option<Arc<std::sync::Mutex<Option<crate::sort::CanMatch>>>>,
    aggs: Option<Arc<std::sync::Mutex<Option<Vec<crate::aggs::ShardAgg>>>>>,
    docs: Option<Arc<std::sync::Mutex<Option<Vec<i32>>>>>,
    explanations: Option<Arc<std::sync::Mutex<Vec<(usize, core_codec_lucene::explain::Explanation)>>>>,
    groups: Option<Arc<std::sync::Mutex<Option<crate::collapse::WireGroups>>>>,
    rescored: Option<Arc<std::sync::Mutex<Option<Vec<(i32, Vec<i32>)>>>>>,
    suggest: Option<Arc<std::sync::Mutex<Option<Vec<crate::suggest::ShardSuggestion>>>>>,
    failures: Option<Arc<std::sync::Mutex<Option<Vec<(u32, String, EsException)>>>>>,
    shards: Option<Arc<std::sync::Mutex<Option<Vec<WireShard>>>>>,
    dfs: Option<Arc<std::sync::Mutex<Option<(SearcherStatistics, i32)>>>>,
    given: Option<Arc<SearcherStatistics>>,
    filtering: Option<Vec<String>>,
    /// the search may open a scroll (a joined node's query phase)
    scroll: bool,
    /// a joined node's query phase over a point in time: the id of the
    /// shard's context and the keep alive the search gives it
    pit: Option<(String, Option<i64>)>,
    /// a joined node's query phase: the shard's index among the
    /// coordinator's shards
    shard_request_index: Option<usize>,
}

/// The slots of a search, in its parameters
fn apply_slots(params: &mut crate::search_params::SearchParams, slots: Slots) {
    params.wire_sort = slots.sort;
    params.wire_can_match = slots.can_match;
    params.wire_aggs = slots.aggs;
    params.wire_docs = slots.docs;
    params.wire_explanations = slots.explanations;
    params.wire_groups = slots.groups;
    params.wire_rescored = slots.rescored;
    params.wire_suggest = slots.suggest;
    params.wire_failures = slots.failures;
    params.wire_shards = slots.shards;
    params.wire_dfs = slots.dfs;
    params.given_statistics = slots.given;
    params.wire_filtering = slots.filtering;
}

/// An explanation in its wire form: its value's Number type kept (an int
/// value goes as a long, as writeExplanationValue writes any other Number)
fn wire_explanation(e: &core_codec_lucene::explain::Explanation) -> search::Explanation {
    use core_codec_lucene::explain::ExplValue;
    let value = match e.value {
        ExplValue::Float(v) => search::ExplanationValue::Float(v),
        ExplValue::Double(v) => search::ExplanationValue::Double(v),
        ExplValue::Long(v) => search::ExplanationValue::Long(v),
        ExplValue::Int(v) => search::ExplanationValue::Long(i64::from(v)),
    };
    search::Explanation {
        matched: e.matched,
        description: e.description.clone(),
        details: e.details.iter().map(wire_explanation).collect(),
        value,
    }
}

/// The search of a request, run as this node runs a REST search
fn execute(node: &Node, request: &SearchRequest, slots: Slots) -> Result<crate::http::Response, EsException> {
    if request.scroll.is_some() && !slots.scroll {
        return Err(not_supported("a scroll search"));
    }
    if !request.wait_for_checkpoints.is_empty() {
        return Err(not_supported("wait_for_checkpoints"));
    }
    if request.project_routing.is_some() {
        return Err(not_supported("project routing"));
    }
    let o = &request.indices_options;
    if o.resolve_views || o.resolve_datasets || o.resolve_cross_project {
        return Err(not_supported("the views, datasets and cross-project modes of indices options"));
    }
    if request.source.as_ref().is_some_and(|s| s.pit.is_some()) && slots.pit.is_none() {
        return Err(not_supported("a point in time"));
    }
    let body = match (&request.source, &slots.pit) {
        (Some(source), Some((id, keep_alive))) => {
            let mut json = source_json(source)?;
            let mut pit = Map::new();
            pit.insert("id".into(), Value::String(id.clone()));
            if let Some(ms) = keep_alive {
                pit.insert("keep_alive".into(), Value::String(format!("{ms}ms")));
            }
            if let Value::Object(o) = &mut json {
                o.insert("pit".into(), Value::Object(pit));
            }
            json.to_string()
        }
        (Some(source), None) => source_json(source)?.to_string(),
        (None, _) => String::new(),
    };
    let index = (!request.indices.is_empty()).then(|| request.indices.join(","));
    // the indices as the route binds them (a name the path could not hold
    // as it is, a date math one, goes in as a parameter)
    let path_params: Vec<(&str, &str)> = index.as_deref().map(|i| vec![("index", i)]).unwrap_or_default();
    let mut req = RestRequest::internal("POST", "/_search", &path_params, (!body.is_empty()).then_some(body), "transport");
    // a coordinating cluster's user request: no system index access
    req.origin = None;
    let mut params = crate::search_params::read_search_params(&req)?;
    req.finish_prepare()?;
    params.internal = true;
    params.shard_targets = true;
    // the scores of the named queries go back with each hit; the
    // coordinator prints them if its request asks
    params.named_queries_score = true;
    params.scroll = request.scroll.map(|t| t.millis());
    // a point in time's shard: its context id answers, not the response's
    params.hide_pit_id = slots.pit.is_some();
    params.shard_request_index = slots.shard_request_index;
    apply_slots(&mut params, slots);
    params.dfs = request.search_type == search::DFS_QUERY_THEN_FETCH;
    params.routing = request.routing.clone();
    params.routing_from_slice = request.routing_from_slice;
    params.preference = request.preference.clone();
    params.request_cache = request.request_cache;
    params.batched_reduce_size = Some(request.batched_reduce_size);
    params.pre_filter_shard_size = request.pre_filter_shard_size;
    params.allow_partial_search_results = request.allow_partial_search_results;
    params.force_synthetic_source = request.force_synthetic_source;
    params.indices_options = Some(crate::indices_options::IndicesOptions {
        ignore_unavailable: o.ignore_unavailable,
        match_open: o.match_open,
        match_closed: o.match_closed,
        include_hidden: o.include_hidden,
        allow_no_indices: o.allow_no_indices,
        allow_alias_to_multiple_indices: o.allow_alias_to_multiple_indices,
        allow_closed_indices: o.allow_closed_indices,
        allow_selectors: o.allow_selectors,
        include_failure_indices: o.include_failure_indices,
        ignore_throttled: o.ignore_throttled,
        ignore_aliases: o.ignore_aliases,
    });
    let alias = request.local_cluster_alias.as_deref();
    node.run_search_or_count(&req, true, index, params, Instant::now()).map_err(|mut e| {
        qualify(&mut e, alias);
        e
    })
}

/// A shard's QueryShardException names the index of its
/// SearchExecutionContext, getFullyQualifiedIndex: the coordinator's alias
/// for this cluster before its name.
fn qualify(e: &mut EsException, alias: Option<&str>) {
    let Some(alias) = alias.filter(|a| !a.is_empty()) else { return };
    if e.error_type == "query_shard_exception" {
        for (k, values) in e.metadata.iter_mut() {
            if k == "index" {
                for v in values.iter_mut() {
                    *v = format!("{alias}:{v}");
                }
            }
        }
    }
    if let Some(c) = e.caused_by.as_deref_mut() {
        qualify(c, Some(alias));
    }
    for x in e.root_causes.iter_mut().chain(e.suppressed.iter_mut()) {
        qualify(x, Some(alias));
    }
}

/// A generic value as JSON (XContentBuilder.value of the Java object;
/// a BytesRef as its string, maybeConvertToString).
pub(crate) fn generic_json(v: &Generic) -> Result<Value, EsException> {
    Ok(match v {
        Generic::Null => Value::Null,
        Generic::String(s) | Generic::Text(s) => Value::String(s.clone()),
        Generic::BytesRef(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        Generic::Int(i) => Value::from(*i),
        Generic::Long(l) => Value::from(*l),
        Generic::Short(s) => Value::from(*s),
        Generic::Byte(b) => Value::from(*b),
        // Float.toString's digits
        Generic::Float(f) => float_json(format!("{f}").parse::<f64>().unwrap_or(f64::NAN)),
        Generic::Double(d) => float_json(*d),
        Generic::Bool(b) => Value::Bool(*b),
        Generic::List(values) | Generic::Array(values) => Value::Array(values.iter().map(generic_json).collect::<Result<_, _>>()?),
        Generic::Map { entries, .. } => {
            let mut m = Map::new();
            for (k, v) in entries {
                let key = match k {
                    Generic::String(s) => s.clone(),
                    other => return Err(not_supported(&format!("a map key of {other:?}"))),
                };
                m.insert(key, generic_json(v)?);
            }
            Value::Object(m)
        }
        other => return Err(not_supported(&format!("the value {other:?} in a search source"))),
    })
}

fn float_json(f: f64) -> Value {
    serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)
}

/// boostAndQueryNameToXContent, or printBoostAndQueryName (`always`)
fn boost_and_name(q: &Query, m: &mut Map<String, Value>, always: bool) {
    if always || q.boost != 1.0 {
        m.insert("boost".into(), generic_json(&Generic::Float(q.boost)).unwrap_or(Value::Null));
    }
    if let Some(name) = &q.name {
        m.insert("_name".into(), Value::String(name.clone()));
    }
}

fn wrap(name: &str, inner: Value) -> Value {
    let mut m = Map::new();
    m.insert(name.into(), inner);
    Value::Object(m)
}

/// Script.toXContent: the stored id, or the source (a JSON source as
/// itself, by its content_type option), the language, the options and
/// params unless empty
fn script_json(s: &es_transport::update::Script) -> Result<Value, EsException> {
    let mut o = Map::new();
    let options = match &s.options {
        Generic::Map { entries, .. } => entries.clone(),
        _ => Vec::new(),
    };
    let json_source = options.iter().any(|(k, v)| {
        matches!((k, v), (Generic::String(k), Generic::String(v)) if k == "content_type" && v == "application/json")
    });
    if s.script_type == es_transport::update::SCRIPT_STORED {
        o.insert("id".into(), Value::String(s.id_or_code.clone()));
    } else if json_source {
        o.insert("source".into(), serde_json::from_str(&s.id_or_code).unwrap_or_else(|_| Value::String(s.id_or_code.clone())));
    } else {
        o.insert("source".into(), Value::String(s.id_or_code.clone()));
    }
    if let Some(lang) = &s.lang {
        o.insert("lang".into(), Value::String(lang.clone()));
    }
    if !options.is_empty() {
        o.insert("options".into(), generic_json(&s.options)?);
    }
    if matches!(&s.params, Generic::Map { entries, .. } if !entries.is_empty()) {
        o.insert("params".into(), generic_json(&s.params)?);
    }
    Ok(Value::Object(o))
}

/// CollapseBuilder.toXContent: the field, the group searches at once when
/// set, the inner hits (one as an object, more as an array)
fn collapse_json(c: &search::Collapse) -> Result<Value, EsException> {
    let mut m = Map::new();
    m.insert("field".into(), Value::String(c.field.clone()));
    if c.max_concurrent_group_requests > 0 {
        m.insert("max_concurrent_group_searches".into(), Value::from(c.max_concurrent_group_requests));
    }
    match c.inner_hits.as_slice() {
        [] => {}
        [one] => {
            m.insert("inner_hits".into(), inner_hit_json(one)?);
        }
        more => {
            m.insert("inner_hits".into(), Value::Array(more.iter().map(inner_hit_json).collect::<Result<_, _>>()?));
        }
    }
    Ok(Value::Object(m))
}

/// InnerHitBuilder.toXContent: each option that is not its default
fn inner_hit_json(h: &search::InnerHit) -> Result<Value, EsException> {
    let mut o = Map::new();
    if let Some(name) = &h.name {
        o.insert("name".into(), Value::String(name.clone()));
    }
    if h.ignore_unmapped {
        o.insert("ignore_unmapped".into(), Value::Bool(true));
    }
    if h.from != 0 {
        o.insert("from".into(), Value::from(h.from));
    }
    if h.size != 3 {
        o.insert("size".into(), Value::from(h.size));
    }
    for (key, set) in [("version", h.version), ("seq_no_primary_term", h.seq_no_primary_term), ("explain", h.explain), ("track_scores", h.track_scores)] {
        if set {
            o.insert(key.into(), Value::Bool(true));
        }
    }
    if let Some(f) = &h.fetch_source {
        o.insert("_source".into(), fetch_source_json(f)?);
    }
    if let Some(sf) = &h.stored_fields {
        o.insert("stored_fields".into(), stored_fields_json(sf));
    }
    if let Some(fields) = &h.docvalue_fields {
        o.insert("docvalue_fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
    }
    if let Some(fields) = &h.fetch_fields {
        o.insert("fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
    }
    if let Some(fields) = &h.script_fields {
        o.insert("script_fields".into(), script_fields_json(fields)?);
    }
    if let Some(sorts) = &h.sorts {
        o.insert("sort".into(), Value::Array(sorts.iter().map(sort_json).collect::<Result<_, _>>()?));
    }
    if let Some(hl) = &h.highlight {
        o.insert("highlight".into(), highlight_json(hl)?);
    }
    if let Some(c) = &h.collapse {
        o.insert("collapse".into(), collapse_json(c)?);
    }
    Ok(Value::Object(o))
}

/// CompletionSuggestionBuilder.innerToXContent: the fuzzy and regex
/// options, skip_duplicates when set, the contexts as their raw JSON
fn completion_json(c: &search::CompletionSuggestionOptions, t: &mut Map<String, Value>) -> Result<(), EsException> {
    if let Some(f) = &c.fuzzy {
        let mut o = Map::new();
        o.insert("fuzziness".into(), Value::from(f.edit_distance));
        o.insert("transpositions".into(), Value::from(f.transpositions));
        o.insert("min_length".into(), Value::from(f.min_length));
        o.insert("prefix_length".into(), Value::from(f.prefix_length));
        o.insert("unicode_aware".into(), Value::from(f.unicode_aware));
        o.insert("max_determinized_states".into(), Value::from(f.max_determinized_states));
        t.insert("fuzzy".into(), Value::Object(o));
    }
    if let Some((flags, states)) = c.regex {
        let mut o = Map::new();
        o.insert("flags_value".into(), Value::from(flags));
        o.insert("max_determinized_states".into(), Value::from(states));
        t.insert("regex".into(), Value::Object(o));
    }
    if c.skip_duplicates {
        t.insert("skip_duplicates".into(), Value::from(true));
    }
    if let Some(bytes) = &c.contexts {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| internal(format!("a completion suggestion's contexts: {e}")))?;
        t.insert("contexts".into(), v);
    }
    Ok(())
}

/// PhraseSuggestionBuilder.innerToXContent (a collate query is never
/// read off the wire here)
fn phrase_json(p: &search::PhraseSuggestionOptions, t: &mut Map<String, Value>) -> Result<(), EsException> {
    let float = |f: f32| generic_json(&Generic::Float(f));
    t.insert("real_word_error_likelihood".into(), float(p.real_word_error_likelihood)?);
    t.insert("confidence".into(), float(p.confidence)?);
    t.insert("separator".into(), Value::from(p.separator.as_str()));
    t.insert("max_errors".into(), float(p.max_errors)?);
    if let Some(g) = p.gram_size {
        t.insert("gram_size".into(), Value::from(g));
    }
    t.insert("force_unigrams".into(), Value::from(p.force_unigrams));
    t.insert("token_limit".into(), Value::from(p.token_limit));
    if !p.generators.is_empty() {
        let mut gens = Vec::new();
        for g in &p.generators {
            // DirectCandidateGeneratorBuilder.toXContent: each option set
            let mut o = Map::new();
            o.insert("field".into(), Value::from(g.field.as_str()));
            let put_f = |o: &mut Map<String, Value>, k: &str, v: Option<f32>| -> Result<(), EsException> {
                if let Some(v) = v {
                    o.insert(k.into(), float(v)?);
                }
                Ok(())
            };
            put_f(&mut o, "accuracy", g.accuracy)?;
            let put_i = |o: &mut Map<String, Value>, k: &str, v: Option<i32>| {
                if let Some(v) = v {
                    o.insert(k.into(), Value::from(v));
                }
            };
            put_i(&mut o, "max_edits", g.max_edits);
            put_i(&mut o, "max_inspections", g.max_inspections);
            put_f(&mut o, "max_term_freq", g.max_term_freq)?;
            put_i(&mut o, "min_word_length", g.min_word_length);
            put_f(&mut o, "min_doc_freq", g.min_doc_freq)?;
            let put_s = |o: &mut Map<String, Value>, k: &str, v: &Option<String>| {
                if let Some(v) = v {
                    o.insert(k.into(), Value::from(v.as_str()));
                }
            };
            put_s(&mut o, "pre_filter", &g.pre_filter);
            put_i(&mut o, "prefix_length", g.prefix_length);
            put_s(&mut o, "post_filter", &g.post_filter);
            put_s(&mut o, "suggest_mode", &g.suggest_mode);
            put_i(&mut o, "size", g.size);
            put_s(&mut o, "sort", &g.sort);
            put_s(&mut o, "string_distance", &g.string_distance);
            gens.push(Value::Object(o));
        }
        t.insert("direct_generator".into(), Value::Array(gens));
    }
    if let Some(model) = p.model {
        let (name, params) = match model {
            search::SmoothingModel::StupidBackoff { discount } => ("stupid_backoff", vec![("discount", discount)]),
            search::SmoothingModel::Laplace { alpha } => ("laplace", vec![("alpha", alpha)]),
            search::SmoothingModel::Linear { trigram, bigram, unigram } => {
                ("linear", vec![("trigram_lambda", trigram), ("bigram_lambda", bigram), ("unigram_lambda", unigram)])
            }
        };
        let mut inner = Map::new();
        for (k, v) in params {
            inner.insert(k.into(), generic_json(&Generic::Double(v))?);
        }
        let mut s = Map::new();
        s.insert(name.into(), Value::Object(inner));
        t.insert("smoothing".into(), Value::Object(s));
    }
    if let Some(pre) = &p.pre_tag {
        let mut h = Map::new();
        h.insert("pre_tag".into(), Value::from(pre.as_str()));
        h.insert("post_tag".into(), p.post_tag.as_deref().map(Value::from).unwrap_or(Value::Null));
        t.insert("highlight".into(), Value::Object(h));
    }
    Ok(())
}

/// RescorerBuilder.toXContent: the window size when given, then the
/// SuggestBuilder.toXContent: the global text, then each suggestion
/// under its name, its suggester's options under the suggester's name
fn suggest_json(s: &search::Suggest) -> Result<Value, EsException> {
    let mut m = Map::new();
    if let Some(t) = &s.global_text {
        m.insert("text".into(), Value::from(t.as_str()));
    }
    for (name, b) in &s.suggestions {
        let mut o = Map::new();
        for (key, v) in [("text", &b.text), ("prefix", &b.prefix), ("regex", &b.regex)] {
            if let Some(v) = v {
                o.insert(key.into(), Value::from(v.as_str()));
            }
        }
        let mut t = Map::new();
        if let Some(a) = &b.analyzer {
            t.insert("analyzer".into(), Value::from(a.as_str()));
        }
        t.insert("field".into(), Value::from(b.field.as_str()));
        if let Some(size) = b.size {
            t.insert("size".into(), Value::from(size));
        }
        if let Some(shard_size) = b.shard_size {
            t.insert("shard_size".into(), Value::from(shard_size));
        }
        let term = match &b.options {
            search::SuggesterOptions::Term(term) => term,
            search::SuggesterOptions::Phrase(p) => {
                phrase_json(p, &mut t)?;
                o.insert("phrase".into(), Value::Object(t));
                m.insert(name.clone(), Value::Object(o));
                continue;
            }
            search::SuggesterOptions::Completion(c) => {
                completion_json(c, &mut t)?;
                o.insert("completion".into(), Value::Object(t));
                m.insert(name.clone(), Value::Object(o));
                continue;
            }
        };
        t.insert("suggest_mode".into(), Value::from(search::SUGGEST_MODES[term.suggest_mode]));
        t.insert("accuracy".into(), generic_json(&Generic::Float(term.accuracy))?);
        t.insert("sort".into(), Value::from(search::SUGGEST_SORTS[term.sort]));
        t.insert("string_distance".into(), Value::from(search::STRING_DISTANCES[term.string_distance]));
        t.insert("max_edits".into(), Value::from(term.max_edits));
        t.insert("max_inspections".into(), Value::from(term.max_inspections));
        t.insert("max_term_freq".into(), generic_json(&Generic::Float(term.max_term_freq))?);
        t.insert("prefix_length".into(), Value::from(term.prefix_length));
        t.insert("min_word_length".into(), Value::from(term.min_word_length));
        t.insert("min_doc_freq".into(), generic_json(&Generic::Float(term.min_doc_freq))?);
        o.insert("term".into(), Value::Object(t));
        m.insert(name.clone(), Value::Object(o));
    }
    Ok(Value::Object(m))
}

/// rescorer under its name
fn rescorer_json(r: &search::Rescorer) -> Result<Value, EsException> {
    let mut m = Map::new();
    if let Some(w) = r.window_size {
        m.insert("window_size".into(), Value::from(w));
    }
    match &r.kind {
        search::RescorerKind::Query { query, score_mode, rescore_query_weight, query_weight } => {
            let mut o = Map::new();
            o.insert("rescore_query".into(), query_json(query)?);
            o.insert("query_weight".into(), generic_json(&Generic::Float(*query_weight))?);
            o.insert("rescore_query_weight".into(), generic_json(&Generic::Float(*rescore_query_weight))?);
            o.insert("score_mode".into(), Value::String(search::RESCORE_MODES[*score_mode].into()));
            m.insert("query".into(), Value::Object(o));
        }
        search::RescorerKind::Script(s) => {
            m.insert("script".into(), wrap("script", script_json(s)?));
        }
    }
    Ok(Value::Object(m))
}

/// SearchSourceBuilder.ScriptField.toXContent, each under its name
fn script_fields_json(fields: &[search::ScriptField]) -> Result<Value, EsException> {
    let mut m = Map::new();
    for f in fields {
        let mut o = Map::new();
        o.insert("script".into(), script_json(&f.script)?);
        o.insert("ignore_failure".into(), Value::Bool(f.ignore_failure));
        m.insert(f.name.clone(), Value::Object(o));
    }
    Ok(Value::Object(m))
}

/// A query builder's toXContent.
fn query_json(q: &Query) -> Result<Value, EsException> {
    let mut m = Map::new();
    let inner = match &q.kind {
        QueryKind::Foreign(f) => return Ok(f.json.clone()),
        QueryKind::MatchAll => {
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
        QueryKind::MatchNone { rewrite_reason } => {
            if let Some(r) = rewrite_reason {
                m.insert("rewrite_reason".into(), Value::String(r.clone()));
            }
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
        QueryKind::Match(mq) => {
            m.insert("query".into(), generic_json(&mq.value)?);
            if mq.operator != 0 {
                m.insert("operator".into(), Value::String("AND".into()));
            }
            if let Some(a) = &mq.analyzer {
                m.insert("analyzer".into(), Value::String(a.clone()));
            }
            if let Some((text, bounds)) = &mq.fuzziness {
                let text = match bounds {
                    Some((low, high)) => format!("AUTO:{low},{high}"),
                    None => text.clone(),
                };
                m.insert("fuzziness".into(), Value::String(text));
            }
            if mq.prefix_length != 0 {
                m.insert("prefix_length".into(), Value::from(mq.prefix_length));
            }
            if mq.max_expansions != 50 {
                m.insert("max_expansions".into(), Value::from(mq.max_expansions));
            }
            if let Some(msm) = &mq.minimum_should_match {
                m.insert("minimum_should_match".into(), Value::String(msm.clone()));
            }
            if let Some(r) = &mq.fuzzy_rewrite {
                m.insert("fuzzy_rewrite".into(), Value::String(r.clone()));
            }
            if !mq.fuzzy_transpositions {
                m.insert("fuzzy_transpositions".into(), Value::Bool(false));
            }
            if mq.lenient {
                m.insert("lenient".into(), Value::Bool(true));
            }
            if mq.zero_terms_query != 0 {
                let option = ["NONE", "ALL", "NULL"][mq.zero_terms_query as usize];
                m.insert("zero_terms_query".into(), Value::String(option.into()));
            }
            if !mq.auto_generate_synonyms_phrase_query {
                m.insert("auto_generate_synonyms_phrase_query".into(), Value::Bool(false));
            }
            boost_and_name(q, &mut m, false);
            wrap(&mq.field, Value::Object(m))
        }
        QueryKind::Term { field, value, case_insensitive } => {
            m.insert("value".into(), generic_json(value)?);
            if *case_insensitive {
                m.insert("case_insensitive".into(), Value::Bool(true));
            }
            boost_and_name(q, &mut m, false);
            wrap(field, Value::Object(m))
        }
        QueryKind::Terms { field, values } => {
            m.insert(field.clone(), Value::Array(values.iter().map(generic_json).collect::<Result<_, _>>()?));
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
        QueryKind::Range(r) => {
            if r.from != Generic::Null {
                m.insert(if r.include_lower { "gte" } else { "gt" }.into(), generic_json(&r.from)?);
            }
            if r.to != Generic::Null {
                m.insert(if r.include_upper { "lte" } else { "lt" }.into(), generic_json(&r.to)?);
            }
            if let Some(z) = &r.time_zone {
                m.insert("time_zone".into(), Value::String(z.clone()));
            }
            if let Some(f) = r.format.as_ref().filter(|f| !f.trim().is_empty()) {
                m.insert("format".into(), Value::String(f.clone()));
            }
            if let Some(rel) = &r.relation {
                m.insert("relation".into(), Value::String(rel.clone()));
            }
            boost_and_name(q, &mut m, true);
            wrap(&r.field, Value::Object(m))
        }
        QueryKind::Bool(b) => {
            for (key, clauses) in [("must", &b.must), ("filter", &b.filter), ("must_not", &b.must_not), ("should", &b.should)] {
                if !clauses.is_empty() {
                    m.insert(key.into(), Value::Array(clauses.iter().map(query_json).collect::<Result<_, _>>()?));
                }
            }
            if !b.adjust_pure_negative {
                m.insert("adjust_pure_negative".into(), Value::Bool(false));
            }
            if let Some(msm) = &b.minimum_should_match {
                m.insert("minimum_should_match".into(), Value::String(msm.clone()));
            }
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
        QueryKind::Exists { field } => {
            m.insert("field".into(), Value::String(field.clone()));
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
        QueryKind::Ids { ids } => {
            m.insert("values".into(), Value::Array(ids.iter().map(|i| Value::String(i.clone())).collect()));
            boost_and_name(q, &mut m, true);
            Value::Object(m)
        }
    };
    Ok(wrap(q.kind.name(), inner))
}

fn field_and_format_json(f: &search::FieldAndFormat) -> Value {
    let mut m = Map::new();
    m.insert("field".into(), Value::String(f.field.clone()));
    if let Some(format) = &f.format {
        m.insert("format".into(), Value::String(format.clone()));
    }
    if let Some(u) = f.include_unmapped {
        m.insert("include_unmapped".into(), Value::Bool(u));
    }
    Value::Object(m)
}

/// SearchSourceBuilder.innerToXContent of the parts the wire form holds.
fn source_json(s: &SearchSource) -> Result<Value, EsException> {
    if s.skip_inner_hits {
        return Err(not_supported("skipping inner hits"));
    }
    let mut m = Map::new();
    if s.from != -1 {
        m.insert("from".into(), Value::from(s.from));
    }
    if s.size != -1 {
        m.insert("size".into(), Value::from(s.size));
    }
    if let Some(t) = &s.timeout {
        m.insert("timeout".into(), Value::String(t.string_rep()));
    }
    if s.terminate_after != 0 {
        m.insert("terminate_after".into(), Value::from(s.terminate_after));
    }
    if let Some(q) = &s.query {
        m.insert("query".into(), query_json(q)?);
    }
    if let Some(q) = &s.post_filter {
        m.insert("post_filter".into(), query_json(q)?);
    }
    if let Some(score) = s.min_score {
        m.insert("min_score".into(), generic_json(&Generic::Float(score))?);
    }
    if let Some(v) = s.version {
        m.insert("version".into(), Value::Bool(v));
    }
    if let Some(v) = s.seq_no_primary_term {
        m.insert("seq_no_primary_term".into(), Value::Bool(v));
    }
    if let Some(e) = s.explain {
        m.insert("explain".into(), Value::Bool(e));
    }
    if let Some(f) = &s.fetch_source {
        m.insert("_source".into(), fetch_source_json(f)?);
    }
    if let Some(sf) = &s.stored_fields {
        m.insert("stored_fields".into(), stored_fields_json(sf));
    }
    if let Some(fields) = &s.docvalue_fields {
        m.insert("docvalue_fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
    }
    if let Some(fields) = &s.fetch_fields {
        m.insert("fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
    }
    if s.track_scores {
        m.insert("track_scores".into(), Value::Bool(true));
    }
    match s.track_total_hits_up_to {
        None => {}
        Some(i32::MAX) => {
            m.insert("track_total_hits".into(), Value::Bool(true));
        }
        Some(-1) => {
            m.insert("track_total_hits".into(), Value::Bool(false));
        }
        Some(n) => {
            m.insert("track_total_hits".into(), Value::from(n));
        }
    }
    if !s.index_boosts.is_empty() {
        let boosts = s.index_boosts.iter().map(|(i, b)| Ok(wrap(i, generic_json(&Generic::Float(*b))?))).collect::<Result<_, EsException>>()?;
        m.insert("indices_boost".into(), Value::Array(boosts));
    }
    if let Some(stats) = &s.stats {
        m.insert("stats".into(), Value::Array(stats.iter().map(|g| Value::String(g.clone())).collect()));
    }
    if !s.runtime_mappings.is_empty() {
        m.insert("runtime_mappings".into(), generic_json(&Generic::Map { linked: false, entries: s.runtime_mappings.clone() })?);
    }
    if !s.sorts.is_empty() {
        m.insert("sort".into(), Value::Array(s.sorts.iter().map(sort_json).collect::<Result<_, _>>()?));
    }
    if let Some(fields) = &s.script_fields {
        m.insert("script_fields".into(), script_fields_json(fields)?);
    }
    if let Some(c) = &s.collapse {
        m.insert("collapse".into(), collapse_json(c)?);
    }
    if let Some(suggest) = &s.suggest {
        m.insert("suggest".into(), suggest_json(suggest)?);
    }
    if let Some(rescorers) = &s.rescorers {
        m.insert("rescore".into(), Value::Array(rescorers.iter().map(rescorer_json).collect::<Result<_, _>>()?));
    }
    if let Some(values) = &s.search_after {
        m.insert("search_after".into(), Value::Array(values.iter().map(generic_json).collect::<Result<_, _>>()?));
    }
    if let Some(aggs) = &s.aggregations {
        m.insert("aggs".into(), aggs_json(aggs)?);
    }
    if let Some(h) = &s.highlight {
        m.insert("highlight".into(), highlight_json(h)?);
    }
    Ok(Value::Object(m))
}

/// HighlightBuilder.innerXContent: the common options, then the fields,
/// as an array of one-member objects when their order is explicit
fn highlight_json(h: &search::Highlight) -> Result<Value, EsException> {
    let mut m = highlight_options_json(&h.options)?;
    if !h.fields.is_empty() {
        let mut fields = Vec::with_capacity(h.fields.len());
        for f in &h.fields {
            let mut o = highlight_options_json(&f.options)?;
            if f.fragment_offset != -1 {
                o.insert("fragment_offset".into(), Value::from(f.fragment_offset));
            }
            if let Some(matched) = &f.matched_fields {
                o.insert("matched_fields".into(), Value::Array(matched.iter().map(|n| Value::String(n.clone())).collect()));
            }
            fields.push((f.name.clone(), Value::Object(o)));
        }
        let value = if h.use_explicit_field_order {
            Value::Array(fields.into_iter().map(|(name, o)| wrap(&name, o)).collect())
        } else {
            Value::Object(fields.into_iter().collect())
        };
        m.insert("fields".into(), value);
    }
    Ok(Value::Object(m))
}

/// AbstractHighlighterBuilder.commonOptionsToXContent
fn highlight_options_json(o: &search::HighlightOptions) -> Result<Map<String, Value>, EsException> {
    let strings = |v: &[String]| Value::Array(v.iter().map(|s| Value::String(s.clone())).collect());
    let mut m = Map::new();
    if let Some(t) = &o.pre_tags {
        m.insert("pre_tags".into(), strings(t));
    }
    if let Some(t) = &o.post_tags {
        m.insert("post_tags".into(), strings(t));
    }
    if let Some(v) = o.fragment_size {
        m.insert("fragment_size".into(), Value::from(v));
    }
    if let Some(v) = o.number_of_fragments {
        m.insert("number_of_fragments".into(), Value::from(v));
    }
    if let Some(v) = &o.encoder {
        m.insert("encoder".into(), Value::String(v.clone()));
    }
    if let Some(v) = &o.highlighter_type {
        m.insert("type".into(), Value::String(v.clone()));
    }
    if let Some(v) = &o.fragmenter {
        m.insert("fragmenter".into(), Value::String(v.clone()));
    }
    if let Some(q) = &o.highlight_query {
        m.insert("highlight_query".into(), query_json(q)?);
    }
    if let Some(order) = o.order {
        m.insert("order".into(), Value::String(["none", "score"][order].into()));
    }
    if let Some(v) = o.highlight_filter {
        m.insert("highlight_filter".into(), Value::Bool(v));
    }
    if let Some(b) = o.boundary_scanner_type {
        m.insert("boundary_scanner".into(), Value::String(["CHARS", "WORD", "SENTENCE"][b].into()));
    }
    if let Some(v) = o.boundary_max_scan {
        m.insert("boundary_max_scan".into(), Value::from(v));
    }
    if let Some(v) = &o.boundary_chars {
        m.insert("boundary_chars".into(), Value::String(v.clone()));
    }
    if let Some(v) = &o.boundary_scanner_locale {
        m.insert("boundary_scanner_locale".into(), Value::String(v.clone()));
    }
    if let Some(options) = &o.options {
        if !matches!(options, Generic::Map { entries, .. } if entries.is_empty()) {
            m.insert("options".into(), generic_json(options)?);
        }
    }
    if let Some(v) = o.require_field_match {
        m.insert("require_field_match".into(), Value::Bool(v));
    }
    if let Some(v) = o.no_match_size {
        m.insert("no_match_size".into(), Value::from(v));
    }
    if let Some(v) = o.phrase_limit {
        m.insert("phrase_limit".into(), Value::from(v));
    }
    if let Some(v) = o.max_analyzed_offset {
        m.insert("max_analyzed_offset".into(), Value::from(v));
    }
    Ok(m)
}

/// FetchSourceContext.toXContent
fn fetch_source_json(f: &search::FetchSource) -> Result<Value, EsException> {
    if f.exclude_vectors.is_some() || f.exclude_inference_fields.is_some() {
        return Err(not_supported("the exclude_vectors and exclude_inference_fields options of _source"));
    }
    Ok(if !f.fetch_source {
        Value::Bool(false)
    } else {
        let mut src = Map::new();
        src.insert("includes".into(), Value::Array(f.includes.iter().map(|i| Value::String(i.clone())).collect()));
        src.insert("excludes".into(), Value::Array(f.excludes.iter().map(|i| Value::String(i.clone())).collect()));
        Value::Object(src)
    })
}

/// StoredFieldsContext.toXContent: _none_ when stored fields are off
fn stored_fields_json(sf: &search::StoredFields) -> Value {
    let names = if sf.fetch_fields { sf.field_names.clone() } else { vec!["_none_".to_string()] };
    Value::Array(names.into_iter().map(Value::String).collect())
}

/// The aggregations as AggregatorFactories.Builder.toXContent prints them:
/// each by name, its type's body, `meta` and its sub-aggregations
fn aggs_json(tree: &es_transport::aggregations::AggregationTree) -> Result<Value, EsException> {
    use es_transport::aggregations::BuilderKind;
    let mut m = Map::new();
    for a in &tree.aggs {
        let mut body = Map::new();
        match &a.kind {
            BuilderKind::Terms(t) => {
                body.insert("terms".into(), terms_json(t)?);
            }
            BuilderKind::SignificantTerms(t) => {
                let mut o = values_source_json(&t.source, "significant_terms")?;
                if let Some(h) = &t.execution_hint {
                    o.insert("execution_hint".into(), Value::String(h.clone()));
                }
                significant_json(&mut o, &t.thresholds, t.background_filter.as_ref(), t.include_exclude.as_ref(), t.heuristic)?;
                body.insert("significant_terms".into(), Value::Object(o));
            }
            // ArrayValuesSourceAggregationBuilder.internalXContent and
            // MatrixStatsAggregationBuilder.doXContentBody
            BuilderKind::MatrixStats(m) => {
                if m.value_type.is_some() {
                    return Err(not_supported("a [matrix_stats] aggregation with a value type"));
                }
                let mut o = Map::new();
                o.insert("fields".into(), generic_json(&m.fields)?);
                if let Some(f) = &m.format {
                    o.insert("format".into(), Value::String(f.clone()));
                }
                if matches!(&m.missing, Generic::Map { entries, .. } if !entries.is_empty()) {
                    o.insert("missing".into(), generic_json(&m.missing)?);
                }
                o.insert("mode".into(), Value::String(es_transport::aggregations::MULTI_VALUE_MODES[m.mode].into()));
                body.insert("matrix_stats".into(), Value::Object(o));
            }
            BuilderKind::RareTerms(t) => {
                let mut o = values_source_json(&t.source, "rare_terms")?;
                o.insert("max_doc_count".into(), Value::from(t.max_doc_count));
                if let Some(ie) = &t.include_exclude {
                    include_exclude_json(&mut o, ie)?;
                }
                body.insert("rare_terms".into(), Value::Object(o));
            }
            BuilderKind::SignificantText(t) => {
                let mut o = Map::new();
                o.insert("field".into(), Value::String(t.field.clone()));
                o.insert("filter_duplicate_text".into(), Value::Bool(t.filter_duplicate_text));
                if let Some(fields) = &t.source_fields {
                    o.insert("source_fields".into(), Value::Array(fields.iter().cloned().map(Value::String).collect()));
                }
                significant_json(&mut o, &t.thresholds, t.background_filter.as_ref(), t.include_exclude.as_ref(), t.heuristic)?;
                body.insert("significant_text".into(), Value::Object(o));
            }
            BuilderKind::Metric { ty, source } => {
                body.insert(ty.name().into(), Value::Object(values_source_json(source, ty.name())?));
            }
            BuilderKind::ExtendedStats { source, sigma } => {
                let mut o = values_source_json(source, "extended_stats")?;
                o.insert("sigma".into(), float_json(*sigma));
                body.insert("extended_stats".into(), Value::Object(o));
            }
            BuilderKind::Histogram(h) => {
                body.insert("histogram".into(), histogram_json(h)?);
            }
            BuilderKind::DateHistogram(d) => {
                body.insert("date_histogram".into(), date_histogram_json(d)?);
            }
            // ScriptedMetricAggregationBuilder.internalXContent
            BuilderKind::ScriptedMetric(m) => {
                let mut o = Map::new();
                let scripts = [("init_script", &m.init), ("map_script", &m.map), ("combine_script", &m.combine), ("reduce_script", &m.reduce)];
                for (key, script) in scripts {
                    if let Some(s) = script {
                        o.insert(key.into(), script_json(s)?);
                    }
                }
                if let Some(p) = &m.params {
                    o.insert("params".into(), generic_json(p)?);
                }
                body.insert("scripted_metric".into(), Value::Object(o));
            }
            // TimeSeriesAggregationBuilder.internalXContent
            BuilderKind::TimeSeries { keyed, size } => {
                let mut o = Map::new();
                o.insert("keyed".into(), Value::Bool(*keyed));
                o.insert("size".into(), Value::from(*size));
                body.insert("time_series".into(), Value::Object(o));
            }
            // ChildrenAggregationBuilder and ParentAggregationBuilder
            // doXContentBody: the child type (after the values source's
            // fields, which a request never sets and the parser refuses)
            BuilderKind::Join { children, source, child_type } => {
                let ty = if *children { "children" } else { "parent" };
                let mut o = values_source_json(source, ty)?;
                o.insert("type".into(), Value::String(child_type.clone()));
                body.insert(ty.into(), Value::Object(o));
            }
            // RandomSamplerAggregationBuilder.internalXContent
            BuilderKind::RandomSampler { probability, seed, shard_seed } => {
                let mut o = Map::new();
                o.insert("probability".into(), float_json(*probability));
                o.insert("seed".into(), Value::from(*seed));
                if let Some(s) = shard_seed {
                    o.insert("shard_seed".into(), Value::from(*s));
                }
                body.insert("random_sampler".into(), Value::Object(o));
            }
            // VariableWidthHistogramAggregationBuilder: the target number of
            // buckets alone (the shard size and initial buffer are not sent,
            // so this node uses their defaults, as a data node does)
            BuilderKind::VariableWidthHistogram { source, num_buckets } => {
                let mut o = values_source_json(source, "variable_width_histogram")?;
                o.insert("buckets".into(), Value::from(*num_buckets));
                body.insert("variable_width_histogram".into(), Value::Object(o));
            }
            // AutoDateHistogramAggregationBuilder.doXContentBody, with the
            // time zone the values source carries
            BuilderKind::AutoDateHistogram(ad) => {
                let zoneless = es_transport::aggregations::ValuesSource { time_zone: None, ..ad.source.clone() };
                let mut o = values_source_json(&zoneless, "auto_date_histogram")?;
                if let Some(z) = &ad.source.time_zone {
                    o.insert("time_zone".into(), Value::String(z.clone()));
                }
                o.insert("buckets".into(), Value::from(ad.num_buckets));
                if let Some(m) = &ad.minimum_interval {
                    o.insert("minimum_interval".into(), Value::String(m.clone()));
                }
                body.insert("auto_date_histogram".into(), Value::Object(o));
            }
            BuilderKind::Filter(q) => {
                body.insert("filter".into(), query_json(q)?);
            }
            BuilderKind::Filters(f) => {
                let mut o = Map::new();
                if f.keyed {
                    let mut filters = Map::new();
                    for (key, q) in &f.filters {
                        filters.insert(key.clone(), query_json(q)?);
                    }
                    o.insert("filters".into(), Value::Object(filters));
                } else {
                    o.insert("filters".into(), Value::Array(f.filters.iter().map(|(_, q)| query_json(q)).collect::<Result<_, _>>()?));
                }
                o.insert("other_bucket".into(), Value::Bool(f.other_bucket));
                o.insert("other_bucket_key".into(), Value::String(f.other_bucket_key.clone()));
                o.insert("keyed".into(), Value::Bool(f.keyed_bucket));
                body.insert("filters".into(), Value::Object(o));
            }
            BuilderKind::Missing(source) => {
                body.insert("missing".into(), Value::Object(values_source_json(source, "missing")?));
            }
            BuilderKind::Global => {
                body.insert("global".into(), Value::Object(Map::new()));
            }
            // MultiValuesSourceAggregationBuilder.internalXContent: each
            // field config under its name, then the format and value type
            BuilderKind::WeightedAvg { fields, value_type, format } => {
                let mut o = Map::new();
                for (key, c) in fields {
                    let mut f = Map::new();
                    if !matches!(c.missing, Generic::Null) {
                        f.insert("missing".into(), generic_json(&c.missing)?);
                    }
                    if let Some(field) = &c.field {
                        f.insert("field".into(), Value::String(field.clone()));
                    }
                    if let Some(z) = &c.time_zone {
                        f.insert("time_zone".into(), Value::String(z.clone()));
                    }
                    if let Some(id) = c.value_type {
                        f.insert("value_type".into(), Value::from(es_transport::aggregations::value_type_name(id).unwrap_or("")));
                    }
                    if let Some(format) = &c.format {
                        f.insert("format".into(), Value::String(format.clone()));
                    }
                    o.insert(key.clone(), Value::Object(f));
                }
                if let Some(format) = format {
                    o.insert("format".into(), Value::String(format.clone()));
                }
                if let Some(id) = value_type {
                    o.insert("value_type".into(), Value::from(es_transport::aggregations::value_type_name(*id).unwrap_or("")));
                }
                body.insert("weighted_avg".into(), Value::Object(o));
            }
            // CompositeAggregationBuilder.doXContentBody: the size, each
            // source under its name and type, the after key
            BuilderKind::Composite(c) => {
                use es_transport::aggregations::{CompositeSourceKind, IntervalType, MISSING_ORDERS};
                let mut sources = Vec::new();
                for src in &c.sources {
                    // CompositeValuesSourceBuilder.toXContent
                    let mut t = Map::new();
                    if let Some(f) = &src.field {
                        t.insert("field".into(), Value::String(f.clone()));
                    }
                    t.insert("missing_bucket".into(), Value::Bool(src.missing_bucket));
                    if src.missing_order != 0 {
                        t.insert("missing_order".into(), Value::from(MISSING_ORDERS[src.missing_order]));
                    }
                    if let Some(id) = src.value_type {
                        t.insert("value_type".into(), Value::from(es_transport::aggregations::value_type_name(id).unwrap_or("")));
                    }
                    if let Some(format) = &src.format {
                        t.insert("format".into(), Value::String(format.clone()));
                    }
                    t.insert("order".into(), Value::from(if src.order == 1 { "desc" } else { "asc" }));
                    match &src.kind {
                        CompositeSourceKind::Terms => {}
                        CompositeSourceKind::Histogram { interval } => {
                            t.insert("interval".into(), generic_json(&Generic::Double(*interval))?);
                        }
                        // the offset, which the builder's own XContent
                        // leaves out, goes too: this JSON is the search
                        // this node runs
                        CompositeSourceKind::DateHistogram { interval, interval_type, time_zone, offset } => {
                            match (interval_type, interval) {
                                (IntervalType::Fixed, Some(i)) => {
                                    t.insert("fixed_interval".into(), Value::String(i.clone()));
                                }
                                (IntervalType::Calendar, Some(i)) => {
                                    t.insert("calendar_interval".into(), Value::String(i.clone()));
                                }
                                _ => {}
                            }
                            if let Some(z) = time_zone {
                                t.insert("time_zone".into(), Value::String(z.clone()));
                            }
                            if *offset != 0 {
                                t.insert("offset".into(), Value::from(*offset));
                            }
                        }
                    }
                    let mut typed = Map::new();
                    typed.insert(src.kind.type_name().into(), Value::Object(t));
                    let mut named = Map::new();
                    named.insert(src.name.clone(), Value::Object(typed));
                    sources.push(Value::Object(named));
                }
                let mut o = Map::new();
                o.insert("size".into(), Value::from(c.size));
                o.insert("sources".into(), Value::Array(sources));
                if let Some(after) = &c.after {
                    o.insert("after".into(), generic_json(after)?);
                }
                body.insert("composite".into(), Value::Object(o));
            }
            // AdjacencyMatrixAggregationBuilder.internalXContent
            BuilderKind::Adjacency { filters, separator } => {
                let mut o = Map::new();
                o.insert("separator".into(), Value::String(separator.clone()));
                let mut f = Map::new();
                for (key, q) in filters {
                    f.insert(key.clone(), query_json(q)?);
                }
                o.insert("filters".into(), Value::Object(f));
                body.insert("adjacency_matrix".into(), Value::Object(o));
            }
            // NestedAggregationBuilder and ReverseNestedAggregationBuilder
            // doXContentBody: the path, a reverse_nested's when it has one
            BuilderKind::Nested(path) => {
                let mut o = Map::new();
                o.insert("path".into(), Value::String(path.clone()));
                body.insert("nested".into(), Value::Object(o));
            }
            BuilderKind::ReverseNested(path) => {
                let mut o = Map::new();
                if let Some(path) = path {
                    o.insert("path".into(), Value::String(path.clone()));
                }
                body.insert("reverse_nested".into(), Value::Object(o));
            }
            // SamplerAggregationBuilder and DiversifiedAggregationBuilder
            // doXContentBody
            BuilderKind::Sampler(shard_size) => {
                let mut o = Map::new();
                o.insert("shard_size".into(), Value::from(*shard_size));
                body.insert("sampler".into(), Value::Object(o));
            }
            BuilderKind::Diversified { source, shard_size, max_docs_per_value, execution_hint } => {
                let mut o = values_source_json(source, "diversified_sampler")?;
                o.insert("shard_size".into(), Value::from(*shard_size));
                o.insert("max_docs_per_value".into(), Value::from(*max_docs_per_value));
                if let Some(hint) = execution_hint {
                    o.insert("execution_hint".into(), Value::String(hint.clone()));
                }
                body.insert("diversified_sampler".into(), Value::Object(o));
            }
            BuilderKind::Range(r) => {
                body.insert(r.type_name().into(), range_json(r)?);
            }
            // IpRangeAggregationBuilder.doXContentBody: each range's key,
            // from and to
            BuilderKind::IpRange { source, ranges, keyed } => {
                let mut o = values_source_json(source, "ip_range")?;
                let ranges = ranges
                    .iter()
                    .map(|(key, from, to)| {
                        let mut r = Map::new();
                        for (name, v) in [("key", key), ("from", from), ("to", to)] {
                            if let Some(v) = v {
                                r.insert(name.into(), Value::String(v.clone()));
                            }
                        }
                        Value::Object(r)
                    })
                    .collect();
                o.insert("ranges".into(), Value::Array(ranges));
                o.insert("keyed".into(), Value::Bool(*keyed));
                body.insert("ip_range".into(), Value::Object(o));
            }
            // GeoBoundsAggregationBuilder.doXContentBody
            BuilderKind::GeoBounds { source, wrap_longitude } => {
                let mut o = values_source_json(source, "geo_bounds")?;
                o.insert("wrap_longitude".into(), Value::Bool(*wrap_longitude));
                body.insert("geo_bounds".into(), Value::Object(o));
            }
            BuilderKind::GeoCentroid(source) => {
                body.insert("geo_centroid".into(), Value::Object(values_source_json(source, "geo_centroid")?));
            }
            // GeoGridAggregationBuilder.doXContentBody: the shard size when
            // given, the bounding box when bounded
            BuilderKind::GeoGrid(g) => {
                let name = g.type_name();
                let mut o = values_source_json(&g.source, name)?;
                o.insert("precision".into(), Value::from(g.precision));
                o.insert("size".into(), Value::from(g.size));
                if g.shard_size > -1 {
                    o.insert("shard_size".into(), Value::from(g.shard_size));
                }
                let point = |(lat, lon): (f64, f64)| -> Result<Value, EsException> {
                    let mut p = Map::new();
                    p.insert("lat".into(), generic_json(&Generic::Double(lat))?);
                    p.insert("lon".into(), generic_json(&Generic::Double(lon))?);
                    Ok(Value::Object(p))
                };
                if [g.top_left.0, g.top_left.1, g.bottom_right.0, g.bottom_right.1].iter().all(|v| !v.is_nan()) {
                    let mut bounds = Map::new();
                    bounds.insert("top_left".into(), point(g.top_left)?);
                    bounds.insert("bottom_right".into(), point(g.bottom_right)?);
                    o.insert("bounds".into(), Value::Object(bounds));
                }
                body.insert(name.into(), Value::Object(o));
            }
            // GeoDistanceAggregationBuilder.doXContentBody: each range's key
            // (computed when the request gave none) and bounds, an
            // unbounded `to` (infinity) left out
            BuilderKind::GeoDistance(d) => {
                use es_transport::aggregations::{DISTANCE_UNITS, GEO_DISTANCES};
                let mut o = values_source_json(&d.source, "geo_distance")?;
                let mut origin = Map::new();
                origin.insert("lat".into(), generic_json(&Generic::Double(d.origin.0))?);
                origin.insert("lon".into(), generic_json(&Generic::Double(d.origin.1))?);
                o.insert("origin".into(), Value::Object(origin));
                let mut ranges = Vec::new();
                for (key, from, to) in &d.ranges {
                    let mut r = Map::new();
                    if let Some(k) = key {
                        r.insert("key".into(), Value::String(k.clone()));
                    }
                    r.insert("from".into(), generic_json(&Generic::Double(*from))?);
                    if to.is_finite() {
                        r.insert("to".into(), generic_json(&Generic::Double(*to))?);
                    }
                    ranges.push(Value::Object(r));
                }
                o.insert("ranges".into(), Value::Array(ranges));
                o.insert("keyed".into(), Value::Bool(d.keyed));
                o.insert("unit".into(), Value::from(DISTANCE_UNITS[d.unit]));
                o.insert("distance_type".into(), Value::from(GEO_DISTANCES[d.distance_type]));
                body.insert("geo_distance".into(), Value::Object(o));
            }
            // IpPrefixAggregationBuilder.doXContentBody
            BuilderKind::IpPrefix(p) => {
                let mut o = values_source_json(&p.source, "ip_prefix")?;
                o.insert("prefix_length".into(), Value::from(p.prefix_length));
                o.insert("is_ipv6".into(), Value::Bool(p.is_ipv6));
                o.insert("append_prefix_length".into(), Value::Bool(p.append_prefix_length));
                o.insert("keyed".into(), Value::Bool(p.keyed));
                o.insert("min_doc_count".into(), Value::from(p.min_doc_count));
                body.insert("ip_prefix".into(), Value::Object(o));
            }
            // CardinalityAggregationBuilder.doXContentBody
            BuilderKind::Cardinality { source, precision_threshold, execution_hint } => {
                let mut o = values_source_json(source, "cardinality")?;
                if let Some(t) = precision_threshold {
                    o.insert("precision_threshold".into(), Value::from(*t));
                }
                if let Some(h) = execution_hint {
                    o.insert("execution_hint".into(), Value::String(h.clone()));
                }
                body.insert("cardinality".into(), Value::Object(o));
            }
            // AbstractPercentilesAggregationBuilder.doXContentBody and
            // PercentilesConfig.toXContent
            BuilderKind::Percentiles(p) => {
                use es_transport::aggregations::PercentilesConfig;
                let name = p.type_name();
                let mut o = values_source_json(&p.source, name)?;
                let values = Value::Array(p.values.iter().map(|v| float_json(*v)).collect());
                o.insert(if p.ranks { "values" } else { "percents" }.into(), values);
                o.insert("keyed".into(), Value::Bool(p.keyed));
                match &p.config {
                    None => {}
                    Some(PercentilesConfig::TDigest { compression, hint }) => {
                        let mut t = Map::new();
                        t.insert("compression".into(), float_json(*compression));
                        if let Some(h) = hint {
                            t.insert("execution_hint".into(), Value::String(hint_name(*h)?.into()));
                        }
                        o.insert("tdigest".into(), Value::Object(t));
                    }
                    Some(PercentilesConfig::Hdr { digits }) => {
                        let mut h = Map::new();
                        h.insert("number_of_significant_value_digits".into(), Value::from(*digits));
                        o.insert("hdr".into(), Value::Object(h));
                    }
                }
                body.insert(name.into(), Value::Object(o));
            }
            // MedianAbsoluteDeviationAggregationBuilder.doXContentBody
            BuilderKind::Mad { source, compression, hint } => {
                let mut o = values_source_json(source, "median_absolute_deviation")?;
                o.insert("compression".into(), float_json(*compression));
                if let Some(h) = hint {
                    o.insert("execution_hint".into(), Value::String(hint_name(*h)?.into()));
                }
                body.insert("median_absolute_deviation".into(), Value::Object(o));
            }
            // TopHitsAggregationBuilder.internalXContent
            BuilderKind::TopHits(t) => {
                let mut o = Map::new();
                o.insert("from".into(), Value::from(t.from));
                o.insert("size".into(), Value::from(t.size));
                o.insert("version".into(), Value::Bool(t.version));
                o.insert("seq_no_primary_term".into(), Value::Bool(t.seq_no_primary_term));
                o.insert("explain".into(), Value::Bool(t.explain));
                if let Some(f) = &t.fetch_source {
                    o.insert("_source".into(), fetch_source_json(f)?);
                }
                if let Some(sorts) = &t.sorts {
                    o.insert("sort".into(), Value::Array(sorts.iter().map(sort_json).collect::<Result<_, _>>()?));
                }
                o.insert("track_scores".into(), Value::Bool(t.track_scores));
                if let Some(sf) = &t.stored_fields {
                    o.insert("stored_fields".into(), stored_fields_json(sf));
                }
                if let Some(fields) = &t.docvalue_fields {
                    o.insert("docvalue_fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
                }
                if let Some(fields) = &t.fetch_fields {
                    o.insert("fields".into(), Value::Array(fields.iter().map(field_and_format_json).collect()));
                }
                if let Some(h) = &t.highlight {
                    o.insert("highlight".into(), highlight_json(h)?);
                }
                if let Some(fields) = &t.script_fields {
                    o.insert("script_fields".into(), script_fields_json(fields)?);
                }
                body.insert("top_hits".into(), Value::Object(o));
            }
        }
        if a.metadata != Generic::Null {
            body.insert("meta".into(), generic_json(&a.metadata)?);
        }
        if !a.subs.aggs.is_empty() {
            body.insert("aggs".into(), aggs_json(&a.subs)?);
        }
        m.insert(a.name.clone(), Value::Object(body));
    }
    Ok(Value::Object(m))
}

/// HistogramAggregationBuilder.doXContentBody
fn histogram_json(h: &es_transport::aggregations::HistogramBuilder) -> Result<Value, EsException> {
    let mut o = values_source_json(&h.source, "histogram")?;
    o.insert("interval".into(), float_json(h.interval));
    o.insert("offset".into(), float_json(h.offset));
    o.insert("order".into(), order_json(&h.order));
    o.insert("keyed".into(), Value::Bool(h.keyed));
    o.insert("min_doc_count".into(), Value::from(h.min_doc_count));
    let bounds = |b: &es_transport::aggregations::DoubleBounds| {
        let mut m = Map::new();
        if let Some(v) = b.min {
            m.insert("min".into(), float_json(v));
        }
        if let Some(v) = b.max {
            m.insert("max".into(), float_json(v));
        }
        Value::Object(m)
    };
    if let Some(b) = &h.extended_bounds {
        o.insert("extended_bounds".into(), bounds(b));
    }
    if let Some(b) = &h.hard_bounds {
        o.insert("hard_bounds".into(), bounds(b));
    }
    Ok(Value::Object(o))
}

/// DateHistogramAggregationBuilder.doXContentBody, with the time zone the
/// values source carries
fn date_histogram_json(d: &es_transport::aggregations::DateHistogramBuilder) -> Result<Value, EsException> {
    use es_transport::aggregations::IntervalType;
    let zoneless = es_transport::aggregations::ValuesSource { time_zone: None, ..d.source.clone() };
    let mut o = values_source_json(&zoneless, "date_histogram")?;
    if let Some(z) = &d.source.time_zone {
        o.insert("time_zone".into(), Value::String(z.clone()));
    }
    match (d.interval_type, &d.interval) {
        (IntervalType::Fixed, Some(i)) => {
            o.insert("fixed_interval".into(), Value::String(i.clone()));
        }
        (IntervalType::Calendar, Some(i)) => {
            o.insert("calendar_interval".into(), Value::String(i.clone()));
        }
        _ => {}
    }
    o.insert("offset".into(), Value::from(d.offset));
    o.insert("order".into(), order_json(&d.order));
    o.insert("keyed".into(), Value::Bool(d.keyed));
    o.insert("min_doc_count".into(), Value::from(d.min_doc_count));
    // LongBounds.toXContent: each bound's number, else its text
    let bounds = |b: &es_transport::aggregations::LongBounds| {
        let mut m = Map::new();
        let one = |n: Option<i64>, t: &Option<String>| match (n, t) {
            (Some(n), _) => Value::from(n),
            (None, Some(t)) => Value::String(t.clone()),
            (None, None) => Value::Null,
        };
        m.insert("min".into(), one(b.min, &b.min_text));
        m.insert("max".into(), one(b.max, &b.max_text));
        Value::Object(m)
    };
    if let Some(b) = &d.extended_bounds {
        o.insert("extended_bounds".into(), bounds(b));
    }
    if let Some(b) = &d.hard_bounds {
        o.insert("hard_bounds".into(), bounds(b));
    }
    Ok(Value::Object(o))
}

/// AbstractRangeBuilder.doXContentBody, with the time zone a date range's
/// values source carries; each range as Range.toXContent prints it
fn range_json(r: &es_transport::aggregations::RangeBuilder) -> Result<Value, EsException> {
    let zoneless = es_transport::aggregations::ValuesSource { time_zone: None, ..r.source.clone() };
    let mut o = values_source_json(if r.date { &zoneless } else { &r.source }, r.type_name())?;
    if let (true, Some(z)) = (r.date, &r.source.time_zone) {
        o.insert("time_zone".into(), Value::String(z.clone()));
    }
    let mut ranges = Vec::with_capacity(r.ranges.len());
    for range in &r.ranges {
        let mut m = Map::new();
        if let Some(k) = &range.key {
            m.insert("key".into(), Value::String(k.clone()));
        }
        match (range.original_from, &range.from_text) {
            (Some(v), _) if v.is_finite() => {
                m.insert("from".into(), float_json(v));
            }
            (_, Some(t)) => {
                m.insert("from".into(), Value::String(t.clone()));
            }
            _ => {}
        }
        match (range.original_to, &range.to_text) {
            (Some(v), _) if v.is_finite() => {
                m.insert("to".into(), float_json(v));
            }
            (_, Some(t)) => {
                m.insert("to".into(), Value::String(t.clone()));
            }
            _ => {}
        }
        ranges.push(Value::Object(m));
    }
    o.insert("ranges".into(), Value::Array(ranges));
    o.insert("keyed".into(), Value::Bool(r.keyed));
    Ok(Value::Object(o))
}

/// TDigestExecutionHint's name by its id
fn hint_name(id: i32) -> Result<&'static str, EsException> {
    match id {
        0 => Ok("DEFAULT"),
        1 => Ok("HIGH_ACCURACY"),
        _ => Err(internal(format!("no TDigestExecutionHint of id [{id}]"))),
    }
}

/// ValuesSourceAggregationBuilder's fields as its toXContent prints them
fn values_source_json(s: &es_transport::aggregations::ValuesSource, agg: &str) -> Result<Map<String, Value>, EsException> {
    let mut o = Map::new();
    if let Some(f) = &s.field {
        o.insert("field".into(), Value::String(f.clone()));
    }
    if let Some(script) = &s.script {
        o.insert("script".into(), script_json(script)?);
    }
    if let Some(id) = s.value_type {
        let name = es_transport::aggregations::value_type_name(id).unwrap_or_default();
        o.insert("value_type".into(), Value::String(name.into()));
    }
    if let Some(f) = &s.format {
        o.insert("format".into(), Value::String(f.clone()));
    }
    if s.missing != Generic::Null {
        o.insert("missing".into(), generic_json(&s.missing)?);
    }
    // the formats of the results are in UTC only (a date histogram's
    // excepted)
    if s.time_zone.is_some() {
        return Err(not_supported(&format!("the [time_zone] of a [{agg}] aggregation")));
    }
    Ok(o)
}

/// A bucket order as InternalOrder.toXContent prints it
fn order_json(order: &es_transport::aggregations::BucketOrder) -> Value {
    use es_transport::aggregations::BucketOrder as O;
    let dir = |asc: bool| Value::String(if asc { "asc" } else { "desc" }.into());
    match order {
        O::CountDesc => wrap("_count", dir(false)),
        O::CountAsc => wrap("_count", dir(true)),
        O::KeyDesc => wrap("_key", dir(false)),
        O::KeyAsc => wrap("_key", dir(true)),
        O::Aggregation { path, asc } => wrap(path, dir(*asc)),
        O::Compound(orders) => Value::Array(orders.iter().map(order_json).collect()),
    }
}

/// TermsAggregationBuilder.doXContentBody
fn terms_json(t: &es_transport::aggregations::TermsBuilder) -> Result<Value, EsException> {
    let mut o = values_source_json(&t.source, "terms")?;
    o.insert("size".into(), Value::from(t.required_size));
    o.insert("min_doc_count".into(), Value::from(t.min_doc_count));
    o.insert("shard_min_doc_count".into(), Value::from(t.shard_min_doc_count));
    if t.shard_size != -1 {
        o.insert("shard_size".into(), Value::from(t.shard_size));
    }
    o.insert("show_term_doc_count_error".into(), Value::Bool(t.show_term_doc_count_error));
    o.insert("order".into(), order_json(&t.order));
    if let Some(h) = &t.execution_hint {
        o.insert("execution_hint".into(), Value::String(h.clone()));
    }
    if let Some(m) = t.collect_mode {
        o.insert("collect_mode".into(), Value::String(m.into()));
    }
    if let Some(ie) = &t.include_exclude {
        include_exclude_json(&mut o, ie)?;
    }
    Ok(Value::Object(o))
}

/// IncludeExclude.toXContent
fn include_exclude_json(o: &mut Map<String, Value>, ie: &es_transport::aggregations::IncludeExclude) -> Result<(), EsException> {
    let terms = |values: &[Vec<u8>]| -> Result<Value, EsException> {
        values
            .iter()
            .map(|v| String::from_utf8(v.clone()).map(Value::String).map_err(|_| not_supported("include or exclude terms that are not UTF-8")))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    };
    if ie.num_partitions > 0 {
        let mut p = Map::new();
        p.insert("partition".into(), Value::from(ie.partition));
        p.insert("num_partitions".into(), Value::from(ie.num_partitions));
        o.insert("include".into(), Value::Object(p));
    } else if let Some(values) = &ie.include_values {
        o.insert("include".into(), terms(values)?);
    } else if let Some((Some(include), _)) = &ie.regex {
        o.insert("include".into(), Value::String(include.clone()));
    }
    if let Some(values) = &ie.exclude_values {
        o.insert("exclude".into(), terms(values)?);
    } else if let Some((_, Some(exclude))) = &ie.regex {
        o.insert("exclude".into(), Value::String(exclude.clone()));
    }
    Ok(())
}

/// The parts significant_terms and significant_text share
/// (SignificantTermsAggregationBuilder.doXContentBody,
/// SignificantTextAggregationBuilder.doXContentBody): the thresholds, the
/// background filter, include/exclude and the heuristic under its name
fn significant_json(
    o: &mut Map<String, Value>,
    thresholds: &es_transport::aggregations::BucketCountThresholds,
    background_filter: Option<&Query>,
    include_exclude: Option<&es_transport::aggregations::IncludeExclude>,
    heuristic: es_transport::aggregations::SignificanceHeuristic,
) -> Result<(), EsException> {
    use es_transport::aggregations::SignificanceHeuristic as H;
    o.insert("size".into(), Value::from(thresholds.required_size));
    if thresholds.shard_size != -1 {
        o.insert("shard_size".into(), Value::from(thresholds.shard_size));
    }
    o.insert("min_doc_count".into(), Value::from(thresholds.min_doc_count));
    o.insert("shard_min_doc_count".into(), Value::from(thresholds.shard_min_doc_count));
    if let Some(q) = background_filter {
        o.insert("background_filter".into(), query_json(q)?);
    }
    if let Some(ie) = include_exclude {
        include_exclude_json(o, ie)?;
    }
    let mut h = Map::new();
    match heuristic {
        H::Jlh | H::Percentage => {}
        H::ChiSquare { include_negatives, background_is_superset } | H::MutualInformation { include_negatives, background_is_superset } => {
            h.insert("include_negatives".into(), Value::Bool(include_negatives));
            h.insert("background_is_superset".into(), Value::Bool(background_is_superset));
        }
        H::Gnd { background_is_superset } => {
            h.insert("background_is_superset".into(), Value::Bool(background_is_superset));
        }
    }
    o.insert(heuristic.name().into(), Value::Object(h));
    Ok(())
}

/// A sort as FieldSortBuilder and ScoreSortBuilder.toXContent print it
fn sort_json(sort: &search::SortBuilder) -> Result<Value, EsException> {
    Ok(match sort {
        search::SortBuilder::Score { order } => wrap("_score", wrap("order", Value::String(order.name().into()))),
        search::SortBuilder::Field { field, missing, order, mode, unmapped_type, numeric_type, format } => {
            let mut o = Map::new();
            if let Some(order) = order {
                o.insert("order".into(), Value::String(order.name().into()));
            }
            if *missing != Generic::Null {
                o.insert("missing".into(), generic_json(missing)?);
            }
            if let Some(mode) = mode {
                o.insert("mode".into(), Value::String(mode.to_string()));
            }
            if let Some(t) = unmapped_type {
                o.insert("unmapped_type".into(), Value::String(t.clone()));
            }
            if let Some(t) = numeric_type {
                o.insert("numeric_type".into(), Value::String(t.clone()));
            }
            if let Some(f) = format {
                o.insert("format".into(), Value::String(f.clone()));
            }
            wrap(field, Value::Object(o))
        }
        // ScriptSortBuilder.toXContent
        search::SortBuilder::Script { script, ty, order, mode } => {
            let mut o = Map::new();
            o.insert("script".into(), script_json(script)?);
            o.insert("type".into(), Value::String(search::SCRIPT_SORT_TYPES[*ty].into()));
            o.insert("order".into(), Value::String(order.name().into()));
            if let Some(mode) = mode {
                o.insert("mode".into(), Value::String(mode.to_string()));
            }
            wrap("_script", Value::Object(o))
        }
        // GeoDistanceSortBuilder.toXContent
        search::SortBuilder::GeoDistance { field, points, distance_type, unit, order, mode, validation, ignore_unmapped } => {
            let mut o = Map::new();
            let points = points.iter().map(|&(lat, lon)| serde_json::json!({"lat": lat, "lon": lon})).collect();
            o.insert(field.clone(), Value::Array(points));
            o.insert("unit".into(), Value::String(search::DISTANCE_UNITS[usize::from(*unit)].into()));
            o.insert("distance_type".into(), Value::String(["plane", "arc"][*distance_type].into()));
            o.insert("order".into(), Value::String(order.name().into()));
            if let Some(mode) = mode {
                o.insert("mode".into(), Value::String(mode.to_string()));
            }
            o.insert("validation_method".into(), Value::String(["COERCE", "IGNORE_MALFORMED", "STRICT"][*validation].into()));
            o.insert("ignore_unmapped".into(), Value::Bool(*ignore_unmapped));
            wrap("_geo_distance", Value::Object(o))
        }
    })
}

type RawMap = std::collections::HashMap<String, Box<RawValue>>;

fn internal(what: impl std::fmt::Display) -> EsException {
    EsException::internal(format!("the search response could not be read back: {what}"))
}

fn raw_map(raw: &RawValue) -> Result<RawMap, EsException> {
    serde_json::from_str(raw.get()).map_err(internal)
}

fn value_of(raw: &RawValue) -> Result<Value, EsException> {
    serde_json::from_str(raw.get()).map_err(internal)
}

fn as_i64(v: &Value, what: &str) -> Result<i64, EsException> {
    v.as_i64().ok_or_else(|| internal(format!("{what} is not a number")))
}

/// A score as printed (null for none: NaN).
fn score_of(v: &Value) -> Result<f32, EsException> {
    match v {
        Value::Null => Ok(f32::NAN),
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN) as f32),
        other => Err(internal(format!("a score of {other}"))),
    }
}

/// A JSON value as the generic value a DocumentField holds.
pub(crate) fn json_generic(v: &Value) -> Generic {
    match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) if i32::try_from(i).is_ok() => Generic::Int(i as i32),
            Some(i) => Generic::Long(i),
            None => Generic::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Generic::String(s.clone()),
        Value::Array(a) => Generic::List(a.iter().map(json_generic).collect()),
        Value::Object(o) => Generic::Map {
            linked: true,
            entries: o.iter().map(|(k, v)| (Generic::String(k.clone()), json_generic(v))).collect(),
        },
    }
}

/// The index's UUID, as the shard target of its hits names it.
pub(crate) fn index_uuid(node: &Node, index: &str) -> String {
    match node.resolve(index) {
        Some(Resolved::Managed(svc)) => svc.uuid().to_string(),
        _ => "_na_".to_string(),
    }
}

/// The shard number of an `[index][shard]` name.
fn shard_number(name: &str) -> Option<i32> {
    let open = name.rfind('[')?;
    name[open + 1..].strip_suffix(']')?.parse().ok()
}

/// A hit of the response, as SearchHit holds it.
fn hit_of(node: &Node, raw: &RawValue, alias: Option<&str>, sorted: bool) -> Result<search::SearchHit, EsException> {
    let (mut hit, index, shard, node_id) = parse_hit(raw, sorted)?;
    if let (Some(index), Some(shard)) = (index, shard) {
        hit.shard = Some(search::ShardTarget {
            node_id,
            index_uuid: index_uuid(node, &index),
            index,
            shard,
            cluster_alias: alias.map(str::to_string),
        });
    }
    Ok(hit)
}

/// A hit a top_hits aggregation fetched, as this node printed it (without
/// its sort values); its shard is the caller's to set
pub(crate) fn top_hit(json: &str) -> Result<search::SearchHit, EsException> {
    let raw: Box<RawValue> = serde_json::from_str(json).map_err(|e| internal(format!("a top hit [{json}]: {e}")))?;
    Ok(parse_hit(&raw, false)?.0)
}

/// A printed hit's fields, and its index, shard and node
#[allow(clippy::type_complexity)]
fn parse_hit(raw: &RawValue, sorted: bool) -> Result<(search::SearchHit, Option<String>, Option<i32>, Option<String>), EsException> {
    parse_hit_map(raw_map(raw)?, sorted)
}

#[allow(clippy::type_complexity)]
fn parse_hit_map(map: RawMap, sorted: bool) -> Result<(search::SearchHit, Option<String>, Option<i32>, Option<String>), EsException> {
    let mut hit = search::SearchHit {
        score: f32::NAN,
        rank: search::NO_RANK,
        id: None,
        version: -1,
        seq_no: search::UNASSIGNED_SEQ_NO,
        primary_term: search::UNASSIGNED_PRIMARY_TERM,
        source: None,
        document_fields: Vec::new(),
        meta_fields: Vec::new(),
        matched_queries: Vec::new(),
        shard: None,
        sort_formatted: Vec::new(),
        sort_raw: Vec::new(),
        highlight_fields: Vec::new(),
        explanation: None,
    };
    let (mut index, mut shard, mut node_id) = (None, None, None);
    for (key, value) in &map {
        match key.as_str() {
            "_index" => index = value_of(value)?.as_str().map(str::to_string),
            "_shard" => shard = value_of(value)?.as_str().and_then(shard_number),
            "_node" => node_id = value_of(value)?.as_str().map(str::to_string),
            "_id" => hit.id = value_of(value)?.as_str().map(str::to_string),
            "_score" => hit.score = score_of(&value_of(value)?)?,
            // a sorted search of one shard: its values were kept as they are
            "sort" if sorted => {}
            "_version" => hit.version = as_i64(&value_of(value)?, "_version")?,
            "_seq_no" => hit.seq_no = as_i64(&value_of(value)?, "_seq_no")?,
            "_primary_term" => hit.primary_term = as_i64(&value_of(value)?, "_primary_term")?,
            // the source as this node printed it, its bytes unchanged
            "_source" => hit.source = Some(value.get().as_bytes().to_vec()),
            "fields" => {
                if let Value::Object(fields) = value_of(value)? {
                    for (name, values) in fields {
                        let values = match values {
                            Value::Array(a) => a.iter().map(json_generic).collect(),
                            other => vec![json_generic(&other)],
                        };
                        hit.document_fields.push(search::DocumentField { name, values, ignored_values: Vec::new() });
                    }
                }
            }
            // HighlightField: the fragments, or null
            "highlight" => {
                let Value::Object(fields) = value_of(value)? else { return Err(internal("a hit's highlight that is not an object")) };
                for (name, fragments) in fields {
                    let fragments = match fragments {
                        Value::Null => None,
                        Value::Array(a) => Some(a.iter().map(|f| f.as_str().unwrap_or_default().to_string()).collect()),
                        other => return Err(internal(format!("highlight fragments of {other}"))),
                    };
                    hit.highlight_fields.push((name, fragments));
                }
            }
            "matched_queries" => match value_of(value)? {
                Value::Object(scores) => {
                    for (name, score) in scores {
                        hit.matched_queries.push((name, score_of(&score)?));
                    }
                }
                Value::Array(names) => {
                    for name in names {
                        hit.matched_queries.push((name.as_str().unwrap_or_default().to_string(), f32::NAN));
                    }
                }
                other => return Err(internal(format!("matched_queries of {other}"))),
            },
            // each explanation goes as the search made it (run, run_shard),
            // not as it printed it
            "_explanation" => {}
            // the metadata fields: `_ignored` as its values, the others as
            // their one value
            meta if meta.starts_with('_') && !matches!(meta, "_explanation" | "_nested" | "_rank") => {
                let values = match value_of(value)? {
                    Value::Array(a) => a.iter().map(json_generic).collect(),
                    other => vec![json_generic(&other)],
                };
                hit.meta_fields.push(search::DocumentField { name: meta.to_string(), values, ignored_values: Vec::new() });
            }
            other => return Err(not_supported(&format!("the [{other}] of a search hit"))),
        }
    }
    Ok((hit, index, shard, node_id))
}

/// An exception as the response printed it, back as the node's exception.
fn exception_of(v: &Value) -> EsException {
    let Value::Object(m) = v else { return EsException::internal(v.to_string()) };
    let error_type = m.get("type").and_then(Value::as_str).unwrap_or("exception");
    let reason = m.get("reason").and_then(Value::as_str).unwrap_or_default();
    let mut e = EsException::new(error_type, reason, 500);
    if let Some(cause) = m.get("caused_by") {
        e.caused_by = Some(Box::new(exception_of(cause)));
    }
    for (k, value) in m {
        if matches!(k.as_str(), "type" | "reason" | "caused_by" | "root_cause" | "stack_trace" | "suppressed") {
            continue;
        }
        let values = match value {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) if a.iter().all(Value::is_string) => a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect(),
            _ => continue,
        };
        e.metadata.push((k.clone(), values));
    }
    e
}

/// A shard failure as `_shards.failures` printed it.
fn shard_failure_of(node: &Node, v: &Value, alias: Option<&str>) -> Result<search::ShardFailure, EsException> {
    let Value::Object(m) = v else { return Err(internal(format!("a shard failure of {v}"))) };
    let mut cause = exception_of(m.get("reason").unwrap_or(&Value::Null));
    qualify(&mut cause, alias);
    let index = m.get("index").and_then(Value::as_str);
    let shard = m.get("shard").and_then(Value::as_i64);
    let target = match (index, shard) {
        (Some(index), Some(shard)) if shard >= 0 => Some(search::ShardTarget {
            node_id: m.get("node").and_then(Value::as_str).map(str::to_string),
            index: index.to_string(),
            index_uuid: index_uuid(node, index),
            shard: shard as i32,
            cluster_alias: alias.map(str::to_string),
        }),
        _ => None,
    };
    let status = m.get("status").and_then(Value::as_str).unwrap_or("INTERNAL_SERVER_ERROR").to_string();
    Ok(search::ShardFailure { shard: target, reason: cause.reason.clone(), status, cause: from_es_exception(&cause) })
}

/// The search response this node printed, as SearchResponse holds it.
fn response_of(node: &Node, body: &str, alias: Option<&str>, sorted: bool) -> Result<search::SearchResponse, EsException> {
    let top: RawMap = serde_json::from_str(body).map_err(internal)?;
    let get = |k: &str| top.get(k).map(|r| value_of(r)).transpose();
    let shards = get("_shards")?.unwrap_or(Value::Null);
    let count = |k: &str| shards.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
    let mut shard_failures = Vec::new();
    if let Some(Value::Array(failures)) = shards.get("failures") {
        for f in failures {
            shard_failures.push(shard_failure_of(node, f, alias)?);
        }
    }
    let hits_raw = top.get("hits").ok_or_else(|| internal("no hits"))?;
    let hits_map = raw_map(hits_raw)?;
    let total = match hits_map.get("total").map(|r| value_of(r)).transpose()? {
        Some(Value::Object(t)) => {
            let value = t.get("value").and_then(Value::as_i64).unwrap_or(0);
            Some((value, t.get("relation").and_then(Value::as_str) == Some("gte")))
        }
        Some(Value::Number(n)) => Some((n.as_i64().unwrap_or(0), false)),
        _ => None,
    };
    let max_score = match hits_map.get("max_score") {
        Some(r) => score_of(&value_of(r)?)?,
        None => f32::NAN,
    };
    let mut hits = Vec::new();
    if let Some(list) = hits_map.get("hits") {
        let list: Vec<Box<RawValue>> = serde_json::from_str(list.get()).map_err(internal)?;
        for h in &list {
            hits.push(hit_of(node, h, alias, sorted)?);
        }
    }
    for k in top.keys() {
        // a search of one shard (its hits' sort values left to the wire
        // sort) takes its suggestions, unreduced, from its slot
        if sorted && k == "suggest" {
            continue;
        }
        if !matches!(
            k.as_str(),
            "took" | "timed_out" | "terminated_early" | "num_reduce_phases" | "_shards" | "hits" | "_scroll_id"
        ) {
            return Err(not_supported(&format!("the [{k}] of a search response")));
        }
    }
    Ok(search::SearchResponse {
        hits: search::SearchHits { total, max_score, hits },
        timed_out: get("timed_out")?.and_then(|v| v.as_bool()).unwrap_or(false),
        terminated_early: get("terminated_early")?.and_then(|v| v.as_bool()),
        num_reduce_phases: get("num_reduce_phases")?.and_then(|v| v.as_i64()).unwrap_or(1) as i32,
        total_shards: count("total"),
        successful_shards: count("successful"),
        skipped_shards: count("skipped"),
        shard_failures,
        read_failures: Vec::new(),
        clusters: search::Clusters::default(),
        scroll_id: None,
        took_millis: get("took")?.and_then(|v| v.as_i64()).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_shard_failure_keeps_its_exception_class_status_and_shard() {
        let mut e = EsException::new("query_shard_exception", "failed to create query: bad", 400);
        e.metadata.push(("index".into(), vec!["zz-g".into()]));
        let f = wire_shard_failure("n1", "u1".into(), 2, "zz-g", e, Some("cz"));
        let target = f.shard.as_ref().unwrap();
        assert_eq!((target.node_id.as_deref(), target.shard, target.cluster_alias.as_deref()), (Some("n1"), 2, Some("cz")));
        assert_eq!((f.status.as_str(), f.reason.as_str()), ("BAD_REQUEST", "failed to create query: bad"));
        // the exception names the index as the coordinator knows it
        let es_transport::exception::Kind::Es(es_transport::exception::EsKind::Named { metadata, .. }) = &f.cause.kind else {
            panic!("{:?}", f.cause.kind)
        };
        assert_eq!(metadata, &vec![("es.index".to_string(), vec!["cz:zz-g".to_string()])]);
        // a shard without an active copy fails on no node
        let e = EsException::new("no_shard_available_action_exception", "no copy", 503);
        assert_eq!(wire_shard_failure("n1", "u1".into(), 0, "zz-g", e, None).shard.unwrap().node_id, None);
    }

    #[test]
    fn queries_print_as_their_builders_do() {
        let match_query = Query {
            boost: 1.0,
            name: Some("q1".into()),
            kind: QueryKind::Match(Box::new(search::MatchQuery {
                field: "foo".into(),
                value: Generic::String("bar baz".into()),
                operator: 1,
                prefix_length: 0,
                max_expansions: 50,
                fuzzy_transpositions: true,
                lenient: false,
                zero_terms_query: 0,
                analyzer: None,
                minimum_should_match: None,
                fuzzy_rewrite: None,
                fuzziness: None,
                auto_generate_synonyms_phrase_query: true,
            })),
        };
        assert_eq!(query_json(&match_query).unwrap().to_string(), r#"{"match":{"foo":{"query":"bar baz","operator":"AND","_name":"q1"}}}"#);
        let range = Query {
            boost: 1.0,
            name: None,
            kind: QueryKind::Range(Box::new(search::RangeQuery {
                field: "n".into(),
                from: Generic::Int(3),
                to: Generic::Int(10),
                include_lower: true,
                include_upper: false,
                time_zone: None,
                format: None,
                relation: None,
            })),
        };
        let term = Query {
            boost: 2.0,
            name: None,
            kind: QueryKind::Term { field: "foo".into(), value: Generic::BytesRef(b"bar".to_vec()), case_insensitive: false },
        };
        let bool_query = Query {
            boost: 1.0,
            name: None,
            kind: QueryKind::Bool(Box::new(search::BoolQuery {
                must: vec![term],
                must_not: Vec::new(),
                should: Vec::new(),
                filter: vec![range],
                adjust_pure_negative: true,
                minimum_should_match: None,
            })),
        };
        assert_eq!(
            query_json(&bool_query).unwrap().to_string(),
            r#"{"bool":{"must":[{"term":{"foo":{"value":"bar","boost":2.0}}}],"filter":[{"range":{"n":{"gte":3,"lt":10,"boost":1.0}}}],"boost":1.0}}"#
        );
    }

    #[test]
    fn shard_names_give_their_numbers() {
        assert_eq!(shard_number("[zz-cc1][1]"), Some(1));
        assert_eq!(shard_number("[a[b]][12]"), Some(12));
        assert_eq!(shard_number("nope"), None);
    }
}
