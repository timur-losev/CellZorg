// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/OptimizedScalarQuantizer.java
//     (MINIMUM_MSE_GRID, DEFAULT_LAMBDA, DEFAULT_ITERS, initInterval, scalarQuantize(float[]),
//     optimizeIntervals, getSumQuery, clamp)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/PanamaOptimizedScalarQuantization.java
//     (centerAndCalculateStatsEuclidean, centerAndCalculateStatsDp, calculateLoss,
//     calculateGridPoints, quantizeWithIntervals: the float paths)
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/internal/vectorization/PanamaESVectorUtilSupport.java (fma)
//
// The quantization of a knn query vector against a segment's centroid, as
// Elasticsearch's own optimized scalar quantizer computes it when a
// quantized (int8, int4) field is searched. Its interval, correction term
// and component sum enter every score, so the arithmetic is the contract,
// down to the order of float operations.
//
// Elasticsearch runs these loops on the JDK vector API: their order follows
// the host's preferred vector width and Lucene's FMA heuristics. This
// reproduces an x86-64 host with AVX2 and FMA and without AVX-512 (8 float
// lanes; an Intel CPU, so both vector and scalar fused multiply-adds are
// used), the host whose node the conformance tests compare against; other
// hosts: DIVERGENCES D-0025. Arrays longer than 16 floats run 8-lane loops
// over their vector-aligned prefix, then a scalar tail; shorter ones are
// scalar. Lanes reduce by addition pairwise, as the C2-compiled methods
// do: until C2 compiles a method the JDK runs the vector API's Java
// implementation, which adds the lanes in order, so a node's scores for
// the same query move during its warm-up (DIVERGENCES D-0026); this is
// the steady state of a warmed node. The vector loops round to
// the nearest integer by adding 0.5 and truncating, the scalar tails with
// Math.round, which can differ at a halfway point that the float addition
// rounds up: both are kept.

use core_codec_lucene::java_math::{max_f32, max_f64, min_f32, min_f64, round_f32};

/// FLOAT_SPECIES.length() on the reproduced host (256-bit vectors).
const LANES: usize = 8;

type Lanes = [f32; LANES];

/// OptimizedScalarQuantizer.MINIMUM_MSE_GRID
const MINIMUM_MSE_GRID: [[f32; 2]; 8] = [
    [-0.798, 0.798],
    [-1.493, 1.493],
    [-2.051, 2.051],
    [-2.514, 2.514],
    [-2.916, 2.916],
    [-3.278, 3.278],
    [-3.611, 3.611],
    [-3.922, 3.922],
];
/// OptimizedScalarQuantizer.DEFAULT_LAMBDA
const LAMBDA: f32 = 0.1;
/// OptimizedScalarQuantizer.DEFAULT_ITERS
const ITERS: usize = 5;

/// Lucene's VectorSimilarityFunction.EUCLIDEAN ordinal
const EUCLIDEAN: u8 = 0;

/// OptimizedScalarQuantizer.QuantizationResult
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QueryCorrections {
    pub lower_interval: f32,
    pub upper_interval: f32,
    pub additional_correction: f32,
    pub quantized_component_sum: i32,
}

fn load(a: &[f32], at: usize) -> Lanes {
    let mut v = [0f32; LANES];
    v.copy_from_slice(&a[at..at + LANES]);
    v
}

fn splat(x: f32) -> Lanes {
    [x; LANES]
}

fn map2(a: Lanes, b: Lanes, f: impl Fn(f32, f32) -> f32) -> Lanes {
    let mut out = [0f32; LANES];
    for l in 0..LANES {
        out[l] = f(a[l], b[l]);
    }
    out
}

/// fma(FloatVector, FloatVector, FloatVector) with HAS_FAST_VECTOR_FMA
fn fma(a: Lanes, b: Lanes, c: Lanes) -> Lanes {
    let mut out = [0f32; LANES];
    for l in 0..LANES {
        out[l] = a[l].mul_add(b[l], c[l]);
    }
    out
}

/// reduceLanes(ADD) as the C2-compiled code reduces eight lanes: the
/// upper half added to the lower, then the upper pair of the four sums to
/// the lower, then the last two.
fn reduce_add(v: Lanes) -> f32 {
    let quads = [v[0] + v[4], v[1] + v[5], v[2] + v[6], v[3] + v[7]];
    let pairs = [quads[0] + quads[2], quads[1] + quads[3]];
    pairs[0] + pairs[1]
}

fn reduce(v: Lanes, f: impl Fn(f32, f32) -> f32) -> f32 {
    let mut acc = v[0];
    for x in &v[1..] {
        acc = f(acc, *x);
    }
    acc
}

/// VectorSpecies.loopBound
fn loop_bound(len: usize) -> usize {
    len - len % LANES
}

/// Math.clamp(float, float, float) for min <= max
fn clamp_f32(value: f32, min: f32, max: f32) -> f32 {
    min_f32(max, max_f32(value, min))
}

/// OptimizedScalarQuantizer.clamp(double, double, double)
fn clamp_f64(x: f64, a: f64, b: f64) -> f64 {
    min_f64(max_f64(x, a), b)
}

/// The statistics of the centered vector: mean, variance, squared norm,
/// minimum, maximum, and (outside EUCLIDEAN) the dot product of the vector
/// with the centroid.
struct Stats {
    mean: f32,
    var: f32,
    norm2: f32,
    min: f32,
    max: f32,
    centroid_dot: f32,
}

/// centerAndCalculateStatsEuclidean / centerAndCalculateStatsDp: `centered`
/// receives the vector minus the centroid.
fn center_and_calculate_stats(vector: &[f32], centroid: &[f32], centered: &mut [f32], with_dot: bool) -> Stats {
    let len = vector.len();
    let mut vec_mean = 0f32;
    let mut vec_var = 0f32;
    let mut norm2 = 0f32;
    let mut min = f32::MAX;
    let mut max = -f32::MAX;
    let mut centroid_dot = 0f32;
    let mut i = 0;
    let mut vect_count = 0usize;
    if len > 2 * LANES {
        let mut vec_mean_vec = splat(0.0);
        let mut m2_vec = splat(0.0);
        let mut norm2_vec = splat(0.0);
        let mut min_vec = splat(f32::MAX);
        let mut max_vec = splat(-f32::MAX);
        let mut centroid_dot_vec = splat(0.0);
        let mut count = 0i32;
        while i < loop_bound(len) {
            count += 1;
            let v = load(vector, i);
            let c = load(centroid, i);
            if with_dot {
                centroid_dot_vec = fma(v, c, centroid_dot_vec);
            }
            let centered_vec = map2(v, c, |x, y| x - y);
            let delta_vec = map2(centered_vec, vec_mean_vec, |x, y| x - y);
            norm2_vec = fma(centered_vec, centered_vec, norm2_vec);
            let inv = 1f32 / count as f32;
            vec_mean_vec = map2(vec_mean_vec, delta_vec, |m, d| m + d * inv);
            let delta2_vec = map2(centered_vec, vec_mean_vec, |x, y| x - y);
            m2_vec = fma(delta_vec, delta2_vec, m2_vec);
            min_vec = map2(min_vec, centered_vec, min_f32);
            max_vec = map2(max_vec, centered_vec, max_f32);
            centered[i..i + LANES].copy_from_slice(&centered_vec);
            i += LANES;
        }
        min = reduce(min_vec, min_f32);
        max = reduce(max_vec, max_f32);
        norm2 = reduce_add(norm2_vec);
        if with_dot {
            centroid_dot = reduce_add(centroid_dot_vec);
        }
        vec_mean = reduce_add(vec_mean_vec) / LANES as f32;
        let mean = vec_mean;
        let count_f = count as f32;
        m2_vec = map2(m2_vec, vec_mean_vec, |m2, vm| {
            let d = vm - mean;
            m2 + d * d * count_f
        });
        vect_count = count as usize * LANES;
        vec_var = reduce_add(m2_vec);
    }
    let mut tail_mean = 0f32;
    let mut tail_m2 = 0f32;
    let mut tail_count = 0i32;
    while i < len {
        if with_dot {
            centroid_dot = vector[i].mul_add(centroid[i], centroid_dot);
        }
        centered[i] = vector[i] - centroid[i];
        let delta = centered[i] - tail_mean;
        tail_count += 1;
        tail_mean += delta / tail_count as f32;
        let delta2 = centered[i] - tail_mean;
        tail_m2 = delta.mul_add(delta2, tail_m2);
        min = min_f32(min, centered[i]);
        max = max_f32(max, centered[i]);
        norm2 = centered[i].mul_add(centered[i], norm2);
        i += 1;
    }
    if vect_count == 0 {
        vec_mean = tail_mean;
        vec_var = tail_m2;
    } else if tail_count > 0 {
        let total_count = tail_count as usize + vect_count;
        let alpha = vect_count as f32 / total_count as f32;
        let beta = 1f32 - alpha;
        let complete_mean = alpha * vec_mean + beta * tail_mean;
        let d_mean2_lhs = (vec_mean - complete_mean) * (vec_mean - complete_mean);
        let d_mean2_rhs = (tail_mean - complete_mean) * (tail_mean - complete_mean);
        vec_var = vec_var + tail_m2 + vect_count as f32 * d_mean2_lhs + tail_count as f32 * d_mean2_rhs;
        vec_mean = complete_mean;
    }
    Stats { mean: vec_mean, var: vec_var / len as f32, norm2, min, max, centroid_dot }
}

/// calculateLoss: the quantization loss of `target` under the interval
/// [a, b]; `quantize` receives the quantized values.
fn calculate_loss(target: &[f32], a: f32, b: f32, points: i32, norm2: f32, lambda: f32, quantize: &mut [i32]) -> f32 {
    let step = (b - a) / (points as f32 - 1.0);
    let inv_step = 1f32 / step;
    let mut xe = 0f32;
    let mut e = 0f32;
    let mut i = 0;
    if target.len() > 2 * LANES {
        let mut xe_vec = splat(0.0);
        let mut e_vec = splat(0.0);
        while i < loop_bound(target.len()) {
            let v = load(target, i);
            let mut xiq = [0f32; LANES];
            for l in 0..LANES {
                let clamped = min_f32(max_f32(v[l], a), b);
                let q = (((clamped - a) * inv_step) + 0.5f32) as i32;
                quantize[i + l] = q;
                xiq[l] = q as f32 * step + a;
            }
            let xiiq = map2(v, xiq, |x, y| x - y);
            xe_vec = fma(v, xiiq, xe_vec);
            e_vec = fma(xiiq, xiiq, e_vec);
            i += LANES;
        }
        e = reduce_add(e_vec);
        xe = reduce_add(xe_vec);
    }
    while i < target.len() {
        quantize[i] = round_f32((clamp_f32(target[i], a, b) - a) * inv_step);
        let xiq = step.mul_add(quantize[i] as f32, a);
        let xiiq = target[i] - xiq;
        e = xiiq.mul_add(xiiq, e);
        xe = target[i].mul_add(xiiq, xe);
        i += 1;
    }
    (1f32 - lambda) * xe * xe / norm2 + lambda * e
}

/// calculateGridPoints: daa, dab, dbb, dax, dbx for the coordinate descent.
fn calculate_grid_points(target: &[f32], quantize: &[i32], points: i32) -> [f32; 5] {
    let mut daa = 0f32;
    let mut dab = 0f32;
    let mut dbb = 0f32;
    let mut dax = 0f32;
    let mut dbx = 0f32;
    let inv_pm_ones = 1f32 / (points as f32 - 1f32);
    let mut i = 0;
    if target.len() > 2 * LANES {
        let (mut daa_v, mut dab_v, mut dbb_v, mut dax_v, mut dbx_v) = (splat(0.0), splat(0.0), splat(0.0), splat(0.0), splat(0.0));
        while i < loop_bound(target.len()) {
            let v = load(target, i);
            let mut s_vec = [0f32; LANES];
            for l in 0..LANES {
                s_vec[l] = quantize[i + l] as f32 * inv_pm_ones;
            }
            let sm_vec = map2(splat(1.0), s_vec, |o, s| o - s);
            daa_v = fma(sm_vec, sm_vec, daa_v);
            dab_v = fma(sm_vec, s_vec, dab_v);
            dbb_v = fma(s_vec, s_vec, dbb_v);
            dax_v = fma(v, sm_vec, dax_v);
            dbx_v = fma(v, s_vec, dbx_v);
            i += LANES;
        }
        daa = reduce_add(daa_v);
        dab = reduce_add(dab_v);
        dbb = reduce_add(dbb_v);
        dax = reduce_add(dax_v);
        dbx = reduce_add(dbx_v);
    }
    while i < target.len() {
        let k = quantize[i] as f32;
        let s = k * inv_pm_ones;
        let ms = 1f32 - s;
        daa = ms.mul_add(ms, daa);
        dab = ms.mul_add(s, dab);
        dbb = s.mul_add(s, dbb);
        dax = ms.mul_add(target[i], dax);
        dbx = s.mul_add(target[i], dbx);
        i += 1;
    }
    [daa, dab, dbb, dax, dbx]
}

/// quantizeWithIntervals: `destination` receives the quantized values;
/// returns their sum.
fn quantize_with_intervals(vector: &[f32], destination: &mut [i32], low: f32, upper: f32, bits: u8) -> i32 {
    let n_steps = ((1i32 << bits) - 1) as f32;
    let inv_step = n_steps / (upper - low);
    let mut sum_query = 0i32;
    let mut i = 0;
    if vector.len() > 2 * LANES {
        while i < loop_bound(vector.len()) {
            let mut lane_sum = 0i32;
            for l in 0..LANES {
                let xi = min_f32(max_f32(vector[i + l], low), upper);
                let assignment = (((xi - low) * inv_step) + 0.5f32) as i32;
                destination[i + l] = assignment;
                lane_sum = lane_sum.wrapping_add(assignment);
            }
            sum_query = sum_query.wrapping_add(lane_sum);
            i += LANES;
        }
    }
    while i < vector.len() {
        let xi = clamp_f32(vector[i], low, upper);
        let assignment = round_f32((xi - low) * inv_step);
        sum_query = sum_query.wrapping_add(assignment);
        destination[i] = assignment;
        i += 1;
    }
    sum_query
}

/// optimizeIntervals: refines `interval` by coordinate descent on the
/// loss; true when `destination` holds the quantization under the final
/// interval.
fn optimize_intervals(interval: &mut [f32; 2], destination: &mut [i32], vector: &[f32], norm2: f32, points: i32) -> bool {
    let mut initial_loss = calculate_loss(vector, interval[0], interval[1], points, norm2, LAMBDA, destination) as f64;
    let scale = (1.0f32 - LAMBDA) / norm2;
    if !scale.is_finite() {
        return true;
    }
    for _ in 0..ITERS {
        let [daa, dab, dbb, dax, dbx] = calculate_grid_points(vector, destination, points);
        let m0 = (scale * dax * dax + LAMBDA * daa) as f64;
        let m1 = (scale * dax * dbx + LAMBDA * dab) as f64;
        let m2 = (scale * dbx * dbx + LAMBDA * dbb) as f64;
        let det = m0 * m2 - m1 * m1;
        if det == 0.0 {
            return true;
        }
        let a_opt = ((m2 * dax as f64 - m1 * dbx as f64) / det) as f32;
        let b_opt = ((m0 * dbx as f64 - m1 * dax as f64) / det) as f32;
        if ((interval[0] - a_opt).abs() as f64) < 1e-8 && ((interval[1] - b_opt).abs() as f64) < 1e-8 {
            return true;
        }
        if b_opt < a_opt {
            return true;
        }
        let new_loss = calculate_loss(vector, a_opt, b_opt, points, norm2, LAMBDA, destination) as f64;
        if new_loss > initial_loss {
            return false;
        }
        interval[0] = a_opt;
        interval[1] = b_opt;
        initial_loss = new_loss;
    }
    true
}

/// OptimizedScalarQuantizer(similarity).scalarQuantize(query, residual,
/// destination, bits, centroid), then the (byte) cast of each quantized
/// value: the quantized query and its corrections. `similarity` is the
/// field's Lucene function ordinal.
pub fn quantize_query(similarity: u8, query: &[f32], bits: u8, centroid: &[f32]) -> (Vec<u8>, QueryCorrections) {
    assert!((1..=8).contains(&bits), "bits must be between 1 and 8");
    assert_eq!(query.len(), centroid.len(), "vector dimensions differ");
    let points = 1i32 << bits;
    let mut residual = vec![0f32; query.len()];
    let stats = center_and_calculate_stats(query, centroid, &mut residual, similarity != EUCLIDEAN);
    let vec_std = (stats.var as f64).sqrt() as f32;
    // initInterval
    let grid = MINIMUM_MSE_GRID[bits as usize - 1];
    let mut interval = [
        clamp_f64((grid[0] * vec_std + stats.mean) as f64, stats.min as f64, stats.max as f64) as f32,
        clamp_f64((grid[1] * vec_std + stats.mean) as f64, stats.min as f64, stats.max as f64) as f32,
    ];
    let mut destination = vec![0i32; query.len()];
    let has_quantization = optimize_intervals(&mut interval, &mut destination, &residual, stats.norm2, points);
    let sum_query = if has_quantization {
        destination.iter().fold(0i32, |s, q| s.wrapping_add(*q))
    } else {
        quantize_with_intervals(&residual, &mut destination, interval[0], interval[1], bits)
    };
    let corrections = QueryCorrections {
        lower_interval: interval[0],
        upper_interval: interval[1],
        additional_correction: if similarity == EUCLIDEAN { stats.norm2 } else { stats.centroid_dot },
        quantized_component_sum: sum_query,
    };
    (destination.iter().map(|q| *q as u8).collect(), corrections)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_queries_quantize_within_the_bits() {
        for dims in [3usize, 16, 17, 40] {
            let query: Vec<f32> = (0..dims).map(|i| ((i * 37 % 11) as f32 - 5.0) / 7.0).collect();
            let centroid: Vec<f32> = (0..dims).map(|i| (i % 3) as f32 / 10.0).collect();
            for (sim, bits) in [(0u8, 7u8), (1, 7), (3, 4)] {
                let (q, c) = quantize_query(sim, &query, bits, &centroid);
                assert_eq!(q.len(), dims);
                assert!(q.iter().all(|&x| (x as u32) < (1 << bits)));
                assert_eq!(c.quantized_component_sum, q.iter().map(|&x| x as i32).sum::<i32>());
                assert!(c.lower_interval <= c.upper_interval);
            }
        }
    }

    #[test]
    fn the_scalar_path_matches_a_plain_loop() {
        // below 17 dimensions every loop is scalar: the statistics are
        // Welford's running mean and variance with fused updates
        let v = [0.5f32, -1.0, 0.25];
        let c = [0.0f32; 3];
        let mut centered = [0f32; 3];
        let s = center_and_calculate_stats(&v, &c, &mut centered, true);
        let mut mean = 0f32;
        let mut m2 = 0f32;
        for (i, x) in v.iter().enumerate() {
            let d = x - mean;
            mean += d / (i + 1) as f32;
            m2 = d.mul_add(x - mean, m2);
        }
        assert_eq!((s.mean, s.var), (mean, m2 / 3.0));
        assert_eq!(s.centroid_dot, 0.0);
        assert_eq!((s.min, s.max), (-1.0, 0.5));
    }
}
