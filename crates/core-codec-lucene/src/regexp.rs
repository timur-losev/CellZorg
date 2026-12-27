// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/util/automaton/RegExp.java
//   lucene/core/src/java/org/apache/lucene/search/RegexpQuery.java (toAutomaton)
//
// Lucene's regular expression syntax, parsed into the same expression tree
// (adjacent characters folded into strings, a negated class as any char
// intersected with the class's complement) and turned into the same
// automaton. Positions in the parse errors count UTF-16 units, as Java's
// String indexes do; the parser walks code points.
//
// Recursion is bounded: a pattern nesting groups, complements or
// repetitions deeper than MAX_DEPTH is refused (a JVM would run out of
// stack somewhere past that; with index.max_regex_length at its default of
// 1000 no pattern gets near it). Chains of concatenations and unions are
// flattened without recursion, as findLeaves collects them.

use crate::automaton::{self as ops, Automaton, AutomatonError, MAX_CODE_POINT, MIN_CODE_POINT};

// syntax flags (<= 0xff)
pub const INTERSECTION: i32 = 0x0001;
pub const EMPTY: i32 = 0x0004;
pub const ANYSTRING: i32 = 0x0008;
pub const AUTOMATON: i32 = 0x0010;
pub const INTERVAL: i32 = 0x0020;
pub const ALL: i32 = 0xff;
pub const NONE: i32 = 0x0000;
// matching flags (> 0xff, <= 0xffff)
pub const ASCII_CASE_INSENSITIVE: i32 = 0x0100;
pub const CASE_INSENSITIVE: i32 = 0x0200;
pub const CASE_INSENSITIVE_RANGE: i32 = 0x0400;
// deprecated flags (> 0xffff)
pub const DEPRECATED_COMPLEMENT: i32 = 0x10000;

/// The deepest nesting a pattern may have here.
const MAX_DEPTH: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Union,
    Concatenation,
    Intersection,
    Optional,
    Repeat,
    RepeatMin,
    RepeatMinMax,
    Complement,
    Char,
    CharRange,
    CharClass,
    AnyChar,
    Empty,
    String,
    AnyString,
    Automaton,
    Interval,
    DeprecatedComplement,
}

/// A parsed regular expression node.
#[derive(Clone, Debug)]
pub struct RegExp {
    kind: Kind,
    exp1: Option<Box<RegExp>>,
    exp2: Option<Box<RegExp>>,
    /// a string or an automaton's name, as code points
    s: Vec<i32>,
    c: i32,
    min: i32,
    max: i32,
    digits: i32,
    from: Vec<i32>,
    to: Vec<i32>,
    flags: i32,
}

fn iae(m: impl Into<String>) -> AutomatonError {
    AutomatonError::IllegalArgument(m.into())
}

fn too_deep() -> AutomatonError {
    AutomatonError::Unsupported(format!("a regular expression nested more than {MAX_DEPTH} levels deep is not supported"))
}

impl RegExp {
    fn node(flags: i32, kind: Kind) -> RegExp {
        RegExp { kind, exp1: None, exp2: None, s: Vec::new(), c: 0, min: 0, max: 0, digits: 0, from: Vec::new(), to: Vec::new(), flags }
    }

    fn container(flags: i32, kind: Kind, exp1: RegExp, exp2: Option<RegExp>) -> RegExp {
        RegExp { exp1: Some(Box::new(exp1)), exp2: exp2.map(Box::new), ..RegExp::node(flags, kind) }
    }

    fn make_string(flags: i32, s: Vec<i32>) -> RegExp {
        RegExp { s, ..RegExp::node(flags, Kind::String) }
    }

    fn make_char(flags: i32, c: i32) -> RegExp {
        RegExp { c, ..RegExp::node(flags, Kind::Char) }
    }

    fn make_char_range(flags: i32, from: i32, to: i32) -> Result<RegExp, AutomatonError> {
        if from > to {
            return Err(iae(format!("invalid range: from ({from}) cannot be > to ({to})")));
        }
        Ok(RegExp { from: vec![from], to: vec![to], ..RegExp::node(flags, Kind::CharRange) })
    }

    fn make_char_class(flags: i32, from: Vec<i32>, to: Vec<i32>) -> Result<RegExp, AutomatonError> {
        if let Some((f, t)) = from.iter().zip(&to).find(|(f, t)| f > t) {
            return Err(iae(format!("invalid range: from ({f}) cannot be > to ({t})")));
        }
        Ok(RegExp { from, to, ..RegExp::node(flags, Kind::CharClass) })
    }

    fn is_char_or_string(&self) -> bool {
        matches!(self.kind, Kind::Char | Kind::String)
    }

    /// The code points of a Char or String node.
    fn text(&self) -> Vec<i32> {
        if self.kind == Kind::String {
            self.s.clone()
        } else {
            vec![self.c]
        }
    }

    fn make_concatenation(flags: i32, exp1: RegExp, exp2: RegExp) -> RegExp {
        if exp1.is_char_or_string() && exp2.is_char_or_string() {
            let mut s = exp1.text();
            s.extend(exp2.text());
            return RegExp::make_string(flags, s);
        }
        let (rexp1, rexp2) = if exp1.kind == Kind::Concatenation
            && exp1.exp2.as_ref().is_some_and(|e| e.is_char_or_string())
            && exp2.is_char_or_string()
        {
            let RegExp { exp1: a, exp2: b, .. } = exp1;
            let mut s = b.expect("concatenation").text();
            s.extend(exp2.text());
            (*a.expect("concatenation"), RegExp::make_string(flags, s))
        } else if exp1.is_char_or_string()
            && exp2.kind == Kind::Concatenation
            && exp2.exp1.as_ref().is_some_and(|e| e.is_char_or_string())
        {
            let RegExp { exp1: a, exp2: b, .. } = exp2;
            let mut s = exp1.text();
            s.extend(a.expect("concatenation").text());
            (RegExp::make_string(flags, s), *b.expect("concatenation"))
        } else {
            (exp1, exp2)
        };
        RegExp::container(flags, Kind::Concatenation, rexp1, Some(rexp2))
    }

    /// RegExp(s, syntax_flags, match_flags): the parsed expression.
    pub fn parse(s: &str, syntax_flags: i32, match_flags: i32) -> Result<RegExp, AutomatonError> {
        if (syntax_flags & !DEPRECATED_COMPLEMENT) > ALL {
            return Err(iae("Illegal syntax flag"));
        }
        if match_flags > 0 && match_flags <= ALL {
            return Err(iae("Illegal match flag"));
        }
        let flags = syntax_flags | match_flags;
        let cps: Vec<i32> = s.chars().map(|c| c as i32).collect();
        if cps.is_empty() {
            return Ok(RegExp::make_string(flags, Vec::new()));
        }
        let mut utf16 = Vec::with_capacity(cps.len() + 1);
        let mut at = 0;
        for c in s.chars() {
            utf16.push(at);
            at += c.len_utf16();
        }
        utf16.push(at);
        let mut p = Parser { cps, utf16, pos: 0, flags, depth: 0 };
        let e = p.parse_union_exp()?;
        if p.more() {
            return Err(iae(format!("end-of-string expected at position {}", p.position())));
        }
        Ok(e)
    }

    /// RegExp.toAutomaton(): the expression's automaton (no named automata:
    /// a `<name>` is not found).
    pub fn to_automaton(&self) -> Result<Automaton, AutomatonError> {
        self.to_automaton_at(0)
    }

    fn to_automaton_at(&self, depth: usize) -> Result<Automaton, AutomatonError> {
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
        let child = |e: &Option<Box<RegExp>>| e.as_ref().expect("a child").to_automaton_at(depth + 1);
        let ci = self.flags & (ASCII_CASE_INSENSITIVE | CASE_INSENSITIVE) != 0;
        Ok(match self.kind {
            Kind::Union | Kind::Concatenation => {
                let leaves = self.find_leaves(depth)?;
                let refs: Vec<&Automaton> = leaves.iter().collect();
                if self.kind == Kind::Union {
                    ops::union(&refs)?
                } else {
                    ops::concatenate(&refs)?
                }
            }
            Kind::Intersection => ops::intersection(&child(&self.exp1)?, &child(&self.exp2)?)?,
            Kind::Optional => ops::optional(child(&self.exp1)?),
            Kind::Repeat => ops::repeat(child(&self.exp1)?),
            Kind::RepeatMin => ops::repeat_min(&child(&self.exp1)?, self.min)?,
            Kind::RepeatMinMax => ops::repeat_min_max(&child(&self.exp1)?, self.min, self.max)?,
            // a negated character class: the complement, without a limit
            Kind::Complement => ops::complement(child(&self.exp1)?, i32::MAX)?,
            Kind::DeprecatedComplement => {
                ops::complement(child(&self.exp1)?, ops::DEFAULT_DETERMINIZE_WORK_LIMIT)?
            }
            Kind::Char if ci => ops::make_case_insensitive_char(self.c),
            Kind::Char => ops::make_char(self.c),
            Kind::CharRange => ops::make_char_range(self.from[0], self.to[0]),
            Kind::CharClass => ops::make_char_class(&self.from, &self.to),
            Kind::AnyChar => ops::make_any_char(),
            Kind::Empty => ops::make_empty(),
            Kind::String if ci => ops::make_case_insensitive_string(&self.s),
            Kind::String => ops::make_string(&self.s),
            Kind::AnyString => ops::make_any_string(),
            Kind::Automaton => {
                let name: String = self.s.iter().filter_map(|c| char::from_u32(*c as u32)).collect();
                return Err(iae(format!("'{name}' not found")));
            }
            Kind::Interval => ops::make_decimal_interval(self.min, self.max, self.digits)?,
        })
    }

    /// findLeaves: the automata of the maximal subtree of nodes of this
    /// node's kind, left to right.
    fn find_leaves(&self, depth: usize) -> Result<Vec<Automaton>, AutomatonError> {
        let mut out = Vec::new();
        let mut stack: Vec<&RegExp> = vec![self.exp2.as_deref().expect("binary"), self.exp1.as_deref().expect("binary")];
        while let Some(e) = stack.pop() {
            if e.kind == self.kind {
                stack.push(e.exp2.as_deref().expect("binary"));
                stack.push(e.exp1.as_deref().expect("binary"));
            } else {
                out.push(e.to_automaton_at(depth + 1)?);
            }
        }
        Ok(out)
    }
}

/// RegexpQuery.toAutomaton: the expression's automaton, determinized.
pub fn regexp_automaton(
    pattern: &str,
    syntax_flags: i32,
    match_flags: i32,
    determinize_work_limit: i32,
) -> Result<Automaton, AutomatonError> {
    let re = RegExp::parse(pattern, syntax_flags, match_flags)?;
    ops::determinize(re.to_automaton()?, determinize_work_limit)
}

struct Parser {
    cps: Vec<i32>,
    /// the UTF-16 index of each code point (and of the end)
    utf16: Vec<usize>,
    pos: usize,
    flags: i32,
    depth: usize,
}

const ESCAPABLE_CLASSES: &str = "\\ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

impl Parser {
    /// `pos` as Java's String index.
    fn position(&self) -> usize {
        self.utf16[self.pos]
    }

    fn more(&self) -> bool {
        self.pos < self.cps.len()
    }

    fn peek(&self, s: &str) -> bool {
        self.more() && s.chars().any(|c| c as i32 == self.cps[self.pos])
    }

    fn match_char(&mut self, c: char) -> bool {
        if self.more() && self.cps[self.pos] == c as i32 {
            self.pos += 1;
            return true;
        }
        false
    }

    fn next(&mut self) -> Result<i32, AutomatonError> {
        if !self.more() {
            return Err(iae("unexpected end-of-string"));
        }
        self.pos += 1;
        Ok(self.cps[self.pos - 1])
    }

    fn check(&self, flag: i32) -> bool {
        self.flags & flag != 0
    }

    fn enter(&mut self) -> Result<(), AutomatonError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(too_deep());
        }
        Ok(())
    }

    fn parse_union_exp(&mut self) -> Result<RegExp, AutomatonError> {
        let mut e = self.parse_inter_exp()?;
        while self.match_char('|') {
            let e2 = self.parse_inter_exp()?;
            e = RegExp::container(self.flags, Kind::Union, e, Some(e2));
        }
        Ok(e)
    }

    fn parse_inter_exp(&mut self) -> Result<RegExp, AutomatonError> {
        let mut e = self.parse_concat_exp()?;
        while self.check(INTERSECTION) && self.match_char('&') {
            let e2 = self.parse_concat_exp()?;
            e = RegExp::container(self.flags, Kind::Intersection, e, Some(e2));
        }
        Ok(e)
    }

    fn parse_concat_exp(&mut self) -> Result<RegExp, AutomatonError> {
        let mut e = self.parse_repeat_exp()?;
        while self.more() && !self.peek(")|") && (!self.check(INTERSECTION) || !self.peek("&")) {
            let e2 = self.parse_repeat_exp()?;
            e = RegExp::make_concatenation(self.flags, e, e2);
        }
        Ok(e)
    }

    /// Integer.parseInt of the ASCII digits at start..pos.
    fn parse_int(&self, start: usize) -> Result<i32, AutomatonError> {
        let digits: String = self.cps[start..self.pos].iter().map(|c| *c as u8 as char).collect();
        digits.parse::<i32>().map_err(|_| AutomatonError::NumberFormat(format!("For input string: \"{digits}\"")))
    }

    fn parse_repeat_exp(&mut self) -> Result<RegExp, AutomatonError> {
        let mut e = self.parse_compl_exp()?;
        let flags = self.flags;
        let mut nested = 0;
        while self.peek("?*+{") {
            nested += 1;
            if nested > MAX_DEPTH {
                return Err(too_deep());
            }
            if self.match_char('?') {
                e = RegExp::container(flags, Kind::Optional, e, None);
            } else if self.match_char('*') {
                e = RegExp::container(flags, Kind::Repeat, e, None);
            } else if self.match_char('+') {
                e = RegExp { min: 1, ..RegExp::container(flags, Kind::RepeatMin, e, None) };
            } else if self.match_char('{') {
                let mut start = self.pos;
                while self.peek("0123456789") {
                    self.next()?;
                }
                if start == self.pos {
                    return Err(iae(format!("integer expected at position {}", self.position())));
                }
                let n = self.parse_int(start)?;
                let mut m = -1;
                if self.match_char(',') {
                    start = self.pos;
                    while self.peek("0123456789") {
                        self.next()?;
                    }
                    if start != self.pos {
                        m = self.parse_int(start)?;
                    }
                } else {
                    m = n;
                }
                if !self.match_char('}') {
                    return Err(iae(format!("expected '}}' at position {}", self.position())));
                }
                if m != -1 && n > m {
                    return Err(iae(format!("invalid repetition range(out of order): {n}..{m}")));
                }
                e = if m == -1 {
                    RegExp { min: n, ..RegExp::container(flags, Kind::RepeatMin, e, None) }
                } else {
                    RegExp { min: n, max: m, ..RegExp::container(flags, Kind::RepeatMinMax, e, None) }
                };
            }
        }
        Ok(e)
    }

    fn parse_compl_exp(&mut self) -> Result<RegExp, AutomatonError> {
        if self.check(DEPRECATED_COMPLEMENT) && self.match_char('~') {
            self.enter()?;
            let inner = self.parse_compl_exp()?;
            self.depth -= 1;
            return Ok(RegExp::container(self.flags, Kind::DeprecatedComplement, inner, None));
        }
        self.parse_char_class_exp()
    }

    fn parse_char_class_exp(&mut self) -> Result<RegExp, AutomatonError> {
        if !self.match_char('[') {
            return self.parse_simple_exp();
        }
        let negate = self.match_char('^');
        let mut e = self.parse_char_classes()?;
        if negate {
            let complement = RegExp::container(self.flags, Kind::Complement, e, None);
            e = RegExp::container(self.flags, Kind::Intersection, RegExp::node(self.flags, Kind::AnyChar), Some(complement));
        }
        if !self.match_char(']') {
            return Err(iae(format!("expected ']' at position {}", self.position())));
        }
        Ok(e)
    }

    fn parse_char_classes(&mut self) -> Result<RegExp, AutomatonError> {
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        loop {
            if self.match_char('\\') {
                if self.peek(ESCAPABLE_CLASSES) {
                    // a predefined class, or an invalid escape
                    self.expand_pre_defined(&mut starts, &mut ends)?;
                } else {
                    // an escaped character, taken as it is
                    let c = self.next()?;
                    starts.push(c);
                    ends.push(c);
                }
            } else {
                let c = self.parse_char_exp()?;
                if self.match_char('-') {
                    let to = self.parse_char_exp()?;
                    if self.check(CASE_INSENSITIVE_RANGE) {
                        expand_case_insensitive_range(c, to, &mut starts, &mut ends)?;
                    } else {
                        starts.push(c);
                        ends.push(to);
                    }
                } else if self.check(ASCII_CASE_INSENSITIVE | CASE_INSENSITIVE) {
                    for form in ops::to_case_insensitive_char(c) {
                        starts.push(form);
                        ends.push(form);
                    }
                } else {
                    starts.push(c);
                    ends.push(c);
                }
            }
            if !(self.more() && !self.peek("]")) {
                break;
            }
        }
        if starts.len() == 1 {
            if starts[0] == ends[0] {
                Ok(RegExp::make_char(self.flags, starts[0]))
            } else {
                RegExp::make_char_range(self.flags, starts[0], ends[0])
            }
        } else {
            RegExp::make_char_class(self.flags, starts, ends)
        }
    }

    fn expand_pre_defined(&mut self, starts: &mut Vec<i32>, ends: &mut Vec<i32>) -> Result<(), AutomatonError> {
        let mut add = |s: i32, e: i32| {
            starts.push(s);
            ends.push(e);
        };
        if self.peek("\\") {
            add('\\' as i32, '\\' as i32);
        } else if self.peek("d") {
            add('0' as i32, '9' as i32);
        } else if self.peek("D") {
            add(MIN_CODE_POINT, '0' as i32 - 1);
            add('9' as i32 + 1, MAX_CODE_POINT);
        } else if self.peek("s") {
            add('\t' as i32, '\n' as i32);
            add('\r' as i32, '\r' as i32);
            add(' ' as i32, ' ' as i32);
        } else if self.peek("S") {
            add(MIN_CODE_POINT, '\t' as i32 - 1);
            add('\n' as i32 + 1, '\r' as i32 - 1);
            add('\r' as i32 + 1, ' ' as i32 - 1);
            add(' ' as i32 + 1, MAX_CODE_POINT);
        } else if self.peek("w") {
            add('0' as i32, '9' as i32);
            add('A' as i32, 'Z' as i32);
            add('_' as i32, '_' as i32);
            add('a' as i32, 'z' as i32);
        } else if self.peek("W") {
            add(MIN_CODE_POINT, '0' as i32 - 1);
            add('9' as i32 + 1, 'A' as i32 - 1);
            add('Z' as i32 + 1, '_' as i32 - 1);
            add('_' as i32 + 1, 'a' as i32 - 1);
            add('z' as i32 + 1, MAX_CODE_POINT);
        } else if self.peek("abcefghijklmnopqrtuvxyz") || self.peek("ABCEFGHIJKLMNOPQRTUVXYZ") {
            // a backslash before a letter that names no class: the message
            // prints the letter's code point as a number
            let c = self.next()?;
            return Err(iae(format!("invalid character class \\{c}")));
        } else {
            return Ok(());
        }
        self.next()?;
        Ok(())
    }

    fn match_predefined_character_class(&mut self) -> Result<Option<RegExp>, AutomatonError> {
        if self.match_char('\\') && self.peek(ESCAPABLE_CLASSES) {
            let (mut starts, mut ends) = (Vec::new(), Vec::new());
            self.expand_pre_defined(&mut starts, &mut ends)?;
            return RegExp::make_char_class(self.flags, starts, ends).map(Some);
        }
        Ok(None)
    }

    fn parse_simple_exp(&mut self) -> Result<RegExp, AutomatonError> {
        let flags = self.flags;
        if self.match_char('.') {
            return Ok(RegExp::node(flags, Kind::AnyChar));
        }
        if self.check(EMPTY) && self.match_char('#') {
            return Ok(RegExp::node(flags, Kind::Empty));
        }
        if self.check(ANYSTRING) && self.match_char('@') {
            return Ok(RegExp::node(flags, Kind::AnyString));
        }
        if self.match_char('"') {
            let start = self.pos;
            while self.more() && !self.peek("\"") {
                self.next()?;
            }
            if !self.match_char('"') {
                return Err(iae(format!("expected '\"' at position {}", self.position())));
            }
            return Ok(RegExp::make_string(flags, self.cps[start..self.pos - 1].to_vec()));
        }
        if self.match_char('(') {
            if self.match_char(')') {
                return Ok(RegExp::make_string(flags, Vec::new()));
            }
            self.enter()?;
            let e = self.parse_union_exp()?;
            self.depth -= 1;
            if !self.match_char(')') {
                return Err(iae(format!("expected ')' at position {}", self.position())));
            }
            return Ok(e);
        }
        if (self.check(AUTOMATON) || self.check(INTERVAL)) && self.match_char('<') {
            let start = self.pos;
            while self.more() && !self.peek(">") {
                self.next()?;
            }
            if !self.match_char('>') {
                return Err(iae(format!("expected '>' at position {}", self.position())));
            }
            let at = self.position() - 1;
            let s = self.cps[start..self.pos - 1].to_vec();
            let dash = '-' as i32;
            let Some(i) = s.iter().position(|c| *c == dash) else {
                if !self.check(AUTOMATON) {
                    return Err(iae(format!("interval syntax error at position {at}")));
                }
                return Ok(RegExp { s, ..RegExp::node(flags, Kind::Automaton) });
            };
            if !self.check(INTERVAL) {
                return Err(iae(format!("illegal identifier at position {at}")));
            }
            // the NumberFormatException the interval's parse throws, as the
            // cause
            let syntax_error = |number_format: Option<String>| AutomatonError::IllegalArgumentNumberFormat {
                message: format!("interval syntax error at position {at}"),
                number_format,
            };
            if i == 0 || i == s.len() - 1 || s.iter().rposition(|c| *c == dash) != Some(i) {
                return Err(syntax_error(None));
            }
            let smin = &s[..i];
            let smax = &s[i + 1..];
            // Integer.parseInt reads any Unicode decimal digit; this port
            // reads ASCII ones only, and refuses the others
            let non_ascii_digit = |c: &i32| char::from_u32(*c as u32).is_some_and(|c| c.is_numeric() && !c.is_ascii());
            if s.iter().any(non_ascii_digit) {
                return Err(AutomatonError::Unsupported(
                    "a numerical interval written with non-ASCII digits is not supported".into(),
                ));
            }
            let parse = |digits: &[i32]| {
                java_parse_int(digits).ok_or_else(|| {
                    let text: String = digits.iter().map(|c| char::from_u32(*c as u32).unwrap_or('\u{FFFD}')).collect();
                    syntax_error(Some(format!("For input string: \"{text}\"")))
                })
            };
            let mut imin = parse(smin)?;
            let mut imax = parse(smax)?;
            let digits = if smin.len() == smax.len() { smin.len() as i32 } else { 0 };
            if imin > imax {
                std::mem::swap(&mut imin, &mut imax);
            }
            return Ok(RegExp { min: imin, max: imax, digits, ..RegExp::node(flags, Kind::Interval) });
        }
        if let Some(predefined) = self.match_predefined_character_class()? {
            return Ok(predefined);
        }
        let c = self.parse_char_exp()?;
        Ok(RegExp::make_char(flags, c))
    }

    fn parse_char_exp(&mut self) -> Result<i32, AutomatonError> {
        self.match_char('\\');
        self.next()
    }
}

/// Integer.parseInt over code points (an optional sign, then decimal
/// digits; only ASCII digits are read here); None where it throws.
fn java_parse_int(s: &[i32]) -> Option<i32> {
    let text: String = s.iter().map(|c| char::from_u32(*c as u32)).collect::<Option<String>>()?;
    let digits = text.strip_prefix(['+', '-']).unwrap_or(&text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()
}

/// expandCaseInsensitiveRange: the range and the case-folding alternatives
/// of every code point in it, compressed into ranges.
fn expand_case_insensitive_range(start: i32, end: i32, starts: &mut Vec<i32>, ends: &mut Vec<i32>) -> Result<(), AutomatonError> {
    if start > end {
        return Err(iae(format!("invalid range: from ({start}) cannot be > to ({end})")));
    }
    let mut scratch = Automaton::new();
    let state = scratch.create_state();
    for i in start..=end {
        for ch in ops::case_folding_expand(i) {
            scratch.add_transition(state, state, ch, ch);
        }
    }
    scratch.finish_state();
    for t in scratch.transitions(state) {
        starts.push(t.min);
        ends.push(t.max);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, flags: i32, s: &str) -> bool {
        regexp_automaton(pattern, flags, 0, 10_000).unwrap().accepts_term(s.as_bytes(), false)
    }

    fn error(pattern: &str, flags: i32) -> String {
        match RegExp::parse(pattern, flags, 0).and_then(|r| r.to_automaton()) {
            Err(e) => e.message(),
            Ok(_) => panic!("{pattern} parsed"),
        }
    }

    #[test]
    fn languages() {
        assert!(matches("k.*1", ALL, "key1") && !matches("k.*1", ALL, "key2"));
        assert!(matches("b.+r", ALL, "bar") && !matches("b.+r", ALL, "br"));
        assert!(matches("[a-c]{2,3}", ALL, "abc") && !matches("[a-c]{2,3}", ALL, "a"));
        assert!(matches("[^a]", ALL, "b") && !matches("[^a]", ALL, "a"));
        assert!(matches("@&~(ab)", ALL | DEPRECATED_COMPLEMENT, "ac") && !matches("@&~(ab)", ALL | DEPRECATED_COMPLEMENT, "ab"));
        assert!(matches("<1-12>", ALL, "07") && !matches("<1-12>", ALL, "13"));
        assert!(matches("\\d+\\s\\w", ALL, "12 x") && !matches("\\d", ALL, "x"));
        assert!(matches("\"a.b\"", ALL, "a.b") && !matches("\"a.b\"", ALL, "axb"));
        assert!(matches("a@", NONE, "a@") && !matches("a@", NONE, "ab"));
        let ci = regexp_automaton("lon.*", ALL, CASE_INSENSITIVE, 10_000).unwrap();
        assert!(ci.accepts_term(b"London", false));
    }

    #[test]
    fn parse_errors() {
        assert_eq!(error("a{", ALL), "integer expected at position 2");
        assert_eq!(error("a{2", ALL), "expected '}' at position 3");
        assert_eq!(error("a{3,2}", ALL), "invalid repetition range(out of order): 3..2");
        assert_eq!(error("[a", ALL), "expected ']' at position 2");
        assert_eq!(error("(a", ALL), "expected ')' at position 2");
        assert_eq!(error("a)", ALL), "end-of-string expected at position 1");
        assert_eq!(error("\"ab", ALL), "expected '\"' at position 3");
        assert_eq!(error("[z-a]", ALL), "invalid range: from (122) cannot be > to (97)");
        assert_eq!(error("\\a", ALL), "invalid character class \\97");
        assert_eq!(error("<foo>", ALL), "'foo' not found");
        assert_eq!(error("<1-2-3>", ALL), "interval syntax error at position 6");
        assert_eq!(error("é)", ALL), "end-of-string expected at position 1");
        assert_eq!(error("\u{1F600})", ALL), "end-of-string expected at position 2");
        assert_eq!(error("a\\", ALL), "unexpected end-of-string");
        assert_eq!(error("a{99999999999}", ALL), "For input string: \"99999999999\"");
    }
}
