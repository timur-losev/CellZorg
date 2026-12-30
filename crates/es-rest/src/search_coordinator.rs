// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
//   and apache/lucene (TopDocs.java, Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/action/search/:
//   SearchQueryThenFetchAsyncAction.java (doRun: the shards of this node
//     searched one by one, a node holding one shard asked for it alone,
//     a node holding more for all of them in one node query request)
//   AbstractSearchAsyncAction.java (buildShardSearchRequest,
//     executeNextPhase, buildSearchResponse, sendSearchResponse)
//   QueryPhaseResultConsumer.java (reduce: the batched results' statistics
//     and merged top documents with each shard's own)
//   SearchPhaseController.java (reducedQueryPhase, sortDocs, mergeTopDocs,
//     fillDocIdsToLoad, getHits, TopDocsStats.add and getTotalHits)
//   FetchSearchPhase.java (innerRun: the query and fetch of a one-shard
//     search, the fetch of each shard's documents, the release of the
//     contexts of the shards without any)
//   SearchTransportService.java (sendExecuteQuery: a one-shard search's
//     query fetches its hits at once; sendExecuteFetch, sendFreeContext)
// and lucene/core/src/java/org/apache/lucene/search/TopDocs.java (merge:
// by score, ties by shard index, then document).
//
// The search of shards whose chosen copies are on nodes that joined this
// one, coordinated here as Elasticsearch's coordinating node does it: the
// query phase on each copy (this node's own shards through its own shard
// handlers, the others over the transport protocol), the top documents
// merged, the documents of the page fetched from the shards that hold
// them, the contexts of the others released. The search source goes as
// the cross-cluster search writes it (ccs.rs source_of: queries, paging,
// track_total_hits and the fetch options); a source asking for more
// (sorts, aggregations, a collapse, highlighting, suggestions, rescoring),
// an index boost, or an alias filter is refused as not supported.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_transport::client::Connection;
use es_transport::discovery::DiscoveryNode;
use es_transport::get::ShardId;
use es_transport::search::{self, SearchHit, SearchRequest, SearchSource, ShardTarget, WireError};
use es_transport::search_coordination::{
    read_fetch_result, read_node_query_response, read_query_fetch_result, read_query_result, write_free_context_request, FetchResult,
};
use es_transport::search_phases::{
    AliasFilter, ContextId, FetchRequest, NodeQueryRequest, OriginalIndices, ScoreDoc, ShardQueryResult, ShardSearchRequest, ShardToQuery,
    TopDocs, TopDocsStats, FETCH_ID_ACTION_NAME, FREE_CONTEXT_SCROLL_ACTION_NAME, NODE_QUERY_ACTION_NAME, QUERY_ACTION_NAME,
};
use es_transport::version::TransportVersion;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::search::ShardFailureOn;
use crate::search_params::SearchParams;

/// A shard of the search, in ShardId order, and the copy chosen for it:
/// none for this node's own
pub(crate) struct CoordinatedShard {
    pub index: String,
    pub uuid: String,
    pub shard: u32,
    /// the index's number of shards
    pub index_shards: u32,
    pub on: Option<(DiscoveryNode, Arc<Connection>)>,
}

/// SearchContext.TRACK_TOTAL_HITS_ACCURATE / DISABLED, and the default
const TRACK_ACCURATE: i32 = i32::MAX;
const TRACK_DISABLED: i32 = -1;
const TRACK_DEFAULT: i32 = 10_000;
/// SearchService.DEFAULT_FROM / DEFAULT_SIZE
const DEFAULT_FROM: i32 = 0;
const DEFAULT_SIZE: i32 = 10;
/// SequenceNumbers.UNASSIGNED_SEQ_NO: no checkpoint to wait for
const UNASSIGNED_SEQ_NO: i64 = -2;

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} in a search of shard copies on other nodes is not supported yet"))
}

fn unreadable(what: &str, e: WireError) -> EsException {
    match e {
        WireError::NotSupported(m) => EsException::not_supported(format!("the {what}: {m}")),
        other => EsException::internal(format!("the {what} could not be read: {other}")),
    }
}

/// Where a shard's query phase ran, and what it answered
enum QueryOutcome {
    /// its result (none: a null result, the query cannot match there) and,
    /// for a search of one shard, its fetched hits
    Result(Option<ShardQueryResult>, Option<FetchResult>),
    Failed(EsException),
}

/// The node a shard's copy is on: this one, or one that joined
#[derive(Clone)]
enum Copy {
    Local,
    Remote(DiscoveryNode, Arc<Connection>),
}

impl Copy {
    fn node_id(&self, node: &Node) -> String {
        match self {
            Copy::Local => node.local.id.clone(),
            Copy::Remote(n, _) => n.id.clone(),
        }
    }

    fn version(&self) -> TransportVersion {
        match self {
            Copy::Local => TransportVersion::current(),
            Copy::Remote(_, c) => c.version(),
        }
    }
}

/// What the shards are searched with
struct Plan<'a> {
    node: &'a Node,
    shards: Vec<(CoordinatedShard, Copy)>,
    search: SearchRequest,
    original: OriginalIndices,
    absolute_start_millis: i64,
    parent_task: search::ParentTask,
}

impl Plan<'_> {
    /// buildShardSearchRequest: the search of one shard (the coordinator
    /// rebuilds it, so the shard leaves it out of its result)
    fn shard_request(&self, shard_index: usize, version: TransportVersion) -> ShardSearchRequest {
        let (s, _) = &self.shards[shard_index];
        ShardSearchRequest {
            parent_task: self.parent_task.clone(),
            shard_id: ShardId { index: s.index.clone(), index_uuid: s.uuid.clone(), shard: s.shard as i32 },
            search_type: search::QUERY_THEN_FETCH,
            shard_request_index: shard_index as i32,
            number_of_shards: self.shards.len() as i32,
            source: self.search.source.clone(),
            alias_filter: AliasFilter { aliases: Vec::new(), filter: None },
            index_boost: 1.0,
            now_in_millis: self.absolute_start_millis,
            request_cache: self.search.request_cache,
            cluster_alias: None,
            allow_partial_search_results: self.search.allow_partial_search_results.unwrap_or(true),
            // the can-match phase did not run before (a pre-filtered shard
            // iterator would allow it)
            can_return_null_response_if_match_no_docs: false,
            enable_shard_results_skip_request: true,
            reader_id: None,
            keep_alive: None,
            channel_version: version.id(),
            wait_for_checkpoint: UNASSIGNED_SEQ_NO,
            wait_for_checkpoints_timeout: self.search.wait_for_checkpoints_timeout,
            force_synthetic_source: self.search.force_synthetic_source,
            split_shard_count_summary: Some(self.split_summary(shard_index)),
            original_indices: self.original.clone(),
        }
    }

    /// SplitShardCountSummary.forSearch: the index's shard count (no
    /// index here is resharding)
    fn split_summary(&self, shard_index: usize) -> i32 {
        self.shards[shard_index].0.index_shards as i32
    }

    /// The query phase of one shard (search[phase/query]): a search of one
    /// shard gets its hits fetched with it
    fn query_shard(&self, shard_index: usize) -> Result<QueryOutcome, EsException> {
        let copy = &self.shards[shard_index].1;
        let version = copy.version();
        let request = self.shard_request(shard_index, version);
        let body = match copy {
            Copy::Local => match crate::search_phases::shard_query(self.node, &request, version, None) {
                Ok(body) => body,
                Err(e) => return Ok(QueryOutcome::Failed(e)),
            },
            Copy::Remote(_, connection) => {
                let mut out = StreamOut::new();
                request.write(&mut out, version).map_err(|e| unreadable("shard search request", e))?;
                match connection.request(QUERY_ACTION_NAME, &out.into_bytes(), Duration::MAX) {
                    Ok(body) => body,
                    Err(e) => return Ok(QueryOutcome::Failed(crate::node_fanout::request_cause(e))),
                }
            }
        };
        if self.shards.len() == 1 {
            let (query, fetch) = read_query_fetch_result(&body, version).map_err(|e| unreadable("query and fetch result", e))?;
            Ok(QueryOutcome::Result(Some(query), Some(fetch)))
        } else {
            Ok(QueryOutcome::Result(read_query_result(&body, version).map_err(|e| unreadable("query result", e))?, None))
        }
    }

    /// The query phase of a node's shards in one request (search[query][n]):
    /// each shard's outcome, and the node's merged top documents and hit
    /// statistics
    fn query_node(&self, shard_indices: &[usize]) -> Result<(Vec<QueryOutcome>, Option<(Option<TopDocs>, TopDocsStats)>), EsException> {
        let Copy::Remote(_, connection) = &self.shards[shard_indices[0]].1 else { unreachable!("this node's shards go one by one") };
        let version = connection.version();
        let mut search = self.search.clone();
        // the request's indices left out: an expression resolving to none
        search.indices = vec!["*".to_string(), "-*".to_string()];
        let request = NodeQueryRequest {
            parent_task: self.parent_task.clone(),
            shards: shard_indices
                .iter()
                .map(|&i| {
                    let (s, _) = &self.shards[i];
                    ShardToQuery {
                        boost: 1.0,
                        original_indices: self.original.indices.clone(),
                        shard_index: i as i32,
                        shard_id: ShardId { index: s.index.clone(), index_uuid: s.uuid.clone(), shard: s.shard as i32 },
                        context_id: None,
                        split_shard_count_summary: Some(self.split_summary(i)),
                    }
                })
                .collect(),
            search,
            alias_filters: Vec::new(),
            total_shards: self.shards.len() as i32,
            absolute_start_millis: self.absolute_start_millis,
            local_cluster_alias: None,
            skip_shard_request: true,
        };
        let body = request.write_request(version).map_err(|e| unreadable("node query request", e))?;
        let reply = match connection.request(NODE_QUERY_ACTION_NAME, &body, Duration::MAX) {
            Ok(reply) => reply,
            // onNodeQueryFailure: each of the node's shards fails with it
            Err(e) => {
                let cause = crate::node_fanout::request_cause(e);
                return Ok((shard_indices.iter().map(|_| QueryOutcome::Failed(cause.clone())).collect(), None));
            }
        };
        let response = read_node_query_response(&reply, version).map_err(|e| unreadable("node query response", e))?;
        let outcomes = response
            .results
            .into_iter()
            .map(|r| match r {
                Ok(result) => QueryOutcome::Result(result, None),
                Err(e) => QueryOutcome::Failed(crate::ccs::es_exception(&e)),
            })
            .collect();
        match response.reduction {
            Ok(merged) => Ok((outcomes, Some(merged))),
            // QueryPhaseResultConsumer.setFailure: the reduction fails
            Err(e) => Err(crate::ccs::es_exception(&e)),
        }
    }

    /// The fetch of a shard's documents (search[phase/fetch/id])
    fn fetch(&self, shard_index: usize, context_id: &ContextId, doc_ids: Vec<i32>, rescore: Vec<(i32, Vec<i32>)>) -> Result<FetchResult, EsException> {
        let copy = &self.shards[shard_index].1;
        let version = copy.version();
        let request = FetchRequest {
            context_id: context_id.clone(),
            doc_ids,
            shard_request: Some(self.shard_request(shard_index, version)),
            rescore_doc_ids: rescore,
            chunked: false,
            dfs: None,
            original_indices: self.original.clone(),
            coordinating_task: self.parent_task.as_ref().map_or(-1, |(_, id)| *id),
        };
        let reply = match copy {
            Copy::Local => crate::search_phases::fetch(&request, version)?,
            Copy::Remote(_, connection) => {
                let body = request.write_request(&self.parent_task, version).map_err(|e| unreadable("fetch request", e))?;
                connection.request(FETCH_ID_ACTION_NAME, &body, Duration::MAX).map_err(crate::node_fanout::request_cause)?
            }
        };
        read_fetch_result(&reply, version).map_err(|e| unreadable("fetch result", e))
    }

    /// releaseIrrelevantSearchContext: a context the fetch does not read
    fn release(&self, shard_index: usize, context_id: &ContextId) {
        // whether the context was there is not read; a failure to release
        // it is logged in Elasticsearch, and dropped here
        match &self.shards[shard_index].1 {
            Copy::Local => {
                crate::search_phases::free(context_id);
            }
            Copy::Remote(_, connection) => {
                let body = write_free_context_request(&self.parent_task, context_id);
                let _ = connection.request(FREE_CONTEXT_SCROLL_ACTION_NAME, &body, Duration::MAX);
            }
        }
    }
}

/// TopDocsStats
struct Stats {
    track_total_hits_up_to: i32,
    total_hits: i64,
    lower_bound: bool,
    fetch_hits: i64,
    max_score: f32,
    timed_out: bool,
    terminated_early: Option<bool>,
}

impl Stats {
    fn new(track_total_hits_up_to: i32) -> Stats {
        Stats {
            track_total_hits_up_to,
            total_hits: 0,
            lower_bound: false,
            fetch_hits: 0,
            max_score: f32::NEG_INFINITY,
            timed_out: false,
            terminated_early: None,
        }
    }

    fn add_terminated_early(&mut self, other: Option<bool>) {
        if let Some(t) = other {
            self.terminated_early = Some(self.terminated_early.unwrap_or(false) || t);
        }
    }

    /// TopDocsStats.add(TopDocsStats): a node's batched statistics
    fn add_stats(&mut self, other: &TopDocsStats) {
        if self.track_total_hits_up_to != TRACK_DISABLED {
            self.total_hits += other.total_hits;
            self.lower_bound |= other.lower_bound;
        }
        self.fetch_hits += other.fetch_hits;
        if !other.max_score.is_nan() {
            self.max_score = self.max_score.max(other.max_score);
        }
        self.timed_out |= other.timed_out;
        self.add_terminated_early(other.terminated_early);
    }

    /// TopDocsStats.add(TopDocsAndMaxScore, ...): a shard's own result
    fn add_result(&mut self, r: &ShardQueryResult) {
        if let Some(t) = &r.top_docs {
            if self.track_total_hits_up_to != TRACK_DISABLED {
                self.total_hits += t.total_hits;
                self.lower_bound |= t.lower_bound;
            }
            self.fetch_hits += t.score_docs.len() as i64;
            if !t.max_score.is_nan() {
                self.max_score = self.max_score.max(t.max_score);
            }
        }
        self.timed_out |= r.timed_out;
        self.add_terminated_early(r.terminated_early);
    }

    /// getTotalHits
    fn total(&self) -> Option<(i64, bool)> {
        match self.track_total_hits_up_to {
            TRACK_DISABLED => None,
            TRACK_ACCURATE => Some((self.total_hits, self.lower_bound)),
            up_to if self.total_hits <= i64::from(up_to) => Some((self.total_hits, self.lower_bound)),
            up_to => Some((i64::from(up_to), true)),
        }
    }

    /// getMaxScore
    fn max_score(&self) -> f32 {
        if self.max_score.is_infinite() {
            f32::NAN
        } else {
            self.max_score
        }
    }
}

/// SearchPhaseController.mergeTopDocs over score documents: the top
/// documents of each shard (with its shard index) and those each node
/// merged; one list as it came when it is the only one and the page starts
/// at 0, else TopDocs.merge(from, size): by score, ties by shard index,
/// then document
fn merge_top_docs(lists: Vec<Vec<ScoreDoc>>, from: i32, size: i32) -> Vec<ScoreDoc> {
    let count = lists.len();
    let mut non_empty: Vec<Vec<ScoreDoc>> = lists.into_iter().filter(|l| !l.is_empty()).collect();
    if non_empty.is_empty() {
        return Vec::new();
    }
    if count == 1 && from == 0 {
        return non_empty.remove(0);
    }
    let mut all: Vec<ScoreDoc> = non_empty.into_iter().flatten().collect();
    all.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.shard_index.cmp(&b.shard_index)).then(a.doc.cmp(&b.doc)));
    all.into_iter().skip(from.max(0) as usize).take(size.max(0) as usize).collect()
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The search of the shards, coordinated here (TransportSearchAction with
/// SearchQueryThenFetchAsyncAction, then FetchSearchPhase): its response
pub(crate) fn search(
    node: &Node,
    req: &RestRequest,
    params: &SearchParams,
    original_indices: Vec<String>,
    shards: Vec<CoordinatedShard>,
    allow_partial: bool,
    started: Instant,
) -> Result<Response, EsException> {
    // the source as the cross-cluster search writes it, its refusals
    // naming this search
    let source: SearchSource = crate::ccs::source_of(req, params).map_err(|mut e| {
        if let Some(what) = e.reason.strip_suffix(" in a cross-cluster search is not supported yet") {
            e = not_supported(what);
        }
        e
    })?;
    if !source.index_boosts.is_empty() {
        return Err(not_supported("an index boost"));
    }
    let seq_no_asked = source.seq_no_primary_term == Some(true);
    let track_total_hits_up_to = source.track_total_hits_up_to.unwrap_or(TRACK_DEFAULT);
    let parent_task = crate::tasks::current().map(|t| (node.local.id.clone(), t.id));
    let indices_options = params.indices_options.unwrap_or(crate::indices_options::IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED).to_wire();
    let absolute_start_millis = now_millis();
    let search = SearchRequest {
        parent_task: parent_task.clone(),
        search_type: search::QUERY_THEN_FETCH,
        indices: original_indices.clone(),
        routing: params.routing.clone(),
        preference: params.preference.clone(),
        scroll: None,
        source: Some(source),
        indices_options,
        request_cache: params.request_cache,
        batched_reduce_size: params.batched_reduce_size.unwrap_or(512),
        max_concurrent_shard_requests: params.max_concurrent_shard_requests.unwrap_or(0),
        pre_filter_shard_size: params.pre_filter_shard_size,
        allow_partial_search_results: Some(allow_partial),
        local_cluster_alias: None,
        absolute_start_millis,
        final_reduce: true,
        ccs_minimize_roundtrips: params.ccs_minimize_roundtrips,
        wait_for_checkpoints: Vec::new(),
        wait_for_checkpoints_timeout: search::TimeValue { duration: 30, unit: 3 },
        force_synthetic_source: params.force_synthetic_source,
        project_routing: None,
        routing_from_slice: false,
    };
    let plan = Plan {
        node,
        shards: shards
            .into_iter()
            .map(|s| {
                let copy = match &s.on {
                    Some((n, c)) => Copy::Remote(n.clone(), c.clone()),
                    None => Copy::Local,
                };
                (s, copy)
            })
            .collect(),
        original: OriginalIndices { indices: original_indices, options: indices_options },
        search,
        absolute_start_millis,
        parent_task,
    };
    let num_shards = plan.shards.len();
    // doRun: this node's shards one by one; a node's shards in one request,
    // or alone when it holds one
    let mut by_node: Vec<(String, Vec<usize>)> = Vec::new();
    let mut local: Vec<usize> = Vec::new();
    for (i, (_, copy)) in plan.shards.iter().enumerate() {
        match copy {
            Copy::Local => local.push(i),
            Copy::Remote(n, _) => match by_node.iter_mut().find(|(id, _)| *id == n.id) {
                Some((_, list)) => list.push(i),
                None => by_node.push((n.id.clone(), vec![i])),
            },
        }
    }
    let mut outcomes: Vec<Option<QueryOutcome>> = (0..num_shards).map(|_| None).collect();
    let mut batched: Vec<(Option<TopDocs>, TopDocsStats)> = Vec::new();
    let remote = std::thread::scope(|scope| {
        let handles: Vec<_> = by_node
            .iter()
            .map(|(_, list)| {
                let plan = &plan;
                scope.spawn(move || -> Result<(Vec<QueryOutcome>, Option<(Option<TopDocs>, TopDocsStats)>), EsException> {
                    if list.len() == 1 {
                        Ok((vec![plan.query_shard(list[0])?], None))
                    } else {
                        plan.query_node(list)
                    }
                })
            })
            .collect();
        let mut here = Vec::new();
        for &i in &local {
            here.push((i, plan.query_shard(i)));
        }
        let there: Vec<_> = handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(EsException::internal("a node's query phase failed")))).collect();
        (here, there)
    });
    let (here, there) = remote;
    for (i, outcome) in here {
        outcomes[i] = Some(outcome?);
    }
    for ((_, list), result) in by_node.iter().zip(there) {
        let (node_outcomes, merged) = result?;
        for (&i, o) in list.iter().zip(node_outcomes) {
            outcomes[i] = Some(o);
        }
        batched.extend(merged);
    }
    let outcomes: Vec<QueryOutcome> = outcomes.into_iter().map(|o| o.expect("each shard answered")).collect();
    // executeNextPhase: the failures, all of the shards' or not allowed
    let failure_of = |i: usize, e: &EsException| -> ShardFailureOn {
        let (s, copy) = &plan.shards[i];
        (s.shard, s.index.clone(), copy.node_id(node), e.clone())
    };
    let mut failures: Vec<ShardFailureOn> =
        outcomes.iter().enumerate().filter_map(|(i, o)| if let QueryOutcome::Failed(e) = o { Some(failure_of(i, e)) } else { None }).collect();
    if failures.len() == num_shards {
        return Err(crate::search::phase_failure_on("query", "all shards failed", failures));
    }
    if !allow_partial && !failures.is_empty() {
        return Err(crate::search::partial_shards_failure_on("query", failures));
    }
    // QueryPhaseResultConsumer.reduce: the nodes' batched statistics and
    // merged top documents, then each shard's own
    let mut stats = Stats::new(track_total_hits_up_to);
    let mut lists: Vec<Vec<ScoreDoc>> = Vec::new();
    for (top_docs, s) in &batched {
        stats.add_stats(s);
        if let Some(t) = top_docs {
            if t.sort_fields.is_some() || t.collapse.is_some() {
                return Err(not_supported("sorted top documents"));
            }
            lists.push(t.score_docs.clone());
        }
    }
    let (mut from, mut size) = (DEFAULT_FROM, 0);
    let mut any_result = false;
    for (i, o) in outcomes.iter().enumerate() {
        let QueryOutcome::Result(Some(r), _) = o else { continue };
        any_result = true;
        // reducedQueryPhase: the last result's from, the largest size
        from = r.from;
        size = size.max(r.size);
        if r.sort.is_some() {
            return Err(not_supported("sorted top documents"));
        }
        if !r.reduced {
            stats.add_result(r);
            if let Some(t) = &r.top_docs {
                lists.push(t.score_docs.iter().map(|d| ScoreDoc { shard_index: i as i32, ..d.clone() }).collect());
            }
        }
    }
    if !any_result {
        // every result null: the batched ones' from and size are the
        // request's
        let s = plan.search.source.as_ref().expect("a source");
        from = if s.from == -1 { DEFAULT_FROM } else { s.from };
        size = if s.size == -1 { DEFAULT_SIZE } else { s.size };
    }
    let score_docs = merge_top_docs(lists, from, size);
    // FetchSearchPhase: a one-shard search fetched with its query; else the
    // documents of each shard fetched, the other contexts released
    let mut fetched: Vec<Option<(FetchResult, usize)>> = (0..num_shards).map(|_| None).collect();
    if num_shards == 1 {
        if let QueryOutcome::Result(_, Some(f)) = &outcomes[0] {
            fetched[0] = Some((f.clone(), 0));
        }
    } else {
        // fillDocIdsToLoad
        let mut to_load: Vec<Vec<i32>> = vec![Vec::new(); num_shards];
        for d in &score_docs {
            to_load[d.shard_index as usize].push(d.doc);
        }
        let fetches: Vec<(usize, Result<FetchResult, EsException>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = to_load
                .iter()
                .enumerate()
                .filter(|(_, docs)| !docs.is_empty())
                .filter_map(|(i, docs)| {
                    let QueryOutcome::Result(Some(r), _) = &outcomes[i] else { return None };
                    let context = r.context_id.clone()?;
                    let plan = &plan;
                    let docs = docs.clone();
                    let rescore = r.rescore_doc_ids.clone();
                    Some((i, scope.spawn(move || plan.fetch(i, &context, docs, rescore))))
                })
                .collect();
            handles.into_iter().map(|(i, h)| (i, h.join().unwrap_or_else(|_| Err(EsException::internal("a fetch failed"))))).collect()
        });
        for (i, r) in fetches {
            match r {
                Ok(f) => fetched[i] = Some((f, 0)),
                Err(e) => failures.push(failure_of(i, &e)),
            }
        }
        for (i, o) in outcomes.iter().enumerate() {
            if let QueryOutcome::Result(Some(r), _) = o {
                if to_load[i].is_empty() {
                    if let Some(context) = &r.context_id {
                        plan.release(i, context);
                    }
                }
            }
        }
        failures.sort_by_key(|f| plan.shards.iter().position(|(s, _)| s.shard == f.0 && s.index == f.1));
    }
    // getHits: the page's documents, each hit given its score and shard
    let num_hits = (stats.fetch_hits - i64::from(from)).min(i64::from(size)).min(score_docs.len() as i64).max(0) as usize;
    let mut hits: Vec<SearchHit> = Vec::new();
    for d in score_docs.iter().take(num_hits) {
        let i = d.shard_index as usize;
        let Some((f, counter)) = fetched[i].as_mut() else { continue };
        let Some(hit) = f.hits.get(*counter) else { continue };
        *counter += 1;
        let (s, copy) = &plan.shards[i];
        let mut hit = hit.clone();
        hit.score = d.score;
        hit.shard = Some(ShardTarget {
            node_id: Some(copy.node_id(node)),
            index: s.index.clone(),
            index_uuid: s.uuid.clone(),
            shard: s.shard as i32,
            cluster_alias: None,
        });
        hits.push(hit);
    }
    let took = started.elapsed().as_millis() as i64;
    let failed = failures.len();
    let mut out = format!(r#"{{"took":{took},"timed_out":{}"#, stats.timed_out);
    if let Some(t) = stats.terminated_early {
        out.push_str(&format!(r#","terminated_early":{t}"#));
    }
    out.push_str(&format!(r#","_shards":{{"total":{num_shards},"successful":{},"skipped":0,"failed":{failed}"#, num_shards - failed));
    if failed > 0 {
        out.push_str(&format!(r#","failures":[{}]"#, crate::search::shard_failures_on_json(failures)));
    }
    out.push_str(r#"},"hits":{"#);
    match stats.total() {
        Some((value, _)) if params.total_hits_as_int => out.push_str(&format!(r#""total":{value},"#)),
        Some((value, gte)) => out.push_str(&format!(r#""total":{{"value":{value},"relation":"{}"}},"#, if gte { "gte" } else { "eq" })),
        None if params.total_hits_as_int => out.push_str(r#""total":-1,"#),
        None => {}
    }
    let max_score = stats.max_score();
    out.push_str(r#""max_score":"#);
    out.push_str(&if max_score.is_nan() { "null".to_string() } else { es_data::java_fmt::json_float(max_score) });
    out.push_str(r#","hits":["#);
    for (i, h) in hits.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        crate::ccs::hit_json(h, params, seq_no_asked, &mut out)?;
    }
    out.push_str("]}}");
    Ok(Response::json(200, out))
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn doc(doc: i32, score: f32, shard_index: i32) -> ScoreDoc {
        ScoreDoc { doc, score, shard_index, fields: Vec::new() }
    }

    #[test]
    fn top_documents_merge_by_score_then_shard_then_document() {
        let merged = merge_top_docs(vec![vec![doc(4, 1.0, 1), doc(2, 0.5, 1)], vec![doc(9, 1.0, 0), doc(3, 0.5, 0)]], 0, 3);
        assert_eq!(merged.iter().map(|d| (d.shard_index, d.doc)).collect::<Vec<_>>(), [(0, 9), (1, 4), (0, 3)]);
        // one list, from 0: as it came, whatever its length
        let one = merge_top_docs(vec![vec![doc(1, 0.1, 0), doc(0, 0.9, 0)]], 0, 1);
        assert_eq!(one.len(), 2);
        // a page further: merged and cut
        let paged = merge_top_docs(vec![vec![doc(1, 0.1, 0), doc(0, 0.9, 0)]], 1, 1);
        assert_eq!(paged.iter().map(|d| d.doc).collect::<Vec<_>>(), [1]);
        assert!(merge_top_docs(vec![Vec::new()], 0, 10).is_empty());
    }

    #[test]
    fn total_hits_are_bounded_by_the_tracking_limit() {
        let mut s = Stats::new(5);
        s.total_hits = 7;
        assert_eq!(s.total(), Some((5, true)));
        s.total_hits = 5;
        assert_eq!(s.total(), Some((5, false)));
        assert_eq!(Stats::new(TRACK_DISABLED).total(), None);
        assert!(Stats::new(TRACK_ACCURATE).max_score().is_nan());
    }
}
