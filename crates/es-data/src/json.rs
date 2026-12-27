// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (a JSON reader written for this project; the behaviours it
// reproduces — raw number text, duplicate-key rejection, depth and number
// length limits, comments — are those of the Jackson configuration ES 9.6.0
// parses documents with, observed through the public API)
//
// Reads a JSON document into an order-preserving tree. Unlike serde_json it
// keeps the exact text of every number (ES indexes `1.50` into a keyword as
// "1.50", and a date given as an integer that fits an int goes through the
// text parser while a larger one is taken as epoch millis directly) and it
// rejects duplicate keys instead of keeping the last one.

use std::collections::HashSet;

/// Jackson StreamReadConstraints defaults.
pub const MAX_DEPTH: usize = 1000;
pub const MAX_NUMBER_LENGTH: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub enum JVal {
    Null,
    Bool(bool),
    /// a number with its exact source text; `is_int` = no fraction, no exponent
    Num { raw: String, is_int: bool },
    Str(String),
    Arr(Vec<Node>),
    Obj(Vec<(String, Node)>),
}

/// A value with the location of its first token (1-based line and byte
/// column, as Jackson reports token locations for byte input), of its last
/// token (the closing bracket of an object or array, else the first), and
/// of the field name that introduced it, if any; `expanded` marks an
/// object made up for a dotted key's remaining parts (its tokens come from
/// DotExpandingXContentParser, not from the JSON parser).
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub val: JVal,
    pub line: usize,
    pub column: usize,
    pub end: (usize, usize),
    pub key: Option<(usize, usize)>,
    pub expanded: bool,
}

impl Node {
    /// A value made here rather than read (an index-time script's), at
    /// no location
    pub fn synthetic(val: JVal) -> Node {
        Node { val, line: 0, column: 0, end: (0, 0), key: None, expanded: false }
    }

    /// "line:column" as XContentLocation prints it
    pub fn location(&self) -> String {
        format!("{}:{}", self.line, self.column)
    }

    /// The location of the value's last token: where a parser stands once
    /// it has read the whole value.
    pub fn end_location(&self) -> String {
        format!("{}:{}", self.end.0, self.end.1)
    }

    /// The location of the field name the value belongs to (the value's
    /// own location for the root and array elements).
    pub fn key_location(&self) -> String {
        match self.key {
            Some((line, column)) => format!("{line}:{column}"),
            None => self.location(),
        }
    }
}

impl JVal {
    /// XContentParser.text() for value tokens (numbers keep their source text).
    pub fn text(&self) -> Option<String> {
        match self {
            JVal::Str(s) => Some(s.clone()),
            JVal::Num { raw, .. } => Some(raw.clone()),
            JVal::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }

    /// Token name as XContentParser reports it.
    pub fn token_name(&self) -> &'static str {
        match self {
            JVal::Null => "VALUE_NULL",
            JVal::Bool(_) => "VALUE_BOOLEAN",
            JVal::Num { .. } => "VALUE_NUMBER",
            JVal::Str(_) => "VALUE_STRING",
            JVal::Arr(_) => "START_ARRAY",
            JVal::Obj(_) => "START_OBJECT",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct JsonError {
    pub message: String,
    /// 1-based line and column of the offending byte
    pub line: usize,
    pub column: usize,
    /// the input ended where more was expected (Jackson's JsonEOFException)
    pub at_end: bool,
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
    /// line_col's last answer: (offset, line, offset of that line's start)
    last: std::cell::Cell<(usize, usize, usize)>,
    /// a repeated key replaces the value it had (a parser whose duplicate
    /// detection is off, read into a map) instead of failing
    allow_duplicates: bool,
    /// a syntax error inside a container closes it where it stopped
    /// (parse_recovering), the first error kept
    recover: bool,
    failure: Option<JsonError>,
    /// the locations of the containers closed short
    cut: Vec<(usize, usize)>,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader {
            b,
            i: 0,
            depth: 0,
            last: std::cell::Cell::new((0, 1, 0)),
            allow_duplicates: false,
            recover: false,
            failure: None,
            cut: Vec::new(),
        }
    }
}

/// What the input holds before a syntax error, as a streaming parser
/// meets it: the root value with each container the error cut short
/// closed where it stopped (a member or item that did not complete left
/// out), the locations of those containers, and the error. None when the
/// input's first value has no syntax error, or is a scalar that has one.
pub fn parse_recovering(bytes: &[u8]) -> Option<(Node, Vec<(usize, usize)>, JsonError)> {
    let mut r = Reader::new(bytes);
    r.recover = true;
    r.skip_bom();
    r.ws().ok()?;
    let v = r.node().ok()?;
    let failure = r.failure.take()?;
    Some((v, r.cut, failure))
}

/// Parse one JSON value that must be the whole input (whitespace around it
/// is allowed).
pub fn parse(bytes: &[u8]) -> Result<Node, JsonError> {
    let mut r = Reader::new(bytes);
    r.skip_bom();
    r.ws()?;
    let v = r.node()?;
    r.ws()?;
    if r.i != r.b.len() {
        return Err(r.err("found extra data after the root value"));
    }
    Ok(v)
}

/// Parse the first JSON value of the input (after leading whitespace) and
/// return it with the offset just past it; whatever follows is left to the
/// caller (a streaming parser stops at the end of the root value).
pub fn parse_prefix(bytes: &[u8]) -> Result<(Node, usize), JsonError> {
    let mut r = Reader::new(bytes);
    r.skip_bom();
    r.ws()?;
    let v = r.node()?;
    Ok((v, r.i))
}

/// parse_prefix from the offset `from`, a repeated key either failing
/// (Jackson's duplicate detection) or, allowed, replacing the earlier
/// value in place (as a HashMap put keeps the key where it is).
pub fn parse_prefix_with(bytes: &[u8], from: usize, allow_duplicate_keys: bool) -> Result<(Node, usize), JsonError> {
    let mut r = Reader::new(bytes);
    r.allow_duplicates = allow_duplicate_keys;
    if from == 0 {
        r.skip_bom();
    }
    r.i = r.i.max(from);
    r.ws()?;
    let v = r.node()?;
    Ok((v, r.i))
}

/// The offset of the first byte at or after `from` that is neither
/// whitespace nor inside a comment (the length when none is left): where a
/// streaming parser would read its next token. A malformed or unterminated
/// comment is an error.
pub fn skip_insignificant(bytes: &[u8], from: usize) -> Result<usize, JsonError> {
    let mut r = Reader::new(bytes);
    if from == 0 {
        r.skip_bom();
    }
    r.i = r.i.max(from);
    r.ws()?;
    Ok(r.i)
}

/// JSON string literal with Jackson-style escaping.
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// XContentBuilder.copyCurrentStructure into a JSON builder: the value
/// written compactly, each scalar as `copy_scalar` copies it, object keys
/// in their order (a repeated key repeated).
pub fn copy_structure(n: &Node, out: &mut String) {
    match &n.val {
        JVal::Obj(fields) => {
            out.push('{');
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(k));
                out.push(':');
                copy_structure(v, out);
            }
            out.push('}');
        }
        JVal::Arr(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                copy_structure(v, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&copy_scalar(scalar)),
    }
}

/// A scalar as Jackson's generator copies a parser's token: an integer
/// token is written as the int, long or BigInteger it holds (so `-0` is
/// `0`), another number as the double it holds (Double.toString;
/// non-finite values as quoted strings, Jackson's default for them).
pub fn copy_scalar(v: &JVal) -> String {
    match v {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => string(s),
        JVal::Num { raw, is_int: true } => {
            let digits = raw.strip_prefix('-').unwrap_or(raw);
            if digits.bytes().all(|b| b == b'0') {
                "0".into()
            } else {
                raw.clone()
            }
        }
        JVal::Num { raw, is_int: false } => {
            let d: f64 = raw.parse().unwrap_or(0.0);
            if d.is_nan() {
                "\"NaN\"".into()
            } else if d.is_infinite() {
                if d > 0.0 { "\"Infinity\"".into() } else { "\"-Infinity\"".into() }
            } else {
                crate::java_fmt::java_double(d)
            }
        }
        JVal::Obj(_) | JVal::Arr(_) => unreachable!("not a scalar"),
    }
}

impl<'a> Reader<'a> {
    /// A UTF-8 byte order mark before the first token, which Jackson's
    /// byte-source bootstrapping skips.
    fn skip_bom(&mut self) {
        if self.b.starts_with(&[0xEF, 0xBB, 0xBF]) {
            self.i = 3;
        }
    }

    /// The 1-based line and column of offset `i`, counted on from the last
    /// offset asked for (offsets mostly only grow).
    fn line_col_at(&self, i: usize) -> (usize, usize) {
        let i = i.min(self.b.len());
        let (mut from, mut line, mut line_start) = self.last.get();
        if i < from {
            (from, line, line_start) = (0, 1, 0);
        }
        for (k, c) in self.b[from..i].iter().enumerate() {
            if *c == b'\n' {
                line += 1;
                line_start = from + k + 1;
            }
        }
        self.last.set((i, line, line_start));
        (line, i - line_start + 1)
    }

    fn line_col(&self) -> (usize, usize) {
        self.line_col_at(self.i)
    }

    fn err(&self, msg: &str) -> JsonError {
        let (line, column) = self.line_col();
        JsonError { message: msg.to_string(), line, column, at_end: self.i >= self.b.len() }
    }

    fn node(&mut self) -> Result<Node, JsonError> {
        let start = self.i;
        let (line, column) = self.line_col();
        let val = self.value()?;
        // a container ends at its closing bracket, a scalar is one token
        let end = match val {
            JVal::Arr(_) | JVal::Obj(_) => self.line_col_at(self.i - 1),
            _ => self.line_col_at(start),
        };
        Ok(Node { val, line, column, end, key: None, expanded: false })
    }

    /// Whitespace and, as ES's JSON factory allows them, `/* ... */` and
    /// `// ...` comments (a line comment ends at a CR or LF); `#` is no
    /// comment.
    fn ws(&mut self) -> Result<(), JsonError> {
        const EOF_IN_COMMENT: &str = "Unexpected end-of-input in a comment";
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.i += 1,
                Some(b'/') => {
                    self.i += 1;
                    match self.peek() {
                        None => return Err(self.err(EOF_IN_COMMENT)),
                        Some(b'*') => {
                            self.i += 1;
                            loop {
                                match self.peek() {
                                    None => return Err(self.err(EOF_IN_COMMENT)),
                                    Some(b'*') if self.b.get(self.i + 1) == Some(&b'/') => {
                                        self.i += 2;
                                        break;
                                    }
                                    Some(_) => self.i += 1,
                                }
                            }
                        }
                        Some(b'/') => {
                            while self.peek().is_some_and(|c| c != b'\n' && c != b'\r') {
                                self.i += 1;
                            }
                        }
                        Some(c) => {
                            return Err(self.err(&format!(
                                "Unexpected character ('{}' (code {c})): was expecting either '*' or '/' for a comment",
                                c as char
                            )))
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn value(&mut self) -> Result<JVal, JsonError> {
        match self.peek() {
            None => Err(self.err("unexpected end of input")),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(JVal::Str(self.string()?)),
            Some(b't') => self.literal(b"true", JVal::Bool(true)),
            Some(b'f') => self.literal(b"false", JVal::Bool(false)),
            Some(b'n') => self.literal(b"null", JVal::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            Some(_) => Err(self.err("unexpected character")),
        }
    }

    fn literal(&mut self, word: &[u8], v: JVal) -> Result<JVal, JsonError> {
        if self.b[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.err("unrecognized token"))
        }
    }

    fn enter(&mut self) -> Result<(), JsonError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err(&format!("document nesting depth exceeds the maximum allowed ({MAX_DEPTH})")));
        }
        Ok(())
    }

    /// A container that failed at `e`: the error, or in recovery its part
    /// read so far, the rest of the input given up.
    fn recovered(&mut self, e: JsonError, start: (usize, usize), partial: JVal) -> Result<JVal, JsonError> {
        if !self.recover {
            return Err(e);
        }
        if self.failure.is_none() {
            self.failure = Some(e);
        }
        self.cut.push(start);
        self.i = self.b.len();
        self.depth -= 1;
        Ok(partial)
    }

    fn object(&mut self) -> Result<JVal, JsonError> {
        let start = self.line_col();
        self.enter()?;
        self.i += 1;
        let mut entries: Vec<(String, Node)> = Vec::new();
        match self.object_entries(&mut entries) {
            Ok(()) => {
                self.depth -= 1;
                Ok(JVal::Obj(entries))
            }
            Err(e) => self.recovered(e, start, JVal::Obj(entries)),
        }
    }

    fn object_entries(&mut self, entries: &mut Vec<(String, Node)>) -> Result<(), JsonError> {
        let mut seen: HashSet<String> = HashSet::new();
        self.ws()?;
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.ws()?;
            if self.peek() != Some(b'"') {
                return Err(self.err("was expecting double-quote to start field name"));
            }
            let key_location = self.line_col();
            let key = self.string()?;
            let repeated = !seen.insert(key.clone());
            if repeated && !self.allow_duplicates {
                // Jackson checks the name as soon as it is read: located
                // just after its closing quote
                return Err(self.err(&format!("Duplicate field '{key}'")));
            }
            self.ws()?;
            if self.peek() != Some(b':') {
                return Err(self.err("was expecting a colon to separate field name and value"));
            }
            self.i += 1;
            self.ws()?;
            let mut v = self.node()?;
            v.key = Some(key_location);
            match entries.iter_mut().find(|(k, _)| repeated && *k == key) {
                Some(entry) => entry.1 = v,
                None => entries.push((key, v)),
            }
            self.ws()?;
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(self.err("was expecting comma to separate Object entries")),
            }
        }
        Ok(())
    }

    fn array(&mut self) -> Result<JVal, JsonError> {
        let start = self.line_col();
        self.enter()?;
        self.i += 1;
        let mut items = Vec::new();
        match self.array_items(&mut items) {
            Ok(()) => {
                self.depth -= 1;
                Ok(JVal::Arr(items))
            }
            Err(e) => self.recovered(e, start, JVal::Arr(items)),
        }
    }

    fn array_items(&mut self, items: &mut Vec<Node>) -> Result<(), JsonError> {
        self.ws()?;
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.ws()?;
            items.push(self.node()?);
            self.ws()?;
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(self.err("was expecting comma to separate Array entries")),
            }
        }
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        if self.i + 4 > self.b.len() {
            return Err(self.err("unexpected end of input in character escape"));
        }
        let s = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| self.err("illegal character escape"))?;
        let v = u32::from_str_radix(s, 16).map_err(|_| self.err("illegal character escape"))?;
        self.i += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.i += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err("unexpected end of input in a String value"));
            };
            match c {
                b'"' => {
                    self.i += 1;
                    break;
                }
                b'\\' => {
                    self.i += 1;
                    let Some(e) = self.peek() else {
                        return Err(self.err("unexpected end of input in character escape"));
                    };
                    self.i += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                if self.b[self.i..].starts_with(b"\\u") {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if !(0xDC00..0xE000).contains(&lo) {
                                        return Err(self.err("unpaired surrogate in character escape"));
                                    }
                                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                                } else {
                                    return Err(self.err("unpaired surrogate in character escape"));
                                }
                            } else if (0xDC00..0xE000).contains(&hi) {
                                return Err(self.err("unpaired surrogate in character escape"));
                            } else {
                                hi
                            };
                            let ch = char::from_u32(cp).ok_or_else(|| self.err("illegal character escape"))?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(self.err("unrecognized character escape")),
                    }
                }
                c if c < 0x20 => {
                    return Err(self.err("illegal unquoted character: has to be escaped using backslash"));
                }
                _ => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
        String::from_utf8(out).map_err(|_| self.err("invalid UTF-8 middle byte"))
    }

    fn number(&mut self) -> Result<JVal, JsonError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        let int_start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let int_len = self.i - int_start;
        if int_len == 0 {
            return Err(self.err("expected digit in numeric value"));
        }
        if int_len > 1 && self.b[int_start] == b'0' {
            return Err(self.err("Invalid numeric value: Leading zeroes not allowed"));
        }
        let mut is_int = true;
        if self.peek() == Some(b'.') {
            is_int = false;
            self.i += 1;
            let f = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == f {
                return Err(self.err("Decimal point not followed by a digit"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_int = false;
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let e = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == e {
                return Err(self.err("Exponent indicator not followed by a digit"));
            }
        }
        if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            return Err(self.err("unrecognized token"));
        }
        let raw = std::str::from_utf8(&self.b[start..self.i]).expect("ascii").to_string();
        if raw.len() > MAX_NUMBER_LENGTH {
            return Err(self.err(&format!(
                "Number value length ({}) exceeds the maximum allowed ({MAX_NUMBER_LENGTH})",
                raw.len()
            )));
        }
        Ok(JVal::Num { raw, is_int })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_and_raw_numbers() {
        let v = parse(br#" {"b": 1.50, "a": [1, -0, 2e3, "x\u00e9\ud83d\ude00"], "c": {"d": null, "e": true}} "#).unwrap();
        assert_eq!(v.location(), "1:2");
        let JVal::Obj(e) = v.val else { panic!() };
        assert_eq!(e.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["b", "a", "c"]);
        assert_eq!(e[0].1.val, JVal::Num { raw: "1.50".into(), is_int: false });
        assert_eq!(e[0].1.location(), "1:8");
        let JVal::Arr(a) = &e[1].1.val else { panic!() };
        assert_eq!(a[1].val, JVal::Num { raw: "-0".into(), is_int: true });
        assert_eq!(a[2].val, JVal::Num { raw: "2e3".into(), is_int: false });
        assert_eq!(a[3].val, JVal::Str("xé😀".into()));
    }

    #[test]
    fn skips_comments_and_a_bom() {
        let n = parse(b"\xEF\xBB\xBF/* a */ {\"k\": // b\n 1 /* ** / */, \"s\": \"/* no */\"} // c").unwrap();
        let JVal::Obj(e) = &n.val else { panic!() };
        assert_eq!(e[0].1.val, JVal::Num { raw: "1".into(), is_int: true });
        assert_eq!(e[1].1.val, JVal::Str("/* no */".into()));
        assert!(parse(b"{\"k\":\r\n// c\r\n1}").is_ok());
        let e = parse(br#"{"k": 1 /* open"#).unwrap_err();
        assert!(e.at_end && e.message.contains("in a comment"));
        assert_eq!((e.line, e.column), (1, 16));
        let e = parse(br#"{"k": 1 /x }"#).unwrap_err();
        assert!(!e.at_end && e.message.contains("for a comment"));
        assert_eq!((e.line, e.column), (1, 10));
        assert!(parse(br#"{"k": 1} /"#).unwrap_err().at_end);
        assert!(parse(b"{\"k\": 1 # no\n}").is_err());
    }

    #[test]
    fn rejects_duplicates_leading_zeroes_and_trailing_data() {
        let e = parse(br#"{"a":1,"a":2}"#).unwrap_err();
        assert!(e.message.contains("Duplicate field 'a'"));
        assert_eq!((e.line, e.column), (1, 11));
        assert!(parse(br#"{"a":01}"#).unwrap_err().message.contains("Leading zeroes"));
        assert!(parse(br#"{"a":1} x"#).is_err());
        assert!(parse(br#"{"a":"\ud800"}"#).is_err());
        let e = parse(b"{\n \"a\": tru }").unwrap_err();
        assert_eq!((e.line, e.column), (2, 7));
    }

    #[test]
    fn recovering_keeps_the_prefix() {
        let (v, cut, e) = parse_recovering(br#"{"q": {"x": {}, "y": [1, tru"#).unwrap();
        let JVal::Obj(root) = &v.val else { panic!() };
        let JVal::Obj(q) = &root[0].1.val else { panic!() };
        assert_eq!(q.len(), 2);
        assert!(matches!(&q[1].1.val, JVal::Arr(items) if items.len() == 1));
        assert_eq!(cut, vec![(1, 22), (1, 7), (1, 1)]);
        assert_eq!((e.line, e.column), (1, 26));
        assert!(parse_recovering(br#"{"a": 1}"#).is_none());
        // nothing read after the error counts
        let (v, _, _) = parse_recovering(br#"{"a": {"b" 1}, "c": 2}"#).unwrap();
        assert!(matches!(&v.val, JVal::Obj(f) if f.len() == 1));
    }
}
