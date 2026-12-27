// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/fr/{FrenchLightStemmer,FrenchMinimalStemmer}.java
// Origin license: Apache-2.0, both stemmers with Jacques Savoy's BSD notice (below; Apache notice preserved in
//   THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Both stemmers are updated from code at http://members.unine.ch/jacques.savoy/clef/, whose copyright follows:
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
// French light and minimal stemmers (FrenchLightStemFilter and
// FrenchMinimalStemFilter stem every non-keyword token, nothing more).

use super::util::{delete, ends_with};
use crate::core::java_is_letter;

const fn u(c: char) -> u16 {
    c as u16
}

/// Character.isLetter(char) of one UTF-16 unit (a surrogate is no letter).
fn is_letter(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(java_is_letter)
}

/// FrenchLightStemmer.stem: Savoy's "UniNE" light stemmer.
pub fn light(term: &mut Vec<u16>) {
    let n = term.len();
    let len = light_len(term, n);
    term.truncate(len);
}

fn light_len(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && s[len - 1] == u('x') {
        if s[len - 3] == u('a') && s[len - 2] == u('u') && s[len - 4] != u('e') {
            s[len - 2] = u('l');
        }
        len -= 1;
    }

    if len > 3 && s[len - 1] == u('x') {
        len -= 1;
    }

    if len > 3 && s[len - 1] == u('s') {
        len -= 1;
    }

    if len > 9 && ends_with(s, len, "issement") {
        len -= 6;
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 8 && ends_with(s, len, "issant") {
        len -= 4;
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 6 && ends_with(s, len, "ement") {
        len -= 4;
        if len > 3 && ends_with(s, len, "ive") {
            len -= 1;
            s[len - 1] = u('f');
        }
        return norm(s, len);
    }

    if len > 11 && ends_with(s, len, "ficatrice") {
        len -= 5;
        s[len - 2] = u('e');
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 10 && ends_with(s, len, "ficateur") {
        len -= 4;
        s[len - 2] = u('e');
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 9 && ends_with(s, len, "catrice") {
        len -= 3;
        s[len - 4] = u('q');
        s[len - 3] = u('u');
        s[len - 2] = u('e');
        // s[len - 1] is already 'r'
        return norm(s, len);
    }

    if len > 8 && ends_with(s, len, "cateur") {
        len -= 2;
        s[len - 4] = u('q');
        s[len - 3] = u('u');
        s[len - 2] = u('e');
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 8 && ends_with(s, len, "atrice") {
        len -= 4;
        s[len - 2] = u('e');
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 7 && ends_with(s, len, "ateur") {
        len -= 3;
        s[len - 2] = u('e');
        s[len - 1] = u('r');
        return norm(s, len);
    }

    // No return: the rules below see the rewritten "teur".
    if len > 6 && ends_with(s, len, "trice") {
        len -= 1;
        s[len - 3] = u('e');
        s[len - 2] = u('u');
        s[len - 1] = u('r');
    }

    if len > 5 && ends_with(s, len, "ième") {
        return norm(s, len - 4);
    }

    if len > 7 && ends_with(s, len, "teuse") {
        len -= 2;
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 6 && ends_with(s, len, "teur") {
        len -= 1;
        s[len - 1] = u('r');
        return norm(s, len);
    }

    if len > 5 && ends_with(s, len, "euse") {
        return norm(s, len - 2);
    }

    if len > 8 && ends_with(s, len, "ère") {
        len -= 1;
        s[len - 2] = u('e');
        return norm(s, len);
    }

    if len > 7 && ends_with(s, len, "ive") {
        len -= 1;
        s[len - 1] = u('f');
        return norm(s, len);
    }

    if len > 4 && (ends_with(s, len, "folle") || ends_with(s, len, "molle")) {
        len -= 2;
        s[len - 1] = u('u');
        return norm(s, len);
    }

    if len > 9 && ends_with(s, len, "nnelle") {
        return norm(s, len - 5);
    }

    if len > 9 && ends_with(s, len, "nnel") {
        return norm(s, len - 3);
    }

    if len > 4 && ends_with(s, len, "ète") {
        len -= 1;
        s[len - 2] = u('e');
    }

    if len > 8 && ends_with(s, len, "ique") {
        len -= 4;
    }

    if len > 8 && ends_with(s, len, "esse") {
        return norm(s, len - 3);
    }

    if len > 7 && ends_with(s, len, "inage") {
        return norm(s, len - 3);
    }

    if len > 9 && ends_with(s, len, "isation") {
        len -= 7;
        if len > 5 && ends_with(s, len, "ual") {
            s[len - 2] = u('e');
        }
        return norm(s, len);
    }

    if len > 9 && ends_with(s, len, "isateur") {
        return norm(s, len - 7);
    }

    if len > 8 && ends_with(s, len, "ation") {
        return norm(s, len - 5);
    }

    if len > 8 && ends_with(s, len, "ition") {
        return norm(s, len - 5);
    }

    norm(s, len)
}

/// FrenchLightStemmer.norm: accents folded, doubled letters collapsed and a
/// last few endings removed, in words of more than four units.
fn norm(s: &mut [u16], mut len: usize) -> usize {
    if len > 4 {
        for unit in s[..len].iter_mut() {
            let folded = match char::from_u32(*unit as u32) {
                Some('à' | 'á' | 'â') => 'a',
                Some('ô') => 'o',
                Some('è' | 'é' | 'ê') => 'e',
                Some('ù' | 'û') => 'u',
                Some('î') => 'i',
                Some('ç') => 'c',
                _ => continue,
            };
            *unit = u(folded);
        }

        // A run of one letter shrinks to one unit; digits and other non-letters stay.
        let mut ch = s[0];
        let mut i = 1;
        while i < len {
            if s[i] == ch && is_letter(ch) {
                len = delete(s, i, len);
            } else {
                ch = s[i];
                i += 1;
            }
        }
    }

    if len > 4 && ends_with(s, len, "ie") {
        len -= 2;
    }

    if len > 4 {
        if s[len - 1] == u('r') {
            len -= 1;
        }
        if s[len - 1] == u('e') {
            len -= 1;
        }
        if s[len - 1] == u('e') {
            len -= 1;
        }
        if s[len - 1] == s[len - 2] && is_letter(s[len - 1]) {
            len -= 1;
        }
    }
    len
}

/// FrenchMinimalStemmer.stem: Savoy's minimal (plural) stemmer.
pub fn minimal(term: &mut Vec<u16>) {
    let n = term.len();
    let len = minimal_len(term, n);
    term.truncate(len);
}

fn minimal_len(s: &mut [u16], mut len: usize) -> usize {
    if len < 6 {
        return len;
    }

    if s[len - 1] == u('x') {
        if s[len - 3] == u('a') && s[len - 2] == u('u') {
            s[len - 2] = u('l');
        }
        return len - 1;
    }

    if s[len - 1] == u('s') {
        len -= 1;
    }
    if s[len - 1] == u('r') {
        len -= 1;
    }
    if s[len - 1] == u('e') {
        len -= 1;
    }
    if s[len - 1] == u('é') {
        len -= 1;
    }
    if s[len - 1] == s[len - 2] && is_letter(s[len - 1]) {
        len -= 1;
    }
    len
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
            ("chevaux", "cheval"),
            ("hiboux", "hibou"),
            ("chantés", "chant"),
            ("baronnes", "baron"),
            ("anneaux", "aneau"),
            ("affreuse", "afreu"),
            ("investissement", "investi"),
            ("assourdissant", "asourdi"),
            ("administrativement", "administratif"),
            ("justificatrice", "justifi"),
            ("educatrice", "eduqu"),
            ("communicateur", "comuniqu"),
            ("productrice", "product"),
            ("caissière", "caisi"),
            ("folle", "fou"),
            ("personnelle", "person"),
            ("complète", "complet"),
            ("aromatique", "aromat"),
            ("ritualisation", "rituel"),
            ("disposition", "dispos"),
            // SOLR-3463: runs of digits stay, runs of letters collapse.
            ("1234555", "1234555"),
            ("12333345", "12333345"),
            ("abcccddeef", "abcdef"),
            ("créées", "cre"),
            ("22hh00", "22h00"),
            ("", ""),
        ] {
            check(light, input, expected);
        }
    }

    #[test]
    fn minimal_examples() {
        for (input, expected) in [
            ("chevaux", "cheval"),
            ("hiboux", "hibou"),
            ("chantés", "chant"),
            ("chanter", "chant"),
            ("chante", "chant"),
            ("baronnes", "baron"),
            ("barons", "baron"),
            ("baron", "baron"),
            ("1234555", "1234555"),
            ("12333345", "12333345"),
            ("abcdeff", "abcdef"),
            ("abcccddeef", "abcccddeef"),
            ("créées", "cré"),
            ("22hh00", "22hh00"),
            ("", ""),
        ] {
            check(minimal, input, expected);
        }
    }
}
