// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/DocValuesForUtil.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesEncoder.java
//
// The numeric block encoding of the TSDB doc-values formats (ES87TSDB,
// ES819TSDB): a block of numericBlockSize longs is delta-, offset- and
// GCD-reduced (each step only when it pays), then bit-packed; a token vint
// (bitsPerValue << 3 | delta 0x04 | offset 0x02 | gcd 0x01) leads and the
// steps' parameters trail, innermost first (gcd - 2, min, first delta).
// Ordinal blocks have their own run / two-run / cycle / bit-packed layouts.
//
// Contract notes: arithmetic wraps as Java long arithmetic does (a block
// whose range overflows keeps no offset); values above 24 bits are not
// FOR-packed but written as 4-byte-paired, 5/6/7-byte little-endian or
// whole longs.
// JVM artifact: DocValuesForUtil's lazily allocated byte scratch buffer
// (ByteUtils.writeLongLE into overlapping 8-byte windows) is replaced by
// writing each value's low bytes directly, which yields the same bytes.

use core_codec_lucene::dv_writer::gcd;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::{CorruptIndex, Result};

use crate::es_for_util;

const BITS_IN_FOUR_BYTES: u32 = 32;
const BITS_IN_FIVE_BYTES: u32 = 40;
const BITS_IN_SIX_BYTES: u32 = 48;
const BITS_IN_SEVEN_BYTES: u32 = 56;

/// PackedInts.unsignedBitsRequired
fn unsigned_bits_required(bits: u64) -> u32 {
    (64 - bits.leading_zeros()).max(1)
}

/// DocValuesForUtil.roundBits: widths above 24 bits round up to whole bytes
/// (4 to 8).
pub fn round_bits(bits_per_value: u32) -> u32 {
    if bits_per_value > 24 && bits_per_value <= 32 {
        BITS_IN_FOUR_BYTES
    } else if bits_per_value > 32 && bits_per_value <= BITS_IN_FIVE_BYTES {
        BITS_IN_FIVE_BYTES
    } else if bits_per_value > BITS_IN_FIVE_BYTES && bits_per_value <= BITS_IN_SIX_BYTES {
        BITS_IN_SIX_BYTES
    } else if bits_per_value > BITS_IN_SIX_BYTES && bits_per_value <= BITS_IN_SEVEN_BYTES {
        BITS_IN_SEVEN_BYTES
    } else if bits_per_value > BITS_IN_SEVEN_BYTES {
        64
    } else {
        bits_per_value
    }
}

/// DocValuesForUtil: packing of a block of `block_size` values (a multiple
/// of 128).
#[derive(Clone, Copy, Debug)]
pub struct DocValuesForUtil {
    block_size: usize,
}

impl DocValuesForUtil {
    pub fn new(numeric_block_size: usize) -> Self {
        debug_assert!(numeric_block_size >= es_for_util::BLOCK_SIZE && numeric_block_size % es_for_util::BLOCK_SIZE == 0);
        DocValuesForUtil { block_size: numeric_block_size }
    }

    pub fn encode(&self, values: &mut [u64], bits_per_value: u32, out: &mut Output) {
        if bits_per_value <= 24 {
            es_for_util::encode(values, bits_per_value, out);
        } else if bits_per_value <= 32 {
            for k in 0..self.block_size >> es_for_util::BLOCK_SIZE_SHIFT {
                let block = &mut values[k * es_for_util::BLOCK_SIZE..(k + 1) * es_for_util::BLOCK_SIZE];
                // collapse32: value i paired with value 64 + i in one long
                for i in 0..64 {
                    block[i] = (block[i] << 32) | block[64 + i];
                }
                for v in &block[..es_for_util::BLOCK_SIZE / 2] {
                    out.write_le_i64(*v as i64);
                }
            }
        } else if matches!(bits_per_value, BITS_IN_FIVE_BYTES | BITS_IN_SIX_BYTES | BITS_IN_SEVEN_BYTES) {
            let bytes_per_value = (bits_per_value / 8) as usize;
            for v in values.iter() {
                out.write_bytes(&v.to_le_bytes()[..bytes_per_value]);
            }
        } else {
            debug_assert!(bits_per_value > 56);
            for v in values.iter() {
                out.write_le_i64(*v as i64);
            }
        }
    }

    pub fn decode(&self, bits_per_value: u32, input: &mut ByteSliceInput, out: &mut [u64]) -> Result<()> {
        if bits_per_value <= 24 {
            for block in out[..self.block_size].chunks_exact_mut(es_for_util::BLOCK_SIZE) {
                es_for_util::decode(bits_per_value, input, block)?;
            }
        } else if bits_per_value <= 32 {
            for block in out[..self.block_size].chunks_exact_mut(es_for_util::BLOCK_SIZE) {
                for v in block[..es_for_util::BLOCK_SIZE / 2].iter_mut() {
                    *v = input.read_le_i64()? as u64;
                }
                // expand32
                for i in 0..64 {
                    let l = block[i];
                    block[i] = l >> 32;
                    block[64 + i] = l & 0xFFFF_FFFF;
                }
            }
        } else if matches!(bits_per_value, BITS_IN_FIVE_BYTES | BITS_IN_SIX_BYTES | BITS_IN_SEVEN_BYTES) {
            let bytes_per_value = (bits_per_value / 8) as usize;
            let mask = (1u64 << bits_per_value) - 1;
            for v in out[..self.block_size].iter_mut() {
                let mut le = [0u8; 8];
                le[..bytes_per_value].copy_from_slice(input.read_bytes(bytes_per_value)?);
                *v = u64::from_le_bytes(le) & mask;
            }
        } else if bits_per_value <= 64 {
            for v in out[..self.block_size].iter_mut() {
                *v = input.read_le_i64()? as u64;
            }
        } else {
            return Err(CorruptIndex::msg(input.position(), format!("invalid bitsPerValue {bits_per_value}")));
        }
        Ok(())
    }
}

/// DataInput.readZLong: a zigzag vlong of up to 10 bytes (the signed
/// readVLong variant, unlike the 9-byte positive one).
pub(crate) fn read_zlong(input: &mut ByteSliceInput) -> Result<i64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let b = input.read_u8()?;
        if shift == 63 && b > 1 {
            return Err(CorruptIndex::msg(input.position(), "invalid vLong"));
        }
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 63 {
            return Err(CorruptIndex::msg(input.position(), "invalid vLong"));
        }
    }
    Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
}

/// TSDBDocValuesEncoder
#[derive(Clone, Copy, Debug)]
pub struct TsdbDocValuesEncoder {
    for_util: DocValuesForUtil,
    numeric_block_size: usize,
}

impl TsdbDocValuesEncoder {
    pub fn new(numeric_block_size: usize) -> Self {
        TsdbDocValuesEncoder { for_util: DocValuesForUtil::new(numeric_block_size), numeric_block_size }
    }

    pub fn block_size(&self) -> usize {
        self.numeric_block_size
    }

    /// encode: delta-coding, offset removal, GCD factorization and bit
    /// packing. `values` (numericBlockSize longs) is consumed as scratch.
    pub fn encode(&self, values: &mut [i64], out: &mut Output) {
        debug_assert_eq!(values.len(), self.numeric_block_size);
        self.delta_encode(0, 0, values, out);
    }

    fn delta_encode(&self, token: u32, token_bits: u32, values: &mut [i64], out: &mut Output) {
        let n = self.numeric_block_size;
        let (mut gts, mut lts) = (0, 0);
        for i in 1..n {
            if values[i] > values[i - 1] {
                gts += 1;
            } else if values[i] < values[i - 1] {
                lts += 1;
            }
        }
        let do_delta = (gts == 0 && lts >= 2) || (lts == 0 && gts >= 2);
        let mut first = 0i64;
        let token = if do_delta {
            for i in (1..n).rev() {
                values[i] = values[i].wrapping_sub(values[i - 1]);
            }
            // in[0] keeps the first delta rather than 0, so that a minimum
            // interval between values can still be factored out
            first = values[0].wrapping_sub(values[1]);
            values[0] = values[1];
            (token << 1) | 1
        } else {
            token << 1
        };
        self.remove_offset(token, token_bits + 1, values, out);
        if do_delta {
            out.write_zlong(first);
        }
    }

    fn remove_offset(&self, token: u32, token_bits: u32, values: &mut [i64], out: &mut Output) {
        let mut min = i64::MAX;
        let mut max = i64::MIN;
        for &l in values.iter() {
            min = min.min(l);
            max = max.max(l);
        }
        if max.wrapping_sub(min) < 0 {
            // overflow
            min = 0;
        } else if min > 0 && min < ((max as u64) >> 2) as i64 {
            // removing the offset is unlikely to save bits per value
            min = 0;
        }
        let token = if min != 0 {
            for v in values.iter_mut() {
                *v = v.wrapping_sub(min);
            }
            (token << 1) | 1
        } else {
            token << 1
        };
        self.gcd_encode(token, token_bits + 1, values, out);
        if min != 0 {
            out.write_zlong(min);
        }
    }

    fn gcd_encode(&self, token: u32, token_bits: u32, values: &mut [i64], out: &mut Output) {
        let mut g = 0i64;
        for &l in values.iter() {
            g = gcd(g, l);
            if g == 1 {
                break;
            }
        }
        // Long.compareUnsigned(gcd, 1) > 0
        let do_gcd = (g as u64) > 1;
        let token = if do_gcd {
            for v in values.iter_mut() {
                *v = v.wrapping_div(g);
            }
            (token << 1) | 1
        } else {
            token << 1
        };
        self.for_encode(token, token_bits + 1, values, out);
        if do_gcd {
            out.write_vlong(g.wrapping_sub(2) as u64);
        }
    }

    fn for_encode(&self, token: u32, token_bits: u32, values: &mut [i64], out: &mut Output) {
        let or = values.iter().fold(0u64, |acc, &l| acc | l as u64);
        let bits_per_value = if or == 0 { 0 } else { round_bits(unsigned_bits_required(or)) };
        out.write_vint((bits_per_value << token_bits) | token);
        if bits_per_value > 0 {
            let mut unsigned: Vec<u64> = values.iter().map(|&v| v as u64).collect();
            self.for_util.encode(&mut unsigned, bits_per_value, out);
        }
    }

    /// encodeOrdinals: a block of ordinals as a single run (header 0 trailing
    /// ones), two runs (1), bit-packed (2) or a repeating cycle (3).
    pub fn encode_ordinals(&self, values: &mut [i64], out: &mut Output, bits_per_ord: u32) {
        debug_assert_eq!(values.len(), self.numeric_block_size);
        let len = values.len();
        let mut num_runs = 1;
        let first_value = values[0];
        let mut previous_value = first_value;
        let mut cyclic = false;
        let mut cycle_length: i64 = 0;
        for i in 1..len {
            let current = values[i];
            if previous_value != current {
                num_runs += 1;
            }
            if current == first_value && cycle_length != -1 {
                if cycle_length == 0 {
                    cycle_length = i as i64;
                } else if cycle_length == 1 || i as i64 % cycle_length != 0 {
                    cycle_length = -1;
                }
            }
            previous_value = current;
        }
        let max_cycle_length = (len / 4) as i64;
        if num_runs > 2 && cycle_length > 1 && cycle_length <= max_cycle_length {
            cyclic = true;
            let c = cycle_length as usize;
            for i in c..len {
                if values[i] != values[i - c] {
                    cyclic = false;
                    break;
                }
            }
        }
        if num_runs == 1 && bits_per_ord < 63 {
            out.write_vlong((values[0] << 1) as u64);
        } else if num_runs == 2 && bits_per_ord < 62 {
            out.write_vlong(((values[0] << 2) | 0b01) as u64);
            let mut first_run_len = len;
            for i in 1..len {
                if values[i] != values[0] {
                    first_run_len = i;
                    break;
                }
            }
            out.write_vint(first_run_len as u32);
            out.write_zlong(values[len - 1].wrapping_sub(values[0]));
        } else if cyclic {
            out.write_vlong(((cycle_length << 4) | 0b0111) as u64);
            for v in &values[..cycle_length as usize] {
                out.write_vlong(*v as u64);
            }
        } else {
            out.write_vlong(0b11);
            let mut unsigned: Vec<u64> = values.iter().map(|&v| v as u64).collect();
            self.for_util.encode(&mut unsigned, bits_per_ord, out);
        }
    }

    pub fn decode_ordinals(&self, input: &mut ByteSliceInput, out: &mut [i64], bits_per_ord: u32) -> Result<()> {
        let n = self.numeric_block_size;
        let mut v1 = input.read_vlong()? as u64;
        let encoding = (!v1).trailing_zeros();
        v1 = v1.checked_shr(encoding + 1).unwrap_or(0);
        match encoding {
            0 => out[..n].fill(v1 as i64),
            1 => {
                let run_len = input.read_vint()? as usize;
                if run_len > n {
                    return Err(CorruptIndex::msg(input.position(), format!("run length {run_len} above the block size")));
                }
                let v2 = (v1 as i64).wrapping_add(read_zlong(input)?);
                out[..run_len].fill(v1 as i64);
                out[run_len..n].fill(v2);
            }
            2 => {
                let mut unsigned = vec![0u64; n];
                self.for_util.decode(bits_per_ord, input, &mut unsigned)?;
                for (o, u) in out[..n].iter_mut().zip(unsigned) {
                    *o = u as i64;
                }
            }
            3 => {
                let cycle_length = v1 as usize;
                if cycle_length == 0 || cycle_length > n {
                    return Err(CorruptIndex::msg(input.position(), format!("cycle length {cycle_length} out of range")));
                }
                for o in out[..cycle_length].iter_mut() {
                    *o = input.read_vlong()?;
                }
                for i in cycle_length..n {
                    out[i] = out[i - cycle_length];
                }
            }
            other => {
                return Err(CorruptIndex::msg(input.position(), format!("unknown ordinal block encoding {other}")));
            }
        }
        Ok(())
    }

    /// decode: the inverse of `encode`.
    pub fn decode(&self, input: &mut ByteSliceInput, out: &mut [i64]) -> Result<()> {
        let n = self.numeric_block_size;
        let token = input.read_vint()? as u32;
        let bits_per_value = token >> 3;
        if bits_per_value != 0 {
            let mut unsigned = vec![0u64; n];
            self.for_util.decode(bits_per_value, input, &mut unsigned)?;
            for (o, u) in out[..n].iter_mut().zip(unsigned) {
                *o = u as i64;
            }
        } else {
            out[..n].fill(0);
        }
        if token & 0x07 != 0 {
            if token & 0x01 != 0 {
                let g = 2i64.wrapping_add(input.read_vlong()?);
                for v in out[..n].iter_mut() {
                    *v = v.wrapping_mul(g);
                }
            }
            if token & 0x02 != 0 {
                let min = read_zlong(input)?;
                for v in out[..n].iter_mut() {
                    *v = v.wrapping_add(min);
                }
            }
            if token & 0x04 != 0 {
                let first = read_zlong(input)?;
                out[0] = out[0].wrapping_add(first);
                let mut sum = 0i64;
                for v in out[..n].iter_mut() {
                    sum = sum.wrapping_add(*v);
                    *v = sum;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(values: &[i64]) -> Vec<u8> {
        let enc = TsdbDocValuesEncoder::new(values.len());
        let mut scratch = values.to_vec();
        let mut out = Output::new();
        enc.encode(&mut scratch, &mut out);
        let mut decoded = vec![0i64; values.len()];
        let mut input = ByteSliceInput::new(&out.buf);
        enc.decode(&mut input, &mut decoded).unwrap();
        assert_eq!(decoded, values);
        assert_eq!(input.remaining(), 0);
        out.buf
    }

    #[test]
    fn constant_block_is_a_single_offset() {
        // no delta (no change), offset 42, nothing left to pack: token 0b010
        let bytes = round_trip(&[42; 128]);
        assert_eq!(bytes, vec![0b010, 84]);
    }

    #[test]
    fn monotonic_timestamps_delta_and_offset() {
        let values: Vec<i64> = (0..128).map(|i| 1_700_000_000_000 + i * 1000).collect();
        let bytes = round_trip(&values);
        // delta (all deltas 1000, in[0] set to in[1]), then the offset 1000
        // leaves zeros: no gcd, nothing to pack
        assert_eq!(bytes[0], 0b110);
    }

    #[test]
    fn round_trips_mixed_shapes() {
        let mut x = 7u64;
        let mut rnd = || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            x
        };
        for bits in [1u32, 7, 24, 25, 33, 41, 49, 57, 63, 64] {
            let values: Vec<i64> = (0..128)
                .map(|_| {
                    let v = rnd();
                    if bits == 64 { v as i64 } else { (v & ((1u64 << bits) - 1)) as i64 }
                })
                .collect();
            round_trip(&values);
            let neg: Vec<i64> = values.iter().map(|v| v.wrapping_neg()).collect();
            round_trip(&neg);
        }
        round_trip(&[i64::MIN; 128]);
        let mut extremes = vec![i64::MAX; 128];
        extremes[5] = i64::MIN;
        round_trip(&extremes);
        let large: Vec<i64> = (0..512).map(|i| i * 3).collect();
        round_trip(&large);
    }

    #[test]
    fn ordinal_layouts_round_trip() {
        let enc = TsdbDocValuesEncoder::new(128);
        let cases: Vec<Vec<i64>> = vec![
            vec![5; 128],
            (0..128).map(|i| if i < 40 { 3 } else { 9 }).collect(),
            (0..128).map(|i| (i % 4) as i64).collect(),
            (0..128).map(|i| (i * i % 16) as i64).collect(),
        ];
        let expected_headers = [10u8, 13, 0b0100_0111, 0b11];
        for (values, header) in cases.iter().zip(expected_headers) {
            let mut scratch = values.clone();
            let mut out = Output::new();
            enc.encode_ordinals(&mut scratch, &mut out, 4);
            assert_eq!(out.buf[0], header);
            let mut decoded = vec![0i64; 128];
            let mut input = ByteSliceInput::new(&out.buf);
            enc.decode_ordinals(&mut input, &mut decoded, 4).unwrap();
            assert_eq!(&decoded, values);
            assert_eq!(input.remaining(), 0);
        }
    }
}
