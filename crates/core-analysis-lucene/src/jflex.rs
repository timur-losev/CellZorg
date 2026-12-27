// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/standard/StandardTokenizerImpl.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/classic/ClassicTokenizerImpl.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/email/UAX29URLEmailTokenizerImpl.java
//   lucene/core/src/java/org/apache/lucene/analysis/ReusableStringReader.java
//     (the parts JFlex 1.8.2 generates alike in each: zzUnpack*, zzCMap,
//     zzRefill and the matching loop of getNextToken)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The JFlex scanner skeleton Lucene's tokenizers share: the packed DFA
// tables (unpacked as the zzUnpack methods do) and the longest-match loop
// over a char buffer filled from a ReusableStringReader. The rule actions
// differ per scanner and stay with each tokenizer: next_action returns the
// action number of the match and leaves the scanner where JFlex leaves it.
//
// Contract vs. JVM artifact: Lucene's own skeleton (StandardTokenizerImpl,
// UAX29URLEmailTokenizerImpl) never grows its buffer, which is sized to
// the max token length, so a longer word is cut where the buffer fills —
// contract, emulated with the reader's read sizes. JFlex's stock skeleton
// (ClassicTokenizerImpl) doubles the buffer instead, which changes no
// match: there only the growth itself is kept, for the same refill steps.

/// The scanner's DFA tables.
pub(crate) struct Tables {
    pub cmap_top: Vec<i32>,
    pub cmap_blocks: Vec<i32>,
    pub action: Vec<i32>,
    pub rowmap: Vec<i32>,
    pub trans: Vec<i32>,
    pub attribute: Vec<i32>,
}

impl Tables {
    /// The tables of a file tools/gen_jflex_tables.py wrote: `magic`, then
    /// CMAP_TOP, CMAP_BLOCKS, ACTION, ROWMAP, TRANS and ATTRIBUTE, each its
    /// unpacked length, its number of packed units and the units.
    pub(crate) fn from_packed(data: &[u8], magic: &[u8; 4]) -> Tables {
        assert_eq!(&data[..4], magic, "the scanner tables");
        let mut at = 4;
        let mut next = || {
            let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().expect("four bytes")) as usize;
            let (len, units) = (word(at), word(at + 4));
            let packed: Vec<i32> = data[at + 8..at + 8 + 2 * units]
                .chunks_exact(2)
                .map(|b| i32::from(u16::from_le_bytes([b[0], b[1]])))
                .collect();
            at += 8 + 2 * units;
            (len, packed)
        };
        // zzUnpackcmap_top, zzUnpackcmap_blocks, zzUnpackAction,
        // zzUnpackAttribute: (count, value) runs; zzUnpackTrans: values
        // stored plus one; zzUnpackRowMap: (high, low) halves
        let runs = |(len, packed): (usize, Vec<i32>), less: i32| {
            let mut out = Vec::with_capacity(len);
            for pair in packed.chunks_exact(2) {
                out.extend(std::iter::repeat_n(pair[1] - less, pair[0].max(1) as usize));
            }
            assert_eq!(out.len(), len);
            out
        };
        let cmap_top = runs(next(), 0);
        let cmap_blocks = runs(next(), 0);
        let action = runs(next(), 0);
        let (len, packed) = next();
        let rowmap: Vec<i32> = packed.chunks_exact(2).map(|p| (p[0] << 16) | p[1]).collect();
        assert_eq!(rowmap.len(), len);
        let trans = runs(next(), 1);
        let attribute = runs(next(), 0);
        Tables { cmap_top, cmap_blocks, action, rowmap, trans, attribute }
    }

    /// zzCMap: the character class of a code point.
    pub(crate) fn cmap(&self, input: i32) -> usize {
        let offset = input & 255;
        let class = if offset == input {
            self.cmap_blocks[offset as usize]
        } else {
            self.cmap_blocks[(self.cmap_top[(input >> 8) as usize] | offset) as usize]
        };
        class as usize
    }
}

/// ReusableStringReader: a bulk read returns min(requested, remaining)
/// chars, and end-of-stream once nothing is left.
struct StringReader {
    s: Vec<u16>,
    pos: usize,
}

impl StringReader {
    fn read(&mut self, buf: &mut [u16]) -> Option<usize> {
        let left = self.s.len() - self.pos;
        if left == 0 {
            return None;
        }
        let n = left.min(buf.len());
        buf[..n].copy_from_slice(&self.s[self.pos..self.pos + n]);
        self.pos += n;
        Some(n)
    }

    fn read_one(&mut self) -> Option<u16> {
        let c = *self.s.get(self.pos)?;
        self.pos += 1;
        Some(c)
    }
}

pub(crate) fn is_high_surrogate(c: u16) -> bool {
    (0xD800..=0xDBFF).contains(&c)
}

pub(crate) fn is_low_surrogate(c: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&c)
}

/// Character.codePointAt(char[], index, limit)
fn code_point_at(a: &[u16], index: usize, limit: usize) -> i32 {
    let c1 = a[index];
    if is_high_surrogate(c1) && index + 1 < limit {
        let c2 = a[index + 1];
        if is_low_surrogate(c2) {
            return 0x10000 + ((i32::from(c1) - 0xD800) << 10) + (i32::from(c2) - 0xDC00);
        }
    }
    i32::from(c1)
}

fn char_count(cp: i32) -> usize {
    if cp >= 0x10000 {
        2
    } else {
        1
    }
}

/// Which skeleton's zzRefill the scanner has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skeleton {
    /// Lucene's: the buffer keeps its size (the max token length)
    Fixed,
    /// JFlex's stock one: the buffer doubles when it is full
    Growing,
}

/// A scanner over one value.
pub(crate) struct Scanner<'t> {
    t: &'t Tables,
    skeleton: Skeleton,
    reader: StringReader,
    pub buffer: Vec<u16>,
    pub marked_pos: usize,
    current_pos: usize,
    pub start_read: usize,
    pub end_read: usize,
    at_eof: bool,
    final_high_surrogate: usize,
    pub yychar: usize,
}

impl<'t> Scanner<'t> {
    pub(crate) fn new(t: &'t Tables, skeleton: Skeleton, text: Vec<u16>, buffer_size: usize) -> Scanner<'t> {
        Scanner {
            t,
            skeleton,
            reader: StringReader { s: text, pos: 0 },
            buffer: vec![0; buffer_size],
            marked_pos: 0,
            current_pos: 0,
            start_read: 0,
            end_read: 0,
            at_eof: false,
            final_high_surrogate: 0,
            yychar: 0,
        }
    }

    /// zzRefill; true = no new input (end of stream, or a full fixed
    /// buffer).
    fn refill(&mut self) -> bool {
        if self.start_read > 0 {
            self.end_read += self.final_high_surrogate;
            self.final_high_surrogate = 0;
            self.buffer.copy_within(self.start_read..self.end_read, 0);
            self.end_read -= self.start_read;
            self.current_pos -= self.start_read;
            self.marked_pos -= self.start_read;
            self.start_read = 0;
        }
        let requested = match self.skeleton {
            Skeleton::Fixed => {
                let requested = self.buffer.len() - self.end_read - self.final_high_surrogate;
                if requested == 0 {
                    return true;
                }
                requested
            }
            Skeleton::Growing => {
                if self.current_pos >= self.buffer.len() - self.final_high_surrogate {
                    let len = self.buffer.len();
                    self.buffer.resize(len * 2, 0);
                    self.end_read += self.final_high_surrogate;
                    self.final_high_surrogate = 0;
                }
                self.buffer.len() - self.end_read
            }
        };
        let at = self.end_read;
        let Some(num_read) = self.reader.read(&mut self.buffer[at..at + requested]) else {
            return true;
        };
        self.end_read += num_read;
        if is_high_surrogate(self.buffer[self.end_read - 1]) {
            if num_read == requested {
                // too few chars requested to hold the whole code point
                self.end_read -= 1;
                self.final_high_surrogate = 1;
                if self.skeleton == Skeleton::Fixed && num_read == 1 {
                    return true;
                }
            } else {
                match self.reader.read_one() {
                    None => return true,
                    Some(c) => {
                        self.buffer[self.end_read] = c;
                        self.end_read += 1;
                    }
                }
            }
        }
        false
    }

    pub(crate) fn yylength(&self) -> usize {
        self.marked_pos - self.start_read
    }

    /// yytext: the matched chars.
    pub(crate) fn text(&self) -> &[u16] {
        &self.buffer[self.start_read..self.marked_pos]
    }

    /// One round of getNextToken's loop from DFA state `start` (the
    /// ZZ_LEXSTATE entry of the lexical state): None at the end of the
    /// input, else ZZ_ACTION of the longest match, or -1 when nothing
    /// matched (zzScanError, which no catch-all grammar reaches).
    pub(crate) fn next_action(&mut self, start: usize) -> Option<i32> {
        let t = self.t;
        let mut marked_pos_l = self.marked_pos;
        self.yychar += marked_pos_l - self.start_read;
        let mut action: i32 = -1;
        let mut current_pos_l = marked_pos_l;
        self.current_pos = marked_pos_l;
        self.start_read = marked_pos_l;
        let mut state = start;
        if t.attribute[state] & 1 == 1 {
            action = state as i32;
        }
        let mut end_read_l = self.end_read;
        let eof = loop {
            let cp;
            if current_pos_l < end_read_l {
                cp = code_point_at(&self.buffer, current_pos_l, end_read_l);
                current_pos_l += char_count(cp);
            } else if self.at_eof {
                break true;
            } else {
                self.current_pos = current_pos_l;
                self.marked_pos = marked_pos_l;
                let eof = self.refill();
                current_pos_l = self.current_pos;
                marked_pos_l = self.marked_pos;
                end_read_l = self.end_read;
                if eof {
                    break true;
                }
                cp = code_point_at(&self.buffer, current_pos_l, end_read_l);
                current_pos_l += char_count(cp);
            }
            let next = t.trans[t.rowmap[state] as usize + t.cmap(cp)];
            if next == -1 {
                break false;
            }
            state = next as usize;
            let attributes = t.attribute[state];
            if attributes & 1 == 1 {
                action = state as i32;
                marked_pos_l = current_pos_l;
                if attributes & 8 == 8 {
                    break false;
                }
            }
        };
        self.marked_pos = marked_pos_l;
        if eof && self.start_read == self.current_pos {
            self.at_eof = true;
            return None;
        }
        Some(if action < 0 { action } else { t.action[action as usize] })
    }

    /// Character.offsetByCodePoints(zzBuffer, zzStartRead, zzEndRead -
    /// zzStartRead, index, offset), within the buffered chars.
    pub(crate) fn offset_by_code_points(&self, mut index: usize, offset: i32) -> usize {
        let (start, end) = (self.start_read, self.end_read);
        let a = &self.buffer;
        if offset >= 0 {
            for _ in 0..offset {
                assert!(index < end, "IndexOutOfBoundsException");
                let high = is_high_surrogate(a[index]);
                index += 1;
                if high && index < end && is_low_surrogate(a[index]) {
                    index += 1;
                }
            }
        } else {
            for _ in 0..-offset {
                assert!(index > start, "IndexOutOfBoundsException");
                index -= 1;
                if is_low_surrogate(a[index]) && index > start && is_high_surrogate(a[index - 1]) {
                    index -= 1;
                }
            }
        }
        index
    }
}
