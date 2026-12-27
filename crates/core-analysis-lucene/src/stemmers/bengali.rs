// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/bn/BengaliStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// BengaliStemmer (after Sengupta and Chaudhuri): the longest suffix class
// that matches is removed, if the term is long enough for it. Its stem
// filter only stems non-keyword tokens.
//
// The suffixes are copied unit for unit from the Java source. Several hold
// the precomposed YYA U+09DF, written `\u{9DF}` here: editors and tools
// that normalize to NFC turn it into U+09AF U+09BC, which would not match.

use super::util::ends_with;

/// (minimum term length, units removed, suffixes), longest class first.
const CLASSES: [(usize, usize, &[&str]); 8] = [
    (10, 8, &["ি\u{9DF}াছিলাম", "িতেছিলাম", "িতেছিলেন", "ইতেছিলেন", "ি\u{9DF}াছিলেন", "ই\u{9DF}াছিলেন"]),
    (9, 7, &["িতেছিলি", "িতেছিলে", "ি\u{9DF}াছিলা", "ি\u{9DF}াছিলে", "িতেছিলা", "ি\u{9DF}াছিলি", "\u{9DF}েদেরকে"]),
    (8, 6, &["িতেছিস", "িতেছেন", "ি\u{9DF}াছিস", "ি\u{9DF}াছেন", "েছিলাম", "েছিলেন", "েদেরকে"]),
    (7, 5, &[
        "িতেছি", "িতেছা", "িতেছে", "ছিলাম", "ছিলেন", "ি\u{9DF}াছি", "ি\u{9DF}াছা", "ি\u{9DF}াছে",
        "েছিলে", "েছিলা", "\u{9DF}েদের", "দেরকে",
    ]),
    (6, 4, &[
        "িলাম", "িলেন", "িতাম", "িতেন", "িবেন", "ছিলি", "ছিলে", "ছিলা", "তেছে", "িতেছ", "খানা", "খানি", "গুলো", "গুলি",
        "\u{9DF}েরা", "েদের",
    ]),
    (5, 3, &[
        "লাম", "িলি", "ইলি", "িলে", "ইলে", "লেন", "িলা", "ইলা", "তাম", "িতি", "ইতি", "িতে", "ইতে", "তেন", "িতা", "িবা",
        "ইবা", "িবি", "ইবি", "বেন", "িবে", "ইবে", "ছেন",
        "\u{9DF}োন", "\u{9DF}ের", "েরা", "দের",
    ]),
    (4, 2, &[
        "িস", "েন", "লি", "লে", "লা", "তি", "তে", "তা", "বি", "বে", "বা", "ছি", "ছা", "ছে", "ুন", "ুক", "টা", "টি", "নি",
        "ের", "তে", "রা", "কে",
    ]),
    (3, 1, &["ি", "ী", "া", "ো", "ে", "ব", "ত"]),
];

/// BengaliStemmer.stem
pub fn stem(term: &mut Vec<u16>) {
    let len = term.len();
    for (min_len, cut, suffixes) in CLASSES {
        if len >= min_len && suffixes.iter().any(|suffix| ends_with(term, len, suffix)) {
            term.truncate(len - cut);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(pairs: &[(&str, &str)]) {
        for (input, expected) in pairs {
            let mut term: Vec<u16> = input.encode_utf16().collect();
            stem(&mut term);
            assert_eq!(String::from_utf16(&term).unwrap(), *expected, "input {input}");
        }
    }

    // TestBengaliStemmer
    #[test]
    fn verbs_in_shadhu_form() {
        check(&[("করেছিলাম", "কর"), ("করিতেছিলে", "কর"), ("খাইতাম", "খাই"), ("যাইবে", "যা")]);
    }

    #[test]
    fn verbs_in_cholito_form() {
        check(&[
            ("করছিলাম", "কর"),
            ("করছিলে", "কর"),
            ("করতাম", "কর"),
            ("যাব", "যা"),
            ("যাবে", "যা"),
            ("করি", "কর"),
            ("করো", "কর"),
        ]);
    }

    #[test]
    fn nouns() {
        check(&[
            ("মে\u{9DF}েরা", "মে"),
            ("মে\u{9DF}েদেরকে", "মে"),
            ("মে\u{9DF}েদের", "মে"),
            ("একটি", "এক"),
            ("মানুষগুলি", "মানুষ"),
        ]);
    }

    #[test]
    fn empty_term() {
        check(&[("", "")]);
    }
}
