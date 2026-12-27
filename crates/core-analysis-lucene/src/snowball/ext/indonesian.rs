// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/IndonesianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct IndonesianStemmer {
    p: Program,
    I_prefix: i32,
    I_measure: i32,
}

impl Stemmer for IndonesianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = IndonesianStemmer { p: Program::new(word), I_prefix: 0, I_measure: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<IndonesianStemmer>; 3] = [
    Among { s: &[0x006B, 0x0061, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0061, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x0075, 0x006E], substring_i: -1, result: 1, method: None },
];

static A_1: [Among<IndonesianStemmer>; 3] = [
    Among { s: &[0x006E, 0x0079, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0075], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0075], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<IndonesianStemmer>; 3] = [
    Among { s: &[0x0069], substring_i: -1, result: 1, method: Some(IndonesianStemmer::r_SUFFIX_I_OK as fn(&mut IndonesianStemmer) -> bool) },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: 1, method: Some(IndonesianStemmer::r_SUFFIX_AN_OK as fn(&mut IndonesianStemmer) -> bool) },
    Among { s: &[0x006B, 0x0061, 0x006E], substring_i: 1, result: 1, method: Some(IndonesianStemmer::r_SUFFIX_KAN_OK as fn(&mut IndonesianStemmer) -> bool) },
];

static A_3: [Among<IndonesianStemmer>; 12] = [
    Among { s: &[0x0064, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006D, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006D], substring_i: 2, result: 5, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E], substring_i: 2, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0067], substring_i: 4, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0079], substring_i: 4, result: 3, method: Some(IndonesianStemmer::r_VOWEL as fn(&mut IndonesianStemmer) -> bool) },
    Among { s: &[0x0070, 0x0065, 0x006D], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0070, 0x0065, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0070, 0x0065, 0x006E, 0x0067], substring_i: 8, result: 2, method: None },
    Among { s: &[0x0070, 0x0065, 0x006E, 0x0079], substring_i: 8, result: 4, method: Some(IndonesianStemmer::r_VOWEL as fn(&mut IndonesianStemmer) -> bool) },
    Among { s: &[0x0074, 0x0065, 0x0072], substring_i: -1, result: 1, method: None },
];

static A_4: [Among<IndonesianStemmer>; 6] = [
    Among { s: &[0x0062, 0x0065], substring_i: -1, result: 3, method: Some(IndonesianStemmer::r_KER as fn(&mut IndonesianStemmer) -> bool) },
    Among { s: &[0x0062, 0x0065, 0x006C, 0x0061, 0x006A, 0x0061, 0x0072], substring_i: 0, result: 4, method: None },
    Among { s: &[0x0062, 0x0065, 0x0072], substring_i: 0, result: 3, method: None },
    Among { s: &[0x0070, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x0065, 0x006C, 0x0061, 0x006A, 0x0061, 0x0072], substring_i: 3, result: 2, method: None },
    Among { s: &[0x0070, 0x0065, 0x0072], substring_i: 3, result: 1, method: None },
];

static G_VOWEL: [u16; 3] = [17, 65, 16];

impl IndonesianStemmer {
    fn r_remove_particle(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_0) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.I_measure -= 1;
        return true;
    }

    fn r_remove_possessive_pronoun(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.I_measure -= 1;
        return true;
    }

    fn r_SUFFIX_KAN_OK(&mut self) -> bool {
        if self.I_prefix == 3 {
            return false;
        }
        if self.I_prefix == 2 {
            return false;
        }
        return true;
    }

    fn r_SUFFIX_AN_OK(&mut self) -> bool {
        return self.I_prefix != 1;
    }

    fn r_SUFFIX_I_OK(&mut self) -> bool {
        if self.I_prefix > 2 {
            return false;
        }
        {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !(self.p.eq_s_b(&[0x0073])) {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = self.p.limit - v_1;
        }
        return true;
    }

    fn r_remove_suffix(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_2) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.I_measure -= 1;
        return true;
    }

    fn r_VOWEL(&mut self) -> bool {
        if !(self.p.in_grouping(&G_VOWEL, 97, 117)) {
            return false;
        }
        return true;
    }

    fn r_KER(&mut self) -> bool {
        if !(self.p.out_grouping(&G_VOWEL, 97, 117)) {
            return false;
        }
        if !(self.p.eq_s(&[0x0065, 0x0072])) {
            return false;
        }
        return true;
    }

    fn r_remove_first_order_prefix(&mut self) -> bool {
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
                    self.p.slice_del();
                    self.I_prefix = 1;
                    self.I_measure -= 1;
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    self.I_prefix = 3;
                    self.I_measure -= 1;
                    break 'sw1;
                }
                3 => {
                    self.I_prefix = 1;
                    self.p.slice_from(&[0x0073]);
                    self.I_measure -= 1;
                    break 'sw1;
                }
                4 => {
                    self.I_prefix = 3;
                    self.p.slice_from(&[0x0073]);
                    self.I_measure -= 1;
                    break 'sw1;
                }
                5 => {
                    self.I_prefix = 1;
                    self.I_measure -= 1;
                    'lab0: {
                        let mut v_1: i32 = self.p.cursor;
                        'lab1: {
                            let mut v_2: i32 = self.p.cursor;
                            if !(self.p.in_grouping(&G_VOWEL, 97, 117)) {
                                break 'lab1;
                            }
                            self.p.cursor = v_2;
                            self.p.slice_from(&[0x0070]);
                            break 'lab0;
                        }
                        self.p.cursor = v_1;
                        self.p.slice_del();
                    }
                    break 'sw1;
                }
                6 => {
                    self.I_prefix = 3;
                    self.I_measure -= 1;
                    'lab2: {
                        let mut v_3: i32 = self.p.cursor;
                        'lab3: {
                            let mut v_4: i32 = self.p.cursor;
                            if !(self.p.in_grouping(&G_VOWEL, 97, 117)) {
                                break 'lab3;
                            }
                            self.p.cursor = v_4;
                            self.p.slice_from(&[0x0070]);
                            break 'lab2;
                        }
                        self.p.cursor = v_3;
                        self.p.slice_del();
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_remove_second_order_prefix(&mut self) -> bool {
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
                    self.p.slice_del();
                    self.I_prefix = 2;
                    self.I_measure -= 1;
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0061, 0x006A, 0x0061, 0x0072]);
                    self.I_measure -= 1;
                    break 'sw1;
                }
                3 => {
                    self.p.slice_del();
                    self.I_prefix = 4;
                    self.I_measure -= 1;
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0061, 0x006A, 0x0061, 0x0072]);
                    self.I_prefix = 4;
                    self.I_measure -= 1;
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.I_measure = 0;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'golab2: loop {
                        'lab3: {
                            if !(self.p.in_grouping(&G_VOWEL, 97, 117)) {
                                break 'lab3;
                            }
                            break 'golab2;
                        }
                        if self.p.cursor >= self.p.limit {
                            break 'lab1;
                        }
                        self.p.cursor += 1;
                    }
                    self.I_measure += 1;
                    continue 'lp1;
                }
                self.p.cursor = v_2;
                break 'lp1;
            }
        }
        self.p.cursor = v_1;
        if self.I_measure <= 2 {
            return false;
        }
        self.I_prefix = 0;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_remove_particle();
        self.p.cursor = self.p.limit - v_4;
        if self.I_measure <= 2 {
            return false;
        }
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_remove_possessive_pronoun();
        self.p.cursor = self.p.limit - v_5;
        self.p.cursor = self.p.limit_backward;
        if self.I_measure <= 2 {
            return false;
        }
        'lab4: {
            let mut v_6: i32 = self.p.cursor;
            'lab5: {
                let mut v_7: i32 = self.p.cursor;
                if !self.r_remove_first_order_prefix() {
                    break 'lab5;
                }
                let mut v_8: i32 = self.p.cursor;
                'lab6: {
                    let mut v_9: i32 = self.p.cursor;
                    if self.I_measure <= 2 {
                        break 'lab6;
                    }
                    self.p.limit_backward = self.p.cursor;
                    self.p.cursor = self.p.limit;
                    if !self.r_remove_suffix() {
                        break 'lab6;
                    }
                    self.p.cursor = self.p.limit_backward;
                    self.p.cursor = v_9;
                    if self.I_measure <= 2 {
                        break 'lab6;
                    }
                    if !self.r_remove_second_order_prefix() {
                        break 'lab6;
                    }
                }
                self.p.cursor = v_8;
                self.p.cursor = v_7;
                break 'lab4;
            }
            self.p.cursor = v_6;
            let mut v_10: i32 = self.p.cursor;
            self.r_remove_second_order_prefix();
            self.p.cursor = v_10;
            let mut v_11: i32 = self.p.cursor;
            'lab7: {
                if self.I_measure <= 2 {
                    break 'lab7;
                }
                self.p.limit_backward = self.p.cursor;
                self.p.cursor = self.p.limit;
                if !self.r_remove_suffix() {
                    break 'lab7;
                }
                self.p.cursor = self.p.limit_backward;
            }
            self.p.cursor = v_11;
        }
        return true;
    }
}
