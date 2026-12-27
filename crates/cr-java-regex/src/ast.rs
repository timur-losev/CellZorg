// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/syntax.md, specs/jdk-regex/matching.md
// No Elastic source code consulted. No JDK source code consulted.

//! The parsed form of a pattern: every flag that changes matching is
//! resolved into the nodes as they are parsed.

use crate::unicode::{self, Prop};

/// How a character compares under the case flags in effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Fold {
    None,
    /// CASE_INSENSITIVE alone: ASCII letters only
    Ascii,
    /// CASE_INSENSITIVE with UNICODE_CASE: simple case equivalence
    Unicode,
}

/// A character class expression (matched against one code point).
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum ClassExpr {
    /// a member written alone (`[k]`): under the case flags it matches
    /// as a literal does (tables.md §9)
    Char(u32),
    /// a range written in the pattern (`[a-z]`, `[k-k]`): under the case
    /// flags the union of its points' range membership (tables.md §9)
    Range(u32, u32),
    /// a property (never folded; the case flags widen some properties
    /// as they are parsed)
    Prop(Prop),
    /// a predefined or POSIX class: not folded
    Fixed(Box<ClassExpr>),
    Union(Vec<ClassExpr>),
    Inter(Vec<ClassExpr>),
    Not(Box<ClassExpr>),
}

impl ClassExpr {
    pub(crate) fn single(cp: u32) -> ClassExpr {
        ClassExpr::Char(cp)
    }

    pub(crate) fn ranges(ranges: &[(u32, u32)]) -> ClassExpr {
        ClassExpr::Union(ranges.iter().map(|&(lo, hi)| ClassExpr::Range(lo, hi)).collect())
    }

    /// Membership, the case folding applied to the written members before
    /// any negation (`[^a]/i` excludes `A`; syntax.md §2.4, §4.2).
    pub(crate) fn matches(&self, cp: u32, fold: Fold, scratch: &mut Vec<u32>) -> bool {
        match self {
            ClassExpr::Char(p) => crate::vm::same(cp, *p, fold),
            ClassExpr::Range(lo, hi) => {
                let leaf = |c: u32| *lo <= c && c <= *hi;
                match fold {
                    Fold::None => leaf(cp),
                    Fold::Ascii => leaf(cp) || unicode::ascii_swap(cp).is_some_and(leaf),
                    Fold::Unicode => unicode::range_fold_matches(cp, leaf, scratch),
                }
            }
            ClassExpr::Prop(p) => p.contains(cp),
            ClassExpr::Fixed(inner) => inner.matches(cp, Fold::None, scratch),
            ClassExpr::Union(items) => items.iter().any(|i| i.matches(cp, fold, scratch)),
            ClassExpr::Inter(items) => items.iter().all(|i| i.matches(cp, fold, scratch)),
            ClassExpr::Not(inner) => !inner.matches(cp, fold, scratch),
        }
    }
}

/// The zero-width assertions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Assert {
    /// `^` without MULTILINE, `\A`
    Begin,
    /// `$` without MULTILINE, `\Z`
    End { unix: bool },
    /// `\z`
    EndOfInput,
    /// `^` with MULTILINE
    LineBegin { unix: bool },
    /// `$` with MULTILINE
    LineEnd { unix: bool },
    /// `\b` (`negated`: `\B`)
    Word { negated: bool, unicode: bool },
    /// `\G`
    LastMatch,
    /// Oniguruma's `\b` under the ASCII option: the boundary of
    /// `[A-Za-z0-9_]` (specs/joni-regex/behavior.md §3.1)
    AsciiWord { negated: bool },
    /// Oniguruma's `^`: at the start (of any text, the empty one too), or
    /// after a `\n` that does not end the text (behavior.md §2)
    OnigLineBegin,
}

/// How a quantifier gives back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Greed {
    Greedy,
    Lazy,
    Possessive,
}

/// A node of the pattern.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Node {
    Empty,
    /// a literal code point; `typed`: written directly in the pattern, not
    /// through an escape (it then counts as its UTF-16 length in a
    /// lookbehind's bounds, matching.md §9)
    Char { cp: u32, fold: Fold, typed: bool },
    Class { expr: Box<ClassExpr>, fold: Fold },
    /// `.`
    Any { dotall: bool, unix: bool },
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    /// a capturing group (its number) or a plain one
    Group { index: Option<usize>, body: Box<Node>, end: usize },
    Repeat { body: Box<Node>, min: u32, max: Option<u32>, greed: Greed, end: usize },
    Atomic { body: Box<Node>, end: usize },
    /// a lookaround; for a lookbehind, `min` and `max` bound the width of
    /// its body in UTF-16 units (`max` none: unbounded)
    Look { behind: bool, negative: bool, body: Box<Node>, min: usize, max: Option<usize> },
    Assert(Assert),
    BackRef { group: usize, fold: Fold, end: usize },
}
