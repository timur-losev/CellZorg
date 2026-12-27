// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/gl/{GalicianStemmer,GalicianMinimalStemmer}.java
//     and their *StemFilter.java
//   lucene/analysis/common/src/resources/org/apache/lucene/analysis/gl/galician.rslp (data/galician.rslp)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Galician stemmers ("Regras do lematizador para o galego") on the RSLP
// rule engine of the Portuguese module. The stem filters only call the
// stemmer on non-keyword tokens.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::portuguese::{parse, Step};

fn steps() -> &'static HashMap<String, Step> {
    static STEPS: OnceLock<HashMap<String, Step>> = OnceLock::new();
    STEPS.get_or_init(|| parse(include_str!("../../data/galician.rslp")))
}

fn step(name: &str) -> &'static Step {
    steps().get(name).unwrap_or_else(|| panic!("galician.rslp has no step {name}"))
}

/// GalicianStemmer.stem. The stem can be one unit longer than the term
/// ('*çom' -> '*ción').
pub fn stem(term: &mut Vec<u16>) {
    step("Plural").apply(term);
    step("Unification").apply(term);
    step("Adverb").apply(term);

    loop {
        let oldlen = term.len();
        step("Augmentative").apply(term);
        if term.len() == oldlen {
            break;
        }
    }

    let oldlen = term.len();
    step("Noun").apply(term);
    if term.len() == oldlen {
        // suffix not removed
        step("Verb").apply(term);
    }

    step("Vowel").apply(term);

    // RSLG accent removal
    for c in term.iter_mut() {
        let r = match char::from_u32(u32::from(*c)) {
            Some('á') => 'a',
            Some('é' | 'ê') => 'e',
            Some('í') => 'i',
            Some('ó') => 'o',
            Some('ú') => 'u',
            _ => continue,
        };
        *c = r as u16;
    }
}

/// GalicianMinimalStemmer.stem: the plural step alone (RSLP-S for Galician).
pub fn minimal(term: &mut Vec<u16>) {
    step("Plural").apply(term);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&mut Vec<u16>), input: &str) -> String {
        let mut t: Vec<u16> = input.encode_utf16().collect();
        f(&mut t);
        String::from_utf16(&t).unwrap()
    }

    // TestGalicianStemFilterFactory and lines of gltestdata.zip
    #[test]
    fn stem_examples() {
        for (i, o) in [
            ("cariñosa", "cariñ"),
            ("accións", "acc"),
            ("considerou", "consider"),
            ("facilmente", "fac"),
            ("saúde", "saud"),
            ("vas", "va"),
            ("abrirá", "abr"),
            ("adhesión", "adhes"),
            ("cazábanos", "cazaban"),
            ("", ""),
        ] {
            assert_eq!(run(stem, i), o, "{i}");
        }
    }

    // TestGalicianMinimalStemFilter, TestGalicianMinimalStemFilterFactory
    #[test]
    fn minimal_examples() {
        for (i, o) in [
            ("elefantes", "elefante"),
            ("elefante", "elefante"),
            ("kalóres", "kalór"),
            ("kalór", "kalór"),
            ("mas", "mas"),
            ("barcelonês", "barcelonês"),
            ("", ""),
        ] {
            assert_eq!(run(minimal, i), o, "{i}");
        }
    }

    #[test]
    fn rule_file_steps() {
        let names = ["Plural", "Unification", "Adverb", "Augmentative", "Noun", "Verb", "Vowel"];
        assert_eq!(steps().len(), names.len());
        assert!(names.iter().all(|n| steps().contains_key(*n)));
    }
}
