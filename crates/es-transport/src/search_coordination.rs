// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchQueryThenFetchAsyncAction.java (NodeQueryRequest.writeTo,
//     ShardToQuery.writeTo, NodeQueryResponse(StreamInput))
//   action/search/QueryPhaseResultConsumer.java (MergeResult.readFrom)
//   action/search/SearchPhaseController.java (TopDocsStats.readFrom)
//   action/search/SearchTransportService.java (sendFreeContext:
//     ScrollFreeContextRequest.writeTo, SearchFreeContextResponse.readFrom)
//   action/OriginalIndices.java (writeOriginalIndices)
//   search/internal/ShardSearchRequest.java (writeTo, innerWriteTo)
//   search/query/ScrollQuerySearchResult.java, search/fetch/ScrollQueryFetchSearchResult.java
//     (StreamInput: a scroll round's shard and result)
//   search/query/QuerySearchResult.java (QuerySearchResult(StreamInput),
//     readFromWithId)
//   search/fetch/ShardFetchRequest.java, search/fetch/ShardFetchSearchRequest.java (writeTo)
//   search/fetch/FetchSearchResult.java (FetchSearchResult(StreamInput))
//   search/SearchPhaseResult.java (readDirectoryMetrics, readShardSearchRequest)
//   index/store/DirectoryMetrics.java, index/store/StoreMetrics.java (their
//     stream forms)
//   common/lucene/Lucene.java (readTopDocs, readTopDocsIncludingShardIndex,
//     readFieldDoc, readSortField, readMissingValue, readTotalHits)
//   search/DocValueFormat.java (the named writeables: raw, bool, ip,
//     date_time, tsid, decimal)
//   cluster/routing/SplitShardCountSummary.java (writeTo)
//
// The coordinating side of the search phases: what this node sends a node
// holding copies it searches (the batched query of the node's shards, the
// fetch of the documents picked from a shard's context, the release of a
// context) and how it reads the answers. A shard result's aggregations are
// read (aggregations.rs read_delayable_aggregations, the result types it
// reads), and its term suggestions; one holding another suggester's
// suggestions, a profile, its shard request or a rank result, and a merge
// result holding aggregations, fail as not supported:
// this node's coordinator does not send searches that ask for them (it
// queries the shards of a search with aggregations one by one).

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};

use crate::exception::{read_full_exception, FullException};
use crate::search::{write_parent_task, ParentTask, SearchHit, SearchHits, ShardTarget, WireError};
use crate::search_phases::{
    read_optional_context, ContextId, DocValueFormat, FetchRequest, LuceneSortType, MergeSortField, NodeQueryRequest,
    OriginalIndices, ScoreDoc, ShardQueryResult, ShardSearchRequest, ShardToQuery, ShardTopDocs, SortFieldValue, SortMissing,
    TopDocs, TopDocsStats, FETCH_ID_ACTION_NAME, NODE_QUERY_ACTION_NAME,
};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

fn not_supported<T>(what: &str) -> Result<T> {
    Err(WireError::NotSupported(what.to_string()))
}

fn version(name: &str) -> TransportVersion {
    TransportVersion::from_name(name)
}

fn write_strings(v: &[String], out: &mut StreamOut) {
    out.write_vint(v.len() as i32);
    v.iter().for_each(|s| out.write_string(s));
}

fn write_optional_context(id: Option<&ContextId>, out: &mut StreamOut) {
    out.write_bool(id.is_some());
    if let Some(id) = id {
        id.write(out);
    }
}

/// SplitShardCountSummary.writeTo, when the peer knows in-place
/// resharding: the summary a search computes for the shard (the index's
/// shard count while it is not resharding)
fn write_split(summary: Option<i32>, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    if version.supports(self::version("shard_search_request_reshard_shard_count_summary")) {
        match summary {
            Some(s) => out.write_vint(s),
            None => return not_supported("a shard request without a split shard count summary"),
        }
    }
    Ok(())
}

impl OriginalIndices {
    /// OriginalIndices.writeOriginalIndices
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_strings(&self.indices, out);
        self.options.write(out, version);
    }
}

impl ShardToQuery {
    fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        out.write_float(self.boost);
        write_strings(&self.original_indices, out);
        out.write_vint(self.shard_index);
        self.shard_id.write(out);
        write_optional_context(self.context_id.as_ref(), out);
        write_split(self.split_shard_count_summary, out, version)
    }
}

impl NodeQueryRequest {
    /// NodeQueryRequest.writeTo: the body of a search[query][n] request
    pub fn write_request(&self, version: TransportVersion) -> Result<Vec<u8>> {
        let mut out = StreamOut::new();
        write_parent_task(&self.parent_task, &mut out);
        out.write_vint(self.shards.len() as i32);
        for s in &self.shards {
            s.write(&mut out, version)?;
        }
        self.search.write(&mut out, version);
        out.write_vint(self.alias_filters.len() as i32);
        for (uuid, filter) in &self.alias_filters {
            out.write_string(uuid);
            filter.write(&mut out);
        }
        out.write_vint(self.total_shards);
        out.write_long(self.absolute_start_millis);
        out.write_optional_string(self.local_cluster_alias.as_deref());
        if version.supports(self::version("shard_results_skip_shard_search_request")) {
            out.write_bool(self.skip_shard_request);
        }
        Ok(out.into_bytes())
    }
}

impl ShardSearchRequest {
    /// ShardSearchRequest.writeTo (a request of the query phase, not a
    /// scroll's, without bottom sort values or slice routing, and without
    /// the coordinating node a chunked fetch streams to)
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        write_parent_task(&self.parent_task, out);
        self.shard_id.write(out);
        out.write_byte(self.search_type);
        out.write_vint(self.shard_request_index);
        out.write_vint(self.number_of_shards);
        out.write_bool(self.scroll.is_some());
        if let Some(t) = &self.scroll {
            t.write(out);
        }
        out.write_bool(self.source.is_some());
        if let Some(source) = &self.source {
            source.write(out, version);
        }
        self.alias_filter.write(out);
        out.write_float(self.index_boost);
        out.write_vlong(self.now_in_millis);
        out.write_optional_bool(self.request_cache);
        out.write_optional_string(self.cluster_alias.as_deref());
        out.write_bool(self.allow_partial_search_results);
        out.write_bool(self.can_return_null_response_if_match_no_docs);
        if version.supports(self::version("shard_results_skip_shard_search_request")) {
            out.write_bool(self.enable_shard_results_skip_request);
        }
        // bottomSortValues
        out.write_bool(false);
        write_optional_context(self.reader_id.as_ref(), out);
        match &self.keep_alive {
            Some(k) => {
                out.write_bool(true);
                k.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.channel_version);
        out.write_long(self.wait_for_checkpoint);
        self.wait_for_checkpoints_timeout.write(out);
        out.write_bool(self.force_synthetic_source);
        if version.supports(self::version("search_slice_routing_state")) {
            out.write_optional_string(self.slice_routing.as_deref());
        }
        write_split(self.split_shard_count_summary, out, version)?;
        self.original_indices.write(out, version);
        if version.supports(self::version("chunked_fetch_phase")) {
            out.write_bool(false);
        }
        Ok(())
    }
}

impl FetchRequest {
    /// ShardFetchSearchRequest.writeTo: the body of a search[phase/fetch/id]
    /// request (no last emitted document, no rank documents, and no
    /// coordinating node: the hits come back in the response, not in chunks)
    pub fn write_request(&self, parent_task: &ParentTask, version: TransportVersion) -> Result<Vec<u8>> {
        if self.chunked {
            return not_supported("a chunked fetch");
        }
        let mut out = StreamOut::new();
        write_parent_task(parent_task, &mut out);
        self.context_id.write(&mut out);
        out.write_vint(self.doc_ids.len() as i32);
        self.doc_ids.iter().for_each(|d| out.write_vint(*d));
        crate::search_phases::LastEmittedDoc::write_optional(self.last_emitted.as_ref(), &mut out);
        self.original_indices.write(&mut out, version);
        out.write_bool(self.shard_request.is_some());
        if let Some(r) = &self.shard_request {
            r.write(&mut out, version)?;
        }
        out.write_vint(self.rescore_doc_ids.len() as i32);
        for (rescorer, docs) in &self.rescore_doc_ids {
            out.write_vint(*rescorer);
            out.write_vint(docs.len() as i32);
            docs.iter().for_each(|d| out.write_vint(*d));
        }
        // aggregatedDfs
        out.write_bool(self.dfs.is_some());
        if let Some(dfs) = &self.dfs {
            dfs.write(&mut out);
        }
        // rankDocs
        out.write_bool(false);
        if version.supports(self::version("chunked_fetch_phase")) {
            out.write_bool(false);
            out.write_long(self.coordinating_task);
        }
        Ok(out.into_bytes())
    }
}

/// ScrollFreeContextRequest.writeTo: the body of a
/// search[free_context/scroll] request
pub fn write_free_context_request(parent_task: &ParentTask, id: &ContextId) -> Vec<u8> {
    let mut out = StreamOut::new();
    write_parent_task(parent_task, &mut out);
    id.write(&mut out);
    out.into_bytes()
}

/// SearchFreeContextResponse.readFrom: whether the context was released
pub fn read_free_context_response(body: &[u8]) -> Result<bool> {
    let mut input = StreamIn::new(body);
    Ok(input.read_bool()?)
}

/// Lucene.readTotalHits: the value and whether it is a lower bound
fn read_total_hits(input: &mut StreamIn<'_>) -> Result<(i64, bool)> {
    let value = input.read_vlong()?;
    Ok((value, input.read_enum(2)? == 1))
}

impl LuceneSortType {
    /// SortField.Type by its ordinal (those a merged sort field has)
    fn of(ordinal: i32) -> Result<LuceneSortType> {
        Ok(match ordinal {
            0 => LuceneSortType::Score,
            1 => LuceneSortType::Doc,
            2 => LuceneSortType::String,
            3 => LuceneSortType::Int,
            4 => LuceneSortType::Float,
            5 => LuceneSortType::Long,
            6 => LuceneSortType::Double,
            other => return Err(StreamError(format!("a merged sort field of type ordinal [{other}]")).into()),
        })
    }
}

impl MergeSortField {
    /// Lucene.readSortField
    fn read(input: &mut StreamIn<'_>) -> Result<MergeSortField> {
        let field = input.read_optional_string()?;
        let ty = LuceneSortType::of(input.read_vint()?)?;
        let missing = match input.read_byte()? {
            // readGenericValue
            0 => match input.read_generic()? {
                Generic::Null => SortMissing::Null,
                v => SortMissing::Value(v),
            },
            1 => SortMissing::StringFirst,
            2 => SortMissing::StringLast,
            id => return Err(StreamError(format!("Unknown missing value id: {id}")).into()),
        };
        Ok(MergeSortField { field, ty, missing, reverse: input.read_bool()? })
    }
}

pub(crate) fn read_sort_fields(input: &mut StreamIn<'_>) -> Result<Vec<MergeSortField>> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| MergeSortField::read(input)).collect()
}

/// Lucene.readFieldDoc: the sort values, the document and its score
fn read_field_doc(input: &mut StreamIn<'_>) -> Result<ScoreDoc> {
    let n = input.read_vint()?;
    let fields = (0..n.max(0)).map(|_| SortFieldValue::read(input)).collect::<Result<Vec<_>>>()?;
    Ok(ScoreDoc { doc: input.read_vint()?, score: input.read_float()?, shard_index: -1, fields })
}

impl DocValueFormat {
    /// DocValueFormat's named writeables
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<DocValueFormat> {
        let name = input.read_string()?;
        Ok(match name.as_str() {
            "raw" => DocValueFormat::Raw,
            "bool" => DocValueFormat::Bool,
            "ip" => DocValueFormat::Ip,
            "tsid" => DocValueFormat::Tsid,
            "decimal" => DocValueFormat::Decimal(input.read_string()?),
            "date_time" => DocValueFormat::DateTime {
                pattern: input.read_string()?,
                locale: input.read_string()?,
                zone: input.read_string()?,
                nanos: input.read_vint()? == 1,
                format_sort_values: input.read_bool()?,
            },
            other => return not_supported(&format!("the doc value format [{other}]")),
        })
    }
}

/// Lucene.readTopDocs: a shard's score, field or group documents, with the
/// merged sort fields of the last two
fn read_shard_top_docs(input: &mut StreamIn<'_>) -> Result<(ShardTopDocs, Option<Vec<MergeSortField>>)> {
    let ty = input.read_byte()?;
    let (total_hits, lower_bound) = read_total_hits(input)?;
    let max_score = input.read_float()?;
    Ok(match ty {
        0 => {
            let n = input.read_vint()?;
            let mut score_docs = Vec::new();
            for _ in 0..n.max(0) {
                score_docs.push(ScoreDoc { doc: input.read_vint()?, score: input.read_float()?, shard_index: -1, fields: Vec::new() });
            }
            (ShardTopDocs { total_hits, lower_bound, max_score, score_docs, collapse: None }, None)
        }
        1 => {
            let fields = read_sort_fields(input)?;
            let n = input.read_vint()?;
            let score_docs = (0..n.max(0)).map(|_| read_field_doc(input)).collect::<Result<Vec<_>>>()?;
            (ShardTopDocs { total_hits, lower_bound, max_score, score_docs, collapse: None }, Some(fields))
        }
        2 => {
            let field = input.read_string()?;
            let fields = read_sort_fields(input)?;
            let n = input.read_vint()?;
            let (mut score_docs, mut values) = (Vec::new(), Vec::new());
            for _ in 0..n.max(0) {
                score_docs.push(read_field_doc(input)?);
                values.push(SortFieldValue::read(input)?);
            }
            (ShardTopDocs { total_hits, lower_bound, max_score, score_docs, collapse: Some((field, values)) }, Some(fields))
        }
        other => return Err(StreamError(format!("Unknown type {other}")).into()),
    })
}

/// SearchPhaseResult.readDirectoryMetrics: the store's bytes read, the one
/// metric registered
pub(crate) fn read_directory_metrics(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<()> {
    if version.supports(self::version("search_phase_bytes_read")) {
        for _ in 0..input.read_vint()?.max(0) {
            match input.read_string()?.as_str() {
                "store" => {
                    input.read_vlong()?;
                }
                other => return not_supported(&format!("the directory metric [{other}]")),
            }
        }
    }
    Ok(())
}

impl ShardQueryResult {
    /// QuerySearchResult(StreamInput): none for a shard that answered a
    /// null result (its query cannot match there)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<ShardQueryResult>> {
        if input.read_bool()? {
            return Ok(None);
        }
        let batched = version.supports(self::version("batched_query_phase_version"));
        let context_id = if batched { read_optional_context(input)? } else { Some(ContextId::read(input)?) };
        let from = input.read_vint()?;
        let size = input.read_vint()?;
        let formats_plus_one = input.read_vint()?;
        let formats = if formats_plus_one == 0 {
            None
        } else {
            Some((1..formats_plus_one).map(|_| DocValueFormat::read(input)).collect::<Result<Vec<_>>>()?)
        };
        let (top_docs, fields) = if !batched || input.read_bool()? {
            let (t, f) = read_shard_top_docs(input)?;
            (Some(t), f)
        } else {
            (None, None)
        };
        // the aggregations (a DelayableWriteable), unless the node's
        // reduction consumed them
        let aggs = if input.read_bool()? { Some(crate::aggregations::read_delayable_aggregations(input, version)?) } else { None };
        let suggest = if input.read_bool()? { Some(crate::search::SuggestionResult::read_all(input)?) } else { None };
        let timed_out = input.read_bool()?;
        let terminated_early = input.read_optional_bool()?;
        if input.read_bool()? {
            return not_supported("the profile of a shard's query result");
        }
        let service_time_ewma = input.read_zlong()?;
        let node_queue_size = input.read_int()?;
        if input.read_bool()? {
            return not_supported("the shard request of a shard's query result");
        }
        let n = input.read_vint()?;
        let mut rescore_doc_ids = Vec::new();
        for _ in 0..n.max(0) {
            let rescorer = input.read_vint()?;
            let m = input.read_vint()?;
            let docs = (0..m.max(0)).map(|_| input.read_vint()).collect::<std::result::Result<Vec<_>, _>>()?;
            rescore_doc_ids.push((rescorer, docs));
        }
        if input.read_bool()? {
            return not_supported("the rank result of a shard's query result");
        }
        let reduced = batched && input.read_bool()?;
        if version.supports(self::version("timestamp_range_telemetry")) {
            // the time range filter's start, which the coordinator's
            // search telemetry reads (not kept here)
            input.read_optional_long()?;
        }
        read_directory_metrics(input, version)?;
        let empty_sort_formats = formats.as_ref().is_some_and(|f| f.is_empty()) && fields.is_none();
        let sort = match (formats, fields) {
            (Some(formats), fields) if !empty_sort_formats => Some((formats, fields.unwrap_or_default())),
            _ => None,
        };
        Ok(Some(ShardQueryResult {
            context_id,
            from,
            size,
            top_docs,
            sort,
            timed_out,
            terminated_early,
            service_time_ewma,
            node_queue_size,
            rescore_doc_ids,
            suggest,
            empty_sort_formats,
            aggs,
            reduced,
        }))
    }
}

/// Lucene.readTopDocsIncludingShardIndex: none, score, field or group
/// documents, each with its shard index
fn read_top_docs_including_shard_index(input: &mut StreamIn<'_>) -> Result<Option<TopDocs>> {
    let ty = input.read_byte()?;
    if ty == 0xff {
        return Ok(None);
    }
    let (total_hits, lower_bound) = read_total_hits(input)?;
    let collapse_field = if ty == 2 { Some(input.read_string()?) } else { None };
    let sort_fields = match ty {
        0 => None,
        1 | 2 => Some(read_sort_fields(input)?),
        other => return Err(StreamError(format!("Unknown type {other}")).into()),
    };
    let n = input.read_vint()?;
    let (mut score_docs, mut values) = (Vec::new(), Vec::new());
    for _ in 0..n.max(0) {
        let mut doc = if ty == 0 {
            ScoreDoc { doc: input.read_vint()?, score: input.read_float()?, shard_index: -1, fields: Vec::new() }
        } else {
            read_field_doc(input)?
        };
        if ty == 2 {
            values.push(SortFieldValue::read(input)?);
        }
        doc.shard_index = input.read_vint()?;
        score_docs.push(doc);
    }
    Ok(Some(TopDocs { total_hits, lower_bound, sort_fields, score_docs, collapse: collapse_field.map(|f| (f, values)) }))
}

impl TopDocsStats {
    /// TopDocsStats.readFrom (the maximum score is written twice; the
    /// second is kept)
    fn read(input: &mut StreamIn<'_>) -> Result<TopDocsStats> {
        let track_total_hits_up_to = input.read_vint()?;
        input.read_float()?;
        let (total_hits, lower_bound) = read_total_hits(input)?;
        let fetch_hits = input.read_vlong()?;
        let max_score = input.read_float()?;
        Ok(TopDocsStats {
            track_total_hits_up_to,
            max_score,
            total_hits,
            lower_bound,
            fetch_hits,
            timed_out: input.read_bool()?,
            terminated_early: input.read_optional_bool()?,
        })
    }
}

/// A node's answer to a search[query][n] request: each shard's result
/// (none: a null result) or failure, in the request's order, then either
/// the failure of the node's reduction of them, or the reduced top
/// documents and the hit statistics
#[derive(Debug, Clone)]
pub struct NodeQueryResponse {
    pub results: Vec<std::result::Result<Option<ShardQueryResult>, FullException>>,
    pub reduction: std::result::Result<(Option<TopDocs>, TopDocsStats), FullException>,
}

/// NodeQueryResponse(StreamInput)
pub fn read_node_query_response(body: &[u8], version: TransportVersion) -> Result<NodeQueryResponse> {
    let mut input = StreamIn::new(body);
    let n = input.read_vint()?;
    let mut results = Vec::new();
    for _ in 0..n.max(0) {
        if input.read_bool()? {
            results.push(Ok(ShardQueryResult::read(&mut input, version)?));
        } else {
            results.push(Err(read_exception(&mut input)?));
        }
    }
    if version.supports(self::version("batched_response_might_include_reduction_failure")) && input.read_bool()? {
        let failure = read_exception(&mut input)?;
        return Ok(NodeQueryResponse { results, reduction: Err(failure) });
    }
    let top_docs = read_top_docs_including_shard_index(&mut input)?;
    if input.read_bool()? {
        return not_supported("the reduced aggregations of a node's query results");
    }
    // the estimated size of the reduced aggregations
    input.read_vlong()?;
    let stats = TopDocsStats::read(&mut input)?;
    expect_response_end(&input, NODE_QUERY_ACTION_NAME)?;
    Ok(NodeQueryResponse { results, reduction: Ok((top_docs, stats)) })
}

/// InboundHandler's check that a response was read whole
fn expect_response_end(input: &StreamIn<'_>, action: &str) -> Result<()> {
    if input.remaining() != 0 {
        return Err(StreamError(format!("Message not fully read (response) for action [{action}], available [{}]", input.remaining())).into());
    }
    Ok(())
}

/// StreamInput.readException, of an exception that is there
fn read_exception(input: &mut StreamIn<'_>) -> Result<FullException> {
    read_full_exception(input)?.ok_or_else(|| StreamError("a missing exception".to_string()).into())
}

/// QuerySearchResult(StreamInput) as a search[phase/query] response: none
/// for a shard that answered a null result
pub fn read_query_result(body: &[u8], version: TransportVersion) -> Result<Option<ShardQueryResult>> {
    let mut input = StreamIn::new(body);
    let r = ShardQueryResult::read(&mut input, version)?;
    expect_response_end(&input, crate::search_phases::QUERY_ACTION_NAME)?;
    Ok(r)
}

/// QueryFetchSearchResult(StreamInput): the search[phase/query] response a
/// search of one shard gets, its query result then its fetched hits
pub fn read_query_fetch_result(body: &[u8], version: TransportVersion) -> Result<(ShardQueryResult, FetchResult)> {
    let mut input = StreamIn::new(body);
    let query = ShardQueryResult::read(&mut input, version)?.ok_or_else(|| WireError::from(StreamError("a null query result with fetched hits".to_string())))?;
    let fetch = read_fetch_result_from(&mut input, version)?;
    expect_response_end(&input, crate::search_phases::QUERY_ACTION_NAME)?;
    Ok((query, fetch))
}

/// ScrollQuerySearchResult(StreamInput): the search[phase/query/scroll]
/// response, the shard then its query result
pub fn read_scroll_query_result(body: &[u8], version: TransportVersion) -> Result<(ShardTarget, Option<ShardQueryResult>)> {
    let mut input = StreamIn::new(body);
    let target = ShardTarget::read(&mut input)?;
    let r = ShardQueryResult::read(&mut input, version)?;
    expect_response_end(&input, crate::search_phases::QUERY_SCROLL_ACTION_NAME)?;
    Ok((target, r))
}

/// ScrollQueryFetchSearchResult(StreamInput): the
/// search[phase/query+fetch/scroll] response, the shard then its query
/// result and fetched hits
pub fn read_scroll_query_fetch_result(body: &[u8], version: TransportVersion) -> Result<(ShardTarget, ShardQueryResult, FetchResult)> {
    let mut input = StreamIn::new(body);
    let target = ShardTarget::read(&mut input)?;
    let query = ShardQueryResult::read(&mut input, version)?.ok_or_else(|| WireError::from(StreamError("a null query result with fetched hits".to_string())))?;
    let fetch = read_fetch_result_from(&mut input, version)?;
    expect_response_end(&input, crate::search_phases::QUERY_FETCH_SCROLL_ACTION_NAME)?;
    Ok((target, query, fetch))
}

/// A FetchSearchResult: the context and the hits fetched, in the order the
/// request named their documents
#[derive(Debug, Clone, PartialEq)]
pub struct FetchResult {
    pub context_id: ContextId,
    pub hits: Vec<SearchHit>,
}

/// FetchSearchResult(StreamInput): the hits of the response's array, or of
/// its last chunk (each after its place in the request when the peer
/// sends them in doc id order)
pub fn read_fetch_result(body: &[u8], version: TransportVersion) -> Result<FetchResult> {
    let mut input = StreamIn::new(body);
    let r = read_fetch_result_from(&mut input, version)?;
    expect_response_end(&input, FETCH_ID_ACTION_NAME)?;
    Ok(r)
}

fn read_fetch_result_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<FetchResult> {
    let context_id = ContextId::read(input)?;
    let SearchHits { mut hits, .. } = SearchHits::read(input, version)?;
    if input.read_bool()? {
        return not_supported("the profile of a fetch result");
    }
    if version.supports(self::version("chunked_fetch_phase")) {
        // lastChunkSequenceStart
        input.read_long()?;
        let count = input.read_int()?;
        if count > 0 {
            let bytes = input.read_byte_array()?;
            let mut chunk = StreamIn::new(&bytes);
            let positions = version.supports(self::version("chunked_fetch_doc_id_order"));
            let mut placed: Vec<(usize, SearchHit)> = Vec::new();
            for i in 0..count as usize {
                let at = if positions { chunk.read_vint()? as usize } else { i };
                placed.push((at, SearchHit::read(&mut chunk, version)?));
            }
            placed.sort_by_key(|(at, _)| *at);
            hits.extend(placed.into_iter().map(|(_, h)| h));
        }
    }
    read_directory_metrics(input, version)?;
    Ok(FetchResult { context_id, hits })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::search_phases::{write_fetch_result, write_node_query_response, write_query_result};

    // the golden bodies of search_phases.rs: what Elasticsearch 9.6.0
    // nodes sent each other, read here and written again
    fn es() -> TransportVersion {
        TransportVersion::from_id(9610006)
    }

    /// a frame's message: past the header, the request id, status, version
    /// and the variable header
    fn frame_message(frame: &[u8]) -> &[u8] {
        let header = i32::from_be_bytes(frame[19..23].try_into().unwrap()) as usize;
        &frame[23 + header..]
    }

    #[test]
    fn merged_sort_fields_keep_their_missing_values() {
        use crate::search_phases::{write_sort_fields, LuceneSortType, SortMissing};
        let fields = vec![
            // a single point's geo distance sort: Double.POSITIVE_INFINITY
            MergeSortField {
                field: Some("p".into()),
                ty: LuceneSortType::Double,
                missing: SortMissing::Value(Generic::Double(f64::INFINITY)),
                reverse: false,
            },
            MergeSortField { field: Some("k".into()), ty: LuceneSortType::String, missing: SortMissing::StringFirst, reverse: true },
            MergeSortField { field: None, ty: LuceneSortType::Score, missing: SortMissing::Null, reverse: true },
        ];
        let mut out = StreamOut::new();
        write_sort_fields(&fields, &mut out);
        let bytes = out.into_bytes();
        // the generic value: type 0, then a Double (type 4) of +Infinity
        assert_eq!(&bytes[5..15], &[0, 4, 0x7f, 0xf0, 0, 0, 0, 0, 0, 0]);
        let mut input = StreamIn::new(&bytes);
        assert_eq!(read_sort_fields(&mut input).unwrap(), fields);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn node_query_requests_are_written_as_they_were_read() {
        let goldens: &[(&str, &[u8])] = &[
            ("plain", include_bytes!("../testdata/node_query_request.bin")),
            ("aggs", include_bytes!("../testdata/node_query_request_aggs.bin")),
            ("adjacency", include_bytes!("../testdata/node_query_request_aggs_adjacency.bin")),
            ("auto_date_histogram", include_bytes!("../testdata/node_query_request_aggs_auto_date_histogram.bin")),
            ("auto_date_histogram_minimum", include_bytes!("../testdata/node_query_request_aggs_auto_date_histogram_minimum.bin")),
            ("composite_after", include_bytes!("../testdata/node_query_request_aggs_composite_after.bin")),
            ("composite_dates", include_bytes!("../testdata/node_query_request_aggs_composite_dates.bin")),
            ("composite_histogram", include_bytes!("../testdata/node_query_request_aggs_composite_histogram.bin")),
            ("diversified", include_bytes!("../testdata/node_query_request_aggs_diversified.bin")),
            ("geo", include_bytes!("../testdata/node_query_request_aggs_geo.bin")),
            ("geo_distance", include_bytes!("../testdata/node_query_request_aggs_geo_distance.bin")),
            ("geotile", include_bytes!("../testdata/node_query_request_aggs_geotile.bin")),
            ("ip_prefix", include_bytes!("../testdata/node_query_request_aggs_ip_prefix.bin")),
            ("ip_range", include_bytes!("../testdata/node_query_request_aggs_ip_range.bin")),
            ("matrix_stats", include_bytes!("../testdata/node_query_request_aggs_matrix_stats.bin")),
            ("nested", include_bytes!("../testdata/node_query_request_aggs_nested.bin")),
            ("parent", include_bytes!("../testdata/node_query_request_aggs_parent.bin")),
            ("random_sampler", include_bytes!("../testdata/node_query_request_aggs_random_sampler.bin")),
            ("rare_terms", include_bytes!("../testdata/node_query_request_aggs_rare_terms.bin")),
            ("rare_terms_missing", include_bytes!("../testdata/node_query_request_aggs_rare_terms_missing.bin")),
            ("scripted_metric", include_bytes!("../testdata/node_query_request_aggs_scripted_metric.bin")),
            ("significant", include_bytes!("../testdata/node_query_request_aggs_significant.bin")),
            ("significant_include", include_bytes!("../testdata/node_query_request_aggs_significant_include.bin")),
            ("significant_text", include_bytes!("../testdata/node_query_request_aggs_significant_text.bin")),
            ("time_series", include_bytes!("../testdata/node_query_request_aggs_time_series.bin")),
            ("variable_width_histogram", include_bytes!("../testdata/node_query_request_aggs_variable_width_histogram.bin")),
            ("weighted_avg", include_bytes!("../testdata/node_query_request_aggs_weighted_avg.bin")),
            ("inner_collapse", include_bytes!("../testdata/node_query_request_collapse_inner_collapse.bin")),
            ("inner_hits", include_bytes!("../testdata/node_query_request_collapse_inner_hits.bin")),
            ("two_inner_hits", include_bytes!("../testdata/node_query_request_collapse_two_inner_hits.bin")),
            ("highlight_no_match", include_bytes!("../testdata/node_query_request_highlight_no_match.bin")),
            ("highlight_order", include_bytes!("../testdata/node_query_request_highlight_order.bin")),
            ("term_suggest", include_bytes!("../testdata/node_query_request_term_suggest.bin")),
        ];
        for (name, golden) in goldens {
            let r = NodeQueryRequest::read_request(golden, es()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(r.write_request(es()).unwrap(), golden.to_vec(), "{name}");
        }
    }

    #[test]
    fn a_shard_search_request_is_written_as_it_was_read() {
        let body = frame_message(include_bytes!("../testdata/query_phase_request.bin"));
        let proxy = crate::action_proxy::ProxyRequest::read_request(body).unwrap();
        let r = ShardSearchRequest::read_request(proxy.wrapped, es()).unwrap();
        let mut out = StreamOut::new();
        r.write(&mut out, es()).unwrap();
        let written = out.into_bytes();
        // the golden names its coordinating node (for a chunked fetch to
        // stream to), which this node leaves out: the rest is the same
        let (rest, flag) = written.split_at(written.len() - 1);
        assert_eq!(flag, [0]);
        assert!(proxy.wrapped.starts_with(rest));
        assert_eq!(proxy.wrapped[rest.len()], 1);
        let mut node = StreamIn::new(&proxy.wrapped[rest.len() + 1..]);
        crate::discovery::DiscoveryNode::read(&mut node).unwrap();
        assert_eq!(node.remaining(), 0);
    }

    #[test]
    fn a_fetch_request_is_written_as_it_was_read() {
        let golden = include_bytes!("../testdata/fetch_request_rescore_doc_ids.bin");
        let mut r = FetchRequest::read_request(golden, es()).unwrap();
        assert!(r.chunked);
        assert!(matches!(r.write_request(&None, es()), Err(WireError::NotSupported(_))));
        // asked without chunks, the request leaves out the coordinating
        // node (and the shard request's own): the rest is the golden's
        let parent = crate::search::read_parent_task(&mut StreamIn::new(golden)).unwrap();
        r.chunked = false;
        let written = r.write_request(&parent, es()).unwrap();
        let task = &written[written.len() - 8..];
        assert_eq!(&golden[golden.len() - 8..], task);
        let mut shard_request = StreamOut::new();
        r.shard_request.as_ref().unwrap().write(&mut shard_request, es()).unwrap();
        let shard_request = shard_request.into_bytes();
        let at = written.windows(shard_request.len()).position(|w| w == shard_request.as_slice()).unwrap();
        // all up to the shard request's coordinating node flag
        assert!(golden.starts_with(&written[..at + shard_request.len() - 1]));
    }

    #[test]
    fn a_fetch_request_without_a_shard_request_is_read_back() {
        let golden = include_bytes!("../testdata/fetch_request_rescore_doc_ids.bin");
        let mut r = FetchRequest::read_request(golden, es()).unwrap();
        r.chunked = false;
        r.shard_request.as_mut().unwrap().parent_task = None;
        let written = r.write_request(&None, es()).unwrap();
        let again = FetchRequest::read_request(&written, es()).unwrap();
        assert_eq!(again, r);
    }

    fn written_results(r: &NodeQueryResponse) -> Vec<std::result::Result<ShardQueryResult, crate::exception::WireException>> {
        r.results.iter().map(|s| Ok(s.as_ref().unwrap().clone().unwrap())).collect()
    }

    #[test]
    fn node_query_responses_are_read_as_they_were_written() {
        let goldens: &[(&str, &[u8])] = &[
            ("plain", include_bytes!("../testdata/node_query_response.bin")),
            ("collapse", include_bytes!("../testdata/node_query_response_collapse.bin")),
            ("collapse_sorted", include_bytes!("../testdata/node_query_response_collapse_sorted.bin")),
            ("size0", include_bytes!("../testdata/node_query_response_size0.bin")),
            ("sorted", include_bytes!("../testdata/node_query_response_sorted.bin")),
            ("term_suggest", include_bytes!("../testdata/node_query_response_term_suggest.bin")),
        ];
        for (name, golden) in goldens {
            let r = read_node_query_response(golden, es()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let (top_docs, stats) = r.reduction.as_ref().unwrap();
            let mut out = StreamOut::new();
            write_node_query_response(&written_results(&r), top_docs.as_ref(), None, stats, &mut out, es()).unwrap();
            assert_eq!(out.into_bytes(), golden.to_vec(), "{name}");
        }
        // the term suggestions of a shard result
        let r = read_node_query_response(include_bytes!("../testdata/node_query_response_term_suggest.bin"), es()).unwrap();
        let suggested: Vec<&crate::search::SuggestionResult> =
            r.results.iter().flat_map(|s| s.as_ref().unwrap().as_ref().unwrap().suggest.iter().flatten()).collect();
        assert!(!suggested.is_empty() && suggested.iter().all(|s| !s.entries.is_empty()), "{suggested:?}");
    }

    #[test]
    fn a_shard_query_result_is_read_as_it_was_written() {
        let golden = frame_message(include_bytes!("../testdata/query_phase_response.bin"));
        let r = ShardQueryResult::read(&mut StreamIn::new(golden), es()).unwrap().unwrap();
        let mut out = StreamOut::new();
        write_query_result(&r, &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), golden.to_vec());
    }

    #[test]
    fn a_query_phase_answer_of_one_shard_is_read_with_its_fetched_hits() {
        let golden = frame_message(include_bytes!("../testdata/query_phase_response.bin"));
        assert!(read_query_result(golden, es()).unwrap().is_some());
        let golden = frame_message(include_bytes!("../testdata/query_fetch_response_empty.bin"));
        let (query, fetch) = read_query_fetch_result(golden, es()).unwrap();
        let mut out = StreamOut::new();
        crate::search_phases::write_query_fetch_result(&query, &fetch.context_id, Vec::new(), &mut out, es()).unwrap();
        assert_eq!(out.into_bytes(), golden.to_vec());
        assert!(fetch.hits.is_empty());
    }

    #[test]
    fn fetch_results_are_read_in_the_order_of_the_request() {
        for (name, golden) in [
            ("plain", &include_bytes!("../testdata/fetch_response.bin")[..]),
            ("explain", &include_bytes!("../testdata/fetch_response_explain.bin")[..]),
            ("highlight", &include_bytes!("../testdata/fetch_response_highlight.bin")[..]),
        ] {
            let r = read_fetch_result(golden, es()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!r.hits.is_empty(), "{name}");
            let mut out = StreamOut::new();
            write_fetch_result(&r.context_id, r.hits.into_iter().map(|h| (0, h)).collect(), false, &mut out, es());
            let rewritten = out.into_bytes();
            // written back without chunks, the hits are those read
            let again = read_fetch_result(&rewritten, es()).unwrap();
            // (a hit's score is NaN: compared by its printed form)
            assert_eq!(format!("{:?}", read_fetch_result(golden, es()).unwrap()), format!("{again:?}"), "{name}");
        }
    }

    #[test]
    fn a_free_context_request_carries_the_parent_task_and_the_context() {
        let id = ContextId { id: 7, session_id: "s".to_string(), searcher_id: None };
        let body = write_free_context_request(&None, &id);
        assert_eq!(crate::search_phases::read_free_context_request(&body, es(), false).unwrap(), id);
        assert!(read_free_context_response(&[1]).unwrap());
    }
}
