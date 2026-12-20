// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/document/LongRange.java (verifyAndEncode)
//   lucene/core/src/java/org/apache/lucene/document/IntRange.java (verifyAndEncode)
//   lucene/core/src/java/org/apache/lucene/document/FloatRange.java (verifyAndEncode)
//   lucene/core/src/java/org/apache/lucene/document/DoubleRange.java (verifyAndEncode)
//   lucene/core/src/java/org/apache/lucene/document/InetAddressRange.java (encode)
//   lucene/core/src/java/org/apache/lucene/document/RangeFieldQuery.java (QueryType.matches)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The range fields of one dimension: a point of two dimensions, the range's
// minimum then its maximum, each in the sortable byte encoding of its type
// (4 bytes for ints and floats, 8 for longs and doubles, 16 for addresses).
// A RangeFieldQuery holds its own range packed the same way and matches a
// document when one of its ranges stands in the query's relation to it.
//
// The query here is matched value by value over a segment's points (see
// search.rs); the BKD cell relations Lucene uses to skip cells decide only
// which cells are visited, never which documents match.

use crate::segment_writer::{double_to_sortable_long, float_to_sortable_int, int_to_sortable_bytes, long_to_sortable_bytes};

/// RangeFieldQuery.QueryType (CROSSES is not reachable from Elasticsearch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeRelation {
    Intersects,
    Within,
    Contains,
}

impl RangeRelation {
    /// QueryType.name()
    pub fn name(self) -> &'static str {
        match self {
            RangeRelation::Intersects => "INTERSECTS",
            RangeRelation::Within => "WITHIN",
            RangeRelation::Contains => "CONTAINS",
        }
    }
}

fn pack(min: &[u8], max: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(min.len() * 2);
    out.extend_from_slice(min);
    out.extend_from_slice(max);
    out
}

/// LongRange.verifyAndEncode of one dimension.
pub fn encode_long_range(min: i64, max: i64) -> Result<Vec<u8>, String> {
    if min > max {
        return Err(format!("min value ({min}) is greater than max value ({max})"));
    }
    Ok(pack(&long_to_sortable_bytes(min), &long_to_sortable_bytes(max)))
}

/// IntRange.verifyAndEncode of one dimension.
pub fn encode_int_range(min: i32, max: i32) -> Result<Vec<u8>, String> {
    if min > max {
        return Err(format!("min value ({min}) is greater than max value ({max})"));
    }
    Ok(pack(&int_to_sortable_bytes(min), &int_to_sortable_bytes(max)))
}

/// FloatRange.verifyAndEncode of one dimension; `java` prints a float as
/// Float.toString does.
pub fn encode_float_range(min: f32, max: f32, java: impl Fn(f32) -> String) -> Result<Vec<u8>, String> {
    if min.is_nan() {
        return Err("invalid min value (NaN) in FloatRange".into());
    }
    if max.is_nan() {
        return Err("invalid max value (NaN) in FloatRange".into());
    }
    if min > max {
        return Err(format!("min value ({}) is greater than max value ({})", java(min), java(max)));
    }
    Ok(pack(&int_to_sortable_bytes(float_to_sortable_int(min)), &int_to_sortable_bytes(float_to_sortable_int(max))))
}

/// DoubleRange.verifyAndEncode of one dimension; `java` prints a double
/// as Double.toString does.
pub fn encode_double_range(min: f64, max: f64, java: impl Fn(f64) -> String) -> Result<Vec<u8>, String> {
    if min.is_nan() {
        return Err("invalid min value (NaN) in DoubleRange".into());
    }
    if max.is_nan() {
        return Err("invalid max value (NaN) in DoubleRange".into());
    }
    if min > max {
        return Err(format!("min value ({}) is greater than max value ({})", java(min), java(max)));
    }
    Ok(pack(&long_to_sortable_bytes(double_to_sortable_long(min)), &long_to_sortable_bytes(double_to_sortable_long(max))))
}

/// InetAddressRange.encode: the two addresses in InetAddressPoint's
/// 16-byte encoding.
pub fn encode_inet_range(min: &[u8; 16], max: &[u8; 16]) -> Result<Vec<u8>, String> {
    if min > max {
        return Err("min value cannot be greater than max value for InetAddressRange field".into());
    }
    Ok(pack(min, max))
}

/// QueryType.matches over the one dimension: `query` and `value` are both
/// a packed [min, max] of equal widths, compared as unsigned bytes.
pub fn range_matches(relation: RangeRelation, query: &[u8], value: &[u8]) -> bool {
    let w = query.len() / 2;
    let (q_min, q_max) = query.split_at(w);
    let (v_min, v_max) = value.split_at(w);
    match relation {
        RangeRelation::Intersects => q_max >= v_min && q_min <= v_max,
        RangeRelation::Within => q_min <= v_min && q_max >= v_max,
        RangeRelation::Contains => q_min >= v_min && q_max <= v_max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_encode_and_relate() {
        let doc = encode_long_range(-5, 10).unwrap();
        assert_eq!(doc.len(), 16);
        let q = |lo, hi| encode_long_range(lo, hi).unwrap();
        assert!(range_matches(RangeRelation::Intersects, &q(10, 20), &doc));
        assert!(!range_matches(RangeRelation::Intersects, &q(11, 20), &doc));
        assert!(range_matches(RangeRelation::Within, &q(-5, 10), &doc));
        assert!(!range_matches(RangeRelation::Within, &q(-4, 10), &doc));
        assert!(range_matches(RangeRelation::Contains, &q(0, 3), &doc));
        assert!(!range_matches(RangeRelation::Contains, &q(0, 11), &doc));
        assert_eq!(encode_int_range(3, 2).unwrap_err(), "min value (3) is greater than max value (2)");
        assert_eq!(encode_float_range(f32::NAN, 1.0, |f| f.to_string()).unwrap_err(), "invalid min value (NaN) in FloatRange");
        let lo = [0u8; 16];
        let mut hi = [0u8; 16];
        hi[15] = 1;
        assert!(encode_inet_range(&hi, &lo).is_err());
        assert_eq!(encode_inet_range(&lo, &hi).unwrap().len(), 32);
    }
}
