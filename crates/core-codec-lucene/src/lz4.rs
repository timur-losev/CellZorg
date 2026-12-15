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
