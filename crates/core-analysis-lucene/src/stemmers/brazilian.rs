// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/br/{BrazilianStemmer,BrazilianStemFilter}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Brazilian Portuguese stemmer. The Java works on java.lang.String
// (UTF-16 units, as here), lower-cases with String.toLowerCase(pt-BR) and
// keeps its regions R1, R2 and RV as strings computed once, before the
// steps: later steps test the regions of the unchanged term, as the Java
// does. JVM artifact: the stemmer's instance fields (CT, R1, R2, RV, TERM)
// become locals; TERM is only read by a debug log and is dropped.

use crate::core::{java_general_category, java_is_letter};
use crate::standard::java_to_lower;

/// BrazilianStemmer.stem: the term's stem; None when the term (after
/// lower-casing and trimming a leading and a trailing punctuation char) is
/// shorter than 3 or longer than 29 units. A term with a unit that is not a
/// letter is only lower-cased, de-accented and trimmed.
pub fn stem(term: &[u16]) -> Option<Vec<u16>> {
    let mut ct = create_ct(term);
    if !is_indexable(&ct) {
        return None;
    }
    if !is_stemmable(&ct) {
        return Some(ct);
    }
    let r1 = get_r1(Some(&ct));
    let r2 = get_r1(r1.as_deref());
    let rv = get_rv(&ct);
    let regions = Regions { r1: r1.as_deref(), r2: r2.as_deref(), rv: rv.as_deref() };

    let altered = step1(&mut ct, &regions) || step2(&mut ct, regions.rv);
    if altered {
        step3(&mut ct, regions.rv);
    } else {
        step4(&mut ct, regions.rv);
    }
    step5(&mut ct, regions.rv);
    Some(ct)
}

/// BrazilianStemFilter's per-token step: a term not marked a keyword becomes
/// its stem when the stemmer gives one that differs. (The filter's
/// exclusion set is a private field Lucene 10.5.2 never sets: always null.)
pub fn stem_filter(term: &mut Vec<u16>, keyword: bool) {
    if !keyword {
        if let Some(s) = stem(term) {
            if s != *term {
                *term = s;
            }
        }
    }
}

struct Regions<'a> {
    r1: Option<&'a [u16]>,
    r2: Option<&'a [u16]>,
    rv: Option<&'a [u16]>,
}

/// isStemmable: every unit is a letter (Character.isLetter(char): a
/// surrogate unit is not)
fn is_stemmable(term: &[u16]) -> bool {
    term.iter().all(|&u| char::from_u32(u32::from(u)).is_some_and(java_is_letter))
}

/// isIndexable
fn is_indexable(term: &[u16]) -> bool {
    term.len() < 30 && term.len() > 2
}

fn is_vowel(u: u16) -> bool {
    matches!(u, 0x61 | 0x65 | 0x69 | 0x6F | 0x75) // a e i o u
}

/// getR1: the region after the first non-vowel following a vowel
fn get_r1(value: Option<&[u16]>) -> Option<Vec<u16>> {
    let value = value?;
    let i = value.len() as isize - 1;
    // find 1st vowel
    let mut j: isize = 0;
    while j < i && !is_vowel(value[j as usize]) {
        j += 1;
    }
    if j >= i {
        return None;
    }
    // find 1st non-vowel
    while j < i && is_vowel(value[j as usize]) {
        j += 1;
    }
    if j >= i {
        return None;
    }
    Some(value[j as usize + 1..].to_vec())
}

/// getRV
fn get_rv(value: &[u16]) -> Option<Vec<u16>> {
    let i = value.len() as isize - 1;
    // if the second letter is a consonant: the region after the next vowel
    if i > 0 && !is_vowel(value[1]) {
        let mut j: isize = 2;
        while j < i && !is_vowel(value[j as usize]) {
            j += 1;
        }
        if j < i {
            return Some(value[j as usize + 1..].to_vec());
        }
    }
    // if the first two letters are vowels: the region after the next consonant
    if i > 1 && is_vowel(value[0]) && is_vowel(value[1]) {
        let mut j: isize = 2;
        while j < i && is_vowel(value[j as usize]) {
            j += 1;
        }
        if j < i {
            return Some(value[j as usize + 1..].to_vec());
        }
    }
    // otherwise (consonant-vowel case): the region after the third letter
    if i > 2 {
        return Some(value[3..].to_vec());
    }
    None
}

/// changeTerm: lower-case (pt-BR), then fold the Portuguese accents (only
/// these: à, for one, stays)
fn change_term(value: &[u16]) -> Vec<u16> {
    to_lower_case_pt_br(value)
        .into_iter()
        .map(|u| match u {
            0xE1 | 0xE2 | 0xE3 => 0x61, // á â ã -> a
            0xE9 | 0xEA => 0x65, // é ê -> e
            0xED => 0x69, // í -> i
            0xF3 | 0xF4 | 0xF5 => 0x6F, // ó ô õ -> o
            0xFA | 0xFC => 0x75, // ú ü -> u
            0xE7 => 0x63, // ç -> c
            0xF1 => 0x6E, // ñ -> n
            _ => u,
        })
        .collect()
}

/// String.toLowerCase(Locale pt-BR). Only tr, az and lt have locale rules in
/// the JDK, so this is the root lower case: Character.toLowerCase per code
/// point (a lone surrogate stays), except U+0130 -> "i\u0307" and U+03A3 ->
/// final sigma U+03C2 where the JDK's final-cased condition holds.
fn to_lower_case_pt_br(s: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len() + 1);
    let mut i = 0;
    while i < s.len() {
        let (cp, n) = code_point_at(s, i);
        match cp {
            0x0130 => out.extend_from_slice(&[0x69, 0x0307]),
            0x03A3 => out.push(if is_final_cased(s, i) { 0x03C2 } else { 0x03C3 }),
            _ => match char::from_u32(cp) {
                Some(c) => {
                    let mut buf = [0u16; 2];
                    out.extend_from_slice(java_to_lower(c).encode_utf16(&mut buf));
                }
                None => out.push(cp as u16), // lone surrogate
            },
        }
        i += n;
    }
    out
}

/// String.codePointAt: the code point at `i` and its length in units
fn code_point_at(s: &[u16], i: usize) -> (u32, usize) {
    let u = s[i];
    if (0xD800..0xDC00).contains(&u) && i + 1 < s.len() && (0xDC00..0xE000).contains(&s[i + 1]) {
        let cp = 0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(s[i + 1]) - 0xDC00);
        return (cp, 2);
    }
    (u32::from(u), 1)
}

/// String.codePointBefore: the code point ending at `i` and its length
fn code_point_before(s: &[u16], i: usize) -> (u32, usize) {
    let u = s[i - 1];
    if (0xDC00..0xE000).contains(&u) && i >= 2 && (0xD800..0xDC00).contains(&s[i - 2]) {
        let cp = 0x10000 + ((u32::from(s[i - 2]) - 0xD800) << 10) + (u32::from(u) - 0xDC00);
        return (cp, 2);
    }
    (u32::from(u), 1)
}

/// The JDK's final-cased condition for the sigma at `index`: within its
/// word, a cased code point precedes it and none follows.
///
/// The JDK delimits the word with BreakIterator.getWordInstance; that
/// iterator is not ported here. Approximation: a word is a run of letters,
/// marks and decimal digits (word boundaries fall wherever a code point
/// outside those classes is next to the position). This is exact for a
/// term of letters only (every term the stemmer actually stems) as long as
/// the JDK keeps a run of letters in one word; it may differ from the JDK
/// around other chars (punctuation inside words, ideographs and kana runs).
fn is_final_cased(s: &[u16], index: usize) -> bool {
    // look for a preceding cased letter
    let mut i = index;
    while !is_word_boundary(s, i) {
        let (ch, n) = code_point_before(s, i);
        if is_cased(ch) {
            // check that there is no cased letter after the index
            let mut i = index + code_point_at(s, index).1;
            while i < s.len() && !is_word_boundary(s, i) {
                let (ch, n) = code_point_at(s, i);
                if is_cased(ch) {
                    return false;
                }
                i += n;
            }
            return true;
        }
        i -= n;
    }
    false
}

/// See is_final_cased: a boundary unless both neighbours are word code points.
fn is_word_boundary(s: &[u16], i: usize) -> bool {
    if i == 0 || i >= s.len() {
        return true;
    }
    let is_word = |cp: u32| {
        // Character.getType: letters 1-5, marks 6-8, DECIMAL_DIGIT_NUMBER 9
        (1..=9).contains(&java_general_category(cp))
    };
    !(is_word(code_point_before(s, i).0) && is_word(code_point_at(s, i).0))
}

/// The JDK's isCased: an upper, lower or title case letter, or one of the
/// Other_Lowercase / Other_Uppercase ranges it lists.
fn is_cased(cp: u32) -> bool {
    matches!(java_general_category(cp), 1..=3)
        || matches!(cp,
            0x02B0..=0x02B8 | 0x02C0..=0x02C1 | 0x02E0..=0x02E4 | 0x0345 | 0x037A
            | 0x1D2C..=0x1D61 | 0x2160..=0x217F | 0x24B6..=0x24E9)
}

/// suffix(value, suffix): false for a null value
fn suffix(value: Option<&[u16]>, suffix: &str) -> bool {
    value.is_some_and(|v| ends_with(v, suffix))
}

fn ends_with(v: &[u16], suffix: &str) -> bool {
    super::util::ends_with(v, v.len(), suffix)
}

/// removeSuffix (in place): the suffix cut if the value ends with it
fn remove_suffix(value: &mut Vec<u16>, to_remove: &str) {
    if ends_with(value, to_remove) {
        value.truncate(value.len() - to_remove.len());
    }
}

/// replaceSuffix (in place): the suffix replaced if the value ends with it
fn replace_suffix(value: &mut Vec<u16>, to_replace: &str, change_to: &str) {
    if !to_replace.is_empty() && ends_with(value, to_replace) {
        value.truncate(value.len() - to_replace.len());
        value.extend(change_to.encode_utf16());
    }
}

/// suffixPreceded: the value ends with `preceded` followed by `suffix`
fn suffix_preceded(value: Option<&[u16]>, suffix: &str, preceded: &str) -> bool {
    match value {
        Some(v) if ends_with(v, suffix) => ends_with(&v[..v.len() - suffix.len()], preceded),
        _ => false,
    }
}

/// createCT: the changed term, with one leading and one trailing
/// punctuation char cut
fn create_ct(term: &[u16]) -> Vec<u16> {
    let mut ct = change_term(term);
    if ct.len() < 2 {
        return ct;
    }
    // " ' - , ; . ? !
    if matches!(ct[0], 0x22 | 0x27 | 0x2D | 0x2C | 0x3B | 0x2E | 0x3F | 0x21) {
        ct.remove(0);
    }
    if ct.len() < 2 {
        return ct;
    }
    if matches!(ct[ct.len() - 1], 0x2D | 0x2C | 0x3B | 0x2E | 0x3F | 0x21 | 0x27 | 0x22) {
        ct.pop();
    }
    ct
}

#[derive(Clone, Copy)]
enum Region {
    R1,
    R2,
    Rv,
}

#[derive(Clone, Copy)]
enum Step1 {
    Remove,
    Replace(&'static str),
    /// "logias": the Java computes the replacement ("log") and drops it, so the term
    /// stays as is, yet the step counts as having altered it
    ReplaceDropped,
    /// "iras"/"ira": also requires an `e' before the suffix
    ReplaceAfterE(&'static str),
}

/// step1's checks in order: the minimum term length guarding the group,
/// the suffix, the region that must also end with it, the action.
const STEP1: &[(usize, &str, Region, Step1)] = {
    use Region::*;
    use Step1::*;
    &[
        (0, "uciones", R2, Replace("u")),
        (6, "imentos", R2, Remove),
        (6, "amentos", R2, Remove),
        (6, "adores", R2, Remove),
        (6, "adoras", R2, Remove),
        (6, "logias", R2, ReplaceDropped),
        (6, "encias", R2, Replace("ente")),
        (6, "amente", R1, Remove),
        (6, "idades", R2, Remove),
        (5, "acoes", R2, Remove),
        (5, "imento", R2, Remove),
        (5, "amento", R2, Remove),
        (5, "adora", R2, Remove),
        (5, "ismos", R2, Remove),
        (5, "istas", R2, Remove),
        (5, "logia", R2, Replace("log")),
        (5, "ucion", R2, Replace("u")),
        (5, "encia", R2, Replace("ente")),
        (5, "mente", R2, Remove),
        (5, "idade", R2, Remove),
        (4, "acao", R2, Remove),
        (4, "ezas", R2, Remove),
        (4, "icos", R2, Remove),
        (4, "icas", R2, Remove),
        (4, "ismo", R2, Remove),
        (4, "avel", R2, Remove),
        (4, "ivel", R2, Remove),
        (4, "ista", R2, Remove),
        (4, "osos", R2, Remove),
        (4, "osas", R2, Remove),
        (4, "ador", R2, Remove),
        (4, "ivas", R2, Remove),
        (4, "ivos", R2, Remove),
        (4, "iras", Rv, ReplaceAfterE("ir")),
        (3, "eza", R2, Remove),
        (3, "ico", R2, Remove),
        (3, "ica", R2, Remove),
        (3, "oso", R2, Remove),
        (3, "osa", R2, Remove),
        (3, "iva", R2, Remove),
        (3, "ivo", R2, Remove),
        (3, "ira", Rv, ReplaceAfterE("ir")),
    ]
};

/// step1: standard suffix removal; false if no ending was removed
fn step1(ct: &mut Vec<u16>, regions: &Regions) -> bool {
    for &(min_len, suf, region, action) in STEP1 {
        if ct.len() < min_len || !ends_with(ct, suf) {
            continue;
        }
        let r = match region {
            Region::R1 => regions.r1,
            Region::R2 => regions.r2,
            Region::Rv => regions.rv,
        };
        if !suffix(r, suf) {
            continue;
        }
        match action {
            Step1::Remove => remove_suffix(ct, suf),
            Step1::Replace(to) => replace_suffix(ct, suf, to),
            Step1::ReplaceDropped => {}
            Step1::ReplaceAfterE(to) => {
                if !suffix_preceded(Some(ct), suf, "e") {
                    continue;
                }
                replace_suffix(ct, suf, to);
            }
        }
        return true;
    }
    false
}

/// step2's checks in order: the minimum RV length guarding the group, the
/// suffix RV must end with, the suffix then cut from the term ("ira" cuts
/// "ava": a no-op on a term ending in "ira", which still counts as altered).
/// Repeated entries ("areis", "iras", "iu") are the Java's.
const STEP2: &[(usize, &str, &str)] = &[
    (7, "issemos", "issemos"),
    (7, "essemos", "essemos"),
    (7, "assemos", "assemos"),
    (7, "ariamos", "ariamos"),
    (7, "eriamos", "eriamos"),
    (7, "iriamos", "iriamos"),
    (6, "iremos", "iremos"),
    (6, "eremos", "eremos"),
    (6, "aremos", "aremos"),
    (6, "avamos", "avamos"),
    (6, "iramos", "iramos"),
    (6, "eramos", "eramos"),
    (6, "aramos", "aramos"),
    (6, "asseis", "asseis"),
    (6, "esseis", "esseis"),
    (6, "isseis", "isseis"),
    (6, "arieis", "arieis"),
    (6, "erieis", "erieis"),
    (6, "irieis", "irieis"),
    (5, "irmos", "irmos"),
    (5, "iamos", "iamos"),
    (5, "armos", "armos"),
    (5, "ermos", "ermos"),
    (5, "areis", "areis"),
    (5, "ereis", "ereis"),
    (5, "ireis", "ireis"),
    (5, "asses", "asses"),
    (5, "esses", "esses"),
    (5, "isses", "isses"),
    (5, "astes", "astes"),
    (5, "assem", "assem"),
    (5, "essem", "essem"),
    (5, "issem", "issem"),
    (5, "ardes", "ardes"),
    (5, "erdes", "erdes"),
    (5, "irdes", "irdes"),
    (5, "ariam", "ariam"),
    (5, "eriam", "eriam"),
    (5, "iriam", "iriam"),
    (5, "arias", "arias"),
    (5, "erias", "erias"),
    (5, "irias", "irias"),
    (5, "estes", "estes"),
    (5, "istes", "istes"),
    (5, "areis", "areis"),
    (5, "aveis", "aveis"),
    (4, "aria", "aria"),
    (4, "eria", "eria"),
    (4, "iria", "iria"),
    (4, "asse", "asse"),
    (4, "esse", "esse"),
    (4, "isse", "isse"),
    (4, "aste", "aste"),
    (4, "este", "este"),
    (4, "iste", "iste"),
    (4, "arei", "arei"),
    (4, "erei", "erei"),
    (4, "irei", "irei"),
    (4, "aram", "aram"),
    (4, "eram", "eram"),
    (4, "iram", "iram"),
    (4, "avam", "avam"),
    (4, "arem", "arem"),
    (4, "erem", "erem"),
    (4, "irem", "irem"),
    (4, "ando", "ando"),
    (4, "endo", "endo"),
    (4, "indo", "indo"),
    (4, "arao", "arao"),
    (4, "erao", "erao"),
    (4, "irao", "irao"),
    (4, "adas", "adas"),
    (4, "idas", "idas"),
    (4, "aras", "aras"),
    (4, "eras", "eras"),
    (4, "iras", "iras"),
    (4, "avas", "avas"),
    (4, "ares", "ares"),
    (4, "eres", "eres"),
    (4, "ires", "ires"),
    (4, "ados", "ados"),
    (4, "idos", "idos"),
    (4, "amos", "amos"),
    (4, "emos", "emos"),
    (4, "imos", "imos"),
    (4, "iras", "iras"),
    (4, "ieis", "ieis"),
    (3, "ada", "ada"),
    (3, "ida", "ida"),
    (3, "ara", "ara"),
    (3, "era", "era"),
    (3, "ira", "ava"),
    (3, "iam", "iam"),
    (3, "ado", "ado"),
    (3, "ido", "ido"),
    (3, "ias", "ias"),
    (3, "ais", "ais"),
    (3, "eis", "eis"),
    (3, "ira", "ira"),
    (3, "ear", "ear"),
    (2, "ia", "ia"),
    (2, "ei", "ei"),
    (2, "am", "am"),
    (2, "em", "em"),
    (2, "ar", "ar"),
    (2, "er", "er"),
    (2, "ir", "ir"),
    (2, "as", "as"),
    (2, "es", "es"),
    (2, "is", "is"),
    (2, "eu", "eu"),
    (2, "iu", "iu"),
    (2, "iu", "iu"),
    (2, "ou", "ou"),
];

/// step2: verb suffixes in RV; false if no ending was removed
fn step2(ct: &mut Vec<u16>, rv: Option<&[u16]>) -> bool {
    let Some(rv) = rv else {
        return false;
    };
    for &(min_len, suf, cut) in STEP2 {
        if rv.len() >= min_len && ends_with(rv, suf) {
            remove_suffix(ct, cut);
            return true;
        }
    }
    false
}

/// step3: delete a final `i' if RV ends with "ci"
fn step3(ct: &mut Vec<u16>, rv: Option<&[u16]>) {
    if suffix(rv, "i") && suffix_preceded(rv, "i", "c") {
        remove_suffix(ct, "i");
    }
}

/// step4: residual suffix (os a i o) in RV
fn step4(ct: &mut Vec<u16>, rv: Option<&[u16]>) {
    for suf in ["os", "a", "i", "o"] {
        if suffix(rv, suf) {
            remove_suffix(ct, suf);
            return;
        }
    }
}

/// step5: a final `e' in RV is deleted, and a `u' of "gue" or an `i' of
/// "cie" before it
fn step5(ct: &mut Vec<u16>, rv: Option<&[u16]>) {
    if suffix(rv, "e") {
        if suffix_preceded(rv, "e", "gu") {
            remove_suffix(ct, "e");
            remove_suffix(ct, "u");
            return;
        }
        if suffix_preceded(rv, "e", "ci") {
            remove_suffix(ct, "e");
            remove_suffix(ct, "i");
            return;
        }
        remove_suffix(ct, "e");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// BrazilianAnalyzer on one word: LowerCaseFilter (Character.toLowerCase
    /// per code point), then the stem filter (no test word is a stop word).
    fn check(input: &str, expected: &str) {
        let lower: String = input.chars().map(java_to_lower).collect();
        let mut t = units(&lower);
        stem_filter(&mut t, false);
        assert_eq!(String::from_utf16(&t).unwrap(), expected, "{input}");
    }

    /// TestBrazilianAnalyzer.testWithSnowballExamples
    #[test]
    fn snowball_examples() {
        for (input, expected) in [
            ("boa", "boa"),
            ("boainain", "boainain"),
            ("boas", "boas"),
            ("bôas", "boas"),
            ("boassu", "boassu"),
            ("boataria", "boat"),
            ("boate", "boat"),
            ("boates", "boat"),
            ("boatos", "boat"),
            ("bob", "bob"),
            ("boba", "bob"),
            ("bobagem", "bobag"),
            ("bobagens", "bobagens"),
            ("bobalhões", "bobalho"),
            ("bobear", "bob"),
            ("bobeira", "bobeir"),
            ("bobinho", "bobinh"),
            ("bobinhos", "bobinh"),
            ("bobo", "bob"),
            ("bobs", "bobs"),
            ("boca", "boc"),
            ("bocadas", "boc"),
            ("bocadinho", "bocadinh"),
            ("bocado", "boc"),
            ("bocaiúva", "bocaiuv"),
            ("boçal", "bocal"),
            ("bocarra", "bocarr"),
            ("bocas", "boc"),
            ("bode", "bod"),
            ("bodoque", "bodoqu"),
            ("body", "body"),
            ("boeing", "boeing"),
            ("boem", "boem"),
            ("boemia", "boem"),
            ("boêmio", "boemi"),
            ("bogotá", "bogot"),
            ("boi", "boi"),
            ("bóia", "boi"),
            ("boiando", "boi"),
            ("quiabo", "quiab"),
            ("quicaram", "quic"),
            ("quickly", "quickly"),
            ("quieto", "quiet"),
            ("quietos", "quiet"),
            ("quilate", "quilat"),
            ("quilates", "quilat"),
            ("quilinhos", "quilinh"),
            ("quilo", "quil"),
            ("quilombo", "quilomb"),
            ("quilométricas", "quilometr"),
            ("quilométricos", "quilometr"),
            ("quilômetro", "quilometr"),
            ("quilômetros", "quilometr"),
            ("quilos", "quil"),
            ("quimica", "quimic"),
            ("quilos", "quil"),
            ("quimica", "quimic"),
            ("quimicas", "quimic"),
            ("quimico", "quimic"),
            ("quimicos", "quimic"),
            ("quimioterapia", "quimioterap"),
            ("quimioterápicos", "quimioterap"),
            ("quimono", "quimon"),
            ("quincas", "quinc"),
            ("quinhão", "quinha"),
            ("quinhentos", "quinhent"),
            ("quinn", "quinn"),
            ("quino", "quin"),
            ("quinta", "quint"),
            ("quintal", "quintal"),
            ("quintana", "quintan"),
            ("quintanilha", "quintanilh"),
            ("quintão", "quinta"),
            ("quintessência", "quintessente"),
            ("quintino", "quintin"),
            ("quinto", "quint"),
            ("quintos", "quint"),
            ("quintuplicou", "quintuplic"),
            ("quinze", "quinz"),
            ("quinzena", "quinzen"),
            ("quiosque", "quiosqu"),
        ] {
            check(input, expected);
        }
    }

    /// TestBrazilianAnalyzer.testNormalization and testReusableTokenStream
    #[test]
    fn normalization() {
        check("Brasil", "brasil");
        check("Brasília", "brasil");
        check("quimio5terápicos", "quimio5terapicos");
        check("áá", "áá");
        check("ááá", "aaa");
        check("bôas", "boas");
    }

    /// testStemExclusionTable and testWithKeywordAttribute: a keyword is
    /// left as is; testEmptyTerm
    #[test]
    fn keywords_and_empty() {
        let mut t = units("quintessência");
        stem_filter(&mut t, true);
        assert_eq!(t, units("quintessência"));
        let mut t = units("brasília");
        stem_filter(&mut t, true);
        assert_eq!(t, units("brasília"));
        check("Brasilia", "brasil");
        check("", "");
    }

    /// The JDK lower case of pt-BR: U+0130 expands; a final capital sigma
    /// becomes U+03C2; punctuation at both ends is cut.
    #[test]
    fn lower_case_and_trim() {
        assert_eq!(stem(&units("\u{130}stanbul-x")), Some(units("i\u{307}stanbul-x")));
        assert_eq!(stem(&units("\u{39F}\u{394}\u{39F}\u{3A3}")), Some(units("\u{3BF}\u{3B4}\u{3BF}\u{3C2}")));
        assert_eq!(stem(&units("\u{3A3}\u{39F}\u{3A3}")), Some(units("\u{3C3}\u{3BF}\u{3C2}")));
        assert_eq!(stem(&units("\u{3A3}\u{3A3} \u{3A3}")), Some(units("\u{3C3}\u{3C2} \u{3C3}")));
        assert_eq!(stem(&units("\"boas!")), Some(units("boas")));
        assert_eq!(stem(&units("ab")), None);
        assert_eq!(stem(&units(&"b".repeat(30))), None);
        assert_eq!(stem(&units(&"b".repeat(29))), Some(units(&"b".repeat(29))));
    }
}
