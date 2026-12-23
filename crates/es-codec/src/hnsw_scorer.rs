// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/PanamaFlatVectorScorer.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/PanamaESVectorUtilSupport.java
//     (dotProductBulk and squareDistanceBulk over floats, fma)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/Native22ESVectorUtilSupport.java
//     (dotProduct, squareDistance)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/Native22VectorScorerFactory.java
//     (newFlatVectorsScorer)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorScorer.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93FlatBitVectorScorer.java
//     (HammingScorerSupplier)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/ESVectorUtil.java (hammingScore)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/Native22VectorScorerFactory.java
//     (getFloat32VectorScorerSupplier, getInt8VectorScorerSupplier)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Float32VectorScorerSupplier.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/Int8VectorScorerSupplier.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/BFloat16VectorScorerSupplier.java
//   libs/simdvec/native/src/vec/c/amd64/vec_bf16_1.cpp (bf16_inner, bf16_bulk_inner)
//   libs/simdvec/native/src/vec/headers/vec_common.h (dot_scalar, sqr_scalar of bfloat16)
//   server/src/main/java/org/elasticsearch/index/store/FsDirectoryFactory.java (HybridDirectory:
//     the merged .vec opened through mmap)
//
// The scores an HNSW graph is built with when a segment is flushed. The
// flat vectors writer hands the graph builder its buffered vectors, which
// are not an index slice, so ES93GenericFlatVectorScorer falls back to the
// factory's flat scorer: PanamaFlatVectorScorer under the native
// vectorization provider. A single comparison goes through ESVectorUtil to
// the native library's one-vector kernels (simdvec); a bulk comparison
// scores four vectors at a time with the Java vector API (one 8-lane
// fused multiply-add accumulator per vector, a masked last step, each
// accumulator reduced as compiled code reduces it) and the rest one by
// one, then corrects each score into the similarity. Cosine over floats is
// Lucene's default scorer (VectorSimilarityFunction.compare, scored one by
// one). Byte vectors compare by exact integer sums, so every path gives
// Lucene's byte similarities. Bit vectors (the bit flat format) score by
// their Hamming similarity, one by one.
//
// A merge builds its graph over the vectors the merge has just written,
// which the HNSW writer reads back: an index slice, so
// ES93GenericFlatVectorScorer takes the native factory's ordinal
// suppliers. A single comparison is the native one-vector kernel, a bulk
// comparison the native sparse bulk kernel (vec_dotf32_bulk_sparse and
// its siblings, their own summation), both corrected as the supplier
// corrects them; cosine over floats scores as the dot product. Byte
// vectors' integer sums are exact on every path, their cosine is not.
// bfloat16 vectors take the factory's BFloat16VectorScorerSupplier, whose
// kernels (vec_dotDbf16Qbf16 and its siblings) widen each value to a float
// and then do the float kernels' arithmetic in the same order, so the
// widened vectors score as float vectors.
// HybridDirectory opens the merged .vec through mmap, whose slices the
// bulk kernel reads in place (a direct-I/O merge on a host that supports
// it falls back to one-vector scores; the reference host has none).
//
// The graph's shape follows every score's last bit. The vector API's
// reduction is the compiled one: a node whose JIT has not yet compiled the
// bulk kernel adds the lanes in order, so the first graphs a freshly
// started node builds can differ.

use core_codec_lucene::hnsw_graph::{java_max, GraphScorer, HnswScorer};
use core_codec_lucene::vector_util::{
    compare_bytes, compare_floats, normalize_to_unit_interval, scale_max_inner_product_score, Reduction, COSINE,
    DOT_PRODUCT, EUCLIDEAN,
};
use core_codec_lucene::vectors::ENCODING_FLOAT32;

use crate::simdvec::{cos_i8, cos_i8_bulk, dot_f32, dot_f32_bulk, dot_i8, reduce_lanes, sqr_f32, sqr_f32_bulk, sqr_i8};
use core_codec_lucene::vector_util::MAXIMUM_INNER_PRODUCT;

/// PanamaFlatVectorScorer.BULK_SIZE
const BULK_SIZE: usize = 4;
/// FLOAT_SPECIES.length() on an AVX2 host
const LANES: usize = 8;

/// The vectors a flush builds a field's graph over, by ordinal.
enum Vectors {
    Floats(Vec<Vec<f32>>),
    Bytes(Vec<Vec<i8>>),
    Bits(Vec<Vec<u8>>),
}

/// FloatScoringSupplier / ByteScoringSupplier's updateable scorer: the
/// scoring ordinal's vector against the others.
pub struct FlushGraphScorer {
    function: u8,
    vectors: Vectors,
    target: usize,
}

impl FlushGraphScorer {
    /// The scorer over a field's buffered vectors (their on-disk bytes, in
    /// ordinal order) of the given encoding and similarity ordinal.
    pub fn new(encoding: u8, function: u8, vectors: &[(i32, Vec<u8>)]) -> Self {
        let vectors = if encoding == ENCODING_FLOAT32 {
            Vectors::Floats(
                vectors
                    .iter()
                    .map(|(_, b)| b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
                    .collect(),
            )
        } else {
            Vectors::Bytes(vectors.iter().map(|(_, b)| b.iter().map(|&x| x as i8).collect()).collect())
        };
        FlushGraphScorer { function, vectors, target: 0 }
    }

    /// ES93FlatBitVectorScorer's supplier over a bit field's buffered
    /// vectors (packed bits, in ordinal order)
    pub fn hamming(vectors: &[(i32, Vec<u8>)]) -> Self {
        FlushGraphScorer {
            function: EUCLIDEAN,
            vectors: Vectors::Bits(vectors.iter().map(|(_, b)| b.clone()).collect()),
            target: 0,
        }
    }

    /// correction: the raw comparison as the similarity
    fn correction(&self, raw: f32) -> f32 {
        match self.function {
            EUCLIDEAN => 1.0 / (1.0 + raw),
            DOT_PRODUCT => normalize_to_unit_interval(raw),
            _ => scale_max_inner_product_score(raw),
        }
    }

    /// ESVectorUtil.dotProduct / squareDistance: the native one-vector
    /// kernel
    fn single(&self, a: &[f32], b: &[f32]) -> f32 {
        if self.function == EUCLIDEAN {
            sqr_f32(a, b)
        } else {
            dot_f32(a, b)
        }
    }
}

/// ESVectorUtil.hammingScore: the share of equal bits (exact integers
/// divided as floats)
fn hamming_score(a: &[u8], b: &[u8]) -> f32 {
    let bits = (a.len() * 8) as i32;
    let xor: i32 = a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones() as i32).sum();
    (bits - xor) as f32 / bits as f32
}

/// PanamaESVectorUtilSupport.dotProductBulk / squareDistanceBulk for one
/// of the four vectors (each has its own accumulator): 8-lane fused
/// multiply-adds over the aligned part, a masked step over the rest (the
/// masked-off lanes load zeros), the lanes reduced.
fn panama_bulk_one(query: &[f32], v: &[f32], square: bool) -> f32 {
    let bound = query.len() / LANES * LANES;
    let mut acc = [0f32; LANES];
    let step = |acc: &mut [f32; LANES], q: [f32; LANES], d: [f32; LANES]| {
        for l in 0..LANES {
            acc[l] = if square {
                let diff = q[l] - d[l];
                diff.mul_add(diff, acc[l])
            } else {
                q[l].mul_add(d[l], acc[l])
            };
        }
    };
    let mut i = 0;
    while i < bound {
        step(&mut acc, std::array::from_fn(|l| query[i + l]), std::array::from_fn(|l| v[i + l]));
        i += LANES;
    }
    if bound != query.len() {
        let q = std::array::from_fn(|l| if i + l < query.len() { query[i + l] } else { 0.0 });
        let d = std::array::from_fn(|l| if i + l < query.len() { v[i + l] } else { 0.0 });
        step(&mut acc, q, d);
    }
    reduce_lanes(&acc)
}

impl GraphScorer for FlushGraphScorer {
    fn score(&mut self, node: i32) -> f32 {
        match &self.vectors {
            Vectors::Bytes(v) => compare_bytes(self.function, &v[self.target], &v[node as usize]),
            Vectors::Bits(v) => hamming_score(&v[node as usize], &v[self.target]),
            Vectors::Floats(v) => {
                if self.function == COSINE {
                    return compare_floats(COSINE, &v[self.target], &v[node as usize], Reduction::Compiled);
                }
                self.correction(self.single(&v[self.target], &v[node as usize]))
            }
        }
    }

    /// AbstractPanamaScorer.bulkScore: batches of four, the rest one by
    /// one (the vector first, then the query), every score corrected; the
    /// best of them
    fn bulk_score(&mut self, nodes: &[i32], scores: &mut [f32]) -> f32 {
        let floats = match &self.vectors {
            Vectors::Floats(v) if self.function != COSINE => v,
            _ => {
                // RandomVectorScorer's default: one by one
                let mut max = f32::NEG_INFINITY;
                for (i, &n) in nodes.iter().enumerate() {
                    scores[i] = self.score(n);
                    max = java_max(max, scores[i]);
                }
                return max;
            }
        };
        let query = &floats[self.target];
        let square = self.function == EUCLIDEAN;
        let mut n = 0;
        while n + BULK_SIZE <= nodes.len() {
            for k in 0..BULK_SIZE {
                scores[n + k] = panama_bulk_one(query, &floats[nodes[n + k] as usize], square);
            }
            n += BULK_SIZE;
        }
        while n < nodes.len() {
            scores[n] = self.single(&floats[nodes[n] as usize], query);
            n += 1;
        }
        let mut max = f32::NEG_INFINITY;
        for s in scores[..nodes.len()].iter_mut() {
            *s = self.correction(*s);
            max = java_max(max, *s);
        }
        max
    }
}

impl HnswScorer for FlushGraphScorer {
    fn set_scoring_ordinal(&mut self, node: i32) {
        self.target = node as usize;
    }
}

/// The scorer a merge hands the graph builder over the merged segment's
/// vectors of the generic flat format (Float32VectorScorerSupplier and
/// Int8VectorScorerSupplier of the native factory; bit vectors:
/// ES93FlatBitVectorScorer's HammingScorerSupplier).
pub struct MergeGraphScorer {
    function: u8,
    dims: usize,
    vectors: Vectors,
    target: usize,
}

impl MergeGraphScorer {
    /// The scorer over a merged field's vectors (their on-disk bytes, in
    /// ordinal order) of the given encoding and similarity ordinal.
    pub fn new(encoding: u8, function: u8, dims: usize, vectors: &[(i32, Vec<u8>)]) -> Self {
        let FlushGraphScorer { vectors, .. } = FlushGraphScorer::new(encoding, function, vectors);
        MergeGraphScorer { function, dims, vectors, target: 0 }
    }

    /// HammingScorerSupplier over a merged bit field's vectors
    pub fn hamming(vectors: &[(i32, Vec<u8>)]) -> Self {
        let FlushGraphScorer { vectors, .. } = FlushGraphScorer::hamming(vectors);
        MergeGraphScorer { function: EUCLIDEAN, dims: 0, vectors, target: 0 }
    }

    /// The float suppliers' corrections (EuclideanSupplier,
    /// DotProductSupplier for the dot product and cosine,
    /// MaxInnerProductSupplier)
    fn float_score(&self, raw: f32) -> f32 {
        match self.function {
            EUCLIDEAN => 1.0 / (1.0 + raw),
            MAXIMUM_INNER_PRODUCT => scale_max_inner_product_score(raw),
            _ => normalize_to_unit_interval(raw),
        }
    }

    /// The byte suppliers' corrections (CosineSupplier: unclamped;
    /// DotProductSupplier: scaled by dims * 2^15)
    fn byte_score(&self, raw: f32) -> f32 {
        match self.function {
            EUCLIDEAN => 1.0 / (1.0 + raw),
            MAXIMUM_INNER_PRODUCT => scale_max_inner_product_score(raw),
            COSINE => (1.0 + raw) / 2.0,
            _ => 0.5 + raw / (self.dims as i32 * (1 << 15)) as f32,
        }
    }

    fn byte_single(&self, a: &[i8], b: &[i8]) -> f32 {
        match self.function {
            EUCLIDEAN => sqr_i8(a, b),
            COSINE => cos_i8(a, b),
            _ => dot_i8(a, b),
        }
    }
}

impl GraphScorer for MergeGraphScorer {
    /// scoreFromOrds: the native one-vector kernel
    fn score(&mut self, node: i32) -> f32 {
        match &self.vectors {
            Vectors::Floats(v) => {
                let (a, b) = (&v[self.target], &v[node as usize]);
                let raw = if self.function == EUCLIDEAN { sqr_f32(a, b) } else { dot_f32(a, b) };
                self.float_score(raw)
            }
            Vectors::Bytes(v) => self.byte_score(self.byte_single(&v[self.target], &v[node as usize])),
            Vectors::Bits(v) => hamming_score(&v[node as usize], &v[self.target]),
        }
    }

    /// bulkScoreFromOrds: the native sparse bulk kernel, each result
    /// corrected; the best of them (bit vectors: one by one)
    fn bulk_score(&mut self, nodes: &[i32], scores: &mut [f32]) -> f32 {
        if nodes.is_empty() {
            return f32::NEG_INFINITY;
        }
        let raw: Vec<f32> = match &self.vectors {
            Vectors::Floats(v) => {
                let refs: Vec<&[f32]> = nodes.iter().map(|&n| v[n as usize].as_slice()).collect();
                let query = &v[self.target];
                let raw = if self.function == EUCLIDEAN { sqr_f32_bulk(&refs, query) } else { dot_f32_bulk(&refs, query) };
                raw.into_iter().map(|r| self.float_score(r)).collect()
            }
            Vectors::Bytes(v) if self.function == COSINE => {
                let refs: Vec<&[i8]> = nodes.iter().map(|&n| v[n as usize].as_slice()).collect();
                cos_i8_bulk(&refs, &v[self.target]).into_iter().map(|r| self.byte_score(r)).collect()
            }
            // exact integer sums: the bulk kernels' values are the single ones'
            Vectors::Bytes(v) => {
                nodes.iter().map(|&n| self.byte_score(self.byte_single(&v[n as usize], &v[self.target]))).collect()
            }
            Vectors::Bits(_) => nodes.iter().map(|&n| self.score(n)).collect(),
        };
        let mut max = f32::NEG_INFINITY;
        for (i, r) in raw.into_iter().enumerate() {
            scores[i] = r;
            max = java_max(max, r);
        }
        max
    }
}

impl HnswScorer for MergeGraphScorer {
    fn set_scoring_ordinal(&mut self, node: i32) {
        self.target = node as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamming_scores_the_share_of_equal_bits() {
        let vectors = vec![(0, vec![0xffu8, 0x00]), (1, vec![0x0fu8, 0x00]), (2, vec![0x00u8, 0xff])];
        let mut s = FlushGraphScorer::hamming(&vectors);
        s.set_scoring_ordinal(0);
        assert_eq!(s.score(0), 1.0);
        assert_eq!(s.score(1), 0.75);
        assert_eq!(s.score(2), 0.0);
        let mut scores = [0f32; 2];
        assert_eq!(s.bulk_score(&[1, 2], &mut scores), 0.75);
        assert_eq!(scores, [0.75, 0.0]);
    }

    #[test]
    fn bulk_and_single_agree_on_exact_values() {
        let to_bytes = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let vectors: Vec<(i32, Vec<u8>)> =
            (0..6).map(|i| (i, to_bytes(&(0..11).map(|d| (i * 11 + d) as f32 * 0.5).collect::<Vec<_>>()))).collect();
        for function in [EUCLIDEAN, DOT_PRODUCT, COSINE, 3] {
            let mut s = FlushGraphScorer::new(ENCODING_FLOAT32, function, &vectors);
            s.set_scoring_ordinal(0);
            let nodes = [1, 2, 3, 4, 5];
            let mut scores = [0f32; 5];
            let max = s.bulk_score(&nodes, &mut scores);
            for (i, &n) in nodes.iter().enumerate() {
                // small integers and halves: every summation order is exact
                assert_eq!(scores[i], s.score(n), "function {function} node {n}");
            }
            assert_eq!(max, scores.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
        }
    }

    #[test]
    fn the_masked_tail_reduces_like_the_lanes() {
        // 9 dims: one full step and a masked one holding a single lane
        let q: Vec<f32> = (0..9).map(|i| 1.0 + i as f32 * 1e-3).collect();
        let v: Vec<f32> = (0..9).map(|i| 2.0 - i as f32 * 1e-3).collect();
        let mut acc = [0f32; LANES];
        for l in 0..LANES {
            acc[l] = q[l].mul_add(v[l], acc[l]);
        }
        acc[0] = q[8].mul_add(v[8], acc[0]);
        assert_eq!(panama_bulk_one(&q, &v, false), reduce_lanes(&acc));
    }
}
