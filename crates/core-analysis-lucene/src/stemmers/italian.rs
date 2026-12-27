// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/it/ItalianLightStemmer.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (below; Apache notice preserved in
//   THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// ItalianLightStemmer is updated from code at http://members.unine.ch/jacques.savoy/clef/, whose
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
// Italian light stemmer (ItalianLightStemFilter stems every non-keyword
// token, nothing more).

const fn u(c: char) -> u16 {
    c as u16
}

/// ItalianLightStemmer.stem: Savoy's light stemmer (CLEF 2001): accents
/// folded and the final vowel (or "ie", "he", "hi", "ii", "ia", "io") removed,
/// in words of six or more units.
pub fn light(term: &mut Vec<u16>) {
    let n = term.len();
    let len = light_len(term, n);
    term.truncate(len);
}

fn light_len(s: &mut [u16], len: usize) -> usize {
    if len < 6 {
        return len;
    }

    for unit in s[..len].iter_mut() {
        let folded = match char::from_u32(*unit as u32) {
            Some('à' | 'á' | 'â' | 'ä') => 'a',
            Some('ò' | 'ó' | 'ô' | 'ö') => 'o',
            Some('è' | 'é' | 'ê' | 'ë') => 'e',
            Some('ù' | 'ú' | 'û' | 'ü') => 'u',
            Some('ì' | 'í' | 'î' | 'ï') => 'i',
            _ => continue,
        };
        *unit = u(folded);
    }

    let before = s[len - 2];
    let two = match char::from_u32(s[len - 1] as u32) {
        Some('e') => before == u('i') || before == u('h'),
        Some('i') => before == u('h') || before == u('i'),
        Some('a' | 'o') => before == u('i'),
        _ => return len,
    };
    if two {
        len - 2
    } else {
        len - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        light(&mut term);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "{input}");
    }

    #[test]
    fn examples() {
        for (input, expected) in [
            ("abbandonata", "abbandonat"),
            ("abbandonati", "abbandonat"),
            ("bianchi", "bianc"),
            ("ragazzo", "ragazz"),
            ("ministeri", "minister"),
            ("libertà", "libert"),
            // Words of less than six units are left alone, accents included.
            ("città", "città"),
            ("cane", "cane"),
            ("", ""),
        ] {
            check(input, expected);
        }
    }
}
