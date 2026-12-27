// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/ArmenianStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct ArmenianStemmer {
    p: Program,
    I_p2: i32,
    I_pV: i32,
}

impl Stemmer for ArmenianStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = ArmenianStemmer { p: Program::new(word), I_p2: 0, I_pV: 0 };
    s.stem();
    s.p.current
}

static A_0: [Among<ArmenianStemmer>; 23] = [
    Among { s: &[0x0580, 0x0578, 0x0580, 0x0564], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0578, 0x0580, 0x0564], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x056F, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0580, 0x0561, 0x056F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0572], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x056F, 0x0561, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0580, 0x0561, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x056F, 0x0565, 0x0576], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0565, 0x0576], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0578, 0x0580, 0x0567, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056B, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0563, 0x056B, 0x0576], substring_i: 12, result: 1, method: None },
    Among { s: &[0x0578, 0x057E, 0x056B, 0x0576], substring_i: 12, result: 1, method: None },
    Among { s: &[0x056C, 0x0561, 0x0575, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0578, 0x0582, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057A, 0x0565, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056B, 0x057E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x057F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x057E, 0x0565, 0x057F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056F, 0x0578, 0x057F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0562, 0x0561, 0x0580], substring_i: -1, result: 1, method: None },
];

static A_1: [Among<ArmenianStemmer>; 71] = [
    Among { s: &[0x0561], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x0561], substring_i: 0, result: 1, method: None },
    Among { s: &[0x057E, 0x0565], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x0581, 0x056B], substring_i: 6, result: 1, method: None },
    Among { s: &[0x0561, 0x056C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0568, 0x0561, 0x056C], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0561, 0x056C], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0565, 0x0576, 0x0561, 0x056C], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0576, 0x0561, 0x056C], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0565, 0x056C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0568, 0x0565, 0x056C], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x056C], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0581, 0x0576, 0x0565, 0x056C], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x0576, 0x0565, 0x056C], substring_i: 16, result: 1, method: None },
    Among { s: &[0x0579, 0x0565, 0x056C], substring_i: 13, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x056C], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x057E, 0x0565, 0x056C], substring_i: 19, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x057E, 0x0565, 0x056C], substring_i: 19, result: 1, method: None },
    Among { s: &[0x057F, 0x0565, 0x056C], substring_i: 13, result: 1, method: None },
    Among { s: &[0x0561, 0x057F, 0x0565, 0x056C], substring_i: 22, result: 1, method: None },
    Among { s: &[0x0578, 0x057F, 0x0565, 0x056C], substring_i: 22, result: 1, method: None },
    Among { s: &[0x056F, 0x0578, 0x057F, 0x0565, 0x056C], substring_i: 24, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x056E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0574], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0578, 0x0582, 0x0574], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0561, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0581, 0x0561, 0x0576], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561, 0x0576], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x056B, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x056B, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x056B, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x0581, 0x056B, 0x0576], substring_i: 34, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x056B, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x056C, 0x056B, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x057E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561, 0x057E], substring_i: 38, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x0561, 0x057E], substring_i: 38, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x0578, 0x057E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x056C, 0x0578, 0x057E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561, 0x0580], substring_i: 43, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x0561, 0x0580], substring_i: 43, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x056B, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x056B, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x056B, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x0581, 0x056B, 0x0580], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0561, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x0565, 0x0581], substring_i: 51, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x0578, 0x0582, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x056C, 0x0578, 0x0582, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x0578, 0x0582], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x056C, 0x0578, 0x0582], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0581, 0x0561, 0x0584], substring_i: 57, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561, 0x0584], substring_i: 58, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x056B, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x056B, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x056B, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x0581, 0x056B, 0x0584], substring_i: 62, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0581, 0x0561, 0x0576, 0x0584], substring_i: 64, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0561, 0x0576, 0x0584], substring_i: 65, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x0580, 0x056B, 0x0576, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0581, 0x056B, 0x0576, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0581, 0x056B, 0x0576, 0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0565, 0x0581, 0x056B, 0x0576, 0x0584], substring_i: 69, result: 1, method: None },
];

static A_2: [Among<ArmenianStemmer>; 40] = [
    Among { s: &[0x0578, 0x0580, 0x0564], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0575, 0x0569], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0570, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0581, 0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056B, 0x056C], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x056F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0575, 0x0561, 0x056F], substring_i: 5, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0561, 0x056F], substring_i: 5, result: 1, method: None },
    Among { s: &[0x056B, 0x056F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x056F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057A, 0x0561, 0x0576], substring_i: 10, result: 1, method: None },
    Among { s: &[0x057D, 0x057F, 0x0561, 0x0576], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0561, 0x0580, 0x0561, 0x0576], substring_i: 10, result: 1, method: None },
    Among { s: &[0x0565, 0x0572, 0x0567, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0575, 0x0578, 0x0582, 0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0578, 0x0582, 0x0576], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0561, 0x056E, 0x0578], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056B, 0x0579], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x057D, 0x057F], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0563, 0x0561, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0578, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x057E, 0x0578, 0x0580], substring_i: 22, result: 1, method: None },
    Among { s: &[0x0578, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0585, 0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0584], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0579, 0x0565, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x056B, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0561, 0x056C, 0x056B, 0x0584], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x056B, 0x0584], substring_i: 29, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x056E, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0575, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0565, 0x0576, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0578, 0x0576, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0576, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0574, 0x0578, 0x0582, 0x0576, 0x0584], substring_i: 36, result: 1, method: None },
    Among { s: &[0x056B, 0x0579, 0x0584], substring_i: 27, result: 1, method: None },
    Among { s: &[0x0561, 0x0580, 0x0584], substring_i: 27, result: 1, method: None },
];

static A_3: [Among<ArmenianStemmer>; 57] = [
    Among { s: &[0x057D, 0x0561], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0561], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0574, 0x0562], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0564], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0564], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0561, 0x0576, 0x0564], substring_i: 4, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x0576, 0x0564], substring_i: 4, result: 1, method: None },
    Among { s: &[0x0578, 0x057B, 0x0564], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0564], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x0564], substring_i: 8, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0564], substring_i: 3, result: 1, method: None },
    Among { s: &[0x0568], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0568], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0561, 0x0576, 0x0568], substring_i: 12, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x0576, 0x0568], substring_i: 12, result: 1, method: None },
    Among { s: &[0x0578, 0x057B, 0x0568], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0568], substring_i: 11, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x0568], substring_i: 16, result: 1, method: None },
    Among { s: &[0x056B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x056B], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x056B], substring_i: 18, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x056B], substring_i: 20, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0578, 0x0582, 0x0574], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0578, 0x0582, 0x0574], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x0578, 0x0582, 0x0574], substring_i: 23, result: 1, method: None },
    Among { s: &[0x0576], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0561, 0x0576], substring_i: 26, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x0576], substring_i: 26, result: 1, method: None },
    Among { s: &[0x056B, 0x0576], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x056B, 0x0576], substring_i: 29, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x056B, 0x0576], substring_i: 30, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0561, 0x0576, 0x0576], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0576], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x0576], substring_i: 33, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0576], substring_i: 25, result: 1, method: None },
    Among { s: &[0x0578, 0x057B], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0569, 0x0575, 0x0561, 0x0576, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x0576, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x057B, 0x057D], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0578, 0x057E], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0561, 0x0576, 0x0578, 0x057E], substring_i: 40, result: 1, method: None },
    Among { s: &[0x057E, 0x0578, 0x057E], substring_i: 40, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x0578, 0x057E], substring_i: 40, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x0578, 0x057E], substring_i: 43, result: 1, method: None },
    Among { s: &[0x0565, 0x0580], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580], substring_i: 45, result: 1, method: None },
    Among { s: &[0x0581], substring_i: -1, result: 1, method: None },
    Among { s: &[0x056B, 0x0581], substring_i: 47, result: 1, method: None },
    Among { s: &[0x057E, 0x0561, 0x0576, 0x056B, 0x0581], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0578, 0x057B, 0x056B, 0x0581], substring_i: 48, result: 1, method: None },
    Among { s: &[0x057E, 0x056B, 0x0581], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0565, 0x0580, 0x056B, 0x0581], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0576, 0x0565, 0x0580, 0x056B, 0x0581], substring_i: 52, result: 1, method: None },
    Among { s: &[0x0581, 0x056B, 0x0581], substring_i: 48, result: 1, method: None },
    Among { s: &[0x0578, 0x0581], substring_i: 47, result: 1, method: None },
    Among { s: &[0x0578, 0x0582, 0x0581], substring_i: 47, result: 1, method: None },
];

static G_V: [u16; 5] = [209, 4, 128, 0, 18];

impl ArmenianStemmer {
    fn r_mark_regions(&mut self) -> bool {
        self.I_pV = self.p.limit;
        self.I_p2 = self.p.limit;
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'golab1: loop {
                'lab2: {
                    if !(self.p.in_grouping(&G_V, 1377, 1413)) {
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
                    if !(self.p.out_grouping(&G_V, 1377, 1413)) {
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
                    if !(self.p.in_grouping(&G_V, 1377, 1413)) {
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
                    if !(self.p.out_grouping(&G_V, 1377, 1413)) {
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

    fn r_adjective(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_0) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_verb(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_1) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_noun(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_2) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        return true;
    }

    fn r_ending(&mut self) -> bool {
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_3) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        if !self.r_R2() {
            return false;
        }
        self.p.slice_del();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.r_mark_regions();
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        if self.p.cursor < self.I_pV {
            return false;
        }
        let mut v_3: i32 = self.p.limit_backward;
        self.p.limit_backward = self.I_pV;
        let mut v_4: i32 = self.p.limit - self.p.cursor;
        self.r_ending();
        self.p.cursor = self.p.limit - v_4;
        let mut v_5: i32 = self.p.limit - self.p.cursor;
        self.r_verb();
        self.p.cursor = self.p.limit - v_5;
        let mut v_6: i32 = self.p.limit - self.p.cursor;
        self.r_adjective();
        self.p.cursor = self.p.limit - v_6;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        self.r_noun();
        self.p.cursor = self.p.limit - v_7;
        self.p.limit_backward = v_3;
        self.p.cursor = self.p.limit_backward;
        return true;
    }
}
