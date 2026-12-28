// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/shingle/ShingleFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ShingleFilter: token n-grams. A window of up to maxShingleSize input
// tokens slides over the stream; from each window start the filter emits
// the unigram (when outputUnigrams) and the shingles of minShingleSize up
// to maxShingleSize tokens, joined by the token separator. A position
// increment above one inserts filler tokens (at most maxShingleSize - 1),
// and so does the final position increment at the end of the stream. A
// shingle is emitted only when it holds a token that is not a filler.
//
// JVM artifact: the recycled InputWindowToken and AttributeSource clones;
// here each window entry is a token value. The attributes a window token
// carries are the input token's (a filler: the next real token's, with
// the filler text and an empty offset range; at the end of the stream
// only the end offset matters, as an end filler never starts a shingle).

use std::collections::VecDeque;

use crate::standard::{Analyzed, Token, TokenType};

/// ShingleFilter.DEFAULT_FILLER_TOKEN
pub const DEFAULT_FILLER_TOKEN: &str = "_";
/// ShingleFilter.DEFAULT_MAX_SHINGLE_SIZE
pub const DEFAULT_MAX_SHINGLE_SIZE: i32 = 2;
/// ShingleFilter.DEFAULT_MIN_SHINGLE_SIZE
pub const DEFAULT_MIN_SHINGLE_SIZE: i32 = 2;
/// ShingleFilter.DEFAULT_TOKEN_SEPARATOR
pub const DEFAULT_TOKEN_SEPARATOR: &str = " ";

/// A ShingleFilter's configuration (its constructor and setters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShingleConfig {
    pub min_shingle_size: usize,
    pub max_shingle_size: usize,
    pub output_unigrams: bool,
    pub output_unigrams_if_no_shingles: bool,
    pub token_separator: String,
    pub filler_token: String,
}

impl ShingleConfig {
    /// new ShingleFilter(input, minShingleSize, maxShingleSize):
    /// setMaxShingleSize, then setMinShingleSize, with their checks.
    pub fn new(min_shingle_size: i32, max_shingle_size: i32) -> Result<ShingleConfig, String> {
        if max_shingle_size < 2 {
            return Err("Max shingle size must be >= 2".into());
        }
        if min_shingle_size < 2 {
            return Err("Min shingle size must be >= 2".into());
        }
        if min_shingle_size > max_shingle_size {
            return Err("Min shingle size must be <= max shingle size".into());
        }
        Ok(ShingleConfig {
            min_shingle_size: min_shingle_size as usize,
            max_shingle_size: max_shingle_size as usize,
            output_unigrams: true,
            output_unigrams_if_no_shingles: false,
            token_separator: DEFAULT_TOKEN_SEPARATOR.into(),
            filler_token: DEFAULT_FILLER_TOKEN.into(),
        })
    }
}

/// CircularSequence: the number of window tokens in the next output, out
/// of { [1,] minShingleSize, ..., maxShingleSize }.
struct GramSize {
    value: usize,
    previous: usize,
    min_value: usize,
    min_shingle: usize,
    max_shingle: usize,
}

impl GramSize {
    fn advance(&mut self) {
        self.previous = self.value;
        if self.value == 1 {
            self.value = self.min_shingle;
        } else if self.value == self.max_shingle {
            self.reset();
        } else {
            self.value += 1;
        }
    }

    fn reset(&mut self) {
        self.value = self.min_value;
        self.previous = self.min_value;
    }

    fn at_min_value(&self) -> bool {
        self.value == self.min_value
    }
}

struct WindowToken {
    token: Token,
    is_filler: bool,
}

struct Shingler<'c> {
    config: &'c ShingleConfig,
    input: std::vec::IntoIter<Token>,
    final_offset: usize,
    final_position_increment: u32,
    window: VecDeque<WindowToken>,
    gram_size: GramSize,
    gram: String,
    fillers_to_insert: usize,
    /// nextInputStreamToken: the token after a gap (or the end), whose
    /// attributes the fillers before it take
    next_input: Option<Token>,
    is_next_input: bool,
    is_output_here: bool,
    no_shingle_output: bool,
    exhausted: bool,
}

impl Shingler<'_> {
    fn filler_of(&self, mut token: Token) -> WindowToken {
        // a filler token occupies no space
        token.end_offset = token.start_offset;
        token.term = self.config.filler_token.clone();
        WindowToken { token, is_filler: true }
    }

    /// getNextToken: the next window token, fillers first.
    fn next_token(&mut self) -> Option<WindowToken> {
        if self.fillers_to_insert > 0 {
            let next = self.next_input.clone().expect("a token after the gap");
            self.fillers_to_insert -= 1;
            return Some(self.filler_of(next));
        }
        if self.is_next_input {
            self.is_next_input = false;
            let next = self.next_input.clone().expect("a token after the gap");
            return Some(WindowToken { token: next, is_filler: false });
        }
        if self.exhausted {
            return None;
        }
        match self.input.next() {
            Some(token) => {
                if token.position_increment > 1 {
                    // each output shingle must contain at least one input
                    // token: no more than maxShingleSize - 1 fillers
                    self.fillers_to_insert =
                        (token.position_increment as usize - 1).min(self.config.max_shingle_size - 1);
                    self.next_input = Some(token.clone());
                    self.is_next_input = true;
                    self.fillers_to_insert -= 1;
                    Some(self.filler_of(token))
                } else {
                    Some(WindowToken { token, is_filler: false })
                }
            }
            None => {
                self.exhausted = true;
                self.fillers_to_insert =
                    (self.final_position_increment as usize).min(self.config.max_shingle_size - 1);
                if self.fillers_to_insert > 0 {
                    // a source with only the term and the end offset
                    self.next_input = Some(Token {
                        term: String::new(),
                        start_offset: self.final_offset,
                        end_offset: self.final_offset,
                        position_increment: 1,
                        position_length: 1,
                        token_type: TokenType::Word,
                        keyword: false,
                        payload: None,
                        morph: None,
                    });
                    self.next_token()
                } else {
                    None
                }
            }
        }
    }

    /// shiftInputWindow: drop the first token, fill the window up.
    fn shift_input_window(&mut self) {
        self.window.pop_front();
        while self.window.len() < self.config.max_shingle_size {
            match self.next_token() {
                Some(t) => self.window.push_back(t),
                None => break,
            }
        }
        if self.config.output_unigrams_if_no_shingles
            && self.no_shingle_output
            && self.gram_size.min_value > 1
            && self.window.len() < self.config.min_shingle_size
        {
            self.gram_size.min_value = 1;
        }
        self.gram_size.reset();
        self.is_output_here = false;
    }

    /// incrementToken
    fn increment_token(&mut self) -> Option<Token> {
        let mut built_gram_size = 0;
        if self.gram_size.at_min_value() || self.window.len() < self.gram_size.value {
            self.shift_input_window();
            self.gram.clear();
        } else {
            built_gram_size = self.gram_size.previous;
        }
        if self.window.len() < self.gram_size.value {
            return None;
        }
        let mut is_all_filler = true;
        let mut last = 0;
        let mut gram_num = 1;
        let mut i = 0;
        // the bound is read anew each turn: an all-filler prefix advances
        // the gram size
        while i < self.window.len() && built_gram_size < self.gram_size.value {
            let next = &self.window[i];
            last = i;
            if built_gram_size < gram_num {
                if built_gram_size > 0 {
                    self.gram.push_str(&self.config.token_separator);
                }
                self.gram.push_str(&next.token.term);
                built_gram_size += 1;
            }
            if is_all_filler && next.is_filler {
                if gram_num == self.gram_size.value {
                    self.gram_size.advance();
                }
            } else {
                is_all_filler = false;
            }
            i += 1;
            gram_num += 1;
        }
        if is_all_filler || built_gram_size != self.gram_size.value {
            return None;
        }
        let mut out = self.window[0].token.clone();
        out.position_increment = if self.is_output_here { 0 } else { 1 };
        out.term = self.gram.clone();
        if self.gram_size.value > 1 {
            out.token_type = TokenType::Shingle;
            self.no_shingle_output = false;
        }
        out.end_offset = self.window[last].token.end_offset;
        out.position_length = if self.config.output_unigrams {
            built_gram_size as u32
        } else {
            // the positions the shingles of smaller sizes created
            (built_gram_size as i64 - self.config.min_shingle_size as i64 + 1).max(1) as u32
        };
        self.is_output_here = true;
        self.gram_size.advance();
        Some(out)
    }
}

/// The filter over a stream. end() reports the input's final offset and
/// position increment.
pub fn shingle_filter(input: Analyzed, config: &ShingleConfig) -> Analyzed {
    let min_value = if config.output_unigrams { 1 } else { config.min_shingle_size };
    let mut s = Shingler {
        config,
        input: input.tokens.into_iter(),
        final_offset: input.final_offset,
        final_position_increment: input.final_position_increment,
        window: VecDeque::new(),
        gram_size: GramSize {
            value: min_value,
            previous: min_value,
            min_value,
            min_shingle: config.min_shingle_size,
            max_shingle: config.max_shingle_size,
        },
        gram: String::new(),
        fillers_to_insert: 0,
        next_input: None,
        is_next_input: false,
        is_output_here: false,
        no_shingle_output: true,
        exhausted: false,
    };
    let mut tokens = Vec::new();
    while let Some(t) = s.increment_token() {
        tokens.push(t);
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(terms: &[(&str, u32)], final_inc: u32) -> Analyzed {
        let mut offset = 0;
        let tokens = terms
            .iter()
            .map(|&(term, inc)| {
                let start = offset;
                offset += term.len() + 1;
                Token {
                    term: term.into(),
                    start_offset: start,
                    end_offset: start + term.len(),
                    position_increment: inc,
                    position_length: 1,
                    token_type: TokenType::Alphanum,
                    keyword: false,
                    payload: None,
                    morph: None,
                }
            })
            .collect();
        Analyzed { tokens, final_offset: offset.saturating_sub(1), final_position_increment: final_inc, exhausted: None }
    }

    fn out(a: &Analyzed) -> Vec<(String, u32, u32, usize, usize, &'static str)> {
        a.tokens
            .iter()
            .map(|t| (t.term.clone(), t.position_increment, t.position_length, t.start_offset, t.end_offset, t.token_type.as_str()))
            .collect()
    }

    fn row(t: &str, inc: u32, len: u32, s: usize, e: usize, ty: &'static str) -> (String, u32, u32, usize, usize, &'static str) {
        (t.into(), inc, len, s, e, ty)
    }

    #[test]
    fn bigrams_with_unigrams() {
        let c = ShingleConfig::new(2, 2).unwrap();
        let a = shingle_filter(stream(&[("please", 1), ("divide", 1), ("this", 1)], 0), &c);
        assert_eq!(
            out(&a),
            vec![
                row("please", 1, 1, 0, 6, "<ALPHANUM>"),
                row("please divide", 0, 2, 0, 13, "shingle"),
                row("divide", 1, 1, 7, 13, "<ALPHANUM>"),
                row("divide this", 0, 2, 7, 18, "shingle"),
                row("this", 1, 1, 14, 18, "<ALPHANUM>"),
            ]
        );
    }

    #[test]
    fn shingles_only_and_sizes_up_to_three() {
        let mut c = ShingleConfig::new(2, 3).unwrap();
        c.output_unigrams = false;
        let a = shingle_filter(stream(&[("a", 1), ("b", 1), ("c", 1), ("d", 1)], 0), &c);
        let terms: Vec<_> = a.tokens.iter().map(|t| (t.term.as_str(), t.position_increment, t.position_length)).collect();
        assert_eq!(terms, vec![("a b", 1, 1), ("a b c", 0, 2), ("b c", 1, 1), ("b c d", 0, 2), ("c d", 1, 1)]);
    }

    #[test]
    fn gaps_insert_fillers() {
        let c = ShingleConfig::new(2, 2).unwrap();
        // "a _ b": the stop word between them left a gap
        let a = shingle_filter(stream(&[("a", 1), ("b", 2)], 1), &c);
        let terms: Vec<_> = a.tokens.iter().map(|t| (t.term.as_str(), t.position_increment, t.start_offset, t.end_offset)).collect();
        assert_eq!(terms, vec![("a", 1, 0, 1), ("a _", 0, 0, 2), ("_ b", 1, 2, 3), ("b", 1, 2, 3), ("b _", 0, 2, 3)]);
        assert_eq!(a.final_position_increment, 1);
    }

    #[test]
    fn unigrams_when_no_shingles() {
        let mut c = ShingleConfig::new(2, 2).unwrap();
        c.output_unigrams = false;
        assert!(shingle_filter(stream(&[("solo", 1)], 0), &c).tokens.is_empty());
        c.output_unigrams_if_no_shingles = true;
        let a = shingle_filter(stream(&[("solo", 1)], 0), &c);
        assert_eq!(a.tokens.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), vec!["solo"]);
        let a = shingle_filter(stream(&[("a", 1), ("b", 1)], 0), &c);
        assert_eq!(a.tokens.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), vec!["a b"]);
    }

    #[test]
    fn sizes_are_checked() {
        assert_eq!(ShingleConfig::new(2, 1).unwrap_err(), "Max shingle size must be >= 2");
        assert_eq!(ShingleConfig::new(1, 2).unwrap_err(), "Min shingle size must be >= 2");
        assert_eq!(ShingleConfig::new(3, 2).unwrap_err(), "Min shingle size must be <= max shingle size");
    }
}
