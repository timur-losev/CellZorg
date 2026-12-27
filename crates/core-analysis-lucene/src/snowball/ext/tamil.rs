// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/ext/TamilStemmer.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{find_among, find_among_b, Among, Program, Stemmer};

pub(crate) struct TamilStemmer {
    p: Program,
    B_found_vetrumai_urupu: bool,
    B_found_a_match: bool,
}

impl Stemmer for TamilStemmer {
    fn program(&mut self) -> &mut Program {
        &mut self.p
    }
}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {
    let mut s = TamilStemmer { p: Program::new(word), B_found_vetrumai_urupu: false, B_found_a_match: false };
    s.stem();
    s.p.current
}

static A_0: [Among<TamilStemmer>; 4] = [
    Among { s: &[0x0BB5, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BB5, 0x0BC2], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0BB5, 0x0BCA], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BB5, 0x0BCB], substring_i: -1, result: 1, method: None },
];

static A_1: [Among<TamilStemmer>; 10] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B99], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA8], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB5], substring_i: -1, result: -1, method: None },
];

static A_2: [Among<TamilStemmer>; 3] = [
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_3: [Among<TamilStemmer>; 8] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_4: [Among<TamilStemmer>; 3] = [
    Among { s: &[], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BC8], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0BCD], substring_i: 0, result: 1, method: None },
];

static A_5: [Among<TamilStemmer>; 17] = [
    Among { s: &[0x0BA8, 0x0BCD, 0x0BA4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB5], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9, 0x0BC1], substring_i: -1, result: 8, method: None },
    Among { s: &[0x0BC1, 0x0B95, 0x0BCD], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0BC1, 0x0B95, 0x0BCD, 0x0B95, 0x0BCD], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0B9F, 0x0BCD, 0x0B95, 0x0BCD], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BB1, 0x0BCD, 0x0B95, 0x0BCD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0B99, 0x0BCD], substring_i: -1, result: 9, method: None },
    Among { s: &[0x0B9F, 0x0BCD, 0x0B9F, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA4, 0x0BCD, 0x0BA4, 0x0BCD], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0BA8, 0x0BCD, 0x0BA4, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA8, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0B9F, 0x0BCD, 0x0BAA, 0x0BCD], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAF, 0x0BCD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BA9, 0x0BCD, 0x0BB1, 0x0BCD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0BB5, 0x0BCD], substring_i: -1, result: 1, method: None },
];

static A_6: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB1], substring_i: -1, result: -1, method: None },
];

static A_7: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB1], substring_i: -1, result: -1, method: None },
];

static A_8: [Among<TamilStemmer>; 11] = [
    Among { s: &[0x0B9E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA3], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA8], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA9], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB3], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB5], substring_i: -1, result: -1, method: None },
];

static A_9: [Among<TamilStemmer>; 9] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BCD], substring_i: -1, result: -1, method: None },
];

static A_10: [Among<TamilStemmer>; 3] = [
    Among { s: &[0x0B85], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B87], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B89], substring_i: -1, result: -1, method: None },
];

static A_11: [Among<TamilStemmer>; 10] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B99], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA8], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB5], substring_i: -1, result: -1, method: None },
];

static A_12: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB1], substring_i: -1, result: -1, method: None },
];

static A_13: [Among<TamilStemmer>; 4] = [
    Among { s: &[0x0B95, 0x0BB3, 0x0BCD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0BC1, 0x0B99, 0x0BCD, 0x0B95, 0x0BB3, 0x0BCD], substring_i: 0, result: 1, method: None },
    Among { s: &[0x0B9F, 0x0BCD, 0x0B95, 0x0BB3, 0x0BCD], substring_i: 0, result: 3, method: None },
    Among { s: &[0x0BB1, 0x0BCD, 0x0B95, 0x0BB3, 0x0BCD], substring_i: 0, result: 2, method: None },
];

static A_14: [Among<TamilStemmer>; 3] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BCB], substring_i: -1, result: -1, method: None },
];

static A_15: [Among<TamilStemmer>; 2] = [
    Among { s: &[0x0BAA, 0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB5, 0x0BBF], substring_i: -1, result: -1, method: None },
];

static A_16: [Among<TamilStemmer>; 8] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_17: [Among<TamilStemmer>; 26] = [
    Among { s: &[0x0BAA, 0x0B9F, 0x0BCD, 0x0B9F], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BCD, 0x0B9F, 0x0BA3], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BA4, 0x0BBE, 0x0BA9], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BBF, 0x0BA4, 0x0BBE, 0x0BA9], substring_i: 2, result: 3, method: None },
    Among { s: &[0x0BC6, 0x0BA9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE, 0x0B95, 0x0BBF, 0x0BAF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0B95, 0x0BC1, 0x0BB0, 0x0BBF, 0x0BAF], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BC1, 0x0B9F, 0x0BC8, 0x0BAF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB2, 0x0BCD, 0x0BB2], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BC1, 0x0BB3, 0x0BCD, 0x0BB3], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE, 0x0B95, 0x0BBF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BBF], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1, 0x0BBF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0BB1, 0x0BCD, 0x0BB1, 0x0BBF], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BB5, 0x0BBF, 0x0B9F, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BCD, 0x0B9F, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BB5, 0x0BBF, 0x0B9F, 0x0BCD, 0x0B9F, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BCD, 0x0B9F, 0x0BA4, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BC6, 0x0BA9, 0x0BCD, 0x0BB1, 0x0BC1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC1, 0x0B9F, 0x0BC8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBF, 0x0BB2, 0x0BCD, 0x0BB2, 0x0BC8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC1, 0x0B9F, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBF, 0x0B9F, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC6, 0x0BB2, 0x0BCD, 0x0BB2, 0x0BBE, 0x0BAE, 0x0BCD], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BC6, 0x0BA9, 0x0BC1, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
];

static A_18: [Among<TamilStemmer>; 8] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_19: [Among<TamilStemmer>; 8] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_20: [Among<TamilStemmer>; 22] = [
    Among { s: &[0x0BB5, 0x0BBF, 0x0B9F], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: 7, method: None },
    Among { s: &[0x0BCA, 0x0B9F, 0x0BC1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BCB, 0x0B9F, 0x0BC1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BA4, 0x0BC1], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0BBF, 0x0BB0, 0x0BC1, 0x0BA8, 0x0BCD, 0x0BA4, 0x0BC1], substring_i: 4, result: 2, method: None },
    Among { s: &[0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1, 0x0BC1], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BC1, 0x0B9F, 0x0BC8], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BA9, 0x0BC8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0B95, 0x0BA3, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBF, 0x0BA9, 0x0BCD], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BAE, 0x0BC1, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBF, 0x0B9F, 0x0BAE, 0x0BCD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0BBF, 0x0BB1, 0x0BCD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BAE, 0x0BC7, 0x0BB1, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB2, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BBE, 0x0BAE, 0x0BB2, 0x0BCD], substring_i: 15, result: 2, method: None },
    Among { s: &[0x0BBE, 0x0BB2, 0x0BCD], substring_i: 15, result: 2, method: None },
    Among { s: &[0x0BBF, 0x0BB2, 0x0BCD], substring_i: 15, result: 2, method: None },
    Among { s: &[0x0BAE, 0x0BC7, 0x0BB2, 0x0BCD], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0BC1, 0x0BB3, 0x0BCD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0B95, 0x0BC0, 0x0BB4, 0x0BCD], substring_i: -1, result: 1, method: None },
];

static A_21: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB1], substring_i: -1, result: -1, method: None },
];

static A_22: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B9F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BB1], substring_i: -1, result: -1, method: None },
];

static A_23: [Among<TamilStemmer>; 12] = [
    Among { s: &[0x0B85], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B86], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B87], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B88], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B89], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B8A], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B8E], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B8F], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B90], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B92], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B93], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B94], substring_i: -1, result: -1, method: None },
];

static A_24: [Among<TamilStemmer>; 8] = [
    Among { s: &[0x0BBE], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBF], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC0], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC2], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC6], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC7], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BC8], substring_i: -1, result: -1, method: None },
];

static A_25: [Among<TamilStemmer>; 46] = [
    Among { s: &[0x0B95], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA4], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAF], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0B95, 0x0BC1], substring_i: -1, result: 6, method: None },
    Among { s: &[0x0BAA, 0x0B9F, 0x0BC1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA4, 0x0BC1], substring_i: -1, result: 3, method: None },
    Among { s: &[0x0BBF, 0x0BB1, 0x0BCD, 0x0BB1, 0x0BC1], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9, 0x0BC8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB5, 0x0BC8], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB5, 0x0BA9, 0x0BCD], substring_i: -1, result: 2, method: None },
    Among { s: &[0x0BBE, 0x0BA9, 0x0BCD], substring_i: -1, result: 4, method: None },
    Among { s: &[0x0BA9, 0x0BBE, 0x0BA9, 0x0BCD], substring_i: 15, result: 1, method: None },
    Among { s: &[0x0BAE, 0x0BBF, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9, 0x0BC6, 0x0BA9, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC7, 0x0BA9, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA9, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE, 0x0BAE, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0B95, 0x0BC1, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0B9F, 0x0BC1, 0x0BAE, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA4, 0x0BC1, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB1, 0x0BC1, 0x0BAE, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC6, 0x0BAE, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BC7, 0x0BAE, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BCB, 0x0BAE, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BBE, 0x0BAF, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA9, 0x0BB0, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0BB0, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BC0, 0x0BAF, 0x0BB0, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BB5, 0x0BB0, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE, 0x0BB0, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA9, 0x0BBE, 0x0BB0, 0x0BCD], substring_i: 35, result: 1, method: None },
    Among { s: &[0x0BAE, 0x0BBE, 0x0BB0, 0x0BCD], substring_i: 35, result: 1, method: None },
    Among { s: &[0x0B95, 0x0BCA, 0x0BA3, 0x0BCD, 0x0B9F, 0x0BBF, 0x0BB0, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BA9, 0x0BBF, 0x0BB0, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BC0, 0x0BB0, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA9, 0x0BB3, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BAA, 0x0BB3, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BB5, 0x0BB3, 0x0BCD], substring_i: -1, result: 1, method: None },
    Among { s: &[0x0BBE, 0x0BB3, 0x0BCD], substring_i: -1, result: 5, method: None },
    Among { s: &[0x0BA9, 0x0BBE, 0x0BB3, 0x0BCD], substring_i: 44, result: 1, method: None },
];

static A_26: [Among<TamilStemmer>; 6] = [
    Among { s: &[0x0B95, 0x0BBF, 0x0BB1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B95, 0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBE, 0x0BA8, 0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B95, 0x0BBF, 0x0BB1, 0x0BCD], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0B95, 0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1, 0x0BCD], substring_i: -1, result: -1, method: None },
    Among { s: &[0x0BBE, 0x0BA8, 0x0BBF, 0x0BA9, 0x0BCD, 0x0BB1, 0x0BCD], substring_i: -1, result: -1, method: None },
];

impl TamilStemmer {
    fn r_has_min_length(&mut self) -> bool {
        return self.p.length() > 4;
    }

    fn r_fix_va_start(&mut self) -> bool {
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
                    self.p.slice_from(&[0x0B93]);
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0B92]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0B89]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_from(&[0x0B8A]);
                    break 'sw1;
                }
                _ => {}
            }
        }
        return true;
    }

    fn r_fix_endings(&mut self) -> bool {
        let mut v_1: i32 = self.p.cursor;
        'lab0: {
            'lp1: loop {
                let mut v_2: i32 = self.p.cursor;
                'lab1: {
                    if !self.r_fix_ending() {
                        break 'lab1;
                    }
                    continue 'lp1;
                }
                self.p.cursor = v_2;
                break 'lp1;
            }
        }
        self.p.cursor = v_1;
        return true;
    }

    fn r_remove_question_prefixes(&mut self) -> bool {
        self.p.bra = self.p.cursor;
        if !(self.p.eq_s(&[0x0B8E])) {
            return false;
        }
        if find_among(self, &A_1) == 0 {
            return false;
        }
        if !(self.p.eq_s(&[0x0BCD])) {
            return false;
        }
        self.p.ket = self.p.cursor;
        self.p.slice_del();
        let mut v_1: i32 = self.p.cursor;
        self.r_fix_va_start();
        self.p.cursor = v_1;
        return true;
    }

    fn r_fix_ending(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if self.p.length() <= 3 {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                self.p.ket = self.p.cursor;
                among_var = find_among_b(self, &A_5);
                if among_var == 0 {
                    break 'lab1;
                }
                self.p.bra = self.p.cursor;
                'sw1: {
                    match among_var {
                        1 => {
                            self.p.slice_del();
                            break 'sw1;
                        }
                        2 => {
                            let mut v_2: i32 = self.p.limit - self.p.cursor;
                            if find_among_b(self, &A_2) == 0 {
                                break 'lab1;
                            }
                            self.p.cursor = self.p.limit - v_2;
                            self.p.slice_del();
                            break 'sw1;
                        }
                        3 => {
                            self.p.slice_from(&[0x0BB3, 0x0BCD]);
                            break 'sw1;
                        }
                        4 => {
                            self.p.slice_from(&[0x0BB2, 0x0BCD]);
                            break 'sw1;
                        }
                        5 => {
                            self.p.slice_from(&[0x0B9F, 0x0BC1]);
                            break 'sw1;
                        }
                        6 => {
                            if !(self.B_found_vetrumai_urupu) {
                                break 'lab1;
                            }
                            {
                                let mut v_3: i32 = self.p.limit - self.p.cursor;
                                'lab2: {
                                    if !(self.p.eq_s_b(&[0x0BC8])) {
                                        break 'lab2;
                                    }
                                    break 'lab1;
                                }
                                self.p.cursor = self.p.limit - v_3;
                            }
                            self.p.slice_from(&[0x0BAE, 0x0BCD]);
                            break 'sw1;
                        }
                        7 => {
                            self.p.slice_from(&[0x0BCD]);
                            break 'sw1;
                        }
                        8 => {
                            {
                                let mut v_4: i32 = self.p.limit - self.p.cursor;
                                'lab3: {
                                    if find_among_b(self, &A_3) == 0 {
                                        break 'lab3;
                                    }
                                    break 'lab1;
                                }
                                self.p.cursor = self.p.limit - v_4;
                            }
                            self.p.slice_del();
                            break 'sw1;
                        }
                        9 => {
                            among_var = find_among_b(self, &A_4);
                            'sw2: {
                                match among_var {
                                    1 => {
                                        self.p.slice_del();
                                        break 'sw2;
                                    }
                                    2 => {
                                        self.p.slice_from(&[0x0BAE, 0x0BCD]);
                                        break 'sw2;
                                    }
                                    _ => {}
                                }
                            }
                            break 'sw1;
                        }
                        _ => {}
                    }
                }
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0BCD])) {
                return false;
            }
            'lab4: {
                let mut v_5: i32 = self.p.limit - self.p.cursor;
                'lab5: {
                    if find_among_b(self, &A_6) == 0 {
                        break 'lab5;
                    }
                    let mut v_6: i32 = self.p.limit - self.p.cursor;
                    'lab6: {
                        if !(self.p.eq_s_b(&[0x0BCD])) {
                            self.p.cursor = self.p.limit - v_6;
                            break 'lab6;
                        }
                        if find_among_b(self, &A_7) == 0 {
                            self.p.cursor = self.p.limit - v_6;
                            break 'lab6;
                        }
                    }
                    self.p.bra = self.p.cursor;
                    self.p.slice_del();
                    break 'lab4;
                }
                self.p.cursor = self.p.limit - v_5;
                'lab7: {
                    if find_among_b(self, &A_8) == 0 {
                        break 'lab7;
                    }
                    self.p.bra = self.p.cursor;
                    if !(self.p.eq_s_b(&[0x0BCD])) {
                        break 'lab7;
                    }
                    self.p.slice_del();
                    break 'lab4;
                }
                self.p.cursor = self.p.limit - v_5;
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                if find_among_b(self, &A_9) == 0 {
                    return false;
                }
                self.p.cursor = self.p.limit - v_7;
                self.p.bra = self.p.cursor;
                self.p.slice_del();
            }
        }
        self.p.cursor = self.p.limit_backward;
        return true;
    }

    fn r_remove_pronoun_prefixes(&mut self) -> bool {
        self.p.bra = self.p.cursor;
        if find_among(self, &A_10) == 0 {
            return false;
        }
        if find_among(self, &A_11) == 0 {
            return false;
        }
        if !(self.p.eq_s(&[0x0BCD])) {
            return false;
        }
        self.p.ket = self.p.cursor;
        self.p.slice_del();
        let mut v_1: i32 = self.p.cursor;
        self.r_fix_va_start();
        self.p.cursor = v_1;
        return true;
    }

    fn r_remove_plural_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_13);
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
                            if find_among_b(self, &A_12) == 0 {
                                break 'lab1;
                            }
                            self.p.slice_from(&[0x0BC1, 0x0B99, 0x0BCD]);
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_1;
                        self.p.slice_from(&[0x0BCD]);
                    }
                    break 'sw1;
                }
                2 => {
                    self.p.slice_from(&[0x0BB2, 0x0BCD]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_from(&[0x0BB3, 0x0BCD]);
                    break 'sw1;
                }
                4 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.cursor = self.p.limit_backward;
        return true;
    }

    fn r_remove_question_suffixes(&mut self) -> bool {
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_14) == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_from(&[0x0BCD]);
        }
        self.p.cursor = self.p.limit - v_1;
        self.p.cursor = self.p.limit_backward;
        self.r_fix_endings();
        return true;
    }

    fn r_remove_command_suffixes(&mut self) -> bool {
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.p.ket = self.p.cursor;
        if find_among_b(self, &A_15) == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_del();
        self.p.cursor = self.p.limit_backward;
        return true;
    }

    fn r_remove_um(&mut self) -> bool {
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.p.ket = self.p.cursor;
        if !(self.p.eq_s_b(&[0x0BC1, 0x0BAE, 0x0BCD])) {
            return false;
        }
        self.p.bra = self.p.cursor;
        self.p.slice_from(&[0x0BCD]);
        self.p.cursor = self.p.limit_backward;
        let mut v_1: i32 = self.p.cursor;
        self.r_fix_ending();
        self.p.cursor = v_1;
        return true;
    }

    fn r_remove_common_word_endings(&mut self) -> bool {
        let mut among_var: i32 = 0;
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        self.p.ket = self.p.cursor;
        among_var = find_among_b(self, &A_17);
        if among_var == 0 {
            return false;
        }
        self.p.bra = self.p.cursor;
        'sw1: {
            match among_var {
                1 => {
                    self.p.slice_from(&[0x0BCD]);
                    break 'sw1;
                }
                2 => {
                    {
                        let mut v_1: i32 = self.p.limit - self.p.cursor;
                        'lab0: {
                            if find_among_b(self, &A_16) == 0 {
                                break 'lab0;
                            }
                            return false;
                        }
                        self.p.cursor = self.p.limit - v_1;
                    }
                    self.p.slice_from(&[0x0BCD]);
                    break 'sw1;
                }
                3 => {
                    self.p.slice_del();
                    break 'sw1;
                }
                _ => {}
            }
        }
        self.p.cursor = self.p.limit_backward;
        self.r_fix_endings();
        return true;
    }

    fn r_remove_vetrumai_urupukal(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.B_found_vetrumai_urupu = false;
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        'lab0: {
            let mut v_1: i32 = self.p.limit - self.p.cursor;
            'lab1: {
                let mut v_2: i32 = self.p.limit - self.p.cursor;
                self.p.ket = self.p.cursor;
                among_var = find_among_b(self, &A_20);
                if among_var == 0 {
                    break 'lab1;
                }
                self.p.bra = self.p.cursor;
                'sw1: {
                    match among_var {
                        1 => {
                            self.p.slice_del();
                            break 'sw1;
                        }
                        2 => {
                            self.p.slice_from(&[0x0BCD]);
                            break 'sw1;
                        }
                        3 => {
                            {
                                let mut v_3: i32 = self.p.limit - self.p.cursor;
                                'lab2: {
                                    if !(self.p.eq_s_b(&[0x0BAE])) {
                                        break 'lab2;
                                    }
                                    break 'lab1;
                                }
                                self.p.cursor = self.p.limit - v_3;
                            }
                            self.p.slice_from(&[0x0BCD]);
                            break 'sw1;
                        }
                        4 => {
                            if self.p.length() < 7 {
                                break 'lab1;
                            }
                            self.p.slice_from(&[0x0BCD]);
                            break 'sw1;
                        }
                        5 => {
                            {
                                let mut v_4: i32 = self.p.limit - self.p.cursor;
                                'lab3: {
                                    if find_among_b(self, &A_18) == 0 {
                                        break 'lab3;
                                    }
                                    break 'lab1;
                                }
                                self.p.cursor = self.p.limit - v_4;
                            }
                            self.p.slice_from(&[0x0BCD]);
                            break 'sw1;
                        }
                        6 => {
                            {
                                let mut v_5: i32 = self.p.limit - self.p.cursor;
                                'lab4: {
                                    if find_among_b(self, &A_19) == 0 {
                                        break 'lab4;
                                    }
                                    break 'lab1;
                                }
                                self.p.cursor = self.p.limit - v_5;
                            }
                            self.p.slice_del();
                            break 'sw1;
                        }
                        7 => {
                            self.p.slice_from(&[0x0BBF]);
                            break 'sw1;
                        }
                        _ => {}
                    }
                }
                self.p.cursor = self.p.limit - v_2;
                break 'lab0;
            }
            self.p.cursor = self.p.limit - v_1;
            let mut v_6: i32 = self.p.limit - self.p.cursor;
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0BC8])) {
                return false;
            }
            'lab5: {
                let mut v_7: i32 = self.p.limit - self.p.cursor;
                'lab6: {
                    {
                        let mut v_8: i32 = self.p.limit - self.p.cursor;
                        'lab7: {
                            if find_among_b(self, &A_21) == 0 {
                                break 'lab7;
                            }
                            break 'lab6;
                        }
                        self.p.cursor = self.p.limit - v_8;
                    }
                    break 'lab5;
                }
                self.p.cursor = self.p.limit - v_7;
                let mut v_9: i32 = self.p.limit - self.p.cursor;
                if find_among_b(self, &A_22) == 0 {
                    return false;
                }
                if !(self.p.eq_s_b(&[0x0BCD])) {
                    return false;
                }
                self.p.cursor = self.p.limit - v_9;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_from(&[0x0BCD]);
            self.p.cursor = self.p.limit - v_6;
        }
        self.B_found_vetrumai_urupu = true;
        let mut v_10: i32 = self.p.limit - self.p.cursor;
        'lab8: {
            self.p.ket = self.p.cursor;
            if !(self.p.eq_s_b(&[0x0BBF, 0x0BA9, 0x0BCD])) {
                break 'lab8;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_from(&[0x0BCD]);
        }
        self.p.cursor = self.p.limit - v_10;
        self.p.cursor = self.p.limit_backward;
        self.r_fix_endings();
        return true;
    }

    fn r_remove_tense_suffixes(&mut self) -> bool {
        self.B_found_a_match = true;
        'lp1: loop {
            let mut v_1: i32 = self.p.cursor;
            'lab0: {
                if !(self.B_found_a_match) {
                    break 'lab0;
                }
                let mut v_2: i32 = self.p.cursor;
                self.r_remove_tense_suffix();
                self.p.cursor = v_2;
                continue 'lp1;
            }
            self.p.cursor = v_1;
            break 'lp1;
        }
        return true;
    }

    fn r_remove_tense_suffix(&mut self) -> bool {
        let mut among_var: i32 = 0;
        self.B_found_a_match = false;
        if !self.r_has_min_length() {
            return false;
        }
        self.p.limit_backward = self.p.cursor;
        self.p.cursor = self.p.limit;
        let mut v_1: i32 = self.p.limit - self.p.cursor;
        'lab0: {
            let mut v_2: i32 = self.p.limit - self.p.cursor;
            self.p.ket = self.p.cursor;
            among_var = find_among_b(self, &A_25);
            if among_var == 0 {
                break 'lab0;
            }
            self.p.bra = self.p.cursor;
            'sw1: {
                match among_var {
                    1 => {
                        self.p.slice_del();
                        break 'sw1;
                    }
                    2 => {
                        {
                            let mut v_3: i32 = self.p.limit - self.p.cursor;
                            'lab1: {
                                if find_among_b(self, &A_23) == 0 {
                                    break 'lab1;
                                }
                                break 'lab0;
                            }
                            self.p.cursor = self.p.limit - v_3;
                        }
                        self.p.slice_del();
                        break 'sw1;
                    }
                    3 => {
                        {
                            let mut v_4: i32 = self.p.limit - self.p.cursor;
                            'lab2: {
                                if find_among_b(self, &A_24) == 0 {
                                    break 'lab2;
                                }
                                break 'lab0;
                            }
                            self.p.cursor = self.p.limit - v_4;
                        }
                        self.p.slice_del();
                        break 'sw1;
                    }
                    4 => {
                        {
                            let mut v_5: i32 = self.p.limit - self.p.cursor;
                            'lab3: {
                                if !(self.p.eq_s_b(&[0x0B9A])) {
                                    break 'lab3;
                                }
                                break 'lab0;
                            }
                            self.p.cursor = self.p.limit - v_5;
                        }
                        self.p.slice_from(&[0x0BCD]);
                        break 'sw1;
                    }
                    5 => {
                        self.p.slice_from(&[0x0BCD]);
                        break 'sw1;
                    }
                    6 => {
                        let mut v_6: i32 = self.p.limit - self.p.cursor;
                        if !(self.p.eq_s_b(&[0x0BCD])) {
                            break 'lab0;
                        }
                        self.p.cursor = self.p.limit - v_6;
                        self.p.slice_del();
                        break 'sw1;
                    }
                    _ => {}
                }
            }
            self.B_found_a_match = true;
            self.p.cursor = self.p.limit - v_2;
        }
        self.p.cursor = self.p.limit - v_1;
        let mut v_7: i32 = self.p.limit - self.p.cursor;
        'lab4: {
            self.p.ket = self.p.cursor;
            if find_among_b(self, &A_26) == 0 {
                break 'lab4;
            }
            self.p.bra = self.p.cursor;
            self.p.slice_del();
            self.B_found_a_match = true;
        }
        self.p.cursor = self.p.limit - v_7;
        self.p.cursor = self.p.limit_backward;
        self.r_fix_endings();
        return true;
    }

    pub(crate) fn stem(&mut self) -> bool {
        self.B_found_vetrumai_urupu = false;
        let mut v_1: i32 = self.p.cursor;
        self.r_fix_ending();
        self.p.cursor = v_1;
        if !self.r_has_min_length() {
            return false;
        }
        let mut v_2: i32 = self.p.cursor;
        self.r_remove_question_prefixes();
        self.p.cursor = v_2;
        let mut v_3: i32 = self.p.cursor;
        self.r_remove_pronoun_prefixes();
        self.p.cursor = v_3;
        let mut v_4: i32 = self.p.cursor;
        self.r_remove_question_suffixes();
        self.p.cursor = v_4;
        let mut v_5: i32 = self.p.cursor;
        self.r_remove_um();
        self.p.cursor = v_5;
        let mut v_6: i32 = self.p.cursor;
        self.r_remove_common_word_endings();
        self.p.cursor = v_6;
        let mut v_7: i32 = self.p.cursor;
        self.r_remove_vetrumai_urupukal();
        self.p.cursor = v_7;
        let mut v_8: i32 = self.p.cursor;
        self.r_remove_plural_suffix();
        self.p.cursor = v_8;
        let mut v_9: i32 = self.p.cursor;
        self.r_remove_command_suffixes();
        self.p.cursor = v_9;
        let mut v_10: i32 = self.p.cursor;
        self.r_remove_tense_suffixes();
        self.p.cursor = v_10;
        return true;
    }
}
