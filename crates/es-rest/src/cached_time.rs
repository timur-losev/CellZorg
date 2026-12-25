// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/threadpool/ThreadPool.java
//     (CachedTimeThread, absoluteTimeInMillis, ESTIMATED_TIME_INTERVAL_SETTING)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// ThreadPool.absoluteTimeInMillis: the wall clock as a thread reads it
// every thread_pool.estimated_time_interval (200ms by default), so that
// callers share one reading between two ticks. The granularity is
// observable where the time is written into documents (a failure store
// document's @timestamp, and through it the order a data stream index's
// readers sort their segments in), so it is kept; the time change checker
// (a log warning) is not.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// ESTIMATED_TIME_INTERVAL_SETTING's default
const ESTIMATED_TIME_INTERVAL: Duration = Duration::from_millis(200);

fn system_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// CachedTimeThread.absoluteTimeInMillis: the last reading of the thread,
/// which starts with the first call (its constructor reads the clock
/// once). Without the thread the clock is read every time, as an interval
/// of zero does.
pub(crate) fn absolute_time_in_millis() -> i64 {
    static CELL: OnceLock<Option<&'static AtomicI64>> = OnceLock::new();
    let cell = CELL.get_or_init(|| {
        let cell: &'static AtomicI64 = Box::leak(Box::new(AtomicI64::new(system_millis())));
        std::thread::Builder::new()
            .name("cached-time".into())
            .spawn(move || loop {
                std::thread::sleep(ESTIMATED_TIME_INTERVAL);
                cell.store(system_millis(), Ordering::Relaxed);
            })
            .ok()
            .map(|_| cell)
    });
    match cell {
        Some(cell) => cell.load(Ordering::Relaxed),
        None => system_millis(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_follow_the_clock_at_the_interval() {
        let first = absolute_time_in_millis();
        assert!((system_millis() - first).abs() < 1_000);
        std::thread::sleep(Duration::from_millis(450));
        assert!(absolute_time_in_millis() > first);
    }
}
