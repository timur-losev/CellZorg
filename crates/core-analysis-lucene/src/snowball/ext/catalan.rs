// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/CatalanStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct CatalanStemmer {
    p: Program,
    I_p2: i32,
    I_p1: i32,
}

impl Stemmer for CatalanStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = CatalanStemmer { p: Program::new(word), I_p2: 0, I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<CatalanStemmer>; 13] = [
    Among { s: &[], substring_i: -1, result: 7, method: None },
    Among { s: &[0x00B7], substring_i: 0, result: 6, method: None },
    Among { s: &[0x00E0], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00E1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00E8], substring_i: 0, result: 2, method: None },
    Among { s: &[0x00E9], substring_i: 0, result: 2, method: None },
    Among { s: &[0x00EC], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00ED], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00EF], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00F2], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00F3], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00FA], substring_i: 0, result: 5, method: None },
    Among { s: &[0x00FC], substring_i: 0, result: 5, method: None },
];

static A_1: [Among<CatalanStemmer>; 39] = [
    Among { s: &[0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006C, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006C, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006D, 0x0065], substring_i: 4, result: 1, method: None },
    Among { s: &[0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x0068, 0x0069], substring_i: 8, result: 1, method: None },
    Among { s: &[0x006C, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006C, 0x0069], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0027, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x0068, 0x006F], substring_i: 17, result: 1, method: None },
    Among { s: &[0x006C, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006C, 0x006F], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0027, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006C, 0x0061, 0x0073], substring_i: 22, result: 1, method: None },
    Among { s: &[0x006C, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006C, 0x0065, 0x0073], substring_i: 24, result: 1, method: None },
    Among { s: &[0x0027, 0x006C, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006C, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006C, 0x006F, 0x0073], substring_i: 31, result: 1, method: None },
    Among { s: &[0x006E, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x006E, 0x006F, 0x0073], substring_i: 33, result: 1, method: None },
    Among { s: &[0x0076, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x002D, 0x0075, 0x0073], substring_i: 36, result: 1, method: None },
    Among { s: &[0x0027, 0x0074], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<CatalanStemmer>; 200] = [
    Among { s: &[0x0069, 0x0063, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006C, 0x00F3, 0x0067, 0x0069, 0x0063, 0x0061], substring_i: 0, result: 3, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0061], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E8, 0x006E, 0x0063, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0063, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0069, 0x006E, 0x0069, 0x0061], substring_i: 9, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x00F2, 0x0072, 0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0076, 0x006F, 0x006C, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: 17, result: 1, method: None },
    Among { s: &[0x0071, 0x0075, 0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0061], substring_i: 18, result: 5, method: None },
    Among { s: &[0x0061, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0066, 0x0065, 0x0072, 0x0061], substring_i: 22, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x006F, 0x0072, 0x0061], substring_i: 24, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072, 0x0061], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0075, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006C, 0x0069, 0x0073, 0x0074, 0x0061], substring_i: 36, result: 1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E, 0x0069, 0x0073, 0x0074, 0x0061], substring_i: 36, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0061], substring_i: 39, result: 1, method: None },
    Among { s: &[0x006E, 0x00E7, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x00ED, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063], substring_i: -1, result: 4, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0074, 0x0069, 0x0063], substring_i: 43, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0067, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0065], substring_i: 49, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x006C, 0x0065], substring_i: 49, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006C, 0x0069, 0x0073, 0x006D, 0x0065], substring_i: 52, result: 1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E, 0x0069, 0x0073, 0x006D, 0x0065], substring_i: 52, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0073, 0x006D, 0x0065], substring_i: 52, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0063, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F, 0x0072, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0076, 0x006F, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0061, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EC, 0x0073, 0x0073, 0x0065, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0065, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0071, 0x0075, 0x00ED, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: 73, result: 5, method: None },
    Among { s: &[0x0061, 0x006D, 0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EC, 0x0073, 0x0073, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0066, 0x0069, 0x0063, 0x0061, 0x0072], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0065, 0x0067, 0x0061, 0x0072], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0065, 0x006A, 0x0061, 0x0072], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x0072], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x0061, 0x0072], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0066, 0x0065, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x006F, 0x0072], substring_i: 84, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x006F, 0x0072, 0x0061, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006C, 0x00F3, 0x0067, 0x0069, 0x0063, 0x0073], substring_i: 88, result: 3, method: None },
    Among { s: &[0x0075, 0x0064, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0063, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0065, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E8, 0x006E, 0x0063, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0063, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x006E, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0072, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x00F2, 0x0072, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x006C, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0065, 0x0073], substring_i: 103, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x006C, 0x0065, 0x0073], substring_i: 103, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0065, 0x0073], substring_i: 106, result: 1, method: None },
    Among { s: &[0x0071, 0x0075, 0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0065, 0x0073], substring_i: 107, result: 5, method: None },
    Among { s: &[0x0066, 0x006F, 0x0072, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006C, 0x0069, 0x0073, 0x006D, 0x0065, 0x0073], substring_i: 110, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x006F, 0x0072, 0x0065, 0x0073], substring_i: 114, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x006F, 0x0072, 0x0065, 0x0073], substring_i: 115, result: 1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061, 0x006C, 0x0069, 0x0073, 0x0074, 0x0065, 0x0073], substring_i: 124, result: 1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E, 0x0069, 0x0073, 0x0074, 0x0065, 0x0073], substring_i: 124, result: 1, method: None },
    Among { s: &[0x0069, 0x0071, 0x0075, 0x0065, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006C, 0x00F3, 0x0067, 0x0069, 0x0071, 0x0075, 0x0065, 0x0073], substring_i: 127, result: 3, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0065, 0x0073], substring_i: 129, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x00ED, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x006C, 0x006C, 0x0065, 0x006E, 0x0067, 0x00FC, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0063, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x006F, 0x0072, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C, 0x0073], substring_i: 138, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x006C, 0x0073], substring_i: 138, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0073], substring_i: 141, result: 1, method: None },
    Among { s: &[0x0071, 0x0075, 0x00ED, 0x0073, 0x0073, 0x0069, 0x006D, 0x0073], substring_i: 142, result: 5, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0063, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: 144, result: 1, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: 145, result: 2, method: None },
    Among { s: &[0x0065, 0x0073, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0073, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0072, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x006F, 0x0072, 0x0073], substring_i: 152, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072, 0x0073], substring_i: 153, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x006F, 0x0072, 0x0073], substring_i: 153, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x0074, 0x0073], substring_i: 156, result: 1, method: None },
    Among { s: &[0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0061, 0x0074, 0x0073], substring_i: 157, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074, 0x0073], substring_i: 157, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074, 0x0073], substring_i: 159, result: 1, method: None },
    Among { s: &[0x00EF, 0x0074, 0x0061, 0x0074, 0x0073], substring_i: 156, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074, 0x0073], substring_i: 164, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0065, 0x006E, 0x0074, 0x0073], substring_i: 165, result: 1, method: None },
    Among { s: &[0x006F, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0075, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0072, 0x0069, 0x0075, 0x0073], substring_i: 169, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0075, 0x0073], substring_i: 169, result: 1, method: None },
    Among { s: &[0x00E8, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x00ED, 0x0073], substring_i: 174, result: 1, method: None },
    Among { s: &[0x00F3, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0061, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0061, 0x0074], substring_i: 177, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074], substring_i: 177, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0069, 0x0074, 0x0061, 0x0074], substring_i: 179, result: 1, method: None },
    Among { s: &[0x00EF, 0x0074, 0x0061, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x006E, 0x0074], substring_i: 184, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074], substring_i: 184, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 186, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0061, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 187, result: 1, method: None },
    Among { s: &[0x006F, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EC, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0072, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00F3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00F3], substring_i: 196, result: 1, method: None },
    Among { s: &[0x0063, 0x0069, 0x00F3], substring_i: 197, result: 1, method: None },
    Among { s: &[0x0061, 0x0063, 0x0069, 0x00F3], substring_i: 198, result: 1, method: None },
];

static A_3: [Among<CatalanStemmer>; 283] = [
    Among { s: &[0x0061, 0x0062, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0063, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0063, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0063, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0064, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0061], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x0061], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0076, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0078, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0061], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00ED, 0x0061], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0061], substring_i: 19, result: 1, method: None },
    Among { s: &[0x00EF, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0072, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0072, 0x0065], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0071, 0x0075, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00E0, 0x0072, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00ED, 0x0072, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00E0, 0x0073, 0x0073, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073, 0x0073, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0069, 0x0067, 0x0075, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00EF, 0x0067, 0x0075, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00E0, 0x0076, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00E1, 0x0076, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00EC, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x00ED, 0x0065, 0x006D], substring_i: 42, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0065, 0x006D], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0065, 0x006D], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E8, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x00ED, 0x0061, 0x006E], substring_i: 66, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0061, 0x006E], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00ED, 0x0061, 0x006E], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0061, 0x006E], substring_i: 72, result: 1, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0065, 0x006E], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x0065, 0x006E], substring_i: 77, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00E0, 0x0072, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00EF, 0x0072, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0073, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0071, 0x0075, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0071, 0x0075, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0071, 0x0075, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x0078, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0065, 0x006E], substring_i: 96, result: 1, method: None },
    Among { s: &[0x00EF, 0x0078, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x00EF, 0x0065, 0x006E], substring_i: 76, result: 1, method: None },
    Among { s: &[0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069, 0x006E], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0073, 0x0069, 0x006E], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0069, 0x006E], substring_i: 102, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x006E], substring_i: 102, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0069, 0x006E], substring_i: 102, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x006E], substring_i: 102, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0073, 0x0069, 0x006E], substring_i: 102, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0071, 0x0075, 0x0069, 0x006E], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0069, 0x006E], substring_i: 100, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x006F, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072, 0x006F, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E1, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00E1, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E1, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00EF, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0064, 0x006F], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0065, 0x006E, 0x0064, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0078, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x006F], substring_i: 121, result: 1, method: None },
    Among { s: &[0x00EF, 0x0078, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x007A, 0x0061, 0x0072], substring_i: 125, result: 1, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0065, 0x0072], substring_i: 127, result: 1, method: None },
    Among { s: &[0x0069, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x00ED, 0x0061, 0x0073], substring_i: 131, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0061, 0x0073], substring_i: 137, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00ED, 0x0061, 0x0073], substring_i: 137, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0061, 0x0073], substring_i: 137, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0075, 0x0064, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x00EF, 0x0064, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0067, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0069, 0x0065, 0x0073], substring_i: 148, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x0065, 0x0073], substring_i: 148, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x00EF, 0x0072, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0071, 0x0075, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0071, 0x0075, 0x0065, 0x0073], substring_i: 161, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0071, 0x0075, 0x0065, 0x0073], substring_i: 161, result: 1, method: None },
    Among { s: &[0x0061, 0x0076, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0069, 0x0078, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0065, 0x0073], substring_i: 165, result: 1, method: None },
    Among { s: &[0x00EF, 0x0078, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x00EF, 0x0065, 0x0073], substring_i: 142, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x0061, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0061, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072, 0x0061, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0061, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0061, 0x0069, 0x0073], substring_i: 172, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00ED, 0x0061, 0x0069, 0x0073], substring_i: 172, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0061, 0x0069, 0x0073], substring_i: 172, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0065, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073, 0x0065, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0074, 0x0065, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0069, 0x0073], substring_i: 181, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x0073], substring_i: 181, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0069, 0x0073], substring_i: 181, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x0073], substring_i: 181, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073, 0x0073, 0x0069, 0x0073], substring_i: 181, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0071, 0x0075, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E9, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00E9, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E9, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0064, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1, 0x0062, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 197, result: 1, method: None },
    Among { s: &[0x00E1, 0x0072, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 197, result: 1, method: None },
    Among { s: &[0x0069, 0x00E9, 0x0072, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 197, result: 1, method: None },
    Among { s: &[0x00ED, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 197, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 201, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00ED, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 201, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0061, 0x006D, 0x006F, 0x0073], substring_i: 201, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1, 0x0073, 0x0065, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00E9, 0x0073, 0x0065, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x006F, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x006F, 0x0072, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0073, 0x0073], substring_i: 212, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E0, 0x0073], substring_i: 218, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E0, 0x0073], substring_i: 218, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E1, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00E1, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E1, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E9, 0x0073], substring_i: 224, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00EF, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0075, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0075], substring_i: 235, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0072, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0072, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: 244, result: 1, method: None },
    Among { s: &[0x00E0, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073, 0x0073, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0067, 0x0075, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0067, 0x0075, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0076, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1, 0x0076, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EC, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00EC, 0x0065, 0x0075], substring_i: 253, result: 1, method: None },
    Among { s: &[0x00ED, 0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00ED, 0x0065, 0x0075], substring_i: 255, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED, 0x0065, 0x0075], substring_i: 255, result: 1, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E8, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED, 0x0073, 0x0073, 0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0078], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0069, 0x0078], substring_i: 265, result: 1, method: None },
    Among { s: &[0x00EF, 0x0078], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A, 0x00E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x00E9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x00E9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00E9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00EF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x00F3], substring_i: -1, result: 1, method: None },
];

static A_4: [Among<CatalanStemmer>; 22] = [
    Among { s: &[0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073], substring_i: 6, result: 1, method: None },
    Among { s: &[0x006F, 0x0073], substring_i: 6, result: 1, method: None },
    Among { s: &[0x00EF, 0x0073], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0071, 0x0075], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0074, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00ED], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00F3], substring_i: -1, result: 1, method: None },
];

static G_V: [u16; 20] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 129, 81, 6, 10];

impl CatalanStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'golab1: loop {
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 97, 252)) {
                        break 'lab2;
                    }
                    break 'golab1;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            'golab3: loop {
                'lab4: {
                    if !(self.p.out_grouping(&G_V, 97, 252)) {
                        break 'lab4;
                    }
                    break 'golab3;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
            'golab5: loop {
                'lab6: {
                    if !(self.p.in_grouping(&G_V, 97, 252)) {
                        break 'lab6;
                    }
                    break 'golab5;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            'golab7: loop {
                'lab8: {
                    if !(self.p.out_grouping(&G_V, 97, 252)) {
                        break 'lab8;
                    }
                    break 'golab7;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            self.I_p2 = self.p.cursor;
        }
        self.p.cursor = v_1;
        return true;
    }

    fn r_cleaning(&mut self) -> bool {
        let mut among_var: i32 = 0;
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                self.p.bra = self.p.cursor;
                among_var = find_among(self, &A_0);
                self.p.ket = self.p.cursor;
                'sw2: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x0061]);
                            break 'sw2;
                        }
                        2 => {
                            self.p.slice_from(&[0x0065]);
                            break 'sw2;
                        }
                        3 => {
                            self.p.slice_from(&[0x0069]);
                            break 'sw2;
                        }
                        4 => {
                            self.p.slice_from(&[0x006F]);
                            break 'sw2;
                        }
                        5 => {
                            self.p.slice_from(&[0x0075]);
                            break 'sw2;
                        }
                        6 => {
                            self.p.slice_from(&[0x002E]);
                            break 'sw2;
                        }
                        7 => {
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

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_attached_pronoun(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_standard_suffix(&mut self) -> bool {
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
                    if !self.r_R1() {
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
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_from(&[0x006C, 0x006F, 0x0067]);
                    break 'sw1;
                }
                4 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0063]);
                    break 'sw1;
                }
                5 => {
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_from(&[0x0063]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_verb_suffix(&mut self) -> bool {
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
                    if !self.r_R1() {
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
                _ => {}
            }
        }
        return true;
    }

    fn r_residual_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_4);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_from(&[0x0069, 0x0063]);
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
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_attached_pronoun();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_4: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !self.r_standard_suffix() {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_4;
                if !self.r_verb_suffix() {
                    break 'lab0;
                }
            }
        }
        self.p.cursor = self.p.limit - v_3;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_residual_suffix();
        self.p.cursor = self.p.limit - v_5;
        self.p.cursor = self.p.limit_backward;
        let mut v_6: i32 = self.p.cursor;
        self.r_cleaning();
        self.p.cursor = v_6;
        return true;
    }
}
