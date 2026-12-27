// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/SerbianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct SerbianStemmer {
    p: Program,
    I_p1: i32,
    B_no_diacritics: bool,
}

impl Stemmer for SerbianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = SerbianStemmer { p: Program::new(word), I_p1: 0, B_no_diacritics: false };
    s.stem();
    s.p.current
}

static A_0: [Among<SerbianStemmer>; 30] = [
    Among { s: &[0x0430], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0431], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0432], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0433], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0434], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0435], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0436], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0437], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0438], substring_i: -1, result: 10, method: None },
    Among { s: &[0x043A], substring_i: -1, result: 12, method: None },
    Among { s: &[0x043B], substring_i: -1, result: 13, method: None },
    Among { s: &[0x043C], substring_i: -1, result: 15, method: None },
    Among { s: &[0x043D], substring_i: -1, result: 16, method: None },
    Among { s: &[0x043E], substring_i: -1, result: 18, method: None },
    Among { s: &[0x043F], substring_i: -1, result: 19, method: None },
    Among { s: &[0x0440], substring_i: -1, result: 20, method: None },
    Among { s: &[0x0441], substring_i: -1, result: 21, method: None },
    Among { s: &[0x0442], substring_i: -1, result: 22, method: None },
    Among { s: &[0x0443], substring_i: -1, result: 24, method: None },
    Among { s: &[0x0444], substring_i: -1, result: 25, method: None },
    Among { s: &[0x0445], substring_i: -1, result: 26, method: None },
    Among { s: &[0x0446], substring_i: -1, result: 27, method: None },
    Among { s: &[0x0447], substring_i: -1, result: 28, method: None },
    Among { s: &[0x0448], substring_i: -1, result: 30, method: None },
    Among { s: &[0x0452], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0458], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0459], substring_i: -1, result: 14, method: None },
    Among { s: &[0x045A], substring_i: -1, result: 17, method: None },
    Among { s: &[0x045B], substring_i: -1, result: 23, method: None },
    Among { s: &[0x045F], substring_i: -1, result: 29, method: None },
];

static A_1: [Among<SerbianStemmer>; 130] = [
    Among { s: &[0x0064, 0x0061, 0x0062, 0x0061], substring_i: -1, result: 73, method: None },
    Among { s: &[0x0061, 0x006A, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 12, method: None },
    Among { s: &[0x0065, 0x006A, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006A, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006E, 0x006A, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 85, method: None },
    Among { s: &[0x006F, 0x006A, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0061, 0x006C, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 82, method: None },
    Among { s: &[0x0065, 0x006C, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006F, 0x006C, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 84, method: None },
    Among { s: &[0x006D, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 75, method: None },
    Among { s: &[0x006E, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 76, method: None },
    Among { s: &[0x0072, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 81, method: None },
    Among { s: &[0x0073, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0076, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x0161, 0x0061, 0x0063, 0x0061], substring_i: -1, result: 18, method: None },
    Among { s: &[0x0061, 0x006F, 0x0063, 0x0061], substring_i: -1, result: 82, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 55, method: None },
    Among { s: &[0x0061, 0x006A, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x006A, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0061, 0x006E, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0061, 0x0074, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 58, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 60, method: None },
    Among { s: &[0x006F, 0x0074, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 61, method: None },
    Among { s: &[0x0075, 0x0074, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 62, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006B, 0x0061], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 67, method: None },
    Among { s: &[0x0069, 0x007A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 87, method: None },
    Among { s: &[0x006A, 0x0061, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006E, 0x0069, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 23, method: None },
    Among { s: &[0x0074, 0x0069, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 24, method: None },
    Among { s: &[0x0074, 0x0065, 0x0074, 0x0069, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: 30, result: 21, method: None },
    Among { s: &[0x007A, 0x0069, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 25, method: None },
    Among { s: &[0x0061, 0x0074, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 58, method: None },
    Among { s: &[0x0075, 0x0074, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 62, method: None },
    Among { s: &[0x010D, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0070, 0x0065, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x006E, 0x007A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 19, method: None },
    Among { s: &[0x006C, 0x006F, 0x007A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x0074, 0x0061, 0x0072, 0x0061], substring_i: -1, result: 68, method: None },
    Among { s: &[0x0063, 0x0065, 0x006E, 0x0074, 0x0061, 0x0072, 0x0061], substring_i: -1, result: 69, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0072, 0x0061], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x006B, 0x0061, 0x0074, 0x0061], substring_i: -1, result: 86, method: None },
    Among { s: &[0x0061, 0x006E, 0x0061, 0x0074, 0x0061], substring_i: -1, result: 53, method: None },
    Among { s: &[0x006E, 0x0073, 0x0074, 0x0061, 0x0076, 0x0061], substring_i: -1, result: 22, method: None },
    Among { s: &[0x006B, 0x0075, 0x0073, 0x0074, 0x0061, 0x0076, 0x0061], substring_i: -1, result: 29, method: None },
    Among { s: &[0x0061, 0x006A, 0x0061, 0x0063], substring_i: -1, result: 12, method: None },
    Among { s: &[0x0065, 0x006A, 0x0061, 0x0063], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006A, 0x0061, 0x0063], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006E, 0x006A, 0x0061, 0x0063], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0061, 0x0063], substring_i: 49, result: 11, method: None },
    Among { s: &[0x006F, 0x006A, 0x0061, 0x0063], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0061, 0x006C, 0x0061, 0x0063], substring_i: -1, result: 82, method: None },
    Among { s: &[0x0065, 0x006C, 0x0061, 0x0063], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006F, 0x006C, 0x0061, 0x0063], substring_i: -1, result: 84, method: None },
    Among { s: &[0x006D, 0x0061, 0x0063], substring_i: -1, result: 75, method: None },
    Among { s: &[0x006E, 0x0061, 0x0063], substring_i: -1, result: 76, method: None },
    Among { s: &[0x0072, 0x0061, 0x0063], substring_i: -1, result: 81, method: None },
    Among { s: &[0x0073, 0x0061, 0x0063], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0076, 0x0061, 0x0063], substring_i: -1, result: 79, method: None },
    Among { s: &[0x0161, 0x0061, 0x0063], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006A, 0x0065, 0x0062, 0x0065], substring_i: -1, result: 88, method: None },
    Among { s: &[0x006F, 0x006C, 0x0063, 0x0065], substring_i: -1, result: 84, method: None },
    Among { s: &[0x006B, 0x0075, 0x0073, 0x0065], substring_i: -1, result: 27, method: None },
    Among { s: &[0x0072, 0x0061, 0x0076, 0x0065], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0061, 0x0076, 0x0065], substring_i: -1, result: 52, method: None },
    Among { s: &[0x0161, 0x0061, 0x0076, 0x0065], substring_i: -1, result: 51, method: None },
    Among { s: &[0x0062, 0x0061, 0x0063, 0x0069], substring_i: -1, result: 89, method: None },
    Among { s: &[0x006A, 0x0061, 0x0063, 0x0069], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0074, 0x0076, 0x0065, 0x006E, 0x0069, 0x0063, 0x0069], substring_i: -1, result: 20, method: None },
    Among { s: &[0x0073, 0x006E, 0x0069, 0x0063, 0x0069], substring_i: -1, result: 26, method: None },
    Among { s: &[0x0074, 0x0065, 0x0074, 0x0069, 0x0063, 0x0069], substring_i: -1, result: 21, method: None },
    Among { s: &[0x0062, 0x006F, 0x006A, 0x0063, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0076, 0x006F, 0x006A, 0x0063, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006F, 0x006A, 0x0073, 0x0063, 0x0069], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0061, 0x0074, 0x0063, 0x0069], substring_i: -1, result: 58, method: None },
    Among { s: &[0x0069, 0x0074, 0x0063, 0x0069], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0075, 0x0074, 0x0063, 0x0069], substring_i: -1, result: 62, method: None },
    Among { s: &[0x010D, 0x0063, 0x0069], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0070, 0x0065, 0x0073, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x006E, 0x007A, 0x0069], substring_i: -1, result: 19, method: None },
    Among { s: &[0x006C, 0x006F, 0x007A, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006B], substring_i: -1, result: 55, method: None },
    Among { s: &[0x0075, 0x0073, 0x0061, 0x006B], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0061, 0x0074, 0x0061, 0x006B], substring_i: -1, result: 58, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006B], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x006B], substring_i: -1, result: 60, method: None },
    Among { s: &[0x006F, 0x0074, 0x0061, 0x006B], substring_i: -1, result: 61, method: None },
    Among { s: &[0x0075, 0x0074, 0x0061, 0x006B], substring_i: -1, result: 62, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006B], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0075, 0x0161, 0x0061, 0x006B], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0069, 0x007A, 0x0061, 0x006D], substring_i: -1, result: 87, method: None },
    Among { s: &[0x0074, 0x0069, 0x0063, 0x0061, 0x006E], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0061, 0x006E], substring_i: -1, result: 7, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0061, 0x006E], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0076, 0x006F, 0x006C, 0x006A, 0x0061, 0x006E], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0073, 0x006B, 0x0061, 0x006E], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0061, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0062, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0067, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 39, method: None },
    Among { s: &[0x0072, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0073, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 36, method: None },
    Among { s: &[0x0074, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006C, 0x0061, 0x006E], substring_i: -1, result: 35, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0061, 0x006E], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x006E], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0061, 0x0073, 0x0061, 0x006E], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0065, 0x0073, 0x0061, 0x006E], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0064, 0x0075, 0x0073, 0x0061, 0x006E], substring_i: -1, result: 31, method: None },
    Among { s: &[0x006B, 0x0075, 0x0073, 0x0061, 0x006E], substring_i: -1, result: 28, method: None },
    Among { s: &[0x0061, 0x0074, 0x0061, 0x006E], substring_i: -1, result: 47, method: None },
    Among { s: &[0x0070, 0x006C, 0x0065, 0x0074, 0x0061, 0x006E], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0074, 0x0065, 0x0074, 0x0061, 0x006E], substring_i: -1, result: 49, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0061, 0x006E], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0070, 0x0072, 0x0061, 0x0076, 0x0061, 0x006E], substring_i: -1, result: 44, method: None },
    Among { s: &[0x0073, 0x0074, 0x0061, 0x0076, 0x0061, 0x006E], substring_i: -1, result: 43, method: None },
    Among { s: &[0x0073, 0x0069, 0x0076, 0x0061, 0x006E], substring_i: -1, result: 46, method: None },
    Among { s: &[0x0074, 0x0069, 0x0076, 0x0061, 0x006E], substring_i: -1, result: 45, method: None },
    Among { s: &[0x006F, 0x007A, 0x0061, 0x006E], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0074, 0x0069, 0x010D, 0x0061, 0x006E], substring_i: -1, result: 64, method: None },
    Among { s: &[0x0061, 0x0161, 0x0061, 0x006E], substring_i: -1, result: 90, method: None },
    Among { s: &[0x0064, 0x0075, 0x0161, 0x0061, 0x006E], substring_i: -1, result: 30, method: None },
    Among { s: &[0x006D, 0x0065, 0x0074, 0x0061, 0x0072], substring_i: -1, result: 68, method: None },
    Among { s: &[0x0063, 0x0065, 0x006E, 0x0074, 0x0061, 0x0072], substring_i: -1, result: 69, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0072], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x006B, 0x0061, 0x0074], substring_i: -1, result: 86, method: None },
    Among { s: &[0x0065, 0x006E, 0x0061, 0x0074], substring_i: -1, result: 48, method: None },
    Among { s: &[0x006F, 0x0073, 0x0063, 0x0075], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006F, 0x0161, 0x0107, 0x0075], substring_i: -1, result: 71, method: None },
];

static A_2: [Among<SerbianStemmer>; 2035] = [
    Among { s: &[0x0061, 0x0063, 0x0061], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0061], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0061], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0067, 0x0061], substring_i: -1, result: 20, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 11, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 86, method: None },
    Among { s: &[0x006B, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0065, 0x0067, 0x0061], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0065, 0x0067, 0x0061], substring_i: 30, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 83, method: None },
    Among { s: &[0x006E, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0065, 0x0067, 0x0061], substring_i: 34, result: 10, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x0067, 0x0061], substring_i: 34, result: 87, method: None },
    Among { s: &[0x0073, 0x006E, 0x0065, 0x0067, 0x0061], substring_i: 34, result: 159, method: None },
    Among { s: &[0x0161, 0x006E, 0x0065, 0x0067, 0x0061], substring_i: 34, result: 88, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x0065, 0x0067, 0x0061], substring_i: 3, result: 91, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x0067, 0x0061], substring_i: 59, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x0067, 0x0061], substring_i: 59, result: 2, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 19, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x0067, 0x0061], substring_i: 62, result: 83, method: None },
    Among { s: &[0x006E, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x0067, 0x0061], substring_i: 64, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x0067, 0x0061], substring_i: 64, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x0067, 0x0061], substring_i: 3, result: 91, method: None },
    Among { s: &[0x0075, 0x0067, 0x0061], substring_i: 3, result: 18, method: None },
    Among { s: &[0x0061, 0x006A, 0x0061], substring_i: -1, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0061], substring_i: 81, result: 29, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 39, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0061], substring_i: 97, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0061], substring_i: 97, result: 2, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 24, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0061], substring_i: 100, result: 83, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061], substring_i: 103, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061], substring_i: 103, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061], substring_i: 103, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061], substring_i: 103, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061], substring_i: 103, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0072, 0x0061, 0x0072, 0x0069, 0x006A, 0x0061], substring_i: 110, result: 21, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 23, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0061], substring_i: 112, result: 123, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 44, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0061], substring_i: 114, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0061], substring_i: 114, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0061], substring_i: 114, result: 93, method: None },
    Among { s: &[0x006F, 0x0074, 0x0069, 0x006A, 0x0061], substring_i: 114, result: 22, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0061], substring_i: 114, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 80, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 45, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 91, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0061], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0061], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0061], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0061], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0061], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0061], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0061], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0061], substring_i: 131, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x0061], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 47, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 114, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 46, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006C, 0x0061], substring_i: 144, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006C, 0x0061], substring_i: 144, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006C, 0x0061], substring_i: 144, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006C, 0x0061], substring_i: 134, result: 102, method: None },
    Among { s: &[0x0065, 0x006C, 0x0061], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x0061], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 103, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006C, 0x0061], substring_i: 158, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006C, 0x0061], substring_i: 158, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006C, 0x0061], substring_i: 158, result: 112, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 118, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 48, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006C, 0x0061], substring_i: 155, result: 90, method: None },
    Among { s: &[0x006F, 0x006C, 0x0061], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0061, 0x0073, 0x006C, 0x0061], substring_i: -1, result: 115, method: None },
    Among { s: &[0x006E, 0x0075, 0x006C, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 20, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0061, 0x006D, 0x0061], substring_i: 171, result: 19, method: None },
    Among { s: &[0x0075, 0x0067, 0x0061, 0x006D, 0x0061], substring_i: 171, result: 18, method: None },
    Among { s: &[0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 174, result: 29, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 39, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 35, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 36, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 188, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 188, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 188, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 188, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: 188, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 43, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 44, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 45, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006C, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0061, 0x006D, 0x0061], substring_i: 200, result: 47, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0061, 0x006D, 0x0061], substring_i: 200, result: 46, method: None },
    Among { s: &[0x0065, 0x006C, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 119, method: None },
    Among { s: &[0x0069, 0x006C, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 52, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 51, method: None },
    Among { s: &[0x0069, 0x006E, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0061, 0x006D, 0x0061], substring_i: 207, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0061, 0x006D, 0x0061], substring_i: 207, result: 89, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 52, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x006D, 0x0061], substring_i: 210, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0061, 0x006D, 0x0061], substring_i: 210, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x006D, 0x0061], substring_i: 210, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0061, 0x006D, 0x0061], substring_i: 210, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 152, method: None },
    Among { s: &[0x0069, 0x0073, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 154, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0061], substring_i: -1, result: 51, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 245, result: 29, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 39, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 261, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 261, result: 2, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 35, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 264, result: 83, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 267, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 267, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 267, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 267, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 267, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 43, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 275, result: 123, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 44, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 277, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 277, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 277, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: 277, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 80, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 45, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 91, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006D, 0x0061], substring_i: 293, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006D, 0x0061], substring_i: 293, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: 296, result: 47, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: 296, result: 46, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: 300, result: 48, method: None },
    Among { s: &[0x006F, 0x006C, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 50, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 51, method: None },
    Among { s: &[0x006E, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006D, 0x0061], substring_i: 304, result: 10, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069, 0x006D, 0x0061], substring_i: 304, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0069, 0x006D, 0x0061], substring_i: 306, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0069, 0x006D, 0x0061], substring_i: 306, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x0069, 0x006D, 0x0061], substring_i: 304, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0069, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 58, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: 324, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: 324, result: 69, method: None },
    Among { s: &[0x0065, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0069, 0x0161, 0x0074, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 75, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 337, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 338, result: 29, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0067, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 346, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 347, result: 17, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 346, result: 82, method: None },
    Among { s: &[0x006F, 0x006C, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 349, result: 49, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 346, result: 81, method: None },
    Among { s: &[0x006F, 0x006E, 0x006F, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: 346, result: 12, method: None },
    Among { s: &[0x0073, 0x0074, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0161, 0x0074, 0x0076, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0107, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 16, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 91, method: None },
    Among { s: &[0x006E, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0061], substring_i: 368, result: 10, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 128, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006E, 0x0061], substring_i: 369, result: 102, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006E, 0x0061], substring_i: 368, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065, 0x006E, 0x0061], substring_i: 368, result: 121, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x006E, 0x0061], substring_i: 368, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065, 0x006E, 0x0061], substring_i: 368, result: 117, method: None },
    Among { s: &[0x0069, 0x006E, 0x0061], substring_i: 368, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0061], substring_i: 382, result: 137, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006E, 0x0061], substring_i: 382, result: 10, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0061], substring_i: 382, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x0061], substring_i: 368, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0061], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0061], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0061], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0061], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0069, 0x0073, 0x0061], substring_i: -1, result: 58, method: None },
    Among { s: &[0x006F, 0x0073, 0x0061], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0061], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x0061], substring_i: 401, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x0061], substring_i: 401, result: 69, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0061], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0061], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 74, method: None },
    Among { s: &[0x006E, 0x0075, 0x0074, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0069, 0x0161, 0x0074, 0x0061], substring_i: -1, result: 75, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 415, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065, 0x0076, 0x0061], substring_i: 416, result: 29, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0067, 0x006F, 0x0076, 0x0061], substring_i: 424, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F, 0x0076, 0x0061], substring_i: 425, result: 17, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x0061], substring_i: 424, result: 82, method: None },
    Among { s: &[0x006F, 0x006C, 0x006F, 0x0076, 0x0061], substring_i: 427, result: 49, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x0061], substring_i: 424, result: 81, method: None },
    Among { s: &[0x006F, 0x006E, 0x006F, 0x0076, 0x0061], substring_i: 424, result: 12, method: None },
    Among { s: &[0x0073, 0x0074, 0x0076, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0161, 0x0074, 0x0076, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0107, 0x0061], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0061], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0061], substring_i: -1, result: 16, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0061], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0061], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0061], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x0061], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0065], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0065], substring_i: -1, result: 126, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065], substring_i: 448, result: 121, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065], substring_i: -1, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065], substring_i: -1, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065], substring_i: -1, result: 112, method: None },
    Among { s: &[0x0067, 0x0065], substring_i: -1, result: 20, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0065], substring_i: 453, result: 19, method: None },
    Among { s: &[0x0075, 0x0067, 0x0065], substring_i: 453, result: 18, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 31, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 108, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065], substring_i: 456, result: 29, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 39, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0065], substring_i: 476, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0065], substring_i: 476, result: 2, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 35, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0065], substring_i: 479, result: 83, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0065], substring_i: 482, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0065], substring_i: 482, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0065], substring_i: 482, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0065], substring_i: 482, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0065], substring_i: 482, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 43, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0065], substring_i: 490, result: 123, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 44, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0065], substring_i: 492, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065], substring_i: 492, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065], substring_i: 492, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0065], substring_i: 492, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 80, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 45, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 91, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0065], substring_i: 466, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0065], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0065], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0065], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0065], substring_i: -1, result: 86, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065], substring_i: -1, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0065], substring_i: 508, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065], substring_i: 508, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0065], substring_i: 508, result: 117, method: None },
    Among { s: &[0x006B, 0x0065], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0065], substring_i: 512, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0065], substring_i: 512, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x0065], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 47, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 114, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 46, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006C, 0x0065], substring_i: 525, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006C, 0x0065], substring_i: 525, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006C, 0x0065], substring_i: 525, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006C, 0x0065], substring_i: 515, result: 102, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x0065], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 118, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 48, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006C, 0x0065], substring_i: 536, result: 90, method: None },
    Among { s: &[0x006F, 0x006C, 0x0065], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0061, 0x0073, 0x006C, 0x0065], substring_i: -1, result: 115, method: None },
    Among { s: &[0x006E, 0x0075, 0x006C, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x0065], substring_i: -1, result: 52, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 51, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x006D, 0x0065], substring_i: 558, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x006D, 0x0065], substring_i: 558, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x006D, 0x0065], substring_i: 562, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x006D, 0x0065], substring_i: 562, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 91, method: None },
    Among { s: &[0x006E, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0065], substring_i: 578, result: 10, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 128, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065], substring_i: 582, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065], substring_i: 582, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065], substring_i: 582, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006E, 0x0065], substring_i: 579, result: 102, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006E, 0x0065], substring_i: 578, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065, 0x006E, 0x0065], substring_i: 578, result: 121, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x006E, 0x0065], substring_i: 578, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065, 0x006E, 0x0065], substring_i: 578, result: 117, method: None },
    Among { s: &[0x0069, 0x006E, 0x0065], substring_i: 578, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0065], substring_i: 595, result: 137, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006E, 0x0065], substring_i: 595, result: 10, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0065], substring_i: 595, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x0065], substring_i: 578, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0065], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0065], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065], substring_i: -1, result: 161, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 135, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 128, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 129, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0065], substring_i: 608, result: 138, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0065], substring_i: 608, result: 139, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0065], substring_i: 608, result: 140, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0073, 0x0065], substring_i: 608, result: 150, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 132, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 155, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 156, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0065], substring_i: 604, result: 134, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0073, 0x0065], substring_i: 618, result: 144, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0073, 0x0065], substring_i: 618, result: 145, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0073, 0x0065], substring_i: 618, result: 146, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0073, 0x0065], substring_i: 618, result: 148, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0073, 0x0065], substring_i: 618, result: 147, method: None },
    Among { s: &[0x0065, 0x0073, 0x0065], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065], substring_i: -1, result: 58, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0073, 0x0065], substring_i: 625, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0073, 0x0065], substring_i: 625, result: 121, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0073, 0x0065], substring_i: 625, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0073, 0x0065], substring_i: 625, result: 149, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0065], substring_i: 630, result: 141, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0065], substring_i: 630, result: 142, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0065], substring_i: 630, result: 143, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 128, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 69, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0074, 0x0065], substring_i: 634, result: 102, method: None },
    Among { s: &[0x0065, 0x0074, 0x0065], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 112, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 116, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 114, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 655, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 655, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0065, 0x0074, 0x0065], substring_i: 655, result: 117, method: None },
    Among { s: &[0x006E, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0074, 0x0065], substring_i: 659, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0074, 0x0065], substring_i: 659, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0074, 0x0065], substring_i: 659, result: 112, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x0074, 0x0065], substring_i: 646, result: 115, method: None },
    Among { s: &[0x0069, 0x0074, 0x0065], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x0074, 0x0065], substring_i: 667, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x0074, 0x0065], substring_i: 667, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x0074, 0x0065], substring_i: 667, result: 112, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 118, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 115, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 93, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0074, 0x0065], substring_i: 664, result: 90, method: None },
    Among { s: &[0x0061, 0x006A, 0x0074, 0x0065], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 681, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 681, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 681, result: 108, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A, 0x0074, 0x0065], substring_i: 679, result: 99, method: None },
    Among { s: &[0x0069, 0x006A, 0x0074, 0x0065], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0074, 0x0065], substring_i: -1, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0074, 0x0065], substring_i: -1, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0074, 0x0065], substring_i: -1, result: 117, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0073, 0x0074, 0x0065], substring_i: 693, result: 102, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 72, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0073, 0x0074, 0x0065], substring_i: 709, result: 90, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0074, 0x0065], substring_i: 719, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0074, 0x0065], substring_i: 719, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x0074, 0x0065], substring_i: 719, result: 112, method: None },
    Among { s: &[0x006E, 0x0075, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0069, 0x0161, 0x0074, 0x0065], substring_i: -1, result: 75, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0065], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 726, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065, 0x0076, 0x0065], substring_i: 727, result: 29, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0065], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0067, 0x006F, 0x0076, 0x0065], substring_i: 735, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F, 0x0076, 0x0065], substring_i: 736, result: 17, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x0065], substring_i: 735, result: 82, method: None },
    Among { s: &[0x006F, 0x006C, 0x006F, 0x0076, 0x0065], substring_i: 738, result: 49, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x0065], substring_i: 735, result: 81, method: None },
    Among { s: &[0x006F, 0x006E, 0x006F, 0x0076, 0x0065], substring_i: 735, result: 12, method: None },
    Among { s: &[0x0061, 0x0107, 0x0065], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0065], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0065], substring_i: -1, result: 16, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065], substring_i: -1, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065], substring_i: -1, result: 117, method: None },
    Among { s: &[0x0061, 0x0161, 0x0065], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 61, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0161, 0x0065], substring_i: 750, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0161, 0x0065], substring_i: 750, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0161, 0x0065], substring_i: 750, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0161, 0x0065], substring_i: 750, result: 114, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 60, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 65, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0161, 0x0065], substring_i: 760, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0161, 0x0065], substring_i: 760, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0161, 0x0065], substring_i: 760, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0161, 0x0065], substring_i: 760, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0161, 0x0065], substring_i: 760, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0161, 0x0065], substring_i: 747, result: 102, method: None },
    Among { s: &[0x0065, 0x0161, 0x0065], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0065], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0161, 0x0065], substring_i: 768, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0161, 0x0065], substring_i: 768, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0161, 0x0065], substring_i: 768, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0161, 0x0065], substring_i: 768, result: 90, method: None },
    Among { s: &[0x006F, 0x0161, 0x0065], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0161, 0x0065], substring_i: 773, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0161, 0x0065], substring_i: 773, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0161, 0x0065], substring_i: 773, result: 112, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x0067], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0065, 0x0067], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0065, 0x0067], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: 784, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: 784, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0065, 0x0067], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0065, 0x0067], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065, 0x0067], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x0065, 0x0067], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0065, 0x0067], substring_i: 805, result: 10, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x0067], substring_i: 805, result: 87, method: None },
    Among { s: &[0x0073, 0x006E, 0x0065, 0x0067], substring_i: 805, result: 159, method: None },
    Among { s: &[0x0161, 0x006E, 0x0065, 0x0067], substring_i: 805, result: 88, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065, 0x0067], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x0067], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x0067], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0065, 0x0067], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x0067], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0065, 0x0067], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x0065, 0x0067], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0065, 0x0067], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0065, 0x0067], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x0065, 0x0067], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x0067], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x0067], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x0067], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x0067], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x0067], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x0067], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x0067], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x0067], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x0067], substring_i: 827, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x0067], substring_i: 827, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x0067], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x006F, 0x0067], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x0067], substring_i: 831, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x0067], substring_i: 831, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x0067], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0067], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x0067], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x0067], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x0067], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x0067], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x0067], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x0067], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x0067], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x0067], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x0067], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x0067], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x0067], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0068], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0068], substring_i: 847, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068], substring_i: 847, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068], substring_i: 847, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068], substring_i: 847, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0068], substring_i: 847, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0068], substring_i: 847, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0068], substring_i: 847, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0068], substring_i: 847, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0068], substring_i: 847, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0068], substring_i: 847, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0068], substring_i: 847, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0068], substring_i: 847, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0068], substring_i: 847, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0068], substring_i: 847, result: 102, method: None },
    Among { s: &[0x0069, 0x0068], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0068], substring_i: 862, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0069, 0x0068], substring_i: 862, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0069, 0x0068], substring_i: 862, result: 126, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0068], substring_i: 865, result: 121, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 871, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 871, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x0068], substring_i: 862, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x0068], substring_i: 862, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x0068], substring_i: 890, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x0068], substring_i: 890, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x0068], substring_i: 862, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x0068], substring_i: 862, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0069, 0x0068], substring_i: 894, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0069, 0x0068], substring_i: 894, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x0068], substring_i: 862, result: 123, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0068], substring_i: 897, result: 127, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0068], substring_i: 862, result: 120, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0068], substring_i: 862, result: 118, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x0068], substring_i: 862, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x0068], substring_i: 862, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x0068], substring_i: 862, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x0068], substring_i: 862, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0068], substring_i: 862, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0068], substring_i: 862, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0068], substring_i: 862, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x0069, 0x0068], substring_i: 862, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0069, 0x0068], substring_i: 862, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0069, 0x0068], substring_i: 862, result: 16, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0068], substring_i: 862, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0068], substring_i: 862, result: 117, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x0068], substring_i: 862, result: 91, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0068], substring_i: 913, result: 90, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0068], substring_i: -1, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0068], substring_i: -1, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0068], substring_i: -1, result: 112, method: None },
    Among { s: &[0x0061, 0x0063, 0x0075, 0x0068], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0075, 0x0068], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0075, 0x0068], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x0107, 0x0075, 0x0068], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0075, 0x0068], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0075, 0x0068], substring_i: -1, result: 16, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x0063, 0x0069], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0069, 0x0065, 0x0063, 0x0069], substring_i: -1, result: 162, method: None },
    Among { s: &[0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 161, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 155, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 156, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 138, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 139, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 140, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 144, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 145, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 146, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 927, result: 147, method: None },
    Among { s: &[0x0075, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 157, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 937, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0075, 0x0063, 0x0069], substring_i: 937, result: 155, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 121, method: None },
    Among { s: &[0x006E, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 164, method: None },
    Among { s: &[0x0065, 0x0074, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 153, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0075, 0x0063, 0x0069], substring_i: -1, result: 136, method: None },
    Among { s: &[0x0067, 0x0069], substring_i: -1, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x0069], substring_i: 944, result: 18, method: None },
    Among { s: &[0x0061, 0x006A, 0x0069], substring_i: -1, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0069], substring_i: 946, result: 29, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 39, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0069], substring_i: 962, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0069], substring_i: 962, result: 2, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 35, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0069], substring_i: 965, result: 83, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069], substring_i: 968, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069], substring_i: 968, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069], substring_i: 968, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069], substring_i: 968, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0069], substring_i: 968, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 43, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0069], substring_i: 976, result: 123, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 44, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0069], substring_i: 978, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069], substring_i: 978, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069], substring_i: 978, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0069], substring_i: 978, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 80, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 45, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 91, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0069], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069], substring_i: 994, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069], substring_i: 994, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x0069], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 47, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 114, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 46, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006C, 0x0069], substring_i: 1007, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006C, 0x0069], substring_i: 1007, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006C, 0x0069], substring_i: 1007, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006C, 0x0069], substring_i: 997, result: 102, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x0069], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 118, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 48, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006C, 0x0069], substring_i: 1018, result: 90, method: None },
    Among { s: &[0x006F, 0x006C, 0x0069], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0061, 0x0073, 0x006C, 0x0069], substring_i: -1, result: 115, method: None },
    Among { s: &[0x006E, 0x0075, 0x006C, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x0069], substring_i: -1, result: 52, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0069], substring_i: -1, result: 51, method: None },
    Among { s: &[0x006E, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069], substring_i: 1033, result: 10, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 128, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006E, 0x0069], substring_i: 1034, result: 102, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006E, 0x0069], substring_i: 1033, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065, 0x006E, 0x0069], substring_i: 1033, result: 121, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x006E, 0x0069], substring_i: 1033, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065, 0x006E, 0x0069], substring_i: 1033, result: 117, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069], substring_i: 1033, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0069], substring_i: 1047, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0069], substring_i: 1047, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x0069], substring_i: 1033, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0069], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0069], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0069], substring_i: -1, result: 152, method: None },
    Among { s: &[0x0069, 0x0073, 0x0069], substring_i: -1, result: 154, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0076, 0x0073, 0x0069], substring_i: -1, result: 161, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1065, result: 128, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1065, result: 155, method: None },
    Among { s: &[0x0074, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1065, result: 160, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1068, result: 153, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1068, result: 141, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1068, result: 142, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0076, 0x0073, 0x0069], substring_i: 1068, result: 143, method: None },
    Among { s: &[0x0069, 0x0076, 0x0073, 0x0069], substring_i: -1, result: 162, method: None },
    Among { s: &[0x006E, 0x0069, 0x0076, 0x0073, 0x0069], substring_i: 1073, result: 158, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0076, 0x0073, 0x0069], substring_i: 1073, result: 127, method: None },
    Among { s: &[0x006E, 0x0075, 0x0076, 0x0073, 0x0069], substring_i: -1, result: 164, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 114, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 69, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: 1087, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: 1087, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0074, 0x0069], substring_i: 1087, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0074, 0x0069], substring_i: 1077, result: 102, method: None },
    Among { s: &[0x0065, 0x0074, 0x0069], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 118, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 93, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0074, 0x0069], substring_i: 1098, result: 90, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0069], substring_i: -1, result: 74, method: None },
    Among { s: &[0x006E, 0x0075, 0x0074, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1116, result: 109, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 31, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065, 0x0076, 0x0069], substring_i: 1117, result: 29, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0067, 0x006F, 0x0076, 0x0069], substring_i: 1125, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F, 0x0076, 0x0069], substring_i: 1126, result: 17, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x0069], substring_i: 1125, result: 82, method: None },
    Among { s: &[0x006F, 0x006C, 0x006F, 0x0076, 0x0069], substring_i: 1128, result: 49, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x0069], substring_i: 1125, result: 81, method: None },
    Among { s: &[0x006F, 0x006E, 0x006F, 0x0076, 0x0069], substring_i: 1125, result: 12, method: None },
    Among { s: &[0x0069, 0x0065, 0x0107, 0x0069], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x0107, 0x0069], substring_i: -1, result: 101, method: None },
    Among { s: &[0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 105, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 108, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1134, result: 99, method: None },
    Among { s: &[0x0075, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: -1, result: 25, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1144, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0075, 0x0107, 0x0069], substring_i: 1144, result: 117, method: None },
    Among { s: &[0x006E, 0x0075, 0x0107, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0065, 0x0074, 0x0075, 0x0107, 0x0069], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0075, 0x0107, 0x0069], substring_i: -1, result: 115, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069], substring_i: -1, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069], substring_i: -1, result: 117, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0069], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0069], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0069], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0076, 0x0161, 0x0069], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1162, result: 100, method: None },
    Among { s: &[0x0074, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1162, result: 113, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1164, result: 70, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1164, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1164, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1164, result: 112, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0076, 0x0161, 0x0069], substring_i: 1162, result: 102, method: None },
    Among { s: &[0x0069, 0x0076, 0x0161, 0x0069], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006E, 0x0069, 0x0076, 0x0161, 0x0069], substring_i: 1170, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0076, 0x0161, 0x0069], substring_i: 1170, result: 90, method: None },
    Among { s: &[0x006E, 0x0075, 0x0076, 0x0161, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006A], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A], substring_i: 1174, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006A], substring_i: 1174, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A], substring_i: 1174, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A], substring_i: 1174, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A], substring_i: 1174, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A], substring_i: 1174, result: 99, method: None },
    Among { s: &[0x0069, 0x006A], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x006A], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x006A], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x006A], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: 1189, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: 1189, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x006A], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x006A], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x006A], substring_i: 1207, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x006A], substring_i: 1207, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x006F, 0x006A], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x006A], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x006F, 0x006A], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x006A], substring_i: 1212, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x006A], substring_i: 1212, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x006A], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x006A], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x006A], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x006A], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x006A], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x006A], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x006A], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x006A], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x006A], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x006A], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x006A], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x006A], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x006A], substring_i: -1, result: 91, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A], substring_i: -1, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A], substring_i: -1, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A], substring_i: -1, result: 117, method: None },
    Among { s: &[0x0061, 0x006C], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006C], substring_i: 1231, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006C], substring_i: 1231, result: 105, method: None },
    Among { s: &[0x0065, 0x006C], substring_i: -1, result: 119, method: None },
    Among { s: &[0x0069, 0x006C], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x006D], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006D], substring_i: 1236, result: 128, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006D], substring_i: 1236, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006D], substring_i: 1236, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006D], substring_i: 1236, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006D], substring_i: 1236, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006D], substring_i: 1236, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006D], substring_i: 1236, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006D], substring_i: 1236, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006D], substring_i: 1236, result: 102, method: None },
    Among { s: &[0x0065, 0x006D], substring_i: -1, result: 119, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006D], substring_i: 1246, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0065, 0x006D], substring_i: 1246, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0065, 0x006D], substring_i: 1246, result: 126, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D], substring_i: 1246, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D], substring_i: 1246, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D], substring_i: 1246, result: 112, method: None },
    Among { s: &[0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 104, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 26, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 31, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 108, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 27, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0065, 0x006D], substring_i: 1253, result: 29, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 116, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 123, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1268, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1268, result: 2, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 24, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1271, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 13, method: None },
    Among { s: &[0x0072, 0x0061, 0x0072, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 21, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 23, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1275, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 93, method: None },
    Among { s: &[0x006F, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 22, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0065, 0x006D], substring_i: 1263, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 85, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 114, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 86, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065, 0x006D], substring_i: 1246, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0065, 0x006D], substring_i: 1292, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065, 0x006D], substring_i: 1292, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0065, 0x006D], substring_i: 1292, result: 117, method: None },
    Among { s: &[0x006B, 0x0065, 0x006D], substring_i: 1246, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0065, 0x006D], substring_i: 1296, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0065, 0x006D], substring_i: 1296, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065, 0x006D], substring_i: 1246, result: 83, method: None },
    Among { s: &[0x006E, 0x0065, 0x006D], substring_i: 1246, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0065, 0x006D], substring_i: 1300, result: 10, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D], substring_i: 1301, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D], substring_i: 1301, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D], substring_i: 1301, result: 112, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x006D], substring_i: 1300, result: 87, method: None },
    Among { s: &[0x0073, 0x006E, 0x0065, 0x006D], substring_i: 1300, result: 159, method: None },
    Among { s: &[0x0161, 0x006E, 0x0065, 0x006D], substring_i: 1300, result: 88, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 152, method: None },
    Among { s: &[0x0069, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 154, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065, 0x006D], substring_i: 1246, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 120, method: None },
    Among { s: &[0x0065, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 94, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 151, method: None },
    Among { s: &[0x0069, 0x0161, 0x0074, 0x0065, 0x006D], substring_i: 1246, result: 75, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x006D], substring_i: 1246, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0065, 0x006D], substring_i: 1246, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x006D], substring_i: 1246, result: 79, method: None },
    Among { s: &[0x0061, 0x0107, 0x0065, 0x006D], substring_i: 1246, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0065, 0x006D], substring_i: 1246, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0065, 0x006D], substring_i: 1246, result: 16, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x0065, 0x006D], substring_i: 1246, result: 91, method: None },
    Among { s: &[0x0069, 0x006D], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006D], substring_i: 1341, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0069, 0x006D], substring_i: 1341, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0069, 0x006D], substring_i: 1341, result: 126, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006D], substring_i: 1344, result: 121, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1350, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1350, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006D], substring_i: 1341, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006D], substring_i: 1341, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006D], substring_i: 1369, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006D], substring_i: 1369, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006D], substring_i: 1341, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006D], substring_i: 1341, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0069, 0x006D], substring_i: 1373, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0069, 0x006D], substring_i: 1373, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006D], substring_i: 1341, result: 123, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006D], substring_i: 1376, result: 127, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006D], substring_i: 1341, result: 120, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006D], substring_i: 1341, result: 118, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006D], substring_i: 1341, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006D], substring_i: 1341, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006D], substring_i: 1341, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006D], substring_i: 1341, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006D], substring_i: 1341, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006D], substring_i: 1341, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006D], substring_i: 1341, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x0069, 0x006D], substring_i: 1341, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0069, 0x006D], substring_i: 1341, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0069, 0x006D], substring_i: 1341, result: 16, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006D], substring_i: 1341, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006D], substring_i: 1341, result: 117, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006D], substring_i: 1341, result: 91, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006D], substring_i: 1392, result: 90, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x006D], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x006D], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x006D], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0067, 0x006F, 0x006D], substring_i: -1, result: 20, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x006F, 0x006D], substring_i: 1397, result: 19, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F, 0x006D], substring_i: 1397, result: 18, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 39, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 35, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 36, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: 1407, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: 1407, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: 1407, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: 1407, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: 1407, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 43, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 44, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 45, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x006D], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x006D], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x006D], substring_i: 1423, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x006D], substring_i: 1423, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x006F, 0x006D], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x006F, 0x006D], substring_i: 1426, result: 47, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x006F, 0x006D], substring_i: 1426, result: 46, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x006D], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x006F, 0x006D], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x006F, 0x006D], substring_i: 1430, result: 48, method: None },
    Among { s: &[0x006F, 0x006C, 0x006F, 0x006D], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x006F, 0x006D], substring_i: -1, result: 52, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x006F, 0x006D], substring_i: -1, result: 51, method: None },
    Among { s: &[0x006E, 0x006F, 0x006D], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x006F, 0x006D], substring_i: 1435, result: 10, method: None },
    Among { s: &[0x0069, 0x006E, 0x006F, 0x006D], substring_i: 1435, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x006D], substring_i: 1437, result: 137, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006E, 0x006F, 0x006D], substring_i: 1437, result: 10, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x006D], substring_i: 1437, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x006F, 0x006D], substring_i: 1435, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x006F, 0x006D], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x006F, 0x006D], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x006D], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x006F, 0x006D], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0069, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 58, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x006D], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x006F, 0x006D], substring_i: 1456, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x006F, 0x006D], substring_i: 1456, result: 69, method: None },
    Among { s: &[0x0065, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x006F, 0x006D], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 80, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x006F, 0x006D], substring_i: 1470, result: 82, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x006F, 0x006D], substring_i: 1470, result: 81, method: None },
    Among { s: &[0x0073, 0x0074, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0161, 0x0074, 0x0076, 0x006F, 0x006D], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x006D], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x006D], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x006D], substring_i: -1, result: 16, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x006D], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006E], substring_i: 1488, result: 128, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006E], substring_i: 1488, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006E], substring_i: 1488, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E], substring_i: 1488, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006E], substring_i: 1488, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006E], substring_i: 1488, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006E], substring_i: 1488, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006E], substring_i: 1488, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006E], substring_i: 1488, result: 102, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006E], substring_i: -1, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065, 0x006E], substring_i: -1, result: 121, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x006E], substring_i: -1, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065, 0x006E], substring_i: -1, result: 117, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006E], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0061, 0x006F], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006F], substring_i: 1503, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006F], substring_i: 1503, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006F], substring_i: 1503, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006F], substring_i: 1503, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x006F], substring_i: 1503, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006F], substring_i: 1503, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006F], substring_i: 1503, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006F], substring_i: 1503, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006F], substring_i: 1511, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006F], substring_i: 1511, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006F], substring_i: 1511, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006F], substring_i: 1503, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006F], substring_i: 1503, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006F], substring_i: 1503, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x006F], substring_i: 1503, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006F], substring_i: 1503, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006F], substring_i: 1503, result: 102, method: None },
    Among { s: &[0x0067, 0x006F], substring_i: -1, result: 20, method: None },
    Among { s: &[0x0075, 0x0067, 0x006F], substring_i: 1521, result: 18, method: None },
    Among { s: &[0x0069, 0x006F], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006F], substring_i: 1523, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006F], substring_i: 1523, result: 121, method: None },
    Among { s: &[0x006C, 0x0069, 0x006F], substring_i: 1523, result: 24, method: None },
    Among { s: &[0x006E, 0x0069, 0x006F], substring_i: 1523, result: 103, method: None },
    Among { s: &[0x0072, 0x0061, 0x0072, 0x0069, 0x006F], substring_i: 1523, result: 21, method: None },
    Among { s: &[0x0073, 0x0069, 0x006F], substring_i: 1523, result: 23, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006F], substring_i: 1529, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006F], substring_i: 1523, result: 118, method: None },
    Among { s: &[0x006F, 0x0074, 0x0069, 0x006F], substring_i: 1523, result: 22, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006F], substring_i: 1523, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006F], substring_i: 1523, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006F], substring_i: 1523, result: 90, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 39, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 35, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 36, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 42, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 43, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 44, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 45, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x006F], substring_i: -1, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F], substring_i: 1554, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F], substring_i: 1554, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x006F], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 47, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 114, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 46, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006C, 0x006F], substring_i: 1567, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006C, 0x006F], substring_i: 1567, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006C, 0x006F], substring_i: 1567, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006C, 0x006F], substring_i: 1557, result: 102, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x006F], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006C, 0x006F], substring_i: 1578, result: 90, method: None },
    Among { s: &[0x0061, 0x0073, 0x006C, 0x006F], substring_i: -1, result: 115, method: None },
    Among { s: &[0x006E, 0x0075, 0x006C, 0x006F], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006D, 0x006F], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 128, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 52, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006D, 0x006F], substring_i: 1591, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006D, 0x006F], substring_i: 1591, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006D, 0x006F], substring_i: 1589, result: 102, method: None },
    Among { s: &[0x0065, 0x006D, 0x006F], substring_i: -1, result: 119, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 112, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 116, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 114, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1609, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1609, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0065, 0x006D, 0x006F], substring_i: 1609, result: 117, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 51, method: None },
    Among { s: &[0x006E, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D, 0x006F], substring_i: 1614, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D, 0x006F], substring_i: 1614, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x006D, 0x006F], substring_i: 1614, result: 112, method: None },
    Among { s: &[0x0065, 0x0074, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 70, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x006D, 0x006F], substring_i: 1600, result: 115, method: None },
    Among { s: &[0x0069, 0x006D, 0x006F], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006D, 0x006F], substring_i: 1623, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006D, 0x006F], substring_i: 1623, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0069, 0x006D, 0x006F], substring_i: 1623, result: 112, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 127, method: None },
    Among { s: &[0x0065, 0x0074, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 70, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x006D, 0x006F], substring_i: 1628, result: 118, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 115, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x006D, 0x006F], substring_i: 1620, result: 90, method: None },
    Among { s: &[0x0061, 0x006A, 0x006D, 0x006F], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1636, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1636, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1636, result: 108, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A, 0x006D, 0x006F], substring_i: 1634, result: 99, method: None },
    Among { s: &[0x0069, 0x006A, 0x006D, 0x006F], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0075, 0x006A, 0x006D, 0x006F], substring_i: -1, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x006D, 0x006F], substring_i: 1645, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x006D, 0x006F], substring_i: 1645, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x006D, 0x006F], substring_i: 1645, result: 117, method: None },
    Among { s: &[0x0061, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0073, 0x006D, 0x006F], substring_i: 1649, result: 102, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 103, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0073, 0x006D, 0x006F], substring_i: 1664, result: 90, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x006F, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 112, method: None },
    Among { s: &[0x006E, 0x0075, 0x0073, 0x006D, 0x006F], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006E, 0x006F], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x006F], substring_i: 1677, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 128, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006E, 0x006F], substring_i: 1678, result: 102, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006E, 0x006F], substring_i: 1677, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0065, 0x006E, 0x006F], substring_i: 1677, result: 121, method: None },
    Among { s: &[0x0061, 0x010D, 0x0065, 0x006E, 0x006F], substring_i: 1677, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0065, 0x006E, 0x006F], substring_i: 1677, result: 117, method: None },
    Among { s: &[0x0069, 0x006E, 0x006F], substring_i: 1677, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F], substring_i: 1691, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F], substring_i: 1691, result: 89, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x006F], substring_i: 1694, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x006F], substring_i: 1694, result: 69, method: None },
    Among { s: &[0x0065, 0x0074, 0x006F], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x006F], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x006F], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x006F], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x006F], substring_i: -1, result: 74, method: None },
    Among { s: &[0x006E, 0x0075, 0x0074, 0x006F], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006E, 0x0075, 0x006F], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0073, 0x0074, 0x0076, 0x006F], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0161, 0x0074, 0x0076, 0x006F], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0073], substring_i: -1, result: 161, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0073], substring_i: 1713, result: 128, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0073], substring_i: 1713, result: 155, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0073], substring_i: 1713, result: 156, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073], substring_i: 1713, result: 160, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0073], substring_i: 1713, result: 144, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0073], substring_i: 1713, result: 145, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0073], substring_i: 1713, result: 146, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0073], substring_i: 1713, result: 147, method: None },
    Among { s: &[0x0065, 0x0073], substring_i: -1, result: 163, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0073], substring_i: 1722, result: 141, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0073], substring_i: 1722, result: 142, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0073], substring_i: 1722, result: 143, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 138, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 139, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 140, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 162, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 150, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065, 0x0073], substring_i: 1722, result: 157, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0065, 0x0073], substring_i: 1731, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065, 0x0073], substring_i: 1731, result: 155, method: None },
    Among { s: &[0x006E, 0x0065, 0x0073], substring_i: 1722, result: 164, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0073], substring_i: 1734, result: 141, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0073], substring_i: 1734, result: 142, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0073], substring_i: 1734, result: 143, method: None },
    Among { s: &[0x0065, 0x0074, 0x0065, 0x0073], substring_i: 1722, result: 153, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x0073], substring_i: 1722, result: 136, method: None },
    Among { s: &[0x0069, 0x0073], substring_i: -1, result: 162, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0073], substring_i: 1740, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0073], substring_i: 1740, result: 121, method: None },
    Among { s: &[0x006E, 0x0069, 0x0073], substring_i: 1740, result: 158, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0073], substring_i: 1740, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0073], substring_i: 1740, result: 149, method: None },
    Among { s: &[0x0061, 0x0074], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0074], substring_i: 1746, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074], substring_i: 1746, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074], substring_i: 1746, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0074], substring_i: 1746, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0074], substring_i: 1746, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0074], substring_i: 1746, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0074], substring_i: 1746, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074], substring_i: 1746, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0074], substring_i: 1754, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0074], substring_i: 1754, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0074], substring_i: 1754, result: 112, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0074], substring_i: 1746, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0074], substring_i: 1746, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0074], substring_i: 1746, result: 98, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x0076, 0x0061, 0x0074], substring_i: 1760, result: 100, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0074], substring_i: 1746, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0074], substring_i: 1746, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0074], substring_i: 1746, result: 102, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x0074], substring_i: 1765, result: 124, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0069, 0x0074], substring_i: 1765, result: 121, method: None },
    Among { s: &[0x0072, 0x006F, 0x0073, 0x0069, 0x0074], substring_i: 1765, result: 127, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0074], substring_i: 1765, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0074], substring_i: 1765, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0074], substring_i: 1765, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0074], substring_i: 1765, result: 90, method: None },
    Among { s: &[0x006E, 0x0075, 0x0074], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0075], substring_i: -1, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0075], substring_i: -1, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0075], substring_i: -1, result: 112, method: None },
    Among { s: &[0x0067, 0x0075], substring_i: -1, result: 20, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0075], substring_i: 1777, result: 19, method: None },
    Among { s: &[0x0075, 0x0067, 0x0075], substring_i: 1777, result: 18, method: None },
    Among { s: &[0x0061, 0x0068, 0x0075], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 128, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 108, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 114, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 105, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 98, method: None },
    Among { s: &[0x006F, 0x0076, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 76, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0068, 0x0075], substring_i: 1780, result: 102, method: None },
    Among { s: &[0x0061, 0x006A, 0x0075], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0063, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 26, method: None },
    Among { s: &[0x0061, 0x0063, 0x0061, 0x006A, 0x0075], substring_i: 1795, result: 128, method: None },
    Among { s: &[0x006C, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 30, method: None },
    Among { s: &[0x0072, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 31, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006A, 0x0075], substring_i: 1798, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x006A, 0x0075], substring_i: 1798, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 113, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075], substring_i: 1801, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075], substring_i: 1801, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0075], substring_i: 1801, result: 108, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 99, method: None },
    Among { s: &[0x0107, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 28, method: None },
    Among { s: &[0x010D, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 27, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x006A, 0x0075], substring_i: 1810, result: 102, method: None },
    Among { s: &[0x0111, 0x0061, 0x006A, 0x0075], substring_i: 1794, result: 29, method: None },
    Among { s: &[0x0069, 0x006A, 0x0075], substring_i: -1, result: 116, method: None },
    Among { s: &[0x0062, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 32, method: None },
    Among { s: &[0x0063, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 33, method: None },
    Among { s: &[0x0064, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 34, method: None },
    Among { s: &[0x0066, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 40, method: None },
    Among { s: &[0x0067, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 39, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 95, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 24, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0075], substring_i: 1824, result: 83, method: None },
    Among { s: &[0x006D, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 37, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 13, method: None },
    Among { s: &[0x0067, 0x0061, 0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1827, result: 9, method: None },
    Among { s: &[0x006D, 0x0061, 0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1827, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1827, result: 7, method: None },
    Among { s: &[0x0072, 0x0061, 0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1827, result: 8, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E, 0x0069, 0x006A, 0x0075], substring_i: 1827, result: 5, method: None },
    Among { s: &[0x0070, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 41, method: None },
    Among { s: &[0x0072, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 42, method: None },
    Among { s: &[0x0072, 0x0061, 0x0072, 0x0069, 0x006A, 0x0075], substring_i: 1834, result: 21, method: None },
    Among { s: &[0x0073, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 23, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0075], substring_i: 1836, result: 123, method: None },
    Among { s: &[0x0074, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 44, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0075], substring_i: 1838, result: 120, method: None },
    Among { s: &[0x006F, 0x0074, 0x0069, 0x006A, 0x0075], substring_i: 1838, result: 22, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 80, method: None },
    Among { s: &[0x007A, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 45, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 91, method: None },
    Among { s: &[0x017E, 0x0069, 0x006A, 0x0075], substring_i: 1813, result: 38, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0075], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0075], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0075], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0075], substring_i: -1, result: 86, method: None },
    Among { s: &[0x0075, 0x006A, 0x0075], substring_i: -1, result: 25, method: None },
    Among { s: &[0x006C, 0x0075, 0x0063, 0x0075, 0x006A, 0x0075], substring_i: 1852, result: 121, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0075], substring_i: 1852, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0075], substring_i: 1852, result: 117, method: None },
    Among { s: &[0x006B, 0x0075], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0075], substring_i: 1856, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0075], substring_i: 1856, result: 2, method: None },
    Among { s: &[0x0061, 0x006C, 0x0075], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x006A, 0x0061, 0x006C, 0x0075], substring_i: 1859, result: 47, method: None },
    Among { s: &[0x006E, 0x0061, 0x006C, 0x0075], substring_i: 1859, result: 46, method: None },
    Among { s: &[0x0065, 0x006C, 0x0075], substring_i: -1, result: 83, method: None },
    Among { s: &[0x0069, 0x006C, 0x0075], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006F, 0x007A, 0x0069, 0x006C, 0x0075], substring_i: 1863, result: 48, method: None },
    Among { s: &[0x006F, 0x006C, 0x0075], substring_i: -1, result: 50, method: None },
    Among { s: &[0x0072, 0x0061, 0x006D, 0x0075], substring_i: -1, result: 52, method: None },
    Among { s: &[0x0061, 0x0063, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: 1874, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: 1874, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 80, method: None },
    Among { s: &[0x006F, 0x0161, 0x0069, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x0065, 0x006D, 0x0075], substring_i: 1893, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x0065, 0x006D, 0x0075], substring_i: 1893, result: 2, method: None },
    Among { s: &[0x006C, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 51, method: None },
    Among { s: &[0x0065, 0x006C, 0x0065, 0x006D, 0x0075], substring_i: 1896, result: 83, method: None },
    Among { s: &[0x006E, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0065, 0x006D, 0x0075], substring_i: 1898, result: 10, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x006D, 0x0075], substring_i: 1898, result: 87, method: None },
    Among { s: &[0x0073, 0x006E, 0x0065, 0x006D, 0x0075], substring_i: 1898, result: 159, method: None },
    Among { s: &[0x0161, 0x006E, 0x0065, 0x006D, 0x0075], substring_i: 1898, result: 88, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x0065, 0x006D, 0x0075], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0063, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 124, method: None },
    Among { s: &[0x0065, 0x0063, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 125, method: None },
    Among { s: &[0x0075, 0x0063, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 126, method: None },
    Among { s: &[0x0061, 0x006E, 0x006A, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 84, method: None },
    Among { s: &[0x0065, 0x006E, 0x006A, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 85, method: None },
    Among { s: &[0x0073, 0x006E, 0x006A, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 122, method: None },
    Among { s: &[0x0161, 0x006E, 0x006A, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 86, method: None },
    Among { s: &[0x006B, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F, 0x006D, 0x0075], substring_i: 1923, result: 1, method: None },
    Among { s: &[0x0161, 0x006B, 0x006F, 0x006D, 0x0075], substring_i: 1923, result: 2, method: None },
    Among { s: &[0x0065, 0x006C, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 83, method: None },
    Among { s: &[0x006E, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x006F, 0x006D, 0x0075], substring_i: 1927, result: 137, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x006F, 0x006D, 0x0075], substring_i: 1927, result: 89, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0061, 0x0076, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 80, method: None },
    Among { s: &[0x0061, 0x0107, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 14, method: None },
    Among { s: &[0x0065, 0x0107, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0075, 0x0107, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006F, 0x0161, 0x006F, 0x006D, 0x0075], substring_i: -1, result: 91, method: None },
    Among { s: &[0x006E, 0x0075], substring_i: -1, result: 13, method: None },
    Among { s: &[0x0061, 0x006E, 0x0075], substring_i: 1943, result: 10, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0075], substring_i: 1944, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0075], substring_i: 1944, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0075], substring_i: 1944, result: 112, method: None },
    Among { s: &[0x0069, 0x006E, 0x0075], substring_i: 1943, result: 11, method: None },
    Among { s: &[0x0063, 0x0069, 0x006E, 0x0075], substring_i: 1948, result: 137, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006E, 0x0075], substring_i: 1948, result: 10, method: None },
    Among { s: &[0x010D, 0x0069, 0x006E, 0x0075], substring_i: 1948, result: 89, method: None },
    Among { s: &[0x006F, 0x006E, 0x0075], substring_i: 1943, result: 12, method: None },
    Among { s: &[0x0061, 0x0072, 0x0075], substring_i: -1, result: 53, method: None },
    Among { s: &[0x0064, 0x0072, 0x0075], substring_i: -1, result: 54, method: None },
    Among { s: &[0x0065, 0x0072, 0x0075], substring_i: -1, result: 55, method: None },
    Among { s: &[0x006F, 0x0072, 0x0075], substring_i: -1, result: 56, method: None },
    Among { s: &[0x0062, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 135, method: None },
    Among { s: &[0x0067, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 131, method: None },
    Among { s: &[0x006A, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 129, method: None },
    Among { s: &[0x006B, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 133, method: None },
    Among { s: &[0x006E, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 132, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 130, method: None },
    Among { s: &[0x0076, 0x0061, 0x0073, 0x0075], substring_i: -1, result: 134, method: None },
    Among { s: &[0x0065, 0x0073, 0x0075], substring_i: -1, result: 57, method: None },
    Among { s: &[0x0069, 0x0073, 0x0075], substring_i: -1, result: 58, method: None },
    Among { s: &[0x006F, 0x0073, 0x0075], substring_i: -1, result: 123, method: None },
    Among { s: &[0x0061, 0x0074, 0x0075], substring_i: -1, result: 120, method: None },
    Among { s: &[0x0069, 0x006B, 0x0061, 0x0074, 0x0075], substring_i: 1967, result: 68, method: None },
    Among { s: &[0x006C, 0x0061, 0x0074, 0x0075], substring_i: 1967, result: 69, method: None },
    Among { s: &[0x0065, 0x0074, 0x0075], substring_i: -1, result: 70, method: None },
    Among { s: &[0x0065, 0x0076, 0x0069, 0x0074, 0x0075], substring_i: -1, result: 92, method: None },
    Among { s: &[0x006F, 0x0076, 0x0069, 0x0074, 0x0075], substring_i: -1, result: 93, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0075], substring_i: -1, result: 94, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0075], substring_i: -1, result: 71, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0075], substring_i: -1, result: 72, method: None },
    Among { s: &[0x006B, 0x0073, 0x0074, 0x0075], substring_i: -1, result: 73, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0075], substring_i: -1, result: 74, method: None },
    Among { s: &[0x0069, 0x0161, 0x0074, 0x0075], substring_i: -1, result: 75, method: None },
    Among { s: &[0x0061, 0x0076, 0x0075], substring_i: -1, result: 77, method: None },
    Among { s: &[0x0065, 0x0076, 0x0075], substring_i: -1, result: 78, method: None },
    Among { s: &[0x0069, 0x0076, 0x0075], substring_i: -1, result: 79, method: None },
    Among { s: &[0x006F, 0x0076, 0x0075], substring_i: -1, result: 80, method: None },
    Among { s: &[0x006C, 0x006F, 0x0076, 0x0075], substring_i: 1982, result: 82, method: None },
    Among { s: &[0x006D, 0x006F, 0x0076, 0x0075], substring_i: 1982, result: 81, method: None },
    Among { s: &[0x0073, 0x0074, 0x0076, 0x0075], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0161, 0x0074, 0x0076, 0x0075], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0062, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 63, method: None },
    Among { s: &[0x0067, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 64, method: None },
    Among { s: &[0x006A, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 61, method: None },
    Among { s: &[0x006B, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 62, method: None },
    Among { s: &[0x006E, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 60, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 59, method: None },
    Among { s: &[0x0076, 0x0061, 0x0161, 0x0075], substring_i: -1, result: 65, method: None },
    Among { s: &[0x0065, 0x0161, 0x0075], substring_i: -1, result: 66, method: None },
    Among { s: &[0x0069, 0x0161, 0x0075], substring_i: -1, result: 67, method: None },
    Among { s: &[0x006F, 0x0161, 0x0075], substring_i: -1, result: 91, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0076], substring_i: -1, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0076], substring_i: -1, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0076], substring_i: -1, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0076], substring_i: -1, result: 99, method: None },
    Among { s: &[0x006B, 0x006F, 0x0076], substring_i: -1, result: 95, method: None },
    Among { s: &[0x0061, 0x0161], substring_i: -1, result: 104, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0161], substring_i: 2002, result: 100, method: None },
    Among { s: &[0x0075, 0x0072, 0x0061, 0x0161], substring_i: 2002, result: 105, method: None },
    Among { s: &[0x0074, 0x0061, 0x0161], substring_i: 2002, result: 113, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061, 0x0161], substring_i: 2002, result: 97, method: None },
    Among { s: &[0x0065, 0x0076, 0x0061, 0x0161], substring_i: 2002, result: 96, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061, 0x0161], substring_i: 2002, result: 98, method: None },
    Among { s: &[0x0075, 0x0076, 0x0061, 0x0161], substring_i: 2002, result: 99, method: None },
    Among { s: &[0x0061, 0x010D, 0x0061, 0x0161], substring_i: 2002, result: 102, method: None },
    Among { s: &[0x0065, 0x0161], substring_i: -1, result: 119, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0161], substring_i: 2011, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0161], substring_i: 2011, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x0064, 0x0065, 0x0161], substring_i: 2011, result: 112, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 106, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 107, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 108, method: None },
    Among { s: &[0x0069, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 116, method: None },
    Among { s: &[0x0069, 0x006E, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 114, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065, 0x0161], substring_i: 2011, result: 25, method: None },
    Among { s: &[0x0069, 0x0072, 0x0075, 0x006A, 0x0065, 0x0161], substring_i: 2020, result: 100, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0075, 0x006A, 0x0065, 0x0161], substring_i: 2020, result: 117, method: None },
    Among { s: &[0x006E, 0x0065, 0x0161], substring_i: 2011, result: 13, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0161], substring_i: 2023, result: 110, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0161], substring_i: 2023, result: 111, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0061, 0x006E, 0x0065, 0x0161], substring_i: 2023, result: 112, method: None },
    Among { s: &[0x0065, 0x0074, 0x0065, 0x0161], substring_i: 2011, result: 70, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x0161], substring_i: 2011, result: 115, method: None },
    Among { s: &[0x0069, 0x0161], substring_i: -1, result: 116, method: None },
    Among { s: &[0x006E, 0x0069, 0x0161], substring_i: 2029, result: 103, method: None },
    Among { s: &[0x006A, 0x0065, 0x0074, 0x0069, 0x0161], substring_i: 2029, result: 118, method: None },
    Among { s: &[0x0061, 0x010D, 0x0069, 0x0161], substring_i: 2029, result: 101, method: None },
    Among { s: &[0x006C, 0x0075, 0x010D, 0x0069, 0x0161], substring_i: 2029, result: 117, method: None },
    Among { s: &[0x0072, 0x006F, 0x0161, 0x0069, 0x0161], substring_i: 2029, result: 90, method: None },
];

static A_3: [Among<SerbianStemmer>; 26] = [
    Among { s: &[0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0067, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0067], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x006F, 0x0067], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x006F, 0x0067], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x006F, 0x006A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x006F, 0x006A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x006F, 0x006D], substring_i: 18, result: 1, method: None },
    Among { s: &[0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x006F], substring_i: 20, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x006F], substring_i: 20, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0075], substring_i: 24, result: 1, method: None },
];

static G_V: [u16; 3] = [17, 65, 16];
static G_SA: [u16; 15] = [65, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 128];
static G_CA: [u16; 36] = [119, 95, 23, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 136, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 16];
static G_RG: [u16; 1] = [1];

impl SerbianStemmer {
    fn r_cyr_to_lat(&mut self) -> bool {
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
                                        self.p.slice_from(&[0x0061]);
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_from(&[0x0062]);
                                        break 'sw2;
                                    }
                                    3 => {
                                        self.p.slice_from(&[0x0076]);
                                        break 'sw2;
                                    }
                                    4 => {
                                        self.p.slice_from(&[0x0067]);
                                        break 'sw2;
                                    }
                                    5 => {
                                        self.p.slice_from(&[0x0064]);
                                        break 'sw2;
                                    }
                                    6 => {
                                        self.p.slice_from(&[0x0111]);
                                        break 'sw2;
                                    }
                                    7 => {
                                        self.p.slice_from(&[0x0065]);
                                        break 'sw2;
                                    }
                                    8 => {
                                        self.p.slice_from(&[0x017E]);
                                        break 'sw2;
                                    }
                                    9 => {
                                        self.p.slice_from(&[0x007A]);
                                        break 'sw2;
                                    }
                                    10 => {
                                        self.p.slice_from(&[0x0069]);
                                        break 'sw2;
                                    }
                                    11 => {
                                        self.p.slice_from(&[0x006A]);
                                        break 'sw2;
                                    }
                                    12 => {
                                        self.p.slice_from(&[0x006B]);
                                        break 'sw2;
                                    }
                                    13 => {
                                        self.p.slice_from(&[0x006C]);
                                        break 'sw2;
                                    }
                                    14 => {
                                        self.p.slice_from(&[0x006C, 0x006A]);
                                        break 'sw2;
                                    }
                                    15 => {
                                        self.p.slice_from(&[0x006D]);
                                        break 'sw2;
                                    }
                                    16 => {
                                        self.p.slice_from(&[0x006E]);
                                        break 'sw2;
                                    }
                                    17 => {
                                        self.p.slice_from(&[0x006E, 0x006A]);
                                        break 'sw2;
                                    }
                                    18 => {
                                        self.p.slice_from(&[0x006F]);
                                        break 'sw2;
                                    }
                                    19 => {
                                        self.p.slice_from(&[0x0070]);
                                        break 'sw2;
                                    }
                                    20 => {
                                        self.p.slice_from(&[0x0072]);
                                        break 'sw2;
                                    }
                                    21 => {
                                        self.p.slice_from(&[0x0073]);
                                        break 'sw2;
                                    }
                                    22 => {
                                        self.p.slice_from(&[0x0074]);
                                        break 'sw2;
                                    }
                                    23 => {
                                        self.p.slice_from(&[0x0107]);
                                        break 'sw2;
                                    }
                                    24 => {
                                        self.p.slice_from(&[0x0075]);
                                        break 'sw2;
                                    }
                                    25 => {
                                        self.p.slice_from(&[0x0066]);
                                        break 'sw2;
                                    }
                                    26 => {
                                        self.p.slice_from(&[0x0068]);
                                        break 'sw2;
                                    }
                                    27 => {
                                        self.p.slice_from(&[0x0063]);
                                        break 'sw2;
                                    }
                                    28 => {
                                        self.p.slice_from(&[0x010D]);
                                        break 'sw2;
                                    }
                                    29 => {
                                        self.p.slice_from(&[0x0064, 0x017E]);
                                        break 'sw2;
                                    }
                                    30 => {
                                        self.p.slice_from(&[0x0161]);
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
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'golab2: loop {
                        let mut v_3: i32 = self.p.cursor;
                        'lab3: {
                            if !(self.p.in_grouping(&G_CA, 98, 382)) {
                                break 'lab3;
                            }
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x0069, 0x006A, 0x0065])) {
                                break 'lab3;
                            }
                            self.p.ket = self.p.cursor;
                            if !(self.p.in_grouping(&G_CA, 98, 382)) {
                                break 'lab3;
                            }
                            self.p.slice_from(&[0x0065]);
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
        let mut v_4: i32 = self.p.cursor;
        'lab4: {
            'lp2: loop {
                let mut v_5: i32 = self.p.cursor;
                'lab5: {
                    'golab6: loop {
                        let mut v_6: i32 = self.p.cursor;
                        'lab7: {
                            if !(self.p.in_grouping(&G_CA, 98, 382)) {
                                break 'lab7;
                            }
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x006A, 0x0065])) {
                                break 'lab7;
                            }
                            self.p.ket = self.p.cursor;
                            if !(self.p.in_grouping(&G_CA, 98, 382)) {
                                break 'lab7;
                            }
                            self.p.slice_from(&[0x0065]);
                            self.p.cursor = v_6;
                            break 'golab6;
                        }
                        self.p.cursor = v_6;
                        if self.p.cursor >= self.p.limit {
                            break 'lab5;
                        }
                        self.p.cursor += 1;
                    }
                    continue 'lp2;
                }
                self.p.cursor = v_5;
                break 'lp2;
            }
        }
        self.p.cursor = v_4;
        let mut v_7: i32 = self.p.cursor;
        'lab8: {
            'lp3: loop {
                let mut v_8: i32 = self.p.cursor;
                'lab9: {
                    'golab10: loop {
                        let mut v_9: i32 = self.p.cursor;
                        'lab11: {
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x0064, 0x006A])) {
                                break 'lab11;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.slice_from(&[0x0111]);
                            self.p.cursor = v_9;
                            break 'golab10;
                        }
                        self.p.cursor = v_9;
                        if self.p.cursor >= self.p.limit {
                            break 'lab9;
                        }
                        self.p.cursor += 1;
                    }
                    continue 'lp3;
                }
                self.p.cursor = v_8;
                break 'lp3;
            }
        }
        self.p.cursor = v_7;
        return true;
    }

    fn r_mark_regions(&mut self) -> bool {
        self.B_no_diacritics = true;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'golab1: loop {
                'lab2: {
                    if !(self.p.in_grouping(&G_SA, 263, 382)) {
                        break 'lab2;
                    }
                    break 'golab1;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            self.B_no_diacritics = false;
        }
        self.p.cursor = v_1;
        self.I_p1 = self.p.limit;
        let mut v_3: i32 = self.p.cursor;
        'lab3: {
            'golab4: loop {
                'lab5: {
                    if !(self.p.in_grouping(&G_V, 97, 117)) {
                        break 'lab5;
                    }
                    break 'golab4;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab3;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
            if self.I_p1 >= 2 {
                break 'lab3;
            }
            'golab6: loop {
                'lab7: {
                    if !(self.p.out_grouping(&G_V, 97, 117)) {
                        break 'lab7;
                    }
                    break 'golab6;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab3;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
        }
        self.p.cursor = v_3;
        let mut v_6: i32 = self.p.cursor;
        'lab8: {
            'golab9: loop {
                'lab10: {
                    if !(self.p.eq_s(&[0x0072])) {
                        break 'lab10;
                    }
                    break 'golab9;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab8;
                }
                self.p.cursor += 1;
            }
            'lab11: {
                let mut v_8: i32 = self.p.cursor;
                'lab12: {
                    if self.p.cursor < 2 {
                        break 'lab12;
                    }
                    break 'lab11;
                }
                self.p.cursor = v_8;
                'golab13: loop {
                    'lab14: {
                        if !(self.p.out_grouping(&G_RG, 114, 114)) {
                            break 'lab14;
                        }
                        break 'golab13;
                    }
                    if self.p.cursor >= self.p.limit {
                        break 'lab8;
                    }
                    self.p.cursor += 1;
                }
            }
            if (self.I_p1 - self.p.cursor) <= 1 {
                break 'lab8;
            }
            self.I_p1 = self.p.cursor;
        }
        self.p.cursor = v_6;
        return true;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_Step_1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_1);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x006C, 0x006F, 0x0067, 0x0061]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0070, 0x0065, 0x0068]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0076, 0x006F, 0x006A, 0x006B, 0x0061]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0062, 0x006F, 0x006A, 0x006B, 0x0061]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x006A, 0x0061, 0x006B]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x010D, 0x0061, 0x006A, 0x006E, 0x0069]);
                    break 'sw1;
                }
                7 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0063, 0x0061, 0x006A, 0x006E, 0x0069]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0065, 0x0072, 0x006E, 0x0069]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x006C, 0x0061, 0x0072, 0x006E, 0x0069]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x0065, 0x0073, 0x006E, 0x0069]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                12 => {
                    self.p.slice_from(&[0x0061, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                13 => {
                    self.p.slice_from(&[0x006C, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                14 => {
                    self.p.slice_from(&[0x0065, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                15 => {
                    self.p.slice_from(&[0x006F, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                16 => {
                    self.p.slice_from(&[0x0061, 0x006A, 0x006B, 0x0061]);
                    break 'sw1;
                }
                17 => {
                    self.p.slice_from(&[0x006F, 0x006A, 0x006B, 0x0061]);
                    break 'sw1;
                }
                18 => {
                    self.p.slice_from(&[0x0161, 0x0063, 0x0061]);
                    break 'sw1;
                }
                19 => {
                    self.p.slice_from(&[0x0069, 0x006E, 0x0067]);
                    break 'sw1;
                }
                20 => {
                    self.p.slice_from(&[0x0074, 0x0076, 0x0065, 0x006E, 0x0069, 0x006B]);
                    break 'sw1;
                }
                21 => {
                    self.p.slice_from(&[0x0074, 0x0065, 0x0074, 0x0069, 0x006B, 0x0061]);
                    break 'sw1;
                }
                22 => {
                    self.p.slice_from(&[0x006E, 0x0073, 0x0074, 0x0076, 0x0061]);
                    break 'sw1;
                }
                23 => {
                    self.p.slice_from(&[0x006E, 0x0069, 0x006B]);
                    break 'sw1;
                }
                24 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x006B]);
                    break 'sw1;
                }
                25 => {
                    self.p.slice_from(&[0x007A, 0x0069, 0x006B]);
                    break 'sw1;
                }
                26 => {
                    self.p.slice_from(&[0x0073, 0x006E, 0x0069, 0x006B]);
                    break 'sw1;
                }
                27 => {
                    self.p.slice_from(&[0x006B, 0x0075, 0x0073, 0x0069]);
                    break 'sw1;
                }
                28 => {
                    self.p.slice_from(&[0x006B, 0x0075, 0x0073, 0x006E, 0x0069]);
                    break 'sw1;
                }
                29 => {
                    self.p.slice_from(&[0x006B, 0x0075, 0x0073, 0x0074, 0x0076, 0x0061]);
                    break 'sw1;
                }
                30 => {
                    self.p.slice_from(&[0x0064, 0x0075, 0x0161, 0x006E, 0x0069]);
                    break 'sw1;
                }
                31 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0064, 0x0075, 0x0073, 0x006E, 0x0069]);
                    break 'sw1;
                }
                32 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x0074, 0x006E, 0x0069]);
                    break 'sw1;
                }
                33 => {
                    self.p.slice_from(&[0x0062, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                34 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                35 => {
                    self.p.slice_from(&[0x0061, 0x0076, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                36 => {
                    self.p.slice_from(&[0x0073, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                37 => {
                    self.p.slice_from(&[0x0067, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                38 => {
                    self.p.slice_from(&[0x0072, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                39 => {
                    self.p.slice_from(&[0x006E, 0x0069, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                40 => {
                    self.p.slice_from(&[0x0061, 0x006C, 0x006E, 0x0069]);
                    break 'sw1;
                }
                41 => {
                    self.p.slice_from(&[0x006F, 0x007A, 0x006E, 0x0069]);
                    break 'sw1;
                }
                42 => {
                    self.p.slice_from(&[0x0072, 0x0061, 0x0076, 0x0069]);
                    break 'sw1;
                }
                43 => {
                    self.p.slice_from(&[0x0073, 0x0074, 0x0061, 0x0076, 0x006E, 0x0069]);
                    break 'sw1;
                }
                44 => {
                    self.p.slice_from(&[0x0070, 0x0072, 0x0061, 0x0076, 0x006E, 0x0069]);
                    break 'sw1;
                }
                45 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x0076, 0x006E, 0x0069]);
                    break 'sw1;
                }
                46 => {
                    self.p.slice_from(&[0x0073, 0x0069, 0x0076, 0x006E, 0x0069]);
                    break 'sw1;
                }
                47 => {
                    self.p.slice_from(&[0x0061, 0x0074, 0x006E, 0x0069]);
                    break 'sw1;
                }
                48 => {
                    self.p.slice_from(&[0x0065, 0x006E, 0x0074, 0x0061]);
                    break 'sw1;
                }
                49 => {
                    self.p.slice_from(&[0x0074, 0x0065, 0x0074, 0x006E, 0x0069]);
                    break 'sw1;
                }
                50 => {
                    self.p.slice_from(&[0x0070, 0x006C, 0x0065, 0x0074, 0x006E, 0x0069]);
                    break 'sw1;
                }
                51 => {
                    self.p.slice_from(&[0x0161, 0x0061, 0x0076, 0x0069]);
                    break 'sw1;
                }
                52 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0073, 0x0061, 0x0076, 0x0069]);
                    break 'sw1;
                }
                53 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x0074, 0x0061]);
                    break 'sw1;
                }
                54 => {
                    self.p.slice_from(&[0x0061, 0x010D, 0x006B, 0x0061]);
                    break 'sw1;
                }
                55 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0063, 0x006B, 0x0061]);
                    break 'sw1;
                }
                56 => {
                    self.p.slice_from(&[0x0075, 0x0161, 0x006B, 0x0061]);
                    break 'sw1;
                }
                57 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0075, 0x0073, 0x006B, 0x0061]);
                    break 'sw1;
                }
                58 => {
                    self.p.slice_from(&[0x0061, 0x0074, 0x006B, 0x0061]);
                    break 'sw1;
                }
                59 => {
                    self.p.slice_from(&[0x0065, 0x0074, 0x006B, 0x0061]);
                    break 'sw1;
                }
                60 => {
                    self.p.slice_from(&[0x0069, 0x0074, 0x006B, 0x0061]);
                    break 'sw1;
                }
                61 => {
                    self.p.slice_from(&[0x006F, 0x0074, 0x006B, 0x0061]);
                    break 'sw1;
                }
                62 => {
                    self.p.slice_from(&[0x0075, 0x0074, 0x006B, 0x0061]);
                    break 'sw1;
                }
                63 => {
                    self.p.slice_from(&[0x0065, 0x0073, 0x006B, 0x006E, 0x0061]);
                    break 'sw1;
                }
                64 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x010D, 0x006E, 0x0069]);
                    break 'sw1;
                }
                65 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0074, 0x0069, 0x0063, 0x006E, 0x0069]);
                    break 'sw1;
                }
                66 => {
                    self.p.slice_from(&[0x006F, 0x006A, 0x0073, 0x006B, 0x0061]);
                    break 'sw1;
                }
                67 => {
                    self.p.slice_from(&[0x0065, 0x0073, 0x006D, 0x0061]);
                    break 'sw1;
                }
                68 => {
                    self.p.slice_from(&[0x006D, 0x0065, 0x0074, 0x0072, 0x0061]);
                    break 'sw1;
                }
                69 => {
                    self.p.slice_from(&[0x0063, 0x0065, 0x006E, 0x0074, 0x0072, 0x0061]);
                    break 'sw1;
                }
                70 => {
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074, 0x0072, 0x0061]);
                    break 'sw1;
                }
                71 => {
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0069]);
                    break 'sw1;
                }
                72 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0069]);
                    break 'sw1;
                }
                73 => {
                    self.p.slice_from(&[0x0064, 0x0062, 0x0061]);
                    break 'sw1;
                }
                74 => {
                    self.p.slice_from(&[0x010D, 0x006B, 0x0061]);
                    break 'sw1;
                }
                75 => {
                    self.p.slice_from(&[0x006D, 0x0063, 0x0061]);
                    break 'sw1;
                }
                76 => {
                    self.p.slice_from(&[0x006E, 0x0063, 0x0061]);
                    break 'sw1;
                }
                77 => {
                    self.p.slice_from(&[0x0076, 0x006F, 0x006C, 0x006A, 0x006E, 0x0069]);
                    break 'sw1;
                }
                78 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x006B, 0x0069]);
                    break 'sw1;
                }
                79 => {
                    self.p.slice_from(&[0x0076, 0x0063, 0x0061]);
                    break 'sw1;
                }
                80 => {
                    self.p.slice_from(&[0x0073, 0x0063, 0x0061]);
                    break 'sw1;
                }
                81 => {
                    self.p.slice_from(&[0x0072, 0x0063, 0x0061]);
                    break 'sw1;
                }
                82 => {
                    self.p.slice_from(&[0x0061, 0x006C, 0x0063, 0x0061]);
                    break 'sw1;
                }
                83 => {
                    self.p.slice_from(&[0x0065, 0x006C, 0x0063, 0x0061]);
                    break 'sw1;
                }
                84 => {
                    self.p.slice_from(&[0x006F, 0x006C, 0x0063, 0x0061]);
                    break 'sw1;
                }
                85 => {
                    self.p.slice_from(&[0x006E, 0x006A, 0x0063, 0x0061]);
                    break 'sw1;
                }
                86 => {
                    self.p.slice_from(&[0x0065, 0x006B, 0x0074, 0x0061]);
                    break 'sw1;
                }
                87 => {
                    self.p.slice_from(&[0x0069, 0x007A, 0x006D, 0x0061]);
                    break 'sw1;
                }
                88 => {
                    self.p.slice_from(&[0x006A, 0x0065, 0x0062, 0x0069]);
                    break 'sw1;
                }
                89 => {
                    self.p.slice_from(&[0x0062, 0x0061, 0x0063, 0x0069]);
                    break 'sw1;
                }
                90 => {
                    self.p.slice_from(&[0x0061, 0x0161, 0x006E, 0x0069]);
                    break 'sw1;
                }
                91 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0073, 0x006E, 0x0069]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Step_2(&mut self) -> bool {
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
                    self.p.slice_from(&[0x0073, 0x006B]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0161, 0x006B]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0073, 0x0074, 0x0076]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0161, 0x0074, 0x0076]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0074, 0x0061, 0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x006D, 0x0061, 0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x0070, 0x0061, 0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0072, 0x0061, 0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0067, 0x0061, 0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x0061, 0x006E]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x0069, 0x006E]);
                    break 'sw1;
                }
                12 => {
                    self.p.slice_from(&[0x006F, 0x006E]);
                    break 'sw1;
                }
                13 => {
                    self.p.slice_from(&[0x006E]);
                    break 'sw1;
                }
                14 => {
                    self.p.slice_from(&[0x0061, 0x0107]);
                    break 'sw1;
                }
                15 => {
                    self.p.slice_from(&[0x0065, 0x0107]);
                    break 'sw1;
                }
                16 => {
                    self.p.slice_from(&[0x0075, 0x0107]);
                    break 'sw1;
                }
                17 => {
                    self.p.slice_from(&[0x0075, 0x0067, 0x006F, 0x0076]);
                    break 'sw1;
                }
                18 => {
                    self.p.slice_from(&[0x0075, 0x0067]);
                    break 'sw1;
                }
                19 => {
                    self.p.slice_from(&[0x006C, 0x006F, 0x0067]);
                    break 'sw1;
                }
                20 => {
                    self.p.slice_from(&[0x0067]);
                    break 'sw1;
                }
                21 => {
                    self.p.slice_from(&[0x0072, 0x0061, 0x0072, 0x0069]);
                    break 'sw1;
                }
                22 => {
                    self.p.slice_from(&[0x006F, 0x0074, 0x0069]);
                    break 'sw1;
                }
                23 => {
                    self.p.slice_from(&[0x0073, 0x0069]);
                    break 'sw1;
                }
                24 => {
                    self.p.slice_from(&[0x006C, 0x0069]);
                    break 'sw1;
                }
                25 => {
                    self.p.slice_from(&[0x0075, 0x006A]);
                    break 'sw1;
                }
                26 => {
                    self.p.slice_from(&[0x0063, 0x0061, 0x006A]);
                    break 'sw1;
                }
                27 => {
                    self.p.slice_from(&[0x010D, 0x0061, 0x006A]);
                    break 'sw1;
                }
                28 => {
                    self.p.slice_from(&[0x0107, 0x0061, 0x006A]);
                    break 'sw1;
                }
                29 => {
                    self.p.slice_from(&[0x0111, 0x0061, 0x006A]);
                    break 'sw1;
                }
                30 => {
                    self.p.slice_from(&[0x006C, 0x0061, 0x006A]);
                    break 'sw1;
                }
                31 => {
                    self.p.slice_from(&[0x0072, 0x0061, 0x006A]);
                    break 'sw1;
                }
                32 => {
                    self.p.slice_from(&[0x0062, 0x0069, 0x006A]);
                    break 'sw1;
                }
                33 => {
                    self.p.slice_from(&[0x0063, 0x0069, 0x006A]);
                    break 'sw1;
                }
                34 => {
                    self.p.slice_from(&[0x0064, 0x0069, 0x006A]);
                    break 'sw1;
                }
                35 => {
                    self.p.slice_from(&[0x006C, 0x0069, 0x006A]);
                    break 'sw1;
                }
                36 => {
                    self.p.slice_from(&[0x006E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                37 => {
                    self.p.slice_from(&[0x006D, 0x0069, 0x006A]);
                    break 'sw1;
                }
                38 => {
                    self.p.slice_from(&[0x017E, 0x0069, 0x006A]);
                    break 'sw1;
                }
                39 => {
                    self.p.slice_from(&[0x0067, 0x0069, 0x006A]);
                    break 'sw1;
                }
                40 => {
                    self.p.slice_from(&[0x0066, 0x0069, 0x006A]);
                    break 'sw1;
                }
                41 => {
                    self.p.slice_from(&[0x0070, 0x0069, 0x006A]);
                    break 'sw1;
                }
                42 => {
                    self.p.slice_from(&[0x0072, 0x0069, 0x006A]);
                    break 'sw1;
                }
                43 => {
                    self.p.slice_from(&[0x0073, 0x0069, 0x006A]);
                    break 'sw1;
                }
                44 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x006A]);
                    break 'sw1;
                }
                45 => {
                    self.p.slice_from(&[0x007A, 0x0069, 0x006A]);
                    break 'sw1;
                }
                46 => {
                    self.p.slice_from(&[0x006E, 0x0061, 0x006C]);
                    break 'sw1;
                }
                47 => {
                    self.p.slice_from(&[0x0069, 0x006A, 0x0061, 0x006C]);
                    break 'sw1;
                }
                48 => {
                    self.p.slice_from(&[0x006F, 0x007A, 0x0069, 0x006C]);
                    break 'sw1;
                }
                49 => {
                    self.p.slice_from(&[0x006F, 0x006C, 0x006F, 0x0076]);
                    break 'sw1;
                }
                50 => {
                    self.p.slice_from(&[0x006F, 0x006C]);
                    break 'sw1;
                }
                51 => {
                    self.p.slice_from(&[0x006C, 0x0065, 0x006D]);
                    break 'sw1;
                }
                52 => {
                    self.p.slice_from(&[0x0072, 0x0061, 0x006D]);
                    break 'sw1;
                }
                53 => {
                    self.p.slice_from(&[0x0061, 0x0072]);
                    break 'sw1;
                }
                54 => {
                    self.p.slice_from(&[0x0064, 0x0072]);
                    break 'sw1;
                }
                55 => {
                    self.p.slice_from(&[0x0065, 0x0072]);
                    break 'sw1;
                }
                56 => {
                    self.p.slice_from(&[0x006F, 0x0072]);
                    break 'sw1;
                }
                57 => {
                    self.p.slice_from(&[0x0065, 0x0073]);
                    break 'sw1;
                }
                58 => {
                    self.p.slice_from(&[0x0069, 0x0073]);
                    break 'sw1;
                }
                59 => {
                    self.p.slice_from(&[0x0074, 0x0061, 0x0161]);
                    break 'sw1;
                }
                60 => {
                    self.p.slice_from(&[0x006E, 0x0061, 0x0161]);
                    break 'sw1;
                }
                61 => {
                    self.p.slice_from(&[0x006A, 0x0061, 0x0161]);
                    break 'sw1;
                }
                62 => {
                    self.p.slice_from(&[0x006B, 0x0061, 0x0161]);
                    break 'sw1;
                }
                63 => {
                    self.p.slice_from(&[0x0062, 0x0061, 0x0161]);
                    break 'sw1;
                }
                64 => {
                    self.p.slice_from(&[0x0067, 0x0061, 0x0161]);
                    break 'sw1;
                }
                65 => {
                    self.p.slice_from(&[0x0076, 0x0061, 0x0161]);
                    break 'sw1;
                }
                66 => {
                    self.p.slice_from(&[0x0065, 0x0161]);
                    break 'sw1;
                }
                67 => {
                    self.p.slice_from(&[0x0069, 0x0161]);
                    break 'sw1;
                }
                68 => {
                    self.p.slice_from(&[0x0069, 0x006B, 0x0061, 0x0074]);
                    break 'sw1;
                }
                69 => {
                    self.p.slice_from(&[0x006C, 0x0061, 0x0074]);
                    break 'sw1;
                }
                70 => {
                    self.p.slice_from(&[0x0065, 0x0074]);
                    break 'sw1;
                }
                71 => {
                    self.p.slice_from(&[0x0065, 0x0073, 0x0074]);
                    break 'sw1;
                }
                72 => {
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074]);
                    break 'sw1;
                }
                73 => {
                    self.p.slice_from(&[0x006B, 0x0073, 0x0074]);
                    break 'sw1;
                }
                74 => {
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074]);
                    break 'sw1;
                }
                75 => {
                    self.p.slice_from(&[0x0069, 0x0161, 0x0074]);
                    break 'sw1;
                }
                76 => {
                    self.p.slice_from(&[0x006F, 0x0076, 0x0061]);
                    break 'sw1;
                }
                77 => {
                    self.p.slice_from(&[0x0061, 0x0076]);
                    break 'sw1;
                }
                78 => {
                    self.p.slice_from(&[0x0065, 0x0076]);
                    break 'sw1;
                }
                79 => {
                    self.p.slice_from(&[0x0069, 0x0076]);
                    break 'sw1;
                }
                80 => {
                    self.p.slice_from(&[0x006F, 0x0076]);
                    break 'sw1;
                }
                81 => {
                    self.p.slice_from(&[0x006D, 0x006F, 0x0076]);
                    break 'sw1;
                }
                82 => {
                    self.p.slice_from(&[0x006C, 0x006F, 0x0076]);
                    break 'sw1;
                }
                83 => {
                    self.p.slice_from(&[0x0065, 0x006C]);
                    break 'sw1;
                }
                84 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x006A]);
                    break 'sw1;
                }
                85 => {
                    self.p.slice_from(&[0x0065, 0x006E, 0x006A]);
                    break 'sw1;
                }
                86 => {
                    self.p.slice_from(&[0x0161, 0x006E, 0x006A]);
                    break 'sw1;
                }
                87 => {
                    self.p.slice_from(&[0x0065, 0x006E]);
                    break 'sw1;
                }
                88 => {
                    self.p.slice_from(&[0x0161, 0x006E]);
                    break 'sw1;
                }
                89 => {
                    self.p.slice_from(&[0x010D, 0x0069, 0x006E]);
                    break 'sw1;
                }
                90 => {
                    self.p.slice_from(&[0x0072, 0x006F, 0x0161, 0x0069]);
                    break 'sw1;
                }
                91 => {
                    self.p.slice_from(&[0x006F, 0x0161]);
                    break 'sw1;
                }
                92 => {
                    self.p.slice_from(&[0x0065, 0x0076, 0x0069, 0x0074]);
                    break 'sw1;
                }
                93 => {
                    self.p.slice_from(&[0x006F, 0x0076, 0x0069, 0x0074]);
                    break 'sw1;
                }
                94 => {
                    self.p.slice_from(&[0x0061, 0x0073, 0x0074]);
                    break 'sw1;
                }
                95 => {
                    self.p.slice_from(&[0x006B]);
                    break 'sw1;
                }
                96 => {
                    self.p.slice_from(&[0x0065, 0x0076, 0x0061]);
                    break 'sw1;
                }
                97 => {
                    self.p.slice_from(&[0x0061, 0x0076, 0x0061]);
                    break 'sw1;
                }
                98 => {
                    self.p.slice_from(&[0x0069, 0x0076, 0x0061]);
                    break 'sw1;
                }
                99 => {
                    self.p.slice_from(&[0x0075, 0x0076, 0x0061]);
                    break 'sw1;
                }
                100 => {
                    self.p.slice_from(&[0x0069, 0x0072]);
                    break 'sw1;
                }
                101 => {
                    self.p.slice_from(&[0x0061, 0x010D]);
                    break 'sw1;
                }
                102 => {
                    self.p.slice_from(&[0x0061, 0x010D, 0x0061]);
                    break 'sw1;
                }
                103 => {
                    self.p.slice_from(&[0x006E, 0x0069]);
                    break 'sw1;
                }
                104 => {
                    self.p.slice_from(&[0x0061]);
                    break 'sw1;
                }
                105 => {
                    self.p.slice_from(&[0x0075, 0x0072]);
                    break 'sw1;
                }
                106 => {
                    self.p.slice_from(&[0x0061, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                107 => {
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                108 => {
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                109 => {
                    self.p.slice_from(&[0x0061, 0x006A]);
                    break 'sw1;
                }
                110 => {
                    self.p.slice_from(&[0x0061, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                111 => {
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                112 => {
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                113 => {
                    self.p.slice_from(&[0x0074, 0x0061]);
                    break 'sw1;
                }
                114 => {
                    self.p.slice_from(&[0x0069, 0x006E, 0x006A]);
                    break 'sw1;
                }
                115 => {
                    self.p.slice_from(&[0x0061, 0x0073]);
                    break 'sw1;
                }
                116 => {
                    self.p.slice_from(&[0x0069]);
                    break 'sw1;
                }
                117 => {
                    self.p.slice_from(&[0x006C, 0x0075, 0x010D]);
                    break 'sw1;
                }
                118 => {
                    self.p.slice_from(&[0x006A, 0x0065, 0x0074, 0x0069]);
                    break 'sw1;
                }
                119 => {
                    self.p.slice_from(&[0x0065]);
                    break 'sw1;
                }
                120 => {
                    self.p.slice_from(&[0x0061, 0x0074]);
                    break 'sw1;
                }
                121 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006C, 0x0075, 0x0063]);
                    break 'sw1;
                }
                122 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0073, 0x006E, 0x006A]);
                    break 'sw1;
                }
                123 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0073]);
                    break 'sw1;
                }
                124 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0063]);
                    break 'sw1;
                }
                125 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x0063]);
                    break 'sw1;
                }
                126 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0075, 0x0063]);
                    break 'sw1;
                }
                127 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0072, 0x006F, 0x0073, 0x0069]);
                    break 'sw1;
                }
                128 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0063, 0x0061]);
                    break 'sw1;
                }
                129 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006A, 0x0061, 0x0073]);
                    break 'sw1;
                }
                130 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0074, 0x0061, 0x0073]);
                    break 'sw1;
                }
                131 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0067, 0x0061, 0x0073]);
                    break 'sw1;
                }
                132 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006E, 0x0061, 0x0073]);
                    break 'sw1;
                }
                133 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006B, 0x0061, 0x0073]);
                    break 'sw1;
                }
                134 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0076, 0x0061, 0x0073]);
                    break 'sw1;
                }
                135 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0062, 0x0061, 0x0073]);
                    break 'sw1;
                }
                136 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0073]);
                    break 'sw1;
                }
                137 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0063, 0x0069, 0x006E]);
                    break 'sw1;
                }
                138 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                139 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                140 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0061, 0x006A]);
                    break 'sw1;
                }
                141 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                142 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                143 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0073, 0x0074, 0x0061]);
                    break 'sw1;
                }
                144 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x0076, 0x0061]);
                    break 'sw1;
                }
                145 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x0076, 0x0061]);
                    break 'sw1;
                }
                146 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0076, 0x0061]);
                    break 'sw1;
                }
                147 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0075, 0x0076, 0x0061]);
                    break 'sw1;
                }
                148 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0076, 0x0061]);
                    break 'sw1;
                }
                149 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006A, 0x0065, 0x0074, 0x0069]);
                    break 'sw1;
                }
                150 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x006E, 0x006A]);
                    break 'sw1;
                }
                151 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0073, 0x0074]);
                    break 'sw1;
                }
                152 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x0073]);
                    break 'sw1;
                }
                153 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x0074]);
                    break 'sw1;
                }
                154 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0073]);
                    break 'sw1;
                }
                155 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0072]);
                    break 'sw1;
                }
                156 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0075, 0x0072]);
                    break 'sw1;
                }
                157 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0075, 0x006A]);
                    break 'sw1;
                }
                158 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006E, 0x0069]);
                    break 'sw1;
                }
                159 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0073, 0x006E]);
                    break 'sw1;
                }
                160 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0074, 0x0061]);
                    break 'sw1;
                }
                161 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0061]);
                    break 'sw1;
                }
                162 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0069]);
                    break 'sw1;
                }
                163 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x0065]);
                    break 'sw1;
                }
                164 => {
                    if !(self.B_no_diacritics) {
                        return false;
                    }
                    self.p.slice_from(&[0x006E]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Step_3(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        self.p.slice_from(&[]);
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.r_cyr_to_lat();
        self.r_prelude();
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_Step_1();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_6: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !self.r_Step_2() {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_6;
                if !self.r_Step_3() {
                    break 'lab0;
                }
            }
        }
        self.p.cursor = self.p.limit - v_5;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
