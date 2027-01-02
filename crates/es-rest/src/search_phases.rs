// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchQueryThenFetchAsyncAction.java (registerNodeSearchAction,
//     executeShardTasks, buildShardSearchRequest, QueryPerNodeState:
//     writeSuccessfulResponse, maybeFreeContext)
//   action/search/QueryPhaseResultConsumer.java (hasTopDocs, partialReduce,
//     consumePartialMergeResultDataNode)
//   action/search/SearchPhaseController.java (mergeTopDocs, getTopDocsSize,
//     TopDocsStats.add)
//   action/search/SearchRequest.java (resolveTrackTotalHitsUpTo)
//   action/search/SearchTransportService.java (the fetch and free context
//     handlers)
//   search/SearchService.java (executeFetchPhase: the context freed after
//     the fetch; freeReaderContext; the reader context's default keep
//     alive; shortcutDocIdsToLoad: a one-shard fetch's completion options)
//   search/query/QuerySearchResult.java (hasSearchContext, hasSuggestHits)
//   search/SearchContextMissingException.java
//   search/SearchService.java (executeQueryPhase: the null result of a
//     shard that cannot match, the fetch of a search of one shard)
//   search/query/QuerySearchResult.java (nullInstance)
//   search/SearchService.java (executeDfsPhase, executeQueryPhase of a
//     QuerySearchRequest, executeFetchPhase: the aggregated DFS),
//     search/dfs/DfsPhase.java (collectStatistics),
//     search/internal/LegacyReaderContext.java (getShardSearchRequest)
//   search/SearchService.java (canMatch(CanMatchNodeRequest), canMatch)
//   search/SearchService.java (executeQueryPhase and executeFetchPhase of
//     an InternalScrollSearchRequest, executeFetchPhase of a
//     ShardFetchRequest: the scroll's last emitted document),
//     search/query/QueryPhaseCollectorManager.java (a search of one shard
//     knows its last emitted document), search/internal/ScrollContext.java
//   common/lucene/Lucene.java (TopDocs.merge of field documents:
//     mergeTopDocs over TopFieldDocs)
//   lucene/grouping/TopFieldGroups.java (merge: a collapse's groups),
//     search/query/QueryPhaseCollectorManager.java (forCollapsing,
//     numDocs over the rescore windows), search/SearchService.java
//     (hasSearchContext: the context of a shard without hits freed)
//   search/fetch/subphase/FetchScorePhase.java, search/fetch/FetchContext.java
//     (the fetched hits scored when sorted with track_scores)
//   action/search/QueryPhaseResultConsumer.java (consumePartialMergeResultDataNode,
//     partialReduce: the shards' aggregations in shard index order),
//     SearchQueryThenFetchAsyncAction.java (writeReductionFailureResponse:
//     the contexts released)
//
// The search phases a node that joined this one runs against this node's
// shards. The query of a node's shards (search[query][n]) runs each shard
// as a search of that shard alone - the request's source with the top
// from + size documents and no offset - and keeps the shard's hits, in
// their order, as its search context; a document's number in the context
// is its place in that order, which ties as the shard's doc ids do. The
// node then reduces the shard results as Elasticsearch's data node does:
// the top documents of all of them by score, or for a sorted search by
// their sort values (field documents, with the shard's merged sort fields
// and formats), equal ones by shard, then document, with the
// coordinator's shard indices, and the hit statistics.
// A shard none of whose documents made the top has its context freed at
// once, its id still reported (as Elasticsearch's data node reports it).
// The fetch (search[phase/fetch/id]) answers the context's hits the
// coordinator picked, in its order, without score or shard, and frees the
// context; a free context request releases one. The can-match phase
// (search[can_match][n]) answers whether the request can match on each
// shard, as this node's own pre-filter decides it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use core_codec_lucene::statistics::{CollectionStats, SearcherStatistics, TermStats};
use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_transport::dfs::{DfsResult, FieldStatistic, QuerySearchRequest, TermStatistic};
use es_transport::exception::{from_es_exception, WireException};
use es_transport::search::{SearchHit, WireError};
use es_transport::search_phases::{
    read_free_context_request, write_can_match_response, write_fetch_result, write_free_context_response,
    write_node_query_reduction_failure, write_node_query_response, CanMatchNodeRequest, CanMatchShard, CanMatchShardResponse,
    ContextId, FetchRequest, LastEmittedDoc, NodeQueryRequest, ScoreDoc, ScrollFetchRequest, ScrollQueryRequest, ShardQueryResult, ShardSearchRequest, ShardTopDocs, TopDocs, TopDocsStats, FREE_CONTEXT_ACTION_NAME,
};
use es_transport::server::RequestHandler;
use es_transport::version::TransportVersion;

use crate::action::Node;

/// SearchService.DEFAULT_SIZE and DEFAULT_FROM
const DEFAULT_SIZE: i32 = 10;
const DEFAULT_FROM: i32 = 0;
/// SearchContext.DEFAULT_TRACK_TOTAL_HITS_UP_TO, TRACK_TOTAL_HITS_ACCURATE,
/// TRACK_TOTAL_HITS_DISABLED
const DEFAULT_TRACK_TOTAL_HITS_UP_TO: i32 = 10_000;
const TRACK_TOTAL_HITS_ACCURATE: i32 = i32::MAX;
const TRACK_TOTAL_HITS_DISABLED: i32 = -1;

/// A request that could not be read: one that holds what this node does
/// not handle yet fails as not supported, a malformed one as an illegal
/// state
fn unreadable(e: WireError) -> WireException {
    match e {
        WireError::NotSupported(_) => from_es_exception(&EsException::not_supported(e.to_string())),
        WireError::Stream(e) => WireException::illegal_state(e.0),
    }
}

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// A shard's kept search context: its hits in order, and when it was last
/// used (the reader context's keep alive runs from then)
struct PhaseContext {
    hits: Vec<SearchHit>,
    /// the Lucene doc id of each hit
    docs: Vec<i32>,
    /// the hits keep their scores in the fetch (FetchContext.fetchScores)
    fetch_scores: bool,
    /// each rescorer's rescored documents, as the query result named them
    rescored: Vec<(i32, Vec<i32>)>,
    /// after a DFS phase, the statistics the query scored with
    statistics: Option<Arc<SearcherStatistics>>,
    last_access: Instant,
    keep_alive_ms: i64,
}

/// The query-then-fetch contexts of this node's shards, by session and id
/// (SearchService.activeReaders, the ones a batched query opens)
fn contexts() -> &'static Mutex<HashMap<(String, i64), PhaseContext>> {
    static CONTEXTS: OnceLock<Mutex<HashMap<(String, i64), PhaseContext>>> = OnceLock::new();
    CONTEXTS.get_or_init(Default::default)
}

/// SearchService's Reaper: the contexts unused for longer than their keep
/// alive are freed (checked as contexts are opened)
fn reap(map: &mut HashMap<(String, i64), PhaseContext>) {
    map.retain(|_, c| (c.last_access.elapsed().as_millis() as i64) < c.keep_alive_ms);
}

pub(crate) fn free(node: &Node, id: &ContextId) -> bool {
    let key = (id.session_id.clone(), id.id);
    let freed = contexts().lock().unwrap().remove(&key).is_some();
    let freed = dfs_contexts().lock().unwrap().remove(&key).is_some() || freed;
    // a scroll's shard context, or a point in time's
    let freed = node.scrolls.free(&id.session_id, id.id) || freed;
    (id.session_id == node.scrolls.session_id() && node.pits.free(id.id)) || freed
}

/// The handler of a shard's opening of a point in time
/// (indices:data/read/open_reader_context): the context's id
pub fn open_reader_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let r = es_transport::search_phases::OpenReaderRequest::read_request(body, version).map_err(unreadable)?;
        let c = node.open_shard_pit(&r.shard_id, r.keep_alive.millis()).map_err(|e| from_es_exception(&e))?;
        Ok(es_transport::search_phases::write_open_reader_response(&ContextId { id: c.id, session_id: c.session_id, searcher_id: c.searcher_id }))
    })
}

/// A scroll's step in a shard's query phase: none, the opening search
/// (which keeps the shard's scroll context), or a later round of a context
pub(crate) enum ScrollStep {
    None,
    Open,
    Round { context: ContextId, keep_alive_ms: Option<i64> },
}

/// How a shard's query phase answers: as a search's query (with its fetch
/// when the search has one shard), or as a scroll round's query, or query
/// and fetch, the shard named before the result
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Search,
    ScrollQuery,
    ScrollQueryFetch,
}

/// A shard's context between its DFS and query phases: the search it
/// runs, and when it was last used
struct DfsContext {
    request: ShardSearchRequest,
    last_access: Instant,
    keep_alive_ms: i64,
}

/// The contexts the DFS phase opened, by session and id
fn dfs_contexts() -> &'static Mutex<HashMap<(String, i64), DfsContext>> {
    static CONTEXTS: OnceLock<Mutex<HashMap<(String, i64), DfsContext>>> = OnceLock::new();
    CONTEXTS.get_or_init(Default::default)
}

/// The keep alive of a shard request's context: the request's, else
/// search.default_keep_alive
fn keep_alive_ms(node: &Node, r: &ShardSearchRequest) -> i64 {
    r.keep_alive
        .map(|t| t.millis())
        .unwrap_or_else(|| node.indices.as_ref().map_or(300_000, |i| i.cluster_settings().default_keep_alive_ms()))
}

/// SearchContextMissingException
fn context_missing(id: &ContextId) -> EsException {
    EsException::new(
        "search_context_missing_exception",
        format!("No search context found for id [[{}][{}] searcherId [{}]]", id.session_id, id.id, id.searcher_id.as_deref().unwrap_or("null")),
        404,
    )
}

/// The handler of the batched query phase
pub fn node_query_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = NodeQueryRequest::read_request(body, version).map_err(unreadable)?;
        node_query(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

/// One shard's outcome: its result, its score documents (place, score)
/// and the hits its context keeps
struct ShardOutcome {
    total: i64,
    lower_bound: bool,
    max_score: f32,
    timed_out: bool,
    terminated_early: Option<bool>,
    hits: Vec<SearchHit>,
    /// the Lucene doc id of each hit
    docs: Vec<i32>,
    /// a sorted search's sort and its hits' sort values
    sorted: Option<crate::sort::WireSorted>,
    /// the shard's aggregation results
    aggs: Option<Vec<es_transport::aggregations::InternalAggregation>>,
    /// a collapsed search's groups (its hits, in order)
    groups: Option<crate::collapse::WireGroups>,
    /// each rescorer's rescored documents (RescoreDocIds)
    rescored: Vec<(i32, Vec<i32>)>,
    /// the shard's suggestions
    suggest: Option<Vec<es_transport::search::SuggestionResult>>,
    /// the hits of its completion options, each with its document
    suggest_hits: Vec<(i32, SearchHit)>,
    /// a scroll's shard context
    scroll: Option<ContextId>,
}

/// SearchRequest.resolveTrackTotalHitsUpTo
fn track_total_hits_up_to(r: &NodeQueryRequest) -> i32 {
    if r.search.scroll.is_some() {
        return TRACK_TOTAL_HITS_ACCURATE;
    }
    match &r.search.source {
        None => DEFAULT_TRACK_TOTAL_HITS_UP_TO,
        Some(s) => s.track_total_hits_up_to.unwrap_or(DEFAULT_TRACK_TOTAL_HITS_UP_TO),
    }
}

fn node_query(node: &Node, r: &NodeQueryRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let scroll = r.search.scroll.is_some();
    let source = r.search.source.as_ref();
    let (from, size) = match source {
        Some(s) => (if s.from == -1 { DEFAULT_FROM } else { s.from }, if s.size == -1 { DEFAULT_SIZE } else { s.size }),
        None => (DEFAULT_FROM, DEFAULT_SIZE),
    };
    // getTopDocsSize: what each shard collects and the node keeps
    let top_n = from + size;
    // SearchSourceBuilder.isSuggestOnly (a query is the source's one sub
    // search; no knn or other sub searches reach here): the query phase
    // only suggests, leaving the result's from and size 0 and its EWMA and
    // queue size unset (-1)
    let suggest_only = source.is_some_and(|s| s.suggest.is_some() && s.aggregations.is_none() && s.query.is_none());
    // QueryPhaseResultConsumer.hasTopDocs: a search that wants hits
    let has_top_docs = source.is_none() || size != 0;
    let indices = node.indices.as_ref().ok_or_else(|| EsException::internal("a managed index without the indices service"))?;
    // a scroll's contexts live as long as its keep alive
    let keep_alive_ms = r.search.scroll.map(|t| t.millis()).unwrap_or_else(|| indices.cluster_settings().default_keep_alive_ms());
    let mut outcomes: Vec<Result<ShardOutcome, EsException>> = Vec::with_capacity(r.shards.len());
    for shard in &r.shards {
        outcomes.push(query_shard(node, r, shard, top_n, None, if scroll { &ScrollStep::Open } else { &ScrollStep::None }));
    }
    // the reduction: the shards' top documents merged (by score or sort
    // values, then the data node's index of the shard, then the document),
    // each then given the coordinator's shard index
    let track_scores = source.is_some_and(|s| s.track_scores);
    let sort = outcomes.iter().find_map(|o| o.as_ref().ok().and_then(|o| o.sorted.as_ref())).map(|w| w.sort.clone());
    // a collapse's: the sort its groups are in (TopFieldGroups)
    // (a search that wants no hits does not collapse)
    let group_sort = outcomes
        .iter()
        .find_map(|o| o.as_ref().ok().and_then(|o| o.groups.as_ref()))
        .filter(|_| has_top_docs)
        .map(|g| g.sorted.sort.clone());
    let collapse_field = source.and_then(|s| s.collapse.as_ref()).map(|c| c.field.clone());
    let mut stats = TopDocsStats {
        track_total_hits_up_to: track_total_hits_up_to(r),
        max_score: f32::NEG_INFINITY,
        total_hits: 0,
        lower_bound: false,
        fetch_hits: 0,
        timed_out: false,
        terminated_early: None,
    };
    let rescore_docs = source
        .and_then(|s| s.rescorers.as_ref())
        .and_then(|r| r.iter().map(|x| x.window_size.unwrap_or(crate::rescore::DEFAULT_WINDOW_SIZE)).max())
        .map(|w| w.max(top_n));
    let mut docs: Vec<(usize, i32)> = Vec::new();
    let mut merged_total = 0i64;
    let mut merged_lower_bound = false;
    for (local, outcome) in outcomes.iter().enumerate() {
        let Ok(o) = outcome else { continue };
        // TopDocsStats.add
        if stats.track_total_hits_up_to != TRACK_TOTAL_HITS_DISABLED {
            stats.total_hits += o.total;
            stats.lower_bound |= o.lower_bound;
        }
        // a rescored shard's top docs: max(from + size, each window) of its
        // matches (QueryPhaseCollectorManager widens numDocs to the windows);
        // a collapsed shard's are its groups
        stats.fetch_hits += match rescore_docs {
            Some(n) if !o.hits.is_empty() && o.groups.is_none() => o.total.min(i64::from(n)),
            _ => o.hits.len() as i64,
        };
        if !o.max_score.is_nan() {
            stats.max_score = stats.max_score.max(o.max_score);
        }
        stats.timed_out |= o.timed_out;
        if let Some(t) = o.terminated_early {
            stats.terminated_early = Some(stats.terminated_early.unwrap_or(false) || t);
        }
        // mergeTopDocs merges the shards with documents alone (nonEmptyDocs):
        // a shard whose hits came before search_after adds no total
        if has_top_docs && !o.hits.is_empty() {
            merged_total += o.total;
            merged_lower_bound |= o.lower_bound;
            docs.extend((0..o.hits.len()).map(|place| (local, place as i32)));
        }
    }
    let outcome = |local: usize| outcomes[local].as_ref().expect("a shard with hits");
    let sorted_hit = |(local, place): (usize, i32)| &outcome(local).sorted.as_ref().expect("a sorted shard").hits[place as usize];
    let groups = |local: usize| outcome(local).groups.as_ref().expect("a collapsed shard");
    // TopDocs.merge: by score (or the sort), ties by shard, then document
    // (TopFieldGroups.merge: by the groups' sort, ties by shard, then the
    // place in the shard)
    docs.sort_by(|&a, &b| {
        match (&group_sort, &sort) {
            (Some(g), _) => g.compare(&groups(a.0).sorted.hits[a.1 as usize].values, &groups(b.0).sorted.hits[b.1 as usize].values),
            (None, Some(sort)) => sort.compare(&sorted_hit(a).values, &sorted_hit(b).values),
            (None, None) => outcome(b.0).hits[b.1 as usize].score.total_cmp(&outcome(a.0).hits[a.1 as usize].score),
        }
        .then(a.0.cmp(&b.0))
        .then(a.1.cmp(&b.1))
    });
    // TopFieldGroups.merge: a group another shard's doc already stands for
    // is skipped
    if group_sort.is_some() {
        let mut seen = std::collections::HashSet::new();
        docs.retain(|&(local, place)| seen.insert(&groups(local).keys[place as usize]));
    }
    docs.truncate(top_n.max(0) as usize);
    let top_docs = if has_top_docs && !docs.is_empty() {
        let score_docs = docs
            .iter()
            .map(|&(local, place)| {
                let shard_index = r.shards[local].shard_index;
                let doc = outcome(local).docs[place as usize];
                if let Some(g) = &group_sort {
                    // SinglePassGroupingCollector.getTopGroups: a group
                    // doc's score is its _score sort value, else NaN
                    let h = &groups(local).sorted.hits[place as usize];
                    let score = match g.score_index().map(|j| &h.values[j]) {
                        Some(crate::sort::SortValue::Float(f)) => *f,
                        _ => f32::NAN,
                    };
                    return ScoreDoc { doc, score, shard_index, fields: h.values.iter().map(crate::sort::SortValue::wire).collect() };
                }
                match &sort {
                    // a field document goes without a score (the fetch
                    // phase scores the hits of a search with track_scores)
                    Some(_) => {
                        let h = sorted_hit((local, place));
                        ScoreDoc { doc, score: f32::NAN, shard_index, fields: h.values.iter().map(crate::sort::SortValue::wire).collect() }
                    }
                    None => ScoreDoc { doc, score: outcome(local).hits[place as usize].score, shard_index, fields: Vec::new() },
                }
            })
            .collect();
        let sort_fields = group_sort.as_ref().or(sort.as_ref()).map(|s| s.merge_sort_fields()).transpose()?;
        let collapse = match (&group_sort, &collapse_field) {
            (Some(_), Some(field)) => {
                Some((field.clone(), docs.iter().map(|&(local, place)| groups(local).keys[place as usize].wire()).collect()))
            }
            _ => None,
        };
        Some(TopDocs { total_hits: merged_total, lower_bound: merged_lower_bound, sort_fields, score_docs, collapse })
    } else {
        None
    };
    // QueryPhaseResultConsumer.consumePartialMergeResultDataNode: the
    // shards' aggregations partially reduced, in shard index order
    let mut shard_aggs: Vec<(i32, Vec<es_transport::aggregations::InternalAggregation>)> = Vec::new();
    for (local, outcome) in outcomes.iter_mut().enumerate() {
        if let Ok(o) = outcome {
            if let Some(a) = o.aggs.take() {
                shard_aggs.push((r.shards[local].shard_index, a));
            }
        }
    }
    shard_aggs.sort_by_key(|(index, _)| *index);
    // a failed reduction goes back in place of the merge result, the
    // shards' contexts released
    let reduced_aggs = crate::aggs::wire::partial_reduce(shard_aggs.into_iter().map(|(_, a)| a).collect());
    let relevant: Vec<bool> = (0..r.shards.len()).map(|local| docs.iter().any(|d| d.0 == local)).collect();
    // each shard's result: its context, kept when one of its documents
    // made the top (maybeFreeContext). A shard with hits none of which made
    // it has its live context freed and its id cleared; a shard without
    // hits had its context freed by the query phase (hasSearchContext), so
    // freeing it again fails and its id stays. A shard with completion
    // options keeps its context for their fetch (hasSuggestHits)
    let mut results = Vec::with_capacity(outcomes.len());
    let session_id = node.scrolls.session_id().to_string();
    let mut map = contexts().lock().unwrap();
    reap(&mut map);
    for (local, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Err(e) => results.push(Err(from_es_exception(&e))),
            Ok(o) => {
                let suggest_hits = !o.suggest_hits.is_empty();
                // a scroll's contexts all stay (maybeFreeContext), each its
                // shard's scroll context, which keeps its shard's query for
                // the later rounds
                let id = match &o.scroll {
                    Some(c) => {
                        let mut one = r.clone();
                        one.shards = vec![r.shards[local].clone()];
                        if !node.scrolls.set_coordinated(&c.session_id, c.id, one) {
                            results.push(Err(from_es_exception(&context_missing(c))));
                            continue;
                        }
                        c.id
                    }
                    None => match &r.shards[local].context_id {
                        Some(c) => c.id,
                        None => node.scrolls.next_context_id(),
                    },
                };
                // (a point in time's context stays too: isPartOfPIT)
                let pit = r.shards[local].context_id.is_some();
                let cleared = !o.hits.is_empty() && !relevant[local] && !suggest_hits && !scroll && !pit;
                let kept_top_docs = (!has_top_docs).then(|| ShardTopDocs::empty(o.total, o.lower_bound, o.max_score));
                // a collapse's formats: Sort.RELEVANCE's (RAW) when the
                // request does not sort
                let shard_sort = match (o.groups.as_ref().filter(|_| has_top_docs), &o.sorted) {
                    (Some(g), _) => Some((g.sorted.sort.doc_value_formats()?, g.sorted.sort.merge_sort_fields()?)),
                    (None, Some(w)) => Some((w.sort.doc_value_formats()?, w.sort.merge_sort_fields()?)),
                    (None, None) => None,
                };
                if (relevant[local] || suggest_hits || (scroll && !o.hits.is_empty())) && reduced_aggs.is_ok() {
                    // FetchContext.fetchScores: a sorted search with
                    // track_scores scores its hits in the fetch phase
                    let fetch_scores = match &o.groups {
                        Some(g) => g.by_request_sort && track_scores,
                        None => sort.is_some() && track_scores,
                    };
                    let (mut hits, mut docs) = (o.hits, o.docs);
                    for (doc, hit) in o.suggest_hits {
                        docs.push(doc);
                        hits.push(hit);
                    }
                    map.insert(
                        (session_id.clone(), id),
                        PhaseContext {
                            hits,
                            docs,
                            fetch_scores,
                            rescored: o.rescored.clone(),
                            statistics: None,
                            last_access: Instant::now(),
                            keep_alive_ms,
                        },
                    );
                }
                results.push(Ok(ShardQueryResult {
                    context_id: (!cleared).then(|| ContextId { id, session_id: session_id.clone(), searcher_id: None }),
                    from: if suggest_only { 0 } else { from },
                    size: if suggest_only { 0 } else { size },
                    top_docs: kept_top_docs,
                    sort: shard_sort,
                    timed_out: o.timed_out,
                    terminated_early: o.terminated_early,
                    // the search thread pool's task execution EWMA and
                    // queue, which this node does not measure
                    service_time_ewma: if suggest_only { -1 } else { 0 },
                    node_queue_size: if suggest_only { -1 } else { 0 },
                    rescore_doc_ids: o.rescored,
                    suggest: o.suggest,
                    empty_sort_formats: suggest_only,
                    aggs: None,
                    reduced: true,
                }));
            }
        }
    }
    drop(map);
    let mut out = StreamOut::new();
    match &reduced_aggs {
        Ok(aggs) => write_node_query_response(&results, top_docs.as_ref(), aggs.as_deref(), &stats, &mut out, version),
        Err(e) => write_node_query_reduction_failure(&results, &from_es_exception(e), &mut out, version),
    }
    .map_err(|e| EsException::not_supported(e.to_string()))?;
    Ok(out.into_bytes())
}

/// The handler of the query phase of one shard (search[phase/query]):
/// what a coordinator sends a node that holds one shard of its search
pub fn query_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = ShardSearchRequest::read_request(body, version).map_err(unreadable)?;
        shard_query(&node, &request, version, None).map_err(|e| from_es_exception(&e))
    })
}

/// The handler of the DFS phase (search[phase/dfs])
pub fn dfs_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = es_transport::dfs::read_dfs_request(body, version).map_err(unreadable)?;
        shard_dfs(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

/// The handler of the query phase after the DFS phase (search[phase/query/id])
pub fn query_id_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = QuerySearchRequest::read_request(body, version).map_err(unreadable)?;
        shard_query_id(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

/// The handler of a scroll round's query (search[phase/query/scroll]) or
/// query and fetch (search[phase/query+fetch/scroll])
pub fn query_scroll_handler(node: Arc<Node>, action: &'static str) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let r = ScrollQueryRequest::read_request(body, action).map_err(unreadable)?;
        let answer = if action == es_transport::search_phases::QUERY_FETCH_SCROLL_ACTION_NAME {
            Answer::ScrollQueryFetch
        } else {
            Answer::ScrollQuery
        };
        scroll_round(&node, &r, version, answer).map_err(|e| from_es_exception(&e))
    })
}

/// A scroll round of one of this node's shards for this node's own
/// coordination: its query, or query and fetch
pub(crate) fn shard_scroll_round(node: &Node, r: &ScrollQueryRequest, version: TransportVersion, query_and_fetch: bool) -> Result<Vec<u8>, EsException> {
    scroll_round(node, r, version, if query_and_fetch { Answer::ScrollQueryFetch } else { Answer::ScrollQuery })
}

/// SearchService.executeQueryPhase (or executeFetchPhase) of an
/// InternalScrollSearchRequest: the next round of a shard's scroll
/// context, the query its opening search had, the context's keep alive
/// renewed
fn scroll_round(node: &Node, r: &ScrollQueryRequest, version: TransportVersion, answer: Answer) -> Result<Vec<u8>, EsException> {
    let Some(request) = node.scrolls.coordinated(&r.context_id.session_id, r.context_id.id) else {
        return Err(context_missing(&r.context_id));
    };
    let keep_alive_ms = r.scroll.map(|t| t.millis());
    let kept = keep_alive_ms.unwrap_or_else(|| node.indices.as_ref().map_or(300_000, |i| i.cluster_settings().default_keep_alive_ms()));
    let step = ScrollStep::Round { context: r.context_id.clone(), keep_alive_ms };
    shard_phase(node, &request, version, None, step, answer, kept)
}

/// What this node refuses of a shard request
fn check_shard_request(r: &ShardSearchRequest) -> Result<(), EsException> {
    if !r.enable_shard_results_skip_request {
        return Err(not_supported("a query phase whose result carries its shard request"));
    }
    if r.wait_for_checkpoint != -2 {
        return Err(not_supported("a query phase that waits for a checkpoint"));
    }
    Ok(())
}

/// SearchService.executeDfsPhase: the statistics the shard's query and
/// rescore queries read (DfsPhase.collectStatistics), the fields in the
/// order of the HashMap Elasticsearch gathers them in, the terms by field
/// and bytes (Elasticsearch's order follows their salted hashes); the
/// context, holding the shard's search, is kept for the query phase
pub(crate) fn shard_dfs(node: &Node, r: &ShardSearchRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    // (knn searches and profiling, which the DFS phase also answers, are
    // refused as the source is read)
    check_shard_request(r)?;
    if r.reader_id.is_some() {
        return Err(not_supported("the DFS phase of a point in time's context"));
    }
    crate::shard_get::index_service_safe(node, &r.shard_id)?;
    let mut search = shard_search_of(r);
    search.indices = vec![r.shard_id.index.clone()];
    search.preference = Some(format!("_shards:{}", r.shard_id.shard));
    let (stats, max_doc) = crate::remote_search::dfs_shard(node, &search, filtering_of(&r.alias_filter)).map_err(one_shard_failure)?;
    let mut terms: Vec<TermStatistic> = stats
        .terms
        .iter()
        .map(|((field, term), t)| TermStatistic {
            field: field.clone(),
            term: term.clone(),
            doc_freq: t.doc_freq as i64,
            total_term_freq: t.total_term_freq as i64,
        })
        .collect();
    terms.sort_by(|a, b| (&a.field, &a.term).cmp(&(&b.field, &b.term)));
    let mut names: Vec<&str> = stats.fields.keys().map(String::as_str).collect();
    names.sort_unstable();
    let fields = core_codec_lucene::java_hash::hash_map_order(&names)
        .into_iter()
        .map(|i| {
            let c = &stats.fields[names[i]];
            FieldStatistic {
                field: names[i].to_string(),
                max_doc: c.max_doc as i64,
                doc_count: c.doc_count as i64,
                sum_total_term_freq: c.sum_total_term_freq as i64,
                sum_doc_freq: c.sum_doc_freq as i64,
            }
        })
        .collect();
    let session_id = node.scrolls.session_id().to_string();
    let id = node.scrolls.next_context_id();
    let context_id = ContextId { id, session_id: session_id.clone(), searcher_id: None };
    {
        let mut map = dfs_contexts().lock().unwrap();
        map.retain(|_, c| (c.last_access.elapsed().as_millis() as i64) < c.keep_alive_ms);
        map.insert((session_id, id), DfsContext { request: r.clone(), last_access: Instant::now(), keep_alive_ms: keep_alive_ms(node, r) });
    }
    let mut out = StreamOut::new();
    es_transport::dfs::write_dfs_result(&DfsResult { context_id, terms, fields, max_doc }, &mut out, version);
    Ok(out.into_bytes())
}

/// SearchService.executeQueryPhase of a QuerySearchRequest: the search the
/// DFS phase kept, its query scoring with the statistics of every shard
/// (an aggregated DFS's own, the shard's for what it does not hold), the
/// result in the same context
pub(crate) fn shard_query_id(node: &Node, r: &QuerySearchRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let key = (r.context_id.session_id.clone(), r.context_id.id);
    let context = {
        let mut map = dfs_contexts().lock().unwrap();
        map.retain(|_, c| (c.last_access.elapsed().as_millis() as i64) < c.keep_alive_ms);
        map.remove(&key)
    };
    let Some(context) = context else {
        return Err(context_missing(&r.context_id));
    };
    // LegacyReaderContext.getShardSearchRequest: the context's search, with
    // the source of the one sent back (a top level knn search changes it
    // after the DFS phase)
    let mut request = context.request;
    if let Some(sent) = &r.shard_request {
        request.source = sent.source.clone();
    }
    shard_query(node, &request, version, Some((r.context_id.clone(), Arc::new(statistics_of(&r.dfs)))))
}

/// An aggregated DFS's statistics, as a searcher is given them
fn statistics_of(dfs: &es_transport::dfs::AggregatedDfs) -> SearcherStatistics {
    let mut statistics = SearcherStatistics::default();
    for t in &dfs.terms {
        statistics.terms.insert(
            (t.field.clone(), t.term.clone()),
            TermStats { doc_freq: t.doc_freq.max(0) as u64, total_term_freq: t.total_term_freq.max(0) as u64 },
        );
    }
    for f in &dfs.fields {
        statistics.fields.insert(
            f.field.clone(),
            CollectionStats {
                max_doc: f.max_doc.max(0) as u64,
                doc_count: f.doc_count.max(0) as u64,
                sum_total_term_freq: f.sum_total_term_freq.max(0) as u64,
                sum_doc_freq: f.sum_doc_freq.max(0) as u64,
            },
        );
    }
    statistics
}

/// The search of a shard request, as the search action of this node reads
/// one
fn shard_search_of(r: &ShardSearchRequest) -> es_transport::search::SearchRequest {
    es_transport::search::SearchRequest {
        parent_task: None,
        search_type: r.search_type,
        indices: r.original_indices.indices.clone(),
        // the slices the shard filters by (SliceIndexing.sliceToRouting)
        routing: r.slice_routing.clone().filter(|s| s != es_data::slice::SLICE_ALL),
        preference: None,
        scroll: None,
        source: r.source.clone(),
        indices_options: r.original_indices.options,
        request_cache: r.request_cache,
        batched_reduce_size: 512,
        max_concurrent_shard_requests: 5,
        pre_filter_shard_size: None,
        allow_partial_search_results: Some(r.allow_partial_search_results),
        local_cluster_alias: r.cluster_alias.clone(),
        absolute_start_millis: r.now_in_millis,
        final_reduce: true,
        ccs_minimize_roundtrips: false,
        wait_for_checkpoints: Vec::new(),
        // SearchRequest.DEFAULT_WAIT_FOR_CHECKPOINTS_TIMEOUT
        wait_for_checkpoints_timeout: es_transport::search::TimeValue { duration: 30, unit: 3 },
        force_synthetic_source: r.force_synthetic_source,
        project_routing: None,
        routing_from_slice: r.slice_routing.is_some(),
    }
}

/// SearchService.executeQueryPhase for one shard: a request that may be
/// answered with a null result is, when the query cannot match there;
/// otherwise the shard's query runs as in a node's batched query, and its
/// result carries its own top documents and aggregations. A search of one
/// shard fetches its hits at once (QueryFetchSearchResult) and frees its
/// context; otherwise the context is kept for the fetch when the shard
/// has hits. After a DFS phase (`dfs`: its context and the summed
/// statistics) the query scores with those statistics, in that context.
pub(crate) fn shard_query(
    node: &Node,
    r: &ShardSearchRequest,
    version: TransportVersion,
    dfs: Option<(ContextId, Arc<SearcherStatistics>)>,
) -> Result<Vec<u8>, EsException> {
    check_shard_request(r)?;
    let search = shard_search_of(r);
    // the shortcut of a request that may go unanswered (its shard skipped)
    if dfs.is_none() && r.can_return_null_response_if_match_no_docs && r.alias_filter.filter.is_none() {
        crate::shard_get::index_service_safe(node, &r.shard_id)?;
        let mut one = search.clone();
        one.indices = vec![r.shard_id.index.clone()];
        one.preference = Some(format!("_shards:{}", r.shard_id.shard));
        let (can_match, _) = crate::remote_search::can_match(node, &one).unwrap_or((true, None));
        if !can_match {
            // QuerySearchResult.nullInstance
            let mut out = StreamOut::new();
            out.write_bool(true);
            return Ok(out.into_bytes());
        }
    }
    let mut search = search;
    search.scroll = r.scroll;
    let request = NodeQueryRequest {
        parent_task: r.parent_task.clone(),
        shards: vec![es_transport::search_phases::ShardToQuery {
            boost: r.index_boost,
            original_indices: r.original_indices.indices.clone(),
            shard_index: r.shard_request_index,
            shard_id: r.shard_id.clone(),
            context_id: r.reader_id.clone(),
            split_shard_count_summary: r.split_shard_count_summary,
        }],
        search,
        alias_filters: vec![(r.shard_id.index_uuid.clone(), r.alias_filter.clone())],
        total_shards: r.number_of_shards,
        absolute_start_millis: r.now_in_millis,
        local_cluster_alias: r.cluster_alias.clone(),
        skip_shard_request: r.enable_shard_results_skip_request,
    };
    let step = if r.scroll.is_some() { ScrollStep::Open } else { ScrollStep::None };
    shard_phase(node, &request, version, dfs, step, Answer::Search, keep_alive_ms(node, r))
}

/// The query phase of the one shard of `request`, answered as `answer`
/// says; a shard's kept context lives `keep_alive_ms`
fn shard_phase(
    node: &Node,
    request: &NodeQueryRequest,
    version: TransportVersion,
    dfs: Option<(ContextId, Arc<SearcherStatistics>)>,
    step: ScrollStep,
    answer: Answer,
    keep_alive_ms: i64,
) -> Result<Vec<u8>, EsException> {
    let source = request.search.source.as_ref();
    let (from, size) = match source {
        Some(s) => (if s.from == -1 { DEFAULT_FROM } else { s.from }, if s.size == -1 { DEFAULT_SIZE } else { s.size }),
        None => (DEFAULT_FROM, DEFAULT_SIZE),
    };
    // the shard's top documents: from + size, or each rescorer's window
    // when wider (QueryPhaseCollectorManager widens numDocs to the
    // windows), all of them in the result
    let top_n = source
        .and_then(|s| s.rescorers.as_ref())
        .and_then(|rs| rs.iter().map(|x| x.window_size.unwrap_or(crate::rescore::DEFAULT_WINDOW_SIZE)).max())
        .map_or(from + size, |w| w.max(from + size));
    let suggest_only = source.is_some_and(|s| s.suggest.is_some() && s.aggregations.is_none() && s.query.is_none());
    let has_top_docs = source.is_none() || size != 0;
    let o = query_shard(node, request, &request.shards[0], top_n, dfs.as_ref().map(|(_, s)| s.clone()), &step)?;
    let track_scores = source.is_some_and(|s| s.track_scores);
    // a collapse's groups (a search that wants no hits does not collapse)
    let groups = o.groups.as_ref().filter(|_| has_top_docs);
    let shard_sort = match (groups, &o.sorted) {
        (Some(g), _) => Some((g.sorted.sort.doc_value_formats()?, g.sorted.sort.merge_sort_fields()?)),
        (None, Some(w)) => Some((w.sort.doc_value_formats()?, w.sort.merge_sort_fields()?)),
        (None, None) => None,
    };
    // the shard's top documents (TopDocsAndMaxScore)
    let mut top_docs = ShardTopDocs::empty(o.total, o.lower_bound, o.max_score);
    if has_top_docs {
        for place in 0..o.hits.len() {
            let doc = o.docs[place];
            let d = match (groups, &o.sorted) {
                (Some(g), _) => {
                    // a group doc's score is its _score sort value, else NaN
                    let h = &g.sorted.hits[place];
                    let score = match g.sorted.sort.score_index().map(|j| &h.values[j]) {
                        Some(crate::sort::SortValue::Float(f)) => *f,
                        _ => f32::NAN,
                    };
                    ScoreDoc { doc, score, shard_index: -1, fields: h.values.iter().map(crate::sort::SortValue::wire).collect() }
                }
                (None, Some(w)) => {
                    let h = &w.hits[place];
                    // a field document goes without a score
                    ScoreDoc { doc, score: f32::NAN, shard_index: -1, fields: h.values.iter().map(crate::sort::SortValue::wire).collect() }
                }
                (None, None) => ScoreDoc { doc, score: o.hits[place].score, shard_index: -1, fields: Vec::new() },
            };
            top_docs.score_docs.push(d);
        }
        if let (Some(g), Some(c)) = (groups, source.and_then(|s| s.collapse.as_ref())) {
            top_docs.collapse = Some((c.field.clone(), g.keys.iter().map(|k| k.wire()).collect()));
        }
    }
    let fetch_scores = match groups {
        Some(g) => g.by_request_sort && track_scores,
        None => o.sorted.is_some() && track_scores,
    };
    let context_id = match (&dfs, &o.scroll) {
        // a point in time's: its context
        _ if request.shards[0].context_id.is_some() => request.shards[0].context_id.clone().expect("a point in time context"),
        (Some((id, _)), _) => id.clone(),
        // a scroll's: its shard's scroll context, the request that opened
        // it kept for its later rounds
        (None, Some(id)) => {
            if matches!(step, ScrollStep::Open) && !node.scrolls.set_coordinated(&id.session_id, id.id, request.clone()) {
                return Err(context_missing(id));
            }
            id.clone()
        }
        (None, None) => ContextId { id: node.scrolls.next_context_id(), session_id: node.scrolls.session_id().to_string(), searcher_id: None },
    };
    let result = ShardQueryResult {
        context_id: Some(context_id.clone()),
        from: if suggest_only { 0 } else { from },
        size: if suggest_only { 0 } else { size },
        top_docs: Some(top_docs),
        sort: shard_sort,
        timed_out: o.timed_out,
        terminated_early: o.terminated_early,
        // the search thread pool's task execution EWMA and queue, which
        // this node does not measure
        service_time_ewma: if suggest_only { -1 } else { 0 },
        node_queue_size: if suggest_only { -1 } else { 0 },
        rescore_doc_ids: o.rescored.clone(),
        suggest: o.suggest,
        empty_sort_formats: suggest_only,
        aggs: o.aggs,
        reduced: false,
    };
    let mut out = StreamOut::new();
    if answer != Answer::Search {
        // SearchShardTarget, before the scroll round's result
        let shard = &request.shards[0].shard_id;
        es_transport::search::ShardTarget {
            node_id: Some(node.local.id.clone()),
            index: shard.index.clone(),
            index_uuid: shard.index_uuid.clone(),
            shard: shard.shard,
            cluster_alias: request.local_cluster_alias.clone(),
        }
        .write(&mut out);
    }
    // (a rank builder, which would keep the phases apart, is refused as the
    // source is read)
    let query_and_fetch = match answer {
        Answer::Search => request.total_shards == 1 && dfs.is_none(),
        Answer::ScrollQuery => false,
        Answer::ScrollQueryFetch => true,
    };
    if query_and_fetch {
        // the fetch of the hits from `from` to `from` + `size`, in their
        // order, then of the completion options' (shortcutDocIdsToLoad),
        // the context then freed (a scroll's kept)
        let page = o.hits.into_iter().zip(o.docs).skip(from.max(0) as usize).take(size.max(0) as usize);
        let hits: Vec<(i32, SearchHit)> = page
            .chain(o.suggest_hits.into_iter().map(|(doc, hit)| (hit, doc)))
            .map(|(mut hit, doc)| {
                if !fetch_scores {
                    hit.score = f32::NAN;
                }
                hit.shard = None;
                (doc, hit)
            })
            .collect();
        es_transport::search_phases::write_query_fetch_result(&result, &context_id, hits, &mut out, version)
    } else {
        // hasSearchContext: the shard's hits or its completion options'
        if !o.hits.is_empty() || !o.suggest_hits.is_empty() {
            let mut map = contexts().lock().unwrap();
            reap(&mut map);
            let (mut hits, mut docs) = (o.hits, o.docs);
            for (doc, hit) in o.suggest_hits {
                docs.push(doc);
                hits.push(hit);
            }
            map.insert(
                (context_id.session_id.clone(), context_id.id),
                PhaseContext {
                    hits,
                    docs,
                    fetch_scores,
                    rescored: o.rescored,
                    statistics: dfs.map(|(_, s)| s),
                    last_access: Instant::now(),
                    keep_alive_ms,
                },
            );
        }
        es_transport::search_phases::write_query_result(&result, &mut out, version)
    }
    .map_err(|e| EsException::not_supported(e.to_string()))?;
    Ok(out.into_bytes())
}

/// A shard's query: the request's search on that shard alone, its top
/// documents without an offset
fn query_shard(
    node: &Node,
    r: &NodeQueryRequest,
    shard: &es_transport::search_phases::ShardToQuery,
    top_n: i32,
    statistics: Option<Arc<SearcherStatistics>>,
    step: &ScrollStep,
) -> Result<ShardOutcome, EsException> {
    // the shard's index, by name and uuid (IndicesService.indexServiceSafe)
    crate::shard_get::index_service_safe(node, &shard.shard_id)?;
    let uuid = &shard.shard_id.index_uuid;
    let filtering = r.alias_filters.iter().find(|(u, _)| u == uuid).and_then(|(_, f)| filtering_of(f));
    let mut search = r.search.clone();
    let mut source = search.source.take().unwrap_or_default();
    source.from = 0;
    source.size = top_n;
    // a collapse's inner hits are the coordinator's group searches
    // (ExpandSearchPhase), which reach the shards as searches of their own
    if let Some(c) = &mut source.collapse {
        c.inner_hits.clear();
    }
    // the index boost the coordinator resolved for the shard
    source.index_boosts = if shard.boost == 1.0 { Vec::new() } else { vec![(shard.shard_id.index.clone(), shard.boost)] };
    // a point in time's: the shard's context, which a point in time of its
    // own names (the one the coordinator sent names every shard's), with
    // the keep alive the search gives it
    let pit = shard.context_id.as_ref().map(|c| {
        let entry = crate::pit::PitShard {
            index: shard.shard_id.index.clone(),
            uuid: shard.shard_id.index_uuid.clone(),
            shard: shard.shard_id.shard.max(0) as u32,
            node: Some(node.local.id.clone()),
            cluster_alias: None,
            context: Some(crate::pit::ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: c.searcher_id.clone() }),
        };
        let keep_alive = source.pit.as_ref().and_then(|(_, k)| k.map(|t| t.millis()));
        (crate::pit::encode_id(&[entry], &[shard.shard_id.index_uuid.clone()]), keep_alive)
    });
    source.pit = None;
    search.source = Some(source);
    // the shard is picked by its preference; slices stay, for the shard's
    // slice filter (ShardSearchRequest.sliceRouting)
    if !search.routing_from_slice {
        search.routing = None;
    }
    if pit.is_some() {
        search.indices = Vec::new();
        search.preference = None;
    } else {
        search.indices = vec![shard.shard_id.index.clone()];
        search.preference = Some(format!("_shards:{}", shard.shard_id.shard));
    }
    let suggests = search.source.as_ref().is_some_and(|s| s.suggest.is_some());
    let run = match step {
        ScrollStep::Round { context, keep_alive_ms } => {
            let previous = node.scrolls.last_emitted(&context.session_id, context.id);
            let alias = r.local_cluster_alias.as_deref();
            let run = crate::remote_search::run_shard_round(node, context, *keep_alive_ms, alias, suggests).map_err(one_shard_failure)?;
            // QueryPhaseCollectorManager: the shard of a search of one
            // shard knows its last emitted document; any other's is the
            // one the coordinating node fetches last
            if r.total_shards != 1 {
                if let Some(previous) = previous {
                    node.scrolls.set_last_emitted(&context.session_id, context.id, previous);
                }
            }
            crate::remote_search::ShardRun { scroll: Some(context.clone()), ..run }
        }
        ScrollStep::Open | ScrollStep::None => {
            let run = crate::remote_search::run_shard(node, &search, statistics, filtering, pit, shard.shard_index.max(0) as usize).map_err(one_shard_failure)?;
            if matches!(step, ScrollStep::Open) {
                let Some(c) = &run.scroll else {
                    return Err(EsException::internal("a scroll's shard search kept no context"));
                };
                if r.total_shards != 1 {
                    node.scrolls.set_last_emitted(&c.session_id, c.id, None);
                }
            }
            run
        }
    };
    let crate::remote_search::ShardRun { response, sorted, aggs, docs, groups, rescored, suggest, suggest_hits, scroll } = run;
    let aggs = match (r.search.source.as_ref().and_then(|s| s.aggregations.as_ref()), aggs) {
        (Some(tree), Some(aggs)) => {
            // SearchShardTarget of the shard's top hits
            let target = es_transport::search::ShardTarget {
                node_id: Some(node.local.id.clone()),
                index: shard.shard_id.index.clone(),
                index_uuid: shard.shard_id.index_uuid.clone(),
                shard: shard.shard_id.shard,
                cluster_alias: r.search.local_cluster_alias.clone(),
            };
            Some(crate::aggs::wire::shard_results(tree, &aggs, &target)?)
        }
        _ => None,
    };
    if let Some(w) = &sorted {
        if w.hits.len() != response.hits.hits.len() {
            return Err(EsException::internal(format!("{} sorted hits for {} hits", w.hits.len(), response.hits.hits.len())));
        }
    }
    let (total, lower_bound) = response.hits.total.unwrap_or((0, false));
    Ok(ShardOutcome {
        total,
        lower_bound,
        max_score: response.hits.max_score,
        timed_out: response.timed_out,
        terminated_early: response.terminated_early,
        hits: response.hits.hits,
        docs,
        sorted,
        aggs,
        groups,
        rescored,
        suggest,
        suggest_hits,
        scroll,
    })
}

/// The aliases whose filters a shard request's AliasFilter carries: the
/// search applies them as a search through those aliases does (the
/// coordinator built the filter from the same aliases' metadata,
/// IndicesService.buildAliasFilter)
fn filtering_of(f: &es_transport::search_phases::AliasFilter) -> Option<Vec<String>> {
    f.filter.as_ref().map(|_| f.aliases.clone())
}

/// A search of one shard fails with that shard's failure
fn one_shard_failure(e: EsException) -> EsException {
    if e.error_type == "search_phase_execution_exception" && e.root_causes.len() == 1 {
        e.root_causes[0].clone()
    } else {
        e
    }
}

/// The handler of the can-match phase
pub fn can_match_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = CanMatchNodeRequest::read_request(body, version).map_err(unreadable)?;
        let results: Vec<_> = request.shards.iter().map(|shard| can_match_shard(&node, &request, shard).map_err(|e| from_es_exception(&e))).collect();
        let mut out = StreamOut::new();
        write_can_match_response(&results, &mut out);
        Ok(out.into_bytes())
    })
}

/// SearchService.canMatch for one shard: a shard whose index is not here
/// fails; otherwise the request can match there unless its query rewrites
/// to match_none (this node's own pre-filter decides), any failure
/// answering that it can. A shard read through a point in time, reached
/// through a filtering alias, or that waits for a checkpoint (assumed to
/// wait for a refresh) can match. A shard that can match gives the
/// bounds of the primary sort field, which the coordinator orders the
/// shards by (and so breaks ties between their documents).
fn can_match_shard(node: &Node, r: &CanMatchNodeRequest, shard: &CanMatchShard) -> Result<CanMatchShardResponse, EsException> {
    crate::shard_get::index_service_safe(node, &shard.shard_id)?;
    let can = CanMatchShardResponse { can_match: true, min_and_max: None };
    if shard.reader_id.is_some() || shard.alias_filter.filter.is_some() || shard.wait_for_checkpoint != -2 || r.scroll.is_some() {
        return Ok(can);
    }
    let search = es_transport::search::SearchRequest {
        parent_task: None,
        search_type: r.search_type,
        indices: vec![shard.shard_id.index.clone()],
        routing: None,
        preference: Some(format!("_shards:{}", shard.shard_id.shard)),
        scroll: None,
        source: r.source.clone(),
        indices_options: r.indices_options,
        request_cache: r.request_cache,
        batched_reduce_size: 512,
        max_concurrent_shard_requests: 5,
        pre_filter_shard_size: None,
        allow_partial_search_results: Some(r.allow_partial_search_results),
        local_cluster_alias: None,
        absolute_start_millis: es_transport::search::DEFAULT_ABSOLUTE_START_MILLIS,
        final_reduce: true,
        ccs_minimize_roundtrips: false,
        wait_for_checkpoints: Vec::new(),
        wait_for_checkpoints_timeout: r.wait_for_checkpoints_timeout.clone(),
        force_synthetic_source: false,
        project_routing: None,
        routing_from_slice: false,
    };
    let (can_match, bounds) = crate::remote_search::can_match(node, &search).unwrap_or((true, None));
    Ok(CanMatchShardResponse { can_match, min_and_max: bounds.map(|(min, max)| (min.wire(), max.wire())) })
}

/// The handler of the fetch phase
pub fn fetch_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = FetchRequest::read_request(body, version).map_err(unreadable)?;
        fetch(&node, &request, version).map_err(|e| from_es_exception(&e))
    })
}

/// The handler of a scroll round's fetch (search[phase/fetch/id/scroll])
pub fn fetch_scroll_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let r = ScrollFetchRequest::read_request(body).map_err(unreadable)?;
        fetch_scroll(&node, &r, version).map_err(|e| from_es_exception(&e))
    })
}

/// SearchService.executeFetchPhase of a ShardFetchRequest: a scroll
/// round's fetch
pub(crate) fn fetch_scroll(node: &Node, r: &ScrollFetchRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let request = Fetch { context_id: &r.context_id, doc_ids: &r.doc_ids, last_emitted: r.last_emitted.as_ref(), rescore_doc_ids: &[], dfs: None, chunked: false };
    fetch_context(node, request, version)
}

/// What a fetch names: the context, its documents, a scroll's last emitted
/// document, the rescored documents, a DFS search's statistics, and
/// whether the hits go in chunks
struct Fetch<'a> {
    context_id: &'a ContextId,
    doc_ids: &'a [i32],
    last_emitted: Option<&'a LastEmittedDoc>,
    rescore_doc_ids: &'a [(i32, Vec<i32>)],
    dfs: Option<&'a es_transport::dfs::AggregatedDfs>,
    chunked: bool,
}

/// SearchService.executeFetchPhase: the context's documents the request
/// names, in its order; the context is freed after the fetch, but for a
/// scroll's, whose shard continues after the request's last emitted document
pub(crate) fn fetch(node: &Node, r: &FetchRequest, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let request = Fetch {
        context_id: &r.context_id,
        doc_ids: &r.doc_ids,
        last_emitted: r.last_emitted.as_ref(),
        rescore_doc_ids: &r.rescore_doc_ids,
        dfs: r.dfs.as_ref(),
        chunked: r.chunked,
    };
    fetch_context(node, request, version)
}

fn fetch_context(node: &Node, r: Fetch<'_>, version: TransportVersion) -> Result<Vec<u8>, EsException> {
    let context = contexts().lock().unwrap().remove(&(r.context_id.session_id.clone(), r.context_id.id));
    let Some(context) = context else {
        return Err(context_missing(r.context_id));
    };
    if let Some(last) = r.last_emitted {
        let last = match last {
            LastEmittedDoc::Score { doc, score } => crate::scroll::LastEmitted::Score { doc: *doc, score: *score },
            LastEmittedDoc::Field { doc, fields, .. } => crate::scroll::LastEmitted::Fields {
                doc: *doc,
                values: fields.iter().map(crate::sort::SortValue::from_wire).collect::<Result<Vec<_>, _>>()?,
            },
        };
        if !node.scrolls.set_last_emitted(&r.context_id.session_id, r.context_id.id, Some(last)) {
            return Err(context_missing(r.context_id));
        }
    }
    // the fetch's RescoreDocIds tell the shard which documents each rescorer
    // rescored (ExplainPhase explains the rescore of those only); the
    // context's hits already carry the explanations the query phase made
    // with its own windows, so the request's sets must be those
    let as_sets = |list: &[(i32, Vec<i32>)]| {
        let mut sets: Vec<(i32, Vec<i32>)> = list
            .iter()
            .map(|(i, docs)| {
                let mut docs = docs.clone();
                docs.sort_unstable();
                docs.dedup();
                (*i, docs)
            })
            .collect();
        sets.sort_unstable();
        sets
    };
    if as_sets(r.rescore_doc_ids) != as_sets(&context.rescored) {
        return Err(not_supported("the fetch of documents rescored other than as the shard's query phase rescored them"));
    }
    // a DFS search's fetch scores with the summed statistics
    // (SearchService.executeFetchPhase: setAggregatedDfs); the hits were
    // scored and explained with the query phase's, so they must be those
    let same_statistics = match (r.dfs, &context.statistics) {
        (None, None) => true,
        (Some(dfs), Some(given)) => {
            let fetch = statistics_of(dfs);
            fetch.terms == given.terms && fetch.fields == given.fields
        }
        _ => false,
    };
    if !same_statistics {
        return Err(not_supported("the fetch of a shard with other term statistics than its query phase scored with"));
    }
    let mut hits = Vec::with_capacity(r.doc_ids.len());
    for &doc in r.doc_ids {
        // the context keeps the shard's top hits only, where Elasticsearch's
        // keeps the reader and fetches any of its documents
        let Some(hit) = context.docs.iter().position(|&d| d == doc).map(|place| &context.hits[place]) else {
            return Err(not_supported(&format!("the fetch of document [{doc}], not one of the shard's top hits,")));
        };
        let mut hit = hit.clone();
        // the fetch phase scores the hits of a sorted search with
        // track_scores (FetchScorePhase); the coordinator sets the score of
        // the others, and the shard of each hit it merges
        if !context.fetch_scores {
            hit.score = f32::NAN;
        }
        hit.shard = None;
        hits.push((doc, hit));
    }
    let mut out = StreamOut::new();
    write_fetch_result(r.context_id, hits, r.chunked, &mut out, version);
    Ok(out.into_bytes())
}

/// The handler of search[clear_scroll_contexts]: every scroll context of
/// this node freed (SearchService.freeAllScrollContexts), an empty answer
pub fn clear_scroll_contexts_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        es_transport::search_phases::read_clear_scroll_contexts_request(body).map_err(unreadable)?;
        node.scrolls.free_all();
        Ok(Vec::new())
    })
}

/// The handlers of the free context actions (the second with the original
/// indices)
pub fn free_context_handler(node: Arc<Node>, action: &'static str) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let id = read_free_context_request(body, version, action == FREE_CONTEXT_ACTION_NAME).map_err(unreadable)?;
        let mut out = StreamOut::new();
        write_free_context_response(free(&node, &id), &mut out);
        Ok(out.into_bytes())
    })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_alias_filter_names_the_aliases_whose_filters_apply() {
        use es_transport::search::{Query, QueryKind};
        let filter = Query { boost: 1.0, name: None, kind: QueryKind::MatchAll };
        let f = |filter: Option<Query>| es_transport::search_phases::AliasFilter { aliases: vec!["a1".into(), "a2".into()], filter };
        assert_eq!(filtering_of(&f(Some(filter))), Some(vec!["a1".to_string(), "a2".to_string()]));
        // AliasFilter.EMPTY, or aliases without a filter: none applies
        assert_eq!(filtering_of(&f(None)), None);
    }
}
