// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/es/{SpanishLightStemmer,SpanishMinimalStemmer,
//   SpanishPluralStemmer}.java
// Origin license: Apache-2.0, the light stemmer with Jacques Savoy's BSD notice (below; Apache notice
//   preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// SpanishLightStemmer is updated from code at http://members.unine.ch/jacques.savoy/clef/, whose
// copyright follows:
//
// Copyright (c) 2005, Jacques Savoy
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// Redistributions of source code must retain the above copyright notice, this
// list of conditions and the following disclaimer. Redistributions in binary
// form must reproduce the above copyright notice, this list of conditions and
// the following disclaimer in the documentation and/or other materials
// provided with the distribution. Neither the name of the author nor the names
// of its contributors may be used to endorse or promote products derived from
// this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
// ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
// LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
// CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
// SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
// INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
// ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
// POSSIBILITY OF SUCH DAMAGE.
//
// Spanish light, minimal and plural stemmers (SpanishLightStemFilter,
// SpanishMinimalStemFilter and SpanishPluralStemFilter stem every
// non-keyword token, nothing more).

use std::sync::OnceLock;

use crate::chain::CharArraySet;

const fn u(c: char) -> u16 {
    c as u16
}

/// The char of one UTF-16 unit; a surrogate maps to U+FFFF, which no rule
/// below names.
fn ch(unit: u16) -> char {
    char::from_u32(unit as u32).unwrap_or('\u{FFFF}')
}

/// The vowel accents (grave, acute, circumflex, diaeresis) the three
/// stemmers fold; 'ñ' only when `fold_n` (SpanishMinimalStemmer).
fn remove_accents(s: &mut [u16], fold_n: bool) {
    for unit in s.iter_mut() {
        let folded = match ch(*unit) {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' if fold_n => 'n',
            _ => continue,
        };
        *unit = u(folded);
    }
}

/// SpanishLightStemmer.stem: Savoy's light stemmer (CLEF 2001).
pub fn light(term: &mut Vec<u16>) {
    let n = term.len();
    let len = light_len(term, n);
    term.truncate(len);
}

fn light_len(s: &mut [u16], len: usize) -> usize {
    if len < 5 {
        return len;
    }

    remove_accents(&mut s[..len], false);

    match ch(s[len - 1]) {
        'o' | 'a' | 'e' => len - 1,
        's' => {
            if s[len - 2] == u('e') && s[len - 3] == u('s') && s[len - 4] == u('e') {
                return len - 2;
            }
            if s[len - 2] == u('e') && s[len - 3] == u('c') {
                s[len - 3] = u('z');
                return len - 2;
            }
            if s[len - 2] == u('o') || s[len - 2] == u('a') || s[len - 2] == u('e') {
                return len - 2;
            }
            len
        }
        _ => len,
    }
}

/// SpanishMinimalStemmer.stem (deprecated in Lucene for the plural stemmer):
/// a minimal plural stemmer.
pub fn minimal(term: &mut Vec<u16>) {
    let n = term.len();
    let len = minimal_len(term, n);
    term.truncate(len);
}

fn minimal_len(s: &mut [u16], len: usize) -> usize {
    if len < 4 || s[len - 1] != u('s') {
        return len;
    }

    remove_accents(&mut s[..len], true);

    // The last unit is 's' (unchanged by the folding).
    if s[len - 2] == u('a') || s[len - 2] == u('o') {
        return len - 1;
    }
    if s[len - 2] == u('e') {
        if s[len - 3] == u('s') && s[len - 4] == u('e') {
            return len - 2;
        }
        if s[len - 3] == u('c') {
            s[len - 3] = u('z');
        }
        len - 2
    } else {
        len - 1
    }
}

const INVARIANTS: &[&str] = &[
    "abrebotellas", "abrecartas", "abrelatas", "afueras", "albatros", "albricias", "aledaños", "alexis",
    "alicates", "analisis", "andurriales", "antitesis", "añicos", "apendicitis", "apocalipsis", "arcoiris",
    "aries", "bilis", "boletus", "boris", "brindis", "cactus", "canutas", "caries", "cascanueces", "cascarrabias",
    "ciempies", "cifosis", "cortaplumas", "corpus", "cosmos", "cosquillas", "creces", "crisis", "cuatrocientas",
    "cuatrocientos", "cuelgacapas", "cuentacuentos", "cuentapasos", "cumpleaños", "doscientas", "doscientos",
    "dosis", "enseres", "entonces", "esponsales", "estatus", "exequias", "fauces", "forceps", "fotosintesis",
    "gafas", "gafotas", "gargaras", "gris", "honorarios", "ictus", "jueves", "lapsus", "lavacoches", "lavaplatos",
    "limpiabotas", "lunes", "maitines", "martes", "mondadientes", "novecientas", "novecientos", "nupcias",
    "ochocientas", "ochocientos", "pais", "paris", "parabrisas", "paracaidas", "parachoques", "paraguas",
    "pararrayos", "pisapapeles", "piscis", "portaaviones", "portamaletas", "portamantas", "quinientas",
    "quinientos", "quitamanchas", "recogepelotas", "rictus", "rompeolas", "sacacorchos", "sacapuntas",
    "saltamontes", "salvavidas", "seis", "seiscientas", "seiscientos", "setecientas", "setecientos", "sintesis",
    "tenis", "tifus", "trabalenguas", "vacaciones", "venus", "versus", "viacrucis", "virus", "viveres", "volandas",
];

const SPECIAL_CASES: &[&str] = &[
    "yoes", "noes", "sies", "clubes", "faralaes", "albalaes", "itemes", "albumes", "sandwiches", "relojes", "bojes",
    "contrarreloj", "carcajes",
];

/// SpanishPluralStemmer's two ignore-case sets: invariant words, and words
/// that lose two units.
fn plural_sets() -> &'static (CharArraySet, CharArraySet) {
    static SETS: OnceLock<(CharArraySet, CharArraySet)> = OnceLock::new();
    SETS.get_or_init(|| {
        (CharArraySet::new(INVARIANTS.iter().copied(), true), CharArraySet::new(SPECIAL_CASES.iter().copied(), true))
    })
}

fn is_vowel(unit: u16) -> bool {
    matches!(ch(unit), 'a' | 'e' | 'i' | 'o' | 'u')
}

/// SpanishPluralStemmer.stem: plural endings removed following the rules of
/// http://www.wikilengua.org/index.php/Plural_(formación), after the vowel
/// accents are folded.
pub fn plural(term: &mut Vec<u16>) {
    let n = term.len();
    let len = plural_len(term, n);
    term.truncate(len);
}

fn plural_len(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len; // plurals have at least four letters (ases, eses, ...)
    }
    remove_accents(&mut s[..len], false);
    // An unpaired surrogate becomes U+FFFD here, which no word of the sets
    // contains, so the lookups answer as CharArraySet.contains(char[]) does.
    let word = String::from_utf16_lossy(&s[..len]);
    let (invariants, special_cases) = plural_sets();
    if invariants.contains(&word) {
        return len;
    }
    if special_cases.contains(&word) {
        return len - 2;
    }
    if s[len - 1] != u('s') {
        return len;
    }
    let (s4, s3, s2) = (s[len - 4], s[len - 3], s[len - 2]);
    if !is_vowel(s2) {
        return len - 1; // singulars ending in a consonant
    }
    // Java precedence: 'q' || ('g' && 'u' && ('i' || 'e')) - maniquis, caquis, parques
    if s4 == u('q') || (s4 == u('g') && s3 == u('u') && (s2 == u('i') || s2 == u('e'))) {
        return len - 1;
    }
    if is_vowel(s4) && s3 == u('r') && s2 == u('e') {
        return len - 2; // escaneres, alfileres, amores, cables
    }
    if is_vowel(s4) && matches!(ch(s3), 'd' | 'l' | 'n' | 'x') && s2 == u('e') {
        return len - 2; // abades, comerciales, faxes, relojes
    }
    if (s3 == u('y') || s3 == u('u')) && s2 == u('e') {
        return len - 2; // bambues, leyes
    }
    if matches!(ch(s4), 'u' | 'l' | 'r' | 't' | 'n') && s3 == u('i') && s2 == u('e') {
        return len - 2; // jabalies, israelies, maniquies
    }
    if s3 == u('s') && s2 == u('e') {
        return len - 2; // reses
    }
    if is_vowel(s3) && s2 == u('i') {
        s[len - 2] = u('y');
        return len - 1; // jerseis
    }
    if s3 == u('d') && s2 == u('i') {
        s[len - 2] = u('y');
        return len - 1; // brandis
    }
    if s2 == u('e') && s3 == u('c') {
        s[len - 3] = u('z');
        return len - 2; // voces -> voz
    }
    // The second to last unit is a vowel here: jabalís, casas, coches.
    len - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(stem: fn(&mut Vec<u16>), input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "{input}");
    }

    #[test]
    fn light_examples() {
        for (input, expected) in [
            ("actrices", "actriz"),
            ("niños", "niñ"),
            ("países", "pais"),
            ("chicas", "chic"),
            ("móviles", "movil"),
            ("crisis", "crisis"),
            ("", ""),
        ] {
            check(light, input, expected);
        }
    }

    // From TestSpanishMinimalStemFilter.
    #[test]
    fn minimal_examples() {
        for (input, expected) in [
            ("actrices", "actriz"),
            ("niños", "nino"),
            ("países", "pais"),
            ("caragodor", "caragodor"),
            ("móviles", "movil"),
            ("chicas", "chica"),
            ("", ""),
        ] {
            check(minimal, input, expected);
        }
    }

    #[test]
    fn plural_examples() {
        for (input, expected) in [
            ("abuelos", "abuelo"),
            ("actrices", "actriz"),
            ("niños", "niño"),
            ("lunes", "lunes"),
            ("LUNES", "LUNES"),
            ("clubes", "club"),
            ("jerseis", "jersey"),
            ("parques", "parque"),
            ("leyes", "ley"),
            ("voces", "voz"),
            ("", ""),
        ] {
            check(plural, input, expected);
        }
    }
}
