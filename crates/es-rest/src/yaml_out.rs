// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/yaml/YamlXContentImpl.java
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/yaml/YamlXContentGenerator.java
//
// A response in YAML (Accept: application/yaml, or format=yaml): the JSON
// a handler built, written again as Elasticsearch's YAML generator writes
// it. Elasticsearch builds it with a Jackson YAMLGenerator at its default
// features over snakeyaml's emitter (neither is mirrored here); the layout
// below is the 9.6.0 reference's, measured black-box:
//   - a "---" document start; an empty root mapping or sequence on its line
//     ("--- {}"), any other root on the next ones;
//   - block mappings indented by 2, sequences inside a mapping not indented
//     ("key:" then "- item" at the key's column), a mapping or sequence
//     inside a sequence starting on the item's line ("- a: 1", "- - 1");
//   - empty mappings and sequences as "{}" and "[]";
//   - every string value double-quoted, with the emitter's escapes, and
//     split past column 80 at a space (or right after an escape) with a "\"
//     continuation indented 2 past its container;
//   - numbers, booleans and null as their JSON tokens;
//   - keys plain, except those the generator quotes (empty, a reserved
//     word such as true/No/null/y, a first character of a digit, "-", "+",
//     "." or "~", a control character) in double quotes, and those the
//     emitter cannot write plain (a leading or trailing space, an indicator,
//     ": " or " #") in single quotes; a key of 128 UTF-16 units or more, or
//     with a line break, as an explicit "? key" then ": value".

/// A parsed JSON value: strings as UTF-16 (a JSON escape may name a lone
/// surrogate), numbers and literals as their tokens.
enum Node {
    Map(Vec<(Vec<u16>, Node)>),
    Seq(Vec<Node>),
    Str(Vec<u16>),
    Token(String),
}

/// The JSON body as YAML; None when the body is not JSON (it is then sent
/// as it is).
pub(crate) fn from_json(json: &str) -> Option<String> {
    let mut p = Parser { s: json.as_bytes(), i: 0 };
    p.ws();
    let root = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return None;
    }
    let mut e = Emitter { out: Vec::new(), column: 0, whitespace: true, indention: true, indent: 0 };
    e.raw("---");
    match &root {
        Node::Map(m) if m.is_empty() => e.raw(" {}"),
        Node::Seq(s) if s.is_empty() => e.raw(" []"),
        Node::Map(m) => {
            e.line_break();
            e.mapping(m, 0, false);
            return Some(String::from_utf16_lossy(&e.out));
        }
        Node::Seq(s) => {
            e.line_break();
            e.sequence(s, 0, false);
            return Some(String::from_utf16_lossy(&e.out));
        }
        scalar => {
            e.whitespace = false;
            e.scalar_value(scalar, 2);
        }
    }
    e.line_break();
    Some(String::from_utf16_lossy(&e.out))
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Option<Node> {
        self.ws();
        match *self.s.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut entries = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Node::Map(entries));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return None;
                    }
                    self.i += 1;
                    let v = self.value()?;
                    entries.push((key, v));
                    self.ws();
                    match self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Node::Map(entries));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Node::Seq(items));
                }
                loop {
                    items.push(self.value()?);
                    self.ws();
                    match self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Node::Seq(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string().map(Node::Str),
            _ => {
                let start = self.i;
                while self.i < self.s.len() && !matches!(self.s[self.i], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                    self.i += 1;
                }
                let token = std::str::from_utf8(&self.s[start..self.i]).ok()?;
                (!token.is_empty()).then(|| Node::Token(token.to_string()))
            }
        }
    }

    fn string(&mut self) -> Option<Vec<u16>> {
        if self.s.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out: Vec<u16> = Vec::new();
        loop {
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i] != b'"' && self.s[self.i] != b'\\' {
                self.i += 1;
            }
            out.extend(std::str::from_utf8(&self.s[start..self.i]).ok()?.encode_utf16());
            match *self.s.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return Some(out);
                }
                _ => {
                    let c = *self.s.get(self.i + 1)?;
                    self.i += 2;
                    let unit = match c {
                        b'"' => b'"' as u16,
                        b'\\' => b'\\' as u16,
                        b'/' => b'/' as u16,
                        b'b' => 8,
                        b'f' => 12,
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'u' => {
                            let hex = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
                            self.i += 4;
                            u16::from_str_radix(hex, 16).ok()?
                        }
                        _ => return None,
                    };
                    out.push(unit);
                }
            }
        }
    }
}

/// snakeyaml's Emitter.bestWidth as the generator leaves it
const BEST_WIDTH: usize = 80;
/// Emitter.checkSimpleKey: a longer key is written as an explicit "? key"
const MAX_SIMPLE_KEY_LENGTH: usize = 128;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Style {
    Plain,
    Single,
    Double,
}

struct Emitter {
    out: Vec<u16>,
    column: usize,
    whitespace: bool,
    indention: bool,
    /// the indentation a scalar's continuation lines take
    indent: usize,
}

fn is_break(c: u32) -> bool {
    matches!(c, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

fn is_blank_or_break(c: u32) -> bool {
    matches!(c, 0 | 0x20 | 0x09) || is_break(c)
}

/// StreamReader.isPrintable
fn is_printable(c: u32) -> bool {
    matches!(c, 0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0x85 | 0xA0..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// The code points of a UTF-16 text, each with its place and its length
/// in units (a lone surrogate stands for itself).
fn code_points(text: &[u16]) -> Vec<(usize, u32, usize)> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let u = text[i] as u32;
        if (0xD800..0xDC00).contains(&u) && i + 1 < text.len() && (0xDC00..0xE000).contains(&(text[i + 1] as u32)) {
            let c = 0x10000 + ((u - 0xD800) << 10) + (text[i + 1] as u32 - 0xDC00);
            out.push((i, c, 2));
            i += 2;
        } else {
            out.push((i, u, 1));
            i += 1;
        }
    }
    out
}

/// What the emitter's analyzeScalar finds of a text: whether it may be
/// written plain in a block, single-quoted, and whether it has breaks.
struct Analysis {
    allow_block_plain: bool,
    allow_single: bool,
    multiline: bool,
}

fn analyze(text: &[u16]) -> Analysis {
    if text.is_empty() {
        return Analysis { allow_block_plain: false, allow_single: true, multiline: false };
    }
    let cps = code_points(text);
    let (mut flow_ind, mut block_ind, mut line_breaks, mut special) = (false, false, false, false);
    let (mut leading_space, mut leading_break, mut trailing_space, mut trailing_break) = (false, false, false, false);
    let (mut break_space, mut space_break, mut previous_space, mut previous_break) = (false, false, false, false);
    let starts = |p: &str| text.len() >= 3 && text[..3].iter().map(|&u| u as u8 as char).collect::<String>() == p;
    if starts("---") || starts("...") {
        flow_ind = true;
        block_ind = true;
    }
    let mut preceded_ws = true;
    let mut followed_ws = cps.len() == 1 || is_blank_or_break(cps[1].1);
    let last = cps.len() - 1;
    for (n, &(_, c, _)) in cps.iter().enumerate() {
        if n == 0 {
            if "#,[]{}&*!|>'\"%@`".chars().any(|x| x as u32 == c) {
                flow_ind = true;
                block_ind = true;
            }
            if c == '?' as u32 || c == ':' as u32 {
                flow_ind = true;
                if followed_ws {
                    block_ind = true;
                }
            }
            if c == '-' as u32 && followed_ws {
                flow_ind = true;
                block_ind = true;
            }
        } else {
            if ",?[]{}".chars().any(|x| x as u32 == c) {
                flow_ind = true;
            }
            if c == ':' as u32 {
                flow_ind = true;
                if followed_ws {
                    block_ind = true;
                }
            }
            if c == '#' as u32 && preceded_ws {
                flow_ind = true;
                block_ind = true;
            }
        }
        let brk = is_break(c);
        if brk {
            line_breaks = true;
        }
        if !(c == 0x0A || (0x20..=0x7E).contains(&c)) {
            let unicode = c == 0x85 || (0xA0..=0xD7FF).contains(&c) || (0xE000..=0xFFFD).contains(&c) || (0x10000..=0x10FFFF).contains(&c);
            if !unicode || c == 0xFEFF {
                special = true;
            }
        }
        if c == ' ' as u32 {
            if n == 0 {
                leading_space = true;
            }
            if n == last {
                trailing_space = true;
            }
            if previous_break {
                break_space = true;
            }
            previous_space = true;
            previous_break = false;
        } else if brk {
            if n == 0 {
                leading_break = true;
            }
            if n == last {
                trailing_break = true;
            }
            if previous_space {
                space_break = true;
            }
            previous_space = false;
            previous_break = true;
        } else {
            previous_space = false;
            previous_break = false;
        }
        preceded_ws = is_blank_or_break(c);
        followed_ws = n + 2 > last || is_blank_or_break(cps[n + 2].1);
    }
    let mut allow_block_plain = true;
    let mut allow_single = true;
    if leading_space || leading_break || trailing_space || trailing_break {
        allow_block_plain = false;
    }
    if break_space {
        allow_block_plain = false;
        allow_single = false;
    }
    if space_break || special {
        allow_block_plain = false;
        allow_single = false;
    }
    if line_breaks || block_ind {
        allow_block_plain = false;
    }
    let _ = flow_ind;
    Analysis { allow_block_plain, allow_single, multiline: line_breaks }
}

/// A token as the generator writes it again: the parser reads a number
/// with a fraction or an exponent as a double (written as Java's
/// Double.toString writes it) and any other as an int, a long or a
/// BigInteger (its digits, "-0" as 0); true, false and null stay.
fn number_text(token: &str) -> String {
    if !token.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
        return token.to_string();
    }
    if token.contains(['.', 'e', 'E']) {
        return match token.parse::<f64>() {
            Ok(d) => es_data::java_fmt::java_double(d),
            Err(_) => token.to_string(),
        };
    }
    if token.strip_prefix('-').is_some_and(|digits| digits.bytes().all(|b| b == b'0')) {
        return "0".to_string();
    }
    token.to_string()
}

/// Jackson's StringQuotingChecker.needToQuoteName: the names the generator
/// asks to be double-quoted
fn generator_quotes_name(name: &[u16]) -> bool {
    let Some(&first) = name.first() else { return true };
    if name.iter().any(|&u| u < 0x20) {
        return true;
    }
    let first = first as u32;
    if matches!(first, 0x30..=0x39) || first == '-' as u32 || first == '+' as u32 || first == '.' as u32 || first == '~' as u32 {
        return true;
    }
    let text = String::from_utf16_lossy(name);
    const RESERVED: &[&str] = &[
        "false", "False", "FALSE", "n", "N", "no", "No", "NO", "null", "Null", "NULL", "on", "On", "ON", "off", "Off",
        "OFF", "true", "True", "TRUE", "y", "Y", "yes", "Yes", "YES",
    ];
    RESERVED.contains(&text.as_str())
}

impl Emitter {
    fn raw(&mut self, s: &str) {
        for u in s.encode_utf16() {
            self.out.push(u);
        }
        self.column += s.encode_utf16().count();
        self.whitespace = false;
        self.indention = false;
    }

    fn units(&mut self, u: &[u16]) {
        self.out.extend_from_slice(u);
        self.column += u.len();
    }

    fn line_break(&mut self) {
        self.out.push(b'\n' as u16);
        self.whitespace = true;
        self.indention = true;
        self.column = 0;
    }

    /// Emitter.writeIndent
    fn write_indent(&mut self) {
        let indent = self.indent;
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.line_break();
        }
        if self.column < indent {
            self.whitespace = true;
            for _ in self.column..indent {
                self.out.push(b' ' as u16);
            }
            self.column = indent;
        }
    }

    /// A line's start at `indent`.
    fn start_line(&mut self, indent: usize) {
        for _ in 0..indent {
            self.out.push(b' ' as u16);
        }
        self.column = indent;
        self.whitespace = true;
        self.indention = true;
    }

    /// A block mapping at `indent`; `inline`: its first key follows a
    /// sequence item's "- ".
    fn mapping(&mut self, entries: &[(Vec<u16>, Node)], indent: usize, inline: bool) {
        for (n, (key, value)) in entries.iter().enumerate() {
            if n > 0 || !inline {
                self.start_line(indent);
            }
            let analysis = analyze(key);
            let simple = !analysis.multiline && key.len() < MAX_SIMPLE_KEY_LENGTH;
            let style = if generator_quotes_name(key) {
                Style::Double
            } else if !(simple && (key.is_empty() || analysis.multiline)) && analysis.allow_block_plain {
                Style::Plain
            } else if analysis.allow_single && !(simple && analysis.multiline) {
                Style::Single
            } else {
                Style::Double
            };
            self.indent = indent + 2;
            if simple {
                self.scalar(key, style, false);
            } else {
                self.raw("?");
                self.scalar(key, style, true);
                self.indent = indent;
                self.write_indent();
            }
            self.raw(":");
            self.value(value, indent);
        }
    }

    /// The value of a mapping entry at `indent`, after its ":".
    fn value(&mut self, value: &Node, indent: usize) {
        match value {
            Node::Map(m) if !m.is_empty() => {
                self.line_break();
                self.mapping(m, indent + 2, false);
            }
            Node::Seq(s) if !s.is_empty() => {
                self.line_break();
                self.sequence(s, indent, false);
            }
            other => {
                self.scalar_value(other, indent + 2);
                self.line_break();
            }
        }
    }

    /// A block sequence at `indent`; `inline`: its first item follows an
    /// outer item's "- ".
    fn sequence(&mut self, items: &[Node], indent: usize, inline: bool) {
        for (n, item) in items.iter().enumerate() {
            if n > 0 || !inline {
                self.start_line(indent);
            }
            self.raw("-");
            match item {
                Node::Map(m) if !m.is_empty() => {
                    self.raw(" ");
                    self.whitespace = true;
                    self.mapping(m, indent + 2, true);
                }
                Node::Seq(s) if !s.is_empty() => {
                    self.raw(" ");
                    self.whitespace = true;
                    self.sequence(s, indent + 2, true);
                }
                other => {
                    self.scalar_value(other, indent + 2);
                    self.line_break();
                }
            }
        }
    }

    /// A value scalar (or empty collection) after its indicator, its
    /// continuation lines at `indent`.
    fn scalar_value(&mut self, node: &Node, indent: usize) {
        self.indent = indent;
        match node {
            Node::Map(_) => self.raw(" {}"),
            Node::Seq(_) => self.raw(" []"),
            Node::Token(t) => {
                self.raw(" ");
                self.raw(&number_text(t));
            }
            Node::Str(s) => self.scalar(s, Style::Double, true),
        }
    }

    fn scalar(&mut self, text: &[u16], style: Style, split: bool) {
        match style {
            Style::Plain => self.write_plain(text, split),
            Style::Single => self.write_single_quoted(text, split),
            Style::Double => self.write_double_quoted(text, split),
        }
    }

    /// Emitter.writeIndicator for an opening quote (a space first unless
    /// the line has only whitespace so far)
    fn open(&mut self, quote: char) {
        if !self.whitespace {
            self.raw(" ");
        }
        self.raw(&quote.to_string());
    }

    /// Emitter.writePlain
    fn write_plain(&mut self, text: &[u16], split: bool) {
        if text.is_empty() {
            return;
        }
        if !self.whitespace {
            self.raw(" ");
        }
        self.whitespace = false;
        self.indention = false;
        let (mut spaces, mut breaks) = (false, false);
        let (mut start, mut end) = (0, 0);
        while end <= text.len() {
            let c = text.get(end).map(|&u| u as u32);
            if spaces {
                if c != Some(' ' as u32) {
                    if start + 1 == end && self.column > BEST_WIDTH && split {
                        self.write_indent();
                        self.whitespace = false;
                        self.indention = false;
                    } else {
                        self.units(&text[start..end]);
                    }
                    start = end;
                }
            } else if breaks {
                if !c.is_some_and(is_break) {
                    if text[start] == b'\n' as u16 {
                        self.line_break();
                    }
                    for &u in &text[start..end] {
                        if u == b'\n' as u16 {
                            self.line_break();
                        } else {
                            self.out.push(u);
                            self.whitespace = true;
                            self.indention = true;
                            self.column = 0;
                        }
                    }
                    self.write_indent();
                    self.whitespace = false;
                    self.indention = false;
                    start = end;
                }
            } else if c.is_none_or(|c| c == ' ' as u32 || is_break(c)) {
                self.units(&text[start..end]);
                start = end;
            }
            if let Some(c) = c {
                spaces = c == ' ' as u32;
                breaks = is_break(c);
            }
            end += 1;
        }
    }

    /// Emitter.writeSingleQuoted
    fn write_single_quoted(&mut self, text: &[u16], split: bool) {
        self.open('\'');
        let (mut spaces, mut breaks) = (false, false);
        let (mut start, mut end) = (0, 0);
        while end <= text.len() {
            let c = text.get(end).map(|&u| u as u32);
            if spaces {
                if c != Some(' ' as u32) {
                    if start + 1 == end && self.column > BEST_WIDTH && split && start != 0 && end != text.len() {
                        self.write_indent();
                    } else {
                        self.units(&text[start..end]);
                    }
                    start = end;
                }
            } else if breaks {
                if !c.is_some_and(is_break) {
                    if text[start] == b'\n' as u16 {
                        self.line_break();
                    }
                    for &u in &text[start..end] {
                        if u == b'\n' as u16 {
                            self.line_break();
                        } else {
                            self.out.push(u);
                            self.whitespace = true;
                            self.indention = true;
                            self.column = 0;
                        }
                    }
                    self.write_indent();
                    start = end;
                }
            } else if c.is_none_or(|c| c == ' ' as u32 || c == '\'' as u32 || is_break(c)) && start < end {
                self.units(&text[start..end]);
                start = end;
            }
            if c == Some('\'' as u32) {
                self.raw("''");
                start = end + 1;
            }
            if let Some(c) = c {
                spaces = c == ' ' as u32;
                breaks = is_break(c);
            }
            end += 1;
        }
        self.raw("'");
    }

    /// Emitter.writeDoubleQuoted
    fn write_double_quoted(&mut self, text: &[u16], split: bool) {
        self.open('"');
        let cps = code_points(text);
        let len = text.len();
        let (mut start, mut k) = (0usize, 0usize);
        loop {
            let (end, c, width) = match cps.get(k) {
                Some(&(at, c, w)) => (at, Some(c), w),
                None => (len, None, 0),
            };
            let escape = match c {
                None => true,
                Some(c) => matches!(c, 0x22 | 0x5C | 0x85 | 0x2028 | 0x2029 | 0xFEFF) || !(0x20..=0x7E).contains(&c),
            };
            if escape {
                if start < end {
                    self.units(&text[start..end]);
                    start = end;
                }
                if let Some(c) = c {
                    let data = match c {
                        0x00 => "\\0".to_string(),
                        0x07 => "\\a".to_string(),
                        0x08 => "\\b".to_string(),
                        0x09 => "\\t".to_string(),
                        0x0A => "\\n".to_string(),
                        0x0B => "\\v".to_string(),
                        0x0C => "\\f".to_string(),
                        0x0D => "\\r".to_string(),
                        0x1B => "\\e".to_string(),
                        0x22 => "\\\"".to_string(),
                        0x5C => "\\\\".to_string(),
                        0x85 => "\\N".to_string(),
                        0xA0 => "\\_".to_string(),
                        0x2028 => "\\L".to_string(),
                        0x2029 => "\\P".to_string(),
                        c if is_printable(c) => char::from_u32(c).map(String::from).unwrap_or_default(),
                        c if c <= 0xFF => format!("\\x{c:02x}"),
                        c if c <= 0xFFFF => format!("\\u{c:04x}"),
                        c => format!("\\U{c:08x}"),
                    };
                    self.raw(&data);
                    start = end + width;
                }
            }
            // (end - start is negative right after an escape)
            let pending = self.column as isize + end as isize - start as isize;
            if 0 < end && end + 1 < len && (c == Some(' ' as u32) || start >= end) && pending > BEST_WIDTH as isize && split {
                let mut data: Vec<u16> = if start >= end { Vec::new() } else { text[start..end].to_vec() };
                data.push(b'\\' as u16);
                if start < end {
                    start = end;
                }
                self.units(&data);
                self.write_indent();
                self.whitespace = false;
                self.indention = false;
                if text.get(start) == Some(&(b' ' as u16)) {
                    self.units(&[b'\\' as u16]);
                }
            }
            if c.is_none() {
                break;
            }
            k += 1;
        }
        self.raw("\"");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn y(json: &str) -> String {
        from_json(json).expect("json")
    }

    #[test]
    fn lays_out_like_the_reference() {
        assert_eq!(y("{}"), "--- {}\n");
        assert_eq!(y(r#"{"count":0,"_shards":{"total":1,"failed":0}}"#), "---\ncount: 0\n_shards:\n  total: 1\n  failed: 0\n");
        assert_eq!(y(r#"[{"index":"zz-yf","docs.count":"0"}]"#), "---\n- index: \"zz-yf\"\n  docs.count: \"0\"\n");
        assert_eq!(
            y(r#"{"arr":[1,"two",[3,4],{"k":"v","k2":[]},[],{}],"e":[],"o":{"a":[{"x":1,"y":[1,2]}]},"n":null}"#),
            "---\narr:\n- 1\n- \"two\"\n- - 3\n  - 4\n- k: \"v\"\n  k2: []\n- []\n- {}\ne: []\no:\n  a:\n  - x: 1\n    \"y\":\n    - 1\n    - 2\n\"n\": null\n"
        );
        assert_eq!(y(r#"{"aoa":[[[1]],[{"a":[{"b":1}]}]]}"#), "---\naoa:\n- - - 1\n- - a:\n    - b: 1\n");
    }

    #[test]
    fn quotes_keys_like_the_reference() {
        let keys = [
            ("+k", "\"+k\""),
            ("~", "\"~\""),
            ("Yes", "\"Yes\""),
            ("o", "o"),
            ("N", "\"N\""),
            ("1a", "\"1a\""),
            ("k1", "k1"),
            ("nULL", "nULL"),
            ("a 'b", "a 'b"),
            ("a #b", "'a #b'"),
            ("a:", "'a:'"),
            ("k ", "'k '"),
            (" k", "' k'"),
            ("---x", "\"---x\""),
            ("k?", "k?"),
            ("?q", "?q"),
            ("k:v", "k:v"),
            ("x: y", "'x: y'"),
            ("@ts", "'@ts'"),
            ("é", "é"),
            ("\u{a0}k", "\u{a0}k"),
            ("k\tj", "\"k\\tj\""),
            ("k'q", "k'q"),
            ("it's", "it's"),
        ];
        for (key, shown) in keys {
            let json = format!("{{{}:1}}", crate::json::string(key));
            assert_eq!(y(&json), format!("---\n{shown}: 1\n"), "{key:?}");
        }
        let long = "x".repeat(130);
        assert_eq!(y(&format!("{{\"a\":{{\"{long}\":16}}}}")), format!("---\na:\n  ? {long}\n  : 16\n"));
        assert_eq!(y(r#"{"a":{"k\nl":24}}"#), "---\na:\n  ? \"k\\nl\"\n  : 24\n");
        assert_eq!(y("{\"a\":{\"\\u0085\":58}}"), "---\na:\n  ? '\u{85}    '\n  : 58\n");
    }

    #[test]
    fn escapes_and_splits_strings_like_the_reference() {
        let v = |s: &str| y(&format!("{{\"_source\":{{\"v\":{}}}}}", crate::json::string(s)));
        assert_eq!(v("\u{7f}"), "---\n_source:\n  v: \"\\x7f\"\n");
        assert_eq!(v("\u{85}\u{2028}\u{1f}\0\u{1b}a\rb"), "---\n_source:\n  v: \"\\N\\L\\x1f\\0\\ea\\rb\"\n");
        assert_eq!(v("\u{fffe}\u{ff}\u{feff}z😀 a\u{a0}b"), "---\n_source:\n  v: \"\\ufffe\u{ff}\u{feff}z😀 a\\_b\"\n");
        let long = y(&format!("{{\"_source\":{{\"long\":\"{}\"}}}}", "word ".repeat(30)));
        assert_eq!(
            long,
            format!("---\n_source:\n  long: \"{}word\\\n    \\ {}\"\n", "word ".repeat(14), "word ".repeat(15))
        );
        let long_esc = format!("{}\n{}{}", "a".repeat(70), "b".repeat(30), " c".repeat(20));
        let shown = y(&format!("{{\"_source\":{{\"long_esc\":{}}}}}", crate::json::string(&long_esc)));
        assert_eq!(
            shown,
            format!("---\n_source:\n  long_esc: \"{}\\n\\\n    {} c c c c c c c c c c c c c c c c c c c c\"\n", "a".repeat(70), "b".repeat(30))
        );
        let sp2 = y(&format!("{{\"_source\":{{\"sp2\":\"{}  b c\"}}}}", "a".repeat(78)));
        assert_eq!(sp2, format!("---\n_source:\n  sp2: \"{}\\\n    \\  b c\"\n", "a".repeat(78)));
    }

    #[test]
    fn writes_numbers_as_the_parser_reads_them() {
        assert_eq!(
            y(r#"{"e":1e+300,"n3":1e-07,"f":1.50,"z":-0.0,"i":-0,"big":12345678901234567890,"t":true}"#),
            "---\ne: 1.0E300\nn3: 1.0E-7\nf: 1.5\nz: -0.0\ni: 0\nbig: 12345678901234567890\nt: true\n"
        );
    }

    #[test]
    fn leaves_what_is_not_json() {
        assert!(from_json("green open i").is_none());
    }
}
