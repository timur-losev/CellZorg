// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/ngram/{EdgeNGramTokenFilter,
//     NGramTokenFilter,NGramTokenizer,EdgeNGramTokenizer}.java, reverse/ReverseStringFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The n-gram token filters: each token's grams of code points (the edge
// ones from its start), each gram keeping the token's offsets, type and
// flags (the captured state), the first gram of a token taking its
// position increment and the others none. A token without a gram gives
// its increment to the next gram, and at the end the filters set the
// final increment to what is pending (end() overrides the input's). The
// reverse filter reverses each term's code points.
//
// The n-gram tokenizers read the value through a sliding window of code
// points (a JVM artifact: buffer reuse; the window always holds maxGram + 1
// code points ahead of the gram start, so it is not observable). What it
// emits, from each start in turn: the grams of minGram up to maxGram code
// points that fit in the value, up to the first one holding a char that
// isTokenChar refuses; the edge tokenizer only from a start that opens the
// value or follows a refused char. Each gram has position increment and
// length 1, type `word`, and UTF-16 offsets; end() reports the value's
// length.

use crate::core::{java_general_category, java_is_letter, java_is_whitespace};
use crate::standard::{Analyzed, Token, TokenType};

/// A java.lang.Character predicate over a code point, of which an n-gram
/// tokenizer's isTokenChar may accept any.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CharClass {
    /// Character.isLetter
    Letter,
    /// Character.isWhitespace
    Whitespace,
    /// Character.getType equal to this category
    Category(u8),
    /// the code point equals one of these UTF-16 units (so a
    /// supplementary code point never does)
    Units(Vec<u16>),
}

impl CharClass {
    pub fn matches(&self, c: char) -> bool {
        match self {
            CharClass::Letter => java_is_letter(c),
            CharClass::Whitespace => java_is_whitespace(c),
            CharClass::Category(t) => java_general_category(c as u32) == *t,
            CharClass::Units(units) => u16::try_from(c as u32).is_ok_and(|u| units.contains(&u)),
        }
    }
}

/// NGramTokenizer(minGram, maxGram), or EdgeNGramTokenizer when
/// `edges_only`, whose isTokenChar is `is_token_char`. The grams must be
/// valid (check_grams).
pub fn ngram_tokenize(text: &str, min_gram: usize, max_gram: usize, edges_only: bool, is_token_char: impl Fn(char) -> bool) -> Analyzed {
    let chars: Vec<char> = text.chars().collect();
    let token: Vec<bool> = chars.iter().map(|&c| is_token_char(c)).collect();
    let mut starts = Vec::with_capacity(chars.len() + 1);
    let mut offset = 0usize;
    for c in &chars {
        starts.push(offset);
        offset += c.len_utf16();
    }
    starts.push(offset);
    let n = chars.len();
    let mut tokens = Vec::new();
    let mut p = 0usize;
    while p + min_gram <= n {
        if edges_only && p > 0 && token[p - 1] {
            p += 1;
            continue;
        }
        for size in min_gram..=max_gram {
            if p + size > n || token[p..p + size].contains(&false) {
                break;
            }
            tokens.push(Token {
                term: chars[p..p + size].iter().collect(),
                start_offset: starts[p],
                end_offset: starts[p + size],
                position_increment: 1,
                position_length: 1,
                token_type: TokenType::Word,
                keyword: false,
                payload: None,
                morph: None,
            });
        }
        p += 1;
    }
    Analyzed { tokens, final_offset: offset, final_position_increment: 0, exhausted: None }
}

/// The constructors' checks (IllegalArgumentException).
pub fn check_grams(min_gram: i32, max_gram: i32) -> Result<(), String> {
    if min_gram < 1 {
        return Err("minGram must be greater than zero".into());
    }
    if min_gram > max_gram {
        return Err("minGram must not be greater than maxGram".into());
    }
    Ok(())
}

/// The code points of a term as UTF-16 slices' bounds: start of each code
/// point, then the end.
fn code_point_bounds(units: &[u16]) -> Vec<usize> {
    let mut bounds = Vec::with_capacity(units.len() + 1);
    let mut i = 0;
    while i < units.len() {
        bounds.push(i);
        let high = (0xD800..0xDC00).contains(&units[i]);
        i += if high && i + 1 < units.len() && (0xDC00..0xE000).contains(&units[i + 1]) { 2 } else { 1 };
    }
    bounds.push(units.len());
    bounds
}

/// EdgeNGramTokenFilter(input, minGram, maxGram, preserveOriginal)
pub fn edge_ngram_filter(input: Analyzed, min_gram: usize, max_gram: usize, preserve_original: bool) -> Analyzed {
    let mut tokens = Vec::new();
    let mut pending = 0u32;
    for t in input.tokens {
        let units: Vec<u16> = t.term.encode_utf16().collect();
        let bounds = code_point_bounds(&units);
        let count = bounds.len() - 1;
        pending += t.position_increment;
        if preserve_original && count < min_gram {
            tokens.push(crate::standard::Token { position_increment: pending, ..t });
            pending = 0;
            continue;
        }
        let mut size = min_gram;
        while size <= count && size <= max_gram {
            let term = String::from_utf16_lossy(&units[..bounds[size]]);
            tokens.push(crate::standard::Token { term, position_increment: pending, ..t.clone() });
            pending = 0;
            size += 1;
        }
        if size <= count && preserve_original {
            tokens.push(crate::standard::Token { position_increment: 0, ..t });
        }
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: pending, exhausted: None }
}

/// NGramTokenFilter(input, minGram, maxGram, preserveOriginal): the grams
/// by start, then by size.
pub fn ngram_filter(input: Analyzed, min_gram: usize, max_gram: usize, preserve_original: bool) -> Analyzed {
    let mut tokens = Vec::new();
    let mut pending = 0u32;
    for t in input.tokens {
        let units: Vec<u16> = t.term.encode_utf16().collect();
        let bounds = code_point_bounds(&units);
        let count = bounds.len() - 1;
        pending += t.position_increment;
        if preserve_original && count < min_gram {
            tokens.push(crate::standard::Token { position_increment: pending, ..t });
            pending = 0;
            continue;
        }
        let (mut pos, mut size) = (0usize, min_gram);
        loop {
            if size > max_gram || pos + size > count {
                pos += 1;
                size = min_gram;
            }
            if pos + size <= count {
                let term = String::from_utf16_lossy(&units[bounds[pos]..bounds[pos + size]]);
                tokens.push(crate::standard::Token { term, position_increment: pending, ..t.clone() });
                pending = 0;
                size += 1;
            } else {
                if preserve_original && count > max_gram {
                    tokens.push(crate::standard::Token { position_increment: 0, ..t });
                }
                break;
            }
        }
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: pending, exhausted: None }
}

/// ReverseStringFilter: each term's code points in reverse order (a
/// surrogate pair kept in order).
pub fn reverse_filter(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        t.term = t.term.chars().rev().collect();
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::{Token, TokenType};

    fn stream(terms: &[(&str, u32)]) -> Analyzed {
        let tokens = terms
            .iter()
            .map(|&(term, inc)| Token {
                term: term.into(),
                start_offset: 0,
                end_offset: term.len(),
                position_increment: inc,
                position_length: 1,
                token_type: TokenType::Word,
                keyword: false,
                payload: None,
                morph: None,
            })
            .collect();
        Analyzed { tokens, final_offset: 9, final_position_increment: 3, exhausted: None }
    }

    fn out(a: &Analyzed) -> Vec<(String, u32)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.position_increment)).collect()
    }

    fn tokenizer_grams(a: &Analyzed) -> Vec<(String, usize, usize)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.start_offset, t.end_offset)).collect()
    }

    fn g(v: &[(&str, usize, usize)]) -> Vec<(String, usize, usize)> {
        v.iter().map(|&(t, s, e)| (t.to_string(), s, e)).collect()
    }

    #[test]
    fn ngram_tokenizer_every_char() {
        let a = ngram_tokenize("abc", 1, 2, false, |_| true);
        assert_eq!(tokenizer_grams(&a), g(&[("a", 0, 1), ("ab", 0, 2), ("b", 1, 2), ("bc", 1, 3), ("c", 2, 3)]));
        assert_eq!(a.final_offset, 3);
        assert!(ngram_tokenize("ab", 3, 3, false, |_| true).tokens.is_empty());
    }

    #[test]
    fn ngram_tokenizer_token_chars() {
        let a = ngram_tokenize("ab c", 1, 3, false, |c| c != ' ');
        assert_eq!(tokenizer_grams(&a), g(&[("a", 0, 1), ("ab", 0, 2), ("b", 1, 2), ("c", 3, 4)]));
        // a supplementary char counts as one code point, two offsets
        let a = ngram_tokenize("x\u{1F600}y", 2, 2, false, |_| true);
        assert_eq!(tokenizer_grams(&a), g(&[("x\u{1F600}", 0, 3), ("\u{1F600}y", 1, 4)]));
        assert_eq!(a.final_offset, 4);
    }

    #[test]
    fn edge_ngram_tokenizer() {
        let a = ngram_tokenize("ab cd", 1, 3, true, |c| c != ' ');
        assert_eq!(tokenizer_grams(&a), g(&[("a", 0, 1), ("ab", 0, 2), ("c", 3, 4), ("cd", 3, 5)]));
        // every char a token char: the value's prefixes only
        let a = ngram_tokenize("ab cd", 2, 3, true, |_| true);
        assert_eq!(tokenizer_grams(&a), g(&[("ab", 0, 2), ("ab ", 0, 3)]));
    }

    #[test]
    fn char_classes() {
        assert!(CharClass::Category(9).matches('7'));
        assert!(!CharClass::Category(9).matches('x'));
        assert!(CharClass::Units(vec![0x2D]).matches('-'));
        assert!(!CharClass::Units(vec![0xD83D, 0xDE00]).matches('\u{1F600}'));
    }

    #[test]
    fn edge_grams() {
        let a = edge_ngram_filter(stream(&[("abcd", 1), ("x", 1), ("ef", 1)]), 2, 3, false);
        assert_eq!(out(&a), vec![("ab".into(), 1), ("abc".into(), 0), ("ef".into(), 2)]);
        assert_eq!(a.final_position_increment, 0);
        let a = edge_ngram_filter(stream(&[("abcd", 1), ("x", 1)]), 2, 3, true);
        assert_eq!(out(&a), vec![("ab".into(), 1), ("abc".into(), 0), ("abcd".into(), 0), ("x".into(), 1)]);
        // a token without a gram leaves its increment pending at the end
        let a = edge_ngram_filter(stream(&[("ab", 1), ("x", 1)]), 2, 3, false);
        assert_eq!(a.final_position_increment, 1);
        let a = edge_ngram_filter(stream(&[("😀a😀", 1)]), 1, 2, false);
        assert_eq!(out(&a), vec![("😀".into(), 1), ("😀a".into(), 0)]);
    }

    #[test]
    fn grams() {
        let a = ngram_filter(stream(&[("abc", 1), ("d", 2)]), 1, 2, false);
        let terms: Vec<String> = a.tokens.iter().map(|t| t.term.clone()).collect();
        assert_eq!(terms, vec!["a", "ab", "b", "bc", "c", "d"]);
        assert_eq!(a.tokens[5].position_increment, 2);
        let a = ngram_filter(stream(&[("abcd", 1), ("x", 1)]), 2, 2, true);
        assert_eq!(out(&a), vec![("ab".into(), 1), ("bc".into(), 0), ("cd".into(), 0), ("abcd".into(), 0), ("x".into(), 1)]);
    }

    #[test]
    fn reversed() {
        assert_eq!(reverse_filter(stream(&[("ab😀c", 1)])).tokens[0].term, "c😀ba");
    }
}
