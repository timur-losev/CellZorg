// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsReader.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/PostingsUtil.java
//   lucene/core/src/java/org/apache/lucene/util/GroupVIntUtil.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Postings lists from the .doc file (docs + freqs).
// Spike limitation: docFreq >= 128 (bit-packed full blocks + skip data) is not
// implemented yet and returns an explicit error.

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::{FieldInfo, IndexOptions};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const DOC_CODEC: &str = "Lucene104PostingsWriterDoc";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;
pub const BLOCK_SIZE: i32 = 256;

#[derive(Debug, Default, Clone)]
pub struct IntBlockTermState {
    pub doc_freq: i32,
    pub total_term_freq: i64,
    pub doc_start_fp: i64,
    pub pos_start_fp: i64,
    pub pay_start_fp: i64,
    pub singleton_doc_id: i32,
    pub last_pos_block_offset: i64,
}

fn subsumes_positions(o: IndexOptions) -> bool {
    matches!(
        o,
        IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
    )
}

fn has_freqs(o: IndexOptions) -> bool {
    !matches!(o, IndexOptions::None | IndexOptions::Docs)
}

/// Lucene104PostingsReader.decodeTerm. `absolute` resets the FP accumulators
/// (true for the first term of a freshly loaded block).
pub fn decode_term(
    meta: &mut ByteSliceInput,
    info: &FieldInfo,
    state: &mut IntBlockTermState,
    absolute: bool,
) -> Result<()> {
    if absolute {
        state.doc_start_fp = 0;
        state.pos_start_fp = 0;
        state.pay_start_fp = 0;
    }
    let l = meta.read_vlong()?;
    if l & 1 == 0 {
        state.doc_start_fp += (l as u64 >> 1) as i64;
        if state.doc_freq == 1 {
            state.singleton_doc_id = meta.read_vint()?;
        } else {
            state.singleton_doc_id = -1;
        }
    } else {
        if absolute || state.singleton_doc_id == -1 {
            return Err(CorruptIndex::msg(meta.position(), "invalid singleton delta"));
        }
        state.singleton_doc_id += zigzag_decode((l as u64 >> 1) as i64) as i32;
    }

    if subsumes_positions(info.index_options) {
        state.pos_start_fp += meta.read_vlong()?;
        if info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets
            || info.store_payloads
        {
            state.pay_start_fp += meta.read_vlong()?;
        }
        state.last_pos_block_offset = if state.total_term_freq > BLOCK_SIZE as i64 {
            meta.read_vlong()?
        } else {
            -1
        };
    }
    Ok(())
}

fn zigzag_decode(v: i64) -> i64 {
    ((v as u64 >> 1) as i64) ^ -(v & 1)
}

/// Validate the .doc file header (whole virtual file) and return the payload.
pub fn check_doc_file<'a>(
    doc: &'a [u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<&'a [u8]> {
    codec_util::check_footer(doc)?;
    let mut input = ByteSliceInput::new(doc);
    codec_util::check_index_header(
        &mut input,
        DOC_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    Ok(doc)
}

/// Decode (docID, freq) pairs for one term. Supports docFreq < BLOCK_SIZE
/// (group-varint remainder) and the docFreq == 1 singleton fast path.
pub fn read_postings(
    doc_file: &[u8],
    info: &FieldInfo,
    state: &IntBlockTermState,
) -> Result<Vec<(i32, i32)>> {
    if state.doc_freq == 1 {
        let freq = state.total_term_freq.max(1) as i32;
        return Ok(vec![(state.singleton_doc_id, freq)]);
    }
    if state.doc_freq >= BLOCK_SIZE {
        return Err(CorruptIndex::msg(
            0,
            format!(
                "docFreq {} >= BLOCK_SIZE: packed-block decoding not implemented in spike",
                state.doc_freq
            ),
        ));
    }
    let mut input = ByteSliceInput::new(doc_file);
    input.seek(state.doc_start_fp as usize)?;

    let n = state.doc_freq as usize;
    let mut deltas = vec![0i32; n];
    read_group_vints(&mut input, &mut deltas)?;

    let index_has_freq = has_freqs(info.index_options);
    let mut out = Vec::with_capacity(n);
    let mut doc = -1i32; // prevDocID starts at -1
    for d in deltas {
        let (delta, freq) = if index_has_freq {
            let freq_bit = d & 1;
            let delta = (d as u32 >> 1) as i32;
            let freq = if freq_bit == 1 { 1 } else { input.read_vint()? };
            (delta, freq)
        } else {
            (d, 1)
        };
        doc += delta;
        out.push((doc, freq));
    }
    Ok(out)
}

/// GroupVIntUtil.readGroupVInts: groups of 4 (flag byte, then 1..4 LE bytes
/// per value, widths from flag bits hi->lo), remainder as plain vints.
pub fn read_group_vints(input: &mut ByteSliceInput, dst: &mut [i32]) -> Result<()> {
    let limit = dst.len();
    let mut i = 0;
    while i + 4 <= limit {
        let flag = input.read_u8()? as usize;
        dst[i] = read_int_in_group(input, flag >> 6)?;
        dst[i + 1] = read_int_in_group(input, (flag >> 4) & 0x03)?;
        dst[i + 2] = read_int_in_group(input, (flag >> 2) & 0x03)?;
        dst[i + 3] = read_int_in_group(input, flag & 0x03)?;
        i += 4;
    }
    while i < limit {
        dst[i] = input.read_vint()?;
        i += 1;
    }
    Ok(())
}

fn read_int_in_group(input: &mut ByteSliceInput, n_minus_1: usize) -> Result<i32> {
    let bytes = input.read_bytes(n_minus_1 + 1)?;
    let mut v: u32 = 0;
    for (k, b) in bytes.iter().enumerate() {
        v |= (*b as u32) << (8 * k); // little-endian
    }
    Ok(v as i32)
}
