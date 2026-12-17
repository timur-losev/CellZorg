// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java
//   (OneDimensionBKDWriter, writeLeafBlockDocs, writeCommonPrefixes,
//   writeLeafBlockPackedValues + low/high cardinality + writeActualBounds,
//   getNumLeftLeafNodes, packIndex/recursePackIndex, writeIndex)
//   lucene/core/src/java/org/apache/lucene/util/bkd/DocIdsWriter.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90PointsWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// BKD points writing and the Lucene90 .kdm/.kdi/.kdd framing. 1D fields go
// through OneDimensionBKDWriter (512-point leaves over the sorted values);
// fields with 2+ dimensions go through writeFieldNDims (points_writer_nd.rs).
// Both share the leaf encodings here: doc ids in DocIdsWriter's encodings
// (continuous / bitset / delta-16 / 21 / 24 / 32 bits), per-dim common
// prefixes, values as all-equal (-1), low-cardinality (-2) or run-length
// high-cardinality blocks chosen by Lucene's cost estimate (N-dim leaves also
// carry their actual per-dim bounds), and the recursive delta-coded packed
// index of split dimensions and split values.

use crate::codec_util::ID_LENGTH;
use crate::output::Output;

pub const MAX_POINTS_IN_LEAF: usize = 512;
/// BKDWriter.VERSION_VECTORIZE_BPV24_AND_INTRODUCE_BPV21, what
/// Lucene90PointsFormat.VERSION_CURRENT (1) maps to.
pub(crate) const BKD_VERSION: i32 = 10;
/// Lucene90PointsFormat.VERSION_CURRENT
const POINTS_FORMAT_VERSION: i32 = 1;
/// BKDConfig.MAX_DIMS / MAX_INDEX_DIMS
const MAX_DIMS: usize = 16;
const MAX_INDEX_DIMS: usize = 8;

/// One field's points.
///
/// * `num_dims == 1`: `points` MUST be sorted by (value, docID) ascending
///   (what MutablePointTreeReaderUtils.sort produces before
///   OneDimensionBKDWriter consumes them).
/// * `num_dims >= 2`: `points` in insertion order, exactly as
///   PointValuesWriter buffered them: docID order, and within one document
///   the order its values were added. The writer reorders them itself; the
///   insertion order decides how ties are placed, so it is part of the input
///   contract for byte-exact output.
///
/// Every value is `num_dims * bytes_per_dim` bytes; all dimensions are
/// indexed (numIndexDims == numDims).
pub struct PointsFieldIn {
    pub field_number: i32,
    pub num_dims: usize,
    pub bytes_per_dim: usize,
    pub points: Vec<(Vec<u8>, i32)>,
}

/// BKDConfig (maxPointsInLeafNode fixed at the Lucene90 default of 512).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BkdConfig {
    pub num_dims: usize,
    pub num_index_dims: usize,
    pub bytes_per_dim: usize,
    pub max_points_in_leaf: usize,
}

impl BkdConfig {
    pub fn new(num_dims: usize, num_index_dims: usize, bytes_per_dim: usize) -> Self {
        assert!((1..=MAX_DIMS).contains(&num_dims), "numDims must be 1 .. {MAX_DIMS}");
        assert!((1..=MAX_INDEX_DIMS).contains(&num_index_dims), "numIndexDims must be 1 .. {MAX_INDEX_DIMS}");
        assert!(num_index_dims <= num_dims, "numIndexDims cannot exceed numDims");
        assert!(bytes_per_dim > 0, "bytesPerDim must be > 0");
        Self { num_dims, num_index_dims, bytes_per_dim, max_points_in_leaf: MAX_POINTS_IN_LEAF }
    }

    pub fn packed_bytes_length(&self) -> usize {
        self.num_dims * self.bytes_per_dim
    }

    pub fn packed_index_bytes_length(&self) -> usize {
        self.num_index_dims * self.bytes_per_dim
    }
}

/// What a BKD build leaves behind for writeIndex: the BKDTreeLeafNodes view
/// (leaf file pointers, split value and split dimension between leaves n-1
/// and n at position n-1) plus the field-level stats.
pub(crate) struct BkdTree {
    pub data_start_fp: i64,
    pub leaf_fps: Vec<i64>,
    /// (numLeaves - 1) split values of bytes_per_dim bytes each
    pub split_values: Vec<u8>,
    /// (numLeaves - 1) split dimensions
    pub split_dims: Vec<u8>,
    pub min_packed: Vec<u8>,
    pub max_packed: Vec<u8>,
    pub point_count: u64,
    pub doc_count: u32,
}

/// Build the .kdm/.kdi/.kdd triple for the given fields, in the given order
/// (IndexingChain flushes points fields in its field-hash order). `max_doc`
/// is the segment's maxDoc: the N-dim partitioning keys on
/// PackedInts.bitsRequired(maxDoc - 1) docID bits.
pub fn build_points_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[PointsFieldIn],
    max_doc: i32,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut kdm = Output::new();
    kdm.write_index_header("Lucene90PointsFormatMeta", POINTS_FORMAT_VERSION, seg_id, suffix);
    let mut kdi = Output::new();
    kdi.write_index_header("Lucene90PointsFormatIndex", POINTS_FORMAT_VERSION, seg_id, suffix);
    let mut kdd = Output::new();
    kdd.write_index_header("Lucene90PointsFormatData", POINTS_FORMAT_VERSION, seg_id, suffix);

    for f in fields {
        assert!(!f.points.is_empty(), "empty points field");
        let cfg = BkdConfig::new(f.num_dims, f.num_dims, f.bytes_per_dim);
        assert!(
            f.points.iter().all(|(v, d)| v.len() == cfg.packed_bytes_length() && *d >= 0 && *d < max_doc),
            "points must be numDims*bytesPerDim long with docs in [0, maxDoc)"
        );
        let tree = if cfg.num_dims == 1 {
            write_field_1_dim(&cfg, &f.points, max_doc, &mut kdd)
        } else {
            crate::points_writer_nd::write_field_n_dims(&cfg, &f.points, max_doc, &mut kdd)
        };
        // Lucene90PointsWriter.writeField: field number, then the finalizer
        // (BKDWriter.writeIndex)
        kdm.write_le_i32(f.field_number);
        write_index(&mut kdm, &mut kdi, &cfg, &tree);
    }

    // Lucene90PointsWriter.finish
    kdm.write_le_i32(-1);
    kdi.write_footer();
    kdd.write_footer();
    kdm.write_le_i64(kdi.len() as i64);
    kdm.write_le_i64(kdd.len() as i64);
    kdm.write_footer();
    (kdm.buf, kdi.buf, kdd.buf)
}

/// BKDWriter.writeIndex (both overloads): BKD meta entry + packed index.
fn write_index(meta: &mut Output, index: &mut Output, cfg: &BkdConfig, tree: &BkdTree) {
    let packed = pack_index(cfg, tree);
    let num_leaves = tree.leaf_fps.len();
    assert!(num_leaves > 0);
    meta.write_header("BKD", BKD_VERSION);
    meta.write_vint(cfg.num_dims as u32);
    meta.write_vint(cfg.num_index_dims as u32);
    meta.write_vint(cfg.max_points_in_leaf as u32);
    meta.write_vint(cfg.bytes_per_dim as u32);
    meta.write_vint(num_leaves as u32);
    meta.write_bytes(&tree.min_packed[..cfg.packed_index_bytes_length()]);
    meta.write_bytes(&tree.max_packed[..cfg.packed_index_bytes_length()]);
    meta.write_vlong(tree.point_count);
    meta.write_vint(tree.doc_count);
    meta.write_vint(packed.len() as u32);
    meta.write_le_i64(tree.data_start_fp);
    meta.write_le_i64(index.len() as i64); // indexStartFP (separate meta/index files)
    index.write_bytes(&packed);
}

/// FixedBitSet(maxDoc).cardinality() over the docs of a field.
pub(crate) fn count_docs(docs: impl Iterator<Item = i32>, max_doc: i32) -> u32 {
    let mut bits = vec![0u64; (max_doc as usize).div_ceil(64)];
    for d in docs {
        bits[d as usize >> 6] |= 1u64 << (d & 63);
    }
    bits.iter().map(|w| w.count_ones()).sum()
}

/// writeField1Dim / OneDimensionBKDWriter over values already sorted by
/// (value, docID): a leaf block every 512 points, the last one partial.
fn write_field_1_dim(cfg: &BkdConfig, points: &[(Vec<u8>, i32)], max_doc: i32, kdd: &mut Output) -> BkdTree {
    assert!(
        points.windows(2).all(|w| (&w[0].0, w[0].1) <= (&w[1].0, w[1].1)),
        "1D points must be sorted by (value, doc)"
    );
    let data_start_fp = kdd.len() as i64;
    let mut leaf_fps: Vec<i64> = Vec::new();
    // leafBlockStartValues: first value of every leaf but the first
    let mut split_values: Vec<u8> = Vec::new();
    for chunk in points.chunks(cfg.max_points_in_leaf) {
        if !leaf_fps.is_empty() {
            split_values.extend_from_slice(&chunk[0].0);
        }
        leaf_fps.push(kdd.len() as i64);
        let count = chunk.len();
        let docs: Vec<i32> = chunk.iter().map(|(_, d)| *d).collect();
        write_leaf_block_docs(kdd, &docs);
        // per-dim common prefix: first vs last value
        let mut common_prefix_lengths = [common_prefix_length(&chunk[0].0, &chunk[count - 1].0)];
        write_common_prefixes(kdd, cfg, &common_prefix_lengths, &chunk[0].0);
        // OneDimensionBKDWriter.add counts value changes
        let cardinality = 1 + chunk.windows(2).filter(|w| w[0].0 != w[1].0).count();
        write_leaf_block_packed_values(
            kdd,
            cfg,
            &mut common_prefix_lengths,
            count,
            0,
            &|i| chunk[i].0.as_slice(),
            cardinality,
        );
    }
    let num_leaves = leaf_fps.len();
    BkdTree {
        data_start_fp,
        leaf_fps,
        split_values,
        split_dims: vec![0u8; num_leaves - 1],
        min_packed: points[0].0.clone(),
        max_packed: points[points.len() - 1].0.clone(),
        point_count: points.len() as u64,
        doc_count: count_docs(points.iter().map(|(_, d)| *d), max_doc),
    }
}

/// BKDUtil.getPrefixLengthComparator: index of the first differing byte
/// (the full length when equal).
pub(crate) fn common_prefix_length(a: &[u8], b: &[u8]) -> usize {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// BKDWriter.writeLeafBlockDocs
pub(crate) fn write_leaf_block_docs(out: &mut Output, docs: &[i32]) {
    assert!(!docs.is_empty());
    out.write_vint(docs.len() as u32);
    write_doc_ids(docs, out);
}

/// BKDWriter.writeCommonPrefixes: per dim, vint length + prefix bytes of
/// `packed_value`.
pub(crate) fn write_common_prefixes(out: &mut Output, cfg: &BkdConfig, common_prefixes: &[usize], packed_value: &[u8]) {
    for dim in 0..cfg.num_dims {
        out.write_vint(common_prefixes[dim] as u32);
        let start = dim * cfg.bytes_per_dim;
        out.write_bytes(&packed_value[start..start + common_prefixes[dim]]);
    }
}

/// BKDWriter.writeLeafBlockPackedValues. `values(i)` is the i-th packed
/// value of the leaf in write order (sorted on `sorted_dim`'s bytes from its
/// common prefix on). `common_prefix_lengths[sorted_dim]` is bumped by the
/// high-cardinality encoding, as in Lucene.
pub(crate) fn write_leaf_block_packed_values<'v>(
    out: &mut Output,
    cfg: &BkdConfig,
    common_prefix_lengths: &mut [usize],
    count: usize,
    sorted_dim: usize,
    values: &dyn Fn(usize) -> &'v [u8],
    leaf_cardinality: usize,
) {
    let prefix_len_sum: usize = common_prefix_lengths.iter().sum();
    let pbl = cfg.packed_bytes_length();
    if prefix_len_sum == pbl {
        out.write_u8(0xFF); // -1: all values in this block are equal
        return;
    }
    assert!(common_prefix_lengths[sorted_dim] < cfg.bytes_per_dim);
    let compressed_byte_offset = sorted_dim * cfg.bytes_per_dim + common_prefix_lengths[sorted_dim];
    let (high_cardinality_cost, low_cardinality_cost) = if count == leaf_cardinality {
        (0usize, 1usize)
    } else {
        let mut num_run_lens = 0usize;
        let mut i = 0usize;
        while i < count {
            i += run_len(values, i, (i + 0xFF).min(count), compressed_byte_offset);
            num_run_lens += 1;
        }
        (
            count * (pbl - prefix_len_sum - 1) + 2 * num_run_lens,
            // +1: the vint cardinality per distinct value
            leaf_cardinality * (pbl - prefix_len_sum + 1),
        )
    };
    if low_cardinality_cost <= high_cardinality_cost {
        out.write_u8(0xFE); // -2
        write_low_cardinality_leaf_block_packed_values(out, cfg, common_prefix_lengths, count, values);
    } else {
        out.write_u8(sorted_dim as u8);
        write_high_cardinality_leaf_block_packed_values(
            out,
            cfg,
            common_prefix_lengths,
            count,
            sorted_dim,
            values,
            compressed_byte_offset,
        );
    }
}

/// BKDWriter.writeLowCardinalityLeafBlockPackedValues: (vint run length,
/// per-dim suffixes) per run of equal values.
fn write_low_cardinality_leaf_block_packed_values<'v>(
    out: &mut Output,
    cfg: &BkdConfig,
    common_prefix_lengths: &[usize],
    count: usize,
    values: &dyn Fn(usize) -> &'v [u8],
) {
    if cfg.num_index_dims != 1 {
        write_actual_bounds(out, cfg, common_prefix_lengths, count, values);
    }
    let pbl = cfg.packed_bytes_length();
    let write_run = |out: &mut Output, cardinality: usize, value: &[u8]| {
        out.write_vint(cardinality as u32);
        for (dim, &prefix) in common_prefix_lengths.iter().enumerate().take(cfg.num_dims) {
            out.write_bytes(&value[dim * cfg.bytes_per_dim + prefix..(dim + 1) * cfg.bytes_per_dim]);
        }
    };
    let mut current = &values(0)[..pbl];
    let mut cardinality = 1usize;
    for i in 1..count {
        let value = &values(i)[..pbl];
        if value != current {
            write_run(out, cardinality, current);
            current = value;
            cardinality = 1;
        } else {
            cardinality += 1;
        }
    }
    write_run(out, cardinality, current);
}

/// BKDWriter.writeHighCardinalityLeafBlockPackedValues: runs (capped at 255)
/// of the byte at `compressed_byte_offset`, then each value's per-dim
/// suffixes with that byte excluded.
fn write_high_cardinality_leaf_block_packed_values<'v>(
    out: &mut Output,
    cfg: &BkdConfig,
    common_prefix_lengths: &mut [usize],
    count: usize,
    sorted_dim: usize,
    values: &dyn Fn(usize) -> &'v [u8],
    compressed_byte_offset: usize,
) {
    if cfg.num_index_dims != 1 {
        write_actual_bounds(out, cfg, common_prefix_lengths, count, values);
    }
    common_prefix_lengths[sorted_dim] += 1;
    let mut i = 0usize;
    while i < count {
        let run = run_len(values, i, (i + 0xFF).min(count), compressed_byte_offset);
        out.write_u8(values(i)[compressed_byte_offset]);
        out.write_u8(run as u8);
        for k in i..i + run {
            let v = values(k);
            for (dim, &prefix) in common_prefix_lengths.iter().enumerate().take(cfg.num_dims) {
                out.write_bytes(&v[dim * cfg.bytes_per_dim + prefix..(dim + 1) * cfg.bytes_per_dim]);
            }
        }
        i += run;
    }
}

/// BKDWriter.writeActualBounds + computeMinMax: per index dim with a
/// non-empty suffix, the min and max suffix over the leaf.
fn write_actual_bounds<'v>(
    out: &mut Output,
    cfg: &BkdConfig,
    common_prefix_lengths: &[usize],
    count: usize,
    values: &dyn Fn(usize) -> &'v [u8],
) {
    for (dim, &prefix) in common_prefix_lengths.iter().enumerate().take(cfg.num_index_dims) {
        let suffix_length = cfg.bytes_per_dim - prefix;
        if suffix_length > 0 {
            let offset = dim * cfg.bytes_per_dim + prefix;
            let range = offset..offset + suffix_length;
            let mut min = &values(0)[range.clone()];
            let mut max = min;
            for i in 1..count {
                let candidate = &values(i)[range.clone()];
                if min > candidate {
                    min = candidate;
                } else if max < candidate {
                    max = candidate;
                }
            }
            out.write_bytes(min);
            out.write_bytes(max);
        }
    }
}

/// BKDWriter.runLen: length of the run of equal bytes at `byte_offset`
/// starting at `start`, at most `end - start`.
fn run_len<'v>(values: &dyn Fn(usize) -> &'v [u8], start: usize, end: usize, byte_offset: usize) -> usize {
    let b = values(start)[byte_offset];
    for i in start + 1..end {
        let b2 = values(i)[byte_offset];
        debug_assert!(b2 >= b);
        if b != b2 {
            return i - start;
        }
    }
    end - start
}

/// DocIdsWriter.writeDocIds (BKD version 10) for one leaf.
pub(crate) fn write_doc_ids(docs: &[i32], out: &mut Output) {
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

/// BKDWriter.getNumLeftLeafNodes: leaves of the left subtree of a node with
/// `num_leaves` leaves (unbalanced leaves always go left).
pub(crate) fn num_left_leaves(num_leaves: usize) -> usize {
    debug_assert!(num_leaves > 1);
    let last_full_level = 63 - (num_leaves as u64).leading_zeros() as usize;
    let leaves_full_level = 1usize << last_full_level;
    let mut left = leaves_full_level / 2;
    let unbalanced = num_leaves - leaves_full_level;
    left += unbalanced.min(left);
    left
}

/// BKDWriter.packIndex: the recursive index as one byte[].
fn pack_index(cfg: &BkdConfig, tree: &BkdTree) -> Vec<u8> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut last_split_values = vec![0u8; cfg.bytes_per_dim * cfg.num_index_dims];
    let mut negative_deltas = vec![false; cfg.num_index_dims];
    let total = recurse_pack_index(
        cfg,
        tree,
        0,
        &mut blocks,
        &mut last_split_values,
        &mut negative_deltas,
        false,
        0,
        tree.leaf_fps.len(),
    );
    let out: Vec<u8> = blocks.concat();
    debug_assert_eq!(out.len(), total);
    out
}

/// BKDWriter.recursePackIndex. `last_split_values` holds, per index dim, the
/// split value last seen on the path from the root, against which this
/// node's split value is prefix-coded (first differing byte as a delta whose
/// sign is implied by the side we came from).
#[allow(clippy::too_many_arguments)]
fn recurse_pack_index(
    cfg: &BkdConfig,
    tree: &BkdTree,
    min_block_fp: i64,
    blocks: &mut Vec<Vec<u8>>,
    last_split_values: &mut [u8],
    negative_deltas: &mut [bool],
    is_left: bool,
    leaves_offset: usize,
    num_leaves: usize,
) -> usize {
    let bpd = cfg.bytes_per_dim;
    let mut buf = Output::new();
    if num_leaves == 1 {
        if is_left {
            debug_assert_eq!(tree.leaf_fps[leaves_offset], min_block_fp);
            return 0;
        }
        let delta = tree.leaf_fps[leaves_offset] - min_block_fp;
        debug_assert!(tree.leaf_fps.len() == num_leaves || delta > 0);
        buf.write_vlong(delta as u64);
        let n = buf.buf.len();
        blocks.push(buf.buf);
        return n;
    }
    let left_block_fp = if is_left {
        debug_assert_eq!(tree.leaf_fps[leaves_offset], min_block_fp);
        min_block_fp
    } else {
        let fp = tree.leaf_fps[leaves_offset];
        let delta = fp - min_block_fp;
        debug_assert!(tree.leaf_fps.len() == num_leaves || delta > 0);
        buf.write_vlong(delta as u64);
        fp
    };

    let num_left = num_left_leaves(num_leaves);
    let right_offset = leaves_offset + num_left;
    let split_offset = right_offset - 1;

    let split_dim = tree.split_dims[split_offset] as usize;
    let split_value = &tree.split_values[split_offset * bpd..(split_offset + 1) * bpd];
    let dim_start = split_dim * bpd;

    // common prefix with the last split value in this dim
    let prefix = common_prefix_length(split_value, &last_split_values[dim_start..dim_start + bpd]);
    let first_diff_byte_delta: i32 = if prefix < bpd {
        let mut d = split_value[prefix] as i32 - last_split_values[dim_start + prefix] as i32;
        if negative_deltas[split_dim] {
            d = -d;
        }
        debug_assert!(d > 0);
        d
    } else {
        0
    };
    // prefix, splitDim and the first differing byte's delta in one vint
    let code = (first_diff_byte_delta as usize * (1 + bpd) + prefix) * cfg.num_index_dims + split_dim;
    buf.write_vint(code as u32);
    // the split value, prefix coded vs. the parent's split value
    let suffix = bpd - prefix;
    if suffix > 1 {
        buf.write_bytes(&split_value[prefix + 1..]);
    }
    let sav_split_value: Vec<u8> = last_split_values[dim_start + prefix..dim_start + bpd].to_vec();
    last_split_values[dim_start + prefix..dim_start + bpd].copy_from_slice(&split_value[prefix..]);

    let num_bytes = buf.buf.len();
    blocks.push(buf.buf);
    // placeholder for the left subtree's byte size
    let idx_sav = blocks.len();
    blocks.push(Vec::new());

    let sav_negative_delta = negative_deltas[split_dim];
    negative_deltas[split_dim] = true;
    let left_num_bytes = recurse_pack_index(
        cfg,
        tree,
        left_block_fp,
        blocks,
        last_split_values,
        negative_deltas,
        true,
        leaves_offset,
        num_left,
    );
    let mut mid = Output::new();
    if num_left != 1 {
        mid.write_vint(left_num_bytes as u32);
    } else {
        debug_assert_eq!(left_num_bytes, 0);
    }
    let mid_len = mid.buf.len();
    blocks[idx_sav] = mid.buf;

    negative_deltas[split_dim] = false;
    let right_num_bytes = recurse_pack_index(
        cfg,
        tree,
        left_block_fp,
        blocks,
        last_split_values,
        negative_deltas,
        false,
        right_offset,
        num_leaves - num_left,
    );
    negative_deltas[split_dim] = sav_negative_delta;
    last_split_values[dim_start + prefix..dim_start + bpd].copy_from_slice(&sav_split_value);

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

    #[test]
    fn num_left_leaves_matches_heap_layout() {
        // BKDReader lays the tree out as a heap whose nodes >= numLeaves are
        // leaves; the writer's split must agree with it
        fn heap_leaves(node: usize, num_leaves: usize) -> usize {
            if node >= 2 * num_leaves {
                0
            } else if node >= num_leaves {
                1
            } else {
                heap_leaves(2 * node, num_leaves) + heap_leaves(2 * node + 1, num_leaves)
            }
        }
        for n in 2..300 {
            assert_eq!(num_left_leaves(n), heap_leaves(2, n), "numLeaves={n}");
        }
    }
}

