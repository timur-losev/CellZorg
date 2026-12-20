// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/search/NestedHelper.java
//     (mightMatchNestedDocs, mightMatchNonNestedDocs)
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java (newNonNestedFilter, filtered)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedPathFieldMapper.java (filter)
//   server/src/main/java/org/elasticsearch/search/DefaultSearchContext.java (buildFilteredQuery)
//
// Which documents of an index with nested objects a query can reach. The
// nested objects are Lucene documents of their own, before their root
// document in its block; a search matches root documents only, so a query
// that might match a nested document is filtered by the documents with a
// _primary_term (the root documents and tombstones). The rules look at the
// Lucene query the DSL built, as Elasticsearch's do: term, terms and point
// range queries by their field, conjunctions and disjunctions by their
// clauses, everything else as possibly matching.
//
// This port's query tree stands for these Lucene queries: Term (TermQuery),
// TermSet (TermInSetQuery), LongRange / IntRange / PointRange
// (PointRangeQuery, or the index side of an IndexOrDocValuesQuery),
// PointSet (PointInSetQuery: not looked into), ConstantScore, Bool,
// ToParentBlockJoin (ESToParentBlockJoinQuery: its path, the nested object
// it joins to, is absent exactly when its parents are the root documents).

use core_codec_lucene::search::Query;

use crate::dsl::FieldTypes;

/// SeqNoFieldMapper.PRIMARY_TERM_NAME
const PRIMARY_TERM: &str = "_primary_term";
/// NestedPathFieldMapper.NAME
const NESTED_PATH: &str = "_nested_path";

/// Queries.newNonNestedFilter (indices created on or after 6.1.0): the
/// documents with a primary term.
pub fn non_nested_filter() -> Query {
    Query::FieldExists { field: PRIMARY_TERM.into() }
}

/// NestedPathFieldMapper.filter: the nested documents of a path.
pub fn nested_type_filter(path: &str) -> Query {
    Query::Term { field: NESTED_PATH.into(), term: path.as_bytes().to_vec() }
}

/// Queries.filtered: the query as a MUST clause and the filter as a FILTER
/// clause of one boolean query.
pub fn filtered(query: Query, filter: Query) -> Query {
    Query::Bool { must: vec![query], should: Vec::new(), must_not: Vec::new(), filter: vec![filter], minimum_should_match: 0 }
}

/// Whether a block join joins to the root documents (its path is null).
fn joins_to_root(parents: &Query) -> bool {
    matches!(parents, Query::FieldExists { field } if field == PRIMARY_TERM)
}

/// NestedHelper.mightMatchNestedDocs(Query)
pub fn might_match_nested_docs(query: &Query, types: &FieldTypes) -> bool {
    match query {
        Query::ConstantScore(inner) => might_match_nested_docs(inner, types),
        Query::Boost { query, .. } => might_match_nested_docs(query, types),
        Query::MatchAll => true,
        Query::MatchNone => false,
        Query::Term { field, .. } => field_might_match_nested_docs(field, types),
        Query::TermSet { field, terms } => !terms.is_empty() && field_might_match_nested_docs(field, types),
        Query::LongRange { field, .. }
        | Query::IntRange { field, .. }
        | Query::PointRange { field, .. }
        | Query::RangeField { field, .. } => field_might_match_nested_docs(field, types),
        Query::Bool { must, should, filter, .. } => {
            if must.is_empty() && filter.is_empty() {
                should.iter().any(|q| might_match_nested_docs(q, types))
            } else {
                must.iter().chain(filter).all(|q| might_match_nested_docs(q, types))
            }
        }
        Query::ToParentBlockJoin { parents, .. } => !joins_to_root(parents),
        _ => true,
    }
}

/// NestedHelper.mightMatchNestedDocs(String): metadata fields might (each
/// behaves its own way), unmapped fields do not, mapped fields when they
/// sit under a nested object.
fn field_might_match_nested_docs(field: &str, types: &FieldTypes) -> bool {
    if field.starts_with('_') {
        return true;
    }
    if !types.is_field_mapped(field) {
        return false;
    }
    types.nested_parent(field).is_some()
}

/// NestedHelper.mightMatchNonNestedDocs(Query, nestedPath): whether the
/// query might match root documents or documents nested under another
/// path than `nested_path`.
pub fn might_match_non_nested_docs(query: &Query, nested_path: &str, types: &FieldTypes) -> bool {
    match query {
        Query::ConstantScore(inner) => might_match_non_nested_docs(inner, nested_path, types),
        Query::Boost { query, .. } => might_match_non_nested_docs(query, nested_path, types),
        Query::MatchAll => true,
        Query::MatchNone => false,
        Query::Term { field, .. } => field_might_match_non_nested_docs(field, nested_path, types),
        Query::TermSet { field, terms } => {
            !terms.is_empty() && field_might_match_non_nested_docs(field, nested_path, types)
        }
        Query::LongRange { field, .. }
        | Query::IntRange { field, .. }
        | Query::PointRange { field, .. }
        | Query::RangeField { field, .. } => field_might_match_non_nested_docs(field, nested_path, types),
        Query::Bool { must, should, filter, .. } => {
            if must.is_empty() && filter.is_empty() {
                should.iter().any(|q| might_match_non_nested_docs(q, nested_path, types))
            } else {
                must.iter().chain(filter).all(|q| might_match_non_nested_docs(q, nested_path, types))
            }
        }
        _ => true,
    }
}

/// NestedHelper.mightMatchNonNestedDocs(context, field, nestedPath)
fn field_might_match_non_nested_docs(field: &str, nested_path: &str, types: &FieldTypes) -> bool {
    if field.starts_with('_') {
        return true;
    }
    if !types.is_field_mapped(field) {
        return false;
    }
    let Some(parent) = types.nested_parent(field) else { return true };
    if !parent.starts_with(nested_path) {
        // the field is not a sub field of the nested path
        return true;
    }
    // a field of the path itself reaches other documents only when the
    // nested object is copied into its parent or the root
    if parent == nested_path {
        return types.nested(parent).is_some_and(|n| n.include_in_parent || n.include_in_root);
    }
    true
}

/// DefaultSearchContext.buildFilteredQuery: the query with, as FILTER
/// clauses, the non-nested filter (when the index has nested objects and
/// both the query and the alias filter might match nested documents) and
/// the alias filter.
pub fn build_filtered_query(query: Query, alias_filter: Option<Query>, types: &FieldTypes) -> Query {
    let mut filters = Vec::new();
    if types.has_nested()
        && might_match_nested_docs(&query, types)
        && alias_filter.as_ref().is_none_or(|f| might_match_nested_docs(f, types))
    {
        filters.push(non_nested_filter());
    }
    filters.extend(alias_filter);
    if filters.is_empty() {
        return query;
    }
    Query::Bool { must: vec![query], should: Vec::new(), must_not: Vec::new(), filter: filters, minimum_should_match: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{kinds_from_mapping, FieldTypes};
    use serde_json::json;

    #[test]
    fn nested_reach_follows_the_fields() {
        let m = kinds_from_mapping(&json!({"_doc": {"properties": {
            "k": {"type": "keyword"},
            "n": {"type": "nested", "properties": {
                "k": {"type": "keyword"},
                "m": {"type": "nested", "include_in_parent": true, "properties": {"k": {"type": "keyword"}}}
            }}
        }}}));
        let types = FieldTypes::Mapping(&m);
        let term = |f: &str| Query::Term { field: f.into(), term: b"x".to_vec() };
        assert!(types.has_nested());
        assert_eq!(types.nested_parent("n.m.k"), Some("n.m"));
        assert_eq!(types.nested_parent("n.k"), Some("n"));
        assert_eq!(types.nested_parent("k"), None);
        assert!(!might_match_nested_docs(&term("k"), &types));
        assert!(might_match_nested_docs(&term("n.k"), &types));
        assert!(!might_match_nested_docs(&term("unmapped"), &types));
        assert!(might_match_nested_docs(&term("_id"), &types));
        assert!(might_match_nested_docs(&Query::MatchAll, &types));
        // a field of the path itself, not copied anywhere
        assert!(!might_match_non_nested_docs(&term("n.k"), "n", &types));
        // copied into its parent
        assert!(might_match_non_nested_docs(&term("n.m.k"), "n.m", &types));
        assert!(might_match_non_nested_docs(&term("k"), "n", &types));
        // a query on root fields only needs no filter
        assert_eq!(build_filtered_query(term("k"), None, &types), term("k"));
        assert_eq!(
            build_filtered_query(Query::MatchAll, None, &types),
            Query::Bool { must: vec![Query::MatchAll], should: vec![], must_not: vec![], filter: vec![non_nested_filter()], minimum_should_match: 0 }
        );
    }
}
