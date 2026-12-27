// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/LithuanianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct LithuanianStemmer {
    p: Program,
    I_p1: i32,
}

impl Stemmer for LithuanianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = LithuanianStemmer { p: Program::new(word), I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<LithuanianStemmer>; 204] = [
    Among { s: &[0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0061], substring_i: 1, result: -1, method: None },
    Among { s: &[0x006F, 0x0073, 0x006E, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0073, 0x006E, 0x0061], substring_i: 3, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0073, 0x006E, 0x0061], substring_i: 3, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0073, 0x006E, 0x0061], substring_i: 5, result: -1, method: None },
    Among { s: &[0x0079, 0x0073, 0x006E, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0117, 0x0073, 0x006E, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x0065], substring_i: 10, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0065], substring_i: 10, result: -1, method: None },
    Among { s: &[0x006F, 0x006A, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006A, 0x0065], substring_i: 13, result: -1, method: None },
    Among { s: &[0x0075, 0x006A, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006A, 0x0065], substring_i: 15, result: -1, method: None },
    Among { s: &[0x0079, 0x006A, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0079, 0x006A, 0x0065], substring_i: 17, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0079, 0x006A, 0x0065], substring_i: 17, result: -1, method: None },
    Among { s: &[0x0117, 0x006A, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006D, 0x0065], substring_i: 21, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x006D, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x006F, 0x006D, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0117, 0x006D, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x006D, 0x0065], substring_i: 25, result: -1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0073, 0x0065], substring_i: 27, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0073, 0x0065], substring_i: 27, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0073, 0x0065], substring_i: 29, result: -1, method: None },
    Among { s: &[0x0079, 0x0073, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0079, 0x0073, 0x0065], substring_i: 31, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0079, 0x0073, 0x0065], substring_i: 31, result: -1, method: None },
    Among { s: &[0x0117, 0x0073, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0074, 0x0065], substring_i: 35, result: -1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x006B, 0x0069, 0x0074, 0x0065], substring_i: 37, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0074, 0x0065], substring_i: 37, result: -1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x0074, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0117, 0x0074, 0x0065], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x0074, 0x0065], substring_i: 42, result: -1, method: None },
    Among { s: &[0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0069], substring_i: 45, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0061, 0x0069], substring_i: 46, result: -1, method: None },
    Among { s: &[0x0065, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0065, 0x0069], substring_i: 48, result: -1, method: None },
    Among { s: &[0x006B, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x006D, 0x0069], substring_i: 51, result: -1, method: None },
    Among { s: &[0x0075, 0x006D, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006D, 0x0069], substring_i: 53, result: -1, method: None },
    Among { s: &[0x0073, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0073, 0x0069], substring_i: 56, result: -1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073, 0x0069], substring_i: 58, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0065, 0x0073, 0x0069], substring_i: 59, result: -1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0061, 0x0069, 0x0073, 0x0069], substring_i: 61, result: -1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0073, 0x0069], substring_i: 61, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0065, 0x0069, 0x0073, 0x0069], substring_i: 63, result: -1, method: None },
    Among { s: &[0x0075, 0x0069, 0x0073, 0x0069], substring_i: 61, result: -1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0117, 0x006A, 0x006F, 0x0073, 0x0069], substring_i: 66, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0073, 0x0069], substring_i: 66, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0073, 0x0069], substring_i: 68, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0075, 0x006F, 0x0073, 0x0069], substring_i: 69, result: -1, method: None },
    Among { s: &[0x0075, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0073, 0x0069], substring_i: 71, result: -1, method: None },
    Among { s: &[0x010D, 0x0069, 0x0061, 0x0075, 0x0073, 0x0069], substring_i: 72, result: -1, method: None },
    Among { s: &[0x0105, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0117, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0173, 0x0073, 0x0069], substring_i: 55, result: -1, method: None },
    Among { s: &[0x0074, 0x0173, 0x0073, 0x0069], substring_i: 76, result: -1, method: None },
    Among { s: &[0x0074, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0074, 0x0069], substring_i: 81, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0074, 0x0069], substring_i: 81, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0074, 0x0069], substring_i: 83, result: -1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075, 0x0074, 0x0069], substring_i: 85, result: -1, method: None },
    Among { s: &[0x0079, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x0117, 0x0074, 0x0069], substring_i: 78, result: -1, method: None },
    Among { s: &[0x0074, 0x0065, 0x006C, 0x0117, 0x0074, 0x0069], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0117, 0x0074, 0x0069], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0074, 0x0065, 0x0072, 0x0117, 0x0074, 0x0069], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0075, 0x0069], substring_i: 44, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x0069], substring_i: 92, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x0075, 0x0069], substring_i: 93, result: -1, method: None },
    Among { s: &[0x006F, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006D], substring_i: 98, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x006D], substring_i: 101, result: -1, method: None },
    Among { s: &[0x006F, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x006D], substring_i: 105, result: -1, method: None },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E], substring_i: 108, result: -1, method: None },
    Among { s: &[0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006E], substring_i: 110, result: -1, method: None },
    Among { s: &[0x0117, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x006F], substring_i: 114, result: -1, method: None },
    Among { s: &[0x0117, 0x006A, 0x006F], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0075, 0x006F], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0073], substring_i: 119, result: -1, method: None },
    Among { s: &[0x0065, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073], substring_i: 121, result: -1, method: None },
    Among { s: &[0x0069, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0061, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0069, 0x0073], substring_i: 124, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0065, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x006D, 0x0069, 0x0073], substring_i: 127, result: -1, method: None },
    Among { s: &[0x006F, 0x006D, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006D, 0x0069, 0x0073], substring_i: 129, result: -1, method: None },
    Among { s: &[0x0075, 0x006D, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0117, 0x006D, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0079, 0x0073, 0x0069, 0x0073], substring_i: 123, result: -1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006D, 0x0073], substring_i: 136, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x006D, 0x0073], substring_i: 139, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x006D, 0x0073], substring_i: 139, result: -1, method: None },
    Among { s: &[0x006F, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006D, 0x0073], substring_i: 142, result: -1, method: None },
    Among { s: &[0x0075, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0117, 0x006D, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x006F, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0073], substring_i: 147, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0073], substring_i: 147, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0073], substring_i: 149, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0075, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0073], substring_i: 152, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075, 0x0073], substring_i: 153, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x0073], substring_i: 152, result: -1, method: None },
    Among { s: &[0x0079, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0079, 0x0073], substring_i: 156, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0079, 0x0073], substring_i: 156, result: -1, method: None },
    Among { s: &[0x0105, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0069, 0x0105, 0x0073], substring_i: 159, result: -1, method: None },
    Among { s: &[0x0117, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006D, 0x0117, 0x0073], substring_i: 162, result: -1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006D, 0x0117, 0x0073], substring_i: 164, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x006D, 0x0117, 0x0073], substring_i: 164, result: -1, method: None },
    Among { s: &[0x006F, 0x006D, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0117, 0x006D, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x006D, 0x0117, 0x0073], substring_i: 168, result: -1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0074, 0x0117, 0x0073], substring_i: 170, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0074, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0117, 0x0074, 0x0117, 0x0073], substring_i: 161, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x0074, 0x0117, 0x0073], substring_i: 174, result: -1, method: None },
    Among { s: &[0x012F, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x016B, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0074, 0x0173, 0x0073], substring_i: 118, result: -1, method: None },
    Among { s: &[0x0061, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0074], substring_i: 179, result: -1, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0074], substring_i: 181, result: -1, method: None },
    Among { s: &[0x006F, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D, 0x0117, 0x0074], substring_i: 184, result: -1, method: None },
    Among { s: &[0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0075], substring_i: 186, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075], substring_i: 187, result: -1, method: None },
    Among { s: &[0x010D, 0x0069, 0x0061, 0x0075], substring_i: 188, result: -1, method: None },
    Among { s: &[0x0069, 0x0075], substring_i: 186, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0069, 0x0075], substring_i: 190, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0075], substring_i: 190, result: -1, method: None },
    Among { s: &[0x0079], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0105], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0105], substring_i: 194, result: -1, method: None },
    Among { s: &[0x0117], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0119], substring_i: -1, result: -1, method: None },
    Among { s: &[0x012F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x012F], substring_i: 198, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x012F], substring_i: 198, result: -1, method: None },
    Among { s: &[0x0173], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0173], substring_i: 201, result: -1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0173], substring_i: 201, result: -1, method: None },
];

static A_1: [Among<LithuanianStemmer>; 62] = [
    Among { s: &[0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006A], substring_i: 1, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006A], substring_i: 4, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x006A], substring_i: 4, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x006A], substring_i: 6, result: -1, method: None },
    Among { s: &[0x0061, 0x0075, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0105, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0105, 0x006A], substring_i: 9, result: -1, method: None },
    Among { s: &[0x0117, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0173, 0x006A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0173, 0x006A], substring_i: 12, result: -1, method: None },
    Among { s: &[0x006F, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006B], substring_i: 14, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x006C, 0x0069, 0x0075, 0x006B], substring_i: 16, result: -1, method: None },
    Among { s: &[0x0075, 0x010D, 0x0069, 0x0075, 0x006B], substring_i: 16, result: -1, method: None },
    Among { s: &[0x0069, 0x0161, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0079, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0061, 0x006D], substring_i: 23, result: -1, method: None },
    Among { s: &[0x006A, 0x0061, 0x006D], substring_i: 23, result: -1, method: None },
    Among { s: &[0x007A, 0x0067, 0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0069, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0073, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x0070], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0070], substring_i: 29, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0069, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0069, 0x0073], substring_i: 33, result: -1, method: None },
    Among { s: &[0x006F, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006F, 0x0073], substring_i: 35, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0073], substring_i: 35, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0073], substring_i: 37, result: -1, method: None },
    Among { s: &[0x0061, 0x0075, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075, 0x0073], substring_i: 39, result: -1, method: None },
    Among { s: &[0x0105, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0105, 0x0073], substring_i: 41, result: -1, method: None },
    Among { s: &[0x0119, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x0074, 0x0117, 0x0061, 0x0069, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006E, 0x0074], substring_i: 45, result: -1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0061, 0x006E, 0x0074], substring_i: 46, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0074], substring_i: 49, result: -1, method: None },
    Among { s: &[0x0069, 0x0075, 0x006F, 0x0074], substring_i: 50, result: -1, method: None },
    Among { s: &[0x0079, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0079, 0x006B, 0x0161, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0061, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0061, 0x0076], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0076], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0161, 0x0076], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0079, 0x006B, 0x0161, 0x010D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0119], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0117, 0x006A, 0x0119], substring_i: 60, result: -1, method: None },
];

static A_2: [Among<LithuanianStemmer>; 11] = [
    Among { s: &[0x006F, 0x006A, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0117, 0x006A, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0076, 0x0069, 0x006D, 0x0065], substring_i: -1, result: 6, method: None },
    Among { s: &[0x006F, 0x006B, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0061, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0074, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0069, 0x0075, 0x0073], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006F, 0x006B, 0x0061, 0x0074, 0x0117, 0x0073], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0061, 0x0069, 0x0074, 0x0117, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x006F, 0x0074, 0x0117, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 4, method: None },
];

static A_3: [Among<LithuanianStemmer>; 2] = [
    Among { s: &[0x010D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x017E], substring_i: -1, result: 2, method: None },
];

static A_4: [Among<LithuanianStemmer>; 1] = [
    Among { s: &[0x0067, 0x0064], substring_i: -1, result: 1, method: None },
];

static G_V: [u16; 35] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 64, 1, 0, 64, 0, 0, 0, 0, 0, 0, 0, 4, 4];

impl LithuanianStemmer {
    fn r_step1(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_0) == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        self.p.slice_del();
        return true;
    }

    fn r_step2(&mut self) -> bool {
        'lp1: loop {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if self.p.cursor < self.I_p1 {
                    break 'lab0;
                }
                let mut v_3: i32 = self.p.limit_backward;
                self.p.limit_backward = self.I_p1;
                self.p.ket = self.p.cursor;
                if find_among_b(self, &A_1) == 0 {
                    self.p.limit_backward = v_3;
                    break 'lab0;
                }
                self.p.bra = self.p.cursor;
                self.p.limit_backward = v_3;
                self.p.slice_del();
                continue 'lp1;
            }
            self.p.cursor = self.p.limit - v_1;
            break 'lp1;
        }
        return true;
    }

    fn r_fix_conflicts(&mut self) -> bool {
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
                    self.p.slice_from(&[0x0061, 0x0069, 0x0074, 0x0117]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0075, 0x006F, 0x0074, 0x0117]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0117, 0x006A, 0x0069, 0x006D, 0x0061, 0x0073]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0065, 0x0073, 0x0079, 0x0073]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0061, 0x0073, 0x0079, 0x0073]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0061, 0x0076, 0x0069, 0x006D, 0x0061, 0x0073]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x006F, 0x006A, 0x0069, 0x006D, 0x0061, 0x0073]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x006F, 0x006B, 0x0061, 0x0074, 0x0117]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_fix_chdz(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_3);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0074]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0064]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_fix_gd(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_4) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_from(&[0x0067]);
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            let mut v_2: i32 = self.p.cursor;
            'lab1: {
                let mut v_3: i32 = self.p.cursor;
                if !(self.p.eq_s(&[0x0061])) {
                    self.p.cursor = v_2;
                    break 'lab1;
                }
                self.p.cursor = v_3;
                if self.p.length() <= 6 {
                    self.p.cursor = v_2;
                    break 'lab1;
                }
                {
                    let mut c: i32 = self.p.cursor + 1;
                    if c > self.p.limit {
                        self.p.cursor = v_2;
                        break 'lab1;
                    }
                    self.p.cursor = c;
                }
            }
            'golab2: loop {
                'lab3: {
                    if !(self.p.in_grouping(&G_V, 97, 371)) {
                        break 'lab3;
                    }
                    break 'golab2;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            'golab4: loop {
                'lab5: {
                    if !(self.p.out_grouping(&G_V, 97, 371)) {
                        break 'lab5;
                    }
                    break 'golab4;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
        }
        self.p.cursor = v_1;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        self.r_fix_conflicts();
        self.p.cursor = self.p.limit - v_6;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        self.r_step1();
        self.p.cursor = self.p.limit - v_7;
        let mut v_8: i32 = self.p.limit - self.p.cursor;
        self.r_fix_chdz();
        self.p.cursor = self.p.limit - v_8;
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        self.r_step2();
        self.p.cursor = self.p.limit - v_9;
        let mut v_10: i32 = self.p.limit - self.p.cursor;
        self.r_fix_chdz();
        self.p.cursor = self.p.limit - v_10;
        let mut v_11: i32 = self.p.limit - self.p.cursor;
        self.r_fix_gd();
        self.p.cursor = self.p.limit - v_11;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
