// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/sandbox/src/java/org/apache/lucene/sandbox/document/HalfFloatPoint.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// IEEE 754 binary16 conversions as HalfFloatPoint performs them: floats
// round to the nearest half float (ties to even), denormal floats become
// zero, values beyond the half-float range become infinities; the
// order-preserving short encoding points and doc values store.

/// HalfFloatPoint.BYTES
pub const BYTES: usize = 2;

/// halfFloatToSortableShort
pub fn half_float_to_sortable_short(v: f32) -> i16 {
    sortable_short_bits(half_float_to_short_bits(v))
}

/// sortableShortToHalfFloat
pub fn sortable_short_to_half_float(bits: i16) -> f32 {
    short_bits_to_half_float(sortable_short_bits(bits))
}

/// The half float closest to `v` (sortableShortToHalfFloat of its encoding).
pub fn round_to_half_float(v: f32) -> f32 {
    sortable_short_to_half_float(half_float_to_sortable_short(v))
}

fn sortable_short_bits(s: i16) -> i16 {
    s ^ ((s >> 15) & 0x7fff)
}

fn half_float_to_short_bits(v: f32) -> i16 {
    // Float.floatToIntBits: one canonical NaN
    let float_bits = if v.is_nan() { 0x7fc0_0000u32 } else { v.to_bits() };
    let sign = (float_bits >> 31) as i32;
    let mut exp = ((float_bits >> 23) & 0xff) as i32;
    let mut mantissa = (float_bits & 0x7f_ffff) as i32;
    if exp == 0xff {
        // NaN and infinities are kept
        exp = 0x1f;
        mantissa = ((mantissa as u32) >> (23 - 10)) as i32;
    } else if exp == 0x00 {
        // even the largest denormal float is below the smallest half float
        mantissa = 0;
    } else {
        exp = exp - 127 + 15;
        if exp >= 0x1f {
            // too large: infinity
            exp = 0x1f;
            mantissa = 0;
        } else if exp <= 0 {
            // a denormal half float
            let shift = 23 - 10 - exp + 1;
            if shift >= 32 {
                exp = 0;
                mantissa = 0;
            } else {
                mantissa |= 0x80_0000; // the implicit bit
                mantissa = round_shift(mantissa, shift as u32);
                exp = ((mantissa as u32) >> 10) as i32;
                mantissa &= 0x3ff;
            }
        } else {
            mantissa = round_shift((exp << 23) | mantissa, 23 - 10);
            exp = ((mantissa as u32) >> 10) as i32;
            mantissa &= 0x3ff;
        }
    }
    ((sign << 15) | (exp << 10) | mantissa) as i16
}

/// roundShift: divide by 2^shift rounding to the closest int, ties to even.
fn round_shift(i: i32, shift: u32) -> i32 {
    let mut i = i.wrapping_add(1 << (shift - 1));
    i -= ((i as u32) >> shift) as i32 & 1;
    ((i as u32) >> shift) as i32
}

fn short_bits_to_half_float(s: i16) -> f32 {
    // Java widens the short with its sign; only the low bits are used
    let s = s as i32;
    let sign = ((s as u32) >> 15) & 1;
    let mut exp = (((s as u32) >> 10) & 0x1f) as i32;
    let mut mantissa = s & 0x3ff;
    if exp == 0x1f {
        exp = 0xff;
        mantissa <<= 23 - 10;
    } else if mantissa == 0 && exp == 0 {
        // zero
    } else {
        if exp == 0 {
            // a denormal half float is a normal float
            let shift = (mantissa as u32).leading_zeros() as i32 - (32 - 11);
            mantissa = (mantissa << shift) & 0x3ff;
            exp = exp - shift + 1;
        }
        exp = exp + 127 - 15;
        mantissa <<= 23 - 10;
    }
    f32::from_bits((sign << 31) | ((exp as u32) << 23) | mantissa as u32)
}

/// encodeDimension: the sortable short, sign bit flipped, big-endian.
pub fn encode_dimension(v: f32) -> [u8; BYTES] {
    ((half_float_to_sortable_short(v) as u16) ^ 0x8000).to_be_bytes()
}

/// decodeDimension
pub fn decode_dimension(b: &[u8]) -> f32 {
    let x = u16::from_be_bytes([b[0], b[1]]) ^ 0x8000;
    sortable_short_to_half_float(x as i16)
}

/// nextUp: the first half float above `v`.
pub fn next_up(v: f32) -> f32 {
    if v.is_nan() || v == f32::INFINITY {
        return v;
    }
    let s = half_float_to_sortable_short(v);
    let mut r = sortable_short_to_half_float(s);
    if r <= v {
        r = sortable_short_to_half_float(s.wrapping_add(1));
    }
    r
}

/// nextDown: the first half float below `v`.
pub fn next_down(v: f32) -> f32 {
    if v.is_nan() || v == f32::NEG_INFINITY {
        return v;
    }
    let s = half_float_to_sortable_short(v);
    let mut r = sortable_short_to_half_float(s);
    if r >= v {
        r = sortable_short_to_half_float(s.wrapping_sub(1));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_like_half_float_point() {
        assert_eq!(round_to_half_float(1.0), 1.0);
        assert_eq!(round_to_half_float(1.1), 1.099_609_4);
        assert_eq!(round_to_half_float(65504.0), 65504.0);
        assert_eq!(round_to_half_float(65520.0), f32::INFINITY); // rounds up past the largest half float
        assert_eq!(round_to_half_float(-0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(round_to_half_float(5.960_464_5e-8), 5.960_464_5e-8); // the smallest denormal
        assert_eq!(round_to_half_float(1e-10), 0.0);
        assert!(round_to_half_float(f32::NAN).is_nan());
        // order is kept
        let vs = [-65504.0f32, -1.5, -0.0, 0.0, 1e-5, 0.5, 2.0, 65504.0];
        let enc: Vec<[u8; 2]> = vs.iter().map(|v| encode_dimension(*v)).collect();
        assert!(enc.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(decode_dimension(&encode_dimension(2.0)), 2.0);
        assert_eq!(next_up(1.0), 1.000_976_6);
        assert_eq!(next_down(1.0), 0.999_511_7);
    }
}
