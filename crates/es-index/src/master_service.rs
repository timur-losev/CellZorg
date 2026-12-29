// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/service/MasterService.java (executeAndPublishBatch's timing,
//     ClusterStateUpdateStatsTracker)
//   cluster/service/ClusterStateUpdateStats.java (toXContent)
//   cluster/service/ClusterApplierRecordingService.java (Recorder,
//     updateStats, getStats, Stats.toXContent)
//   cluster/service/ClusterApplierService.java (applyChanges: the actions
//     recorded)
//   discovery/DiscoveryStats.java, cluster/coordination/PendingClusterStateStats.java,
//   cluster/coordination/PublishClusterStateStats.java,
//   cluster/coordination/ClusterStateSerializationStats.java (toXContent)
//
// The master's cluster-state update queue of this one-node cluster and the
// discovery statistics it keeps. Each update runs as a task holding the
// persisted state (the gateway); the task computes the new state and, if
// it changed, publishes it (the gateway's write is the commit), then the
// node applies it. A task that publishes nothing leaves the state
// unchanged. The timings are those MasterService and ClusterApplierService
// keep, in whole milliseconds of the node's clock.
//
// A node alone receives no cluster states, so its queue of received states
// is empty and it serializes or receives none: those sections are zero, as
// on a one-node Elasticsearch cluster. Of the applier's recordings, this
// node records the actions ClusterApplierService itself names (connecting
// to new nodes, applying settings, the publication listener); its own
// appliers and listeners are not Java objects with a toString to record
// (DIVERGENCES D-0139).
//
// JVM artifact: the single-threaded executor the tasks are queued on is
// the gateway's mutex here; a waiting task blocks its caller's thread.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::gateway::GatewayState;

/// ClusterStatePublicationEvent: the timings of one publication, kept by
/// the gateway while it publishes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Publication {
    /// when the first publication of the task began
    pub start: Instant,
    /// the publication context's construction (the documents built)
    pub context_construction: Duration,
    /// the commit (the documents written and committed)
    pub commit: Duration,
    /// when the last publication of the task ended
    pub end: Instant,
    /// the metadata changed (settings applied on the node)
    pub metadata_changed: bool,
    /// a publication failed (FailedToCommitClusterStateException)
    pub failed: bool,
}

/// ClusterStateUpdateStats
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpdateStats {
    pub unchanged_count: i64,
    pub unchanged_computation: i64,
    pub unchanged_notification: i64,
    pub success: PhaseTimes,
    pub failure: PhaseTimes,
}

/// The counts and summed timings of the published or failed updates.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PhaseTimes {
    pub count: i64,
    pub computation: i64,
    pub publication: i64,
    pub context_construction: i64,
    pub commit: i64,
    pub completion: i64,
    pub master_apply: i64,
    pub notification: i64,
}

/// MeanMetric of one recorded action
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Recording {
    count: i64,
    sum: i64,
}

#[derive(Debug, Default)]
struct Counters {
    updates: UpdateStats,
    /// ClusterApplierRecordingService.recordedActions, in the order first
    /// recorded
    recordings: Vec<(String, Recording)>,
}

/// The master's update queue over the persisted state.
pub struct MasterQueue {
    state: Mutex<GatewayState>,
    counters: Mutex<Counters>,
    /// told of each state published, once the task that published it ends
    /// (the publication to the other nodes of the cluster)
    listener: Mutex<Option<PublicationListener>>,
}

/// What is told of a published state (ClusterStatePublisher.publish).
pub type PublicationListener = std::sync::Arc<dyn Fn() + Send + Sync>;

/// rawRelativeTimeInMillis differences: whole milliseconds
fn millis(d: Duration) -> i64 {
    d.as_millis() as i64
}

impl MasterQueue {
    /// The queue over the state the node loaded; the publication of its
    /// election, if the state was published while loading, is the first
    /// task counted.
    pub fn new(mut state: GatewayState) -> MasterQueue {
        let publication = state.take_publication();
        let queue = MasterQueue { state: Mutex::new(state), counters: Mutex::new(Counters::default()), listener: Mutex::new(None) };
        if let Some(p) = publication {
            queue.finish(true, p.start, Some(p));
        }
        queue
    }

    fn guard(&self, task: bool) -> MasterGuard<'_> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        MasterGuard { state: Some(state), queue: self, task, start: Instant::now() }
    }

    /// The persisted state for reading; a publication made through it is
    /// counted as any other.
    pub fn lock(&self) -> Result<MasterGuard<'_>, std::convert::Infallible> {
        Ok(self.guard(false))
    }

    /// A cluster-state update task: unchanged unless it publishes.
    pub fn task(&self) -> MasterGuard<'_> {
        self.guard(true)
    }

    /// Tell `listener` of every state published from now on.
    pub fn set_publication_listener(&self, listener: PublicationListener) {
        *self.listener.lock().unwrap_or_else(|p| p.into_inner()) = Some(listener);
    }

    /// ClusterStateUpdateStatsTracker.getStatistics
    pub fn update_stats(&self) -> UpdateStats {
        self.counters.lock().unwrap_or_else(|p| p.into_inner()).updates.clone()
    }

    fn finish(&self, task: bool, start: Instant, publication: Option<Publication>) {
        let now = Instant::now();
        let mut c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        match publication {
            None => {
                if task {
                    // onUnchangedClusterState: the computation, then the
                    // listeners notified at once
                    c.updates.unchanged_count += 1;
                    c.updates.unchanged_computation += millis(now.saturating_duration_since(start));
                }
            }
            Some(p) => {
                let applied = millis(now.saturating_duration_since(p.end));
                let times = PhaseTimes {
                    count: 1,
                    computation: millis(p.start.saturating_duration_since(start)),
                    publication: millis(now.saturating_duration_since(p.start)),
                    context_construction: millis(p.context_construction),
                    commit: millis(p.commit),
                    // the publication completes once the master applied it
                    completion: if p.failed { 0 } else { applied },
                    master_apply: if p.failed { 0 } else { applied },
                    notification: 0,
                };
                let target = if p.failed { &mut c.updates.failure } else { &mut c.updates.success };
                add(target, &times);
                if !p.failed {
                    // ClusterApplierService.applyChanges, then the
                    // publication's listener
                    let mut recorded = vec![("connecting to new nodes".to_string(), 0)];
                    if p.metadata_changed {
                        recorded.push(("applying settings".to_string(), 0));
                    }
                    recorded.push(("listener.onResponse".to_string(), 0));
                    update_recordings(&mut c.recordings, &recorded);
                }
            }
        }
    }

    /// The figures of DiscoveryStats this node keeps: ClusterStateUpdateStats'
    /// nineteen in wire order (the counts, the unchanged times, then the
    /// successful and the failed updates' seven times each), and the
    /// applier's recordings as getStats lists them, by cumulative time, the
    /// longest first (a stable sort: ties keep the map's order), each with
    /// its count and summed millis.
    pub fn discovery_figures(&self) -> ([i64; 19], Vec<(String, i64, i64)>) {
        let c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        let u = &c.updates;
        let times = |t: &PhaseTimes| {
            [t.computation, t.publication, t.context_construction, t.commit, t.completion, t.master_apply, t.notification]
        };
        let mut figures = [0i64; 19];
        figures[..5].copy_from_slice(&[
            u.unchanged_count,
            u.success.count,
            u.failure.count,
            u.unchanged_computation,
            u.unchanged_notification,
        ]);
        figures[5..12].copy_from_slice(&times(&u.success));
        figures[12..].copy_from_slice(&times(&u.failure));
        let mut recordings: Vec<&(String, Recording)> = c.recordings.iter().collect();
        recordings.sort_by(|a, b| b.1.sum.cmp(&a.1.sum));
        (figures, recordings.into_iter().map(|(name, r)| (name.clone(), r.count, r.sum)).collect())
    }
}

fn add(target: &mut PhaseTimes, t: &PhaseTimes) {
    target.count += t.count;
    target.computation += t.computation;
    target.publication += t.publication;
    target.context_construction += t.context_construction;
    target.commit += t.commit;
    target.completion += t.completion;
    target.master_apply += t.master_apply;
    target.notification += t.notification;
}

/// ClusterApplierRecordingService.updateStats: each action of the last
/// application added to its metric, the actions it did not record dropped.
fn update_recordings(recordings: &mut Vec<(String, Recording)>, recorded: &[(String, i64)]) {
    let mut seen: BTreeMap<&str, ()> = BTreeMap::new();
    for (action, ms) in recorded {
        match recordings.iter_mut().find(|(a, _)| a == action) {
            Some((_, r)) => {
                r.count += 1;
                r.sum += ms;
            }
            None => recordings.push((action.clone(), Recording { count: 1, sum: *ms })),
        }
        seen.insert(action, ());
    }
    recordings.retain(|(a, _)| seen.contains_key(a.as_str()));
}

/// The persisted state held by a task (or a reader); dropping it ends the
/// task and counts it.
pub struct MasterGuard<'a> {
    state: Option<MutexGuard<'a, GatewayState>>,
    queue: &'a MasterQueue,
    task: bool,
    start: Instant,
}

impl Deref for MasterGuard<'_> {
    type Target = GatewayState;
    fn deref(&self) -> &GatewayState {
        self.state.as_ref().expect("held until dropped")
    }
}

impl DerefMut for MasterGuard<'_> {
    fn deref_mut(&mut self) -> &mut GatewayState {
        self.state.as_mut().expect("held until dropped")
    }
}

impl Drop for MasterGuard<'_> {
    fn drop(&mut self) {
        let Some(mut state) = self.state.take() else { return };
        let publication = state.take_publication();
        // the queue's next task may start once this one is counted
        drop(state);
        let published = publication.is_some();
        self.queue.finish(self.task, self.start, publication);
        if published {
            let listener = self.queue.listener.lock().unwrap_or_else(|p| p.into_inner()).clone();
            if let Some(listener) = listener {
                listener();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn recordings_keep_the_last_application_actions() {
        let mut r = Vec::new();
        update_recordings(&mut r, &[("a".into(), 3), ("b".into(), 1)]);
        update_recordings(&mut r, &[("a".into(), 2)]);
        assert_eq!(r, vec![("a".to_string(), Recording { count: 2, sum: 5 })]);
    }
}
