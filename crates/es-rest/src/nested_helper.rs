// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/search/NestedHelper.java
//     (mightMatchNestedDocs, mightMatchNonNestedDocs, joinToNestedLevel,
//     nestedLevels, joinDownFrom)
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java (newNonNestedFilter, filtered)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedPathFieldMapper.java (filter)
//   server/src/main/java/org/elasticsearch/search/DefaultSearchContext.java (buildFilteredQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/ReanalyzingTextQuery.java (visit)
//   server/src/main/java/org/elasticsearch/index/query/support/NestedScope.java
//     (nearestAncestorOf, parentLevel)
//   server/src/main/java/org/elasticsearch/common/lucene/search/MultiPhrasePrefixQuery.java (visit)
//   server/src/main/java/org/elasticsearch/search/runtime/AbstractScriptFieldQuery.java (visit)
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
//
// A knn search on a vector inside nested objects evaluates each of its
// filters at the level of the fields the filter reads and joins it down to
// the vector's documents (joinToNestedLevel): a filter on the vector's own
// level as it is, one on an ancestor level (the root included) through a
// ToChildBlockJoinQuery from that level, one mixing levels clause by
// clause, and any other one from the level the search diversifies by.

use std::any::Any;
use std::collections::BTreeSet;
use std::sync::Arc;

use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};

use crate::dsl::{FieldKind, FieldMap, FieldTypes};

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
        | Query::PointRange { field, .. } => field_might_match_nested_docs(field, types),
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
        | Query::PointRange { field, .. } => field_might_match_non_nested_docs(field, nested_path, types),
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

/// The path ESToParentBlockJoinQuery records: the level its parents are
/// documents of (the nested query's nearest ancestor, None: the root).
fn block_join_level(parents: &Query) -> Option<String> {
    match parents {
        Query::Term { field, term } if field == NESTED_PATH => Some(String::from_utf8_lossy(term).into_owned()),
        _ => None,
    }
}

/// The fields a query reads, as QueryVisitor.acceptField meets them.
fn query_fields(q: &Query, out: &mut Vec<String>) {
    match q {
        Query::Term { field, .. }
        | Query::TermWithStates { field, .. }
        | Query::LongRange { field, .. }
        | Query::IntRange { field, .. }
        | Query::PointRange { field, .. }
        | Query::RangeField { field, .. }
        | Query::PointSet { field, .. }
        | Query::Phrase { field, .. }
        | Query::Synonym { field, .. }
        | Query::MultiPhrase { field, .. }
        | Query::TermSet { field, .. }
        | Query::FieldExists { field }
        | Query::Automaton { field, .. }
        | Query::DocValues { field, .. }
        | Query::BinaryDocValues { field, .. }
        | Query::SortedNumericRange { field, .. }
        | Query::IndexSortRange { field, .. }
        | Query::LongDistanceFeature { field, .. }
        | Query::LatLonDistanceFeature { field, .. }
        | Query::Intervals { field, .. }
        | Query::MultiTerm { field, .. } => out.push(field.clone()),
        Query::LatLon(l) => out.extend(l.field().map(str::to_string)),
        Query::Predicate(p) => out.extend(p.predicate.field().map(str::to_string)),
        Query::CombinedField { fields, .. } => out.extend(fields.iter().map(|(f, _)| f.clone())),
        Query::Span { query } => out.extend(query.field().map(str::to_string)),
        Query::Bool { must, should, must_not, filter, .. } => {
            for c in must.iter().chain(should).chain(must_not).chain(filter) {
                query_fields(c, out);
            }
        }
        // FunctionScoreQuery.visit: its subquery only
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } | Query::FunctionScore { query: inner, .. } => {
            query_fields(inner, out)
        }
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            disjuncts.iter().for_each(|d| query_fields(d, out))
        }
        Query::ToParentBlockJoin { child, .. } => query_fields(child, out),
        // ToChildBlockJoinQuery, KnnScoreDocQuery and the match-all and
        // match-none queries visit as leaves without a field; a query the
        // search rewrites first is not looked into
        Query::ToChildBlockJoin { .. }
        | Query::DocScores(_)
        | Query::MatchAll
        | Query::MatchNone
        | Query::Rewrite(_)
        | Query::Custom(_) => {}
        // the query its values were read for
        Query::DocFreqs(d) => query_fields(&d.query, out),
    }
}

/// NestedHelper.nestedLevels: the nested levels of the fields a query
/// reads (None: the root), a nested query's block join counting as the
/// level it joins to without its inner query. Metadata and unmapped fields
/// have no level, nor fields also indexed at an ancestor level (under a
/// nested object included in its parent or the root). A query the search
/// rewrites against the index first (query_string, multi_match,
/// combined_fields, ...) cannot be looked into here: Err.
fn nested_levels(q: &Query, types: &FieldTypes, levels: &mut BTreeSet<Option<String>>) -> Result<(), ()> {
    let add_field = |field: &str, levels: &mut BTreeSet<Option<String>>| {
        if field.starts_with('_') || !types.is_field_mapped(field) {
            return;
        }
        // runtime fields are computed on whichever document the script runs on
        if matches!(types.kind(field), FieldKind::Runtime(_)) {
            return;
        }
        let level = types.nested_parent(field);
        let mut path = level;
        while let Some(p) = path {
            if types.nested(p).is_some_and(|n| n.include_in_parent || n.include_in_root) {
                return;
            }
            path = types.nested_parent(p);
        }
        levels.insert(level.map(str::to_string));
    };
    match q {
        // TermQuery.visit: the field, then its terms (an exists query on a
        // field without doc values or norms is a term of _field_names)
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
            add_field(field, levels);
            if field == "_field_names" {
                add_field(&String::from_utf8_lossy(term), levels);
            }
        }
        Query::Bool { must, should, must_not, filter, .. } => {
            for c in must.iter().chain(should).chain(must_not).chain(filter) {
                nested_levels(c, types, levels)?;
            }
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } | Query::FunctionScore { query: inner, .. } => {
            nested_levels(inner, types, levels)?
        }
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            for d in disjuncts {
                nested_levels(d, types, levels)?;
            }
        }
        Query::ToParentBlockJoin { parents, .. } => {
            levels.insert(block_join_level(parents));
        }
        // ReanalyzingTextQuery.visit: the query it wraps;
        // MultiPhrasePrefixQuery.visit: its field
        // AbstractScriptFieldQuery.visit: a runtime field, of no level
        Query::Custom(c) if crate::runtime_fields::is_runtime_query(c) => {}
        // AbstractKnnVectorQuery.visit: its field
        Query::Custom(c) if crate::knn::filter_knn_field(c).is_some() => {
            add_field(crate::knn::filter_knn_field(c).expect("checked"), levels)
        }
        Query::Custom(c) => match crate::reanalyzing::visited(c) {
            Some(Ok(inner)) => nested_levels(inner, types, levels)?,
            Some(Err(field)) => add_field(field, levels),
            None => return Err(()),
        },
        Query::Rewrite(_) => return Err(()),
        other => {
            let mut fields = Vec::new();
            query_fields(other, &mut fields);
            for f in &fields {
                add_field(f, levels);
            }
        }
    }
    Ok(())
}

/// NestedHelper.joinDownFrom: the filter's documents at `level` (None:
/// the root), joined down to their nested documents.
fn join_down_from(filter: Query, level: Option<&str>) -> Query {
    let level_filter = match level {
        None => non_nested_filter(),
        Some(path) => nested_type_filter(path),
    };
    Query::ToChildBlockJoin { parent: Box::new(filtered(filter, level_filter.clone())), parents: Box::new(level_filter) }
}

/// NestedHelper.joinToNestedLevel: a filter of a knn search on a vector at
/// `nested_path`, made to select the vector's documents; a filter of no
/// known level is joined down from `unknown_level_parent` (None: the root).
/// Err: the filter holds a query whose fields are known only once it is
/// rewritten against the index.
pub fn join_to_nested_level(
    filter: Query,
    nested_path: &str,
    unknown_level_parent: Option<&str>,
    types: &FieldTypes,
) -> Result<Query, ()> {
    let mut levels = BTreeSet::new();
    nested_levels(&filter, types, &mut levels)?;
    if levels.len() == 1 {
        // a single level: the documents to select, or an ancestor to join
        // down from
        let level = levels.into_iter().next().expect("one level");
        if level.as_deref() == Some(nested_path) {
            return Ok(filter);
        }
        let is_ancestor = level.as_ref().is_none_or(|l| nested_path.starts_with(&format!("{l}.")));
        if is_ancestor {
            return Ok(join_down_from(filter, level.as_deref()));
        }
    } else if levels.len() > 1 {
        // several levels: each clause on its own
        let join = |q: Query| join_to_nested_level(q, nested_path, unknown_level_parent, types);
        match filter {
            Query::Bool { must, should, must_not, filter, minimum_should_match } => {
                let all = |clauses: Vec<Query>| clauses.into_iter().map(join).collect::<Result<Vec<_>, ()>>();
                return Ok(Query::Bool {
                    must: all(must)?,
                    should: all(should)?,
                    must_not: all(must_not)?,
                    filter: all(filter)?,
                    minimum_should_match,
                });
            }
            Query::DisMax { disjuncts, tie_breaker } => {
                let disjuncts = disjuncts.into_iter().map(join).collect::<Result<_, ()>>()?;
                return Ok(Query::DisMax { disjuncts, tie_breaker });
            }
            Query::ConstantScore(inner) => return Ok(Query::ConstantScore(Box::new(join(*inner)?))),
            Query::Boost { query, boost } => return Ok(Query::Boost { query: Box::new(join(*query)?), boost }),
            other => {
                return Ok(if might_match_non_nested_docs(&other, nested_path, types) {
                    join_down_from(other, unknown_level_parent)
                } else {
                    other
                });
            }
        }
    }
    // an unknown level, a level below or beside the vector's, or several
    // levels in a query that cannot be split
    Ok(if might_match_non_nested_docs(&filter, nested_path, types) {
        join_down_from(filter, unknown_level_parent)
    } else {
        filter
    })
}

/// NestedScope.nearestAncestorOf over a scope (its levels outermost
/// first): the innermost level that is an ancestor of `path`, None for the
/// root; an empty level is the root a reverse_nested aggregation pushed,
/// which makes the root the current level.
pub fn nearest_ancestor_of<'a>(scope: &'a [String], path: &str) -> Option<&'a str> {
    for level in scope.iter().rev() {
        if level.is_empty() {
            return None;
        }
        if path.starts_with(&format!("{level}.")) {
            return Some(level);
        }
    }
    None
}

/// NestedScope.parentLevel: the nearest ancestor of the current level,
/// None for the root.
pub fn parent_level(scope: &[String]) -> Option<&str> {
    match scope.last() {
        Some(current) if !current.is_empty() => nearest_ancestor_of(scope, current),
        _ => None,
    }
}

/// joinToNestedLevel of a filter holding a query this node builds only
/// against the shard's reader (query_string, multi_match, combined_fields
/// and the like), which Elasticsearch has built when it looks at the
/// filter's levels: applied once the reader has built it.
#[derive(Debug)]
struct DeferredNestedJoin {
    filter: Query,
    nested_path: String,
    unknown_level_parent: Option<String>,
    kinds: Arc<FieldMap>,
}

/// join_to_nested_level, deferred until the filter is built.
pub fn deferred_join_to_nested_level(filter: Query, nested_path: &str, unknown_level_parent: Option<&str>, types: &FieldTypes) -> Query {
    let FieldTypes::Mapping(kinds) = types;
    Query::Custom(CustomQuery(Arc::new(DeferredNestedJoin {
        filter,
        nested_path: nested_path.to_string(),
        unknown_level_parent: unknown_level_parent.map(str::to_string),
        kinds: Arc::new((*kinds).clone()),
    })))
}

impl ReaderRewrite for DeferredNestedJoin {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let built = core_codec_lucene::search::searcher_rewrite(reader, &self.filter)?;
        let types = FieldTypes::Mapping(&self.kinds);
        join_to_nested_level(built, &self.nested_path, self.unknown_level_parent.as_deref(), &types)
            .map_err(|()| -> BoxErr { "a knn filter whose fields are not known once built".into() })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<DeferredNestedJoin>().is_some_and(|o| {
            o.filter == self.filter && o.nested_path == self.nested_path && o.unknown_level_parent == self.unknown_level_parent
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// DefaultSearchContext.buildFilteredQuery: the query with, as FILTER
/// clauses, the non-nested filter (when the index has nested objects and
/// both the query and the alias filter might match nested documents) and
/// the alias filter.
pub fn build_filtered_query(query: Query, alias_filter: Option<Query>, types: &FieldTypes) -> Query {
    build_filtered_query_sliced(query, alias_filter, None, None, types)
}

/// buildFilteredQuery with the slice's filter (SliceBuilder.toFilter) after
/// the aliases': a shard outside the slice runs that filter alone (a
/// MatchNoDocsQuery).
pub fn build_filtered_query_sliced(
    query: Query,
    alias_filter: Option<Query>,
    slice: Option<Query>,
    slice_filter: Option<Query>,
    types: &FieldTypes,
) -> Query {
    if let Some(Query::MatchNone) = slice {
        return Query::MatchNone;
    }
    let mut filters = Vec::new();
    if types.has_nested()
        && might_match_nested_docs(&query, types)
        && alias_filter.as_ref().is_none_or(|f| might_match_nested_docs(f, types))
    {
        filters.push(non_nested_filter());
    }
    filters.extend(alias_filter);
    filters.extend(slice);
    // SearchExecutionContext.sliceFilter
    filters.extend(slice_filter);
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
    fn the_nearest_ancestor_level_stops_at_a_reverse_nested_root() {
        let scope: Vec<String> = ["a", "a.b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(nearest_ancestor_of(&scope, "a.b.x"), Some("a.b"));
        assert_eq!(nearest_ancestor_of(&scope, "c.x"), Some("c"));
        assert_eq!(nearest_ancestor_of(&scope, "d.x"), None);
        // c's parent level: none of the levels is its ancestor
        assert_eq!(parent_level(&scope), None);
        assert_eq!(parent_level(&scope[..2]), Some("a"));
        // an empty level (reverse_nested to the root) hides the levels under it
        let reset: Vec<String> = ["a", "", "a.b"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parent_level(&reset), None);
        assert_eq!(nearest_ancestor_of(&reset, "a.b.x"), Some("a.b"));
        assert_eq!(nearest_ancestor_of(&reset, "a.x"), None);
    }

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

    #[test]
    fn knn_filters_join_to_the_vector_level() {
        let m = kinds_from_mapping(&json!({"_doc": {"properties": {
            "k": {"type": "keyword"},
            "c": {"type": "nested", "properties": {
                "k": {"type": "keyword"},
                "p": {"type": "nested", "properties": {"k": {"type": "keyword"}}}
            }}
        }}}));
        let types = FieldTypes::Mapping(&m);
        let term = |f: &str| Query::Term { field: f.into(), term: b"x".to_vec() };
        let down = |q: Query, level: Option<&str>| {
            let level_filter = level.map_or_else(non_nested_filter, nested_type_filter);
            Query::ToChildBlockJoin { parent: Box::new(filtered(q, level_filter.clone())), parents: Box::new(level_filter) }
        };
        let join = |q: Query| join_to_nested_level(q, "c.p", Some("c"), &types).unwrap();
        // the vector's own level
        assert_eq!(join(term("c.p.k")), term("c.p.k"));
        // ancestors: the root and the chapter level
        assert_eq!(join(term("k")), down(term("k"), None));
        assert_eq!(join(term("c.k")), down(term("c.k"), Some("c")));
        // no level (unmapped): joined from the parent level, the query
        // might match other documents
        assert_eq!(join(Query::MatchAll), down(Query::MatchAll, Some("c")));
        // several levels: clause by clause
        let mixed = Query::Bool {
            must: vec![],
            should: vec![term("k"), term("c.p.k")],
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        };
        let joined = Query::Bool {
            must: vec![],
            should: vec![down(term("k"), None), term("c.p.k")],
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        };
        assert_eq!(join(mixed), joined);
        // a nested query counts as the level it joins to
        let nested = Query::ToParentBlockJoin {
            child: Box::new(term("c.p.k")),
            parents: Box::new(nested_type_filter("c")),
            score_mode: core_codec_lucene::search::ScoreMode::Max,
        };
        assert_eq!(join(nested.clone()), down(nested, Some("c")));
    }
}
