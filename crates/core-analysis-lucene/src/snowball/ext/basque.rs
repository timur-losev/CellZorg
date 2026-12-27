// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/BasqueStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct BasqueStemmer {
    p: Program,
    I_p2: i32,
    I_p1: i32,
    I_pV: i32,
}

impl Stemmer for BasqueStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = BasqueStemmer { p: Program::new(word), I_p2: 0, I_p1: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<BasqueStemmer>; 109] = [
    Among { s: &[0x0069, 0x0064, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0069, 0x0064, 0x0065, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0064, 0x0065, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0070, 0x0069, 0x0064, 0x0065, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0064, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0069, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0069, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0075, 0x006E, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0067, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0069, 0x0061], substring_i: 12, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x006B, 0x0061], substring_i: 17, result: 1, method: None },
    Among { s: &[0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0069, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x007A, 0x0069, 0x006E, 0x0061], substring_i: 23, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x007A, 0x0075, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0065, 0x0072, 0x0061], substring_i: 28, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x0062, 0x0065, 0x0072, 0x0061], substring_i: 29, result: 4, method: None },
    Among { s: &[0x006B, 0x0065, 0x0072, 0x0061], substring_i: 28, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x0072, 0x0061], substring_i: 28, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0072, 0x0072, 0x0061], substring_i: 33, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0075, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0075, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0074, 0x0061], substring_i: 39, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x006C, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0072, 0x0065, 0x007A, 0x0061], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x0074, 0x007A, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0069, 0x0074, 0x007A, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0074, 0x007A, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0069, 0x0064, 0x0065], substring_i: 48, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0064, 0x0065], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0070, 0x0069, 0x0064, 0x0065], substring_i: 48, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x006B, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0065, 0x006B, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x006C, 0x0065], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0069, 0x006C, 0x0065], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0069, 0x006C, 0x0065], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0067, 0x0075, 0x006E, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x007A, 0x0065], substring_i: 61, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0069], substring_i: 64, result: 1, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0069], substring_i: 67, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0069], substring_i: 67, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0069], substring_i: 67, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x0072, 0x0069], substring_i: 70, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x007A, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0061, 0x007A, 0x0069], substring_i: 74, result: 1, method: None },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0072, 0x0065, 0x0061, 0x006E], substring_i: 77, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0073, 0x0065, 0x0064, 0x0065, 0x006E], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0072, 0x0065, 0x006B, 0x0069, 0x006E], substring_i: 84, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x007A, 0x0069, 0x006E], substring_i: 86, result: 1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x007A, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0067, 0x006F], substring_i: 90, result: 1, method: None },
    Among { s: &[0x0074, 0x0069, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x006B, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0072], substring_i: 94, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x006C, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0075], substring_i: 99, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0061, 0x0074, 0x0075], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074, 0x0075], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0062, 0x0061, 0x0064, 0x0069, 0x0074, 0x0075], substring_i: 99, result: 5, method: None },
    Among { s: &[0x0065, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0072, 0x0065, 0x007A], substring_i: 104, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0065, 0x007A], substring_i: 104, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x0074, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0069, 0x0074, 0x007A], substring_i: -1, result: 1, method: None },
];

static A_1: [Among<BasqueStemmer>; 295] = [
    Among { s: &[0x0061, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0064, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0065, 0x006E, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0062, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0062, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x006C, 0x0064, 0x0065, 0x0061], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0065, 0x0061], substring_i: 6, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0064, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0061, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x006C, 0x0065, 0x0061], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006D, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006D, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x0061], substring_i: 15, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006F, 0x006E, 0x0065, 0x0061], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0075, 0x006E, 0x0065, 0x0061], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0067, 0x0075, 0x006E, 0x0065, 0x0061], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0072, 0x0072, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0074, 0x0065, 0x0061], substring_i: 22, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0074, 0x0065, 0x0061], substring_i: 22, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0065, 0x0061], substring_i: 22, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0078, 0x0065, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0067, 0x0061], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0069, 0x0061], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0068, 0x0061, 0x006E, 0x0064, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0064, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0067, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0065, 0x0067, 0x0069, 0x0061], substring_i: 35, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x0067, 0x0069, 0x0061], substring_i: 35, result: 1, method: None },
    Among { s: &[0x006E, 0x0061, 0x0068, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0068, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F, 0x006B, 0x0069, 0x0061], substring_i: 40, result: 1, method: None },
    Among { s: &[0x006F, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0069, 0x0061], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0069, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0069, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0069, 0x0061], substring_i: 44, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0072, 0x0069, 0x0061], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x0072, 0x0069, 0x0061], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0072, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0069, 0x007A, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x006E, 0x0074, 0x007A, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006A, 0x006F, 0x006B, 0x0061], substring_i: 60, result: 3, method: None },
    Among { s: &[0x0061, 0x0075, 0x0072, 0x006B, 0x0061], substring_i: 60, result: 10, method: None },
    Among { s: &[0x0073, 0x006B, 0x0061], substring_i: 60, result: 1, method: None },
    Among { s: &[0x0078, 0x006B, 0x0061], substring_i: 60, result: 1, method: None },
    Among { s: &[0x007A, 0x006B, 0x0061], substring_i: 60, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x0062, 0x0065, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0069, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0069, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0065, 0x006E, 0x0061], substring_i: 74, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x0072, 0x0072, 0x0065, 0x006E, 0x0061], substring_i: 74, result: 1, method: None },
    Among { s: &[0x0075, 0x0072, 0x0072, 0x0065, 0x006E, 0x0061], substring_i: 74, result: 1, method: None },
    Among { s: &[0x007A, 0x0061, 0x0069, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0069, 0x006E, 0x0061], substring_i: 78, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x006D, 0x0069, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0075, 0x006E, 0x0061], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x006E, 0x0061], substring_i: 83, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0075, 0x006E, 0x0061], substring_i: 83, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0075, 0x006E, 0x0061], substring_i: 85, result: 1, method: None },
    Among { s: &[0x006F, 0x006E, 0x0064, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x006E, 0x0064, 0x006F, 0x0061], substring_i: 87, result: 1, method: None },
    Among { s: &[0x006E, 0x0067, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006B, 0x006F, 0x0061], substring_i: 91, result: 1, method: None },
    Among { s: &[0x007A, 0x006B, 0x006F, 0x0061], substring_i: 91, result: 1, method: None },
    Among { s: &[0x006E, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006E, 0x006F, 0x0061], substring_i: 94, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x006F, 0x0061], substring_i: 96, result: 1, method: None },
    Among { s: &[0x007A, 0x0061, 0x0072, 0x006F, 0x0061], substring_i: 96, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0074, 0x006F, 0x0061], substring_i: 102, result: 1, method: None },
    Among { s: &[0x007A, 0x0074, 0x006F, 0x0061], substring_i: 102, result: 1, method: None },
    Among { s: &[0x0074, 0x0078, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00F1, 0x006F, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x0072, 0x0061], substring_i: 109, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0061, 0x0072, 0x0061], substring_i: 109, result: 1, method: None },
    Among { s: &[0x0074, 0x0069, 0x0061, 0x0072, 0x0061], substring_i: 109, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0061], substring_i: 109, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x0072, 0x0061], substring_i: 113, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0072, 0x0061], substring_i: 109, result: 1, method: None },
    Among { s: &[0x0062, 0x0065, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0061], substring_i: 108, result: 2, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0072, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0072, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x0074, 0x0072, 0x0061], substring_i: 108, result: 1, method: None },
    Among { s: &[0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0061], substring_i: 123, result: 1, method: None },
    Among { s: &[0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061], substring_i: 125, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0074, 0x0061], substring_i: 126, result: 1, method: None },
    Among { s: &[0x0073, 0x0074, 0x0061], substring_i: 125, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0064, 0x0075, 0x0061], substring_i: 129, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0064, 0x0075, 0x0061], substring_i: 129, result: 1, method: None },
    Among { s: &[0x006C, 0x0065, 0x006B, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0075, 0x0072, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0073, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074, 0x0075, 0x0061], substring_i: 136, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0075, 0x0061], substring_i: 136, result: 1, method: None },
    Among { s: &[0x0074, 0x0078, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0075, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0075, 0x0061], substring_i: 140, result: 1, method: None },
    Among { s: &[0x007A, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A, 0x0061], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x007A, 0x0061], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061], substring_i: 142, result: 2, method: None },
    Among { s: &[0x006B, 0x006F, 0x0069, 0x0074, 0x007A, 0x0061], substring_i: 145, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x007A, 0x0061], substring_i: 145, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0074, 0x007A, 0x0061], substring_i: 145, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E, 0x0074, 0x007A, 0x0061], substring_i: 145, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006E, 0x0074, 0x007A, 0x0061], substring_i: 145, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0062, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0062, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x006C, 0x0064, 0x0065], substring_i: 154, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0065], substring_i: 154, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0061, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x006C, 0x0065], substring_i: 159, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075, 0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006F, 0x006E, 0x0065], substring_i: 164, result: 1, method: None },
    Among { s: &[0x0075, 0x006E, 0x0065], substring_i: 164, result: 1, method: None },
    Among { s: &[0x0067, 0x0075, 0x006E, 0x0065], substring_i: 166, result: 1, method: None },
    Among { s: &[0x0070, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0072, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0074, 0x0065], substring_i: 170, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0074, 0x0065], substring_i: 170, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0074, 0x0065], substring_i: 170, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0078, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0064, 0x0069], substring_i: 176, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006C, 0x0064, 0x0069], substring_i: 177, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x006C, 0x0064, 0x0069], substring_i: 176, result: 8, method: None },
    Among { s: &[0x0068, 0x0061, 0x006E, 0x0064, 0x0069], substring_i: 176, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0064, 0x0069], substring_i: 176, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0067, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0065, 0x0067, 0x0069], substring_i: 183, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x0067, 0x0069], substring_i: 183, result: 1, method: None },
    Among { s: &[0x006E, 0x0061, 0x0068, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0068, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F, 0x006B, 0x0069], substring_i: 188, result: 1, method: None },
    Among { s: &[0x006F, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x006F, 0x0069], substring_i: 190, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0069], substring_i: 190, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0072, 0x0069], substring_i: 193, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0069], substring_i: 193, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0069], substring_i: 193, result: 1, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0072, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x006E, 0x0074, 0x007A, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00F1, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0069, 0x006B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x0062, 0x0065, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x0069, 0x006C], substring_i: 209, result: 1, method: None },
    Among { s: &[0x006B, 0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006E], substring_i: 212, result: 1, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0072, 0x0065, 0x006E], substring_i: 214, result: 2, method: None },
    Among { s: &[0x0067, 0x0061, 0x0072, 0x0072, 0x0065, 0x006E], substring_i: 215, result: 1, method: None },
    Among { s: &[0x0067, 0x0065, 0x0072, 0x0072, 0x0065, 0x006E], substring_i: 215, result: 1, method: None },
    Among { s: &[0x0075, 0x0072, 0x0072, 0x0065, 0x006E], substring_i: 215, result: 1, method: None },
    Among { s: &[0x0074, 0x0065, 0x006E], substring_i: 214, result: 4, method: None },
    Among { s: &[0x0074, 0x007A, 0x0065, 0x006E], substring_i: 214, result: 4, method: None },
    Among { s: &[0x007A, 0x0061, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0069, 0x006E], substring_i: 221, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0073, 0x0075, 0x006E], substring_i: 226, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x007A, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x006E, 0x0064, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x006E, 0x0064, 0x006F], substring_i: 229, result: 1, method: None },
    Among { s: &[0x0067, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0067, 0x006F], substring_i: 231, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0072, 0x0061, 0x006B, 0x006F], substring_i: 234, result: 5, method: None },
    Among { s: &[0x0074, 0x0061, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061, 0x006B, 0x006F], substring_i: 236, result: 1, method: None },
    Among { s: &[0x0065, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x0069, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x0073, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x006D, 0x0069, 0x006E, 0x0075, 0x0074, 0x0075, 0x006B, 0x006F], substring_i: 241, result: 6, method: None },
    Among { s: &[0x007A, 0x006B, 0x006F], substring_i: 234, result: 1, method: None },
    Among { s: &[0x006E, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0069, 0x006E, 0x006F], substring_i: 244, result: 1, method: None },
    Among { s: &[0x0072, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x006F], substring_i: 246, result: 1, method: None },
    Among { s: &[0x0069, 0x0067, 0x0061, 0x0072, 0x006F], substring_i: 247, result: 9, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072, 0x006F], substring_i: 247, result: 1, method: None },
    Among { s: &[0x007A, 0x0061, 0x0072, 0x006F], substring_i: 247, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F], substring_i: 246, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x0072, 0x006F], substring_i: 246, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x006F], substring_i: 246, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0074, 0x006F], substring_i: 255, result: 1, method: None },
    Among { s: &[0x007A, 0x0074, 0x006F], substring_i: 255, result: 1, method: None },
    Among { s: &[0x0074, 0x0078, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0074, 0x007A, 0x006F], substring_i: 259, result: 1, method: None },
    Among { s: &[0x00F1, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0070], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x0062, 0x0065, 0x0068, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x007A, 0x0065, 0x0068, 0x0061, 0x0072], substring_i: 263, result: 7, method: None },
    Among { s: &[0x006C, 0x0069, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x0074, 0x0069, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0072], substring_i: 263, result: 1, method: None },
    Among { s: &[0x006F, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006B, 0x006F, 0x0072], substring_i: 271, result: 1, method: None },
    Among { s: &[0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0065, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0064, 0x0075], substring_i: 275, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0064, 0x0075], substring_i: 275, result: 1, method: None },
    Among { s: &[0x006C, 0x0065, 0x006B, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0075, 0x0072, 0x0075], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0073, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074, 0x0075], substring_i: 282, result: 4, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074, 0x0075], substring_i: 282, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074, 0x0075], substring_i: 282, result: 1, method: None },
    Among { s: &[0x0074, 0x0078, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x007A, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0075], substring_i: 287, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0074, 0x007A, 0x0075], substring_i: 288, result: 1, method: None },
    Among { s: &[0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x007A], substring_i: 290, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x007A], substring_i: 290, result: 1, method: None },
    Among { s: &[0x0074, 0x007A], substring_i: 290, result: 1, method: None },
    Among { s: &[0x006B, 0x006F, 0x0069, 0x0074, 0x007A], substring_i: 293, result: 1, method: None },
];

static A_2: [Among<BasqueStemmer>; 19] = [
    Among { s: &[0x007A, 0x006C, 0x0065, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006B, 0x0065, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0064, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0067, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x006E, 0x0069, 0x006B], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0072, 0x0069, 0x006B], substring_i: 10, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0069, 0x006B], substring_i: 12, result: 1, method: None },
    Among { s: &[0x007A, 0x0074, 0x0069, 0x006B], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0067, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0072, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0074, 0x006F], substring_i: -1, result: 1, method: None },
];

static G_V: [u16; 3] = [17, 65, 16];

impl BasqueStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_pV = self.p.limit;
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_2: i32 = self.p.cursor;
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 97, 117)) {
                        break 'lab2;
                    }
                    'lab3: {
                        let mut v_3: i32 = self.p.cursor;
                        'lab4: {
                            if !(self.p.out_grouping(&G_V, 97, 117)) {
                                break 'lab4;
                            }
                            'golab5: loop {
                                'lab6: {
                                    if !(self.p.in_grouping(&G_V, 97, 117)) {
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
                        if !(self.p.in_grouping(&G_V, 97, 117)) {
                            break 'lab2;
                        }
                        'golab7: loop {
                            'lab8: {
                                if !(self.p.out_grouping(&G_V, 97, 117)) {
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
                if !(self.p.out_grouping(&G_V, 97, 117)) {
                    break 'lab0;
                }
                'lab9: {
                    let mut v_6: i32 = self.p.cursor;
                    'lab10: {
                        if !(self.p.out_grouping(&G_V, 97, 117)) {
                            break 'lab10;
                        }
                        'golab11: loop {
                            'lab12: {
                                if !(self.p.in_grouping(&G_V, 97, 117)) {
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
                    if !(self.p.in_grouping(&G_V, 97, 117)) {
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
                    if !(self.p.in_grouping(&G_V, 97, 117)) {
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
                    if !(self.p.out_grouping(&G_V, 97, 117)) {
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
                    if !(self.p.in_grouping(&G_V, 97, 117)) {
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
                    if !(self.p.out_grouping(&G_V, 97, 117)) {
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

    fn r_RV(&mut self) -> bool {
        return self.I_pV <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_aditzak(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_0);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0061, 0x0074, 0x0073, 0x0065, 0x0064, 0x0065, 0x006E]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0061, 0x0072, 0x0061, 0x0062, 0x0065, 0x0072, 0x0061]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0062, 0x0061, 0x0064, 0x0069, 0x0074, 0x0075]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_izenak(&mut self) -> bool {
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
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x006A, 0x006F, 0x006B]);
                    break 'sw1;
                }
                4 => {
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0074, 0x0072, 0x0061]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x006D, 0x0069, 0x006E, 0x0075, 0x0074, 0x0075]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x007A, 0x0065, 0x0068, 0x0061, 0x0072]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0067, 0x0065, 0x006C, 0x0064, 0x0069]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0069, 0x0067, 0x0061, 0x0072, 0x006F]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x0061, 0x0075, 0x0072, 0x006B, 0x0061]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_adjetiboak(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_2);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x007A]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        'lp1: loop {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !self.r_aditzak() {
                    break 'lab0;
                }
                continue 'lp1;
            }
            self.p.cursor = self.p.limit - v_2;
            break 'lp1;
        }
        'lp2: loop {
            let mut v_3: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !self.r_izenak() {
                    break 'lab1;
                }
                continue 'lp2;
            }
            self.p.cursor = self.p.limit - v_3;
            break 'lp2;
        }
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_adjetiboak();
        self.p.cursor = self.p.limit - v_4;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
