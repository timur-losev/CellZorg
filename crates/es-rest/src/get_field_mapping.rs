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
//   index/mapper/FieldMapper.java (toXContent, Builder.toXContent with include_defaults)
// and under modules/:
//   mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (iterator: the prefix and shingle sub-fields, whose getMergeBuilder is null)
//   parent-join/src/main/java/org/elasticsearch/join/mapper/ParentJoinFieldMapper.java (iterator)
//   parent-join/src/main/java/org/elasticsearch/join/mapper/ParentIdFieldMapper.java (getMergeBuilder: null)
//   percolator/src/main/java/org/elasticsearch/percolator/PercolatorFieldMapper.java
//     (iterator, the internal fields' builders)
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
// `include_defaults=true` writes every parameter of the mappers found,
// from the index's parsed mapping (es_data::mapping_source). A mapper
// whose toXContent throws (a null merge builder: the search_as_you_type
// sub-fields, the join's parent-id fields) fails the index's request
// when it is matched, which the merge drops. The metadata fields are the server's built-in
// ones; those registered by modules not ported (mapper-extras `_feature`)
// and by x-pack (`_inference_fields`, `_tier`) are absent (DIVERGENCES).

use core_codec_lucene::java_hash::JavaHashSet;
use es_data::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern};
use es_index::blocks::BlockLevel;
use es_codec::index_metadata::SettingValue;
use es_data::mapping::{percolator, DEFAULT_MAX_SHINGLE_SIZE};
use es_index::errors::EsException;
use serde_json::{json, Map, Value};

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
        let time_series = matches!(meta.settings.get("index.mode"), Some(SettingValue::Str(m)) if m.eq_ignore_ascii_case("time_series"));
        // a matched mapper that cannot serialize fails the index's request
        let Some(mut found) = find_field_mappings(meta.mapping.as_ref(), time_series, &fields) else { continue };
        if include_defaults && !found.is_empty() {
            let Some(svc) = node.indices_service()?.get(name) else {
                return Err(EsException::not_supported(format!(
                    "[include_defaults=true] on the get field mapping API for index [{name}], served read-only from its directory, is not supported yet"
                )));
            };
            found = with_defaults(&svc.mapping(), found)?;
        }
        order.insert(name);
        by_index.insert(name.clone(), found);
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
/// the order they enter the response's HashMap. None: a matched mapper's
/// toXContent throws (addFieldMapper), failing the index's request.
fn find_field_mappings(mapping: Option<&Value>, time_series: bool, fields: &[String]) -> Option<Vec<(String, String, Value)>> {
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
    let by_path = |p: &str| mappers.iter().find(|(path, _)| path == p).map(|(_, m)| m.as_ref());
    let mut out: Vec<(String, String, Value)> = Vec::new();
    // addFieldMapper: a field already found is skipped before the mapper
    // is serialized
    let mut add = |field: &str, full_path: &str, mapping: Option<&Value>| -> Option<()> {
        if !out.iter().any(|(f, _, _)| f == field) {
            out.push((field.to_string(), full_path.to_string(), mapping?.clone()));
        }
        Some(())
    };
    for field in fields {
        if is_match_all_pattern(field) {
            for path in lookup.iter() {
                if let Some(mapping) = by_path(path) {
                    add(path, path, mapping)?;
                }
            }
        } else if is_simple_match_pattern(field) {
            for path in lookup.iter() {
                if let Some(mapping) = by_path(path).filter(|_| glob_match(field, path)) {
                    add(path, path, mapping)?;
                }
            }
        } else if let Some(mapping) = by_path(field) {
            add(field, field, mapping)?;
        }
    }
    Some(out)
}

/// The mappers found, each serialized with include_defaults from the
/// index's parsed mapping: a metadata mapper by MetadataFieldMapper
/// .toXContent, a field alias as it is (FieldAliasMapper.toXContent: type
/// and path alone), a field mapper with all its parameters.
fn with_defaults(
    m: &es_data::mapping::Mapping,
    found: Vec<(String, String, Value)>,
) -> Result<Vec<(String, String, Value)>, EsException> {
    use es_data::mapping_source::{field_xcontent, metadata_xcontent};
    found
        .into_iter()
        .map(|(field, full_path, mapping)| {
            let name = full_path.as_str();
            if METADATA_FIELDS.contains(&name) || TIME_SERIES_METADATA_FIELDS.contains(&name) {
                let body = metadata_xcontent(m, name, true);
                return Ok((field, full_path, body));
            }
            let Some((leaf, body)) = mapping.as_object().and_then(|one| one.iter().next()) else {
                return Err(EsException::internal(format!("no mapping for field [{full_path}]")));
            };
            if body.get("type").and_then(Value::as_str) == Some("alias") {
                return Ok((field, full_path, mapping));
            }
            let Some(f) = m.lookup(name) else {
                return Err(EsException::internal(format!("no field mapper [{full_path}] in the index's mapping")));
            };
            let body = field_xcontent(m, f, leaf, true);
            Ok((field, full_path, body))
        })
        .collect()
}

/// MappingLookup.fromMapping: the metadata mappers, then the root's field
/// mappers depth-first (a field before the mappers it iterates), each with
/// its toXContent (None: it throws).
fn field_mappers(mapping: Option<&Value>, time_series: bool) -> Vec<(String, Option<Value>)> {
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
        out.push((name.to_string(), Some(Value::Object(body))));
    }
    if let Some(Value::Object(props)) = root.get("properties") {
        collect("", props, &mut out);
    }
    out
}

/// The internal fields of a percolator field (PercolatorFieldMapper
/// .iterator order), each as its builder serializes it.
const PERCOLATOR_FIELDS: &[(&str, &str, &str, bool)] = &[
    (percolator::EXTRACTED_TERMS, "keyword", "doc_values", false),
    (percolator::EXTRACTION_RESULT, "keyword", "doc_values", false),
    (percolator::QUERY_BUILDER_FIELD, "binary", "doc_values", true),
    (percolator::MINIMUM_SHOULD_MATCH_FIELD, "integer", "index", false),
    (percolator::RANGE_FIELD, "ip_range", "doc_values", false),
];

/// MappingLookup.collect over serialized properties: an object's children
/// are visited, a field mapper is added with the mappers it iterates (its
/// multi-fields; a flattened field's mapped sub-fields; a
/// search_as_you_type field's prefix and shingle fields, a join field's
/// parent-id fields, which cannot serialize; a percolator's internal
/// fields).
fn collect(prefix: &str, props: &Map<String, Value>, out: &mut Vec<(String, Option<Value>)>) {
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
        out.push((full.clone(), Some(Value::Object(one))));
        if let Some(Value::Object(multi)) = b.get("fields") {
            collect(&full, multi, out);
        }
        match ty {
            Some("flattened") => {
                if let Some(Value::Object(subs)) = b.get("properties") {
                    collect(&full, subs, out);
                }
            }
            // getShingleFieldName: 2 to max_shingle_size grams, after the
            // prefix field
            Some("search_as_you_type") => {
                let max = b.get("max_shingle_size").and_then(Value::as_i64).unwrap_or(DEFAULT_MAX_SHINGLE_SIZE as i64);
                out.push((format!("{full}._index_prefix"), None));
                for n in 2..=max {
                    out.push((format!("{full}._{n}gram"), None));
                }
            }
            Some("percolator") => {
                for (leaf, ty, param, value) in PERCOLATOR_FIELDS {
                    out.push((format!("{full}.{leaf}"), Some(json!({(leaf.to_string()): {"type": ty, (param.to_string()): value}}))));
                }
            }
            // a HashMap of the parents' fields (leaf#parent: a join field
            // is at the root)
            Some("join") => {
                if let Some(Value::Object(relations)) = b.get("relations") {
                    let mut parents = JavaHashSet::new();
                    for parent in relations.keys() {
                        parents.insert(parent);
                    }
                    for parent in parents.iter() {
                        out.push((format!("{full}#{parent}"), None));
                    }
                }
            }
            _ => {}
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
        let found = find_field_mappings(Some(&m), false, &["t*".into(), "o.k".into(), "_routing".into(), "_id".into(), "o".into()]).unwrap();
        let get = |f: &str| found.iter().find(|(k, _, _)| k == f).map(|(_, _, v)| v.clone());
        assert_eq!(get("t"), Some(json!({"t": {"type": "text", "fields": {"raw": {"type": "keyword"}}}})));
        assert_eq!(get("t.raw"), Some(json!({"raw": {"type": "keyword"}})));
        assert_eq!(get("o.k"), Some(json!({"k": {"type": "keyword", "ignore_above": 5}})));
        assert_eq!(get("_routing"), Some(json!({"_routing": {"required": true}})));
        assert_eq!(get("_id"), Some(json!({})));
        assert_eq!(get("o"), None);
        assert_eq!(found.len(), 5);
        let all = find_field_mappings(Some(&m), false, &["*".into()]).unwrap();
        assert_eq!(all.len(), METADATA_FIELDS.len() + 4);
        assert!(all.iter().any(|(k, _, _)| k == "n.x"));
        assert!(find_field_mappings(None, false, &["*".into()]).unwrap().is_empty());
        // a time_series index's own metadata mappers come after _routing
        let ts = field_mappers(Some(&m), true);
        let names: Vec<&str> = ts.iter().take(6).map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["_ignored", "_id", "_routing", "_tsid", "_ts_routing_hash", "_index"]);
        assert_eq!(find_field_mappings(Some(&json!({"_doc": {}})), false, &["_id".into()]).unwrap().len(), 1);
    }

    /// The mappers that MappingLookup collects below a field mapper: a
    /// percolator's internal fields serialize; the search_as_you_type
    /// sub-fields and the join's parent-id fields throw when matched,
    /// failing the index's request.
    #[test]
    fn internal_mappers() {
        let m = json!({"_doc": {"properties": {
            "pc": {"type": "percolator"},
            "s": {"type": "search_as_you_type", "max_shingle_size": 4},
            "j": {"type": "join", "relations": {"q": "a"}}}}});
        // in the properties' order (a stored mapping's are sorted)
        let paths: Vec<String> = field_mappers(Some(&m), false).into_iter().skip(METADATA_FIELDS.len()).map(|(p, _)| p).collect();
        assert_eq!(
            paths,
            [
                "pc", "pc.extracted_terms", "pc.extraction_result", "pc.query_builder_field", "pc.minimum_should_match_field",
                "pc.range_field", "s", "s._index_prefix", "s._2gram", "s._3gram", "s._4gram", "j", "j#q"
            ]
        );
        let found = find_field_mappings(Some(&m), false, &["pc.*".into()]).unwrap();
        assert_eq!(found.len(), 5);
        let get = |f: &str| found.iter().find(|(k, _, _)| k == f).map(|(_, _, v)| v.clone());
        assert_eq!(get("pc.minimum_should_match_field"), Some(json!({"minimum_should_match_field": {"type": "integer", "index": false}})));
        assert_eq!(get("pc.query_builder_field"), Some(json!({"query_builder_field": {"type": "binary", "doc_values": true}})));
        for failing in ["*", "s*", "j*", "s._3gram", "j#q"] {
            assert!(find_field_mappings(Some(&m), false, &[failing.into()]).is_none(), "{failing}");
        }
        // the field itself serializes
        assert_eq!(find_field_mappings(Some(&m), false, &["s".into(), "j".into()]).unwrap().len(), 2);
    }
}
