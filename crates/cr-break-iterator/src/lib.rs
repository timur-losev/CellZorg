// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-break-iterator/sentence.md, specs/jdk-break-iterator/word.md
// No Elastic source code consulted. No JDK source code consulted.

//! Text boundaries as the JDK's `BreakIterator.getSentenceInstance` and
//! `getWordInstance` for `Locale.ROOT` report them: the forward
//! segmentation and the random-access calls (`following`, `preceding`,
//! `isBoundary`, `previous`) with their observable quirks, which are
//! not always the forward segmentation (sentence.md §6, word.md §6).
//!
//! Offsets are UTF-16 code-unit offsets; the rules see code points, an
//! unpaired surrogate counting as one unit of the "other" class. Every
//! rule comes from the black-box specs under specs/jdk-break-iterator/.

mod sentence;
mod tables;
mod word;

pub use sentence::{SentenceClass, SentenceRules};
pub use word::{WordClass, WordRules};

/// BreakIterator.DONE
pub const DONE: i32 = -1;

/// The sentence instance (`getSentenceInstance(Locale.ROOT)`).
pub type SentenceInstance = BreakIter<SentenceRules>;
/// The word instance (`getWordInstance(Locale.ROOT)`).
pub type WordInstance = BreakIter<WordRules>;

/// An offset outside the text, where the JDK throws
/// IllegalArgumentException.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffsetOutOfBounds(pub i32);

impl std::fmt::Display for OffsetOutOfBounds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "offset out of bounds: {}", self.0)
    }
}

impl std::error::Error for OffsetOutOfBounds {}

/// What sets one instance apart: its classes, its forward scan, where a
/// call without a usable cached position starts scanning, and the
/// mid-surrogate `following` rule.
pub trait Rules {
    type Class: Copy + PartialEq + std::fmt::Debug;
    /// the class of an unpaired surrogate
    const LONE_SURROGATE: Self::Class;
    fn class_of(cp: u32) -> Self::Class;
    /// The next boundary after code-point index `p`, `p` taken as the
    /// start of a segment (both specs, §3): always greater than `p`.
    fn scan(classes: &[Self::Class], p: usize) -> usize;
    /// Where `preceding(x)`, and `following(x - 1)`, start the forward
    /// scan when no cached position serves: a position below `x`.
    /// `bounds` is the forward segmentation.
    fn safe(classes: &[Self::Class], bounds: &[usize], x: usize) -> usize;
    /// `following(u)` for a UTF-16 offset inside the supplementary
    /// character at code-point index `li`, without a usable cached
    /// position: the result as a code-point index.
    fn mid_following(text: &Text<Self::Class>, bounds: &[usize], li: usize) -> usize;
}

/// The text as the rules see it: each code point's UTF-16 offset and
/// class.
pub struct Text<C> {
    starts: Vec<u32>,
    classes: Vec<C>,
    len: u32,
}

/// Where a UTF-16 offset falls.
enum At {
    /// at the start of the code point with this index (or the end)
    Boundary(usize),
    /// inside the supplementary character with this index
    Mid(usize),
}

impl<C: Copy> Text<C> {
    fn new(text: &[u16], class_of: impl Fn(u32) -> C, lone: C) -> Self {
        let mut starts = Vec::with_capacity(text.len());
        let mut classes = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            starts.push(i as u32);
            let u = text[i];
            if (0xD800..0xDC00).contains(&u) && i + 1 < text.len() && (0xDC00..0xE000).contains(&text[i + 1]) {
                let cp = 0x10000 + (((u as u32) - 0xD800) << 10) + ((text[i + 1] as u32) - 0xDC00);
                classes.push(class_of(cp));
                i += 2;
            } else if (0xD800..0xE000).contains(&u) {
                classes.push(lone);
                i += 1;
            } else {
                classes.push(class_of(u as u32));
                i += 1;
            }
        }
        Text { starts, classes, len: text.len() as u32 }
    }

    /// the classes, one per code point
    pub fn classes(&self) -> &[C] {
        &self.classes
    }

    /// The UTF-16 offset of code-point index `cp` (the text's length for
    /// the end).
    pub fn offset(&self, cp: usize) -> i32 {
        self.starts.get(cp).map_or(self.len, |s| *s) as i32
    }

    fn at(&self, offset: i32) -> At {
        match self.starts.binary_search(&(offset as u32)) {
            Ok(i) => At::Boundary(i),
            Err(i) if offset as u32 == self.len => At::Boundary(i),
            Err(i) => At::Mid(i - 1),
        }
    }
}

/// A BreakIterator over one text: its current position and the cached
/// position the random-access calls leave (sentence.md §6.4; the word
/// instance keeps the same cache, word.md §6).
pub struct BreakIter<R: Rules> {
    text: Text<R::Class>,
    /// the forward segmentation (code-point indices), from 0 to the end
    bounds: Vec<usize>,
    current: i32,
    cache: Option<i32>,
}

impl<R: Rules> Default for BreakIter<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: Rules> BreakIter<R> {
    /// An iterator over the empty text.
    pub fn new() -> Self {
        let mut it = BreakIter { text: Text { starts: Vec::new(), classes: Vec::new(), len: 0 }, bounds: vec![0], current: 0, cache: None };
        it.set_text(&[]);
        it
    }

    /// setText: the iterator stands at 0, with no cached position.
    pub fn set_text(&mut self, text: &[u16]) {
        self.text = Text::new(text, R::class_of, R::LONE_SURROGATE);
        let n = self.text.classes.len();
        self.bounds = vec![0];
        let mut b = 0;
        while b < n {
            b = R::scan(&self.text.classes, b);
            self.bounds.push(b);
        }
        self.current = 0;
        self.cache = None;
    }

    /// the text's length in UTF-16 units
    pub fn text_len(&self) -> i32 {
        self.text.len as i32
    }

    pub fn current(&self) -> i32 {
        self.current
    }

    pub fn first(&mut self) -> i32 {
        self.current = 0;
        0
    }

    pub fn last(&mut self) -> i32 {
        self.current = self.text_len();
        self.current
    }

    /// The forward scan from the current position (which need not be a
    /// boundary); DONE at the end.
    pub fn next(&mut self) -> i32 {
        if self.current >= self.text_len() {
            return DONE;
        }
        let b = match self.text.at(self.current) {
            At::Boundary(i) | At::Mid(i) => self.next_boundary(i),
        };
        self.current = self.text.offset(b);
        self.current
    }

    /// `preceding(current)`; DONE at the start.
    pub fn previous(&mut self) -> i32 {
        if self.current == 0 {
            return DONE;
        }
        match self.preceding(self.current) {
            Ok(r) => r,
            Err(_) => DONE,
        }
    }

    /// The first boundary after `offset` from the scan's start point (the
    /// cached position when below `offset`, else the rules' safe point);
    /// DONE at the end.
    pub fn following(&mut self, offset: i32) -> Result<i32, OffsetOutOfBounds> {
        self.check(offset)?;
        if offset == self.text_len() {
            self.current = offset;
            self.cache = Some(offset);
            return Ok(DONE);
        }
        let cached = self.cache.filter(|k| *k < offset).map(|k| self.cp_of_boundary(k));
        let b = match (self.text.at(offset), cached) {
            (At::Boundary(i), Some(s)) | (At::Mid(i), Some(s)) => self.first_after(s, i),
            (At::Boundary(i), None) => self.first_after(R::safe(&self.text.classes, &self.bounds, i + 1), i),
            (At::Mid(li), None) => R::mid_following(&self.text, &self.bounds, li),
        };
        let r = self.text.offset(b);
        self.current = r;
        self.cache = Some(r);
        Ok(r)
    }

    /// The last boundary before `offset` from the scan's start point;
    /// DONE at the start. Inside a supplementary character, as at its
    /// end.
    pub fn preceding(&mut self, offset: i32) -> Result<i32, OffsetOutOfBounds> {
        self.check(offset)?;
        if offset == 0 {
            self.current = 0;
            return Ok(DONE);
        }
        let x = match self.text.at(offset) {
            At::Boundary(i) => i,
            At::Mid(li) => li + 1,
        };
        let s = match self.cache.filter(|k| *k < offset) {
            Some(k) => self.cp_of_boundary(k),
            None => R::safe(&self.text.classes, &self.bounds, x),
        };
        let mut res = s;
        let mut b = self.next_boundary(s);
        while b < x {
            res = b;
            b = self.next_boundary(b);
        }
        let r = self.text.offset(res);
        self.current = r;
        self.cache = Some(r);
        Ok(r)
    }

    /// true at the start; else whether `following(offset - 1)` lands on
    /// `offset`, which moves the iterator there either way.
    pub fn is_boundary(&mut self, offset: i32) -> Result<bool, OffsetOutOfBounds> {
        self.check(offset)?;
        if offset == 0 {
            return Ok(true);
        }
        Ok(self.following(offset - 1)? == offset)
    }

    fn check(&self, offset: i32) -> Result<(), OffsetOutOfBounds> {
        if offset < 0 || offset > self.text_len() {
            return Err(OffsetOutOfBounds(offset));
        }
        Ok(())
    }

    /// a cached position is always a code-point boundary
    fn cp_of_boundary(&self, offset: i32) -> usize {
        match self.text.at(offset) {
            At::Boundary(i) | At::Mid(i) => i,
        }
    }

    /// the smallest element of the segmentation from `s` above `i`
    fn first_after(&self, s: usize, i: usize) -> usize {
        let mut b = s;
        while b <= i {
            b = self.next_boundary(b);
        }
        b
    }

    /// The scan from `b`: on the forward segmentation the next element of
    /// it (the scan restarts at each boundary, both specs §3.1).
    fn next_boundary(&self, b: usize) -> usize {
        match self.bounds.binary_search(&b) {
            Ok(k) if k + 1 < self.bounds.len() => self.bounds[k + 1],
            _ => R::scan(&self.text.classes, b),
        }
    }
}

/// The class of a code point in a generated (first, last, class) table.
fn lookup(table: &[(u32, u32, u8)], cp: u32) -> Option<u8> {
    let i = table.partition_point(|r| r.1 < cp);
    table.get(i).filter(|r| r.0 <= cp).map(|r| r.2)
}
