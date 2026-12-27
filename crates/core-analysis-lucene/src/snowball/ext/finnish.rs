// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/FinnishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct FinnishStemmer {
    p: Program,
    B_ending_removed: bool,
    S_x: Vec<u16>,
    I_p2: i32,
    I_p1: i32,
}

impl Stemmer for FinnishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = FinnishStemmer { p: Program::new(word), B_ending_removed: false, S_x: Vec::new(), I_p2: 0, I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<FinnishStemmer>; 10] = [
    Among { s: &[0x0070, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0074, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006B, 0x0061, 0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x0061, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x0069, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0068, 0x00E4, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x00E4, 0x00E4, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x006F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0070, 0x00E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006B, 0x00F6], substring_i: -1, result: 1, method: None },
];

static A_1: [Among<FinnishStemmer>; 6] = [
    Among { s: &[0x006C, 0x006C, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0073, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006C, 0x0074, 0x0061], substring_i: 3, result: -1, method: None },
    Among { s: &[0x0073, 0x0074, 0x0061], substring_i: 3, result: -1, method: None },
];

static A_2: [Among<FinnishStemmer>; 6] = [
    Among { s: &[0x006C, 0x006C, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0073, 0x0073, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006C, 0x0074, 0x00E4], substring_i: 3, result: -1, method: None },
    Among { s: &[0x0073, 0x0074, 0x00E4], substring_i: 3, result: -1, method: None },
];

static A_3: [Among<FinnishStemmer>; 2] = [
    Among { s: &[0x006C, 0x006C, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0065], substring_i: -1, result: -1, method: None },
];

static A_4: [Among<FinnishStemmer>; 9] = [
    Among { s: &[0x006E, 0x0073, 0x0061], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006D, 0x006D, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006E, 0x006E, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006E, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 6, method: None },
    Among { s: &[0x00E4, 0x006E], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006E, 0x0073, 0x00E4], substring_i: -1, result: 3, method: None },
];

static A_5: [Among<FinnishStemmer>; 7] = [
    Among { s: &[0x0061, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x0075], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00E4, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x00F6, 0x00F6], substring_i: -1, result: -1, method: None },
];

static A_6: [Among<FinnishStemmer>; 30] = [
    Among { s: &[0x0061], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006C, 0x006C, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x006E, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0073, 0x0073, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0074, 0x0061], substring_i: 0, result: -1, method: None },
    Among { s: &[0x006C, 0x0074, 0x0061], substring_i: 4, result: -1, method: None },
    Among { s: &[0x0073, 0x0074, 0x0061], substring_i: 4, result: -1, method: None },
    Among { s: &[0x0074, 0x0074, 0x0061], substring_i: 4, result: 2, method: None },
    Among { s: &[0x006C, 0x006C, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006B, 0x0073, 0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006E], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0068, 0x0061, 0x006E], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0064, 0x0065, 0x006E], substring_i: 11, result: -1, method: Some(FinnishStemmer::r_VI as fn(&mut FinnishStemmer) -> bool) },
    Among { s: &[0x0073, 0x0065, 0x0065, 0x006E], substring_i: 11, result: -1, method: Some(FinnishStemmer::r_LONG as fn(&mut FinnishStemmer) -> bool) },
    Among { s: &[0x0068, 0x0065, 0x006E], substring_i: 11, result: 2, method: None },
    Among { s: &[0x0074, 0x0074, 0x0065, 0x006E], substring_i: 11, result: -1, method: Some(FinnishStemmer::r_VI as fn(&mut FinnishStemmer) -> bool) },
    Among { s: &[0x0068, 0x0069, 0x006E], substring_i: 11, result: 3, method: None },
    Among { s: &[0x0073, 0x0069, 0x0069, 0x006E], substring_i: 11, result: -1, method: Some(FinnishStemmer::r_VI as fn(&mut FinnishStemmer) -> bool) },
    Among { s: &[0x0068, 0x006F, 0x006E], substring_i: 11, result: 4, method: None },
    Among { s: &[0x0068, 0x00E4, 0x006E], substring_i: 11, result: 5, method: None },
    Among { s: &[0x0068, 0x00F6, 0x006E], substring_i: 11, result: 6, method: None },
    Among { s: &[0x00E4], substring_i: -1, result: 8, method: None },
    Among { s: &[0x006C, 0x006C, 0x00E4], substring_i: 22, result: -1, method: None },
    Among { s: &[0x006E, 0x00E4], substring_i: 22, result: -1, method: None },
    Among { s: &[0x0073, 0x0073, 0x00E4], substring_i: 22, result: -1, method: None },
    Among { s: &[0x0074, 0x00E4], substring_i: 22, result: -1, method: None },
    Among { s: &[0x006C, 0x0074, 0x00E4], substring_i: 26, result: -1, method: None },
    Among { s: &[0x0073, 0x0074, 0x00E4], substring_i: 26, result: -1, method: None },
    Among { s: &[0x0074, 0x0074, 0x00E4], substring_i: 26, result: 2, method: None },
];

static A_7: [Among<FinnishStemmer>; 14] = [
    Among { s: &[0x0065, 0x006A, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x006D, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x006D, 0x0061], substring_i: 1, result: -1, method: None },
    Among { s: &[0x006D, 0x0070, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0070, 0x0061], substring_i: 3, result: -1, method: None },
    Among { s: &[0x006D, 0x006D, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x006D, 0x0069], substring_i: 5, result: -1, method: None },
    Among { s: &[0x006D, 0x0070, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0070, 0x0069], substring_i: 7, result: -1, method: None },
    Among { s: &[0x0065, 0x006A, 0x00E4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006D, 0x006D, 0x00E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x006D, 0x00E4], substring_i: 10, result: -1, method: None },
    Among { s: &[0x006D, 0x0070, 0x00E4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x0070, 0x00E4], substring_i: 12, result: -1, method: None },
];

static A_8: [Among<FinnishStemmer>; 2] = [
    Among { s: &[0x0069], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006A], substring_i: -1, result: -1, method: None },
];

static A_9: [Among<FinnishStemmer>; 2] = [
    Among { s: &[0x006D, 0x006D, 0x0061], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006D, 0x006D, 0x0061], substring_i: 0, result: -1, method: None },
];

static G_AEI: [u16; 17] = [17, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8];
static G_C: [u16; 4] = [119, 223, 119, 1];
static G_V1: [u16; 19] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 32];
static G_V2: [u16; 19] = [17, 65, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 32];
static G_PARTICLE_END: [u16; 19] = [17, 97, 24, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 32];

impl FinnishStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        'golab0: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab1: {
                if !(self.p.in_grouping(&G_V1, 97, 246)) {
                    break 'lab1;
                }
                self.p.cursor = v_1;
                break 'golab0;
            }
            self.p.cursor = v_1;
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab2: loop {
            'lab3: {
                if !(self.p.out_grouping(&G_V1, 97, 246)) {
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
        'golab4: loop {
            let mut v_3: i32 = self.p.cursor;
            'lab5: {
                if !(self.p.in_grouping(&G_V1, 97, 246)) {
                    break 'lab5;
                }
                self.p.cursor = v_3;
                break 'golab4;
            }
            self.p.cursor = v_3;
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab6: loop {
            'lab7: {
                if !(self.p.out_grouping(&G_V1, 97, 246)) {
                    break 'lab7;
                }
                break 'golab6;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        self.I_p2 = self.p.cursor;
        return true;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_particle_etc(&mut self) -> bool {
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
                    if !(self.p.in_grouping_b(&G_PARTICLE_END, 97, 246)) {
                        return false;
                    }
                    break 'sw1;
                }
                2 => {
                    if !self.r_R2() {
                        return false;
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.slice_del();
        return true;
    }

    fn r_possessive(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_4);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !(self.p.eq_s_b(&[0x006B])) {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_3;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    self.p.ket = self.p.cursor;
                    if !(self.p.eq_s_b(&[0x006B, 0x0073, 0x0065])) {
                        return false;
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_from(&[0x006B, 0x0073, 0x0069]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                4 => {
                    if find_among_b(self, &A_1) == 0 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                5 => {
                    if find_among_b(self, &A_2) == 0 {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                6 => {
                    if find_among_b(self, &A_3) == 0 {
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

    fn r_LONG(&mut self) -> bool {
        if find_among_b(self, &A_5) == 0 {
            return false;
        }
        return true;
    }

    fn r_VI(&mut self) -> bool {
        if !(self.p.eq_s_b(&[0x0069])) {
            return false;
        }
        if !(self.p.in_grouping_b(&G_V2, 97, 246)) {
            return false;
        }
        return true;
    }

    fn r_case_ending(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_6);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    if !(self.p.eq_s_b(&[0x0061])) {
                        return false;
                    }
                    break 'sw1;
                }
                2 => {
                    if !(self.p.eq_s_b(&[0x0065])) {
                        return false;
                    }
                    break 'sw1;
                }
                3 => {
                    if !(self.p.eq_s_b(&[0x0069])) {
                        return false;
                    }
                    break 'sw1;
                }
                4 => {
                    if !(self.p.eq_s_b(&[0x006F])) {
                        return false;
                    }
                    break 'sw1;
                }
                5 => {
                    if !(self.p.eq_s_b(&[0x00E4])) {
                        return false;
                    }
                    break 'sw1;
                }
                6 => {
                    if !(self.p.eq_s_b(&[0x00F6])) {
                        return false;
                    }
                    break 'sw1;
                }
                7 => {
                    let mut v_3: i32 = self.p.limit - self.p.cursor;
                    'lab0: {
                        let mut v_4: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            let mut v_5: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if !self.r_LONG() {
                                    break 'lab2;
                                }
                                break 'lab1;
                            }
                            self.p.cursor = self.p.limit - v_5;
                            if !(self.p.eq_s_b(&[0x0069, 0x0065])) {
                                self.p.cursor = self.p.limit - v_3;
                                break 'lab0;
                            }
                        }
                        self.p.cursor = self.p.limit - v_4;
                        if self.p.cursor <= self.p.limit_backward {
                            self.p.cursor = self.p.limit - v_3;
                            break 'lab0;
                        }
                        self.p.cursor -= 1;
                        self.p.bra = self.p.cursor;
                    }
                    break 'sw1;
                }
                8 => {
                    if !(self.p.in_grouping_b(&G_V1, 97, 246)) {
                        return false;
                    }
                    if !(self.p.in_grouping_b(&G_C, 98, 122)) {
                        return false;
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.slice_del();
        self.B_ending_removed = true;
        return true;
    }

    fn r_other_endings(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p2 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p2;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_7);
        if among_var == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        'sw1: {
            match among_var {
                1 => {
                    {
                        let mut v_3: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !(self.p.eq_s_b(&[0x0070, 0x006F])) {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_3;
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.slice_del();
        return true;
    }

    fn r_i_plural(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_8) == 0 {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_2;
        self.p.slice_del();
        return true;
    }

    fn r_t_plural(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x0074])) {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.bra = self.p.cursor;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        if !(self.p.in_grouping_b(&G_V1, 97, 246)) {
            self.p.limit_backward = v_2;
            return false;
        }
        self.p.cursor = self.p.limit - v_3;
        self.p.slice_del();
        self.p.limit_backward = v_2;
        if self.p.cursor < self.I_p2 {
            return false;
        }
        let mut v_5: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p2;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_9);
        if among_var == 0 {
            self.p.limit_backward = v_5;
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.limit_backward = v_5;
        'sw1: {
            match among_var {
                1 => {
                    {
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if !(self.p.eq_s_b(&[0x0070, 0x006F])) {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_6;
                    }
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.slice_del();
        return true;
    }

    fn r_tidy(&mut self) -> bool {
        if self.p.cursor < self.I_p1 {
            return false;
        }
        let mut v_2: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_p1;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            let mut v_4: i32 = self.p.limit - self.p.cursor;
            if !self.r_LONG() {
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_4;
            self.p.ket = self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                break 'lab0;
            }
            self.p.cursor -= 1;
            self.p.bra = self.p.cursor;
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_3;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        'lab1: {
            self.p.ket = self.p.cursor;
            if !(self.p.in_grouping_b(&G_AEI, 97, 228)) {
                break 'lab1;
            }
            self.p.bra = self.p.cursor;
            if !(self.p.in_grouping_b(&G_C, 98, 122)) {
                break 'lab1;
            }
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_5;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        'lab2: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x006A])) {
                break 'lab2;
            }
            self.p.bra = self.p.cursor;
            'lab3: {
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                'lab4: {
                    if !(self.p.eq_s_b(&[0x006F])) {
                        break 'lab4;
                    }
                    break 'lab3;
                }
                self.p.cursor = self.p.limit - v_7;
                if !(self.p.eq_s_b(&[0x0075])) {
                    break 'lab2;
                }
            }
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_6;
        let mut v_8: i32 = self.p.limit - self.p.cursor;
        'lab5: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x006F])) {
                break 'lab5;
            }
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s_b(&[0x006A])) {
                break 'lab5;
            }
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_8;
        self.p.limit_backward = v_2;
        'golab6: loop {
            let mut v_9: i32 = self.p.limit - self.p.cursor;
            'lab7: {
                if !(self.p.out_grouping_b(&G_V1, 97, 246)) {
                    break 'lab7;
                }
                self.p.cursor = self.p.limit - v_9;
                break 'golab6;
            }
            self.p.cursor = self.p.limit - v_9;
            if self.p.cursor <= self.p.limit_backward {
                return false;
            }
            self.p.cursor -= 1;
        }
        self.p.ket = self.p.cursor;
        if !(self.p.in_grouping_b(&G_C, 98, 122)) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_to(&mut self.S_x);
        if !(self.p.eq_s_b(&self.S_x)) {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        self.r_mark_regions();
        self.p.cursor = v_1;
        self.B_ending_removed = false;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_particle_etc();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        self.r_possessive();
        self.p.cursor = self.p.limit - v_3;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_case_ending();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_other_endings();
        self.p.cursor = self.p.limit - v_5;
        'lab0: {
            'lab1: {
                if !(self.B_ending_removed) {
                    break 'lab1;
                }
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                self.r_i_plural();
                self.p.cursor = self.p.limit - v_7;
                break 'lab0;
            }
            let mut v_8: i32 = self.p.limit - self.p.cursor;
            self.r_t_plural();
            self.p.cursor = self.p.limit - v_8;
        }
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        self.r_tidy();
        self.p.cursor = self.p.limit - v_9;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
