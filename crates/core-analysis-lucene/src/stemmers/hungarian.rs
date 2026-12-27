// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/hu/{HungarianLightStemmer,HungarianLightStemFilter}.java
// Origin license: Apache-2.0, with Jacques Savoy's BSD notice (both preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Savoy's UniNE light stemmer for Hungarian. The stem filter only calls the
// stemmer on non-keyword tokens.

use super::util::ends_with;

/// HungarianLightStemmer.stem
pub fn light(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem(term, len);
    term.truncate(len);
}

fn ch(c: u16) -> Option<char> {
    char::from_u32(u32::from(c))
}

fn any_suffix(s: &[u16], len: usize, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|x| ends_with(s, len, x))
}

fn stem(s: &mut [u16], len: usize) -> usize {
    for c in s[..len].iter_mut() {
        let r = match ch(*c) {
            Some('á') => 'a',
            Some('ë' | 'é') => 'e',
            Some('í') => 'i',
            Some('ó' | 'ő' | 'õ' | 'ö') => 'o',
            Some('ú' | 'ű' | 'ũ' | 'û' | 'ü') => 'u',
            _ => continue,
        };
        *c = r as u16;
    }

    let len = remove_case(s, len);
    let len = remove_possessive(s, len);
    let len = remove_plural(s, len);
    normalize(s, len)
}

fn remove_case(s: &[u16], len: usize) -> usize {
    if len > 6 && ends_with(s, len, "kent") {
        return len - 4;
    }

    if len > 5 {
        if any_suffix(
            s,
            len,
            &["nak", "nek", "val", "vel", "ert", "rol", "ban", "ben", "bol", "nal", "nel", "hoz", "hez", "tol"],
        ) {
            return len - 3;
        }

        if (ends_with(s, len, "al") || ends_with(s, len, "el"))
            && !is_vowel(s[len - 3])
            && s[len - 3] == s[len - 4]
        {
            return len - 3;
        }
    }

    if len > 4 {
        if any_suffix(s, len, &["at", "et", "ot", "va", "ve", "ra", "re", "ba", "be", "ul", "ig"]) {
            return len - 2;
        }

        if (ends_with(s, len, "on") || ends_with(s, len, "en")) && !is_vowel(s[len - 3]) {
            return len - 2;
        }

        match ch(s[len - 1]) {
            Some('t' | 'n') => return len - 1,
            Some('a' | 'e') => {
                if s[len - 2] == s[len - 3] && !is_vowel(s[len - 2]) {
                    return len - 2;
                }
            }
            _ => {}
        }
    }

    len
}

fn remove_possessive(s: &[u16], len: usize) -> usize {
    if len > 6 {
        if !is_vowel(s[len - 5]) && any_suffix(s, len, &["atok", "otok", "etek"]) {
            return len - 4;
        }

        if ends_with(s, len, "itek") || ends_with(s, len, "itok") {
            return len - 4;
        }
    }

    if len > 5 {
        if !is_vowel(s[len - 4]) && any_suffix(s, len, &["unk", "tok", "tek"]) {
            return len - 3;
        }

        if is_vowel(s[len - 4]) && ends_with(s, len, "juk") {
            return len - 3;
        }

        if ends_with(s, len, "ink") {
            return len - 3;
        }
    }

    if len > 4 {
        if !is_vowel(s[len - 3]) && any_suffix(s, len, &["am", "em", "om", "ad", "ed", "od", "uk"]) {
            return len - 2;
        }

        if is_vowel(s[len - 3]) && any_suffix(s, len, &["nk", "ja", "je"]) {
            return len - 2;
        }

        if any_suffix(s, len, &["im", "id", "ik"]) {
            return len - 2;
        }
    }

    if len > 3 {
        match ch(s[len - 1]) {
            Some('a' | 'e') if !is_vowel(s[len - 2]) => return len - 1,
            Some('m' | 'd') if is_vowel(s[len - 2]) => return len - 1,
            Some('i') => return len - 1,
            _ => {}
        }
    }

    len
}

fn remove_plural(s: &[u16], len: usize) -> usize {
    if len > 3 && s[len - 1] == 'k' as u16 {
        // Java's 'a'/'o'/'e' case falls through to the default when len <= 4
        return match ch(s[len - 2]) {
            Some('a' | 'o' | 'e') if len > 4 => len - 2,
            _ => len - 1,
        };
    }
    len
}

fn normalize(s: &[u16], len: usize) -> usize {
    if len > 3 && matches!(ch(s[len - 1]), Some('a' | 'e' | 'i' | 'o')) {
        return len - 1;
    }
    len
}

fn is_vowel(c: u16) -> bool {
    matches!(ch(c), Some('a' | 'e' | 'i' | 'o' | 'u' | 'y'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str) -> String {
        let mut t: Vec<u16> = input.encode_utf16().collect();
        light(&mut t);
        String::from_utf16(&t).unwrap()
    }

    // TestHungarianLightStemFilterFactory and lines of hulighttestdata.zip
    #[test]
    fn examples() {
        for (i, o) in [
            ("házakat", "haz"),
            ("abazinok", "abazin"),
            ("abazin", "abaz"),
            ("abba", "abb"),
            ("béta-változata", "beta-valtozat"),
            ("megosztunk", "megoszt"),
            ("", ""),
        ] {
            assert_eq!(run(i), o, "{i}");
        }
    }
}
