// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchQueryThenFetchAsyncAction.java (NODE_SEARCH_ACTION_NAME,
//     NodeQueryRequest, ShardToQuery, NodeQueryResponse, writeSuccessfulResponse,
//     writeReductionFailureResponse)
//   action/search/QueryPhaseResultConsumer.java (MergeResult.writeTo, writeAggs)
//   action/search/SearchPhaseController.java (TopDocsStats.writeTo)
//   action/search/SearchTransportService.java (QUERY_ACTION_NAME, FETCH_ID_ACTION_NAME,
//     FREE_CONTEXT_SCROLL_ACTION_NAME, FREE_CONTEXT_ACTION_NAME,
//     ScrollFreeContextRequest, SearchFreeContextResponse,
//     populateBwcLastChunkBytes)
//   action/OriginalIndices.java (readOriginalIndices)
//   search/internal/ShardSearchContextId.java
//   search/internal/ShardSearchRequest.java (ShardSearchRequest(StreamInput))
//   search/internal/AliasFilter.java (readFrom, writeTo)
//   search/query/QuerySearchResult.java (writeTo, writeToNoId)
//   search/fetch/QueryFetchSearchResult.java (writeTo)
//   common/lucene/Lucene.java (writeTopDocs: a shard's score, field and
//     group documents)
//   search/SearchPhaseResult.java (writeShardSearchRequest, writeDirectoryMetrics)
//   search/RescoreDocIds.java
//   search/fetch/ShardFetchRequest.java, search/fetch/ShardFetchSearchRequest.java
//   search/internal/InternalScrollSearchRequest.java,
//     search/query/ScrollQuerySearchResult.java,
//     search/fetch/ScrollQueryFetchSearchResult.java (a scroll's later rounds;
//     QUERY_SCROLL_ACTION_NAME, QUERY_FETCH_SCROLL_ACTION_NAME,
//     FETCH_ID_SCROLL_ACTION_NAME of SearchTransportService.java)
//   search/fetch/FetchSearchResult.java (writeTo)
//   search/fetch/StreamingFetchPhaseDocsIterator.java, search/fetch/FetchPhaseDocsIterator.java
//     (the last chunk's doc id order, DocIdToIndex)
//   common/lucene/Lucene.java (writeTopDocsIncludingShardIndex, writeTotalHits,
//     readScoreDoc)
//   cluster/routing/SplitShardCountSummary.java
//   action/search/CanMatchNodeRequest.java, action/search/CanMatchNodeResponse.java,
//     search/CanMatchShardResponse.java, search/sort/MinAndMax.java
//   common/lucene/Lucene.java (writeSortField, rewriteMergeSortField,
//     writeMissingValue, writeSortValue, writeFieldDoc)
//   search/DocValueFormat.java (the named writeables: raw, bool, ip,
//     date_time, tsid, decimal)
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
use crate::search::{read_parent_task, read_strings, IndicesOptions, ParentTask, Query, SearchHit, SearchHits, SearchRequest, SearchSource, ShardTarget, TimeValue, WireError};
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

pub(crate) fn read_optional_context(input: &mut StreamIn<'_>) -> Result<Option<ContextId>> {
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
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<AliasFilter> {
        let aliases = read_strings(input)?;
        let filter = if input.read_bool()? { Some(Query::read(input, version)?) } else { None };
        Ok(AliasFilter { aliases, filter })
    }

    /// AliasFilter.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.aliases.len() as i32);
        for a in &self.aliases {
            out.write_string(a);
        }
        out.write_bool(self.filter.is_some());
        if let Some(f) = &self.filter {
            f.write(out);
        }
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
            alias_filters.push((uuid, AliasFilter::read(&mut input, version)?));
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

/// SearchTransportService.QUERY_CAN_MATCH_NODE_NAME
pub const CAN_MATCH_ACTION_NAME: &str = "indices:data/read/search[can_match][n]";

/// A shard of a can-match request (CanMatchNodeRequest.Shard): the indices
/// the search named, the shard, the coordinator's index of it, the filter
/// of the aliases it was reached through, its index boost, the point in
/// time context it reads (and its keep alive), and the checkpoint the
/// search waits for (-2: none)
#[derive(Debug, Clone, PartialEq)]
pub struct CanMatchShard {
    pub indices: Vec<String>,
    pub shard_id: ShardId,
    pub shard_index: i32,
    pub alias_filter: AliasFilter,
    pub boost: f32,
    pub reader_id: Option<ContextId>,
    pub keep_alive: Option<TimeValue>,
    pub wait_for_checkpoint: i64,
}

/// CanMatchNodeRequest: the search's source and options, then the shards
/// of the node to ask
#[derive(Debug, Clone, PartialEq)]
pub struct CanMatchNodeRequest {
    pub parent_task: ParentTask,
    pub source: Option<SearchSource>,
    pub indices_options: IndicesOptions,
    pub search_type: u8,
    pub scroll: Option<TimeValue>,
    pub request_cache: Option<bool>,
    pub allow_partial_search_results: bool,
    pub total_shards: i32,
    pub now_in_millis: i64,
    pub cluster_alias: Option<String>,
    pub wait_for_checkpoints_timeout: TimeValue,
    pub shards: Vec<CanMatchShard>,
}

impl CanMatchNodeRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<CanMatchNodeRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let source = if input.read_bool()? { Some(SearchSource::read(&mut input, version)?) } else { None };
        let indices_options = IndicesOptions::read(&mut input, version)?;
        let search_type = input.read_byte()?;
        if search_type > MAX_SEARCH_TYPE {
            return Err(StreamError(format!("No search type for [{search_type}]")).into());
        }
        let scroll = TimeValue::read_optional(&mut input)?;
        let request_cache = input.read_optional_bool()?;
        let allow_partial_search_results = input.read_bool()?;
        let total_shards = input.read_vint()?;
        let now_in_millis = input.read_vlong()?;
        let cluster_alias = input.read_optional_string()?;
        let wait_for_checkpoints_timeout = TimeValue::read(&mut input)?;
        let n = input.read_vint()?;
        let mut shards = Vec::with_capacity(n.max(0) as usize);
        for _ in 0..n.max(0) {
            let indices = read_strings(&mut input)?;
            let shard_id = ShardId::read(&mut input)?;
            let shard_index = input.read_vint()?;
            let alias_filter = AliasFilter::read(&mut input, version)?;
            let boost = input.read_float()?;
            let reader_id = read_optional_context(&mut input)?;
            let keep_alive = TimeValue::read_optional(&mut input)?;
            let wait_for_checkpoint = input.read_long()?;
            read_split(&mut input, version)?;
            shards.push(CanMatchShard { indices, shard_id, shard_index, alias_filter, boost, reader_id, keep_alive, wait_for_checkpoint });
        }
        expect_end(&input, CAN_MATCH_ACTION_NAME)?;
        Ok(CanMatchNodeRequest {
            parent_task,
            source,
            indices_options,
            search_type,
            scroll,
            request_cache,
            allow_partial_search_results,
            total_shards,
            now_in_millis,
            cluster_alias,
            wait_for_checkpoints_timeout,
            shards,
        })
    }
}

/// A shard's CanMatchShardResponse: whether the search can match there, and
/// the minimum and maximum of the primary sort field (MinAndMax), which
/// the coordinator orders the shards by
#[derive(Debug, Clone, PartialEq)]
pub struct CanMatchShardResponse {
    pub can_match: bool,
    pub min_and_max: Option<(SortFieldValue, SortFieldValue)>,
}

/// CanMatchNodeResponse: each shard's response or failure, in the
/// request's order
pub fn write_can_match_response(results: &[std::result::Result<CanMatchShardResponse, WireException>], out: &mut StreamOut) {
    out.write_vint(results.len() as i32);
    for result in results {
        match result {
            Ok(r) => {
                out.write_bool(true);
                out.write_bool(r.can_match);
                out.write_bool(r.min_and_max.is_some());
                if let Some((min, max)) = &r.min_and_max {
                    min.write(out);
                    max.write(out);
                }
            }
            Err(e) => {
                out.write_bool(false);
                e.write(out);
            }
        }
    }
}

/// InboundHandler's check that a request was read whole
pub(crate) fn expect_end(input: &StreamIn<'_>, action: &str) -> Result<()> {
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
    /// the shard's top documents, unless the node's reduction consumed
    /// them (a batched query keeps them, without documents, only for a
    /// search that wants no hits)
    pub top_docs: Option<ShardTopDocs>,
    /// a sorted search's: each sort entry's format, and its merged sort
    /// fields (the kept top documents are then TopFieldDocs)
    pub sort: Option<(Vec<DocValueFormat>, Vec<MergeSortField>)>,
    pub timed_out: bool,
    pub terminated_early: Option<bool>,
    pub service_time_ewma: i64,
    pub node_queue_size: i32,
    /// RescoreDocIds: each rescorer's index with the documents its window
    /// held, in the order they are written
    pub rescore_doc_ids: Vec<(i32, Vec<i32>)>,
    /// the shard's suggestions (term suggestions), unreduced
    pub suggest: Option<Vec<crate::search::SuggestionResult>>,
    /// a suggest-only search's result: its empty top documents come with
    /// an empty array of sort value formats (not none), its top documents
    /// staying score documents
    pub empty_sort_formats: bool,
    /// the shard's aggregations, unless the node's reduction consumed them
    pub aggs: Option<Vec<crate::aggregations::InternalAggregation>>,
    /// whether the node's reduction consumed the top documents and
    /// aggregations (a batched query's results)
    pub reduced: bool,
}

/// A shard's top documents (TopDocsAndMaxScore): the total hits, the
/// maximum score (NaN for none), and the documents in their order, each a
/// field document when the search sorts, with a collapse's field and the
/// group value of each document (TopFieldGroups)
#[derive(Debug, Clone, PartialEq)]
pub struct ShardTopDocs {
    pub total_hits: i64,
    pub lower_bound: bool,
    pub max_score: f32,
    pub score_docs: Vec<ScoreDoc>,
    pub collapse: Option<(String, Vec<SortFieldValue>)>,
}

impl ShardTopDocs {
    /// top documents without documents
    pub fn empty(total_hits: i64, lower_bound: bool, max_score: f32) -> ShardTopDocs {
        ShardTopDocs { total_hits, lower_bound, max_score, score_docs: Vec::new(), collapse: None }
    }
}

impl ShardQueryResult {
    fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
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
        // the sort value formats: their number plus one, 0 for none
        match &self.sort {
            Some((formats, _)) => {
                out.write_vint(formats.len() as i32 + 1);
                formats.iter().for_each(|f| f.write(out));
            }
            None => out.write_vint(if self.empty_sort_formats { 1 } else { 0 }),
        }
        // the top documents (TopDocsAndMaxScore), unless consumed
        match &self.top_docs {
            Some(t) => {
                if batched {
                    out.write_bool(true);
                }
                write_shard_top_docs(t, self.sort.as_ref().map(|(_, fields)| fields.as_slice()), out);
            }
            None if batched => out.write_bool(false),
            None => return Err(crate::search::WireError::NotSupported("a query result without top documents".into())),
        }
        // aggregations (DelayableWriteable), unless consumed; suggest
        match &self.aggs {
            Some(aggs) => {
                out.write_bool(true);
                crate::aggregations::write_delayable_aggregations(aggs, out, version)?;
            }
            None => out.write_bool(false),
        }
        match &self.suggest {
            Some(s) => {
                out.write_bool(true);
                crate::search::SuggestionResult::write_all(s, out);
            }
            None => out.write_bool(false),
        }
        out.write_bool(self.timed_out);
        out.write_optional_bool(self.terminated_early);
        // profile
        out.write_bool(false);
        out.write_zlong(self.service_time_ewma);
        out.write_int(self.node_queue_size);
        // the shard search request, left out (enableShardResultsSkipRequest)
        out.write_bool(false);
        // RescoreDocIds: writeMap of vint keys to collections of vints
        out.write_vint(self.rescore_doc_ids.len() as i32);
        for (index, docs) in &self.rescore_doc_ids {
            out.write_vint(*index);
            out.write_vint(docs.len() as i32);
            docs.iter().for_each(|d| out.write_vint(*d));
        }
        // rank shard result
        out.write_bool(false);
        if batched {
            out.write_bool(self.reduced);
        }
        if version.supports(self::version("timestamp_range_telemetry")) {
            out.write_optional_long(None);
        }
        write_directory_metrics(out, version);
        Ok(())
    }
}

/// Lucene.writeTopDocs: score documents, field documents (the sort's
/// merged fields) or a collapse's groups
fn write_shard_top_docs(t: &ShardTopDocs, sort_fields: Option<&[MergeSortField]>, out: &mut StreamOut) {
    match (&t.collapse, sort_fields) {
        (Some((field, values)), fields) => {
            out.write_byte(2);
            write_total_hits(out, t.total_hits, t.lower_bound);
            out.write_float(t.max_score);
            out.write_string(field);
            write_sort_fields(fields.unwrap_or(&[]), out);
            out.write_vint(t.score_docs.len() as i32);
            for (d, value) in t.score_docs.iter().zip(values) {
                out.write_vint(d.fields.len() as i32);
                d.fields.iter().for_each(|v| v.write(out));
                out.write_vint(d.doc);
                out.write_float(d.score);
                value.write(out);
            }
        }
        (None, Some(fields)) => {
            out.write_byte(1);
            write_total_hits(out, t.total_hits, t.lower_bound);
            out.write_float(t.max_score);
            write_sort_fields(fields, out);
            out.write_vint(t.score_docs.len() as i32);
            for d in &t.score_docs {
                out.write_vint(d.fields.len() as i32);
                d.fields.iter().for_each(|v| v.write(out));
                out.write_vint(d.doc);
                out.write_float(d.score);
            }
        }
        (None, None) => {
            out.write_byte(0);
            write_total_hits(out, t.total_hits, t.lower_bound);
            out.write_float(t.max_score);
            out.write_vint(t.score_docs.len() as i32);
            for d in &t.score_docs {
                out.write_vint(d.doc);
                out.write_float(d.score);
            }
        }
    }
}

/// DirectoryMetrics: no metric collected
pub(crate) fn write_directory_metrics(out: &mut StreamOut, version: TransportVersion) {
    if version.supports(self::version("search_phase_bytes_read")) {
        out.write_vint(0);
    }
}

/// A score document of the node's reduced top documents: the document,
/// its score, the coordinator's index of its shard, and in a sorted
/// search its sort values (a FieldDoc)
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreDoc {
    pub doc: i32,
    pub score: f32,
    pub shard_index: i32,
    pub fields: Vec<SortFieldValue>,
}

/// The reduced top documents: the total hits (a lower bound or exact), the
/// merged sort fields of a sorted search (TopFieldDocs) and the score
/// documents
#[derive(Debug, Clone, PartialEq)]
pub struct TopDocs {
    pub total_hits: i64,
    pub lower_bound: bool,
    pub sort_fields: Option<Vec<MergeSortField>>,
    pub score_docs: Vec<ScoreDoc>,
    /// a collapse's (TopFieldGroups): its field and each score document's
    /// group value (the sort fields are then always given)
    pub collapse: Option<(String, Vec<SortFieldValue>)>,
}

/// SortField.Type, by its ordinal (the types a merged sort field has)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LuceneSortType {
    Score = 0,
    Doc = 1,
    String = 2,
    Int = 3,
    Float = 4,
    Long = 5,
    Double = 6,
}

/// The missing value of a merged sort field (writeMissingValue): a generic
/// value (null here: the numeric comparator sources give none), or
/// SortField.STRING_FIRST or STRING_LAST
#[derive(Debug, Clone, PartialEq)]
pub enum SortMissing {
    Null,
    StringFirst,
    StringLast,
    /// a value of its own (a single point's geo distance sort:
    /// LatLonPointSortField's Double.POSITIVE_INFINITY)
    Value(es_codec::stream::Generic),
}

/// A shard's SortField as Lucene.rewriteMergeSortField turns it into the
/// generic one the coordinator merges by: its field (none for the score
/// and the doc), type, missing value and direction
#[derive(Debug, Clone, PartialEq)]
pub struct MergeSortField {
    pub field: Option<String>,
    pub ty: LuceneSortType,
    pub missing: SortMissing,
    pub reverse: bool,
}

impl MergeSortField {
    /// Lucene.writeSortField
    pub(crate) fn write(&self, out: &mut StreamOut) {
        out.write_optional_string(self.field.as_deref());
        out.write_vint(self.ty as i32);
        match &self.missing {
            SortMissing::Null => {
                out.write_byte(0);
                // writeGenericValue(null)
                out.write_byte(0xff);
            }
            SortMissing::StringFirst => out.write_byte(1),
            SortMissing::StringLast => out.write_byte(2),
            SortMissing::Value(v) => {
                out.write_byte(0);
                out.write_generic(v);
            }
        }
        out.write_bool(self.reverse);
    }
}

pub(crate) fn write_sort_fields(fields: &[MergeSortField], out: &mut StreamOut) {
    out.write_vint(fields.len() as i32);
    fields.iter().for_each(|f| f.write(out));
}

/// A FieldDoc's value for one sort entry (Lucene.writeSortValue): the
/// Java classes a comparator gives, and those a DocValueFormat formats
/// a value as (a String, a Boolean, a BigInteger)
#[derive(Debug, Clone, PartialEq)]
pub enum SortFieldValue {
    Null,
    String(String),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bool(bool),
    BytesRef(Vec<u8>),
    /// a BigInteger, by its decimal digits
    BigInteger(String),
}

impl SortFieldValue {
    /// Lucene.readSortValue
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<SortFieldValue> {
        Ok(match input.read_byte()? {
            0 => SortFieldValue::Null,
            1 => SortFieldValue::String(input.read_string()?),
            2 => SortFieldValue::Int(input.read_int()?),
            3 => SortFieldValue::Long(input.read_long()?),
            4 => SortFieldValue::Float(input.read_float()?),
            5 => SortFieldValue::Double(input.read_double()?),
            8 => SortFieldValue::Bool(input.read_bool()?),
            9 => SortFieldValue::BytesRef(input.read_byte_array()?),
            10 => SortFieldValue::BigInteger(input.read_string()?),
            other => return crate::search::not_supported(format!("a sort value of type [{other}]")),
        })
    }

    pub(crate) fn write(&self, out: &mut StreamOut) {
        match self {
            SortFieldValue::Null => out.write_byte(0),
            SortFieldValue::String(s) => {
                out.write_byte(1);
                out.write_string(s);
            }
            SortFieldValue::Bool(b) => {
                out.write_byte(8);
                out.write_bool(*b);
            }
            SortFieldValue::BigInteger(digits) => {
                out.write_byte(10);
                out.write_string(digits);
            }
            SortFieldValue::Int(i) => {
                out.write_byte(2);
                out.write_int(*i);
            }
            SortFieldValue::Long(l) => {
                out.write_byte(3);
                out.write_long(*l);
            }
            SortFieldValue::Float(f) => {
                out.write_byte(4);
                out.write_float(*f);
            }
            SortFieldValue::Double(d) => {
                out.write_byte(5);
                out.write_double(*d);
            }
            SortFieldValue::BytesRef(b) => {
                out.write_byte(9);
                out.write_byte_array(b);
            }
        }
    }
}

/// A sort entry's DocValueFormat (a named writeable)
#[derive(Debug, Clone, PartialEq)]
pub enum DocValueFormat {
    Raw,
    Bool,
    Ip,
    /// DateTime: the formatter's pattern and locale, the zone, the
    /// resolution (milliseconds 0, nanoseconds 1) and whether sort values
    /// are formatted (a requested format)
    DateTime { pattern: String, locale: String, zone: String, nanos: bool, format_sort_values: bool },
    Tsid,
    /// Decimal: a java.text.DecimalFormat pattern
    Decimal(String),
}

impl DocValueFormat {
    pub(crate) fn write(&self, out: &mut StreamOut) {
        match self {
            DocValueFormat::Raw => out.write_string("raw"),
            DocValueFormat::Bool => out.write_string("bool"),
            DocValueFormat::Ip => out.write_string("ip"),
            DocValueFormat::Tsid => out.write_string("tsid"),
            DocValueFormat::Decimal(pattern) => {
                out.write_string("decimal");
                out.write_string(pattern);
            }
            DocValueFormat::DateTime { pattern, locale, zone, nanos, format_sort_values } => {
                out.write_string("date_time");
                out.write_string(pattern);
                out.write_string(locale);
                out.write_string(zone);
                out.write_vint(*nanos as i32);
                out.write_bool(*format_sort_values);
            }
        }
    }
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
/// failure, then the merge result (the reduced top documents, the
/// partially reduced aggregations, the estimated size: their uncompressed
/// size) and the hit statistics
pub fn write_node_query_response(
    results: &[std::result::Result<ShardQueryResult, WireException>],
    top_docs: Option<&TopDocs>,
    aggs: Option<&[crate::aggregations::InternalAggregation]>,
    stats: &TopDocsStats,
    out: &mut StreamOut,
    version: TransportVersion,
) -> crate::search::Result<()> {
    write_shard_results(results, out, version)?;
    if version.supports(self::version("batched_response_might_include_reduction_failure")) {
        out.write_bool(false);
    }
    // Lucene.writeTopDocsIncludingShardIndex: none, score, field or group documents
    match top_docs {
        None if version.supports(self::version("search_incremental_top_docs_null")) => out.write_byte(0xff),
        None => {
            out.write_byte(0);
            write_total_hits(out, 0, false);
            out.write_vint(0);
        }
        Some(t) => {
            out.write_byte(match (&t.collapse, &t.sort_fields) {
                (Some(_), _) => 2,
                (None, Some(_)) => 1,
                (None, None) => 0,
            });
            write_total_hits(out, t.total_hits, t.lower_bound);
            if let Some((field, _)) = &t.collapse {
                out.write_string(field);
            }
            if let Some(fields) = &t.sort_fields {
                write_sort_fields(fields, out);
            }
            out.write_vint(t.score_docs.len() as i32);
            for (i, d) in t.score_docs.iter().enumerate() {
                if t.sort_fields.is_some() {
                    // Lucene.writeFieldDoc: the values, then the document
                    out.write_vint(d.fields.len() as i32);
                    d.fields.iter().for_each(|v| v.write(out));
                }
                out.write_vint(d.doc);
                out.write_float(d.score);
                // a group's value goes after its document (writeSortValue)
                if let Some((_, values)) = &t.collapse {
                    values[i].write(out);
                }
                out.write_vint(d.shard_index);
            }
        }
    }
    // the reduced aggregations
    let estimated_size = match aggs {
        Some(aggs) => {
            out.write_bool(true);
            crate::aggregations::write_delayable_aggregations(aggs, out, version)?
        }
        None => {
            out.write_bool(false);
            0
        }
    };
    out.write_vlong(estimated_size);
    stats.write(out);
    Ok(())
}

/// Each shard's result or failure, in the request's order
fn write_shard_results(
    results: &[std::result::Result<ShardQueryResult, WireException>],
    out: &mut StreamOut,
    version: TransportVersion,
) -> Result<()> {
    out.write_vint(results.len() as i32);
    for result in results {
        match result {
            Ok(r) => {
                out.write_bool(true);
                r.write(out, version)?;
            }
            Err(e) => {
                out.write_bool(false);
                e.write(out);
            }
        }
    }
    Ok(())
}

/// NodeQueryResponse, written as the data node writes it when the partial
/// reduction of its shards' results failed (writeReductionFailureResponse):
/// each shard's result or failure, then the reduction's failure in place
/// of the merge result
pub fn write_node_query_reduction_failure(
    results: &[std::result::Result<ShardQueryResult, WireException>],
    failure: &WireException,
    out: &mut StreamOut,
    version: TransportVersion,
) -> crate::search::Result<()> {
    if !version.supports(self::version("batched_response_might_include_reduction_failure")) {
        return crate::search::not_supported("a reduction failure for a node of an older transport version");
    }
    write_shard_results(results, out, version)?;
    out.write_bool(true);
    failure.write(out);
    Ok(())
}

/// A ShardSearchRequest: the search of one shard, as the query phase
/// (search[phase/query]) receives it and a fetch request carries it along
#[derive(Debug, Clone, PartialEq)]
pub struct ShardSearchRequest {
    pub parent_task: ParentTask,
    pub shard_id: ShardId,
    pub search_type: u8,
    /// the shard's index among the search's shards, and their number
    pub shard_request_index: i32,
    pub number_of_shards: i32,
    /// a scroll's keep alive
    pub scroll: Option<TimeValue>,
    pub source: Option<SearchSource>,
    pub alias_filter: AliasFilter,
    pub index_boost: f32,
    pub now_in_millis: i64,
    pub request_cache: Option<bool>,
    pub cluster_alias: Option<String>,
    pub allow_partial_search_results: bool,
    /// the shard may answer a null result when the query cannot match there
    pub can_return_null_response_if_match_no_docs: bool,
    /// the coordinator rebuilds the shard request itself: the result
    /// leaves it out
    pub enable_shard_results_skip_request: bool,
    pub reader_id: Option<ContextId>,
    pub keep_alive: Option<TimeValue>,
    /// the transport version of the channel the coordinator searches over
    pub channel_version: i32,
    pub wait_for_checkpoint: i64,
    pub wait_for_checkpoints_timeout: TimeValue,
    pub force_synthetic_source: bool,
    /// the search's slices (SliceIndexing.toSearchSlice form: `_all` or
    /// the slices), None when the search named none
    pub slice_routing: Option<String>,
    pub split_shard_count_summary: Option<i32>,
    pub original_indices: OriginalIndices,
}

/// SearchType ids: DFS_QUERY_THEN_FETCH 0, QUERY_THEN_FETCH 1
const MAX_SEARCH_TYPE: u8 = 1;

/// SearchTransportService.QUERY_ACTION_NAME
pub const QUERY_ACTION_NAME: &str = "indices:data/read/search[phase/query]";
/// SearchTransportService.QUERY_SCROLL_ACTION_NAME, QUERY_FETCH_SCROLL_ACTION_NAME
/// and FETCH_ID_SCROLL_ACTION_NAME: a scroll's later rounds
pub const QUERY_SCROLL_ACTION_NAME: &str = "indices:data/read/search[phase/query/scroll]";
pub const QUERY_FETCH_SCROLL_ACTION_NAME: &str = "indices:data/read/search[phase/query+fetch/scroll]";
pub const FETCH_ID_SCROLL_ACTION_NAME: &str = "indices:data/read/search[phase/fetch/id/scroll]";
/// SearchTransportService.CLEAR_SCROLL_CONTEXTS_ACTION_NAME: a node frees
/// all its scroll contexts (its request and response carry nothing more)
pub const CLEAR_SCROLL_CONTEXTS_ACTION_NAME: &str = "indices:data/read/search[clear_scroll_contexts]";

/// TransportOpenPointInTimeAction.OPEN_SHARD_READER_CONTEXT_NAME: a shard's
/// point in time context opened
pub const OPEN_READER_CONTEXT_ACTION_NAME: &str = "indices:data/read/open_reader_context";

/// ShardOpenReaderRequest: the shard, the indices the request named, the
/// keep alive and the split shard count summary
#[derive(Debug, Clone, PartialEq)]
pub struct OpenReaderRequest {
    pub parent_task: ParentTask,
    pub shard_id: ShardId,
    pub original_indices: OriginalIndices,
    pub keep_alive: TimeValue,
    pub split_shard_count_summary: Option<i32>,
}

fn open_reader_split_version() -> TransportVersion {
    TransportVersion::from_name("open_reader_split_shard_count_summary")
}

impl OpenReaderRequest {
    /// ShardOpenReaderRequest(StreamInput)
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<OpenReaderRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let shard_id = ShardId::read(&mut input)?;
        let original_indices = OriginalIndices::read(&mut input, version)?;
        let keep_alive = TimeValue::read(&mut input)?;
        let split_shard_count_summary = if version.supports(open_reader_split_version()) { Some(input.read_vint()?) } else { None };
        expect_end(&input, OPEN_READER_CONTEXT_ACTION_NAME)?;
        Ok(OpenReaderRequest { parent_task, shard_id, original_indices, keep_alive, split_shard_count_summary })
    }

    /// ShardOpenReaderRequest.writeTo
    pub fn write_request(&self, version: TransportVersion) -> Vec<u8> {
        let mut out = StreamOut::new();
        crate::search::write_parent_task(&self.parent_task, &mut out);
        self.shard_id.write(&mut out);
        self.original_indices.write(&mut out, version);
        self.keep_alive.write(&mut out);
        if version.supports(open_reader_split_version()) {
            out.write_vint(self.split_shard_count_summary.unwrap_or(0));
        }
        out.into_bytes()
    }
}

/// ShardOpenReaderResponse: the context opened
pub fn write_open_reader_response(context_id: &ContextId) -> Vec<u8> {
    let mut out = StreamOut::new();
    context_id.write(&mut out);
    out.into_bytes()
}

/// ShardOpenReaderResponse(StreamInput)
pub fn read_open_reader_response(body: &[u8]) -> Result<ContextId> {
    let mut input = StreamIn::new(body);
    let id = ContextId::read(&mut input)?;
    if input.remaining() != 0 {
        return Err(StreamError(format!(
            "Message not fully read (response) for action [{OPEN_READER_CONTEXT_ACTION_NAME}], available [{}]",
            input.remaining()
        ))
        .into());
    }
    Ok(id)
}

/// ClearScrollContextsRequest.writeTo: its parent task alone
pub fn write_clear_scroll_contexts_request(parent_task: &ParentTask) -> Vec<u8> {
    let mut out = StreamOut::new();
    crate::search::write_parent_task(parent_task, &mut out);
    out.into_bytes()
}

/// ClearScrollContextsRequest(StreamInput)
pub fn read_clear_scroll_contexts_request(body: &[u8]) -> Result<ParentTask> {
    let mut input = StreamIn::new(body);
    let parent_task = read_parent_task(&mut input)?;
    expect_end(&input, CLEAR_SCROLL_CONTEXTS_ACTION_NAME)?;
    Ok(parent_task)
}

/// ShardFetchRequest's last emitted document: what a scroll's shard
/// continues after (a ScoreDoc, or a FieldDoc in a sorted search)
#[derive(Debug, Clone, PartialEq)]
pub enum LastEmittedDoc {
    Score { doc: i32, score: f32 },
    Field { doc: i32, score: f32, fields: Vec<SortFieldValue> },
}

impl LastEmittedDoc {
    /// ShardFetchRequest's flag (0: none, 1: a FieldDoc, 2: a ScoreDoc),
    /// then Lucene.readFieldDoc or readScoreDoc
    fn read_optional(input: &mut StreamIn<'_>) -> Result<Option<LastEmittedDoc>> {
        Ok(match input.read_byte()? {
            0 => None,
            1 => {
                let n = input.read_vint()?;
                let fields = (0..n.max(0)).map(|_| SortFieldValue::read(input)).collect::<Result<Vec<_>>>()?;
                Some(LastEmittedDoc::Field { doc: input.read_vint()?, score: input.read_float()?, fields })
            }
            2 => Some(LastEmittedDoc::Score { doc: input.read_vint()?, score: input.read_float()? }),
            flag => return Err(StreamError(format!("Unknown flag: {flag}")).into()),
        })
    }

    /// ShardFetchRequest.writeTo's flag and document
    pub(crate) fn write_optional(doc: Option<&LastEmittedDoc>, out: &mut StreamOut) {
        match doc {
            None => out.write_byte(0),
            Some(LastEmittedDoc::Field { doc, score, fields }) => {
                out.write_byte(1);
                out.write_vint(fields.len() as i32);
                fields.iter().for_each(|f| f.write(out));
                out.write_vint(*doc);
                out.write_float(*score);
            }
            Some(LastEmittedDoc::Score { doc, score }) => {
                out.write_byte(2);
                out.write_vint(*doc);
                out.write_float(*score);
            }
        }
    }
}

/// InternalScrollSearchRequest: the context of a scroll's shard and the
/// keep alive the round renews it with
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollQueryRequest {
    pub parent_task: ParentTask,
    pub context_id: ContextId,
    pub scroll: Option<TimeValue>,
}

impl ScrollQueryRequest {
    /// InternalScrollSearchRequest(StreamInput), for `action`
    pub fn read_request(body: &[u8], action: &str) -> Result<ScrollQueryRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let context_id = ContextId::read(&mut input)?;
        let scroll = TimeValue::read_optional(&mut input)?;
        expect_end(&input, action)?;
        Ok(ScrollQueryRequest { parent_task, context_id, scroll })
    }

    /// InternalScrollSearchRequest.writeTo
    pub fn write_request(&self) -> Vec<u8> {
        let mut out = StreamOut::new();
        crate::search::write_parent_task(&self.parent_task, &mut out);
        self.context_id.write(&mut out);
        out.write_bool(self.scroll.is_some());
        if let Some(t) = &self.scroll {
            t.write(&mut out);
        }
        out.into_bytes()
    }
}

/// ScrollQuerySearchResult: the shard, then its query result
pub fn write_scroll_query_result(target: &ShardTarget, result: &ShardQueryResult, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    target.write(out);
    result.write(out, version)
}

impl ShardSearchRequest {
    pub(crate) fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardSearchRequest> {
        let parent_task = read_parent_task(input)?;
        let shard_id = ShardId::read(input)?;
        let search_type = input.read_byte()?;
        if search_type > MAX_SEARCH_TYPE {
            return Err(StreamError(format!("No search type for [{search_type}]")).into());
        }
        let shard_request_index = input.read_vint()?;
        let number_of_shards = input.read_vint()?;
        let scroll = TimeValue::read_optional(input)?;
        let source = if input.read_bool()? { Some(SearchSource::read(input, version)?) } else { None };
        let alias_filter = AliasFilter::read(input, version)?;
        let index_boost = input.read_float()?;
        let now_in_millis = input.read_vlong()?;
        let request_cache = input.read_optional_bool()?;
        let cluster_alias = input.read_optional_string()?;
        let allow_partial_search_results = input.read_bool()?;
        let can_return_null_response_if_match_no_docs = input.read_bool()?;
        let enable_shard_results_skip_request =
            if version.supports(self::version("shard_results_skip_shard_search_request")) { input.read_bool()? } else { false };
        if input.read_bool()? {
            return not_supported("the bottom sort values of a shard search request");
        }
        let reader_id = read_optional_context(input)?;
        let keep_alive = TimeValue::read_optional(input)?;
        // TransportVersion.readVersion
        let channel_version = input.read_vint()?;
        let wait_for_checkpoint = input.read_long()?;
        let wait_for_checkpoints_timeout = TimeValue::read(input)?;
        let force_synthetic_source = input.read_bool()?;
        let slice_routing =
            if version.supports(self::version("search_slice_routing_state")) { input.read_optional_string()? } else { None };
        let split_shard_count_summary = read_split(input, version)?;
        let original_indices = OriginalIndices::read(input, version)?;
        // the coordinating node (for a chunked fetch to stream back to)
        if version.supports(self::version("chunked_fetch_phase")) && input.read_bool()? {
            DiscoveryNode::read(input)?;
        }
        Ok(ShardSearchRequest {
            parent_task,
            shard_id,
            search_type,
            shard_request_index,
            number_of_shards,
            scroll,
            source,
            alias_filter,
            index_boost,
            now_in_millis,
            request_cache,
            cluster_alias,
            allow_partial_search_results,
            can_return_null_response_if_match_no_docs,
            enable_shard_results_skip_request,
            reader_id,
            keep_alive,
            channel_version,
            wait_for_checkpoint,
            wait_for_checkpoints_timeout,
            force_synthetic_source,
            slice_routing,
            split_shard_count_summary,
            original_indices,
        })
    }

    /// A query phase request (search[phase/query])
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<ShardSearchRequest> {
        let mut input = StreamIn::new(body);
        let r = ShardSearchRequest::read(&mut input, version)?;
        expect_end(&input, QUERY_ACTION_NAME)?;
        Ok(r)
    }
}

/// QuerySearchResult, as the query phase of one shard answers it
pub fn write_query_result(result: &ShardQueryResult, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    result.write(out, version)
}

/// QueryFetchSearchResult: the query phase's result and the fetch's, when
/// the search has one shard (SearchService.executeQueryPhase fetches at once)
pub fn write_query_fetch_result(
    result: &ShardQueryResult,
    context_id: &ContextId,
    hits: Vec<(i32, SearchHit)>,
    out: &mut StreamOut,
    version: TransportVersion,
) -> Result<()> {
    result.write(out, version)?;
    // the fetch reads the totals and maximum score of the query result in
    // the same context
    let (total, max_score) = match &result.top_docs {
        Some(t) => (Some((t.total_hits, t.lower_bound)), t.max_score),
        None => (None, f32::NAN),
    };
    write_fetch_result_of(context_id, hits, false, total, max_score, out, version);
    Ok(())
}

/// ShardFetchSearchRequest: the context, the documents to fetch (in the
/// coordinator's order), the shard request, the rescored documents and a
/// DFS search's summed statistics and a scroll's last emitted document; a
/// request holding rank documents fails as not supported
#[derive(Debug, Clone, PartialEq)]
pub struct FetchRequest {
    pub context_id: ContextId,
    pub doc_ids: Vec<i32>,
    /// a scroll's: the last of the shard's documents the page holds
    pub last_emitted: Option<LastEmittedDoc>,
    pub shard_request: Option<ShardSearchRequest>,
    /// RescoreDocIds: each rescorer's index with the documents the shard's
    /// query result named for it (a set: the order is the sender's)
    pub rescore_doc_ids: Vec<(i32, Vec<i32>)>,
    /// the coordinating node asked for its hits in chunks
    pub chunked: bool,
    /// a DFS search's statistics of every shard, summed, as its query
    /// phase had them
    pub dfs: Option<crate::dfs::AggregatedDfs>,
    pub original_indices: OriginalIndices,
    /// the coordinating node's search task
    pub coordinating_task: i64,
}

impl FetchRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<FetchRequest> {
        let mut input = StreamIn::new(body);
        read_parent_task(&mut input)?;
        let context_id = ContextId::read(&mut input)?;
        let n = input.read_vint()?;
        let doc_ids = (0..n.max(0)).map(|_| input.read_vint()).collect::<std::result::Result<Vec<_>, _>>()?;
        let last_emitted = LastEmittedDoc::read_optional(&mut input)?;
        let original_indices = OriginalIndices::read(&mut input, version)?;
        let shard_request = if input.read_bool()? { Some(ShardSearchRequest::read(&mut input, version)?) } else { None };
        // RescoreDocIds: readMap(readVInt, readCollectionAsSet(readVInt))
        let n = input.read_vint()?;
        let mut rescore_doc_ids = Vec::new();
        for _ in 0..n.max(0) {
            let rescorer = input.read_vint()?;
            let m = input.read_vint()?;
            let docs = (0..m.max(0)).map(|_| input.read_vint()).collect::<std::result::Result<Vec<_>, _>>()?;
            rescore_doc_ids.push((rescorer, docs));
        }
        let dfs = if input.read_bool()? { Some(crate::dfs::AggregatedDfs::read(&mut input)?) } else { None };
        if input.read_bool()? {
            return not_supported("the rank documents of a fetch");
        }
        let mut chunked = false;
        let mut coordinating_task = -1;
        if version.supports(self::version("chunked_fetch_phase")) {
            if input.read_bool()? {
                DiscoveryNode::read(&mut input)?;
                chunked = true;
            }
            coordinating_task = input.read_long()?;
        }
        expect_end(&input, FETCH_ID_ACTION_NAME)?;
        Ok(FetchRequest { context_id, doc_ids, last_emitted, shard_request, rescore_doc_ids, chunked, dfs, original_indices, coordinating_task })
    }
}

/// ShardFetchRequest: a scroll round's fetch (search[phase/fetch/id/scroll])
/// of the documents of a context, and the last one the shard emits
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollFetchRequest {
    pub parent_task: ParentTask,
    pub context_id: ContextId,
    pub doc_ids: Vec<i32>,
    pub last_emitted: Option<LastEmittedDoc>,
}

impl ScrollFetchRequest {
    /// ShardFetchRequest(StreamInput)
    pub fn read_request(body: &[u8]) -> Result<ScrollFetchRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let context_id = ContextId::read(&mut input)?;
        let n = input.read_vint()?;
        let doc_ids = (0..n.max(0)).map(|_| input.read_vint()).collect::<std::result::Result<Vec<_>, _>>()?;
        let last_emitted = LastEmittedDoc::read_optional(&mut input)?;
        expect_end(&input, FETCH_ID_SCROLL_ACTION_NAME)?;
        Ok(ScrollFetchRequest { parent_task, context_id, doc_ids, last_emitted })
    }

    /// ShardFetchRequest.writeTo
    pub fn write_request(&self) -> Vec<u8> {
        let mut out = StreamOut::new();
        crate::search::write_parent_task(&self.parent_task, &mut out);
        self.context_id.write(&mut out);
        out.write_vint(self.doc_ids.len() as i32);
        self.doc_ids.iter().for_each(|d| out.write_vint(*d));
        LastEmittedDoc::write_optional(self.last_emitted.as_ref(), &mut out);
        out.into_bytes()
    }
}

/// FetchSearchResult: the context and the hits fetched (no score, no
/// shard). A coordinating node that asked for chunks reads the hits from
/// the last chunk: each hit after its position, the chunk starting at
/// sequence 0. Written as the one chunk a fetch whose hits fit the
/// chunk's target size sends (the hits array left empty), the hits of a
/// fetch for a coordinator that did not ask for chunks in the hits array.
/// FetchSearchResult: `hits` are the fetched documents' Lucene doc ids and
/// hits in the order the request names them
pub fn write_fetch_result(
    context_id: &ContextId,
    hits: Vec<(i32, SearchHit)>,
    chunked: bool,
    out: &mut StreamOut,
    version: TransportVersion,
) {
    write_fetch_result_of(context_id, hits, chunked, None, f32::NAN, out, version)
}

/// FetchSearchResult, its hits with the totals and maximum score of the
/// context's query result (none and NaN for a fetch of its own: the
/// context's query result is a new one)
fn write_fetch_result_of(
    context_id: &ContextId,
    hits: Vec<(i32, SearchHit)>,
    chunked: bool,
    total: Option<(i64, bool)>,
    max_score: f32,
    out: &mut StreamOut,
    version: TransportVersion,
) {
    context_id.write(out);
    let with_chunk = chunked && version.supports(self::version("chunked_fetch_phase")) && !hits.is_empty();
    let (array, chunk) = if with_chunk { (Vec::new(), hits) } else { (hits.into_iter().map(|(_, h)| h).collect(), Vec::new()) };
    SearchHits { total, max_score, hits: array }.write(out, version);
    // profile
    out.write_bool(false);
    if version.supports(self::version("chunked_fetch_phase")) {
        if chunk.is_empty() {
            out.write_long(-1);
            out.write_int(0);
        } else {
            // StreamingFetchPhaseDocsIterator reads the documents in doc id
            // order and sends them so, each after its place in the request
            // (FetchPhaseDocsIterator.DocIdToIndex: a stable sort)
            let positions = version.supports(self::version("chunked_fetch_doc_id_order"));
            let mut order: Vec<usize> = (0..chunk.len()).collect();
            if positions {
                order.sort_by_key(|&i| chunk[i].0);
            }
            let mut bytes = StreamOut::new();
            for i in order {
                if positions {
                    bytes.write_vint(i as i32);
                }
                chunk[i].1.write(&mut bytes, version);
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
    use crate::search::{SortBuilder, SortOrder};
    use es_codec::stream::Generic;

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
            top_docs: top_docs.map(|(total, lower_bound, max_score)| ShardTopDocs::empty(total, lower_bound, max_score)),
            sort: None,
            timed_out: false,
            terminated_early: None,
            service_time_ewma: ewma,
            node_queue_size: 0,
            rescore_doc_ids: Vec::new(),
            suggest: None,
            empty_sort_formats: false,
            aggs: None,
            reduced: true,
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
    fn a_node_query_request_reads_its_highlighting_and_writes_it_back() {
        use crate::search::Highlight;
        // the highlight of a search, written again, is the bytes it was read from
        let written = |h: &Highlight, golden: &[u8]| {
            let mut out = StreamOut::new();
            h.write(&mut out);
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            let mut input = StreamIn::new(&bytes);
            let again = Highlight::read(&mut input, es()).unwrap();
            let mut out = StreamOut::new();
            again.write(&mut out);
            assert_eq!(out.into_bytes(), bytes);
        };
        // "fields":[{"title":{}},{"body":{"order":"score"}}]
        let golden = include_bytes!("../testdata/node_query_request_highlight_order.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let h = r.search.source.as_ref().unwrap().highlight.as_ref().unwrap();
        assert!(h.use_explicit_field_order);
        assert_eq!(h.fields.iter().map(|f| (f.name.as_str(), f.options.order)).collect::<Vec<_>>(), [("title", None), ("body", Some(1))]);
        written(h, golden);
        // "body":{"no_match_size":25,"highlight_query":{"match":{"body":"zebra"}}}
        let golden = include_bytes!("../testdata/node_query_request_highlight_no_match.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let h = r.search.source.as_ref().unwrap().highlight.as_ref().unwrap();
        assert!(!h.use_explicit_field_order);
        let body = &h.fields[0];
        assert_eq!((h.fields.len(), body.name.as_str(), body.options.no_match_size), (1, "body", Some(25)));
        assert!(body.options.highlight_query.is_some() && h.options.highlight_query.is_none());
        written(h, golden);
    }

    #[test]
    fn a_node_query_request_reads_its_aggregations() {
        use crate::aggregations::{BucketOrder, BuilderKind, MetricType};
        let golden = include_bytes!("../testdata/node_query_request_aggs.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.as_ref().unwrap();
        let tree = source.aggregations.as_ref().unwrap();
        let shape = |t: &crate::aggregations::AggregationTree| -> Vec<(String, String, Option<String>)> {
            t.aggs
                .iter()
                .map(|a| match &a.kind {
                    BuilderKind::Terms(t) => (a.name.clone(), format!("terms {} {:?}", t.required_size, t.order), t.source.field.clone()),
                    BuilderKind::Metric { ty, source } => (a.name.clone(), ty.name().to_string(), source.field.clone()),
                    other => (a.name.clone(), other.type_name().to_string(), None),
                })
                .collect()
        };
        let count_then_key = BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]);
        assert_eq!(shape(tree), [("a".to_string(), format!("terms 10 {count_then_key:?}"), Some("g".to_string()))]);
        let a = &tree.aggs[0];
        assert_eq!(
            shape(&a.subs),
            [
                ("b".to_string(), format!("terms 2 {count_then_key:?}"), Some("k".to_string())),
                ("av".to_string(), MetricType::Avg.name().to_string(), Some("d".to_string())),
            ]
        );
        assert_eq!(
            shape(&a.subs.aggs[0].subs),
            [("s".to_string(), "sum".to_string(), Some("d".to_string())), ("m".to_string(), "max".to_string(), Some("n".to_string()))]
        );
        let BuilderKind::Terms(t) = &a.kind else { unreachable!() };
        assert_eq!((t.shard_size, t.min_doc_count, t.shard_min_doc_count, t.collect_mode), (-1, 1, 0, None));
        // the search source, written again, is the request's own bytes
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let written = out.into_bytes();
        assert!(golden.windows(written.len()).any(|w| w == written.as_slice()));
    }

    #[test]
    fn a_node_query_response_is_written_as_the_data_node_writes_it() {
        let score = f32::from_bits(0x3e3ab281);
        let top_docs = TopDocs {
            total_hits: 2,
            lower_bound: false,
            sort_fields: None,
            collapse: None,
            score_docs: vec![
                ScoreDoc { doc: 0, score, shard_index: 1, fields: Vec::new() },
                ScoreDoc { doc: 1, score, shard_index: 1, fields: Vec::new() },
            ],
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
        write_node_query_response(&[result(1, 10, None, 0), result(2, 10, None, 3_105_260)], Some(&top_docs), None, &stats, &mut out, es()).unwrap();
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
        write_node_query_response(&results, None, None, &stats, &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response_size0.bin").to_vec());
    }

    fn n_desc() -> Vec<MergeSortField> {
        vec![MergeSortField { field: Some("n".into()), ty: LuceneSortType::Long, missing: SortMissing::Null, reverse: true }]
    }

    #[test]
    fn a_sorted_node_query_response_holds_field_documents() {
        // sort on the long n, descending: shard 0 holds 3, shard 1 holds 1 and 2
        let sorted = |id, ewma| {
            result(id, 10, None, ewma).map(|mut r| {
                r.sort = Some((vec![DocValueFormat::Raw], n_desc()));
                r
            })
        };
        let doc = |doc, n, shard_index| ScoreDoc { doc, score: f32::NAN, shard_index, fields: vec![SortFieldValue::Long(n)] };
        let top_docs = TopDocs { total_hits: 3, lower_bound: false, sort_fields: Some(n_desc()), score_docs: vec![doc(0, 3, 0), doc(1, 2, 1), doc(0, 1, 1)], collapse: None };
        let stats = TopDocsStats {
            track_total_hits_up_to: 10_000,
            max_score: f32::NEG_INFINITY,
            total_hits: 3,
            lower_bound: false,
            fetch_hits: 3,
            timed_out: false,
            terminated_early: None,
        };
        let mut out = StreamOut::new();
        write_node_query_response(&[sorted(11, 2_506_586), sorted(12, 2_865_017)], Some(&top_docs), None, &stats, &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response_sorted.bin").to_vec());
    }

    #[test]
    fn a_node_query_request_reads_its_collapse_and_writes_it_back() {
        // the search source, written again, is the request's own bytes
        let source_of = |golden: &[u8]| {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            source.collapse.unwrap()
        };
        // "collapse":{"field":"tag","inner_hits":{"name":"top","size":2,"sort":[{"n":"desc"}]}}
        let c = source_of(include_bytes!("../testdata/node_query_request_collapse_inner_hits.bin"));
        assert_eq!((c.field.as_str(), c.max_concurrent_group_requests, c.inner_hits.len()), ("tag", 0, 1));
        let h = &c.inner_hits[0];
        assert_eq!((h.name.as_deref(), h.from, h.size, h.sorts.as_ref().map(Vec::len)), (Some("top"), 0, 2, Some(1)));
        // "max_concurrent_group_searches":2,"inner_hits":[{"name":"a","size":1},
        // {"name":"b","from":1,"size":2,"_source":false,"docvalue_fields":["n"],"version":true}]
        let c = source_of(include_bytes!("../testdata/node_query_request_collapse_two_inner_hits.bin"));
        assert_eq!(c.max_concurrent_group_requests, 2);
        let names: Vec<_> = c.inner_hits.iter().map(|h| (h.name.as_deref(), h.from, h.size, h.version)).collect();
        assert_eq!(names, [(Some("a"), 0, 1, false), (Some("b"), 1, 2, true)]);
        let b = &c.inner_hits[1];
        assert!(b.fetch_source.is_some() && b.docvalue_fields.as_ref().is_some_and(|f| f[0].field == "n"));
        // "inner_hits":{"name":"i","collapse":{"field":"n"}}
        let c = source_of(include_bytes!("../testdata/node_query_request_collapse_inner_collapse.bin"));
        let inner = c.inner_hits[0].collapse.as_ref().unwrap();
        assert_eq!((inner.field.as_str(), inner.inner_hits.len()), ("n", 0));
    }

    #[test]
    fn a_collapsed_node_query_response_holds_group_documents() {
        let session = || "J_Hg6-P5S0KJInCYr8ycOg".to_string();
        let shard = |id: Option<i64>, ewma, sort| {
            Ok(ShardQueryResult {
                context_id: id.map(|id| ContextId { id, session_id: session(), searcher_id: None }),
                from: 0,
                size: 10,
                top_docs: None,
                sort: Some((vec![DocValueFormat::Raw], sort)),
                timed_out: false,
                terminated_early: None,
                service_time_ewma: ewma,
                node_queue_size: 0,
                rescore_doc_ids: Vec::new(),
                suggest: None,
                empty_sort_formats: false,
            aggs: None,
            reduced: true,
            })
        };
        let stats = |max_score| TopDocsStats {
            track_total_hits_up_to: 10_000,
            max_score,
            total_hits: 5,
            lower_bound: false,
            fetch_hits: 4,
            timed_out: false,
            terminated_early: None,
        };
        let group = |g: &str| SortFieldValue::BytesRef(g.as_bytes().to_vec());
        // by relevance: the first shard holds none of the top groups, so its
        // live context is freed and its id left out
        let score = vec![MergeSortField { field: None, ty: LuceneSortType::Score, missing: SortMissing::Null, reverse: false }];
        let doc = |doc, bits: u32| ScoreDoc { doc, score: f32::from_bits(bits), shard_index: 1, fields: vec![SortFieldValue::Float(f32::from_bits(bits))] };
        let top_docs = TopDocs {
            total_hits: 5,
            lower_bound: false,
            sort_fields: Some(score.clone()),
            score_docs: vec![doc(2, 0x3f95_0379), doc(0, 0x3f78_b615), doc(3, 0x3e4b_3aa2)],
            collapse: Some(("tag".into(), vec![group("b"), group("a"), group("c")])),
        };
        let mut out = StreamOut::new();
        let results = [shard(None, 0, score.clone()), shard(Some(2), 0, score)];
        write_node_query_response(&results, Some(&top_docs), None, &stats(f32::from_bits(0x3f95_0379)), &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response_collapse.bin").to_vec());
        // sorted on n, descending: a group doc goes without a score
        let doc = |doc, n, shard_index| ScoreDoc { doc, score: f32::NAN, shard_index, fields: vec![SortFieldValue::Long(n)] };
        let top_docs = TopDocs {
            total_hits: 5,
            lower_bound: false,
            sort_fields: Some(n_desc()),
            score_docs: vec![doc(3, 5, 1), doc(2, 4, 1), doc(0, 3, 0)],
            collapse: Some(("tag".into(), vec![group("c"), group("b"), group("a")])),
        };
        let mut out = StreamOut::new();
        let results = [shard(Some(5), 5_056_548, n_desc()), shard(Some(6), 5_174_098, n_desc())];
        write_node_query_response(&results, Some(&top_docs), None, &stats(f32::NEG_INFINITY), &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/node_query_response_collapse_sorted.bin").to_vec());
    }

    #[test]
    fn a_node_query_request_reads_its_term_suggestions_and_writes_them_back() {
        // "suggest":{"text":"lazzy dgo","b":{"term":{"field":"body","min_word_length":3,"max_edits":1}},
        // "a":{"term":{"field":"title","string_distance":"ngram","accuracy":0.3}}}
        let golden = include_bytes!("../testdata/node_query_request_term_suggest.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let suggest = source.suggest.unwrap();
        assert_eq!(suggest.global_text.as_deref(), Some("lazzy dgo"));
        let got: Vec<_> = suggest
            .suggestions
            .iter()
            .map(|(name, s)| {
                let crate::search::SuggesterOptions::Term(t) = &s.options else { panic!("a term suggester") };
                (name.as_str(), s.field.as_str(), s.text.is_none(), t.min_word_length, t.max_edits, t.string_distance, t.accuracy)
            })
            .collect();
        // the coordinating node sends them ordered by name; the defaults
        // (accuracy 0.5, min_word_length 4, max_edits 2) go on the wire
        assert_eq!(got, [("a", "title", true, 4, 2, 4, 0.3), ("b", "body", true, 3, 1, 0, 0.5)]);
    }

    #[test]
    fn a_node_query_request_reads_its_nested_sampler_weighted_avg_and_adjacency_aggregations() {
        use crate::aggregations::BuilderKind;
        let tree = |golden: &[u8]| {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            source.aggregations.unwrap()
        };
        // "c":{"nested":{"path":"comments"},"aggs":{"a":{"terms":{"field":"comments.author"},
        // "aggs":{"r":{"reverse_nested":{},"aggs":{"t":{"terms":{"field":"tag"}}}}}}}}
        let t = tree(include_bytes!("../testdata/node_query_request_aggs_nested.bin"));
        let c = &t.aggs[0];
        assert_eq!((c.name.as_str(), &c.kind), ("c", &BuilderKind::Nested("comments".into())));
        let r = &c.subs.aggs[0].subs.aggs[0];
        assert_eq!((r.name.as_str(), &r.kind, r.subs.aggs.len()), ("r", &BuilderKind::ReverseNested(None), 1));
        // "d":{"diversified_sampler":{"field":"tag","shard_size":3,"max_docs_per_value":1},
        // "aggs":{"t":{"terms":{"field":"tag"}},"x":{"max":{"field":"n"}}}}
        let t = tree(include_bytes!("../testdata/node_query_request_aggs_diversified.bin"));
        let d = &t.aggs[0];
        let BuilderKind::Diversified { source, shard_size, max_docs_per_value, execution_hint } = &d.kind else {
            panic!("{:?}", d.kind)
        };
        assert_eq!((source.field.as_deref(), *shard_size, *max_docs_per_value, execution_hint.as_deref()), (Some("tag"), 3, 1, None));
        assert_eq!(d.subs.aggs.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["t", "x"]);
        // "w":{"weighted_avg":{"value":{"field":"n","missing":2},
        // "weight":{"field":"comments.stars","missing":1},"format":"0.00"}}
        let t = tree(include_bytes!("../testdata/node_query_request_aggs_weighted_avg.bin"));
        let BuilderKind::WeightedAvg { fields, value_type, format } = &t.aggs[0].kind else { panic!("{:?}", t.aggs[0].kind) };
        let mut got: Vec<_> = fields.iter().map(|(k, c)| (k.as_str(), c.field.as_deref(), c.missing.clone())).collect();
        got.sort_by_key(|g| g.0);
        assert_eq!(got, [("value", Some("n"), Generic::Int(2)), ("weight", Some("comments.stars"), Generic::Int(1))]);
        assert_eq!((*value_type, format.as_deref()), (None, Some("0.00")));
        // "m":{"adjacency_matrix":{"separator":"|","filters":{"x":{"range":{"n":{"gte":2}}},
        // "y":{"terms":{"tag":["a","c"]}}}},"aggs":{"s":{"sum":{"field":"n"}}}}
        let t = tree(include_bytes!("../testdata/node_query_request_aggs_adjacency.bin"));
        let BuilderKind::Adjacency { filters, separator } = &t.aggs[0].kind else { panic!("{:?}", t.aggs[0].kind) };
        assert_eq!((filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), separator.as_str()), (vec!["x", "y"], "|"));
    }

    #[test]
    fn a_node_query_request_reads_its_composite_aggregations() {
        use crate::aggregations::{BuilderKind, CompositeSourceKind, IntervalType};
        let composite = |golden: &[u8]| {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            let tree = source.aggregations.unwrap();
            let BuilderKind::Composite(c) = &tree.aggs[0].kind else { panic!("{:?}", tree.aggs[0].kind) };
            (**c).clone()
        };
        // "c":{"composite":{"sources":[{"t":{"date_histogram":{"field":"t","fixed_interval":"12h",
        // "time_zone":"+02:00","format":"yyyy-MM-dd HH:mm","offset":"1h"}}}]}}
        let c = composite(include_bytes!("../testdata/node_query_request_aggs_composite_dates.bin"));
        assert_eq!((c.size, c.sources.len(), &c.after), (10, 1, &None));
        let t = &c.sources[0];
        assert_eq!((t.name.as_str(), t.field.as_deref(), t.format.as_deref(), t.order), ("t", Some("t"), Some("yyyy-MM-dd HH:mm"), 0));
        assert_eq!(
            t.kind,
            CompositeSourceKind::DateHistogram {
                interval: Some("12h".into()),
                interval_type: IntervalType::Fixed,
                time_zone: Some("+02:00".into()),
                offset: 3_600_000,
            }
        );
        // "c":{"composite":{"size":2,"sources":[{"t":{"date_histogram":{"field":"t",
        // "calendar_interval":"1M","missing_bucket":true,"missing_order":"first"}}},
        // {"k":{"terms":{"field":"k"}}}],"after":{"t":null,"k":"a"}}}
        let c = composite(include_bytes!("../testdata/node_query_request_aggs_composite_after.bin"));
        assert_eq!(c.size, 2);
        let (t, k) = (&c.sources[0], &c.sources[1]);
        assert_eq!((t.missing_bucket, t.missing_order, k.missing_bucket, k.kind.clone()), (true, 1, false, CompositeSourceKind::Terms));
        assert!(matches!(&t.kind, CompositeSourceKind::DateHistogram { interval: Some(i), interval_type: IntervalType::Calendar, .. } if i == "1M"));
        let Some(Generic::Map { entries, .. }) = &c.after else { panic!("{:?}", c.after) };
        assert_eq!(entries.len(), 2);
        assert_eq!(entries.iter().find(|(key, _)| *key == Generic::String("t".into())).map(|e| &e.1), Some(&Generic::Null));
        // "c":{"composite":{"sources":[{"h":{"histogram":{"field":"d","interval":5}}},
        // {"b":{"terms":{"field":"b"}}}]},"aggs":{"s":{"sum":{"field":"n"}},"m":{"max":{"field":"d"}}}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_composite_histogram.bin");
        let c = composite(golden);
        assert_eq!(c.sources.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["h", "b"]);
        assert_eq!(c.sources[0].kind, CompositeSourceKind::Histogram { interval: 5.0 });
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let tree = r.search.source.unwrap().aggregations.unwrap();
        assert_eq!(tree.aggs[0].subs.aggs.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["s", "m"]);
    }

    #[test]
    fn a_node_query_request_reads_its_ip_and_geo_aggregations() {
        use crate::aggregations::{AggregationBuilder, BuilderKind};
        let aggs = |golden: &[u8]| -> Vec<AggregationBuilder> {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            source.aggregations.unwrap().aggs
        };
        // "r":{"ip_range":{"field":"ip","keyed":true,"ranges":[{"mask":"10.0.0.0/31"},
        // {"key":"upper","mask":"10.0.0.4/30"}]}}: the masks sent as their bounds
        let a = aggs(include_bytes!("../testdata/node_query_request_aggs_ip_range.bin"));
        let BuilderKind::IpRange { source, ranges, keyed } = &a[0].kind else { panic!("{:?}", a[0].kind) };
        assert_eq!((source.field.as_deref(), *keyed), (Some("ip"), true));
        let text = |v: &str| Some(v.to_string());
        assert_eq!(
            ranges,
            &[(text("10.0.0.0/31"), text("10.0.0.0"), text("10.0.0.2")), (text("upper"), text("10.0.0.4"), text("10.0.0.8"))]
        );
        // "p":{"ip_prefix":{"field":"ip","prefix_length":31,"keyed":true,
        // "append_prefix_length":true,"min_doc_count":9}}
        let a = aggs(include_bytes!("../testdata/node_query_request_aggs_ip_prefix.bin"));
        let BuilderKind::IpPrefix(p) = &a[0].kind else { panic!("{:?}", a[0].kind) };
        assert_eq!((p.prefix_length, p.is_ipv6, p.min_doc_count, p.append_prefix_length, p.keyed), (31, false, 9, true, true));
        // "g":{"geotile_grid":{"field":"loc","precision":4,"bounds":{"top_left":"60, -10",
        // "bottom_right":"30, 20"}},"aggs":{"n":{"sum":{"field":"n"}}}}
        let a = aggs(include_bytes!("../testdata/node_query_request_aggs_geotile.bin"));
        let BuilderKind::GeoGrid(g) = &a[0].kind else { panic!("{:?}", a[0].kind) };
        assert_eq!((g.tile, g.precision, g.size, g.shard_size), (true, 4, 10000, -1));
        assert_eq!((g.top_left, g.bottom_right), ((60.0, -10.0), (30.0, 20.0)));
        assert_eq!(a[0].subs.aggs[0].name, "n");
        // "d":{"geo_distance":{"field":"loc","origin":{"lat":0,"lon":0},"unit":"km",
        // "distance_type":"plane","keyed":true,"ranges":[{"key":"near","to":5000},
        // {"from":5000}]},"aggs":{"t":{"terms":{"field":"tag"}}}}
        let a = aggs(include_bytes!("../testdata/node_query_request_aggs_geo_distance.bin"));
        let BuilderKind::GeoDistance(d) = &a[0].kind else { panic!("{:?}", a[0].kind) };
        assert_eq!((d.origin, d.keyed, d.distance_type, d.unit), ((0.0, 0.0), true, 0, 3));
        assert_eq!(d.ranges, [(text("near"), 0.0, 5000.0), (text("5000.0-*"), 5000.0, f64::INFINITY)]);
        // "b":{"geo_bounds":{"field":"nosuch"}},"c":{"geo_centroid":{"field":"nosuch"}},
        // "g":{"geohash_grid":{"field":"nosuch"}}
        let a = aggs(include_bytes!("../testdata/node_query_request_aggs_geo.bin"));
        let names: Vec<&str> = a.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["b", "c", "g"]);
        assert!(matches!(&a[0].kind, BuilderKind::GeoBounds { wrap_longitude: true, .. }));
        assert!(matches!(&a[1].kind, BuilderKind::GeoCentroid(source) if source.field.as_deref() == Some("nosuch")));
        let BuilderKind::GeoGrid(g) = &a[2].kind else { panic!("{:?}", a[2].kind) };
        assert_eq!((g.tile, g.precision, g.size), (false, 5, 10000));
    }

    #[test]
    fn a_node_query_request_reads_its_significant_terms_aggregations() {
        use crate::aggregations::{AggregationBuilder, BucketCountThresholds, BuilderKind, SignificanceHeuristic};
        let agg = |golden: &[u8]| -> AggregationBuilder {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            source.aggregations.unwrap().aggs.remove(0)
        };
        // "s":{"significant_terms":{"field":"k","min_doc_count":1,"background_filter":
        // {"term":{"g":"g1"}},"chi_square":{"include_negatives":true,"background_is_superset":false}}}
        let a = agg(include_bytes!("../testdata/node_query_request_aggs_significant.bin"));
        let BuilderKind::SignificantTerms(t) = &a.kind else { panic!("{:?}", a.kind) };
        assert_eq!(t.source.field.as_deref(), Some("k"));
        let thresholds = BucketCountThresholds { required_size: 10, shard_size: -1, min_doc_count: 1, shard_min_doc_count: 0 };
        assert_eq!((t.thresholds, t.execution_hint.as_deref(), t.include_exclude.is_none()), (thresholds, None, true));
        assert!(t.background_filter.is_some());
        assert_eq!(t.heuristic, SignificanceHeuristic::ChiSquare { include_negatives: true, background_is_superset: false });
        // "s":{"significant_terms":{"field":"k","size":1,"shard_size":2,
        // "shard_min_doc_count":2,"min_doc_count":1,"exclude":["k0"]}}
        let a = agg(include_bytes!("../testdata/node_query_request_aggs_significant_include.bin"));
        let BuilderKind::SignificantTerms(t) = &a.kind else { panic!("{:?}", a.kind) };
        let thresholds = BucketCountThresholds { required_size: 1, shard_size: 2, min_doc_count: 1, shard_min_doc_count: 2 };
        assert_eq!((t.thresholds, t.heuristic), (thresholds, SignificanceHeuristic::Jlh));
        let exclude = t.include_exclude.as_ref().and_then(|ie| ie.exclude_values.clone());
        assert_eq!(exclude, Some(vec![b"k0".to_vec()]));
        // "s":{"significant_text":{"field":"body","min_doc_count":1,
        // "filter_duplicate_text":true,"source_fields":["body"],"jlh":{}}}
        let a = agg(include_bytes!("../testdata/node_query_request_aggs_significant_text.bin"));
        let BuilderKind::SignificantText(t) = &a.kind else { panic!("{:?}", a.kind) };
        assert_eq!((t.field.as_str(), t.filter_duplicate_text, t.source_fields.clone()), ("body", true, Some(vec!["body".to_string()])));
        assert_eq!((t.thresholds.min_doc_count, t.background_filter.is_none(), t.heuristic), (1, true, SignificanceHeuristic::Jlh));
    }

    #[test]
    fn a_node_query_request_reads_its_rare_terms_aggregations() {
        use crate::aggregations::BuilderKind;
        let rare = |golden: &[u8]| {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            let a = source.aggregations.unwrap().aggs.remove(0);
            let BuilderKind::RareTerms(t) = a.kind else { panic!("{:?}", a.kind) };
            *t
        };
        // "r":{"rare_terms":{"field":"k","max_doc_count":13,"include":["k0","k1"]}}
        let t = rare(include_bytes!("../testdata/node_query_request_aggs_rare_terms.bin"));
        assert_eq!((t.source.field.as_deref(), t.max_doc_count), (Some("k"), 13));
        let include = t.include_exclude.and_then(|ie| ie.include_values);
        assert_eq!(include, Some(vec![b"k0".to_vec(), b"k1".to_vec()]));
        // "r":{"rare_terms":{"field":"n","max_doc_count":5,"missing":99}}
        let t = rare(include_bytes!("../testdata/node_query_request_aggs_rare_terms_missing.bin"));
        assert_eq!((t.source.field.as_deref(), t.max_doc_count, t.include_exclude), (Some("n"), 5, None));
        assert_eq!(t.source.missing, Generic::Int(99));
    }

    #[test]
    fn a_node_query_request_reads_its_random_sampler_aggregations() {
        use crate::aggregations::BuilderKind;
        // "r":{"random_sampler":{"probability":0.3,"seed":100,"shard_seed":-4},
        // "aggs":{"t":{"terms":{"field":"k"}}}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_random_sampler.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let a = source.aggregations.unwrap().aggs.remove(0);
        assert_eq!(a.subs.aggs.len(), 1);
        let BuilderKind::RandomSampler { probability, seed, shard_seed } = a.kind else { panic!("{:?}", a.kind) };
        assert_eq!((probability, seed, shard_seed), (0.3, 100, Some(-4)));
    }

    #[test]
    fn a_node_query_request_reads_its_time_series_aggregations() {
        use crate::aggregations::BuilderKind;
        // "ts":{"time_series":{"keyed":false},"aggs":{"a":{"avg":{"field":"v"}},
        // "l":{"max":{"field":"@timestamp"}}}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_time_series.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let a = source.aggregations.unwrap().aggs.remove(0);
        assert_eq!(a.subs.aggs.len(), 2);
        let BuilderKind::TimeSeries { keyed, size } = a.kind else { panic!("{:?}", a.kind) };
        assert_eq!((keyed, size), (false, 65536));
    }

    #[test]
    fn a_node_query_request_reads_its_parent_and_children_aggregations() {
        use crate::aggregations::BuilderKind;
        // "p":{"parent":{"type":"a"},"aggs":{"c":{"children":{"type":"a"}}}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_parent.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let mut a = source.aggregations.unwrap().aggs.remove(0);
        let BuilderKind::Join { children: false, source: s, child_type } = &a.kind else { panic!("{:?}", a.kind) };
        assert_eq!((s.field.as_deref(), child_type.as_str()), (None, "a"));
        let c = a.subs.aggs.remove(0);
        assert!(matches!(&c.kind, BuilderKind::Join { children: true, child_type, .. } if child_type == "a"));
    }

    #[test]
    fn a_node_query_request_reads_its_scripted_metric_aggregations() {
        use crate::aggregations::BuilderKind;
        // "m":{"scripted_metric":{"params":{"z":1,"a":[1,2]},
        // "init_script":"state.t = 0","map_script":"state.t += 1",
        // "combine_script":"return state.t","reduce_script":{"source":
        // "return params.a.size() + params.y","params":{"y":5}}}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_scripted_metric.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let a = source.aggregations.unwrap().aggs.remove(0);
        let BuilderKind::ScriptedMetric(m) = a.kind else { panic!("{:?}", a.kind) };
        let code = |s: &Option<crate::update::Script>| s.as_ref().map(|s| s.id_or_code.clone());
        assert_eq!(code(&m.init).as_deref(), Some("state.t = 0"));
        assert_eq!(code(&m.map).as_deref(), Some("state.t += 1"));
        assert_eq!(code(&m.combine).as_deref(), Some("return state.t"));
        assert_eq!(code(&m.reduce).as_deref(), Some("return params.a.size() + params.y"));
        let Some(Generic::Map { entries, .. }) = &m.params else { panic!("{:?}", m.params) };
        assert_eq!(entries.len(), 2);
        let Generic::Map { entries: reduce_params, .. } = &m.reduce.as_ref().unwrap().params else { panic!() };
        assert_eq!(reduce_params, &vec![(Generic::String("y".into()), Generic::Int(5))]);
    }

    #[test]
    fn a_node_query_request_reads_its_variable_width_histogram_aggregations() {
        use crate::aggregations::BuilderKind;
        // "v":{"variable_width_histogram":{"field":"n","buckets":3,
        // "shard_size":4,"initial_buffer":5}}: the last two are not sent
        let golden = include_bytes!("../testdata/node_query_request_aggs_variable_width_histogram.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let a = source.aggregations.unwrap().aggs.remove(0);
        let BuilderKind::VariableWidthHistogram { source, num_buckets } = a.kind else { panic!("{:?}", a.kind) };
        assert_eq!((source.field.as_deref(), num_buckets), (Some("n"), 3));
    }

    #[test]
    fn a_node_query_request_reads_its_auto_date_histogram_aggregations() {
        use crate::aggregations::BuilderKind;
        let auto = |golden: &[u8]| {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap();
            let source = r.search.source.unwrap();
            let mut out = StreamOut::new();
            source.write(&mut out, es());
            let bytes = out.into_bytes();
            assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
            let a = source.aggregations.unwrap().aggs.remove(0);
            let BuilderKind::AutoDateHistogram(h) = a.kind else { panic!("{:?}", a.kind) };
            *h
        };
        // "a":{"auto_date_histogram":{"field":"t","buckets":4,"time_zone":"+05:30"}}
        let h = auto(include_bytes!("../testdata/node_query_request_aggs_auto_date_histogram.bin"));
        assert_eq!((h.source.field.as_deref(), h.source.time_zone.as_deref()), (Some("t"), Some("+05:30")));
        assert_eq!((h.num_buckets, h.minimum_interval), (4, None));
        // "a":{"auto_date_histogram":{"field":"t","buckets":5,"minimum_interval":"hour"}}
        let h = auto(include_bytes!("../testdata/node_query_request_aggs_auto_date_histogram_minimum.bin"));
        assert_eq!((h.source.time_zone, h.num_buckets, h.minimum_interval.as_deref()), (None, 5, Some("hour")));
    }

    #[test]
    fn a_node_query_request_reads_its_matrix_stats_aggregations() {
        use crate::aggregations::BuilderKind;
        // "m":{"matrix_stats":{"fields":["d","n"],"missing":{"n":0},"mode":"max"}}
        let golden = include_bytes!("../testdata/node_query_request_aggs_matrix_stats.bin");
        let r = NodeQueryRequest::read_request(golden, es()).unwrap();
        let source = r.search.source.unwrap();
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let bytes = out.into_bytes();
        assert!(golden.windows(bytes.len()).any(|w| w == bytes.as_slice()));
        let a = source.aggregations.unwrap().aggs.remove(0);
        let BuilderKind::MatrixStats(m) = a.kind else { panic!("{:?}", a.kind) };
        let names = Generic::List(vec![Generic::String("d".into()), Generic::String("n".into())]);
        assert_eq!((&m.fields, m.value_type, m.format.as_deref()), (&names, None, None));
        let missing = Generic::Map { linked: false, entries: vec![(Generic::String("n".into()), Generic::Int(0))] };
        assert_eq!((&m.missing, crate::aggregations::MULTI_VALUE_MODES[m.mode]), (&missing, "max"));
    }

    #[test]
    fn a_suggest_only_node_query_response_holds_each_shards_term_suggestions() {
        // "suggest":{"s1":{"text":"fox","term":{"field":"body","suggest_mode":"popular",...,"shard_size":2}}}
        let session = || "COik_IMxQniazXYVnsvPzA".to_string();
        let shard = |id| {
            Ok(ShardQueryResult {
                context_id: Some(ContextId { id, session_id: session(), searcher_id: None }),
                from: 0,
                size: 0,
                top_docs: None,
                sort: None,
                timed_out: false,
                terminated_early: None,
                service_time_ewma: -1,
                node_queue_size: -1,
                rescore_doc_ids: Vec::new(),
                suggest: Some(vec![crate::search::SuggestionResult {
                    name: "s1".into(),
                    size: 5,
                    entries: vec![crate::search::SuggestionEntry {
                        text: "fox".into(),
                        offset: 0,
                        length: 3,
                        options: Vec::new(),
                        cutoff: 0.0,
                    }],
                    kind: crate::search::SuggestionKind::Term { sort: 0 },
                }]),
                empty_sort_formats: true,
                aggs: None,
                reduced: true,
            })
        };
        let stats = TopDocsStats {
            track_total_hits_up_to: 10_000,
            max_score: f32::NEG_INFINITY,
            total_hits: 0,
            lower_bound: false,
            fetch_hits: 0,
            timed_out: false,
            terminated_early: None,
        };
        // no merged top documents: the shards' results hold none
        let mut out = StreamOut::new();
        write_node_query_response(&[shard(7), shard(8)], None, None, &stats, &mut out, es()).unwrap();
        let bytes = out.into_bytes();
        let golden = include_bytes!("../testdata/node_query_response_term_suggest.bin");
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(&bytes), hex(golden));
    }

    #[test]
    fn a_fetch_request_reads_the_documents_each_rescorer_rescored() {
        // "rescore":{"window_size":3,"query":{"rescore_query":{"match":{"title":"fox"}}}}; the
        // coordinating node's attribute names in the capture renamed (same lengths)
        let r = FetchRequest::read_request(include_bytes!("../testdata/fetch_request_rescore_doc_ids.bin"), es()).unwrap();
        assert_eq!((r.doc_ids, r.rescore_doc_ids), (vec![0, 1, 2, 3], vec![(0, vec![0, 1, 2])]));
    }

    #[test]
    fn a_can_match_request_reads_its_shards_and_sort() {
        let r = CanMatchNodeRequest::read_request(include_bytes!("../testdata/can_match_request.bin"), es()).unwrap();
        assert_eq!(r.shards.iter().map(|s| (s.shard_id.shard, s.shard_index, s.wait_for_checkpoint)).collect::<Vec<_>>(), [(0, 0, -2), (1, 1, -2)]);
        assert!(r.shards.iter().all(|s| s.indices == ["zz-s"] && s.boost == 1.0 && s.reader_id.is_none() && s.alias_filter.filter.is_none()));
        assert_eq!((r.total_shards, r.search_type, r.allow_partial_search_results), (2, 1, true));
        let source = r.source.unwrap();
        assert_eq!(
            source.sorts,
            [SortBuilder::Field {
                field: "n".into(),
                missing: Generic::Null,
                order: Some(SortOrder::Desc),
                mode: None,
                unmapped_type: None,
                numeric_type: None,
                format: None
            }]
        );
        // the sort writes back as it was read
        let mut out = StreamOut::new();
        source.write(&mut out, es());
        let again = SearchSource::read(&mut StreamIn::new(&out.into_bytes()), es()).unwrap();
        assert_eq!(again, source);
    }

    #[test]
    fn a_can_match_response_carries_each_shards_bounds() {
        let shard = |min, max| Ok(CanMatchShardResponse { can_match: true, min_and_max: Some((SortFieldValue::Long(min), SortFieldValue::Long(max))) });
        let mut out = StreamOut::new();
        write_can_match_response(&[shard(3, 3), shard(1, 2)], &mut out);
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/can_match_response.bin").to_vec());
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
            sort_formatted: Vec::new(),
            sort_raw: Vec::new(),
            highlight_fields: Vec::new(),
            explanation: None,
        }
    }

    #[test]
    fn a_fetch_result_puts_its_hits_in_the_last_chunk() {
        let hits = vec![(0, hit("1", r#"{"f":"a b","n":1}"#)), (1, hit("2", r#"{"f":"b c","n":2}"#))];
        let mut out = StreamOut::new();
        write_fetch_result(&context(2).unwrap(), hits, true, &mut out, es());
        assert_eq!(out.into_bytes(), include_bytes!("../testdata/fetch_response.bin").to_vec());
    }

    /// An Elasticsearch data node's chunked fetch result: its hits by their
    /// place in the request, each given its doc id by its place in the
    /// chunk, and the result written again from them
    fn fetch_rebuilt(golden: &[u8]) -> (Vec<SearchHit>, Vec<u8>) {
        let mut input = StreamIn::new(golden);
        let context_id = ContextId::read(&mut input).unwrap();
        assert!(SearchHits::read(&mut input, es()).unwrap().hits.is_empty());
        // no profile, the last chunk from the first hit
        assert!(!input.read_bool().unwrap());
        assert_eq!(input.read_long().unwrap(), 0);
        let count = input.read_int().unwrap();
        let chunk = input.read_byte_array().unwrap();
        let mut chunk_in = StreamIn::new(&chunk);
        let mut hits = Vec::new();
        for doc in 0..count {
            let place = chunk_in.read_vint().unwrap();
            hits.push((place, doc, SearchHit::read(&mut chunk_in, es()).unwrap()));
        }
        assert!(hits.windows(2).any(|w| w[0].0 > w[1].0), "the places come out of order");
        // the request names the documents in score order
        hits.sort_by_key(|h| h.0);
        let read = hits.iter().map(|h| h.2.clone()).collect();
        let mut out = StreamOut::new();
        write_fetch_result(&context_id, hits.into_iter().map(|(_, doc, hit)| (doc, hit)).collect(), true, &mut out, es());
        (read, out.into_bytes())
    }

    #[test]
    fn a_fetch_result_sends_its_hits_in_doc_id_order_each_after_its_place() {
        // an Elasticsearch 9.6.0 data node's fetch of three highlighted hits
        let golden = include_bytes!("../testdata/fetch_response_highlight.bin");
        let (hits, rebuilt) = fetch_rebuilt(golden);
        assert!(hits.iter().all(|h| !h.highlight_fields.is_empty()));
        assert_eq!(rebuilt, golden.to_vec());
    }

    #[test]
    fn a_fetch_result_sends_each_hits_explanation() {
        // an Elasticsearch 9.6.0 data node's fetch of four hits of an
        // explained function_score query
        let golden = include_bytes!("../testdata/fetch_response_explain.bin");
        let (hits, rebuilt) = fetch_rebuilt(golden);
        for h in &hits {
            let e = h.explanation.as_ref().expect("an explanation");
            assert!(e.matched && e.description.starts_with("function score"), "{e:?}");
            assert!(matches!(e.value, crate::search::ExplanationValue::Float(_)));
        }
        assert_eq!(rebuilt, golden.to_vec());
    }

    #[test]
    fn a_free_context_request_reads_its_context() {
        let id = read_free_context_request(include_bytes!("../testdata/free_context_request.bin"), es(), false).unwrap();
        assert_eq!(Some(id), context(1));
    }

    /// a captured frame's message: after 'ES', the length, request id,
    /// status, version and the variable header
    fn frame_message(frame: &[u8]) -> &[u8] {
        let header = i32::from_be_bytes(frame[19..23].try_into().unwrap()) as usize;
        &frame[23 + header..]
    }

    // golden frames captured from a 9.6.0 coordinator searching a remote
    // cluster of one data node without minimized round trips: one shard
    // there (of two in the search), sorted by n desc, from 1, size 2; and a
    // search of that shard alone that matches nothing
    fn remote_session() -> String {
        "SgjeFDONRxyKtujFFz-C_Q".to_string()
    }

    #[test]
    fn a_query_phase_of_one_shard_reads_its_shard_search_request() {
        let body = frame_message(include_bytes!("../testdata/query_phase_request.bin"));
        let proxy = crate::action_proxy::ProxyRequest::read_request(body).unwrap();
        let r = ShardSearchRequest::read_request(proxy.wrapped, es()).unwrap();
        assert_eq!((r.shard_id.index.as_str(), r.shard_id.shard, r.shard_request_index, r.number_of_shards), ("zz-s1", 0, 1, 2));
        assert_eq!((r.search_type, r.cluster_alias.as_deref(), r.index_boost), (crate::search::QUERY_THEN_FETCH, Some("es"), 1.0));
        assert!(r.enable_shard_results_skip_request && r.allow_partial_search_results);
        assert!(!r.can_return_null_response_if_match_no_docs);
        assert_eq!((r.reader_id.clone(), r.keep_alive, r.wait_for_checkpoint), (None, None, -2));
        assert_eq!(r.original_indices.indices, vec!["zz-s1".to_string()]);
        let source = r.source.unwrap();
        assert_eq!((source.from, source.size), (1, 2));
    }

    #[test]
    fn a_query_phase_of_one_shard_answers_its_own_top_documents() {
        let doc = |doc, n| ScoreDoc { doc, score: f32::NAN, shard_index: -1, fields: vec![SortFieldValue::Long(n)] };
        let result = ShardQueryResult {
            context_id: Some(ContextId { id: 14274, session_id: remote_session(), searcher_id: None }),
            from: 1,
            size: 2,
            top_docs: Some(ShardTopDocs {
                total_hits: 5,
                lower_bound: false,
                max_score: f32::NAN,
                score_docs: vec![doc(4, 5), doc(3, 4), doc(2, 3)],
                collapse: None,
            }),
            sort: Some((
                vec![DocValueFormat::Raw],
                vec![MergeSortField { field: Some("n".into()), ty: LuceneSortType::Long, missing: SortMissing::Null, reverse: true }],
            )),
            timed_out: false,
            terminated_early: None,
            service_time_ewma: 419785,
            node_queue_size: 0,
            rescore_doc_ids: Vec::new(),
            suggest: None,
            empty_sort_formats: false,
            aggs: None,
            reduced: false,
        };
        let mut out = StreamOut::new();
        write_query_result(&result, &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), frame_message(include_bytes!("../testdata/query_phase_response.bin")));
    }

    #[test]
    fn a_search_of_one_shard_fetches_with_the_query_totals() {
        let context_id = ContextId { id: 14269, session_id: remote_session(), searcher_id: None };
        let result = ShardQueryResult {
            context_id: Some(context_id.clone()),
            from: 0,
            size: 10,
            top_docs: Some(ShardTopDocs::empty(0, false, f32::NAN)),
            sort: None,
            timed_out: false,
            terminated_early: None,
            service_time_ewma: 437168,
            node_queue_size: 0,
            rescore_doc_ids: Vec::new(),
            suggest: None,
            empty_sort_formats: false,
            aggs: None,
            reduced: false,
        };
        let mut out = StreamOut::new();
        write_query_fetch_result(&result, &context_id, Vec::new(), &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), frame_message(include_bytes!("../testdata/query_fetch_response_empty.bin")));
    }

    #[test]
    fn scroll_rounds_read_back_as_written() {
        let r = ScrollQueryRequest {
            parent_task: Some(("n1".into(), 7)),
            context_id: context(12).unwrap(),
            scroll: Some(TimeValue { duration: 1, unit: 5 }),
        };
        let body = r.write_request();
        // the parent task (its node and id), the context, the keep alive
        assert_eq!(&body[..3], &[2, b'n', b'1']);
        assert_eq!(ScrollQueryRequest::read_request(&body, QUERY_SCROLL_ACTION_NAME).unwrap(), r);
        let none = ScrollQueryRequest { scroll: None, ..r };
        assert_eq!(ScrollQueryRequest::read_request(&none.write_request(), QUERY_FETCH_SCROLL_ACTION_NAME).unwrap(), none);
        for last in [
            None,
            Some(LastEmittedDoc::Score { doc: 4, score: 1.5 }),
            Some(LastEmittedDoc::Field { doc: 9, score: f32::NAN, fields: vec![SortFieldValue::Long(3), SortFieldValue::String("x".into())] }),
        ] {
            let f = ScrollFetchRequest { parent_task: None, context_id: context(3).unwrap(), doc_ids: vec![1, 5, 9], last_emitted: last.clone() };
            let read = ScrollFetchRequest::read_request(&f.write_request()).unwrap();
            assert_eq!((read.context_id, read.doc_ids), (f.context_id.clone(), f.doc_ids.clone()));
            match (read.last_emitted, last) {
                (Some(LastEmittedDoc::Field { doc, score, fields }), Some(LastEmittedDoc::Field { doc: d, fields: v, .. })) => {
                    assert!(score.is_nan());
                    assert_eq!((doc, fields), (d, v));
                }
                (a, b) => assert_eq!(a, b),
            }
        }
    }

    #[test]
    fn a_shard_reader_opening_reads_back_as_written() {
        let options = IndicesOptions {
            ignore_unavailable: false,
            allow_no_indices: true,
            match_open: true,
            match_closed: false,
            include_hidden: false,
            allow_alias_to_multiple_indices: true,
            allow_closed_indices: true,
            allow_selectors: true,
            include_failure_indices: false,
            ignore_throttled: false,
            ignore_aliases: false,
            resolve_views: false,
            resolve_datasets: false,
            resolve_cross_project: false,
        };
        let r = OpenReaderRequest {
            parent_task: Some(("n1".into(), 9)),
            shard_id: ShardId { index: "zz".into(), index_uuid: "u1".into(), shard: 1 },
            original_indices: OriginalIndices { indices: vec!["zz*".into()], options },
            keep_alive: TimeValue { duration: 1, unit: 5 },
            split_shard_count_summary: Some(0),
        };
        let version = TransportVersion::current();
        let body = r.write_request(version);
        assert_eq!(&body[..3], &[2, b'n', b'1']);
        assert_eq!(OpenReaderRequest::read_request(&body, version).unwrap(), r);
        // the response: the context opened, and nothing after it
        let id = context(4).unwrap();
        let mut response = write_open_reader_response(&id);
        assert_eq!(read_open_reader_response(&response).unwrap(), id);
        response.push(0);
        assert!(read_open_reader_response(&response).is_err());
    }

    #[test]
    fn a_scroll_rounds_result_names_its_shard_first() {
        let target = ShardTarget {
            node_id: Some("n1".into()),
            index: "zz".into(),
            index_uuid: "u1".into(),
            shard: 1,
            cluster_alias: None,
        };
        let r = result(4, 10, Some((3, false, 1.5)), 0).unwrap();
        let mut out = StreamOut::new();
        write_scroll_query_result(&target, &r, &mut out, es()).unwrap();
        let (read_target, read) = crate::search_coordination::read_scroll_query_result(&out.into_bytes(), es()).unwrap();
        assert_eq!(read_target, target);
        let read = read.unwrap();
        assert_eq!((read.context_id, read.size), (r.context_id, r.size));
    }

    #[test]
    fn a_fetch_reads_the_flag_of_its_last_emitted_document() {
        // ShardFetchRequest: 1 a FieldDoc (its values, then the document and
        // score), 2 a ScoreDoc
        let mut out = StreamOut::new();
        LastEmittedDoc::write_optional(Some(&LastEmittedDoc::Field { doc: 2, score: 0.5, fields: vec![SortFieldValue::Int(7)] }), &mut out);
        assert_eq!(out.into_bytes(), vec![1, 1, 2, 0, 0, 0, 7, 2, 0x3f, 0, 0, 0]);
        let mut out = StreamOut::new();
        LastEmittedDoc::write_optional(Some(&LastEmittedDoc::Score { doc: 2, score: 0.5 }), &mut out);
        assert_eq!(out.into_bytes(), vec![2, 2, 0x3f, 0, 0, 0]);
    }
}
