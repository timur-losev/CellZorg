// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/tartarus/snowball/{SnowballProgram,Among,SnowballStemmer}.java
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The Snowball runtime the generated stemmers (ext/, translated from
// Lucene's copies of the Snowball 2.2.0 Java output by
// tools/gen_snowball.py) run on: the word being stemmed, its cursor and
// limits, and the grouping, string and among-table operations. Positions
// are Java ints over UTF-16 units, as in the Java program.
//
// JVM artifacts not carried over: the char[] that outgrows the word (the
// word is a Vec of its own length here), the MethodHandle lookup of an
// among's routine (a function pointer), and the Serializable plumbing.

mod ext;

pub use ext::stem;

/// SnowballProgram's state: the word and the positions in it.
pub(crate) struct Program {
    /// the word (Java's current[0..length])
    pub current: Vec<u16>,
    pub cursor: i32,
    pub limit: i32,
    pub limit_backward: i32,
    pub bra: i32,
    pub ket: i32,
}

impl Program {
    /// setCurrent(text, length)
    pub(crate) fn new(word: &[u16]) -> Program {
        let length = word.len() as i32;
        Program { current: word.to_vec(), cursor: 0, limit: length, limit_backward: 0, bra: 0, ket: length }
    }

    /// The length field.
    pub(crate) fn length(&self) -> i32 {
        self.current.len() as i32
    }

    fn at(&self, i: i32) -> i32 {
        i32::from(self.current[i as usize])
    }

    pub(crate) fn in_grouping(&mut self, s: &[u16], min: i32, max: i32) -> bool {
        if self.cursor >= self.limit {
            return false;
        }
        let ch = self.at(self.cursor);
        if ch > max || ch < min {
            return false;
        }
        let ch = ch - min;
        if i32::from(s[(ch >> 3) as usize]) & (1 << (ch & 7)) == 0 {
            return false;
        }
        self.cursor += 1;
        true
    }

    pub(crate) fn in_grouping_b(&mut self, s: &[u16], min: i32, max: i32) -> bool {
        if self.cursor <= self.limit_backward {
            return false;
        }
        let ch = self.at(self.cursor - 1);
        if ch > max || ch < min {
            return false;
        }
        let ch = ch - min;
        if i32::from(s[(ch >> 3) as usize]) & (1 << (ch & 7)) == 0 {
            return false;
        }
        self.cursor -= 1;
        true
    }

    pub(crate) fn out_grouping(&mut self, s: &[u16], min: i32, max: i32) -> bool {
        if self.cursor >= self.limit {
            return false;
        }
        let ch = self.at(self.cursor);
        if ch > max || ch < min {
            self.cursor += 1;
            return true;
        }
        let ch = ch - min;
        if i32::from(s[(ch >> 3) as usize]) & (1 << (ch & 7)) == 0 {
            self.cursor += 1;
            return true;
        }
        false
    }

    pub(crate) fn out_grouping_b(&mut self, s: &[u16], min: i32, max: i32) -> bool {
        if self.cursor <= self.limit_backward {
            return false;
        }
        let ch = self.at(self.cursor - 1);
        if ch > max || ch < min {
            self.cursor -= 1;
            return true;
        }
        let ch = ch - min;
        if i32::from(s[(ch >> 3) as usize]) & (1 << (ch & 7)) == 0 {
            self.cursor -= 1;
            return true;
        }
        false
    }

    pub(crate) fn eq_s(&mut self, s: &[u16]) -> bool {
        let n = s.len() as i32;
        if self.limit - self.cursor < n {
            return false;
        }
        let at = self.cursor as usize;
        if self.current[at..at + s.len()] != *s {
            return false;
        }
        self.cursor += n;
        true
    }

    pub(crate) fn eq_s_b(&mut self, s: &[u16]) -> bool {
        let n = s.len() as i32;
        if self.cursor - self.limit_backward < n {
            return false;
        }
        let at = (self.cursor - n) as usize;
        if self.current[at..at + s.len()] != *s {
            return false;
        }
        self.cursor -= n;
        true
    }

    /// replace_s: the chars from c_bra to c_ket replaced by `s`; the
    /// length change.
    fn replace_s(&mut self, c_bra: i32, c_ket: i32, s: &[u16]) -> i32 {
        let adjustment = s.len() as i32 - (c_ket - c_bra);
        self.current.splice(c_bra as usize..c_ket as usize, s.iter().copied());
        self.limit += adjustment;
        if self.cursor >= c_ket {
            self.cursor += adjustment;
        } else if self.cursor > c_bra {
            self.cursor = c_bra;
        }
        adjustment
    }

    /// slice_check: Java asserts, off in production
    fn slice_check(&self) {
        debug_assert!(self.bra >= 0 && self.bra <= self.ket && self.limit <= self.length() && self.ket <= self.limit);
    }

    pub(crate) fn slice_from(&mut self, s: &[u16]) {
        self.slice_check();
        self.replace_s(self.bra, self.ket, s);
    }

    pub(crate) fn slice_del(&mut self) {
        self.slice_from(&[]);
    }

    pub(crate) fn insert(&mut self, c_bra: i32, c_ket: i32, s: &[u16]) {
        let adjustment = self.replace_s(c_bra, c_ket, s);
        if c_bra <= self.bra {
            self.bra += adjustment;
        }
        if c_bra <= self.ket {
            self.ket += adjustment;
        }
    }

    /// slice_to: the slice copied into `s`
    pub(crate) fn slice_to(&self, s: &mut Vec<u16>) {
        self.slice_check();
        s.clear();
        s.extend_from_slice(&self.current[self.bra as usize..self.ket as usize]);
    }
}

/// An entry of an among table: the string, the index of the longest entry
/// that is a prefix (suffix, backwards) of it, the result, and the routine
/// that must also succeed.
pub(crate) struct Among<T: 'static> {
    pub s: &'static [u16],
    pub substring_i: i32,
    pub result: i32,
    pub method: Option<fn(&mut T) -> bool>,
}

/// A generated stemmer: its program.
pub(crate) trait Stemmer {
    fn program(&mut self) -> &mut Program;
}

/// find_among: the result of the longest entry at the cursor, the cursor
/// moved past it (0 when none matches).
pub(crate) fn find_among<T: Stemmer>(t: &mut T, v: &[Among<T>]) -> i32 {
    let p = t.program();
    let (mut i, mut j) = (0i32, v.len() as i32);
    let (c, l) = (p.cursor, p.limit);
    let (mut common_i, mut common_j) = (0i32, 0i32);
    let mut first_key_inspected = false;
    loop {
        let k = i + ((j - i) >> 1);
        let mut diff = 0;
        let mut common = common_i.min(common_j);
        let w = &v[k as usize];
        for i2 in common as usize..w.s.len() {
            if c + common == l {
                diff = -1;
                break;
            }
            diff = p.at(c + common) - i32::from(w.s[i2]);
            if diff != 0 {
                break;
            }
            common += 1;
        }
        if diff < 0 {
            j = k;
            common_j = common;
        } else {
            i = k;
            common_i = common;
        }
        if j - i <= 1 {
            if i > 0 || j == i || first_key_inspected {
                break;
            }
            first_key_inspected = true;
        }
    }
    loop {
        let w = &v[i as usize];
        if common_i >= w.s.len() as i32 {
            let after = c + w.s.len() as i32;
            t.program().cursor = after;
            let Some(method) = w.method else { return w.result };
            let res = method(t);
            t.program().cursor = after;
            if res {
                return w.result;
            }
        }
        i = w.substring_i;
        if i < 0 {
            return 0;
        }
    }
}

/// find_among_b: find_among backwards, from the cursor towards
/// limit_backward.
pub(crate) fn find_among_b<T: Stemmer>(t: &mut T, v: &[Among<T>]) -> i32 {
    let p = t.program();
    let (mut i, mut j) = (0i32, v.len() as i32);
    let (c, lb) = (p.cursor, p.limit_backward);
    let (mut common_i, mut common_j) = (0i32, 0i32);
    let mut first_key_inspected = false;
    loop {
        let k = i + ((j - i) >> 1);
        let mut diff = 0;
        let mut common = common_i.min(common_j);
        let w = &v[k as usize];
        let mut i2 = w.s.len() as i32 - 1 - common;
        while i2 >= 0 {
            if c - common == lb {
                diff = -1;
                break;
            }
            diff = p.at(c - 1 - common) - i32::from(w.s[i2 as usize]);
            if diff != 0 {
                break;
            }
            common += 1;
            i2 -= 1;
        }
        if diff < 0 {
            j = k;
            common_j = common;
        } else {
            i = k;
            common_i = common;
        }
        if j - i <= 1 {
            if i > 0 || j == i || first_key_inspected {
                break;
            }
            first_key_inspected = true;
        }
    }
    loop {
        let w = &v[i as usize];
        if common_i >= w.s.len() as i32 {
            let after = c - w.s.len() as i32;
            t.program().cursor = after;
            let Some(method) = w.method else { return w.result };
            let res = method(t);
            t.program().cursor = after;
            if res {
                return w.result;
            }
        }
        i = w.substring_i;
        if i < 0 {
            return 0;
        }
    }
}

#[cfg(test)]
mod tests {
    fn stem(name: &str, word: &str) -> String {
        let units: Vec<u16> = word.encode_utf16().collect();
        String::from_utf16(&super::stem(name, &units).expect("a stemmer")).expect("UTF-16")
    }

    // examples of the Snowball site's stemmer pages
    #[test]
    fn stems() {
        for (word, expected) in [
            ("consign", "consign"),
            ("consigned", "consign"),
            ("consigning", "consign"),
            ("consignment", "consign"),
            ("knack", "knack"),
            ("knackeries", "knackeri"),
            ("generously", "generous"),
        ] {
            assert_eq!(stem("English", word), expected, "{word}");
        }
        for (word, expected) in [("caresses", "caress"), ("ponies", "poni"), ("relational", "relat")] {
            assert_eq!(stem("Porter", word), expected, "{word}");
        }
        assert_eq!(stem("German", "aufeinanderfolgenden"), "aufeinanderfolg");
        assert_eq!(stem("French", "continuellement"), "continuel");
        assert_eq!(stem("Russian", "вавилонской"), "вавилонск");
        assert!(super::stem("Lovins", &[0x61]).is_none());
    }
}
