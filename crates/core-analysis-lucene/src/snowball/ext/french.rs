// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/FrenchStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct FrenchStemmer {
    p: Program,
    I_p2: i32,
    I_p1: i32,
    I_pV: i32,
}

impl Stemmer for FrenchStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = FrenchStemmer { p: Program::new(word), I_p2: 0, I_p1: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<FrenchStemmer>; 3] = [
    Among { s: &[0x0063, 0x006F, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0070, 0x0061, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0061, 0x0070], substring_i: -1, result: -1, method: None },
];

static A_1: [Among<FrenchStemmer>; 7] = [
    Among { s: &[], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0048], substring_i: 0, result: 6, method: None },
    Among { s: &[0x0048, 0x0065], substring_i: 1, result: 4, method: None },
    Among { s: &[0x0048, 0x0069], substring_i: 1, result: 5, method: None },
    Among { s: &[0x0049], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0055], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0059], substring_i: 0, result: 3, method: None },
];

static A_2: [Among<FrenchStemmer>; 6] = [
    Among { s: &[0x0069, 0x0071, 0x0055], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0049, 0x00E8, 0x0072], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x00E8, 0x0072], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0065, 0x0075, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0076], substring_i: -1, result: 1, method: None },
];

static A_3: [Among<FrenchStemmer>; 3] = [
    Among { s: &[0x0069, 0x0063], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0062, 0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076], substring_i: -1, result: 3, method: None },
];

static A_4: [Among<FrenchStemmer>; 43] = [
    Among { s: &[0x0069, 0x0071, 0x0055, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0072, 0x0069, 0x0063, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0075, 0x0073, 0x0065], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0069, 0x0066], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0075, 0x0073, 0x0069, 0x006F, 0x006E], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006F, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0075, 0x0074, 0x0069, 0x006F, 0x006E], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x0075, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0071, 0x0055, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0072, 0x0069, 0x0063, 0x0065, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0065, 0x0073], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006C, 0x006F, 0x0067, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0075, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0069, 0x0073, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x0073], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0069, 0x0066, 0x0073], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0075, 0x0073, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0075, 0x0074, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065, 0x0075, 0x0072, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0065, 0x006D, 0x0065, 0x006E, 0x0074, 0x0073], substring_i: 30, result: 6, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x006D, 0x0065, 0x006E, 0x0074, 0x0073], substring_i: 31, result: 12, method: None },
    Among { s: &[0x0069, 0x0074, 0x00E9, 0x0073], substring_i: -1, result: 7, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0065, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 34, result: 6, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 35, result: 12, method: None },
    Among { s: &[0x0061, 0x006D, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 34, result: 13, method: None },
    Among { s: &[0x0065, 0x006D, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 34, result: 14, method: None },
    Among { s: &[0x0061, 0x0075, 0x0078], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0065, 0x0061, 0x0075, 0x0078], substring_i: 39, result: 9, method: None },
    Among { s: &[0x0065, 0x0075, 0x0078], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x00E9], substring_i: -1, result: 7, method: None },
];

static A_5: [Among<FrenchStemmer>; 35] = [
    Among { s: &[0x0069, 0x0072, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x006E, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0069], substring_i: 4, result: 1, method: None },
    Among { s: &[0x0069, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EE, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x006E, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EE, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0069, 0x0073], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x0069, 0x0073], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0069, 0x0074], substring_i: 21, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x0069, 0x0074], substring_i: 21, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0061, 0x0049, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0061, 0x0049, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x006F, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00EE, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0069, 0x0065, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0069, 0x0065, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065, 0x007A], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x0073, 0x0065, 0x007A], substring_i: -1, result: 1, method: None },
];

static A_6: [Among<FrenchStemmer>; 38] = [
    Among { s: &[0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x00E9, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0069], substring_i: 5, result: 2, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0073], substring_i: 8, result: 2, method: None },
    Among { s: &[0x00E2, 0x006D, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x00E2, 0x0074, 0x0065, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x00E9, 0x0065, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0069, 0x0073], substring_i: 15, result: 2, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: 17, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x006F, 0x006E, 0x0073], substring_i: 17, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x006E, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x00E9, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0069, 0x0074], substring_i: 23, result: 2, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0049, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0061, 0x0049, 0x0065, 0x006E, 0x0074], substring_i: 26, result: 2, method: None },
    Among { s: &[0x00E8, 0x0072, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0065, 0x006E, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x006F, 0x006E, 0x0074], substring_i: -1, result: 2, method: None },
    Among { s: &[0x00E2, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x007A], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0065, 0x007A], substring_i: 32, result: 2, method: None },
    Among { s: &[0x0065, 0x0072, 0x0069, 0x0065, 0x007A], substring_i: 33, result: 2, method: None },
    Among { s: &[0x0061, 0x0073, 0x0073, 0x0069, 0x0065, 0x007A], substring_i: 33, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x007A], substring_i: 32, result: 2, method: None },
    Among { s: &[0x00E9], substring_i: -1, result: 2, method: None },
];

static A_7: [Among<FrenchStemmer>; 6] = [
    Among { s: &[0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0049, 0x00E8, 0x0072, 0x0065], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0069, 0x00E8, 0x0072, 0x0065], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0049, 0x0065, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x0065, 0x0072], substring_i: -1, result: 2, method: None },
];

static A_8: [Among<FrenchStemmer>; 5] = [
    Among { s: &[0x0065, 0x006C, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0069, 0x006C, 0x006C], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x006E, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006E, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0074], substring_i: -1, result: -1, method: None },
];

static G_V: [u16; 20] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 130, 103, 8, 5];
static G_KEEP_WITH_S: [u16; 17] = [1, 65, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128];

impl FrenchStemmer {
    fn r_prelude(&mut self) -> bool {
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                'golab1: loop {
                    let mut v_2: i32 = self.p.cursor;
                    'lab2: {
                        'lab3: {
                            let mut v_3: i32 = self.p.cursor;
                            'lab4: {
                                if !(self.p.in_grouping(&G_V, 97, 251)) {
                                    break 'lab4;
                                }
                                self.p.bra = self.p.cursor;
                                'lab5: {
                                    let mut v_4: i32 = self.p.cursor;
                                    'lab6: {
                                        if !(self.p.eq_s(&[0x0075])) {
                                            break 'lab6;
                                        }
                                        self.p.ket = self.p.cursor;
                                        if !(self.p.in_grouping(&G_V, 97, 251)) {
                                            break 'lab6;
                                        }
                                        self.p.slice_from(&[0x0055]);
                                        break 'lab5;
                                    }
                                    self.p.cursor = v_4;
                                    'lab7: {
                                        if !(self.p.eq_s(&[0x0069])) {
                                            break 'lab7;
                                        }
                                        self.p.ket = self.p.cursor;
                                        if !(self.p.in_grouping(&G_V, 97, 251)) {
                                            break 'lab7;
                                        }
                                        self.p.slice_from(&[0x0049]);
                                        break 'lab5;
                                    }
                                    self.p.cursor = v_4;
                                    if !(self.p.eq_s(&[0x0079])) {
                                        break 'lab4;
                                    }
                                    self.p.ket = self.p.cursor;
                                    self.p.slice_from(&[0x0059]);
                                }
                                break 'lab3;
                            }
                            self.p.cursor = v_3;
                            'lab8: {
                                self.p.bra = self.p.cursor;
                                if !(self.p.eq_s(&[0x00EB])) {
                                    break 'lab8;
                                }
                                self.p.ket = self.p.cursor;
                                self.p.slice_from(&[0x0048, 0x0065]);
                                break 'lab3;
                            }
                            self.p.cursor = v_3;
                            'lab9: {
                                self.p.bra = self.p.cursor;
                                if !(self.p.eq_s(&[0x00EF])) {
                                    break 'lab9;
                                }
                                self.p.ket = self.p.cursor;
                                self.p.slice_from(&[0x0048, 0x0069]);
                                break 'lab3;
                            }
                            self.p.cursor = v_3;
                            'lab10: {
                                self.p.bra = self.p.cursor;
                                if !(self.p.eq_s(&[0x0079])) {
                                    break 'lab10;
                                }
                                self.p.ket = self.p.cursor;
                                if !(self.p.in_grouping(&G_V, 97, 251)) {
                                    break 'lab10;
                                }
                                self.p.slice_from(&[0x0059]);
                                break 'lab3;
                            }
                            self.p.cursor = v_3;
                            if !(self.p.eq_s(&[0x0071])) {
                                break 'lab2;
                            }
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x0075])) {
                                break 'lab2;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.slice_from(&[0x0055]);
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
                    if !(self.p.in_grouping(&G_V, 97, 251)) {
                        break 'lab2;
                    }
                    if !(self.p.in_grouping(&G_V, 97, 251)) {
                        break 'lab2;
                    }
                    if self.p.cursor >= self.p.limit {
                        break 'lab2;
                    }
                    self.p.cursor += 1;
                    break 'lab1;
                }
                self.p.cursor = v_2;
                'lab3: {
                    if find_among(self, &A_0) == 0 {
                        break 'lab3;
                    }
                    break 'lab1;
                }
                self.p.cursor = v_2;
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
                'golab4: loop {
                    'lab5: {
                        if !(self.p.in_grouping(&G_V, 97, 251)) {
                            break 'lab5;
                        }
                        break 'golab4;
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
        let mut v_4: i32 = self.p.cursor;
        'lab6: {
            'golab7: loop {
                'lab8: {
                    if !(self.p.in_grouping(&G_V, 97, 251)) {
                        break 'lab8;
                    }
                    break 'golab7;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab6;
                }
                self.p.cursor += 1;
            }
            'golab9: loop {
                'lab10: {
                    if !(self.p.out_grouping(&G_V, 97, 251)) {
                        break 'lab10;
                    }
                    break 'golab9;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab6;
                }
                self.p.cursor += 1;
            }
            self.I_p1 = self.p.cursor;
            'golab11: loop {
                'lab12: {
                    if !(self.p.in_grouping(&G_V, 97, 251)) {
                        break 'lab12;
                    }
                    break 'golab11;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab6;
                }
                self.p.cursor += 1;
            }
            'golab13: loop {
                'lab14: {
                    if !(self.p.out_grouping(&G_V, 97, 251)) {
                        break 'lab14;
                    }
                    break 'golab13;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab6;
                }
                self.p.cursor += 1;
            }
            self.I_p2 = self.p.cursor;
        }
        self.p.cursor = v_4;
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
                            self.p.slice_from(&[0x0079]);
                            break 'sw2;
                        }
                        4 => {
                            self.p.slice_from(&[0x00EB]);
                            break 'sw2;
                        }
                        5 => {
                            self.p.slice_from(&[0x00EF]);
                            break 'sw2;
                        }
                        6 => {
                            self.p.slice_del();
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

    fn r_RV(&mut self) -> bool {
        return self.I_pV <= self.p.cursor;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_standard_suffix(&mut self) -> bool {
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
                    if !self.r_R2() {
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
                    let mut v_1: i32 = self.p.limit - self.p.cursor;
                    'lab0: {
                        self.p.ket = self.p.cursor;
                        if !(self.p.eq_s_b(&[0x0069, 0x0063])) {
                            self.p.cursor = self.p.limit - v_1;
                            break 'lab0;
                        }
                        self.p.bra = self.p.cursor;
                        'lab1: {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if !self.r_R2() {
                                    break 'lab2;
                                }
                                self.p.slice_del();
                                break 'lab1;
                            }
                            self.p.cursor = self.p.limit - v_2;
                            self.p.slice_from(&[0x0069, 0x0071, 0x0055]);
                        }
                    }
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
                    self.p.slice_from(&[0x0075]);
                    break 'sw1;
                }
                5 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x006E, 0x0074]);
                    break 'sw1;
                }
                6 => {
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_del();
                    let mut v_3: i32 = self.p.limit - self.p.cursor;
                    'lab3: {
                        self.p.ket = self.p.cursor;
                        among_var = find_among_b(self, &A_2);
                        if among_var == 0 {
                            self.p.cursor = self.p.limit - v_3;
                            break 'lab3;
                        }
                        self.p.bra = self.p.cursor;
                        'sw2: {
                            match among_var {
                                1 => {
                                    if !self.r_R2() {
                                        self.p.cursor = self.p.limit - v_3;
                                        break 'lab3;
                                    }
                                    self.p.slice_del();
                                    self.p.ket = self.p.cursor;
                                    if !(self.p.eq_s_b(&[0x0061, 0x0074])) {
                                        self.p.cursor = self.p.limit - v_3;
                                        break 'lab3;
                                    }
                                    self.p.bra = self.p.cursor;
                                    if !self.r_R2() {
                                        self.p.cursor = self.p.limit - v_3;
                                        break 'lab3;
                                    }
                                    self.p.slice_del();
                                    break 'sw2;
                                }
                                2 => {
                                    'lab4: {
                                        let mut v_4: i32 = self.p.limit - self.p.cursor;
                                        'lab5: {
                                            if !self.r_R2() {
                                                break 'lab5;
                                            }
                                            self.p.slice_del();
                                            break 'lab4;
                                        }
                                        self.p.cursor = self.p.limit - v_4;
                                        if !self.r_R1() {
                                            self.p.cursor = self.p.limit - v_3;
                                            break 'lab3;
                                        }
                                        self.p.slice_from(&[0x0065, 0x0075, 0x0078]);
                                    }
                                    break 'sw2;
                                }
                                3 => {
                                    if !self.r_R2() {
                                        self.p.cursor = self.p.limit - v_3;
                                        break 'lab3;
                                    }
                                    self.p.slice_del();
                                    break 'sw2;
                                }
                                4 => {
                                    if !self.r_RV() {
                                        self.p.cursor = self.p.limit - v_3;
                                        break 'lab3;
                                    }
                                    self.p.slice_from(&[0x0069]);
                                    break 'sw2;
                                }
                                _ => {}
                            }
                        }
                    }
                    break 'sw1;
                }
                7 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_del();
                    let mut v_5: i32 = self.p.limit - self.p.cursor;
                    'lab6: {
                        self.p.ket = self.p.cursor;
                        among_var = find_among_b(self, &A_3);
                        if among_var == 0 {
                            self.p.cursor = self.p.limit - v_5;
                            break 'lab6;
                        }
                        self.p.bra = self.p.cursor;
                        'sw3: {
                            match among_var {
                                1 => {
                                    'lab7: {
                                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                                        'lab8: {
                                            if !self.r_R2() {
                                                break 'lab8;
                                            }
                                            self.p.slice_del();
                                            break 'lab7;
                                        }
                                        self.p.cursor = self.p.limit - v_6;
                                        self.p.slice_from(&[0x0061, 0x0062, 0x006C]);
                                    }
                                    break 'sw3;
                                }
                                2 => {
                                    'lab9: {
                                        let mut v_7: i32 = self.p.limit - self.p.cursor;
                                        'lab10: {
                                            if !self.r_R2() {
                                                break 'lab10;
                                            }
                                            self.p.slice_del();
                                            break 'lab9;
                                        }
                                        self.p.cursor = self.p.limit - v_7;
                                        self.p.slice_from(&[0x0069, 0x0071, 0x0055]);
                                    }
                                    break 'sw3;
                                }
                                3 => {
                                    if !self.r_R2() {
                                        self.p.cursor = self.p.limit - v_5;
                                        break 'lab6;
                                    }
                                    self.p.slice_del();
                                    break 'sw3;
                                }
                                _ => {}
                            }
                        }
                    }
                    break 'sw1;
                }
                8 => {
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_del();
                    let mut v_8: i32 = self.p.limit - self.p.cursor;
                    'lab11: {
                        self.p.ket = self.p.cursor;
                        if !(self.p.eq_s_b(&[0x0061, 0x0074])) {
                            self.p.cursor = self.p.limit - v_8;
                            break 'lab11;
                        }
                        self.p.bra = self.p.cursor;
                        if !self.r_R2() {
                            self.p.cursor = self.p.limit - v_8;
                            break 'lab11;
                        }
                        self.p.slice_del();
                        self.p.ket = self.p.cursor;
                        if !(self.p.eq_s_b(&[0x0069, 0x0063])) {
                            self.p.cursor = self.p.limit - v_8;
                            break 'lab11;
                        }
                        self.p.bra = self.p.cursor;
                        'lab12: {
                            let mut v_9: i32 = self.p.limit - self.p.cursor;
                            'lab13: {
                                if !self.r_R2() {
                                    break 'lab13;
                                }
                                self.p.slice_del();
                                break 'lab12;
                            }
                            self.p.cursor = self.p.limit - v_9;
                            self.p.slice_from(&[0x0069, 0x0071, 0x0055]);
                        }
                    }
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0065, 0x0061, 0x0075]);
                    break 'sw1;
                }
                10 => {
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x006C]);
                    break 'sw1;
                }
                11 => {
                    'lab14: {
                        let mut v_10: i32 = self.p.limit - self.p.cursor;
                        'lab15: {
                            if !self.r_R2() {
                                break 'lab15;
                            }
                            self.p.slice_del();
                            break 'lab14;
                        }
                        self.p.cursor = self.p.limit - v_10;
                        if !self.r_R1() {
                            return false;
                        }
                        self.p.slice_from(&[0x0065, 0x0075, 0x0078]);
                    }
                    break 'sw1;
                }
                12 => {
                    if !self.r_R1() {
                        return false;
                    }
                    if !(self.p.out_grouping_b(&G_V, 97, 251)) {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                13 => {
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_from(&[0x0061, 0x006E, 0x0074]);
                    return false;
                }
                14 => {
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x006E, 0x0074]);
                    return false;
                }
                15 => {
                    let mut v_11: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.in_grouping_b(&G_V, 97, 251)) {
                        return false;
                    }
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.cursor = self.p.limit - v_11;
                    self.p.slice_del();
                    return false;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_i_verb_suffix(&mut self) -> bool {
        if self.p.cursor < self.I_pV {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_pV;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_5) == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        {
            let mut v_3: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !(self.p.eq_s_b(&[0x0048])) {
                    break 'lab0;
                }
                self.p.limit_backward = v_2;
                return false;
            }
            self.p.cursor = self.p.limit - v_3;
        }
        if !(self.p.out_grouping_b(&G_V, 97, 251)) {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.slice_del();
        self.p.limit_backward = v_2;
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
        among_var = find_among_b(self, &A_6);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if !self.r_R2() {
                        self.p.limit_backward = v_2;
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
                    self.p.slice_del();
                    let mut v_3: i32 = self.p.limit - self.p.cursor;
                    'lab0: {
                        self.p.ket = self.p.cursor;
                        if !(self.p.eq_s_b(&[0x0065])) {
                            self.p.cursor = self.p.limit - v_3;
                            break 'lab0;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.limit_backward = v_2;
        return true;
    }

    fn r_residual_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0073])) {
                self.p.cursor = self.p.limit - v_1;
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !(self.p.eq_s_b(&[0x0048, 0x0069])) {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_3;
                if !(self.p.out_grouping_b(&G_KEEP_WITH_S, 97, 232)) {
                    self.p.cursor = self.p.limit - v_1;
                    break 'lab0;
                }
            }
            self.p.cursor = self.p.limit - v_2;
            self.p.slice_del();
        }
        if self.p.cursor < self.I_pV {
            return false;
        }
        let mut v_5: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_pV;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_7);
        if among_var == 0 {
            self.p.limit_backward = v_5;
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    if !self.r_R2() {
                        self.p.limit_backward = v_5;
                        return false;
                    }
                    'lab3: {
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        'lab4: {
                            if !(self.p.eq_s_b(&[0x0073])) {
                                break 'lab4;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        if !(self.p.eq_s_b(&[0x0074])) {
                            self.p.limit_backward = v_5;
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0069]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.limit_backward = v_5;
        return true;
    }

    fn r_un_double(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        if find_among_b(self, &A_8) == 0 {
            return false;
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.ket = self.p.cursor;
        if self.p.cursor <= self.p.limit_backward {
            return false;
        }
        self.p.cursor -= 1;
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_un_accent(&mut self) -> bool {
        {
            let mut v_1: i32 = 1;
            'lp1: loop {
                'lab0: {
                    if !(self.p.out_grouping_b(&G_V, 97, 251)) {
                        break 'lab0;
                    }
                    v_1 -= 1;
                    continue 'lp1;
                }
                break 'lp1;
            }
            if v_1 > 0 {
                return false;
            }
        }
        self.p.ket = self.p.cursor;
        'lab1: {
            let mut v_3: i32 = self.p.limit - self.p.cursor;
            'lab2: {
                if !(self.p.eq_s_b(&[0x00E9])) {
                    break 'lab2;
                }
                break 'lab1;
            }
            self.p.cursor = self.p.limit - v_3;
            if !(self.p.eq_s_b(&[0x00E8])) {
                return false;
            }
        }
        self.p.bra = self.p.cursor;
        self.p.slice_from(&[0x0065]);
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        self.r_prelude();
        self.p.cursor = v_1;
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_4: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    let mut v_5: i32 = self.p.limit - self.p.cursor;
                    'lab3: {
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        'lab4: {
                            if !self.r_standard_suffix() {
                                break 'lab4;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        'lab5: {
                            if !self.r_i_verb_suffix() {
                                break 'lab5;
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        if !self.r_verb_suffix() {
                            break 'lab2;
                        }
                    }
                    self.p.cursor = self.p.limit - v_5;
                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                    'lab6: {
                        self.p.ket = self.p.cursor;
                        'lab7: {
                            let mut v_8: i32 = self.p.limit - self.p.cursor;
                            'lab8: {
                                if !(self.p.eq_s_b(&[0x0059])) {
                                    break 'lab8;
                                }
                                self.p.bra = self.p.cursor;
                                self.p.slice_from(&[0x0069]);
                                break 'lab7;
                            }
                            self.p.cursor = self.p.limit - v_8;
                            if !(self.p.eq_s_b(&[0x00E7])) {
                                self.p.cursor = self.p.limit - v_7;
                                break 'lab6;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_from(&[0x0063]);
                        }
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_4;
                if !self.r_residual_suffix() {
                    break 'lab0;
                }
            }
        }
        self.p.cursor = self.p.limit - v_3;
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        self.r_un_double();
        self.p.cursor = self.p.limit - v_9;
        let mut v_10: i32 = self.p.limit - self.p.cursor;
        self.r_un_accent();
        self.p.cursor = self.p.limit - v_10;
        self.p.cursor = self.p.limit_backward;
        let mut v_11: i32 = self.p.cursor;
        self.r_postlude();
        self.p.cursor = v_11;
        return true;
    }
}
