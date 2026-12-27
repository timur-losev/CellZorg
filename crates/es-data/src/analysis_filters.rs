// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/{UniqueTokenFilter,
//     XLowerCaseTokenizer,CharGroupTokenizerFactory,StemmerTokenFilterFactory}.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's own tokenizers and token filters, plugged into Lucene's
// analysis chains (core-analysis-lucene's StreamTokenizer and
// StreamFilter).

use core_analysis_lucene::chain::{CharArraySet, StreamFilter, StreamTokenizer, MAX_TOKEN_LENGTH_LIMIT};
use core_analysis_lucene::core::{char_tokenize, java_is_letter, java_is_whitespace, java_is_digit};
use core_analysis_lucene::filters::filtering;
use core_analysis_lucene::ngram::CharClass;
use core_analysis_lucene::standard::{java_to_lower, Analyzed, DEFAULT_MAX_TOKEN_LENGTH};

/// XLowerCaseTokenizer: maximal runs of letters (Character.isLetter),
/// lower-cased (Character.toLowerCase of each code point), cut at 255
/// chars; the offsets are of the letters read.
#[derive(Debug)]
pub struct LowerCaseTokenizer;

impl StreamTokenizer for LowerCaseTokenizer {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }

    fn tokenize(&self, text: &str) -> Analyzed {
        let (mut tokens, final_offset) = char_tokenize(text, DEFAULT_MAX_TOKEN_LENGTH, java_is_letter);
        for t in &mut tokens {
            t.term = t.term.chars().map(java_to_lower).collect();
        }
        Analyzed { tokens, final_offset, final_position_increment: 0 }
    }

    fn sharing_key(&self) -> String {
        "lowercase".into()
    }
}

/// CharGroupTokenizerFactory's CharTokenizer: a char is a token char
/// unless one of the groups or chars to split on takes it.
#[derive(Debug, Default)]
pub struct CharGroupTokenizer {
    /// tokenize_on_chars' single chars (UTF-16 units)
    pub chars: Vec<u16>,
    pub max_token_length: i32,
    pub on_whitespace: bool,
    pub on_letter: bool,
    pub on_digit: bool,
    /// CharMatcher.Basic.PUNCTUATION's classes, when splitting on them
    pub punctuation: Vec<CharClass>,
    /// CharMatcher.Basic.SYMBOL's classes, when splitting on them
    pub symbol: Vec<CharClass>,
}

impl CharGroupTokenizer {
    fn is_token_char(&self, c: char) -> bool {
        if self.on_whitespace && java_is_whitespace(c)
            || self.on_letter && java_is_letter(c)
            || self.on_digit && java_is_digit(c)
            || self.punctuation.iter().any(|k| k.matches(c))
            || self.symbol.iter().any(|k| k.matches(c))
        {
            return false;
        }
        !u16::try_from(c as u32).is_ok_and(|u| self.chars.contains(&u))
    }
}

impl StreamTokenizer for CharGroupTokenizer {
    /// CharTokenizer(factory, maxTokenLen)'s check
    fn validate(&self) -> Result<(), String> {
        let len = self.max_token_length;
        if len as i64 > MAX_TOKEN_LENGTH_LIMIT as i64 || len <= 0 {
            return Err(format!("maxTokenLen must be greater than 0 and less than {MAX_TOKEN_LENGTH_LIMIT} passed: {len}"));
        }
        Ok(())
    }

    fn tokenize(&self, text: &str) -> Analyzed {
        let (tokens, final_offset) = char_tokenize(text, self.max_token_length as usize, |c| self.is_token_char(c));
        Analyzed { tokens, final_offset, final_position_increment: 0 }
    }

    fn sharing_key(&self) -> String {
        let mut chars = self.chars.clone();
        chars.sort_unstable();
        format!(
            "char_group:{chars:?}:{}:{}:{}:{}:{}:{}",
            self.max_token_length,
            self.on_whitespace,
            self.on_letter,
            self.on_digit,
            !self.punctuation.is_empty(),
            !self.symbol.is_empty()
        )
    }
}

/// UniqueTokenFilter: a token whose term an earlier token had is dropped,
/// as FilteringTokenFilter drops it (its position increment goes to the
/// next token kept). With only_on_same_position, only a term seen at the
/// same position. This is the filter of indices created since
/// UNIQUE_TOKEN_FILTER_POS_FIX (8.15); older indices' filter, which
/// dropped increments, is not ported.
#[derive(Debug)]
pub struct UniqueTokenFilter {
    pub only_on_same_position: bool,
}

impl StreamFilter for UniqueTokenFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        let mut previous = CharArraySet::new([], false);
        filtering(input, |t| {
            let duplicate = if self.only_on_same_position {
                if t.position_increment > 0 {
                    previous = CharArraySet::new([], false);
                }
                t.position_increment == 0 && previous.contains(&t.term)
            } else {
                previous.contains(&t.term)
            };
            previous.add(&t.term);
            !duplicate
        })
    }

    fn sharing_key(&self) -> String {
        format!("unique:{}", self.only_on_same_position)
    }
}

/// StemmerTokenFilterFactory's filter of the removed stemmers (dutch_kp,
/// lovins): incrementToken is always false, so the stream has no tokens;
/// end() is the tokenizer's before it read anything (offset 0, no
/// position increment).
#[derive(Debug)]
pub struct NoTokensFilter;

impl StreamFilter for NoTokensFilter {
    fn apply(&self, _input: Analyzed) -> Analyzed {
        Analyzed { tokens: Vec::new(), final_offset: 0, final_position_increment: 0 }
    }

    fn sharing_key(&self) -> String {
        "no_tokens".to_string()
    }
}
