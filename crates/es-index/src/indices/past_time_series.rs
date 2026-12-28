// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportPastTimeSeriesIndexCreationAction.java
//     (masterOperation, PastTimeSeriesIndexCreationExecutor.executeTask,
//     retrieveSortedTimeWindows, validateDataStream, GAP_FILL_THRESHOLD)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateDataStreamService.java
//     (createPastBackingIndex)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (unsafeAddBackingIndex, selectTimeSeriesWriteIndex)
//
// A time_series data stream only takes documents whose timestamp falls in
// one of its backing indices' time ranges. With
// data_stream.past_tsdb_index_creation_enabled, a bulk request that holds
// older documents first has backing indices created for them: each covers
// one interval (data_streams.past_tsdb_index_interval), counted back from
// the start of the next existing range, or fills the gap between two
// ranges when that gap is at most 1.3 intervals. A past backing index
// joins the data stream first in its indices, with the next generation in
// its name and the data stream's generation; it is hidden and its
// lifecycle counts its age from its end.
//
// Elasticsearch creates all of a request's past indices in one cluster
// state update; this node publishes each index as it creates it (the
// single node's indices service holds the cluster state lock for each).
// Elasticsearch also sets index.lifecycle.indexing_complete on a past
// index unless the node runs in data stream lifecycle only mode: an ILM
// setting this node does not have (DIVERGENCES D-0127).

use super::*;

/// TransportPastTimeSeriesIndexCreationAction.GAP_FILL_THRESHOLD
const GAP_FILL_THRESHOLD: f64 = 1.3;

/// PastTimeSeriesIndexCreationAction.Response: the timestamps a backing
/// index covers (already, or by an index created now), those rejected with
/// the reason, and the indices created.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PastIndicesOutcome {
    pub covered: Vec<i64>,
    pub rejected: Vec<(i64, String)>,
    pub created: Vec<String>,
}

/// TransportPastTimeSeriesIndexCreationAction.CoveredTimeWindow
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    start: i64,
    end: i64,
}

/// retrieveSortedTimeWindows: the backing indices' ranges sorted by start
/// and joined where one ends where the next starts, oldest first.
fn sorted_time_windows(mut ranges: Vec<Window>) -> Vec<Window> {
    ranges.sort_by_key(|w| w.start);
    let mut joined: Vec<Window> = Vec::new();
    let mut current: Option<Window> = None;
    for next in ranges.iter().rev() {
        current = Some(match current {
            None => *next,
            Some(c) if c.start == next.end => Window { start: next.start, end: c.end },
            Some(c) => {
                joined.push(c);
                *next
            }
        });
    }
    joined.extend(current);
    joined.reverse();
    joined
}

/// executeTask's choice of the new index's range for `ts`, which no window
/// covers: the gap between the previous and next windows when one index
/// fills it, else the interval counted back from the next window's start
/// that holds `ts` (not reaching before the previous window's end).
fn past_index_range(previous: Option<Window>, next: Window, ts: i64, interval_ms: i64) -> (i64, i64) {
    if let Some(p) = previous {
        if next.start - p.end <= (interval_ms as f64 * GAP_FILL_THRESHOLD) as i64 {
            return (p.end, next.start);
        }
    }
    let jumps = (next.start - ts - 1) / interval_ms;
    let end = next.start - jumps * interval_ms;
    let mut start = end - interval_ms;
    if let Some(p) = previous {
        start = start.max(p.end);
    }
    (start, end)
}

impl IndicesService {
    /// The time range of a time_series index this node serves (None for an
    /// index in another mode, or one without both bounds).
    fn time_series_range(&self, index: &str) -> Option<Window> {
        let svc = self.get(index)?;
        let mode = svc.setting_text(crate::settings::INDEX_MODE)?;
        if !mode.eq_ignore_ascii_case("time_series") {
            return None;
        }
        let bound = |key: &str| svc.setting_text(key).and_then(|t| crate::time_series::parse_date_setting(key, &t).ok());
        Some(Window {
            start: bound(crate::time_series::INDEX_TIME_SERIES_START_TIME)?,
            end: bound(crate::time_series::INDEX_TIME_SERIES_END_TIME)?,
        })
    }

    /// validateDataStream
    fn validate_past_data_stream<'a>(&self, name: &str, streams: &'a DataStreams) -> Result<&'a crate::gateway::DataStreamInfo, EsException> {
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::new("resource_not_found_exception", format!("Data stream [{name}] not found"), 404));
        };
        if ds.replicated {
            return Err(EsException::illegal_argument(format!(
                "Cannot create past TSDB backing index for replicated data stream [{name}]"
            )));
        }
        if ds.system {
            return Err(EsException::illegal_argument(format!("Cannot create past TSDB backing index for system data stream [{name}]")));
        }
        if ds.index_mode.as_deref() != Some("time_series") {
            let mode = ds.index_mode.as_deref().unwrap_or("null");
            return Err(EsException::illegal_argument(format!(
                "Cannot create past TSDB backing index for data stream [{name}] with mode [{mode}], it needs to be a time series data stream."
            )));
        }
        if !ds.indices.last().is_some_and(|w| self.time_series_range(w).is_some()) {
            return Err(EsException::new(
                "illegal_state_exception",
                format!(
                    "Cannot create past TSDB backing index for data stream [{name}] because it requires to have yet at least one time series backing index. Please rollover first."
                ),
                500,
            ));
        }
        Ok(ds)
    }

    /// TransportPastTimeSeriesIndexCreationAction for the timestamps of a
    /// bulk request's documents into the time_series data stream `name`:
    /// those no backing index covers get one, unless they are after the
    /// request's start or before `eligible_window_start` (-1: no start; the
    /// eligible write window of TimeSeriesEligibleWriteWindowLocator). A
    /// failure (the data stream invalid, an index that cannot be created)
    /// fails the whole request.
    #[allow(clippy::too_many_arguments)]
    pub fn create_past_time_series_indices(
        &self,
        name: &str,
        timestamps: &[i64],
        request_start: i64,
        eligible_window_start: i64,
        interval_ms: i64,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<PastIndicesOutcome, EsException> {
        let mut outcome = PastIndicesOutcome::default();
        // masterOperation: the timestamps already covered answer at once
        let mut remaining: Vec<i64> = {
            let gateway = self.gateway.lock().unwrap();
            let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
            let ds = self.validate_past_data_stream(name, &streams)?;
            let mut remaining = Vec::new();
            for &ts in timestamps {
                let covered = ds.indices.iter().rev().any(|i| self.time_series_range(i).is_some_and(|w| w.start <= ts && ts < w.end));
                match covered {
                    true => outcome.covered.push(ts),
                    false => remaining.push(ts),
                }
            }
            remaining
        };
        if remaining.is_empty() {
            return Ok(outcome);
        }
        remaining.sort_unstable();
        remaining.dedup();
        // executeTask
        let mut stack = {
            let gateway = self.gateway.lock().unwrap();
            let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
            let ds = self.validate_past_data_stream(name, &streams)?;
            sorted_time_windows(ds.indices.iter().filter_map(|i| self.time_series_range(i)).collect())
        };
        if stack.is_empty() {
            return Err(EsException::new(
                "illegal_state_exception",
                format!(
                    "Cannot create past TSDB backing index for data stream [{name}] because it has no time series backing index. Please rollover first."
                ),
                500,
            ));
        }
        // the stack's top is its first element (the oldest window)
        stack.reverse();
        let mut previous: Option<Window> = None;
        for ts in remaining {
            if ts > request_start {
                outcome.rejected.push((
                    ts,
                    format!(
                        "the document timestamp [{}] is after the request start time [{}]",
                        crate::time_series::instant_text(ts),
                        crate::time_series::instant_text(request_start)
                    ),
                ));
                continue;
            }
            if eligible_window_start > 0 && ts < eligible_window_start {
                outcome.rejected.push((
                    ts,
                    format!(
                        "the document timestamp [{}] is earlier than the lifecycle permits writes, starting [{}]",
                        crate::time_series::instant_text(ts),
                        crate::time_series::instant_text(eligible_window_start)
                    ),
                ));
                continue;
            }
            while stack.last().is_some_and(|w| w.end <= ts) {
                previous = stack.pop();
            }
            let next = *stack.last().expect("there should always be a next index, ultimately the write index");
            if next.start <= ts {
                outcome.covered.push(ts);
                continue;
            }
            let (start, end) = past_index_range(previous, next, ts, interval_ms);
            let gateway = self.gateway.lock().unwrap();
            let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
            let generation = self.validate_past_data_stream(name, &streams)?.generation + 1;
            let index = crate::data_streams::default_backing_index_name(name, generation, start);
            // createPastBackingIndex: the range, the origination date and
            // the hidden flag; the data stream's template as the matching one
            let mut settings = BTreeMap::new();
            let text = |v: String| crate::settings::SettingRaw::Str(v);
            settings.insert(
                crate::time_series::INDEX_TIME_SERIES_START_TIME.to_string(),
                text(crate::time_series_provider::format_bound(start)),
            );
            settings.insert(crate::time_series::INDEX_TIME_SERIES_END_TIME.to_string(), text(crate::time_series_provider::format_bound(end)));
            settings.insert(crate::settings::INDEX_LIFECYCLE_ORIGINATION_DATE.to_string(), text(end.to_string()));
            settings.insert(crate::settings::INDEX_HIDDEN.to_string(), text("true".to_string()));
            let create = CreateIndexRequest {
                name: index.clone(),
                settings,
                data_stream: Some(name.to_string()),
                data_stream_generation: Some(generation),
                past_backing_index: true,
                ..Default::default()
            };
            self.create_index_locked(gateway, &create, validate_filter, resolve_date_math, None, None)?;
            outcome.created.push(index);
            stack.push(Window { start, end });
            outcome.covered.push(ts);
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn w(start: i64, end: i64) -> Window {
        Window { start, end }
    }

    #[test]
    fn adjoining_ranges_join_into_one_window() {
        let windows = sorted_time_windows(vec![w(30, 40), w(10, 20), w(20, 30), w(50, 60)]);
        assert_eq!(windows, vec![w(10, 40), w(50, 60)]);
        assert_eq!(sorted_time_windows(Vec::new()), Vec::new());
    }

    #[test]
    fn past_ranges_count_back_from_the_next_window() {
        // the example of executeTask: [06-19T09:12, ...) covers nothing on
        // 06-17T02:02:02, so two intervals are jumped
        let next_start = 1_781_860_320_000; // 2026-06-19T09:12:00Z
        let ts = 1_781_661_722_000; // 2026-06-17T02:02:02Z
        let (start, end) = past_index_range(None, w(next_start, next_start + 2 * DAY), ts, DAY);
        assert_eq!((start, end), (next_start - 3 * DAY, next_start - 2 * DAY));
        // a gap of at most 1.3 intervals is filled by one index
        let (start, end) = past_index_range(Some(w(0, 10 * DAY)), w(11 * DAY + DAY / 4, 20 * DAY), 10 * DAY + 5, DAY);
        assert_eq!((start, end), (10 * DAY, 11 * DAY + DAY / 4));
        // a wider gap is tiled, not reaching before the previous window
        let (start, end) = past_index_range(Some(w(0, 10 * DAY + DAY / 2)), w(12 * DAY, 20 * DAY), 10 * DAY + DAY / 2 + 1, DAY);
        assert_eq!((start, end), (10 * DAY + DAY / 2, 11 * DAY));
    }
}
