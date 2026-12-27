// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/TurkishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct TurkishStemmer {
    p: Program,
    B_continue_stemming_noun_suffixes: bool,
}

impl Stemmer for TurkishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = TurkishStemmer { p: Program::new(word), B_continue_stemming_noun_suffixes: false };
    s.stem();
    s.p.current
}

static A_0: [Among<TurkishStemmer>; 10] = [
    Among { s: &[0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x0069, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0069, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x0075, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0075, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x00FC, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x00FC, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x0131, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0131, 0x007A], substring_i: -1, result: -1, method: None },
];

static A_1: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006C, 0x0065, 0x0072, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0072, 0x0131], substring_i: -1, result: -1, method: None },
];

static A_2: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x006E, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x00FC], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0131], substring_i: -1, result: -1, method: None },
];

static A_3: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0069, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00FC, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0131, 0x006E], substring_i: -1, result: -1, method: None },
];

static A_4: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: -1, method: None },
];

static A_5: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006E, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_6: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0064, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_7: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006E, 0x0064, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0064, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_8: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0064, 0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0065, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0065, 0x006E], substring_i: -1, result: -1, method: None },
];

static A_9: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006E, 0x0064, 0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0064, 0x0065, 0x006E], substring_i: -1, result: -1, method: None },
];

static A_10: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006C, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006C, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_11: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x0063, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0063, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_12: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0069, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00FC, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0131, 0x006D], substring_i: -1, result: -1, method: None },
];

static A_13: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0073, 0x0069, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x00FC, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0131, 0x006E], substring_i: -1, result: -1, method: None },
];

static A_14: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0069, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00FC, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0131, 0x007A], substring_i: -1, result: -1, method: None },
];

static A_15: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0073, 0x0069, 0x006E, 0x0069, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0075, 0x006E, 0x0075, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x00FC, 0x006E, 0x00FC, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0131, 0x006E, 0x0131, 0x007A], substring_i: -1, result: -1, method: None },
];

static A_16: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x006C, 0x0061, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006C, 0x0065, 0x0072], substring_i: -1, result: -1, method: None },
];

static A_17: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x006E, 0x0069, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0075, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x00FC, 0x007A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0131, 0x007A], substring_i: -1, result: -1, method: None },
];

static A_18: [Among<TurkishStemmer>; 8] = [
    Among { s: &[0x0064, 0x0069, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0069, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x00FC, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00FC, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0131, 0x0072], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0131, 0x0072], substring_i: -1, result: -1, method: None },
];

static A_19: [Among<TurkishStemmer>; 2] = [
    Among { s: &[0x0063, 0x0061, 0x0073, 0x0131, 0x006E, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0063, 0x0065, 0x0073, 0x0069, 0x006E, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_20: [Among<TurkishStemmer>; 32] = [
    Among { s: &[0x0064, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0069, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0069, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x00FC, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00FC, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0131, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0131, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0069, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0069, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x00FC, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00FC, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0131, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0131, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0069, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0069, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x00FC, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00FC, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0131, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0131, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x00FC], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00FC], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0131], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0131], substring_i: -1, result: -1, method: None },
];

static A_21: [Among<TurkishStemmer>; 8] = [
    Among { s: &[0x0073, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0061, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0061, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006D], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0061, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0065, 0x006E], substring_i: -1, result: -1, method: None },
];

static A_22: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x006D, 0x0069, 0x015F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x0075, 0x015F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x00FC, 0x015F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x0131, 0x015F], substring_i: -1, result: -1, method: None },
];

static A_23: [Among<TurkishStemmer>; 4] = [
    Among { s: &[0x0062], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0063], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0064], substring_i: -1, result: 3, method: None },
    Among { s: &[0x011F], substring_i: -1, result: 4, method: None },
];

static G_VOWEL: [u16; 27] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 8, 0, 0, 0, 0, 0, 0, 1];
static G_U: [u16; 26] = [1, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 1];
static G_VOWEL1: [u16; 27] = [1, 64, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
static G_VOWEL2: [u16; 19] = [17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 130];
static G_VOWEL3: [u16; 27] = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
static G_VOWEL4: [u16; 1] = [17];
static G_VOWEL5: [u16; 1] = [65];
static G_VOWEL6: [u16; 1] = [65];

impl TurkishStemmer {
    fn r_check_vowel_harmony(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'golab0: loop {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'golab0;
            }
            self.p.cursor = self.p.limit - v_2;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
        }
        'lab2: {
            let mut v_3: i32 = self.p.limit - self.p.cursor;
            'lab3: {
                if !(self.p.eq_s_b(&[0x0061])) {
                    break 'lab3;
                }
                'golab4: loop {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    'lab5: {
                        if !(self.p.in_grouping_b(&G_VOWEL1, 97, 305)) {
                            break 'lab5;
                        }
                        self.p.cursor = self.p.limit - v_4;
                        break 'golab4;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab3;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab6: {
                if !(self.p.eq_s_b(&[0x0065])) {
                    break 'lab6;
                }
                'golab7: loop {
                    let mut v_5: i32 = self.p.limit - self.p.cursor;
                    'lab8: {
                        if !(self.p.in_grouping_b(&G_VOWEL2, 101, 252)) {
                            break 'lab8;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        break 'golab7;
                    }
                    self.p.cursor = self.p.limit - v_5;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab6;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab9: {
                if !(self.p.eq_s_b(&[0x0131])) {
                    break 'lab9;
                }
                'golab10: loop {
                    let mut v_6: i32 = self.p.limit - self.p.cursor;
                    'lab11: {
                        if !(self.p.in_grouping_b(&G_VOWEL3, 97, 305)) {
                            break 'lab11;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        break 'golab10;
                    }
                    self.p.cursor = self.p.limit - v_6;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab9;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab12: {
                if !(self.p.eq_s_b(&[0x0069])) {
                    break 'lab12;
                }
                'golab13: loop {
                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                    'lab14: {
                        if !(self.p.in_grouping_b(&G_VOWEL4, 101, 105)) {
                            break 'lab14;
                        }
                        self.p.cursor = self.p.limit - v_7;
                        break 'golab13;
                    }
                    self.p.cursor = self.p.limit - v_7;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab12;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab15: {
                if !(self.p.eq_s_b(&[0x006F])) {
                    break 'lab15;
                }
                'golab16: loop {
                    let mut v_8: i32 = self.p.limit - self.p.cursor;
                    'lab17: {
                        if !(self.p.in_grouping_b(&G_VOWEL5, 111, 117)) {
                            break 'lab17;
                        }
                        self.p.cursor = self.p.limit - v_8;
                        break 'golab16;
                    }
                    self.p.cursor = self.p.limit - v_8;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab15;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab18: {
                if !(self.p.eq_s_b(&[0x00F6])) {
                    break 'lab18;
                }
                'golab19: loop {
                    let mut v_9: i32 = self.p.limit - self.p.cursor;
                    'lab20: {
                        if !(self.p.in_grouping_b(&G_VOWEL6, 246, 252)) {
                            break 'lab20;
                        }
                        self.p.cursor = self.p.limit - v_9;
                        break 'golab19;
                    }
                    self.p.cursor = self.p.limit - v_9;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab18;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab21: {
                if !(self.p.eq_s_b(&[0x0075])) {
                    break 'lab21;
                }
                'golab22: loop {
                    let mut v_10: i32 = self.p.limit - self.p.cursor;
                    'lab23: {
                        if !(self.p.in_grouping_b(&G_VOWEL5, 111, 117)) {
                            break 'lab23;
                        }
                        self.p.cursor = self.p.limit - v_10;
                        break 'golab22;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    if self.p.cursor <= self.p.limit_backward {
                        break 'lab21;
                    }
                    self.p.cursor -= 1;
                }
                break 'lab2;
            }
            self.p.cursor = self.p.limit - v_3;
            if !(self.p.eq_s_b(&[0x00FC])) {
                return false;
            }
            'golab24: loop {
                let mut v_11: i32 = self.p.limit - self.p.cursor;
                'lab25: {
                    if !(self.p.in_grouping_b(&G_VOWEL6, 246, 252)) {
                        break 'lab25;
                    }
                    self.p.cursor = self.p.limit - v_11;
                    break 'golab24;
                }
                self.p.cursor = self.p.limit - v_11;
                if self.p.cursor <= self.p.limit_backward {
                    return false;
                }
                self.p.cursor -= 1;
            }
        }
        self.p.cursor = self.p.limit - v_1;
        return true;
    }

    fn r_mark_suffix_with_optional_n_consonant(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x006E])) {
                    break 'lab1;
                }
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.eq_s_b(&[0x006E])) {
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    return false;
                }
                self.p.cursor = self.p.limit - v_3;
            }
            let mut v_5: i32 = self.p.limit - self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
            if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                return false;
            }
            self.p.cursor = self.p.limit - v_5;
        }
        return true;
    }

    fn r_mark_suffix_with_optional_s_consonant(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x0073])) {
                    break 'lab1;
                }
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.eq_s_b(&[0x0073])) {
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    return false;
                }
                self.p.cursor = self.p.limit - v_3;
            }
            let mut v_5: i32 = self.p.limit - self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
            if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                return false;
            }
            self.p.cursor = self.p.limit - v_5;
        }
        return true;
    }

    fn r_mark_suffix_with_optional_y_consonant(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x0079])) {
                    break 'lab1;
                }
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.eq_s_b(&[0x0079])) {
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    return false;
                }
                self.p.cursor = self.p.limit - v_3;
            }
            let mut v_5: i32 = self.p.limit - self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
            if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                return false;
            }
            self.p.cursor = self.p.limit - v_5;
        }
        return true;
    }

    fn r_mark_suffix_with_optional_U_vowel(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.in_grouping_b(&G_U, 105, 305)) {
                    break 'lab1;
                }
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                if !(self.p.out_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    if !(self.p.in_grouping_b(&G_U, 105, 305)) {
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    return false;
                }
                self.p.cursor = self.p.limit - v_3;
            }
            let mut v_5: i32 = self.p.limit - self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
            if !(self.p.out_grouping_b(&G_VOWEL, 97, 305)) {
                return false;
            }
            self.p.cursor = self.p.limit - v_5;
        }
        return true;
    }

    fn r_mark_possessives(&mut self) -> bool {
        if find_among_b(self, &A_0) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_U_vowel() {
            return false;
        }
        return true;
    }

    fn r_mark_sU(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if !(self.p.in_grouping_b(&G_U, 105, 305)) {
            return false;
        }
        if !self.r_mark_suffix_with_optional_s_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_lArI(&mut self) -> bool {
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_yU(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if !(self.p.in_grouping_b(&G_U, 105, 305)) {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_nU(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_2) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_nUn(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_3) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_n_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_yA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_4) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_nA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_5) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_DA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_6) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_ndA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_7) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_DAn(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_8) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_ndAn(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_9) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_ylA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_10) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_ki(&mut self) -> bool {
        if !(self.p.eq_s_b(&[0x006B, 0x0069])) {
            return false;
        }
        return true;
    }

    fn r_mark_ncA(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_11) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_n_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_yUm(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_12) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_sUn(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_13) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_yUz(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_14) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_sUnUz(&mut self) -> bool {
        if find_among_b(self, &A_15) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_lAr(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_16) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_nUz(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_17) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_DUr(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_18) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_cAsInA(&mut self) -> bool {
        if find_among_b(self, &A_19) == 0 {
            return false;
        }
        return true;
    }

    fn r_mark_yDU(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_20) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_ysA(&mut self) -> bool {
        if find_among_b(self, &A_21) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_ymUs_(&mut self) -> bool {
        if !self.r_check_vowel_harmony() {
            return false;
        }
        if find_among_b(self, &A_22) == 0 {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_mark_yken(&mut self) -> bool {
        if !(self.p.eq_s_b(&[0x006B, 0x0065, 0x006E])) {
            return false;
        }
        if !self.r_mark_suffix_with_optional_y_consonant() {
            return false;
        }
        return true;
    }

    fn r_stem_nominal_verb_suffixes(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        self.B_continue_stemming_noun_suffixes = true;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                'lab2: {
                    let mut v_2: i32 = self.p.limit - self.p.cursor;
                    'lab3: {
                        if !self.r_mark_ymUs_() {
                            break 'lab3;
                        }
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_2;
                    'lab4: {
                        if !self.r_mark_yDU() {
                            break 'lab4;
                        }
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_2;
                    'lab5: {
                        if !self.r_mark_ysA() {
                            break 'lab5;
                        }
                        break 'lab2;
                    }
                    self.p.cursor = self.p.limit - v_2;
                    if !self.r_mark_yken() {
                        break 'lab1;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab6: {
                if !self.r_mark_cAsInA() {
                    break 'lab6;
                }
                'lab7: {
                    let mut v_3: i32 = self.p.limit - self.p.cursor;
                    'lab8: {
                        if !self.r_mark_sUnUz() {
                            break 'lab8;
                        }
                        break 'lab7;
                    }
                    self.p.cursor = self.p.limit - v_3;
                    'lab9: {
                        if !self.r_mark_lAr() {
                            break 'lab9;
                        }
                        break 'lab7;
                    }
                    self.p.cursor = self.p.limit - v_3;
                    'lab10: {
                        if !self.r_mark_yUm() {
                            break 'lab10;
                        }
                        break 'lab7;
                    }
                    self.p.cursor = self.p.limit - v_3;
                    'lab11: {
                        if !self.r_mark_sUn() {
                            break 'lab11;
                        }
                        break 'lab7;
                    }
                    self.p.cursor = self.p.limit - v_3;
                    'lab12: {
                        if !self.r_mark_yUz() {
                            break 'lab12;
                        }
                        break 'lab7;
                    }
                    self.p.cursor = self.p.limit - v_3;
                }
                if !self.r_mark_ymUs_() {
                    break 'lab6;
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab13: {
                if !self.r_mark_lAr() {
                    break 'lab13;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_4: i32 = self.p.limit - self.p.cursor;
                'lab14: {
                    self.p.ket = self.p.cursor;
                    'lab15: {
                        let mut v_5: i32 = self.p.limit - self.p.cursor;
                        'lab16: {
                            if !self.r_mark_DUr() {
                                break 'lab16;
                            }
                            break 'lab15;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        'lab17: {
                            if !self.r_mark_yDU() {
                                break 'lab17;
                            }
                            break 'lab15;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        'lab18: {
                            if !self.r_mark_ysA() {
                                break 'lab18;
                            }
                            break 'lab15;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        if !self.r_mark_ymUs_() {
                            self.p.cursor = self.p.limit - v_4;
                            break 'lab14;
                        }
                    }
                }
                self.B_continue_stemming_noun_suffixes = false;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab19: {
                if !self.r_mark_nUz() {
                    break 'lab19;
                }
                'lab20: {
                    let mut v_6: i32 = self.p.limit - self.p.cursor;
                    'lab21: {
                        if !self.r_mark_yDU() {
                            break 'lab21;
                        }
                        break 'lab20;
                    }
                    self.p.cursor = self.p.limit - v_6;
                    if !self.r_mark_ysA() {
                        break 'lab19;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab22: {
                'lab23: {
                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                    'lab24: {
                        if !self.r_mark_sUnUz() {
                            break 'lab24;
                        }
                        break 'lab23;
                    }
                    self.p.cursor = self.p.limit - v_7;
                    'lab25: {
                        if !self.r_mark_yUz() {
                            break 'lab25;
                        }
                        break 'lab23;
                    }
                    self.p.cursor = self.p.limit - v_7;
                    'lab26: {
                        if !self.r_mark_sUn() {
                            break 'lab26;
                        }
                        break 'lab23;
                    }
                    self.p.cursor = self.p.limit - v_7;
                    if !self.r_mark_yUm() {
                        break 'lab22;
                    }
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_8: i32 = self.p.limit - self.p.cursor;
                'lab27: {
                    self.p.ket = self.p.cursor;
                    if !self.r_mark_ymUs_() {
                        self.p.cursor = self.p.limit - v_8;
                        break 'lab27;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            if !self.r_mark_DUr() {
                return false;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            let mut v_9: i32 = self.p.limit - self.p.cursor;
            'lab28: {
                self.p.ket = self.p.cursor;
                'lab29: {
                    let mut v_10: i32 = self.p.limit - self.p.cursor;
                    'lab30: {
                        if !self.r_mark_sUnUz() {
                            break 'lab30;
                        }
                        break 'lab29;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    'lab31: {
                        if !self.r_mark_lAr() {
                            break 'lab31;
                        }
                        break 'lab29;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    'lab32: {
                        if !self.r_mark_yUm() {
                            break 'lab32;
                        }
                        break 'lab29;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    'lab33: {
                        if !self.r_mark_sUn() {
                            break 'lab33;
                        }
                        break 'lab29;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    'lab34: {
                        if !self.r_mark_yUz() {
                            break 'lab34;
                        }
                        break 'lab29;
                    }
                    self.p.cursor = self.p.limit - v_10;
                }
                if !self.r_mark_ymUs_() {
                    self.p.cursor = self.p.limit - v_9;
                    break 'lab28;
                }
            }
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_stem_suffix_chain_before_ki(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if !self.r_mark_ki() {
            return false;
        }
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !self.r_mark_DA() {
                    break 'lab1;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    self.p.ket = self.p.cursor;
                    'lab3: {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab4: {
                            if !self.r_mark_lAr() {
                                break 'lab4;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_4: i32 = self.p.limit - self.p.cursor;
                            'lab5: {
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_4;
                                    break 'lab5;
                                }
                            }
                            break 'lab3;
                        }
                        self.p.cursor = self.p.limit - v_3;
                        if !self.r_mark_possessives() {
                            self.p.cursor = self.p.limit - v_2;
                            break 'lab2;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        let mut v_5: i32 = self.p.limit - self.p.cursor;
                        'lab6: {
                            self.p.ket = self.p.cursor;
                            if !self.r_mark_lAr() {
                                self.p.cursor = self.p.limit - v_5;
                                break 'lab6;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            if !self.r_stem_suffix_chain_before_ki() {
                                self.p.cursor = self.p.limit - v_5;
                                break 'lab6;
                            }
                        }
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab7: {
                if !self.r_mark_nUn() {
                    break 'lab7;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_6: i32 = self.p.limit - self.p.cursor;
                'lab8: {
                    self.p.ket = self.p.cursor;
                    'lab9: {
                        let mut v_7: i32 = self.p.limit - self.p.cursor;
                        'lab10: {
                            if !self.r_mark_lArI() {
                                break 'lab10;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            break 'lab9;
                        }
                        self.p.cursor = self.p.limit - v_7;
                        'lab11: {
                            self.p.ket = self.p.cursor;
                            'lab12: {
                                let mut v_8: i32 = self.p.limit - self.p.cursor;
                                'lab13: {
                                    if !self.r_mark_possessives() {
                                        break 'lab13;
                                    }
                                    break 'lab12;
                                }
                                self.p.cursor = self.p.limit - v_8;
                                if !self.r_mark_sU() {
                                    break 'lab11;
                                }
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_9: i32 = self.p.limit - self.p.cursor;
                            'lab14: {
                                self.p.ket = self.p.cursor;
                                if !self.r_mark_lAr() {
                                    self.p.cursor = self.p.limit - v_9;
                                    break 'lab14;
                                }
                                self.p.bra = self.p.cursor;
                                self.p.slice_del();
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_9;
                                    break 'lab14;
                                }
                            }
                            break 'lab9;
                        }
                        self.p.cursor = self.p.limit - v_7;
                        if !self.r_stem_suffix_chain_before_ki() {
                            self.p.cursor = self.p.limit - v_6;
                            break 'lab8;
                        }
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            if !self.r_mark_ndA() {
                return false;
            }
            'lab15: {
                let mut v_10: i32 = self.p.limit - self.p.cursor;
                'lab16: {
                    if !self.r_mark_lArI() {
                        break 'lab16;
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_del();
                    break 'lab15;
                }
                self.p.cursor = self.p.limit - v_10;
                'lab17: {
                    if !self.r_mark_sU() {
                        break 'lab17;
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_del();
                    let mut v_11: i32 = self.p.limit - self.p.cursor;
                    'lab18: {
                        self.p.ket = self.p.cursor;
                        if !self.r_mark_lAr() {
                            self.p.cursor = self.p.limit - v_11;
                            break 'lab18;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        if !self.r_stem_suffix_chain_before_ki() {
                            self.p.cursor = self.p.limit - v_11;
                            break 'lab18;
                        }
                    }
                    break 'lab15;
                }
                self.p.cursor = self.p.limit - v_10;
                if !self.r_stem_suffix_chain_before_ki() {
                    return false;
                }
            }
        }
        return true;
    }

    fn r_stem_noun_suffixes(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                if !self.r_mark_lAr() {
                    break 'lab1;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !self.r_stem_suffix_chain_before_ki() {
                        self.p.cursor = self.p.limit - v_2;
                        break 'lab2;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab3: {
                self.p.ket = self.p.cursor;
                if !self.r_mark_ncA() {
                    break 'lab3;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab4: {
                    'lab5: {
                        let mut v_4: i32 = self.p.limit - self.p.cursor;
                        'lab6: {
                            self.p.ket = self.p.cursor;
                            if !self.r_mark_lArI() {
                                break 'lab6;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            break 'lab5;
                        }
                        self.p.cursor = self.p.limit - v_4;
                        'lab7: {
                            self.p.ket = self.p.cursor;
                            'lab8: {
                                let mut v_5: i32 = self.p.limit - self.p.cursor;
                                'lab9: {
                                    if !self.r_mark_possessives() {
                                        break 'lab9;
                                    }
                                    break 'lab8;
                                }
                                self.p.cursor = self.p.limit - v_5;
                                if !self.r_mark_sU() {
                                    break 'lab7;
                                }
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_6: i32 = self.p.limit - self.p.cursor;
                            'lab10: {
                                self.p.ket = self.p.cursor;
                                if !self.r_mark_lAr() {
                                    self.p.cursor = self.p.limit - v_6;
                                    break 'lab10;
                                }
                                self.p.bra = self.p.cursor;
                                self.p.slice_del();
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_6;
                                    break 'lab10;
                                }
                            }
                            break 'lab5;
                        }
                        self.p.cursor = self.p.limit - v_4;
                        self.p.ket = self.p.cursor;
                        if !self.r_mark_lAr() {
                            self.p.cursor = self.p.limit - v_3;
                            break 'lab4;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        if !self.r_stem_suffix_chain_before_ki() {
                            self.p.cursor = self.p.limit - v_3;
                            break 'lab4;
                        }
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab11: {
                self.p.ket = self.p.cursor;
                'lab12: {
                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                    'lab13: {
                        if !self.r_mark_ndA() {
                            break 'lab13;
                        }
                        break 'lab12;
                    }
                    self.p.cursor = self.p.limit - v_7;
                    if !self.r_mark_nA() {
                        break 'lab11;
                    }
                }
                'lab14: {
                    let mut v_8: i32 = self.p.limit - self.p.cursor;
                    'lab15: {
                        if !self.r_mark_lArI() {
                            break 'lab15;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        break 'lab14;
                    }
                    self.p.cursor = self.p.limit - v_8;
                    'lab16: {
                        if !self.r_mark_sU() {
                            break 'lab16;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        let mut v_9: i32 = self.p.limit - self.p.cursor;
                        'lab17: {
                            self.p.ket = self.p.cursor;
                            if !self.r_mark_lAr() {
                                self.p.cursor = self.p.limit - v_9;
                                break 'lab17;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            if !self.r_stem_suffix_chain_before_ki() {
                                self.p.cursor = self.p.limit - v_9;
                                break 'lab17;
                            }
                        }
                        break 'lab14;
                    }
                    self.p.cursor = self.p.limit - v_8;
                    if !self.r_stem_suffix_chain_before_ki() {
                        break 'lab11;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab18: {
                self.p.ket = self.p.cursor;
                'lab19: {
                    let mut v_10: i32 = self.p.limit - self.p.cursor;
                    'lab20: {
                        if !self.r_mark_ndAn() {
                            break 'lab20;
                        }
                        break 'lab19;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    if !self.r_mark_nU() {
                        break 'lab18;
                    }
                }
                'lab21: {
                    let mut v_11: i32 = self.p.limit - self.p.cursor;
                    'lab22: {
                        if !self.r_mark_sU() {
                            break 'lab22;
                        }
                        self.p.bra = self.p.cursor;
                        self.p.slice_del();
                        let mut v_12: i32 = self.p.limit - self.p.cursor;
                        'lab23: {
                            self.p.ket = self.p.cursor;
                            if !self.r_mark_lAr() {
                                self.p.cursor = self.p.limit - v_12;
                                break 'lab23;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            if !self.r_stem_suffix_chain_before_ki() {
                                self.p.cursor = self.p.limit - v_12;
                                break 'lab23;
                            }
                        }
                        break 'lab21;
                    }
                    self.p.cursor = self.p.limit - v_11;
                    if !self.r_mark_lArI() {
                        break 'lab18;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab24: {
                self.p.ket = self.p.cursor;
                if !self.r_mark_DAn() {
                    break 'lab24;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_13: i32 = self.p.limit - self.p.cursor;
                'lab25: {
                    self.p.ket = self.p.cursor;
                    'lab26: {
                        let mut v_14: i32 = self.p.limit - self.p.cursor;
                        'lab27: {
                            if !self.r_mark_possessives() {
                                break 'lab27;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_15: i32 = self.p.limit - self.p.cursor;
                            'lab28: {
                                self.p.ket = self.p.cursor;
                                if !self.r_mark_lAr() {
                                    self.p.cursor = self.p.limit - v_15;
                                    break 'lab28;
                                }
                                self.p.bra = self.p.cursor;
                                self.p.slice_del();
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_15;
                                    break 'lab28;
                                }
                            }
                            break 'lab26;
                        }
                        self.p.cursor = self.p.limit - v_14;
                        'lab29: {
                            if !self.r_mark_lAr() {
                                break 'lab29;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_16: i32 = self.p.limit - self.p.cursor;
                            'lab30: {
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_16;
                                    break 'lab30;
                                }
                            }
                            break 'lab26;
                        }
                        self.p.cursor = self.p.limit - v_14;
                        if !self.r_stem_suffix_chain_before_ki() {
                            self.p.cursor = self.p.limit - v_13;
                            break 'lab25;
                        }
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab31: {
                self.p.ket = self.p.cursor;
                'lab32: {
                    let mut v_17: i32 = self.p.limit - self.p.cursor;
                    'lab33: {
                        if !self.r_mark_nUn() {
                            break 'lab33;
                        }
                        break 'lab32;
                    }
                    self.p.cursor = self.p.limit - v_17;
                    if !self.r_mark_ylA() {
                        break 'lab31;
                    }
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_18: i32 = self.p.limit - self.p.cursor;
                'lab34: {
                    'lab35: {
                        let mut v_19: i32 = self.p.limit - self.p.cursor;
                        'lab36: {
                            self.p.ket = self.p.cursor;
                            if !self.r_mark_lAr() {
                                break 'lab36;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            if !self.r_stem_suffix_chain_before_ki() {
                                break 'lab36;
                            }
                            break 'lab35;
                        }
                        self.p.cursor = self.p.limit - v_19;
                        'lab37: {
                            self.p.ket = self.p.cursor;
                            'lab38: {
                                let mut v_20: i32 = self.p.limit - self.p.cursor;
                                'lab39: {
                                    if !self.r_mark_possessives() {
                                        break 'lab39;
                                    }
                                    break 'lab38;
                                }
                                self.p.cursor = self.p.limit - v_20;
                                if !self.r_mark_sU() {
                                    break 'lab37;
                                }
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_21: i32 = self.p.limit - self.p.cursor;
                            'lab40: {
                                self.p.ket = self.p.cursor;
                                if !self.r_mark_lAr() {
                                    self.p.cursor = self.p.limit - v_21;
                                    break 'lab40;
                                }
                                self.p.bra = self.p.cursor;
                                self.p.slice_del();
                                if !self.r_stem_suffix_chain_before_ki() {
                                    self.p.cursor = self.p.limit - v_21;
                                    break 'lab40;
                                }
                            }
                            break 'lab35;
                        }
                        self.p.cursor = self.p.limit - v_19;
                        if !self.r_stem_suffix_chain_before_ki() {
                            self.p.cursor = self.p.limit - v_18;
                            break 'lab34;
                        }
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab41: {
                self.p.ket = self.p.cursor;
                if !self.r_mark_lArI() {
                    break 'lab41;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab42: {
                if !self.r_stem_suffix_chain_before_ki() {
                    break 'lab42;
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            'lab43: {
                self.p.ket = self.p.cursor;
                'lab44: {
                    let mut v_22: i32 = self.p.limit - self.p.cursor;
                    'lab45: {
                        if !self.r_mark_DA() {
                            break 'lab45;
                        }
                        break 'lab44;
                    }
                    self.p.cursor = self.p.limit - v_22;
                    'lab46: {
                        if !self.r_mark_yU() {
                            break 'lab46;
                        }
                        break 'lab44;
                    }
                    self.p.cursor = self.p.limit - v_22;
                    if !self.r_mark_yA() {
                        break 'lab43;
                    }
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                let mut v_23: i32 = self.p.limit - self.p.cursor;
                'lab47: {
                    self.p.ket = self.p.cursor;
                    'lab48: {
                        let mut v_24: i32 = self.p.limit - self.p.cursor;
                        'lab49: {
                            if !self.r_mark_possessives() {
                                break 'lab49;
                            }
                            self.p.bra = self.p.cursor;
                            self.p.slice_del();
                            let mut v_25: i32 = self.p.limit - self.p.cursor;
                            'lab50: {
                                self.p.ket = self.p.cursor;
                                if !self.r_mark_lAr() {
                                    self.p.cursor = self.p.limit - v_25;
                                    break 'lab50;
                                }
                            }
                            break 'lab48;
                        }
                        self.p.cursor = self.p.limit - v_24;
                        if !self.r_mark_lAr() {
                            self.p.cursor = self.p.limit - v_23;
                            break 'lab47;
                        }
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_del();
                    self.p.ket = self.p.cursor;
                    if !self.r_stem_suffix_chain_before_ki() {
                        self.p.cursor = self.p.limit - v_23;
                        break 'lab47;
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            'lab51: {
                let mut v_26: i32 = self.p.limit - self.p.cursor;
                'lab52: {
                    if !self.r_mark_possessives() {
                        break 'lab52;
                    }
                    break 'lab51;
                }
                self.p.cursor = self.p.limit - v_26;
                if !self.r_mark_sU() {
                    return false;
                }
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            let mut v_27: i32 = self.p.limit - self.p.cursor;
            'lab53: {
                self.p.ket = self.p.cursor;
                if !self.r_mark_lAr() {
                    self.p.cursor = self.p.limit - v_27;
                    break 'lab53;
                }
                self.p.bra = self.p.cursor;
                self.p.slice_del();
                if !self.r_stem_suffix_chain_before_ki() {
                    self.p.cursor = self.p.limit - v_27;
                    break 'lab53;
                }
            }
        }
        return true;
    }

    fn r_post_process_last_consonants(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_23);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0070]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x00E7]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0074]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x006B]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_append_U_to_stems_ending_with_d_or_g(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        self.p.bra = self.p.cursor;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x0064])) {
                    break 'lab1;
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            if !(self.p.eq_s_b(&[0x0067])) {
                return false;
            }
        }
        'golab2: loop {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab3: {
                if !(self.p.in_grouping_b(&G_VOWEL, 97, 305)) {
                    break 'lab3;
                }
                self.p.cursor = self.p.limit - v_2;
                break 'golab2;
            }
            self.p.cursor = self.p.limit - v_2;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
        }
        'lab4: {
            let mut v_3: i32 = self.p.limit - self.p.cursor;
            'lab5: {
                'lab6: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    'lab7: {
                        if !(self.p.eq_s_b(&[0x0061])) {
                            break 'lab7;
                        }
                        break 'lab6;
                    }
                    self.p.cursor = self.p.limit - v_4;
                    if !(self.p.eq_s_b(&[0x0131])) {
                        break 'lab5;
                    }
                }
                self.p.slice_from(&[0x0131]);
                break 'lab4;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab8: {
                'lab9: {
                    let mut v_5: i32 = self.p.limit - self.p.cursor;
                    'lab10: {
                        if !(self.p.eq_s_b(&[0x0065])) {
                            break 'lab10;
                        }
                        break 'lab9;
                    }
                    self.p.cursor = self.p.limit - v_5;
                    if !(self.p.eq_s_b(&[0x0069])) {
                        break 'lab8;
                    }
                }
                self.p.slice_from(&[0x0069]);
                break 'lab4;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab11: {
                'lab12: {
                    let mut v_6: i32 = self.p.limit - self.p.cursor;
                    'lab13: {
                        if !(self.p.eq_s_b(&[0x006F])) {
                            break 'lab13;
                        }
                        break 'lab12;
                    }
                    self.p.cursor = self.p.limit - v_6;
                    if !(self.p.eq_s_b(&[0x0075])) {
                        break 'lab11;
                    }
                }
                self.p.slice_from(&[0x0075]);
                break 'lab4;
            }
            self.p.cursor = self.p.limit - v_3;
            'lab14: {
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                'lab15: {
                    if !(self.p.eq_s_b(&[0x00F6])) {
                        break 'lab15;
                    }
                    break 'lab14;
                }
                self.p.cursor = self.p.limit - v_7;
                if !(self.p.eq_s_b(&[0x00FC])) {
                    return false;
                }
            }
            self.p.slice_from(&[0x00FC]);
        }
        return true;
    }

    fn r_is_reserved_word(&mut self) -> bool {
        if !(self.p.eq_s_b(&[0x0061, 0x0064])) {
            return false;
        }
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            if !(self.p.eq_s_b(&[0x0073, 0x006F, 0x0079])) {
                self.p.cursor = self.p.limit - v_1;
                break 'lab0;
            }
        }
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        return true;
    }

    fn r_more_than_one_syllable_word(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        let mut v_2: i32 = 2;
        'for1: while v_2 > 0 {
            'golab0: loop {
                'lab1: {
                    if !(self.p.in_grouping(&G_VOWEL, 97, 305)) {
                        break 'lab1;
                    }
                    break 'golab0;
                }
                if self.p.cursor >= self.p.limit {
                    return false;
                }
                self.p.cursor += 1;
            }
            v_2 -= 1;
        }
        self.p.cursor = v_1;
        return true;
    }

    fn r_postlude(&mut self) -> bool {
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !self.r_is_reserved_word() {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = self.p.limit - v_1;
        }
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_append_U_to_stems_ending_with_d_or_g();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_post_process_last_consonants();
        self.p.cursor = self.p.limit - v_3;
        self.p.cursor = self.p.limit_backward;
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        if !self.r_more_than_one_syllable_word() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        self.r_stem_nominal_verb_suffixes();
        self.p.cursor = self.p.limit - v_1;
        if !(self.B_continue_stemming_noun_suffixes) {
            return false;
        }
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_stem_noun_suffixes();
        self.p.cursor = self.p.limit - v_2;
        self.p.cursor = self.p.limit_backward;
        if !self.r_postlude() {
            return false;
        }
        return true;
    }
}
