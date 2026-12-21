// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90PointsFormat.java
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java (format spec)
//   lucene/core/src/java/org/apache/lucene/util/bkd/DocIdsWriter.java
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDReader.java (leaf decoding, readNodeData, size)
//   lucene/core/src/java/org/apache/lucene/index/PointValues.java (estimatePointCount, estimateDocCount)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Points reading (.kdm/.kdi/.kdd): per-field BKD metadata, recursive packed
// index (leaf file pointers, split dims + prefix-coded split values), leaf
// blocks for any number of dims (doc ids in every DocIdsWriter encoding;
// per-dim common prefixes; N-dim actual bounds; values as all-equal /
// low-cardinality / high-cardinality runs).

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const DATA_CODEC_NAME: &str = "Lucene90PointsFormatData";
pub const INDEX_CODEC_NAME: &str = "Lucene90PointsFormatIndex";
pub const META_CODEC_NAME: &str = "Lucene90PointsFormatMeta";
pub const VERSION_START: i32 = 0; // Lucene90PointsFormat file versions
pub const VERSION_CURRENT: i32 = 1; // VERSION_BKD_VECTORIZED_BPV24
pub const BKD_CODEC_NAME: &str = "BKD";
pub const BKD_VERSION_START: i32 = 4;
pub const BKD_VERSION_CURRENT: i32 = 10;

#[derive(Debug)]
pub struct PointsFieldMeta {
    pub field_number: i32,
    pub bkd_version: i32,
    pub num_dims: u32,
    pub num_index_dims: u32,
    pub max_points_in_leaf: u32,
    pub bytes_per_dim: u32,
    pub num_leaves: u32,
    pub min_packed: Vec<u8>,
    pub max_packed: Vec<u8>,
    pub point_count: u64,
    pub doc_count: i32,
    pub packed_index: Vec<u8>,
    pub data_start_fp: i64,
    pub index_start_fp: i64,
}

/// Parse .kdm (whole file) and slice each field's packed index out of .kdi.
pub fn read_meta(
    kdm: &[u8],
    kdi: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<Vec<PointsFieldMeta>> {
    codec_util::check_footer(kdm)?;
    codec_util::check_footer(kdi)?;
    {
        let mut idx = ByteSliceInput::new(kdi);
        codec_util::check_index_header(&mut idx, INDEX_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    }
    let mut meta = ByteSliceInput::new(kdm);
    codec_util::check_index_header(&mut meta, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut out = Vec::new();
    loop {
        let field_number = meta.read_le_i32()?;
        if field_number == -1 {
            break;
        }
        let bkd_version =
            codec_util::check_header(&mut meta, BKD_CODEC_NAME, BKD_VERSION_START, BKD_VERSION_CURRENT)?;
        let num_dims = meta.read_vint()? as u32;
        let num_index_dims = meta.read_vint()? as u32;
        let max_points_in_leaf = meta.read_vint()? as u32;
        let bytes_per_dim = meta.read_vint()? as u32;
        let num_leaves = meta.read_vint()? as u32;
        let packed_index_len = (num_index_dims * bytes_per_dim) as usize;
        let min_packed = meta.read_bytes(packed_index_len)?.to_vec();
        let max_packed = meta.read_bytes(packed_index_len)?.to_vec();
        let point_count = meta.read_vlong()? as u64;
        let doc_count = meta.read_vint()?;
        let packed_len = meta.read_vint()? as usize;
        let data_start_fp = meta.read_le_i64()?;
        let index_start_fp = meta.read_le_i64()?;
        let packed_index = kdi
            .get(index_start_fp as usize..index_start_fp as usize + packed_len)
            .ok_or_else(|| CorruptIndex::msg(index_start_fp as usize, "packed index out of range"))?
            .to_vec();
        out.push(PointsFieldMeta {
            field_number,
            bkd_version,
            num_dims,
            num_index_dims,
            max_points_in_leaf,
            bytes_per_dim,
            num_leaves,
            min_packed,
            max_packed,
            point_count,
            doc_count,
            packed_index,
            data_start_fp,
            index_start_fp,
        });
    }
    Ok(out)
}

pub fn check_data_file(kdd: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<()> {
    codec_util::check_footer(kdd)?;
    let mut input = ByteSliceInput::new(kdd);
    codec_util::check_index_header(&mut input, DATA_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    Ok(())
}

/// getNumLeftLeafNodes mirror.
fn num_left_leaves(num_leaves: u32) -> u32 {
    let last_full_level = 31 - num_leaves.leading_zeros();
    let leaves_full_level = 1u32 << last_full_level;
    let mut left = leaves_full_level / 2;
    let unbalanced = num_leaves - leaves_full_level;
    left += unbalanced.min(left);
    left
}

/// Recursive packed-index walk collecting leaf file pointers in leaf order.
pub fn leaf_fps(meta: &PointsFieldMeta) -> Result<Vec<i64>> {
    let mut input = ByteSliceInput::new(&meta.packed_index);
    let mut fps = Vec::with_capacity(meta.num_leaves as usize);
    walk(
        &mut input,
        meta,
        0,
        false,
        meta.num_leaves,
        &mut fps,
    )?;
    // walk emits fps relative to the recursion; adjust: they are absolute
    Ok(fps)
}

fn walk(
    input: &mut ByteSliceInput,
    meta: &PointsFieldMeta,
    min_block_fp: i64,
    is_left: bool,
    num_leaves: u32,
    fps: &mut Vec<i64>,
) -> Result<()> {
    if num_leaves == 1 {
        let fp = if is_left {
            min_block_fp
        } else {
            min_block_fp + input.read_vlong()?
        };
        fps.push(fp);
        return Ok(());
    }
    let left_block_fp = if is_left {
        min_block_fp
    } else {
        min_block_fp + input.read_vlong()?
    };
    let code = input.read_vint()? as u32;
    let split_dim = code % meta.num_index_dims;
    let rest = code / meta.num_index_dims;
    let prefix = rest % (1 + meta.bytes_per_dim);
    let _first_diff_byte_delta = rest / (1 + meta.bytes_per_dim);
    let suffix = meta.bytes_per_dim - prefix;
    let _ = split_dim;
    if suffix > 1 {
        input.read_bytes((suffix - 1) as usize)?;
    }
    let left = num_left_leaves(num_leaves);
    if left != 1 {
        input.read_vint()?; // leftNumBytes (contiguous stream: not needed)
    }
    walk(input, meta, left_block_fp, true, left, fps)?;
    walk(input, meta, left_block_fp, false, num_leaves - left, fps)?;
    Ok(())
}

/// One leaf cell of the tree: its block file pointer and the bounds the
/// index implies for it (root min/max narrowed by the split values on the
/// path; index dims only).
#[derive(Debug, Clone)]
pub struct LeafCell {
    pub fp: i64,
    pub min_packed: Vec<u8>,
    pub max_packed: Vec<u8>,
}

/// Walk the packed index decoding split dimensions and split values
/// (BKDReader.readNodeData + pushBoundsLeft/pushBoundsRight), returning the
/// leaf cells in leaf order.
pub fn leaf_cells(meta: &PointsFieldMeta) -> Result<Vec<LeafCell>> {
    let mut input = ByteSliceInput::new(&meta.packed_index);
    let mut cells = Vec::with_capacity(meta.num_leaves as usize);
    let split_values = vec![0u8; meta.min_packed.len()];
    let negative_deltas = vec![false; meta.num_index_dims as usize];
    walk_cells(
        &mut input,
        meta,
        0,
        false,
        meta.num_leaves,
        &split_values,
        &negative_deltas,
        meta.min_packed.clone(),
        meta.max_packed.clone(),
        &mut cells,
    )?;
    Ok(cells)
}

#[allow(clippy::too_many_arguments)]
fn walk_cells(
    input: &mut ByteSliceInput,
    meta: &PointsFieldMeta,
    min_block_fp: i64,
    is_left: bool,
    num_leaves: u32,
    parent_split_values: &[u8],
    negative_deltas: &[bool],
    min_packed: Vec<u8>,
    max_packed: Vec<u8>,
    cells: &mut Vec<LeafCell>,
) -> Result<()> {
    let block_fp = if is_left { min_block_fp } else { min_block_fp + input.read_vlong()? };
    if num_leaves == 1 {
        cells.push(LeafCell { fp: block_fp, min_packed, max_packed });
        return Ok(());
    }
    let bpd = meta.bytes_per_dim as usize;
    let mut code = input.read_vint()? as u32;
    let split_dim = (code % meta.num_index_dims) as usize;
    code /= meta.num_index_dims;
    let prefix = (code % (1 + meta.bytes_per_dim)) as usize;
    let suffix = bpd - prefix;
    let mut split_values = parent_split_values.to_vec();
    if suffix > 0 {
        let mut first_diff_byte_delta = (code / (1 + meta.bytes_per_dim)) as i32;
        if negative_deltas[split_dim] {
            first_diff_byte_delta = -first_diff_byte_delta;
        }
        let start = split_dim * bpd + prefix;
        split_values[start] = (split_values[start] as i32 + first_diff_byte_delta) as u8;
        let rest = input.read_bytes(suffix - 1)?;
        split_values[start + 1..start + suffix].copy_from_slice(rest);
    }
    let left = num_left_leaves(num_leaves);
    if left != 1 {
        input.read_vint()?; // leftNumBytes (contiguous stream: not needed)
    }
    let dim = split_dim * bpd..(split_dim + 1) * bpd;
    let mut child_negative = negative_deltas.to_vec();

    child_negative[split_dim] = true;
    let mut left_max = max_packed.clone();
    left_max[dim.clone()].copy_from_slice(&split_values[dim.clone()]);
    let mut right_min = min_packed.clone();
    right_min[dim.clone()].copy_from_slice(&split_values[dim]);
    walk_cells(input, meta, block_fp, true, left, &split_values, &child_negative, min_packed, left_max, cells)?;

    child_negative[split_dim] = false;
    walk_cells(
        input,
        meta,
        block_fp,
        false,
        num_leaves - left,
        &split_values,
        &child_negative,
        right_min,
        max_packed,
        cells,
    )
}

/// PointValues.estimateDocCount of PointRangeQuery's visitor for the
/// inclusive range [lower, upper] (packed, index dims): None for a tree
/// written balanced (before Lucene 8.6) with more than one leaf, whose
/// node sizes are not modelled.
///
/// estimatePointCount recurses from the root: a cell inside the range
/// counts all its points, one outside none, a crossing leaf half of its
/// points rounded up. A leaf cell lies within its ancestors' cells, so
/// an inner cell inside (outside) the range has every leaf inside
/// (outside): the recursion's count is the sum over the leaf cells.
/// Since 8.6 every leaf holds maxPointsInLeafNode points but the last,
/// which holds the remainder (BKDPointTree.size).
pub fn estimate_range_doc_count(meta: &PointsFieldMeta, lower: &[u8], upper: &[u8]) -> Result<Option<u64>> {
    const VERSION_META_FILE: i32 = 9;
    if meta.bkd_version < VERSION_META_FILE && meta.num_leaves > 1 {
        return Ok(None);
    }
    let bpd = meta.bytes_per_dim as usize;
    let dims = meta.num_index_dims as usize;
    if lower.len() != dims * bpd || upper.len() != dims * bpd {
        return Err(CorruptIndex::msg(0, "range bounds do not match the points' index dimensions"));
    }
    let max_in_leaf = meta.max_points_in_leaf as u64;
    let last = match meta.point_count % max_in_leaf {
        0 => max_in_leaf,
        n => n,
    };
    let cells = leaf_cells(meta)?;
    let mut points = 0u64;
    for (i, cell) in cells.iter().enumerate() {
        let size = if i + 1 == cells.len() { last } else { max_in_leaf };
        let mut crosses = false;
        let mut outside = false;
        for d in 0..dims {
            let r = d * bpd..(d + 1) * bpd;
            if lower[r.clone()] > cell.max_packed[r.clone()] || upper[r.clone()] < cell.min_packed[r.clone()] {
                outside = true;
                break;
            }
            crosses |= lower[r.clone()] > cell.min_packed[r.clone()] || upper[r.clone()] < cell.max_packed[r];
        }
        points += match (outside, crosses) {
            (true, _) => 0,
            (false, true) => (size + 1) / 2,
            (false, false) => size,
        };
    }
    let doc_count = meta.doc_count as u64;
    let size = meta.point_count;
    Ok(Some(if points >= size {
        doc_count
    } else if size == doc_count || points == 0 {
        points
    } else {
        // the urn estimate of the docs among n of N points over D docs:
        // D * (1 - ((N - n) / N)^(N / D))
        let (d, n, total) = (doc_count as f64, points as f64, size as f64);
        let docs = (d * (1.0 - ((total - n) / total).powf(total / d))) as u64;
        docs.max(1)
    }))
}

/// One decoded point: packed value bytes + docID.
pub struct PointEntry {
    pub value: Vec<u8>,
    pub doc: i32,
}

/// One decoded leaf block, values in on-disk order.
#[derive(Debug)]
pub struct LeafBlock {
    pub docs: Vec<i32>,
    pub values: Vec<Vec<u8>>,
    /// -1 all equal, -2 low cardinality, else the run-length (sorted) dim
    pub compressed_dim: i8,
    pub common_prefix_lengths: Vec<usize>,
    /// actual per-index-dim bounds stored by N-dim leaves (BKD >= 5), as
    /// full packed index values (common prefix + stored suffix)
    pub actual_bounds: Option<(Vec<u8>, Vec<u8>)>,
}

/// Read every point of a field, leaf by leaf, in on-disk leaf order.
pub fn read_all_points(kdd: &[u8], meta: &PointsFieldMeta) -> Result<Vec<PointEntry>> {
    let fps = leaf_fps(meta)?;
    let mut out = Vec::with_capacity(meta.point_count as usize);
    for fp in fps {
        let leaf = read_leaf(kdd, meta, fp)?;
        out.extend(leaf.docs.into_iter().zip(leaf.values).map(|(doc, value)| PointEntry { value, doc }));
    }
    Ok(out)
}

/// BKDReader's leaf decoding (readDocIDs + visitDocValuesWithCardinality /
/// visitDocValuesNoCardinality) for the block at `fp`.
pub fn read_leaf(kdd: &[u8], meta: &PointsFieldMeta, fp: i64) -> Result<LeafBlock> {
    let num_dims = meta.num_dims as usize;
    let num_index_dims = meta.num_index_dims as usize;
    let bpd = meta.bytes_per_dim as usize;
    let packed_len = num_dims * bpd;
    let mut input = ByteSliceInput::new(kdd);
    input.seek(fp as usize)?;
    let count = input.read_vint()? as usize;
    let docs = read_doc_ids(&mut input, count, meta.bkd_version)?;
    // readCommonPrefixes: the prefix bytes land in the scratch value
    let mut scratch = vec![0u8; packed_len];
    let mut prefixes = Vec::with_capacity(num_dims);
    for d in 0..num_dims {
        let p = input.read_vint()? as usize;
        if p > bpd {
            return Err(CorruptIndex::msg(input.position(), format!("common prefix {p} > bytesPerDim")));
        }
        scratch[d * bpd..d * bpd + p].copy_from_slice(input.read_bytes(p)?);
        prefixes.push(p);
    }
    // readMinMax: per index dim, the min then max suffix
    let read_min_max = |input: &mut ByteSliceInput, scratch: &[u8]| -> Result<(Vec<u8>, Vec<u8>)> {
        let mut min = scratch[..num_index_dims * bpd].to_vec();
        let mut max = min.clone();
        for (d, &p) in prefixes.iter().enumerate().take(num_index_dims) {
            let r = d * bpd + p..(d + 1) * bpd;
            min[r.clone()].copy_from_slice(input.read_bytes(bpd - p)?);
            max[r].copy_from_slice(input.read_bytes(bpd - p)?);
        }
        Ok((min, max))
    };
    let with_cardinality = meta.bkd_version >= 7; // VERSION_LOW_CARDINALITY_LEAVES
    let mut actual_bounds = None;
    if !with_cardinality && num_index_dims != 1 && meta.bkd_version >= 5 {
        // VERSION_LEAF_STORES_BOUNDS: bounds come before the compressed dim
        actual_bounds = Some(read_min_max(&mut input, &scratch)?);
    }
    let compressed_dim = input.read_u8()? as i8;
    if compressed_dim < -2 || compressed_dim as i32 >= num_dims as i32 || (!with_cardinality && compressed_dim == -2) {
        return Err(CorruptIndex::msg(input.position(), format!("bad leaf encoding {compressed_dim}")));
    }
    if with_cardinality && compressed_dim != -1 && num_index_dims != 1 {
        actual_bounds = Some(read_min_max(&mut input, &scratch)?);
    }
    let mut values: Vec<Vec<u8>> = Vec::with_capacity(count);
    let read_suffixes = |input: &mut ByteSliceInput, scratch: &mut [u8], prefixes: &[usize]| -> Result<()> {
        for (d, &p) in prefixes.iter().enumerate() {
            scratch[d * bpd + p..(d + 1) * bpd].copy_from_slice(input.read_bytes(bpd - p)?);
        }
        Ok(())
    };
    match compressed_dim {
        -1 => {
            // visitUniqueRawDocValues: every value is the common prefix
            if prefixes.iter().sum::<usize>() != packed_len {
                return Err(CorruptIndex::msg(input.position(), "all-equal leaf without full prefixes"));
            }
            values.extend(std::iter::repeat_n(scratch.clone(), count));
        }
        -2 => {
            // visitSparseRawDocValues: (vint run, per-dim suffixes) per value
            while values.len() < count {
                let length = input.read_vint()? as usize;
                read_suffixes(&mut input, &mut scratch, &prefixes)?;
                values.extend(std::iter::repeat_n(scratch.clone(), length));
            }
        }
        sorted_dim => {
            // visitCompressedDocValues: runs of sortedDim's first suffix byte
            let sd = sorted_dim as usize;
            if prefixes[sd] >= bpd {
                return Err(CorruptIndex::msg(input.position(), "compressed dim without suffix"));
            }
            let compressed_byte_offset = sd * bpd + prefixes[sd];
            let mut eff_prefixes = prefixes.clone();
            eff_prefixes[sd] += 1;
            while values.len() < count {
                scratch[compressed_byte_offset] = input.read_u8()?;
                let run_len = input.read_u8()? as usize;
                for _ in 0..run_len {
                    read_suffixes(&mut input, &mut scratch, &eff_prefixes)?;
                    values.push(scratch.clone());
                }
            }
        }
    }
    if values.len() != count {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("Sub blocks do not add up to the expected count: {count} != {}", values.len()),
        ));
    }
    Ok(LeafBlock { docs, values, compressed_dim, common_prefix_lengths: prefixes, actual_bounds })
}

/// DocIdsWriter.readInts.
pub(crate) fn read_doc_ids(input: &mut ByteSliceInput, count: usize, bkd_version: i32) -> Result<Vec<i32>> {
    let bpv = input.read_u8()? as i8;
    let mut out = Vec::with_capacity(count);
    match bpv {
        -2 => {
            // CONTINUOUS_IDS
            let start = input.read_vint()?;
            for k in 0..count {
                out.push(start + k as i32);
            }
        }
        -1 => {
            // BITSET_IDS: vint offsetWords, vint totalWordCount, LE words;
            // docID = offsetWords*64 + bit position
            let offset_words = input.read_vint()?;
            let num_longs = input.read_vint()? as usize;
            let base = offset_words << 6;
            let mut emitted = 0usize;
            for w in 0..num_longs {
                let mut word = input.read_le_i64()? as u64;
                while word != 0 {
                    let bit = word.trailing_zeros();
                    out.push(base + (w as i32) * 64 + bit as i32);
                    emitted += 1;
                    word &= word - 1;
                }
            }
            if emitted != count {
                return Err(CorruptIndex::msg(input.position(), "bitset docids count mismatch"));
            }
        }
        16 => {
            // DELTA_BPV_16: vint min; count/2 LE i32s each packing two deltas
            // (first half in the high 16 bits), plus a trailing LE i16 when
            // count is odd. Output order: first-half then second-half lanes.
            let min = input.read_vint()?;
            let half = count >> 1;
            let mut packed = Vec::with_capacity(half);
            for _ in 0..half {
                packed.push(input.read_le_i32()? as u32);
            }
            out.resize(count, 0);
            for (i, l) in packed.iter().enumerate() {
                out[i] = ((l >> 16) & 0xFFFF) as i32 + min;
                out[half + i] = (l & 0xFFFF) as i32 + min;
            }
            if count & 1 == 1 {
                out[count - 1] = (input.read_le_i16()? as u16) as i32 + min;
            }
        }
        32 => {
            for _ in 0..count {
                out.push(input.read_le_i32()?);
            }
        }
        0 => {
            // LEGACY_DELTA_VINT
            let mut doc = 0i32;
            for _ in 0..count {
                doc += input.read_vint()?;
                out.push(doc);
            }
        }
        21 => {
            // BPV_21: 2/3 of the ids (a multiple of 16) as 21-bit values in
            // the high bits of LE ints whose low 11 bits carry the halves of
            // the next third; the rest three per LE long, then short+byte
            let one_third = (count / 3) & !0xF;
            let num_ints = one_third * 2;
            let mut scratch = Vec::with_capacity(num_ints);
            for _ in 0..num_ints {
                scratch.push(input.read_le_i32()? as u32);
            }
            out.resize(count, 0);
            for i in 0..num_ints {
                out[i] = (scratch[i] >> 11) as i32;
            }
            for i in 0..one_third {
                out[i + num_ints] = ((scratch[i] & 0x7FF) | ((scratch[i + one_third] & 0x7FF) << 11)) as i32;
            }
            let mut i = one_third * 3;
            while (i as i64) < count as i64 - 2 {
                let l = input.read_le_i64()? as u64;
                out[i] = (l & 0x1F_FFFF) as i32;
                out[i + 1] = ((l >> 21) & 0x1F_FFFF) as i32;
                out[i + 2] = (l >> 42) as i32;
                i += 3;
            }
            while i < count {
                let lo = input.read_le_i16()? as u16 as i32;
                let hi = input.read_u8()? as i32;
                out[i] = lo | (hi << 16);
                i += 1;
            }
        }
        24 if bkd_version >= 10 => {
            // BPV_24 (VERSION_VECTORIZE_BPV24_AND_INTRODUCE_BPV21): 3/4 of
            // the ids in the high 24 bits of LE ints, the low bytes carrying
            // the last quarter; 0-3 leftovers as short+byte
            let quarter = count >> 2;
            let num_ints = quarter * 3;
            let mut scratch = Vec::with_capacity(num_ints);
            for _ in 0..num_ints {
                scratch.push(input.read_le_i32()? as u32);
            }
            out.resize(count, 0);
            for i in 0..num_ints {
                out[i] = (scratch[i] >> 8) as i32;
            }
            for i in 0..quarter {
                out[i + num_ints] = ((scratch[i] & 0xFF)
                    | ((scratch[i + quarter] & 0xFF) << 8)
                    | ((scratch[i + quarter * 2] & 0xFF) << 16)) as i32;
            }
            for slot in out.iter_mut().skip(quarter << 2) {
                let lo = input.read_le_i16()? as u16 as i32;
                let hi = input.read_u8()? as i32;
                *slot = lo | (hi << 16);
            }
        }
        24 => {
            // readScalarInts24 (BKD < 10): 8 ids per 3 LE longs, big-end
            // packed; leftovers as (short << 8) | byte
            let mut i = 0usize;
            while (i as i64) < count as i64 - 7 {
                let l1 = input.read_le_i64()? as u64;
                let l2 = input.read_le_i64()? as u64;
                let l3 = input.read_le_i64()? as u64;
                out.push((l1 >> 40) as i32);
                out.push(((l1 >> 16) & 0xFF_FFFF) as i32);
                out.push((((l1 & 0xFFFF) << 8) | (l2 >> 56)) as i32);
                out.push(((l2 >> 32) & 0xFF_FFFF) as i32);
                out.push(((l2 >> 8) & 0xFF_FFFF) as i32);
                out.push((((l2 & 0xFF) << 16) | (l3 >> 48)) as i32);
                out.push(((l3 >> 24) & 0xFF_FFFF) as i32);
                out.push((l3 & 0xFF_FFFF) as i32);
                i += 8;
            }
            while i < count {
                let hi = input.read_le_i16()? as u16 as i32;
                let lo = input.read_u8()? as i32;
                out.push((hi << 8) | lo);
                i += 1;
            }
        }
        b => return Err(CorruptIndex::msg(input.position(), format!("bad docids bpv {b}"))),
    }
    Ok(out)
}
