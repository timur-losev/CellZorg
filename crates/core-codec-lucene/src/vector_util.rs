// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java21/org/apache/lucene/internal/vectorization/PanamaVectorUtilSupport.java
//     (dotProduct, dotProductBody, fma)
//   lucene/core/src/java/org/apache/lucene/util/Constants.java (HAS_FAST_VECTOR_FMA,
//     HAS_FAST_SCALAR_FMA)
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

/// FLOAT_SPECIES.length() on the reproduced host (256-bit vectors).
const LANES: usize = 8;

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
    fn long_arrays_take_the_vector_body() {
        let a: Vec<f32> = (0..40).map(|i| i as f32 * 0.5).collect();
        let exact: f64 = a.iter().map(|&x| (x as f64) * (x as f64)).sum();
        assert!((dot_product(&a, &a) as f64 - exact).abs() < 1e-3);
    }
}
