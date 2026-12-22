// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/document/FeatureField.java (MAX_FREQ,
//     decodeFeatureValue, LinearFunction, newLinearQuery, MAX_WEIGHT)
//   lucene/core/src/java/org/apache/lucene/document/FeatureQuery.java (createWeight's scorer:
//     a TermScorer over the feature's postings with the function's SimScorer)
//
// FeatureField keeps a feature's weight in its term frequency: the float's
// bits shifted right by 15. A linear feature query scores each document
// holding the feature with the weight times the decoded value.
//
// JVM artifact not carried over: the TermScorer and impacts machinery; the
// query is resolved against the reader into the documents' scores
// (Query::DocScores), which a boost multiplies as a BoostQuery would the
// function's weight.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::reader::{BoxErr, IndexReader};
use crate::search::{CustomQuery, Query, ReaderRewrite};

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

/// FeatureField.newLinearQuery: the weight must be in (0, MAX_WEIGHT]; a
/// weight other than 1 wraps the query in a BoostQuery.
pub fn new_linear_query(field: &str, feature: &[u8], weight: f32) -> Result<Query, String> {
    // (a NaN weight passes, as in Java)
    if weight <= 0.0 || weight > MAX_WEIGHT {
        return Err(format!("weight must be in (0, 64.0], got: {weight:?}"));
    }
    let q = Query::Custom(CustomQuery(Arc::new(LinearFeatureQuery { field: field.to_string(), feature: feature.to_vec() })));
    Ok(if weight != 1.0 { Query::Boost { query: Box::new(q), boost: weight } } else { q })
}

/// FeatureQuery with the LinearFunction.
#[derive(Debug)]
struct LinearFeatureQuery {
    field: String,
    feature: Vec<u8>,
}

impl ReaderRewrite for LinearFeatureQuery {
    /// The documents holding the feature, each scoring its decoded value
    /// (LinearFunction's scorer with the weight 1; an enclosing boost
    /// multiplies it).
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        for leaf in reader.leaves.iter_mut() {
            let state = match leaf.seg.field_data(&self.field)? {
                Some(data) => data.terms.get(&self.feature).cloned(),
                None => None,
            };
            let Some(state) = state else { continue };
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
        Ok(Query::DocScores(Arc::new(by_segment)))
    }

    /// FeatureQuery.equals: the field, the feature and the function.
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<LinearFeatureQuery>().is_some_and(|o| o.field == self.field && o.feature == self.feature)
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
}
