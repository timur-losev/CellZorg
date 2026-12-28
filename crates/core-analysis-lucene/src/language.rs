// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/
//     ga/IrishLowerCaseFilter.java, tr/TurkishLowerCaseFilter.java, el/GreekLowerCaseFilter.java,
//     ro/{RomanianNormalizationFilter,RomanianNormalizer}.java, miscellaneous/StemmerOverrideFilter.java,
//     {ca/Catalan,ga/Irish,nl/Dutch,it/Italian}Analyzer.java (their constant sets)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The language-specific lower-casing and normalizing filters of the
// language analyzers, and the stemmer override map.
// JVM artifact: StemmerOverrideMap keeps its entries in an FST walked code
// point by code point; only the exact lookup it gives is a contract, so a
// hash map stands in for it.

use std::collections::HashMap;

use crate::core::java_general_category;
use crate::standard::{java_to_lower, Analyzed};

/// CatalanAnalyzer.DEFAULT_ARTICLES (ignoring case): its elision articles.
pub const CATALAN_ARTICLES: &[&str] = &["d", "l", "m", "n", "s", "t"];
/// ItalianAnalyzer.DEFAULT_ARTICLES (ignoring case): its elision articles.
pub const ITALIAN_ARTICLES: &[&str] = &[
    "c", "l", "all", "dall", "dell", "nell", "sull", "coll", "pell", "gl", "agl", "dagl", "degl", "negl", "sugl", "un",
    "m", "t", "s", "v", "d",
];
/// IrishAnalyzer.DEFAULT_ARTICLES (ignoring case): its elision articles.
pub const IRISH_ARTICLES: &[&str] = &["d", "m", "b"];
/// IrishAnalyzer.HYPHENATIONS (ignoring case): the prefixes StandardTokenizer
/// splits from t-athair and the like, dropped before elision.
pub const IRISH_HYPHENATIONS: &[&str] = &["h", "n", "t"];
/// DutchAnalyzer.DEFAULT_STEM_DICT: the stems its StemmerOverrideFilter
/// gives, in the order they are put.
pub const DUTCH_STEM_DICT: &[(&str, &str)] =
    &[("fiets", "fiets"), ("bromfiets", "bromfiets"), ("ei", "eier"), ("kind", "kinder")];

/// Character.NON_SPACING_MARK
const NON_SPACING_MARK: u8 = 6;

fn map_terms(mut input: Analyzed, f: impl Fn(&str) -> String) -> Analyzed {
    for t in &mut input.tokens {
        t.term = f(&t.term);
    }
    input
}

/// Character.toLowerCase(char) of each UTF-16 unit: a supplementary
/// character is two surrogates, which it leaves alone.
fn lower_units(term: &str) -> String {
    term.chars().map(|c| if (c as u32) < 0x10000 { java_to_lower(c) } else { c }).collect()
}

fn is_upper_irish_vowel(c: char) -> bool {
    matches!(c, 'A' | 'E' | 'I' | 'O' | 'U' | '\u{c1}' | '\u{c9}' | '\u{cd}' | '\u{d3}' | '\u{da}')
}

/// IrishLowerCaseFilter: an n or t before an upper-case vowel gets a
/// hyphen after it (nAthair -> n-athair); then every UTF-16 unit is
/// lower-cased.
pub fn irish_lower_case(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        let mut chars = t.chars();
        let (first, second) = (chars.next(), chars.next());
        match (first, second) {
            (Some(f @ ('n' | 't')), Some(s)) if is_upper_irish_vowel(s) => {
                format!("{f}-{}", lower_units(&t[1..]))
            }
            _ => lower_units(t),
        }
    })
}

/// TurkishLowerCaseFilter: I is dotless ı, unless a combining dot above
/// follows it among the non-spacing marks after it, which makes it i and
/// is dropped; every other code point is Character.toLowerCase'd.
pub fn turkish_lower_case(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        let chars: Vec<char> = t.chars().collect();
        let is_mark = |c: char| java_general_category(c as u32) == NON_SPACING_MARK;
        let mut out = String::with_capacity(t.len());
        let mut i_or_after = false;
        for (i, &c) in chars.iter().enumerate() {
            i_or_after = c == 'I' || (i_or_after && is_mark(c));
            if i_or_after {
                if c == '\u{307}' {
                    continue;
                }
                if c == 'I' {
                    let before_dot = chars[i + 1..].iter().take_while(|&&m| is_mark(m)).any(|&m| m == '\u{307}');
                    if before_dot {
                        out.push('i');
                    } else {
                        out.push('\u{131}');
                        i_or_after = false;
                    }
                    continue;
                }
            }
            out.push(java_to_lower(c));
        }
        out
    })
}

/// GreekLowerCaseFilter's lower case of a code point: final sigma is
/// sigma, the accented vowels lose their tonos and dialytika.
fn greek_lower(c: char) -> char {
    match c {
        '\u{3C2}' => '\u{3C3}',
        '\u{386}' | '\u{3AC}' => '\u{3B1}',
        '\u{388}' | '\u{3AD}' => '\u{3B5}',
        '\u{389}' | '\u{3AE}' => '\u{3B7}',
        '\u{38A}' | '\u{3AA}' | '\u{3AF}' | '\u{3CA}' | '\u{390}' => '\u{3B9}',
        '\u{38E}' | '\u{3AB}' | '\u{3CD}' | '\u{3CB}' | '\u{3B0}' => '\u{3C5}',
        '\u{38C}' | '\u{3CC}' => '\u{3BF}',
        '\u{38F}' | '\u{3CE}' => '\u{3C9}',
        '\u{3A2}' => '\u{3C2}',
        _ => java_to_lower(c),
    }
}

/// GreekLowerCaseFilter
pub fn greek_lower_case(input: Analyzed) -> Analyzed {
    map_terms(input, |t| t.chars().map(greek_lower).collect())
}

/// RomanianNormalizationFilter: s and t with cedilla become s and t with
/// comma below.
pub fn romanian_normalization(input: Analyzed) -> Analyzed {
    map_terms(input, |t| {
        t.chars()
            .map(|c| match c {
                '\u{15E}' => '\u{218}',
                '\u{15F}' => '\u{219}',
                '\u{162}' => '\u{21A}',
                '\u{163}' => '\u{21B}',
                c => c,
            })
            .collect()
    })
}

/// StemmerOverrideFilter.StemmerOverrideMap: the stem of a term, looked up
/// whole (each code point Character.toLowerCase'd when ignoring case).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct StemmerOverrideMap {
    stems: HashMap<String, String>,
    ignore_case: bool,
}

impl StemmerOverrideMap {
    /// StemmerOverrideFilter.Builder(ignoreCase)
    pub fn new(ignore_case: bool) -> StemmerOverrideMap {
        StemmerOverrideMap { stems: HashMap::new(), ignore_case }
    }

    fn key(&self, term: &str) -> String {
        if self.ignore_case {
            term.chars().map(java_to_lower).collect()
        } else {
            term.to_string()
        }
    }

    /// Builder.add: false, and the first stem kept, when the input is
    /// already there.
    pub fn add(&mut self, input: &str, output: &str) -> bool {
        let key = self.key(input);
        if self.stems.contains_key(&key) {
            return false;
        }
        self.stems.insert(key, output.to_string());
        true
    }

    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    pub fn get(&self, term: &str) -> Option<&str> {
        self.stems.get(&self.key(term)).map(String::as_str)
    }
}

/// StemmerOverrideFilter: a term the map has (and that is no keyword
/// already) becomes its stem and a keyword, so later stemmers leave it.
pub fn stemmer_override(mut input: Analyzed, map: &StemmerOverrideMap) -> Analyzed {
    for t in &mut input.tokens {
        if !t.keyword {
            if let Some(stem) = map.get(&t.term) {
                t.term = stem.to_string();
                t.keyword = true;
            }
        }
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::{Token, TokenType};

    fn run(f: fn(Analyzed) -> Analyzed, terms: &[&str]) -> Vec<String> {
        let tokens = terms
            .iter()
            .map(|t| Token {
                term: t.to_string(),
                start_offset: 0,
                end_offset: 0,
                position_increment: 1,
                position_length: 1,
                token_type: TokenType::Alphanum,
                keyword: false,
                payload: None,
                morph: None,
            })
            .collect();
        f(Analyzed { tokens, final_offset: 0, final_position_increment: 0, exhausted: None }).tokens.into_iter().map(|t| t.term).collect()
    }

    #[test]
    fn irish() {
        assert_eq!(run(irish_lower_case, &["nAthair", "tUISCE", "Athair", "n", "nÁ"]), ["n-athair", "t-uisce", "athair", "n", "n-á"]);
    }

    #[test]
    fn turkish() {
        // TestTurkishLowerCaseFilter: dotted and dotless capital I
        assert_eq!(run(turkish_lower_case, &["\u{130}STANBUL", "ISPARTA", "I\u{307}STANBUL", "I\u{316}\u{307}X"]), [
            "istanbul",
            "\u{131}sparta",
            "istanbul",
            "i\u{316}x"
        ]);
    }

    #[test]
    fn greek() {
        assert_eq!(run(greek_lower_case, &["ΜΆΪΟΣ", "ως"]), ["μαιοσ", "ωσ"]);
    }

    #[test]
    fn override_map() {
        let mut m = StemmerOverrideMap::new(false);
        assert!(m.add("ei", "eier"));
        assert!(!m.add("ei", "x"));
        assert_eq!(m.get("ei"), Some("eier"));
        assert_eq!(m.get("Ei"), None);
        let mut m = StemmerOverrideMap::new(true);
        m.add("Fiets", "fiets");
        assert_eq!(m.get("FIETS"), Some("fiets"));
    }
}
