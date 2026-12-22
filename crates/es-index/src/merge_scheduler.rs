// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/MergeSchedulerConfig.java (MAX_THREAD_COUNT_SETTING, MAX_MERGE_COUNT_SETTING,
//     AUTO_THROTTLE_SETTING)
//   index/engine/ThreadPoolMergeScheduler.java (the MergeTracking rate: unlimited without
//     auto throttle)
//   common/settings/Setting.java (parseInt with a minimum, boolSetting)

//! The merge scheduler settings of an index. Merges run inline on this
//! node, never queued on a merge thread pool (DIVERGENCES D-0039), so the
//! thread and merge counts have nothing to bound: they are validated and
//! kept with the index, as ES keeps them. Auto throttling shows in the
//! merge stats: a shard that does not throttle reports an unlimited rate.

use crate::errors::EsException;

use crate::settings::{parse_bool_setting, parse_int_setting};

/// MergeSchedulerConfig.MAX_THREAD_COUNT_SETTING
pub const INDEX_MERGE_SCHEDULER_MAX_THREAD_COUNT: &str = "index.merge.scheduler.max_thread_count";
/// MergeSchedulerConfig.MAX_MERGE_COUNT_SETTING
pub const INDEX_MERGE_SCHEDULER_MAX_MERGE_COUNT: &str = "index.merge.scheduler.max_merge_count";
/// MergeSchedulerConfig.AUTO_THROTTLE_SETTING
pub const INDEX_MERGE_SCHEDULER_AUTO_THROTTLE: &str = "index.merge.scheduler.auto_throttle";

/// The merge scheduler settings, all Property.Dynamic and IndexScope.
pub const MERGE_SCHEDULER_SETTINGS: [&str; 3] = [
    INDEX_MERGE_SCHEDULER_MAX_THREAD_COUNT,
    INDEX_MERGE_SCHEDULER_MAX_MERGE_COUNT,
    INDEX_MERGE_SCHEDULER_AUTO_THROTTLE,
];

pub fn is_merge_scheduler_setting(key: &str) -> bool {
    MERGE_SCHEDULER_SETTINGS.contains(&key)
}

/// Setting.get of one of MERGE_SCHEDULER_SETTINGS: the counts are
/// Setting.parseInt(s, 1, key), auto throttle a boolean. Any pair of
/// counts is accepted: setMaxThreadAndMergeCount caps the thread count at
/// the merge count rather than failing.
pub fn validate_setting(key: &str, value: &str) -> Result<(), EsException> {
    match key {
        INDEX_MERGE_SCHEDULER_MAX_THREAD_COUNT | INDEX_MERGE_SCHEDULER_MAX_MERGE_COUNT => {
            parse_int_setting(value, 1, i32::MAX as i64, key).map(|_| ())
        }
        INDEX_MERGE_SCHEDULER_AUTO_THROTTLE => parse_bool_setting(value).map(|_| ()),
        _ => unreachable!("not a merge scheduler setting: {key}"),
    }
}

/// MergeSchedulerConfig.isAutoThrottle for an index whose settings `get`
/// reads (values validated when they were set; default true).
pub fn auto_throttle(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_MERGE_SCHEDULER_AUTO_THROTTLE).map_or(true, |v| parse_bool_setting(&v).unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_need_one_and_throttle_a_boolean() {
        assert!(validate_setting(INDEX_MERGE_SCHEDULER_MAX_THREAD_COUNT, "1").is_ok());
        assert!(validate_setting(INDEX_MERGE_SCHEDULER_MAX_MERGE_COUNT, "10").is_ok());
        let e = validate_setting(INDEX_MERGE_SCHEDULER_MAX_MERGE_COUNT, "0").unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse value [0] for setting [index.merge.scheduler.max_merge_count] must be >= 1"
        );
        assert!(validate_setting(INDEX_MERGE_SCHEDULER_MAX_THREAD_COUNT, "x").is_err());
        assert!(validate_setting(INDEX_MERGE_SCHEDULER_AUTO_THROTTLE, "false").is_ok());
        assert!(validate_setting(INDEX_MERGE_SCHEDULER_AUTO_THROTTLE, "no").is_err());
        assert!(auto_throttle(&|_| None));
        assert!(!auto_throttle(&|_| Some("false".into())));
    }
}
