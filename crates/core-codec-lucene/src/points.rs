// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90PointsFormat.java
//   lucene/core/src/java/org/apache/lucene/util/bkd/BKDWriter.java (format spec)
//   lucene/core/src/java/org/apache/lucene/util/bkd/DocIdsWriter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Points reading (.kdm/.kdi/.kdd): per-field BKD metadata, recursive packed
// index (leaf file pointers + split values), leaf blocks (doc ids in several
// encodings; values as all-equal / low-cardinality / high-cardinality runs).
// Explicit gaps: BPV_21/BPV_24 doc-id decodings (vectorized lane layouts) are
// not implemented yet and return errors.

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

/// One decoded point: packed value bytes + docID.
pub struct PointEntry {
    pub value: Vec<u8>,
    pub doc: i32,
}

/// Read every point of a field, leaf by leaf, in on-disk leaf order.
pub fn read_all_points(kdd: &[u8], meta: &PointsFieldMeta) -> Result<Vec<PointEntry>> {
    let packed_len = (meta.num_dims * meta.bytes_per_dim) as usize;
    let fps = leaf_fps(meta)?;
    let mut out = Vec::with_capacity(meta.point_count as usize);
    for fp in fps {
        let mut input = ByteSliceInput::new(kdd);
        input.seek(fp as usize)?;
        let count = input.read_vint()? as usize;
        let docs = read_doc_ids(&mut input, count, meta.bkd_version)?;
        // common prefixes
        let mut prefixes = Vec::with_capacity(meta.num_dims as usize);
        let mut prefix_bytes: Vec<Vec<u8>> = Vec::with_capacity(meta.num_dims as usize);
        for _ in 0..meta.num_dims {
            let p = input.read_vint()? as usize;
            prefixes.push(p);
            prefix_bytes.push(input.read_bytes(p)?.to_vec());
        }
        let prefix_sum: usize = prefixes.iter().sum();
        let encoding = input.read_u8()? as i8;
        let mut values: Vec<Vec<u8>> = Vec::with_capacity(count);
        let assemble = |suffix_parts: &[Vec<u8>], prefixes: &[usize], prefix_bytes: &[Vec<u8>]| {
            let mut v = Vec::with_capacity(packed_len);
            for d in 0..meta.num_dims as usize {
                v.extend_from_slice(&prefix_bytes[d]);
                v.extend_from_slice(&suffix_parts[d]);
                debug_assert_eq!(
                    prefixes[d] + suffix_parts[d].len(),
                    meta.bytes_per_dim as usize
                );
            }
            v
        };
        match encoding {
            -1 => {
                // all values identical to the common prefix
                let parts: Vec<Vec<u8>> = (0..meta.num_dims as usize).map(|_| Vec::new()).collect();
                debug_assert_eq!(prefix_sum, packed_len);
                let v = assemble(&parts, &prefixes, &prefix_bytes);
                values.extend(std::iter::repeat_with(|| v.clone()).take(count));
            }
            -2 => {
                // low cardinality: vint cardinality + per-dim suffixes
                let mut done = 0usize;
                while done < count {
                    let card = input.read_vint()? as usize;
                    let mut parts = Vec::with_capacity(meta.num_dims as usize);
                    for d in 0..meta.num_dims as usize {
                        let n = meta.bytes_per_dim as usize - prefixes[d];
                        parts.push(input.read_bytes(n)?.to_vec());
                    }
                    let v = assemble(&parts, &prefixes, &prefix_bytes);
                    values.extend(std::iter::repeat_with(|| v.clone()).take(card));
                    done += card;
                }
            }
            sorted_dim if sorted_dim >= 0 => {
                // high cardinality runs over sortedDim's first non-prefix byte
                let sd = sorted_dim as usize;
                let mut eff_prefixes = prefixes.clone();
                eff_prefixes[sd] += 1;
                let mut done = 0usize;
                while done < count {
                    let run_byte = input.read_u8()?;
                    let run_len = input.read_u8()? as usize;
                    for _ in 0..run_len {
                        let mut parts = Vec::with_capacity(meta.num_dims as usize);
                        for d in 0..meta.num_dims as usize {
                            let n = meta.bytes_per_dim as usize - eff_prefixes[d];
                            parts.push(input.read_bytes(n)?.to_vec());
                        }
                        // dim sd: prefix bytes + run byte + suffix
                        let mut v = Vec::with_capacity(packed_len);
                        for d in 0..meta.num_dims as usize {
                            v.extend_from_slice(&prefix_bytes[d]);
                            if d == sd {
                                v.push(run_byte);
                            }
                            v.extend_from_slice(&parts[d]);
                        }
                        values.push(v);
                    }
                    done += run_len;
                }
            }
            e => return Err(CorruptIndex::msg(input.position(), format!("bad leaf encoding {e}"))),
        }
        for (i, doc) in docs.into_iter().enumerate() {
            out.push(PointEntry { value: values[i].clone(), doc });
        }
    }
    Ok(out)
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
