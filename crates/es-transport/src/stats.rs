// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/StatsTracker.java (bytes read, messages received, bytes and
//     messages written)
//   transport/InboundPipeline.java (every byte read counts, a message when
//     its content ends; pings are not messages)
//   transport/OutboundHandler.java (internalSend: each message or bytes
//     sent, pings included, counts once written, with its handling time)
//   transport/InboundHandler.java (inboundMessage: a message's handling
//     time)
//   transport/TcpTransport.java (getStats: the accepted channels open, the
//     outbound connections)
//   common/network/NetworkService.java (the handling time tracker the HTTP
//     server and the transport share)
//   common/network/HandlingTimeTracker.java,
//   common/metrics/ExponentialBucketHistogram.java (18 buckets: below 1ms,
//     then powers of two up to 2^16 ms and above)
//   transport/TransportActionStatsTracker.java, transport/Transport.java
//     (RequestHandlers.getStats: the registered actions that saw a request
//     or a response, sorted by name)
//
// The node's transport statistics (nodes stats `transport`).
//
// JVM artifact: the LongAdder and MeanMetric counters - replaced by
// atomics.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

/// HandlingTimeTracker.BUCKET_COUNT
pub const TIME_BUCKETS: usize = 18;

/// ExponentialBucketHistogram of handling times in milliseconds.
pub struct HandlingTimeTracker {
    buckets: [AtomicI64; TIME_BUCKETS],
}

impl HandlingTimeTracker {
    const fn new() -> HandlingTimeTracker {
        HandlingTimeTracker { buckets: [const { AtomicI64::new(0) }; TIME_BUCKETS] }
    }

    /// ExponentialBucketHistogram.getBucket: 0 for values below 1, the
    /// bit length of the value, the last bucket from 2^16.
    fn bucket(millis: i64) -> usize {
        let last_lower_bound = 1i64 << (TIME_BUCKETS - 2);
        if millis <= 0 {
            0
        } else if millis >= last_lower_bound {
            TIME_BUCKETS - 1
        } else {
            (64 - millis.leading_zeros()) as usize
        }
    }

    pub fn add_observation(&self, millis: i64) {
        self.buckets[Self::bucket(millis)].fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> [i64; TIME_BUCKETS] {
        std::array::from_fn(|i| self.buckets[i].load(Ordering::Relaxed))
    }
}

/// NetworkService.getHandlingTimeTracker: the handling time of each HTTP
/// request and each inbound transport message.
pub fn network_handling_time() -> &'static HandlingTimeTracker {
    static TRACKER: HandlingTimeTracker = HandlingTimeTracker::new();
    &TRACKER
}

/// TcpTransport's outbound handling time tracker: the time each message
/// took to be written.
pub fn outbound_handling_time() -> &'static HandlingTimeTracker {
    static TRACKER: HandlingTimeTracker = HandlingTimeTracker::new();
    &TRACKER
}

pub(crate) struct Counters {
    pub server_open: AtomicI64,
    /// TcpTransport.outboundConnectionCount: every connection opened
    pub outbound_connections: AtomicI64,
    pub rx_count: AtomicI64,
    pub rx_size: AtomicI64,
    pub tx_count: AtomicI64,
    pub tx_size: AtomicI64,
}

pub(crate) static COUNTERS: Counters = Counters {
    server_open: AtomicI64::new(0),
    outbound_connections: AtomicI64::new(0),
    rx_count: AtomicI64::new(0),
    rx_size: AtomicI64::new(0),
    tx_count: AtomicI64::new(0),
    tx_size: AtomicI64::new(0),
};

/// TransportActionStatsTracker's buckets: below 8 bytes, then below
/// 8 << i, and from 1 GiB.
pub const SIZE_BUCKETS: usize = 29;

/// The upper bound of size bucket `i` (getBucketUpperBounds).
pub fn size_bucket_upper_bound(i: usize) -> i64 {
    8i64 << i
}

/// One direction of an action's traffic (TransportActionStatsTracker.StatsTracker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeStats {
    pub count: i64,
    pub total_size: i64,
    pub histogram: [i64; SIZE_BUCKETS],
}

impl Default for SizeStats {
    fn default() -> Self {
        SizeStats { count: 0, total_size: 0, histogram: [0; SIZE_BUCKETS] }
    }
}

impl SizeStats {
    fn add(&mut self, size: i32) {
        self.count += 1;
        self.total_size += i64::from(size);
        // TransportActionStatsTracker.bucket
        let b = (29 - size.leading_zeros() as i32).clamp(0, SIZE_BUCKETS as i32 - 1);
        self.histogram[b as usize] += 1;
    }
}

/// TransportActionStats
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionStats {
    pub requests: SizeStats,
    pub responses: SizeStats,
}

static ACTIONS: Mutex<BTreeMap<&'static str, ActionStats>> = Mutex::new(BTreeMap::new());

/// RequestHandlerRegistry.addRequestStats: a request's whole size.
pub(crate) fn add_request_stats(action: &'static str, size: i32) {
    ACTIONS.lock().unwrap_or_else(|e| e.into_inner()).entry(action).or_default().requests.add(size);
}

/// RequestHandlerRegistry.addResponseStats: the size of the response sent.
pub(crate) fn add_response_stats(action: &'static str, size: i32) {
    ACTIONS.lock().unwrap_or_else(|e| e.into_inner()).entry(action).or_default().responses.add(size);
}

/// TransportStats
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportStats {
    pub server_open: i64,
    pub total_outbound_connections: i64,
    pub rx_count: i64,
    pub rx_size: i64,
    pub tx_count: i64,
    pub tx_size: i64,
    pub inbound_handling_time: [i64; TIME_BUCKETS],
    pub outbound_handling_time: [i64; TIME_BUCKETS],
    /// the registered actions that saw traffic, by name
    pub actions: Vec<(String, ActionStats)>,
}

/// TcpTransport.getStats
pub fn stats() -> TransportStats {
    let c = &COUNTERS;
    TransportStats {
        server_open: c.server_open.load(Ordering::Relaxed),
        total_outbound_connections: c.outbound_connections.load(Ordering::Relaxed),
        rx_count: c.rx_count.load(Ordering::Relaxed),
        rx_size: c.rx_size.load(Ordering::Relaxed),
        tx_count: c.tx_count.load(Ordering::Relaxed),
        tx_size: c.tx_size.load(Ordering::Relaxed),
        inbound_handling_time: network_handling_time().snapshot(),
        outbound_handling_time: outbound_handling_time().snapshot(),
        actions: ACTIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, s)| s.requests.count > 0 || s.responses.count > 0)
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handling_times_fall_in_power_of_two_buckets() {
        assert_eq!(HandlingTimeTracker::bucket(0), 0);
        assert_eq!(HandlingTimeTracker::bucket(1), 1);
        assert_eq!(HandlingTimeTracker::bucket(3), 2);
        assert_eq!(HandlingTimeTracker::bucket((1 << 16) - 1), 16);
        assert_eq!(HandlingTimeTracker::bucket(1 << 16), 17);
        assert_eq!(HandlingTimeTracker::bucket(i64::MAX), 17);
    }

    #[test]
    fn message_sizes_start_from_eight_bytes() {
        let mut s = SizeStats::default();
        for size in [6, 7, 8, 15, 16, 1 << 30, i32::MAX] {
            s.add(size);
        }
        assert_eq!(&s.histogram[..3], &[2, 2, 1]);
        assert_eq!(s.histogram[28], 2);
        assert_eq!(size_bucket_upper_bound(27), 1 << 30);
    }
}
