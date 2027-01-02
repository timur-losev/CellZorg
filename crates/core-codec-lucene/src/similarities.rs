// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//   lucene/core/src/java/org/apache/lucene/search/similarities/{SimilarityBase,
//     BasicStats,MultiSimilarity (MultiSimScorer),DFRSimilarity,BasicModel,
//     BasicModelG,BasicModelIF,BasicModelIn,BasicModelIne,AfterEffect,AfterEffectB,
//     AfterEffectL,Normalization,NormalizationH1,NormalizationH2,NormalizationH3,
//     NormalizationZ,IBSimilarity,Distribution,DistributionLL,DistributionSPL,Lambda,
//     LambdaDF,LambdaTTF,DFISimilarity,Independence,IndependenceStandardized,
//     IndependenceSaturated,IndependenceChiSquared,LMSimilarity,
//     LMDirichletSimilarity,LMJelinekMercerSimilarity}.java

//! The similarities built on SimilarityBase: divergence from randomness
//! (DFR), information-based (IB), divergence from independence (DFI) and
//! the Dirichlet and Jelinek-Mercer language models. Each scores one term
//! from its BasicStats in double arithmetic, cast to float; a phrase's
//! scorer sums the float scores of its terms (MultiSimScorer). The Java
//! arithmetic is kept as written, float steps included.

use crate::explain::{ExplValue, Explanation};

/// BasicModel: DFR's model of the term's distribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasicModel {
    G,
    IF,
    In,
    Ine,
}

/// AfterEffect: DFR's first normalization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterEffect {
    B,
    L,
}

/// Normalization: the term frequency normalized by the field length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Normalization {
    /// Normalization.NoNormalization
    No,
    H1 { c: f32 },
    H2 { c: f32 },
    H3 { mu: f32 },
    Z { z: f32 },
}

/// IB's Distribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distribution {
    LL,
    SPL,
}

/// IB's Lambda.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lambda {
    DF,
    TTF,
}

/// DFI's Independence measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Independence {
    Standardized,
    Saturated,
    ChiSquared,
}

/// A similarity built on SimilarityBase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BaseSimilarity {
    Dfr { basic_model: BasicModel, after_effect: AfterEffect, normalization: Normalization },
    Ib { distribution: Distribution, lambda: Lambda, normalization: Normalization },
    Dfi { independence: Independence },
    /// LMDirichletSimilarity with the DefaultCollectionModel
    LmDirichlet { mu: f32 },
    /// LMJelinekMercerSimilarity with the DefaultCollectionModel
    LmJelinekMercer { lambda: f32 },
}

/// BasicStats (LMStats with its collection probability): one term's
/// statistics in its field, and the query boost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BasicStats {
    pub number_of_documents: i64,
    pub number_of_field_tokens: i64,
    pub avg_field_length: f64,
    pub doc_freq: i64,
    pub total_term_freq: i64,
    pub boost: f64,
    /// LMStats.collectionProbability (DefaultCollectionModel)
    pub collection_probability: f64,
}

impl BasicStats {
    /// SimilarityBase.fillBasicStats (and LMSimilarity's, which adds the
    /// DefaultCollectionModel's probability).
    pub fn new(boost: f32, doc_count: u64, sum_total_term_freq: u64, doc_freq: u64, total_term_freq: u64) -> BasicStats {
        let mut stats = BasicStats {
            number_of_documents: doc_count as i64,
            number_of_field_tokens: sum_total_term_freq as i64,
            avg_field_length: sum_total_term_freq as i64 as f64 / doc_count as i64 as f64,
            doc_freq: doc_freq as i64,
            total_term_freq: total_term_freq as i64,
            boost: f64::from(boost),
            collection_probability: 0.0,
        };
        // DefaultCollectionModel.computeProbability
        stats.collection_probability = (stats.total_term_freq as f64 + 1.0) / (stats.number_of_field_tokens as f64 + 1.0);
        stats
    }
}

/// SimilarityBase.log2
fn log2(x: f64) -> f64 {
    x.ln() / std::f64::consts::LN_2
}

/// Math.nextDown(double)
fn next_down(d: f64) -> f64 {
    if d.is_nan() || d == f64::NEG_INFINITY {
        d
    } else if d == 0.0 {
        -f64::from_bits(1)
    } else {
        f64::from_bits(if d > 0.0 { d.to_bits() - 1 } else { d.to_bits() + 1 })
    }
}

/// Math.nextUp(double)
fn next_up(d: f64) -> f64 {
    if d.is_nan() || d == f64::INFINITY {
        d
    } else {
        let d = d + 0.0;
        f64::from_bits(if d >= 0.0 { d.to_bits() + 1 } else { d.to_bits() - 1 })
    }
}

/// Math.nextDown(float)
fn next_down_f(f: f32) -> f32 {
    if f.is_nan() || f == f32::NEG_INFINITY {
        f
    } else if f == 0.0 {
        -f32::from_bits(1)
    } else {
        f32::from_bits(if f > 0.0 { f.to_bits() - 1 } else { f.to_bits() + 1 })
    }
}

/// Math.nextUp(float)
fn next_up_f(f: f32) -> f32 {
    if f.is_nan() || f == f32::INFINITY {
        f
    } else {
        let f = f + 0.0;
        f32::from_bits(if f >= 0.0 { f.to_bits() + 1 } else { f.to_bits() - 1 })
    }
}

fn float(value: f64, description: impl Into<String>, details: Vec<Explanation>) -> Explanation {
    Explanation::float(value as f32, description, details)
}

fn long(value: i64, description: impl Into<String>) -> Explanation {
    Explanation::matched(ExplValue::Long(value), description, vec![])
}

impl BasicModel {
    fn name(self) -> &'static str {
        match self {
            BasicModel::G => "BasicModelG",
            BasicModel::IF => "BasicModelIF",
            BasicModel::In => "BasicModelIn",
            BasicModel::Ine => "BasicModelIne",
        }
    }

    fn score(self, stats: &BasicStats, tfn: f64, ae_times_1p_tfn: f64) -> f64 {
        match self {
            BasicModel::G => {
                let f = stats.total_term_freq as f64 + 1.0;
                let n = stats.number_of_documents as f64;
                let lambda = f / (n + f);
                let a = log2(lambda + 1.0);
                let b = log2((1.0 + lambda) / lambda);
                (b - (b - a) / (1.0 + tfn)) * ae_times_1p_tfn
            }
            BasicModel::IF => {
                let n = stats.number_of_documents;
                let f = stats.total_term_freq;
                let a = log2(1.0 + (n + 1) as f64 / (f as f64 + 0.5));
                a * ae_times_1p_tfn * (1.0 - 1.0 / (1.0 + tfn))
            }
            BasicModel::In => {
                let n = stats.number_of_documents;
                let df = stats.doc_freq;
                let a = log2((n + 1) as f64 / (df as f64 + 0.5));
                a * ae_times_1p_tfn * (1.0 - 1.0 / (1.0 + tfn))
            }
            BasicModel::Ine => {
                let n = stats.number_of_documents;
                let f = stats.total_term_freq;
                let ne = n as f64 * (1.0 - ((n - 1) as f64 / n as f64).powf(f as f64));
                let a = log2((n + 1) as f64 / (ne + 0.5));
                a * ae_times_1p_tfn * (1.0 - 1.0 / (1.0 + tfn))
            }
        }
    }

    fn explain(self, stats: &BasicStats, tfn: f64, ae_times_1p_tfn: f64) -> Explanation {
        let value = self.score(stats, tfn, ae_times_1p_tfn) * (1.0 + tfn) / ae_times_1p_tfn;
        let tfn_expl = float(tfn, "tfn, normalized term frequency", vec![]);
        let name = self.name();
        match self {
            BasicModel::G => {
                let f = stats.total_term_freq as f64 + 1.0;
                let n = stats.number_of_documents as f64;
                let lambda = f / (n + f);
                let expl_lambda = float(
                    lambda,
                    "lambda, computed as F / (N + F) from:",
                    vec![
                        float(f, "F, total number of occurrences of term across all docs + 1", vec![]),
                        float(n, "N, total number of documents with field", vec![]),
                    ],
                );
                float(
                    value,
                    format!("{name}, computed as log2(lambda + 1) + tfn * log2((1 + lambda) / lambda) from:"),
                    vec![tfn_expl, expl_lambda],
                )
            }
            BasicModel::IF => float(
                value,
                format!("{name}, computed as tfn * log2(1 + (N + 1) / (F + 0.5)) from:"),
                vec![
                    tfn_expl,
                    long(stats.number_of_documents, "N, total number of documents with field"),
                    long(stats.total_term_freq, "F, total number of occurrences of term across all documents"),
                ],
            ),
            BasicModel::In => float(
                value,
                format!("{name}, computed as tfn * log2((N + 1) / (n + 0.5)) from:"),
                vec![
                    tfn_expl,
                    long(stats.number_of_documents, "N, total number of documents with field"),
                    long(stats.doc_freq, "n, number of documents containing term"),
                ],
            ),
            BasicModel::Ine => {
                let f = stats.total_term_freq as f64;
                let n = stats.number_of_documents as f64;
                let ne = n * (1.0 - ((n - 1.0) / n).powf(f));
                let expl_ne = float(
                    ne,
                    "ne, computed as N * (1 - Math.pow((N - 1) / N, F)) from:",
                    vec![
                        float(f, "F, total number of occurrences of term across all docs", vec![]),
                        float(n, "N, total number of documents with field", vec![]),
                    ],
                );
                float(value, format!("{name}, computed as tfn * log2((N + 1) / (ne + 0.5)) from:"), vec![tfn_expl, expl_ne])
            }
        }
    }
}

impl AfterEffect {
    fn score_times_1p_tfn(self, stats: &BasicStats) -> f64 {
        match self {
            AfterEffect::B => {
                let f = stats.total_term_freq + 1;
                let n = stats.doc_freq + 1;
                (f as f64 + 1.0) / n as f64
            }
            AfterEffect::L => 1.0,
        }
    }

    fn explain(self, stats: &BasicStats, tfn: f64) -> Explanation {
        let value = self.score_times_1p_tfn(stats) / (1.0 + tfn);
        let tfn_expl = || float(tfn, "tfn, normalized term frequency", vec![]);
        match self {
            AfterEffect::B => float(
                value,
                "AfterEffectB, computed as (F + 1) / (n * (tfn + 1)) from:",
                vec![
                    tfn_expl(),
                    long(stats.total_term_freq, "F, total number of occurrences of term across all documents + 1"),
                    long(stats.doc_freq, "n, number of documents containing term + 1"),
                    tfn_expl(),
                ],
            ),
            AfterEffect::L => float(value, "AfterEffectL, computed as 1 / (tfn + 1) from:", vec![tfn_expl()]),
        }
    }
}

impl Normalization {
    fn tfn(self, stats: &BasicStats, tf: f64, len: f64) -> f64 {
        match self {
            Normalization::No => tf,
            Normalization::H1 { c } => tf * f64::from(c) * (stats.avg_field_length / len),
            Normalization::H2 { c } => tf * log2(1.0 + f64::from(c) * stats.avg_field_length / len),
            Normalization::H3 { mu } => {
                // (F + 1F) / (T + 1F) and its product with mu are floats
                let p = (stats.total_term_freq as f32 + 1f32) / (stats.number_of_field_tokens as f32 + 1f32);
                (tf + f64::from(mu * p)) / (len + f64::from(mu)) * f64::from(mu)
            }
            Normalization::Z { z } => tf * (stats.avg_field_length / len).powf(f64::from(z)),
        }
    }

    fn explain(self, stats: &BasicStats, tf: f64, len: f64) -> Explanation {
        let value = self.tfn(stats, tf, len);
        let tf_expl = || float(tf, "tf, number of occurrences of term in the document", vec![]);
        let avgfl = || float(stats.avg_field_length, "avgfl, average length of field across all documents", vec![]);
        let fl = || float(len, "fl, field length of the document", vec![]);
        match self {
            Normalization::No => Explanation::matched(ExplValue::Int(1), "no normalization", vec![]),
            Normalization::H1 { c } => float(
                value,
                "NormalizationH1, computed as tf * c * (avgfl / fl) from:",
                vec![tf_expl(), Explanation::float(c, "c, hyper-parameter", vec![]), avgfl(), fl()],
            ),
            Normalization::H2 { c } => float(
                value,
                "NormalizationH2, computed as tf * log2(1 + c * avgfl / fl) from:",
                vec![tf_expl(), Explanation::float(c, "c, hyper-parameter", vec![]), avgfl(), fl()],
            ),
            Normalization::H3 { mu } => float(
                value,
                "NormalizationH3, computed as (tf + mu * ((F+1) / (T+1))) / (fl + mu) * mu from:",
                vec![
                    tf_expl(),
                    Explanation::float(mu, "mu, smoothing parameter", vec![]),
                    float(stats.total_term_freq as f64, "F,  total number of occurrences of term across all documents", vec![]),
                    float(
                        stats.number_of_field_tokens as f64,
                        "T, total number of tokens of the field across all documents",
                        vec![],
                    ),
                    fl(),
                ],
            ),
            Normalization::Z { z } => float(
                value,
                "NormalizationZ, computed as tf * Math.pow(avgfl / fl, z) from:",
                vec![tf_expl(), avgfl(), fl(), Explanation::float(z, "z, relates to specificity of the language", vec![])],
            ),
        }
    }
}

impl Distribution {
    fn score(self, tfn: f64, lambda: f64) -> f64 {
        match self {
            Distribution::LL => -(lambda / (tfn + lambda)).ln(),
            Distribution::SPL => {
                let mut q = 1.0 - 1.0 / (tfn + 1.0);
                if q == 1.0 {
                    q = next_down(1.0);
                }
                let mut pow = lambda.powf(q);
                if pow == lambda {
                    pow = if lambda < 1.0 { next_up(lambda) } else { next_down(lambda) };
                }
                -((pow - lambda) / (1.0 - lambda)).ln()
            }
        }
    }

    /// Distribution.explain: the score and the class name.
    fn explain(self, tfn: f64, lambda: f64) -> Explanation {
        let name = match self {
            Distribution::LL => "DistributionLL",
            Distribution::SPL => "DistributionSPL",
        };
        float(self.score(tfn, lambda), name, vec![])
    }
}

impl Lambda {
    fn lambda(self, stats: &BasicStats) -> f32 {
        match self {
            Lambda::DF => {
                let lambda = ((stats.doc_freq as f64 + 1.0) / (stats.number_of_documents as f64 + 1.0)) as f32;
                if lambda == 1.0 {
                    next_down_f(lambda)
                } else {
                    lambda
                }
            }
            Lambda::TTF => {
                let lambda = ((stats.total_term_freq as f64 + 1.0) / (stats.number_of_documents as f64 + 1.0)) as f32;
                if lambda == 1.0 {
                    next_up_f(lambda)
                } else {
                    lambda
                }
            }
        }
    }

    fn explain(self, stats: &BasicStats) -> Explanation {
        let n = long(stats.number_of_documents, "N, total number of documents with field");
        match self {
            Lambda::DF => Explanation::float(
                self.lambda(stats),
                "LambdaDF, computed as (n + 1) / (N + 1) from:",
                vec![long(stats.doc_freq, "n, number of documents containing term"), n],
            ),
            Lambda::TTF => Explanation::float(
                self.lambda(stats),
                "LambdaTTF, computed as (F + 1) / (N + 1) from:",
                vec![long(stats.total_term_freq, "F, total number of occurrences of term across all documents"), n],
            ),
        }
    }
}

impl Independence {
    fn score(self, freq: f64, expected: f64) -> f64 {
        match self {
            Independence::Standardized => (freq - expected) / expected.sqrt(),
            Independence::Saturated => (freq - expected) / expected,
            Independence::ChiSquared => (freq - expected) * (freq - expected) / expected,
        }
    }
}

impl BaseSimilarity {
    /// getClass().getSimpleName()
    fn name(&self) -> &'static str {
        match self {
            BaseSimilarity::Dfr { .. } => "DFRSimilarity",
            BaseSimilarity::Ib { .. } => "IBSimilarity",
            BaseSimilarity::Dfi { .. } => "DFISimilarity",
            BaseSimilarity::LmDirichlet { .. } => "LMDirichletSimilarity",
            BaseSimilarity::LmJelinekMercer { .. } => "LMJelinekMercerSimilarity",
        }
    }

    /// DFI's expected frequency: (F + 1) * dl / (T + 1)
    fn expected(stats: &BasicStats, doc_len: f64) -> f64 {
        (stats.total_term_freq + 1) as f64 * doc_len / (stats.number_of_field_tokens + 1) as f64
    }

    /// SimilarityBase.score of one term.
    pub fn score(&self, stats: &BasicStats, freq: f64, doc_len: f64) -> f64 {
        match *self {
            BaseSimilarity::Dfr { basic_model, after_effect, normalization } => {
                let tfn = normalization.tfn(stats, freq, doc_len);
                let ae_times_1p_tfn = after_effect.score_times_1p_tfn(stats);
                stats.boost * basic_model.score(stats, tfn, ae_times_1p_tfn)
            }
            BaseSimilarity::Ib { distribution, lambda, normalization } => {
                stats.boost * distribution.score(normalization.tfn(stats, freq, doc_len), f64::from(lambda.lambda(stats)))
            }
            BaseSimilarity::Dfi { independence } => {
                let expected = Self::expected(stats, doc_len);
                if freq <= expected {
                    return 0.0;
                }
                let measure = independence.score(freq, expected);
                stats.boost * log2(measure + 1.0)
            }
            BaseSimilarity::LmDirichlet { mu } => {
                let mu = f64::from(mu);
                let score = stats.boost * ((1.0 + freq / (mu * stats.collection_probability)).ln() + (mu / (doc_len + mu)).ln());
                if score > 0.0 {
                    score
                } else {
                    0.0
                }
            }
            BaseSimilarity::LmJelinekMercer { lambda } => {
                // (1 - lambda) is a float
                let one_minus = f64::from(1f32 - lambda);
                stats.boost * (1.0 + (one_minus * freq / doc_len) / (f64::from(lambda) * stats.collection_probability)).ln()
            }
        }
    }

    /// SimilarityBase.explain of one term (each similarity's override).
    pub fn explain(&self, stats: &BasicStats, freq: &Explanation, doc_len: f64) -> Explanation {
        let f = f64::from(freq.value.float_value());
        let score = self.score(stats, f, doc_len);
        let head = format!("score({}, freq={})", self.name(), freq.value.java_string());
        let mut subs = Vec::new();
        match *self {
            BaseSimilarity::Dfr { basic_model, after_effect, normalization } => {
                if stats.boost != 1.0 {
                    subs.push(float(stats.boost, "boost, query boost", vec![]));
                }
                let tfn = normalization.tfn(stats, f, doc_len);
                let ae_times_1p_tfn = after_effect.score_times_1p_tfn(stats);
                subs.push(normalization.explain(stats, f, doc_len));
                subs.push(basic_model.explain(stats, tfn, ae_times_1p_tfn));
                subs.push(after_effect.explain(stats, tfn));
                float(
                    score,
                    format!("{head}, computed as boost * basicModel.score(stats, tfn) * afterEffect.score(stats, tfn) from:"),
                    subs,
                )
            }
            BaseSimilarity::Ib { distribution, lambda, normalization } => {
                if stats.boost != 1.0 {
                    subs.push(float(stats.boost, "boost, query boost", vec![]));
                }
                let norm_expl = normalization.explain(stats, f, doc_len);
                let lambda_expl = lambda.explain(stats);
                let dist = distribution
                    .explain(f64::from(norm_expl.value.float_value()), f64::from(lambda_expl.value.float_value()));
                subs.push(norm_expl);
                subs.push(lambda_expl);
                subs.push(dist);
                float(
                    score,
                    format!(
                        "{head}, computed as boost * distribution.score(stats, normalization.tfn(stats, freq, docLen), lambda.lambda(stats)) from:"
                    ),
                    subs,
                )
            }
            BaseSimilarity::Dfi { independence } => {
                let expected = Self::expected(stats, doc_len);
                if f <= expected {
                    return Explanation::float(0.0, format!("{head}, equals to 0"), vec![]);
                }
                let expl_expected = float(
                    expected,
                    "expected, computed as (F + 1) * dl / (T + 1) from:",
                    vec![
                        long(stats.total_term_freq, "F, total number of occurrences of term across all docs"),
                        float(doc_len, "dl, length of field", vec![]),
                        long(stats.number_of_field_tokens, "T, total number of tokens in the field"),
                    ],
                );
                let measure = independence.score(f, expected);
                let expl_measure = float(
                    measure,
                    "measure, computed as independence.score(freq, expected) from:",
                    vec![freq.clone(), expl_expected],
                );
                float(
                    score,
                    format!("{head}, computed as boost * log2(measure + 1) from:"),
                    vec![float(stats.boost, "boost, query boost", vec![]), expl_measure],
                )
            }
            BaseSimilarity::LmDirichlet { mu } => {
                if stats.boost != 1.0 {
                    subs.push(float(stats.boost, "query boost", vec![]));
                }
                let p = stats.collection_probability;
                let expl_p = float(p, "P, probability that the current term is generated by the collection", vec![]);
                let expl_freq = float(f, "freq, number of occurrences of term in the document", vec![]);
                subs.push(Explanation::float(mu, "mu", vec![]));
                let mu = f64::from(mu);
                subs.push(float(
                    (1.0 + f / (mu * p)).ln(),
                    "term weight, computed as log(1 + freq /(mu * P)) from:",
                    vec![expl_freq, expl_p],
                ));
                subs.push(float((mu / (doc_len + mu)).ln(), "document norm, computed as log(mu / (dl + mu))", vec![]));
                subs.push(float(doc_len, "dl, length of field", vec![]));
                subs.push(float(p, "collection probability", vec![]));
                float(score, format!("{head}, computed as boost * (term weight + document norm) from:"), subs)
            }
            BaseSimilarity::LmJelinekMercer { lambda } => {
                if stats.boost != 1.0 {
                    subs.push(float(stats.boost, "boost", vec![]));
                }
                subs.push(Explanation::float(lambda, "lambda", vec![]));
                let p = stats.collection_probability;
                subs.push(float(p, "P, probability that the current term is generated by the collection", vec![]));
                subs.push(float(f, "freq, number of occurrences of term in the document", vec![]));
                subs.push(float(doc_len, "dl, length of field", vec![]));
                subs.push(float(p, "collection probability", vec![]));
                float(score, format!("{head}, computed as boost * log(1 + ((1 - lambda) * freq / dl) /(lambda * P)) from:"), subs)
            }
        }
    }
}

/// SimilarityBase.scorer: BasicSimScorer of each term's statistics, a
/// MultiSimScorer summing them for several.
#[derive(Clone, Debug)]
pub struct BaseScorer {
    pub similarity: BaseSimilarity,
    pub stats: Vec<BasicStats>,
}

impl BaseScorer {
    /// SimilarityBase's LENGTH_TABLE: the field length a norm encodes.
    fn doc_len(norm: i64) -> f64 {
        f64::from(crate::search::byte4_to_int(norm as u8) as f32)
    }

    fn term_score(&self, stats: &BasicStats, freq: f32, norm: i64) -> f32 {
        self.similarity.score(stats, f64::from(freq), Self::doc_len(norm)) as f32
    }

    pub fn score(&self, freq: f32, norm: i64) -> f32 {
        match self.stats.as_slice() {
            [one] => self.term_score(one, freq, norm),
            all => all.iter().map(|s| f64::from(self.term_score(s, freq, norm))).sum::<f64>() as f32,
        }
    }

    pub fn explain(&self, freq: &Explanation, norm: i64) -> Explanation {
        let doc_len = Self::doc_len(norm);
        match self.stats.as_slice() {
            [one] => self.similarity.explain(one, freq, doc_len),
            all => {
                let subs = all.iter().map(|s| self.similarity.explain(s, freq, doc_len)).collect();
                Explanation::float(self.score(freq.value.float_value(), norm), "sum of:", subs)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::search::{FieldSimilarity, SimScorer};

    fn fs(doc_count: u64, sum_total_term_freq: u64) -> crate::statistics::FieldStats {
        crate::statistics::FieldStats { doc_count, sum_doc_freq: 0, sum_total_term_freq }
    }
    use crate::statistics::TermStats;

    /// The term scores a 9.6.0 node gave four documents ("quick fox fox
    /// jumps", "slow dog", "fox and the lazy dog dog dog sleeps", "fox")
    /// for fox and dog at boost 1.5: (document length, frequency, fox
    /// or dog, score).
    #[test]
    fn scores_of_a_live_node() {
        use Normalization::*;
        let dfr = |basic_model, after_effect, normalization| BaseSimilarity::Dfr { basic_model, after_effect, normalization };
        let ib = |distribution, lambda, normalization| BaseSimilarity::Ib { distribution, lambda, normalization };
        // (doc length, freq, is fox) of each hit, in the listed order
        let hits = [(8, 1, true), (8, 3, false), (4, 2, true), (1, 1, true), (2, 1, false)];
        let cases: [(BaseSimilarity, [f32; 5]); 12] = [
            (dfr(BasicModel::G, AfterEffect::L, H2 { c: 3.0 }), [1.6669955, 1.9631611, 1.9664922, 1.9525009, 1.8869325]),
            (dfr(BasicModel::IF, AfterEffect::B, H1 { c: 1.0 }), [0.77409756, 1.8900044, 1.5818515, 1.9148729, 2.1091354]),
            (dfr(BasicModel::In, AfterEffect::L, H3 { mu: 800.0 }), [0.76876634, 1.4940357, 0.76879376, 0.768793, 1.4940327]),
            (dfr(BasicModel::Ine, AfterEffect::B, Z { z: 0.2 }), [0.6535305, 1.3584256, 0.93859714, 0.7999035, 1.0018404]),
            (dfr(BasicModel::G, AfterEffect::B, No), [2.3882139, 3.8202827, 2.7062128, 2.3882139, 3.1842852]),
            (ib(Distribution::LL, Lambda::DF, H2 { c: 1.0 }), [0.7899623, 1.9917835, 1.8292483, 2.006408, 1.8958807]),
            (ib(Distribution::SPL, Lambda::TTF, H1 { c: 2.0 }), [0.9920977, 2.0074277, 2.3372169, 3.2100992, 2.3372169]),
            (BaseSimilarity::Dfi { independence: Independence::Standardized }, [0.0, 0.59461373, 1.110835, 1.7354077, 0.8401063]),
            (BaseSimilarity::Dfi { independence: Independence::Saturated }, [0.0, 0.3945516, 1.0171078, 2.517108, 1.0171078]),
            (BaseSimilarity::Dfi { independence: Independence::ChiSquared }, [0.0, 0.20625529, 0.80407935, 1.9936854, 0.43917263]),
            (BaseSimilarity::LmDirichlet { mu: 100.0 }, [0.0, 0.02205922, 0.034222018, 0.032322504, 0.01754406]),
            (BaseSimilarity::LmJelinekMercer { lambda: 0.7 }, [0.23733602, 0.6224158, 0.7832841, 1.2952389, 0.7832841]),
        ];
        let fox = TermStats { doc_freq: 3, total_term_freq: 4 };
        let dog = TermStats { doc_freq: 2, total_term_freq: 4 };
        for (sim, expected) in cases {
            for ((len, freq, is_fox), want) in hits.iter().zip(expected) {
                let stats = if *is_fox { fox } else { dog };
                let scorer = SimScorer::for_stats(FieldSimilarity::Base(sim), 1.5, fs(4, 15), &[stats]).unwrap().unwrap();
                assert_eq!(scorer.score(*freq as f32, crate::norms::length_norm(*len)), want, "{sim:?} {len} {freq}");
            }
        }
    }

    /// A phrase sums its terms' float scores (MultiSimScorer).
    #[test]
    fn phrase_sums_terms() {
        let sim = FieldSimilarity::Base(BaseSimilarity::LmJelinekMercer { lambda: 0.7 });
        let terms = [TermStats { doc_freq: 1, total_term_freq: 1 }, TermStats { doc_freq: 2, total_term_freq: 4 }];
        let both = SimScorer::for_stats(sim.clone(), 1.0, fs(4, 15), &terms).unwrap().unwrap();
        let one = |t| SimScorer::for_stats(sim.clone(), 1.0, fs(4, 15), &[t]).unwrap().unwrap().score(1.0, 8);
        assert_eq!(both.score(1.0, 8), (f64::from(one(terms[0])) + f64::from(one(terms[1]))) as f32);
        let e = both.explain(Explanation::float(1.0, "phraseFreq=1.0", vec![]), 8);
        assert_eq!((e.description.as_str(), e.details.len()), ("sum of:", 2));
    }
}
