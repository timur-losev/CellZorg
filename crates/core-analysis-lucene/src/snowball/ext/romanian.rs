// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/RomanianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct RomanianStemmer {
    p: Program,
    B_standard_suffix_removed: bool,
    I_p2: i32,
    I_p1: i32,
    I_pV: i32,
}

impl Stemmer for RomanianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = RomanianStemmer { p: Program::new(word), B_standard_suffix_removed: false, I_p2: 0, I_p1: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<RomanianStemmer>; 2] = [
    Among { s: &[0x015F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0163], substring_i: -1, result: 2, method: None },
];

static A_1: [Among<RomanianStemmer>; 3] = [
    Among { s: &[], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0049], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0055], substring_i: 0, result: 2, method: None },
];

static A_2: [Among<RomanianStemmer>; 16] = [
    Among { s: &[0x0065, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x021B, 0x0069, 0x0061], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0061, 0x0075, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0075, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x021B, 0x0069, 0x0065], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x006C, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0069, 0x006C, 0x0065], substring_i: 6, result: 4, method: None },
    Among { s: &[0x0069, 0x0065, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x0069], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0069, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0075, 0x006C, 0x0075, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x0072], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x006C, 0x006F, 0x0072], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x0069, 0x006C, 0x006F, 0x0072], substring_i: 14, result: 4, method: None },
];

static A_3: [Among<RomanianStemmer>; 46] = [
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0076, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0061], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069, 0x0076, 0x0061], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x021B, 0x0069, 0x0075, 0x006E, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x021B, 0x0069, 0x0075, 0x006E, 0x0065], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0061, 0x0072, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x006F, 0x0061, 0x0072, 0x0065], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0103, 0x0074, 0x006F, 0x0061, 0x0072, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0074, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0076, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069, 0x0076, 0x0065], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0072, 0x0069], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x0074, 0x006F, 0x0072, 0x0069], substring_i: 18, result: 4, method: None },
    Among { s: &[0x0069, 0x0074, 0x006F, 0x0072, 0x0069], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0103, 0x0074, 0x006F, 0x0072, 0x0069], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0076, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0069], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069, 0x0076, 0x0069], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0074, 0x0103, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0103, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0103, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0074, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0072], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x0074, 0x006F, 0x0072], substring_i: 35, result: 4, method: None },
    Among { s: &[0x0069, 0x0074, 0x006F, 0x0072], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0103, 0x0074, 0x006F, 0x0072], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0076], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069, 0x0076], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C, 0x0103], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0076, 0x0103], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0103], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069, 0x0076, 0x0103], substring_i: -1, result: 6, method: None },
];

static A_4: [Among<RomanianStemmer>; 62] = [
    Among { s: &[0x0069, 0x0063, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0075, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0075, 0x006E, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006F, 0x0061, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x0074, 0x0065], substring_i: 17, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0075, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006E, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0075, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0219, 0x0074, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0103, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0219, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0075, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0069, 0x006C, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0061, 0x0073, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0103], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0075, 0x0074, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0103], substring_i: -1, result: 1, method: None },
];

static A_5: [Among<RomanianStemmer>; 94] = [
    Among { s: &[0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0103, 0x0073, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x006E, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065], substring_i: 10, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065], substring_i: 10, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0065, 0x0219, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0103, 0x0219, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0069], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0069], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0219, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0103, 0x0219, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0219, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0219, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0219, 0x0069], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065, 0x0219, 0x0069], substring_i: 29, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x0219, 0x0069], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065, 0x0219, 0x0069], substring_i: 29, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065, 0x0219, 0x0069], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0069, 0x0219, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0219, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x0219, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x021B, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0061, 0x021B, 0x0069], substring_i: 38, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x021B, 0x0069], substring_i: 38, result: 1, method: None },
    Among { s: &[0x0065, 0x021B, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x021B, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x00E2, 0x021B, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: 45, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: 45, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: 45, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: 45, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: 45, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x0072, 0x0103, 0x021B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x006D], substring_i: 54, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006D], substring_i: 54, result: 1, method: None },
    Among { s: &[0x0065, 0x006D], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x006D], substring_i: 57, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065, 0x006D], substring_i: 57, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x006D], substring_i: 57, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065, 0x006D], substring_i: 57, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065, 0x006D], substring_i: 57, result: 1, method: None },
    Among { s: &[0x0069, 0x006D], substring_i: -1, result: 2, method: None },
    Among { s: &[0x00E2, 0x006D], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0103, 0x006D], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0072, 0x0103, 0x006D], substring_i: 65, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 65, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 67, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 67, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 67, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 67, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065, 0x0072, 0x0103, 0x006D], substring_i: 67, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0103, 0x006D], substring_i: 65, result: 1, method: None },
    Among { s: &[0x0075, 0x0072, 0x0103, 0x006D], substring_i: 65, result: 1, method: None },
    Among { s: &[0x00E2, 0x0072, 0x0103, 0x006D], substring_i: 65, result: 1, method: None },
    Among { s: &[0x0061, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0075], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0064, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x006E, 0x0064, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0073, 0x0063, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0072, 0x0103], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0072, 0x0103], substring_i: 84, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x0073, 0x0065, 0x0072, 0x0103], substring_i: 84, result: 2, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x0072, 0x0103], substring_i: 84, result: 1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0065, 0x0072, 0x0103], substring_i: 84, result: 1, method: None },
    Among { s: &[0x00E2, 0x0073, 0x0065, 0x0072, 0x0103], substring_i: 84, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0072, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E2, 0x0072, 0x0103], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x007A, 0x0103], substring_i: -1, result: 1, method: None },
];

static A_6: [Among<RomanianStemmer>; 5] = [
    Among { s: &[0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0103], substring_i: -1, result: 1, method: None },
];

static G_V: [u16; 21] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 32, 0, 0, 4];

impl RomanianStemmer {
    fn r_norm(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'golab2: loop {
                        let mut v_3: i32 = self.p.cursor;
                        'lab3: {
                            self.p.bra = self.p.cursor;
                            among_var = find_among(self, &A_0);
                            if among_var == 0 {
                                break 'lab3;
                            }
                            self.p.ket = self.p.cursor;
                            'sw2: {
                                match among_var {
                                    1 => {
                                        self.p.slice_from(&[0x0219]);
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_from(&[0x021B]);
                                        break 'sw2;
                                    }
                                    _ => {}
                                }
                            }
                            self.p.cursor = v_3;
                            break 'golab2;
                        }
                        self.p.cursor = v_3;
                        if self.p.cursor >= self.p.limit {
                            break 'lab1;
                        }
                        self.p.cursor += 1;
                    }
                    continue 'lp1;
                }
                self.p.cursor = v_2;
                break 'lp1;
            }
        }
        self.p.cursor = v_1;
        return true;
    }

    fn r_prelude(&mut self) -> bool {
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                'golab1: loop {
                    let mut v_2: i32 = self.p.cursor;
                    'lab2: {
                        if !(self.p.in_grouping(&G_V, 97, 259)) {
                            break 'lab2;
                        }
                        self.p.bra = self.p.cursor;
                        'lab3: {
                            let mut v_3: i32 = self.p.cursor;
                            'lab4: {
                                if !(self.p.eq_s(&[0x0075])) {
                                    break 'lab4;
                                }
                                self.p.ket = self.p.cursor;
                                if !(self.p.in_grouping(&G_V, 97, 259)) {
                                    break 'lab4;
                                }
                                self.p.slice_from(&[0x0055]);
                                break 'lab3;
                            }
                            self.p.cursor = v_3;
                            if !(self.p.eq_s(&[0x0069])) {
                                break 'lab2;
                            }
                            self.p.ket = self.p.cursor;
                            if !(self.p.in_grouping(&G_V, 97, 259)) {
                                break 'lab2;
                            }
                            self.p.slice_from(&[0x0049]);
                        }
                        self.p.cursor = v_2;
                        break 'golab1;
                    }
                    self.p.cursor = v_2;
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
                continue 'lp1;
            }
            self.p.cursor = v_1;
            break 'lp1;
        }
        return true;
    }

    fn r_mark_regions(&mut self) -> bool {
        self.I_pV = self.p.limit;
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_2: i32 = self.p.cursor;
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 97, 259)) {
                        break 'lab2;
                    }
                    'lab3: {
                        let mut v_3: i32 = self.p.cursor;
                        'lab4: {
                            if !(self.p.out_grouping(&G_V, 97, 259)) {
                                break 'lab4;
                            }
                            'golab5: loop {
                                'lab6: {
                                    if !(self.p.in_grouping(&G_V, 97, 259)) {
                                        break 'lab6;
                                    }
                                    break 'golab5;
                                }
                                if self.p.cursor >= self.p.limit {
                                    break 'lab4;
                                }
                                self.p.cursor += 1;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = v_3;
                        if !(self.p.in_grouping(&G_V, 97, 259)) {
                            break 'lab2;
                        }
                        'golab7: loop {
                            'lab8: {
                                if !(self.p.out_grouping(&G_V, 97, 259)) {
                                    break 'lab8;
                                }
                                break 'golab7;
                            }
                            if self.p.cursor >= self.p.limit {
                                break 'lab2;
                            }
                            self.p.cursor += 1;
                        }
                    }
                    break 'lab1;
                }
                self.p.cursor = v_2;
                if !(self.p.out_grouping(&G_V, 97, 259)) {
                    break 'lab0;
                }
                'lab9: {
                    let mut v_6: i32 = self.p.cursor;
                    'lab10: {
                        if !(self.p.out_grouping(&G_V, 97, 259)) {
                            break 'lab10;
                        }
                        'golab11: loop {
                            'lab12: {
                                if !(self.p.in_grouping(&G_V, 97, 259)) {
                                    break 'lab12;
                                }
                                break 'golab11;
                            }
                            if self.p.cursor >= self.p.limit {
                                break 'lab10;
                            }
                            self.p.cursor += 1;
                        }
                        break 'lab9;
                    }
                    self.p.cursor = v_6;
                    if !(self.p.in_grouping(&G_V, 97, 259)) {
                        break 'lab0;
                    }
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
            }
            self.I_pV = self.p.cursor;
        }
        self.p.cursor = v_1;
        let mut v_8: i32 = self.p.cursor;
        'lab13: {
            'golab14: loop {
                'lab15: {
                    if !(self.p.in_grouping(&G_V, 97, 259)) {
                        break 'lab15;
                    }
                    break 'golab14;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab13;
                }
                self.p.cursor += 1;
            }
            'golab16: loop {
                'lab17: {
                    if !(self.p.out_grouping(&G_V, 97, 259)) {
                        break 'lab17;
                    }
                    break 'golab16;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab13;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
            'golab18: loop {
                'lab19: {
                    if !(self.p.in_grouping(&G_V, 97, 259)) {
                        break 'lab19;
                    }
                    break 'golab18;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab13;
                }
                self.p.cursor += 1;
            }
            'golab20: loop {
                'lab21: {
                    if !(self.p.out_grouping(&G_V, 97, 259)) {
                        break 'lab21;
                    }
                    break 'golab20;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab13;
                }
                self.p.cursor += 1;
            }
            self.I_p2 = self.p.cursor;
        }
        self.p.cursor = v_8;
        return true;
    }

    fn r_postlude(&mut self) -> bool {
        let mut among_var: i32 = 0;
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                self.p.bra = self.p.cursor;
                among_var = find_among(self, &A_1);
                self.p.ket = self.p.cursor;
                'sw2: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x0069]);
                            break 'sw2;
                        }
                        2 => {
                            self.p.slice_from(&[0x0075]);
                            break 'sw2;
                        }
                        3 => {
                            if self.p.cursor >= self.p.limit {
                                break 'lab0;
                            }
                            self.p.cursor += 1;
                            break 'sw2;
                        }
                        _ => {}
                    }
                }
                continue 'lp1;
            }
            self.p.cursor = v_1;
            break 'lp1;
        }
        return true;
    }

    fn r_RV(&mut self) -> bool {
        return self.I_pV <= self.p.cursor;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_step_0(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_2);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0061]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0065]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0069]);
                    break 'sw1;
                }
                5 => {
                    {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !(self.p.eq_s_b(&[0x0061, 0x0062])) {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_1;
                    }
                    self.p.slice_from(&[0x0069]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0061, 0x0074]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x0061, 0x021B, 0x0069]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_combo_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_3);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0061, 0x0062, 0x0069, 0x006C]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0069, 0x0062, 0x0069, 0x006C]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0069, 0x0076]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0069, 0x0063]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0061, 0x0074]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0069, 0x0074]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.B_standard_suffix_removed = true;
        self.p.cursor = self.p.limit - v_1;
        return true;
    }

    fn r_standard_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.B_standard_suffix_removed = false;
        'lp1: loop {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !self.r_combo_suffix() {
                    break 'lab0;
                }
                continue 'lp1;
            }
            self.p.cursor = self.p.limit - v_1;
            break 'lp1;
        }
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_4);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R2() {
            return false;
        }
        'sw2: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    break 'sw2;
                }
                2 => {
                    if !(self.p.eq_s_b(&[0x021B])) {
                        return false;
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_from(&[0x0074]);
                    break 'sw2;
                }
                3 => {
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074]);
                    break 'sw2;
                }
                _ => {}
            }
        }
        self.B_standard_suffix_removed = true;
        return true;
    }

    fn r_verb_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_pV {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_pV;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_5);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    'lab0: {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            if !(self.p.out_grouping_b(&G_V, 97, 259)) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_3;
                        if !(self.p.eq_s_b(&[0x0075])) {
                            self.p.limit_backward = v_2;
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.limit_backward = v_2;
        return true;
    }

    fn r_vowel_suffix(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_6) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_RV() {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.r_norm();
        let mut v_2: i32 = self.p.cursor;
        self.r_prelude();
        self.p.cursor = v_2;
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_step_0();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_standard_suffix();
        self.p.cursor = self.p.limit - v_5;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !(self.B_standard_suffix_removed) {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_7;
                if !self.r_verb_suffix() {
                    break 'lab0;
                }
            }
        }
        self.p.cursor = self.p.limit - v_6;
        let mut v_8: i32 = self.p.limit - self.p.cursor;
        self.r_vowel_suffix();
        self.p.cursor = self.p.limit - v_8;
        self.p.cursor = self.p.limit_backward;
        let mut v_9: i32 = self.p.cursor;
        self.r_postlude();
        self.p.cursor = v_9;
        return true;
    }
}
