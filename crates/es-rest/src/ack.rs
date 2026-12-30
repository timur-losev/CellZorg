// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/service/MasterService.java
//     (AckCountDownListener.onCommit/onTimeout, ExecutionResult.onClusterStateUnchanged)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardsObserver.java (waitForActiveShards)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardCount.java
//     (enoughShardsActive, resolve: DEFAULT is the index's setting)
//   server/src/main/java/org/elasticsearch/cluster/ClusterStateObserver.java (waitForNextChange: the timeout)
//   server/src/main/java/org/elasticsearch/action/support/master/AcknowledgedRequest.java (DEFAULT_ACK_TIMEOUT)
//
// The acknowledgement of a cluster state update on this node, and the wait
// for active shards that follows index creation, opening and closing (the
// started primaries here, the started replicas on the nodes that joined
// this one), both bounded by the request's ack timeout.

use std::time::{Duration, Instant};

use crate::action::Node;

/// AcknowledgedRequest.DEFAULT_ACK_TIMEOUT
pub const DEFAULT_ACK_TIMEOUT_MS: i64 = 30_000;

/// An acknowledged update on one node: a task that leaves the cluster state
/// unchanged publishes nothing and is acknowledged at once; a published one
/// is acknowledged when the node applied it before the ack timeout ran out
/// (`elapsed`: publishing and applying). A timeout of zero gives up at
/// once, -1 never does.
pub fn acknowledged(ack_timeout: Option<i64>, published: bool, elapsed: Duration) -> bool {
    let timeout = ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS);
    !published || timeout < 0 || elapsed.as_millis() < timeout as u128
}

/// ActiveShardCount.enoughShardsActive over the indices `names` of this
/// node: every shard of each has the count's active copies (its started
/// primary, its started replicas on the nodes that joined this one).
/// `wait_for`: None is DEFAULT (the index's index.write.wait_for_active_shards,
/// one copy without it), -1 ALL. An index gone is not waited for.
pub fn enough_shards_active(node: &Node, names: &[String], wait_for: Option<i32>) -> bool {
    let Ok(indices) = node.indices_service() else { return true };
    names.iter().filter_map(|n| indices.get(n)).all(|svc| {
        let required = match wait_for {
            Some(n) => n,
            None => svc
                .metadata()
                .setting("index.write.wait_for_active_shards")
                .and_then(|v| es_index::settings::parse_active_shard_count(v).ok())
                .unwrap_or(1),
        };
        let copies = svc.replica_copies();
        (0..svc.number_of_shards()).all(|shard| {
            let replicas = copies.get(shard as usize).map(Vec::as_slice).unwrap_or_default();
            let active = u32::from(svc.primary_active(shard))
                + replicas.iter().filter(|c| c.assigned().is_some_and(|a| a.started)).count() as u32;
            match required {
                -1 => active == 1 + replicas.len() as u32,
                n => active >= n.max(0) as u32,
            }
        })
    })
}

/// ActiveShardsObserver.waitForActiveShards after an update: NONE is met
/// at once; `fresh` (some waited copies were only just (re)assigned) makes
/// the first check find them initializing; otherwise a count met at the
/// first check is. Then the observer waits for new cluster states up to
/// the ack timeout (one of zero or less, scheduled at once, gives up
/// before the copies start), here by looking at the copies again.
pub fn wait_for_active_shards(none: bool, fresh: bool, ack_timeout: Option<i64>, met: impl Fn() -> bool) -> bool {
    if none {
        return true;
    }
    if !fresh && met() {
        return true;
    }
    let timeout = ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS);
    if timeout <= 0 {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(timeout as u64);
    loop {
        if met() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledges_like_the_ack_countdown() {
        assert!(acknowledged(None, true, Duration::from_millis(5)));
        assert!(!acknowledged(Some(0), true, Duration::ZERO));
        assert!(acknowledged(Some(0), false, Duration::ZERO));
        assert!(!acknowledged(Some(1), true, Duration::from_millis(1)));
        assert!(acknowledged(Some(-1), true, Duration::from_secs(60)));
    }

    #[test]
    fn the_observer_polls_until_met_or_timed_out() {
        assert!(wait_for_active_shards(true, true, Some(0), || false));
        assert!(!wait_for_active_shards(false, true, Some(0), || true));
        assert!(wait_for_active_shards(false, false, Some(0), || true));
        assert!(wait_for_active_shards(false, true, Some(50), || true));
        assert!(!wait_for_active_shards(false, true, Some(30), || false));
        let calls = std::cell::Cell::new(0);
        assert!(wait_for_active_shards(false, true, Some(5_000), || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        }));
    }
}
