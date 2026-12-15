// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES87BloomFilterPostingsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/BloomFilterHashFunctions.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// ES87BloomFilter postings format: wraps delegate postings formats (ES uses it
// for _id) and stores per-field bloom filters for fast seekExact misses.
// Files: .bfm (meta: delegate groups + per-field filter pointers), .bfi (bits).
// Terms/postings themselves live in the delegate's files under the delegate's
// own segment suffix.

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const BLOOM_CODEC_NAME: &str = "ES87BloomFilter";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;
pub const NUM_HASH_FUNCTIONS: usize = 7;

#[derive(Debug)]
pub struct FieldsGroup {
    pub postings_format: String,
    pub suffix: String,
    pub field_numbers: Vec<i32>,
}

#[derive(Debug)]
pub struct BloomFilterMeta {
    pub field_number: i32,
    pub start_fp: u64,
    pub size: i32,
}

#[derive(Debug)]
pub struct BloomMeta {
    pub groups: Vec<FieldsGroup>,
    pub filters: Vec<BloomFilterMeta>,
    pub index_file_length: u64,
}

/// Parse a .bfm file (whole buffer).
pub fn read_meta(bfm: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<BloomMeta> {
    codec_util::check_footer(bfm)?;
    let mut input = ByteSliceInput::new(bfm);
    codec_util::check_index_header(
        &mut input,
        BLOOM_CODEC_NAME,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    let num_groups = input.read_vint()?;
    let mut groups = Vec::with_capacity(num_groups.max(0) as usize);
    for _ in 0..num_groups {
        let postings_format = input.read_string()?;
        let group_suffix = input.read_string()?;
        let num_fields = input.read_vint()?;
        let mut field_numbers = Vec::with_capacity(num_fields.max(0) as usize);
        for _ in 0..num_fields {
            field_numbers.push(input.read_vint()?);
        }
        groups.push(FieldsGroup { postings_format, suffix: group_suffix, field_numbers });
    }
    let num_filters = input.read_vint()?;
    let mut filters = Vec::with_capacity(num_filters.max(0) as usize);
    for _ in 0..num_filters {
        let field_number = input.read_vint()?;
        let start_fp = input.read_vlong()? as u64;
        let size = input.read_vint()?;
        filters.push(BloomFilterMeta { field_number, start_fp, size });
    }
    let index_file_length = input.read_vlong()? as u64;
    Ok(BloomMeta { groups, filters, index_file_length })
}

/// Validate the .bfi header and overall length; return the buffer.
pub fn check_index_file<'a>(
    bfi: &'a [u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    expected_len: u64,
) -> Result<&'a [u8]> {
    codec_util::check_footer(bfi)?;
    if bfi.len() as u64 != expected_len {
        return Err(CorruptIndex::msg(
            0,
            format!(".bfi length {} != meta indexFileLength {expected_len}", bfi.len()),
        ));
    }
    let mut input = ByteSliceInput::new(bfi);
    codec_util::check_index_header(
        &mut input,
        BLOOM_CODEC_NAME,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    Ok(bfi)
}

/// ES87BloomFilterPostingsFormat.hashTerm: one MurmurHash3-128/x64 derives the
/// 7 bloom probes (lower + k*upper, 31 bits each).
pub fn hash_term(term: &[u8]) -> [u32; NUM_HASH_FUNCTIONS] {
    let h = murmur3_hash64(term);
    let upper = (h >> 32) as u32;
    let lower = h as u32;
    let mut out = [0u32; NUM_HASH_FUNCTIONS];
    for (i, k) in [2u32, 3, 5, 7, 11, 13, 17].iter().enumerate() {
        out[i] = lower.wrapping_add(k.wrapping_mul(upper)) & 0x7FFF_FFFF;
    }
    out
}

/// mayContainTerm over the .bfi buffer; `filter.start_fp` is the absolute
/// position of the filter's first data byte in the file.
pub fn may_contain(bfi: &[u8], filter: &BloomFilterMeta, term: &[u8]) -> Result<bool> {
    let size = filter.size as u32;
    let base = filter.start_fp as usize;
    for hash in hash_term(term) {
        let h = hash % size;
        let pos = base + (h >> 3) as usize;
        let mask = 1u8 << (h & 7);
        let bits = *bfi
            .get(pos)
            .ok_or_else(|| CorruptIndex::msg(pos, "bloom bit position out of range"))?;
        if bits & mask == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// BloomFilterHashFunctions.MurmurHash3.hash64: 128-bit x64 Murmur3 with seed
/// 104729, returning h1 after finalization.
fn murmur3_hash64(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    const SEED: u64 = 104729;
    let mut h1 = SEED;
    let mut h2 = SEED;
    let nblocks = data.len() / 16;

    for i in 0..nblocks {
        let idx = i * 16;
        let mut k1 = u64::from_le_bytes(data[idx..idx + 8].try_into().expect("len"));
        let mut k2 = u64::from_le_bytes(data[idx + 8..idx + 16].try_into().expect("len"));
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }

    let tail = &data[nblocks * 16..];
    let mut k1: u64 = 0;
    let mut k2: u64 = 0;
    for (j, b) in tail.iter().enumerate().skip(8) {
        k2 ^= (*b as u64) << (8 * (j - 8));
    }
    if tail.len() > 8 {
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
    }
    for (j, b) in tail.iter().enumerate().take(8) {
        k1 ^= (*b as u64) << (8 * j);
    }
    if !tail.is_empty() {
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
    }

    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1 = h1.wrapping_add(h2);
    h1
}

fn fmix64(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^= h >> 33;
    h
}
