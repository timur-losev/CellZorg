// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/standard/StandardTokenizerImpl.java
//   lucene/core/src/java/org/apache/lucene/analysis/standard/StandardTokenizer.java
//   lucene/core/src/java/org/apache/lucene/analysis/standard/StandardAnalyzer.java
//   lucene/core/src/java/org/apache/lucene/analysis/CharacterUtils.java (toLowerCase)
//   lucene/core/src/java/org/apache/lucene/analysis/FilteringTokenFilter.java
//   lucene/core/src/java/org/apache/lucene/analysis/StopFilter.java
//   lucene/core/src/java/org/apache/lucene/analysis/ReusableStringReader.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// UAX#29 word-break tokenizer (JFlex DFA) + LowerCaseFilter + StopFilter, as
// StandardAnalyzer chains them.
//
// Contract vs. JVM artifact: the scanner's fixed-size char buffer looks like
// an I/O detail but is CONTRACT — Lucene's skeleton never grows it, so a word
// longer than the buffer (= max token length, default 255 UTF-16 units) is cut
// where the buffer fills, and a surrogate pair is never split across the cut.
// It is therefore emulated exactly, over UTF-16 units, together with the
// read sizes of Lucene's ReusableStringReader. Offsets are UTF-16 units, as
// Lucene stores them. The attribute-source / reuse machinery is a JVM artifact
// and is replaced by plain values.

use crate::standard_tables::{ACTION, ATTRIBUTE, BUFFER_SIZE, CMAP_BLOCKS, CMAP_TOP, ROWMAP, TRANS};

pub const DEFAULT_MAX_TOKEN_LENGTH: usize = 255;
pub const MAX_TOKEN_LENGTH_LIMIT: usize = 1024 * 1024;

const _: () = assert!(BUFFER_SIZE == DEFAULT_MAX_TOKEN_LENGTH);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenType {
    Alphanum,
    Num,
    SoutheastAsian,
    Ideographic,
    Hiragana,
    Katakana,
    Hangul,
    Emoji,
    /// TypeAttribute.DEFAULT_TYPE, the type of every token of tokenizers
    /// that do not set one (KeywordTokenizer, CharTokenizer)
    Word,
    /// SynonymFilter.TYPE_SYNONYM and SynonymGraphFilter.TYPE_SYNONYM: a
    /// synonym filter's output
    Synonym,
    /// ShingleFilter.DEFAULT_TOKEN_TYPE: a shingle of two tokens or more
    Shingle,
    /// FingerprintFilter's output
    Fingerprint,
}

impl TokenType {
    /// StandardTokenizer.TOKEN_TYPES
    pub fn as_str(self) -> &'static str {
        match self {
            TokenType::Alphanum => "<ALPHANUM>",
            TokenType::Num => "<NUM>",
            TokenType::SoutheastAsian => "<SOUTHEAST_ASIAN>",
            TokenType::Ideographic => "<IDEOGRAPHIC>",
            TokenType::Hiragana => "<HIRAGANA>",
            TokenType::Katakana => "<KATAKANA>",
            TokenType::Hangul => "<HANGUL>",
            TokenType::Emoji => "<EMOJI>",
            TokenType::Word => "word",
            TokenType::Synonym => "SYNONYM",
            TokenType::Shingle => "shingle",
            TokenType::Fingerprint => "fingerprint",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub term: String,
    /// UTF-16 code units from the start of the value, as Lucene counts.
    pub start_offset: usize,
    pub end_offset: usize,
    pub position_increment: u32,
    /// PositionLengthAttribute: the positions the token spans (1 but for
    /// a multi-word synonym in a token graph)
    pub position_length: u32,
    pub token_type: TokenType,
    /// KeywordAttribute: marked a keyword (stemmers leave it as is)
    pub keyword: bool,
}

/// ReusableStringReader: a bulk read returns min(requested, remaining)
/// chars, and end-of-stream once nothing is left.
struct StringReader {
    s: Vec<u16>,
    pos: usize,
}

impl StringReader {
    fn read(&mut self, buf: &mut [u16]) -> Option<usize> {
        let left = self.s.len() - self.pos;
        if left == 0 {
            return None;
        }
        let n = left.min(buf.len());
        buf[..n].copy_from_slice(&self.s[self.pos..self.pos + n]);
        self.pos += n;
        Some(n)
    }

    fn read_one(&mut self) -> Option<u16> {
        let c = *self.s.get(self.pos)?;
        self.pos += 1;
        Some(c)
    }
}

fn is_high_surrogate(c: u16) -> bool {
    (0xD800..=0xDBFF).contains(&c)
}

fn is_low_surrogate(c: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&c)
}

/// Character.codePointAt(char[], index, limit)
fn code_point_at(a: &[u16], index: usize, limit: usize) -> u32 {
    let c1 = a[index];
    if is_high_surrogate(c1) && index + 1 < limit {
        let c2 = a[index + 1];
        if is_low_surrogate(c2) {
            return 0x10000 + ((c1 as u32 - 0xD800) << 10) + (c2 as u32 - 0xDC00);
        }
    }
    c1 as u32
}

fn char_count(cp: u32) -> usize {
    if cp >= 0x10000 {
        2
    } else {
        1
    }
}

/// zzCMap: code point -> DFA character class.
fn cmap(input: u32) -> usize {
    let offset = input & 255;
    if offset == input {
        CMAP_BLOCKS[offset as usize] as usize
    } else {
        CMAP_BLOCKS[CMAP_TOP[(input >> 8) as usize] as usize | offset as usize] as usize
    }
}

enum Input {
    Eof,
    Char,
}

/// The JFlex scanner state (StandardTokenizerImpl).
struct Scanner {
    reader: StringReader,
    buffer: Vec<u16>,
    marked_pos: usize,
    current_pos: usize,
    start_read: usize,
    end_read: usize,
    at_eof: bool,
    final_high_surrogate: usize,
    yychar: usize,
}

impl Scanner {
    /// zzRefill; true = no new input (end of stream, or a full buffer).
    fn refill(&mut self) -> bool {
        if self.start_read > 0 {
            self.end_read += self.final_high_surrogate;
            self.final_high_surrogate = 0;
            self.buffer.copy_within(self.start_read..self.end_read, 0);
            self.end_read -= self.start_read;
            self.current_pos -= self.start_read;
            self.marked_pos -= self.start_read;
            self.start_read = 0;
        }
        let requested = self.buffer.len() - self.end_read - self.final_high_surrogate;
        if requested == 0 {
            return true;
        }
        let at = self.end_read;
        let Some(num_read) = self.reader.read(&mut self.buffer[at..at + requested]) else {
            return true;
        };
        self.end_read += num_read;
        if is_high_surrogate(self.buffer[self.end_read - 1]) {
            if num_read == requested {
                // too few chars requested to hold the whole code point
                self.end_read -= 1;
                self.final_high_surrogate = 1;
                if num_read == 1 {
                    return true;
                }
            } else {
                match self.reader.read_one() {
                    None => return true,
                    Some(c) => {
                        self.buffer[self.end_read] = c;
                        self.end_read += 1;
                    }
                }
            }
        }
        false
    }

    fn yylength(&self) -> usize {
        self.marked_pos - self.start_read
    }

    /// getNextToken; None = YYEOF.
    fn next_token(&mut self) -> Option<TokenType> {
        loop {
            let mut marked_pos_l = self.marked_pos;
            self.yychar += marked_pos_l - self.start_read;
            let mut action: i32 = -1;
            let mut current_pos_l = marked_pos_l;
            self.current_pos = marked_pos_l;
            self.start_read = marked_pos_l;
            let mut state = 0usize; // ZZ_LEXSTATE[YYINITIAL]
            if ATTRIBUTE[state] & 1 == 1 {
                action = state as i32;
            }
            let mut end_read_l = self.end_read;
            let input = loop {
                let cp;
                if current_pos_l < end_read_l {
                    cp = code_point_at(&self.buffer, current_pos_l, end_read_l);
                    current_pos_l += char_count(cp);
                } else if self.at_eof {
                    break Input::Eof;
                } else {
                    self.current_pos = current_pos_l;
                    self.marked_pos = marked_pos_l;
                    let eof = self.refill();
                    current_pos_l = self.current_pos;
                    marked_pos_l = self.marked_pos;
                    end_read_l = self.end_read;
                    if eof {
                        break Input::Eof;
                    }
                    cp = code_point_at(&self.buffer, current_pos_l, end_read_l);
                    current_pos_l += char_count(cp);
                }
                let next = TRANS[ROWMAP[state] as usize + cmap(cp)];
                if next == -1 {
                    break Input::Char;
                }
                state = next as usize;
                let attributes = ATTRIBUTE[state];
                if attributes & 1 == 1 {
                    action = state as i32;
                    marked_pos_l = current_pos_l;
                    if attributes & 8 == 8 {
                        break Input::Char;
                    }
                }
            };
            self.marked_pos = marked_pos_l;
            if matches!(input, Input::Eof) && self.start_read == self.current_pos {
                self.at_eof = true;
                return None;
            }
            match if action < 0 { action } else { ACTION[action as usize] as i32 } {
                1 => {} // not numeric, word, ideographic, hiragana, emoji or SE Asian: skip
                2 => return Some(TokenType::Num),
                3 => return Some(TokenType::Alphanum),
                4 => return Some(TokenType::Emoji),
                5 => return Some(TokenType::SoutheastAsian),
                6 => return Some(TokenType::Hangul),
                7 => return Some(TokenType::Ideographic),
                8 => return Some(TokenType::Katakana),
                9 => return Some(TokenType::Hiragana),
                // zzScanError(ZZ_NO_MATCH): the grammar has a catch-all rule
                _ => unreachable!("Error: could not match input"),
            }
        }
    }
}

/// StandardTokenizer over one field value.
pub struct StandardTokenizer {
    scanner: Scanner,
    max_token_length: usize,
    skipped_positions: u32,
}

impl StandardTokenizer {
    /// `max_token_length` must lie in 1..=MAX_TOKEN_LENGTH_LIMIT (Lucene's
    /// setMaxTokenLength check); it is also the scanner's buffer size.
    pub fn new(text: &str, max_token_length: usize) -> Result<Self, String> {
        if max_token_length < 1 {
            return Err("maxTokenLength must be greater than zero".into());
        }
        if max_token_length > MAX_TOKEN_LENGTH_LIMIT {
            return Err(format!("maxTokenLength may not exceed {MAX_TOKEN_LENGTH_LIMIT}"));
        }
        Ok(StandardTokenizer {
            scanner: Scanner {
                reader: StringReader { s: text.encode_utf16().collect(), pos: 0 },
                buffer: vec![0; max_token_length],
                marked_pos: 0,
                current_pos: 0,
                start_read: 0,
                end_read: 0,
                at_eof: false,
                final_high_surrogate: 0,
                yychar: 0,
            },
            max_token_length,
            skipped_positions: 0,
        })
    }

    /// incrementToken
    pub fn next_token(&mut self) -> Option<Token> {
        self.skipped_positions = 0;
        loop {
            let token_type = self.scanner.next_token()?;
            let s = &self.scanner;
            if s.yylength() <= self.max_token_length {
                let text = &s.buffer[s.start_read..s.marked_pos];
                let start = s.yychar;
                return Some(Token {
                    term: String::from_utf16_lossy(text),
                    start_offset: start,
                    end_offset: start + text.len(),
                    position_increment: self.skipped_positions + 1,
                    position_length: 1,
                    token_type,
                    keyword: false,
                });
            }
            // a too-long term is skipped but still consumes a position
            self.skipped_positions += 1;
        }
    }

    /// end(): (final offset, final position increment).
    pub fn end(&self) -> (usize, u32) {
        (self.scanner.yychar + self.scanner.yylength(), self.skipped_positions)
    }
}

/// Character.toLowerCase(int): the simple (1:1) Unicode lowercase mapping
/// of the JDK Elasticsearch runs on (Rust's char::to_lowercase is the full
/// mapping, of Rust's Unicode version).
pub fn java_to_lower(c: char) -> char {
    java_case(crate::java_char_tables::LOWER, c)
}

/// Character.toUpperCase(int): the simple (1:1) Unicode uppercase mapping
/// of the JDK Elasticsearch runs on (U+00DF stays itself, U+1F80 maps to
/// U+1F88, where the full mapping gives several chars).
pub fn java_to_upper(c: char) -> char {
    java_case(crate::java_char_tables::UPPER, c)
}

fn java_case(table: &[(u32, u32)], c: char) -> char {
    match table.binary_search_by_key(&(c as u32), |&(cp, _)| cp) {
        Ok(i) => char::from_u32(table[i].1).expect("the JDK maps a code point to a code point"),
        Err(_) => c,
    }
}

/// The result of running an analyzer over one value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analyzed {
    pub tokens: Vec<Token>,
    /// offset reported by end() (UTF-16 units)
    pub final_offset: usize,
    /// position increment reported by end()
    pub final_position_increment: u32,
}

/// StandardAnalyzer: StandardTokenizer -> LowerCaseFilter -> StopFilter
/// (`is_stopword` sees the lowercased term; Elasticsearch's default
/// `standard` analyzer has no stop words).
pub fn standard_analyze(
    text: &str,
    max_token_length: usize,
    is_stopword: &dyn Fn(&str) -> bool,
) -> Result<Analyzed, String> {
    let mut tokenizer = StandardTokenizer::new(text, max_token_length)?;
    let mut tokens = Vec::new();
    let mut skipped = 0u32;
    while let Some(mut t) = tokenizer.next_token() {
        t.term = t.term.chars().map(java_to_lower).collect();
        if is_stopword(&t.term) {
            skipped += t.position_increment;
            continue;
        }
        t.position_increment += skipped;
        skipped = 0;
        tokens.push(t);
    }
    let (final_offset, tok_inc) = tokenizer.end();
    Ok(Analyzed { tokens, final_offset, final_position_increment: tok_inc + skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(s: &str) -> Vec<(String, &'static str)> {
        standard_analyze(s, DEFAULT_MAX_TOKEN_LENGTH, &|_| false)
            .unwrap()
            .tokens
            .into_iter()
            .map(|t| (t.term, t.token_type.as_str()))
            .collect()
    }

    #[test]
    fn action_table_matches_types() {
        for (action, name) in crate::standard_tables::ACTION_TYPES {
            let ty = match name {
                &"NUMERIC" => "<NUM>",
                &"WORD" => "<ALPHANUM>",
                &"EMOJI" => "<EMOJI>",
                &"SOUTH_EAST_ASIAN" => "<SOUTHEAST_ASIAN>",
                &"HANGUL" => "<HANGUL>",
                &"IDEOGRAPHIC" => "<IDEOGRAPHIC>",
                &"KATAKANA" => "<KATAKANA>",
                &"HIRAGANA" => "<HIRAGANA>",
                other => panic!("unknown action type {other}"),
            };
            let got = match action {
                2 => TokenType::Num,
                3 => TokenType::Alphanum,
                4 => TokenType::Emoji,
                5 => TokenType::SoutheastAsian,
                6 => TokenType::Hangul,
                7 => TokenType::Ideographic,
                8 => TokenType::Katakana,
                9 => TokenType::Hiragana,
                _ => panic!("unexpected action {action}"),
            };
            assert_eq!(got.as_str(), ty);
        }
    }

    #[test]
    fn word_break_basics() {
        let v = |xs: &[(&str, &'static str)]| xs.iter().map(|(a, b)| (a.to_string(), *b)).collect::<Vec<_>>();
        assert_eq!(
            terms("The Quick-Brown fox's e-mail: 3.14, 1,000 U.S.A. foo_bar"),
            v(&[
                ("the", "<ALPHANUM>"),
                ("quick", "<ALPHANUM>"),
                ("brown", "<ALPHANUM>"),
                ("fox's", "<ALPHANUM>"),
                ("e", "<ALPHANUM>"),
                ("mail", "<ALPHANUM>"),
                ("3.14", "<NUM>"),
                ("1,000", "<NUM>"),
                ("u.s.a", "<ALPHANUM>"),
                ("foo_bar", "<ALPHANUM>"),
            ])
        );
        assert_eq!(terms("İstanbul ÉCOLE"), v(&[("istanbul", "<ALPHANUM>"), ("école", "<ALPHANUM>")]));
    }

    #[test]
    fn long_words_are_cut_at_the_buffer() {
        let a = standard_analyze(&"a".repeat(600), 255, &|_| false).unwrap();
        let lens: Vec<usize> = a.tokens.iter().map(|t| t.term.len()).collect();
        assert_eq!(lens, vec![255, 255, 90]);
        assert_eq!(a.tokens[1].start_offset, 255);
        assert_eq!(a.final_offset, 600);
        // a surrogate pair never straddles the cut
        let s = format!("{}\u{10400}x", "a".repeat(254));
        let a = standard_analyze(&s, 255, &|_| false).unwrap();
        let lens: Vec<usize> = a.tokens.iter().map(|t| t.end_offset - t.start_offset).collect();
        assert_eq!(lens, vec![254, 3]);
    }

    #[test]
    fn stopwords_shift_positions() {
        let a = standard_analyze("the fox and the hound", 255, &|t| t == "the" || t == "and").unwrap();
        let p: Vec<(String, u32)> = a.tokens.into_iter().map(|t| (t.term, t.position_increment)).collect();
        assert_eq!(p, vec![("fox".into(), 2), ("hound".into(), 3)]);
        let a = standard_analyze("fox the", 255, &|t| t == "the").unwrap();
        assert_eq!(a.final_position_increment, 1);
    }
}
