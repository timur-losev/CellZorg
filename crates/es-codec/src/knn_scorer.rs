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

use core_codec_lucene::java_math::max_f32;
use core_codec_lucene::vectors::{FlatVectors, ENCODING_BYTE, ENCODING_FLOAT32};

use crate::flat_vectors::RAW_BIT_FORMAT;
use crate::simdvec;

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
    fn byte_and_bit_scores() {
        let f = flat(ENCODING_BYTE, 1, 2, &[&[1, 2]]);
        let s = VectorScorer::new(&f, "Lucene99FlatVectorsFormat", QueryVector::Byte(vec![3, 4])).unwrap();
        assert_eq!(s.score(0), 0.5 + 11.0 / 65536.0);
        let f = flat(ENCODING_BYTE, EUCLIDEAN, 1, &[&[0b1111_0000]]);
        let s = VectorScorer::new(&f, RAW_BIT_FORMAT, QueryVector::Byte(vec![0b1111_1111u8 as i8])).unwrap();
        assert_eq!(s.score(0), 0.5);
    }
}
