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
//
// The distance kernels of Elasticsearch's native vector library, which
// scores vectors read from index files at search time. Their summation
// order is part of the contract: it sets the last bits of every `_score`.
// This reproduces the library's first tier for x86-64 (AVX2 with FMA; the
// tier an AVX2 host without AVX-512 loads), lane by lane: 8-float
// registers, fused multiply-adds where the library uses them, its
// horizontal reduction, and unfused scalar tails (the library is built
// with clang at -O3 without fast-math, so `res += a * b` stays a rounded
// product and a rounded sum).
//
// The one-vector and bulk entry points sum differently. A single float
// comparison runs four 8-lane accumulators over 32-float steps and adds
// the rest one by one; the bulk kernel compares four vectors at a time,
// each with one 8-lane accumulator over 8-float steps, and hands the
// vectors left over (count mod 4) to the one-vector kernel. So a score
// depends on how its vector was batched. Byte comparisons are exact
// integer sums, apart from cosine, whose bulk kernel finishes pairs of
// vectors in float where the one-vector kernel uses double.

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
/// lanes 2,3 onto 0,1, then lane 1 onto lane 0.
fn reduce(v: &Reg) -> f32 {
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
    let mut result = reduce(&total);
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
    let mut result = reduce(&sum);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduction_order() {
        // ((l2 + l6) + (l0 + l4)) + ((l3 + l7) + (l1 + l5))
        let v: Reg = [1e8, 1.0, -1e8, 1.0, 1.0, 0.5, 1.0, 0.25];
        let expected = ((v[2] + v[6]) + (v[0] + v[4])) + ((v[3] + v[7]) + (v[1] + v[5]));
        assert_eq!(reduce(&v), expected);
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
    fn byte_kernels() {
        let a = [1i8, -2, 3, 127, -128];
        let b = [-1i8, 2, 0, 127, -128];
        assert_eq!(dot_i8(&a, &b), (-1 - 4 + 16129 + 16384) as f32);
        assert_eq!(sqr_i8(&a, &b), (4 + 16 + 9) as f32);
        let pair = cos_i8_bulk(&[&a, &b, &a], &b);
        assert_eq!(pair[2], cos_i8(&a, &b));
    }
}
