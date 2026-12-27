// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/fi/{FinnishLightStemmer,FinnishLightStemFilter}.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (both preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Savoy's light stemmer for Finnish (CLEF 2003). The stem filter only calls
// the stemmer on non-keyword tokens.

use super::util::{delete, ends_with};

/// FinnishLightStemmer.stem
pub fn light(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem(term, len);
    term.truncate(len);
}

fn is(c: u16, chars: &[char]) -> bool {
    chars.iter().any(|&x| c == x as u16)
}

fn stem(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }

    for c in s[..len].iter_mut() {
        if is(*c, &['ä', 'å']) {
            *c = 'a' as u16;
        } else if *c == 'ö' as u16 {
            *c = 'o' as u16;
        }
    }

    let len = step1(s, len);
    let len = step2(s, len);
    let len = step3(s, len);
    let len = norm1(s, len);
    norm2(s, len)
}

fn step1(s: &mut [u16], len: usize) -> usize {
    if len > 8 {
        if ends_with(s, len, "kin") {
            return step1(s, len - 3);
        }
        if ends_with(s, len, "ko") {
            return step1(s, len - 2);
        }
    }

    if len > 11 {
        if ends_with(s, len, "dellinen") {
            return len - 8;
        }
        if ends_with(s, len, "dellisuus") {
            return len - 9;
        }
    }
    len
}

fn step2(s: &mut [u16], len: usize) -> usize {
    if len > 5 {
        if ends_with(s, len, "lla") || ends_with(s, len, "tse") || ends_with(s, len, "sti") {
            return len - 3;
        }

        if ends_with(s, len, "ni") {
            return len - 2;
        }

        if ends_with(s, len, "aa") {
            return len - 1; // aa -> a
        }
    }

    len
}

fn step3(s: &mut [u16], len: usize) -> usize {
    if len > 8 {
        if ends_with(s, len, "nnen") {
            s[len - 4] = 's' as u16;
            return len - 3;
        }

        if ends_with(s, len, "ntena") {
            s[len - 5] = 's' as u16;
            return len - 4;
        }

        if ends_with(s, len, "tten") {
            return len - 4;
        }

        if ends_with(s, len, "eiden") {
            return len - 5;
        }
    }

    if len > 6 {
        if ["neen", "niin", "seen", "teen", "inen"].iter().any(|x| ends_with(s, len, x)) {
            return len - 4;
        }

        if s[len - 3] == 'h' as u16 && is_vowel(s[len - 2]) && s[len - 1] == 'n' as u16 {
            return len - 3;
        }

        if ends_with(s, len, "den") {
            s[len - 3] = 's' as u16;
            return len - 2;
        }

        if ends_with(s, len, "ksen") {
            s[len - 4] = 's' as u16;
            return len - 3;
        }

        if ["ssa", "sta", "lla", "lta", "tta", "ksi", "lle"].iter().any(|x| ends_with(s, len, x)) {
            return len - 3;
        }
    }

    if len > 5 {
        if ends_with(s, len, "na") || ends_with(s, len, "ne") {
            return len - 2;
        }

        if ends_with(s, len, "nei") {
            return len - 3;
        }
    }

    if len > 4 {
        if ends_with(s, len, "ja") || ends_with(s, len, "ta") {
            return len - 2;
        }

        if s[len - 1] == 'a' as u16 {
            return len - 1;
        }

        if s[len - 1] == 'n' as u16 && is_vowel(s[len - 2]) {
            return len - 2;
        }

        if s[len - 1] == 'n' as u16 {
            return len - 1;
        }
    }

    len
}

fn norm1(s: &mut [u16], len: usize) -> usize {
    if len > 5 && ends_with(s, len, "hde") {
        s[len - 3] = 'k' as u16;
        s[len - 2] = 's' as u16;
        s[len - 1] = 'i' as u16;
    }

    if len > 4 && (ends_with(s, len, "ei") || ends_with(s, len, "at")) {
        return len - 2;
    }

    if len > 3 && is(s[len - 1], &['t', 's', 'j', 'e', 'a', 'i']) {
        return len - 1;
    }

    len
}

fn norm2(s: &mut [u16], mut len: usize) -> usize {
    if len > 8 && is(s[len - 1], &['e', 'o', 'u']) {
        len -= 1;
    }

    if len > 4 {
        if s[len - 1] == 'i' as u16 {
            len -= 1;
        }

        if len > 4 {
            // a doubled k, p or t loses its second unit; after a deletion
            // the unit now at `i` is compared to the same `ch` again
            let mut ch = s[0];
            let mut i = 1;
            while i < len {
                if s[i] == ch && is(ch, &['k', 'p', 't']) {
                    len = delete(s, i, len);
                } else {
                    ch = s[i];
                    i += 1;
                }
            }
        }
    }

    len
}

fn is_vowel(ch: u16) -> bool {
    is(ch, &['a', 'e', 'i', 'o', 'u', 'y'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str) -> String {
        let mut t: Vec<u16> = input.encode_utf16().collect();
        light(&mut t);
        String::from_utf16(&t).unwrap()
    }

    // TestFinnishLightStemFilterFactory and lines of filighttestdata.zip
    #[test]
    fn examples() {
        for (i, o) in [
            ("aseistettujen", "aseistet"),
            ("aa", "aa"),
            ("aachenin", "aachen"),
            ("allekirjoittavat", "allekirjoitav"),
            ("eduskuntaryhmille", "eduskuntaryhm"),
            ("hyökyä", "hyoky"),
            ("aikalisän", "aikal"),
            ("elokuvasäätiön", "elokuvasaat"),
            ("", ""),
        ] {
            assert_eq!(run(i), o, "{i}");
        }
    }
}
