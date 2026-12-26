// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   WriterConstants.java (CANCELLATION_POLL_INTERVAL)
//   MethodWriter.java (writeCancellationPoll: the persistent counter, the
//     runnable run and the counter reset when it reaches zero)
//   phase/DefaultIRTreeToASMBytesPhase.java (writeBranchedLoopGuard: with a
//     cancellation runnable the poll replaces the loop counter)
//   phase/PainlessUserTreeToIRTreePhase.java (injectSandboxExceptions: the
//     search's TimeExceededException and TaskCancelledException leave the
//     script as they are, not as a ScriptException)
//   PainlessScript.java (_getCancellationCheck, _setCancellationCheck)
//
// The cancellation check a script polls while it runs. Elasticsearch's
// search sets a Runnable on each script instance of the contexts that
// opt in (filter, score, field, sort, aggregation, runtime field and
// scripted metric scripts, among others); the compiled script decrements
// a counter at each loop back-edge and function entry and runs the
// Runnable every CANCELLATION_POLL_INTERVAL decrements, which throws when
// the search timed out or its task was cancelled. With a Runnable set the
// loop counter (CompilerSettings.maxLoopCounter) is not applied.
//
// JVM artifact: the Runnable stored on each script instance. Here the
// search installs the check for the thread while its scripts run
// (install), and an interpreter picks it up when it starts.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::Cause;

/// WriterConstants.CANCELLATION_POLL_INTERVAL
pub const POLL_INTERVAL: i32 = 1000;

/// The kind of the Cause a check returns when the search's time ran out
/// (ContextIndexSearcher.TimeExceededException), which the script passes
/// on as it is
pub const TIME_EXCEEDED: &str = "time_exceeded_exception";

/// The kind of the Cause a check returns when the search's task was
/// cancelled (TaskCancelledException), passed on as it is
pub const TASK_CANCELLED: &str = "task_cancelled_exception";

/// A cancellation check: Ok to go on, else the Cause the script ends with
pub type Check = Rc<dyn Fn() -> Result<(), Cause>>;

thread_local! {
    static CHECK: RefCell<Option<Check>> = const { RefCell::new(None) };
}

/// The check of the scripts on this thread while it lives (the previous
/// one restored when it drops)
#[must_use = "the check is uninstalled when the guard drops"]
pub struct Installed(Option<Check>);

impl Drop for Installed {
    fn drop(&mut self) {
        let previous = self.0.take();
        CHECK.with(|c| *c.borrow_mut() = previous);
    }
}

/// Installs `check` for the scripts this thread runs until the guard drops
pub fn install(check: Check) -> Installed {
    Installed(CHECK.with(|c| c.borrow_mut().replace(check)))
}

/// Takes the check away until the guard drops (a phase whose scripts
/// Elasticsearch gives none)
pub fn suspend() -> Installed {
    Installed(CHECK.with(|c| c.borrow_mut().take()))
}

/// Runs `f` with `check` installed
pub fn with_check<T>(check: Check, f: impl FnOnce() -> T) -> T {
    let _installed = install(check);
    f()
}

/// The check installed on this thread, if any
pub fn installed() -> Option<Check> {
    CHECK.with(|c| c.borrow().clone())
}

/// Whether a Cause is one a check returned (the script passes it on
/// unwrapped)
pub fn is_cancellation(cause: &Cause) -> bool {
    cause.kind == TIME_EXCEEDED || cause.kind == TASK_CANCELLED
}

/// A script's poll counter: decremented at each loop back-edge and
/// function entry, the check run each time it reaches zero
pub(crate) struct Poll {
    check: Check,
    counter: i32,
}

impl Poll {
    pub(crate) fn new(check: Check) -> Self {
        Poll { check, counter: POLL_INTERVAL }
    }

    /// MethodWriter.writeCancellationPoll
    pub(crate) fn poll(&mut self) -> Result<(), Cause> {
        self.counter -= 1;
        if self.counter > 0 {
            return Ok(());
        }
        (self.check)()?;
        self.counter = POLL_INTERVAL;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_check_runs_every_interval_and_is_restored() {
        let runs = Rc::new(Cell::new(0));
        let counted = runs.clone();
        let check: Check = Rc::new(move || {
            counted.set(counted.get() + 1);
            Ok(())
        });
        with_check(check, || {
            let mut poll = Poll::new(installed().expect("installed"));
            for _ in 0..2500 {
                poll.poll().unwrap();
            }
            {
                let _suspended = suspend();
                assert!(installed().is_none());
            }
            assert!(installed().is_some());
        });
        assert_eq!(runs.get(), 2);
        assert!(installed().is_none());
    }
}
