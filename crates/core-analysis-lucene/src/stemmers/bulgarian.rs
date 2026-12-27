// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/bg/BulgarianStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// BulgarianStemmer, the light stemmer of Savoy's "Searching Strategies for
// the Bulgarian Language". Its stem filter only stems non-keyword tokens.

use super::util::ends_with;

/// BulgarianStemmer.stem
pub fn stem(term: &mut Vec<u16>) {
    let len = stem_len(term);
    term.truncate(len);
}

fn stem_len(s: &mut [u16]) -> usize {
    let mut len = s.len();
    if len < 4 {
        return len;
    }
    if len > 5 && ends_with(s, len, "ища") {
        return len - 3;
    }

    len = remove_article(s, len);
    len = remove_plural(s, len);

    if len > 3 {
        if ends_with(s, len, "я") {
            len -= 1;
        }
        if ends_with(s, len, "а") || ends_with(s, len, "о") || ends_with(s, len, "е") {
            len -= 1;
        }
    }

    // ен -> н (the paper lists this rule twice; Lucene, like the paper's
    // Perl implementation, applies it once)
    if len > 4 && ends_with(s, len, "ен") {
        s[len - 2] = 'н' as u16;
        len -= 1;
    }

    // ъN -> N
    if len > 5 && s[len - 2] == 'ъ' as u16 {
        s[len - 2] = s[len - 1];
        len -= 1;
    }
    len
}

/// Mainly the definite article.
fn remove_article(s: &[u16], len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ият") {
        return len - 3;
    }
    if len > 5
        && (ends_with(s, len, "ът")
            || ends_with(s, len, "то")
            || ends_with(s, len, "те")
            || ends_with(s, len, "та")
            || ends_with(s, len, "ия"))
    {
        return len - 2;
    }
    if len > 4 && ends_with(s, len, "ят") {
        return len - 2;
    }
    len
}

fn remove_plural(s: &mut [u16], len: usize) -> usize {
    if len > 6 {
        if ends_with(s, len, "овци") {
            return len - 3; // -> о
        }
        if ends_with(s, len, "ове") {
            return len - 3;
        }
        if ends_with(s, len, "еве") {
            s[len - 3] = 'й' as u16;
            return len - 2;
        }
    }
    if len > 5 {
        if ends_with(s, len, "ища") {
            return len - 3;
        }
        if ends_with(s, len, "та") {
            return len - 2;
        }
        if ends_with(s, len, "ци") {
            s[len - 2] = 'к' as u16;
            return len - 1;
        }
        if ends_with(s, len, "зи") {
            s[len - 2] = 'г' as u16;
            return len - 1;
        }
        if s[len - 3] == 'е' as u16 && s[len - 1] == 'и' as u16 {
            s[len - 3] = 'я' as u16; // е -> я, и removed
            return len - 1;
        }
    }
    if len > 4 {
        if ends_with(s, len, "си") {
            s[len - 2] = 'х' as u16;
            return len - 1;
        }
        if ends_with(s, len, "и") {
            return len - 1;
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str) -> String {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term);
        String::from_utf16(&term).unwrap()
    }

    fn check(pairs: &[(&str, &str)]) {
        for (input, expected) in pairs {
            assert_eq!(run(input), *expected, "input {input}");
        }
    }

    // TestBulgarianStemmer (through BulgarianAnalyzer; the inputs are lowercase
    // single words, none a stop word).
    #[test]
    fn masculine_nouns() {
        check(&[
            // -и pattern
            ("град", "град"),
            ("града", "град"),
            ("градът", "град"),
            ("градове", "град"),
            ("градовете", "град"),
            // -ове pattern
            ("народ", "народ"),
            ("народа", "народ"),
            ("народът", "народ"),
            ("народи", "народ"),
            ("народите", "народ"),
            ("народе", "народ"),
            // -ища pattern
            ("път", "път"),
            ("пътя", "път"),
            ("пътят", "път"),
            ("пътища", "път"),
            ("пътищата", "път"),
            // -чета pattern
            ("градец", "градец"),
            ("градеца", "градец"),
            ("градецът", "градец"),
            ("градовце", "градовц"),
            ("градовцете", "градовц"),
            // -овци pattern
            ("дядо", "дяд"),
            ("дядото", "дяд"),
            ("дядовци", "дяд"),
            ("дядовците", "дяд"),
            // -е pattern
            ("мъж", "мъж"),
            ("мъжа", "мъж"),
            ("мъже", "мъж"),
            ("мъжете", "мъж"),
            ("мъжо", "мъж"),
            ("мъжът", "мъжът"),
            // -а pattern
            ("крак", "крак"),
            ("крака", "крак"),
            ("кракът", "крак"),
            ("краката", "крак"),
            // брат
            ("брат", "брат"),
            ("брата", "брат"),
            ("братът", "брат"),
            ("братя", "брат"),
            ("братята", "брат"),
            ("брате", "брат"),
        ]);
    }

    #[test]
    fn feminine_nouns() {
        check(&[("вест", "вест"), ("вестта", "вест"), ("вести", "вест"), ("вестите", "вест")]);
    }

    #[test]
    fn neuter_nouns() {
        check(&[
            // -а pattern
            ("дърво", "дърв"),
            ("дървото", "дърв"),
            ("дърва", "дърв"),
            ("дървета", "дърв"),
            ("дървата", "дърв"),
            ("дърветата", "дърв"),
            // -та pattern
            ("море", "мор"),
            ("морето", "мор"),
            ("морета", "мор"),
            ("моретата", "мор"),
            // -я pattern
            ("изключение", "изключени"),
            ("изключението", "изключени"),
            ("изключенията", "изключени"),
            ("изключения", "изключн"),
        ]);
    }

    #[test]
    fn adjectives() {
        check(&[
            ("красив", "красив"),
            ("красивия", "красив"),
            ("красивият", "красив"),
            ("красива", "красив"),
            ("красивата", "красив"),
            ("красиво", "красив"),
            ("красивото", "красив"),
            ("красиви", "красив"),
            ("красивите", "красив"),
        ]);
    }

    #[test]
    fn exceptions() {
        check(&[
            // ци -> к
            ("собственик", "собственик"),
            ("собственика", "собственик"),
            ("собственикът", "собственик"),
            ("собственици", "собственик"),
            ("собствениците", "собственик"),
            // зи -> г
            ("подлог", "подлог"),
            ("подлога", "подлог"),
            ("подлогът", "подлог"),
            ("подлози", "подлог"),
            ("подлозите", "подлог"),
            // си -> х
            ("кожух", "кожух"),
            ("кожуха", "кожух"),
            ("кожухът", "кожух"),
            ("кожуси", "кожух"),
            ("кожусите", "кожух"),
            // ъ deletion
            ("център", "центр"),
            ("центъра", "центр"),
            ("центърът", "центр"),
            ("центрове", "центр"),
            ("центровете", "центр"),
            // е*и -> я*
            ("промяна", "промян"),
            ("промяната", "промян"),
            ("промени", "промян"),
            ("промените", "промян"),
            // ен -> н
            ("песен", "песн"),
            ("песента", "песн"),
            ("песни", "песн"),
            ("песните", "песн"),
            // -еве -> й
            ("строй", "строй"),
            ("строеве", "строй"),
            ("строевете", "строй"),
            ("строя", "стр"),
            ("строят", "стр"),
        ]);
    }

    #[test]
    fn empty_term() {
        // testEmptyTerm
        check(&[("", "")]);
    }
}
