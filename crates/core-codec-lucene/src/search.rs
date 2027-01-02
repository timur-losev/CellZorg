// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/similarities/BM25Similarity.java
//   lucene/core/src/java/org/apache/lucene/search/similarities/{BooleanSimilarity,
//     Similarity (computeNorm),PerFieldSimilarityWrapper}.java
//   lucene/core/src/java/org/apache/lucene/util/SmallFloat.java (byte4ToInt)
//   lucene/core/src/java/org/apache/lucene/search/{ConjunctionScorer,
//   DisjunctionSumScorer,ReqOptSumScorer,BooleanQuery,TermQuery,PointRangeQuery,
//   FieldExistsQuery,ConstantScoreQuery,PointInSetQuery,BoostQuery,
//   DisjunctionMaxQuery,DisjunctionMaxScorer,AutomatonQuery,MultiTermQuery,
//   MultiTermQueryConstantScoreBlendedWrapper,DocValuesRewriteMethod,SynonymQuery,
//   MultiPhraseQuery,ExactPhraseMatcher}.java
//   lucene/core/src/java/org/apache/lucene/search/{PhraseQuery,PhraseWeight,
//   PhraseScorer}.java (the sloppy matcher lives in sloppy_phrase.rs)
//   lucene/core/src/java/org/apache/lucene/search/{BooleanWeight,
//   BooleanScorerSupplier,WANDScorer,BooleanScorer}.java (minShouldMatch: the
//   SHOULD clauses without a scorer dropped per leaf, as many left as the
//   minimum required, the matching count and the sums)
//   lucene/core/src/java/org/apache/lucene/document/SortedSetDocValuesField.java
//     (newSlowExactQuery, newSlowSetQuery, newSlowRangeQuery)
//   lucene/core/src/java/org/apache/lucene/search/SortedSetDocValuesRangeQuery.java
//   lucene/core/src/java/org/apache/lucene/document/{SortedNumericDocValuesField,
//   SortedNumericDocValuesRangeQuery}.java (newSlowRangeQuery, newSlowExactQuery)
//   lucene/core/src/java/org/apache/lucene/search/IndexSortSortedNumericDocValuesRangeQuery.java
//     (createWeight: the fallback weight on a segment not sorted on the field)
//   lucene/join/src/java/org/apache/lucene/search/join/{ToParentBlockJoinQuery,ScoreMode}.java
//   lucene/join/src/java/org/apache/lucene/search/join/ToChildBlockJoinQuery.java
//   lucene/core/src/java/org/apache/lucene/search/{TwoPhaseIterator,ConjunctionDISI,
//     ReqExclScorer,ConstantScoreWeight,DefaultBulkScorer}.java (two-phase checks after
//     the approximations agree, on accepted documents only)
//   lucene/core/src/java/org/apache/lucene/search/{BooleanScorerSupplier (computeCost),
//     ScorerUtil (costWithMinShouldMatch),AbstractMultiTermQueryConstantScoreWrapper
//     (collectTerms, estimateCost),PointRangeQuery (scorerSupplier)}.java, and the
//     ScorerSupplier.cost of the queries scorer_costs serves
//   lucene/core/src/java/org/apache/lucene/util/QueryBuilder.java (newGraphSynonymQuery)
//   lucene/core/src/java/org/apache/lucene/search/IndexSearcher.java (search:
//     the leaves in order, each collected in docID order)
//   lucene/queries/src/java/org/apache/lucene/queries/intervals/{IntervalQuery,
//     IntervalScorer}.java (the iterators and the scoring live in intervals.rs)
//   lucene/core/src/java/org/apache/lucene/search/TermQuery.java (TermWeight over given
//     TermStates), lucene/core/src/java/org/apache/lucene/index/TermStates.java,
//   lucene/core/src/java/org/apache/lucene/search/{MultiTermQuery,FuzzyQuery}.java (the
//     rewrites live in multi_term.rs)
//   lucene/core/src/java/org/apache/lucene/search/Query.java (rewrite(IndexSearcher),
//     equals: the extension point of Query::Custom)
//   tests: lucene/core/src/test/org/apache/lucene/search/{TestBooleanMinShouldMatch,
//   TestBoolean2,TestBooleanRewrites}.java (randBoolQuery, testRandom)
//
// Search runtime over IndexReader leaves:
// - TermQuery scored with BM25 (k1 1.2, b 0.75) using corpus-wide stats
//   (docFreq / docCount / sumTotalTermFreq summed over the kept leaves;
//   deleted docs still count, exactly like Lucene);
// - LongRange, IntRange and PointRange (PointRangeQuery) and PointSet
//   (PointInSetQuery) as constant-score (1.0) queries;
// - FieldExists (norms, else doc values) and ConstantScore: score 1.0;
// - AutomatonQuery under a constant-score rewrite (the default blended one
//   and the others): the docs of every term the automaton accepts, score
//   1.0; DocValues: the docs whose SORTED / SORTED_SET values a matcher
//   accepts (DOC_VALUES_REWRITE, the slow doc values term queries, the
//   string script-field queries over doc values), score 1.0;
//   SortedNumericRange: the docs with a NUMERIC / SORTED_NUMERIC value in
//   a range (the slow doc values range and exact queries), score 1.0;
// - BoostQuery: the boost is pushed down into the leaves' weights (times
//   the boost the parent hands down): BM25's weight, a constant-score
//   query's score, a kNN result's score;
// - DisjunctionMaxQuery: the best clause score plus the tie breaker times
//   the others' sum (in f64);
// - SynonymQuery: the docs of any of its terms, scored as one pseudo-term
//   (the largest docFreq; a doc's freq is the sum of the terms' freqs);
// - MultiPhraseQuery: a phrase whose positions each take any of several
//   terms, the positions of a doc's terms at one query position merged
//   (duplicates kept, as UnionPostingsEnum keeps them);
// - PhraseQuery and MultiPhraseQuery with a slop: SloppyPhraseMatcher, the
//   freq being the float sum of the matches' 1 / (1 + matchLength);
// - BooleanQuery: conjunction of MUST (+ FILTER, unscored) clauses summed
//   in f64 then cast to f32; SHOULD disjunction summed in f64 then cast;
//   MUST+SHOULD combined with an f32 add (ReqOptSumScorer); MUST_NOT excludes.
//   With a minimumNumberShouldMatch, a leaf's SHOULD clauses without a
//   scorer drop out; as many left as the minimum become MUST clauses (their
//   scores join the MUST sum), fewer match nothing; else a doc needs that
//   many SHOULD matches, their f64 sum cast to f32 and f32-added to the
//   required part's (ConjunctionScorer of the two: the double sum of two
//   floats rounds to their float sum).
// - ToParentBlockJoinQuery: each child match joins the next parent of its
//   block, the parent scoring its children per the ScoreMode.
// - IntervalQuery: the docs with an interval of the source, scored by the
//   saturation function (pivot 1) of IntervalScorer's sloppy frequency.
// - MultiTermQuery (AutomatonQuery, FuzzyQuery) under any rewrite method:
//   rewritten against the reader into term queries (multi_term.rs); a
//   TermQuery built with TermStates whose statistics BlendedTermQuery
//   adjusted scores with that docFreq.
// Every entry point first rewrites the query against the reader
// (rewrite.rs, multi_term.rs), as IndexSearcher does before it builds a
// weight; a rewrite's TooManyClauses comes back as a typed error.
// Top-k by (score desc, global docID asc). Scores are bit-equal to Lucene.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::automaton::Automaton;

use crate::reader::{BoxErr, IndexReader};

pub use crate::multi_term::{MultiTermError, RewriteMethod, TermSelector, TooManyClauses};

// ---------------- SmallFloat decode ----------------

fn int4_to_long(i: i64) -> i64 {
    let bits = i & 0x07;
    let shift = (i >> 3) - 1;
    if shift == -1 {
        bits
    } else {
        (bits | 0x08) << shift
    }
}

const MAX_INT4: i64 = 231;
const NUM_FREE_VALUES: i64 = 255 - MAX_INT4;

/// SmallFloat.byte4ToInt.
pub fn byte4_to_int(b: u8) -> i64 {
    let i = b as i64;
    if i < NUM_FREE_VALUES {
        i
    } else {
        NUM_FREE_VALUES + int4_to_long(i - NUM_FREE_VALUES)
    }
}

// ---------------- similarities ----------------

/// BM25Similarity's defaults: k1 and b.
const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.75;

/// One field's similarity, as the searcher's PerFieldSimilarityWrapper
/// gives it for the field.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldSimilarity {
    /// BM25Similarity(k1, b, discountOverlaps); `boost` multiplies the
    /// query boost before its scorer sees it (1 for Lucene's own,
    /// 1 + k1 for Elasticsearch's LegacyBM25Similarity)
    Bm25 { k1: f32, b: f32, discount_overlaps: bool, boost: f32 },
    /// BooleanSimilarity: every match scores the query boost
    Boolean,
    /// a similarity built on SimilarityBase (DFR, IB, DFI, the language
    /// models), which discounts overlaps
    Base(crate::similarities::BaseSimilarity),
    /// Elasticsearch's ScriptedSimilarity (under
    /// NonNegativeScoresSimilarity)
    Scripted(std::sync::Arc<crate::scripted_similarity::ScriptedSimilarity>),
}

impl FieldSimilarity {
    /// BM25Similarity with its defaults, under this factor on the boost.
    pub const fn bm25(boost: f32) -> FieldSimilarity {
        FieldSimilarity::Bm25 { k1: BM25_K1, b: BM25_B, discount_overlaps: true, boost }
    }

    /// Similarity.computeNorm: the number of terms (unique terms for a
    /// field indexed with docs only; overlapping tokens, those with a
    /// position increment of zero, discounted unless the similarity
    /// keeps them), as SmallFloat.intToByte4 encodes it.
    /// BooleanSimilarity inherits the default, which discounts them.
    pub fn compute_norm(&self, index_options: crate::indexing_chain::IndexOptions, state: &crate::indexing_chain::InvertState) -> i64 {
        let discount_overlaps = match self {
            FieldSimilarity::Bm25 { discount_overlaps, .. } => *discount_overlaps,
            FieldSimilarity::Boolean | FieldSimilarity::Base(_) => true,
            FieldSimilarity::Scripted(scripted) => return scripted.compute_norm(state),
        };
        let num_terms = if index_options == crate::indexing_chain::IndexOptions::Docs {
            state.unique_term_count
        } else if discount_overlaps {
            state.length - state.num_overlap
        } else {
            state.length
        };
        crate::norms::length_norm(num_terms as i32)
    }
}

/// A searcher's per-field similarity (PerFieldSimilarityWrapper.get): the
/// similarity a field names, else the default.
#[derive(Clone, Debug, PartialEq)]
pub struct PerFieldSimilarity {
    pub default: FieldSimilarity,
    pub fields: HashMap<String, FieldSimilarity>,
}

impl PerFieldSimilarity {
    pub fn get(&self, field: &str) -> FieldSimilarity {
        self.fields.get(field).unwrap_or(&self.default).clone()
    }
}

/// The SimScorer of a term, phrase or pseudo-term: BM25Similarity's
/// BM25Scorer, BooleanSimilarity's BooleanWeight or SimilarityBase's
/// scorer.
pub struct SimScorer {
    weight: f32,
    cache: [f32; 256],
    /// the query boost, the idf (with how it was computed) and the
    /// average field length, which the explanation shows
    boost: f32,
    idf: crate::explain::Explanation,
    avgdl: f32,
    k1: f32,
    b: f32,
    /// a BooleanWeight: the boost, whatever the frequency and norm
    boolean: bool,
    /// SimilarityBase's scorer
    base: Option<crate::similarities::BaseScorer>,
    /// a scripted similarity's scorer, whose scripts may fail
    scripted: Option<crate::scripted_similarity::ScriptedScorer>,
}

impl SimScorer {
    /// BM25Similarity.idf: (float) log(1 + (docCount - docFreq + 0.5) / (docFreq + 0.5)).
    pub fn idf(doc_freq: u64, doc_count: u64) -> f32 {
        (1f64 + (doc_count as f64 - doc_freq as f64 + 0.5) / (doc_freq as f64 + 0.5)).ln() as f32
    }

    /// BM25Similarity.idfExplain of one term.
    pub fn idf_explain(doc_freq: u64, doc_count: u64) -> crate::explain::Explanation {
        use crate::explain::{ExplValue, Explanation};
        Explanation::float(
            Self::idf(doc_freq, doc_count),
            "idf, computed as log(1 + (N - n + 0.5) / (n + 0.5)) from:",
            vec![
                Explanation::matched(ExplValue::Long(doc_freq as i64), "n, number of documents containing term", vec![]),
                Explanation::matched(ExplValue::Long(doc_count as i64), "N, total number of documents with field", vec![]),
            ],
        )
    }

    /// BM25Similarity.idfExplain of several terms (a phrase): their float
    /// idfs summed in a double.
    pub fn idf_explain_sum(doc_freqs: &[u64], doc_count: u64) -> crate::explain::Explanation {
        let details: Vec<_> = doc_freqs.iter().map(|df| Self::idf_explain(*df, doc_count)).collect();
        let idf = details.iter().map(|e| e.value.float_value() as f64).sum::<f64>() as f32;
        crate::explain::Explanation::float(idf, "idf, sum of:", details)
    }

    /// Mirror of BM25Similarity.scorer with k1 1.2, b 0.75 and a query boost.
    pub fn new(boost: f32, doc_freq: u64, doc_count: u64, sum_total_term_freq: u64) -> Self {
        Self::with_idf_explanation(boost, Self::idf_explain(doc_freq, doc_count), doc_count, sum_total_term_freq)
    }

    /// Scorer with a precomputed idf (multi-term queries sum idfs first).
    pub fn with_idf(boost: f32, idf: f32, doc_count: u64, sum_total_term_freq: u64) -> Self {
        Self::with_idf_explanation(boost, crate::explain::Explanation::float(idf, "idf", vec![]), doc_count, sum_total_term_freq)
    }

    /// BM25Similarity.scorer with its defaults: the idf as idfExplain
    /// gives it.
    pub fn with_idf_explanation(
        boost: f32,
        idf: crate::explain::Explanation,
        doc_count: u64,
        sum_total_term_freq: u64,
    ) -> Self {
        Self::of(FieldSimilarity::bm25(1.0), boost, idf, doc_count, sum_total_term_freq)
    }

    /// The scorer of one term of a field with a BM25 or the boolean
    /// similarity.
    pub fn for_term(sim: FieldSimilarity, boost: f32, doc_freq: u64, doc_count: u64, sum_total_term_freq: u64) -> Self {
        Self::of(sim, boost, Self::idf_explain(doc_freq, doc_count), doc_count, sum_total_term_freq)
    }

    /// Similarity.scorer over the collection statistics and the term
    /// statistics of the terms with docFreq > 0 (their idfs, for BM25, a
    /// single term's as is and several summed; for SimilarityBase, a
    /// scorer of each; for a scripted similarity, the weight script run
    /// for each); none without such a term or without documents.
    pub fn for_stats(
        sim: FieldSimilarity,
        boost: f32,
        field: crate::statistics::FieldStats,
        terms: &[crate::statistics::TermStats],
    ) -> Result<Option<Self>, BoxErr> {
        let crate::statistics::FieldStats { doc_count, sum_doc_freq, sum_total_term_freq } = field;
        let present: Vec<crate::statistics::TermStats> = terms.iter().copied().filter(|t| t.doc_freq > 0).collect();
        if present.is_empty() || doc_count == 0 {
            return Ok(None);
        }
        if let FieldSimilarity::Scripted(similarity) = &sim {
            let field = crate::scripted_similarity::ScriptField {
                doc_count: doc_count as i64,
                sum_doc_freq: sum_doc_freq as i64,
                sum_total_term_freq: sum_total_term_freq as i64,
            };
            let scripted = crate::scripted_similarity::ScriptedScorer::new(similarity, boost, field, &present)?;
            let mut scorer = Self::of(FieldSimilarity::Boolean, boost, crate::explain::Explanation::float(0.0, "", vec![]), 0, 0);
            scorer.boolean = false;
            scorer.scripted = Some(scripted);
            return Ok(Some(scorer));
        }
        if let FieldSimilarity::Base(similarity) = sim {
            let stats = present
                .iter()
                .map(|t| crate::similarities::BasicStats::new(boost, doc_count, sum_total_term_freq, t.doc_freq, t.total_term_freq))
                .collect();
            return Ok(Some(SimScorer {
                weight: 0.0,
                cache: [0f32; 256],
                boost,
                idf: crate::explain::Explanation::float(0.0, "", vec![]),
                avgdl: 0.0,
                k1: 0.0,
                b: 0.0,
                boolean: false,
                base: Some(crate::similarities::BaseScorer { similarity, stats }),
                scripted: None,
            }));
        }
        let idf = match present.as_slice() {
            [one] => Self::idf_explain(one.doc_freq, doc_count),
            all => Self::idf_explain_sum(&all.iter().map(|t| t.doc_freq).collect::<Vec<_>>(), doc_count),
        };
        Ok(Some(Self::of(sim, boost, idf, doc_count, sum_total_term_freq)))
    }

    /// Similarity.scorer. BM25Similarity.scorer: BM25Scorer, weight =
    /// boost * idf (float multiply), its cache of the inverse length
    /// normalization of every norm; BooleanSimilarity.scorer: a
    /// BooleanWeight of the boost. A SimilarityBase needs the terms'
    /// statistics (for_stats): here it scores nothing.
    pub fn of(
        sim: FieldSimilarity,
        boost: f32,
        idf: crate::explain::Explanation,
        doc_count: u64,
        sum_total_term_freq: u64,
    ) -> Self {
        let (k1, b, factor) = match sim {
            FieldSimilarity::Bm25 { k1, b, boost, .. } => (k1, b, boost),
            FieldSimilarity::Boolean => {
                return SimScorer { weight: boost, cache: [0f32; 256], boost, idf, avgdl: 0.0, k1: 0.0, b: 0.0, boolean: true, base: None, scripted: None }
            }
            FieldSimilarity::Base(similarity) => {
                let base = Some(crate::similarities::BaseScorer { similarity, stats: Vec::new() });
                return SimScorer { weight: 0.0, cache: [0f32; 256], boost, idf, avgdl: 0.0, k1: 0.0, b: 0.0, boolean: false, base, scripted: None };
            }
            // a scripted similarity needs the terms' statistics (for_stats):
            // here it scores as nothing does
            FieldSimilarity::Scripted(_) => {
                return SimScorer { weight: 0.0, cache: [0f32; 256], boost, idf, avgdl: 0.0, k1: 0.0, b: 0.0, boolean: false, base: None, scripted: None };
            }
        };
        let boost = boost * factor;
        let avgdl = (sum_total_term_freq as f64 / doc_count as f64) as f32;
        let mut cache = [0f32; 256];
        for (i, c) in cache.iter_mut().enumerate() {
            let length = byte4_to_int(i as u8) as f32;
            *c = 1f32 / (k1 * ((1f32 - b) + b * length / avgdl));
        }
        SimScorer { weight: boost * idf.value.float_value(), cache, boost, idf, avgdl, k1, b, boolean: false, base: None, scripted: None }
    }

    /// SimScorer.explain, where a scripted similarity's scripts may fail.
    pub fn try_explain(&self, freq: crate::explain::Explanation, encoded_norm: i64) -> Result<crate::explain::Explanation, BoxErr> {
        match &self.scripted {
            Some(scripted) => scripted.explain(&freq, encoded_norm),
            None => Ok(self.explain(freq, encoded_norm)),
        }
    }

    /// SimScorer.score, where a scripted similarity's scripts may fail
    /// (or its score be negative).
    pub fn try_score(&self, freq: f32, encoded_norm: i64) -> Result<f32, BoxErr> {
        match &self.scripted {
            Some(scripted) => scripted.score(freq, encoded_norm),
            None => Ok(self.score(freq, encoded_norm)),
        }
    }

    /// MaxScoreCache's constructor, which every TermScorer and phrase
    /// matcher builds on a segment holding its terms: the score of the
    /// highest frequency with the norm 1 (globalMaxScore). It only fails
    /// for a scripted similarity, whose script runs.
    pub fn probe(&self) -> Result<(), BoxErr> {
        match &self.scripted {
            Some(scripted) => scripted.score(f32::MAX, 1).map(|_| ()),
            None => Ok(()),
        }
    }

    /// The scripted similarity's scorer, if this is one.
    pub fn scripted(&self) -> Option<&crate::scripted_similarity::ScriptedScorer> {
        self.scripted.as_ref()
    }

    /// SimScorer.explain. BM25Scorer.explain: boost (when not 1), idf and
    /// tf, the value the score. BooleanWeight.explain: the query boost.
    /// A scripted similarity's scorer is explained by try_explain.
    pub fn explain(&self, freq: crate::explain::Explanation, encoded_norm: i64) -> crate::explain::Explanation {
        use crate::explain::Explanation;
        assert!(self.scripted.is_none(), "a scripted similarity is explained by try_explain");
        if let Some(base) = &self.base {
            return base.explain(&freq, encoded_norm);
        }
        if self.boolean {
            let boost = Explanation::float(self.boost, "boost, query boost", vec![]);
            return Explanation::float(self.boost, "score(BooleanWeight), computed from:", vec![boost]);
        }
        let mut subs = Vec::with_capacity(3);
        if self.boost != 1.0 {
            subs.push(Explanation::float(self.boost, "boost", vec![]));
        }
        subs.push(self.idf.clone());
        let f = freq.value.float_value();
        let desc = format!("score(freq={}), computed as boost * idf * tf from:", freq.value.java_string());
        // explainTF
        let norm = (encoded_norm as u8) as usize;
        let doclen = byte4_to_int(norm as u8) as f32;
        let dl = if norm > 39 { "dl, length of field (approximate)" } else { "dl, length of field" };
        let norm_inverse = 1f32 / (self.k1 * ((1f32 - self.b) + self.b * doclen / self.avgdl));
        let tf = Explanation::float(
            1f32 - 1f32 / (1f32 + f * norm_inverse),
            "tf, computed as freq / (freq + k1 * (1 - b + b * dl / avgdl)) from:",
            vec![
                freq,
                Explanation::float(self.k1, "k1, term saturation parameter", vec![]),
                Explanation::float(self.b, "b, length normalization parameter", vec![]),
                Explanation::float(doclen, dl, vec![]),
                Explanation::float(self.avgdl, "avgdl, average length of field", vec![]),
            ],
        );
        subs.push(tf);
        Explanation::float(self.weight - self.weight / (1f32 + f * self.cache[norm]), desc, subs)
    }

    /// SimScorer.score. BM25Scorer.score: weight - weight / (1 + freq *
    /// normInverse); BooleanWeight.score: the boost. A scripted
    /// similarity's scorer is scored by try_score.
    pub fn score(&self, freq: f32, encoded_norm: i64) -> f32 {
        assert!(self.scripted.is_none(), "a scripted similarity is scored by try_score");
        if let Some(base) = &self.base {
            return base.score(freq, encoded_norm);
        }
        if self.boolean {
            return self.weight;
        }
        let norm_inverse = self.cache[(encoded_norm as u8) as usize];
        self.weight - self.weight / (1f32 + freq * norm_inverse)
    }
}

#[cfg(test)]
mod similarity_tests {
    // Method: original.
    use super::*;
    use crate::indexing_chain::{IndexOptions, InvertState};

    /// BooleanSimilarity scores the boost whatever the frequency and
    /// norm; LegacyBM25Similarity's boost carries 1 + k1 (values from a
    /// 9.6.0 node's explanations).
    #[test]
    fn boolean_and_custom_bm25() {
        let boolean = SimScorer::for_term(FieldSimilarity::Boolean, 3.0, 1, 2, 7);
        assert_eq!((boolean.score(1.0, 5), boolean.score(9.0, 120)), (3.0, 3.0));
        let e = boolean.explain(crate::explain::Explanation::float(2.0, "freq", vec![]), 5);
        assert_eq!((e.value.float_value(), e.description.as_str()), (3.0, "score(BooleanWeight), computed from:"));
        assert_eq!(e.details[0].description, "boost, query boost");
        // b:"quick fox fox" (3 terms) and b:"slow dog a b c" (5), k1 2, b 0.5
        let bm25 = FieldSimilarity::Bm25 { k1: 2.0, b: 0.5, discount_overlaps: true, boost: 3.0 };
        assert_eq!(SimScorer::for_term(bm25, 1.0, 1, 2, 8).score(2.0, 3), 1.1090355);
    }

    /// Similarity.computeNorm: overlapping tokens count unless discounted.
    #[test]
    fn norms() {
        let state = InvertState { length: 5, num_overlap: 2, unique_term_count: 4, ..Default::default() };
        let opts = IndexOptions::DocsAndFreqsAndPositions;
        assert_eq!(FieldSimilarity::bm25(1.0).compute_norm(opts, &state), 3);
        assert_eq!(FieldSimilarity::Boolean.compute_norm(opts, &state), 3);
        let keep = FieldSimilarity::Bm25 { k1: 1.2, b: 0.75, discount_overlaps: false, boost: 2.2 };
        assert_eq!(keep.compute_norm(opts, &state), 5);
        assert_eq!(keep.compute_norm(IndexOptions::Docs, &state), 4);
    }
}

/// Scoring configuration. `boost` is the factor applied to the query's
/// boost before BM25Similarity.scorer sees it: 1.0 for plain Lucene;
/// Elasticsearch's default LegacyBM25Similarity passes boost * (1 + k1) to
/// keep pre-Lucene-8 scores. A reader whose searcher has a per-field
/// similarity (IndexReader::similarity) scores with it instead; a boost
/// of 0 (weights built without scores) scores nothing either way.
#[derive(Clone, Copy, Debug)]
pub struct Similarity {
    pub boost: f32,
}

impl Similarity {
    pub const LUCENE_BM25: Similarity = Similarity { boost: 1.0 };

    /// The similarity the searcher of this reader scores a field with.
    pub fn field(self, reader: &IndexReader, field: &str) -> FieldSimilarity {
        match &reader.similarity {
            Some(s) if self.boost != 0.0 => s.get(field),
            _ => FieldSimilarity::bm25(self.boost),
        }
    }
}

// ---------------- queries ----------------

/// What an automaton query prints as (Query.toString(field)), in one of
/// the shapes AutomatonQuery's subclasses print in; the caller that built
/// the query names its class and text
#[derive(Clone, Debug, PartialEq)]
pub enum AutomatonText {
    /// The field and `:` unless it is the default field, then the text:
    /// WildcardQuery (the pattern), PrefixQuery (the prefix and `*`),
    /// RegexpQuery (`/regexp/`), TermRangeQuery (its bounds)
    Plain(Arc<str>),
    /// `Class{`, the field and `:` unless it is the default field, the
    /// text, `}`
    Wrapped { class: &'static str, text: Arc<str> },
    /// `Class{`, the default field (whatever the query's own), `:`, the
    /// text, `}`
    DefaultField { class: &'static str, text: Arc<str> },
}

impl AutomatonText {
    /// toString(default_field) of the query over `field`
    pub fn render(&self, field: &str, default_field: &str) -> String {
        let prefix = if field == default_field { String::new() } else { format!("{field}:") };
        match self {
            AutomatonText::Plain(t) => format!("{prefix}{t}"),
            AutomatonText::Wrapped { class, text } => format!("{class}{{{prefix}{text}}}"),
            AutomatonText::DefaultField { class, text } => format!("{class}{{{default_field}:{text}}}"),
        }
    }
}

/// The weight of a query that reads a document's frequency somewhere other
/// than the index (ReanalyzingTextQuery over a field indexing terms
/// without positions): the documents it matched, each with the frequency
/// found, scored as Similarity.scorer over the field's collection
/// statistics and its terms' statistics scores them, with the boost its
/// parents hand down (createWeight's boost) and the document's norm.
#[derive(Debug, Clone, PartialEq)]
pub struct DocFreqs {
    /// the query whose frequencies these are, which the weight's
    /// explanation names
    pub query: Query,
    pub field: String,
    pub sim: FieldSimilarity,
    pub field_stats: crate::statistics::FieldStats,
    pub term_stats: Vec<crate::statistics::TermStats>,
    /// by segment name: each matching document and its frequency, docs
    /// ascending
    pub by_segment: BTreeMap<String, Vec<(i32, f32)>>,
    /// by segment name: the cost of the approximation the documents were
    /// read under
    pub costs: BTreeMap<String, u64>,
}

impl DocFreqs {
    /// The scorer of this weight under `boost` (none: no term of the
    /// query is in the index, which matches nothing).
    pub fn scorer(&self, boost: f32) -> Result<Option<SimScorer>, BoxErr> {
        SimScorer::for_stats(self.sim.clone(), boost, self.field_stats, &self.term_stats)
    }

    /// Each matching document of the segment with its score under `boost`.
    fn scores(&self, seg: &mut crate::reader::SegmentHandle, boost: f32) -> Result<Matches, BoxErr> {
        let Some(docs) = self.by_segment.get(&seg.seg_name).filter(|d| !d.is_empty()) else {
            return Ok(Matches::new());
        };
        let Some(scorer) = self.scorer(boost)? else {
            return Ok(Matches::new());
        };
        let norms = seg.field_data(&self.field)?.map(|d| d.norms.clone()).unwrap_or_default();
        let mut out = Matches::new();
        for &(doc, freq) in docs {
            out.insert(doc, scorer.try_score(freq, norms.get(doc as usize).copied().unwrap_or(1))?);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    Term { field: String, term: Vec<u8> },
    /// PointRangeQuery over 1D longs, inclusive bounds; constant score 1.0
    LongRange { field: String, lo: i64, hi: i64 },
    /// PointRangeQuery over 1D ints (IntPoint), inclusive; constant score 1.0
    IntRange { field: String, lo: i32, hi: i32 },
    /// PointRangeQuery over 1D points of any width: packed lower and upper
    /// values (sortable bytes), inclusive; constant score 1.0
    PointRange { field: String, lower: Vec<u8>, upper: Vec<u8> },
    /// RangeFieldQuery over the ranges of a range field (one dimension:
    /// points of two dimensions): `range` is the query's packed [min,
    /// max]; the docs with a range in `relation` to it; constant score 1.0
    RangeField { field: String, range: Vec<u8>, relation: crate::range_field::RangeRelation },
    /// PointInSetQuery over 1D points: the docs with a point equal to one
    /// of the packed values; constant score 1.0
    PointSet { field: String, points: Vec<Vec<u8>> },
    /// PhraseQuery: term i at query position positions[i] (ascending;
    /// gaps where the analyzer removed tokens), exact for slop 0 (the
    /// rewrite turns one term into a TermQuery and shifts the positions to
    /// start at 0)
    Phrase { field: String, terms: Vec<Vec<u8>>, positions: Vec<i32>, slop: i32 },
    /// SynonymQuery with every term boosted 1 (sorted, duplicates kept).
    /// Build it with `Query::synonym`, which rewrites as SynonymQuery does.
    Synonym { field: String, terms: Vec<Vec<u8>> },
    /// MultiPhraseQuery: any of terms[i] at query position positions[i]
    /// (ascending), exact for slop 0. Build it with `Query::multi_phrase`,
    /// which rewrites as MultiPhraseQuery does.
    MultiPhrase { field: String, terms: Vec<Vec<Vec<u8>>>, positions: Vec<i32>, slop: i32 },
    /// CombinedFieldQuery (Lucene's sandbox): the terms (sorted, distinct)
    /// looked up in the fields (sorted by name, each weighted 1 or more),
    /// scored as if the fields were one (BM25F, `combined_field.rs`).
    /// Build it with `combined_field::CombinedFieldBuilder`.
    CombinedField { fields: Vec<(String, f32)>, terms: Vec<Vec<u8>> },
    /// MatchAllDocsQuery: every live doc, constant score 1.0
    MatchAll,
    /// MatchNoDocsQuery
    MatchNone,
    /// TermInSetQuery: union of exact terms, constant score 1.0
    TermSet { field: String, terms: Vec<Vec<u8>> },
    /// BooleanQuery; `minimum_should_match` is its
    /// minimumNumberShouldMatch (0: none)
    Bool { must: Vec<Query>, should: Vec<Query>, must_not: Vec<Query>, filter: Vec<Query>, minimum_should_match: i32 },
    /// FieldExistsQuery: the docs with norms, else doc values, for the field;
    /// constant score 1.0
    FieldExists { field: String },
    /// ConstantScoreQuery: the inner query's matches, each scoring 1.0
    ConstantScore(Box<Query>),
    /// AbstractKnnVectorQuery.DocAndScoreQuery: given documents with given
    /// scores, by segment name (local docIDs ascending); the scores are
    /// final (any boost applied)
    DocScores(std::sync::Arc<BTreeMap<String, Vec<(i32, f32)>>>),
    /// A query whose documents and frequencies were found outside the
    /// index, scored by the field's similarity with the boost handed down
    /// (see DocFreqs)
    DocFreqs(std::sync::Arc<DocFreqs>),
    /// A query the caller rewrites against the index before searching
    /// (Query.rewrite(IndexSearcher)), by its position in the caller's
    /// list; a search that meets one fails
    Rewrite(usize),
    /// ToParentBlockJoinQuery: the documents of the `parents` filter (its
    /// bit set: deleted documents included) that follow a match of `child`
    /// in their block, scored from those matches by `score_mode`
    ToParentBlockJoin { child: Box<Query>, parents: Box<Query>, score_mode: ScoreMode },
    /// ToChildBlockJoinQuery: the documents of the blocks whose parent (a
    /// document of the `parents` filter) matches `parent`, other than the
    /// parents, each scored with its parent's score
    ToChildBlockJoin { parent: Box<Query>, parents: Box<Query> },
    /// BoostQuery: the query's matches, its weight built with `boost` times
    /// the boost handed down. Build it with `Query::boosted`, which
    /// rewrites as BoostQuery.rewrite does.
    Boost { query: Box<Query>, boost: f32 },
    /// DisjunctionMaxQuery: the union of the disjuncts' matches, each doc
    /// scoring its best disjunct's score plus `tie_breaker` times the sum
    /// of the others'. Build it with `Query::dis_max` (the rewrite).
    DisMax { disjuncts: Vec<Query>, tie_breaker: f32 },
    /// CoveringQuery (Lucene's sandbox) over a minimum that is not a
    /// constant (`covering.rs`): the documents at least max(1, minimum)
    /// of the queries match, none without a minimum, scored by the sum of
    /// the matching queries' scores. A constant minimum is the caller's
    /// BooleanQuery (CoveringQuery.rewrite).
    Covering { queries: Vec<Query>, minimum: crate::covering::MinimumMatch },
    /// AutomatonQuery (PrefixQuery, WildcardQuery, RegexpQuery, ...) under
    /// a constant-score rewrite: the docs of every term of the field the
    /// automaton accepts (a binary automaton reads the term's bytes, else
    /// its code points); constant score 1.0. `text`: what the query
    /// class prints (Query.toString), where the builder knows it
    Automaton { field: String, automaton: Arc<Automaton>, binary: bool, text: Option<AutomatonText> },
    /// A query answered from the field's SORTED / SORTED_SET doc values:
    /// the docs holding a value the matcher accepts; constant score 1.0
    DocValues { field: String, matcher: DvMatcher },
    /// A query answered from the field's BINARY doc values, each
    /// document's blob read as its values by `split` (the layout is the
    /// caller's): the docs holding a value the matcher accepts; constant
    /// score 1.0
    BinaryDocValues { field: String, matcher: DvMatcher, split: BinarySplit },
    /// SortedNumericDocValuesField.newSlowRangeQuery (newSlowExactQuery
    /// for lo == hi): the docs holding a NUMERIC or SORTED_NUMERIC value
    /// within [lo, hi]; constant score 1.0. Its rewrites (a
    /// FieldExistsQuery for the whole long range, nothing when lo > hi,
    /// the skippers' global bounds) match the same docs.
    SortedNumericRange { field: String, lo: i64, hi: i64 },
    /// IndexSortSortedNumericDocValuesRangeQuery: the documents with a
    /// value within [lo, hi] (inclusive), the fallback query's (over the
    /// points and doc values, IntField and LongField.newExactQuery's, or
    /// a range query's over an index sorted on the field); constant
    /// score. JVM artifact: the binary search over the doc values of a
    /// segment sorted on the field, and the count from the points, find
    /// the same documents the fallback finds, so the fallback answers.
    IndexSortRange { field: String, lo: i64, hi: i64, fallback: Box<Query> },
    /// LongDistanceFeatureQuery (LongField.newDistanceFeatureQuery, built
    /// by `distance_feature::long_query`): on a segment with points for
    /// the field, the docs with a NUMERIC or SORTED_NUMERIC value, scored
    /// `boost * pivot / (pivot + |value - origin|)` from the value
    /// closest to the origin.
    LongDistanceFeature { field: String, origin: i64, pivot: i64 },
    /// LatLonPointDistanceFeatureQuery (LatLonPoint.newDistanceFeatureQuery,
    /// built by `distance_feature::lat_lon_query`): on a segment with
    /// points for the field, the docs with a LatLonDocValuesField value,
    /// scored `boost * pivot / (pivot + meters)` from the haversine
    /// distance of the value nearest the origin.
    LatLonDistanceFeature { field: String, lat: f64, lon: f64, pivot: f64 },
    /// IntervalQuery(field, source) with the default saturation score
    /// function (pivot 1): the docs with at least one interval, scored
    /// `boost * (1 - 1 / (1 + freq))` from IntervalScorer's sloppy freq
    Intervals { field: String, source: Arc<crate::intervals::IntervalsSource> },
    /// A SpanQuery (SpanWeight, SpanScorer): the documents with spans,
    /// scored by BM25 over the sloppy frequency of their spans, with the
    /// statistics of every term the query holds (each once) and the
    /// collection statistics and norms of its weight's field
    Span { query: Arc<crate::spans::SpanQuery> },
    /// MultiTermQuery (AutomatonQuery, FuzzyQuery) under a rewrite method:
    /// the terms `terms` selects in `field`, rewritten by `method`
    /// (MultiTermQuery.rewrite)
    /// into a BooleanQuery of term queries (the constant-score methods: a
    /// `Query::Automaton`, or a `Query::TermSet` of FuzzyQuery's single
    /// term at 0 edits). The search entry points rewrite it against their
    /// reader (IndexSearcher.rewrite: `searcher_rewrite`).
    MultiTerm { field: String, terms: TermSelector, method: RewriteMethod },
    /// TermQuery(term, TermStates) whose statistics BlendedTermQuery
    /// adjusted (TopTermsBlendedFreqScoringRewrite builds these): the
    /// term's docs, BM25 reading `doc_freq` in place of the term's own
    /// docFreq (`total_term_freq` is the adjusted totalTermFreq, which BM25
    /// does not read). Equal to the plain `Query::Term` in `rewrite::same`.
    TermWithStates { field: String, term: Vec<u8>, doc_freq: u64, total_term_freq: u64 },
    /// A query class defined outside Lucene (an Elasticsearch query) that
    /// IndexSearcher.rewrite rewrites against the reader into the queries
    /// above (`ReaderRewrite`). Like a `Query::MultiTerm`, the search entry
    /// points rewrite it before a weight is built.
    Custom(CustomQuery),
    /// A query decided one document at a time, with no index structure to
    /// read (a ConstantScoreWeight whose scorer is a TwoPhaseIterator over
    /// an approximation of every document): constant score, and the test
    /// only made for live documents, after the other required clauses of
    /// a conjunction agree (ConjunctionDISI runs two-phase checks last;
    /// a bulk scorer checks acceptDocs before matches) and, as a
    /// prohibited clause, only for the documents the required part
    /// matches (ReqExclScorer).
    Predicate(PredicateQuery),
    /// A query class defined outside Lucene that wraps a query and scores
    /// its matches anew (a Weight whose scorer is a FilterScorer over the
    /// wrapped query's, as Lucene's queries module builds
    /// FunctionScoreQuery): the wrapped query's matches, with the boost
    /// passed down to it, each scored by the function from its score and
    /// the documents matching the function's own queries (searched
    /// without scores). QueryVisitor visits the wrapped query only, as a
    /// MUST clause.
    FunctionScore { query: Box<Query>, function: ScoreFunctionRef },
    /// A LatLonPoint query for one rectangle or circle, over the field's
    /// points or its doc values (`lat_lon_query.rs`); constant score 1.0
    LatLon(crate::lat_lon_query::LatLonQuery),
}

/// Query.rewrite(IndexSearcher) and Query.equals of a query class defined
/// outside Lucene: Lucene's extension point for a query that is not a
/// query of its own until a reader is at hand.
pub trait ReaderRewrite: std::fmt::Debug + Send + Sync {
    /// One rewrite step against the reader (IndexSearcher.rewrite goes on
    /// rewriting what it returns).
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr>;

    /// Query.equals: the same class (`as_any` downcasts the other) and
    /// the same parameters.
    fn equals(&self, other: &dyn ReaderRewrite) -> bool;

    fn as_any(&self) -> &dyn std::any::Any;

    /// The rewrite step of an IndexSearcher whose terms `terms` gives (a
    /// highlighter's overlay of one document's terms over the reader's),
    /// for a query that reads only terms; None: it rewrites against the
    /// reader (`rewrite`).
    fn rewrite_over_terms(&self, _terms: &mut dyn crate::multi_term::TermSource) -> Option<Result<Query, BoxErr>> {
        None
    }

    /// The query built where there is no reader to ask: a query that
    /// waits for the reader only to learn which fields its segments hold
    /// builds as if they held none. None for a query that needs the
    /// reader itself.
    fn without_reader(&self) -> Option<Result<Query, BoxErr>> {
        None
    }

    /// Query.toString(field) before the rewrite, for a query that prints
    /// itself (None: the placeholder `Query`).
    fn query_string(&self, _field: &str) -> Option<String> {
        None
    }
}

/// The query of a `Query::Custom`.
#[derive(Debug, Clone)]
pub struct CustomQuery(pub Arc<dyn ReaderRewrite>);

/// The test of a `Query::Predicate`.
pub trait DocPredicate: std::fmt::Debug + Send + Sync {
    /// The test over one segment (Weight.scorerSupplier: one per leaf).
    fn leaf<'a>(&'a self, seg: &'a crate::reader::SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr>;

    /// Weight.explain of a matching document, scoring `boost`, from
    /// ConstantScoreWeight's description of it.
    fn explain_match(&self, boost: f32, description: String) -> crate::explain::Explanation;

    /// The query's class, as a profile names it.
    fn class_name(&self) -> &'static str;

    /// The field the query reads (QueryVisitor.acceptField), if one.
    fn field(&self) -> Option<&str>;

    /// Query.toString(field)
    fn to_string(&self, field: &str) -> String;

    /// Query.equals: the same class (`as_any` downcasts the other) and
    /// the same parameters.
    fn equals(&self, other: &dyn DocPredicate) -> bool;

    fn as_any(&self) -> &dyn std::any::Any;
}

/// TwoPhaseIterator.matches on one segment, documents in increasing order.
pub trait LeafPredicate {
    fn matches(&mut self, doc: i32) -> Result<bool, BoxErr>;
}

/// The query of a `Query::Predicate`: the test, and the live documents of
/// the reader's segments that have deletions (by segment name), as the
/// rewrite that built it saw them.
#[derive(Debug, Clone)]
pub struct PredicateQuery {
    pub predicate: Arc<dyn DocPredicate>,
    pub live: Arc<BTreeMap<String, Vec<bool>>>,
}

impl PartialEq for PredicateQuery {
    fn eq(&self, other: &Self) -> bool {
        self.predicate.equals(&*other.predicate)
    }
}

impl PredicateQuery {
    /// The live documents of a segment, in order, among `docs`.
    fn live_docs<'a>(&'a self, seg: &crate::reader::SegmentHandle, docs: impl Iterator<Item = i32> + 'a) -> impl Iterator<Item = i32> + 'a {
        let live = self.live.get(&seg.seg_name);
        docs.filter(move |d| live.is_none_or(|bits| bits[*d as usize]))
    }

    /// The live documents of the segment `docs` holds that pass the test.
    fn filter(&self, seg: &crate::reader::SegmentHandle, docs: impl Iterator<Item = i32>) -> Result<Vec<i32>, BoxErr> {
        let mut leaf = self.predicate.leaf(seg)?;
        let mut out = Vec::new();
        for doc in self.live_docs(seg, docs) {
            if leaf.matches(doc)? {
                out.push(doc);
            }
        }
        Ok(out)
    }
}

/// A predicate clause of a conjunction: its query and the score it adds
/// (a Boost over it scales its constant score; a ConstantScore over it
/// keeps it).
fn as_predicate(q: &Query, boost: f32) -> Option<(&PredicateQuery, f32)> {
    match q {
        Query::Predicate(p) => Some((p, boost)),
        Query::Boost { query, boost: b } => as_predicate(query, b * boost),
        Query::ConstantScore(inner) => as_predicate(inner, 1.0).map(|(p, _)| (p, boost)),
        _ => None,
    }
}

impl PartialEq for CustomQuery {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(&*other.0)
    }
}

/// The scoring of a `Query::FunctionScore`.
pub trait ScoreFunction: std::fmt::Debug + Send + Sync {
    /// The queries whose matching documents the function reads, in the
    /// order `score_leaf` is given them.
    fn queries(&self) -> Vec<Query>;

    /// The same function over its queries rewritten (Query.rewrite of a
    /// query holding others rewrites them too).
    fn with_queries(&self, queries: Vec<Query>) -> ScoreFunctionRef;

    /// Whether the query keeps its boost: the wrapped query is weighted
    /// with boost 1 and `score_leaf` is given the boost (a query class
    /// that scales its own scores, as ScriptScoreQuery does); otherwise
    /// the boost passes down to the wrapped query.
    fn keeps_boost(&self) -> bool {
        false
    }

    /// Whether the wrapped query is weighted with scores; without, a
    /// boolean query weights its clauses as filters (which an
    /// explanation shows).
    fn sub_query_scores(&self) -> bool {
        true
    }

    /// Whether the query weighted without scores is its wrapped query's
    /// weight (FunctionScoreQuery and ScriptScoreQuery without a minimum
    /// score): a cached filter then describes itself as that query.
    fn unscored_is_wrapped(&self) -> bool {
        false
    }

    /// Whether the query's weight is built over the wrapped query's (a
    /// FilterScorer's); false for a query class that only uses the
    /// wrapped query to find its candidates and weights nothing below it
    /// (a profile then shows it as a leaf).
    fn weights_wrapped(&self) -> bool {
        true
    }

    /// Whether the function reads the terms of the wrapped query with
    /// their statistics (QueryVisitor.termCollector over the query,
    /// TermStates.build of each term when the weight is created): they
    /// are then given to `score_leaf_with_terms` and
    /// `explain_doc_with_terms`.
    fn needs_term_stats(&self) -> bool {
        false
    }

    /// `score_leaf` given the wrapped query's terms (empty unless the
    /// function needs them).
    fn score_leaf_with_terms(
        &self,
        seg: &mut crate::reader::SegmentHandle,
        matches: BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        boost: f32,
        _terms: &[crate::term_collector::QueryTerm],
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        self.score_leaf(seg, matches, query_docs, boost)
    }

    /// `explain_doc` given the wrapped query's terms (empty unless the
    /// function needs them).
    #[allow(clippy::too_many_arguments)]
    fn explain_doc_with_terms(
        &self,
        seg: &mut crate::reader::SegmentHandle,
        doc: i32,
        inner: crate::explain::Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
        _terms: &[crate::term_collector::QueryTerm],
    ) -> Result<crate::explain::Explanation, BoxErr> {
        self.explain_doc(seg, doc, inner, query_docs, query_texts, boost)
    }

    /// One leaf's scores: the wrapped query's matches with their scores
    /// (deleted documents included) and the documents of each of
    /// `queries`, giving each match its score; a match left out does not
    /// match (a minimum score). `boost`: the query's boost when it keeps
    /// it, else 1. An error fails the search.
    fn score_leaf(
        &self,
        seg: &mut crate::reader::SegmentHandle,
        matches: BTreeMap<i32, f32>,
        query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<BTreeMap<i32, f32>, BoxErr>;

    /// Weight.explain of a document the wrapped query matches: `inner`
    /// is the wrapped query's explanation of it, `query_docs` and `boost`
    /// as `score_leaf` is given them, `query_texts` the Query.toString of
    /// each of `queries`. An error fails the request.
    fn explain_doc(
        &self,
        seg: &mut crate::reader::SegmentHandle,
        doc: i32,
        inner: crate::explain::Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
    ) -> Result<crate::explain::Explanation, BoxErr>;

    /// Query.toString of the query, given the wrapped query's.
    fn query_string(&self, inner: &str) -> String;

    /// `query_string` given also the Query.toString() of each of
    /// `queries` (a function that prints the queries it reads).
    fn query_string_with(&self, inner: &str, _query_texts: &[String]) -> String {
        self.query_string(inner)
    }

    /// `explain_doc_with_terms` given the query's own Query.toString()
    /// (a weight that names its query in its explanation).
    #[allow(clippy::too_many_arguments)]
    fn explain_doc_named(
        &self,
        seg: &mut crate::reader::SegmentHandle,
        doc: i32,
        inner: crate::explain::Explanation,
        query_docs: Vec<Vec<i32>>,
        query_texts: Vec<String>,
        boost: f32,
        terms: &[crate::term_collector::QueryTerm],
        _own_text: &str,
    ) -> Result<crate::explain::Explanation, BoxErr> {
        self.explain_doc_with_terms(seg, doc, inner, query_docs, query_texts, boost, terms)
    }

    /// Query.equals: the same class (`as_any` downcasts the other) and
    /// the same parameters.
    fn equals(&self, other: &dyn ScoreFunction) -> bool;

    fn as_any(&self) -> &dyn std::any::Any;
}

/// The function of a `Query::FunctionScore`.
#[derive(Debug, Clone)]
pub struct ScoreFunctionRef(pub Arc<dyn ScoreFunction>);

impl PartialEq for ScoreFunctionRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(&*other.0)
    }
}

/// The function reading a document's blob as its values, given the
/// document's companion count when the split reads one.
pub type SplitFn = fn(&[u8], Option<i64>) -> Result<Vec<Option<Vec<u8>>>, String>;

/// How a `Query::BinaryDocValues` reads a document's blob as its values
/// (None for a value it does not hold, a null slot), and whether it needs
/// the document's count from the field's `.counts` companion (a framing
/// that stores a lone value raw and several encoded). Two splits are
/// equal when they are the same function.
#[derive(Clone, Copy)]
pub struct BinarySplit(pub SplitFn, pub bool);

impl PartialEq for BinarySplit {
    fn eq(&self, other: &Self) -> bool {
        self.0 as usize == other.0 as usize && self.1 == other.1
    }
}

/// The suffix of the numeric field counting a binary field's values
/// (MultiValuedBinaryDocValuesField.SeparateCount.COUNT_FIELD_SUFFIX).
pub const COUNTS_SUFFIX: &str = ".counts";

impl BinarySplit {
    /// The values of every document of a segment's binary doc values
    /// field (none for a document without a blob), or None when the
    /// segment has no such field.
    pub fn values_by_doc(
        &self,
        seg: &crate::reader::SegmentHandle,
        field: &str,
    ) -> Result<Option<Vec<Vec<Option<Vec<u8>>>>>, crate::reader::BoxErr> {
        let Some(blobs) = seg.binary_dv_by_doc(field)? else {
            return Ok(None);
        };
        let counts = match self.1 {
            true => seg.numeric_dv_by_doc(&format!("{field}{COUNTS_SUFFIX}"))?,
            false => None,
        };
        let mut out = Vec::with_capacity(blobs.len());
        for (doc, blob) in blobs.iter().enumerate() {
            out.push(match blob {
                None => Vec::new(),
                Some(blob) => {
                    let count = counts.as_ref().and_then(|c| c.get(doc)).and_then(|v| v.first().copied());
                    (self.0)(blob, count).map_err(|e| format!("the binary doc values of [{field}]: {e}"))?
                }
            });
        }
        Ok(Some(out))
    }
}

impl Eq for BinarySplit {}

impl std::fmt::Debug for BinarySplit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BinarySplit")
    }
}

/// Which doc values a `Query::DocValues` accepts.
#[derive(Debug, Clone, PartialEq)]
pub enum DvMatcher {
    /// SortedSetDocValuesField.newSlowSetQuery (newSlowExactQuery for one)
    Terms(Vec<Vec<u8>>),
    /// a TermInSetQuery under MultiTermQuery.DOC_VALUES_REWRITE, the
    /// MultiTermQueryDocValuesWrapper its rewrite wraps in a constant
    /// score query: its terms sorted and deduplicated (`DvMatcher::term_set`)
    TermSet(Vec<Vec<u8>>),
    /// an AutomatonQuery under MultiTermQuery.DOC_VALUES_REWRITE (with the
    /// text of the query it is, when known: the
    /// MultiTermQueryDocValuesWrapper its rewrite wraps in a constant
    /// score query prints it)
    Automaton { automaton: Arc<Automaton>, binary: bool, text: Option<AutomatonText> },
    /// a value String.equalsIgnoreCase to the text (read as a String: its
    /// UTF-8 decoded, malformed bytes replaced)
    EqualsIgnoreCase(String),
    /// a value starting with the text, ignoring case (regionMatches)
    StartsWithIgnoreCase(String),
    /// SortedSetDocValuesField.newSlowRangeQuery (newSlowExactQuery: both
    /// bounds the value): a value within the bounds in unsigned byte
    /// order, an open end unbounded (`DvMatcher::range` keeps a bound
    /// inclusive only when it has a value)
    Range { lower: Option<Vec<u8>>, upper: Option<Vec<u8>>, include_lower: bool, include_upper: bool },
}

impl DvMatcher {
    /// SortedSetDocValuesRangeQuery's constructor: a bound without a value
    /// is not inclusive
    pub fn range(lower: Option<Vec<u8>>, upper: Option<Vec<u8>>, include_lower: bool, include_upper: bool) -> Self {
        let include_lower = include_lower && lower.is_some();
        let include_upper = include_upper && upper.is_some();
        DvMatcher::Range { lower, upper, include_lower, include_upper }
    }

    /// SortedSetDocValuesField.newSlowExactQuery: the range of one value
    pub fn exact(value: Vec<u8>) -> Self {
        DvMatcher::range(Some(value.clone()), Some(value), true, true)
    }

    /// TermInSetQuery's terms: sorted (PrefixCodedTerms), each once
    pub fn term_set(mut terms: Vec<Vec<u8>>) -> Self {
        terms.sort();
        terms.dedup();
        DvMatcher::TermSet(terms)
    }

    pub fn accepts(&self, value: &[u8]) -> bool {
        match self {
            DvMatcher::Terms(terms) | DvMatcher::TermSet(terms) => terms.iter().any(|t| t == value),
            DvMatcher::Automaton { automaton, binary, .. } => automaton.accepts_term(value, *binary),
            DvMatcher::EqualsIgnoreCase(text) => {
                crate::java_char::equals_ignore_case(text, &String::from_utf8_lossy(value))
            }
            DvMatcher::StartsWithIgnoreCase(prefix) => {
                crate::java_char::starts_with(&String::from_utf8_lossy(value), prefix, true)
            }
            DvMatcher::Range { lower, upper, include_lower, include_upper } => {
                let above = match lower {
                    None => true,
                    Some(l) if *include_lower => l.as_slice() <= value,
                    Some(l) => l.as_slice() < value,
                };
                let below = match upper {
                    None => true,
                    Some(u) if *include_upper => value <= u.as_slice(),
                    Some(u) => value < u.as_slice(),
                };
                above && below
            }
        }
    }
}

impl Query {
    /// Whether IndexSearcher.rewrite turns this into a MatchAllDocsQuery:
    /// match_all itself, a BoostQuery of 1 around one that does (its
    /// rewrite drops a boost of 1), or a BooleanQuery of a single MUST or
    /// SHOULD clause that does (BooleanQuery.rewrite returns that clause:
    /// without a minimum, or a single SHOULD clause with a minimum of 1).
    pub fn rewrites_to_match_all(&self) -> bool {
        match self {
            Query::MatchAll => true,
            Query::Boost { query, boost } => *boost == 1.0 && query.rewrites_to_match_all(),
            Query::Bool { must, should, must_not, filter, minimum_should_match: msm }
                if must_not.is_empty() && filter.is_empty() =>
            {
                match (must.as_slice(), should.as_slice()) {
                    ([only], []) if *msm == 0 => only.rewrites_to_match_all(),
                    ([], [only]) if *msm == 0 || *msm == 1 => only.rewrites_to_match_all(),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// `BoostQuery(query, boost)` after BoostQuery.rewrite, the query being
    /// rewritten already: boost 1 is the query itself; a boosted query
    /// takes the product of both boosts (outer times inner); a
    /// MatchNoDocsQuery bubbles up; boost 0 scores through a
    /// ConstantScoreQuery (scores are not needed).
    pub fn boosted(query: Query, boost: f32) -> Query {
        if boost == 1.0 {
            return query;
        }
        match query {
            Query::Boost { query, boost: inner } => Query::Boost { query, boost: boost * inner },
            Query::MatchNone => Query::MatchNone,
            q if boost == 0.0 && !matches!(q, Query::ConstantScore(_)) => {
                Query::Boost { query: Box::new(Query::ConstantScore(Box::new(q))), boost: 0.0 }
            }
            q => Query::Boost { query: Box::new(q), boost },
        }
    }

    /// `DisjunctionMaxQuery(disjuncts, tie_breaker)` after
    /// DisjunctionMaxQuery.rewrite: none matches nothing; a single disjunct
    /// is itself; a tie breaker of 1 sums the scores (a disjunction of
    /// SHOULD clauses); disjuncts that match nothing drop out. The tie
    /// breaker must be within [0, 1] (the constructor's check).
    pub fn dis_max(disjuncts: Vec<Query>, tie_breaker: f32) -> Result<Query, String> {
        if tie_breaker < 0.0 || tie_breaker > 1.0 {
            return Err("tieBreakerMultiplier must be in [0, 1]".into());
        }
        let mut disjuncts = disjuncts;
        if disjuncts.len() <= 1 {
            return Ok(disjuncts.pop().unwrap_or(Query::MatchNone));
        }
        if tie_breaker == 1.0 {
            return Ok(Query::Bool { must: vec![], should: disjuncts, must_not: vec![], filter: vec![], minimum_should_match: 0 });
        }
        disjuncts.retain(|q| *q != Query::MatchNone);
        Ok(match disjuncts.len() {
            0 => Query::MatchNone,
            1 => disjuncts.pop().expect("one"),
            _ => Query::DisMax { disjuncts, tie_breaker },
        })
    }
}

/// org.apache.lucene.search.join.ScoreMode: how a parent scores its
/// matching children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreMode {
    None,
    Avg,
    Max,
    Total,
    Min,
}

/// ToParentBlockJoinQuery.Score: the first child's score (an f64), then
/// each further child's added, or kept as the minimum or maximum; Avg
/// divides the sum by the number of children; the result is cast to f32.
struct ParentScore {
    mode: ScoreMode,
    score: f64,
    freq: u32,
}

impl ParentScore {
    fn reset(mode: ScoreMode, child: f32) -> Self {
        ParentScore { mode, score: if mode == ScoreMode::None { 0.0 } else { child as f64 }, freq: 1 }
    }

    fn add(&mut self, child: f32) {
        let child = if self.mode == ScoreMode::None { 0.0 } else { child };
        self.freq += 1;
        match self.mode {
            ScoreMode::Total | ScoreMode::Avg => self.score += child as f64,
            ScoreMode::Min => self.score = self.score.min(child as f64),
            ScoreMode::Max => self.score = self.score.max(child as f64),
            ScoreMode::None => {}
        }
    }

    fn score(&self) -> f32 {
        let mut score = self.score;
        if self.mode == ScoreMode::Avg {
            score /= self.freq as f64;
        }
        score as f32
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub doc: i32,
    pub score: f32,
}

/// local docID -> score
pub(crate) type Matches = BTreeMap<i32, f32>;
/// Keyed by (field, term or phrase key, boost bits): the same term under
/// another boost has another weight.
#[derive(Default)]
pub(crate) struct ScorerMap {
    scorers: HashMap<(String, Vec<u8>, u32), Option<SimScorer>>,
    /// the terms of the wrapped query of each function that reads them
    /// (`ScoreFunction::needs_term_stats`), by the function's address:
    /// what the function's weight collects when it is created
    query_terms: HashMap<usize, Arc<Vec<crate::term_collector::QueryTerm>>>,
}

impl ScorerMap {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The terms collected for a function's wrapped query (none for a
    /// function that does not read them).
    pub(crate) fn query_terms(&self, function: &ScoreFunctionRef) -> Result<&[crate::term_collector::QueryTerm], BoxErr> {
        if !function.0.needs_term_stats() {
            return Ok(&[]);
        }
        match self.query_terms.get(&function_key(function)) {
            Some(terms) => Ok(terms),
            None => Err("the term statistics of a function's query were not collected with its weight".into()),
        }
    }
}

impl std::ops::Deref for ScorerMap {
    type Target = HashMap<(String, Vec<u8>, u32), Option<SimScorer>>;

    fn deref(&self) -> &Self::Target {
        &self.scorers
    }
}

impl std::ops::DerefMut for ScorerMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.scorers
    }
}

/// A function's identity in a weight: the address of its value (a query's
/// clone shares it).
fn function_key(function: &ScoreFunctionRef) -> usize {
    Arc::as_ptr(&function.0) as *const () as usize
}

/// Phrase scorers are keyed by (field, PHRASE_KEY_MARK + length-prefixed
/// terms), synonym and multi-phrase scorers by their own marks.
const PHRASE_KEY_MARK: u8 = 0xFF;
pub(crate) const SYNONYM_KEY_MARK: u8 = 0xFE;
const MULTI_PHRASE_KEY_MARK: u8 = 0xFD;
const TERM_STATES_KEY_MARK: u8 = 0xFC;
const COMBINED_FIELD_KEY_MARK: u8 = 0xFB;

/// A CombinedFieldQuery's weight: (no field, COMBINED_FIELD_KEY_MARK + its
/// fields and terms).
pub(crate) fn combined_field_key(fields: &[(String, f32)], terms: &[Vec<u8>], boost: f32) -> (String, Vec<u8>, u32) {
    let mut k = vec![COMBINED_FIELD_KEY_MARK];
    k.extend(crate::combined_field::scorer_key(fields, terms));
    (String::new(), k, boost.to_bits())
}

/// A term scored with given statistics: (field, TERM_STATES_KEY_MARK +
/// docFreq + the term, length-prefixed).
pub(crate) fn term_states_key(field: &str, term: &[u8], doc_freq: u64, boost: f32) -> (String, Vec<u8>, u32) {
    let df = doc_freq.to_le_bytes().to_vec();
    marked_key(TERM_STATES_KEY_MARK, field, [&df, &term.to_vec()].into_iter(), boost)
}

pub(crate) fn phrase_key(field: &str, terms: &[Vec<u8>], boost: f32) -> (String, Vec<u8>, u32) {
    marked_key(PHRASE_KEY_MARK, field, terms.iter(), boost)
}

pub(crate) fn marked_key<'a>(mark: u8, field: &str, terms: impl Iterator<Item = &'a Vec<u8>>, boost: f32) -> (String, Vec<u8>, u32) {
    let mut k = vec![mark];
    for t in terms {
        k.extend_from_slice(&(t.len() as u32).to_le_bytes());
        k.extend_from_slice(t);
    }
    (field.to_string(), k, boost.to_bits())
}

pub(crate) fn multi_phrase_key(field: &str, terms: &[Vec<Vec<u8>>], boost: f32) -> (String, Vec<u8>, u32) {
    // each position's term count, then its terms, length-prefixed
    let mut k = vec![MULTI_PHRASE_KEY_MARK];
    for slot in terms {
        k.extend_from_slice(&(slot.len() as u32).to_le_bytes());
        for t in slot {
            k.extend_from_slice(&(t.len() as u32).to_le_bytes());
            k.extend_from_slice(t);
        }
    }
    (field.to_string(), k, boost.to_bits())
}


impl Query {
    /// SynonymQuery.Builder.build (terms sorted) and SynonymQuery.rewrite:
    /// no term matches nothing, one term is a TermQuery.
    pub fn synonym(field: &str, mut terms: Vec<Vec<u8>>) -> Query {
        terms.sort();
        match terms.len() {
            0 => Query::MatchNone,
            1 => Query::Term { field: field.to_string(), term: terms.pop().expect("one") },
            _ => Query::Synonym { field: field.to_string(), terms },
        }
    }

    /// QueryBuilder.newGraphSynonymQuery: the queries of a graph's paths as
    /// SHOULD clauses, one alone as itself.
    pub fn graph_synonym(mut queries: Vec<Query>) -> Query {
        if queries.len() == 1 {
            return queries.pop().expect("one");
        }
        Query::Bool { must: Vec::new(), should: queries, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 }
    }

    /// MultiPhraseQuery (its Builder's slop) after MultiPhraseQuery.rewrite:
    /// no position matches nothing, one position is a disjunction of its
    /// terms (whatever the slop).
    pub fn multi_phrase(field: &str, terms: Vec<Vec<Vec<u8>>>, positions: Vec<i32>, slop: i32) -> Query {
        match terms.len() {
            0 => Query::MatchNone,
            1 => Query::Bool {
                must: Vec::new(),
                should: terms
                    .into_iter()
                    .next()
                    .expect("one")
                    .into_iter()
                    .map(|term| Query::Term { field: field.to_string(), term })
                    .collect(),
                must_not: Vec::new(),
                filter: Vec::new(),
                minimum_should_match: 0,
            },
            _ => Query::MultiPhrase { field: field.to_string(), terms, positions, slop },
        }
    }
}

/// The scorer-map key of a span query under a boost.
pub(crate) fn span_key(query: &crate::spans::SpanQuery, boost: f32) -> (String, Vec<u8>, u32) {
    (format!("\u{0}span:{query:?}"), Vec::new(), boost.to_bits())
}

/// SpanWeight.buildSimWeight: BM25 over the statistics of the terms
/// extractTermStates gives (each once; those with docFreq > 0, their
/// float idfs summed in f64) and the collection statistics of the weight's
/// field; none without such a term.
fn span_scorer(reader: &mut IndexReader, query: &crate::spans::SpanQuery, sim: Similarity, boost: f32) -> Result<Option<SimScorer>, BoxErr> {
    let mut terms = std::collections::BTreeSet::new();
    query.extract_terms(&mut terms)?;
    let mut dfs = Vec::with_capacity(terms.len());
    for (field, term) in &terms {
        let (stats, _) = field_term_stats(reader, field, std::slice::from_ref(term))?;
        dfs.push(stats[0]);
    }
    if !dfs.iter().any(|d| d.doc_freq > 0) {
        return Ok(None);
    }
    let Some(field) = query.weight_field() else {
        return Ok(None);
    };
    let (_, stats) = field_term_stats(reader, field, &[])?;
    if stats.doc_count == 0 {
        // IndexSearcher.collectionStatistics is null for a field without
        // documents
        return Err(Box::new(MultiTermError::NullPointer(
            "Cannot invoke \"org.apache.lucene.search.CollectionStatistics.docCount()\" because \"collectionStats\" is null"
                .to_string(),
        )));
    }
    SimScorer::for_stats(sim.field(reader, field), boost, stats, &dfs)
}

/// Corpus-wide (docFreq per term, docCount, sumTotalTermFreq) of a field,
/// as the searcher reports them: its collectionStatistics (zero without
/// documents), and the termStatistics of each term the reader holds
/// (TermStates.build summed over the leaves; zero for one it does not).
fn field_term_stats(
    reader: &mut IndexReader,
    field: &str,
    terms: &[Vec<u8>],
) -> Result<(Vec<crate::statistics::TermStats>, crate::statistics::FieldStats), BoxErr> {
    let mut local = vec![(0u64, 0u64); terms.len()];
    for leaf in reader.leaves.iter_mut() {
        if let Some(data) = leaf.seg.field_data(field)? {
            for (i, t) in terms.iter().enumerate() {
                if let Some(state) = data.terms.get(t) {
                    local[i].0 += state.doc_freq as u64;
                    local[i].1 += state.total_term_freq.max(0) as u64;
                }
            }
        }
    }
    let collection = crate::statistics::collection_statistics(reader, field)?;
    let mut dfs = Vec::with_capacity(terms.len());
    for (t, &(df, ttf)) in terms.iter().zip(&local) {
        dfs.push(match df {
            0 => crate::statistics::TermStats { doc_freq: 0, total_term_freq: 0 },
            _ => crate::statistics::term_statistics(reader, field, t, df, ttf),
        });
    }
    Ok((dfs, collection.map(|c| crate::statistics::FieldStats::of(&c)).unwrap_or_default()))
}

/// Corpus-wide BM25 scorers for every term in the query (IndexSearcher's
/// collectionStatistics + TermStates.build, summed over leaves), each
/// built with the boost its parents hand down (createWeight's boost).
pub(crate) fn build_scorers(
    reader: &mut IndexReader,
    q: &Query,
    sim: Similarity,
    boost: f32,
    out: &mut ScorerMap,
) -> Result<(), BoxErr> {
    match q {
        Query::Term { field, term } => {
            let key = (field.clone(), term.clone(), boost.to_bits());
            if out.contains_key(&key) {
                return Ok(());
            }
            let (stats, field_stats) = field_term_stats(reader, field, std::slice::from_ref(term))?;
            out.insert(key, SimScorer::for_stats(sim.field(reader, field), boost, field_stats, &stats)?);
        }
        Query::TermWithStates { field, term, doc_freq, total_term_freq } => {
            let key = term_states_key(field, term, *doc_freq, boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            // TermWeight: the field's collection statistics, the
            // searcher's term statistics for the given TermStates
            let (_, field_stats) = field_term_stats(reader, field, &[])?;
            let stats = match *doc_freq {
                0 => crate::statistics::TermStats { doc_freq: 0, total_term_freq: 0 },
                df => crate::statistics::term_statistics(reader, field, term, df, *total_term_freq),
            };
            out.insert(key, SimScorer::for_stats(sim.field(reader, field), boost, field_stats, &[stats])?);
        }
        Query::Phrase { field, terms, .. } => {
            let key = phrase_key(field, terms, boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            let (dfs, field_stats) = field_term_stats(reader, field, terms)?;
            out.insert(key, SimScorer::for_stats(sim.field(reader, field), boost, field_stats, &dfs)?);
        }
        Query::Synonym { field, terms } => {
            let key = marked_key(SYNONYM_KEY_MARK, field, terms.iter(), boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            // SynonymWeight: a pseudo-term with the largest docFreq and
            // the summed totalTermFreq
            let (stats, field_stats) = field_term_stats(reader, field, terms)?;
            let pseudo = crate::statistics::TermStats {
                doc_freq: stats.iter().map(|t| t.doc_freq).max().unwrap_or(0),
                total_term_freq: stats.iter().map(|t| t.total_term_freq).sum(),
            };
            out.insert(key, SimScorer::for_stats(sim.field(reader, field), boost, field_stats, &[pseudo])?);
        }
        Query::CombinedField { fields, terms } => {
            let key = combined_field_key(fields, terms, boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            // the searcher's similarity of the pseudo field the merged
            // collection statistics name
            let field_sim = sim.field(reader, "pseudo_field");
            let scorer = crate::combined_field::weight(reader, fields, terms, field_sim, boost)?;
            out.insert(key, scorer);
        }
        Query::MultiPhrase { field, terms, .. } => {
            let key = multi_phrase_key(field, terms, boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            // the statistics of every term at every position, in order
            let all: Vec<Vec<u8>> = terms.iter().flatten().cloned().collect();
            let (dfs, field_stats) = field_term_stats(reader, field, &all)?;
            out.insert(key, SimScorer::for_stats(sim.field(reader, field), boost, field_stats, &dfs)?);
        }
        Query::LongRange { .. }
        | Query::IntRange { .. }
        | Query::PointRange { .. }
        | Query::RangeField { .. }
        | Query::PointSet { .. }
        | Query::MatchAll
        | Query::MatchNone
        | Query::TermSet { .. }
        | Query::FieldExists { .. }
        | Query::DocScores(_)
        | Query::DocFreqs(_)
        | Query::Rewrite(_)
        | Query::Automaton { .. }
        | Query::DocValues { .. }
        | Query::BinaryDocValues { .. }
        | Query::SortedNumericRange { .. }
        | Query::LongDistanceFeature { .. }
        | Query::LatLonDistanceFeature { .. }
        | Query::LatLon(_)
        | Query::Predicate(_)
        | Query::Intervals { .. } => {}
        Query::Span { query } => {
            let key = span_key(query, boost);
            if out.contains_key(&key) {
                return Ok(());
            }
            out.insert(key, span_scorer(reader, query, sim, boost)?);
        }
        Query::MultiTerm { .. } | Query::Custom(_) => return Err(not_rewritten()),
        Query::ConstantScore(inner) => build_scorers(reader, inner, sim, 1.0, out)?,
        // its weight: the fallback's, created with the boost
        Query::IndexSortRange { fallback, .. } => build_scorers(reader, fallback, sim, boost, out)?,
        Query::Bool { must, should, must_not, filter, .. } => {
            for sub in must.iter().chain(should).chain(must_not).chain(filter) {
                build_scorers(reader, sub, sim, boost, out)?;
            }
        }
        Query::ToParentBlockJoin { child, parents, .. } => {
            build_scorers(reader, child, sim, boost, out)?;
            build_scorers(reader, parents, sim, boost, out)?;
        }
        Query::ToChildBlockJoin { parent, parents } => {
            build_scorers(reader, parent, sim, boost, out)?;
            build_scorers(reader, parents, sim, boost, out)?;
        }
        Query::Boost { query, boost: b } => build_scorers(reader, query, sim, b * boost, out)?,
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            for sub in disjuncts {
                build_scorers(reader, sub, sim, boost, out)?;
            }
        }
        // the wrapped query's weight takes the boost; the function's
        // queries are weighted without scores
        Query::FunctionScore { query, function } => {
            let boost = if function.0.keeps_boost() { 1.0 } else { boost };
            build_scorers(reader, query, sim, boost, out)?;
            for sub in function.0.queries() {
                build_scorers(reader, &sub, sim, 1.0, out)?;
            }
            // ScriptScoreQuery / FunctionScoreQuery.createWeight: the terms
            // of the query (the function score query's own, which visits
            // the wrapped one) for a script that reads _termStats
            let key = function_key(function);
            if function.0.needs_term_stats() && !out.query_terms.contains_key(&key) {
                let terms = crate::term_collector::query_terms(reader, query)?;
                out.query_terms.insert(key, terms);
            }
        }
    }
    Ok(())
}

fn sortable(v: i64) -> [u8; 8] {
    ((v ^ i64::MIN) as u64).to_be_bytes()
}

fn sortable_int(v: i32) -> [u8; 4] {
    ((v ^ i32::MIN) as u32).to_be_bytes()
}

/// A point query's packed values must have the width the field indexes.
fn check_point_width(seg: &crate::reader::SegmentHandle, field: &str, width: usize) -> Result<(), BoxErr> {
    match seg.field(field) {
        Some(info) if info.point_num_bytes as usize != width => Err(format!(
            "field {field} has {}-byte points; the query uses {width} bytes",
            info.point_num_bytes
        )
        .into()),
        _ => Ok(()),
    }
}

fn range_matches(
    seg: &crate::reader::SegmentHandle,
    field: &str,
    lo: &[u8],
    hi: &[u8],
    boost: f32,
) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    check_point_width(seg, field, lo.len())?;
    if let Some(points) = seg.points(field)? {
        for (value, doc) in points {
            if value.as_slice() >= lo && value.as_slice() <= hi {
                out.insert(doc, boost);
            }
        }
    }
    Ok(out)
}

/// A `Query::MultiTerm` or `Query::Custom` reached a weight: the entry
/// points rewrite it first.
fn not_rewritten() -> BoxErr {
    "a query was not rewritten against the reader before the search".into()
}

/// TermScorer over one segment: the term's docs, each scored from its
/// freq and norm (nothing without a scorer: the term is in no segment).
fn term_leaf(
    seg: &mut crate::reader::SegmentHandle,
    field: &str,
    term: &[u8],
    scorer: Option<&SimScorer>,
) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    let Some(scorer) = scorer else {
        return Ok(out);
    };
    let state = match seg.field_data(field)? {
        Some(data) => match data.terms.get(term) {
            Some(s) => s.clone(),
            None => return Ok(out),
        },
        None => return Ok(out),
    };
    scorer.probe()?;
    let plist = seg.postings(field, &state)?;
    let data = seg.field_data(field)?.expect("loaded above");
    for (doc, freq) in plist {
        out.insert(doc, scorer.try_score(freq as f32, data.norms[doc as usize])?);
    }
    Ok(out)
}

/// PhraseScorer over a SloppyPhraseMatcher: the docs holding every
/// position's term(s) (the approximation), in docID order, each with its
/// sloppy freq when it has a match within the slop.
fn sloppy_freqs(
    mut matcher: crate::sloppy_phrase::SloppyPhraseMatcher,
    per_position: &[BTreeMap<i32, Vec<i32>>],
) -> PhraseFreqs {
    let mut out = PhraseFreqs::new();
    'docs: for doc in per_position[0].keys() {
        let mut positions = Vec::with_capacity(per_position.len());
        for m in per_position {
            match m.get(doc) {
                Some(p) => positions.push(p.clone()),
                None => continue 'docs,
            }
        }
        out.insert(*doc, matcher.freq(positions));
    }
    out
}

/// ExactPhraseMatcher, the first position leading: the docs holding every
/// position's term(s), each with one match (sloppyWeight 1) per lead
/// position p where position j's term sits at p + positions[j] -
/// positions[0] (none: no match).
fn exact_freqs(per_position: &[BTreeMap<i32, Vec<i32>>], positions: &[i32]) -> PhraseFreqs {
    let mut out = PhraseFreqs::new();
    'docs: for (doc, lead_positions) in &per_position[0] {
        let mut others = Vec::with_capacity(per_position.len() - 1);
        for m in &per_position[1..] {
            match m.get(doc) {
                Some(p) => others.push(p),
                None => continue 'docs,
            }
        }
        let mut freq = 0u32;
        for &p in lead_positions {
            if others
                .iter()
                .enumerate()
                .all(|(j, ps)| ps.binary_search(&(p + positions[j + 1] - positions[0])).is_ok())
            {
                freq += 1;
            }
        }
        out.insert(*doc, (freq > 0).then_some(freq as f32));
    }
    out
}

/// The phrase frequency of each document a phrase matcher approximates
/// (it holds every position's terms): none when the phrase does not
/// match it.
pub(crate) type PhraseFreqs = BTreeMap<i32, Option<f32>>;

/// PhraseWeight.getPhraseMatcher of a PhraseQuery on one segment: none
/// when one of its terms is not in the segment.
pub(crate) fn phrase_freqs(
    seg: &mut crate::reader::SegmentHandle,
    field: &str,
    terms: &[Vec<u8>],
    positions: &[i32],
    slop: i32,
) -> Result<Option<PhraseFreqs>, BoxErr> {
    // every term must exist in this segment
    let mut states = Vec::with_capacity(terms.len());
    match seg.field_data(field)? {
        Some(data) => {
            for t in terms {
                match data.terms.get(t) {
                    Some(st) => states.push(st.clone()),
                    None => return Ok(None),
                }
            }
        }
        None => return Ok(None),
    }
    // per term: doc -> sorted positions
    let mut per_term: Vec<BTreeMap<i32, Vec<i32>>> = Vec::with_capacity(terms.len());
    for st in &states {
        let plist = seg.postings(field, st)?;
        let pos = seg.positions(field, st, &plist)?;
        per_term.push(plist.iter().map(|(d, _)| *d).zip(pos).collect());
    }
    if slop != 0 {
        // SloppyPhraseMatcher: a PhrasePositions per term
        let matcher = crate::sloppy_phrase::SloppyPhraseMatcher::new(
            terms.iter().zip(positions).map(|(t, p)| (*p, vec![t.clone()])).collect(),
            slop,
        );
        return Ok(Some(sloppy_freqs(matcher, &per_term)));
    }
    Ok(Some(exact_freqs(&per_term, positions)))
}

/// PhraseWeight.getPhraseMatcher of a MultiPhraseQuery on one segment:
/// none when none of a position's terms is in the segment.
pub(crate) fn multi_phrase_freqs(
    seg: &mut crate::reader::SegmentHandle,
    field: &str,
    terms: &[Vec<Vec<u8>>],
    positions: &[i32],
    slop: i32,
) -> Result<Option<PhraseFreqs>, BoxErr> {
    // per position: the states of its terms in this segment
    let mut slots = Vec::with_capacity(terms.len());
    match seg.field_data(field)? {
        Some(data) => {
            for slot in terms {
                let states: Vec<_> = slot.iter().filter_map(|t| data.terms.get(t).cloned()).collect();
                if states.is_empty() {
                    return Ok(None);
                }
                slots.push(states);
            }
        }
        None => return Ok(None),
    }
    // per position: doc -> its terms' positions merged and sorted
    // (UnionPostingsEnum: duplicates kept)
    let mut per_slot: Vec<BTreeMap<i32, Vec<i32>>> = Vec::with_capacity(slots.len());
    for states in &slots {
        let mut merged: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for st in states {
            let plist = seg.postings(field, st)?;
            let pos = seg.positions(field, st, &plist)?;
            for ((doc, _), p) in plist.iter().zip(pos) {
                merged.entry(*doc).or_default().extend(p);
            }
        }
        for p in merged.values_mut() {
            p.sort_unstable();
        }
        per_slot.push(merged);
    }
    if slop != 0 {
        // SloppyPhraseMatcher: a PhrasePositions per position, with all
        // its terms (those not in this segment too)
        let matcher = crate::sloppy_phrase::SloppyPhraseMatcher::new(
            terms.iter().zip(positions).map(|(slot, p)| (*p, slot.clone())).collect(),
            slop,
        );
        return Ok(Some(sloppy_freqs(matcher, &per_slot)));
    }
    // a duplicate term at the lead position counts again
    Ok(Some(exact_freqs(&per_slot, positions)))
}

/// The documents a phrase matches, scored from their phrase freqs.
fn score_phrase(
    seg: &mut crate::reader::SegmentHandle,
    field: &str,
    freqs: Option<PhraseFreqs>,
    scorer: &SimScorer,
) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    let Some(freqs) = freqs else {
        return Ok(out);
    };
    scorer.probe()?;
    let Some(data) = seg.field_data(field)? else {
        return Ok(out);
    };
    for (doc, freq) in freqs {
        if let Some(freq) = freq {
            out.insert(doc, scorer.try_score(freq, data.norms[doc as usize])?);
        }
    }
    Ok(out)
}

/// Whether the query's Weight supplies a scorer on this leaf
/// (Weight.scorerSupplier is not null), which BooleanWeight reads to drop
/// SHOULD clauses when a minimum of them must match. A term-based query
/// has one when its terms are in the leaf (a phrase: all of them, a
/// multi-phrase: one per position; SynonymWeight always supplies one, an
/// empty one without its terms); a boolean query by BooleanWeight's rules;
/// the other queries (constant-score ones, intervals, joins, ...) are
/// taken to have one when they match a document of the leaf, deleted ones
/// included (`matches`, when known, are the query's matches here).
pub(crate) fn has_scorer(
    seg: &mut crate::reader::SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
    matches: Option<&Matches>,
) -> Result<bool, BoxErr> {
    Ok(match q {
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => {
            seg.field_data(field)?.is_some_and(|d| d.terms.contains_key(term))
        }
        Query::Phrase { field, terms, .. } => {
            seg.field_data(field)?.is_some_and(|d| terms.iter().all(|t| d.terms.contains_key(t)))
        }
        Query::MultiPhrase { field, terms, .. } => seg
            .field_data(field)?
            .is_some_and(|d| terms.iter().all(|slot| slot.iter().any(|t| d.terms.contains_key(t)))),
        Query::Synonym { .. } | Query::MatchAll => true,
        // CombinedFieldWeight: a scorer when a (field, term) pair is here
        Query::CombinedField { fields, terms } => crate::combined_field::has_pairs(seg, fields, terms)?,
        Query::MatchNone => false,
        // SpanWeight.scorerSupplier: a scorer whenever getSpans gives spans
        Query::Span { query } => {
            let mut leaf = crate::intervals::SegmentLeaf::new(seg);
            crate::spans::has_spans(query, &mut leaf)?
        }
        Query::Boost { query, boost: b } => has_scorer(seg, query, scorers, b * boost, None)?,
        Query::ConstantScore(inner) => has_scorer(seg, inner, scorers, 1.0, None)?,
        // the fallback weight's scorer supplier
        Query::IndexSortRange { fallback, .. } => has_scorer(seg, fallback, scorers, boost, None)?,
        // a FilterScorer: the wrapped query's scorer
        Query::FunctionScore { query, function } => {
            let boost = if function.0.keeps_boost() { 1.0 } else { boost };
            has_scorer(seg, query, scorers, boost, None)?
        }
        // DisjunctionMaxWeight (and CoveringWeight): the disjuncts'
        // scorers, none without one
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => {
            let mut any = false;
            for sub in disjuncts {
                if has_scorer(seg, sub, scorers, boost, None)? {
                    any = true;
                    break;
                }
            }
            any
        }
        // BooleanWeight.scorerSupplier
        Query::Bool { must, should, filter, minimum_should_match, .. } => {
            for sub in must.iter().chain(filter) {
                if !has_scorer(seg, sub, scorers, boost, None)? {
                    return Ok(false);
                }
            }
            let mut optional = 0i64;
            for sub in should {
                if has_scorer(seg, sub, scorers, boost, None)? {
                    optional += 1;
                }
            }
            let mut msm = *minimum_should_match as i64;
            let mut required = (must.len() + filter.len()) as i64;
            if optional == msm {
                // any optional clauses are in fact required
                required += optional;
                optional = 0;
                msm = 0;
            }
            !(required == 0 && optional == 0) && optional >= msm
        }
        _ => match matches {
            Some(m) => !m.is_empty(),
            None => !eval_leaf(seg, q, scorers, boost)?.is_empty(),
        },
    })
}

/// The query's matches in one segment, scored with the boost its parents
/// hand down (a constant-score query scores the boost itself).
pub(crate) fn eval_leaf(
    seg: &mut crate::reader::SegmentHandle,
    q: &Query,
    scorers: &ScorerMap,
    boost: f32,
) -> Result<Matches, BoxErr> {
    match q {
        Query::Term { field, term } => {
            let scorer = scorers.get(&(field.clone(), term.clone(), boost.to_bits())).and_then(Option::as_ref);
            term_leaf(seg, field, term, scorer)
        }
        Query::TermWithStates { field, term, doc_freq, .. } => {
            let scorer = scorers.get(&term_states_key(field, term, *doc_freq, boost)).and_then(Option::as_ref);
            term_leaf(seg, field, term, scorer)
        }
        Query::MultiTerm { .. } | Query::Custom(_) => Err(not_rewritten()),
        Query::Phrase { field, terms, positions, slop } => {
            let Some(Some(scorer)) = scorers.get(&phrase_key(field, terms, boost)) else {
                return Ok(Matches::new());
            };
            let freqs = phrase_freqs(seg, field, terms, positions, *slop)?;
            score_phrase(seg, field, freqs, scorer)
        }
        Query::Synonym { field, terms } => {
            let mut out = Matches::new();
            let Some(Some(scorer)) = scorers.get(&marked_key(SYNONYM_KEY_MARK, field, terms.iter(), boost)) else {
                return Ok(out);
            };
            let states: Vec<_> = match seg.field_data(field)? {
                Some(data) => terms.iter().filter_map(|t| data.terms.get(t).cloned()).collect(),
                None => return Ok(out),
            };
            if !states.is_empty() {
                scorer.probe()?;
            }
            // SynonymScorer.freq: the sum of the terms' freqs on the doc
            let mut freqs: BTreeMap<i32, f32> = BTreeMap::new();
            for st in &states {
                for (doc, freq) in seg.postings(field, st)? {
                    *freqs.entry(doc).or_insert(0.0) += freq as f32;
                }
            }
            let data = seg.field_data(field)?.expect("loaded above");
            for (doc, freq) in freqs {
                out.insert(doc, scorer.try_score(freq, data.norms[doc as usize])?);
            }
            Ok(out)
        }
        Query::CombinedField { fields, terms } => match scorers.get(&combined_field_key(fields, terms, boost)) {
            Some(Some(scorer)) => crate::combined_field::leaf_matches(seg, fields, terms, scorer),
            _ => Ok(Matches::new()),
        },
        Query::MultiPhrase { field, terms, positions, slop } => {
            let Some(Some(scorer)) = scorers.get(&multi_phrase_key(field, terms, boost)) else {
                return Ok(Matches::new());
            };
            let freqs = multi_phrase_freqs(seg, field, terms, positions, *slop)?;
            score_phrase(seg, field, freqs, scorer)
        }
        Query::MatchAll => Ok((0..seg.max_doc).map(|d| (d, boost)).collect()),
        Query::FieldExists { field } => {
            Ok(seg.field_exists_docs(field)?.into_iter().flatten().map(|d| (d, boost)).collect())
        }
        // ConstantScoreWeight: the inner query's matches, scoring the boost
        Query::ConstantScore(inner) => {
            Ok(eval_leaf(seg, inner, scorers, 1.0)?.into_keys().map(|d| (d, boost)).collect())
        }
        // the fallback weight's scorer (its constant score the boost)
        Query::IndexSortRange { fallback, .. } => eval_leaf(seg, fallback, scorers, boost),
        Query::MatchNone => Ok(Matches::new()),
        // a ConstantScoreWeight over a TwoPhaseIterator of every document
        Query::Predicate(p) => Ok(p.filter(seg, 0..seg.max_doc)?.into_iter().map(|d| (d, boost)).collect()),
        // KnnScoreDocQuery / DocAndScoreQuery: score times the boost
        Query::DocScores(by_segment) => Ok(by_segment
            .get(&seg.seg_name)
            .map(|docs| docs.iter().map(|&(d, s)| (d, s * boost)).collect())
            .unwrap_or_default()),
        Query::DocFreqs(d) => d.scores(seg, boost),
        Query::Boost { query, boost: b } => eval_leaf(seg, query, scorers, b * boost),
        Query::FunctionScore { query, function } => {
            let (inner, own) = if function.0.keeps_boost() { (1.0, boost) } else { (boost, 1.0) };
            let matches = eval_leaf(seg, query, scorers, inner)?;
            if matches.is_empty() {
                return Ok(matches);
            }
            let mut query_docs = Vec::new();
            for sub in function.0.queries() {
                query_docs.push(eval_leaf(seg, &sub, scorers, 1.0)?.into_keys().collect());
            }
            function.0.score_leaf_with_terms(seg, matches, query_docs, own, scorers.query_terms(function)?)
        }
        Query::DisMax { disjuncts, tie_breaker } => {
            // DisjunctionMaxScorer.score: the disjuncts on the doc in turn;
            // a score at least the best so far takes its place, the
            // previous best joining the others' sum
            let mut per_doc: BTreeMap<i32, (f32, f64)> = BTreeMap::new();
            for sub in disjuncts {
                for (d, s) in eval_leaf(seg, sub, scorers, boost)? {
                    let (max, others) = per_doc.entry(d).or_insert((0.0, 0.0));
                    if s >= *max {
                        *others += *max as f64;
                        *max = s;
                    } else {
                        *others += s as f64;
                    }
                }
            }
            Ok(per_doc
                .into_iter()
                .map(|(d, (max, others))| (d, (max as f64 + others * *tie_breaker as f64) as f32))
                .collect())
        }
        Query::Covering { queries, minimum } => {
            let mut per_query = Vec::with_capacity(queries.len());
            for sub in queries {
                per_query.push(eval_leaf(seg, sub, scorers, boost)?);
            }
            crate::covering::leaf_matches(seg, minimum, per_query)
        }
        Query::Rewrite(i) => Err(format!("query {i} was not rewritten before the search").into()),
        Query::ToParentBlockJoin { child, parents, score_mode } => {
            // BlockJoinScorer / BlockJoinBulkScorer: the children in docID
            // order, each joining parents.nextSetBit(child); children after
            // the last parent join none
            let parents: Vec<i32> = eval_leaf(seg, parents, scorers, boost)?.into_keys().collect();
            let mut out = Matches::new();
            if parents.is_empty() {
                return Ok(out);
            }
            let mut current: Option<(i32, ParentScore)> = None;
            for (doc, score) in eval_leaf(seg, child, scorers, boost)? {
                let next = parents.partition_point(|&p| p < doc);
                let Some(&parent) = parents.get(next) else { break };
                if parent == doc {
                    return Err(format!(
                        "Child query must not match same docs with parent filter. Combine them as must clauses (+) to find a problem doc. docId={doc}"
                    )
                    .into());
                }
                match &mut current {
                    Some((p, acc)) if *p == parent => acc.add(score),
                    _ => {
                        if let Some((p, acc)) = current.take() {
                            out.insert(p, acc.score());
                        }
                        current = Some((parent, ParentScore::reset(*score_mode, score)));
                    }
                }
            }
            if let Some((p, acc)) = current {
                out.insert(p, acc.score());
            }
            Ok(out)
        }
        Query::ToChildBlockJoin { parent, parents } => {
            // ToChildBlockJoinScorer: each matching parent's block, from
            // the document after the previous parent; a parent match that
            // is no parent fails
            let parents: Vec<i32> = eval_leaf(seg, parents, scorers, boost)?.into_keys().collect();
            let mut out = Matches::new();
            for (doc, score) in eval_leaf(seg, parent, scorers, boost)? {
                let at = parents.partition_point(|&p| p < doc);
                if parents.get(at) != Some(&doc) {
                    return Err(format!(
                        "Parent query must not match any docs besides parent filter. Combine them as must (+) and must-not (-) clauses to find a problem doc. docID={doc}"
                    )
                    .into());
                }
                let first = if at == 0 { 0 } else { parents[at - 1] + 1 };
                for child in first..doc {
                    out.insert(child, score);
                }
            }
            Ok(out)
        }
        Query::TermSet { field, terms } => {
            let mut out = Matches::new();
            let states: Vec<_> = match seg.field_data(field)? {
                Some(data) => terms.iter().filter_map(|t| data.terms.get(t).cloned()).collect(),
                None => return Ok(out),
            };
            for st in states {
                for (doc, _) in seg.postings(field, &st)? {
                    out.insert(doc, boost);
                }
            }
            Ok(out)
        }
        Query::Automaton { field, automaton, binary, .. } => {
            let mut out = Matches::new();
            let states: Vec<_> = match seg.field_data(field)? {
                Some(data) => data
                    .terms
                    .iter()
                    .filter(|(term, _)| automaton.accepts_term(term, *binary))
                    .map(|(_, state)| state.clone())
                    .collect(),
                None => return Ok(out),
            };
            for st in states {
                for (doc, _) in seg.postings(field, &st)? {
                    out.insert(doc, boost);
                }
            }
            Ok(out)
        }
        Query::DocValues { field, matcher } => {
            let mut out = Matches::new();
            let Some((ords, terms)) = seg.ordinal_dv_by_doc(field)? else {
                return Ok(out);
            };
            let accepted: Vec<bool> = terms.iter().map(|t| matcher.accepts(t)).collect();
            for (doc, doc_ords) in ords.iter().enumerate() {
                if doc_ords.iter().any(|o| accepted[*o as usize]) {
                    out.insert(doc as i32, boost);
                }
            }
            Ok(out)
        }
        Query::BinaryDocValues { field, matcher, split } => {
            let mut out = Matches::new();
            let Some(per_doc) = split.values_by_doc(seg, field)? else {
                return Ok(out);
            };
            for (doc, values) in per_doc.iter().enumerate() {
                if values.iter().flatten().any(|v| matcher.accepts(v)) {
                    out.insert(doc as i32, boost);
                }
            }
            Ok(out)
        }
        Query::SortedNumericRange { field, lo, hi } => {
            let mut out = Matches::new();
            if lo > hi {
                return Ok(out);
            }
            let Some(per_doc) = seg.numeric_dv_by_doc(field)? else {
                return Ok(out);
            };
            for (doc, values) in per_doc.iter().enumerate() {
                if values.iter().any(|v| v >= lo && v <= hi) {
                    out.insert(doc as i32, boost);
                }
            }
            Ok(out)
        }
        Query::LongDistanceFeature { .. } | Query::LatLonDistanceFeature { .. } => crate::distance_feature::score_leaf(seg, q, boost),
        Query::LatLon(crate::lat_lon_query::LatLonQuery::IndexOrDocValues { index, dv }) => {
            eval_leaf(seg, crate::lat_lon_query::LatLonQuery::evaluated(index, dv), scorers, boost)
        }
        Query::LatLon(l) => crate::lat_lon_query::matches(seg, l, boost),
        // IntervalWeight: an IntervalScorer over the source's iterator
        // (no corpus statistics); deleted docs are filtered by the callers
        Query::Intervals { field, source } => {
            let mut leaf = crate::intervals::SegmentLeaf::new(seg);
            crate::intervals::score_leaf(&mut leaf, field, source, boost)
        }
        Query::Span { query } => {
            let freqs = {
                let mut leaf = crate::intervals::SegmentLeaf::new(seg);
                crate::spans::sloppy_freqs(query, &mut leaf)?
            };
            let mut out = Matches::new();
            if freqs.is_empty() {
                return Ok(out);
            }
            let Some(Some(scorer)) = scorers.get(&span_key(query, boost)) else {
                // a weight without terms (SpanWeight.simScorer null): SpanScorer
                // has no scorer to score with
                return Err(Box::new(MultiTermError::NullPointer(
                    "Cannot invoke \"org.apache.lucene.search.similarities.Similarity$SimScorer.score(float, long)\" because \"this.scorer\" is null"
                        .to_string(),
                )));
            };
            // norms.advanceExact: 1 for a document without a norm
            let norms = match query.weight_field() {
                Some(f) => seg.field_data(f)?.map(|d| d.norms.clone()),
                None => None,
            };
            for (doc, freq) in freqs {
                let norm = norms.as_ref().and_then(|n| n.get(doc as usize).copied()).unwrap_or(1);
                out.insert(doc, scorer.try_score(freq, norm)?);
            }
            Ok(out)
        }
        Query::LongRange { field, lo, hi } => range_matches(seg, field, &sortable(*lo), &sortable(*hi), boost),
        Query::IntRange { field, lo, hi } => {
            range_matches(seg, field, &sortable_int(*lo), &sortable_int(*hi), boost)
        }
        Query::PointRange { field, lower, upper } => range_matches(seg, field, lower, upper, boost),
        Query::RangeField { field, range, relation } => {
            let mut out = Matches::new();
            check_point_width(seg, field, range.len() / 2)?;
            if let Some(points) = seg.points(field)? {
                for (value, doc) in points {
                    if crate::range_field::range_matches(*relation, range, &value) {
                        out.insert(doc, boost);
                    }
                }
            }
            Ok(out)
        }
        Query::PointSet { field, points } => {
            let mut out = Matches::new();
            let Some(first) = points.first() else {
                return Ok(out);
            };
            check_point_width(seg, field, first.len())?;
            let set: std::collections::HashSet<&[u8]> = points.iter().map(Vec::as_slice).collect();
            if let Some(values) = seg.points(field)? {
                for (value, doc) in values {
                    if set.contains(value.as_slice()) {
                        out.insert(doc, boost);
                    }
                }
            }
            Ok(out)
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            // BooleanWeight.scorerSupplier: with a minimum, the SHOULD
            // clauses without a scorer on this leaf drop out; when as many
            // are left as the minimum, they are required (scored MUST
            // clauses after the others); fewer match nothing
            let mut msm = *minimum_should_match;
            let mut optional = Vec::with_capacity(should.len());
            for sub in should {
                let m = eval_leaf(seg, sub, scorers, boost)?;
                if msm == 0 || has_scorer(seg, sub, scorers, boost, Some(&m))? {
                    optional.push(m);
                }
            }
            // two-phase clauses (predicates) are checked after the others
            // agree, MUST ones scoring their constant
            let mut required = Vec::with_capacity(must.len() + filter.len());
            let mut required_predicates: Vec<(&PredicateQuery, Option<f32>)> = Vec::new();
            for sub in must {
                match as_predicate(sub, boost) {
                    Some((p, score)) => required_predicates.push((p, Some(score))),
                    None => required.push((eval_leaf(seg, sub, scorers, boost)?, true)),
                }
            }
            if optional.len() as i64 == msm as i64 {
                required.extend(optional.drain(..).map(|m| (m, true)));
                msm = 0;
            }
            for sub in filter {
                match as_predicate(sub, boost) {
                    Some((p, _)) => required_predicates.push((p, None)),
                    None => required.push((eval_leaf(seg, sub, scorers, boost)?, false)),
                }
            }
            if (required.is_empty() && required_predicates.is_empty() && optional.is_empty())
                || (optional.len() as i64) < msm as i64
            {
                return Ok(Matches::new());
            }
            if msm < 0 {
                // BooleanScorerSupplier's check
                return Err(format!("minShouldMatch must be positive, but got: {msm}").into());
            }
            // required part: MUST (scored) and FILTER (unscored), summed in f64
            let mut req: Option<BTreeMap<i32, f64>> = None;
            for (m, scored) in required {
                req = Some(match req {
                    None => m.into_iter().map(|(d, s)| (d, if scored { s as f64 } else { 0.0 })).collect(),
                    Some(prev) => prev
                        .into_iter()
                        .filter_map(|(d, acc)| {
                            m.get(&d).map(|s| (d, acc + if scored { *s as f64 } else { 0.0 }))
                        })
                        .collect(),
                });
            }
            // optional part: SHOULD disjunction summed in f64, with the
            // number of clauses matching; with a minimum, a doc needs that
            // many (WANDScorer, BooleanScorer)
            let mut opt: BTreeMap<i32, (f64, i32)> = BTreeMap::new();
            for m in optional {
                for (d, s) in m {
                    let (sum, n) = opt.entry(d).or_insert((0.0, 0));
                    *sum += s as f64;
                    *n += 1;
                }
            }
            if msm > 0 {
                opt.retain(|_, (_, n)| *n >= msm);
            }
            if let Some(&(first, _)) = required_predicates.first() {
                // the approximation: the other required clauses' matches,
                // else every document (and, with a minimum, the optional
                // part's); then each check in turn on the live ones
                let mut candidates: Vec<i32> = match &req {
                    Some(r) => r.keys().copied().collect(),
                    None => (0..seg.max_doc).collect(),
                };
                if msm > 0 {
                    candidates.retain(|d| opt.contains_key(d));
                }
                let mut candidates: Vec<i32> = first.live_docs(seg, candidates.into_iter()).collect();
                let mut added: BTreeMap<i32, f64> = BTreeMap::new();
                {
                    let seg: &crate::reader::SegmentHandle = seg;
                    let mut leaves = Vec::with_capacity(required_predicates.len());
                    for (p, _) in &required_predicates {
                        leaves.push(p.predicate.leaf(seg)?);
                    }
                    let mut kept = Vec::with_capacity(candidates.len());
                    'docs: for d in candidates {
                        let mut sum = 0.0f64;
                        for (leaf, (_, score)) in leaves.iter_mut().zip(&required_predicates) {
                            if !leaf.matches(d)? {
                                continue 'docs;
                            }
                            sum += score.unwrap_or(0.0) as f64;
                        }
                        kept.push(d);
                        added.insert(d, sum);
                    }
                    candidates = kept;
                }
                req = Some(match req {
                    Some(prev) => candidates.iter().map(|d| (*d, prev[d] + added[d])).collect(),
                    None => candidates.iter().map(|d| (*d, added[d])).collect(),
                });
            }
            let mut result: Matches = match req {
                Some(req) => req
                    .into_iter()
                    .filter_map(|(d, acc)| {
                        let req_score = acc as f32;
                        match opt.get(&d) {
                            // ReqOptSumScorer, or with a minimum a
                            // ConjunctionScorer of both parts: a float add of
                            // the two partial scores
                            Some((o, _)) => Some((d, req_score + *o as f32)),
                            None if msm > 0 => None,
                            None => Some((d, req_score)),
                        }
                    })
                    .collect(),
                None => opt.into_iter().map(|(d, (s, _))| (d, s as f32)).collect(),
            };
            let mut prohibited_predicates = Vec::new();
            for sub in must_not {
                match as_predicate(sub, boost) {
                    Some((p, _)) => prohibited_predicates.push(p),
                    None => {
                        for d in eval_leaf(seg, sub, scorers, boost)?.keys() {
                            result.remove(d);
                        }
                    }
                }
            }
            // ReqExclScorer: an exclusion's check only once the rest matches
            for p in prohibited_predicates {
                for d in p.filter(seg, result.keys().copied().collect::<Vec<_>>().into_iter())? {
                    result.remove(&d);
                }
            }
            Ok(result)
        }
    }
}

/// IndexSearcher.rewrite against the reader: rewritten to its fixed point,
/// every multi-term query rewritten against the reader's leaves where
/// IndexSearcher meets it (MultiTermQuery.rewrite), with
/// IndexSearcher.getMaxClauseCount (`crate::intervals::max_clause_count`).
/// Fails with what the rewrites throw (`TooManyClauses`, `MultiTermError`).
pub fn searcher_rewrite(reader: &mut IndexReader, q: &Query) -> Result<Query, BoxErr> {
    searcher_rewrite_with(reader, q, crate::intervals::max_clause_count())
}

/// `searcher_rewrite` with a given maxClauseCount.
pub fn searcher_rewrite_with(reader: &mut IndexReader, q: &Query, max_clause_count: usize) -> Result<Query, BoxErr> {
    let mut cx = crate::multi_term::ReaderSearcher { reader, max_clause_count };
    crate::rewrite::rewrite_in(q, &mut cx)
}

/// Run a query over all leaves with Lucene's default BM25, returning top-k.
pub fn search(reader: &mut IndexReader, q: &Query, k: usize) -> Result<Vec<Hit>, BoxErr> {
    search_with(reader, q, k, Similarity::LUCENE_BM25)
}

/// Run a query over all leaves with an explicit similarity, returning top-k.
pub fn search_with(
    reader: &mut IndexReader,
    q: &Query,
    k: usize,
    sim: Similarity,
) -> Result<Vec<Hit>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, sim, 1.0, &mut scorers)?;
    let mut hits: Vec<Hit> = Vec::new();
    for leaf in reader.leaves.iter_mut() {
        let matches = eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?;
        for (doc, score) in matches {
            if leaf.live.as_ref().is_some_and(|bits| !bits[doc as usize]) {
                continue;
            }
            hits.push(Hit { doc: leaf.doc_base + doc, score });
        }
    }
    hits.sort_by(|a, b| {
        b.score.partial_cmp(&a.score).expect("finite scores").then(a.doc.cmp(&b.doc))
    });
    hits.truncate(k);
    Ok(hits)
}

/// Each leaf's matches with their scores, deleted documents included (a
/// Weight's scorer over each leaf, as MatchedQueriesPhase runs a named
/// query against the hits).
pub fn scores_by_leaf(reader: &mut IndexReader, q: &Query, sim: Similarity) -> Result<Vec<BTreeMap<i32, f32>>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, sim, 1.0, &mut scorers)?;
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        out.push(eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?);
    }
    Ok(out)
}

/// The local docIDs of one leaf that match a query already rewritten
/// against the reader, deleted documents included (a Weight's iterator
/// over the leaf).
pub(crate) fn leaf_docs_rewritten(reader: &mut IndexReader, leaf: usize, q: &Query) -> Result<Vec<i32>, BoxErr> {
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, Similarity::LUCENE_BM25, 1.0, &mut scorers)?;
    Ok(eval_leaf(&mut reader.leaves[leaf].seg, q, &scorers, 1.0)?.into_keys().collect())
}

/// Live matching local docIDs per leaf (aggregations run over these).
pub fn matching_docs(reader: &mut IndexReader, q: &Query) -> Result<Vec<Vec<i32>>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, Similarity::LUCENE_BM25, 1.0, &mut scorers)?;
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        let docs: Vec<i32> = eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?
            .into_keys()
            .filter(|d| leaf.live.as_ref().is_none_or(|bits| bits[*d as usize]))
            .collect();
        out.push(docs);
    }
    Ok(out)
}

/// The matching local docIDs per leaf, deleted documents included (what a
/// Weight's iterator yields; live docs are applied by the caller).
pub fn matching_docs_with_deleted(reader: &mut IndexReader, q: &Query) -> Result<Vec<Vec<i32>>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, Similarity::LUCENE_BM25, 1.0, &mut scorers)?;
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        out.push(eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?.into_keys().collect());
    }
    Ok(out)
}

/// PointRangeQuery's ScorerSupplier on one leaf: none without points or
/// for a range missing the leaf's [min, max]; every doc when all docs
/// have a point and the range covers [min, max]; else the BKD estimate.
fn point_range_cost(
    seg: &crate::reader::SegmentHandle,
    field: &str,
    lower: &[u8],
    upper: &[u8],
) -> Result<Result<Option<u64>, &'static str>, BoxErr> {
    let Some(meta) = seg.point_meta(field)? else { return Ok(Ok(None)) };
    if meta.doc_count == 0 {
        return Ok(Ok(None));
    }
    check_point_width(seg, field, lower.len())?;
    let bpd = meta.bytes_per_dim as usize;
    let dims = lower.len() / bpd;
    let mut all = meta.doc_count as usize == seg.max_doc as usize;
    for d in 0..dims {
        let r = d * bpd..(d + 1) * bpd;
        if lower[r.clone()] > meta.max_packed[r.clone()] || upper[r.clone()] < meta.min_packed[r.clone()] {
            return Ok(Ok(None));
        }
        all &= lower[r.clone()] <= meta.min_packed[r.clone()] && upper[r.clone()] >= meta.max_packed[r];
    }
    if all {
        return Ok(Ok(Some(seg.max_doc as u64)));
    }
    Ok(match crate::points::estimate_range_doc_count(&meta, lower, upper)? {
        Some(cost) => Ok(Some(cost)),
        None => Err("point range on a pre-8.6 BKD tree"),
    })
}

/// AbstractMultiTermQueryConstantScoreWrapper.BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD
const BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD: usize = 16;

/// What ScorerSupplier.cost estimates for one leaf of a query the search
/// rewrote: None when the leaf has no scorer (a required clause without
/// one, a term the leaf lacks); Err names a query whose estimate is not
/// modelled here.
fn leaf_cost(seg: &mut crate::reader::SegmentHandle, q: &Query) -> Result<Result<Option<u64>, &'static str>, BoxErr> {
    Ok(Ok(match q {
        // TermWeight: the term's docFreq in the leaf
        Query::Term { field, term } | Query::TermWithStates { field, term, .. } => match seg.field_data(field)? {
            Some(data) => data.terms.get(term).map(|s| s.doc_freq as u64),
            None => None,
        },
        // FieldExistsQuery: the docs-with-field iterator (norms, vectors or
        // doc values) of the field: the documents holding it
        Query::FieldExists { field } => match seg.field_exists_docs(field)? {
            Some(docs) if !docs.is_empty() => Some(docs.len() as u64),
            _ => None,
        },
        Query::MatchAll => (seg.max_doc > 0).then_some(seg.max_doc as u64),
        Query::MatchNone => None,
        // KnnScoreDocQuery: its documents of the leaf
        Query::DocScores(by_segment) => by_segment.get(&seg.seg_name).filter(|d| !d.is_empty()).map(|d| d.len() as u64),
        // the approximation's cost
        Query::DocFreqs(d) => d.by_segment.get(&seg.seg_name).filter(|d| !d.is_empty()).map(|_| d.costs.get(&seg.seg_name).copied().unwrap_or(0)),
        Query::ConstantScore(inner)
        | Query::Boost { query: inner, .. }
        | Query::FunctionScore { query: inner, .. }
        | Query::IndexSortRange { fallback: inner, .. } => match leaf_cost(seg, inner)? {
            Ok(c) => c,
            Err(e) => return Ok(Err(e)),
        },
        // ToChildBlockJoinScorer: the parent iterator's cost;
        // ToParentBlockJoinQuery: the child supplier's
        Query::ToChildBlockJoin { parent: inner, .. } | Query::ToParentBlockJoin { child: inner, .. } => {
            match leaf_cost(seg, inner)? {
                Ok(c) => c,
                Err(e) => return Ok(Err(e)),
            }
        }
        // BooleanWeight.scorerSupplier, then BooleanScorerSupplier.computeCost:
        // the least costly required clause; with a minimum of SHOULD
        // clauses (or none required) the n - msm + 1 least costly SHOULD
        // clauses summed (ScorerUtil.costWithMinShouldMatch)
        Query::Bool { must, should, filter, minimum_should_match, .. } => {
            let mut required = Vec::new();
            for c in must.iter().chain(filter) {
                match leaf_cost(seg, c)? {
                    Ok(Some(cost)) => required.push(cost),
                    Ok(None) => return Ok(Ok(None)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            let mut optional = Vec::new();
            for c in should {
                match leaf_cost(seg, c)? {
                    Ok(Some(cost)) => optional.push(cost),
                    Ok(None) => {}
                    Err(e) => return Ok(Err(e)),
                }
            }
            let msm = (*minimum_should_match).max(0) as usize;
            if optional.len() < msm || (required.is_empty() && optional.is_empty()) {
                return Ok(Ok(None));
            }
            let min_required = required.iter().copied().min();
            match min_required {
                Some(cost) if msm == 0 => Some(cost),
                _ => {
                    optional.sort_unstable();
                    let take = (optional.len() + 1).saturating_sub(msm).min(optional.len());
                    let should_cost: u64 = optional[..take].iter().sum();
                    Some(min_required.unwrap_or(u64::MAX).min(should_cost))
                }
            }
        }
        Query::Phrase { .. } => return Ok(Err("phrase")),
        Query::LongRange { field, lo, hi } => return point_range_cost(seg, field, &sortable(*lo), &sortable(*hi)),
        Query::IntRange { field, lo, hi } => {
            return point_range_cost(seg, field, &sortable_int(*lo), &sortable_int(*hi))
        }
        Query::PointRange { field, lower, upper } => return point_range_cost(seg, field, lower, upper),
        Query::PointSet { .. } => return Ok(Err("point set")),
        Query::RangeField { .. } => return Ok(Err("range field")),
        Query::Synonym { .. } => return Ok(Err("synonym")),
        Query::MultiPhrase { .. } => return Ok(Err("multi-phrase")),
        Query::CombinedField { .. } => return Ok(Err("combined field")),
        // TermInSetQuery under MultiTermQueryConstantScoreBlendedWrapper
        // (AbstractMultiTermQueryConstantScoreWrapper.scorerSupplier): the
        // query's terms the leaf holds, collected in order up to 16 (or the
        // max clause count): their docFreqs summed, or the one holding
        // every document of the field; past 16, estimateCost
        Query::TermSet { field, terms } => match seg.field_data(field)? {
            None => None,
            Some(data) => {
                let mut unique: Vec<&Vec<u8>> = terms.iter().collect();
                unique.sort();
                unique.dedup();
                let mut present = unique.iter().filter_map(|t| data.terms.get(*t)).map(|s| s.doc_freq as u64);
                let threshold = BOOLEAN_REWRITE_TERM_COUNT_THRESHOLD.min(crate::intervals::max_clause_count());
                let mut collected: Vec<u64> = Vec::new();
                let mut complete = false;
                for _ in 0..threshold {
                    match present.next() {
                        None => {
                            complete = true;
                            break;
                        }
                        Some(df) if df == data.doc_count => {
                            collected = vec![df];
                            complete = true;
                            break;
                        }
                        Some(df) => collected.push(df),
                    }
                }
                if !complete {
                    complete = present.next().is_none();
                }
                if complete {
                    (!collected.is_empty()).then(|| collected.iter().sum())
                } else {
                    // estimateCost with the query's term count
                    let extra = data.sum_doc_freq.saturating_sub(data.terms.len() as u64);
                    Some(unique.len() as u64 + extra)
                }
            }
        },
        // an AutomatonQuery's term count is unknown (MultiTermQuery
        // .getTermsCount: -1): AbstractMultiTermQueryConstantScoreWrapper
        // .scorerSupplier defers collecting its terms, null where the leaf
        // has no terms of the field, else estimateCost's sum of the
        // field's docFreqs
        Query::Automaton { field, .. } => seg.field_data(field)?.map(|d| d.sum_doc_freq),
        Query::MultiTerm { .. } => return Ok(Err("multi-term")),
        Query::DocValues { .. }
        | Query::BinaryDocValues { .. }
        | Query::SortedNumericRange { .. }
        | Query::LongDistanceFeature { .. }
        | Query::LatLonDistanceFeature { .. } => return Ok(Err("doc values")),
        Query::LatLon(_) => return Ok(Err("geo")),
        // ConstantScoreWeight over an approximation of every document
        Query::Predicate(_) => Some(seg.max_doc as u64),
        Query::DisMax { .. } => return Ok(Err("dis_max")),
        Query::Covering { .. } => return Ok(Err("covering")),
        Query::Intervals { .. } => return Ok(Err("intervals")),
        Query::Span { .. } => return Ok(Err("span")),
        Query::Rewrite(_) | Query::Custom(_) => return Err(not_rewritten()),
    }))
}

/// ScorerSupplier.cost of the query on each leaf (0 where it has no
/// scorer), after IndexSearcher.rewrite; Ok(Err(kind)): the query holds a
/// kind of query whose estimate is not modelled.
pub fn scorer_costs(reader: &mut IndexReader, q: &Query) -> Result<Result<Vec<u64>, &'static str>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        match leaf_cost(&mut leaf.seg, q)? {
            Ok(cost) => out.push(cost.unwrap_or(0)),
            Err(kind) => return Ok(Err(kind)),
        }
    }
    Ok(Ok(out))
}

/// Each leaf's live matches with their scores, in docID order: what a
/// collector is handed by IndexSearcher.search, leaf after leaf, when no
/// scorer skips documents (local docIDs).
pub fn live_matches_by_leaf(reader: &mut IndexReader, q: &Query, sim: Similarity) -> Result<Vec<Vec<(i32, f32)>>, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, sim, 1.0, &mut scorers)?;
    let mut out = Vec::with_capacity(reader.leaves.len());
    for leaf in reader.leaves.iter_mut() {
        let docs: Vec<(i32, f32)> = eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?
            .into_iter()
            .filter(|(d, _)| leaf.live.as_ref().is_none_or(|bits| bits[*d as usize]))
            .collect();
        out.push(docs);
    }
    Ok(out)
}

/// Number of live docs matching the query (like IndexSearcher.count).
pub fn count(reader: &mut IndexReader, q: &Query) -> Result<usize, BoxErr> {
    let q = &searcher_rewrite(reader, q)?;
    let mut scorers = ScorerMap::new();
    build_scorers(reader, q, Similarity::LUCENE_BM25, 1.0, &mut scorers)?;
    let mut n = 0usize;
    for leaf in reader.leaves.iter_mut() {
        for doc in eval_leaf(&mut leaf.seg, q, &scorers, 1.0)?.keys() {
            if leaf.live.as_ref().is_none_or(|bits| bits[*doc as usize]) {
                n += 1;
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::Query;

    #[test]
    fn match_all_rewrites() {
        let bool_of = |must: Vec<Query>, should: Vec<Query>, filter: Vec<Query>| Query::Bool { must, should, must_not: vec![], filter, minimum_should_match: 0 };
        assert!(Query::MatchAll.rewrites_to_match_all());
        assert!(Query::Boost { query: Box::new(Query::MatchAll), boost: 1.0 }.rewrites_to_match_all());
        assert!(!Query::Boost { query: Box::new(Query::MatchAll), boost: 2.0 }.rewrites_to_match_all());
        assert!(!Query::ConstantScore(Box::new(Query::MatchAll)).rewrites_to_match_all());
        assert!(bool_of(vec![Query::MatchAll], vec![], vec![]).rewrites_to_match_all());
        assert!(bool_of(vec![], vec![bool_of(vec![Query::MatchAll], vec![], vec![])], vec![]).rewrites_to_match_all());
        // a FILTER clause rewrites to a zero boost around a constant score
        assert!(!bool_of(vec![], vec![], vec![Query::MatchAll]).rewrites_to_match_all());
        assert!(!bool_of(vec![Query::MatchAll], vec![Query::MatchAll], vec![]).rewrites_to_match_all());
        assert!(!Query::MatchNone.rewrites_to_match_all());
    }

    #[test]
    fn index_sort_range_rewrites() {
        use crate::rewrite::rewrite;
        let wrap = |lo, hi, fallback| Query::IndexSortRange { field: "v".into(), lo, hi, fallback: Box::new(fallback) };
        let exact = Query::LongRange { field: "v".into(), lo: 3, hi: 3 };
        // its own rewrite while the fallback's is
        assert_eq!(rewrite(&wrap(3, 3, exact.clone())), wrap(3, 3, exact));
        assert_eq!(rewrite(&wrap(i64::MIN, i64::MAX, Query::MatchNone)), Query::FieldExists { field: "v".into() });
        // a fallback rewritten to match all documents
        let all = Query::Bool { must: vec![Query::MatchAll], should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert_eq!(rewrite(&wrap(0, 1, all)), Query::MatchAll);
        assert_eq!(
            crate::weight_explain::query_string(&wrap(3, 4, Query::MatchNone), "", &crate::weight_explain::PlainText),
            "v:[3 TO 4]"
        );
    }

    #[test]
    fn sorted_set_doc_values_matchers() {
        use super::{AutomatonText, DvMatcher};
        use crate::weight_explain::{query_string, PlainText};
        let dv = |matcher| Query::DocValues { field: "kd".into(), matcher };
        // an open end is never inclusive (SortedSetDocValuesRangeQuery)
        let gt = DvMatcher::range(Some(b"a".to_vec()), None, false, true);
        assert!(!gt.accepts(b"a") && gt.accepts(b"b"));
        assert_eq!(query_string(&dv(gt), "", &PlainText), "kd:{[61] TO *}");
        let lte = DvMatcher::range(None, Some(b"b".to_vec()), true, true);
        assert!(lte.accepts(b"") && lte.accepts(b"b") && !lte.accepts(b"ba"));
        assert_eq!(query_string(&dv(lte), "", &PlainText), "kd:{* TO [62]]");
        assert_eq!(query_string(&dv(DvMatcher::exact(b"a".to_vec())), "kd", &PlainText), "[[61] TO [61]]");
        // TermInSetQuery: sorted, each once, the field named whatever the
        // default
        let set = DvMatcher::term_set(vec![b"b".to_vec(), b"a".to_vec(), b"b".to_vec()]);
        assert_eq!(set, DvMatcher::TermSet(vec![b"a".to_vec(), b"b".to_vec()]));
        assert_eq!(query_string(&dv(set), "kd", &PlainText), "kd:(a b)");
        let auto = DvMatcher::Automaton {
            automaton: std::sync::Arc::new(crate::automaton::prefix_automaton(b"a")),
            binary: true,
            text: Some(AutomatonText::Plain("a*".into())),
        };
        assert_eq!(query_string(&Query::ConstantScore(Box::new(dv(auto))), "", &PlainText), "ConstantScore(kd:a*)");
        assert_eq!(crate::weight_tree::class_name(&dv(DvMatcher::term_set(vec![]))), Some("MultiTermQueryDocValuesWrapper"));
    }
}

/// TestBooleanMinShouldMatch, TestBooleanRewrites.testRandom: written
/// indexes searched with a minimum number of SHOULD clauses.
#[cfg(test)]
mod min_should_match_tests {
    use super::*;
    use crate::sloppy_phrase::tests::{index, keyword, pq, text, Rng, TestField, TestIndex};

    fn t(field: &str, term: &str) -> Query {
        Query::Term { field: field.into(), term: term.as_bytes().to_vec() }
    }

    fn d(term: &str) -> Query {
        t("data", term)
    }

    /// A BooleanQuery of (occur, clause): '+' MUST, '#' FILTER, '-'
    /// MUST_NOT, ' ' SHOULD.
    fn bq(clauses: Vec<(char, Query)>, msm: i32) -> Query {
        let (mut must, mut should, mut must_not, mut filter) = (vec![], vec![], vec![], vec![]);
        for (occur, q) in clauses {
            match occur {
                '+' => must.push(q),
                '#' => filter.push(q),
                '-' => must_not.push(q),
                _ => should.push(q),
            }
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match: msm }
    }

    const DATA: [Option<&str>; 8] = [
        Some("A 1 2 3 4 5 6"),
        Some("Z       4 5 6"),
        None,
        Some("B   2   4 5 6"),
        Some("Y     3   5 6"),
        None,
        Some("C     3     6"),
        Some("X       4 5 6"),
    ];

    /// TestBooleanMinShouldMatch's index: id and all StringFields, the data
    /// TextField (MockAnalyzer lower-cases); a new segment at each split.
    fn msm_index(name: &str, splits: &[usize]) -> TestIndex {
        let mut segments: Vec<Vec<Vec<TestField>>> = vec![Vec::new()];
        for (i, data) in DATA.iter().enumerate() {
            if splits.contains(&i) {
                segments.push(Vec::new());
            }
            let mut doc = vec![keyword("id", &i.to_string()), keyword("all", "all")];
            if let Some(data) = data {
                doc.push(text("data", &data.to_lowercase()));
            }
            segments.last_mut().expect("one").push(doc);
        }
        index(name, segments, 0)
    }

    #[test]
    fn nr_hits() {
        for (name, splits) in [("msm-hits-1", &[][..]), ("msm-hits-3", &[3, 6][..])] {
            let mut ix = msm_index(name, splits);
            let mut verify = |q: Query, expected: usize| assert_eq!(ix.docs(&q).len(), expected, "{q:?} ({name})");
            let all = || t("all", "all");
            // all optional
            verify(bq(vec![(' ', d("1")), (' ', d("2")), (' ', d("3")), (' ', d("4"))], 2), 2);
            // one required, some optional
            verify(bq(vec![('+', all()), (' ', d("5")), (' ', d("4")), (' ', d("3"))], 2), 5);
            // two required, some optional
            verify(bq(vec![('+', all()), ('+', d("6")), (' ', d("5")), (' ', d("4")), (' ', d("3"))], 2), 5);
            // one prohibited, some optional
            verify(bq(vec![(' ', d("1")), (' ', d("2")), ('-', d("3")), (' ', d("4"))], 2), 1);
            // two prohibited, some optional
            verify(bq(vec![(' ', d("1")), (' ', d("2")), ('-', d("3")), (' ', d("4")), ('-', d("C"))], 2), 1);
            // one required, one prohibited, some optional
            let opt = || vec![(' ', d("5")), (' ', d("4")), ('-', d("3")), (' ', d("2")), (' ', d("1"))];
            let with = |head: Vec<(char, Query)>, tail: Vec<(char, Query)>, msm| {
                bq(head.into_iter().chain(opt()).chain(tail).collect(), msm)
            };
            verify(with(vec![('+', d("6"))], vec![], 3), 1);
            // some required, one prohibited, some optional
            verify(with(vec![('+', all()), ('+', d("6"))], vec![], 3), 1);
            // one required, some prohibited, some optional
            verify(with(vec![('+', d("6"))], vec![('-', d("C"))], 3), 1);
            // some required, some prohibited, some optional
            verify(with(vec![('+', all()), ('+', d("6"))], vec![('-', d("C"))], 3), 1);
            // a minimum higher than the number of optional clauses
            verify(with(vec![('+', all()), ('+', d("6"))], vec![('-', d("C"))], 90), 0);
            // a minimum equal to the number of optional clauses
            verify(bq(vec![(' ', all()), (' ', d("2")), ('+', d("6")), ('+', d("3"))], 2), 1);
            // one optional clause, a minimum of one
            verify(bq(vec![('+', all()), (' ', d("3")), ('+', d("2"))], 1), 1);
            // no optional clause but a minimum
            verify(bq(vec![('+', all()), ('+', d("2"))], 1), 0);
            verify(bq(vec![('+', all())], 1), 0);
            // inner disjunctions are not flattened into a minimum
            verify(bq(vec![(' ', all()), (' ', d("1")), ('+', d("2"))], 2), 1);
            let inner = bq(vec![(' ', all()), (' ', d("1"))], 0);
            verify(bq(vec![(' ', inner), ('+', d("2"))], 2), 0);
        }
    }

    #[test]
    fn scores_sum_the_matching_clauses() {
        let mut ix = msm_index("msm-scores", &[]);
        let ix = &mut ix;
        let s = |ix: &mut TestIndex, q: &Query, doc| ix.score(q, doc).expect("a match");
        let sum = |scores: &[f32]| scores.iter().map(|s| *s as f64).sum::<f64>() as f32;
        // (1 2 3 4)~2: the matching SHOULD clauses summed in f64
        let q = bq(vec![(' ', d("1")), (' ', d("2")), (' ', d("3")), (' ', d("4"))], 2);
        let expected0 = sum(&[s(ix, &d("1"), 0), s(ix, &d("2"), 0), s(ix, &d("3"), 0), s(ix, &d("4"), 0)]);
        let expected3 = sum(&[s(ix, &d("2"), 3), s(ix, &d("4"), 3)]);
        assert_eq!(ix.hits(&q), [(0, expected0), (3, expected3)]);
        // +all (5 4 3)~2: a float add of the required and the optional part
        // (a ConjunctionScorer of both)
        let q = bq(vec![('+', t("all", "all")), (' ', d("5")), (' ', d("4")), (' ', d("3"))], 2);
        let all = s(ix, &t("all", "all"), 0);
        let mut expected = vec![
            (0, all + sum(&[s(ix, &d("5"), 0), s(ix, &d("4"), 0), s(ix, &d("3"), 0)])),
            (1, all + sum(&[s(ix, &d("5"), 1), s(ix, &d("4"), 1)])),
            (3, all + sum(&[s(ix, &d("5"), 3), s(ix, &d("4"), 3)])),
            (4, all + sum(&[s(ix, &d("5"), 4), s(ix, &d("3"), 4)])),
            (7, all + sum(&[s(ix, &d("5"), 7), s(ix, &d("4"), 7)])),
        ];
        expected.sort_by(|a, b| b.1.partial_cmp(&a.1).expect("finite").then(a.0.cmp(&b.0)));
        assert_eq!(ix.hits(&q), expected);
        // as many SHOULD clauses as the minimum are MUST clauses: one f64 sum
        let q = bq(vec![(' ', t("all", "all")), (' ', d("2")), ('+', d("6")), ('+', d("3"))], 2);
        let expected = sum(&[s(ix, &t("all", "all"), 0), s(ix, &d("2"), 0), s(ix, &d("6"), 0), s(ix, &d("3"), 0)]);
        assert_eq!(ix.hits(&q), [(0, expected)]);
    }

    #[test]
    fn missing_terms_drop_should_clauses_per_segment() {
        // in the 2nd and 3rd segments "1" has no scorer: (1 2 4)~2 has two
        // SHOULD clauses there, both required; the hits do not change
        let q = bq(vec![(' ', d("1")), (' ', d("2")), (' ', d("4"))], 2);
        let q2 = bq(vec![(' ', d("1")), (' ', d("2")), (' ', d("4")), ('+', t("all", "all"))], 2);
        let mut one = msm_index("msm-drop-1", &[]);
        let mut three = msm_index("msm-drop-3", &[3, 6]);
        assert_eq!(three.reader().leaves.len(), 3);
        for q in [&q, &q2] {
            assert_eq!(three.hits(q), one.hits(q));
        }
        assert_eq!(three.docs(&q), [0, 3]);
        // no scorer for "w" anywhere: (w 2)~2 matches nothing, (w 2)~1 is "2"
        assert_eq!(three.docs(&bq(vec![(' ', d("w")), (' ', d("2"))], 2)), Vec::<i32>::new());
        assert_eq!(three.hits(&bq(vec![(' ', d("w")), (' ', d("2"))], 1)), three.hits(&d("2")));
    }

    #[test]
    fn negative_minimum_is_an_error() {
        let mut ix = msm_index("msm-negative", &[]);
        let q = bq(vec![(' ', d("1")), (' ', d("2"))], -1);
        let err = super::search(ix.reader(), &q, 10).err().expect("an error");
        assert_eq!(err.to_string(), "minShouldMatch must be positive, but got: -1");
    }

    /// Math.ulp(float)
    fn ulp(x: f32) -> f32 {
        let a = x.abs();
        f32::from_bits(a.to_bits() + 1) - a
    }

    /// TestBooleanMinShouldMatch.assertSubsetOfSameScores: the constrained
    /// hits are a subset, with the same scores but an ulp per scoring
    /// clause.
    fn assert_subset_of_same_scores(q: &Query, top1: &[(i32, f32)], top2: &[(i32, f32)]) {
        assert!(top2.len() <= top1.len(), "not a subset: {top1:?} {top2:?} for {q:?}");
        let Query::Bool { must, should, .. } = q else { panic!("a boolean query") };
        let n = (must.len() + should.len()) as f32;
        for (doc, score) in top2 {
            let other = top1.iter().find(|(d, _)| d == doc).unwrap_or_else(|| panic!("doc {doc} not found for {q:?}"));
            assert!((score - other.1).abs() <= ulp(*score) * n, "doc {doc}: {score} vs {} for {q:?}", other.1);
        }
    }

    const VALS: [&str; 13] = ["1", "2", "3", "4", "5", "6", "A", "Z", "B", "Y", "Z", "X", "foo"];

    /// TestBoolean2.randBoolQuery (allowMust): terms, sloppy phrases, a
    /// term no document has (the wildcard w*), nested queries.
    fn rand_bool_query(rng: &mut Rng, level: i32) -> Query {
        let mut clauses = Vec::new();
        for _ in 0..rng.below(VALS.len()) + 1 {
            let q_type = if level > 0 { rng.below(10) } else { 0 };
            let q = if q_type < 3 {
                d(VALS[rng.below(VALS.len())])
            } else if q_type < 4 {
                let (t1, t2) = (VALS[rng.below(VALS.len())], VALS[rng.below(VALS.len())]);
                pq("data", &format!("{t1} {t2}"), 10)
            } else if q_type < 7 {
                d("w*")
            } else {
                rand_bool_query(rng, level - 1)
            };
            let r = rng.below(10);
            clauses.push((if r < 2 { '-' } else if r < 5 { '+' } else { ' ' }, q));
        }
        bq(clauses, 0)
    }

    /// Mostly SHOULD clauses over terms the documents have (the
    /// lower-cased values), so that a minimum constrains the hits.
    fn rand_should_query(rng: &mut Rng, level: i32) -> Query {
        const LOWER: [&str; 12] = ["1", "2", "3", "4", "5", "6", "a", "z", "b", "y", "c", "x"];
        let mut clauses = Vec::new();
        for _ in 0..rng.between(1, 6) {
            let q = match rng.below(10) {
                0 if level > 0 => rand_should_query(rng, level - 1),
                1 => pq("data", &format!("{} {}", LOWER[rng.below(12)], LOWER[rng.below(12)]), 10),
                _ => d(LOWER[rng.below(12)]),
            };
            let r = rng.below(10);
            clauses.push((if r < 1 { '-' } else if r < 2 { '+' } else { ' ' }, q));
        }
        bq(clauses, 0)
    }

    #[test]
    fn random_queries() {
        let mut ix = msm_index("msm-random", &[2, 5]);
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        let mut constrained = 0;
        for i in 0..600 {
            let level = rng.below(4) as i32;
            let q1 = if i % 2 == 0 { rand_bool_query(&mut rng, level) } else { rand_should_query(&mut rng, level) };
            // only the top level gets a minimum (and maybe a negation)
            let Query::Bool { must, should, mut must_not, filter, .. } = q1.clone() else { unreachable!() };
            let msm = rng.below(should.len() + 2) as i32;
            if rng.below(2) == 0 {
                must_not.push(d(VALS[rng.below(VALS.len())]));
            }
            let q2 = Query::Bool { must, should, must_not, filter, minimum_should_match: msm };
            let (top1, top2) = (ix.hits(&q1), ix.hits(&q2));
            assert_subset_of_same_scores(&q2, &top1, &top2);
            if msm > 1 && !top2.is_empty() && top2.len() < top1.len() {
                constrained += 1;
            }
        }
        // a minimum of two or more SHOULD clauses keeps some of the hits
        assert!(constrained > 20, "{constrained}");
    }

    #[test]
    fn rewrite_msm1_and_negate() {
        let mut ix = msm_index("msm-rewrite", &[]);
        let top1 = ix.hits(&bq(vec![(' ', d("1"))], 0));
        let q2 = bq(vec![(' ', d("1"))], 1);
        assert_subset_of_same_scores(&q2, &top1, &ix.hits(&q2));
        let q2 = bq(vec![(' ', d("1")), ('-', d("Z"))], 0);
        assert_subset_of_same_scores(&q2, &top1, &ix.hits(&q2));
    }

    // ---- TestBooleanRewrites.testRandom: rewriting changes no hit ----

    /// IndexSearcher.search without rewriting the query.
    fn unrewritten(reader: &mut IndexReader, q: &Query) -> BTreeMap<i32, f32> {
        let mut scorers = ScorerMap::new();
        build_scorers(reader, q, Similarity::LUCENE_BM25, 1.0, &mut scorers).unwrap();
        let mut out = BTreeMap::new();
        for leaf in reader.leaves.iter_mut() {
            for (doc, score) in eval_leaf(&mut leaf.seg, q, &scorers, 1.0).unwrap() {
                out.insert(leaf.doc_base + doc, score);
            }
        }
        out
    }

    fn random_wrapper(rng: &mut Rng, q: Query) -> Query {
        // (RandomApproximationQuery changes nothing here)
        match rng.below(3) {
            0 => Query::Boost { query: Box::new(q), boost: rng.below(5) as f32 },
            1 => Query::ConstantScore(Box::new(q)),
            _ => q,
        }
    }

    fn random_query(rng: &mut Rng) -> Query {
        if rng.below(5) == 0 {
            let q = random_query(rng);
            return random_wrapper(rng, q);
        }
        match rng.below(6) {
            0 => Query::MatchAll,
            1 => t("body", "a"),
            2 => t("body", "b"),
            3 => t("body", "c"),
            4 => t("body", "d"),
            _ => random_boolean_query(rng),
        }
    }

    fn random_boolean_query(rng: &mut Rng) -> Query {
        let mut clauses = Vec::new();
        let mut num_shoulds = 0;
        for _ in 0..rng.below(5) {
            // Occur.values(): MUST, FILTER, SHOULD, MUST_NOT
            let occur = ['+', '#', ' ', '-'][rng.below(4)];
            if occur == ' ' {
                num_shoulds += 1;
            }
            clauses.push((occur, random_query(rng)));
        }
        let msm = if rng.below(2) == 0 { 0 } else { rng.below(num_shoulds + 2) as i32 };
        let q = bq(clauses, msm);
        if rng.below(2) == 0 {
            random_wrapper(rng, q)
        } else {
            q
        }
    }

    #[test]
    fn rewrites_keep_hits_and_scores() {
        let mut rng = Rng(0x0123_4567_89AB_CDEF);
        let mut docs: Vec<Vec<TestField>> =
            ["a b c", "", "a b", "b c", "a", "c"].iter().map(|s| vec![text("body", s)]).collect();
        for _ in 0..10 {
            let n = rng.below(20);
            let body: Vec<String> = (0..n).map(|_| ((b'a' + rng.below(4) as u8) as char).to_string()).collect();
            docs.push(vec![text("body", &body.join(" "))]);
        }
        let more = docs.split_off(8);
        let mut ix = index("msm-rewrites-random", vec![docs, more], 0);
        let mut matching = 0;
        for _ in 0..1000 {
            let q = random_boolean_query(&mut rng);
            let rewritten: BTreeMap<i32, f32> = ix.hits(&q).into_iter().collect();
            let plain = unrewritten(ix.reader(), &q);
            assert_eq!(rewritten.keys().collect::<Vec<_>>(), plain.keys().collect::<Vec<_>>(), "{q:?}");
            for (doc, expected) in &rewritten {
                let actual = plain[doc];
                assert!((expected - actual).abs() <= expected / 100.0, "doc {doc}: {expected} vs {actual} for {q:?}");
            }
            if !rewritten.is_empty() {
                matching += 1;
            }
        }
        assert!(matching > 300, "{matching}");
    }
}

/// Query::Predicate: a two-phase check, made only for the live documents
/// the rest of a conjunction (or the required part, for a prohibited
/// clause) lets through.
#[cfg(test)]
mod predicate_tests {
    use super::*;
    use crate::sloppy_phrase::tests::{index, keyword};
    use std::sync::Mutex;

    /// Even documents match; every document checked is recorded.
    #[derive(Debug)]
    struct Even(Arc<Mutex<Vec<i32>>>);

    struct EvenLeaf<'a>(&'a Even);

    impl LeafPredicate for EvenLeaf<'_> {
        fn matches(&mut self, doc: i32) -> Result<bool, BoxErr> {
            self.0 .0.lock().unwrap().push(doc);
            Ok(doc % 2 == 0)
        }
    }

    impl DocPredicate for Even {
        fn leaf<'a>(&'a self, _seg: &'a crate::reader::SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr> {
            Ok(Box::new(EvenLeaf(self)))
        }
        fn explain_match(&self, boost: f32, description: String) -> crate::explain::Explanation {
            crate::explain::Explanation::float(boost, description, vec![])
        }
        fn class_name(&self) -> &'static str {
            "EvenQuery"
        }
        fn field(&self) -> Option<&str> {
            None
        }
        fn to_string(&self, _field: &str) -> String {
            "even".into()
        }
        fn equals(&self, other: &dyn DocPredicate) -> bool {
            other.as_any().is::<Even>()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn predicates_check_only_what_the_other_clauses_let_through() {
        let docs = ["a", "b", "c", "d", "e"].iter().map(|v| vec![keyword("k", v)]).collect();
        let mut ix = index("predicate-two-phase", vec![docs], 0);
        let seg_name = ix.reader().leaves[0].seg.seg_name.clone();
        let checked = Arc::new(Mutex::new(Vec::new()));
        let pred = |live: BTreeMap<String, Vec<bool>>| {
            Query::Predicate(PredicateQuery { predicate: Arc::new(Even(checked.clone())), live: Arc::new(live) })
        };
        let set = |terms: &[&str]| Query::TermSet { field: "k".into(), terms: terms.iter().map(|t| t.as_bytes().to_vec()).collect() };
        let bool_of = |must: Vec<Query>, must_not: Vec<Query>, filter: Vec<Query>| Query::Bool {
            must,
            should: vec![],
            must_not,
            filter,
            minimum_should_match: 0,
        };
        let mut run = |q: &Query| {
            checked.lock().unwrap().clear();
            let mut hits = ix.hits(q);
            hits.sort_by_key(|h| h.0);
            (hits, std::mem::take(&mut *checked.lock().unwrap()))
        };

        // alone: every document, constant score
        let (hits, seen) = run(&Query::Boost { query: Box::new(pred(BTreeMap::new())), boost: 2.0 });
        assert_eq!(hits, [(0, 2.0), (2, 2.0), (4, 2.0)]);
        assert_eq!(seen, [0, 1, 2, 3, 4]);
        // deleted documents are never checked
        let (hits, seen) = run(&pred(BTreeMap::from([(seg_name, vec![true, true, false, true, true])])));
        assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 4]);
        assert_eq!(seen, [0, 1, 3, 4]);
        // a filter: only the documents of the other required clauses
        let (hits, seen) = run(&bool_of(vec![set(&["b", "c", "d"])], vec![], vec![pred(BTreeMap::new())]));
        assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [2]);
        assert_eq!(seen, [1, 2, 3]);
        // a scoring clause adds its constant
        let (hits, _) = run(&bool_of(vec![Query::ConstantScore(Box::new(set(&["c"]))), pred(BTreeMap::new())], vec![], vec![]));
        assert_eq!(hits, [(2, 2.0)]);
        // prohibited: checked once the required part matches
        let (hits, seen) = run(&bool_of(vec![set(&["a", "b", "d"])], vec![pred(BTreeMap::new())], vec![]));
        assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(seen, [0, 1, 3]);
    }
}
