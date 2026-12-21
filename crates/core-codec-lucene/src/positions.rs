// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104PostingsWriter.java
//   (addPosition/finishTerm) and Lucene104PostingsReader (position enums)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// .pos file: per term, totalTermFreq position deltas as PFOR blocks of 256
// (the buffer spans doc boundaries; only lastPosition resets per doc),
// followed by a vint tail of ttf % 256 deltas. With offsets, the .pay file
// holds each full block's start offset deltas and lengths as PFOR blocks,
// and the tail interleaves them. Payloads are not read (an explicit
// error): no field this node maps stores them.

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::{FieldInfo, IndexOptions};
use crate::for_util;
use crate::input::ByteSliceInput;
use crate::postings::IntBlockTermState;
use crate::{CorruptIndex, Result};

pub const POS_CODEC: &str = "Lucene104PostingsWriterPos";
pub const PAY_CODEC: &str = "Lucene104PostingsWriterPay";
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
    if info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets {
        return Err(CorruptIndex::msg(0, "a field with offsets needs its .pay file"));
    }
    Ok(read_positions_offsets(pos_file, None, info, state, postings)?.0)
}

/// Positions and (for a field indexing them) offsets of one term, per
/// posting: the .pos stream of PFOR blocks then the vint tail, the .pay
/// file holding each full block's offset start deltas and lengths
/// (Lucene104PostingsReader's position enums). Offsets are empty lists
/// for a field without them.
#[allow(clippy::type_complexity)]
pub fn read_positions_offsets(
    pos_file: &[u8],
    pay_file: Option<&[u8]>,
    info: &FieldInfo,
    state: &IntBlockTermState,
    postings: &[(i32, i32)],
) -> Result<(Vec<Vec<i32>>, Vec<Vec<(i32, i32)>>)> {
    if !matches!(
        info.index_options,
        IndexOptions::DocsAndFreqsAndPositions | IndexOptions::DocsAndFreqsAndPositionsAndOffsets
    ) {
        return Err(CorruptIndex::msg(0, "field has no positions"));
    }
    if info.store_payloads {
        return Err(CorruptIndex::msg(0, "payloads are not supported yet"));
    }
    let has_offsets = info.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets;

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
    let mut pay = match (has_offsets, pay_file) {
        (true, Some(p)) => {
            let mut i = ByteSliceInput::new(p);
            i.seek(state.pay_start_fp as usize)?;
            Some(i)
        }
        (true, None) => return Err(CorruptIndex::msg(0, "a field with offsets needs its .pay file")),
        (false, _) => None,
    };

    // Decode the flat delta streams: full PFOR blocks, then the vint tail.
    let mut deltas: Vec<i32> = Vec::with_capacity(ttf as usize);
    let mut start_deltas: Vec<i32> = Vec::new();
    let mut lengths: Vec<i32> = Vec::new();
    let full_blocks = (ttf as usize) / BLOCK_SIZE;
    let tail = (ttf as usize) % BLOCK_SIZE;
    let mut block = [0u32; BLOCK_SIZE];
    for _ in 0..full_blocks {
        for_util::pfor_decode(&mut input, &mut block)?;
        deltas.extend(block.iter().map(|v| *v as i32));
        if let Some(pay) = pay.as_mut() {
            for_util::pfor_decode(pay, &mut block)?;
            start_deltas.extend(block.iter().map(|v| *v as i32));
            for_util::pfor_decode(pay, &mut block)?;
            lengths.extend(block.iter().map(|v| *v as i32));
        }
    }
    // the tail: with offsets, each start delta shifted left with the low
    // bit set when a new length follows
    let mut length = 0i32;
    for _ in 0..tail {
        deltas.push(input.read_vint()?);
        if has_offsets {
            let code = input.read_vint()?;
            if code & 1 != 0 {
                length = input.read_vint()?;
            }
            start_deltas.push(((code as u32) >> 1) as i32);
            lengths.push(length);
        }
    }

    // Split per doc; positions and start offsets accumulate from 0 within
    // each doc.
    let mut positions_out = Vec::with_capacity(postings.len());
    let mut offsets_out = Vec::with_capacity(postings.len());
    let mut idx = 0;
    for (_, freq) in postings {
        let mut positions = Vec::with_capacity(*freq as usize);
        let mut offsets = Vec::with_capacity(if has_offsets { *freq as usize } else { 0 });
        let (mut pos, mut start) = (0i32, 0i32);
        for _ in 0..*freq {
            pos += deltas[idx];
            positions.push(pos);
            if has_offsets {
                start += start_deltas[idx];
                offsets.push((start, start + lengths[idx]));
            }
            idx += 1;
        }
        positions_out.push(positions);
        offsets_out.push(offsets);
    }
    Ok((positions_out, offsets_out))
}

/// Validate the .pay file header and return the buffer.
pub fn check_pay_file<'a>(pay: &'a [u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<&'a [u8]> {
    codec_util::check_footer(pay)?;
    let mut input = ByteSliceInput::new(pay);
    codec_util::check_index_header(&mut input, PAY_CODEC, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    Ok(pay)
}

#[cfg(test)]
mod tests {
    use crate::index_writer::{IndexWriter, WriterConfig};
    use crate::indexing_chain::{compute_norm, DocField, IndexOptions, InvertToken, InvertValue};
    use crate::lucene104_codec::Lucene104Codec;
    use crate::reader::IndexReader;

    /// A doc of whitespace tokens with their offsets.
    fn doc(text: &str) -> Vec<DocField> {
        let mut tokens = Vec::new();
        let mut at = 0;
        for word in text.split(' ') {
            if !word.is_empty() {
                tokens.push(InvertToken {
                    term: word.as_bytes().to_vec(),
                    position_increment: 1,
                    start_offset: at,
                    end_offset: at + word.len(),
                });
            }
            at += word.len() + 1;
        }
        let mut f = DocField::new("t");
        f.invert = Some((
            IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
            false,
            InvertValue::Tokens {
                tokens,
                final_offset: text.len(),
                final_position_increment: 0,
                position_increment_gap: 100,
                offset_gap: 1,
            },
        ));
        vec![f]
    }

    /// The (doc, positions, offsets) of each posting of a term, docs
    /// numbered across leaves.
    fn postings(reader: &mut IndexReader, term: &str) -> Vec<(i32, Vec<i32>, Vec<(i32, i32)>)> {
        let mut out = Vec::new();
        let mut base = 0;
        for leaf in &mut reader.leaves {
            let terms = leaf.seg.all_postings("t").unwrap().unwrap();
            if let Some((_, ps)) = terms.into_iter().find(|(t, _)| t == term.as_bytes()) {
                out.extend(ps.into_iter().map(|(d, _, p, o)| (base + d, p, o)));
            }
            base += leaf.seg.max_doc;
        }
        out
    }

    /// Offsets survive a flush: full PFOR blocks in .pay and the vint
    /// tail, lengths repeated and changing (a merge, which this codec
    /// does not run, is es-index's engine test).
    #[test]
    fn offsets_round_trip_through_flush() {
        let dir = std::env::temp_dir().join(format!("cz-offsets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config =
            WriterConfig { soft_deletes_field: None, retention_field: None, index_sort: Vec::new(), parent_field: None, keep_commits: false };
        let mut writer = IndexWriter::create(&dir, Box::new(Lucene104Codec { compound: false }), config).unwrap();
        let norm = |_: &str, o: IndexOptions, st: &crate::indexing_chain::InvertState| compute_norm(o, st);
        // 300 x "a"/"aa" in one doc: one full block of 256 and a tail of 44
        let long: Vec<&str> = (0..300).map(|i| if i % 3 == 0 { "aa" } else { "a" }).collect();
        let long = long.join(" ");
        writer.add_document(&doc("b a  b"), &norm).unwrap();
        writer.commit(Vec::new(), &mut || 0).unwrap();
        writer.add_document(&doc(&long), &norm).unwrap();
        writer.add_document(&doc("x b"), &norm).unwrap();
        writer.commit(Vec::new(), &mut || 0).unwrap();

        let expected_b = vec![(0, vec![0, 2], vec![(0, 1), (5, 6)]), (2, vec![1], vec![(2, 3)])];
        let mut expected_a = vec![(0, vec![1], vec![(2, 3)])];
        let mut at = 0;
        let (mut ps, mut os) = (Vec::new(), Vec::new());
        for (i, w) in long.split(' ').enumerate() {
            if w == "a" {
                ps.push(i as i32);
                os.push((at, at + 1));
            }
            at += w.len() as i32 + 1;
        }
        expected_a.push((1, ps, os));

        let mut reader = IndexReader::open(&dir, None).unwrap();
        assert_eq!(reader.leaves.len(), 2);
        assert_eq!(postings(&mut reader, "b"), expected_b);
        assert_eq!(postings(&mut reader, "a"), expected_a);
        assert_eq!(postings(&mut reader, "aa").last().unwrap().2.len(), 100);
        drop(reader);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
