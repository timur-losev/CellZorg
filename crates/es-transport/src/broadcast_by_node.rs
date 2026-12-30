// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/broadcast/node/TransportBroadcastByNodeAction.java
//     (transportNodeBroadcastAction: the action with [n]; NodeRequest,
//     NodeResponse)
//   action/support/broadcast/BroadcastRequest.java (StreamInput
//     constructor, writeTo)
//   action/support/broadcast/BroadcastShardOperationFailedException.java
//   action/admin/indices/stats/IndicesStatsAction.java (NAME)
//   action/admin/indices/stats/IndicesStatsRequest.java (StreamInput
//     constructor, writeTo)
//   cluster/routing/ShardRouting.java (writeTo: the shard id, then the
//     routing)
//   action/admin/indices/forcemerge/ForceMergeAction.java (NAME),
//     ForceMergeRequest.java (StreamInput constructor, writeTo)
//   action/admin/indices/cache/clear/TransportClearIndicesCacheAction.java
//     (TYPE), ClearIndicesCacheRequest.java (StreamInput constructor,
//     writeTo)
//   action/datastreams/DataStreamsStatsAction.java (NAME, Request,
//     DataStreamShardStats), index/store/StoreStats.java (its wire form)
//
// The node level requests of the actions that run once per shard copy on
// the nodes holding the copies: the indices level request, the copies the
// node is asked about and its id; the node's answer is each copy's result
// and the failures.

use es_codec::stream::{StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;
use es_index::stats::{CommonStatsFlags, StoreStats};

use crate::exception::{read_exception_body, write_exception_body, FullException, WireException};
use crate::routing_table::{Index, ShardRouting};
use crate::search::{read_parent_task, write_parent_task, IndicesOptions, ParentTask, WireError};
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// IndicesStatsAction.NAME
pub const INDICES_STATS_ACTION_NAME: &str = "indices:monitor/stats";

/// TransportBroadcastByNodeAction's transportNodeBroadcastAction: the
/// action name with [n]
pub fn node_action(action: &str) -> String {
    format!("{action}[n]")
}

/// BroadcastRequest's fields: the parent task, the indices as requested
/// (written nullable, read as an array), the indices options and the
/// timeout
#[derive(Debug, Clone, PartialEq)]
pub struct BroadcastRequest {
    pub parent_task: ParentTask,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    pub timeout: Option<TimeValue>,
}

impl BroadcastRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<BroadcastRequest> {
        let parent_task = read_parent_task(input)?;
        let indices = input.read_string_collection()?;
        let indices_options = IndicesOptions::read(input, version)?;
        let timeout = if input.read_bool()? { Some(read_time_value(input)?) } else { None };
        Ok(BroadcastRequest { parent_task, indices, indices_options, timeout })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_parent_task(&self.parent_task, out);
        out.write_string_collection(&self.indices);
        self.indices_options.write(out, version);
        match &self.timeout {
            Some(t) => {
                out.write_bool(true);
                write_time_value(t, out);
            }
            None => out.write_bool(false),
        }
    }
}

/// IndicesStatsRequest: the broadcast request and the statistics flags
#[derive(Debug, Clone, PartialEq)]
pub struct IndicesStatsRequest {
    pub broadcast: BroadcastRequest,
    pub flags: CommonStatsFlags,
}

impl IndicesStatsRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndicesStatsRequest> {
        let broadcast = BroadcastRequest::read(input, version)?;
        let flags = crate::node_stats::read_flags(input)?;
        Ok(IndicesStatsRequest { broadcast, flags })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.broadcast.write(out, version);
        crate::node_stats::write_flags(out, &self.flags);
    }
}

/// ForceMergeAction.NAME
pub const FORCE_MERGE_ACTION_NAME: &str = "indices:admin/forcemerge";

/// ForceMergeRequest: the broadcast request, the most segments to merge
/// to (-1: as the merge policy sees fit), whether only deletes are
/// expunged, whether the copy flushes after, and the merge's uuid (one for
/// every copy of the request, kept in the commit of each)
#[derive(Debug, Clone, PartialEq)]
pub struct ForceMergeRequest {
    pub broadcast: BroadcastRequest,
    pub max_num_segments: i32,
    pub only_expunge_deletes: bool,
    pub flush: bool,
    pub force_merge_uuid: String,
}

impl ForceMergeRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ForceMergeRequest> {
        let broadcast = BroadcastRequest::read(input, version)?;
        let max_num_segments = input.read_int()?;
        let only_expunge_deletes = input.read_bool()?;
        let flush = input.read_bool()?;
        let force_merge_uuid = input.read_string()?;
        Ok(ForceMergeRequest { broadcast, max_num_segments, only_expunge_deletes, flush, force_merge_uuid })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.broadcast.write(out, version);
        out.write_int(self.max_num_segments);
        out.write_bool(self.only_expunge_deletes);
        out.write_bool(self.flush);
        out.write_string(&self.force_merge_uuid);
    }
}

/// TransportClearIndicesCacheAction.TYPE
pub const CLEAR_CACHE_ACTION_NAME: &str = "indices:admin/cache/clear";

/// ClearIndicesCacheRequest: the broadcast request and the caches to
/// clear (the field data of the named fields only, when fields are given)
#[derive(Debug, Clone, PartialEq)]
pub struct ClearIndicesCacheRequest {
    pub broadcast: BroadcastRequest,
    pub query_cache: bool,
    pub field_data_cache: bool,
    /// written nullable (an empty array for none), read as an array
    pub fields: Vec<String>,
    pub request_cache: bool,
}

impl ClearIndicesCacheRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ClearIndicesCacheRequest> {
        let broadcast = BroadcastRequest::read(input, version)?;
        let query_cache = input.read_bool()?;
        let field_data_cache = input.read_bool()?;
        let fields = input.read_string_collection()?;
        let request_cache = input.read_bool()?;
        Ok(ClearIndicesCacheRequest { broadcast, query_cache, field_data_cache, fields, request_cache })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.broadcast.write(out, version);
        out.write_bool(self.query_cache);
        out.write_bool(self.field_data_cache);
        out.write_string_collection(&self.fields);
        out.write_bool(self.request_cache);
    }
}

/// DataStreamsStatsAction.NAME; its request is the BroadcastRequest alone
pub const DATA_STREAMS_STATS_ACTION_NAME: &str = "indices:monitor/data_stream/stats";

/// DataStreamsStatsAction.DataStreamShardStats: a copy (ShardRouting with
/// its shard id), its store statistics and the largest @timestamp it holds
#[derive(Debug, Clone, PartialEq)]
pub struct DataStreamShardStats {
    pub index: Index,
    pub shard: i32,
    pub routing: ShardRouting,
    pub store: StoreStats,
    pub max_timestamp: i64,
}

impl DataStreamShardStats {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<DataStreamShardStats> {
        let index = Index::read(input)?;
        let shard = input.read_vint()?;
        let routing = ShardRouting::read(input, version)?;
        let store = StoreStats {
            size_in_bytes: input.read_vlong()?,
            total_data_set_size_in_bytes: input.read_vlong()?,
            reserved_size_in_bytes: input.read_zlong()?,
        };
        let max_timestamp = input.read_vlong()?;
        Ok(DataStreamShardStats { index, shard, routing, store, max_timestamp })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        self.index.write(out);
        out.write_vint(self.shard);
        self.routing.write(out, version)?;
        out.write_vlong(self.store.size_in_bytes);
        out.write_vlong(self.store.total_data_set_size_in_bytes);
        out.write_zlong(self.store.reserved_size_in_bytes);
        out.write_vlong(self.max_timestamp);
        Ok(())
    }
}

/// A shard copy as a node request names it: ShardRouting.writeTo, its
/// ShardId (the index and the shard number), then the routing
#[derive(Debug, Clone, PartialEq)]
pub struct ShardCopy {
    pub index: Index,
    pub shard: i32,
    pub routing: ShardRouting,
}

/// TransportBroadcastByNodeAction.NodeRequest: its own parent task, the
/// indices level request (`request` writes it), the copies on the node
/// and the node's id
pub fn write_node_request(
    out: &mut StreamOut,
    parent_task: &ParentTask,
    request: impl FnOnce(&mut StreamOut),
    copies: &[ShardCopy],
    node_id: &str,
    version: TransportVersion,
) -> Result<()> {
    write_parent_task(parent_task, out);
    request(out);
    out.write_vint(copies.len() as i32);
    for c in copies {
        c.index.write(out);
        out.write_vint(c.shard);
        c.routing.write(out, version)?;
    }
    out.write_string(node_id);
    Ok(())
}

/// The node request read back: the parent task, the indices level
/// request, the copies and the node id
pub fn read_node_request<R>(
    body: &[u8],
    version: TransportVersion,
    request: impl FnOnce(&mut StreamIn<'_>) -> Result<R>,
) -> Result<(ParentTask, R, Vec<ShardCopy>, String)> {
    let mut input = StreamIn::new(body);
    let parent_task = read_parent_task(&mut input)?;
    let request = request(&mut input)?;
    let n = input.read_count()?;
    let mut copies = Vec::with_capacity(n.min(1024));
    for _ in 0..n {
        let index = Index::read(&mut input)?;
        let shard = input.read_vint()?;
        let routing = ShardRouting::read(&mut input, version)?;
        copies.push(ShardCopy { index, shard, routing });
    }
    let node_id = input.read_string()?;
    if input.remaining() > 0 {
        return Err(StreamError(format!("the node request has {} bytes left after its end", input.remaining())).into());
    }
    Ok((parent_task, request, copies, node_id))
}

/// TransportBroadcastByNodeAction.NodeResponse: the node, the number of
/// copies it was asked about, a result per copy that answered (each
/// optional on the wire) and the failures (absent from a node that sent
/// none)
#[derive(Debug, Clone)]
pub struct NodeResponse<T> {
    pub node_id: String,
    pub total_shards: i32,
    pub results: Vec<T>,
    /// BroadcastShardOperationFailedException: an ElasticsearchException
    /// naming its shard in its metadata
    pub exceptions: Vec<FullException>,
}

impl<T> NodeResponse<T> {
    pub fn read(body: &[u8], result: impl Fn(&mut StreamIn<'_>) -> Result<T>) -> Result<NodeResponse<T>> {
        let mut input = StreamIn::new(body);
        let node_id = input.read_string()?;
        let total_shards = input.read_vint()?;
        let n = input.read_count()?;
        let mut results = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            // writeOptionalWriteable: a null result is skipped
            if input.read_bool()? {
                results.push(result(&mut input)?);
            }
        }
        let mut exceptions = Vec::new();
        if input.read_bool()? {
            let n = input.read_count()?;
            for _ in 0..n {
                exceptions.push(read_exception_body(&mut input, "BroadcastShardOperationFailedException")?);
            }
        }
        if input.remaining() > 0 {
            return Err(StreamError(format!("the node response has {} bytes left after its end", input.remaining())).into());
        }
        Ok(NodeResponse { node_id, total_shards, results, exceptions })
    }
}

/// A copy whose operation failed on this node: its shard and the failure
#[derive(Debug, Clone)]
pub struct ShardOperationFailure {
    pub index: Index,
    pub shard: i32,
    pub cause: WireException,
}

/// NodeResponse.writeTo: the node, the number of copies it was asked
/// about, each result (`results` holds each one's bytes; none is null),
/// then the failures, each a BroadcastShardOperationFailedException
/// ("operation [action] failed", its shard in the metadata as
/// ElasticsearchException.setShard puts it)
pub fn write_node_response(
    out: &mut StreamOut,
    node_id: &str,
    total_shards: i32,
    results: &[Vec<u8>],
    action: &str,
    failures: &[ShardOperationFailure],
) {
    out.write_string(node_id);
    out.write_vint(total_shards);
    out.write_vint(results.len() as i32);
    for r in results {
        // writeOptionalWriteable
        out.write_bool(true);
        out.write_bytes(r);
    }
    out.write_bool(true);
    out.write_vint(failures.len() as i32);
    for f in failures {
        // the metadata HashMap: es.index, es.index_uuid and es.shard
        let entries = [
            ("es.index".to_string(), vec![f.index.name.clone()]),
            ("es.index_uuid".to_string(), vec![f.index.uuid.clone()]),
            ("es.shard".to_string(), vec![f.shard.to_string()]),
        ];
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        let metadata: Vec<(String, Vec<String>)> =
            core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| entries[i].clone()).collect();
        write_exception_body(out, &format!("operation {action} failed"), Some(&f.cause), &metadata);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::routing_table::ShardState;

    fn started_replica() -> ShardRouting {
        ShardRouting {
            current_node_id: Some("n2".to_string()),
            relocating_node_id: None,
            primary: false,
            state: ShardState::Started,
            recovery_source: None,
            recovery_priority: None,
            unassigned_info: None,
            failed_relocations: 0,
            allocation_id: Some(("a1".to_string(), None)),
            expected_shard_size: -1,
            role: crate::routing_table::Role::Default,
        }
    }

    fn options() -> IndicesOptions {
        IndicesOptions {
            ignore_unavailable: false,
            allow_no_indices: true,
            match_open: true,
            match_closed: true,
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
        }
    }

    #[test]
    fn a_stats_node_request_reads_back() {
        let version = TransportVersion::current();
        let request = IndicesStatsRequest {
            broadcast: BroadcastRequest {
                parent_task: None,
                indices: vec!["i".to_string()],
                indices_options: options(),
                timeout: None,
            },
            flags: CommonStatsFlags::all(),
        };
        let copies = vec![ShardCopy { index: Index { name: "i".to_string(), uuid: "u".to_string() }, shard: 0, routing: started_replica() }];
        let mut out = StreamOut::new();
        write_node_request(&mut out, &Some(("n1".to_string(), 7)), |o| request.write(o, version), &copies, "n2", version).unwrap();
        let (task, read, read_copies, node) =
            read_node_request(&out.into_bytes(), version, |i| IndicesStatsRequest::read(i, version)).unwrap();
        assert_eq!((task, read, read_copies, node.as_str()), (Some(("n1".to_string(), 7)), request, copies, "n2"));
    }

    #[test]
    fn the_force_merge_and_cache_clear_requests_read_back() {
        let version = TransportVersion::current();
        let broadcast = BroadcastRequest { parent_task: Some(("n1".to_string(), 3)), indices: vec!["a".to_string(), "b*".to_string()], indices_options: options(), timeout: None };
        let merge = ForceMergeRequest { broadcast: broadcast.clone(), max_num_segments: 1, only_expunge_deletes: false, flush: true, force_merge_uuid: "uuid".to_string() };
        let mut out = StreamOut::new();
        merge.write(&mut out, version);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(ForceMergeRequest::read(&mut input, version).unwrap(), merge);
        assert_eq!(input.remaining(), 0);
        let clear = ClearIndicesCacheRequest { broadcast, query_cache: false, field_data_cache: true, fields: vec!["f".to_string()], request_cache: false };
        let mut out = StreamOut::new();
        clear.write(&mut out, version);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(ClearIndicesCacheRequest::read(&mut input, version).unwrap(), clear);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn a_data_stream_shard_result_reads_back() {
        let version = TransportVersion::current();
        let stats = DataStreamShardStats {
            index: Index { name: ".ds-d-1".to_string(), uuid: "u".to_string() },
            shard: 0,
            routing: started_replica(),
            store: StoreStats { size_in_bytes: 10, total_data_set_size_in_bytes: 10, reserved_size_in_bytes: -1 },
            max_timestamp: 1_700_000_000_000,
        };
        let mut out = StreamOut::new();
        stats.write(&mut out, version).unwrap();
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(DataStreamShardStats::read(&mut input, version).unwrap(), stats);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn a_written_node_response_reads_back() {
        let mut result = StreamOut::new();
        result.write_long(5);
        let failure = ShardOperationFailure {
            index: Index { name: "i".to_string(), uuid: "u".to_string() },
            shard: 1,
            cause: WireException::illegal_state("broken"),
        };
        let mut out = StreamOut::new();
        write_node_response(&mut out, "n1", 2, &[result.into_bytes()], "indices:monitor/stats[n]", &[failure]);
        let read = NodeResponse::read(&out.into_bytes(), |i| Ok(i.read_long()?)).unwrap();
        assert_eq!((read.node_id.as_str(), read.total_shards, read.results), ("n1", 2, vec![5]));
        assert_eq!(read.exceptions.len(), 1);
        let e = &read.exceptions[0];
        assert_eq!(e.message.as_deref(), Some("operation indices:monitor/stats[n] failed"));
        let meta = |k: &str| e.metadata.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!((meta("es.index"), meta("es.shard")), (Some(vec!["i".to_string()]), Some(vec!["1".to_string()])));
        assert_eq!(e.unwrap_cause().message.as_deref(), Some("broken"));
    }

    #[test]
    fn a_node_response_reads_back() {
        // NodeResponse.writeTo: the node, the total, the optional
        // results (one null), then an empty failure list
        let mut out = StreamOut::new();
        out.write_string("n2");
        out.write_vint(2);
        out.write_vint(2);
        out.write_bool(true);
        out.write_long(5);
        out.write_bool(false);
        out.write_bool(true);
        out.write_vint(0);
        let read = NodeResponse::read(&out.into_bytes(), |i| Ok(i.read_long()?)).unwrap();
        assert_eq!((read.node_id.as_str(), read.total_shards, read.results, read.exceptions.len()), ("n2", 2, vec![5], 0));
    }
}
