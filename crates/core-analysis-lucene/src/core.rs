// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/util/CharTokenizer.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/core/{KeywordTokenizer,
//     WhitespaceTokenizer, LetterTokenizer, KeywordAnalyzer, WhitespaceAnalyzer,
//     SimpleAnalyzer, StopAnalyzer}.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/en/EnglishAnalyzer.java
//     (ENGLISH_STOP_WORDS_SET)
//   lucene/core/src/java/org/apache/lucene/analysis/CharacterUtils.java (fill)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The analyzers Elasticsearch pre-builds besides `standard`
// (PreBuiltAnalyzers): keyword, whitespace, simple and stop.
//
// CharTokenizer reads its input in 4096-char blocks (CharacterUtils.fill
// keeps a block's trailing high surrogate for the next one), so a surrogate
// pair is never split and the blocks are not observable: they are a JVM
// artifact (buffer reuse) and the port walks the value's code points. What
// is observable is kept: a token ends once it holds maxTokenLen (255) UTF-16
// units or more - a supplementary char may take it to 256 - and the rest of
// the run starts the next token; offsets count UTF-16 units; end() reports
// the value's length.

use crate::java_char_tables::{CATEGORY_FIELDS, GENERAL_CATEGORY, LETTER, SCRIPTS, SCRIPT_NAMES, WHITESPACE};
use crate::standard::{java_to_lower, Analyzed, Token, TokenType, DEFAULT_MAX_TOKEN_LENGTH};

/// EnglishAnalyzer.ENGLISH_STOP_WORDS_SET (StopAnalyzer's set in
/// PreBuiltAnalyzers.STOP and the `_english_` stop words of Elasticsearch).
pub const ENGLISH_STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "if", "in", "into", "is", "it", "no", "not", "of",
    "on", "or", "such", "that", "the", "their", "then", "there", "these", "they", "this", "to", "was", "will", "with",
];

fn in_ranges(table: &[(u32, u32)], cp: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Character.isLetter(int)
pub fn java_is_letter(c: char) -> bool {
    in_ranges(LETTER, c as u32)
}

/// Character.isWhitespace(int)
pub fn java_is_whitespace(c: char) -> bool {
    in_ranges(WHITESPACE, c as u32)
}

/// Character.getType(int): the general category of a code point.
pub fn java_general_category(cp: u32) -> u8 {
    let i = GENERAL_CATEGORY.partition_point(|&(_, hi, _)| hi < cp);
    match GENERAL_CATEGORY.get(i) {
        Some(&(lo, _, t)) if lo <= cp => t,
        _ => 0, // UNASSIGNED
    }
}

/// The first code point of the general category range a code point is in
/// (the code point itself when it is unassigned).
pub fn java_general_category_range_start(cp: u32) -> u32 {
    let i = GENERAL_CATEGORY.partition_point(|&(_, hi, _)| hi < cp);
    match GENERAL_CATEGORY.get(i) {
        Some(&(lo, _, _)) if lo <= cp => lo,
        _ => cp,
    }
}

/// Character.UnicodeScript.of(int): the name of a code point's script
/// (UNKNOWN past the tables, which cover every code point).
pub fn java_unicode_script(cp: u32) -> &'static str {
    let i = SCRIPTS.partition_point(|&(_, hi, _)| hi < cp);
    match SCRIPTS.get(i) {
        Some(&(lo, _, ordinal)) if lo <= cp => SCRIPT_NAMES[ordinal as usize],
        _ => "UNKNOWN",
    }
}

/// Character.isDigit(int): DECIMAL_DIGIT_NUMBER
pub fn java_is_digit(c: char) -> bool {
    java_general_category(c as u32) == JAVA_DECIMAL_DIGIT_NUMBER
}

/// Character.DECIMAL_DIGIT_NUMBER
pub const JAVA_DECIMAL_DIGIT_NUMBER: u8 = 9;

/// java.lang.Character's public static byte fields but the DIRECTIONALITY_
/// ones - the general category constants - with their values, in the
/// order Class.getFields gives them.
pub fn java_category_constants() -> &'static [(&'static str, u8)] {
    CATEGORY_FIELDS
}

/// CharTokenizer: maximal runs of token chars, cut at `max_token_len`.
pub fn char_tokenize(text: &str, max_token_len: usize, is_token_char: impl Fn(char) -> bool) -> (Vec<Token>, usize) {
    let mut tokens = Vec::new();
    let mut term = String::new();
    let mut length = 0usize; // UTF-16 units in `term`
    let mut start = 0usize;
    let mut offset = 0usize; // UTF-16 offset of the current char
    for c in text.chars() {
        let units = c.len_utf16();
        if is_token_char(c) {
            if length == 0 {
                start = offset;
            }
            term.push(c);
            length += units;
            if length >= max_token_len {
                tokens.push(word(std::mem::take(&mut term), start, start + length));
                length = 0;
            }
        } else if length > 0 {
            tokens.push(word(std::mem::take(&mut term), start, start + length));
            length = 0;
        }
        offset += units;
    }
    if length > 0 {
        tokens.push(word(term, start, start + length));
    }
    (tokens, offset)
}

fn word(term: String, start_offset: usize, end_offset: usize) -> Token {
    Token { term, start_offset, end_offset, position_increment: 1, position_length: 1, token_type: TokenType::Word, keyword: false, payload: None, morph: None }
}

/// LowerCaseFilter (CharacterUtils.toLowerCase: Character.toLowerCase(int)
/// per code point).
fn lower(tokens: &mut [Token]) {
    for t in tokens {
        t.term = t.term.chars().map(java_to_lower).collect();
    }
}

/// StopFilter over a FilteringTokenFilter: a removed token's position
/// increment is added to the next kept token, or to end()'s.
fn remove_stop_words(tokens: Vec<Token>, stop_words: &[&str]) -> (Vec<Token>, u32) {
    let mut kept = Vec::with_capacity(tokens.len());
    let mut skipped = 0u32;
    for mut t in tokens {
        if stop_words.contains(&t.term.as_str()) {
            skipped += t.position_increment;
            continue;
        }
        t.position_increment += skipped;
        skipped = 0;
        kept.push(t);
    }
    (kept, skipped)
}

/// KeywordAnalyzer: KeywordTokenizer emits the whole value as one token,
/// an empty value included.
pub fn keyword_analyze(text: &str) -> Analyzed {
    let len = text.encode_utf16().count();
    Analyzed { tokens: vec![word(text.to_string(), 0, len)], final_offset: len, final_position_increment: 0, exhausted: None }
}

/// WhitespaceAnalyzer: WhitespaceTokenizer (runs of chars that are not
/// Character.isWhitespace), no filter.
pub fn whitespace_analyze(text: &str) -> Analyzed {
    let (tokens, final_offset) = char_tokenize(text, DEFAULT_MAX_TOKEN_LENGTH, |c| !java_is_whitespace(c));
    Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
}

/// SimpleAnalyzer: LetterTokenizer (runs of Character.isLetter chars) ->
/// LowerCaseFilter.
pub fn simple_analyze(text: &str) -> Analyzed {
    let (mut tokens, final_offset) = char_tokenize(text, DEFAULT_MAX_TOKEN_LENGTH, java_is_letter);
    lower(&mut tokens);
    Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
}

/// StopAnalyzer: LetterTokenizer -> LowerCaseFilter -> StopFilter.
pub fn stop_analyze(text: &str, stop_words: &[&str]) -> Analyzed {
    let (mut tokens, final_offset) = char_tokenize(text, DEFAULT_MAX_TOKEN_LENGTH, java_is_letter);
    lower(&mut tokens);
    let (tokens, skipped) = remove_stop_words(tokens, stop_words);
    Analyzed { tokens, final_offset, final_position_increment: skipped, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(a: &Analyzed) -> Vec<(&str, usize, usize, u32)> {
        a.tokens.iter().map(|t| (t.term.as_str(), t.start_offset, t.end_offset, t.position_increment)).collect()
    }

    #[test]
    fn whitespace_splits_on_java_whitespace_only() {
        // U+00A0 (no-break space) is not whitespace to Java; U+001F is
        let a = whitespace_analyze("Foo\u{a0}bar  baz\u{1f}Q-1 ");
        assert_eq!(terms(&a), vec![("Foo\u{a0}bar", 0, 7, 1), ("baz", 9, 12, 1), ("Q-1", 13, 16, 1)]);
        assert_eq!((a.final_offset, a.final_position_increment), (17, 0));
        assert_eq!(a.tokens[0].token_type.as_str(), "word");
    }

    #[test]
    fn letters_lowercase_and_stop_words() {
        let a = simple_analyze("The QUICK2brown İ😀x");
        assert_eq!(terms(&a), vec![("the", 0, 3, 1), ("quick", 4, 9, 1), ("brown", 10, 15, 1), ("i", 16, 17, 1), ("x", 19, 20, 1)]);
        let s = stop_analyze("the fox and the hound the", ENGLISH_STOP_WORDS);
        assert_eq!(terms(&s), vec![("fox", 4, 7, 2), ("hound", 16, 21, 3)]);
        assert_eq!((s.final_offset, s.final_position_increment), (25, 1));
    }

    #[test]
    fn long_runs_are_cut_at_255_units() {
        let long = "a".repeat(600);
        let a = whitespace_analyze(&long);
        assert_eq!(terms(&a).iter().map(|t| (t.1, t.2, t.3)).collect::<Vec<_>>(), vec![(0, 255, 1), (255, 510, 1), (510, 600, 1)]);
        // a supplementary char at unit 254 takes the token to 256 units
        let s = format!("{}😀b", "a".repeat(254));
        let a = whitespace_analyze(&s);
        assert_eq!(terms(&a).iter().map(|t| (t.1, t.2)).collect::<Vec<_>>(), vec![(0, 256), (256, 257)]);
    }

    #[test]
    fn keyword_is_one_token() {
        let a = keyword_analyze("");
        assert_eq!(terms(&a), vec![("", 0, 0, 1)]);
        let a = keyword_analyze(" A b😀 ");
        assert_eq!(terms(&a), vec![(" A b😀 ", 0, 7, 1)]);
        assert_eq!(a.final_offset, 7);
    }
}
