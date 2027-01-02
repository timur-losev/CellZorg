// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/syntax.md, specs/jdk-regex/errors.md
// No Elastic source code consulted. No JDK source code consulted.

//! The pattern compiler's front end: the `\Q…\E` rewrite, the grammar,
//! the flags in effect at each construct, and every compile error with the
//! description and index the JDK reports (errors.md §1-§2).

use crate::ast::{Assert, ClassExpr, Fold, Greed, Node};
use crate::unicode::{block_by_name, gc, script_by_name, Binary, Prop};
use crate::{
    CompileError, PatternSyntaxError, CANON_EQ, CASE_INSENSITIVE, COMMENTS, DOTALL, LITERAL, MULTILINE,
    UNICODE_CASE, UNICODE_CHARACTER_CLASS, UNIX_LINES,
};

/// A parsed pattern.
pub(crate) struct Parsed {
    pub node: Node,
    /// the number of capturing groups
    pub groups: usize,
    /// named groups and their numbers, in definition order
    pub names: Vec<(String, usize)>,
    /// what `Pattern.flags()` reports: the given flags and the inline
    /// flags in effect at the end of the top-level pattern (syntax.md §9.3)
    pub flags: u32,
}

pub(crate) fn parse(pattern: &str, flags: u32) -> Result<Parsed, CompileError> {
    let mut flags = flags;
    if flags & UNICODE_CHARACTER_CLASS != 0 {
        flags |= UNICODE_CASE;
    }
    if flags & CANON_EQ != 0 {
        if crate::unicode::canon_eq_too_complex(pattern) {
            return Err(CompileError::TooComplex);
        }
        return Err(CompileError::Unsupported("the CANON_EQ flag".into()));
    }
    if flags & LITERAL != 0 {
        let fold = fold_of(flags);
        let items = pattern.chars().map(|c| Node::Char { cp: c as u32, fold, typed: true }).collect();
        return Ok(Parsed { node: seq(items), groups: 0, names: Vec::new(), flags });
    }
    let mut parser = Parser { p: rewrite_quotes(pattern), pos: 0, flags, groups: 0, names: Vec::new(), pattern };
    let node = parser.alternation()?;
    if parser.pos < parser.p.len() {
        // the alternation stops only at the end or at a `)`
        return Err(parser.error("Unmatched closing ')'", parser.pos as i64 - 1));
    }
    Ok(Parsed { node, groups: parser.groups, names: parser.names, flags: parser.flags })
}

/// `\Q…\E` removed, each quoted character other than an ASCII letter or
/// digit escaped: the text the error indexes count in (errors.md §1.3).
fn rewrite_quotes(pattern: &str) -> Vec<u32> {
    let cps: Vec<u32> = pattern.chars().map(|c| c as u32).collect();
    let mut out = Vec::with_capacity(cps.len());
    let mut i = 0;
    while i < cps.len() {
        let c = cps[i];
        if c == '\\' as u32 && i + 1 < cps.len() {
            if cps[i + 1] == 'Q' as u32 {
                i += 2;
                while i < cps.len() {
                    if cps[i] == '\\' as u32 && cps.get(i + 1) == Some(&('E' as u32)) {
                        i += 2;
                        break;
                    }
                    let q = cps[i];
                    if !char::from_u32(q).is_some_and(|q| q.is_ascii_alphanumeric()) {
                        out.push('\\' as u32);
                    }
                    out.push(q);
                    i += 1;
                }
                continue;
            }
            out.extend_from_slice(&cps[i..i + 2]);
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn fold_of(flags: u32) -> Fold {
    if flags & CASE_INSENSITIVE == 0 {
        Fold::None
    } else if flags & UNICODE_CASE != 0 {
        Fold::Unicode
    } else {
        Fold::Ascii
    }
}

fn seq(mut items: Vec<Node>) -> Node {
    match items.len() {
        0 => Node::Empty,
        1 => items.pop().unwrap_or(Node::Empty),
        _ => Node::Seq(items),
    }
}

/// What an escape denotes.
enum Esc {
    Char { cp: u32, typed: bool },
    Set(ClassExpr),
    Node(Node),
}

/// An element of a character class before ranges are formed.
enum ClassItem {
    Char(u32),
    Set(ClassExpr),
}

fn ranges(r: &[(u32, u32)]) -> ClassExpr {
    ClassExpr::ranges(r)
}

fn fixed(e: ClassExpr) -> ClassExpr {
    ClassExpr::Fixed(Box::new(e))
}

fn prop(p: Prop) -> ClassExpr {
    ClassExpr::Prop(p)
}

const LINE_BREAK_SET: &[(u32, u32)] = &[(0x0A, 0x0D), (0x85, 0x85), (0x2028, 0x2029)];
const H_SPACE: &[(u32, u32)] = &[
    (0x09, 0x09),
    (0x20, 0x20),
    (0xA0, 0xA0),
    (0x1680, 0x1680),
    (0x180E, 0x180E),
    (0x2000, 0x200A),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
];
const ASCII_PUNCT: &[(u32, u32)] = &[(0x21, 0x2F), (0x3A, 0x40), (0x5B, 0x60), (0x7B, 0x7E)];
const ASCII_ALPHA: &[(u32, u32)] = &[(0x41, 0x5A), (0x61, 0x7A)];

struct Parser<'a> {
    /// the rewritten pattern, as code points
    p: Vec<u32>,
    pos: usize,
    flags: u32,
    /// capturing groups opened so far
    groups: usize,
    names: Vec<(String, usize)>,
    pattern: &'a str,
}

fn is_comment_space(c: u32) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

fn is_line_end(c: u32) -> bool {
    matches!(c, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

fn ch(c: char) -> Option<u32> {
    Some(c as u32)
}

impl Parser<'_> {
    fn len(&self) -> i64 {
        self.p.len() as i64
    }

    fn error(&self, description: impl Into<String>, index: i64) -> CompileError {
        CompileError::Syntax(PatternSyntaxError {
            description: description.into(),
            index,
            pattern: self.pattern.to_string(),
        })
    }

    fn fold(&self) -> Fold {
        fold_of(self.flags)
    }

    fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    fn raw(&self) -> Option<u32> {
        self.p.get(self.pos).copied()
    }

    fn raw_at(&self, i: usize) -> Option<u32> {
        self.p.get(i).copied()
    }

    /// Skips whitespace and `#` comments under COMMENTS.
    fn skip_space(&mut self) {
        if !self.has(COMMENTS) {
            return;
        }
        while let Some(c) = self.raw() {
            if is_comment_space(c) {
                self.pos += 1;
            } else if c == '#' as u32 {
                while let Some(c) = self.raw() {
                    if is_line_end(c) {
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u32> {
        self.skip_space();
        self.raw()
    }

    fn alternation(&mut self) -> Result<Node, CompileError> {
        let mut branches = vec![self.sequence()?];
        while self.peek() == ch('|') {
            self.pos += 1;
            branches.push(self.sequence()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap_or(Node::Empty) } else { Node::Alt(branches) })
    }

    fn sequence(&mut self) -> Result<Node, CompileError> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' as u32 || c == ')' as u32 {
                break;
            }
            if let Some(atom) = self.atom(c)? {
                items.push(self.quantified(atom)?);
            }
        }
        Ok(seq(items))
    }

    /// One atom; none for a flag group or an ignored counted closure.
    fn atom(&mut self, c: u32) -> Result<Option<Node>, CompileError> {
        let fold = self.fold();
        let node = match char::from_u32(c).unwrap_or('\0') {
            '(' => return self.group(),
            '[' => {
                let expr = self.class()?;
                Node::Class { expr: Box::new(expr), fold }
            }
            '.' => {
                self.pos += 1;
                Node::Any { dotall: self.has(DOTALL), unix: self.has(UNIX_LINES) }
            }
            '^' => {
                self.pos += 1;
                let unix = self.has(UNIX_LINES);
                Node::Assert(if self.has(MULTILINE) { Assert::LineBegin { unix } } else { Assert::Begin })
            }
            '$' => {
                self.pos += 1;
                let unix = self.has(UNIX_LINES);
                Node::Assert(if self.has(MULTILINE) { Assert::LineEnd { unix } } else { Assert::End { unix } })
            }
            '\\' => match self.escape(false)? {
                Esc::Char { cp, typed } => Node::Char { cp, fold, typed },
                Esc::Set(expr) => Node::Class { expr: Box::new(expr), fold },
                Esc::Node(node) => node,
            },
            q @ ('*' | '+' | '?') => {
                return Err(self.error(format!("Dangling meta character '{q}'"), self.pos as i64));
            }
            '{' => {
                // a counted closure with nothing to repeat is ignored
                self.counted()?;
                return Ok(None);
            }
            _ => {
                self.pos += 1;
                Node::Char { cp: c, fold, typed: true }
            }
        };
        Ok(Some(node))
    }

    /// The quantifiers after an atom (syntax.md §6).
    fn quantified(&mut self, atom: Node) -> Result<Node, CompileError> {
        let (min, max) = match self.peek().and_then(char::from_u32) {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => self.counted()?,
            _ => return Ok(atom),
        };
        let greed = match self.peek().and_then(char::from_u32) {
            Some('?') => {
                self.pos += 1;
                Greed::Lazy
            }
            Some('+') => {
                self.pos += 1;
                Greed::Possessive
            }
            _ => Greed::Greedy,
        };
        let end = self.pos - 1;
        // a second quantifier dangles; a counted closure is ignored
        loop {
            match self.peek().and_then(char::from_u32) {
                Some(q @ ('*' | '+' | '?')) => {
                    return Err(self.error(format!("Dangling meta character '{q}'"), self.pos as i64));
                }
                Some('{') => {
                    self.counted()?;
                }
                _ => break,
            }
        }
        Ok(Node::Repeat { body: Box::new(atom), min, max, greed, end })
    }

    /// `{n}`, `{n,}` or `{n,m}` at the current `{`.
    fn counted(&mut self) -> Result<(u32, Option<u32>), CompileError> {
        self.pos += 1;
        let after_brace = self.pos as i64;
        if !self.raw().is_some_and(is_digit) {
            return Err(self.error("Illegal repetition", after_brace));
        }
        let min = self.count()?;
        self.skip_space();
        let max = match self.raw().and_then(char::from_u32) {
            Some('}') => Some(min),
            Some(',') => {
                self.pos += 1;
                self.skip_space();
                if self.raw().is_some_and(is_digit) {
                    let max = self.count()?;
                    self.skip_space();
                    Some(max)
                } else {
                    None
                }
            }
            _ => return Err(self.error("Unclosed counted closure", self.pos as i64)),
        };
        if self.raw() != ch('}') {
            return Err(self.error("Unclosed counted closure", self.pos as i64));
        }
        if max.is_some_and(|max| max < min) {
            return Err(self.error("Illegal repetition range", self.pos as i64));
        }
        self.pos += 1;
        Ok((min, max))
    }

    /// Decimal digits that must fit a signed 32-bit int.
    fn count(&mut self) -> Result<u32, CompileError> {
        let mut value: u64 = 0;
        while let Some(c) = self.raw().filter(|&c| is_digit(c)) {
            value = value * 10 + u64::from(c - '0' as u32);
            if value > i32::MAX as u64 {
                return Err(self.error("Illegal repetition range", self.pos as i64));
            }
            self.pos += 1;
        }
        Ok(value as u32)
    }

    /// A group at the current `(`; none for a flag group `(?i)`.
    fn group(&mut self) -> Result<Option<Node>, CompileError> {
        self.pos += 1;
        let saved = self.flags;
        enum Kind {
            Capturing(usize),
            Plain,
            Atomic,
            Look { behind: bool, negative: bool },
        }
        let kind = if self.peek() == ch('?') {
            self.pos += 1;
            match self.peek().and_then(char::from_u32) {
                None => return Err(self.error("Unknown inline modifier", self.len())),
                Some(':') => {
                    self.pos += 1;
                    Kind::Plain
                }
                Some(c @ ('=' | '!')) => {
                    self.pos += 1;
                    Kind::Look { behind: false, negative: c == '!' }
                }
                Some('>') => {
                    self.pos += 1;
                    Kind::Atomic
                }
                Some('<') => {
                    self.pos += 1;
                    match self.raw().and_then(char::from_u32) {
                        Some(c @ ('=' | '!')) => {
                            self.pos += 1;
                            Kind::Look { behind: true, negative: c == '!' }
                        }
                        _ => {
                            let (name, gt) = self.group_name()?;
                            if self.names.iter().any(|(n, _)| *n == name) {
                                return Err(self.error(
                                    format!("Named capturing group <{name}> is already defined"),
                                    gt as i64,
                                ));
                            }
                            self.groups += 1;
                            self.names.push((name, self.groups));
                            Kind::Capturing(self.groups)
                        }
                    }
                }
                Some(_) => {
                    if !self.inline_flags()? {
                        // `(?flags)`: in effect to the end of the enclosing group
                        return Ok(None);
                    }
                    Kind::Plain
                }
            }
        } else {
            self.groups += 1;
            Kind::Capturing(self.groups)
        };
        let body = self.alternation()?;
        if self.peek() != ch(')') {
            return Err(self.error("Unclosed group", self.len()));
        }
        let end = self.pos;
        self.pos += 1;
        self.flags = saved;
        let body = Box::new(body);
        Ok(Some(match kind {
            Kind::Capturing(index) => Node::Group { index: Some(index), body, end },
            Kind::Plain => Node::Group { index: None, body, end },
            Kind::Atomic => Node::Atomic { body, end },
            Kind::Look { behind: false, negative } => Node::Look { behind: false, negative, body, min: 0, max: None },
            Kind::Look { behind: true, negative } => {
                let info = lookbehind_bounds(&body).map_err(|e| {
                    self.error("Look-behind group does not have an obvious maximum length", e.index() as i64)
                })?;
                let max = info.max.map(|m| m.min(usize::MAX as u64) as usize);
                Node::Look { behind: true, negative, body, min: info.min as usize, max }
            }
        }))
    }

    /// The letters of `(?idmsuxUc-idmsuxUc)` or `(?…:`; true when a `:`
    /// opens a group with the flags scoped to it.
    fn inline_flags(&mut self) -> Result<bool, CompileError> {
        let mut on = true;
        loop {
            let Some(c) = self.raw() else {
                return Err(self.error("Unknown inline modifier", self.len()));
            };
            let flag = match char::from_u32(c).unwrap_or('\0') {
                'i' => CASE_INSENSITIVE,
                'd' => UNIX_LINES,
                'm' => MULTILINE,
                's' => DOTALL,
                'u' => UNICODE_CASE,
                'x' => COMMENTS,
                'U' => UNICODE_CHARACTER_CLASS,
                'c' => CANON_EQ,
                '-' => {
                    on = false;
                    self.pos += 1;
                    continue;
                }
                ')' => {
                    self.pos += 1;
                    return Ok(false);
                }
                ':' => {
                    self.pos += 1;
                    return Ok(true);
                }
                _ => return Err(self.error("Unknown inline modifier", self.pos as i64)),
            };
            if on {
                self.flags |= flag;
                if flag == UNICODE_CHARACTER_CLASS {
                    self.flags |= UNICODE_CASE;
                }
            } else if flag == UNICODE_CHARACTER_CLASS {
                self.flags &= !(UNICODE_CHARACTER_CLASS | UNICODE_CASE);
            } else {
                self.flags &= !flag;
            }
            self.pos += 1;
        }
    }

    /// A group name at the current position and the position of its `>`.
    fn group_name(&mut self) -> Result<(String, usize), CompileError> {
        let start = self.pos;
        if !self.raw().and_then(char::from_u32).is_some_and(|c| c.is_ascii_alphabetic()) {
            return Err(self.error("capturing group name does not start with a Latin letter", start as i64));
        }
        let mut i = start + 1;
        while self.raw_at(i).and_then(char::from_u32).is_some_and(|c| c.is_ascii_alphanumeric()) {
            i += 1;
        }
        if self.raw_at(i) != ch('>') {
            return Err(self.error("named capturing group is missing trailing '>'", i as i64));
        }
        let name = self.p[start..i].iter().filter_map(|&c| char::from_u32(c)).collect();
        self.pos = i + 1;
        Ok((name, i))
    }

    /// The escape at the current `\`.
    fn escape(&mut self, in_class: bool) -> Result<Esc, CompileError> {
        let b = self.pos;
        let Some(c) = self.raw_at(b + 1) else {
            self.pos = b + 1;
            return Err(self.error("Unescaped trailing backslash", self.len()));
        };
        self.pos = b + 2;
        let letter_at = (b + 1) as i64;
        let illegal = |s: &Self| s.error("Illegal/unsupported escape sequence", letter_at);
        let unicode_classes = self.has(UNICODE_CHARACTER_CLASS);
        let set = |e: ClassExpr, negated: bool| {
            let e = fixed(e);
            Ok(Esc::Set(if negated { ClassExpr::Not(Box::new(e)) } else { e }))
        };
        let Some(letter) = char::from_u32(c) else {
            return Ok(Esc::Char { cp: c, typed: true });
        };
        match letter {
            '0' => self.octal(),
            '1'..='9' => {
                if in_class {
                    return Err(illegal(self));
                }
                let mut group = (c - '0' as u32) as usize;
                while let Some(d) = self.raw().filter(|&d| is_digit(d)) {
                    let next = group * 10 + (d - '0' as u32) as usize;
                    if next > self.groups {
                        break;
                    }
                    group = next;
                    self.pos += 1;
                }
                Ok(Esc::Node(Node::BackRef { group, fold: self.fold(), end: self.pos - 1 }))
            }
            't' => Ok(Esc::Char { cp: 0x09, typed: false }),
            'n' => Ok(Esc::Char { cp: 0x0A, typed: false }),
            'r' => Ok(Esc::Char { cp: 0x0D, typed: false }),
            'f' => Ok(Esc::Char { cp: 0x0C, typed: false }),
            'a' => Ok(Esc::Char { cp: 0x07, typed: false }),
            'e' => Ok(Esc::Char { cp: 0x1B, typed: false }),
            'c' => match self.raw() {
                Some(x) => {
                    self.pos += 1;
                    Ok(Esc::Char { cp: x ^ 0x40, typed: false })
                }
                None => Err(self.error("Illegal control escape sequence", letter_at)),
            },
            'x' => self.hex(),
            'u' => self.unicode_escape(),
            'N' => self.char_name(),
            'd' => set(if unicode_classes { prop(Prop::Gc(gc::bit(gc::ND))) } else { ranges(&[(0x30, 0x39)]) }, false),
            'D' => set(if unicode_classes { prop(Prop::Gc(gc::bit(gc::ND))) } else { ranges(&[(0x30, 0x39)]) }, true),
            's' | 'S' => set(
                if unicode_classes {
                    prop(Prop::Binary(Binary::WhiteSpace))
                } else {
                    ranges(&[(0x09, 0x0D), (0x20, 0x20)])
                },
                letter == 'S',
            ),
            'w' | 'W' => set(
                if unicode_classes {
                    prop(Prop::UnicodeWord)
                } else {
                    ranges(&[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)])
                },
                letter == 'W',
            ),
            'h' | 'H' => set(ranges(H_SPACE), letter == 'H'),
            'v' | 'V' => set(ranges(LINE_BREAK_SET), letter == 'V'),
            'p' | 'P' => self.property(letter == 'P'),
            'R' => {
                if in_class {
                    return Err(illegal(self));
                }
                let lit = |cp| Node::Char { cp, fold: Fold::None, typed: false };
                let pair = Node::Seq(vec![lit(0x0D), lit(0x0A)]);
                let one = Node::Class { expr: Box::new(fixed(ranges(LINE_BREAK_SET))), fold: Fold::None };
                Ok(Esc::Node(Node::Alt(vec![pair, one])))
            }
            'X' => {
                if in_class {
                    return Err(illegal(self));
                }
                Err(CompileError::Unsupported("the extended grapheme cluster escape \\X".into()))
            }
            'b' => {
                if in_class {
                    return Err(illegal(self));
                }
                if self.raw() == ch('{') {
                    if self.raw_at(self.pos + 1) == ch('g') {
                        if self.raw_at(self.pos + 2) == ch('}') {
                            return Err(CompileError::Unsupported(
                                "the grapheme cluster boundary \\b{g}".into(),
                            ));
                        }
                        return Err(self.error("Illegal/unsupported escape sequence", (self.pos + 2) as i64));
                    }
                    return Err(self.error("Illegal repetition", (self.pos + 1) as i64));
                }
                Ok(Esc::Node(Node::Assert(Assert::Word { negated: false, unicode: unicode_classes })))
            }
            'B' | 'A' | 'G' | 'Z' | 'z' => {
                if in_class {
                    return Err(illegal(self));
                }
                if letter == 'B' && self.raw() == ch('{') {
                    return Err(self.error("Illegal repetition", (self.pos + 1) as i64));
                }
                let unix = self.has(UNIX_LINES);
                Ok(Esc::Node(Node::Assert(match letter {
                    'B' => Assert::Word { negated: true, unicode: unicode_classes },
                    'A' => Assert::Begin,
                    'G' => Assert::LastMatch,
                    'Z' => Assert::End { unix },
                    _ => Assert::EndOfInput,
                })))
            }
            'k' => {
                if in_class {
                    return Err(illegal(self));
                }
                if self.raw() != ch('<') {
                    return Err(self.error(
                        "\\k is not followed by '<' for named capturing group",
                        self.pos as i64,
                    ));
                }
                self.pos += 1;
                let (name, gt) = self.group_name()?;
                match self.names.iter().find(|(n, _)| *n == name) {
                    Some(&(_, group)) => Ok(Esc::Node(Node::BackRef { group, fold: self.fold(), end: gt })),
                    None => Err(self.error(format!("named capturing group <{name}> does not exist"), gt as i64)),
                }
            }
            l if l.is_ascii_alphabetic() => Err(illegal(self)),
            _ => Ok(Esc::Char { cp: c, typed: true }),
        }
    }

    /// `\0n`, `\0nn`, `\0mnn` (syntax.md §1.2).
    fn octal(&mut self) -> Result<Esc, CompileError> {
        let digit = |c: Option<u32>| c.filter(|&c| (0x30..=0x37).contains(&c)).map(|c| c - 0x30);
        let Some(d1) = digit(self.raw()) else {
            return Err(self.error("Illegal octal escape sequence", self.pos as i64));
        };
        self.pos += 1;
        let mut value = d1;
        if let Some(d2) = digit(self.raw()) {
            self.pos += 1;
            value = value * 8 + d2;
            if d1 <= 3 {
                if let Some(d3) = digit(self.raw()) {
                    self.pos += 1;
                    value = value * 8 + d3;
                }
            }
        }
        Ok(Esc::Char { cp: value, typed: false })
    }

    /// `\xhh` and `\x{h…h}`.
    fn hex(&mut self) -> Result<Esc, CompileError> {
        let at = self.pos;
        match self.raw().and_then(hex_value) {
            Some(h1) => {
                self.pos += 1;
                let Some(h2) = self.raw().and_then(hex_value) else {
                    return Err(self.error("Illegal hexadecimal escape sequence", self.pos as i64));
                };
                self.pos += 1;
                Ok(Esc::Char { cp: h1 * 16 + h2, typed: false })
            }
            None if self.raw() == ch('{') => {
                self.pos += 1;
                if !self.raw().is_some_and(|c| hex_value(c).is_some()) {
                    return Err(self.error("Illegal hexadecimal escape sequence", at as i64));
                }
                let mut value: u32 = 0;
                while let Some(h) = self.raw().and_then(hex_value) {
                    value = value.saturating_mul(16).saturating_add(h);
                    if value > 0x10FFFF {
                        return Err(self.error("Hexadecimal codepoint is too big", self.pos as i64));
                    }
                    self.pos += 1;
                }
                if self.raw() != ch('}') {
                    return Err(self.error("Unclosed hexadecimal escape sequence", self.pos as i64));
                }
                self.pos += 1;
                Ok(Esc::Char { cp: value, typed: false })
            }
            None => Err(self.error("Illegal hexadecimal escape sequence", at as i64)),
        }
    }

    fn hex4(&mut self) -> Result<u32, CompileError> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(h) = self.raw().and_then(hex_value) else {
                return Err(self.error("Illegal Unicode escape sequence", self.pos as i64));
            };
            value = value * 16 + h;
            self.pos += 1;
        }
        Ok(value)
    }

    /// `\uhhhh`; a high and a low surrogate escape in a row are one
    /// supplementary character.
    fn unicode_escape(&mut self) -> Result<Esc, CompileError> {
        let value = self.hex4()?;
        if (0xD800..=0xDBFF).contains(&value) && self.raw() == ch('\\') && self.raw_at(self.pos + 1) == ch('u') {
            let back = self.pos;
            self.pos += 2;
            match self.hex4() {
                Ok(low) if (0xDC00..=0xDFFF).contains(&low) => {
                    let cp = 0x10000 + ((value - 0xD800) << 10) + (low - 0xDC00);
                    return Ok(Esc::Char { cp, typed: false });
                }
                _ => self.pos = back,
            }
        }
        Ok(Esc::Char { cp: value, typed: false })
    }

    /// `\N{name}`: the syntax is checked; names need the JDK's character
    /// name table, which this crate does not hold.
    fn char_name(&mut self) -> Result<Esc, CompileError> {
        if self.raw() != ch('{') {
            return Err(self.error("Illegal character name escape sequence", self.pos as i64));
        }
        let open = self.pos;
        let Some(close) = (open + 1..self.p.len()).find(|&i| self.p[i] == '}' as u32) else {
            return Err(self.error("Unclosed character name escape sequence", self.len() - 1));
        };
        if close == open + 1 {
            return Err(self.error("Unknown character name []", close as i64));
        }
        Err(CompileError::Unsupported("character names in \\N{…}".into()))
    }

    /// `\p…` and `\P…` (syntax.md §4).
    fn property(&mut self, negated: bool) -> Result<Esc, CompileError> {
        let (name, at): (String, usize) = match self.peek() {
            None => {
                return Err(self.error("Unknown character property name {\u{0}}", self.len()));
            }
            Some(c) if c == '{' as u32 => {
                let open = self.pos;
                let Some(close) = (open + 1..self.p.len()).find(|&i| self.p[i] == '}' as u32) else {
                    return Err(self.error("Unclosed character family", self.len()));
                };
                if close == open + 1 {
                    return Err(self.error("Empty character family", close as i64));
                }
                self.pos = close + 1;
                (self.p[open + 1..close].iter().filter_map(|&c| char::from_u32(c)).collect(), close)
            }
            Some(c) => {
                let at = self.pos;
                self.pos += 1;
                (char::from_u32(c).map(String::from).unwrap_or_default(), at)
            }
        };
        let expr = self.resolve_property(&name, at)?;
        Ok(Esc::Set(if negated { ClassExpr::Not(Box::new(expr)) } else { expr }))
    }

    fn resolve_property(&self, name: &str, at: usize) -> Result<ClassExpr, CompileError> {
        let unknown = || self.error(format!("Unknown character property name {{{name}}}"), at as i64);
        let case_insensitive = self.has(CASE_INSENSITIVE);
        let category = |mask: u32| {
            let cased = [gc::bit(gc::LU), gc::bit(gc::LL), gc::bit(gc::LT)];
            if case_insensitive && cased.contains(&mask) {
                prop(Prop::Gc(gc::LC))
            } else {
                prop(Prop::Gc(mask))
            }
        };
        let any_case = |p: Prop| if case_insensitive { prop(Prop::AnyCase) } else { prop(p) };
        if let Some((key, value)) = name.split_once('=') {
            let unknown_pair =
                || self.error(format!("Unknown Unicode property {{name=<{key}>, value=<{value}>}}"), at as i64);
            return match key.to_ascii_lowercase().as_str() {
                "gc" | "general_category" => gc::by_name(value).map(category).ok_or_else(unknown_pair),
                "script" | "sc" => script_by_name(value).map(prop).ok_or_else(unknown_pair),
                "block" | "blk" => block_by_name(value).map(prop).ok_or_else(unknown_pair),
                _ => Err(unknown_pair()),
            };
        }
        if let Some(rest) = name.strip_prefix("In") {
            return block_by_name(rest).map(prop).ok_or_else(unknown);
        }
        if let Some(rest) = name.strip_prefix("Is") {
            if let Some(mask) = gc::by_name(rest) {
                return Ok(category(mask));
            }
            if let Some(p) = Binary::by_is_name(rest) {
                let key: String = rest.chars().filter(|&c| c != '_').map(|c| c.to_ascii_uppercase()).collect();
                if case_insensitive && matches!(key.as_str(), "LOWERCASE" | "UPPERCASE" | "TITLECASE") {
                    return Ok(prop(Prop::AnyCase));
                }
                return Ok(prop(p));
            }
            if let Some(e) = self.posix(rest) {
                return Ok(e);
            }
            return script_by_name(rest).map(prop).ok_or_else(unknown);
        }
        if let Some(e) = self.posix(name) {
            return Ok(e);
        }
        let java = match name {
            "all" => prop(Prop::All),
            "javaLowerCase" => any_case(Prop::Binary(Binary::Lowercase)),
            "javaUpperCase" => any_case(Prop::Binary(Binary::Uppercase)),
            "javaTitleCase" => any_case(Prop::Gc(gc::bit(gc::LT))),
            "javaWhitespace" => prop(Prop::Binary(Binary::JavaWhitespace)),
            "javaMirrored" => prop(Prop::Binary(Binary::Mirrored)),
            "javaLetter" => prop(Prop::Gc(gc::L)),
            "javaDigit" => prop(Prop::Gc(gc::bit(gc::ND))),
            "javaLetterOrDigit" => prop(Prop::LetterOrDigit),
            "javaAlphabetic" => prop(Prop::Binary(Binary::Alphabetic)),
            "javaIdeographic" => prop(Prop::Binary(Binary::Ideographic)),
            "javaDefined" => prop(Prop::Assigned),
            "javaSpaceChar" => prop(Prop::Gc(gc::Z)),
            "javaISOControl" => prop(Prop::IsoControl),
            "javaIdentifierIgnorable" => prop(Prop::Binary(Binary::JavaIdentifierIgnorable)),
            "javaJavaIdentifierStart" => prop(Prop::Binary(Binary::JavaIdentifierStart)),
            "javaJavaIdentifierPart" => prop(Prop::Binary(Binary::JavaIdentifierPart)),
            "javaUnicodeIdentifierStart" => prop(Prop::Binary(Binary::UnicodeIdentifierStart)),
            "javaUnicodeIdentifierPart" => prop(Prop::Binary(Binary::UnicodeIdentifierPart)),
            _ => match gc::by_name(name) {
                Some(mask) => category(mask),
                None => return Err(unknown()),
            },
        };
        Ok(java)
    }

    /// The POSIX classes, ASCII unless UNICODE_CHARACTER_CLASS (syntax.md
    /// §4.2, and the UNICODE_CHARACTER_CLASS table of the Pattern doc).
    fn posix(&self, name: &str) -> Option<ClassExpr> {
        let case_insensitive = self.has(CASE_INSENSITIVE);
        let e = if self.has(UNICODE_CHARACTER_CLASS) {
            let cased = |p: Prop| if case_insensitive { prop(Prop::AnyCase) } else { prop(p) };
            match name {
                "Lower" => cased(Prop::Binary(Binary::Lowercase)),
                "Upper" => cased(Prop::Binary(Binary::Uppercase)),
                "ASCII" => ranges(&[(0, 0x7F)]),
                "Alpha" => prop(Prop::Binary(Binary::Alphabetic)),
                "Digit" => prop(Prop::Gc(gc::bit(gc::ND))),
                "Alnum" => ClassExpr::Union(vec![
                    prop(Prop::Binary(Binary::Alphabetic)),
                    prop(Prop::Gc(gc::bit(gc::ND))),
                ]),
                "Punct" => prop(Prop::Gc(gc::P)),
                "Graph" => prop(Prop::UnicodeGraph),
                "Print" => ClassExpr::Inter(vec![
                    ClassExpr::Union(vec![prop(Prop::UnicodeGraph), prop(Prop::UnicodeBlank)]),
                    ClassExpr::Not(Box::new(prop(Prop::Gc(gc::bit(gc::CC))))),
                ]),
                "Blank" => prop(Prop::UnicodeBlank),
                "Cntrl" => prop(Prop::Gc(gc::bit(gc::CC))),
                "XDigit" => ClassExpr::Union(vec![
                    prop(Prop::Gc(gc::bit(gc::ND))),
                    prop(Prop::Binary(Binary::HexDigit)),
                ]),
                "Space" => prop(Prop::Binary(Binary::WhiteSpace)),
                _ => return None,
            }
        } else {
            match name {
                "Lower" if case_insensitive => ranges(ASCII_ALPHA),
                "Upper" if case_insensitive => ranges(ASCII_ALPHA),
                "Lower" => ranges(&[(0x61, 0x7A)]),
                "Upper" => ranges(&[(0x41, 0x5A)]),
                "ASCII" => ranges(&[(0, 0x7F)]),
                "Alpha" => ranges(ASCII_ALPHA),
                "Digit" => ranges(&[(0x30, 0x39)]),
                "Alnum" => ranges(&[(0x30, 0x39), (0x41, 0x5A), (0x61, 0x7A)]),
                "Punct" => ranges(ASCII_PUNCT),
                "Graph" => ranges(&[(0x21, 0x7E)]),
                "Print" => ranges(&[(0x20, 0x7E)]),
                "Blank" => ranges(&[(0x09, 0x09), (0x20, 0x20)]),
                "Cntrl" => ranges(&[(0, 0x1F), (0x7F, 0x7F)]),
                "XDigit" => ranges(&[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)]),
                "Space" => ranges(&[(0x09, 0x0D), (0x20, 0x20)]),
                _ => return None,
            }
        };
        Some(fixed(e))
    }

    /// A character class at the current `[` (syntax.md §2).
    fn class(&mut self) -> Result<ClassExpr, CompileError> {
        self.pos += 1;
        let negated = if self.raw() == ch('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut operands: Vec<ClassExpr> = Vec::new();
        let mut current: Vec<ClassExpr> = Vec::new();
        let mut first = true;
        // the second `&` of the first `&&`, where an empty class is reported
        let mut first_and: Option<usize> = None;
        loop {
            let c = if first { self.raw() } else { self.peek() };
            let Some(c) = c else {
                return Err(self.error("Unclosed character class", self.len() - 1));
            };
            if c == ']' as u32 {
                self.pos += 1;
                if first {
                    current.push(ClassExpr::single(c));
                    first = false;
                    continue;
                }
                break;
            }
            first = false;
            if c == '[' as u32 {
                let nested = self.class()?;
                current.push(nested);
                continue;
            }
            if c == '&' as u32 && self.raw_at(self.pos + 1) == ch('&') {
                first_and.get_or_insert(self.pos + 1);
                self.pos += 2;
                if !current.is_empty() {
                    operands.push(union(std::mem::take(&mut current)));
                }
                continue;
            }
            match self.class_item(c)? {
                ClassItem::Set(e) => current.push(e),
                ClassItem::Char(lo) => current.push(self.maybe_range(lo)?),
            }
        }
        if !current.is_empty() {
            operands.push(union(current));
        }
        let expr = match operands.len() {
            0 => return Err(self.error("Bad class syntax", first_and.unwrap_or(self.pos - 1) as i64)),
            1 => operands.pop().unwrap_or(ClassExpr::Union(Vec::new())),
            _ => ClassExpr::Inter(operands),
        };
        Ok(if negated { ClassExpr::Not(Box::new(expr)) } else { expr })
    }

    fn class_item(&mut self, c: u32) -> Result<ClassItem, CompileError> {
        if c == '\\' as u32 {
            return Ok(match self.escape(true)? {
                Esc::Char { cp, .. } => ClassItem::Char(cp),
                Esc::Set(e) => ClassItem::Set(e),
                Esc::Node(_) => {
                    return Err(self.error("Illegal/unsupported escape sequence", self.pos as i64 - 1));
                }
            });
        }
        self.pos += 1;
        Ok(ClassItem::Char(c))
    }

    /// `lo` alone, or the range it starts.
    fn maybe_range(&mut self, lo: u32) -> Result<ClassExpr, CompileError> {
        let back = self.pos;
        if self.peek() != ch('-') {
            self.pos = back;
            return Ok(ClassExpr::single(lo));
        }
        self.pos += 1;
        let next = self.peek();
        let not_range = match next {
            None => true,
            Some(n) if n == ']' as u32 || n == '[' as u32 => true,
            _ => false,
        };
        if not_range {
            // the `-` is a member of its own, read next
            self.pos = back;
            return Ok(ClassExpr::single(lo));
        }
        let Some(n) = next else { return Ok(ClassExpr::single(lo)) };
        let hi = if n == '\\' as u32 {
            let letter = self.raw_at(self.pos + 1);
            if letter == ch('p') || letter == ch('P') {
                return Err(self.error("Illegal/unsupported escape sequence", (self.pos + 1) as i64));
            }
            match self.escape(true)? {
                Esc::Char { cp, .. } => cp,
                _ => return Err(self.error("Illegal character range", self.pos as i64 - 1)),
            }
        } else {
            self.pos += 1;
            n
        };
        if hi < lo {
            return Err(self.error("Illegal character range", self.pos as i64 - 1));
        }
        Ok(ClassExpr::Range(lo, hi))
    }
}

fn union(mut items: Vec<ClassExpr>) -> ClassExpr {
    if items.len() == 1 {
        items.pop().unwrap_or(ClassExpr::Union(Vec::new()))
    } else {
        ClassExpr::Union(items)
    }
}

fn is_digit(c: u32) -> bool {
    (0x30..=0x39).contains(&c)
}

fn hex_value(c: u32) -> Option<u32> {
    char::from_u32(c)?.to_digit(16)
}

/// A lookbehind body's width bounds (syntax.md §8, matching.md §9).
struct Width {
    min: u64,
    /// none: unbounded
    max: Option<u64>,
    /// contains an alternation
    alt: bool,
    /// a single-character atom, or a group of exactly one
    single: bool,
}

/// Why a lookbehind has no obvious maximum length, and where.
enum WidthError {
    /// a back reference: re-pointed to the innermost group around it
    BackRef(usize),
    At(usize),
}

impl WidthError {
    fn index(&self) -> usize {
        match self {
            WidthError::BackRef(i) | WidthError::At(i) => *i,
        }
    }
}

fn fixed_width(w: u64) -> Width {
    Width { min: w, max: Some(w), alt: false, single: false }
}

fn lookbehind_bounds(node: &Node) -> Result<Width, WidthError> {
    Ok(match node {
        Node::Empty | Node::Assert(_) | Node::Look { .. } => fixed_width(0),
        Node::Char { cp, typed, .. } => {
            let w = if *typed && *cp > 0xFFFF { 2 } else { 1 };
            Width { single: true, ..fixed_width(w) }
        }
        Node::Class { .. } | Node::Any { .. } => Width { single: true, ..fixed_width(1) },
        Node::Seq(items) => {
            let mut w = fixed_width(0);
            for item in items {
                let i = lookbehind_bounds(item)?;
                w.min += i.min;
                w.max = w.max.zip(i.max).map(|(a, b)| a + b);
                w.alt |= i.alt;
            }
            w
        }
        Node::Alt(branches) => {
            let mut w = Width { min: u64::MAX, max: Some(0), alt: true, single: false };
            for branch in branches {
                let b = lookbehind_bounds(branch)?;
                w.min = w.min.min(b.min);
                w.max = w.max.zip(b.max).map(|(a, b)| a.max(b));
            }
            w
        }
        Node::Group { body, end, .. } | Node::Atomic { body, end } => match lookbehind_bounds(body) {
            Err(WidthError::BackRef(_)) => return Err(WidthError::At(*end)),
            other => other?,
        },
        Node::BackRef { end, .. } => return Err(WidthError::BackRef(*end)),
        Node::Repeat { body, min, max, end, .. } => {
            let b = lookbehind_bounds(body)?;
            let (min, max) = (u64::from(*min), max.map(u64::from));
            if min == 0 && max == Some(1) {
                Width { min: 0, max: b.max, alt: b.alt, single: false }
            } else if b.single {
                Width { min: b.min * min, max: max.zip(b.max).map(|(m, w)| m * w), alt: false, single: false }
            } else if max.is_none() || b.alt || b.max != Some(b.min) {
                return Err(WidthError::At(*end));
            } else {
                Width { min: b.min * min, max: max.map(|m| m * b.min), alt: false, single: false }
            }
        }
    })
}
