// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchQueryThenFetchAsyncAction.java (NODE_SEARCH_ACTION_NAME,
//     NodeQueryRequest, ShardToQuery, NodeQueryResponse, writeSuccessfulResponse)
//   action/search/QueryPhaseResultConsumer.java (MergeResult.writeTo)
//   action/search/SearchPhaseController.java (TopDocsStats.writeTo)
//   action/search/SearchTransportService.java (FETCH_ID_ACTION_NAME,
//     FREE_CONTEXT_SCROLL_ACTION_NAME, FREE_CONTEXT_ACTION_NAME,
//     ScrollFreeContextRequest, SearchFreeContextResponse,
//     populateBwcLastChunkBytes)
//   action/OriginalIndices.java (readOriginalIndices)
//   search/internal/ShardSearchContextId.java
//   search/internal/ShardSearchRequest.java (ShardSearchRequest(StreamInput))
//   search/internal/AliasFilter.java (readFrom)
//   search/query/QuerySearchResult.java (writeTo, writeToNoId)
//   search/SearchPhaseResult.java (writeShardSearchRequest, writeDirectoryMetrics)
//   search/RescoreDocIds.java
//   search/fetch/ShardFetchRequest.java, search/fetch/ShardFetchSearchRequest.java
//   search/fetch/FetchSearchResult.java (writeTo)
//   common/lucene/Lucene.java (writeTopDocsIncludingShardIndex, writeTotalHits,
//     readScoreDoc)
//   cluster/routing/SplitShardCountSummary.java
//
// The search phases a coordinating node runs against the shards this node
// holds: the query of all of a node's shards in one request (the batched
// query phase: each shard's result, then the node's own reduction of them
// - the top documents with the coordinator's shard indices and the hit
// statistics), the fetch of the documents the coordinator picked from a
// shard's kept search context, and the release of a context. What is read
// is the subset the search action reads (search.rs): a request holding
// anything else fails as not supported.

use es_codec::stream::{StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
use crate::get::ShardId;
use crate::search::{read_parent_task, read_strings, IndicesOptions, ParentTask, Query, SearchHit, SearchHits, SearchRequest, SearchSource, TimeValue, WireError};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// SearchQueryThenFetchAsyncAction.NODE_SEARCH_ACTION_NAME
pub const NODE_QUERY_ACTION_NAME: &str = "indices:data/read/search[query][n]";
/// SearchTransportService.FETCH_ID_ACTION_NAME
pub const FETCH_ID_ACTION_NAME: &str = "indices:data/read/search[phase/fetch/id]";
/// SearchTransportService.FREE_CONTEXT_SCROLL_ACTION_NAME
pub const FREE_CONTEXT_SCROLL_ACTION_NAME: &str = "indices:data/read/search[free_context/scroll]";
/// SearchTransportService.FREE_CONTEXT_ACTION_NAME (its request also
/// carries the original indices, read and not needed)
pub const FREE_CONTEXT_ACTION_NAME: &str = "indices:data/read/search[free_context]";

fn not_supported<T>(what: &str) -> Result<T> {
    Err(WireError::NotSupported(what.to_string()))
}

fn version(name: &str) -> TransportVersion {
    TransportVersion::from_name(name)
}

/// A ShardSearchContextId: the context's number, the session of the node
/// that opened it and the searcher it holds (none here)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContextId {
    pub id: i64,
    pub session_id: String,
    pub searcher_id: Option<String>,
}

impl ContextId {
    pub fn read(input: &mut StreamIn<'_>) -> Result<ContextId> {
        Ok(ContextId { id: input.read_long()?, session_id: input.read_string()?, searcher_id: input.read_optional_string()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_long(self.id);
        out.write_string(&self.session_id);
        out.write_optional_string(self.searcher_id.as_deref());
    }
}

fn read_optional_context(input: &mut StreamIn<'_>) -> Result<Option<ContextId>> {
    Ok(if input.read_bool()? { Some(ContextId::read(input)?) } else { None })
}

/// SplitShardCountSummary, written when the peer knows in-place resharding
fn read_split(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<i32>> {
    Ok(if version.supports(self::version("shard_search_request_reshard_shard_count_summary")) {
        Some(input.read_vint()?)
    } else {
        None
    })
}

/// An AliasFilter: the aliases a shard was reached through and their
/// combined filter
#[derive(Debug, Clone, PartialEq)]
pub struct AliasFilter {
    pub aliases: Vec<String>,
    pub filter: Option<Query>,
}

impl AliasFilter {
    pub fn read(input: &mut StreamIn<'_>) -> Result<AliasFilter> {
        let aliases = read_strings(input)?;
        let filter = if input.read_bool()? { Some(Query::read(input)?) } else { None };
        Ok(AliasFilter { aliases, filter })
    }
}

/// OriginalIndices: the indices as the request named them and its options
#[derive(Debug, Clone, PartialEq)]
pub struct OriginalIndices {
    pub indices: Vec<String>,
    pub options: IndicesOptions,
}

impl OriginalIndices {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<OriginalIndices> {
        Ok(OriginalIndices { indices: read_strings(input)?, options: IndicesOptions::read(input, version)? })
    }
}

/// A shard of a node query request: its index boost, the indices the
/// request named, its index among the request's shards (the coordinator's
/// tie-breaker), the shard, the context to reuse (a point in time's) and
/// the split shard count summary
#[derive(Debug, Clone, PartialEq)]
pub struct ShardToQuery {
    pub boost: f32,
    pub original_indices: Vec<String>,
    pub shard_index: i32,
    pub shard_id: ShardId,
    pub context_id: Option<ContextId>,
    pub split_shard_count_summary: Option<i32>,
}

impl ShardToQuery {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardToQuery> {
        Ok(ShardToQuery {
            boost: input.read_float()?,
            original_indices: read_strings(input)?,
            shard_index: input.read_vint()?,
            shard_id: ShardId::read(input)?,
            context_id: read_optional_context(input)?,
            split_shard_count_summary: read_split(input, version)?,
        })
    }
}

/// NodeQueryRequest: the shards of this node to query, the search request
/// (its indices replaced by an expression resolving to none), the alias
/// filters by index uuid, the request's total shard count, its start time,
/// the cluster alias of a remote cluster's shards, and whether the shard
/// results may leave out the shard request
#[derive(Debug, Clone, PartialEq)]
pub struct NodeQueryRequest {
    pub parent_task: ParentTask,
    pub shards: Vec<ShardToQuery>,
    pub search: SearchRequest,
    pub alias_filters: Vec<(String, AliasFilter)>,
    pub total_shards: i32,
    pub absolute_start_millis: i64,
    pub local_cluster_alias: Option<String>,
    pub skip_shard_request: bool,
}

impl NodeQueryRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<NodeQueryRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let n = input.read_vint()?;
        let shards = (0..n.max(0)).map(|_| ShardToQuery::read(&mut input, version)).collect::<Result<Vec<_>>>()?;
        let search = SearchRequest::read(&mut input, version)?;
        let n = input.read_vint()?;
        let mut alias_filters = Vec::new();
        for _ in 0..n.max(0) {
            let uuid = input.read_string()?;
            alias_filters.push((uuid, AliasFilter::read(&mut input)?));
        }
        let total_shards = input.read_vint()?;
        let absolute_start_millis = input.read_long()?;
        let local_cluster_alias = input.read_optional_string()?;
        let skip_shard_request =
            if version.supports(self::version("shard_results_skip_shard_search_request")) { input.read_bool()? } else { false };
        expect_end(&input, NODE_QUERY_ACTION_NAME)?;
        Ok(NodeQueryRequest {
            parent_task,
            shards,
            search,
            alias_filters,
            total_shards,
            absolute_start_millis,
            local_cluster_alias,
            skip_shard_request,
        })
    }
}

/// InboundHandler's check that a request was read whole
fn expect_end(input: &StreamIn<'_>, action: &str) -> Result<()> {
    if input.remaining() != 0 {
        return Err(StreamError(format!(
            "Message not fully read (request) for action [{action}], available [{}]",
            input.remaining() - 1
        ))
        .into());
    }
    Ok(())
}

/// A shard's QuerySearchResult once the node's reduction consumed its top
/// documents and aggregations: the context kept for the fetch, the
/// request's from and size, whether the shard timed out or terminated
/// early, and the load figures adaptive replica selection reads. It holds
/// no sort formats, top documents, aggregations, suggestions, profile,
/// shard request (the coordinator rebuilds it), rescored documents or rank
/// result, and is marked reduced. A search that wants no hits keeps the
/// shard's top documents in it (none, with the total hits and the
/// maximum score), as the reduction does not consume them.
#[derive(Debug, Clone, PartialEq)]
pub struct ShardQueryResult {
    pub context_id: Option<ContextId>,
    pub from: i32,
    pub size: i32,
    /// the kept top documents: total hits, lower bound, maximum score
    pub top_docs: Option<(i64, bool, f32)>,
    pub timed_out: bool,
    pub terminated_early: Option<bool>,
    pub service_time_ewma: i64,
    pub node_queue_size: i32,
}

impl ShardQueryResult {
    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        // isNull
        out.write_bool(false);
        let batched = version.supports(self::version("batched_query_phase_version"));
        match (&self.context_id, batched) {
            (Some(c), true) => {
                out.write_bool(true);
                c.write(out);
            }
            (None, true) => out.write_bool(false),
            (Some(c), false) => c.write(out),
            // a peer before the batched query phase does not send it
            (None, false) => unreachable!("a node query request comes from a peer that knows the batched query phase"),
        }
        out.write_vint(self.from);
        out.write_vint(self.size);
        // no sort value formats
        out.write_vint(0);
        // the top documents (TopDocsAndMaxScore), unless consumed
        match self.top_docs {
            Some((total, lower_bound, max_score)) => {
                out.write_bool(true);
                // Lucene.writeTopDocs: score documents
                out.write_byte(0);
                write_total_hits(out, total, lower_bound);
                out.write_float(max_score);
                out.write_vint(0);
            }
            None => out.write_bool(false),
        }
        // aggregations, suggest
        out.write_bool(false);
        out.write_bool(false);
        out.write_bool(self.timed_out);
        out.write_optional_bool(self.terminated_early);
        // profile
        out.write_bool(false);
        out.write_zlong(self.service_time_ewma);
        out.write_int(self.node_queue_size);
        // the shard search request, left out (enableShardResultsSkipRequest)
        out.write_bool(false);
        // RescoreDocIds: an empty map
        out.write_vint(0);
        // rank shard result
        out.write_bool(false);
        if batched {
            // reduced
            out.write_bool(true);
        }
        if version.supports(self::version("timestamp_range_telemetry")) {
            out.write_optional_long(None);
        }
        write_directory_metrics(out, version);
    }
}

/// DirectoryMetrics: no metric collected
fn write_directory_metrics(out: &mut StreamOut, version: TransportVersion) {
    if version.supports(self::version("search_phase_bytes_read")) {
        out.write_vint(0);
    }
}

/// A score document of the node's reduced top documents: the document,
/// its score and the coordinator's index of its shard
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreDoc {
    pub doc: i32,
    pub score: f32,
    pub shard_index: i32,
}

/// The reduced top documents (score sorted): the total hits (a lower bound
/// or exact) and the score documents
#[derive(Debug, Clone, PartialEq)]
pub struct TopDocs {
    pub total_hits: i64,
    pub lower_bound: bool,
    pub score_docs: Vec<ScoreDoc>,
}

/// TopDocsStats: the total hits tracking limit, the maximum score
/// (negative infinity for none), the total hits, the hits fetched, and
/// whether a shard timed out or terminated early
#[derive(Debug, Clone, PartialEq)]
pub struct TopDocsStats {
    pub track_total_hits_up_to: i32,
    pub max_score: f32,
    pub total_hits: i64,
    pub lower_bound: bool,
    pub fetch_hits: i64,
    pub timed_out: bool,
    pub terminated_early: Option<bool>,
}

impl TopDocsStats {
    fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.track_total_hits_up_to);
        out.write_float(self.max_score);
        write_total_hits(out, self.total_hits, self.lower_bound);
        out.write_vlong(self.fetch_hits);
        out.write_float(self.max_score);
        out.write_bool(self.timed_out);
        out.write_optional_bool(self.terminated_early);
    }
}

fn write_total_hits(out: &mut StreamOut, value: i64, lower_bound: bool) {
    out.write_vlong(value);
    // TotalHits.Relation: EQUAL_TO 0, GREATER_THAN_OR_EQUAL_TO 1
    out.write_enum(lower_bound as usize);
}

/// NodeQueryResponse, written as the data node writes its successful one:
/// each shard's result or failure in the request's order, no reduction
/// failure, then the merge result (the reduced top documents, no
/// aggregations, the estimated size) and the hit statistics
pub fn write_node_query_response(
    results: &[std::result::Result<ShardQueryResult, WireException>],
    top_docs: Option<&TopDocs>,
    estimated_size: i64,
    stats: &TopDocsStats,
    out: &mut StreamOut,
    version: TransportVersion,
) {
    out.write_vint(results.len() as i32);
    for result in results {
        match result {
            Ok(r) => {
                out.write_bool(true);
                r.write(out, version);
            }
            Err(e) => {
                out.write_bool(false);
                e.write(out);
            }
        }
    }
    if version.supports(self::version("batched_response_might_include_reduction_failure")) {
        out.write_bool(false);
    }
    // Lucene.writeTopDocsIncludingShardIndex: none, or score documents
    match top_docs {
        None if version.supports(self::version("search_incremental_top_docs_null")) => out.write_byte(0xff),
        None => {
            out.write_byte(0);
            write_total_hits(out, 0, false);
            out.write_vint(0);
        }
        Some(t) => {
            out.write_byte(0);
            write_total_hits(out, t.total_hits, t.lower_bound);
            out.write_vint(t.score_docs.len() as i32);
            for d in &t.score_docs {
                out.write_vint(d.doc);
                out.write_float(d.score);
                out.write_vint(d.shard_index);
            }
        }
    }
    // reduced aggregations
    out.write_bool(false);
    out.write_vlong(estimated_size);
    stats.write(out);
}

/// The parts of a ShardSearchRequest a fetch request carries along: the
/// shard and the source (the rest read past)
#[derive(Debug, Clone, PartialEq)]
pub struct ShardSearchRequest {
    pub shard_id: ShardId,
    pub source: Option<SearchSource>,
    pub reader_id: Option<ContextId>,
}

/// SearchType ids: DFS_QUERY_THEN_FETCH 0, QUERY_THEN_FETCH 1
const MAX_SEARCH_TYPE: u8 = 1;

impl ShardSearchRequest {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardSearchRequest> {
        read_parent_task(input)?;
        let shard_id = ShardId::read(input)?;
        let search_type = input.read_byte()?;
        if search_type > MAX_SEARCH_TYPE {
            return Err(StreamError(format!("No search type for [{search_type}]")).into());
        }
        // shardRequestIndex, numberOfShards
        input.read_vint()?;
        input.read_vint()?;
        if TimeValue::read_optional(input)?.is_some() {
            return not_supported("a scroll search");
        }
        let source = if input.read_bool()? { Some(SearchSource::read(input, version)?) } else { None };
        AliasFilter::read(input)?;
        // indexBoost, nowInMillis, requestCache, clusterAlias,
        // allowPartialSearchResults, canReturnNullResponseIfMatchNoDocs
        input.read_float()?;
        input.read_vlong()?;
        input.read_optional_bool()?;
        input.read_optional_string()?;
        input.read_bool()?;
        input.read_bool()?;
        if version.supports(self::version("shard_results_skip_shard_search_request")) {
            input.read_bool()?;
        }
        if input.read_bool()? {
            return not_supported("the bottom sort values of a shard search request");
        }
        let reader_id = read_optional_context(input)?;
        TimeValue::read_optional(input)?;
        // the channel version (TransportVersion.readVersion), the
        // checkpoint to wait for and its timeout, forceSyntheticSource
        input.read_vint()?;
        input.read_long()?;
        TimeValue::read(input)?;
        input.read_bool()?;
        if version.supports(self::version("search_slice_routing_state")) {
            input.read_optional_string()?;
        }
        read_split(input, version)?;
        OriginalIndices::read(input, version)?;
        if version.supports(self::version("chunked_fetch_phase")) && input.read_bool()? {
            DiscoveryNode::read(input)?;
        }
        Ok(ShardSearchRequest { shard_id, source, reader_id })
    }
}

/// ShardFetchSearchRequest: the context, the documents to fetch (in the
/// coordinator's order) and the shard request; a request holding rescored
/// documents, aggregated term statistics, rank documents or the last
/// document a scroll emitted fails as not supported
#[derive(Debug, Clone, PartialEq)]
pub struct FetchRequest {
    pub context_id: ContextId,
    pub doc_ids: Vec<i32>,
    pub shard_request: Option<ShardSearchRequest>,
    /// the coordinating node asked for its hits in chunks
    pub chunked: bool,
}

impl FetchRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<FetchRequest> {
        let mut input = StreamIn::new(body);
        read_parent_task(&mut input)?;
        let context_id = ContextId::read(&mut input)?;
        let n = input.read_vint()?;
        let doc_ids = (0..n.max(0)).map(|_| input.read_vint()).collect::<std::result::Result<Vec<_>, _>>()?;
        match input.read_byte()? {
            0 => {}
            1 | 2 => return not_supported("the last emitted document of a fetch"),
            flag => return Err(StreamError(format!("Unknown flag: {flag}")).into()),
        }
        OriginalIndices::read(&mut input, version)?;
        let shard_request = if input.read_bool()? { Some(ShardSearchRequest::read(&mut input, version)?) } else { None };
        // RescoreDocIds
        if input.read_vint()? != 0 {
            return not_supported("the rescored documents of a fetch");
        }
        if input.read_bool()? {
            return not_supported("the aggregated term statistics of a fetch");
        }
        if input.read_bool()? {
            return not_supported("the rank documents of a fetch");
        }
        let mut chunked = false;
        if version.supports(self::version("chunked_fetch_phase")) {
            if input.read_bool()? {
                DiscoveryNode::read(&mut input)?;
                chunked = true;
            }
            // the coordinating task
            input.read_long()?;
        }
        expect_end(&input, FETCH_ID_ACTION_NAME)?;
        Ok(FetchRequest { context_id, doc_ids, shard_request, chunked })
    }
}

/// FetchSearchResult: the context and the hits fetched (no score, no
/// shard). A coordinating node that asked for chunks reads the hits from
/// the last chunk: each hit after its position, the chunk starting at
/// sequence 0. Written as the one chunk a fetch whose hits fit the
/// chunk's target size sends (the hits array left empty), the hits of a
/// fetch for a coordinator that did not ask for chunks in the hits array.
pub fn write_fetch_result(
    context_id: &ContextId,
    hits: Vec<SearchHit>,
    chunked: bool,
    out: &mut StreamOut,
    version: TransportVersion,
) {
    context_id.write(out);
    let with_chunk = chunked && version.supports(self::version("chunked_fetch_phase")) && !hits.is_empty();
    let (array, chunk) = if with_chunk { (Vec::new(), hits) } else { (hits, Vec::new()) };
    SearchHits { total: None, max_score: f32::NAN, hits: array }.write(out, version);
    // profile
    out.write_bool(false);
    if version.supports(self::version("chunked_fetch_phase")) {
        if chunk.is_empty() {
            out.write_long(-1);
            out.write_int(0);
        } else {
            let positions = version.supports(self::version("chunked_fetch_doc_id_order"));
            let mut bytes = StreamOut::new();
            for (i, hit) in chunk.iter().enumerate() {
                if positions {
                    bytes.write_vint(i as i32);
                }
                hit.write(&mut bytes, version);
            }
            out.write_long(0);
            out.write_int(chunk.len() as i32);
            out.write_byte_array(&bytes.into_bytes());
        }
    }
    write_directory_metrics(out, version);
}

/// ScrollFreeContextRequest (and SearchFreeContextRequest, which adds the
/// original indices): the context to release
pub fn read_free_context_request(body: &[u8], version: TransportVersion, with_indices: bool) -> Result<ContextId> {
    let mut input = StreamIn::new(body);
    read_parent_task(&mut input)?;
    let id = ContextId::read(&mut input)?;
    if with_indices {
        OriginalIndices::read(&mut input, version)?;
    }
    expect_end(&input, if with_indices { FREE_CONTEXT_ACTION_NAME } else { FREE_CONTEXT_SCROLL_ACTION_NAME })?;
    Ok(id)
}

/// SearchFreeContextResponse: whether a context was released
pub fn write_free_context_response(freed: bool, out: &mut StreamOut) {
    out.write_bool(freed);
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // golden bodies captured between two Elasticsearch 9.6.0 nodes: a
    // coordinating-only node searching an index of 2 shards and 3
    // documents on a data node
    fn es() -> TransportVersion {
        TransportVersion::from_id(9610006)
    }

    fn session() -> String {
        "iGtg4c0BQrGZrCmJ_NiqaA".to_string()
    }

    fn context(id: i64) -> Option<ContextId> {
        Some(ContextId { id, session_id: session(), searcher_id: None })
    }

    fn result(id: i64, size: i32, top_docs: Option<(i64, bool, f32)>, ewma: i64) -> std::result::Result<ShardQueryResult, WireException> {
        Ok(ShardQueryResult {
            context_id: context(id),
            from: 0,
            size,
            top_docs,
            timed_out: false,
            terminated_early: None,
            service_time_ewma: ewma,
            node_queue_size: 0,
        })
    }

    #[test]
    fn a_node_query_request_reads_its_shards_and_search() {
        let r = NodeQueryRequest::read_request(include_bytes!("../testdata/node_query_request.bin"), es()).unwrap();
        assert_eq!(r.shards.len(), 2);
        assert_eq!(r.shards.iter().map(|s| (s.shard_id.index.as_str(), s.shard_id.shard, s.shard_index)).collect::<Vec<_>>(), [("zz-s", 0, 0), ("zz-s", 1, 1)]);
        assert!(r.shards.iter().all(|s| s.boost == 1.0 && s.context_id.is_none() && s.original_indices == ["zz-s"]));
        assert_eq!(r.search.indices, ["*", "-*"]);
        assert!(r.search.source.as_ref().unwrap().query.is_some());
        assert_eq!((r.total_shards, r.local_cluster_alias.as_deref(), r.skip_shard_request), (2, None, true));
    }

    #[test]
    fn a_node_query_response_is_written_as_the_data_node_writes_it() {
        let score = f32::from_bits(0x3e3ab281);
        let top_docs = TopDocs {
            total_hits: 2,
            lower_bound: false,
            score_docs: vec![ScoreDoc { doc: 0, score, shard_index: 1 }, ScoreDoc { doc: 1, score, shard_index: 1 }],
        };
        let stats = TopDocsStats {
            track_total_hits_up_to: 10_000,
            max_score: score,
            total_hits: 2,
            lower_bound: false,
            fetch_hits: 2,
            timed_out: false,
            terminated_early: None,
        };
        let mut out = StreamOut::new();
        write_node_query_response(&[result(1, 10, None, 0), result(2, 10, None, 3_105_260)], Some(&top_docs), 0, &stats, &mut out, es());
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response.bin").to_vec());
    }

    #[test]
    fn a_search_without_hits_keeps_the_shards_top_documents() {
        let stats = TopDocsStats {
            track_total_hits_up_to: 10_000,
            max_score: f32::NEG_INFINITY,
            total_hits: 3,
            lower_bound: false,
            fetch_hits: 0,
            timed_out: false,
            terminated_early: None,
        };
        let results = [result(5, 0, Some((1, false, f32::NAN)), 4_170_439), result(6, 0, Some((2, false, f32::NAN)), 4_170_439)];
        let mut out = StreamOut::new();
        write_node_query_response(&results, None, 0, &stats, &mut out, es());
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response_size0.bin").to_vec());
    }

    fn hit(id: &str, source: &str) -> SearchHit {
        SearchHit {
            score: f32::NAN,
            rank: crate::search::NO_RANK,
            id: Some(id.to_string()),
            version: -1,
            seq_no: crate::search::UNASSIGNED_SEQ_NO,
            primary_term: crate::search::UNASSIGNED_PRIMARY_TERM,
            source: Some(source.as_bytes().to_vec()),
            document_fields: Vec::new(),
            meta_fields: Vec::new(),
            matched_queries: Vec::new(),
            shard: None,
        }
    }

    #[test]
    fn a_fetch_result_puts_its_hits_in_the_last_chunk() {
        let hits = vec![hit("1", r#"{"f":"a b","n":1}"#), hit("2", r#"{"f":"b c","n":2}"#)];
        let mut out = StreamOut::new();
        write_fetch_result(&context(2).unwrap(), hits, true, &mut out, es());
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/fetch_response.bin").to_vec());
    }

    #[test]
    fn a_free_context_request_reads_its_context() {
        let id = read_free_context_request(include_bytes!("../testdata/free_context_request.bin"), es(), false).unwrap();
        assert_eq!(Some(id), context(1));
    }
}
