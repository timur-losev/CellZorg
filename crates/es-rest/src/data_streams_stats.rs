// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestDataStreamsStatsAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportDataStreamsStatsAction.java
//     (doExecute, checkGlobalBlock, checkRequestBlock, shards, resolveConcreteIndexNames,
//     getResponseFactory, ResponseFactory.newResponse)
//   server/src/main/java/org/elasticsearch/action/datastreams/DataStreamsStatsAction.java
//     (Request's indices options, Response.addCustomXContentFields, DataStreamStats.toXContent)
//   server/src/main/java/org/elasticsearch/action/datastreams/DataStreamsActionUtil.java
//     (updateIndicesOptions, resolveConcreteIndexNames)
//   server/src/main/java/org/elasticsearch/action/support/broadcast/node/TransportBroadcastByNodeAction.java
//     (the node requests)
//
// GET /_data_stream[/{name}]/_stats: per data stream, how many backing
// and failure store indices it has, the store size of their shard copies
// and the largest @timestamp they hold. It is a broadcast by node over
// every copy of those indices: the copies on this node answer here, those
// on the nodes that joined it answer indices:monitor/data_stream/stats[n],
// and the unassigned copies count in the total only.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::stats::{JavaHashMap, XContentBuilder};
use es_transport::broadcast_by_node::{BroadcastRequest, DataStreamShardStats, DATA_STREAMS_STATS_ACTION_NAME};

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::Project;
use crate::rest::RestRequest;

/// DataStreamsStatsAction.Request's indices options: unavailable targets
/// are errors, aliases do not resolve, wildcards match open and closed
/// data streams but not hidden ones, empty expressions allowed, no
/// selectors, failure indices included.
const STATS_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: true,
    ignore_throttled: false,
    ignore_aliases: true,
};

/// TransportDataStreamsStatsAction's AggregatedStats
struct Aggregated {
    indices: Vec<String>,
    storage_bytes: i64,
    max_timestamp: i64,
}

/// RestDataStreamsStatsAction: GET /_data_stream[/{name}]/_stats
pub fn data_streams_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let options = IndicesOptions::from_request(req, STATS_OPTIONS)?;
    req.finish_prepare()?;
    let c = collect(node, &names, options)?;

    let mut b = XContentBuilder::new(req.human());
    b.start_object(None);
    b.field_raw("_shards", &crate::broadcast_by_node::shards_header(c.total_shards as u32, c.successful as u32, &c.failures));
    b.field_i64("data_stream_count", c.aggregated.len() as i64);
    b.field_i64("backing_indices", c.backing_indices as i64);
    b.human_readable_bytes("total_store_size_bytes", "total_store_size", c.total_store);
    b.start_array("data_streams");
    for (name, stats) in c.aggregated.iter() {
        b.start_object(None);
        b.field_str("data_stream", name);
        b.field_i64("backing_indices", stats.indices.len() as i64);
        b.human_readable_bytes("store_size_bytes", "store_size", stats.storage_bytes);
        b.field_i64("maximum_timestamp", stats.max_timestamp);
        b.end_object();
    }
    b.end_array();
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}

/// The maximum timestamps a DataStreamsStatsAction.Request of these names
/// (its default indices options) finds, by data stream: what
/// TransportGetDataStreamsAction asks for when verbose.
pub(crate) fn maximum_timestamps(node: &Node, names: &[String]) -> Result<Vec<(String, i64)>, EsException> {
    let c = collect(node, names, STATS_OPTIONS)?;
    Ok(c.aggregated.iter().map(|(name, stats)| (name.to_string(), stats.max_timestamp)).collect())
}

/// What TransportDataStreamsStatsAction gathers for a request.
struct Collected {
    total_shards: i64,
    successful: i64,
    total_store: i64,
    backing_indices: usize,
    aggregated: JavaHashMap<Aggregated>,
    failures: Vec<crate::broadcast_by_node::ShardFailure>,
}

fn collect(node: &Node, names: &[String], mut options: IndicesOptions) -> Result<Collected, EsException> {
    // doExecute: DataStreamsActionUtil.updateIndicesOptions
    options.match_open = true;
    let project = Project::from_node(node)?;
    // resolveConcreteIndexNames: each data stream's backing indices, then
    // its failure indices (no selectors; failure indices included)
    let data_streams = crate::resolver::data_stream_names(&project, options, names)?;
    let mut members: Vec<(&str, Vec<String>)> = Vec::with_capacity(data_streams.len());
    for name in &data_streams {
        let Some(ds) = project.data_stream(name) else {
            return Err(EsException::internal(format!("data stream [{name}] is not in the project")));
        };
        let indices: Vec<String> = ds.indices.iter().chain(&ds.failure_indices).cloned().collect();
        members.push((name, indices));
    }
    let concrete: Vec<String> = members.iter().flat_map(|(_, i)| i.iter().cloned()).collect();
    // checkGlobalBlock (none on this node), checkRequestBlock
    project.check_blocks(BlockLevel::MetadataRead, &concrete)?;

    // getResponseFactory: the data streams in a HashMap by name, their
    // indices counted from the cluster state
    let mut aggregated: JavaHashMap<Aggregated> = JavaHashMap::new();
    let mut all_indices: Vec<&str> = Vec::new();
    for (name, indices) in &members {
        aggregated.put_if_absent(name, Aggregated { indices: Vec::new(), storage_bytes: 0, max_timestamp: 0 });
        let stats = aggregated.get_mut(name).expect("just put");
        for index in indices {
            if !stats.indices.contains(index) {
                stats.indices.push(index.clone());
            }
            if !all_indices.contains(&index.as_str()) {
                all_indices.push(index);
            }
        }
    }

    // shards(): every copy of the indices; the assigned ones answer
    let indices_service = node.indices_service()?;
    let (mut total_shards, mut successful) = (0i64, 0i64);
    let mut total_store = 0i64;
    for (name, indices) in &members {
        for index in indices {
            let Some(svc) = indices_service.get(index) else {
                return Err(EsException::not_supported(format!(
                    "statistics of index [{index}], served read-only from its directory, are not supported yet"
                )));
            };
            total_shards += i64::from(svc.number_of_shards()) * (1 + i64::from(svc.number_of_replicas()));
            for (_, store, max_timestamp) in svc.data_stream_shard_stats()? {
                let store = store.total_data_set_size_in_bytes;
                successful += 1;
                total_store += store;
                let stats = aggregated.get_mut(name).expect("aggregated above");
                stats.storage_bytes += store;
                stats.max_timestamp = stats.max_timestamp.max(max_timestamp);
            }
        }
    }

    // the copies on the nodes that joined this one: a node request each,
    // with the request's names and its (updated) options
    let remote = crate::broadcast_by_node::remote_copies(node, &concrete)?;
    let mut failures = Vec::new();
    if !remote.is_empty() {
        let request = BroadcastRequest { parent_task: None, indices: names.to_vec(), indices_options: options.to_wire(), timeout: None };
        let answers = crate::broadcast_by_node::send(
            DATA_STREAMS_STATS_ACTION_NAME,
            &remote,
            &|out, version| request.write(out, version),
            &DataStreamShardStats::read,
            std::time::Duration::MAX,
        );
        for s in answers.results {
            // the index's parent data stream
            let Some((name, _)) = members.iter().find(|(_, indices)| indices.contains(&s.index.name)) else { continue };
            successful += 1;
            let store = s.store.total_data_set_size_in_bytes;
            total_store += store;
            let stats = aggregated.get_mut(name).expect("aggregated above");
            stats.storage_bytes += store;
            stats.max_timestamp = stats.max_timestamp.max(s.max_timestamp);
        }
        failures = answers.failures;
    }

    Ok(Collected { total_shards, successful, total_store, backing_indices: all_indices.len(), aggregated, failures })
}
