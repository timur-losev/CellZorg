// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/en/EnglishMinimalStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// English minimal stemmer (EnglishMinimalStemFilter stems every non-keyword
// token, nothing more).

const fn u(c: char) -> u16 {
    c as u16
}

/// EnglishMinimalStemmer.stem: Harman's "S-Stemmer", a minimal plural
/// stemmer ("ies" -> "y", "es" -> "e", "s" -> "", with exceptions).
pub fn minimal(term: &mut Vec<u16>) {
    let n = term.len();
    let len = minimal_len(term, n);
    term.truncate(len);
}

fn minimal_len(s: &mut [u16], len: usize) -> usize {
    if len < 3 || s[len - 1] != u('s') {
        return len;
    }

    match char::from_u32(s[len - 2] as u32) {
        Some('u' | 's') => len,
        Some('e') => {
            if len > 3 && s[len - 3] == u('i') && s[len - 4] != u('a') && s[len - 4] != u('e') {
                s[len - 3] = u('y');
                return len - 2;
            }
            if matches!(char::from_u32(s[len - 3] as u32), Some('i' | 'a' | 'o' | 'e')) {
                return len;
            }
            // Java falls through to the default case.
            len - 1
        }
        _ => len - 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        minimal(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "{input}");
    }

    // From TestEnglishMinimalStemFilter, plus the "ies"/"es" exceptions.
    #[test]
    fn examples() {
        for (input, expected) in [
            ("queries", "query"),
            ("phrases", "phrase"),
            ("corpus", "corpus"),
            ("stress", "stress"),
            ("kings", "king"),
            ("panels", "panel"),
            ("aerodynamics", "aerodynamic"),
            ("congress", "congress"),
            ("serious", "serious"),
            ("ies", "ies"),
            ("aies", "aies"),
            ("does", "does"),
            ("ss", "ss"),
            ("", ""),
        ] {
            check(input, expected);
        }
    }
}
