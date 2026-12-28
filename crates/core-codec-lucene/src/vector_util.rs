// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java21/org/apache/lucene/internal/vectorization/PanamaVectorUtilSupport.java
//     (dotProduct, dotProductBody, squareDistance, squareDistanceBody, cosine, cosineBody, fma,
//     and the byte dotProduct, squareDistance and cosine)
//   lucene/core/src/java/org/apache/lucene/util/Constants.java (HAS_FAST_VECTOR_FMA,
//     HAS_FAST_SCALAR_FMA)
//   lucene/core/src/java/org/apache/lucene/util/VectorUtil.java (dotProductScore,
//     scaleMaxInnerProductScore, normalizeToUnitInterval, normalizeDistanceToUnitInterval,
//     xorBitCount)
//   lucene/core/src/java/org/apache/lucene/index/VectorSimilarityFunction.java (compare)
//
// VectorUtil.dotProduct over floats as Lucene computes it on the JVM
// Elasticsearch runs (the incubator vector module is enabled): its result
// lands in index files (the centroid's dot product of a quantized field),
// so the summation order is part of the contract.
//
// The order depends on the host: the preferred vector width and whether
// Lucene uses fused multiply-adds. This reproduces an x86-64 host with AVX2
// and FMA and without AVX-512 (8 float lanes; Intel, so HAS_FAST_VECTOR_FMA
// and HAS_FAST_SCALAR_FMA hold): arrays longer than 16 floats run four
// 8-lane FMA accumulators over the vector-aligned prefix, which are added
// pairwise and reduced, then a scalar FMA tail; shorter arrays are a
// scalar FMA loop. Lane reduction adds the lanes in order.
//
// At search time, on a node whose JIT compiled the kernels, the lanes
// reduce as the C2-compiled reduceLanes(ADD) does (the upper half added to
// the lower, then the upper pair of the four sums to the lower, then the
// last two; black-box probes of the bundled JDK): `Reduction::Compiled`.
// VectorSimilarityFunction.compare scores one vector against another this
// way (DenseVectorQuery's raw scorers, the doc values of unindexed
// vectors). Byte kernels sum exact integers, so no order shows.

/// FLOAT_SPECIES.length() on the reproduced host (256-bit vectors).
const LANES: usize = 8;

/// How FloatVector.reduceLanes(ADD) adds the eight lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    /// in lane order
    InOrder,
    /// as C2-compiled code: halves, then quarters, then the last pair
    Compiled,
}

fn reduce_lanes(v: [f32; LANES], reduction: Reduction) -> f32 {
    match reduction {
        Reduction::InOrder => v[1..].iter().fold(v[0], |acc, x| acc + x),
        Reduction::Compiled => {
            let quads = [v[0] + v[4], v[1] + v[5], v[2] + v[6], v[3] + v[7]];
            (quads[0] + quads[2]) + (quads[1] + quads[3])
        }
    }
}

fn add_lanes(a: [f32; LANES], b: [f32; LANES]) -> [f32; LANES] {
    std::array::from_fn(|l| a[l] + b[l])
}

/// PanamaVectorUtilSupport.dotProduct with the given lane reduction.
pub fn dot_product_with(a: &[f32], b: &[f32], reduction: Reduction) -> f32 {
    four_accumulators(a, b, reduction, |x, y, acc| x.mul_add(y, acc))
}

/// PanamaVectorUtilSupport.squareDistance with the given lane reduction.
pub fn square_distance_with(a: &[f32], b: &[f32], reduction: Reduction) -> f32 {
    four_accumulators(a, b, reduction, |x, y, acc| {
        let d = x - y;
        d.mul_add(d, acc)
    })
}

/// The shape dotProduct and squareDistance share: four 8-lane
/// accumulators over 32-float steps, one over the 8-float steps left of
/// the vector-aligned prefix, (acc1 + acc2) + (acc3 + acc4) reduced, then
/// a scalar tail; arrays of at most 16 floats are a scalar loop.
fn four_accumulators(a: &[f32], b: &[f32], reduction: Reduction, step: impl Fn(f32, f32, f32) -> f32) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let mut i = 0;
    let mut res = 0f32;
    if a.len() > 2 * LANES {
        let limit = a.len() / LANES * LANES;
        let mut acc = [[0f32; LANES]; 4];
        let lanes = |acc: &mut [f32; LANES], at: usize| {
            for l in 0..LANES {
                acc[l] = step(a[at + l], b[at + l], acc[l]);
            }
        };
        let unrolled_limit = limit as isize - 3 * LANES as isize;
        while (i as isize) < unrolled_limit {
            for (n, a) in acc.iter_mut().enumerate() {
                lanes(a, i + n * LANES);
            }
            i += 4 * LANES;
        }
        while i < limit {
            lanes(&mut acc[0], i);
            i += LANES;
        }
        res += reduce_lanes(add_lanes(add_lanes(acc[0], acc[1]), add_lanes(acc[2], acc[3])), reduction);
    }
    while i < a.len() {
        res = step(a[i], b[i], res);
        i += 1;
    }
    res
}

/// PanamaVectorUtilSupport.cosine(float[], float[]) with the given lane
/// reduction: two accumulators for each of the three sums over 16-float
/// steps, then a scalar tail.
pub fn cosine_with(a: &[f32], b: &[f32], reduction: Reduction) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let mut i = 0;
    let (mut sum, mut norm1, mut norm2) = (0f32, 0f32, 0f32);
    if a.len() > 2 * LANES {
        let limit = a.len() / LANES * LANES;
        let mut acc = [[[0f32; LANES]; 2]; 3];
        let lanes = |acc: &mut [[[f32; LANES]; 2]; 3], k: usize, at: usize| {
            for l in 0..LANES {
                let (x, y) = (a[at + l], b[at + l]);
                acc[0][k][l] = x.mul_add(y, acc[0][k][l]);
                acc[1][k][l] = x.mul_add(x, acc[1][k][l]);
                acc[2][k][l] = y.mul_add(y, acc[2][k][l]);
            }
        };
        let unrolled_limit = limit as isize - LANES as isize;
        while (i as isize) < unrolled_limit {
            lanes(&mut acc, 0, i);
            lanes(&mut acc, 1, i + LANES);
            i += 2 * LANES;
        }
        while i < limit {
            lanes(&mut acc, 0, i);
            i += LANES;
        }
        sum += reduce_lanes(add_lanes(acc[0][0], acc[0][1]), reduction);
        norm1 += reduce_lanes(add_lanes(acc[1][0], acc[1][1]), reduction);
        norm2 += reduce_lanes(add_lanes(acc[2][0], acc[2][1]), reduction);
    }
    while i < a.len() {
        sum = a[i].mul_add(b[i], sum);
        norm1 = a[i].mul_add(a[i], norm1);
        norm2 = b[i].mul_add(b[i], norm2);
        i += 1;
    }
    (sum as f64 / (norm1 as f64 * norm2 as f64).sqrt()) as f32
}

/// VectorUtil.dotProduct(byte[], byte[]): an exact integer sum.
pub fn dot_product_bytes(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    a.iter().zip(b).map(|(&x, &y)| x as i32 * y as i32).sum()
}

/// VectorUtil.squareDistance(byte[], byte[]): an exact integer sum.
pub fn square_distance_bytes(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    a.iter().zip(b).map(|(&x, &y)| (x as i32 - y as i32) * (x as i32 - y as i32)).sum()
}

/// VectorUtil.cosine(byte[], byte[]): exact integer sums, divided in
/// double.
pub fn cosine_bytes(a: &[i8], b: &[i8]) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let sum = dot_product_bytes(a, b);
    let norm1 = dot_product_bytes(a, a);
    let norm2 = dot_product_bytes(b, b);
    (sum as f64 / (norm1 as f64 * norm2 as f64).sqrt()) as f32
}

/// VectorUtil.xorBitCount: the bits set in a XOR b, over vectors of the
/// same length. JVM artifact: the int or long strides it reads with give
/// the same count.
pub fn xor_bit_count(a: &[i8], b: &[i8]) -> Result<i32, String> {
    if a.len() != b.len() {
        return Err(format!("vector dimensions differ: {}!={}", a.len(), b.len()));
    }
    Ok(a.iter().zip(b).map(|(&x, &y)| (x ^ y).count_ones() as i32).sum())
}

/// VectorUtil.normalizeToUnitInterval
pub fn normalize_to_unit_interval(value: f32) -> f32 {
    crate::java_math::max_f32((1.0 + value) / 2.0, 0.0)
}

/// VectorUtil.scaleMaxInnerProductScore
pub fn scale_max_inner_product_score(dot: f32) -> f32 {
    if dot < 0.0 {
        1.0 / (1.0 + -dot)
    } else {
        dot + 1.0
    }
}

/// VectorSimilarityFunction ordinals (FieldInfo's encoding).
pub const EUCLIDEAN: u8 = 0;
pub const DOT_PRODUCT: u8 = 1;
pub const COSINE: u8 = 2;
pub const MAXIMUM_INNER_PRODUCT: u8 = 3;

/// VectorSimilarityFunction.compare(float[], float[]) for the function of
/// this ordinal.
pub fn compare_floats(function: u8, a: &[f32], b: &[f32], reduction: Reduction) -> f32 {
    match function {
        EUCLIDEAN => 1.0 / (1.0 + square_distance_with(a, b, reduction)),
        DOT_PRODUCT => normalize_to_unit_interval(dot_product_with(a, b, reduction)),
        COSINE => normalize_to_unit_interval(cosine_with(a, b, reduction)),
        _ => scale_max_inner_product_score(dot_product_with(a, b, reduction)),
    }
}

/// VectorSimilarityFunction.compare(byte[], byte[]) for the function of
/// this ordinal.
pub fn compare_bytes(function: u8, a: &[i8], b: &[i8]) -> f32 {
    match function {
        EUCLIDEAN => 1.0 / (1.0 + square_distance_bytes(a, b) as f32),
        DOT_PRODUCT => {
            // dotProductScore: 2 * 2^14 (the largest product of two signed
            // bytes) times the length
            let denom = (a.len() as i32 * (1 << 15)) as f32;
            0.5 + dot_product_bytes(a, b) as f32 / denom
        }
        COSINE => (1.0 + cosine_bytes(a, b)) / 2.0,
        _ => scale_max_inner_product_score(dot_product_bytes(a, b) as f32),
    }
}

/// VectorUtil.dotProduct(float[], float[])
pub fn dot_product(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let mut i = 0;
    let mut res = 0f32;
    // if the array size is large (> 2x platform vector size), it is worth
    // the overhead to vectorize
    if a.len() > 2 * LANES {
        i += a.len() / LANES * LANES; // loopBound
        res += dot_product_body(a, b, i);
    }
    // scalar tail
    while i < a.len() {
        res = a[i].mul_add(b[i], res);
        i += 1;
    }
    res
}

fn dot_product_body(a: &[f32], b: &[f32], limit: usize) -> f32 {
    let fma = |acc: &mut [f32; LANES], at: usize| {
        for l in 0..LANES {
            acc[l] = a[at + l].mul_add(b[at + l], acc[l]);
        }
    };
    let mut acc1 = [0f32; LANES];
    let mut acc2 = [0f32; LANES];
    let mut acc3 = [0f32; LANES];
    let mut acc4 = [0f32; LANES];
    let mut i = 0;
    // the loop is unrolled 4x (4 accumulators)
    let unrolled_limit = limit as isize - 3 * LANES as isize;
    while (i as isize) < unrolled_limit {
        fma(&mut acc1, i);
        fma(&mut acc2, i + LANES);
        fma(&mut acc3, i + 2 * LANES);
        fma(&mut acc4, i + 3 * LANES);
        i += 4 * LANES;
    }
    // vector tail
    while i < limit {
        fma(&mut acc1, i);
        i += LANES;
    }
    // reduce: (acc1 + acc2) + (acc3 + acc4), lane by lane, then the lanes
    let mut sum = 0f32;
    for l in 0..LANES {
        let lane = (acc1[l] + acc2[l]) + (acc3[l] + acc4[l]);
        sum = if l == 0 { lane } else { sum + lane };
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_arrays_are_a_scalar_fma_loop() {
        let a = [1.5f32, -2.25, 3.0];
        let expected = 3.0f32.mul_add(3.0, (-2.25f32).mul_add(-2.25, 1.5f32.mul_add(1.5, 0.0)));
        assert_eq!(dot_product(&a, &a), expected);
    }

    #[test]
    fn compiled_reduction_pairs_the_halves() {
        let a: Vec<f32> = (0..24).map(|i| 1.0 + i as f32 * 1e-7).collect();
        let ones = vec![1f32; 24];
        let in_order = dot_product_with(&a, &ones, Reduction::InOrder);
        assert_eq!(in_order, dot_product(&a, &ones));
        let compiled = dot_product_with(&a, &ones, Reduction::Compiled);
        assert!((compiled - in_order).abs() < 1e-4);
        assert_eq!(compare_floats(EUCLIDEAN, &a, &a, Reduction::Compiled), 1.0);
        assert_eq!(compare_bytes(DOT_PRODUCT, &[1, 2], &[3, 4]), 0.5 + 11.0 / 65536.0);
        assert_eq!(compare_bytes(COSINE, &[1, 0], &[1, 0]), 1.0);
    }

    #[test]
    fn long_arrays_take_the_vector_body() {
        let a: Vec<f32> = (0..40).map(|i| i as f32 * 0.5).collect();
        let exact: f64 = a.iter().map(|&x| (x as f64) * (x as f64)).sum();
        assert!((dot_product(&a, &a) as f64 - exact).abs() < 1e-3);
    }
}
