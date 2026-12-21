// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-break-iterator/word.md
// No Elastic source code consulted. No JDK source code consulted.

//! The word instance: the forward machine of §3.2; random access is the
//! forward segmentation (§5) except the mid-surrogate `following` (§6).

use crate::{lookup, tables, Rules, Text};

/// The classes of §2, in the generated table's order.
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordClass {
    /// space
    S,
    /// line feed
    F,
    /// U+000C, U+2028, U+2029
    V,
    /// carriage return
    R,
    /// `"`
    Q,
    /// `'`
    H,
    /// `,`
    M,
    /// `-`
    J,
    /// `.`
    D,
    /// `_`
    W,
    /// soft hyphen
    B,
    /// dashes and connectors
    G,
    /// U+066B
    I,
    /// danda
    T,
    /// prefix currency
    y,
    /// postfix
    p,
    /// number
    N,
    /// letter
    L,
    /// kanji
    C,
    /// hiragana
    A,
    /// katakana
    K,
    /// kana voicing marks
    U,
    /// kana joiners
    P,
    /// combining
    E,
    /// format
    X,
    /// control
    c,
    /// other
    O,
    /// U+FFFF
    Z,
}

use WordClass::*;

const ORDER: [WordClass; 28] = [S, F, V, R, Q, H, M, J, D, W, B, G, I, T, y, p, N, L, C, A, K, U, P, E, X, c, O, Z];

/// The states of §3.2 (the sink is a missing transition).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    Start,
    Space,
    Single,
    Cr,
    Other,
    Prefix,
    Num,
    NumMid,
    Alpha,
    AlphaMid,
    AlphaDanda,
    Kanji1,
    Kanji,
    Hira1,
    Hira,
    Kata1,
    Kata,
    Voiced,
    KanaJoin,
}

/// §3.2's transitions; None is the sink.
fn delta(state: St, class: WordClass) -> Option<St> {
    use St::*;
    Some(match (state, class) {
        (Start, WordClass::S) => Space,
        (Start, WordClass::F | V | WordClass::B | E | c) => Single,
        (Start, WordClass::R) => Cr,
        (Start, O | Q | p | WordClass::H | M | J | W | G | I | WordClass::T) => Other,
        (Start, y | WordClass::D) => Prefix,
        (Start, N) => Num,
        (Start, L) => Alpha,
        (Start, WordClass::C) => Kanji1,
        (Start, WordClass::A) => Hira1,
        (Start, K) => Kata1,
        (Start, WordClass::U) => Voiced,
        (Start, WordClass::P) => KanaJoin,
        (Start, X) => Start,
        (Space, WordClass::S | E | X | WordClass::U) => Space,
        (Space, WordClass::F | V) => Single,
        (Space, WordClass::R) => Cr,
        (Single, X) => Single,
        (Cr, WordClass::F | V) => Single,
        (Cr, X) => Cr,
        (Other, E | X | WordClass::U) => Other,
        (Prefix, N) => Num,
        (Prefix, E | WordClass::U) => Other,
        (Prefix, X) => Prefix,
        (Num, N | E | X | WordClass::U) => Num,
        (Num, L) => Alpha,
        (Num, Q | WordClass::H | M | WordClass::D | I) => NumMid,
        (Num, p) => Single,
        (NumMid, N) => Num,
        (NumMid, X) => NumMid,
        (Alpha, L | E | X | WordClass::U) => Alpha,
        (Alpha, N) => Num,
        (Alpha, Q | WordClass::H | J | WordClass::D | W | WordClass::B | G) => AlphaMid,
        (Alpha, WordClass::T) => AlphaDanda,
        (AlphaMid, L) => Alpha,
        (AlphaMid, X) => AlphaMid,
        (AlphaDanda, N) => Num,
        (AlphaDanda, X) => AlphaDanda,
        (Kanji1, WordClass::C) => Kanji,
        (Kanji1, E | WordClass::U) => Other,
        (Kanji1, X) => Kanji1,
        (Kanji, WordClass::C | X) => Kanji,
        (Hira1, WordClass::A | WordClass::P) => Hira,
        (Hira1, E) => Other,
        (Hira1, WordClass::U | X) => Hira1,
        (Hira, WordClass::A | WordClass::U | WordClass::P | X) => Hira,
        (Kata1, K | WordClass::P) => Kata,
        (Kata1, E) => Other,
        (Kata1, WordClass::U | X) => Kata1,
        (Kata, K | WordClass::U | WordClass::P | X) => Kata,
        (Voiced, WordClass::A) => Hira,
        (Voiced, K) => Kata,
        (Voiced, WordClass::U | WordClass::P | X) => Voiced,
        (KanaJoin, WordClass::A) => Hira,
        (KanaJoin, K) => Kata,
        (KanaJoin, WordClass::P) => Voiced,
        (KanaJoin, WordClass::U | X) => KanaJoin,
        (KanaJoin, E) => Other,
        _ => return None,
    })
}

/// The word instance's rules.
pub struct WordRules;

impl Rules for WordRules {
    type Class = WordClass;
    const LONE_SURROGATE: WordClass = O;

    fn class_of(cp: u32) -> WordClass {
        lookup(&tables::WORD, cp).map_or(O, |i| ORDER[i as usize])
    }

    /// §3.2: every state accepts but NUMMID and ALPHAMID; U+FFFF and the
    /// sink end the scan at the last accepted position.
    fn scan(classes: &[WordClass], start: usize) -> usize {
        let mut state = St::Start;
        let mut acc = None;
        let mut i = start;
        while i < classes.len() {
            let class = classes[i];
            if class == Z {
                break;
            }
            let Some(next) = delta(state, class) else {
                break;
            };
            state = next;
            i += 1;
            if !matches!(state, St::NumMid | St::AlphaMid) {
                acc = Some(i);
            }
        }
        acc.unwrap_or(start + 1)
    }

    /// The forward segmentation's last boundary below `x`: random access
    /// is the forward segmentation (§5).
    fn safe(_classes: &[WordClass], bounds: &[usize], x: usize) -> usize {
        bounds[bounds.partition_point(|b| *b < x) - 1]
    }

    /// §6: the true answer for the text's first character, else the end of
    /// the character, a boundary or not.
    fn mid_following(_text: &Text<WordClass>, bounds: &[usize], li: usize) -> usize {
        if li == 0 {
            bounds[bounds.partition_point(|b| *b <= li)]
        } else {
            li + 1
        }
    }
}
