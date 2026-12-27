// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/InnerHitBuilder.java
//   server/src/main/java/org/elasticsearch/index/query/InnerHitContextBuilder.java
//   server/src/main/java/org/elasticsearch/index/query/NestedQueryBuilder.java
//     (extractInnerHitBuilders, NestedInnerHitContextBuilder, NestedInnerHitSubContext.topDocs)
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/InnerHitsContext.java (intersect)
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/InnerHitsPhase.java
//   server/src/main/java/org/elasticsearch/search/SearchHit.java (NestedIdentity: extractSource, toXContent)
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourcePhase.java (extractNested)
//   server/src/main/java/org/elasticsearch/search/SearchHits.java (toXContentChunked)
//
// The inner hits of nested queries. A nested query with an `inner_hits`
// section defines inner hits named by the section's `name` (else the
// path), holding the query inside the nested query; the definitions of
// the nested queries under it with inner hits are its children (those
// under a nested query without inner hits are dropped, as
// extractInnerHitBuilders drops them). For every hit of the search, each
// definition runs its query over the children of the hit (the documents
// of its path between the previous document of the parent level and the
// hit), best score first, and renders the window of them as nested hits:
// the root's _id, the nested identity, the nested object's _source.
//
// JVM artifacts not carried over: the circuit-breaker accounting of the
// inner hits' bytes and the pooled SearchHit reference counts.

use std::collections::BTreeMap;

use core_codec_lucene::search::Query;
use es_index::errors::EsException;
use serde_json::Value;

use crate::update::{JMap, Value as JavaValue};

/// What an `inner_hits` section sets (InnerHitBuilder), the fetch
/// options as given: the search parses them against each index.
#[derive(Debug, Clone)]
pub struct InnerHitOptions {
    pub name: Option<String>,
    pub from: i32,
    pub size: i32,
    pub explain: bool,
    pub version: bool,
    pub seq_no_primary_term: bool,
    pub track_scores: bool,
    pub stored_fields: Option<Value>,
    /// an array (a single object given as one)
    pub docvalue_fields: Option<Value>,
    /// an array (a single object given as one)
    pub fields: Option<Value>,
    pub source: Option<Value>,
    /// a collapse's inner hits only (ExpandSearchPhase): the sort, the
    /// highlight and the inner collapse's field, as given
    pub sort: Option<Value>,
    pub highlight: Option<Value>,
    pub collapse: Option<String>,
}

impl Default for InnerHitOptions {
    /// InnerHitBuilder.DEFAULT_FROM and DEFAULT_SIZE
    fn default() -> Self {
        InnerHitOptions {
            name: None,
            from: 0,
            size: 3,
            explain: false,
            version: false,
            seq_no_primary_term: false,
            track_scores: false,
            stored_fields: None,
            docvalue_fields: None,
            fields: None,
            source: None,
            sort: None,
            highlight: None,
            collapse: None,
        }
    }
}

/// One inner hits definition (NestedInnerHitContextBuilder): its name, the
/// nested path, the query inside the nested query (built with the path as
/// the nested level), its options and its children. A has_child or
/// has_parent query's (ParentChildInnerHitContextBuilder) has no path and
/// its join.
#[derive(Debug, Clone)]
pub struct InnerHitDef {
    pub name: String,
    pub path: String,
    pub query: Query,
    pub options: InnerHitOptions,
    pub children: Vec<InnerHitDef>,
    pub join: Option<JoinInnerHit>,
}

/// JoinFieldInnerHitSubContext: the hits of a has_child query's inner
/// hits are the hit's children of the type (`children`: the documents
/// whose `field`, the type's parent join field, holds the hit's _id),
/// a has_parent query's the hit's parent (the _id its `field`, the
/// parent type's child join field, holds).
#[derive(Debug, Clone, PartialEq)]
pub struct JoinInnerHit {
    pub join_field: String,
    pub type_name: String,
    pub children: bool,
    pub field: String,
}

/// The first name two definitions of one level share
/// (extractInnerHitBuilders: "[inner_hits] already contains an entry for
/// key"), at any level.
pub fn duplicate_name(defs: &[InnerHitDef]) -> Option<&str> {
    for (i, d) in defs.iter().enumerate() {
        if defs[..i].iter().any(|e| e.name == d.name) {
            return Some(&d.name);
        }
        if let Some(n) = duplicate_name(&d.children) {
            return Some(n);
        }
    }
    None
}

/// InnerHitContextBuilder.build: from + size within the index's
/// index.max_inner_result_window (the builder's name, `null` when it has
/// none, in the message).
pub fn check_window(def: &InnerHitDef, max_inner_result_window: i64) -> Result<(), EsException> {
    let window = def.options.from as i64 + def.options.size as i64;
    if window > max_inner_result_window {
        return Err(EsException::illegal_argument(format!(
            "Inner result window is too large, the inner hit definition's [{}]'s from + size must be less than or equal to: [{max_inner_result_window}] but was [{window}]. This limit can be set by changing the [index.max_inner_result_window] index level setting.",
            def.options.name.as_deref().unwrap_or("null")
        )));
    }
    for c in &def.children {
        check_window(c, max_inner_result_window)?;
    }
    Ok(())
}

/// The top docs of one definition under one parent.
#[derive(Debug, PartialEq)]
pub struct InnerTopDocs {
    /// the children the query matches (TotalHits, EQUAL_TO)
    pub total: usize,
    /// MaxScoreCollector: None (NaN) without a match, or with size 0
    pub max_score: Option<f32>,
    /// the window: (doc, score), best score first, ties by doc
    pub docs: Vec<(usize, f32)>,
}

/// NestedInnerHitSubContext.topDocs: the children (`children`, in doc
/// order) the query matches (`scores`, by doc), counted; with a size, the
/// best of them (TopScoreDocCollector: score descending, doc ascending)
/// from `from`, and the best score.
pub fn top_docs(children: &[usize], scores: &BTreeMap<i32, f32>, from: usize, size: usize) -> InnerTopDocs {
    let mut matched: Vec<(usize, f32)> =
        children.iter().filter_map(|&d| scores.get(&(d as i32)).map(|&s| (d, s))).collect();
    let total = matched.len();
    if size == 0 {
        return InnerTopDocs { total, max_score: None, docs: Vec::new() };
    }
    let max_score = matched.iter().map(|&(_, s)| s).reduce(f32::max);
    matched.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    let docs = matched.into_iter().skip(from).take(size).collect();
    InnerTopDocs { total, max_score, docs }
}

/// NestedIdentity.toXContent: `"_nested":{"field":..,"offset":..}`, the
/// child level nested inside.
pub fn identity_json(levels: &[(String, usize)]) -> String {
    let mut out = String::new();
    for (field, offset) in levels {
        out.push_str(&format!(r#""_nested":{{"field":{},"offset":{offset}"#, crate::json::string(field)));
        out.push(',');
    }
    out.pop();
    out.push_str(&"}".repeat(levels.len()));
    out
}

/// NestedIdentity.extractSource: the nested object the identity names,
/// wrapped back into its path (each level a map of its relative path);
/// None (Source.empty) when a level holds no object.
pub(crate) fn extract_source(root: &JavaValue, levels: &[(String, usize)]) -> Result<Option<JavaValue>, EsException> {
    let mut current = root;
    let mut objects = Vec::with_capacity(levels.len());
    for (field, offset) in levels {
        let found = nested_sources(field, current);
        if found.is_empty() {
            return Ok(None);
        }
        let Some(object) = found.get(*offset) else {
            return Err(EsException::new(
                "illegal_state_exception",
                format!("Error retrieving path {}", levels.first().map_or("", |l| l.0.as_str())),
                500,
            ));
        };
        current = object;
        objects.push(*object);
    }
    // the innermost object as it is, each level a map of one key
    let mut wrapped = objects.last().map(|o| (*o).clone()).unwrap_or(JavaValue::Map(JMap { entries: Vec::new(), hashed: false }));
    for (field, _) in levels.iter().rev() {
        wrapped = JavaValue::Map(JMap { entries: vec![(field.clone(), wrapped)], hashed: true });
    }
    Ok(Some(wrapped))
}

/// FetchSourcePhase.extractNested: the nested object inside a (filtered)
/// wrapped source, following the identity's fields; None (Source.empty)
/// when a level is missing.
pub(crate) fn extract_nested<'a>(wrapped: &'a JavaValue, levels: &[(String, usize)]) -> Option<&'a JavaValue> {
    let mut current = wrapped;
    for (field, _) in levels {
        let JavaValue::Map(m) = current else {
            return None;
        };
        current = m.entries.iter().find(|(k, _)| k == field).map(|(_, v)| v)?;
    }
    Some(current)
}

/// XContentMapValues.extractNestedSources: the maps the path holds
/// (XContentMapValues.extractValue: a dotted key matching several path
/// elements at once, lists flattened), in order.
pub(crate) fn nested_sources<'a>(path: &str, current: &'a JavaValue) -> Vec<&'a JavaValue> {
    let elements: Vec<&str> = path.split('.').collect();
    let mut out = Vec::new();
    match extract_value(&elements, 0, current) {
        Some(Found::One(v)) => flatten(v, &mut out),
        Some(Found::Many(vs)) => vs.into_iter().for_each(|v| flatten(v, &mut out)),
        None => {}
    }
    out
}

enum Found<'a> {
    One(&'a JavaValue),
    Many(Vec<&'a JavaValue>),
}

/// XContentMapValues.extractValue(String[], int, Object): a map's key that
/// is one element or several joined by dots, a list's items each.
fn extract_value<'a>(elements: &[&str], index: usize, current: &'a JavaValue) -> Option<Found<'a>> {
    if index == elements.len() {
        return Some(Found::One(current));
    }
    match current {
        JavaValue::Map(map) => {
            let mut i = index;
            let mut key = elements[i].to_string();
            loop {
                if let Some((_, value)) = map.entries.iter().find(|(k, _)| *k == key) {
                    if let Some(found) = extract_value(elements, i + 1, value) {
                        return Some(found);
                    }
                }
                i += 1;
                if i == elements.len() {
                    return None;
                }
                key.push('.');
                key.push_str(elements[i]);
            }
        }
        JavaValue::List(items) => {
            let mut out = Vec::new();
            for item in items {
                match extract_value(elements, index, item) {
                    Some(Found::One(v)) => out.push(v),
                    Some(Found::Many(vs)) => out.extend(vs),
                    None => {}
                }
            }
            Some(Found::Many(out))
        }
        _ => None,
    }
}

/// extractNestedSources: a map as itself, a list's maps.
fn flatten<'a>(v: &'a JavaValue, out: &mut Vec<&'a JavaValue>) {
    match v {
        JavaValue::Map(_) => out.push(v),
        JavaValue::List(items) => {
            for i in items {
                if let JavaValue::Map(_) = i {
                    out.push(i);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn java(json: &str) -> JavaValue {
        crate::update::from_node(&es_data::json::parse(json.as_bytes()).unwrap(), false)
    }

    fn text(v: &JavaValue) -> String {
        let mut out = String::new();
        crate::update::write_value(v, &mut out);
        out
    }

    #[test]
    fn top_docs_rank_by_score_then_doc() {
        let scores: BTreeMap<i32, f32> = [(1, 0.5), (2, 2.0), (3, 0.5), (5, 1.0)].into_iter().collect();
        let t = top_docs(&[1, 2, 3, 4, 5], &scores, 1, 2);
        assert_eq!(t, InnerTopDocs { total: 4, max_score: Some(2.0), docs: vec![(5, 1.0), (1, 0.5)] });
        assert_eq!(top_docs(&[1, 2], &scores, 0, 0), InnerTopDocs { total: 2, max_score: None, docs: Vec::new() });
        assert_eq!(top_docs(&[4], &scores, 0, 3), InnerTopDocs { total: 0, max_score: None, docs: Vec::new() });
    }

    #[test]
    fn identities_render_outermost_first() {
        let levels = vec![("n".to_string(), 1), ("i".to_string(), 0)];
        assert_eq!(identity_json(&levels), r#""_nested":{"field":"n","offset":1,"_nested":{"field":"i","offset":0}}"#);
    }

    #[test]
    fn nested_sources_are_extracted_and_wrapped() {
        let root = java(r#"{"a":"x","n":[{"k":1,"i":[{"t":"p"},{"t":"q"}]},{"k":2}],"o":{"m":{"z":1}}}"#);
        let levels = vec![("n".to_string(), 0), ("i".to_string(), 1)];
        let wrapped = extract_source(&root, &levels).unwrap().unwrap();
        assert_eq!(text(&wrapped), r#"{"n":{"i":{"t":"q"}}}"#);
        assert_eq!(text(extract_nested(&wrapped, &levels).unwrap()), r#"{"t":"q"}"#);
        // a dotted path through an object, one map as a list of one
        let one = vec![("o.m".to_string(), 0)];
        assert_eq!(text(&extract_source(&root, &one).unwrap().unwrap()), r#"{"o.m":{"z":1}}"#);
        assert!(extract_source(&root, &[("none".to_string(), 0)]).unwrap().is_none());
        assert!(extract_source(&root, &[("n".to_string(), 5)]).is_err());
    }

    fn def(name: &str, children: Vec<InnerHitDef>) -> InnerHitDef {
        InnerHitDef { name: name.into(), path: name.into(), query: Query::MatchAll, options: Default::default(), children, join: None }
    }

    #[test]
    fn duplicate_names_at_any_level() {
        assert_eq!(duplicate_name(&[def("a", vec![]), def("b", vec![])]), None);
        assert_eq!(duplicate_name(&[def("a", vec![]), def("a", vec![])]), Some("a"));
        assert_eq!(duplicate_name(&[def("a", vec![def("c", vec![]), def("c", vec![])])]), Some("c"));
        assert_eq!(duplicate_name(&[def("a", vec![def("a", vec![])])]), None);
    }
}
