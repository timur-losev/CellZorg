// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/en/{PorterStemmer,PorterStemFilter,
//     EnglishPossessiveFilter,EnglishAnalyzer}.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// English analysis: the Porter stemmer (Lucene's port of Martin Porter's
// reference implementation, with its two bug fixes), its filter that skips
// keyword-marked tokens, and the filter that strips a trailing possessive.
// The stemmer reads UTF-16 units as Java chars: only lowercase ASCII
// vowels and `y` are vowels, every other unit is a consonant. JVM
// artifact: the stemmer's reusable growing buffer (a fresh one per term).

use crate::standard::Analyzed;

/// PorterStemmer: the state of one stem() call over `b[0..i]`.
struct PorterStemmer {
    b: Vec<u16>,
    i: i32,
    j: i32,
    k: i32,
    k0: i32,
    dirty: bool,
}

const fn u(c: char) -> u16 {
    c as u16
}

impl PorterStemmer {
    /// cons(i): b[i] is a consonant.
    fn cons(&self, i: i32) -> bool {
        match self.b[i as usize] {
            c if c == u('a') || c == u('e') || c == u('i') || c == u('o') || c == u('u') => false,
            c if c == u('y') => i == self.k0 || !self.cons(i - 1),
            _ => true,
        }
    }

    /// m(): the number of consonant sequences between k0 and j.
    fn m(&self) -> i32 {
        let mut n = 0;
        let mut i = self.k0;
        loop {
            if i > self.j {
                return n;
            }
            if !self.cons(i) {
                break;
            }
            i += 1;
        }
        i += 1;
        loop {
            loop {
                if i > self.j {
                    return n;
                }
                if self.cons(i) {
                    break;
                }
                i += 1;
            }
            i += 1;
            n += 1;
            loop {
                if i > self.j {
                    return n;
                }
                if !self.cons(i) {
                    break;
                }
                i += 1;
            }
            i += 1;
        }
    }

    /// vowelinstem(): k0..=j holds a vowel.
    fn vowelinstem(&self) -> bool {
        (self.k0..=self.j).any(|i| !self.cons(i))
    }

    /// doublec(j): j and j-1 hold the same consonant.
    fn doublec(&self, j: i32) -> bool {
        if j < self.k0 + 1 {
            return false;
        }
        if self.b[j as usize] != self.b[j as usize - 1] {
            return false;
        }
        self.cons(j)
    }

    /// cvc(i): i-2, i-1, i are consonant, vowel, consonant, the last not
    /// w, x or y.
    fn cvc(&self, i: i32) -> bool {
        if i < self.k0 + 2 || !self.cons(i) || self.cons(i - 1) || !self.cons(i - 2) {
            return false;
        }
        let ch = self.b[i as usize];
        !(ch == u('w') || ch == u('x') || ch == u('y'))
    }

    fn ends(&mut self, s: &str) -> bool {
        let l = s.len() as i32;
        let o = self.k - l + 1;
        if o < self.k0 {
            return false;
        }
        for (i, c) in s.bytes().enumerate() {
            if self.b[(o + i as i32) as usize] != c as u16 {
                return false;
            }
        }
        self.j = self.k - l;
        true
    }

    /// setto(s): j+1..=k become s, k readjusted.
    fn setto(&mut self, s: &str) {
        let o = self.j + 1;
        for (i, c) in s.bytes().enumerate() {
            self.b[(o + i as i32) as usize] = c as u16;
        }
        self.k = self.j + s.len() as i32;
        self.dirty = true;
    }

    fn r(&mut self, s: &str) {
        if self.m() > 0 {
            self.setto(s);
        }
    }

    /// step1(): plurals and -ed or -ing.
    fn step1(&mut self) {
        if self.b[self.k as usize] == u('s') {
            if self.ends("sses") {
                self.k -= 2;
            } else if self.ends("ies") {
                self.setto("i");
            } else if self.b[self.k as usize - 1] != u('s') {
                self.k -= 1;
            }
        }
        if self.ends("eed") {
            if self.m() > 0 {
                self.k -= 1;
            }
        } else if (self.ends("ed") || self.ends("ing")) && self.vowelinstem() {
            self.k = self.j;
            if self.ends("at") {
                self.setto("ate");
            } else if self.ends("bl") {
                self.setto("ble");
            } else if self.ends("iz") {
                self.setto("ize");
            } else if self.doublec(self.k) {
                let ch = self.b[self.k as usize];
                self.k -= 1;
                if ch == u('l') || ch == u('s') || ch == u('z') {
                    self.k += 1;
                }
            } else if self.m() == 1 && self.cvc(self.k) {
                self.setto("e");
            }
        }
    }

    /// step2(): a terminal y to i when the stem holds another vowel.
    fn step2(&mut self) {
        if self.ends("y") && self.vowelinstem() {
            self.b[self.k as usize] = u('i');
            self.dirty = true;
        }
    }

    /// The first of `rules` whose suffix ends the word, replaced when m()
    /// > 0 (a switch case's chain of ifs, each breaking).
    fn first_rule(&mut self, rules: &[(&str, &str)]) {
        for (suffix, replacement) in rules {
            if self.ends(suffix) {
                self.r(replacement);
                return;
            }
        }
    }

    /// step3(): double suffixes to single ones.
    fn step3(&mut self) {
        if self.k == self.k0 {
            return;
        }
        let rules: &[(&str, &str)] = match self.b[self.k as usize - 1] as u8 as char {
            _ if self.b[self.k as usize - 1] > 0x7f => return,
            'a' => &[("ational", "ate"), ("tional", "tion")],
            'c' => &[("enci", "ence"), ("anci", "ance")],
            'e' => &[("izer", "ize")],
            'l' => &[("bli", "ble"), ("alli", "al"), ("entli", "ent"), ("eli", "e"), ("ousli", "ous")],
            'o' => &[("ization", "ize"), ("ation", "ate"), ("ator", "ate")],
            's' => &[("alism", "al"), ("iveness", "ive"), ("fulness", "ful"), ("ousness", "ous")],
            't' => &[("aliti", "al"), ("iviti", "ive"), ("biliti", "ble")],
            'g' => &[("logi", "log")],
            _ => return,
        };
        self.first_rule(rules);
    }

    /// step4(): -ic-, -full, -ness and the like.
    fn step4(&mut self) {
        let rules: &[(&str, &str)] = match self.b[self.k as usize] as u8 as char {
            _ if self.b[self.k as usize] > 0x7f => return,
            'e' => &[("icate", "ic"), ("ative", ""), ("alize", "al")],
            'i' => &[("iciti", "ic")],
            'l' => &[("ical", "ic"), ("ful", "")],
            's' => &[("ness", "")],
            _ => return,
        };
        self.first_rule(rules);
    }

    /// step5(): -ant, -ence and the like, in context <c>vcvc<v>.
    fn step5(&mut self) {
        if self.k == self.k0 {
            return;
        }
        let c = self.b[self.k as usize - 1];
        let found = if c > 0x7f {
            false
        } else {
            match c as u8 as char {
                'a' => self.ends("al"),
                'c' => self.ends("ance") || self.ends("ence"),
                'e' => self.ends("er"),
                'i' => self.ends("ic"),
                'l' => self.ends("able") || self.ends("ible"),
                'n' => self.ends("ant") || self.ends("ement") || self.ends("ment") || self.ends("ent"),
                'o' => {
                    // j >= 0 fixes Bug 2
                    (self.ends("ion") && self.j >= 0 && (self.b[self.j as usize] == u('s') || self.b[self.j as usize] == u('t')))
                        || self.ends("ou")
                }
                's' => self.ends("ism"),
                't' => self.ends("ate") || self.ends("iti"),
                'u' => self.ends("ous"),
                'v' => self.ends("ive"),
                'z' => self.ends("ize"),
                _ => false,
            }
        };
        if found && self.m() > 1 {
            self.k = self.j;
        }
    }

    /// step6(): a final -e when m() > 1, and -ll to -l.
    fn step6(&mut self) {
        self.j = self.k;
        if self.b[self.k as usize] == u('e') {
            let a = self.m();
            if a > 1 || a == 1 && !self.cvc(self.k - 1) {
                self.k -= 1;
            }
        }
        if self.b[self.k as usize] == u('l') && self.doublec(self.k) && self.m() > 1 {
            self.k -= 1;
        }
    }
}

/// PorterStemmer.stem(char[], 0, len): the stem when it differs from the
/// word (the dirty flag), else None.
pub fn porter_stem(word: &[u16]) -> Option<Vec<u16>> {
    let mut s = PorterStemmer { b: word.to_vec(), i: word.len() as i32, j: 0, k: 0, k0: 0, dirty: false };
    s.k = s.i - 1;
    s.k0 = 0;
    if s.k > s.k0 + 1 {
        s.step1();
        s.step2();
        s.step3();
        s.step4();
        s.step5();
        s.step6();
    }
    // a word is dirty too if letters were lopped off
    if s.i != s.k + 1 {
        s.dirty = true;
    }
    s.i = s.k + 1;
    s.dirty.then(|| s.b[..s.i as usize].to_vec())
}

/// PorterStemFilter: each token not marked a keyword stemmed.
pub fn porter_stem_filter(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        if t.keyword {
            continue;
        }
        let units: Vec<u16> = t.term.encode_utf16().collect();
        if let Some(stem) = porter_stem(&units) {
            t.term = String::from_utf16_lossy(&stem);
        }
    }
    input
}

/// EnglishPossessiveFilter: a trailing 's (with ', U+2019 or U+FF07, and
/// s or S) stripped.
pub fn english_possessive_filter(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        let units: Vec<u16> = t.term.encode_utf16().collect();
        let n = units.len();
        if n >= 2 && matches!(units[n - 2], 0x27 | 0x2019 | 0xFF07) && matches!(units[n - 1], 0x73 | 0x53) {
            t.term = String::from_utf16_lossy(&units[..n - 2]);
        }
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stem(w: &str) -> String {
        let units: Vec<u16> = w.encode_utf16().collect();
        porter_stem(&units).map_or_else(|| w.to_string(), |s| String::from_utf16_lossy(&s))
    }

    #[test]
    fn the_reference_examples() {
        for (w, s) in [
            ("caresses", "caress"),
            ("ponies", "poni"),
            ("ties", "ti"),
            ("caress", "caress"),
            ("cats", "cat"),
            ("feed", "feed"),
            ("agreed", "agre"),
            ("disabled", "disabl"),
            ("matting", "mat"),
            ("mating", "mate"),
            ("meeting", "meet"),
            ("milling", "mill"),
            ("messing", "mess"),
            ("meetings", "meet"),
            ("relational", "relat"),
            ("conditional", "condit"),
            ("generalization", "gener"),
            ("dancing", "danc"),
            ("stars", "star"),
            ("happy", "happi"),
            ("sky", "sky"),
            ("is", "is"),
            ("controllable", "control"),
            ("hopeful", "hope"),
            ("adjustment", "adjust"),
            ("Running", "Run"),
            ("été", "été"),
        ] {
            assert_eq!(stem(w), s, "{w}");
        }
    }

    #[test]
    fn possessives_are_stripped() {
        use crate::standard::{Token, TokenType};
        let t = |term: &str| Token {
            term: term.into(),
            start_offset: 0,
            end_offset: 0,
            position_increment: 1,
            position_length: 1,
            token_type: TokenType::Word,
            keyword: false,
            payload: None,
            morph: None,
        };
        let a = Analyzed { tokens: vec![t("john's"), t("JOHN\u{2019}S"), t("'s"), t("s"), t("its")], final_offset: 0, final_position_increment: 0, exhausted: None };
        let out: Vec<String> = english_possessive_filter(a).tokens.into_iter().map(|t| t.term).collect();
        assert_eq!(out, vec!["john", "JOHN", "", "s", "its"]);
    }
}
