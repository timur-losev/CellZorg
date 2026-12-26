// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/QueryVisitor.java (termCollector,
//     getSubVisitor)
//   lucene/core/src/java/org/apache/lucene/search/{TermQuery,PhraseQuery,MultiPhraseQuery,
//     SynonymQuery,CombinedFieldQuery,TermInSetQuery,BooleanQuery,ConstantScoreQuery,
//     BoostQuery,DisjunctionMaxQuery}.java (visit)
//   lucene/join/src/java/org/apache/lucene/search/join/{ToParentBlockJoinQuery,
//     ToChildBlockJoinQuery}.java (visit)
//   lucene/queries/src/java/org/apache/lucene/queries/spans/{SpanTermQuery,SpanOrQuery,
//     SpanNearQuery,SpanNotQuery,SpanPositionCheckQuery,SpanContainQuery,
//     FieldMaskingSpanQuery,SpanMultiTermQueryWrapper}.java (visit)
//   lucene/queries/src/java/org/apache/lucene/queries/intervals/{IntervalQuery,
//     TermIntervalsSource,ConjunctionIntervalsSource,DisjunctionIntervalsSource,
//     FilteredIntervalsSource,RepeatingIntervalsSource,ExtendedIntervalsSource,
//     DifferenceIntervalsSource,OffsetIntervalsSource,FixedFieldIntervalsSource}.java (visit)
//   lucene/core/src/java/org/apache/lucene/index/TermStates.java (build: docFreq and
//     totalTermFreq summed over the leaves)
//
// QueryVisitor.termCollector: the terms a query reads as terms
// (consumeTerms), each once. A visitor's sub-visitor for a MUST_NOT clause
// is the empty visitor, so prohibited clauses add nothing; every other
// occurrence passes the same collector down. Queries that match terms by
// an automaton (consumeTermsMatching: multi-term queries, a TermInSetQuery
// of more than one term) and leaf queries (visitLeaf) add nothing. The set
// is a HashSet in Lucene: its order is not part of what it serves (a count
// and statistics over the terms), so the terms are kept in the order first
// met.

use std::sync::Arc;

use crate::intervals::IntervalsSource;
use crate::reader::{BoxErr, IndexReader};
use crate::search::Query;
use crate::spans::SpanQuery;
use crate::statistics::TermStats;

/// A term of a query with its TermStates built over the reader's leaves
/// (deleted documents included) and the statistics the searcher was given
/// for it, if any (a DFS phase's, which ContextIndexSearcher prefers).
#[derive(Debug, Clone, PartialEq)]
pub struct QueryTerm {
    pub field: String,
    pub term: Vec<u8>,
    pub doc_freq: u64,
    pub total_term_freq: u64,
    pub given: Option<TermStats>,
}

/// The terms of a query (QueryVisitor.termCollector over it), each with its
/// TermStates over the reader (TermStates.build with statistics).
pub fn query_terms(reader: &mut IndexReader, q: &Query) -> Result<Arc<Vec<QueryTerm>>, BoxErr> {
    let mut terms = Vec::new();
    collect(q, &mut terms);
    let mut out = Vec::with_capacity(terms.len());
    for (field, term) in terms {
        let (mut doc_freq, mut total_term_freq) = (0u64, 0u64);
        for leaf in reader.leaves.iter_mut() {
            if let Some(state) = leaf.seg.field_data(&field)?.and_then(|d| d.terms.get(&term)) {
                doc_freq += state.doc_freq as u64;
                total_term_freq += state.total_term_freq.max(0) as u64;
            }
        }
        // read, not noted: TermStates.build does not ask the searcher's
        // termStatistics
        let given = reader.statistics.given.as_ref().and_then(|g| g.terms.get(&(field.clone(), term.clone())).copied());
        out.push(QueryTerm { field, term, doc_freq, total_term_freq, given });
    }
    Ok(Arc::new(out))
}

fn consume(out: &mut Vec<(String, Vec<u8>)>, field: &str, term: &[u8]) {
    if !out.iter().any(|(f, t)| f == field && t == term) {
        out.push((field.to_string(), term.to_vec()));
    }
}

/// Query.visit with the term collector (a prohibited clause is not
/// visited).
pub fn collect(q: &Query, out: &mut Vec<(String, Vec<u8>)>) {
    match q {
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => consume(out, field, term),
        Query::Phrase { field, terms, .. } | Query::Synonym { field, terms } => {
            for t in terms {
                consume(out, field, t);
            }
        }
        Query::MultiPhrase { field, terms, .. } => {
            for t in terms.iter().flatten() {
                consume(out, field, t);
            }
        }
        // the field x term product of its terms
        Query::CombinedField { fields, terms } => {
            for (field, _) in fields {
                for t in terms {
                    consume(out, field, t);
                }
            }
        }
        // one term is consumed, more are matched by an automaton
        Query::TermSet { field, terms } if terms.len() == 1 => consume(out, field, &terms[0]),
        Query::Bool { must, should, filter, .. } => {
            for c in must.iter().chain(should).chain(filter) {
                collect(c, out);
            }
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => collect(inner, out),
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            for d in disjuncts {
                collect(d, out);
            }
        }
        // FunctionScoreQuery and ScriptScoreQuery visit their wrapped query
        Query::FunctionScore { query, .. } => collect(query, out),
        Query::Span { query } => collect_span(query, out),
        Query::Intervals { field, source } => collect_intervals(field, source, out),
        _ => {}
    }
}

fn collect_span(q: &SpanQuery, out: &mut Vec<(String, Vec<u8>)>) {
    match q {
        SpanQuery::Term { field, term } => consume(out, field, term),
        SpanQuery::Or { clauses, .. } | SpanQuery::Near { clauses, .. } => {
            for c in clauses {
                collect_span(c, out);
            }
        }
        // the excluded spans are MUST_NOT
        SpanQuery::Not { include, .. } => collect_span(include, out),
        SpanQuery::PositionRange { inner, .. } | SpanQuery::FieldMasking { inner, .. } => collect_span(inner, out),
        SpanQuery::Containing { big, little } | SpanQuery::Within { big, little } => {
            collect_span(big, out);
            collect_span(little, out);
        }
        _ => {}
    }
}

fn collect_intervals(field: &str, source: &IntervalsSource, out: &mut Vec<(String, Vec<u8>)>) {
    match source {
        IntervalsSource::Term(term) => consume(out, field, term),
        IntervalsSource::Disjunction { subs, .. } => {
            for s in subs {
                collect_intervals(field, s, out);
            }
        }
        IntervalsSource::Block(subs) | IntervalsSource::Ordered(subs) | IntervalsSource::Unordered(subs) => {
            for s in subs {
                collect_intervals(field, s, out);
            }
        }
        IntervalsSource::Repeating { source, .. }
        | IntervalsSource::MaxGaps { source, .. }
        | IntervalsSource::MaxWidth { source, .. }
        | IntervalsSource::Filtered { source, .. }
        | IntervalsSource::Extended { source, .. } => collect_intervals(field, source, out),
        IntervalsSource::Containing { big, small } | IntervalsSource::ContainedBy { small, big } => {
            collect_intervals(field, big, out);
            collect_intervals(field, small, out);
        }
        IntervalsSource::Overlapping { source, reference } => {
            collect_intervals(field, source, out);
            collect_intervals(field, reference, out);
        }
        // DifferenceIntervalsSource: the subtrahend is MUST_NOT
        IntervalsSource::NotContaining { minuend, .. }
        | IntervalsSource::NotContainedBy { minuend, .. }
        | IntervalsSource::NonOverlapping { minuend, .. } => collect_intervals(field, minuend, out),
        IntervalsSource::Offset { source, .. } => collect_intervals(field, source, out),
        IntervalsSource::FixedField { field, source } => collect_intervals(field, source, out),
        IntervalsSource::MultiTerm { .. } | IntervalsSource::NoMatch(_) | IntervalsSource::EsNoIntervals | IntervalsSource::Failed(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(f: &str, t: &str) -> Query {
        Query::Term { field: f.into(), term: t.as_bytes().to_vec() }
    }

    #[test]
    fn prohibited_clauses_are_not_collected_and_terms_are_kept_once() {
        let q = Query::Bool {
            must: vec![term("title", "star"), term("title", "wars")],
            should: vec![term("genre.keyword", "Sci-fi")],
            must_not: vec![term("genre.keyword", "War")],
            filter: vec![term("genre", "sci"), term("title", "star")],
            minimum_should_match: 0,
        };
        let mut out = Vec::new();
        collect(&q, &mut out);
        let names: Vec<String> = out.iter().map(|(f, t)| format!("{f}:{}", String::from_utf8_lossy(t))).collect();
        assert_eq!(names, ["title:star", "title:wars", "genre.keyword:Sci-fi", "genre:sci"]);
    }

    #[test]
    fn a_term_set_of_several_terms_is_matched_not_collected() {
        let mut out = Vec::new();
        collect(&Query::TermSet { field: "f".into(), terms: vec![b"a".to_vec(), b"b".to_vec()] }, &mut out);
        assert!(out.is_empty());
        collect(&Query::TermSet { field: "f".into(), terms: vec![b"a".to_vec()] }, &mut out);
        assert_eq!(out, [("f".to_string(), b"a".to_vec())]);
    }
}
