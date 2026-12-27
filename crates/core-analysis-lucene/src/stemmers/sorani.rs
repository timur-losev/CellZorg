// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/ckb/SoraniStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// SoraniStemmer: a light stemmer for Sorani Kurdish (postpositions,
// possessives, then one definiteness/number suffix). The SoraniStemFilter
// stems every term that is not a keyword, nothing more.

use super::util::ends_with;

/// SoraniStemmer.stem: the term's stem left in `term`.
pub fn stem(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem_len(term, len);
    term.truncate(len);
}

fn stem_len(s: &[u16], mut len: usize) -> usize {
    // postposition
    if len > 5 && ends_with(s, len, "دا") {
        len -= 2;
    } else if len > 4 && ends_with(s, len, "نا") {
        len -= 1;
    } else if len > 6 && ends_with(s, len, "ەوە") {
        len -= 3;
    }

    // possessive pronoun
    if len > 6 && (ends_with(s, len, "مان") || ends_with(s, len, "یان") || ends_with(s, len, "تان")) {
        len -= 3;
    }

    // indefinite singular ezafe
    if len > 6 && ends_with(s, len, "ێکی") {
        return len - 3;
    } else if len > 7 && ends_with(s, len, "یەکی") {
        return len - 4;
    }
    // indefinite singular
    if len > 5 && ends_with(s, len, "ێک") {
        len - 2
    } else if len > 6 && ends_with(s, len, "یەک") {
        len - 3
    }
    // definite singular
    else if len > 6 && ends_with(s, len, "ەکە") {
        len - 3
    } else if len > 5 && ends_with(s, len, "کە") {
        len - 2
    }
    // definite plural
    else if len > 7 && ends_with(s, len, "ەکان") {
        len - 4
    } else if len > 6 && ends_with(s, len, "کان") {
        len - 3
    }
    // indefinite plural ezafe
    else if len > 7 && ends_with(s, len, "یانی") {
        len - 4
    } else if len > 6 && ends_with(s, len, "انی") {
        len - 3
    }
    // indefinite plural
    else if len > 6 && ends_with(s, len, "یان") {
        len - 3
    } else if len > 5 && ends_with(s, len, "ان") {
        len - 2
    }
    // demonstrative plural
    else if len > 7 && ends_with(s, len, "یانە") {
        len - 4
    } else if len > 6 && ends_with(s, len, "انە") {
        len - 3
    }
    // demonstrative singular
    else if len > 5 && (ends_with(s, len, "ایە") || ends_with(s, len, "ەیە")) {
        len - 2
    } else if len > 4 && ends_with(s, len, "ە") {
        len - 1
    }
    // absolute singular ezafe
    else if len > 4 && ends_with(s, len, "ی") {
        len - 1
    } else {
        len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{Chain, TokenFilter, Tokenizer};

    /// The single term of `chain` over `input`, stemmed.
    fn stemmed(chain: &Chain, input: &str) -> String {
        let tokens = chain.analyze(input).tokens;
        assert_eq!(tokens.len(), 1, "one term for {input:?}");
        let mut term: Vec<u16> = tokens[0].term.encode_utf16().collect();
        stem(&mut term);
        String::from_utf16(&term).unwrap()
    }

    /// TestSoraniStemFilter, through SoraniAnalyzer's chain up to the stem
    /// filter (StandardTokenizer, SoraniNormalizationFilter,
    /// LowerCaseFilter; the digit and stop filters change none of these).
    #[test]
    fn lucene_stem_filter_tests() {
        let chain = Chain::new(
            Tokenizer::Standard { max_token_length: 255 },
            vec![TokenFilter::SoraniNormalization, TokenFilter::LowerCase],
        );
        let cases = [
            ("پیاوێک", "پیاو"),
            ("دەرگایەک", "دەرگا"),
            ("پیاوەكە", "پیاو"),
            ("دەرگاكە", "دەرگا"),
            ("کتاویە", "کتاوی"),
            ("دەرگایە", "دەرگا"),
            ("پیاوان", "پیاو"),
            ("دەرگایان", "دەرگا"),
            ("پیاوەکان", "پیاو"),
            ("دەرگاکان", "دەرگا"),
            ("پیاوانە", "پیاو"),
            ("دەرگایانە", "دەرگا"),
            ("هۆتیلی", "هۆتیل"),
            ("هۆتیلێکی", "هۆتیل"),
            ("هۆتیلانی", "هۆتیل"),
            ("دوورەوە", "دوور"),
            ("نیوەشەودا", "نیوەشەو"),
            ("سۆرانا", "سۆران"),
            ("پارەمان", "پارە"),
            ("پارەتان", "پارە"),
            ("پارەیان", "پارە"),
        ];
        for (input, expected) in cases {
            assert_eq!(stemmed(&chain, input), expected, "stem of {input}");
        }
        let mut empty = Vec::new();
        stem(&mut empty);
        assert!(empty.is_empty());
    }

    /// TestSoraniStemFilter.testVocabulary over the extracted testdata.txt
    /// of ckbtestdata.zip, its path in CKB_VOCABULARY (skipped when unset):
    /// a lower-casing whitespace tokenizer, SoraniNormalizationFilter, then
    /// the stemmer.
    #[test]
    fn vocabulary() {
        let Ok(path) = std::env::var("CKB_VOCABULARY") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        let chain = Chain::new(
            Tokenizer::Whitespace { max_token_length: 255 },
            vec![TokenFilter::LowerCase, TokenFilter::SoraniNormalization],
        );
        let mut checked = 0;
        let mut failures = Vec::new();
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut words = line.split('\t');
            let (input, expected) = (words.next().unwrap(), words.next().unwrap());
            let got = stemmed(&chain, input);
            if got != expected {
                failures.push(format!("{input} -> {got}, expected {expected}"));
            }
            checked += 1;
        }
        let shown = &failures[..failures.len().min(20)];
        assert!(failures.is_empty(), "{} of {checked} failed: {shown:?}", failures.len());
        eprintln!("ckb vocabulary: {checked} words checked");
    }
}
