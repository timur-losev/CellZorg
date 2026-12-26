// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   query/QueryPhase.java (getTimeoutCheck: the deadline from the shard
//     context's start, none for a scroll or a timeout of -1;
//     addCollectorsAndSearch; finalizeAsTimedOutResult)
//   query/SearchTimeoutException.java (handleTimeout: "Time exceeded",
//     429, when partial results are not allowed)
//   internal/ContextIndexSearcher.java (checkCancelled: the cancellation
//     runnables a cancellation-aware script runs; TimeExceededException)
//   DefaultSearchContext.java (preProcess: with low-level cancellation,
//     the default, a runnable checks the search task)
//   builder/SearchSourceBuilder.java (TIMEOUT_FIELD: parseTimeValue of
//     the body's text)
//
// The cancellation check a shard's query phase gives its scripts. A
// timed out shard returns what it collected before the deadline in
// Elasticsearch; here its query phase is computed whole or not at all,
// so a shard that times out returns no documents (FEATURE_MATRIX
// server-core notes).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use es_index::errors::EsException;
use es_index::settings::{parse_time_value, TimeMillis};

use crate::tasks::Task;

/// SearchService.NO_TIMEOUT
pub(crate) const NO_TIMEOUT: TimeMillis = -1;

/// SearchSourceBuilder.parseXContent: the body's `timeout`, parsed from
/// its text (a number has no unit, and fails)
pub(crate) fn parse_body_timeout(text: &str) -> Result<TimeMillis, EsException> {
    parse_time_value(text, "timeout")
}

/// One shard's query phase cancellation: installs the check its scripts
/// poll and records which of the two ended them
pub(crate) struct ShardCancellation {
    timed_out: Rc<Cell<bool>>,
    cancelled: Rc<Cell<bool>>,
    task: Option<Arc<Task>>,
    _installed: painless::cancel::Installed,
}

impl ShardCancellation {
    /// The check from the shard's start: the deadline of a timeout (none
    /// for a scroll), and the task's cancellation
    pub(crate) fn start(task: Option<Arc<Task>>, timeout: Option<TimeMillis>, scroll: bool) -> Self {
        let deadline = timeout
            .filter(|&ms| ms != NO_TIMEOUT && !scroll)
            .map(|ms| Instant::now() + Duration::from_millis(ms.max(0) as u64));
        let (timed_out, cancelled) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (t, c, polled) = (timed_out.clone(), cancelled.clone(), task.clone());
        let check: painless::cancel::Check = Rc::new(move || {
            // ContextIndexSearcher.checkCancelled runs the timeout check
            // (added first, by the query phase) before the task's
            if let Some(d) = deadline {
                // QueryPhase: a time past the maximum
                if Instant::now() > d {
                    t.set(true);
                    return Err(painless::Cause::null_reason(painless::cancel::TIME_EXCEEDED));
                }
            }
            if let Some(task) = &polled {
                if let Some(reason) = task.reason_cancelled() {
                    c.set(true);
                    return Err(painless::Cause::new(painless::cancel::TASK_CANCELLED, format!("task cancelled [{reason}]")));
                }
            }
            Ok(())
        });
        ShardCancellation { timed_out, cancelled, task, _installed: painless::cancel::install(check) }
    }

    /// Whether the deadline passed while the shard's scripts ran (a
    /// script whose host carries on past its error may have let the
    /// query phase finish)
    pub(crate) fn timed_out(&self) -> bool {
        self.timed_out.get()
    }

    /// What a failed query phase ends with: Ok(()) when it timed out and
    /// partial results are allowed (the shard's result is then a timed
    /// out one), else its error, the task's own when it was cancelled
    pub(crate) fn outcome(&self, e: EsException, allow_partial: bool) -> Result<(), EsException> {
        if self.cancelled.get() {
            if let Some(task) = &self.task {
                task.ensure_not_cancelled()?;
            }
        }
        if !self.timed_out.get() {
            return Err(e);
        }
        match allow_partial {
            true => Ok(()),
            false => Err(search_timeout_exception()),
        }
    }
}

/// SearchTimeoutException.handleTimeout without partial results
pub(crate) fn search_timeout_exception() -> EsException {
    let mut e = EsException::new("search_timeout_exception", "Time exceeded", 429);
    // ElasticsearchException.innerToXContent: isTimeout()
    e.own_xcontent = Some("\"timed_out\":true".to_string());
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passed_deadline_times_the_shard_out() {
        let shard = ShardCancellation::start(None, Some(0), false);
        std::thread::sleep(Duration::from_millis(2));
        let check = painless::cancel::installed().expect("a check");
        assert_eq!(check().unwrap_err().kind, painless::cancel::TIME_EXCEEDED);
        let failure = EsException::new("script_exception", "runtime error", 400);
        assert!(shard.outcome(failure.clone(), true).is_ok());
        let e = shard.outcome(failure, false).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.status), ("search_timeout_exception", 429));
    }

    #[test]
    fn no_timeout_or_a_scroll_never_times_out() {
        for (timeout, scroll) in [(None, false), (Some(NO_TIMEOUT), false), (Some(0), true)] {
            let shard = ShardCancellation::start(None, timeout, scroll);
            assert!(painless::cancel::installed().expect("a check")().is_ok());
            let failure = EsException::new("script_exception", "runtime error", 400);
            assert!(shard.outcome(failure, true).is_err());
        }
        assert!(painless::cancel::installed().is_none());
    }
}
