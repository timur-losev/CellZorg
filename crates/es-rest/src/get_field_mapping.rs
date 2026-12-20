// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestGetFieldMappingAction.java
//   action/admin/indices/mapping/get/GetFieldMappingsRequest.java (strictExpandOpen)
//   action/admin/indices/mapping/get/TransportGetFieldMappingsAction.java (doExecute, merge)
//   action/admin/indices/mapping/get/TransportGetFieldMappingsIndexAction.java
//     (shardOperation, checkRequestBlock, findFieldMappings, addFieldMapper)
//   action/admin/indices/mapping/get/GetFieldMappingsResponse.java (toXContent, FieldMappingMetadata)
//   index/mapper/MappingLookup.java (fromMapping, collect: the field mappers by full path)
//   index/mapper/flattened/FlattenedFieldMapper.java (iterator: the mapped sub-fields)
//   index/mapper/MetadataFieldMapper.java (toXContent: nothing for default parameters)
//   indices/IndicesModule.java (the built-in metadata mappers, in registration order)
//
// GET /_mapping/field/{fields} and GET /{index}/_mapping/field/{fields}:
// for each concrete index, the field mappers whose full path a requested
// name or simple pattern matches, each as Mapper.toXContent writes it
// ({leaf name: body}). An index whose request fails (closed, or blocked
// for metadata reads) is left out without an error, as the transport
// action's merge drops failures; no index at all, with fields asked for,
// answers 404.
//
// The per-field bytes are the field's subtree of the stored mapping: the
// root mapping is serialized by nesting each mapper's own toXContent, so a
// field's subtree is exactly its toXContent. The mappings maps are
// java.util.HashMaps, modelled with their insertion order.
//
// `include_defaults=true` needs every mapper parameter's default:
// feature_not_supported. The metadata fields are the server's built-in
// ones; those registered by modules not ported (mapper-extras `_feature`)
// and by x-pack (`_inference_fields`, `_tier`) are absent (DIVERGENCES).

use core_codec_lucene::java_hash::JavaHashSet;
use es_data::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern};
use es_index::blocks::BlockLevel;
use es_codec::index_metadata::SettingValue;
use es_index::errors::EsException;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// IndicesModule.initBuiltInMetadataMappers, in registration order, for
/// the standard and lookup index modes: the time-series and slice mappers
/// are absent there (a time_series index has the time-series ones,
/// TIME_SERIES_METADATA_FIELDS, after _routing), _field_names comes last.
pub(crate) const METADATA_FIELDS: &[&str] = &[
    "_ignored",
    "_id",
    "_routing",
    "_index",
    "_index_mode",
    "_source",
    "_ignored_source",
    "_nested_path",
    "_version",
    "_seq_no",
    "_doc_count",
    "_data_stream_timestamp",
    "_field_names",
];

/// The metadata mappers of the default distribution that this node does
/// not register (D-0030): mapper-extras' and x-pack's.
const ABSENT_METADATA_FIELDS: &[&str] = &["_feature", "_tier", "_inference_fields"];

/// The metadata mappers only a time_series index has, registered after
/// _routing.
const TIME_SERIES_METADATA_FIELDS: &[&str] = &["_tsid", "_ts_routing_hash"];

/// Object mapper types: their mappers are not field mappers.
const OBJECT_TYPES: &[&str] = &["object", "nested", "passthrough"];

/// RestGetFieldMappingAction.prepareRequest
pub fn get_field_mapping(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let fields = split_string_by_comma(&req.param("fields").unwrap_or_default());
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    req.finish_prepare()?;
    if include_defaults {
        return Err(EsException::not_supported(
            "[include_defaults=true] on the get field mapping API is not supported yet (the mapper parameters' defaults are not ported)",
        ));
    }

    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    // the merged java.util.HashMap, the indices put in completion order
    let mut order = JavaHashSet::new();
    let mut by_index = std::collections::HashMap::new();
    for name in &names {
        let meta = &project.indices[name];
        // a failed index request (no open shard to run on, a metadata
        // read block) is dropped by the merge
        if !meta.open || project.check_blocks(BlockLevel::MetadataRead, std::slice::from_ref(name)).is_err() {
            continue;
        }
        order.insert(name);
        let time_series = matches!(meta.settings.get("index.mode"), Some(SettingValue::Str(m)) if m.eq_ignore_ascii_case("time_series"));
        by_index.insert(name.clone(), find_field_mappings(meta.mapping.as_ref(), time_series, &fields));
    }
    let status = if by_index.is_empty() && !fields.is_empty() { 404 } else { 200 };
    let out: Vec<String> = order
        .iter()
        .map(|name| {
            let found = &by_index[name];
            let mut keys = JavaHashSet::new();
            for (field, _, _) in found {
                keys.insert(field);
            }
            let entries: Vec<String> = keys
                .iter()
                .map(|k| {
                    let (_, full_name, mapping) = found.iter().find(|(f, _, _)| f == k).expect("inserted");
                    format!(r#"{}:{{"full_name":{},"mapping":{}}}"#, string(k), string(full_name), json_value(mapping))
                })
                .collect();
            format!(r#"{}:{{"mappings":{{{}}}}}"#, string(name), entries.join(","))
        })
        .collect();
    Ok(Response::json(status, format!("{{{}}}", out.join(","))))
}

/// TransportGetFieldMappingsIndexAction.findFieldMappings: (the requested
/// name or matched full path, the full path, the mapper's toXContent), in
/// the order they enter the response's HashMap.
fn find_field_mappings(mapping: Option<&Value>, time_series: bool, fields: &[String]) -> Vec<(String, String, Value)> {
    let mappers = field_mappers(mapping, time_series);
    // MappingLookup.fieldMappers(): a HashMap's values, filled in
    // collection order. The metadata mappers this node does not register
    // (D-0030) are in Elasticsearch's map too, and their number decides
    // its capacity, so the order its other entries iterate in: they hold
    // their places here and are never answered.
    let mut lookup = JavaHashSet::new();
    let absent: Vec<String> = if mappers.is_empty() { Vec::new() } else { ABSENT_METADATA_FIELDS.iter().map(|s| s.to_string()).collect() };
    for path in mappers.iter().map(|(path, _)| path).chain(&absent) {
        lookup.insert(path);
    }
    let by_path = |p: &str| mappers.iter().find(|(path, _)| path == p).map(|(_, m)| m);
    let mut out: Vec<(String, String, Value)> = Vec::new();
    let mut add = |field: &str, full_path: &str, mapping: &Value| {
        if !out.iter().any(|(f, _, _)| f == field) {
            out.push((field.to_string(), full_path.to_string(), mapping.clone()));
        }
    };
    for field in fields {
        if is_match_all_pattern(field) {
            for path in lookup.iter() {
                if let Some(mapping) = by_path(path) {
                    add(path, path, mapping);
                }
            }
        } else if is_simple_match_pattern(field) {
            for path in lookup.iter() {
                if let Some(mapping) = by_path(path).filter(|_| glob_match(field, path)) {
                    add(path, path, mapping);
                }
            }
        } else if let Some(mapping) = by_path(field) {
            add(field, field, mapping);
        }
    }
    out
}

/// MappingLookup.fromMapping: the metadata mappers, then the root's field
/// mappers depth-first (a field before its multi-fields), each with its
/// toXContent.
fn field_mappers(mapping: Option<&Value>, time_series: bool) -> Vec<(String, Value)> {
    // an index without a mapping has MappingLookup.EMPTY: no mappers, not
    // even the metadata ones
    let root = match mapping {
        Some(Value::Object(m)) => match m.get("_doc") {
            Some(Value::Object(doc)) => doc,
            _ => m,
        },
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    let time_series_fields: &[&str] = if time_series { TIME_SERIES_METADATA_FIELDS } else { &[] };
    let (head, tail) = METADATA_FIELDS.split_at(3);
    for name in head.iter().chain(time_series_fields).chain(tail) {
        // MetadataFieldMapper.toXContent writes nothing for default
        // parameters; the root serializes the others under their name
        let mut body = Map::new();
        if let Some(v) = root.get(*name) {
            body.insert(name.to_string(), v.clone());
        }
        out.push((name.to_string(), Value::Object(body)));
    }
    if let Some(Value::Object(props)) = root.get("properties") {
        collect("", props, &mut out);
    }
    out
}

/// MappingLookup.collect over serialized properties: an object's children
/// are visited, a field mapper is added with the mappers it iterates (its
/// multi-fields, and a flattened field's mapped sub-fields).
fn collect(prefix: &str, props: &Map<String, Value>, out: &mut Vec<(String, Value)>) {
    for (leaf, body) in props {
        let full = if prefix.is_empty() { leaf.clone() } else { format!("{prefix}.{leaf}") };
        let Value::Object(b) = body else { continue };
        let ty = b.get("type").and_then(Value::as_str);
        if ty.is_none_or(|t| OBJECT_TYPES.contains(&t)) {
            if let Some(Value::Object(children)) = b.get("properties") {
                collect(&full, children, out);
            }
            continue;
        }
        let mut one = Map::new();
        one.insert(leaf.clone(), body.clone());
        out.push((full.clone(), Value::Object(one)));
        if let Some(Value::Object(multi)) = b.get("fields") {
            collect(&full, multi, out);
        }
        if ty == Some("flattened") {
            if let Some(Value::Object(subs)) = b.get("properties") {
                collect(&full, subs, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;


    #[test]
    fn field_mappers_are_leaves_and_multi_fields_with_their_own_bytes() {
        let m = json!({"_doc": {"_routing": {"required": true}, "properties": {
            "o": {"properties": {"k": {"type": "keyword", "ignore_above": 5}}},
            "n": {"type": "nested", "properties": {"x": {"type": "long"}}},
            "e": {"type": "object"},
            "t": {"type": "text", "fields": {"raw": {"type": "keyword"}}}}}});
        let found = find_field_mappings(Some(&m), false, &["t*".into(), "o.k".into(), "_routing".into(), "_id".into(), "o".into()]);
        let get = |f: &str| found.iter().find(|(k, _, _)| k == f).map(|(_, _, v)| v.clone());
        assert_eq!(get("t"), Some(json!({"t": {"type": "text", "fields": {"raw": {"type": "keyword"}}}})));
        assert_eq!(get("t.raw"), Some(json!({"raw": {"type": "keyword"}})));
        assert_eq!(get("o.k"), Some(json!({"k": {"type": "keyword", "ignore_above": 5}})));
        assert_eq!(get("_routing"), Some(json!({"_routing": {"required": true}})));
        assert_eq!(get("_id"), Some(json!({})));
        assert_eq!(get("o"), None);
        assert_eq!(found.len(), 5);
        let all = find_field_mappings(Some(&m), false, &["*".into()]);
        assert_eq!(all.len(), METADATA_FIELDS.len() + 4);
        assert!(all.iter().any(|(k, _, _)| k == "n.x"));
        assert!(find_field_mappings(None, false, &["*".into()]).is_empty());
        // a time_series index's own metadata mappers come after _routing
        let ts = field_mappers(Some(&m), true);
        let names: Vec<&str> = ts.iter().take(6).map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["_ignored", "_id", "_routing", "_tsid", "_ts_routing_hash", "_index"]);
        assert_eq!(find_field_mappings(Some(&json!({"_doc": {}})), false, &["_id".into()]).len(), 1);
    }
}
