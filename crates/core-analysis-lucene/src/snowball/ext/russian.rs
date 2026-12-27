// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/RussianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct RussianStemmer {
    p: Program,
    I_p2: i32,
    I_pV: i32,
}

impl Stemmer for RussianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = RussianStemmer { p: Program::new(word), I_p2: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<RussianStemmer>; 9] = [
    Among { s: &[0x0432], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0432], substring_i: 0, result: 2, method: None },
    Among { s: &[0x044B, 0x0432], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0432, 0x0448, 0x0438], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0432, 0x0448, 0x0438], substring_i: 3, result: 2, method: None },
    Among { s: &[0x044B, 0x0432, 0x0448, 0x0438], substring_i: 3, result: 2, method: None },
    Among { s: &[0x0432, 0x0448, 0x0438, 0x0441, 0x044C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0432, 0x0448, 0x0438, 0x0441, 0x044C], substring_i: 6, result: 2, method: None },
    Among { s: &[0x044B, 0x0432, 0x0448, 0x0438, 0x0441, 0x044C], substring_i: 6, result: 2, method: None },
];

static A_1: [Among<RussianStemmer>; 26] = [
    Among { s: &[0x0435, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044B, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043C, 0x0438], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044B, 0x043C, 0x0438], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044B, 0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044B, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0433, 0x043E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x0433, 0x043E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043C, 0x0443], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x043C, 0x0443], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0445], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044B, 0x0445], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x044E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x044E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0443, 0x044E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044E, 0x044E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0430, 0x044F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044F, 0x044F], substring_i: -1, result: 1, method: None },
];

static A_2: [Among<RussianStemmer>; 8] = [
    Among { s: &[0x0435, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043D, 0x043D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0432, 0x0448], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0432, 0x0448], substring_i: 2, result: 2, method: None },
    Among { s: &[0x044B, 0x0432, 0x0448], substring_i: 2, result: 2, method: None },
    Among { s: &[0x0449], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044E, 0x0449], substring_i: 5, result: 1, method: None },
    Among { s: &[0x0443, 0x044E, 0x0449], substring_i: 6, result: 2, method: None },
];

static A_3: [Among<RussianStemmer>; 2] = [
    Among { s: &[0x0441, 0x044C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0441, 0x044F], substring_i: -1, result: 1, method: None },
];

static A_4: [Among<RussianStemmer>; 46] = [
    Among { s: &[0x043B, 0x0430], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043B, 0x0430], substring_i: 0, result: 2, method: None },
    Among { s: &[0x044B, 0x043B, 0x0430], substring_i: 0, result: 2, method: None },
    Among { s: &[0x043D, 0x0430], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043D, 0x0430], substring_i: 3, result: 2, method: None },
    Among { s: &[0x0435, 0x0442, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0442, 0x0435], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0439, 0x0442, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0439, 0x0442, 0x0435], substring_i: 7, result: 2, method: None },
    Among { s: &[0x0443, 0x0439, 0x0442, 0x0435], substring_i: 7, result: 2, method: None },
    Among { s: &[0x043B, 0x0438], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043B, 0x0438], substring_i: 10, result: 2, method: None },
    Among { s: &[0x044B, 0x043B, 0x0438], substring_i: 10, result: 2, method: None },
    Among { s: &[0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0439], substring_i: 13, result: 2, method: None },
    Among { s: &[0x0443, 0x0439], substring_i: 13, result: 2, method: None },
    Among { s: &[0x043B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043B], substring_i: 16, result: 2, method: None },
    Among { s: &[0x044B, 0x043B], substring_i: 16, result: 2, method: None },
    Among { s: &[0x0435, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043C], substring_i: -1, result: 2, method: None },
    Among { s: &[0x044B, 0x043C], substring_i: -1, result: 2, method: None },
    Among { s: &[0x043D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043D], substring_i: 22, result: 2, method: None },
    Among { s: &[0x043B, 0x043E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x043B, 0x043E], substring_i: 24, result: 2, method: None },
    Among { s: &[0x044B, 0x043B, 0x043E], substring_i: 24, result: 2, method: None },
    Among { s: &[0x043D, 0x043E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043D, 0x043E], substring_i: 27, result: 2, method: None },
    Among { s: &[0x043D, 0x043D, 0x043E], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0435, 0x0442], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0443, 0x0435, 0x0442], substring_i: 30, result: 2, method: None },
    Among { s: &[0x0438, 0x0442], substring_i: -1, result: 2, method: None },
    Among { s: &[0x044B, 0x0442], substring_i: -1, result: 2, method: None },
    Among { s: &[0x044E, 0x0442], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0443, 0x044E, 0x0442], substring_i: 34, result: 2, method: None },
    Among { s: &[0x044F, 0x0442], substring_i: -1, result: 2, method: None },
    Among { s: &[0x043D, 0x044B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043D, 0x044B], substring_i: 37, result: 2, method: None },
    Among { s: &[0x0442, 0x044C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0442, 0x044C], substring_i: 39, result: 2, method: None },
    Among { s: &[0x044B, 0x0442, 0x044C], substring_i: 39, result: 2, method: None },
    Among { s: &[0x0435, 0x0448, 0x044C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0448, 0x044C], substring_i: -1, result: 2, method: None },
    Among { s: &[0x044E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0443, 0x044E], substring_i: 44, result: 2, method: None },
];

static A_5: [Among<RussianStemmer>; 36] = [
    Among { s: &[0x0430], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0432], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x0432], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0435], substring_i: 3, result: 1, method: None },
    Among { s: &[0x044C, 0x0435], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0438], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0438], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0438, 0x0438], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0430, 0x043C, 0x0438], substring_i: 6, result: 1, method: None },
    Among { s: &[0x044F, 0x043C, 0x0438], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0438, 0x044F, 0x043C, 0x0438], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0439], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x0439], substring_i: 12, result: 1, method: None },
    Among { s: &[0x0438, 0x0435, 0x0439], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0438, 0x0439], substring_i: 12, result: 1, method: None },
    Among { s: &[0x043E, 0x0439], substring_i: 12, result: 1, method: None },
    Among { s: &[0x0430, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0435, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x0435, 0x043C], substring_i: 18, result: 1, method: None },
    Among { s: &[0x043E, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044F, 0x043C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x044F, 0x043C], substring_i: 21, result: 1, method: None },
    Among { s: &[0x043E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0443], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0430, 0x0445], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044F, 0x0445], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x044F, 0x0445], substring_i: 26, result: 1, method: None },
    Among { s: &[0x044B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x044E], substring_i: 30, result: 1, method: None },
    Among { s: &[0x044C, 0x044E], substring_i: 30, result: 1, method: None },
    Among { s: &[0x044F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0438, 0x044F], substring_i: 33, result: 1, method: None },
    Among { s: &[0x044C, 0x044F], substring_i: 33, result: 1, method: None },
];

static A_6: [Among<RussianStemmer>; 2] = [
    Among { s: &[0x043E, 0x0441, 0x0442], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043E, 0x0441, 0x0442, 0x044C], substring_i: -1, result: 1, method: None },
];

static A_7: [Among<RussianStemmer>; 4] = [
    Among { s: &[0x0435, 0x0439, 0x0448, 0x0435], substring_i: -1, result: 1, method: None },
    Among { s: &[0x043D], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0435, 0x0439, 0x0448], substring_i: -1, result: 1, method: None },
    Among { s: &[0x044C], substring_i: -1, result: 3, method: None },
];

static G_V: [u16; 4] = [33, 65, 8, 232];

impl RussianStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_pV = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'golab1: loop {
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 1072, 1103)) {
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
                    if !(self.p.out_grouping(&G_V, 1072, 1103)) {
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
                    if !(self.p.in_grouping(&G_V, 1072, 1103)) {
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
                    if !(self.p.out_grouping(&G_V, 1072, 1103)) {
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

    fn r_R2(&mut self) -> bool {
        return self.I_p2 <= self.p.cursor;
    }

    fn r_perfective_gerund(&mut self) -> bool {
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
                    'lab0: {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            if !(self.p.eq_s_b(&[0x0430])) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        if !(self.p.eq_s_b(&[0x044F])) {
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_adjective(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_adjectival(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if !self.r_adjective() {
            return false;
        }
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_2);
            if among_var == 0 {
                self.p.cursor = self.p.limit - v_1;
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            'sw1: {
                match among_var {
                    1 => {
                        'lab1: {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if !(self.p.eq_s_b(&[0x0430])) {
                                    break 'lab2;
                                }
                                break 'lab1;
                            }
                            self.p.cursor = self.p.limit - v_2;
                            if !(self.p.eq_s_b(&[0x044F])) {
                                self.p.cursor = self.p.limit - v_1;
                                break 'lab0;
                            }
                        }
                        self.p.slice_del();
                        break 'sw1;
                    }
                    2 => {
                        self.p.slice_del();
                        break 'sw1;
                    }
                    _ => {}
                }
            }
        }
        return true;
    }

    fn r_reflexive(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_verb(&mut self) -> bool {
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
                    'lab0: {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab1: {
                            if !(self.p.eq_s_b(&[0x0430])) {
                                break 'lab1;
                            }
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        if !(self.p.eq_s_b(&[0x044F])) {
                            return false;
                        }
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_noun(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_5) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_derivational(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_6) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R2() {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    fn r_tidy_up(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_7);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_del();
                    self.p.ket = self.p.cursor;
                    if !(self.p.eq_s_b(&[0x043D])) {
                        return false;
                    }
                    self.p.bra = self.p.cursor;
                    if !(self.p.eq_s_b(&[0x043D])) {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                2 => {
                    if !(self.p.eq_s_b(&[0x043D])) {
                        return false;
                    }
                    self.p.slice_del();
                    break 'sw1;
                }
                3 => {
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
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    'golab2: loop {
                        let mut v_3: i32 = self.p.cursor;
                        'lab3: {
                            self.p.bra = self.p.cursor;
                            if !(self.p.eq_s(&[0x0451])) {
                                break 'lab3;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.cursor = v_3;
                            break 'golab2;
                        }
                        self.p.cursor = v_3;
                        if self.p.cursor >= self.p.limit {
                            break 'lab1;
                        }
                        self.p.cursor += 1;
                    }
                    self.p.slice_from(&[0x0435]);
                    continue 'lp1;
                }
                self.p.cursor = v_2;
                break 'lp1;
            }
        }
        self.p.cursor = v_1;
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        if self.p.cursor < self.I_pV {
            return false;
        }
        let mut v_6: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_pV;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        'lab4: {
            'lab5: {
                let mut v_8: i32 = self.p.limit - self.p.cursor;
                'lab6: {
                    if !self.r_perfective_gerund() {
                        break 'lab6;
                    }
                    break 'lab5;
                }
                self.p.cursor = self.p.limit - v_8;
                let mut v_9: i32 = self.p.limit - self.p.cursor;
                'lab7: {
                    if !self.r_reflexive() {
                        self.p.cursor = self.p.limit - v_9;
                        break 'lab7;
                    }
                }
                'lab8: {
                    let mut v_10: i32 = self.p.limit - self.p.cursor;
                    'lab9: {
                        if !self.r_adjectival() {
                            break 'lab9;
                        }
                        break 'lab8;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    'lab10: {
                        if !self.r_verb() {
                            break 'lab10;
                        }
                        break 'lab8;
                    }
                    self.p.cursor = self.p.limit - v_10;
                    if !self.r_noun() {
                        break 'lab4;
                    }
                }
            }
        }
        self.p.cursor = self.p.limit - v_7;
        let mut v_11: i32 = self.p.limit - self.p.cursor;
        'lab11: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0438])) {
                self.p.cursor = self.p.limit - v_11;
                break 'lab11;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
        }
        let mut v_12: i32 = self.p.limit - self.p.cursor;
        self.r_derivational();
        self.p.cursor = self.p.limit - v_12;
        let mut v_13: i32 = self.p.limit - self.p.cursor;
        self.r_tidy_up();
        self.p.cursor = self.p.limit - v_13;
        self.p.limit_backward = v_6;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
