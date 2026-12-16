// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java
//   (OneDimensionBKDWriter, packIndex/recursePackIndex, writeIndex)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90PointsWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// 1D BKD points writing: 512-point leaves, doc ids as BPV_32 (writer-side
// choice; every reader accepts it), leaf values as all-equal (-1) or
// low-cardinality (-2) encodings, the recursive delta-coded packed index,
// and the Lucene90 .kdm/.kdi/.kdd framing.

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
            // leaf docs: vint count + BPV_32
            kdd.write_vint(chunk.len() as u32);
            kdd.write_u8(32);
            for (_, d) in chunk {
                kdd.write_le_i32(*d);
                docs_seen.insert(*d);
            }
            // common prefix (single dim)
            let first = &chunk[0].0;
            let last = &chunk[chunk.len() - 1].0;
            let prefix = first.iter().zip(last.iter()).take_while(|(a, b)| a == b).count();
            kdd.write_vint(prefix as u32);
            kdd.write_bytes(&first[..prefix]);
            if prefix == bpd {
                kdd.write_u8(0xFF); // -1: all values equal
            } else {
                // low cardinality: runs of equal values
                kdd.write_u8(0xFE); // -2
                let mut i = 0usize;
                while i < chunk.len() {
                    let mut j = i;
                    while j < chunk.len() && chunk[j].0 == chunk[i].0 {
                        j += 1;
                    }
                    kdd.write_vint((j - i) as u32);
                    kdd.write_bytes(&chunk[i].0[prefix..]);
                    i = j;
                }
            }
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
