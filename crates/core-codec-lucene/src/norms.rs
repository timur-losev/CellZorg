// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90NormsProducer.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90NormsConsumer.java
//   lucene/core/src/java/org/apache/lucene/util/SmallFloat.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Norms (.nvm/.nvd): per field a DISI doc set (like doc values) and
// fixed-width little-endian values (0 = constant). Includes the SmallFloat
// length-to-byte encoding BM25 uses for norms.

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::doc_values;
use crate::input::ByteSliceInput;
use crate::output::Output;
use crate::{CorruptIndex, Result};

pub const DATA_CODEC: &str = "Lucene90NormsData";
pub const META_CODEC: &str = "Lucene90NormsMetadata";
pub const VERSION: i32 = 0;

// ---------------- SmallFloat ----------------

const MAX_INT4: i64 = 231; // longToInt4(Integer.MAX_VALUE)
const NUM_FREE_VALUES: i64 = 255 - MAX_INT4;

pub fn long_to_int4(i: i64) -> i64 {
    assert!(i >= 0);
    let num_bits = 64 - i.leading_zeros() as i64;
    if num_bits < 4 {
        i
    } else {
        let shift = num_bits - 4;
        let mut encoded = (i >> shift) & 0x07;
        encoded |= (shift + 1) << 3;
        encoded
    }
}

/// SmallFloat.intToByte4: lossy positive-int-to-byte used for norm values.
pub fn int_to_byte4(i: i32) -> u8 {
    assert!(i >= 0);
    if (i as i64) < NUM_FREE_VALUES {
        i as u8
    } else {
        (NUM_FREE_VALUES + long_to_int4(i as i64 - NUM_FREE_VALUES)) as u8
    }
}

/// Similarity.computeNorm's return value for `num_terms`: the byte from
/// intToByte4 widened to long the Java way (sign-extended), so lengths whose
/// byte is >= 128 are negative norms on disk.
pub fn length_norm(num_terms: i32) -> i64 {
    int_to_byte4(num_terms) as i8 as i64
}

// ---------------- read ----------------

#[derive(Debug)]
pub struct NormsEntry {
    pub docs_with_field_offset: i64,
    pub docs_with_field_length: i64,
    pub dense_rank_power: i8,
    pub num_docs_with_field: i32,
    pub bytes_per_norm: u8,
    /// constant value when bytes_per_norm == 0, else data offset
    pub norms_offset_or_const: i64,
}

pub fn read_meta(nvm: &[u8], seg_id: &[u8; ID_LENGTH]) -> Result<BTreeMap<i32, NormsEntry>> {
    codec_util::check_footer(nvm)?;
    let mut meta = ByteSliceInput::new(nvm);
    codec_util::check_index_header(&mut meta, META_CODEC, VERSION, VERSION, Some(seg_id), "")?;
    let mut entries = BTreeMap::new();
    loop {
        let field = meta.read_le_i32()?;
        if field == -1 {
            break;
        }
        let docs_with_field_offset = meta.read_le_i64()?;
        let docs_with_field_length = meta.read_le_i64()?;
        let _jump_table_entry_count = meta.read_le_i16()?;
        let dense_rank_power = meta.read_u8()? as i8;
        let num_docs_with_field = meta.read_le_i32()?;
        let bytes_per_norm = meta.read_u8()?;
        let norms_offset_or_const = meta.read_le_i64()?;
        entries.insert(
            field,
            NormsEntry {
                docs_with_field_offset,
                docs_with_field_length,
                dense_rank_power,
                num_docs_with_field,
                bytes_per_norm,
                norms_offset_or_const,
            },
        );
    }
    Ok(entries)
}

pub fn check_data_file(nvd: &[u8], seg_id: &[u8; ID_LENGTH]) -> Result<()> {
    codec_util::check_footer(nvd)?;
    let mut input = ByteSliceInput::new(nvd);
    codec_util::check_index_header(&mut input, DATA_CODEC, VERSION, VERSION, Some(seg_id), "")?;
    Ok(())
}

/// All (docID, norm) pairs of a field.
pub fn read_norms(nvd: &[u8], e: &NormsEntry, max_doc: i32) -> Result<Vec<(i32, i64)>> {
    let docs = doc_values::docs_with_field(
        nvd,
        e.docs_with_field_offset,
        e.docs_with_field_length,
        e.dense_rank_power,
        e.num_docs_with_field as u64,
    )?;
    let dense_range: Vec<i32>;
    let docs = match &docs {
        None => {
            dense_range = (0..max_doc).collect();
            &dense_range
        }
        Some(v) => v,
    };
    let mut out = Vec::with_capacity(docs.len());
    for (j, d) in docs.iter().enumerate() {
        let v = if e.bytes_per_norm == 0 {
            e.norms_offset_or_const
        } else {
            let w = e.bytes_per_norm as usize;
            let at = e.norms_offset_or_const as usize + j * w;
            let bytes = nvd
                .get(at..at + w)
                .ok_or_else(|| CorruptIndex::msg(at, "norms out of range"))?;
            crate::input::observe::read(bytes);
            // signed little-endian of width w
            let mut buf = [0u8; 8];
            buf[..w].copy_from_slice(bytes);
            let raw = i64::from_le_bytes(buf);
            let shift = 64 - 8 * w as u32;
            (raw << shift) >> shift
        };
        out.push((*d, v));
    }
    Ok(out)
}

// ---------------- write ----------------

/// Lucene90NormsConsumer.addNormsField. `docs` = None for dense.
pub fn write_norms_field(
    meta: &mut Output,
    data: &mut Output,
    field_number: i32,
    docs: Option<&[i32]>,
    values: &[i64],
    max_doc: i32,
) {
    meta.write_le_i32(field_number);
    // a field none of whose documents has a norm (a merge whose source
    // documents with values were all deleted): docsWithFieldOffset -2, no
    // values, and min stays Long.MAX_VALUE, which numBytesPerValue reads
    // as constant
    if values.is_empty() {
        meta.write_le_i64(-2);
        meta.write_le_i64(0);
        meta.write_le_i16(-1);
        meta.write_u8(0xFF);
        meta.write_le_i32(0);
        meta.write_u8(0);
        meta.write_le_i64(i64::MAX);
        return;
    }
    match docs {
        None => {
            assert_eq!(values.len() as i32, max_doc);
            meta.write_le_i64(-1);
            meta.write_le_i64(0);
            meta.write_le_i16(-1);
            meta.write_u8(0xFF);
        }
        Some(ds) => {
            assert_eq!(ds.len(), values.len());
            let offset = data.len();
            meta.write_le_i64(offset as i64);
            let jumps = crate::dv_writer::write_disi(data, ds, 9);
            meta.write_le_i64((data.len() - offset) as i64);
            meta.write_le_i16(jumps);
            meta.write_u8(9);
        }
    }
    meta.write_le_i32(values.len() as i32);
    let min = *values.iter().min().expect("non-empty");
    let max = *values.iter().max().expect("non-empty");
    let width: u8 = if min == max {
        0
    } else if min >= i8::MIN as i64 && max <= i8::MAX as i64 {
        1
    } else if min >= i16::MIN as i64 && max <= i16::MAX as i64 {
        2
    } else if min >= i32::MIN as i64 && max <= i32::MAX as i64 {
        4
    } else {
        8
    };
    meta.write_u8(width);
    if width == 0 {
        meta.write_le_i64(min);
    } else {
        meta.write_le_i64(data.len() as i64);
        for v in values {
            match width {
                1 => data.write_u8(*v as u8),
                2 => data.write_le_i16(*v as i16),
                4 => data.write_le_i32(*v as i32),
                _ => data.write_le_i64(*v),
            }
        }
    }
}

/// Assemble the .nvm/.nvd pair from per-field inputs.
pub fn build_norms_files(
    seg_id: &[u8; ID_LENGTH],
    fields: &[(i32, Option<Vec<i32>>, Vec<i64>)],
    max_doc: i32,
) -> (Vec<u8>, Vec<u8>) {
    let mut nvm = Output::new();
    nvm.write_index_header(META_CODEC, VERSION, seg_id, "");
    let mut nvd = Output::new();
    nvd.write_index_header(DATA_CODEC, VERSION, seg_id, "");
    for (field, docs, values) in fields {
        write_norms_field(&mut nvm, &mut nvd, *field, docs.as_deref(), values, max_doc);
    }
    nvm.write_le_i32(-1);
    nvm.write_footer();
    nvd.write_footer();
    (nvm.buf, nvd.buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_without_norms_reads_back_empty() {
        let id = [7u8; ID_LENGTH];
        let (nvm, nvd) = build_norms_files(&id, &[(0, Some(Vec::new()), Vec::new()), (1, None, vec![3, 3])], 2);
        let entries = read_meta(&nvm, &id).unwrap();
        let empty = &entries[&0];
        assert_eq!((empty.docs_with_field_offset, empty.num_docs_with_field, empty.bytes_per_norm), (-2, 0, 0));
        assert_eq!(empty.norms_offset_or_const, i64::MAX);
        assert!(read_norms(&nvd, empty, 2).unwrap().is_empty());
        assert_eq!(read_norms(&nvd, &entries[&1], 2).unwrap(), vec![(0, 3), (1, 3)]);
    }
}
