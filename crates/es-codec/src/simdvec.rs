// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/simdvec/native/src/vec/:
//   c/amd64/vec_f32_1.cpp (vec_dotf32, vec_sqrf32, call_f32_bulk and their
//     bulk entry points)
//   c/amd64/vec_i8_1.cpp (vec_doti8, vec_sqri8, vec_cosi8, cosi8_inner_bulk)
//   headers/amd64/amd64_vec_common.h (mm256_reduce_ps)
//   headers/vec_common.h (tree_reduce, dot_scalar, sqr_scalar)
//   c/amd64/vec_i7_1.cpp (vec_doti7u and its bulk entry points)
//   c/amd64/vec_i4_1.cpp (vec_doti4 and its bulk entry points)
//   c/amd64/score_1.cpp (apply_base_corrections, bbq_load_corrections_8,
//     bbq_apply_corrections_{euclidean,maximum_inner_product,dot_product}_bulk)
//   headers/score_common.h (bbq_read_corrections, apply_base_corrections_common,
//     euclidean_correction, maximum_inner_product_correction, dot_product_correction)
//
// The distance kernels of Elasticsearch's native vector library, which
// scores vectors read from index files at search time. Their summation
// order is part of the contract: it sets the last bits of every `_score`.
// This reproduces the library's first tier for x86-64 (AVX2 with FMA; the
// tier an AVX2 host without AVX-512 loads), lane by lane: 8-float
// registers, fused multiply-adds where the library uses them, its
// horizontal reduction, and unfused scalar tails. The library is built
// with clang at -O3 without fast-math, whose default contracts a multiply
// and an add only within one expression: the tails' `res += f(a, b)`,
// the product formed in a helper, stays a rounded product and a rounded
// sum, while a one-expression sum of products is fused (the quantized
// corrections below).
//
// The one-vector and bulk entry points sum differently. A single float
// comparison runs four 8-lane accumulators over 32-float steps and adds
// the rest one by one; the bulk kernel compares four vectors at a time,
// each with one 8-lane accumulator over 8-float steps, and hands the
// vectors left over (count mod 4) to the one-vector kernel. So a score
// depends on how its vector was batched. Byte comparisons are exact
// integer sums, apart from cosine, whose bulk kernel finishes pairs of
// vectors in float where the one-vector kernel uses double.
//
// Quantized (int7 and packed int4) vectors compare by exact integer dot
// products. Their scores then take corrections: the one-vector path does it
// in Java (es-codec knn_scorer), the bulk path in the library, eight
// vectors at a time in 256-bit registers and the rest one by one. The
// eight-wide euclidean and maximum inner product corrections invert with
// RCPPS, the CPU's approximate reciprocal, whose bits differ between CPU
// makers: it is computed here with the same instruction, so a score is the
// one the reference node computes on this machine (other architectures
// divide exactly; DIVERGENCES D-0025).

use crate::osq_query::QueryCorrections;

/// Floats per 256-bit register.
const LANES: usize = 8;

type Reg = [f32; LANES];

/// _mm256_fmadd_ps(a, b, acc), element by element.
fn fmadd(a: &[f32], b: &[f32], acc: &mut Reg) {
    for l in 0..LANES {
        acc[l] = a[l].mul_add(b[l], acc[l]);
    }
}

/// sqrf32_vector: the difference, then a fused multiply-add of it with
/// itself.
fn fmadd_sqr(a: &[f32], b: &[f32], acc: &mut Reg) {
    for l in 0..LANES {
        let diff = a[l] - b[l];
        acc[l] = diff.mul_add(diff, acc[l]);
    }
}

fn add(a: &Reg, b: &Reg) -> Reg {
    std::array::from_fn(|l| a[l] + b[l])
}

/// mm256_reduce_ps<_mm_add_ps>: the high half onto the low half, then
/// lanes 2,3 onto 0,1, then lane 1 onto lane 0. (The same order as the
/// JIT-compiled FloatVector.reduceLanes(ADD) of 8 lanes.)
pub(crate) fn reduce_lanes(v: &Reg) -> f32 {
    let op128: [f32; 4] = std::array::from_fn(|l| v[l] + v[l + 4]);
    let op64_0 = op128[2] + op128[0];
    let op64_1 = op128[3] + op128[1];
    op64_0 + op64_1
}

/// The one-vector float kernel: four accumulators over 32-float steps,
/// tree-reduced ((s0 + s1) + (s2 + s3)), then the scalar tail.
fn single_f32(a: &[f32], b: &[f32], inner: fn(&[f32], &[f32], &mut Reg), scalar: fn(f32, f32) -> f32) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    const BATCHES: usize = 4;
    let stride = LANES * BATCHES;
    let mut sums = [[0f32; LANES]; BATCHES];
    let mut i = 0;
    while i < (a.len() & !(stride - 1)) {
        for (n, sum) in sums.iter_mut().enumerate() {
            let at = i + n * LANES;
            inner(&a[at..at + LANES], &b[at..at + LANES], sum);
        }
        i += stride;
    }
    let total = add(&add(&sums[0], &sums[1]), &add(&sums[2], &sums[3]));
    let mut result = reduce_lanes(&total);
    while i < a.len() {
        result += scalar(a[i], b[i]);
        i += 1;
    }
    result
}

/// One vector of a full bulk batch: one accumulator over 8-float steps,
/// reduced, then the scalar tail.
fn batched_f32(a: &[f32], b: &[f32], inner: fn(&[f32], &[f32], &mut Reg), scalar: fn(f32, f32) -> f32) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let mut sum = [0f32; LANES];
    let mut i = 0;
    while i < (a.len() & !(LANES - 1)) {
        inner(&a[i..i + LANES], &b[i..i + LANES], &mut sum);
        i += LANES;
    }
    let mut result = reduce_lanes(&sum);
    while i < a.len() {
        result += scalar(a[i], b[i]);
        i += 1;
    }
    result
}

/// call_f32_bulk: batches of four vectors, the rest one by one.
fn bulk_f32(
    vectors: &[&[f32]],
    query: &[f32],
    inner: fn(&[f32], &[f32], &mut Reg),
    scalar: fn(f32, f32) -> f32,
    tail: fn(&[f32], &[f32]) -> f32,
) -> Vec<f32> {
    const BATCHES: usize = 4;
    let full = vectors.len() / BATCHES * BATCHES;
    let mut out = Vec::with_capacity(vectors.len());
    for v in &vectors[..full] {
        out.push(batched_f32(v, query, inner, scalar));
    }
    for v in &vectors[full..] {
        out.push(tail(v, query));
    }
    out
}

fn dot_scalar(a: f32, b: f32) -> f32 {
    a * b
}

fn sqr_scalar(a: f32, b: f32) -> f32 {
    let d = a - b;
    d * d
}

/// vec_dotf32: the dot product of two float vectors.
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    single_f32(a, b, fmadd, dot_scalar)
}

/// vec_sqrf32: the squared euclidean distance of two float vectors.
pub fn sqr_f32(a: &[f32], b: &[f32]) -> f32 {
    single_f32(a, b, fmadd_sqr, sqr_scalar)
}

/// vec_dotf32_bulk_sparse: the dot products of `vectors` with `query`.
pub fn dot_f32_bulk(vectors: &[&[f32]], query: &[f32]) -> Vec<f32> {
    bulk_f32(vectors, query, fmadd, dot_scalar, dot_f32)
}

/// vec_sqrf32_bulk_sparse: the squared distances of `vectors` to `query`.
pub fn sqr_f32_bulk(vectors: &[&[f32]], query: &[f32]) -> Vec<f32> {
    bulk_f32(vectors, query, fmadd_sqr, sqr_scalar, sqr_f32)
}

/// vec_doti8: an exact integer sum, as a float.
pub fn dot_i8(a: &[i8], b: &[i8]) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    a.iter().zip(b).map(|(&x, &y)| x as i32 * y as i32).sum::<i32>() as f32
}

/// vec_sqri8: an exact integer sum, as a float.
pub fn sqr_i8(a: &[i8], b: &[i8]) -> f32 {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    a.iter()
        .zip(b)
        .map(|(&x, &y)| {
            let d = x as i32 - y as i32;
            d * d
        })
        .sum::<i32>() as f32
}

/// The exact integer sums cosine needs: (a.b, a.a, b.b).
fn cos_sums(a: &[i8], b: &[i8]) -> (i32, i32, i32) {
    assert_eq!(a.len(), b.len(), "vector dimensions differ");
    let (mut sum, mut na, mut nb) = (0i32, 0i32, 0i32);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (x as i32, y as i32);
        sum += x * y;
        na += x * x;
        nb += y * y;
    }
    (sum, na, nb)
}

/// vec_cosi8 (cosi8_inner): finished in double.
pub fn cos_i8(a: &[i8], b: &[i8]) -> f32 {
    let (sum, na, nb) = cos_sums(a, b);
    (sum as f64 / (na as f64 * nb as f64).sqrt()) as f32
}

/// vec_cosi8_bulk_sparse (cosi8_inner_bulk, two vectors per batch): each
/// pair finishes in float (sum / sqrt(a_norm * b_norm), every operand
/// converted to float); a last unpaired vector goes to the one-vector
/// kernel.
pub fn cos_i8_bulk(vectors: &[&[i8]], query: &[i8]) -> Vec<f32> {
    const BATCHES: usize = 2;
    let full = vectors.len() / BATCHES * BATCHES;
    let mut out = Vec::with_capacity(vectors.len());
    for v in &vectors[..full] {
        let (sum, na, nb) = cos_sums(v, query);
        out.push(sum as f32 / (na as f32 * nb as f32).sqrt());
    }
    for v in &vectors[full..] {
        out.push(cos_i8(v, query));
    }
    out
}

/// vec_doti7u: the dot product of two vectors of unsigned 7-bit values.
pub fn dot_i7u(a: &[u8], b: &[u8]) -> i32 {
    a.iter().zip(b).map(|(x, y)| *x as i32 * *y as i32).sum()
}

/// vec_doti4: an unpacked query (one 4-bit value per byte) against a
/// packed vector, whose byte i holds dimension i in its high nibble and
/// dimension i + len in its low nibble.
pub fn dot_i4(query: &[u8], packed: &[u8]) -> i32 {
    let half = packed.len();
    let mut total = 0i32;
    for (i, b) in packed.iter().enumerate() {
        total += (b >> 4) as i32 * query[i] as i32;
        total += (b & 0x0F) as i32 * query[i + half] as i32;
    }
    total
}

/// The arguments shared by the bulk corrections.
#[derive(Clone, Copy, Debug)]
pub struct CorrectionParams {
    /// Lucene's VectorSimilarityFunction ordinal (COSINE corrects as
    /// DOT_PRODUCT)
    pub similarity: u8,
    pub dims: i32,
    /// the query side: its interval, additional correction and quantized
    /// component sum
    pub query: QueryCorrections,
    pub query_bit_scale: f32,
    pub index_bit_scale: f32,
    pub centroid_dp: f32,
    /// readComponentSumAsInt: the records end with a 4-byte component sum
    /// (scalar-quantized vectors), else a 2-byte unsigned one (binarized)
    pub component_sum_as_int: bool,
}

/// bbq_read_corrections: three floats, then the component sum as an int
/// or as an unsigned short
fn read_corrections(record: &[u8], vector_bytes: usize, as_int: bool) -> (f32, f32, f32, i32) {
    let word = |i: usize| {
        let at = vector_bytes + 4 * i;
        [record[at], record[at + 1], record[at + 2], record[at + 3]]
    };
    let sum = if as_int {
        i32::from_le_bytes(word(3))
    } else {
        let at = vector_bytes + 12;
        i32::from(u16::from_le_bytes([record[at], record[at + 1]]))
    };
    (f32::from_le_bytes(word(0)), f32::from_le_bytes(word(1)), f32::from_le_bytes(word(2)), sum)
}

/// _mm_rcp_ps / _mm256_rcp_ps, lane by lane: this CPU's approximate
/// reciprocal (RCPPS; the 256-bit form gives the same bits per lane).
fn rcp(x: Reg) -> Reg {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_loadu_ps, _mm_rcp_ps, _mm_storeu_ps};
        let mut out = [0f32; LANES];
        for h in 0..LANES / 4 {
            // SSE is part of every x86-64 CPU; the pointers address 4 floats
            // within the arrays
            #[allow(unused_unsafe)]
            unsafe {
                let r = _mm_rcp_ps(_mm_loadu_ps(x.as_ptr().add(4 * h)));
                _mm_storeu_ps(out.as_mut_ptr().add(4 * h), r);
            }
        }
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        x.map(|v| 1.0 / v)
    }
}

/// _mm256_max_ps(a, b) / _mm256_min_ps(a, b): the second operand when
/// either is NaN
fn mm_max(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

fn mm_min(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

/// apply_base_corrections_common: `ax*ay*dims + ay*lx*x1 + ax*ly*y1 +
/// lx*ly*qcDist` as clang contracts it, each addition fused with the
/// product beside it (the left one when both are products): the first
/// term's last multiply takes in the rounded second term, the third and
/// fourth terms' last multiplies the sum so far.
fn base_correction(p: &CorrectionParams, lower: f32, upper: f32, target_sum: i32, qc_dist: f32) -> f32 {
    let ax = lower;
    let lx = (upper - ax) * p.index_bit_scale;
    let ay = p.query.lower_interval;
    let ly = (p.query.upper_interval - ay) * p.query_bit_scale;
    let y1 = p.query.quantized_component_sum as f32;
    let sum = (ax * ay).mul_add(p.dims as f32, (ay * lx) * target_sum as f32);
    let sum = (ax * ly).mul_add(y1, sum);
    (lx * ly).mul_add(qc_dist, sum)
}

/// One vector's score by the library's scalar corrections (the vectors
/// left over after the groups of eight).
fn scalar_correction(p: &CorrectionParams, record: &[u8], vector_bytes: usize, qc_dist: f32) -> f32 {
    let (lower, upper, additional, target_sum) = read_corrections(record, vector_bytes, p.component_sum_as_int);
    let score = base_correction(p, lower, upper, target_sum, qc_dist);
    let q_ac = p.query.additional_correction;
    match p.similarity {
        // euclidean_correction, clang fusing the subtraction with the
        // product (fnmadd)
        0 => {
            let final_score = (-2.0f32).mul_add(score, q_ac + additional);
            1.0 / (1.0 + final_score.max(0.0))
        }
        // maximum_inner_product_correction
        3 => {
            let final_score = score + q_ac + additional - p.centroid_dp;
            if final_score < 0.0 {
                1.0 / (1.0 + -1.0 * final_score)
            } else {
                final_score + 1.0
            }
        }
        // dot_product_correction
        _ => {
            let final_score = score + q_ac + additional - p.centroid_dp;
            let clamped = final_score.max(-1.0).min(1.0);
            (1.0 + clamped) / 2.0
        }
    }
}

/// apply_base_corrections over eight vectors
fn base_corrections_8(p: &CorrectionParams, ax: &Reg, ui: &Reg, target_sum: &[i32; LANES], qc_dist: &Reg) -> Reg {
    let ay = p.query.lower_interval;
    let ly = (p.query.upper_interval - ay) * p.query_bit_scale;
    let y1 = p.query.quantized_component_sum as f32;
    let ay_dims = ay * p.dims as f32;
    let ly_y1 = ly * y1;
    let mut out = [0f32; LANES];
    for l in 0..LANES {
        let lx = (ui[l] - ax[l]) * p.index_bit_scale;
        let tcs = target_sum[l] as f32;
        let res1 = ax[l] * ay_dims;
        let res2 = (lx * ay) * tcs;
        let res3 = ax[l] * ly_y1;
        let res4 = (lx * ly) * qc_dist[l];
        out[l] = (res1 + res2) + (res3 + res4);
    }
    out
}

/// bbq_apply_corrections_{euclidean,maximum_inner_product,dot_product}_bulk:
/// `scores` holds each record's integer dot
/// product on entry and its score on return; returns the highest score.
pub fn apply_corrections_bulk(p: &CorrectionParams, records: &[&[u8]], vector_bytes: usize, scores: &mut [f32]) -> f32 {
    let mut max_score = f32::NEG_INFINITY;
    let q_ac = p.query.additional_correction;
    let upper_bound = records.len() & !(LANES - 1);
    let mut i = 0;
    while i < upper_bound {
        let mut li = [0f32; LANES];
        let mut ui = [0f32; LANES];
        let mut ac = [0f32; LANES];
        let mut tcs = [0i32; LANES];
        for j in 0..LANES {
            let (l, u, a, t) = read_corrections(records[i + j], vector_bytes, p.component_sum_as_int);
            (li[j], ui[j], ac[j], tcs[j]) = (l, u, a, t);
        }
        let mut qc = [0f32; LANES];
        qc.copy_from_slice(&scores[i..i + LANES]);
        let base = base_corrections_8(p, &li, &ui, &tcs, &qc);
        let mut res = [0f32; LANES];
        match p.similarity {
            0 => {
                let k = q_ac + 1.0;
                let mut before = [0f32; LANES];
                for l in 0..LANES {
                    // _mm256_fnmadd_ps(2, res, additionalCorrection) + k
                    before[l] = mm_max((-2.0f32).mul_add(base[l], ac[l]) + k, 1.0);
                }
                res = rcp(before);
            }
            3 => {
                let k = q_ac - p.centroid_dp;
                let mut sum = [0f32; LANES];
                let mut neg = [0f32; LANES];
                for l in 0..LANES {
                    sum[l] = (base[l] + ac[l]) + k;
                    // _mm256_fnmadd_ps(1, res, 1)
                    neg[l] = (-1.0f32).mul_add(sum[l], 1.0);
                }
                let negative_scaled = rcp(neg);
                for l in 0..LANES {
                    res[l] = if sum[l] < 0.0 { negative_scaled[l] } else { 1.0 + sum[l] };
                }
            }
            _ => {
                let k = q_ac - p.centroid_dp + 1.0;
                for l in 0..LANES {
                    let r = (base[l] + ac[l]) + k;
                    res[l] = mm_min(mm_max(r, 0.0), 2.0) * 0.5;
                }
            }
        }
        for l in 0..LANES {
            max_score = max_score.max(res[l]);
        }
        scores[i..i + LANES].copy_from_slice(&res);
        i += LANES;
    }
    while i < records.len() {
        scores[i] = scalar_correction(p, records[i], vector_bytes, scores[i]);
        max_score = max_score.max(scores[i]);
        i += 1;
    }
    max_score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduction_order() {
        // ((l2 + l6) + (l0 + l4)) + ((l3 + l7) + (l1 + l5))
        let v: Reg = [1e8, 1.0, -1e8, 1.0, 1.0, 0.5, 1.0, 0.25];
        let expected = ((v[2] + v[6]) + (v[0] + v[4])) + ((v[3] + v[7]) + (v[1] + v[5]));
        assert_eq!(reduce_lanes(&v), expected);
    }

    #[test]
    fn short_vectors_agree_between_kernels() {
        let a = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7];
        let b = [1.5f32, -2.5, 3.5, -4.5, 5.5, -6.5, 7.5];
        let bulk = dot_f32_bulk(&[&a, &a, &a, &a, &a], &b);
        assert!(bulk.iter().all(|&x| x == dot_f32(&a, &b)));
    }

    #[test]
    fn bulk_batches_four_then_single() {
        let a: Vec<f32> = (0..20).map(|i| (i as f32 * 0.37).sin() * 1e3).collect();
        let b: Vec<f32> = (0..20).map(|i| (i as f32 * 0.91).cos()).collect();
        let five: Vec<&[f32]> = vec![&a; 5];
        let out = sqr_f32_bulk(&five, &b);
        assert_eq!(out[0], batched_f32(&a, &b, fmadd_sqr, sqr_scalar));
        assert_eq!(out[4], sqr_f32(&a, &b));
    }

    #[test]
    fn quantized_dot_products() {
        let a: Vec<u8> = (0..70).map(|i| (i * 37 % 128) as u8).collect();
        let b: Vec<u8> = (0..70).map(|i| (i * 11 % 128) as u8).collect();
        let naive: i32 = a.iter().zip(&b).map(|(x, y)| *x as i32 * *y as i32).sum();
        assert_eq!(dot_i7u(&a, &b), naive);
        // packed[i]: dimension i in the high nibble, i + half in the low
        let q: Vec<u8> = (0..10).map(|i| (i * 7 % 16) as u8).collect();
        let d: Vec<u8> = (0..10).map(|i| (i * 5 % 16) as u8).collect();
        let packed: Vec<u8> = (0..5).map(|i| (d[i] << 4) | d[i + 5]).collect();
        let naive: i32 = q.iter().zip(&d).map(|(x, y)| *x as i32 * *y as i32).sum();
        assert_eq!(dot_i4(&q, &packed), naive);
    }

    #[test]
    fn bulk_corrections_finish_the_remainder_one_by_one() {
        let record = |lower: f32, upper: f32, additional: f32, sum: i32| {
            let mut r = vec![3u8, 1];
            for w in [lower.to_le_bytes(), upper.to_le_bytes(), additional.to_le_bytes(), sum.to_le_bytes()] {
                r.extend_from_slice(&w);
            }
            r
        };
        let records: Vec<Vec<u8>> = (0..11).map(|i| record(-0.5 - i as f32 * 0.01, 0.7, 0.3 + i as f32 * 0.02, 90 + i)).collect();
        let views: Vec<&[u8]> = records.iter().map(|r| r.as_slice()).collect();
        for similarity in [0u8, 1, 3] {
            let p = CorrectionParams {
                similarity,
                dims: 2,
                query: QueryCorrections { lower_interval: -0.4, upper_interval: 0.6, additional_correction: 0.25, quantized_component_sum: 140 },
                query_bit_scale: 1.0 / 127.0,
                index_bit_scale: 1.0 / 127.0,
                centroid_dp: 0.125,
                component_sum_as_int: true,
            };
            let raw: Vec<f32> = (0..11).map(|i| 4000.0 + i as f32 * 13.0).collect();
            let mut scores = raw.clone();
            let max = apply_corrections_bulk(&p, &views, 2, &mut scores);
            assert_eq!(max, scores.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
            for i in 8..11 {
                assert_eq!(scores[i], scalar_correction(&p, views[i], 2, raw[i]), "similarity {similarity}, vector {i}");
            }
        }
    }

    #[test]
    fn byte_kernels() {
        let a = [1i8, -2, 3, 127, -128];
        let b = [-1i8, 2, 0, 127, -128];
        assert_eq!(dot_i8(&a, &b), (-1 - 4 + 16129 + 16384) as f32);
        assert_eq!(sqr_i8(&a, &b), (4 + 16 + 9) as f32);
        let pair = cos_i8_bulk(&[&a, &b, &a], &b);
        assert_eq!(pair[2], cos_i8(&a, &b));
    }
}
