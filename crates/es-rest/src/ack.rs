// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/service/MasterService.java
//     (AckCountDownListener.onCommit/onTimeout, ExecutionResult.onClusterStateUnchanged)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardsObserver.java (waitForActiveShards)
//   server/src/main/java/org/elasticsearch/cluster/ClusterStateObserver.java (waitForNextChange: the timeout)
//   server/src/main/java/org/elasticsearch/action/support/master/AcknowledgedRequest.java (DEFAULT_ACK_TIMEOUT)
//
// The acknowledgement of a cluster state update on this single node, and
// the wait for active shards that follows index creation, opening and
// closing, both bounded by the request's ack timeout.

use std::time::Duration;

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

/// ActiveShardsObserver.waitForActiveShards after an update, on a node
/// where only primaries ever become active. `reachable`: the requested
/// count can be met by them; `fresh`: some waited copies were only just
/// (re)assigned, so the first check finds them initializing (they start
/// right after). ActiveShardCount.NONE is met at once, a count met at the
/// first check too; otherwise the observer waits for a new cluster state
/// up to the ack timeout, and a timeout of zero or less (scheduled at
/// once) gives up before the copies start. An unreachable count waits the
/// whole timeout out.
pub fn shards_acknowledged(none: bool, reachable: bool, fresh: bool, ack_timeout: Option<i64>) -> bool {
    if none {
        return true;
    }
    let timeout = ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS);
    if reachable && (!fresh || timeout > 0) {
        return true;
    }
    if !reachable && timeout > 0 {
        std::thread::sleep(Duration::from_millis(timeout as u64));
    }
    false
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
    fn waits_for_active_shards_like_the_observer() {
        assert!(shards_acknowledged(true, false, true, Some(0)));
        assert!(shards_acknowledged(false, true, true, None));
        assert!(!shards_acknowledged(false, true, true, Some(0)));
        assert!(!shards_acknowledged(false, true, true, Some(-1)));
        assert!(shards_acknowledged(false, true, false, Some(0)));
        assert!(!shards_acknowledged(false, false, true, Some(-1)));
        assert!(!shards_acknowledged(false, false, false, Some(1)));
    }
}
