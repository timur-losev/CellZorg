// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/YiddishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct YiddishStemmer {
    p: Program,
    I_x: i32,
    I_p1: i32,
}

impl Stemmer for YiddishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = YiddishStemmer { p: Program::new(word), I_x: 0, I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<YiddishStemmer>; 8] = [
    Among { s: &[0x05D5, 0x05D5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D5, 0x05D9], substring_i: -1, result: 2, method: None },
    Among { s: &[0x05D9, 0x05D9], substring_i: -1, result: 3, method: None },
    Among { s: &[0x05DA], substring_i: -1, result: 4, method: None },
    Among { s: &[0x05DD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x05DF], substring_i: -1, result: 6, method: None },
    Among { s: &[0x05E3], substring_i: -1, result: 7, method: None },
    Among { s: &[0x05E5], substring_i: -1, result: 8, method: None },
];

static A_1: [Among<YiddishStemmer>; 40] = [
    Among { s: &[0x05D0, 0x05D3, 0x05D5, 0x05E8, 0x05DB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D4, 0x05D9, 0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D4, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D4, 0x05F2, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D5, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D5, 0x05E0, 0x05D8, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05D9, 0x05D1, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E0, 0x05D8], substring_i: 7, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E0, 0x05D8, 0x05E7, 0x05E2, 0x05D2, 0x05E0], substring_i: 8, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E0, 0x05D9, 0x05D3, 0x05E2, 0x05E8], substring_i: 7, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E4, 0x05D9, 0x05E8], substring_i: 11, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E7, 0x05E2, 0x05D2, 0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05D0, 0x05E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05D5, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05D5, 0x05E0, 0x05D8, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05D9, 0x05D1, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05F1, 0x05E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05F1, 0x05E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05E8, 0x05F2, 0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05F0, 0x05E2, 0x05E7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05F1, 0x05E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05F1, 0x05E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D0, 0x05F2, 0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D1, 0x05D0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D1, 0x05F2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D3, 0x05D5, 0x05E8, 0x05DB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D3, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05DE, 0x05D9, 0x05D8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E0, 0x05D0, 0x05DB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E4, 0x05D0, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E4, 0x05D0, 0x05E8, 0x05D1, 0x05F2], substring_i: 31, result: 1, method: None },
    Among { s: &[0x05E4, 0x05D0, 0x05E8, 0x05F1, 0x05E1], substring_i: 31, result: 1, method: None },
    Among { s: &[0x05E4, 0x05D5, 0x05E0, 0x05D0, 0x05E0, 0x05D3, 0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E6, 0x05D5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E6, 0x05D5, 0x05D6, 0x05D0, 0x05DE, 0x05E2, 0x05E0], substring_i: 35, result: 1, method: None },
    Among { s: &[0x05E6, 0x05D5, 0x05E0, 0x05F1, 0x05E4], substring_i: 35, result: 1, method: None },
    Among { s: &[0x05E6, 0x05D5, 0x05E8, 0x05D9, 0x05E7], substring_i: 35, result: 1, method: None },
    Among { s: &[0x05E6, 0x05E2], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<YiddishStemmer>; 4] = [
    Among { s: &[0x05D3, 0x05D6, 0x05E9], substring_i: -1, result: -1, method: None },
    Among { s: &[0x05E9, 0x05D8, 0x05E8], substring_i: -1, result: -1, method: None },
    Among { s: &[0x05E9, 0x05D8, 0x05E9], substring_i: -1, result: -1, method: None },
    Among { s: &[0x05E9, 0x05E4, 0x05E8], substring_i: -1, result: -1, method: None },
];

static A_3: [Among<YiddishStemmer>; 26] = [
    Among { s: &[0x05E7, 0x05DC, 0x05D9, 0x05D1], substring_i: -1, result: 9, method: None },
    Among { s: &[0x05E8, 0x05D9, 0x05D1], substring_i: -1, result: 10, method: None },
    Among { s: &[0x05D8, 0x05E8, 0x05D9, 0x05D1], substring_i: 1, result: 7, method: None },
    Among { s: &[0x05E9, 0x05E8, 0x05D9, 0x05D1], substring_i: 1, result: 15, method: None },
    Among { s: &[0x05D4, 0x05F1, 0x05D1], substring_i: -1, result: 23, method: None },
    Among { s: &[0x05E9, 0x05F0, 0x05D9, 0x05D2], substring_i: -1, result: 12, method: None },
    Among { s: &[0x05D2, 0x05D0, 0x05E0, 0x05D2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D6, 0x05D5, 0x05E0, 0x05D2], substring_i: -1, result: 18, method: None },
    Among { s: &[0x05E9, 0x05DC, 0x05D5, 0x05E0, 0x05D2], substring_i: -1, result: 21, method: None },
    Among { s: &[0x05E6, 0x05F0, 0x05D5, 0x05E0, 0x05D2], substring_i: -1, result: 20, method: None },
    Among { s: &[0x05D1, 0x05F1, 0x05D2], substring_i: -1, result: 22, method: None },
    Among { s: &[0x05D1, 0x05D5, 0x05E0, 0x05D3], substring_i: -1, result: 16, method: None },
    Among { s: &[0x05F0, 0x05D9, 0x05D6], substring_i: -1, result: 6, method: None },
    Among { s: &[0x05D1, 0x05D9, 0x05D8], substring_i: -1, result: 4, method: None },
    Among { s: &[0x05DC, 0x05D9, 0x05D8], substring_i: -1, result: 8, method: None },
    Among { s: &[0x05DE, 0x05D9, 0x05D8], substring_i: -1, result: 3, method: None },
    Among { s: &[0x05E9, 0x05E0, 0x05D9, 0x05D8], substring_i: -1, result: 14, method: None },
    Among { s: &[0x05E0, 0x05D5, 0x05DE], substring_i: -1, result: 2, method: None },
    Among { s: &[0x05E9, 0x05D8, 0x05D0, 0x05E0], substring_i: -1, result: 25, method: None },
    Among { s: &[0x05D1, 0x05D9, 0x05E1], substring_i: -1, result: 5, method: None },
    Among { s: &[0x05E9, 0x05DE, 0x05D9, 0x05E1], substring_i: -1, result: 13, method: None },
    Among { s: &[0x05E8, 0x05D9, 0x05E1], substring_i: -1, result: 11, method: None },
    Among { s: &[0x05D8, 0x05E8, 0x05D5, 0x05E0, 0x05E7], substring_i: -1, result: 19, method: None },
    Among { s: &[0x05E4, 0x05D0, 0x05E8, 0x05DC, 0x05F1, 0x05E8], substring_i: -1, result: 24, method: None },
    Among { s: &[0x05E9, 0x05F0, 0x05F1, 0x05E8], substring_i: -1, result: 26, method: None },
    Among { s: &[0x05F0, 0x05D5, 0x05D8, 0x05E9], substring_i: -1, result: 17, method: None },
];

static A_4: [Among<YiddishStemmer>; 79] = [
    Among { s: &[0x05D5, 0x05E0, 0x05D2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E1, 0x05D8, 0x05D5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D1, 0x05E8, 0x05D0, 0x05DB, 0x05D8], substring_i: 2, result: 31, method: None },
    Among { s: &[0x05E1, 0x05D8], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E1, 0x05D8], substring_i: 4, result: 33, method: None },
    Among { s: &[0x05E2, 0x05D8], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05E9, 0x05D0, 0x05E4, 0x05D8], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05D4, 0x05F2, 0x05D8], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05E7, 0x05F2, 0x05D8], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E7, 0x05F2, 0x05D8], substring_i: 9, result: 1, method: None },
    Among { s: &[0x05DC, 0x05E2, 0x05DB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E2, 0x05DC, 0x05E2, 0x05DB], substring_i: 11, result: 1, method: None },
    Among { s: &[0x05D9, 0x05D6, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D9, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E2, 0x05DE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05E2, 0x05DE], substring_i: 15, result: 3, method: None },
    Among { s: &[0x05D8, 0x05E2, 0x05E0, 0x05E2, 0x05DE], substring_i: 16, result: 4, method: None },
    Among { s: &[0x05E0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E7, 0x05DC, 0x05D9, 0x05D1, 0x05E0], substring_i: 18, result: 14, method: None },
    Among { s: &[0x05E8, 0x05D9, 0x05D1, 0x05E0], substring_i: 18, result: 15, method: None },
    Among { s: &[0x05D8, 0x05E8, 0x05D9, 0x05D1, 0x05E0], substring_i: 20, result: 12, method: None },
    Among { s: &[0x05E9, 0x05E8, 0x05D9, 0x05D1, 0x05E0], substring_i: 20, result: 7, method: None },
    Among { s: &[0x05D4, 0x05F1, 0x05D1, 0x05E0], substring_i: 18, result: 27, method: None },
    Among { s: &[0x05E9, 0x05F0, 0x05D9, 0x05D2, 0x05E0], substring_i: 18, result: 17, method: None },
    Among { s: &[0x05D6, 0x05D5, 0x05E0, 0x05D2, 0x05E0], substring_i: 18, result: 22, method: None },
    Among { s: &[0x05E9, 0x05DC, 0x05D5, 0x05E0, 0x05D2, 0x05E0], substring_i: 18, result: 25, method: None },
    Among { s: &[0x05E6, 0x05F0, 0x05D5, 0x05E0, 0x05D2, 0x05E0], substring_i: 18, result: 24, method: None },
    Among { s: &[0x05D1, 0x05F1, 0x05D2, 0x05E0], substring_i: 18, result: 26, method: None },
    Among { s: &[0x05D1, 0x05D5, 0x05E0, 0x05D3, 0x05E0], substring_i: 18, result: 20, method: None },
    Among { s: &[0x05F0, 0x05D9, 0x05D6, 0x05E0], substring_i: 18, result: 11, method: None },
    Among { s: &[0x05D8, 0x05E0], substring_i: 18, result: 4, method: None },
    Among { s: &[0x0047, 0x0045, 0x05D1, 0x05D9, 0x05D8, 0x05E0], substring_i: 31, result: 9, method: None },
    Among { s: &[0x0047, 0x0045, 0x05DC, 0x05D9, 0x05D8, 0x05E0], substring_i: 31, result: 13, method: None },
    Among { s: &[0x0047, 0x0045, 0x05DE, 0x05D9, 0x05D8, 0x05E0], substring_i: 31, result: 8, method: None },
    Among { s: &[0x05E9, 0x05E0, 0x05D9, 0x05D8, 0x05E0], substring_i: 31, result: 19, method: None },
    Among { s: &[0x05E1, 0x05D8, 0x05E0], substring_i: 31, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E1, 0x05D8, 0x05E0], substring_i: 36, result: 1, method: None },
    Among { s: &[0x05E2, 0x05D8, 0x05E0], substring_i: 31, result: 1, method: None },
    Among { s: &[0x0047, 0x0045, 0x05D1, 0x05D9, 0x05E1, 0x05E0], substring_i: 18, result: 10, method: None },
    Among { s: &[0x05E9, 0x05DE, 0x05D9, 0x05E1, 0x05E0], substring_i: 18, result: 18, method: None },
    Among { s: &[0x0047, 0x0045, 0x05E8, 0x05D9, 0x05E1, 0x05E0], substring_i: 18, result: 16, method: None },
    Among { s: &[0x05E2, 0x05E0], substring_i: 18, result: 1, method: None },
    Among { s: &[0x05D2, 0x05D0, 0x05E0, 0x05D2, 0x05E2, 0x05E0], substring_i: 42, result: 5, method: None },
    Among { s: &[0x05E2, 0x05DC, 0x05E2, 0x05E0], substring_i: 42, result: 1, method: None },
    Among { s: &[0x05E0, 0x05D5, 0x05DE, 0x05E2, 0x05E0], substring_i: 42, result: 6, method: None },
    Among { s: &[0x05D9, 0x05D6, 0x05DE, 0x05E2, 0x05E0], substring_i: 42, result: 1, method: None },
    Among { s: &[0x05E9, 0x05D8, 0x05D0, 0x05E0, 0x05E2, 0x05E0], substring_i: 42, result: 29, method: None },
    Among { s: &[0x05D8, 0x05E8, 0x05D5, 0x05E0, 0x05E7, 0x05E0], substring_i: 18, result: 23, method: None },
    Among { s: &[0x05E4, 0x05D0, 0x05E8, 0x05DC, 0x05F1, 0x05E8, 0x05E0], substring_i: 18, result: 28, method: None },
    Among { s: &[0x05E9, 0x05F0, 0x05F1, 0x05E8, 0x05E0], substring_i: 18, result: 30, method: None },
    Among { s: &[0x05F0, 0x05D5, 0x05D8, 0x05E9, 0x05E0], substring_i: 18, result: 21, method: None },
    Among { s: &[0x05D2, 0x05F2, 0x05E0], substring_i: 18, result: 5, method: None },
    Among { s: &[0x05E1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D8, 0x05E1], substring_i: 53, result: 4, method: None },
    Among { s: &[0x05E2, 0x05D8, 0x05E1], substring_i: 54, result: 1, method: None },
    Among { s: &[0x05E0, 0x05E1], substring_i: 53, result: 1, method: None },
    Among { s: &[0x05D8, 0x05E0, 0x05E1], substring_i: 56, result: 4, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05E1], substring_i: 56, result: 3, method: None },
    Among { s: &[0x05E2, 0x05E1], substring_i: 53, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E2, 0x05E1], substring_i: 59, result: 2, method: None },
    Among { s: &[0x05E2, 0x05DC, 0x05E2, 0x05E1], substring_i: 59, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E8, 0x05E1], substring_i: 53, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05E2, 0x05E8, 0x05E1], substring_i: 62, result: 1, method: None },
    Among { s: &[0x05E2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D8, 0x05E2], substring_i: 64, result: 4, method: None },
    Among { s: &[0x05E1, 0x05D8, 0x05E2], substring_i: 65, result: 1, method: None },
    Among { s: &[0x05E2, 0x05D8, 0x05E2], substring_i: 65, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E2], substring_i: 64, result: -1, method: None },
    Among { s: &[0x05E2, 0x05DC, 0x05E2], substring_i: 64, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05E2], substring_i: 64, result: 3, method: None },
    Among { s: &[0x05D8, 0x05E2, 0x05E0, 0x05E2], substring_i: 70, result: 4, method: None },
    Among { s: &[0x05E2, 0x05E8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D8, 0x05E2, 0x05E8], substring_i: 72, result: 4, method: None },
    Among { s: &[0x05E1, 0x05D8, 0x05E2, 0x05E8], substring_i: 73, result: 1, method: None },
    Among { s: &[0x05E2, 0x05D8, 0x05E2, 0x05E8], substring_i: 73, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05E2, 0x05E8], substring_i: 72, result: 3, method: None },
    Among { s: &[0x05D8, 0x05E2, 0x05E0, 0x05E2, 0x05E8], substring_i: 76, result: 4, method: None },
    Among { s: &[0x05D5, 0x05EA], substring_i: -1, result: 32, method: None },
];

static A_5: [Among<YiddishStemmer>; 6] = [
    Among { s: &[0x05D5, 0x05E0, 0x05D2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E9, 0x05D0, 0x05E4, 0x05D8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D4, 0x05F2, 0x05D8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05E7, 0x05F2, 0x05D8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E7, 0x05F2, 0x05D8], substring_i: 3, result: 1, method: None },
    Among { s: &[0x05DC], substring_i: -1, result: 2, method: None },
];

static A_6: [Among<YiddishStemmer>; 9] = [
    Among { s: &[0x05D9, 0x05D2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x05D3, 0x05D9, 0x05E7], substring_i: 1, result: 1, method: None },
    Among { s: &[0x05E0, 0x05D3, 0x05D9, 0x05E7], substring_i: 2, result: 1, method: None },
    Among { s: &[0x05E2, 0x05E0, 0x05D3, 0x05D9, 0x05E7], substring_i: 3, result: 1, method: None },
    Among { s: &[0x05D1, 0x05DC, 0x05D9, 0x05E7], substring_i: 1, result: -1, method: None },
    Among { s: &[0x05D2, 0x05DC, 0x05D9, 0x05E7], substring_i: 1, result: -1, method: None },
    Among { s: &[0x05E0, 0x05D9, 0x05E7], substring_i: 1, result: 1, method: None },
    Among { s: &[0x05D9, 0x05E9], substring_i: -1, result: 1, method: None },
];

static G_NIKED: [u16; 3] = [255, 155, 6];
static G_VOWEL: [u16; 5] = [33, 2, 4, 0, 6];
static G_CONSONANT: [u16; 4] = [239, 254, 253, 131];

impl YiddishStemmer {
    fn r_prelude(&mut self) -> bool {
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
                                        {
                                            let mut v_4: i32 = self.p.cursor;
                                            'lab4: {
                                                if !(self.p.eq_s(&[0x05BC])) {
                                                    break 'lab4;
                                                }
                                                break 'lab3;
                                            }
                                            self.p.cursor = v_4;
                                        }
                                        self.p.slice_from(&[0x05F0]);
                                        break 'sw2;
                                    }
                                    2 => {
                                        {
                                            let mut v_5: i32 = self.p.cursor;
                                            'lab5: {
                                                if !(self.p.eq_s(&[0x05B4])) {
                                                    break 'lab5;
                                                }
                                                break 'lab3;
                                            }
                                            self.p.cursor = v_5;
                                        }
                                        self.p.slice_from(&[0x05F1]);
                                        break 'sw2;
                                    }
                                    3 => {
                                        {
                                            let mut v_6: i32 = self.p.cursor;
                                            'lab6: {
                                                if !(self.p.eq_s(&[0x05B4])) {
                                                    break 'lab6;
                                                }
                                                break 'lab3;
                                            }
                                            self.p.cursor = v_6;
                                        }
                                        self.p.slice_from(&[0x05F2]);
                                        break 'sw2;
                                    }
                                    4 => {
                                        self.p.slice_from(&[0x05DB]);
                                        break 'sw2;
                                    }
                                    5 => {
                                        self.p.slice_from(&[0x05DE]);
                                        break 'sw2;
                                    }
                                    6 => {
                                        self.p.slice_from(&[0x05E0]);
                                        break 'sw2;
                                    }
                                    7 => {
                                        self.p.slice_from(&[0x05E4]);
                                        break 'sw2;
                                    }
                                    8 => {
                                        self.p.slice_from(&[0x05E6]);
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
        let mut v_7: i32 = self.p.cursor;
        'lab7: {
            'lp3: loop {
                let mut v_8: i32 = self.p.cursor;
                'lab8: {
                    'golab9: loop {
                        let mut v_9: i32 = self.p.cursor;
                        'lab10: {
                            self.p.bra = self.p.cursor;
                            if !(self.p.in_grouping(&G_NIKED, 1456, 1474)) {
                                break 'lab10;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.slice_del();
                            self.p.cursor = v_9;
                            break 'golab9;
                        }
                        self.p.cursor = v_9;
                        if self.p.cursor >= self.p.limit {
                            break 'lab8;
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
        self.I_p1 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s(&[0x05D2, 0x05E2])) {
                self.p.cursor = v_1;
                break 'lab0;
            }
            self.p.ket = self.p.cursor;
            {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'lab2: {
                        let mut v_3: i32 = self.p.cursor;
                        'lab3: {
                            if !(self.p.eq_s(&[0x05DC, 0x05D8])) {
                                break 'lab3;
                            }
                            break 'lab2;
                        }
                        self.p.cursor = v_3;
                        if !(self.p.eq_s(&[0x05D1, 0x05E0])) {
                            break 'lab1;
                        }
                    }
                    self.p.cursor = v_1;
                    break 'lab0;
                }
                self.p.cursor = v_2;
            }
            self.p.slice_from(&[0x0047, 0x0045]);
        }
        let mut v_4: i32 = self.p.cursor;
        'lab4: {
            if find_among(self, &A_1) == 0 {
                self.p.cursor = v_4;
                break 'lab4;
            }
            'lab5: {
                let mut v_5: i32 = self.p.cursor;
                'lab6: {
                    let mut v_6: i32 = self.p.cursor;
                    'lab7: {
                        let mut v_7: i32 = self.p.cursor;
                        'lab8: {
                            if !(self.p.eq_s(&[0x05E6, 0x05D5, 0x05D2, 0x05E0])) {
                                break 'lab8;
                            }
                            break 'lab7;
                        }
                        self.p.cursor = v_7;
                        'lab9: {
                            if !(self.p.eq_s(&[0x05E6, 0x05D5, 0x05E7, 0x05D8])) {
                                break 'lab9;
                            }
                            break 'lab7;
                        }
                        self.p.cursor = v_7;
                        if !(self.p.eq_s(&[0x05E6, 0x05D5, 0x05E7, 0x05E0])) {
                            break 'lab6;
                        }
                    }
                    if self.p.cursor < self.p.limit {
                        break 'lab6;
                    }
                    self.p.cursor = v_6;
                    break 'lab5;
                }
                self.p.cursor = v_5;
                'lab10: {
                    let mut v_8: i32 = self.p.cursor;
                    if !(self.p.eq_s(&[0x05D2, 0x05E2, 0x05D1, 0x05E0])) {
                        break 'lab10;
                    }
                    self.p.cursor = v_8;
                    break 'lab5;
                }
                self.p.cursor = v_5;
                'lab11: {
                    self.p.bra = self.p.cursor;
                    if !(self.p.eq_s(&[0x05D2, 0x05E2])) {
                        break 'lab11;
                    }
                    self.p.ket = self.p.cursor;
                    self.p.slice_from(&[0x0047, 0x0045]);
                    break 'lab5;
                }
                self.p.cursor = v_5;
                self.p.bra = self.p.cursor;
                if !(self.p.eq_s(&[0x05E6, 0x05D5])) {
                    self.p.cursor = v_4;
                    break 'lab4;
                }
                self.p.ket = self.p.cursor;
                self.p.slice_from(&[0x0054, 0x0053, 0x0055]);
            }
        }
        let mut v_9: i32 = self.p.cursor;
        {
            let mut c: i32 = self.p.cursor + 3;
            if c > self.p.limit {
                return false;
            }
            self.p.cursor = c;
        }
        self.I_x = self.p.cursor;
        self.p.cursor = v_9;
        let mut v_10: i32 = self.p.cursor;
        'lab12: {
            if find_among(self, &A_2) == 0 {
                self.p.cursor = v_10;
                break 'lab12;
            }
        }
        {
            let mut v_11: i32 = self.p.cursor;
            'lab13: {
                if !(self.p.in_grouping(&G_CONSONANT, 1489, 1520)) {
                    break 'lab13;
                }
                if !(self.p.in_grouping(&G_CONSONANT, 1489, 1520)) {
                    break 'lab13;
                }
                if !(self.p.in_grouping(&G_CONSONANT, 1489, 1520)) {
                    break 'lab13;
                }
                self.I_p1 = self.p.cursor;
                return false;
            }
            self.p.cursor = v_11;
        }
        'golab14: loop {
            let mut v_12: i32 = self.p.cursor;
            'lab15: {
                if !(self.p.in_grouping(&G_VOWEL, 1488, 1522)) {
                    break 'lab15;
                }
                self.p.cursor = v_12;
                break 'golab14;
            }
            self.p.cursor = v_12;
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'lp1: loop {
            'lab16: {
                if !(self.p.in_grouping(&G_VOWEL, 1488, 1522)) {
                    break 'lab16;
                }
                continue 'lp1;
            }
            break 'lp1;
        }
        self.I_p1 = self.p.cursor;
        'lab17: {
            if self.I_p1 >= self.I_x {
                break 'lab17;
            }
            self.I_p1 = self.I_x;
        }
        return true;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R1plus3(&mut self) -> bool {
        return self.I_p1 <= (self.p.cursor + 3);
    }

    fn r_standard_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_4);
            if among_var == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            'sw1: {
                match among_var {
                    1 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        self.p.slice_del();
                        break 'sw1;
                    }
                    2 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        self.p.slice_from(&[0x05D9, 0x05E2]);
                        break 'sw1;
                    }
                    3 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        self.p.slice_del();
                        self.p.ket = self.p.cursor;
                        among_var = find_among_b(self, &A_3);
                        if among_var == 0 {
                            break 'lab0;
                        }
                        self.p.bra = self.p.cursor;
                        'sw2: {
                            match among_var {
                                1 => {
                                    self.p.slice_from(&[0x05D2, 0x05F2]);
                                    break 'sw2;
                                }
                                2 => {
                                    self.p.slice_from(&[0x05E0, 0x05E2, 0x05DE]);
                                    break 'sw2;
                                }
                                3 => {
                                    self.p.slice_from(&[0x05DE, 0x05F2, 0x05D3]);
                                    break 'sw2;
                                }
                                4 => {
                                    self.p.slice_from(&[0x05D1, 0x05F2, 0x05D8]);
                                    break 'sw2;
                                }
                                5 => {
                                    self.p.slice_from(&[0x05D1, 0x05F2, 0x05E1]);
                                    break 'sw2;
                                }
                                6 => {
                                    self.p.slice_from(&[0x05F0, 0x05F2, 0x05D6]);
                                    break 'sw2;
                                }
                                7 => {
                                    self.p.slice_from(&[0x05D8, 0x05E8, 0x05F2, 0x05D1]);
                                    break 'sw2;
                                }
                                8 => {
                                    self.p.slice_from(&[0x05DC, 0x05F2, 0x05D8]);
                                    break 'sw2;
                                }
                                9 => {
                                    self.p.slice_from(&[0x05E7, 0x05DC, 0x05F2, 0x05D1]);
                                    break 'sw2;
                                }
                                10 => {
                                    self.p.slice_from(&[0x05E8, 0x05F2, 0x05D1]);
                                    break 'sw2;
                                }
                                11 => {
                                    self.p.slice_from(&[0x05E8, 0x05F2, 0x05E1]);
                                    break 'sw2;
                                }
                                12 => {
                                    self.p.slice_from(&[0x05E9, 0x05F0, 0x05F2, 0x05D2]);
                                    break 'sw2;
                                }
                                13 => {
                                    self.p.slice_from(&[0x05E9, 0x05DE, 0x05F2, 0x05E1]);
                                    break 'sw2;
                                }
                                14 => {
                                    self.p.slice_from(&[0x05E9, 0x05E0, 0x05F2, 0x05D3]);
                                    break 'sw2;
                                }
                                15 => {
                                    self.p.slice_from(&[0x05E9, 0x05E8, 0x05F2, 0x05D1]);
                                    break 'sw2;
                                }
                                16 => {
                                    self.p.slice_from(&[0x05D1, 0x05D9, 0x05E0, 0x05D3]);
                                    break 'sw2;
                                }
                                17 => {
                                    self.p.slice_from(&[0x05F0, 0x05D9, 0x05D8, 0x05E9]);
                                    break 'sw2;
                                }
                                18 => {
                                    self.p.slice_from(&[0x05D6, 0x05D9, 0x05E0, 0x05D2]);
                                    break 'sw2;
                                }
                                19 => {
                                    self.p.slice_from(&[0x05D8, 0x05E8, 0x05D9, 0x05E0, 0x05E7]);
                                    break 'sw2;
                                }
                                20 => {
                                    self.p.slice_from(&[0x05E6, 0x05F0, 0x05D9, 0x05E0, 0x05D2]);
                                    break 'sw2;
                                }
                                21 => {
                                    self.p.slice_from(&[0x05E9, 0x05DC, 0x05D9, 0x05E0, 0x05D2]);
                                    break 'sw2;
                                }
                                22 => {
                                    self.p.slice_from(&[0x05D1, 0x05F2, 0x05D2]);
                                    break 'sw2;
                                }
                                23 => {
                                    self.p.slice_from(&[0x05D4, 0x05F2, 0x05D1]);
                                    break 'sw2;
                                }
                                24 => {
                                    self.p.slice_from(&[0x05E4, 0x05D0, 0x05E8, 0x05DC, 0x05D9, 0x05E8]);
                                    break 'sw2;
                                }
                                25 => {
                                    self.p.slice_from(&[0x05E9, 0x05D8, 0x05F2]);
                                    break 'sw2;
                                }
                                26 => {
                                    self.p.slice_from(&[0x05E9, 0x05F0, 0x05E2, 0x05E8]);
                                    break 'sw2;
                                }
                                _ => {}
                            }
                        }
                        break 'sw1;
                    }
                    4 => {
                        'lab1: {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if !self.r_R1() {
                                    break 'lab2;
                                }
                                self.p.slice_del();
                                break 'lab1;
                            }
                            self.p.cursor = self.p.limit - v_2;
                            self.p.slice_from(&[0x05D8]);
                        }
                        self.p.ket = self.p.cursor;
                        if !(self.p.eq_s_b(&[0x05D1, 0x05E8, 0x05D0, 0x05DB])) {
                            break 'lab0;
                        }
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab3: {
                            if !(self.p.eq_s_b(&[0x05D2, 0x05E2])) {
                                self.p.cursor = self.p.limit - v_3;
                                break 'lab3;
                            }
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_from(&[0x05D1, 0x05E8, 0x05E2, 0x05E0, 0x05D2]);
                        break 'sw1;
                    }
                    5 => {
                        self.p.slice_from(&[0x05D2, 0x05F2]);
                        break 'sw1;
                    }
                    6 => {
                        self.p.slice_from(&[0x05E0, 0x05E2, 0x05DE]);
                        break 'sw1;
                    }
                    7 => {
                        self.p.slice_from(&[0x05E9, 0x05E8, 0x05F2, 0x05D1]);
                        break 'sw1;
                    }
                    8 => {
                        self.p.slice_from(&[0x05DE, 0x05F2, 0x05D3]);
                        break 'sw1;
                    }
                    9 => {
                        self.p.slice_from(&[0x05D1, 0x05F2, 0x05D8]);
                        break 'sw1;
                    }
                    10 => {
                        self.p.slice_from(&[0x05D1, 0x05F2, 0x05E1]);
                        break 'sw1;
                    }
                    11 => {
                        self.p.slice_from(&[0x05F0, 0x05F2, 0x05D6]);
                        break 'sw1;
                    }
                    12 => {
                        self.p.slice_from(&[0x05D8, 0x05E8, 0x05F2, 0x05D1]);
                        break 'sw1;
                    }
                    13 => {
                        self.p.slice_from(&[0x05DC, 0x05F2, 0x05D8]);
                        break 'sw1;
                    }
                    14 => {
                        self.p.slice_from(&[0x05E7, 0x05DC, 0x05F2, 0x05D1]);
                        break 'sw1;
                    }
                    15 => {
                        self.p.slice_from(&[0x05E8, 0x05F2, 0x05D1]);
                        break 'sw1;
                    }
                    16 => {
                        self.p.slice_from(&[0x05E8, 0x05F2, 0x05E1]);
                        break 'sw1;
                    }
                    17 => {
                        self.p.slice_from(&[0x05E9, 0x05F0, 0x05F2, 0x05D2]);
                        break 'sw1;
                    }
                    18 => {
                        self.p.slice_from(&[0x05E9, 0x05DE, 0x05F2, 0x05E1]);
                        break 'sw1;
                    }
                    19 => {
                        self.p.slice_from(&[0x05E9, 0x05E0, 0x05F2, 0x05D3]);
                        break 'sw1;
                    }
                    20 => {
                        self.p.slice_from(&[0x05D1, 0x05D9, 0x05E0, 0x05D3]);
                        break 'sw1;
                    }
                    21 => {
                        self.p.slice_from(&[0x05F0, 0x05D9, 0x05D8, 0x05E9]);
                        break 'sw1;
                    }
                    22 => {
                        self.p.slice_from(&[0x05D6, 0x05D9, 0x05E0, 0x05D2]);
                        break 'sw1;
                    }
                    23 => {
                        self.p.slice_from(&[0x05D8, 0x05E8, 0x05D9, 0x05E0, 0x05E7]);
                        break 'sw1;
                    }
                    24 => {
                        self.p.slice_from(&[0x05E6, 0x05F0, 0x05D9, 0x05E0, 0x05D2]);
                        break 'sw1;
                    }
                    25 => {
                        self.p.slice_from(&[0x05E9, 0x05DC, 0x05D9, 0x05E0, 0x05D2]);
                        break 'sw1;
                    }
                    26 => {
                        self.p.slice_from(&[0x05D1, 0x05F2, 0x05D2]);
                        break 'sw1;
                    }
                    27 => {
                        self.p.slice_from(&[0x05D4, 0x05F2, 0x05D1]);
                        break 'sw1;
                    }
                    28 => {
                        self.p.slice_from(&[0x05E4, 0x05D0, 0x05E8, 0x05DC, 0x05D9, 0x05E8]);
                        break 'sw1;
                    }
                    29 => {
                        self.p.slice_from(&[0x05E9, 0x05D8, 0x05F2]);
                        break 'sw1;
                    }
                    30 => {
                        self.p.slice_from(&[0x05E9, 0x05F0, 0x05E2, 0x05E8]);
                        break 'sw1;
                    }
                    31 => {
                        self.p.slice_from(&[0x05D1, 0x05E8, 0x05E2, 0x05E0, 0x05D2]);
                        break 'sw1;
                    }
                    32 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        self.p.slice_from(&[0x05D4]);
                        break 'sw1;
                    }
                    33 => {
                        'lab4: {
                            let mut v_4: i32 = self.p.limit - self.p.cursor;
                            'lab5: {
                                'lab6: {
                                    let mut v_5: i32 = self.p.limit - self.p.cursor;
                                    'lab7: {
                                        if !(self.p.eq_s_b(&[0x05D2])) {
                                            break 'lab7;
                                        }
                                        break 'lab6;
                                    }
                                    self.p.cursor = self.p.limit - v_5;
                                    if !(self.p.eq_s_b(&[0x05E9])) {
                                        break 'lab5;
                                    }
                                }
                                let mut v_6: i32 = self.p.limit - self.p.cursor;
                                'lab8: {
                                    if !self.r_R1plus3() {
                                        self.p.cursor = self.p.limit - v_6;
                                        break 'lab8;
                                    }
                                    self.p.slice_from(&[0x05D9, 0x05E1]);
                                }
                                break 'lab4;
                            }
                            self.p.cursor = self.p.limit - v_4;
                            if !self.r_R1() {
                                break 'lab0;
                            }
                            self.p.slice_del();
                        }
                        break 'sw1;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_1;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        'lab9: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_5);
            if among_var == 0 {
                break 'lab9;
            }
            self.p.bra = self.p.cursor;
            'sw3: {
                match among_var {
                    1 => {
                        if !self.r_R1() {
                            break 'lab9;
                        }
                        self.p.slice_del();
                        break 'sw3;
                    }
                    2 => {
                        if !self.r_R1() {
                            break 'lab9;
                        }
                        if !(self.p.in_grouping_b(&G_CONSONANT, 1489, 1520)) {
                            break 'lab9;
                        }
                        self.p.slice_del();
                        break 'sw3;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_7;
        let mut v_8: i32 = self.p.limit - self.p.cursor;
        'lab10: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_6);
            if among_var == 0 {
                break 'lab10;
            }
            self.p.bra = self.p.cursor;
            'sw4: {
                match among_var {
                    1 => {
                        if !self.r_R1() {
                            break 'lab10;
                        }
                        self.p.slice_del();
                        break 'sw4;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_8;
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        'lab11: {
            'lp5: loop {
                let mut v_10: i32 = self.p.limit - self.p.cursor;
                'lab12: {
                    'golab13: loop {
                        let mut v_11: i32 = self.p.limit - self.p.cursor;
                        'lab14: {
                            self.p.ket = self.p.cursor;
                            'lab15: {
                                let mut v_12: i32 = self.p.limit - self.p.cursor;
                                'lab16: {
                                    if !(self.p.eq_s_b(&[0x0047, 0x0045])) {
                                        break 'lab16;
                                    }
                                    break 'lab15;
                                }
                                self.p.cursor = self.p.limit - v_12;
                                if !(self.p.eq_s_b(&[0x0054, 0x0053, 0x0055])) {
                                    break 'lab14;
                                }
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            self.p.cursor = self.p.limit - v_11;
                            break 'golab13;
                        }
                        self.p.cursor = self.p.limit - v_11;
                        if self.p.cursor <= self.p.limit_backward {
                            break 'lab12;
                        }
                        self.p.cursor -= 1;
                    }
                    continue 'lp5;
                }
                self.p.cursor = self.p.limit - v_10;
                break 'lp5;
            }
        }
        self.p.cursor = self.p.limit - v_9;
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.r_prelude();
        let mut v_2: i32 = self.p.cursor;
        self.r_mark_regions();
        self.p.cursor = v_2;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.r_standard_suffix();
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
