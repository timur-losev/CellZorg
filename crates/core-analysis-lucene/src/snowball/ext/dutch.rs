// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/DutchStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct DutchStemmer {
    p: Program,
    I_p2: i32,
    I_p1: i32,
    B_e_found: bool,
}

impl Stemmer for DutchStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = DutchStemmer { p: Program::new(word), I_p2: 0, I_p1: 0, B_e_found: false };
    s.stem();
    s.p.current
}

static A_0: [Among<DutchStemmer>; 11] = [
    Among { s: &[], substring_i: -1, result: 6, method: None },
    Among { s: &[0x00E1], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00E4], substring_i: 0, result: 1, method: None },
    Among { s: &[0x00E9], substring_i: 0, result: 2, method: None },
    Among { s: &[0x00EB], substring_i: 0, result: 2, method: None },
    Among { s: &[0x00ED], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00EF], substring_i: 0, result: 3, method: None },
    Among { s: &[0x00F3], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00F6], substring_i: 0, result: 4, method: None },
    Among { s: &[0x00FA], substring_i: 0, result: 5, method: None },
    Among { s: &[0x00FC], substring_i: 0, result: 5, method: None },
];

static A_1: [Among<DutchStemmer>; 3] = [
    Among { s: &[], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0049], substring_i: 0, result: 2, method: None },
    Among { s: &[0x0059], substring_i: 0, result: 1, method: None },
];

static A_2: [Among<DutchStemmer>; 3] = [
    Among { s: &[0x0064, 0x0064], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006B, 0x006B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0074, 0x0074], substring_i: -1, result: -1, method: None },
];

static A_3: [Among<DutchStemmer>; 5] = [
    Among { s: &[0x0065, 0x006E, 0x0065], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0073, 0x0065], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0065, 0x006E], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0068, 0x0065, 0x0064, 0x0065, 0x006E], substring_i: 2, result: 1, method: None },
    Among { s: &[0x0073], substring_i: -1, result: 3, method: None },
];

static A_4: [Among<DutchStemmer>; 6] = [
    Among { s: &[0x0065, 0x006E, 0x0064], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0069, 0x0067], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0069, 0x006E, 0x0067], substring_i: -1, result: 1, method: None },
    Among { s: &[0x006C, 0x0069, 0x006A, 0x006B], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0062, 0x0061, 0x0061, 0x0072], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0062, 0x0061, 0x0072], substring_i: -1, result: 5, method: None },
];

static A_5: [Among<DutchStemmer>; 4] = [
    Among { s: &[0x0061, 0x0061], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0065, 0x0065], substring_i: -1, result: -1, method: None },
    Among { s: &[0x006F, 0x006F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0075, 0x0075], substring_i: -1, result: -1, method: None },
];

static G_V: [u16; 17] = [17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128];
static G_V_I: [u16; 20] = [1, 0, 0, 17, 65, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128];
static G_V_J: [u16; 17] = [17, 67, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128];

impl DutchStemmer {
    fn r_prelude(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.cursor;
        'lp1: loop {
            let mut v_2: i32 = self.p.cursor;
            'lab0: {
                self.p.bra = self.p.cursor;
                among_var = find_among(self, &A_0);
                self.p.ket = self.p.cursor;
                'sw2: {
                    match among_var {
                        1 => {
                            self.p.slice_from(&[0x0061]);
                            break 'sw2;
                        }
                        2 => {
                            self.p.slice_from(&[0x0065]);
                            break 'sw2;
                        }
                        3 => {
                            self.p.slice_from(&[0x0069]);
                            break 'sw2;
                        }
                        4 => {
                            self.p.slice_from(&[0x006F]);
                            break 'sw2;
                        }
                        5 => {
                            self.p.slice_from(&[0x0075]);
                            break 'sw2;
                        }
                        6 => {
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
            self.p.cursor = v_2;
            break 'lp1;
        }
        self.p.cursor = v_1;
        let mut v_3: i32 = self.p.cursor;
        'lab1: {
            self.p.bra = self.p.cursor;
            if !(self.p.eq_s(&[0x0079])) {
                self.p.cursor = v_3;
                break 'lab1;
            }
            self.p.ket = self.p.cursor;
            self.p.slice_from(&[0x0059]);
        }
        'lp3: loop {
            let mut v_4: i32 = self.p.cursor;
            'lab2: {
                'golab3: loop {
                    let mut v_5: i32 = self.p.cursor;
                    'lab4: {
                        if !(self.p.in_grouping(&G_V, 97, 232)) {
                            break 'lab4;
                        }
                        self.p.bra = self.p.cursor;
                        'lab5: {
                            let mut v_6: i32 = self.p.cursor;
                            'lab6: {
                                if !(self.p.eq_s(&[0x0069])) {
                                    break 'lab6;
                                }
                                self.p.ket = self.p.cursor;
                                if !(self.p.in_grouping(&G_V, 97, 232)) {
                                    break 'lab6;
                                }
                                self.p.slice_from(&[0x0049]);
                                break 'lab5;
                            }
                            self.p.cursor = v_6;
                            if !(self.p.eq_s(&[0x0079])) {
                                break 'lab4;
                            }
                            self.p.ket = self.p.cursor;
                            self.p.slice_from(&[0x0059]);
                        }
                        self.p.cursor = v_5;
                        break 'golab3;
                    }
                    self.p.cursor = v_5;
                    if self.p.cursor >= self.p.limit {
                        break 'lab2;
                    }
                    self.p.cursor += 1;
                }
                continue 'lp3;
            }
            self.p.cursor = v_4;
            break 'lp3;
        }
        return true;
    }

    fn r_mark_regions(&mut self) -> bool {
        self.I_p1 = self.p.limit;
        self.I_p2 = self.p.limit;
        'golab0: loop {
            'lab1: {
                if !(self.p.in_grouping(&G_V, 97, 232)) {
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
                if !(self.p.out_grouping(&G_V, 97, 232)) {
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
            if self.I_p1 >= 3 {
                break 'lab4;
            }
            self.I_p1 = 3;
        }
        'golab5: loop {
            'lab6: {
                if !(self.p.in_grouping(&G_V, 97, 232)) {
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
                if !(self.p.out_grouping(&G_V, 97, 232)) {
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
                            self.p.slice_from(&[0x0069]);
                            break 'sw2;
                        }
                        3 => {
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

    fn r_undouble(&mut self) -> bool {
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        if find_among_b(self, &A_2) == 0 {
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

    fn r_e_ending(&mut self) -> bool {
        self.B_e_found = false;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x0065])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R1() {
            return false;
        }
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        if !(self.p.out_grouping_b(&G_V, 97, 232)) {
            return false;
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.slice_del();
        self.B_e_found = true;
        if !self.r_undouble() {
            return false;
        }
        return true;
    }

    fn r_en_ending(&mut self) -> bool {
        if !self.r_R1() {
            return false;
        }
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        if !(self.p.out_grouping_b(&G_V, 97, 232)) {
            return false;
        }
        self.p.cursor = self.p.limit - v_1;
        {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            'lab0: {
                if !(self.p.eq_s_b(&[0x0067, 0x0065, 0x006D])) {
                    break 'lab0;
                }
                return false;
            }
            self.p.cursor = self.p.limit - v_2;
        }
        self.p.slice_del();
        if !self.r_undouble() {
            return false;
        }
        return true;
    }

    fn r_standard_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_3);
            if among_var == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            'sw1: {
                match among_var {
                    1 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        self.p.slice_from(&[0x0068, 0x0065, 0x0069, 0x0064]);
                        break 'sw1;
                    }
                    2 => {
                        if !self.r_en_ending() {
                            break 'lab0;
                        }
                        break 'sw1;
                    }
                    3 => {
                        if !self.r_R1() {
                            break 'lab0;
                        }
                        if !(self.p.out_grouping_b(&G_V_J, 97, 232)) {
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
        let mut v_2: i32 = self.p.limit - self.p.cursor;
        self.r_e_ending();
        self.p.cursor = self.p.limit - v_2;
        let mut v_3: i32 = self.p.limit - self.p.cursor;
        'lab1: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0068, 0x0065, 0x0069, 0x0064])) {
                break 'lab1;
            }
            self.p.bra = self.p.cursor;
            if !self.r_R2() {
                break 'lab1;
            }
            {
                let mut v_4: i32 = self.p.limit - self.p.cursor;
                'lab2: {
                    if !(self.p.eq_s_b(&[0x0063])) {
                        break 'lab2;
                    }
                    break 'lab1;
                }
                self.p.cursor = self.p.limit - v_4;
            }
            self.p.slice_del();
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0065, 0x006E])) {
                break 'lab1;
            }
            self.p.bra = self.p.cursor;
            if !self.r_en_ending() {
                break 'lab1;
            }
        }
        self.p.cursor = self.p.limit - v_3;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        'lab3: {
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_4);
            if among_var == 0 {
                break 'lab3;
            }
            self.p.bra = self.p.cursor;
            'sw2: {
                match among_var {
                    1 => {
                        if !self.r_R2() {
                            break 'lab3;
                        }
                        self.p.slice_del();
                        'lab4: {
                            let mut v_6: i32 = self.p.limit - self.p.cursor;
                            'lab5: {
                                self.p.ket = self.p.cursor;
                                if !(self.p.eq_s_b(&[0x0069, 0x0067])) {
                                    break 'lab5;
                                }
                                self.p.bra = self.p.cursor;
                                if !self.r_R2() {
                                    break 'lab5;
                                }
                                {
                                    let mut v_7: i32 = self.p.limit - self.p.cursor;
                                    'lab6: {
                                        if !(self.p.eq_s_b(&[0x0065])) {
                                            break 'lab6;
                                        }
                                        break 'lab5;
                                    }
                                    self.p.cursor = self.p.limit - v_7;
                                }
                                self.p.slice_del();
                                break 'lab4;
                            }
                            self.p.cursor = self.p.limit - v_6;
                            if !self.r_undouble() {
                                break 'lab3;
                            }
                        }
                        break 'sw2;
                    }
                    2 => {
                        if !self.r_R2() {
                            break 'lab3;
                        }
                        {
                            let mut v_8: i32 = self.p.limit - self.p.cursor;
                            'lab7: {
                                if !(self.p.eq_s_b(&[0x0065])) {
                                    break 'lab7;
                                }
                                break 'lab3;
                            }
                            self.p.cursor = self.p.limit - v_8;
                        }
                        self.p.slice_del();
                        break 'sw2;
                    }
                    3 => {
                        if !self.r_R2() {
                            break 'lab3;
                        }
                        self.p.slice_del();
                        if !self.r_e_ending() {
                            break 'lab3;
                        }
                        break 'sw2;
                    }
                    4 => {
                        if !self.r_R2() {
                            break 'lab3;
                        }
                        self.p.slice_del();
                        break 'sw2;
                    }
                    5 => {
                        if !self.r_R2() {
                            break 'lab3;
                        }
                        if !(self.B_e_found) {
                            break 'lab3;
                        }
                        self.p.slice_del();
                        break 'sw2;
                    }
                    _ => {}
                }
            }
        }
        self.p.cursor = self.p.limit - v_5;
        let mut v_9: i32 = self.p.limit - self.p.cursor;
        'lab8: {
            if !(self.p.out_grouping_b(&G_V_I, 73, 232)) {
                break 'lab8;
            }
            let mut v_10: i32 = self.p.limit - self.p.cursor;
            if find_among_b(self, &A_5) == 0 {
                break 'lab8;
            }
            if !(self.p.out_grouping_b(&G_V, 97, 232)) {
                break 'lab8;
            }
            self.p.cursor = self.p.limit - v_10;
            self.p.ket = self.p.cursor;
            if self.p.cursor <= self.p.limit_backward {
                break 'lab8;
            }
            self.p.cursor -= 1;
            self.p.bra = self.p.cursor;
            self.p.slice_del();
        }
        self.p.cursor = self.p.limit - v_9;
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
