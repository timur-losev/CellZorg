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
