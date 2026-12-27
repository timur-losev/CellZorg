// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/de/{GermanLightStemmer,GermanMinimalStemmer,
//   GermanStemmer,GermanStemFilter}.java
// Origin license: Apache-2.0, the light and minimal stemmers with Jacques Savoy's BSD notice (below; Apache
//   notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// GermanLightStemmer and GermanMinimalStemmer are updated from code at
// http://members.unine.ch/jacques.savoy/clef/, whose copyright follows:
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
// German light and minimal stemmers (GermanLightStemFilter and
// GermanMinimalStemFilter stem every non-keyword token, nothing more), and
// Caumanns' GermanStemmer of GermanStemFilter, which lower-cases the token
// first (see `stem`).

use super::util::ends_with;
use crate::core::{java_general_category, java_is_letter};
use crate::standard::java_to_lower;

const fn u(c: char) -> u16 {
    c as u16
}

/// The char of one UTF-16 unit; a surrogate maps to U+FFFF, which no rule
/// below names.
fn ch(unit: u16) -> char {
    char::from_u32(unit as u32).unwrap_or('\u{FFFF}')
}

/// GermanLightStemmer.stem: Savoy's "UniNE" light stemmer.
pub fn light(term: &mut Vec<u16>) {
    let s = &mut term[..];
    for unit in s.iter_mut() {
        let folded = match ch(*unit) {
            'ä' | 'à' | 'á' | 'â' => 'a',
            'ö' | 'ò' | 'ó' | 'ô' => 'o',
            'ï' | 'ì' | 'í' | 'î' => 'i',
            'ü' | 'ù' | 'ú' | 'û' => 'u',
            _ => continue,
        };
        *unit = u(folded);
    }
    let len = light_step1(s, s.len());
    let len = light_step2(s, len);
    term.truncate(len);
}

fn st_ending(unit: u16) -> bool {
    matches!(ch(unit), 'b' | 'd' | 'f' | 'g' | 'h' | 'k' | 'l' | 'm' | 'n' | 't')
}

fn light_step1(s: &[u16], len: usize) -> usize {
    if len > 5 && s[len - 3] == u('e') && s[len - 2] == u('r') && s[len - 1] == u('n') {
        return len - 3;
    }

    if len > 4 && s[len - 2] == u('e') && matches!(ch(s[len - 1]), 'm' | 'n' | 'r' | 's') {
        return len - 2;
    }

    if len > 3 && s[len - 1] == u('e') {
        return len - 1;
    }

    if len > 3 && s[len - 1] == u('s') && st_ending(s[len - 2]) {
        return len - 1;
    }

    len
}

fn light_step2(s: &[u16], len: usize) -> usize {
    if len > 5 && s[len - 3] == u('e') && s[len - 2] == u('s') && s[len - 1] == u('t') {
        return len - 3;
    }

    if len > 4 && s[len - 2] == u('e') && (s[len - 1] == u('r') || s[len - 1] == u('n')) {
        return len - 2;
    }

    if len > 4 && s[len - 2] == u('s') && s[len - 1] == u('t') && st_ending(s[len - 3]) {
        return len - 2;
    }

    len
}

/// GermanMinimalStemmer.stem: Savoy's minimal (plural) stemmer.
pub fn minimal(term: &mut Vec<u16>) {
    let n = term.len();
    let len = minimal_len(term, n);
    term.truncate(len);
}

fn minimal_len(s: &mut [u16], len: usize) -> usize {
    if len < 5 {
        return len;
    }

    for unit in s[..len].iter_mut() {
        let folded = match ch(*unit) {
            'ä' => 'a',
            'ö' => 'o',
            'ü' => 'u',
            _ => continue,
        };
        *unit = u(folded);
    }

    if len > 6 && s[len - 3] == u('n') && s[len - 2] == u('e') && s[len - 1] == u('n') {
        return len - 3;
    }

    if len > 5 {
        let before = s[len - 2];
        let two = match ch(s[len - 1]) {
            'n' | 's' | 'r' => before == u('e'),
            'e' => before == u('s'),
            _ => false,
        };
        if two {
            return len - 2;
        }
    }

    match ch(s[len - 1]) {
        'n' | 'e' | 's' | 'r' => len - 1,
        _ => len,
    }
}

/// GermanStemFilter's per-token work: GermanStemmer.stem of the term, which
/// replaces the term. GermanStemmer lower-cases the term first
/// (String.toLowerCase with locale de-DE), so a term that is not all
/// letters, and is therefore not stemmed, still comes back lower-cased.
pub fn stem(term: &mut Vec<u16>) {
    *term = java_string_to_lower(term);
    // isStemmable: Character.isLetter of every UTF-16 unit.
    if !term.iter().all(|&unit| java_is_letter(ch(unit))) {
        return;
    }
    // JVM artifact: the stemmer's reused StringBuilder and its substCount
    // field become the term itself and a local.
    let subst_count = substitute(term);
    strip(term, subst_count);
    optimize(term, subst_count);
    resubstitute(term);
    remove_particle_denotion(term);
}

/// String.toLowerCase(Locale) for a locale other than tr, az and lt:
/// Character.toLowerCase of every code point, except that U+0130 becomes
/// "i\u{307}" and a final capital sigma becomes U+03C2. Unpaired surrogates
/// stay.
fn java_string_to_lower(s: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let (cp, n) = code_point_at(s, i);
        if cp == 0x130 {
            out.extend_from_slice(&[0x69, 0x307]);
        } else if cp == 0x3A3 {
            out.push(if is_final_sigma(s, i) { 0x3C2 } else { 0x3C3 });
        } else if let Some(c) = char::from_u32(cp) {
            let mut buf = [0u16; 2];
            out.extend_from_slice(java_to_lower(c).encode_utf16(&mut buf));
        } else {
            out.push(cp as u16); // an unpaired surrogate
        }
        i += n;
    }
    out
}

/// The code point at `i` and its length in units (an unpaired surrogate is
/// a code point of its own).
fn code_point_at(s: &[u16], i: usize) -> (u32, usize) {
    let hi = s[i];
    if (0xD800..0xDC00).contains(&hi) && i + 1 < s.len() && (0xDC00..0xE000).contains(&s[i + 1]) {
        (0x10000 + (((hi as u32) - 0xD800) << 10) + ((s[i + 1] as u32) - 0xDC00), 2)
    } else {
        (hi as u32, 1)
    }
}

/// The Final_Sigma condition for the sigma at `i`: a cased letter somewhere
/// before it and none after it. Divergence: the JDK bounds both scans by
/// BreakIterator word boundaries and also counts Other_Lowercase and
/// Other_Uppercase code points as cased; here the whole term is one word and
/// cased means general category Lu, Ll or Lt. The two agree on terms of
/// letters, which are the ones the stemmer stems.
fn is_final_sigma(s: &[u16], i: usize) -> bool {
    let cased = |cp: u32| matches!(java_general_category(cp), 1..=3);
    let mut before = false;
    let mut j = 0;
    while j < i {
        let (cp, n) = code_point_at(s, j);
        before |= cased(cp);
        j += n;
    }
    if !before {
        return false;
    }
    let mut j = i + 1;
    while j < s.len() {
        let (cp, n) = code_point_at(s, j);
        if cased(cp) {
            return false;
        }
        j += n;
    }
    true
}

fn ends(b: &[u16], suffix: &str) -> bool {
    ends_with(b, b.len(), suffix)
}

/// GermanStemmer.substitute: umlauts folded, "ß" to "ss", the second of a
/// pair of equal units to '*', and sch/ch/ei/ie/ig/st masked by one token
/// unit each ($ § % & # !). Returns substCount, the units the masking saved.
fn substitute(b: &mut Vec<u16>) -> usize {
    let mut subst_count = 0;
    let mut c = 0;
    while c < b.len() {
        if c > 0 && b[c] == b[c - 1] {
            b[c] = u('*');
        } else if b[c] == u('ä') {
            b[c] = u('a');
        } else if b[c] == u('ö') {
            b[c] = u('o');
        } else if b[c] == u('ü') {
            b[c] = u('u');
        } else if b[c] == u('ß') {
            b[c] = u('s');
            b.insert(c + 1, u('s'));
            subst_count += 1;
        }
        if c + 1 < b.len() {
            if c + 2 < b.len() && b[c] == u('s') && b[c + 1] == u('c') && b[c + 2] == u('h') {
                b[c] = u('$');
                b.drain(c + 1..c + 3);
                subst_count += 2;
            } else if let Some(token) = match (ch(b[c]), ch(b[c + 1])) {
                ('c', 'h') => Some('§'),
                ('e', 'i') => Some('%'),
                ('i', 'e') => Some('&'),
                ('i', 'g') => Some('#'),
                ('s', 't') => Some('!'),
                _ => None,
            } {
                b[c] = u(token);
                b.remove(c + 1);
                subst_count += 1;
            }
        }
        c += 1;
    }
    subst_count
}

/// GermanStemmer.strip: the suffixes "nd", "em", "er", "e", "s", "n" and "t"
/// removed, repeatedly, while the term is longer than three units.
fn strip(b: &mut Vec<u16>, subst_count: usize) {
    while b.len() > 3 {
        let len = b.len();
        if (len + subst_count > 5 && ends(b, "nd"))
            || (len + subst_count > 4 && (ends(b, "em") || ends(b, "er")))
        {
            b.truncate(len - 2);
        } else if matches!(ch(b[len - 1]), 'e' | 's' | 'n' | 't') {
            b.truncate(len - 1);
        } else {
            break;
        }
    }
}

/// GermanStemmer.optimize: "erin*" (female plurals) loses its '*' and is
/// stripped again; a final 'z' becomes 'x' (Matrizen -> Matrix).
fn optimize(b: &mut Vec<u16>, subst_count: usize) {
    if b.len() > 5 && ends(b, "erin*") {
        b.pop();
        strip(b, subst_count);
    }
    if b.last() == Some(&u('z')) {
        *b.last_mut().unwrap() = u('x');
    }
}

/// GermanStemmer.resubstitute: the tokens of `substitute` expanded back
/// (umlauts stay folded, "ß" stays "ss").
fn resubstitute(b: &mut Vec<u16>) {
    let mut c = 0;
    while c < b.len() {
        let pair = match ch(b[c]) {
            '*' => {
                b[c] = b[c - 1];
                None
            }
            '$' => {
                b[c] = u('s');
                b.splice(c + 1..c + 1, [u('c'), u('h')]);
                None
            }
            '§' => Some(('c', 'h')),
            '%' => Some(('e', 'i')),
            '&' => Some(('i', 'e')),
            '#' => Some(('i', 'g')),
            '!' => Some(('s', 't')),
            _ => None,
        };
        if let Some((first, second)) = pair {
            b[c] = u(first);
            b.insert(c + 1, u(second));
        }
        c += 1;
    }
}

/// GermanStemmer.removeParticleDenotion: the first "gege" loses its first "ge".
fn remove_particle_denotion(b: &mut Vec<u16>) {
    if b.len() > 4 {
        let gege: Vec<u16> = "gege".encode_utf16().collect();
        if let Some(c) = (0..b.len() - 3).find(|&c| b[c..c + 4] == gege[..]) {
            b.drain(c..c + 2);
        }
    }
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
        for (input, expected) in [("sängerinnen", "sangerinn"), ("häuser", "haus"), ("bücher", "buch"), ("", "")] {
            check(light, input, expected);
        }
    }

    #[test]
    fn minimal_examples() {
        for (input, expected) in [
            ("sängerinnen", "sangerin"),
            ("frauen", "frau"),
            ("kenntnisse", "kenntnis"),
            ("staates", "staat"),
            ("bilder", "bild"),
            ("boote", "boot"),
            ("götter", "gott"),
            ("äpfel", "apfel"),
            ("", ""),
        ] {
            check(minimal, input, expected);
        }
    }

    // From TestGermanStemFilter's data.txt.
    #[test]
    fn stem_examples() {
        for (input, expected) in [
            ("häufig", "haufig"),
            ("abschließender", "abschliess"),
            ("Tischen", "tisch"),
            ("Häusern", "hau"),
            ("hauen", "hau"),
            ("Dramen", "dram"),
            ("Ausmaß", "ausmass"),
            ("xxxxxnd", "xxxxx"),
            ("xxxxxetende", "xxxxx"),
            ("xxe", "xxe"),
            ("xxem", "xxem"),
            ("xxxnd", "xxxnd"),
            ("", ""),
        ] {
            check(stem, input, expected);
        }
    }

    #[test]
    fn stem_lower_cases_terms_it_does_not_stem() {
        check(stem, "Tische2", "tische2");
        check(stem, "\u{130}X", "i\u{307}x");
        // A final capital sigma lower-cases to U+03C2, another one to U+03C3.
        check(stem, "\u{39F}\u{394}\u{39F}\u{3A3}", "\u{3BF}\u{3B4}\u{3BF}\u{3C2}");
        check(stem, "\u{3A3}\u{391}", "\u{3C3}\u{3B1}");
    }
}
