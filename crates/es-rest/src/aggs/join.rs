// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/parent-join/src/main/java/org/elasticsearch/join/aggregations/:
//   ChildrenAggregationBuilder.java, ParentAggregationBuilder.java (parse,
//     resolveConfig, bucketCardinality)
//   ChildrenAggregatorFactory.java, ParentAggregatorFactory.java
//     (createUnmapped, doCreateInternal)
//   ParentJoinAggregator.java (getLeafCollector, prepareSubAggs)
//   ParentToChildrenAggregator.java, ChildrenToParentAggregator.java
//   InternalChildren.java, InternalParent.java
//
// The children aggregation turns a bucket of parent documents into the
// bucket of their children of one type, the parent aggregation a bucket
// of children of one type into the bucket of their parents. Each takes
// the join values (`<join>#<parent type>`) of the bucket's documents that
// pass its "in" filter, then gathers the shard's live documents that pass
// its "out" filter and hold one of those values. JVM artifact: the
// global ordinals and the dense or sparse ordinal sets that key them are
// replaced by the values themselves.

use std::collections::HashSet;

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use serde_json::{Map, Value};

use super::{parsing, token_name, AggKind, AggSpec, Resolved, ShardAgg};
use crate::dsl::{DslError, FieldTypes};

pub(super) const CHILDREN: &str = "children";
pub(super) const PARENT: &str = "parent";

/// A children (`children` true) or parent aggregation over its child type.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinAggSpec {
    pub children: bool,
    pub child_type: String,
}

impl JoinAggSpec {
    pub(super) fn type_name(&self) -> &'static str {
        if self.children {
            CHILDREN
        } else {
            PARENT
        }
    }

    /// The class and writeable name of the result
    pub(super) fn internal_class(&self) -> (&'static str, &'static str) {
        if self.children {
            ("InternalChildren", CHILDREN)
        } else {
            ("InternalParent", PARENT)
        }
    }

    pub(super) fn builder_class(&self) -> &'static str {
        if self.children {
            "org.elasticsearch.join.aggregations.ChildrenAggregationBuilder"
        } else {
            "org.elasticsearch.join.aggregations.ParentAggregationBuilder"
        }
    }

    pub(super) fn factory_class(&self) -> &'static str {
        if self.children {
            "ChildrenAggregatorFactory"
        } else {
            "ParentAggregatorFactory"
        }
    }
}

/// ChildrenAggregationBuilder.parse / ParentAggregationBuilder.parse
pub(super) fn parse(name: &str, ty: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut child_type = None;
    for (field, v) in b {
        match v {
            Value::String(s) if field == "type" => child_type = Some(s.clone()),
            Value::String(_) => {
                return Err(parsing(format!("Unknown key for a {} in [{name}]: [{field}].", token_name(v))));
            }
            _ => return Err(parsing(format!("Unexpected token {} in [{name}].", token_name(v)))),
        }
    }
    let children = ty == CHILDREN;
    let Some(child_type) = child_type else {
        let what = if children { "children" } else { "parent" };
        return Err(parsing(format!("Missing [child_type] field for {what} aggregation [{name}]")));
    };
    Ok((AggKind::Join(Box::new(JoinAggSpec { children, child_type })), String::new()))
}

/// resolveConfig: the in and out filters (the parents', then the
/// children's for a children aggregation; the other way round for a
/// parent one), none when the index has no join field holding the type
/// as a child (the unmapped aggregator)
pub(super) fn queries(spec: &JoinAggSpec, types: &FieldTypes) -> Vec<Query> {
    let FieldTypes::Mapping(m) = types;
    let Some(j) = m.join.as_ref() else { return Vec::new() };
    let Some(parent) = j.relations.iter().find(|(_, c)| c.contains(&spec.child_type)).map(|(p, _)| p) else {
        return Vec::new();
    };
    let filter = |relation: &str| Query::Term { field: j.field.clone(), term: relation.as_bytes().to_vec() };
    let (parent_filter, child_filter) = (filter(parent), filter(&spec.child_type));
    if spec.children {
        vec![parent_filter, child_filter]
    } else {
        vec![child_filter, parent_filter]
    }
}

/// The join field the values come from: `<join>#<parent of the type>`
fn join_field(spec: &JoinAggSpec, types: &FieldTypes) -> Option<String> {
    let FieldTypes::Mapping(m) = types;
    let j = m.join.as_ref()?;
    let parent = j.relations.iter().find(|(_, c)| c.contains(&spec.child_type)).map(|(p, _)| p)?;
    Some(es_data::mapping::join::parent_id_field(&j.field, parent))
}

/// ParentJoinAggregator: the bucket's documents passing the in filter
/// give their join values; the live documents passing the out filter
/// that hold one make the bucket the sub-aggregations collect.
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    join: &JoinAggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let field = join_field(join, types);
    let (Some(field), [in_docs, out_docs]) = (field, r.docs.as_slice()) else {
        // createUnmapped: no document, the sub-aggregations empty
        return super::single_bucket::bucket(reader, &vec![Vec::new(); matching.len()], spec, r, types);
    };
    let mut values: HashSet<Vec<u8>> = HashSet::new();
    let mut leaves_values = Vec::with_capacity(reader.leaves.len());
    for ((leaf, bucket), passing) in reader.leaves.iter().zip(matching).zip(in_docs) {
        let dv = leaf.seg.ordinal_dv_by_doc(&field).map_err(super::internal)?;
        if let Some((ords, terms)) = &dv {
            let passing: HashSet<i32> = passing.iter().copied().collect();
            for doc in bucket.iter().filter(|d| passing.contains(d)) {
                if let Some(&ord) = ords.get(*doc as usize).and_then(|o| o.first()) {
                    values.insert(terms[ord as usize].clone());
                }
            }
        }
        leaves_values.push(dv);
    }
    let mut docs = Vec::with_capacity(reader.leaves.len());
    for (dv, out) in leaves_values.iter().zip(out_docs) {
        let mut leaf_docs = Vec::new();
        if let Some((ords, terms)) = dv {
            for &doc in out {
                if let Some(&ord) = ords.get(doc as usize).and_then(|o| o.first()) {
                    if values.contains(&terms[ord as usize]) {
                        leaf_docs.push(doc);
                    }
                }
            }
        }
        docs.push(leaf_docs);
    }
    super::single_bucket::bucket(reader, &docs, spec, r, types)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(json: &str) -> Map<String, Value> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn parses_the_type_as_the_builders_do() {
        let (kind, field) = parse("k", CHILDREN, &body(r#"{"type":"a"}"#)).unwrap();
        assert_eq!(field, "");
        let AggKind::Join(j) = kind else { panic!("a join aggregation") };
        assert_eq!((j.children, j.child_type.as_str(), j.type_name()), (true, "a", CHILDREN));
        let (kind, _) = parse("k", PARENT, &body(r#"{"type":"a"}"#)).unwrap();
        let AggKind::Join(j) = kind else { panic!("a join aggregation") };
        assert_eq!((j.children, j.internal_class()), (false, ("InternalParent", PARENT)));
    }

    #[test]
    fn refuses_what_the_parsers_refuse() {
        let reason = |ty: &str, json: &str| match parse("k", ty, &body(json)) {
            Err(e) => e.reason,
            Ok(_) => panic!("refused"),
        };
        assert_eq!(reason(CHILDREN, "{}"), "Missing [child_type] field for children aggregation [k]");
        assert_eq!(reason(PARENT, "{}"), "Missing [child_type] field for parent aggregation [k]");
        assert_eq!(reason(CHILDREN, r#"{"type":"a","x":"y"}"#), "Unknown key for a VALUE_STRING in [k]: [x].");
        assert_eq!(reason(PARENT, r#"{"type":1}"#), "Unexpected token VALUE_NUMBER in [k].");
    }
}
