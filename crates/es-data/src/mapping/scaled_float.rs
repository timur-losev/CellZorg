// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (Builder: scaling_factor and its validator, null_value, coerce, ignore_malformed; encode;
//     adjustSourceValue; decodeForSyntheticSource)
//     ScaledFloatFieldType.scale (BigDecimal of the printed doubles)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java (nodeDoubleValue)
//
// The `scaled_float` field type (mapper-extras): a double multiplied by the
// field's scaling factor and rounded to the closest long (Math.round), which
// is indexed, kept in doc values and stored as a `long` field is. Its
// parameters beyond a number's: `scaling_factor` (required; a positive
// finite double, not updateable) and a double `null_value`.

/// ScaledFloatFieldMapper.CONTENT_TYPE
pub const SCALED_FLOAT: &str = "scaled_float";

/// The parameters of a scaled_float field beyond the common ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaledFloat {
    pub scaling_factor: f64,
    pub null_value: Option<f64>,
    pub coerce: bool,
    pub ignore_malformed: bool,
}

/// Math.round(double): the closest long, ties towards positive infinity;
/// NaN is 0, and values beyond the long range saturate.
pub fn java_math_round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let floor = x.floor();
    // x - floor(x) is exact for every double
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded as i64
}

/// Math.ulp(double): the distance to the next double away from zero.
pub fn java_ulp(x: f64) -> f64 {
    let a = x.abs();
    if a.is_nan() {
        return f64::NAN;
    }
    if a.is_infinite() {
        return f64::INFINITY;
    }
    if a == f64::MAX {
        return 2f64.powi(971);
    }
    f64::from_bits(a.to_bits() + 1) - a
}

/// ScaledFloatFieldMapper.encode: Math.round(value * scalingFactor)
pub fn encode(value: f64, scaling_factor: f64) -> i64 {
    java_math_round(value * scaling_factor)
}

/// ScaledFloatFieldType.scale on a query value's double: the exact product
/// of the decimals Double.toString prints for the value and the scaling
/// factor (new BigDecimal(Double.toString(value)).multiply(BigDecimal
/// .valueOf(scalingFactor))), rounded once to a double (doubleValue), so
/// that 79.99 at a factor of 100 is 7999 rather than 7998.999999999999. A
/// value that is not finite fails as BigDecimal(String) does
/// (NumberFormatException's message).
pub fn scale(value: f64, scaling_factor: f64) -> Result<f64, String> {
    use crate::java_fmt::{java_double, JavaDecimal};
    let a = JavaDecimal::parse(&java_double(value))?;
    let b = JavaDecimal::parse(&java_double(scaling_factor))?;
    let digits = |d: &JavaDecimal| -> u128 { d.digits.iter().fold(0u128, |acc, c| acc * 10 + u128::from(c - b'0')) };
    // at most 18 digits each (Double.toString's): the product fits
    let product = digits(&a) * digits(&b);
    if product == 0 {
        return Ok(0.0);
    }
    let sign = if a.negative != b.negative { "-" } else { "" };
    // the closest double to the exact decimal
    format!("{sign}{product}e{}", a.exponent + b.exponent).parse::<f64>().map_err(|e| e.to_string())
}

/// ScaledFloatFieldType.adjustSourceValue: a source value with the
/// precision its doc value keeps.
pub fn adjust_source_value(value: f64, scaling_factor: f64) -> f64 {
    java_math_round(value * scaling_factor) as f64 / scaling_factor
}

/// ScaledFloatFieldMapper.decodeForSyntheticSource: the double whose
/// encoding is the scaled value again, the largest finite double for one
/// that would overflow.
pub fn decode_for_synthetic_source(scaled: i64, scaling_factor: f64) -> f64 {
    let mut v = scaled as f64 / scaling_factor;
    if v.is_infinite() {
        return if v > 0.0 { f64::MAX } else { -f64::MAX };
    }
    let reencoded = java_math_round(v * scaling_factor);
    if reencoded != scaled {
        if reencoded > scaled {
            v -= java_ulp(v);
        } else {
            v += java_ulp(v);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_round_ties_up_and_saturates() {
        assert_eq!(java_math_round(2.5), 3);
        assert_eq!(java_math_round(-2.5), -2);
        assert_eq!(java_math_round(0.49999999999999994), 0);
        assert_eq!(java_math_round(f64::NAN), 0);
        assert_eq!(java_math_round(1e300), i64::MAX);
        assert_eq!(java_math_round(-1e300), i64::MIN);
    }

    #[test]
    fn encodes_and_decodes() {
        assert_eq!(encode(79.99, 100.0), 7999);
        assert_eq!(adjust_source_value(1.237, 100.0), 1.24);
        assert_eq!(decode_for_synthetic_source(7999, 100.0), 79.99);
        // a round trip keeps the encoded value
        for scaled in [i64::MAX, i64::MIN, 123456789, -3] {
            for factor in [0.1, 3.0, 100.0, 1e-3] {
                let v = decode_for_synthetic_source(scaled, factor);
                assert_eq!(encode(v, factor), scaled, "{scaled} {factor}");
            }
        }
        assert_eq!(java_ulp(1.0), f64::EPSILON);
    }

    #[test]
    fn scales_through_the_printed_decimals() {
        // 79.99 * 100.0 is 7998.999999999999 as doubles
        assert_eq!(scale(79.99, 100.0), Ok(7999.0));
        assert_eq!(scale(-1.5, 0.1), Ok(-0.15));
        assert_eq!(scale(-0.0, 10.0), Ok(0.0));
        assert_eq!(scale(1e300, 1e10), Ok(f64::INFINITY));
        assert!(scale(f64::NAN, 10.0).unwrap_err().starts_with("Character N is neither"));
    }
}
