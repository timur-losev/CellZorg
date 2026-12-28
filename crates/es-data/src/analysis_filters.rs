// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/{UniqueTokenFilter,
//     XLowerCaseTokenizer,CharGroupTokenizerFactory,StemmerTokenFilterFactory,
//     MultiplexerTokenFilterFactory,DelimitedPayloadTokenFilterFactory}.java
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/CommonAnalysisPlugin.java
//     (the pre-configured type_as_payload filter)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's own tokenizers and token filters, plugged into Lucene's
// analysis chains (core-analysis-lucene's StreamTokenizer and
// StreamFilter).
//
// A filter that fails while a stream is analyzed (a script, a payload
// encoder) throws out of incrementToken in Elasticsearch, failing the
// whole analysis. Filters here hand back their stream, so the failure is
// recorded for the thread (record_failure); whoever analyzed takes it
// (take_failure) and fails as Elasticsearch would. JVM artifact: the
// exception unwinding through the token stream.

use std::cell::RefCell;

use core_analysis_lucene::chain::{CharArraySet, StreamFilter, StreamTokenizer, TokenFilter, MAX_TOKEN_LENGTH_LIMIT};
use core_analysis_lucene::conditional::conditional_filter;
use core_analysis_lucene::filters::remove_duplicates;
use core_analysis_lucene::core::{char_tokenize, java_is_letter, java_is_whitespace, java_is_digit};
use core_analysis_lucene::filters::filtering;
use core_analysis_lucene::ngram::CharClass;

use crate::analysis::AnalysisError;
use core_analysis_lucene::standard::{java_to_lower, Analyzed, DEFAULT_MAX_TOKEN_LENGTH};

thread_local! {
    /// the first script failure of the analysis on this thread
    static FAILURE: RefCell<Option<AnalysisError>> = const { RefCell::new(None) };
}

/// A script failed while a stream was analyzed: the first failure is kept.
pub fn record_failure(e: AnalysisError) {
    FAILURE.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            *f = Some(e);
        }
    });
}

/// The script failure of the analysis on this thread since the last take,
/// cleared.
pub fn take_failure() -> Option<AnalysisError> {
    FAILURE.with(|f| f.borrow_mut().take())
}

pub(crate) fn failed() -> bool {
    FAILURE.with(|f| f.borrow().is_some())
}

/// The pre-configured `type_as_payload` filter: Lucene's
/// TypeAsPayloadTokenFilter, which adds a PayloadAttribute.
#[derive(Debug)]
pub struct TypeAsPayloadFilter;

impl StreamFilter for TypeAsPayloadFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        core_analysis_lucene::payloads::type_as_payload_filter(input)
    }

    fn sharing_key(&self) -> String {
        "type_as_payload".to_string()
    }

    fn adds_payload_attribute(&self) -> bool {
        true
    }
}

/// The encoder of a delimited_payload filter's payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadEncoding {
    /// FloatEncoder: Float.parseFloat, big-endian
    Float,
    /// IntegerEncoder: ArrayUtil.parseInt, big-endian
    Integer,
    /// IdentityEncoder: the text in UTF-8
    Identity,
}

/// DelimitedPayloadTokenFilterFactory's filter: Lucene's
/// DelimitedPayloadTokenFilter with the factory's delimiter and encoder;
/// a payload its encoder cannot read fails the analysis with the
/// encoder's NumberFormatException.
#[derive(Debug)]
pub struct DelimitedPayloadFilter {
    pub delimiter: u16,
    pub encoding: PayloadEncoding,
}

impl StreamFilter for DelimitedPayloadFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        if failed() {
            return input;
        }
        let fallback = input.clone();
        let encoding = self.encoding;
        let out = core_analysis_lucene::payloads::delimited_payload_filter(input, self.delimiter, |units| match encoding {
            PayloadEncoding::Float => {
                let text = String::from_utf16_lossy(units);
                match crate::java_fmt::java_parse_float(&text) {
                    Ok(v) => Ok(core_analysis_lucene::payloads::encode_float(v)),
                    Err(crate::java_fmt::JavaNumberError::Format(m)) => Err(number_format(m)),
                    Err(crate::java_fmt::JavaNumberError::Unsupported(m)) => Err(AnalysisError::NotSupported(m)),
                }
            }
            PayloadEncoding::Integer => core_analysis_lucene::payloads::encode_integer(units).map_err(number_format),
            PayloadEncoding::Identity => Ok(core_analysis_lucene::payloads::encode_identity(units)),
        });
        out.unwrap_or_else(|e| {
            record_failure(e);
            fallback
        })
    }

    fn sharing_key(&self) -> String {
        format!("delimited_payload {} {:?}", self.delimiter, self.encoding)
    }

    fn adds_payload_attribute(&self) -> bool {
        true
    }
}

/// A NumberFormatException thrown out of the stream.
fn number_format(message: String) -> AnalysisError {
    AnalysisError::Rendered {
        kind: "number_format_exception".into(),
        reason: message,
        status: 400,
        own_xcontent: None,
        java: true,
        null_reason: false,
        cause: None,
    }
}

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
        Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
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
        Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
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
        Analyzed { tokens: Vec::new(), final_offset: 0, final_position_increment: 0, exhausted: None }
    }

    fn sharing_key(&self) -> String {
        "no_tokens".to_string()
    }
}

/// MultiplexerTokenFilterFactory's filter: RemoveDuplicatesTokenFilter
/// over a MultiplexTokenFilter, which hands each token on once per branch
/// (the copies after the first at the same position), each copy filtered
/// by its own branch only (a ConditionalTokenFilter per branch, selecting
/// the copies of its slot). An empty branch is the identity
/// (preserve_original's). With no branch, the tokens pass as they are.
///
/// The branches' ConditionalTokenFilters select by the slot of the copy
/// the multiplexer handed on last, which moves when a branch's filter reads
/// a token ahead; the copies are matched to their branches here, the same
/// but for a branch that reads ahead before the last one (the next branch
/// then filters its tokens too), which is refused where the multiplexer is
/// made (reads_ahead).
#[derive(Debug)]
pub struct MultiplexFilter {
    pub branches: Vec<Vec<TokenFilter>>,
}

impl StreamFilter for MultiplexFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        let count = self.branches.len().max(1);
        // MultiplexerFilter: each token once per branch
        let mut tokens = Vec::with_capacity(input.tokens.len() * count);
        let mut slots = Vec::with_capacity(input.tokens.len() * count);
        for t in input.tokens {
            for slot in 0..count {
                let mut copy = t.clone();
                if slot > 0 {
                    copy.position_increment = 0;
                }
                tokens.push(copy);
                slots.push(slot);
            }
        }
        let mut stream = Analyzed { tokens, ..input };
        for (slot, branch) in self.branches.iter().enumerate() {
            let selected: Vec<bool> = slots.iter().map(|&s| s == slot).collect();
            let (out, delegated) =
                conditional_filter(stream, &selected, |run| branch.iter().fold(run, |run, f| f.apply(run)));
            // the tokens a branch emits are of its slot; the others keep theirs
            let mut kept = slots.iter().zip(&selected).filter(|(_, &sel)| !sel).map(|(&s, _)| s);
            slots = delegated.iter().map(|&d| if d { slot } else { kept.next().expect("a slot for each token") }).collect();
            stream = out;
        }
        remove_duplicates(stream)
    }

    fn sharing_key(&self) -> String {
        format!("multiplexer {:?}", self.branches)
    }

    fn reads_ahead(&self) -> bool {
        // the next token is read once the last copy's branch asks for one,
        // after it has emitted that copy's tokens, unless a branch reads
        // ahead itself
        self.branches.iter().flatten().any(TokenFilter::reads_ahead)
    }

    fn adds_keyword_attribute(&self) -> bool {
        // the branches share the stream's attributes
        self.branches.iter().flatten().any(TokenFilter::adds_keyword_attribute)
    }

    fn adds_payload_attribute(&self) -> bool {
        self.branches.iter().flatten().any(TokenFilter::adds_payload_attribute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_analysis_lucene::core::whitespace_analyze;

    fn terms(a: &Analyzed) -> Vec<(String, u32)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.position_increment)).collect()
    }

    // the multiplexer YAML test: each token lower- and upper-cased, the
    // original dropped
    #[test]
    fn multiplexes_each_token() {
        let filter = MultiplexFilter { branches: vec![vec![TokenFilter::LowerCase], vec![TokenFilter::UpperCase]] };
        let out = filter.apply(whitespace_analyze("The quick fox"));
        let expected = [("the", 1), ("THE", 0), ("quick", 1), ("QUICK", 0), ("fox", 1), ("FOX", 0)];
        assert_eq!(terms(&out), expected.map(|(t, i)| (t.to_string(), i)));
    }

    // copies that come out the same at a position are dropped
    // (RemoveDuplicatesTokenFilter); a branch that drops a copy leaves no
    // hole; with no branch the tokens pass as they are
    #[test]
    fn removes_duplicates_and_keeps_positions() {
        let stop = TokenFilter::Stop { stop_words: std::sync::Arc::new(CharArraySet::new(["the"], false)) };
        let filter = MultiplexFilter { branches: vec![vec![], vec![TokenFilter::LowerCase], vec![stop]] };
        let out = filter.apply(whitespace_analyze("The fox the"));
        let expected = [("The", 1), ("the", 0), ("fox", 1), ("the", 1)];
        assert_eq!(terms(&out), expected.map(|(t, i)| (t.to_string(), i)));
        let none = MultiplexFilter { branches: vec![] };
        assert_eq!(terms(&none.apply(whitespace_analyze("a b"))), [("a".to_string(), 1), ("b".to_string(), 1)]);
    }
}
