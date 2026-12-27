// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/lv/LatvianStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// LatvianStemmer: a light stemmer (noun and adjective inflections, with
// the palatalization of declensions II, V and VI undone). The
// LatvianStemFilter stems every term that is not a keyword, nothing more.

use super::util::ends_with;

/// The suffixes in the order they are tried: (suffix, vowel count of the
/// suffix, whether removing it fires the palatalization rules).
const AFFIXES: [(&str, usize, bool); 38] = [
    ("ajiem", 3, false),
    ("ajai", 3, false),
    ("ajam", 2, false),
    ("ajām", 2, false),
    ("ajos", 2, false),
    ("ajās", 2, false),
    ("iem", 2, true),
    ("ajā", 2, false),
    ("ais", 2, false),
    ("ai", 2, false),
    ("ei", 2, false),
    ("ām", 1, false),
    ("am", 1, false),
    ("ēm", 1, false),
    ("īm", 1, false),
    ("im", 1, false),
    ("um", 1, false),
    ("us", 1, true),
    ("as", 1, false),
    ("ās", 1, false),
    ("es", 1, false),
    ("os", 1, true),
    ("ij", 1, false),
    ("īs", 1, false),
    ("ēs", 1, false),
    ("is", 1, false),
    ("ie", 1, false),
    ("u", 1, true),
    ("a", 1, true),
    ("i", 1, true),
    ("e", 1, false),
    ("ā", 1, false),
    ("ē", 1, false),
    ("ī", 1, false),
    ("ū", 1, false),
    ("o", 1, false),
    ("s", 0, false),
    ("š", 0, false),
];

/// The char as a UTF-16 unit (every char here is in the BMP).
const fn u(c: char) -> u16 {
    c as u16
}

/// LatvianStemmer.stem: the term's stem left in `term`.
pub fn stem(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem_len(term, len);
    term.truncate(len);
}

fn stem_len(s: &mut [u16], len: usize) -> usize {
    let num_vowels = num_vowels(s, len);
    for (affix, vc, palatalizes) in AFFIXES {
        let affix_len = affix.chars().count();
        if num_vowels > vc && len >= affix_len + 3 && ends_with(s, len, affix) {
            let len = len - affix_len;
            return if palatalizes { unpalatalize(s, len) } else { len };
        }
    }
    len
}

/// LatvianStemmer.unpalatalize: all but the ambiguous s -> š, t -> š,
/// d -> ž and z -> ž. `s[len]` is the first char of the suffix removed.
fn unpalatalize(s: &mut [u16], mut len: usize) -> usize {
    // a removed -u is the gen. pl. of declensions II, V and VI: only then
    // do these two apply
    if s[len] == u('u') {
        // kš -> kst
        if ends_with(s, len, "kš") {
            len += 1;
            s[len - 2] = u('s');
            s[len - 1] = u('t');
            return len;
        }
        // ņņ -> nn
        if ends_with(s, len, "ņņ") {
            s[len - 2] = u('n');
            s[len - 1] = u('n');
            return len;
        }
    }

    // otherwise all other rules
    if ends_with(s, len, "pj") || ends_with(s, len, "bj") || ends_with(s, len, "mj") || ends_with(s, len, "vj") {
        // labial consonant
        return len - 1;
    }
    let pairs =
        [("šņ", 's', 'n'), ("žņ", 'z', 'n'), ("šļ", 's', 'l'), ("žļ", 'z', 'l'), ("ļņ", 'l', 'n'), ("ļļ", 'l', 'l')];
    for (suffix, first, second) in pairs {
        if ends_with(s, len, suffix) {
            s[len - 2] = u(first);
            s[len - 1] = u(second);
            return len;
        }
    }
    let last = &mut s[len - 1];
    if *last == u('č') {
        *last = u('c');
    } else if *last == u('ļ') {
        *last = u('l');
    } else if *last == u('ņ') {
        *last = u('n');
    }
    len
}

/// LatvianStemmer.numVowels: the vowels of `s[..len]` (a stem keeps one).
fn num_vowels(s: &[u16], len: usize) -> usize {
    const VOWELS: [u16; 9] = [u('a'), u('e'), u('i'), u('o'), u('u'), u('ā'), u('ī'), u('ē'), u('ū')];
    s[..len].iter().filter(|c| VOWELS.contains(c)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "stem of {input}");
    }

    /// TestLatvianStemmer (a whitespace tokenizer, no lower-casing: the
    /// stemmer step alone; "govi " is the token "govi").
    #[test]
    fn lucene_stemmer_tests() {
        let cases: &[(&str, &str)] = &[
            // testNouns1
            ("tēvs", "tēv"),
            ("tēvi", "tēv"),
            ("tēva", "tēv"),
            ("tēvu", "tēv"),
            ("tēvam", "tēv"),
            ("tēviem", "tēv"),
            ("tēvu", "tēv"),
            ("tēvus", "tēv"),
            ("tēvā", "tēv"),
            ("tēvos", "tēv"),
            ("tēvs", "tēv"),
            ("tēvi", "tēv"),
            // testNouns2
            ("lācis", "lāc"),
            ("lāči", "lāc"),
            ("lāča", "lāc"),
            ("lāču", "lāc"),
            ("lācim", "lāc"),
            ("lāčiem", "lāc"),
            ("lāci", "lāc"),
            ("lāčus", "lāc"),
            ("lācī", "lāc"),
            ("lāčos", "lāc"),
            ("lāci", "lāc"),
            ("lāči", "lāc"),
            ("akmens", "akmen"),
            ("akmeņi", "akmen"),
            ("akmens", "akmen"),
            ("akmeņu", "akmen"),
            ("akmenim", "akmen"),
            ("akmeņiem", "akmen"),
            ("akmeni", "akmen"),
            ("akmeņus", "akmen"),
            ("akmenī", "akmen"),
            ("akmeņos", "akmen"),
            ("akmens", "akmen"),
            ("akmeņi", "akmen"),
            ("kurmis", "kurm"),
            ("kurmji", "kurm"),
            ("kurmja", "kurm"),
            ("kurmju", "kurm"),
            ("kurmim", "kurm"),
            ("kurmjiem", "kurm"),
            ("kurmi", "kurm"),
            ("kurmjus", "kurm"),
            ("kurmī", "kurm"),
            ("kurmjos", "kurm"),
            ("kurmi", "kurm"),
            ("kurmji", "kurm"),
            // testNouns3
            ("lietus", "liet"),
            ("lieti", "liet"),
            ("lietus", "liet"),
            ("lietu", "liet"),
            ("lietum", "liet"),
            ("lietiem", "liet"),
            ("lietu", "liet"),
            ("lietus", "liet"),
            ("lietū", "liet"),
            ("lietos", "liet"),
            ("lietus", "liet"),
            ("lieti", "liet"),
            // testNouns4
            ("lapa", "lap"),
            ("lapas", "lap"),
            ("lapas", "lap"),
            ("lapu", "lap"),
            ("lapai", "lap"),
            ("lapām", "lap"),
            ("lapu", "lap"),
            ("lapas", "lap"),
            ("lapā", "lap"),
            ("lapās", "lap"),
            ("lapa", "lap"),
            ("lapas", "lap"),
            ("puika", "puik"),
            ("puikas", "puik"),
            ("puikas", "puik"),
            ("puiku", "puik"),
            ("puikam", "puik"),
            ("puikām", "puik"),
            ("puiku", "puik"),
            ("puikas", "puik"),
            ("puikā", "puik"),
            ("puikās", "puik"),
            ("puika", "puik"),
            ("puikas", "puik"),
            // testNouns5
            ("egle", "egl"),
            ("egles", "egl"),
            ("egles", "egl"),
            ("egļu", "egl"),
            ("eglei", "egl"),
            ("eglēm", "egl"),
            ("egli", "egl"),
            ("egles", "egl"),
            ("eglē", "egl"),
            ("eglēs", "egl"),
            ("egle", "egl"),
            ("egles", "egl"),
            // testNouns6
            ("govs", "gov"),
            ("govis", "gov"),
            ("govs", "gov"),
            ("govju", "gov"),
            ("govij", "gov"),
            ("govīm", "gov"),
            ("govi", "gov"),
            ("govis", "gov"),
            ("govi", "gov"),
            ("govīm", "gov"),
            ("govī", "gov"),
            ("govīs", "gov"),
            ("govs", "gov"),
            ("govis", "gov"),
            // testAdjectives
            ("zils", "zil"),
            ("zilais", "zil"),
            ("zili", "zil"),
            ("zilie", "zil"),
            ("zila", "zil"),
            ("zilā", "zil"),
            ("zilas", "zil"),
            ("zilās", "zil"),
            ("zila", "zil"),
            ("zilā", "zil"),
            ("zilu", "zil"),
            ("zilo", "zil"),
            ("zilas", "zil"),
            ("zilās", "zil"),
            ("zilu", "zil"),
            ("zilo", "zil"),
            ("zilam", "zil"),
            ("zilajam", "zil"),
            ("ziliem", "zil"),
            ("zilajiem", "zil"),
            ("zilai", "zil"),
            ("zilajai", "zil"),
            ("zilām", "zil"),
            ("zilajām", "zil"),
            ("zilu", "zil"),
            ("zilo", "zil"),
            ("zilus", "zil"),
            ("zilos", "zil"),
            ("zilu", "zil"),
            ("zilo", "zil"),
            ("zilās", "zil"),
            ("zilās", "zil"),
            ("zilā", "zil"),
            ("zilajā", "zil"),
            ("zilos", "zil"),
            ("zilajos", "zil"),
            ("zilā", "zil"),
            ("zilajā", "zil"),
            ("zilās", "zil"),
            ("zilajās", "zil"),
            ("zilais", "zil"),
            ("zilie", "zil"),
            ("zilā", "zil"),
            ("zilās", "zil"),
            // testPalatalization
            ("krāsns", "krāsn"),
            ("krāšņu", "krāsn"),
            ("zvaigzne", "zvaigzn"),
            ("zvaigžņu", "zvaigzn"),
            ("kāpslis", "kāpsl"),
            ("kāpšļu", "kāpsl"),
            ("zizlis", "zizl"),
            ("zižļu", "zizl"),
            ("vilnis", "viln"),
            ("viļņu", "viln"),
            ("lelle", "lell"),
            ("leļļu", "lell"),
            ("pinne", "pinn"),
            ("piņņu", "pinn"),
            ("rīkste", "rīkst"),
            ("rīkšu", "rīkst"),
            // testLength
            ("usa", "usa"),
            ("60ms", "60ms"),
            // testEmptyTerm
            ("", ""),
        ];
        for (input, expected) in cases {
            check(input, expected);
        }
    }
}
