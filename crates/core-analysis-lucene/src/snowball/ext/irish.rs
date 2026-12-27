// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/IrishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct IrishStemmer {
    p: Program,
    I_p2: i32,
    I_p1: i32,
    I_pV: i32,
}

impl Stemmer for IrishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = IrishStemmer { p: Program::new(word), I_p2: 0, I_p1: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<IrishStemmer>; 24] = [
    Among { s: &[0x0062, 0x0027], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0062, 0x0068], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0062, 0x0068, 0x0066], substring_i: 1, result: 2, method: None },
    Among { s: &[0x0062, 0x0070], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0063, 0x0068], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0064, 0x0027], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0064, 0x0027, 0x0066, 0x0068], substring_i: 5, result: 2, method: None },
    Among { s: &[0x0064, 0x0068], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0064, 0x0074], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0066, 0x0068], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0067, 0x0063], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0067, 0x0068], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0068, 0x002D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0027], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0062], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006D, 0x0068], substring_i: -1, result: 10, method: None },
    Among { s: &[0x006E, 0x002D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006E, 0x0064], substring_i: -1, result: 6, method: None },
    Among { s: &[0x006E, 0x0067], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0070, 0x0068], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0073, 0x0068], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0074, 0x002D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0074, 0x0068], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0074, 0x0073], substring_i: -1, result: 3, method: None },
];

static A_1: [Among<IrishStemmer>; 16] = [
    Among { s: &[0x00ED, 0x006F, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x00ED, 0x006F, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069, 0x0072, 0x0065], substring_i: 2, result: 2, method: None },
    Among { s: &[0x0061, 0x0062, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0062, 0x0068], substring_i: 4, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x0062, 0x0068], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0061, 0x006D, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x006D, 0x0068], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x006D, 0x0068], substring_i: 10, result: 1, method: None },
    Among { s: &[0x00ED, 0x006F, 0x0063, 0x0068, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x00ED, 0x006F, 0x0063, 0x0068, 0x0074], substring_i: 12, result: 1, method: None },
    Among { s: &[0x0069, 0x0072, 0x00ED], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069, 0x0072, 0x00ED], substring_i: 14, result: 2, method: None },
];

static A_2: [Among<IrishStemmer>; 25] = [
    Among { s: &[0x00F3, 0x0069, 0x0064, 0x0065, 0x0061, 0x0063, 0x0068, 0x0061], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0070, 0x0061, 0x0074, 0x0061, 0x0063, 0x0068, 0x0061], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0061, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0063, 0x0061, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: 2, result: 2, method: None },
    Among { s: &[0x0065, 0x0061, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: 2, result: 1, method: None },
    Among { s: &[0x0067, 0x0072, 0x0061, 0x0066, 0x0061, 0x00ED, 0x006F, 0x0063, 0x0068, 0x0074, 0x0061], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0070, 0x0061, 0x0069, 0x0074, 0x0065], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0061, 0x0063, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0063, 0x0068], substring_i: 7, result: 1, method: None },
    Among { s: &[0x00F3, 0x0069, 0x0064, 0x0065, 0x0061, 0x0063, 0x0068], substring_i: 8, result: 6, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0065, 0x0061, 0x0063, 0x0068], substring_i: 8, result: 3, method: None },
    Among { s: &[0x0070, 0x0061, 0x0074, 0x0061, 0x0063, 0x0068], substring_i: 7, result: 5, method: None },
    Among { s: &[0x0067, 0x0072, 0x0061, 0x0066, 0x0061, 0x00ED, 0x006F, 0x0063, 0x0068], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0070, 0x0061, 0x0074, 0x0061, 0x0069, 0x0067, 0x0068], substring_i: -1, result: 5, method: None },
    Among { s: &[0x00F3, 0x0069, 0x0064, 0x0069, 0x0067, 0x0068], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0061, 0x0063, 0x0068, 0x0074, 0x00FA, 0x0069, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0063, 0x0068, 0x0074, 0x00FA, 0x0069, 0x006C], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0065, 0x0061, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0067, 0x0069, 0x006E, 0x0069, 0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0061, 0x0063, 0x0068, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0072, 0x0063, 0x0061, 0x0063, 0x0068, 0x0074], substring_i: 19, result: 2, method: None },
    Among { s: &[0x0065, 0x0061, 0x0063, 0x0068, 0x0074], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0067, 0x0072, 0x0061, 0x0066, 0x0061, 0x00ED, 0x006F, 0x0063, 0x0068, 0x0074], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0072, 0x0063, 0x0061, 0x0063, 0x0068, 0x0074, 0x0061, 0x00ED], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0067, 0x0072, 0x0061, 0x0066, 0x0061, 0x00ED, 0x006F, 0x0063, 0x0068, 0x0074, 0x0061, 0x00ED], substring_i: -1, result: 4, method: None },
];

static A_3: [Among<IrishStemmer>; 12] = [
    Among { s: &[0x0069, 0x006D, 0x0069, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0069, 0x006D, 0x0069, 0x0064], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00ED, 0x006D, 0x0069, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x00ED, 0x006D, 0x0069, 0x0064], substring_i: 2, result: 1, method: None },
    Among { s: &[0x0061, 0x0064, 0x0068], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0061, 0x0064, 0x0068], substring_i: 4, result: 2, method: None },
    Among { s: &[0x0066, 0x0061, 0x0069, 0x0064, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0066, 0x0069, 0x0064, 0x0068], substring_i: -1, result: 1, method: None },
    Among { s: &[0x00E1, 0x0069, 0x006C], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0061, 0x0069, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0074, 0x0065, 0x0061, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0074, 0x0061, 0x0072], substring_i: -1, result: 2, method: None },
];

static G_V: [u16; 20] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 17, 4, 2];

impl IrishStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_pV = self.p.limit;
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'golab1: loop {
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 97, 250)) {
                        break 'lab2;
                    }
                    break 'golab1;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            self.I_pV = self.p.cursor;
            'golab3: loop {
                'lab4: {
                    if !(self.p.out_grouping(&G_V, 97, 250)) {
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
                    if !(self.p.in_grouping(&G_V, 97, 250)) {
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
                    if !(self.p.out_grouping(&G_V, 97, 250)) {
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

    fn r_initial_morph(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_0);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0066]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0073]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0062]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0063]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0064]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x0067]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0070]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0074]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x006D]);
                    break 'sw1;
                }
                _ => {}
            }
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

    fn r_noun_sfx(&mut self) -> bool {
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

    fn r_deriv(&mut self) -> bool {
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
                    if !self.r_R2() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0061, 0x0072, 0x0063]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0067, 0x0069, 0x006E]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0067, 0x0072, 0x0061, 0x0066]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0070, 0x0061, 0x0069, 0x0074, 0x0065]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x00F3, 0x0069, 0x0064]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_verb_sfx(&mut self) -> bool {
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
                    if !self.r_RV() {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !self.r_R1() {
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

    pub(crate) fn stem(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        self.r_initial_morph();
        self.p.cursor = v_1;
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_noun_sfx();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_deriv();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_verb_sfx();
        self.p.cursor = self.p.limit - v_5;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
