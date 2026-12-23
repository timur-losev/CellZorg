// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93BinaryQuantizedVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93HnswBinaryQuantizedVectorsFormat.java
//     (NAME, BBQ_HNSW_GRAPH_THRESHOLD, fieldsWriter)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es818/ES818BinaryQuantizedVectorsFormat.java
//     (codec names, extensions, versions)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es818/ES818BinaryQuantizedVectorsWriter.java
//     (constructor, flush, writeField, writeBinarizedVectors, writeMeta, finish,
//     FieldWriter.addValue, mergeOneFlatVectorField, writeBinarizedVectorData, getCentroid,
//     writeSortingField: the centroid of a sorted flush)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es818/ES818BinaryQuantizedVectorsReader.java
//     (readFields, validateFieldEntry, FieldEntry.create, getCentroid, getOffHeapByteSize,
//     getRandomVectorScorerSupplierForMerge, writeBinarizedQueryData,
//     OffHeapBinarizedQueryVectorValues)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es818/ES818BinaryFlatVectorsScorer.java
//     (getRandomVectorScorer for a float query, BinarizedRandomVectorScorer)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/BQVectorUtils.java (discretize)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/ES93BinaryQuantizedVectorScorer.java
//     (FOUR_BIT_SCALE, BBQ_CORRECTIONS_BYTES, applyCorrections)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/DefaultES93BinaryQuantizedVectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/NativeBinaryQuantizedVectorScorer.java
//     (scoreBulk: the native dot products, then the native corrections)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/DefaultESVectorUtilSupport.java
//     (pack1BitValuesImpl, stride4BitValuesImpl, ipByteBinByteImpl)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/Native22ESVectorUtilSupport.java
//     (dotProduct for the centroid's)
//
// The bbq_flat and bbq_hnsw index types of a dense_vector field: better
// binary quantization. ES93BinaryQuantizedVectorsFormat keeps the raw
// vectors in ES93GenericFlatVectorsFormat and, through ES818's writer,
// each vector quantized to one bit per dimension against the segment's
// centroid (the mean of its vectors) with Elasticsearch's optimized scalar
// quantizer, the bits packed most significant first into a length rounded
// up to 64 dimensions, followed by the vector's interval, correction term
// (three floats) and the sum of its bits (an unsigned short): .vemb
// metadata and .veb data. ES93HnswBinaryQuantizedVectorsFormat puts
// Lucene's HNSW index over it; a field below the graph threshold (300 by
// default) gets no graph, and a flush builds the graph above it over the
// raw vectors (hnsw_vectors::field_graph). A merge builds it from the
// merged segments' graphs (core_codec_lucene::hnsw_merge) with the
// binarized scores: the reader of the merged segment quantizes each merged
// raw vector to a 4-bit query against the merged centroid (a temporary
// file of query records), and the scorer scores the scoring ordinal's
// query record against the binarized vectors as a search query is scored.
//
// A query is quantized to 4 bits against the same centroid and laid out
// as four bit planes; a vector's score is the bit planes' popcounts with
// its bits, weighted 1, 2, 4 and 8, corrected with both intervals and
// correction terms. The one-vector path corrects in Java float arithmetic,
// the batched path in the native library (simdvec), and they round
// differently, as for the scalar-quantized formats (knn_scorer).
// Vectors are binarized with the query quantizer's arithmetic (osq_query),
// the lanes of its sums added as a warmed node adds them: a node whose JIT
// has not compiled the quantizer writes intervals a few ulps away
// (DIVERGENCES D-0026).
//
// Fields under the COSINE function never come from Elasticsearch (cosine
// float vectors are stored normalized under DOT_PRODUCT) and are refused.

use std::collections::HashMap;

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::field_infos::FieldInfo;
use core_codec_lucene::hnsw::{self, GraphlessField};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::vectors::{
    align, knn_field_format, merge_off_heap_sizes, read_stored_meta, write_stored_meta, FlatVectorField, OffHeapSizes,
};
use core_codec_lucene::CorruptIndex;

use crate::flat_vectors::build_flat_format_files;
use crate::osq_query::quantize_query;
use crate::simdvec::{self, CorrectionParams};

/// ES93BinaryQuantizedVectorsFormat.NAME
pub const BQ_FORMAT_NAME: &str = "ES93BinaryQuantizedVectorsFormat";
/// ES93HnswBinaryQuantizedVectorsFormat.NAME
pub const HNSW_BQ_FORMAT_NAME: &str = "ES93HnswBinaryQuantizedVectorsFormat";
/// ES93HnswBinaryQuantizedVectorsFormat.BBQ_HNSW_GRAPH_THRESHOLD
pub const BBQ_HNSW_GRAPH_THRESHOLD: i32 = 300;

pub const META_CODEC_NAME: &str = "ES818BinaryQuantizedVectorsFormatMeta";
pub const VECTOR_DATA_CODEC_NAME: &str = "ES818BinaryQuantizedVectorsFormatData";
pub const META_EXTENSION: &str = "vemb";
pub const VECTOR_DATA_EXTENSION: &str = "veb";
const VERSION_START: i32 = 0;
const VERSION_CURRENT: i32 = 0;

/// ES93BinaryQuantizedVectorScorer.BBQ_CORRECTIONS_BYTES: three floats and
/// a short after each vector's bits
pub const CORRECTIONS_BYTES: usize = 3 * 4 + 2;
/// ES93BinaryQuantizedVectorScorer.FOUR_BIT_SCALE
const FOUR_BIT_SCALE: f32 = 1.0 / ((1 << 4) - 1) as f32;
/// BinaryQuantizer.B_QUERY: the query's bits per dimension
const B_QUERY: usize = 4;

/// VectorSimilarityFunction ordinals
const EUCLIDEAN: u8 = 0;
const COSINE: u8 = 2;
const MAXIMUM_INNER_PRODUCT: u8 = 3;
/// VectorEncoding.FLOAT32
const ENCODING_FLOAT32: i32 = 1;

/// BQVectorUtils.discretize(value, bucket): rounded up to a multiple of
/// the bucket
pub fn discretize(value: usize, bucket: usize) -> usize {
    value.div_ceil(bucket) * bucket
}

/// The bytes of one binarized vector of `dims` dimensions.
pub fn binary_bytes(dims: usize) -> usize {
    discretize(dims, 64) / 8
}

/// pack1BitValues: eight values per byte, the first in the most
/// significant bit.
fn pack_1bit(values: &[u8], packed: &mut [u8]) {
    packed.fill(0);
    for (i, &v) in values.iter().enumerate() {
        packed[i / 8] |= (v & 1) << (7 - i % 8);
    }
}

/// stride4BitValues: four bit planes of the values' bits, lowest first,
/// each packed as pack1BitValues packs.
fn stride_4bit(values: &[u8], packed: &mut [u8]) {
    packed.fill(0);
    let plane = packed.len() / 4;
    for (i, &v) in values.iter().enumerate() {
        for b in 0..4 {
            packed[b * plane + i / 8] |= ((v >> b) & 1) << (7 - i % 8);
        }
    }
}

/// ipByteBinByte: each query bit plane's popcount with the vector's bits,
/// shifted by the plane's bit (integer arithmetic: the native and Java
/// paths agree).
fn ip_byte_bin_byte(query: &[u8], vector: &[u8]) -> i64 {
    let size = vector.len();
    let mut total = 0i64;
    for s in 0..B_QUERY {
        let stripe: i64 = query[s * size..(s + 1) * size].iter().zip(vector).map(|(q, d)| (q & d).count_ones() as i64).sum();
        total += stripe << s;
    }
    total
}

/// The centroid a flush with an index sort quantizes against: flush
/// divides the dimension sums FieldWriter.addValue accumulated in the order
/// the vectors were added (writeSortingField then writes them sorted).
/// Lucene104ScalarQuantizedVectorsWriter sums and divides the same way.
/// `new_to_old`: each sorted ordinal's original one.
pub fn insertion_order_centroid(field: &FlatVectorField, new_to_old: &[i32]) -> Vec<f32> {
    let dims = field.dims as usize;
    let mut old_to_new = vec![0usize; new_to_old.len()];
    for (new, &o) in new_to_old.iter().enumerate() {
        old_to_new[o as usize] = new;
    }
    let mut sums = vec![0f32; dims];
    for &new in &old_to_new {
        for (s, x) in sums.iter_mut().zip(floats(&field.vectors[new].1)) {
            *s += x;
        }
    }
    let count = new_to_old.len() as f32;
    sums.iter().map(|s| s / count).collect()
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// The .vemb and .veb of a segment holding one field under `suffix`: the
/// writer's constructor writes both headers; flush (or a merge) binarizes
/// the field's vectors against its centroid and writes its metadata;
/// finish writes the end marker and the footers. `centroid`: a merged
/// segment's (mergeAndRecalculateCentroids); None at flush, where it is
/// the mean of the vectors (FieldWriter.addValue summed them in docID
/// order).
pub fn build_binarized(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    max_doc: i32,
    centroid: Option<&[f32]>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut meta = Output::new();
    let mut data = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    data.write_index_header(VECTOR_DATA_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    if field.similarity == COSINE {
        return Err("binarizing vectors under the COSINE similarity function is not supported".into());
    }
    let dims = field.dims as usize;
    let vectors: Vec<Vec<f32>> = field.vectors.iter().map(|(_, b)| floats(b)).collect();
    let count = vectors.len();
    let mut center = vec![0f32; dims];
    match centroid {
        Some(c) => center.copy_from_slice(c),
        None if count > 0 => {
            let mut sums = vec![0f32; dims];
            for v in &vectors {
                for (s, x) in sums.iter_mut().zip(v) {
                    *s += x;
                }
            }
            for (c, s) in center.iter_mut().zip(&sums) {
                *c = s / count as f32;
            }
        }
        None => {}
    }
    // writeField: the binarized vectors, aligned to a float
    let offset = align(&mut data, 4);
    let discrete = discretize(dims, 64);
    let mut bits = vec![0u8; discrete];
    let mut packed = vec![0u8; discrete / 8];
    for v in &vectors {
        let (quantized, c) = quantize_query(field.similarity, v, 1, &center);
        bits[..dims].copy_from_slice(&quantized);
        pack_1bit(&bits, &mut packed);
        data.write_bytes(&packed);
        data.write_le_i32(c.lower_interval.to_bits() as i32);
        data.write_le_i32(c.upper_interval.to_bits() as i32);
        data.write_le_i32(c.additional_correction.to_bits() as i32);
        data.write_le_i16(c.quantized_component_sum as u16 as i16);
    }
    let length = data.len() - offset;
    // ESVectorUtil.dotProduct: the native vec_dotf32 on a node with the
    // native library
    let centroid_dp = if count > 0 { simdvec::dot_f32(&center, &center) } else { 0.0 };
    // writeMeta
    meta.write_le_i32(field.number);
    meta.write_le_i32(ENCODING_FLOAT32);
    meta.write_le_i32(field.similarity as i32);
    meta.write_vint(field.dims);
    meta.write_vlong(offset);
    meta.write_vlong(length);
    meta.write_vint(count as u32);
    if count > 0 {
        for c in &center {
            meta.write_bytes(&c.to_le_bytes());
        }
        meta.write_le_i32(centroid_dp.to_bits() as i32);
    }
    write_stored_meta(&mut meta, &mut data, field.vectors.iter().map(|(d, _)| *d).collect(), max_doc);
    meta.write_le_i32(-1);
    meta.write_footer();
    data.write_footer();
    Ok((meta.buf, data.buf))
}

/// One float field's files as ES93BinaryQuantizedVectorsFormat writes
/// them, in creation order: the raw writer's .vemf, .vec and .vfi (made
/// first: it is an argument of the binarized writer), then .vemb and .veb.
#[allow(clippy::too_many_arguments)]
pub fn build_bq_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    use_direct_io: bool,
    on_disk_merge: bool,
    max_doc: i32,
    centroid: Option<&[f32]>,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut files = build_flat_format_files(seg_id, suffix, field, raw_format, use_direct_io, on_disk_merge, max_doc);
    let (vemb, veb) = build_binarized(seg_id, suffix, field, max_doc, centroid)?;
    files.push((META_EXTENSION, vemb));
    files.push((VECTOR_DATA_EXTENSION, veb));
    Ok(files)
}

/// One field's files as ES93HnswBinaryQuantizedVectorsFormat writes them
/// for a flushed segment, or a merged one without a graph: the binarized
/// format's files (the HNSW writer is handed its writer), then .vem and
/// .vex. `use_direct_io` is the field's on_disk_rescore.
#[allow(clippy::too_many_arguments)]
pub fn build_hnsw_bq_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    use_direct_io: bool,
    on_disk_merge: bool,
    params: &crate::hnsw_vectors::HnswGraphParams,
    max_doc: i32,
    centroid: Option<&[f32]>,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut files = build_bq_format_files(seg_id, suffix, field, raw_format, use_direct_io, on_disk_merge, max_doc, centroid)?;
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
            let get = |ext: &str| files.iter().find(|(e, _)| *e == ext).map(|(_, b)| b.as_slice()).expect("just written");
            let mut fields =
                read_binarized(get(META_EXTENSION), get(VECTOR_DATA_EXTENSION), seg_id, suffix).map_err(|e| e.to_string())?;
            let binarized = fields.remove(&field.number).ok_or("the merged binarized field was not written")?;
            // the merged raw vectors as floats (a bfloat16 raw format's
            // were read back widened)
            let raw: Vec<Vec<f32>> = field.vectors.iter().map(|(_, b)| floats(b)).collect();
            let mut scorer = BinarizedGraphScorer::new(&binarized, &raw)?;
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

/// One field of a .vemb / .veb pair, as the reader's FieldEntry and its
/// off-heap binarized values see it.
pub struct BinarizedVectors {
    pub similarity: u8,
    pub dims: u32,
    /// the segment's centroid (empty without vectors)
    pub centroid: Vec<f32>,
    pub centroid_dp: f32,
    /// documents with a vector, in ordinal order
    pub docs: Vec<i32>,
    /// each vector's record in ordinal order: its bits, then
    /// CORRECTIONS_BYTES of corrections (little-endian)
    pub data: Vec<u8>,
}

impl BinarizedVectors {
    /// ES818BinaryQuantizedVectorsReader.getOffHeapByteSize: the raw
    /// format's sizes and the binarized vectorDataLength in the .veb
    pub fn off_heap_byte_size(&self, raw: OffHeapSizes) -> OffHeapSizes {
        merge_off_heap_sizes(raw, OffHeapSizes::from([("veb".to_string(), self.data.len() as i64)]))
    }

    /// The bytes of one vector's bits.
    pub fn vector_bytes(&self) -> usize {
        binary_bytes(self.dims as usize)
    }

    /// The record of ordinal `ord`.
    pub fn record(&self, ord: usize) -> &[u8] {
        let n = self.vector_bytes() + CORRECTIONS_BYTES;
        &self.data[ord * n..(ord + 1) * n]
    }
}

/// ES818BinaryQuantizedVectorsReader: every field of the .vemb / .veb
/// pair, keyed by field number.
pub fn read_binarized(
    vemb: &[u8],
    veb: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> core_codec_lucene::Result<HashMap<i32, BinarizedVectors>> {
    codec_util::check_footer(vemb)?;
    codec_util::check_footer(veb)?;
    let mut meta = ByteSliceInput::new(vemb);
    let version = codec_util::check_index_header(&mut meta, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut data_in = ByteSliceInput::new(veb);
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
        if encoding != ENCODING_FLOAT32 {
            return Err(CorruptIndex::msg(meta.position(), format!("unexpected vector encoding [{encoding}]")));
        }
        let similarity = meta.read_le_i32()? as u8;
        let dims = meta.read_vint()? as u32;
        let offset = meta.read_vlong()? as u64;
        let length = meta.read_vlong()? as u64;
        let size = meta.read_vint()? as u64;
        let (centroid, centroid_dp) = if size > 0 {
            let mut centroid = Vec::with_capacity(dims as usize);
            for _ in 0..dims {
                centroid.push(f32::from_bits(meta.read_le_i32()? as u32));
            }
            (centroid, f32::from_bits(meta.read_le_i32()? as u32))
        } else {
            (Vec::new(), 0.0)
        };
        let docs = read_stored_meta(&mut meta, veb, size)?;
        // validateFieldEntry
        let binary_dims = binary_bytes(dims as usize);
        let expected = (binary_dims + CORRECTIONS_BYTES) as u64 * size;
        if expected != length {
            return Err(CorruptIndex::msg(
                meta.position(),
                format!("Binarized vector data length {length} not matching size = {size} * (binaryBytes={binary_dims} + 14) = {expected}"),
            ));
        }
        let data = veb
            .get(offset as usize..(offset + length) as usize)
            .ok_or_else(|| CorruptIndex::msg(meta.position(), "vector data out of bounds".to_string()))?
            .to_vec();
        out.insert(number, BinarizedVectors { similarity, dims, centroid, centroid_dp, docs, data });
    }
    Ok(out)
}

/// A field's binarized vectors in a segment (the format's .vemb / .veb
/// under the field's suffix).
pub fn field_binarized(seg: &SegmentHandle, info: &FieldInfo, suffix: &str) -> Result<BinarizedVectors, BoxErr> {
    let get = |ext: &str| seg.load(&format!("_{suffix}.{ext}")).map_err(|e| format!("missing .{ext} of vector format {suffix}: {e}"));
    let mut fields = read_binarized(&get(META_EXTENSION)?, &get(VECTOR_DATA_EXTENSION)?, &seg.seg_id, suffix)?;
    Ok(fields.remove(&info.number).ok_or_else(|| format!("field {} not in vector format {suffix}", info.name))?)
}

/// getCentroid for a merge: the binarized format's own reader
/// (ES818BinaryQuantizedVectorsReader) exposes the segment's centroid;
/// the HNSW format reads through Lucene99HnswVectorsReader, which has
/// none (the merge then recomputes it).
pub fn merge_centroid(seg: &SegmentHandle, info: &FieldInfo) -> Result<Option<Vec<f32>>, BoxErr> {
    let Some((format, suffix)) = knn_field_format(info) else {
        return Ok(None);
    };
    if format != BQ_FORMAT_NAME {
        return Ok(None);
    }
    let field = field_binarized(seg, info, &suffix)?;
    Ok((!field.docs.is_empty()).then_some(field.centroid))
}

/// ES818BinaryFlatVectorsScorer's RandomVectorScorer over one segment's
/// binarized vectors of a field, for a float query.
pub struct BinarizedScorer<'a> {
    vectors: &'a BinarizedVectors,
    vector_bytes: usize,
    /// the query's four bit planes
    query: Vec<u8>,
    params: CorrectionParams,
}

/// The query side of a float vector: quantized to 4 bits against the
/// centroid, strided into bit planes, and its corrections.
fn binarized_query(vectors: &BinarizedVectors, query: &[f32]) -> (Vec<u8>, crate::osq_query::QueryCorrections) {
    let dims = vectors.dims as usize;
    let (quantized, c) = quantize_query(vectors.similarity, query, B_QUERY as u8, &vectors.centroid);
    let vector_bytes = vectors.vector_bytes();
    let mut values = vec![0u8; vector_bytes * 8];
    values[..dims].copy_from_slice(&quantized);
    let mut planes = vec![0u8; B_QUERY * vector_bytes];
    stride_4bit(&values, &mut planes);
    (planes, c)
}

impl<'a> BinarizedScorer<'a> {
    /// getRandomVectorScorer: the query quantized to 4 bits against the
    /// segment's centroid, strided into bit planes.
    pub fn new(vectors: &'a BinarizedVectors, query: &[f32]) -> Result<Self, String> {
        let dims = vectors.dims as usize;
        if query.len() != dims {
            return Err(format!("vector query dimension: {} differs from field dimension: {dims}", query.len()));
        }
        if vectors.similarity == COSINE {
            return Err("scoring binarized vectors under the COSINE similarity function is not supported".into());
        }
        let (planes, c) = binarized_query(vectors, query);
        let vector_bytes = vectors.vector_bytes();
        let params = CorrectionParams {
            similarity: vectors.similarity,
            dims: dims as i32,
            query: c,
            query_bit_scale: FOUR_BIT_SCALE,
            index_bit_scale: 1.0,
            centroid_dp: vectors.centroid_dp,
            component_sum_as_int: false,
        };
        Ok(BinarizedScorer { vectors, vector_bytes, query: planes, params })
    }

    fn raw(&self, record: &[u8]) -> i64 {
        ip_byte_bin_byte(&self.query, &record[..self.vector_bytes])
    }

    /// score: ES93BinaryQuantizedVectorScorer.applyCorrections in Java
    /// float arithmetic
    pub fn score(&self, ord: usize) -> f32 {
        let record = self.vectors.record(ord);
        let qc_dist = self.raw(record) as f32;
        let n = self.vector_bytes;
        let word = |i: usize| f32::from_le_bytes([record[n + 4 * i], record[n + 4 * i + 1], record[n + 4 * i + 2], record[n + 4 * i + 3]]);
        let (ax, upper, index_ac) = (word(0), word(1), word(2));
        let x1 = u16::from_le_bytes([record[n + 12], record[n + 13]]) as f32;
        let p = &self.params;
        // `lx` is a bit vector's: no scaling
        let lx = upper - ax;
        let ay = p.query.lower_interval;
        let ly = (p.query.upper_interval - ay) * FOUR_BIT_SCALE;
        let y1 = p.query.quantized_component_sum as f32;
        let score = ax * ay * p.dims as f32 + ay * lx * x1 + ax * ly * y1 + lx * ly * qc_dist;
        let q_ac = p.query.additional_correction;
        use core_codec_lucene::java_math::{max_f32, min_f32};
        use core_codec_lucene::vector_util::{normalize_to_unit_interval, scale_max_inner_product_score};
        if p.similarity == EUCLIDEAN {
            let score = q_ac + index_ac - 2.0 * score;
            // VectorUtil.normalizeDistanceToUnitInterval
            1.0 / (1.0 + max_f32(score, 0.0))
        } else {
            let score = score + (q_ac + index_ac - p.centroid_dp);
            if p.similarity == MAXIMUM_INNER_PRODUCT {
                return scale_max_inner_product_score(score);
            }
            normalize_to_unit_interval(min_f32(1.0, max_f32(score, -1.0)))
        }
    }

    /// scoreBulk on a node with the native library: the integer dot
    /// products, then the library's bulk corrections
    pub fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        let records: Vec<&[u8]> = ords.iter().map(|&o| self.vectors.record(o)).collect();
        let mut scores: Vec<f32> = records.iter().map(|r| self.raw(r) as f32).collect();
        simdvec::apply_corrections_bulk(&self.params, &records, self.vector_bytes, &mut scores);
        scores
    }
}

/// BinarizedRandomVectorScorer over a merged segment: each ordinal's raw
/// vector quantized as a query (writeBinarizedQueryData; the component sum
/// round-trips through an unsigned short), the scoring ordinal's query
/// scored against the binarized vectors.
pub struct BinarizedGraphScorer<'a> {
    scorer: BinarizedScorer<'a>,
    queries: Vec<(Vec<u8>, crate::osq_query::QueryCorrections)>,
}

impl<'a> BinarizedGraphScorer<'a> {
    pub fn new(vectors: &'a BinarizedVectors, raw: &[Vec<f32>]) -> Result<Self, String> {
        if vectors.similarity == COSINE {
            return Err("scoring binarized vectors under the COSINE similarity function is not supported".into());
        }
        let queries: Vec<_> = raw.iter().map(|v| binarized_query(vectors, v)).collect();
        // the query is replaced by setScoringOrdinal before any score
        let scorer = BinarizedScorer::new(vectors, &vectors.centroid)?;
        Ok(BinarizedGraphScorer { scorer, queries })
    }
}

impl core_codec_lucene::hnsw_graph::GraphScorer for BinarizedGraphScorer<'_> {
    fn score(&mut self, node: i32) -> f32 {
        self.scorer.score(node as usize)
    }

    fn bulk_score(&mut self, nodes: &[i32], scores: &mut [f32]) -> f32 {
        if nodes.is_empty() {
            return f32::NEG_INFINITY;
        }
        let ords: Vec<usize> = nodes.iter().map(|&n| n as usize).collect();
        let mut max = f32::NEG_INFINITY;
        for (i, s) in self.scorer.bulk_score(&ords).into_iter().enumerate() {
            scores[i] = s;
            max = core_codec_lucene::hnsw_graph::java_max(max, s);
        }
        max
    }
}

impl core_codec_lucene::hnsw_graph::HnswScorer for BinarizedGraphScorer<'_> {
    fn set_scoring_ordinal(&mut self, node: i32) {
        let (planes, c) = &self.queries[node as usize];
        self.scorer.query.clone_from(planes);
        self.scorer.params.query = *c;
    }
}

impl core_codec_lucene::knn::OrdScorer for BinarizedScorer<'_> {
    fn max_ord(&self) -> usize {
        self.vectors.docs.len()
    }

    fn ord_to_doc(&self, ord: usize) -> i32 {
        self.vectors.docs[ord]
    }

    fn score(&self, ord: usize) -> f32 {
        BinarizedScorer::score(self, ord)
    }

    fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        BinarizedScorer::bulk_score(self, ords)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::vectors::ENCODING_FLOAT32;

    fn le(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    #[test]
    fn a_sorted_flush_sums_in_insertion_order() {
        // added as 1e8, 1, -1e8 (1e8 + 1 rounds back to 1e8: the sum is
        // 0); sorted as -1e8, 1e8, 1, whose sum would be 1
        let vectors = vec![(0, le(&[-1e8])), (1, le(&[1e8])), (2, le(&[1.0]))];
        let field = FlatVectorField { number: 1, encoding: ENCODING_FLOAT32, similarity: 0, dims: 1, vectors: &vectors };
        assert_eq!(insertion_order_centroid(&field, &[2, 0, 1]), vec![0.0]);
        assert_eq!(insertion_order_centroid(&field, &[0, 1, 2]), vec![1.0 / 3.0]);
    }

    #[test]
    fn packs_bits_and_planes_most_significant_first() {
        let mut packed = [0u8; 2];
        pack_1bit(&[1, 0, 1, 1, 0, 0, 0, 1, 1], &mut packed);
        assert_eq!(packed, [0b1011_0001, 0b1000_0000]);
        let mut planes = [0u8; 4];
        stride_4bit(&[0b0101, 0b1010, 0b1111], &mut planes);
        assert_eq!(planes, [0b1010_0000, 0b0110_0000, 0b1010_0000, 0b0110_0000]);
        // the planes' popcounts with the vector's bits, weighted 1, 2, 4, 8
        assert_eq!(ip_byte_bin_byte(&planes, &[0b1110_0000]), 5 + 10 + 15);
        assert_eq!(discretize(65, 64), 128);
        assert_eq!(binary_bytes(3), 8);
    }

    #[test]
    fn writes_and_reads_a_field_and_scores_it() {
        let id = [5u8; ID_LENGTH];
        let raw: Vec<Vec<f32>> = (0..10).map(|i| (0..70).map(|d| ((i * 7 + d * 3) % 11) as f32 / 5.0 - 1.0).collect()).collect();
        let vectors: Vec<(i32, Vec<u8>)> = raw.iter().enumerate().map(|(i, v)| (i as i32 * 2, le(v))).collect();
        for similarity in [0u8, 1, 3] {
            let field = FlatVectorField { number: 3, encoding: ENCODING_FLOAT32, similarity, dims: 70, vectors: &vectors };
            let (vemb, veb) = build_binarized(&id, "s", &field, 20, None).unwrap();
            let read = read_binarized(&vemb, &veb, &id, "s").unwrap();
            let f = &read[&3];
            assert_eq!(f.docs, (0..10).map(|i| i * 2).collect::<Vec<i32>>());
            assert_eq!(f.vector_bytes(), 16);
            assert_eq!(f.data.len(), 10 * (16 + CORRECTIONS_BYTES));
            // a vector's bit sum is its component sum
            for ord in 0..10 {
                let r = f.record(ord);
                let ones: u32 = r[..16].iter().map(|b| b.count_ones()).sum();
                assert_eq!(ones, u16::from_le_bytes([r[28], r[29]]) as u32);
            }
            let scorer = BinarizedScorer::new(f, &raw[4]).unwrap();
            let ords: Vec<usize> = (0..10).collect();
            let bulk = scorer.bulk_score(&ords);
            for ord in 0..10 {
                let one = scorer.score(ord);
                assert!(one.is_finite() && one >= 0.0);
                // the native and Java corrections agree up to rounding
                assert!((one - bulk[ord]).abs() <= 1e-2 * one.abs().max(1.0), "{similarity}: {one} vs {}", bulk[ord]);
            }
        }
    }

    #[test]
    fn an_empty_field_has_no_centroid() {
        let id = [1u8; ID_LENGTH];
        let field = FlatVectorField { number: 1, encoding: ENCODING_FLOAT32, similarity: 1, dims: 4, vectors: &[] };
        let (vemb, veb) = build_binarized(&id, "s", &field, 3, None).unwrap();
        let read = read_binarized(&vemb, &veb, &id, "s").unwrap();
        assert!(read[&1].docs.is_empty() && read[&1].centroid.is_empty());
    }
}
