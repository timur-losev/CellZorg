// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/DanishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct DanishStemmer {
    p: Program,
    I_x: i32,
    I_p1: i32,
    S_ch: Vec<u16>,
}

impl Stemmer for DanishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = DanishStemmer { p: Program::new(word), I_x: 0, I_p1: 0, S_ch: Vec::new() };
    s.stem();
    s.p.current
}

static A_0: [Among<DanishStemmer>; 32] = [
    Among { s: &[0x0068, 0x0065, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0068, 0x0065, 0x0064], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0064, 0x0065], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0064, 0x0065], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006E, 0x0064, 0x0065], substring_i: 5, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006E, 0x0065], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x0065, 0x0064, 0x0065, 0x006E], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006E], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x0065, 0x0064, 0x0065, 0x0072], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0072], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0068, 0x0065, 0x0064, 0x0073], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0065, 0x0073], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0064, 0x0065, 0x0073], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006E, 0x0064, 0x0065, 0x0073], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0065, 0x0073], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x006E, 0x0065, 0x0073], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0073], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0073], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0068, 0x0065, 0x0064, 0x0065, 0x006E, 0x0073], substring_i: 24, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x006E, 0x0073], substring_i: 24, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0073], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0065, 0x0074, 0x0073], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0074, 0x0073], substring_i: 28, result: 1, method: None },
    Among { s: &[0x0065, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072, 0x0065, 0x0074], substring_i: 30, result: 1, method: None },
];

static A_1: [Among<DanishStemmer>; 4] = [
    Among { s: &[0x0067, 0x0064], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0067, 0x0074], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006B, 0x0074], substring_i: -1, result: -1, method: None },
];

static A_2: [Among<DanishStemmer>; 5] = [
    Among { s: &[0x0069, 0x0067], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0067], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x0069, 0x0067], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0065, 0x006C, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x00F8, 0x0073, 0x0074], substring_i: -1, result: 2, method: None },
];

static G_C: [u16; 4] = [119, 223, 119, 1];
static G_V: [u16; 19] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 48, 0, 128];
static G_S_ENDING: [u16; 17] = [239, 254, 42, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16];

impl DanishStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        {
            let mut c: i32 = self.p.cursor + 3;
            if c > self.p.limit {
                return false;
            }
            self.p.cursor = c;
        }
        self.I_x = self.p.cursor;
        self.p.cursor = v_1;
        'golab0: loop {
            let mut v_2: i32 = self.p.cursor;
            'lab1: {
                if !(self.p.in_grouping(&G_V, 97, 248)) {
                    break 'lab1;
                }
                self.p.cursor = v_2;
                break 'golab0;
            }
            self.p.cursor = v_2;
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab2: loop {
            'lab3: {
                if !(self.p.out_grouping(&G_V, 97, 248)) {
                    break 'lab3;
                }
                break 'golab2;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        self.I_p1 = self.p.cursor;
        'lab4: {
            if self.I_p1 >= self.I_x {
                break 'lab4;
            }
            self.I_p1 = self.I_x;
        }
        return true;
    }

    fn r_main_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_0);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !(self.p.in_grouping_b(&G_S_ENDING, 97, 229)) {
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

    fn r_consonant_pair(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_3: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            self.p.limit_backward = v_3;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_3;
        self.p.cursor = self.p.limit - v_1;
        if self.p.cursor <= self.p.limit_backward {
            return false;
        }
        self.p.cursor -= 1;
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_other_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0073, 0x0074])) {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0069, 0x0067])) {
                break 'lab0;
            }
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_1;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_3: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_2);
        if among_var == 0 {
            self.p.limit_backward = v_3;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_3;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                    self.r_consonant_pair();
                    self.p.cursor = self.p.limit - v_4;
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x006C, 0x00F8, 0x0073]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_undouble(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if !(self.p.in_grouping_b(&G_C, 98, 122)) {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_to(&mut self.S_ch);
        self.p.limit_backward = v_2;
        if !(self.p.eq_s_b(&self.S_ch)) {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        self.r_mark_regions();
        self.p.cursor = v_1;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_main_suffix();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_consonant_pair();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_other_suffix();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_undouble();
        self.p.cursor = self.p.limit - v_5;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
