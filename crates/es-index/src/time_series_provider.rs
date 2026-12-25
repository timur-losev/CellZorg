// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/TimeSeriesIndexSettingsProvider.java
//     (provideAdditionalSettings, onUpdateMappings, findDimensionFields, extractPath)
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/DataStreamsPlugin.java
//     (LOOK_AHEAD_TIME, LOOK_BACK_TIME, TIME_SERIES_POLL_INTERVAL, getLookAheadTime,
//     additionalLookAheadTimeValidation)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperService.java
//     (INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES_SETTING)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java (getCanonicalTimestampBound)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (fromMapping, collect, the
//     field and object mappers' maps)
//   server/src/main/java/org/elasticsearch/index/mapper/PassThroughObjectMapper.java (containsDimensions)
//   server/src/main/java/org/elasticsearch/index/mapper/DynamicTemplate.java (isTimeSeriesDimension,
//     pathMatch)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataMappingService.java (applyRequest:
//     the providers' settings on a mapping update)
//
// The settings a time_series data stream's backing index gets from its
// template: its time range, the defaults of the time series indices of
// this version, and which dimension paths it lists in index.dimensions;
// and how a mapping update changes that list.
//
// The list's order is a contract (it shows in the index's settings) that
// comes from a JVM artifact: findDimensionFields walks MappingLookup's
// field mappers, a java.util.HashMap keyed by full path, which iterates
// by bucket: String.hashCode spread (h ^ h >>> 16) masked by the table
// size, the table doubling from 16 whenever it holds more than three
// quarters of its size. The table holds the metadata mappers too: a
// time_series index of a 9.6.0 node of the default distribution has 18 of
// them (measured: the order of two dimensions whose buckets differ between
// 32 and 64 entries flips when the mapping holds the 25th entry). Within a
// bucket the order is that of insertion, which follows ObjectMapper's
// Map.copyOf iteration, randomized per JVM: here, the mapping's order.
// The JDK's HashMap is reproduced from its observable behaviour; no JDK
// code is copied.

use es_data::mapping::Mapping;

use crate::errors::EsException;
use crate::settings::{SettingRaw, INDEX_DIMENSIONS};
use crate::time_series::{INDEX_MAPPING_SYNTHETIC_ID, INDEX_TIME_SERIES_END_TIME, INDEX_TIME_SERIES_START_TIME};

/// DataStreamsPlugin.LOOK_AHEAD_TIME (index scope, dynamic; 9m, between 1m
/// and 7d, effectively at most 2h)
pub const INDEX_LOOK_AHEAD_TIME: &str = "index.look_ahead_time";
/// DataStreamsPlugin.LOOK_BACK_TIME (index scope, dynamic; 2h, between 1m
/// and 7d)
pub const INDEX_LOOK_BACK_TIME: &str = "index.look_back_time";
/// MapperService.INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES_SETTING (index
/// scope, dynamic, false)
pub const INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES: &str = "index.mapping.combine_dynamic_updates";
/// DataStreamsPlugin.MAX_LOOK_AHEAD_TIME
const MAX_LOOK_AHEAD_MS: i64 = 2 * 3_600_000;
const MINUTE_MS: i64 = 60_000;
const SEVEN_DAYS_MS: i64 = 7 * 24 * 3_600_000;

/// IndexVersions gating the provider's defaults
const TSID_CREATED_DURING_ROUTING: i32 = es_data::tsid::TSID_CREATED_DURING_ROUTING;
const TIME_SERIES_USE_SYNTHETIC_ID_DEFAULT_PROD: i32 = 9_093_000;
const TIME_SERIES_DISABLE_SEQUENCE_NUMBERS_DEFAULT: i32 = 9_094_000;
const TIME_SERIES_COMBINE_DYNAMIC_UPDATES_DEFAULT: i32 = 9_123_000;

/// Setting.timeSetting's parser for the look-ahead and look-back times:
/// the value in milliseconds, between 1m and 7d.
pub fn parse_look_time(key: &str, text: &str) -> Result<i64, EsException> {
    let ms = crate::settings::parse_time_value(text, key)?;
    if ms < MINUTE_MS {
        return Err(EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{key}], must be >= [1m]")));
    }
    if ms > SEVEN_DAYS_MS {
        return Err(EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{key}], must be <= [7d]")));
    }
    Ok(ms)
}

/// DataStreamsPlugin.TIME_SERIES_POLL_INTERVAL's default: the node and
/// cluster setting time_series.poll_interval is not taken by this node
/// (refused as an unknown setting), so it is always 3m.
pub const TIME_SERIES_POLL_INTERVAL_MS: i64 = 3 * MINUTE_MS;

/// DataStreamsPlugin.additionalLookAheadTimeValidation, run when an index's
/// look-ahead time is updated: it is at least the poll interval.
pub fn validate_look_ahead_update(text: &str) -> Result<(), EsException> {
    let ms = crate::settings::parse_time_value(text, INDEX_LOOK_AHEAD_TIME)?;
    if ms < TIME_SERIES_POLL_INTERVAL_MS {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{}] for setting [{INDEX_LOOK_AHEAD_TIME}], must be lower than setting [time_series.poll_interval] which is [3m]",
            crate::settings::time_value_string(text, INDEX_LOOK_AHEAD_TIME)?
        )));
    }
    Ok(())
}

/// DataStreamsPlugin.getLookAheadTime: the look-ahead time of settings,
/// at most two hours.
pub fn look_ahead_ms(get: &dyn Fn(&str) -> Option<String>) -> Result<i64, EsException> {
    let ms = match get(INDEX_LOOK_AHEAD_TIME) {
        Some(text) => parse_look_time(INDEX_LOOK_AHEAD_TIME, &text)?,
        None => 9 * MINUTE_MS,
    };
    Ok(ms.min(MAX_LOOK_AHEAD_MS))
}

fn look_back_ms(get: &dyn Fn(&str) -> Option<String>) -> Result<i64, EsException> {
    match get(INDEX_LOOK_BACK_TIME) {
        Some(text) => parse_look_time(INDEX_LOOK_BACK_TIME, &text),
        None => Ok(2 * 3_600_000),
    }
}

/// DataStream.getCanonicalTimestampBound: truncated to the second.
pub fn canonical_bound(ms: i64) -> i64 {
    ms - ms.rem_euclid(1_000)
}

/// DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER.format of an instant.
pub fn format_bound(ms: i64) -> String {
    es_data::date::default_formatter().format_millis(ms).unwrap_or_else(|_| ms.to_string())
}

/// What the provider knows of the data stream a backing index is made for
/// (ProjectMetadata.dataStreams().get(dataStreamName)).
#[derive(Debug, Clone, PartialEq)]
pub enum ExistingDataStream {
    /// no such data stream yet (or a standard one): the first time series
    /// index
    None,
    /// a time_series data stream: its write index and that index's end
    /// time, if set
    TimeSeries { write_index: String, end_ms: Option<i64> },
    /// another index mode (an invalid migration the rollover refuses)
    Other,
}

/// TimeSeriesIndexSettingsProvider.provideAdditionalSettings for a backing
/// index of a data stream whose template is in the time_series mode:
/// `settings` reads the template's and the request's settings, `mapping`
/// is the template's mappings composed (None when there are none).
pub fn provide_additional_settings(
    existing: &ExistingDataStream,
    resolved_at_ms: i64,
    settings: &dyn Fn(&str) -> Option<String>,
    mapping: Option<&Mapping>,
    index_version: i32,
) -> Result<Vec<(String, SettingRaw)>, EsException> {
    let mut out: Vec<(String, SettingRaw)> = Vec::new();
    let look_ahead = look_ahead_ms(settings)?;
    let look_back = look_back_ms(settings)?;
    let (start, end) = match existing {
        ExistingDataStream::Other => return Ok(out),
        ExistingDataStream::None => {
            (canonical_bound(resolved_at_ms - look_back), canonical_bound(resolved_at_ms + look_ahead))
        }
        ExistingDataStream::TimeSeries { write_index, end_ms } => {
            let Some(start) = *end_ms else {
                return Err(EsException::new(
                    "illegal_state_exception",
                    format!("backing index [{write_index}] in tsdb mode doesn't have the [{INDEX_TIME_SERIES_END_TIME}] index setting"),
                    500,
                ));
            };
            let end = if start > resolved_at_ms { start + look_ahead } else { resolved_at_ms + look_ahead };
            (start, canonical_bound(end))
        }
    };
    out.push((INDEX_TIME_SERIES_START_TIME.into(), SettingRaw::Str(format_bound(start))));
    out.push((INDEX_TIME_SERIES_END_TIME.into(), SettingRaw::Str(format_bound(end))));
    let has = |k: &str| settings(k).is_some();
    // SUPPORT_SEQ_NO_DISABLED and SUPPORT_SYNTHETIC_ID: true (node settings
    // this node does not take)
    if index_version >= TIME_SERIES_DISABLE_SEQUENCE_NUMBERS_DEFAULT && !has(crate::settings::INDEX_DISABLE_SEQUENCE_NUMBERS) {
        out.push((crate::settings::INDEX_DISABLE_SEQUENCE_NUMBERS.into(), SettingRaw::Str("true".into())));
    }
    if index_version >= TIME_SERIES_USE_SYNTHETIC_ID_DEFAULT_PROD && !has(INDEX_MAPPING_SYNTHETIC_ID) {
        out.push((INDEX_MAPPING_SYNTHETIC_ID.into(), SettingRaw::Str("true".into())));
    }
    if index_version >= TIME_SERIES_COMBINE_DYNAMIC_UPDATES_DEFAULT && !has(INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES) {
        out.push((INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES.into(), SettingRaw::Str("true".into())));
    }
    if let (false, Some(mapping)) = (has(crate::settings::INDEX_ROUTING_PATH), mapping) {
        let (dimensions, matches_all_dimensions) = find_dimension_fields(mapping);
        if !dimensions.is_empty() {
            let strategy_enabled = match settings(crate::settings::INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED) {
                Some(text) => crate::settings::parse_bool_setting(&text)?,
                None => true,
            };
            let key = if matches_all_dimensions && strategy_enabled && index_version >= TSID_CREATED_DURING_ROUTING {
                INDEX_DIMENSIONS
            } else {
                crate::settings::INDEX_ROUTING_PATH
            };
            out.push((key.into(), SettingRaw::List(dimensions)));
        }
    }
    Ok(out)
}

/// The metadata field mappers of a time_series index of a 9.6.0 node
/// (default distribution), which share MappingLookup's map with the field
/// mappers.
const TIME_SERIES_METADATA_MAPPERS: usize = 18;

/// String.hashCode: over UTF-16 code units.
fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

/// The table size of a java.util.HashMap built with `new HashMap<>()` once
/// it holds `entries` entries.
fn hash_map_capacity(entries: usize) -> usize {
    let mut capacity = 16;
    while entries > capacity * 3 / 4 {
        capacity *= 2;
    }
    capacity
}

/// The iteration order of a java.util.HashMap of `entries` entries over
/// the given keys (inserted in this order).
fn hash_map_order(keys: Vec<String>, entries: usize) -> Vec<String> {
    let mask = hash_map_capacity(entries) - 1;
    let bucket = |k: &str| {
        let h = java_string_hash(k) as u32;
        ((h ^ (h >> 16)) as usize) & mask
    };
    let mut keyed: Vec<(usize, usize, String)> = keys.into_iter().enumerate().map(|(i, k)| (bucket(&k), i, k)).collect();
    keyed.sort();
    keyed.into_iter().map(|(_, _, k)| k).collect()
}

/// TimeSeriesIndexSettingsProvider.findDimensionFields(dimensions,
/// documentMapper): the dimension paths of a time_series mapping, and
/// whether they match every potential dimension field (false when a
/// dynamic template defines dimensions).
pub fn find_dimension_fields(mapping: &Mapping) -> (Vec<String>, bool) {
    let mut dimensions: Vec<String> = Vec::new();
    // the pass-through objects that contain dimensions add "<path>.*", in
    // the order of MappingLookup.objectMappers (a HashMap by full path)
    let objects = mapping.object_paths();
    let entries = objects.len();
    for path in hash_map_order(objects.into_iter().map(str::to_string).collect(), entries) {
        if mapping.object(&path).is_some_and(|o| o.passthrough.is_some_and(|pt| pt.dimensions == Some(true))) {
            dimensions.push(format!("{path}.*"));
        }
    }
    let mut matches_all_dimensions = true;
    for template in mapping.dynamic_templates.iter().flatten() {
        if !template.is_time_series_dimension() {
            continue;
        }
        matches_all_dimensions = false;
        dimensions.extend(template.path_match().iter().cloned());
    }
    let fields = mapping.field_dimensions();
    let entries = TIME_SERIES_METADATA_MAPPERS + fields.len() + mapping.field_alias_count();
    let is_dimension: std::collections::HashMap<&str, bool> = fields.iter().copied().collect();
    let order = hash_map_order(fields.iter().map(|(p, _)| p.to_string()).collect(), entries);
    for path in order {
        // extractPath: not when a pattern of the list matches it already
        if is_dimension[path.as_str()] && !es_data::glob::simple_match_any(&dimensions, &path) {
            dimensions.push(path);
        }
    }
    (dimensions, matches_all_dimensions)
}

/// TimeSeriesIndexSettingsProvider.onUpdateMappings: the new
/// index.dimensions of an index that has one, when the merged mapping
/// changes it; a dynamic template that defines dimensions is refused.
pub fn on_update_mappings(index_dimensions: &[String], merged: &Mapping) -> Result<Option<Vec<String>>, EsException> {
    if index_dimensions.is_empty() {
        return Ok(None);
    }
    let (new_dimensions, matches_all_dimensions) = find_dimension_fields(merged);
    let as_set = |v: &[String]| v.iter().cloned().collect::<std::collections::HashSet<String>>();
    let has_changes = index_dimensions.len() != new_dimensions.len() && as_set(index_dimensions) != as_set(&new_dimensions);
    if !matches_all_dimensions {
        return Err(EsException::illegal_argument(format!(
            "Cannot add dynamic templates that define dimension fields on an existing index with {INDEX_DIMENSIONS}. \
             Please change the index template and roll over the data stream instead of modifying the mappings of the backing indices."
        )));
    }
    Ok(has_changes.then_some(new_dimensions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn time_series(v: serde_json::Value) -> Mapping {
        Mapping::parse(&v).unwrap()
    }

    #[test]
    fn pass_through_objects_list_their_dimensions_by_pattern() {
        let m = time_series(json!({"properties": {
            "@timestamp": {"type": "date"},
            "attributes": {"type": "passthrough", "time_series_dimension": true, "priority": 0, "properties": {
                "k": {"type": "keyword"}
            }},
            "metrics": {"type": "passthrough", "priority": 1, "properties": {"v": {"type": "keyword"}}},
            "host": {"type": "keyword", "time_series_dimension": true}
        }}));
        assert_eq!(find_dimension_fields(&m), (vec!["attributes.*".to_string(), "host".into()], true));
    }

    #[test]
    fn the_order_a_9_6_0_node_lists_dimensions_in() {
        // measured on a 9.6.0 node: the template's dimensions in its
        // backing index's index.dimensions
        let m = time_series(json!({"properties": {
            "@timestamp": {"type": "date"},
            "host": {"type": "keyword", "time_series_dimension": true},
            "n": {"type": "long", "time_series_dimension": true},
            "b": {"type": "boolean", "time_series_dimension": true},
            "v": {"type": "double", "time_series_metric": "gauge"}
        }}));
        assert_eq!(find_dimension_fields(&m), (vec!["b".to_string(), "n".into(), "host".into()], true));
        // two dimensions whose buckets differ between 32 and 64 entries:
        // 18 metadata mappers, @timestamp, a, P and K more fields
        for (k, order) in [(0, ["a", "P"]), (3, ["a", "P"]), (4, ["P", "a"]), (12, ["P", "a"])] {
            let mut props = serde_json::Map::new();
            props.insert("@timestamp".into(), json!({"type": "date"}));
            props.insert("a".into(), json!({"type": "keyword", "time_series_dimension": true}));
            props.insert("P".into(), json!({"type": "keyword", "time_series_dimension": true}));
            for i in 1..=k {
                props.insert(format!("f{i}"), json!({"type": "long"}));
            }
            let (dims, _) = find_dimension_fields(&time_series(json!({"properties": props})));
            assert_eq!(dims, order, "{k} more fields");
        }
        let many: Vec<String> = (1..=16).map(|i| format!("d{i}")).collect();
        let mut props = serde_json::Map::new();
        props.insert("@timestamp".into(), json!({"type": "date"}));
        for d in &many {
            props.insert(d.clone(), json!({"type": "keyword", "time_series_dimension": true}));
        }
        let (dims, _) = find_dimension_fields(&time_series(json!({"properties": props})));
        assert_eq!(dims, ["d10", "d12", "d11", "d14", "d13", "d16", "d15", "d1", "d2", "d3", "d4", "d5", "d6", "d7", "d8", "d9"]);
    }

    #[test]
    fn mapping_updates() {
        let before = vec!["host".to_string()];
        let same = time_series(json!({"properties": {"host": {"type": "keyword", "time_series_dimension": true}}}));
        assert_eq!(on_update_mappings(&before, &same).unwrap(), None);
        let added = time_series(json!({"properties": {
            "host": {"type": "keyword", "time_series_dimension": true},
            "zone": {"type": "keyword", "time_series_dimension": true}
        }}));
        assert_eq!(on_update_mappings(&before, &added).unwrap().map(|d| d.len()), Some(2));
        assert_eq!(on_update_mappings(&[], &added).unwrap(), None);
        let templated = time_series(json!({
            "dynamic_templates": [{"labels": {"path_match": "labels.*", "mapping": {"type": "keyword", "time_series_dimension": true}}}],
            "properties": {"host": {"type": "keyword", "time_series_dimension": true}}
        }));
        let e = on_update_mappings(&before, &templated).unwrap_err();
        assert!(e.reason.starts_with("Cannot add dynamic templates that define dimension fields on an existing index with index.dimensions."));
    }
}
