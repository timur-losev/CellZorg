// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/cluster/stats/CCSUsageTelemetry.java
//   action/admin/cluster/stats/CCSUsage.java (Builder, getFailureType)
//   action/admin/cluster/stats/CCSTelemetrySnapshot.java (add, toXContent)
//   action/admin/cluster/stats/LongMetric.java
//   action/admin/cluster/stats/ClusterStatsResponse.java (the `_search`
//     snapshot the nodes' snapshots are added into)
//   action/search/TransportSearchAction.java (SearchTelemetryListener:
//     what a cross-cluster search records)
//   ExceptionsHelper.java (isRemoteUnavailableException, unwrap,
//     unwrapCorruption)
//
// The node's cross-cluster search telemetry, as `GET /_cluster/stats`
// reports it under `ccs._search`: each search that names a remote
// cluster counted once it ends, by its outcome, its took time, the
// clusters it reached or skipped, the features it used and the client
// that sent it.
//
// JVM artifact: the LongAdders, the ConcurrentHashMaps and the
// ConcurrentHistograms exist so that searches can record without a lock;
// here one mutex guards the whole record. The snapshot copies of the
// histograms are clones (adding a histogram into an empty auto-resizing
// one reads back the same figures).

use std::sync::Mutex;

use core_codec_lucene::hdr_histogram::Histogram;
use core_codec_lucene::java_hash::hash_map_order;
use es_index::errors::EsException;
use es_index::stats::XContentBuilder;
use es_transport::exception::{exception_name, FullException};

/// CCSUsageTelemetry.Result: the outcome of a search, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    RemotesUnavailable,
    Canceled,
    NotFound,
    Timeout,
    Corruption,
    Security,
    License,
    Unknown,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Success => "success",
            Outcome::RemotesUnavailable => "remotes_unavailable",
            Outcome::Canceled => "canceled",
            Outcome::NotFound => "not_found",
            Outcome::Timeout => "timeout",
            Outcome::Corruption => "corruption",
            Outcome::Security => "security",
            Outcome::License => "license",
            Outcome::Unknown => "other",
        }
    }
}

/// CCSUsageTelemetry.MRT_FEATURE
pub const MRT_FEATURE: &str = "mrt_on";
/// CCSUsageTelemetry.WILDCARD_FEATURE
pub const WILDCARD_FEATURE: &str = "wildcards";

/// CCSUsageTelemetry.KNOWN_CLIENTS
const KNOWN_CLIENTS: [&str; 12] = [
    "kibana",
    "cloud",
    "logstash",
    "beats",
    "fleet",
    "ml",
    "security",
    "observability",
    "enterprise-search",
    "elasticsearch",
    "connectors",
    "connectors-cli",
];

/// LongMetric.SIGNIFICANT_DIGITS
const SIGNIFICANT_DIGITS: i32 = 2;

/// SearchResponse.LOCAL_CLUSTER_NAME_REPRESENTATION
const LOCAL_CLUSTER_NAME: &str = "(local)";

/// CCSUsage: what one search records.
#[derive(Debug, Clone)]
pub struct Usage {
    pub took: i64,
    pub outcome: Outcome,
    /// the features it used, each once
    pub features: Vec<&'static str>,
    pub remotes_count: i64,
    /// the X-elastic-product-origin header of its task
    pub client: Option<String>,
    pub skipped_remotes: Vec<String>,
    /// each cluster that answered, with its took time
    pub per_cluster: Vec<(String, i64)>,
}

impl Usage {
    /// CCSUsage.Builder: a search of `remotes_count` remote clusters, a
    /// success until a failure is set
    pub fn new(remotes_count: usize, client: Option<String>) -> Usage {
        Usage {
            took: 0,
            outcome: Outcome::Success,
            features: Vec::new(),
            remotes_count: remotes_count as i64,
            client,
            skipped_remotes: Vec::new(),
            per_cluster: Vec::new(),
        }
    }

    pub fn set_feature(&mut self, feature: &'static str) {
        if !self.features.contains(&feature) {
            self.features.push(feature);
        }
    }

    pub fn skipped_remote(&mut self, alias: &str) {
        if !self.skipped_remotes.iter().any(|a| a == alias) {
            self.skipped_remotes.push(alias.to_string());
        }
    }

    pub fn per_cluster_usage(&mut self, alias: &str, took: Option<i64>) {
        let took = took.unwrap_or(0);
        match self.per_cluster.iter_mut().find(|(a, _)| a == alias) {
            Some(e) => e.1 = took,
            None => self.per_cluster.push((alias.to_string(), took)),
        }
    }
}

/// PerClusterCCSTelemetry
#[derive(Debug, Clone)]
struct PerCluster {
    count: i64,
    skipped: i64,
    took: Histogram,
}

impl PerCluster {
    fn new() -> PerCluster {
        PerCluster { count: 0, skipped: 0, took: metric() }
    }
}

/// LongMetric: an auto-resizing histogram at two significant digits
fn metric() -> Histogram {
    Histogram::auto_resizing(SIGNIFICANT_DIGITS).expect("a valid histogram shape")
}

/// A value outside what a histogram can hold is not recorded (a took time
/// is never negative)
fn record(h: &mut Histogram, v: i64) {
    let _ = h.record_value(v);
}

#[derive(Debug)]
struct Counters {
    total: i64,
    success: i64,
    /// the failure reasons in the order first seen
    failure_reasons: Vec<(Outcome, i64)>,
    took: Histogram,
    took_mrt_true: Histogram,
    took_mrt_false: Histogram,
    remotes_per_search: Histogram,
    skipped_remotes: i64,
    features: Vec<(String, i64)>,
    clients: Vec<(String, i64)>,
    by_cluster: Vec<(String, PerCluster)>,
}

/// CCSUsageTelemetry, with useMRT (the node's search telemetry)
#[derive(Debug)]
pub struct CcsUsageTelemetry {
    counters: Mutex<Counters>,
}

impl Default for CcsUsageTelemetry {
    fn default() -> Self {
        CcsUsageTelemetry {
            counters: Mutex::new(Counters {
                total: 0,
                success: 0,
                failure_reasons: Vec::new(),
                took: metric(),
                took_mrt_true: metric(),
                took_mrt_false: metric(),
                remotes_per_search: metric(),
                skipped_remotes: 0,
                features: Vec::new(),
                clients: Vec::new(),
                by_cluster: Vec::new(),
            }),
        }
    }
}

fn increment(map: &mut Vec<(String, i64)>, key: &str) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 += 1,
        None => map.push((key.to_string(), 1)),
    }
}

fn cluster<'a>(map: &'a mut Vec<(String, PerCluster)>, alias: &str) -> &'a mut PerCluster {
    let i = match map.iter().position(|(a, _)| a == alias) {
        Some(i) => i,
        None => {
            map.push((alias.to_string(), PerCluster::new()));
            map.len() - 1
        }
    };
    &mut map[i].1
}

impl CcsUsageTelemetry {
    /// updateUsage
    pub fn update_usage(&self, usage: &Usage) {
        let mut c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        c.total += 1;
        if usage.outcome == Outcome::Success {
            c.success += 1;
            record(&mut c.took, usage.took);
            if usage.features.contains(&MRT_FEATURE) {
                record(&mut c.took_mrt_true, usage.took);
            } else {
                record(&mut c.took_mrt_false, usage.took);
            }
            for (alias, took) in &usage.per_cluster {
                let p = cluster(&mut c.by_cluster, alias);
                p.count += 1;
                record(&mut p.took, *took);
            }
        } else {
            match c.failure_reasons.iter_mut().find(|(o, _)| *o == usage.outcome) {
                Some(e) => e.1 += 1,
                None => c.failure_reasons.push((usage.outcome, 1)),
            }
        }
        record(&mut c.remotes_per_search, usage.remotes_count);
        if !usage.skipped_remotes.is_empty() {
            c.skipped_remotes += 1;
            for alias in &usage.skipped_remotes {
                cluster(&mut c.by_cluster, alias).skipped += 1;
            }
        }
        for f in &usage.features {
            increment(&mut c.features, f);
        }
        if let Some(client) = usage.client.as_deref().filter(|c| KNOWN_CLIENTS.contains(c)) {
            increment(&mut c.clients, client);
        }
    }

    /// getCCSTelemetrySnapshot: the node's counters as a snapshot
    pub fn node_snapshot(&self) -> NodeSnapshot {
        let c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        NodeSnapshot {
            total: c.total,
            success: c.success,
            failure_reasons: c.failure_reasons.iter().map(|(o, n)| (o.name().to_string(), *n)).collect(),
            took: c.took.clone(),
            took_mrt_true: c.took_mrt_true.clone(),
            took_mrt_false: c.took_mrt_false.clone(),
            remotes_per_search_max: c.remotes_per_search.max_value(),
            remotes_per_search_avg: avg(&c.remotes_per_search) as f64,
            skipped_remotes: c.skipped_remotes,
            features: c.features.clone(),
            clients: c.clients.clone(),
            by_cluster: c.by_cluster.clone(),
        }
    }

    /// The snapshot the cluster statistics add this node's into
    /// (ClusterStatsResponse), written as toXContent writes it.
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        let mut s = Snapshot::new(true);
        s.add(&self.node_snapshot());
        s.to_xcontent(b);
    }
}

/// CCSTelemetrySnapshot of one node, as getCCSTelemetrySnapshot makes it
/// or as it is read from the node's answer
#[derive(Debug, Clone)]
pub struct NodeSnapshot {
    total: i64,
    success: i64,
    failure_reasons: Vec<(String, i64)>,
    took: Histogram,
    took_mrt_true: Histogram,
    took_mrt_false: Histogram,
    remotes_per_search_max: i64,
    remotes_per_search_avg: f64,
    skipped_remotes: i64,
    features: Vec<(String, i64)>,
    clients: Vec<(String, i64)>,
    by_cluster: Vec<(String, PerCluster)>,
}

impl NodeSnapshot {
    /// CCSTelemetrySnapshot.writeTo: the histograms in their compressed
    /// encoding, the maps in their order
    pub fn to_wire(&self) -> es_codec::stream::Result<es_transport::cluster_stats::CcsTelemetry> {
        use es_transport::cluster_stats::{CcsTelemetry, LongMetricBytes, PerClusterTelemetry};
        Ok(CcsTelemetry {
            total_count: self.total,
            success_count: self.success,
            failure_reasons: self.failure_reasons.clone(),
            took: LongMetricBytes::of(&self.took)?,
            took_mrt_true: LongMetricBytes::of(&self.took_mrt_true)?,
            took_mrt_false: LongMetricBytes::of(&self.took_mrt_false)?,
            remotes_per_search_max: self.remotes_per_search_max,
            remotes_per_search_avg: self.remotes_per_search_avg,
            skipped_remotes: self.skipped_remotes,
            feature_counts: self.features.clone(),
            client_counts: self.clients.clone(),
            by_remote_cluster: self
                .by_cluster
                .iter()
                .map(|(alias, c)| {
                    Ok((alias.clone(), PerClusterTelemetry { count: c.count, skipped_count: c.skipped, took: LongMetricBytes::of(&c.took)? }))
                })
                .collect::<es_codec::stream::Result<Vec<_>>>()?,
        })
    }

    /// CCSTelemetrySnapshot(StreamInput): the histograms decoded; the maps
    /// in the order of the HashMaps they are read into
    pub fn from_wire(w: &es_transport::cluster_stats::CcsTelemetry) -> es_codec::stream::Result<NodeSnapshot> {
        let ordered = |m: &[(String, i64)]| -> Vec<(String, i64)> {
            let names: Vec<&str> = m.iter().map(|(k, _)| k.as_str()).collect();
            crate::ccs::sized_map_order(&names).into_iter().map(|i| m[i].clone()).collect()
        };
        let names: Vec<&str> = w.by_remote_cluster.iter().map(|(k, _)| k.as_str()).collect();
        let mut by_cluster = Vec::new();
        for i in crate::ccs::sized_map_order(&names) {
            let (alias, c) = &w.by_remote_cluster[i];
            by_cluster.push((alias.clone(), PerCluster { count: c.count, skipped: c.skipped_count, took: c.took.histogram()? }));
        }
        Ok(NodeSnapshot {
            total: w.total_count,
            success: w.success_count,
            failure_reasons: ordered(&w.failure_reasons),
            took: w.took.histogram()?,
            took_mrt_true: w.took_mrt_true.histogram()?,
            took_mrt_false: w.took_mrt_false.histogram()?,
            remotes_per_search_max: w.remotes_per_search_max,
            remotes_per_search_avg: w.remotes_per_search_avg,
            skipped_remotes: w.skipped_remotes,
            features: ordered(&w.feature_counts),
            clients: ordered(&w.client_counts),
            by_cluster,
        })
    }
}

/// Map.merge(k, v, Long::sum) over a map kept as its keys in insertion
/// order
fn merge_count(map: &mut Vec<(String, i64)>, key: &str, n: i64) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 += n,
        None => map.push((key.to_string(), n)),
    }
}

/// CCSTelemetrySnapshot as ClusterStatsResponse makes it: an empty one
/// (its maps HashMaps) each node's snapshot is added into
#[derive(Debug)]
pub struct Snapshot {
    use_mrt: bool,
    total: i64,
    success: i64,
    skipped_remotes: i64,
    failure_reasons: Vec<(String, i64)>,
    features: Vec<(String, i64)>,
    clients: Vec<(String, i64)>,
    took: Histogram,
    took_mrt_true: Histogram,
    took_mrt_false: Histogram,
    remotes_per_search_max: i64,
    remotes_per_search_avg: f64,
    by_cluster: Vec<(String, PerCluster)>,
}

impl Snapshot {
    /// CCSTelemetrySnapshot(useMRT)
    pub fn new(use_mrt: bool) -> Snapshot {
        Snapshot {
            use_mrt,
            total: 0,
            success: 0,
            skipped_remotes: 0,
            failure_reasons: Vec::new(),
            features: Vec::new(),
            clients: Vec::new(),
            took: metric(),
            took_mrt_true: metric(),
            took_mrt_false: metric(),
            remotes_per_search_max: 0,
            remotes_per_search_avg: 0.0,
            by_cluster: Vec::new(),
        }
    }

    pub fn total(&self) -> i64 {
        self.total
    }

    /// add: a snapshot that counted nothing is ignored; the counts summed,
    /// the histograms added, the remotes per search averaged by weight
    pub fn add(&mut self, s: &NodeSnapshot) {
        if s.total == 0 {
            return;
        }
        let old_count = self.total;
        self.total += s.total;
        self.success += s.success;
        self.skipped_remotes += s.skipped_remotes;
        for (k, v) in &s.failure_reasons {
            merge_count(&mut self.failure_reasons, k, *v);
        }
        for (k, v) in &s.features {
            if self.use_mrt || k != MRT_FEATURE {
                merge_count(&mut self.features, k, *v);
            }
        }
        for (k, v) in &s.clients {
            merge_count(&mut self.clients, k, *v);
        }
        let _ = self.took.add(&s.took);
        if self.use_mrt {
            let _ = self.took_mrt_true.add(&s.took_mrt_true);
            let _ = self.took_mrt_false.add(&s.took_mrt_false);
        }
        self.remotes_per_search_max = self.remotes_per_search_max.max(s.remotes_per_search_max);
        if self.total > 0 && old_count > 0 {
            self.remotes_per_search_avg =
                (self.remotes_per_search_avg * old_count as f64 + s.remotes_per_search_avg * s.total as f64) / self.total as f64;
        } else {
            self.remotes_per_search_avg = s.remotes_per_search_avg;
        }
        for (alias, c) in &s.by_cluster {
            match self.by_cluster.iter_mut().find(|(a, _)| a == alias) {
                Some((_, mine)) => {
                    mine.count += c.count;
                    mine.skipped += c.skipped;
                    let _ = mine.took.add(&c.took);
                }
                None => self.by_cluster.push((alias.clone(), c.clone())),
            }
        }
    }

    /// toXContent: the maps in HashMap order, the remotes per search on
    /// average as the snapshots averaged it
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.field_i64("total", self.total);
        b.field_i64("success", self.success);
        b.field_i64("skipped", self.skipped_remotes);
        latency(b, "took", &self.took);
        if self.use_mrt {
            latency(b, "took_mrt_true", &self.took_mrt_true);
            latency(b, "took_mrt_false", &self.took_mrt_false);
        }
        b.field_i64("remotes_per_search_max", self.remotes_per_search_max);
        b.field_f64("remotes_per_search_avg", self.remotes_per_search_avg);
        counts(b, "failure_reasons", &self.failure_reasons);
        counts(b, "features", &self.features);
        counts(b, "clients", &self.clients);
        b.start_object(Some("clusters"));
        let names: Vec<&str> = self.by_cluster.iter().map(|(a, _)| a.as_str()).collect();
        for i in hash_map_order(&names) {
            let (alias, p) = &self.by_cluster[i];
            // RemoteClusterAware.LOCAL_CLUSTER_GROUP_KEY
            b.start_object(Some(if alias.is_empty() { LOCAL_CLUSTER_NAME } else { alias }));
            b.field_i64("total", p.count);
            b.field_i64("skipped", p.skipped);
            latency(b, "took", &p.took);
            b.end_object();
        }
        b.end_object();
    }
}

/// LongMetricValue.avg: the mean rounded up
fn avg(h: &Histogram) -> i64 {
    h.mean().unwrap_or(0.0).ceil() as i64
}

/// CCSTelemetrySnapshot.publishLatency
fn latency(b: &mut XContentBuilder, name: &str, h: &Histogram) {
    b.start_object(Some(name));
    b.field_i64("max", h.max_value());
    b.field_i64("avg", avg(h));
    b.field_i64("p90", h.value_at_percentile(90.0).unwrap_or(0));
    b.end_object();
}

fn counts(b: &mut XContentBuilder, name: &str, map: &[(String, i64)]) {
    b.start_object(Some(name));
    let names: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
    for i in hash_map_order(&names) {
        b.field_i64(&map[i].0, map[i].1);
    }
    b.end_object();
}

// ------------------------------------------------------------ failure types

/// One exception of a chain, as getFailureType looks at it: its type name
/// (the snake_case form of its class), its message and its causes.
struct Link<'a> {
    name: String,
    message: &'a str,
}

/// ExceptionsHelper.unwrap over classes by their type name (subclasses
/// listed with them): the first exception of the chain that is one.
fn unwrap<'a, 'b>(chain: &'b [Link<'a>], names: &[&str]) -> Option<&'b Link<'a>> {
    chain.iter().find(|l| names.contains(&l.name.as_str()))
}

/// ConnectTransportException and its subclasses, NoSuchRemoteClusterException,
/// NoSeedNodeLeftException
const REMOTE_UNAVAILABLE: [&str; 5] = [
    "connect_transport_exception",
    "node_disconnected_exception",
    "node_not_connected_exception",
    "no_such_remote_cluster_exception",
    "no_seed_node_left_exception",
];
/// IllegalStateException, IllegalArgumentException and the JDK's
/// subclasses of the latter that reach a search failure
const ILLEGAL: [&str; 3] = ["illegal_state_exception", "illegal_argument_exception", "number_format_exception"];
/// ResourceNotFoundException and its subclasses
const NOT_FOUND: [&str; 6] = [
    "resource_not_found_exception",
    "index_not_found_exception",
    "shard_not_found_exception",
    "aliases_not_found_exception",
    "retention_lease_not_found_exception",
    "no_such_remote_cluster_exception",
];
/// ExceptionsHelper.CORRUPTION_EXCEPTIONS
const CORRUPTION: [&str; 3] = ["corrupt_index_exception", "index_format_too_old_exception", "index_format_too_new_exception"];

/// CCSUsage.Builder.getFailureType over an exception's chain (already
/// unwrapped of wrappers), whether any of its causes or suppressed
/// exceptions is a corruption, and whether it is a search phase failure
/// whose shard failures all came from remote clusters.
fn failure_type(chain: &[Link<'_>], corrupted: bool, remote_phase_failure: bool) -> Outcome {
    if unwrap(chain, &REMOTE_UNAVAILABLE).is_some() {
        return Outcome::RemotesUnavailable;
    }
    if unwrap(chain, &ILLEGAL).is_some_and(|l| l.message.contains("Unable to open any connections") || l.message.contains("unknown host")) {
        return Outcome::RemotesUnavailable;
    }
    if unwrap(chain, &NOT_FOUND).is_some() {
        return Outcome::NotFound;
    }
    if unwrap(chain, &["task_cancelled_exception"]).is_some() {
        return Outcome::Canceled;
    }
    if unwrap(chain, &["search_timeout_exception"]).is_some() {
        return Outcome::Timeout;
    }
    if unwrap(chain, &["security_exception"]).is_some() {
        return Outcome::Security;
    }
    if corrupted {
        return Outcome::Corruption;
    }
    // getDetailedMessage: the message, then each cause's
    if unwrap(chain, &["status_exception"]).is_some() && chain.iter().any(|l| l.message.contains("license")) {
        return Outcome::License;
    }
    if remote_phase_failure {
        return Outcome::RemotesUnavailable;
    }
    Outcome::Unknown
}

/// The failure type of an exception this node raised.
pub fn failure_type_of_local(e: &EsException) -> Outcome {
    let mut chain = Vec::new();
    let mut cur = Some(e);
    while let Some(x) = cur {
        chain.push(Link { name: x.error_type.clone(), message: &x.reason });
        cur = x.caused_by.as_deref();
    }
    fn corrupted(e: &EsException) -> bool {
        CORRUPTION.contains(&e.error_type.as_str())
            || e.caused_by.as_deref().is_some_and(corrupted)
            || e.suppressed.iter().any(corrupted)
    }
    failure_type(&chain, corrupted(e), false)
}

/// The failure type of an exception a remote cluster sent.
pub fn failure_type_of_remote(e: &FullException) -> Outcome {
    let e = e.unwrap_cause();
    let mut chain = Vec::new();
    let mut cur = Some(e);
    while let Some(x) = cur {
        chain.push(Link { name: exception_name(&x.class), message: x.message.as_deref().unwrap_or("") });
        cur = x.cause.as_deref();
    }
    fn corrupted(e: &FullException) -> bool {
        CORRUPTION.contains(&exception_name(&e.class).as_str())
            || e.cause.as_deref().is_some_and(corrupted)
            || e.suppressed.iter().any(corrupted)
    }
    // isRemoteFailure: a shard of a cluster other than the local one
    let remote_phase_failure = e.class == "SearchPhaseExecutionException"
        && e.shard_failures
            .iter()
            .all(|f| f.shard.as_ref().is_some_and(|t| t.cluster_alias.as_deref().is_some_and(|a| !a.is_empty())));
    failure_type(&chain, corrupted(e), remote_phase_failure)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // An Elasticsearch 9.6.0 node's telemetry after two cross-cluster
    // searches (es-transport's testdata), added into an empty snapshot,
    // renders as that node's GET /_cluster/stats rendered it; added twice,
    // its counts double and its figures stay.
    #[test]
    fn a_joined_node_s_telemetry_adds_into_the_snapshot() {
        let bytes = include_bytes!("../../es-transport/testdata/cluster_stats_node_response.bin");
        let r = es_transport::cluster_stats::ClusterStatsNodeResponse::read(bytes, es_transport::version::TransportVersion::current())
            .unwrap();
        let node = NodeSnapshot::from_wire(&r.search_ccs).unwrap();
        let render = |s: &Snapshot| {
            let mut b = XContentBuilder::new(false);
            b.start_object(None);
            s.to_xcontent(&mut b);
            b.end_object();
            b.into_string()
        };
        let mut snapshot = Snapshot::new(true);
        snapshot.add(&node);
        assert_eq!(
            render(&snapshot),
            concat!(
                r#"{"total":2,"success":2,"skipped":1,"took":{"max":47,"avg":28,"p90":47},"#,
                r#""took_mrt_true":{"max":9,"avg":9,"p90":9},"took_mrt_false":{"max":47,"avg":47,"p90":47},"#,
                r#""remotes_per_search_max":1,"remotes_per_search_avg":1.0,"failure_reasons":{},"#,
                r#""features":{"mrt_on":1},"clients":{},"clusters":{"(local)":{"total":1,"skipped":0,"#,
                r#""took":{"max":46,"avg":46,"p90":46}},"cz":{"total":1,"skipped":1,"took":{"max":46,"avg":46,"p90":46}}}}"#
            )
        );
        snapshot.add(&node);
        let v: serde_json::Value = serde_json::from_str(&render(&snapshot)).unwrap();
        assert_eq!((v["total"].as_i64(), v["skipped"].as_i64()), (Some(4), Some(2)));
        assert_eq!(v["took"]["max"].as_i64(), Some(47));
        assert_eq!(v["remotes_per_search_avg"].as_f64(), Some(1.0));
        assert_eq!(v["features"]["mrt_on"].as_i64(), Some(2));
        assert_eq!(v["clusters"]["cz"]["total"].as_i64(), Some(2));
        // the ES|QL telemetry counted nothing: an empty snapshot
        let mut esql = Snapshot::new(false);
        esql.add(&NodeSnapshot::from_wire(&r.esql_ccs).unwrap());
        assert_eq!(esql.total(), 0);
    }

    #[test]
    fn searches_count_into_the_snapshot() {
        let t = CcsUsageTelemetry::default();
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        t.to_xcontent(&mut b);
        b.end_object();
        let empty = b.into_string();
        assert!(empty.contains(r#""remotes_per_search_avg":0.0"#), "{empty}");

        let mut u = Usage::new(2, Some("kibana".into()));
        u.set_feature(MRT_FEATURE);
        u.set_feature(WILDCARD_FEATURE);
        u.took = 12;
        u.per_cluster_usage("", Some(3));
        u.per_cluster_usage("r1", Some(9));
        u.skipped_remote("r2");
        t.update_usage(&u);
        let mut f = Usage::new(1, Some("curl".into()));
        f.outcome = Outcome::RemotesUnavailable;
        t.update_usage(&f);
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        t.to_xcontent(&mut b);
        b.end_object();
        let v: serde_json::Value = serde_json::from_str(&b.into_string()).unwrap();
        assert_eq!(v["total"], 2);
        assert_eq!(v["success"], 1);
        assert_eq!(v["skipped"], 1);
        assert_eq!(v["took"]["max"], 12);
        assert_eq!(v["took_mrt_false"]["max"], 0);
        assert_eq!(v["remotes_per_search_max"], 2);
        assert_eq!(v["remotes_per_search_avg"], 2.0);
        assert_eq!(v["failure_reasons"]["remotes_unavailable"], 1);
        assert_eq!(v["features"]["mrt_on"], 2 - 1);
        assert_eq!(v["clients"], serde_json::json!({"kibana": 1}));
        assert_eq!(v["clusters"]["(local)"]["total"], 1);
        assert_eq!(v["clusters"]["r2"], serde_json::json!({"total": 0, "skipped": 1, "took": {"max": 0, "avg": 0, "p90": 0}}));
    }

    #[test]
    fn failures_classify_as_elasticsearch_classifies_them() {
        let mut e = EsException::internal("x");
        e.error_type = "index_not_found_exception".into();
        assert_eq!(failure_type_of_local(&e), Outcome::NotFound);
        let mut e = EsException::illegal_argument("Unable to open any connections to remote cluster [r]");
        assert_eq!(failure_type_of_local(&e), Outcome::RemotesUnavailable);
        e.reason = "something else".into();
        assert_eq!(failure_type_of_local(&e), Outcome::Unknown);
    }
}
