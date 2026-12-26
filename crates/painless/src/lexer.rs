// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/:
//   antlr/PainlessLexer.g4 (the token rules and the AFTER_DOT mode)
//   java/org/elasticsearch/painless/antlr/EnhancedPainlessLexer.java
//     (isSlashRegex, recover: the unexpected character message)
//
// The Painless lexer. ANTLR picks the longest match among the rules of
// the current mode, the first rule on a tie; the rules are few enough to
// be matched by hand in that order. JVM artifact: the generated DFA
// tables, replaced by direct matching.

use crate::error::{CompileError, Located};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum T {
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Lp,
    Rp,
    Dollar,
    Dot,
    NsDot,
    Comma,
    Semicolon,
    If,
    In,
    Else,
    While,
    Do,
    For,
    Continue,
    Break,
    Return,
    New,
    Try,
    Catch,
    Throw,
    This,
    Instanceof,
    BoolNot,
    BwNot,
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Lsh,
    Rsh,
    Ush,
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
    Eqr,
    Ne,
    Ner,
    BwAnd,
    Xor,
    BwOr,
    BoolAnd,
    BoolOr,
    Cond,
    Colon,
    Elvis,
    Ref,
    Arrow,
    Find,
    Match,
    Incr,
    Decr,
    Assign,
    AAdd,
    ASub,
    AMul,
    ADiv,
    ARem,
    AAnd,
    AXor,
    AOr,
    ALsh,
    ARsh,
    AUsh,
    Octal,
    Hex,
    Integer,
    Decimal,
    Str,
    Regex,
    True,
    False,
    Null,
    Primitive,
    Def,
    Id,
    DotInteger,
    DotId,
    Eof,
}

/// A token: its kind and the byte range of its text in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub t: T,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn text<'s>(&self, source: &'s str) -> &'s str {
        &source[self.start..self.end]
    }
}

/// The fixed-text tokens of the default mode, longest first within a
/// shared prefix (the longest match wins).
const SYMBOLS: &[(&str, T)] = &[
    (">>>=", T::AUsh),
    ("===", T::Eqr),
    ("!==", T::Ner),
    ("==~", T::Match),
    (">>>", T::Ush),
    ("<<=", T::ALsh),
    (">>=", T::ARsh),
    ("?.", T::NsDot),
    ("<<", T::Lsh),
    (">>", T::Rsh),
    ("<=", T::Lte),
    (">=", T::Gte),
    ("==", T::Eq),
    ("!=", T::Ne),
    ("&&", T::BoolAnd),
    ("||", T::BoolOr),
    ("?:", T::Elvis),
    ("::", T::Ref),
    ("->", T::Arrow),
    ("=~", T::Find),
    ("++", T::Incr),
    ("--", T::Decr),
    ("+=", T::AAdd),
    ("-=", T::ASub),
    ("*=", T::AMul),
    ("/=", T::ADiv),
    ("%=", T::ARem),
    ("&=", T::AAnd),
    ("^=", T::AXor),
    ("|=", T::AOr),
    ("{", T::LBrack),
    ("}", T::RBrack),
    ("[", T::LBrace),
    ("]", T::RBrace),
    ("(", T::Lp),
    (")", T::Rp),
    ("$", T::Dollar),
    (".", T::Dot),
    (",", T::Comma),
    (";", T::Semicolon),
    ("!", T::BoolNot),
    ("~", T::BwNot),
    ("*", T::Mul),
    ("/", T::Div),
    ("%", T::Rem),
    ("+", T::Add),
    ("-", T::Sub),
    ("<", T::Lt),
    (">", T::Gt),
    ("&", T::BwAnd),
    ("^", T::Xor),
    ("|", T::BwOr),
    ("?", T::Cond),
    (":", T::Colon),
    ("=", T::Assign),
];

/// Keywords, matched by their rules before ID on a tie of length.
const KEYWORDS: &[(&str, T)] = &[
    ("if", T::If),
    ("in", T::In),
    ("else", T::Else),
    ("while", T::While),
    ("do", T::Do),
    ("for", T::For),
    ("continue", T::Continue),
    ("break", T::Break),
    ("return", T::Return),
    ("new", T::New),
    ("try", T::Try),
    ("catch", T::Catch),
    ("throw", T::Throw),
    ("this", T::This),
    ("instanceof", T::Instanceof),
    ("true", T::True),
    ("false", T::False),
    ("null", T::Null),
    ("boolean", T::Primitive),
    ("byte", T::Primitive),
    ("short", T::Primitive),
    ("char", T::Primitive),
    ("int", T::Primitive),
    ("long", T::Primitive),
    ("float", T::Primitive),
    ("double", T::Primitive),
    ("def", T::Def),
];

fn is_id_start(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphabetic()
}

fn is_id_part(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

/// The whole source as tokens, ending with EOF.
pub fn lex(source: &str) -> Result<Vec<Token>, CompileError> {
    let b = source.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let mut after_dot = false;
    while i < b.len() {
        if after_dot {
            // mode AFTER_DOT: DOTINTEGER and DOTID only (no whitespace)
            after_dot = false;
            if b[i].is_ascii_digit() {
                let end = if b[i] == b'0' { i + 1 } else { digits(b, i) };
                out.push(Token { t: T::DotInteger, start: i, end });
                i = end;
                continue;
            }
            if is_id_start(b[i]) {
                let mut end = i + 1;
                while end < b.len() && is_id_part(b[end]) {
                    end += 1;
                }
                out.push(Token { t: T::DotId, start: i, end });
                i = end;
                continue;
            }
            return Err(unexpected_character(source, i));
        }
        let c = b[i];
        // WS
        if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
            continue;
        }
        // COMMENT: a line comment needs its line end; a block comment its close
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            if let Some(n) = b[i + 2..].iter().position(|&x| x == b'\n' || x == b'\r') {
                i = i + 2 + n + 1;
                continue;
            }
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            if let Some(n) = find(&b[i + 2..], b"*/") {
                i = i + 2 + n + 2;
                continue;
            }
        }
        // numbers
        if c.is_ascii_digit() {
            let (t, end) = number(b, i);
            out.push(Token { t, start: i, end });
            i = end;
            continue;
        }
        // STRING
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            let mut closed = None;
            while j < b.len() {
                if b[j] == b'\\' {
                    if b.get(j + 1) == Some(&c) || b.get(j + 1) == Some(&b'\\') {
                        j += 2;
                        continue;
                    }
                    // matching fails on the character the backslash escapes
                    if j + 1 < b.len() {
                        j += 1;
                    }
                    break;
                }
                if b[j] == c {
                    closed = Some(j + 1);
                    break;
                }
                j += 1;
            }
            let Some(end) = closed else {
                return Err(unexpected_string(source, i, j));
            };
            out.push(Token { t: T::Str, start: i, end });
            i = end;
            continue;
        }
        // identifiers and keywords
        if is_id_start(c) {
            let mut end = i + 1;
            while end < b.len() && is_id_part(b[end]) {
                end += 1;
            }
            let word = &source[i..end];
            let t = KEYWORDS.iter().find(|(k, _)| *k == word).map_or(T::Id, |(_, t)| *t);
            out.push(Token { t, start: i, end });
            i = end;
            continue;
        }
        // REGEX, when a slash starts one (EnhancedPainlessLexer.isSlashRegex)
        if c == b'/' && slash_is_regex(out.last()) {
            if let Some(end) = regex(b, i) {
                out.push(Token { t: T::Regex, start: i, end });
                i = end;
                continue;
            }
        }
        let Some(&(text, t)) = SYMBOLS.iter().find(|(s, t)| {
            b[i..].starts_with(s.as_bytes())
                // DIV and ADIV only where a slash does not start a regex
                && (!matches!(t, T::Div | T::ADiv) || !slash_is_regex(out.last()))
        }) else {
            return Err(unexpected_character(source, i));
        };
        out.push(Token { t, start: i, end: i + text.len() });
        i += text.len();
        if matches!(t, T::Dot | T::NsDot) {
            after_dot = true;
        }
    }
    out.push(Token { t: T::Eof, start: b.len(), end: b.len() });
    Ok(out)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn digits(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    i
}

/// OCTAL, HEX, INTEGER or DECIMAL: the longest of them, OCTAL then HEX
/// then INTEGER then DECIMAL on a tie.
fn number(b: &[u8], i: usize) -> (T, usize) {
    let suffix = |end: usize, set: &[u8]| if end < b.len() && set.contains(&b[end]) { end + 1 } else { end };
    let mut best = (T::Integer, 0usize);
    let mut take = |t: T, end: usize| {
        if end > best.1 {
            best = (t, end);
        }
    };
    // OCTAL: '0' [0-7]+ [lL]?
    if b[i] == b'0' {
        let mut j = i + 1;
        while j < b.len() && (b'0'..=b'7').contains(&b[j]) {
            j += 1;
        }
        if j > i + 1 {
            take(T::Octal, suffix(j, b"lL"));
        }
        // HEX: '0' [xX] [0-9a-fA-F]+ [lL]?
        if matches!(b.get(i + 1), Some(b'x' | b'X')) {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j > i + 2 {
                take(T::Hex, suffix(j, b"lL"));
            }
        }
    }
    // INTEGER: ( '0' | [1-9] [0-9]* ) [lLfFdD]?
    let int_end = if b[i] == b'0' { i + 1 } else { digits(b, i) };
    take(T::Integer, suffix(int_end, b"lLfFdD"));
    // DECIMAL: ( '0' | [1-9] [0-9]* ) (DOT [0-9]+)? ( [eE] [+\-]? [0-9]+ )? [fFdD]?
    let mut j = int_end;
    if j < b.len() && b[j] == b'.' && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
        j = digits(b, j + 1);
    }
    if j < b.len() && matches!(b[j], b'e' | b'E') {
        let mut k = j + 1;
        if k < b.len() && matches!(b[k], b'+' | b'-') {
            k += 1;
        }
        if k < b.len() && b[k].is_ascii_digit() {
            j = digits(b, k);
        }
    }
    take(T::Decimal, suffix(j, b"fFdD"));
    best
}

/// REGEX: '/' ( '\\' ~'\n' | ~('/' | '\n') )+? '/' [cilmsUux]*
fn regex(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    let mut chars = 0;
    while j < b.len() {
        match b[j] {
            b'\n' => return None,
            b'\\' if j + 1 < b.len() && b[j + 1] != b'\n' => {
                j += 2;
                chars += 1;
            }
            b'/' if chars > 0 => {
                let mut end = j + 1;
                while end < b.len() && b"cilmsUux".contains(&b[end]) {
                    end += 1;
                }
                return Some(end);
            }
            b'/' => return None,
            _ => {
                j += 1;
                chars += 1;
            }
        }
    }
    None
}

/// EnhancedPainlessLexer.isSlashRegex: a slash after these tokens divides
fn slash_is_regex(last: Option<&Token>) -> bool {
    match last {
        None => true,
        Some(t) => !matches!(
            t.t,
            T::RBrace | T::Rp | T::Octal | T::Hex | T::Integer | T::Decimal | T::Id | T::DotInteger | T::DotId
        ),
    }
}

/// EnhancedPainlessLexer.recover: ANTLR's text of the characters it could
/// not match (one here)
fn unexpected_character(source: &str, at: usize) -> CompileError {
    let ch = source[at..].chars().next().unwrap_or(' ');
    CompileError::at(at, "illegal_argument_exception", format!("unexpected character [{}].", display(&ch.to_string())))
}

/// An unterminated or badly escaped string: the characters from its quote
/// to where matching failed, with the escape hint when that ends in a
/// backslash and a character
fn unexpected_string(source: &str, start: usize, failed: usize) -> CompileError {
    let end = (failed + 1).min(source.len());
    let end = (end..=source.len()).find(|&e| source.is_char_boundary(e)).unwrap_or(source.len());
    let text = &source[start..end];
    let first = text.chars().next().unwrap_or('"');
    let mut message = format!("unexpected character [{}].", display(text));
    let tb = text.as_bytes();
    if tb.len() >= 2 && tb[tb.len() - 2] == b'\\' {
        message.push_str(&format!(" The only valid escape sequences in strings starting with [{first}] are [\\\\] and [\\{first}]."));
    }
    CompileError::at(start, "illegal_argument_exception", message)
}

/// Lexer.getErrorDisplay: \n, \r and \t escaped
pub fn display(text: &str) -> String {
    text.replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

impl Located for Token {
    fn offset(&self) -> usize {
        self.start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<T> {
        lex(s).expect("lexes").into_iter().map(|t| t.t).collect()
    }

    #[test]
    fn numbers_take_the_longest_rule() {
        assert_eq!(kinds("1.5f 0x1F 017 1d 1e5"), vec![T::Decimal, T::Hex, T::Octal, T::Integer, T::Decimal, T::Eof]);
        assert_eq!(kinds("x.0"), vec![T::Id, T::Dot, T::DotInteger, T::Eof]);
    }

    #[test]
    fn a_slash_divides_after_an_operand() {
        assert_eq!(kinds("a / b"), vec![T::Id, T::Div, T::Id, T::Eof]);
        assert_eq!(kinds("x =~ /ab+/i"), vec![T::Id, T::Find, T::Regex, T::Eof]);
    }

    #[test]
    fn keywords_and_symbols() {
        assert_eq!(kinds("double x = a ?: b?.c"), vec![T::Primitive, T::Id, T::Assign, T::Id, T::Elvis, T::Id, T::NsDot, T::DotId, T::Eof]);
        assert_eq!(kinds("a === b >>>= 1"), vec![T::Id, T::Eqr, T::Id, T::AUsh, T::Integer, T::Eof]);
    }

    #[test]
    fn strings_and_comments() {
        assert_eq!(kinds("'a\\'b' /* c */ \"d\" // e\n"), vec![T::Str, T::Str, T::Eof]);
        assert!(lex("'a\\x'").is_err());
        assert!(lex("a. b").is_err());
    }
}
