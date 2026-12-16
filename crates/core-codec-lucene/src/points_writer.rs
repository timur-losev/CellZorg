// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java
//   (OneDimensionBKDWriter, writeLeafBlockPackedValues and its low/high
//   cardinality encodings, packIndex/recursePackIndex, writeIndex)
//   lucene/core/src/java/org/apache/lucene/util/bkd/DocIdsWriter.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90PointsWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// 1D BKD points writing: 512-point leaves, doc ids in DocIdsWriter's
// encodings (continuous / bitset / delta-16 / 21 / 24 / 32 bits), leaf
// values as all-equal (-1), low-cardinality (-2) or run-length high-
// cardinality blocks chosen by Lucene's cost estimate, the recursive
// delta-coded packed index, and the Lucene90 .kdm/.kdi/.kdd framing.

use crate::codec_util::ID_LENGTH;
use crate::output::Output;

pub const MAX_POINTS_IN_LEAF: usize = 512;
const BKD_VERSION: i32 = 10; // VERSION_VECTORIZE_BPV24_AND_INTRODUCE_BPV21

/// One field's points: (packed_value, docID), MUST be sorted by
/// (value, docID) ascending; bytes_per_dim fixed, 1 dimension.
pub struct PointsFieldIn {
    pub field_number: i32,
    pub bytes_per_dim: usize,
    pub points: Vec<(Vec<u8>, i32)>,
}

struct Leaf {
    fp: i64,
    /// first value of the leaf (split value for the packed index)
    start_value: Vec<u8>,
}

/// Build the .kdm/.kdi/.kdd triple for the given fields.
pub fn build_points_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[PointsFieldIn],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut kdm = Output::new();
    kdm.write_index_header("Lucene90PointsFormatMeta", 1, seg_id, suffix);
    let mut kdi = Output::new();
    kdi.write_index_header("Lucene90PointsFormatIndex", 1, seg_id, suffix);
    let mut kdd = Output::new();
    kdd.write_index_header("Lucene90PointsFormatData", 1, seg_id, suffix);

    for f in fields {
        assert!(!f.points.is_empty(), "empty points field");
        assert!(
            f.points.windows(2).all(|w| (&w[0].0, w[0].1) <= (&w[1].0, w[1].1)),
            "points must be sorted by (value, doc)"
        );
        let bpd = f.bytes_per_dim;
        let data_start_fp = kdd.len() as i64;
        let mut leaves: Vec<Leaf> = Vec::new();
        let mut docs_seen: std::collections::BTreeSet<i32> = std::collections::BTreeSet::new();

        for chunk in f.points.chunks(MAX_POINTS_IN_LEAF) {
            let fp = kdd.len() as i64;
            leaves.push(Leaf { fp, start_value: chunk[0].0.clone() });
            let count = chunk.len();
            let docs: Vec<i32> = chunk.iter().map(|(_, d)| *d).collect();
            docs_seen.extend(docs.iter().copied());
            kdd.write_vint(count as u32);
            write_doc_ids(&docs, &mut kdd);
            // writeCommonPrefixes (single dim): first vs last value
            let first = &chunk[0].0;
            let last = &chunk[count - 1].0;
            let prefix = first.iter().zip(last.iter()).take_while(|(a, b)| a == b).count();
            kdd.write_vint(prefix as u32);
            kdd.write_bytes(&first[..prefix]);
            // OneDimensionBKDWriter.add counts value changes
            let cardinality = 1 + chunk.windows(2).filter(|w| w[0].0 != w[1].0).count();
            write_leaf_values(&mut kdd, chunk, bpd, prefix, cardinality);
        }

        // packed index
        let packed = pack_index(&leaves, bpd);

        // meta entry
        kdm.write_le_i32(f.field_number);
        kdm.write_header("BKD", BKD_VERSION);
        kdm.write_vint(1); // numDims
        kdm.write_vint(1); // numIndexDims
        kdm.write_vint(MAX_POINTS_IN_LEAF as u32);
        kdm.write_vint(bpd as u32);
        kdm.write_vint(leaves.len() as u32);
        kdm.write_bytes(&f.points.first().expect("non-empty").0); // minPackedValue
        kdm.write_bytes(&f.points.last().expect("non-empty").0); // maxPackedValue
        kdm.write_vlong(f.points.len() as u64);
        kdm.write_vint(docs_seen.len() as u32);
        kdm.write_vint(packed.len() as u32);
        kdm.write_le_i64(data_start_fp);
        kdm.write_le_i64(kdi.len() as i64); // indexStartFP
        kdi.write_bytes(&packed);
    }

    kdm.write_le_i32(-1);
    kdi.write_footer();
    kdd.write_footer();
    kdm.write_le_i64(kdi.len() as i64);
    kdm.write_le_i64(kdd.len() as i64);
    kdm.write_footer();
    (kdm.buf, kdi.buf, kdd.buf)
}

/// writeLeafBlockPackedValues for one dimension (sortedDim 0).
fn write_leaf_values(
    out: &mut Output,
    chunk: &[(Vec<u8>, i32)],
    bpd: usize,
    prefix: usize,
    cardinality: usize,
) {
    let count = chunk.len();
    if prefix == bpd {
        out.write_u8(0xFF); // -1: all values equal
        return;
    }
    let compressed_byte_offset = prefix;
    // runLen: values sharing the byte at the first non-common position,
    // capped at 255 per run
    let run_len = |start: usize, end: usize| -> usize {
        let b = chunk[start].0[compressed_byte_offset];
        (start + 1..end).find(|&i| chunk[i].0[compressed_byte_offset] != b).unwrap_or(end) - start
    };
    let (high_cost, low_cost) = if count == cardinality {
        (0usize, 1usize)
    } else {
        let mut num_run_lens = 0usize;
        let mut i = 0usize;
        while i < count {
            i += run_len(i, (i + 0xFF).min(count));
            num_run_lens += 1;
        }
        (count * (bpd - prefix - 1) + 2 * num_run_lens, cardinality * (bpd - prefix + 1))
    };
    if low_cost <= high_cost {
        out.write_u8(0xFE); // -2: (run count, suffix) per distinct value
        let mut i = 0usize;
        while i < count {
            let mut j = i + 1;
            while j < count && chunk[j].0 == chunk[i].0 {
                j += 1;
            }
            out.write_vint((j - i) as u32);
            out.write_bytes(&chunk[i].0[prefix..]);
            i = j;
        }
    } else {
        out.write_u8(0); // sortedDim: run-length coded leading suffix byte
        let mut i = 0usize;
        while i < count {
            let run = run_len(i, (i + 0xFF).min(count));
            out.write_u8(chunk[i].0[compressed_byte_offset]);
            out.write_u8(run as u8);
            for (v, _) in &chunk[i..i + run] {
                out.write_bytes(&v[prefix + 1..]);
            }
            i += run;
        }
    }
}

/// DocIdsWriter.writeDocIds (BKD version 10) for one leaf.
fn write_doc_ids(docs: &[i32], out: &mut Output) {
    const CONTINUOUS_IDS: u8 = 0xFE; // -2
    const BITSET_IDS: u8 = 0xFF; // -1
    let count = docs.len();
    let strictly_sorted = docs.windows(2).all(|w| w[0] < w[1]);
    let min = *docs.iter().min().expect("non-empty leaf");
    let max = *docs.iter().max().expect("non-empty leaf");
    let min2max = max - min + 1;
    if strictly_sorted {
        if min2max as usize == count {
            out.write_u8(CONTINUOUS_IDS);
            out.write_vint(docs[0] as u32);
            return;
        } else if min2max as usize <= count << 4 {
            out.write_u8(BITSET_IDS);
            // writeIdsAsBitSet: words from min/64 up to max, streamed
            let offset_words = docs[0] >> 6;
            let offset_bits = offset_words << 6;
            let total_word_count = (docs[count - 1] - offset_bits + 1 + 63) / 64;
            out.write_vint(offset_words as u32);
            out.write_vint(total_word_count as u32);
            let mut words = vec![0u64; total_word_count as usize];
            for d in docs {
                let index = d - offset_bits;
                words[(index >> 6) as usize] |= 1u64 << (index & 63);
            }
            for w in words {
                out.write_le_i64(w as i64);
            }
            return;
        }
    }
    if min2max <= 0xFFFF {
        out.write_u8(16); // DELTA_BPV_16: two 16-bit deltas per int
        let mut scratch: Vec<i32> = docs.iter().map(|d| d - min).collect();
        out.write_vint(min as u32);
        let half_len = count >> 1;
        for i in 0..half_len {
            scratch[i] = scratch[half_len + i] | (scratch[i] << 16);
        }
        for v in &scratch[..half_len] {
            out.write_le_i32(*v);
        }
        if count & 1 == 1 {
            out.write_le_i16(scratch[count - 1] as i16);
        }
    } else if max <= 0x1FFFFF {
        out.write_u8(21); // BPV_21
        let one_third = (count / 3) & !0xF;
        let num_ints = one_third * 2;
        let mut scratch: Vec<i32> = docs[..num_ints].iter().map(|d| d << 11).collect();
        for i in 0..one_third {
            let long_idx = i + num_ints;
            scratch[i] |= docs[long_idx] & 0x7FF;
            scratch[i + one_third] |= ((docs[long_idx] as u32 >> 11) & 0x7FF) as i32;
        }
        for v in &scratch {
            out.write_le_i32(*v);
        }
        let mut i = one_third * 3;
        while (i as i64) < count as i64 - 2 {
            let l = docs[i] as i64 | ((docs[i + 1] as i64) << 21) | ((docs[i + 2] as i64) << 42);
            out.write_le_i64(l);
            i += 3;
        }
        while i < count {
            out.write_le_i16(docs[i] as i16);
            out.write_u8((docs[i] as u32 >> 16) as u8);
            i += 1;
        }
    } else if max <= 0xFFFFFF {
        out.write_u8(24); // BPV_24, vectorizable layout
        let quarter = count >> 2;
        let num_ints = quarter * 3;
        let mut scratch: Vec<i32> = docs[..num_ints].iter().map(|d| d << 8).collect();
        for i in 0..quarter {
            let long_idx = i + num_ints;
            let d = docs[long_idx] as u32;
            scratch[i] |= (d & 0xFF) as i32;
            scratch[i + quarter] |= ((d >> 8) & 0xFF) as i32;
            scratch[i + quarter * 2] |= (d >> 16) as i32;
        }
        for v in &scratch {
            out.write_le_i32(*v);
        }
        for d in &docs[quarter << 2..] {
            out.write_le_i16(*d as i16);
            out.write_u8((*d as u32 >> 16) as u8);
        }
    } else {
        out.write_u8(32); // BPV_32
        for d in docs {
            out.write_le_i32(*d);
        }
    }
}

fn num_left_leaves(num_leaves: usize) -> usize {
    let last_full_level = 63 - (num_leaves as u64).leading_zeros() as usize;
    let leaves_full_level = 1usize << last_full_level;
    let mut left = leaves_full_level / 2;
    let unbalanced = num_leaves - leaves_full_level;
    left += unbalanced.min(left);
    left
}

/// packIndex / recursePackIndex mirror (1 index dimension).
fn pack_index(leaves: &[Leaf], bytes_per_dim: usize) -> Vec<u8> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut last_split = vec![0u8; bytes_per_dim];
    let total = recurse(
        leaves,
        bytes_per_dim,
        0,
        &mut blocks,
        &mut last_split,
        &mut [false],
        false,
        0,
        leaves.len(),
    );
    let mut out = Vec::with_capacity(total);
    for b in blocks {
        out.extend_from_slice(&b);
    }
    debug_assert_eq!(out.len(), total);
    out
}

#[allow(clippy::too_many_arguments)]
fn recurse(
    leaves: &[Leaf],
    bpd: usize,
    min_block_fp: i64,
    blocks: &mut Vec<Vec<u8>>,
    last_split: &mut [u8],
    negative_deltas: &mut [bool; 1],
    is_left: bool,
    offset: usize,
    num_leaves: usize,
) -> usize {
    let mut buf = Output::new();
    if num_leaves == 1 {
        if is_left {
            debug_assert_eq!(leaves[offset].fp, min_block_fp);
            return 0;
        }
        buf.write_vlong((leaves[offset].fp - min_block_fp) as u64);
        let n = buf.len() as usize;
        blocks.push(buf.buf);
        return n;
    }
    let left_block_fp = if is_left {
        debug_assert_eq!(leaves[offset].fp, min_block_fp);
        min_block_fp
    } else {
        let fp = leaves[offset].fp;
        buf.write_vlong((fp - min_block_fp) as u64);
        fp
    };

    let num_left = num_left_leaves(num_leaves);
    let right_offset = offset + num_left;
    let split_offset = right_offset - 1;
    // split value = start value of leaf (splitOffset): leafBlockStartValues
    // holds start values of leaves 1.. (index shifted by one)
    let split_value = &leaves[split_offset + 1].start_value;

    let prefix = split_value
        .iter()
        .zip(last_split.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let first_diff_byte_delta: i32 = if prefix < bpd {
        let mut d = split_value[prefix] as i32 - last_split[prefix] as i32;
        if negative_deltas[0] {
            d = -d;
        }
        debug_assert!(d > 0);
        d
    } else {
        0
    };
    let code = (first_diff_byte_delta as usize * (1 + bpd) + prefix) * 1; // numIndexDims = 1, splitDim = 0
    buf.write_vint(code as u32);
    let suffix = bpd - prefix;
    if suffix > 1 {
        buf.write_bytes(&split_value[prefix + 1..]);
    }
    let sav: Vec<u8> = last_split[prefix..].to_vec();
    last_split[prefix..].copy_from_slice(&split_value[prefix..]);

    let num_bytes = buf.len() as usize;
    blocks.push(buf.buf);
    let idx_sav = blocks.len();
    blocks.push(Vec::new());

    let sav_neg = negative_deltas[0];
    negative_deltas[0] = true;
    let left_num_bytes = recurse(
        leaves, bpd, left_block_fp, blocks, last_split, negative_deltas, true, offset, num_left,
    );
    let mut mid = Output::new();
    if num_left != 1 {
        mid.write_vint(left_num_bytes as u32);
    } else {
        debug_assert_eq!(left_num_bytes, 0);
    }
    let mid_len = mid.len() as usize;
    blocks[idx_sav] = mid.buf;

    negative_deltas[0] = false;
    let right_num_bytes = recurse(
        leaves,
        bpd,
        left_block_fp,
        blocks,
        last_split,
        negative_deltas,
        false,
        right_offset,
        num_leaves - num_left,
    );
    negative_deltas[0] = sav_neg;
    last_split[prefix..].copy_from_slice(&sav);

    num_bytes + mid_len + left_num_bytes + right_num_bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::ByteSliceInput;

    fn round_trip(docs: &[i32]) -> u8 {
        let mut out = Output::new();
        write_doc_ids(docs, &mut out);
        let mut input = ByteSliceInput::new(&out.buf);
        let back = crate::points::read_doc_ids(&mut input, docs.len(), BKD_VERSION).unwrap();
        assert_eq!(back, docs, "encoding {}", out.buf[0] as i8);
        assert_eq!(input.position(), out.buf.len());
        out.buf[0]
    }

    #[test]
    fn doc_id_encodings_round_trip() {
        // unsorted ids spread over ~`range`: i -> base + (101*i mod n) * range/n
        // (101 is coprime with every count used and not 1 modulo any)
        let scramble = |n: usize, base: i32, range: i32| -> Vec<i32> {
            let stride = range / n as i32;
            (0..n).map(|i| base + ((i * 101) % n) as i32 * stride).collect()
        };
        for count in [1usize, 2, 3, 37, 255, 512] {
            let continuous: Vec<i32> = (0..count as i32).map(|d| d + 100).collect();
            assert_eq!(round_trip(&continuous), 0xFE);
            if count > 1 {
                let gappy: Vec<i32> = (0..count as i32).map(|d| d * 3 + 5).collect();
                assert_eq!(round_trip(&gappy), 0xFF); // bitset
            }
            if count > 2 {
                assert_eq!(round_trip(&scramble(count, 1000, 30_000)), 16);
                assert_eq!(round_trip(&scramble(count, 0, 1_500_000)), 21);
                assert_eq!(round_trip(&scramble(count, 0, 15_000_000)), 24);
                assert_eq!(round_trip(&scramble(count, 20_000_000, 100_000_000)), 32);
            }
        }
    }
}
