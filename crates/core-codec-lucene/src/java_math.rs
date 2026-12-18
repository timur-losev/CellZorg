// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (reproduces the specified results of java.lang.Math
// functions whose edge cases differ from Rust's: rounding ties, NaN and
// signed zeros). Lucene's quantizers call them, and their results land in
// index files.

/// Math.round(float): the closest int, ties rounded towards positive
/// infinity; NaN gives 0, values beyond the int range saturate.
pub fn round_f32(a: f32) -> i32 {
    // a + 0.5 is exact in a double for every float, so its floor is the
    // mathematically exact floor(a + 1/2)
    ((a as f64) + 0.5).floor() as i32
}

/// Math.round(double): the closest long, ties rounded towards positive
/// infinity; NaN gives 0, values beyond the long range saturate.
pub fn round_f64(a: f64) -> i64 {
    if a.is_nan() {
        return 0;
    }
    // floor(a + 1/2) without the rounding of the sum: a - floor(a) is exact
    let f = a.floor();
    let r = if a - f >= 0.5 { f + 1.0 } else { f };
    r as i64
}

/// Math.max(double, double): NaN if either is NaN; -0.0 below +0.0.
pub fn max_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Math.min(double, double): NaN if either is NaN; -0.0 below +0.0.
pub fn min_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Math.max(float, float)
pub fn max_f32(a: f32, b: f32) -> f32 {
    max_f64(a as f64, b as f64) as f32
}

/// Math.min(float, float)
pub fn min_f32(a: f32, b: f32) -> f32 {
    min_f64(a as f64, b as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_ties_and_edges() {
        assert_eq!(round_f32(0.5), 1);
        assert_eq!(round_f32(-0.5), 0);
        assert_eq!(round_f32(-1.5), -1);
        assert_eq!(round_f32(0.49999997), 0);
        assert_eq!(round_f32(f32::NAN), 0);
        assert_eq!(round_f32(1e20), i32::MAX);
        assert_eq!(round_f64(0.49999999999999994), 0);
        assert_eq!(round_f64(2.5), 3);
        assert_eq!(round_f64(-2.5), -2);
        assert_eq!(round_f64(f64::NAN), 0);
    }

    #[test]
    fn signed_zeros_and_nan() {
        assert!(max_f64(-0.0, 0.0).is_sign_positive());
        assert!(max_f64(0.0, -0.0).is_sign_positive());
        assert!(min_f64(0.0, -0.0).is_sign_negative());
        assert!(min_f64(-0.0, 0.0).is_sign_negative());
        assert!(max_f64(f64::NAN, 1.0).is_nan());
        assert!(min_f32(1.0, f32::NAN).is_nan());
    }
}
