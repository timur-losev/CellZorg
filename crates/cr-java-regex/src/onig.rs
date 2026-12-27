// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/joni-regex/behavior.md
// No Elastic source code consulted. No Joni or Oniguruma source code consulted.

//! Regular expressions as the Oniguruma-style engine that Elasticsearch's
//! grok embeds compiles and matches them: its pattern syntax and compile
//! errors, its line anchors and ASCII shorthand classes, its named groups
//! (a name may be given to several groups; numbered groups capture only in
//! a pattern without names), searched over text with a time limit.
//!
//! Written clean-room from the black-box specification in specs/joni-regex
//! (probes of a reference node). The pattern is parsed into the nodes of
//! the java.util.regex engine of this crate and runs on its backtracking
//! machine. Constructs the engine recognizes but this crate does not hold
//! (the absent operator, conditionals, subexpression calls, grapheme
//! clusters, multi-character case folds) are refused as
//! [`CompileError::Unsupported`] or noted in DIVERGENCES.

use std::time::Instant;

use crate::ast::{Assert, ClassExpr, Fold, Greed, Node};
use crate::compile::{self, Program};
use crate::unicode::{self, gc, Binary, Prop};
use crate::vm::{self, Bounds, Vm, NONE};

/// Why a pattern does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// the engine's message (behavior.md), thrown as a SyntaxException
    Syntax(String),
    /// a message of the engine's ValueException (behavior.md §9)
    Value(String),
    /// a message of its CharacterPropertyException (behavior.md §9)
    Property(String),
    /// the engine accepts the pattern, but it uses something this crate
    /// does not implement (named here)
    Unsupported(String),
}

impl CompileError {
    /// The engine's message; for Unsupported, what is not supported.
    pub fn message(&self) -> &str {
        match self {
            CompileError::Syntax(m) | CompileError::Value(m) | CompileError::Property(m) | CompileError::Unsupported(m) => m,
        }
    }

    /// The exception the engine throws, as Elasticsearch renders its
    /// class name; None for Unsupported.
    pub fn exception(&self) -> Option<&'static str> {
        match self {
            CompileError::Syntax(_) => Some("syntax_exception"),
            CompileError::Value(_) => Some("value_exception"),
            CompileError::Property(_) => Some("character_property_exception"),
            CompileError::Unsupported(_) => None,
        }
    }
}

/// The time limit passed during a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interrupted;

/// A compiled pattern.
pub struct Regex {
    source: String,
    prog: Program,
    names: Vec<(String, Vec<usize>)>,
    warnings: Vec<String>,
}

impl std::fmt::Debug for Regex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "onig::Regex({:?})", self.source)
    }
}

/// The span of each group of a match, in bytes of the text searched
/// (group 0: the whole match); none for a group that did not take part.
pub type Spans = Vec<Option<(usize, usize)>>;

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, CompileError> {
        let chars: Vec<char> = pattern.chars().collect();
        let has_names = has_named_group(&chars);
        // the first pass numbers the groups, so that a reference may name
        // a group defined after it
        let first = Parser::new(&chars, has_names, None).run()?;
        let known = Known { names: first.names, groups: first.groups };
        let parsed = Parser::new(&chars, has_names, Some(&known)).run()?;
        let prog = compile::compile(&parsed.node, parsed.groups);
        Ok(Regex { source: pattern.to_string(), prog, names: parsed.names, warnings: parsed.warnings })
    }

    /// The warnings the engine gave while it compiled the pattern, in
    /// the order of their constructs (behavior.md §8): an unknown escape
    /// of a letter, a `\p` or `\P` without its braces.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The pattern as written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The names, in the order of their first definition, each with the
    /// numbers of its groups (behavior.md §6).
    pub fn names(&self) -> &[(String, Vec<usize>)] {
        &self.names
    }

    /// The leftmost match in `text`; `deadline`: when to give up.
    pub fn search(&self, text: &str, deadline: Option<Instant>) -> Result<Option<Spans>, Interrupted> {
        let units: Vec<u16> = text.encode_utf16().collect();
        // the byte offset of each UTF-16 index
        let mut byte_at: Vec<usize> = Vec::with_capacity(units.len() + 1);
        let mut b = 0;
        for c in text.chars() {
            for _ in 0..c.len_utf16() {
                byte_at.push(b);
            }
            b += c.len_utf8();
        }
        byte_at.push(b);
        let bounds = Bounds { from: 0, to: units.len(), anchoring: true, transparent: false, last_end: 0 };
        let mut machine = Vm::new(&self.prog, &units, bounds, 0, None);
        machine.deadline = deadline;
        let mut start = 0;
        loop {
            match machine.attempt(start, false) {
                Err(_) => return Err(Interrupted),
                Ok(true) => break,
                Ok(false) => {}
            }
            if start >= units.len() {
                return Ok(None);
            }
            start = vm::step(&units, start);
        }
        let caps = &machine.caps;
        let spans = (0..=self.prog.groups)
            .map(|g| {
                let (s, e) = (caps[3 * g], caps[3 * g + 1]);
                (s != NONE && e != NONE).then(|| (byte_at[s], byte_at[e]))
            })
            .collect();
        Ok(Some(spans))
    }
}

/// Whether the pattern defines a named group (a rough scan: escapes and
/// bracket expressions skipped).
fn has_named_group(p: &[char]) -> bool {
    let mut i = 0;
    let mut depth = 0;
    while i < p.len() {
        match p[i] {
            '\\' => i += 1,
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            '(' if depth == 0 && p.get(i + 1) == Some(&'?') => match (p.get(i + 2), p.get(i + 3)) {
                (Some('<'), Some(c)) if *c != '=' && *c != '!' => return true,
                (Some('\''), _) => return true,
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
    false
}

fn value(message: impl Into<String>) -> CompileError {
    CompileError::Value(message.into())
}

fn property(message: impl Into<String>) -> CompileError {
    CompileError::Property(message.into())
}

fn syntax(message: impl Into<String>) -> CompileError {
    CompileError::Syntax(message.into())
}

fn unsupported(what: impl Into<String>) -> CompileError {
    CompileError::Unsupported(what.into())
}

const MAX_REPEAT: u64 = 100_000;

/// How the shorthand classes and POSIX brackets read (behavior.md §3).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Classes {
    /// shorthands ASCII, POSIX brackets Unicode
    Default,
    /// `(?a)`: all ASCII
    Ascii,
    /// `(?u)`: all Unicode
    Unicode,
}

#[derive(Clone, Copy, Debug)]
struct Opts {
    icase: bool,
    dotall: bool,
    extended: bool,
    classes: Classes,
}

impl Opts {
    fn fold(self) -> Fold {
        if self.icase {
            Fold::Unicode
        } else {
            Fold::None
        }
    }
}

/// What the first pass found.
struct Known {
    names: Vec<(String, Vec<usize>)>,
    groups: usize,
}

struct Parsed {
    node: Node,
    groups: usize,
    names: Vec<(String, Vec<usize>)>,
    warnings: Vec<String>,
}

struct Parser<'a> {
    p: &'a [char],
    pos: usize,
    has_names: bool,
    known: Option<&'a Known>,
    groups: usize,
    names: Vec<(String, Vec<usize>)>,
    warnings: Vec<String>,
}

/// What a `(` begins.
enum Group {
    Node(Node),
    /// `(?#…)`
    Comment,
    /// `(?imx-imx)`: options for the rest of the enclosing group
    Options(Opts),
}

/// An escape's meaning.
enum Esc {
    Char(u32),
    Set(ClassExpr),
    Node(Node),
}

impl<'a> Parser<'a> {
    fn new(p: &'a [char], has_names: bool, known: Option<&'a Known>) -> Parser<'a> {
        Parser { p, pos: 0, has_names, known, groups: 0, names: Vec::new(), warnings: Vec::new() }
    }

    fn run(mut self) -> Result<Parsed, CompileError> {
        let opts = Opts { icase: false, dotall: false, extended: false, classes: Classes::Default };
        let node = self.alternation(opts)?;
        if self.pos < self.p.len() {
            // the alternation stops only at the end or at a `)`
            return Err(syntax("unmatched close parenthesis"));
        }
        Ok(Parsed { node, groups: self.groups, names: self.names, warnings: self.warnings })
    }

    fn peek(&self) -> Option<char> {
        self.p.get(self.pos).copied()
    }

    fn peek_at(&self, k: usize) -> Option<char> {
        self.p.get(self.pos + k).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_extended(&mut self, opts: Opts) {
        if !opts.extended {
            return;
        }
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else if c == '#' {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn alternation(&mut self, opts: Opts) -> Result<Node, CompileError> {
        let mut branches = vec![self.sequence(opts)?];
        while self.eat('|') {
            branches.push(self.sequence(opts)?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap_or(Node::Empty) } else { Node::Alt(branches) })
    }

    fn sequence(&mut self, opts: Opts) -> Result<Node, CompileError> {
        let mut items: Vec<Node> = Vec::new();
        loop {
            self.skip_extended(opts);
            let Some(c) = self.peek() else { break };
            if c == '|' || c == ')' {
                break;
            }
            if matches!(c, '*' | '+' | '?') || (c == '{' && self.interval().is_some()) {
                return Err(syntax("target of repeat operator is not specified"));
            }
            let atom = match c {
                '(' => {
                    self.pos += 1;
                    match self.group(opts)? {
                        Group::Node(n) => n,
                        Group::Comment => continue,
                        Group::Options(inner) => {
                            // the options hold to the end of the enclosing group,
                            // its later alternatives included
                            let rest = self.alternation(inner)?;
                            items.push(Node::Group { index: None, body: Box::new(rest), end: 0 });
                            break;
                        }
                    }
                }
                '[' => {
                    self.pos += 1;
                    let expr = self.class(opts)?;
                    Node::Class { expr: Box::new(expr), fold: opts.fold() }
                }
                '.' => {
                    self.pos += 1;
                    Node::Any { dotall: opts.dotall, unix: true }
                }
                '^' => {
                    self.pos += 1;
                    Node::Assert(Assert::OnigLineBegin)
                }
                '$' => {
                    self.pos += 1;
                    Node::Assert(Assert::LineEnd { unix: true })
                }
                '\\' => {
                    self.pos += 1;
                    match self.escape(opts, false)? {
                        Esc::Char(cp) => Node::Char { cp, fold: opts.fold(), typed: true },
                        Esc::Set(expr) => Node::Class { expr: Box::new(ClassExpr::Fixed(Box::new(expr))), fold: Fold::None },
                        Esc::Node(n) => n,
                    }
                }
                c => {
                    self.pos += 1;
                    Node::Char { cp: c as u32, fold: opts.fold(), typed: true }
                }
            };
            let atom = self.quantifiers(atom, opts)?;
            items.push(atom);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Seq(items),
        })
    }

    /// An interval at the position (`{n}`, `{n,}`, `{,m}`, `{n,m}`): its
    /// bounds and length; none when the text there is not one (it is then
    /// literal text).
    fn interval(&self) -> Option<(Option<u64>, Option<u64>, bool, usize)> {
        let mut i = self.pos;
        if self.p.get(i) != Some(&'{') {
            return None;
        }
        i += 1;
        let number = |i: &mut usize| {
            let start = *i;
            let mut v: u64 = 0;
            while let Some(d) = self.p.get(*i).and_then(|c| c.to_digit(10)) {
                v = v.saturating_mul(10).saturating_add(u64::from(d));
                *i += 1;
            }
            (*i > start).then_some(v)
        };
        let low = number(&mut i);
        let comma = self.p.get(i) == Some(&',');
        let high = if comma {
            i += 1;
            number(&mut i)
        } else {
            low
        };
        if self.p.get(i) != Some(&'}') || (low.is_none() && high.is_none()) {
            return None;
        }
        Some((low, high, comma, i + 1 - self.pos))
    }

    fn quantifiers(&mut self, mut atom: Node, opts: Opts) -> Result<Node, CompileError> {
        loop {
            self.skip_extended(opts);
            let (min, max, greed) = match self.peek() {
                Some(c @ ('*' | '+' | '?')) => {
                    self.pos += 1;
                    let (min, max) = match c {
                        '*' => (0, None),
                        '+' => (1, None),
                        _ => (0, Some(1)),
                    };
                    let greed = if self.eat('?') {
                        Greed::Lazy
                    } else if self.eat('+') {
                        Greed::Possessive
                    } else {
                        Greed::Greedy
                    };
                    (min, max, greed)
                }
                Some('{') => {
                    let Some((low, high, comma, len)) = self.interval() else { break };
                    let low = low.unwrap_or(0);
                    // the lower bound read as a syntax error, the upper as a
                    // value error (behavior.md §9)
                    if low > MAX_REPEAT {
                        return Err(syntax("too big number for repeat range"));
                    }
                    if high.is_some_and(|h| h > MAX_REPEAT) {
                        return Err(value("too big number for repeat range"));
                    }
                    if high.is_some_and(|h| h < low) {
                        return Err(value("upper is smaller than lower in repeat range"));
                    }
                    self.pos += len;
                    let max = if comma { high } else { Some(low) };
                    // an interval and a following `+`: the `+` is a repeat of its own
                    let greed = if self.eat('?') { Greed::Lazy } else { Greed::Greedy };
                    (low as u32, max.map(|m| m as u32), greed)
                }
                _ => break,
            };
            atom = Node::Repeat { body: Box::new(atom), min, max, greed, end: 0 };
        }
        Ok(atom)
    }

    /// After `(`.
    fn group(&mut self, opts: Opts) -> Result<Group, CompileError> {
        if !self.eat('?') {
            let index = if self.has_names {
                None
            } else {
                self.groups += 1;
                Some(self.groups)
            };
            let body = self.group_body(opts)?;
            return Ok(Group::Node(Node::Group { index, body: Box::new(body), end: 0 }));
        }
        let Some(c) = self.peek() else {
            return Err(syntax("end pattern in group"));
        };
        match c {
            ':' => {
                self.pos += 1;
                let body = self.group_body(opts)?;
                Ok(Group::Node(Node::Group { index: None, body: Box::new(body), end: 0 }))
            }
            '>' => {
                self.pos += 1;
                let body = self.group_body(opts)?;
                Ok(Group::Node(Node::Atomic { body: Box::new(body), end: 0 }))
            }
            '=' | '!' => {
                self.pos += 1;
                let body = self.group_body(opts)?;
                Ok(Group::Node(Node::Look { behind: false, negative: c == '!', body: Box::new(body), min: 0, max: Some(0) }))
            }
            '<' if matches!(self.peek_at(1), Some('=' | '!')) => {
                let negative = self.peek_at(1) == Some('!');
                self.pos += 2;
                let body = self.group_body(opts)?;
                let (min, max) = lookbehind_width(&body).ok_or_else(|| syntax("invalid pattern in look-behind"))?;
                Ok(Group::Node(Node::Look { behind: true, negative, body: Box::new(body), min, max: Some(max) }))
            }
            '<' | '\'' => {
                self.pos += 1;
                let name = self.group_name(if c == '<' { '>' } else { '\'' })?;
                self.groups += 1;
                let index = self.groups;
                match self.names.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, groups)) => groups.push(index),
                    None => self.names.push((name, vec![index])),
                }
                let body = self.group_body(opts)?;
                Ok(Group::Node(Node::Group { index: Some(index), body: Box::new(body), end: 0 }))
            }
            '#' => {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == ')' {
                        return Ok(Group::Comment);
                    }
                }
                Err(syntax("end pattern in group"))
            }
            '~' => Err(unsupported("the absent operator (?~...)")),
            // a numbered condition in a pattern with names fails as a numbered
            // reference does, before conditionals as a whole are refused
            '(' if self.has_names && matches!(self.peek_at(1), Some('0'..='9' | '+' | '-')) => {
                Err(value("numbered backref/call is not allowed. (use name)"))
            }
            '(' => Err(unsupported("conditional groups (?(...)...)")),
            _ => self.options(opts),
        }
    }

    /// `(?imx-imx)` or `(?imx-imx:…)`, after `(?`.
    fn options(&mut self, opts: Opts) -> Result<Group, CompileError> {
        let mut o = opts;
        let mut negate = false;
        loop {
            let Some(c) = self.peek() else {
                return Err(syntax("end pattern in group"));
            };
            self.pos += 1;
            match c {
                '-' => negate = true,
                'i' => o.icase = !negate,
                'm' => o.dotall = !negate,
                'x' => o.extended = !negate,
                'a' => o.classes = Classes::Ascii,
                'u' => o.classes = Classes::Unicode,
                'd' => o.classes = Classes::Default,
                ')' => return Ok(Group::Options(o)),
                ':' => {
                    let body = self.group_body(o)?;
                    return Ok(Group::Node(Node::Group { index: None, body: Box::new(body), end: 0 }));
                }
                _ => return Err(syntax("undefined group option")),
            }
        }
    }

    fn group_body(&mut self, opts: Opts) -> Result<Node, CompileError> {
        let body = self.alternation(opts)?;
        if !self.eat(')') {
            return Err(syntax("end pattern with unmatched parenthesis"));
        }
        Ok(body)
    }

    fn group_name(&mut self, close: char) -> Result<String, CompileError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == close {
                let name: String = self.p[start..self.pos].iter().collect();
                self.pos += 1;
                if name.is_empty() {
                    return Err(value("group name is empty"));
                }
                if name.starts_with(|c: char| c.is_ascii_digit()) {
                    // the closing character is part of the name the
                    // message gives when it ends the pattern (behavior.md §6)
                    let shown = if self.pos == self.p.len() { format!("{name}{close}") } else { name };
                    return Err(value(format!("invalid group name <{shown}>")));
                }
                return Ok(name);
            }
            self.pos += 1;
        }
        let name: String = self.p[start..].iter().collect();
        Err(value(format!("invalid group name <{name}>")))
    }

    /// A back-reference to a named group: the name's groups, the last
    /// defined tried first.
    fn named_backref(&self, name: &str, opts: Opts) -> Result<Node, CompileError> {
        if name.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+') {
            if self.has_names {
                return Err(value("numbered backref/call is not allowed. (use name)"));
            }
            return Err(unsupported("numbered back-references written \\k<n>"));
        }
        if name.len() > 1 && name[1..].contains(['+', '-']) {
            return Err(unsupported("back-references with a level (\\k<name+n>)"));
        }
        let Some(known) = self.known else {
            return Ok(Node::Empty);
        };
        let Some((_, groups)) = known.names.iter().find(|(n, _)| n == name) else {
            return Err(value(format!("undefined name <{name}> reference")));
        };
        let refs: Vec<Node> = groups.iter().rev().map(|&group| Node::BackRef { group, fold: opts.fold(), end: 0 }).collect();
        Ok(if refs.len() == 1 {
            refs.into_iter().next().unwrap_or(Node::Empty)
        } else {
            Node::Atomic { body: Box::new(Node::Alt(refs)), end: 0 }
        })
    }

    /// After `\`.
    fn escape(&mut self, opts: Opts, in_class: bool) -> Result<Esc, CompileError> {
        let Some(c) = self.peek() else {
            return Err(syntax("end pattern at escape"));
        };
        self.pos += 1;
        let ch = |v: u32| Ok(Esc::Char(v));
        match c {
            't' => ch(0x09),
            'n' => ch(0x0A),
            'r' => ch(0x0D),
            'f' => ch(0x0C),
            'v' => ch(0x0B),
            'a' => ch(0x07),
            'e' => ch(0x1B),
            'x' => self.hex(),
            'c' => self.control(),
            'C' if self.peek() == Some('-') && self.peek_at(1).is_some() => {
                self.pos += 1;
                self.control()
            }
            'M' if self.peek() == Some('-') && self.peek_at(1).is_some() => {
                self.pos += 1;
                let v = match self.peek() {
                    Some('\\') => {
                        self.pos += 1;
                        match self.escape(opts, in_class)? {
                            Esc::Char(v) => v,
                            _ => return Err(unsupported("a meta escape of a class")),
                        }
                    }
                    Some(c) => {
                        self.pos += 1;
                        c as u32
                    }
                    None => return Err(syntax("end pattern at meta")),
                };
                ch((v & 0xFF) | 0x80)
            }
            '0'..='9' => self.digits(c, opts, in_class),
            'w' | 'W' | 'd' | 'D' | 's' | 'S' | 'h' | 'H' => {
                let set = self.shorthand(c.to_ascii_lowercase(), opts);
                Ok(Esc::Set(if c.is_ascii_uppercase() { ClassExpr::Not(Box::new(set)) } else { set }))
            }
            'p' | 'P' if self.peek() == Some('{') => {
                self.pos += 1;
                let negated_by_caret = self.eat('^');
                let set = self.property()?;
                Ok(Esc::Set(if (c == 'P') != negated_by_caret { ClassExpr::Not(Box::new(set)) } else { set }))
            }
            // without its braces: a warning naming the whole pattern, and
            // the letter itself
            'p' | 'P' => {
                let source: String = self.p.iter().collect();
                self.warnings.push(format!("invalid Unicode Property \\{c}: /{source}/"));
                ch(c as u32)
            }
            _ if in_class => match c {
                'b' => ch(0x08),
                _ => {
                    // the letters no escape of a bracket expression takes
                    if c.is_ascii_alphabetic() && !"CDHMSWabcdefhnrstuvwx".contains(c) {
                        self.warnings.push(format!("Unknown escape \\{c} is ignored"));
                    }
                    ch(c as u32)
                }
            },
            'b' | 'B' => {
                let negated = c == 'B';
                // the Unicode word boundary, though `\w` is ASCII
                // (behavior.md §3.1); ASCII under `(?a)`
                Ok(Esc::Node(Node::Assert(if opts.classes == Classes::Ascii {
                    Assert::AsciiWord { negated }
                } else {
                    Assert::Word { negated, unicode: true }
                })))
            }
            'A' => Ok(Esc::Node(Node::Assert(Assert::Begin))),
            'z' => Ok(Esc::Node(Node::Assert(Assert::EndOfInput))),
            'Z' => Ok(Esc::Node(Node::Assert(Assert::End { unix: true }))),
            'G' => Ok(Esc::Node(Node::Assert(Assert::LastMatch))),
            'K' => Ok(Esc::Node(Node::Empty)),
            'R' => Ok(Esc::Node(line_break())),
            'X' => Err(unsupported("extended grapheme clusters (\\X)")),
            'k' if matches!(self.peek(), Some('<' | '\'')) => {
                let close = if self.eat('<') {
                    '>'
                } else {
                    self.pos += 1;
                    '\''
                };
                let start = self.pos;
                while self.peek().is_some_and(|c| c != close) {
                    self.pos += 1;
                }
                let name: String = self.p[start..self.pos].iter().collect();
                if !self.eat(close) {
                    return Err(value(format!("invalid backref number/name <{name}>")));
                }
                Ok(Esc::Node(self.named_backref(&name, opts)?))
            }
            'g' if matches!(self.peek(), Some('<' | '\'')) => Err(unsupported("subexpression calls (\\g<name>)")),
            _ => {
                // the letters no escape outside a bracket expression takes
                if c.is_ascii_alphabetic() && !"ABCDGHKMQRSWXZabcdefghknrstuvwxz".contains(c) {
                    self.warnings.push(format!("Unknown escape \\{c} is ignored"));
                }
                ch(c as u32)
            }
        }
    }

    /// After `\x`.
    fn hex(&mut self) -> Result<Esc, CompileError> {
        if self.peek() == Some('{') {
            let mut i = self.pos + 1;
            let mut v: u64 = 0;
            let mut n = 0;
            while let Some(d) = self.p.get(i).and_then(|c| c.to_digit(16)) {
                v = v.saturating_mul(16).saturating_add(u64::from(d));
                i += 1;
                n += 1;
            }
            if n == 0 || self.p.get(i) != Some(&'}') {
                // not a code point: the letter
                return Ok(Esc::Char('x' as u32));
            }
            self.pos = i + 1;
            if v > 0x7FFF_FFFF || n > 8 {
                return Err(value("too big wide-char value"));
            }
            if v > 0x10FFFF {
                return Err(unsupported("code points above U+10FFFF"));
            }
            return Ok(Esc::Char(v as u32));
        }
        let mut v = 0;
        for _ in 0..2 {
            match self.peek().and_then(|c| c.to_digit(16)) {
                Some(d) => {
                    v = v * 16 + d;
                    self.pos += 1;
                }
                None => break,
            }
        }
        Ok(Esc::Char(v))
    }

    /// After `\c` or `\C-`.
    fn control(&mut self) -> Result<Esc, CompileError> {
        let Some(c) = self.peek() else {
            return Err(syntax("end pattern at control"));
        };
        self.pos += 1;
        Ok(Esc::Char(if c == '?' { 0x7F } else { (c as u32) & 0x1F }))
    }

    /// After `\` and a digit: an octal escape or a numbered back-reference.
    fn digits(&mut self, first: char, opts: Opts, in_class: bool) -> Result<Esc, CompileError> {
        let octal_from = |p: &mut Parser, start: usize| -> Result<Esc, CompileError> {
            p.pos = start;
            let mut v = 0;
            for _ in 0..3 {
                match p.peek().and_then(|c| c.to_digit(8)) {
                    Some(d) => {
                        v = v * 8 + d;
                        p.pos += 1;
                    }
                    None => break,
                }
            }
            if v > 0xFF {
                return Err(syntax("too big number"));
            }
            Ok(Esc::Char(v))
        };
        let start = self.pos - 1;
        if first == '0' || in_class {
            if first == '0' {
                // `\0` and up to two more octal digits
                let mut v = 0;
                for _ in 0..2 {
                    match self.peek().and_then(|c| c.to_digit(8)) {
                        Some(d) => {
                            v = v * 8 + d;
                            self.pos += 1;
                        }
                        None => break,
                    }
                }
                return Ok(Esc::Char(v));
            }
            return octal_from(self, start);
        }
        let mut n: u64 = u64::from(first.to_digit(10).unwrap_or(0));
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(u64::from(d));
            self.pos += 1;
        }
        let total = self.known.map(|k| k.groups as u64);
        let backref = n <= 9 || total.is_some_and(|t| n <= t);
        if !backref && first.to_digit(8).is_some() {
            return octal_from(self, start);
        }
        if self.has_names {
            return Err(value("numbered backref/call is not allowed. (use name)"));
        }
        match total {
            None => Ok(Esc::Node(Node::Empty)),
            Some(t) if n <= t => Ok(Esc::Node(Node::BackRef { group: n as usize, fold: opts.fold(), end: 0 })),
            Some(_) => Err(value("invalid backref number/name")),
        }
    }

    /// `\w`, `\d`, `\s`, `\h` (behavior.md §3.1).
    fn shorthand(&self, c: char, opts: Opts) -> ClassExpr {
        let unicode = opts.classes == Classes::Unicode;
        match (c, unicode) {
            ('w', false) => ClassExpr::ranges(&[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)]),
            ('w', true) => ClassExpr::Prop(Prop::UnicodeWord),
            ('d', false) => ClassExpr::Range(0x30, 0x39),
            ('d', true) => ClassExpr::Prop(Prop::Gc(gc::bit(gc::ND))),
            ('s', false) => ClassExpr::ranges(&[(0x09, 0x0D), (0x20, 0x20)]),
            ('s', true) => ClassExpr::Prop(Prop::Binary(Binary::WhiteSpace)),
            _ => ClassExpr::ranges(&[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)]),
        }
    }

    /// After `\p{` (and a `^`): a property name and `}`.
    fn property(&mut self) -> Result<ClassExpr, CompileError> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-')) {
            self.pos += 1;
        }
        let name: String = self.p[start..self.pos].iter().collect();
        let invalid = || property(format!("invalid character property name <{name}>"));
        if !self.eat('}') {
            return Err(invalid());
        }
        property_by_name(&name).ok_or_else(invalid)
    }

    /// After `[`: a bracket expression to its `]`.
    fn class(&mut self, opts: Opts) -> Result<ClassExpr, CompileError> {
        let negated = self.eat('^');
        let body = self.class_items(opts, true)?;
        Ok(if negated { ClassExpr::Not(Box::new(body)) } else { body })
    }

    fn has_later_close(&self) -> bool {
        let mut i = self.pos + 1;
        while i < self.p.len() {
            match self.p[i] {
                '\\' => i += 1,
                ']' => return true,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn class_items(&mut self, opts: Opts, at_start: bool) -> Result<ClassExpr, CompileError> {
        let premature = || syntax("premature end of char-class");
        let mut items: Vec<ClassExpr> = Vec::new();
        let mut first = at_start;
        loop {
            let Some(c) = self.peek() else { return Err(premature()) };
            if c == ']' && !(first && self.has_later_close()) {
                if first {
                    return Err(syntax("empty char-class"));
                }
                self.pos += 1;
                return Ok(ClassExpr::Union(items));
            }
            if c == '&' && self.peek_at(1) == Some('&') {
                self.pos += 2;
                let left = ClassExpr::Union(items);
                let right = self.class_items(opts, false)?;
                return Ok(ClassExpr::Inter(vec![left, right]));
            }
            first = false;
            let item = self.class_item(opts)?;
            match item {
                ClassItem::Char(lo) if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c != ']') => {
                    self.pos += 1;
                    match self.class_item(opts)? {
                        ClassItem::Char(hi) => {
                            if lo > hi {
                                return Err(value("empty range in char class"));
                            }
                            items.push(ClassExpr::Range(lo, hi));
                        }
                        ClassItem::Set(_) => return Err(syntax("char-class value at end of range")),
                    }
                }
                ClassItem::Char(cp) => items.push(ClassExpr::Char(cp)),
                ClassItem::Set(_) if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c != ']') => {
                    return Err(value("unmatched range specifier in char-class"));
                }
                ClassItem::Set(set) => items.push(set),
            }
        }
    }

    fn class_item(&mut self, opts: Opts) -> Result<ClassItem, CompileError> {
        let Some(c) = self.peek() else { return Err(syntax("premature end of char-class")) };
        self.pos += 1;
        match c {
            '[' => {
                if self.peek() == Some(':') {
                    if let Some(set) = self.posix_bracket(opts)? {
                        return Ok(ClassItem::Set(set));
                    }
                }
                let negated = self.eat('^');
                let body = self.class_items(opts, true)?;
                Ok(ClassItem::Set(if negated { ClassExpr::Not(Box::new(body)) } else { body }))
            }
            '\\' => Ok(match self.escape(opts, true)? {
                Esc::Char(cp) => ClassItem::Char(cp),
                Esc::Set(set) => ClassItem::Set(set),
                Esc::Node(_) => return Err(unsupported("an escape of a node inside a class")),
            }),
            c => Ok(ClassItem::Char(c as u32)),
        }
    }

    /// At `:` after `[`: `[:name:]` or `[:^name:]`; none when the text is
    /// not of that form (it is then a nested class).
    fn posix_bracket(&mut self, opts: Opts) -> Result<Option<ClassExpr>, CompileError> {
        let mut i = self.pos + 1;
        let negated = self.p.get(i) == Some(&'^');
        if negated {
            i += 1;
        }
        let start = i;
        while self.p.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
            i += 1;
        }
        if self.p.get(i) != Some(&':') || self.p.get(i + 1) != Some(&']') {
            return Ok(None);
        }
        let name: String = self.p[start..i].iter().collect();
        let ascii = opts.classes == Classes::Ascii;
        let set = posix(&name, ascii).ok_or_else(|| syntax("invalid POSIX bracket type"))?;
        self.pos = i + 2;
        Ok(Some(if negated { ClassExpr::Not(Box::new(set)) } else { set }))
    }
}

enum ClassItem {
    Char(u32),
    Set(ClassExpr),
}

/// `\R`: `\r\n`, or one line-break character.
fn line_break() -> Node {
    let crlf = Node::Seq(vec![
        Node::Char { cp: 0x0D, fold: Fold::None, typed: true },
        Node::Char { cp: 0x0A, fold: Fold::None, typed: true },
    ]);
    let one = ClassExpr::ranges(&[(0x0A, 0x0D), (0x85, 0x85), (0x2028, 0x2029)]);
    Node::Atomic {
        body: Box::new(Node::Alt(vec![crlf, Node::Class { expr: Box::new(one), fold: Fold::None }])),
        end: 0,
    }
}

/// A POSIX bracket's members (behavior.md §3.2).
fn posix(name: &str, ascii: bool) -> Option<ClassExpr> {
    let r = |ranges: &[(u32, u32)]| ClassExpr::ranges(ranges);
    let prop = ClassExpr::Prop;
    let union = |items: Vec<ClassExpr>| ClassExpr::Union(items);
    Some(match (name, ascii) {
        ("alpha", false) => prop(Prop::Binary(Binary::Alphabetic)),
        ("alpha", true) => r(&[(0x41, 0x5A), (0x61, 0x7A)]),
        ("digit", false) => prop(Prop::Gc(gc::bit(gc::ND))),
        ("digit", true) => r(&[(0x30, 0x39)]),
        ("alnum", false) => union(vec![prop(Prop::Binary(Binary::Alphabetic)), prop(Prop::Gc(gc::bit(gc::ND)))]),
        ("alnum", true) => r(&[(0x30, 0x39), (0x41, 0x5A), (0x61, 0x7A)]),
        ("upper", false) => prop(Prop::Binary(Binary::Uppercase)),
        ("upper", true) => r(&[(0x41, 0x5A)]),
        ("lower", false) => prop(Prop::Binary(Binary::Lowercase)),
        ("lower", true) => r(&[(0x61, 0x7A)]),
        ("space", false) => prop(Prop::Binary(Binary::WhiteSpace)),
        ("space", true) => r(&[(0x09, 0x0D), (0x20, 0x20)]),
        ("blank", false) => union(vec![prop(Prop::Gc(gc::bit(gc::ZS))), ClassExpr::Char(0x09)]),
        ("blank", true) => r(&[(0x09, 0x09), (0x20, 0x20)]),
        ("punct", false) => union(vec![
            prop(Prop::Gc(gc::P)),
            r(&[(0x24, 0x24), (0x2B, 0x2B), (0x3C, 0x3E), (0x5E, 0x5E), (0x60, 0x60), (0x7C, 0x7C), (0x7E, 0x7E)]),
        ]),
        ("punct", true) => r(&[(0x21, 0x2F), (0x3A, 0x40), (0x5B, 0x60), (0x7B, 0x7E)]),
        ("word", false) => prop(Prop::UnicodeWord),
        ("word", true) => r(&[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)]),
        ("xdigit", _) => r(&[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)]),
        ("cntrl", false) => prop(Prop::Gc(gc::bit(gc::CC))),
        ("cntrl", true) => r(&[(0x00, 0x1F), (0x7F, 0x7F)]),
        ("graph", false) => prop(Prop::UnicodeGraph),
        ("graph", true) => r(&[(0x21, 0x7E)]),
        ("print", false) => union(vec![prop(Prop::UnicodeGraph), prop(Prop::Gc(gc::bit(gc::ZS)))]),
        ("print", true) => r(&[(0x20, 0x7E)]),
        ("ascii", _) => r(&[(0x00, 0x7F)]),
        _ => return None,
    })
}

/// A `\p{…}` name: case, spaces, underscores and hyphens ignored
/// (behavior.md §3.3).
fn property_by_name(name: &str) -> Option<ClassExpr> {
    let key: String = name.chars().filter(|c| !matches!(c, ' ' | '_' | '-')).map(|c| c.to_ascii_lowercase()).collect();
    if let Some(set) = posix(&key, false) {
        return Some(set);
    }
    let prop = |p: Prop| Some(ClassExpr::Prop(p));
    let gcs = |m: u32| prop(Prop::Gc(m));
    let one = |c: u8| gcs(gc::bit(c));
    match key.as_str() {
        "any" => return prop(Prop::All),
        "assigned" => return prop(Prop::Assigned),
        "alphabetic" => return prop(Prop::Binary(Binary::Alphabetic)),
        "whitespace" => return prop(Prop::Binary(Binary::WhiteSpace)),
        "uppercase" => return prop(Prop::Binary(Binary::Uppercase)),
        "lowercase" => return prop(Prop::Binary(Binary::Lowercase)),
        "hexdigit" => return prop(Prop::Binary(Binary::HexDigit)),
        "ideographic" => return prop(Prop::Binary(Binary::Ideographic)),
        "joincontrol" => return prop(Prop::Binary(Binary::JoinControl)),
        "letter" => return gcs(gc::L),
        "casedletter" => return gcs(gc::LC),
        "uppercaseletter" => return one(gc::LU),
        "lowercaseletter" => return one(gc::LL),
        "titlecaseletter" => return one(gc::LT),
        "modifierletter" => return one(gc::LM),
        "otherletter" => return one(gc::LO),
        "mark" | "combiningmark" => return gcs(gc::M),
        "nonspacingmark" => return one(gc::MN),
        "spacingmark" => return one(gc::MC),
        "enclosingmark" => return one(gc::ME),
        "number" => return gcs(gc::N),
        "decimalnumber" => return one(gc::ND),
        "letternumber" => return one(gc::NL),
        "othernumber" => return one(gc::NO),
        "punctuation" => return gcs(gc::P),
        "connectorpunctuation" => return one(gc::PC),
        "dashpunctuation" => return one(gc::PD),
        "openpunctuation" => return one(gc::PS),
        "closepunctuation" => return one(gc::PE),
        "initialpunctuation" => return one(gc::PI),
        "finalpunctuation" => return one(gc::PF),
        "otherpunctuation" => return one(gc::PO),
        "symbol" => return gcs(gc::S),
        "mathsymbol" => return one(gc::SM),
        "currencysymbol" => return one(gc::SC),
        "modifiersymbol" => return one(gc::SK),
        "othersymbol" => return one(gc::SO),
        "separator" => return gcs(gc::Z),
        "spaceseparator" => return one(gc::ZS),
        "lineseparator" => return one(gc::ZL),
        "paragraphseparator" => return one(gc::ZP),
        "other" => return gcs(gc::C),
        "control" => return one(gc::CC),
        "format" => return one(gc::CF),
        "privateuse" => return one(gc::CO),
        "surrogate" => return one(gc::CS),
        "unassigned" => return one(gc::CN),
        _ => {}
    }
    // a general category by its short name, in any case
    const SHORT: &[&str] = &[
        "L", "Lu", "Ll", "Lt", "Lm", "Lo", "M", "Mn", "Mc", "Me", "N", "Nd", "Nl", "No", "P", "Pc", "Pd", "Ps", "Pe", "Pi",
        "Pf", "Po", "S", "Sm", "Sc", "Sk", "So", "Z", "Zs", "Zl", "Zp", "C", "Cc", "Cf", "Cs", "Co", "Cn", "LC",
    ];
    if let Some(short) = SHORT.iter().find(|s| s.to_ascii_lowercase() == key) {
        return gc::by_name(short).map(|m| ClassExpr::Prop(Prop::Gc(m)));
    }
    // a script
    unicode::script_by_name(&key).map(ClassExpr::Prop)
}

/// A lookbehind's width bounds in UTF-16 units: each top-level
/// alternative of a fixed length in characters (behavior.md §6); none
/// when the body may not be a lookbehind's.
fn lookbehind_width(body: &Node) -> Option<(usize, usize)> {
    match body {
        Node::Alt(branches) => {
            let mut lo = usize::MAX;
            let mut hi = 0;
            for b in branches {
                let (_, l, h) = fixed_width(b)?;
                lo = lo.min(l);
                hi = hi.max(h);
            }
            Some((lo, hi))
        }
        other => fixed_width(other).map(|(_, l, h)| (l, h)),
    }
}

/// A node's length in characters, which must be fixed, and its bounds in
/// UTF-16 units.
fn fixed_width(node: &Node) -> Option<(usize, usize, usize)> {
    Some(match node {
        Node::Empty | Node::Assert(_) | Node::Look { .. } => (0, 0, 0),
        Node::Char { cp, .. } => {
            let w = if *cp > 0xFFFF { 2 } else { 1 };
            (1, w, w)
        }
        Node::Class { .. } | Node::Any { .. } => (1, 1, 2),
        Node::Seq(items) => {
            let mut w = (0, 0, 0);
            for item in items {
                let i = fixed_width(item)?;
                w = (w.0 + i.0, w.1 + i.1, w.2 + i.2);
            }
            w
        }
        Node::Alt(branches) => {
            let mut chars = None;
            let (mut lo, mut hi) = (usize::MAX, 0);
            for b in branches {
                let (c, l, h) = fixed_width(b)?;
                if chars.is_some_and(|x| x != c) {
                    return None;
                }
                chars = Some(c);
                lo = lo.min(l);
                hi = hi.max(h);
            }
            (chars.unwrap_or(0), if lo == usize::MAX { 0 } else { lo }, hi)
        }
        Node::Group { body, .. } | Node::Atomic { body, .. } => fixed_width(body)?,
        Node::Repeat { body, min, max, .. } => {
            if *max != Some(*min) {
                return None;
            }
            let (c, l, h) = fixed_width(body)?;
            let n = *min as usize;
            (c * n, l * n, h * n)
        }
        Node::BackRef { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(p: &str, t: &str) -> Option<Vec<Option<String>>> {
        let r = Regex::new(p).unwrap();
        r.search(t, None).unwrap().map(|s| s.iter().map(|g| g.map(|(a, b)| t[a..b].to_string())).collect())
    }

    fn named(p: &str, t: &str, name: &str) -> Option<String> {
        let r = Regex::new(p).unwrap();
        let s = r.search(t, None).unwrap()?;
        let (_, groups) = r.names().iter().find(|(n, _)| n == name)?;
        groups.iter().find_map(|&g| s[g].map(|(a, b)| t[a..b].to_string()))
    }

    fn err(p: &str) -> String {
        match Regex::new(p) {
            Err(e) if e.exception().is_some() => e.message().to_string(),
            other => panic!("{p}: {other:?}"),
        }
    }

    #[test]
    fn anchors_and_dot() {
        assert_eq!(named("(?<m>^b$)", "a\nb\nc", "m").as_deref(), Some("b"));
        assert_eq!(named("(?<m>c$)", "c\r\n", "m"), None);
        assert_eq!(named("(?<m>^$)", "", "m").as_deref(), Some(""));
        assert_eq!(named("(?<m>(?:^|x)$)", "a\n", "m"), None);
        assert_eq!(named("(?<m>\\n^)", "\n", "m"), None);
        assert_eq!(named("(?<m>b\\Z)", "b\n", "m").as_deref(), Some("b"));
        assert_eq!(named("(?<m>b\\Z)", "b\n\n", "m"), None);
        assert_eq!(named("(?<m>a.b)", "a\rb", "m").as_deref(), Some("a\rb"));
        assert_eq!(named("(?<m>a.b)", "a\nb", "m"), None);
        assert_eq!(named("(?m)(?<m>a.b)", "a\nb", "m").as_deref(), Some("a\nb"));
        assert_eq!(err("(?s)a"), "undefined group option");
    }

    #[test]
    fn classes() {
        assert_eq!(named("(?<m>\\w+)", "_aé", "m").as_deref(), Some("_a"));
        assert_eq!(named("(?<m>(?u)\\w+)", "éa", "m").as_deref(), Some("éa"));
        assert_eq!(named("(?<m>[[:alpha:]]+)", "aé٣", "m").as_deref(), Some("aé"));
        assert_eq!(named("(?<m>[[:punct:]]+)", "$+«", "m").as_deref(), Some("$+«"));
        assert_eq!(named("(?<m>\\h+)", "0aFgx", "m").as_deref(), Some("0aF"));
        assert_eq!(named("(?<m>\\b\\w+\\b)", "éa b", "m").as_deref(), Some("b"));
        assert_eq!(named("(?<m>[a-z&&[^c]]+)", "abcd", "m").as_deref(), Some("ab"));
        assert_eq!(named("(?<m>[a[bc]]+)", "abcd", "m").as_deref(), Some("abc"));
        assert_eq!(named("(?<m>[]a]+)", "]a", "m").as_deref(), Some("]a"));
        assert_eq!(named("(?<m>[&&a]+)", "a&", "m"), None);
        assert_eq!(named("(?<m>\\p{Greek}+)", "αβa", "m").as_deref(), Some("αβ"));
        assert_eq!(named("(?<m>\\pL)", "pL", "m").as_deref(), Some("pL"));
        assert_eq!(err("[[:foo:]]"), "invalid POSIX bracket type");
        assert_eq!(err("\\p{IsAlpha}"), "invalid character property name <IsAlpha>");
        assert_eq!(err("(?<m>\\p{L)"), "invalid character property name <L>");
        assert_eq!(err("(?<m>[])"), "empty char-class");
        assert_eq!(err("[a"), "premature end of char-class");
        assert_eq!(err("[z-a]"), "empty range in char class");
        assert_eq!(err("[a-\\d]"), "char-class value at end of range");
        assert_eq!(err("[\\w-z]"), "unmatched range specifier in char-class");
    }

    #[test]
    fn escapes_and_quantifiers() {
        assert_eq!(named("(?<m>\\x{263a}\\x41)", "☺A", "m").as_deref(), Some("☺A"));
        assert_eq!(named("(?<m>\\xZ)", "\0Z", "m").as_deref(), Some("\0Z"));
        assert_eq!(named("(?<m>\\u0042)", "u0042", "m").as_deref(), Some("u0042"));
        assert_eq!(named("(?<m>\\101\\0\\07)", "A\0\x07", "m").as_deref(), Some("A\0\x07"));
        assert_eq!(named("(?<m>\\0101)", "\x081", "m").as_deref(), Some("\x081"));
        assert_eq!(err("(?<m>\\400)"), "too big number");
        assert_eq!(err("(?<m>\\8)"), "numbered backref/call is not allowed. (use name)");
        assert_eq!(named("(?<m>a{,2})", "aaa", "m").as_deref(), Some("aa"));
        assert_eq!(named("(?<m>a{,})", "a{,}", "m").as_deref(), Some("a{,}"));
        assert_eq!(named("(?<m>a{1,2}+a)", "aaa", "m").as_deref(), Some("aaa"));
        assert_eq!(named("(?<m>a?+a)", "a", "m"), None);
        assert_eq!(named("(?<m>a{1,2}{2})", "aaaaa", "m").as_deref(), Some("aaaa"));
        assert_eq!(err("(?<m>*a)"), "target of repeat operator is not specified");
        assert_eq!(err("(?<m>{1})"), "target of repeat operator is not specified");
        assert_eq!(err("a{2,1}"), "upper is smaller than lower in repeat range");
        assert_eq!(err("a{100001}"), "too big number for repeat range");
        assert_eq!(err("a\\"), "end pattern at escape");
    }

    #[test]
    fn groups_and_names() {
        let r = Regex::new("%{WORD:v} %{INT:v}").unwrap();
        assert!(r.names().is_empty());
        let r = Regex::new("(?<b>x)(?<a>y)(?<b>z)").unwrap();
        assert_eq!(r.names(), &[("b".to_string(), vec![1, 3]), ("a".to_string(), vec![2])]);
        assert_eq!(named("(?<m>(?<x>a)(?<x>b)\\k<x>)", "aba", "m").as_deref(), Some("aba"));
        assert_eq!(named("(?<m>(?<x>a)(?<x>b)\\k<x>)", "abb", "m").as_deref(), Some("abb"));
        assert_eq!(spans("(a)\\1", "aa").map(|s| s[1].clone()), Some(Some("a".into())));
        assert_eq!(named("(?<m>(a)(b))", "ab", "m").as_deref(), Some("ab"));
        assert_eq!(Regex::new("(?<m>(a)(b))").unwrap().prog.groups, 1);
        assert_eq!(named("(?<m>(?<=ab|c)d)", "cd", "m").as_deref(), Some("d"));
        assert_eq!(named("(?<m>(?<=a{2})b)", "aab", "m").as_deref(), Some("b"));
        assert_eq!(err("(?<=a+)b"), "invalid pattern in look-behind");
        assert_eq!(err("(?<=a(?:b|cd))e"), "invalid pattern in look-behind");
        assert_eq!(named("(?<m>a(?i)b)", "aB", "m").as_deref(), Some("aB"));
        assert_eq!(named("(?<m>(?i:a)b)", "AB", "m"), None);
        assert_eq!(named("(?<m>(?x) a b # c\n)", "ab", "m").as_deref(), Some("ab"));
        assert_eq!(named("(?<m>(?i)k)", "\u{212a}", "m").as_deref(), Some("\u{212a}"));
        assert_eq!(err("(?<m>a"), "end pattern with unmatched parenthesis");
        assert_eq!(err("a)"), "unmatched close parenthesis");
        assert_eq!(err("(?"), "end pattern in group");
        assert_eq!(err("(?<>a)"), "group name is empty");
        assert_eq!(err("(?<1a>a)"), "invalid group name <1a>");
        assert_eq!(err("(?<m>a)\\k<z>"), "undefined name <z> reference");
        assert_eq!(err("(?<m>(a)\\1)"), "numbered backref/call is not allowed. (use name)");
        assert_eq!(err("(?<m>(a)(?(1)b|c))"), "numbered backref/call is not allowed. (use name)");
        assert!(matches!(Regex::new("(?~ab)"), Err(CompileError::Unsupported(_))));
        let r = Regex::new("(?<m-x>a)(?<m x>b)(?<m.x>c)").unwrap();
        assert_eq!(r.names().len(), 3);
    }

    #[test]
    fn spans_are_bytes() {
        let r = Regex::new("(?<a>é)(?<b>.)").unwrap();
        let s = r.search("aé😀x", None).unwrap().unwrap();
        assert_eq!(s[1], Some((1, 3)));
        assert_eq!(s[2], Some((3, 7)));
    }

    #[test]
    fn the_deadline_interrupts() {
        let r = Regex::new("(?<m>(?:a|a)*b)").unwrap();
        let text = "a".repeat(40);
        let past = Instant::now();
        assert_eq!(r.search(&text, Some(past)), Err(Interrupted));
    }
}
