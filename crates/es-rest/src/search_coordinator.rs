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
//     fillDocIdsToLoad, getHits, mergeSuggest, TopDocsStats.add and
//     getTotalHits)
//   FetchSearchPhase.java (innerRun: the query and fetch of a one-shard
//     search, the fetch of each shard's documents, the release of the
//     contexts of the shards without any)
//   SearchTransportService.java (sendExecuteQuery: a one-shard search's
//     query fetches its hits at once; sendExecuteFetch, sendFreeContext)
//   TransportSearchAction.java (buildIndexAliasFilters)
//   SearchScrollQueryThenFetchAsyncAction.java, SearchScrollQueryAndFetchAsyncAction.java,
//     SearchScrollAsyncAction.java (a scroll's rounds over its contexts),
//     TransportSearchHelper.java (buildScrollId), SearchPhaseController.java
//     (getLastEmittedDocPerShard), FetchSearchPhase.java (a scroll's fetch
//     names each shard's last emitted document, its contexts stay)
//   SearchDfsQueryThenFetchAsyncAction.java, DfsQueryPhase.java (each
//     shard's DFS phase, their statistics summed, each shard's query with
//     them in its DFS context, the context released when that fails)
// server/src/main/java/org/elasticsearch/rest/action/search/RestCountAction.java
//   (the count's source and response)
// server/src/main/java/org/elasticsearch/indices/IndicesService.java
//   (buildAliasFilter: the aliases' filters, more than one as should clauses)
// server/src/main/java/org/elasticsearch/search/SearchSortValues.java
//   (each sort value formatted by its format)
// server/src/main/java/org/elasticsearch/lucene/grouping/TopFieldGroups.java
//   (merge: each group's first document in sort order)
// and lucene/core/src/java/org/apache/lucene/search/TopDocs.java (merge:
// by score or by the sort fields, ties by shard index, then document).
//
// The search of shards whose chosen copies are on nodes that joined this
// one, coordinated here as Elasticsearch's coordinating node does it: the
// query phase on each copy (this node's own shards through its own shard
// handlers, the others over the transport protocol), the top documents
// merged, the documents of the page fetched from the shards that hold
// them, the contexts of the others released. The search source goes as
// the cross-cluster search writes it (ccs.rs source_of: queries, paging,
// track_total_hits, the fetch options), with its sorts and its
// aggregations (agg_builders.rs: terms, the numeric metrics, cardinality,
// filter, filters, missing, global, nested, reverse_nested, histogram,
// date_histogram, range, date_range, percentiles, percentile_ranks,
// median_absolute_deviation, weighted_avg, composite, ip_range, ip_prefix,
// geo_bounds, geo_centroid, geohash_grid, geotile_grid, geo_distance,
// adjacency_matrix, sampler, diversified_sampler, significant_terms,
// significant_text, rare_terms, auto_date_histogram,
// variable_width_histogram, matrix_stats, random_sampler (this node's
// reduce taking the seeds of the builders sent), time_series, children,
// parent, scripted_metric and top_hits, and the
// pipeline aggregations of
// bucket metrics, cumulative_sum, derivative, serial_diff, bucket_script,
// bucket_selector, bucket_sort and moving_fn, run in the final reduce; each shard
// then queried alone, as with search.batched_query_phase false, its results
// read back into this node's shard results and reduced as its own are);
// with highlighting and explanations, the hits rendering them as
// SearchHit.toInnerXContent does; with rescorers, which the shards run;
// with a collapse, its groups' top documents merged as TopFieldGroups.
// merge merges them and its inner hits searched per hit
// (ExpandSearchPhase, the caller's group searches); with term, phrase and
// completion suggestions, reduced as this node reduces its own (the
// completion options' documents fetched after the page's, each option
// given its hit as SearchPhaseController.mergeSuggest does); with index boosts,
// each shard request carrying its index's; with script and geo distance
// sorts, their merged fields as Lucene.rewriteMergeSortField gives them
// (a single point's distance missing as +Infinity); a source asking for more
// (composite sources' scripts) is refused as not supported. An index
// reached through filtering aliases sends their AliasFilter with each of
// its shard requests (IndicesService.buildAliasFilter). A count is such a
// search of no hits that tracks them all (RestCountAction).

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_transport::client::Connection;
use es_transport::dfs::{read_dfs_result, AggregatedDfs, DfsResult, QuerySearchRequest, DFS_ACTION_NAME, QUERY_ID_ACTION_NAME};
use es_transport::discovery::DiscoveryNode;
use es_transport::get::ShardId;
use es_transport::search::{self, SearchHit, SearchRequest, SearchSource, ShardTarget, WireError};
use es_transport::search_coordination::{
    read_fetch_result, read_node_query_response, read_query_fetch_result, read_query_result, write_free_context_request, FetchResult,
};
use es_transport::search_phases::{
    AliasFilter, ContextId, DocValueFormat, FetchRequest, LastEmittedDoc, LuceneSortType, MergeSortField, NodeQueryRequest, OriginalIndices, ScoreDoc,
    ShardQueryResult, ShardSearchRequest, ShardToQuery, SortFieldValue, TopDocs, TopDocsStats, FETCH_ID_ACTION_NAME, FREE_CONTEXT_SCROLL_ACTION_NAME, NODE_QUERY_ACTION_NAME, QUERY_ACTION_NAME,
};
use es_transport::version::TransportVersion;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::search::ShardFailureOn;
use crate::search_params::SearchParams;
use crate::sort::{SortValue, SortedHit};

/// A shard of the search, in ShardId order, and the copy chosen for it:
/// none for this node's own
pub(crate) struct CoordinatedShard {
    pub index: String,
    pub uuid: String,
    pub shard: u32,
    /// the index's number of shards
    pub index_shards: u32,
    /// the index's boost (TransportSearchAction.resolveIndexBoosts; 1)
    pub boost: f32,
    /// the index's AliasFilter, when it was reached through filtering
    /// aliases (TransportSearchAction.buildIndexAliasFilters)
    pub alias_filter: Option<AliasFilter>,
    pub on: Option<(DiscoveryNode, Arc<Connection>)>,
    /// a search over a point in time: the shard's context, which every
    /// phase reads and none releases
    pub pit_context: Option<ContextId>,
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
    /// the statistics the DFS phase summed, which the query and fetch
    /// phases are sent
    dfs: Option<AggregatedDfs>,
}

impl Plan<'_> {
    /// buildShardSearchRequest: the search of one shard (the coordinator
    /// rebuilds it, so the shard leaves it out of its result)
    fn shard_request(&self, shard_index: usize, version: TransportVersion) -> ShardSearchRequest {
        let (s, _) = &self.shards[shard_index];
        ShardSearchRequest {
            parent_task: self.parent_task.clone(),
            shard_id: ShardId { index: s.index.clone(), index_uuid: s.uuid.clone(), shard: s.shard as i32 },
            search_type: self.search.search_type,
            shard_request_index: shard_index as i32,
            number_of_shards: self.shards.len() as i32,
            scroll: self.search.scroll,
            source: self.search.source.clone(),
            alias_filter: s.alias_filter.clone().unwrap_or(AliasFilter { aliases: Vec::new(), filter: None }),
            index_boost: s.boost,
            now_in_millis: self.absolute_start_millis,
            request_cache: self.search.request_cache,
            cluster_alias: None,
            allow_partial_search_results: self.search.allow_partial_search_results.unwrap_or(true),
            // the can-match phase did not run before (a pre-filtered shard
            // iterator would allow it)
            can_return_null_response_if_match_no_docs: false,
            enable_shard_results_skip_request: true,
            // a point in time's context, with the keep alive the search
            // gives it (SearchShardIterator.getSearchContextKeepAlive)
            reader_id: s.pit_context.clone(),
            keep_alive: s.pit_context.as_ref().and_then(|_| self.search.source.as_ref()?.pit.as_ref()?.1),
            channel_version: version.id(),
            wait_for_checkpoint: UNASSIGNED_SEQ_NO,
            wait_for_checkpoints_timeout: self.search.wait_for_checkpoints_timeout,
            force_synthetic_source: self.search.force_synthetic_source,
            // ShardSearchRequest: SearchRequest.searchSlice
            slice_routing: es_data::slice::to_search_slice(self.search.routing.as_deref(), self.search.routing_from_slice),
            split_shard_count_summary: Some(self.split_summary(shard_index)),
            original_indices: self.original_of(shard_index),
        }
    }

    /// The indices a shard's requests name: the search's, but a point in
    /// time's shard its own index (getLocalShardsIteratorFromPointInTime)
    fn original_of(&self, shard_index: usize) -> OriginalIndices {
        let (s, _) = &self.shards[shard_index];
        match &s.pit_context {
            Some(_) => OriginalIndices { indices: vec![s.index.clone()], options: self.original.options },
            None => self.original.clone(),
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

    /// The DFS phase of one shard (search[phase/dfs])
    fn dfs_shard(&self, shard_index: usize) -> Result<Result<DfsResult, EsException>, EsException> {
        let copy = &self.shards[shard_index].1;
        let version = copy.version();
        let request = self.shard_request(shard_index, version);
        let body = match copy {
            Copy::Local => match crate::search_phases::shard_dfs(self.node, &request, version) {
                Ok(body) => body,
                Err(e) => return Ok(Err(e)),
            },
            Copy::Remote(_, connection) => {
                let mut out = StreamOut::new();
                request.write(&mut out, version).map_err(|e| unreadable("shard search request", e))?;
                match connection.request(DFS_ACTION_NAME, &out.into_bytes(), Duration::MAX) {
                    Ok(body) => body,
                    Err(e) => return Ok(Err(crate::node_fanout::request_cause(e))),
                }
            }
        };
        Ok(Ok(read_dfs_result(&body, version).map_err(|e| unreadable("DFS result", e))?))
    }

    /// DfsQueryPhase: the query phase of one shard in the context its DFS
    /// phase opened (search[phase/query/id]), with every shard's statistics;
    /// when it fails, the context is released
    fn query_id(&self, shard_index: usize, context_id: &ContextId) -> Result<QueryOutcome, EsException> {
        let copy = &self.shards[shard_index].1;
        let version = copy.version();
        let mut shard_request = self.shard_request(shard_index, version);
        // a shard answered: one whose query cannot match may answer nothing
        shard_request.can_return_null_response_if_match_no_docs = true;
        let request = QuerySearchRequest {
            parent_task: self.parent_task.clone(),
            context_id: context_id.clone(),
            dfs: self.dfs.clone().expect("the DFS phase ran"),
            original_indices: self.original_of(shard_index),
            shard_request: Some(shard_request),
        };
        let body = match copy {
            Copy::Local => crate::search_phases::shard_query_id(self.node, &request, version),
            Copy::Remote(_, connection) => {
                let body = request.write_request(version).map_err(|e| unreadable("query search request", e))?;
                connection.request(QUERY_ID_ACTION_NAME, &body, Duration::MAX).map_err(crate::node_fanout::request_cause)
            }
        };
        match body {
            Ok(body) => Ok(QueryOutcome::Result(read_query_result(&body, version).map_err(|e| unreadable("query result", e))?, None)),
            Err(e) => {
                self.release(shard_index, context_id);
                Ok(QueryOutcome::Failed(e))
            }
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
                        boost: s.boost,
                        original_indices: self.original_of(i).indices,
                        shard_index: i as i32,
                        shard_id: ShardId { index: s.index.clone(), index_uuid: s.uuid.clone(), shard: s.shard as i32 },
                        context_id: s.pit_context.clone(),
                        split_shard_count_summary: Some(self.split_summary(i)),
                    }
                })
                .collect(),
            search,
            // each of the request's shards' index filters, but AliasFilter.EMPTY
            alias_filters: {
                let mut filters: Vec<(String, AliasFilter)> = Vec::new();
                for &i in shard_indices {
                    let (s, _) = &self.shards[i];
                    if let Some(f) = &s.alias_filter {
                        if !filters.iter().any(|(u, _)| u == &s.uuid) {
                            filters.push((s.uuid.clone(), f.clone()));
                        }
                    }
                }
                filters
            },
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
    fn fetch(
        &self,
        shard_index: usize,
        context_id: &ContextId,
        doc_ids: Vec<i32>,
        rescore: Vec<(i32, Vec<i32>)>,
        last_emitted: Option<LastEmittedDoc>,
    ) -> Result<FetchResult, EsException> {
        let copy = &self.shards[shard_index].1;
        let version = copy.version();
        let request = FetchRequest {
            context_id: context_id.clone(),
            doc_ids,
            last_emitted,
            shard_request: Some(self.shard_request(shard_index, version)),
            rescore_doc_ids: rescore,
            chunked: false,
            dfs: self.dfs.clone(),
            original_indices: self.original_of(shard_index),
            coordinating_task: self.parent_task.as_ref().map_or(-1, |(_, id)| *id),
        };
        let reply = match copy {
            Copy::Local => crate::search_phases::fetch(self.node, &request, version)?,
            Copy::Remote(_, connection) => {
                let body = request.write_request(&self.parent_task, version).map_err(|e| unreadable("fetch request", e))?;
                connection.request(FETCH_ID_ACTION_NAME, &body, Duration::MAX).map_err(crate::node_fanout::request_cause)?
            }
        };
        read_fetch_result(&reply, version).map_err(|e| unreadable("fetch result", e))
    }

    /// releaseIrrelevantSearchContext: a context the fetch does not read
    fn release(&self, shard_index: usize, context_id: &ContextId) {
        // a point in time's context stays (isPartOfPointInTime)
        if self.shards[shard_index].0.pit_context.is_some() {
            return;
        }
        // whether the context was there is not read; a failure to release
        // it is logged in Elasticsearch, and dropped here
        match &self.shards[shard_index].1 {
            Copy::Local => {
                crate::search_phases::free(self.node, context_id);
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

/// A document of the page: its shard, its id there, its score and, in a
/// sorted search, its sort values
struct Picked {
    shard_index: i32,
    doc: i32,
    score: f32,
    values: Option<Vec<SortValue>>,
}

/// TopDocs.merge(sort, from, size, ...) over the field documents, each
/// shard's documents with that shard's merged sort fields (the types
/// SortFieldValidation rewrites first), ties broken by shard index then
/// document: the page's documents and the index of the score's sort
/// field, if it sorts by score
fn merge_field_docs(lists: Vec<FieldDocs>, num_shards: usize, from: i32, size: i32) -> Result<(Vec<Picked>, Option<usize>), EsException> {
    let mut fields: Vec<Vec<MergeSortField>> = vec![Vec::new(); num_shards];
    let mut hits: Vec<Vec<SortedHit>> = (0..num_shards).map(|_| Vec::new()).collect();
    // a collapse's group value of each shard's document
    let mut groups: std::collections::HashMap<(usize, i32), SortFieldValue> = std::collections::HashMap::new();
    let collapsed = lists.iter().any(|(_, _, g)| g.is_some());
    for (list_fields, docs, list_groups) in lists {
        let list_fields = list_fields.unwrap_or_default();
        if collapsed && list_groups.as_ref().is_none_or(|g| g.len() != docs.len()) {
            return Err(EsException::internal(format!("collapsed top documents of {} documents and other group values", docs.len())));
        }
        for (at, d) in docs.into_iter().enumerate() {
            let shard = usize::try_from(d.shard_index).ok().filter(|&s| s < num_shards).ok_or_else(|| EsException::internal(format!("a document of the unknown shard index [{}]", d.shard_index)))?;
            fields[shard] = list_fields.clone();
            let values = d.fields.iter().map(SortValue::from_wire).collect::<Result<Vec<_>, _>>()?;
            if let Some(g) = &list_groups {
                groups.insert((shard, d.doc), g[at].clone());
            }
            hits[shard].push(SortedHit { doc: d.doc, score: d.score, values });
        }
    }
    let merged_window = |hits: Vec<Vec<SortedHit>>| -> Result<_, EsException> {
        if !collapsed {
            return crate::sort::merge_wire(&fields, hits, from.max(0) as usize, size.max(0) as usize);
        }
        // TopFieldGroups.merge: the documents in sort order, each group's
        // first one kept, then the page of them
        let all = hits.iter().map(Vec::len).sum();
        let (merged_fields, merged) = crate::sort::merge_wire(&fields, hits, 0, all)?;
        let mut seen: Vec<&SortFieldValue> = Vec::new();
        let mut unique = Vec::new();
        for (s, h) in merged {
            let group = &groups[&(s, h.doc)];
            if !seen.contains(&group) {
                seen.push(group);
                unique.push((s, h));
            }
        }
        Ok((merged_fields, unique.into_iter().skip(from.max(0) as usize).take(size.max(0) as usize).collect()))
    };
    let (merged_fields, merged) = merged_window(hits)?;
    // sortDocs: a collapse by relevance alone is not sorted by field (its
    // hits keep their scores and show no sort values)
    if collapsed && merged_fields.len() == 1 && merged_fields[0].ty == LuceneSortType::Score {
        return Ok((merged.into_iter().map(|(s, h)| Picked { shard_index: s as i32, doc: h.doc, score: h.score, values: None }).collect(), None));
    }
    // getHits: the last sort field of the score's type
    let score_index = merged_fields.iter().rposition(|f| f.ty == LuceneSortType::Score);
    Ok((
        merged.into_iter().map(|(s, h)| Picked { shard_index: s as i32, doc: h.doc, score: h.score, values: Some(h.values) }).collect(),
        score_index,
    ))
}

/// A list of top documents: its merged sort fields (a sorted search's),
/// its documents with their shard indices, and a collapse's group values
type FieldDocs = (Option<Vec<MergeSortField>>, Vec<ScoreDoc>, Option<Vec<SortFieldValue>>);

/// RestCountAction's response: terminated_early when the count has a
/// terminate_after (null when no shard said), the count, then the
/// broadcast shards header
fn count_json(terminated: Option<Option<bool>>, total: i64, num_shards: usize, failed: usize, failures: Option<String>) -> String {
    let mut out = String::from("{");
    match terminated {
        Some(Some(t)) => out.push_str(&format!(r#""terminated_early":{t},"#)),
        Some(None) => out.push_str(r#""terminated_early":null,"#),
        None => {}
    }
    out.push_str(&format!(r#""count":{total},"_shards":{{"total":{num_shards},"successful":{},"skipped":0,"failed":{failed}"#, num_shards - failed));
    if let Some(f) = failures {
        out.push_str(&format!(r#","failures":[{f}]"#));
    }
    out.push_str("}}");
    out
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A random sampler the request gave no seed draws one as it is parsed
/// (Randomness.get().nextInt()); the coordinator parses the request once,
/// so the seed its result shows is the one the shards sampled with: this
/// node's own parse of the aggregations takes the sent builders' seeds
fn same_seeds(specs: &mut [crate::aggs::AggSpec], sent: &[es_transport::aggregations::AggregationBuilder]) {
    for spec in specs {
        let Some(b) = sent.iter().find(|b| b.name == spec.name) else { continue };
        if let (crate::aggs::AggKind::RandomSampler(rs), es_transport::aggregations::BuilderKind::RandomSampler { seed, .. }) = (&mut spec.kind, &b.kind) {
            rs.seed = *seed;
        }
        same_seeds(&mut spec.subs, &b.subs.aggs);
    }
}

/// The search of the shards, coordinated here (TransportSearchAction with
/// SearchQueryThenFetchAsyncAction, then FetchSearchPhase): its response
pub(crate) fn search(
    node: &Node,
    req: &RestRequest,
    params: &SearchParams,
    count: bool,
    dfs: bool,
    scroll: Option<i64>,
    pit_id: Option<String>,
    original_indices: Vec<String>,
    shards: Vec<CoordinatedShard>,
    allow_partial: bool,
    started: Instant,
    expand: &mut dyn FnMut(&mut Vec<String>, bool) -> Result<(), EsException>,
) -> Result<Response, EsException> {
    // the source as the cross-cluster search writes it, its refusals
    // naming this search
    let mut source: SearchSource = crate::ccs::source_of_sorted(req, params, true).map_err(|mut e| {
        if let Some(what) = e.reason.strip_suffix(" in a cross-cluster search is not supported yet") {
            e = not_supported(what);
        }
        e
    })?;
    // RestCountAction: a count is a search of no hits that tracks them all,
    // with the URL's min_score
    if count {
        source.size = 0;
        source.track_total_hits_up_to = Some(TRACK_ACCURATE);
        source.min_score = params.min_score;
    }
    let seq_no_asked = source.seq_no_primary_term == Some(true);
    // the aggregations, as this node reduces them
    let mut agg_request = crate::search::body_aggs(&params.body).map_err(crate::action::dsl_exception)?.unwrap_or_default();
    if let Some(tree) = &source.aggregations {
        same_seeds(&mut agg_request.aggs, &tree.aggs);
    }
    let aggs_requested = source.aggregations.is_some();
    // SearchRequest.resolveTrackTotalHitsUpTo: a scroll tracks them all
    let track_total_hits_up_to = if scroll.is_some() { TRACK_ACCURATE } else { source.track_total_hits_up_to.unwrap_or(TRACK_DEFAULT) };
    let parent_task = crate::tasks::current().map(|t| (node.local.id.clone(), t.id));
    let indices_options = params.indices_options.unwrap_or(crate::indices_options::IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED).to_wire();
    let absolute_start_millis = now_millis();
    let search = SearchRequest {
        parent_task: parent_task.clone(),
        search_type: if dfs { search::DFS_QUERY_THEN_FETCH } else { search::QUERY_THEN_FETCH },
        indices: original_indices.clone(),
        routing: params.routing.clone(),
        preference: params.preference.clone(),
        // a scroll's keep alive, in milliseconds
        scroll: scroll.map(|ms| search::TimeValue { duration: ms, unit: 2 }),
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
    let mut plan = Plan {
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
        dfs: None,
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
    let mut query_phase = "query";
    if dfs {
        query_phase = "dfs_query";
        // SearchDfsQueryThenFetchAsyncAction: each shard's DFS phase, this
        // node's here, the others' at once
        let results: Vec<Result<Result<DfsResult, EsException>, EsException>> = std::thread::scope(|scope| {
            let plan = &plan;
            let handles: Vec<_> = (0..num_shards)
                .map(|i| match plan.shards[i].1 {
                    Copy::Local => None,
                    Copy::Remote(..) => Some(scope.spawn(move || plan.dfs_shard(i))),
                })
                .collect();
            handles
                .into_iter()
                .enumerate()
                .map(|(i, h)| match h {
                    None => plan.dfs_shard(i),
                    Some(h) => h.join().unwrap_or_else(|_| Err(EsException::internal("a shard's DFS phase failed"))),
                })
                .collect()
        });
        let mut answered: Vec<(usize, DfsResult)> = Vec::new();
        for (i, r) in results.into_iter().enumerate() {
            match r? {
                Ok(result) => answered.push((i, result)),
                Err(e) => outcomes[i] = Some(QueryOutcome::Failed(e)),
            }
        }
        if answered.is_empty() {
            let failures = outcomes
                .iter()
                .enumerate()
                .filter_map(|(i, o)| match o {
                    Some(QueryOutcome::Failed(e)) => {
                        let (s, copy) = &plan.shards[i];
                        Some((s.shard, s.index.clone(), copy.node_id(node), e.clone()))
                    }
                    _ => None,
                })
                .collect();
            return Err(crate::search::phase_failure_on("dfs", "all shards failed", failures));
        }
        // DfsQueryPhase: the statistics summed, each shard queried with them
        let results: Vec<DfsResult> = answered.iter().map(|(_, r)| r.clone()).collect();
        plan.dfs = Some(AggregatedDfs::aggregate(&results));
        let queried: Vec<(usize, Result<QueryOutcome, EsException>)> = std::thread::scope(|scope| {
            let plan = &plan;
            let handles: Vec<_> = answered
                .iter()
                .map(|(i, r)| match plan.shards[*i].1 {
                    Copy::Local => (*i, &r.context_id, None),
                    Copy::Remote(..) => (*i, &r.context_id, Some(scope.spawn(move || plan.query_id(*i, &r.context_id)))),
                })
                .collect();
            handles
                .into_iter()
                .map(|(i, context_id, h)| match h {
                    None => (i, plan.query_id(i, context_id)),
                    Some(h) => (i, h.join().unwrap_or_else(|_| Err(EsException::internal("a shard's query phase failed")))),
                })
                .collect()
        });
        for (i, outcome) in queried {
            outcomes[i] = Some(outcome?);
        }
    } else {
        let remote = std::thread::scope(|scope| {
            let handles: Vec<_> = by_node
                .iter()
                .map(|(_, list)| {
                    let plan = &plan;
                    scope.spawn(move || -> Result<(Vec<QueryOutcome>, Option<(Option<TopDocs>, TopDocsStats)>), EsException> {
                        // a search with aggregations queries each shard alone
                        // (as with search.batched_query_phase false): a node's
                        // partially reduced aggregations are not read here
                        if list.len() == 1 || aggs_requested {
                            Ok((list.iter().map(|&i| plan.query_shard(i)).collect::<Result<Vec<_>, _>>()?, None))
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
    }
    let outcomes: Vec<QueryOutcome> = outcomes.into_iter().map(|o| o.expect("each shard answered")).collect();
    // a scroll's id: each shard's context and node, in shard order
    // (TransportSearchHelper.buildScrollId)
    let scroll_id = scroll.map(|_| {
        let contexts: Vec<crate::scroll::ContextIdForNode> = outcomes
            .iter()
            .enumerate()
            .filter_map(|(i, o)| match o {
                QueryOutcome::Result(Some(r), _) => r.context_id.as_ref().map(|c| crate::scroll::ContextIdForNode {
                    session_id: c.session_id.clone(),
                    id: c.id,
                    node: plan.shards[i].1.node_id(node),
                }),
                _ => None,
            })
            .collect();
        crate::scroll::build_scroll_id(num_shards > 1, &contexts)
    });
    let request_page = {
        let s = plan.search.source.as_ref().expect("a source");
        (if s.from == -1 { DEFAULT_FROM } else { s.from }, if s.size == -1 { DEFAULT_SIZE } else { s.size })
    };
    // what the scroll's later rounds render with
    if let Some(id) = &scroll_id {
        let mut scrolls = coordinated_scrolls().lock().unwrap();
        scrolls.retain(|_, s| s.last_access.elapsed().as_millis() as i64 <= s.keep_alive_ms);
        scrolls.insert(
            id.clone(),
            CoordinatedScroll {
                params: params.clone(),
                agg_request: agg_request.clone(),
                seq_no_asked,
                keep_alive_ms: scroll.unwrap_or(0),
                last_access: Instant::now(),
            },
        );
    }
    let reduction = Reduction {
        params,
        agg_request: &agg_request,
        aggs_requested,
        track_total_hits_up_to,
        allow_partial,
        count,
        seq_no_asked,
        started,
        request_page,
        query_phase,
        scroll_id,
        scroll: scroll.is_some(),
        pit_id,
    };
    respond(&reduction, &plan, outcomes, batched, expand)
}

/// A scroll this node opened over shard copies on joined nodes: what its
/// rounds render with, the opening search's parameters and aggregations
/// (Elasticsearch's coordinator reads them off the shards' results), kept
/// as long as the scroll's keep alive
struct CoordinatedScroll {
    params: SearchParams,
    agg_request: crate::aggs::AggRequest,
    seq_no_asked: bool,
    keep_alive_ms: i64,
    last_access: Instant,
}

/// The scrolls this node coordinates over copies on joined nodes, by id
fn coordinated_scrolls() -> &'static std::sync::Mutex<std::collections::HashMap<String, CoordinatedScroll>> {
    static SCROLLS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, CoordinatedScroll>>> = std::sync::OnceLock::new();
    SCROLLS.get_or_init(Default::default)
}

/// A scroll's id names contexts this node coordinates over copies on
/// joined nodes
pub(crate) fn forget_scroll(scroll_id: &str) {
    coordinated_scrolls().lock().unwrap().remove(scroll_id);
}

/// Where a scroll round's context is: on this node, or on a joined node
enum RoundCopy {
    Local,
    Remote(Arc<Connection>),
}

/// The contexts of a scroll round and the shards their results name
struct RoundShards<'a> {
    node: &'a Node,
    contexts: Vec<(crate::scroll::ContextIdForNode, RoundCopy)>,
    targets: Vec<Option<ShardTarget>>,
    parent_task: search::ParentTask,
}

impl RoundShards<'_> {
    fn version(&self, i: usize) -> TransportVersion {
        match &self.contexts[i].1 {
            RoundCopy::Local => TransportVersion::current(),
            RoundCopy::Remote(c) => c.version(),
        }
    }

    fn context_id(&self, i: usize) -> ContextId {
        let c = &self.contexts[i].0;
        ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: None }
    }

    /// SearchScrollQueryThenFetchAsyncAction (search[phase/query/scroll])
    /// or SearchScrollQueryAndFetchAsyncAction
    /// (search[phase/query+fetch/scroll]): a shard's round
    fn query(&self, i: usize, keep_alive_ms: Option<i64>, query_and_fetch: bool) -> Result<(ShardTarget, QueryOutcome), EsException> {
        let version = self.version(i);
        let request = es_transport::search_phases::ScrollQueryRequest {
            parent_task: self.parent_task.clone(),
            context_id: self.context_id(i),
            scroll: keep_alive_ms.map(|ms| search::TimeValue { duration: ms, unit: 2 }),
        };
        let body = match &self.contexts[i].1 {
            RoundCopy::Local => crate::search_phases::shard_scroll_round(self.node, &request, version, query_and_fetch)?,
            RoundCopy::Remote(connection) => {
                let action = if query_and_fetch {
                    es_transport::search_phases::QUERY_FETCH_SCROLL_ACTION_NAME
                } else {
                    es_transport::search_phases::QUERY_SCROLL_ACTION_NAME
                };
                connection.request(action, &request.write_request(), Duration::MAX).map_err(crate::node_fanout::request_cause)?
            }
        };
        if query_and_fetch {
            let (target, query, fetch) = es_transport::search_coordination::read_scroll_query_fetch_result(&body, version)
                .map_err(|e| unreadable("scroll query and fetch result", e))?;
            Ok((target, QueryOutcome::Result(Some(query), Some(fetch))))
        } else {
            let (target, query) =
                es_transport::search_coordination::read_scroll_query_result(&body, version).map_err(|e| unreadable("scroll query result", e))?;
            Ok((target, QueryOutcome::Result(query, None)))
        }
    }
}

impl Shards for RoundShards<'_> {
    fn count(&self) -> usize {
        self.contexts.len()
    }

    fn failure_of(&self, i: usize, e: &EsException) -> ShardFailureOn {
        let t = self.targets[i].as_ref();
        (t.map_or(0, |t| t.shard as u32), t.map_or_else(String::new, |t| t.index.clone()), self.contexts[i].0.node.clone(), e.clone())
    }

    fn position(&self, f: &ShardFailureOn) -> Option<usize> {
        self.targets.iter().position(|t| t.as_ref().is_some_and(|t| t.shard as u32 == f.0 && t.index == f.1))
    }

    fn target(&self, i: usize) -> ShardTarget {
        self.targets[i].clone().expect("a shard that answered")
    }

    /// SearchScrollQueryThenFetchAsyncAction: a round's fetch
    /// (search[phase/fetch/id/scroll]) with the last document the page
    /// takes from the shard
    fn fetch(
        &self,
        i: usize,
        context_id: &ContextId,
        doc_ids: Vec<i32>,
        _rescore: Vec<(i32, Vec<i32>)>,
        last_emitted: Option<LastEmittedDoc>,
    ) -> Result<FetchResult, EsException> {
        let version = self.version(i);
        let request = es_transport::search_phases::ScrollFetchRequest {
            parent_task: self.parent_task.clone(),
            context_id: context_id.clone(),
            doc_ids,
            last_emitted,
        };
        let reply = match &self.contexts[i].1 {
            RoundCopy::Local => crate::search_phases::fetch_scroll(self.node, &request, version)?,
            RoundCopy::Remote(connection) => connection
                .request(es_transport::search_phases::FETCH_ID_SCROLL_ACTION_NAME, &request.write_request(), Duration::MAX)
                .map_err(crate::node_fanout::request_cause)?,
        };
        read_fetch_result(&reply, version).map_err(|e| unreadable("fetch result", e))
    }

    /// a scroll's contexts stay
    fn release(&self, _: usize, _: &ContextId) {}
}

/// TransportSearchScrollAction over contexts this node and joined nodes
/// hold, of a scroll this node opened: each context's round, then the
/// reduce, the fetch and the response as the opening search's; the
/// response carries `response_id` when the round asked for a keep alive.
/// A round failing on some of its shards is refused, as a scroll round of
/// this node's own contexts is.
pub(crate) fn scroll_round(
    node: &Node,
    scroll_id: &str,
    contexts: Vec<crate::scroll::ContextIdForNode>,
    query_and_fetch: bool,
    keep_alive_ms: Option<i64>,
    response_id: Option<&str>,
    total_as_int: bool,
    started: Instant,
) -> Result<Response, EsException> {
    let (mut params, agg_request, seq_no_asked) = {
        let mut scrolls = coordinated_scrolls().lock().unwrap();
        scrolls.retain(|_, s| s.last_access.elapsed().as_millis() as i64 <= s.keep_alive_ms);
        let Some(s) = scrolls.get_mut(scroll_id) else {
            return Err(EsException::not_supported(
                "a scroll round over shard copies on joined nodes, of a scroll another node opened, is not supported yet",
            ));
        };
        s.last_access = Instant::now();
        if let Some(ms) = keep_alive_ms {
            s.keep_alive_ms = ms;
        }
        (s.params.clone(), s.agg_request.clone(), s.seq_no_asked)
    };
    params.total_hits_as_int = total_as_int;
    let followers = crate::node_fanout::followers(node);
    let mut located = Vec::with_capacity(contexts.len());
    for c in contexts {
        let copy = if c.node == node.local.id {
            RoundCopy::Local
        } else {
            match followers.iter().find(|(n, _)| n.id == c.node) {
                Some((_, connection)) => RoundCopy::Remote(connection.clone()),
                None => return Err(crate::scroll::missing_nodes(&c.node)),
            }
        };
        located.push((c, copy));
    }
    let n = located.len();
    let mut shards = RoundShards {
        node,
        contexts: located,
        targets: vec![None; n],
        parent_task: crate::tasks::current().map(|t| (node.local.id.clone(), t.id)),
    };
    let results: Vec<Result<(ShardTarget, QueryOutcome), EsException>> = std::thread::scope(|scope| {
        let shards = &shards;
        let handles: Vec<_> = (0..n)
            .map(|i| match shards.contexts[i].1 {
                RoundCopy::Local => None,
                RoundCopy::Remote(_) => Some(scope.spawn(move || shards.query(i, keep_alive_ms, query_and_fetch))),
            })
            .collect();
        handles
            .into_iter()
            .enumerate()
            .map(|(i, h)| match h {
                None => shards.query(i, keep_alive_ms, query_and_fetch),
                Some(h) => h.join().unwrap_or_else(|_| Err(EsException::internal("a shard's scroll round failed"))),
            })
            .collect()
    });
    let mut outcomes = Vec::with_capacity(n);
    let mut failures = Vec::new();
    for (i, r) in results.into_iter().enumerate() {
        match r {
            Ok((target, outcome)) => {
                shards.targets[i] = Some(target);
                outcomes.push(outcome);
            }
            Err(e) => {
                failures.push(e.clone());
                outcomes.push(QueryOutcome::Failed(e));
            }
        }
    }
    if let Some(first) = failures.first() {
        if failures.len() == n {
            // every shard failed: the cause, the failure of the last shard
            // (DIVERGENCES D-0001)
            return Err(failures.last().expect("a failure").clone());
        }
        return Err(EsException::not_supported(format!(
            "a scroll that fails on {} of {n} shards (partial results) is not supported yet: {}",
            failures.len(),
            first.reason
        )));
    }
    let size = params.size.unwrap_or(DEFAULT_SIZE);
    let reduction = Reduction {
        params: &params,
        agg_request: &agg_request,
        aggs_requested: !agg_request.aggs.is_empty(),
        track_total_hits_up_to: TRACK_ACCURATE,
        allow_partial: true,
        count: false,
        seq_no_asked,
        started,
        request_page: (DEFAULT_FROM, size),
        query_phase: "query",
        scroll_id: response_id.map(str::to_string),
        scroll: true,
        pit_id: None,
    };
    // a scroll does not collapse
    let mut expand = |_: &mut Vec<String>, _: bool| Ok(());
    respond(&reduction, &shards, outcomes, Vec::new(), &mut expand)
}

/// What the reduce, the fetch and the response of a coordinated search
/// read of its request
struct Reduction<'a> {
    params: &'a SearchParams,
    agg_request: &'a crate::aggs::AggRequest,
    aggs_requested: bool,
    track_total_hits_up_to: i32,
    allow_partial: bool,
    count: bool,
    seq_no_asked: bool,
    started: Instant,
    /// the request's from and size, when no shard answers them
    request_page: (i32, i32),
    /// the phase whose failure on every shard fails the search
    query_phase: &'static str,
    /// a scroll's: its id, which the response carries
    scroll_id: Option<String>,
    /// a scroll's contexts stay, each shard's fetch naming the last
    /// document the page takes from it
    scroll: bool,
    /// a point in time's id, which the response carries
    /// (buildSearchContextId: the request's, its contexts where they were)
    pit_id: Option<String>,
}

/// The shards the phases of a coordinated search reach
trait Shards: Sync {
    fn count(&self) -> usize;
    /// a failure of the shard, with its shard, index and node
    fn failure_of(&self, shard_index: usize, e: &EsException) -> ShardFailureOn;
    /// the shard's place among the search's shards, for a failure of it
    fn position(&self, failure: &ShardFailureOn) -> Option<usize>;
    /// SearchShardTarget of the shard's hits
    fn target(&self, shard_index: usize) -> ShardTarget;
    fn fetch(
        &self,
        shard_index: usize,
        context_id: &ContextId,
        doc_ids: Vec<i32>,
        rescore: Vec<(i32, Vec<i32>)>,
        last_emitted: Option<LastEmittedDoc>,
    ) -> Result<FetchResult, EsException>;
    fn release(&self, shard_index: usize, context_id: &ContextId);
}

impl Shards for Plan<'_> {
    fn count(&self) -> usize {
        self.shards.len()
    }

    fn failure_of(&self, i: usize, e: &EsException) -> ShardFailureOn {
        let (s, copy) = &self.shards[i];
        (s.shard, s.index.clone(), copy.node_id(self.node), e.clone())
    }

    fn position(&self, f: &ShardFailureOn) -> Option<usize> {
        self.shards.iter().position(|(s, _)| s.shard == f.0 && s.index == f.1)
    }

    fn target(&self, i: usize) -> ShardTarget {
        let (s, copy) = &self.shards[i];
        ShardTarget {
            node_id: Some(copy.node_id(self.node)),
            index: s.index.clone(),
            index_uuid: s.uuid.clone(),
            shard: s.shard as i32,
            cluster_alias: None,
        }
    }

    fn fetch(
        &self,
        i: usize,
        context_id: &ContextId,
        doc_ids: Vec<i32>,
        rescore: Vec<(i32, Vec<i32>)>,
        last_emitted: Option<LastEmittedDoc>,
    ) -> Result<FetchResult, EsException> {
        Plan::fetch(self, i, context_id, doc_ids, rescore, last_emitted)
    }

    fn release(&self, i: usize, context_id: &ContextId) {
        Plan::release(self, i, context_id)
    }
}

/// The reduce of the shards' query results, the fetch of the page's
/// documents and the response (QueryPhaseResultConsumer.reduce,
/// FetchSearchPhase, AbstractSearchAsyncAction.buildSearchResponse)
fn respond(
    reduction: &Reduction<'_>,
    shards: &dyn Shards,
    outcomes: Vec<QueryOutcome>,
    batched: Vec<(Option<TopDocs>, TopDocsStats)>,
    expand: &mut dyn FnMut(&mut Vec<String>, bool) -> Result<(), EsException>,
) -> Result<Response, EsException> {
    let Reduction {
        params,
        agg_request,
        aggs_requested,
        track_total_hits_up_to,
        allow_partial,
        count,
        seq_no_asked,
        started,
        request_page,
        query_phase,
        ref scroll_id,
        scroll,
        ref pit_id,
    } = *reduction;
    let num_shards = shards.count();
    // executeNextPhase: the failures, all of the shards' or not allowed
    let failure_of = |i: usize, e: &EsException| -> ShardFailureOn { shards.failure_of(i, e) };
    let mut failures: Vec<ShardFailureOn> =
        outcomes.iter().enumerate().filter_map(|(i, o)| if let QueryOutcome::Failed(e) = o { Some(failure_of(i, e)) } else { None }).collect();
    if failures.len() == num_shards {
        return Err(crate::search::phase_failure_on(query_phase, "all shards failed", failures));
    }
    if !allow_partial && !failures.is_empty() {
        return Err(crate::search::partial_shards_failure_on("query", failures));
    }
    // QueryPhaseResultConsumer.reduce: the nodes' batched statistics and
    // merged top documents, then each shard's own
    let mut stats = Stats::new(track_total_hits_up_to);
    // each list's merged sort fields (a sorted search's) and documents,
    // their shard indices set
    // (and a collapse's group values, one per document)
    let mut lists: Vec<FieldDocs> = Vec::new();
    for (top_docs, s) in &batched {
        stats.add_stats(s);
        if let Some(t) = top_docs {
            lists.push((t.sort_fields.clone(), t.score_docs.clone(), t.collapse.as_ref().map(|(_, g)| g.clone())));
        }
    }
    let (mut from, mut size) = (DEFAULT_FROM, 0);
    let mut any_result = false;
    let mut sort_formats: Option<Vec<DocValueFormat>> = None;
    for (i, o) in outcomes.iter().enumerate() {
        let QueryOutcome::Result(Some(r), _) = o else { continue };
        any_result = true;
        // reducedQueryPhase: the last result's from, the largest size, the
        // last result's sort formats that has some
        from = r.from;
        size = size.max(r.size);
        if let Some((formats, _)) = &r.sort {
            if !formats.is_empty() {
                sort_formats = Some(formats.clone());
            }
        }
        if !r.reduced {
            stats.add_result(r);
            if let Some(t) = &r.top_docs {
                let fields = r.sort.as_ref().map(|(_, f)| f.clone());
                let docs = t.score_docs.iter().map(|d| ScoreDoc { shard_index: i as i32, ..d.clone() }).collect();
                lists.push((fields, docs, t.collapse.as_ref().map(|(_, g)| g.clone())));
            }
        }
    }
    if !any_result {
        // every result null: the batched ones' from and size are the
        // request's
        (from, size) = request_page;
    }
    // a scroll ignores from (getHits, getLastEmittedDocPerShard)
    if scroll {
        from = 0;
    }
    // mergeTopDocs: the first list with documents decides whether they
    // merge by their sort fields
    let sorted = lists.iter().find(|(_, d, _)| !d.is_empty()).is_some_and(|(f, _, _)| f.is_some());
    let (score_docs, sort_score_index): (Vec<Picked>, Option<usize>) = if sorted {
        merge_field_docs(lists, num_shards, from, size)?
    } else {
        let docs = merge_top_docs(lists.into_iter().map(|(_, d, _)| d).collect(), from, size);
        (docs.into_iter().map(|d| Picked { shard_index: d.shard_index, doc: d.doc, score: d.score, values: None }).collect(), None)
    };
    // reducedQueryPhase: the shards' suggestions grouped by name and
    // reduced (none when no shard sent any); sortDocs: the reduced
    // completion options' documents follow the page's
    let mut shard_suggestions: Vec<Vec<crate::suggest::ShardSuggestion>> = vec![Vec::new(); num_shards];
    for (i, o) in outcomes.iter().enumerate() {
        if let QueryOutcome::Result(Some(r), _) = o {
            if let Some(s) = &r.suggest {
                shard_suggestions[i] = crate::suggest::from_wire(s.clone());
            }
        }
    }
    let mut reduced_suggest = if shard_suggestions.iter().any(|s| !s.is_empty()) {
        Some(crate::suggest::reduce(shard_suggestions)?)
    } else {
        None
    };
    let suggest_docs: Vec<(usize, i32)> = reduced_suggest
        .iter()
        .flatten()
        .filter_map(|s| match s {
            crate::suggest::Reduced::Completion(c) => Some(c.options.iter().map(|o| (o.shard, o.doc))),
            _ => None,
        })
        .flatten()
        .collect();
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
        for &(shard, doc) in &suggest_docs {
            to_load[shard].push(doc);
        }
        // getLastEmittedDocPerShard: a scroll's last document of each
        // shard among the page's
        let mut last_emitted: Vec<Option<LastEmittedDoc>> = vec![None; num_shards];
        if scroll {
            let page = (stats.fetch_hits.min(i64::from(size)) as usize).min(score_docs.len());
            for d in &score_docs[..page] {
                last_emitted[d.shard_index as usize] = Some(match &d.values {
                    Some(values) => LastEmittedDoc::Field { doc: d.doc, score: d.score, fields: values.iter().map(SortValue::wire).collect() },
                    None => LastEmittedDoc::Score { doc: d.doc, score: d.score },
                });
            }
        }
        let fetches: Vec<(usize, Result<FetchResult, EsException>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = to_load
                .iter()
                .enumerate()
                .filter(|(_, docs)| !docs.is_empty())
                .filter_map(|(i, docs)| {
                    let QueryOutcome::Result(Some(r), _) = &outcomes[i] else { return None };
                    let context = r.context_id.clone()?;
                    let docs = docs.clone();
                    let rescore = r.rescore_doc_ids.clone();
                    let last = last_emitted[i].clone();
                    Some((i, scope.spawn(move || shards.fetch(i, &context, docs, rescore, last))))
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
                // releaseIrrelevantSearchContext: but a scroll's
                if to_load[i].is_empty() && !scroll {
                    if let Some(context) = &r.context_id {
                        shards.release(i, context);
                    }
                }
            }
        }
        failures.sort_by_key(|f| shards.position(f));
    }
    // getHits: the page's documents, each hit given its score and shard
    let num_hits = (stats.fetch_hits - i64::from(from)).min(i64::from(size)).min(score_docs.len() as i64).max(0) as usize;
    let mut hits: Vec<(SearchHit, Option<String>)> = Vec::new();
    for d in score_docs.iter().take(num_hits) {
        let i = d.shard_index as usize;
        let Some((f, counter)) = fetched[i].as_mut() else { continue };
        let Some(hit) = f.hits.get(*counter) else { continue };
        *counter += 1;
        let mut hit = hit.clone();
        // a sorted search's hit keeps its fetched score (the one
        // track_scores asked for), unless it sorts by score: then that
        // sort value; its sort values formatted
        if d.values.is_none() {
            hit.score = d.score;
        }
        let sort_json = match &d.values {
            Some(values) => {
                if let Some(k) = sort_score_index {
                    hit.score = match values.get(k) {
                        Some(SortValue::Float(f)) => *f,
                        Some(SortValue::Double(f)) => *f as f32,
                        Some(SortValue::Int(v)) => *v as f32,
                        Some(SortValue::Long(v)) => *v as f32,
                        _ => hit.score,
                    };
                }
                let formats = sort_formats.clone().unwrap_or_else(|| vec![DocValueFormat::Raw; values.len()]);
                if formats.len() != values.len() {
                    return Err(EsException::illegal_argument("formattedSortValues and sortValueFormats must hold the same number of items"));
                }
                let formatted = crate::sort::formatted_wire(values, &formats)?;
                (!formatted.is_empty()).then(|| format!("[{}]", formatted.join(",")))
            }
            None => None,
        };
        hit.shard = Some(shards.target(i));
        hits.push((hit, sort_json));
    }
    // reducedQueryPhase: the aggregations of the shards that answered, in
    // shard order
    let aggs_json = if aggs_requested {
        let mut shard_aggs: Vec<Vec<crate::aggs::ShardAgg>> = Vec::new();
        for o in &outcomes {
            let QueryOutcome::Result(Some(r), _) = o else { continue };
            let Some(aggs) = &r.aggs else { continue };
            shard_aggs.push(crate::aggs::wire::shard_aggs_of(&agg_request.aggs, aggs.clone(), params)?);
        }
        if shard_aggs.is_empty() {
            None
        } else {
            let typed_keys = crate::rest::value_as_bool(params.typed_keys.as_deref(), false)?;
            match crate::aggs::reduce(&agg_request.aggs, &agg_request.pipes, &shard_aggs, typed_keys) {
                Ok(json) => Some(json),
                Err(e) if e.kind == crate::aggs::reduced::RENDER_FAILED => return Ok(Response::close_without_reply()),
                Err(e) => return Err(crate::action::dsl_exception(e)),
            }
        }
    } else {
        None
    };
    // mergeSuggest: each completion option given the next hit its shard
    // fetched (its score the option's, its shard set), an option without
    // one dropped
    let mut option_hits: Vec<String> = Vec::new();
    for s in reduced_suggest.iter_mut().flatten() {
        let crate::suggest::Reduced::Completion(c) = s else { continue };
        let mut kept = Vec::with_capacity(c.options.len());
        for o in std::mem::take(&mut c.options) {
            let Some((f, counter)) = fetched[o.shard].as_mut() else { continue };
            let Some(hit) = f.hits.get(*counter) else { continue };
            *counter += 1;
            let mut hit = hit.clone();
            hit.score = o.score;
            hit.shard = Some(shards.target(o.shard));
            let mut one = String::new();
            crate::ccs::hit_json_sorted(&hit, params, seq_no_asked, None, &mut one)?;
            option_hits.push(one);
            kept.push(o);
        }
        c.options = kept;
    }
    let suggest_json = match &reduced_suggest {
        Some(reduced) => {
            let typed_keys = crate::rest::value_as_bool(params.typed_keys.as_deref(), false)?;
            Some(crate::suggest::render(reduced, &option_hits, typed_keys))
        }
        None => None,
    };
    let failed = failures.len();
    if count {
        let total = stats.total().map(|(v, _)| v).unwrap_or(0);
        let terminated = (params.terminate_after.unwrap_or(0) != 0).then_some(stats.terminated_early);
        let failures_json = (failed > 0).then(|| crate::search::shard_failures_on_json(failures));
        return Ok(Response::json(200, count_json(terminated, total, num_shards, failed, failures_json)));
    }
    let took = started.elapsed().as_millis() as i64;
    let mut out = String::from("{");
    if let Some(id) = scroll_id {
        out.push_str(&format!(r#""_scroll_id":{},"#, crate::json::string(id)));
    }
    if let Some(id) = pit_id {
        out.push_str(&format!(r#""pit_id":{},"#, crate::json::string(id)));
    }
    out.push_str(&format!(r#""took":{took},"timed_out":{}"#, stats.timed_out));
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
    let mut rendered = Vec::with_capacity(hits.len());
    for (h, sort) in &hits {
        let mut one = String::new();
        crate::ccs::hit_json_sorted(h, params, seq_no_asked, sort.as_deref(), &mut one)?;
        rendered.push(one);
    }
    // ExpandSearchPhase: a collapse's inner hits, searched per hit
    expand(&mut rendered, seq_no_asked)?;
    out.push_str(&rendered.join(","));
    out.push_str("]}");
    if let Some(a) = aggs_json {
        out.push_str(r#","aggregations":"#);
        out.push_str(&a);
    }
    if let Some(s) = suggest_json {
        out.push(',');
        out.push_str(&s);
    }
    out.push('}');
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

    fn field_doc(doc: i32, shard_index: i32, n: i64) -> ScoreDoc {
        ScoreDoc { doc, score: f32::NAN, shard_index, fields: vec![es_transport::search_phases::SortFieldValue::Long(n)] }
    }

    #[test]
    fn field_documents_merge_by_their_values_then_shard_then_document() {
        use es_transport::search_phases::SortMissing;
        let desc = vec![MergeSortField { field: Some("n".into()), ty: LuceneSortType::Long, missing: SortMissing::Null, reverse: true }];
        // a node's merged documents of shards 0 and 2, and shard 1's own
        let lists = vec![
            (Some(desc.clone()), vec![field_doc(7, 2, 9), field_doc(3, 0, 5), field_doc(1, 2, 5)], None),
            (Some(desc.clone()), vec![field_doc(4, 1, 5), field_doc(2, 1, 1)], None),
        ];
        let (picked, score_index) = merge_field_docs(lists, 3, 1, 3).unwrap();
        assert_eq!(picked.iter().map(|p| (p.shard_index, p.doc)).collect::<Vec<_>>(), [(0, 3), (1, 4), (2, 1)]);
        assert_eq!(picked[0].values, Some(vec![SortValue::Long(5)]));
        assert_eq!(score_index, None);
        // sorted by score first: its index found
        let by_score = vec![
            MergeSortField { field: None, ty: LuceneSortType::Score, missing: SortMissing::Null, reverse: false },
            desc[0].clone(),
        ];
        let doc = ScoreDoc {
            doc: 0,
            score: f32::NAN,
            shard_index: 0,
            fields: vec![es_transport::search_phases::SortFieldValue::Float(1.5), es_transport::search_phases::SortFieldValue::Long(2)],
        };
        let (_, score_index) = merge_field_docs(vec![(Some(by_score), vec![doc], None)], 1, 0, 10).unwrap();
        assert_eq!(score_index, Some(0));
    }

    #[test]
    fn collapsed_documents_merge_keeping_each_groups_first_then_the_page() {
        use es_transport::search_phases::SortMissing;
        let desc = vec![MergeSortField { field: Some("n".into()), ty: LuceneSortType::Long, missing: SortMissing::Null, reverse: true }];
        let g = |s: &str| SortFieldValue::BytesRef(s.as_bytes().to_vec());
        // groups a, b, a, c, b, null in sort order (shard 0's docs, shard 1's)
        let lists = vec![
            (Some(desc.clone()), vec![field_doc(1, 0, 9), field_doc(2, 0, 7), field_doc(3, 0, 4)], Some(vec![g("a"), g("a"), g("b")])),
            (Some(desc.clone()), vec![field_doc(5, 1, 8), field_doc(6, 1, 6), field_doc(7, 1, 1)], Some(vec![g("b"), g("c"), SortFieldValue::Null])),
        ];
        let (picked, _) = merge_field_docs(lists.clone(), 2, 0, 10).unwrap();
        assert_eq!(picked.iter().map(|p| (p.shard_index, p.doc)).collect::<Vec<_>>(), [(0, 1), (1, 5), (1, 6), (1, 7)]);
        // from and size count groups
        let (picked, _) = merge_field_docs(lists.clone(), 2, 1, 2).unwrap();
        assert_eq!(picked.iter().map(|p| (p.shard_index, p.doc)).collect::<Vec<_>>(), [(1, 5), (1, 6)]);
        let mut short = lists;
        short[1].2 = Some(vec![g("b")]);
        assert!(merge_field_docs(short, 2, 0, 10).is_err());
    }

    #[test]
    fn sort_values_are_formatted_by_the_formats_the_shards_sent() {
        let date = |format_sort_values: bool| DocValueFormat::DateTime {
            pattern: "strict_date_optional_time".into(),
            locale: "en-US".into(),
            zone: "Z".into(),
            nanos: false,
            format_sort_values,
        };
        let mut ip = [0u8; 16];
        ip[10] = 0xff;
        ip[11] = 0xff;
        ip[12..].copy_from_slice(&[10, 0, 0, 1]);
        let values = vec![
            SortValue::Long(86_400_000),
            SortValue::Long(86_400_000),
            SortValue::Bytes(Some(ip.to_vec())),
            SortValue::Bytes(Some(b"fox".to_vec())),
            SortValue::Bytes(None),
            SortValue::Double(1.5),
        ];
        let formats = vec![date(true), date(false), DocValueFormat::Ip, DocValueFormat::Raw, DocValueFormat::Raw, DocValueFormat::Raw];
        let out = crate::sort::formatted_wire(&values, &formats).unwrap();
        assert_eq!(out, [r#""1970-01-02T00:00:00.000Z""#, "86400000", r#""10.0.0.1""#, r#""fox""#, "null", "1.5"]);
    }

    #[test]
    fn counts_render_as_rest_count_action_does() {
        assert_eq!(count_json(None, 7, 2, 0, None), r#"{"count":7,"_shards":{"total":2,"successful":2,"skipped":0,"failed":0}}"#);
        assert_eq!(
            count_json(Some(None), 0, 1, 1, Some("{}".into())),
            r#"{"terminated_early":null,"count":0,"_shards":{"total":1,"successful":0,"skipped":0,"failed":1,"failures":[{}]}}"#
        );
        assert!(count_json(Some(Some(true)), 3, 2, 0, None).starts_with(r#"{"terminated_early":true,"count":3,"#));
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
