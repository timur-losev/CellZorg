// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/charfilter/HTMLStripCharFilter.java
//     (JFlex 1.8.2 output of HTMLStripCharFilter.jflex; its packed DFA tables are
//     data/html_strip_tables.bin, extracted by tools/gen_html_strip_tables.py)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// HTMLStripCharFilter: a JFlex scanner over the text that drops HTML
// markup (tags, comments, processing instructions, script and style
// bodies), decodes character references, and puts a newline where a
// block-level or <br> tag was, recording offset corrections as it goes.
// The DFA (states, actions, attributes, transitions and the code point
// classes) is JFlex's, decoded from the same packed tables; the scanner
// loop and every action are ported one for one. JVM artifacts not carried
// over: the refilled 16K read buffer (the whole text is the buffer here,
// which changes no match) and the reader plumbing.

use std::sync::OnceLock;

use crate::chain::CharArraySet;
use crate::char_filter::OffsetCorrections;
use crate::standard::{java_to_lower, java_to_upper};

const YYEOF: i32 = -1;

// lexical states
const YYINITIAL: usize = 0;
const AMPERSAND: usize = 2;
const NUMERIC_CHARACTER: usize = 4;
const CHARACTER_REFERENCE_TAIL: usize = 6;
const LEFT_ANGLE_BRACKET: usize = 8;
const BANG: usize = 10;
const COMMENT: usize = 12;
const SCRIPT: usize = 14;
const SCRIPT_COMMENT: usize = 16;
const LEFT_ANGLE_BRACKET_SLASH: usize = 18;
const LEFT_ANGLE_BRACKET_SPACE: usize = 20;
const CDATA: usize = 22;
const SERVER_SIDE_INCLUDE: usize = 24;
const SINGLE_QUOTED_STRING: usize = 26;
const DOUBLE_QUOTED_STRING: usize = 28;
const END_TAG_TAIL_INCLUDE: usize = 30;
const END_TAG_TAIL_EXCLUDE: usize = 32;
const END_TAG_TAIL_SUBSTITUTE: usize = 34;
const START_TAG_TAIL_INCLUDE: usize = 36;
const START_TAG_TAIL_EXCLUDE: usize = 38;
const START_TAG_TAIL_SUBSTITUTE: usize = 40;
const STYLE: usize = 42;
const STYLE_COMMENT: usize = 44;

/// ZZ_LEXSTATE: the DFA state each lexical state starts in.
const LEXSTATE: [usize; 46] = [
    0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15,
    16, 16, 17, 17, 18, 18, 19, 19, 20, 20, 21, 21, 22, 22,
];

const BLOCK_LEVEL_START_TAG_REPLACEMENT: i32 = '\n' as i32;
const BLOCK_LEVEL_END_TAG_REPLACEMENT: i32 = '\n' as i32;
const BR_START_TAG_REPLACEMENT: i32 = '\n' as i32;
const BR_END_TAG_REPLACEMENT: i32 = '\n' as i32;
const SCRIPT_REPLACEMENT: i32 = '\n' as i32;
const STYLE_REPLACEMENT: i32 = '\n' as i32;
const REPLACEMENT_CHARACTER: u16 = 0xFFFD;

/// The scanner's DFA tables, unpacked as the zzUnpack methods do.
struct Tables {
    cmap_top: Vec<i32>,
    cmap_blocks: Vec<i32>,
    action: Vec<i32>,
    rowmap: Vec<i32>,
    trans: Vec<i32>,
    attribute: Vec<i32>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let data: &[u8] = include_bytes!("../data/html_strip_tables.bin");
        assert_eq!(&data[..4], b"HSCF", "the html strip tables");
        let mut at = 4;
        let mut next = || {
            let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().expect("four bytes")) as usize;
            let (len, units) = (word(at), word(at + 4));
            let packed: Vec<i32> = data[at + 8..at + 8 + 2 * units]
                .chunks_exact(2)
                .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])))
                .collect();
            at += 8 + 2 * units;
            (len, packed)
        };
        // zzUnpackcmap_top, zzUnpackcmap_blocks, zzUnpackAction,
        // zzUnpackAttribute: (count, value) runs; zzUnpackTrans: values
        // stored plus one; zzUnpackRowMap: (high, low) halves
        let runs = |(len, packed): (usize, Vec<i32>), less: i32| {
            let mut out = Vec::with_capacity(len);
            for pair in packed.chunks_exact(2) {
                out.extend(std::iter::repeat_n(pair[1] - less, pair[0].max(1) as usize));
            }
            assert_eq!(out.len(), len);
            out
        };
        let cmap_top = runs(next(), 0);
        let cmap_blocks = runs(next(), 0);
        let action = runs(next(), 0);
        let (len, packed) = next();
        let rowmap: Vec<i32> = packed.chunks_exact(2).map(|p| (p[0] << 16) | p[1]).collect();
        assert_eq!(rowmap.len(), len);
        let trans = runs(next(), 1);
        let attribute = runs(next(), 0);
        Tables { cmap_top, cmap_blocks, action, rowmap, trans, attribute }
    })
}

/// zzCMap: the character class of a code point.
fn cmap(t: &Tables, input: i32) -> usize {
    let offset = input & 255;
    let class = if offset == input {
        t.cmap_blocks[offset as usize]
    } else {
        t.cmap_blocks[(t.cmap_top[(input >> 8) as usize] | offset) as usize]
    };
    class as usize
}

/// Character.codePointAt(char[], index, limit) and the units it spans.
fn code_point_at(buf: &[u16], i: usize) -> (i32, usize) {
    let c = buf[i];
    if (0xD800..0xDC00).contains(&c) && i + 1 < buf.len() && (0xDC00..0xE000).contains(&buf[i + 1]) {
        let cp = 0x10000 + ((i32::from(c) - 0xD800) << 10) + (i32::from(buf[i + 1]) - 0xDC00);
        (cp, 2)
    } else {
        (i32::from(c), 1)
    }
}

/// Integer.parseInt over code units the scanner matched as digits.
fn parse_int(units: &[u16], radix: u32) -> i32 {
    let s = String::from_utf16_lossy(units);
    // the DFA matched digits only; Java asserts on a failure and goes on
    // with 0
    i32::from_str_radix(&s, radix).unwrap_or(0)
}

/// Character.toChars: a code point's UTF-16 units.
fn to_chars(cp: i32) -> Vec<u16> {
    match char::from_u32(cp as u32) {
        Some(c) => c.encode_utf16(&mut [0; 2]).to_vec(),
        // a surrogate code point is its own unit
        None => vec![cp as u16],
    }
}

/// String.equalsIgnoreCase: the same length, each pair of units equal,
/// or equal once upper-cased, or once upper- then lower-cased.
fn java_equals_ignore_case(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    a.len() == b.len()
        && a.iter().zip(&b).all(|(&x, &y)| {
            let (ux, uy) = (java_to_upper(x), java_to_upper(y));
            x == y || ux == uy || java_to_lower(ux) == java_to_lower(uy)
        })
}

/// The escaped tags of an HTMLStripCharFilter: kept as they are rather
/// than stripped.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct EscapedTags {
    /// tags other than br, script and style, case-insensitive
    tags: Option<CharArraySet>,
    br: bool,
    script: bool,
    style: bool,
}

impl EscapedTags {
    /// HTMLStripCharFilter(Reader, Set<String> escapedTags)
    pub fn new<'a>(tags: impl IntoIterator<Item = &'a str>) -> EscapedTags {
        let mut escaped = EscapedTags::default();
        for tag in tags {
            if java_equals_ignore_case(tag, "BR") {
                escaped.br = true;
            } else if java_equals_ignore_case(tag, "SCRIPT") {
                escaped.script = true;
            } else if java_equals_ignore_case(tag, "STYLE") {
                escaped.style = true;
            } else {
                escaped.tags.get_or_insert_with(|| CharArraySet::new([], true)).add(tag);
            }
        }
        escaped
    }

    fn contains(&self, name: &[u16]) -> bool {
        self.tags.as_ref().is_some_and(|t| t.contains(&String::from_utf16_lossy(name)))
    }
}

/// TextSegment: a buffer and the position the next char is read from.
#[derive(Default)]
struct TextSegment {
    buf: Vec<u16>,
    pos: usize,
}

impl TextSegment {
    /// clear(): no chars, read from the start
    fn clear(&mut self) {
        self.buf.clear();
        self.pos = 0;
    }

    /// reset() (OpenStringBuilder): no chars; the read position stays
    fn reset(&mut self) {
        self.buf.clear();
    }

    fn restart(&mut self) {
        self.pos = 0;
    }

    fn next_char(&mut self) -> i32 {
        let c = self.buf[self.pos];
        self.pos += 1;
        i32::from(c)
    }

    fn is_read(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn len(&self) -> i64 {
        self.buf.len() as i64
    }

    fn append(&mut self, units: &[u16]) {
        self.buf.extend_from_slice(units);
    }

    fn push(&mut self, c: char) {
        self.buf.push(c as u16);
    }
}

/// The scanner over one text.
struct Scanner<'a> {
    t: &'static Tables,
    buf: &'a [u16],
    escaped: &'a EscapedTags,
    // JFlex's state
    lexical_state: usize,
    current_pos: usize,
    marked_pos: usize,
    start_read: usize,
    at_eof: bool,
    eof_done: bool,
    yychar: i64,
    // HTMLStripCharFilter's state
    input_start: i64,
    cumulative_diff: i64,
    restore_state: usize,
    previous_restore_state: usize,
    output_char_count: i64,
    eof_return_value: i32,
    input_segment: TextSegment,
    entity_segment: TextSegment,
    /// outputSegment: the entity segment, else the input segment
    output_is_entity: bool,
    corrections: OffsetCorrections,
}

/// The text with its HTML stripped, and the offset corrections.
pub fn html_strip(escaped: &EscapedTags, text: &[u16]) -> (Vec<u16>, OffsetCorrections) {
    let mut s = Scanner {
        t: tables(),
        buf: text,
        escaped,
        lexical_state: YYINITIAL,
        current_pos: 0,
        marked_pos: 0,
        start_read: 0,
        at_eof: false,
        eof_done: false,
        yychar: 0,
        input_start: 0,
        cumulative_diff: 0,
        restore_state: YYINITIAL,
        previous_restore_state: YYINITIAL,
        output_char_count: 0,
        eof_return_value: 0,
        input_segment: TextSegment::default(),
        entity_segment: TextSegment::default(),
        output_is_entity: false,
        corrections: OffsetCorrections::default(),
    };
    let mut out = Vec::with_capacity(text.len());
    loop {
        let c = s.read();
        if c == -1 {
            break;
        }
        out.push(c as u16);
    }
    (out, s.corrections)
}

impl Scanner<'_> {
    fn output(&mut self) -> &mut TextSegment {
        if self.output_is_entity {
            &mut self.entity_segment
        } else {
            &mut self.input_segment
        }
    }

    /// read()
    fn read(&mut self) -> i32 {
        if self.output().is_read() {
            if self.at_eof {
                return -1;
            }
            let ch = self.next_char();
            self.output_char_count += 1;
            return ch;
        }
        let ch = self.output().next_char();
        self.output_char_count += 1;
        ch
    }

    fn yylength(&self) -> usize {
        self.marked_pos - self.start_read
    }

    fn yytext(&self) -> Vec<u16> {
        self.buf[self.start_read..self.marked_pos].to_vec()
    }

    fn yybegin(&mut self, state: usize) {
        self.lexical_state = state;
    }

    fn yypushback(&mut self, n: usize) {
        self.marked_pos -= n;
    }

    fn add_off_correct_map(&mut self, off: i64, cumulative_diff: i64) {
        self.corrections.add(off.max(0) as usize, cumulative_diff);
    }

    /// zzDoEOF: the end of input in each lexical state.
    fn do_eof(&mut self) {
        if self.eof_done {
            return;
        }
        self.eof_done = true;
        match self.lexical_state {
            SCRIPT | COMMENT | SCRIPT_COMMENT | STYLE | STYLE_COMMENT | SINGLE_QUOTED_STRING | DOUBLE_QUOTED_STRING
            | END_TAG_TAIL_EXCLUDE | END_TAG_TAIL_SUBSTITUTE | START_TAG_TAIL_EXCLUDE | SERVER_SIDE_INCLUDE
            | START_TAG_TAIL_SUBSTITUTE => {
                // exclude: add (length of input that won't be output)
                self.cumulative_diff += self.yychar - self.input_start;
                // at (already output length)
                self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                self.output().clear();
                self.eof_return_value = -1;
            }
            CHARACTER_REFERENCE_TAIL => {
                // substitute: at end of file, char refs need no semicolon
                let output_len = self.output().len();
                self.cumulative_diff += self.input_segment.len() - output_len;
                self.add_off_correct_map(self.output_char_count + output_len, self.cumulative_diff);
                self.eof_return_value = if self.output().is_read() { -1 } else { self.output().next_char() };
            }
            BANG | CDATA | AMPERSAND | NUMERIC_CHARACTER | END_TAG_TAIL_INCLUDE | START_TAG_TAIL_INCLUDE
            | LEFT_ANGLE_BRACKET | LEFT_ANGLE_BRACKET_SLASH | LEFT_ANGLE_BRACKET_SPACE => {
                // include
                self.output_is_entity = false;
                self.eof_return_value = if self.output().is_read() { -1 } else { self.output().next_char() };
            }
            _ => self.eof_return_value = -1,
        }
    }

    /// A decimal or hexadecimal character reference's code point
    /// (actions 6 and 32): the entity segment holds its chars, or the
    /// reference is output as it was.
    fn character_reference(&mut self, digits: &[u16], radix: u32) -> Option<i32> {
        let code_point = parse_int(digits, radix);
        if code_point <= 0x10FFFF {
            self.output_is_entity = true;
            self.entity_segment.clear();
            if (0xD800..=0xDFFF).contains(&code_point) {
                self.entity_segment.buf.push(REPLACEMENT_CHARACTER);
            } else {
                self.entity_segment.buf.extend(to_chars(code_point));
            }
            self.yybegin(CHARACTER_REFERENCE_TAIL);
            None
        } else {
            self.output_is_entity = false;
            self.yybegin(YYINITIAL);
            Some(self.output().next_char())
        }
    }

    /// The input as it was: the reference is not one (actions 6 and 32).
    fn output_input(&mut self) -> i32 {
        self.output_is_entity = false;
        self.yybegin(YYINITIAL);
        self.output().next_char()
    }

    /// nextChar(): scans the next match and runs its action, until an
    /// action returns a char.
    fn next_char(&mut self) -> i32 {
        let t = self.t;
        let end = self.buf.len();
        loop {
            let mut marked = self.marked_pos;
            self.yychar += (marked - self.start_read) as i64;
            let mut action: i32 = -1;
            let mut current = marked;
            self.current_pos = marked;
            self.start_read = marked;
            let mut state = LEXSTATE[self.lexical_state];
            // the empty match
            if t.attribute[state] & 1 == 1 {
                action = state as i32;
            }
            let input = loop {
                let input;
                if current < end {
                    let (cp, n) = code_point_at(self.buf, current);
                    input = cp;
                    current += n;
                } else if self.at_eof {
                    break YYEOF;
                } else {
                    // a refill finds the end of input
                    self.current_pos = current;
                    break YYEOF;
                }
                let next = t.trans[t.rowmap[state] as usize + cmap(t, input)];
                if next == -1 {
                    break input;
                }
                state = next as usize;
                let attributes = t.attribute[state];
                if attributes & 1 == 1 {
                    action = state as i32;
                    marked = current;
                    if attributes & 8 == 8 {
                        break input;
                    }
                }
            };
            self.marked_pos = marked;
            if input == YYEOF && self.start_read == self.current_pos {
                self.at_eof = true;
                self.do_eof();
                return self.eof_return_value;
            }
            let action = if action < 0 { action } else { t.action[action as usize] };
            if let Some(c) = self.act(action) {
                return c;
            }
        }
    }

    /// The action of a match; a char to return, or none to scan on.
    fn act(&mut self, action: i32) -> Option<i32> {
        let len = self.yylength();
        let len64 = len as i64;
        match action {
            1 | 21 => {
                if len == 1 {
                    return Some(i32::from(self.buf[self.start_read]));
                }
                let text = self.yytext();
                self.output().append(&text);
                return Some(self.output().next_char());
            }
            2 => {
                self.input_start = self.yychar;
                self.input_segment.clear();
                self.input_segment.push('&');
                self.yybegin(AMPERSAND);
            }
            3 => {
                self.input_start = self.yychar;
                self.input_segment.clear();
                self.input_segment.push('<');
                self.yybegin(LEFT_ANGLE_BRACKET);
            }
            4 => {
                self.yypushback(len);
                self.output_is_entity = false;
                self.output().restart();
                self.yybegin(YYINITIAL);
                return Some(self.output().next_char());
            }
            5 => {
                self.input_segment.push('#');
                self.yybegin(NUMERIC_CHARACTER);
            }
            6 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                // 0x10FFFF = 1114111: max 7 decimal chars
                if len <= 7 {
                    return self.character_reference(&text, 10);
                }
                return Some(self.output_input());
            }
            7 => {
                let output_len = self.output().len();
                self.cumulative_diff += self.input_segment.len() + len64 - output_len;
                self.add_off_correct_map(self.output_char_count + output_len, self.cumulative_diff);
                self.yybegin(YYINITIAL);
                return Some(self.output().next_char());
            }
            8 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                self.yybegin(LEFT_ANGLE_BRACKET_SPACE);
            }
            9 => {
                self.input_segment.push('!');
                self.yybegin(BANG);
            }
            10 => {
                self.input_segment.push('/');
                self.yybegin(LEFT_ANGLE_BRACKET_SLASH);
            }
            11 | 12 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                let next = if self.escaped.contains(&text) {
                    START_TAG_TAIL_INCLUDE
                } else if action == 11 {
                    START_TAG_TAIL_SUBSTITUTE
                } else {
                    START_TAG_TAIL_EXCLUDE
                };
                self.yybegin(next);
            }
            13 | 18 => {
                let text = self.yytext();
                self.input_segment.append(&text);
            }
            14 => {
                self.cumulative_diff += self.input_segment.len() + len64;
                self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                self.input_segment.clear();
                self.yybegin(YYINITIAL);
            }
            15 => {}
            16 => {
                self.restore_state = SCRIPT_COMMENT;
                self.yybegin(DOUBLE_QUOTED_STRING);
            }
            17 => {
                self.restore_state = SCRIPT_COMMENT;
                self.yybegin(SINGLE_QUOTED_STRING);
            }
            19 | 20 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                let next = if self.escaped.contains(&text) {
                    END_TAG_TAIL_INCLUDE
                } else if action == 19 {
                    END_TAG_TAIL_SUBSTITUTE
                } else {
                    END_TAG_TAIL_EXCLUDE
                };
                self.yybegin(next);
            }
            22 | 23 => {
                self.previous_restore_state = self.restore_state;
                self.restore_state = SERVER_SIDE_INCLUDE;
                self.yybegin(if action == 22 { DOUBLE_QUOTED_STRING } else { SINGLE_QUOTED_STRING });
            }
            24 => {
                self.yybegin(self.restore_state);
                self.restore_state = self.previous_restore_state;
            }
            25 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                self.output_is_entity = false;
                self.yybegin(YYINITIAL);
                return Some(self.output().next_char());
            }
            26 | 28 => {
                // (previously matched input length) + (this match length) - (substitution length)
                self.cumulative_diff += self.input_segment.len() + len64 - 1;
                // at (already output length) + (substitution length)
                self.add_off_correct_map(self.output_char_count + 1, self.cumulative_diff);
                self.input_segment.clear();
                self.yybegin(YYINITIAL);
                return Some(if action == 26 { BLOCK_LEVEL_END_TAG_REPLACEMENT } else { BLOCK_LEVEL_START_TAG_REPLACEMENT });
            }
            27 => {
                self.cumulative_diff += self.input_segment.len() + len64;
                self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                self.input_segment.clear();
                self.output_is_entity = false;
                self.yybegin(YYINITIAL);
            }
            29 => {
                self.restore_state = STYLE_COMMENT;
                self.yybegin(DOUBLE_QUOTED_STRING);
            }
            30 => {
                self.restore_state = STYLE_COMMENT;
                self.yybegin(SINGLE_QUOTED_STRING);
            }
            31 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                self.entity_segment.clear();
                let ch = entity_value(&text).expect("the scanner matches entity names only");
                self.entity_segment.buf.push(ch);
                self.output_is_entity = true;
                self.yybegin(CHARACTER_REFERENCE_TAIL);
            }
            32 => {
                let text = self.yytext();
                self.input_segment.append(&text);
                // 10FFFF: max 6 hex chars
                if len <= 6 {
                    return self.character_reference(&text[1..], 16);
                }
                return Some(self.output_input());
            }
            33 => {
                // chars between "<!" and "--": not a comment
                if self.input_segment.len() > 2 {
                    let text = self.yytext();
                    self.input_segment.append(&text);
                } else {
                    self.yybegin(COMMENT);
                }
            }
            34 | 37 => {
                self.yybegin(YYINITIAL);
                if self.escaped.br {
                    let text = self.yytext();
                    self.input_segment.append(&text);
                    self.output_is_entity = false;
                    return Some(self.output().next_char());
                }
                self.cumulative_diff += self.input_segment.len() + len64 - 1;
                self.add_off_correct_map(self.output_char_count + 1, self.cumulative_diff);
                self.input_segment.reset();
                return Some(if action == 34 { BR_START_TAG_REPLACEMENT } else { BR_END_TAG_REPLACEMENT });
            }
            35 => {
                self.cumulative_diff += self.yychar - self.input_start + len64;
                self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                self.input_segment.clear();
                self.yybegin(YYINITIAL);
            }
            36 => self.yybegin(SCRIPT),
            38 => {
                self.cumulative_diff += len64;
                self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                self.yybegin(YYINITIAL);
            }
            39 => self.yybegin(self.restore_state),
            40 => self.yybegin(STYLE),
            41 => self.yybegin(SCRIPT_COMMENT),
            42 => self.yybegin(STYLE_COMMENT),
            43 => {
                self.restore_state = COMMENT;
                self.yybegin(SERVER_SIDE_INCLUDE);
            }
            44 => {
                self.restore_state = SCRIPT_COMMENT;
                self.yybegin(SERVER_SIDE_INCLUDE);
            }
            45 => {
                self.restore_state = STYLE_COMMENT;
                self.yybegin(SERVER_SIDE_INCLUDE);
            }
            46 | 47 => {
                let (state, escape) = if action == 46 { (STYLE, self.escaped.style) } else { (SCRIPT, self.escaped.script) };
                self.yybegin(state);
                if escape {
                    let text = self.yytext();
                    self.input_segment.append(&text);
                    self.output_is_entity = false;
                    self.input_start += 1 + len64;
                    return Some(self.output().next_char());
                }
            }
            48 => {
                // chars between "<!" and "[CDATA[": not a CDATA section
                if self.input_segment.len() > 2 {
                    let text = self.yytext();
                    self.input_segment.append(&text);
                } else {
                    self.cumulative_diff += self.input_segment.len() + len64;
                    self.add_off_correct_map(self.output_char_count, self.cumulative_diff);
                    self.input_segment.clear();
                    self.yybegin(CDATA);
                }
            }
            49 | 50 => {
                let (escape, replacement) =
                    if action == 49 { (self.escaped.style, STYLE_REPLACEMENT) } else { (self.escaped.script, SCRIPT_REPLACEMENT) };
                self.input_segment.clear();
                self.yybegin(YYINITIAL);
                // (previously matched input length); the match and its
                // substitution below
                self.cumulative_diff += self.yychar - self.input_start;
                let mut offset_correction_pos = self.output_char_count;
                let return_value;
                if escape {
                    let text = self.yytext();
                    self.input_segment.append(&text);
                    self.output_is_entity = false;
                    return_value = self.output().next_char();
                } else {
                    self.cumulative_diff += len64 - 1;
                    offset_correction_pos += 1;
                    return_value = replacement;
                }
                self.add_off_correct_map(offset_correction_pos, self.cumulative_diff);
                return Some(return_value);
            }
            51..=54 => {
                // paired UTF-16 surrogates as two references: decimal or
                // hex high (51, 52: decimal), decimal or hex low
                let text = self.yytext();
                let high_decimal = action == 51 || action == 52;
                let low_decimal = action == 51 || action == 53;
                let high = if high_decimal { parse_int(&text[1..6], 10) } else { parse_int(&text[2..6], 16) } as u16;
                let low = if low_decimal { parse_int(&text[9..14], 10) } else { parse_int(&text[10..14], 16) } as u16;
                let high_ok = !high_decimal || (0xD800..0xDC00).contains(&high);
                let low_ok = !low_decimal || (0xDC00..0xE000).contains(&low);
                if high_ok && low_ok {
                    self.output_is_entity = true;
                    self.entity_segment.clear();
                    self.entity_segment.buf.push(low);
                    self.cumulative_diff += self.input_segment.len() + len64 - 2;
                    self.add_off_correct_map(self.output_char_count + 2, self.cumulative_diff);
                    self.input_segment.clear();
                    self.yybegin(YYINITIAL);
                    return Some(i32::from(high));
                }
                // consume only '#'
                self.yypushback(text.len() - 1);
                self.input_segment.push('#');
                self.yybegin(NUMERIC_CHARACTER);
            }
            // every lexical state ends in a rule that takes any char, so a
            // match always has an action (zzScanError(ZZ_NO_MATCH) cannot be
            // reached)
            other => unreachable!("no action {other} in the html strip scanner"),
        }
        None
    }
}

/// entityValues: the HTML 4 character entities and the upper-case
/// variants QUOT, COPY, GT, LT, REG and AMP.
fn entity_value(name: &[u16]) -> Option<u16> {
    let name = String::from_utf16_lossy(name);
    let name = match name.as_str() {
        "QUOT" => "quot",
        "COPY" => "copy",
        "GT" => "gt",
        "LT" => "lt",
        "REG" => "reg",
        "AMP" => "amp",
        other => other,
    };
    ENTITIES.iter().find(|(n, _)| *n == name).map(|&(_, v)| v)
}

const ENTITIES: &[(&str, u16)] = &[
    ("AElig", 0x00C6), ("Aacute", 0x00C1), ("Acirc", 0x00C2), ("Agrave", 0x00C0), ("Alpha", 0x0391),
    ("Aring", 0x00C5), ("Atilde", 0x00C3), ("Auml", 0x00C4), ("Beta", 0x0392), ("Ccedil", 0x00C7),
    ("Chi", 0x03A7), ("Dagger", 0x2021), ("Delta", 0x0394), ("ETH", 0x00D0), ("Eacute", 0x00C9),
    ("Ecirc", 0x00CA), ("Egrave", 0x00C8), ("Epsilon", 0x0395), ("Eta", 0x0397), ("Euml", 0x00CB),
    ("Gamma", 0x0393), ("Iacute", 0x00CD), ("Icirc", 0x00CE), ("Igrave", 0x00CC), ("Iota", 0x0399),
    ("Iuml", 0x00CF), ("Kappa", 0x039A), ("Lambda", 0x039B), ("Mu", 0x039C), ("Ntilde", 0x00D1),
    ("Nu", 0x039D), ("OElig", 0x0152), ("Oacute", 0x00D3), ("Ocirc", 0x00D4), ("Ograve", 0x00D2),
    ("Omega", 0x03A9), ("Omicron", 0x039F), ("Oslash", 0x00D8), ("Otilde", 0x00D5), ("Ouml", 0x00D6),
    ("Phi", 0x03A6), ("Pi", 0x03A0), ("Prime", 0x2033), ("Psi", 0x03A8), ("Rho", 0x03A1),
    ("Scaron", 0x0160), ("Sigma", 0x03A3), ("THORN", 0x00DE), ("Tau", 0x03A4), ("Theta", 0x0398),
    ("Uacute", 0x00DA), ("Ucirc", 0x00DB), ("Ugrave", 0x00D9), ("Upsilon", 0x03A5), ("Uuml", 0x00DC),
    ("Xi", 0x039E), ("Yacute", 0x00DD), ("Yuml", 0x0178), ("Zeta", 0x0396), ("aacute", 0x00E1),
    ("acirc", 0x00E2), ("acute", 0x00B4), ("aelig", 0x00E6), ("agrave", 0x00E0), ("alefsym", 0x2135),
    ("alpha", 0x03B1), ("amp", 0x0026), ("and", 0x2227), ("ang", 0x2220), ("apos", 0x0027),
    ("aring", 0x00E5), ("asymp", 0x2248), ("atilde", 0x00E3), ("auml", 0x00E4), ("bdquo", 0x201E),
    ("beta", 0x03B2), ("brvbar", 0x00A6), ("bull", 0x2022), ("cap", 0x2229), ("ccedil", 0x00E7),
    ("cedil", 0x00B8), ("cent", 0x00A2), ("chi", 0x03C7), ("circ", 0x02C6), ("clubs", 0x2663),
    ("cong", 0x2245), ("copy", 0x00A9), ("crarr", 0x21B5), ("cup", 0x222A), ("curren", 0x00A4),
    ("dArr", 0x21D3), ("dagger", 0x2020), ("darr", 0x2193), ("deg", 0x00B0), ("delta", 0x03B4),
    ("diams", 0x2666), ("divide", 0x00F7), ("eacute", 0x00E9), ("ecirc", 0x00EA), ("egrave", 0x00E8),
    ("empty", 0x2205), ("emsp", 0x2003), ("ensp", 0x2002), ("epsilon", 0x03B5), ("equiv", 0x2261),
    ("eta", 0x03B7), ("eth", 0x00F0), ("euml", 0x00EB), ("euro", 0x20AC), ("exist", 0x2203),
    ("fnof", 0x0192), ("forall", 0x2200), ("frac12", 0x00BD), ("frac14", 0x00BC), ("frac34", 0x00BE),
    ("frasl", 0x2044), ("gamma", 0x03B3), ("ge", 0x2265), ("gt", 0x003E), ("hArr", 0x21D4),
    ("harr", 0x2194), ("hearts", 0x2665), ("hellip", 0x2026), ("iacute", 0x00ED), ("icirc", 0x00EE),
    ("iexcl", 0x00A1), ("igrave", 0x00EC), ("image", 0x2111), ("infin", 0x221E), ("int", 0x222B),
    ("iota", 0x03B9), ("iquest", 0x00BF), ("isin", 0x2208), ("iuml", 0x00EF), ("kappa", 0x03BA),
    ("lArr", 0x21D0), ("lambda", 0x03BB), ("lang", 0x2329), ("laquo", 0x00AB), ("larr", 0x2190),
    ("lceil", 0x2308), ("ldquo", 0x201C), ("le", 0x2264), ("lfloor", 0x230A), ("lowast", 0x2217),
    ("loz", 0x25CA), ("lrm", 0x200E), ("lsaquo", 0x2039), ("lsquo", 0x2018), ("lt", 0x003C),
    ("macr", 0x00AF), ("mdash", 0x2014), ("micro", 0x00B5), ("middot", 0x00B7), ("minus", 0x2212),
    ("mu", 0x03BC), ("nabla", 0x2207), ("nbsp", 0x0020), ("ndash", 0x2013), ("ne", 0x2260),
    ("ni", 0x220B), ("not", 0x00AC), ("notin", 0x2209), ("nsub", 0x2284), ("ntilde", 0x00F1),
    ("nu", 0x03BD), ("oacute", 0x00F3), ("ocirc", 0x00F4), ("oelig", 0x0153), ("ograve", 0x00F2),
    ("oline", 0x203E), ("omega", 0x03C9), ("omicron", 0x03BF), ("oplus", 0x2295), ("or", 0x2228),
    ("ordf", 0x00AA), ("ordm", 0x00BA), ("oslash", 0x00F8), ("otilde", 0x00F5), ("otimes", 0x2297),
    ("ouml", 0x00F6), ("para", 0x00B6), ("part", 0x2202), ("permil", 0x2030), ("perp", 0x22A5),
    ("phi", 0x03C6), ("pi", 0x03C0), ("piv", 0x03D6), ("plusmn", 0x00B1), ("pound", 0x00A3),
    ("prime", 0x2032), ("prod", 0x220F), ("prop", 0x221D), ("psi", 0x03C8), ("quot", 0x0022),
    ("rArr", 0x21D2), ("radic", 0x221A), ("rang", 0x232A), ("raquo", 0x00BB), ("rarr", 0x2192),
    ("rceil", 0x2309), ("rdquo", 0x201D), ("real", 0x211C), ("reg", 0x00AE), ("rfloor", 0x230B),
    ("rho", 0x03C1), ("rlm", 0x200F), ("rsaquo", 0x203A), ("rsquo", 0x2019), ("sbquo", 0x201A),
    ("scaron", 0x0161), ("sdot", 0x22C5), ("sect", 0x00A7), ("shy", 0x00AD), ("sigma", 0x03C3),
    ("sigmaf", 0x03C2), ("sim", 0x223C), ("spades", 0x2660), ("sub", 0x2282), ("sube", 0x2286),
    ("sum", 0x2211), ("sup", 0x2283), ("sup1", 0x00B9), ("sup2", 0x00B2), ("sup3", 0x00B3),
    ("supe", 0x2287), ("szlig", 0x00DF), ("tau", 0x03C4), ("there4", 0x2234), ("theta", 0x03B8),
    ("thetasym", 0x03D1), ("thinsp", 0x2009), ("thorn", 0x00FE), ("tilde", 0x02DC), ("times", 0x00D7),
    ("trade", 0x2122), ("uArr", 0x21D1), ("uacute", 0x00FA), ("uarr", 0x2191), ("ucirc", 0x00FB),
    ("ugrave", 0x00F9), ("uml", 0x00A8), ("upsih", 0x03D2), ("upsilon", 0x03C5), ("uuml", 0x00FC),
    ("weierp", 0x2118), ("xi", 0x03BE), ("yacute", 0x00FD), ("yen", 0x00A5), ("yuml", 0x00FF),
    ("zeta", 0x03B6), ("zwj", 0x200D), ("zwnj", 0x200C),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(escaped: &[&str], text: &str) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        String::from_utf16(&html_strip(&EscapedTags::new(escaped.iter().copied()), &units).0).unwrap()
    }

    #[test]
    fn markup_is_stripped() {
        assert_eq!(strip(&["xxx", "yyy"], "<html>test<yyy>foo</yyy></html>"), "\ntest<yyy>foo</yyy>\n");
        assert_eq!(strip(&[], "a <b>bold</b> &amp; &#65;&#x42; &QUOT;x&quot"), "a bold & AB \"x\"");
        assert_eq!(strip(&[], "x<!-- c -->y<script>var a = '<p>';</script>z"), "xy\nz");
        assert_eq!(strip(&[], "a<br/>b"), "a\nb");
        assert_eq!(strip(&["br"], "a<br/>b"), "a<br/>b");
        assert_eq!(strip(&[], "&#55357;&#56832;"), "\u{1F600}");
        // an inline start tag the text ends in is dropped; a '<' no name
        // follows is text
        assert_eq!(strip(&[], "a < b"), "a ");
        assert_eq!(strip(&[], "a <3 b"), "a <3 b");
    }

    #[test]
    fn offsets_point_into_the_markup() {
        let units: Vec<u16> = "<p>ab</p>cd".encode_utf16().collect();
        let (out, corrections) = html_strip(&EscapedTags::default(), &units);
        assert_eq!(String::from_utf16(&out).unwrap(), "\nab\ncd");
        // "ab" is at 1..3 in the output, 3..5 in the input
        assert_eq!(corrections.correct(1), 3);
        assert_eq!(corrections.correct(3), 5);
        assert_eq!(corrections.correct(4), 9);
    }
}
