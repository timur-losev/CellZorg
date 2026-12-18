// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104ScalarQuantizedVectorsFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104ScalarQuantizedVectorsWriter.java
//     (constructor, flush, writeField, writeVectors, writeMeta, finish, FieldWriter.addValue)
//   lucene/core/src/java/org/apache/lucene/util/quantization/OptimizedScalarQuantizer.java
//     (MINIMUM_MSE_GRID, scalarQuantize, loss, optimizeIntervals, clamp)
//   lucene/core/src/java/org/apache/lucene/util/quantization/QuantizedByteVectorValues.java
//     (ScalarEncoding: PACKED_NIBBLE, SEVEN_BIT)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/OffHeapScalarQuantizedVectorValues.java
//     (packNibbles)
//
// Scalar-quantized float vectors of a segment: .vemq metadata and .veq data
// beside the raw vectors the format delegates to. Each field's vectors are
// centered on the segment's centroid (the mean of its vectors) and each is
// quantized with its own interval, which OptimizedScalarQuantizer starts
// from the vector's mean and deviation and refines by coordinate descent on
// the quantization loss; the interval, a correction term and the sum of
// the quantized components follow the quantized bytes.
//
// The arithmetic mixes float and double exactly as the Java source does
// (a float product added to a double stays a float product), and Java's
// rounding, min and max semantics are kept (java_math), so the bytes are
// the JVM's. Fields under the COSINE function, whose vectors Lucene would
// normalize first, never come from Elasticsearch (it stores cosine float
// vectors normalized under DOT_PRODUCT) and are refused.

use crate::codec_util::ID_LENGTH;
use crate::java_math::{max_f32, max_f64, min_f32, min_f64, round_f32, round_f64};
use crate::output::Output;
use crate::vector_util::dot_product;
use crate::vectors::{align, write_stored_meta};

pub const META_CODEC_NAME: &str = "Lucene104ScalarQuantizedVectorsFormatMeta";
pub const VECTOR_DATA_CODEC_NAME: &str = "Lucene104ScalarQuantizedVectorsFormatData";
pub const META_EXTENSION: &str = "vemq";
pub const VECTOR_DATA_EXTENSION: &str = "veq";
pub const VERSION_CURRENT: i32 = 0;

/// VectorSimilarityFunction ordinals the quantizer tells apart.
const EUCLIDEAN: u8 = 0;
const COSINE: u8 = 2;
/// VectorEncoding.FLOAT32
const ENCODING_FLOAT32: i32 = 1;

/// QuantizedByteVectorValues.ScalarEncoding (the two the int8 and int4
/// index types use).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarEncoding {
    /// 4 bits per dimension, two dimensions per byte
    PackedNibble,
    /// 7 bits per dimension, one byte each
    SevenBit,
}

impl ScalarEncoding {
    pub fn wire_number(self) -> u32 {
        match self {
            ScalarEncoding::PackedNibble => 1,
            ScalarEncoding::SevenBit => 2,
        }
    }

    pub fn bits(self) -> u8 {
        match self {
            ScalarEncoding::PackedNibble => 4,
            ScalarEncoding::SevenBit => 7,
        }
    }

    fn bits_per_dim(self) -> usize {
        match self {
            ScalarEncoding::PackedNibble => 4,
            ScalarEncoding::SevenBit => 8,
        }
    }

    /// getDiscreteDimensions: the dimensions padded to whole bytes
    pub fn discrete_dimensions(self, dims: usize) -> usize {
        let total_bits = dims * self.bits_per_dim();
        total_bits.div_ceil(8) * 8 / self.bits_per_dim()
    }

    /// getDocPackedLength: the bytes of one quantized vector
    pub fn doc_packed_length(self, dims: usize) -> usize {
        (self.discrete_dimensions(dims) * self.bits_per_dim()).div_ceil(8)
    }
}

/// OptimizedScalarQuantizer.MINIMUM_MSE_GRID: the initial interval per bit
/// count, in standard deviations around the mean.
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
/// DEFAULT_LAMBDA
const LAMBDA: f32 = 0.1;
/// DEFAULT_ITERS
const ITERS: usize = 5;

/// OptimizedScalarQuantizer.QuantizationResult
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuantizationResult {
    pub lower_interval: f32,
    pub upper_interval: f32,
    pub additional_correction: f32,
    pub quantized_component_sum: i32,
}

fn clamp(x: f64, a: f64, b: f64) -> f64 {
    min_f64(max_f64(x, a), b)
}

/// OptimizedScalarQuantizer.scalarQuantize: `vector` is centered on
/// `centroid` in place and quantized into `destination`.
pub fn scalar_quantize(similarity: u8, vector: &mut [f32], destination: &mut [u8], bits: u8, centroid: &[f32]) -> QuantizationResult {
    let points: i32 = 1 << bits;
    let mut vec_mean = 0f64;
    let mut vec_var = 0f64;
    let mut norm2 = 0f32;
    let mut centroid_dot = 0f32;
    let mut min = f32::MAX;
    let mut max = -f32::MAX;
    for i in 0..vector.len() {
        if similarity != EUCLIDEAN {
            centroid_dot += vector[i] * centroid[i];
        }
        vector[i] -= centroid[i];
        min = min_f32(min, vector[i]);
        max = max_f32(max, vector[i]);
        norm2 += vector[i] * vector[i];
        let delta = vector[i] as f64 - vec_mean;
        vec_mean += delta / (i + 1) as f64;
        vec_var += delta * (vector[i] as f64 - vec_mean);
    }
    vec_var /= vector.len() as f64;
    let vec_std = vec_var.sqrt();
    let grid = MINIMUM_MSE_GRID[bits as usize - 1];
    let mut interval = [
        clamp(grid[0] as f64 * vec_std + vec_mean, min as f64, max as f64) as f32,
        clamp(grid[1] as f64 * vec_std + vec_mean, min as f64, max as f64) as f32,
    ];
    optimize_intervals(&mut interval, vector, norm2, points);
    let n_steps = ((1 << bits) - 1) as f32;
    let (a, b) = (interval[0], interval[1]);
    let step = (b - a) / n_steps;
    let mut sum = 0i32;
    for (h, &x) in vector.iter().enumerate() {
        let xi = clamp(x as f64, a as f64, b as f64) as f32;
        let assignment = round_f32((xi - a) / step);
        sum = sum.wrapping_add(assignment);
        destination[h] = assignment as u8;
    }
    QuantizationResult {
        lower_interval: interval[0],
        upper_interval: interval[1],
        additional_correction: if similarity == EUCLIDEAN { norm2 } else { centroid_dot },
        quantized_component_sum: sum,
    }
}

/// OptimizedScalarQuantizer.loss: the error of quantizing and dequantizing
/// the vector under `interval`.
fn loss(vector: &[f32], interval: [f32; 2], points: i32, norm2: f32) -> f64 {
    let a = interval[0] as f64;
    let b = interval[1] as f64;
    let step = (b - a) / (points as f32 - 1.0) as f64;
    let step_inv = 1.0 / step;
    let mut xe = 0f64;
    let mut e = 0f64;
    for &x in vector {
        let xi = x as f64;
        let xiq = a + step * round_f64((clamp(xi, a, b) - a) * step_inv) as f64;
        xe += xi * (xi - xiq);
        e += (xi - xiq) * (xi - xiq);
    }
    let lambda = LAMBDA as f64;
    (1.0 - lambda) * xe * xe / norm2 as f64 + lambda * e
}

/// OptimizedScalarQuantizer.optimizeIntervals: coordinate descent on the
/// loss, stopping when the interval stops moving or the loss grows.
fn optimize_intervals(interval: &mut [f32; 2], vector: &[f32], norm2: f32, points: i32) {
    let mut initial_loss = loss(vector, *interval, points, norm2);
    let scale = (1.0f32 - LAMBDA) / norm2;
    if !scale.is_finite() {
        return;
    }
    let lambda = LAMBDA as f64;
    for _ in 0..ITERS {
        let (a, b) = (interval[0], interval[1]);
        let step_inv = (points as f32 - 1.0) / (b - a);
        let (mut daa, mut dab, mut dbb, mut dax, mut dbx) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for &xi in vector {
            let k = round_f64((clamp(xi as f64, a as f64, b as f64) - a as f64) * step_inv as f64) as f32;
            let s = k / (points - 1) as f32;
            daa += (1.0 - s as f64) * (1.0 - s as f64);
            dab += (1.0 - s as f64) * s as f64;
            dbb += (s * s) as f64;
            dax += xi as f64 * (1.0 - s as f64);
            dbx += (xi * s) as f64;
        }
        let scale = scale as f64;
        let m0 = scale * dax * dax + lambda * daa;
        let m1 = scale * dax * dbx + lambda * dab;
        let m2 = scale * dbx * dbx + lambda * dbb;
        let det = m0 * m2 - m1 * m1;
        if det == 0.0 {
            return;
        }
        let a_opt = ((m2 * dax - m1 * dbx) / det) as f32;
        let b_opt = ((m0 * dbx - m1 * dax) / det) as f32;
        if ((interval[0] - a_opt).abs() as f64) < 1e-8 && ((interval[1] - b_opt).abs() as f64) < 1e-8 {
            return;
        }
        let new_loss = loss(vector, [a_opt, b_opt], points, norm2);
        if new_loss > initial_loss {
            return;
        }
        *interval = [a_opt, b_opt];
        initial_loss = new_loss;
    }
}

/// OffHeapScalarQuantizedVectorValues.packNibbles: dimension i and
/// dimension i + half share byte i.
fn pack_nibbles(unpacked: &[u8], packed: &mut [u8]) {
    let half = packed.len();
    for i in 0..half {
        packed[i] = ((unpacked[i] as i8 as i32) << 4 | unpacked[half + i] as i8 as i32) as u8;
    }
}

/// One float field to quantize.
pub struct QuantizedField<'a> {
    pub number: i32,
    pub similarity: u8,
    pub dims: u32,
    /// (doc, little-endian floats) in docID order
    pub vectors: &'a [(i32, Vec<u8>)],
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// The .vemq and .veq of a flushed segment under `suffix`: the writer's
/// constructor writes both headers; flush quantizes each field against the
/// mean of its vectors (FieldWriter.addValue summed them in docID order)
/// and writes its metadata; finish writes the end marker and the footers.
pub fn build_scalar_quantized(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[QuantizedField],
    encoding: ScalarEncoding,
    max_doc: i32,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut meta = Output::new();
    let mut data = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    data.write_index_header(VECTOR_DATA_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    for f in fields {
        if f.similarity == COSINE {
            return Err("quantizing vectors under the COSINE similarity function is not supported".into());
        }
        let dims = f.dims as usize;
        let vectors: Vec<Vec<f32>> = f.vectors.iter().map(|(_, b)| floats(b)).collect();
        let mut sums = vec![0f32; dims];
        for v in &vectors {
            for (s, x) in sums.iter_mut().zip(v) {
                *s += x;
            }
        }
        let count = vectors.len();
        let mut centroid = vec![0f32; dims];
        if count > 0 {
            for (c, s) in centroid.iter_mut().zip(&sums) {
                *c = s / count as f32;
            }
        }
        // writeField: the vectors, aligned to a float
        let offset = align(&mut data, 4);
        let discrete = encoding.discrete_dimensions(dims);
        let mut scratch = vec![0u8; discrete];
        let mut packed = vec![0u8; encoding.doc_packed_length(discrete)];
        for v in &vectors {
            let mut v = v.clone();
            let r = scalar_quantize(f.similarity, &mut v, &mut scratch, encoding.bits(), &centroid);
            let bytes: &[u8] = match encoding {
                ScalarEncoding::SevenBit => &scratch,
                ScalarEncoding::PackedNibble => {
                    pack_nibbles(&scratch, &mut packed);
                    &packed
                }
            };
            data.write_bytes(bytes);
            data.write_le_i32(r.lower_interval.to_bits() as i32);
            data.write_le_i32(r.upper_interval.to_bits() as i32);
            data.write_le_i32(r.additional_correction.to_bits() as i32);
            data.write_le_i32(r.quantized_component_sum);
        }
        let length = data.len() - offset;
        let centroid_dp = if count > 0 { dot_product(&centroid, &centroid) } else { 0.0 };
        // writeMeta
        meta.write_le_i32(f.number);
        meta.write_le_i32(ENCODING_FLOAT32);
        meta.write_le_i32(f.similarity as i32);
        meta.write_vint(f.dims);
        meta.write_vlong(offset);
        meta.write_vlong(length);
        meta.write_vint(count as u32);
        if count > 0 {
            meta.write_vint(encoding.wire_number());
            for c in &centroid {
                meta.write_bytes(&c.to_le_bytes());
            }
            meta.write_le_i32(centroid_dp.to_bits() as i32);
        }
        write_stored_meta(&mut meta, &mut data, f.vectors.iter().map(|(d, _)| *d).collect(), max_doc);
    }
    meta.write_le_i32(-1);
    meta.write_footer();
    data.write_footer();
    Ok((meta.buf, data.buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(ScalarEncoding::SevenBit.discrete_dimensions(3), 3);
        assert_eq!(ScalarEncoding::SevenBit.doc_packed_length(3), 3);
        assert_eq!(ScalarEncoding::PackedNibble.discrete_dimensions(3), 4);
        assert_eq!(ScalarEncoding::PackedNibble.doc_packed_length(4), 2);
    }

    #[test]
    fn quantizes_into_the_interval() {
        let centroid = [0.0f32; 4];
        let mut v = [0.1f32, -0.4, 0.25, 0.9];
        let mut dest = [0u8; 4];
        let r = scalar_quantize(1, &mut v, &mut dest, 7, &centroid);
        assert!(r.lower_interval <= -0.4 && r.upper_interval >= 0.9 - 1e-6 || r.lower_interval < r.upper_interval);
        assert!(dest.iter().all(|&q| q <= 127));
        assert_eq!(r.quantized_component_sum, dest.iter().map(|&q| q as i32).sum::<i32>());
    }
}
