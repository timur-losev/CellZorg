// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99FlatVectorsFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99FlatVectorsWriter.java
//     (flush, writeField, writeMeta, finish)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99FlatVectorsReader.java
//     (readFields, readField: the metadata and the raw vectors; getOffHeapByteSize)
//   lucene/core/src/java/org/apache/lucene/codecs/KnnVectorsReader.java (mergeOffHeapByteSizeMaps)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene95/OrdToDocDISIReaderConfiguration.java
//     (writeStoredMeta, fromStoredMeta)
//   lucene/core/src/java/org/apache/lucene/store/IndexOutput.java (alignFilePointer)
//   lucene/core/src/java/org/apache/lucene/codecs/perfield/PerFieldKnnVectorsFormat.java
//     (FieldsWriter.getInstance: the suffixes; FieldsReader: a field's format and suffix)
//
// The flat (raw) vectors of a segment: .vemf metadata and .vec data, each
// field's vectors in ordinal order (docID order for a flushed segment),
// aligned in .vec (64 bytes for floats, 4 for bytes), followed by the
// IndexedDISI of the documents that have one and the ordinal-to-doc
// DirectMonotonic table when not every document does.
//
// JVM artifacts not carried over: the ByteBuffer reused per vector (the
// bytes arrive in their on-disk form) and the off-heap vector value views
// (the reader returns each document's vector bytes).

use std::collections::HashMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::doc_values::{disi_all_docs, load_monotonic_meta};
use crate::field_infos::FieldInfo;
use crate::input::ByteSliceInput;
use crate::output::{direct_monotonic_write, Output};
use crate::{CorruptIndex, Result};

pub const META_CODEC_NAME: &str = "Lucene99FlatVectorsFormatMeta";
pub const VECTOR_DATA_CODEC_NAME: &str = "Lucene99FlatVectorsFormatData";
pub const META_EXTENSION: &str = "vemf";
pub const VECTOR_DATA_EXTENSION: &str = "vec";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = VERSION_START;
const DIRECT_MONOTONIC_BLOCK_SHIFT: u32 = 16;
/// IndexedDISI.DEFAULT_DENSE_RANK_POWER
const DEFAULT_DENSE_RANK_POWER: i8 = 9;

/// VectorEncoding.BYTE
pub const ENCODING_BYTE: u8 = 0;
/// VectorEncoding.FLOAT32
pub const ENCODING_FLOAT32: u8 = 1;

/// PerFieldKnnVectorsFormat.PER_FIELD_FORMAT_KEY
pub const PER_FIELD_FORMAT_KEY: &str = "PerFieldKnnVectorsFormat.format";
/// PerFieldKnnVectorsFormat.PER_FIELD_SUFFIX_KEY
pub const PER_FIELD_SUFFIX_KEY: &str = "PerFieldKnnVectorsFormat.suffix";

/// PerFieldKnnVectorsFormat.FieldsReader: the format a field's vectors are
/// written with and the segment suffix of its files (`<format>_<suffix>`),
/// from the field's attributes; None for a field without vectors.
pub fn knn_field_format(info: &FieldInfo) -> Option<(&str, String)> {
    if info.vector_dimension == 0 {
        return None;
    }
    let format = info.attributes.get(PER_FIELD_FORMAT_KEY)?;
    let suffix = info.attributes.get(PER_FIELD_SUFFIX_KEY)?;
    Some((format.as_str(), format!("{format}_{suffix}")))
}

/// PerFieldKnnVectorsFormat.FieldsWriter.getInstance: the suffix of each
/// field's format, fields in the order they are added, when every field
/// brings its own format instance (formats are told apart by identity): a
/// format name seen before takes the next number.
pub fn per_field_suffixes(format_names: &[&str]) -> Vec<u32> {
    let mut last: HashMap<&str, u32> = HashMap::new();
    format_names
        .iter()
        .map(|name| *last.entry(name).and_modify(|n| *n += 1).or_insert(0))
        .collect()
}

/// One field of a flushed buffer, as Lucene99FlatVectorsWriter writes it.
pub struct FlatVectorField<'a> {
    pub number: i32,
    pub encoding: u8,
    pub similarity: u8,
    pub dims: u32,
    /// (doc, vector bytes in their on-disk form), in docID order
    pub vectors: &'a [(i32, Vec<u8>)],
}

/// IndexOutput.alignFilePointer: pads with zeros to the next multiple of
/// `alignment` (a power of two) from the start of the file.
pub fn align(out: &mut Output, alignment: u64) -> u64 {
    let offset = out.len();
    let aligned = (offset + alignment - 1) & !(alignment - 1);
    for _ in offset..aligned {
        out.write_u8(0);
    }
    aligned
}

/// Lucene99FlatVectorsWriter over a flushed buffer (no index sort): the
/// .vemf and .vec files, fields in the order the writer was given them.
pub fn build_flat_vectors(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FlatVectorField],
    max_doc: i32,
) -> (Vec<u8>, Vec<u8>) {
    let mut meta = Output::new();
    let mut data = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    data.write_index_header(VECTOR_DATA_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    for f in fields {
        // writeField: FLOAT32 vectors are aligned for Arm Neoverse loads
        let offset = align(&mut data, if f.encoding == ENCODING_BYTE { 4 } else { 64 });
        for (_, v) in f.vectors {
            data.write_bytes(v);
        }
        let length = data.len() - offset;
        // writeMeta
        meta.write_le_i32(f.number);
        meta.write_le_i32(f.encoding as i32);
        meta.write_le_i32(f.similarity as i32);
        meta.write_vlong(offset);
        meta.write_vlong(length);
        meta.write_vint(f.dims);
        let count = f.vectors.len();
        meta.write_le_i32(count as i32);
        write_stored_meta(&mut meta, &mut data, f.vectors.iter().map(|(d, _)| *d).collect(), max_doc);
    }
    // finish: end of fields marker
    meta.write_le_i32(-1);
    meta.write_footer();
    data.write_footer();
    (meta.buf, data.buf)
}

/// OrdToDocDISIReaderConfiguration.writeStoredMeta.
pub fn write_stored_meta(meta: &mut Output, data: &mut Output, docs: Vec<i32>, max_doc: i32) {
    let count = docs.len();
    if count == 0 || count == max_doc as usize {
        meta.write_le_i64(if count == 0 { -2 } else { -1 }); // docsWithFieldOffset
        meta.write_le_i64(0); // docsWithFieldLength
        meta.write_le_i16(-1); // jumpTableEntryCount
        meta.write_u8(-1i8 as u8); // denseRankPower
        return;
    }
    let offset = data.len();
    meta.write_le_i64(offset as i64);
    let jump_table_entry_count = crate::dv_writer::write_disi(data, &docs, DEFAULT_DENSE_RANK_POWER);
    meta.write_le_i64((data.len() - offset) as i64);
    meta.write_le_i16(jump_table_entry_count);
    meta.write_u8(DEFAULT_DENSE_RANK_POWER as u8);
    // the ordinal-to-doc mapping
    let start = data.len();
    meta.write_le_i64(start as i64);
    meta.write_vint(DIRECT_MONOTONIC_BLOCK_SHIFT);
    let values: Vec<i64> = docs.iter().map(|d| *d as i64).collect();
    direct_monotonic_write(meta, data, start, &values, DIRECT_MONOTONIC_BLOCK_SHIFT);
    meta.write_le_i64((data.len() - start) as i64);
}

/// A field's off-heap bytes by file extension, as
/// KnnVectorsReader.getOffHeapByteSize reports them.
pub type OffHeapSizes = std::collections::BTreeMap<String, i64>;

/// KnnVectorsReader.mergeOffHeapByteSizeMaps: the sizes of both maps, those
/// of one extension summed.
pub fn merge_off_heap_sizes(mut a: OffHeapSizes, b: OffHeapSizes) -> OffHeapSizes {
    for (extension, bytes) in b {
        *a.entry(extension).or_insert(0) += bytes;
    }
    a
}

/// A field's raw vectors as Lucene99FlatVectorsReader reads them.
#[derive(Debug, Clone)]
pub struct FlatVectors {
    pub encoding: u8,
    pub similarity: u8,
    pub dims: u32,
    /// documents with a vector, in ordinal order
    pub docs: Vec<i32>,
    /// the vectors' bytes, one after the other in ordinal order
    pub data: Vec<u8>,
}

impl FlatVectors {
    /// Lucene99FlatVectorsReader.getOffHeapByteSize: the field's
    /// vectorDataLength in the .vec
    pub fn off_heap_byte_size(&self) -> OffHeapSizes {
        OffHeapSizes::from([("vec".to_string(), self.data.len() as i64)])
    }

    /// The bytes of one vector.
    pub fn vector_bytes(&self) -> usize {
        self.dims as usize * if self.encoding == ENCODING_BYTE { 1 } else { 4 }
    }

    /// The vector of `doc`, if it has one.
    pub fn vector_of(&self, doc: i32) -> Option<&[u8]> {
        let ord = self.docs.binary_search(&doc).ok()?;
        let n = self.vector_bytes();
        self.data.get(ord * n..(ord + 1) * n)
    }

    /// Each document's vector, by docID up to `max_doc`.
    pub fn by_doc(&self, max_doc: i32) -> Vec<Option<Vec<u8>>> {
        let mut out = vec![None; max_doc.max(0) as usize];
        let n = self.vector_bytes();
        for (ord, doc) in self.docs.iter().enumerate() {
            if let Some(slot) = out.get_mut(*doc as usize) {
                *slot = self.data.get(ord * n..(ord + 1) * n).map(|b| b.to_vec());
            }
        }
        out
    }
}

/// OrdToDocDISIReaderConfiguration.fromStoredMeta: the documents of the
/// `size` vectors of a field, in ordinal order (the IndexedDISI and the
/// ordinal-to-doc table live in `data`).
pub fn read_stored_meta(meta: &mut ByteSliceInput, data: &[u8], size: u64) -> Result<Vec<i32>> {
    let docs_offset = meta.read_le_i64()?;
    let docs_length = meta.read_le_i64()?;
    let _jump_table_entry_count = meta.read_le_i16()?;
    let dense_rank_power = meta.read_u8()? as i8;
    if docs_offset > -1 {
        let _addresses_offset = meta.read_le_i64()?;
        let block_shift = meta.read_vint()? as u32;
        load_monotonic_meta(meta, size, block_shift)?;
        let _addresses_length = meta.read_le_i64()?;
    }
    Ok(match docs_offset {
        -2 => Vec::new(),
        -1 => (0..size as i32).collect(),
        off => disi_all_docs(data, off as u64, docs_length as u64, dense_rank_power, size)?,
    })
}

/// Lucene99FlatVectorsReader: every field of the .vemf / .vec pair, keyed by
/// field number.
pub fn read_flat_vectors(
    vemf: &[u8],
    vec: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<HashMap<i32, FlatVectors>> {
    codec_util::check_footer(vemf)?;
    codec_util::check_footer(vec)?;
    let mut meta = ByteSliceInput::new(vemf);
    let version = codec_util::check_index_header(&mut meta, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut data_in = ByteSliceInput::new(vec);
    let data_version =
        codec_util::check_index_header(&mut data_in, VECTOR_DATA_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    if version != data_version {
        return Err(CorruptIndex::msg(0, format!("Format versions mismatch: meta={version}, vector data={data_version}")));
    }
    let mut out = HashMap::new();
    loop {
        let number = meta.read_le_i32()?;
        if number == -1 {
            break;
        }
        let encoding = meta.read_le_i32()?;
        let similarity = meta.read_le_i32()?;
        let offset = meta.read_vlong()? as u64;
        let length = meta.read_vlong()? as u64;
        let dims = meta.read_vint()? as u32;
        let size = meta.read_le_i32()? as u64;
        let docs = read_stored_meta(&mut meta, vec, size)?;
        let width = if encoding as u8 == ENCODING_BYTE { 1 } else { 4 };
        if length != size * dims as u64 * width {
            return Err(CorruptIndex::msg(
                meta.position(),
                format!("Vector data length {length} not matching size = {size} * dims = {dims} * byteSize = {width}"),
            ));
        }
        let data = vec
            .get(offset as usize..(offset + length) as usize)
            .ok_or_else(|| CorruptIndex::msg(meta.position(), "vector data out of bounds".to_string()))?
            .to_vec();
        out.insert(number, FlatVectors { encoding: encoding as u8, similarity: similarity as u8, dims, docs, data });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_dense_and_sparse_fields() {
        let id = [7u8; ID_LENGTH];
        let floats: Vec<(i32, Vec<u8>)> =
            [(0, [1.0f32, 2.0]), (2, [3.0, 4.0])].iter().map(|(d, v)| (*d, v.iter().flat_map(|x| x.to_le_bytes()).collect())).collect();
        let bytes: Vec<(i32, Vec<u8>)> = (0..3).map(|d| (d, vec![d as u8, 1, 2])).collect();
        let fields = [
            FlatVectorField { number: 4, encoding: ENCODING_FLOAT32, similarity: 1, dims: 2, vectors: &floats },
            FlatVectorField { number: 5, encoding: ENCODING_BYTE, similarity: 0, dims: 3, vectors: &bytes },
        ];
        let (vemf, vec) = build_flat_vectors(&id, "ES93FlatVectorFormat_0", &fields, 3);
        let read = read_flat_vectors(&vemf, &vec, &id, "ES93FlatVectorFormat_0").unwrap();
        let f = &read[&4];
        assert_eq!(f.docs, vec![0, 2]);
        assert_eq!(f.vector_of(2).unwrap(), &floats[1].1[..]);
        assert!(f.vector_of(1).is_none());
        let b = &read[&5];
        assert_eq!(b.docs, vec![0, 1, 2]);
        assert_eq!(b.by_doc(3)[1].as_deref(), Some(&[1u8, 1, 2][..]));
    }
}
