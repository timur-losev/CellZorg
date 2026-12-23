// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 libs/core/src/main/java/org/elasticsearch/core/FastMath.java
// Origin license: Apache-2.0 (the file's own header; notices preserved below and in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The file's notices, preserved as they ask:
//   Copyright 2012 Jeff Hain
//   Licensed under the Apache License, Version 2.0 (the "License"); you may
//   not use this file except in compliance with the License. You may obtain
//   a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
//   Unless required by applicable law or agreed to in writing, software
//   distributed under the License is distributed on an "AS IS" BASIS,
//   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
//   See the License for the specific language governing permissions and
//   limitations under the License.
//
//   Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//   Developed at SunSoft, a Sun Microsystems, Inc. business.
//   Permission to use, copy, modify, and distribute this
//   software is freely granted, provided that this notice
//   is preserved.
//
// The approximations Elasticsearch's ESSloppyMath delegates to: sinh,
// atan and log (the functions the geotile grid's tile arithmetic uses).
// Their results decide which tile a point falls in, so the tables and the
// interpolation are reproduced exactly. The tables are filled once, as
// the Java class's static initializer fills them; StrictMath.atan, log,
// tan and pow of the initializer, and Math.expm1 and exp, are Rust's f64
// functions, which agree with fdlibm's to within an ulp.

use std::sync::OnceLock;

const ONE_DIV_F2: f64 = 1.0 / 2.0;
const ONE_DIV_F3: f64 = 1.0 / 6.0;
const ONE_DIV_F4: f64 = 1.0 / 24.0;
const MAX_DOUBLE_EXPONENT: i32 = 1023;
const MIN_DOUBLE_EXPONENT: i32 = -1074;
/// ATAN_TABS_SIZE: `1 << 12 + 1` is 1 << 13 in Java
const ATAN_TABS_SIZE: usize = 1 << 13;
const LOG_BITS: u32 = 12;
const LOG_TAB_SIZE: usize = 1 << LOG_BITS;

const ATAN_HI3: u64 = 0x3ff921fb54442d18;
const ATAN_LO3: u64 = 0x3c91a62633145c07;
const ATAN_AT: [u64; 11] = [
    0x3fd555555555550d,
    0xbfc999999998ebc4,
    0x3fc24924920083ff,
    0xbfbc71c6fe231671,
    0x3fb745cdc54c206e,
    0xbfb3b0f2af749a6d,
    0x3fb10d66a0d03d51,
    0xbfadde2d52defd9a,
    0x3fa97b4b24760deb,
    0xbfa2b4442c6a6c2f,
    0x3f90ad3ae322da11,
];

struct Tables {
    atan_max_value_for_tabs: f64,
    atan_delta: f64,
    atan_indexer: f64,
    atan: Vec<f64>,
    atan_der1: Vec<f64>,
    atan_der2: Vec<f64>,
    atan_der3: Vec<f64>,
    atan_der4: Vec<f64>,
    log_x_log: Vec<f64>,
    log_x_inv: Vec<f64>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let atan_max_value_for_tabs = 74f64.to_radians().tan();
        let atan_delta = atan_max_value_for_tabs / (ATAN_TABS_SIZE - 1) as f64;
        let mut t = Tables {
            atan_max_value_for_tabs,
            atan_delta,
            atan_indexer: 1.0 / atan_delta,
            atan: Vec::with_capacity(ATAN_TABS_SIZE),
            atan_der1: Vec::with_capacity(ATAN_TABS_SIZE),
            atan_der2: Vec::with_capacity(ATAN_TABS_SIZE),
            atan_der3: Vec::with_capacity(ATAN_TABS_SIZE),
            atan_der4: Vec::with_capacity(ATAN_TABS_SIZE),
            log_x_log: Vec::with_capacity(LOG_TAB_SIZE),
            log_x_inv: Vec::with_capacity(LOG_TAB_SIZE),
        };
        for i in 0..ATAN_TABS_SIZE {
            let x = i as f64 * atan_delta;
            let one_plus_x_sq_inv = 1.0 / (1.0 + x * x);
            let inv2 = one_plus_x_sq_inv * one_plus_x_sq_inv;
            let inv3 = inv2 * one_plus_x_sq_inv;
            let inv4 = inv2 * inv2;
            t.atan.push(x.atan());
            t.atan_der1.push(one_plus_x_sq_inv);
            t.atan_der2.push((-2.0 * x * inv2) * ONE_DIV_F2);
            t.atan_der3.push(((-2.0 + 6.0 * x * x) * inv3) * ONE_DIV_F3);
            t.atan_der4.push(((24.0 * x * (1.0 - x * x)) * inv4) * ONE_DIV_F4);
        }
        for i in 0..LOG_TAB_SIZE {
            // exact: the inverse of a power of two
            let x = 1.0 + i as f64 * (1.0 / LOG_TAB_SIZE as f64);
            t.log_x_log.push(x.ln());
            t.log_x_inv.push(1.0 / x);
        }
        t
    })
}

/// twoPowTab: 2^exponent, exactly (subnormal below -1022).
fn two_pow(exponent: i32) -> f64 {
    debug_assert!((MIN_DOUBLE_EXPONENT..=MAX_DOUBLE_EXPONENT).contains(&exponent));
    if exponent >= -1022 {
        f64::from_bits(((exponent + 1023) as u64) << 52)
    } else {
        f64::from_bits(1u64 << (exponent + 1074))
    }
}

/// FastMath.sinh
pub fn sinh(value: f64) -> f64 {
    // TWO_POW_N28, LOG_DOUBLE_MAX_VALUE
    let two_pow_n28 = f64::from_bits(0x3E30000000000000);
    let log_double_max_value = f64::MAX.ln();
    let (value, h) = if value < 0.0 { (-value, -0.5) } else { (value, 0.5) };
    if value < 22.0 {
        if value < two_pow_n28 {
            if h < 0.0 {
                -value
            } else {
                value
            }
        } else {
            let t = value.exp_m1();
            h * (t + t / (t + 1.0))
        }
    } else if value < log_double_max_value {
        h * value.exp()
    } else {
        let t = (value * 0.5).exp();
        (h * t) * t
    }
}

/// FastMath.atan: tables up to tan(74 degrees), fdlibm's formula above.
pub fn atan(value: f64) -> f64 {
    let (value, negate) = if value < 0.0 { (-value, true) } else { (value, false) };
    let t = tables();
    let quarter = std::f64::consts::PI / 4.0;
    if value == 1.0 {
        return if negate { -quarter } else { quarter };
    }
    if value <= t.atan_max_value_for_tabs {
        let index = (value * t.atan_indexer + 0.5) as usize;
        let delta = value - index as f64 * t.atan_delta;
        let result = t.atan[index]
            + delta
                * (t.atan_der1[index]
                    + delta * (t.atan_der2[index] + delta * (t.atan_der3[index] + delta * t.atan_der4[index])));
        return if negate { -result } else { result };
    }
    // value > the tables' maximum, or NaN: derived from fdlibm
    let two_pow_66 = f64::from_bits(0x4410000000000000);
    if value < two_pow_66 {
        let at = |i: usize| f64::from_bits(ATAN_AT[i]);
        let x = -1.0 / value;
        let x2 = x * x;
        let x4 = x2 * x2;
        let s1 = x2 * (at(0) + x4 * (at(2) + x4 * (at(4) + x4 * (at(6) + x4 * (at(8) + x4 * at(10))))));
        let s2 = x4 * (at(1) + x4 * (at(3) + x4 * (at(5) + x4 * (at(7) + x4 * at(9)))));
        let result = f64::from_bits(ATAN_HI3) - ((x * (s1 + s2) - f64::from_bits(ATAN_LO3)) - x);
        if negate {
            -result
        } else {
            result
        }
    } else if value.is_nan() {
        f64::NAN
    } else {
        let half = std::f64::consts::PI / 2.0;
        if negate {
            -half
        } else {
            half
        }
    }
}

/// FastMath.log: the exponent's and the table's logarithms and a short
/// series for the rest; a series around 1.0 for values close to it.
pub fn log(value: f64) -> f64 {
    if value > 0.0 {
        if value == f64::INFINITY {
            return f64::INFINITY;
        }
        let log_2 = 2f64.ln();
        let mut value = value;
        let h;
        if value > 0.95 {
            if value < 1.14 {
                let z = (value - 1.0) / (value + 1.0);
                let z2 = z * z;
                return z
                    * (2.0
                        + z2 * ((2.0 / 3.0)
                            + z2 * ((2.0 / 5.0) + z2 * ((2.0 / 7.0) + z2 * ((2.0 / 9.0) + z2 * (2.0 / 11.0))))));
            }
            h = 0.0;
        } else if value < f64::MIN_POSITIVE {
            // a subnormal value made normal: log(x * 2^52) - 52 * ln(2)
            value *= f64::from_bits(0x4330000000000000);
            h = -52.0 * log_2;
        } else {
            h = 0.0;
        }
        let t = tables();
        let value_bits_hi = (value.to_bits() as i64 >> 32) as i32;
        let value_exp = (value_bits_hi >> 20) - MAX_DOUBLE_EXPONENT;
        // the first LOG_BITS bits of the mantissa
        let x_index = ((value_bits_hi << 12) as u32 >> (32 - LOG_BITS)) as usize;
        let mut z = (value * two_pow(-value_exp)) * t.log_x_inv[x_index] - 1.0;
        z *= 1.0 - z * ((1.0 / 2.0) - z * (1.0 / 3.0));
        h + value_exp as f64 * log_2 + (t.log_x_log[x_index] + z)
    } else if value == 0.0 {
        f64::NEG_INFINITY
    } else {
        f64::NAN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approximations_stay_close() {
        for &x in &[0.001, 0.5, 0.97, 1.0, 1.1, 2.0, 10.0, 12345.678, 1e-310] {
            assert!((log(x) - x.ln()).abs() < 1e-12 * x.ln().abs().max(1.0), "log {x}");
        }
        assert_eq!(log(0.0), f64::NEG_INFINITY);
        assert!(log(-1.0).is_nan());
        for &x in &[-5.0, -1.0, 0.0, 0.3, 1.0, 3.0, 4.0, 100.0, 1e20] {
            assert!((atan(x) - x.atan()).abs() < 1e-12, "atan {x}");
        }
        for &x in &[-3.0, -1e-9, 0.0, 0.7, 2.5, 30.0, 710.0] {
            assert!((sinh(x) - x.sinh()).abs() <= 1e-12 * x.sinh().abs().max(1.0), "sinh {x}");
        }
        assert_eq!(two_pow(0), 1.0);
        assert_eq!(two_pow(-1074), f64::from_bits(1));
        assert_eq!(two_pow(10), 1024.0);
    }
}
