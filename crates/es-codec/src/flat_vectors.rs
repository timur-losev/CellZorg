// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93FlatVectorFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorsWriter.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorsReader.java
//     (getOffHeapByteSize: the field's raw format reader's)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/DirectIOCapableLucene99FlatVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93HnswVectorsFormat.java (fieldsReader)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94ScalarQuantizedVectorsFormat.java (fieldsReader)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94HnswScalarQuantizedVectorsFormat.java (fieldsReader)
//
// The off-heap sizes of a segment's field (the node and index statistics'
// dense_vector.off_heap) are its format's readers' sizes, composed as the
// formats compose their readers (the Lucene readers' parts in
// core-codec-lucene).
//
// The `flat` index type of a dense_vector field: ES93FlatVectorFormat over
// ES93GenericFlatVectorsFormat, which records per field the raw format it
// stores the vectors with (.vfi) and delegates them to it: Lucene's flat
// format for float and byte vectors, the same files under another name for
// bit vectors. The format searches by scoring every vector. A search
// reads a field's raw vectors and the raw format they were written with
// (whose scorer it takes) from the flat format, or from the HNSW format
// together with the field's graph when the segment holds one; from the
// scalar-quantized and binarized formats (flat, or HNSW with the field's
// graph when the segment holds one) it reads the quantized vectors, which
// those formats score.

use std::collections::HashMap;

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::field_infos::FieldInfo;
use core_codec_lucene::hnsw::ReadHnswGraph;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::vectors::{build_flat_vectors, knn_field_format, read_flat_vectors, FlatVectorField, FlatVectors, OffHeapSizes};
use core_codec_lucene::scalar_quantized::{self, read_scalar_quantized, QuantizedVectors, ScalarEncoding};

use crate::bfloat16_vectors::{build_bfloat16_vectors, read_bfloat16_vectors, RAW_BFLOAT16_FORMAT};
use crate::bbq_vectors::{BinarizedVectors, BQ_FORMAT_NAME, HNSW_BQ_FORMAT_NAME};
use crate::quantized_vectors::{HNSW_SQ_FORMAT_NAME, SQ_FORMAT_NAME};

/// ES93FlatVectorFormat.NAME: the PerFieldKnnVectorsFormat name.
pub const FLAT_FORMAT_NAME: &str = "ES93FlatVectorFormat";
/// ES93GenericFlatVectorsFormat.VECTOR_FORMAT_INFO_EXTENSION
pub const VECTOR_FORMAT_INFO_EXTENSION: &str = "vfi";
const META_CODEC_NAME: &str = "ES93GenericFlatVectorsFormatMeta";
const VERSION_START: i32 = 0;
/// VERSION_ON_DISK_MERGE
const VERSION_CURRENT: i32 = 1;
/// DirectIOCapableLucene99FlatVectorsFormat.NAME
pub const RAW_FLOAT_BYTE_FORMAT: &str = "Lucene99FlatVectorsFormat";
/// The bit vector variant's name
pub const RAW_BIT_FORMAT: &str = "ES93BitFlatVectorsFormat";

/// One field's files as ES93FlatVectorFormat writes them for a flushed
/// segment under `suffix` (`ES93FlatVectorFormat_<n>`): (extension, bytes)
/// in the order they are created: the raw writer's .vemf and .vec (Lucene's
/// flat writer, or the bfloat16 one for that raw format), then the .vfi of
/// the generic format.
pub fn build_flat_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    use_direct_io: bool,
    on_disk_merge: bool,
    max_doc: i32,
) -> Vec<(&'static str, Vec<u8>)> {
    let (vemf, vec) = if raw_format == RAW_BFLOAT16_FORMAT {
        // the mapping gives bfloat16 fields float vectors only
        build_bfloat16_vectors(seg_id, suffix, std::slice::from_ref(field), max_doc)
            .unwrap_or_else(|e| panic!("bfloat16 vectors of field number {}: {e}", field.number))
    } else {
        build_flat_vectors(seg_id, suffix, std::slice::from_ref(field), max_doc)
    };
    let mut vfi = Output::new();
    vfi.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    // writeMeta at flush, for each field added
    vfi.write_le_i32(field.number);
    vfi.write_string(raw_format);
    vfi.write_u8(use_direct_io as u8); // useDirectIOReads: the field's on_disk_rescore
    vfi.write_u8(on_disk_merge as u8);
    // finish: no more fields
    vfi.write_le_i32(-1);
    vfi.write_footer();
    vec![("vemf", vemf), ("vec", vec), (VECTOR_FORMAT_INFO_EXTENSION, vfi.buf)]
}

/// ES93GenericFlatVectorsReader over a .vfi file: the raw format of each
/// field (by field number).
pub fn read_vector_format_info(vfi: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<HashMap<i32, String>, String> {
    codec_util::check_footer(vfi).map_err(|e| e.to_string())?;
    let mut input = ByteSliceInput::new(vfi);
    codec_util::check_index_header(&mut input, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)
        .map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    loop {
        let number = input.read_le_i32().map_err(|e| e.to_string())?;
        if number == -1 {
            break;
        }
        let format = input.read_string().map_err(|e| e.to_string())?;
        let _direct_io = input.read_u8().map_err(|e| e.to_string())?;
        let _on_disk_merge = input.read_u8().map_err(|e| e.to_string())?;
        out.insert(number, format);
    }
    Ok(out)
}

/// The raw vectors of an ES93FlatVectorFormat field group: the .vfi names
/// each field's raw format; float, byte and bit vectors are stored in
/// Lucene's flat files, bfloat16 ones in the bfloat16 format's (read back
/// as floats). One format instance writes one raw format.
pub fn read_flat_format(
    files: &dyn Fn(&str) -> Option<Vec<u8>>,
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<HashMap<i32, FlatVectors>, String> {
    let get = |ext: &str| files(ext).ok_or_else(|| format!("missing .{ext} of vector format {suffix}"));
    let raw = read_vector_format_info(&get(VECTOR_FORMAT_INFO_EXTENSION)?, seg_id, suffix)?;
    if let Some((_, f)) = raw
        .iter()
        .find(|(_, f)| f.as_str() != RAW_FLOAT_BYTE_FORMAT && f.as_str() != RAW_BIT_FORMAT && f.as_str() != RAW_BFLOAT16_FORMAT)
    {
        return Err(format!("reading vectors of the raw format [{f}] is not supported yet"));
    }
    if raw.values().any(|f| f == RAW_BFLOAT16_FORMAT) {
        return read_bfloat16_vectors(&get("vemf")?, &get("vec")?, seg_id, suffix).map_err(|e| e.to_string());
    }
    read_flat_vectors(&get("vemf")?, &get("vec")?, seg_id, suffix).map_err(|e| e.to_string())
}

/// The search reader's vectors resolver: the raw vectors of a field the
/// flat format wrote, or the HNSW, scalar-quantized or binarized formats (whose
/// readers read raw vectors through the same generic flat format, under
/// the same suffix); None for a field of another format.
pub fn knn_resolver(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<FlatVectors>, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Ok(None);
    };
    if ![
        FLAT_FORMAT_NAME,
        crate::hnsw_vectors::HNSW_FORMAT_NAME,
        SQ_FORMAT_NAME,
        HNSW_SQ_FORMAT_NAME,
        BQ_FORMAT_NAME,
        HNSW_BQ_FORMAT_NAME,
    ]
    .contains(&format)
    {
        return Ok(None);
    }
    let load = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).ok();
    let mut fields = read_flat_format(&load, &seg.seg_id, &suffix)?;
    Ok(Some(fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?))
}

/// HnswGraphProvider.getGraph of a segment's field for a merge (see
/// core_codec_lucene::reader::GraphResolver): the graph the field's HNSW
/// format holds (Lucene99HnswVectorsReader under ES93HnswVectorsFormat and
/// the quantized HNSW formats); None for the flat formats, and for a
/// segment that wrote no graph of the field.
pub fn graph_resolver(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<ReadHnswGraph>, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Ok(None);
    };
    if format != crate::hnsw_vectors::HNSW_FORMAT_NAME && format != HNSW_SQ_FORMAT_NAME && format != HNSW_BQ_FORMAT_NAME {
        return Ok(None);
    }
    let get = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).map_err(|_| format!("missing .{ext} of vector format {suffix}"));
    let mut fields = core_codec_lucene::hnsw::read_hnsw(&get("vem")?, &get("vex")?, &seg.seg_id, &suffix)?;
    let (_, graph) = fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
    Ok(graph)
}

/// KnnVectorsReader.getOffHeapByteSize of a segment's field, through the
/// per-field format: the raw vectors' sizes (ES93GenericFlatVectorsReader
/// delegates to the raw format's reader), with the quantized or binarized
/// vectors' and the graph's when the format has them.
pub fn off_heap_byte_size(seg: &SegmentHandle, info: &FieldInfo) -> Result<OffHeapSizes, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Err(format!("field [{}] of segment [{}] indexes no vectors", info.name, seg.seg_name).into());
    };
    let quantized = format == SQ_FORMAT_NAME || format == HNSW_SQ_FORMAT_NAME;
    let binarized = format == BQ_FORMAT_NAME || format == HNSW_BQ_FORMAT_NAME;
    let hnsw = format == crate::hnsw_vectors::HNSW_FORMAT_NAME || format == HNSW_SQ_FORMAT_NAME || format == HNSW_BQ_FORMAT_NAME;
    if format != FLAT_FORMAT_NAME && !hnsw && !quantized && !binarized {
        return Err(format!("the off-heap sizes of vectors of the format [{format}] are not supported yet").into());
    }
    let load = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).ok();
    let get = |ext: &str| load(ext).ok_or_else(|| format!("missing .{ext} of vector format {suffix}"));
    let missing = || format!("field {} not in vector format {suffix}", info.name);
    let raw = read_vector_format_info(&get(VECTOR_FORMAT_INFO_EXTENSION)?, &seg.seg_id, &suffix)?;
    let raw_format = raw.get(&info.number).cloned().ok_or_else(missing)?;
    let mut sizes = if raw_format == RAW_BFLOAT16_FORMAT {
        let fields = read_bfloat16_vectors(&get("vemf")?, &get("vec")?, &seg.seg_id, &suffix)?;
        crate::bfloat16_vectors::bfloat16_off_heap_byte_size(fields.get(&info.number).ok_or_else(missing)?)
    } else if raw_format == RAW_FLOAT_BYTE_FORMAT || raw_format == RAW_BIT_FORMAT {
        read_flat_vectors(&get("vemf")?, &get("vec")?, &seg.seg_id, &suffix)?.get(&info.number).ok_or_else(missing)?.off_heap_byte_size()
    } else {
        return Err(format!("the off-heap sizes of vectors of the raw format [{raw_format}] are not supported yet").into());
    };
    if quantized {
        let fields =
            read_scalar_quantized(&get(scalar_quantized::META_EXTENSION)?, &get(scalar_quantized::VECTOR_DATA_EXTENSION)?, &seg.seg_id, &suffix)?;
        // a field without an entry (byte vectors) has its raw sizes only
        if let Some(q) = fields.get(&info.number) {
            sizes = q.off_heap_byte_size(sizes);
        }
    }
    if binarized {
        sizes = crate::bbq_vectors::field_binarized(seg, info, &suffix)?.off_heap_byte_size(sizes);
    }
    if hnsw {
        let fields = core_codec_lucene::hnsw::read_hnsw(&get("vem")?, &get("vex")?, &seg.seg_id, &suffix)?;
        sizes = fields.get(&info.number).ok_or_else(missing)?.0.off_heap_byte_size(sizes);
    }
    Ok(sizes)
}

/// A field's vectors as a knn search of one segment reads them.
pub enum SearchVectors {
    /// the raw format named in the .vfi, the raw vectors, and the field's
    /// HNSW graph when the segment holds one
    Raw { raw_format: String, vectors: FlatVectors, graph: Option<ReadHnswGraph> },
    /// the scalar-quantized vectors of an int8 or int4 field, and its HNSW
    /// graph when the segment holds one
    Quantized { encoding: ScalarEncoding, vectors: QuantizedVectors, graph: Option<ReadHnswGraph> },
    /// the binarized vectors of a bbq_flat or bbq_hnsw field, and its HNSW
    /// graph when the segment holds one
    Binarized { vectors: BinarizedVectors, graph: Option<ReadHnswGraph> },
    /// a format or segment shape the search does not read (the reason)
    NotSupported(String),
}

/// The vectors a search scores for a field of a segment, with the field's
/// HNSW graph when the segment holds one: the raw vectors of the flat and HNSW formats
/// (ES93FlatVectorFormat and ES93HnswVectorsFormat fieldsReader, through
/// ES93GenericFlatVectorsReader), the quantized vectors of the
/// scalar-quantized ones (ES94ScalarQuantizedVectorsFormat and
/// ES94HnswScalarQuantizedVectorsFormat, through Lucene's
/// Lucene104ScalarQuantizedVectorsReader), the binarized vectors of the
/// binarized ones (ES93BinaryQuantizedVectorsFormat and
/// ES93HnswBinaryQuantizedVectorsFormat, through
/// ES818BinaryQuantizedVectorsReader).
pub fn search_vectors(seg: &SegmentHandle, info: &FieldInfo) -> Result<SearchVectors, BoxErr> {
    field_search_vectors(seg, info, false)
}

/// The raw vectors of a field (FloatVectorValues.rescorer and
/// getFloatVectorValues' vectorValue): those of search_vectors for the raw
/// formats, the generic flat files under a quantized format's quantized
/// ones.
pub fn raw_search_vectors(seg: &SegmentHandle, info: &FieldInfo) -> Result<SearchVectors, BoxErr> {
    field_search_vectors(seg, info, true)
}

fn field_search_vectors(seg: &SegmentHandle, info: &FieldInfo, raw_only: bool) -> Result<SearchVectors, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Ok(SearchVectors::NotSupported(format!("field [{}] of segment [{}] indexes no vectors", info.name, seg.seg_name)));
    };
    let quantized = format == SQ_FORMAT_NAME || format == HNSW_SQ_FORMAT_NAME;
    let binarized = format == BQ_FORMAT_NAME || format == HNSW_BQ_FORMAT_NAME;
    if format != FLAT_FORMAT_NAME && format != crate::hnsw_vectors::HNSW_FORMAT_NAME && !quantized && !binarized {
        return Ok(SearchVectors::NotSupported(format!("vectors of the format [{format}]")));
    }
    let load = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).ok();
    let get = |ext: &str| load(ext).ok_or_else(|| format!("missing .{ext} of vector format {suffix}"));
    let mut graph = None;
    if format == crate::hnsw_vectors::HNSW_FORMAT_NAME || format == HNSW_SQ_FORMAT_NAME || format == HNSW_BQ_FORMAT_NAME {
        let mut fields = core_codec_lucene::hnsw::read_hnsw(&get("vem")?, &get("vex")?, &seg.seg_id, &suffix)?;
        let (_, field_graph) =
            fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
        graph = field_graph;
    }
    if binarized && !raw_only {
        return Ok(SearchVectors::Binarized { vectors: crate::bbq_vectors::field_binarized(seg, info, &suffix)?, graph });
    }
    if quantized && !raw_only {
        let mut fields =
            read_scalar_quantized(&get(scalar_quantized::META_EXTENSION)?, &get(scalar_quantized::VECTOR_DATA_EXTENSION)?, &seg.seg_id, &suffix)?;
        let vectors = fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
        let wire = vectors.wire_number;
        return Ok(match wire.map(ScalarEncoding::from_wire_number) {
            Some(Some(encoding)) => SearchVectors::Quantized { encoding, vectors, graph },
            Some(None) => SearchVectors::NotSupported(format!("quantized vectors of the scalar encoding [{}]", wire.unwrap_or(0))),
            // no vector in this segment: nothing to score
            None => SearchVectors::Quantized { encoding: ScalarEncoding::SevenBit, vectors, graph },
        });
    }
    let raw = read_vector_format_info(&get(VECTOR_FORMAT_INFO_EXTENSION)?, &seg.seg_id, &suffix)?;
    let raw_format = raw.get(&info.number).cloned().ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
    if raw_format != RAW_FLOAT_BYTE_FORMAT && raw_format != RAW_BIT_FORMAT && raw_format != RAW_BFLOAT16_FORMAT {
        return Ok(SearchVectors::NotSupported(format!("vectors of the raw format [{raw_format}]")));
    }
    // bfloat16 vectors score as the floats they widen to exactly
    // (BFloat16VectorScorer computes Float32VectorScorer's similarities)
    let mut fields = if raw_format == RAW_BFLOAT16_FORMAT {
        read_bfloat16_vectors(&get("vemf")?, &get("vec")?, &seg.seg_id, &suffix)?
    } else {
        read_flat_vectors(&get("vemf")?, &get("vec")?, &seg.seg_id, &suffix)?
    };
    let vectors = fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
    Ok(SearchVectors::Raw { raw_format, vectors, graph })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::vectors::ENCODING_FLOAT32;

    #[test]
    fn round_trips_a_field() {
        let id = [3u8; ID_LENGTH];
        let vectors = vec![(1, [0.5f32, 0.25].iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>())];
        let field = FlatVectorField { number: 9, encoding: ENCODING_FLOAT32, similarity: 1, dims: 2, vectors: &vectors };
        let files = build_flat_format_files(&id, "ES93FlatVectorFormat_0", &field, RAW_FLOAT_BYTE_FORMAT, false, false, 2);
        let names: Vec<&str> = files.iter().map(|(e, _)| *e).collect();
        assert_eq!(names, ["vemf", "vec", "vfi"]);
        let by_ext: HashMap<&str, Vec<u8>> = files.into_iter().collect();
        let read = read_flat_format(&|e| by_ext.get(e).cloned(), &id, "ES93FlatVectorFormat_0").unwrap();
        assert_eq!(read[&9].docs, vec![1]);
    }
}
