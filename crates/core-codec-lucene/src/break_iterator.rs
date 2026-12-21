// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/highlighter/src/java/org/apache/lucene/search/uhighlight/:
//   SplittingBreakIterator.java, CustomSeparatorBreakIterator.java,
//   WholeBreakIterator.java
//
// The break iterators the unified highlighter cuts passages with, over a
// text of UTF-16 code units (Java's String indices): the interface of
// java.text.BreakIterator as the highlighter uses it, and Lucene's own
// iterators. Boundaries are UTF-16 offsets; DONE is -1. The JDK's sentence
// and word iterators live elsewhere (they are not Lucene's).
//
// JVM artifacts not carried over: CharacterIterator (an index over the
// text; the iterators here keep the text and an index) and the substring
// copies SplittingBreakIterator hands its base iterator (a slice copy
// here too, as the base iterator owns its text).

/// BreakIterator.DONE
pub const DONE: i32 = -1;

/// java.text.BreakIterator, as far as the unified highlighter calls it.
pub trait BreakIterator {
    /// setText(String): the iterator stands at the text's first boundary.
    fn set_text(&mut self, text: &[u16]);
    /// getText().getEndIndex(): the text's length
    fn text_len(&self) -> i32;
    fn current(&self) -> i32;
    fn first(&mut self) -> i32;
    fn last(&mut self) -> i32;
    fn next(&mut self) -> i32;
    fn previous(&mut self) -> i32;
    /// the first boundary after `offset` (DONE past the last)
    fn following(&mut self, offset: i32) -> i32;
    /// the last boundary before `offset` (DONE before the first)
    fn preceding(&mut self, offset: i32) -> i32;
}

/// String.indexOf(char, from)
fn index_of(text: &[u16], c: u16, from: i32) -> i32 {
    let from = from.max(0) as usize;
    if from >= text.len() {
        return -1;
    }
    text[from..].iter().position(|&x| x == c).map_or(-1, |i| (from + i) as i32)
}

/// String.lastIndexOf(char, from)
fn last_index_of(text: &[u16], c: u16, from: i32) -> i32 {
    if from < 0 || text.is_empty() {
        return -1;
    }
    let end = (from as usize).min(text.len() - 1);
    text[..=end].iter().rposition(|&x| x == c).map_or(-1, |i| i as i32)
}

/// SplittingBreakIterator: a base iterator over each slice of the text
/// between occurrences of `slice_char`; the slice boundaries are
/// boundaries too.
pub struct SplittingBreakIterator<B: BreakIterator> {
    base: B,
    slice_char: u16,
    text: Vec<u16>,
    slice_start: i32,
    slice_end: i32,
    current: i32,
}

impl<B: BreakIterator> SplittingBreakIterator<B> {
    pub fn new(base: B, slice_char: u16) -> Self {
        SplittingBreakIterator { base, slice_char, text: Vec::new(), slice_start: 0, slice_end: 0, current: 0 }
    }

    fn len(&self) -> i32 {
        self.text.len() as i32
    }

    fn set_base(&mut self) {
        let slice = self.text[self.slice_start as usize..self.slice_end as usize].to_vec();
        self.base.set_text(&slice);
    }
}

impl<B: BreakIterator> BreakIterator for SplittingBreakIterator<B> {
    fn set_text(&mut self, text: &[u16]) {
        self.text = text.to_vec();
        self.first();
    }

    fn text_len(&self) -> i32 {
        self.len()
    }

    fn current(&self) -> i32 {
        self.current
    }

    fn first(&mut self) -> i32 {
        self.slice_start = 0;
        self.slice_end = index_of(&self.text, self.slice_char, 0);
        if self.slice_end == -1 {
            self.slice_end = self.len();
        }
        if self.slice_start == self.slice_end {
            self.current = self.slice_start;
            return self.current;
        }
        self.set_base();
        self.current = self.slice_start + self.base.current();
        self.current
    }

    fn last(&mut self) -> i32 {
        self.slice_end = self.len();
        self.slice_start = last_index_of(&self.text, self.slice_char, self.len() - 1);
        if self.slice_start == -1 {
            self.slice_start = 0;
        } else {
            self.slice_start += 1; // past sliceChar
        }
        if self.slice_end == self.slice_start {
            self.current = self.slice_end;
            return self.current;
        }
        self.set_base();
        self.current = self.slice_start + self.base.last();
        self.current
    }

    fn next(&mut self) -> i32 {
        let prev_current = self.current;
        self.current = if self.slice_start == self.slice_end { DONE } else { self.base.next() };
        if self.current != DONE {
            self.current += self.slice_start;
            return self.current;
        }
        if self.slice_end >= self.len() {
            self.current = prev_current; // keep current where it is
            return DONE;
        }
        self.slice_start = self.slice_end + 1;
        self.slice_end = index_of(&self.text, self.slice_char, self.slice_start);
        if self.slice_end == -1 {
            self.slice_end = self.len();
        }
        if self.slice_start == self.slice_end {
            self.current = self.slice_start;
            return self.current;
        }
        self.set_base();
        // use current() since at first() already
        self.current = self.slice_start + self.base.current();
        self.current
    }

    fn previous(&mut self) -> i32 {
        let prev_current = self.current;
        self.current = if self.slice_start == self.slice_end { DONE } else { self.base.previous() };
        if self.current != DONE {
            self.current += self.slice_start;
            return self.current;
        }
        if self.slice_start == 0 {
            self.current = prev_current; // keep current where it is
            return DONE;
        }
        self.slice_end = self.slice_start - 1;
        self.slice_start = last_index_of(&self.text, self.slice_char, self.slice_end - 1);
        if self.slice_start == -1 {
            self.slice_start = 0;
        } else {
            self.slice_start += 1; // past sliceChar
        }
        if self.slice_start == self.slice_end {
            self.current = self.slice_start;
            return self.current;
        }
        self.set_base();
        self.current = self.slice_start + self.base.last();
        self.current
    }

    fn following(&mut self, offset: i32) -> i32 {
        if offset + 1 < self.slice_start || offset + 1 > self.slice_end {
            if offset == self.len() {
                // DONE condition (JDK-8015110)
                self.last();
                return DONE;
            }
            self.slice_start = last_index_of(&self.text, self.slice_char, offset); // no +1
            if self.slice_start == -1 {
                self.slice_start = 0;
            } else {
                self.slice_start += 1; // move past separator
            }
            self.slice_end = index_of(&self.text, self.slice_char, (offset + 1).max(self.slice_start));
            if self.slice_end == -1 {
                self.slice_end = self.len();
            }
            if self.slice_start != self.slice_end {
                // otherwise, adjacent separator or separator at end
                self.set_base();
            }
        }
        self.current = if self.slice_start == self.slice_end {
            offset + 1
        } else if offset == self.slice_start - 1 {
            self.slice_start + self.base.first()
        } else {
            self.slice_start + self.base.following(offset - self.slice_start)
        };
        self.current
    }

    fn preceding(&mut self, offset: i32) -> i32 {
        if offset - 1 < self.slice_start || offset - 1 > self.slice_end {
            if offset == 0 {
                // DONE condition (JDK-8015110)
                self.first();
                return DONE;
            }
            self.slice_end = index_of(&self.text, self.slice_char, offset); // no -1
            if self.slice_end == -1 {
                self.slice_end = self.len();
            }
            self.slice_start = last_index_of(&self.text, self.slice_char, offset - 1);
            if self.slice_start == -1 {
                self.slice_start = 0;
            } else {
                self.slice_start = (self.slice_start + 1).min(self.slice_end);
            }
            if self.slice_start != self.slice_end {
                self.set_base();
            }
        }
        self.current = if self.slice_start == self.slice_end {
            offset - 1
        } else if offset == self.slice_end + 1 {
            self.slice_start + self.base.last()
        } else {
            self.slice_start + self.base.preceding(offset - self.slice_start)
        };
        self.current
    }
}

/// CustomSeparatorBreakIterator: a boundary after each `separator`, and at
/// the text's ends. Moving on reads from the character after the current
/// index (a separator at the current index is not looked at).
pub struct CustomSeparatorBreakIterator {
    separator: u16,
    text: Vec<u16>,
    /// the CharacterIterator's index
    index: i32,
    current: i32,
}

impl CustomSeparatorBreakIterator {
    pub fn new(separator: u16) -> Self {
        CustomSeparatorBreakIterator { separator, text: Vec::new(), index: 0, current: 0 }
    }

    fn end(&self) -> i32 {
        self.text.len() as i32
    }

    fn advance_forward(&mut self) -> i32 {
        // CharacterIterator.next: the index moves on, then the char there
        while self.index < self.end() {
            self.index += 1;
            if self.index < self.end() && self.text[self.index as usize] == self.separator {
                self.current = self.index + 1;
                return self.current;
            }
        }
        self.current = self.index;
        self.current
    }

    fn advance_backward(&mut self) -> i32 {
        // CharacterIterator.previous: the index moves back, then the char
        while self.index > 0 {
            self.index -= 1;
            if self.text[self.index as usize] == self.separator {
                self.current = self.index + 1;
                return self.current;
            }
        }
        self.current = self.index;
        self.current
    }
}

impl BreakIterator for CustomSeparatorBreakIterator {
    fn set_text(&mut self, text: &[u16]) {
        self.text = text.to_vec();
        self.index = 0;
        self.current = 0;
    }

    fn text_len(&self) -> i32 {
        self.end()
    }

    fn current(&self) -> i32 {
        self.current
    }

    fn first(&mut self) -> i32 {
        self.index = 0;
        self.current = 0;
        0
    }

    fn last(&mut self) -> i32 {
        self.index = self.end();
        self.current = self.index;
        self.current
    }

    fn next(&mut self) -> i32 {
        if self.index == self.end() {
            DONE
        } else {
            self.advance_forward()
        }
    }

    fn previous(&mut self) -> i32 {
        if self.index == 0 {
            DONE
        } else {
            self.advance_backward()
        }
    }

    fn following(&mut self, pos: i32) -> i32 {
        assert!((0..=self.end()).contains(&pos), "offset out of bounds");
        if pos == self.end() {
            self.index = self.end();
            self.current = self.index;
            return DONE;
        }
        self.index = pos;
        self.current = pos;
        self.advance_forward()
    }

    fn preceding(&mut self, pos: i32) -> i32 {
        assert!((0..=self.end()).contains(&pos), "offset out of bounds");
        if pos == 0 {
            self.index = 0;
            self.current = 0;
            return DONE;
        }
        self.index = pos;
        self.current = pos;
        self.advance_backward()
    }
}

/// WholeBreakIterator: the text's ends are its only boundaries.
#[derive(Default)]
pub struct WholeBreakIterator {
    end: i32,
    current: i32,
}

impl BreakIterator for WholeBreakIterator {
    fn set_text(&mut self, text: &[u16]) {
        self.end = text.len() as i32;
        self.current = 0;
    }

    fn text_len(&self) -> i32 {
        self.end
    }

    fn current(&self) -> i32 {
        self.current
    }

    fn first(&mut self) -> i32 {
        self.current = 0;
        0
    }

    fn last(&mut self) -> i32 {
        self.current = self.end;
        self.end
    }

    fn next(&mut self) -> i32 {
        if self.current == self.end {
            DONE
        } else {
            self.last()
        }
    }

    fn previous(&mut self) -> i32 {
        if self.current == 0 {
            DONE
        } else {
            self.first()
        }
    }

    fn following(&mut self, pos: i32) -> i32 {
        assert!((0..=self.end).contains(&pos), "offset out of bounds");
        if pos == self.end {
            self.current = self.end;
            DONE
        } else {
            self.last()
        }
    }

    fn preceding(&mut self, pos: i32) -> i32 {
        assert!((0..=self.end).contains(&pos), "offset out of bounds");
        if pos == 0 {
            self.current = 0;
            DONE
        } else {
            self.first()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn all_next(bi: &mut dyn BreakIterator) -> Vec<i32> {
        let mut out = vec![bi.first()];
        loop {
            let b = bi.next();
            if b == DONE {
                return out;
            }
            out.push(b);
        }
    }

    #[test]
    fn separator_boundaries_follow_each_separator() {
        let mut bi = CustomSeparatorBreakIterator::new(0);
        bi.set_text(&u16s("ab\0cd\0e"));
        assert_eq!(all_next(&mut bi), vec![0, 3, 6, 7]);
        assert_eq!(bi.following(1), 3);
        assert_eq!(bi.preceding(5), 3);
        assert_eq!(bi.preceding(0), DONE);
        // the separator at the current index is not looked at
        bi.set_text(&u16s("\0a"));
        assert_eq!(all_next(&mut bi), vec![0, 2]);
    }

    #[test]
    fn splitting_cuts_at_the_slice_char() {
        let mut bi = SplittingBreakIterator::new(WholeBreakIterator::default(), 0);
        bi.set_text(&u16s("abc\0de"));
        assert_eq!(all_next(&mut bi), vec![0, 3, 4, 6]);
        assert_eq!(bi.following(1), 3);
        assert_eq!(bi.following(4), 6);
        assert_eq!(bi.preceding(5), 4);
        assert_eq!(bi.preceding(2), 0);
        assert_eq!(bi.following(6), DONE);
        assert_eq!(bi.text_len(), 6);
    }
}
