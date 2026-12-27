// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/GermanStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct GermanStemmer {
    p: Program,
    I_x: i32,
    I_p2: i32,
    I_p1: i32,
}

impl Stemmer for GermanStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = GermanStemmer { p: Program::new(word), I_x: 0, I_p2: 0, I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<GermanStemmer>; 6] = [
    Among { s: &[], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0061, 0x0065], substring_i: 0, result: 2, method: None },
    Among { s: &[0x006F, 0x0065], substring_i: 0, result: 3, method: None },
    Among { s: &[0x0071, 0x0075], substring_i: 0, result: -1, method: None },
    Among { s: &[0x0075, 0x0065], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00DF], substring_i: 0, result: 1, method: None },
];

static A_1: [Among<GermanStemmer>; 6] = [
    Among { s: &[], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0055], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0059], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00E4], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00F6], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00FC], substring_i: 0, result: 2, method: None },
];

static A_2: [Among<GermanStemmer>; 7] = [
    Among { s: &[0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0072, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0065, 0x0073], substring_i: 5, result: 3, method: None },
];

static A_3: [Among<GermanStemmer>; 4] = [
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x0074], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0073, 0x0074], substring_i: 2, result: 1, method: None },
];

static A_4: [Among<GermanStemmer>; 2] = [
    Among { s: &[0x0069, 0x0067], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0063, 0x0068], substring_i: -1, result: 1, method: None },
];

static A_5: [Among<GermanStemmer>; 8] = [
    Among { s: &[0x0065, 0x006E, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0067], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0075, 0x006E, 0x0067], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x0063, 0x0068], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0073, 0x0063, 0x0068], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x006B], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0068, 0x0065, 0x0069, 0x0074], substring_i: -1, result: 3, method: None },
    Among { s: &[0x006B, 0x0065, 0x0069, 0x0074], substring_i: -1, result: 4, method: None },
];

static G_V: [u16; 20] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 32, 8];
static G_S_ENDING: [u16; 3] = [117, 30, 5];
static G_ST_ENDING: [u16; 3] = [117, 30, 4];

impl GermanStemmer {
    fn r_prelude(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.cursor;
        'lp1: loop {
            let mut v_2: i32 = self.p.cursor;
            'lab0: {
                'golab1: loop {
                    let mut v_3: i32 = self.p.cursor;
                    'lab2: {
                        if !(self.p.in_grouping(&G_V, 97, 252)) {
                            break 'lab2;
                        }
                        self.p.bra = self.p.cursor;
                        'lab3: {
                            let mut v_4: i32 = self.p.cursor;
                            'lab4: {
                                if !(self.p.eq_s(&[0x0075])) {
                                    break 'lab4;
                                }
                                self.p.ket = self.p.cursor;
                                if !(self.p.in_grouping(&G_V, 97, 252)) {
                                    break 'lab4;
                                }
                                self.p.slice_from(&[0x0055]);
                                break 'lab3;
                            }
                            self.p.cursor = v_4;
                            if !(self.p.eq_s(&[0x0079])) {
                                break 'lab2;
                            }
                            self.p.ket = self.p.cursor;
                            if !(self.p.in_grouping(&G_V, 97, 252)) {
                                break 'lab2;
                            }
                            self.p.slice_from(&[0x0059]);
                        }
                        self.p.cursor = v_3;
                        break 'golab1;
                    }
                    self.p.cursor = v_3;
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
                continue 'lp1;
            }
            self.p.cursor = v_2;
            break 'lp1;
        }
        self.p.cursor = v_1;
        'lp2: loop {
            let mut v_5: i32 = self.p.cursor;
            'lab5: {
                self.p.bra = self.p.cursor;
                among_var = find_among(self, &A_0);
                self.p.ket = self.p.cursor;
                'sw3: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x0073, 0x0073]);
                            break 'sw3;
                        }
                        2 => {
                            self.p.slice_from(&[0x00E4]);
                            break 'sw3;
                        }
                        3 => {
                            self.p.slice_from(&[0x00F6]);
                            break 'sw3;
                        }
                        4 => {
                            self.p.slice_from(&[0x00FC]);
                            break 'sw3;
                        }
                        5 => {
                            if self.p.cursor >= self.p.limit {
                                break 'lab5;
                            }
                            self.p.cursor += 1;
                            break 'sw3;
                        }
                        _ => {}
                    }
                }
                continue 'lp2;
            }
            self.p.cursor = v_5;
            break 'lp2;
        }
        return true;
    }

    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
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
            'lab1: {
                if !(self.p.in_grouping(&G_V, 97, 252)) {
                    break 'lab1;
                }
                break 'golab0;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab2: loop {
            'lab3: {
                if !(self.p.out_grouping(&G_V, 97, 252)) {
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
        'golab5: loop {
            'lab6: {
                if !(self.p.in_grouping(&G_V, 97, 252)) {
                    break 'lab6;
                }
                break 'golab5;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        'golab7: loop {
            'lab8: {
                if !(self.p.out_grouping(&G_V, 97, 252)) {
                    break 'lab8;
                }
                break 'golab7;
            }
            if self.p.cursor >= self.p.limit {
                return false;
            }
            self.p.cursor += 1;
        }
        self.I_p2 = self.p.cursor;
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
                            self.p.slice_from(&[0x0079]);
                            break 'sw2;
                        }
                        2 => {
                            self.p.slice_from(&[0x0075]);
                            break 'sw2;
                        }
                        3 => {
                            self.p.slice_from(&[0x0061]);
                            break 'sw2;
                        }
                        4 => {
                            self.p.slice_from(&[0x006F]);
                            break 'sw2;
                        }
                        5 => {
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

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_standard_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_2);
            if among_var == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            if !self.r_R1() {
                break 'lab0;
            }
            'sw1: {
                match among_var {
                    1 => {
                        {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            'lab1: {
                                if !(self.p.eq_s_b(&[0x0073, 0x0079, 0x0073, 0x0074])) {
                                    break 'lab1;
                                }
                                break 'lab0;
                            }
                            self.p.cursor = self.p.limit - v_2;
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
                        'lab2: {
                            self.p.ket = self.p.cursor;
                            if !(self.p.eq_s_b(&[0x0073])) {
                                self.p.cursor = self.p.limit - v_3;
                                break 'lab2;
                            }
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s_b(&[0x006E, 0x0069, 0x0073])) {
                                self.p.cursor = self.p.limit - v_3;
                                break 'lab2;
                            }
                            self.p.slice_del();
                        }
                        break 'sw1;
                    }
                    4 => {
                        if !(self.p.in_grouping_b(&G_S_ENDING, 98, 116)) {
                            break 'lab0;
                        }
                        self.p.slice_del();
                        break 'sw1;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_1;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        'lab3: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_3);
            if among_var == 0 {
                break 'lab3;
            }
            self.p.bra = self.p.cursor;
            if !self.r_R1() {
                break 'lab3;
            }
            'sw2: {
                match among_var {
                    1 => {
                        self.p.slice_del();
                        break 'sw2;
                    }
                    2 => {
                        if !(self.p.in_grouping_b(&G_ST_ENDING, 98, 116)) {
                            break 'lab3;
                        }
                        {
                            let mut c: i32 = self.p.cursor - 3;
                            if c < self.p.limit_backward {
                                break 'lab3;
                            }
                            self.p.cursor = c;
                        }
                        self.p.slice_del();
                        break 'sw2;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        'lab4: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_5);
            if among_var == 0 {
                break 'lab4;
            }
            self.p.bra = self.p.cursor;
            if !self.r_R2() {
                break 'lab4;
            }
            'sw3: {
                match among_var {
                    1 => {
                        self.p.slice_del();
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        'lab5: {
                            self.p.ket = self.p.cursor;
                            if !(self.p.eq_s_b(&[0x0069, 0x0067])) {
                                self.p.cursor = self.p.limit - v_6;
                                break 'lab5;
                            }
                            self.p.bra = self.p.cursor;
                            {
                                let mut v_7: i32 = self.p.limit - self.p.cursor;
                                'lab6: {
                                    if !(self.p.eq_s_b(&[0x0065])) {
                                        break 'lab6;
                                    }
                                    self.p.cursor = self.p.limit - v_6;
                                    break 'lab5;
                                }
                                self.p.cursor = self.p.limit - v_7;
                            }
                            if !self.r_R2() {
                                self.p.cursor = self.p.limit - v_6;
                                break 'lab5;
                            }
                            self.p.slice_del();
                        }
                        break 'sw3;
                    }
                    2 => {
                        {
                            let mut v_8: i32 = self.p.limit - self.p.cursor;
                            'lab7: {
                                if !(self.p.eq_s_b(&[0x0065])) {
                                    break 'lab7;
                                }
                                break 'lab4;
                            }
                            self.p.cursor = self.p.limit - v_8;
                        }
                        self.p.slice_del();
                        break 'sw3;
                    }
                    3 => {
                        self.p.slice_del();
                        let mut v_9: i32 = self.p.limit - self.p.cursor;
                        'lab8: {
                            self.p.ket = self.p.cursor;
                            'lab9: {
                                let mut v_10: i32 = self.p.limit - self.p.cursor;
                                'lab10: {
                                    if !(self.p.eq_s_b(&[0x0065, 0x0072])) {
                                        break 'lab10;
                                    }
                                    break 'lab9;
                                }
                                self.p.cursor = self.p.limit - v_10;
                                if !(self.p.eq_s_b(&[0x0065, 0x006E])) {
                                    self.p.cursor = self.p.limit - v_9;
                                    break 'lab8;
                                }
                            }
                            self.p.bra = self.p.cursor;
                            if !self.r_R1() {
                                self.p.cursor = self.p.limit - v_9;
                                break 'lab8;
                            }
                            self.p.slice_del();
                        }
                        break 'sw3;
                    }
                    4 => {
                        self.p.slice_del();
                        let mut v_11: i32 = self.p.limit - self.p.cursor;
                        'lab11: {
                            self.p.ket = self.p.cursor;
                            if find_among_b(self, &A_4) == 0 {
                                self.p.cursor = self.p.limit - v_11;
                                break 'lab11;
                            }
                            self.p.bra = self.p.cursor;
                            if !self.r_R2() {
                                self.p.cursor = self.p.limit - v_11;
                                break 'lab11;
                            }
                            self.p.slice_del();
                        }
                        break 'sw3;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_5;
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        self.r_prelude();
        self.p.cursor = v_1;
        let mut v_2: i32 = self.p.cursor;
        self.r_mark_regions();
        self.p.cursor = v_2;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.r_standard_suffix();
        self.p.cursor = self.p.limit_backward;
        let mut v_4: i32 = self.p.cursor;
        self.r_postlude();
        self.p.cursor = v_4;
        return true;
    }
}
