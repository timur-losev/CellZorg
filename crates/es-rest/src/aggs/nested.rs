// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/nested/{NestedAggregationBuilder,
//     NestedAggregatorFactory,NestedAggregator,InternalNested,
//     ReverseNestedAggregationBuilder,ReverseNestedAggregatorFactory,
//     ReverseNestedAggregator,InternalReverseNested}.java
//   index/query/support/NestedScope.java
//
// The `nested` aggregation: one bucket of the nested documents (at its
// path) of the docs it collects; and `reverse_nested`, inside a nested
// aggregation: one bucket of the docs (root or at its path) that the
// nested docs it collects belong to. Nested docs are stored as a block
// before the doc they belong to, so the children of a parent doc are the
// child-path docs between the previous parent-level doc and it, and the
// parent of a nested doc is the first parent-level doc at or after it.
//
// The parent level of a nested aggregation is the current level of the
// nested scope as its factory is built: the level the nearest enclosing
// nested or reverse_nested aggregation pushed, the root when none did,
// whether or not that level is an ancestor of the path in the mapping.
// An unmapped path (no nested object there) pushes no level and makes an
// aggregation that collects nothing: a bucket of doc_count 0.
//
// JVM artifacts: the bitset filter cache, the buffering collector a
// nested aggregation under a multi-bucket parent uses (it shares one
// child-doc iterator across the parent's buckets; the parent docs a
// bucket collects are docs of the parent level, whose child ranges never
// overlap, so a bucket's children are the same) and the map from bucket
// ordinal to the last parent collected (each bucket here collects its own
// sorted docs, so a parent repeats only next to itself).

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use serde_json::{Map, Value};

use super::{parsing, token_name, AggKind, AggSpec, Resolved, ShardAgg};
use crate::dsl::{DslError, FieldTypes};
use crate::nested_helper::{nested_type_filter, non_nested_filter};

pub(super) const NESTED: &str = "nested";
pub(super) const REVERSE_NESTED: &str = "reverse_nested";

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// The `path` of a nested or reverse_nested body (the parsers take a
/// string `path` alone)
fn parse_path(name: &str, b: &Map<String, Value>) -> Result<Option<String>, DslError> {
    let mut path = None;
    for (field, v) in b {
        match v {
            Value::String(s) if field == "path" => path = Some(s.clone()),
            Value::String(_) => {
                return Err(parsing(format!("Unknown key for a {} in [{name}]: [{field}].", token_name(v))));
            }
            _ => return Err(parsing(format!("Unexpected token {} in [{name}].", token_name(v)))),
        }
    }
    Ok(path)
}

/// NestedAggregationBuilder.parse
pub(super) fn parse_nested(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    match parse_path(name, b)? {
        Some(path) => Ok((AggKind::Nested(path), String::new())),
        // "field" doesn't exist, so we fall back to the context of the
        // ancestors
        None => Err(parsing(format!("Missing [path] field for nested aggregation [{name}]"))),
    }
}

/// ReverseNestedAggregationBuilder.parse: without a path, the root
pub(super) fn parse_reverse_nested(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    Ok((AggKind::ReverseNested(parse_path(name, b)?), String::new()))
}

/// NestedScope.getObjectMapper as the factories below `ancestors` are
/// built: the level the nearest ancestor pushed (None: the root, pushed
/// or as no level). A mapped nested aggregation pushes its path; a
/// reverse_nested pushes its path's level (the root without a path),
/// except at an unmapped path.
pub(super) fn current_level<'a>(ancestors: &[&'a AggKind], types: &FieldTypes) -> Option<&'a str> {
    let mut level = None;
    for kind in ancestors {
        match kind {
            AggKind::Nested(path) if types.nested(path).is_some() => level = Some(path.as_str()),
            AggKind::ReverseNested(None) => level = None,
            AggKind::ReverseNested(Some(path)) if types.nested(path).is_some() => level = Some(path.as_str()),
            _ => {}
        }
    }
    level
}

/// The filter of a level's docs: a nested object's type filter, else
/// the non-nested filter (the root docs)
fn level_filter(level: Option<&str>) -> Query {
    level.map_or_else(non_nested_filter, nested_type_filter)
}

/// NestedAggregationBuilder.doBuild and NestedAggregatorFactory: the
/// parent-level filter and the child filter, none at an unmapped path
pub(super) fn nested_queries(path: &str, ancestors: &[&AggKind], types: &FieldTypes) -> Vec<Query> {
    if types.nested(path).is_none() {
        return Vec::new();
    }
    vec![level_filter(current_level(ancestors, types)), nested_type_filter(path)]
}

/// ReverseNestedAggregationBuilder.doBuild: it sits inside a nested
/// aggregation, and its path is the current level or an ancestor of
/// it. The queries: the target level's filter, none at an unmapped
/// path.
pub(super) fn reverse_nested_queries(
    name: &str,
    path: Option<&str>,
    ancestors: &[&AggKind],
    types: &FieldTypes,
) -> Result<Vec<Query>, DslError> {
    if !ancestors.iter().any(|k| matches!(k, AggKind::Nested(_))) {
        return Err(iae(format!("Reverse nested aggregation [{name}] can only be used inside a [nested] aggregation")));
    }
    if let (Some(path), Some(parent)) = (path, current_level(ancestors, types)) {
        if parent != path && !parent.starts_with(&format!("{path}.")) {
            return Err(iae(format!("Reverse nested path [{path}] is not a parent of the current nested scope [{parent}]")));
        }
    }
    Ok(match path {
        Some(path) if types.nested(path).is_none() => Vec::new(),
        level => vec![level_filter(level)],
    })
}

/// Per leaf, whether each doc is in the docs
fn bits(reader: &IndexReader, docs: &[Vec<i32>]) -> Vec<Vec<bool>> {
    reader
        .leaves
        .iter()
        .zip(docs)
        .map(|(leaf, docs)| {
            let mut bits = vec![false; leaf.seg.max_doc as usize];
            for &d in docs {
                bits[d as usize] = true;
            }
            bits
        })
        .collect()
}

/// NestedAggregator's collection: each collected parent doc's child docs
/// (the child-path docs after the previous parent-level doc and before
/// it), one forward pass over the child docs per leaf
pub(super) fn collect_nested(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    if r.docs.is_empty() {
        // NestedAggregatorFactory.Unmapped
        return super::single_bucket::bucket(reader, &vec![Vec::new(); matching.len()], spec, r, types);
    }
    let parents = bits(reader, &r.docs[0]);
    let mut docs = Vec::with_capacity(matching.len());
    for ((leaf_docs, parent_bits), children) in matching.iter().zip(&parents).zip(&r.docs[1]) {
        let mut out = Vec::new();
        let mut next = 0;
        for &parent in leaf_docs {
            // a doc 0 has no child docs (they come before their parent)
            if parent == 0 || children.is_empty() {
                continue;
            }
            // parentDocs.prevSetBit(parentDoc - 1)
            let prev = (0..parent).rev().find(|&d| parent_bits[d as usize]).unwrap_or(-1);
            while next < children.len() && children[next] <= prev {
                next += 1;
            }
            while next < children.len() && children[next] < parent {
                out.push(children[next]);
                next += 1;
            }
        }
        docs.push(out);
    }
    super::single_bucket::bucket(reader, &docs, spec, r, types)
}

/// ReverseNestedAggregator's collection: each collected nested doc's
/// parent (the first parent-level doc at or after it), once
pub(super) fn collect_reverse_nested(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    if r.docs.is_empty() {
        // ReverseNestedAggregatorFactory.Unmapped
        return super::single_bucket::bucket(reader, &vec![Vec::new(); matching.len()], spec, r, types);
    }
    let mut docs = Vec::with_capacity(matching.len());
    for (leaf_docs, parents) in matching.iter().zip(&r.docs[0]) {
        let mut out: Vec<i32> = Vec::new();
        let mut next = 0;
        for &child in leaf_docs {
            // parentDocs.nextSetBit(childDoc)
            while next < parents.len() && parents[next] < child {
                next += 1;
            }
            let Some(&parent) = parents.get(next) else { break };
            if out.last().is_none_or(|&last| parent > last) {
                out.push(parent);
            }
        }
        docs.push(out);
    }
    super::single_bucket::bucket(reader, &docs, spec, r, types)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::kinds_from_mapping;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    fn mapping() -> crate::dsl::FieldMap {
        kinds_from_mapping(&json!({"properties": {
            "a": {"type": "nested", "properties": {"x": {"type": "keyword"}, "b": {"type": "nested", "properties": {"y": {"type": "keyword"}}}}},
            "o": {"type": "object", "properties": {"z": {"type": "keyword"}}}
        }}))
    }

    #[test]
    fn parses_paths() {
        let (kind, _) = parse_nested("n", &obj(json!({"path": "a"}))).unwrap();
        assert!(matches!(kind, AggKind::Nested(p) if p == "a"));
        let e = parse_nested("n", &obj(json!({}))).err().unwrap();
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "Missing [path] field for nested aggregation [n]"));
        let e = parse_nested("n", &obj(json!({"field": "a"}))).err().unwrap();
        assert_eq!(e.reason, "Unknown key for a VALUE_STRING in [n]: [field].");
        let e = parse_nested("n", &obj(json!({"path": 1}))).err().unwrap();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER in [n].");
        let (kind, _) = parse_reverse_nested("r", &obj(json!({}))).unwrap();
        assert!(matches!(kind, AggKind::ReverseNested(None)));
    }

    #[test]
    fn levels_follow_the_scope() {
        let m = mapping();
        let types = FieldTypes::Mapping(&m);
        let (a, ab) = (AggKind::Nested("a".into()), AggKind::Nested("a.b".into()));
        assert_eq!(nested_queries("a.b", &[], &types), vec![non_nested_filter(), nested_type_filter("a.b")]);
        assert_eq!(nested_queries("a.b", &[&a], &types), vec![nested_type_filter("a"), nested_type_filter("a.b")]);
        // an unmapped or non-nested path pushes no level
        assert!(nested_queries("o", &[], &types).is_empty());
        assert_eq!(current_level(&[&a, &AggKind::Nested("o".into())], &types), Some("a"));
        let root = AggKind::ReverseNested(None);
        assert_eq!(current_level(&[&a, &ab, &root], &types), None);
        assert_eq!(reverse_nested_queries("r", Some("a"), &[&a, &ab], &types).unwrap(), vec![nested_type_filter("a")]);
        assert_eq!(reverse_nested_queries("r", None, &[&a], &types).unwrap(), vec![non_nested_filter()]);
        // the scope check comes first; an unmapped nested aggregation
        // pushes no level
        assert!(reverse_nested_queries("r", Some("missing"), &[&a], &types).is_err());
        assert!(reverse_nested_queries("r", Some("missing"), &[&AggKind::Nested("o".into())], &types).unwrap().is_empty());
        let e = reverse_nested_queries("r", Some("a.b"), &[&a], &types).err().unwrap();
        assert_eq!(
            (e.kind, e.reason.as_str()),
            ("illegal_argument_exception", "Reverse nested path [a.b] is not a parent of the current nested scope [a]")
        );
        let e = reverse_nested_queries("r", None, &[&AggKind::Global], &types).err().unwrap();
        assert_eq!(e.reason, "Reverse nested aggregation [r] can only be used inside a [nested] aggregation");
    }
}
