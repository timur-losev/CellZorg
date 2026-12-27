// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/id/IndonesianStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// IndonesianStemmer: the algorithm of Tala, "A Study of Stemming Effects on
// Information Retrieval in Bahasa Indonesia". The IndonesianStemFilter
// stems every term that is not a keyword with its `stemDerivational` flag
// (true by default; false stems only particles and possessive pronouns).

use super::util::{delete_n, ends_with, starts_with};

const REMOVED_KE: u32 = 1;
const REMOVED_PENG: u32 = 2;
const REMOVED_DI: u32 = 4;
const REMOVED_MENG: u32 = 8;
const REMOVED_TER: u32 = 16;
const REMOVED_BER: u32 = 32;
const REMOVED_PE: u32 = 64;

/// IndonesianStemmer.stem: the term's stem left in `term`;
/// `stem_derivational` false does only the light inflectional stemming.
pub fn stem(term: &mut Vec<u16>, stem_derivational: bool) {
    // The Java stemmer object keeps these two fields across calls but resets
    // them on each: they are per call here.
    let mut stemmer = Stemmer { num_syllables: 0, flags: 0 };
    let len = term.len();
    let len = stemmer.stem(term, len, stem_derivational);
    term.truncate(len);
}

struct Stemmer {
    num_syllables: i32,
    flags: u32,
}

fn is_vowel(c: u16) -> bool {
    matches!(c, 0x61 | 0x65 | 0x69 | 0x6F | 0x75) // a e i o u
}

impl Stemmer {
    fn stem(&mut self, text: &mut [u16], mut length: usize, stem_derivational: bool) -> usize {
        self.flags = 0;
        self.num_syllables = text[..length].iter().filter(|&&c| is_vowel(c)).count() as i32;

        if self.num_syllables > 2 {
            length = self.remove_particle(text, length);
        }
        if self.num_syllables > 2 {
            length = self.remove_possessive_pronoun(text, length);
        }
        if stem_derivational {
            length = self.stem_derivational(text, length);
        }
        length
    }

    fn stem_derivational(&mut self, text: &mut [u16], mut length: usize) -> usize {
        let mut old_length = length;
        if self.num_syllables > 2 {
            length = self.remove_first_order_prefix(text, length);
        }
        if old_length != length {
            // a rule fired
            old_length = length;
            if self.num_syllables > 2 {
                length = self.remove_suffix(text, length);
            }
            if old_length != length && self.num_syllables > 2 {
                // a rule fired
                length = self.remove_second_order_prefix(text, length);
            }
        } else {
            // none did
            if self.num_syllables > 2 {
                length = self.remove_second_order_prefix(text, length);
            }
            if self.num_syllables > 2 {
                length = self.remove_suffix(text, length);
            }
        }
        length
    }

    fn remove_particle(&mut self, text: &[u16], length: usize) -> usize {
        if ends_with(text, length, "kah") || ends_with(text, length, "lah") || ends_with(text, length, "pun") {
            self.num_syllables -= 1;
            return length - 3;
        }
        length
    }

    fn remove_possessive_pronoun(&mut self, text: &[u16], length: usize) -> usize {
        if ends_with(text, length, "ku") || ends_with(text, length, "mu") {
            self.num_syllables -= 1;
            return length - 2;
        }
        if ends_with(text, length, "nya") {
            self.num_syllables -= 1;
            return length - 3;
        }
        length
    }

    /// One prefix off: `n` units at the start deleted, `flag` set.
    fn remove_prefix(&mut self, text: &mut [u16], length: usize, n: usize, flag: u32) -> usize {
        self.flags |= flag;
        self.num_syllables -= 1;
        delete_n(text, 0, length, n)
    }

    fn remove_first_order_prefix(&mut self, text: &mut [u16], length: usize) -> usize {
        if starts_with(text, length, "meng") {
            return self.remove_prefix(text, length, 4, REMOVED_MENG);
        }
        if starts_with(text, length, "meny") && length > 4 && is_vowel(text[4]) {
            text[3] = u16::from(b's');
            return self.remove_prefix(text, length, 3, REMOVED_MENG);
        }
        if starts_with(text, length, "men") {
            return self.remove_prefix(text, length, 3, REMOVED_MENG);
        }
        if starts_with(text, length, "mem") {
            return self.remove_prefix(text, length, 3, REMOVED_MENG);
        }
        if starts_with(text, length, "me") {
            return self.remove_prefix(text, length, 2, REMOVED_MENG);
        }
        if starts_with(text, length, "peng") {
            return self.remove_prefix(text, length, 4, REMOVED_PENG);
        }
        if starts_with(text, length, "peny") && length > 4 && is_vowel(text[4]) {
            text[3] = u16::from(b's');
            return self.remove_prefix(text, length, 3, REMOVED_PENG);
        }
        if starts_with(text, length, "peny") {
            return self.remove_prefix(text, length, 4, REMOVED_PENG);
        }
        if starts_with(text, length, "pen") && length > 3 && is_vowel(text[3]) {
            text[2] = u16::from(b't');
            return self.remove_prefix(text, length, 2, REMOVED_PENG);
        }
        if starts_with(text, length, "pen") {
            return self.remove_prefix(text, length, 3, REMOVED_PENG);
        }
        if starts_with(text, length, "pem") {
            return self.remove_prefix(text, length, 3, REMOVED_PENG);
        }
        if starts_with(text, length, "di") {
            return self.remove_prefix(text, length, 2, REMOVED_DI);
        }
        if starts_with(text, length, "ter") {
            return self.remove_prefix(text, length, 3, REMOVED_TER);
        }
        if starts_with(text, length, "ke") {
            return self.remove_prefix(text, length, 2, REMOVED_KE);
        }
        length
    }

    fn remove_second_order_prefix(&mut self, text: &mut [u16], length: usize) -> usize {
        if starts_with(text, length, "ber") {
            return self.remove_prefix(text, length, 3, REMOVED_BER);
        }
        if length == 7 && starts_with(text, length, "belajar") {
            return self.remove_prefix(text, length, 3, REMOVED_BER);
        }
        if starts_with(text, length, "be")
            && length > 4
            && !is_vowel(text[2])
            && text[3] == u16::from(b'e')
            && text[4] == u16::from(b'r')
        {
            return self.remove_prefix(text, length, 2, REMOVED_BER);
        }
        // per- and pelajar set no flag
        if starts_with(text, length, "per") {
            return self.remove_prefix(text, length, 3, 0);
        }
        if length == 7 && starts_with(text, length, "pelajar") {
            return self.remove_prefix(text, length, 3, 0);
        }
        if starts_with(text, length, "pe") {
            return self.remove_prefix(text, length, 2, REMOVED_PE);
        }
        length
    }

    fn remove_suffix(&mut self, text: &[u16], length: usize) -> usize {
        let flags = self.flags;
        if ends_with(text, length, "kan") && flags & (REMOVED_KE | REMOVED_PENG | REMOVED_PE) == 0 {
            self.num_syllables -= 1;
            return length - 3;
        }
        if ends_with(text, length, "an") && flags & (REMOVED_DI | REMOVED_MENG | REMOVED_TER) == 0 {
            self.num_syllables -= 1;
            return length - 2;
        }
        if ends_with(text, length, "i")
            && !ends_with(text, length, "si")
            && flags & (REMOVED_BER | REMOVED_KE | REMOVED_PENG) == 0
        {
            self.num_syllables -= 1;
            return length - 1;
        }
        length
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, expected: &str, stem_derivational: bool) {
        let mut term: Vec<u16> = input.encode_utf16().collect();
        stem(&mut term, stem_derivational);
        assert_eq!(String::from_utf16(&term).unwrap(), expected, "stem of {input}");
    }

    /// TestIndonesianStemmer (a keyword tokenizer, no lower-casing: the
    /// stemmer step alone).
    #[test]
    fn lucene_stemmer_tests() {
        let full: &[(&str, &str)] = &[
            // testExamples
            ("bukukah", "buku"),
            ("adalah", "ada"),
            ("bukupun", "buku"),
            ("bukuku", "buku"),
            ("bukumu", "buku"),
            ("bukunya", "buku"),
            ("mengukur", "ukur"),
            ("menyapu", "sapu"),
            ("menduga", "duga"),
            ("menuduh", "uduh"),
            ("membaca", "baca"),
            ("merusak", "rusak"),
            ("pengukur", "ukur"),
            ("penyapu", "sapu"),
            ("penduga", "duga"),
            ("pembaca", "baca"),
            ("diukur", "ukur"),
            ("tersapu", "sapu"),
            ("kekasih", "kasih"),
            ("berlari", "lari"),
            ("belajar", "ajar"),
            ("bekerja", "kerja"),
            ("perjelas", "jelas"),
            ("pelajar", "ajar"),
            ("pekerja", "kerja"),
            ("tarikkan", "tarik"),
            ("ambilkan", "ambil"),
            ("mengambilkan", "ambil"),
            ("makanan", "makan"),
            ("janjian", "janji"),
            ("perjanjian", "janji"),
            ("tandai", "tanda"),
            ("dapati", "dapat"),
            ("mendapati", "dapat"),
            ("pantai", "panta"),
            // testIRExamples
            ("penyalahgunaan", "salahguna"),
            ("menyalahgunakan", "salahguna"),
            ("disalahgunakan", "salahguna"),
            ("pertanggungjawaban", "tanggungjawab"),
            ("mempertanggungjawabkan", "tanggungjawab"),
            ("dipertanggungjawabkan", "tanggungjawab"),
            ("pelaksanaan", "laksana"),
            ("pelaksana", "laksana"),
            ("melaksanakan", "laksana"),
            ("dilaksanakan", "laksana"),
            ("melibatkan", "libat"),
            ("terlibat", "libat"),
            ("penculikan", "culik"),
            ("menculik", "culik"),
            ("diculik", "culik"),
            ("penculik", "culik"),
            ("perubahan", "ubah"),
            ("peledakan", "ledak"),
            ("penanganan", "tangan"),
            ("kepolisian", "polisi"),
            ("kenaikan", "naik"),
            ("bersenjata", "senjata"),
            ("penyelewengan", "seleweng"),
            ("kecelakaan", "celaka"),
            // testShouldntStem
            ("bersenjata", "senjata"),
            ("bukukah", "buku"),
            ("gigi", "gigi"),
            // testEmptyTerm
            ("", ""),
        ];
        for (input, expected) in full {
            check(input, expected, true);
        }
        // testInflectionalOnly
        let inflectional: &[(&str, &str)] =
            &[("bukunya", "buku"), ("bukukah", "buku"), ("bukunyakah", "buku"), ("dibukukannya", "dibukukan")];
        for (input, expected) in inflectional {
            check(input, expected, false);
        }
    }
}
