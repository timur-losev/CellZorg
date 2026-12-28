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
//
// The scanner skeleton (buffer, refill, longest-match loop) is jflex.rs's,
// shared with the classic and UAX29URLEmail tokenizers; the actions are here.

use std::sync::OnceLock;

use crate::jflex::{Scanner, Skeleton, Tables};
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
    /// ClassicTokenizer's types beyond StandardTokenizer's
    Apostrophe,
    Acronym,
    Company,
    Host,
    Cj,
    /// ClassicTokenizer's and UAX29URLEmailTokenizer's
    Email,
    /// UAX29URLEmailTokenizer's
    Url,
    /// CJKBigramFilter.DOUBLE_TYPE: a bigram
    Double,
    /// CJKBigramFilter.SINGLE_TYPE: a unigram it outputs
    Single,
    /// CommonGramsFilter.GRAM_TYPE
    Gram,
    /// MinHashFilter.MIN_HASH_TYPE
    MinHash,
    /// TypeAttribute.setType with a type a filter outside Lucene names
    Named(&'static str),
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
            TokenType::Apostrophe => "<APOSTROPHE>",
            TokenType::Acronym => "<ACRONYM>",
            TokenType::Company => "<COMPANY>",
            TokenType::Host => "<HOST>",
            TokenType::Cj => "<CJ>",
            TokenType::Email => "<EMAIL>",
            TokenType::Url => "<URL>",
            TokenType::Double => "<DOUBLE>",
            TokenType::Single => "<SINGLE>",
            TokenType::Gram => "gram",
            TokenType::MinHash => "MIN_HASH",
            TokenType::Named(name) => name,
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
    /// PayloadAttribute: the bytes a filter attached (None: none)
    pub payload: Option<Vec<u8>>,
    /// the attributes of a morphological tokenizer's token (None: none)
    pub morph: Option<std::sync::Arc<crate::morph::MorphAttributes>>,
}

/// The scanner's tables, as the shared JFlex skeleton reads them.
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        fn ints<T: Copy + Into<i32>>(a: &[T]) -> Vec<i32> {
            a.iter().map(|&v| v.into()).collect()
        }
        Tables {
            cmap_top: ints(&CMAP_TOP),
            cmap_blocks: ints(&CMAP_BLOCKS),
            action: ints(&ACTION),
            rowmap: ints(&ROWMAP),
            trans: ints(&TRANS),
            attribute: ints(&ATTRIBUTE),
        }
    })
}

/// StandardTokenizer over one field value.
pub struct StandardTokenizer {
    scanner: Scanner<'static>,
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
            scanner: Scanner::new(tables(), Skeleton::Fixed, text.encode_utf16().collect(), max_token_length),
            max_token_length,
            skipped_positions: 0,
        })
    }

    /// incrementToken
    pub fn next_token(&mut self) -> Option<Token> {
        self.skipped_positions = 0;
        loop {
            let token_type = match self.scanner.next_action(0)? {
                // not numeric, word, ideographic, hiragana, emoji or SE
                // Asian: skipped
                1 => continue,
                2 => TokenType::Num,
                3 => TokenType::Alphanum,
                4 => TokenType::Emoji,
                5 => TokenType::SoutheastAsian,
                6 => TokenType::Hangul,
                7 => TokenType::Ideographic,
                8 => TokenType::Katakana,
                9 => TokenType::Hiragana,
                // zzScanError(ZZ_NO_MATCH): the grammar has a catch-all rule
                _ => unreachable!("Error: could not match input"),
            };
            let s = &self.scanner;
            if s.yylength() <= self.max_token_length {
                let text = s.text();
                let start = s.yychar;
                return Some(Token {
                    term: String::from_utf16_lossy(text),
                    start_offset: start,
                    end_offset: start + text.len(),
                    position_increment: self.skipped_positions + 1,
                    position_length: 1,
                    token_type,
                    keyword: false,
                    payload: None,
                    morph: None,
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
    /// the attributes the stream holds once its incrementToken returns
    /// false, when they are not its last token's (None): a
    /// FilteringTokenFilter's last rejected token, which a filter reading
    /// past the end of its input observes
    pub exhausted: Option<Box<Token>>,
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
    Ok(Analyzed { tokens, final_offset, final_position_increment: tok_inc + skipped, exhausted: None })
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
