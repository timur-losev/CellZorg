// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/en/{KStemmer,KStemFilter}.java
// Origin license: BSD (KStem, Center for Intelligent Information Retrieval, UMass Amherst) and
//   Apache-2.0 (notices preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// KStem (Krovetz): a dictionary-driven English stemmer. The dictionary's
// words are generated into kstem_data.rs by tools/gen_kstem_data.py.
//
// JVM artifacts replaced: the CharArrayMap becomes a HashMap over the
// words' bytes (every key and every word the stemmer rewrites is ASCII
// a-z); the OpenStringBuilder the Java reuses across terms becomes a
// per-call byte buffer with its own length, still allowing reads of the
// chars just past the length, as the Java does when it restores a char it
// has just cut (the routines never read a position this call has not
// written, so the Java's stale chars of earlier terms never show).

#[path = "kstem_data.rs"]
mod kstem_data;

use std::collections::HashMap;
use std::sync::OnceLock;

/// KStemmer.MaxWordLen
const MAX_WORD_LEN: isize = 50;

/// KStemmer.DictEntry
struct DictEntry {
    exception: bool,
    root: Option<&'static str>,
}

type Dict = HashMap<&'static [u8], DictEntry>;

/// KStemmer.initializeDictHash: the tables in the Java's order; a key twice
/// is an error there (a RuntimeException), so it is one here.
fn dict() -> &'static Dict {
    static DICT: OnceLock<Dict> = OnceLock::new();
    DICT.get_or_init(|| {
        use kstem_data::*;
        let mut d = Dict::with_capacity(28_000);
        let mut put = |word: &'static str, entry: DictEntry| {
            assert!(d.insert(word.as_bytes(), entry).is_none(), "Entry [{word}] already in dictionary");
        };
        for &w in EXCEPTION_WORDS {
            put(w, DictEntry { exception: true, root: Some(w) });
        }
        for &(w, root) in DIRECT_CONFLATIONS.iter().chain(COUNTRY_NATIONALITY) {
            put(w, DictEntry { exception: false, root: Some(root) });
        }
        for &w in HEAD_WORDS.iter().chain(SUPPLEMENT_DICT).chain(PROPER_NOUNS) {
            put(w, DictEntry { exception: false, root: None });
        }
        d
    })
}

/// KStemmer.stem(char[], int) and the result it leaves: the stem of a term
/// when KStemFilter would replace the term with it (Some may equal the
/// term), None when the stemmer declines (too short or long, a non a-z char,
/// a dictionary word without a root). Terms must already be lowercase.
pub fn stem(term: &[u16]) -> Option<Vec<u16>> {
    let len = term.len();
    let k = len as isize - 1;
    if k <= 1 || k >= MAX_WORD_LEN - 1 {
        return None; // don't stem
    }
    let d = dict();
    // first check the stemmer dictionaries (every key is ASCII)
    if term.iter().all(|&c| c < 0x80) {
        let bytes: Vec<u8> = term.iter().map(|&c| c as u8).collect();
        if let Some(e) = d.get(&bytes[..]) {
            return e.root.map(|r| r.encode_utf16().collect());
        }
    }
    let mut word = Vec::with_capacity(len + 10);
    for &c in term {
        if !(u16::from(b'a')..=u16::from(b'z')).contains(&c) {
            return None; // don't stem
        }
        word.push(c as u8);
    }
    // room so that an expansion is never needed, as the Java reserves
    word.resize(len + 10, 0);
    let mut s = KStemmer { dict: d, word, len, j: 0, k, matched_entry: None };
    s.run();
    let out: &[u8] = match s.matched_entry.and_then(|e| e.root) {
        Some(root) => root.as_bytes(),
        None => &s.word[..s.len],
    };
    Some(out.iter().map(|&b| u16::from(b)).collect())
}

/// KStemFilter's per-token step: a term not marked a keyword becomes its
/// KStem stem.
pub fn stem_filter(term: &mut Vec<u16>, keyword: bool) {
    if !keyword {
        if let Some(stemmed) = stem(term) {
            *term = stemmed;
        }
    }
}

struct KStemmer {
    dict: &'static Dict,
    /// the OpenStringBuilder's buffer; `len` its length
    word: Vec<u8>,
    len: usize,
    /// index of the final letter in the stem (within word)
    j: isize,
    /// index of the final letter in word
    k: isize,
    matched_entry: Option<&'static DictEntry>,
}

impl KStemmer {
    /// The steps of KStemmer.stem: each stops the chain once a lookup has
    /// matched.
    fn run(&mut self) {
        'steps: {
            self.plural();
            if self.matched() {
                break 'steps;
            }
            self.past_tense();
            if self.matched() {
                break 'steps;
            }
            self.aspect();
            if self.matched() {
                break 'steps;
            }
            self.ity_endings();
            if self.matched() {
                break 'steps;
            }
            self.ness_endings();
            if self.matched() {
                break 'steps;
            }
            self.ion_endings();
            if self.matched() {
                break 'steps;
            }
            self.er_and_or_endings();
            if self.matched() {
                break 'steps;
            }
            self.ly_endings();
            if self.matched() {
                break 'steps;
            }
            self.al_endings();
            if self.matched() {
                break 'steps;
            }
            // looked up for its side effect: a non-exception entry becomes the match
            self.word_in_dict();
            self.ive_endings();
            if self.matched() {
                break 'steps;
            }
            self.ize_endings();
            if self.matched() {
                break 'steps;
            }
            self.ment_endings();
            if self.matched() {
                break 'steps;
            }
            self.ble_endings();
            if self.matched() {
                break 'steps;
            }
            self.ism_endings();
            if self.matched() {
                break 'steps;
            }
            self.ic_endings();
            if self.matched() {
                break 'steps;
            }
            self.ncy_endings();
            if self.matched() {
                break 'steps;
            }
            self.nce_endings();
        }
    }

    // OpenStringBuilder

    fn char_at(&self, i: isize) -> u8 {
        self.word[i as usize]
    }

    fn set_char_at(&mut self, i: isize, c: u8) {
        self.word[i as usize] = c;
    }

    fn set_length(&mut self, len: isize) {
        self.len = len as usize;
    }

    fn unsafe_write(&mut self, c: u8) {
        self.word[self.len] = c;
        self.len += 1;
    }

    fn append(&mut self, s: &str) {
        for &c in s.as_bytes() {
            self.unsafe_write(c);
        }
    }

    fn length(&self) -> isize {
        self.len as isize
    }

    // KStemmer

    fn matched(&self) -> bool {
        self.matched_entry.is_some()
    }

    fn penult_char(&self) -> u8 {
        self.char_at(self.k - 1)
    }

    fn is_vowel(&self, index: isize) -> bool {
        !self.is_cons(index)
    }

    fn is_cons(&self, index: isize) -> bool {
        let ch = self.char_at(index);
        if matches!(ch, b'a' | b'e' | b'i' | b'o' | b'u') {
            return false;
        }
        if ch != b'y' || index == 0 {
            true
        } else {
            !self.is_cons(index - 1)
        }
    }

    /// length of stem within word
    fn stem_length(&self) -> isize {
        self.j + 1
    }

    /// endsIn(char[]): note `j` becomes `k` when the length allows the
    /// suffix, even if the chars then differ.
    fn ends_in(&mut self, s: &[u8]) -> bool {
        let n = s.len() as isize;
        if n > self.k {
            return false;
        }
        let r = self.length() - n; // length of word before this suffix
        self.j = self.k;
        for (i, &c) in s.iter().enumerate() {
            if c != self.char_at(r + i as isize) {
                return false;
            }
        }
        self.j = r - 1; // index of the character BEFORE the suffix
        true
    }

    fn ends_in2(&mut self, a: u8, b: u8) -> bool {
        if 2 > self.k {
            return false;
        }
        if self.char_at(self.k - 1) == a && self.char_at(self.k) == b {
            self.j = self.k - 2;
            return true;
        }
        false
    }

    fn ends_in3(&mut self, a: u8, b: u8, c: u8) -> bool {
        if 3 > self.k {
            return false;
        }
        if self.char_at(self.k - 2) == a && self.char_at(self.k - 1) == b && self.char_at(self.k) == c {
            self.j = self.k - 3;
            return true;
        }
        false
    }

    fn ends_in4(&mut self, a: u8, b: u8, c: u8, d: u8) -> bool {
        if 4 > self.k {
            return false;
        }
        let k = self.k;
        if self.char_at(k - 3) == a && self.char_at(k - 2) == b && self.char_at(k - 1) == c && self.char_at(k) == d {
            self.j = k - 4;
            return true;
        }
        false
    }

    fn get(&self) -> Option<&'static DictEntry> {
        let dict: &'static Dict = self.dict;
        dict.get(&self.word[..self.len])
    }

    /// wordInDict: the current word's entry; a non-exception entry is kept
    /// as the match.
    fn word_in_dict(&mut self) -> Option<&'static DictEntry> {
        if self.matched_entry.is_some() {
            return self.matched_entry;
        }
        let e = self.get();
        if let Some(entry) = e {
            if !entry.exception {
                self.matched_entry = e; // only cache if it's not an exception
            }
        }
        e
    }

    /// lookup: true if the word is in the dictionary (any entry is the match)
    fn lookup(&mut self) -> bool {
        self.matched_entry = self.get();
        self.matched_entry.is_some()
    }

    fn set_suffix(&mut self, s: &str) {
        self.set_length(self.j + 1);
        self.append(s);
        self.k = self.j + s.len() as isize;
    }

    /// convert plurals to singular form, and '-ies' to 'y'
    fn plural(&mut self) {
        if self.char_at(self.k) != b's' {
            return;
        }
        if self.ends_in3(b'i', b'e', b's') {
            self.set_length(self.j + 3);
            self.k -= 1;
            if self.lookup() {
                return; // ensure calories -> calorie
            }
            self.k += 1;
            self.unsafe_write(b's');
            self.set_suffix("y");
            self.lookup();
        } else if self.ends_in2(b'e', b's') {
            // try just removing the "s"
            self.set_length(self.j + 2);
            self.k -= 1;
            // no exception check here: `aides' -> `aide', but `aided' -> `aid';
            // a double s prevents crosses -> crosse
            let j = self.j;
            let try_e = j > 0 && !(self.char_at(j) == b's' && self.char_at(j - 1) == b's');
            if try_e && self.lookup() {
                return;
            }
            // try removing the "es"
            self.set_length(self.j + 1);
            self.k -= 1;
            if self.lookup() {
                return;
            }
            // the default is to retain the "e"
            self.unsafe_write(b'e');
            self.k += 1;
            if !try_e {
                self.lookup(); // if we didn't try the "e" ending before
            }
        } else if self.length() > 3 && self.penult_char() != b's' && !self.ends_in3(b'o', b'u', b's') {
            // unless the word ends in "ous" or a double "s", remove the final "s"
            self.set_length(self.k);
            self.k -= 1;
            self.lookup();
        }
    }

    /// convert past tense (-ed) to present, and `-ied' to `y'
    fn past_tense(&mut self) {
        // words less than 5 letters have a direct mapping (fled -> fl)
        if self.length() <= 4 {
            return;
        }
        if self.ends_in3(b'i', b'e', b'd') {
            self.set_length(self.j + 3);
            self.k -= 1;
            if self.lookup() {
                return; // -ied to -y, but not for short words (died->die)
            }
            self.k += 1;
            self.unsafe_write(b'd');
            self.set_suffix("y");
            self.lookup();
            return;
        }
        // the vowelInStem() is necessary so we don't stem acronyms
        if self.ends_in2(b'e', b'd') && self.vowel_in_stem() {
            // see if the root ends in `e'
            self.set_length(self.j + 2);
            self.k = self.j + 1;
            if let Some(entry) = self.word_in_dict() {
                if !entry.exception {
                    return; // in the dictionary and not an exception
                }
            }
            // try removing the "ed"
            self.set_length(self.j + 1);
            self.k = self.j;
            if self.lookup() {
                return;
            }
            // try removing a doubled consonant; the default is to leave it doubled
            if self.double_c(self.k) {
                self.set_length(self.k);
                self.k -= 1;
                if self.lookup() {
                    return;
                }
                self.unsafe_write(self.char_at(self.k));
                self.k += 1;
                self.lookup();
                return;
            }
            // a `un-' prefix: leave the word alone
            if self.char_at(0) == b'u' && self.char_at(1) == b'n' {
                self.unsafe_write(b'e');
                self.unsafe_write(b'd');
                self.k += 2;
                return;
            }
            // prefer to end with an `e' (microcoded -> microcode); no lookup
            self.set_length(self.j + 1);
            self.unsafe_write(b'e');
            self.k = self.j + 1;
        }
    }

    /// true if word ends with a double consonant
    fn double_c(&self, i: isize) -> bool {
        if i < 1 {
            return false;
        }
        if self.char_at(i) != self.char_at(i - 1) {
            return false;
        }
        self.is_cons(i)
    }

    fn vowel_in_stem(&self) -> bool {
        (0..self.stem_length()).any(|i| self.is_vowel(i))
    }

    /// handle `-ing' endings
    fn aspect(&mut self) {
        // short words have a direct mapping (aging -> age)
        if self.length() <= 5 {
            return;
        }
        // the vowelInStem() is necessary so we don't stem acronyms
        if self.ends_in3(b'i', b'n', b'g') && self.vowel_in_stem() {
            // try adding an `e' to the stem and check against the dictionary
            self.set_char_at(self.j + 1, b'e');
            self.set_length(self.j + 2);
            self.k = self.j + 1;
            if let Some(entry) = self.word_in_dict() {
                if !entry.exception {
                    return;
                }
            }
            // adding on the `e' didn't work, so remove it
            self.set_length(self.k);
            self.k -= 1; // note that `ing' has also been removed
            if self.lookup() {
                return;
            }
            // if I can remove a doubled consonant and get a word, then do so
            if self.double_c(self.k) {
                self.k -= 1;
                self.set_length(self.k + 1);
                if self.lookup() {
                    return;
                }
                self.unsafe_write(self.char_at(self.k)); // restore the doubled consonant
                // the default is to leave the consonant doubled
                self.k += 1;
                self.lookup();
                return;
            }
            // the default is to add an `e' unless the word ends in two consonants
            let j = self.j;
            if j > 0 && self.is_cons(j) && self.is_cons(j - 1) {
                self.k = j;
                self.set_length(self.k + 1);
                return;
            }
            self.set_length(j + 1);
            self.unsafe_write(b'e');
            self.k = j + 1;
        }
    }

    /// -ity endings: -ability, -ibility and -ality are accepted without the
    /// dictionary
    fn ity_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in3(b'i', b't', b'y') {
            let j = self.j;
            self.set_length(j + 1); // try just removing -ity
            self.k = j;
            if self.lookup() {
                return;
            }
            self.unsafe_write(b'e'); // try removing -ity and adding -e
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 1, b'i');
            self.append("ty");
            self.k = old_k;
            // the -ability and -ibility endings are highly productive, so just accept them
            if j > 0 && self.char_at(j - 1) == b'i' && self.char_at(j) == b'l' {
                self.set_length(j - 1);
                self.append("le"); // convert to -ble
                self.k = j;
                self.lookup();
                return;
            }
            // ditto for -ivity
            if j > 0 && self.char_at(j - 1) == b'i' && self.char_at(j) == b'v' {
                self.set_length(j + 1);
                self.unsafe_write(b'e'); // convert to -ive
                self.k = j + 1;
                self.lookup();
                return;
            }
            // ditto for -ality
            if j > 0 && self.char_at(j - 1) == b'a' && self.char_at(j) == b'l' {
                self.set_length(j + 1);
                self.k = j;
                self.lookup();
                return;
            }
            // the variant if it is a word (immunity->immune, not capacity->capac)
            if self.lookup() {
                return;
            }
            // the default is to remove -ity altogether
            self.set_length(j + 1);
            self.k = j;
        }
    }

    /// handle -ence and -ance
    fn nce_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in3(b'n', b'c', b'e') {
            let j = self.j;
            let word_char = self.char_at(j);
            if !(word_char == b'e' || word_char == b'a') {
                return;
            }
            self.set_length(j);
            self.unsafe_write(b'e'); // try converting -e/ance to -e (adherance/adhere)
            self.k = j;
            if self.lookup() {
                return;
            }
            self.set_length(j); // try removing -e/ance altogether (disappearance/disappear)
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.unsafe_write(word_char); // restore the original ending
            self.append("nce");
            self.k = old_k;
        }
    }

    /// handle -ness
    fn ness_endings(&mut self) {
        if self.ends_in4(b'n', b'e', b's', b's') {
            // a very productive ending, so just accept it
            let j = self.j;
            self.set_length(j + 1);
            self.k = j;
            if self.char_at(j) == b'i' {
                self.set_char_at(j, b'y');
            }
            self.lookup();
        }
    }

    /// handle -ism
    fn ism_endings(&mut self) {
        if self.ends_in3(b'i', b's', b'm') {
            // a very productive ending, so just accept it
            self.set_length(self.j + 1);
            self.k = self.j;
            self.lookup();
        }
    }

    /// -ment endings
    fn ment_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in4(b'm', b'e', b'n', b't') {
            self.set_length(self.j + 1);
            self.k = self.j;
            if self.lookup() {
                return;
            }
            self.append("ment");
            self.k = old_k;
        }
    }

    /// -ize endings
    fn ize_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in3(b'i', b'z', b'e') {
            let j = self.j;
            self.set_length(j + 1); // try removing -ize entirely
            self.k = j;
            if self.lookup() {
                return;
            }
            self.unsafe_write(b'i');
            if self.double_c(j) {
                // allow for a doubled consonant
                self.set_length(j);
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.unsafe_write(self.char_at(j - 1));
            }
            self.set_length(j + 1);
            self.unsafe_write(b'e'); // try removing -ize and adding -e
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1);
            self.append("ize");
            self.k = old_k;
        }
    }

    /// handle -ency and -ancy
    fn ncy_endings(&mut self) {
        if self.ends_in3(b'n', b'c', b'y') {
            let j = self.j;
            if !(self.char_at(j) == b'e' || self.char_at(j) == b'a') {
                return;
            }
            self.set_char_at(j + 2, b't'); // try converting -ncy to -nt
            self.set_length(j + 3);
            self.k = j + 2;
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 2, b'c'); // the default is to convert it to -nce
            self.unsafe_write(b'e');
            self.k = j + 3;
            self.lookup();
        }
    }

    /// handle -able and -ible
    fn ble_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in3(b'b', b'l', b'e') {
            let j = self.j;
            if !(self.char_at(j) == b'a' || self.char_at(j) == b'i') {
                return;
            }
            let word_char = self.char_at(j);
            self.set_length(j); // try just removing the ending
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            if self.double_c(self.k) {
                // allow for a doubled consonant
                self.set_length(self.k);
                self.k -= 1;
                if self.lookup() {
                    return;
                }
                self.k += 1;
                self.unsafe_write(self.char_at(self.k - 1));
            }
            self.set_length(j);
            self.unsafe_write(b'e'); // try removing -a/ible and adding -e
            self.k = j;
            if self.lookup() {
                return;
            }
            self.set_length(j);
            self.append("ate"); // try removing -able and adding -ate (compensable/compensate)
            self.k = j + 2;
            if self.lookup() {
                return;
            }
            self.set_length(j);
            self.unsafe_write(word_char); // restore the original values
            self.append("ble");
            self.k = old_k;
        }
    }

    /// handle -ic endings; the only place an ending is expanded (-ic -> -ical)
    fn ic_endings(&mut self) {
        if self.ends_in2(b'i', b'c') {
            let j = self.j;
            self.set_length(j + 3);
            self.append("al"); // try converting -ic to -ical
            self.k = j + 4;
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 1, b'y'); // try converting -ic to -y
            self.set_length(j + 2);
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 1, b'e'); // try converting -ic to -e
            if self.lookup() {
                return;
            }
            self.set_length(j + 1); // try removing -ic altogether
            self.k = j;
            if self.lookup() {
                return;
            }
            self.append("ic"); // restore the original ending
            self.k = j + 2;
        }
    }

    /// -ion, -ition, -ation, -ization and -ication; -ization always becomes -ize
    fn ion_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in3(b'i', b'o', b'n') {
            return;
        }
        if self.ends_in(b"ization") {
            // the -ize ending is very productive, so simply accept it as the root
            self.set_length(self.j + 3);
            self.unsafe_write(b'e');
            self.k = self.j + 3;
            self.lookup();
            return;
        }
        if self.ends_in(b"ition") {
            let j = self.j;
            self.set_length(j + 1);
            self.unsafe_write(b'e');
            self.k = j + 1;
            if self.lookup() {
                return; // definition->define, opposition->oppose
            }
            // restore original values
            self.set_length(j + 1);
            self.append("ition");
            self.k = old_k;
        } else if self.ends_in(b"ation") {
            let j = self.j;
            self.set_length(j + 3);
            self.unsafe_write(b'e');
            self.k = j + 3;
            if self.lookup() {
                return; // remove -ion and add `e' (elmination -> eliminate)
            }
            self.set_length(j + 1);
            self.unsafe_write(b'e'); // remove -ation and add `e'
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1); // just remove -ation (resignation->resign)
            self.k = j;
            if self.lookup() {
                return;
            }
            // restore original values
            self.set_length(j + 1);
            self.append("ation");
            self.k = old_k;
        }
        // -ication after -ation (complication->complicate rather than comply)
        if self.ends_in(b"ication") {
            let j = self.j;
            self.set_length(j + 1);
            self.unsafe_write(b'y');
            self.k = j + 1;
            if self.lookup() {
                return; // amplification -> amplify
            }
            // restore original values
            self.set_length(j + 1);
            self.append("ication");
            self.k = old_k;
        }
        // -ion was checked earlier; only "j" needs setting
        self.j = self.k - 3;
        let j = self.j;
        self.set_length(j + 1);
        self.unsafe_write(b'e');
        self.k = j + 1;
        if self.lookup() {
            return; // remove -ion and add `e'
        }
        self.set_length(j + 1);
        self.k = j;
        if self.lookup() {
            return; // remove -ion, and if it's found, treat that as the root
        }
        // restore original values
        self.set_length(j + 1);
        self.append("ion");
        self.k = old_k;
    }

    /// -er, -or, -ier and -eer; -izer always becomes -ize
    fn er_and_or_endings(&mut self) {
        let old_k = self.k;
        if self.char_at(self.k) != b'r' {
            return;
        }
        if self.ends_in4(b'i', b'z', b'e', b'r') {
            // -ize is very productive, so accept it as the root
            self.set_length(self.j + 4);
            self.k = self.j + 3;
            self.lookup();
            return;
        }
        if self.ends_in2(b'e', b'r') || self.ends_in2(b'o', b'r') {
            let j = self.j;
            let word_char = self.char_at(j + 1); // -er or -or
            if self.double_c(j) {
                self.set_length(j);
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.unsafe_write(self.char_at(j - 1)); // restore the doubled consonant
            }
            if self.char_at(j) == b'i' {
                // do we have a -ier ending?
                self.set_char_at(j, b'y');
                self.set_length(j + 1);
                self.k = j;
                if self.lookup() {
                    return;
                }
                self.set_char_at(j, b'i'); // restore the endings
                self.unsafe_write(b'e');
            }
            if self.char_at(j) == b'e' {
                // handle -eer
                self.set_length(j);
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.unsafe_write(b'e');
            }
            self.set_length(j + 2); // remove the -r ending
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1); // try removing -er/-or
            self.k = j;
            if self.lookup() {
                return;
            }
            self.unsafe_write(b'e'); // try removing -or and adding -e
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1);
            self.unsafe_write(word_char);
            self.unsafe_write(b'r'); // restore the word to the way it was
            self.k = old_k;
        }
    }

    /// -ly endings; -ally always becomes -al (the -al goes in the next step)
    fn ly_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in2(b'l', b'y') {
            let j = self.j;
            self.set_char_at(j + 2, b'e'); // try converting -ly to -le
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 2, b'y');
            self.set_length(j + 1); // try just removing the -ly
            self.k = j;
            if self.lookup() {
                return;
            }
            if j > 0 && self.char_at(j - 1) == b'a' && self.char_at(j) == b'l' {
                return; // always convert -ally to -al
            }
            self.append("ly");
            self.k = old_k;
            if j > 0 && self.char_at(j - 1) == b'a' && self.char_at(j) == b'b' {
                // always convert -ably to -able
                self.set_char_at(j + 2, b'e');
                self.k = j + 2;
                return;
            }
            if self.char_at(j) == b'i' {
                // militarily -> military
                self.set_length(j);
                self.unsafe_write(b'y');
                self.k = j;
                if self.lookup() {
                    return;
                }
                self.set_length(j);
                self.append("ily");
                self.k = old_k;
            }
            self.set_length(j + 1); // the default is to remove -ly
            self.k = j;
        }
    }

    /// -al endings, finishing some of the -ly ones
    fn al_endings(&mut self) {
        let old_k = self.k;
        if self.length() < 4 {
            return;
        }
        if self.ends_in2(b'a', b'l') {
            let j = self.j;
            self.set_length(j + 1);
            self.k = j;
            if self.lookup() {
                return; // try just removing the -al
            }
            if self.double_c(j) {
                // allow for a doubled consonant
                self.set_length(j);
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.unsafe_write(self.char_at(j - 1));
            }
            self.set_length(j + 1);
            self.unsafe_write(b'e'); // try removing the -al and adding -e
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1);
            self.append("um"); // try converting -al to -um (optimal -> optimum)
            self.k = j + 2;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1);
            self.append("al"); // restore the ending to the way it was
            self.k = old_k;
            if j > 0 && self.char_at(j - 1) == b'i' && self.char_at(j) == b'c' {
                self.set_length(j - 1); // try removing -ical
                self.k = j - 2;
                if self.lookup() {
                    return;
                }
                self.set_length(j - 1);
                self.unsafe_write(b'y'); // try turning -ical to -y (bibliographical)
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.set_length(j - 1);
                self.append("ic"); // the default is to convert -ical to -ic
                self.k = j;
                self.lookup();
                return;
            }
            if self.char_at(j) == b'i' {
                // sometimes -ial endings should be removed
                self.set_length(j);
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.append("ial");
                self.k = old_k;
                self.lookup();
            }
        }
    }

    /// -ive endings: some -ative ones normalized, some -ive ones mapped to -ion
    fn ive_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in3(b'i', b'v', b'e') {
            let j = self.j;
            self.set_length(j + 1); // try removing -ive entirely
            self.k = j;
            if self.lookup() {
                return;
            }
            self.unsafe_write(b'e'); // try removing -ive and adding -e
            self.k = j + 1;
            if self.lookup() {
                return;
            }
            self.set_length(j + 1);
            self.append("ive");
            if j > 0 && self.char_at(j - 1) == b'a' && self.char_at(j) == b't' {
                self.set_char_at(j - 1, b'e'); // try removing -ative and adding -e
                self.set_length(j); // (determinative -> determine)
                self.k = j - 1;
                if self.lookup() {
                    return;
                }
                self.set_length(j - 1); // try just removing -ative
                if self.lookup() {
                    return;
                }
                self.append("ative");
                self.k = old_k;
            }
            // try mapping -ive to -ion (injunctive/injunction)
            self.set_char_at(j + 2, b'o');
            self.set_char_at(j + 3, b'n');
            if self.lookup() {
                return;
            }
            self.set_char_at(j + 2, b'v'); // restore the original values
            self.set_char_at(j + 3, b'e');
            self.k = old_k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// KStemFilter over one lowercase token.
    fn filter(s: &str) -> String {
        let mut t = units(s);
        stem_filter(&mut t, false);
        String::from_utf16(&t).unwrap()
    }

    #[test]
    fn dictionary_builds() {
        assert_eq!(dict().len(), 41 + 40 + 149 + 27_495 + 16 + 253);
    }

    /// lines of TestKStemmer's vocabulary (kstemTestData.zip, kstem_examples.txt)
    #[test]
    fn vocabulary_samples() {
        for (word, stem) in [
            ("a", "a"),
            ("aaron", "aaron"),
            ("abandoned", "abandoned"),
            ("abatement", "abate"),
            ("abdicated", "abdicate"),
            ("abettors", "abet"),
            ("abiding", "abiding"),
            ("abilities", "abilities"),
            ("abolitionists", "abolitionist"),
            ("absurdity", "absurd"),
            ("academies", "academy"),
            ("italians", "italy"),
            ("caught", "caught"),
            ("ponies", "pony"),
            ("happiness", "happiness"),
            ("complications", "complication"),
            ("operating", "operate"),
            ("probably", "probably"),
            ("zealously", "zealous"),
            ("aides", "aide"),
        ] {
            assert_eq!(filter(word), stem, "{word}");
        }
    }

    /// TestKStemmer.testEmptyTerm, and the stemmer's limits
    #[test]
    fn limits_and_keywords() {
        assert_eq!(filter(""), "");
        assert_eq!(stem(&units("ab")), None); // too short
        assert_eq!(stem(&units(&"a".repeat(49))), Some(units(&"a".repeat(49))));
        assert_eq!(stem(&units(&"s".repeat(50))), None); // too long
        assert_eq!(stem(&units("Cats")), None); // not lowercase
        assert_eq!(stem(&units("cat's")), None);
        assert_eq!(stem(&units("cats")), Some(units("cat")));
        // a dictionary word without a root is left alone; one with a root maps
        assert_eq!(stem(&units("abacus")), None);
        assert_eq!(stem(&units("going")), Some(units("go")));
        let mut t = units("cats");
        stem_filter(&mut t, true);
        assert_eq!(t, units("cats"));
    }

    /// Every line of kstem_examples.txt (input TAB expected), from the file
    /// the KSTEM_VOCAB environment variable names; skipped when unset.
    #[test]
    fn vocabulary_file() {
        let Ok(path) = std::env::var("KSTEM_VOCAB") else {
            return;
        };
        let text = std::fs::read_to_string(&path).expect("KSTEM_VOCAB file");
        let mut checked = 0;
        let mut bad = Vec::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let (word, stem) = line.split_once('\t').expect("input TAB stem");
            if filter(word) != stem {
                bad.push(format!("{word}: {} != {stem}", filter(word)));
            }
            checked += 1;
        }
        eprintln!("kstem vocabulary: {checked} lines, {} mismatches", bad.len());
        assert!(bad.is_empty(), "{}", bad[..bad.len().min(30)].join("\n"));
    }
}
