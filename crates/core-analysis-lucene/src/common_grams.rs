// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/commongrams/CommonGramsFilter.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/commongrams/CommonGramsQueryFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// CommonGramsFilter: every input token, and before a token that is a
// common word or that follows one, a bigram of the previous token and it
// ("prev_cur", type "gram", position increment 0, position length 2,
// offsets from the previous token's start to this token's end).
// CommonGramsQueryFilter, over the common-grams filter's output: the
// bigrams, and only the unigrams that are not part of one.
//
// JVM artifacts: captureState/restoreState of the token held back while a
// gram is emitted, and the reused StringBuilder. A held token comes back
// with all its attributes (keyword flag, type, position increment and
// length) as it entered; a gram is built after clearAttributes(), so it is
// never a keyword. end() is the input's for both filters.

use crate::chain::CharArraySet;
use crate::standard::{Analyzed, Token, TokenType};

/// CommonGramsFilter's separator between the two words of a gram
const SEPARATOR: char = '_';

/// new CommonGramsFilter(input, commonWords)
pub fn common_grams_filter(input: Analyzed, common_words: &CharArraySet) -> Analyzed {
    let mut tokens = Vec::with_capacity(input.tokens.len());
    // the left part of a gram: the previous term and the separator; empty
    // when there is nothing before this token
    let mut buffer = String::new();
    let mut last_start_offset = 0;
    let mut last_was_common = false;
    for tok in input.tokens {
        let is_common = common_words.contains(&tok.term);
        if last_was_common || (is_common && !buffer.is_empty()) {
            // gramToken: emitted before the token (held as Lucene's savedState)
            buffer.push_str(&tok.term);
            tokens.push(Token {
                term: std::mem::take(&mut buffer),
                start_offset: last_start_offset,
                end_offset: tok.end_offset,
                position_increment: 0,
                position_length: 2,
                token_type: TokenType::Gram,
                keyword: false,
                payload: None,
                morph: None,
            });
        }
        // saveTermBuffer
        buffer.clear();
        buffer.push_str(&tok.term);
        buffer.push(SEPARATOR);
        last_start_offset = tok.start_offset;
        last_was_common = is_common;
        tokens.push(tok);
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

/// new CommonGramsQueryFilter(commonGramsFilter): `input` is a
/// common_grams_filter's output.
pub fn common_grams_query_filter(input: Analyzed) -> Analyzed {
    fn released(mut t: Token) -> Token {
        if t.token_type == TokenType::Gram {
            t.position_increment = 1;
            // back to 1 (from 2), otherwise the token graph is disconnected
            t.position_length = 1;
        }
        t
    }

    let mut tokens = Vec::new();
    let mut previous: Option<Token> = None;
    // the type of the token last returned from the loop (Lucene sets it
    // after restoring the previous state), not of the one held
    let mut previous_type: Option<TokenType> = None;
    for current in input.tokens {
        if previous.is_some() && current.token_type != TokenType::Gram {
            let p = previous.replace(current).expect("checked above");
            previous_type = Some(p.token_type);
            tokens.push(released(p));
            continue;
        }
        previous = Some(current);
    }
    if let Some(p) = previous {
        if previous_type != Some(TokenType::Gram) {
            tokens.push(released(p));
        }
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::whitespace_analyze;

    fn common_words() -> CharArraySet {
        CharArraySet::new(["s", "a", "b", "c", "d", "the", "of"], false)
    }

    fn terms(a: &Analyzed) -> Vec<&str> {
        a.tokens.iter().map(|t| t.term.as_str()).collect()
    }

    fn incs(a: &Analyzed) -> Vec<u32> {
        a.tokens.iter().map(|t| t.position_increment).collect()
    }

    fn grams(text: &str) -> Analyzed {
        common_grams_filter(whitespace_analyze(text), &common_words())
    }

    fn query(text: &str) -> Analyzed {
        common_grams_query_filter(grams(text))
    }

    #[test]
    fn reset() {
        let a = grams("How the s a brown s cow d like A B thing?");
        assert_eq!(terms(&a)[..4], ["How", "How_the", "the", "the_s"]);
        // a second run starts afresh
        assert_eq!(terms(&grams("How the s a brown s cow d like A B thing?"))[0], "How");
    }

    #[test]
    fn query_reset() {
        let a = query("How the s a brown s cow d like A B thing?");
        assert_eq!(terms(&a)[..2], ["How_the", "the_s"]);
    }

    #[test]
    fn common_grams_query_filter_terms() {
        let cases: &[(&str, &[&str])] = &[
            // two word queries
            ("brown fox", &["brown", "fox"]),
            ("the fox", &["the_fox"]),
            ("fox of", &["fox_of"]),
            ("of the", &["of_the"]),
            // one word queries
            ("the", &["the"]),
            ("foo", &["foo"]),
            // 3 word combinations s=stopword/common word n=not a stop word
            ("n n n", &["n", "n", "n"]),
            ("quick brown fox", &["quick", "brown", "fox"]),
            ("n n s", &["n", "n_s"]),
            ("quick brown the", &["quick", "brown_the"]),
            ("n s n", &["n_s", "s_n"]),
            ("quick the brown", &["quick_the", "the_brown"]),
            ("n s s", &["n_s", "s_s"]),
            ("fox of the", &["fox_of", "of_the"]),
            ("s n n", &["s_n", "n", "n"]),
            ("the quick brown", &["the_quick", "quick", "brown"]),
            ("s n s", &["s_n", "n_s"]),
            ("the fox of", &["the_fox", "fox_of"]),
            ("s s n", &["s_s", "s_n"]),
            ("of the fox", &["of_the", "the_fox"]),
            ("s s s", &["s_s", "s_s"]),
            ("of the of", &["of_the", "the_of"]),
        ];
        for &(text, expected) in cases {
            let a = query(text);
            assert_eq!(terms(&a), expected, "{text}");
            // assertAnalyzesTo checks the graph: one token per position
            assert!(a.tokens.iter().all(|t| t.position_increment == 1 && t.position_length == 1), "{text}");
        }
    }

    #[test]
    fn common_grams_filter_terms_and_increments() {
        let cases: &[(&str, &[&str], &[u32])] = &[
            // one word queries
            ("the", &["the"], &[1]),
            ("foo", &["foo"], &[1]),
            // two word queries
            ("brown fox", &["brown", "fox"], &[1, 1]),
            ("the fox", &["the", "the_fox", "fox"], &[1, 0, 1]),
            ("fox of", &["fox", "fox_of", "of"], &[1, 0, 1]),
            ("of the", &["of", "of_the", "the"], &[1, 0, 1]),
            // 3 word combinations s=stopword/common word n=not a stop word
            ("n n n", &["n", "n", "n"], &[1, 1, 1]),
            ("quick brown fox", &["quick", "brown", "fox"], &[1, 1, 1]),
            ("n n s", &["n", "n", "n_s", "s"], &[1, 1, 0, 1]),
            ("quick brown the", &["quick", "brown", "brown_the", "the"], &[1, 1, 0, 1]),
            ("n s n", &["n", "n_s", "s", "s_n", "n"], &[1, 0, 1, 0, 1]),
            ("quick the fox", &["quick", "quick_the", "the", "the_fox", "fox"], &[1, 0, 1, 0, 1]),
            ("n s s", &["n", "n_s", "s", "s_s", "s"], &[1, 0, 1, 0, 1]),
            ("fox of the", &["fox", "fox_of", "of", "of_the", "the"], &[1, 0, 1, 0, 1]),
            ("s n n", &["s", "s_n", "n", "n"], &[1, 0, 1, 1]),
            ("the quick brown", &["the", "the_quick", "quick", "brown"], &[1, 0, 1, 1]),
            ("s n s", &["s", "s_n", "n", "n_s", "s"], &[1, 0, 1, 0, 1]),
            ("the fox of", &["the", "the_fox", "fox", "fox_of", "of"], &[1, 0, 1, 0, 1]),
            ("s s n", &["s", "s_s", "s", "s_n", "n"], &[1, 0, 1, 0, 1]),
            ("of the fox", &["of", "of_the", "the", "the_fox", "fox"], &[1, 0, 1, 0, 1]),
            ("s s s", &["s", "s_s", "s", "s_s", "s"], &[1, 0, 1, 0, 1]),
            ("of the of", &["of", "of_the", "the", "the_of", "of"], &[1, 0, 1, 0, 1]),
        ];
        for &(text, expected, expected_incs) in cases {
            let a = grams(text);
            assert_eq!(terms(&a), expected, "{text}");
            assert_eq!(incs(&a), expected_incs, "{text}");
        }
    }

    #[test]
    fn gram_attributes() {
        // "the fox": the gram spans both words, stacked on "the"
        let a = grams("the fox");
        let g = &a.tokens[1];
        assert_eq!((g.start_offset, g.end_offset, g.position_length), (0, 7, 2));
        assert_eq!(g.token_type.as_str(), "gram");
        assert_eq!(a.tokens[0].token_type, TokenType::Word);
        assert_eq!(a.final_offset, 7);
        // the query filter releases a gram at increment 1, length 1
        let q = common_grams_query_filter(a);
        assert_eq!(q.tokens[0].term, "the_fox");
        assert_eq!((q.tokens[0].position_increment, q.tokens[0].position_length), (1, 1));
        assert_eq!((q.tokens[0].start_offset, q.tokens[0].end_offset), (0, 7));
        assert_eq!(q.final_offset, 7);
    }

    #[test]
    fn case_sensitive() {
        let a = grams("How The s a brown s cow d like A B thing?");
        assert_eq!(
            terms(&a),
            [
                "How", "The", "The_s", "s", "s_a", "a", "a_brown", "brown", "brown_s", "s", "s_cow", "cow", "cow_d",
                "d", "d_like", "like", "A", "B", "thing?",
            ]
        );
    }

    #[test]
    fn last_word_is_stop_word() {
        assert_eq!(terms(&query("dog the")), ["dog_the"]);
    }

    #[test]
    fn first_word_is_stop_word() {
        assert_eq!(terms(&query("the dog")), ["the_dog"]);
    }

    #[test]
    fn one_word_query_stop_word() {
        assert_eq!(terms(&query("the")), ["the"]);
    }

    #[test]
    fn one_word_query() {
        assert_eq!(terms(&query("monster")), ["monster"]);
    }

    #[test]
    fn first_and_last_stop_word() {
        assert_eq!(terms(&query("the of")), ["the_of"]);
    }
}
