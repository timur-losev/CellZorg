// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/ru/RussianLightStemmer.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (both preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// RussianLightStemmer (Dolamic and Savoy). Its stem filter only stems
// non-keyword tokens.

use super::util::ends_with;

fn last(s: &[u16], len: usize) -> Option<char> {
    char::from_u32(u32::from(s[len - 1]))
}

/// RussianLightStemmer.stem: the case ending removed, then the stem normalized.
pub fn light(term: &mut Vec<u16>) {
    let len = remove_case(term, term.len());
    let len = normalize(term, len);
    term.truncate(len);
}

fn normalize(s: &[u16], len: usize) -> usize {
    if len > 3 {
        match last(s, len) {
            Some('ь' | 'и') => return len - 1,
            Some('н') if s[len - 2] == 'н' as u16 => return len - 1,
            _ => {}
        }
    }
    len
}

const CASE_3: [&str; 15] = [
    "иям", "иях", "оях", "ями", "оям", "оьв", "ами", "его", "ему", "ери", "ими", "ого", "ому", "ыми", "оев",
];

const CASE_2: [&str; 30] = [
    "ая", "яя", "ях", "юю", "ах", "ею", "их", "ия", "ию", "ьв", "ою", "ую", "ям", "ых", "ея", "ам", "ем", "ей",
    "ём", "ев", "ий", "им", "ое", "ой", "ом", "ов", "ые", "ый", "ым", "ми",
];

fn remove_case(s: &[u16], len: usize) -> usize {
    let e = |suffix: &&str| ends_with(s, len, suffix);
    if len > 6 && (e(&"иями") || e(&"оями")) {
        return len - 4;
    }
    if len > 5 && CASE_3.iter().any(e) {
        return len - 3;
    }
    if len > 4 && CASE_2.iter().any(e) {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('а' | 'е' | 'и' | 'о' | 'у' | 'й' | 'ы' | 'я' | 'ь')) {
        return len - 1;
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str) -> String {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        light(&mut term);
        String::from_utf16(&term).unwrap()
    }

    // Lines of Lucene's ru/rulighttestdata.zip (TestRussianLightStemFilter).
    #[test]
    fn vocabulary_lines() {
        for (input, expected) in [
            ("а", "а"),
            ("абиссинию", "абиссин"),
            ("абонемента", "абонемент"),
            ("величайшему", "величайш"),
            ("выстоять", "выстоят"),
            ("досаду", "досад"),
            ("заступаться", "заступатьс"),
            ("колокольчика", "колокольчик"),
            ("нездоровье", "нездоров"),
            ("одре", "одр"),
            ("помогу", "помог"),
            ("раскрытая", "раскрыт"),
            ("скорому", "скор"),
            ("ужаснулась", "ужаснулас"),
            ("чудовища", "чудовищ"),
            ("", ""),
        ] {
            assert_eq!(run(input), expected, "input {input}");
        }
    }

    /// Every `input\texpected` line of the vocabulary file (UTF-8; blank and `#` lines skipped,
    /// as VocabularyAssert does) at the path in env var LUCENE_VOCAB_RU_LIGHT; skipped when unset.
    #[test]
    fn vocabulary() {
        let Ok(path) = std::env::var("LUCENE_VOCAB_RU_LIGHT") else { return };
        let text = std::fs::read_to_string(&path).unwrap();
        let (mut checked, mut mismatches) = (0, Vec::new());
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut words = line.split('\t');
            let (input, expected) = (words.next().unwrap(), words.next().unwrap());
            checked += 1;
            let got = run(input);
            if got != expected {
                mismatches.push(format!("{input}: {got} != {expected}"));
            }
        }
        eprintln!("LUCENE_VOCAB_RU_LIGHT: {checked} lines, {} mismatches", mismatches.len());
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }
}
