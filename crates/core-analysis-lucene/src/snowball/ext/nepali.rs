// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/NepaliStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct NepaliStemmer {
    p: Program,
}

impl Stemmer for NepaliStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = NepaliStemmer { p: Program::new(word) };
    s.stem();
    s.p.current
}

static A_0: [Among<NepaliStemmer>; 17] = [
    Among { s: &[0x0932, 0x093E, 0x0907], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0932, 0x093E, 0x0908], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0938, 0x0901, 0x0917], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0938, 0x0902, 0x0917], substring_i: -1, result: 1, method: None },
    Among { s: &[0x092E, 0x093E, 0x0930, 0x094D, 0x092B, 0x0924], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0930, 0x0924], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0915, 0x093E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x092E, 0x093E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0926, 0x094D, 0x0935, 0x093E, 0x0930, 0x093E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0915, 0x093F], substring_i: -1, result: 2, method: None },
    Among { s: &[0x092A, 0x091B, 0x093F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0915, 0x0940], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0932, 0x0947], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0915, 0x0948], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0938, 0x0901, 0x0917, 0x0948], substring_i: -1, result: 1, method: None },
    Among { s: &[0x092E, 0x0948], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0915, 0x094B], substring_i: -1, result: 2, method: None },
];

static A_1: [Among<NepaliStemmer>; 3] = [
    Among { s: &[0x0901], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0948], substring_i: -1, result: -1, method: None },
];

static A_2: [Among<NepaliStemmer>; 3] = [
    Among { s: &[0x0901], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0902], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0948], substring_i: -1, result: 2, method: None },
];

static A_3: [Among<NepaliStemmer>; 91] = [
    Among { s: &[0x0925, 0x093F, 0x090F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x091B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x090F, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x093F, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0947, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x091B], substring_i: 5, result: 1, method: None },
    Among { s: &[0x0939, 0x0941, 0x0928, 0x0947, 0x091B], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0907, 0x0928, 0x094D, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x093F, 0x0928, 0x094D, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0939, 0x0941, 0x0928, 0x094D, 0x091B], substring_i: 1, result: 1, method: None },
    Among { s: &[0x090F, 0x0915, 0x093E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x090F, 0x0915, 0x093E], substring_i: 11, result: 1, method: None },
    Among { s: &[0x093F, 0x090F, 0x0915, 0x093E], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0947, 0x0915, 0x093E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x0915, 0x093E], substring_i: 14, result: 1, method: None },
    Among { s: &[0x0926, 0x093E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x0926, 0x093E], substring_i: 16, result: 1, method: None },
    Among { s: &[0x093F, 0x0926, 0x093E], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0926, 0x0947, 0x0916, 0x093F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x092E, 0x093E, 0x0925, 0x093F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x090F, 0x0915, 0x0940], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x090F, 0x0915, 0x0940], substring_i: 21, result: 1, method: None },
    Among { s: &[0x093F, 0x090F, 0x0915, 0x0940], substring_i: 21, result: 1, method: None },
    Among { s: &[0x0947, 0x0915, 0x0940], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0926, 0x0947, 0x0916, 0x0940], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x0940], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0926, 0x0940], substring_i: -1, result: 1, method: None },
    Among { s: &[0x091B, 0x0941], substring_i: -1, result: 1, method: None },
    Among { s: &[0x090F, 0x091B, 0x0941], substring_i: 28, result: 1, method: None },
    Among { s: &[0x0947, 0x091B, 0x0941], substring_i: 28, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x091B, 0x0941], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0928, 0x0941], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0939, 0x0930, 0x0941], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0939, 0x0930, 0x0942], substring_i: -1, result: 1, method: None },
    Among { s: &[0x091B, 0x0947], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x0947], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0928, 0x0947], substring_i: -1, result: 1, method: None },
    Among { s: &[0x090F, 0x0915, 0x0948], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0947, 0x0915, 0x0948], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x0915, 0x0948], substring_i: 39, result: 1, method: None },
    Among { s: &[0x0926, 0x0948], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x0926, 0x0948], substring_i: 41, result: 1, method: None },
    Among { s: &[0x093F, 0x0926, 0x0948], substring_i: 41, result: 1, method: None },
    Among { s: &[0x090F, 0x0915, 0x094B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x090F, 0x0915, 0x094B], substring_i: 44, result: 1, method: None },
    Among { s: &[0x093F, 0x090F, 0x0915, 0x094B], substring_i: 44, result: 1, method: None },
    Among { s: &[0x0947, 0x0915, 0x094B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x0915, 0x094B], substring_i: 47, result: 1, method: None },
    Among { s: &[0x0926, 0x094B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x0926, 0x094B], substring_i: 49, result: 1, method: None },
    Among { s: &[0x093F, 0x0926, 0x094B], substring_i: 49, result: 1, method: None },
    Among { s: &[0x092F, 0x094B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x092F, 0x094B], substring_i: 52, result: 1, method: None },
    Among { s: &[0x092D, 0x092F, 0x094B], substring_i: 52, result: 1, method: None },
    Among { s: &[0x093F, 0x092F, 0x094B], substring_i: 52, result: 1, method: None },
    Among { s: &[0x0925, 0x093F, 0x092F, 0x094B], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0926, 0x093F, 0x092F, 0x094B], substring_i: 55, result: 1, method: None },
    Among { s: &[0x0925, 0x094D, 0x092F, 0x094B], substring_i: 52, result: 1, method: None },
    Among { s: &[0x091B, 0x094C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x091B, 0x094C], substring_i: 59, result: 1, method: None },
    Among { s: &[0x090F, 0x091B, 0x094C], substring_i: 59, result: 1, method: None },
    Among { s: &[0x093F, 0x091B, 0x094C], substring_i: 59, result: 1, method: None },
    Among { s: &[0x0947, 0x091B, 0x094C], substring_i: 59, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x091B, 0x094C], substring_i: 63, result: 1, method: None },
    Among { s: &[0x092F, 0x094C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x093F, 0x092F, 0x094C], substring_i: 65, result: 1, method: None },
    Among { s: &[0x091B, 0x094D, 0x092F, 0x094C], substring_i: 65, result: 1, method: None },
    Among { s: &[0x0925, 0x094D, 0x092F, 0x094C], substring_i: 65, result: 1, method: None },
    Among { s: &[0x091B, 0x0928, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x091B, 0x0928, 0x094D], substring_i: 69, result: 1, method: None },
    Among { s: &[0x090F, 0x091B, 0x0928, 0x094D], substring_i: 69, result: 1, method: None },
    Among { s: &[0x093F, 0x091B, 0x0928, 0x094D], substring_i: 69, result: 1, method: None },
    Among { s: &[0x0947, 0x091B, 0x0928, 0x094D], substring_i: 69, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x091B, 0x0928, 0x094D], substring_i: 73, result: 1, method: None },
    Among { s: &[0x0932, 0x093E, 0x0928, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x091B, 0x093F, 0x0928, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x093F, 0x0928, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x092A, 0x0930, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x0938, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x093F, 0x0907, 0x0938, 0x094D], substring_i: 79, result: 1, method: None },
    Among { s: &[0x091B, 0x0938, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0907, 0x091B, 0x0938, 0x094D], substring_i: 81, result: 1, method: None },
    Among { s: &[0x090F, 0x091B, 0x0938, 0x094D], substring_i: 81, result: 1, method: None },
    Among { s: &[0x093F, 0x091B, 0x0938, 0x094D], substring_i: 81, result: 1, method: None },
    Among { s: &[0x0947, 0x091B, 0x0938, 0x094D], substring_i: 81, result: 1, method: None },
    Among { s: &[0x0928, 0x0947, 0x091B, 0x0938, 0x094D], substring_i: 85, result: 1, method: None },
    Among { s: &[0x093F, 0x0938, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0925, 0x093F, 0x0938, 0x094D], substring_i: 87, result: 1, method: None },
    Among { s: &[0x091B, 0x0947, 0x0938, 0x094D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0939, 0x094B, 0x0938, 0x094D], substring_i: -1, result: 1, method: None },
];

impl NepaliStemmer {
    fn r_remove_category_1(&mut self) -> bool {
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
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    'lab0: {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            'lab2: {
                                let mut v_2: i32 = self.p.limit - self.p.cursor;
                                'lab3: {
                                    if !(self.p.eq_s_b(&[0x090F])) {
                                        break 'lab3;
                                    }
                                    break 'lab2;
                                }
                                self.p.cursor = self.p.limit - v_2;
                                if !(self.p.eq_s_b(&[0x0947])) {
                                    break 'lab1;
                                }
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        self.p.slice_del();
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_check_category_2(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        return true;
    }

    fn r_remove_category_2(&mut self) -> bool {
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
                    'lab0: {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            if !(self.p.eq_s_b(&[0x092F, 0x094C])) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        'lab2: {
                            if !(self.p.eq_s_b(&[0x091B, 0x094C])) {
                                break 'lab2;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        'lab3: {
                            if !(self.p.eq_s_b(&[0x0928, 0x094C])) {
                                break 'lab3;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        if !(self.p.eq_s_b(&[0x0925, 0x0947])) {
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !(self.p.eq_s_b(&[0x0924, 0x094D, 0x0930])) {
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

    fn r_remove_category_3(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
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
        self.r_remove_category_1();
        self.p.cursor = self.p.limit - v_1;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_3: i32 = self.p.limit - self.p.cursor;
                'lab1: {
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    'lab2: {
                        let mut v_5: i32 = self.p.limit - self.p.cursor;
                        if !self.r_check_category_2() {
                            break 'lab2;
                        }
                        self.p.cursor = self.p.limit - v_5;
                        if !self.r_remove_category_2() {
                            break 'lab2;
                        }
                    }
                    self.p.cursor = self.p.limit - v_4;
                    if !self.r_remove_category_3() {
                        break 'lab1;
                    }
                    continue 'lp1;
                }
                self.p.cursor = self.p.limit - v_3;
                break 'lp1;
            }
        }
        self.p.cursor = self.p.limit - v_2;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
