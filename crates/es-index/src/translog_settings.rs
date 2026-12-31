// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/IndexSettings.java (INDEX_TRANSLOG_DURABILITY_SETTING, INDEX_TRANSLOG_SYNC_INTERVAL_SETTING,
//     INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE_SETTING, INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE_SETTING,
//     INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE_SETTING, INDEX_TRANSLOG_RETENTION_AGE_SETTING,
//     INDEX_TRANSLOG_RETENTION_SIZE_SETTING, INDEX_SOFT_DELETES_SETTING)
//   index/translog/Translog.java (Durability, DEFAULT_HEADER_SIZE_IN_BYTES)
//   index/translog/TranslogHeader.java (headerSizeInBytes)
//   common/settings/Setting.java (get, enumSetting, timeSetting and byteSizeSetting with bounds:
//     minTimeValueParser, minMaxTimeValueParser, parseByteSize)
//   cluster/metadata/MetadataCreateIndexService.java (validateSoftDeleteSettings,
//     validateTranslogRetentionSettings)
//
// The translog settings of an index: how a write request is made durable
// (index.translog.durability: an fsync before each response, or one every
// index.translog.sync_interval), when the translog is flushed into a commit
// (its size or age since the last flush) and when a generation rolls. The
// retention settings stay registered but an index of this version refuses
// them, as it refuses soft deletes disabled.

use crate::byte_size::{parse_bytes_size_value, ByteSizeValue};
use crate::errors::EsException;
use crate::settings::{parse_bool_setting, parse_time_value, TimeMillis};

pub const INDEX_TRANSLOG_DURABILITY: &str = "index.translog.durability";
pub const INDEX_TRANSLOG_SYNC_INTERVAL: &str = "index.translog.sync_interval";
pub const INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE: &str = "index.translog.flush_threshold_size";
pub const INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE: &str = "index.translog.flush_threshold_age";
pub const INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE: &str = "index.translog.generation_threshold_size";
pub const INDEX_TRANSLOG_RETENTION_AGE: &str = "index.translog.retention.age";
pub const INDEX_TRANSLOG_RETENTION_SIZE: &str = "index.translog.retention.size";
pub const INDEX_SOFT_DELETES_ENABLED: &str = "index.soft_deletes.enabled";

/// The translog settings, all dynamic.
pub const TRANSLOG_SETTINGS: [&str; 7] = [
    INDEX_TRANSLOG_DURABILITY,
    INDEX_TRANSLOG_SYNC_INTERVAL,
    INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE,
    INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE,
    INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE,
    INDEX_TRANSLOG_RETENTION_AGE,
    INDEX_TRANSLOG_RETENTION_SIZE,
];

/// Translog.DEFAULT_HEADER_SIZE_IN_BYTES: TranslogHeader.headerSizeInBytes
/// of a 22-character translog UUID: the codec header of "translog" (17),
/// the UUID with its length (4 + 22), the primary term (8) and the
/// header checksum (4). An empty translog occupies this much; a threshold
/// at or below it would flush or roll forever, so the minimum is one more.
pub(crate) const DEFAULT_HEADER_SIZE_IN_BYTES: i64 = 55;

/// Translog.Durability
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// synced on an interval (index.translog.sync_interval)
    Async,
    /// synced before each write request answers
    Request,
}

/// The translog settings an index's shards apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslogSettings {
    pub durability: Durability,
    pub sync_interval_ms: TimeMillis,
    pub flush_threshold_size: i64,
    pub flush_threshold_age_ms: TimeMillis,
    pub generation_threshold_size: i64,
}

impl Default for TranslogSettings {
    fn default() -> Self {
        TranslogSettings {
            durability: Durability::Request,
            sync_interval_ms: 5_000,
            // 10gb: 20% of the recommended 50gb shard, bounding the
            // translog's disk overhead
            flush_threshold_size: 10 * 1024 * 1024 * 1024,
            // a minute: roughly the longest translog replay
            flush_threshold_age_ms: 60_000,
            generation_threshold_size: 64 * 1024 * 1024,
        }
    }
}

/// Setting.enumSetting's parser: Enum.valueOf of the upper-cased value.
fn parse_durability(value: &str) -> Result<Durability, EsException> {
    match value.to_uppercase().as_str() {
        "ASYNC" => Ok(Durability::Async),
        "REQUEST" => Ok(Durability::Request),
        other => Err(EsException::illegal_argument(format!(
            "No enum constant org.elasticsearch.index.translog.Translog.Durability.{other}"
        ))),
    }
}

/// Setting.timeSetting with a minimum (minTimeValueParser) and, when
/// given, a maximum (minMaxTimeValueParser); the bounds as their string
/// representations.
fn time_setting(value: &str, key: &str, min: (TimeMillis, &str), max: Option<(TimeMillis, &str)>) -> Result<TimeMillis, EsException> {
    let millis = parse_time_value(value, key)?;
    if millis < min.0 {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{value}] for setting [{key}], must be >= [{}]",
            min.1
        )));
    }
    if let Some((max, rep)) = max {
        if millis > max {
            return Err(EsException::illegal_argument(format!(
                "failed to parse value [{value}] for setting [{key}], must be <= [{rep}]"
            )));
        }
    }
    Ok(millis)
}

/// Setting.get over ByteSizeValue.parseBytesSizeValue: a parse failure
/// (ElasticsearchParseException) becomes an IllegalArgumentException with
/// its message, caused by it.
pub(crate) fn bytes_setting(value: &str, key: &str) -> Result<ByteSizeValue, EsException> {
    parse_bytes_size_value(value, key).map_err(|e| {
        if e.error_type == "parse_exception" {
            EsException::illegal_argument(e.reason.clone()).with_cause(e)
        } else {
            e
        }
    })
}

/// Setting.parseByteSize: a size of at least one byte more than an empty
/// translog, at most Long.MAX_VALUE bytes.
fn threshold_size(value: &str, key: &str) -> Result<i64, EsException> {
    let size = bytes_setting(value, key)?;
    let min = DEFAULT_HEADER_SIZE_IN_BYTES + 1;
    if size.bytes < min {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{value}] for setting [{key}], must be >= [{min}b]"
        )));
    }
    Ok(size.bytes)
}

/// Setting.get of one of TRANSLOG_SETTINGS or index.soft_deletes.enabled:
/// the value parsed and checked against the setting's bounds.
pub fn validate_setting(key: &str, value: &str) -> Result<(), EsException> {
    match key {
        INDEX_TRANSLOG_DURABILITY => parse_durability(value).map(|_| ()),
        INDEX_TRANSLOG_SYNC_INTERVAL => time_setting(value, key, (100, "100ms"), None).map(|_| ()),
        INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE | INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE => threshold_size(value, key).map(|_| ()),
        INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE => time_setting(value, key, (1_000, "1s"), Some((3_600_000, "1h"))).map(|_| ()),
        INDEX_TRANSLOG_RETENTION_AGE => time_setting(value, key, (-1, "-1"), None).map(|_| ()),
        INDEX_TRANSLOG_RETENTION_SIZE => bytes_setting(value, key).map(|_| ()),
        INDEX_SOFT_DELETES_ENABLED => parse_bool_setting(value).map(|_| ()),
        _ => unreachable!("not a translog setting: {key}"),
    }
}

/// The translog settings of an index whose settings `get` reads (values
/// validated when they were set).
pub fn translog_settings(get: &dyn Fn(&str) -> Option<String>) -> Result<TranslogSettings, EsException> {
    let mut out = TranslogSettings::default();
    if let Some(v) = get(INDEX_TRANSLOG_DURABILITY) {
        out.durability = parse_durability(&v)?;
    }
    if let Some(v) = get(INDEX_TRANSLOG_SYNC_INTERVAL) {
        out.sync_interval_ms = time_setting(&v, INDEX_TRANSLOG_SYNC_INTERVAL, (100, "100ms"), None)?;
    }
    if let Some(v) = get(INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE) {
        out.flush_threshold_size = threshold_size(&v, INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE)?;
    }
    if let Some(v) = get(INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE) {
        out.flush_threshold_age_ms =
            time_setting(&v, INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE, (1_000, "1s"), Some((3_600_000, "1h")))?;
    }
    if let Some(v) = get(INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE) {
        out.generation_threshold_size = threshold_size(&v, INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE)?;
    }
    Ok(out)
}

/// MetadataCreateIndexService.validateSoftDeleteSettings: an index of
/// this version always keeps soft deletes.
pub fn validate_soft_deletes(get: &dyn Fn(&str) -> Option<String>) -> Result<(), EsException> {
    if let Some(v) = get(INDEX_SOFT_DELETES_ENABLED) {
        if !parse_bool_setting(&v)? {
            return Err(EsException::illegal_argument(
                "Creating indices with soft-deletes disabled is no longer supported. \
                 Please do not specify a value for setting [index.soft_deletes.enabled].",
            ));
        }
    }
    Ok(())
}

/// MetadataCreateIndexService.validateTranslogRetentionSettings for an
/// index created on or after 8.0 (every index this node creates or
/// updates): the retention settings may not be set at all.
pub fn validate_translog_retention(exists: &dyn Fn(&str) -> bool) -> Result<(), EsException> {
    if exists(INDEX_TRANSLOG_RETENTION_AGE) || exists(INDEX_TRANSLOG_RETENTION_SIZE) {
        return Err(EsException::illegal_argument(
            "Translog retention settings [index.translog.retention.age] and [index.translog.retention.size] \
             are no longer supported. Please do not specify values for these settings",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_the_setting_definitions() {
        assert_eq!(parse_durability("Async").unwrap(), Durability::Async);
        let e = validate_setting(INDEX_TRANSLOG_DURABILITY, "never").unwrap_err();
        assert_eq!(e.reason, "No enum constant org.elasticsearch.index.translog.Translog.Durability.NEVER");
        let e = validate_setting(INDEX_TRANSLOG_SYNC_INTERVAL, "50ms").unwrap_err();
        assert_eq!(e.reason, "failed to parse value [50ms] for setting [index.translog.sync_interval], must be >= [100ms]");
        let e = validate_setting(INDEX_TRANSLOG_FLUSH_THRESHOLD_AGE, "2h").unwrap_err();
        assert_eq!(e.reason, "failed to parse value [2h] for setting [index.translog.flush_threshold_age], must be <= [1h]");
        let e = validate_setting(INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE, "55b").unwrap_err();
        assert_eq!(e.reason, "failed to parse value [55b] for setting [index.translog.flush_threshold_size], must be >= [56b]");
        assert!(validate_setting(INDEX_TRANSLOG_GENERATION_THRESHOLD_SIZE, "56b").is_ok());
        let e = validate_setting(INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE, "12").unwrap_err();
        assert_eq!(e.error_type, "illegal_argument_exception");
        assert_eq!(e.caused_by.as_ref().unwrap().error_type, "parse_exception");
        let s = translog_settings(&|k| (k == INDEX_TRANSLOG_FLUSH_THRESHOLD_SIZE).then(|| "512MB".to_string())).unwrap();
        assert_eq!(s.flush_threshold_size, 512 * 1024 * 1024);
    }
}
