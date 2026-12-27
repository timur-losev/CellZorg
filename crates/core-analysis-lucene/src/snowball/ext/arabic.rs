// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/ArabicStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct ArabicStemmer {
    p: Program,
    B_is_defined: bool,
    B_is_verb: bool,
    B_is_noun: bool,
}

impl Stemmer for ArabicStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = ArabicStemmer { p: Program::new(word), B_is_defined: false, B_is_verb: false, B_is_noun: false };
    s.stem();
    s.p.current
}

static A_0: [Among<ArabicStemmer>; 144] = [
    Among { s: &[0x0640], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0650], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0651], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0652], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0660], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0661], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0662], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0663], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0664], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0665], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0666], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0667], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0668], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0669], substring_i: -1, result: 11, method: None },
    Among { s: &[0xFE80], substring_i: -1, result: 12, method: None },
    Among { s: &[0xFE81], substring_i: -1, result: 16, method: None },
    Among { s: &[0xFE82], substring_i: -1, result: 16, method: None },
    Among { s: &[0xFE83], substring_i: -1, result: 13, method: None },
    Among { s: &[0xFE84], substring_i: -1, result: 13, method: None },
    Among { s: &[0xFE85], substring_i: -1, result: 17, method: None },
    Among { s: &[0xFE86], substring_i: -1, result: 17, method: None },
    Among { s: &[0xFE87], substring_i: -1, result: 14, method: None },
    Among { s: &[0xFE88], substring_i: -1, result: 14, method: None },
    Among { s: &[0xFE89], substring_i: -1, result: 15, method: None },
    Among { s: &[0xFE8A], substring_i: -1, result: 15, method: None },
    Among { s: &[0xFE8B], substring_i: -1, result: 15, method: None },
    Among { s: &[0xFE8C], substring_i: -1, result: 15, method: None },
    Among { s: &[0xFE8D], substring_i: -1, result: 18, method: None },
    Among { s: &[0xFE8E], substring_i: -1, result: 18, method: None },
    Among { s: &[0xFE8F], substring_i: -1, result: 19, method: None },
    Among { s: &[0xFE90], substring_i: -1, result: 19, method: None },
    Among { s: &[0xFE91], substring_i: -1, result: 19, method: None },
    Among { s: &[0xFE92], substring_i: -1, result: 19, method: None },
    Among { s: &[0xFE93], substring_i: -1, result: 20, method: None },
    Among { s: &[0xFE94], substring_i: -1, result: 20, method: None },
    Among { s: &[0xFE95], substring_i: -1, result: 21, method: None },
    Among { s: &[0xFE96], substring_i: -1, result: 21, method: None },
    Among { s: &[0xFE97], substring_i: -1, result: 21, method: None },
    Among { s: &[0xFE98], substring_i: -1, result: 21, method: None },
    Among { s: &[0xFE99], substring_i: -1, result: 22, method: None },
    Among { s: &[0xFE9A], substring_i: -1, result: 22, method: None },
    Among { s: &[0xFE9B], substring_i: -1, result: 22, method: None },
    Among { s: &[0xFE9C], substring_i: -1, result: 22, method: None },
    Among { s: &[0xFE9D], substring_i: -1, result: 23, method: None },
    Among { s: &[0xFE9E], substring_i: -1, result: 23, method: None },
    Among { s: &[0xFE9F], substring_i: -1, result: 23, method: None },
    Among { s: &[0xFEA0], substring_i: -1, result: 23, method: None },
    Among { s: &[0xFEA1], substring_i: -1, result: 24, method: None },
    Among { s: &[0xFEA2], substring_i: -1, result: 24, method: None },
    Among { s: &[0xFEA3], substring_i: -1, result: 24, method: None },
    Among { s: &[0xFEA4], substring_i: -1, result: 24, method: None },
    Among { s: &[0xFEA5], substring_i: -1, result: 25, method: None },
    Among { s: &[0xFEA6], substring_i: -1, result: 25, method: None },
    Among { s: &[0xFEA7], substring_i: -1, result: 25, method: None },
    Among { s: &[0xFEA8], substring_i: -1, result: 25, method: None },
    Among { s: &[0xFEA9], substring_i: -1, result: 26, method: None },
    Among { s: &[0xFEAA], substring_i: -1, result: 26, method: None },
    Among { s: &[0xFEAB], substring_i: -1, result: 27, method: None },
    Among { s: &[0xFEAC], substring_i: -1, result: 27, method: None },
    Among { s: &[0xFEAD], substring_i: -1, result: 28, method: None },
    Among { s: &[0xFEAE], substring_i: -1, result: 28, method: None },
    Among { s: &[0xFEAF], substring_i: -1, result: 29, method: None },
    Among { s: &[0xFEB0], substring_i: -1, result: 29, method: None },
    Among { s: &[0xFEB1], substring_i: -1, result: 30, method: None },
    Among { s: &[0xFEB2], substring_i: -1, result: 30, method: None },
    Among { s: &[0xFEB3], substring_i: -1, result: 30, method: None },
    Among { s: &[0xFEB4], substring_i: -1, result: 30, method: None },
    Among { s: &[0xFEB5], substring_i: -1, result: 31, method: None },
    Among { s: &[0xFEB6], substring_i: -1, result: 31, method: None },
    Among { s: &[0xFEB7], substring_i: -1, result: 31, method: None },
    Among { s: &[0xFEB8], substring_i: -1, result: 31, method: None },
    Among { s: &[0xFEB9], substring_i: -1, result: 32, method: None },
    Among { s: &[0xFEBA], substring_i: -1, result: 32, method: None },
    Among { s: &[0xFEBB], substring_i: -1, result: 32, method: None },
    Among { s: &[0xFEBC], substring_i: -1, result: 32, method: None },
    Among { s: &[0xFEBD], substring_i: -1, result: 33, method: None },
    Among { s: &[0xFEBE], substring_i: -1, result: 33, method: None },
    Among { s: &[0xFEBF], substring_i: -1, result: 33, method: None },
    Among { s: &[0xFEC0], substring_i: -1, result: 33, method: None },
    Among { s: &[0xFEC1], substring_i: -1, result: 34, method: None },
    Among { s: &[0xFEC2], substring_i: -1, result: 34, method: None },
    Among { s: &[0xFEC3], substring_i: -1, result: 34, method: None },
    Among { s: &[0xFEC4], substring_i: -1, result: 34, method: None },
    Among { s: &[0xFEC5], substring_i: -1, result: 35, method: None },
    Among { s: &[0xFEC6], substring_i: -1, result: 35, method: None },
    Among { s: &[0xFEC7], substring_i: -1, result: 35, method: None },
    Among { s: &[0xFEC8], substring_i: -1, result: 35, method: None },
    Among { s: &[0xFEC9], substring_i: -1, result: 36, method: None },
    Among { s: &[0xFECA], substring_i: -1, result: 36, method: None },
    Among { s: &[0xFECB], substring_i: -1, result: 36, method: None },
    Among { s: &[0xFECC], substring_i: -1, result: 36, method: None },
    Among { s: &[0xFECD], substring_i: -1, result: 37, method: None },
    Among { s: &[0xFECE], substring_i: -1, result: 37, method: None },
    Among { s: &[0xFECF], substring_i: -1, result: 37, method: None },
    Among { s: &[0xFED0], substring_i: -1, result: 37, method: None },
    Among { s: &[0xFED1], substring_i: -1, result: 38, method: None },
    Among { s: &[0xFED2], substring_i: -1, result: 38, method: None },
    Among { s: &[0xFED3], substring_i: -1, result: 38, method: None },
    Among { s: &[0xFED4], substring_i: -1, result: 38, method: None },
    Among { s: &[0xFED5], substring_i: -1, result: 39, method: None },
    Among { s: &[0xFED6], substring_i: -1, result: 39, method: None },
    Among { s: &[0xFED7], substring_i: -1, result: 39, method: None },
    Among { s: &[0xFED8], substring_i: -1, result: 39, method: None },
    Among { s: &[0xFED9], substring_i: -1, result: 40, method: None },
    Among { s: &[0xFEDA], substring_i: -1, result: 40, method: None },
    Among { s: &[0xFEDB], substring_i: -1, result: 40, method: None },
    Among { s: &[0xFEDC], substring_i: -1, result: 40, method: None },
    Among { s: &[0xFEDD], substring_i: -1, result: 41, method: None },
    Among { s: &[0xFEDE], substring_i: -1, result: 41, method: None },
    Among { s: &[0xFEDF], substring_i: -1, result: 41, method: None },
    Among { s: &[0xFEE0], substring_i: -1, result: 41, method: None },
    Among { s: &[0xFEE1], substring_i: -1, result: 42, method: None },
    Among { s: &[0xFEE2], substring_i: -1, result: 42, method: None },
    Among { s: &[0xFEE3], substring_i: -1, result: 42, method: None },
    Among { s: &[0xFEE4], substring_i: -1, result: 42, method: None },
    Among { s: &[0xFEE5], substring_i: -1, result: 43, method: None },
    Among { s: &[0xFEE6], substring_i: -1, result: 43, method: None },
    Among { s: &[0xFEE7], substring_i: -1, result: 43, method: None },
    Among { s: &[0xFEE8], substring_i: -1, result: 43, method: None },
    Among { s: &[0xFEE9], substring_i: -1, result: 44, method: None },
    Among { s: &[0xFEEA], substring_i: -1, result: 44, method: None },
    Among { s: &[0xFEEB], substring_i: -1, result: 44, method: None },
    Among { s: &[0xFEEC], substring_i: -1, result: 44, method: None },
    Among { s: &[0xFEED], substring_i: -1, result: 45, method: None },
    Among { s: &[0xFEEE], substring_i: -1, result: 45, method: None },
    Among { s: &[0xFEEF], substring_i: -1, result: 46, method: None },
    Among { s: &[0xFEF0], substring_i: -1, result: 46, method: None },
    Among { s: &[0xFEF1], substring_i: -1, result: 47, method: None },
    Among { s: &[0xFEF2], substring_i: -1, result: 47, method: None },
    Among { s: &[0xFEF3], substring_i: -1, result: 47, method: None },
    Among { s: &[0xFEF4], substring_i: -1, result: 47, method: None },
    Among { s: &[0xFEF5], substring_i: -1, result: 51, method: None },
    Among { s: &[0xFEF6], substring_i: -1, result: 51, method: None },
    Among { s: &[0xFEF7], substring_i: -1, result: 49, method: None },
    Among { s: &[0xFEF8], substring_i: -1, result: 49, method: None },
    Among { s: &[0xFEF9], substring_i: -1, result: 50, method: None },
    Among { s: &[0xFEFA], substring_i: -1, result: 50, method: None },
    Among { s: &[0xFEFB], substring_i: -1, result: 48, method: None },
    Among { s: &[0xFEFC], substring_i: -1, result: 48, method: None },
];

static A_1: [Among<ArabicStemmer>; 5] = [
    Among { s: &[0x0622], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0623], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0624], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0625], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0626], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<ArabicStemmer>; 5] = [
    Among { s: &[0x0622], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0623], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0624], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0625], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0626], substring_i: -1, result: 3, method: None },
];

static A_3: [Among<ArabicStemmer>; 4] = [
    Among { s: &[0x0627, 0x0644], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0628, 0x0627, 0x0644], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0643, 0x0627, 0x0644], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0644, 0x0644], substring_i: -1, result: 2, method: None },
];

static A_4: [Among<ArabicStemmer>; 5] = [
    Among { s: &[0x0623, 0x0622], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0623, 0x0623], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0623, 0x0624], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0623, 0x0625], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0623, 0x0627], substring_i: -1, result: 3, method: None },
];

static A_5: [Among<ArabicStemmer>; 2] = [
    Among { s: &[0x0641], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0648], substring_i: -1, result: 1, method: None },
];

static A_6: [Among<ArabicStemmer>; 4] = [
    Among { s: &[0x0627, 0x0644], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0628, 0x0627, 0x0644], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0643, 0x0627, 0x0644], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0644, 0x0644], substring_i: -1, result: 2, method: None },
];

static A_7: [Among<ArabicStemmer>; 4] = [
    Among { s: &[0x0628], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0628, 0x0627], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0628, 0x0628], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0643, 0x0643], substring_i: -1, result: 3, method: None },
];

static A_8: [Among<ArabicStemmer>; 4] = [
    Among { s: &[0x0633, 0x0623], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0633, 0x062A], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0633, 0x0646], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0633, 0x064A], substring_i: -1, result: 1, method: None },
];

static A_9: [Among<ArabicStemmer>; 3] = [
    Among { s: &[0x062A, 0x0633, 0x062A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0646, 0x0633, 0x062A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064A, 0x0633, 0x062A], substring_i: -1, result: 1, method: None },
];

static A_10: [Among<ArabicStemmer>; 10] = [
    Among { s: &[0x0643, 0x0645, 0x0627], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0647, 0x0645, 0x0627], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0646, 0x0627], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0627], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0643], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0643, 0x0645], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0645], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0646], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064A], substring_i: -1, result: 1, method: None },
];

static A_11: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x0646], substring_i: -1, result: 1, method: None },
];

static A_12: [Among<ArabicStemmer>; 3] = [
    Among { s: &[0x0627], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0648], substring_i: -1, result: 1, method: None },
    Among { s: &[0x064A], substring_i: -1, result: 1, method: None },
];

static A_13: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x0627, 0x062A], substring_i: -1, result: 1, method: None },
];

static A_14: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x062A], substring_i: -1, result: 1, method: None },
];

static A_15: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x0629], substring_i: -1, result: 1, method: None },
];

static A_16: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x064A], substring_i: -1, result: 1, method: None },
];

static A_17: [Among<ArabicStemmer>; 12] = [
    Among { s: &[0x0643, 0x0645, 0x0627], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0647, 0x0645, 0x0627], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0646, 0x0627], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0627], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0643], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0643, 0x0645], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0645], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0643, 0x0646], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647, 0x0646], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0647], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0643, 0x0645, 0x0648], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0646, 0x064A], substring_i: -1, result: 2, method: None },
];

static A_18: [Among<ArabicStemmer>; 11] = [
    Among { s: &[0x0627], substring_i: -1, result: 1, method: None },
    Among { s: &[0x062A, 0x0627], substring_i: 0, result: 2, method: None },
    Among { s: &[0x062A, 0x0645, 0x0627], substring_i: 0, result: 4, method: None },
    Among { s: &[0x0646, 0x0627], substring_i: 0, result: 2, method: None },
    Among { s: &[0x062A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0646], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0627, 0x0646], substring_i: 5, result: 3, method: None },
    Among { s: &[0x062A, 0x0646], substring_i: 5, result: 2, method: None },
    Among { s: &[0x0648, 0x0646], substring_i: 5, result: 3, method: None },
    Among { s: &[0x064A, 0x0646], substring_i: 5, result: 3, method: None },
    Among { s: &[0x064A], substring_i: -1, result: 1, method: None },
];

static A_19: [Among<ArabicStemmer>; 2] = [
    Among { s: &[0x0648, 0x0627], substring_i: -1, result: 1, method: None },
    Among { s: &[0x062A, 0x0645], substring_i: -1, result: 1, method: None },
];

static A_20: [Among<ArabicStemmer>; 2] = [
    Among { s: &[0x0648], substring_i: -1, result: 1, method: None },
    Among { s: &[0x062A, 0x0645, 0x0648], substring_i: 0, result: 2, method: None },
];

static A_21: [Among<ArabicStemmer>; 1] = [
    Among { s: &[0x0649], substring_i: -1, result: 1, method: None },
];

impl ArabicStemmer {
    fn r_Normalize_pre(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'lab2: {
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
                                        self.p.slice_del();
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_from(&[0x0030]);
                                        break 'sw2;
                                    }
                                    3 => {
                                        self.p.slice_from(&[0x0031]);
                                        break 'sw2;
                                    }
                                    4 => {
                                        self.p.slice_from(&[0x0032]);
                                        break 'sw2;
                                    }
                                    5 => {
                                        self.p.slice_from(&[0x0033]);
                                        break 'sw2;
                                    }
                                    6 => {
                                        self.p.slice_from(&[0x0034]);
                                        break 'sw2;
                                    }
                                    7 => {
                                        self.p.slice_from(&[0x0035]);
                                        break 'sw2;
                                    }
                                    8 => {
                                        self.p.slice_from(&[0x0036]);
                                        break 'sw2;
                                    }
                                    9 => {
                                        self.p.slice_from(&[0x0037]);
                                        break 'sw2;
                                    }
                                    10 => {
                                        self.p.slice_from(&[0x0038]);
                                        break 'sw2;
                                    }
                                    11 => {
                                        self.p.slice_from(&[0x0039]);
                                        break 'sw2;
                                    }
                                    12 => {
                                        self.p.slice_from(&[0x0621]);
                                        break 'sw2;
                                    }
                                    13 => {
                                        self.p.slice_from(&[0x0623]);
                                        break 'sw2;
                                    }
                                    14 => {
                                        self.p.slice_from(&[0x0625]);
                                        break 'sw2;
                                    }
                                    15 => {
                                        self.p.slice_from(&[0x0626]);
                                        break 'sw2;
                                    }
                                    16 => {
                                        self.p.slice_from(&[0x0622]);
                                        break 'sw2;
                                    }
                                    17 => {
                                        self.p.slice_from(&[0x0624]);
                                        break 'sw2;
                                    }
                                    18 => {
                                        self.p.slice_from(&[0x0627]);
                                        break 'sw2;
                                    }
                                    19 => {
                                        self.p.slice_from(&[0x0628]);
                                        break 'sw2;
                                    }
                                    20 => {
                                        self.p.slice_from(&[0x0629]);
                                        break 'sw2;
                                    }
                                    21 => {
                                        self.p.slice_from(&[0x062A]);
                                        break 'sw2;
                                    }
                                    22 => {
                                        self.p.slice_from(&[0x062B]);
                                        break 'sw2;
                                    }
                                    23 => {
                                        self.p.slice_from(&[0x062C]);
                                        break 'sw2;
                                    }
                                    24 => {
                                        self.p.slice_from(&[0x062D]);
                                        break 'sw2;
                                    }
                                    25 => {
                                        self.p.slice_from(&[0x062E]);
                                        break 'sw2;
                                    }
                                    26 => {
                                        self.p.slice_from(&[0x062F]);
                                        break 'sw2;
                                    }
                                    27 => {
                                        self.p.slice_from(&[0x0630]);
                                        break 'sw2;
                                    }
                                    28 => {
                                        self.p.slice_from(&[0x0631]);
                                        break 'sw2;
                                    }
                                    29 => {
                                        self.p.slice_from(&[0x0632]);
                                        break 'sw2;
                                    }
                                    30 => {
                                        self.p.slice_from(&[0x0633]);
                                        break 'sw2;
                                    }
                                    31 => {
                                        self.p.slice_from(&[0x0634]);
                                        break 'sw2;
                                    }
                                    32 => {
                                        self.p.slice_from(&[0x0635]);
                                        break 'sw2;
                                    }
                                    33 => {
                                        self.p.slice_from(&[0x0636]);
                                        break 'sw2;
                                    }
                                    34 => {
                                        self.p.slice_from(&[0x0637]);
                                        break 'sw2;
                                    }
                                    35 => {
                                        self.p.slice_from(&[0x0638]);
                                        break 'sw2;
                                    }
                                    36 => {
                                        self.p.slice_from(&[0x0639]);
                                        break 'sw2;
                                    }
                                    37 => {
                                        self.p.slice_from(&[0x063A]);
                                        break 'sw2;
                                    }
                                    38 => {
                                        self.p.slice_from(&[0x0641]);
                                        break 'sw2;
                                    }
                                    39 => {
                                        self.p.slice_from(&[0x0642]);
                                        break 'sw2;
                                    }
                                    40 => {
                                        self.p.slice_from(&[0x0643]);
                                        break 'sw2;
                                    }
                                    41 => {
                                        self.p.slice_from(&[0x0644]);
                                        break 'sw2;
                                    }
                                    42 => {
                                        self.p.slice_from(&[0x0645]);
                                        break 'sw2;
                                    }
                                    43 => {
                                        self.p.slice_from(&[0x0646]);
                                        break 'sw2;
                                    }
                                    44 => {
                                        self.p.slice_from(&[0x0647]);
                                        break 'sw2;
                                    }
                                    45 => {
                                        self.p.slice_from(&[0x0648]);
                                        break 'sw2;
                                    }
                                    46 => {
                                        self.p.slice_from(&[0x0649]);
                                        break 'sw2;
                                    }
                                    47 => {
                                        self.p.slice_from(&[0x064A]);
                                        break 'sw2;
                                    }
                                    48 => {
                                        self.p.slice_from(&[0x0644, 0x0627]);
                                        break 'sw2;
                                    }
                                    49 => {
                                        self.p.slice_from(&[0x0644, 0x0623]);
                                        break 'sw2;
                                    }
                                    50 => {
                                        self.p.slice_from(&[0x0644, 0x0625]);
                                        break 'sw2;
                                    }
                                    51 => {
                                        self.p.slice_from(&[0x0644, 0x0622]);
                                        break 'sw2;
                                    }
                                    _ => {}
                                }
                            }
                            break 'lab2;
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

    fn r_Normalize_post(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            self.p.limit_backward = self.p.cursor;
            self.p.cursor = self.p.limit;
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_1) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_from(&[0x0621]);
            self.p.cursor = self.p.limit_backward;
        }
        self.p.cursor = v_1;
        let mut v_2: i32 = self.p.cursor;
        'lab1: {
            'lp1: loop {
                let mut v_3: i32 = self.p.cursor;
                'lab2: {
                    'lab3: {
                        let mut v_4: i32 = self.p.cursor;
                        'lab4: {
                            self.p.bra = self.p.cursor;
                            among_var = find_among(self, &A_2);
                            if among_var == 0 {
                                break 'lab4;
                            }
                            self.p.ket = self.p.cursor;
                            'sw2: {
                                match among_var {
                                    1 => {
                                        self.p.slice_from(&[0x0627]);
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_from(&[0x0648]);
                                        break 'sw2;
                                    }
                                    3 => {
                                        self.p.slice_from(&[0x064A]);
                                        break 'sw2;
                                    }
                                    _ => {}
                                }
                            }
                            break 'lab3;
                        }
                        self.p.cursor = v_4;
                        if self.p.cursor >= self.p.limit {
                            break 'lab2;
                        }
                        self.p.cursor += 1;
                    }
                    continue 'lp1;
                }
                self.p.cursor = v_3;
                break 'lp1;
            }
        }
        self.p.cursor = v_2;
        return true;
    }

    fn r_Checks1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_3);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() <= 4 {
                        return false;
                    }
                    self.B_is_noun = true;
                    self.B_is_verb = false;
                    self.B_is_defined = true;
                    break 'sw1;
                }
                2 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.B_is_noun = true;
                    self.B_is_verb = false;
                    self.B_is_defined = true;
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Prefix_Step1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_4);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0623]);
                    break 'sw1;
                }
                2 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0622]);
                    break 'sw1;
                }
                3 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0627]);
                    break 'sw1;
                }
                4 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0625]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Prefix_Step2(&mut self) -> bool {
        self.p.bra = self.p.cursor;
        if find_among(self, &A_5) == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        if self.p.length() <= 3 {
            return false;
        }
        {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                if !(self.p.eq_s(&[0x0627])) {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = v_1;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Prefix_Step3a_Noun(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_6);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() <= 5 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() <= 4 {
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

    fn r_Prefix_Step3b_Noun(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_7);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0628]);
                    break 'sw1;
                }
                3 => {
                    if self.p.length() <= 3 {
                        return false;
                    }
                    self.p.slice_from(&[0x0643]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Prefix_Step3_Verb(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_8);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() <= 4 {
                        return false;
                    }
                    self.p.slice_from(&[0x064A]);
                    break 'sw1;
                }
                2 => {
                    if self.p.length() <= 4 {
                        return false;
                    }
                    self.p.slice_from(&[0x062A]);
                    break 'sw1;
                }
                3 => {
                    if self.p.length() <= 4 {
                        return false;
                    }
                    self.p.slice_from(&[0x0646]);
                    break 'sw1;
                }
                4 => {
                    if self.p.length() <= 4 {
                        return false;
                    }
                    self.p.slice_from(&[0x0623]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Prefix_Step4_Verb(&mut self) -> bool {
        self.p.bra = self.p.cursor;
        if find_among(self, &A_9) == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        if self.p.length() <= 4 {
            return false;
        }
        self.B_is_verb = true;
        self.B_is_noun = false;
        self.p.slice_from(&[0x0627, 0x0633, 0x062A]);
        return true;
    }

    fn r_Suffix_Noun_Step1a(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_10);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() < 4 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() < 5 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    if self.p.length() < 6 {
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

    fn r_Suffix_Noun_Step1b(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_11) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() <= 5 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Noun_Step2a(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_12) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() <= 4 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Noun_Step2b(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_13) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() < 5 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Noun_Step2c1(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_14) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() < 4 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Noun_Step2c2(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_15) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() < 4 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Noun_Step3(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_16) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() < 3 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Verb_Step1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_17);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() < 4 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() < 5 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    if self.p.length() < 6 {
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

    fn r_Suffix_Verb_Step2a(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_18);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() < 4 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() < 5 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    if self.p.length() <= 5 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                4 => {
                    if self.p.length() < 6 {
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

    fn r_Suffix_Verb_Step2b(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_19) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.length() < 5 {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_Suffix_Verb_Step2c(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_20);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if self.p.length() < 4 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if self.p.length() < 6 {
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

    fn r_Suffix_All_alef_maqsura(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_21) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_from(&[0x064A]);
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.B_is_noun = true;
        self.B_is_verb = true;
        self.B_is_defined = false;
        let mut v_1: i32 = self.p.cursor;
        self.r_Checks1();
        self.p.cursor = v_1;
        self.r_Normalize_pre();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_4: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !(self.B_is_verb) {
                        break 'lab2;
                    }
                    'lab3: {
                        let mut v_5: i32 = self.p.limit - self.p.cursor;
                        'lab4: {
                            {
                                let mut v_6: i32 = 1;
                                'lp1: loop {
                                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                                    'lab5: {
                                        if !self.r_Suffix_Verb_Step1() {
                                            break 'lab5;
                                        }
                                        v_6 -= 1;
                                        continue 'lp1;
                                    }
                                    self.p.cursor = self.p.limit - v_7;
                                    break 'lp1;
                                }
                                if v_6 > 0 {
                                    break 'lab4;
                                }
                            }
                            'lab6: {
                                let mut v_8: i32 = self.p.limit - self.p.cursor;
                                'lab7: {
                                    if !self.r_Suffix_Verb_Step2a() {
                                        break 'lab7;
                                    }
                                    break 'lab6;
                                }
                                self.p.cursor = self.p.limit - v_8;
                                'lab8: {
                                    if !self.r_Suffix_Verb_Step2c() {
                                        break 'lab8;
                                    }
                                    break 'lab6;
                                }
                                self.p.cursor = self.p.limit - v_8;
                                if self.p.cursor <= self.p.limit_backward {
                                    break 'lab4;
                                }
                                self.p.cursor -= 1;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        'lab9: {
                            if !self.r_Suffix_Verb_Step2b() {
                                break 'lab9;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        if !self.r_Suffix_Verb_Step2a() {
                            break 'lab2;
                        }
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_4;
                'lab10: {
                    if !(self.B_is_noun) {
                        break 'lab10;
                    }
                    let mut v_9: i32 = self.p.limit - self.p.cursor;
                    'lab11: {
                        'lab12: {
                            let mut v_10: i32 = self.p.limit - self.p.cursor;
                            'lab13: {
                                if !self.r_Suffix_Noun_Step2c2() {
                                    break 'lab13;
                                }
                                break 'lab12;
                            }
                            self.p.cursor = self.p.limit - v_10;
                            'lab14: {
                                'lab15: {
                                    if !(self.B_is_defined) {
                                        break 'lab15;
                                    }
                                    break 'lab14;
                                }
                                if !self.r_Suffix_Noun_Step1a() {
                                    break 'lab14;
                                }
                                'lab16: {
                                    let mut v_12: i32 = self.p.limit - self.p.cursor;
                                    'lab17: {
                                        if !self.r_Suffix_Noun_Step2a() {
                                            break 'lab17;
                                        }
                                        break 'lab16;
                                    }
                                    self.p.cursor = self.p.limit - v_12;
                                    'lab18: {
                                        if !self.r_Suffix_Noun_Step2b() {
                                            break 'lab18;
                                        }
                                        break 'lab16;
                                    }
                                    self.p.cursor = self.p.limit - v_12;
                                    'lab19: {
                                        if !self.r_Suffix_Noun_Step2c1() {
                                            break 'lab19;
                                        }
                                        break 'lab16;
                                    }
                                    self.p.cursor = self.p.limit - v_12;
                                    if self.p.cursor <= self.p.limit_backward {
                                        break 'lab14;
                                    }
                                    self.p.cursor -= 1;
                                }
                                break 'lab12;
                            }
                            self.p.cursor = self.p.limit - v_10;
                            'lab20: {
                                if !self.r_Suffix_Noun_Step1b() {
                                    break 'lab20;
                                }
                                'lab21: {
                                    let mut v_13: i32 = self.p.limit - self.p.cursor;
                                    'lab22: {
                                        if !self.r_Suffix_Noun_Step2a() {
                                            break 'lab22;
                                        }
                                        break 'lab21;
                                    }
                                    self.p.cursor = self.p.limit - v_13;
                                    'lab23: {
                                        if !self.r_Suffix_Noun_Step2b() {
                                            break 'lab23;
                                        }
                                        break 'lab21;
                                    }
                                    self.p.cursor = self.p.limit - v_13;
                                    if !self.r_Suffix_Noun_Step2c1() {
                                        break 'lab20;
                                    }
                                }
                                break 'lab12;
                            }
                            self.p.cursor = self.p.limit - v_10;
                            'lab24: {
                                'lab25: {
                                    if !(self.B_is_defined) {
                                        break 'lab25;
                                    }
                                    break 'lab24;
                                }
                                if !self.r_Suffix_Noun_Step2a() {
                                    break 'lab24;
                                }
                                break 'lab12;
                            }
                            self.p.cursor = self.p.limit - v_10;
                            if !self.r_Suffix_Noun_Step2b() {
                                self.p.cursor = self.p.limit - v_9;
                                break 'lab11;
                            }
                        }
                    }
                    if !self.r_Suffix_Noun_Step3() {
                        break 'lab10;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_4;
                if !self.r_Suffix_All_alef_maqsura() {
                    break 'lab0;
                }
            }
        }
        self.p.cursor = self.p.limit - v_3;
        self.p.cursor = self.p.limit_backward;
        let mut v_15: i32 = self.p.cursor;
        'lab26: {
            let mut v_16: i32 = self.p.cursor;
            'lab27: {
                if !self.r_Prefix_Step1() {
                    self.p.cursor = v_16;
                    break 'lab27;
                }
            }
            let mut v_17: i32 = self.p.cursor;
            'lab28: {
                if !self.r_Prefix_Step2() {
                    self.p.cursor = v_17;
                    break 'lab28;
                }
            }
            'lab29: {
                let mut v_18: i32 = self.p.cursor;
                'lab30: {
                    if !self.r_Prefix_Step3a_Noun() {
                        break 'lab30;
                    }
                    break 'lab29;
                }
                self.p.cursor = v_18;
                'lab31: {
                    if !(self.B_is_noun) {
                        break 'lab31;
                    }
                    if !self.r_Prefix_Step3b_Noun() {
                        break 'lab31;
                    }
                    break 'lab29;
                }
                self.p.cursor = v_18;
                if !(self.B_is_verb) {
                    break 'lab26;
                }
                let mut v_19: i32 = self.p.cursor;
                'lab32: {
                    if !self.r_Prefix_Step3_Verb() {
                        self.p.cursor = v_19;
                        break 'lab32;
                    }
                }
                if !self.r_Prefix_Step4_Verb() {
                    break 'lab26;
                }
            }
        }
        self.p.cursor = v_15;
        self.r_Normalize_post();
        return true;
    }
}
