// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsWriter.java
//   (addPosition/finishTerm) and Lucene104PostingsReader (position enums)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .pos file: per term, totalTermFreq position deltas as PFOR blocks of 256
// (the buffer spans doc boundaries; only lastPosition resets per doc),
// followed by a vint tail of ttf % 256 deltas. Payload/offset variants change
// the tail encoding and add .pay data; not implemented yet (honest error).

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::{FieldInfo, IndexOptions};
use crate::for_util;
use crate::input::ByteSliceInput;
use crate::postings::IntBlockTermState;
use crate::{CorruptIndex, Result};

pub const POS_CODEC: &str = "Lucene104PostingsWriterPos";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 0;
pub const BLOCK_SIZE: usize = for_util::BLOCK_SIZE;

/// Validate the .pos file header and return the buffer.
pub fn check_pos_file<'a>(
    pos: &'a [u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<&'a [u8]> {
    codec_util::check_footer(pos)?;
    let mut input = ByteSliceInput::new(pos);
    codec_util::check_index_header(
        &mut input,
        POS_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    Ok(pos)
}

/// Decode positions for one term: one Vec<positions> per posting, aligned
/// with `postings` (the (docID, freq) pairs from read_postings).
pub fn read_positions(
    pos_file: &[u8],
    info: &FieldInfo,
    state: &IntBlockTermState,
    postings: &[(i32, i32)],
) -> Result<Vec<Vec<i32>>> {
    if !matches!(
        info.index_options,
        IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
    ) {
        return Err(CorruptIndex::msg(0, "field has no positions"));
    }
    if info.store_payloads || info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets
    {
        return Err(CorruptIndex::msg(
            0,
            "payloads/offsets tail encoding not implemented yet",
        ));
    }

    let ttf = state.total_term_freq;
    let expected: i64 = postings.iter().map(|(_, f)| *f as i64).sum();
    if expected != ttf {
        return Err(CorruptIndex::msg(
            0,
            format!("freq sum {expected} != totalTermFreq {ttf}"),
        ));
    }

    let mut input = ByteSliceInput::new(pos_file);
    input.seek(state.pos_start_fp as usize)?;

    // Decode the flat delta stream: full PFOR blocks, then vint tail.
    let mut deltas: Vec<i32> = Vec::with_capacity(ttf as usize);
    let full_blocks = (ttf as usize) / BLOCK_SIZE;
    let tail = (ttf as usize) % BLOCK_SIZE;
    let mut block = [0u32; BLOCK_SIZE];
    for _ in 0..full_blocks {
        for_util::pfor_decode(&mut input, &mut block)?;
        deltas.extend(block.iter().map(|v| *v as i32));
    }
    for _ in 0..tail {
        deltas.push(input.read_vint()?);
    }

    // Split per doc; position accumulates from 0 within each doc.
    let mut out = Vec::with_capacity(postings.len());
    let mut idx = 0;
    for (_, freq) in postings {
        let mut positions = Vec::with_capacity(*freq as usize);
        let mut pos = 0i32;
        for _ in 0..*freq {
            pos += deltas[idx];
            idx += 1;
            positions.push(pos);
        }
        out.push(positions);
    }
    Ok(out)
}
