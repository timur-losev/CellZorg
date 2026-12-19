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
    /// the start of the term's skip data, relative to doc_start_fp (the
    /// ES812 format's multi-level skip lists, for terms of more than one
    /// block of documents); -1 otherwise, and in formats that interleave
    /// their skip data
    pub skip_offset: i64,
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

pub const LEVEL1_FACTOR: i32 = 32;
pub const LEVEL1_NUM_DOCS: i32 = LEVEL1_FACTOR * BLOCK_SIZE; // 8192

/// Lucene104PostingsWriter.writeVInt15 inverse: LE i16; sign bit = continuation.
fn read_vint15(input: &mut ByteSliceInput) -> Result<i32> {
    let s = input.read_le_i16()?;
    if s >= 0 {
        Ok(s as i32)
    } else {
        Ok(((s & 0x7FFF) as i32) | (input.read_vint()? << 15))
    }
}

fn read_vlong15(input: &mut ByteSliceInput) -> Result<i64> {
    let s = input.read_le_i16()?;
    if s >= 0 {
        Ok(s as i64)
    } else {
        Ok(((s & 0x7FFF) as i64) | (input.read_vlong()? << 15))
    }
}

fn subsumes_offsets(o: IndexOptions) -> bool {
    matches!(o, IndexOptions::DocsAndFreqsAndPositionsAndOffsets)
}

/// Decode ALL (docID, freq) pairs for one term, sequentially. Handles the
/// singleton fast path, group-varint remainder blocks, bit-packed/dense/bitset
/// 256-doc full blocks, and level0/level1 skip data interleaved in .doc.
pub fn read_postings(
    doc_file: &[u8],
    info: &FieldInfo,
    state: &IntBlockTermState,
) -> Result<Vec<(i32, i32)>> {
    if state.doc_freq == 1 {
        let freq = state.total_term_freq.max(1) as i32;
        return Ok(vec![(state.singleton_doc_id, freq)]);
    }
    let index_has_freq = has_freqs(info.index_options);
    let index_has_pos = subsumes_positions(info.index_options);
    let index_has_pay = subsumes_offsets(info.index_options) || info.store_payloads;

    let mut input = ByteSliceInput::new(doc_file);
    input.seek(state.doc_start_fp as usize)?;

    let doc_freq = state.doc_freq;
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(doc_freq as usize);
    let mut prev_doc = -1i32;
    let mut docs_consumed = 0i32;

    let mut doc_buffer = [0u32; crate::for_util::BLOCK_SIZE];
    let mut freq_buffer = [0u32; crate::for_util::BLOCK_SIZE];

    while docs_consumed < doc_freq {
        // Level 1 skip entry at every 8192-doc boundary, present only while
        // at least LEVEL1_NUM_DOCS docs remain (skipLevel1To).
        if doc_freq >= LEVEL1_NUM_DOCS
            && docs_consumed % LEVEL1_NUM_DOCS == 0
            && doc_freq - docs_consumed >= LEVEL1_NUM_DOCS
        {
            input.read_vint()?; // level1 docDelta
            input.read_vlong()?; // level1Len
            if index_has_freq {
                input.read_le_i16()?; // skip1 inner length
                let num_impact_bytes = input.read_le_i16()?;
                input.read_bytes(num_impact_bytes.max(0) as usize)?;
                if index_has_pos {
                    input.read_vlong()?; // posFP delta
                    input.read_u8()?; // posBufferUpto
                    if index_has_pay {
                        input.read_vlong()?;
                        input.read_vint()?;
                    }
                }
            }
        }

        let docs_left = doc_freq - docs_consumed;
        if docs_left >= BLOCK_SIZE {
            // Full block, preceded by its level0 skip entry.
            input.read_vlong()?; // numSkipBytes
            read_vint15(&mut input)?; // block docDelta (we track docs ourselves)
            read_vlong15(&mut input)?; // blockLength
            if index_has_freq {
                let num_impact_bytes = input.read_vint()?;
                input.read_bytes(num_impact_bytes.max(0) as usize)?;
                if index_has_pos {
                    input.read_vlong()?;
                    input.read_u8()?;
                    if index_has_pay {
                        input.read_vlong()?;
                        input.read_vint()?;
                    }
                }
            }
            // refillFullBlock
            let encoding = input.read_u8()? as i8;
            if std::env::var_os("CODEC_DEBUG").is_some() {
                eprintln!("full block: encoding byte = {encoding} (>0 FOR bpv, 0 dense, <0 bitset longs)");
            }
            if encoding > 0 {
                crate::for_util::decode(&mut input, encoding as u32, &mut doc_buffer)?;
                let mut d = prev_doc;
                for v in doc_buffer.iter_mut() {
                    d += *v as i32;
                    *v = d as u32;
                }
            } else if encoding == 0 {
                // all 256 docs consecutive
                for (i, v) in doc_buffer.iter_mut().enumerate() {
                    *v = (prev_doc + 1 + i as i32) as u32;
                }
            } else {
                // bit set of docRange bits, base = prevDoc + 1
                let num_longs = (-(encoding as i32)) as usize;
                let base = prev_doc + 1;
                let mut n = 0;
                for w in 0..num_longs {
                    let mut word = input.read_le_i64()? as u64;
                    while word != 0 {
                        let bit = word.trailing_zeros();
                        if n < crate::for_util::BLOCK_SIZE {
                            doc_buffer[n] = (base + (w as i32) * 64 + bit as i32) as u32;
                        }
                        n += 1;
                        word &= word - 1;
                    }
                }
                if n != crate::for_util::BLOCK_SIZE {
                    return Err(CorruptIndex::msg(
                        input.position(),
                        format!("bitset block has {n} bits set, expected 256"),
                    ));
                }
            }
            if index_has_freq {
                crate::for_util::pfor_decode(&mut input, &mut freq_buffer)?;
            } else {
                freq_buffer.fill(1);
            }
            for i in 0..crate::for_util::BLOCK_SIZE {
                out.push((doc_buffer[i] as i32, freq_buffer[i] as i32));
            }
            prev_doc = doc_buffer[crate::for_util::BLOCK_SIZE - 1] as i32;
            docs_consumed += BLOCK_SIZE;
        } else {
            // remainder: group-varint deltas, freq in LSB
            let n = docs_left as usize;
            let mut deltas = vec![0i32; n];
            read_group_vints(&mut input, &mut deltas)?;
            let mut doc = prev_doc;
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
            prev_doc = doc;
            docs_consumed = doc_freq;
        }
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
