// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/action/admin/cluster/stats/):
//   TransportClusterStatsAction.java (TYPE, ClusterStatsNodeRequest)
//   ClusterStatsNodeResponse.java (StreamInput constructor, writeTo,
//     PROJECT_ROUTING_USAGE_STATS)
//   SearchUsageStats.java (StreamInput constructor, writeTo,
//     EXTENDED_SEARCH_USAGE_TELEMETRY), ExtendedSearchUsageStats.java,
//   ExtendedSearchUsageLongCounter.java (NAME, StreamInput constructor,
//     writeTo)
//   RepositoryUsageStats.java (readFrom, writeTo)
//   CCSTelemetrySnapshot.java (StreamInput constructors, writeTo,
//     PerClusterCCSTelemetry)
//   LongMetric.java (LongMetricValue.fromStream, writeTo)
//   ProjectRoutingUsageSnapshot.java (StreamInput constructor, writeTo)
//
// What a node answers to the cluster statistics' node level request
// (`cluster:monitor/stats[n]`): its node info and statistics, its started
// shards' statistics and its usage telemetry. The latency histograms of
// the cross-cluster search telemetry travel as HdrHistogram's compressed
// encoding; they are kept here as the bytes read, so what is read writes
// back unchanged.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::node_info::NodeInfo;
use crate::node_stats_answer::{read_shard_stats, write_shard_stats_with_routing, NodeStatsAnswer, WireShardStats};
use crate::remote_cluster_stats::HealthStatus;
use crate::version::TransportVersion;

/// TransportClusterStatsAction.TYPE, and its node level action
pub const ACTION_NAME: &str = "cluster:monitor/stats";
pub const NODE_ACTION_NAME: &str = "cluster:monitor/stats[n]";

/// ExtendedSearchUsageLongCounter.NAME
const LONG_COUNTER: &str = "extended_search_usage_long_counter";

fn supports(version: TransportVersion, name: &str) -> bool {
    version.supports(TransportVersion::from_name(name))
}

/// ClusterStatsNodeRequest: the parent task only
pub fn read_request(body: &[u8]) -> Result<()> {
    let mut input = StreamIn::new(body);
    if !input.read_string()?.is_empty() {
        input.read_long()?;
    }
    if input.remaining() > 0 {
        return Err(StreamError(format!("the cluster stats node request has {} bytes left after its end", input.remaining())));
    }
    Ok(())
}

/// ClusterStatsNodeRequest.writeTo, with no parent task
pub fn write_request(out: &mut StreamOut) {
    out.write_string("");
}

/// StreamInput.readMap(StreamInput::readLong) of String keys
fn read_long_map(input: &mut StreamIn<'_>) -> Result<Vec<(String, i64)>> {
    let n = input.read_count()?;
    (0..n).map(|_| Ok((input.read_string()?, input.read_long()?))).collect()
}

fn write_long_map(out: &mut StreamOut, map: &[(String, i64)]) {
    out.write_vint(map.len() as i32);
    for (k, v) in map {
        out.write_string(k);
        out.write_long(*v);
    }
}

fn read_map<T>(input: &mut StreamIn<'_>, mut read: impl FnMut(&mut StreamIn<'_>) -> Result<T>) -> Result<Vec<(String, T)>> {
    let n = input.read_count()?;
    (0..n).map(|_| Ok((input.read_string()?, read(input)?))).collect()
}

fn write_map<T>(out: &mut StreamOut, map: &[(String, T)], mut write: impl FnMut(&mut StreamOut, &T)) {
    out.write_vint(map.len() as i32);
    for (k, v) in map {
        out.write_string(k);
        write(out, v);
    }
}

/// SearchUsageStats; the maps in the order read
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchUsage {
    pub queries: Vec<(String, i64)>,
    pub sections: Vec<(String, i64)>,
    pub total_search_count: i64,
    pub rescorers: Vec<(String, i64)>,
    pub retrievers: Vec<(String, i64)>,
    /// ExtendedSearchUsageStats: by category, by name, the
    /// ExtendedSearchUsageLongCounter's values
    pub extended: Vec<(String, Vec<(String, Vec<(String, i64)>)>)>,
}

impl SearchUsage {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchUsage> {
        let queries = read_long_map(input)?;
        let sections = read_long_map(input)?;
        let total_search_count = input.read_vlong()?;
        let rescorers = read_long_map(input)?;
        let retrievers = read_long_map(input)?;
        let extended = if supports(version, "extended_search_usage_telemetry") {
            read_map(input, |i| {
                read_map(i, |i| {
                    // readNamedWriteable(ExtendedSearchUsageMetric.class)
                    let name = i.read_string()?;
                    if name != LONG_COUNTER {
                        return Err(StreamError(format!(
                            "Unknown NamedWriteable [org.elasticsearch.action.admin.cluster.stats.ExtendedSearchUsageMetric][{name}]"
                        )));
                    }
                    read_long_map(i)
                })
            })?
        } else {
            Vec::new()
        };
        Ok(SearchUsage { queries, sections, total_search_count, rescorers, retrievers, extended })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_long_map(out, &self.queries);
        write_long_map(out, &self.sections);
        out.write_vlong(self.total_search_count);
        write_long_map(out, &self.rescorers);
        write_long_map(out, &self.retrievers);
        if supports(version, "extended_search_usage_telemetry") {
            write_map(out, &self.extended, |out, names| {
                write_map(out, names, |out, values| {
                    out.write_string(LONG_COUNTER);
                    write_long_map(out, values);
                });
            });
        }
    }
}

/// LongMetric.LongMetricValue: HdrHistogram's compressed encoding of the
/// values, as the bytes read or written
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LongMetricBytes(pub Vec<u8>);

impl LongMetricBytes {
    fn read(input: &mut StreamIn<'_>) -> Result<LongMetricBytes> {
        Ok(LongMetricBytes(input.read_byte_array()?))
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.0.len() as i32);
        out.write_bytes(&self.0);
    }

    /// LongMetricValue.fromStream: the histogram decoded (a highest
    /// trackable value of at least 1) and set to auto-resize
    pub fn histogram(&self) -> Result<core_codec_lucene::hdr_histogram::Histogram> {
        let mut h = core_codec_lucene::hdr_histogram::Histogram::decode_from_compressed_byte_buffer(&self.0, 1, |b| {
            miniz_oxide::inflate::decompress_to_vec_zlib(b).map_err(|e| format!("{e:?}"))
        })
        .map_err(|e| StreamError(e.to_string()))?;
        h.set_auto_resize(true);
        Ok(h)
    }

    /// LongMetricValue.writeTo of a histogram: its compressed encoding
    /// (java.util.zip.Deflater at its default level; the zlib stream need
    /// not match Java's, only inflate to the same)
    pub fn of(h: &core_codec_lucene::hdr_histogram::Histogram) -> Result<LongMetricBytes> {
        h.encode_into_compressed_byte_buffer(|b| miniz_oxide::deflate::compress_to_vec_zlib(b, 6))
            .map(LongMetricBytes)
            .map_err(|e| StreamError(e.to_string()))
    }
}

/// CCSTelemetrySnapshot.PerClusterCCSTelemetry
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PerClusterTelemetry {
    pub count: i64,
    pub skipped_count: i64,
    pub took: LongMetricBytes,
}

/// CCSTelemetrySnapshot; the maps in the order read
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CcsTelemetry {
    pub total_count: i64,
    pub success_count: i64,
    pub failure_reasons: Vec<(String, i64)>,
    pub took: LongMetricBytes,
    pub took_mrt_true: LongMetricBytes,
    pub took_mrt_false: LongMetricBytes,
    pub remotes_per_search_max: i64,
    pub remotes_per_search_avg: f64,
    pub skipped_remotes: i64,
    pub feature_counts: Vec<(String, i64)>,
    pub client_counts: Vec<(String, i64)>,
    pub by_remote_cluster: Vec<(String, PerClusterTelemetry)>,
}

impl CcsTelemetry {
    pub fn read(input: &mut StreamIn<'_>) -> Result<CcsTelemetry> {
        Ok(CcsTelemetry {
            total_count: input.read_vlong()?,
            success_count: input.read_vlong()?,
            failure_reasons: read_long_map(input)?,
            took: LongMetricBytes::read(input)?,
            took_mrt_true: LongMetricBytes::read(input)?,
            took_mrt_false: LongMetricBytes::read(input)?,
            remotes_per_search_max: input.read_vlong()?,
            remotes_per_search_avg: input.read_double()?,
            skipped_remotes: input.read_vlong()?,
            feature_counts: read_long_map(input)?,
            client_counts: read_long_map(input)?,
            by_remote_cluster: read_map(input, |i| {
                Ok(PerClusterTelemetry {
                    count: i.read_vlong()?,
                    skipped_count: i.read_vlong()?,
                    took: LongMetricBytes::read(i)?,
                })
            })?,
        })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_vlong(self.total_count);
        out.write_vlong(self.success_count);
        write_long_map(out, &self.failure_reasons);
        self.took.write(out);
        self.took_mrt_true.write(out);
        self.took_mrt_false.write(out);
        out.write_vlong(self.remotes_per_search_max);
        out.write_double(self.remotes_per_search_avg);
        out.write_vlong(self.skipped_remotes);
        write_long_map(out, &self.feature_counts);
        write_long_map(out, &self.client_counts);
        write_map(out, &self.by_remote_cluster, |out, c| {
            out.write_vlong(c.count);
            out.write_vlong(c.skipped_count);
            c.took.write(out);
        });
    }
}

/// ClusterStatsNodeResponse
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterStatsNodeResponse {
    pub node: DiscoveryNode,
    /// the elected master's only
    pub cluster_status: Option<HealthStatus>,
    pub node_info: NodeInfo,
    pub node_stats: NodeStatsAnswer,
    pub shards_stats: Vec<WireShardStats>,
    pub search_usage: SearchUsage,
    /// RepositoryUsageStats: by repository type, each feature's count
    pub repository_usage: Vec<(String, Vec<(String, i64)>)>,
    pub search_ccs: CcsTelemetry,
    pub esql_ccs: CcsTelemetry,
    /// ProjectRoutingUsageSnapshot's fifteen counts in wire order (zero
    /// from a node too old to send them)
    pub project_routing_usage: [i64; 15],
}

impl ClusterStatsNodeResponse {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<ClusterStatsNodeResponse> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let node = DiscoveryNode::read(input)?;
        let cluster_status = if input.read_bool()? { Some(HealthStatus::read(input)?) } else { None };
        let node_info = NodeInfo::read_from(input)?;
        let node_stats = NodeStatsAnswer::read_from(input, version)?;
        let n = input.read_count()?;
        let shards_stats = (0..n).map(|_| read_shard_stats(input, version)).collect::<Result<Vec<_>>>()?;
        let search_usage = SearchUsage::read(input, version)?;
        let repository_usage = read_map(input, |i| {
            let n = i.read_count()?;
            (0..n).map(|_| Ok((i.read_string()?, i.read_vlong()?))).collect()
        })?;
        let search_ccs = CcsTelemetry::read(input)?;
        let esql_ccs = CcsTelemetry::read(input)?;
        let mut project_routing_usage = [0i64; 15];
        if supports(version, "project_routing_usage_stats") {
            for v in &mut project_routing_usage {
                *v = input.read_vlong()?;
            }
        }
        if input.remaining() > 0 {
            return Err(StreamError(format!(
                "the cluster statistics of [{}] have {} bytes left after their end",
                node.name,
                input.remaining()
            )));
        }
        Ok(ClusterStatsNodeResponse {
            node,
            cluster_status,
            node_info,
            node_stats,
            shards_stats,
            search_usage,
            repository_usage,
            search_ccs,
            esql_ccs,
            project_routing_usage,
        })
    }

    /// ClusterStatsNodeResponse.writeTo; a shard routing this version
    /// cannot carry fails
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        // the parts that may fail, written ahead
        let mut stats = StreamOut::new();
        self.node_stats.write(&mut stats, version)?;
        let mut shards = StreamOut::new();
        shards.write_vint(self.shards_stats.len() as i32);
        for s in &self.shards_stats {
            write_shard_stats_with_routing(&mut shards, s, version)?;
        }
        self.node.write_to(out);
        match self.cluster_status {
            Some(status) => {
                out.write_bool(true);
                status.write(out);
            }
            None => out.write_bool(false),
        }
        self.node_info.write(out);
        out.write_bytes(&stats.into_bytes());
        out.write_bytes(&shards.into_bytes());
        self.search_usage.write(out, version);
        write_map(out, &self.repository_usage, |out, features| {
            out.write_vint(features.len() as i32);
            for (k, v) in features {
                out.write_string(k);
                out.write_vlong(*v);
            }
        });
        self.search_ccs.write(out);
        self.esql_ccs.write(out);
        if supports(version, "project_routing_usage_stats") {
            for v in self.project_routing_usage {
                out.write_vlong(v);
            }
        }
        Ok(())
    }
}



#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // The node level request of an Elasticsearch 9.6.0 node's
    // GET /_cluster/stats, and another 9.6.0 node's answer to it after two
    // cross-cluster searches (one with minimized round trips). The answer
    // was read, stripped of the host's own details (settings, JVM
    // arguments and properties, paths), node attributes, extension names,
    // modules and pipelines, and written back with this module.
    #[test]
    fn a_cluster_stats_node_request_reads() {
        read_request(include_bytes!("../testdata/cluster_stats_node_request.bin")).unwrap();
        let mut out = StreamOut::new();
        write_request(&mut out);
        read_request(&out.into_bytes()).unwrap();
    }

    #[test]
    fn a_node_s_cluster_statistics_read_and_write_back() {
        let bytes = include_bytes!("../testdata/cluster_stats_node_response.bin");
        let version = TransportVersion::current();
        let r = ClusterStatsNodeResponse::read(bytes, version).unwrap();
        assert_eq!(r.node.name, "yaml-node");
        assert_eq!(r.node_info.node.id, r.node.id);
        assert_eq!(r.cluster_status, Some(HealthStatus::Yellow));
        assert_eq!(r.shards_stats.len(), 21);
        assert!(r.node_info.jvm.is_some() && r.node_stats.jvm.is_some());
        assert_eq!(r.node_stats.ingest.as_ref().map(|i| i.pipelines.len()), Some(5));
        let ccs = &r.search_ccs;
        assert_eq!((ccs.total_count, ccs.success_count, ccs.skipped_remotes), (2, 2, 1));
        assert_eq!(ccs.feature_counts, [("mrt_on".to_string(), 1)]);
        // the took figures, histograms of millis
        let took = ccs.took.histogram().unwrap();
        assert_eq!((took.total_count(), took.max_value()), (2, 47));
        let mrt = ccs.took_mrt_true.histogram().unwrap();
        assert_eq!((mrt.total_count(), mrt.max_value()), (1, 9));
        let clusters: Vec<(&str, i64, i64)> =
            ccs.by_remote_cluster.iter().map(|(c, t)| (c.as_str(), t.count, t.skipped_count)).collect();
        assert_eq!(clusters, [("", 1, 0), ("cz", 1, 1)]);
        assert_eq!(r.esql_ccs.total_count, 0);
        assert_eq!(r.project_routing_usage, [0; 15]);
        // a histogram written again reads the same
        let again = LongMetricBytes::of(&took).unwrap().histogram().unwrap();
        assert_eq!((again.total_count(), again.max_value()), (2, 47));
        let mut out = StreamOut::new();
        r.write(&mut out, version).unwrap();
        assert_eq!(out.into_bytes(), bytes);
    }
}
