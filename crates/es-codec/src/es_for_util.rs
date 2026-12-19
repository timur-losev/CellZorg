// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/ForUtil.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's own FOR bit-packing of 128-long blocks (the layout Lucene 9
// postings used): values collapsed into 8/16/32-bit lanes of a long, packed
// by whole-register shifts, written as bitsPerValue*2 little-endian longs.
// The TSDB doc-values codecs (DocValuesForUtil) pack blocks of up to 24 bits
// per value with it.
//
// JVM artifact note: ES's decode side is generated per-bpv code (and a
// thread-local scratch array); the on-disk layout is fully defined by the
// generic encode loop, so this port implements decode as its exact inverse
// over a local buffer.

use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::{CorruptIndex, Result};

pub const BLOCK_SIZE_SHIFT: u32 = 7;
pub const BLOCK_SIZE: usize = 1 << BLOCK_SIZE_SHIFT;

fn primitive_size(bits_per_value: u32) -> u32 {
    if bits_per_value <= 8 {
        8
    } else if bits_per_value <= 16 {
        16
    } else {
        32
    }
}

/// MASKS8/MASKS16/MASKS32: a `bits`-wide mask replicated into every `p`-bit
/// lane of a long.
fn lane_mask(p: u32, bits: u32) -> u64 {
    if bits == 0 {
        return 0;
    }
    let one = (1u64 << bits.min(p)) - 1;
    match p {
        8 => one * 0x0101_0101_0101_0101,
        16 => one * 0x0001_0001_0001_0001,
        _ => one * 0x0000_0001_0000_0001,
    }
}

fn collapse8(arr: &mut [u64]) {
    for i in 0..16 {
        arr[i] = (arr[i] << 56)
            | (arr[16 + i] << 48)
            | (arr[32 + i] << 40)
            | (arr[48 + i] << 32)
            | (arr[64 + i] << 24)
            | (arr[80 + i] << 16)
            | (arr[96 + i] << 8)
            | arr[112 + i];
    }
}

fn collapse16(arr: &mut [u64]) {
    for i in 0..32 {
        arr[i] = (arr[i] << 48) | (arr[32 + i] << 32) | (arr[64 + i] << 16) | arr[96 + i];
    }
}

fn collapse32(arr: &mut [u64]) {
    for i in 0..64 {
        arr[i] = (arr[i] << 32) | arr[64 + i];
    }
}

fn expand8(arr: &mut [u64]) {
    for i in 0..16 {
        let l = arr[i];
        arr[i] = (l >> 56) & 0xFF;
        arr[16 + i] = (l >> 48) & 0xFF;
        arr[32 + i] = (l >> 40) & 0xFF;
        arr[48 + i] = (l >> 32) & 0xFF;
        arr[64 + i] = (l >> 24) & 0xFF;
        arr[80 + i] = (l >> 16) & 0xFF;
        arr[96 + i] = (l >> 8) & 0xFF;
        arr[112 + i] = l & 0xFF;
    }
}

fn expand16(arr: &mut [u64]) {
    for i in 0..32 {
        let l = arr[i];
        arr[i] = (l >> 48) & 0xFFFF;
        arr[32 + i] = (l >> 32) & 0xFFFF;
        arr[64 + i] = (l >> 16) & 0xFFFF;
        arr[96 + i] = l & 0xFFFF;
    }
}

fn expand32(arr: &mut [u64]) {
    for i in 0..64 {
        let l = arr[i];
        arr[i] = l >> 32;
        arr[64 + i] = l & 0xFFFF_FFFF;
    }
}

/// ForUtil.numBytes: bytes one block of 128 values takes at `bpv` bits.
pub fn num_bytes(bits_per_value: u32) -> usize {
    (bits_per_value as usize) << (BLOCK_SIZE_SHIFT - 3)
}

/// ForUtil.encode: pack `longs` (a multiple of 128 values, each below
/// 2^bpv, 1 <= bpv <= 32) block by block. Mutates `longs` (the collapse).
pub fn encode(longs: &mut [u64], bits_per_value: u32, out: &mut Output) {
    debug_assert!(longs.len() >= BLOCK_SIZE && longs.len() % BLOCK_SIZE == 0);
    for block in longs.chunks_exact_mut(BLOCK_SIZE) {
        encode_block(block, bits_per_value, out);
    }
}

fn encode_block(longs: &mut [u64], bpv: u32, out: &mut Output) {
    let p = primitive_size(bpv);
    match p {
        8 => collapse8(longs),
        16 => collapse16(longs),
        _ => collapse32(longs),
    }
    let num_longs = BLOCK_SIZE * p as usize / 64;
    let num_longs_per_shift = (bpv * 2) as usize;
    let mut tmp = vec![0u64; num_longs_per_shift];

    let mut idx = 0;
    let mut shift = (p - bpv) as i32;
    for t in tmp.iter_mut() {
        *t = longs[idx] << shift;
        idx += 1;
    }
    shift -= bpv as i32;
    while shift >= 0 {
        for t in tmp.iter_mut() {
            *t |= longs[idx] << shift;
            idx += 1;
        }
        shift -= bpv as i32;
    }

    let remaining_bits_per_long = (shift + bpv as i32) as u32;
    let mask_remaining = lane_mask(p, remaining_bits_per_long);
    let mut tmp_idx = 0;
    let mut remaining_bits_per_value = bpv;
    while idx < num_longs {
        if remaining_bits_per_value >= remaining_bits_per_long {
            remaining_bits_per_value -= remaining_bits_per_long;
            tmp[tmp_idx] |= (longs[idx] >> remaining_bits_per_value) & mask_remaining;
            tmp_idx += 1;
            if remaining_bits_per_value == 0 {
                idx += 1;
                remaining_bits_per_value = bpv;
            }
        } else {
            let mask1 = lane_mask(p, remaining_bits_per_value);
            let mask2 = lane_mask(p, remaining_bits_per_long - remaining_bits_per_value);
            tmp[tmp_idx] |= (longs[idx] & mask1) << (remaining_bits_per_long - remaining_bits_per_value);
            idx += 1;
            remaining_bits_per_value = bpv - remaining_bits_per_long + remaining_bits_per_value;
            tmp[tmp_idx] |= (longs[idx] >> remaining_bits_per_value) & mask2;
            tmp_idx += 1;
        }
    }
    for t in &tmp {
        out.write_le_i64(*t as i64);
    }
}

/// ForUtil.decode: the exact inverse of `encode` for one block of 128
/// values. Reads bpv*2 little-endian longs.
pub fn decode(bits_per_value: u32, input: &mut ByteSliceInput, longs: &mut [u64]) -> Result<()> {
    let bpv = bits_per_value;
    if bpv == 0 || bpv > 32 || longs.len() < BLOCK_SIZE {
        return Err(CorruptIndex::msg(input.position(), format!("invalid bitsPerValue {bpv}")));
    }
    let longs = &mut longs[..BLOCK_SIZE];
    let p = primitive_size(bpv);
    let num_longs = BLOCK_SIZE * p as usize / 64;
    let mut tmp = vec![0u64; (bpv * 2) as usize];
    for t in tmp.iter_mut() {
        *t = input.read_le_i64()? as u64;
    }

    let mask = lane_mask(p, bpv);
    let mut idx = 0;
    let mut shift = (p - bpv) as i32;
    while shift >= 0 {
        for t in tmp.iter() {
            longs[idx] = (*t >> shift) & mask;
            idx += 1;
        }
        shift -= bpv as i32;
    }

    let remaining_bits_per_long = (shift + bpv as i32) as u32;
    let mut tmp_idx = 0;
    let mut remaining_bits_per_value = bpv;
    let mut current = 0u64;
    while idx < num_longs {
        if remaining_bits_per_value >= remaining_bits_per_long {
            remaining_bits_per_value -= remaining_bits_per_long;
            current |= (tmp[tmp_idx] & lane_mask(p, remaining_bits_per_long)) << remaining_bits_per_value;
            tmp_idx += 1;
            if remaining_bits_per_value == 0 {
                longs[idx] = current;
                current = 0;
                idx += 1;
                remaining_bits_per_value = bpv;
            }
        } else {
            let take = remaining_bits_per_value;
            let rest = remaining_bits_per_long - take;
            current |= (tmp[tmp_idx] >> rest) & lane_mask(p, take);
            longs[idx] = current;
            current = 0;
            idx += 1;
            remaining_bits_per_value = bpv - rest;
            current |= (tmp[tmp_idx] & lane_mask(p, rest)) << remaining_bits_per_value;
            tmp_idx += 1;
        }
    }

    match p {
        8 => expand8(longs),
        16 => expand16(longs),
        _ => expand32(longs),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(bpv: u32, seed: u64) -> Vec<u64> {
        let mask = if bpv == 64 { u64::MAX } else { (1u64 << bpv) - 1 };
        let mut x = seed;
        (0..BLOCK_SIZE * 2)
            .map(|_| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (x >> 7) & mask
            })
            .collect()
    }

    #[test]
    fn round_trips_every_width() {
        for bpv in 1..=32 {
            let values = sample(bpv, bpv as u64);
            let mut packed = values.clone();
            let mut out = Output::new();
            encode(&mut packed, bpv, &mut out);
            let bytes = out.buf;
            assert_eq!(bytes.len(), 2 * num_bytes(bpv), "bpv {bpv}");
            let mut input = ByteSliceInput::new(&bytes);
            let mut decoded = vec![0u64; BLOCK_SIZE * 2];
            decode(bpv, &mut input, &mut decoded[..BLOCK_SIZE]).unwrap();
            decode(bpv, &mut input, &mut decoded[BLOCK_SIZE..]).unwrap();
            assert_eq!(decoded, values, "bpv {bpv}");
        }
    }

    #[test]
    fn eight_bit_lanes_follow_the_collapse_order() {
        // bpv 8 is a plain collapse: long i holds values i, 16+i, ..., 112+i
        // from its high byte down
        let values: Vec<u64> = (0..BLOCK_SIZE as u64).collect();
        let mut packed = values.clone();
        let mut out = Output::new();
        encode(&mut packed, 8, &mut out);
        let bytes = out.buf;
        let first = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        assert_eq!(first, 0x00_10_20_30_40_50_60_70);
    }
}
