// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/similarity/ScriptedSimilarity.java
//   server/src/main/java/org/elasticsearch/index/similarity/NonNegativeScoresSimilarity.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `scripted` similarity type: each term's score is a similarity
// script's value, over a weight a weight script computes once per term (1
// without one), with the statistics of the query, the field, the term and
// the document; several terms (a phrase) sum their scores. Elasticsearch
// wraps it in NonNegativeScoresSimilarity, which fails a negative score
// and explains one as the minimum allowed score; so is this scorer.
//
// The scripts themselves are compiled where the node's script service is:
// this crate only calls them (SimilarityScripts), and a script's failure is
// the error it returns.
//
// JVM artifact: the Doc instance each scorer updates before the script
// runs; here the script is handed the document's frequency and norm.
// The es.enforce.positive.scores system property (default true) has no
// counterpart: a negative score always fails.

use std::sync::Arc;

use crate::explain::{ExplValue, Explanation};
use crate::reader::BoxErr;

/// ScriptedSimilarity.Query: the boost of the query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptQuery {
    pub boost: f32,
}

/// ScriptedSimilarity.Field: the statistics of the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptField {
    pub doc_count: i64,
    pub sum_doc_freq: i64,
    pub sum_total_term_freq: i64,
}

/// ScriptedSimilarity.Term: the statistics of the term.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptTerm {
    pub doc_freq: i64,
    pub total_term_freq: i64,
}

/// ScriptedSimilarity.Doc: the term's frequency in the document and the
/// document's norm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptDoc {
    pub freq: f32,
    pub norm: i64,
}

impl ScriptDoc {
    /// Doc.getLength: the norm decoded (SmallFloat.byte4ToInt of its low
    /// byte).
    pub fn length(&self) -> i32 {
        crate::search::byte4_to_int(self.norm as u8) as i32
    }
}

/// A scripted similarity's compiled scripts.
pub trait SimilarityScripts: Send + Sync + std::fmt::Debug {
    /// SimilarityWeightScript.execute; none without a weight script.
    fn weight(&self, query: &ScriptQuery, field: &ScriptField, term: &ScriptTerm) -> Option<Result<f64, BoxErr>>;
    /// SimilarityScript.execute.
    fn score(&self, weight: f64, query: &ScriptQuery, field: &ScriptField, term: &ScriptTerm, doc: &ScriptDoc) -> Result<f64, BoxErr>;
}

/// ScriptedSimilarity: the scripts, how their Scripts print
/// (Script.toString, "null" for no weight script) and whether the norm
/// discounts overlapping tokens.
#[derive(Clone, Debug)]
pub struct ScriptedSimilarity {
    pub weight_script: Option<String>,
    pub script: String,
    pub discount_overlaps: bool,
    pub scripts: Arc<dyn SimilarityScripts>,
}

impl PartialEq for ScriptedSimilarity {
    fn eq(&self, other: &ScriptedSimilarity) -> bool {
        Arc::ptr_eq(&self.scripts, &other.scripts)
            && self.weight_script == other.weight_script
            && self.script == other.script
            && self.discount_overlaps == other.discount_overlaps
    }
}

impl std::fmt::Display for ScriptedSimilarity {
    /// ScriptedSimilarity.toString
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ScriptedSimilarity(weightScript=[{}], script=[{}])", self.weight_script.as_deref().unwrap_or("null"), self.script)
    }
}

impl ScriptedSimilarity {
    /// ScriptedSimilarity.computeNorm: the number of terms, overlapping
    /// tokens discounted unless the similarity keeps them (whatever the
    /// field's index options: it does not count unique terms for a field
    /// indexed with docs only).
    pub fn compute_norm(&self, state: &crate::indexing_chain::InvertState) -> i64 {
        let num_terms = if self.discount_overlaps { state.length - state.num_overlap } else { state.length };
        crate::norms::length_norm(num_terms as i32)
    }
}

/// The IllegalArgumentException NonNegativeScoresSimilarity throws for a
/// negative score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegativeScore(pub String);

impl std::fmt::Display for NegativeScore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NegativeScore {}

/// ScriptedSimilarity.scorer under NonNegativeScoresSimilarity: each
/// term's statistics and weight.
#[derive(Debug)]
pub struct ScriptedScorer {
    similarity: ScriptedSimilarity,
    query: ScriptQuery,
    field: ScriptField,
    terms: Vec<(ScriptTerm, f64)>,
}

impl ScriptedScorer {
    /// ScriptedSimilarity.scorer: the weight script run for each term
    /// (computeWeight) as the scorer is made.
    pub fn new(
        similarity: &ScriptedSimilarity,
        boost: f32,
        field: ScriptField,
        terms: &[crate::statistics::TermStats],
    ) -> Result<ScriptedScorer, BoxErr> {
        let query = ScriptQuery { boost };
        let mut weighted = Vec::with_capacity(terms.len());
        for t in terms {
            let term = ScriptTerm { doc_freq: t.doc_freq as i64, total_term_freq: t.total_term_freq as i64 };
            let weight = match similarity.scripts.weight(&query, &field, &term) {
                None => 1f64,
                Some(w) => w?,
            };
            weighted.push((term, weight));
        }
        Ok(ScriptedScorer { similarity: similarity.clone(), query, field, terms: weighted })
    }

    fn term_score(&self, (term, weight): &(ScriptTerm, f64), freq: f32, norm: i64) -> Result<f32, BoxErr> {
        let doc = ScriptDoc { freq, norm };
        Ok(self.similarity.scripts.score(*weight, &self.query, &self.field, term, &doc)? as f32)
    }

    /// The scripted scorer's score: one term's, or the terms' float
    /// scores summed in a double.
    fn inner_score(&self, freq: f32, norm: i64) -> Result<f32, BoxErr> {
        if let [one] = self.terms.as_slice() {
            return self.term_score(one, freq, norm);
        }
        let mut sum = 0f64;
        for t in &self.terms {
            sum += f64::from(self.term_score(t, freq, norm)?);
        }
        Ok(sum as f32)
    }

    fn term_explain(&self, t: &(ScriptTerm, f64), freq: &Explanation, norm: i64) -> Result<Explanation, BoxErr> {
        let (term, weight) = t;
        let score = self.term_score(t, freq.value.float_value(), norm)?;
        let long = |v: i64, d: &str| Explanation::matched(ExplValue::Long(v), d, vec![]);
        let doc = ScriptDoc { freq: 0.0, norm };
        Ok(Explanation::float(
            score,
            format!("score from {} computed from:", self.similarity),
            vec![
                Explanation::float(*weight as f32, "weight", vec![]),
                Explanation::float(self.query.boost, "query.boost", vec![]),
                long(self.field.doc_count, "field.docCount"),
                long(self.field.sum_doc_freq, "field.sumDocFreq"),
                long(self.field.sum_total_term_freq, "field.sumTotalTermFreq"),
                long(term.doc_freq, "term.docFreq"),
                long(term.total_term_freq, "term.totalTermFreq"),
                Explanation::matched(freq.value, "doc.freq", freq.details.clone()),
                Explanation::matched(ExplValue::Int(doc.length()), "doc.length", vec![]),
            ],
        ))
    }

    fn inner_explain(&self, freq: &Explanation, norm: i64) -> Result<Explanation, BoxErr> {
        if let [one] = self.terms.as_slice() {
            return self.term_explain(one, freq, norm);
        }
        let mut subs = Vec::with_capacity(self.terms.len());
        for t in &self.terms {
            subs.push(self.term_explain(t, freq, norm)?);
        }
        Ok(Explanation::float(self.inner_score(freq.value.float_value(), norm)?, "Sum of:", subs))
    }

    /// NonNegativeScoresSimilarity's scorer: a negative score fails with
    /// its explanation.
    pub fn score(&self, freq: f32, norm: i64) -> Result<f32, BoxErr> {
        let score = self.inner_score(freq, norm)?;
        if score < 0f32 {
            let explained = self.inner_explain(&Explanation::float(freq, "term frequency", vec![]), norm)?;
            return Err(Box::new(NegativeScore(format!(
                "Similarities must not produce negative scores, but got:\n{}",
                explained.to_java_string()
            ))));
        }
        Ok(score)
    }

    /// NonNegativeScoresSimilarity's explanation: a negative score is
    /// the minimum allowed score.
    pub fn explain(&self, freq: &Explanation, norm: i64) -> Result<Explanation, BoxErr> {
        let explained = self.inner_explain(freq, norm)?;
        if explained.matched && explained.value.float_value() < 0f32 {
            return Ok(Explanation::float(
                0f32,
                "max of:",
                vec![explained, Explanation::float(0f32, "Minimum allowed score", vec![])],
            ));
        }
        Ok(explained)
    }

    /// ScriptedSimilarity's own scorer, as SimilarityService.validateSimilarity
    /// sees it (before NonNegativeScoresSimilarity wraps it).
    pub fn unwrapped_score(&self, freq: f32, norm: i64) -> Result<f32, BoxErr> {
        self.inner_score(freq, norm)
    }

    pub fn unwrapped_explain(&self, freq: &Explanation, norm: i64) -> Result<Explanation, BoxErr> {
        self.inner_explain(freq, norm)
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    /// The scripts of SimilarityScriptTests: query.boost * doc.freq /
    /// doc.length, and weight * doc.freq / doc.length over a weight of
    /// query.boost.
    #[derive(Debug)]
    struct Ratio {
        weighted: bool,
    }

    impl SimilarityScripts for Ratio {
        fn weight(&self, query: &ScriptQuery, _: &ScriptField, _: &ScriptTerm) -> Option<Result<f64, BoxErr>> {
            self.weighted.then(|| Ok(f64::from(query.boost)))
        }
        fn score(&self, weight: f64, query: &ScriptQuery, _: &ScriptField, _: &ScriptTerm, doc: &ScriptDoc) -> Result<f64, BoxErr> {
            let w = if self.weighted { weight } else { f64::from(query.boost) };
            Ok(w * f64::from(doc.freq) / f64::from(doc.length()))
        }
    }

    fn similarity(weighted: bool) -> ScriptedSimilarity {
        ScriptedSimilarity {
            weight_script: weighted.then(|| "w".to_string()),
            script: "s".into(),
            discount_overlaps: true,
            scripts: Arc::new(Ratio { weighted }),
        }
    }

    #[test]
    fn scores_as_the_script_computes() {
        let field = ScriptField { doc_count: 3, sum_doc_freq: 5, sum_total_term_freq: 6 };
        let term = crate::statistics::TermStats { doc_freq: 2, total_term_freq: 3 };
        for weighted in [false, true] {
            let scorer = ScriptedScorer::new(&similarity(weighted), 3.2, field, &[term]).unwrap();
            let norm = crate::norms::length_norm(3);
            assert_eq!(scorer.score(2.0, norm).unwrap(), (3.2f32 as f64 * 2.0 / 3.0) as f32);
        }
        let both = ScriptedScorer::new(&similarity(false), 1.0, field, &[term, term]).unwrap();
        let e = both.explain(&Explanation::float(1.0, "phraseFreq=1.0", vec![]), crate::norms::length_norm(4)).unwrap();
        assert_eq!(e.description, "Sum of:");
        assert_eq!(e.details[0].description, "score from ScriptedSimilarity(weightScript=[null], script=[s]) computed from:");
        assert_eq!(e.value.float_value(), 0.5);
    }

    #[test]
    fn negative_scores_fail() {
        let scorer = ScriptedScorer::new(&similarity(false), -1.0, ScriptField { doc_count: 1, sum_doc_freq: 1, sum_total_term_freq: 1 }, &[
            crate::statistics::TermStats { doc_freq: 1, total_term_freq: 1 },
        ])
        .unwrap();
        let failure = scorer.score(1.0, crate::norms::length_norm(1)).unwrap_err().to_string();
        assert!(failure.starts_with("Similarities must not produce negative scores, but got:\n-1.0 = score from "), "{failure}");
        let e = scorer.explain(&Explanation::float(1.0, "freq", vec![]), crate::norms::length_norm(1)).unwrap();
        assert_eq!((e.description.as_str(), e.details[1].description.as_str()), ("max of:", "Minimum allowed score"));
    }
}
