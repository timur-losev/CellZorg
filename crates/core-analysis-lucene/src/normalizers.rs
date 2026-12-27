// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/
//     ar/{ArabicNormalizer,ArabicNormalizationFilter}.java,
//     fa/{PersianNormalizer,PersianNormalizationFilter}.java,
//     ckb/{SoraniNormalizer,SoraniNormalizationFilter}.java,
//     hi/{HindiNormalizer,HindiNormalizationFilter}.java,
//     bn/{BengaliNormalizer,BengaliNormalizationFilter}.java,
//     in/{IndicNormalizer,IndicNormalizationFilter}.java,
//     sr/SerbianNormalizationFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The orthographic normalizers of Lucene's language packages, each over a
// term's UTF-16 chars as the Java normalize(char[], int) edits its buffer
// (StemmerUtil.delete is a remove from the buffer).

use crate::core::java_general_category;
use crate::standard::Analyzed;

/// Character.FORMAT
const JAVA_FORMAT: u8 = 16;

/// The normalizer of each term; `skip_keywords`: a keyword is left as is
/// (the Hindi and Bengali filters check the KeywordAttribute).
fn normalize_terms(mut input: Analyzed, skip_keywords: bool, normalize: fn(&mut Vec<u16>)) -> Analyzed {
    for t in &mut input.tokens {
        if skip_keywords && t.keyword {
            continue;
        }
        let mut units: Vec<u16> = t.term.encode_utf16().collect();
        normalize(&mut units);
        t.term = String::from_utf16_lossy(&units);
    }
    input
}

const TATWEEL: u16 = 0x0640;
const FATHATAN: u16 = 0x064B;
const DAMMATAN: u16 = 0x064C;
const KASRATAN: u16 = 0x064D;
const FATHA: u16 = 0x064E;
const DAMMA: u16 = 0x064F;
const KASRA: u16 = 0x0650;
const SHADDA: u16 = 0x0651;
const SUKUN: u16 = 0x0652;
const YEH: u16 = 0x064A;
const DOTLESS_YEH: u16 = 0x0649;
const TEH_MARBUTA: u16 = 0x0629;
const HEH: u16 = 0x0647;

/// ArabicNormalizer: alef with hamza or madda to bare alef, dotless yeh to
/// yeh, teh marbuta to heh, tatweel and the harakat removed.
fn arabic(s: &mut Vec<u16>) {
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            0x0622 | 0x0623 | 0x0625 => s[i] = 0x0627,
            DOTLESS_YEH => s[i] = YEH,
            TEH_MARBUTA => s[i] = HEH,
            TATWEEL | KASRATAN | DAMMATAN | FATHATAN | FATHA | DAMMA | KASRA | SHADDA | SUKUN => {
                s.remove(i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

pub fn arabic_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, false, arabic)
}

/// PersianNormalizer: farsi yeh and yeh barree to yeh, keheh to kaf, heh
/// yeh and heh goal to heh, hamza above removed.
fn persian(s: &mut Vec<u16>) {
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            0x06CC | 0x06D2 => s[i] = YEH,
            0x06A9 => s[i] = 0x0643,
            0x06C0 | 0x06C1 => s[i] = HEH,
            0x0654 => {
                s.remove(i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

pub fn persian_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, false, persian)
}

/// SoraniNormalizer.
fn sorani(s: &mut Vec<u16>) {
    const FARSI_YEH: u16 = 0x06CC;
    const KAF: u16 = 0x0643;
    const KEHEH: u16 = 0x06A9;
    const AE: u16 = 0x06D5;
    const ZWNJ: u16 = 0x200C;
    const HEH_DOACHASHMEE: u16 = 0x06BE;
    const REH: u16 = 0x0631;
    const RREH: u16 = 0x0695;
    const RREH_ABOVE: u16 = 0x0692;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            YEH | DOTLESS_YEH => s[i] = FARSI_YEH,
            KAF => s[i] = KEHEH,
            ZWNJ => {
                if i > 0 && s[i - 1] == HEH {
                    s[i - 1] = AE;
                }
                s.remove(i);
                continue;
            }
            HEH => {
                if i == s.len() - 1 {
                    s[i] = AE;
                }
            }
            TEH_MARBUTA => s[i] = AE,
            HEH_DOACHASHMEE => s[i] = HEH,
            REH => {
                if i == 0 {
                    s[i] = RREH;
                }
            }
            RREH_ABOVE => s[i] = RREH,
            TATWEEL | KASRATAN | DAMMATAN | FATHATAN | FATHA | DAMMA | KASRA | SHADDA | SUKUN => {
                s.remove(i);
                continue;
            }
            c => {
                // Character.getType(char): a lone surrogate is SURROGATE
                if java_general_category(u32::from(c)) == JAVA_FORMAT && !(0xD800..0xE000).contains(&c) {
                    s.remove(i);
                    continue;
                }
            }
        }
        i += 1;
    }
}

pub fn sorani_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, false, sorani)
}

/// HindiNormalizer.
fn hindi(s: &mut Vec<u16>) {
    let mut i = 0;
    while i < s.len() {
        let replacement = match s[i] {
            0x0928 => {
                if i + 1 < s.len() && s[i + 1] == 0x094D {
                    s[i] = 0x0902;
                    s.remove(i + 1);
                }
                None
            }
            0x0901 => Some(0x0902),
            // nukta, ZWJ, ZWNJ and virama are removed
            0x093C | 0x200D | 0x200C | 0x094D => {
                s.remove(i);
                continue;
            }
            0x0929 => Some(0x0928),
            0x0931 => Some(0x0930),
            0x0934 => Some(0x0933),
            0x0958 => Some(0x0915),
            0x0959 => Some(0x0916),
            0x095A => Some(0x0917),
            0x095B => Some(0x091C),
            0x095C => Some(0x0921),
            0x095D => Some(0x0922),
            0x095E => Some(0x092B),
            0x095F => Some(0x092F),
            0x0945 | 0x0946 => Some(0x0947),
            0x0949 | 0x094A => Some(0x094B),
            0x090D | 0x090E => Some(0x090F),
            0x0911 | 0x0912 => Some(0x0913),
            0x0972 => Some(0x0905),
            0x0906 => Some(0x0905),
            0x0908 => Some(0x0907),
            0x090A => Some(0x0909),
            0x0960 => Some(0x090B),
            0x0961 => Some(0x090C),
            0x0910 => Some(0x090F),
            0x0914 => Some(0x0913),
            0x0940 => Some(0x093F),
            0x0942 => Some(0x0941),
            0x0944 => Some(0x0943),
            0x0963 => Some(0x0962),
            0x0948 => Some(0x0947),
            0x094C => Some(0x094B),
            _ => None,
        };
        if let Some(r) = replacement {
            s[i] = r;
        }
        i += 1;
    }
}

pub fn hindi_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, true, hindi)
}

/// BengaliNormalizer.
fn bengali(s: &mut Vec<u16>) {
    let mut i: isize = 0;
    while (i as usize) < s.len() {
        let u = i as usize;
        match s[u] {
            0x0981 => {
                s.remove(u);
                i -= 1;
            }
            0x09C0 => s[u] = 0x09BF,
            0x09C2 => s[u] = 0x09C1,
            0x0995 => {
                if u + 2 < s.len() && s[u + 1] == 0x09CD && s[u + 2] == 0x09BF {
                    if u == 0 {
                        s[u] = 0x0996;
                        s.remove(u + 2);
                        s.remove(u + 1);
                    } else {
                        s[u + 1] = 0x0996;
                        s.remove(u + 2);
                    }
                }
            }
            0x0999 => s[u] = 0x0982,
            0x09AF => {
                if i - 2 == 0 && s[u - 1] == 0x09CD {
                    s[u - 1] = 0x09C7;
                    if u + 1 < s.len() && s[u + 1] == 0x09BE {
                        s.remove(u + 1);
                    }
                    s.remove(u);
                    i -= 1;
                } else if i >= 1 && s[u - 1] == 0x09CD {
                    s.remove(u);
                    s.remove(u - 1);
                    i -= 2;
                }
            }
            0x09AC => {
                if !(i >= 1 && s[u - 1] != 0x09CD || i == 0) {
                    if i - 2 == 0 {
                        s.remove(u);
                        s.remove(u - 1);
                        i -= 2;
                    } else if i - 5 >= 0 && s[u - 3] == 0x09CD {
                        s.remove(u);
                        s.remove(u - 1);
                        i -= 2;
                    } else if i - 2 >= 0 {
                        s[u - 1] = s[u - 2];
                        s.remove(u);
                        i -= 1;
                    }
                }
            }
            0x0983 => {
                if u == s.len() - 1 {
                    if s.len() <= 3 {
                        s[u] = 0x09B9;
                    } else {
                        s.remove(u);
                    }
                } else {
                    s[u] = s[u + 1];
                }
            }
            0x09B6 | 0x09B7 => s[u] = 0x09B8,
            0x09A3 => s[u] = 0x09A8,
            0x09DC | 0x09DD => s[u] = 0x09B0,
            0x09CE => s[u] = 0x09A4,
            _ => {}
        }
        i += 1;
        if i < 0 {
            // i went below the start: the loop's i++ brings it back
            i = 0;
        }
    }
}

pub fn bengali_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, true, bengali)
}

/// IndicNormalizer's scripts: (flag, base); each is the Unicode block of
/// 128 code points from its base, in the order Devanagari, Bengali,
/// Gurmukhi, Gujarati, Oriya, Tamil, Telugu, Kannada, Malayalam.
const DEVANAGARI: u32 = 1;
const BENGALI: u32 = 2;
const GURMUKHI: u32 = 4;
const GUJARATI: u32 = 8;
const ORIYA: u32 = 16;
const TAMIL: u32 = 32;
const TELUGU: u32 = 64;
const KANNADA: u32 = 128;
const MALAYALAM: u32 = 256;

/// The script (flag, base) of a char's Unicode block, if it is one of the
/// nine (Character.UnicodeBlock.of: the blocks 0x0900-0x0D7F).
fn indic_script(c: u16) -> Option<(u32, u16)> {
    if !(0x0900..0x0D80).contains(&c) {
        return None;
    }
    let index = (c - 0x0900) / 0x80;
    Some((1 << index, 0x0900 + index * 0x80))
}

/// IndicNormalizer.decompositions: the first char, the second, the third
/// (-1: none; 0xFF: a zero width joiner), the composed char (all as offsets
/// from the script's base), and the scripts it applies to.
const DECOMPOSITIONS: &[(i32, i32, i32, i32, u32)] = &[
    (0x05, 0x3E, 0x45, 0x11, DEVANAGARI | GUJARATI),
    (0x05, 0x3E, 0x46, 0x12, DEVANAGARI),
    (0x05, 0x3E, 0x47, 0x13, DEVANAGARI | GUJARATI),
    (0x05, 0x3E, 0x48, 0x14, DEVANAGARI | GUJARATI),
    (0x05, 0x3E, -1, 0x06, DEVANAGARI | BENGALI | GURMUKHI | GUJARATI | ORIYA),
    (0x05, 0x45, -1, 0x72, DEVANAGARI),
    (0x05, 0x45, -1, 0x0D, GUJARATI),
    (0x05, 0x46, -1, 0x04, DEVANAGARI),
    (0x05, 0x47, -1, 0x0F, GUJARATI),
    (0x05, 0x48, -1, 0x10, GURMUKHI | GUJARATI),
    (0x05, 0x49, -1, 0x11, DEVANAGARI | GUJARATI),
    (0x05, 0x4A, -1, 0x12, DEVANAGARI),
    (0x05, 0x4B, -1, 0x13, DEVANAGARI | GUJARATI),
    (0x05, 0x4C, -1, 0x14, DEVANAGARI | GURMUKHI | GUJARATI),
    (0x06, 0x45, -1, 0x11, DEVANAGARI | GUJARATI),
    (0x06, 0x46, -1, 0x12, DEVANAGARI),
    (0x06, 0x47, -1, 0x13, DEVANAGARI | GUJARATI),
    (0x06, 0x48, -1, 0x14, DEVANAGARI | GUJARATI),
    (0x07, 0x57, -1, 0x08, MALAYALAM),
    (0x09, 0x41, -1, 0x0A, DEVANAGARI),
    (0x09, 0x57, -1, 0x0A, TAMIL | MALAYALAM),
    (0x0E, 0x46, -1, 0x10, MALAYALAM),
    (0x0F, 0x45, -1, 0x0D, DEVANAGARI),
    (0x0F, 0x46, -1, 0x0E, DEVANAGARI),
    (0x0F, 0x47, -1, 0x10, DEVANAGARI),
    (0x0F, 0x57, -1, 0x10, ORIYA),
    (0x12, 0x3E, -1, 0x13, MALAYALAM),
    (0x12, 0x4C, -1, 0x14, TELUGU | KANNADA),
    (0x12, 0x55, -1, 0x13, TELUGU),
    (0x12, 0x57, -1, 0x14, TAMIL | MALAYALAM),
    (0x13, 0x57, -1, 0x14, ORIYA),
    (0x15, 0x3C, -1, 0x58, DEVANAGARI),
    (0x16, 0x3C, -1, 0x59, DEVANAGARI | GURMUKHI),
    (0x17, 0x3C, -1, 0x5A, DEVANAGARI | GURMUKHI),
    (0x1C, 0x3C, -1, 0x5B, DEVANAGARI | GURMUKHI),
    (0x21, 0x3C, -1, 0x5C, DEVANAGARI | BENGALI | ORIYA),
    (0x22, 0x3C, -1, 0x5D, DEVANAGARI | BENGALI | ORIYA),
    (0x23, 0x4D, 0xFF, 0x7A, MALAYALAM),
    (0x24, 0x4D, 0xFF, 0x4E, BENGALI),
    (0x28, 0x3C, -1, 0x29, DEVANAGARI),
    (0x28, 0x4D, 0xFF, 0x7B, MALAYALAM),
    (0x2B, 0x3C, -1, 0x5E, DEVANAGARI | GURMUKHI),
    (0x2F, 0x3C, -1, 0x5F, DEVANAGARI | BENGALI),
    (0x2C, 0x41, 0x41, 0x0B, TELUGU),
    (0x30, 0x3C, -1, 0x31, DEVANAGARI),
    (0x30, 0x4D, 0xFF, 0x7C, MALAYALAM),
    (0x32, 0x4D, 0xFF, 0x7D, MALAYALAM),
    (0x33, 0x3C, -1, 0x34, DEVANAGARI),
    (0x33, 0x4D, 0xFF, 0x7E, MALAYALAM),
    (0x35, 0x41, -1, 0x2E, TELUGU),
    (0x3E, 0x45, -1, 0x49, DEVANAGARI | GUJARATI),
    (0x3E, 0x46, -1, 0x4A, DEVANAGARI),
    (0x3E, 0x47, -1, 0x4B, DEVANAGARI | GUJARATI),
    (0x3E, 0x48, -1, 0x4C, DEVANAGARI | GUJARATI),
    (0x3F, 0x55, -1, 0x40, KANNADA),
    (0x41, 0x41, -1, 0x42, GURMUKHI),
    (0x46, 0x3E, -1, 0x4A, TAMIL | MALAYALAM),
    (0x46, 0x42, 0x55, 0x4B, KANNADA),
    (0x46, 0x42, -1, 0x4A, KANNADA),
    (0x46, 0x46, -1, 0x48, MALAYALAM),
    (0x46, 0x55, -1, 0x47, TELUGU | KANNADA),
    (0x46, 0x56, -1, 0x48, TELUGU | KANNADA),
    (0x46, 0x57, -1, 0x4C, TAMIL | MALAYALAM),
    (0x47, 0x3E, -1, 0x4B, BENGALI | ORIYA | TAMIL | MALAYALAM),
    (0x47, 0x57, -1, 0x4C, BENGALI | ORIYA),
    (0x4A, 0x55, -1, 0x4B, KANNADA),
    (0x72, 0x3F, -1, 0x07, GURMUKHI),
    (0x72, 0x40, -1, 0x08, GURMUKHI),
    (0x72, 0x47, -1, 0x0F, GURMUKHI),
    (0x73, 0x41, -1, 0x09, GURMUKHI),
    (0x73, 0x42, -1, 0x0A, GURMUKHI),
    (0x73, 0x4B, -1, 0x13, GURMUKHI),
];

/// IndicNormalizer: a decomposed sequence of a script composed into its
/// single char.
fn indic(text: &mut Vec<u16>) {
    let mut i = 0;
    while i < text.len() {
        if let Some((flag, base)) = indic_script(text[i]) {
            let ch = i32::from(text[i] - base);
            // the script's decompMask: a decomposition of the script starts
            // with this char
            if DECOMPOSITIONS.iter().any(|d| d.0 == ch && d.4 & flag != 0) {
                compose(ch, flag, base, text, i);
            }
        }
        i += 1;
    }
}

fn compose(ch0: i32, flag: u32, base: u16, text: &mut Vec<u16>, pos: usize) {
    // at least 2 chars, of the same writing system
    if pos + 1 >= text.len() {
        return;
    }
    let ch1 = i32::from(text[pos + 1]) - i32::from(base);
    if indic_script(text[pos + 1]).map(|s| s.0) != Some(flag) {
        return;
    }
    let mut ch2 = -1;
    if pos + 2 < text.len() {
        ch2 = i32::from(text[pos + 2]) - i32::from(base);
        if text[pos + 2] == 0x200D {
            ch2 = 0xFF;
        } else if indic_script(text[pos + 2]).map(|s| s.0) != Some(flag) {
            // still allow a 2-char match
            ch2 = -1;
        }
    }
    for d in DECOMPOSITIONS {
        if d.0 == ch0 && d.4 & flag != 0 && d.1 == ch1 && (d.2 < 0 || d.2 == ch2) {
            text[pos] = base + d.3 as u16;
            text.remove(pos + 1);
            if d.2 >= 0 {
                text.remove(pos + 1);
            }
            return;
        }
    }
}

pub fn indic_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, false, indic)
}

/// SerbianNormalizationFilter: Cyrillic and Latin letters to the ASCII
/// Latin letters of their sound, ignoring diacritics.
fn serbian(b: &mut Vec<u16>) {
    let mut i = 0;
    while i < b.len() {
        let c = char::from_u32(u32::from(b[i])).unwrap_or('\u{FFFD}');
        let two = |first: u8, second: u8| Some([first, second]);
        let (one, pair): (Option<u8>, Option<[u8; 2]>) = match c {
            'а' => (Some(b'a'), None),
            'б' => (Some(b'b'), None),
            'в' => (Some(b'v'), None),
            'г' => (Some(b'g'), None),
            'д' => (Some(b'd'), None),
            'ђ' | 'đ' => (None, two(b'd', b'j')),
            'е' => (Some(b'e'), None),
            'ж' | 'з' | 'ž' => (Some(b'z'), None),
            'и' => (Some(b'i'), None),
            'ј' => (Some(b'j'), None),
            'к' => (Some(b'k'), None),
            'л' => (Some(b'l'), None),
            'љ' => (None, two(b'l', b'j')),
            'м' => (Some(b'm'), None),
            'н' => (Some(b'n'), None),
            'њ' => (None, two(b'n', b'j')),
            'о' => (Some(b'o'), None),
            'п' => (Some(b'p'), None),
            'р' => (Some(b'r'), None),
            'с' => (Some(b's'), None),
            'т' => (Some(b't'), None),
            'ћ' | 'ц' | 'ч' | 'č' | 'ć' => (Some(b'c'), None),
            'у' => (Some(b'u'), None),
            'ф' => (Some(b'f'), None),
            'х' => (Some(b'h'), None),
            'џ' => (None, two(b'd', b'z')),
            'ш' | 'š' => (Some(b's'), None),
            _ => (None, None),
        };
        if let Some(o) = one {
            b[i] = u16::from(o);
        } else if let Some([first, second]) = pair {
            b[i] = u16::from(first);
            i += 1;
            b.insert(i, u16::from(second));
        }
        i += 1;
    }
}

pub fn serbian_normalization(input: Analyzed) -> Analyzed {
    normalize_terms(input, false, serbian)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&mut Vec<u16>), s: &str) -> String {
        let mut u: Vec<u16> = s.encode_utf16().collect();
        f(&mut u);
        String::from_utf16(&u).unwrap()
    }

    #[test]
    fn normalizers() {
        assert_eq!(run(arabic, "\u{0622}\u{0640}\u{064E}\u{0649}\u{0629}"), "\u{0627}\u{064A}\u{0647}");
        assert_eq!(run(persian, "\u{06CC}\u{06A9}\u{06C0}\u{0654}"), "\u{064A}\u{0643}\u{0647}");
        assert_eq!(run(sorani, "\u{0631}\u{0647}\u{200C}\u{064A}\u{0647}\u{200E}"), "\u{0695}\u{06D5}\u{06CC}\u{0647}");
        assert_eq!(run(hindi, "\u{0928}\u{094D}\u{0915}\u{093C}\u{0906}"), "\u{0902}\u{0915}\u{0905}");
        assert_eq!(run(indic, "\u{0905}\u{093E}x\u{0A05}\u{0A3E}"), "\u{0906}x\u{0A06}");
        assert_eq!(run(indic, "\u{0D23}\u{0D4D}\u{200D}"), "\u{0D7A}");
        assert_eq!(run(serbian, "ђак љубав Љ џеп"), "djak ljubav Љ dzep");
        assert_eq!(run(bengali, "\u{09B6}\u{0981}\u{09A3}"), "\u{09B8}\u{09A8}");
        assert_eq!(run(bengali, "\u{09AC}\u{09CD}\u{09AF}"), "\u{09AC}\u{09C7}");
    }
}
