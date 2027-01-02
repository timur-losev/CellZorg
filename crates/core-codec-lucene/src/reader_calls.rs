// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/:
//   search/{TermQuery,TermStates,PhraseQuery,PhraseWeight,SynonymQuery,MultiPhraseQuery,
//     IndexSearcher (collectionStatistics),FieldExistsQuery,PointRangeQuery,PointInSetQuery,
//     AbstractMultiTermQueryConstantScoreWrapper,IndexOrDocValuesQuery,BooleanWeight,
//     ConstantScoreQuery,DisjunctionMaxQuery,BoostQuery,TotalHitCountCollector}.java
//     (createWeight, scorerSupplier, Weight.count)
//   document/{SortedNumericDocValuesRangeQuery,LongDistanceFeatureQuery,
//     LatLonPointDistanceFeatureQuery,RangeFieldQuery}.java (scorerSupplier)
//   queries/src/java/org/apache/lucene/queries/spans/SpanWeight.java,
//   queries/src/java/org/apache/lucene/queries/intervals/IntervalQuery.java,
//   sandbox/src/java/org/apache/lucene/sandbox/search/CombinedFieldQuery.java
//
// The calls a query's weight and scorers make on each leaf reader of a
// search, as a reader that wraps the leaves (a FilterLeafReader) sees
// them: Terms (LeafReader.terms), the term frequency statistics
// (Terms.getSumTotalTermFreq, TermsEnum.totalTermFreq), postings with
// the PostingsEnum flags asked for, norms, point values, doc values,
// doc-values skippers and vector values. A reader returns null for a
// field without the structure, and no call is recorded then.
//
// A scoring weight reads the collection and term statistics
// (IndexSearcher.collectionStatistics, TermStates.build with stats), its
// postings with FREQS (positions for phrases and spans) and the field's
// norms; a weight without scores asks for postings with no flags (NONE)
// and reads no norms. Each leaf is searched, so a weight's scorer
// supplier is asked once per leaf.
//
// Parents filters of block joins are bit sets a cache holds (warmed when
// a segment opens), so they make no calls here. Queries defined outside
// Lucene (`Query::Predicate`, `Query::Custom`) are left to the caller.

use crate::field_infos::{DocValuesType, IndexOptions};
use crate::reader::{BoxErr, IndexReader, SegmentHandle};
use crate::search::Query;

/// PostingsEnum.FREQS
pub const FREQS: u8 = 1;
/// PostingsEnum.POSITIONS (positions imply frequencies)
pub const POSITIONS: u8 = 2 | FREQS;
/// PostingsEnum.OFFSETS
pub const OFFSETS: u8 = 4 | POSITIONS;
/// PostingsEnum.PAYLOADS
pub const PAYLOADS: u8 = 8 | POSITIONS;

/// One call on a leaf reader that returned the structure asked for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReaderCall {
    /// LeafReader.terms
    Terms(String),
    /// Terms.getSumTotalTermFreq or TermsEnum.totalTermFreq
    TermFrequencies(String),
    /// TermsEnum.postings or impacts with these flags (0: NONE)
    Postings { field: String, flags: u8 },
    /// LeafReader.getNormValues
    Norms(String),
    /// LeafReader.getPointValues
    PointValues(String),
    /// LeafReader.get{Binary,Sorted,SortedNumeric,SortedSet}DocValues
    DocValues(String),
    /// LeafReader.getNumericDocValues
    NumericDocValues(String),
    /// LeafReader.getDocValuesSkipper
    DocValuesSkipper(String),
    /// LeafReader.get{Float,Byte}VectorValues or searchNearestVectors
    VectorValues(String),
}

/// What a caller adds for a query of its own, or for a query it builds in
/// a shape the tree does not keep: called on every query of the tree, for
/// each leaf, before the query's own calls.
pub type ExtraCalls<'a> = &'a mut dyn FnMut(&Query, &mut SegmentHandle, bool, &mut Vec<ReaderCall>) -> Result<(), BoxErr>;

/// The calls a search of `query` makes on the reader's leaves: the
/// weight's statistics, then each leaf's scorer supplier.
///
/// `count_only`: the collector only counts hits (TotalHitCountCollector),
/// and asks Weight.count first: a term query's count on a leaf without
/// deletions is its document frequency, no scorer made.
pub fn weight_calls(
    reader: &mut IndexReader,
    query: &Query,
    needs_scores: bool,
    count_only: bool,
    extra: ExtraCalls,
) -> Result<Vec<ReaderCall>, BoxErr> {
    let mut out = Vec::new();
    // FieldExistsQuery.rewrite reads every leaf before any weight exists
    let mut rewritten_away = Vec::new();
    exists_rewrites(reader, query, &mut out, &mut rewritten_away)?;
    for leaf in reader.leaves.iter_mut() {
        let mut calls = Vec::new();
        leaf_calls(&mut leaf.seg, query, needs_scores, &rewritten_away, extra, &mut calls)?;
        if count_only && leaf.live.is_none() && counts_from_terms(query) {
            calls.retain(|c| !scorer_call(c));
        }
        out.extend(calls);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// A field with indexed terms.
pub fn has_terms(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.index_options != IndexOptions::None)
}

fn has_norms(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.index_options != IndexOptions::None && !f.omit_norms)
}

/// A field with indexed points.
pub fn has_points(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.point_data_dims > 0)
}

/// A field with doc values of any type.
pub fn has_doc_values(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.doc_values != DocValuesType::None)
}

/// A field with a doc-values skip index.
pub fn has_skipper(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.doc_values != DocValuesType::None && f.doc_values_skip_index != 0)
}

/// A field with vectors.
pub fn has_vectors(seg: &SegmentHandle, field: &str) -> bool {
    seg.field(field).is_some_and(|f| f.vector_dimension != 0)
}

/// Whether the leaf holds the term (TermStates.get(context) != null).
/// TermWeight.count (through ConstantScoreQuery's and a boost's weight):
/// the term's document frequency.
fn counts_from_terms(q: &Query) -> bool {
    match q {
        Query::Term { .. } | Query::TermWithStates { .. } => true,
        Query::ConstantScore(inner) => counts_from_terms(inner),
        Query::Boost { query, .. } => counts_from_terms(query),
        _ => false,
    }
}

/// A call made only once a scorer supplier's get builds the scorer
/// (TermWeight's postings and norms): none when the scorer is not built.
fn scorer_call(c: &ReaderCall) -> bool {
    matches!(c, ReaderCall::Postings { .. } | ReaderCall::Norms(_))
}

/// A required clause whose scorer supplier is null on the leaf: the term
/// is not in it (TermStates holds no state for the leaf), or a boolean
/// query that matches nothing for the same reason.
fn null_on_leaf(seg: &mut SegmentHandle, q: &Query) -> Result<bool, BoxErr> {
    Ok(match q {
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => !has_term(seg, field, term)?,
        Query::ConstantScore(inner) => null_on_leaf(seg, inner)?,
        Query::Boost { query, .. } => null_on_leaf(seg, query)?,
        Query::Bool { must, filter, .. } => {
            let mut null = false;
            for c in must.iter().chain(filter) {
                null |= null_on_leaf(seg, c)?;
            }
            null
        }
        _ => false,
    })
}

fn has_term(seg: &mut SegmentHandle, field: &str, term: &[u8]) -> Result<bool, BoxErr> {
    if !has_terms(seg, field) {
        return Ok(false);
    }
    Ok(seg.field_data(field)?.is_some_and(|d| d.terms.contains_key(term)))
}

/// TermStates.build (with stats when scoring): the field's terms; with
/// scores, collectionStatistics' getSumTotalTermFreq (and the terms'
/// totalTermFreq).
fn term_statistics(seg: &SegmentHandle, field: &str, needs_scores: bool, out: &mut Vec<ReaderCall>) {
    if !has_terms(seg, field) {
        return;
    }
    out.push(ReaderCall::Terms(field.to_string()));
    if needs_scores {
        out.push(ReaderCall::TermFrequencies(field.to_string()));
    }
}

fn postings(field: &str, flags: u8, out: &mut Vec<ReaderCall>) {
    out.push(ReaderCall::Postings { field: field.to_string(), flags });
}

/// LeafSimScorer: the norms of a scoring weight's field.
fn norms(seg: &SegmentHandle, field: &str, needs_scores: bool, out: &mut Vec<ReaderCall>) {
    if needs_scores && has_norms(seg, field) {
        out.push(ReaderCall::Norms(field.to_string()));
    }
}

fn points(seg: &SegmentHandle, field: &str, out: &mut Vec<ReaderCall>) {
    if has_points(seg, field) {
        out.push(ReaderCall::PointValues(field.to_string()));
    }
}

/// The doc values a doc-values query reads, after its skipper.
pub fn doc_values(seg: &SegmentHandle, field: &str, out: &mut Vec<ReaderCall>) {
    if has_skipper(seg, field) {
        out.push(ReaderCall::DocValuesSkipper(field.to_string()));
    }
    out.extend(doc_values_call(seg, field));
}

/// The getter a field's doc values are read with, by their type (none
/// when the segment has no doc values of the field).
pub fn doc_values_call(seg: &SegmentHandle, field: &str) -> Option<ReaderCall> {
    match seg.field(field)?.doc_values {
        DocValuesType::None => None,
        DocValuesType::Numeric => Some(ReaderCall::NumericDocValues(field.to_string())),
        _ => Some(ReaderCall::DocValues(field.to_string())),
    }
}

/// SortedNumericDocValuesRangeQuery.scorerSupplier: the skipper's global
/// bounds answer a leaf the range misses or holds whole without the doc
/// values (docCountIgnoringDeletes).
pub fn sorted_numeric_range(seg: &SegmentHandle, field: &str, lo: i64, hi: i64, out: &mut Vec<ReaderCall>) -> Result<(), BoxErr> {
    if seg.field(field).is_none() {
        return Ok(());
    }
    if has_skipper(seg, field) {
        out.push(ReaderCall::DocValuesSkipper(field.to_string()));
        if let Some(s) = seg.dv_skipper(field)? {
            if s.min_value > hi || s.max_value < lo {
                return Ok(());
            }
            if s.doc_count == seg.max_doc && s.min_value >= lo && s.max_value <= hi {
                return Ok(());
            }
        }
    }
    if has_doc_values(seg, field) {
        out.push(ReaderCall::DocValues(field.to_string()));
    }
    Ok(())
}

/// The FieldExistsQuery nodes the searcher rewrites to a MatchAllDocsQuery
/// (every leaf's documents hold the field), and the calls that decided it.
fn exists_rewrites(reader: &mut IndexReader, q: &Query, out: &mut Vec<ReaderCall>, away: &mut Vec<String>) -> Result<(), BoxErr> {
    match q {
        Query::FieldExists { field } => {
            let mut all = true;
            for leaf in reader.leaves.iter_mut() {
                let seg = &mut leaf.seg;
                let Some(info) = seg.field(field).cloned() else {
                    all = false;
                    break;
                };
                if info.index_options != IndexOptions::None && !info.omit_norms {
                    // IndexReader.getDocCount: every leaf's Terms
                    let mut count = 0u64;
                    for l in reader.leaves.iter_mut() {
                        if has_terms(&l.seg, field) {
                            out.push(ReaderCall::Terms(field.clone()));
                            count += l.seg.field_data(field)?.map_or(0, |d| d.doc_count);
                        }
                    }
                    let max_doc: u64 = reader.leaves.iter().map(|l| l.seg.max_doc as u64).sum();
                    if count != max_doc {
                        all = false;
                    }
                    break;
                } else if info.vector_dimension != 0 {
                    out.push(ReaderCall::VectorValues(field.clone()));
                    all = false;
                    break;
                } else if info.doc_values != DocValuesType::None {
                    let max_doc = seg.max_doc as u64;
                    let mut whole = false;
                    if has_terms(seg, field) {
                        out.push(ReaderCall::Terms(field.clone()));
                        whole |= seg.field_data(field)?.map_or(0, |d| d.doc_count) == max_doc;
                    }
                    if has_points(seg, field) {
                        out.push(ReaderCall::PointValues(field.clone()));
                        whole |= seg.point_meta(field)?.is_some_and(|m| m.doc_count as u64 == max_doc);
                    }
                    if has_skipper(seg, field) {
                        out.push(ReaderCall::DocValuesSkipper(field.clone()));
                        whole |= seg.dv_skipper(field)?.is_some_and(|s| s.doc_count as u64 == max_doc);
                    }
                    if !whole {
                        all = false;
                        break;
                    }
                } else {
                    all = false;
                    break;
                }
            }
            if all {
                away.push(field.clone());
            }
            Ok(())
        }
        _ => {
            for child in children(q) {
                exists_rewrites(reader, child, out, away)?;
            }
            Ok(())
        }
    }
}

/// The sub-queries a query's weight asks for weights of.
pub fn children(q: &Query) -> Vec<&Query> {
    match q {
        Query::Bool { must, should, must_not, filter, .. } => must.iter().chain(should).chain(must_not).chain(filter).collect(),
        Query::ConstantScore(inner) => vec![inner],
        Query::Boost { query, .. } => vec![query],
        Query::DisMax { disjuncts, .. } => disjuncts.iter().collect(),
        Query::Covering { queries, .. } => queries.iter().collect(),
        Query::ToParentBlockJoin { child, .. } => vec![child],
        Query::ToChildBlockJoin { parent, .. } => vec![parent],
        Query::FunctionScore { query, .. } => vec![query],
        Query::IndexSortRange { fallback, .. } => vec![fallback],
        Query::LatLon(crate::lat_lon_query::LatLonQuery::IndexOrDocValues { index, dv }) => vec![index, dv],
        _ => Vec::new(),
    }
}

fn span_terms(q: &crate::spans::SpanQuery, out: &mut Vec<(String, Vec<u8>)>) {
    use crate::spans::SpanQuery as S;
    match q {
        S::Term { field, term } => out.push((field.clone(), term.clone())),
        S::Or { clauses, .. } | S::Near { clauses, .. } => clauses.iter().for_each(|c| span_terms(c, out)),
        S::Not { include, exclude, .. } => {
            span_terms(include, out);
            span_terms(exclude, out);
        }
        S::PositionRange { inner, .. } | S::FieldMasking { inner, .. } => span_terms(inner, out),
        S::Containing { big, little } | S::Within { big, little } => {
            span_terms(big, out);
            span_terms(little, out);
        }
        S::Gap { .. } | S::MultiTerm { .. } | S::Custom(_) | S::NoSpans { .. } => {}
    }
}

fn leaf_calls(
    seg: &mut SegmentHandle,
    q: &Query,
    needs_scores: bool,
    away: &[String],
    extra: ExtraCalls,
    out: &mut Vec<ReaderCall>,
) -> Result<(), BoxErr> {
    extra(q, seg, needs_scores, out)?;
    match q {
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
            // TermQuery: TermStates, then TermWeight.scorerSupplier on a
            // leaf that holds the term
            if matches!(q, Query::Term { .. }) {
                term_statistics(seg, field, needs_scores, out);
            } else if has_terms(seg, field) {
                out.push(ReaderCall::Terms(field.clone()));
            }
            if has_term(seg, field, term)? {
                postings(field, if needs_scores { FREQS } else { 0 }, out);
                norms(seg, field, needs_scores, out);
            }
        }
        Query::Phrase { field, .. } | Query::MultiPhrase { field, .. } => {
            term_statistics(seg, field, needs_scores, out);
            // PhraseQuery.getPhraseMatcher: each term's positions in
            // order, none once a term is missing from the leaf
            let mut all = has_terms(seg, field);
            if let Query::Phrase { terms, .. } = q {
                for t in terms {
                    if !has_term(seg, field, t)? {
                        all = false;
                        break;
                    }
                    postings(field, POSITIONS, out);
                }
            } else if let Query::MultiPhrase { terms, .. } = q {
                for group in terms {
                    let mut any = false;
                    for t in group {
                        any |= has_term(seg, field, t)?;
                    }
                    if !any {
                        all = false;
                        break;
                    }
                    postings(field, POSITIONS, out);
                }
            }
            if all {
                norms(seg, field, needs_scores, out);
            }
        }
        Query::Synonym { field, terms } => {
            term_statistics(seg, field, needs_scores, out);
            let mut any = false;
            for t in terms {
                any |= has_term(seg, field, t)?;
            }
            if any {
                postings(field, if needs_scores { FREQS } else { 0 }, out);
                norms(seg, field, needs_scores, out);
            }
        }
        Query::CombinedField { fields, terms } => {
            for (field, _) in fields {
                term_statistics(seg, field, needs_scores, out);
                let mut any = false;
                for t in terms {
                    any |= has_term(seg, field, t)?;
                }
                if any {
                    postings(field, if needs_scores { FREQS } else { 0 }, out);
                    norms(seg, field, needs_scores, out);
                }
            }
        }
        Query::TermSet { field, terms } => {
            // the constant-score rewrite: the leaf's terms, the postings
            // of those it holds (no flags)
            if has_terms(seg, field) {
                out.push(ReaderCall::Terms(field.clone()));
                for t in terms {
                    if has_term(seg, field, t)? {
                        postings(field, 0, out);
                        break;
                    }
                }
            }
        }
        Query::Automaton { field, automaton, binary, .. } => {
            // the constant score rewrite: the leaf's terms the automaton
            // accepts, each collected with its totalTermFreq
            // (AbstractMultiTermQueryConstantScoreWrapper.collectTerms),
            // then their postings
            if has_terms(seg, field) {
                out.push(ReaderCall::Terms(field.clone()));
                let any = seg.field_data(field)?.is_some_and(|d| d.terms.keys().any(|t| automaton.accepts_term(t, *binary)));
                if any {
                    out.push(ReaderCall::TermFrequencies(field.clone()));
                    postings(field, 0, out);
                }
            }
        }
        Query::MultiTerm { field, .. } => {
            // rewritten before a search; its terms read
            if has_terms(seg, field) {
                out.push(ReaderCall::Terms(field.clone()));
            }
        }
        Query::LongRange { field, .. }
        | Query::IntRange { field, .. }
        | Query::PointRange { field, .. }
        | Query::PointSet { field, .. }
        | Query::RangeField { field, .. } => points(seg, field, out),
        Query::FieldExists { field } => {
            if !away.contains(field) {
                if let Some(info) = seg.field(field) {
                    if info.index_options != IndexOptions::None && !info.omit_norms {
                        out.push(ReaderCall::Norms(field.clone()));
                    } else if info.vector_dimension != 0 {
                        out.push(ReaderCall::VectorValues(field.clone()));
                    } else if info.doc_values != DocValuesType::None {
                        out.extend(doc_values_call(seg, field));
                    }
                }
            }
        }
        Query::Bool { must, should, must_not, filter, .. } => {
            // BooleanWeight.scorerSupplier: a required clause with no
            // scorer supplier on the leaf ends it, no clause's scorer built
            let mut calls = Vec::new();
            for c in must.iter().chain(should) {
                leaf_calls(seg, c, needs_scores, away, extra, &mut calls)?;
            }
            for c in must_not.iter().chain(filter) {
                leaf_calls(seg, c, false, away, extra, &mut calls)?;
            }
            let mut null = false;
            for c in must.iter().chain(filter) {
                null |= null_on_leaf(seg, c)?;
            }
            if null {
                calls.retain(|c| !scorer_call(c));
            }
            out.extend(calls);
        }
        Query::ConstantScore(inner) => leaf_calls(seg, inner, false, away, extra, out)?,
        Query::Boost { query, .. } => leaf_calls(seg, query, needs_scores, away, extra, out)?,
        Query::DisMax { disjuncts, .. } => {
            for c in disjuncts {
                leaf_calls(seg, c, needs_scores, away, extra, out)?;
            }
        }
        Query::Covering { queries, .. } => {
            for c in queries {
                leaf_calls(seg, c, needs_scores, away, extra, out)?;
            }
        }
        Query::ToParentBlockJoin { child, score_mode, .. } => {
            let scores = needs_scores && *score_mode != crate::search::ScoreMode::None;
            leaf_calls(seg, child, scores, away, extra, out)?;
        }
        Query::ToChildBlockJoin { parent, .. } => leaf_calls(seg, parent, needs_scores, away, extra, out)?,
        Query::FunctionScore { query, .. } => leaf_calls(seg, query, needs_scores, away, extra, out)?,
        Query::DocValues { field, .. } | Query::BinaryDocValues { field, .. } => doc_values(seg, field, out),
        Query::SortedNumericRange { field, lo, hi } => sorted_numeric_range(seg, field, *lo, *hi, out)?,
        // the fallback weight answers (an index sorted on the field aside)
        Query::IndexSortRange { fallback, .. } => leaf_calls(seg, fallback, needs_scores, away, extra, out)?,
        Query::LongDistanceFeature { field, .. } | Query::LatLonDistanceFeature { field, .. } => {
            // the scorer supplier reads the points, then the doc values
            if has_points(seg, field) {
                out.push(ReaderCall::PointValues(field.clone()));
                if has_doc_values(seg, field) {
                    out.push(ReaderCall::DocValues(field.clone()));
                }
            }
        }
        Query::Intervals { field, .. } => {
            if has_terms(seg, field) {
                out.push(ReaderCall::Terms(field.clone()));
                postings(field, POSITIONS, out);
            }
        }
        Query::Span { query } => {
            let mut terms = Vec::new();
            span_terms(query, &mut terms);
            let field = query.field().map(str::to_string);
            for (f, t) in &terms {
                term_statistics(seg, f, needs_scores, out);
                if has_term(seg, f, t)? {
                    postings(f, POSITIONS, out);
                }
            }
            if let Some(f) = field {
                norms(seg, &f, needs_scores, out);
            }
        }
        Query::LatLon(l) => {
            use crate::lat_lon_query::LatLonQuery as L;
            match l {
                L::PointBox { field, .. } | L::PointDistance { field, .. } | L::PointGeometry { field, .. } => points(seg, field, out),
                L::DocValuesBox { field, .. } | L::DocValuesDistance { field, .. } | L::DocValuesGeometry { field, .. } => {
                    if has_doc_values(seg, field) {
                        out.push(ReaderCall::DocValues(field.clone()));
                    }
                }
                L::IndexOrDocValues { index, dv } => {
                    // IndexOrDocValuesQuery: both scorer suppliers
                    leaf_calls(seg, index, needs_scores, away, extra, out)?;
                    leaf_calls(seg, dv, needs_scores, away, extra, out)?;
                }
            }
        }
        Query::MatchAll
        | Query::MatchNone
        | Query::DocScores(_)
        | Query::DocFreqs(_)
        | Query::Rewrite(_)
        | Query::Custom(_)
        | Query::Predicate(_) => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postings_flags_nest_as_lucene_defines_them() {
        assert_eq!(POSITIONS & FREQS, FREQS);
        assert_eq!(OFFSETS & POSITIONS, POSITIONS);
        assert_eq!(PAYLOADS & POSITIONS, POSITIONS);
    }
}
