// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorScorer.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93FlatBitVectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Float32VectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int8VectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/ESVectorUtil.java (hammingScore)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94ScalarQuantizedVectorsFormat.java
//     (ESQuantizedFlatVectorsScorer.getRandomVectorScorer(sim, values, float[]))
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int7uOSQVectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int4VectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int4Corrections.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int7uOSQVectorScorerSupplier.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int4VectorScorerSupplier.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94ScalarQuantizedVectorsFormat.java
//     (ESQuantizedFlatVectorsScorer.getRandomVectorScorerSupplier)
//
// Scoring a query vector against the raw vectors of a segment, as the
// generic flat format's scorer does at search time on a node that loaded
// the native vector library: float and byte vectors through its distance
// kernels (simdvec), bit vectors by Hamming similarity. Each scorer has
// the one-vector path (`score`) and the batched path (`bulk_score`), whose
// float sums differ in their last bits; the caller picks the path the
// equivalent Lucene code takes. The similarity is the field's Lucene
// function ordinal (cosine float fields store normalized vectors and score
// with the dot product). Distances become scores with Lucene's VectorUtil
// formulas: (1 + dot) / 2 clamped at 0, 1 / (1 + distance), and the
// maximum inner product scaling; byte dot products are scaled by
// dims * 2^15, byte cosines are not clamped.
//
// A scalar-quantized field (int8: 7 bits, int4: packed 4 bits) is scored
// on its quantized vectors: the query is quantized against the segment's
// centroid (osq_query), compared by exact integer dot products, and the
// result corrected with both vectors' intervals and correction terms. The
// one-vector path corrects in Java float arithmetic, the batched path in
// the native library (simdvec), and they round differently. A merge
// building the graph of such a field scores one stored vector against the
// others the same way (the ordinal suppliers): the scoring ordinal's
// quantized bytes, unpacked high nibbles first for int4, and its stored
// corrections are the query.

use core_codec_lucene::java_math::max_f32;
use core_codec_lucene::vectors::{FlatVectors, ENCODING_BYTE, ENCODING_FLOAT32};

use core_codec_lucene::scalar_quantized::{corrections, QuantizedVectors, ScalarEncoding};

use crate::flat_vectors::RAW_BIT_FORMAT;
use crate::osq_query::quantize_query;
use crate::simdvec::{self, CorrectionParams};

const EUCLIDEAN: u8 = 0;
const COSINE: u8 = 2;
const MAXIMUM_INNER_PRODUCT: u8 = 3;

/// A query vector in the field's element encoding.
#[derive(Clone, Debug, PartialEq)]
pub enum QueryVector {
    Float(Vec<f32>),
    /// byte vectors, and bit vectors packed eight dimensions per byte
    Byte(Vec<i8>),
}

/// VectorUtil.normalizeToUnitInterval
fn normalize_to_unit_interval(v: f32) -> f32 {
    max_f32((1.0 + v) / 2.0, 0.0)
}

/// VectorUtil.normalizeDistanceToUnitInterval
fn normalize_distance(d: f32) -> f32 {
    1.0 / (1.0 + d)
}

/// VectorUtil.scaleMaxInnerProductScore
fn scale_max_inner_product(v: f32) -> f32 {
    if v < 0.0 {
        1.0 / (1.0 + -1.0 * v)
    } else {
        v + 1.0
    }
}

enum Kind {
    Float(Vec<f32>),
    Byte(Vec<i8>),
    Bit(Vec<u8>),
}

/// A RandomVectorScorer over one segment's vectors of a field.
pub struct VectorScorer<'a> {
    vectors: &'a FlatVectors,
    similarity: u8,
    dims: usize,
    query: Kind,
}

impl<'a> VectorScorer<'a> {
    /// ES93GenericFlatVectorScorer.getRandomVectorScorer for a field whose
    /// raw format is `raw_format`; the query must have the field's
    /// encoding and length.
    pub fn new(vectors: &'a FlatVectors, raw_format: &str, query: QueryVector) -> Result<Self, String> {
        let dims = vectors.dims as usize;
        let kind = match (vectors.encoding, query) {
            (ENCODING_FLOAT32, QueryVector::Float(q)) => {
                if q.len() != dims {
                    return Err(format!("vector query dimension: {} differs from field dimension: {dims}", q.len()));
                }
                Kind::Float(q)
            }
            (ENCODING_BYTE, QueryVector::Byte(q)) if raw_format == RAW_BIT_FORMAT => {
                if q.len() != dims {
                    return Err(format!("vector query dimension: {} differs from field dimension: {dims}", q.len()));
                }
                Kind::Bit(q.into_iter().map(|b| b as u8).collect())
            }
            (ENCODING_BYTE, QueryVector::Byte(q)) => {
                if q.len() != dims {
                    return Err(format!("vector query dimension: {} differs from field dimension: {dims}", q.len()));
                }
                Kind::Byte(q)
            }
            (e, q) => return Err(format!("a query vector of {q:?} cannot score vectors of encoding {e}")),
        };
        Ok(VectorScorer { vectors, similarity: vectors.similarity, dims, query: kind })
    }

    /// The number of vectors (maxOrd).
    pub fn max_ord(&self) -> usize {
        self.vectors.docs.len()
    }

    /// The document of an ordinal.
    pub fn ord_to_doc(&self, ord: usize) -> i32 {
        self.vectors.docs[ord]
    }

    fn raw(&self, ord: usize) -> &[u8] {
        let n = self.vectors.vector_bytes();
        &self.vectors.data[ord * n..(ord + 1) * n]
    }

    fn floats(&self, ord: usize) -> Vec<f32> {
        self.raw(ord).chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    fn bytes(&self, ord: usize) -> Vec<i8> {
        self.raw(ord).iter().map(|&b| b as i8).collect()
    }

    fn float_score(&self, raw: f32) -> f32 {
        match self.similarity {
            EUCLIDEAN => normalize_distance(raw),
            MAXIMUM_INNER_PRODUCT => scale_max_inner_product(raw),
            // DOT_PRODUCT, and COSINE, which the native factory scores
            // with the dot product too
            _ => normalize_to_unit_interval(raw),
        }
    }

    fn byte_score(&self, raw: f32) -> f32 {
        match self.similarity {
            EUCLIDEAN => normalize_distance(raw),
            MAXIMUM_INNER_PRODUCT => scale_max_inner_product(raw),
            COSINE => (1.0 + raw) / 2.0,
            // DOT_PRODUCT
            _ => 0.5 + raw / (self.dims as i32 * (1 << 15)) as f32,
        }
    }

    /// ESVectorUtil.hammingScore
    fn hamming_score(&self, q: &[u8], v: &[u8]) -> f32 {
        let bits = (q.len() * 8) as i32;
        let xor: i32 = q.iter().zip(v).map(|(a, b)| (a ^ b).count_ones() as i32).sum();
        (bits - xor) as f32 / bits as f32
    }

    /// RandomVectorScorer.score: the one-vector kernel.
    pub fn score(&self, ord: usize) -> f32 {
        match &self.query {
            Kind::Float(q) => {
                let v = self.floats(ord);
                let raw = match self.similarity {
                    EUCLIDEAN => simdvec::sqr_f32(q, &v),
                    _ => simdvec::dot_f32(q, &v),
                };
                self.float_score(raw)
            }
            Kind::Byte(q) => {
                let v = self.bytes(ord);
                let raw = match self.similarity {
                    EUCLIDEAN => simdvec::sqr_i8(q, &v),
                    COSINE => simdvec::cos_i8(q, &v),
                    _ => simdvec::dot_i8(q, &v),
                };
                self.byte_score(raw)
            }
            Kind::Bit(q) => self.hamming_score(q, self.raw(ord)),
        }
    }

    /// RandomVectorScorer.bulkScore: the scores of `ords`, through the
    /// native bulk kernels (bit vectors score one by one).
    pub fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        match &self.query {
            Kind::Float(q) => {
                let owned: Vec<Vec<f32>> = ords.iter().map(|&o| self.floats(o)).collect();
                let refs: Vec<&[f32]> = owned.iter().map(Vec::as_slice).collect();
                let raw = match self.similarity {
                    EUCLIDEAN => simdvec::sqr_f32_bulk(&refs, q),
                    _ => simdvec::dot_f32_bulk(&refs, q),
                };
                raw.into_iter().map(|r| self.float_score(r)).collect()
            }
            Kind::Byte(q) => {
                let owned: Vec<Vec<i8>> = ords.iter().map(|&o| self.bytes(o)).collect();
                let raw: Vec<f32> = match self.similarity {
                    EUCLIDEAN => owned.iter().map(|v| simdvec::sqr_i8(v, q)).collect(),
                    COSINE => {
                        let refs: Vec<&[i8]> = owned.iter().map(Vec::as_slice).collect();
                        simdvec::cos_i8_bulk(&refs, q)
                    }
                    _ => owned.iter().map(|v| simdvec::dot_i8(v, q)).collect(),
                };
                raw.into_iter().map(|r| self.byte_score(r)).collect()
            }
            Kind::Bit(_) => ords.iter().map(|&o| self.score(o)).collect(),
        }
    }
}

impl core_codec_lucene::knn::OrdScorer for VectorScorer<'_> {
    fn max_ord(&self) -> usize {
        VectorScorer::max_ord(self)
    }

    fn ord_to_doc(&self, ord: usize) -> i32 {
        VectorScorer::ord_to_doc(self, ord)
    }

    fn score(&self, ord: usize) -> f32 {
        VectorScorer::score(self, ord)
    }

    fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        VectorScorer::bulk_score(self, ords)
    }
}

/// The quantized scorers' RandomVectorScorer over one segment's quantized
/// vectors of a field (Int7uOSQVectorScorer, Int4VectorScorer).
pub struct QuantizedScorer<'a> {
    vectors: &'a QuantizedVectors,
    encoding: ScalarEncoding,
    vector_bytes: usize,
    /// the quantized query, one value per byte
    query: Vec<u8>,
    params: CorrectionParams,
}

impl<'a> QuantizedScorer<'a> {
    /// ESQuantizedFlatVectorsScorer.getRandomVectorScorer for a float query
    /// of the field's dimensions: the query quantized with the encoding's
    /// query bits (7 for int7, 4 for int4) against the centroid.
    pub fn new(vectors: &'a QuantizedVectors, encoding: ScalarEncoding, query: &[f32]) -> Result<Self, String> {
        let dims = vectors.dims as usize;
        if query.len() != dims {
            return Err(format!("vector query dimension: {} differs from field dimension: {dims}", query.len()));
        }
        if vectors.similarity == COSINE {
            return Err("scoring quantized vectors under the COSINE similarity function is not supported".into());
        }
        if encoding == ScalarEncoding::PackedNibble && dims % 2 != 0 {
            return Err(format!("int4 vectors need an even number of dimensions, got {dims}"));
        }
        let (quantized, c) = quantize_query(vectors.similarity, query, encoding.bits(), &vectors.centroid);
        // LIMIT_SCALE: 1 / (2^bits - 1)
        let scale = 1f32 / ((1i32 << encoding.bits()) - 1) as f32;
        let params = CorrectionParams {
            similarity: vectors.similarity,
            dims: dims as i32,
            query: c,
            query_bit_scale: scale,
            index_bit_scale: scale,
            centroid_dp: vectors.centroid_dp,
            component_sum_as_int: true,
        };
        let vector_bytes = encoding.doc_packed_length(dims);
        Ok(QuantizedScorer { vectors, encoding, vector_bytes, query: quantized, params })
    }

    /// Int7uOSQVectorScorerSupplier / Int4VectorScorerSupplier's scorer,
    /// scoring from ordinal 0 until set_query_ordinal moves it.
    pub fn for_ordinals(vectors: &'a QuantizedVectors, encoding: ScalarEncoding) -> Self {
        let dims = vectors.dims as usize;
        let scale = 1f32 / ((1i32 << encoding.bits()) - 1) as f32;
        let zero = crate::osq_query::QueryCorrections {
            lower_interval: 0.0,
            upper_interval: 0.0,
            additional_correction: 0.0,
            quantized_component_sum: 0,
        };
        let params = CorrectionParams {
            similarity: vectors.similarity,
            dims: dims as i32,
            query: zero,
            query_bit_scale: scale,
            index_bit_scale: scale,
            centroid_dp: vectors.centroid_dp,
            component_sum_as_int: true,
        };
        let vector_bytes = encoding.doc_packed_length(dims);
        let mut scorer = QuantizedScorer { vectors, encoding, vector_bytes, query: Vec::new(), params };
        if !vectors.docs.is_empty() {
            scorer.set_query_ordinal(0);
        }
        scorer
    }

    /// setScoringOrdinal (createQueryContext): the ordinal's quantized
    /// vector and corrections become the query.
    pub fn set_query_ordinal(&mut self, ord: usize) {
        let record = self.vectors.record(self.encoding, ord);
        let packed = &record[..self.vector_bytes];
        self.query = match self.encoding {
            ScalarEncoding::SevenBit => packed.to_vec(),
            // unpackNibbles: the high nibbles, then the low ones
            ScalarEncoding::PackedNibble => {
                packed.iter().map(|&b| b >> 4).chain(packed.iter().map(|&b| b & 0x0F)).collect()
            }
        };
        let c = corrections(record, self.vector_bytes);
        self.params.query = crate::osq_query::QueryCorrections {
            lower_interval: c.lower_interval,
            upper_interval: c.upper_interval,
            additional_correction: c.additional_correction,
            quantized_component_sum: c.quantized_component_sum,
        };
    }

    fn record(&self, ord: usize) -> &[u8] {
        self.vectors.record(self.encoding, ord)
    }

    /// The integer dot product of the query and a quantized vector.
    fn raw(&self, record: &[u8]) -> i32 {
        let vector = &record[..self.vector_bytes];
        match self.encoding {
            ScalarEncoding::SevenBit => simdvec::dot_i7u(&self.query, vector),
            ScalarEncoding::PackedNibble => simdvec::dot_i4(&self.query, vector),
        }
    }

    /// score: the corrections in Java float arithmetic (applyCorrections,
    /// Int4Corrections)
    pub fn score(&self, ord: usize) -> f32 {
        let record = self.record(ord);
        let raw_score = self.raw(record) as f32;
        let doc = corrections(record, self.vector_bytes);
        let p = &self.params;
        let ax = doc.lower_interval;
        let lx = (doc.upper_interval - ax) * p.index_bit_scale;
        let ay = p.query.lower_interval;
        let ly = (p.query.upper_interval - ay) * p.query_bit_scale;
        let y1 = p.query.quantized_component_sum as f32;
        let x1 = doc.quantized_component_sum as f32;
        let score = ax * ay * p.dims as f32 + ay * lx * x1 + ax * ly * y1 + lx * ly * raw_score;
        let q_ac = p.query.additional_correction;
        match p.similarity {
            EUCLIDEAN => {
                let score = q_ac + doc.additional_correction - 2.0 * score;
                normalize_distance(max_f32(score, 0.0))
            }
            MAXIMUM_INNER_PRODUCT => scale_max_inner_product(score + (q_ac + doc.additional_correction - p.centroid_dp)),
            _ => {
                let score = score + (q_ac + doc.additional_correction - p.centroid_dp);
                normalize_to_unit_interval(core_codec_lucene::java_math::min_f32(1.0, max_f32(score, -1.0)))
            }
        }
    }

    /// bulkScore: the integer dot products, then the library's bulk
    /// corrections
    pub fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        let records: Vec<&[u8]> = ords.iter().map(|&o| self.record(o)).collect();
        let mut scores: Vec<f32> = records.iter().map(|r| self.raw(r) as f32).collect();
        simdvec::apply_corrections_bulk(&self.params, &records, self.vector_bytes, &mut scores);
        scores
    }
}

/// The ordinal suppliers' scorer as the graph builder drives it.
pub struct QuantizedGraphScorer<'a>(pub QuantizedScorer<'a>);

impl core_codec_lucene::hnsw_graph::GraphScorer for QuantizedGraphScorer<'_> {
    fn score(&mut self, node: i32) -> f32 {
        self.0.score(node as usize)
    }

    fn bulk_score(&mut self, nodes: &[i32], scores: &mut [f32]) -> f32 {
        if nodes.is_empty() {
            return f32::NEG_INFINITY;
        }
        let ords: Vec<usize> = nodes.iter().map(|&n| n as usize).collect();
        let mut max = f32::NEG_INFINITY;
        for (i, s) in self.0.bulk_score(&ords).into_iter().enumerate() {
            scores[i] = s;
            max = core_codec_lucene::hnsw_graph::java_max(max, s);
        }
        max
    }
}

impl core_codec_lucene::hnsw_graph::HnswScorer for QuantizedGraphScorer<'_> {
    fn set_scoring_ordinal(&mut self, node: i32) {
        self.0.set_query_ordinal(node as usize);
    }
}

impl core_codec_lucene::knn::OrdScorer for QuantizedScorer<'_> {
    fn max_ord(&self) -> usize {
        self.vectors.docs.len()
    }

    fn ord_to_doc(&self, ord: usize) -> i32 {
        self.vectors.docs[ord]
    }

    fn score(&self, ord: usize) -> f32 {
        QuantizedScorer::score(self, ord)
    }

    fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
        QuantizedScorer::bulk_score(self, ords)
    }
}

/// DenseVectorFieldMapper's similarity threshold for `knn.similarity`:
/// the score a document needs (VectorSimilarity.score), for the field's
/// similarity name and element type.
pub fn similarity_threshold(similarity: &str, element: &str, dims: usize, s: f32) -> f32 {
    match (similarity, element) {
        ("l2_norm", "bit") => (dims as f32 - s) / dims as f32,
        ("l2_norm", _) => 1.0 / (1.0 + s * s),
        ("cosine", _) => (1.0 + s) / 2.0,
        ("dot_product", "byte") => 0.5 + s / (dims as i32 * (1 << 15)) as f32,
        ("dot_product", _) => (1.0 + s) / 2.0,
        _ => scale_max_inner_product(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(encoding: u8, similarity: u8, dims: u32, rows: &[&[u8]]) -> FlatVectors {
        FlatVectors {
            encoding,
            similarity,
            dims,
            docs: (0..rows.len() as i32).collect(),
            data: rows.concat(),
        }
    }

    #[test]
    fn float_scores() {
        let le = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let (a, b) = (le(&[1.0, 2.0]), le(&[-3.0, 0.5]));
        let f = flat(ENCODING_FLOAT32, EUCLIDEAN, 2, &[&a, &b]);
        let s = VectorScorer::new(&f, "Lucene99FlatVectorsFormat", QueryVector::Float(vec![1.0, 1.0])).unwrap();
        assert_eq!(s.score(0), 1.0 / (1.0 + 1.0));
        assert_eq!(s.bulk_score(&[0, 1]), vec![s.score(0), s.score(1)]);
        let f = flat(ENCODING_FLOAT32, MAXIMUM_INNER_PRODUCT, 2, &[&a, &b]);
        let s = VectorScorer::new(&f, "Lucene99FlatVectorsFormat", QueryVector::Float(vec![1.0, 1.0])).unwrap();
        assert_eq!(s.score(0), 4.0);
        assert_eq!(s.score(1), 1.0 / 3.5);
    }

    #[test]
    fn quantized_scores_approach_the_float_ones() {
        use core_codec_lucene::scalar_quantized::{build_scalar_quantized, read_scalar_quantized, QuantizedField};
        let dims = 18usize;
        let docs: Vec<Vec<f32>> = (0..20).map(|d| (0..dims).map(|i| ((d * 7 + i * 3) % 11) as f32 / 5.0 - 1.0).collect()).collect();
        let rows: Vec<(i32, Vec<u8>)> = docs.iter().enumerate().map(|(d, v)| (d as i32, v.iter().flat_map(|x| x.to_le_bytes()).collect())).collect();
        let query: Vec<f32> = (0..dims).map(|i| (i % 5) as f32 / 4.0 - 0.5).collect();
        let id = [1u8; 16];
        for (encoding, tolerance) in [(ScalarEncoding::SevenBit, 0.02f32), (ScalarEncoding::PackedNibble, 0.15)] {
            let field = QuantizedField { number: 0, similarity: EUCLIDEAN, dims: dims as u32, vectors: &rows, centroid: None };
            let (vemq, veq) = build_scalar_quantized(&id, "s", &[field], encoding, 20).unwrap();
            let read = read_scalar_quantized(&vemq, &veq, &id, "s").unwrap();
            let scorer = QuantizedScorer::new(&read[&0], encoding, &query).unwrap();
            let ords: Vec<usize> = (0..20).collect();
            let bulk = scorer.bulk_score(&ords);
            for (d, v) in docs.iter().enumerate() {
                let dist: f32 = v.iter().zip(&query).map(|(a, b)| (a - b) * (a - b)).sum();
                let exact = 1.0 / (1.0 + dist);
                let single = scorer.score(d);
                assert!((single - exact).abs() <= tolerance * exact, "{encoding:?} doc {d}: {single} vs {exact}");
                assert!((bulk[d] - single).abs() <= 1e-3 * single, "{encoding:?} doc {d}: bulk {} vs {single}", bulk[d]);
            }
        }
        let field = QuantizedField { number: 0, similarity: EUCLIDEAN, dims: dims as u32, vectors: &rows, centroid: None };
        let (vemq, veq) = build_scalar_quantized(&id, "s", &[field], ScalarEncoding::SevenBit, 20).unwrap();
        let read = read_scalar_quantized(&vemq, &veq, &id, "s").unwrap();
        assert!(QuantizedScorer::new(&read[&0], ScalarEncoding::SevenBit, &query[..3]).is_err());
    }

    #[test]
    fn byte_and_bit_scores() {
        let f = flat(ENCODING_BYTE, 1, 2, &[&[1, 2]]);
        let s = VectorScorer::new(&f, "Lucene99FlatVectorsFormat", QueryVector::Byte(vec![3, 4])).unwrap();
        assert_eq!(s.score(0), 0.5 + 11.0 / 65536.0);
        let f = flat(ENCODING_BYTE, EUCLIDEAN, 1, &[&[0b1111_0000]]);
        let s = VectorScorer::new(&f, RAW_BIT_FORMAT, QueryVector::Byte(vec![0b1111_1111u8 as i8])).unwrap();
        assert_eq!(s.score(0), 0.5);
    }
}
