// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/query/SearchExecutionContext.java (sliceFilter), index/SliceSelection.java,
//     search/fetch/subphase/FetchFieldsPhase.java (the _slice metadata field)
//   search/rescore/RescorePhase.java (validateSort, rewriteTopFieldDocs)
//   search/aggregations/metrics/TopHitsAggregator.java (buildAggregation:
//     a bucket's top docs rescored and fetched on the shard),
//     search/aggregations/metrics/TopHitsAggregationBuilder.java (doBuild),
//     search/internal/SubSearchContext.java, search/SearchService.java
//     (the aggregations' sub-search over the request's query and fields)
//   index/IndexService.java (parseRuntimeMappings: the request's runtime
//     fields over the index's)
//   rest/action/search/{RestSearchAction,RestCountAction}.java
//   action/search/TransportSearchAction.java (executeSearch, buildIndexAliasFilter,
//     shouldPreFilterSearchShards, buildPerIndexOriginalIndices: READ blocks,
//     resolveIndexBoosts)
//   action/ResolvedIndices.java (the HashMap<Index> of concrete local indices)
//   action/search/AbstractSearchAsyncAction.java (shard order, empty response, shard failures)
//   action/search/SearchShardIterator.java, index/shard/ShardId.java (compareTo)
//   cluster/routing/OperationRouting.java (searchShards, computeTargetedShards)
//   cluster/routing/IndexRouting.java (ExtractFromSource.collectSearchShards)
//   action/search/SearchPhaseController.java (sortDocs / mergeTopDocs,
//     TopDocsStats.getTotalHits, reducedQueryPhase, newSearchPhaseResults)
//   action/search/{QueryPhaseResultConsumer,CountOnlyQueryPhaseResultConsumer}.java
//   search/SearchService.java (canRewriteToMatchNone; parseSource: the embeddings field)
//   index/mapper/MappedFieldType.java (unsupportedEmbeddings)
//   search/DefaultSearchContext.java (buildFilteredQuery, preProcess: the result window,
//     the index boost)
//   index/query/SearchExecutionContext.java (toQuery: the query built before it is filtered;
//     nowInMillis and isCacheable)
//   rest/action/search/RestExplainAction.java, action/explain/{ExplainRequest,
//     TransportExplainAction,ExplainResponse}.java (the explain API)
//   search/{SearchHit,SearchHits}.java (toXContent shape, metadata fields)
//   index/mapper/IgnoredFieldMapper.java (_ignored read from doc values)
//   search/fetch/subphase/FetchSourcePhase.java (getProcessor, hitExecute)
//   search/fetch/subphase/MatchedQueriesPhase.java (named queries: matches and scores per hit)
//   search/lookup/{Source,SourceFilter}.java (filter: a source read as a map is filtered as one)
//   search/fetch/FetchPhase.java (maybeExcludeVectorFields, the `fields` option: fetch_fields.rs)
//   action/search/DfsQueryPhase.java (mergeKnnResults, aggregateDfs)
//   search/dfs/{DfsPhase,AggregatedDfs}.java (collectStatistics: the statistics the weights of
//     the query and the rescore queries read), search/internal/ContextIndexSearcher.java
//     (termStatistics, collectionStatistics with an aggregated DFS)
//   action/search/TransportSearchAction.java (adjustSearchType: knn always, one shard never)
//   action/search/SearchDfsQueryThenFetchAsyncAction.java (rewriteShardSearchRequest)
//   search/builder/SearchSourceBuilder.java (query(): the sub-searches; parseXContent: the keys
//     read per token, throwUnknownKey; IndexBoost)
//   search/SearchService.java (parseSource: sort, track_scores, search_after; sort.rs)
//   action/search/SearchRequest.java (validate: search_after with from, a point in time;
//     rewrite: the point in time's _shard_doc tiebreaker; getOrCreateAbsoluteStartMillis)
//   action/search/TransportOpenPointInTimeAction.java (the open phase: can_match, then a
//     reader context per shard)
//   search/SearchService.java (executeQueryPhase: a single shard fetches with its query;
//     search.fetch_phase_chunked_enabled), action/search/SearchTransportService.java
//     (sendExecuteFetch: chunked fetch), TransportSearchAction.adjustSearchType (knn: DFS)
//   search/fetch/subphase/{StoredFieldsPhase,FetchDocValuesPhase}.java, search/fetch/FetchContext.java
//     (stored_fields and docvalue_fields: fetch_doc_fields.rs)
//   search/fetch/subphase/ScriptFieldsPhase.java, search/builder/SearchSourceBuilder.java (ScriptField's
//     parser), search/SearchService.java (parseSource: index.max_script_fields, the scripts compiled)
//   common/document/DocumentField.java (getValidValuesWriter: <unserializable>)
//   search/builder/SearchSourceBuilder.java, action/search/SearchRequest.java (validate in a
//     scroll context), search/query/QueryPhaseCollectorManager.java (forScroll: the docs after
//     the last emitted one), action/search/FetchSearchPhase.java (getLastEmittedDocPerShard),
//     action/search/SearchScrollAsyncAction.java (a round's reduce and response; scroll.rs)
//   search/query/QueryPhaseCollectorManager.java (forCollapsing), action/search/ExpandSearchPhase.java
//     (field collapsing and its group searches: collapse.rs)
//   search/fetch/subphase/FetchVersionPhase.java, search/fetch/subphase/SeqNoPrimaryTermPhase.java,
//     search/SearchHit.java (toInnerXContent), rest/action/search/RestSearchAction.java
//     (serializationParams): the version and seq_no_primary_term options
//   index/mapper/vectors/SparseVectorFieldMapper.java (syntheticVectorsLoader: the term vectors
//     a stored field is read back from)
//   index/query/functionscore/FunctionScoreQueryBuilder.java (fromXContent: the order its
//     query and filters parse in), common/lucene/search/function/RandomScoreFunction.java
//     (the index and shard salt)
//   search/fetch/subphase/InnerHitsPhase.java, search/fetch/subphase/highlight/HighlightPhase.java
//     (the nested inner hits' highlight), search/fetch/subphase/highlight/HighlightUtils.java
//     (loadFieldValues: a stored field's values from the hit's stored fields)
//   and, under modules/parent-join/src/main/java/org/elasticsearch/join/:
//   query/ParentChildInnerHitContextBuilder.java (JoinFieldInnerHitSubContext.topDocs
//     and getSortedDocValue: the inner hits of has_child and has_parent)
//
// _search and _count as the coordinating node runs them: the request's
// index expressions resolve to concrete indices, each with the aliases
// whose filters apply and the routing values that narrow its shards; the
// shards are searched in ShardId order (shard number, then index name),
// each returning its top from+size hits, its hit count and its partial
// aggregations; the coordinator merges the hits by score, then shard, then
// doc (the order of Lucene's TopDocs.merge), sums the counts, reduces the
// aggregations and fetches the returned window from the shards that hold
// it. Indices this node manages are searched through each shard's external
// reader (the last refresh); read-only indices from each shard's latest
// commit. Response bytes follow ES key order and float formatting; took
// naturally differs. Shards run one after another on this node; ES runs
// them concurrently, which changes no response byte. A request with a knn
// section runs its knn searches on every shard first (knn.rs), keeps the
// best k of each across the shards, and searches each shard with the
// request's query and the kept knn hits as `should` clauses. A sorted
// request (sort.rs) collects each shard's hits in sort order with their
// sort values and merges them by those values.
//
// Before the query phase, the can_match pre-filter (can_match.rs) leaves
// out the shards whose rewritten query cannot match; the remaining shards
// take shard indices in their natural order.
//
// Not served, each an explicit error: a search whose query translates for
// some indices and not others (Elasticsearch answers partial results with
// shard failures), a knn section beside a query scored with term
// statistics over more than one shard (the DFS phase's global statistics
// are not computed), and the pre-filter over indices served read-only.

use std::collections::{hash_map::Entry, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code, JavaHashSet};
use core_codec_lucene::knn::merge_top_docs;
use core_codec_lucene::matches::SegmentDocsCache;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{count, matching_docs, scores_by_leaf, search_with, Hit, Query, Similarity};
use core_codec_lucene::stored_fields::{StoredField, StoredValue};
use crate::fetch_doc_fields::{DocFieldsPlan, LeafColumn, SourceRequest, StoredFieldsContext};
use es_index::blocks::{index_blocked_exception, BlockLevel};
use es_index::errors::EsException;
use es_index::routing::IndexRouting;
use es_index::shard_metrics::ShardMetrics;
use es_index::stats::JavaHashMap;
use es_index::settings::{search_limit, INDEX_MAX_RESULT_WINDOW, INDEX_MAX_TERMS_COUNT};
use es_data::json::{JVal, Node as JNode};
use es_data::synthetic::{SegmentColumns, SynthError, SyntheticSource};
use serde_json::Value;

use crate::action::{dsl_exception, Node, Resolved};
use crate::aggs::{AggRequest, AggSpec, ShardAgg};
use crate::can_match::{self, Constants, Context, IndexContext, SourceQuery};
use crate::dsl::{self, DslError};
use crate::fetch_fields::{FieldAndFormat, FieldFetcher, HitData};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{java_float, string};
use crate::knn::{KnnContext, KnnPlan, KnnRequest, KnnSearch, LeafHit};
use crate::query_phase::{Limits, Shape};
use crate::resolver::{concrete_index_names, filtering_aliases, resolve_expressions, resolve_search_routing, Project};
use crate::rest::RestRequest;
use crate::source_filter::{detected_as_json, not_x_content, undetected_source, FetchSourceContext, SourceFilter};
use crate::synthetic_vectors::{Loaded, VectorSource};
use crate::update::{from_node, JMap, Value as JavaValue};
use crate::sort::{self, AfterValue, ShardSort, SortSpec, SortValue, SortedHit};
use crate::search_usage::SearchUsage;
use crate::scroll::{LastEmitted, Round, ScrollSearch, ScrollTarget, ShardScroll};
use crate::search_params::{
    read_count_params, read_search_params, SearchParams, DEFAULT_TRACK_TOTAL_HITS_UP_TO, TRACK_TOTAL_HITS_ACCURATE,
    TRACK_TOTAL_HITS_DISABLED,
};

/// Elasticsearch's default "BM25" similarity is LegacyBM25Similarity, which
/// scores with BM25Similarity.scorer(boost * (1 + k1), ...) — k1 = 1.2f.
/// (server/src/main/java/org/elasticsearch/lucene/similarity/
/// LegacyBM25Similarity.java, Apache-2.0 header.)
/// AggregationPhase.executeInSortOrder: the documents the aggregations of
/// a request holding a time_series aggregation collect, searched apart
/// from the query phase (TimeSeriesIndexSearcher over the rewritten
/// query): every live match, terminate_after aside, that min_score keeps,
/// scored in the aggregations' score mode. Without an aggregation that
/// needs scores the query is weighted without them, and only a query
/// whose matches then score one constant is served.
fn time_series_docs(
    reader: &mut IndexReader,
    query: &Query,
    min_score: Option<f32>,
    specs: &[AggSpec],
) -> Result<Vec<Vec<i32>>, EsException> {
    let Some(min) = min_score else {
        return matching_docs(reader, query).map_err(search_failure(query));
    };
    if crate::aggs::needs_scores(specs) {
        let scored = core_codec_lucene::search::live_matches_by_leaf(reader, query, ES_DEFAULT_SIMILARITY)
            .map_err(search_failure(query))?;
        return Ok(scored.iter().map(|leaf| leaf.iter().filter(|(_, s)| *s >= min).map(|&(d, _)| d).collect()).collect());
    }
    match crate::aggs::unscored_constant(query, 1.0) {
        Some(score) if score >= min => matching_docs(reader, query).map_err(search_failure(query)),
        Some(_) => Ok(vec![Vec::new(); reader.leaves.len()]),
        None => Err(EsException::not_supported(
            "[min_score] with a [time_series] aggregation, over a query whose matches score other than one constant \
             without scores, is not supported yet"
                .to_string(),
        )),
    }
}

pub(crate) const ES_DEFAULT_SIMILARITY: Similarity = Similarity { boost: 1.0f32 * (1.0f32 + 1.2f32) };

/// SearchRequest.DEFAULT_PRE_FILTER_SHARD_SIZE
const DEFAULT_PRE_FILTER_SHARD_SIZE: usize = 128;

const SEARCH_BODY_KEYS: &[&str] = &[
    "query",
    "post_filter",
    "runtime_mappings",
    "slice",
    "pit",
    "size",
    "from",
    "aggs",
    "aggregations",
    "_source",
    "knn",
    "fields",
    "sort",
    "track_scores",
    "explain",
    "search_after",
    "track_total_hits",
    "stored_fields",
    "docvalue_fields",
    "suggest",
    "retriever",
    "terminate_after",
    "timeout",
    "min_score",
    "stats",
    "highlight",
    "collapse",
    "version",
    "seq_no_primary_term",
    "rescore",
    "indices_boost",
    "script_fields",
    "profile",
];
const COUNT_BODY_KEYS: &[&str] = &["query"];

/// SearchSourceBuilder.parseXContent: the keys it reads from a value token
/// (project_routing only for a search request)...
const SOURCE_VALUE_KEYS: &[&str] = &[
    "project_routing", "from", "size", "timeout", "terminate_after", "min_score", "version", "seq_no_primary_term",
    "explain", "track_scores", "track_total_hits", "_source", "stored_fields", "sort", "profile",
];
/// ... from an object (rank: es.search.rank_supported defaults to true) ...
const SOURCE_OBJECT_KEYS: &[&str] = &[
    "retriever", "query", "post_filter", "knn", "rank", "_source", "script_fields", "aggregations", "aggs", "highlight",
    "suggest", "sort", "rescore", "ext", "slice", "collapse", "pit", "runtime_mappings",
];
/// ... and from an array; any other key, or a null, is unknown.
const SOURCE_ARRAY_KEYS: &[&str] = &[
    "stored_fields", "docvalue_fields", "fields", "indices_boost", "sort", "rescore", "stats", "_source", "search_after",
    "knn", "sub_searches",
];

/// SearchSourceBuilder.throwUnknownKey for a key the builder does not read
/// from its token.
fn unknown_source_key(k: &str, node: &JNode) -> Option<EsException> {
    let known = match &node.val {
        JVal::Obj(_) => SOURCE_OBJECT_KEYS,
        JVal::Arr(_) => SOURCE_ARRAY_KEYS,
        JVal::Null => &[],
        _ => SOURCE_VALUE_KEYS,
    };
    (!known.contains(&k)).then(|| {
        EsException::parsing(node.line, node.column, format!("Unknown key for a {} in [{k}].", node.val.token_name()))
    })
}

fn internal(e: impl std::fmt::Display) -> EsException {
    EsException::internal(e.to_string())
}

/// A failure of the search runtime running `query`: an interval rule's
/// expansion limit as Elasticsearch reports it, anything else internal.
fn search_failure(query: &Query) -> impl Fn(core_codec_lucene::reader::BoxErr) -> EsException + '_ {
    move |e| runtime_failure(e.as_ref(), query).unwrap_or_else(|| internal(e))
}

/// The failures of the search runtime Elasticsearch reports as its own:
/// an interval rule's expansion limit; IndexSearcher.TooManyClauses, which
/// ContextIndexSearcher.rewrite turns into an IllegalArgumentException;
/// the IllegalArgumentException (or NullPointerException) a multi-term
/// rewrite throws; the failures of an Elasticsearch query rewritten
/// against the reader.
pub(crate) fn runtime_failure(e: &(dyn std::error::Error + Send + Sync + 'static), query: &Query) -> Option<EsException> {
    if let Some(f) = crate::intervals_query::search_failure(e, query) {
        return Some(f);
    }
    // a scripted similarity's negative score
    if let Some(f) = crate::similarity_scripts::search_failure(e) {
        return Some(f);
    }
    if let Some(t) = e.downcast_ref::<core_codec_lucene::search::TooManyClauses>() {
        return Some(
            EsException::illegal_argument("Query rewrite failed: too many clauses")
                .with_cause(EsException::java("too_many_clauses", t.to_string())),
        );
    }
    // a query an Elasticsearch query class builds against the reader
    // (multi_match over field patterns), or a failure of its rewrite
    if let Some(d) = e.downcast_ref::<crate::dsl::DslError>() {
        return Some(crate::action::dsl_exception(d.clone()));
    }
    // one such query's failure built whole (query_string's parse failure)
    if let Some(x) = e.downcast_ref::<EsException>() {
        return Some(x.clone());
    }
    // a runtime field's script failing as the query reads it
    if let Some(f) = e.downcast_ref::<crate::runtime_fields::ScriptFailure>() {
        return Some(f.exception());
    }
    if let Some(m) = e.downcast_ref::<core_codec_lucene::search::MultiTermError>() {
        return Some(match m {
            core_codec_lucene::search::MultiTermError::IllegalArgument(reason) => EsException::illegal_argument(reason.clone()),
            core_codec_lucene::search::MultiTermError::NullPointer(reason) => {
                EsException::new("null_pointer_exception", reason.clone(), 500)
            }
            core_codec_lucene::search::MultiTermError::IllegalState(reason) => {
                EsException::new("illegal_state_exception", reason.clone(), 500)
            }
        });
    }
    None
}

/// SearchExecutionContext.toQuery of the query builders the shard builds
/// against its reader (query_string, simple_query_string, multi_match and
/// combined_fields read which fields its segments hold): Elasticsearch has
/// built them before DefaultSearchContext.buildFilteredQuery looks at the
/// query (NestedHelper reads the clauses they build), so they are built
/// here where that helper looks: through boolean, boost and constant score
/// queries.
fn build_deferred(q: Query, reader: &mut IndexReader) -> Result<Query, core_codec_lucene::reader::BoxErr> {
    let deferred = |c: &core_codec_lucene::search::CustomQuery| {
        let r = &*c.0;
        crate::query_string::is_deferred(r)
            || crate::simple_query_string::is_deferred(r)
            || crate::multi_match::is_deferred(r)
            || crate::combined_fields::is_deferred(r)
    };
    let all = |qs: Vec<Query>, reader: &mut IndexReader| -> Result<Vec<Query>, core_codec_lucene::reader::BoxErr> {
        qs.into_iter().map(|q| build_deferred(q, reader)).collect()
    };
    Ok(match q {
        Query::Custom(c) if deferred(&c) => {
            let built = c.0.rewrite(reader)?;
            build_deferred(built, reader)?
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => Query::Bool {
            must: all(must, reader)?,
            should: all(should, reader)?,
            must_not: all(must_not, reader)?,
            filter: all(filter, reader)?,
            minimum_should_match,
        },
        Query::Boost { query, boost } => Query::Boost { query: Box::new(build_deferred(*query, reader)?), boost },
        Query::ConstantScore(inner) => Query::ConstantScore(Box::new(build_deferred(*inner, reader)?)),
        other => other,
    })
}

type Kinds = dsl::FieldMap;

/// A QueryShardException names the index it was built against.
/// SearchPhaseExecutionException(phase, "all shards failed") over the
/// shards' failures (ShardSearchFailure: shard, index, node, cause). Its
/// failed_shards and root causes are the failures grouped as
/// ExceptionsHelper.groupBy groups them (by index, message and cause
/// class, the first of each kept); it renders no cause (the guessed one
/// would repeat a shard's). Its status: the first shard status from 502 to
/// 504, else the last one of 500 or more, else the first failure's.
/// ExceptionsHelper.groupBy: the failures of one index with the same
/// cause, the first of each kept
fn group_shard_failures(failures: Vec<ShardFailureOn>) -> Vec<ShardFailureOn> {
    let mut grouped: Vec<ShardFailureOn> = Vec::new();
    for f in failures {
        let same = |g: &ShardFailureOn| {
            g.1 == f.1 && g.3.error_type == f.3.error_type && g.3.reason == f.3.reason && g.3.null_reason == f.3.null_reason
        };
        if !grouped.iter().any(same) {
            grouped.push(f);
        }
    }
    grouped
}

/// A shard's failure: the shard, its index, the node it failed on and the
/// cause
pub(crate) type ShardFailureOn = (u32, String, String, EsException);

/// The failures of shards searched on this node
fn on_node(node: &str, failures: Vec<(u32, String, EsException)>) -> Vec<ShardFailureOn> {
    failures.into_iter().map(|(shard, index, e)| (shard, index, node.to_string(), e)).collect()
}

/// ShardSearchFailure.toXContent of each failure
fn shard_failure_objects(failures: &[ShardFailureOn]) -> Vec<String> {
    failures
        .iter()
        .map(|(shard, index, node, e)| {
            // a shard without an active copy fails without a target node
            let node = if e.error_type == "no_shard_available_action_exception" { "null".to_string() } else { string(node) };
            format!(
                r#"{{"shard":{shard},"index":{},"node":{node},"reason":{{{}}}}}"#,
                string(index),
                crate::rest::exception_fields(e, false)
            )
        })
        .collect()
}

/// A response's `_shards.failures`: the shard failures grouped
/// (group_shard_failures defaults to true)
fn shard_failures_json(node: &str, failures: Vec<(u32, String, EsException)>) -> String {
    shard_failures_on_json(on_node(node, failures))
}

pub(crate) fn shard_failures_on_json(failures: Vec<ShardFailureOn>) -> String {
    shard_failure_objects(&group_shard_failures(failures)).join(",")
}

fn all_shards_failed(phase: &str, node: &str, failures: Vec<(u32, String, EsException)>) -> EsException {
    phase_failure(phase, "all shards failed", node, failures)
}

/// AbstractSearchAsyncAction.executeNextPhase without partial results:
/// onPhaseFailure(phase, "Partial shards failure", null), so no cause
/// renders (the guessed one stays out of its XContent)
fn partial_shards_failure(phase: &str, node: &str, failures: Vec<(u32, String, EsException)>) -> EsException {
    partial_shards_failure_on(phase, on_node(node, failures))
}

pub(crate) fn partial_shards_failure_on(phase: &str, failures: Vec<ShardFailureOn>) -> EsException {
    let mut out = phase_failure_on(phase, "Partial shards failure", failures);
    out.caused_by = None;
    out
}

/// AbstractSearchAsyncAction.onPhaseFailure: a SearchPhaseExecutionException
/// of the phase with the shard failures (grouped), its status theirs
fn phase_failure(phase: &str, reason: &str, node: &str, failures: Vec<(u32, String, EsException)>) -> EsException {
    phase_failure_on(phase, reason, on_node(node, failures))
}

pub(crate) fn phase_failure_on(phase: &str, reason: &str, failures: Vec<ShardFailureOn>) -> EsException {
    let mut status = None;
    for (_, _, _, e) in &failures {
        if (502..=504).contains(&e.status) {
            status = Some(e.status);
            break;
        } else if e.status >= 500 {
            status = Some(e.status);
        }
    }
    let status = status.unwrap_or_else(|| failures.first().map_or(503, |(_, _, _, e)| e.status));
    let grouped = group_shard_failures(failures);
    let shards = shard_failure_objects(&grouped);
    let mut out = EsException::new("search_phase_execution_exception", reason, status);
    // AbstractSearchAsyncAction: the phase fails with the first failure's
    // root cause (guessRootCauses), which renders as the cause unless it
    // is that failure itself, as failed_shards renders it already; a
    // plain Java exception's is an ElasticsearchException named after it
    // and caused by it
    if let Some((_, _, _, first)) = grouped.first() {
        let root = first.root_cause();
        if !first.is_elasticsearch {
            let mut wrapper = EsException::new(&first.error_type, first.reason.clone(), first.status);
            wrapper.null_reason = first.null_reason;
            wrapper.caused_by = Some(Box::new(first.clone()));
            out.caused_by = Some(Box::new(wrapper));
        } else if !std::ptr::eq(root, first) {
            out.caused_by = Some(Box::new(root.clone()));
        }
    }
    out.own_xcontent = Some(format!(r#""phase":{},"grouped":true,"failed_shards":[{}]"#, string(phase), shards.join(",")));
    out.root_causes = grouped.into_iter().map(|(_, _, _, e)| e).collect();
    out
}

/// The hits as a script sort's scorer sees them when the collector does
/// not score (no _score sort, no track_scores): Lucene's weights built
/// for COMPLETE_NO_SCORES, whose term scorers score 0 and whose constant
/// score weights keep their constant (a zero similarity)
fn unscored_for_sort(reader: &mut IndexReader, query: &Query, sort: &ShardSort, all: Vec<Hit>) -> Result<Vec<Hit>, EsException> {
    if !sort.scripts_read_unscored() {
        return Ok(all);
    }
    let zero = core_codec_lucene::search::Similarity { boost: 0.0 };
    let unscored: HashMap<i32, f32> =
        search_with(reader, query, usize::MAX, zero).map_err(search_failure(query))?.into_iter().map(|h| (h.doc, h.score)).collect();
    Ok(all.into_iter().map(|h| Hit { score: unscored.get(&h.doc).copied().unwrap_or(0.0), ..h }).collect())
}

/// A failure of this node's own making (a feature it does not serve
/// yet), which would not fail the shard on Elasticsearch: never reported
/// as a shard failure of partial results.
fn own_gap(e: &EsException) -> bool {
    let mut at = Some(e);
    while let Some(x) = at {
        if matches!(x.error_type.as_str(), "feature_not_supported" | "unsupported_query_exception") {
            return true;
        }
        at = x.caused_by.as_deref();
    }
    false
}

fn shard_exception_of(e: EsException, target: &Target) -> EsException {
    if e.error_type == "query_shard_exception" && !e.metadata.iter().any(|(k, _)| k == "index") {
        e.with_index(&target.name, &target.uuid())
    } else {
        e
    }
}

/// A request's slice provenance and description, for SliceIndexing's
/// routing checks.
#[derive(Clone, Copy)]
pub(crate) struct SliceCheck {
    pub(crate) from_slice: bool,
    pub(crate) request: &'static str,
}

/// A concrete index a search reaches.
struct Target<'n> {
    name: String,
    source: Resolved<'n>,
    /// the aliases whose filters apply; None: searched unfiltered
    filtering: Option<Vec<String>>,
    /// the routing values that pick its shards; None: all of them
    routing: Option<BTreeSet<String>>,
    /// the node's client, for the queries built against the index
    client: crate::node_client::NodeClient,
    /// SearchRequest.forceSyntheticSource
    force_synthetic: bool,
}

impl Target<'_> {
    /// IndexSettings.MAX_TERMS_COUNT_SETTING of the index's metadata.
    fn max_terms_count(&self) -> usize {
        match &self.source {
            Resolved::Managed(svc) => search_limit(&|k: &str| svc.setting_text(k), INDEX_MAX_TERMS_COUNT) as usize,
            Resolved::Static(_) => search_limit(&|_: &str| None, INDEX_MAX_TERMS_COUNT) as usize,
        }
    }

    fn number_of_shards(&self) -> u32 {
        match &self.source {
            Resolved::Managed(svc) => svc.number_of_shards(),
            Resolved::Static(e) => e.number_of_shards,
        }
    }

    fn index_routing(&self) -> Result<IndexRouting, EsException> {
        match &self.source {
            // IndexRouting.collectSearchShards: a time_series index's
            // ExtractFromSource takes no routing values
            Resolved::Managed(svc) => svc.check_search_routing().map(|_| svc.routing()),
            Resolved::Static(e) => match e.routing.clone() {
                Ok(r) if r.is_extract_from_source() => {
                    Err(es_index::time_series::routing_error(&self.name, r.mode_name(), "searching with a specified routing"))
                }
                Ok(r) => Ok(r),
                Err(reason) => Err(EsException::not_supported(format!("search routing on index [{}]: {reason}", self.name))),
            },
        }
    }

    /// OperationRouting.computeTargetedShards for this index: the shards
    /// its routing values pick, else all of them.
    fn shards(&self) -> Result<Vec<u32>, EsException> {
        match &self.routing {
            None => Ok((0..self.number_of_shards()).collect()),
            Some(values) => {
                let routing = self.index_routing()?;
                let ids: BTreeSet<u32> = values.iter().flat_map(|v| routing.search_shards(v)).collect();
                Ok(ids.into_iter().collect())
            }
        }
    }

    /// The shard has an active copy (a managed index's primary may be
    /// unassigned).
    fn shard_available(&self, shard: u32) -> bool {
        match &self.source {
            Resolved::Managed(svc) => svc.primary_active(shard),
            Resolved::Static(_) => true,
        }
    }

    /// The index carries a write block (hasReadOnlyIndices:
    /// ClusterBlocks.indexBlockedException(WRITE)).
    fn write_blocked(&self) -> bool {
        self.source.blocks().iter().any(|b| b.contains(BlockLevel::Write))
    }

    /// A searcher over one shard: the last refresh of a managed shard, the
    /// latest commit of a read-only one.
    fn open_reader(&self, shard: u32) -> Result<IndexReader, EsException> {
        match &self.source {
            Resolved::Managed(svc) => {
                let mut guard = svc.shard(shard)?;
                guard.ensure_search_active().map_err(|e| EsException::from_engine(e, svc.name(), svc.uuid(), shard))?;
                guard.engine.open_reader(es_index::engine::Scope::External).map_err(internal)
            }
            Resolved::Static(e) => {
                let dir = &e.dirs[shard as usize];
                if !dir.is_dir() {
                    // Elasticsearch reports an unassigned shard as a shard failure
                    return Err(EsException::not_supported(format!(
                        "shard [{}][{shard}] is not on this node; a search with unavailable shards is not supported yet",
                        self.name
                    )));
                }
                es_codec::register_formats();
                let mut reader = IndexReader::open(dir, Some("__soft_deletes")).map_err(internal)?;
                reader.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
                reader.set_knn_resolver(es_codec::flat_vectors::knn_resolver);
                reader.similarity = match &e.similarity {
                    Ok(s) => s.clone(),
                    Err(why) => {
                        return Err(EsException::not_supported(format!(
                            "searching read-only index [{}] is not supported yet: the similarity of its fields is not known ({why})",
                            self.name
                        )))
                    }
                };
                // the ReadOnlyEngine's leaf sorter (a time-based index's);
                // where it is not known, only a reader its sort would leave
                // in segment order is served
                let sort = es_index::merge_policy::timeseries_leaf_key;
                match &e.time_based {
                    Ok(true) => reader.sort_leaves(sort).map_err(internal)?,
                    Ok(false) => {}
                    Err(why) => {
                        let keys = reader.leaves.iter().map(|l| sort(&l.seg)).collect::<Result<Vec<_>, _>>().map_err(internal)?;
                        if keys.windows(2).any(|w| w[0] > w[1]) {
                            return Err(EsException::not_supported(format!(
                                "searching read-only index [{}], whose segments a time-based index would order by @timestamp, \
                                 is not supported yet: whether it is time-based is not known ({why})",
                                self.name
                            )));
                        }
                    }
                }
                Ok(reader)
            }
        }
    }

    /// The statistics counters of one shard of a managed index (a
    /// read-only index keeps none).
    fn metrics(&self, shard: u32) -> Option<std::sync::Arc<ShardMetrics>> {
        match &self.source {
            Resolved::Managed(svc) => svc.shard_metrics(shard).ok(),
            Resolved::Static(_) => None,
        }
    }

    /// IndexSettings.isRequestCacheEnabled (a read-only index keeps no
    /// statistics, and so no cache).
    fn request_cache_enabled(&self) -> bool {
        match &self.source {
            Resolved::Managed(svc) => es_index::settings::requests_cache_enabled(&|k: &str| svc.setting_text(k)),
            Resolved::Static(_) => false,
        }
    }

    /// The mapping of a managed index (a read-only index has none).
    fn mapping(&self) -> Option<std::sync::Arc<es_data::mapping::Mapping>> {
        match &self.source {
            Resolved::Managed(svc) => Some(svc.mapping()),
            Resolved::Static(_) => None,
        }
    }

    /// index.dense_vector.hnsw_enable_early_termination's default: on for
    /// indices created by IndexVersions.DEFAULT_HNSW_EARLY_TERMINATION or
    /// later (a read-only index has no mapping to search vectors with).
    fn hnsw_early_termination(&self) -> bool {
        match &self.source {
            Resolved::Managed(svc) => svc
                .setting_text("index.version.created")
                .and_then(|v| v.parse::<i32>().ok())
                .is_none_or(|v| v >= crate::knn::DEFAULT_HNSW_EARLY_TERMINATION),
            Resolved::Static(_) => false,
        }
    }

    /// The index's UUID (`_na_` for a read-only index served from a
    /// directory).
    fn uuid(&self) -> String {
        match &self.source {
            Resolved::Managed(svc) => svc.uuid().to_string(),
            Resolved::Static(_) => "_na_".to_string(),
        }
    }

    /// How the fetch phase reads this index's hits (FetchPhase:
    /// maybeExcludeVectorFields, then newSourceLoader; FetchSourcePhase and
    /// FetchFieldsPhase's processors). A read-only index has no mapping to
    /// put vectors back with or to fetch fields through.
    fn fetch_plan(
        &self,
        fetch: Option<&FetchSourceContext>,
        fields: Option<&[FieldAndFormat]>,
        stored_fields: Option<&StoredFieldsContext>,
        docvalue_fields: Option<&[FieldAndFormat]>,
        script_fields: bool,
        kinds: &Kinds,
        lookups: bool,
    ) -> Result<FetchPlan, EsException> {
        // FetchContext.buildFetchSourceContext: stored fields or script
        // fields asked for leave the source out unless `_source` is given
        // or is one of the stored fields
        let skip = FetchSourceContext::of(false, Vec::new(), Vec::new());
        let forced;
        let fetch = match crate::fetch_doc_fields::source_request(fetch, stored_fields) {
            SourceRequest::AsGiven if script_fields && fetch.is_none() => Some(&skip),
            SourceRequest::AsGiven => fetch,
            SourceRequest::Skip => Some(&skip),
            SourceRequest::Forced(None) => None,
            SourceRequest::Forced(Some(f)) => {
                forced = FetchSourceContext { fetch: true, ..f.clone() };
                Some(&forced)
            }
        };
        let no_metadata = stored_fields.is_some_and(|s| !s.fetch_fields);
        let svc = match &self.source {
            Resolved::Managed(svc) => svc,
            Resolved::Static(e) => {
                let names = stored_fields.and_then(|s| s.field_names.as_ref()).is_some_and(|n| !n.is_empty());
                if names || docvalue_fields.is_some_and(|f| !f.is_empty()) {
                    return Err(EsException::not_supported(format!(
                        "the [stored_fields] and [docvalue_fields] options on read-only index [{}] are not supported yet",
                        self.name
                    )));
                }
                if fields.is_some_and(|f| !f.is_empty()) {
                    return Err(EsException::not_supported(format!(
                        "the [fields] option on read-only index [{}] is not supported yet",
                        self.name
                    )));
                }
                let source_phase = SourcePhase::new(fetch);
                if e.dense_vectors && !matches!(source_phase, SourcePhase::Skip) {
                    return Err(EsException::not_supported(format!(
                        "fetching the _source of read-only index [{}], whose mapping has dense_vector fields, is not supported yet",
                        self.name
                    )));
                }
                if e.synthetic_source && !matches!(source_phase, SourcePhase::Skip) {
                    return Err(EsException::not_supported(format!(
                        "fetching the synthetic _source of read-only index [{}] is not supported yet",
                        self.name
                    )));
                }
                return Ok(FetchPlan {
                    loader: VectorSource::none(),
                    source_phase,
                    source_enabled: true,
                    source_refused: false,
                    fields: None,
                    runtime: Vec::new(),
                    synthetic: None,
                    doc_fields: None,
                    script_fields: Vec::new(),
                    no_metadata,
                    synthetic_id: false,
                    slice_enabled: false,
                    slice_in_fields: false,
                    version: false,
                    seq_no: false,
                    seq_no_disabled: false,
                    nested_paths: Vec::new(),
                    subphase_source: false,
                });
            }
        };
        let mapping = svc.mapping();
        let slice_in_fields = mapping.slice_enabled && fields.is_some_and(|f| f.iter().any(|f| f.field == es_data::slice::FIELD_NAME));
        let patterns: Option<Vec<String>> = fields.map(|f| f.iter().map(|f| f.field.clone()).collect());
        let size_named = fields.and_then(|f| f.iter().find(|f| f.field == es_data::mapping::size::NAME));
        // a source the synthetic loader rebuilds (MappingLookup.newSourceLoader
        // or a forced one: SearchExecutionContext.newSourceLoader) under the
        // filter of the vector fields left out
        let synthesized = mapping.source.mode == es_data::mapping::SourceMode::Synthetic
            || (self.force_synthetic && !mapping.source.mode.rebuilt());
        let (loader, late, synthetic_excludes) =
            VectorSource::for_fetch(&mapping, fetch, patterns.as_deref(), synthesized);
        // the vector fields the fields option reads are excluded from the
        // rendered _source, before the request's own excludes
        let adjusted = (!late.is_empty()).then(|| match fetch {
            None => FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, Vec::new(), late) },
            Some(f) => FetchSourceContext { excludes: late.into_iter().chain(f.excludes.iter().cloned()).collect(), ..f.clone() },
        });
        let source_phase = SourcePhase::new(adjusted.as_ref().or(fetch));
        let fields = match fields {
            Some(f) if !f.is_empty() => Some(FieldFetcher::create(&mapping, &self.name, f, &kinds.runtime, &kinds.lookup, lookups)?),
            _ => None,
        };
        // the runtime fields the fields option reads, their scripts
        // compiled for the shard
        let runtime = compile_fetched_runtime(&fields.as_ref().map(FieldFetcher::runtime_fields).unwrap_or_default(), kinds, &mapping)?;
        // a COLUMNAR_STORED source is read by the synthetic loader too
        // (MappingLookup.newSourceLoader), and so is any source a request
        // forces synthetic (SearchExecutionContext.newSourceLoader)
        // (a forced one loads every mapped field: its loader is the
        // mapping's syntheticFieldLoader(null), the vector filter reaching
        // only the ignored source)
        let synthetic = match mapping.source.mode.rebuilt() || self.force_synthetic {
            true => {
                let all = SyntheticSource::new(&mapping).map_err(EsException::not_supported)?;
                Some(if self.force_synthetic { all } else { all.without(&synthetic_excludes) })
            }
            false => None,
        };
        let mut doc_fields =
            DocFieldsPlan::create(&mapping, &self.name, stored_fields, docvalue_fields.unwrap_or_default(), kinds)?;
        // FetchFieldsPhase: a stored metadata field named in the fields
        // option goes to the metadata fetcher: mapper-size's _size (its
        // DocValueFetcher)
        if let (Some(f), true) = (size_named, mapping.is_metadata_mapper(es_data::mapping::size::NAME)) {
            if f.format.is_some() {
                return Err(EsException::not_supported(format!(
                    "the [format] option of [fields] on the field [{}] is not supported yet",
                    f.field
                )));
            }
            doc_fields.get_or_insert_with(DocFieldsPlan::empty).size = true;
        }
        let synthetic_id = mapping.time_series.as_ref().is_some_and(|t| t.synthetic_id);
        // FetchSourcePhase.process on an index whose mapping disables the
        // source: no source, and a filter asked for fails the hit
        let source_enabled = mapping.source_enabled();
        let source_refused = !source_enabled && fetch.is_some_and(|f| f.fetch && f.has_filter());
        Ok(FetchPlan {
            loader,
            source_phase,
            source_enabled,
            source_refused,
            fields,
            runtime,
            synthetic,
            doc_fields,
            script_fields: Vec::new(),
            no_metadata,
            synthetic_id,
            slice_enabled: mapping.slice_enabled,
            slice_in_fields,
            version: false,
            seq_no: false,
            seq_no_disabled: mapping.seq_no_disabled,
            nested_paths: mapping.nested_paths(),
            subphase_source: false,
        })
    }

    /// An index setting among the search limits (its default for an index
    /// served from a directory).
    fn setting_limit(&self, key: &str) -> i64 {
        match &self.source {
            Resolved::Managed(svc) => search_limit(&|k: &str| svc.setting_text(k), key),
            Resolved::Static(_) => search_limit(&|_: &str| None, key),
        }
    }

    /// InnerHitContextBuilder.build / setupInnerHitsContext for one
    /// definition (and its children) on this index: the window checked,
    /// its fetch options parsed and planned.
    fn inner_hit_plan(
        &self,
        def: &crate::inner_hits::InnerHitDef,
        max_window: i64,
        kinds: &Kinds,
        next_id: &mut usize,
    ) -> Result<InnerHitPlan, EsException> {
        crate::inner_hits::check_window(def, max_window)?;
        let o = &def.options;
        let refuse = |option: &str| {
            Err(EsException::not_supported(format!("the [{option}] option of inner hits is not supported yet")))
        };
        if o.explain {
            return refuse("explain");
        }
        // NestedInnerHitSubContext.seqNoAndPrimaryTerm (a join's hits are
        // whole documents, with their own)
        if o.seq_no_primary_term && def.join.is_none() {
            return Err(EsException::new(
                "unsupported_operation_exception",
                "nested documents are not assigned sequence numbers",
                500,
            ));
        }
        let node = |v: &Value| -> Result<JNode, EsException> {
            let bytes = serde_json::to_vec(v).map_err(internal)?;
            body_node(&bytes).map_err(dsl_exception)
        };
        let source = match &o.source {
            Some(v) => Some(FetchSourceContext::from_xcontent(&node(v)?)?),
            None => None,
        };
        let fields = match &o.fields {
            Some(v) => Some(crate::fetch_fields::parse_field_list("fields", &node(v)?)?),
            None => None,
        };
        let stored_fields = match &o.stored_fields {
            Some(v) => Some(StoredFieldsContext::from_xcontent(&node(v)?)?),
            None => None,
        };
        let docvalue_fields = match &o.docvalue_fields {
            Some(v) => Some(crate::fetch_fields::parse_field_list("docvalue_fields", &node(v)?)?),
            None => None,
        };
        // FetchDocValuesContext: the doc-value fields resolved and counted
        if let (Some(fields), Some(mapping)) = (&docvalue_fields, self.mapping()) {
            let count = crate::fetch_doc_fields::resolve_doc_values(&mapping, &kinds.runtime, fields).len();
            crate::fetch_doc_fields::check_doc_value_limit(count, kinds.limits.max_docvalue_fields)?;
        }
        let fetch =
            self.fetch_plan(source.as_ref(), fields.as_deref(), stored_fields.as_ref(), docvalue_fields.as_deref(), false, kinds, false)?;
        // FetchVersionPhase on the nested docs (their own _version doc
        // values); SeqNoPrimaryTermPhase on a join's documents
        let fetch = FetchPlan {
            version: o.version,
            seq_no: o.seq_no_primary_term && def.join.is_some(),
            subphase_source: def_highlights(def),
            ..fetch
        };
        // HighlightBuilder.build over the index, highlighting with the
        // inner hits' query
        let highlight = match &o.highlight {
            Some(v) => {
                let request = crate::highlight::parse(&node(v)?)?;
                let ctx = crate::highlight::build(&request, &dsl::FieldTypes::Mapping(kinds), &kinds.limits)?;
                let Some(mapping) = self.mapping() else {
                    return Err(EsException::not_supported("highlighting an index given by its directory is not supported yet"));
                };
                if holds_knn(&def.query) {
                    return Err(EsException::not_supported(
                        "highlighting the inner hits of a nested query that holds a knn query is not supported yet",
                    ));
                }
                Some((crate::highlight::plan(&ctx, &mapping, &self.name, kinds)?, crate::highlight::HighlightQuery::Query(def.query.clone())))
            }
            None => None,
        };
        let id = *next_id;
        *next_id += 1;
        let mut children = Vec::with_capacity(def.children.len());
        for c in &def.children {
            children.push(self.inner_hit_plan(c, max_window, kinds, next_id)?);
        }
        Ok(InnerHitPlan {
            name: def.name.clone(),
            path: def.path.clone(),
            query: def.query.clone(),
            from: def.options.from as usize,
            size: def.options.size as usize,
            fetch,
            highlight,
            children,
            id,
            join: def.join.clone(),
        })
    }

    /// The field types the queries and aggregations over this index see.

    fn kinds(&self) -> Result<Kinds, EsException> {
        match &self.source {
            Resolved::Managed(svc) => {
                let analysis = svc.mapping().analysis.clone();
                let mut kinds: Kinds =
                    svc.mapping_source().as_ref().map(|m| dsl::kinds_from_mapping_with(m, &analysis)).unwrap_or_default();
                dsl::index_flags_from(&mut kinds, &svc.mapping());
                // the mapping's runtime fields over its mapped ones
                crate::runtime_fields::install(&mut kinds, &svc.mapping().runtime)?;
                kinds.index_name = self.name.clone();
                kinds.index_uuid = svc.uuid().to_string();
                kinds.index_mode = can_match::index_mode_name(svc.setting_text("index.mode"));
                kinds.primary_sort = svc.primary_sort_field();
                kinds.client = self.client.clone();
                let get = |k: &str| svc.setting_text(k);
                kinds.limits = dsl::QueryLimits {
                    max_result_window: search_limit(&get, INDEX_MAX_RESULT_WINDOW) as usize,
                    max_terms_count: search_limit(&get, INDEX_MAX_TERMS_COUNT) as usize,
                    max_docvalue_fields: search_limit(&get, "index.max_docvalue_fields_search") as usize,
                    max_regex_length: search_limit(&get, "index.max_regex_length") as usize,
                    query_string_lenient: es_index::settings::query_string_lenient(&get),
                    highlight_max_analyzed_offset: search_limit(&get, es_index::settings::INDEX_HIGHLIGHT_MAX_ANALYZED_OFFSET)
                        as i32,
                    highlight_max_fragments: search_limit(&get, es_index::settings::INDEX_HIGHLIGHT_MAX_NUMBER_OF_FRAGMENTS) as i32,
                    highlight_weight_matches: es_index::settings::highlight_weight_matches(&get),
                    max_slices_per_scroll: search_limit(&get, crate::slice::INDEX_MAX_SLICES_PER_SCROLL) as usize,
                    max_rescore_window: search_limit(&get, es_index::settings::INDEX_MAX_RESCORE_WINDOW) as usize,
                    version_created: get("index.version.created")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT),
                    allow_expensive_queries: self
                        .client
                        .node()
                        .and_then(|n| n.indices.as_ref().map(|i| i.cluster_settings().allow_expensive_queries()))
                        .unwrap_or(true),
                    rewrite_to_filter_by_filter: self
                        .client
                        .node()
                        .and_then(|n| n.indices.as_ref().map(|i| i.cluster_settings().rewrite_to_filter_by_filter()))
                        .unwrap_or(true),
                    allow_unmapped_fields: es_index::settings::allow_unmapped_fields(&get),
                };
                Ok(kinds)
            }
            Resolved::Static(e) => match &e.kinds {
                Some(k) => Ok(k.clone()),
                // an index given as name=dir: the field infos of its shard,
                // which do not say where nested documents sit
                None => {
                    let reader = self.open_reader(0)?;
                    if reader.leaves.iter().any(|l| l.seg.fields.iter().any(|f| f.name == "_nested_path")) {
                        return Err(EsException::not_supported(format!(
                            "searching index [{}], served from a directory without a mapping, which holds nested documents is not supported yet",
                            self.name
                        )));
                    }
                    Ok(dsl::infer_kinds(&reader))
                }
            },
        }
    }
}

impl Target<'_> {
    /// SearchService.canMatch for one shard of this index: the rewrite
    /// against the mapping, which can rule the shard out untouched; then
    /// against a searcher of it (acquiring one marks the shard accessed),
    /// unless a refresh is pending. A failure along the way answers that
    /// the shard can match.
    /// FieldSortBuilder.getMinMaxOrNull on one of the target's shards
    fn min_and_max(&self, shard: u32, sort: &ShardSort) -> Option<(SortValue, SortValue)> {
        let Resolved::Managed(svc) = &self.source else { return None };
        let guard = svc.shard(shard).ok()?;
        let mut reader = guard.engine.open_reader(es_index::engine::Scope::External).ok()?;
        drop(guard);
        sort.min_and_max(&mut reader)
    }

    fn can_match(&self, shard: u32, project: Option<&Project>, query: &SourceQuery) -> Result<bool, EsException> {
        let Resolved::Managed(svc) = &self.source else {
            return Err(EsException::not_supported(format!(
                "pre-filtering the shards of read-only index [{}] (can_match) is not supported yet",
                self.name
            )));
        };
        let alias_filters = match (project, &self.filtering) {
            (Some(project), Some(aliases)) => crate::aliases::alias_filter_sources(project, &self.name, aliases)?,
            _ => None,
        };
        let kinds = self.kinds()?;
        let types = dsl::FieldTypes::Mapping(&kinds);
        let mapping = svc.mapping();
        let constants = project.map(|project| Constants {
            index: &self.name,
            mode: can_match::index_mode_name(svc.setting_text("index.mode")),
            project,
        });
        let index = IndexContext { types: &types, mapping: &mapping, has_mappings: svc.mapping_source().is_some(), constants };
        match can_match::query_still_matches(query, alias_filters.as_deref(), &Context::IndexMetadata(&index)) {
            Ok(false) => return Ok(false),
            Ok(true) => {}
            Err(_) => return Ok(true),
        }
        let Ok(mut guard) = svc.shard(shard) else {
            return Ok(true);
        };
        let refresh_pending = guard.has_refresh_pending();
        guard.mark_searcher_accessed();
        let Ok(reader) = guard.engine.open_reader(es_index::engine::Scope::External) else {
            return Ok(true);
        };
        drop(guard);
        let matches = can_match::query_still_matches(query, alias_filters.as_deref(), &Context::Search(&index, &reader));
        Ok(matches.unwrap_or(true) || refresh_pending)
    }
}

/// What one index runs: its query, the filter of the aliases it was
/// reached through, its knn searches, the field types it was built
/// against, and the window (the same for every index).
struct Translated {
    main: MainPlan,
    alias_filter: Option<Query>,
    /// SearchExecutionContext.sliceFilter: the documents of the slices the
    /// request names (None: not restricted to named slices)
    slice_filter: Option<Query>,
    /// the alias filters as the request cache keys them (ShardSearchRequest's
    /// AliasFilter)
    alias_key: String,
    /// each knn section entry: its plan, k and boost
    knn: Vec<(KnnPlan, i32, f32)>,
    kinds: Kinds,
    size: usize,
    from: usize,
    /// the request's sort on this index (None: by relevance)
    sort: Option<ShardSort>,
    /// the search_after values in the sort's types
    search_after: Option<Vec<SortValue>>,
    track_scores: bool,
    /// the explain option: each hit explained (ExplainPhase)
    explain: bool,
    /// the profile option: the shard's phases profiled (Profilers)
    profile: bool,
    /// the version and seq_no_primary_term options
    version: bool,
    seq_no: bool,
    /// the named queries (`_name`), in the order they were built
    named: Vec<(String, Named)>,
    /// min_score and terminate_after
    limits: Limits,
    /// the search's timeout (SearchSourceBuilder.timeout; the URL's
    /// replaces the body's)
    timeout: Option<es_index::settings::TimeMillis>,
    /// the post_filter (SearchContext.parsedPostFilter)
    post_filter: Option<Query>,
    /// SearchHighlightContext (the highlight section built on the index)
    highlight: Option<crate::highlight::HighlightContext>,
    /// ScriptFieldsContext: the script fields compiled for the index
    script_fields: Vec<ScriptFieldPlan>,
    /// SuggestBuilder.build against the index's mapping
    suggest: Option<crate::suggest::ShardSuggest>,
    /// the request only suggests (SearchContext.hasOnlySuggest)
    suggest_only: bool,
    /// the inner hits of the query's nested queries (InnerHitsContext)
    inner_hits: Vec<InnerHitPlan>,
    /// NestedLookup.getNestedParent of each nested path of the mapping
    nested_parents: HashMap<String, Option<String>>,
    /// the knn queries as the inner hits rewrite them (exact), with their
    /// boost, by the number their Query::Rewrite carries (the query's,
    /// then the knn section's); built with inner hits only
    knn_exact: Vec<(KnnPlan, f32)>,
    /// the number of knn queries in the query (the section's entries
    /// number on from it)
    knn_in_query: usize,
    /// the slice, what it hashes, and whether it may give whole shards to
    /// a slice (SliceBuilder.optimizeByShard)
    slice: Option<(crate::slice::SliceSpec, crate::slice::Hashing, bool)>,
    /// CollapseBuilder.build on the index (CollapseContext)
    collapse: Option<crate::collapse::CollapsePlan>,
    /// the queries of the filter and filters aggregations
    /// (aggs::filter_queries' order)
    agg_filters: Vec<Query>,
    /// the rescorers (RescoreContext), in the request's order
    rescore: Vec<crate::rescore::QueryRescorer>,
    /// ShardSearchRequest.indexBoost (1: none)
    index_boost: f32,
    /// a compound retriever's rank docs (RankDocsQueryBuilder)
    rank_docs: Option<Arc<crate::compound_retriever::RankDocsPlan>>,
}

/// One inner hits definition as an index runs it
/// (NestedInnerHitSubContext).
struct InnerHitPlan {
    name: String,
    path: String,
    query: Query,
    from: usize,
    size: usize,
    fetch: FetchPlan,
    /// HighlightPhase on the nested hits: the plan and the inner hits'
    /// query (InnerHitSubContext's parsed query)
    highlight: Option<(crate::highlight::HighlightPlan, crate::highlight::HighlightQuery)>,
    children: Vec<InnerHitPlan>,
    /// the plan's number within the index's definitions
    id: usize,
    /// a has_child or has_parent query's: its join
    join: Option<crate::inner_hits::JoinInnerHit>,
}

/// A named query: one built from the request's query (its knn queries
/// standing as Query::Rewrite(i)), or a knn section entry's.
enum Named {
    Query(Query),
    Section(usize),
}

/// The request's query as an index runs it.
enum MainPlan {
    /// no query given
    None,
    /// a query, with the plan and boost of each knn query inside it
    /// (Query::Rewrite(i) stands for the i-th)
    Query(Query, Vec<(KnnPlan, f32)>),
    /// a knn query as the whole query, with its boost
    Knn(KnnPlan, f32),
}

impl Translated {
    /// SearchContext.parsedQuery().query(), as the highlighters read it:
    /// match_all when no query is given; a knn search makes it one the
    /// weight matches mode does not serve.
    fn highlight_query(&self) -> crate::highlight::HighlightQuery {
        use crate::highlight::HighlightQuery;
        // a knn query's hits: a KnnScoreDocQuery, a leaf of no field
        let knn_leaf = || Query::DocScores(std::sync::Arc::new(Default::default()));
        let main = match &self.main {
            MainPlan::None => None,
            MainPlan::Query(q, _) => Some(q.clone()),
            MainPlan::Knn(..) => Some(knn_leaf()),
        };
        if !self.knn.is_empty() {
            // buildFilteredQuery: the query and each knn entry's hits as
            // should clauses, one alone as itself
            let mut should: Vec<Query> = main.into_iter().collect();
            should.extend(self.knn.iter().map(|_| knn_leaf()));
            let q = if should.len() == 1 {
                should.pop().expect("one")
            } else {
                Query::Bool { must: Vec::new(), should, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
            };
            return HighlightQuery::Knn(q);
        }
        match (&self.main, main) {
            (MainPlan::Query(_, knns), Some(q)) if knns.is_empty() => HighlightQuery::Query(q),
            (_, Some(q)) => HighlightQuery::Knn(q),
            (_, None) => HighlightQuery::Query(Query::MatchAll),
        }
    }

    /// SearchSourceBuilder.query() after rewriteShardSearchRequest, then
    /// DefaultSearchContext.buildFilteredQuery: the request's query and
    /// each knn entry's hits on this shard as `should` clauses (one alone
    /// as itself, none: match_all), filtered by the aliases; with the
    /// named queries as this shard runs them (MatchedQueriesPhase: the
    /// queries the builders registered, without the aliases' filter).
    /// `slot`: the shard's place among the request's shards and their
    /// number (ShardSearchRequest.shardRequestIndex, numberOfShards).
    fn shard_queries(
        &self,
        reader: &mut IndexReader,
        knn_hits: &[Vec<Vec<LeafHit>>],
        shard: usize,
        slot: (usize, usize),
    ) -> Result<(Query, Vec<(String, Query)>), EsException> {
        // the whole of what the shard runs: no alias or slice filter and, on
        // an index with nested objects, no non-nested filter (a knn query
        // might match nested documents) wraps it
        let top_level = self.alias_filter.is_none()
            && self.slice_filter.is_none()
            && self.rank_docs.is_none()
            && self.slice.is_none()
            && self.knn.is_empty()
            && self.kinds.nested.is_empty();
        let mut clauses: Vec<Query> = Vec::with_capacity(1 + self.knn.len());
        // the knn queries inside the query, each rewritten to its hits on
        // the shard (AbstractKnnVectorQuery.rewrite)
        let mut inner: Vec<Query> = Vec::new();
        match &self.main {
            MainPlan::None => {}
            MainPlan::Query(q, nested) => {
                // the query is a clause of what the shard runs only when
                // filtered (a conjunction) or beside knn hits (a
                // disjunction)
                let root = match (top_level, self.knn.is_empty()) {
                    (_, false) => KnnContext::Unknown,
                    (true, true) => KnnContext::TopLevel,
                    (false, true) => KnnContext::OneAtATime,
                };
                let mut contexts = vec![KnnContext::Unknown; nested.len()];
                knn_contexts(q, root, &mut contexts);
                for ((plan, boost), context) in nested.iter().zip(contexts) {
                    inner.push(crate::knn::shard_query(plan, reader, *boost, context)?);
                }
                clauses.push(substitute_knn(q, &inner));
            }
            MainPlan::Knn(plan, boost) => {
                let context = if top_level { KnnContext::TopLevel } else { KnnContext::OneAtATime };
                let context = if self.knn.is_empty() { context } else { KnnContext::Unknown };
                inner.push(crate::knn::shard_query(plan, reader, *boost, context)?);
                clauses.push(inner[0].clone());
            }
        }
        let section: Vec<Query> = self
            .knn
            .iter()
            .enumerate()
            .map(|(i, (_, _, boost))| crate::knn::doc_scores(reader, &knn_hits[i][shard], *boost))
            .collect();
        // SearchDfsQueryThenFetchAsyncAction: an entry on a vector inside
        // nested objects as a nested query of score mode max (its child
        // filtered by the path: mightMatchNonNestedDocs of a
        // KnnScoreDocQuery); its name stays on the knn query
        clauses.extend(section.iter().enumerate().map(|(i, q)| match crate::knn::nested_path(&self.knn[i].0) {
            Some(path) => Query::ToParentBlockJoin {
                child: Box::new(crate::nested_helper::filtered(q.clone(), crate::nested_helper::nested_type_filter(path))),
                parents: Box::new(crate::nested_helper::non_nested_filter()),
                score_mode: core_codec_lucene::search::ScoreMode::Max,
            },
            None => q.clone(),
        }));
        let combined = match clauses.len() {
            0 => Query::MatchAll,
            1 => clauses.pop().expect("one"),
            _ => Query::Bool { must: Vec::new(), should: clauses, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 },
        };
        // a compound retriever's final search: RankDocsQueryBuilder, its
        // topDocsQuery (the body's query) as a filter
        let combined = match &self.rank_docs {
            Some(plan) => plan.shard_query(reader, slot.0, combined)?,
            None => combined,
        };
        // DefaultSearchContext.preProcess: the index's boost (BoostQuery,
        // inside the alias and slice filters)
        let combined = Query::boosted(combined, self.index_boost);
        let combined_query = combined.clone();
        let types = dsl::FieldTypes::Mapping(&self.kinds);
        let named = self
            .named
            .iter()
            .map(|(name, which)| {
                let q = match which {
                    Named::Query(q) => substitute_knn(q, &inner),
                    Named::Section(i) => section[*i].clone(),
                };
                (name.clone(), q)
            })
            .collect();
        let slice = self.slice.as_ref().map(|(spec, hashing, by_shard)| spec.to_filter(hashing, *by_shard, slot.0, slot.1));
        let combined = build_deferred(combined, reader).map_err(search_failure(&combined_query))?;
        let filtered =
            crate::nested_helper::build_filtered_query_sliced(combined, self.alias_filter.clone(), slice, self.slice_filter.clone(), &types);
        Ok((filtered, named))
    }
}

impl Translated {
    /// The queries the shard's aggregations run: the filters' (their
    /// deferred parts built on the shard) and a global aggregation's,
    /// match_all filtered as the request's query is
    /// (DefaultSearchContext.buildFilteredQuery)
    fn agg_queries(&self, reader: &mut IndexReader, slot: (usize, usize)) -> Result<crate::aggs::AggQueries, EsException> {
        let filters = self
            .agg_filters
            .iter()
            .map(|q| build_deferred(q.clone(), reader).map_err(search_failure(q)))
            .collect::<Result<Vec<_>, _>>()?;
        let types = dsl::FieldTypes::Mapping(&self.kinds);
        let slice = self.slice.as_ref().map(|(spec, hashing, by_shard)| spec.to_filter(hashing, *by_shard, slot.0, slot.1));
        let global =
            crate::nested_helper::build_filtered_query_sliced(Query::MatchAll, self.alias_filter.clone(), slice, self.slice_filter.clone(), &types);
        Ok(crate::aggs::AggQueries { filters, global, shard_seed: 0, main: None, time_series: false, top: Default::default() })
    }
}

/// The query holds a knn query (Query::Rewrite(i)), where substitute_knn
/// would replace one.
fn holds_knn(q: &Query) -> bool {
    match q {
        Query::Rewrite(_) => true,
        Query::Bool { must, should, must_not, filter, .. } => must.iter().chain(should).chain(must_not).chain(filter).any(holds_knn),
        Query::ConstantScore(q) | Query::Boost { query: q, .. } => holds_knn(q),
        Query::DisMax { disjuncts, .. } => disjuncts.iter().any(holds_knn),
        Query::ToParentBlockJoin { child, .. } => holds_knn(child),
        _ => false,
    }
}

/// The numbers of the knn queries (Query::Rewrite(i)) a query holds.
fn knn_numbers(q: &Query, out: &mut Vec<usize>) {
    match q {
        Query::Rewrite(i) => out.push(*i),
        Query::Bool { must, should, must_not, filter, .. } => {
            must.iter().chain(should).chain(must_not).chain(filter).for_each(|c| knn_numbers(c, out))
        }
        Query::ConstantScore(q) | Query::Boost { query: q, .. } => knn_numbers(q, out),
        Query::DisMax { disjuncts, .. } => disjuncts.iter().for_each(|c| knn_numbers(c, out)),
        Query::ToParentBlockJoin { child, .. } => knn_numbers(child, out),
        _ => {}
    }
}

/// A query with its knn queries (Query::Rewrite(i)) replaced by what they
/// rewrite to on the shard.
/// How each knn query of `q` (Query::Rewrite) is scored, `q` sitting in
/// `context` (TopLevel: its BulkScorer runs the search). Filter and
/// must_not clauses and constant_score are not scored. Below a Scorer
/// (OneAtATime) every clause is scored document by document. A bool's
/// BulkScorer (BooleanScorerSupplier.bulkScorer): one must clause alone
/// is that clause (BooleanQuery.rewrite); must clauses beside should
/// clauses get none (DefaultBulkScorer over ReqOptSumScorer); one scoring
/// must clause beside filters is a ConjunctionScorer; several scoring
/// ones are BlockMaxConjunctionBulkScorer (UntilPruning); one must clause
/// beside must_not clauses alone is ReqExclBulkScorer over the clause's
/// own BulkScorer, cut at the excluded documents, and should clauses
/// alone are BooleanScorer or MaxScoreBulkScorer: both batch the clauses'
/// scores in ways not modelled (Unknown), as DisjunctionMaxBulkScorer
/// does for a dis_max without tie breaker.
fn knn_contexts(q: &Query, context: KnnContext, out: &mut [KnnContext]) {
    use KnnContext::*;
    let unscored = |clauses: &[Query], out: &mut [KnnContext]| clauses.iter().for_each(|c| knn_contexts(c, Unscored, out));
    match q {
        Query::Rewrite(i) => out[*i] = context,
        Query::Bool { must, should, must_not, filter, .. } => {
            unscored(filter, out);
            unscored(must_not, out);
            let scoring = match context {
                Unscored | OneAtATime | Unknown => context,
                UntilPruning => OneAtATime,
                TopLevel => {
                    if !must.is_empty() && !should.is_empty() {
                        OneAtATime
                    } else if must.len() == 1 && should.is_empty() && filter.is_empty() {
                        if must_not.is_empty() {
                            TopLevel
                        } else {
                            Unknown
                        }
                    } else if must.len() == 1 && should.is_empty() {
                        OneAtATime
                    } else if must.len() > 1 && should.is_empty() {
                        UntilPruning
                    } else {
                        Unknown
                    }
                }
            };
            for c in must.iter().chain(should) {
                knn_contexts(c, scoring, out);
            }
        }
        Query::ConstantScore(inner) => knn_contexts(inner, Unscored, out),
        Query::Boost { query, .. } => knn_contexts(query, context, out),
        Query::DisMax { disjuncts, tie_breaker } => {
            let c = match context {
                TopLevel if *tie_breaker == 0.0 => Unknown,
                TopLevel | UntilPruning => OneAtATime,
                other => other,
            };
            disjuncts.iter().for_each(|d| knn_contexts(d, c, out));
        }
        Query::ToParentBlockJoin { child, .. } => {
            let c = if context == Unscored { context } else { Unknown };
            knn_contexts(child, c, out);
        }
        // FunctionScoreQuery: without scores (and no min_score) the
        // subquery's own weight, else a FilterScorer over the subquery's
        // scorer; the filters are matched, not scored
        Query::FunctionScore { query, function } => {
            knn_contexts(query, if context == Unscored { context } else { OneAtATime }, out);
            function.0.queries().iter().for_each(|f| knn_contexts(f, Unscored, out));
        }
        _ => {}
    }
}

pub(crate) fn substitute_knn(q: &Query, inner: &[Query]) -> Query {
    let all = |clauses: &[Query]| clauses.iter().map(|c| substitute_knn(c, inner)).collect::<Vec<_>>();
    match q {
        Query::Rewrite(i) => inner[*i].clone(),
        Query::Bool { must, should, must_not, filter, minimum_should_match } => Query::Bool {
            must: all(must),
            should: all(should),
            must_not: all(must_not),
            filter: all(filter),
            minimum_should_match: *minimum_should_match,
        },
        Query::ConstantScore(q) => Query::ConstantScore(Box::new(substitute_knn(q, inner))),
        // BoostQuery.rewrite: a boost over a rewritten boost multiplies in
        Query::Boost { query, boost } => Query::boosted(substitute_knn(query, inner), *boost),
        Query::DisMax { disjuncts, tie_breaker } => Query::DisMax { disjuncts: all(disjuncts), tie_breaker: *tie_breaker },
        Query::ToParentBlockJoin { child, parents, score_mode } => Query::ToParentBlockJoin {
            child: Box::new(substitute_knn(child, inner)),
            parents: parents.clone(),
            score_mode: *score_mode,
        },
        Query::FunctionScore { query, function } => Query::FunctionScore {
            query: Box::new(substitute_knn(query, inner)),
            function: function.0.with_queries(all(&function.0.queries())),
        },
        other => other.clone(),
    }
}

/// The request as each shard runs it.
struct ShardRequest {
    q: Option<Value>,
    size: Option<i32>,
    from: Option<i32>,
    body: Vec<u8>,
    is_search: bool,
    /// the `sort` and `track_scores` URL parameters
    url_sort: Option<String>,
    url_track_scores: Option<bool>,
    /// the `explain` URL parameter
    url_explain: Option<bool>,
    /// the profile a search template's request sets over its source's
    url_profile: Option<bool>,
    /// the `version` and `seq_no_primary_term` URL parameters
    url_version: Option<bool>,
    url_seq_no: Option<bool>,
    /// the `terminate_after` URL parameter, and a count's `min_score`
    url_terminate_after: Option<i32>,
    url_min_score: Option<f32>,
    /// the `timeout` URL parameter
    url_timeout: Option<es_index::settings::TimeMillis>,
    /// docvalue_fields (FetchDocValuesContext is built with the query)
    docvalue_fields: Option<Vec<FieldAndFormat>>,
    /// the `stats` URL parameter's groups
    url_stats: Option<Vec<String>>,
    /// the request opens or continues a scroll
    scroll: bool,
    /// track_total_hits as the body or the URL set it
    track_total_hits_up_to: Option<i32>,
    /// the request_cache URL parameter
    request_cache: Option<bool>,
    /// the body names a point in time, and SearchRequest.validate's
    /// errors of a search over one
    pit: bool,
    pit_errors: Vec<String>,
    /// SearchRequest.getOrCreateAbsoluteStartMillis: the current time
    /// fixed when the request started, the nowInMillis of every shard's
    /// queries
    now_millis: i64,
    /// TransportSearchAction.resolveIndexBoosts: each concrete index's
    /// boost (the first indices_boost entry that resolves to it)
    index_boosts: HashMap<String, f32>,
    /// SearchSourceBuilder.skipInnerHits
    skip_inner_hits: bool,
    /// a compound retriever's rank docs, which the query is built around
    rank_docs: Option<Arc<crate::compound_retriever::RankDocsPlan>>,
    /// ShardSearchRequest.sliceRouting (SearchRequest.searchSlice)
    slice: Option<String>,
}

impl ShardRequest {
    /// The request of a search's (or count's) parameters, and the
    /// validation errors of its stored_fields and _source options.
    fn of(params: &SearchParams, index: Option<&str>, is_search: bool, is_scroll: bool) -> (ShardRequest, Vec<String>) {
        let stored_errors = crate::fetch_doc_fields::validation_errors(
            params.stored_fields.as_ref(),
            params.fetch_source.as_ref().map(|f| f.fetch),
            params.fetch_fields.is_some(),
        );
        let request = ShardRequest {
            now_millis: es_index::shard::now_millis(),
            q: params.q.clone(),
            size: params.size,
            from: params.from,
            body: params.body.clone(),
            is_search,
            url_sort: params.sort.clone(),
            url_track_scores: params.track_scores,
            url_explain: params.explain,
            url_profile: params.profile,
            url_version: params.version,
            url_seq_no: params.seq_no_primary_term,
            url_terminate_after: params.terminate_after,
            url_min_score: params.min_score,
            url_timeout: params.timeout,
            docvalue_fields: params.docvalue_fields.clone(),
            url_stats: params.stats.clone(),
            scroll: is_scroll,
            track_total_hits_up_to: params.track_total_hits_up_to,
            request_cache: params.request_cache,
            pit: false,
            pit_errors: Vec::new(),
            index_boosts: HashMap::new(),
            skip_inner_hits: params.skip_inner_hits,
            rank_docs: params.rank_docs.clone(),
            slice: es_data::slice::to_search_slice(params.routing.as_deref(), params.routing_from_slice),
        };
        let mut request = request;
        if is_search && body_names_pit(&params.body) {
            request.pit = true;
            request.pit_errors = crate::pit::validation_errors(
                is_scroll,
                index,
                params.indices_options,
                params.routing.as_deref().filter(|_| !params.routing_from_slice),
                params.preference.is_some(),
            );
        }
        (request, stored_errors)
    }

    fn body_keys(&self) -> &'static [&'static str] {
        if self.is_search {
            SEARCH_BODY_KEYS
        } else {
            COUNT_BODY_KEYS
        }
    }

    /// The query, size and from as the body and URL give them, the query
    /// built against `types`, and the knn section.
    fn parse(&self, types: &dsl::FieldTypes) -> Result<Parsed, EsException> {
        let (size, from) = if self.is_search { (self.size, self.from) } else { (None, None) };
        let url = UrlParams {
            sort: self.url_sort.as_deref(),
            track_scores: self.url_track_scores,
            explain: self.url_explain,
            profile: self.url_profile,
            version: self.url_version,
            seq_no: self.url_seq_no,
            terminate_after: self.url_terminate_after,
            min_score: self.url_min_score,
            timeout: self.url_timeout,
        };
        parse_request(self.q.clone(), size, from, url, &self.body, types, self.body_keys(), self.is_search, None)
    }

    /// The parse RestSearchAction runs (SearchSourceBuilder.parseXContent
    /// with the node's SearchUsageHolder): what the body used goes to
    /// `usage`.
    fn parse_tracking_usage(&self, types: &dsl::FieldTypes, usage: &mut SearchUsage) -> Result<Parsed, EsException> {
        let (size, from) = if self.is_search { (self.size, self.from) } else { (None, None) };
        let url = UrlParams {
            sort: self.url_sort.as_deref(),
            track_scores: self.url_track_scores,
            explain: self.url_explain,
            profile: self.url_profile,
            version: self.url_version,
            seq_no: self.url_seq_no,
            terminate_after: self.url_terminate_after,
            min_score: self.url_min_score,
            timeout: self.url_timeout,
        };
        parse_request(self.q.clone(), size, from, url, &self.body, types, self.body_keys(), self.is_search, Some(usage))
    }

    /// SearchRequest.validate, which runs before any shard: a retriever
    /// beside what it would set, `from` with search_after, then `extra`
    /// (the stored_fields checks); a body that does not parse fails in the
    /// REST layer first.
    fn validation_failure(&self, types: &dsl::FieldTypes, extra: &[String]) -> Option<EsException> {
        let errors = self.validation_errors(types, extra);
        (!errors.is_empty()).then(|| EsException::validation(&errors))
    }

    /// SearchRequest.validate's errors (none when the body does not parse:
    /// that failure is raised on its own).
    fn validation_errors(&self, types: &dsl::FieldTypes, extra: &[String]) -> Vec<String> {
        let Ok(parsed) = self.parse(types) else {
            return Vec::new();
        };
        let mut errors = Vec::new();
        if parsed.retriever {
            // RetrieverBuilder.validate, then the source's checks
            errors.extend(crate::retriever::validation_errors(&self.body, parsed.request_size, self.scroll));
            let mut specified = Vec::new();
            if parsed.has_query {
                specified.push("query");
            }
            if !parsed.knn.is_empty() {
                specified.push("knn");
            }
            if parsed.search_after.is_some() {
                specified.push("search_after");
            }
            if parsed.limits.terminate_after != crate::query_phase::DEFAULT_TERMINATE_AFTER {
                specified.push("terminate_after");
            }
            if parsed.sort_given {
                specified.push("sort");
            }
            if parsed.rescore.is_some() {
                specified.push("rescore");
            }
            if !specified.is_empty() {
                errors.push(format!("cannot specify [retriever] and [{}]", specified.join(", ")));
            }
        }
        if self.scroll {
            // SearchSourceBuilder.validate in a scroll context
            if self.track_total_hits_up_to.is_some_and(|t| t != TRACK_TOTAL_HITS_ACCURATE) {
                errors.push("disabling [track_total_hits] is not allowed in a scroll context".to_string());
            }
            if parsed.from > 0 {
                errors.push("using [from] is not allowed in a scroll context".to_string());
            }
            if parsed.request_size == Some(0) {
                errors.push("[size] cannot be [0] in a scroll context".to_string());
            }
            if parsed.rescore.as_ref().is_some_and(|r| !r.is_empty()) {
                errors.push("using [rescore] is not allowed in a scroll context".to_string());
            }
            if parsed.search_after.as_ref().is_some_and(|a| !a.is_empty()) {
                errors.push("[search_after] cannot be used in a scroll context".to_string());
            }
            if parsed.collapse.is_some() {
                errors.push("cannot use `collapse` in a scroll context".to_string());
            }
        }
        // a point in time search is never served here
        if parsed.slice.is_some() && !self.scroll && !self.pit {
            errors.push("[slice] can only be used with [scroll] or [point-in-time] requests".to_string());
        }
        if parsed.from > 0 && parsed.search_after.is_some() {
            errors.push("[from] parameter must be set to 0 when [search_after] is used".to_string());
        }
        errors.extend(extra.iter().cloned());
        // AggregatorFactories.Builder.validate (a body that does not parse
        // fails on its own)
        if self.is_search {
            if let Ok(Some(aggs)) = body_aggs(&self.body) {
                errors.extend(aggs.validation_errors());
            }
        }
        // SearchRequest.validate, after the source's
        if self.scroll && self.request_cache == Some(true) {
            errors.push("[request_cache] cannot be used in a scroll context".to_string());
        }
        errors.extend(self.pit_errors.iter().cloned());
        errors
    }

    /// What one index runs: the query and the knn searches built against
    /// its mapping, with the filter of the aliases it was reached through
    /// (also a filter of every knn search).
    fn translate(&self, project: Option<&Project>, target: &Target) -> Result<Translated, EsException> {
        let mut kinds = target.kinds()?;
        // SearchExecutionContext's runtime mappings: the request's
        if let Some(Value::Object(runtime)) = self.body_json().as_ref().and_then(|b| b.get("runtime_mappings")) {
            match &target.source {
                Resolved::Managed(svc) => crate::runtime_fields::apply_request(&mut kinds, &svc.mapping(), runtime)?,
                Resolved::Static(_) => {
                    return Err(EsException::not_supported(format!(
                        "[runtime_mappings] on read-only index [{}] is not supported yet",
                        target.name
                    )))
                }
            }
        }
        kinds.now_millis = Some(self.now_millis);
        let types = dsl::FieldTypes::Mapping(&kinds);
        let parsed = self.parse(&types).map_err(|e| shard_exception_of(e, target))?;
        refuse_runtime_uses(&kinds, &parsed, self.body_json().as_ref())?;
        let alias_filter = match (project, &target.filtering) {
            (Some(project), Some(aliases)) => crate::aliases::alias_filter(project, &target.name, aliases, &types)?,
            _ => None,
        };
        let mut alias_key = match (project, &target.filtering) {
            (Some(project), Some(aliases)) => {
                let sources = crate::aliases::alias_filter_sources(project, &target.name, aliases)?;
                serde_json::to_string(&sources).map_err(internal)?
            }
            _ => String::new(),
        };
        // DefaultSearchContext: the slices the request reads (one that
        // names none reads every slice), and SearchExecutionContext
        // .sliceFilter over them: RoutingFieldType's term(s) query, none on
        // an index without slices
        let slice_filter = match es_data::slice::restricted_slices(self.slice.as_deref()).map_err(EsException::illegal_argument)? {
            None => None,
            Some(names) => Some(match target.mapping().is_some_and(|m| m.slice_enabled) {
                true => {
                    let single = names.len() == 1;
                    dsl::routing_terms_query(names, single, &types).map_err(|e| shard_exception_of(crate::action::dsl_exception(e), target))?
                }
                false => Query::MatchNone,
            }),
        };
        // ShardSearchRequest.cacheKey: the slice routing is part of it
        if let Some(slice) = &self.slice {
            alias_key.push_str(&format!("|slice:{slice}"));
        }
        let (mapping, uuid) = (target.mapping(), target.uuid());
        let plan = |request: &KnnRequest, k: i32, num_candidates: i32| {
            let filter = alias_filter.as_ref();
            let early = target.hnsw_early_termination();
            let (m, name) = (mapping.as_deref(), &target.name);
            crate::knn::translate(request, k, num_candidates, m, &types, filter, name, &uuid, false, early, parsed.request_size)
        };
        let knn_query = |request: &KnnRequest| -> Result<(KnnPlan, f32), EsException> {
            let (k, num_candidates) = crate::knn::query_k(request, parsed.request_size);
            Ok((plan(request, k, num_candidates)?, request.boost))
        };
        let mut named: Vec<(String, Named)> = Vec::new();
        let main = match &parsed.main {
            // a bool of one knn clause, which Lucene rewrites to the clause
            MainQuery::Dsl(Query::Rewrite(0), nested, names, _) if parsed.has_query && nested.len() == 1 => {
                named.extend(names.iter().map(|(n, q)| (n.clone(), Named::Query(q.clone()))));
                let (plan, boost) = knn_query(&nested[0])?;
                MainPlan::Knn(plan, boost)
            }
            MainQuery::Dsl(q, nested, names, _) if parsed.has_query => {
                named.extend(names.iter().map(|(n, q)| (n.clone(), Named::Query(q.clone()))));
                MainPlan::Query(q.clone(), nested.iter().map(knn_query).collect::<Result<_, _>>()?)
            }
            MainQuery::Dsl(..) => MainPlan::None,
            MainQuery::Knn(request) => {
                if let Some(name) = &request.name {
                    named.push((name.clone(), Named::Query(Query::Rewrite(0))));
                }
                let (plan, boost) = knn_query(request)?;
                MainPlan::Knn(plan, boost)
            }
        };
        // the knn section's entries join the query as should clauses
        // (rewriteShardSearchRequest), so their names come after its
        let mut knn = Vec::with_capacity(parsed.knn.len());
        for (i, search) in parsed.knn.iter().enumerate() {
            knn.push((plan(&search.request, search.k, search.num_candidates)?, search.k, search.request.boost));
            if let Some(name) = &search.request.name {
                named.push((name.clone(), Named::Section(i)));
            }
        }
        // SearchService.parseSource: the sort, then the search_after values
        let sort = sort::build(&parsed.sort, mapping.as_deref(), &kinds, &target.name, &uuid, None)?.map(|s| s.track_scores(parsed.track_scores));
        // SearchAfterBuilder.buildFieldDoc: once the values match the sort
        // in number, a collapse sorts on its field alone
        if let (Some(values), Some(spec), Some(s)) = (&parsed.search_after, &parsed.collapse, &sort) {
            if let (Some(field), true) = (&spec.field, s.fields.len() == values.len()) {
                crate::collapse::check_search_after(s, field)?;
            }
        }
        let search_after = match &parsed.search_after {
            Some(values) => Some(ShardSort::after_values(sort.as_ref(), values)?),
            None => None,
        };
        // SearchService.parseSource: the aggregations' factories, the
        // filter aggregations' queries built as they are
        // (FilterAggregatorFactory: context.buildQuery; the named queries
        // of a filter are dropped, as the search's were copied before)
        let agg_filters = match body_aggs(&self.body) {
            Ok(Some(aggs)) => crate::aggs::filter_queries(&aggs.aggs, &types, &mut |v, scope| dsl::parse_alias_filter_scoped(v, &types, scope))
                .map_err(|e| shard_exception_of(dsl_exception(e), target))?,
            _ => Vec::new(),
        };
        // SuggestBuilder.build (after the sort and aggregations)
        let suggest = match &parsed.suggest {
            Some(section) => {
                Some(crate::suggest::build_on_shard(section, &types, mapping.clone()).map_err(|e| shard_exception_of(e, target))?)
            }
            None => None,
        };
        // FetchDocValuesContext: the doc-value fields resolved and counted
        if let (Some(fields), Some(mapping), true) = (&self.docvalue_fields, mapping.as_deref(), self.is_search) {
            let count = crate::fetch_doc_fields::resolve_doc_values(mapping, &kinds.runtime, fields).len();
            crate::fetch_doc_fields::check_doc_value_limit(count, kinds.limits.max_docvalue_fields)?;
        }
        // HighlightBuilder.build
        let highlight = match &parsed.highlight {
            Some(h) => Some(crate::highlight::build(h, &types, &kinds.limits).map_err(|e| shard_exception_of(e, target))?),
            None => None,
        };
        // SearchService.parseSource: the script fields within
        // index.max_script_fields (unless the size is 0), each compiled in
        // the field context
        let mut script_fields = Vec::new();
        if !parsed.script_fields.is_empty() && parsed.request_size != Some(0) && self.is_search {
            let max = target.setting_limit("index.max_script_fields");
            if parsed.script_fields.len() as i64 > max {
                return Err(EsException::illegal_argument(format!(
                    "Trying to retrieve too many script_fields. Must be less than or equal to: [{max}] but was [{}]. This limit \
                     can be set by changing the [index.max_script_fields] index level setting.",
                    parsed.script_fields.len()
                )));
            }
            for f in &parsed.script_fields {
                let compiled = crate::script_score::compile_for(
                    crate::script_score::ScriptContext::Field,
                    "script_fields",
                    &f.script,
                    &kinds,
                    |e| DslError { exception: Some(Box::new(e)), ..dsl::err("script_exception", "compile error") },
                )
                .map_err(dsl_exception)?;
                script_fields.push(ScriptFieldPlan { name: f.name.clone(), script: compiled, ignore_failure: f.ignore_failure });
            }
        }
        // the slice, rebuilt with or without its shard optimization: an
        // index created before SHARD_OBLIVIOUS_SLICING, or a search other
        // than a scroll, may give whole shards to a slice
        if let Some(slice) = &parsed.slice {
            slice.rebuilt()?;
        }
        // CollapseBuilder.build
        let collapse = match &parsed.collapse {
            Some(spec) if self.is_search => Some(crate::collapse::build(
                spec,
                mapping.as_deref(),
                &target.name,
                &uuid,
                kinds.limits.allow_unmapped_fields,
            )?),
            _ => None,
        };
        // DefaultSearchContext.preProcess (a count asks for no hits)
        let max_result_window = kinds.limits.max_result_window;
        let result_window = parsed.from + parsed.size;
        if self.is_search && !parsed.suggest_only && result_window > max_result_window && self.scroll {
            return Err(EsException::illegal_argument(format!(
                "Batch size is too large, size must be less than or equal to: [{max_result_window}] but was \
                 [{result_window}]. Scroll batch sizes cost as much memory as result windows so they are controlled by \
                 the [{INDEX_MAX_RESULT_WINDOW}] index level setting."
            )));
        }
        if self.is_search && !parsed.suggest_only && result_window > max_result_window {
            return Err(EsException::illegal_argument(format!(
                "Result window is too large, from + size must be less than or equal to: [{max_result_window}] but was \
                 [{result_window}]. See the scroll api for a more efficient way to request large data sets. This limit \
                 can be set by changing the [{INDEX_MAX_RESULT_WINDOW}] index level setting."
            )));
        }
        // the rescorers: by score alone, within index.max_rescore_window
        let rescore = parsed.rescore.clone().unwrap_or_default();
        if self.is_search && !parsed.suggest_only {
            let sorted = sort.as_ref().is_some_and(|s| !s.rescorable());
            crate::rescore::check(&rescore, sorted, kinds.limits.max_rescore_window)?;
        }
        if let (Some(slice), true) = (&parsed.slice, self.scroll) {
            slice.check_limit(kinds.limits.max_slices_per_scroll)?;
        }
        // SearchService.parseSource: the inner hits extracted from the
        // query, then built
        let mut inner_hits = Vec::new();
        let mut nested_parents = HashMap::new();
        let mut knn_exact = Vec::new();
        // the knn queries of the query, then the section's entries, as the
        // inner hits' queries number them (Query::Rewrite)
        let query_knn: Vec<&KnnRequest> = match &parsed.main {
            MainQuery::Dsl(_, nested, _, _) => nested.iter().collect(),
            MainQuery::Knn(request) => vec![request],
        };
        let mut defs: Vec<crate::inner_hits::InnerHitDef> = match (&parsed.main, parsed.has_query) {
            (MainQuery::Dsl(_, _, _, defs), true) => defs.clone(),
            _ => Vec::new(),
        };
        // SearchDfsQueryThenFetchAsyncAction: an entry on a vector inside
        // nested objects becomes a nested query carrying its inner_hits
        for (j, (search, (plan, _, _))) in parsed.knn.iter().zip(&knn).enumerate() {
            if let (Some(options), Some(path)) = (&search.request.inner_hit, crate::knn::nested_path(plan)) {
                defs.push(crate::inner_hits::InnerHitDef {
                    name: options.name.clone().unwrap_or_else(|| path.to_string()),
                    path: path.to_string(),
                    query: Query::Rewrite(query_knn.len() + j),
                    options: options.clone(),
                    children: Vec::new(),
                    join: None,
                });
            }
        }
        // SearchService.parseSource: the post filter's inner hits after the
        // query's; MatchedQueriesPhase: its named queries over the query's
        // of the same name
        if let Some((_, names, post_defs)) = &parsed.post_filter {
            defs.extend(post_defs.iter().cloned());
            for (n, q) in names {
                named.retain(|(m, _)| m != n);
                named.push((n.clone(), Named::Query(q.clone())));
            }
        }
        // SearchService.parseSource extracts none when the source skips them
        if self.skip_inner_hits {
            defs.clear();
        }
        if !defs.is_empty() && self.is_search {
            if let Some(name) = crate::inner_hits::duplicate_name(&defs) {
                return Err(EsException::illegal_argument(format!("[inner_hits] already contains an entry for key [{name}]")));
            }
            let max_window = target.setting_limit("index.max_inner_result_window");
            let mut next_id = 0;
            for def in &defs {
                inner_hits.push(target.inner_hit_plan(def, max_window, &kinds, &mut next_id)?);
            }
            if let Some(mapping) = mapping.as_deref() {
                for path in mapping.nested_paths() {
                    let parent = mapping.nested_parent(&path).map(str::to_string);
                    nested_parents.insert(path, parent);
                }
            }
            // InnerHitsRewriteContext: each knn query scored exactly
            let section = parsed.knn.iter().map(|search| &search.request);
            for request in query_knn.iter().copied().chain(section) {
                let (m, name) = (mapping.as_deref(), &target.name);
                let plan = crate::knn::translate(request, 0, 0, m, &types, None, name, &uuid, true, false, parsed.request_size)?;
                knn_exact.push((plan, request.boost));
            }
        }
        // DefaultSearchContext.buildFilteredQuery (SliceBuilder.toFilter):
        // what the slice hashes
        let slice = match &parsed.slice {
            Some(spec) => {
                let slice_enabled = mapping.as_deref().is_some_and(|m| m.slice_enabled);
                let hashing = spec.hashing(&types, self.scroll, slice_enabled)?;
                let by_shard = kinds.limits.version_created < crate::slice::SHARD_OBLIVIOUS_SLICING || !self.scroll;
                Some((spec.clone(), hashing, by_shard))
            }
            None => None,
        };
        // MatchedQueriesPhase: the rescore queries' named queries follow
        for r in &rescore {
            named.extend(r.named.iter().map(|(n, q)| (n.clone(), Named::Query(q.clone()))));
        }
        // DefaultSearchContext.preProcess wraps the query in a BoostQuery
        let index_boost = self.index_boosts.get(&target.name).copied().unwrap_or(1.0);
        if !index_boost.is_finite() || index_boost < 0.0 {
            return Err(EsException::illegal_argument(format!(
                "boost must be a positive float, got {}",
                es_data::java_fmt::java_float(index_boost)
            )));
        }
        Ok(Translated {
            agg_filters,
            index_boost,
            rank_docs: self.rank_docs.clone(),
            rescore,
            slice,
            main,
            alias_filter,
            slice_filter,
            alias_key,
            knn,
            kinds,
            size: parsed.size,
            from: parsed.from,
            sort,
            search_after,
            track_scores: parsed.track_scores,
            explain: parsed.explain,
            profile: parsed.profile,
            version: parsed.version,
            seq_no: parsed.seq_no,
            named,
            limits: parsed.limits,
            timeout: parsed.timeout,
            post_filter: parsed.post_filter.as_ref().map(|(q, _, _)| q.clone()),
            highlight,
            script_fields,
            suggest,
            inner_hits,
            nested_parents,
            knn_in_query: query_knn.len(),
            suggest_only: parsed.suggest_only,
            knn_exact,
            collapse,
        })
    }

    /// The body as a JSON value (None: no body, or one whose parse fails
    /// and reports itself).
    fn body_json(&self) -> Option<Value> {
        if self.body.is_empty() {
            return None;
        }
        body_value(&self.body).ok()
    }

    /// The request's query for the can_match rewrites: `q` replaces the
    /// body's query.
    fn source_query<'b>(&self, body: Option<&'b Value>) -> SourceQuery<'b> {
        if self.q.is_some() {
            return SourceQuery::QueryString;
        }
        match body.and_then(|b| b.get("query")) {
            Some(q) => SourceQuery::Dsl(q),
            None => SourceQuery::None,
        }
    }

    /// TransportSearchAction.hasPrimaryFieldSort: the first sort entry (the
    /// body's, then the URL's) sorts on a field, `_doc` included. A sort
    /// that does not parse fails the request later.
    fn primary_field_sort(&self) -> bool {
        if !self.is_search {
            return false;
        }
        let mut first = None;
        if !self.body.is_empty() {
            let Ok(JNode { val: JVal::Obj(fields), .. }) = body_node(&self.body) else {
                return false;
            };
            if let Some((_, node)) = fields.iter().find(|(k, _)| k == "sort") {
                let Ok(specs) = sort::parse_body(node) else {
                    return false;
                };
                first = specs.into_iter().next();
            }
        }
        if first.is_none() {
            first = self.url_sort.as_deref().and_then(|s| sort::parse_url(s).into_iter().next());
        }
        matches!(first, Some(SortSpec::Field(_)))
    }
}

/// The nodes that joined this one a search's preference picks copies on
enum Elsewhere {
    None,
    /// `_only_nodes:` selecting no copy on this node
    Only(Vec<crate::node_fanout::Follower>),
    /// `_prefer_nodes:` not naming this node
    Prefer(Vec<crate::node_fanout::Follower>),
}

impl Elsewhere {
    fn nodes(&self) -> &[crate::node_fanout::Follower] {
        match self {
            Elsewhere::None => &[],
            Elsewhere::Only(n) | Elsewhere::Prefer(n) => n,
        }
    }
}

/// One shard's query phase result.
struct ShardResult {
    total: usize,
    hits: Vec<Hit>,
    /// a sorted request's hits, with their sort values (a collapse's: the
    /// best doc of each group)
    sorted: Vec<SortedHit>,
    /// a collapse's group values, one per sorted hit
    groups: Vec<crate::collapse::GroupKey>,
    /// a sorted request's best score over all matches (track_scores)
    max_score: Option<f32>,
    aggs: Option<Vec<ShardAgg>>,
    reader: IndexReader,
    /// each named query's matches on the shard: per leaf, doc -> score
    named: Vec<(String, Vec<std::collections::BTreeMap<i32, f32>>)>,
    /// QuerySearchResult.terminatedEarly (set with terminate_after)
    terminated_early: Option<bool>,
    /// the suggest phase's suggestions
    suggest: Vec<crate::suggest::ShardSuggestion>,
    /// with explain: the query the shard searched and the documents each
    /// rescorer's window held (ExplainPhase reads them)
    explain: Option<(Query, Vec<Vec<i32>>)>,
    /// with profile: what the shard's DFS and query phases profiled
    profile: Option<crate::profile::ShardQueryProfile>,
    /// QuerySearchResult.searchTimedOut
    timed_out: bool,
    /// the percolate queries of the shard's query, which the fetch phase
    /// names the matched documents of (PercolatorMatchedSlotSubFetchPhase)
    percolate: Vec<Arc<dyn core_codec_lucene::search::ReaderRewrite>>,
}

/// A shard's request cache entry: its counters, the mapping and reader
/// the result is of, and the request's key.
type CacheEntry = (
    Arc<es_index::request_cache::ShardRequestCache>,
    es_index::request_cache::Identity,
    es_index::request_cache::Identity,
    String,
);

/// ShardSearchRequest.cacheKey as far as this node models it: the
/// endpoint, the parameters that reach the shard request (those of the
/// coordinating node and of index resolution left out) and the body as
/// parsed, whitespace aside. The shard, mapping, reader and alias filters
/// key the entry besides (DIVERGENCES D-0066).
fn request_cache_key(req: &RestRequest, is_search: bool, body: &[u8]) -> String {
    const NOT_KEYED: &[&str] = &[
        "pretty", "human", "error_trace", "filter_path", "format", "typed_keys", "batched_reduce_size",
        "pre_filter_shard_size", "max_concurrent_shard_requests", "ccs_minimize_roundtrips", "preference", "routing",
        "index", "expand_wildcards", "allow_no_indices", "ignore_unavailable", "ignore_throttled", "search_type",
        "source", "source_content_type",
    ];
    let mut key = String::from(if is_search { "_search" } else { "_count" });
    for (k, v) in req.params() {
        if !NOT_KEYED.contains(&k.as_str()) {
            key.push_str(&format!("|{k}={v}"));
        }
    }
    key.push('|');
    match serde_json::from_slice::<Value>(body) {
        Ok(v) => key.push_str(&v.to_string()),
        Err(_) => key.push_str(&String::from_utf8_lossy(body)),
    }
    key
}

/// What a shard's query phase computes, and the shard request cache
/// keeps (QuerySearchResult): everything of a ShardResult but the reader
/// and the named queries' matches (the fetch phase's).
#[derive(Clone)]
struct QueryPhaseResult {
    total: usize,
    hits: Vec<Hit>,
    sorted: Vec<SortedHit>,
    groups: Vec<crate::collapse::GroupKey>,
    max_score: Option<f32>,
    aggs: Option<Vec<ShardAgg>>,
    terminated_early: Option<bool>,
    suggest: Vec<crate::suggest::ShardSuggestion>,
    /// the documents each rescorer's window held
    rescored: Vec<Vec<i32>>,
}

/// A hit of the returned window: its shard, doc, score (None renders
/// null) and rendered sort values.
struct WindowHit {
    shard: usize,
    doc: i32,
    score: Option<f32>,
    sort: Option<String>,
}

impl Node {
    /// RestSearchAction / RestCountAction, then TransportSearchAction.
    pub(crate) fn search_or_count(&self, req: &RestRequest, is_search: bool) -> Result<Response, EsException> {
        let started = Instant::now();
        let index = req.param("index");
        let params = if is_search { read_search_params(req)? } else { read_count_params(req)? };
        req.finish_prepare()?;
        if is_search {
            // RemoteClusterService.groupIndices: a cross-cluster search
            match crate::ccs::group_indices(self, index.as_deref())? {
                Some(crate::ccs::Target::Clusters { local, remotes }) => return crate::ccs::search(self, req, local, remotes, params, started),
                Some(crate::ccs::Target::Local(local)) => return self.run_search_or_count(req, is_search, local, params, started),
                None => {}
            }
        }
        self.run_search_or_count(req, is_search, index, params, started)
    }

    /// The search (or count) of parameters already read; a search with
    /// `scroll` opens a scroll.
    pub(crate) fn run_search_or_count(
        &self,
        req: &RestRequest,
        is_search: bool,
        index: Option<String>,
        params: SearchParams,
        started: Instant,
    ) -> Result<Response, EsException> {
        let phase = match params.scroll {
            Some(keep_alive) if is_search => ScrollPhase::Open(keep_alive),
            _ => ScrollPhase::None,
        };
        self.run_search(req, is_search, index, params, started, phase)
    }

    /// A round of a scroll: the opening search's request over the
    /// round's contexts.
    pub(crate) fn run_scroll_round(
        &self,
        req: &RestRequest,
        params: SearchParams,
        started: Instant,
        round: &mut Round,
    ) -> Result<Response, EsException> {
        self.run_search(req, true, None, params, started, ScrollPhase::Round(round))
    }

    /// The indices of a scroll round, as the opening search resolved them,
    /// and the target of each context.
    fn scroll_targets(
        &self,
        round: &Round,
        system_access: bool,
    ) -> Result<(Option<Project>, Vec<Target<'_>>, Vec<usize>), EsException> {
        let project = match &self.indices {
            Some(_) => {
                let mut project = Project::from_node(self)?;
                project.system_access = system_access;
                Some(project)
            }
            None => None,
        };
        let mut targets: Vec<Target> = Vec::new();
        let mut by_stored: HashMap<usize, usize> = HashMap::new();
        let mut of_context = Vec::with_capacity(round.contexts.len());
        for (_, ctx) in &round.contexts {
            let t = match by_stored.entry(ctx.target) {
                Entry::Occupied(e) => *e.get(),
                Entry::Vacant(v) => {
                    let stored = &round.search.targets[ctx.target];
                    let source = self.resolve(&stored.name).ok_or_else(|| EsException::index_not_found(&stored.name))?;
                    targets.push(Target {
                        name: stored.name.clone(),
                        source,
                        filtering: stored.filtering.clone(),
                        routing: stored.routing.clone(),
                        client: self.this.client(),
                        force_synthetic: false,
                    });
                    *v.insert(targets.len() - 1)
                }
            };
            of_context.push(t);
        }
        Ok((project, targets, of_context))
    }

    /// TransportOpenPointInTimeAction: the search shards of the request,
    /// the can_match phase of its index filter (when it can rewrite to
    /// match_none; every shard may be skipped), then a reader context on
    /// each shard left. Returns the contexts, the UUIDs of the concrete
    /// indices (the alias filters of the id), the number of shards and of
    /// skipped ones.
    pub(crate) fn open_pit_contexts(
        &self,
        r: &crate::pit::OpenRequest,
    ) -> Result<(Vec<crate::pit::PitShard>, Vec<String>, usize, usize), EsException> {
        let index = r.indices.join(",");
        let check = SliceCheck { from_slice: r.routing_from_slice, request: "search request" };
        let (project, targets) = self.search_targets(Some(&index), r.routing.as_deref(), Some(check), r.options, false)?;
        if let Some(blocked) = read_blocked(&targets) {
            return Err(blocked);
        }
        if let Some(t) = targets.iter().find(|t| t.filtering.as_ref().is_some_and(|f| !f.is_empty())) {
            return Err(EsException::not_supported(format!(
                "a point in time over the filtered aliases of [{}] is not supported yet",
                t.name
            )));
        }
        // OperationRouting.searchShards: the routed shards, each through the
        // preference (a copy on a joined node the preference picks is
        // opened there)
        let elsewhere = self.preferred_elsewhere(r.preference.as_deref())?;
        let mut shards: Vec<(u32, usize)> = Vec::new();
        let mut joined: Vec<((u32, usize), crate::node_fanout::Follower)> = Vec::new();
        for (t, target) in targets.iter().enumerate() {
            for s in target.shards()? {
                match self.copy_choice(&elsewhere, r.preference.as_deref(), target, s)? {
                    Some(Some(holder)) => {
                        joined.push(((s, t), holder));
                        shards.push((s, t));
                    }
                    Some(None) => shards.push((s, t)),
                    None => {}
                }
            }
        }
        shards.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| targets[a.1].name.cmp(&targets[b.1].name))
                .then_with(|| targets[a.1].uuid().cmp(&targets[b.1].uuid()))
        });
        let total = shards.len();
        let body = r.index_filter.as_ref().map(|q| serde_json::json!({ "query": q }));
        let source_query = match body.as_ref().and_then(|b| b.get("query")) {
            Some(q) => SourceQuery::Dsl(q),
            None => SourceQuery::None,
        };
        let mut skipped = 0;
        if can_match::can_rewrite_to_match_none(&source_query) {
            let mut kept = Vec::with_capacity(total);
            for &(shard, t) in &shards {
                if targets[t].can_match(shard, project.as_ref(), &source_query)? {
                    kept.push((shard, t));
                }
            }
            skipped = total - kept.len();
            shards = kept;
        }
        // SearchService.openReaderContext: the keep alive, then a reader
        // per shard; the contexts register once every shard has opened
        if !shards.is_empty() {
            let settings = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
            crate::scroll::check_keep_alive_limit(r.keep_alive_ms, settings.max_keep_alive_ms())?;
        }
        let (local, remote): (Vec<(u32, usize)>, Vec<(u32, usize)>) =
            shards.iter().partition(|k| !joined.iter().any(|(j, _)| j == *k));
        let mut opened = Vec::with_capacity(local.len());
        for &(shard, t) in &local {
            opened.push(targets[t].open_reader(shard)?);
        }
        let mut ids = Vec::with_capacity(shards.len());
        for (reader, &(shard, t)) in opened.into_iter().zip(&local) {
            let target = &targets[t];
            let context = self.register_pit(target, shard, reader, r.keep_alive_ms);
            ids.push(crate::pit::PitShard {
                index: target.name.clone(),
                uuid: target.uuid(),
                shard,
                node: Some(self.local.id.clone()),
                cluster_alias: None,
                context: Some(context),
            });
        }
        // the copies on joined nodes: each shard's reader context opened
        // there (indices:data/read/open_reader_context), at once
        if !remote.is_empty() {
            let parent_task = crate::tasks::current().map(|t| (self.local.id.clone(), t.id));
            let options = r.options.to_wire();
            let answers: Vec<Result<crate::pit::ContextId, EsException>> = std::thread::scope(|scope| {
                let handles: Vec<_> = remote
                    .iter()
                    .map(|key| {
                        let (_, (_, connection)) = joined.iter().find(|(j, _)| j == key).expect("a joined copy");
                        let target = &targets[key.1];
                        let request = es_transport::search_phases::OpenReaderRequest {
                            parent_task: parent_task.clone(),
                            shard_id: es_transport::get::ShardId { index: target.name.clone(), index_uuid: target.uuid(), shard: key.0 as i32 },
                            original_indices: es_transport::search_phases::OriginalIndices { indices: r.indices.clone(), options },
                            keep_alive: es_transport::search::TimeValue { duration: r.keep_alive_ms, unit: 2 },
                            // SplitShardCountSummary.forSearch: the index's shard count
                            split_shard_count_summary: Some(target.number_of_shards() as i32),
                        };
                        let connection = connection.clone();
                        scope.spawn(move || -> Result<crate::pit::ContextId, EsException> {
                            let body = request.write_request(connection.version());
                            let reply = connection
                                .request(es_transport::search_phases::OPEN_READER_CONTEXT_ACTION_NAME, &body, std::time::Duration::MAX)
                                .map_err(crate::node_fanout::request_cause)?;
                            let c = es_transport::search_phases::read_open_reader_response(&reply)
                                .map_err(|e| EsException::internal(format!("the open reader response could not be read: {e}")))?;
                            Ok(crate::pit::ContextId { id: c.id, session_id: c.session_id, searcher_id: c.searcher_id })
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(EsException::internal("a shard's reader context did not open")))).collect()
            });
            let mut failures: Vec<ShardFailureOn> = Vec::new();
            for (key, answer) in remote.iter().zip(answers) {
                let target = &targets[key.1];
                let (_, (holder, _)) = joined.iter().find(|(j, _)| j == key).expect("a joined copy");
                match answer {
                    Ok(context) => ids.push(crate::pit::PitShard {
                        index: target.name.clone(),
                        uuid: target.uuid(),
                        shard: key.0,
                        node: Some(holder.id.clone()),
                        cluster_alias: None,
                        context: Some(context),
                    }),
                    Err(e) => failures.push((key.0, target.name.clone(), holder.id.clone(), e)),
                }
            }
            if !failures.is_empty() {
                // a point in time allows no partial results: the contexts
                // opened are freed, the phase fails
                self.free_pit_contexts(&ids);
                if ids.is_empty() {
                    return Err(crate::search::phase_failure_on("open_pit", "all shards failed", failures));
                }
                return Err(crate::search::partial_shards_failure_on("open_pit", failures));
            }
        }
        let uuids = targets.iter().map(Target::uuid).collect();
        Ok((ids, uuids, total, skipped))
    }

    /// A point in time context over a shard's reader (PitReaderContext)
    fn register_pit(&self, target: &Target<'_>, shard: u32, reader: core_codec_lucene::reader::IndexReader, keep_alive_ms: i64) -> crate::pit::ContextId {
        let id = self.scrolls.next_context_id();
        self.pits.register(
            id,
            crate::pit::ShardPit {
                index: target.name.clone(),
                uuid: target.uuid(),
                shard,
                service: match &target.source {
                    Resolved::Managed(svc) => Some(Arc::downgrade(svc)),
                    Resolved::Static(_) => None,
                },
                reader: Some(reader),
                metrics: target.metrics(shard),
                keep_alive_ms,
                last_access: Instant::now(),
            },
        );
        crate::pit::ContextId { id, session_id: self.scrolls.session_id().to_string(), searcher_id: None }
    }

    /// SearchService.openReaderContext for a coordinating node opening a
    /// point in time (indices:data/read/open_reader_context): the keep
    /// alive checked, a context over the shard's reader as it is now
    pub(crate) fn open_shard_pit(&self, shard_id: &es_transport::get::ShardId, keep_alive_ms: i64) -> Result<crate::pit::ContextId, EsException> {
        // IndicesService.indexServiceSafe, then the shard
        crate::shard_get::index_service_safe(self, shard_id)?;
        let options = IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED;
        let (_, targets) = self.search_targets(Some(&shard_id.index), None, None, options, false)?;
        let not_found = || {
            EsException::new("shard_not_found_exception", "no such shard", 404).with_shard(
                &shard_id.index,
                &shard_id.index_uuid,
                shard_id.shard.max(0) as u32,
            )
        };
        let Some(target) = targets.iter().find(|t| t.name == shard_id.index && t.uuid() == shard_id.index_uuid) else {
            return Err(not_found());
        };
        let shard = u32::try_from(shard_id.shard).map_err(|_| not_found())?;
        if !target.shards()?.contains(&shard) {
            return Err(not_found());
        }
        let settings = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
        crate::scroll::check_keep_alive_limit(keep_alive_ms, settings.max_keep_alive_ms())?;
        let reader = target.open_reader(shard)?;
        Ok(self.register_pit(target, shard, reader, keep_alive_ms))
    }

    /// The targets of a search over a point in time: the indices of its
    /// contexts, unfiltered (a point in time over a filtered alias is never
    /// opened here), and each context's target.
    fn pit_targets(
        &self,
        run: &crate::pit::PitRun,
        system_access: bool,
    ) -> Result<(Option<Project>, Vec<Target<'_>>, Vec<usize>), EsException> {
        let project = match &self.indices {
            Some(_) => {
                let mut project = Project::from_node(self)?;
                project.system_access = system_access;
                Some(project)
            }
            None => None,
        };
        let mut targets: Vec<Target> = Vec::new();
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        let mut of_context = Vec::with_capacity(run.contexts.len());
        for (_, ctx) in &run.contexts {
            let t = match by_name.entry(ctx.index.as_str()) {
                Entry::Occupied(e) => *e.get(),
                Entry::Vacant(v) => {
                    let source = self.resolve(&ctx.index).ok_or_else(|| EsException::index_not_found(&ctx.index))?;
                    targets.push(Target { name: ctx.index.clone(), source, filtering: None, routing: None, client: self.this.client(), force_synthetic: false });
                    *v.insert(targets.len() - 1)
                }
            };
            of_context.push(t);
        }
        Ok((project, targets, of_context))
    }

    /// LookupQueryVectorBuilder.buildVector: a search of `index` for the
    /// document's doc value of `path` (an ids query, no source or stored
    /// fields, one hit, the builder's routing), read as the query vector.
    fn lookup_query_vector(&self, req: &RestRequest, l: &crate::knn::LookupBuilder) -> Result<Vec<f32>, EsException> {
        let body = serde_json::json!({
            "query": { "ids": { "values": [l.id] } },
            "_source": false,
            "stored_fields": "_none_",
            "docvalue_fields": [l.path],
            "size": 1,
        });
        let mut params = crate::search_params::compound_search_params(body.to_string().into_bytes())?;
        params.routing = l.routing.clone();
        let response = self.run_search(req, true, Some(l.index.clone()), params, Instant::now(), ScrollPhase::None)?;
        crate::knn::looked_up_vector(response.body.as_bytes(), l)
    }

    pub(crate) fn run_search(
        &self,
        req: &RestRequest,
        is_search: bool,
        index: Option<String>,
        params: SearchParams,
        started: Instant,
        phase: ScrollPhase<'_>,
    ) -> Result<Response, EsException> {
        // MultiBucketConsumerService: search.max_buckets as the search
        // starts bounds its aggregations' buckets
        let max_buckets = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default().max_buckets();
        crate::aggs::buckets::with_limit(max_buckets, || {
            self.run_search_limited(req, is_search, index, params, started, phase)
        })
    }

    fn run_search_limited(
        &self,
        req: &RestRequest,
        is_search: bool,
        index: Option<String>,
        params: SearchParams,
        started: Instant,
        mut phase: ScrollPhase<'_>,
    ) -> Result<Response, EsException> {
        let is_scroll = !matches!(phase, ScrollPhase::None);
        let continuing = matches!(phase, ScrollPhase::Round(_));
        let dfs_requested = params.dfs;
        // SearchRequest.indices as given: a profile's request reports them
        let profile_indices: Vec<String> = index.as_deref().map(split_string_by_comma).unwrap_or_default();
        // RestSearchAction.checkSearchType
        if is_search && params.search_type_param && body_has_knn(&params.body) {
            return Err(knn_search_type());
        }
        // a parameter not run here yet is refused once the request has
        // parsed and validated, as Elasticsearch would run it then
        let unsupported = params.check_supported(if is_search { "_search" } else { "_count" }).err();
        // the opening search's request, which each round runs again
        let mut stored_params = matches!(phase, ScrollPhase::Open(_)).then(|| params.clone());
        // what a collapse's group searches copy (ExpandSearchPhase)
        let outer_params = params.clone();
        let (mut request, stored_errors) = ShardRequest::of(&params, index.as_deref(), is_search, is_scroll);
        // a scroll round's request takes no typed_keys (it is not one of
        // RestSearchScrollAction's response parameters)
        let typed_keys_param = if continuing { None } else { params.typed_keys.clone() };
        let SearchParams {
            track_total_hits_up_to,
            total_hits_as_int,
            routing,
            routing_from_slice,
            preference,
            fetch_source,
            fetch_fields,
            stored_fields,
            docvalue_fields,
            named_queries_score,
            pre_filter_shard_size,
            batched_reduce_size,
            indices_options,
            allow_partial_search_results,
            fetch_embeddings,
            force_synthetic_source,
            hide_pit_id,
            shard_request_index,
            ..
        } = params;
        // TransportSearchAction: a request that does not say takes
        // search.default_allow_partial_results
        let allow_partial_search_results = Some(allow_partial_search_results.unwrap_or_else(|| {
            self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default().default_allow_partial_search_results()
        }));
        // SearchRequest.resolveTrackTotalHitsUpTo: a scroll counts every hit
        let track_total_hits_up_to = if is_scroll { Some(TRACK_TOTAL_HITS_ACCURATE) } else { track_total_hits_up_to };
        // RestSearchAction / RestCountAction parse the body
        // (SearchSourceBuilder), then ActionRequest.validate runs, before
        // any index is resolved: the failures that need no mapping come
        // first (a query_shard_exception is a shard's, raised later)
        let no_mapping = Kinds::coordinator();
        let mut usage = SearchUsage::default();
        let rest_parse = request.parse_tracking_usage(&dsl::FieldTypes::Mapping(&no_mapping), &mut usage);
        if let Err(e) = rest_parse {
            if e.error_type != "query_shard_exception" {
                return Err(e);
            }
        }
        // SearchSourceBuilder.parseXContent hands the usage to the holder
        // once the body has parsed (a failure only a mapping raises comes
        // later, on the shards; the usage collected before it counts); the
        // node's own searches (an origin) do not come through the REST
        // layer
        if is_search && !request.body.is_empty() && req.origin.is_none() && !continuing && !outer_params.internal {
            self.search_usage.update_usage(&usage);
        }
        if is_search && !continuing {
            if let Some(failure) = request.validation_failure(&dsl::FieldTypes::Mapping(&no_mapping), &stored_errors) {
                return Err(failure);
            }
        }
        if let Some(e) = unsupported {
            return Err(e);
        }
        // TransportSearchAction: Rewriteable.rewriteAndFetch runs the
        // source's async rewrites (a lookup query vector builder's search)
        // before the indices are resolved
        if is_search && !continuing {
            let mut lookup = |l: &crate::knn::LookupBuilder| self.lookup_query_vector(req, l);
            if let Some(body) = crate::knn::rewrite_vector_builders(&request.body, &mut lookup)? {
                request.body = body;
            }
        }
        // TransportSearchAction.shouldOpenPIT: a compound retriever runs
        // over a point in time, rewriting itself before the search runs
        if is_search && !continuing {
            if let Some(plan) = crate::retriever::compound(&request.body)? {
                return self.run_compound(req, index, outer_params, plan, started);
            }
        }
        // a point in time with contexts on nodes that joined this one:
        // coordinated over them (each context read where it is)
        if request.pit && !continuing {
            let spec = crate::pit::body_pit(&request.body).expect("validated");
            if let Some(response) = self.pit_on_copies(req, is_search, &outer_params, &request.body, spec, allow_partial_search_results, started, dfs_requested)? {
                return Ok(response);
            }
        }
        // TransportSearchAction: a search over a point in time reads the
        // shards of its id, each through the context it names
        let mut pit_run = match request.pit {
            true => Some(self.take_pit_contexts(crate::pit::body_pit(&request.body).expect("validated"))?),
            false => None,
        };
        // a round reads the indices and shards of its contexts
        let (project, mut targets, round_targets) = match (&phase, &pit_run) {
            (ScrollPhase::Round(round), _) => {
                let (project, targets, of_context) = self.scroll_targets(round, req.origin.is_some())?;
                (project, targets, Some(of_context))
            }
            (_, Some(run)) => {
                let (project, targets, of_context) = self.pit_targets(run, req.origin.is_some())?;
                (project, targets, Some(of_context))
            }
            _ => {
                let options = indices_options.unwrap_or(IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
                let check = SliceCheck { from_slice: routing_from_slice, request: "search request" };
                let (project, targets) =
                    self.search_targets(index.as_deref(), routing.as_deref(), Some(check), options, req.origin.is_some())?;
                (project, targets, None)
            }
        };
        // a joined node's shard request: the index reached through the
        // aliases its AliasFilter names
        if let Some(aliases) = &outer_params.wire_filtering {
            for t in &mut targets {
                t.filtering = Some(aliases.clone());
            }
        }
        // TransportSearchAction: Rewriteable.rewriteAndFetch with the
        // resolved indices fetches the terms lookups once for the request,
        // bounded by the largest index.max_terms_count among the indices
        // (TermsQueryBuilder.resolveMaxTermsCount)
        let lookups = std::sync::Arc::new(crate::terms_lookup::RequestLookups::with_max_terms_count(
            targets.iter().map(Target::max_terms_count).max().unwrap_or(usize::MAX),
        ));
        for t in targets.iter_mut() {
            t.client = t.client.for_request(&lookups);
            t.force_synthetic = force_synthetic_source;
        }
        // TransportSearchAction rewrites the source once the indices are
        // resolved: a retriever extracts itself into it
        if is_search {
            if let Some(body) = crate::retriever::extract(&request.body)? {
                request.body = body;
            }
        }
        if is_search && !continuing {
            // a body that only parses against a mapping (a nested path) is
            // validated here (the DSL translator builds queries as it parses)
            let mut kinds = targets.first().and_then(|t| t.kinds().ok()).unwrap_or_default();
            kinds.now_millis = Some(request.now_millis);
            if let Some(failure) = request.validation_failure(&dsl::FieldTypes::Mapping(&kinds), &stored_errors) {
                return Err(failure);
            }
        }
        // buildPerIndexOriginalIndices: each concrete index, in the order of
        // the HashMap<Index> holding them, raises its READ block (the body
        // was parsed before, in the REST layer)
        if let Some(blocked) = read_blocked(&targets).filter(|_| !continuing) {
            request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator()))?;
            return Err(blocked);
        }

        // the shards, in ShardId order: shard number, then index name (a
        // round: its contexts, in the scroll id's order)
        let mut shards: Vec<(u32, usize)> = Vec::new();
        // each shard's place in that order (its shardRequestIndex: a round's
        // as its opening search numbered them), and their number
        let mut slots: Vec<usize> = Vec::new();
        match (&phase, &round_targets) {
            (ScrollPhase::Round(round), Some(of_context)) => {
                shards.extend(round.contexts.iter().zip(of_context).map(|((_, ctx), &t)| (ctx.shard, t)));
                slots.extend(round.contexts.iter().map(|(_, ctx)| ctx.slot));
            }
            (_, Some(of_context)) => {
                // a point in time: its contexts, in ShardId order (each
                // shard's slot is its context's place)
                let run = pit_run.as_ref().expect("a point in time");
                shards.extend(run.contexts.iter().zip(of_context).map(|((_, ctx), &t)| (ctx.shard, t)));
                slots.extend(0..shards.len());
            }
            _ => {
                // OperationRouting.searchShards: the routed shards, each
                // through preferenceActiveShardIterator (a `_shards:`
                // preference drops the others; the copy chosen is this
                // node's, unless the preference picks one on a node that
                // joined: see below)
                let elsewhere = self.preferred_elsewhere(preference.as_deref())?;
                let mut chosen: Vec<((u32, usize), crate::node_fanout::Follower)> = Vec::new();
                for (t, target) in targets.iter().enumerate() {
                    for s in target.shards()? {
                        match self.copy_choice(&elsewhere, preference.as_deref(), target, s)? {
                            Some(Some(holder)) => {
                                chosen.push(((s, t), holder));
                                shards.push((s, t));
                            }
                            Some(None) => shards.push((s, t)),
                            None => {}
                        }
                    }
                }
                shards.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| targets[a.1].name.cmp(&targets[b.1].name)));
                if !chosen.is_empty() {
                    // TransportSearchAction.resolveIndexBoosts, once the
                    // shards are known: each shard request's boost
                    let boosts = if is_search {
                        let options = indices_options.unwrap_or(IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
                        self.resolve_index_boosts(&request.body, project.as_ref(), options)?
                    } else {
                        HashMap::new()
                    };
                    return self.coordinate_on_copies(req, is_search, index.clone(), &outer_params, project.as_ref(), &targets, &shards, chosen, &boosts, profile_indices, allow_partial_search_results, started, is_scroll.then_some(outer_params.scroll).flatten(), None, dfs_requested && shards.len() > 1);
                }
                slots.extend(0..shards.len());
            }
        }
        let num_shards = match &phase {
            ScrollPhase::Round(round) => round.search.num_shards,
            _ => shards.len(),
        };
        // TransportSearchAction.resolveIndexBoosts, once the shards are
        // known
        if is_search {
            let options = indices_options.unwrap_or(IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
            request.index_boosts = self.resolve_index_boosts(&request.body, project.as_ref(), options)?;
        }
        // SearchService.parseSource: the embeddings fields join the fetched
        // fields where they are mapped; an index mapping one as a type
        // without dense_vector embeddings fails its shards
        let mut fetch_fields = fetch_fields;
        if let Some(field) = &fetch_embeddings {
            let mut failures = Vec::new();
            for &(shard, t) in &shards {
                let kinds = targets[t].kinds()?;
                let type_name = kinds.get(field.as_str()).map(|f| f.type_name);
                if let Some(e) = crate::compound_retriever::embeddings_failure(field, type_name) {
                    failures.push((shard, targets[t].name.clone(), e));
                }
            }
            if let Some((_, _, first)) = failures.first() {
                if failures.len() < shards.len() {
                    return Err(EsException::not_supported(format!(
                        "a search that fails on some of its shards (partial results) is not supported yet: {}",
                        first.reason
                    )));
                }
                // every shard failed in the first phase it runs (a knn
                // search's DFS phase, TransportSearchAction.adjustSearchType)
                let dfs = body_has_knn(&params.body) || (dfs_requested && shards.len() > 1);
                return Err(all_shards_failed(if dfs { "dfs" } else { "query" }, &self.local.id, failures));
            }
            let embeddings = FieldAndFormat { field: field.clone(), format: None, include_unmapped: None };
            fetch_fields.get_or_insert_with(Vec::new).insert(0, embeddings);
        }

        // the search_shards action of a remote cluster's coordinator
        // (TransportSearchShardsAction): the shards, each with whether a
        // copy of it is active and whether the query can match there; the
        // can-match phase runs when the query can rewrite to match_none,
        // a shard without a copy or whose check fails counting as a match
        if let Some(slot) = &outer_params.wire_shards {
            let body_json = request.body_json();
            let source_query = request.source_query(body_json.as_ref());
            let pre_filter = can_match::can_rewrite_to_match_none(&source_query);
            if pre_filter {
                if let Err(e) = request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
                    if e.error_type != "query_shard_exception" {
                        return Err(e);
                    }
                }
            }
            let mut list = Vec::with_capacity(shards.len());
            for &(shard, t) in &shards {
                let target = &targets[t];
                let available = target.shard_available(shard);
                let can_match = !pre_filter || !available || target.can_match(shard, project.as_ref(), &source_query).unwrap_or(true);
                list.push(crate::remote_search::WireShard {
                    index: target.name.clone(),
                    shard,
                    available,
                    can_match,
                    filtered: target.filtering.is_some(),
                });
            }
            *slot.lock().unwrap() = Some(list);
            return Ok(Response::json(200, "{}".to_string()));
        }

        // a shard without an active copy (its primary unassigned) has no
        // target in its shard iterator: the search fails it with
        // NoShardAvailableActionException before any phase runs
        let mut unavailable: Vec<(usize, u32, String, EsException)> = Vec::new();
        if !continuing && pit_run.is_none() {
            let gone: Vec<bool> = shards.iter().map(|&(shard, t)| !targets[t].shard_available(shard)).collect();
            if gone.contains(&true) {
                for (i, &(shard, t)) in shards.iter().enumerate() {
                    if gone[i] {
                        unavailable.push((slots[i], shard, targets[t].name.clone(), es_index::indices::no_shard_available()));
                    }
                }
                if unavailable.len() == shards.len() {
                    let failures = unavailable.into_iter().map(|(_, shard, index, e)| (shard, index, e)).collect();
                    return Err(all_shards_failed("query", &self.local.id, failures));
                }
                if !matches!(phase, ScrollPhase::None) {
                    return Err(EsException::not_supported(format!(
                        "a scroll over {} shards without an active copy is not supported yet",
                        unavailable.len()
                    )));
                }
                let mut kept = gone.iter();
                slots.retain(|_| !*kept.next().expect("one per shard"));
                let mut kept = gone.iter();
                shards.retain(|_| !*kept.next().expect("one per shard"));
            }
        }

        // shouldPreFilterSearchShards (a knn section makes the search
        // DFS_QUERY_THEN_FETCH, which never pre-filters), then the
        // can_match phase: the shards that cannot match are left out
        let total_shards = shards.len() + unavailable.len();
        let body_json = request.body_json();
        let source_query = request.source_query(body_json.as_ref());
        let primary_field_sort = request.primary_field_sort();
        let pre_filter_size = match pre_filter_shard_size {
            Some(n) => n as usize,
            None if targets.iter().any(Target::write_blocked) || primary_field_sort => 1,
            None => DEFAULT_PRE_FILTER_SHARD_SIZE,
        };
        let has_suggest = is_search && body_json.as_ref().is_some_and(|b| b.get("suggest").is_some());
        // a round runs on every context the scroll kept
        let pre_filter = !continuing
            && !body_has_knn(&request.body)
            && !has_suggest
            && pre_filter_size < total_shards
            && (can_match::can_rewrite_to_match_none(&source_query) || primary_field_sort);
        // the can-match phase of a node that joined this one, for the one
        // shard the request names: SearchService.canMatch, where a failure
        // answers that the request can match
        if let Some(slot) = &outer_params.wire_can_match {
            let can_match = match shards.first() {
                Some(&(shard, t)) => match request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
                    Err(e) if e.error_type != "query_shard_exception" => (true, None),
                    _ => {
                        let can = targets[t].can_match(shard, project.as_ref(), &source_query).unwrap_or(true);
                        // a shard that can match gives the bounds of the
                        // primary sort field (FieldSortBuilder.getMinMaxOrNull)
                        let bounds = match can.then(|| request.translate(project.as_ref(), &targets[t])) {
                            Some(Ok(translated)) => translated.sort.as_ref().and_then(|s| targets[t].min_and_max(shard, s)),
                            _ => None,
                        };
                        (can, bounds)
                    }
                },
                None => (true, None),
            };
            *slot.lock().unwrap() = Some(can_match);
            return Ok(Response::json(200, "{}".to_string()));
        }
        let mut skipped = 0;
        if pre_filter {
            // the coordinator parsed the request before asking any shard
            if let Err(e) = request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
                if e.error_type != "query_shard_exception" {
                    return Err(e);
                }
            }
            let mut keep = Vec::with_capacity(total_shards);
            for &(shard, t) in &shards {
                keep.push(targets[t].can_match(shard, project.as_ref(), &source_query)?);
            }
            // CanMatchPreFilterSearchPhase.getResult: aggregations need a
            // shard to answer even when none can match
            let has_aggs = body_json.as_ref().is_some_and(|b| b.get("aggs").or_else(|| b.get("aggregations")).is_some());
            if has_aggs && !keep.contains(&true) {
                keep[0] = true;
            }
            skipped = keep.iter().filter(|k| !**k).count();
            let mut kept = keep.iter();
            slots.retain(|_| *kept.next().expect("one per shard"));
            let mut keep = keep.into_iter();
            shards.retain(|_| keep.next().expect("one per shard"));
        }

        // SearchService.createOrGetReaderContext on each shard of a scroll:
        // its keep alive, then room for its context
        let (mut reservation, mut opened) = (None, None);
        if let ScrollPhase::Open(keep_alive) = &phase {
            if !shards.is_empty() {
                let settings = self.indices.as_ref().map(|i| i.cluster_settings()).unwrap_or_default();
                crate::scroll::check_keep_alive_limit(*keep_alive, settings.max_keep_alive_ms())?;
                reservation = Some(self.scrolls.reserve(shards.len(), settings.max_open_scroll_context())?);
                opened = Some(crate::scroll::OpenedContexts::new(
                    shards.iter().map(|&(shard, t)| targets[t].metrics(shard)).collect(),
                ));
            }
        }

        // each targeted index builds the query against its own mapping
        let mut translated: Vec<Option<Result<Translated, EsException>>> = (0..targets.len()).map(|_| None).collect();
        for &(_, t) in &shards {
            if translated[t].is_none() {
                translated[t] = Some(request.translate(project.as_ref(), &targets[t]));
            }
        }
        let failures: Vec<&EsException> =
            shards.iter().filter_map(|&(_, t)| translated[t].as_ref().and_then(|r| r.as_ref().err())).collect();
        if let Some(first) = failures.first() {
            // a skipped shard counts as successful: some shard failing is
            // then partial results
            if failures.len() == shards.len() && skipped == 0 {
                // a script compiles on each shard (SearchService.parseSource,
                // the query and aggregation builders): its compile error
                // (or ScriptCache's general_script_exception around an
                // engine's other failure), bare or as a query builder's
                // "failed to create query", is a shard failure of the query
                // phase
                let script_failure = |t: &str| t == "script_exception" || t == "general_script_exception";
                let compile_error = |e: &EsException| {
                    script_failure(&e.error_type)
                        || (e.error_type == "query_shard_exception"
                            && e.caused_by.as_ref().is_some_and(|c| script_failure(&c.error_type)))
                };
                if failures.iter().all(|e| compile_error(e)) {
                    let failures = shards
                        .iter()
                        .map(|&(shard, t)| {
                            let e = translated[t].as_ref().and_then(|r| r.as_ref().err()).expect("a failure");
                            (shard, targets[t].name.clone(), e.clone())
                        })
                        .collect();
                    return Err(all_shards_failed("query", &self.local.id, failures));
                }
                // every shard failed: the innermost cause (DIVERGENCES D-0001)
                return Err((*first).clone());
            }
            if !matches!(phase, ScrollPhase::None) || pit_run.is_some() || failures.iter().any(|e| own_gap(e)) {
                return Err(EsException::not_supported(format!(
                    "a search that fails on {} of {} shards (partial results) is not supported yet: {}",
                    failures.len(),
                    total_shards,
                    first.reason
                )));
            }
        }
        // a shard whose query cannot be built (SearchService.parseSource)
        // fails its query phase; the others go on
        let mut early_failures: Vec<(usize, u32, String, EsException)> = unavailable;
        for (i, &(shard, t)) in shards.iter().enumerate() {
            if let Some(Err(e)) = &translated[t] {
                early_failures.push((slots[i], shard, targets[t].name.clone(), shard_exception_of(e.clone(), &targets[t])));
            }
        }
        if !early_failures.is_empty() {
            let mut failed = shards.iter().map(|&(_, t)| matches!(translated[t], Some(Err(_))));
            slots.retain(|_| !failed.next().expect("one per shard"));
            shards.retain(|&(_, t)| !matches!(translated[t], Some(Err(_))));
        }
        let (size, from) = match shards.first() {
            Some(&(_, t)) => {
                let first = translated[t].as_ref().expect("translated").as_ref().expect("no failure");
                (first.size, first.from)
            }
            // with no shard to run the query, only its parse can fail; a
            // shard-level failure of a query that no shard runs is none
            None => match request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
                Ok(parsed) => (parsed.size, parsed.from),
                Err(_) if skipped > 0 => (0, 0),
                Err(e) => return Err(e),
            },
        };

        // a round reduces no aggregations (SearchScrollAsyncAction.reducedScrollQueryPhase)
        let agg_request = if is_search && !continuing { body_aggs(&request.body).map_err(dsl_exception)? } else { None };
        let aggs_requested = agg_request.is_some();
        let agg_tree: AggRequest = agg_request.unwrap_or_default();
        let specs: &[AggSpec] = &agg_tree.aggs;

        // each shard's searcher: the DFS and query phases read the same
        // point in time
        let tr = |t: usize| translated[t].as_ref().expect("translated").as_ref().expect("no failure");
        // SearchService.createContext: Profilers when the source asks for a
        // profile
        let profiling = shards.first().is_some_and(|&(_, t)| tr(t).profile);
        if profiling {
            if let Some(reason) = crate::aggs::profile::refusal(specs) {
                return Err(EsException::not_supported(reason));
            }
        }
        if profiling && is_scroll {
            return Err(EsException::not_supported("profiling a scroll search is not supported yet"));
        }
        let mut readers: Vec<IndexReader> = Vec::with_capacity(shards.len());
        match &mut phase {
            ScrollPhase::Round(round) => {
                for (_, ctx) in round.contexts.iter_mut() {
                    readers.push(ctx.reader.take().expect("a scroll context holds its reader"));
                }
            }
            _ if pit_run.is_some() => {
                let run = pit_run.as_mut().expect("a point in time");
                for &slot in &slots {
                    readers.push(run.contexts[slot].1.reader.take().expect("a point in time context holds its reader"));
                }
            }
            _ => {
                for &(shard, t) in &shards {
                    readers.push(targets[t].open_reader(shard)?);
                }
            }
        }

        // field usage: a session for each shard's searcher (the DFS
        // phase's, then the query phase's, then the fetch phase's)
        let _field_usage = crate::field_usage::track(shards.iter().map(|&(shard, t)| targets[t].metrics(shard)).collect());

        // the DFS phase of the knn searches: each shard's best k, the best
        // k of them all (mergeKnnResults), kept per shard
        let knn_count = shards.first().map_or(0, |&(_, t)| tr(t).knn.len());
        if is_scroll && knn_count > 0 {
            return Err(EsException::not_supported("a knn search in a scroll context is not supported yet"));
        }
        let mut knn_hits: Vec<Vec<Vec<LeafHit>>> = vec![vec![Vec::new(); shards.len()]; knn_count];
        // TransportSearchAction.adjustSearchType: a knn search always runs
        // the DFS phase, dfs_query_then_fetch over more than one shard (a
        // scroll's rounds search with the statistics its opening gathered)
        let dfs = !continuing && (knn_count > 0 || (dfs_requested && total_shards > 1));
        // the DFS phase of a coordinating node's dfs_query_then_fetch
        // search, for the one shard it names (DfsPhase.collectStatistics):
        // the statistics its query and rescore queries read and the
        // shard's document count, in place of the query phase
        if let Some(slot) = &outer_params.wire_dfs {
            let [(_, t)] = shards[..] else {
                return Err(EsException::internal(format!("the DFS phase of {} shards", shards.len())));
            };
            let no_knn: Vec<Vec<Vec<LeafHit>>> = vec![vec![Vec::new(); 1]; knn_count];
            let (query, _) = tr(t)
                .shard_queries(&mut readers[0], &no_knn, 0, (slots[0], num_shards))
                .map_err(|e| shard_exception_of(e, &targets[t]))?;
            let mut queries = vec![query];
            queries.extend(
                tr(t).rescore.iter().filter(|r| matches!(r.kind, crate::rescore::Kind::Query)).map(|r| r.query.clone()),
            );
            let stats = core_codec_lucene::statistics::note_statistics(&mut readers[0], &queries, ES_DEFAULT_SIMILARITY)
                .map_err(|(i, e)| shard_exception_of(search_failure(&queries[i])(e), &targets[t]))?;
            let max_doc = readers[0].leaves.iter().map(|l| l.seg.max_doc).sum::<i32>();
            *slot.lock().unwrap() = Some((stats, max_doc));
            return Ok(Response::json(200, "{}".to_string()));
        }
        // DfsPhase.collectStatistics on each shard: the statistics the
        // weights of its query and rescore queries read, then
        // DfsQueryPhase.aggregateDfs: summed, every shard searching with
        // the sums (ContextIndexSearcher.setAggregatedDfs)
        let mut dfs_statistics: Vec<Option<crate::profile::ProfileResult>> = vec![None; shards.len()];
        if dfs && !shards.is_empty() {
            let no_knn: Vec<Vec<Vec<LeafHit>>> = vec![vec![Vec::new(); shards.len()]; knn_count];
            let mut noted = Vec::with_capacity(shards.len());
            for (s, &(_, t)) in shards.iter().enumerate() {
                if let Some(task) = crate::tasks::current() {
                    task.ensure_not_cancelled()?;
                }
                let started = Instant::now();
                let (query, _) = tr(t)
                    .shard_queries(&mut readers[s], &no_knn, s, (slots[s], num_shards))
                    .map_err(|e| shard_exception_of(e, &targets[t]))?;
                let mut queries = vec![query];
                queries.extend(
                    tr(t).rescore.iter().filter(|r| matches!(r.kind, crate::rescore::Kind::Query)).map(|r| r.query.clone()),
                );
                let stats = core_codec_lucene::statistics::note_statistics(&mut readers[s], &queries, ES_DEFAULT_SIMILARITY)
                    .map_err(|(i, e)| shard_exception_of(search_failure(&queries[i])(e), &targets[t]))?;
                if tr(t).profile {
                    dfs_statistics[s] = Some(crate::profile::dfs_statistics(
                        crate::profile::elapsed_nanos(started),
                        queries.len() as i64 - 1,
                        stats.term_calls as i64,
                        stats.field_calls as i64,
                    ));
                }
                noted.push(stats);
            }
            let aggregated = Arc::new(core_codec_lucene::statistics::SearcherStatistics::merge(&noted));
            for reader in readers.iter_mut() {
                reader.statistics.given = Some(aggregated.clone());
            }
        }
        // the query phase after a coordinating node's DFS phase: the
        // statistics of every shard, summed (ContextIndexSearcher.setAggregatedDfs)
        if let Some(given) = &outer_params.given_statistics {
            for reader in readers.iter_mut() {
                reader.statistics.given = Some(given.clone());
            }
        }
        // with profile: each shard's knn searches, profiled
        let mut dfs_knn: Vec<Vec<crate::profile::QueryProfile>> = vec![Vec::new(); shards.len()];
        for (i, hits) in knn_hits.iter_mut().enumerate() {
            let mut per_shard: Vec<Vec<(i32, f32)>> = Vec::with_capacity(shards.len());
            for (s, &(_, t)) in shards.iter().enumerate() {
                let (plan, k, _) = &tr(t).knn[i];
                crate::field_usage::enter(s);
                let search_started = Instant::now();
                let (top, scored) = crate::knn::dfs_top_k(plan, &mut readers[s], *k as usize)?;
                if tr(t).profile {
                    // DfsPhase.executeKnnVectorQuery: the knn query rewritten
                    // (the search) to the hits' DocAndScoreQuery, searched
                    let search_nanos = crate::profile::elapsed_nanos(search_started);
                    let rewritten = crate::knn::doc_scores(&readers[s], &top, 1.0);
                    let es_text = crate::explain::EsQueryText::new(&tr(t).kinds);
                    let text = crate::profile::ProfileText::new(&es_text, &readers[s], crate::profile::DocScoresAs::KnnQuery);
                    let fail = search_failure(&rewritten);
                    dfs_knn[s].push(crate::profile::dfs_knn_profile(
                        &mut readers[s],
                        &rewritten,
                        search_nanos,
                        scored as i64,
                        &text,
                        ES_DEFAULT_SIMILARITY,
                        &fail,
                    )?);
                }
                per_shard.push(top.iter().map(|&(li, doc, score)| (readers[s].leaves[li].doc_base + doc, score)).collect());
            }
            let k = tr(shards[0].1).knn[i].1;
            for (s, global, score) in merge_top_docs(&per_shard, k as usize) {
                let leaves = &readers[s].leaves;
                let li = leaves.partition_point(|l| l.doc_base <= global) - 1;
                hits[s].push((li, global - leaves[li].doc_base, score));
            }
        }

        // the query phase, shard by shard
        let up_to = track_total_hits_up_to.unwrap_or(DEFAULT_TRACK_TOTAL_HITS_UP_TO);
        // each shard's statistics counters and field data cache
        let metrics: Vec<Option<std::sync::Arc<ShardMetrics>>> =
            shards.iter().map(|&(shard, t)| targets[t].metrics(shard)).collect();
        // ScrollContext.lastEmittedDoc of each shard of a round: its hits
        // start after it
        let after: Vec<Option<LastEmitted>> = match &phase {
            ScrollPhase::Round(round) => round.contexts.iter().map(|(_, ctx)| ctx.last_emitted.clone()).collect(),
            _ => vec![None; shards.len()],
        };
        // IndicesService.canCache: not a scroll, not DFS (a knn section
        // searches dfs_query_then_fetch, and so does the query phase of a
        // coordinator's DFS search of a shard here), not profiled, not
        // request_cache=false, and, without
        // the parameter, the index's setting on and no hits asked for; then
        // SearchExecutionContext.isCacheable: a query that read the
        // request's current time is not cached (scripts and unseeded random
        // scores are not served, so nothing else makes it uncacheable).
        let request_key =
            (!is_scroll && !dfs && outer_params.given_statistics.is_none() && !profiling && request.request_cache != Some(false))
                .then(|| request_cache_key(req, is_search, &request.body));
        let cache_entry = |s: usize, t: usize, reader: &IndexReader| -> Option<CacheEntry> {
            let key = request_key.as_ref()?;
            // TransportSearchAction.adjustSearchType: a request that only
            // suggests never uses the cache
            if tr(t).suggest_only || tr(t).kinds.now_used.get() {
                return None;
            }
            if request.request_cache != Some(true) && !(targets[t].request_cache_enabled() && (!is_search || size == 0)) {
                return None;
            }
            let shard = metrics[s].as_ref()?.request_cache.clone();
            let mapping: es_index::request_cache::Identity = targets[t].mapping()?;
            let reader_key = reader.keep_alive.clone()?;
            Some((shard, mapping, reader_key, format!("{key}|{}", tr(t).alias_key)))
        };
        // the search task: a shard's query phase starts only while it is
        // not cancelled (SearchService checks the task before each phase)
        let search_task = crate::tasks::current();
        let has_top_hits = !crate::aggs::top_hits::specs(specs).is_empty();
        let query_phase = |s: usize, t: usize, mut reader: IndexReader| -> Result<ShardResult, EsException> {
            if let Some(task) = &search_task {
                task.ensure_not_cancelled()?;
            }
            let translated = tr(t);
            let kinds = &translated.kinds;
            crate::field_usage::enter(s);
            let (mut query, mut named) = translated.shard_queries(&mut reader, &knn_hits, s, (slots[s], num_shards))?;
            // the coordinator's can_match round asked the shard first, on
            // a searcher of its own; a fetch phase on a searcher of its own
            // rewrites the query again
            if pre_filter {
                let primary = translated.sort.as_ref().and_then(|s| s.fields.first()).and_then(|f| f.field_name());
                crate::field_usage::can_match(s, &reader, &query, primary, kinds);
            }
            crate::field_usage::query_rewrite(s, &reader, &query, kinds, num_shards > 1);
            // RandomScoreFunctionBuilder.doToFunction: random_score
            // functions are salted with the shard that builds them
            if crate::function_score::has_random_score(&query) || named.iter().any(|(_, q)| crate::function_score::has_random_score(q)) {
                let (index, shard_id) = (&targets[t].name, shards[s].0 as i32);
                query = crate::function_score::salt_for_shard(&query, index, shard_id);
                named = named.into_iter().map(|(n, q)| (n, crate::function_score::salt_for_shard(&q, index, shard_id))).collect();
            }
            let query = &query;
            let mut agg_queries = translated.agg_queries(&mut reader, (slots[s], num_shards))?;
            agg_queries.shard_seed = crate::aggs::shard_random_seed(&targets[t].name, &targets[t].source.uuid(), shards[s].0 as i32);
            // QueryPhase: the post filter's weight, over the shard's reader
            let post_filter = match &translated.post_filter {
                Some(q) => Some(build_deferred(q.clone(), &mut reader).map_err(search_failure(q))?),
                None => None,
            };
            // QueryPhase.execute, with its rescore and suggest phases: the
            // shard result the request cache keeps
            let execute = |reader: &mut IndexReader| -> Result<QueryPhaseResult, EsException> {
                // the searcher's reads: the query's weight (scored when the
                // hits, min_score, the aggregations or the rescorers read
                // scores), the post filter's, the sort's comparators and
                // the aggregations' values
                let hits_wanted = is_search && from + size > 0 && !translated.suggest_only;
                let by_score = translated.sort.as_ref().is_none_or(|s| s.score_index().is_some()) || translated.track_scores;
                let needs_scores = (hits_wanted && by_score)
                    || translated.limits.min_score.is_some()
                    || crate::aggs::needs_scores(specs)
                    || !translated.rescore.is_empty();
                if !translated.suggest_only {
                    // a collector that only counts hits asks Weight.count
                    let count_only = !hits_wanted
                        && specs.is_empty()
                        && post_filter.is_none()
                        && translated.limits.min_score.is_none()
                        && up_to != TRACK_TOTAL_HITS_DISABLED;
                    crate::field_usage::query(reader, query, needs_scores, count_only, kinds);
                    if let Some(f) = &post_filter {
                        crate::field_usage::query(reader, f, false, false, kinds);
                    }
                    if let Some(sort) = translated.sort.as_ref().filter(|_| hits_wanted) {
                        let fields: Vec<&str> = sort.fields.iter().filter_map(|f| f.field_name()).collect();
                        crate::field_usage::sort(reader, &fields, kinds);
                    }
                    crate::field_usage::aggs(reader, specs, kinds);
                }
                let (mut hits, mut sorted, mut max_score) = (Vec::new(), Vec::new(), None);
                let mut groups = Vec::new();
                // QueryPhaseCollectorManager: at least each rescore window
                let top_n = crate::rescore::num_docs(from + size, &translated.rescore);
                let mut terminated_early = None;
                let (total, aggs);
                if translated.suggest_only {
                    total = 0;
                    aggs = None;
                } else if !translated.limits.none() || post_filter.is_some() {
                    // QueryPhaseCollector: the documents min_score keeps, up to
                    // terminate_after
                    let collapsing = is_search && size > 0 && translated.collapse.is_some();
                    let shape = Shape {
                        size_zero: size == 0 || !is_search,
                        // a collapse (with hits to return) counts every collected doc
                        up_to: if is_search && !collapsing { up_to } else { TRACK_TOTAL_HITS_ACCURATE },
                        aggs: !specs.is_empty(),
                        by_score: translated.sort.as_ref().is_none_or(|s| s.score_index() == Some(0)),
                        complete: collapsing,
                    };
                    let collected =
                        crate::query_phase::collect(&mut *reader, query, ES_DEFAULT_SIMILARITY, translated.limits, post_filter.as_ref(), shape)?;
                    total = collected.total();
                    terminated_early = collected.terminated_early;
                    aggs = if specs.is_empty() {
                        None
                    } else {
                        let matching: Vec<Vec<i32>> = match crate::aggs::time_series_mode(specs) {
                            true => time_series_docs(&mut *reader, query, translated.limits.min_score, specs)?,
                            false => collected.agg_docs().iter().map(|leaf| leaf.iter().map(|&(doc, _)| doc).collect()).collect(),
                        };
                        let types = dsl::FieldTypes::Mapping(kinds);
                        // a random_sampler below probability 1 samples the
                        // query's matches that min_score or terminate_after
                        // keep from the collector it bypasses
                        let mut agg_queries = match translated.limits.none() {
                            true => agg_queries.clone(),
                            false => crate::aggs::AggQueries { main: Some((*query).clone()), ..agg_queries.clone() },
                        };
                        agg_queries.top = crate::aggs::TopShape::of(query);
                        crate::aggs::profile::shard_query(query);
                        Some(crate::aggs::collect(
                            &mut *reader,
                            &matching,
                            Some(collected.agg_docs()),
                            specs,
                            &types,
                            query.rewrites_to_match_all(),
                            matches!(query, core_codec_lucene::search::Query::MatchNone),
                            metrics[s].as_ref().map(|m| &m.field_data),
                            &targets[t].name,
                            &agg_queries,
                        ).map_err(dsl_exception)?)
                    };
                    if is_search && from + size > 0 {
                        let mut all: Vec<Hit> = Vec::with_capacity(total);
                        for (leaf, docs) in reader.leaves.iter().zip(&collected.leaves) {
                            all.extend(docs.iter().map(|&(doc, score)| Hit { doc: leaf.doc_base + doc, score }));
                        }
                        all.sort_by(|a, b| b.score.partial_cmp(&a.score).expect("finite scores").then(a.doc.cmp(&b.doc)));
                        let fd = metrics[s].as_ref().map(|m| &m.field_data);
                        match &translated.sort {
                            _ if translated.collapse.is_some() => {
                                (sorted, groups, max_score) = collapse_top(&mut *reader, translated, &all, fd, shard_request_index.unwrap_or(s), top_n)?;
                            }
                            Some(sort) => {
                                sort.check_missing()?;
                                max_score = all.first().map(|h| h.score);
                                let fd = metrics[s].as_ref().map(|m| &m.field_data);
                                let (after_values, after_doc) = sort_after(&after[s], translated.search_after.as_deref());
                                let all = unscored_for_sort(&mut *reader, query, sort, all)?;
                                sorted = sort.top_docs(&mut *reader, fd, &all, after_values, after_doc, shard_request_index.unwrap_or(s), top_n)?;
                            }
                            None => {
                                if is_scroll {
                                    max_score = all.first().map(|h| h.score);
                                    retain_after(&mut all, &after[s]);
                                }
                                all.truncate(top_n);
                                hits = all;
                            }
                        }
                    }
                } else {
                    total = count(&mut *reader, query).map_err(search_failure(query))?;
                    aggs = if specs.is_empty() {
                        None
                    } else {
                        // a sampler ranks the matches by score (ScoreMode.COMPLETE)
                        let scored = if crate::aggs::needs_scores(specs) {
                            Some(
                                core_codec_lucene::search::live_matches_by_leaf(&mut *reader, query, ES_DEFAULT_SIMILARITY)
                                    .map_err(search_failure(query))?,
                            )
                        } else {
                            None
                        };
                        let matching = match &scored {
                            Some(leaves) => leaves.iter().map(|leaf| leaf.iter().map(|&(doc, _)| doc).collect()).collect(),
                            None => matching_docs(&mut *reader, query).map_err(search_failure(query))?,
                        };
                        let types = dsl::FieldTypes::Mapping(kinds);
                        crate::aggs::profile::shard_query(query);
                        let agg_queries = crate::aggs::AggQueries { top: crate::aggs::TopShape::of(query), ..agg_queries.clone() };
                        Some(crate::aggs::collect(
                            &mut *reader,
                            &matching,
                            scored.as_deref(),
                            specs,
                            &types,
                            query.rewrites_to_match_all(),
                            matches!(query, core_codec_lucene::search::Query::MatchNone),
                            metrics[s].as_ref().map(|m| &m.field_data),
                            &targets[t].name,
                            &agg_queries,
                        ).map_err(dsl_exception)?)
                    };
                    if is_search && from + size > 0 {
                        match &translated.sort {
                            _ if translated.collapse.is_some() => {
                                let all = search_with(&mut *reader, query, usize::MAX, ES_DEFAULT_SIMILARITY).map_err(search_failure(query))?;
                                let fd = metrics[s].as_ref().map(|m| &m.field_data);
                                (sorted, groups, max_score) = collapse_top(&mut *reader, translated, &all, fd, shard_request_index.unwrap_or(s), top_n)?;
                            }
                            Some(sort) => {
                                // the comparators exist once the top-docs collector does
                                sort.check_missing()?;
                                let all = search_with(&mut *reader, query, usize::MAX, ES_DEFAULT_SIMILARITY).map_err(search_failure(query))?;
                                max_score = all.first().map(|h| h.score);
                                let fd = metrics[s].as_ref().map(|m| &m.field_data);
                                let (after_values, after_doc) = sort_after(&after[s], translated.search_after.as_deref());
                                let all = unscored_for_sort(&mut *reader, query, sort, all)?;
                                sorted = sort.top_docs(&mut *reader, fd, &all, after_values, after_doc, shard_request_index.unwrap_or(s), top_n)?;
                            }
                            None if is_scroll => {
                                // TopScoreDocCollector after the last emitted doc;
                                // the shard's best score is the scroll's
                                let mut all =
                                    search_with(&mut *reader, query, usize::MAX, ES_DEFAULT_SIMILARITY).map_err(search_failure(query))?;
                                max_score = all.first().map(|h| h.score);
                                retain_after(&mut all, &after[s]);
                                all.truncate(from + size);
                                hits = all;
                            }
                            None => hits = search_with(&mut *reader, query, top_n, ES_DEFAULT_SIMILARITY).map_err(search_failure(query))?,
                        }
                    }
                }
                // RescorePhase.execute: the shard's top docs rescored (a search
                // with hits to return)
                let mut rescored_windows = Vec::new();
                if is_search && size > 0 && !translated.rescore.is_empty() {
                    let rescore = |reader: &mut IndexReader, hits: Vec<Hit>| {
                        crate::rescore::rescore(reader, hits, &translated.rescore, ES_DEFAULT_SIMILARITY)
                    };
                    if translated.collapse.is_some() {
                        // RescorePhase.rewriteTopFieldGroups: the groups in the
                        // rescored order, their score sort value the new score
                        let top: Vec<Hit> = sorted.iter().map(|h: &SortedHit| Hit { doc: h.doc, score: h.score }).collect();
                        let (rescored, windows) = rescore(&mut *reader, top)?;
                        rescored_windows = windows;
                        let mut by_doc: HashMap<i32, (SortedHit, crate::collapse::GroupKey)> =
                            std::mem::take(&mut sorted).into_iter().zip(std::mem::take(&mut groups)).map(|(h, g)| (h.doc, (h, g))).collect();
                        for r in &rescored {
                            let (mut h, g) = by_doc.remove(&r.doc).expect("a rescored group doc");
                            h.score = r.score;
                            h.values[0] = SortValue::Float(r.score);
                            sorted.push(h);
                            groups.push(g);
                        }
                        max_score = rescored.first().map(|h| h.score);
                    } else if translated.sort.is_some() {
                        // RescorePhase.rewriteTopFieldDocs: the docs in the
                        // rescored order, their score sort value (first) the
                        // new score
                        let top: Vec<Hit> = sorted.iter().map(|h: &SortedHit| Hit {
                                doc: h.doc,
                                score: match h.values[0] {
                                    SortValue::Float(f) => f,
                                    _ => h.score,
                                },
                            }).collect();
                        let (rescored, windows) = rescore(&mut *reader, top)?;
                        rescored_windows = windows;
                        let mut by_doc: HashMap<i32, SortedHit> = std::mem::take(&mut sorted).into_iter().map(|h| (h.doc, h)).collect();
                        for r in &rescored {
                            let mut h = by_doc.remove(&r.doc).expect("a rescored doc");
                            h.score = r.score;
                            h.values[0] = SortValue::Float(r.score);
                            sorted.push(h);
                        }
                        max_score = rescored.first().map(|h| h.score);
                    } else {
                        (hits, rescored_windows) = rescore(&mut *reader, hits)?;
                    }
                }
                // SuggestPhase.execute, after the query
                let suggest = match &translated.suggest {
                    Some(s) => s.execute(&mut *reader)?,
                    None => Vec::new(),
                };
                Ok(QueryPhaseResult {
                    total,
                    hits,
                    sorted,
                    groups,
                    max_score,
                    aggs,
                    terminated_early,
                    suggest,
                    rescored: rescored_windows,
                })
            };
            // QueryPhase.finalizeAsTimedOutResult: the result of a shard whose
            // time ran out, its aggregations over no documents (see
            // search_cancel.rs)
            let timed_out_result = |reader: &mut IndexReader| -> Result<QueryPhaseResult, EsException> {
                let _suspended = painless::cancel::suspend();
                let aggs = if specs.is_empty() {
                    None
                } else {
                    let matching: Vec<Vec<i32>> = vec![Vec::new(); reader.leaves.len()];
                    let scored: Vec<Vec<(i32, f32)>> = vec![Vec::new(); reader.leaves.len()];
                    let types = dsl::FieldTypes::Mapping(kinds);
                    Some(crate::aggs::collect(
                        &mut *reader,
                        &matching,
                        Some(scored.as_slice()),
                        specs,
                        &types,
                        false,
                        false,
                        metrics[s].as_ref().map(|m| &m.field_data),
                        &targets[t].name,
                        &agg_queries,
                    ).map_err(dsl_exception)?)
                };
                Ok(QueryPhaseResult {
                    total: 0,
                    hits: Vec::new(),
                    sorted: Vec::new(),
                    groups: Vec::new(),
                    max_score: None,
                    aggs,
                    terminated_early: None,
                    suggest: Vec::new(),
                    rescored: Vec::new(),
                })
            };
            // SearchService.loadOrExecuteQueryPhase: from the shard request
            // cache when the request may use it; the scripts it runs poll
            // the search's timeout and task (a timed out result is not
            // cached)
            let executed = Instant::now();
            // AggregationProfiler: the aggregators of the shard's collection
            let agg_profiler = (translated.profile && !specs.is_empty()).then(crate::aggs::profile::Session::start);
            let cancellation = crate::search_cancel::ShardCancellation::start(search_task.clone(), translated.timeout, is_scroll);
            let checked = |reader: &mut IndexReader| match execute(reader) {
                Ok(_) if cancellation.timed_out() => Err(crate::search_cancel::search_timeout_exception()),
                result => result,
            };
            let executed_result = match cache_entry(s, t, &reader) {
                Some((shard, mapping, reader_key, key)) => {
                    let mut computed = false;
                    self.request_cache
                        .get_or_compute(&shard, &mapping, &reader_key, &key, || {
                            computed = true;
                            checked(&mut reader).map(|r| Arc::new(r) as Arc<dyn std::any::Any + Send + Sync>)
                        })
                        .map(|cached| {
                            let mut result = cached.downcast_ref::<QueryPhaseResult>().expect("a query phase result").clone();
                            // loadIntoContext: a hit reads the result back
                            // from the bytes it was cached as
                            if !computed {
                                if let Some(aggs) = result.aggs.as_mut() {
                                    crate::aggs::reread_cached(aggs);
                                }
                            }
                            result
                        })
                }
                None => checked(&mut reader),
            };
            // SearchTimeoutException.handleTimeout
            let (executed_result, shard_timed_out) = match executed_result {
                Ok(r) => (r, false),
                Err(e) => {
                    cancellation.outcome(e, allow_partial_search_results != Some(false))?;
                    (timed_out_result(&mut reader)?, true)
                }
            };
            drop(cancellation);
            let agg_profile = agg_profiler.map(crate::aggs::profile::Session::finish);
            let QueryPhaseResult { total, hits, sorted, groups, max_score, mut aggs, terminated_early, suggest, rescored } = executed_result;
            // the query phase of a node that joined this one (a search of
            // one shard) takes the documents each rescorer rescored
            if let Some(slot) = &outer_params.wire_rescored {
                *slot.lock().unwrap() = Some(crate::rescore::wire_doc_ids(&translated.rescore, &rescored));
            }
            // and the shard's suggestions
            if let Some(slot) = &outer_params.wire_suggest {
                *slot.lock().unwrap() = Some(suggest.clone());
            }
            let collect_nanos = crate::profile::elapsed_nanos(executed);
            // MatchedQueriesPhase: each named query's weight over the shard
            // (boost 1 around the query it registered)
            let mut named_scores = Vec::new();
            if is_search && (from + size > 0 || has_top_hits) {
                for (name, q) in &named {
                    named_scores.push((name.clone(), scores_by_leaf(&mut reader, q, ES_DEFAULT_SIMILARITY).map_err(search_failure(q))?));
                }
            }
            if translated.profile {
                crate::percolator::refuse_profile(query)?;
            }
            // TopHitsAggregator.buildAggregation: each bucket's top docs
            // fetched on the shard (in the query phase, which the profile
            // covers)
            let mut top_hits_profile = None;
            if let (Some(shard_aggs), true) = (aggs.as_mut(), has_top_hits) {
                let cx = TopHitsShard {
                    target: &targets[t],
                    translated,
                    shard: s,
                    shard_doc_index: shard_request_index.unwrap_or(s),
                    shard_id: shards[s].0,
                    query,
                    named: &named_scores,
                    named_scores: named_queries_score,
                    request_fields: fetch_fields.as_deref(),
                    field_data: metrics[s].as_ref().map(|m| &m.field_data),
                    node_id: &self.local.id,
                    total_as_int: total_hits_as_int,
                    profiling: translated.profile,
                    empty_fields: outer_params.shard_targets,
                };
                top_hits_profile = Some(cx.fetch(&mut reader, specs, shard_aggs)?);
            }
            let profile = match translated.profile {
                true => {
                    let mut agg_profile = agg_profile.unwrap_or_default();
                    // a non-collecting aggregator needs no scores
                    agg_profile.scores = agg_profile.collects && agg_profile.needs_scores;
                    let (fetched, populated) = top_hits_profile.unwrap_or_default();
                    agg_profile.populated = populated;
                    let mut p = profile_query_phase(
                        &mut reader,
                        query,
                        translated,
                        is_search,
                        size,
                        &rescored,
                        knn_count > 0,
                        collect_nanos,
                        &agg_profile,
                    )?;
                    p.aggregations = agg_profile.results;
                    crate::aggs::profile::fetch_profiles(&mut p.aggregations, specs, &fetched);
                    Some(p)
                }
                false => None,
            };
            let explain = translated.explain.then(|| (query.clone(), rescored));
            Ok(ShardResult {
                total,
                hits,
                sorted,
                groups,
                max_score,
                aggs,
                reader,
                named: named_scores,
                terminated_early,
                suggest,
                explain,
                profile,
                timed_out: shard_timed_out,
                percolate: crate::percolator::locate(query),
            })
        };
        // a shard whose query phase fails (a value its sort or aggregation
        // cannot convert, say) is a shard failure beside the others
        let mut results: Vec<ShardResult> = Vec::with_capacity(shards.len());
        let mut shard_failures: Vec<(u32, String, EsException)> = Vec::new();
        let mut failed_positions: Vec<usize> = Vec::new();
        // SearchOperationListener (ShardSearchStats) around each shard's
        // query phase, for the shard and the request's stats groups
        let groups = request.url_stats.clone().unwrap_or_else(|| body_stats_groups(&request.body));
        for (s, (&(_, t), reader)) in shards.iter().zip(readers).enumerate() {
            if let Some(m) = &metrics[s] {
                m.pre_query(&groups, tr(t).suggest_only);
            }
            let query_started = Instant::now();
            let result = query_phase(s, t, reader);
            if let Some(m) = &metrics[s] {
                m.post_query(&groups, tr(t).suggest_only, query_started.elapsed(), result.is_err());
            }
            match result {
                Ok(mut r) => {
                    // the DFS phase's profile of a knn search: its term
                    // statistics (the query's weight) and its knn searches
                    if let Some(p) = r.profile.as_mut().filter(|_| dfs) {
                        p.dfs = Some(crate::profile::DfsProfile {
                            statistics: dfs_statistics[s].take(),
                            knn: (knn_count > 0).then(|| std::mem::take(&mut dfs_knn[s])),
                        });
                    }
                    results.push(r)
                }
                // a query built against the shard's reader (over field
                // patterns) fails there
                Err(e) => {
                    failed_positions.push(s);
                    shard_failures.push((shards[s].0, targets[t].name.clone(), shard_exception_of(e, &targets[t])))
                }
            }
        }
        // the shards that failed their query phase, in shard request order
        // (each with its place), beside those that answered
        let mut query_failures: Vec<(usize, u32, String, EsException)> = early_failures;
        query_failures.extend(failed_positions.iter().zip(shard_failures).map(|(&s, (shard, index, e))| (slots[s], shard, index, e)));
        query_failures.sort_by_key(|f| f.0);
        let strip = |failures: &[(usize, u32, String, EsException)]| -> Vec<(u32, String, EsException)> {
            failures.iter().map(|(_, shard, index, e)| (*shard, index.clone(), e.clone())).collect()
        };
        if let Some((_, _, _, first)) = query_failures.first() {
            // (a skipped shard counts as successful)
            if failed_positions.len() == shards.len() && skipped == 0 {
                // AbstractSearchAsyncAction.executeNextPhase: every shard
                // failed
                return Err(all_shards_failed("query", &self.local.id, strip(&query_failures)));
            }
            // AbstractSearchAsyncAction.executeNextPhase: without partial
            // results a failed shard fails the search
            if allow_partial_search_results == Some(false) {
                return Err(partial_shards_failure("query", &self.local.id, strip(&query_failures)));
            }
            if !matches!(phase, ScrollPhase::None) || pit_run.is_some() || query_failures.iter().any(|f| own_gap(&f.3)) {
                return Err(EsException::not_supported(format!(
                    "a search that fails on {} of {} shards (partial results) is not supported yet: {}",
                    query_failures.len(),
                    total_shards,
                    first.reason
                )));
            }
        }
        // SearchPhaseController: the shards that answered go on to the
        // reduce and the fetch phase
        let answered = |s: &usize| !failed_positions.contains(s);
        let shards: Vec<(u32, usize)> = (0..shards.len()).filter(answered).map(|s| shards[s]).collect();
        let slots: Vec<usize> = (0..slots.len()).filter(answered).map(|s| slots[s]).collect();
        let metrics: Vec<Option<std::sync::Arc<ShardMetrics>>> = (0..metrics.len()).filter(answered).map(|s| metrics[s].clone()).collect();
        crate::field_usage::retain(|s| answered(&s));
        // SearchResponse.isTimedOut: any shard's query phase timed out
        let timed_out = results.iter().any(|r| r.timed_out);
        // SearchService.executeQueryPhase: the only shard of a search
        // (without knn, which takes the DFS path) fetches right after its
        // query, whether or not it has hits to fetch
        let fetch_with_query = match &phase {
            // the scroll id's type: queryAndFetch
            ScrollPhase::Round(round) => round.query_and_fetch,
            _ => total_shards == 1 && shards.len() == 1 && knn_count == 0,
        };
        if !fetch_with_query {
            crate::field_usage::next_searchers();
        }
        let record_fetch = |s: usize, took: std::time::Duration, failed: bool| {
            if let Some(m) = &metrics[s] {
                m.pre_fetch(&groups);
                m.post_fetch(&groups, took, failed);
            }
        };
        // skipped shards count as successful; RestCountAction reports none
        // skipped; the failed ones are listed (RestActions.buildBroadcastShardsHeader)
        let mut shards_json = match query_failures.len() {
            0 => format!(
                r#""_shards":{{"total":{n},"successful":{n},"skipped":{s},"failed":0}}"#,
                n = total_shards,
                s = if is_search { skipped } else { 0 }
            ),
            failed => {
                if let Some(slot) = &outer_params.wire_failures {
                    *slot.lock().unwrap() = Some(strip(&query_failures));
                }
                format!(
                    r#""_shards":{{"total":{total_shards},"successful":{},"skipped":{},"failed":{failed},"failures":[{}]}}"#,
                    total_shards - failed,
                    if is_search { skipped } else { 0 },
                    shard_failures_json(&self.local.id, strip(&query_failures))
                )
            }
        };
        // TopDocsStats: the shard counts add up; a shard terminated early
        // makes the search terminated early
        // the shard results the query phase's consumer takes
        let executed_shards = results.len();
        let total: usize = results.iter().map(|r| r.total).sum();
        let terminated: Option<bool> = results.iter().filter_map(|r| r.terminated_early).reduce(|a, b| a || b);
        if !is_search {
            // RestCountAction: terminated_early with terminate_after (the
            // count-only consumer's, false unless a shard terminated)
            let terminated_json = match request.url_terminate_after.unwrap_or(0) {
                0 => String::new(),
                _ if shards.is_empty() => r#""terminated_early":null,"#.to_string(),
                _ => format!(r#""terminated_early":{},"#, terminated.unwrap_or(false)),
            };
            if fetch_with_query {
                record_fetch(0, std::time::Duration::ZERO, false);
            }
            return Ok(Response::json(200, format!(r#"{{{terminated_json}"count":{total},{shards_json}}}"#)));
        }

        let sorts: Vec<&ShardSort> = shards.iter().filter_map(|&(_, t)| tr(t).sort.as_ref()).collect();
        // FetchSearchPhase.getLastEmittedDocPerShard: each shard's last doc
        // in the returned window
        let mut emitted: Vec<Option<LastEmitted>> = vec![None; shards.len()];
        let collapse_plan = shards.first().and_then(|&(_, t)| tr(t).collapse.as_ref());
        let relevance = ShardSort::relevance();
        let (window, max_score) = if collapse_plan.is_some() {
            // TopFieldGroups.merge (relevance when the request does not
            // sort), then getHits: a sort on the score alone is no sort by
            // field (the hit's score is the group doc's)
            let sorts: Vec<&ShardSort> = shards.iter().map(|&(_, t)| tr(t).sort.as_ref().unwrap_or(&relevance)).collect();
            let mut keys: HashMap<(usize, i32), crate::collapse::GroupKey> = HashMap::new();
            let shard_hits: Vec<Vec<SortedHit>> = results
                .iter_mut()
                .enumerate()
                .map(|(i, r)| {
                    for (h, k) in r.sorted.iter().zip(std::mem::take(&mut r.groups)) {
                        keys.insert((i, h.doc), k);
                    }
                    std::mem::take(&mut r.sorted)
                })
                .collect();
            let merged = sort::merge_all(&sorts, shard_hits)?;
            let merged = crate::collapse::dedup_window(merged, |i, h| keys[&(i, h.doc)].clone(), from, size);
            // the query phase of a node that joined this one (a search of
            // one shard) takes the shard's groups
            if let Some(slot) = &outer_params.wire_groups {
                *slot.lock().unwrap() = Some(crate::collapse::WireGroups {
                    sorted: sort::WireSorted { sort: sorts[0].clone(), hits: merged.iter().map(|(_, h)| h.clone()).collect() },
                    keys: merged.iter().map(|(i, h)| keys[&(*i, h.doc)].clone()).collect(),
                    by_request_sort: tr(shards[0].1).sort.is_some(),
                });
            }
            let formats = sorts.last().expect("a shard");
            let by_field = !(sorts[0].fields.len() == 1 && sorts[0].fields[0].ty == sort::SortType::Score);
            let score_index = sorts[0].score_index();
            let track_scores = tr(shards[0].1).track_scores;
            let window: Vec<WindowHit> = merged
                .into_iter()
                .map(|(shard, h)| {
                    let score = match score_index {
                        Some(j) => match h.values[j] {
                            SortValue::Float(f) => Some(f),
                            _ => None,
                        },
                        None => track_scores.then_some(h.score),
                    };
                    let sort = if by_field { Some(sort::render(&h.values, formats)?) } else { None };
                    Ok(WindowHit { shard, doc: h.doc, score, sort })
                })
                .collect::<Result<_, EsException>>()?;
            // the shards' max scores (none without hits to collect)
            let max_score = if size == 0 { None } else { results.iter().filter_map(|r| r.max_score).reduce(f32::max) };
            (window, max_score)
        } else if !sorts.is_empty() {
            // mergeTopDocs by the sort values, then getHits: the score is
            // the _score entry's value, else the query's with track_scores
            let track_scores = tr(shards[0].1).track_scores;
            let shard_hits: Vec<Vec<SortedHit>> = results.iter_mut().map(|r| std::mem::take(&mut r.sorted)).collect();
            let merged = sort::merge(&sorts, shard_hits, from, size)?;
            // the query phase of a node that joined this one (a search of
            // one shard) takes the shard's sort and its hits' sort values
            if let Some(slot) = &outer_params.wire_sort {
                *slot.lock().unwrap() = Some(sort::WireSorted { sort: sorts[0].clone(), hits: merged.iter().map(|(_, h)| h.clone()).collect() });
            }
            if is_scroll {
                for (shard, h) in &merged {
                    emitted[*shard] = Some(LastEmitted::Fields { doc: h.doc, values: h.values.clone() });
                }
            }
            let formats = sorts.last().expect("a sorted shard");
            let score_index = sorts[0].score_index();
            let window: Vec<WindowHit> = merged
                .into_iter()
                .map(|(shard, h)| {
                    let score = match score_index {
                        Some(j) => match h.values[j] {
                            SortValue::Float(f) => Some(f),
                            _ => None,
                        },
                        None => track_scores.then_some(h.score),
                    };
                    Ok(WindowHit { shard, doc: h.doc, score, sort: Some(sort::render(&h.values, formats)?) })
                })
                .collect::<Result<_, EsException>>()?;
            // QueryPhase: a sorted search tracks the best score only with track_scores
            let max_score = if size == 0 || !track_scores {
                None
            } else {
                results.iter().filter_map(|r| r.max_score).reduce(f32::max)
            };
            (window, max_score)
        } else {
            // mergeTopDocs: score desc, then shard index, then doc
            let mut merged: Vec<(f32, usize, i32)> =
                results.iter().enumerate().flat_map(|(i, r)| r.hits.iter().map(move |h| (h.score, i, h.doc))).collect();
            merged.sort_by(|a, b| {
                b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
            });
            // AbstractSearchAsyncAction answers a search of no shard with
            // SearchHits.EMPTY_WITH_TOTAL_HITS (max_score 0); otherwise the
            // best shard score, none when no hit is collected
            let max_score = if shards.is_empty() {
                Some(0.0)
            } else if size == 0 {
                None
            } else if is_scroll {
                // the shards' best scores (a round's window starts past them)
                results.iter().filter_map(|r| r.max_score).reduce(f32::max)
            } else {
                merged.first().map(|m| m.0)
            };
            let window: Vec<WindowHit> = merged
                .iter()
                .skip(from)
                .take(size)
                .map(|&(score, shard, doc)| WindowHit { shard, doc, score: Some(score), sort: None })
                .collect();
            if is_scroll {
                for w in &window {
                    emitted[w.shard] = Some(LastEmitted::Score { doc: w.doc, score: w.score.expect("a scored hit") });
                }
            }
            (window, max_score)
        };
        // the query phase of a node that joined this one (a search of one
        // shard) numbers the hits by their Lucene doc ids
        if let Some(slot) = &outer_params.wire_docs {
            *slot.lock().unwrap() = Some(window.iter().map(|w| w.doc).collect());
        }

        // FetchContext.docValuesContext: a collapse fetches the doc values
        // of its field (unless they are asked for by that name)
        let docvalue_fields = match collapse_plan {
            Some(plan) => {
                let mut fields = docvalue_fields.unwrap_or_default();
                if !fields.iter().any(|f| f.field == plan.field) {
                    fields.push(FieldAndFormat { field: plan.field.clone(), format: None, include_unmapped: None });
                }
                Some(fields)
            }
            None => docvalue_fields,
        };
        // the fetch phase: the window's stored _id / _routing / _source,
        // the _ignored doc values and the requested fields
        let mut stored: HashMap<(usize, usize), LeafFetch> = HashMap::new();
        let mut plans: HashMap<usize, FetchPlan> = HashMap::new();
        // HighlightPhase's processor on each index, with the query it reads;
        // the segment matches of the queries' other fields, per shard
        let mut highlight_plans: HashMap<usize, (crate::highlight::HighlightPlan, crate::highlight::HighlightQuery)> =
            HashMap::new();
        let mut highlight_caches: HashMap<usize, core_codec_lucene::matches::SegmentDocsCache> = HashMap::new();
        let mut hit_json = Vec::new();
        // FetchSearchPhase: a shard's fetch fails as a whole, the failure of
        // its first document (FetchPhase reads them in doc id order)
        let mut fetch_failures: std::collections::BTreeMap<usize, (i32, EsException)> = Default::default();
        let mut inner_state = InnerHitsState::default();
        // a search of one shard fetches with its query (SearchService:
        // numberOfShards == 1, never with knn, which forces
        // DFS_QUERY_THEN_FETCH); otherwise the fetch phase runs on its own
        // and, chunked (search.fetch_phase_chunked_enabled, true by
        // default), sends its hits to the coordinating code serialized
        // (a scroll fetches classically: SearchTransportService refuses the
        // chunked fetch to it)
        let serialized = !is_scroll && (total_shards > 1 || body_has_knn(&request.body));
        // SearchPhaseController.sortDocs: the top docs, then the reduced
        // completion suggestions' options (ordered by suggestion name)
        let reduced_suggest = if has_suggest && !results.is_empty() {
            Some(crate::suggest::reduce(results.iter_mut().map(|r| std::mem::take(&mut r.suggest)).collect())?)
        } else {
            None
        };
        let mut window_len = window.len();
        let mut window = window;
        if let Some(reduced) = &reduced_suggest {
            for o in reduced.iter().flat_map(|r| r.hit_options()) {
                window.push(WindowHit { shard: o.shard, doc: o.doc, score: Some(o.score), sort: None });
            }
        }
        // RestSearchAction.serializationParams, on the request's source (a
        // scroll round's action sets none)
        let seq_no_render = is_search
            && !continuing
            && outer_params.seq_no_render.unwrap_or_else(|| shards.first().is_some_and(|s| tr(s.1).seq_no));
        // FetchSearchPhase fetches from the shards with hits in the window
        let mut fetch_took: Vec<Option<std::time::Duration>> =
            vec![fetch_with_query.then_some(std::time::Duration::ZERO); shards.len()];
        // with profile: what each shard's fetch did
        let mut fetch_tally: Vec<crate::profile::FetchTally> = vec![Default::default(); shards.len()];
        for (k, w) in window.iter().enumerate() {
            let (i, doc) = (w.shard, w.doc);
            let fetch_started = Instant::now();
            // ExplainPhase (the window's hits)
            let explained = match results[i].explain.take() {
                Some(state) if k < window_len => {
                    let (query, rescored) = &state;
                    let e = crate::explain::explain_hit(
                        &mut results[i].reader,
                        query,
                        &tr(shards[i].1).kinds,
                        &tr(shards[i].1).rescore,
                        rescored,
                        doc,
                    );
                    results[i].explain = Some(state);
                    let shard = crate::explain::shard_id(&targets[shards[i].1].name, shards[i].0);
                    e.map(|e| {
                        if let Some(slot) = &outer_params.wire_explanations {
                            slot.lock().unwrap().push((k, e.clone()));
                        }
                        Some((shard, self.local.id.clone(), crate::explain::render(&e)))
                    })
                }
                state => {
                    results[i].explain = state;
                    Ok(None)
                }
            };
            let t = shards[i].1;
            let index = &targets[t].name;
            let plan = match plans.entry(t) {
                Entry::Occupied(e) => Ok(&*e.into_mut()),
                Entry::Vacant(v) => targets[t]
                    .fetch_plan(
                        fetch_source.as_ref(),
                        fetch_fields.as_deref(),
                        stored_fields.as_ref(),
                        docvalue_fields.as_deref(),
                        !tr(t).script_fields.is_empty(),
                        &tr(t).kinds,
                        !continuing,
                    )
                    .map(|p| {
                        let script_fields = tr(t).script_fields.clone();
                        let subphase_source = tr(t).highlight.is_some() || inner_hits_highlight(&tr(t).inner_hits);
                        &*v.insert(FetchPlan { version: tr(t).version, seq_no: tr(t).seq_no, script_fields, subphase_source, ..p })
                    })
                    .map_err(|e| shard_exception_of(e, &targets[t])),
            };
            let matched = matched_queries(&results[i], doc, named_queries_score);
            let percolate = results[i].percolate.clone();
            let highlight = match (&tr(t).highlight, highlight_plans.entry(t)) {
                (None, _) => Ok(None),
                (Some(_), Entry::Occupied(e)) => Ok(Some(&*e.into_mut())),
                (Some(ctx), Entry::Vacant(v)) => match targets[t].mapping() {
                    Some(mapping) => crate::highlight::plan(ctx, &mapping, index, &tr(t).kinds)
                        .map(|p| Some(&*v.insert((p, tr(t).highlight_query())))),
                    None => Err(EsException::not_supported("highlighting an index given by its directory is not supported yet")),
                },
            };
            let cache = highlight_caches.entry(i).or_default();
            let translated = tr(t);
            let hit = explained.and_then(|explained| plan.map(|plan| (plan, explained))).and_then(|(plan, explained)| {
                let extra = HitExtras {
                    sort_values: w.sort.as_deref(),
                    matched: matched.as_deref(),
                    percolate: &percolate,
                    explanation: explained.as_ref(),
                    target: outer_params
                        .shard_targets
                        .then(|| (crate::explain::shard_id(&targets[shards[i].1].name, shards[i].0), self.local.id.as_str())),
                    serialized,
                    empty_fields: outer_params.shard_targets,
                };
                let highlight = highlight?.map(|(p, q)| (p, q, cache));
                let result = &mut results[i];
                let inner = InnerHitsCx {
                    plans: &translated.inner_hits,
                    knn_exact: &translated.knn_exact,
                    knn_in_query: translated.knn_in_query,
                    named_defs: &translated.named,
                    nested_parents: &translated.nested_parents,
                    named: &result.named,
                    named_scores: named_queries_score,
                    total_as_int: total_hits_as_int,
                    serialized,
                    seq_no_render,
                    field_data: metrics[i].as_ref().map(|m| &m.field_data),
                };
                crate::field_usage::enter(i);
                fetch_hit(&mut result.reader, &mut stored, i, doc, w.score, extra, index, plan, highlight, (&inner, &mut inner_state))
            });
            if profiling {
                let tally = &mut fetch_tally[i];
                tally.hits += 1;
                tally.leaves.insert(results[i].reader.leaves.partition_point(|l| l.doc_base <= doc).saturating_sub(1));
                tally.nanos += crate::profile::elapsed_nanos(fetch_started);
            }
            let took = fetch_took[i].unwrap_or_default() + fetch_started.elapsed();
            if hit.is_err() {
                record_fetch(i, took, true);
            } else {
                fetch_took[i] = Some(took);
            }
            match hit {
                Ok(hit) => hit_json.push(hit),
                Err(e) => {
                    match fetch_failures.entry(i) {
                        std::collections::btree_map::Entry::Occupied(mut o) if doc < o.get().0 => *o.get_mut() = (doc, e),
                        std::collections::btree_map::Entry::Occupied(_) => {}
                        std::collections::btree_map::Entry::Vacant(v) => {
                            v.insert((doc, e));
                        }
                    }
                    hit_json.push(String::new());
                }
            }
        }
        if !fetch_failures.is_empty() {
            if !query_failures.is_empty() {
                return Err(EsException::not_supported(format!(
                    "a search that fails on shards in both its query and its fetch phase (partial results) is not supported yet: {}",
                    fetch_failures.values().next().expect("a failure").1.reason
                )));
            }
            let failed = fetch_failures.len();
            let failed_shards: Vec<usize> = fetch_failures.keys().copied().collect();
            let mut failures: Vec<(u32, String, EsException)> = fetch_failures
                .into_iter()
                .map(|(i, (_, e))| (shards[i].0, targets[shards[i].1].name.clone(), e))
                .collect();
            if total_shards == 1 {
                // a search of one shard fetches with its query phase
                // (SearchService.executeQueryPhase: query and fetch)
                return Err(all_shards_failed("query", &self.local.id, failures));
            } else if shards.len() == 1 {
                // the shard failed: its cause alone (DIVERGENCES D-0001)
                return Err(failures.remove(0).2);
            } else if failed == total_shards {
                // AbstractSearchAsyncAction.executeNextPhase: no shard left
                // successful once the fetch phase is done
                return Err(all_shards_failed("fetch", &self.local.id, failures));
            } else if allow_partial_search_results == Some(false) {
                // AbstractSearchAsyncAction.executeNextPhase: without
                // partial results a failed shard fails the search
                return Err(partial_shards_failure("fetch", &self.local.id, failures));
            } else if window[window_len..].iter().any(|w| failed_shards.contains(&w.shard)) {
                return Err(EsException::not_supported(format!(
                    "a search whose fetch phase fails on a shard with completion suggestion options (partial results) is not supported yet: {}",
                    failures[0].2.reason
                )));
            }
            // SearchPhaseController.getHits: the hits of a shard whose fetch
            // failed are left out; the shard is a failure of the response
            // (RestActions.buildBroadcastShardsHeader, the failures grouped)
            let dropped_in_window = window.iter().take(window_len).filter(|w| failed_shards.contains(&w.shard)).count();
            hit_json = hit_json.into_iter().zip(window.iter()).filter(|(_, w)| !failed_shards.contains(&w.shard)).map(|(h, _)| h).collect();
            window_len -= dropped_in_window;
            if let Some(slot) = &outer_params.wire_failures {
                *slot.lock().unwrap() = Some(failures.clone());
            }
            shards_json = format!(
                r#""_shards":{{"total":{total_shards},"successful":{},"skipped":{},"failed":{failed},"failures":[{}]}}"#,
                total_shards - failed,
                if is_search { skipped } else { 0 },
                shard_failures_json(&self.local.id, failures)
            );
        }

        for (s, took) in fetch_took.into_iter().enumerate() {
            if let Some(took) = took {
                record_fetch(s, took, false);
            }
        }
        let option_hits = hit_json.split_off(window_len);

        // ExpandSearchPhase: each hit's group searched once per inner hits
        // definition, the hits set as the hit's inner hits
        if let Some(plan) = collapse_plan.filter(|p| !p.inner_hits.is_empty() && !hit_json.is_empty()) {
            if pit_run.is_some() {
                return Err(EsException::not_supported(
                    "the [inner_hits] of a [collapse] over a point in time are not supported yet",
                ));
            }
            let query = original_query(&request)?;
            let post_filter = body_member(&request, "post_filter")?;
            for hit in hit_json.iter_mut() {
                // SearchHit.field(collapse field).getValue()
                let value = serde_json::from_str::<Value>(hit)
                    .ok()
                    .and_then(|h| h.get("fields")?.get(&plan.field)?.get(0).cloned());
                let mut by_name: JavaHashMap<String> = JavaHashMap::with_expected_size(plan.inner_hits.len());
                for o in &plan.inner_hits {
                    let body = crate::collapse::group_body(&plan.field, value.as_ref(), query.as_deref(), post_filter.as_deref(), o);
                    let params = crate::search_params::group_search_params(&outer_params, body.into_bytes(), seq_no_render)?;
                    let group = self.run_search(req, true, index.clone(), params, Instant::now(), ScrollPhase::None)?;
                    let hits = crate::collapse::members(&group.body)
                        .into_iter()
                        .find(|(k, _, _)| k == "hits")
                        .map(|(_, _, v)| group.body[v].to_string())
                        .expect("a search response's hits");
                    by_name.put(o.name.as_deref().expect("a named definition"), format!(r#"{{"hits":{hits}}}"#));
                }
                *hit = crate::collapse::set_inner_hits(hit, &by_name);
            }
        }

        // FetchLookupFieldsPhase (after ExpandSearchPhase): the lookups of
        // the hits' lookup fields, each a search of its own
        let lookup_names: std::collections::BTreeSet<String> = plans
            .values()
            .filter_map(|p| p.fields.as_ref())
            .flat_map(|f| f.lookup_fields().into_iter().map(str::to_string))
            .collect();
        crate::lookup_fields::resolve(&mut hit_json, &lookup_names, |l| {
            let params = crate::search_params::compound_search_params(l.search_body().into_bytes())?;
            self.run_search(req, true, Some(l.index.clone()), params, Instant::now(), ScrollPhase::None).map(|r| r.body)
        })?;

        // the scroll's contexts keep the readers and the last emitted docs
        let take_reader = |r: &mut ShardResult| std::mem::replace(&mut r.reader, IndexReader { leaves: Vec::new(), keep_alive: None, statistics: Default::default(), similarity: None });
        let scroll_json = match &mut phase {
            // SearchResponse: the point in time's id follows the scroll id
            ScrollPhase::None => match pit_run.as_mut() {
                Some(run) => {
                    for (s, r) in results.iter_mut().enumerate() {
                        run.contexts[slots[s]].1.reader = Some(take_reader(r));
                    }
                    // a point in time a compound retriever opened is not
                    // the response's (its keep alive is -1)
                    if hide_pit_id {
                        String::new()
                    } else {
                        format!(r#""pit_id":"{}","#, run.spec.encoded())
                    }
                }
                None => String::new(),
            },
            ScrollPhase::Open(keep_alive) => {
                let search = Arc::new(ScrollSearch {
                    params: stored_params.take().expect("the opening request"),
                    targets: targets
                        .iter()
                        .map(|t| ScrollTarget {
                            name: t.name.clone(),
                            filtering: t.filtering.clone(),
                            routing: t.routing.clone(),
                            service: match &t.source {
                                Resolved::Managed(svc) => Some(Arc::downgrade(svc)),
                                Resolved::Static(_) => None,
                            },
                        })
                        .collect(),
                    num_shards,
                });
                let now = Instant::now();
                let contexts: Vec<ShardScroll> = results
                    .iter_mut()
                    .zip(&shards)
                    .enumerate()
                    .map(|(s, (r, &(shard, t)))| ShardScroll {
                        search: search.clone(),
                        target: t,
                        shard,
                        slot: slots[s],
                        reader: Some(take_reader(r)),
                        metrics: metrics[s].clone(),
                        keep_alive_ms: *keep_alive,
                        last_access: now,
                        started: now,
                        last_emitted: emitted[s].take(),
                        coordinated: None,
                    })
                    .collect();
                let ids = match reservation.take() {
                    Some(reservation) => self.scrolls.register(reservation, contexts),
                    None => Vec::new(),
                };
                if let Some(opened) = opened.take() {
                    opened.disarm();
                }
                let node_ids: Vec<crate::scroll::ContextIdForNode> = ids
                    .into_iter()
                    .map(|id| crate::scroll::ContextIdForNode {
                        session_id: self.scrolls.session_id().to_string(),
                        id,
                        node: self.local.id.clone(),
                    })
                    .collect();
                format!(r#""_scroll_id":"{}","#, crate::scroll::build_scroll_id(total_shards > 1, &node_ids))
            }
            ScrollPhase::Round(round) => {
                for (s, r) in results.iter_mut().enumerate() {
                    let ctx = &mut round.contexts[s].1;
                    ctx.reader = Some(take_reader(r));
                    if let Some(e) = emitted[s].take() {
                        ctx.last_emitted = Some(e);
                    }
                }
                round.scroll_id.as_ref().map(|id| format!(r#""_scroll_id":"{id}","#)).unwrap_or_default()
            }
        };

        let total_hits = TotalHitsOptions {
            up_to: track_total_hits_up_to.unwrap_or(DEFAULT_TRACK_TOTAL_HITS_UP_TO),
            as_int: total_hits_as_int,
        };
        // SearchPhaseController.merge: when every shard was skipped, the
        // reduced query phase is empty and the hits are
        // SearchHits.EMPTY_WITH_TOTAL_HITS, whatever the tracking
        let total_json = if shards.is_empty() && skipped > 0 {
            TotalHitsOptions { up_to: TRACK_TOTAL_HITS_ACCURATE, ..total_hits }.render(0)
        } else {
            total_hits.render(total)
        };
        // SearchPhaseController.newSearchPhaseResults: a request that only
        // wants an accurate count (size 0, no aggregations, no suggest, no
        // knn section, no profile; rank is not served here) is reduced by
        // CountOnlyQueryPhaseResultConsumer, whose terminatedEarly is always
        // set; a search of no shard has no consumer
        let count_only = !shards.is_empty()
            && size == 0
            && !aggs_requested
            && !has_suggest
            && knn_count == 0
            && !profiling
            && total_hits.up_to == TRACK_TOTAL_HITS_ACCURATE;
        let terminated_early = match (count_only, terminated) {
            (true, t) => format!(r#""terminated_early":{},"#, t.unwrap_or(false)),
            (false, Some(t)) => format!(r#""terminated_early":{t},"#),
            (false, None) => String::new(),
        };
        // typed_keys is read when the first aggregation or suggestion is
        // rendered
        let renders_typed = !(specs.is_empty() || results.is_empty()) || reduced_suggest.is_some();
        let typed_keys = renders_typed && crate::rest::value_as_bool(typed_keys_param.as_deref(), false)?;
        // SearchResponse's profile: each shard's (FetchPhase profiles a
        // shard with hits to fetch), the request as given
        let profile_json = if profiling {
            let shard_profiles: Vec<crate::profile::ShardProfile> = results
                .iter_mut()
                .enumerate()
                .filter_map(|(s, r)| {
                    let p = r.profile.take()?;
                    let t = shards[s].1;
                    let fetch = (fetch_tally[s].hits > 0)
                        .then(|| plans.get(&t).map(|plan| crate::profile::fetch_result(&plan.profile_shape(tr(t)), &fetch_tally[s])))
                        .flatten();
                    Some(crate::profile::ShardProfile {
                        node_id: self.local.id.clone(),
                        index: targets[t].name.clone(),
                        shard_id: shards[s].0 as i32,
                        dfs: p.dfs,
                        searches: p.searches,
                        aggregations: p.aggregations,
                        rescore: p.rescore,
                        fetch,
                    })
                })
                .collect();
            let source = profile_source(&request.body);
            let mut out = String::from(",");
            crate::profile::render_profile(&shard_profiles, source.as_deref(), Some(&profile_indices), req.human(), &mut out);
            out
        } else {
            String::new()
        };
        let aggs_json = if specs.is_empty() || results.is_empty() {
            None
        } else if let Some(slot) = &outer_params.wire_aggs {
            // a joined node's query phase: the shard's results go back
            // unreduced, the node reducing them with its other shards'
            let mut shard_aggs = results.into_iter().map(|r| r.aggs.expect("collected"));
            *slot.lock().unwrap() = shard_aggs.next();
            None
        } else {
            let shard_aggs: Vec<Vec<ShardAgg>> = results.into_iter().map(|r| r.aggs.expect("collected")).collect();
            match crate::aggs::reduce(specs, &agg_tree.pipes, &shard_aggs, typed_keys) {
                Ok(json) => Some(json),
                // the response's encoding throws: the HTTP layer closes
                // the connection without a reply
                Err(e) if e.kind == crate::aggs::reduced::RENDER_FAILED => return Ok(Response::close_without_reply()),
                Err(e) => return Err(dsl_exception(e)),
            }
        };
        // QueryPhaseResultConsumer: the partial reduces of an opening
        // search's shard results, plus the final one (a scroll round
        // reduces once); SearchResponse renders a count other than 1
        let num_reduce_phases = match (&phase, is_search) {
            (ScrollPhase::Round(_), _) | (_, false) => 1,
            _ => {
                let batched = batched_reduce_size.unwrap_or(DEFAULT_BATCHED_REDUCE_SIZE) as usize;
                let batch = if aggs_requested || size != 0 { batched.min(total_shards) } else { total_shards };
                reduce_phases(executed_shards, batch)
            }
        };
        let num_reduce_phases =
            if num_reduce_phases == 1 { String::new() } else { format!(r#""num_reduce_phases":{num_reduce_phases},"#) };
        let took = started.elapsed().as_millis();
        Ok(Response::json(
            200,
            format!(
                r#"{{{scroll_json}"took":{took},"timed_out":{timed_out},{terminated_early}{num_reduce_phases}{shards_json},"hits":{{{total_json}"max_score":{},"hits":[{}]}}{}{}{profile_json}}}"#,
                max_score.map(es_data::java_fmt::json_float).unwrap_or_else(|| "null".into()),
                hit_json.join(","),
                aggs_json.map(|a| format!(r#","aggregations":{a}"#)).unwrap_or_default(),
                reduced_suggest.map(|r| format!(",{}", crate::suggest::render(&r, &option_hits, typed_keys))).unwrap_or_default()
            ),
        ))
    }

    /// TransportSearchAction's resolution: the concrete indices of the
    /// expressions (search's default indices options; none = all), with
    /// the aliases whose filters apply (buildIndexAliasFilter) and the
    /// routing values of each (resolveSearchRouting).
    /// TransportSearchAction.resolveIndexBoosts: each indices_boost entry's
    /// expression resolved to concrete indices with the request's indices
    /// options; an index keeps the boost of the first entry reaching it.
    /// The nodes that joined this one a `_only_nodes:` or `_prefer_nodes:`
    /// preference (its last part) picks over this node: `_only_nodes:`
    /// those its selectors resolve to when they leave this node out,
    /// `_prefer_nodes:` those it names by id when it does not name this
    /// node
    fn preferred_elsewhere(&self, preference: Option<&str>) -> Result<Elsewhere, EsException> {
        let Some(last) = preference.and_then(|p| p.rsplit('|').next()) else { return Ok(Elsewhere::None) };
        if let Some(given) = last.strip_prefix("_only_nodes:") {
            let followers = crate::node_fanout::followers(self);
            let nodes: Vec<es_transport::discovery::DiscoveryNode> = followers.iter().map(|(n, _)| n.clone()).collect();
            let attributes: Vec<String> = given.split(',').map(str::to_string).collect();
            let (local, others) = crate::nodes_info::resolve_cluster_nodes(&self.local, &nodes, &attributes)?;
            if local {
                return Ok(Elsewhere::None);
            }
            return Ok(Elsewhere::Only(followers.into_iter().zip(others).filter(|(_, s)| *s).map(|(f, _)| f).collect()));
        }
        if let Some(given) = last.strip_prefix("_prefer_nodes:") {
            let ids: Vec<&str> = given.split(',').collect();
            if ids.contains(&self.local.id.as_str()) {
                return Ok(Elsewhere::None);
            }
            return Ok(Elsewhere::Prefer(crate::node_fanout::followers(self).into_iter().filter(|(n, _)| ids.contains(&n.id.as_str())).collect()));
        }
        Ok(Elsewhere::None)
    }

    /// The copy of a shard a search goes to (OperationRouting's
    /// preferenceActiveShardIterator, then the first copy): none when the
    /// preference drops the shard (`_shards:`), this node's, or one on a
    /// joined node the preference picks over this node's (`_only_nodes:`
    /// selecting no copy here, `_prefer_nodes:` not naming this node; the
    /// active copies first, then the initializing ones)
    fn copy_choice(
        &self,
        elsewhere: &Elsewhere,
        preference: Option<&str>,
        target: &Target<'_>,
        s: u32,
    ) -> Result<Option<Option<crate::node_fanout::Follower>>, EsException> {
        let selects = |ids: &[String]| crate::nodes_info::resolve_nodes(&self.local, ids);
        let kept = crate::search_shards::preferred(preference, &target.name, s, &selects);
        let picks = match (elsewhere, &kept) {
            (Elsewhere::Only(_), Err(_)) => true,
            (Elsewhere::Prefer(_), Ok(true)) => true,
            _ => false,
        };
        if let (true, Resolved::Managed(svc)) = (picks, &target.source) {
            let copies = svc.replica_copies();
            let mut held: Vec<&es_index::indices::AssignedReplica> =
                copies.get(s as usize).into_iter().flatten().filter_map(es_index::indices::ReplicaCopy::assigned).collect();
            held.sort_by_key(|a| !a.started);
            if let Some(holder) = held.iter().find_map(|a| elsewhere.nodes().iter().find(|(n, _)| n.id == a.node_id)) {
                return Ok(Some(Some(holder.clone())));
            }
        }
        Ok(kept?.then_some(None))
    }

    /// A search over a point in time whose contexts include some on nodes
    /// that joined this one (getLocalShardsIteratorFromPointInTime: each
    /// shard searched on the node its context is on), coordinated over
    /// them; none when every context is this node's, or one cannot be
    /// reached (the search over this node's contexts fails it)
    #[allow(clippy::too_many_arguments)]
    fn pit_on_copies(
        &self,
        req: &RestRequest,
        is_search: bool,
        params: &SearchParams,
        body: &[u8],
        spec: crate::pit::PitSpec,
        allow_partial: Option<bool>,
        started: Instant,
        dfs_requested: bool,
    ) -> Result<Option<Response>, EsException> {
        let entries = crate::pit::decode_id(&spec.id)?;
        let followers = crate::node_fanout::followers(self);
        let mut joined = false;
        for e in &entries {
            let Some(node) = &e.node else { return Ok(None) };
            if e.context.is_none() || e.cluster_alias.as_deref().is_some_and(|a| !a.is_empty()) {
                return Ok(None);
            }
            if *node == self.local.id {
                continue;
            }
            if !followers.iter().any(|(n, _)| n.id == *node) {
                return Ok(None);
            }
            joined = true;
        }
        if !joined || spec.slice.is_some() {
            return Ok(None);
        }
        let project = match &self.indices {
            Some(_) => {
                let mut project = Project::from_node(self)?;
                project.system_access = req.origin.is_some();
                Some(project)
            }
            None => None,
        };
        // each index of the id, present as it was when the point in time
        // opened
        let mut targets: Vec<Target> = Vec::new();
        for e in &entries {
            if targets.iter().any(|t| t.name == e.index) {
                continue;
            }
            let Some(source) = self.resolve(&e.index) else { return Ok(None) };
            let target = Target { name: e.index.clone(), source, filtering: None, routing: None, client: self.this.client(), force_synthetic: params.force_synthetic_source };
            if target.uuid() != e.uuid {
                return Ok(None);
            }
            targets.push(target);
        }
        // the shards in ShardId order: shard number, index name, uuid
        let mut order: Vec<&crate::pit::PitShard> = entries.iter().collect();
        order.sort_by(|a, b| a.shard.cmp(&b.shard).then_with(|| a.index.cmp(&b.index)).then_with(|| a.uuid.cmp(&b.uuid)));
        let mut shards: Vec<(u32, usize)> = Vec::with_capacity(order.len());
        let mut chosen: Vec<((u32, usize), crate::node_fanout::Follower)> = Vec::new();
        let mut contexts = Vec::with_capacity(order.len());
        for e in order {
            let t = targets.iter().position(|t| t.name == e.index).expect("each index resolved");
            shards.push((e.shard, t));
            if let Some(f) = followers.iter().find(|(n, _)| Some(&n.id) == e.node.as_ref()) {
                chosen.push(((e.shard, t), f.clone()));
            }
            let c = e.context.as_ref().expect("checked");
            contexts.push(Some(es_transport::search_phases::ContextId { id: c.id, session_id: c.session_id.clone(), searcher_id: c.searcher_id.clone() }));
        }
        let boosts = if is_search {
            let options = params.indices_options.unwrap_or(IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED);
            self.resolve_index_boosts(body, project.as_ref(), options)?
        } else {
            HashMap::new()
        };
        // SearchContextId.getActualIndices: the indices, sorted
        let mut actual: Vec<String> = targets.iter().map(|t| t.name.clone()).collect();
        actual.sort();
        let id = crate::pit::PitSpec { id: spec.id.clone(), keep_alive_ms: None, slice: None }.encoded();
        // a compound retriever's searches (its rank documents, its inner
        // hits left out, its point in time's id hidden)
        if params.rank_docs.is_some() || params.skip_inner_hits || params.hide_pit_id {
            return Err(EsException::not_supported(
                "a compound retriever over a point in time with contexts on other nodes is not supported yet",
            ));
        }
        let dfs = dfs_requested && shards.len() > 1;
        if dfs {
            return Err(EsException::not_supported(
                "a dfs_query_then_fetch search over a point in time with contexts on other nodes is not supported yet",
            ));
        }
        self.coordinate_on_copies(req, is_search, None, params, project.as_ref(), &targets, &shards, chosen, &boosts, actual, allow_partial, started, None, Some((id, contexts)), dfs)
            .map(Some)
    }

    /// A search with a shard whose chosen copy is on a node that joined
    /// this one: coordinated over the shards' copies (search_coordinator.rs)
    #[allow(clippy::too_many_arguments)]
    fn coordinate_on_copies(
        &self,
        req: &RestRequest,
        is_search: bool,
        index: Option<String>,
        params: &SearchParams,
        project: Option<&Project>,
        targets: &[Target<'_>],
        shards: &[(u32, usize)],
        chosen: Vec<((u32, usize), crate::node_fanout::Follower)>,
        boosts: &HashMap<String, f32>,
        original_indices: Vec<String>,
        allow_partial: Option<bool>,
        started: Instant,
        scroll: Option<i64>,
        pit: Option<(String, Vec<Option<es_transport::search_phases::ContextId>>)>,
        dfs: bool,
    ) -> Result<Response, EsException> {
        // IndicesService.buildAliasFilter: the filters of the aliases each
        // index was reached through, one as it is, more as a bool query's
        // should clauses
        let mut alias_filters: Vec<Option<es_transport::search_phases::AliasFilter>> = Vec::with_capacity(targets.len());
        for t in targets {
            let filter = match (project, &t.filtering) {
                (Some(project), Some(aliases)) => {
                    let filter = match crate::aliases::alias_filter_sources(project, &t.name, aliases)? {
                        Some(mut list) if list.len() == 1 => Some(crate::ccs::query_of(&list.pop().expect("one"))?),
                        Some(list) => Some(crate::ccs::query_of(&serde_json::json!({"bool": {"should": list}}))?),
                        None => None,
                    };
                    Some(es_transport::search_phases::AliasFilter { aliases: aliases.clone(), filter })
                }
                _ => None,
            };
            alias_filters.push(filter);
        }
        let list = shards
            .iter()
            .map(|&(s, t)| crate::search_coordinator::CoordinatedShard {
                index: targets[t].name.clone(),
                uuid: targets[t].uuid(),
                shard: s,
                index_shards: targets[t].number_of_shards(),
                boost: boosts.get(&targets[t].name).copied().unwrap_or(1.0),
                alias_filter: alias_filters[t].clone(),
                on: chosen.iter().find(|(k, _)| *k == (s, t)).map(|(_, f)| f.clone()),
                pit_context: None,
            })
            .collect::<Vec<_>>();
        let (pit_id, list) = match pit {
            Some((id, contexts)) => {
                let list = list.into_iter().zip(contexts).map(|(s, c)| crate::search_coordinator::CoordinatedShard { pit_context: c, ..s }).collect();
                (Some(id), list)
            }
            None => (None, list),
        };
        // ExpandSearchPhase: each hit's group searched once per inner hits
        // definition (the request copied: its indices and preference), the
        // hits set as the hit's inner hits
        let collapse = match body_member_of(&params.body, "collapse")? {
            Some(json) => Some(crate::collapse::parse(&body_node(json.as_bytes()).map_err(dsl_exception)?)?),
            None => None,
        };
        let mut expand = |hits: &mut Vec<String>, seq_no_render: bool| -> Result<(), EsException> {
            let Some(spec) = collapse.as_ref().filter(|c| !c.inner_hits.is_empty()) else { return Ok(()) };
            if pit_id.is_some() {
                return Err(EsException::not_supported("the [inner_hits] of a [collapse] over a point in time are not supported yet"));
            }
            let field = spec.field.as_deref().unwrap_or_default();
            let query = body_member_of(&params.body, "query")?;
            let post_filter = body_member_of(&params.body, "post_filter")?;
            for hit in hits.iter_mut() {
                // SearchHit.field(collapse field).getValue()
                let value = serde_json::from_str::<Value>(hit).ok().and_then(|h| h.get("fields")?.get(field)?.get(0).cloned());
                let mut by_name: JavaHashMap<String> = JavaHashMap::with_expected_size(spec.inner_hits.len());
                for o in &spec.inner_hits {
                    let body = crate::collapse::group_body(field, value.as_ref(), query.as_deref(), post_filter.as_deref(), o);
                    let group_params = crate::search_params::group_search_params(params, body.into_bytes(), seq_no_render)?;
                    let group = self.run_search(req, true, index.clone(), group_params, Instant::now(), ScrollPhase::None)?;
                    let hits = crate::collapse::members(&group.body)
                        .into_iter()
                        .find(|(k, _, _)| k == "hits")
                        .map(|(_, _, v)| group.body[v].to_string())
                        .ok_or_else(|| EsException::internal("a group search's response without hits"))?;
                    by_name.put(o.name.as_deref().expect("a named definition"), format!(r#"{{"hits":{hits}}}"#));
                }
                *hit = crate::collapse::set_inner_hits(hit, &by_name);
            }
            Ok(())
        };
        crate::search_coordinator::search(self, req, params, !is_search, dfs, scroll, pit_id.clone(), original_indices, list, allow_partial.unwrap_or(true), started, &mut expand)
    }

    fn resolve_index_boosts(
        &self,
        body: &[u8],
        project: Option<&Project>,
        options: IndicesOptions,
    ) -> Result<HashMap<String, f32>, EsException> {
        let mut boosts = HashMap::new();
        if body.is_empty() {
            return Ok(boosts);
        }
        let root = body_node(body).map_err(dsl_exception)?;
        let JVal::Obj(fields) = &root.val else { return Ok(boosts) };
        let Some((_, node)) = fields.iter().find(|(k, _)| k == "indices_boost") else { return Ok(boosts) };
        for (expression, boost) in parse_index_boosts(node)? {
            let concrete = match project {
                Some(project) => concrete_index_names(project, options, true, std::slice::from_ref(&expression))?,
                // indices given as name=dir: exact names
                None if self.statics.contains_key(&expression) => vec![expression],
                None if options.ignore_unavailable => Vec::new(),
                None => return Err(EsException::index_not_found(&expression)),
            };
            for name in concrete {
                boosts.entry(name).or_insert(boost);
            }
        }
        Ok(boosts)
    }

    /// The concrete indices a search names and, for each, the shard ids
    /// its routing reaches (OperationRouting.searchShards, before the
    /// preference picks copies): what the search shards API reports.
    pub(crate) fn search_shard_ids(
        &self,
        index: Option<&str>,
        routing: Option<&str>,
        routing_from_slice: bool,
        options: IndicesOptions,
    ) -> Result<(Option<Project>, Vec<(String, Vec<u32>)>), EsException> {
        let check = SliceCheck { from_slice: routing_from_slice, request: "search shards request" };
        let (project, targets) = self.search_targets(index, routing, Some(check), options, false)?;
        let mut out = Vec::with_capacity(targets.len());
        for t in &targets {
            out.push((t.name.clone(), t.shards()?));
        }
        Ok((project, out))
    }

    /// The indices of a search resolved as its targets would be, for the
    /// failure that resolving them gives (the local part of a cross-cluster
    /// search, resolved before it starts).
    pub(crate) fn check_search_indices(
        &self,
        index: &str,
        routing: Option<&str>,
        routing_from_slice: bool,
        options: IndicesOptions,
        system_access: bool,
    ) -> Result<(), EsException> {
        let check = SliceCheck { from_slice: routing_from_slice, request: "search request" };
        self.search_targets(Some(index), routing, Some(check), options, system_access).map(|_| ())
    }

    /// The concrete indices a search reaches, each with its alias filters
    /// and routing. `slice_check`: the request's slice and routing checked
    /// against the indices (SliceIndexing
    /// .validateAndResolveSliceRoutingRequirement), for a request that
    /// makes that check.
    fn search_targets(
        &self,
        index: Option<&str>,
        routing: Option<&str>,
        slice_check: Option<SliceCheck>,
        options: IndicesOptions,
        system_access: bool,
    ) -> Result<(Option<Project>, Vec<Target<'_>>), EsException> {
        let expressions = split_string_by_comma(index.unwrap_or(""));
        if self.indices.is_none() {
            // indices given as name=dir: exact names, no aliases
            let names: Vec<String> = if expressions.is_empty() || expressions == ["_all"] {
                self.statics.iter().filter(|(_, e)| !e.hidden).map(|(n, _)| n.clone()).collect()
            } else {
                expressions
            };
            let mut targets: Vec<Target> = Vec::new();
            for name in names {
                let entry = self.statics.get(&name).ok_or_else(|| EsException::index_not_found(&name))?;
                if targets.iter().any(|t| t.name == name) {
                    continue;
                }
                let routing = routing.map(|r| split_string_by_comma(r).into_iter().collect());
                targets.push(Target { name, source: Resolved::Static(entry), filtering: None, routing, client: self.this.client(), force_synthetic: false });
            }
            return Ok((None, targets));
        }
        let mut project = Project::from_node(self)?;
        project.system_access = system_access;
        let concrete = concrete_index_names(&project, options, true, &expressions)?;
        // TransportSearchAction.validateAndResolveSearchSliceRouting (and
        // the search shards and validate query actions' checks): a routing
        // not from a slice is refused when a slice-enabled index is searched
        if let Some(check) = slice_check.filter(|_| es_data::feature_flags::slice_indexing()) {
            let any_slice_enabled = concrete.iter().any(|n| project.indices.get(n).is_some_and(|m| m.slice_enabled()));
            let target = if expressions.is_empty() { concrete.join(",") } else { expressions.join(",") };
            es_data::slice::validate_and_resolve_slice_routing_requirement(any_slice_enabled, check.from_slice, routing, check.request, &target)
                .map_err(EsException::illegal_argument)?;
        }
        let resolved = resolve_expressions(&project, &expressions)?;
        let routings = resolve_search_routing(&project, routing, &expressions)?;
        let mut targets = Vec::with_capacity(concrete.len());
        for name in concrete {
            let source = self.resolve(&name).ok_or_else(|| EsException::index_not_found(&name))?;
            let filtering = filtering_aliases(&project, &name, &resolved)?.filter(|a| !a.is_empty());
            let routing = routings.as_ref().and_then(|m| m.get(&name).cloned());
            targets.push(Target { name, source, filtering, routing, client: self.this.client(), force_synthetic: false });
        }
        Ok((Some(project), targets))
    }

    /// RestExplainAction and TransportExplainAction: why a document (by
    /// id) matches a query or not, on the shard its id routes to, with
    /// the index's alias filter; the document as a get from the searcher
    /// (not realtime) reads it.
    pub(crate) fn run_explain(&self, req: &RestRequest) -> Result<Response, EsException> {
        let index = req.param("index").unwrap_or_default();
        let id = req.param("id").unwrap_or_default();
        // validateSliceParamForExplain: one slice, the path segment's or
        // the parameter's
        if let Some(slice) = req.param(es_data::slice::FIELD_NAME).filter(|_| es_data::feature_flags::slice_indexing()) {
            if slice == es_data::slice::SLICE_ALL || es_data::slice::split_by_comma(&slice).len() != 1 {
                return Err(EsException::illegal_argument("[_slice] must be a single value for explain requests"));
            }
        }
        let (routing, routing_from_slice) = crate::documents::parse_routing_or_slice(req)?;
        let preference = req.param("preference");
        // RestActions.getQueryContent of the body (only a `query`), else
        // the query string query of `q`
        let body = crate::search_params::content_or_source_param(req)?;
        let q = if body.is_empty() && req.param("q").is_some() { crate::search_params::url_query(req)? } else { None };
        if req.param("fields").is_some() {
            return Err(EsException::illegal_argument(
                "The parameter [fields] is no longer supported, please use [stored_fields] to retrieve stored fields",
            ));
        }
        let stored_fields = req.param("stored_fields").map(|s| split_string_by_comma(&s));
        let fetch = crate::source_filter::FetchSourceContext::parse_from_rest_request(req)?;
        req.finish_prepare()?;
        let has_query = q.is_some() || !body.is_empty();
        let params = SearchParams { q, body, ..SearchParams::default() };
        let (mut request, _) = ShardRequest::of(&params, Some(&index), false, false);
        if has_query {
            if let Err(e) = request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
                if e.error_type != "query_shard_exception" {
                    return Err(e);
                }
            }
        }
        // ExplainRequest.validate
        let mut errors = Vec::new();
        if id.is_empty() {
            errors.push("id is missing".to_string());
        }
        if !has_query {
            errors.push("query is missing".to_string());
        }
        if !errors.is_empty() {
            return Err(EsException::validation(&errors));
        }
        if preference.as_deref().is_some_and(|p| p.starts_with('_')) {
            return Err(EsException::not_supported("[preference] values starting with '_' are not supported yet"));
        }
        // the single index (and its alias routing) a get by id reads
        let (svc, routing) = crate::documents::resolve_get_target(self, &index, routing)?;
        // TransportExplainAction.requireSliceRoutingWhenEnabled
        let slice_enabled = svc.mapping().slice_enabled;
        // the slice routing the shard's search filters by
        request.slice = routing.clone().filter(|_| routing_from_slice);
        crate::documents::require_slice_routing(&svc, routing_from_slice, routing.as_deref(), "explain request", &index)?;
        let options = IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED;
        let (project, targets) = self.search_targets(Some(&index), None, None, options, req.origin.is_some())?;
        let Some(target) = targets.into_iter().find(|t| t.name == svc.name()) else {
            return Err(EsException::index_not_found(svc.name()));
        };
        let shard = svc.id_shard(&id, routing.as_deref())?;
        let mut reader = target.open_reader(shard)?;
        let translated = request.translate(project.as_ref(), &target)?;
        let (query, _) = translated.shard_queries(&mut reader, &[], 0, (0, 1))?;
        // random_score functions salted with the shard that builds them
        let query = crate::function_score::salt_for_shard(&query, svc.name(), shard as i32);
        // field usage: the explanation's scored weight on the searcher
        let _field_usage = crate::field_usage::track(vec![target.metrics(shard)]);
        crate::field_usage::enter(0);
        crate::field_usage::query(&mut reader, &query, true, false, &translated.kinds);
        // Engine.Get from the searcher: the live document with the id
        // (PerThreadIDVersionAndSeqNoLookup: the last of a segment's, a
        // nested block's root following its nested documents)
        // Uid.create: on a slice-enabled index the compound of id and slice
        let term = match (slice_enabled, routing.as_deref()) {
            (true, Some(slice)) => es_data::slice::encode_compound_id(&id, slice),
            _ => es_codec::uid::encode_id(&id),
        };
        let id_query = Query::Term { field: "_id".into(), term };
        let docs = matching_docs(&mut reader, &id_query).map_err(search_failure(&id_query))?;
        let doc = reader.leaves.iter().zip(&docs).find_map(|(leaf, d)| d.last().map(|d| leaf.doc_base + d));
        let index_name = svc.name().to_string();
        let Some(doc) = doc else {
            let body = format!(r#"{{"_index":{},"_id":{},"matched":false}}"#, string(&index_name), string(&id));
            return Ok(Response::json(404, body));
        };
        let explanation = crate::explain::explain_in_searcher(&mut reader, &query, &translated.kinds, doc)?;
        let mut out = format!(
            r#"{{"_index":{},"_id":{},"matched":{},"explanation":{}"#,
            string(&index_name),
            string(&id),
            explanation.matched,
            crate::explain::render(&explanation)
        );
        // the document's GetResult, with the stored fields or the source
        // asked for
        if stored_fields.is_some() || fetch.as_ref().is_some_and(|f| f.fetch) {
            let fetch = crate::fetch_doc_fields::get_fetch_source(fetch.as_ref(), stored_fields.as_deref());
            let request = crate::synthetic_vectors::source_request(&svc.mapping(), fetch.as_ref(), false);
            let found = crate::documents::shard_get_with_source(
                &svc,
                &id,
                routing.as_deref(),
                false,
                false,
                crate::documents::MATCH_ANY,
                crate::documents::VersionType::Internal,
                stored_fields.is_some(),
                &request,
            )?;
            if let Some(g) = found {
                let fields = crate::fetch_doc_fields::get_fields(
                    &svc.mapping(),
                    stored_fields.as_deref(),
                    fetch.as_ref().is_none_or(|f| f.fetch),
                    &g.stored,
                    g.routing.as_deref(),
                    g.slice.as_deref(),
                    &g.ignored,
                )?;
                let source = crate::synthetic_vectors::get_source(&svc.mapping(), &g, fetch.as_ref())?;
                out.push_str(r#","get":"#);
                out.push_str(&crate::documents::get_result_embedded(&g, source.as_deref(), Some(&fields)));
            }
        }
        out.push('}');
        Ok(Response::json(200, out))
    }
}

/// The first target (in HashMap<Index> order: Index.hashCode is
/// 31 * name.hashCode() + uuid.hashCode()) with a READ block, as
/// ClusterBlocks.indexBlockedRaiseException reports it.
fn read_blocked(targets: &[Target]) -> Option<EsException> {
    let hashes: Vec<i32> = targets
        .iter()
        .map(|t| string_hash_code(&t.name).wrapping_mul(31).wrapping_add(string_hash_code(&t.source.uuid())))
        .collect();
    hash_code_order(&hashes)
        .into_iter()
        .find_map(|i| index_blocked_exception(BlockLevel::Read, &targets[i].name, &targets[i].source.blocks()))
}

/// A segment's stored documents and _ignored values (ordinals per doc
/// and the sorted terms), loaded once per fetch.
struct LeafFetch {
    docs: Vec<Vec<StoredField>>,
    ignored: Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>,
    /// the binary doc values of the vector fields the source loader puts
    /// back, by doc
    vectors: Vec<(String, Result<Vec<Option<Vec<u8>>>, String>)>,
    /// the segment's nested documents, when the loader puts back a vector
    /// of a nested object
    nested: Option<es_data::vector_value::NestedDocs>,
    /// the _version doc values, when the version option or a requested
    /// field reads them
    versions: Option<Vec<Vec<i64>>>,
    /// the _seq_no and _primary_term doc values, with seq_no_primary_term
    seq_nos: Option<Vec<Vec<i64>>>,
    primary_terms: Option<Vec<Vec<i64>>>,
    /// the _tsid and _ts_routing_hash doc values (ordinals per doc and the
    /// sorted terms), when a requested field reads them
    time_series: Option<[Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>; 2]>,
    /// the doc values a synthetic source is rebuilt from
    columns: Option<SegmentColumns>,
    /// the docvalue_fields' columns
    doc_columns: Vec<LeafColumn>,
    /// the columns of the fields option's DocValueFetchers
    field_columns: Vec<LeafColumn>,
    /// a time_series index with synthetic ids: the _id of each doc, put
    /// back from its doc values (it stores none)
    synthetic_ids: Option<Vec<Option<String>>>,
    /// _routing kept in sorted doc values (RoutingFieldMapper with
    /// doc_values): ordinals per doc and the sorted terms
    routing_dv: Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>,
}

/// How the fetch phase reads one index's hits.
struct FetchPlan {
    loader: VectorSource,
    source_phase: SourcePhase,
    /// MappingLookup.isSourceEnabled: without, no hit reads a source (the
    /// fields, the highlighters and the inner hits see none either)
    source_enabled: bool,
    /// the source is disabled and the request filters it
    /// (FetchSourcePhase's IllegalArgumentException)
    source_refused: bool,
    /// the `fields` option's fetcher (none when not given or empty)
    fields: Option<FieldFetcher>,
    /// the runtime fields it reads
    runtime: Vec<(String, Arc<crate::runtime_fields::Compiled>)>,
    /// the index's synthetic source loader (SourceLoader.Synthetic), when
    /// its source is synthetic
    synthetic: Option<SyntheticSource>,
    /// the stored_fields and docvalue_fields options' fields
    doc_fields: Option<DocFieldsPlan>,
    /// the script fields (ScriptFieldsPhase)
    script_fields: Vec<ScriptFieldPlan>,
    /// stored_fields `_none_`: no _id and no metadata fields
    no_metadata: bool,
    /// a time_series index with synthetic ids (its _id is not stored)
    synthetic_id: bool,
    /// a slice-enabled index: the stored _id is the compound of id and
    /// slice (SliceIdFieldType.decodeStoredId strips the slice), and the
    /// routing shows as `_slice`
    slice_enabled: bool,
    /// FetchFieldsPhase: the `fields` option names `_slice` on a
    /// slice-enabled index, which then shows it among the hit's fields
    /// rather than its metadata
    slice_in_fields: bool,
    /// FetchVersionPhase and SeqNoPrimaryTermPhase run (the request's
    /// version and seq_no_primary_term options)
    version: bool,
    seq_no: bool,
    /// SeqNoPrimaryTermPhase.UNASSIGNED_PROCESSOR: the index's sequence
    /// numbers are disabled, every hit's are unassigned
    seq_no_disabled: bool,
    /// the mapping's nested object paths (NestedDocuments: each one's
    /// _nested_path term filter scored on a leaf hits are fetched from)
    nested_paths: Vec<String>,
    /// a highlighter reads the source, the hit's or one of its inner
    /// hits' (a synthetic source is then loaded even when the hit renders
    /// none; inner hits alone load none, their root source is then empty)
    subphase_source: bool,
}

impl FetchPlan {
    /// The source is read: rendered, or read by the fields fetch.
    fn reads_source(&self) -> bool {
        !matches!(self.source_phase, SourcePhase::Skip) || self.fields.is_some()
    }

    /// FetchPhase.getProcessors as a profile reports them: the sub-phases
    /// whose getProcessor gives a processor (the request's options this
    /// plan does not hold read from the index's request), and the fields
    /// StoredFieldLoader.fieldsToLoad gives (_id and _routing, _source when
    /// a sub-phase needs it, the stored fields asked for; sorted).
    fn profile_shape(&self, t: &Translated) -> crate::profile::FetchShape {
        let mut sub_phases = Vec::new();
        let mut needs_source = false;
        if t.explain {
            sub_phases.push("ExplainPhase");
        }
        // stored_fields _none_: neither stored fields nor fields
        if !self.no_metadata {
            sub_phases.push("StoredFieldsPhase");
            sub_phases.push("FetchFieldsPhase");
            needs_source |= self.fields.is_some();
        }
        if self.doc_fields.as_ref().is_some_and(|d| d.has_doc_values()) {
            sub_phases.push("FetchDocValuesPhase");
        }
        if !self.script_fields.is_empty() {
            sub_phases.push("ScriptFieldsPhase");
        }
        let fetches_source = !self.no_metadata && !matches!(self.source_phase, SourcePhase::Skip);
        if fetches_source {
            sub_phases.push("FetchSourcePhase");
            needs_source = true;
        }
        if self.version {
            sub_phases.push("FetchVersionPhase");
        }
        if self.seq_no {
            sub_phases.push("SeqNoPrimaryTermPhase");
        }
        if !t.named.is_empty() || t.rescore.iter().any(|r| !r.named.is_empty()) {
            sub_phases.push("MatchedQueriesPhase");
        }
        if t.highlight.is_some() {
            sub_phases.push("HighlightPhase");
            needs_source = true;
        }
        // FetchContext.fetchScores: a sort with track_scores
        if t.track_scores && t.sort.as_ref().is_some_and(|s| !(s.fields.len() == 1 && s.fields[0].ty == sort::SortType::Score)) {
            sub_phases.push("FetchScorePhase");
        }
        if !t.inner_hits.is_empty() {
            sub_phases.push("InnerHitsPhase");
        }
        let mut stored_fields: Vec<String> = Vec::new();
        if !self.no_metadata {
            stored_fields.push("_id".to_string());
            stored_fields.push("_routing".to_string());
            if needs_source {
                stored_fields.push("_source".to_string());
            }
            if let Some(d) = &self.doc_fields {
                stored_fields.extend(d.stored_field_names().map(str::to_string));
            }
            stored_fields.sort();
            stored_fields.dedup();
        }
        crate::profile::FetchShape {
            sub_phases,
            stored_fields,
            loads_source: needs_source,
            source_fast_path: matches!(self.source_phase, SourcePhase::Raw),
        }
    }
}

/// Profilers over a shard's query phase (QueryPhase and RescorePhase under
/// the profilers): the searched query's trees, those of the weights the
/// aggregations created as they collected, then each rescore query's
/// tagged with its rescorer, the collectors, and the rescorers.
#[allow(clippy::too_many_arguments)]
fn profile_query_phase(
    reader: &mut IndexReader,
    query: &Query,
    t: &Translated,
    is_search: bool,
    size: usize,
    rescored: &[Vec<i32>],
    knn_section: bool,
    collect_nanos: i64,
    aggs: &crate::aggs::profile::AggProfile,
) -> Result<crate::profile::ShardQueryProfile, EsException> {
    let agg_weights = &aggs.weights;
    use crate::profile::{DocScoresAs, ProfileText, QueryMode};
    let doc_scores = match (knn_section, t.knn_in_query > 0) {
        (true, true) => {
            return Err(EsException::not_supported(
                "profiling a search with both a knn section and a knn query is not supported yet",
            ))
        }
        (true, false) => DocScoresAs::KnnSection,
        (false, true) => DocScoresAs::KnnQuery,
        (false, false) => DocScoresAs::Other,
    };
    // the joins run ahead of the profiled rewrite, timed with it
    let started = Instant::now();
    let mut joins = Vec::new();
    let joined = crate::join_query::rewrite_joins(reader, query, &mut joins).map_err(search_failure(query))?;
    let join_time = crate::profile::elapsed_nanos(started);
    // a join left under another query becomes hits the profiler refuses
    // to name, but takes for a knn query's where the search holds one
    if doc_scores == DocScoresAs::KnnQuery && format!("{joined:?}").contains("LateParsingQuery") {
        return Err(EsException::not_supported(
            "profiling a search with a knn query and a has_child or has_parent query under this query is not supported yet",
        ));
    }
    let query = &joined;
    let es_text = crate::explain::EsQueryText::new(&t.kinds);
    let text = ProfileText::new(&es_text, reader, doc_scores).with_joins(joins);
    // QueryPhase: the top docs need scores when sorted by them (a single
    // _score sort is none) or with track_scores; none are collected
    // without hits to return
    let field_sort = t.sort.as_ref().filter(|s| !(s.fields.len() == 1 && s.fields[0].ty == sort::SortType::Score));
    let size_zero = size == 0 || !is_search;
    let by_score = field_sort.is_none_or(|s| s.score_index().is_some()) || t.track_scores;
    // the aggregations' collector: scores when one of them needs them
    // (ScoreMode.COMPLETE), and a counted search's leaves collected
    let mode = QueryMode {
        scores: (!size_zero && by_score) || t.limits.min_score.is_some() || aggs.scores,
        count_only: size_zero && t.limits.none(),
        agg_collect: aggs.collects,
    };
    // where only the aggregations read the scores, as often as they
    // read them
    let score_reads = match size_zero && t.limits.min_score.is_none() && aggs.scores {
        true => aggs.score_reads.as_deref(),
        false => None,
    };
    let fail = search_failure(query);
    let (mut roots, rewrite_time) =
        crate::profile::profile_query(reader, query, mode, score_reads, &text, ES_DEFAULT_SIMILARITY, &[], &fail)?;
    let rewrite_time = rewrite_time + join_time;
    let (before, after): (Vec<_>, Vec<_>) = agg_weights.iter().cloned().partition(|w| w.before);
    let first = crate::profile::filter_roots(reader, &before, &text, ES_DEFAULT_SIMILARITY, &fail)?;
    roots.splice(0..0, first);
    roots.extend(crate::profile::filter_roots(reader, &after, &text, ES_DEFAULT_SIMILARITY, &fail)?);
    // RescorePhase: each rescorer that ran, timed; its query weighted
    // under the main query's profiler, tagged with its position
    let mut rescore = Vec::new();
    for (i, r) in t.rescore.iter().enumerate() {
        if rescored.get(i).is_none_or(|w| w.is_empty()) {
            continue;
        }
        let started = Instant::now();
        match &r.kind {
            crate::rescore::Kind::Query => {
                let debug = vec![("rescorer".to_string(), i.to_string())];
                let fail = search_failure(&r.query);
                let scored = QueryMode { scores: true, count_only: false, agg_collect: false };
                let (trees, _) =
                    crate::profile::profile_query(reader, &r.query, scored, None, &text, ES_DEFAULT_SIMILARITY, &debug, &fail)?;
                roots.extend(trees);
                let description = core_codec_lucene::weight_explain::query_string(&r.query, "", &text);
                rescore.push(crate::profile::rescore_result("query", description, r.window(), crate::profile::elapsed_nanos(started)));
            }
            // RescoreContext.profileDescription
            crate::rescore::Kind::Script(_) => rescore.push(crate::profile::rescore_result(
                "script",
                "rescore top documents".to_string(),
                r.window(),
                crate::profile::elapsed_nanos(started),
            )),
        }
    }
    // TopFieldCollector.populateScores: a field sorted top_hits with
    // track_scores weights the query again for each bucket's top docs
    // and scores them; Elasticsearch's profile lists its tree twice
    let leaves = vec![true; reader.leaves.len()];
    let populated: Vec<crate::profile::FilterWeight> = aggs
        .populated
        .iter()
        .flat_map(|docs| {
            let w = crate::profile::FilterWeight {
                query: query.clone(),
                usage: crate::profile::FilterUse::Scored(docs.clone()),
                leaves: leaves.clone(),
                before: false,
            };
            [w.clone(), w]
        })
        .collect();
    roots.extend(crate::profile::filter_roots(reader, &populated, &text, ES_DEFAULT_SIMILARITY, &fail)?);
    // QueryPhaseCollectorManager's top docs collector
    let top = if size_zero {
        "PartialHitCountCollector"
    } else if t.collapse.is_some() || (field_sort.is_some() && t.track_scores) {
        // MultiCollector.wrap(top docs, MaxScoreCollector)
        "MultiCollector"
    } else if field_sort.is_some() && t.search_after.is_some() {
        "PagingFieldCollector"
    } else if field_sort.is_some() {
        "SimpleFieldCollector"
    } else {
        "TopScoreDocCollector"
    };
    let collector = crate::profile::query_phase_collector(top, size_zero, collect_nanos);
    Ok(crate::profile::ShardQueryProfile {
        dfs: None,
        searches: vec![crate::profile::QueryProfile { query: roots, rewrite_time, collector, vector_operations_count: None }],
        rescore,
        aggregations: Vec::new(),
    })
}

pub(crate) fn synth_exception(e: SynthError) -> EsException {
    match e {
        SynthError::Unsupported(reason) => EsException::not_supported(reason),
        SynthError::Corrupt(reason) => internal(format!("synthetic _source: {reason}")),
    }
}

/// FetchSourcePhase.getProcessor: no source when it is not fetched, the
/// stored bytes as they are without a filter, else filtered (an exclude
/// of `*` is an empty source, filtering skipped).
enum SourcePhase {
    Skip,
    Raw,
    Empty,
    Filter(SourceFilter),
}

impl SourcePhase {
    fn new(fetch: Option<&FetchSourceContext>) -> SourcePhase {
        match fetch {
            None => SourcePhase::Raw,
            Some(f) if !f.fetch => SourcePhase::Skip,
            Some(f) if !f.has_filter() => SourcePhase::Raw,
            Some(f) => {
                let filter = f.filter();
                if filter.excludes_all() {
                    SourcePhase::Empty
                } else {
                    SourcePhase::Filter(filter)
                }
            }
        }
    }

    /// The stored source as the index's source loader gives it
    /// (`vectors`: the document's vector doc values), when this phase
    /// renders it or the fields fetch reads it (`for_fields`).
    fn load(
        &self,
        source: &[u8],
        loader: &VectorSource,
        vectors: &crate::synthetic_vectors::DocVectors,
        for_fields: bool,
    ) -> Result<Option<Loaded>, EsException> {
        if matches!(self, SourcePhase::Skip) && !for_fields {
            return Ok(None);
        }
        if !detected_as_json(source) {
            // a source led by a comment: SearchHit's writeRawField fails
            // on it; ES fails filtered ones with a NullPointerException
            return Err(if matches!(self, SourcePhase::Raw) { not_x_content() } else { undetected_source() });
        }
        Ok(Some(if loader.is_plain() { Loaded::Bytes(source.to_vec()) } else { loader.load(source, vectors)? }))
    }

    /// The hit's _source as rendered from the loaded source; the filter's
    /// error is a failure of the hit's shard. `as_map`: the fields fetch
    /// has read the source as a map, which Source.filter then filters
    /// (FetchFieldsPhase runs before FetchSourcePhase).
    fn render(&self, loaded: &Loaded, as_map: bool) -> Result<Option<String>, EsException> {
        Ok(match self {
            SourcePhase::Skip => None,
            // a raw copy, like ES's rawField path (a map source is written
            // out: Source.internalSourceRef)
            SourcePhase::Raw => Some(String::from_utf8_lossy(loaded.bytes()).into_owned()),
            SourcePhase::Empty => Some("{}".into()),
            SourcePhase::Filter(f) if as_map => Some(String::from_utf8_lossy(&f.filter_map_bytes(loaded.bytes())?).into_owned()),
            SourcePhase::Filter(f) => Some(String::from_utf8_lossy(&loaded.filter(f)?).into_owned()),
        })
    }
}

/// One hit of the returned window, as SearchHit renders it: _ignored
/// (the only multi-valued metadata field) before _routing, then _source,
/// then the fetched fields, then the sort values.
#[allow(clippy::too_many_arguments)]
/// What a shard's top_hits aggregations read beside its reader
/// (TopHitsAggregator's SubSearchContext: SearchService builds it over the
/// request's context with its parsed query and its `fields`; it delegates
/// the rescorers, the inner hits and the post filter to the request's).
struct TopHitsShard<'a> {
    target: &'a Target<'a>,
    translated: &'a Translated,
    /// the shard's place among the request's shards
    shard: usize,
    /// the shard's index in its _shard_doc sort values
    shard_doc_index: usize,
    /// the shard's number in its index
    shard_id: u32,
    query: &'a Query,
    named: &'a [(String, Vec<std::collections::BTreeMap<i32, f32>>)],
    named_scores: bool,
    /// the request's `fields`
    request_fields: Option<&'a [FieldAndFormat]>,
    field_data: Option<&'a es_index::fielddata::FieldDataCache>,
    node_id: &'a str,
    total_as_int: bool,
    /// FetchProfiler: each bucket's fetch profiled
    profiling: bool,
    /// the hits go to a node over the transport protocol (HitExtras)
    empty_fields: bool,
}

/// A top_hits aggregation's sub-search on a target
/// (TopHitsAggregationBuilder.doBuild and TopHitsAggregatorFactory).
struct TopHitsPlan {
    fetch: FetchPlan,
    highlight: Option<(crate::highlight::HighlightPlan, crate::highlight::HighlightQuery)>,
    sort: Option<ShardSort>,
}

impl TopHitsShard<'_> {
    /// doBuild and createInternal: the result window, the script fields
    /// compiled, the sort built, the doc-value fields counted, the fetch
    /// options and the highlighter.
    /// `scope`: the nested and reverse_nested aggregations above it
    fn plan(
        &self,
        name: &str,
        th: &crate::aggs::top_hits::TopHitsSpec,
        scope: &[crate::aggs::top_hits::ScopeStep],
    ) -> Result<TopHitsPlan, EsException> {
        let (target, kinds) = (self.target, &self.translated.kinds);
        let nested_scope = crate::aggs::top_hits::nested_scope(scope, &kinds.nested);
        th.check_window(name, target.setting_limit("index.max_inner_result_window"))?;
        let mut script_fields = Vec::new();
        for f in th.script_fields.iter().flatten() {
            let compiled = crate::script_score::compile_for(
                crate::script_score::ScriptContext::Field,
                "script_fields",
                &f.script,
                kinds,
                |e| DslError { exception: Some(Box::new(e)), ..dsl::err("script_exception", "compile error") },
            )
            .map_err(dsl_exception)?;
            script_fields.push(ScriptFieldPlan { name: f.name.clone(), script: compiled, ignore_failure: f.ignore_failure });
        }
        let mapping = target.mapping();
        let sort = match &th.sort {
            Some(specs) => sort::build(specs, mapping.as_deref(), kinds, &target.name, &target.uuid(), nested_scope.as_deref())?.map(|s| s.track_scores(th.track_scores)),
            None => None,
        };
        if let (Some(fields), Some(mapping)) = (&th.docvalue_fields, mapping.as_deref()) {
            let count = crate::fetch_doc_fields::resolve_doc_values(mapping, &kinds.runtime, fields).len();
            crate::fetch_doc_fields::check_doc_value_limit(count, kinds.limits.max_docvalue_fields)?;
        }
        let fields = th.fields.as_deref().or(self.request_fields);
        let fetch = target.fetch_plan(
            th.source.as_ref(),
            fields,
            th.stored_fields.as_ref(),
            th.docvalue_fields.as_deref(),
            !script_fields.is_empty(),
            kinds,
            false,
        )?;
        let subphase_source = th.highlight.is_some();
        let fetch = FetchPlan { version: th.version, seq_no: th.seq_no_primary_term, script_fields, subphase_source, ..fetch };
        // HighlightBuilder.build; the highlight query defaults to the
        // request's query
        let highlight = match &th.highlight {
            Some(request) => {
                let ctx = crate::highlight::build(request, &dsl::FieldTypes::Mapping(kinds), &kinds.limits)?;
                let Some(mapping) = mapping.as_deref() else {
                    return Err(EsException::not_supported("highlighting an index given by its directory is not supported yet"));
                };
                Some((crate::highlight::plan(&ctx, mapping, &target.name, kinds)?, self.translated.highlight_query()))
            }
            None => None,
        };
        Ok(TopHitsPlan { fetch, highlight, sort })
    }

    /// TopHitsAggregator.buildAggregation for each bucket of the shard's
    /// aggregations: its top docs, rescored without a sort, and fetched;
    /// under the profiler each bucket's fetch profile (the fetch of a
    /// bucket that collected docs), by top_hits aggregation.
    fn fetch(&self, reader: &mut IndexReader, specs: &[AggSpec], aggs: &mut [ShardAgg]) -> Result<TopHitsProfile, EsException> {
        use crate::aggs::top_hits;
        // every factory is built, whether a bucket collects or not
        let plans = top_hits::specs(specs)
            .into_iter()
            .map(|(name, th, scope)| self.plan(name, th, &scope))
            .collect::<Result<Vec<_>, _>>()?;
        let translated = self.translated;
        let max_doc: usize = reader.leaves.iter().map(|l| l.seg.max_doc as usize).sum();
        let mut stored: HashMap<usize, HashMap<(usize, usize), LeafFetch>> = HashMap::new();
        let mut highlight_caches: HashMap<usize, SegmentDocsCache> = HashMap::new();
        let mut inner_state = InnerHitsState::default();
        let mut profiles: Vec<Vec<crate::profile::ProfileResult>> = vec![Vec::new(); plans.len()];
        let mut populated: Vec<Vec<(usize, Vec<i32>)>> = Vec::new();
        crate::aggs::for_each_top_hits::<EsException>(specs, aggs, &mut |id, _, th, shard| {
            let plan = &plans[id];
            // TopHitsAggregator.buildAggregation: a bucket that collected
            // no doc builds an empty result, unfetched
            let fetch_started = (self.profiling && !shard.collected.is_empty()).then(Instant::now);
            let from_size = th.from as usize + th.size as usize;
            let top_n = match plan.sort {
                // the rescore windows widen an unsorted bucket's top docs
                None => crate::rescore::num_docs(from_size, &translated.rescore),
                Some(_) => from_size,
            }
            .min(max_doc);
            let sorted = match &plan.sort {
                Some(sort) if !shard.collected.is_empty() => {
                    sort.check_missing()?;
                    let hits: Vec<Hit> = shard.collected.iter().map(|&(doc, score)| Hit { doc, score }).collect();
                    Some(sort.top_docs(reader, self.field_data, &hits, None, None, self.shard_doc_index, top_n)?)
                }
                Some(_) => Some(Vec::new()),
                None => None,
            };
            let (mut docs, mut max_score) = top_hits::select(&shard.collected, top_n, sorted, th.track_scores)?;
            let mut windows: Vec<Vec<i32>> = Vec::new();
            if plan.sort.is_none() && !translated.rescore.is_empty() && !docs.is_empty() {
                let hits = docs.iter().map(|d| Hit { doc: d.0, score: d.1 }).collect();
                let (rescored, w) = crate::rescore::rescore(reader, hits, &translated.rescore, ES_DEFAULT_SIMILARITY)?;
                windows = w;
                docs = rescored.into_iter().map(|h| (h.doc, h.score, Vec::new())).collect();
                max_score = docs.first().map_or(f32::NAN, |d| d.1);
            }
            let inner = InnerHitsCx {
                plans: &translated.inner_hits,
                knn_exact: &translated.knn_exact,
                knn_in_query: translated.knn_in_query,
                named_defs: &translated.named,
                nested_parents: &translated.nested_parents,
                named: self.named,
                named_scores: self.named_scores,
                total_as_int: self.total_as_int,
                serialized: false,
                seq_no_render: false,
                field_data: self.field_data,
            };
            let mut hits = Vec::with_capacity(docs.len());
            let percolate = crate::percolator::locate(self.query);
            for (doc, score, values) in docs {
                let explanation = match th.explain {
                    true => {
                        let e = crate::explain::explain_hit(reader, self.query, &translated.kinds, &translated.rescore, &windows, doc)?;
                        let shard_name = crate::explain::shard_id(&self.target.name, self.shard_id);
                        Some((shard_name, self.node_id.to_string(), crate::explain::render(&e)))
                    }
                    false => None,
                };
                let matched = matched_queries_in(self.named, &reader.leaves, doc, self.named_scores);
                let extra = HitExtras {
                    sort_values: plan.sort.is_some().then_some(top_hits::SORT_MARK),
                    matched: matched.as_deref(),
                    percolate: &percolate,
                    explanation: explanation.as_ref(),
                    target: None,
                    serialized: false,
                    empty_fields: self.empty_fields,
                };
                let json = match nested_identity(reader, self.shard, doc, &translated.nested_parents, &mut inner_state)? {
                    // FetchPhase.prepareNestedHitContext: a nested doc of the
                    // aggregation's sub-search renders as a nested hit
                    Some((leaf_idx, local, root_local)) => {
                        let fetched = stored.entry(id).or_default();
                        let (root_id, root) = root_document(reader, fetched, self.shard, leaf_idx, root_local, &plan.fetch, self.field_data)?;
                        let parent = NestedParent {
                            leaf: leaf_idx,
                            doc: root_local,
                            level: None,
                            id: &root_id,
                            id_shown: true,
                            root: root.as_ref(),
                        };
                        let hit = NestedHit {
                            path: "",
                            fetch: &plan.fetch,
                            highlight: plan.highlight.as_ref(),
                            children: &[],
                            // keys apart from the inner hits definitions'
                            id: usize::MAX - id,
                            sort_mark: plan.sort.is_some(),
                        };
                        fetch_nested_hit(reader, self.shard, &self.target.name, &parent, hit, local, score, &inner, &mut inner_state)?
                    }
                    None => {
                        let highlight = plan.highlight.as_ref().map(|(p, q)| (p, q, highlight_caches.entry(id).or_default()));
                        fetch_hit(
                            reader,
                            stored.entry(id).or_default(),
                            self.shard,
                            doc,
                            (!score.is_nan()).then_some(score),
                            extra,
                            &self.target.name,
                            &plan.fetch,
                            highlight,
                            (&inner, &mut inner_state),
                        )?
                    }
                };
                let (head, tail) = match json.split_once(&format!(",{}", top_hits::SORT_MARK)) {
                    Some((h, t)) => (h.to_string(), t.to_string()),
                    None => (json, String::new()),
                };
                let formatted = match &plan.sort {
                    Some(sort) => sort::formatted(&values, sort)?,
                    None => Vec::new(),
                };
                hits.push(top_hits::TopHit { doc, score, values, formatted, head, tail });
            }
            if let Some(started) = fetch_started {
                let tally = crate::profile::FetchTally {
                    hits: hits.len() as i64,
                    leaves: hits.iter().map(|h| reader.leaves.partition_point(|l| l.doc_base <= h.doc).saturating_sub(1)).collect(),
                    nanos: crate::profile::elapsed_nanos(started),
                };
                profiles[id].push(crate::profile::fetch_result(&plan.fetch.profile_shape(translated), &tally));
                // TopFieldCollector.populateScores: the top docs by leaf,
                // in doc order
                if plan.sort.is_some() && th.track_scores && !hits.is_empty() {
                    let mut docs: Vec<i32> = hits.iter().map(|h| h.doc).collect();
                    docs.sort_unstable();
                    let mut by_leaf: Vec<(usize, Vec<i32>)> = Vec::new();
                    for doc in docs {
                        let li = reader.leaves.partition_point(|l| l.doc_base <= doc).saturating_sub(1);
                        let local = doc - reader.leaves[li].doc_base;
                        match by_leaf.last_mut() {
                            Some((l, d)) if *l == li => d.push(local),
                            _ => by_leaf.push((li, vec![local])),
                        }
                    }
                    populated.push(by_leaf);
                }
            }
            shard.hits = hits;
            shard.max_score = max_score;
            shard.sort = plan.sort.clone();
            shard.total_as_int = self.total_as_int;
            shard.collected = Vec::new();
            Ok(())
        })?;
        Ok((profiles, populated))
    }
}

/// Under the profiler: each top_hits aggregation's fetch profiles, and
/// the top docs of each bucket whose scores were populated, by leaf.
type TopHitsProfile = (Vec<Vec<crate::profile::ProfileResult>>, Vec<Vec<(usize, Vec<i32>)>>);

/// Whether the doc (global) is a nested document: its segment, its number
/// there and the root document it belongs to.
fn nested_identity(
    reader: &mut IndexReader,
    shard: usize,
    doc: i32,
    nested_parents: &HashMap<String, Option<String>>,
    state: &mut InnerHitsState,
) -> Result<Option<(usize, usize, usize)>, EsException> {
    let leaf_idx = reader.leaves.iter().rposition(|l| l.doc_base <= doc).expect("doc within a leaf");
    let local = (doc - reader.leaves[leaf_idx].doc_base) as usize;
    if !state.nested.contains_key(&(shard, leaf_idx)) {
        let docs = es_data::vector_value::NestedDocs::load(&mut reader.leaves[leaf_idx].seg).map_err(internal)?;
        state.nested.insert((shard, leaf_idx), docs);
    }
    let Some(nested) = &state.nested[&(shard, leaf_idx)] else { return Ok(None) };
    let parent_of = |p: &str| nested_parents.get(p).cloned().flatten();
    if nested.identity(local, &parent_of).is_none() {
        return Ok(None);
    }
    let root = nested.root_of(local).ok_or_else(|| internal(format!("nested document [{local}] has no root document")))?;
    Ok(Some((leaf_idx, local, root)))
}

/// A root document's _id and source (as the fetch plan loads it), which
/// its nested hits render (InnerHitSubContext.getRootId, the root's
/// source NestedIdentity.extractSource reads).
fn root_document(
    reader: &mut IndexReader,
    stored: &mut HashMap<(usize, usize), LeafFetch>,
    shard: usize,
    leaf_idx: usize,
    local: usize,
    plan: &FetchPlan,
    field_data: Option<&es_index::fielddata::FieldDataCache>,
) -> Result<(String, Option<JavaValue>), EsException> {
    if !stored.contains_key(&(shard, leaf_idx)) {
        let loaded = load_leaf(reader, leaf_idx, plan, field_data)?;
        stored.insert((shard, leaf_idx), loaded);
    }
    let seg_fields = &reader.leaves[leaf_idx].seg.fields;
    let fetch = &stored[&(shard, leaf_idx)];
    let vectors =
        es_data::vector_value::doc_vectors(&|f| plan.loader.nested_chain(f), &fetch.vectors, fetch.nested.as_ref(), local);
    let mut id = fetch.synthetic_ids.as_ref().and_then(|ids| ids[local].clone()).map(|id| strip_slice(plan, id)).unwrap_or_default();
    let mut loaded = None;
    for sf in &fetch.docs[local] {
        let name = seg_fields.iter().find(|f| f.number == sf.field_number).map(|f| f.name.as_str());
        match (name, &sf.value) {
            (Some("_id"), StoredValue::Binary(b)) => id = decode_stored_id(plan, b),
            (Some("_source"), StoredValue::Binary(b)) if plan.synthetic.is_none() && plan.source_enabled => {
                loaded = plan.source_phase.load(b, &plan.loader, &vectors, true)?
            }
            _ => {}
        }
    }
    if let (Some(synthetic), Some(columns)) = (&plan.synthetic, &fetch.columns) {
        let source = columns.source_of(synthetic, local, &fetch.docs, seg_fields).map_err(synth_exception)?;
        loaded = plan.source_phase.load(&source, &plan.loader, &vectors, true)?;
    }
    let root = match &loaded {
        Some(l) => Some(from_node(&es_data::json::parse(l.bytes()).map_err(|e| internal(e.message))?, false)),
        None => None,
    };
    Ok((id, root))
}

/// What a hit renders after its fields: its sort values, its matched
/// queries (rendered).
struct HitExtras<'a> {
    sort_values: Option<&'a str>,
    matched: Option<&'a str>,
    /// the percolate queries of the search the hit is of
    percolate: &'a [Arc<dyn core_codec_lucene::search::ReaderRewrite>],
    /// the hit's explanation (ExplainPhase): its shard, node and JSON
    explanation: Option<&'a (String, String, String)>,
    /// the hit's shard and node, named without an explanation
    /// (SearchParams.shard_targets)
    target: Option<(String, &'a str)>,
    /// the hit reaches the response serialized (a fetch phase of its own)
    serialized: bool,
    /// the hit goes to a node over the transport protocol: its `fields`
    /// keep the fields without values (a doc value field the doc lacks,
    /// which SearchHit holds and writes, its response skips)
    empty_fields: bool,
}

/// MatchedQueriesPhase.process, then SearchHit's `matched_queries`: the
/// named queries matching the hit, in the order of the map that holds
/// their scorers (a java.util.HashMap keyed by name, holding the queries
/// with a scorer on the hit's segment), each the last query registered
/// under its name; their names, or an object of their scores with
/// include_named_queries_score. None when none matches.
fn matched_queries(result: &ShardResult, doc: i32, with_scores: bool) -> Option<String> {
    matched_queries_in(&result.named, &result.reader.leaves, doc, with_scores)
}

/// matched_queries over the shard's named queries' scores and leaves.
fn matched_queries_in(
    named: &[(String, Vec<std::collections::BTreeMap<i32, f32>>)],
    leaves: &[core_codec_lucene::reader::Leaf],
    doc: i32,
    with_scores: bool,
) -> Option<String> {
    if named.is_empty() {
        return None;
    }
    let li = leaves.iter().rposition(|l| l.doc_base <= doc).expect("doc within a leaf");
    let local = doc - leaves[li].doc_base;
    // namedQueries: a later query of the same name replaces the earlier
    let mut last: HashMap<&str, usize> = HashMap::new();
    for (i, (name, _)) in named.iter().enumerate() {
        last.insert(name.as_str(), i);
    }
    let all = JavaHashSet::from_collection(named.iter().map(|(n, _)| n.as_str()));
    let mut with_scorer = JavaHashSet::new();
    for name in all.iter() {
        if !named[last[name]].1[li].is_empty() {
            with_scorer.insert(name);
        }
    }
    let matches: Vec<(&str, f32)> = with_scorer
        .iter()
        .filter_map(|name| named[last[name]].1[li].get(&local).map(|score| (name, *score)))
        .collect();
    if matches.is_empty() {
        return None;
    }
    Some(if with_scores {
        let members: Vec<String> = matches.iter().map(|(n, s)| format!("{}:{}", string(n), java_float(*s))).collect();
        format!(r#""matched_queries":{{{}}}"#, members.join(","))
    } else {
        let names: Vec<String> = matches.iter().map(|(n, _)| string(n)).collect();
        format!(r#""matched_queries":[{}]"#, names.join(","))
    })
}

/// The fetch phase's reads of one segment for one fetch plan: its stored
/// fields, the _ignored doc values, and what the plan's source loader,
/// fields and doc-value fields read.
fn load_leaf(
    reader: &mut IndexReader,
    leaf_idx: usize,
    plan: &FetchPlan,
    field_data: Option<&es_index::fielddata::FieldDataCache>,
) -> Result<LeafFetch, EsException> {
    let (source_phase, loader, fields) = (&plan.source_phase, &plan.loader, plan.fields.as_ref());
    // field usage: NestedDocuments' child filters, a _nested_path term
    // query of each nested path, scored on the leaf
    if !plan.nested_paths.is_empty() {
        use core_codec_lucene::reader_calls::{has_terms, ReaderCall};
        let seg = &mut reader.leaves[leaf_idx].seg;
        if has_terms(seg, "_nested_path") {
            let mut calls = vec![ReaderCall::Terms("_nested_path".into())];
            let terms = seg.field_data("_nested_path").map_err(internal)?;
            if plan.nested_paths.iter().any(|p| terms.is_some_and(|d| d.terms.contains_key(p.as_bytes()))) {
                calls.push(ReaderCall::Postings { field: "_nested_path".into(), flags: 0 });
            }
            crate::field_usage::calls(&calls);
        }
    }
    // the nested documents a vector of a nested object is read from
    let nested = match plan.loader.has_nested() {
        true => es_data::vector_value::NestedDocs::load(&mut reader.leaves[leaf_idx].seg).map_err(internal)?,
        false => None,
    };
    let doc_columns = match &plan.doc_fields {
        Some(p) => p.load_columns(&mut reader.leaves[leaf_idx].seg, field_data)?,
        None => Vec::new(),
    };
    let field_columns = match fields.and_then(|f| f.doc_values()) {
        Some(p) => p.load_columns(&mut reader.leaves[leaf_idx].seg, field_data)?,
        None => Vec::new(),
    };
    let columns = match &plan.synthetic {
        Some(synthetic) if plan.reads_source() || plan.subphase_source => {
            Some(SegmentColumns::load(synthetic, &mut reader.leaves[leaf_idx].seg).map_err(internal)?)
        }
        _ => None,
    };
    let mut vectors = Vec::new();
    if !matches!(source_phase, SourcePhase::Skip) || fields.is_some() {
        for (name, f) in loader.patch_fields() {
            match es_data::vector_value::field_vectors_by_doc(&mut reader.leaves[leaf_idx].seg, f) {
                Ok(Some(by_doc)) => vectors.push((name.to_string(), Ok(by_doc))),
                Ok(None) => {}
                Err(es_data::vector_value::VectorsError::NotSupported(reason)) => {
                    return Err(EsException::not_supported(reason))
                }
                Err(e) => return Err(internal(e)),
            }
        }
    }
    let leaf = &reader.leaves[leaf_idx];
    let docs = leaf.seg.stored_documents().map_err(internal)?;
    let ignored = leaf.seg.ordinal_dv_by_doc("_ignored").map_err(internal)?;
    let versions = match fields {
        _ if plan.version => leaf.seg.numeric_dv_by_doc("_version").map_err(internal)?,
        Some(f) if f.needs_version() => leaf.seg.numeric_dv_by_doc("_version").map_err(internal)?,
        _ => None,
    };
    let (seq_nos, primary_terms) = match plan.seq_no && !plan.seq_no_disabled {
        true => (
            leaf.seg.numeric_dv_by_doc("_seq_no").map_err(internal)?,
            leaf.seg.numeric_dv_by_doc("_primary_term").map_err(internal)?,
        ),
        false => (None, None),
    };
    let time_series = match fields {
        Some(f) if f.needs_time_series() => Some([
            leaf.seg.ordinal_dv_by_doc(es_data::document::TSID_FIELD).map_err(internal)?,
            leaf.seg.ordinal_dv_by_doc(es_data::document::TS_ROUTING_HASH_FIELD).map_err(internal)?,
        ]),
        _ => None,
    };
    let synthetic_ids = match plan.synthetic_id {
        true => es_index::engine::synthesized_ids(&leaf.seg).map_err(internal)?,
        false => es_index::engine::columnar_ids(&leaf.seg).map_err(internal)?,
    };
    let routing_dv = leaf.seg.ordinal_dv_by_doc("_routing").map_err(internal)?;
    Ok(LeafFetch {
        docs,
        ignored,
        vectors,
        nested,
        versions,
        seq_nos,
        primary_terms,
        time_series,
        columns,
        doc_columns,
        field_columns,
        synthetic_ids,
        routing_dv,
    })
}

/// SequenceNumbers.UNASSIGNED_SEQ_NO and UNASSIGNED_PRIMARY_TERM: a
/// hit's values until SeqNoPrimaryTermPhase sets them
const UNASSIGNED_SEQ_NO: i64 = -2;
const UNASSIGNED_PRIMARY_TERM: i64 = 0;

/// SearchHit.toInnerXContent's `_version` (FetchVersionPhase: the doc's
/// _version doc value, -1 without one, not rendered) and `_seq_no` and
/// `_primary_term` (SeqNoPrimaryTermPhase: both when the doc has a
/// primary term, unassigned otherwise; rendered when assigned or when
/// the response parameters ask).
fn version_and_seq_no(plan: &FetchPlan, fetch: &LeafFetch, local: usize, seq_no_render: bool) -> String {
    let mut out = String::new();
    if plan.version {
        let version = fetch.versions.as_ref().and_then(|v| v[local].first().copied()).unwrap_or(-1);
        if version >= 0 {
            out.push_str(&format!(r#","_version":{version}"#));
        }
    }
    let (mut seq_no, mut primary_term) = (UNASSIGNED_SEQ_NO, UNASSIGNED_PRIMARY_TERM);
    if plan.seq_no {
        if let Some(term) = fetch.primary_terms.as_ref().and_then(|t| t[local].first().copied()) {
            primary_term = term;
            seq_no = fetch.seq_nos.as_ref().and_then(|s| s[local].first().copied()).unwrap_or(UNASSIGNED_SEQ_NO);
        }
    }
    if seq_no != UNASSIGNED_SEQ_NO || seq_no_render {
        out.push_str(&format!(r#","_seq_no":{seq_no},"_primary_term":{primary_term}"#));
    }
    out
}

/// A script field of the request (SearchSourceBuilder.ScriptField).
#[derive(Clone, Debug)]
pub(crate) struct ScriptFieldSpec {
    pub(crate) name: String,
    pub(crate) script: crate::script::Script,
    pub(crate) ignore_failure: bool,
}

/// A script field compiled for an index (ScriptFieldsContext.ScriptField).
#[derive(Clone)]
struct ScriptFieldPlan {
    name: String,
    script: crate::script_score::ScoreScript,
    ignore_failure: bool,
}

/// The script_fields section: an object of named script fields, each an
/// object with `script` and `ignore_failure` (ScriptField's parser).
pub(crate) fn parse_script_fields(node: &JNode) -> Result<Vec<ScriptFieldSpec>, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut out = Vec::with_capacity(fields.len());
    for (name, v) in fields {
        let at = (v.line, v.column);
        let JVal::Obj(entries) = &v.val else {
            return Err(EsException::parsing(
                at.0,
                at.1,
                format!("Expected [START_OBJECT] in [{name}] but found [{}]", v.val.token_name()),
            ));
        };
        let mut script = None;
        let mut ignore_failure = false;
        for (key, value) in entries {
            let unknown = || {
                EsException::parsing(value.line, value.column, format!("Unknown key for a {} in [{key}].", value.val.token_name()))
            };
            match (&value.val, key.as_str()) {
                (JVal::Arr(_), _) => return Err(unknown()),
                (JVal::Obj(_), "script") => script = Some(crate::script::parse_script_json(&crate::admin::to_value(value))?),
                (JVal::Obj(_), _) => return Err(unknown()),
                (_, "script") => script = Some(crate::script::parse_script_json(&crate::admin::to_value(value))?),
                (_, "ignore_failure") => ignore_failure = crate::documents::bool_value(&value.val)?,
                _ => return Err(unknown()),
            }
        }
        let Some(script) = script else {
            return Err(EsException::parsing(v.end.0, v.end.1, format!("Script field [{name}] requires a [script]")));
        };
        out.push(ScriptFieldSpec { name: name.clone(), script, ignore_failure });
    }
    Ok(out)
}

/// ScriptFieldsPhase on one hit: each script field's values (a
/// Collection's elements, else the value), unless a field of its name is
/// already the hit's; a failure is skipped with ignore_failure (a refusal
/// of what is not served never is).
fn script_fields(
    plan: &FetchPlan,
    seg: &core_codec_lucene::reader::SegmentHandle,
    doc: usize,
    mut fields: Vec<crate::fetch_fields::DocumentField>,
) -> Result<Vec<crate::fetch_fields::DocumentField>, EsException> {
    for sf in &plan.script_fields {
        // JVM artifact not carried over: a leaf script per segment kept
        // across the hits; each hit reads with its own
        let values = match sf.script.leaf(seg).field_values(doc as i32) {
            Ok(v) => v,
            Err(e) if sf.ignore_failure && !is_refusal(&e) => continue,
            Err(e) => return Err(e),
        };
        if fields.iter().any(|f| f.name == sf.name) {
            continue;
        }
        let values = values.iter().map(script_value).collect::<Result<Vec<_>, _>>()?;
        fields.push(crate::fetch_fields::DocumentField { name: sf.name.clone(), values, ignored: Vec::new() });
    }
    Ok(fields)
}

/// An explicit refusal of what is not served (never an ignored failure)
fn is_refusal(e: &EsException) -> bool {
    let unserved = |x: &EsException| {
        x.error_type == "feature_not_supported"
            || (x.error_type == "unsupported_operation_exception" && x.reason.ends_with("is not supported yet"))
    };
    unserved(e) || e.caused_by.as_deref().is_some_and(unserved)
}

/// A script field's value as XContentBuilder writes it (DocumentField's
/// writer puts `<unserializable>` in place of a value it cannot write: a
/// char)
fn script_value(v: &painless::Value) -> Result<crate::fetch_fields::Fetched, EsException> {
    use crate::fetch_fields::Fetched;
    use painless::Value as P;
    Ok(match v {
        P::Bool(b) => Fetched::Bool(*b),
        P::Byte(_) | P::Short(_) | P::Int(_) | P::Long(_) => Fetched::Long(v.as_i64().unwrap_or(0)),
        P::Float(f) => Fetched::Float(*f),
        P::Double(d) => Fetched::Double(*d),
        // DocumentField's writer: a value XContentBuilder cannot write
        P::Char(_) | P::Entry(..) | P::Obj(painless::time::Obj::StringBuilder(_) | painless::time::Obj::ByteBuffer(_)) => {
            Fetched::Str("<unserializable>".into())
        }
        P::Str(_) => Fetched::Str(v.to_java_string()),
        P::Obj(o) => match geo_xcontent(o) {
            Some(object) => Fetched::Source(object),
            None => Fetched::Str(java_time_value(o)?),
        },
        _ => Fetched::Source(script_object(v)?),
    })
}

/// XContentBuilder.unknownValue of a script's object: a ZonedDateTime by
/// XContentElasticsearchExtension's writer (strict_date_optional_time_nanos),
/// an enum constant and a Locale by toString; a StringBuilder has no writer
pub(crate) fn java_time_value(o: &painless::time::Obj) -> Result<String, EsException> {
    use painless::time::Obj;
    static FORMATTER: std::sync::OnceLock<es_data::date::DateFormatter> = std::sync::OnceLock::new();
    match o {
        Obj::Zoned(z) => {
            let f = FORMATTER.get_or_init(|| {
                es_data::date::DateFormatter::for_pattern("strict_date_optional_time_nanos").expect("a built-in format")
            });
            f.format_zoned(z.seconds, z.nanos as i64, z.offset, z.region()).map_err(EsException::illegal_argument)
        }
        // XContentElasticsearchExtension's Instant writer: the same
        // formatter, in UTC
        Obj::Instant(seconds, nanos) => {
            let z = painless::time::Zoned::utc(*seconds, *nanos);
            java_time_value(&Obj::Zoned(std::rc::Rc::new(z)))
        }
        // IPAddress.toXContent: its string
        Obj::Const(..) | Obj::Ip(_) => Ok(painless::time::to_java_string(o)),
        // XContentElasticsearchExtension's BytesRef writer: a binary value
        // (base64 in JSON)
        Obj::BytesRef(r) => match r.slice() {
            Some(bytes) => Ok(crate::fetch_fields::base64_encode(&bytes)),
            None => Err(EsException::not_supported("writing a BytesRef whose fields name no bytes")),
        },
        // objects, which geo_xcontent writes where they are served
        Obj::GeoPoint(_) | Obj::GeoBox(_) => Err(EsException::not_supported(format!(
            "writing a [{}] here is not supported yet",
            painless::time::class_name(o)
        ))),
        // a WriteField and docs() are Iterables, written as their elements
        Obj::WriteField(_) | Obj::NestedDocs(_) => Err(EsException::not_supported(format!(
            "writing a [{}] as its elements is not supported yet",
            painless::time::class_name(o)
        ))),
        Obj::StringBuilder(_)
        | Obj::Exception(_)
        | Obj::ByteBuffer(_)
        | Obj::NestedDocument(_)
        | Obj::Iter(_)
        | Obj::Stream(_)
        | Obj::Pattern(_)
        | Obj::Matcher(_)
        | Obj::PatternPredicate(_) => Err(EsException::illegal_argument(format!(
            "cannot write xcontent for unknown value of type class {}",
            painless::time::class_name(o)
        ))),
        // an anonymous class, by its binary name
        Obj::Extractor(e) => Err(EsException::illegal_argument(format!(
            "cannot write xcontent for unknown value of type class {}",
            e.0.binary_name()
        ))),
        Obj::Zone(..) => Err(EsException::not_supported("writing a [java.time.ZoneId] here is not supported yet")),
        // XContentBuilder writes a BigInteger or a BigDecimal as a number,
        // which this string-valued writer cannot give
        Obj::BigInteger(_) | Obj::BigDecimal(_) => Err(EsException::not_supported(format!(
            "writing a [{}] here is not supported yet",
            painless::time::class_name(o)
        ))),
        // an Enum: its toString
        Obj::RoundingMode(m) => Ok(m.name().to_string()),
        Obj::MathContext(_) => Err(EsException::illegal_argument(format!(
            "cannot write xcontent for unknown value of type class {}",
            painless::time::class_name(o)
        ))),
    }
}

/// GeoPoint.toXContent (XContentBuilder.latlon: {lat, lon}) and
/// BoundingBox.toXContent ({top_left: {lat, lon}, bottom_right: {lat,
/// lon}}); None for the other objects
fn geo_xcontent(o: &painless::time::Obj) -> Option<crate::update::Value> {
    use crate::update::{JMap, Value as U};
    let latlon = |p: &painless::geo::Point| {
        U::Map(JMap { entries: vec![("lat".into(), U::Double(p.lat)), ("lon".into(), U::Double(p.lon))], hashed: false })
    };
    match o {
        painless::time::Obj::GeoPoint(p) => Some(latlon(p)),
        painless::time::Obj::GeoBox(b) => Some(U::Map(JMap {
            entries: vec![("top_left".into(), latlon(&b.top_left)), ("bottom_right".into(), latlon(&b.bottom_right))],
            hashed: false,
        })),
        _ => None,
    }
}

/// A value inside a script field's value (null, a list); a char within a
/// list fails XContentBuilder midway through the list, which is refused
fn script_object(v: &painless::Value) -> Result<crate::update::Value, EsException> {
    use crate::update::Value as U;
    use painless::Value as P;
    Ok(match v {
        P::Null => U::Null,
        P::Bool(b) => U::Bool(*b),
        P::Byte(_) | P::Short(_) | P::Int(_) | P::Long(_) => U::Integer(v.as_i64().unwrap_or(0).to_string()),
        P::Float(f) => U::Raw(java_float(*f)),
        P::Double(d) => U::Double(*d),
        P::Str(_) => U::Str(v.to_java_string()),
        // fails XContentBuilder midway through the value
        P::Obj(painless::time::Obj::StringBuilder(_)) => {
            return Err(EsException::not_supported("a script field value holding a [java.lang.StringBuilder] is not supported yet"))
        }
        P::Obj(o) => match geo_xcontent(o) {
            Some(object) => object,
            None => U::Str(java_time_value(o)?),
        },
        P::List(items) => U::List(items.borrow().iter().map(script_object).collect::<Result<_, _>>()?),
        // XContentBuilder's writers of the primitive arrays (a byte[] is
        // binary, a char[] has none)
        P::PrimArray(p, items) if !matches!(p, painless::Prim::Byte | painless::Prim::Char) => {
            U::List(items.borrow().iter().map(script_object).collect::<Result<_, _>>()?)
        }
        // an Object[] (String[] and the like): its elements
        P::RefArray(_, items) => U::List(items.borrow().iter().map(script_object).collect::<Result<_, _>>()?),
        // a map's view: an Iterable, in the map's order
        P::View(..) => U::List(v.view_items().iter().map(script_object).collect::<Result<_, _>>()?),
        // a map with String keys, in its iteration order
        P::Map(m) if m.borrow().iter().all(|(k, _)| matches!(k, P::Str(_))) => {
            let entries = m.borrow().ordered().iter().map(|(k, v)| Ok((k.to_java_string(), script_object(v)?))).collect::<Result<_, EsException>>()?;
            U::Map(crate::update::JMap { entries, hashed: false })
        }
        other => {
            return Err(EsException::not_supported(format!(
                "a script field value of class [{}] is not supported yet",
                other.class_name()
            )))
        }
    })
}

/// The uses of a runtime field this node does not serve yet (sorting,
/// collapsing, highlighting, suggesting, doc value fields), refused.
fn refuse_runtime_uses(kinds: &Kinds, parsed: &Parsed, body: Option<&Value>) -> Result<(), EsException> {
    if kinds.runtime.is_empty() && kinds.lookup.is_empty() {
        return Ok(());
    }
    let refuse = |what: &str, field: &str| EsException::not_supported(format!("{what} on runtime field [{field}] is not supported yet"));
    let is_runtime = |field: &str| kinds.runtime.contains_key(field) || kinds.lookup.contains_key(field);
    // (a runtime field is highlighted: highlight.rs; a lookup field is not)
    let matching = |pattern: &str| kinds.lookup.keys().find(|n| es_data::glob::glob_match(pattern, n)).cloned();
    for s in &parsed.sort {
        let field = match s {
            sort::SortSpec::Field(f) => &f.field,
            sort::SortSpec::GeoDistance(g) => &g.field,
            _ => continue,
        };
        // LookupRuntimeFieldType: MappedFieldType.fielddataBuilder (the
        // sort's failure on every shard, its cause alone: D-0001)
        if kinds.lookup.contains_key(field) {
            return Err(EsException::illegal_argument(crate::lookup_fields::no_fielddata(field)));
        }
        // (a field or geo_distance sort reads a runtime field's script
        // values: sort.rs)
    }
    if let Some(field) = parsed.collapse.as_ref().and_then(|c| c.field.as_ref()) {
        if is_runtime(field) {
            return Err(refuse("collapsing", field));
        }
    }
    if let Some(h) = &parsed.highlight {
        if let Some(field) = h.field_patterns().into_iter().find_map(matching) {
            return Err(refuse("highlighting", &field));
        }
    }
    if let Some(s) = &parsed.suggest {
        if let Some(field) = s.fields().into_iter().find(|f| is_runtime(f)) {
            return Err(refuse("suggesting", field));
        }
    }
    if let Some(Value::Array(items)) = body.and_then(|b| b.get("docvalue_fields")) {
        for item in items {
            let pattern = match item {
                Value::String(s) => Some(s.as_str()),
                Value::Object(o) => o.get("field").and_then(Value::as_str),
                _ => None,
            };
            // (a runtime field's doc values are its script's:
            // fetch_doc_fields; a lookup field has none)
            let lookup = |p: &str| kinds.lookup.keys().find(|n| es_data::glob::glob_match(p, n)).cloned();
            if let Some(field) = pattern.and_then(lookup) {
                return Err(refuse("docvalue_fields", &field));
            }
        }
    }
    Ok(())
}

/// The scripts of the runtime fields a fetcher reads, compiled for the
/// shard: a runtime field's, or a mapped field's index-time script
/// (FieldValues.valueFetcher: the script on the search's lookup).
/// (AbstractScriptFieldType.valueFetcher reads the field data, whose
/// lookup is forked for the field; GeoPointScriptFieldType's runs the
/// script on the context's lookup)
pub(crate) fn compile_fetched_runtime(
    names: &[&str],
    kinds: &Kinds,
    mapping: &es_data::mapping::Mapping,
) -> Result<Vec<(String, Arc<crate::runtime_fields::Compiled>)>, EsException> {
    let mut runtime = Vec::new();
    for &name in names {
        let rt = match kinds.runtime.get(name) {
            Some(rt) => rt.clone(),
            None => {
                let f = mapping
                    .lookup(name)
                    .filter(|f| f.script.is_some())
                    .ok_or_else(|| EsException::internal(format!("no script to run on [{name}]")))?;
                let script = f.script.as_ref().expect("filtered on a script");
                Arc::new(crate::index_time_scripts::runtime_type(f, script).map_err(|e| EsException::illegal_argument(e.reason))?)
            }
        };
        let compiled = match rt.ty {
            es_data::mapping::runtime::RuntimeType::GeoPoint => crate::runtime_fields::Compiled::new_in_chain(rt, kinds, Vec::new()),
            _ => crate::runtime_fields::Compiled::new(rt, kinds),
        }
        .map_err(dsl_exception)?;
        runtime.push((name.to_string(), Arc::new(compiled)));
    }
    Ok(runtime)
}

/// The values of the runtime fields a hit's fields fetch reads.
pub(crate) fn runtime_values(
    runtime: &[(String, Arc<crate::runtime_fields::Compiled>)],
    seg: &core_codec_lucene::reader::SegmentHandle,
    doc: i32,
    source: &JavaValue,
) -> Result<Vec<(String, crate::runtime_fields::Emitted)>, EsException> {
    runtime
        .iter()
        .map(|(name, compiled)| {
            compiled.leaf(seg).values_with_source(doc, Some(source)).map(|v| (name.clone(), v)).map_err(|e| {
                match e.downcast::<crate::runtime_fields::ScriptFailure>() {
                    Ok(f) => f.exception(),
                    Err(e) => match e.downcast::<EsException>() {
                        Ok(x) => *x,
                        Err(e) => internal(e),
                    },
                }
            })
        })
        .collect()
}

/// MappedFieldType.decodeStoredId: the uid's id, its slice left out in a
/// slice-enabled index (SliceIdFieldType).
fn decode_stored_id(plan: &FetchPlan, uid: &[u8]) -> String {
    strip_slice(plan, es_codec::uid::decode_id(uid))
}

/// SliceIdFieldMapper.stripSlice, in a slice-enabled index
fn strip_slice(plan: &FetchPlan, id: String) -> String {
    match plan.slice_enabled {
        true => es_data::slice::split_compound(&id).0.to_string(),
        false => id,
    }
}

/// A document's stored values with their field names.
fn named_stored(doc: &[StoredField], fields: &[core_codec_lucene::field_infos::FieldInfo]) -> Vec<(String, StoredValue)> {
    doc.iter()
        .filter_map(|sf| fields.iter().find(|f| f.number == sf.field_number).map(|f| (f.name.clone(), sf.value.clone())))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn fetch_hit(
    reader: &mut IndexReader,
    stored: &mut HashMap<(usize, usize), LeafFetch>,
    shard: usize,
    doc: i32,
    score: Option<f32>,
    extra: HitExtras,
    index: &str,
    plan: &FetchPlan,
    highlight: Option<(&crate::highlight::HighlightPlan, &crate::highlight::HighlightQuery, &mut SegmentDocsCache)>,
    (inner, inner_state): (&InnerHitsCx, &mut InnerHitsState),
) -> Result<String, EsException> {
    let (source_phase, loader, fields) = (&plan.source_phase, &plan.loader, plan.fields.as_ref());
    if plan.source_refused {
        return Err(EsException::illegal_argument(format!(
            "unable to fetch fields from _source field: _source is disabled in the mappings for index [{index}]"
        )));
    }
    let leaf_idx = reader.leaves.iter().rposition(|l| l.doc_base <= doc).expect("doc within a leaf");
    if !stored.contains_key(&(shard, leaf_idx)) {
        let loaded = load_leaf(reader, leaf_idx, plan, inner.field_data)?;
        stored.insert((shard, leaf_idx), loaded);
    }
    let leaf = &reader.leaves[leaf_idx];
    let seg_fields = &leaf.seg.fields;
    let fetch = &stored[&(shard, leaf_idx)];
    let local = (doc - leaf.doc_base) as usize;
    let doc = &fetch.docs[local];
    let vectors = es_data::vector_value::doc_vectors(&|f| loader.nested_chain(f), &fetch.vectors, fetch.nested.as_ref(), local);
    let mut id = fetch.synthetic_ids.as_ref().and_then(|ids| ids[local].clone()).map(|id| strip_slice(plan, id)).unwrap_or_default();
    let mut routing: Option<String> = fetch.routing_dv.as_ref().and_then(|(ords, terms)| {
        ords[local].first().map(|&o| String::from_utf8_lossy(&terms[o as usize]).into_owned())
    });
    let mut loaded: Option<Loaded> = None;
    // the `_size` stored value, when asked for (mapper-size)
    let mut size: Option<i32> = None;
    // the fields, the highlighters and the inner hits read the source
    let reads_source =
        fields.is_some() || highlight.as_ref().is_some_and(|(h, ..)| h.needs_source()) || !inner.plans.is_empty();
    // the stored fields the fetch visitor takes (FieldUsageStoredFieldVisitor)
    let takes_source = !matches!(source_phase, SourcePhase::Skip) || reads_source;
    for sf in doc {
        let name = seg_fields.iter().find(|f| f.number == sf.field_number).map(|f| f.name.as_str());
        match (name, &sf.value) {
            (Some("_id"), StoredValue::Binary(b)) => {
                if !plan.no_metadata || !plan.script_fields.is_empty() {
                    crate::field_usage::stored_fields(&["_id"]);
                }
                id = decode_stored_id(plan, b)
            }
            (Some("_routing"), StoredValue::Str(s)) => {
                if !plan.no_metadata {
                    crate::field_usage::stored_fields(&["_routing"]);
                }
                routing = Some(s.clone())
            }
            (Some(es_data::mapping::size::NAME), StoredValue::Int(v)) if plan.doc_fields.as_ref().is_some_and(|d| d.size) => {
                crate::field_usage::stored_fields(&[es_data::mapping::size::NAME]);
                size = Some(*v)
            }
            (Some("_source"), StoredValue::Binary(b)) if plan.synthetic.is_none() && plan.source_enabled => {
                if takes_source {
                    crate::field_usage::stored_fields(&["_source"]);
                }
                loaded = source_phase.load(b, loader, &vectors, reads_source)?
            }
            _ => {}
        }
    }
    if let (Some(synthetic), Some(columns)) = (&plan.synthetic, &fetch.columns) {
        let source = columns.source_of(synthetic, local, &fetch.docs, seg_fields).map_err(synth_exception)?;
        loaded = source_phase.load(&source, loader, &vectors, reads_source)?;
    }
    let source = match &loaded {
        Some(l) => source_phase.render(l, fields.is_some_and(FieldFetcher::reads_source))?,
        None => None,
    };
    let ignored: Vec<String> = match &fetch.ignored {
        Some((ords, terms)) => ords[local].iter().map(|&o| String::from_utf8_lossy(&terms[o as usize]).into_owned()).collect(),
        None => Vec::new(),
    };
    let score = score.map(es_data::java_fmt::json_float).unwrap_or_else(|| "null".into());
    // stored_fields `_none_`: the id loader reads no _id (unless script
    // fields enforce the metadata: ScriptFieldsPhase's StoredFieldsSpec),
    // and no phase fetches the metadata fields
    let (ignored, routing) = if plan.no_metadata { (Vec::new(), None) } else { (ignored, routing) };
    // a hit with an explanation names its shard and node first
    let mut one = match (extra.explanation, &extra.target) {
        (Some((shard, node, _)), _) => format!(r#"{{"_shard":{},"_node":{},"#, string(shard), string(node)),
        (None, Some((shard, node))) => format!(r#"{{"_shard":{},"_node":{},"#, string(shard), string(node)),
        (None, None) => "{".to_string(),
    };
    if plan.no_metadata && plan.script_fields.is_empty() {
        one.push_str(&format!(r#""_index":{}"#, string(index)));
    } else {
        one.push_str(&format!(r#""_index":{},"_id":{}"#, string(index), string(&id)));
    }
    one.push_str(&version_and_seq_no(plan, fetch, local, inner.seq_no_render));
    one.push_str(&format!(r#","_score":{score}"#));
    // SearchHit.metaFields: a HashMap, _ignored as its values, the others
    // as their first value
    let mut meta: Vec<(&str, String)> = Vec::new();
    if !ignored.is_empty() {
        let names: Vec<String> = ignored.iter().map(|s| string(s)).collect();
        meta.push(("_ignored", format!("[{}]", names.join(","))));
    }
    // FetchFieldsPhase: a slice-enabled index hides _routing and surfaces
    // the slice as `_slice` (among the fields when they name it)
    if let Some(r) = routing.as_ref().filter(|_| !plan.slice_in_fields) {
        meta.push((if plan.slice_enabled { es_data::slice::FIELD_NAME } else { "_routing" }, string(r)));
    }
    if let Some(v) = size {
        meta.push((es_data::mapping::size::NAME, v.to_string()));
    }
    let names: Vec<&str> = meta.iter().map(|(n, _)| *n).collect();
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        one.push_str(&format!(r#",{}:{}"#, string(meta[i].0), meta[i].1));
    }
    if let Some(src) = source {
        one.push_str(r#","_source":"#);
        one.push_str(&src);
    }
    // StoredFieldsPhase and FetchDocValuesPhase, then FetchFieldsPhase
    let early = match &plan.doc_fields {
        Some(p) => {
            let values: Vec<(&str, &StoredValue)> = doc
                .iter()
                .filter_map(|sf| seg_fields.iter().find(|f| f.number == sf.field_number).map(|f| (f.name.as_str(), &sf.value)))
                .collect();
            p.fetch(&values, &fetch.doc_columns, local, Some(&leaf.seg))?
        }
        None => Vec::new(),
    };
    let mut early = script_fields(plan, &leaf.seg, local, early)?;
    // PercolatorMatchedSlotSubFetchPhase
    let mut slot_fields = Vec::new();
    if !extra.percolate.is_empty() {
        slot_fields = crate::percolator::hit_fields(extra.percolate, &leaf.seg, local as i32)?;
        early.extend(slot_fields.iter().cloned());
    }
    let fetched = match fields {
        Some(fetcher) => {
            // the fields read the source as a map (an ordered parse)
            let map = match &loaded {
                Some(l) => {
                    let root = es_data::json::parse(l.bytes()).map_err(|e| internal(e.message))?;
                    from_node(&root, false)
                }
                None => JavaValue::Map(JMap { entries: Vec::new(), hashed: false }),
            };
            let version = fetch.versions.as_ref().and_then(|v| v[local].first().copied());
            // a sorted doc value: one ordinal at most
            let ts_value = |i: usize| {
                fetch.time_series.as_ref().and_then(|c| c[i].as_ref()).and_then(|(ords, terms)| {
                    ords[local].first().map(|&o| terms[o as usize].as_slice())
                })
            };
            let runtime = runtime_values(&plan.runtime, &leaf.seg, local as i32, &map)?;
            let doc_values = match fetcher.doc_values() {
                Some(p) => p.fetch(&[], &fetch.field_columns, local, Some(&leaf.seg))?,
                None => Vec::new(),
            };
            let hit = HitData {
                id: &id,
                ignored: &ignored,
                version,
                tsid: ts_value(0),
                routing_hash: ts_value(1),
                runtime: &runtime,
                doc_values: &doc_values,
            };
            fetcher.fetch(&map, &hit)?
        }
        None => Vec::new(),
    };
    let mut fetched = fetched;
    if let Some(r) = routing.as_ref().filter(|_| plan.slice_in_fields) {
        let values = vec![crate::fetch_fields::Fetched::Str(r.clone())];
        fetched.push(crate::fetch_fields::DocumentField { name: es_data::slice::FIELD_NAME.into(), values, ignored: Vec::new() });
    }
    if !early.is_empty() || !fetched.is_empty() {
        let fields = crate::fetch_doc_fields::hit_fields(early, fetched, extra.serialized);
        crate::fetch_fields::render_keeping(&fields, &mut one, extra.empty_fields);
    }
    // HighlightPhase, then PercolatorHighlightSubFetchPhase, which puts the
    // percolated documents' fields into the same map
    let highlight_plan = highlight.as_ref().map(|(h, ..)| *h);
    let mut highlighted: Vec<(String, Vec<String>)> = Vec::new();
    if let Some((highlighter, query, cache)) = highlight.filter(|(h, ..)| h.needs_source()) {
        let map = match &loaded {
            Some(l) => {
                let root = es_data::json::parse(l.bytes()).map_err(|e| internal(e.message))?;
                from_node(&root, false)
            }
            None => JavaValue::Map(JMap { entries: Vec::new(), hashed: false }),
        };
        // the values of the runtime fields highlighted
        let runtime = runtime_values(highlighter.runtime(), &reader.leaves[leaf_idx].seg, local as i32, &map)?;
        let hit =
            HitData { id: &id, ignored: &ignored, version: None, tsid: None, routing_hash: None, runtime: &runtime, doc_values: &[] };
        let stored_values = match highlighter.reads_stored() {
            true => named_stored(doc, &reader.leaves[leaf_idx].seg.fields),
            false => Vec::new(),
        };
        let mut input = crate::highlight::HitInput {
            reader,
            leaf: leaf_idx,
            doc: local as i32,
            source: &map,
            hit: &hit,
            stored: &stored_values,
            other_doc: None,
        };
        highlighted = highlighter.fields_of(&mut input, query, cache)?;
    }
    if let (Some(plan), false) = (highlight_plan, extra.percolate.is_empty()) {
        let seg = &reader.leaves[leaf_idx].seg;
        for (name, fragments) in crate::percolator::highlight_fields(extra.percolate, seg, local as i32, &slot_fields, plan)? {
            highlighted.retain(|(k, _)| *k != name);
            highlighted.push((name, fragments));
        }
    }
    crate::highlight::render_fields(&highlighted, &mut one);
    if let Some(values) = extra.sort_values {
        one.push(',');
        one.push_str(values);
    }
    if let Some(matched) = extra.matched {
        one.push(',');
        one.push_str(matched);
    }
    if let Some((_, _, explanation)) = extra.explanation {
        one.push_str(r#","_explanation":"#);
        one.push_str(explanation);
    }
    // InnerHitsPhase: each definition over the hit's nested documents, the
    // root's source as this hit loaded it
    if !inner.plans.is_empty() {
        let root = match &loaded {
            Some(l) => Some(from_node(&es_data::json::parse(l.bytes()).map_err(|e| internal(e.message))?, false)),
            // a synthetic source no sub-phase asked for is not built: the
            // nested hits extract from an empty one
            None if plan.synthetic.is_some() && plan.source_enabled => {
                Some(JavaValue::Map(JMap { entries: Vec::new(), hashed: false }))
            }
            None => None,
        };
        let parent = NestedParent { leaf: leaf_idx, doc: local, level: None, id: &id, id_shown: !plan.no_metadata, root: root.as_ref() };
        render_inner_hits(reader, shard, index, &parent, inner.plans, inner, inner_state, &mut one)?;
    }
    one.push('}');
    Ok(one)
}

/// An inner hits definition, or one of its children, highlights.
fn def_highlights(def: &crate::inner_hits::InnerHitDef) -> bool {
    def.options.highlight.is_some() || def.children.iter().any(def_highlights)
}

/// An inner hit, or one of its children, highlights.
fn inner_hits_highlight(plans: &[InnerHitPlan]) -> bool {
    plans.iter().any(|p| p.highlight.is_some() || inner_hits_highlight(&p.children))
}

/// What the inner hits of a search's hits read beside the hit: the
/// definitions of the hit's index and its nested paths' parents, the
/// shard's named queries (MatchedQueriesPhase on the nested hits), and
/// the response's options.
struct InnerHitsCx<'a> {
    plans: &'a [InnerHitPlan],
    knn_exact: &'a [(KnnPlan, f32)],
    knn_in_query: usize,
    /// the named queries as the query registered them (knn queries
    /// unresolved)
    named_defs: &'a [(String, Named)],
    nested_parents: &'a HashMap<String, Option<String>>,
    named: &'a [(String, Vec<std::collections::BTreeMap<i32, f32>>)],
    named_scores: bool,
    total_as_int: bool,
    serialized: bool,
    /// RestSearchAction.serializationParams: an unassigned _seq_no and
    /// _primary_term are rendered
    seq_no_render: bool,
    /// the shard's field data cache (docvalue_fields on text field data)
    field_data: Option<&'a es_index::fielddata::FieldDataCache>,
}

/// What the inner hits read once per shard: each definition's query
/// scores, each segment's nested documents, and each definition's reads
/// of a segment.
#[derive(Default)]
struct InnerHitsState {
    scores: HashMap<(usize, usize), Vec<std::collections::BTreeMap<i32, f32>>>,
    nested: HashMap<(usize, usize), Option<es_data::vector_value::NestedDocs>>,
    leaves: HashMap<(usize, usize, usize), LeafFetch>,
    /// each definition's highlighter cache of a segment
    highlight_caches: HashMap<(usize, usize, usize), SegmentDocsCache>,
    /// the named queries of the inner hits per shard, where a knn query
    /// is the exact query the inner hits rewrite it to
    named: HashMap<usize, Vec<(String, Vec<std::collections::BTreeMap<i32, f32>>)>>,
    /// the join fields' sorted doc values per shard, segment and field
    join_values: HashMap<(usize, usize, String), Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>>,
    /// each join definition's reads of the shard's segments, by its id
    join_leaves: HashMap<usize, HashMap<(usize, usize), LeafFetch>>,
    /// each join definition's highlighter cache per shard
    join_highlight: HashMap<(usize, usize), SegmentDocsCache>,
}

/// The hit whose inner hits are rendered: its segment and document there,
/// its nested level (None: a root document), and the root's _id and
/// source.
struct NestedParent<'a> {
    leaf: usize,
    doc: usize,
    level: Option<&'a str>,
    id: &'a str,
    /// the root hit has its _id (InnerHitsPhase sets the root hit's id,
    /// null with stored_fields `_none_`, as the nested hits' own)
    id_shown: bool,
    root: Option<&'a JavaValue>,
}

/// InnerHitsPhase.hitExecute: each definition's top docs among the
/// parent's children (NestedInnerHitSubContext.topDocs), fetched as
/// nested hits; the definitions in the order of the HashMap holding
/// their results, by name.
#[allow(clippy::too_many_arguments)]
fn render_inner_hits(
    reader: &mut IndexReader,
    shard: usize,
    index: &str,
    parent: &NestedParent,
    plans: &[InnerHitPlan],
    cx: &InnerHitsCx,
    state: &mut InnerHitsState,
    out: &mut String,
) -> Result<(), EsException> {
    // the definitions iterate as the HashMaps holding them (a default
    // one), then fill the results' map, sized for them
    // (Maps.newMapWithExpectedSize)
    let names: Vec<&str> = plans.iter().map(|p| p.name.as_str()).collect();
    let capacity = if names.len() < 2 { names.len() + 1 } else { (names.len() as f64 / 0.75 + 1.0) as usize };
    let mut results = JavaHashSet::with_capacity(capacity);
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        results.insert(names[i]);
    }
    let order: Vec<usize> =
        results.iter().map(|k| names.iter().position(|n| *n == k).expect("an inserted name")).collect();
    out.push_str(r#","inner_hits":{"#);
    for (n, i) in order.into_iter().enumerate() {
        let plan = &plans[i];
        if n > 0 {
            out.push(',');
        }
        if !state.scores.contains_key(&(shard, plan.id)) {
            // the knn queries it holds, each the exact query on the shard
            let query = if holds_knn(&plan.query) {
                let mut used = Vec::new();
                knn_numbers(&plan.query, &mut used);
                let mut exact = vec![Query::MatchNone; cx.knn_exact.len()];
                for i in used {
                    let (exact_plan, boost) = &cx.knn_exact[i];
                    exact[i] = crate::knn::exact_shard_query(exact_plan, reader, *boost)?;
                }
                substitute_knn(&plan.query, &exact)
            } else {
                plan.query.clone()
            };
            let scores = scores_by_leaf(reader, &query, ES_DEFAULT_SIMILARITY).map_err(search_failure(&query))?;
            state.scores.insert((shard, plan.id), scores);
        }
        if let Some(join) = &plan.join {
            render_join_inner_hits(reader, shard, index, parent, plan, join, cx, state, out)?;
            continue;
        }
        if !state.nested.contains_key(&(shard, parent.leaf)) {
            let docs = es_data::vector_value::NestedDocs::load(&mut reader.leaves[parent.leaf].seg).map_err(internal)?;
            state.nested.insert((shard, parent.leaf), docs);
        }
        let children = match &state.nested[&(shard, parent.leaf)] {
            Some(nested) => nested.children(parent.level, parent.doc, &plan.path),
            None => Vec::new(),
        };
        let top = crate::inner_hits::top_docs(&children, &state.scores[&(shard, plan.id)][parent.leaf], plan.from, plan.size);
        let total = TotalHitsOptions { up_to: TRACK_TOTAL_HITS_ACCURATE, as_int: cx.total_as_int }.render(top.total);
        out.push_str(&format!(
            r#"{}:{{"hits":{{{total}"max_score":{},"hits":["#,
            string(&plan.name),
            top.max_score.map(es_data::java_fmt::json_float).unwrap_or_else(|| "null".into())
        ));
        for (h, &(doc, score)) in top.docs.iter().enumerate() {
            if h > 0 {
                out.push(',');
            }
            let hit = fetch_nested_hit(reader, shard, index, parent, NestedHit::inner(plan), doc, score, cx, state)?;
            out.push_str(&hit);
        }
        out.push_str("]}}");
    }
    out.push('}');
    Ok(())
}

/// A document's value of a join field's sorted doc values, read once per
/// shard and segment (getSortedDocValue).
fn join_value(
    reader: &mut IndexReader,
    shard: usize,
    leaf: usize,
    doc: usize,
    field: &str,
    state: &mut InnerHitsState,
) -> Result<Option<Vec<u8>>, EsException> {
    let key = (shard, leaf, field.to_string());
    if !state.join_values.contains_key(&key) {
        let values = reader.leaves[leaf].seg.ordinal_dv_by_doc(field).map_err(internal)?;
        state.join_values.insert(key.clone(), values);
    }
    Ok(state.join_values[&key]
        .as_ref()
        .and_then(|(ords, terms)| ords.get(doc).and_then(|o| o.first()).map(|&o| terms[o as usize].clone())))
}

/// JoinFieldInnerHitSubContext.topDocs, then the hits fetched: the hit's
/// children of the type (or its parent) that match the inner hits'
/// query, by score (ties by doc id), counted in full; size 0 counts them
/// only. Each hit is a whole document, fetched as a search hit is, with
/// the definition's own inner hits.
#[allow(clippy::too_many_arguments)]
fn render_join_inner_hits(
    reader: &mut IndexReader,
    shard: usize,
    index: &str,
    parent: &NestedParent,
    plan: &InnerHitPlan,
    join: &crate::inner_hits::JoinInnerHit,
    cx: &InnerHitsCx,
    state: &mut InnerHitsState,
    out: &mut String,
) -> Result<(), EsException> {
    let mut matched: Vec<(i32, f32)> = Vec::new();
    // a document without a join name (a nested one among them) has none
    if join_value(reader, shard, parent.leaf, parent.doc, &join.join_field, state)?.is_some() {
        // stored_fields `_none_` leaves the hit without its _id, which the
        // children's term is built from: Elasticsearch fails on the null
        if join.children && !parent.id_shown {
            return Err(EsException::new(
                "null_pointer_exception",
                r#"Cannot invoke "java.lang.CharSequence.length()" because "text" is null"#,
                500,
            ));
        }
        let term = |field: &str, value: Vec<u8>| Query::Term { field: field.to_string(), term: value };
        let q = if join.children {
            Some(Query::Bool {
                must: Vec::new(),
                should: Vec::new(),
                must_not: Vec::new(),
                filter: vec![
                    term(&join.field, parent.id.as_bytes().to_vec()),
                    term(&join.join_field, join.type_name.as_bytes().to_vec()),
                ],
                minimum_should_match: 0,
            })
        } else {
            join_value(reader, shard, parent.leaf, parent.doc, &join.field, state)?
                .map(|id| term("_id", es_codec::uid::encode_id(&String::from_utf8_lossy(&id))))
        };
        if let Some(q) = q {
            let docs = core_codec_lucene::search::matching_docs(reader, &q).map_err(search_failure(&q))?;
            let scores = &state.scores[&(shard, plan.id)];
            for (leaf, docs) in docs.iter().enumerate() {
                let base = reader.leaves[leaf].doc_base;
                matched.extend(docs.iter().filter_map(|d| scores[leaf].get(d).map(|&s| (base + d, s))));
            }
        }
    }
    let total = matched.len();
    let (hits, max_score) = if plan.size == 0 {
        (Vec::new(), None)
    } else {
        matched.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        let max = matched.first().map(|m| m.1);
        (matched.into_iter().skip(plan.from).take(plan.size).collect::<Vec<_>>(), max)
    };
    let total = TotalHitsOptions { up_to: TRACK_TOTAL_HITS_ACCURATE, as_int: cx.total_as_int }.render(total);
    out.push_str(&format!(
        r#"{}:{{"hits":{{{total}"max_score":{},"hits":["#,
        string(&plan.name),
        max_score.map(es_data::java_fmt::json_float).unwrap_or_else(|| "null".into())
    ));
    if !hits.is_empty() && cx.named_defs.iter().any(|(_, n)| matches!(n, Named::Section(_)) || matches!(n, Named::Query(q) if holds_knn(q))) {
        return Err(EsException::not_supported(
            "the inner hits of a has_child or has_parent query in a search with a named knn query are not supported yet",
        ));
    }
    // the hits' own inner hits: the definition's children
    let inner = InnerHitsCx { plans: &plan.children, ..*cx };
    let mut stored = state.join_leaves.remove(&plan.id).unwrap_or_default();
    let mut cache = state.join_highlight.remove(&(shard, plan.id)).unwrap_or_default();
    let mut result = Ok(());
    for (h, &(doc, score)) in hits.iter().enumerate() {
        if h > 0 {
            out.push(',');
        }
        let matched = matched_queries_in(cx.named, &reader.leaves, doc, cx.named_scores);
        let extra =
            HitExtras {
                sort_values: None,
                matched: matched.as_deref(),
                percolate: &[],
                explanation: None,
                target: None,
                serialized: cx.serialized,
                empty_fields: false,
            };
        let highlight = plan.highlight.as_ref().map(|(p, q)| (p, q, &mut cache));
        match fetch_hit(reader, &mut stored, shard, doc, Some(score), extra, index, &plan.fetch, highlight, (&inner, state)) {
            Ok(hit) => out.push_str(&hit),
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    state.join_leaves.insert(plan.id, stored);
    state.join_highlight.insert((shard, plan.id), cache);
    result?;
    out.push_str("]}}");
    Ok(())
}

/// How a nested hit is fetched: an inner hits definition's, or a top_hits
/// aggregation's sub-search over nested documents.
struct NestedHit<'a> {
    path: &'a str,
    fetch: &'a FetchPlan,
    highlight: Option<&'a (crate::highlight::HighlightPlan, crate::highlight::HighlightQuery)>,
    children: &'a [InnerHitPlan],
    /// the key of the plan's reads in InnerHitsState
    id: usize,
    /// a top hit's: the place of its sort values (top_hits::SORT_MARK)
    sort_mark: bool,
}

impl<'a> NestedHit<'a> {
    fn inner(plan: &'a InnerHitPlan) -> NestedHit<'a> {
        NestedHit {
            path: &plan.path,
            fetch: &plan.fetch,
            highlight: plan.highlight.as_ref(),
            children: &plan.children,
            id: plan.id,
            sort_mark: false,
        }
    }
}

/// FetchPhase.prepareNestedHitContext, then the fetch sub-phases on a
/// nested hit: the root's _id, the nested identity, the score, the nested
/// object's _source (NestedIdentity.extractSource, then FetchSourcePhase:
/// filtered as wrapped in its path, then unwrapped), the stored and
/// doc-value fields of the nested document, the fields read from the
/// wrapped source, the named queries it matches, and its own inner hits.
#[allow(clippy::too_many_arguments)]
fn fetch_nested_hit(
    reader: &mut IndexReader,
    shard: usize,
    index: &str,
    parent: &NestedParent,
    plan: NestedHit,
    doc: usize,
    score: f32,
    cx: &InnerHitsCx,
    state: &mut InnerHitsState,
) -> Result<String, EsException> {
    let leaf_idx = parent.leaf;
    let levels = {
        let nested = state.nested[&(shard, leaf_idx)].as_ref().expect("children come from nested documents");
        let parent_of = |p: &str| cx.nested_parents.get(p).cloned().flatten();
        nested
            .identity(doc, &parent_of)
            .ok_or_else(|| internal(format!("no nested identity for document [{doc}] of path [{}]", plan.path)))?
    };
    if !state.leaves.contains_key(&(shard, leaf_idx, plan.id)) {
        let loaded = load_leaf(reader, leaf_idx, &plan.fetch, cx.field_data)?;
        state.leaves.insert((shard, leaf_idx, plan.id), loaded);
    }
    let fetch = &state.leaves[&(shard, leaf_idx, plan.id)];
    let seg_fields = &reader.leaves[leaf_idx].seg.fields;
    // the root's _id (InnerHitSubContext.getRootId), whatever the stored
    // fields
    let mut one = match parent.id_shown {
        true => format!(r#"{{"_index":{},"_id":{},"#, string(index), string(parent.id)),
        false => format!(r#"{{"_index":{},"#, string(index)),
    };
    one.push_str(&crate::inner_hits::identity_json(&levels));
    // a nested doc has its own _version doc values; its sequence number
    // stays unassigned (rendered when the response parameters ask)
    one.push_str(&version_and_seq_no(&plan.fetch, fetch, doc, cx.seq_no_render));
    match score.is_nan() {
        true => one.push_str(r#","_score":null"#),
        false => one.push_str(&format!(r#","_score":{}"#, es_data::java_fmt::json_float(score))),
    }
    // the wrapped nested source the sub-phases read (Source.empty when the
    // root has none or the path holds no object)
    let wrapped = match parent.root {
        Some(root) => crate::inner_hits::extract_source(root, &levels)?,
        None => None,
    };
    let empty = || JavaValue::Map(JMap { entries: Vec::new(), hashed: false });
    let render = |v: &JavaValue| {
        let mut text = String::new();
        crate::update::write_value(v, &mut text);
        text
    };
    let source = match (&plan.fetch.source_phase, parent.root) {
        (SourcePhase::Skip, _) | (_, None) => None,
        (SourcePhase::Empty, _) => Some("{}".to_string()),
        (SourcePhase::Raw, _) => Some(match &wrapped {
            Some(w) => crate::inner_hits::extract_nested(w, &levels).map_or_else(|| "{}".to_string(), render),
            None => "{}".to_string(),
        }),
        (SourcePhase::Filter(f), _) => {
            let wrapped_text = render(wrapped.as_ref().unwrap_or(&empty()));
            let filtered = f.filter_map_bytes(wrapped_text.as_bytes())?;
            let filtered = from_node(&es_data::json::parse(&filtered).map_err(|e| internal(e.message))?, false);
            Some(crate::inner_hits::extract_nested(&filtered, &levels).map_or_else(|| "{}".to_string(), render))
        }
    };
    if let Some(src) = source {
        one.push_str(r#","_source":"#);
        one.push_str(&src);
    }
    let stored = &fetch.docs[doc];
    let early = match &plan.fetch.doc_fields {
        Some(p) => {
            let values: Vec<(&str, &StoredValue)> = stored
                .iter()
                .filter_map(|sf| seg_fields.iter().find(|f| f.number == sf.field_number).map(|f| (f.name.as_str(), &sf.value)))
                .collect();
            p.fetch(&values, &fetch.doc_columns, doc, None)?
        }
        None => Vec::new(),
    };
    let fetched = match &plan.fetch.fields {
        Some(fetcher) => {
            let map = wrapped.clone().unwrap_or_else(empty);
            let version = fetch.versions.as_ref().and_then(|v| v[doc].first().copied());
            if !plan.fetch.runtime.is_empty() {
                return Err(EsException::not_supported("fetching runtime fields in nested inner hits is not supported yet"));
            }
            // DocValueFetcher: the nested doc's own doc values
            let doc_values = match fetcher.doc_values() {
                Some(p) => p.fetch(&[], &fetch.field_columns, doc, None)?,
                None => Vec::new(),
            };
            let hit = HitData {
                id: parent.id,
                ignored: &[],
                version,
                tsid: None,
                routing_hash: None,
                runtime: &[],
                doc_values: &doc_values,
            };
            fetcher.fetch(&map, &hit)?
        }
        None => Vec::new(),
    };
    if !early.is_empty() || !fetched.is_empty() {
        crate::fetch_fields::render(&crate::fetch_doc_fields::hit_fields(early, fetched, cx.serialized), &mut one);
    }
    // HighlightPhase: the nested document, its fields read from the
    // wrapped source (or its own stored fields)
    if let Some((highlighter, query)) = plan.highlight.filter(|(h, _)| h.needs_source()) {
        if let Some((name, _)) = highlighter.runtime().first() {
            return Err(EsException::not_supported(format!(
                "highlighting the script values of field [{name}] in the inner hits of a nested query is not supported yet"
            )));
        }
        let map = wrapped.clone().unwrap_or_else(empty);
        let hit =
            HitData { id: parent.id, ignored: &[], version: None, tsid: None, routing_hash: None, runtime: &[], doc_values: &[] };
        let stored_values = match highlighter.reads_stored() {
            true => named_stored(&state.leaves[&(shard, leaf_idx, plan.id)].docs[doc], &reader.leaves[leaf_idx].seg.fields),
            false => Vec::new(),
        };
        let cache = state.highlight_caches.entry((shard, leaf_idx, plan.id)).or_default();
        let mut input = crate::highlight::HitInput {
            reader,
            leaf: leaf_idx,
            doc: doc as i32,
            source: &map,
            hit: &hit,
            stored: &stored_values,
            other_doc: None,
        };
        highlighter.render(&mut input, query, cache, &mut one)?;
    }
    let global = reader.leaves[leaf_idx].doc_base + doc as i32;
    // InnerHitSubContext: the named queries of the inner hits' query, a
    // knn query among them rewritten to its exact query (with the name
    // and the boost it carries)
    let with_knn = |n: &Named| match n {
        Named::Query(q) => holds_knn(q),
        Named::Section(_) => true,
    };
    let named: &[(String, Vec<std::collections::BTreeMap<i32, f32>>)] = if cx.named_defs.iter().any(|(_, n)| with_knn(n)) {
        if !state.named.contains_key(&shard) {
            let mut scores = Vec::with_capacity(cx.named_defs.len());
            for (i, (name, def)) in cx.named_defs.iter().enumerate() {
                let exact = |i: usize, reader: &mut IndexReader| {
                    let (exact_plan, boost) = &cx.knn_exact[i];
                    crate::knn::exact_shard_query(exact_plan, reader, *boost)
                };
                let q = match def {
                    Named::Query(q) if holds_knn(q) => {
                        let mut used = Vec::new();
                        knn_numbers(q, &mut used);
                        let mut inner = vec![Query::MatchNone; cx.knn_exact.len()];
                        for k in used {
                            inner[k] = exact(k, reader)?;
                        }
                        substitute_knn(q, &inner)
                    }
                    Named::Section(j) => exact(cx.knn_in_query + j, reader)?,
                    Named::Query(_) => {
                        scores.push(cx.named[i].clone());
                        continue;
                    }
                };
                scores.push((name.clone(), scores_by_leaf(reader, &q, ES_DEFAULT_SIMILARITY).map_err(search_failure(&q))?));
            }
            state.named.insert(shard, scores);
        }
        &state.named[&shard]
    } else {
        cx.named
    };
    if plan.sort_mark {
        one.push(',');
        one.push_str(crate::aggs::top_hits::SORT_MARK);
    }
    if let Some(matched) = matched_queries_in(named, &reader.leaves, global, cx.named_scores) {
        one.push(',');
        one.push_str(&matched);
    }
    if !plan.children.is_empty() {
        let nested = NestedParent { leaf: leaf_idx, doc, level: Some(plan.path), id: parent.id, id_shown: parent.id_shown, root: parent.root };
        render_inner_hits(reader, shard, index, &nested, plan.children, cx, state, &mut one)?;
    }
    one.push('}');
    Ok(one)
}

/// How hits.total is counted and rendered.
#[derive(Clone, Copy)]
struct TotalHitsOptions {
    /// trackTotalHitsUpTo (SearchContext constants)
    up_to: i32,
    /// rest_total_hits_as_int
    as_int: bool,
}

impl TotalHitsOptions {
    /// SearchPhaseController.TopDocsStats.getTotalHits, then SearchHits'
    /// rendering: `"total":N` as a number (-1 when not tracked), else an
    /// object, absent when not tracked. Shards count up to the limit and
    /// the sum is capped to it, which equals capping the exact sum.
    fn render(self, total: usize) -> String {
        let tracked = match self.up_to {
            TRACK_TOTAL_HITS_DISABLED => None,
            TRACK_TOTAL_HITS_ACCURATE => Some((total, "eq")),
            n if total <= n as usize => Some((total, "eq")),
            n => Some((n as usize, "gte")),
        };
        match (self.as_int, tracked) {
            (true, Some((value, _))) => format!(r#""total":{value},"#),
            (true, None) => r#""total":-1,"#.to_string(),
            (false, Some((value, relation))) => format!(r#""total":{{"value":{value},"relation":"{relation}"}},"#),
            (false, None) => String::new(),
        }
    }
}

/// The request's query as parsed.
enum MainQuery {
    /// the body's or the URL's query (match_all when neither gives one),
    /// with the knn queries inside it (Query::Rewrite(i) stands for the
    /// i-th), its named queries and its inner hits
    Dsl(Query, Vec<KnnRequest>, Vec<(String, Query)>, Vec<crate::inner_hits::InnerHitDef>),
    /// a knn query as the whole of the body's query
    Knn(KnnRequest),
}

/// The request as parsed against one index's field types.
struct Parsed {
    main: MainQuery,
    /// the post_filter (SearchSourceBuilder.postFilter): its query, named
    /// queries and inner hits
    post_filter: Option<(Query, Vec<(String, Query)>, Vec<crate::inner_hits::InnerHitDef>)>,
    /// a query was given (SearchSourceBuilder's sub-searches)
    has_query: bool,
    /// SearchSourceBuilder.isSuggestOnly: a suggest section without a
    /// query, a knn section or aggregations (the shards run no query)
    suggest_only: bool,
    size: usize,
    from: usize,
    /// the size the knn query's k defaults to (the URL's, else the
    /// body's; None when neither sets one)
    request_size: Option<i32>,
    knn: Vec<KnnSearch>,
    /// the body's sort entries, then the URL's
    sort: Vec<SortSpec>,
    track_scores: bool,
    /// the explain option (ExplainPhase), the URL's over the body's
    explain: bool,
    /// the profile option (Profilers)
    profile: bool,
    /// the version and seq_no_primary_term options (FetchVersionPhase,
    /// SeqNoPrimaryTermPhase), the URL's over the body's
    version: bool,
    seq_no: bool,
    search_after: Option<Vec<AfterValue>>,
    /// the body has a retriever (extracted once the indices are resolved)
    retriever: bool,
    /// a sort was given, by the body (an empty one too) or the URL
    sort_given: bool,
    /// min_score and terminate_after
    limits: Limits,
    /// the search's timeout (SearchSourceBuilder.timeout; the URL's
    /// replaces the body's)
    timeout: Option<es_index::settings::TimeMillis>,
    /// the highlight section
    highlight: Option<crate::highlight::HighlightRequest>,
    /// the script_fields section
    script_fields: Vec<ScriptFieldSpec>,
    /// the suggest section
    suggest: Option<crate::suggest::SuggestSection>,
    /// the slice section (SliceBuilder)
    slice: Option<crate::slice::SliceSpec>,
    /// the collapse section (CollapseBuilder)
    collapse: Option<crate::collapse::CollapseSpec>,
    /// the rescore section (an empty array is a section too)
    rescore: Option<Vec<crate::rescore::QueryRescorer>>,
}

/// The URL parameters applied on top of the body's.
#[derive(Clone, Copy)]
struct UrlParams<'a> {
    sort: Option<&'a str>,
    track_scores: Option<bool>,
    explain: Option<bool>,
    profile: Option<bool>,
    version: Option<bool>,
    seq_no: Option<bool>,
    terminate_after: Option<i32>,
    min_score: Option<f32>,
    timeout: Option<es_index::settings::TimeMillis>,
}

/// Parse the body (allowed keys only, in their order), then apply the URL
/// parameters on top of it as parseSearchSource does: `q` replaces the
/// body's query, `size` / `from` (already validated non-negative) replace
/// the body's. The knn section takes its default k from the body's size
/// (KnnSearchBuilder.Builder.build runs inside the body's parse).
#[allow(clippy::too_many_arguments)]
fn parse_request(
    q: Option<Value>,
    size_param: Option<i32>,
    from_param: Option<i32>,
    url: UrlParams,
    body: &[u8],
    types: &dsl::FieldTypes,
    allowed_body: &[&str],
    search_source: bool,
    usage: Option<&mut SearchUsage>,
) -> Result<Parsed, EsException> {
    let root = if body.is_empty() { None } else { Some(body_node(body).map_err(dsl_exception)?) };
    parse_request_root(q, size_param, from_param, url, root.as_ref(), types, allowed_body, search_source, usage)
}

/// parse_request over the body's value
#[allow(clippy::too_many_arguments)]
fn parse_request_root(
    q: Option<Value>,
    size_param: Option<i32>,
    from_param: Option<i32>,
    url: UrlParams,
    root: Option<&JNode>,
    types: &dsl::FieldTypes,
    allowed_body: &[&str],
    search_source: bool,
    mut usage: Option<&mut SearchUsage>,
) -> Result<Parsed, EsException> {
    let mut sort_specs: Vec<SortSpec> = Vec::new();
    let mut track_scores = false;
    let mut explain = false;
    let mut profile = false;
    let (mut version, mut seq_no) = (false, false);
    let mut search_after: Option<Vec<AfterValue>> = None;
    let mut body_size: Option<i32> = None;
    let mut body_from: Option<i32> = None;
    let mut main: Option<MainQuery> = None;
    let mut post_filter = None;
    let mut knn_section: Vec<KnnRequest> = Vec::new();
    let mut retriever = false;
    let mut sort_given = false;
    let mut limits = Limits::default();
    let mut highlight = None;
    let mut script_fields = Vec::new();
    let mut suggest = None;
    let mut slice = None;
    let mut collapse = None;
    let mut rescore = None;
    let mut has_aggs = false;
    let mut pit_given = false;
    let mut timeout = None;
    if let Some(root) = root {
        let JVal::Obj(fields) = &root.val else {
            return Err(dsl_exception(DslError { kind: "parsing_exception", reason: "request body must be an object".into(), to_query_cause: None, caused_by: Vec::new(), exception: None }));
        };
        for (k, node) in fields {
            // a search body is a SearchSourceBuilder (a count body's keys
            // were checked by RestActions.getQueryContent)
            if let Some(e) = search_source.then(|| unknown_source_key(k, node)).flatten() {
                return Err(e);
            }
            if !allowed_body.contains(&k.as_str()) {
                return Err(dsl_exception(DslError {
                    kind: "unsupported_query_exception",
                    reason: format!("request body key [{k}] is not supported yet"),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                }));
            }
            match k.as_str() {
                // RestActions.getQueryContent: a count body's failure to
                // parse other than a ParsingException is wrapped in one
                "query" if !search_source => {
                    main = Some(main_query(node, types).map_err(|e| match e.error_type.as_str() {
                        "x_content_parse_exception" | "illegal_argument_exception" | "number_format_exception" => {
                            EsException::new("parsing_exception", "Failed to parse", 400).with_cause(e)
                        }
                        _ => e,
                    })?)
                }
                "query" => {
                    let (parsed, names) = dsl::collecting_query_usage(|| main_query(node, types));
                    main = Some(parsed?);
                    if let Some(u) = usage.as_deref_mut() {
                        names.iter().for_each(|n| u.track_query_usage(n));
                    }
                }
                // SearchSourceBuilder.parseXContent: parseTopLevelQuery, its
                // query names tracked as the query's are
                "post_filter" => {
                    let (parsed, names) = dsl::collecting_query_usage(|| main_query(node, types));
                    post_filter = Some(match parsed? {
                        MainQuery::Dsl(q, knn, named, defs) if knn.is_empty() => (q, named, defs),
                        _ => return Err(EsException::not_supported("a [knn] query in a [post_filter] is not supported yet")),
                    });
                    if let Some(u) = usage.as_deref_mut() {
                        names.iter().for_each(|n| u.track_query_usage(n));
                    }
                }
                "retriever" => {
                    // a query inside it fails here as the body's query does
                    // (one that needs a mapping fails on the shards)
                    let check = |q: &JNode| match main_query(q, types) {
                        Err(e) if e.error_type != "query_shard_exception" => Err(e),
                        _ => Ok(()),
                    };
                    let (parsed, names) =
                        dsl::collecting_query_usage(|| crate::retriever::parse(node, Some(&check)).map(|_| ()));
                    parsed?;
                    // a rescorer retriever's rescorers
                    // (RescorerBuilder.parseFromXContent), whose failure the
                    // retriever's parser wraps, then rethrows as a
                    // ParsingException of its message
                    if let Some(section) = crate::retriever::rescore_section(node) {
                        crate::rescore::parse(section, types, &mut usage).map_err(|e| {
                            let reason = "[rescorer] failed to parse field [rescore]";
                            let wrapped = EsException::java("x_content_parse_exception", reason).with_cause(e);
                            EsException::new("parsing_exception", reason, 400).with_cause(wrapped)
                        })?;
                    }
                    if let Some(u) = usage.as_deref_mut() {
                        names.iter().for_each(|n| u.track_query_usage(n));
                        // RetrieverParserContext.trackRetrieverUsage, once
                        // the retriever parsed
                        if let JVal::Obj(f) = &node.val {
                            if let Some((name, _)) = f.first() {
                                u.track_retriever_usage(name);
                            }
                        }
                    }
                    retriever = true;
                }
                "terminate_after" => {
                    let n = crate::documents::int_value(node)?;
                    limits.terminate_after = crate::search_params::terminate_after(n)?;
                }
                "min_score" => limits.min_score = Some(float_value(node)?),
                // SearchSourceBuilder: TimeValue.parseTimeValue(parser.text())
                "timeout" => {
                    let text = match &node.val {
                        JVal::Str(s) => s.clone(),
                        JVal::Num { raw, .. } => raw.clone(),
                        JVal::Bool(b) => b.to_string(),
                        // an object, array or null is an unknown key, above
                        _ => return Err(unknown_source_key(k, node).unwrap_or_else(|| internal("a timeout value"))),
                    };
                    timeout = Some(crate::search_cancel::parse_body_timeout(&text)?);
                }
                "highlight" => highlight = Some(crate::highlight::parse(node)?),
                "script_fields" => {
                    script_fields = parse_script_fields(node)?;
                    if let Some(u) = usage.as_deref_mut() {
                        u.track_section_usage("script_fields");
                    }
                }
                "suggest" => suggest = Some(crate::suggest::parse(node)?),
                "slice" => slice = Some(crate::slice::parse(node)?),
                "collapse" => collapse = Some(crate::collapse::parse(node)?),
                // RescorerBuilder.parseFromXContent, each entry in turn
                "rescore" => rescore = Some(crate::rescore::parse(node, types, &mut usage)?),
                // PointInTimeBuilder.fromXContent (its id is read when the
                // search resolves its shards)
                "pit" => {
                    crate::pit::parse_pit(node)?;
                    pit_given = true;
                }
                // SearchSourceBuilder.runtimeMappings: an object (a value
                // token is an unknown key, refused above), parsed against
                // each index's mapping (translate)
                "runtime_mappings" => {}
                "size" | "from" => {
                    // XContentParser.intValue of a value token (any other
                    // token is a key the builder does not know for it)
                    if let Some(e) = unknown_source_key(k, node) {
                        return Err(e);
                    }
                    let n = crate::documents::int_value(node)?;
                    if n < 0 {
                        // SearchSourceBuilder.from / size word this differently
                        let reason = if k == "from" {
                            format!("[from] parameter cannot be negative but was [{n}]")
                        } else {
                            format!("[size] parameter cannot be negative, found [{n}]")
                        };
                        return Err(dsl_exception(DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }));
                    }
                    if k == "size" {
                        body_size = Some(n);
                    } else {
                        body_from = Some(n);
                    }
                }
                "knn" => knn_section = crate::knn::parse_section(node)?,
                "sort" => {
                    sort_specs = sort::parse_body(node)?;
                    sort_given = true;
                }
                "track_scores" => track_scores = sort::parse_track_scores(node)?,
                // parser.booleanValue(), as track_scores
                "explain" => explain = sort::parse_track_scores(node)?,
                "profile" => profile = sort::parse_track_scores(node)?,
                // parser.booleanValue(), as track_scores
                "version" => version = sort::parse_track_scores(node)?,
                "seq_no_primary_term" => seq_no = sort::parse_track_scores(node)?,
                // the stats groups the shards count the search in (read
                // again by body_stats_groups): strings only
                "stats" => {
                    if let JVal::Arr(items) = &node.val {
                        if let Some(bad) = items.iter().find(|i| !matches!(i.val, JVal::Str(_))) {
                            return Err(EsException::parsing(
                                bad.line,
                                bad.column,
                                format!("Expected [VALUE_STRING] in [stats] but found [{}]", bad.val.token_name()),
                            ));
                        }
                    }
                }
                "search_after" => search_after = Some(sort::parse_search_after(node)?),
                // resolved against the indices once they are known
                // (resolve_index_boosts)
                "indices_boost" => {
                    parse_index_boosts(node)?;
                }
                // AggregatorFactories.parseAggregators, in the body's order
                // (body_aggs keeps the result); _source, fields and
                // track_total_hits are parsed by search_params
                "aggs" | "aggregations" => {
                    has_aggs = true;
                    crate::aggs::parse_aggs(&crate::admin::to_value(node)).map_err(dsl_exception)?;
                }
                _ => {}
            }
            if search_source {
                if let Some(u) = usage.as_deref_mut() {
                    track_section_usage(k, node, u);
                }
            }
        }
    }
    let knn = crate::knn::build_section(knn_section, body_size.unwrap_or(-1))?;
    let mut has_query = main.is_some();
    if let Some(v) = q {
        let query = dsl::parse_query(&serde_json::json!({ "query_string": v }), types).map_err(dsl_exception)?;
        main = Some(MainQuery::Dsl(query, Vec::new(), Vec::new(), Vec::new()));
        has_query = true;
    }
    // URL parameters take precedence over the body; the URL's sort
    // entries follow the body's
    if let Some(s) = url.sort {
        sort_specs.extend(sort::parse_url(s));
    }
    if let Some(t) = url.track_scores {
        track_scores = t;
    }
    explain = url.explain.unwrap_or(explain);
    profile = url.profile.unwrap_or(profile);
    version = url.version.unwrap_or(version);
    seq_no = url.seq_no.unwrap_or(seq_no);
    sort_given |= url.sort.is_some();
    // SearchRequest.rewrite: a sorted search over a point in time breaks
    // ties on _shard_doc (unmapped_type long), unless its last sort is that
    // field already or its search_after values leave the tiebreaker out
    if pit_given
        && !sort_specs.is_empty()
        && search_after.as_ref().is_none_or(|a| a.len() == sort_specs.len() + 1)
        && !matches!(sort_specs.last(), Some(SortSpec::Field(f)) if f.field == sort::SHARD_DOC)
    {
        sort_specs.push(SortSpec::Field(sort::FieldSort::pit_tiebreaker()));
    }
    if let Some(t) = url.terminate_after {
        limits.terminate_after = t;
    }
    if let Some(m) = url.min_score {
        limits.min_score = Some(m);
    }
    if url.timeout.is_some() {
        timeout = url.timeout;
    }
    // the profiler records the post filter's weight beside the query's
    if profile && post_filter.is_some() {
        return Err(EsException::not_supported("[profile] of a search with a [post_filter] is not supported yet"));
    }
    let request_size = size_param.or(body_size);
    Ok(Parsed {
        main: main.unwrap_or(MainQuery::Dsl(Query::MatchAll, Vec::new(), Vec::new(), Vec::new())),
        post_filter,
        has_query,
        suggest_only: suggest.is_some() && knn.is_empty() && !has_aggs && !has_query,
        size: request_size.map_or(10, |n| n as usize),
        from: from_param.or(body_from).map_or(0, |n| n as usize),
        request_size,
        knn,
        sort: sort_specs,
        track_scores,
        explain,
        profile,
        version,
        seq_no,
        search_after,
        retriever,
        sort_given,
        limits,
        timeout,
        highlight,
        script_fields,
        suggest,
        slice,
        collapse,
        rescore,
    })
}

/// SearchSourceBuilder.IndexBoost(XContentParser), for each element of
/// the indices_boost array: an object of one index expression and its
/// boost (XContentParser.floatValue of a number).
fn parse_index_boosts(node: &JNode) -> Result<Vec<(String, f32)>, EsException> {
    let JVal::Arr(items) = &node.val else { return Ok(Vec::new()) };
    let expected = |at: (usize, usize), want: &str, found: &str, within: &str| {
        EsException::parsing(at.0, at.1, format!("Expected [{want}] in [{within}] but found [{found}]"))
    };
    let mut boosts = Vec::with_capacity(items.len());
    for item in items {
        let JVal::Obj(fields) = &item.val else {
            // parser.currentName() of an array element: Jackson names none
            return Err(expected((item.line, item.column), "START_OBJECT", item.val.token_name(), "null"));
        };
        let Some((index, value)) = fields.first() else {
            return Err(expected(item.end, "FIELD_NAME", "END_OBJECT", "indices_boost"));
        };
        let JVal::Num { raw, .. } = &value.val else {
            return Err(expected((value.line, value.column), "VALUE_NUMBER", value.val.token_name(), "indices_boost"));
        };
        if let Some((_, second)) = fields.get(1) {
            let at = second.key.unwrap_or((second.line, second.column));
            return Err(expected(at, "END_OBJECT", "FIELD_NAME", "indices_boost"));
        }
        let boost = raw.parse::<f32>().map_err(internal)?;
        boosts.push((index.clone(), boost));
    }
    Ok(boosts)
}

/// SearchSourceBuilder.query() as the request gives it: the URL's `q`
/// (a query_string query) or the body's query, as JSON.
fn original_query(request: &ShardRequest) -> Result<Option<String>, EsException> {
    if let Some(q) = &request.q {
        return Ok(Some(serde_json::json!({ "query_string": q }).to_string()));
    }
    if request.body.is_empty() {
        return Ok(None);
    }
    body_member(request, "query")
}

/// The body's member of the key, as JSON.
fn body_member(request: &ShardRequest, key: &str) -> Result<Option<String>, EsException> {
    body_member_of(&request.body, key)
}

/// A search body's member of the key, as JSON.
fn body_member_of(body: &[u8], key: &str) -> Result<Option<String>, EsException> {
    if body.is_empty() {
        return Ok(None);
    }
    let root = body_node(body).map_err(dsl_exception)?;
    let JVal::Obj(fields) = &root.val else { return Ok(None) };
    Ok(fields.iter().find(|(k, _)| k == key).map(|(_, node)| {
        let mut out = String::new();
        crate::retriever::write(node, &mut out);
        out
    }))
}

/// forCollapsing over a shard's collected docs (`all`, best score first):
/// the best doc of each of the best `top_n` groups with its group value,
/// and the shard's max score (relevance: the best group's; a sort: the
/// best of every doc with track_scores, none without).
fn collapse_top(
    reader: &mut IndexReader,
    translated: &Translated,
    all: &[Hit],
    field_data: Option<&es_index::fielddata::FieldDataCache>,
    shard: usize,
    top_n: usize,
) -> Result<(Vec<SortedHit>, Vec<crate::collapse::GroupKey>, Option<f32>), EsException> {
    let plan = translated.collapse.as_ref().expect("a collapse");
    let relevance = ShardSort::relevance();
    let sort = translated.sort.as_ref().unwrap_or(&relevance);
    sort.check_missing()?;
    let docs = sort.top_docs(reader, field_data, all, None, None, shard, usize::MAX)?;
    let mut selector = crate::collapse::GroupSelector::new(plan);
    let reader = &*reader;
    let after = translated.search_after.as_deref();
    let top = crate::collapse::top_groups(sort, docs, &mut |doc| selector.key(reader, doc), after, top_n)?;
    let max_score = match &translated.sort {
        None => top.first().map(|(h, _)| h.score),
        Some(_) if translated.track_scores => all.iter().map(|h| h.score).reduce(f32::max),
        Some(_) => None,
    };
    let (hits, keys) = top.into_iter().unzip();
    Ok((hits, keys, max_score))
}

/// The body's query (or a retriever's): a knn query as the whole query,
/// else the query DSL with the knn queries nested in it.
/// The DSL translator reads unlocated values: an unknown query's error
/// gets the location the parser reports it at, the value of the first key
/// (in document order) that names it.
pub(crate) fn locate_unknown_query(mut e: EsException, node: &JNode) -> EsException {
    fn find<'n>(n: &'n JNode, key: &str) -> Option<&'n JNode> {
        match &n.val {
            JVal::Obj(fields) => fields.iter().find_map(|(k, v)| {
                if k == key && matches!(v.val, JVal::Obj(_)) {
                    Some(v)
                } else {
                    find(v, key)
                }
            }),
            JVal::Arr(items) => items.iter().find_map(|i| find(i, key)),
            _ => None,
        }
    }
    if e.error_type != "parsing_exception" || e.parse_location.is_some() {
        return e;
    }
    let Some(name) = e.reason.strip_prefix("unknown query [").and_then(|r| r.split(']').next()).map(str::to_string) else {
        return e;
    };
    if let Some(at) = find(node, &name) {
        e.parse_location = Some((at.line, at.column));
        if let Some(cause) = e.caused_by.as_deref_mut().filter(|c| c.error_type == "named_object_not_found_exception") {
            cause.reason = format!("[{}:{}] {}", at.line, at.column, cause.reason);
        }
    }
    e
}

fn main_query(node: &JNode, types: &dsl::FieldTypes) -> Result<MainQuery, EsException> {
    Ok(match knn_query(node) {
        Some(inner) => {
            let knn = crate::knn::parse_query(inner)?;
            dsl::track_query_usage("knn");
            MainQuery::Knn(knn)
        }
        None => {
            let value = crate::admin::to_value(node);
            let parsed = dsl::parse_search_query(&value, types).map_err(|e| locate_unknown_query(dsl_exception(e), node))?;
            let mut bodies = Vec::with_capacity(parsed.knn_count);
            nested_knn_bodies(node, &mut bodies);
            assert_eq!(bodies.len(), parsed.knn_count, "the knn queries the DSL translator met");
            let mut nested: Vec<KnnRequest> = bodies
                .into_iter()
                .map(|(name, body)| match name {
                    "dense_vector" => crate::knn::parse_nested_dense_vector(body),
                    _ => crate::knn::parse_nested_query(body),
                })
                .collect::<Result<_, _>>()?;
            for (request, scope) in nested.iter_mut().zip(parsed.knn_scopes) {
                request.nested_scope = scope;
            }
            MainQuery::Dsl(parsed.query, nested, parsed.named, parsed.inner_hits)
        }
    })
}

/// The sections SearchSourceBuilder.parseXContent counts for a body key
/// it parsed, under its conditions (a sort given as an array counts no
/// section; the aggregations count under `aggs`).
fn track_section_usage(key: &str, node: &JNode, usage: &mut SearchUsage) {
    let non_empty = |n: &JNode| matches!(&n.val, JVal::Arr(items) if !items.is_empty());
    match (key, &node.val) {
        ("terminate_after" | "min_score", _) => usage.track_section_usage(key),
        // FetchSourceContext: not fetched, or includes or excludes given
        ("_source", JVal::Bool(fetch)) => {
            if !fetch {
                usage.track_section_usage(key)
            }
        }
        ("_source", JVal::Str(_)) => usage.track_section_usage(key),
        ("_source", JVal::Arr(_)) => {
            if non_empty(node) {
                usage.track_section_usage(key)
            }
        }
        ("_source", JVal::Obj(fields)) => {
            let given = fields.iter().any(|(k, v)| {
                matches!(k.as_str(), "includes" | "include" | "excludes" | "exclude")
                    && (matches!(v.val, JVal::Str(_)) || non_empty(v))
            });
            if given {
                usage.track_section_usage(key)
            }
        }
        // StoredFieldsContext: _none_, or field names
        ("stored_fields", JVal::Str(_)) => usage.track_section_usage(key),
        ("stored_fields" | "docvalue_fields" | "fields" | "stats" | "indices_boost", JVal::Arr(_)) => {
            if non_empty(node) {
                usage.track_section_usage(key)
            }
        }
        // sort(String): the score or a field; an object holds one sort
        // builder per key
        ("sort", JVal::Str(s)) => usage.track_section_usage_with(key, sort_builder_name(s)),
        ("sort", JVal::Obj(fields)) => {
            for (name, _) in fields {
                usage.track_section_usage_with(key, sort_builder_name(name));
            }
        }
        ("query" | "post_filter" | "retriever" | "search_after" | "knn", _) => usage.track_section_usage(key),
        // a collapse with its field
        ("collapse", JVal::Obj(fields)) => {
            if fields.iter().any(|(k, _)| k == "field") {
                usage.track_section_usage(key)
            }
        }
        ("aggs" | "aggregations", JVal::Obj(fields)) => {
            if !fields.is_empty() {
                usage.track_section_usage("aggs")
            }
        }
        _ => {}
    }
}

/// SortBuilder.name() of the builder SortBuilder.fromXContent makes for a
/// sort key.
fn sort_builder_name(key: &str) -> &'static str {
    match key {
        "_score" => "_score",
        "_geo_distance" | "_geoDistance" => "_geo_distance",
        "_script" => "_script",
        _ => "field_sort",
    }
}

/// XContentParser.floatValue on a body value (SearchSourceBuilder's
/// min_score): a string through Float.parseFloat, a number's text the
/// same way, a boolean not numeric.
fn float_value(node: &JNode) -> Result<f32, EsException> {
    match &node.val {
        JVal::Num { raw, .. } => es_data::document::java_parse_float(raw).map_err(Into::into),
        JVal::Str(s) => es_data::document::java_parse_float(s).map_err(Into::into),
        _ => Err(crate::documents::not_numeric(node)),
    }
}

/// A query object whose one key is `knn` with an object value: that
/// object (other query shapes go to the query DSL, which reports them).
fn knn_query(node: &JNode) -> Option<&JNode> {
    match &node.val {
        JVal::Obj(fields) if fields.len() == 1 && fields[0].0 == "knn" && matches!(fields[0].1.val, JVal::Obj(_)) => Some(&fields[0].1),
        _ => None,
    }
}

/// The bodies of the knn queries inside a query, in the order the DSL
/// translator meets them (dsl::parse_search_query): the clauses of a bool
/// in document order, a nested query's query, a constant_score's filter,
/// a dis_max's queries; a repeated key where serde_json keeps it (its
/// first position, its last value).
pub(crate) fn nested_knn_bodies<'a>(node: &'a JNode, out: &mut Vec<(&'a str, &'a JNode)>) {
    let JVal::Obj(fields) = &node.val else { return };
    let [(name, body)] = fields.as_slice() else { return };
    let JVal::Obj(members) = &body.val else { return };
    let mut keys: Vec<&str> = Vec::new();
    for (k, _) in members {
        if !keys.contains(&k.as_str()) {
            keys.push(k);
        }
    }
    let last = |key: &str| members.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
    let queries = |v: &'a JNode, out: &mut Vec<(&'a str, &'a JNode)>| match &v.val {
        JVal::Arr(items) => items.iter().for_each(|q| nested_knn_bodies(q, out)),
        JVal::Obj(_) => nested_knn_bodies(v, out),
        _ => {}
    };
    match name.as_str() {
        "knn" | "dense_vector" => out.push((name.as_str(), body)),
        "bool" | "dis_max" => {
            let containers: &[&str] =
                if name == "bool" { &["must", "should", "must_not", "filter"] } else { &["queries"] };
            for key in keys.into_iter().filter(|k| containers.contains(k)) {
                queries(last(key).expect("a member"), out);
            }
        }
        "nested" | "constant_score" | "script_score" => {
            let key = if name == "constant_score" { "filter" } else { "query" };
            if let Some(v) = last(key).filter(|v| matches!(v.val, JVal::Obj(_))) {
                nested_knn_bodies(v, out);
            }
        }
        // FunctionScoreQueryBuilder.fromXContent parses each query and
        // each function's filter as it meets them
        "function_score" => {
            for (k, v) in members {
                match (k.as_str(), &v.val) {
                    ("query", JVal::Obj(_)) => nested_knn_bodies(v, out),
                    ("functions", JVal::Arr(items)) => {
                        for item in items {
                            let JVal::Obj(entry) = &item.val else { continue };
                            for (fk, fv) in entry {
                                if fk == "filter" && matches!(fv.val, JVal::Obj(_)) {
                                    nested_knn_bodies(fv, out);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// The request's stats groups (SearchSourceBuilder's `stats` strings).
fn body_stats_groups(body: &[u8]) -> Vec<String> {
    if body.is_empty() {
        return Vec::new();
    }
    let Ok(JNode { val: JVal::Obj(fields), .. }) = body_node(body) else {
        return Vec::new();
    };
    let mut groups = Vec::new();
    for (k, v) in &fields {
        if k == "stats" {
            if let JVal::Arr(items) = &v.val {
                groups = items.iter().filter_map(|i| if let JVal::Str(g) = &i.val { Some(g.clone()) } else { None }).collect();
            }
        }
    }
    groups
}

/// The body has a knn section.
/// How a search takes part in a scroll.
/// SearchRequest.DEFAULT_BATCHED_REDUCE_SIZE
const DEFAULT_BATCHED_REDUCE_SIZE: i32 = 512;

/// QueryPhaseResultConsumer.consume over `results` shard results arriving
/// one after another: a result that finds the buffer (with the pending
/// partial reduce counted) at `batch` results turns it into a partial
/// reduce and starts the next buffer; the final reduce makes one more.
/// (Elasticsearch's shards answer concurrently, and a shard that answers
/// after another and matches nothing gives an empty result that no
/// buffer holds: the count is that of the shards answering in order.)
fn reduce_phases(results: usize, batch: usize) -> usize {
    let (mut buffered, mut partial, mut merges) = (0, false, 0);
    for _ in 0..results {
        if buffered + usize::from(partial) >= batch {
            partial = true;
            merges += 1;
            buffered = 0;
        }
        buffered += 1;
    }
    merges + 1
}

pub(crate) enum ScrollPhase<'a> {
    None,
    /// the search opens a scroll, its contexts kept this long (ms)
    Open(i64),
    /// a later round, over the scroll's contexts
    Round(&'a mut Round),
}

/// The paging of a sorted shard search: a scroll round's last emitted
/// FieldDoc (its values, then its doc), else search_after's values.
fn sort_after<'a>(last: &'a Option<LastEmitted>, search_after: Option<&'a [SortValue]>) -> (Option<&'a [SortValue]>, Option<i32>) {
    match last {
        Some(LastEmitted::Fields { doc, values }) => (Some(values), Some(*doc)),
        _ => (search_after, None),
    }
}

/// TopScoreDocCollector's paging after a ScoreDoc: lower scores, and on an
/// equal score the later docs.
fn retain_after(hits: &mut Vec<Hit>, last: &Option<LastEmitted>) {
    if let Some(LastEmitted::Score { doc, score }) = last {
        hits.retain(|h| h.score < *score || (h.score == *score && h.doc > *doc));
    }
}

fn body_has_knn(body: &[u8]) -> bool {
    matches!(body_node(body), Ok(JNode { val: JVal::Obj(fields), .. }) if fields.iter().any(|(k, _)| k == "knn"))
}

/// The body parsed the way ES reads it (comments allowed; syntax errors
/// were reported by search_params' read of the same body).
/// SearchSourceBuilder.parseXContent of a source alone (a search
/// template's rendering): what parsing it rejects, no index's mapping at
/// hand (each field reads as unmapped).
pub(crate) fn parse_source_only(root: &JNode) -> Result<(), EsException> {
    let mut kinds = dsl::FieldMap::new();
    kinds.parse_only = true;
    let url = UrlParams {
        sort: None,
        track_scores: None,
        explain: None,
        profile: None,
        version: None,
        seq_no: None,
        terminate_after: None,
        min_score: None,
        timeout: None,
    };
    parse_request_root(None, None, None, url, Some(root), &dsl::FieldTypes::Mapping(&kinds), SEARCH_BODY_KEYS, true, None).map(|_| ())
}

fn body_node(body: &[u8]) -> Result<JNode, DslError> {
    es_data::json::parse(body).map_err(|e| DslError { kind: "x_content_parse_exception", reason: e.message, to_query_cause: None, caused_by: Vec::new(), exception: None })
}

/// SearchSourceBuilder.toXContent as a profile's request reports it: the
/// body's sections in the builder's order, each as its builder prints it
/// where this node prints it (DIVERGENCES D-0077: as given otherwise),
/// track_total_hits false as -1.
fn profile_source(body: &[u8]) -> Option<String> {
    const ORDER: &[&str] = &[
        "from", "size", "timeout", "terminate_after", "retriever", "query", "post_filter", "knn", "rank", "min_score",
        "version", "seq_no_primary_term", "explain", "profile", "_source", "stored_fields", "docvalue_fields", "fields",
        "script_fields", "sort", "track_scores", "track_total_hits", "search_after", "slice", "indices_boost",
        "aggregations", "highlight", "suggest", "rescore", "stats", "ext", "collapse", "pit", "runtime_mappings",
    ];
    let body = body_value(body).ok()?;
    let o = body.as_object()?;
    let mut entries: Vec<(usize, String)> = Vec::new();
    for (k, v) in o {
        let key = if k == "aggs" { "aggregations" } else { k.as_str() };
        let rank = ORDER.iter().position(|o| *o == key).unwrap_or(ORDER.len());
        let printed = match key {
            "query" | "post_filter" => crate::query_builder_json::render_query(v),
            "track_total_hits" if v == &Value::Bool(false) => Some("-1".to_string()),
            "track_total_hits" if v == &Value::Bool(true) => Some(i32::MAX.to_string()),
            "stored_fields" => printed_stored_fields(v),
            "fields" | "docvalue_fields" => printed_field_list(v),
            "sort" => printed_sort(v),
            "rescore" => printed_rescore(v),
            "knn" => printed_knn(v),
            "script_fields" => printed_script_fields(v),
            _ => None,
        };
        let value = printed.unwrap_or_else(|| serde_json::to_string(v).unwrap_or_default());
        entries.push((rank, format!("{}:{value}", crate::json::string(key))));
    }
    entries.sort_by_key(|e| e.0);
    Some(format!("{{{}}}", entries.into_iter().map(|e| e.1).collect::<Vec<_>>().join(",")))
}

/// StoredFieldsContext.toXContent: one field as a string, else an array.
fn printed_stored_fields(v: &Value) -> Option<String> {
    let names: Vec<&str> = match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().map(Value::as_str).collect::<Option<_>>()?,
        _ => return None,
    };
    Some(match names.as_slice() {
        [one] => crate::json::string(one),
        _ => format!("[{}]", names.iter().map(|n| crate::json::string(n)).collect::<Vec<_>>().join(",")),
    })
}

/// FieldAndFormat.toXContent of each entry: field, format, include_unmapped.
fn printed_field_list(v: &Value) -> Option<String> {
    let mut out = Vec::new();
    for e in v.as_array()? {
        let (field, format, unmapped) = match e {
            Value::String(f) => (f.as_str(), None, None),
            Value::Object(o) if o.keys().all(|k| matches!(k.as_str(), "field" | "format" | "include_unmapped")) => {
                let format = match o.get("format") {
                    Some(f) => Some(f.as_str()?),
                    None => None,
                };
                let unmapped = match o.get("include_unmapped") {
                    Some(u) => Some(u.as_bool()?),
                    None => None,
                };
                (o.get("field")?.as_str()?, format, unmapped)
            }
            _ => return None,
        };
        let mut entry = format!(r#"{{"field":{}"#, crate::json::string(field));
        if let Some(f) = format {
            entry.push_str(&format!(r#","format":{}"#, crate::json::string(f)));
        }
        if let Some(u) = unmapped {
            entry.push_str(&format!(r#","include_unmapped":{u}"#));
        }
        entry.push('}');
        out.push(entry);
    }
    Some(format!("[{}]", out.join(",")))
}

/// FieldSortBuilder and ScoreSortBuilder.toXContent of sorts given by name
/// and order only: `{"name":{"order":...}}` (by score descending, by a
/// field ascending, by default).
fn printed_sort(v: &Value) -> Option<String> {
    let entries: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        e => vec![e],
    };
    let mut out = Vec::new();
    for e in entries {
        let (name, order) = match e {
            Value::String(n) => (n.as_str(), None),
            Value::Object(o) if o.len() == 1 => {
                let (n, spec) = o.iter().next()?;
                match spec {
                    Value::String(order) => (n.as_str(), Some(order.as_str())),
                    Value::Object(so) if so.len() == 1 => (n.as_str(), Some(so.get("order")?.as_str()?)),
                    _ => return None,
                }
            }
            _ => return None,
        };
        if name == "_script" || name == "_geo_distance" {
            return None;
        }
        let order = match order.map(str::to_lowercase) {
            Some(o) if o == "asc" || o == "desc" => o,
            Some(_) => return None,
            None if name == "_score" => "desc".to_string(),
            None => "asc".to_string(),
        };
        out.push(format!(r#"{{{}:{{"order":{}}}}}"#, crate::json::string(name), crate::json::string(&order)));
    }
    Some(format!("[{}]", out.join(",")))
}

/// RescorerBuilder.toXContent of query rescorers: the window, then the
/// rescore query, its weights and score mode.
fn printed_rescore(v: &Value) -> Option<String> {
    let entries: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        e => vec![e],
    };
    let mut out = Vec::new();
    for e in entries {
        let o = e.as_object()?;
        if o.keys().any(|k| k != "window_size" && k != "query") {
            return None;
        }
        let q = o.get("query")?.as_object()?;
        if q.keys().any(|k| !matches!(k.as_str(), "rescore_query" | "query_weight" | "rescore_query_weight" | "score_mode")) {
            return None;
        }
        let weight = |k: &str| -> Option<String> {
            Some(es_data::java_fmt::java_float(match q.get(k) {
                None => 1.0,
                Some(w) => w.as_f64()? as f32,
            }))
        };
        let mode = match q.get("score_mode") {
            None => "total".to_string(),
            Some(m) => m.as_str()?.to_lowercase(),
        };
        if !matches!(mode.as_str(), "total" | "multiply" | "avg" | "max" | "min") {
            return None;
        }
        let mut entry = String::from("{");
        if let Some(w) = o.get("window_size") {
            entry.push_str(&format!(r#""window_size":{},"#, w.as_i64()?));
        }
        entry.push_str(&format!(
            r#""query":{{"rescore_query":{},"query_weight":{},"rescore_query_weight":{},"score_mode":{}}}}}"#,
            crate::query_builder_json::render_query(q.get("rescore_query")?)?,
            weight("query_weight")?,
            weight("rescore_query_weight")?,
            crate::json::string(&mode)
        ));
        out.push(entry);
    }
    Some(format!("[{}]", out.join(",")))
}

/// KnnSearchBuilder.toXContent of entries holding a field, k,
/// num_candidates and a query vector only (floats).
fn printed_knn(v: &Value) -> Option<String> {
    let entries: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        e => vec![e],
    };
    let mut out = Vec::new();
    for e in entries {
        let o = e.as_object()?;
        if o.keys().any(|k| !matches!(k.as_str(), "field" | "k" | "num_candidates" | "query_vector")) {
            return None;
        }
        let vector: Vec<String> = o
            .get("query_vector")?
            .as_array()?
            .iter()
            .map(|x| x.as_f64().map(|f| es_data::java_fmt::java_float(f as f32)))
            .collect::<Option<_>>()?;
        out.push(format!(
            r#"{{"field":{},"k":{},"num_candidates":{},"query_vector":[{}]}}"#,
            crate::json::string(o.get("field")?.as_str()?),
            o.get("k")?.as_i64()?,
            o.get("num_candidates")?.as_i64()?,
            vector.join(",")
        ));
    }
    Some(format!("[{}]", out.join(",")))
}

/// SearchSourceBuilder.ScriptField.toXContent: each inline script with its
/// language, and ignore_failure.
fn printed_script_fields(v: &Value) -> Option<String> {
    let mut out = Vec::new();
    for (name, spec) in v.as_object()? {
        let o = spec.as_object()?;
        if o.keys().any(|k| k != "script" && k != "ignore_failure") {
            return None;
        }
        let script = match o.get("script")? {
            Value::String(source) => format!(r#"{{"source":{},"lang":"painless"}}"#, crate::json::string(source)),
            Value::Object(s) if s.keys().all(|k| k == "source" || k == "lang") => format!(
                r#"{{"source":{},"lang":{}}}"#,
                crate::json::string(s.get("source")?.as_str()?),
                crate::json::string(s.get("lang").map_or(Some("painless"), Value::as_str)?)
            ),
            _ => return None,
        };
        let ignore = o.get("ignore_failure").map_or(Some(false), Value::as_bool)?;
        out.push(format!(r#"{}:{{"script":{script},"ignore_failure":{ignore}}}"#, crate::json::string(name)));
    }
    Some(format!("{{{}}}", out.join(",")))
}

/// RestSearchAction.checkSearchType's failure.
fn knn_search_type() -> EsException {
    EsException::illegal_argument(
        "cannot set [search_type] when using [knn] search, since the search type is determined automatically",
    )
}

/// What the REST layer checks of a search before it runs, for
/// RestMultiSearchAction, which checks every item before any runs: the
/// body parses (SearchSourceBuilder.parseXContent) and
/// RestSearchAction.validateSearchRequest's search type check passes,
/// else the
/// request fails; SearchRequest.validate's errors are returned, to be
/// gathered over the items. A failure only a mapping raises is a shard's,
/// left to the item's run.
pub(crate) fn rest_checks(params: &SearchParams, index: Option<&str>) -> Result<Vec<String>, EsException> {
    if params.search_type_param && body_has_knn(&params.body) {
        return Err(knn_search_type());
    }
    let (request, stored_errors) = ShardRequest::of(params, index, true, params.scroll.is_some());
    let no_mapping = Kinds::coordinator();
    let types = dsl::FieldTypes::Mapping(&no_mapping);
    if let Err(e) = request.parse(&types) {
        if e.error_type != "query_shard_exception" {
            return Err(e);
        }
    }
    Ok(request.validation_errors(&types, &stored_errors))
}

/// The body has a `pit` object (SearchSourceBuilder.pointInTimeBuilder).
fn body_names_pit(body: &[u8]) -> bool {
    if body.is_empty() {
        return false;
    }
    match es_data::json::parse(body) {
        Ok(root) => match &root.val {
            JVal::Obj(fields) => fields.iter().any(|(k, n)| k == "pit" && matches!(n.val, JVal::Obj(_))),
            _ => false,
        },
        Err(_) => false,
    }
}

/// RestActions.parseTopLevelQuery of an open point in time's index
/// filter: the query parses as a search body's would.
pub(crate) fn rest_parse_query(query: &Value) -> Result<(), EsException> {
    let body = serde_json::to_vec(&serde_json::json!({ "query": query })).expect("json");
    let params = SearchParams { body, ..SearchParams::default() };
    let (request, _) = ShardRequest::of(&params, None, true, false);
    match request.parse(&dsl::FieldTypes::Mapping(&Kinds::coordinator())) {
        Err(e) if e.error_type != "query_shard_exception" => Err(e),
        _ => Ok(()),
    }
}

/// The body read as JSON the way ES reads it (comments allowed; syntax
/// errors were reported by search_params' read of the same body).
fn body_value(body: &[u8]) -> Result<Value, DslError> {
    es_data::json::parse(body)
        .map(|root| crate::admin::to_value(&root))
        .map_err(|e| DslError { kind: "x_content_parse_exception", reason: e.message, to_query_cause: None, caused_by: Vec::new(), exception: None })
}

/// The body's aggregations; None when it has no aggs / aggregations key.
pub(crate) fn body_aggs(body: &[u8]) -> Result<Option<AggRequest>, DslError> {
    if body.is_empty() {
        return Ok(None);
    }
    let body = body_value(body)?;
    body.get("aggs").or_else(|| body.get("aggregations")).map(crate::aggs::parse_aggs).transpose()
}

mod validate_query;

#[cfg(test)]
mod tests {

    /// SearchPhaseExecutionException: the shard failures grouped by index,
    /// message and type; a 502 to 504 status first, else the last of 500
    /// or more, else the first failure's
    #[test]
    fn all_shards_failed_groups_the_failures() {
        let bad = |reason: &str| EsException::new("illegal_argument_exception", reason, 400);
        let e = all_shards_failed("query", "n1", vec![(0, "i".into(), bad("x")), (1, "i".into(), bad("x")), (0, "j".into(), bad("x"))]);
        assert_eq!((e.error_type.as_str(), e.reason.as_str(), e.status), ("search_phase_execution_exception", "all shards failed", 400));
        assert_eq!(e.root_causes.len(), 2);
        // an ElasticsearchException's failure is no cause of its own
        assert!(e.caused_by.is_none());
        // a plain exception's is wrapped as guessRootCauses wraps it
        let java = all_shards_failed("query", "n1", vec![(0, "i".into(), EsException::illegal_argument("x"))]);
        let wrapper = java.caused_by.as_deref().unwrap();
        assert!(wrapper.is_elasticsearch);
        assert_eq!((wrapper.error_type.as_str(), wrapper.reason.as_str()), ("illegal_argument_exception", "x"));
        assert_eq!(wrapper.caused_by.as_deref().unwrap().reason, "x");
        let own = e.own_xcontent.as_deref().unwrap();
        assert!(own.starts_with(r#""phase":"query","grouped":true,"failed_shards":[{"shard":0,"index":"i","node":"n1","reason":{"#), "{own}");
        assert!(own.contains(r#"{"shard":0,"index":"j","node":"n1""#), "{own}");
        let status = |statuses: &[u16]| {
            let failures = statuses.iter().enumerate().map(|(i, &s)| (i as u32, "i".to_string(), EsException::new("e", i.to_string(), s))).collect();
            all_shards_failed("fetch", "n1", failures).status
        };
        assert_eq!(status(&[400, 404]), 400);
        assert_eq!(status(&[400, 500, 501]), 501);
        assert_eq!(status(&[500, 503, 502]), 503);
    }

    #[test]
    fn own_gaps_are_never_shard_failures() {
        assert!(!own_gap(&EsException::illegal_argument("Field type [keyword] is incompatible with specified value_type [ip]")));
        assert!(own_gap(&EsException::not_supported("x")));
        let mut wrapped = EsException::new("query_shard_exception", "failed to create query: x", 400);
        wrapped.caused_by = Some(Box::new(EsException::new("unsupported_query_exception", "x", 400)));
        assert!(own_gap(&wrapped));
    }

    #[test]
    fn shard_failures_json_groups_by_index_and_cause() {
        let bad = |reason: &str| EsException::new("illegal_argument_exception", reason, 400);
        let json = shard_failures_json("n1", vec![(0, "i".into(), bad("x")), (1, "i".into(), bad("x")), (1, "i".into(), bad("y"))]);
        assert_eq!(json.matches(r#""shard":"#).count(), 2);
        assert!(json.starts_with(r#"{"shard":0,"index":"i","node":"n1","reason":{"type":"illegal_argument_exception","reason":"x""#), "{json}");
        assert!(json.contains(r#"{"shard":1,"index":"i","node":"n1","reason":{"type":"illegal_argument_exception","reason":"y""#), "{json}");
    }

    /// QueryPhaseResultConsumer: a partial reduce each time a result finds
    /// the buffer full, the final reduce besides
    #[test]
    fn reduce_phases_count_the_partial_reduces() {
        assert_eq!(reduce_phases(0, 512), 1);
        assert_eq!(reduce_phases(5, 5), 1);
        assert_eq!(reduce_phases(5, 2), 4);
        assert_eq!(reduce_phases(3, 2), 2);
        assert_eq!(reduce_phases(10, 3), 5);
        assert_eq!(reduce_phases(1, 1), 1);
    }
    #[test]
    fn profile_sources_print_as_the_builder_does() {
        let body = br#"{"rescore":{"window_size":2,"query":{"rescore_query":{"term":{"k":"a"}}}},"profile":true,
            "sort":["k",{"n":"desc"},"_score"],"stored_fields":["_source"],"docvalue_fields":["n"],"size":3,
            "track_total_hits":false,"query":{"term":{"keyword":"a"}}}"#;
        assert_eq!(
            super::profile_source(body).unwrap(),
            r#"{"size":3,"query":{"term":{"keyword":{"value":"a"}}},"profile":true,"stored_fields":"_source","docvalue_fields":[{"field":"n"}],"sort":[{"k":{"order":"asc"}},{"n":{"order":"desc"}},{"_score":{"order":"desc"}}],"track_total_hits":-1,"rescore":[{"window_size":2,"query":{"rescore_query":{"term":{"k":{"value":"a"}}},"query_weight":1.0,"rescore_query_weight":1.0,"score_mode":"total"}}]}"#
        );
    }

    use super::*;

    #[test]
    fn script_fields_parse_as_script_field_does() {
        let fields = |body: &str| {
            let root = body_node(body.as_bytes()).expect("json");
            let JVal::Obj(fields) = &root.val else { panic!("object") };
            parse_script_fields(&fields[0].1).map_err(|e| e.reason)
        };
        let ok = fields(r#"{"script_fields":{"a":{"script":"1","ignore_failure":"true"},"b":{"script":{"source":"2"}}}}"#)
            .expect("script fields");
        assert_eq!(ok.iter().map(|f| (f.name.as_str(), f.ignore_failure)).collect::<Vec<_>>(), vec![("a", true), ("b", false)]);
        assert_eq!(fields(r#"{"script_fields":{"a":{}}}"#).err(), Some("Script field [a] requires a [script]".into()));
        assert_eq!(fields(r#"{"script_fields":{"a":1}}"#).err(), Some("Expected [START_OBJECT] in [a] but found [VALUE_NUMBER]".into()));
        assert_eq!(fields(r#"{"script_fields":{"a":{"foo":1}}}"#).err(), Some("Unknown key for a VALUE_NUMBER in [foo].".into()));
        assert_eq!(fields(r#"{"script_fields":{"a":{"foo":{}}}}"#).err(), Some("Unknown key for a START_OBJECT in [foo].".into()));
        assert_eq!(fields(r#"{"script_fields":{"a":{"script":[]}}}"#).err(), Some("Unknown key for a START_ARRAY in [script].".into()));
    }

    #[test]
    fn script_field_values_write_as_xcontent_does() {
        use crate::fetch_fields::Fetched;
        use painless::Value as P;
        assert!(matches!(script_value(&P::Int(3)), Ok(Fetched::Long(3))));
        assert!(matches!(script_value(&P::Float(1.5)), Ok(Fetched::Float(f)) if f == 1.5));
        assert!(matches!(script_value(&P::Char(99)), Ok(Fetched::Str(s)) if s == "<unserializable>"));
        let nested = script_value(&P::list(vec![P::Long(1), P::Null, P::str("x")])).expect("a list");
        assert!(matches!(nested, Fetched::Source(crate::update::Value::List(ref v)) if v.len() == 3));
        assert!(script_value(&P::list(vec![P::Char(99)])).is_err());
        // a HashMap in its table order (mid 9, a 1)
        let Ok(Fetched::Source(crate::update::Value::Map(m))) = script_value(&P::map(vec![(P::str("mid"), P::Int(1)), (P::str("a"), P::Int(2))])) else {
            panic!("a map")
        };
        assert_eq!(m.entries.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["a", "mid"]);
        assert!(script_value(&P::map(vec![(P::Int(1), P::Int(1))])).is_err());
    }

    #[test]
    fn index_boosts_parse_as_index_boost_does() {
        let boosts = |body: &str| {
            let root = body_node(body.as_bytes()).expect("json");
            let JVal::Obj(fields) = &root.val else { panic!("object") };
            parse_index_boosts(&fields[0].1).map_err(|e| e.reason)
        };
        assert_eq!(
            boosts(r#"{"indices_boost":[{"a":2.0},{"b*":1}]}"#),
            Ok(vec![("a".to_string(), 2.0), ("b*".to_string(), 1.0)])
        );
        assert_eq!(boosts(r#"{"indices_boost":[3]}"#), Err("Expected [START_OBJECT] in [null] but found [VALUE_NUMBER]".into()));
        assert_eq!(boosts(r#"{"indices_boost":[{}]}"#), Err("Expected [FIELD_NAME] in [indices_boost] but found [END_OBJECT]".into()));
        assert_eq!(
            boosts(r#"{"indices_boost":[{"a":"2"}]}"#),
            Err("Expected [VALUE_NUMBER] in [indices_boost] but found [VALUE_STRING]".into())
        );
        assert_eq!(
            boosts(r#"{"indices_boost":[{"a":2,"b":1}]}"#),
            Err("Expected [END_OBJECT] in [indices_boost] but found [FIELD_NAME]".into())
        );
    }

    #[test]
    fn total_hits_render_like_search_hits() {
        let t = |up_to, as_int| TotalHitsOptions { up_to, as_int };
        assert_eq!(t(DEFAULT_TRACK_TOTAL_HITS_UP_TO, false).render(5), r#""total":{"value":5,"relation":"eq"},"#);
        assert_eq!(t(3, false).render(5), r#""total":{"value":3,"relation":"gte"},"#);
        assert_eq!(t(5, false).render(5), r#""total":{"value":5,"relation":"eq"},"#);
        assert_eq!(t(TRACK_TOTAL_HITS_DISABLED, false).render(5), "");
        assert_eq!(t(TRACK_TOTAL_HITS_ACCURATE, true).render(20_000), r#""total":20000,"#);
        assert_eq!(t(TRACK_TOTAL_HITS_DISABLED, true).render(5), r#""total":-1,"#);
    }

    #[test]
    fn match_all_cannot_rewrite_to_match_none() {
        let r = |q: Option<&str>, body: &str| ShardRequest {
            now_millis: 0,
            q: q.map(|q| serde_json::json!({ "query": q })),
            size: None,
            from: None,
            body: body.as_bytes().to_vec(),
            is_search: true,
            url_sort: None,
            url_track_scores: None,
            url_explain: None,
            url_profile: None,
            url_version: None,
            url_seq_no: None,
            url_terminate_after: None,
            url_min_score: None,
            url_timeout: None,
            docvalue_fields: None,
            url_stats: None,
            scroll: false,
            track_total_hits_up_to: None,
            request_cache: None,
            pit: false,
            pit_errors: Vec::new(),
            index_boosts: HashMap::new(),
            skip_inner_hits: false,
            rank_docs: None,
            slice: None,
        };
        let can_rewrite = |req: ShardRequest| {
            let body = req.body_json();
            can_match::can_rewrite_to_match_none(&req.source_query(body.as_ref()))
        };
        assert!(!can_rewrite(r(None, "")));
        assert!(!can_rewrite(r(None, r#"{"size":3}"#)));
        assert!(!can_rewrite(r(None, r#"{"query":{"match_all":{"boost":2}}}"#)));
        assert!(!can_rewrite(r(None, r#"{"query":{"bool":{}}}"#)));
        assert!(can_rewrite(r(None, r#"{"query":{"term":{"f":"x"}}}"#)));
        assert!(can_rewrite(r(Some("f:x"), "")));
        assert!(r(None, r#"{"sort":["_doc"]}"#).primary_field_sort());
        assert!(!r(None, r#"{"sort":["_score","k"]}"#).primary_field_sort());
        assert!(r(None, r#"{"sort":[]}"#).primary_field_sort() == false);
        assert!(ShardRequest { url_sort: Some("k:desc".into()), ..r(None, "") }.primary_field_sort());
    }
}
