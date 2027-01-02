// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/:
//   core/src/java/org/apache/lucene/document/SortedSetDocValuesRangeQuery.java (toString)
//   core/src/java/org/apache/lucene/search/{TermQuery,PhraseWeight,
//     SynonymQuery,ConstantScoreWeight,ConstantScoreQuery,BooleanWeight,
//     BooleanQuery,BooleanClause,BoostQuery,DisjunctionMaxQuery,
//     MatchAllDocsQuery,MatchNoDocsQuery,PhraseQuery,MultiPhraseQuery,
//     TermInSetQuery,FieldExistsQuery,PointRangeQuery,PointInSetQuery,
//     DocAndScoreQuery,IndexSearcher}.java (explain, toString)
//   core/src/java/org/apache/lucene/search/similarities/Similarity.java
//     (SimScorer.explain: TermWeight's scorer without scores)
//   core/src/java/org/apache/lucene/search/LRUQueryCache.java
//     (CachingWrapperWeight: how a cached non-scoring weight explains)
//   core/src/java/org/apache/lucene/document/SortedNumericDocValuesRangeQuery.java
//     (toString)
//   core/src/java/org/apache/lucene/index/Term.java (toString(BytesRef))
//   core/src/java/org/apache/lucene/search/{WildcardQuery,PrefixQuery,
//     RegexpQuery,TermRangeQuery,AutomatonQuery}.java (toString)
//   core/src/java/org/apache/lucene/util/BytesRef.java (toString)
//   join/src/java/org/apache/lucene/search/join/{ToParentBlockJoinQuery,
//     ToChildBlockJoinQuery}.java (explain, toString)
//   queries/src/java/org/apache/lucene/queries/intervals/{IntervalQuery,
//     IntervalScoreFunction}.java (explain, toString)
//   queries/src/java/org/apache/lucene/queries/spans/SpanWeight.java (explain)
//   sandbox/src/java/org/apache/lucene/sandbox/search/{CombinedFieldQuery,
//     MultiNormsLeafSimScorer}.java (explain, toString)
//
// Weight.explain for the queries of `search::Query`: why one document of a
// leaf matched and how it scored, built the way each query's Weight
// builds it. A value that Lucene takes from the scorer (a boolean query's
// sum) is the score the search computes, so a hit's explanation carries
// its score. Query.toString (with the default field "") renders the
// queries that the descriptions name; queries whose class a `Query` does
// not keep (an automaton query's pattern, a point range's number type)
// are rendered by the caller's `QueryText` when it knows better.

use crate::explain::{java_float, Explanation};
use crate::reader::{BoxErr, IndexReader, SegmentHandle};
use crate::search::{
    build_scorers, eval_leaf, marked_key, multi_phrase_freqs, multi_phrase_key, phrase_freqs, phrase_key,
    searcher_rewrite, term_states_key, SimScorer, PhraseFreqs, Query, ScoreMode, ScorerMap, Similarity,
    SYNONYM_KEY_MARK,
};

/// How the caller renders the queries it built whose class a `Query`
/// does not keep.
pub trait QueryText {
    /// Query.toString(field) of `q`, or None to render it from the Query.
    fn text(&self, q: &Query, field: &str) -> Option<String>;

    /// The text a constant-score leaf's explanation names `q` by: the
    /// query whose weight explains it (an IndexOrDocValuesQuery explains
    /// with its doc values query's weight); its own text by default.
    fn leaf_text(&self, q: &Query, field: &str) -> Option<String> {
        self.text(q, field)
    }

    /// The class of `q`, where the caller built it as one of its own or
    /// knows which of several classes it stands for.
    fn class_name(&self, _q: &Query) -> Option<&'static str> {
        None
    }

    /// The query whose own Weight `q`'s Weight creates, where the caller
    /// built `q` as one that does (a query-time join's to query): the
    /// queries that Weight asks the searcher to weight are weighted
    /// under `q`'s. None by default.
    fn weighted_query(&self, _q: &Query) -> Option<&Query> {
        None
    }
}

/// Renders every query from the Query alone.
pub struct PlainText;

impl QueryText for PlainText {
    fn text(&self, _q: &Query, _field: &str) -> Option<String> {
        None
    }
}

/// What an explanation is built with: the similarity scores are computed
/// with, the simple class name of the searcher's similarity (which the
/// "weight(...)" descriptions name) and how queries are rendered.
pub struct ExplainContext<'a> {
    pub sim: Similarity,
    pub sim_name: &'a str,
    pub text: &'a dyn QueryText,
    /// Whether the searcher has a query cache: IndexSearcher.createWeight
    /// then wraps every non-scoring weight (a filter or prohibited clause)
    /// in LRUQueryCache's CachingWrapperWeight, a ConstantScoreWeight of
    /// score 1 that explains as the query's text.
    pub query_cache: bool,
}

/// IndexSearcher.explain for documents given as (leaf, segment docID):
/// the query rewritten against the reader and weighted once, then each
/// document's explanation in its leaf.
pub fn explain_docs(
    reader: &mut IndexReader,
    q: &Query,
    cx: &ExplainContext,
    docs: &[(usize, i32)],
) -> Result<Vec<Explanation>, BoxErr> {
    let q = searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, &q, cx.sim, 1.0, &mut scorers)?;
    let mut out = Vec::with_capacity(docs.len());
    for &(leaf, doc) in docs {
        let leaf = &mut reader.leaves[leaf];
        let at = LeafDoc { doc_base: leaf.doc_base, doc };
        out.push(explain_in(&mut leaf.seg, &q, &scorers, 1.0, at, cx)?);
    }
    Ok(out)
}

/// A document of a leaf.
#[derive(Clone, Copy)]
struct LeafDoc {
    doc_base: i32,
    doc: i32,
}

/// A query whose explanation is not built yet: the caller reports it as
/// not supported.
#[derive(Debug, Clone)]
pub struct ExplainUnsupported(pub String);

impl std::fmt::Display for ExplainUnsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ExplainUnsupported {}

/// The doc's freq of a term in a segment (none: the term is not on it).
fn term_freq(seg: &mut SegmentHandle, field: &str, term: &[u8], doc: i32) -> Result<Option<i32>, BoxErr> {
    let state = match seg.field_data(field)? {
        Some(data) => match data.terms.get(term) {
            Some(s) => s.clone(),
            None => return Ok(None),
        },
        None => return Ok(None),
    };
    let postings = seg.postings(field, &state)?;
    Ok(postings.binary_search_by_key(&doc, |(d, _)| *d).ok().map(|i| postings[i].1))
}

/// The doc's norm in the field (1 without one).
fn norm(seg: &mut SegmentHandle, field: &str, doc: i32) -> Result<i64, BoxErr> {
    Ok(seg.field_data(field)?.and_then(|d| d.norms.get(doc as usize).copied()).unwrap_or(1))
}

/// "weight(<query> in <doc>) [<similarity>], result of:" over a
/// similarity explanation.
fn weight_explanation(q: &Query, doc: i32, score: Explanation, cx: &ExplainContext) -> Explanation {
    let desc = format!("weight({} in {doc}) [{}], result of:", query_string(q, "", cx.text), cx.sim_name);
    Explanation::matched(score.value, desc, vec![score])
}

/// ConstantScoreWeight.explain of a query whose matches score alike.
fn constant_score(
    seg: &mut SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
    at: LeafDoc,
    cx: &ExplainContext,
) -> Result<Explanation, BoxErr> {
    let text = cx.text.leaf_text(q, "").unwrap_or_else(|| match q {
        // IndexOrDocValuesQuery explains with its doc values weight
        Query::LatLon(crate::lat_lon_query::LatLonQuery::IndexOrDocValues { dv, .. }) => query_string(dv, "", cx.text),
        _ => query_string(q, "", cx.text),
    });
    Ok(match eval_leaf(seg, q, scorers, boost)?.get(&at.doc) {
        Some(&score) => {
            let desc = if score == 1.0 { text } else { format!("{text}^{}", java_float(score)) };
            Explanation::float(score, desc, vec![])
        }
        None => Explanation::no_match(format!("{text} doesn't match id {}", at.doc), vec![]),
    })
}

/// LRUQueryCache.CachingWrapperWeight's explain (ConstantScoreWeight's
/// with score 1): the query's text when the document matches.
fn cached_explanation(
    seg: &mut SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
    at: LeafDoc,
    cx: &ExplainContext,
) -> Result<Explanation, BoxErr> {
    let text = query_string(unscored_weight_query(q), "", cx.text);
    Ok(if eval_leaf(seg, q, scorers, boost)?.contains_key(&at.doc) {
        Explanation::float(1.0, text, vec![])
    } else {
        Explanation::no_match(format!("{text} doesn't match id {}", at.doc), vec![])
    })
}

/// The query of the weight a query is weighted with without scores
/// (Weight.getQuery): a boost's wrapped query, and a function's that
/// hands its wrapped query's weight over.
fn unscored_weight_query(q: &Query) -> &Query {
    match q {
        Query::Boost { query, .. } => unscored_weight_query(query),
        Query::FunctionScore { query, function } if function.0.unscored_is_wrapped() => unscored_weight_query(query),
        _ => q,
    }
}

/// PhraseWeight.explain over a phrase's freqs on the segment.
fn phrase_explanation(
    seg: &mut SegmentHandle,
    q: &Query,
    field: &str,
    freqs: Option<PhraseFreqs>,
    scorer: Option<&SimScorer>,
    at: LeafDoc,
    cx: &ExplainContext,
) -> Result<Explanation, BoxErr> {
    let (Some(freqs), Some(scorer)) = (freqs, scorer) else {
        return Ok(Explanation::no_match("no matching terms", vec![]));
    };
    // PhraseWeight.explain builds the segment's phrase matcher first
    scorer.probe()?;
    let freq = match freqs.get(&at.doc) {
        None => return Ok(Explanation::no_match("no matching terms", vec![])),
        Some(None) => return Ok(Explanation::no_match("no matching phrase", vec![])),
        Some(Some(f)) => *f,
    };
    let freq = Explanation::float(freq, format!("phraseFreq={}", java_float(freq)), vec![]);
    let score = scorer.try_explain(freq, norm(seg, field, at.doc)?)?;
    Ok(weight_explanation(q, at.doc, score, cx))
}

/// Weight.explain of `q` (rewritten, weighted with `boost`) for a
/// document of the segment.
fn explain_in(
    seg: &mut SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
    at: LeafDoc,
    cx: &ExplainContext,
) -> Result<Explanation, BoxErr> {
    let doc = at.doc;
    match q {
        Query::LongDistanceFeature { .. } | Query::LatLonDistanceFeature { .. } => crate::distance_feature::explain(seg, q, boost, doc),
        // TermWeight.explain
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
            let key = match q {
                Query::TermWithStates { doc_freq, .. } => term_states_key(field, term, *doc_freq, boost),
                _ => (field.clone(), term.clone(), boost.to_bits()),
            };
            let scorer = scorers.get(&key).and_then(Option::as_ref);
            // TermWeight.explain builds the segment's TermScorer first
            if let Some(scorer) = scorer {
                if seg.field_data(field)?.is_some_and(|d| d.terms.contains_key(term)) {
                    scorer.probe()?;
                }
            }
            match (scorer, term_freq(seg, field, term, doc)?) {
                (Some(scorer), Some(freq)) => {
                    let freq = Explanation::float(freq as f32, "freq, occurrences of term within document", vec![]);
                    let score = scorer.try_explain(freq, norm(seg, field, doc)?)?;
                    Ok(weight_explanation(q, doc, score, cx))
                }
                _ => Ok(Explanation::no_match("no matching term", vec![])),
            }
        }
        Query::Phrase { field, terms, positions, slop } => {
            let scorer = scorers.get(&phrase_key(field, terms, boost)).and_then(Option::as_ref);
            let freqs = phrase_freqs(seg, field, terms, positions, *slop)?;
            phrase_explanation(seg, q, field, freqs, scorer, at, cx)
        }
        Query::MultiPhrase { field, terms, positions, slop } => {
            let scorer = scorers.get(&multi_phrase_key(field, terms, boost)).and_then(Option::as_ref);
            let freqs = multi_phrase_freqs(seg, field, terms, positions, *slop)?;
            phrase_explanation(seg, q, field, freqs, scorer, at, cx)
        }
        // SynonymWeight.explain: the sum of the terms' freqs
        Query::Synonym { field, terms } => {
            let scorer = scorers.get(&marked_key(SYNONYM_KEY_MARK, field, terms.iter(), boost)).and_then(Option::as_ref);
            // SynonymWeight.explain builds the segment's scorer first
            if let Some(scorer) = scorer {
                if seg.field_data(field)?.is_some_and(|d| terms.iter().any(|t| d.terms.contains_key(t))) {
                    scorer.probe()?;
                }
            }
            let mut freq: Option<f32> = None;
            for t in terms {
                if let Some(f) = term_freq(seg, field, t, doc)? {
                    *freq.get_or_insert(0.0) += f as f32;
                }
            }
            match (scorer, freq) {
                (Some(scorer), Some(freq)) => {
                    let freq = Explanation::float(freq, format!("termFreq={}", java_float(freq)), vec![]);
                    let score = scorer.try_explain(freq, norm(seg, field, doc)?)?;
                    Ok(weight_explanation(q, doc, score, cx))
                }
                _ => Ok(Explanation::no_match("no matching term", vec![])),
            }
        }
        Query::MatchNone => Ok(Explanation::no_match("", vec![])),
        Query::MatchAll
        | Query::FieldExists { .. }
        | Query::TermSet { .. }
        | Query::Automaton { .. }
        | Query::DocValues { .. }
        | Query::BinaryDocValues { .. }
        | Query::SortedNumericRange { .. }
        | Query::IndexSortRange { .. }
        | Query::LongRange { .. }
        | Query::IntRange { .. }
        | Query::PointRange { .. }
        | Query::RangeField { .. }
        | Query::PointSet { .. }
        | Query::LatLon(_)
        | Query::ConstantScore(_) => constant_score(seg, q, scorers, boost, at, cx),
        // a ConstantScoreWeight's explanation, which the query refines
        // when the document matches
        Query::Predicate(p) => {
            let e = constant_score(seg, q, scorers, boost, at, cx)?;
            Ok(if e.matched { p.predicate.explain_match(boost, e.description) } else { e })
        }
        // DocAndScoreQuery's weight
        Query::DocScores(by_segment) => {
            let total: usize = by_segment.values().map(Vec::len).sum();
            Ok(match eval_leaf(seg, q, scorers, boost)?.get(&doc) {
                Some(&score) => Explanation::float(score, format!("within top {total} docs"), vec![]),
                None => Explanation::no_match(format!("not in top {total} docs"), vec![]),
            })
        }
        // ReanalyzingTextQuery's weight: the frequency its reading found,
        // explained by the similarity under the query it confirmed
        Query::DocFreqs(d) => {
            let found = d.by_segment.get(&seg.seg_name).and_then(|docs| docs.iter().find(|(x, _)| *x == doc)).map(|&(_, f)| f);
            let (Some(freq), Some(scorer)) = (found, d.scorer(boost)?) else {
                return Ok(Explanation::no_match("No matching phrase", vec![]));
            };
            let freq = Explanation::float(freq, format!("phraseFreq={}", java_float(freq)), vec![]);
            let score = scorer.try_explain(freq, norm(seg, &d.field, doc)?)?;
            Ok(weight_explanation(&d.query, doc, score, cx))
        }
        // BoostQuery: the wrapped query's weight, with the boost
        Query::Boost { query, boost: b } => explain_in(seg, query, scorers, b * boost, at, cx),
        Query::Covering { queries, minimum } => {
            let Some(min) = crate::covering::minimum_on(seg, minimum, doc)? else {
                return Ok(crate::covering::explain(None, vec![]));
            };
            let mut subs = Vec::with_capacity(queries.len());
            for sub in queries {
                subs.push(explain_in(seg, sub, scorers, boost, at, cx)?);
            }
            Ok(crate::covering::explain(Some(min), subs))
        }
        Query::DisMax { disjuncts, tie_breaker } => {
            let (mut matched, mut max, mut other_sum) = (false, 0f64, 0f64);
            let (mut on_match, mut on_no_match) = (Vec::new(), Vec::new());
            for sub in disjuncts {
                let e = explain_in(seg, sub, scorers, boost, at, cx)?;
                if e.matched {
                    matched = true;
                    let score = e.value.double_value();
                    if score >= max {
                        other_sum += max;
                        max = score;
                    } else {
                        other_sum += score;
                    }
                    on_match.push(e);
                } else if !matched {
                    on_no_match.push(e);
                }
            }
            Ok(if matched {
                let score = (max + other_sum * *tie_breaker as f64) as f32;
                let desc = if *tie_breaker == 0.0 {
                    "max of:".to_string()
                } else {
                    format!("max plus {} times others of:", java_float(*tie_breaker))
                };
                Explanation::float(score, desc, on_match)
            } else {
                Explanation::no_match("No matching clause", on_no_match)
            })
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let clauses = (&must[..], &should[..], &must_not[..], &filter[..]);
            bool_explanation(seg, q, clauses, *minimum_should_match, scorers, boost, at, cx, true)
        }
        // a FilterScorer over the wrapped query: no match without the
        // wrapped query's, else the function's explanation
        Query::FunctionScore { query, function } => {
            let (inner_boost, own) = if function.0.keeps_boost() { (1.0, boost) } else { (boost, 1.0) };
            let inner = if function.0.sub_query_scores() {
                explain_in(seg, query, scorers, inner_boost, at, cx)?
            } else {
                explain_unscored(seg, query, scorers, inner_boost, at, cx)?
            };
            if !inner.matched {
                return Ok(inner);
            }
            let mut query_docs = Vec::new();
            let mut query_texts = Vec::new();
            for sub in function.0.queries() {
                query_docs.push(eval_leaf(seg, &sub, scorers, 1.0)?.into_keys().collect());
                query_texts.push(query_string(&sub, "", cx.text));
            }
            let own_text = query_string(q, "", cx.text);
            function.0.explain_doc_named(seg, doc, inner, query_docs, query_texts, own, scorers.query_terms(function)?, &own_text)
        }
        // BlockJoinWeight.explain / BlockJoinScorer.explain: the best
        // matching child of the block (the worst for score mode Min)
        Query::ToParentBlockJoin { child, parents, score_mode } => {
            let scores = eval_leaf(seg, q, scorers, boost)?;
            let Some(&score) = scores.get(&doc) else {
                return Ok(Explanation::no_match("Not a match", vec![]));
            };
            let parent_docs: Vec<i32> = eval_leaf(seg, parents, scorers, boost)?.into_keys().collect();
            let prev = parent_docs.partition_point(|&p| p < doc);
            let first = if prev == 0 { 0 } else { parent_docs[prev - 1] + 1 };
            let mut matches = 0;
            let mut best: Option<Explanation> = None;
            let mut worst: Option<Explanation> = None;
            for child_doc in first..doc {
                let e = explain_in(seg, child, scorers, boost, LeafDoc { doc: child_doc, ..at }, cx)?;
                if e.matched {
                    matches += 1;
                    let v = e.value.double_value();
                    if best.as_ref().is_none_or(|b| v > b.value.double_value()) {
                        best = Some(e.clone());
                    }
                    if worst.as_ref().is_none_or(|w| v < w.value.double_value()) {
                        worst = Some(e);
                    }
                }
            }
            let sub = if *score_mode == ScoreMode::Min { worst } else { best };
            let desc = format!(
                "Score based on {matches} child docs in range from {} to {}, using score mode {:?}",
                at.doc_base + first,
                at.doc_base + doc - 1,
                score_mode
            );
            Ok(Explanation::float(score, desc, sub.into_iter().collect()))
        }
        // ToChildBlockJoinWeight.explain
        Query::ToChildBlockJoin { parent, parents } => {
            let scores = eval_leaf(seg, q, scorers, boost)?;
            let Some(&score) = scores.get(&doc) else {
                return Ok(Explanation::no_match("Not a match", vec![]));
            };
            let parent_docs: Vec<i32> = eval_leaf(seg, parents, scorers, boost)?.into_keys().collect();
            let at_parent = parent_docs.partition_point(|&p| p < doc);
            let parent_doc = parent_docs[at_parent];
            let inner = explain_in(seg, parent, scorers, boost, LeafDoc { doc: parent_doc, ..at }, cx)?;
            let desc = format!("Score based on parent document {}", parent_doc + at.doc_base);
            Ok(Explanation::float(score, desc, vec![inner]))
        }
        // CombinedFieldWeight.explain: the weighted frequency and the
        // combined norm through the similarity
        Query::CombinedField { fields, terms } => {
            let scorer = scorers.get(&crate::search::combined_field_key(fields, terms, boost)).and_then(Option::as_ref);
            match (scorer, crate::combined_field::leaf_freqs(seg, fields, terms)?.get(&doc)) {
                (Some(scorer), Some(&(freq, norm))) => {
                    let freq = Explanation::float(freq, format!("termFreq={}", java_float(freq)), vec![]);
                    let score = scorer.try_explain(freq, norm)?;
                    let desc = format!("weight({} in {doc}), result of:", query_string(q, "", cx.text));
                    Ok(Explanation::matched(score.value, desc, vec![score]))
                }
                _ => Ok(Explanation::no_match("no matching term", vec![])),
            }
        }
        // SpanWeight.explain: the sloppy frequency of the spans through
        // the similarity
        Query::Span { query: span } => {
            let freqs = {
                let mut leaf = crate::intervals::SegmentLeaf::new(seg);
                crate::spans::sloppy_freqs(span, &mut leaf)?
            };
            let Some(&(_, freq)) = freqs.iter().find(|(d, _)| *d == doc) else {
                return Ok(Explanation::no_match("no matching term", vec![]));
            };
            match scorers.get(&crate::search::span_key(span, boost)).and_then(Option::as_ref) {
                Some(scorer) => {
                    let norm = match span.weight_field() {
                        Some(field) => norm(seg, field, doc)?,
                        None => 1,
                    };
                    let freq = Explanation::float(freq, format!("phraseFreq={}", java_float(freq)), vec![]);
                    let score = scorer.try_explain(freq, norm)?;
                    Ok(weight_explanation(q, doc, score, cx))
                }
                // a weight without terms: no sim scorer
                None => {
                    Ok(Explanation::float(0.0, format!("match {} in {doc} without score", query_string(q, "", cx.text)), vec![]))
                }
            }
        }
        // IntervalWeight.explain: the saturation function over the
        // interval frequency
        Query::Intervals { field, source } => {
            let freqs = {
                let mut leaf = crate::intervals::SegmentLeaf::new(seg);
                crate::intervals::freqs_leaf(&mut leaf, field, source)?
            };
            let Some(&freq) = freqs.get(&doc) else {
                return Ok(Explanation::no_match("no matching intervals", vec![]));
            };
            let text = query_string(q, "", cx.text);
            Ok(Explanation::float(
                crate::intervals::saturation(boost, freq),
                "Saturation function on interval frequency, computed as w * S / (S + k) from:",
                vec![
                    Explanation::float(boost, "w, weight of this function", vec![]),
                    Explanation::float(1.0, "k, pivot feature value that would give a score contribution equal to w/2", vec![]),
                    Explanation::float(freq, format!("S, the sloppy frequency of the interval query {text}"), vec![]),
                ],
            ))
        }
        Query::MultiTerm { .. } | Query::Custom(_) | Query::Rewrite(_) => {
            Err("explaining a query that was not rewritten".into())
        }
    }
}

/// Weight.explain of a weight created without scores by the query itself
/// (Query.createWeight with COMPLETE_NO_SCORES, not through the
/// searcher): a boolean query's clauses are then all weighted as filters,
/// through the query cache.
fn explain_unscored(
    seg: &mut SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
    at: LeafDoc,
    cx: &ExplainContext,
) -> Result<Explanation, BoxErr> {
    match q {
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let clauses = (&must[..], &should[..], &must_not[..], &filter[..]);
            bool_explanation(seg, q, clauses, *minimum_should_match, scorers, boost, at, cx, false)
        }
        Query::Boost { query, boost: b } => explain_unscored(seg, query, scorers, b * boost, at, cx),
        // TermWeight without scores on a searcher without a query cache:
        // its SimScorer scores 0 and explains as SimScorer.explain does
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } if !cx.query_cache => {
            Ok(match term_freq(seg, field, term, at.doc)? {
                Some(freq) => {
                    let freq = Explanation::float(freq as f32, "freq, occurrences of term within document", vec![]);
                    let desc = format!("score(freq={}), with freq of:", crate::explain::java_float(freq.value.float_value()));
                    weight_explanation(q, at.doc, Explanation::float(0.0, desc, vec![freq]), cx)
                }
                None => Explanation::no_match("no matching term", vec![]),
            })
        }
        _ => explain_in(seg, q, scorers, boost, at, cx),
    }
}

/// The clauses of a boolean query in the order BoolQueryBuilder adds
/// them: MUST, MUST_NOT, SHOULD, FILTER.
fn clauses<'a>(
    must: &'a [Query],
    should: &'a [Query],
    must_not: &'a [Query],
    filter: &'a [Query],
) -> impl Iterator<Item = (Occur, &'a Query)> {
    must.iter()
        .map(|q| (Occur::Must, q))
        .chain(must_not.iter().map(|q| (Occur::MustNot, q)))
        .chain(should.iter().map(|q| (Occur::Should, q)))
        .chain(filter.iter().map(|q| (Occur::Filter, q)))
}

/// BooleanClause.Occur
#[derive(Clone, Copy, PartialEq)]
enum Occur {
    Must,
    Filter,
    Should,
    MustNot,
}

impl Occur {
    /// Occur.toString
    fn as_str(self) -> &'static str {
        match self {
            Occur::Must => "+",
            Occur::Filter => "#",
            Occur::Should => "",
            Occur::MustNot => "-",
        }
    }
}

/// BooleanWeight.explain; the value of a match is the score the search
/// gives the document. `scores`: the weight was created with scores.
#[allow(clippy::too_many_arguments)]
fn bool_explanation(
    seg: &mut SegmentHandle,
    q: &Query,
    (must, should, must_not, filter): (&[Query], &[Query], &[Query], &[Query]),
    minimum_should_match: i32,
    scorers: &ScorerMap,
    boost: f32,
    at: LeafDoc,
    cx: &ExplainContext,
    scores: bool,
) -> Result<Explanation, BoxErr> {
    let mut subs = Vec::new();
    let mut failing_optionals = Vec::new();
    let (mut fail, mut match_count, mut should_match_count) = (false, 0, 0);
    for (occur, clause) in clauses(must, should, must_not, filter) {
        let scoring = scores && matches!(occur, Occur::Must | Occur::Should);
        // a clause weighted without scores: through the query cache, else
        // the clause's own weight created without scores
        let e = if scoring {
            explain_in(seg, clause, scorers, boost, at, cx)?
        } else if cx.query_cache {
            cached_explanation(seg, clause, scorers, boost, at, cx)?
        } else {
            explain_unscored(seg, clause, scorers, boost, at, cx)?
        };
        if e.matched {
            match occur {
                Occur::Must | Occur::Should => subs.push(e),
                Occur::Filter => subs.push(Explanation::float(
                    0.0,
                    "match on required clause, product of:",
                    vec![Explanation::float(0.0, format!("{} clause", Occur::Filter.as_str()), vec![]), e],
                )),
                Occur::MustNot => {
                    let desc = format!("match on prohibited clause ({})", query_string(clause, "", cx.text));
                    subs.push(Explanation::no_match(desc, vec![e]));
                    fail = true;
                }
            }
            if occur != Occur::MustNot {
                match_count += 1;
            }
            if occur == Occur::Should {
                should_match_count += 1;
            }
        } else if matches!(occur, Occur::Must | Occur::Filter) {
            let desc = format!("no match on required clause ({})", query_string(clause, "", cx.text));
            subs.push(Explanation::no_match(desc, vec![e]));
            fail = true;
        } else if occur == Occur::Should {
            let desc = format!("no match on optional clause ({})", query_string(clause, "", cx.text));
            failing_optionals.push(Explanation::no_match(desc, vec![e]));
        }
    }
    if fail {
        return Ok(Explanation::no_match("Failure to meet condition(s) of required/prohibited clause(s)", subs));
    }
    if match_count == 0 {
        subs.extend(failing_optionals);
        return Ok(Explanation::no_match("No matching clauses", subs));
    }
    if should_match_count < minimum_should_match {
        subs.extend(failing_optionals);
        let desc = format!(
            "Failure to match minimum number of optional clauses: {minimum_should_match}, matched: {should_match_count}"
        );
        return Ok(Explanation::no_match(desc, subs));
    }
    // the scorer's score (BooleanWeight pulls a scorer for it)
    match eval_leaf(seg, q, scorers, boost)?.get(&at.doc) {
        Some(&score) => Ok(Explanation::float(score, "sum of:", subs)),
        None => {
            subs.extend(failing_optionals);
            Ok(Explanation::no_match("No matching clauses", subs))
        }
    }
}

// ---------------- Query.toString ----------------

/// Term.toString(BytesRef): the term as UTF-8 text, else its bytes as
/// BytesRef prints them.
pub fn term_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes_ref_string(bytes),
    }
}

/// BytesRef.toString: "[" hex bytes, space separated "]".
pub fn bytes_ref_string(bytes: &[u8]) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// A point's sortable bytes as the long (8 bytes) or int (4 bytes) they
/// encode, other widths as their bytes.
fn sortable_text(bytes: &[u8]) -> String {
    match bytes.len() {
        8 => crate::segment_writer::sortable_bytes_to_long(bytes).to_string(),
        4 => (i32::from_be_bytes(bytes.try_into().expect("4 bytes")) ^ i32::MIN).to_string(),
        _ => bytes_ref_string(bytes),
    }
}

/// "field:" unless the field is the default one.
fn prefix(q_field: &str, field: &str) -> String {
    if q_field == field {
        String::new()
    } else {
        format!("{q_field}:")
    }
}

/// A clause of a boolean or disjunction query: a boolean query in
/// parentheses.
fn clause_string(q: &Query, field: &str, text: &dyn QueryText) -> String {
    let s = query_string(q, field, text);
    if matches!(q, Query::Bool { .. }) {
        format!("({s})")
    } else {
        s
    }
}

/// Query.toString(field).
pub fn query_string(q: &Query, field: &str, text: &dyn QueryText) -> String {
    if let Some(s) = text.text(q, field) {
        return s;
    }
    match q {
        Query::Term { field: f, term } | Query::TermWithStates { field: f, term, .. } => {
            format!("{}{}", prefix(f, field), term_text(term))
        }
        Query::Phrase { field: f, terms, positions, slop } => {
            let max = positions.last().copied().unwrap_or(-1);
            let mut pieces: Vec<Option<String>> = vec![None; (max + 1).max(0) as usize];
            for (t, p) in terms.iter().zip(positions) {
                let piece = &mut pieces[*p as usize];
                *piece = Some(match piece.take() {
                    None => term_text(t),
                    Some(s) => format!("{s}|{}", term_text(t)),
                });
            }
            let body: Vec<String> = pieces.into_iter().map(|p| p.unwrap_or_else(|| "?".to_string())).collect();
            let slop = if *slop != 0 { format!("~{slop}") } else { String::new() };
            format!("{}\"{}\"{slop}", prefix(f, field), body.join(" "))
        }
        Query::MultiPhrase { field: f, terms, positions, slop } => {
            let mut out = format!("{}\"", prefix(f, field));
            let mut last = -1;
            for (i, (slot, p)) in terms.iter().zip(positions).enumerate() {
                if i != 0 {
                    out.push(' ');
                    for _ in 1..(p - last) {
                        out.push_str("? ");
                    }
                }
                if slot.len() > 1 {
                    let ts: Vec<String> = slot.iter().map(|t| term_text(t)).collect();
                    out.push_str(&format!("({})", ts.join(" ")));
                } else if let Some(t) = slot.first() {
                    out.push_str(&term_text(t));
                }
                last = *p;
            }
            out.push('"');
            if *slop != 0 {
                out.push_str(&format!("~{slop}"));
            }
            out
        }
        Query::Synonym { field: f, terms } => {
            let ts: Vec<String> = terms.iter().map(|t| format!("{}{}", prefix(f, field), term_text(t))).collect();
            format!("Synonym({})", ts.join(" "))
        }
        Query::CombinedField { fields, terms } => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(f, w)| if *w != 1.0 { format!("{f}^{}", java_float(*w)) } else { f.clone() })
                .collect();
            let ts: Vec<String> = terms.iter().map(|t| term_text(t)).collect();
            format!("CombinedFieldQuery(({})({}))", fs.join(" "), ts.join(" "))
        }
        Query::MatchAll => "*:*".to_string(),
        Query::MatchNone => "MatchNoDocsQuery(\"\")".to_string(),
        Query::TermSet { field: f, terms } => {
            let mut sorted: Vec<&Vec<u8>> = terms.iter().collect();
            sorted.sort();
            sorted.dedup();
            let ts: Vec<String> = sorted.into_iter().map(|t| term_text(t)).collect();
            format!("{f}:({})", ts.join(" "))
        }
        Query::FieldExists { field: f } => format!("FieldExistsQuery [field={f}]"),
        Query::ConstantScore(inner) => format!("ConstantScore({})", query_string(inner, field, text)),
        Query::Boost { query, boost } => format!("({})^{}", query_string(query, field, text), java_float(*boost)),
        Query::Covering { queries, minimum } => {
            crate::covering::to_string(queries.iter().map(|q| query_string(q, field, text)).collect(), minimum)
        }
        Query::DisMax { disjuncts, tie_breaker } => {
            let ds: Vec<String> = disjuncts.iter().map(|d| clause_string(d, field, text)).collect();
            let tie = if *tie_breaker != 0.0 { format!("~{}", java_float(*tie_breaker)) } else { String::new() };
            format!("({}){tie}", ds.join(" | "))
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let parts: Vec<String> = clauses(must, should, must_not, filter)
                .map(|(occur, c)| format!("{}{}", occur.as_str(), clause_string(c, field, text)))
                .collect();
            let body = parts.join(" ");
            if *minimum_should_match > 0 {
                format!("({body})~{minimum_should_match}")
            } else {
                body
            }
        }
        // LongPoint / IntPoint ranges print their numbers
        Query::LongRange { field: f, lo, hi } => format!("{}[{lo} TO {hi}]", prefix(f, field)),
        Query::IntRange { field: f, lo, hi } => format!("{}[{lo} TO {hi}]", prefix(f, field)),
        Query::SortedNumericRange { field: f, lo, hi } | Query::IndexSortRange { field: f, lo, hi, .. } => {
            format!("{}[{lo} TO {hi}]", prefix(f, field))
        }
        Query::LongDistanceFeature { .. } | Query::LatLonDistanceFeature { .. } => crate::distance_feature::query_string(q, field),
        // IndexOrDocValuesQuery.toString
        Query::LatLon(crate::lat_lon_query::LatLonQuery::IndexOrDocValues { index, dv }) => format!(
            "IndexOrDocValuesQuery(indexQuery={}, dvQuery={})",
            query_string(index, field, text),
            query_string(dv, field, text)
        ),
        Query::LatLon(l) => l.to_string(field),
        // a numeric field's range explains as its doc values query
        // (IndexOrDocValuesQuery explains with it): the sortable long or
        // int the point encodes
        Query::PointRange { field: f, lower, upper } => {
            format!("{}[{} TO {}]", prefix(f, field), sortable_text(lower), sortable_text(upper))
        }
        Query::PointSet { field: f, points } => {
            let ps: Vec<String> = points.iter().map(|p| sortable_text(p)).collect();
            format!("{}{{{}}}", prefix(f, field), ps.join(" "))
        }
        // RangeFieldQuery's bounds need the range's type: the caller's
        // QueryText renders them, its bytes otherwise
        Query::RangeField { field: f, range, relation } => {
            format!("{}<ranges:{} {}>", prefix(f, field), bytes_ref_string(range), relation.name())
        }
        Query::Automaton { field: f, text: Some(t), .. } => t.render(f, field),
        // AutomatonQuery.toString: the class, then Automaton.toString,
        // Object's (the class and the identity hash, which no two JVMs
        // share: the automaton's address here)
        Query::Automaton { field: f, automaton, .. } => format!(
            "{}AutomatonQuery {{\norg.apache.lucene.util.automaton.Automaton@{:x}}}",
            prefix(f, field),
            std::sync::Arc::as_ptr(automaton) as usize as u32
        ),
        // SortedSetDocValuesRangeQuery.toString: brackets by inclusion, `*`
        // for an open end
        Query::DocValues { field: f, matcher: crate::search::DvMatcher::Range { lower, upper, include_lower, include_upper } } => {
            let bound = |b: &Option<Vec<u8>>| b.as_deref().map_or_else(|| "*".to_string(), bytes_ref_string);
            format!(
                "{}{}{} TO {}{}",
                prefix(f, field),
                if *include_lower { "[" } else { "{" },
                bound(lower),
                bound(upper),
                if *include_upper { "]" } else { "}" }
            )
        }
        // MultiTermQueryDocValuesWrapper.toString: its query's;
        // TermInSetQuery.toString names the field whatever the default
        Query::DocValues { field: f, matcher: crate::search::DvMatcher::TermSet(terms) } => {
            let terms: Vec<String> = terms.iter().map(|t| term_text(t)).collect();
            format!("{f}:({})", terms.join(" "))
        }
        Query::DocValues { field: f, matcher: crate::search::DvMatcher::Automaton { text: Some(t), .. } } => t.render(f, field),
        Query::DocValues { field: f, .. } | Query::BinaryDocValues { field: f, .. } => {
            format!("{}DocValuesQuery", prefix(f, field))
        }
        Query::DocScores(_) => "DocAndScoreQuery".to_string(),
        // ReanalyzingTextQuery.toString: the query it reads the values for
        Query::DocFreqs(d) => query_string(&d.query, field, text),
        Query::Predicate(p) => p.predicate.to_string(field),
        Query::Intervals { field: f, source } => format!("{}{source}", prefix(f, field)),
        // SpanQuery.toString (the field is always the default "" here)
        Query::Span { query } => query.to_string(),
        Query::ToParentBlockJoin { child, .. } => {
            format!("ToParentBlockJoinQuery ({})", query_string(child, "", text))
        }
        Query::ToChildBlockJoin { parent, .. } => {
            format!("ToChildBlockJoinQuery ({})", query_string(parent, "", text))
        }
        Query::FunctionScore { query, function } => {
            let texts: Vec<String> = function.0.queries().iter().map(|s| query_string(s, "", text)).collect();
            function.0.query_string_with(&query_string(query, field, text), &texts)
        }
        Query::MultiTerm { field: f, .. } => format!("{}MultiTermQuery", prefix(f, field)),
        Query::Custom(c) => c.0.query_string(field).unwrap_or_else(|| "Query".to_string()),
        Query::Rewrite(_) => "Query".to_string(),
    }
}
