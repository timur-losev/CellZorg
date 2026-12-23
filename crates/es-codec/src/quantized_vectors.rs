// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94ScalarQuantizedVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94HnswScalarQuantizedVectorsFormat.java
//     (fieldsReader: which reader exposes the centroid a merge reads)
//
// The int8 and int4 index types of a dense_vector field.
// ES94ScalarQuantizedVectorsFormat (int8_flat, int4_flat) is Lucene's
// scalar-quantized writer over ES93GenericFlatVectorsFormat, which keeps
// the raw vectors; 7 bits map to the SEVEN_BIT encoding, 4 bits to
// PACKED_NIBBLE. ES94HnswScalarQuantizedVectorsFormat (int8_hnsw,
// int4_hnsw) puts Lucene's HNSW index over that format; a field below the
// graph threshold gets no graph, and a flush builds the graph above it over
// the raw vectors, as for ES93HnswVectorsFormat (hnsw_vectors::field_graph).
// A merge builds it from the merged segments' graphs with the quantized
// scores instead (core_codec_lucene::hnsw_merge): the HNSW writer reads the
// merged quantized vectors back, and both encodings are symmetric, so the
// format's scorer supplier scores stored vector against stored vector
// (knn_scorer::QuantizedScorer::for_ordinals).

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::hnsw::{self, GraphlessField};
use core_codec_lucene::field_infos::FieldInfo;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::scalar_quantized::{self, build_scalar_quantized, read_scalar_quantized, QuantizedField, ScalarEncoding};
use core_codec_lucene::vectors::{knn_field_format, FlatVectorField};

use crate::flat_vectors::build_flat_format_files;

/// ES94ScalarQuantizedVectorsFormat.NAME
pub const SQ_FORMAT_NAME: &str = "ES94ScalarQuantizedVectorsFormat";
/// ES94HnswScalarQuantizedVectorsFormat.NAME
pub const HNSW_SQ_FORMAT_NAME: &str = "ES94HnswScalarQuantizedVectorsFormat";

/// The encoding ES94ScalarQuantizedVectorsFormat picks for a bit count;
/// None for the counts no index type of this slice uses (1 and 2 bits are
/// the single-bit and dibit encodings).
pub fn encoding_for_bits(bits: u8) -> Option<ScalarEncoding> {
    match bits {
        4 => Some(ScalarEncoding::PackedNibble),
        7 => Some(ScalarEncoding::SevenBit),
        _ => None,
    }
}

/// The centroid a merge reads from a segment's quantized field: the flat
/// format reads through ESQuantizedVectorsReader, a
/// Lucene104ScalarQuantizedVectorsReader, whose getCentroid the merge asks;
/// the HNSW format reads through Lucene99HnswVectorsReader, which has none
/// (the merge then recomputes the centroid), as do the unquantized formats.
pub fn centroid_resolver(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<Vec<f32>>, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Ok(None);
    };
    if format == crate::bbq_vectors::BQ_FORMAT_NAME {
        return crate::bbq_vectors::merge_centroid(seg, info);
    }
    if format != SQ_FORMAT_NAME {
        return Ok(None);
    }
    let get = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).map_err(|e| format!("missing .{ext} of vector format {suffix}: {e}"));
    let mut fields = read_scalar_quantized(
        &get(scalar_quantized::META_EXTENSION)?,
        &get(scalar_quantized::VECTOR_DATA_EXTENSION)?,
        &seg.seg_id,
        &suffix,
    )?;
    let field = fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?;
    // FieldEntry reads a centroid only for a field with vectors
    Ok(field.wire_number.map(|_| field.centroid))
}

/// One float field's files as ES94ScalarQuantizedVectorsFormat writes them
/// for a flushed segment, in creation order: the raw writer's .vemf, .vec
/// and .vfi (made first: it is an argument of the quantized writer), then
/// the quantized writer's .vemq and .veq. `centroid`: a merged segment's
/// (scalar_quantized::merged_centroid); None at flush.
#[allow(clippy::too_many_arguments)]
pub fn build_sq_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    bits: u8,
    use_direct_io: bool,
    on_disk_merge: bool,
    max_doc: i32,
    centroid: Option<&[f32]>,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let encoding = encoding_for_bits(bits).ok_or_else(|| format!("{bits}-bit scalar quantization is not supported"))?;
    let mut files = build_flat_format_files(seg_id, suffix, field, raw_format, use_direct_io, on_disk_merge, max_doc);
    let quantized =
        QuantizedField { number: field.number, similarity: field.similarity, dims: field.dims, vectors: field.vectors, centroid };
    let (vemq, veq) = build_scalar_quantized(seg_id, suffix, std::slice::from_ref(&quantized), encoding, max_doc)?;
    files.push((scalar_quantized::META_EXTENSION, vemq));
    files.push((scalar_quantized::VECTOR_DATA_EXTENSION, veq));
    Ok(files)
}

/// One field's files as ES94HnswScalarQuantizedVectorsFormat writes them
/// for a flushed segment, or a merged one without a graph: the
/// scalar-quantized format's files (the HNSW writer is handed its
/// writer), then .vem and .vex.
/// `use_direct_io` is the field's on_disk_rescore.
#[allow(clippy::too_many_arguments)]
pub fn build_hnsw_sq_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    bits: u8,
    use_direct_io: bool,
    on_disk_merge: bool,
    params: &crate::hnsw_vectors::HnswGraphParams,
    max_doc: i32,
    centroid: Option<&[f32]>,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut files =
        build_sq_format_files(seg_id, suffix, field, raw_format, bits, use_direct_io, on_disk_merge, max_doc, centroid)?;
    let entry = GraphlessField {
        number: field.number,
        encoding: field.encoding,
        similarity: field.similarity,
        dims: field.dims,
        count: field.vectors.len() as i32,
        m: params.m,
    };
    let count = field.vectors.len() as i32;
    let graph = match params.merge_readers {
        Some(readers) if count > 0 && hnsw::should_create_graph(params.threshold, count) => {
            let encoding = encoding_for_bits(bits).ok_or_else(|| format!("{bits}-bit scalar quantization is not supported"))?;
            let get = |ext: &str| files.iter().find(|(e, _)| *e == ext).map(|(_, b)| b.as_slice()).expect("just written");
            let mut fields = read_scalar_quantized(
                get(scalar_quantized::META_EXTENSION),
                get(scalar_quantized::VECTOR_DATA_EXTENSION),
                seg_id,
                suffix,
            )
            .map_err(|e| e.to_string())?;
            let quantized = fields.remove(&field.number).ok_or("the merged quantized field was not written")?;
            let mut scorer =
                crate::knn_scorer::QuantizedGraphScorer(crate::knn_scorer::QuantizedScorer::for_ordinals(&quantized, encoding));
            let docs: Vec<i32> = field.vectors.iter().map(|(d, _)| *d).collect();
            Some(core_codec_lucene::hnsw_merge::merge_graph(
                readers,
                &docs,
                params.m as usize,
                params.beam_width as usize,
                &mut scorer,
            ))
        }
        _ => crate::hnsw_vectors::field_graph(field, raw_format, params),
    };
    let (vem, vex) = hnsw::build_hnsw(seg_id, suffix, std::slice::from_ref(&entry), &mut [graph]);
    files.push((hnsw::META_EXTENSION, vem));
    files.push((hnsw::VECTOR_INDEX_EXTENSION, vex));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat_vectors::{read_flat_format, RAW_FLOAT_BYTE_FORMAT};
    use core_codec_lucene::vectors::ENCODING_FLOAT32;
    use std::collections::HashMap;

    #[test]
    fn writes_raw_then_quantized_then_graphless_files() {
        let id = [7u8; ID_LENGTH];
        let le = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let vectors = vec![(0, le(&[0.5, -1.0, 2.0, 0.0])), (1, le(&[1.5, 0.25, -0.5, 3.0]))];
        let field = FlatVectorField { number: 4, encoding: ENCODING_FLOAT32, similarity: 3, dims: 4, vectors: &vectors };
        let suffix = "ES94HnswScalarQuantizedVectorsFormat_0";
        let params = crate::hnsw_vectors::HnswGraphParams { m: 16, beam_width: 100, threshold: 150, unsorted_ords: None, merge_readers: None };
        let files = build_hnsw_sq_format_files(&id, suffix, &field, RAW_FLOAT_BYTE_FORMAT, 4, true, false, &params, 2, None).unwrap();
        let names: Vec<&str> = files.iter().map(|(e, _)| *e).collect();
        assert_eq!(names, ["vemf", "vec", "vfi", "vemq", "veq", "vem", "vex"]);
        let by_ext: HashMap<&str, Vec<u8>> = files.into_iter().collect();
        let raw = read_flat_format(&|e| by_ext.get(e).cloned(), &id, suffix).unwrap();
        assert_eq!(raw[&4].docs, vec![0, 1]);
        // two vectors of 2 packed bytes and 16 bytes of corrections
        let header = 4 + 1 + VECTOR_DATA_HEADER_TAIL;
        assert!(by_ext["veq"].len() >= header + 2 * (2 + 16));
    }

    /// the codec name and suffix bytes of the .veq index header
    const VECTOR_DATA_HEADER_TAIL: usize = scalar_quantized::VECTOR_DATA_CODEC_NAME.len() + 4 + ID_LENGTH + 1;
}
