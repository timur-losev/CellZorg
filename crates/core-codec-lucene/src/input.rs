// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/store/DataInput.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene 9+ byte order: DataInput#readInt/readLong are LITTLE-endian;
// CodecUtil headers/footers use explicit BIG-endian (see codec_util.rs).

use std::collections::BTreeMap;

use crate::{CorruptIndex, Result};

/// Sequential reader over an in-memory byte slice (spike-grade; mmap later).
pub struct ByteSliceInput<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ByteSliceInput<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn seek(&mut self, pos: usize) -> Result<()> {
        if pos > self.buf.len() {
            return Err(CorruptIndex::msg(pos, "seek past end of file"));
        }
        self.pos = pos;
        Ok(())
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(CorruptIndex::eof(self.pos, n, self.buf.len()));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        observe::read(s);
        Ok(s)
    }

    pub fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    pub fn read_le_i16(&mut self) -> Result<i16> {
        let b = self.read_bytes(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    pub fn read_le_u32(&mut self) -> Result<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_le_i32(&mut self) -> Result<i32> {
        Ok(self.read_le_u32()? as i32)
    }

    pub fn read_le_i64(&mut self) -> Result<i64> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_le_bytes(b.try_into().expect("len checked")))
    }

    pub fn read_be_u32(&mut self) -> Result<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_be_i32(&mut self) -> Result<i32> {
        Ok(self.read_be_u32()? as i32)
    }

    pub fn read_be_i64(&mut self) -> Result<i64> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_be_bytes(b.try_into().expect("len checked")))
    }

    /// Lucene DataInput#readVInt: 1-5 bytes, 7 bits per byte, high bit = continuation.
    pub fn read_vint(&mut self) -> Result<i32> {
        let mut b = self.read_u8()?;
        let mut i = (b & 0x7f) as i32;
        let mut shift = 7;
        while b & 0x80 != 0 {
            if shift > 28 {
                // 5th byte may only contribute 4 bits
                b = self.read_u8()?;
                if b & 0xf0 != 0 {
                    return Err(CorruptIndex::msg(self.pos, "vint too long"));
                }
                i |= ((b & 0x0f) as i32) << shift;
                return Ok(i);
            }
            b = self.read_u8()?;
            i |= ((b & 0x7f) as i32) << shift;
            shift += 7;
        }
        Ok(i)
    }

    /// Lucene DataInput#readVLong (positive-only variant, up to 9 bytes).
    pub fn read_vlong(&mut self) -> Result<i64> {
        let mut b = self.read_u8()?;
        let mut i = (b & 0x7f) as i64;
        let mut shift = 7;
        while b & 0x80 != 0 {
            if shift > 62 {
                return Err(CorruptIndex::msg(self.pos, "vlong too long"));
            }
            b = self.read_u8()?;
            i |= ((b & 0x7f) as i64) << shift;
            shift += 7;
        }
        Ok(i)
    }

    /// DataInput#readString: vint byte-length + UTF-8.
    pub fn read_string(&mut self) -> Result<String> {
        let len = self.read_vint()?;
        if len < 0 {
            return Err(CorruptIndex::msg(self.pos, "negative string length"));
        }
        let bytes = self.read_bytes(len as usize)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| CorruptIndex::msg(self.pos, "invalid UTF-8 in string"))
    }

    /// DataInput#readMapOfStrings.
    pub fn read_map_of_strings(&mut self) -> Result<BTreeMap<String, String>> {
        let count = self.read_vint()?;
        let mut map = BTreeMap::new();
        for _ in 0..count {
            let k = self.read_string()?;
            let v = self.read_string()?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// DataInput#readSetOfStrings.
    pub fn read_set_of_strings(&mut self) -> Result<Vec<String>> {
        let count = self.read_vint()?;
        let mut set = Vec::with_capacity(count.max(0) as usize);
        for _ in 0..count {
            set.push(self.read_string()?);
        }
        Ok(set)
    }
}

/// The positions read from loaded files. Lucene sees what a reader reads by
/// wrapping its Directory (FilterDirectory), whose IndexInputs report every
/// read. Here a file is loaded into a buffer and read through slices of it
/// (JVM artifact: IndexInput objects, replaced by slice borrows), so the
/// observer installed on the current thread is told of every file buffer
/// loaded and of the addresses of every read, and maps the reads back to
/// positions in their files.
pub mod observe {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// How many threads observe: reads skip the observer while none does.
    static OBSERVING: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static CURRENT: RefCell<Option<ReadPositions>> = const { RefCell::new(None) };
        /// how many Quiet guards are alive on this thread
        static QUIET: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// While alive, the reads of this thread are not observed: the codec
    /// headers and footers checked whenever a file is loaded here, which
    /// Lucene checks once, when a segment is opened.
    pub struct Quiet(bool);

    impl Quiet {
        pub fn new() -> Quiet {
            let observing = OBSERVING.load(Ordering::Relaxed) != 0;
            if observing {
                QUIET.with(|q| q.set(q.get() + 1));
            }
            Quiet(observing)
        }
    }

    impl Default for Quiet {
        fn default() -> Self {
            Quiet::new()
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            if self.0 {
                QUIET.with(|q| q.set(q.get() - 1));
            }
        }
    }

    /// The lowest and highest position read from each file while observing.
    #[derive(Debug, Default, Clone, PartialEq)]
    pub struct ReadPositions {
        /// the buffers loaded, oldest first: (file, start address, length)
        buffers: Vec<(usize, usize, usize)>,
        /// per file: its name and the lowest and highest positions read
        /// (inclusive), None for a file loaded but not read
        files: Vec<(String, Option<(u64, u64)>)>,
    }

    impl ReadPositions {
        /// Forget the positions read, keeping the buffers loaded: a reader
        /// keeps reading the files it loaded before.
        pub fn reset(&mut self) {
            for (_, range) in &mut self.files {
                *range = None;
            }
        }

        /// Each file read, with the lowest and highest position read.
        pub fn files(&self) -> impl Iterator<Item = (&str, u64, u64)> {
            self.files.iter().filter_map(|(name, range)| range.map(|(lo, hi)| (name.as_str(), lo, hi)))
        }

        fn loaded(&mut self, file: &str, buf: &[u8]) {
            let at = match self.files.iter().position(|(name, _)| name == file) {
                Some(at) => at,
                None => {
                    self.files.push((file.to_string(), None));
                    self.files.len() - 1
                }
            };
            self.buffers.push((at, buf.as_ptr() as usize, buf.len()));
        }

        fn read(&mut self, bytes: &[u8]) {
            let addr = bytes.as_ptr() as usize;
            // the newest buffer holding the address: a buffer dropped since
            // can share addresses only with buffers loaded after it
            let Some(&(file, start, _)) = self.buffers.iter().rev().find(|(_, start, len)| addr >= *start && addr < start + len) else {
                return;
            };
            let lo = (addr - start) as u64;
            let hi = lo + bytes.len() as u64 - 1;
            let range = &mut self.files[file].1;
            *range = Some(match *range {
                Some((l, h)) => (l.min(lo), h.max(hi)),
                None => (lo, hi),
            });
        }
    }

    /// Run `f` observing the files it loads and the positions it reads
    /// into `positions`.
    pub fn observe<R>(positions: &mut ReadPositions, f: impl FnOnce() -> R) -> R {
        struct Guard<'p> {
            positions: &'p mut ReadPositions,
            outer: Option<ReadPositions>,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                let observed = CURRENT.with(|c| std::mem::replace(&mut *c.borrow_mut(), self.outer.take()));
                *self.positions = observed.unwrap_or_default();
                OBSERVING.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let outer = CURRENT.with(|c| c.borrow_mut().replace(std::mem::take(positions)));
        OBSERVING.fetch_add(1, Ordering::Relaxed);
        let _guard = Guard { positions, outer };
        f()
    }

    /// A file's bytes, as loaded.
    pub fn loaded(file: &str, buf: &[u8]) {
        if OBSERVING.load(Ordering::Relaxed) != 0 {
            CURRENT.with(|c| {
                if let Some(p) = c.borrow_mut().as_mut() {
                    p.loaded(file, buf)
                }
            });
        }
    }

    /// Bytes read from a loaded file's buffer.
    #[inline]
    pub fn read(bytes: &[u8]) {
        if OBSERVING.load(Ordering::Relaxed) != 0 && !bytes.is_empty() {
            read_slow(bytes)
        }
    }

    #[cold]
    fn read_slow(bytes: &[u8]) {
        if QUIET.with(|q| q.get()) != 0 {
            return;
        }
        CURRENT.with(|c| {
            if let Some(p) = c.borrow_mut().as_mut() {
                p.read(bytes)
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_map_to_the_positions_of_their_files() {
            let a = vec![1u8; 100];
            let b = vec![2u8; 50];
            let mut p = ReadPositions::default();
            observe(&mut p, || {
                loaded("_0.doc", &a);
                loaded("_0.tim", &b);
                read(&a[10..12]);
                read(&a[40..41]);
                read(&b[0..50]);
                read(&[9u8; 3]);
            });
            assert_eq!(p.files().collect::<Vec<_>>(), [("_0.doc", 10, 40), ("_0.tim", 0, 49)]);
            // nothing is observed outside
            read(&a[0..1]);
            assert_eq!(p.files().collect::<Vec<_>>(), [("_0.doc", 10, 40), ("_0.tim", 0, 49)]);
            // a buffer loaded before is still known after a reset
            p.reset();
            observe(&mut p, || read(&a[5..6]));
            assert_eq!(p.files().collect::<Vec<_>>(), [("_0.doc", 5, 5)]);
            // quiet reads are not observed
            p.reset();
            observe(&mut p, || {
                let _quiet = Quiet::new();
                read(&a[0..100]);
            });
            assert_eq!(p.files().count(), 0);
        }
    }
}
