// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java
//   (writeFieldNDims, computePackedValueBounds, split, build for MutablePointTree)
//   lucene/core/src/java/org/apache/lucene/util/bkd/MutablePointTreeReaderUtils.java
//   lucene/core/src/java/org/apache/lucene/index/PointValuesWriter.java (flush tree)
//   lucene/core/src/java/org/apache/lucene/util/NumericUtils.java (subtract)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// BKD writing for fields with 2+ dimensions, as Lucene90PointsWriter reaches
// it at flush: the buffered points (PointValuesWriter's MutablePointTree, an
// ord permutation over values kept in insertion order) are recursively
// partitioned in place around the median of the chosen split dimension
// (radix select keyed on the split dim's bytes past the cell's common prefix
// and then the docID's bits), and each leaf is sorted on the dimension with
// the fewest distinct bytes after its common prefix before being written.
// Which points share a leaf, their order inside it and the split values all
// follow from the exact swap sequence of Lucene's selectors/sorters, so those
// are ported verbatim (sorter.rs) and driven through the same ord swaps.
//
// JVM artifacts not transliterated: scratch BytesRef reuse, the shared
// commonPrefixLengths/scratch fields, aliasing of the min/max bound arrays
// between recursion levels (each level owns its bounds here; the aliased
// arrays are never read again after a child recursion, so this is
// equivalent), the IORunnable finalizer indirection.

use std::cmp::Ordering;

use crate::output::Output;
use crate::points_writer::{
    common_prefix_length, count_docs, num_left_leaves, write_common_prefixes, write_leaf_block_docs,
    write_leaf_block_packed_values, BkdConfig, BkdTree,
};
use crate::sorter::{intro_select, intro_sort, radix_select, PivotOps, RadixSelect};

/// BKDWriter.SPLITS_BEFORE_EXACT_BOUNDS
const SPLITS_BEFORE_EXACT_BOUNDS: usize = 4;

/// The MutablePointTree PointValuesWriter.flush hands to the writer: values
/// and docIDs in insertion order, addressed through a swappable ord array.
struct PointTree<'a> {
    packed: &'a [u8],
    docs: &'a [i32],
    ords: Vec<u32>,
    pbl: usize,
}

impl<'a> PointTree<'a> {
    fn value_of_ord(&self, ord: u32) -> &'a [u8] {
        let packed: &'a [u8] = self.packed;
        let start = ord as usize * self.pbl;
        &packed[start..start + self.pbl]
    }

    /// getValue(i)
    fn value(&self, i: usize) -> &'a [u8] {
        self.value_of_ord(self.ords[i])
    }

    /// getDocID(i)
    fn doc(&self, i: usize) -> i32 {
        self.docs[self.ords[i] as usize]
    }

    /// getByteAt(i, k)
    fn byte_at(&self, i: usize, k: usize) -> u8 {
        self.packed[self.ords[i] as usize * self.pbl + k]
    }

    fn swap(&mut self, i: usize, j: usize) {
        self.ords.swap(i, j);
    }
}

/// BKDWriter.writeFieldNDims: writes the leaf blocks to `data_out` and
/// returns what writeIndex needs.
pub(crate) fn write_field_n_dims(
    cfg: &BkdConfig,
    points: &[(Vec<u8>, i32)],
    max_doc: i32,
    data_out: &mut Output,
) -> BkdTree {
    assert!(cfg.num_dims > 1);
    let point_count = points.len();
    assert!(point_count > 0);
    let pbl = cfg.packed_bytes_length();
    let mut packed: Vec<u8> = Vec::with_capacity(point_count * pbl);
    let mut docs: Vec<i32> = Vec::with_capacity(point_count);
    for (v, d) in points {
        packed.extend_from_slice(v);
        docs.push(*d);
    }
    let mut tree = PointTree { packed: &packed, docs: &docs, ords: (0..point_count as u32).collect(), pbl };

    let num_leaves = point_count.div_ceil(cfg.max_points_in_leaf);
    let num_splits = num_leaves - 1;
    // checkMaxLeafNodeCount (approximately: Lucene's limit is
    // ArrayUtil.MAX_ARRAY_LENGTH, a few bytes below i32::MAX)
    assert!(cfg.bytes_per_dim * num_leaves <= i32::MAX as usize - 8, "too many nodes");
    assert!(point_count <= u32::MAX as usize);

    let mut split_values = vec![0u8; num_splits * cfg.bytes_per_dim];
    let mut split_dims = vec![0u8; num_splits];
    let mut leaf_fps = vec![0i64; num_leaves];

    // min/max of the whole field
    let pibl = cfg.packed_index_bytes_length();
    let mut min_packed = vec![0u8; pibl];
    let mut max_packed = vec![0u8; pibl];
    compute_packed_value_bounds(cfg, &tree, 0, point_count, &mut min_packed, &mut max_packed);
    let doc_count = count_docs(docs.iter().copied(), max_doc);

    let data_start_fp = data_out.len() as i64;
    let mut parent_splits = vec![0usize; cfg.num_index_dims];
    let mut b = Builder {
        cfg,
        max_doc,
        out: data_out,
        split_values: &mut split_values,
        split_dims: &mut split_dims,
        leaf_fps: &mut leaf_fps,
        total_leaves: num_leaves,
    };
    b.build(
        0,
        num_leaves,
        &mut tree,
        0,
        point_count,
        min_packed.clone(),
        max_packed.clone(),
        &mut parent_splits,
    );
    debug_assert!(parent_splits.iter().all(|&s| s == 0));

    BkdTree {
        data_start_fp,
        leaf_fps,
        split_values,
        split_dims,
        min_packed,
        max_packed,
        point_count: point_count as u64,
        doc_count,
    }
}

/// BKDWriter.computePackedValueBounds(MutablePointTree, ...) over the index
/// dims of [from, to).
fn compute_packed_value_bounds(
    cfg: &BkdConfig,
    tree: &PointTree<'_>,
    from: usize,
    to: usize,
    min_packed: &mut [u8],
    max_packed: &mut [u8],
) {
    if from == to {
        return;
    }
    let pibl = cfg.packed_index_bytes_length();
    let bpd = cfg.bytes_per_dim;
    let first = tree.value(from);
    min_packed[..pibl].copy_from_slice(&first[..pibl]);
    max_packed[..pibl].copy_from_slice(&first[..pibl]);
    for i in from + 1..to {
        let v = tree.value(i);
        for dim in 0..cfg.num_index_dims {
            let r = dim * bpd..(dim + 1) * bpd;
            if v[r.clone()] < min_packed[r.clone()] {
                min_packed[r.clone()].copy_from_slice(&v[r]);
            } else if v[r.clone()] > max_packed[r.clone()] {
                max_packed[r.clone()].copy_from_slice(&v[r]);
            }
        }
    }
}

/// NumericUtils.subtract: big-endian unsigned a - b over one dimension
/// (a >= b).
fn subtract(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; a.len()];
    let mut borrow = 0i32;
    for i in (0..a.len()).rev() {
        let mut diff = a[i] as i32 - b[i] as i32 - borrow;
        if diff < 0 {
            diff += 256;
            borrow = 1;
        } else {
            borrow = 0;
        }
        result[i] = diff as u8;
    }
    assert_eq!(borrow, 0, "a < b");
    result
}

struct Builder<'o> {
    cfg: &'o BkdConfig,
    max_doc: i32,
    out: &'o mut Output,
    split_values: &'o mut [u8],
    split_dims: &'o mut [u8],
    leaf_fps: &'o mut [i64],
    /// leafBlockFPs.length: lets an inner node know whether it is the root
    total_leaves: usize,
}

impl Builder<'_> {
    /// BKDWriter.split: pick the next dimension to split on.
    fn split(&self, min_packed: &[u8], max_packed: &[u8], parent_splits: &[usize]) -> usize {
        let bpd = self.cfg.bytes_per_dim;
        // a dimension split less than half as often as the most split one,
        // if it is not single-valued, comes first so every dim gets indexed
        let max_num_splits = parent_splits.iter().copied().max().unwrap_or(0);
        for dim in 0..self.cfg.num_index_dims {
            let r = dim * bpd..(dim + 1) * bpd;
            if parent_splits[dim] < max_num_splits / 2 && min_packed[r.clone()] != max_packed[r] {
                return dim;
            }
        }
        // otherwise the dimension with the largest span (first one on ties)
        let mut split_dim: Option<usize> = None;
        let mut best: Vec<u8> = Vec::new();
        for dim in 0..self.cfg.num_index_dims {
            let r = dim * bpd..(dim + 1) * bpd;
            let diff = subtract(&max_packed[r.clone()], &min_packed[r]);
            if split_dim.is_none() || diff > best {
                best = diff;
                split_dim = Some(dim);
            }
        }
        split_dim.expect("at least one index dimension")
    }

    /// BKDWriter.build(..., MutablePointTree reader, ...): recursively
    /// partitions [from, to) and writes the leaves left to right.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &mut self,
        leaves_offset: usize,
        num_leaves: usize,
        tree: &mut PointTree<'_>,
        from: usize,
        to: usize,
        mut min_packed: Vec<u8>,
        mut max_packed: Vec<u8>,
        parent_splits: &mut [usize],
    ) {
        let cfg = *self.cfg;
        let bpd = cfg.bytes_per_dim;
        if num_leaves == 1 {
            self.write_leaf(leaves_offset, tree, from, to);
            return;
        }

        // inner node: choose the split dimension
        let split_dim = if cfg.num_index_dims == 1 {
            0
        } else {
            // for more than 2 index dims the node's exact bounds are
            // recomputed every SPLITS_BEFORE_EXACT_BOUNDS splits (not at the
            // root, whose bounds are exact already)
            if num_leaves != self.total_leaves
                && cfg.num_index_dims > 2
                && parent_splits.iter().sum::<usize>() % SPLITS_BEFORE_EXACT_BOUNDS == 0
            {
                compute_packed_value_bounds(&cfg, tree, from, to, &mut min_packed, &mut max_packed);
            }
            self.split(&min_packed, &max_packed, parent_splits)
        };

        let num_left_leaf_nodes = num_left_leaves(num_leaves);
        // the left subtree gets full leaves
        let mid = from + num_left_leaf_nodes * cfg.max_points_in_leaf;

        let dim_range = split_dim * bpd..(split_dim + 1) * bpd;
        let common_prefix_len = common_prefix_length(&min_packed[dim_range.clone()], &max_packed[dim_range.clone()]);

        partition(&cfg, self.max_doc, split_dim, common_prefix_len, tree, from, to, mid);

        let right_offset = leaves_offset + num_left_leaf_nodes;
        let split_offset = right_offset - 1;
        // the split value: the split dim of the first point of the right half
        let split_value = &tree.value(mid)[dim_range.clone()];
        self.split_dims[split_offset] = split_dim as u8;
        self.split_values[split_offset * bpd..(split_offset + 1) * bpd].copy_from_slice(split_value);

        let pibl = cfg.packed_index_bytes_length();
        let mut min_split_packed = min_packed[..pibl].to_vec();
        let mut max_split_packed = max_packed[..pibl].to_vec();
        min_split_packed[dim_range.clone()].copy_from_slice(split_value);
        max_split_packed[dim_range].copy_from_slice(split_value);

        parent_splits[split_dim] += 1;
        self.build(leaves_offset, num_left_leaf_nodes, tree, from, mid, min_packed, max_split_packed, parent_splits);
        self.build(
            right_offset,
            num_leaves - num_left_leaf_nodes,
            tree,
            mid,
            to,
            min_split_packed,
            max_packed,
            parent_splits,
        );
        parent_splits[split_dim] -= 1;
    }

    /// The leaf branch of BKDWriter.build (MutablePointTree).
    fn write_leaf(&mut self, leaves_offset: usize, tree: &mut PointTree<'_>, from: usize, to: usize) {
        let cfg = *self.cfg;
        let bpd = cfg.bytes_per_dim;
        let count = to - from;
        assert!(count <= cfg.max_points_in_leaf);

        // per-dim common prefixes (against the first point)
        let mut common_prefix_lengths = vec![bpd; cfg.num_dims];
        let first = tree.value(from);
        for i in from + 1..to {
            let v = tree.value(i);
            for (dim, cpl) in common_prefix_lengths.iter_mut().enumerate() {
                let r = dim * bpd..(dim + 1) * bpd;
                *cpl = (*cpl).min(common_prefix_length(&first[r.clone()], &v[r]));
            }
        }

        // the dimension with the fewest distinct bytes right after its common
        // prefix becomes the sort (and run-length) dimension. Lucene counts
        // the points from + 1 .. to only: the point at `from` is not looked
        // at, which is part of the contract.
        let mut used_bytes: Vec<Option<[u64; 4]>> = common_prefix_lengths
            .iter()
            .map(|&cpl| if cpl < bpd { Some([0u64; 4]) } else { None })
            .collect();
        for i in from + 1..to {
            for (dim, used) in used_bytes.iter_mut().enumerate() {
                if let Some(bits) = used {
                    let b = tree.byte_at(i, dim * bpd + common_prefix_lengths[dim]) as usize;
                    bits[b >> 6] |= 1u64 << (b & 63);
                }
            }
        }
        let mut sorted_dim = 0usize;
        let mut sorted_dim_cardinality = u32::MAX;
        for (dim, used) in used_bytes.iter().enumerate() {
            if let Some(bits) = used {
                let cardinality: u32 = bits.iter().map(|w| w.count_ones()).sum();
                if cardinality < sorted_dim_cardinality {
                    sorted_dim = dim;
                    sorted_dim_cardinality = cardinality;
                }
            }
        }

        sort_by_dim(&cfg, sorted_dim, tree, from, to);

        // number of runs of equal values (all dims) in the sorted leaf
        let leaf_cardinality = 1 + (from + 1..to).filter(|&i| tree.value(i) != tree.value(i - 1)).count();

        self.leaf_fps[leaves_offset] = self.out.len() as i64;

        let docs: Vec<i32> = (from..to).map(|i| tree.doc(i)).collect();
        write_leaf_block_docs(self.out, &docs);

        write_common_prefixes(self.out, &cfg, &common_prefix_lengths, tree.value(from));

        let leaf: &PointTree<'_> = tree;
        write_leaf_block_packed_values(
            self.out,
            &cfg,
            &mut common_prefix_lengths,
            count,
            sorted_dim,
            &|i| leaf.value(from + i),
            leaf_cardinality,
        );
    }
}

/// MutablePointTreeReaderUtils.sortByDim: IntroSorter on (sorted dim bytes,
/// data-only dim bytes, docID).
fn sort_by_dim(cfg: &BkdConfig, sorted_dim: usize, tree: &mut PointTree<'_>, from: usize, to: usize) {
    struct ByDim<'t, 'a> {
        tree: &'t mut PointTree<'a>,
        dim_range: std::ops::Range<usize>,
        data_range: std::ops::Range<usize>,
        pivot_ord: u32,
        pivot_doc: i32,
    }
    impl PivotOps for ByDim<'_, '_> {
        fn swap(&mut self, i: usize, j: usize) {
            self.tree.swap(i, j);
        }
        fn set_pivot(&mut self, i: usize) {
            self.pivot_ord = self.tree.ords[i];
            self.pivot_doc = self.tree.doc(i);
        }
        fn compare_pivot(&mut self, j: usize) -> Ordering {
            let pivot = self.tree.value_of_ord(self.pivot_ord);
            let other = self.tree.value(j);
            pivot[self.dim_range.clone()]
                .cmp(&other[self.dim_range.clone()])
                .then_with(|| pivot[self.data_range.clone()].cmp(&other[self.data_range.clone()]))
                .then_with(|| self.pivot_doc.cmp(&self.tree.doc(j)))
        }
    }
    let start = sorted_dim * cfg.bytes_per_dim;
    let mut sorter = ByDim {
        tree,
        dim_range: start..start + cfg.bytes_per_dim,
        data_range: cfg.packed_index_bytes_length()..cfg.packed_bytes_length(),
        pivot_ord: 0,
        pivot_doc: -1,
    };
    intro_sort(&mut sorter, from, to);
}

/// PackedInts.bitsRequired(int)
fn bits_required(max_value: i32) -> u32 {
    assert!(max_value >= 0);
    (32 - (max_value as u32).leading_zeros()).max(1)
}

/// MutablePointTreeReaderUtils.partition: reorder [from, to) so that
/// [from, mid) <= mid <= (mid, to) on (split dim bytes, data-only dims,
/// docID), with a RadixSelector over those keys whose fallback is an
/// IntroSelector on the same order.
#[allow(clippy::too_many_arguments)]
fn partition(
    cfg: &BkdConfig,
    max_doc: i32,
    split_dim: usize,
    common_prefix_len: usize,
    tree: &mut PointTree<'_>,
    from: usize,
    to: usize,
    mid: usize,
) {
    let bpd = cfg.bytes_per_dim;
    let dim_cmp_bytes = bpd - common_prefix_len;
    let data_cmp_bytes = (cfg.num_dims - cfg.num_index_dims) * bpd + dim_cmp_bytes;
    let bits_per_doc_id = bits_required(max_doc - 1) as usize;
    let mut selector = PartitionSelector {
        tree,
        cfg: *cfg,
        dim_start: split_dim * bpd,
        dim_offset: split_dim * bpd + common_prefix_len,
        dim_cmp_bytes,
        data_cmp_bytes,
        bits_per_doc_id,
        max_length: data_cmp_bytes + bits_per_doc_id.div_ceil(8),
    };
    radix_select(&mut selector, from, to, mid);
}

struct PartitionSelector<'t, 'a> {
    tree: &'t mut PointTree<'a>,
    cfg: BkdConfig,
    dim_start: usize,
    dim_offset: usize,
    dim_cmp_bytes: usize,
    data_cmp_bytes: usize,
    bits_per_doc_id: usize,
    max_length: usize,
}

impl RadixSelect for PartitionSelector<'_, '_> {
    fn max_length(&self) -> usize {
        self.max_length
    }

    fn byte_at(&self, i: usize, k: usize) -> i32 {
        if k < self.dim_cmp_bytes {
            self.tree.byte_at(i, self.dim_offset + k) as i32
        } else if k < self.data_cmp_bytes {
            self.tree.byte_at(i, self.cfg.packed_index_bytes_length() + k - self.dim_cmp_bytes) as i32
        } else {
            // docID bits, most significant first; the last byte may overlap
            // the previous one when bitsPerDocId is not a multiple of 8
            let shift = self.bits_per_doc_id as i32 - (((k - self.data_cmp_bytes + 1) << 3) as i32);
            (((self.tree.doc(i) as u32) >> shift.max(0)) & 0xFF) as i32
        }
    }

    fn swap(&mut self, i: usize, j: usize) {
        self.tree.swap(i, j);
    }

    fn fallback_select(&mut self, from: usize, to: usize, k: usize, d: usize) {
        let pibl = self.cfg.packed_index_bytes_length();
        let data_start = if d < self.dim_cmp_bytes { pibl } else { pibl + d - self.dim_cmp_bytes };
        let data_end = self.cfg.num_dims * self.cfg.bytes_per_dim;
        let mut fallback = PartitionFallback {
            tree: &mut *self.tree,
            d,
            dim_range: self.dim_start..self.dim_start + self.cfg.bytes_per_dim,
            data_range: data_start..data_end,
            dim_cmp_bytes: self.dim_cmp_bytes,
            data_cmp_bytes: self.data_cmp_bytes,
            pivot_ord: 0,
            pivot_doc: 0,
        };
        intro_select(&mut fallback, from, to, k);
    }
}

/// The IntroSelector partition's getFallbackSelector(k) returns: compares
/// the split dim (unless byte d is already past it), the data-only dims
/// (unless past them) and then docIDs.
struct PartitionFallback<'t, 'a> {
    tree: &'t mut PointTree<'a>,
    d: usize,
    dim_range: std::ops::Range<usize>,
    data_range: std::ops::Range<usize>,
    dim_cmp_bytes: usize,
    data_cmp_bytes: usize,
    pivot_ord: u32,
    pivot_doc: i32,
}

impl PivotOps for PartitionFallback<'_, '_> {
    fn swap(&mut self, i: usize, j: usize) {
        self.tree.swap(i, j);
    }

    fn set_pivot(&mut self, i: usize) {
        self.pivot_ord = self.tree.ords[i];
        self.pivot_doc = self.tree.doc(i);
    }

    fn compare_pivot(&mut self, j: usize) -> Ordering {
        let pivot = self.tree.value_of_ord(self.pivot_ord);
        let other = self.tree.value(j);
        if self.d < self.dim_cmp_bytes {
            let c = pivot[self.dim_range.clone()].cmp(&other[self.dim_range.clone()]);
            if c != Ordering::Equal {
                return c;
            }
        }
        if self.d < self.data_cmp_bytes {
            let c = pivot[self.data_range.clone()].cmp(&other[self.data_range.clone()]);
            if c != Ordering::Equal {
                return c;
            }
        }
        self.pivot_doc.cmp(&self.tree.doc(j))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_borrows_across_bytes() {
        assert_eq!(subtract(&[0x01, 0x00, 0x00, 0x00], &[0x00, 0x00, 0x00, 0x01]), vec![0x00, 0xFF, 0xFF, 0xFF]);
        assert_eq!(subtract(&[0x12, 0x34], &[0x12, 0x34]), vec![0, 0]);
        assert_eq!(subtract(&[0x80, 0x00, 0x00, 0x00, 0x05], &[0x7F, 0xFF, 0xFF, 0xFF, 0x06]), vec![0, 0, 0, 0, 0xFF]);
    }

    #[test]
    fn bits_required_matches_packed_ints() {
        assert_eq!(bits_required(0), 1);
        assert_eq!(bits_required(1), 1);
        assert_eq!(bits_required(2), 2);
        assert_eq!(bits_required(255), 8);
        assert_eq!(bits_required(256), 9);
        assert_eq!(bits_required(i32::MAX), 31);
    }

    /// partition puts the `mid` smallest (split dim, docID) keys on the left
    /// for every split dim / prefix / doc-bit width combination.
    #[test]
    fn partition_selects_median_by_dim_then_doc() {
        let cfg = BkdConfig::new(2, 2, 3);
        let n = 2000usize;
        let mut x: u64 = 7;
        let mut packed = Vec::new();
        let mut docs = Vec::new();
        for i in 0..n {
            for _ in 0..6 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                // few distinct bytes so ties on the dim are frequent
                packed.push(((x >> 40) % 5) as u8);
            }
            docs.push((i / 3) as i32);
        }
        for max_doc in [n as i32 / 3 + 1, 70_000] {
            for split_dim in 0..2 {
                for mid in [0usize, 1, 511, 1024, 1999] {
                    let mut tree = PointTree { packed: &packed, docs: &docs, ords: (0..n as u32).collect(), pbl: 6 };
                    partition(&cfg, max_doc, split_dim, 0, &mut tree, 0, n, mid);
                    let key = |t: &PointTree<'_>, i: usize| {
                        (t.value(i)[split_dim * 3..split_dim * 3 + 3].to_vec(), t.doc(i))
                    };
                    let pivot = key(&tree, mid);
                    assert!((0..mid).all(|i| key(&tree, i) <= pivot));
                    assert!((mid + 1..n).all(|i| key(&tree, i) >= pivot));
                    let mut ords = tree.ords.clone();
                    ords.sort();
                    assert_eq!(ords, (0..n as u32).collect::<Vec<_>>());
                }
            }
        }
    }

    use crate::points::{self, PointsFieldMeta};
    use crate::points_writer::{build_points_files, PointsFieldIn};

    const SEG_ID: [u8; 16] = [0x5A; 16];
    /// CodecUtil index header lengths: magic(4) + string(1 + name) +
    /// version(4) + id(16) + suffix string(1 + 0)
    const KDM_HEADER: usize = 4 + 1 + 24 + 4 + 16 + 1; // "Lucene90PointsFormatMeta"
    const KDI_HEADER: usize = 4 + 1 + 25 + 4 + 16 + 1; // "Lucene90PointsFormatIndex"
    const KDD_HEADER: usize = 4 + 1 + 24 + 4 + 16 + 1; // "Lucene90PointsFormatData"
    const FOOTER: usize = 16;

    fn write_and_read(
        field: PointsFieldIn,
        max_doc: i32,
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>, PointsFieldMeta) {
        let (kdm, kdi, kdd) = build_points_files(&SEG_ID, "", &[field], max_doc);
        points::check_data_file(&kdd, &SEG_ID, "").unwrap();
        let mut metas = points::read_meta(&kdm, &kdi, &SEG_ID, "").unwrap();
        assert_eq!(metas.len(), 1);
        let meta = metas.remove(0);
        (kdm, kdi, kdd, meta)
    }

    fn be4(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }

    fn point2(a: u32, b: u32) -> Vec<u8> {
        let mut v = be4(a).to_vec();
        v.extend_from_slice(&be4(b));
        v
    }

    /// Expected BKD meta entry of a one-field file (BKDWriter.writeIndex).
    #[allow(clippy::too_many_arguments)]
    fn expected_meta_entry(
        field_number: i32,
        num_dims: u8,
        num_leaves: u8,
        min: &[u8],
        max: &[u8],
        point_count: u8,
        doc_count: u8,
        packed_index_len: u8,
    ) -> Vec<u8> {
        let mut e = field_number.to_le_bytes().to_vec();
        e.extend_from_slice(&[0x3F, 0xD7, 0x6C, 0x17, 3, b'B', b'K', b'D', 0, 0, 0, 10]); // header "BKD" v10
        e.extend_from_slice(&[num_dims, num_dims, 0x80, 0x04, 4, num_leaves]); // dims, 512, bpd 4
        e.extend_from_slice(min);
        e.extend_from_slice(max);
        e.extend_from_slice(&[point_count, doc_count, packed_index_len]);
        e.extend_from_slice(&(KDD_HEADER as i64).to_le_bytes()); // dataStartFP
        e.extend_from_slice(&(KDI_HEADER as i64).to_le_bytes()); // indexStartFP
        e
    }

    /// Golden, one high-cardinality leaf. Derivation (BKDWriter.build leaf
    /// branch, numLeaves == 1 so no partition):
    /// * points in insertion order p0=(5, 0x100) doc0, p1=(3, 0x200) doc1,
    ///   p2=(7, 0x100) doc2 (4-byte big-endian dims)
    /// * common prefixes vs p0: dim0 min(3, 3) = 3; dim1 min(2, 4) = 2
    /// * usedBytes over p1, p2 only (from + 1): dim0 {03, 07} -> 2, dim1
    ///   {02, 01} -> 2; the tie keeps sortedDim 0 (strict <). Counting p0 as
    ///   well would give 3 vs 2 and pick dim 1, so this pins the quirk.
    /// * sortByDim(0): insertion sort (size <= 16): compare(p0, p1) > 0 ->
    ///   swap; compare(p0, p2) < 0 -> order p1, p0, p2; docs 1, 0, 2
    /// * leafCardinality 3 == count -> high cardinality (cost 0 < 1)
    #[test]
    fn golden_single_high_cardinality_leaf() {
        let field = PointsFieldIn {
            field_number: 7,
            num_dims: 2,
            bytes_per_dim: 4,
            points: vec![(point2(5, 0x100), 0), (point2(3, 0x200), 1), (point2(7, 0x100), 2)],
        };
        let (kdm, kdi, kdd, meta) = write_and_read(field, 3);
        let leaf: Vec<u8> = vec![
            0x03, // count
            // DocIdsWriter: [1, 0, 2] not sorted, max - min + 1 = 3 <= 0xFFFF
            // -> DELTA_BPV_16, vint min 0, one LE int (1 << 16 | 0), odd
            // tail as LE short 2
            0x10, 0x00, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00,
            // common prefixes of p1 (first after sorting): 3 x 00, 2 x 00
            0x03, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00,
            0x00, // sortedDim 0 (high cardinality)
            // writeActualBounds: dim0 suffix (1 byte) min 03 max 07; dim1
            // suffix (2 bytes) min 01 00 max 02 00
            0x03, 0x07, 0x01, 0x00, 0x02, 0x00,
            // runs on dim0 byte 3 (prefix bumped to 4): (03 x1: dim1 02 00),
            // (05 x1: 01 00), (07 x1: 01 00)
            0x03, 0x01, 0x02, 0x00, 0x05, 0x01, 0x01, 0x00, 0x07, 0x01, 0x01, 0x00,
        ];
        assert_eq!(&kdd[KDD_HEADER..kdd.len() - FOOTER], &leaf[..]);
        // numLeaves == 1: the root is a non-left leaf, its vlong fp delta
        // from 0 is the leaf's absolute file pointer (50 = 0x32)
        assert_eq!(&kdi[KDI_HEADER..kdi.len() - FOOTER], &[0x32]);
        // computePackedValueBounds over insertion order: min (3, 0x100),
        // max (7, 0x200); 3 points in 3 docs; packed index of 1 byte
        let entry = expected_meta_entry(7, 2, 1, &point2(3, 0x100), &point2(7, 0x200), 3, 3, 1);
        assert_eq!(&kdm[KDM_HEADER..KDM_HEADER + entry.len()], &entry[..]);
        let mut tail = (-1i32).to_le_bytes().to_vec();
        tail.extend_from_slice(&(kdi.len() as i64).to_le_bytes());
        tail.extend_from_slice(&(kdd.len() as i64).to_le_bytes());
        assert_eq!(&kdm[KDM_HEADER + entry.len()..kdm.len() - FOOTER], &tail[..]);

        let block = points::read_leaf(&kdd, &meta, KDD_HEADER as i64).unwrap();
        assert_eq!(block.docs, vec![1, 0, 2]);
        assert_eq!(block.compressed_dim, 0);
        assert_eq!(block.values, vec![point2(3, 0x200), point2(5, 0x100), point2(7, 0x100)]);
        assert_eq!(block.actual_bounds, Some((point2(3, 0x100), point2(7, 0x200))));
    }

    /// Golden, one low-cardinality leaf with a fully shared dimension:
    /// A=(1, 9) twice in doc0, B=(2, 9) twice in doc1.
    /// * prefixes: dim0 3, dim1 4 (no usedBytes for dim1) -> sortedDim 0
    /// * insertion sort keeps the order (ties on (dim0, doc) are equal)
    /// * leafCardinality 2; runs on dim0 byte 3: [01 01][02 02] -> 2 runs:
    ///   high = 4 * (8 - 7 - 1) + 2 * 2 = 4, low = 2 * (8 - 7 + 1) = 4,
    ///   low <= high -> -2
    #[test]
    fn golden_single_low_cardinality_leaf() {
        let a = point2(1, 9);
        let b = point2(2, 9);
        let field = PointsFieldIn {
            field_number: 2,
            num_dims: 2,
            bytes_per_dim: 4,
            points: vec![(a.clone(), 0), (a.clone(), 0), (b.clone(), 1), (b.clone(), 1)],
        };
        let (kdm, kdi, kdd, meta) = write_and_read(field, 2);
        let leaf: Vec<u8> = vec![
            0x04, // count
            // [0, 0, 1, 1]: not strictly sorted -> DELTA_BPV_16, vint min 0,
            // LE ints (d2 | d0 << 16) = 1 and (d3 | d1 << 16) = 1, even count
            0x10, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            // prefixes: dim0 3 x 00; dim1 all 4 bytes 00 00 00 09
            0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x09,
            0xFE, // low cardinality
            // actual bounds: dim0 suffix min 01 max 02; dim1 has no suffix
            0x01, 0x02,
            // (vint 2, dim0 suffix 01), (vint 2, dim0 suffix 02)
            0x02, 0x01, 0x02, 0x02,
        ];
        assert_eq!(&kdd[KDD_HEADER..kdd.len() - FOOTER], &leaf[..]);
        assert_eq!(&kdi[KDI_HEADER..kdi.len() - FOOTER], &[0x32]);
        let entry = expected_meta_entry(2, 2, 1, &a, &b, 4, 2, 1);
        assert_eq!(&kdm[KDM_HEADER..KDM_HEADER + entry.len()], &entry[..]);
        let block = points::read_leaf(&kdd, &meta, KDD_HEADER as i64).unwrap();
        assert_eq!(block.compressed_dim, -2);
        assert_eq!(block.values, vec![a.clone(), a, b.clone(), b]);
    }

    /// Golden, two leaves (one split). Point i (0..=512) = (i, 0x01000000 +
    /// i % 7), doc i.
    /// * root: parentSplits all 0 -> no "under-split" dim; spans dim0 0x200 >
    ///   dim1 6 -> split dim 0. Keys are distinct, so partition at mid = 512
    ///   leaves points 0..511 left, and the split value is point 512's dim0
    ///   = 00 00 02 00.
    /// * left leaf: prefixes dim0 2 (00 00), dim1 3 (01 00 00); usedBytes
    ///   dim0 {00, 01} = 2 < dim1 7 -> sortedDim 0 -> docs 0..511 ascending
    ///   -> CONTINUOUS_IDS (FE, vint 0); cardinality 512 == count -> high
    ///   cardinality: bounds dim0 00 00..01 FF, dim1 00..06; runs on dim0
    ///   byte 2 capped at 255: 255 x 00, 1 x 00, 255 x 01, 1 x 01; 2 bytes
    ///   per value. Size 2 + 2 + 7 + 1 + 6 + (4 * 2 + 512 * 2) = 1050.
    /// * right leaf: one point: CONTINUOUS_IDS vint 512, full prefixes, -1.
    /// * index: root vlong 50 (left leaf fp); code = (delta 2 * (1 + 4) +
    ///   prefix 2) * 2 dims + dim 0 = 24; suffix 2 -> 1 trailing byte 00;
    ///   left child is a left leaf (nothing, no leftNumBytes since it is a
    ///   single leaf); right leaf vlong(1050) = 9A 08.
    #[test]
    fn golden_two_leaves() {
        let points: Vec<(Vec<u8>, i32)> = (0..=512u32).map(|i| (point2(i, 0x0100_0000 + i % 7), i as i32)).collect();
        let field = PointsFieldIn { field_number: 0, num_dims: 2, bytes_per_dim: 4, points };
        let (kdm, kdi, kdd, meta) = write_and_read(field, 513);
        assert_eq!(&kdi[KDI_HEADER..kdi.len() - FOOTER], &[0x32, 0x18, 0x00, 0x9A, 0x08]);
        let entry = expected_meta_entry(0, 2, 2, &point2(0, 0x0100_0000), &point2(512, 0x0100_0006), 0, 0, 5);
        // point/doc counts (513) are 2-byte vints: compare around them
        let head = KDM_HEADER + 4 + 12 + 6 + 16;
        assert_eq!(&kdm[KDM_HEADER..head], &entry[..head - KDM_HEADER]);
        assert_eq!(&kdm[head..head + 5], &[0x81, 0x04, 0x81, 0x04, 0x05]);
        assert_eq!(&kdm[head + 5..head + 21], &entry[entry.len() - 16..]);

        let left_len = 1050;
        assert_eq!(kdd.len(), KDD_HEADER + left_len + 15 + FOOTER);
        let left = &kdd[KDD_HEADER..KDD_HEADER + left_len];
        assert_eq!(&left[..20], &[
            0x80, 0x04, // count 512
            0xFE, 0x00, // CONTINUOUS_IDS from doc 0
            0x02, 0x00, 0x00, 0x03, 0x01, 0x00, 0x00, // prefixes
            0x00, // sortedDim 0
            0x00, 0x00, 0x01, 0xFF, 0x00, 0x06, // actual bounds
            0x00, 0xFF, // first run: byte 00, 255 values
        ]);
        assert_eq!(&left[20..24], &[0x00, 0x00, 0x01, 0x01]); // values 0, 1
        let right = &kdd[KDD_HEADER + left_len..kdd.len() - FOOTER];
        assert_eq!(right, &[0x01, 0xFE, 0x80, 0x04, 0x04, 0x00, 0x00, 0x02, 0x00, 0x04, 0x01, 0x00, 0x00, 0x01, 0xFF]);

        let cells = points::leaf_cells(&meta).unwrap();
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].fp, KDD_HEADER as i64);
        assert_eq!(cells[1].fp, (KDD_HEADER + left_len) as i64);
        assert_eq!(cells[0].max_packed[..4], be4(512));
        assert_eq!(cells[1].min_packed[..4], be4(512));
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    /// Writes, reads back and checks every structural invariant of an N-dim
    /// field: meta, the multiset of (value, doc), leaf sizes, leaf order
    /// within cells, per-leaf sort order and actual bounds.
    fn check_round_trip(num_dims: usize, bpd: usize, points: Vec<(Vec<u8>, i32)>, max_doc: i32) {
        let n = points.len();
        let field = PointsFieldIn { field_number: 4, num_dims, bytes_per_dim: bpd, points: points.clone() };
        let (_kdm, _kdi, kdd, meta) = write_and_read(field, max_doc);
        assert_eq!(meta.num_dims as usize, num_dims);
        assert_eq!(meta.num_index_dims as usize, num_dims);
        assert_eq!(meta.bytes_per_dim as usize, bpd);
        assert_eq!(meta.max_points_in_leaf, 512);
        assert_eq!(meta.bkd_version, 10);
        assert_eq!(meta.num_leaves as usize, n.div_ceil(512));
        assert_eq!(meta.point_count as usize, n);
        let mut docs: Vec<i32> = points.iter().map(|p| p.1).collect();
        docs.sort();
        docs.dedup();
        assert_eq!(meta.doc_count as usize, docs.len());
        for d in 0..num_dims {
            let r = d * bpd..(d + 1) * bpd;
            let min = points.iter().map(|p| &p.0[r.clone()]).min().unwrap();
            let max = points.iter().map(|p| &p.0[r.clone()]).max().unwrap();
            assert_eq!(&meta.min_packed[r.clone()], min);
            assert_eq!(&meta.max_packed[r.clone()], max);
        }

        let mut expected: Vec<(Vec<u8>, i32)> = points;
        expected.sort();
        let mut got: Vec<(Vec<u8>, i32)> =
            points::read_all_points(&kdd, &meta).unwrap().into_iter().map(|e| (e.value, e.doc)).collect();
        got.sort();
        assert_eq!(got, expected);

        let cells = points::leaf_cells(&meta).unwrap();
        assert_eq!(cells.len(), meta.num_leaves as usize);
        assert_eq!(cells[0].fp, meta.data_start_fp);
        assert!(cells.windows(2).all(|w| w[0].fp < w[1].fp));
        for (li, cell) in cells.iter().enumerate() {
            let block = points::read_leaf(&kdd, &meta, cell.fp).unwrap();
            let expected_count = if li + 1 < cells.len() { 512 } else { n - 512 * li };
            assert_eq!(block.docs.len(), expected_count, "leaf {li}");
            for v in &block.values {
                for d in 0..num_dims {
                    let r = d * bpd..(d + 1) * bpd;
                    assert!(cell.min_packed[r.clone()] <= v[r.clone()], "leaf {li} below its cell");
                    assert!(v[r.clone()] <= cell.max_packed[r.clone()], "leaf {li} above its cell");
                }
            }
            if block.compressed_dim >= 0 {
                let r = block.compressed_dim as usize * bpd..(block.compressed_dim as usize + 1) * bpd;
                let keys: Vec<(&[u8], i32)> = block.values.iter().zip(&block.docs).map(|(v, d)| (&v[r.clone()], *d)).collect();
                assert!(keys.windows(2).all(|w| w[0] <= w[1]), "leaf {li} not sorted on its dim");
            }
            if block.compressed_dim != -1 {
                let (lo, hi) = block.actual_bounds.clone().expect("N-dim leaves store bounds");
                for d in 0..num_dims {
                    let r = d * bpd..(d + 1) * bpd;
                    let min = block.values.iter().map(|v| &v[r.clone()]).min().unwrap();
                    let max = block.values.iter().map(|v| &v[r.clone()]).max().unwrap();
                    assert_eq!(&lo[r.clone()], min);
                    assert_eq!(&hi[r.clone()], max);
                }
            }
        }
    }

    /// LatLonPoint-shaped data: 2 x 4 bytes, docs with 1-3 values, exact
    /// duplicates across and within docs, and same-latitude values inside
    /// one doc (ties the partition keys cannot break).
    fn lat_lon_points(rng: &mut Rng, num_docs: i32, spread: u64) -> Vec<(Vec<u8>, i32)> {
        let mut points = Vec::new();
        let mut last: Option<Vec<u8>> = None;
        for doc in 0..num_docs {
            let values = 1 + rng.next() % 3;
            for k in 0..values {
                let v = match rng.next() % 10 {
                    0 if last.is_some() => last.clone().unwrap(), // duplicate value
                    1 if k > 0 => {
                        // same lat as the previous value, other lon
                        let mut v = last.clone().unwrap();
                        v[4..].copy_from_slice(&be4((rng.next() % spread) as u32 ^ 0x8000_0000));
                        v
                    }
                    _ => point2((rng.next() % spread) as u32 ^ 0x8000_0000, (rng.next() % spread) as u32 ^ 0x8000_0000),
                };
                last = Some(v.clone());
                points.push((v, doc));
            }
        }
        points
    }

    #[test]
    fn round_trip_lat_lon_few_thousand_points() {
        let mut rng = Rng(1);
        let points = lat_lon_points(&mut rng, 1500, 1 << 20);
        assert!(points.len() > 2000 && points.len() < 4000);
        // max_doc beyond the last doc with points, as with docs lacking the field
        check_round_trip(2, 4, points, 1600);
    }

    #[test]
    fn round_trip_low_spread_and_many_leaves() {
        let mut rng = Rng(2);
        // heavy duplication: 40 distinct coordinates per dim
        check_round_trip(2, 4, lat_lon_points(&mut rng, 3000, 40), 3000);
        // 2^n-ish and unbalanced leaf counts, larger docID widths
        let points = lat_lon_points(&mut rng, 12_000, 1 << 30);
        check_round_trip(2, 4, points, 70_000);
    }

    #[test]
    fn round_trip_exact_leaf_multiples_and_single_doc() {
        let mut rng = Rng(3);
        let points: Vec<(Vec<u8>, i32)> =
            (0..1024).map(|i| (point2(rng.next() as u32, rng.next() as u32 % 3), i / 4)).collect();
        check_round_trip(2, 4, points, 256);
        // everything in one doc: partition keys tie on docs everywhere
        let points: Vec<(Vec<u8>, i32)> =
            (0..1500).map(|_| (point2(rng.next() as u32 % 50, rng.next() as u32 % 50), 0)).collect();
        check_round_trip(2, 4, points, 1);
        // every point identical
        check_round_trip(2, 4, vec![(point2(9, 9), 0); 1300], 1);
    }

    /// `n` points of `num_dims` big-endian dims (low 8 bytes random below
    /// `spread`), three points per doc.
    fn dims_points(rng: &mut Rng, num_dims: usize, bpd: usize, spread: u64, n: i32) -> Vec<(Vec<u8>, i32)> {
        (0..n)
            .map(|i| {
                let mut v = Vec::new();
                for _ in 0..num_dims {
                    let x = (rng.next() << 20 | rng.next()) % spread;
                    let mut b = vec![0u8; bpd];
                    for k in 0..bpd.min(8) {
                        b[bpd - 1 - k] = (x >> (8 * k)) as u8;
                    }
                    v.extend_from_slice(&b);
                }
                (v, i / 3)
            })
            .collect()
    }

    #[test]
    fn round_trip_more_dims_and_widths() {
        let mut rng = Rng(4);
        // range-field shapes: 2 x 8 bytes, 2 x 16 bytes; 3 and 4 index dims
        // exercise the periodic exact-bounds recomputation
        for (num_dims, bpd, spread) in [(2usize, 8usize, 1u64 << 40), (2, 16, 1 << 12), (3, 4, 1 << 16), (4, 8, 1000), (4, 2, 7)] {
            check_round_trip(num_dims, bpd, dims_points(&mut rng, num_dims, bpd, spread, 5000), 5000 / 3 + 1);
        }
    }

    /// Byte-exactness against Lucene itself. The expected (length, CRC32)
    /// pairs are of the bytes Lucene 10.5.2 flushed for the very same inputs:
    /// lucene-core-10.5.2.jar (from the ES 9.6.0 distribution's lib/, run as
    /// a black box under its bundled JDK) indexed each point list through
    /// IndexWriter (one Field of FieldType.setDimensions(numDims, bpd) per
    /// value, documents 0..maxDoc in order, no compound file, one flushed
    /// segment), and the checksum covers .kdd, .kdi and .kdm without their
    /// index headers and footers (which carry the random segment id), in that
    /// order. The same comparison also matched byte for byte, file by file.
    #[test]
    fn matches_lucene_flush_output() {
        fn check(name: &str, num_dims: usize, bpd: usize, points: Vec<(Vec<u8>, i32)>, max_doc: i32, len: usize, crc: u32) {
            let field = PointsFieldIn { field_number: 0, num_dims, bytes_per_dim: bpd, points };
            let (kdm, kdi, kdd) = build_points_files(&SEG_ID, "", &[field], max_doc);
            let mut body = kdd[KDD_HEADER..kdd.len() - FOOTER].to_vec();
            body.extend_from_slice(&kdi[KDI_HEADER..kdi.len() - FOOTER]);
            body.extend_from_slice(&kdm[KDM_HEADER..kdm.len() - FOOTER]);
            assert_eq!((body.len(), crc32fast::hash(&body)), (len, crc), "{name}");
        }
        let mut rng = Rng(1);
        check("latlon1", 2, 4, lat_lon_points(&mut rng, 1500, 1 << 20), 1600, 21423, 0xbf0fd920);
        let mut rng = Rng(2);
        check("latlon_low", 2, 4, lat_lon_points(&mut rng, 3000, 40), 3000, 18567, 0x4b77277c);
        check("latlon_big", 2, 4, lat_lon_points(&mut rng, 12_000, 1 << 30), 70_000, 218197, 0x834ba5e2);
        let mut rng = Rng(3);
        let mult: Vec<(Vec<u8>, i32)> = (0..1024).map(|i| (point2(rng.next() as u32, rng.next() as u32 % 3), i / 4)).collect();
        check("mult", 2, 4, mult, 256, 6283, 0x3e7a8292);
        let onedoc: Vec<(Vec<u8>, i32)> =
            (0..1500).map(|_| (point2(rng.next() as u32 % 50, rng.next() as u32 % 50), 0)).collect();
        check("onedoc", 2, 4, onedoc, 1, 4771, 0xbb52b187);
        let mut rng = Rng(4);
        for (num_dims, bpd, spread, len, crc) in [
            (2usize, 8usize, 1u64 << 40, 224737usize, 0x0f99e6e3u32),
            (2, 16, 1 << 12, 102276, 0x8c7be20a),
            (3, 4, 1 << 16, 146297, 0xb2180314),
            (4, 8, 1000, 181966, 0x8b55f10e),
            (4, 2, 7, 101277, 0x6f50e849),
            (5, 4, 1 << 20, 322654, 0x2f4de658),
        ] {
            let points = dims_points(&mut rng, num_dims, bpd, spread, 20000);
            check(&format!("dims{num_dims}x{bpd}"), num_dims, bpd, points, 20000 / 3 + 1, len, crc);
        }
    }
}
