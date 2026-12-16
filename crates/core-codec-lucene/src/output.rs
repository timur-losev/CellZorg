// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/store/DataOutput.java
//   lucene/core/src/java/org/apache/lucene/codecs/CodecUtil.java (write side)
//   lucene/core/src/java/org/apache/lucene/util/packed/DirectWriter.java
//   lucene/core/src/java/org/apache/lucene/util/packed/DirectMonotonicWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Write-side mirror of input.rs/codec_util.rs: Lucene DataOutput primitives
// (LE ints, vints, strings), CodecUtil headers/footers, DirectWriter LE
// bit-packing with read-padding, and DirectMonotonicWriter.

use crate::codec_util::{CODEC_MAGIC, FOOTER_MAGIC, ID_LENGTH};

#[derive(Default)]
pub struct Output {
    pub buf: Vec<u8>,
}

impl Output {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> u64 {
        self.buf.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn write_u8(&mut self, b: u8) {
        self.buf.push(b);
    }

    pub fn write_bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    pub fn write_le_i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_le_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_le_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_le_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_be_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_be_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_be_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_vint(&mut self, mut v: u32) {
        while v & !0x7F != 0 {
            self.write_u8(((v & 0x7F) | 0x80) as u8);
            v >>= 7;
        }
        self.write_u8(v as u8);
    }

    pub fn write_vlong(&mut self, mut v: u64) {
        while v & !0x7F != 0 {
            self.write_u8(((v & 0x7F) | 0x80) as u8);
            v >>= 7;
        }
        self.write_u8(v as u8);
    }

    pub fn write_string(&mut self, s: &str) {
        self.write_vint(s.len() as u32);
        self.write_bytes(s.as_bytes());
    }

    pub fn write_map_of_strings(&mut self, map: &[(&str, &str)]) {
        self.write_vint(map.len() as u32);
        for (k, v) in map {
            self.write_string(k);
            self.write_string(v);
        }
    }

    pub fn write_set_of_strings(&mut self, set: &[&str]) {
        self.write_vint(set.len() as u32);
        for s in set {
            self.write_string(s);
        }
    }

    /// CodecUtil.writeHeader.
    pub fn write_header(&mut self, codec: &str, version: i32) {
        self.write_be_u32(CODEC_MAGIC);
        self.write_string(codec);
        self.write_be_i32(version);
    }

    /// CodecUtil.writeIndexHeader.
    pub fn write_index_header(&mut self, codec: &str, version: i32, id: &[u8; ID_LENGTH], suffix: &str) {
        self.write_header(codec, version);
        self.write_bytes(id);
        self.write_u8(suffix.len() as u8);
        self.write_bytes(suffix.as_bytes());
    }

    /// CodecUtil.writeFooter: BE magic, BE 0, BE CRC32 of everything before it.
    pub fn write_footer(&mut self) {
        self.write_be_u32(FOOTER_MAGIC);
        self.write_be_i32(0);
        let crc = crc32fast::hash(&self.buf) as i64;
        self.write_be_i64(crc);
    }

    /// DataOutput.writeZLong: zigzag-encoded vlong.
    pub fn write_zlong(&mut self, v: i64) {
        self.write_vlong(((v << 1) ^ (v >> 63)) as u64);
    }

    /// Lucene104PostingsWriter.writeVInt15.
    pub fn write_vint15(&mut self, v: i32) {
        debug_assert!(v >= 0);
        if v < 0x8000 {
            self.write_le_i16(v as i16);
        } else {
            self.write_le_i16(((v & 0x7FFF) | 0x8000) as u16 as i16);
            self.write_vint((v as u32) >> 15);
        }
    }

    /// Lucene104PostingsWriter.writeVLong15.
    pub fn write_vlong15(&mut self, v: i64) {
        debug_assert!(v >= 0);
        if v < 0x8000 {
            self.write_le_i16(v as i16);
        } else {
            self.write_le_i16(((v & 0x7FFF) | 0x8000) as u16 as i16);
            self.write_vlong((v as u64) >> 15);
        }
    }
}

/// GroupVIntUtil.writeGroupVInts: groups of 4 with 2-bit length nibbles,
/// remainder as plain vints.
pub fn write_group_vints(out: &mut Output, values: &[u32]) {
    let mut i = 0;
    while i + 4 <= values.len() {
        let lens: Vec<usize> = values[i..i + 4].iter().map(|v| bytes_needed(*v)).collect();
        let flag = ((lens[0] - 1) << 6) | ((lens[1] - 1) << 4) | ((lens[2] - 1) << 2) | (lens[3] - 1);
        out.write_u8(flag as u8);
        for k in 0..4 {
            let b = values[i + k].to_le_bytes();
            out.write_bytes(&b[..lens[k]]);
        }
        i += 4;
    }
    while i < values.len() {
        out.write_vint(values[i]);
        i += 1;
    }
}

fn bytes_needed(v: u32) -> usize {
    if v < 1 << 8 {
        1
    } else if v < 1 << 16 {
        2
    } else if v < 1 << 24 {
        3
    } else {
        4
    }
}

/// LZ4 "compression" as a single literal-only sequence — a valid LZ4 block
/// stream whose decompression yields the input verbatim.
pub fn lz4_store_literals(out: &mut Output, data: &[u8]) {
    let len = data.len();
    let head = len.min(0x0F);
    out.write_u8((head << 4) as u8);
    if head == 0x0F {
        let mut rest = len - 0x0F;
        while rest >= 0xFF {
            out.write_u8(0xFF);
            rest -= 0xFF;
        }
        out.write_u8(rest as u8);
    }
    out.write_bytes(data);
    // no match: decompressor stops once destEnd bytes are produced
}

pub const SUPPORTED_BITS_PER_VALUE: [u32; 14] = [1, 2, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64];

pub fn round_bits(bits_required: u32) -> u32 {
    for b in SUPPORTED_BITS_PER_VALUE {
        if b >= bits_required {
            return b;
        }
    }
    64
}

pub fn unsigned_bits_required(max_value: u64) -> u32 {
    round_bits((64 - max_value.leading_zeros()).max(1))
}

/// DirectWriter: little-endian bitstream of `bpv`-bit values + read padding.
pub fn direct_write(out: &mut Output, values: &[u64], bpv: u32) {
    let mut acc: u128 = 0;
    let mut acc_bits: u32 = 0;
    for v in values {
        acc |= (*v as u128) << acc_bits;
        acc_bits += bpv;
        while acc_bits >= 8 {
            out.write_u8((acc & 0xFF) as u8);
            acc >>= 8;
            acc_bits -= 8;
        }
    }
    if acc_bits > 0 {
        out.write_u8((acc & 0xFF) as u8);
    }
    // padding so a reader can fetch a whole primitive for the last value
    let padding_bits = if bpv > 32 {
        64 - bpv
    } else if bpv > 16 {
        32 - bpv
    } else if bpv > 8 {
        16 - bpv
    } else {
        0
    };
    for _ in 0..padding_bits.div_ceil(8) {
        out.write_u8(0);
    }
}

/// DirectMonotonicWriter over a full value set (meta + data).
/// `base_data_pointer` is the data output position when writing started.
pub fn direct_monotonic_write(
    meta: &mut Output,
    data: &mut Output,
    base_data_pointer: u64,
    values: &[i64],
    block_shift: u32,
) {
    let block = 1usize << block_shift;
    for chunk in values.chunks(block) {
        let n = chunk.len();
        let avg_inc =
            ((chunk[n - 1] - chunk[0]) as f64 / 1f64.max((n - 1) as f64)) as f32;
        let mut deltas: Vec<i64> = chunk
            .iter()
            .enumerate()
            .map(|(i, v)| v - (avg_inc * i as f32) as i64) // Java: (long)(avgInc * (long)i)
            .collect();
        let min = *deltas.iter().min().expect("non-empty block");
        let mut max_delta: i64 = 0;
        for d in deltas.iter_mut() {
            *d -= min;
            max_delta |= *d;
        }
        meta.write_le_i64(min);
        meta.write_le_u32((avg_inc).to_bits());
        meta.write_le_i64((data.len() - base_data_pointer) as i64);
        if max_delta == 0 {
            meta.write_u8(0);
        } else {
            let bpv = unsigned_bits_required(max_delta as u64);
            let vals: Vec<u64> = deltas.iter().map(|d| *d as u64).collect();
            direct_write(data, &vals, bpv);
            meta.write_u8(bpv as u8);
        }
    }
}
