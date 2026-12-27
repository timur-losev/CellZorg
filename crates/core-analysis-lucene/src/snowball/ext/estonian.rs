// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/EstonianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct EstonianStemmer {
    p: Program,
    I_p1: i32,
}

impl Stemmer for EstonianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = EstonianStemmer { p: Program::new(word), I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<EstonianStemmer>; 2] = [
    Among { s: &[0x0067, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: -1, result: 2, method: None },
];

static A_1: [Among<EstonianStemmer>; 21] = [
    Among { s: &[0x0064, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0061, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006B, 0x0073, 0x0069, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0075, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 3, result: 1, method: None },
    Among { s: &[0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0073, 0x0069, 0x006D, 0x0065], substring_i: 5, result: 1, method: None },
    Among { s: &[0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 6, result: 1, method: None },
    Among { s: &[0x006E, 0x0075, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 7, result: 1, method: None },
    Among { s: &[0x0061, 0x006B, 0x0073, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 9, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 9, result: 1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 12, result: 1, method: None },
    Among { s: &[0x006E, 0x0075, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 13, result: 1, method: None },
    Among { s: &[0x006E], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0073, 0x0069, 0x006E], substring_i: 15, result: 1, method: None },
    Among { s: &[0x006B, 0x0073, 0x0069, 0x006E], substring_i: 16, result: 1, method: None },
    Among { s: &[0x006E, 0x0075, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 17, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x006B, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006B, 0x0073], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<EstonianStemmer>; 9] = [
    Among { s: &[0x0061, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00E4, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00F5, 0x00F5], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00F6, 0x00F6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00FC, 0x00FC], substring_i: -1, result: -1, method: None },
];

static A_3: [Among<EstonianStemmer>; 1] = [
    Among { s: &[0x0069], substring_i: -1, result: 1, method: None },
];

static A_4: [Among<EstonianStemmer>; 12] = [
    Among { s: &[0x006C, 0x0061, 0x006E, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x006E, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0069, 0x006E, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0073, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0073, 0x0073, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0069, 0x0073, 0x0073, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0073, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0073, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0069, 0x0073, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0073, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0073, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0069, 0x0073, 0x0074], substring_i: -1, result: 2, method: None },
];

static A_5: [Among<EstonianStemmer>; 10] = [
    Among { s: &[0x0067, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0073], substring_i: 5, result: 1, method: None },
    Among { s: &[0x0074], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0074], substring_i: 7, result: 1, method: None },
    Among { s: &[0x0073, 0x0074], substring_i: 7, result: 1, method: None },
];

static A_6: [Among<EstonianStemmer>; 5] = [
    Among { s: &[], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0073], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0073], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006D, 0x0069, 0x0073], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0074], substring_i: 0, result: -1, method: None },
];

static A_7: [Among<EstonianStemmer>; 7] = [
    Among { s: &[0x0064], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0073, 0x0069, 0x0064], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0064, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x006B, 0x006B, 0x0075, 0x0064, 0x0065], substring_i: 2, result: 1, method: None },
    Among { s: &[0x0069, 0x006B, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006B, 0x006B, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0065], substring_i: -1, result: 3, method: None },
];

static A_8: [Among<EstonianStemmer>; 4] = [
    Among { s: &[0x0076, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075], substring_i: -1, result: -1, method: None },
];

static A_9: [Among<EstonianStemmer>; 3] = [
    Among { s: &[0x006B, 0x006B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x0070], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0074, 0x0074], substring_i: -1, result: 3, method: None },
];

static A_10: [Among<EstonianStemmer>; 3] = [
    Among { s: &[0x006D, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006D, 0x0061, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D], substring_i: -1, result: 1, method: None },
];

static A_11: [Among<EstonianStemmer>; 290] = [
    Among { s: &[0x006A, 0x006F, 0x006F, 0x0062], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x006D, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 3, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006F, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x0075, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x0075, 0x0075, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 9, result: 1, method: None },
    Among { s: &[0x006A, 0x00E4, 0x0069], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x0069, 0x0064], substring_i: 11, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x0069, 0x006D, 0x0065], substring_i: 11, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x0069, 0x006E], substring_i: 11, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x0069, 0x0074, 0x0065], substring_i: 11, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0062], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0064], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0064, 0x0061], substring_i: 17, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 18, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0064, 0x0069], substring_i: 17, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006B, 0x0073], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 21, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 21, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 21, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 21, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006D, 0x0061], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 26, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006D, 0x0065], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x006E], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0074, 0x0065], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00E4, 0x00E4, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 12, method: None },
    Among { s: &[0x006A, 0x00F5, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x00F5, 0x0069, 0x0064], substring_i: 32, result: 1, method: None },
    Among { s: &[0x006A, 0x00F5, 0x0069, 0x006D, 0x0065], substring_i: 32, result: 1, method: None },
    Among { s: &[0x006A, 0x00F5, 0x0069, 0x006E], substring_i: 32, result: 1, method: None },
    Among { s: &[0x006A, 0x00F5, 0x0069, 0x0074, 0x0065], substring_i: 32, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0062], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0064], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 38, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006B, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 40, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 40, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 40, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 40, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006D, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 45, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x006E], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0074, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0074, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0065, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0061], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 53, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0062], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0064], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0064, 0x0069], substring_i: 56, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006B, 0x0073], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 58, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 58, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 58, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 58, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 63, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x006E], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0073], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006B, 0x00E4, 0x0069, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x0062], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x0064], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006B, 0x0073], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 72, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 72, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 72, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 72, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x006E], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x0074, 0x0065], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x0061, 0x006F, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 16, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x0062], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x0064], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006B, 0x0073], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 83, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 83, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 83, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 83, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x006E], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x0074, 0x0065], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x0065, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 14, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x0062], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x0064], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x0064, 0x0069], substring_i: 93, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006B, 0x0073], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 95, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 95, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 95, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 95, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006D, 0x0061], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 100, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x006E], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x0074, 0x0065], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x006F, 0x006F, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x0075, 0x0075, 0x0061], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006C, 0x0075, 0x0075, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 106, result: 7, method: None },
    Among { s: &[0x006C, 0x00F5, 0x0069], substring_i: -1, result: 6, method: None },
    Among { s: &[0x006C, 0x00F5, 0x0069, 0x0064], substring_i: 108, result: 6, method: None },
    Among { s: &[0x006C, 0x00F5, 0x0069, 0x006D, 0x0065], substring_i: 108, result: 6, method: None },
    Among { s: &[0x006C, 0x00F5, 0x0069, 0x006E], substring_i: 108, result: 6, method: None },
    Among { s: &[0x006C, 0x00F5, 0x0069, 0x0074, 0x0065], substring_i: 108, result: 6, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0062], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0064], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 114, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0064, 0x0069], substring_i: 114, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006B, 0x0073], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 117, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 117, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 117, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 117, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006D, 0x0061], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 122, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006D, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x006E], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0074, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00F6, 0x00F6, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00FC, 0x00FC, 0x0061], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x00FC, 0x00FC, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 128, result: 5, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 130, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0062], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0064], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0064, 0x0069], substring_i: 133, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006B, 0x0073], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 135, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 135, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 135, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 135, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006D, 0x0061], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 140, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006D, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x006E], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0073], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0074, 0x0065], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006D, 0x00FC, 0x00FC, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x0062], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x0064], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006B, 0x0073], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 149, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 149, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 149, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 149, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x006E], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x0074, 0x0065], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0065, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0067, 0x0065, 0x006D, 0x0061], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0067, 0x0065, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 158, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0068, 0x0061], substring_i: -1, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0068, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 160, result: 18, method: None },
    Among { s: &[0x006E, 0x00E4, 0x0068, 0x0074, 0x0069], substring_i: -1, result: 18, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x0062], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x0064], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006B, 0x0073], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 165, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 165, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 165, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 165, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x006E], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x0074, 0x0065], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0070, 0x00F5, 0x0065, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0062], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0064], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0064, 0x0061], substring_i: 175, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 176, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0064, 0x0069], substring_i: 175, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006B, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 179, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 179, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 179, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 179, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006D, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 184, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006D, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0061, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0069, 0x0064], substring_i: 190, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0069, 0x006D, 0x0065], substring_i: 190, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0069, 0x006E], substring_i: 190, result: 2, method: None },
    Among { s: &[0x0073, 0x0061, 0x0069, 0x0074, 0x0065], substring_i: 190, result: 2, method: None },
    Among { s: &[0x0073, 0x00F5, 0x0069], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F5, 0x0069, 0x0064], substring_i: 195, result: 9, method: None },
    Among { s: &[0x0073, 0x00F5, 0x0069, 0x006D, 0x0065], substring_i: 195, result: 9, method: None },
    Among { s: &[0x0073, 0x00F5, 0x0069, 0x006E], substring_i: 195, result: 9, method: None },
    Among { s: &[0x0073, 0x00F5, 0x0069, 0x0074, 0x0065], substring_i: 195, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0062], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0064], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 201, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0064, 0x0069], substring_i: 201, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006B, 0x0073], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 204, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 204, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 204, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 204, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006D, 0x0061], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 209, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006D, 0x0065], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x006E], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0074, 0x0065], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00F6, 0x00F6, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00FC, 0x00FC, 0x0061], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0073, 0x00FC, 0x00FC, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 215, result: 9, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x0062], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x0064], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006B, 0x0073], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 219, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 219, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 219, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 219, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006D, 0x0065], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x006E], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x0074, 0x0065], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0065, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0067, 0x0065, 0x006D, 0x0061], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0067, 0x0065, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 228, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0068, 0x0061], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0068, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 230, result: 17, method: None },
    Among { s: &[0x0074, 0x0065, 0x0068, 0x0074, 0x0069], substring_i: -1, result: 17, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x0062], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x0064], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x0064, 0x0069], substring_i: 234, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006B, 0x0073], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 236, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 236, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 236, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 236, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006D, 0x0061], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 241, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006D, 0x0065], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x006E], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x0074, 0x0065], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x006F, 0x006F, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x0075, 0x0075, 0x0061], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x0075, 0x0075, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 247, result: 10, method: None },
    Among { s: &[0x0074, 0x00F5, 0x0069], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0074, 0x00F5, 0x0069, 0x0064], substring_i: 249, result: 10, method: None },
    Among { s: &[0x0074, 0x00F5, 0x0069, 0x006D, 0x0065], substring_i: 249, result: 10, method: None },
    Among { s: &[0x0074, 0x00F5, 0x0069, 0x006E], substring_i: 249, result: 10, method: None },
    Among { s: &[0x0074, 0x00F5, 0x0069, 0x0074, 0x0065], substring_i: 249, result: 10, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 254, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0062], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0064], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0064, 0x0069], substring_i: 257, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006B, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 259, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 259, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 259, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 259, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 264, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x006E], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0073, 0x0069, 0x006E], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x0069, 0x0069, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0062], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0064], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0064, 0x0061], substring_i: 274, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0064, 0x0061, 0x006B, 0x0073, 0x0065], substring_i: 275, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0064, 0x0069], substring_i: 274, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006B, 0x0073], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006B, 0x0073, 0x0069, 0x0064], substring_i: 278, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006B, 0x0073, 0x0069, 0x006D, 0x0065], substring_i: 278, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006B, 0x0073, 0x0069, 0x006E], substring_i: 278, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006B, 0x0073, 0x0069, 0x0074, 0x0065], substring_i: 278, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006D, 0x0061], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006D, 0x0061, 0x0074, 0x0061], substring_i: 283, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x006E], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0073], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0076, 0x00F5, 0x0069, 0x0076, 0x0061, 0x0064], substring_i: -1, result: 11, method: None },
];

static G_V1: [u16; 20] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 48, 8];
static G_RV: [u16; 3] = [17, 65, 16];
static G_KI: [u16; 36] = [117, 66, 6, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 16];
static G_GI: [u16; 20] = [21, 123, 243, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 48, 8];

impl EstonianStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        'golab0: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab1: {
                if !(self.p.in_grouping(&G_V1, 97, 252)) {
                    break 'lab1;
                }
                self.p.cursor = v_1;
                break 'golab0;
            }
            self.p.cursor = v_1;
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab2: loop {
            'lab3: {
                if !(self.p.out_grouping(&G_V1, 97, 252)) {
                    break 'lab3;
                }
                break 'golab2;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        self.I_p1 = self.p.cursor;
        return true;
    }

    fn r_emphasis(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_0);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        {
            let mut c: i32 = self.p.cursor - 4;
            if c < self.p.limit_backward {
                return false;
            }
            self.p.cursor = c;
        }
        self.p.cursor = self.p.limit - v_3;
        'sw1: {
            match among_var {
                1 => {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.in_grouping_b(&G_GI, 97, 252)) {
                        return false;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    {
                        let mut v_5: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !self.r_LONGV() {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_5;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !(self.p.in_grouping_b(&G_KI, 98, 382)) {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_verb(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_1);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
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
                    if !(self.p.in_grouping_b(&G_V1, 97, 252)) {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_LONGV(&mut self) -> bool {
        if find_among_b(self, &A_2) == 0 {
            return false;
        }
        return true;
    }

    fn r_i_plural(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        if !(self.p.in_grouping_b(&G_RV, 97, 117)) {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_special_noun_endings(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_4);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x006C, 0x0061, 0x0073, 0x0065]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x006D, 0x0069, 0x0073, 0x0065]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x006C, 0x0069, 0x0073, 0x0065]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_case_ending(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_5);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    'lab0: {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            if !(self.p.in_grouping_b(&G_RV, 97, 117)) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_3;
                        if !self.r_LONGV() {
                            return false;
                        }
                    }
                    break 'sw1;
                }
                2 => {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    {
                        let mut c: i32 = self.p.cursor - 4;
                        if c < self.p.limit_backward {
                            return false;
                        }
                        self.p.cursor = c;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.slice_del();
        return true;
    }

    fn r_plural_three_first_cases(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_7);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0069, 0x006B, 0x0075]);
                    break 'sw1;
                }
                2 => {
                    {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !self.r_LONGV() {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_3;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    'lab1: {
                        let mut v_4: i32 = self.p.limit - self.p.cursor;
                        'lab2: {
                            let mut v_5: i32 = self.p.limit - self.p.cursor;
                            {
                                let mut c: i32 = self.p.cursor - 4;
                                if c < self.p.limit_backward {
                                    break 'lab2;
                                }
                                self.p.cursor = c;
                            }
                            self.p.cursor = self.p.limit - v_5;
                            among_var = find_among_b(self, &A_6);
                            'sw2: {
                                match among_var {
                                    1 => {
                                        self.p.slice_from(&[0x0065]);
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_del();
                                        break 'sw2;
                                    }
                                    _ => {}
                                }
                            }
                            break 'lab1;
                        }
                        self.p.cursor = self.p.limit - v_4;
                        self.p.slice_from(&[0x0074]);
                    }
                    break 'sw1;
                }
                4 => {
                    'lab3: {
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        'lab4: {
                            if !(self.p.in_grouping_b(&G_RV, 97, 117)) {
                                break 'lab4;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        if !self.r_LONGV() {
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_nu(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_8) == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        self.p.slice_del();
        return true;
    }

    fn r_undouble_kpt(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if !(self.p.in_grouping_b(&G_V1, 97, 252)) {
            return false;
        }
        if self.I_p1 > self.p.cursor {
            return false;
        }
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_9);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x006B]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0070]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0074]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_degrees(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_10);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    if !(self.p.in_grouping_b(&G_RV, 97, 117)) {
                        return false;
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
        return true;
    }

    fn r_substantive(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        self.r_special_noun_endings();
        self.p.cursor = self.p.limit - v_1;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_case_ending();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_plural_three_first_cases();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_degrees();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_i_plural();
        self.p.cursor = self.p.limit - v_5;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        self.r_nu();
        self.p.cursor = self.p.limit - v_6;
        return true;
    }

    fn r_verb_exceptions(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_11);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        if self.p.cursor < self.p.limit {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x006A, 0x006F, 0x006F]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0073, 0x0061, 0x0061]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0076, 0x0069, 0x0069, 0x006D, 0x0061]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x006B, 0x0065, 0x0065, 0x0073, 0x0069]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x006C, 0x00F6, 0x00F6]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x006C, 0x00F5, 0x0069]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x006C, 0x006F, 0x006F]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x006B, 0x00E4, 0x0069, 0x0073, 0x0069]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0073, 0x00F6, 0x00F6]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x0074, 0x006F, 0x006F]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x0076, 0x00F5, 0x0069, 0x0073, 0x0069]);
                    break 'sw1;
                }
                12 => {
                    self.p.slice_from(&[0x006A, 0x00E4, 0x00E4, 0x006D, 0x0061]);
                    break 'sw1;
                }
                13 => {
                    self.p.slice_from(&[0x006D, 0x00FC, 0x00FC, 0x0073, 0x0069]);
                    break 'sw1;
                }
                14 => {
                    self.p.slice_from(&[0x006C, 0x0075, 0x0067, 0x0065]);
                    break 'sw1;
                }
                15 => {
                    self.p.slice_from(&[0x0070, 0x00F5, 0x0064, 0x0065]);
                    break 'sw1;
                }
                16 => {
                    self.p.slice_from(&[0x006C, 0x0061, 0x0064, 0x0075]);
                    break 'sw1;
                }
                17 => {
                    self.p.slice_from(&[0x0074, 0x0065, 0x0067, 0x0069]);
                    break 'sw1;
                }
                18 => {
                    self.p.slice_from(&[0x006E, 0x00E4, 0x0067, 0x0069]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                if !self.r_verb_exceptions() {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = v_1;
        }
        let mut v_2: i32 = self.p.cursor;
        self.r_mark_regions();
        self.p.cursor = v_2;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_emphasis();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        'lab1: {
            'lab2: {
                let mut v_5: i32 = self.p.limit - self.p.cursor;
                'lab3: {
                    if !self.r_verb() {
                        break 'lab3;
                    }
                    break 'lab2;
                }
                self.p.cursor = self.p.limit - v_5;
                self.r_substantive();
            }
        }
        self.p.cursor = self.p.limit - v_4;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        self.r_undouble_kpt();
        self.p.cursor = self.p.limit - v_6;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
