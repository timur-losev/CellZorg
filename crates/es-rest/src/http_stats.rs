// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   http/HttpStats.java (the record, ClientStats, toXContentChunked)
//   http/HttpClientStatsTracker.java (the open and the closed channels' stats)
//   http/HttpRouteStats.java (toXContent, histogramToXContent)
//   http/HttpRouteStatsTracker.java (the size histograms)
//   common/metrics/ExponentialBucketHistogram.java, common/network/HandlingTimeTracker.java
//   http/HttpTransportSettings.java (http.client_stats.closed_channels.max_count
//     and max_age, their defaults)
//   http/AbstractHttpServerTransport.java (stats: the channels open and accepted)
//   rest/RestController.java (getStats: the routes that saw a request,
//     sorted by path; ResourceHandlingHttpChannel.sendResponse)
//   action/ActionModule.java (initRestHandlers: the handlers' registration order), the
//     routes() of the Rest*Action handlers it and the modules' plugins register (the
//     path each route's statistics are kept under)
//
// The HTTP statistics of the node: the connections open and accepted so
// far, a record of each client connection (kept five minutes after it
// closes, ten thousand at most), and per route the requests' and the
// responses' counts, sizes and size histograms and the responses'
// handling times.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use es_index::stats::XContentBuilder;

/// HttpTransportSettings.SETTING_HTTP_CLIENT_STATS_MAX_CLOSED_CHANNEL_COUNT's default
const MAX_CLOSED_CHANNEL_COUNT: usize = 10_000;
/// SETTING_HTTP_CLIENT_STATS_MAX_CLOSED_CHANNEL_AGE's default: 5m
const MAX_CLOSED_CHANNEL_AGE_MILLIS: i64 = 5 * 60 * 1000;
/// ClientStats.NOT_CLOSED
const NOT_CLOSED: i64 = -1;

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// HttpStats.ClientStats
#[derive(Clone, Debug, PartialEq)]
pub struct ClientStats {
    pub id: i32,
    pub agent: Option<String>,
    pub local_address: Option<String>,
    pub remote_address: Option<String>,
    pub last_uri: Option<String>,
    pub forwarded_for: Option<String>,
    pub opaque_id: Option<String>,
    pub opened_time_millis: i64,
    pub closed_time_millis: i64,
    pub last_request_time_millis: i64,
    pub request_count: i64,
    pub request_size_bytes: i64,
}

impl ClientStats {
    pub(crate) fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.start_object(None);
        b.field_i64("id", i64::from(self.id));
        for (name, value) in [
            ("agent", &self.agent),
            ("local_address", &self.local_address),
            ("remote_address", &self.remote_address),
            ("last_uri", &self.last_uri),
            ("x_forwarded_for", &self.forwarded_for),
            ("x_opaque_id", &self.opaque_id),
        ] {
            if let Some(v) = value {
                b.field_str(name, v);
            }
        }
        crate::recovery::timestamp_fields(b, "opened_time_millis", "opened_time", self.opened_time_millis);
        if self.closed_time_millis != NOT_CLOSED {
            crate::recovery::timestamp_fields(b, "closed_time_millis", "closed_time", self.closed_time_millis);
        }
        crate::recovery::timestamp_fields(b, "last_request_time_millis", "last_request_time", self.last_request_time_millis);
        b.field_i64("request_count", self.request_count);
        b.field_i64("request_size_bytes", self.request_size_bytes);
        b.end_object();
    }
}

/// What a request tells of its client (HttpClientStatsTracker's
/// ClientStatsBuilder.update reads it).
pub struct RequestSeen<'a> {
    pub headers: &'a [(String, String)],
    pub uri: &'a str,
    pub body_len: i64,
}

impl RequestSeen<'_> {
    /// getFirstValueForHeader: the first value of a header, its name in
    /// any case
    fn first(&self, name: &str) -> Option<String> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
    }
}

/// HttpRouteStatsTracker.bucket / ExponentialBucketHistogram.getBucket:
/// zero and below in the first bucket, then one per power of two, the
/// last from 2^(count-2) up.
fn bucket(value: i64, bucket_count: usize) -> usize {
    let last_lower_bound = 1i64 << (bucket_count - 2);
    if value <= 0 {
        0
    } else if value >= last_lower_bound {
        bucket_count - 1
    } else {
        (64 - value.leading_zeros()) as usize
    }
}

/// HttpRouteStatsTracker's buckets: 2^0 .. 2^30, and one above
const SIZE_BUCKETS: usize = 32;
/// HandlingTimeTracker.BUCKET_COUNT
const TIME_BUCKETS: usize = 18;

/// One direction of a route's traffic (HttpRouteStatsTracker.StatsTracker).
#[derive(Debug)]
struct SizeTracker {
    count: i64,
    total: i64,
    histogram: [i64; SIZE_BUCKETS],
}

impl Default for SizeTracker {
    fn default() -> Self {
        SizeTracker { count: 0, total: 0, histogram: [0; SIZE_BUCKETS] }
    }
}

impl SizeTracker {
    fn add(&mut self, length: i64) {
        self.count += 1;
        self.total += length;
        // a length past Integer.MAX_VALUE counts as that
        self.histogram[bucket(length.min(i32::MAX as i64), SIZE_BUCKETS)] += 1;
    }
}

/// HttpRouteStatsTracker
#[derive(Debug, Default)]
struct RouteTracker {
    requests: SizeTracker,
    responses: SizeTracker,
    response_times: [i64; TIME_BUCKETS],
}

/// HttpRouteStats.histogramToXContent: from the first bucket with a count
/// to the last, each with its bounds (`ge` from the second bucket, `lt`
/// before the last).
pub(crate) fn histogram_to_xcontent(b: &mut XContentBuilder, name: &str, unit: &str, human: &dyn Fn(i64) -> String, histogram: &[i64]) {
    b.start_array(name);
    let mut first = 0;
    let mut remaining = 0i64;
    for (i, count) in histogram.iter().enumerate() {
        if remaining == 0 {
            first = i;
        }
        remaining += count;
    }
    let bounds = histogram.len() - 1;
    let mut i = first;
    while i < histogram.len() && remaining > 0 {
        b.start_object(None);
        if i > 0 {
            let bound = 1i64 << (i - 1);
            if b.human_readable() {
                b.field_str("ge", &human(bound));
            }
            b.field_i64(&format!("ge_{unit}"), bound);
        }
        if i < bounds {
            let bound = 1i64 << i;
            if b.human_readable() {
                b.field_str("lt", &human(bound));
            }
            b.field_i64(&format!("lt_{unit}"), bound);
        }
        b.field_i64("count", histogram[i]);
        b.end_object();
        remaining -= histogram[i];
        i += 1;
    }
    b.end_array();
}

impl RouteTracker {
    /// HttpRouteStats.toXContent
    fn to_xcontent(&self, b: &mut XContentBuilder) {
        route_xcontent(
            b,
            (self.requests.count, self.requests.total, &self.requests.histogram),
            (self.responses.count, self.responses.total, &self.responses.histogram),
            &self.response_times,
        );
    }
}

/// HttpRouteStats.toXContent: the requests' and the responses' count,
/// total size and size histogram, then the handling times
pub(crate) fn route_xcontent(b: &mut XContentBuilder, requests: (i64, i64, &[i64]), responses: (i64, i64, &[i64]), times: &[i64]) {
    let bytes = |v: i64| es_index::byte_size::ByteSizeValue::of_bytes(v).to_java_string();
    let millis = |v: i64| es_index::settings::human_readable_time(v, 1_000_000);
    b.start_object(None);
    b.start_object(Some("requests"));
    b.field_i64("count", requests.0);
    b.human_readable_bytes("total_size_in_bytes", "total_size", requests.1);
    histogram_to_xcontent(b, "size_histogram", "bytes", &bytes, requests.2);
    b.end_object();
    b.start_object(Some("responses"));
    b.field_i64("count", responses.0);
    b.human_readable_bytes("total_size_in_bytes", "total_size", responses.1);
    histogram_to_xcontent(b, "size_histogram", "bytes", &bytes, responses.2);
    histogram_to_xcontent(b, "handling_time_histogram", "millis", &millis, times);
    b.end_object();
    b.end_object();
}

/// HttpStats.toXContentChunked of a node's answer: its routes as the
/// HashMap read from the wire iterates them
pub(crate) fn http_section_xcontent(b: &mut XContentBuilder, h: &es_transport::node_stats_answer::HttpSection) {
    b.start_object(Some("http"));
    b.field_i64("current_open", h.server_open);
    b.field_i64("total_opened", h.total_open);
    b.start_array("clients");
    for c in &h.clients {
        ClientStats {
            id: c.id,
            agent: c.agent.clone(),
            local_address: c.local_address.clone(),
            remote_address: c.remote_address.clone(),
            last_uri: c.last_uri.clone(),
            forwarded_for: c.forwarded_for.clone(),
            opaque_id: c.opaque_id.clone(),
            opened_time_millis: c.opened_time_millis,
            closed_time_millis: c.closed_time_millis,
            last_request_time_millis: c.last_request_time_millis,
            request_count: c.request_count,
            request_size_bytes: c.request_size_bytes,
        }
        .to_xcontent(b);
    }
    b.end_array();
    b.start_object(Some("routes"));
    let names: Vec<&str> = h.routes.iter().map(|(name, _)| name.as_str()).collect();
    for i in crate::ccs::sized_map_order(&names) {
        let (name, r) = &h.routes[i];
        b.field_name(name);
        route_xcontent(
            b,
            (r.request_count, r.total_request_size, &r.request_size_histogram),
            (r.response_count, r.total_response_size, &r.response_size_histogram),
            &r.response_time_histogram,
        );
    }
    b.end_object();
    b.end_object();
}

/// A request on its route, from the moment its response channel was made
/// (MethodHandlers' path, the request's content length, the start time).
#[derive(Debug, Clone, Copy)]
pub struct RouteStart {
    path: &'static str,
    request_length: i64,
    start: std::time::Instant,
}

impl RouteStart {
    pub fn now(path: &'static str, request_length: i64) -> RouteStart {
        RouteStart { path, request_length, start: std::time::Instant::now() }
    }
}

/// The routes whose statistics Elasticsearch keeps under a path other than
/// the REST specification's: a route's statistics belong to the handlers
/// of its node of the path trie (MethodHandlers), named by the path the
/// first handler registered there gave (RestController.registerHandlerNoWrap,
/// in the order of ActionModule.initRestHandlers, then the modules'
/// plugins). Those paths name their wildcards as the handler does, and a
/// few lack the leading slash or end with one.
const ROUTE_KEYS: &[(&str, &str)] = &[
    ("/_cat/aliases/{name}", "/_cat/aliases/{alias}"),
    ("/_cat/allocation/{node_id}", "/_cat/allocation/{nodes}"),
    ("/_cluster/state/{metric}/{index}", "/_cluster/state/{metric}/{indices}"),
    ("/_cluster/stats/nodes/{node_id}", "/_cluster/stats/nodes/{nodeId}"),
    ("/_health_report/{feature}", "/_health_report/{indicator}"),
    ("/_internal/desired_balance", "_internal/desired_balance"),
    ("/_internal/desired_nodes", "_internal/desired_nodes"),
    ("/_internal/desired_nodes/_latest", "_internal/desired_nodes/_latest"),
    ("/_internal/desired_nodes/{history_id}/{version}", "_internal/desired_nodes/{history_id}/{version}"),
    ("/_nodes/{metric}", "/_nodes/{nodeId}"),
    ("/_nodes/{node_id}", "/_nodes/{nodeId}"),
    ("/_nodes/{node_id}/hot_threads", "/_nodes/{nodeId}/hot_threads"),
    ("/_nodes/{node_id}/reload_secure_settings", "/_nodes/{nodeId}/reload_secure_settings"),
    ("/_nodes/{node_id}/stats", "/_nodes/{nodeId}/stats"),
    ("/_nodes/{node_id}/stats/{metric}", "/_nodes/{nodeId}/stats/{metric}"),
    ("/_nodes/{node_id}/stats/{metric}/{index_metric}", "/_nodes/{nodeId}/stats/{metric}/{index_metric}"),
    ("/_nodes/{node_id}/usage", "/_nodes/{nodeId}/usage"),
    ("/_nodes/{node_id}/usage/{metric}", "/_nodes/{nodeId}/usage/{metric}"),
    ("/_nodes/{node_id}/{metric}", "/_nodes/{nodeId}/{metrics}"),
    ("/_remote/info", "_remote/info"),
    ("/_synonyms/{id}", "/_synonyms/{synonymsSet}"),
    ("/_synonyms/{set_id}/{rule_id}", "/_synonyms/{synonymsSet}/{synonymRuleId}"),
    ("/{alias}/_rollover", "/{index}/_rollover"),
    ("/{alias}/_rollover/{new_index}", "/{index}/_rollover/{new_index}"),
    ("/{index}/_knn_search", "{index}/_knn_search"),
    ("/{index}/_mapping", "/{index}/_mapping/"),
    ("/{index}/_mappings", "/{index}/_mappings/"),
];

/// MethodHandlers.getPath() of the handlers serving a specification route
fn route_key(path: &'static str) -> &'static str {
    ROUTE_KEYS.iter().find(|(spec, _)| *spec == path).map_or(path, |(_, key)| key)
}

/// HttpClientStatsTracker.ClientStatsBuilder of an open channel
#[derive(Debug)]
struct OpenClient {
    channel: u64,
    stats: ClientStats,
}

/// The HTTP statistics of the node.
#[derive(Debug, Default)]
pub struct HttpStatsTracker {
    next_channel: AtomicU64,
    accepted: AtomicI64,
    /// the open channels, in the order they were accepted
    open: Mutex<Vec<OpenClient>>,
    /// the closed channels' stats, oldest first
    closed: Mutex<VecDeque<ClientStats>>,
    /// MethodHandlers' stats by route path
    routes: Mutex<BTreeMap<&'static str, RouteTracker>>,
}

static TRACKER: OnceLock<HttpStatsTracker> = OnceLock::new();

/// The node's HTTP statistics (one HTTP server per process).
pub fn tracker() -> &'static HttpStatsTracker {
    TRACKER.get_or_init(HttpStatsTracker::default)
}

/// java.lang.System.identityHashCode stands for a channel's identity in
/// Elasticsearch: an arbitrary positive int. Here the channel's sequence
/// number, scrambled so ids do not read as a count.
fn channel_id(channel: u64) -> i32 {
    let mut x = channel.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) as i32) & i32::MAX
}

impl HttpStatsTracker {
    /// A channel accepted (AbstractHttpServerTransport.serverAcceptedChannel,
    /// HttpClientStatsTracker.addClientStats): returns its handle.
    pub fn opened(&self, remote_address: Option<String>) -> u64 {
        let channel = self.next_channel.fetch_add(1, Ordering::SeqCst);
        self.accepted.fetch_add(1, Ordering::SeqCst);
        self.open.lock().unwrap().push(OpenClient {
            channel,
            stats: ClientStats {
                id: channel_id(channel),
                agent: None,
                local_address: None,
                remote_address,
                last_uri: None,
                forwarded_for: None,
                opaque_id: None,
                opened_time_millis: now_millis(),
                closed_time_millis: NOT_CLOSED,
                last_request_time_millis: -1,
                request_count: 0,
                request_size_bytes: 0,
            },
        });
        channel
    }

    /// ClientStatsBuilder.update: a request read on the channel.
    pub fn request(&self, channel: u64, local_address: Option<String>, request: &RequestSeen<'_>) {
        let mut open = self.open.lock().unwrap();
        let Some(c) = open.iter_mut().find(|c| c.channel == channel) else {
            return;
        };
        let s = &mut c.stats;
        if s.agent.is_none() {
            s.agent = request.first("x-elastic-product-origin").or_else(|| request.first("User-Agent"));
        }
        if s.local_address.is_none() {
            s.local_address = local_address;
        }
        if s.forwarded_for.is_none() {
            s.forwarded_for = request.first("x-forwarded-for");
        }
        if s.opaque_id.is_none() {
            s.opaque_id = request.first("x-opaque-id");
        }
        s.last_request_time_millis = now_millis();
        s.last_uri = Some(request.uri.to_string());
        s.request_count += 1;
        s.request_size_bytes += request.body_len;
    }

    /// The channel closed: its stats join the closed channels'
    /// (addClosedChannelStats: the oldest give way past the maximum).
    pub fn closed(&self, channel: u64) {
        let removed = {
            let mut open = self.open.lock().unwrap();
            open.iter().position(|c| c.channel == channel).map(|i| open.remove(i))
        };
        if let Some(mut c) = removed {
            c.stats.closed_time_millis = now_millis();
            let mut closed = self.closed.lock().unwrap();
            if closed.len() >= MAX_CLOSED_CHANNEL_COUNT {
                closed.pop_front();
            }
            closed.push_back(c.stats);
        }
    }

    /// ResourceHandlingHttpChannel.sendResponse: a route's request and
    /// response, and how long the response took.
    pub fn route_response(&self, start: RouteStart, response_length: i64) {
        let took_millis = start.start.elapsed().as_millis() as i64;
        let mut routes = self.routes.lock().unwrap();
        let r = routes.entry(route_key(start.path)).or_default();
        r.requests.add(start.request_length);
        r.responses.add(response_length);
        r.response_times[bucket(took_millis, TIME_BUCKETS)] += 1;
    }

    /// HttpClientStatsTracker.getClientStats: the closed channels of the
    /// last five minutes, then the open ones.
    fn client_stats(&self) -> Vec<ClientStats> {
        let now = now_millis();
        let mut closed = self.closed.lock().unwrap();
        while closed.front().is_some_and(|c| now - c.closed_time_millis > MAX_CLOSED_CHANNEL_AGE_MILLIS) {
            closed.pop_front();
        }
        let mut all: Vec<ClientStats> = closed.iter().cloned().collect();
        all.extend(self.open.lock().unwrap().iter().map(|c| c.stats.clone()));
        all
    }

    /// AbstractHttpServerTransport.stats: HttpStats in its wire form, for
    /// the nodes stats this node answers to another
    pub fn wire(&self) -> es_transport::node_stats_answer::HttpSection {
        use es_transport::node_stats_answer::{HttpClient, HttpRoute, HttpSection};
        let server_open = self.open.lock().unwrap().len() as i64;
        let clients = self
            .client_stats()
            .into_iter()
            .map(|c| HttpClient {
                id: c.id,
                agent: c.agent,
                local_address: c.local_address,
                remote_address: c.remote_address,
                last_uri: c.last_uri,
                forwarded_for: c.forwarded_for,
                opaque_id: c.opaque_id,
                opened_time_millis: c.opened_time_millis,
                closed_time_millis: c.closed_time_millis,
                last_request_time_millis: c.last_request_time_millis,
                request_count: c.request_count,
                request_size_bytes: c.request_size_bytes,
            })
            .collect();
        let routes = self
            .routes
            .lock()
            .unwrap()
            .iter()
            .map(|(path, r)| {
                let route = HttpRoute {
                    request_count: r.requests.count,
                    total_request_size: r.requests.total,
                    request_size_histogram: r.requests.histogram.to_vec(),
                    response_count: r.responses.count,
                    total_response_size: r.responses.total,
                    response_size_histogram: r.responses.histogram.to_vec(),
                    response_time_histogram: r.response_times.to_vec(),
                };
                (path.to_string(), route)
            })
            .collect();
        HttpSection { server_open, total_open: self.accepted.load(Ordering::SeqCst), clients, routes }
    }

    /// HttpStats.toXContentChunked: the `http` object.
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        let current_open = self.open.lock().unwrap().len() as i64;
        b.start_object(Some("http"));
        b.field_i64("current_open", current_open);
        b.field_i64("total_opened", self.accepted.load(Ordering::SeqCst));
        b.start_array("clients");
        for c in self.client_stats() {
            c.to_xcontent(b);
        }
        b.end_array();
        b.start_object(Some("routes"));
        for (path, r) in self.routes.lock().unwrap().iter() {
            b.field_name(path);
            r.to_xcontent(b);
        }
        b.end_object();
        b.end_object();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_powers_of_two() {
        assert_eq!(bucket(0, SIZE_BUCKETS), 0);
        assert_eq!(bucket(1, SIZE_BUCKETS), 1);
        assert_eq!(bucket(2, SIZE_BUCKETS), 2);
        assert_eq!(bucket(3, SIZE_BUCKETS), 2);
        assert_eq!(bucket(1 << 30, SIZE_BUCKETS), 31);
        assert_eq!(bucket(i32::MAX as i64, SIZE_BUCKETS), 31);
        assert_eq!(bucket(1 << 16, TIME_BUCKETS), 17);
        assert_eq!(bucket((1 << 16) - 1, TIME_BUCKETS), 16);
    }

    #[test]
    fn histograms_render_from_the_first_to_the_last_count() {
        let mut t = RouteTracker::default();
        t.route_for_test(3, 40, 0);
        t.route_for_test(0, 40, 2);
        let mut b = XContentBuilder::new(false);
        t.to_xcontent(&mut b);
        assert_eq!(
            b.as_str(),
            concat!(
                r#"{"requests":{"count":2,"total_size_in_bytes":3,"size_histogram":[{"lt_bytes":1,"count":1},{"ge_bytes":1,"lt_bytes":2,"count":0},{"ge_bytes":2,"lt_bytes":4,"count":1}]},"#,
                r#""responses":{"count":2,"total_size_in_bytes":80,"size_histogram":[{"ge_bytes":32,"lt_bytes":64,"count":2}],"#,
                r#""handling_time_histogram":[{"lt_millis":1,"count":1},{"ge_millis":1,"lt_millis":2,"count":0},{"ge_millis":2,"lt_millis":4,"count":1}]}}"#
            )
        );
    }

    impl RouteTracker {
        fn route_for_test(&mut self, request: i64, response: i64, millis: i64) {
            self.requests.add(request);
            self.responses.add(response);
            self.response_times[bucket(millis, TIME_BUCKETS)] += 1;
        }
    }

    #[test]
    fn routes_are_kept_under_the_handlers_paths() {
        assert_eq!(route_key("/_nodes/{node_id}/stats/{metric}"), "/_nodes/{nodeId}/stats/{metric}");
        assert_eq!(route_key("/_internal/desired_balance"), "_internal/desired_balance");
        assert_eq!(route_key("/{index}/_mapping"), "/{index}/_mapping/");
        assert_eq!(route_key("/{index}/_doc/{id}"), "/{index}/_doc/{id}");
    }

    #[test]
    fn closed_channels_are_kept_after_the_open_ones_close() {
        let t = HttpStatsTracker::default();
        let a = t.opened(Some("127.0.0.1:5000".into()));
        let headers = vec![("User-Agent".to_string(), "curl".to_string())];
        t.request(a, Some("127.0.0.1:9200".into()), &RequestSeen { headers: &headers, uri: "/_info/http", body_len: 0 });
        let _b = t.opened(None);
        t.closed(a);
        let clients = t.client_stats();
        assert_eq!(clients.len(), 2);
        assert_eq!(clients[0].agent.as_deref(), Some("curl"));
        assert_ne!(clients[0].closed_time_millis, NOT_CLOSED);
        assert_eq!(clients[1].closed_time_millis, NOT_CLOSED);
    }
}
