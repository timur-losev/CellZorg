// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-break-iterator/sentence.md
// No Elastic source code consulted. No JDK source code consulted.

//! The sentence instance: the forward machine of §3.2, the reverse
//! safe-point machine of §6.2 and the mid-surrogate `following` of §7.

use crate::{lookup, tables, Rules, Text};

/// The classes of §2, in the generated table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentenceClass {
    /// space
    S,
    /// U+2029
    P,
    /// strong terminator
    T,
    /// danda
    D,
    /// period
    A,
    /// quote
    Q,
    /// close
    C,
    /// extend
    E,
    /// lower
    L,
    /// numeric
    N,
    /// upper / other letter
    U,
    /// other
    O,
    /// U+FFFF
    F,
    /// `o`: an opening punctuation (Ps, Pi); forward an O, backward its own
    /// column (§6.2.1)
    Open,
    /// `n`: `,` and the supplementary run-end marks; forward an N, backward
    /// a U (§6.2.1)
    Comma,
}

use SentenceClass::*;

const ORDER: [SentenceClass; 15] = [S, P, T, D, A, Q, C, E, L, N, U, O, F, Open, Comma];

/// The forward states of §3.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    B,
    T1,
    T2,
    D1,
    A1,
    Aq,
    As,
    Ass,
    Op,
    Opq,
}

/// A forward table entry.
#[derive(Clone, Copy)]
enum Fw {
    Go(St),
    /// go, setting the mark at this character
    GoMark(St),
    Before,
    AfterP,
    Mark,
    Fallback,
}

use Fw::{AfterP, Before, Fallback, Go, GoMark, Mark};

/// the forward column of a class (S P T D A Q C E L N U O; §3.2 reads `o`
/// as O and `n` as N); F never reaches the table
fn column(c: SentenceClass) -> usize {
    match c {
        S => 0,
        P => 1,
        T => 2,
        D => 3,
        A => 4,
        Q => 5,
        C => 6,
        E => 7,
        L => 8,
        N | Comma => 9,
        U => 10,
        O | F | Open => 11,
    }
}

/// the reverse column of a class (S P T D A Q C E L N U O o n); F never
/// reaches the table
fn reverse_column(c: SentenceClass) -> usize {
    match c {
        Open => 12,
        Comma => 13,
        _ => column(c),
    }
}

/// §3.2's transition table; the E column is reached only at a segment's
/// start (state B), entries "–" are Fallback and never used.
fn forward(state: St, c: SentenceClass) -> Fw {
    use St::*;
    let row: [Fw; 12] = match state {
        B => [Go(B), AfterP, Go(T1), Go(D1), Go(A1), Go(B), Go(B), Go(B), Go(B), Go(B), Go(B), Go(B)],
        T1 => [Go(T2), AfterP, Go(T1), Before, Go(T1), Go(T1), Go(T1), Fallback, Before, Before, Before, Before],
        T2 => [Go(T2), AfterP, Before, Before, Before, Before, Before, Fallback, Before, Before, Before, Before],
        D1 => [Go(D1), Before, Before, Before, Before, Before, Before, Fallback, Before, Before, Before, Before],
        A1 => [Go(As), AfterP, Go(T1), GoMark(Op), Go(A1), Go(Aq), Go(A1), Fallback, Go(B), Go(B), Go(B), GoMark(Op)],
        Aq => [Go(As), AfterP, Go(T1), GoMark(Opq), Go(A1), Go(Aq), Go(A1), Fallback, Before, Go(B), Before, GoMark(Opq)],
        As => [Go(Ass), AfterP, Go(T1), GoMark(Op), Go(A1), GoMark(Op), Go(B), Fallback, Go(B), Go(B), Before, GoMark(Op)],
        Ass => [Go(Ass), AfterP, Go(T1), GoMark(Opq), Go(A1), GoMark(Opq), Go(B), Fallback, Before, Go(B), Before, GoMark(Opq)],
        Op => [Go(B), AfterP, Go(T1), Go(Op), Go(A1), Go(Op), Go(B), Fallback, Mark, Go(B), Mark, Go(Op)],
        Opq => [Fallback, Fallback, Fallback, Go(Op), Fallback, Go(Op), Fallback, Fallback, Mark, Fallback, Mark, Go(Op)],
    };
    row[column(c)]
}

/// the states whose positions are accepted (acc)
fn accepting(state: St) -> bool {
    matches!(state, St::B | St::T1 | St::T2 | St::D1)
}

/// The reverse states of §6.2 (the learned machine's 0..11, 6 being H).
const H: u8 = 6;

/// §6.2's reverse transitions, by state and column (S P T D A Q C E L N U
/// O o n).
const REVERSE: [[u8; 14]; 12] = [
    [1, 1, 1, 2, 1, 1, 1, 3, 4, 4, 5, 2, 5, 5],
    [1, H, 1, 2, 1, 1, 1, 1, 4, 4, 5, 2, 5, 5],
    [7, 1, 8, 2, 8, 2, 9, 2, 4, 4, 5, 2, 2, 5],
    [1, 1, 1, 2, 1, 1, 1, 3, 4, 4, 5, 2, 5, 5],
    [10, 1, 8, 2, 1, 4, 11, 4, 4, 4, 5, 2, 4, 5],
    [1, H, H, 2, 1, 1, 1, 5, 4, 4, 5, 2, 5, 5],
    [H; 14],
    [7, 1, 8, 2, 8, 9, 9, 7, 4, 4, 5, 2, 5, 5],
    [H, H, H, H, H, H, H, 8, H, H, H, H, H, H],
    [1, 1, 8, 2, 8, 9, 9, 9, 4, 4, 5, 2, 5, 5],
    [10, 1, 8, 2, 1, 11, 11, 10, 4, 4, 5, 2, 5, 5],
    [1, 1, 8, 2, 1, 11, 11, 11, 4, 4, 5, 2, 5, 5],
];

/// The sentence instance's rules.
pub struct SentenceRules;

impl Rules for SentenceRules {
    type Class = SentenceClass;
    const LONE_SURROGATE: SentenceClass = O;

    fn class_of(cp: u32) -> SentenceClass {
        lookup(&tables::SENTENCE, cp).map_or(O, |i| ORDER[i as usize])
    }

    /// §3.2: the scan from `p`.
    fn scan(classes: &[SentenceClass], p: usize) -> usize {
        let n = classes.len();
        let mut state = St::B;
        let mut acc: Option<usize> = None;
        let mut mark = p;
        let mut started = false;
        let fallback = |acc: Option<usize>| acc.unwrap_or(p + 1);
        let mut i = p;
        while i < n {
            let c = classes[i];
            // a transparent extend, past the segment's first character
            if c == E && started {
                i += 1;
                if accepting(state) {
                    acc = Some(i);
                }
                continue;
            }
            if c == F {
                return fallback(acc);
            }
            started = true;
            let next = match forward(state, c) {
                Go(s) => s,
                GoMark(s) => {
                    mark = i;
                    s
                }
                Before => return i,
                AfterP => {
                    let mut j = i + 1;
                    while j < n && classes[j] == E {
                        j += 1;
                    }
                    return j;
                }
                Mark => return mark,
                Fallback => return fallback(acc),
            };
            state = next;
            i += 1;
            if accepting(state) {
                acc = Some(i);
            }
        }
        if matches!(state, St::Op | St::Opq) {
            fallback(acc)
        } else {
            n
        }
    }

    /// §6.2: the reverse scan from `x - 1`.
    fn safe(classes: &[SentenceClass], _bounds: &[usize], x: usize) -> usize {
        let mut state = 0u8;
        let mut i = x;
        loop {
            if i == 0 {
                return 0;
            }
            let h = i - 1;
            let c = classes[h];
            if c == F {
                return 0;
            }
            if state == H {
                // the character at h + 1 entered H; the one read before it
                // (h + 2) decides
                return if classes.get(h + 2) == Some(&E) { h + 1 } else { h + 2 };
            }
            state = REVERSE[state as usize][reverse_column(c)];
            i = h;
        }
    }

    /// §7: the supplementary character split into two O units for the
    /// safe point; from the mid position, the low half scans as an O unit.
    fn mid_following(text: &Text<SentenceClass>, bounds: &[usize], li: usize) -> usize {
        let classes = text.classes();
        let mut split = Vec::with_capacity(classes.len() + 1);
        split.extend_from_slice(&classes[..li]);
        split.extend_from_slice(&[O, O]);
        split.extend_from_slice(&classes[li + 1..]);
        let s = Self::safe(&split, &[], li + 2);
        if s == li + 1 {
            // modified index j > li + 1 is original index j - 1
            return Self::scan(&split, li + 1) - 1;
        }
        // s <= li: the original text's segmentation from s
        let mut b = s;
        while b <= li {
            b = match bounds.binary_search(&b) {
                Ok(k) if k + 1 < bounds.len() => bounds[k + 1],
                _ => Self::scan(classes, b),
            };
        }
        b
    }
}
