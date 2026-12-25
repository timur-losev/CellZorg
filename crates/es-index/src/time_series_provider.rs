// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/TimeSeriesIndexSettingsProvider.java
//     (onUpdateMappings, findDimensionFields, extractPath)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (fromMapping, collect, the
//     field mappers' map)
//   server/src/main/java/org/elasticsearch/index/mapper/DynamicTemplate.java (isTimeSeriesDimension,
//     pathMatch)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataMappingService.java (applyRequest:
//     the providers' settings on a mapping update)
//
// Which dimension paths a time_series data stream's backing index lists
// in index.dimensions, and how a mapping update changes that list.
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
use crate::settings::INDEX_DIMENSIONS;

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
    // pass-through objects that contain dimensions add "<path>.*" (no
    // pass-through object here contains dimensions: the mapping refuses it)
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
