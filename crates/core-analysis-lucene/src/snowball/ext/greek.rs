// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/GreekStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct GreekStemmer {
    p: Program,
    B_test1: bool,
}

impl Stemmer for GreekStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = GreekStemmer { p: Program::new(word), B_test1: false };
    s.stem();
    s.p.current
}

static A_0: [Among<GreekStemmer>; 46] = [
    Among { s: &[], substring_i: -1, result: 25, method: None },
    Among { s: &[0x0386], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0388], substring_i: 0, result: 5, method: None },
    Among { s: &[0x0389], substring_i: 0, result: 7, method: None },
    Among { s: &[0x038A], substring_i: 0, result: 9, method: None },
    Among { s: &[0x038C], substring_i: 0, result: 15, method: None },
    Among { s: &[0x038E], substring_i: 0, result: 20, method: None },
    Among { s: &[0x038F], substring_i: 0, result: 24, method: None },
    Among { s: &[0x0390], substring_i: 0, result: 7, method: None },
    Among { s: &[0x0391], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0392], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0393], substring_i: 0, result: 3, method: None },
    Among { s: &[0x0394], substring_i: 0, result: 4, method: None },
    Among { s: &[0x0395], substring_i: 0, result: 5, method: None },
    Among { s: &[0x0396], substring_i: 0, result: 6, method: None },
    Among { s: &[0x0397], substring_i: 0, result: 7, method: None },
    Among { s: &[0x0398], substring_i: 0, result: 8, method: None },
    Among { s: &[0x0399], substring_i: 0, result: 9, method: None },
    Among { s: &[0x039A], substring_i: 0, result: 10, method: None },
    Among { s: &[0x039B], substring_i: 0, result: 11, method: None },
    Among { s: &[0x039C], substring_i: 0, result: 12, method: None },
    Among { s: &[0x039D], substring_i: 0, result: 13, method: None },
    Among { s: &[0x039E], substring_i: 0, result: 14, method: None },
    Among { s: &[0x039F], substring_i: 0, result: 15, method: None },
    Among { s: &[0x03A0], substring_i: 0, result: 16, method: None },
    Among { s: &[0x03A1], substring_i: 0, result: 17, method: None },
    Among { s: &[0x03A3], substring_i: 0, result: 18, method: None },
    Among { s: &[0x03A4], substring_i: 0, result: 19, method: None },
    Among { s: &[0x03A5], substring_i: 0, result: 20, method: None },
    Among { s: &[0x03A6], substring_i: 0, result: 21, method: None },
    Among { s: &[0x03A7], substring_i: 0, result: 22, method: None },
    Among { s: &[0x03A8], substring_i: 0, result: 23, method: None },
    Among { s: &[0x03A9], substring_i: 0, result: 24, method: None },
    Among { s: &[0x03AA], substring_i: 0, result: 9, method: None },
    Among { s: &[0x03AB], substring_i: 0, result: 20, method: None },
    Among { s: &[0x03AC], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03AD], substring_i: 0, result: 5, method: None },
    Among { s: &[0x03AE], substring_i: 0, result: 7, method: None },
    Among { s: &[0x03AF], substring_i: 0, result: 9, method: None },
    Among { s: &[0x03B0], substring_i: 0, result: 20, method: None },
    Among { s: &[0x03C2], substring_i: 0, result: 18, method: None },
    Among { s: &[0x03CA], substring_i: 0, result: 7, method: None },
    Among { s: &[0x03CB], substring_i: 0, result: 20, method: None },
    Among { s: &[0x03CC], substring_i: 0, result: 15, method: None },
    Among { s: &[0x03CD], substring_i: 0, result: 20, method: None },
    Among { s: &[0x03CE], substring_i: 0, result: 24, method: None },
];

static A_1: [Among<GreekStemmer>; 40] = [
    Among { s: &[0x03C3, 0x03BA, 0x03B1, 0x03B3, 0x03B9, 0x03B1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C6, 0x03B1, 0x03B3, 0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF, 0x03B3, 0x03B9, 0x03B1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x03C3, 0x03BF, 0x03B3, 0x03B9, 0x03B1], substring_i: -1, result: 4, method: None },
    Among { s: &[0x03C4, 0x03B1, 0x03C4, 0x03BF, 0x03B3, 0x03B9, 0x03B1], substring_i: -1, result: 5, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03B5, 0x03B1, 0x03C4, 0x03B1], substring_i: -1, result: 6, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03B1], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03C4, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03B1], substring_i: -1, result: 8, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03B3, 0x03BF, 0x03BD, 0x03BF, 0x03C4, 0x03B1], substring_i: -1, result: 11, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8, 0x03B5, 0x03C3, 0x03C4, 0x03C9, 0x03C4, 0x03B1], substring_i: -1, result: 10, method: None },
    Among { s: &[0x03C6, 0x03C9, 0x03C4, 0x03B1], substring_i: -1, result: 9, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03B7], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03B1, 0x03B3, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C6, 0x03B1, 0x03B3, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF, 0x03B3, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 3, method: None },
    Among { s: &[0x03C3, 0x03BF, 0x03B3, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x03C4, 0x03B1, 0x03C4, 0x03BF, 0x03B3, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03B5, 0x03B1, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 6, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03C4, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 8, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03B3, 0x03BF, 0x03BD, 0x03BF, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 11, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8, 0x03B5, 0x03C3, 0x03C4, 0x03C9, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 10, method: None },
    Among { s: &[0x03C6, 0x03C9, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 9, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03B5, 0x03B1, 0x03C3], substring_i: -1, result: 6, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B1, 0x03C3], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03C4, 0x03B5, 0x03C1, 0x03B1, 0x03C3], substring_i: -1, result: 8, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03B3, 0x03BF, 0x03BD, 0x03BF, 0x03C3], substring_i: -1, result: 11, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03B5, 0x03B1, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 6, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03C4, 0x03B5, 0x03C1, 0x03B1, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 8, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03B3, 0x03BF, 0x03BD, 0x03BF, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 11, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8, 0x03B5, 0x03C3, 0x03C4, 0x03C9, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 10, method: None },
    Among { s: &[0x03C6, 0x03C9, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 9, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8, 0x03B5, 0x03C3, 0x03C4, 0x03C9, 0x03C3], substring_i: -1, result: 10, method: None },
    Among { s: &[0x03C6, 0x03C9, 0x03C3], substring_i: -1, result: 9, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03B1, 0x03B3, 0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C6, 0x03B1, 0x03B3, 0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF, 0x03B3, 0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 3, method: None },
    Among { s: &[0x03C3, 0x03BF, 0x03B3, 0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 4, method: None },
    Among { s: &[0x03C4, 0x03B1, 0x03C4, 0x03BF, 0x03B3, 0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 5, method: None },
];

static A_2: [Among<GreekStemmer>; 31] = [
    Among { s: &[0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BE, 0x03B1, 0x03BD, 0x03B1, 0x03C0, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B9, 0x03C0, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B1, 0x03BC, 0x03C0, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BC, 0x03C0, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B2], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03B8, 0x03C5, 0x03C1, 0x03B9], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03C1, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03C1, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03C1, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: 14, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B9, 0x03BC, 0x03C0], substring_i: 16, result: 2, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03C0, 0x03B1, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03B3, 0x03BA, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03B2, 0x03BF, 0x03BB, 0x03B2, 0x03BF, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03B3, 0x03BB, 0x03C5, 0x03BA, 0x03BF, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03C0, 0x03B9, 0x03C0, 0x03B5, 0x03C1, 0x03BF, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03C0, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03C1], substring_i: 25, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03B3, 0x03BB, 0x03C5, 0x03BA, 0x03C5, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BB, 0x03C5, 0x03C1], substring_i: 18, result: 2, method: None },
    Among { s: &[0x03BB, 0x03BF, 0x03C5], substring_i: -1, result: 2, method: None },
];

static A_3: [Among<GreekStemmer>; 14] = [
    Among { s: &[0x03B9, 0x03B6, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03BF, 0x03C5, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03BF, 0x03C5, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B1, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B5, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B5, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03BF, 0x03C5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03B5, 0x03B9, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B6, 0x03C9], substring_i: -1, result: 1, method: None },
];

static A_4: [Among<GreekStemmer>; 8] = [
    Among { s: &[0x03B2, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B6, 0x03C9], substring_i: -1, result: 1, method: None },
];

static A_5: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03B8, 0x03B7, 0x03BA, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_6: [Among<GreekStemmer>; 32] = [
    Among { s: &[0x03BE, 0x03B1, 0x03BD, 0x03B1, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B9, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B1, 0x03BC, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BC, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03C1, 0x03C4, 0x03BF, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BE, 0x03B1, 0x03C1, 0x03C7, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B5], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B3, 0x03BA, 0x03B5], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03BB, 0x03B5], substring_i: 9, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03B5, 0x03BA, 0x03BB, 0x03B5], substring_i: 10, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03BA, 0x03BB, 0x03B5], substring_i: 9, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03C9, 0x03BA, 0x03BB, 0x03B5], substring_i: 9, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B5], substring_i: 15, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03C4, 0x03B5, 0x03C0, 0x03B5], substring_i: 16, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03C5, 0x03BA, 0x03B1, 0x03BC], substring_i: 20, result: 2, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03BC], substring_i: 20, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: 25, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BB, 0x03B1, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B4, 0x03B7, 0x03BC, 0x03BF, 0x03BA, 0x03C1, 0x03B1, 0x03C4], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C6], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B3, 0x03B9, 0x03B3, 0x03B1, 0x03BD, 0x03C4, 0x03BF, 0x03B1, 0x03C6], substring_i: 30, result: 2, method: None },
];

static A_7: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03B9, 0x03C3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B1, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_8: [Among<GreekStemmer>; 19] = [
    Among { s: &[0x03BE, 0x03B1, 0x03BD, 0x03B1, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B9, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B1, 0x03BC, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BC, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03C1, 0x03C4, 0x03BF, 0x03C0, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BE, 0x03B1, 0x03C1, 0x03C7, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03BB, 0x03B5], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03B5, 0x03BA, 0x03BB, 0x03B5], substring_i: 8, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03BA, 0x03BB, 0x03B5], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03C9, 0x03BA, 0x03BB, 0x03B5], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B5], substring_i: 13, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03C4, 0x03B5, 0x03C0, 0x03B5], substring_i: 14, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: 17, result: 1, method: None },
];

static A_9: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03B9, 0x03C3, 0x03BF, 0x03C5, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BF, 0x03C5, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B5, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B5, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BF, 0x03C5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03B5, 0x03B9, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C9], substring_i: -1, result: 1, method: None },
];

static A_10: [Among<GreekStemmer>; 40] = [
    Among { s: &[0x03B1, 0x03C4, 0x03B1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C6, 0x03B1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B7, 0x03C6, 0x03B1], substring_i: 1, result: 2, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03B3], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BB, 0x03C5, 0x03B3], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B7, 0x03B4], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03C9, 0x03BA, 0x03BB, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03B5], substring_i: 10, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B5, 0x03C7, 0x03B8], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C3, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C6, 0x03B9, 0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03C5, 0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03BC], substring_i: 19, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C7, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B1, 0x03B8, 0x03C1, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C0], substring_i: 23, result: 2, method: None },
    Among { s: &[0x03B5, 0x03BC, 0x03C0], substring_i: 23, result: 2, method: None },
    Among { s: &[0x03B5, 0x03C5, 0x03C0], substring_i: 23, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BF, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B3, 0x03C5, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C7, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C7, 0x03C9, 0x03C1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03C4], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BA, 0x03C4], substring_i: 32, result: 2, method: None },
    Among { s: &[0x03C7, 0x03C4], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C7, 0x03C4], substring_i: 34, result: 2, method: None },
    Among { s: &[0x03C4, 0x03B1, 0x03C7], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C3, 0x03C7], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03C7], substring_i: 37, result: 2, method: None },
    Among { s: &[0x03C5, 0x03C8], substring_i: -1, result: 2, method: None },
];

static A_11: [Among<GreekStemmer>; 11] = [
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03B7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03BF, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03B7, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03BF, 0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03C4, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_12: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03B5, 0x03B3, 0x03BA, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03BA, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03C4, 0x03B9, 0x03B4, 0x03B1, 0x03BD, 0x03B5], substring_i: 2, result: 2, method: None },
    Among { s: &[0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03C4, 0x03B1, 0x03C3, 0x03B5], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B9, 0x03BA, 0x03C1, 0x03BF, 0x03C3, 0x03B5], substring_i: 4, result: 1, method: None },
];

static A_13: [Among<GreekStemmer>; 10] = [
    Among { s: &[0x03B1, 0x03C4, 0x03BF, 0x03BC, 0x03B9, 0x03BA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B5, 0x03B8, 0x03BD, 0x03B9, 0x03BA], substring_i: -1, result: 4, method: None },
    Among { s: &[0x03C4, 0x03BF, 0x03C0, 0x03B9, 0x03BA], substring_i: -1, result: 7, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03BB, 0x03B5, 0x03BA, 0x03C4, 0x03B9, 0x03BA], substring_i: -1, result: 5, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03B5, 0x03C0, 0x03C4, 0x03B9, 0x03BA], substring_i: -1, result: 6, method: None },
    Among { s: &[0x03B3, 0x03BD, 0x03C9, 0x03C3, 0x03C4, 0x03B9, 0x03BA], substring_i: -1, result: 3, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03BD, 0x03C9, 0x03C3, 0x03C4, 0x03B9, 0x03BA], substring_i: 5, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB, 0x03B5, 0x03BE, 0x03B1, 0x03BD, 0x03B4, 0x03C1, 0x03B9, 0x03BD], substring_i: -1, result: 8, method: None },
    Among { s: &[0x03B8, 0x03B5, 0x03B1, 0x03C4, 0x03C1, 0x03B9, 0x03BD], substring_i: -1, result: 10, method: None },
    Among { s: &[0x03B2, 0x03C5, 0x03B6, 0x03B1, 0x03BD, 0x03C4, 0x03B9, 0x03BD], substring_i: -1, result: 9, method: None },
];

static A_14: [Among<GreekStemmer>; 6] = [
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03BF, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03BF, 0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BC, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_15: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
];

static A_16: [Among<GreekStemmer>; 4] = [
    Among { s: &[0x03BF, 0x03C5, 0x03B4, 0x03B1, 0x03BA, 0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03B4, 0x03B1, 0x03BA, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B9], substring_i: -1, result: 1, method: None },
];

static A_17: [Among<GreekStemmer>; 46] = [
    Among { s: &[0x03B2], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03BC, 0x03B2], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BB, 0x03BF, 0x03B2], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03B5, 0x03C7, 0x03BF, 0x03C3, 0x03BB, 0x03BF, 0x03B2], substring_i: 2, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C1, 0x03B4], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03B6], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C4, 0x03B6], substring_i: 5, result: 1, method: None },
    Among { s: &[0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C0, 0x03B1, 0x03BA], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BF, 0x03BA], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C4, 0x03C1, 0x03B9, 0x03C0, 0x03BF, 0x03BB], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C0, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B9, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BB, 0x03B9, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03B1, 0x03C1, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B9, 0x03B1, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C3, 0x03C0, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B3, 0x03BF, 0x03C5, 0x03BC, 0x03B5, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BA, 0x03C1, 0x03C5, 0x03BD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 2, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C4, 0x03C1, 0x03B1, 0x03C0], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1], substring_i: 28, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B1, 0x03B2, 0x03C1], substring_i: 29, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B2, 0x03C1], substring_i: 29, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03C1], substring_i: 28, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C4, 0x03B5, 0x03C1], substring_i: 28, result: 2, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B8, 0x03C1], substring_i: 28, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03C1], substring_i: 28, result: 1, method: None },
    Among { s: &[0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B1, 0x03B3, 0x03BA, 0x03B1, 0x03C3], substring_i: 36, result: 1, method: None },
    Among { s: &[0x03C4, 0x03BF, 0x03C3], substring_i: 36, result: 2, method: None },
    Among { s: &[0x03BC, 0x03BF, 0x03C5, 0x03C3, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1, 0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C6], substring_i: 41, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB, 0x03B9, 0x03C3, 0x03C6], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03BD, 0x03C5, 0x03C6], substring_i: 41, result: 2, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
];

static A_18: [Among<GreekStemmer>; 8] = [
    Among { s: &[0x03B1, 0x03BA, 0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B9, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C4, 0x03C3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BA, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B9], substring_i: 3, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C4, 0x03C3, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C4, 0x03C3, 0x03B1, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C4, 0x03C3, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_19: [Among<GreekStemmer>; 4] = [
    Among { s: &[0x03C8, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B9, 0x03C6, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C1], substring_i: -1, result: 1, method: None },
];

static A_20: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03B9, 0x03C7, 0x03BD], substring_i: -1, result: 1, method: None },
];

static A_21: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B9, 0x03B4, 0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B4, 0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B4, 0x03B9, 0x03BF], substring_i: -1, result: 1, method: None },
];

static A_22: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03B9, 0x03B2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C1, 0x03B1, 0x03B3, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03C5, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03B2, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B7, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 1, method: None },
];

static A_23: [Among<GreekStemmer>; 4] = [
    Among { s: &[0x03B9, 0x03C3, 0x03BA, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BA, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BA, 0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C3, 0x03BA, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_24: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03B1, 0x03B4, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B4, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_25: [Among<GreekStemmer>; 10] = [
    Among { s: &[0x03B3, 0x03B9, 0x03B1, 0x03B3, 0x03B9], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03B8, 0x03B5, 0x03B9], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BF, 0x03BA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BC], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BD], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03B1, 0x03BC, 0x03C0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03B8, 0x03B5, 0x03C1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C4, 0x03B5, 0x03C1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BA, 0x03C5, 0x03C1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x03BD, 0x03C4, 0x03B1, 0x03BD, 0x03C4], substring_i: -1, result: -1, method: None },
];

static A_26: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03B5, 0x03B4, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03B4, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_27: [Among<GreekStemmer>; 8] = [
    Among { s: &[0x03BC, 0x03B9, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B1, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B7, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BC, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03B1, 0x03C3, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0], substring_i: -1, result: 1, method: None },
];

static A_28: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03BF, 0x03C5, 0x03B4, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03B4, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_29: [Among<GreekStemmer>; 15] = [
    Among { s: &[0x03C4, 0x03C1, 0x03B1, 0x03B3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BB, 0x03B9, 0x03B1, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C4, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB, 0x03B5, 0x03BE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B9, 0x03C7], substring_i: -1, result: 1, method: None },
];

static A_30: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03B5, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C9, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_31: [Among<GreekStemmer>; 8] = [
    Among { s: &[0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B4], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
];

static A_32: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B9, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_33: [Among<GreekStemmer>; 4] = [
    Among { s: &[0x03B9, 0x03BA, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BA, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BA, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BA, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_34: [Among<GreekStemmer>; 36] = [
    Among { s: &[0x03B1, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B1, 0x03B4], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C4, 0x03B1, 0x03B4], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03C4, 0x03B9, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C5, 0x03BB, 0x03BF, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03BF, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03C9, 0x03C4, 0x03BF, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BE, 0x03C9, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B7, 0x03B8], substring_i: 9, result: 1, method: None },
    Among { s: &[0x03BE, 0x03B9, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03BC, 0x03BF, 0x03C7, 0x03B1, 0x03BB], substring_i: 12, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03BF, 0x03BC, 0x03B7, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03BF, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03B1, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1, 0x03C9, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BB, 0x03BB, 0x03B9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03C3, 0x03C4, 0x03B5, 0x03BB, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03B9, 0x03BB, 0x03BF, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BB, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB, 0x03B9, 0x03B1, 0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B9, 0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03B1, 0x03B3, 0x03B9, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B9, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B9, 0x03BA, 0x03B1, 0x03BD, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B5, 0x03C1, 0x03C4], substring_i: -1, result: 1, method: None },
];

static A_35: [Among<GreekStemmer>; 5] = [
    Among { s: &[0x03B1, 0x03B3, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BC, 0x03B5], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
];

static A_36: [Among<GreekStemmer>; 12] = [
    Among { s: &[0x03B2, 0x03BF, 0x03C5, 0x03B2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BE, 0x03B5, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B1, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B9, 0x03BA, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03C3, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B9, 0x03C7], substring_i: 10, result: 1, method: None },
];

static A_37: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03C4, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_38: [Among<GreekStemmer>; 11] = [
    Among { s: &[0x03B1, 0x03B3, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BD, 0x03B5], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: 5, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C4, 0x03B1, 0x03BD, 0x03B5], substring_i: 9, result: 1, method: None },
];

static A_39: [Among<GreekStemmer>; 95] = [
    Among { s: &[0x03C4, 0x03B1, 0x03B2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03C4, 0x03B1, 0x03B2], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C8, 0x03B7, 0x03BB, 0x03BF, 0x03C4, 0x03B1, 0x03B2], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B9, 0x03B2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BB, 0x03B9, 0x03B2], substring_i: 3, result: 1, method: None },
    Among { s: &[0x03BE, 0x03B7, 0x03C1, 0x03BF, 0x03BA, 0x03BB, 0x03B9, 0x03B2], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03B3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C1, 0x03B1, 0x03B3], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03B1, 0x03B3], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B8, 0x03B9, 0x03B3, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03B9, 0x03B3, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C4, 0x03C3, 0x03B9, 0x03B3, 0x03B3], substring_i: 11, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C4, 0x03B5, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03B7, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B9, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03BF, 0x03C1, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD, 0x03BF, 0x03C1, 0x03B3], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BB, 0x03C0, 0x03BF, 0x03C5, 0x03B6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C9, 0x03B1, 0x03BC, 0x03B5, 0x03B8], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B9, 0x03B8], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03B9, 0x03B8], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B5, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03BB, 0x03B5, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B9, 0x03BA], substring_i: 25, result: 1, method: None },
    Among { s: &[0x03B2, 0x03BF, 0x03C5, 0x03BB, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03C3, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1, 0x03B1, 0x03C7, 0x03C5, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C4, 0x03B1, 0x03B3, 0x03B1, 0x03BB], substring_i: 30, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF, 0x03B3, 0x03B1, 0x03BB], substring_i: 30, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03B8, 0x03C5, 0x03B3, 0x03B1, 0x03BB], substring_i: 30, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C3, 0x03C4, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03C1, 0x03C4, 0x03BF, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03C0, 0x03BB], substring_i: 37, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B1, 0x03BF, 0x03C0, 0x03BB], substring_i: 37, result: 1, method: None },
    Among { s: &[0x03C8, 0x03C5, 0x03C7, 0x03BF, 0x03C0, 0x03BB], substring_i: 37, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03B9, 0x03B3, 0x03BF, 0x03B4, 0x03B1, 0x03BC], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03BC, 0x03BF, 0x03C5, 0x03C3, 0x03BF, 0x03C5, 0x03BB, 0x03BC], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03B4, 0x03C1, 0x03B1, 0x03B4, 0x03BF, 0x03C5, 0x03BC], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1, 0x03B1, 0x03C7, 0x03BC], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B5, 0x03C1, 0x03B9, 0x03BA, 0x03B1, 0x03BD], substring_i: 47, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B4, 0x03B1, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03BC, 0x03B7, 0x03BB, 0x03BF, 0x03B4, 0x03B1, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BB, 0x03C5, 0x03B4, 0x03B1, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03BF, 0x03BA, 0x03BF, 0x03C0], substring_i: 53, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03BF, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C0], substring_i: 49, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B3, 0x03B5, 0x03C1], substring_i: 57, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B5, 0x03C4, 0x03B5, 0x03C1], substring_i: 57, result: 1, method: None },
    Among { s: &[0x03BB, 0x03BF, 0x03C5, 0x03B8, 0x03B7, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03C1, 0x03BC, 0x03BF, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B9, 0x03C4, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03C3], substring_i: 64, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BB, 0x03B9, 0x03C3], substring_i: 64, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B1, 0x03C4, 0x03C3], substring_i: 64, result: 1, method: None },
    Among { s: &[0x03B8, 0x03C5, 0x03C3], substring_i: 64, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C3, 0x03B1, 0x03C1, 0x03BB, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03B5, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03C5, 0x03C1, 0x03B9, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BF, 0x03C5, 0x03BB, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03B9, 0x03BD, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B6, 0x03C9, 0x03BD, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C3, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03B1, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C4, 0x03B5, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C9, 0x03C4, 0x03BF, 0x03C3, 0x03C4, 0x03B5, 0x03C6], substring_i: 80, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03C1, 0x03B7, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03B5, 0x03C1, 0x03B7, 0x03C6], substring_i: 82, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03B9, 0x03BB, 0x03B1, 0x03C1, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B5, 0x03BD, 0x03C4, 0x03B1, 0x03C1, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C1, 0x03C6], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B7, 0x03C7], substring_i: 87, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B9, 0x03BF, 0x03BC, 0x03B7, 0x03C7], substring_i: 87, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03B3, 0x03BB, 0x03BF, 0x03B2, 0x03B9, 0x03BF, 0x03BC, 0x03B7, 0x03C7], substring_i: 89, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03C0, 0x03BD, 0x03BF, 0x03B2, 0x03B9, 0x03BF, 0x03BC, 0x03B7, 0x03C7], substring_i: 89, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B9, 0x03BA, 0x03C1, 0x03BF, 0x03B2, 0x03B9, 0x03BF, 0x03BC, 0x03B7, 0x03C7], substring_i: 89, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BB, 0x03C5, 0x03BC, 0x03B7, 0x03C7], substring_i: 87, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B9, 0x03C7], substring_i: 87, result: 1, method: None },
];

static A_40: [Among<GreekStemmer>; 1] = [
    Among { s: &[0x03B7, 0x03C3, 0x03B5, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
];

static A_41: [Among<GreekStemmer>; 31] = [
    Among { s: &[0x03B5, 0x03BD, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03B1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1, 0x03B1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03B1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C4, 0x03B9, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1, 0x03BF, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03B5, 0x03C1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C5, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03C6, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03BF, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1, 0x03BF, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B9, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03BF, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03C9, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B5, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C7], substring_i: -1, result: 1, method: None },
];

static A_42: [Among<GreekStemmer>; 25] = [
    Among { s: &[0x03C0, 0x03B1, 0x03B3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B4], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B8], substring_i: 3, result: 1, method: None },
    Among { s: &[0x03C4, 0x03BF, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03B1, 0x03C1, 0x03BF, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B5, 0x03C1, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B2, 0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD, 0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B2, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03C0, 0x03BF, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B8, 0x03B1, 0x03C1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03C4, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B9, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03C1, 0x03C6], substring_i: -1, result: 1, method: None },
];

static A_43: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03BD, 0x03C4, 0x03B1, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_44: [Among<GreekStemmer>; 2] = [
    Among { s: &[0x03BF, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 0, result: 1, method: None },
];

static A_45: [Among<GreekStemmer>; 6] = [
    Among { s: &[0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BA, 0x03B1, 0x03C4, 0x03B1, 0x03C0], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BC, 0x03C0], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03C5, 0x03BC, 0x03C0], substring_i: 3, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B5, 0x03C4, 0x03B1, 0x03BC, 0x03C6], substring_i: -1, result: 1, method: None },
];

static A_46: [Among<GreekStemmer>; 9] = [
    Among { s: &[0x03B6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B1, 0x03BB], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03C4, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BE], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B9, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_47: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_48: [Among<GreekStemmer>; 6] = [
    Among { s: &[0x03C0, 0x03B9, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B1, 0x03C1, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03BF, 0x03C5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BA, 0x03C9, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C6], substring_i: -1, result: 1, method: None },
];

static A_49: [Among<GreekStemmer>; 5] = [
    Among { s: &[0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03B1, 0x03B8], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C1, 0x03B1, 0x03BA, 0x03B1, 0x03C4, 0x03B1, 0x03B8], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03B8], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03BF, 0x03C3, 0x03B8], substring_i: 0, result: 1, method: None },
];

static A_50: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B7, 0x03BA, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_51: [Among<GreekStemmer>; 12] = [
    Among { s: &[0x03C6, 0x03B1, 0x03B3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B7, 0x03B3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C1, 0x03C5, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BD, 0x03C4, 0x03B9, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03BB, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B2, 0x03BB, 0x03B5, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03B4, 0x03B1, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03C5, 0x03BC, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03C9, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B1, 0x03C7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03BD, 0x03C4, 0x03B1, 0x03C7], substring_i: -1, result: 1, method: None },
];

static A_52: [Among<GreekStemmer>; 25] = [
    Among { s: &[0x03C4, 0x03C3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B1, 0x03BC, 0x03C0, 0x03B9, 0x03B4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BB, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03C3, 0x03B1, 0x03B6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B5, 0x03C3, 0x03C0, 0x03BF, 0x03B6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B9, 0x03B8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03B1, 0x03C1, 0x03BC, 0x03B1, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B7, 0x03BA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC], substring_i: 13, result: 1, method: None },
    Among { s: &[0x03B2, 0x03C1, 0x03BF, 0x03BC], substring_i: 13, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03BF, 0x03C4, 0x03B5, 0x03B9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BA, 0x03BB, 0x03B9, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD, 0x03B4, 0x03B9, 0x03B1, 0x03C6, 0x03B5, 0x03C1], substring_i: 18, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03B1, 0x03C1, 0x03C1], substring_i: 18, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03B8, 0x03B1, 0x03C1, 0x03B5, 0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B5, 0x03C5, 0x03C4, 0x03B5, 0x03C1, 0x03B5, 0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03B5, 0x03C7], substring_i: -1, result: 1, method: None },
];

static A_53: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_54: [Among<GreekStemmer>; 12] = [
    Among { s: &[0x03C0, 0x03B5, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03BC, 0x03B7, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C1, 0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03BF, 0x03C1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C8, 0x03BF, 0x03C6], substring_i: 7, result: -1, method: None },
    Among { s: &[0x03C3, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB, 0x03BF, 0x03C7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B1, 0x03C5, 0x03BB, 0x03BF, 0x03C7], substring_i: 10, result: -1, method: None },
];

static A_55: [Among<GreekStemmer>; 44] = [
    Among { s: &[0x03B1, 0x03BC, 0x03B1, 0x03BB, 0x03BB, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B1, 0x03BB], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03BC], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BB, 0x03B1, 0x03BC], substring_i: 3, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B5, 0x03C1, 0x03B2, 0x03B5, 0x03BD], substring_i: 5, result: 1, method: None },
    Among { s: &[0x03C0], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B5, 0x03B9, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C1, 0x03C4, 0x03B9, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BC, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B5, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03BA, 0x03C1, 0x03BF, 0x03BA, 0x03B1, 0x03BB, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BB, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03BF, 0x03C3, 0x03C9, 0x03C0, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C3, 0x03B9, 0x03B4, 0x03B7, 0x03C1, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B4, 0x03C1, 0x03BF, 0x03C3, 0x03BF, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03C5, 0x03C0], substring_i: 7, result: 1, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03C0, 0x03B1, 0x03C1], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B1, 0x03C1], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C7, 0x03B1, 0x03C1], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03B5, 0x03C1], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03C4, 0x03C1], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C1], substring_i: 19, result: 1, method: None },
    Among { s: &[0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03B9, 0x03B1, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03B9, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C5, 0x03BD, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC, 0x03BF, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03BD, 0x03BF, 0x03BC, 0x03BF, 0x03C4], substring_i: 30, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BF, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C0, 0x03BF, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B2, 0x03B1, 0x03C3, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B9, 0x03BC, 0x03BF, 0x03C3, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03C0, 0x03C1, 0x03BF, 0x03C3, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD, 0x03C5, 0x03C3, 0x03C4], substring_i: 26, result: 1, method: None },
    Among { s: &[0x03BD, 0x03B1, 0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BE, 0x03B5, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B4, 0x03B7, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03BC, 0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03BF, 0x03BB, 0x03C5, 0x03C6], substring_i: -1, result: 1, method: None },
];

static A_56: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B1, 0x03B3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_57: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03B7, 0x03C3, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03BF, 0x03C5], substring_i: -1, result: 1, method: None },
];

static A_58: [Among<GreekStemmer>; 6] = [
    Among { s: &[0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B4, 0x03C9, 0x03B4, 0x03B5, 0x03BA, 0x03B1, 0x03BD], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C0, 0x03C4, 0x03B1, 0x03BD], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B5, 0x03B3, 0x03B1, 0x03BB, 0x03BF, 0x03BD], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C1, 0x03B7, 0x03BC, 0x03BF, 0x03BD], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03C7, 0x03B5, 0x03C1, 0x03C3, 0x03BF, 0x03BD], substring_i: 0, result: 1, method: None },
];

static A_59: [Among<GreekStemmer>; 1] = [
    Among { s: &[0x03B7, 0x03C3, 0x03C4, 0x03B5], substring_i: -1, result: 1, method: None },
];

static A_60: [Among<GreekStemmer>; 10] = [
    Among { s: &[0x03C3, 0x03B2], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03B2], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C0, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B5, 0x03B9, 0x03BC, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C7, 0x03C1], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03BA, 0x03BF, 0x03B9, 0x03BD, 0x03BF, 0x03C7, 0x03C1], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03B4, 0x03C5, 0x03C3, 0x03C7, 0x03C1], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C5, 0x03C7, 0x03C1], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03BB, 0x03B9, 0x03BC, 0x03C8], substring_i: -1, result: 1, method: None },
];

static A_61: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03BF, 0x03C5, 0x03BD, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03BF, 0x03C5, 0x03BD, 0x03B5], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03BF, 0x03C5, 0x03BD, 0x03B5], substring_i: 0, result: 1, method: None },
];

static A_62: [Among<GreekStemmer>; 6] = [
    Among { s: &[0x03C3, 0x03C0, 0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03BE, 0x03C9, 0x03BD], substring_i: 1, result: 1, method: None },
    Among { s: &[0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C3, 0x03C4, 0x03C1, 0x03B1, 0x03B2, 0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BA, 0x03B1, 0x03BA, 0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03C4, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_63: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03BF, 0x03C5, 0x03BC, 0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03BF, 0x03C5, 0x03BC, 0x03B5], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03BF, 0x03C5, 0x03BC, 0x03B5], substring_i: 0, result: 1, method: None },
];

static A_64: [Among<GreekStemmer>; 7] = [
    Among { s: &[0x03B1, 0x03B6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03C1, 0x03B9, 0x03BF, 0x03C0, 0x03BB], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03BF, 0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C0, 0x03B1, 0x03C1, 0x03B1, 0x03C3, 0x03BF, 0x03C5, 0x03C3], substring_i: 2, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BB, 0x03BB, 0x03BF, 0x03C3, 0x03BF, 0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C6], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C7], substring_i: -1, result: 1, method: None },
];

static A_65: [Among<GreekStemmer>; 3] = [
    Among { s: &[0x03BC, 0x03B1, 0x03C4, 0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03C4, 0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BC, 0x03B1, 0x03C4, 0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
];

static A_66: [Among<GreekStemmer>; 84] = [
    Among { s: &[0x03B1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5, 0x03BC, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03BD, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03BD, 0x03B1], substring_i: 2, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C3, 0x03BF, 0x03C5, 0x03BD, 0x03B1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C3, 0x03BF, 0x03C5, 0x03BD, 0x03B1], substring_i: 4, result: 1, method: None },
    Among { s: &[0x03B5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03B1, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B1, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03C4, 0x03B5], substring_i: 8, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B1, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B5, 0x03B9, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B5, 0x03B9, 0x03C4, 0x03B5], substring_i: 12, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B5, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 15, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B5, 0x03C3, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C3, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 6, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C3, 0x03B1, 0x03C3, 0x03C4, 0x03B5], substring_i: 18, result: 1, method: None },
    Among { s: &[0x03B7], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BC, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B5, 0x03BC, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BC, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B5, 0x03C3, 0x03B1, 0x03B9], substring_i: 27, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C4, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C4, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B9, 0x03B5, 0x03C4, 0x03B1, 0x03B9], substring_i: 30, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03B9], substring_i: 33, result: 1, method: None },
    Among { s: &[0x03B5, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B5, 0x03B9], substring_i: 35, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B5, 0x03B9], substring_i: 35, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B5, 0x03B9], substring_i: 35, result: 1, method: None },
    Among { s: &[0x03BF, 0x03B9], substring_i: 21, result: 1, method: None },
    Among { s: &[0x03B1, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03B3, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B7, 0x03BA, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B7, 0x03BA, 0x03B1, 0x03BD], substring_i: 42, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BD, 0x03C4, 0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03BD], substring_i: 45, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BD, 0x03C4, 0x03BF, 0x03C5, 0x03C3, 0x03B1, 0x03BD], substring_i: 46, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BD, 0x03C4, 0x03B1, 0x03BD], substring_i: 48, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C5, 0x03BD, 0x03C4, 0x03B1, 0x03BD], substring_i: 50, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C4, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C4, 0x03B1, 0x03BD], substring_i: 52, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BC, 0x03B1, 0x03C3, 0x03C4, 0x03B1, 0x03BD], substring_i: 54, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C3, 0x03B1, 0x03C3, 0x03C4, 0x03B1, 0x03BD], substring_i: 40, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C3, 0x03B1, 0x03C3, 0x03C4, 0x03B1, 0x03BD], substring_i: 56, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03BF, 0x03C5, 0x03BD], substring_i: 58, result: 1, method: None },
    Among { s: &[0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03BD], substring_i: 58, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03BC, 0x03BF, 0x03C5, 0x03BD], substring_i: 60, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03BF, 0x03C5, 0x03BD], substring_i: 58, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C3, 0x03BF, 0x03C5, 0x03BD], substring_i: 58, result: 1, method: None },
    Among { s: &[0x03B9, 0x03BF, 0x03C3, 0x03BF, 0x03C5, 0x03BD], substring_i: 63, result: 1, method: None },
    Among { s: &[0x03C9, 0x03BD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B4, 0x03C9, 0x03BD], substring_i: 65, result: 1, method: None },
    Among { s: &[0x03BF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B4, 0x03B5, 0x03C3], substring_i: 69, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03B5, 0x03C3], substring_i: 69, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03B9, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03B5, 0x03B9, 0x03C3], substring_i: 73, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5, 0x03C3], substring_i: 76, result: 1, method: None },
    Among { s: &[0x03C5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C5], substring_i: 78, result: 1, method: None },
    Among { s: &[0x03C9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B1, 0x03C9], substring_i: 80, result: 1, method: None },
    Among { s: &[0x03B7, 0x03B8, 0x03C9], substring_i: 80, result: 1, method: None },
    Among { s: &[0x03B7, 0x03C3, 0x03C9], substring_i: 80, result: 1, method: None },
];

static A_67: [Among<GreekStemmer>; 8] = [
    Among { s: &[0x03BF, 0x03C4, 0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03C4, 0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C4, 0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03C4, 0x03B5, 0x03C1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03BF, 0x03C4, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03B5, 0x03C3, 0x03C4, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C5, 0x03C4, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x03C9, 0x03C4, 0x03B1, 0x03C4], substring_i: -1, result: 1, method: None },
];

static G_V: [u16; 4] = [81, 65, 16, 1];
static G_V2: [u16; 4] = [81, 65, 0, 1];

impl GreekStemmer {
    fn r_has_min_length(&mut self) -> bool {
        return self.p.length() >= 3;
    }

    fn r_tolower(&mut self) -> bool {
        let mut among_var: i32 = 0;
        'lp1: loop {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                self.p.ket = self.p.cursor;
                among_var = find_among_b(self, &A_0);
                self.p.bra = self.p.cursor;
                'sw2: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x03B1]);
                            break 'sw2;
                        }
                        2 => {
                            self.p.slice_from(&[0x03B2]);
                            break 'sw2;
                        }
                        3 => {
                            self.p.slice_from(&[0x03B3]);
                            break 'sw2;
                        }
                        4 => {
                            self.p.slice_from(&[0x03B4]);
                            break 'sw2;
                        }
                        5 => {
                            self.p.slice_from(&[0x03B5]);
                            break 'sw2;
                        }
                        6 => {
                            self.p.slice_from(&[0x03B6]);
                            break 'sw2;
                        }
                        7 => {
                            self.p.slice_from(&[0x03B7]);
                            break 'sw2;
                        }
                        8 => {
                            self.p.slice_from(&[0x03B8]);
                            break 'sw2;
                        }
                        9 => {
                            self.p.slice_from(&[0x03B9]);
                            break 'sw2;
                        }
                        10 => {
                            self.p.slice_from(&[0x03BA]);
                            break 'sw2;
                        }
                        11 => {
                            self.p.slice_from(&[0x03BB]);
                            break 'sw2;
                        }
                        12 => {
                            self.p.slice_from(&[0x03BC]);
                            break 'sw2;
                        }
                        13 => {
                            self.p.slice_from(&[0x03BD]);
                            break 'sw2;
                        }
                        14 => {
                            self.p.slice_from(&[0x03BE]);
                            break 'sw2;
                        }
                        15 => {
                            self.p.slice_from(&[0x03BF]);
                            break 'sw2;
                        }
                        16 => {
                            self.p.slice_from(&[0x03C0]);
                            break 'sw2;
                        }
                        17 => {
                            self.p.slice_from(&[0x03C1]);
                            break 'sw2;
                        }
                        18 => {
                            self.p.slice_from(&[0x03C3]);
                            break 'sw2;
                        }
                        19 => {
                            self.p.slice_from(&[0x03C4]);
                            break 'sw2;
                        }
                        20 => {
                            self.p.slice_from(&[0x03C5]);
                            break 'sw2;
                        }
                        21 => {
                            self.p.slice_from(&[0x03C6]);
                            break 'sw2;
                        }
                        22 => {
                            self.p.slice_from(&[0x03C7]);
                            break 'sw2;
                        }
                        23 => {
                            self.p.slice_from(&[0x03C8]);
                            break 'sw2;
                        }
                        24 => {
                            self.p.slice_from(&[0x03C9]);
                            break 'sw2;
                        }
                        25 => {
                            if self.p.cursor <= self.p.limit_backward {
                                break 'lab0;
                            }
                            self.p.cursor -= 1;
                            break 'sw2;
                        }
                        _ => {}
                    }
                }
                continue 'lp1;
            }
            self.p.cursor = self.p.limit - v_1;
            break 'lp1;
        }
        return true;
    }

    fn r_step1(&mut self) -> bool {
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
                    self.p.slice_from(&[0x03C6, 0x03B1]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x03C3, 0x03BA, 0x03B1]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x03BF, 0x03BB, 0x03BF]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x03C3, 0x03BF]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x03C4, 0x03B1, 0x03C4, 0x03BF]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x03BA, 0x03C1, 0x03B5]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x03C0, 0x03B5, 0x03C1]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x03C4, 0x03B5, 0x03C1]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x03C6, 0x03C9]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x03BA, 0x03B1, 0x03B8, 0x03B5, 0x03C3, 0x03C4]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x03B3, 0x03B5, 0x03B3, 0x03BF, 0x03BD]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.B_test1 = false;
        return true;
    }

    fn r_steps1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        among_var = find_among_b(self, &A_2);
        if among_var == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x03B9]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x03B9, 0x03B6]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_steps2(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_5) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_4) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03C9, 0x03BD]);
        return true;
    }

    fn r_steps3(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_7) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x03B9, 0x03C3, 0x03B1])) {
                    break 'lab1;
                }
                if self.p.cursor > self.p.limit_backward {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03B9, 0x03C3]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            among_var = find_among_b(self, &A_6);
            if among_var == 0 {
                return false;
            }
            if self.p.cursor > self.p.limit_backward {
                return false;
            }
            'sw1: {
                match among_var {
                    1 => {
                        self.p.slice_from(&[0x03B9]);
                        break 'sw1;
                    }
                    2 => {
                        self.p.slice_from(&[0x03B9, 0x03C3]);
                        break 'sw1;
                    }
                    _ => {}
                }
            }
        }
        return true;
    }

    fn r_steps4(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_9) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_8) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B9]);
        return true;
    }

    fn r_steps5(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_11) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        among_var = find_among_b(self, &A_10);
        if among_var == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x03B9]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x03B9, 0x03C3, 0x03C4]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_steps6(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_14) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                among_var = find_among_b(self, &A_12);
                if among_var == 0 {
                    break 'lab1;
                }
                if self.p.cursor > self.p.limit_backward {
                    break 'lab1;
                }
                'sw1: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x03B9, 0x03C3, 0x03BC]);
                            break 'sw1;
                        }
                        2 => {
                            self.p.slice_from(&[0x03B9]);
                            break 'sw1;
                        }
                        _ => {}
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_13);
            if among_var == 0 {
                return false;
            }
            self.p.bra = self.p.cursor;
            'sw2: {
                match among_var {
                    1 => {
                        self.p.slice_from(&[0x03B1, 0x03B3, 0x03BD, 0x03C9, 0x03C3, 0x03C4]);
                        break 'sw2;
                    }
                    2 => {
                        self.p.slice_from(&[0x03B1, 0x03C4, 0x03BF, 0x03BC]);
                        break 'sw2;
                    }
                    3 => {
                        self.p.slice_from(&[0x03B3, 0x03BD, 0x03C9, 0x03C3, 0x03C4]);
                        break 'sw2;
                    }
                    4 => {
                        self.p.slice_from(&[0x03B5, 0x03B8, 0x03BD]);
                        break 'sw2;
                    }
                    5 => {
                        self.p.slice_from(&[0x03B5, 0x03BA, 0x03BB, 0x03B5, 0x03BA, 0x03C4]);
                        break 'sw2;
                    }
                    6 => {
                        self.p.slice_from(&[0x03C3, 0x03BA, 0x03B5, 0x03C0, 0x03C4]);
                        break 'sw2;
                    }
                    7 => {
                        self.p.slice_from(&[0x03C4, 0x03BF, 0x03C0]);
                        break 'sw2;
                    }
                    8 => {
                        self.p.slice_from(&[0x03B1, 0x03BB, 0x03B5, 0x03BE, 0x03B1, 0x03BD, 0x03B4, 0x03C1]);
                        break 'sw2;
                    }
                    9 => {
                        self.p.slice_from(&[0x03B2, 0x03C5, 0x03B6, 0x03B1, 0x03BD, 0x03C4]);
                        break 'sw2;
                    }
                    10 => {
                        self.p.slice_from(&[0x03B8, 0x03B5, 0x03B1, 0x03C4, 0x03C1]);
                        break 'sw2;
                    }
                    _ => {}
                }
            }
        }
        return true;
    }

    fn r_steps7(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_16) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_15) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B1, 0x03C1, 0x03B1, 0x03BA]);
        return true;
    }

    fn r_steps8(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_18) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                among_var = find_among_b(self, &A_17);
                if among_var == 0 {
                    break 'lab1;
                }
                if self.p.cursor > self.p.limit_backward {
                    break 'lab1;
                }
                'sw1: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x03B1, 0x03BA]);
                            break 'sw1;
                        }
                        2 => {
                            self.p.slice_from(&[0x03B9, 0x03C4, 0x03C3]);
                            break 'sw1;
                        }
                        _ => {}
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s_b(&[0x03BA, 0x03BF, 0x03C1])) {
                return false;
            }
            self.p.slice_from(&[0x03B9, 0x03C4, 0x03C3]);
        }
        return true;
    }

    fn r_steps9(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_21) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if find_among_b(self, &A_19) == 0 {
                    break 'lab1;
                }
                if self.p.cursor > self.p.limit_backward {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03B9, 0x03B4]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if find_among_b(self, &A_20) == 0 {
                return false;
            }
            self.p.slice_from(&[0x03B9, 0x03B4]);
        }
        return true;
    }

    fn r_steps10(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_23) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_22) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B9, 0x03C3, 0x03BA]);
        return true;
    }

    fn r_step2a(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_24) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if find_among_b(self, &A_25) == 0 {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = self.p.limit - v_1;
        }
        {
            let mut c: i32 = self.p.cursor;
            self.p.insert(self.p.cursor, self.p.cursor, &[0x03B1, 0x03B4]);
            self.p.cursor = c;
        }
        return true;
    }

    fn r_step2b(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_26) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_27) == 0 {
            return false;
        }
        self.p.slice_from(&[0x03B5, 0x03B4]);
        return true;
    }

    fn r_step2c(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_28) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_29) == 0 {
            return false;
        }
        self.p.slice_from(&[0x03BF, 0x03C5, 0x03B4]);
        return true;
    }

    fn r_step2d(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_30) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_31) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B5]);
        return true;
    }

    fn r_step3(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_32) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if !(self.p.in_grouping_b(&G_V, 945, 969)) {
            return false;
        }
        self.p.slice_from(&[0x03B9]);
        return true;
    }

    fn r_step4(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_33) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if !(self.p.in_grouping_b(&G_V, 945, 969)) {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03B9, 0x03BA]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
        }
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_34) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B9, 0x03BA]);
        return true;
    }

    fn r_step5a(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            if !(self.p.eq_s_b(&[0x03B1, 0x03B3, 0x03B1, 0x03BC, 0x03B5])) {
                break 'lab0;
            }
            if self.p.cursor > self.p.limit_backward {
                break 'lab0;
            }
            self.p.slice_from(&[0x03B1, 0x03B3, 0x03B1, 0x03BC]);
        }
        self.p.cursor = self.p.limit - v_1;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        'lab1: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_35) == 0 {
                break 'lab1;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_test1 = false;
        }
        self.p.cursor = self.p.limit - v_2;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x03B1, 0x03BC, 0x03B5])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_36) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B1, 0x03BC]);
        return true;
    }

    fn r_step5b(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_38) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_test1 = false;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if find_among_b(self, &A_37) == 0 {
                break 'lab0;
            }
            if self.p.cursor > self.p.limit_backward {
                break 'lab0;
            }
            self.p.slice_from(&[0x03B1, 0x03B3, 0x03B1, 0x03BD]);
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x03B1, 0x03BD, 0x03B5])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab1: {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab2: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if !(self.p.in_grouping_b(&G_V2, 945, 969)) {
                    break 'lab2;
                }
                self.p.slice_from(&[0x03B1, 0x03BD]);
                break 'lab1;
            }
            self.p.cursor = self.p.limit - v_2;
            self.p.ket = self.p.cursor;
        }
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_39) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B1, 0x03BD]);
        return true;
    }

    fn r_step5c(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_40) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_test1 = false;
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x03B5, 0x03C4, 0x03B5])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab1: {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab2: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if !(self.p.in_grouping_b(&G_V2, 945, 969)) {
                    break 'lab2;
                }
                self.p.slice_from(&[0x03B5, 0x03C4]);
                break 'lab1;
            }
            self.p.cursor = self.p.limit - v_2;
            'lab3: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if find_among_b(self, &A_41) == 0 {
                    break 'lab3;
                }
                self.p.slice_from(&[0x03B5, 0x03C4]);
                break 'lab1;
            }
            self.p.cursor = self.p.limit - v_2;
            self.p.ket = self.p.cursor;
        }
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_42) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B5, 0x03C4]);
        return true;
    }

    fn r_step5d(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_43) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if !(self.p.eq_s_b(&[0x03B1, 0x03C1, 0x03C7])) {
                    break 'lab1;
                }
                if self.p.cursor > self.p.limit_backward {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03BF, 0x03BD, 0x03C4]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s_b(&[0x03BA, 0x03C1, 0x03B5])) {
                return false;
            }
            self.p.slice_from(&[0x03C9, 0x03BD, 0x03C4]);
        }
        return true;
    }

    fn r_step5e(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_44) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if !(self.p.eq_s_b(&[0x03BF, 0x03BD])) {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03BF, 0x03BC, 0x03B1, 0x03C3, 0x03C4]);
        return true;
    }

    fn r_step5f(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x03B9, 0x03B5, 0x03C3, 0x03C4, 0x03B5])) {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_test1 = false;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if find_among_b(self, &A_45) == 0 {
                break 'lab0;
            }
            if self.p.cursor > self.p.limit_backward {
                break 'lab0;
            }
            self.p.slice_from(&[0x03B9, 0x03B5, 0x03C3, 0x03C4]);
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x03B5, 0x03C3, 0x03C4, 0x03B5])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_46) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B9, 0x03B5, 0x03C3, 0x03C4]);
        return true;
    }

    fn r_step5g(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_47) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_test1 = false;
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_50) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab1: {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab2: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if find_among_b(self, &A_48) == 0 {
                    break 'lab2;
                }
                self.p.slice_from(&[0x03B7, 0x03BA]);
                break 'lab1;
            }
            self.p.cursor = self.p.limit - v_2;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if find_among_b(self, &A_49) == 0 {
                return false;
            }
            if self.p.cursor > self.p.limit_backward {
                return false;
            }
            self.p.slice_from(&[0x03B7, 0x03BA]);
        }
        return true;
    }

    fn r_step5h(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_53) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if find_among_b(self, &A_51) == 0 {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03BF, 0x03C5, 0x03C3]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            self.p.bra = self.p.cursor;
            if find_among_b(self, &A_52) == 0 {
                return false;
            }
            if self.p.cursor > self.p.limit_backward {
                return false;
            }
            self.p.slice_from(&[0x03BF, 0x03C5, 0x03C3]);
        }
        return true;
    }

    fn r_step5i(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_56) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if !(self.p.eq_s_b(&[0x03BA, 0x03BF, 0x03BB, 0x03BB])) {
                    break 'lab1;
                }
                self.p.slice_from(&[0x03B1, 0x03B3]);
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab2: {
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                'lab3: {
                    self.p.ket = self.p.cursor;
                    self.p.bra = self.p.cursor;
                    among_var = find_among_b(self, &A_54);
                    if among_var == 0 {
                        break 'lab3;
                    }
                    'sw1: {
                        match among_var {
                            1 => {
                                self.p.slice_from(&[0x03B1, 0x03B3]);
                                break 'sw1;
                            }
                            _ => {}
                        }
                    }
                    break 'lab2;
                }
                self.p.cursor = self.p.limit - v_2;
                self.p.ket = self.p.cursor;
                self.p.bra = self.p.cursor;
                if find_among_b(self, &A_55) == 0 {
                    return false;
                }
                if self.p.cursor > self.p.limit_backward {
                    return false;
                }
                self.p.slice_from(&[0x03B1, 0x03B3]);
            }
        }
        return true;
    }

    fn r_step5j(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_57) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_58) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B7, 0x03C3]);
        return true;
    }

    fn r_step5k(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_59) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_60) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03B7, 0x03C3, 0x03C4]);
        return true;
    }

    fn r_step5l(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_61) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_62) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03BF, 0x03C5, 0x03BD]);
        return true;
    }

    fn r_step5m(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_63) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.B_test1 = false;
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        if find_among_b(self, &A_64) == 0 {
            return false;
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        self.p.slice_from(&[0x03BF, 0x03C5, 0x03BC]);
        return true;
    }

    fn r_step6(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_65) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_from(&[0x03BC, 0x03B1]);
        }
        self.p.cursor = self.p.limit - v_1;
        if !(self.B_test1) {
            return false;
        }
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_66) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_step7(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_67) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        self.r_tolower();
        self.p.cursor = self.p.limit - v_1;
        if !self.r_has_min_length() {
            return false;
        }
        self.B_test1 = true;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_step1();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_steps1();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_steps2();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_steps3();
        self.p.cursor = self.p.limit - v_5;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        self.r_steps4();
        self.p.cursor = self.p.limit - v_6;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        self.r_steps5();
        self.p.cursor = self.p.limit - v_7;
        let mut v_8: i32 = self.p.limit - self.p.cursor;
        self.r_steps6();
        self.p.cursor = self.p.limit - v_8;
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        self.r_steps7();
        self.p.cursor = self.p.limit - v_9;
        let mut v_10: i32 = self.p.limit - self.p.cursor;
        self.r_steps8();
        self.p.cursor = self.p.limit - v_10;
        let mut v_11: i32 = self.p.limit - self.p.cursor;
        self.r_steps9();
        self.p.cursor = self.p.limit - v_11;
        let mut v_12: i32 = self.p.limit - self.p.cursor;
        self.r_steps10();
        self.p.cursor = self.p.limit - v_12;
        let mut v_13: i32 = self.p.limit - self.p.cursor;
        self.r_step2a();
        self.p.cursor = self.p.limit - v_13;
        let mut v_14: i32 = self.p.limit - self.p.cursor;
        self.r_step2b();
        self.p.cursor = self.p.limit - v_14;
        let mut v_15: i32 = self.p.limit - self.p.cursor;
        self.r_step2c();
        self.p.cursor = self.p.limit - v_15;
        let mut v_16: i32 = self.p.limit - self.p.cursor;
        self.r_step2d();
        self.p.cursor = self.p.limit - v_16;
        let mut v_17: i32 = self.p.limit - self.p.cursor;
        self.r_step3();
        self.p.cursor = self.p.limit - v_17;
        let mut v_18: i32 = self.p.limit - self.p.cursor;
        self.r_step4();
        self.p.cursor = self.p.limit - v_18;
        let mut v_19: i32 = self.p.limit - self.p.cursor;
        self.r_step5a();
        self.p.cursor = self.p.limit - v_19;
        let mut v_20: i32 = self.p.limit - self.p.cursor;
        self.r_step5b();
        self.p.cursor = self.p.limit - v_20;
        let mut v_21: i32 = self.p.limit - self.p.cursor;
        self.r_step5c();
        self.p.cursor = self.p.limit - v_21;
        let mut v_22: i32 = self.p.limit - self.p.cursor;
        self.r_step5d();
        self.p.cursor = self.p.limit - v_22;
        let mut v_23: i32 = self.p.limit - self.p.cursor;
        self.r_step5e();
        self.p.cursor = self.p.limit - v_23;
        let mut v_24: i32 = self.p.limit - self.p.cursor;
        self.r_step5f();
        self.p.cursor = self.p.limit - v_24;
        let mut v_25: i32 = self.p.limit - self.p.cursor;
        self.r_step5g();
        self.p.cursor = self.p.limit - v_25;
        let mut v_26: i32 = self.p.limit - self.p.cursor;
        self.r_step5h();
        self.p.cursor = self.p.limit - v_26;
        let mut v_27: i32 = self.p.limit - self.p.cursor;
        self.r_step5j();
        self.p.cursor = self.p.limit - v_27;
        let mut v_28: i32 = self.p.limit - self.p.cursor;
        self.r_step5i();
        self.p.cursor = self.p.limit - v_28;
        let mut v_29: i32 = self.p.limit - self.p.cursor;
        self.r_step5k();
        self.p.cursor = self.p.limit - v_29;
        let mut v_30: i32 = self.p.limit - self.p.cursor;
        self.r_step5l();
        self.p.cursor = self.p.limit - v_30;
        let mut v_31: i32 = self.p.limit - self.p.cursor;
        self.r_step5m();
        self.p.cursor = self.p.limit - v_31;
        let mut v_32: i32 = self.p.limit - self.p.cursor;
        self.r_step6();
        self.p.cursor = self.p.limit - v_32;
        let mut v_33: i32 = self.p.limit - self.p.cursor;
        self.r_step7();
        self.p.cursor = self.p.limit - v_33;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
