// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   script/field/vectors/{DenseVector,KnnDenseVector,BinaryDenseVector,
//     ByteKnnDenseVector,ByteBinaryDenseVector,BitKnnDenseVector,
//     BitBinaryDenseVector}.java
//   script/field/vectors/{DenseVectorDocValuesField,
//     KnnDenseVectorDocValuesField,BinaryDenseVectorDocValuesField,
//     BFloat16BinaryDenseVectorDocValuesField,
//     BitKnnDenseVectorDocValuesField,
//     BitBinaryDenseVectorDocValuesField}.java
//   index/mapper/vectors/{DenseVectorScriptDocValues,VectorEncoderDecoder,
//     VectorDVLeafFieldData,DenormalizedCosineFloatVectorValues}.java
// and libs/simdvec/src/main/java/org/elasticsearch/simdvec/
//   {ESVectorUtil,internal/vectorization/DefaultESVectorUtilSupport}.java
//     (ipByteBit, ipFloatBit, andBitCount)

//! A dense_vector field as scripts read it: doc[field] (its
//! DenseVectorScriptDocValues), field(field) (a DenseVectorDocValuesField)
//! and the document's DenseVector, or DenseVector.EMPTY without one.
//!
//! JVM artifact: the doc values fields decode into an array they reuse
//! across documents (BinaryDenseVector.getVector hands that array out,
//! KnnDenseVector copies it); here each vector is decoded on its own, and
//! getVector returns a fresh array.

use es_data::mapping::dense_vector::ElementType;
use painless::{Cause, Prim, Value as PValue};
use std::cell::RefCell;
use std::rc::Rc;

/// DenseVectorScriptDocValues.MISSING_VECTOR_FIELD_MESSAGE
pub(crate) const MISSING_DOC_VALUE: &str = "A document doesn't have a value for a vector field!";

pub(crate) const DOC_VALUES_CLASS: &str = "org.elasticsearch.index.mapper.vectors.DenseVectorScriptDocValues";
pub(crate) const FIELD_CLASS: &str = "org.elasticsearch.script.field.vectors.DenseVectorDocValuesField";

/// The DenseVector a field's documents read as (VectorDVLeafFieldData's
/// getScriptFieldFactory): an indexed field's from its vector values, the
/// others' from their binary doc values
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Knn,
    Binary,
    /// a non-indexed bfloat16 field (BFloat16BinaryDenseVectorDocValuesField):
    /// a BinaryDenseVector over two bytes a value
    BFloat16Binary,
    ByteKnn,
    ByteBinary,
    /// a bit vector: its dims / 8 bytes (BitKnnDenseVector,
    /// BitBinaryDenseVector)
    BitKnn,
    BitBinary,
}

impl Kind {
    pub(crate) fn of(element: ElementType, indexed: bool) -> Kind {
        match (element, indexed) {
            (ElementType::Float | ElementType::Bfloat16, true) => Kind::Knn,
            (ElementType::Float, false) => Kind::Binary,
            (ElementType::Bfloat16, false) => Kind::BFloat16Binary,
            (ElementType::Byte, true) => Kind::ByteKnn,
            (ElementType::Byte, false) => Kind::ByteBinary,
            (ElementType::Bit, true) => Kind::BitKnn,
            (ElementType::Bit, false) => Kind::BitBinary,
        }
    }

    pub(crate) fn field_class(self) -> &'static str {
        match self {
            Kind::Knn => "org.elasticsearch.script.field.vectors.KnnDenseVectorDocValuesField",
            Kind::Binary => "org.elasticsearch.script.field.vectors.BinaryDenseVectorDocValuesField",
            Kind::BFloat16Binary => "org.elasticsearch.script.field.vectors.BFloat16BinaryDenseVectorDocValuesField",
            Kind::ByteKnn => "org.elasticsearch.script.field.vectors.ByteKnnDenseVectorDocValuesField",
            Kind::ByteBinary => "org.elasticsearch.script.field.vectors.ByteBinaryDenseVectorDocValuesField",
            Kind::BitKnn => "org.elasticsearch.script.field.vectors.BitKnnDenseVectorDocValuesField",
            Kind::BitBinary => "org.elasticsearch.script.field.vectors.BitBinaryDenseVectorDocValuesField",
        }
    }

    pub(crate) fn vector_class(self) -> &'static str {
        match self {
            Kind::Knn => "org.elasticsearch.script.field.vectors.KnnDenseVector",
            Kind::Binary | Kind::BFloat16Binary => "org.elasticsearch.script.field.vectors.BinaryDenseVector",
            Kind::ByteKnn => "org.elasticsearch.script.field.vectors.ByteKnnDenseVector",
            Kind::ByteBinary => "org.elasticsearch.script.field.vectors.ByteBinaryDenseVector",
            Kind::BitKnn => "org.elasticsearch.script.field.vectors.BitKnnDenseVector",
            Kind::BitBinary => "org.elasticsearch.script.field.vectors.BitBinaryDenseVector",
        }
    }

    fn bytes(self) -> bool {
        matches!(self, Kind::ByteKnn | Kind::ByteBinary | Kind::BitKnn | Kind::BitBinary)
    }

    fn bits(self) -> bool {
        matches!(self, Kind::BitKnn | Kind::BitBinary)
    }
}

/// A document's DenseVector: its values and magnitude
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptVector {
    kind: Kind,
    floats: Vec<f32>,
    bytes: Vec<i8>,
    magnitude: f32,
}

impl ScriptVector {
    /// The vector of a document's bytes as the field keeps them: an
    /// indexed float field's values (denormalized under cosine, with the
    /// magnitude doc value DenormalizedCosineFloatVectorValues read: 1
    /// when the document has none), an indexed byte field's values, or a
    /// binary doc value with the magnitude after the values
    /// (VectorEncoderDecoder: a little-endian float after float and
    /// bfloat16 values, a big-endian one after byte and bit values). A
    /// bit vector of `dims` dimensions keeps dims / 8 bytes.
    pub(crate) fn decode(kind: Kind, dims: usize, raw: &[u8], cosine_magnitude: Option<f32>) -> ScriptVector {
        let dims = if kind.bits() { dims / 8 } else { dims };
        let le_floats = |n: usize| -> Vec<f32> {
            raw[..(n * 4).min(raw.len())].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
        };
        let trailing_le = || match raw.len().checked_sub(4) {
            Some(at) => f32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]),
            None => 0.0,
        };
        let bytes = || -> Vec<i8> { raw[..dims.min(raw.len())].iter().map(|&b| b as i8).collect() };
        let (floats, bytes, magnitude) = match kind {
            Kind::Knn => {
                let floats = le_floats(dims);
                let magnitude = cosine_magnitude.unwrap_or_else(|| float_magnitude(&floats));
                (floats, Vec::new(), magnitude)
            }
            Kind::Binary => (le_floats(dims), Vec::new(), trailing_le()),
            Kind::BFloat16Binary => {
                let floats = raw[..(dims * 2).min(raw.len())]
                    .chunks_exact(2)
                    .map(|c| f32::from_bits((u16::from_le_bytes([c[0], c[1]]) as u32) << 16))
                    .collect();
                (floats, Vec::new(), trailing_le())
            }
            Kind::ByteKnn => {
                let bytes = bytes();
                let magnitude = byte_magnitude(&bytes);
                (Vec::new(), bytes, magnitude)
            }
            // BitKnnDenseVector.getMagnitude: DenseVector.getBitMagnitude,
            // the square root of the bits set
            Kind::BitKnn => {
                let bytes = bytes();
                let magnitude = (bytes.iter().map(|&b| b.count_ones()).sum::<u32>() as f64).sqrt() as f32;
                (Vec::new(), bytes, magnitude)
            }
            Kind::ByteBinary | Kind::BitBinary => {
                let magnitude = match raw.get(dims..dims + 4) {
                    Some(m) => f32::from_be_bytes([m[0], m[1], m[2], m[3]]),
                    None => 0.0,
                };
                (Vec::new(), bytes(), magnitude)
            }
        };
        ScriptVector { kind, floats, bytes, magnitude }
    }

    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    /// getDims (a bit vector's: eight a byte)
    fn dims(&self) -> usize {
        if self.kind.bits() {
            self.bytes.len() * 8
        } else if self.kind.bytes() {
            self.bytes.len()
        } else {
            self.floats.len()
        }
    }

    /// getVector: the values as floats (a byte vector's widened)
    fn vector(&self) -> Vec<f32> {
        if self.kind.bytes() {
            self.bytes.iter().map(|&b| b as f32).collect()
        } else {
            self.floats.clone()
        }
    }
}

fn illegal(message: impl Into<String>) -> Cause {
    Cause::new("illegal_argument_exception", message)
}

fn unsupported(message: impl Into<String>) -> Cause {
    Cause::new("unsupported_operation_exception", message)
}

fn float_array(values: Vec<f32>) -> PValue {
    PValue::PrimArray(Prim::Float, Rc::new(RefCell::new(values.into_iter().map(PValue::Float).collect())))
}

/// DenseVector.getMagnitude(float[]): the square root of the float dot
/// product
pub(crate) fn float_magnitude(v: &[f32]) -> f32 {
    use core_codec_lucene::vector_util::{dot_product_with, Reduction};
    (dot_product_with(v, v, Reduction::Compiled) as f64).sqrt() as f32
}

/// DenseVector.getMagnitude(byte[], dims): the square root of the int sum
/// of squares
fn byte_magnitude(v: &[i8]) -> f32 {
    (v.iter().map(|&e| e as i32 * e as i32).sum::<i32>() as f64).sqrt() as f32
}

/// DenseVector.getMagnitude(List): float squares summed in a double
fn list_magnitude(q: &[f32]) -> f32 {
    q.iter().map(|&e| (e * e) as f64).sum::<f64>().sqrt() as f32
}

/// ESVectorUtil.dotProduct(float[], float[])
fn float_dot(a: &[f32], b: &[f32]) -> f32 {
    core_codec_lucene::vector_util::dot_product_with(a, b, core_codec_lucene::vector_util::Reduction::Compiled)
}

/// ESVectorUtil.ipFloatByte: the float query against the widened bytes
fn float_byte_dot(q: &[f32], v: &[i8]) -> f32 {
    let widened: Vec<f32> = v.iter().map(|&b| b as f32).collect();
    float_dot(q, &widened)
}

/// A query vector of the Object overloads (DenseVector.dotProduct(Object)
/// and the like): a float[], a List of numbers, or a byte[]
enum Query {
    Floats(Vec<f32>),
    /// a List's numbers: floatValue and intValue of each
    List(Vec<f32>, Vec<i32>),
    Bytes(Vec<i8>),
}

impl Query {
    fn len(&self) -> usize {
        match self {
            Query::Floats(q) | Query::List(q, _) => q.len(),
            Query::Bytes(q) => q.len(),
        }
    }
}

/// Number.floatValue and intValue of a List's element (a non-number fails
/// the List<Number> cast)
fn number(v: &PValue) -> Result<(f32, i32), Cause> {
    Ok(match v {
        PValue::Byte(x) => (*x as f32, *x as i32),
        PValue::Short(x) => (*x as f32, *x as i32),
        PValue::Int(x) => (*x as f32, *x),
        PValue::Long(x) => (*x as f32, *x as i32),
        PValue::Float(x) => (*x, *x as i32),
        PValue::Double(x) => (*x as f32, *x as i32),
        PValue::Null => {
            return Err(Cause::new(
                "null_pointer_exception",
                "Cannot invoke \"java.lang.Number.floatValue()\" because the return value of \"java.util.List.get(int)\" is null",
            ))
        }
        other => {
            let c = other.class_name();
            return Err(painless::value::class_cast(format!(
                "class {c} cannot be cast to class java.lang.Number ({c} and java.lang.Number are in module java.base of loader 'bootstrap')"
            )));
        }
    })
}

fn query(q: &PValue) -> Result<Query, Cause> {
    Ok(match q {
        PValue::PrimArray(Prim::Float, items) => Query::Floats(items.borrow().iter().map(|x| x.as_f32().unwrap_or(0.0)).collect()),
        PValue::PrimArray(Prim::Byte, items) => Query::Bytes(items.borrow().iter().map(|x| x.as_i32().unwrap_or(0) as i8).collect()),
        PValue::List(items) => {
            let (floats, ints) = items.borrow().iter().map(number).collect::<Result<Vec<_>, _>>()?.into_iter().unzip();
            Query::List(floats, ints)
        }
        other => return Err(painless::dense_vector::bad_query_vector(other)),
    })
}

/// A DenseVector's method (DenseVector.EMPTY is Painless's own); None
/// when the class has no such method
pub(crate) fn vector_call(v: &ScriptVector, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
    Some(match (name, args.len()) {
        ("isEmpty", 0) => Ok(PValue::Bool(false)),
        ("size", 0) => Ok(PValue::Int(1)),
        ("getMagnitude", 0) => Ok(PValue::Float(v.magnitude)),
        ("getVector", 0) => Ok(float_array(v.vector())),
        ("getDims", 0) => Ok(PValue::Int(v.dims() as i32)),
        ("dotProduct" | "l1Norm" | "l2Norm" | "cosineSimilarity", 1) => function(v, name, &args[0]).map(PValue::Double),
        _ => return None,
    })
}

/// Object.toString of a document's DenseVector: its class and an
/// identity hash
pub(crate) fn identity_string(class: &str, handle: u64) -> String {
    // (an identity hash: 31 bits, from the handle's bits mixed)
    let mixed = handle.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    format!("{class}@{:x}", (mixed >> 33) as u32)
}

/// The Object overloads: the query's class picks the overload, its
/// length is checked against getDims
fn function(v: &ScriptVector, name: &str, q: &PValue) -> Result<f64, Cause> {
    let q = query(q)?;
    if v.kind.bits() {
        // BitKnnDenseVector and BitBinaryDenseVector.checkDimensions: the
        // query's elements against the vector's bytes, both counted in bits
        if q.len() != v.bytes.len() {
            return Err(illegal(format!(
                "The query vector has a different number of dimensions [{}] than the document vectors [{}].",
                q.len() * 8,
                v.bytes.len() * 8
            )));
        }
        return bit_vector_function(v, name, &q);
    }
    if q.len() != v.dims() {
        return Err(illegal(format!(
            "The query vector has a different number of dimensions [{}] than the document vectors [{}].",
            q.len(),
            v.dims()
        )));
    }
    if v.kind.bytes() {
        byte_vector_function(v, name, &q)
    } else {
        float_vector_function(v, name, &q)
    }
}

/// KnnDenseVector and BinaryDenseVector (the same sums: the binary ones
/// loop over the query, which has the vector's length)
fn float_vector_function(v: &ScriptVector, name: &str, q: &Query) -> Result<f64, Cause> {
    let d = &v.floats;
    Ok(match (name, q) {
        ("dotProduct", Query::Floats(q)) => float_dot(d, q) as f64,
        ("dotProduct", Query::List(q, _)) => d.iter().zip(q).map(|(a, b)| (a * b) as f64).sum(),
        ("l1Norm", Query::Floats(q) | Query::List(q, _)) => d.iter().zip(q).map(|(a, b)| (a - b).abs() as f64).sum(),
        ("l2Norm", Query::Floats(q)) => {
            let square: f32 = core_codec_lucene::vector_util::square_distance_with(d, q, core_codec_lucene::vector_util::Reduction::Compiled);
            (square as f64).sqrt()
        }
        ("l2Norm", Query::List(q, _)) => d.iter().zip(q).map(|(a, b)| ((a - b) as f64) * ((a - b) as f64)).sum::<f64>().sqrt(),
        ("cosineSimilarity", Query::Floats(q)) => float_dot(d, q) as f64 / (float_magnitude(q) * v.magnitude) as f64,
        ("cosineSimilarity", Query::List(q, _)) => {
            let dot: f64 = d.iter().zip(q).map(|(a, b)| (a * b) as f64).sum();
            dot / (list_magnitude(q) * v.magnitude) as f64
        }
        ("dotProduct", Query::Bytes(_)) => return Err(unsupported("use [double dotProduct(float[] queryVector)] instead")),
        ("l1Norm", Query::Bytes(_)) => return Err(unsupported("use [double l1Norm(float[] queryVector)] instead")),
        ("l2Norm", Query::Bytes(_)) => return Err(unsupported("use [double l2Norm(float[] queryVector)] instead")),
        (_, Query::Bytes(_)) => {
            return Err(unsupported("use [double cosineSimilarity(float[] queryVector, boolean normalizeQueryVector)] instead"))
        }
        _ => unreachable!("the four vector functions"),
    })
}

/// ByteKnnDenseVector and ByteBinaryDenseVector: int sums (wrapping, as
/// Java's ints do) over bytes and a List's intValues
fn byte_vector_function(v: &ScriptVector, name: &str, q: &Query) -> Result<f64, Cause> {
    let d = &v.bytes;
    let int_sum = |f: &dyn Fn(i32, i32) -> i32, q: &[i32]| -> i32 {
        d.iter().zip(q).fold(0i32, |acc, (&a, &b)| acc.wrapping_add(f(a as i32, b)))
    };
    let widen = |q: &[i8]| -> Vec<i32> { q.iter().map(|&b| b as i32).collect() };
    let dot = |a: i32, b: i32| a.wrapping_mul(b);
    let abs = |a: i32, b: i32| a.wrapping_sub(b).wrapping_abs();
    let square = |a: i32, b: i32| {
        let diff = a.wrapping_sub(b);
        diff.wrapping_mul(diff)
    };
    Ok(match (name, q) {
        ("dotProduct", Query::Bytes(q)) => int_sum(&dot, &widen(q)) as f64,
        ("dotProduct", Query::List(_, q)) => int_sum(&dot, q) as f64,
        ("dotProduct", Query::Floats(q)) => float_byte_dot(q, d) as f64,
        ("l1Norm", Query::Bytes(q)) => int_sum(&abs, &widen(q)) as f64,
        ("l1Norm", Query::List(_, q)) => int_sum(&abs, q) as f64,
        ("l1Norm", Query::Floats(_)) => return Err(unsupported("use [int l1Norm(byte[] queryVector)] instead")),
        ("l2Norm", Query::Bytes(q)) => (int_sum(&square, &widen(q)) as f64).sqrt(),
        ("l2Norm", Query::List(_, q)) => (int_sum(&square, q) as f64).sqrt(),
        ("l2Norm", Query::Floats(_)) => return Err(unsupported("use [double l2Norm(byte[] queryVector)] instead")),
        ("cosineSimilarity", Query::Bytes(q)) => {
            // cosineSimilarity(byte[]): the query's magnitude by
            // DenseVector.getMagnitude(byte[])
            let q_magnitude = (int_sum_squares(q) as f64).sqrt() as f32;
            int_sum(&dot, &widen(q)) as f64 / (q_magnitude * v.magnitude) as f64
        }
        ("cosineSimilarity", Query::List(f, q)) => int_sum(&dot, q) as f64 / (list_magnitude(f) * v.magnitude) as f64,
        ("cosineSimilarity", Query::Floats(q)) => float_byte_dot(q, d) as f64 / (float_magnitude(q) * v.magnitude) as f64,
        _ => unreachable!("the four vector functions"),
    })
}

/// BitKnnDenseVector and BitBinaryDenseVector: l1Norm is the hamming
/// distance and l2Norm its square root; dotProduct counts the bits a byte
/// query shares (ipByteBit for a query of a byte a dimension), or sums a
/// float query's values where the bits are set; cosineSimilarity and a
/// List's dotProduct are refused. The float overloads of l1Norm and l2Norm
/// are the byte vectors'.
fn bit_vector_function(v: &ScriptVector, name: &str, q: &Query) -> Result<f64, Cause> {
    let d = &v.bytes;
    let hamming = |q: &Query| -> Result<i32, Cause> {
        match q {
            Query::Bytes(q) => core_codec_lucene::vector_util::xor_bit_count(q, d).map_err(illegal),
            Query::List(_, q) => Ok(bit_hamming_list(q, d)),
            Query::Floats(_) => unreachable!("the float overloads are refused first"),
        }
    };
    Ok(match (name, q) {
        ("cosineSimilarity", _) => return Err(unsupported("cosineSimilarity is not supported for bit vectors.")),
        ("dotProduct", Query::List(..)) => return Err(unsupported("dotProduct is not supported for bit vectors.")),
        ("dotProduct", Query::Bytes(q)) => bit_byte_dot_product(q, d).map_err(illegal)? as f64,
        ("dotProduct", Query::Floats(q)) => ip_float_bit(q, d).map_err(illegal)? as f64,
        ("l1Norm", Query::Floats(_)) => return Err(unsupported("use [int l1Norm(byte[] queryVector)] instead")),
        ("l2Norm", Query::Floats(_)) => return Err(unsupported("use [double l2Norm(byte[] queryVector)] instead")),
        ("l1Norm", q) => hamming(q)? as f64,
        ("l2Norm", q) => (hamming(q)? as f64).sqrt(),
        _ => unreachable!("the four vector functions"),
    })
}

/// ByteKnnDenseVector.hamming(List): each intValue XOR the byte, its low
/// eight bits counted
pub(crate) fn bit_hamming_list(q: &[i32], d: &[i8]) -> i32 {
    q.iter().zip(d).map(|(&a, &b)| ((a ^ b as i32) & 0xFF).count_ones() as i32).sum()
}

/// BitKnnDenseVector.dotProduct(byte[]): a query of the vector's length is
/// a bit vector (andBitCount), any other a byte a dimension (ipByteBit)
pub(crate) fn bit_byte_dot_product(q: &[i8], d: &[i8]) -> Result<i32, String> {
    if q.len() == d.len() {
        return Ok(q.iter().zip(d).map(|(&a, &b)| (a & b).count_ones() as i32).sum());
    }
    if q.len() != d.len() * 8 {
        return Err(format!("vector dimensions incompatible: {}!= 8 x {}", q.len(), d.len()));
    }
    // DefaultESVectorUtilSupport.ipByteBitImpl: the query's bytes where the
    // bit is set, most significant bit first
    let mut acc = 0i32;
    for (i, &mask) in d.iter().enumerate() {
        for j in 0..8 {
            acc = acc.wrapping_add(q[i * 8 + j] as i32 * ((mask as i32 >> (7 - j)) & 1));
        }
    }
    Ok(acc)
}

/// ESVectorUtil.ipFloatBit: the query's floats where the bit is set, most
/// significant bit first, in the four fused multiply-add accumulators of
/// DefaultESVectorUtilSupport.ipFloatBitImpl
pub(crate) fn ip_float_bit(q: &[f32], d: &[i8]) -> Result<f32, String> {
    if q.len() != d.len() * 8 {
        return Err(format!("vector dimensions incompatible: {}!= 8 x {}", q.len(), d.len()));
    }
    let mut acc = [0f32; 4];
    for (i, &mask) in d.iter().enumerate() {
        for j in 0..8 {
            let bit = ((mask as i32 >> (7 - j)) & 1) as f32;
            acc[j % 4] = q[i * 8 + j].mul_add(bit, acc[j % 4]);
        }
    }
    Ok(acc[0] + acc[1] + acc[2] + acc[3])
}

fn int_sum_squares(q: &[i8]) -> i32 {
    q.iter().map(|&b| b as i32 * b as i32).sum()
}

/// A method of DenseVectorScriptDocValues (doc[field]) over the document's
/// vector, if it has one; None when the class has no such method
pub(crate) fn doc_values_call(v: Option<&ScriptVector>, name: &str, args: &[PValue]) -> Option<Result<PValue, Cause>> {
    let missing = || Err(illegal(MISSING_DOC_VALUE));
    let get = || {
        Err(unsupported("accessing a vector field's value through 'get' or 'value' is not supported, use 'vectorValue' or 'magnitude' instead."))
    };
    Some(match (name, args.len()) {
        ("getVectorValue", 0) => v.map_or_else(missing, |v| Ok(float_array(v.vector()))),
        ("getMagnitude", 0) => v.map_or_else(missing, |v| Ok(PValue::Float(v.magnitude))),
        ("size", 0) => Ok(PValue::Int(v.map_or(0, |_| 1))),
        ("isEmpty", 0) => Ok(PValue::Bool(v.is_none())),
        ("get" | "[get]", 1) => get(),
        // AbstractList's iterator: get(0) of a document with a vector
        ("[iterator]", 0) => match v {
            Some(_) => get(),
            None => Ok(PValue::list(Vec::new())),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floats(v: &[f32]) -> PValue {
        float_array(v.to_vec())
    }

    #[test]
    fn decodes_the_magnitude_where_each_layout_keeps_it() {
        let mut raw: Vec<u8> = [3.0f32, 4.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        raw.extend(7.5f32.to_le_bytes());
        assert_eq!(ScriptVector::decode(Kind::Binary, 2, &raw, None).magnitude, 7.5);
        assert_eq!(ScriptVector::decode(Kind::Knn, 2, &raw[..8], None).magnitude, 5.0);
        assert_eq!(ScriptVector::decode(Kind::Knn, 2, &raw[..8], Some(2.0)).magnitude, 2.0);
        let mut bytes = vec![3u8, 4];
        bytes.extend(6.25f32.to_be_bytes());
        assert_eq!(ScriptVector::decode(Kind::ByteBinary, 2, &bytes, None).magnitude, 6.25);
        assert_eq!(ScriptVector::decode(Kind::ByteKnn, 2, &bytes[..2], None).magnitude, 5.0);
    }

    #[test]
    fn the_object_overloads_dispatch_on_the_query_class() {
        let raw: Vec<u8> = [1.0f32, 2.0, 3.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        let v = ScriptVector::decode(Kind::Knn, 3, &raw, None);
        let list = PValue::list(vec![PValue::Int(4), PValue::Int(5), PValue::Int(6)]);
        for q in [floats(&[4.0, 5.0, 6.0]), list] {
            assert!(matches!(vector_call(&v, "dotProduct", &[q.clone()]), Some(Ok(PValue::Double(x))) if x == 32.0));
            assert!(matches!(vector_call(&v, "l1Norm", &[q]), Some(Ok(PValue::Double(x))) if x == 9.0));
        }
        let Some(Err(c)) = vector_call(&v, "dotProduct", &[floats(&[1.0])]) else { panic!("a dimension mismatch") };
        assert_eq!(c.reason.as_deref().unwrap_or(""), "The query vector has a different number of dimensions [1] than the document vectors [3].");
        let Some(Err(c)) = vector_call(&v, "l1Norm", &[PValue::str("x")]) else { panic!("a bad query") };
        assert_eq!(c.reason.as_deref().unwrap_or(""), "Cannot use vector [x] with class [java.lang.String] as query vector");
    }

    #[test]
    fn bit_vectors_count_bits() {
        // 146_dense_vector_bit_basic's documents 2 and 3, 40 dimensions
        let doc2: Vec<u8> = [-1i8, 115, -3, 4, -128].iter().map(|&b| b as u8).collect();
        let doc3: Vec<i8> = vec![2, 18, -5, 0, -124];
        let v = ScriptVector::decode(Kind::BitKnn, 40, &doc2, None);
        assert_eq!(v.dims(), 40);
        assert_eq!(v.magnitude, (22f64).sqrt() as f32);
        let query = PValue::list([0, 111, -13, 14, -124].iter().map(|&x| PValue::Int(x)).collect());
        assert!(matches!(vector_call(&v, "l1Norm", &[query.clone()]), Some(Ok(PValue::Double(x))) if x == 17.0));
        assert!(matches!(vector_call(&v, "l2Norm", &[query.clone()]), Some(Ok(PValue::Double(x))) if x == (17f64).sqrt()));
        let Some(Err(c)) = vector_call(&v, "dotProduct", &[query]) else { panic!("refused") };
        assert_eq!(c.reason.as_deref().unwrap_or(""), "dotProduct is not supported for bit vectors.");
        let Some(Err(c)) = vector_call(&v, "l1Norm", &[floats(&[1.0])]) else { panic!("a dimension mismatch") };
        assert_eq!(c.reason.as_deref().unwrap_or(""), "The query vector has a different number of dimensions [8] than the document vectors [40].");
        // a binary doc value keeps the magnitude after the bytes
        let mut raw = doc2.clone();
        raw.extend(4.5f32.to_be_bytes());
        assert_eq!(ScriptVector::decode(Kind::BitBinary, 40, &raw, None).magnitude, 4.5);
        let bytes: Vec<i8> =
            vec![12, -34, 56, -78, 90, 12, 34, -56, 78, -90, 23, -45, 67, -89, 12, 34, 56, 78, 90, -12, 34, -56, 78, -90, 23, -45, 67, -89, 12, -34, 56, -78, 90, -12, 34, -56, 78, 90, 23, -45];
        assert_eq!(bit_byte_dot_product(&bytes, &doc3), Ok(415));
        assert_eq!(bit_byte_dot_product(&doc3, &doc3), Ok(12));
        assert_eq!(bit_byte_dot_product(&[1, 2], &doc3), Err("vector dimensions incompatible: 2!= 8 x 5".to_string()));
        let q: Vec<f32> = vec![
            0.23, 1.45, 3.67, 4.89, -0.56, 2.34, 3.21, 1.78, -2.45, 0.98, -0.12, 3.45, 4.56, 2.78, 1.23, 0.67, 3.89, 4.12, -2.34, 1.56,
            0.78, 3.21, 4.12, 2.45, -1.67, 0.34, -3.45, 4.56, -2.78, 1.23, -0.67, 3.89, -4.34, 2.12, -1.56, 0.78, -3.21, 4.45, 2.12, 1.67,
        ];
        let doc2: Vec<i8> = doc2.iter().map(|&b| b as i8).collect();
        assert!((ip_float_bit(&q, &doc2).unwrap() - 33.78).abs() < 0.01);
        assert_eq!(bit_hamming_list(&[0, 111, -13, 14, -124], &doc3), 11);
    }

    #[test]
    fn byte_vectors_refuse_float_norms() {
        let v = ScriptVector::decode(Kind::ByteKnn, 2, &[1, 2], None);
        let Some(Err(c)) = vector_call(&v, "l1Norm", &[floats(&[1.0, 1.0])]) else { panic!("refused") };
        assert_eq!((c.kind.as_str(), c.reason.as_deref().unwrap_or("")), ("unsupported_operation_exception", "use [int l1Norm(byte[] queryVector)] instead"));
        assert!(matches!(vector_call(&v, "dotProduct", &[floats(&[1.0, 1.0])]), Some(Ok(PValue::Double(x))) if x == 3.0));
    }
}
