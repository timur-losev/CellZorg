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

use crate::simdvec::{dot_f32, reduce_lanes, sqr_f32};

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
