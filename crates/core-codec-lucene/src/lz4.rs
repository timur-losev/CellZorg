// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/compress/LZ4.java
//   lucene/core/src/java/org/apache/lucene/util/compress/LowercaseAsciiCompression.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

/// LZ4 block decompression (Lucene's streaming variant): writes
/// `decompressed_len` bytes into `dest` starting at `d_off`; bytes below
/// `d_off` serve as the match window (preset dictionary).
pub fn decompress(
    input: &mut ByteSliceInput,
    decompressed_len: usize,
    dest: &mut Vec<u8>,
    d_off: usize,
) -> Result<()> {
    if dest.len() < d_off + decompressed_len {
        dest.resize(d_off + decompressed_len, 0);
    }
    // NOTE: Java's LZ4.decompress is a do-while — even for decompressed_len 0
    // it consumes one token byte (an empty stream is one 0x00 token).
    let dest_end = d_off + decompressed_len;
    let mut d = d_off;
    loop {
        let token = input.read_u8()? as usize;
        let mut literal_len = token >> 4;
        if literal_len != 0 {
            if literal_len == 0x0F {
                loop {
                    let len = input.read_u8()?;
                    literal_len += len as usize;
                    if len != 0xFF {
                        break;
                    }
                }
            }
            let lit = input.read_bytes(literal_len)?;
            // Java's array bounds: a corrupt length fails, never overruns
            if d + literal_len > dest.len() {
                return Err(CorruptIndex::msg(input.position(), "LZ4 literals overrun the decompressed length"));
            }
            dest[d..d + literal_len].copy_from_slice(lit);
            d += literal_len;
        }
        if d >= dest_end {
            break;
        }
        let match_dec = input.read_le_i16()? as u16 as usize;
        if match_dec == 0 {
            return Err(CorruptIndex::msg(input.position(), "LZ4 offset 0 is invalid"));
        }
        let mut match_len = token & 0x0F;
        if match_len == 0x0F {
            loop {
                let len = input.read_u8()?;
                match_len += len as usize;
                if len != 0xFF {
                    break;
                }
            }
        }
        match_len += 4; // MIN_MATCH
        if match_dec > d || d + match_len > dest.len() {
            return Err(CorruptIndex::msg(input.position(), "LZ4 match out of bounds"));
        }
        let mut r = d - match_dec;
        for _ in 0..match_len {
            dest[d] = dest[r];
            d += 1;
            r += 1;
        }
        if d >= dest_end {
            break;
        }
    }
    Ok(())
}

/// LowercaseAsciiCompression.decompress: 6-bit packing with the top 2 bits of
/// the first `len/4` output bytes folded into the packed bytes, plus a vint
/// exception list of (gap, byte) pairs.
pub fn lowercase_ascii_decompress(
    input: &mut ByteSliceInput,
    len: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    out.resize(len, 0);
    let saved = len >> 2;
    let compressed_len = len - saved;
    let packed = input.read_bytes(compressed_len)?.to_vec();
    out[..compressed_len].copy_from_slice(&packed);
    for i in 0..saved {
        out[compressed_len + i] = ((out[i] & 0xC0) >> 2)
            | ((out[saved + i] & 0xC0) >> 4)
            | ((out[(saved << 1) + i] & 0xC0) >> 6);
    }
    for b in out.iter_mut().take(len) {
        *b = ((*b & 0x1F) | 0x20 | ((*b & 0x20) << 1)).wrapping_sub(1);
    }
    let num_exceptions = input.read_vint()?;
    let mut i = 0usize;
    for _ in 0..num_exceptions {
        i += input.read_u8()? as usize;
        let v = input.read_u8()?;
        *out
            .get_mut(i)
            .ok_or_else(|| CorruptIndex::msg(i, "ascii exception out of range"))? = v;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Compression (LZ4.compressWithDictionary + its two hash tables) and
// LowercaseAsciiCompression.compress.
//
// Contract note: Lucene's LZ4 is not canonical LZ4 — the bytes depend on the
// hash function, the table sizes and on state the tables carry from earlier
// calls (neither table is cleared between calls; stale entries are only
// filtered by the "ref < off" and byte-equality checks). Owners keep one
// table per Lucene owner (stored-fields writer, DV terms dict of one field,
// block-tree TermsWriter of one field) to reproduce Lucene's output exactly.
// ---------------------------------------------------------------------------

use crate::output::Output;

pub const MAX_DISTANCE: i32 = 1 << 16;
const MEMORY_USAGE: u32 = 14;
const MIN_MATCH: i32 = 4;
const LAST_LITERALS: i32 = 5;
const HASH_LOG_HC: u32 = 15;
const HASH_TABLE_SIZE_HC: usize = 1 << HASH_LOG_HC;

fn hash(i: i32, hash_bits: u32) -> usize {
    ((i.wrapping_mul(-1640531535)) as u32 >> (32 - hash_bits)) as usize
}

/// LZ4.readInt reads the platform's native int; Lucene runs on little-endian
/// hardware in practice, and the hash (hence the output) follows that order.
fn read_int(b: &[u8], i: i32) -> i32 {
    let i = i as usize;
    i32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Arrays.mismatch over [o1, limit) and [o2, limit) with o1 < o2: the length
/// of the common prefix, bounded by the shorter range.
fn common_bytes(b: &[u8], o1: i32, o2: i32, limit: i32) -> i32 {
    let (o1, o2, limit) = (o1 as usize, o2 as usize, limit as usize);
    let mut n = 0usize;
    while o2 + n < limit && b[o1 + n] == b[o2 + n] {
        n += 1;
    }
    n as i32
}

pub trait HashTable {
    fn reset(&mut self, off: i32, len: i32);
    fn init_dictionary(&mut self, bytes: &[u8], dict_len: i32);
    /// index < off holding the same 4 bytes as bytes[off..off+4], or -1
    fn get(&mut self, bytes: &[u8], off: i32) -> i32;
    /// another earlier index with the same 4 bytes as bytes[off..], or -1
    fn previous(&mut self, bytes: &[u8], off: i32) -> i32;
}

/// FastCompressionHashTable: lossy, last occurrence per hash, 2^14 bytes.
/// Offsets are stored relative to `base` in 16-bit slots (8192 of them) when
/// the input is < 64kB, else in 32-bit slots (4096).
#[derive(Default)]
pub struct FastHashTable {
    base: i32,
    end: i32,
    hash_log: u32,
    /// (slots, bits per slot)
    table: Option<(Vec<u32>, u32)>,
}

impl FastHashTable {
    pub fn new() -> Self {
        Self::default()
    }
}

impl HashTable for FastHashTable {
    fn reset(&mut self, off: i32, len: i32) {
        self.base = off;
        self.end = off + len;
        let bits_per_offset: u32 = if len - LAST_LITERALS < 1 << 16 { 16 } else { 32 };
        let bits_per_offset_log = 32 - (bits_per_offset - 1).leading_zeros();
        self.hash_log = MEMORY_USAGE + 3 - bits_per_offset_log;
        let need = 1usize << self.hash_log;
        let realloc = match &self.table {
            None => true,
            Some((t, bits)) => t.len() < need || *bits < bits_per_offset,
        };
        if realloc {
            self.table = Some((vec![0; need], bits_per_offset));
        }
        // else: not cleared — get() filters stale references (Lucene keeps
        // them on purpose to make many small compressions cheap)
    }

    fn init_dictionary(&mut self, bytes: &[u8], dict_len: i32) {
        let (t, bits) = self.table.as_mut().expect("reset first");
        for i in 0..dict_len {
            let v = read_int(bytes, self.base + i);
            let h = hash(v, self.hash_log);
            t[h] = if *bits == 16 { (i as u32) & 0xFFFF } else { i as u32 };
        }
    }

    fn get(&mut self, bytes: &[u8], off: i32) -> i32 {
        debug_assert!(off < self.end);
        let (t, bits) = self.table.as_mut().expect("reset first");
        let v = read_int(bytes, off);
        let h = hash(v, self.hash_log);
        let prev = t[h];
        let value = (off - self.base) as u32;
        t[h] = if *bits == 16 { value & 0xFFFF } else { value };
        let r = self.base.wrapping_add(prev as i32);
        if r < off && off - r < MAX_DISTANCE && read_int(bytes, r) == v {
            r
        } else {
            -1
        }
    }

    fn previous(&mut self, _bytes: &[u8], _off: i32) -> i32 {
        -1
    }
}

/// HighCompressionHashTable: hash heads plus a 64k chain of deltas, up to
/// 256 candidate occurrences per lookup.
pub struct HighHashTable {
    base: i32,
    next: i32,
    end: i32,
    hash_table: Vec<i32>,
    chain_table: Vec<u16>,
    attempts: i32,
}

const HC_MAX_ATTEMPTS: i32 = 256;
const HC_MASK: i32 = MAX_DISTANCE - 1;

impl Default for HighHashTable {
    fn default() -> Self {
        Self::new()
    }
}

impl HighHashTable {
    pub fn new() -> Self {
        Self {
            base: 0,
            next: 0,
            end: 0,
            hash_table: vec![-1; HASH_TABLE_SIZE_HC],
            chain_table: vec![0xFFFF; MAX_DISTANCE as usize],
            attempts: 0,
        }
    }

    fn add_hash(&mut self, bytes: &[u8], off: i32) {
        let v = read_int(bytes, off);
        let h = hash(v, HASH_LOG_HC);
        let mut delta = off - self.hash_table[h];
        if delta <= 0 || delta >= MAX_DISTANCE {
            delta = MAX_DISTANCE - 1;
        }
        self.chain_table[(off & HC_MASK) as usize] = delta as u16;
        self.hash_table[h] = off;
    }
}

impl HashTable for HighHashTable {
    fn reset(&mut self, off: i32, len: i32) {
        if self.end - self.base < self.chain_table.len() as i32 {
            // the previous input was < 64kB: keep the heads, reset the chain
            // slots that input used
            let start = (self.base & HC_MASK) as usize;
            let end = if self.end == 0 { 0 } else { (((self.end - 1) & HC_MASK) + 1) as usize };
            if start < end {
                self.chain_table[start..end].fill(0xFFFF);
            } else {
                self.chain_table[..end].fill(0xFFFF);
                self.chain_table[start..].fill(0xFFFF);
            }
        } else {
            self.hash_table.fill(-1);
            self.chain_table.fill(0xFFFF);
        }
        self.base = off;
        self.next = off;
        self.end = off + len;
    }

    fn init_dictionary(&mut self, bytes: &[u8], dict_len: i32) {
        for i in 0..dict_len {
            self.add_hash(bytes, self.base + i);
        }
        self.next += dict_len;
    }

    fn get(&mut self, bytes: &[u8], off: i32) -> i32 {
        debug_assert!(off >= self.next && off < self.end);
        while self.next < off {
            let n = self.next;
            self.add_hash(bytes, n);
            self.next += 1;
        }
        let v = read_int(bytes, off);
        let h = hash(v, HASH_LOG_HC);
        self.attempts = 0;
        let mut r = self.hash_table[h];
        if r >= off {
            // remainder from a previous call to compress()
            return -1;
        }
        let min = self.base.max(off - MAX_DISTANCE + 1);
        while r >= min && self.attempts < HC_MAX_ATTEMPTS {
            if read_int(bytes, r) == v {
                return r;
            }
            r -= self.chain_table[(r & HC_MASK) as usize] as i32;
            self.attempts += 1;
        }
        -1
    }

    fn previous(&mut self, bytes: &[u8], off: i32) -> i32 {
        let v = read_int(bytes, off);
        let mut r = off - self.chain_table[(off & HC_MASK) as usize] as i32;
        while r >= self.base && self.attempts < HC_MAX_ATTEMPTS {
            if read_int(bytes, r) == v {
                return r;
            }
            r -= self.chain_table[(r & HC_MASK) as usize] as i32;
            self.attempts += 1;
        }
        -1
    }
}

fn encode_len(mut l: i32, out: &mut Output) {
    while l >= 0xFF {
        out.write_u8(0xFF);
        l -= 0xFF;
    }
    out.write_u8(l as u8);
}

fn encode_literals(bytes: &[u8], token: i32, anchor: i32, literal_len: i32, out: &mut Output) {
    out.write_u8(token as u8);
    if literal_len >= 0x0F {
        encode_len(literal_len - 0x0F, out);
    }
    out.write_bytes(&bytes[anchor as usize..(anchor + literal_len) as usize]);
}

fn encode_sequence(
    bytes: &[u8],
    anchor: i32,
    match_ref: i32,
    match_off: i32,
    match_len: i32,
    out: &mut Output,
) {
    let literal_len = match_off - anchor;
    let token = (literal_len.min(0x0F) << 4) | (match_len - 4).min(0x0F);
    encode_literals(bytes, token, anchor, literal_len, out);
    let match_dec = match_off - match_ref;
    debug_assert!(match_dec > 0 && match_dec < 1 << 16);
    out.write_le_i16(match_dec as u16 as i16);
    if match_len >= MIN_MATCH + 0x0F {
        encode_len(match_len - 0x0F - MIN_MATCH, out);
    }
}

/// LZ4.compress(bytes, off, len, out, ht)
pub fn compress(bytes: &[u8], off: usize, len: usize, out: &mut Output, ht: &mut dyn HashTable) {
    compress_with_dictionary(bytes, off, 0, len, out, ht);
}

/// LZ4.compressWithDictionary: compress bytes[dict_off+dict_len ..][..len]
/// with bytes[dict_off..][..dict_len] as the preset dictionary.
pub fn compress_with_dictionary(
    bytes: &[u8],
    dict_off: usize,
    dict_len: usize,
    len: usize,
    out: &mut Output,
    ht: &mut dyn HashTable,
) {
    assert!(dict_len <= MAX_DISTANCE as usize, "dictLen must not be greater than 64kB");
    assert!(dict_off + dict_len + len <= bytes.len());
    let (dict_off, dict_len, len) = (dict_off as i32, dict_len as i32, len as i32);
    let end = dict_off + dict_len + len;
    let mut off = dict_off + dict_len;
    let mut anchor = off;
    if len > LAST_LITERALS + MIN_MATCH {
        let limit = end - LAST_LITERALS;
        let match_limit = limit - MIN_MATCH;
        ht.reset(dict_off, dict_len + len);
        ht.init_dictionary(bytes, dict_len);
        'main: while off <= limit {
            let mut r;
            loop {
                if off >= match_limit {
                    break 'main;
                }
                r = ht.get(bytes, off);
                if r != -1 {
                    break;
                }
                off += 1;
            }
            let mut match_len =
                MIN_MATCH + common_bytes(bytes, r + MIN_MATCH, off + MIN_MATCH, limit);
            let min = (off - MAX_DISTANCE + 1).max(dict_off);
            let mut rr = ht.previous(bytes, r);
            while rr >= min {
                let rm = MIN_MATCH + common_bytes(bytes, rr + MIN_MATCH, off + MIN_MATCH, limit);
                if rm > match_len {
                    r = rr;
                    match_len = rm;
                }
                rr = ht.previous(bytes, rr);
            }
            encode_sequence(bytes, anchor, r, off, match_len, out);
            off += match_len;
            anchor = off;
        }
    }
    let literal_len = end - anchor;
    let token = literal_len.min(0x0F) << 4;
    encode_literals(bytes, token, anchor, literal_len, out);
}

fn is_lowercase_ascii_compressible(b: i32) -> bool {
    let high3 = (b + 1) & !0x1F;
    high3 == 0x20 || high3 == 0x60
}

/// LowercaseAsciiCompression.compress: Some(bytes) when `input` packs (always
/// shorter than the input), None when it has too many exceptions or < 8 bytes.
pub fn lowercase_ascii_compress(input: &[u8]) -> Option<Vec<u8>> {
    let len = input.len();
    if len < 8 {
        return None;
    }
    let max_exceptions = len >> 5;
    let mut previous_exception_index = 0usize;
    let mut num_exceptions = 0usize;
    for (i, &b) in input.iter().enumerate() {
        if !is_lowercase_ascii_compressible(b as i32) {
            while i - previous_exception_index > 0xFF {
                num_exceptions += 1;
                previous_exception_index += 0xFF;
            }
            num_exceptions += 1;
            if num_exceptions > max_exceptions {
                return None;
            }
            previous_exception_index = i;
        }
    }
    let compressed_len = len - (len >> 2);
    let mut tmp: Vec<u8> = input
        .iter()
        .map(|&b| {
            let b = b as u32 + 1;
            ((b & 0x1F) | ((b & 0x40) >> 1)) as u8
        })
        .collect();
    let mut o = 0usize;
    for i in compressed_len..len {
        tmp[o] |= (tmp[i] & 0x30) << 2;
        o += 1;
    }
    for i in compressed_len..len {
        tmp[o] |= (tmp[i] & 0x0C) << 4;
        o += 1;
    }
    for i in compressed_len..len {
        tmp[o] |= (tmp[i] & 0x03) << 6;
        o += 1;
    }
    let mut out = Output::new();
    out.write_bytes(&tmp[..compressed_len]);
    out.write_vint(num_exceptions as u32);
    if num_exceptions > 0 {
        previous_exception_index = 0;
        for (i, &b) in input.iter().enumerate() {
            if !is_lowercase_ascii_compressible(b as i32) {
                while i - previous_exception_index > 0xFF {
                    out.write_u8(0xFF);
                    previous_exception_index += 0xFF;
                    out.write_u8(input[previous_exception_index]);
                }
                out.write_u8((i - previous_exception_index) as u8);
                previous_exception_index = i;
                out.write_u8(b);
            }
        }
    }
    Some(out.buf)
}

#[cfg(test)]
mod compress_tests {
    use super::*;

    fn round_trip(data: &[u8], dict_len: usize, ht: &mut dyn HashTable) -> usize {
        let mut out = Output::new();
        compress_with_dictionary(data, 0, dict_len, data.len() - dict_len, &mut out, ht);
        let mut input = ByteSliceInput::new(&out.buf);
        let mut dest = data[..dict_len].to_vec();
        decompress(&mut input, data.len() - dict_len, &mut dest, dict_len).unwrap();
        assert_eq!(&dest[..data.len()], data);
        out.buf.len()
    }

    #[test]
    fn lz4_round_trips_with_both_tables() {
        let mut data = Vec::new();
        for i in 0..5000u32 {
            data.extend_from_slice(format!("term-{}-{} ", i % 97, i % 13).as_bytes());
        }
        let mut fast = FastHashTable::new();
        let mut high = HighHashTable::new();
        for dict_len in [0usize, 100, 4096] {
            let n_fast = round_trip(&data, dict_len, &mut fast);
            let n_high = round_trip(&data, dict_len, &mut high);
            assert!(n_fast < data.len() / 2 && n_high <= n_fast, "{n_fast} {n_high}");
        }
        // tiny inputs are all literals; reused tables keep working
        for len in 0..20 {
            round_trip(&data[..len], 0, &mut fast);
            round_trip(&data[..len], 0, &mut high);
        }
    }

    #[test]
    fn lowercase_ascii_round_trips() {
        let mut s = b"hello-world_foo.bar0123456789abcdef".repeat(10);
        s[3] = b'X'; // one exception (uppercase)
        s[300] = 0x01; // and one more, > 255 bytes later
        let packed = lowercase_ascii_compress(&s).expect("compressible");
        assert!(packed.len() < s.len());
        let mut input = ByteSliceInput::new(&packed);
        let mut out = Vec::new();
        lowercase_ascii_decompress(&mut input, s.len(), &mut out).unwrap();
        assert_eq!(out, s);
        assert!(lowercase_ascii_compress(b"short").is_none());
        assert!(lowercase_ascii_compress(&[0xC3u8; 64]).is_none());
    }
}
