// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/SloppyMath.java
//     (haversinMeters, haversinSortKey, cos, asin, sin and their tables)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// SloppyMath's own notice for the part derived from fdlibm, preserved as
// it asks:
//   asin() derived from fdlibm: http://www.netlib.org/fdlibm/e_asin.c (public domain):
//   Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//   Developed at SunSoft, a Sun Microsystems, Inc. business.
//   Permission to use, copy, modify, and distribute this
//   software is freely granted, provided that this notice
//   is preserved.
//
// Math functions that trade accuracy for speed. Their results are a
// contract, not an optimization: distances computed here become scores
// (distance_feature) and sort values in responses, so the table
// interpolation is reproduced exactly. The tables are filled once, as
// the Java class's static initializer fills them; StrictMath.sin, cos
// and asin of the initializer are Rust's f64 functions, which agree with
// fdlibm's to within an ulp.

use std::sync::OnceLock;

/// Earth's mean radius in meters (TO_METERS).
const TO_METERS: f64 = 6_371_008.7714;

const ONE_DIV_F2: f64 = 1.0 / 2.0;
const ONE_DIV_F3: f64 = 1.0 / 6.0;
const ONE_DIV_F4: f64 = 1.0 / 24.0;

// the first 33 bits of pi/2, and pi/2 minus them
const PIO2_HI: f64 = f64::from_bits(0x3FF921FB54400000);
const PIO2_LO: f64 = f64::from_bits(0x3DD0B4611A626331);
const TWOPI_HI: f64 = 4.0 * PIO2_HI;
const TWOPI_LO: f64 = 4.0 * PIO2_LO;
const SIN_COS_TABS_SIZE: usize = (1 << 11) + 1;
const SIN_COS_DELTA_HI: f64 = TWOPI_HI / (SIN_COS_TABS_SIZE - 1) as f64;
const SIN_COS_DELTA_LO: f64 = TWOPI_LO / (SIN_COS_TABS_SIZE - 1) as f64;
const SIN_COS_INDEXER: f64 = 1.0 / (SIN_COS_DELTA_HI + SIN_COS_DELTA_LO);
/// The largest angle reduced by the int index modulo; larger ones take
/// Math.cos.
const SIN_COS_MAX_VALUE_FOR_INT_MODULO: f64 = ((i32::MAX >> 9) as f64 / SIN_COS_INDEXER) * 0.99;

const ASIN_TABS_SIZE: usize = (1 << 13) + 1;

const ASIN_PIO2_HI: f64 = f64::from_bits(0x3FF921FB54442D18);
const ASIN_PIO2_LO: f64 = f64::from_bits(0x3C91A62633145C07);
const ASIN_PS0: f64 = f64::from_bits(0x3fc5555555555555);
const ASIN_PS1: f64 = f64::from_bits(0xbfd4d61203eb6f7d);
const ASIN_PS2: f64 = f64::from_bits(0x3fc9c1550e884455);
const ASIN_PS3: f64 = f64::from_bits(0xbfa48228b5688f3b);
const ASIN_PS4: f64 = f64::from_bits(0x3f49efe07501b288);
const ASIN_PS5: f64 = f64::from_bits(0x3f023de10dfdf709);
const ASIN_QS1: f64 = f64::from_bits(0xc0033a271c8a2d4b);
const ASIN_QS2: f64 = f64::from_bits(0x40002ae59c598ac8);
const ASIN_QS3: f64 = f64::from_bits(0xbfe6066c1b8d0159);
const ASIN_QS4: f64 = f64::from_bits(0x3fb3b8c5b12e9282);

struct Tables {
    sin: Vec<f64>,
    cos: Vec<f64>,
    /// sin(73 degrees): above it asin takes the fdlibm formula
    asin_max_value_for_tabs: f64,
    asin_delta: f64,
    asin_indexer: f64,
    asin: Vec<f64>,
    asin_der1_div_f1: Vec<f64>,
    asin_der2_div_f2: Vec<f64>,
    asin_der3_div_f3: Vec<f64>,
    asin_der4_div_f4: Vec<f64>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let pi_index = (SIN_COS_TABS_SIZE - 1) / 2;
        let pi_mul_2_index = 2 * pi_index;
        let pi_mul_0_5_index = pi_index / 2;
        let pi_mul_1_5_index = 3 * pi_index / 2;
        let mut sin = Vec::with_capacity(SIN_COS_TABS_SIZE);
        let mut cos = Vec::with_capacity(SIN_COS_TABS_SIZE);
        for i in 0..SIN_COS_TABS_SIZE {
            // angle: in [0, 2*PI]
            let angle = i as f64 * SIN_COS_DELTA_HI + i as f64 * SIN_COS_DELTA_LO;
            let mut sin_angle = angle.sin();
            let mut cos_angle = angle.cos();
            // a null sine or cosine is exactly zero, not an epsilon
            if i == pi_index || i == pi_mul_2_index {
                sin_angle = 0.0;
            } else if i == pi_mul_0_5_index || i == pi_mul_1_5_index {
                cos_angle = 0.0;
            }
            sin.push(sin_angle);
            cos.push(cos_angle);
        }
        let asin_max_value_for_tabs = 73.0f64.to_radians().sin();
        let asin_delta = asin_max_value_for_tabs / (ASIN_TABS_SIZE - 1) as f64;
        let mut t = Tables {
            sin,
            cos,
            asin_max_value_for_tabs,
            asin_delta,
            asin_indexer: 1.0 / asin_delta,
            asin: Vec::with_capacity(ASIN_TABS_SIZE),
            asin_der1_div_f1: Vec::with_capacity(ASIN_TABS_SIZE),
            asin_der2_div_f2: Vec::with_capacity(ASIN_TABS_SIZE),
            asin_der3_div_f3: Vec::with_capacity(ASIN_TABS_SIZE),
            asin_der4_div_f4: Vec::with_capacity(ASIN_TABS_SIZE),
        };
        for i in 0..ASIN_TABS_SIZE {
            // x: in [0, ASIN_MAX_VALUE_FOR_TABS]
            let x = i as f64 * asin_delta;
            t.asin.push(x.asin());
            let one_minus_x_sq_inv = 1.0 / (1.0 - x * x);
            let inv0_5 = one_minus_x_sq_inv.sqrt();
            let inv1_5 = inv0_5 * one_minus_x_sq_inv;
            let inv2_5 = inv1_5 * one_minus_x_sq_inv;
            let inv3_5 = inv2_5 * one_minus_x_sq_inv;
            t.asin_der1_div_f1.push(inv0_5);
            t.asin_der2_div_f2.push((x * inv1_5) * ONE_DIV_F2);
            t.asin_der3_div_f3.push(((1.0 + 2.0 * x * x) * inv2_5) * ONE_DIV_F3);
            t.asin_der4_div_f4.push(((5.0 + 2.0 * x * (2.0 + x * (5.0 - 2.0 * x))) * inv3_5) * ONE_DIV_F4);
        }
        t
    })
}

/// SloppyMath.haversinMeters(lat1, lon1, lat2, lon2): the haversine
/// distance in meters between two points in decimal degrees.
pub fn haversin_meters(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    haversin_meters_of_sort_key(haversin_sort_key(lat1, lon1, lat2, lon2))
}

/// SloppyMath.haversinMeters(sortKey): the distance of a sort key.
pub fn haversin_meters_of_sort_key(sort_key: f64) -> f64 {
    // Math.min(1, x): x is never NaN here but for a NaN key, which
    // Math.min propagates as f64::min would not
    let x = (sort_key * 0.5).sqrt();
    TO_METERS * 2.0 * asin(if x.is_nan() { x } else { x.min(1.0) })
}

/// SloppyMath.haversinSortKey: a key that compares as the distance does,
/// with the low three bits of its mantissa cleared so that rounding
/// later creates no ties.
pub fn haversin_sort_key(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let x1 = lat1.to_radians();
    let x2 = lat2.to_radians();
    let h1 = 1.0 - cos(x1 - x2);
    let h2 = 1.0 - cos((lon1 - lon2).to_radians());
    let h = h1 + cos(x1) * cos(x2) * h2;
    f64::from_bits(h.to_bits() & 0xFFFF_FFFF_FFFF_FFF8)
}

/// SloppyMath.cos: the cosine from the tables and a Taylor expansion
/// around the nearest entry; NaN for NaN or an infinity.
pub fn cos(a: f64) -> f64 {
    let a = if a < 0.0 { -a } else { a };
    if a > SIN_COS_MAX_VALUE_FOR_INT_MODULO {
        return a.cos();
    }
    let t = tables();
    // index: possibly outside the tables' range (a NaN casts to 0, and
    // the delta stays NaN)
    let mut index = (a * SIN_COS_INDEXER + 0.5) as i32;
    let delta = (a - index as f64 * SIN_COS_DELTA_HI) - index as f64 * SIN_COS_DELTA_LO;
    // the last entry equals the first, so the modulo ignores it
    index &= (SIN_COS_TABS_SIZE - 2) as i32;
    let index_cos = t.cos[index as usize];
    let index_sin = t.sin[index as usize];
    index_cos + delta * (-index_sin + delta * (-index_cos * ONE_DIV_F2 + delta * (index_sin * ONE_DIV_F3 + delta * index_cos * ONE_DIV_F4)))
}

/// SloppyMath.sin: cos(a - pi/2).
pub fn sin(a: f64) -> f64 {
    cos(a - std::f64::consts::PI / 2.0)
}

/// SloppyMath.asin: tables up to sin(73 degrees), fdlibm's formula above;
/// NaN for NaN or a magnitude above 1.
pub fn asin(a: f64) -> f64 {
    let (a, negate) = if a < 0.0 { (-a, true) } else { (a, false) };
    let t = tables();
    let result = if a <= t.asin_max_value_for_tabs {
        let index = (a * t.asin_indexer + 0.5) as usize;
        let delta = a - index as f64 * t.asin_delta;
        t.asin[index]
            + delta
                * (t.asin_der1_div_f1[index]
                    + delta * (t.asin_der2_div_f2[index] + delta * (t.asin_der3_div_f3[index] + delta * t.asin_der4_div_f4[index])))
    } else if a < 1.0 {
        let t = (1.0 - a) * 0.5;
        let p = t * (ASIN_PS0 + t * (ASIN_PS1 + t * (ASIN_PS2 + t * (ASIN_PS3 + t * (ASIN_PS4 + t * ASIN_PS5)))));
        let q = 1.0 + t * (ASIN_QS1 + t * (ASIN_QS2 + t * (ASIN_QS3 + t * ASIN_QS4)));
        let s = t.sqrt();
        let z = s + s * (p / q);
        ASIN_PIO2_HI - ((z + z) - ASIN_PIO2_LO)
    } else if a == 1.0 {
        std::f64::consts::PI / 2.0
    } else {
        return f64::NAN;
    };
    if negate {
        -result
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sloppy_functions_stay_close_to_the_exact_ones() {
        for i in -1000..=1000 {
            let a = i as f64 * 0.01;
            assert!((cos(a) - a.cos()).abs() < 1e-14, "{a}");
            assert!((sin(a) - a.sin()).abs() < 1e-12, "{a}");
            let x = i as f64 / 1000.0;
            assert!((asin(x) - x.asin()).abs() < 1e-7, "{x}");
        }
        assert!(cos(f64::NAN).is_nan() && cos(f64::INFINITY).is_nan());
        assert!(asin(1.5).is_nan() && asin(f64::NAN).is_nan());
        assert_eq!(asin(-1.0), -std::f64::consts::PI / 2.0);
    }

    #[test]
    fn haversine_distances() {
        // Lucene's TestSloppyMath.testHaversin
        assert!(haversin_meters(1.0, 1.0, 1.0, f64::NAN).is_nan());
        assert!(haversin_meters(f64::NAN, 1.0, 1.0, 1.0).is_nan());
        for (lat1, lon1, lat2, lon2) in [(0.0, -180.0, 0.0, 180.0), (90.0, -180.0, 90.0, 180.0), (90.0, 180.0, 90.0, 180.0)] {
            assert_eq!(haversin_meters(lat1, lon1, lat2, lon2), 0.0);
        }
        assert_eq!(haversin_meters(0.0, 0.0, 0.0, 180.0), 6_371_008.7714 * std::f64::consts::PI);
        let from = (40.7143528, -74.0059731);
        for (lat, lon, meters) in [
            (40.759011, -73.9844722, 5_285.89),
            (40.718266, -74.007819, 462.10),
            (40.7051157, -74.0088305, 1_054.98),
            (40.7247222, -74.0, 1_258.12),
            (40.731033, -73.9962255, 2_028.52),
            (40.65, -73.95, 8_572.11),
        ] {
            assert!((haversin_meters(from.0, from.1, lat, lon) - meters).abs() <= 0.01, "{lat} {lon}");
        }
        assert!((haversin_meters(from.0 + 720.0, from.1 - 1080.0, 40.65 - 360.0, -73.95) - 8_572.1137).abs() <= 0.01);
        // a sort key orders as its distance
        let near = haversin_sort_key(41.12, -71.35, 41.12, -71.34);
        let far = haversin_sort_key(41.12, -71.35, 41.14, -71.34);
        assert!(near < far);
        assert_eq!(haversin_meters_of_sort_key(near), haversin_meters(41.12, -71.35, 41.12, -71.34));
    }
}
