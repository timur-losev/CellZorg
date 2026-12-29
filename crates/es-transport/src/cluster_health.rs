// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/cluster/health/ClusterHealthRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/cluster/health/TransportClusterHealthAction.java (NAME)
//   action/support/master/MasterNodeRequest.java (the master node timeout
//     and term), MasterNodeReadRequest.java (local)
//   action/admin/cluster/health/ClusterHealthResponse.java (writeTo)
//   cluster/health/ClusterStateHealth.java, ClusterIndexHealth.java,
//     ClusterShardHealth.java (writeTo)
//   action/support/ActiveShardCount.java (readFrom, writeTo)
//   common/Priority.java (readFrom, writeTo)
//
// The cluster health action as a node of the cluster forwards it to the
// elected master, and the master's answer.

use es_codec::stream::{Result, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::search::IndicesOptions;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// TransportClusterHealthAction.NAME
pub const ACTION_NAME: &str = "cluster:monitor/health";

/// ClusterHealthRequest
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterHealthRequest {
    pub master_node_timeout: TimeValue,
    pub master_term: i64,
    /// MasterNodeReadRequest.local
    pub local: bool,
    pub indices: Vec<String>,
    pub timeout: TimeValue,
    /// ClusterHealthStatus.value: 0 green, 1 yellow, 2 red
    pub wait_for_status: Option<u8>,
    pub wait_for_no_relocating_shards: bool,
    /// ActiveShardCount's value: -2 default, -1 all, else the count
    pub wait_for_active_shards: i32,
    pub wait_for_nodes: String,
    /// Priority's value
    pub wait_for_events: Option<u8>,
    pub wait_for_no_initializing_shards: bool,
    pub indices_options: IndicesOptions,
}

impl ClusterHealthRequest {
    /// new ClusterHealthRequest(StreamInput)
    pub fn read(body: &[u8], version: TransportVersion) -> Result<ClusterHealthRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        // TransportRequest: the parent task
        if !input.read_string()?.is_empty() {
            input.read_long()?;
        }
        let master_node_timeout = read_time_value(input)?;
        let master_term = input.read_vlong()?;
        let local = input.read_bool()?;
        let n = input.read_count()?;
        let mut indices = Vec::with_capacity(n);
        for _ in 0..n {
            indices.push(input.read_string()?);
        }
        let timeout = read_time_value(input)?;
        let wait_for_status = if input.read_bool()? { Some(input.read_byte()?) } else { None };
        let wait_for_no_relocating_shards = input.read_bool()?;
        let wait_for_active_shards = input.read_int()?;
        let wait_for_nodes = input.read_string()?;
        let wait_for_events = if input.read_bool()? { Some(input.read_byte()?) } else { None };
        let wait_for_no_initializing_shards = input.read_bool()?;
        let indices_options = IndicesOptions::read(input, version).map_err(|e| es_codec::stream::StreamError(e.to_string()))?;
        Ok(ClusterHealthRequest {
            master_node_timeout,
            master_term,
            local,
            indices,
            timeout,
            wait_for_status,
            wait_for_no_relocating_shards,
            wait_for_active_shards,
            wait_for_nodes,
            wait_for_events,
            wait_for_no_initializing_shards,
            indices_options,
        })
    }

    /// ClusterHealthRequest.writeTo (no parent task)
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string("");
        write_time_value(&self.master_node_timeout, out);
        out.write_vlong(self.master_term);
        out.write_bool(self.local);
        out.write_string_collection(&self.indices);
        write_time_value(&self.timeout, out);
        match self.wait_for_status {
            Some(s) => {
                out.write_bool(true);
                out.write_byte(s);
            }
            None => out.write_bool(false),
        }
        out.write_bool(self.wait_for_no_relocating_shards);
        out.write_int(self.wait_for_active_shards);
        out.write_string(&self.wait_for_nodes);
        match self.wait_for_events {
            Some(p) => {
                out.write_bool(true);
                out.write_byte(p);
            }
            None => out.write_bool(false),
        }
        out.write_bool(self.wait_for_no_initializing_shards);
        self.indices_options.write(out, version);
    }
}

/// ClusterShardHealth
#[derive(Debug, Clone, PartialEq)]
pub struct ShardHealth {
    pub shard_id: i32,
    pub status: u8,
    pub active_shards: i32,
    pub relocating_shards: i32,
    pub initializing_shards: i32,
    pub unassigned_shards: i32,
    pub primary_active: bool,
    pub unassigned_primary_shards: i32,
}

/// ClusterIndexHealth
#[derive(Debug, Clone, PartialEq)]
pub struct IndexHealth {
    pub index: String,
    pub number_of_shards: i32,
    pub number_of_replicas: i32,
    pub active_primary_shards: i32,
    pub active_shards: i32,
    pub relocating_shards: i32,
    pub initializing_shards: i32,
    pub unassigned_shards: i32,
    pub status: u8,
    pub shards: Vec<ShardHealth>,
    pub unassigned_primary_shards: i32,
}

/// ClusterHealthResponse with its ClusterStateHealth
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterHealthResponse {
    pub cluster_name: String,
    /// the response's status (red when a requested index is missing)
    pub status: u8,
    pub active_primary_shards: i32,
    pub active_shards: i32,
    pub relocating_shards: i32,
    pub initializing_shards: i32,
    pub unassigned_shards: i32,
    pub number_of_nodes: i32,
    pub number_of_data_nodes: i32,
    /// ClusterStateHealth's status
    pub state_status: u8,
    pub indices: Vec<IndexHealth>,
    pub active_shards_percent: f64,
    pub unassigned_primary_shards: i32,
    pub number_of_pending_tasks: i32,
    pub timed_out: bool,
    pub number_of_in_flight_fetch: i32,
    pub delayed_unassigned_shards: i32,
    pub task_max_waiting_time: TimeValue,
}

impl ClusterHealthResponse {
    /// ClusterHealthResponse.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.cluster_name);
        out.write_byte(self.status);
        // ClusterStateHealth.writeTo
        out.write_vint(self.active_primary_shards);
        out.write_vint(self.active_shards);
        out.write_vint(self.relocating_shards);
        out.write_vint(self.initializing_shards);
        out.write_vint(self.unassigned_shards);
        out.write_vint(self.number_of_nodes);
        out.write_vint(self.number_of_data_nodes);
        out.write_byte(self.state_status);
        out.write_vint(self.indices.len() as i32);
        for i in &self.indices {
            out.write_string(&i.index);
            out.write_vint(i.number_of_shards);
            out.write_vint(i.number_of_replicas);
            out.write_vint(i.active_primary_shards);
            out.write_vint(i.active_shards);
            out.write_vint(i.relocating_shards);
            out.write_vint(i.initializing_shards);
            out.write_vint(i.unassigned_shards);
            out.write_byte(i.status);
            out.write_vint(i.shards.len() as i32);
            for s in &i.shards {
                out.write_vint(s.shard_id);
                out.write_byte(s.status);
                out.write_vint(s.active_shards);
                out.write_vint(s.relocating_shards);
                out.write_vint(s.initializing_shards);
                out.write_vint(s.unassigned_shards);
                out.write_bool(s.primary_active);
                out.write_vint(s.unassigned_primary_shards);
            }
            out.write_vint(i.unassigned_primary_shards);
        }
        out.write_double(self.active_shards_percent);
        out.write_vint(self.unassigned_primary_shards);
        out.write_int(self.number_of_pending_tasks);
        out.write_bool(self.timed_out);
        out.write_int(self.number_of_in_flight_fetch);
        out.write_int(self.delayed_unassigned_shards);
        write_time_value(&self.task_max_waiting_time, out);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_health_request_reads_back() {
        let version = TransportVersion::current();
        let request = ClusterHealthRequest {
            master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            master_term: 0,
            local: false,
            indices: vec!["a".into(), "b*".into()],
            timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            wait_for_status: Some(1),
            wait_for_no_relocating_shards: true,
            wait_for_active_shards: -1,
            wait_for_nodes: ">=2".into(),
            wait_for_events: Some(3),
            wait_for_no_initializing_shards: false,
            indices_options: IndicesOptions {
                ignore_unavailable: true,
                allow_no_indices: true,
                match_open: true,
                match_closed: true,
                include_hidden: true,
                allow_alias_to_multiple_indices: true,
                allow_closed_indices: true,
                allow_selectors: true,
                include_failure_indices: false,
                ignore_throttled: false,
                ignore_aliases: false,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
        };
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        assert_eq!(ClusterHealthRequest::read(&out.into_bytes(), version).unwrap(), request);
    }
}
