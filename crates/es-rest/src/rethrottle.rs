// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/reindex/src/main/java/org/elasticsearch/reindex/:
//   RestReindexRethrottleAction.java,
//   RestUpdateAndDeleteByQueryRethrottleAction.java, RethrottleRequest.java,
//   TransportRethrottleAction.java (doExecute, taskOperation, rethrottle)
// and under server/src/main/java/org/elasticsearch/:
//   index/reindex/WorkerBulkByPaginatedSearchTaskState.java (rethrottle,
//     delayPrepareBulkRequest, throttleWaitTime,
//     perfectlyThrottledBatchTime, throttledUntil, DelayedPrepareBulkRequest),
//   action/support/tasks/TransportTasksAction.java (resolveNodes,
//     processTasks, nodeOperation)
//
// `POST /_reindex/{task_id}/_rethrottle`, and the same under
// `_update_by_query` and `_delete_by_query`: a running reindex,
// update-by-query or delete-by-query task's requests per second changed,
// a throttle delay it waits in sped up (never slowed down: a slower rate
// applies from its next delay on). The answer lists the task as the list
// tasks API lists it, with its status after the change.
//
// JVM artifacts: the delayed batch is a task scheduled on the thread pool,
// cancelled and scheduled again when a rethrottle speeds it up, with a
// run-once guard against the cancellation that loses the race; here the
// worker's thread waits on a condition variable until a deadline that a
// rethrottle moves, which runs the batch once whatever the race. The
// relocation guard (a reindex moving to another node) has nothing to
// guard: no task relocates here, so a rethrottle that finds no running
// task (TransportRethrottleAction.followRelocationAndRethrottle) answers
// what it found.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::tasks::TaskId;
use crate::tasks_api::TasksResponse;

/// ReindexPlugin.RETHROTTLE_ACTION
pub(crate) const RETHROTTLE_ACTION: &str = "cluster:admin/reindex/rethrottle";
/// WorkerBulkByPaginatedSearchTaskState.MAX_THROTTLE_WAIT_TIME (1h)
const MAX_THROTTLE_WAIT: Duration = Duration::from_secs(3600);
/// How often a delay looks for its task's cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// A worker's requests per second and the delay before its next batch
/// (WorkerBulkByPaginatedSearchTaskState with its DelayedPrepareBulkRequest).
pub(crate) struct Throttle {
    state: Mutex<ThrottleState>,
    wake: Condvar,
}

struct ThrottleState {
    requests_per_second: f32,
    delayed: Option<Delayed>,
}

/// DelayedPrepareBulkRequest: the requests per second it was scheduled
/// with (kept when a rethrottle reschedules it), its delay and when that
/// ends, and whether it ran.
#[derive(Clone, Copy)]
struct Delayed {
    requests_per_second: f32,
    delay: Duration,
    deadline: Instant,
    ran: bool,
}

impl Throttle {
    pub(crate) fn new(requests_per_second: f32) -> Throttle {
        Throttle { state: Mutex::new(ThrottleState { requests_per_second, delayed: None }), wake: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, ThrottleState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn requests_per_second(&self) -> f32 {
        self.lock().requests_per_second
    }

    /// throttleWaitTime: how long a batch of `last_batch_size` documents
    /// should have taken at the rate (perfectlyThrottledBatchTime), at
    /// most an hour.
    pub(crate) fn wait_time(&self, last_batch_size: usize) -> Duration {
        let requests_per_second = self.requests_per_second();
        if requests_per_second == f32::INFINITY {
            return Duration::ZERO;
        }
        let seconds = last_batch_size as f32 / requests_per_second;
        Duration::from_nanos((1_000_000_000f32 * seconds) as u64).min(MAX_THROTTLE_WAIT)
    }

    /// throttledUntil: what is left of a delay that has not run.
    pub(crate) fn throttled_until(&self) -> Duration {
        match self.lock().delayed {
            Some(d) if !d.ran => d.deadline.saturating_duration_since(Instant::now()),
            _ => Duration::ZERO,
        }
    }

    /// delayPrepareBulkRequest: waits `delay` (as a rethrottle moves it;
    /// a cancellation rethrottles to no throttle, as
    /// WorkerBulkByPaginatedSearchTaskState.handleCancel does). The delay
    /// that ran, which the status counts as throttled time.
    pub(crate) fn delay(&self, delay: Duration, cancelled: impl Fn() -> bool) -> Duration {
        let mut state = self.lock();
        let deadline = Instant::now() + delay;
        state.delayed =
            Some(Delayed { requests_per_second: state.requests_per_second, delay, deadline, ran: delay.is_zero() });
        if delay.is_zero() {
            return Duration::ZERO;
        }
        loop {
            if cancelled() {
                rethrottle_locked(&mut state, f32::INFINITY);
            }
            let Some(d) = state.delayed.as_mut() else {
                return Duration::ZERO;
            };
            let now = Instant::now();
            if now >= d.deadline {
                d.ran = true;
                return d.delay;
            }
            let wait = (d.deadline - now).min(CANCEL_POLL);
            state = self.wake.wait_timeout(state, wait).map(|(s, _)| s).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// rethrottle
    pub(crate) fn rethrottle(&self, requests_per_second: f32) {
        rethrottle_locked(&mut self.lock(), requests_per_second);
        self.wake.notify_all();
    }
}

fn rethrottle_locked(state: &mut ThrottleState, requests_per_second: f32) {
    state.requests_per_second = requests_per_second;
    let Some(d) = state.delayed.as_mut() else {
        return;
    };
    // DelayedPrepareBulkRequest.rethrottle: a slower rate waits for the
    // next delay (the search context would time out); a delay that ran
    // cannot be cancelled any more
    if requests_per_second < d.requests_per_second || d.ran {
        return;
    }
    let now = Instant::now();
    let remaining = d.deadline.saturating_duration_since(now).as_nanos().min(i64::MAX as u128) as i64;
    d.delay = new_delay(remaining, d.requests_per_second, requests_per_second);
    d.deadline = now + d.delay;
}

/// DelayedPrepareBulkRequest.newDelay: the remaining delay scaled by the
/// rates, rounded with Math.round(float), whose int result caps a
/// rescheduled delay at Integer.MAX_VALUE nanoseconds (about 2.1s).
fn new_delay(remaining_nanos: i64, scheduled_requests_per_second: f32, requests_per_second: f32) -> Duration {
    if remaining_nanos < 0 {
        return Duration::ZERO;
    }
    let scaled = remaining_nanos as f32 * scheduled_requests_per_second / requests_per_second;
    // Math.round(float): floor(x + 1/2), NaN to 0, saturated to the int range
    let rounded = (f64::from(scaled) + 0.5).floor() as i32;
    Duration::from_nanos(rounded.max(0) as u64)
}

// ------------------------------------------------------------------ REST

/// RestReindexRethrottleAction
pub fn reindex_rethrottle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    rethrottle(node, req)
}

/// RestUpdateAndDeleteByQueryRethrottleAction (its request does not follow
/// relocations, which changes nothing here)
pub fn update_and_delete_by_query_rethrottle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    rethrottle(node, req)
}

fn rethrottle(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let target = TaskId::parse(req.param("task_id").as_deref())?;
    let requests_per_second = crate::bulk_by_query::parse_requests_per_second(req)?
        .ok_or_else(|| EsException::illegal_argument("requests_per_second is a required parameter"))?;
    let group_by = req.param("group_by").unwrap_or_else(|| "nodes".to_string());
    req.finish_prepare()?;
    // RestListTasksAction.listTasksResponseListener
    crate::tasks_api::check_group_by(&group_by)?;
    let response = execute(node, &target, requests_per_second);
    Ok(Response::json(200, crate::tasks_api::render(node, &response, &group_by, req.human())))
}

/// TransportRethrottleAction as a TransportTasksAction: the target task
/// (every task of this node when there is none), each rethrottled, a
/// failure for each task that is not a reindex, update-by-query or
/// delete-by-query; a target that is not running fails this node.
fn execute(node: &Node, target: &TaskId, requests_per_second: f32) -> TasksResponse {
    let mut response = TasksResponse::default();
    if target.is_set() {
        if let Some(failure) = crate::tasks_api::target_node_failure(node, target) {
            response.node_failures.push(failure);
            return response;
        }
    }
    let _node_task = crate::tasks_api::node_task(node, RETHROTTLE_ACTION);
    let tasks = if target.is_set() {
        match node.tasks.get(target.id) {
            Some(task) => vec![task],
            None => {
                let missing = EsException::new("resource_not_found_exception", format!("task [{target}] is missing"), 404);
                response.node_failures.push(crate::tasks_api::failed_node(&node.local.id, missing));
                return response;
            }
        }
    } else {
        node.tasks.tasks()
    };
    for task in tasks {
        match crate::bulk_by_query::rethrottle_task(&node.local.id, &task, requests_per_second) {
            Ok(info) => response.tasks.push(info),
            Err(e) => response.task_failures.push((task.id, e)),
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rethrottle_speeds_a_delay_up_from_its_first_rate() {
        // a delay of about an hour at 1e-8 per second, sped up to 1e-7:
        // a tenth of it, past the int range of Math.round
        assert_eq!(new_delay(3_599_023_000_000, 1e-8, 1e-7), Duration::from_nanos(i32::MAX as u64));
        assert_eq!(new_delay(2_146_000_000, 1e-8, 2e-7), Duration::from_nanos(107_299_992));
        assert_eq!(new_delay(5_000, 2.0, f32::INFINITY), Duration::ZERO);
        assert_eq!(new_delay(-1, 2.0, 4.0), Duration::ZERO);
    }

    #[test]
    fn a_slower_rate_waits_for_the_next_delay() {
        let throttle = Throttle::new(1.0);
        {
            let mut state = throttle.lock();
            let deadline = Instant::now() + Duration::from_secs(100);
            state.delayed = Some(Delayed { requests_per_second: 1.0, delay: Duration::from_secs(100), deadline, ran: false });
        }
        throttle.rethrottle(0.5);
        assert_eq!(throttle.requests_per_second(), 0.5);
        assert!(throttle.throttled_until() > Duration::from_secs(99));
        throttle.rethrottle(f32::INFINITY);
        assert_eq!(throttle.throttled_until(), Duration::ZERO);
        assert_eq!(throttle.wait_time(1000), Duration::ZERO);
    }

    #[test]
    fn throttle_waits_a_batch_over_the_rate() {
        let throttle = Throttle::new(2.0);
        assert_eq!(throttle.wait_time(3), Duration::from_millis(1500));
        assert_eq!(throttle.wait_time(0), Duration::ZERO);
        assert_eq!(Throttle::new(1e-8).wait_time(1), MAX_THROTTLE_WAIT);
    }

    #[test]
    fn a_cancelled_delay_ends_without_throttled_time() {
        let throttle = Throttle::new(1.0);
        assert_eq!(throttle.delay(Duration::from_secs(60), || true), Duration::ZERO);
        assert_eq!(throttle.requests_per_second(), f32::INFINITY);
        assert_eq!(throttle.delay(Duration::from_millis(5), || false), Duration::from_millis(5));
    }
}
