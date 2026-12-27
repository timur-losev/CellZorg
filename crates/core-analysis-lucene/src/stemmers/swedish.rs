// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/sv/{SwedishLightStemmer,SwedishMinimalStemmer}.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (both preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// SwedishLightStemmer and SwedishMinimalStemmer. Their stem filters only
// stem non-keyword tokens.

use super::util::ends_with;

fn last(s: &[u16], len: usize) -> Option<char> {
    char::from_u32(u32::from(s[len - 1]))
}

/// SwedishLightStemmer.stem
pub fn light(term: &mut Vec<u16>) {
    let len = light_len(term);
    term.truncate(len);
}

fn light_len(s: &[u16]) -> usize {
    let mut len = s.len();
    if len > 4 && s[len - 1] == 's' as u16 {
        len -= 1;
    }
    let e = |suffix: &str| ends_with(s, len, suffix);

    if len > 7 && (e("elser") || e("heten")) {
        return len - 5;
    }
    if len > 6
        && (e("arne") || e("erna") || e("ande") || e("else") || e("aste") || e("orna") || e("aren"))
    {
        return len - 4;
    }
    if len > 5 && (e("are") || e("ast") || e("het")) {
        return len - 3;
    }
    if len > 4 && (e("ar") || e("er") || e("or") || e("en") || e("at") || e("te") || e("et")) {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('t' | 'a' | 'e' | 'n')) {
        return len - 1;
    }
    len
}

/// SwedishMinimalStemmer.stem: the common noun plural suffixes only.
pub fn minimal(term: &mut Vec<u16>) {
    let len = minimal_len(term);
    term.truncate(len);
}

fn minimal_len(s: &[u16]) -> usize {
    let mut len = s.len();
    if len > 4 && s[len - 1] == 's' as u16 {
        len -= 1;
    }
    let e = |suffix: &str| ends_with(s, len, suffix);

    if len > 6 && (e("arne") || e("erna") || e("arna") || e("orna") || e("aren")) {
        return len - 4;
    }
    if len > 5 && e("are") {
        return len - 3;
    }
    if len > 4 && (e("ar") || e("at") || e("er") || e("et") || e("or") || e("en")) {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('a' | 'e' | 'n')) {
        return len - 1;
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&mut Vec<u16>), input: &str) -> String {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        f(&mut term);
        String::from_utf16(&term).unwrap()
    }

    fn check(f: fn(&mut Vec<u16>), pairs: &[(&str, &str)]) {
        for (input, expected) in pairs {
            assert_eq!(run(f, input), *expected, "input {input}");
        }
    }

    // Lines of Lucene's sv/svlighttestdata.zip (TestSwedishLightStemFilter).
    #[test]
    fn light_vocabulary_lines() {
        check(light, &[
            ("a", "a"),
            ("aaele", "aael"),
            ("aah", "aah"),
            ("beskuggades", "beskuggad"),
            ("diciplars", "dicipl"),
            ("flöjlande", "flöjl"),
            ("hedersmannen", "hedersmann"),
            ("mamsen", "mams"),
            ("nöje", "nöj"),
            ("punktligt", "punktlig"),
            ("spatserat", "spatser"),
            ("ungdomsfröjders", "ungdomsfröjd"),
            ("vunna", "vunn"),
            ("", ""),
        ]);
    }

    // Lines of Lucene's sv/minimal.txt (TestSwedishMinimalStemFilter).
    #[test]
    fn minimal_vocabulary_lines() {
        check(minimal, &[
            ("bilarnas", "bil"),
            ("pojkarna", "pojk"),
            ("flaskorna", "flask"),
            ("bakelserna", "bakels"),
            ("partierna", "parti"),
            ("horn", "hor"),
            ("hornet", "horn"),
            ("bagare", "bag"),
            ("hjärtat", "hjärt"),
            ("hjärtana", "hjärtan"),
            ("nnn", "nnn"),
            ("årets", "året"),
            ("grann", "gran"),
            ("gran", "gra"),
            ("starar", "star"),
            ("måste", "måst"),
            ("änderna", "änd"),
            ("", ""),
        ]);
    }

    /// Every `input\texpected` line of a Lucene vocabulary file (UTF-8; blank and `#` lines
    /// skipped, as VocabularyAssert does) at the path in env var `var`; skipped when unset.
    fn vocabulary(var: &str, f: fn(&mut Vec<u16>)) {
        let Ok(path) = std::env::var(var) else { return };
        let text = std::fs::read_to_string(&path).unwrap();
        let (mut checked, mut mismatches) = (0, Vec::new());
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut words = line.split('\t');
            let (input, expected) = (words.next().unwrap(), words.next().unwrap());
            checked += 1;
            let got = run(f, input);
            if got != expected {
                mismatches.push(format!("{input}: {got} != {expected}"));
            }
        }
        eprintln!("{var}: {checked} lines, {} mismatches", mismatches.len());
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }

    #[test]
    fn vocabularies() {
        vocabulary("LUCENE_VOCAB_SV_LIGHT", light);
        vocabulary("LUCENE_VOCAB_SV_MINIMAL", minimal);
    }
}
