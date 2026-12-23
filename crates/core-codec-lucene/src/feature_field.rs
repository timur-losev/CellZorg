// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/document/FeatureField.java (MAX_FREQ,
//     decodeFeatureValue, LinearFunction, LogFunction, SaturationFunction,
//     SigmoidFunction, newLinearQuery, newLogQuery, newSaturationQuery,
//     newSigmoidQuery, computePivotFeatureValue, MAX_WEIGHT)
//   lucene/core/src/java/org/apache/lucene/document/FeatureQuery.java (createWeight's scorer:
//     a TermScorer over the feature's postings with the function's SimScorer)
//
// FeatureField keeps a feature's weight in its term frequency: the float's
// bits shifted right by 15. A feature query scores each document holding
// the feature with its function of the decoded value.
//
// JVM artifact not carried over: the TermScorer and impacts machinery; the
// query is resolved against the reader into the documents' feature values
// (Query::DocScores), under a function that keeps the boost: Lucene hands
// the boost to the function as its weight `w` (the log and sigmoid
// functions round `w * f(S)` from a double once).

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::explain::{java_float, Explanation};
use crate::reader::{BoxErr, IndexReader, SegmentHandle};
use crate::search::{CustomQuery, Query, ReaderRewrite, ScoreFunction, ScoreFunctionRef};

/// FeatureField.MAX_FREQ: Float.MAX_VALUE's term frequency
pub const MAX_FREQ: u32 = 0x7f7f_ffff >> 15;

/// FeatureField.MAX_WEIGHT: Long.SIZE
pub const MAX_WEIGHT: f32 = 64.0;

/// FeatureField.decodeFeatureValue
pub fn decode_feature_value(freq: f32) -> f32 {
    if freq > MAX_FREQ as f32 {
        return f32::MAX;
    }
    let tf = freq as i32;
    f32::from_bits((tf << 15) as u32)
}

/// The factories' weight check: in (0, MAX_WEIGHT] (a NaN weight passes,
/// as in Java).
fn check_weight(weight: f32) -> Result<(), String> {
    if weight <= 0.0 || weight > MAX_WEIGHT {
        return Err(format!("weight must be in (0, 64.0], got: {}", java_float(weight)));
    }
    Ok(())
}

/// A FeatureQuery of `function`, in a BoostQuery when the weight is other
/// than 1.
fn feature_query(field: &str, feature: &[u8], function: FeatureFunction, weight: f32) -> Query {
    let q = Query::Custom(CustomQuery(Arc::new(FeatureQuery { field: field.to_string(), feature: feature.to_vec(), function })));
    if weight != 1.0 {
        Query::Boost { query: Box::new(q), boost: weight }
    } else {
        q
    }
}

/// FeatureField.newLinearQuery: the weight must be in (0, MAX_WEIGHT].
pub fn new_linear_query(field: &str, feature: &[u8], weight: f32) -> Result<Query, String> {
    check_weight(weight)?;
    Ok(feature_query(field, feature, FeatureFunction::Linear, weight))
}

/// FeatureField.newLogQuery: `weight * ln(scaling_factor + S)`, the
/// scaling factor at least 1 and finite.
pub fn new_log_query(field: &str, feature: &[u8], weight: f32, scaling_factor: f32) -> Result<Query, String> {
    check_weight(weight)?;
    if scaling_factor < 1.0 || !scaling_factor.is_finite() {
        return Err(format!("scalingFactor must be >= 1, got: {}", java_float(scaling_factor)));
    }
    Ok(feature_query(field, feature, FeatureFunction::Log { scaling_factor }, weight))
}

/// FeatureField.newSaturationQuery: `weight * S / (S + pivot)`; without a
/// pivot, the one computePivotFeatureValue finds as the query is
/// rewritten.
pub fn new_saturation_query(field: &str, feature: &[u8], weight: f32, pivot: Option<f32>) -> Result<Query, String> {
    check_weight(weight)?;
    if let Some(p) = pivot {
        if p <= 0.0 || !p.is_finite() {
            return Err(format!("pivot must be > 0, got: {}", java_float(p)));
        }
    }
    Ok(feature_query(field, feature, FeatureFunction::Saturation { pivot }, weight))
}

/// FeatureField.newSigmoidQuery: `weight * S^exp / (S^exp + pivot^exp)`.
pub fn new_sigmoid_query(field: &str, feature: &[u8], weight: f32, pivot: f32, exp: f32) -> Result<Query, String> {
    check_weight(weight)?;
    if pivot <= 0.0 || !pivot.is_finite() {
        return Err(format!("pivot must be > 0, got: {}", java_float(pivot)));
    }
    if exp <= 0.0 || !exp.is_finite() {
        return Err(format!("exp must be > 0, got: {}", java_float(exp)));
    }
    Ok(feature_query(field, feature, FeatureFunction::Sigmoid { pivot, exp }, weight))
}

/// FeatureField's FeatureFunction subclasses.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FeatureFunction {
    Linear,
    Log { scaling_factor: f32 },
    /// None until the rewrite computes it
    Saturation { pivot: Option<f32> },
    Sigmoid { pivot: f32, exp: f32 },
}

impl FeatureFunction {
    /// The SimScorer's score of a decoded feature value with the weight
    /// `w` (the query's boost).
    fn score(self, f: f32, pivot: f32, w: f32) -> f32 {
        match self {
            FeatureFunction::Linear => w * f,
            FeatureFunction::Log { scaling_factor } => (f64::from(w) * f64::from(scaling_factor + f).ln()) as f32,
            // 1 - k / (f + k), so as not to decrease with f in spite of
            // rounding
            FeatureFunction::Saturation { .. } => w * (1.0 - pivot / (f + pivot)),
            FeatureFunction::Sigmoid { pivot, exp } => {
                let pivot_pa = f64::from(pivot).powf(f64::from(exp));
                (f64::from(w) * (1.0 - pivot_pa / (f64::from(f).powf(f64::from(exp)) + pivot_pa))) as f32
            }
        }
    }
}

/// FeatureQuery.
#[derive(Debug)]
struct FeatureQuery {
    field: String,
    feature: Vec<u8>,
    function: FeatureFunction,
}

impl ReaderRewrite for FeatureQuery {
    /// The documents holding the feature with their decoded values, which
    /// the function scores with the boost as its weight. A saturation without a pivot first takes
    /// computePivotFeatureValue's: the decoded average term frequency of
    /// the feature over the reader (1 where no document has it).
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut states = Vec::new();
        let (mut doc_freq, mut total_term_freq) = (0i64, 0i64);
        for (i, leaf) in reader.leaves.iter_mut().enumerate() {
            let state = match leaf.seg.field_data(&self.field)? {
                Some(data) => data.terms.get(&self.feature).cloned(),
                None => None,
            };
            if let Some(state) = state {
                doc_freq += i64::from(state.doc_freq);
                total_term_freq += state.total_term_freq;
                states.push((i, state));
            }
        }
        let pivot = match self.function {
            FeatureFunction::Saturation { pivot: Some(p) } | FeatureFunction::Sigmoid { pivot: p, .. } => p,
            FeatureFunction::Saturation { pivot: None } if doc_freq == 0 => 1.0,
            FeatureFunction::Saturation { pivot: None } => decode_feature_value((total_term_freq as f64 / doc_freq as f64) as f32),
            _ => 0.0,
        };
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        for (i, state) in states {
            let leaf = &mut reader.leaves[i];
            let docs: Vec<(i32, f32)> = leaf
                .seg
                .postings(&self.field, &state)?
                .into_iter()
                .map(|(doc, freq)| (doc, decode_feature_value(freq as f32)))
                .collect();
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs);
            }
        }
        let scorer = FeatureScorer {
            field: self.field.clone(),
            feature: String::from_utf8_lossy(&self.feature).into_owned(),
            function: self.function,
            pivot,
        };
        Ok(Query::FunctionScore {
            query: Box::new(Query::DocScores(Arc::new(by_segment))),
            function: ScoreFunctionRef(Arc::new(scorer)),
        })
    }

    /// FeatureQuery.equals: the field, the feature and the function.
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other
            .as_any()
            .downcast_ref::<FeatureQuery>()
            .is_some_and(|o| o.field == self.field && o.feature == self.feature && o.function == self.function)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// FeatureQuery's weight once rewritten: the function (its pivot found)
/// over the documents' decoded feature values.
#[derive(Debug)]
struct FeatureScorer {
    field: String,
    feature: String,
    function: FeatureFunction,
    /// the saturation's or sigmoid's pivot
    pivot: f32,
}

impl FeatureScorer {
    /// FeatureFunction.toString (the saturation's pivot as rewritten)
    fn function_string(&self) -> String {
        match self.function {
            FeatureFunction::Linear => "LinearFunction".to_string(),
            FeatureFunction::Log { scaling_factor } => format!("LogFunction(scalingFactor={})", java_float(scaling_factor)),
            FeatureFunction::Saturation { .. } => format!("SaturationFunction(pivot={})", java_float(self.pivot)),
            FeatureFunction::Sigmoid { pivot, exp } => format!("SigmoidFunction(pivot={}, a={})", java_float(pivot), java_float(exp)),
        }
    }
}

impl ScoreFunction for FeatureScorer {
    fn queries(&self) -> Vec<Query> {
        Vec::new()
    }

    fn with_queries(&self, _queries: Vec<Query>) -> ScoreFunctionRef {
        ScoreFunctionRef(Arc::new(FeatureScorer { field: self.field.clone(), feature: self.feature.clone(), ..*self }))
    }

    /// the boost is the function's weight
    fn keeps_boost(&self) -> bool {
        true
    }

    /// a leaf: the feature's postings are its candidates
    fn weights_wrapped(&self) -> bool {
        false
    }

    fn score_leaf(
        &self,
        _seg: &mut SegmentHandle,
        matches: BTreeMap<i32, f32>,
        _query_docs: Vec<Vec<i32>>,
        boost: f32,
    ) -> Result<BTreeMap<i32, f32>, BoxErr> {
        Ok(matches.into_iter().map(|(d, value)| (d, self.function.score(value, self.pivot, boost))).collect())
    }

    /// FeatureQuery's Weight.explain: the function's explanation of the
    /// document's value
    fn explain_doc(
        &self,
        _seg: &mut SegmentHandle,
        _doc: i32,
        inner: Explanation,
        _query_docs: Vec<Vec<i32>>,
        _query_texts: Vec<String>,
        w: f32,
    ) -> Result<Explanation, BoxErr> {
        let s = match inner.value {
            crate::explain::ExplValue::Float(v) => v,
            _ => 0.0,
        };
        let score = self.function.score(s, self.pivot, w);
        let on = format!("on the {} field for the {} feature", self.field, self.feature);
        let weight = Explanation::float(w, "w, weight of this function", vec![]);
        let value = Explanation::float(s, "S, feature value", vec![]);
        let pivot = || Explanation::float(self.pivot, "k, pivot feature value that would give a score contribution equal to w/2", vec![]);
        Ok(match self.function {
            FeatureFunction::Linear => {
                Explanation::float(score, format!("Linear function {on}, computed as w * S from:"), vec![weight, value])
            }
            FeatureFunction::Log { scaling_factor } => Explanation::float(
                score,
                format!("Log function {on}, computed as w * log(a + S) from:"),
                vec![weight, Explanation::float(scaling_factor, "a, scaling factor", vec![]), value],
            ),
            FeatureFunction::Saturation { .. } => {
                Explanation::float(score, format!("Saturation function {on}, computed as w * S / (S + k) from:"), vec![weight, pivot(), value])
            }
            FeatureFunction::Sigmoid { exp, .. } => Explanation::float(
                score,
                format!("Sigmoid function {on}, computed as w * S^a / (S^a + k^a) from:"),
                vec![
                    weight,
                    pivot(),
                    Explanation::float(exp, "a, exponent, higher values make the function grow slower before k and faster after k", vec![]),
                    value,
                ],
            ),
        })
    }

    /// FeatureQuery.toString
    fn query_string(&self, _inner: &str) -> String {
        format!("FeatureQuery(field={}, feature={}, function={})", self.field, self.feature, self.function_string())
    }

    fn equals(&self, other: &dyn ScoreFunction) -> bool {
        other.as_any().downcast_ref::<FeatureScorer>().is_some_and(|o| {
            o.field == self.field && o.feature == self.feature && o.function == self.function && o.pivot == self.pivot
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_round_trip_through_the_term_frequency() {
        // the low 15 bits of the float are lost
        let w = 2.4097164f32;
        let freq = w.to_bits() >> 15;
        let back = decode_feature_value(freq as f32);
        // eight mantissa bits are left: within 1/256 of the weight, below it
        assert!(back <= w && (w - back) / w < 1.0 / 256.0);
        assert_eq!(back, 2.40625);
        assert_eq!(decode_feature_value(MAX_FREQ as f32 + 1.0), f32::MAX);
        assert!(new_linear_query("f", b"x", 0.0).is_err());
        assert!(matches!(new_linear_query("f", b"x", 1.0).unwrap(), Query::Custom(_)));
        assert!(matches!(new_linear_query("f", b"x", 2.0).unwrap(), Query::Boost { .. }));
    }

    #[test]
    fn functions_score_as_lucene_does() {
        let lin = FeatureFunction::Linear;
        assert_eq!(lin.score(2.5, 0.0, 1.0), 2.5);
        let log = FeatureFunction::Log { scaling_factor: 1.0 };
        // ln(1 + 3) in double, times the weight, rounded to float once
        assert_eq!(log.score(3.0, 0.0, 1.0), 4f64.ln() as f32);
        assert_eq!(log.score(3.0, 0.0, 2.5), (2.5 * 4f64.ln()) as f32);
        let sat = FeatureFunction::Saturation { pivot: Some(2.0) };
        assert_eq!(sat.score(2.0, 2.0, 1.0), 0.5);
        let sig = FeatureFunction::Sigmoid { pivot: 2.0, exp: 3.0 };
        assert_eq!(sig.score(2.0, 2.0, 1.0), 0.5);
        assert_eq!(new_log_query("f", b"x", 1.0, 0.5).unwrap_err(), "scalingFactor must be >= 1, got: 0.5");
        assert_eq!(new_saturation_query("f", b"x", 1.0, Some(0.0)).unwrap_err(), "pivot must be > 0, got: 0.0");
        assert_eq!(new_sigmoid_query("f", b"x", 1.0, 1.0, -1.0).unwrap_err(), "exp must be > 0, got: -1.0");
    }
}
