// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/EnglishStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct EnglishStemmer {
    p: Program,
    B_Y_found: bool,
    I_p2: i32,
    I_p1: i32,
}

impl Stemmer for EnglishStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = EnglishStemmer { p: Program::new(word), B_Y_found: false, I_p2: 0, I_p1: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<EnglishStemmer>; 3] = [
    Among { s: &[0x0061, 0x0072, 0x0073, 0x0065, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0063, 0x006F, 0x006D, 0x006D, 0x0075, 0x006E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0067, 0x0065, 0x006E, 0x0065, 0x0072], substring_i: -1, result: -1, method: None },
];

static A_1: [Among<EnglishStemmer>; 3] = [
    Among { s: &[0x0027], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0027, 0x0073, 0x0027], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0027, 0x0073], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<EnglishStemmer>; 6] = [
    Among { s: &[0x0069, 0x0065, 0x0064], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0065, 0x0073], substring_i: 1, result: 2, method: None },
    Among { s: &[0x0073, 0x0073, 0x0065, 0x0073], substring_i: 1, result: 1, method: None },
    Among { s: &[0x0073, 0x0073], substring_i: 1, result: -1, method: None },
    Among { s: &[0x0075, 0x0073], substring_i: 1, result: -1, method: None },
];

static A_3: [Among<EnglishStemmer>; 13] = [
    Among { s: &[], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0062, 0x0062], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0064, 0x0064], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0066, 0x0066], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0067, 0x0067], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0062, 0x006C], substring_i: 0, result: 1, method: None },
    Among { s: &[0x006D, 0x006D], substring_i: 0, result: 2, method: None },
    Among { s: &[0x006E, 0x006E], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0070, 0x0070], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0072, 0x0072], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0061, 0x0074], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0074, 0x0074], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0069, 0x007A], substring_i: 0, result: 1, method: None },
];

static A_4: [Among<EnglishStemmer>; 6] = [
    Among { s: &[0x0065, 0x0064], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0065, 0x0064], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0067], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0064, 0x006C, 0x0079], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0065, 0x0064, 0x006C, 0x0079], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0069, 0x006E, 0x0067, 0x006C, 0x0079], substring_i: -1, result: 2, method: None },
];

static A_5: [Among<EnglishStemmer>; 24] = [
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0069], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0069], substring_i: -1, result: 2, method: None },
    Among { s: &[0x006F, 0x0067, 0x0069], substring_i: -1, result: 13, method: None },
    Among { s: &[0x006C, 0x0069], substring_i: -1, result: 15, method: None },
    Among { s: &[0x0062, 0x006C, 0x0069], substring_i: 3, result: 12, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0069], substring_i: 4, result: 4, method: None },
    Among { s: &[0x0061, 0x006C, 0x006C, 0x0069], substring_i: 3, result: 8, method: None },
    Among { s: &[0x0066, 0x0075, 0x006C, 0x006C, 0x0069], substring_i: 3, result: 9, method: None },
    Among { s: &[0x006C, 0x0065, 0x0073, 0x0073, 0x006C, 0x0069], substring_i: 3, result: 14, method: None },
    Among { s: &[0x006F, 0x0075, 0x0073, 0x006C, 0x0069], substring_i: 3, result: 10, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074, 0x006C, 0x0069], substring_i: 3, result: 5, method: None },
    Among { s: &[0x0061, 0x006C, 0x0069, 0x0074, 0x0069], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0062, 0x0069, 0x006C, 0x0069, 0x0074, 0x0069], substring_i: -1, result: 12, method: None },
    Among { s: &[0x0069, 0x0076, 0x0069, 0x0074, 0x0069], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0074, 0x0069, 0x006F, 0x006E, 0x0061, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006F, 0x006E, 0x0061, 0x006C], substring_i: 14, result: 7, method: None },
    Among { s: &[0x0061, 0x006C, 0x0069, 0x0073, 0x006D], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006F, 0x006E], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0069, 0x007A, 0x0061, 0x0074, 0x0069, 0x006F, 0x006E], substring_i: 17, result: 6, method: None },
    Among { s: &[0x0069, 0x007A, 0x0065, 0x0072], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0061, 0x0074, 0x006F, 0x0072], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065, 0x006E, 0x0065, 0x0073, 0x0073], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0066, 0x0075, 0x006C, 0x006E, 0x0065, 0x0073, 0x0073], substring_i: -1, result: 9, method: None },
    Among { s: &[0x006F, 0x0075, 0x0073, 0x006E, 0x0065, 0x0073, 0x0073], substring_i: -1, result: 10, method: None },
];

static A_6: [Among<EnglishStemmer>; 9] = [
    Among { s: &[0x0069, 0x0063, 0x0061, 0x0074, 0x0065], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x0076, 0x0065], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0061, 0x006C, 0x0069, 0x007A, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0069, 0x0063, 0x0069, 0x0074, 0x0069], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0069, 0x0063, 0x0061, 0x006C], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0074, 0x0069, 0x006F, 0x006E, 0x0061, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0069, 0x006F, 0x006E, 0x0061, 0x006C], substring_i: 5, result: 2, method: None },
    Among { s: &[0x0066, 0x0075, 0x006C], substring_i: -1, result: 5, method: None },
    Among { s: &[0x006E, 0x0065, 0x0073, 0x0073], substring_i: -1, result: 5, method: None },
];

static A_7: [Among<EnglishStemmer>; 18] = [
    Among { s: &[0x0069, 0x0063], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0063, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0063, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0062, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0062, 0x006C, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x0074, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0076, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x007A, 0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0074, 0x0069], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0073, 0x006D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x006F, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0065, 0x0072], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006F, 0x0075, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0061, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0065, 0x006E, 0x0074], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006D, 0x0065, 0x006E, 0x0074], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0065, 0x006D, 0x0065, 0x006E, 0x0074], substring_i: 16, result: 1, method: None },
];

static A_8: [Among<EnglishStemmer>; 2] = [
    Among { s: &[0x0065], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C], substring_i: -1, result: 2, method: None },
];

static A_9: [Among<EnglishStemmer>; 8] = [
    Among { s: &[0x0073, 0x0075, 0x0063, 0x0063, 0x0065, 0x0065, 0x0064], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0070, 0x0072, 0x006F, 0x0063, 0x0065, 0x0065, 0x0064], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0078, 0x0063, 0x0065, 0x0065, 0x0064], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0063, 0x0061, 0x006E, 0x006E, 0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x006E, 0x006E, 0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0061, 0x0072, 0x0072, 0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0068, 0x0065, 0x0072, 0x0072, 0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x0075, 0x0074, 0x0069, 0x006E, 0x0067], substring_i: -1, result: -1, method: None },
];

static A_10: [Among<EnglishStemmer>; 18] = [
    Among { s: &[0x0061, 0x006E, 0x0064, 0x0065, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0061, 0x0074, 0x006C, 0x0061, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0062, 0x0069, 0x0061, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0063, 0x006F, 0x0073, 0x006D, 0x006F, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0064, 0x0079, 0x0069, 0x006E, 0x0067], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x0061, 0x0072, 0x006C, 0x0079], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0067, 0x0065, 0x006E, 0x0074, 0x006C, 0x0079], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0068, 0x006F, 0x0077, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0069, 0x0064, 0x006C, 0x0079], substring_i: -1, result: 6, method: None },
    Among { s: &[0x006C, 0x0079, 0x0069, 0x006E, 0x0067], substring_i: -1, result: 4, method: None },
    Among { s: &[0x006E, 0x0065, 0x0077, 0x0073], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006E, 0x006C, 0x0079], substring_i: -1, result: 10, method: None },
    Among { s: &[0x0073, 0x0069, 0x006E, 0x0067, 0x006C, 0x0079], substring_i: -1, result: 11, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x0065, 0x0073], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x006B, 0x0069, 0x0073], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0073, 0x006B, 0x0079], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0079, 0x0069, 0x006E, 0x0067], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0075, 0x0067, 0x006C, 0x0079], substring_i: -1, result: 8, method: None },
];

static G_AEO: [u16; 2] = [17, 64];
static G_V: [u16; 4] = [17, 65, 16, 1];
static G_V_WXY: [u16; 5] = [1, 17, 65, 208, 1];
static G_VALID_LI: [u16; 3] = [55, 141, 2];

impl EnglishStemmer {
    fn r_prelude(&mut self) -> bool {
        self.B_Y_found = false;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s(&[0x0027])) {
                break 'lab0;
            }
            self.p.ket = self.p.cursor;
            self.p.slice_del();
        }
        self.p.cursor = v_1;
        let mut v_2: i32 = self.p.cursor;
        'lab1: {
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s(&[0x0079])) {
                break 'lab1;
            }
            self.p.ket = self.p.cursor;
            self.p.slice_from(&[0x0059]);
            self.B_Y_found = true;
        }
        self.p.cursor = v_2;
        let mut v_3: i32 = self.p.cursor;
        'lab2: {
            'lp1: loop {
                let mut v_4: i32 = self.p.cursor;
                'lab3: {
                    'golab4: loop {
                        let mut v_5: i32 = self.p.cursor;
                        'lab5: {
                            if !(self.p.in_grouping(&G_V, 97, 121)) {
                                break 'lab5;
                            }
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x0079])) {
                                break 'lab5;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.cursor = v_5;
                            break 'golab4;
                        }
                        self.p.cursor = v_5;
                        if self.p.cursor >= self.p.limit {
                            break 'lab3;
                        }
                        self.p.cursor += 1;
                    }
                    self.p.slice_from(&[0x0059]);
                    self.B_Y_found = true;
                    continue 'lp1;
                }
                self.p.cursor = v_4;
                break 'lp1;
            }
        }
        self.p.cursor = v_3;
        return true;
    }

    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lab1: {
                let mut v_2: i32 = self.p.cursor;
                'lab2: {
                    if find_among(self, &A_0) == 0 {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = v_2;
                'golab3: loop {
                    'lab4: {
                        if !(self.p.in_grouping(&G_V, 97, 121)) {
                            break 'lab4;
                        }
                        break 'golab3;
                    }
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
                'golab5: loop {
                    'lab6: {
                        if !(self.p.out_grouping(&G_V, 97, 121)) {
                            break 'lab6;
                        }
                        break 'golab5;
                    }
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
            }
            self.I_p1 = self.p.cursor;
            'golab7: loop {
                'lab8: {
                    if !(self.p.in_grouping(&G_V, 97, 121)) {
                        break 'lab8;
                    }
                    break 'golab7;
                }
                if self.p.cursor >= self.p.limit {
                    break 'lab0;
                }
                self.p.cursor += 1;
            }
            'golab9: loop {
                'lab10: {
                    if !(self.p.out_grouping(&G_V, 97, 121)) {
                        break 'lab10;
                    }
                    break 'golab9;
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

    fn r_shortv(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.out_grouping_b(&G_V_WXY, 89, 121)) {
                    break 'lab1;
                }
                if !(self.p.in_grouping_b(&G_V, 97, 121)) {
                    break 'lab1;
                }
                if !(self.p.out_grouping_b(&G_V, 97, 121)) {
                    break 'lab1;
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            if !(self.p.out_grouping_b(&G_V, 97, 121)) {
                return false;
            }
            if !(self.p.in_grouping_b(&G_V, 97, 121)) {
                return false;
            }
            if self.p.cursor > self.p.limit_backward {
                return false;
            }
        }
        return true;
    }

    fn r_R1(&mut self) -> bool {
        return self.I_p1 <= self.p.cursor;
    }

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_Step_1a(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_1) == 0 {
                self.p.cursor = self.p.limit - v_1;
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
        }
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_2);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0073, 0x0073]);
                    break 'sw1;
                }
                2 => {
                    'lab1: {
                        let mut v_2: i32 = self.p.limit - self.p.cursor;
                        'lab2: {
                            {
                                let mut c: i32 = self.p.cursor - 2;
                                if c < self.p.limit_backward {
                                    break 'lab2;
                                }
                                self.p.cursor = c;
                            }
                            self.p.slice_from(&[0x0069]);
                            break 'lab1;
                        }
                        self.p.cursor = self.p.limit - v_2;
                        self.p.slice_from(&[0x0069, 0x0065]);
                    }
                    break 'sw1;
                }
                3 => {
                    if self.p.cursor <= self.p.limit_backward {
                        return false;
                    }
                    self.p.cursor -= 1;
                    'golab3: loop {
                        'lab4: {
                            if !(self.p.in_grouping_b(&G_V, 97, 121)) {
                                break 'lab4;
                            }
                            break 'golab3;
                        }
                        if self.p.cursor <= self.p.limit_backward {
                            return false;
                        }
                        self.p.cursor -= 1;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Step_1b(&mut self) -> bool {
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
                    if !self.r_R1() {
                        return false;
                    }
                    self.p.slice_from(&[0x0065, 0x0065]);
                    break 'sw1;
                }
                2 => {
                    let mut v_1: i32 = self.p.limit - self.p.cursor;
                    'golab0: loop {
                        'lab1: {
                            if !(self.p.in_grouping_b(&G_V, 97, 121)) {
                                break 'lab1;
                            }
                            break 'golab0;
                        }
                        if self.p.cursor <= self.p.limit_backward {
                            return false;
                        }
                        self.p.cursor -= 1;
                    }
                    self.p.cursor = self.p.limit - v_1;
                    self.p.slice_del();
                    self.p.ket = self.p.cursor;
                    self.p.bra = self.p.cursor;
                    let mut v_3: i32 = self.p.limit - self.p.cursor;
                    among_var = find_among_b(self, &A_3);
                    'sw2: {
                        match among_var {
                            1 => {
                                self.p.slice_from(&[0x0065]);
                                return false;
                            }
                            2 => {
                                {
                                    let mut v_4: i32 = self.p.limit - self.p.cursor;
                                    'lab2: {
                                        if !(self.p.in_grouping_b(&G_AEO, 97, 111)) {
                                            break 'lab2;
                                        }
                                        if self.p.cursor > self.p.limit_backward {
                                            break 'lab2;
                                        }
                                        return false;
                                    }
                                    self.p.cursor = self.p.limit - v_4;
                                }
                                break 'sw2;
                            }
                            3 => {
                                if self.p.cursor != self.I_p1 {
                                    return false;
                                }
                                let mut v_5: i32 = self.p.limit - self.p.cursor;
                                if !self.r_shortv() {
                                    return false;
                                }
                                self.p.cursor = self.p.limit - v_5;
                                self.p.slice_from(&[0x0065]);
                                return false;
                            }
                            _ => {}
                        }
                    }
                    self.p.cursor = self.p.limit - v_3;
                    self.p.ket = self.p.cursor;
                    if self.p.cursor <= self.p.limit_backward {
                        return false;
                    }
                    self.p.cursor -= 1;
                    self.p.bra = self.p.cursor;
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Step_1c(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                if !(self.p.eq_s_b(&[0x0079])) {
                    break 'lab1;
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            if !(self.p.eq_s_b(&[0x0059])) {
                return false;
            }
        }
        self.p.bra = self.p.cursor;
        if !(self.p.out_grouping_b(&G_V, 97, 121)) {
            return false;
        }
        'lab2: {
            if self.p.cursor > self.p.limit_backward {
                break 'lab2;
            }
            return false;
        }
        self.p.slice_from(&[0x0069]);
        return true;
    }

    fn r_Step_2(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_5);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x006F, 0x006E]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0065, 0x006E, 0x0063, 0x0065]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0061, 0x006E, 0x0063, 0x0065]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0061, 0x0062, 0x006C, 0x0065]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0065, 0x006E, 0x0074]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0069, 0x007A, 0x0065]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x0061, 0x0074, 0x0065]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0061, 0x006C]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0066, 0x0075, 0x006C]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x006F, 0x0075, 0x0073]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x0069, 0x0076, 0x0065]);
                    break 'sw1;
                }
                12 => {
                    self.p.slice_from(&[0x0062, 0x006C, 0x0065]);
                    break 'sw1;
                }
                13 => {
                    if !(self.p.eq_s_b(&[0x006C])) {
                        return false;
                    }
                    self.p.slice_from(&[0x006F, 0x0067]);
                    break 'sw1;
                }
                14 => {
                    self.p.slice_from(&[0x006C, 0x0065, 0x0073, 0x0073]);
                    break 'sw1;
                }
                15 => {
                    if !(self.p.in_grouping_b(&G_VALID_LI, 99, 116)) {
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

    fn r_Step_3(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_6);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x006F, 0x006E]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0061, 0x0074, 0x0065]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0061, 0x006C]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0069, 0x0063]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                6 => {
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

    fn r_Step_4(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_7);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R2() {
            return false;
        }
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
                            if !(self.p.eq_s_b(&[0x0073])) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        if !(self.p.eq_s_b(&[0x0074])) {
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_Step_5(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_8);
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
                            if !self.r_R2() {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        if !self.r_R1() {
                            return false;
                        }
                        {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if !self.r_shortv() {
                                    break 'lab2;
                                }
                                return false;
                            }
                            self.p.cursor = self.p.limit - v_2;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !self.r_R2() {
                        return false;
                    }
                    if !(self.p.eq_s_b(&[0x006C])) {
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

    fn r_exception2(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_9) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if self.p.cursor > self.p.limit_backward {
            return false;
        }
        return true;
    }

    fn r_exception1(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.bra = self.p.cursor;
        among_var = find_among(self, &A_10);
        if among_var == 0 {
            return false;
        }
        self.p.ket = self.p.cursor;
        if self.p.cursor < self.p.limit {
            return false;
        }
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0073, 0x006B, 0x0069]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0073, 0x006B, 0x0079]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0064, 0x0069, 0x0065]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x006C, 0x0069, 0x0065]);
                    break 'sw1;
                }
                5 => {
                    self.p.slice_from(&[0x0074, 0x0069, 0x0065]);
                    break 'sw1;
                }
                6 => {
                    self.p.slice_from(&[0x0069, 0x0064, 0x006C]);
                    break 'sw1;
                }
                7 => {
                    self.p.slice_from(&[0x0067, 0x0065, 0x006E, 0x0074, 0x006C]);
                    break 'sw1;
                }
                8 => {
                    self.p.slice_from(&[0x0075, 0x0067, 0x006C, 0x0069]);
                    break 'sw1;
                }
                9 => {
                    self.p.slice_from(&[0x0065, 0x0061, 0x0072, 0x006C, 0x0069]);
                    break 'sw1;
                }
                10 => {
                    self.p.slice_from(&[0x006F, 0x006E, 0x006C, 0x0069]);
                    break 'sw1;
                }
                11 => {
                    self.p.slice_from(&[0x0073, 0x0069, 0x006E, 0x0067, 0x006C]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_postlude(&mut self) -> bool {
        if !(self.B_Y_found) {
            return false;
        }
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                'golab1: loop {
                    let mut v_2: i32 = self.p.cursor;
                    'lab2: {
                        self.p.bra = self.p.cursor;
                        if !(self.p.eq_s(&[0x0059])) {
                            break 'lab2;
                        }
                        self.p.ket = self.p.cursor;
                        self.p.cursor = v_2;
                        break 'golab1;
                    }
                    self.p.cursor = v_2;
                    if self.p.cursor >= self.p.limit {
                        break 'lab0;
                    }
                    self.p.cursor += 1;
                }
                self.p.slice_from(&[0x0079]);
                continue 'lp1;
            }
            self.p.cursor = v_1;
            break 'lp1;
        }
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        'lab0: {
            let mut v_1: i32 = self.p.cursor;
            'lab1: {
                if !self.r_exception1() {
                    break 'lab1;
                }
                break 'lab0;
            }
            self.p.cursor = v_1;
            'lab2: {
                {
                    let mut v_2: i32 = self.p.cursor;
                    'lab3: {
                        {
                            let mut c: i32 = self.p.cursor + 3;
                            if c > self.p.limit {
                                break 'lab3;
                            }
                            self.p.cursor = c;
                        }
                        break 'lab2;
                    }
                    self.p.cursor = v_2;
                }
                break 'lab0;
            }
            self.p.cursor = v_1;
            self.r_prelude();
            self.r_mark_regions();
            self.p.limit_backward = self.p.cursor;
            self.p.cursor = self.p.limit;
            let mut v_5: i32 = self.p.limit - self.p.cursor;
            self.r_Step_1a();
            self.p.cursor = self.p.limit - v_5;
            'lab4: {
                let mut v_6: i32 = self.p.limit - self.p.cursor;
                'lab5: {
                    if !self.r_exception2() {
                        break 'lab5;
                    }
                    break 'lab4;
                }
                self.p.cursor = self.p.limit - v_6;
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                self.r_Step_1b();
                self.p.cursor = self.p.limit - v_7;
                let mut v_8: i32 = self.p.limit - self.p.cursor;
                self.r_Step_1c();
                self.p.cursor = self.p.limit - v_8;
                let mut v_9: i32 = self.p.limit - self.p.cursor;
                self.r_Step_2();
                self.p.cursor = self.p.limit - v_9;
                let mut v_10: i32 = self.p.limit - self.p.cursor;
                self.r_Step_3();
                self.p.cursor = self.p.limit - v_10;
                let mut v_11: i32 = self.p.limit - self.p.cursor;
                self.r_Step_4();
                self.p.cursor = self.p.limit - v_11;
                let mut v_12: i32 = self.p.limit - self.p.cursor;
                self.r_Step_5();
                self.p.cursor = self.p.limit - v_12;
            }
            self.p.cursor = self.p.limit_backward;
            let mut v_13: i32 = self.p.cursor;
            self.r_postlude();
            self.p.cursor = v_13;
        }
        return true;
    }
}
