// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/api.md, specs/jdk-regex/matching.md (§3), specs/jdk-regex/errors.md (§5)
// No Elastic source code consulted. No JDK source code consulted.

//! `java.util.regex.Matcher`: the three match operations and the search
//! position, the match state and its accessors, regions and bounds, the
//! replacement methods, and the read budget that persists over the
//! matcher's whole life.

use crate::vm::{self, Bounds, LimitExceeded, Vm, NONE};
use crate::Pattern;

/// An exception a Matcher operation throws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchError {
    /// `java.lang.IllegalStateException`
    IllegalState(String),
    /// `java.lang.IndexOutOfBoundsException`
    IndexOutOfBounds(String),
    /// `java.lang.IllegalArgumentException`
    IllegalArgument(String),
    /// the read budget is spent (Painless's regex limit, errors.md §5)
    LimitExceeded,
}

impl From<LimitExceeded> for MatchError {
    fn from(_: LimitExceeded) -> MatchError {
        MatchError::LimitExceeded
    }
}

fn no_match() -> MatchError {
    MatchError::IllegalState("No match found".into())
}

fn no_group(n: i64) -> MatchError {
    MatchError::IndexOutOfBounds(format!("No group {n}"))
}

/// A piece of a parsed replacement string: text, or a group's text.
enum Piece {
    Text(Vec<u16>),
    Group(usize),
}

/// The pieces of a replacement string for a pattern (api.md §7.2-§7.3):
/// its errors depend on the pattern's groups only, not on a match.
fn parse_replacement(pattern: &Pattern, replacement: &str) -> Result<Vec<Piece>, MatchError> {
    let group_count = pattern.group_count();
    let chars: Vec<char> = replacement.chars().collect();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut text: Vec<u16> = Vec::new();
    let mut i = 0;
    let mut buf = [0u16; 2];
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '\\' {
            let Some(&next) = chars.get(i) else {
                return Err(MatchError::IllegalArgument("character to be escaped is missing".into()));
            };
            i += 1;
            text.extend_from_slice(next.encode_utf16(&mut buf));
        } else if c == '$' {
            let Some(&next) = chars.get(i) else {
                return Err(MatchError::IllegalArgument("Illegal group reference: group index is missing".into()));
            };
            let group = if next == '{' {
                i += 1;
                let start = i;
                while chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                    i += 1;
                }
                if chars.get(i) != Some(&'}') {
                    return Err(MatchError::IllegalArgument("named capturing group is missing trailing '}'".into()));
                }
                let name: String = chars[start..i].iter().collect();
                i += 1;
                if name.is_empty() {
                    return Err(MatchError::IllegalArgument("named capturing group has 0 length name".into()));
                }
                if name.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err(MatchError::IllegalArgument(format!(
                        "capturing group name {{{name}}} starts with digit character"
                    )));
                }
                pattern
                    .group_index(&name)
                    .ok_or_else(|| MatchError::IllegalArgument(format!("No group with name {{{name}}}")))?
            } else if let Some(d) = next.to_digit(10) {
                i += 1;
                let mut n = d as usize;
                while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    let more = n * 10 + d as usize;
                    if more > group_count {
                        break;
                    }
                    n = more;
                    i += 1;
                }
                if n > group_count {
                    return Err(no_group(n as i64));
                }
                n
            } else {
                return Err(MatchError::IllegalArgument("Illegal group reference".into()));
            };
            pieces.push(Piece::Text(std::mem::take(&mut text)));
            pieces.push(Piece::Group(group));
        } else {
            text.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    pieces.push(Piece::Text(text));
    Ok(pieces)
}

/// The exception a replacement string throws once a match is replaced by
/// it, if any (one with no group references never throws).
pub fn check_replacement(pattern: &Pattern, replacement: &str) -> Result<(), MatchError> {
    parse_replacement(pattern, replacement).map(|_| ())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Find,
    LookingAt,
    Matches,
}

/// A `java.util.regex.Matcher` over UTF-16 text.
#[derive(Debug)]
pub struct Matcher {
    pattern: Pattern,
    text: Vec<u16>,
    from: usize,
    to: usize,
    anchoring: bool,
    transparent: bool,
    /// the current match state: start and end per group, `NONE` for a
    /// group that did not take part
    groups: Option<Vec<usize>>,
    /// the current match's span, kept by `usePattern`
    span: Option<(usize, usize)>,
    /// where the next `find()` searches from; none once one failed
    next: Option<usize>,
    /// the end of the previous match, for `\G`
    last_end: usize,
    /// where `appendReplacement` copies from
    append_pos: usize,
    hit_end: bool,
    require_end: bool,
    reads: u64,
    budget: Option<u64>,
}

impl Matcher {
    pub(crate) fn new(pattern: Pattern, text: Vec<u16>, budget: Option<u64>) -> Matcher {
        let to = text.len();
        Matcher {
            pattern,
            text,
            from: 0,
            to,
            anchoring: true,
            transparent: false,
            groups: None,
            span: None,
            next: Some(0),
            last_end: 0,
            append_pos: 0,
            hit_end: false,
            require_end: false,
            reads: 0,
            budget,
        }
    }

    /// `pattern()`
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// The input.
    pub fn text(&self) -> &[u16] {
        &self.text
    }

    /// The reads made so far (errors.md §5).
    pub fn reads(&self) -> u64 {
        self.reads
    }

    pub(crate) fn span(&self) -> Option<(usize, usize)> {
        self.span
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            from: self.from,
            to: self.to,
            anchoring: self.anchoring,
            transparent: self.transparent,
            last_end: self.last_end,
        }
    }

    /// One operation: a search from `start`, or an anchored attempt.
    fn run(&mut self, mode: Mode, start: usize) -> Result<bool, MatchError> {
        let pattern = self.pattern.clone();
        let mut vm = Vm::new(pattern.prog(), &self.text, self.bounds(), self.reads, self.budget);
        let found = (|| -> Result<bool, LimitExceeded> {
            match mode {
                Mode::Matches => vm.attempt(start, true),
                Mode::LookingAt => vm.attempt(start, false),
                Mode::Find => {
                    let mut i = start;
                    loop {
                        if vm.attempt(i, false)? {
                            return Ok(true);
                        }
                        if i >= self.to {
                            return Ok(false);
                        }
                        i = vm::step(&self.text, i);
                        if i > self.to {
                            return Ok(false);
                        }
                    }
                }
            }
        })();
        self.reads = vm.reads;
        self.hit_end = vm.hit_end;
        self.require_end = matches!(found, Ok(true)) && vm.req_end;
        let caps = std::mem::take(&mut vm.caps);
        drop(vm);
        let found = found?;
        if found {
            let n = self.pattern.group_count();
            let groups: Vec<usize> = (0..=n).flat_map(|g| [caps[3 * g], caps[3 * g + 1]]).collect();
            let (s, e) = (groups[0], groups[1]);
            self.groups = Some(groups);
            self.span = Some((s, e));
            self.next = Some(if s == e { e + 1 } else { e });
            self.last_end = e;
        } else {
            self.groups = None;
            self.span = None;
            if mode == Mode::Find {
                self.next = None;
            }
        }
        Ok(found)
    }

    /// `find()`
    pub fn find(&mut self) -> Result<bool, MatchError> {
        let Some(start) = self.next.filter(|&s| s <= self.to) else {
            self.groups = None;
            self.span = None;
            self.next = None;
            self.hit_end = false;
            self.require_end = false;
            return Ok(false);
        };
        self.run(Mode::Find, start)
    }

    /// `find(int start)`: the matcher reset, including its region, then a
    /// search from `start`.
    pub fn find_from(&mut self, start: i64) -> Result<bool, MatchError> {
        if start < 0 || start as usize > self.text.len() {
            return Err(MatchError::IndexOutOfBounds("Illegal start index".into()));
        }
        self.reset();
        self.last_end = start as usize;
        self.run(Mode::Find, start as usize)
    }

    /// `matches()`
    pub fn matches(&mut self) -> Result<bool, MatchError> {
        self.run(Mode::Matches, self.from)
    }

    /// `lookingAt()`
    pub fn looking_at(&mut self) -> Result<bool, MatchError> {
        self.run(Mode::LookingAt, self.from)
    }

    /// `reset()`: the region back to the whole input, the match state and
    /// the search position cleared; the bounds settings and the read count
    /// kept.
    pub fn reset(&mut self) -> &mut Matcher {
        self.from = 0;
        self.to = self.text.len();
        self.groups = None;
        self.span = None;
        self.next = Some(0);
        self.last_end = 0;
        self.append_pos = 0;
        self
    }

    /// `region(start, end)`
    pub fn region(&mut self, start: i64, end: i64) -> Result<&mut Matcher, MatchError> {
        let len = self.text.len() as i64;
        if start < 0 || start > len {
            return Err(MatchError::IndexOutOfBounds("start".into()));
        }
        if end < 0 || end > len {
            return Err(MatchError::IndexOutOfBounds("end".into()));
        }
        if start > end {
            return Err(MatchError::IndexOutOfBounds("start > end".into()));
        }
        self.reset();
        self.from = start as usize;
        self.to = end as usize;
        self.next = Some(self.from);
        self.last_end = self.from;
        Ok(self)
    }

    /// `regionStart()`
    pub fn region_start(&self) -> usize {
        self.from
    }

    /// `regionEnd()`
    pub fn region_end(&self) -> usize {
        self.to
    }

    /// `useAnchoringBounds(b)`
    pub fn use_anchoring_bounds(&mut self, b: bool) -> &mut Matcher {
        self.anchoring = b;
        self
    }

    /// `useTransparentBounds(b)`
    pub fn use_transparent_bounds(&mut self, b: bool) -> &mut Matcher {
        self.transparent = b;
        self
    }

    /// `hasAnchoringBounds()`
    pub fn has_anchoring_bounds(&self) -> bool {
        self.anchoring
    }

    /// `hasTransparentBounds()`
    pub fn has_transparent_bounds(&self) -> bool {
        self.transparent
    }

    /// `usePattern(p)`: the position and region kept, the groups dropped
    /// (api.md §4).
    pub fn use_pattern(&mut self, pattern: Pattern) -> &mut Matcher {
        self.groups = self.span.map(|_| vec![NONE; 2 * (pattern.group_count() + 1)]);
        self.pattern = pattern;
        self
    }

    /// `hitEnd()`
    pub fn hit_end(&self) -> bool {
        self.hit_end
    }

    /// `requireEnd()`
    pub fn require_end(&self) -> bool {
        self.require_end
    }

    /// `groupCount()`
    pub fn group_count(&self) -> usize {
        self.pattern.group_count()
    }

    fn group_span(&self, n: i64) -> Result<Option<(usize, usize)>, MatchError> {
        let groups = self.groups.as_ref().ok_or_else(no_match)?;
        if n < 0 || n as usize > self.group_count() {
            return Err(no_group(n));
        }
        let (s, e) = (groups[2 * n as usize], groups[2 * n as usize + 1]);
        Ok((s != NONE && e != NONE).then_some((s, e)))
    }

    /// `group(n)`: none for a group that did not take part.
    pub fn group(&self, n: i64) -> Result<Option<Vec<u16>>, MatchError> {
        Ok(self.group_span(n)?.map(|(s, e)| self.text[s..e].to_vec()))
    }

    /// `group(name)`, as Painless's `namedGroup(name)`.
    pub fn named_group(&self, name: &str) -> Result<Option<Vec<u16>>, MatchError> {
        if self.groups.is_none() {
            return Err(no_match());
        }
        let n = self
            .pattern
            .group_index(name)
            .ok_or_else(|| MatchError::IllegalArgument(format!("No group with name <{name}>")))?;
        self.group(n as i64)
    }

    /// `start()`
    pub fn start(&self) -> Result<usize, MatchError> {
        self.span.map(|(s, _)| s).ok_or_else(no_match)
    }

    /// `end()`
    pub fn end(&self) -> Result<usize, MatchError> {
        self.span.map(|(_, e)| e).ok_or_else(no_match)
    }

    /// `start(n)`: -1 for a group that did not take part.
    pub fn start_of(&self, n: i64) -> Result<i64, MatchError> {
        Ok(self.group_span(n)?.map_or(-1, |(s, _)| s as i64))
    }

    /// `end(n)`: -1 for a group that did not take part.
    pub fn end_of(&self, n: i64) -> Result<i64, MatchError> {
        Ok(self.group_span(n)?.map_or(-1, |(_, e)| e as i64))
    }

    /// `toString()` (api.md §5).
    pub fn to_java_string(&self) -> String {
        let last = match self.group_span(0) {
            Ok(Some((s, e))) => String::from_utf16_lossy(&self.text[s..e]),
            _ => String::new(),
        };
        format!(
            "java.util.regex.Matcher[pattern={} region={},{} lastmatch={}]",
            self.pattern.pattern(),
            self.from,
            self.to,
            last
        )
    }

    /// Counts the reads of copying input text.
    fn copy(&mut self, out: &mut Vec<u16>, s: usize, e: usize) -> Result<(), MatchError> {
        self.reads += (e - s) as u64;
        if self.budget.is_some_and(|b| self.reads > b) {
            return Err(MatchError::LimitExceeded);
        }
        out.extend_from_slice(&self.text[s..e]);
        Ok(())
    }

    /// The expansion of a replacement string for the current match
    /// (api.md §7.2-§7.3).
    fn expand(&mut self, replacement: &str) -> Result<Vec<u16>, MatchError> {
        let mut out: Vec<u16> = Vec::new();
        for piece in parse_replacement(&self.pattern, replacement)? {
            match piece {
                Piece::Text(t) => out.extend_from_slice(&t),
                Piece::Group(group) => {
                    if let Some((s, e)) = self.group_span(group as i64)? {
                        self.copy(&mut out, s, e)?;
                    }
                }
            }
        }
        Ok(out)
    }

    /// `appendReplacement(sb, replacement)`
    pub fn append_replacement(&mut self, out: &mut Vec<u16>, replacement: &str) -> Result<(), MatchError> {
        let (s, e) = self.span.ok_or_else(no_match)?;
        if self.groups.is_none() {
            return Err(no_match());
        }
        let expansion = self.expand(replacement)?;
        self.copy(out, self.append_pos, s)?;
        out.extend_from_slice(&expansion);
        self.append_pos = e;
        Ok(())
    }

    /// `appendReplacement(sb, Matcher.quoteReplacement(literal))`
    pub fn append_literal(&mut self, out: &mut Vec<u16>, literal: &[u16]) -> Result<(), MatchError> {
        let (s, e) = self.span.ok_or_else(no_match)?;
        if self.groups.is_none() {
            return Err(no_match());
        }
        self.copy(out, self.append_pos, s)?;
        out.extend_from_slice(literal);
        self.append_pos = e;
        Ok(())
    }

    /// `appendTail(sb)`
    pub fn append_tail(&mut self, out: &mut Vec<u16>) -> Result<(), MatchError> {
        let len = self.text.len();
        self.copy(out, self.append_pos, len)
    }

    /// `replaceAll(replacement)`
    pub fn replace_all(&mut self, replacement: &str) -> Result<Vec<u16>, MatchError> {
        self.reset();
        if !self.find()? {
            return Ok(self.text.clone());
        }
        let mut out = Vec::new();
        loop {
            self.append_replacement(&mut out, replacement)?;
            if !self.find()? {
                break;
            }
        }
        self.append_tail(&mut out)?;
        Ok(out)
    }

    /// `replaceFirst(replacement)`
    pub fn replace_first(&mut self, replacement: &str) -> Result<Vec<u16>, MatchError> {
        self.reset();
        if !self.find()? {
            return Ok(self.text.clone());
        }
        let mut out = Vec::new();
        self.append_replacement(&mut out, replacement)?;
        self.append_tail(&mut out)?;
        Ok(out)
    }
}
