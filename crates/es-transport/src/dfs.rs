// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchTransportService.java (DFS_ACTION_NAME, QUERY_ID_ACTION_NAME)
//   search/dfs/DfsSearchResult.java (writeTo, writeFieldStats, writeTermStats,
//     writeSingleTermStats, addOne, subOne)
//   search/dfs/AggregatedDfs.java (AggregatedDfs(StreamInput))
//   search/query/QuerySearchRequest.java (QuerySearchRequest(StreamInput))
//   search/fetch/ShardFetchSearchRequest.java (the aggregated DFS of a fetch)
//   search/SearchPhaseResult.java (writeShardSearchRequest, writeDirectoryMetrics)
//
// The DFS phase of a dfs_query_then_fetch search, as a coordinating node
// runs it against a shard of this node: the shard's term and field
// statistics for the query (DfsSearchResult), then the query of that
// shard with the statistics of every shard summed (QuerySearchRequest and
// its AggregatedDfs), answered as a query phase is.

use es_codec::stream::{StreamIn, StreamOut};

use crate::search::{read_parent_task, ParentTask, WireError};
use crate::search_phases::{expect_end, write_directory_metrics, ContextId, OriginalIndices, ShardSearchRequest};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// SearchTransportService.DFS_ACTION_NAME
pub const DFS_ACTION_NAME: &str = "indices:data/read/search[phase/dfs]";
/// SearchTransportService.QUERY_ID_ACTION_NAME
pub const QUERY_ID_ACTION_NAME: &str = "indices:data/read/search[phase/query/id]";

/// A term's statistics: its field and bytes, how many documents hold it
/// and how often it occurs (TermStatistics)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermStatistic {
    pub field: String,
    pub term: Vec<u8>,
    pub doc_freq: i64,
    pub total_term_freq: i64,
}

/// A field's statistics (CollectionStatistics)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldStatistic {
    pub field: String,
    pub max_doc: i64,
    pub doc_count: i64,
    pub sum_total_term_freq: i64,
    pub sum_doc_freq: i64,
}

impl FieldStatistic {
    fn read(input: &mut StreamIn<'_>) -> Result<FieldStatistic> {
        Ok(FieldStatistic {
            field: input.read_string()?,
            max_doc: input.read_vlong()?,
            doc_count: input.read_vlong()?,
            sum_total_term_freq: input.read_vlong()?,
            sum_doc_freq: input.read_vlong()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.field);
        out.write_vlong(self.max_doc);
        out.write_vlong(self.doc_count);
        out.write_vlong(self.sum_total_term_freq);
        out.write_vlong(self.sum_doc_freq);
    }
}

/// A shard's DFS result: the context its query phase continues in, the
/// statistics of the terms and fields the query's weights read, in the
/// order they go out, and the shard's document count
#[derive(Debug, Clone, PartialEq)]
pub struct DfsResult {
    pub context_id: ContextId,
    pub terms: Vec<TermStatistic>,
    pub fields: Vec<FieldStatistic>,
    pub max_doc: i32,
}

/// DfsSearchResult.writeTo: the terms, then their statistics (each total
/// term frequency plus one), the fields' statistics, the document count;
/// no shard request (the coordinator rebuilds it), no knn results, no
/// profile, not timed out
pub fn write_dfs_result(r: &DfsResult, out: &mut StreamOut, version: TransportVersion) {
    r.context_id.write(out);
    out.write_vint(r.terms.len() as i32);
    for t in &r.terms {
        out.write_string(&t.field);
        out.write_byte_array(&t.term);
    }
    out.write_vint(r.terms.len() as i32);
    for t in &r.terms {
        out.write_vlong(t.doc_freq);
        out.write_vlong(t.total_term_freq + 1);
    }
    out.write_vint(r.fields.len() as i32);
    for f in &r.fields {
        f.write(out);
    }
    out.write_vint(r.max_doc);
    // the shard search request, the knn results and the profile
    out.write_bool(false);
    out.write_bool(false);
    out.write_bool(false);
    if version.supports(TransportVersion::from_name("dfs_search_timed_out")) {
        out.write_bool(false);
    }
    write_directory_metrics(out, version);
}

/// A DFS phase request: the shard's search (search[phase/dfs])
pub fn read_dfs_request(body: &[u8], version: TransportVersion) -> Result<ShardSearchRequest> {
    let mut input = StreamIn::new(body);
    let r = ShardSearchRequest::read(&mut input, version)?;
    expect_end(&input, DFS_ACTION_NAME)?;
    Ok(r)
}

/// AggregatedDfs: the statistics of every shard, summed
#[derive(Debug, Clone, PartialEq)]
pub struct AggregatedDfs {
    pub terms: Vec<TermStatistic>,
    pub fields: Vec<FieldStatistic>,
    pub max_doc: i64,
}

impl AggregatedDfs {
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<AggregatedDfs> {
        let n = input.read_vint()?;
        let mut terms = Vec::with_capacity(n.clamp(0, 1024) as usize);
        for _ in 0..n.max(0) {
            let field = input.read_string()?;
            let term = input.read_byte_array()?;
            // the statistics' own copy of the term
            input.read_byte_array()?;
            let doc_freq = input.read_vlong()?;
            let total_term_freq = input.read_vlong()? - 1;
            terms.push(TermStatistic { field, term, doc_freq, total_term_freq });
        }
        let n = input.read_vint()?;
        let fields = (0..n.max(0)).map(|_| FieldStatistic::read(input)).collect::<Result<Vec<_>>>()?;
        Ok(AggregatedDfs { terms, fields, max_doc: input.read_vlong()? })
    }
}

/// QuerySearchRequest: the query phase of a shard in the context its DFS
/// phase opened, with the summed statistics
#[derive(Debug, Clone, PartialEq)]
pub struct QuerySearchRequest {
    pub parent_task: ParentTask,
    pub context_id: ContextId,
    pub dfs: AggregatedDfs,
    pub original_indices: OriginalIndices,
    /// the shard's search, as the coordinator sends it back
    pub shard_request: Option<ShardSearchRequest>,
}

impl QuerySearchRequest {
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<QuerySearchRequest> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input)?;
        let context_id = ContextId::read(&mut input)?;
        let dfs = AggregatedDfs::read(&mut input)?;
        let original_indices = OriginalIndices::read(&mut input, version)?;
        let shard_request = if input.read_bool()? { Some(ShardSearchRequest::read(&mut input, version)?) } else { None };
        expect_end(&input, QUERY_ID_ACTION_NAME)?;
        Ok(QuerySearchRequest { parent_task, context_id, dfs, original_indices, shard_request })
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn es() -> TransportVersion {
        TransportVersion::from_id(9610006)
    }

    /// a captured frame's message: after 'ES', the length, request id,
    /// status, version and the variable header
    fn frame_message(frame: &[u8]) -> &[u8] {
        let header = i32::from_be_bytes(frame[19..23].try_into().unwrap()) as usize;
        &frame[23 + header..]
    }

    fn context() -> ContextId {
        ContextId { id: 15656, session_id: "SgjeFDONRxyKtujFFz-C_Q".to_string(), searcher_id: None }
    }

    // golden frames captured from a 9.6.0 coordinator searching a remote
    // cluster without minimized round trips, dfs_query_then_fetch, a term
    // query on [k]: the DFS phase of one shard (through the proxy action)
    // and the query phase of that shard with the summed statistics

    #[test]
    fn a_dfs_request_reads_its_shard_search() {
        let body = frame_message(include_bytes!("../testdata/dfs_request.bin"));
        let proxy = crate::action_proxy::ProxyRequest::read_request(body).unwrap();
        let r = read_dfs_request(proxy.wrapped, es()).unwrap();
        assert_eq!((r.shard_id.index.as_str(), r.search_type, r.number_of_shards), ("zz-g", crate::search::DFS_QUERY_THEN_FETCH, 3));
        assert_eq!(r.cluster_alias.as_deref(), Some("es"));
        assert!(r.enable_shard_results_skip_request);
    }

    #[test]
    fn a_dfs_result_writes_the_statistics_of_its_terms_and_fields() {
        let result = DfsResult {
            context_id: context(),
            terms: vec![TermStatistic { field: "k".into(), term: b"k0".to_vec(), doc_freq: 5, total_term_freq: 5 }],
            fields: vec![FieldStatistic { field: "k".into(), max_doc: 20, doc_count: 20, sum_total_term_freq: 20, sum_doc_freq: 20 }],
            max_doc: 20,
        };
        let mut out = StreamOut::new();
        write_dfs_result(&result, &mut out, es());
        assert_eq!(out.into_bytes(), frame_message(include_bytes!("../testdata/dfs_response.bin")));
    }

    #[test]
    fn a_query_after_the_dfs_phase_reads_the_summed_statistics() {
        let body = frame_message(include_bytes!("../testdata/query_id_request.bin"));
        let proxy = crate::action_proxy::ProxyRequest::read_request(body).unwrap();
        let r = QuerySearchRequest::read_request(proxy.wrapped, es()).unwrap();
        assert_eq!(r.context_id, context());
        assert_eq!(r.dfs.terms.len(), 1);
        let t = &r.dfs.terms[0];
        assert_eq!((t.field.as_str(), t.term.as_slice()), ("k", b"k0".as_slice()));
        assert!(t.doc_freq >= 5 && t.total_term_freq == t.doc_freq);
        assert_eq!(r.dfs.fields.len(), 1);
        assert_eq!(r.dfs.fields[0].field, "k");
        assert_eq!(r.original_indices.indices, vec!["zz-g".to_string()]);
        // the coordinator sends the shard's search back
        let sent = r.shard_request.unwrap();
        assert_eq!((sent.shard_id.index.as_str(), sent.search_type), ("zz-g", crate::search::DFS_QUERY_THEN_FETCH));
    }
}
