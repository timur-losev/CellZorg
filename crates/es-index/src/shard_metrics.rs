// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/shard/InternalIndexingStats.java (StatsHolder, preIndex/postIndex/preDelete/postDelete, noopUpdate)
//   index/shard/IndexShard.java (refreshMetric, externalRefreshMetric, flushMetric, periodicFlushMetric,
//     RefreshMetricUpdater, startedRelativeTimeInNanos and the indexing figures taken at shard start)
//   index/get/ShardGetService.java (existsMetric, missingMetric, currentMetric)
//   index/search/stats/ShardSearchStats.java (StatsHolder, groups, the query/fetch phase hooks)
//   index/bulk/stats/ShardBulkStats.java, common/ExponentiallyWeightedMovingAverage.java
//   index/engine/MergeTracking.java, index/warmer/ShardIndexWarmerService.java
//   common/metrics/{MeanMetric,CounterMetric}.java
//
// The counters an index shard keeps for its statistics. Each event hook
// is the listener method Elasticsearch calls at the same point; the
// counters are atomics, so the engine, the shard and the REST layer update
// them without the shard lock, and a stats request reads them while
// operations run. The values they become (IndexingStats, GetStats, ...)
// are in crate::stats.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::stats::ExponentiallyWeightedMovingRate;

/// IndexingStatsSettings.RECENT_WRITE_LOAD_HALF_LIFE_DEFAULT and
/// SearchStatsSettings.RECENT_READ_LOAD_HALF_LIFE_DEFAULT: five minutes.
const RECENT_LOAD_HALF_LIFE: Duration = Duration::from_secs(5 * 60);

/// The process-wide relative clock (ThreadPool.relativeTimeInNanos): the
/// moments every shard's loads are measured from.
fn relative_nanos() -> i64 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_nanos() as i64
}

fn nanos(d: Duration) -> i64 {
    d.as_nanos().min(i64::MAX as u128) as i64
}

/// CounterMetric
#[derive(Debug, Default)]
pub struct CounterMetric(AtomicI64);

impl CounterMetric {
    pub fn inc(&self, n: i64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn dec(&self, n: i64) {
        self.0.fetch_sub(n, Ordering::Relaxed);
    }

    pub fn count(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// MeanMetric: a count and a sum.
#[derive(Debug, Default)]
pub struct MeanMetric {
    count: AtomicI64,
    sum: AtomicI64,
}

impl MeanMetric {
    pub fn inc(&self, n: i64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(n, Ordering::Relaxed);
    }

    pub fn count(&self) -> i64 {
        self.count.load(Ordering::Relaxed)
    }

    pub fn sum(&self) -> i64 {
        self.sum.load(Ordering::Relaxed)
    }
}

/// ExponentiallyWeightedMovingAverage: `alpha` weighs each new value.
#[derive(Debug)]
pub struct MovingAverage {
    alpha: f64,
    bits: AtomicU64,
}

impl MovingAverage {
    fn new(alpha: f64, initial: f64) -> Self {
        MovingAverage { alpha, bits: AtomicU64::new(initial.to_bits()) }
    }

    pub fn average(&self) -> f64 {
        f64::from_bits(self.bits.load(Ordering::Relaxed))
    }

    /// addValue: a compare-and-set loop, as the Java one
    pub fn add_value(&self, value: f64) {
        let _ = self.bits.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |bits| {
            let old = f64::from_bits(bits);
            Some((self.alpha * value + (1.0 - self.alpha) * old).to_bits())
        });
    }
}

/// InternalIndexingStats.StatsHolder
#[derive(Debug)]
pub struct IndexingCounters {
    pub index: MeanMetric,
    pub delete: MeanMetric,
    pub index_current: CounterMetric,
    pub index_failed: CounterMetric,
    pub index_failed_due_to_version_conflicts: CounterMetric,
    pub delete_current: CounterMetric,
    pub noop_updates: CounterMetric,
    /// the time indexing threads spent writing indexing buffers (none here:
    /// buffers are written by refreshes and flushes only)
    pub write_indexing_buffer_time: CounterMetric,
    pub recent_index: Mutex<ExponentiallyWeightedMovingRate>,
    pub peak_index: Mutex<f64>,
}

/// ShardSearchStats.StatsHolder
#[derive(Debug)]
pub struct SearchCounters {
    pub query: MeanMetric,
    pub fetch: MeanMetric,
    /// microseconds, as Elasticsearch keeps scroll times
    pub scroll: MeanMetric,
    pub suggest: MeanMetric,
    pub query_current: CounterMetric,
    pub fetch_current: CounterMetric,
    pub scroll_current: CounterMetric,
    pub suggest_current: CounterMetric,
    pub query_failure: CounterMetric,
    pub fetch_failure: CounterMetric,
    pub recent_search_load: Mutex<ExponentiallyWeightedMovingRate>,
}

impl SearchCounters {
    fn new() -> Self {
        SearchCounters {
            query: MeanMetric::default(),
            fetch: MeanMetric::default(),
            scroll: MeanMetric::default(),
            suggest: MeanMetric::default(),
            query_current: CounterMetric::default(),
            fetch_current: CounterMetric::default(),
            scroll_current: CounterMetric::default(),
            suggest_current: CounterMetric::default(),
            query_failure: CounterMetric::default(),
            fetch_failure: CounterMetric::default(),
            recent_search_load: Mutex::new(new_rate(relative_nanos())),
        }
    }
}

/// ShardGetService's metrics
#[derive(Debug, Default)]
pub struct GetCounters {
    pub exists: MeanMetric,
    pub missing: MeanMetric,
    pub current: CounterMetric,
}

/// ShardBulkStats.StatsHolder (ALPHA 0.1)
#[derive(Debug)]
pub struct BulkCounters {
    pub shard_bulk: MeanMetric,
    pub total_size_in_bytes: CounterMetric,
    pub time_in_nanos: MovingAverage,
    pub size_in_bytes: MovingAverage,
}

/// MergeTracking's counters
#[derive(Debug, Default)]
pub struct MergeCounters {
    /// count and total milliseconds
    pub total_merges: MeanMetric,
    pub total_merges_num_docs: CounterMetric,
    pub total_merges_size_in_bytes: CounterMetric,
    pub current_merges: CounterMetric,
    pub current_merges_num_docs: CounterMetric,
    pub current_merges_size_in_bytes: CounterMetric,
    pub total_merge_stopped_time: CounterMetric,
    pub total_merge_throttled_time: CounterMetric,
}

fn new_rate(start_nanos: i64) -> ExponentiallyWeightedMovingRate {
    let lambda = std::f64::consts::LN_2 / RECENT_LOAD_HALF_LIFE.as_nanos() as f64;
    ExponentiallyWeightedMovingRate::new(lambda, start_nanos)
}

/// The figures IndexShard takes when the shard starts: load metrics count
/// from then on.
#[derive(Debug, Clone, Copy)]
pub struct ShardStart {
    pub relative_time_nanos: i64,
    pub indexing_time_nanos: i64,
    pub indexing_execution_time_nanos: i64,
    pub recent_indexing_load: f64,
}

/// One index shard's statistics counters.
#[derive(Debug)]
pub struct ShardMetrics {
    pub indexing: IndexingCounters,
    pub get: GetCounters,
    pub search: SearchCounters,
    /// ShardSearchStats.groupsStats, created on a group's first search
    pub search_groups: Mutex<HashMap<String, Arc<SearchCounters>>>,
    pub open_contexts: CounterMetric,
    pub bulk: BulkCounters,
    /// RefreshMetricUpdater on the internal reader manager: every refresh
    pub refresh: MeanMetric,
    /// RefreshListeners on the external reader manager
    pub external_refresh: MeanMetric,
    pub flush: MeanMetric,
    pub periodic_flush: CounterMetric,
    /// InternalEngine.totalFlushTimeExcludingWaitingOnLock
    pub flush_excluding_lock: MeanMetric,
    /// ShardIndexWarmerService
    pub warmer_current: CounterMetric,
    pub warmer: MeanMetric,
    pub merges: MergeCounters,
    /// The shard's field data cache and its ShardFieldData counters
    pub field_data: crate::fielddata::FieldDataCache,
    /// The shard's request cache counters (the node's cache holds the
    /// entries)
    pub request_cache: Arc<crate::request_cache::ShardRequestCache>,
    /// IndexShard.fieldUsageTracker
    pub field_usage: crate::field_usage::ShardFieldUsageTracker,
    started: Mutex<Option<ShardStart>>,
}

impl Default for ShardMetrics {
    fn default() -> Self {
        let now = relative_nanos();
        ShardMetrics {
            indexing: IndexingCounters {
                index: MeanMetric::default(),
                delete: MeanMetric::default(),
                index_current: CounterMetric::default(),
                index_failed: CounterMetric::default(),
                index_failed_due_to_version_conflicts: CounterMetric::default(),
                delete_current: CounterMetric::default(),
                noop_updates: CounterMetric::default(),
                write_indexing_buffer_time: CounterMetric::default(),
                recent_index: Mutex::new(new_rate(now)),
                peak_index: Mutex::new(0.0),
            },
            get: GetCounters::default(),
            search: SearchCounters::new(),
            search_groups: Mutex::new(HashMap::new()),
            open_contexts: CounterMetric::default(),
            bulk: BulkCounters {
                shard_bulk: MeanMetric::default(),
                total_size_in_bytes: CounterMetric::default(),
                time_in_nanos: MovingAverage::new(0.1, 0.0),
                size_in_bytes: MovingAverage::new(0.1, 0.0),
            },
            refresh: MeanMetric::default(),
            external_refresh: MeanMetric::default(),
            flush: MeanMetric::default(),
            periodic_flush: CounterMetric::default(),
            flush_excluding_lock: MeanMetric::default(),
            warmer_current: CounterMetric::default(),
            warmer: MeanMetric::default(),
            merges: MergeCounters::default(),
            field_data: Default::default(),
            request_cache: Default::default(),
            field_usage: Default::default(),
            started: Mutex::new(None),
        }
    }
}

/// How an index operation ended (Engine.IndexResult's result type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpOutcome {
    Success,
    Failure { version_conflict: bool },
}

impl ShardMetrics {
    /// The relative clock reading the hooks stamp events with.
    pub fn now_nanos() -> i64 {
        relative_nanos()
    }

    /// IndexShard.updateShardState when the routing becomes started:
    /// the load metrics count from now.
    pub fn shard_started(&self) {
        let now = relative_nanos();
        let indexing_time = self.indexing.index.sum();
        let start = ShardStart {
            relative_time_nanos: now,
            indexing_time_nanos: indexing_time,
            indexing_execution_time_nanos: indexing_time + self.indexing.write_indexing_buffer_time.count(),
            recent_indexing_load: self.indexing.recent_index.lock().unwrap().get_rate(now),
        };
        *self.started.lock().unwrap() = Some(start);
    }

    pub fn started(&self) -> Option<ShardStart> {
        *self.started.lock().unwrap()
    }

    /// InternalIndexingStats.preIndex (not for operations replayed from
    /// the translog)
    pub fn pre_index(&self) {
        self.indexing.index_current.inc(1);
    }

    /// InternalIndexingStats.postIndex
    pub fn post_index(&self, took: Duration, outcome: OpOutcome) {
        let i = &self.indexing;
        i.index_current.dec(1);
        match outcome {
            OpOutcome::Success => {
                let took = nanos(took);
                i.index.inc(took);
                i.recent_index.lock().unwrap().add_increment(took as f64, relative_nanos());
            }
            OpOutcome::Failure { version_conflict } => {
                i.index_failed.inc(1);
                if version_conflict {
                    i.index_failed_due_to_version_conflicts.inc(1);
                }
            }
        }
    }

    /// InternalIndexingStats.preDelete
    pub fn pre_delete(&self) {
        self.indexing.delete_current.inc(1);
    }

    /// InternalIndexingStats.postDelete: a failed delete only leaves the
    /// current count.
    pub fn post_delete(&self, took: Duration, success: bool) {
        self.indexing.delete_current.dec(1);
        if success {
            self.indexing.delete.inc(nanos(took));
        }
    }

    /// InternalIndexingStats.noopUpdate
    pub fn noop_update(&self) {
        self.indexing.noop_updates.inc(1);
    }

    /// ShardGetService.get: one get of the shard, timed from `started`.
    pub fn get_done(&self, started: Instant, exists: bool) {
        let took = nanos(started.elapsed());
        if exists {
            self.get.exists.inc(took);
        } else {
            self.get.missing.inc(took);
        }
    }

    /// ShardBulkOperationListener.afterBulk: one shard bulk request.
    pub fn after_bulk(&self, size_in_bytes: i64, took: Duration) {
        let took = nanos(took);
        let b = &self.bulk;
        b.total_size_in_bytes.inc(size_in_bytes);
        b.shard_bulk.inc(took);
        b.time_in_nanos.add_value(took as f64);
        b.size_in_bytes.add_value(size_in_bytes as f64);
    }

    /// RefreshMetricUpdater (every refresh of the internal reader) and
    /// RefreshListeners (the external one, which refreshes the internal
    /// reader first).
    pub fn refreshed(&self, took: Duration, external: bool) {
        self.refresh.inc(nanos(took));
        if external {
            self.external_refresh.inc(nanos(took));
        }
    }

    /// IndexShard.flush's flushMetric (periodicFlushMetric is counted by
    /// the flushes afterWriteOperation and flushOnIdle submit).
    pub fn flushed(&self, took: Duration) {
        self.flush.inc(nanos(took));
    }

    /// ShardIndexWarmerService.onRefresh: a new external reader warmed.
    pub fn warmed(&self, took: Duration) {
        self.warmer.inc(nanos(took));
    }

    /// MergeTracking.mergeStarted and mergeFinished of a merge run to the
    /// end (merges run inline here, so none is current when stats read).
    pub fn merged(&self, total_num_docs: i64, total_bytes_size: i64, took: Duration) {
        let m = &self.merges;
        m.total_merges_num_docs.inc(total_num_docs);
        m.total_merges_size_in_bytes.inc(total_bytes_size);
        m.total_merges.inc(took.as_millis() as i64);
    }

    /// The counters of each group a search names (SearchContext.groupStats).
    fn groups(&self, groups: &[String]) -> Vec<Arc<SearchCounters>> {
        let mut map = self.search_groups.lock().unwrap();
        groups.iter().map(|g| map.entry(g.clone()).or_insert_with(|| Arc::new(SearchCounters::new())).clone()).collect()
    }

    /// ShardSearchStats.computeStats: the total and every group's holder.
    fn each_holder(&self, groups: &[String], f: impl Fn(&SearchCounters)) {
        f(&self.search);
        for g in self.groups(groups) {
            f(&g);
        }
    }

    /// onPreQueryPhase
    pub fn pre_query(&self, groups: &[String], only_suggest: bool) {
        self.each_holder(groups, |h| if only_suggest { h.suggest_current.inc(1) } else { h.query_current.inc(1) });
    }

    /// onQueryPhase / onFailedQueryPhase
    pub fn post_query(&self, groups: &[String], only_suggest: bool, took: Duration, failed: bool) {
        let took = nanos(took);
        self.each_holder(groups, |h| {
            if failed {
                if only_suggest {
                    h.suggest_current.dec(1);
                } else {
                    h.query_current.dec(1);
                    h.query_failure.inc(1);
                }
            } else {
                h.recent_search_load.lock().unwrap().add_increment(took as f64, relative_nanos());
                if only_suggest {
                    h.suggest.inc(took);
                    h.suggest_current.dec(1);
                } else {
                    h.query.inc(took);
                    h.query_current.dec(1);
                }
            }
        });
    }

    /// onPreFetchPhase
    pub fn pre_fetch(&self, groups: &[String]) {
        self.each_holder(groups, |h| h.fetch_current.inc(1));
    }

    /// onFetchPhase / onFailedFetchPhase
    pub fn post_fetch(&self, groups: &[String], took: Duration, failed: bool) {
        let took = nanos(took);
        self.each_holder(groups, |h| {
            h.fetch_current.dec(1);
            if failed {
                h.fetch_failure.inc(1);
            } else {
                h.recent_search_load.lock().unwrap().add_increment(took as f64, relative_nanos());
                h.fetch.inc(took);
            }
        });
    }
}
