// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/cz/CzechStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// CzechStemmer, the light stemmer of Dolamic and Savoy. It expects
// lowercase input with diacritics kept. Its stem filter only stems
// non-keyword tokens.

use super::util::ends_with;

fn last(s: &[u16], len: usize) -> Option<char> {
    char::from_u32(u32::from(s[len - 1]))
}

/// CzechStemmer.stem: case endings, then possessive suffixes removed, then
/// the stem normalized.
pub fn stem(term: &mut Vec<u16>) {
    let mut len = remove_case(term, term.len());
    len = remove_possessives(term, len);
    if len > 0 {
        len = normalize(term, len);
    }
    term.truncate(len);
}

const CASE_3: [&str; 25] = [
    "ech", "ich", "ích", "ého", "ěmi", "emi", "ému", "ěte", "ete", "ěti", "eti", "ího", "iho", "ími", "ímu", "imu",
    "ách", "ata", "aty", "ých", "ama", "ami", "ové", "ovi", "ými",
];

const CASE_2: [&str; 12] = ["em", "es", "ém", "ím", "ům", "at", "ám", "os", "us", "ým", "mi", "ou"];

fn remove_case(s: &[u16], len: usize) -> usize {
    let e = |suffix: &&str| ends_with(s, len, suffix);
    if len > 7 && e(&"atech") {
        return len - 5;
    }
    if len > 6 && (e(&"ětem") || e(&"etem") || e(&"atům")) {
        return len - 4;
    }
    if len > 5 && CASE_3.iter().any(e) {
        return len - 3;
    }
    if len > 4 && CASE_2.iter().any(e) {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('a' | 'e' | 'i' | 'o' | 'u' | 'ů' | 'y' | 'á' | 'é' | 'í' | 'ý' | 'ě')) {
        return len - 1;
    }
    len
}

fn remove_possessives(s: &[u16], len: usize) -> usize {
    if len > 5 && (ends_with(s, len, "ov") || ends_with(s, len, "in") || ends_with(s, len, "ův")) {
        return len - 2;
    }
    len
}

fn normalize(s: &mut [u16], len: usize) -> usize {
    if ends_with(s, len, "čt") {
        // čt -> ck
        s[len - 2] = 'c' as u16;
        s[len - 1] = 'k' as u16;
        return len;
    }
    if ends_with(s, len, "št") {
        // št -> sk
        s[len - 2] = 's' as u16;
        s[len - 1] = 'k' as u16;
        return len;
    }
    match last(s, len) {
        Some('c' | 'č') => {
            s[len - 1] = 'k' as u16;
            return len;
        }
        Some('z' | 'ž') => {
            s[len - 1] = 'h' as u16;
            return len;
        }
        _ => {}
    }
    if len > 1 && s[len - 2] == 'e' as u16 {
        // e* -> *
        s[len - 2] = s[len - 1];
        return len - 1;
    }
    if len > 2 && s[len - 2] == 'ů' as u16 {
        // *ů* -> *o*
        s[len - 2] = 'o' as u16;
    }
    len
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

    // TestCzechStemmer (through CzechAnalyzer, which lowercases; the inputs are
    // single words, none a stop word).
    #[test]
    fn masculine_nouns() {
        check(&[
            // animate, hard consonant
            ("pán", "pán"),
            ("páni", "pán"),
            ("pánové", "pán"),
            ("pána", "pán"),
            ("pánů", "pán"),
            ("pánovi", "pán"),
            ("pánům", "pán"),
            ("pány", "pán"),
            ("páne", "pán"),
            ("pánech", "pán"),
            ("pánem", "pán"),
            // inanimate, hard consonant
            ("hrad", "hrad"),
            ("hradu", "hrad"),
            ("hrade", "hrad"),
            ("hradem", "hrad"),
            ("hrady", "hrad"),
            ("hradech", "hrad"),
            ("hradům", "hrad"),
            ("hradů", "hrad"),
            // animate, soft consonant
            ("muž", "muh"),
            ("muži", "muh"),
            ("muže", "muh"),
            ("mužů", "muh"),
            ("mužům", "muh"),
            ("mužích", "muh"),
            ("mužem", "muh"),
            // inanimate, soft consonant
            ("stroj", "stroj"),
            ("stroje", "stroj"),
            ("strojů", "stroj"),
            ("stroji", "stroj"),
            ("strojům", "stroj"),
            ("strojích", "stroj"),
            ("strojem", "stroj"),
            // ending with a
            ("předseda", "předsd"),
            ("předsedové", "předsd"),
            ("předsedy", "předsd"),
            ("předsedů", "předsd"),
            ("předsedovi", "předsd"),
            ("předsedům", "předsd"),
            ("předsedu", "předsd"),
            ("předsedo", "předsd"),
            ("předsedech", "předsd"),
            ("předsedou", "předsd"),
            // ending with e
            ("soudce", "soudk"),
            ("soudci", "soudk"),
            ("soudců", "soudk"),
            ("soudcům", "soudk"),
            ("soudcích", "soudk"),
            ("soudcem", "soudk"),
        ]);
    }

    #[test]
    fn feminine_nouns() {
        check(&[
            // hard consonant
            ("kost", "kost"),
            ("kosti", "kost"),
            ("kostí", "kost"),
            ("kostem", "kost"),
            ("kostech", "kost"),
            ("kostmi", "kost"),
            // soft consonant
            ("píseň", "písň"),
            ("písně", "písn"),
            ("písni", "písn"),
            ("písněmi", "písn"),
            ("písních", "písn"),
            ("písním", "písn"),
            // ending with e
            ("růže", "růh"),
            ("růží", "růh"),
            ("růžím", "růh"),
            ("růžích", "růh"),
            ("růžemi", "růh"),
            ("růži", "růh"),
            // ending with a
            ("žena", "žn"),
            ("ženy", "žn"),
            ("žen", "žn"),
            ("ženě", "žn"),
            ("ženám", "žn"),
            ("ženu", "žn"),
            ("ženo", "žn"),
            ("ženách", "žn"),
            ("ženou", "žn"),
            ("ženami", "žn"),
        ]);
    }

    #[test]
    fn neuter_nouns() {
        check(&[
            // ending with o
            ("město", "měst"),
            ("města", "měst"),
            ("měst", "měst"),
            ("městu", "měst"),
            ("městům", "měst"),
            ("městě", "měst"),
            ("městech", "měst"),
            ("městem", "měst"),
            ("městy", "měst"),
            // ending with e
            ("moře", "moř"),
            ("moří", "moř"),
            ("mořím", "moř"),
            ("moři", "moř"),
            ("mořích", "moř"),
            ("mořem", "moř"),
            // ending with ě
            ("kuře", "kuř"),
            ("kuřata", "kuř"),
            ("kuřete", "kuř"),
            ("kuřat", "kuř"),
            ("kuřeti", "kuř"),
            ("kuřatům", "kuř"),
            ("kuřatech", "kuř"),
            ("kuřetem", "kuř"),
            ("kuřaty", "kuř"),
            // ending with í
            ("stavení", "stavn"),
            ("stavením", "stavn"),
            ("staveních", "stavn"),
            ("staveními", "stavn"),
        ]);
    }

    #[test]
    fn adjectives() {
        check(&[
            ("mladý", "mlad"),
            ("mladí", "mlad"),
            ("mladého", "mlad"),
            ("mladých", "mlad"),
            ("mladému", "mlad"),
            ("mladým", "mlad"),
            ("mladé", "mlad"),
            ("mladém", "mlad"),
            ("mladými", "mlad"),
            ("mladá", "mlad"),
            ("mladou", "mlad"),
            ("jarní", "jarn"),
            ("jarního", "jarn"),
            ("jarních", "jarn"),
            ("jarnímu", "jarn"),
            ("jarním", "jarn"),
            ("jarními", "jarn"),
        ]);
    }

    #[test]
    fn possessive() {
        // Lucene's input is "Karlův"; CzechAnalyzer lowercases it first.
        check(&[("karlův", "karl"), ("jazykový", "jazyk")]);
    }

    #[test]
    fn exceptions() {
        check(&[
            // št -> sk
            ("český", "česk"),
            ("čeští", "česk"),
            // čt -> ck
            ("anglický", "anglick"),
            ("angličtí", "anglick"),
            // z -> h
            ("kniha", "knih"),
            ("knize", "knih"),
            // ž -> h
            ("mazat", "mah"),
            ("mažu", "mah"),
            // c -> k
            ("kluk", "kluk"),
            ("kluci", "kluk"),
            ("klucích", "kluk"),
            // č -> k
            ("hezký", "hezk"),
            ("hezčí", "hezk"),
            // *ů* -> *o*
            ("hůl", "hol"),
            ("hole", "hol"),
            // e* -> *
            ("deska", "desk"),
            ("desek", "desk"),
        ]);
    }

    #[test]
    fn dont_stem() {
        check(&[("e", "e"), ("zi", "zi")]);
    }

    #[test]
    fn keyword_attribute_and_empty_term() {
        // testWithKeywordAttribute (its stemmed token) and testEmptyTerm
        check(&[("desek", "desk"), ("", "")]);
    }
}
