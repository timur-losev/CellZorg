// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/compound/CompoundWordTokenFilterBase.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/compound/DictionaryCompoundWordTokenFilter.java
//   lucene/analysis/common/src/test/org/apache/lucene/analysis/compound/TestCompoundWordTokenFilter.java (tests)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// DictionaryCompoundWordTokenFilter: every input token passes through as is;
// a token of at least minWordSize UTF-16 units is followed by the dictionary
// words found inside it (brute force over every start and length, in UTF-16
// units), each with position increment 0.
//
// Contract vs. JVM artifact: the subwords are emitted by restoreState of the
// original token's captured state, then term, offsets and position increment
// set - so a subword keeps every other attribute of the original (type,
// position length, keyword flag) and its offsets are the original token's
// own (not the subword's span: see SOLR-2891 in the tests). That is contract
// and kept; the captured State and the LinkedList queue are JVM artifacts.
// The filter has no end() of its own: the input's end() state passes through.
// The hyphenation filter (HyphenationCompoundWordTokenFilter) is not ported.

use crate::chain::CharArraySet;
use crate::standard::{Analyzed, Token};

/// CompoundWordTokenFilterBase.DEFAULT_MIN_WORD_SIZE
pub const DEFAULT_MIN_WORD_SIZE: i32 = 5;
/// CompoundWordTokenFilterBase.DEFAULT_MIN_SUBWORD_SIZE
pub const DEFAULT_MIN_SUBWORD_SIZE: i32 = 2;
/// CompoundWordTokenFilterBase.DEFAULT_MAX_SUBWORD_SIZE
pub const DEFAULT_MAX_SUBWORD_SIZE: i32 = 15;

/// The options of DictionaryCompoundWordTokenFilter's constructors. The
/// Default is the two-argument constructor's: the size defaults, both
/// longest-match options off. (Lucene's own factory defaults both options
/// to true; a caller's factory sets them as its configuration says.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompoundConfig {
    /// only tokens of at least this many UTF-16 units are decomposed
    pub min_word_size: i32,
    /// subwords of fewer UTF-16 units are not looked up
    pub min_subword_size: i32,
    /// subwords of more UTF-16 units are not looked up
    pub max_subword_size: i32,
    /// onlyLongestMatch (deprecated in Lucene): at each start, only the
    /// longest dictionary word found
    pub only_longest_match: bool,
    /// onlyLongestMatchIgnoreSubwords: the longest match at a start, and the
    /// next start is after it (implies only_longest_match)
    pub only_longest_match_ignore_subwords: bool,
}

impl Default for CompoundConfig {
    fn default() -> Self {
        CompoundConfig {
            min_word_size: DEFAULT_MIN_WORD_SIZE,
            min_subword_size: DEFAULT_MIN_SUBWORD_SIZE,
            max_subword_size: DEFAULT_MAX_SUBWORD_SIZE,
            only_longest_match: false,
            only_longest_match_ignore_subwords: false,
        }
    }
}

impl CompoundConfig {
    /// The checks of CompoundWordTokenFilterBase's constructor
    /// (IllegalArgumentException messages).
    pub fn check(&self) -> Result<(), String> {
        if self.min_word_size < 0 {
            return Err("minWordSize cannot be negative".into());
        }
        if self.min_subword_size < 0 {
            return Err("minSubwordSize cannot be negative".into());
        }
        if self.max_subword_size < 0 {
            return Err("maxSubwordSize cannot be negative".into());
        }
        Ok(())
    }
}

/// The dictionary words inside a term, in emission order
/// (DictionaryCompoundWordTokenFilter.decompose).
fn decompose(units: &[u16], dictionary: &CharArraySet, config: &CompoundConfig) -> Vec<String> {
    let only_longest_match = config.only_longest_match || config.only_longest_match_ignore_subwords;
    let len = units.len() as i64;
    let min = config.min_subword_size as i64;
    let max = config.max_subword_size as i64;
    let mut out = Vec::new();
    let mut i = 0i64;
    while i <= len - min {
        let mut longest: Option<(String, i64)> = None;
        let mut j = min;
        while j <= max {
            if i + j > len {
                break;
            }
            let slice = &units[i as usize..(i + j) as usize];
            // dictionary.contains(buffer, i, j): a range that splits a
            // surrogate pair is no String; no dictionary word (a String)
            // equals it, ignoring case or not, so it is not contained.
            if let Ok(word) = String::from_utf16(slice) {
                if dictionary.contains(&word) {
                    if only_longest_match {
                        // j only grows: a later match is the longer one
                        if longest.as_ref().map_or(true, |(_, l)| *l < j) {
                            longest = Some((word, j));
                        }
                    } else {
                        out.push(word);
                    }
                }
            }
            j += 1;
        }
        if let Some((word, l)) = longest {
            out.push(word);
            if config.only_longest_match_ignore_subwords {
                i += l - 1;
            }
        }
        i += 1;
    }
    out
}

/// DictionaryCompoundWordTokenFilter(input, dictionary, minWordSize,
/// minSubwordSize, maxSubwordSize, onlyLongestMatch,
/// onlyLongestMatchIgnoreSubwords). `config` must pass `check`. The
/// dictionary is matched as given (a caller wanting case-insensitive
/// matching builds it ignoring case, as Lucene's factories do).
pub fn dictionary_compound_filter(input: Analyzed, dictionary: &CharArraySet, config: &CompoundConfig) -> Analyzed {
    if let Err(e) = config.check() {
        panic!("{e}");
    }
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for t in input.tokens {
        let units: Vec<u16> = t.term.encode_utf16().collect();
        let subwords = if units.len() as i64 >= config.min_word_size as i64 {
            decompose(&units, dictionary, config)
        } else {
            Vec::new()
        };
        let original = t.clone();
        tokens.push(t);
        for term in subwords {
            tokens.push(Token { term, position_increment: 0, ..original.clone() });
        }
    }
    Analyzed { tokens, final_offset: input.final_offset, final_position_increment: input.final_position_increment, exhausted: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::TokenType;

    /// makeDictionary: a CharArraySet ignoring case
    fn dict(words: &[&str]) -> CharArraySet {
        CharArraySet::new(words.iter().copied(), true)
    }

    /// MockTokenizer(WHITESPACE, false): tokens split on ' ', end() state
    /// at the end of the text, posInc 0.
    fn whitespace(text: &str) -> Analyzed {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut tokens = Vec::new();
        let mut start = None;
        for i in 0..=units.len() {
            let space = i == units.len() || units[i] == b' ' as u16;
            match (space, start) {
                (true, Some(s)) => {
                    tokens.push(Token {
                        term: String::from_utf16(&units[s..i]).unwrap(),
                        start_offset: s,
                        end_offset: i,
                        position_increment: 1,
                        position_length: 1,
                        token_type: TokenType::Word,
                        keyword: false,
                        payload: None,
                        morph: None,
                    });
                    start = None;
                }
                (false, None) => start = Some(i),
                _ => {}
            }
        }
        Analyzed { tokens, final_offset: units.len(), final_position_increment: 0, exhausted: None }
    }

    fn terms(a: &Analyzed) -> Vec<&str> {
        a.tokens.iter().map(|t| t.term.as_str()).collect()
    }

    fn starts(a: &Analyzed) -> Vec<usize> {
        a.tokens.iter().map(|t| t.start_offset).collect()
    }

    fn ends(a: &Analyzed) -> Vec<usize> {
        a.tokens.iter().map(|t| t.end_offset).collect()
    }

    fn incs(a: &Analyzed) -> Vec<u32> {
        a.tokens.iter().map(|t| t.position_increment).collect()
    }

    fn config(only_longest_match: bool, only_longest_match_ignore_subwords: bool) -> CompoundConfig {
        CompoundConfig { only_longest_match, only_longest_match_ignore_subwords, ..CompoundConfig::default() }
    }

    #[test]
    fn dumb_compound_words_se() {
        // testDumbCompoundWordsSE
        let d = dict(&[
            "Bil", "Dörr", "Motor", "Tak", "Borr", "Slag", "Hammar", "Pelar", "Glas", "Ögon", "Fodral", "Bas", "Fiol",
            "Makare", "Gesäll", "Sko", "Vind", "Rute", "Torkare", "Blad",
        ]);
        let out = dictionary_compound_filter(
            whitespace(
                "Bildörr Bilmotor Biltak Slagborr Hammarborr Pelarborr Glasögonfodral Basfiolsfodral \
                 Basfiolsfodralmakaregesäll Skomakare Vindrutetorkare Vindrutetorkarblad abba",
            ),
            &d,
            &CompoundConfig::default(),
        );
        assert_eq!(
            terms(&out),
            [
                "Bildörr", "Bil", "dörr", "Bilmotor", "Bil", "motor", "Biltak", "Bil", "tak", "Slagborr", "Slag",
                "borr", "Hammarborr", "Hammar", "borr", "Pelarborr", "Pelar", "borr", "Glasögonfodral", "Glas",
                "ögon", "fodral", "Basfiolsfodral", "Bas", "fiol", "fodral", "Basfiolsfodralmakaregesäll", "Bas",
                "fiol", "fodral", "makare", "gesäll", "Skomakare", "Sko", "makare", "Vindrutetorkare", "Vind",
                "rute", "torkare", "Vindrutetorkarblad", "Vind", "rute", "blad", "abba",
            ]
        );
        assert_eq!(
            starts(&out),
            [
                0, 0, 0, 8, 8, 8, 17, 17, 17, 24, 24, 24, 33, 33, 33, 44, 44, 44, 54, 54, 54, 54, 69, 69, 69, 69, 84,
                84, 84, 84, 84, 84, 111, 111, 111, 121, 121, 121, 121, 137, 137, 137, 137, 156,
            ]
        );
        assert_eq!(
            ends(&out),
            [
                7, 7, 7, 16, 16, 16, 23, 23, 23, 32, 32, 32, 43, 43, 43, 53, 53, 53, 68, 68, 68, 68, 83, 83, 83, 83,
                110, 110, 110, 110, 110, 110, 120, 120, 120, 136, 136, 136, 136, 155, 155, 155, 155, 160,
            ]
        );
        assert_eq!(
            incs(&out),
            [
                1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0,
                0, 1, 0, 0, 0, 1, 0, 0, 0, 1,
            ]
        );
        assert_eq!((out.final_offset, out.final_position_increment), (160, 0));
    }

    #[test]
    fn dumb_compound_words_se_longest_match() {
        // testDumbCompoundWordsSELongestMatch
        let d = dict(&[
            "Bil", "Dörr", "Motor", "Tak", "Borr", "Slag", "Hammar", "Pelar", "Glas", "Ögon", "Fodral", "Bas",
            "Fiols", "Makare", "Gesäll", "Sko", "Vind", "Rute", "Torkare", "Blad", "Fiolsfodral",
        ]);
        let out = dictionary_compound_filter(whitespace("Basfiolsfodralmakaregesäll"), &d, &config(true, false));
        assert_eq!(terms(&out), ["Basfiolsfodralmakaregesäll", "Bas", "fiolsfodral", "fodral", "makare", "gesäll"]);
        assert_eq!(starts(&out), [0; 6]);
        assert_eq!(ends(&out), [26; 6]);
        assert_eq!(incs(&out), [1, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn token_ending_with_word_component_of_minimum_length() {
        // testTokenEndingWithWordComponentOfMinimumLength
        let out = dictionary_compound_filter(whitespace("abcdef"), &dict(&["ab", "cd", "ef"]), &config(false, false));
        assert_eq!(terms(&out), ["abcdef", "ab", "cd", "ef"]);
        assert_eq!(starts(&out), [0; 4]);
        assert_eq!(ends(&out), [6; 4]);
        assert_eq!(incs(&out), [1, 0, 0, 0]);
    }

    #[test]
    fn word_component_with_less_than_minimum_length() {
        // testWordComponentWithLessThanMinimumLength
        let out = dictionary_compound_filter(whitespace("abcdefg"), &dict(&["abc", "d", "efg"]), &config(false, false));
        assert_eq!(terms(&out), ["abcdefg", "abc", "efg"]);
        assert_eq!(starts(&out), [0; 3]);
        assert_eq!(ends(&out), [7; 3]);
        assert_eq!(incs(&out), [1, 0, 0]);
    }

    #[test]
    fn reset() {
        // testReset: a fresh stream decomposes from the start again
        let d = dict(&["Rind", "Fleisch", "Draht", "Schere", "Gesetz", "Aufgabe", "Überwachung"]);
        for _ in 0..2 {
            let out = dictionary_compound_filter(whitespace("Rindfleischüberwachungsgesetz"), &d, &config(false, false));
            assert_eq!(&terms(&out)[..2], ["Rindfleischüberwachungsgesetz", "Rind"]);
        }
    }

    #[test]
    fn retain_attributes() {
        // testRetainMockAttribute: the subwords keep the original's other
        // attributes (here: type, position length, keyword flag)
        let mut input = whitespace("abcdefg");
        input.tokens[0].token_type = TokenType::Alphanum;
        input.tokens[0].position_length = 3;
        input.tokens[0].keyword = true;
        let out = dictionary_compound_filter(input, &dict(&["abc", "d", "efg"]), &config(false, false));
        assert_eq!(out.tokens.len(), 3);
        for t in &out.tokens {
            assert_eq!((t.token_type, t.position_length, t.keyword), (TokenType::Alphanum, 3, true));
        }
    }

    #[test]
    fn invalid_offsets() {
        // testInvalidOffsets (SOLR-2891): "banküberfall" through a
        // MappingCharFilter ü -> ue; the offsets are the original token's
        let mut input = whitespace("bankueberfall");
        input.tokens[0].end_offset = 12;
        input.final_offset = 12;
        let out = dictionary_compound_filter(input, &dict(&["fall"]), &CompoundConfig::default());
        assert_eq!(terms(&out), ["bankueberfall", "fall"]);
        assert_eq!(starts(&out), [0, 0]);
        assert_eq!(ends(&out), [12, 12]);
    }

    #[test]
    fn empty_term() {
        // testEmptyTerm (KeywordTokenizer over "")
        let input = Analyzed {
            tokens: vec![Token {
                term: String::new(),
                start_offset: 0,
                end_offset: 0,
                position_increment: 1,
                position_length: 1,
                token_type: TokenType::Word,
                keyword: false,
                payload: None,
                morph: None,
            }],
            final_offset: 0,
            final_position_increment: 0,
            exhausted: None,
        };
        let d = dict(&["a", "e", "i", "o", "u", "y", "bc", "def"]);
        let out = dictionary_compound_filter(input, &d, &CompoundConfig::default());
        assert_eq!(terms(&out), [""]);
    }

    #[test]
    fn decompounding_with_consuming_chars() {
        // testDecompoundingWithConsumingChars
        let d = dict(&["wein", "schwein", "fleisch"]);
        let out = dictionary_compound_filter(whitespace("schweinefleisch"), &d, &config(true, true));
        assert_eq!(terms(&out), ["schweinefleisch", "schwein", "fleisch"]);
    }

    #[test]
    fn decompounding_with_consuming_chars_2() {
        // testDecompoundingWithConsumingChars2
        let d = dict(&["waffe", "affe", "kampf"]);
        let out = dictionary_compound_filter(whitespace("nahkampfwaffen"), &d, &config(true, true));
        assert_eq!(terms(&out), ["nahkampfwaffen", "kampf", "waffe"]);
    }

    #[test]
    fn ignore_subwords_alone_implies_longest_match() {
        // onlyLongestMatchIgnoreSubwords without onlyLongestMatch (the
        // six-argument constructor): the same as both
        let d = dict(&["wein", "schwein", "fleisch"]);
        let out = dictionary_compound_filter(whitespace("schweinefleisch"), &d, &config(false, true));
        assert_eq!(terms(&out), ["schweinefleisch", "schwein", "fleisch"]);
        let out = dictionary_compound_filter(whitespace("schweinefleisch"), &d, &config(true, false));
        assert_eq!(terms(&out), ["schweinefleisch", "schwein", "wein", "fleisch"]);
    }

    #[test]
    fn split_surrogate_pair_is_not_a_word() {
        // a subword range never matches half a surrogate pair; whole pairs do
        let d = dict(&["😀ab"]);
        let out = dictionary_compound_filter(whitespace("x😀abyz"), &d, &CompoundConfig::default());
        assert_eq!(terms(&out), ["x😀abyz", "😀ab"]);
    }

    #[test]
    fn config_checked() {
        let bad = |f: fn(&mut CompoundConfig)| {
            let mut c = CompoundConfig::default();
            f(&mut c);
            c.check().unwrap_err()
        };
        assert_eq!(bad(|c| c.min_word_size = -1), "minWordSize cannot be negative");
        assert_eq!(bad(|c| c.min_subword_size = -1), "minSubwordSize cannot be negative");
        assert_eq!(bad(|c| c.max_subword_size = -1), "maxSubwordSize cannot be negative");
    }
}
