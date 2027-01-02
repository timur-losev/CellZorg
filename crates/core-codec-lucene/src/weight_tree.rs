// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/:
//   core/src/java/org/apache/lucene/search/{IndexSearcher,BooleanWeight,
//     ConstantScoreQuery,DisjunctionMaxQuery,BoostQuery,
//     AbstractMultiTermQueryConstantScoreWrapper,MultiTermQuery,
//     TermInSetQuery}.java (createWeight, rewrite(Query, boolean),
//     RewritingWeight.collectTerms and rewriteAsBooleanQuery)
//   join/src/java/org/apache/lucene/search/join/{ToParentBlockJoinQuery,
//     ToChildBlockJoinQuery}.java (createWeight)
//   and the classes the queries of `search::Query` stand for
//
// The queries IndexSearcher.createWeight meets while a query is weighted:
// a query whose Weight asks the searcher for its sub-queries' weights
// (a boolean query its clauses, a constant-score query its query, a
// disjunction its disjuncts) has them as children; one that weights its
// sub-query itself (a boost, a block join scoring its children) has none.
// A constant-score multi-term query that matches few terms on a leaf
// weights them there as a boolean query of term queries: the searcher
// meets those weights after the tree's, each a tree of its own.
//
// Each query is named by the Lucene class it stands for, as a profile
// names it (Class.getSimpleName, an anonymous class's superclass's).

use std::collections::BTreeMap;

use crate::reader::{BoxErr, IndexReader, SegmentHandle};
use crate::spans::SpanQuery;
use crate::search::{
    build_scorers, eval_leaf, has_scorer, searcher_rewrite, Query, ScoreMode, ScorerMap, Similarity,
};

/// AbstractMultiTermQueryConstantScoreWrapper.BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD
const BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD: usize = 16;

/// The Lucene class a query of the tree stands for, None where the tree
/// does not keep which one it is (the caller knows better).
pub fn class_name(q: &Query) -> Option<&'static str> {
    Some(match q {
        Query::Term { .. } | Query::TermWithStates { .. } => "TermQuery",
        // LongPoint / IntPoint / ...newRangeQuery: anonymous subclasses
        Query::LongRange { .. } | Query::IntRange { .. } | Query::PointRange { .. } => "PointRangeQuery",
        Query::RangeField { .. } => "RangeFieldQuery",
        Query::PointSet { .. } => "PointInSetQuery",
        Query::Phrase { .. } => "PhraseQuery",
        Query::Synonym { .. } => "SynonymQuery",
        Query::MultiPhrase { .. } => "MultiPhraseQuery",
        Query::CombinedField { .. } => "CombinedFieldQuery",
        Query::MatchAll => "MatchAllDocsQuery",
        Query::MatchNone => "MatchNoDocsQuery",
        // a TermInSetQuery or an AutomatonQuery under the default
        // CONSTANT_SCORE_BLENDED_REWRITE
        Query::TermSet { .. } | Query::Automaton { .. } => "MultiTermQueryConstantScoreBlendedWrapper",
        Query::Bool { .. } => "BooleanQuery",
        Query::FieldExists { .. } => "FieldExistsQuery",
        Query::ConstantScore(_) => "ConstantScoreQuery",
        Query::DocScores(_) => "DocAndScoreQuery",
        Query::DocFreqs(_) => "ReanalyzingTextQuery",
        Query::Predicate(p) => p.predicate.class_name(),
        Query::ToParentBlockJoin { .. } => "ToParentBlockJoinQuery",
        Query::ToChildBlockJoin { .. } => "ToChildBlockJoinQuery",
        Query::Boost { .. } => "BoostQuery",
        Query::DisMax { .. } => "DisjunctionMaxQuery",
        Query::Covering { .. } => "CoveringQuery",
        Query::SortedNumericRange { .. } => "SortedNumericDocValuesRangeQuery",
        Query::IndexSortRange { .. } => "IndexSortSortedNumericDocValuesRangeQuery",
        Query::LongDistanceFeature { .. } => "LongDistanceFeatureQuery",
        Query::LatLonDistanceFeature { .. } => "LatLonPointDistanceFeatureQuery",
        Query::LatLon(l) => l.class_name(),
        Query::Intervals { .. } => "IntervalQuery",
        Query::DocValues { matcher: crate::search::DvMatcher::Range { .. }, .. } => "SortedSetDocValuesRangeQuery",
        // DocValuesRewriteMethod.rewrite's wrapper around the query
        Query::DocValues {
            matcher: crate::search::DvMatcher::TermSet(_) | crate::search::DvMatcher::Automaton { text: Some(_), .. },
            ..
        } => "MultiTermQueryDocValuesWrapper",
        Query::Span { query } => return span_class_name(query),
        Query::DocValues { .. }
        | Query::BinaryDocValues { .. }
        | Query::FunctionScore { .. }
        | Query::MultiTerm { .. }
        | Query::Custom(_)
        | Query::Rewrite(_) => return None,
    })
}

/// The Lucene class of a span query (a span-first query and a position
/// range query are not told apart here).
fn span_class_name(q: &SpanQuery) -> Option<&'static str> {
    Some(match q {
        SpanQuery::Term { .. } => "SpanTermQuery",
        SpanQuery::Or { .. } => "SpanOrQuery",
        SpanQuery::Near { .. } => "SpanNearQuery",
        // SpanNearQuery.SpanGapQuery
        SpanQuery::Gap { .. } => "SpanGapQuery",
        SpanQuery::Not { .. } => "SpanNotQuery",
        SpanQuery::Containing { .. } => "SpanContainingQuery",
        SpanQuery::Within { .. } => "SpanWithinQuery",
        SpanQuery::FieldMasking { .. } => "FieldMaskingSpanQuery",
        SpanQuery::MultiTerm { .. } => "SpanMultiTermQueryWrapper",
        SpanQuery::PositionRange { .. } | SpanQuery::Custom(_) | SpanQuery::NoSpans { .. } => return None,
    })
}

/// A query whose weight a Weight asks the searcher for: the boost and
/// whether its scores are needed (the ScoreMode it is weighted with).
#[derive(Debug, Clone)]
pub struct WeightChild {
    pub query: Query,
    pub boost: f32,
    pub scores: bool,
}

/// The queries whose weights `q`'s Weight (weighted with `boost`, with or
/// without scores) asks the searcher for, in the order it asks. A Weight
/// that weights a sub-query itself (Query.createWeight, not the
/// searcher's) asks for what that sub-query's Weight asks for.
pub fn weight_children(q: &Query, boost: f32, scores: bool) -> Vec<WeightChild> {
    let child = |q: &Query, boost: f32, scores: bool| WeightChild { query: q.clone(), boost, scores };
    match q {
        // BooleanWeight: every clause, in the clauses' order (as Elasticsearch
        // builds them: MUST, MUST_NOT, SHOULD, FILTER); the MUST_NOT and
        // FILTER clauses without scores
        Query::Bool { must, should, must_not, filter, .. } => {
            let mut out: Vec<WeightChild> = must.iter().map(|c| child(c, boost, scores)).collect();
            out.extend(must_not.iter().map(|c| child(c, boost, false)));
            out.extend(should.iter().map(|c| child(c, boost, scores)));
            out.extend(filter.iter().map(|c| child(c, boost, false)));
            out
        }
        Query::ConstantScore(inner) => vec![child(inner, 1.0, false)],
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            disjuncts.iter().map(|d| child(d, boost, scores)).collect()
        }
        // ToParentBlockJoinQuery without child scores weights
        // ConstantScoreQuery(childQuery), which asks for the child's
        // weight; with scores it weights the child itself
        Query::ToParentBlockJoin { child: c, score_mode: ScoreMode::None, .. } => vec![child(c, boost, false)],
        Query::ToParentBlockJoin { child, .. } => weight_children(child, boost, scores),
        Query::ToChildBlockJoin { parent, .. } => weight_children(parent, boost, scores),
        // BoostQuery.createWeight: the query's own, boosted
        Query::Boost { query, boost: b } => weight_children(query, b * boost, scores),
        // a function query weights the wrapped query itself, then asks for
        // its filters' weights without scores
        Query::FunctionScore { query, function } => {
            let inner = if function.0.keeps_boost() { 1.0 } else { boost };
            let mut out = if function.0.weights_wrapped() { weight_children(query, inner, scores) } else { Vec::new() };
            out.extend(function.0.queries().iter().map(|f| child(f, 1.0, false)));
            out
        }
        // IndexOrDocValuesQuery weights both queries itself
        Query::LatLon(crate::lat_lon_query::LatLonQuery::IndexOrDocValues { index, dv }) => {
            let mut out = weight_children(index, boost, scores);
            out.extend(weight_children(dv, boost, scores));
            out
        }
        _ => Vec::new(),
    }
}

/// IndexSearcher.rewrite(query, needsScores): a query whose scores are not
/// needed is rewritten as a ConstantScoreQuery around it.
pub fn rewrite_for(reader: &mut IndexReader, q: &Query, needs_scores: bool) -> Result<Query, BoxErr> {
    if needs_scores {
        searcher_rewrite(reader, q)
    } else {
        searcher_rewrite(reader, &Query::ConstantScore(Box::new(q.clone())))
    }
}

/// A rewritten query weighted against the reader: what its leaves score
/// with.
pub struct Weighted {
    pub query: Query,
    scorers: ScorerMap,
}

impl Weighted {
    /// createWeight over the rewritten query (`query` is one already).
    pub fn new(reader: &mut IndexReader, query: Query, sim: Similarity) -> Result<Weighted, BoxErr> {
        let mut scorers = ScorerMap::new();
        build_scorers(reader, &query, sim, 1.0, &mut scorers)?;
        Ok(Weighted { query, scorers })
    }

    /// The documents `node` (a query of the weighted tree, weighted with
    /// `boost`) matches on the leaf, with their scores.
    pub fn leaf_matches(&self, seg: &mut SegmentHandle, node: &Query, boost: f32) -> Result<BTreeMap<i32, f32>, BoxErr> {
        eval_leaf(seg, node, &self.scorers, boost)
    }

    /// Whether `node`'s Weight supplies a scorer on the leaf.
    pub fn has_scorer(&self, seg: &mut SegmentHandle, node: &Query, boost: f32) -> Result<bool, BoxErr> {
        has_scorer(seg, node, &self.scorers, boost, None)
    }
}

/// RewritingWeight on a leaf (a constant-score multi-term query): the
/// query it weights there when its terms are few - a term query when one
/// term matches (or one term holds every document with the field), a
/// boolean query of term queries up to the threshold - and None when the
/// leaf has none of its terms or more than the threshold.
pub fn leaf_rewrite(seg: &mut SegmentHandle, q: &Query) -> Result<Option<Query>, BoxErr> {
    let (field, accept): (&str, Box<dyn Fn(&[u8]) -> bool + '_>) = match q {
        Query::TermSet { field, terms } => (field, Box::new(move |t: &[u8]| terms.iter().any(|x| x == t))),
        Query::Automaton { field, automaton, binary, .. } => {
            (field, Box::new(move |t: &[u8]| automaton.accepts_term(t, *binary)))
        }
        _ => return Ok(None),
    };
    let Some(data) = seg.field_data(field)? else {
        return Ok(None);
    };
    let mut collected: Vec<Vec<u8>> = Vec::new();
    let mut more = false;
    for (term, state) in &data.terms {
        if !accept(term) {
            continue;
        }
        if collected.len() == BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD {
            more = true;
            break;
        }
        if state.doc_freq as u64 == data.doc_count {
            // a term with every document of the field stands for them all
            collected = vec![term.clone()];
            break;
        }
        collected.push(term.clone());
    }
    let term = |t: Vec<u8>| Query::Term { field: field.to_string(), term: t };
    Ok(match collected.len() {
        _ if more => None,
        0 => None,
        // a boolean query of one clause rewrites to the clause
        1 => Some(term(collected.pop().expect("one term"))),
        _ => Some(Query::Bool {
            must: Vec::new(),
            should: collected.into_iter().map(term).collect(),
            must_not: Vec::new(),
            filter: Vec::new(),
            minimum_should_match: 0,
        }),
    })
}
