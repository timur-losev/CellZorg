// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/no/{NorwegianLightStemmer,NorwegianMinimalStemmer}.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (both preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// NorwegianLightStemmer and NorwegianMinimalStemmer, for Bokmål, Nynorsk
// or both. Their stem filters (NorwegianLightStemFilter,
// NorwegianMinimalStemFilter) only stem non-keyword tokens; Lucene's
// default flags there are BOKMAAL.

use super::util::ends_with;

/// NorwegianLightStemmer.BOKMAAL: strip Bokmål-specific endings.
pub const BOKMAAL: u8 = 1;
/// NorwegianLightStemmer.NYNORSK: strip Nynorsk-specific endings.
pub const NYNORSK: u8 = 2;

/// The (useBokmaal, useNynorsk) pair of the stemmer constructors, which
/// reject flags outside 1..=3 with IllegalArgumentException("invalid flags").
fn languages(flags: u8) -> (bool, bool) {
    assert!(flags > 0 && flags <= BOKMAAL + NYNORSK, "invalid flags");
    ((flags & BOKMAAL) != 0, (flags & NYNORSK) != 0)
}

fn last(s: &[u16], len: usize) -> Option<char> {
    char::from_u32(u32::from(s[len - 1]))
}

/// NorwegianLightStemmer.stem with `flags` (BOKMAAL, NYNORSK or both).
pub fn light(term: &mut Vec<u16>, flags: u8) {
    let len = light_len(term, flags);
    term.truncate(len);
}

fn light_len(s: &[u16], flags: u8) -> usize {
    let (bokmaal, nynorsk) = languages(flags);
    let mut len = s.len();
    // possessive -s (bilens -> bilen), then go on
    if len > 4 && s[len - 1] == 's' as u16 {
        len -= 1;
    }
    let e = |suffix: &str| ends_with(s, len, suffix);

    // common endings, single pass
    if len > 7 && ((e("heter") && bokmaal) || (e("heten") && bokmaal) || (e("heita") && nynorsk)) {
        return len - 5;
    }
    // Nynorsk common endings, single pass
    if len > 8 && nynorsk && (e("heiter") || e("leiken") || e("leikar")) {
        return len - 6;
    }
    if len > 5 && (e("dom") || (e("het") && bokmaal)) {
        return len - 3;
    }
    if len > 6 && nynorsk && (e("heit") || e("semd") || e("leik")) {
        return len - 4;
    }
    if len > 7 && (e("elser") || e("elsen")) {
        return len - 5;
    }
    if len > 6
        && ((e("ende") && bokmaal)
            || (e("ande") && nynorsk)
            || e("else")
            || (e("este") && bokmaal)
            || (e("aste") && nynorsk)
            || (e("eren") && bokmaal)
            || (e("aren") && nynorsk))
    {
        return len - 4;
    }
    if len > 5
        && ((e("ere") && bokmaal)
            || (e("are") && nynorsk)
            || (e("est") && bokmaal)
            || (e("ast") && nynorsk)
            || e("ene")
            || (e("ane") && nynorsk))
    {
        return len - 3;
    }
    if len > 4
        && (e("er") || e("en") || e("et") || (e("ar") && nynorsk) || (e("st") && bokmaal) || e("te"))
    {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('a' | 'e' | 'n')) {
        return len - 1;
    }
    len
}

/// NorwegianMinimalStemmer.stem with `flags` (BOKMAAL, NYNORSK or both):
/// noun plurals and the genitive -s only.
pub fn minimal(term: &mut Vec<u16>, flags: u8) {
    let len = minimal_len(term, flags);
    term.truncate(len);
}

fn minimal_len(s: &[u16], flags: u8) -> usize {
    let (_, nynorsk) = languages(flags);
    let mut len = s.len();
    // genitive -s
    if len > 4 && s[len - 1] == 's' as u16 {
        len -= 1;
    }
    let e = |suffix: &str| ends_with(s, len, suffix);

    if len > 5 && (e("ene") || (e("ane") && nynorsk)) {
        return len - 3;
    }
    if len > 4 && (e("er") || e("en") || e("et") || (e("ar") && nynorsk)) {
        return len - 2;
    }
    if len > 3 && matches!(last(s, len), Some('a' | 'e')) {
        return len - 1;
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&mut Vec<u16>, u8), flags: u8, input: &str) -> String {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        f(&mut term, flags);
        String::from_utf16(&term).unwrap()
    }

    fn check(f: fn(&mut Vec<u16>, u8), flags: u8, pairs: &[(&str, &str)]) {
        for (input, expected) in pairs {
            assert_eq!(run(f, flags, input), *expected, "input {input}");
        }
    }

    // Lines of Lucene's no/nb_light.txt, nn_light.txt, nb_minimal.txt, nn_minimal.txt
    // (TestNorwegianLightStemFilter, TestNorwegianMinimalStemFilter).
    #[test]
    fn bokmaal_light() {
        check(light, BOKMAAL, &[
            ("bilenes", "bil"),
            ("sekretæren", "sekretær"),
            ("kakenes", "kak"),
            ("bibliotekarenes", "bibliotekar"),
            ("veskas", "vesk"),
            ("politienes", "politi"),
            ("godheten", "god"),
            ("forelskelsen", "forelsk"),
            ("kristen", "krist"),
            ("kristendom", "kristen"),
            ("kristendommens", "kristendomm"),
            ("hemmelighetens", "hemmelig"),
            ("forlegenhetens", "forlegen"),
            ("billigere", "billig"),
            ("billigst", "billig"),
            ("friskest", "frisk"),
            ("kamrene", "kamr"),
            ("kuer", "kuer"),
            ("datter", "datt"),
            ("Jens", "Jens"),
            ("følte", "føl"),
            ("følt", "følt"),
            ("", ""),
        ]);
    }

    #[test]
    fn nynorsk_light() {
        check(light, NYNORSK, &[
            ("gutanes", "gut"),
            ("søknadanes", "søknad"),
            ("kjolas", "kjol"),
            ("hemmelegheita", "hemmeleg"),
            ("vanskelegheiter", "vanskeleg"),
            ("hevelsen", "hev"),
            ("ærlegdommens", "ærlegdomm"),
            ("alderdom", "alder"),
            ("tryggleikar", "trygg"),
            ("kjærleikens", "kjær"),
            ("verksemd", "verk"),
            ("billegast", "billeg"),
            ("smalare", "smal"),
            ("brørne", "brørn"),
            ("mødrene", "mødr"),
            ("vedunder", "vedund"),
            ("syngje", "syngj"),
            ("", ""),
        ]);
    }

    #[test]
    fn bokmaal_minimal() {
        check(minimal, BOKMAAL, &[
            ("bilenes", "bil"),
            ("sekretærene", "sekretær"),
            ("veskas", "vesk"),
            ("husets", "hus"),
            ("flagga", "flagg"),
            ("politiets", "politi"),
            ("kuene", "kuen"),
            ("billigere", "billiger"),
            ("billigst", "billigst"),
            ("godhet", "godh"),
            ("forelskelse", "forelskels"),
            ("hemmeligheten", "hemmelighet"),
            ("følte", "følt"),
            ("", ""),
        ]);
    }

    #[test]
    fn nynorsk_minimal() {
        check(minimal, NYNORSK, &[
            ("gutanes", "gut"),
            ("søknadar", "søknad"),
            ("jentas", "jent"),
            ("prospekta", "prospekt"),
            ("døtrer", "døtr"),
            ("farlegare", "farlegar"),
            ("større", "størr"),
            ("sanninga", "sanning"),
            ("sunge", "sung"),
            ("", ""),
        ]);
    }

    #[test]
    fn both_languages() {
        // Not from Lucene's tests: the flags combine.
        assert_eq!(run(light, BOKMAAL | NYNORSK, "hemmelegheita"), "hemmeleg");
        assert_eq!(run(light, BOKMAAL | NYNORSK, "hemmeligheten"), "hemmelig");
        assert_eq!(run(minimal, BOKMAAL | NYNORSK, "gutane"), "gut");
        assert_eq!(run(light, BOKMAAL, "gutane"), "gutan");
    }

    #[test]
    #[should_panic(expected = "invalid flags")]
    fn invalid_flags() {
        run(light, 4, "bil");
    }

    /// Every `input\texpected` line of a Lucene vocabulary file (UTF-8; blank and `#` lines
    /// skipped, as VocabularyAssert does) at the path in env var `var`; skipped when unset.
    fn vocabulary(var: &str, f: fn(&mut Vec<u16>, u8), flags: u8) {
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
            let got = run(f, flags, input);
            if got != expected {
                mismatches.push(format!("{input}: {got} != {expected}"));
            }
        }
        eprintln!("{var}: {checked} lines, {} mismatches", mismatches.len());
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }

    #[test]
    fn vocabularies() {
        vocabulary("LUCENE_VOCAB_NB_LIGHT", light, BOKMAAL);
        vocabulary("LUCENE_VOCAB_NN_LIGHT", light, NYNORSK);
        vocabulary("LUCENE_VOCAB_NB_MINIMAL", minimal, BOKMAAL);
        vocabulary("LUCENE_VOCAB_NN_MINIMAL", minimal, NYNORSK);
    }
}
