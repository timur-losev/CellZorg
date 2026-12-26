// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   script/field/vectors/{DenseVector,KnnDenseVector,BinaryDenseVector,
//     ByteKnnDenseVector,ByteBinaryDenseVector}.java
//   script/field/vectors/{DenseVectorDocValuesField,
//     KnnDenseVectorDocValuesField,BinaryDenseVectorDocValuesField,
//     BFloat16BinaryDenseVectorDocValuesField}.java
//   index/mapper/vectors/{DenseVectorScriptDocValues,VectorEncoderDecoder,
//     VectorDVLeafFieldData,DenormalizedCosineFloatVectorValues}.java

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
}

impl Kind {
    /// None: a bit vector (BitKnnDenseVector, BitBinaryDenseVector), not
    /// served to scripts yet
    pub(crate) fn of(element: ElementType, indexed: bool) -> Option<Kind> {
        Some(match (element, indexed) {
            (ElementType::Float | ElementType::Bfloat16, true) => Kind::Knn,
            (ElementType::Float, false) => Kind::Binary,
            (ElementType::Bfloat16, false) => Kind::BFloat16Binary,
            (ElementType::Byte, true) => Kind::ByteKnn,
            (ElementType::Byte, false) => Kind::ByteBinary,
            (ElementType::Bit, _) => return None,
        })
    }

    pub(crate) fn field_class(self) -> &'static str {
        match self {
            Kind::Knn => "org.elasticsearch.script.field.vectors.KnnDenseVectorDocValuesField",
            Kind::Binary => "org.elasticsearch.script.field.vectors.BinaryDenseVectorDocValuesField",
            Kind::BFloat16Binary => "org.elasticsearch.script.field.vectors.BFloat16BinaryDenseVectorDocValuesField",
            Kind::ByteKnn => "org.elasticsearch.script.field.vectors.ByteKnnDenseVectorDocValuesField",
            Kind::ByteBinary => "org.elasticsearch.script.field.vectors.ByteBinaryDenseVectorDocValuesField",
        }
    }

    pub(crate) fn vector_class(self) -> &'static str {
        match self {
            Kind::Knn => "org.elasticsearch.script.field.vectors.KnnDenseVector",
            Kind::Binary | Kind::BFloat16Binary => "org.elasticsearch.script.field.vectors.BinaryDenseVector",
            Kind::ByteKnn => "org.elasticsearch.script.field.vectors.ByteKnnDenseVector",
            Kind::ByteBinary => "org.elasticsearch.script.field.vectors.ByteBinaryDenseVector",
        }
    }

    fn bytes(self) -> bool {
        matches!(self, Kind::ByteKnn | Kind::ByteBinary)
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
    /// bfloat16 values, a big-endian one after byte values).
    pub(crate) fn decode(kind: Kind, dims: usize, raw: &[u8], cosine_magnitude: Option<f32>) -> ScriptVector {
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
            Kind::ByteBinary => {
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

    fn dims(&self) -> usize {
        if self.kind.bytes() {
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
    fn byte_vectors_refuse_float_norms() {
        let v = ScriptVector::decode(Kind::ByteKnn, 2, &[1, 2], None);
        let Some(Err(c)) = vector_call(&v, "l1Norm", &[floats(&[1.0, 1.0])]) else { panic!("refused") };
        assert_eq!((c.kind.as_str(), c.reason.as_deref().unwrap_or("")), ("unsupported_operation_exception", "use [int l1Norm(byte[] queryVector)] instead"));
        assert!(matches!(vector_call(&v, "dotProduct", &[floats(&[1.0, 1.0])]), Some(Ok(PValue::Double(x))) if x == 3.0));
    }
}
