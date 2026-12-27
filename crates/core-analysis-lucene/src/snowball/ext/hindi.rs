// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/HindiStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct HindiStemmer {
    p: Program,
}

impl Stemmer for HindiStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = HindiStemmer { p: Program::new(word) };
    s.stem();
    s.p.current
}

static A_0: [Among<HindiStemmer>; 132] = [
    Among { s: &[0x0906, 0x0901], substring_i: -1, result: -1, method: None },
    Among { s: &[0x093E, 0x0901], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0907, 0x092F, 0x093E, 0x0901], substring_i: 1, result: -1, method: None },
    Among { s: &[0x0906, 0x0907, 0x092F, 0x093E, 0x0901], substring_i: 2, result: -1, method: None },
    Among { s: &[0x093E, 0x0907, 0x092F, 0x093E, 0x0901], substring_i: 2, result: -1, method: None },
    Among { s: &[0x093F, 0x092F, 0x093E, 0x0901], substring_i: 1, result: -1, method: None },
    Among { s: &[0x0906, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0909, 0x0906, 0x0902], substring_i: 6, result: -1, method: None },
    Among { s: &[0x0941, 0x0906, 0x0902], substring_i: 6, result: -1, method: None },
    Among { s: &[0x0908, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x0908, 0x0902], substring_i: 9, result: -1, method: None },
    Among { s: &[0x093E, 0x0908, 0x0902], substring_i: 9, result: -1, method: None },
    Among { s: &[0x090F, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x090F, 0x0902], substring_i: 12, result: -1, method: None },
    Among { s: &[0x0909, 0x090F, 0x0902], substring_i: 12, result: -1, method: None },
    Among { s: &[0x093E, 0x090F, 0x0902], substring_i: 12, result: -1, method: None },
    Among { s: &[0x0924, 0x093E, 0x090F, 0x0902], substring_i: 15, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x093E, 0x090F, 0x0902], substring_i: 16, result: -1, method: None },
    Among { s: &[0x0928, 0x093E, 0x090F, 0x0902], substring_i: 15, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0928, 0x093E, 0x090F, 0x0902], substring_i: 18, result: -1, method: None },
    Among { s: &[0x0941, 0x090F, 0x0902], substring_i: 12, result: -1, method: None },
    Among { s: &[0x0913, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x0913, 0x0902], substring_i: 21, result: -1, method: None },
    Among { s: &[0x0909, 0x0913, 0x0902], substring_i: 21, result: -1, method: None },
    Among { s: &[0x093E, 0x0913, 0x0902], substring_i: 21, result: -1, method: None },
    Among { s: &[0x0924, 0x093E, 0x0913, 0x0902], substring_i: 24, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x093E, 0x0913, 0x0902], substring_i: 25, result: -1, method: None },
    Among { s: &[0x0928, 0x093E, 0x0913, 0x0902], substring_i: 24, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0928, 0x093E, 0x0913, 0x0902], substring_i: 27, result: -1, method: None },
    Among { s: &[0x0941, 0x0913, 0x0902], substring_i: 21, result: -1, method: None },
    Among { s: &[0x093E, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0907, 0x092F, 0x093E, 0x0902], substring_i: 30, result: -1, method: None },
    Among { s: &[0x0906, 0x0907, 0x092F, 0x093E, 0x0902], substring_i: 31, result: -1, method: None },
    Among { s: &[0x093E, 0x0907, 0x092F, 0x093E, 0x0902], substring_i: 31, result: -1, method: None },
    Among { s: &[0x093F, 0x092F, 0x093E, 0x0902], substring_i: 30, result: -1, method: None },
    Among { s: &[0x0940, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0924, 0x0940, 0x0902], substring_i: 35, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x0940, 0x0902], substring_i: 36, result: -1, method: None },
    Among { s: &[0x0906, 0x0924, 0x0940, 0x0902], substring_i: 36, result: -1, method: None },
    Among { s: &[0x093E, 0x0924, 0x0940, 0x0902], substring_i: 36, result: -1, method: None },
    Among { s: &[0x0947, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x094B, 0x0902], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0907, 0x092F, 0x094B, 0x0902], substring_i: 41, result: -1, method: None },
    Among { s: &[0x0906, 0x0907, 0x092F, 0x094B, 0x0902], substring_i: 42, result: -1, method: None },
    Among { s: &[0x093E, 0x0907, 0x092F, 0x094B, 0x0902], substring_i: 42, result: -1, method: None },
    Among { s: &[0x093F, 0x092F, 0x094B, 0x0902], substring_i: 41, result: -1, method: None },
    Among { s: &[0x0905], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0907], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0908], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x0908], substring_i: 49, result: -1, method: None },
    Among { s: &[0x093E, 0x0908], substring_i: 49, result: -1, method: None },
    Among { s: &[0x0909], substring_i: -1, result: -1, method: None },
    Among { s: &[0x090A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x090F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x090F], substring_i: 54, result: -1, method: None },
    Among { s: &[0x0907, 0x090F], substring_i: 54, result: -1, method: None },
    Among { s: &[0x0906, 0x0907, 0x090F], substring_i: 56, result: -1, method: None },
    Among { s: &[0x093E, 0x0907, 0x090F], substring_i: 56, result: -1, method: None },
    Among { s: &[0x093E, 0x090F], substring_i: 54, result: -1, method: None },
    Among { s: &[0x093F, 0x090F], substring_i: 54, result: -1, method: None },
    Among { s: &[0x0913], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0906, 0x0913], substring_i: 61, result: -1, method: None },
    Among { s: &[0x093E, 0x0913], substring_i: 61, result: -1, method: None },
    Among { s: &[0x0915, 0x0930], substring_i: -1, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0915, 0x0930], substring_i: 64, result: -1, method: None },
    Among { s: &[0x0906, 0x0915, 0x0930], substring_i: 64, result: -1, method: None },
    Among { s: &[0x093E, 0x0915, 0x0930], substring_i: 64, result: -1, method: None },
    Among { s: &[0x093E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x090A, 0x0902, 0x0917, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x0906, 0x090A, 0x0902, 0x0917, 0x093E], substring_i: 69, result: -1, method: None },
    Among { s: &[0x093E, 0x090A, 0x0902, 0x0917, 0x093E], substring_i: 69, result: -1, method: None },
    Among { s: &[0x0942, 0x0902, 0x0917, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x090F, 0x0917, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x0906, 0x090F, 0x0917, 0x093E], substring_i: 73, result: -1, method: None },
    Among { s: &[0x093E, 0x090F, 0x0917, 0x093E], substring_i: 73, result: -1, method: None },
    Among { s: &[0x0947, 0x0917, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x0924, 0x093E], substring_i: 68, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x093E], substring_i: 77, result: -1, method: None },
    Among { s: &[0x0906, 0x0924, 0x093E], substring_i: 77, result: -1, method: None },
    Among { s: &[0x093E, 0x0924, 0x093E], substring_i: 77, result: -1, method: None },
    Among { s: &[0x0928, 0x093E], substring_i: 68, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0928, 0x093E], substring_i: 81, result: -1, method: None },
    Among { s: &[0x0906, 0x0928, 0x093E], substring_i: 81, result: -1, method: None },
    Among { s: &[0x093E, 0x0928, 0x093E], substring_i: 81, result: -1, method: None },
    Among { s: &[0x0906, 0x092F, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x093E, 0x092F, 0x093E], substring_i: 68, result: -1, method: None },
    Among { s: &[0x093F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0940], substring_i: -1, result: -1, method: None },
    Among { s: &[0x090A, 0x0902, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0906, 0x090A, 0x0902, 0x0917, 0x0940], substring_i: 89, result: -1, method: None },
    Among { s: &[0x093E, 0x090A, 0x0902, 0x0917, 0x0940], substring_i: 89, result: -1, method: None },
    Among { s: &[0x090F, 0x0902, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0906, 0x090F, 0x0902, 0x0917, 0x0940], substring_i: 92, result: -1, method: None },
    Among { s: &[0x093E, 0x090F, 0x0902, 0x0917, 0x0940], substring_i: 92, result: -1, method: None },
    Among { s: &[0x0942, 0x0902, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0947, 0x0902, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x090F, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0906, 0x090F, 0x0917, 0x0940], substring_i: 97, result: -1, method: None },
    Among { s: &[0x093E, 0x090F, 0x0917, 0x0940], substring_i: 97, result: -1, method: None },
    Among { s: &[0x0913, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0906, 0x0913, 0x0917, 0x0940], substring_i: 100, result: -1, method: None },
    Among { s: &[0x093E, 0x0913, 0x0917, 0x0940], substring_i: 100, result: -1, method: None },
    Among { s: &[0x0947, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x094B, 0x0917, 0x0940], substring_i: 88, result: -1, method: None },
    Among { s: &[0x0924, 0x0940], substring_i: 88, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x0940], substring_i: 105, result: -1, method: None },
    Among { s: &[0x0906, 0x0924, 0x0940], substring_i: 105, result: -1, method: None },
    Among { s: &[0x093E, 0x0924, 0x0940], substring_i: 105, result: -1, method: None },
    Among { s: &[0x0928, 0x0940], substring_i: 88, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0928, 0x0940], substring_i: 109, result: -1, method: None },
    Among { s: &[0x0941], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0942], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0947], substring_i: -1, result: -1, method: None },
    Among { s: &[0x090F, 0x0902, 0x0917, 0x0947], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0906, 0x090F, 0x0902, 0x0917, 0x0947], substring_i: 114, result: -1, method: None },
    Among { s: &[0x093E, 0x090F, 0x0902, 0x0917, 0x0947], substring_i: 114, result: -1, method: None },
    Among { s: &[0x0947, 0x0902, 0x0917, 0x0947], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0913, 0x0917, 0x0947], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0906, 0x0913, 0x0917, 0x0947], substring_i: 118, result: -1, method: None },
    Among { s: &[0x093E, 0x0913, 0x0917, 0x0947], substring_i: 118, result: -1, method: None },
    Among { s: &[0x094B, 0x0917, 0x0947], substring_i: 113, result: -1, method: None },
    Among { s: &[0x0924, 0x0947], substring_i: 113, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0924, 0x0947], substring_i: 122, result: -1, method: None },
    Among { s: &[0x0906, 0x0924, 0x0947], substring_i: 122, result: -1, method: None },
    Among { s: &[0x093E, 0x0924, 0x0947], substring_i: 122, result: -1, method: None },
    Among { s: &[0x0928, 0x0947], substring_i: 113, result: -1, method: Some(HindiStemmer::r_CONSONANT as fn(&mut HindiStemmer) -> bool) },
    Among { s: &[0x0905, 0x0928, 0x0947], substring_i: 126, result: -1, method: None },
    Among { s: &[0x0906, 0x0928, 0x0947], substring_i: 126, result: -1, method: None },
    Among { s: &[0x093E, 0x0928, 0x0947], substring_i: 126, result: -1, method: None },
    Among { s: &[0x094B], substring_i: -1, result: -1, method: None },
    Among { s: &[0x094D], substring_i: -1, result: -1, method: None },
];

static G_CONSONANT: [u16; 10] = [255, 255, 255, 255, 159, 0, 0, 0, 248, 7];

impl HindiStemmer {
    fn r_CONSONANT(&mut self) -> bool {
        if !(self.p.in_grouping_b(&G_CONSONANT, 2325, 2399)) {
            return false;
        }
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        if self.p.cursor >= self.p.limit {
            return false;
        }
        self.p.cursor += 1;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_0) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
