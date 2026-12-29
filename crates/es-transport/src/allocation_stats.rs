// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/cluster/allocation/TransportGetAllocationStatsAction.java
//     (TYPE, Request and Response: StreamInput constructors, writeTo)
//   action/admin/cluster/node/stats/NodesStatsRequestParameters.java
//     (Metric, in ordinal order)
//   cluster/routing/allocation/NodeAllocationStats.java (writeTo)
//   cluster/routing/allocation/DiskThresholdSettings.java (writeTo)
//   common/unit/RelativeByteSizeValue.java, RatioValue.java (writeTo)
//
// The allocation statistics a node asks the elected master for when its
// nodes stats include `fs` or `allocations`.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::index_metadata::write_byte_size_value;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// TransportGetAllocationStatsAction.TYPE
pub const ACTION_NAME: &str = "cluster:monitor/allocation/stats";

/// NodesStatsRequestParameters.Metric, in ordinal order
pub const METRICS: [&str; 16] = [
    "os",
    "process",
    "jvm",
    "thread_pool",
    "fs",
    "transport",
    "http",
    "breaker",
    "script",
    "discovery",
    "ingest",
    "adaptive_selection",
    "script_cache",
    "indexing_pressure",
    "repositories",
    "allocations",
];

/// StreamInput.readEnumSet of Metric: the names, in ordinal order
pub fn read_metrics(input: &mut StreamIn<'_>) -> Result<Vec<&'static str>> {
    let n = input.read_count()?;
    let mut ordinals = Vec::with_capacity(n);
    for _ in 0..n {
        ordinals.push(input.read_enum(METRICS.len())?);
    }
    ordinals.sort_unstable();
    ordinals.dedup();
    Ok(ordinals.into_iter().map(|o| METRICS[o]).collect())
}

/// StreamOutput.writeEnumSet of Metric
pub fn write_metrics(out: &mut StreamOut, metrics: &[&str]) {
    let ordinals: Vec<usize> = METRICS.iter().enumerate().filter(|(_, m)| metrics.contains(m)).map(|(i, _)| i).collect();
    out.write_vint(ordinals.len() as i32);
    for o in ordinals {
        out.write_vint(o as i32);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AllocationStatsRequest {
    pub master_node_timeout: TimeValue,
    pub master_term: i64,
    pub local: bool,
    pub metrics: Vec<&'static str>,
}

impl AllocationStatsRequest {
    /// TransportRequest (the parent task), MasterNodeRequest,
    /// MasterNodeReadRequest, then the metrics
    pub fn read(body: &[u8]) -> Result<AllocationStatsRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        if !input.read_string()?.is_empty() {
            input.read_long()?;
        }
        let master_node_timeout = read_time_value(input)?;
        let master_term = input.read_vlong()?;
        let local = input.read_bool()?;
        let metrics = read_metrics(input)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the allocation stats request has {} bytes left after its end", input.remaining())));
        }
        Ok(AllocationStatsRequest { master_node_timeout, master_term, local, metrics })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string("");
        write_time_value(&self.master_node_timeout, out);
        out.write_vlong(self.master_term);
        out.write_bool(self.local);
        write_metrics(out, &self.metrics);
    }
}

/// NodeAllocationStats
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeAllocationStats {
    pub shards: i32,
    pub undesired_shards: i32,
    pub forecasted_ingest_load: f64,
    pub forecasted_disk_usage: i64,
    pub current_disk_usage: i64,
}

/// ByteSizeValue: bytes and the ordinal of its desired ByteSizeUnit
/// (BYTES 0, KB 1, MB 2, GB 3, TB 4, PB 5)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ByteSize {
    pub bytes: i64,
    pub unit: usize,
}

/// RelativeByteSizeValue: a ratio (percent) or an absolute size
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RelativeByteSize {
    Percent(f64),
    Absolute(ByteSize),
}

/// One DiskThresholdSettings stage: its watermark and max headroom
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    pub watermark: RelativeByteSize,
    pub max_headroom: ByteSize,
}

/// DiskThresholdSettings' watermarks: low, high, flood stage, frozen
/// flood stage
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiskThresholds {
    pub low: Stage,
    pub high: Stage,
    pub flood_stage: Stage,
    pub frozen_flood_stage: Stage,
}

fn write_stage(out: &mut StreamOut, stage: &Stage, version: TransportVersion) {
    match stage.watermark {
        RelativeByteSize::Absolute(b) => {
            out.write_bool(true);
            write_byte_size_value(out, b.bytes, b.unit, version);
        }
        RelativeByteSize::Percent(p) => {
            out.write_bool(false);
            out.write_double(p);
        }
    }
    write_byte_size_value(out, stage.max_headroom.bytes, stage.max_headroom.unit, version);
}

/// Response.writeTo: the nodes' allocation stats, the disk threshold
/// settings when `fs` was asked for
pub fn write_response(
    out: &mut StreamOut,
    stats: &[(String, NodeAllocationStats)],
    thresholds: Option<&DiskThresholds>,
    version: TransportVersion,
) {
    out.write_vint(stats.len() as i32);
    for (node, s) in stats {
        out.write_string(node);
        out.write_vint(s.shards);
        out.write_vint(s.undesired_shards);
        out.write_double(s.forecasted_ingest_load);
        out.write_vlong(s.forecasted_disk_usage);
        out.write_vlong(s.current_disk_usage);
    }
    match thresholds {
        Some(t) => {
            out.write_bool(true);
            for stage in [&t.low, &t.high, &t.flood_stage, &t.frozen_flood_stage] {
                write_stage(out, stage, version);
            }
        }
        None => out.write_bool(false),
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_allocation_stats_request_reads_back() {
        let request = AllocationStatsRequest {
            master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            master_term: 2,
            local: false,
            metrics: vec!["fs", "allocations"],
        };
        let mut out = StreamOut::new();
        request.write(&mut out);
        let bytes = out.into_bytes();
        assert_eq!(AllocationStatsRequest::read(&bytes).unwrap(), request);
    }

    #[test]
    fn a_response_without_thresholds_ends_with_false() {
        let mut out = StreamOut::new();
        let stats = NodeAllocationStats {
            shards: 3,
            undesired_shards: 0,
            forecasted_ingest_load: 0.0,
            forecasted_disk_usage: 100,
            current_disk_usage: 100,
        };
        write_response(&mut out, &[("n1".into(), stats)], None, TransportVersion::current());
        let bytes = out.into_bytes();
        // count 1, "n1", 3, 0, 0.0 (8 bytes), 100, 100, false
        assert_eq!(bytes.len(), 1 + 3 + 1 + 1 + 8 + 1 + 1 + 1);
        assert_eq!(*bytes.last().unwrap(), 0);
    }
}
