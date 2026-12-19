// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/MultiLevelSkipListWriter.java
//   lucene/core/src/java/org/apache/lucene/util/MathUtil.java (log)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The multi-level skip lists of the Lucene 9 postings formats (and of
// Elasticsearch's ES812 fork of them): level 0 holds an entry every
// `skip_interval` documents, each higher level one every `skip_multiplier`
// entries of the level below plus a pointer into it. Levels are buffered
// while a term's postings are written and appended after them, highest
// level first, each but level 0 prefixed by its length. The entry contents
// are the format's (the `write_skip_data` callback).

use crate::output::Output;

/// MathUtil.log: the integer logarithm, rounded down.
fn log(mut x: i64, base: i64) -> i32 {
    let mut ret = 0;
    while x >= base {
        x /= base;
        ret += 1;
    }
    ret
}

pub struct MultiLevelSkipListWriter {
    /// the number of levels, from the document frequency given at creation
    pub number_of_skip_levels: usize,
    skip_interval: i32,
    skip_multiplier: i32,
    /// one buffer per level, allocated on the first reset
    skip_buffer: Option<Vec<Output>>,
    /// the window at which level 1 entries are placed
    window_length: i32,
}

impl MultiLevelSkipListWriter {
    pub fn new(skip_interval: i32, skip_multiplier: i32, max_skip_levels: usize, df: i32) -> Self {
        let number_of_skip_levels = if df > skip_interval {
            ((1 + log((df / skip_interval) as i64, skip_multiplier as i64)) as usize).min(max_skip_levels)
        } else {
            1
        };
        Self {
            number_of_skip_levels,
            skip_interval,
            skip_multiplier,
            skip_buffer: None,
            window_length: skip_interval * skip_multiplier,
        }
    }

    /// resetSkip: creates the buffers, or empties them.
    pub fn reset_skip(&mut self) {
        match &mut self.skip_buffer {
            None => self.skip_buffer = Some((0..self.number_of_skip_levels).map(|_| Output::new()).collect()),
            Some(buffers) => buffers.iter_mut().for_each(|b| b.buf.clear()),
        }
    }

    /// bufferSkip: the entries for the document count `df` (a multiple of
    /// the skip interval), on as many levels as it reaches.
    /// `write_skip_data(level, buffer)` writes one level's entry.
    pub fn buffer_skip(&mut self, mut df: i32, write_skip_data: &mut dyn FnMut(usize, &mut Output)) {
        debug_assert_eq!(df % self.skip_interval, 0);
        let mut num_levels = 1;
        if df % self.window_length == 0 {
            num_levels += 1;
            df /= self.window_length;
            while df % self.skip_multiplier == 0 && num_levels < self.number_of_skip_levels {
                num_levels += 1;
                df /= self.skip_multiplier;
            }
        }
        let buffers = self.skip_buffer.as_mut().expect("reset_skip before buffer_skip");
        let mut child_pointer = 0u64;
        for (level, buffer) in buffers.iter_mut().enumerate().take(num_levels) {
            write_skip_data(level, buffer);
            let new_child_pointer = buffer.len();
            if level != 0 {
                // the child pointers of all levels but the lowest
                buffer.write_vlong(child_pointer);
            }
            child_pointer = new_child_pointer;
        }
    }

    /// writeSkip: the buffered levels to `output`; where they start.
    pub fn write_skip(&self, output: &mut Output) -> u64 {
        let skip_pointer = output.len();
        let Some(buffers) = &self.skip_buffer else {
            return skip_pointer;
        };
        if buffers.is_empty() {
            return skip_pointer;
        }
        for level in (1..self.number_of_skip_levels).rev() {
            let length = buffers[level].len();
            if length > 0 {
                output.write_vlong(length);
                output.write_bytes(&buffers[level].buf);
            }
        }
        output.write_bytes(&buffers[0].buf);
        skip_pointer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_the_document_frequency() {
        assert_eq!(MultiLevelSkipListWriter::new(128, 8, 10, 100).number_of_skip_levels, 1);
        assert_eq!(MultiLevelSkipListWriter::new(128, 8, 10, 129).number_of_skip_levels, 1);
        assert_eq!(MultiLevelSkipListWriter::new(128, 8, 10, 1024).number_of_skip_levels, 2);
        assert_eq!(MultiLevelSkipListWriter::new(128, 8, 10, 8192).number_of_skip_levels, 3);
        assert_eq!(MultiLevelSkipListWriter::new(128, 8, 2, 1 << 30).number_of_skip_levels, 2);
    }

    #[test]
    fn higher_levels_point_into_the_lower_ones() {
        let mut w = MultiLevelSkipListWriter::new(2, 2, 10, 16);
        w.reset_skip();
        let mut n = 0u8;
        for df in [2, 4, 6, 8] {
            w.buffer_skip(df, &mut |_, b| {
                b.write_u8(n);
                n += 1;
            });
        }
        // df 2: level 0; df 4: levels 0 and 1 (child pointer 2); df 6:
        // level 0; df 8: levels 0, 1 (child pointer 4) and 2 (child
        // pointer 3); written highest level first, each but level 0
        // after its length
        let mut out = Output::new();
        assert_eq!(w.write_skip(&mut out), 0);
        assert_eq!(out.buf, vec![2, 6, 3, 4, 2, 2, 5, 4, 0, 1, 3, 4]);
    }
}
