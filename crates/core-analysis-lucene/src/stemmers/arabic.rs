// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/ar/ArabicStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ArabicStemmer: a light stemmer, one prefix (definite article,
// conjunction, preposition) then the common suffixes off a term. The
// ArabicStemFilter stems every term that is not a keyword, nothing more.

use super::util::delete_n;

const ALEF: u16 = 0x0627;
const BEH: u16 = 0x0628;
const TEH_MARBUTA: u16 = 0x0629;
const TEH: u16 = 0x062A;
const FEH: u16 = 0x0641;
const KAF: u16 = 0x0643;
const LAM: u16 = 0x0644;
const NOON: u16 = 0x0646;
const HEH: u16 = 0x0647;
const WAW: u16 = 0x0648;
const YEH: u16 = 0x064A;

/// The prefixes, in the order they are tried (the first that matches goes).
const PREFIXES: [&[u16]; 7] = [
    &[ALEF, LAM],
    &[WAW, ALEF, LAM],
    &[BEH, ALEF, LAM],
    &[KAF, ALEF, LAM],
    &[FEH, ALEF, LAM],
    &[LAM, LAM],
    &[WAW],
];

/// The suffixes, in the order they are tried (each that matches goes).
const SUFFIXES: [&[u16]; 10] = [
    &[HEH, ALEF],
    &[ALEF, NOON],
    &[ALEF, TEH],
    &[WAW, NOON],
    &[YEH, NOON],
    &[YEH, HEH],
    &[YEH, TEH_MARBUTA],
    &[HEH],
    &[TEH_MARBUTA],
    &[YEH],
];

/// ArabicStemmer.stem: the term's stem left in `term`.
pub fn stem(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem_prefix(term, len);
    let len = stem_suffix(term, len);
    term.truncate(len);
}

/// ArabicStemmer.stemPrefix
fn stem_prefix(s: &mut [u16], len: usize) -> usize {
    for prefix in PREFIXES {
        if starts_with_check_length(s, len, prefix) {
            return delete_n(s, 0, len, prefix.len());
        }
    }
    len
}

/// ArabicStemmer.stemSuffix
fn stem_suffix(s: &mut [u16], mut len: usize) -> usize {
    for suffix in SUFFIXES {
        if ends_with_check_length(s, len, suffix) {
            len = delete_n(s, len - suffix.len(), len, suffix.len());
        }
    }
    len
}

/// ArabicStemmer.startsWithCheckLength: wa- needs 3 chars left, the other
/// prefixes 2.
fn starts_with_check_length(s: &[u16], len: usize, prefix: &[u16]) -> bool {
    if prefix.len() == 1 && len < 4 {
        false
    } else if len < prefix.len() + 2 {
        false
    } else {
        &s[..prefix.len()] == prefix
    }
}

/// ArabicStemmer.endsWithCheckLength: every suffix needs 2 chars left.
fn ends_with_check_length(s: &[u16], len: usize, suffix: &[u16]) -> bool {
    if len < suffix.len() + 2 {
        false
    } else {
        &s[len - suffix.len()..len] == suffix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "stem of {input}");
    }

    /// TestArabicStemFilter (whitespace-tokenized single words: the stemmer
    /// step alone)
    #[test]
    fn lucene_stem_filter_tests() {
        check("الحسن", "حسن");
        check("والحسن", "حسن");
        check("بالحسن", "حسن");
        check("كالحسن", "حسن");
        check("فالحسن", "حسن");
        check("للاخر", "اخر");
        check("وحسن", "حسن");
        check("زوجها", "زوج");
        check("ساهدان", "ساهد");
        check("ساهدات", "ساهد");
        check("ساهدون", "ساهد");
        check("ساهدين", "ساهد");
        check("ساهديه", "ساهد");
        check("ساهدية", "ساهد");
        check("ساهده", "ساهد");
        check("ساهدة", "ساهد");
        check("ساهدي", "ساهد");
        check("وساهدون", "ساهد");
        check("ساهدهات", "ساهد");
        check("الو", "الو");
        check("English", "English");
        check("", "");
    }
}
