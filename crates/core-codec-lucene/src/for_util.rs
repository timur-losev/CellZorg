// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/ForUtil.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/PForUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// FOR bit-packing of 256-int blocks (Lucene104 layout: values collapsed into
// 8/16/32-bit SIMD lanes, packed by whole-register shifts), and PFOR (FOR plus
// byte-addressed patch exceptions) used for freq blocks.
//
// JVM artifact note: Lucene's decode side is generated per-bpv code driven by
// PostingDecodingUtil for SIMD; the on-disk layout is fully defined by the
// generic encode loop, so this port implements decode as its exact inverse.

use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const BLOCK_SIZE: usize = 256;

fn primitive_size(bits_per_value: u32) -> u32 {
    if bits_per_value <= 8 {
        8
    } else if bits_per_value <= 16 {
        16
    } else {
        32
    }
}

/// Replicate a `bits`-wide mask into every `p`-bit lane of a u32.
fn lane_mask(p: u32, bits: u32) -> u32 {
    if bits == 0 {
        return 0;
    }
    let one = if bits >= p { (1u64 << p) - 1 } else { (1u64 << bits) - 1 } as u32;
    match p {
        8 => one * 0x0101_0101,
        16 => one * 0x0001_0001,
        _ => one,
    }
}

fn expand8(arr: &mut [u32; BLOCK_SIZE]) {
    for i in 0..64 {
        let l = arr[i];
        arr[i] = (l >> 24) & 0xFF;
        arr[64 + i] = (l >> 16) & 0xFF;
        arr[128 + i] = (l >> 8) & 0xFF;
        arr[192 + i] = l & 0xFF;
    }
}

fn expand16(arr: &mut [u32; BLOCK_SIZE]) {
    for i in 0..128 {
        let l = arr[i];
        arr[i] = (l >> 16) & 0xFFFF;
        arr[128 + i] = l & 0xFFFF;
    }
}

fn collapse8(arr: &mut [u32; BLOCK_SIZE]) {
    for i in 0..64 {
        arr[i] = (arr[i] << 24) | (arr[64 + i] << 16) | (arr[128 + i] << 8) | arr[192 + i];
    }
}

fn collapse16(arr: &mut [u32; BLOCK_SIZE]) {
    for i in 0..128 {
        arr[i] = (arr[i] << 16) | arr[128 + i];
    }
}

/// Number of bytes a packed block occupies on disk (ForUtil.numBytes).
pub fn num_bytes(bits_per_value: u32) -> usize {
    bits_per_value as usize * 8 * 4 // bitsPerValue*8 ints of 4 bytes
}

/// ForUtil.encode: pack 256 values of `bpv` bits. Mutates `values` (collapse).
pub fn encode(values: &mut [u32; BLOCK_SIZE], bpv: u32, out: &mut Vec<u8>) {
    let p = primitive_size(bpv);
    match p {
        8 => collapse8(values),
        16 => collapse16(values),
        _ => {}
    }
    let num_ints = BLOCK_SIZE * p as usize / 32;
    let num_ints_per_shift = (bpv * 8) as usize;
    let mut tmp = vec![0u32; num_ints_per_shift];

    let mut idx = 0;
    let mut shift = (p - bpv) as i32;
    for t in tmp.iter_mut() {
        *t = values[idx] << shift;
        idx += 1;
    }
    shift -= bpv as i32;
    while shift >= 0 {
        for t in tmp.iter_mut() {
            *t |= values[idx] << shift;
            idx += 1;
        }
        shift -= bpv as i32;
    }

    let remaining_bits_per_int = (shift + bpv as i32) as u32;
    let mask_remaining = lane_mask(p, remaining_bits_per_int);
    let mut tmp_idx = 0;
    let mut remaining_bits_per_value = bpv;
    while idx < num_ints {
        if remaining_bits_per_value >= remaining_bits_per_int {
            remaining_bits_per_value -= remaining_bits_per_int;
            tmp[tmp_idx] |= (values[idx] >> remaining_bits_per_value) & mask_remaining;
            tmp_idx += 1;
            if remaining_bits_per_value == 0 {
                idx += 1;
                remaining_bits_per_value = bpv;
            }
        } else {
            let mask1 = lane_mask(p, remaining_bits_per_value);
            let mask2 = lane_mask(p, remaining_bits_per_int - remaining_bits_per_value);
            tmp[tmp_idx] |= (values[idx] & mask1) << (remaining_bits_per_int - remaining_bits_per_value);
            idx += 1;
            remaining_bits_per_value = bpv - remaining_bits_per_int + remaining_bits_per_value;
            tmp[tmp_idx] |= (values[idx] >> remaining_bits_per_value) & mask2;
            tmp_idx += 1;
        }
    }
    for t in &tmp {
        out.extend_from_slice(&t.to_le_bytes()); // Lucene 9+ writeInt is LE
    }
}

/// ForUtil.decode: exact inverse of `encode`. Reads bpv*8 LE u32s from input.
pub fn decode(input: &mut ByteSliceInput, bpv: u32, values: &mut [u32; BLOCK_SIZE]) -> Result<()> {
    if bpv == 0 || bpv > 32 {
        return Err(CorruptIndex::msg(input.position(), format!("invalid bitsPerValue {bpv}")));
    }
    let p = primitive_size(bpv);
    let num_ints = BLOCK_SIZE * p as usize / 32;
    let num_ints_per_shift = (bpv * 8) as usize;
    let mut tmp = vec![0u32; num_ints_per_shift];
    for t in tmp.iter_mut() {
        *t = input.read_le_u32()?;
    }

    let mask = lane_mask(p, bpv);
    let mut idx = 0;
    let mut shift = (p - bpv) as i32;
    while shift >= 0 {
        for t in tmp.iter() {
            values[idx] = (*t >> shift) & mask;
            idx += 1;
        }
        shift -= bpv as i32;
    }

    let remaining_bits_per_int = (shift + bpv as i32) as u32;
    let mut tmp_idx = 0;
    let mut remaining_bits_per_value = bpv;
    let mut current: u32 = 0;
    while idx < num_ints {
        if remaining_bits_per_value >= remaining_bits_per_int {
            remaining_bits_per_value -= remaining_bits_per_int;
            current |= (tmp[tmp_idx] & lane_mask(p, remaining_bits_per_int)) << remaining_bits_per_value;
            tmp_idx += 1;
            if remaining_bits_per_value == 0 {
                values[idx] = current;
                current = 0;
                idx += 1;
                remaining_bits_per_value = bpv;
            }
        } else {
            let take = remaining_bits_per_value;
            let rest = remaining_bits_per_int - take;
            current |= (tmp[tmp_idx] >> rest) & lane_mask(p, take);
            values[idx] = current;
            current = 0;
            idx += 1;
            remaining_bits_per_value = bpv - rest;
            current |= (tmp[tmp_idx] & lane_mask(p, rest)) << remaining_bits_per_value;
            tmp_idx += 1;
        }
    }

    match p {
        8 => expand8(values),
        16 => expand16(values),
        _ => {}
    }
    Ok(())
}

/// PForUtil.encode: pick patched bits-per-value allowing up to 7 exceptions
/// (each stored as an (index, high-bits) byte pair after the body).
/// Mutates `values` (patching + FOR collapse).
pub fn pfor_encode(values: &mut [u32; BLOCK_SIZE], out: &mut Vec<u8>) {
    const MAX_EXCEPTIONS: u32 = 7;
    let mut histogram = [0u32; 33];
    let mut max_bits = 0u32;
    for v in values.iter() {
        let bits = 32 - v.leading_zeros();
        histogram[bits as usize] += 1;
        max_bits = max_bits.max(bits);
    }
    let min_bits = max_bits.saturating_sub(8);
    let mut cumulative_exceptions = 0u32;
    let mut patched_bits = max_bits;
    let mut num_exceptions = 0u32;
    let mut b = max_bits as i32;
    while b >= min_bits as i32 {
        if cumulative_exceptions > MAX_EXCEPTIONS {
            break;
        }
        patched_bits = b as u32;
        num_exceptions = cumulative_exceptions;
        cumulative_exceptions += histogram[b as usize];
        b -= 1;
    }
    let max_unpatched: u32 = if patched_bits >= 32 { u32::MAX } else { (1u32 << patched_bits) - 1 };
    let mut exceptions: Vec<u8> = Vec::with_capacity(num_exceptions as usize * 2);
    if num_exceptions > 0 {
        for (i, v) in values.iter_mut().enumerate() {
            if *v > max_unpatched {
                exceptions.push(i as u8);
                exceptions.push((*v >> patched_bits) as u8);
                *v &= max_unpatched;
            }
        }
        debug_assert_eq!(exceptions.len() as u32, num_exceptions * 2);
    }
    let all_equal = values.iter().all(|v| *v == values[0]);
    if all_equal && max_bits <= 8 {
        for k in (1..exceptions.len()).step_by(2) {
            exceptions[k] = ((exceptions[k] as u32) << patched_bits) as u8;
        }
        out.push((num_exceptions << 5) as u8);
        let mut t = crate::output_vec();
        t.write_vint(values[0]);
        out.extend_from_slice(&t.buf);
    } else {
        out.push(((num_exceptions << 5) | patched_bits) as u8);
        encode(values, patched_bits, out);
    }
    out.extend_from_slice(&exceptions);
}

/// PForUtil.decode: token byte (numExceptions<<5 | bpv), FOR body or
/// all-equal vint, then (index, highBits) byte pairs.
pub fn pfor_decode(input: &mut ByteSliceInput, values: &mut [u32; BLOCK_SIZE]) -> Result<()> {
    let token = input.read_u8()? as u32;
    let bpv = token & 0x1f;
    if bpv == 0 {
        let v = input.read_vint()? as u32;
        values.fill(v);
    } else {
        decode(input, bpv, values)?;
    }
    let num_exceptions = token >> 5;
    for _ in 0..num_exceptions {
        let pos = input.read_u8()? as usize;
        let high = input.read_u8()? as u32;
        values[pos] |= high << bpv;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pfor_round_trip() {
        let mut seed = 0xdeadbeefu64;
        for case in 0..200u32 {
            let mut values = [0u32; BLOCK_SIZE];
            for v in values.iter_mut() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *v = ((seed >> 33) as u32) % (1 + case * 97);
            }
            // sprinkle outliers to force exceptions
            for k in 0..(case % 9) as usize {
                values[(k * 31) % BLOCK_SIZE] = u32::MAX >> (case % 3);
            }
            let original = values;
            let mut buf = Vec::new();
            pfor_encode(&mut values, &mut buf);
            let mut input = ByteSliceInput::new(&buf);
            let mut decoded = [0u32; BLOCK_SIZE];
            pfor_decode(&mut input, &mut decoded).expect("decode");
            assert_eq!(original[..], decoded[..], "case={case}");
            assert_eq!(input.remaining(), 0, "case={case} trailing bytes");
        }
    }

    #[test]
    fn round_trip_all_bit_widths() {
        for bpv in 1..=32u32 {
            let max: u64 = if bpv == 32 { u32::MAX as u64 } else { (1u64 << bpv) - 1 };
            let mut values = [0u32; BLOCK_SIZE];
            let mut seed = 0x9e3779b97f4a7c15u64 ^ (bpv as u64);
            for v in values.iter_mut() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *v = (seed >> 33) as u32 & max as u32;
            }
            let original = values;
            let mut buf = Vec::new();
            encode(&mut values, bpv, &mut buf);
            assert_eq!(buf.len(), num_bytes(bpv), "bpv={bpv}");
            let mut input = ByteSliceInput::new(&buf);
            let mut decoded = [0u32; BLOCK_SIZE];
            decode(&mut input, bpv, &mut decoded).expect("decode");
            assert_eq!(original[..], decoded[..], "bpv={bpv}");
        }
    }
}
