// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/hi/HindiStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// HindiStemmer, the light stemmer of Ramanathan and Rao: the longest suffix
// class that matches is removed, if the term is long enough for it. Its
// stem filter only stems non-keyword tokens.

use super::util::ends_with;

/// (minimum term length, units removed, suffixes), longest class first.
const CLASSES: [(usize, usize, &[&str]); 5] = [
    (7, 5, &["ाएंगी", "ाएंगे", "ाऊंगी", "ाऊंगा", "ाइयाँ", "ाइयों", "ाइयां"]),
    (6, 4, &[
        "ाएगी", "ाएगा", "ाओगी", "ाओगे", "एंगी", "ेंगी", "एंगे", "ेंगे", "ूंगी", "ूंगा", "ातीं", "नाओं", "नाएं", "ताओं",
        "ताएं", "ियाँ", "ियों", "ियां",
    ]),
    (5, 3, &[
        "ाकर", "ाइए", "ाईं", "ाया", "ेगी", "ेगा", "ोगी", "ोगे", "ाने", "ाना", "ाते", "ाती", "ाता", "तीं", "ाओं", "ाएं",
        "ुओं", "ुएं", "ुआं",
    ]),
    (4, 2, &[
        "कर", "ाओ", "िए", "ाई", "ाए", "ने", "नी", "ना", "ते", "ीं", "ती", "ता", "ाँ", "ां", "ों", "ें",
    ]),
    (3, 1, &["ो", "े", "ू", "ु", "ी", "ि", "ा"]),
];

/// HindiStemmer.stem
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

    // TestHindiStemmer
    #[test]
    fn masculine_nouns() {
        check(&[
            ("लडका", "लडक"),
            ("लडके", "लडक"),
            ("लडकों", "लडक"),
            ("गुरु", "गुर"),
            ("गुरुओं", "गुर"),
            ("दोस्त", "दोस्त"),
            ("दोस्तों", "दोस्त"),
        ]);
    }

    #[test]
    fn feminine_nouns() {
        check(&[
            ("लडकी", "लडक"),
            ("लडकियों", "लडक"),
            ("किताब", "किताब"),
            ("किताबें", "किताब"),
            ("किताबों", "किताब"),
            ("आध्यापीका", "आध्यापीक"),
            ("आध्यापीकाएं", "आध्यापीक"),
            ("आध्यापीकाओं", "आध्यापीक"),
        ]);
    }

    #[test]
    fn verbs() {
        check(&[("खाना", "खा"), ("खाता", "खा"), ("खाती", "खा"), ("खा", "खा")]);
    }

    #[test]
    fn exceptions() {
        check(&[("कठिनाइयां", "कठिन"), ("कठिन", "कठिन")]);
    }

    #[test]
    fn empty_term() {
        check(&[("", "")]);
    }
}
