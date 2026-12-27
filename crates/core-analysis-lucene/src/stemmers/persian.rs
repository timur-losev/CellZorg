// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/fa/PersianStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// PersianStemmer: the common suffixes off a term, each in turn. The
// PersianStemFilter stems every term that is not a keyword, nothing more.

use super::util::delete_n;

const ALEF: u16 = 0x0627;
const HEH: u16 = 0x0647;
const TEH: u16 = 0x062A;
const REH: u16 = 0x0631;
const NOON: u16 = 0x0646;
const YEH: u16 = 0x064A;
/// ZERO WIDTH NON-JOINER
const ZWNJ: u16 = 0x200C;

/// The suffixes, in the order they are tried (each that matches goes).
const SUFFIXES: [&[u16]; 8] = [
    &[ALEF, TEH],
    &[ALEF, NOON],
    &[TEH, REH, YEH, NOON],
    &[TEH, REH],
    &[YEH, YEH],
    &[YEH],
    &[HEH, ALEF],
    &[ZWNJ],
];

/// PersianStemmer.stem: the term's stem left in `term`.
pub fn stem(term: &mut Vec<u16>) {
    let mut len = term.len();
    for suffix in SUFFIXES {
        // endsWithCheckLength: every suffix needs 2 chars left
        if len >= suffix.len() + 2 && &term[len - suffix.len()..len] == suffix {
            len = delete_n(term, len - suffix.len(), len, suffix.len());
        }
    }
    term.truncate(len);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "stem of {input}");
    }

    /// TestPersianStemFilter. Its MockTokenizer lower-cases, so "English"
    /// reaches the stemmer as "english".
    #[test]
    fn lucene_stem_filter_tests() {
        check("دوستان", "دوست");
        check("كتابها", "كتاب");
        check("جامدات", "جامد");
        check("عليرضايي", "عليرضا");
        check("شادماني", "شادمان");
        check("باحالتر", "باحال");
        check("خوبترين", "خوب");
        check("كباب", "كباب");
        check("english", "english");
        check("", "");
    }
}
