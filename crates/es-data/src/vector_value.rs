// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (parseBinaryDocValuesVectorAndIndex, parseKnnVectorAndIndex, createKnnVectorField,
//     isNormalized, isUnitVector, VectorSimilarity.vectorSimilarityFunction,
//     checkDimensionExceeded, checkDimensionMatches,
//     ElementType.vectorLength / dims, Element.parseDimensionCount / checkVectorBounds /
//     checkNanAndInfinite, ByteElement, FloatElement, BFloat16Element and BitElement:
//     parseKnnVector, parseVectorArray, parseEncodedVector, parseBase64EncodedVector,
//     parseDimensionCount, checkVectorErrors, checkVectorMagnitude, appendErrorElements,
//     computeSquaredMagnitude, createByteBuffer, writeValues, readValue,
//     syntheticVectorsLoader, IndexedSyntheticFieldLoader.docValuesLoader / copyVectorAsList)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DecodedVector.java
//   server/src/main/java/org/elasticsearch/search/NestedDocuments.java (loadNestedIdentity)
//   server/src/main/java/org/elasticsearch/index/query/NestedQueryBuilder.java (NestedInnerHitSubContext.topDocs:
//     the children of one parent)
//   server/src/main/java/org/elasticsearch/search/vectors/VectorData.java (asFloatVector, asByteVector)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedObjectMapper.java
//     (wrapSyntheticVectorsLoader, collectChildren)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (syntheticVectorsLoader:
//     the fields grouped by their nested objects)
//   server/src/main/java/org/elasticsearch/index/codec/vectors/BFloat16.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/BFloat16Support.java
//   libs/simdvec/native/src/vec/c/amd64/vec_f32_1.cpp (vec_dotf32)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (SparseVectorSyntheticFieldLoader:
//     the term vectors, the _field_names exists query, copyAsMap)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (vectorEmbeddingFields)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (syntheticVectorsLoader)
//
// The value of an unindexed dense_vector field (index: false) in a
// document: a JSON array of numbers or an encoded string (base64, or hex
// for byte and bit elements), checked against the mapping's dimension
// count, and stored as one BINARY doc value - the elements (floats
// little-endian, bfloat16 values little-endian, bytes as they are) and the
// vector's magnitude as a float (little-endian after floats and bfloat16,
// big-endian after bytes: the byte buffer's order, which only the float
// elements set). Fetching reads the doc value back into the list of values
// the source shows. A knn query's vector is resolved against the field
// the same way (Element.resolveAndValidate): decoded, checked, and a
// cosine float query normalized.
//
// The value of an indexed field (index: true) is checked against the
// field's similarity too and becomes the vector of the field's vector index
// (KnnFloatVectorField, KnnByteVectorField); a float vector under the
// cosine similarity is stored normalized, its length in the float doc
// value `<field>._magnitude`, unless it is a unit vector already.
// Fetching reads the vector back from the vector index, multiplied by the
// magnitude when the document has one.
//
// The magnitude is (float) sqrt of the vector's dot product with itself.
// For float elements Elasticsearch computes that product with its native
// vector library where the host has one; the summation order of the AVX2
// tier (x86-64 without AVX-512) is reproduced here, so a stored magnitude
// matches the bytes such a node writes to the last bit. Hosts that run the
// AVX-512 tier or the ARM library sum in another order and can differ in
// the last bit.
//
// JVM artifacts not carried over: the ByteBuffer cursor and VectorData
// wrapper; the vector is a Vec and its bytes are written in one pass.

use std::collections::HashMap;

use core_codec_lucene::reader::{BoxErr, SegmentHandle};

use crate::document::{failed_to_parse, java_parse_float, DocError};
use crate::java_codec::{base64_decode, is_hex_digit, latin1, parse_hex};
use crate::java_fmt::java_float;
use crate::json::{JVal, Node};
use crate::mapping::dense_vector::{DenseVector, ElementType, VectorSimilarity};
use crate::mapping::{LeafKind, Mapping};

/// DenseVectorFieldMapper.COSINE_MAGNITUDE_FIELD_SUFFIX
pub const COSINE_MAGNITUDE_FIELD_SUFFIX: &str = "._magnitude";

/// The vector an indexed dense_vector field indexes: its bytes as the
/// vector index stores them (little-endian floats, or bytes) and, for a
/// float vector the cosine similarity normalized, the length it had.
pub(crate) struct KnnValue {
    pub data: Vec<u8>,
    pub magnitude: Option<f32>,
}

/// Element.isUnitVector; BFloat16Element is more lenient
fn is_unit_vector(element: ElementType, squared_magnitude: f32) -> bool {
    let tolerance = if element == ElementType::Bfloat16 { 0.02 } else { 1e-3 };
    (squared_magnitude - 1.0).abs() < tolerance
}

/// VectorSimilarity.vectorSimilarityFunction for an index created on this
/// version (after NORMALIZE_COSINE): the VectorSimilarityFunction ordinal
/// (EUCLIDEAN 0, DOT_PRODUCT 1, COSINE 2, MAXIMUM_INNER_PRODUCT 3).
pub fn similarity_function(similarity: VectorSimilarity, element: ElementType) -> u8 {
    match similarity {
        VectorSimilarity::L2Norm => 0,
        VectorSimilarity::Cosine if matches!(element, ElementType::Float | ElementType::Bfloat16) => 1,
        VectorSimilarity::Cosine => 2,
        VectorSimilarity::DotProduct => 1,
        VectorSimilarity::MaxInnerProduct => 3,
    }
}

/// DenseVectorFieldType.isNormalized on an index created on this version.
pub fn is_normalized(similarity: Option<VectorSimilarity>) -> bool {
    similarity == Some(VectorSimilarity::Cosine)
}

/// ElementType.vectorLength: the elements a vector of `dims` holds.
pub fn vector_length(element: ElementType, dims: usize) -> usize {
    match element {
        ElementType::Bit => dims / 8,
        _ => dims,
    }
}

/// ElementType.dims: the dimensions `vector_length` elements stand for.
fn dims_of(element: ElementType, vector_length: usize) -> usize {
    match element {
        ElementType::Bit => vector_length * 8,
        _ => vector_length,
    }
}

/// The field a value is parsed for, as the dimension checks name it.
struct Field<'a> {
    path: &'a str,
    dims: usize,
    /// DocumentParserContext.documentDescription
    doc: &'a str,
}

impl Field<'_> {
    /// checkDimensionExceeded
    fn exceeded(&self, index: usize, at: &Node) -> Result<(), DocError> {
        if index >= self.dims {
            return Err(iae_at(
                &at.location(),
                format!(
                    "The [dense_vector] field [{}] in doc [{}] has more dimensions than defined in the mapping [{}]",
                    self.path, self.doc, self.dims
                ),
            ));
        }
        Ok(())
    }

    /// checkDimensionMatches, at the array's end
    fn matches(&self, index: usize, end: &str) -> Result<(), DocError> {
        if index != self.dims {
            return Err(iae_at(
                end,
                format!(
                    "The [dense_vector] field [{}] in doc [{}] has a different number of dimensions [{index}] than defined in the mapping [{}]",
                    self.path, self.doc, self.dims
                ),
            ));
        }
        Ok(())
    }
}

/// An IllegalArgumentException where the parser stands, as DocumentParser
/// wraps it.
fn iae_at(location: &str, message: impl Into<String>) -> DocError {
    failed_to_parse(location, DocError::iae(message))
}

/// A ParsingException at a token, as DocumentParser wraps it.
fn parsing_at(node: &Node, message: impl Into<String>) -> DocError {
    failed_to_parse(&node.location(), DocError::parsing_at(node, message))
}

/// The default branch of parseKnnVector / parseDimensionCount: a token that
/// is neither an array nor a string. Formatting the message reads the
/// token's text, which an object does not have.
fn unsupported(node: &Node) -> DocError {
    let text = match &node.val {
        JVal::Str(s) => s.clone(),
        JVal::Num { raw, .. } => raw.clone(),
        JVal::Bool(b) => b.to_string(),
        JVal::Null => "null".into(),
        other => {
            let at = node.location();
            if node.expanded {
                // the object DotExpandingXContentParser makes up for a
                // dotted key below the field: its text() is refused
                return failed_to_parse(
                    &at,
                    DocError::new("illegal_state_exception", format!("Can't get text on a {} at {at}", other.token_name())),
                );
            }
            return iae_at(&at, format!("Expected text at {at} but found {}", other.token_name()));
        }
    };
    parsing_at(node, format!("Unsupported type [{}] for provided value [{text}]", node.val.token_name()))
}

/// ensureExpectedToken(VALUE_NUMBER) on an array element.
fn expect_number(item: &Node) -> Result<&str, DocError> {
    match &item.val {
        JVal::Num { raw, .. } => Ok(raw),
        other => Err(parsing_at(
            item,
            format!("Failed to parse object: expecting token of type [VALUE_NUMBER] but found [{}]", other.token_name()),
        )),
    }
}

/// The values a vector holds once parsed.
enum Values {
    Floats(Vec<f32>),
    Bytes(Vec<u8>),
}

/// DenseVectorFieldMapper.parseBinaryDocValuesVectorAndIndex for a field
/// whose dimension count is set: the binary doc value of the document's
/// vector, or the failure parsing it (wrapped as DocumentParser wraps it,
/// located where the parser stood).
pub(crate) fn binary_doc_value(path: &str, dv: &DenseVector, dims: i32, doc: &str, node: &Node) -> Result<Vec<u8>, DocError> {
    let f = Field { path, dims: dims as usize, doc };
    let element = dv.element_type;
    let values = match (&node.val, element) {
        (JVal::Arr(items), ElementType::Float | ElementType::Bfloat16) => {
            Values::Floats(parse_float_array(&f, element, None, items, &node.end_location())?.0)
        }
        (JVal::Str(s), ElementType::Float | ElementType::Bfloat16) => Values::Floats(parse_float_string(&f, element, None, s, node)?.0),
        (JVal::Arr(items), ElementType::Byte | ElementType::Bit) => {
            Values::Bytes(parse_byte_array(&f, element, items, &node.end_location())?)
        }
        (JVal::Str(s), ElementType::Byte | ElementType::Bit) => {
            // ByteElement.parseEncodedVector; the magnitude check of an
            // unindexed field (no similarity) checks nothing
            match decode(s, element, f.dims, true).map_err(|m| parsing_at(node, m))? {
                Decoded::Bytes(b) => Values::Bytes(b),
                Decoded::Floats(_) => unreachable!("byte elements decode to bytes"),
            }
        }
        _ => return Err(unsupported(node)),
    };
    Ok(encode(element, &values))
}

/// FloatElement.parseVectorArray, then checkVectorBounds and
/// checkVectorMagnitude (both at the array's end): the vector and its
/// squared magnitude, summed one element after the other.
fn parse_float_array(
    f: &Field,
    element: ElementType,
    similarity: Option<VectorSimilarity>,
    items: &[Node],
    end: &str,
) -> Result<(Vec<f32>, f32), DocError> {
    let mut vector = Vec::with_capacity(f.dims);
    let mut squared_magnitude = 0f32;
    for (index, item) in items.iter().enumerate() {
        f.exceeded(index, item)?;
        let raw = expect_number(item)?;
        let value = java_parse_float(raw)?;
        vector.push(value);
        squared_magnitude += value * value;
    }
    f.matches(items.len(), end)?;
    check_vector_bounds(element, &vector).map_err(|m| iae_at(end, m))?;
    check_float_magnitude(element, &vector, squared_magnitude, similarity).map_err(|m| iae_at(end, m))?;
    Ok((vector, squared_magnitude))
}

/// FloatElement.parseBase64EncodedVector (no hex for float elements), then
/// the checks, all at the string.
fn parse_float_string(
    f: &Field,
    element: ElementType,
    similarity: Option<VectorSimilarity>,
    s: &str,
    node: &Node,
) -> Result<(Vec<f32>, f32), DocError> {
    let vector = match decode(s, element, f.dims, false).map_err(|m| parsing_at(node, m))? {
        Decoded::Floats(v) => v,
        Decoded::Bytes(_) => unreachable!("float elements decode to floats"),
    };
    let at = node.location();
    let squared = squared_magnitude(&vector);
    check_vector_bounds(element, &vector).map_err(|m| iae_at(&at, m))?;
    check_float_magnitude(element, &vector, squared, similarity).map_err(|m| iae_at(&at, m))?;
    Ok((vector, squared))
}

/// ByteElement.parseVectorArray (BitElement: dims / 8 bytes, the checks
/// counting 8 dimensions a byte). An integer that fits an int is taken as
/// it is; anything else goes through its float value, which must have no
/// fraction.
fn parse_byte_array(f: &Field, element: ElementType, items: &[Node], end: &str) -> Result<Vec<u8>, DocError> {
    let per_element = dims_of(element, 1);
    let mut vector = Vec::with_capacity(vector_length(element, f.dims));
    for (index, item) in items.iter().enumerate() {
        f.exceeded(index * per_element, item)?;
        let raw = expect_number(item)?;
        let is_int = matches!(item.val, JVal::Num { is_int: true, .. });
        let value = match raw.parse::<i32>() {
            Ok(v) if is_int => v,
            _ => {
                let float_value = java_parse_float(raw)?;
                if float_value % 1.0 != 0.0 {
                    return Err(iae_at(
                        &item.location(),
                        format!(
                            "element_type [{}] vectors only support non-decimal values but found decimal value [{}] at dim [{index}];",
                            element.name(),
                            java_float(float_value)
                        ),
                    ));
                }
                // (int) of a float: saturating
                float_value as i32
            }
        };
        if !(i8::MIN as i32..=i8::MAX as i32).contains(&value) {
            return Err(iae_at(
                &item.location(),
                format!(
                    "element_type [{}] vectors only support integers between [-128, 127] but found [{value}] at dim [{index}];",
                    element.name()
                ),
            ));
        }
        vector.push(value as i8 as u8);
    }
    f.matches(items.len() * per_element, end)?;
    Ok(vector)
}

/// Element.checkVectorBounds: the first NaN or infinite element, with the
/// vector's preview.
pub fn check_vector_bounds(element: ElementType, vector: &[f32]) -> Result<(), String> {
    for (index, &value) in vector.iter().enumerate() {
        let kind = if value.is_nan() {
            "NaN"
        } else if value.is_infinite() {
            "infinite"
        } else {
            continue;
        };
        let mut msg = format!(
            "element_type [{}] vectors do not support {kind} values but found [{}] at dim [{index}];",
            element.name(),
            java_float(value)
        );
        append_error_elements(&mut msg, vector);
        return Err(msg);
    }
    Ok(())
}

/// FloatElement.checkVectorMagnitude for an unindexed field (no
/// similarity): a NaN or infinite squared magnitude.
fn check_float_magnitude(
    element: ElementType,
    vector: &[f32],
    squared_magnitude: f32,
    similarity: Option<VectorSimilarity>,
) -> Result<(), String> {
    let mut msg = if !squared_magnitude.is_finite() {
        "NaN or Infinite magnitude detected, this usually means the vector values are too extreme to fit within a float.".to_string()
    } else if similarity == Some(VectorSimilarity::DotProduct) && !is_unit_vector(element, squared_magnitude) {
        "The [dot_product] similarity can only be used with unit-length vectors.".to_string()
    } else if similarity == Some(VectorSimilarity::Cosine) && (squared_magnitude as f64).sqrt() as f32 == 0.0 {
        "The [cosine] similarity does not support vectors with zero magnitude.".to_string()
    } else {
        return Ok(());
    };
    append_error_elements(&mut msg, vector);
    Err(msg)
}

/// ByteElement.checkVectorMagnitude (BitElement checks nothing): a cosine
/// field refuses a vector of zero magnitude, previewing its first bytes.
fn check_byte_magnitude(vector: &[u8], squared_magnitude: f32, similarity: Option<VectorSimilarity>) -> Result<(), String> {
    if similarity != Some(VectorSimilarity::Cosine) || (squared_magnitude as f64).sqrt() as f32 != 0.0 {
        return Ok(());
    }
    let mut msg = "The [cosine] similarity does not support vectors with zero magnitude.".to_string();
    msg.push_str(" Preview of invalid vector: [");
    let shown: Vec<String> = vector.iter().take(5).map(|&b| (b as i8).to_string()).collect();
    msg.push_str(&shown.join(", "));
    if vector.len() >= 5 {
        msg.push_str(", ...");
    }
    msg.push(']');
    Err(msg)
}

/// parseKnnVectorAndIndex of a field whose dimension count is set: the
/// vector the field indexes, or the failure parsing it (located as the
/// doc-value path locates its failures).
pub(crate) fn knn_vector(path: &str, dv: &DenseVector, dims: i32, doc: &str, node: &Node) -> Result<KnnValue, DocError> {
    let f = Field { path, dims: dims as usize, doc };
    let element = dv.element_type;
    let similarity = dv.similarity;
    match (&node.val, element) {
        (JVal::Arr(_) | JVal::Str(_), ElementType::Float | ElementType::Bfloat16) => {
            // a bfloat16 field indexes the float vector: its raw format
            // rounds it when written
            let (mut vector, squared) = match &node.val {
                JVal::Arr(items) => parse_float_array(&f, element, similarity, items, &node.end_location())?,
                JVal::Str(s) => parse_float_string(&f, element, similarity, s, node)?,
                _ => unreachable!("matched above"),
            };
            let mut magnitude = None;
            if is_normalized(similarity) && !is_unit_vector(element, squared) {
                let length = (squared as f64).sqrt() as f32;
                for v in vector.iter_mut() {
                    *v /= length;
                }
                magnitude = Some(length);
            }
            Ok(KnnValue { data: vector.iter().flat_map(|v| v.to_le_bytes()).collect(), magnitude })
        }
        (JVal::Arr(items), ElementType::Byte | ElementType::Bit) => {
            let end = node.end_location();
            let bytes = parse_byte_array(&f, element, items, &end)?;
            if element == ElementType::Byte {
                // squaredMagnitude += value * value, a float sum of int squares
                let mut squared = 0f32;
                for b in &bytes {
                    let v = *b as i8 as i32;
                    squared += (v * v) as f32;
                }
                check_byte_magnitude(&bytes, squared, similarity).map_err(|m| iae_at(&end, m))?;
            }
            Ok(KnnValue { data: bytes, magnitude: None })
        }
        (JVal::Str(s), ElementType::Byte | ElementType::Bit) => {
            let bytes = match decode(s, element, f.dims, true).map_err(|m| parsing_at(node, m))? {
                Decoded::Bytes(b) => b,
                Decoded::Floats(_) => unreachable!("byte elements decode to bytes"),
            };
            if element == ElementType::Byte {
                // computeSquaredMagnitude: the int dot product
                let squared: i32 = bytes.iter().map(|b| (*b as i8 as i32) * (*b as i8 as i32)).sum();
                check_byte_magnitude(&bytes, squared as f32, similarity).map_err(|m| iae_at(&node.location(), m))?;
            }
            Ok(KnnValue { data: bytes, magnitude: None })
        }
        _ => Err(unsupported(node)),
    }
}

/// FloatElement.appendErrorElements: the first five elements, and ", ..."
/// from five elements on.
pub fn append_error_elements(msg: &mut String, vector: &[f32]) {
    msg.push_str(" Preview of invalid vector: [");
    let shown: Vec<String> = vector.iter().take(5).map(|&v| java_float(v)).collect();
    msg.push_str(&shown.join(", "));
    if vector.len() >= 5 {
        msg.push_str(", ...");
    }
    msg.push(']');
}

/// A decoded encoded vector (DecodedVector): bytes for byte and bit
/// elements, floats for float and bfloat16 ones.
enum Decoded {
    Bytes(Vec<u8>),
    Floats(Vec<f32>),
}

/// DecodedVector.decode over the string's UTF-8 bytes: hex when it is hex
/// of exactly the vector's length (and hex is allowed), else base64 of the
/// vector's byte length; float and bfloat16 elements take big-endian
/// floats or, at half that length, big-endian bfloat16 values. Err is the
/// IllegalArgumentException message.
fn decode(text: &str, element: ElementType, dims: usize, parse_hex_allowed: bool) -> Result<Decoded, String> {
    let utf8 = text.as_bytes();
    let is_hex = parse_hex_allowed && utf8.len() % 2 == 0 && utf8.iter().all(|&b| is_hex_digit(b as u32));
    let hex_vector_length = utf8.len() / 2;
    if is_hex && hex_vector_length == vector_length(element, dims) {
        let bytes = utf8
            .chunks(2)
            .map(|p| {
                let digit = |b: u8| (b as char).to_digit(16).expect("checked hex digit") as u8;
                (digit(p[0]) << 4) | digit(p[1])
            })
            .collect();
        return Ok(Decoded::Bytes(bytes));
    }
    let invalid_hex = || {
        format!(
            "failed to decode vector: hex-decoded vector has a different number of dimensions [{}] than the expected [{dims}]",
            dims_of(element, hex_vector_length)
        )
    };
    let Ok(bytes) = base64_decode(utf8) else {
        if is_hex {
            return Err(invalid_hex());
        }
        return Err(format!(
            "failed to decode vector: value must be a valid base64{} string",
            if parse_hex_allowed { " or hex" } else { "" }
        ));
    };
    let length = bytes.len();
    let floats = matches!(element, ElementType::Float | ElementType::Bfloat16);
    let expected = if floats { length == dims * 4 || length == dims * 2 } else { length == vector_length(element, dims) };
    if !expected {
        if is_hex {
            return Err(invalid_hex());
        }
        let expected = if floats { format!("[{}] or [{}]", dims * 4, dims * 2) } else { format!("[{}]", vector_length(element, dims)) };
        return Err(format!(
            "failed to decode vector: Base64 decoded vector byte length [{length}] does not match the expected length of {expected} for dimension count [{dims}]"
        ));
    }
    if !floats {
        return Ok(Decoded::Bytes(bytes));
    }
    if length == dims * 2 {
        let widened = bytes.chunks(2).map(|p| bfloat16_to_float(u16::from_be_bytes([p[0], p[1]]))).collect();
        return Ok(Decoded::Floats(widened));
    }
    Ok(Decoded::Floats(bytes.chunks(4).map(|p| f32::from_be_bytes([p[0], p[1], p[2], p[3]])).collect()))
}

/// A vector given as a string in the source, decoded for a fetch
/// (DenseVectorSourceValueFetcher: DecodedVector.decode, hex allowed for
/// byte and bit elements only): its components (toValueList) and their
/// canonical binary form (toBase64's bytes: one a component for bytes,
/// four big-endian ones for floats). Err is the IllegalArgumentException
/// message.
pub enum SourceVector {
    Bytes(Vec<u8>),
    Floats(Vec<f32>),
}

pub fn decode_source_vector(text: &str, element: ElementType, dims: usize) -> Result<SourceVector, String> {
    let parse_hex = matches!(element, ElementType::Byte | ElementType::Bit);
    Ok(match decode(text, element, dims, parse_hex)? {
        Decoded::Bytes(b) => SourceVector::Bytes(b),
        Decoded::Floats(f) => SourceVector::Floats(f),
    })
}

/// Element.parseDimensionCount for a field without a dimension count: the
/// elements of an array (BitElement: 8 dimensions each), or the length of
/// an encoded string - floats from base64 only (4 bytes a dimension), bytes
/// from hex when the string's length is not a multiple of 4, else from
/// base64, each falling back to the other.
///
/// Elasticsearch counts the tokens up to the first end of an array, so a
/// nested array or an object in the array miscounts and leaves the parser
/// inside the value; that is refused here.
pub(crate) fn dimension_count(element: ElementType, path: &str, node: &Node) -> Result<i32, DocError> {
    let count = match &node.val {
        JVal::Arr(items) => {
            if items.iter().any(|i| matches!(i.val, JVal::Arr(_) | JVal::Obj(_))) {
                return Err(DocError::new(
                    "feature_not_supported",
                    format!(
                        "a nested array or object in the value that sets the dimension count of dense_vector field [{path}] is not supported yet"
                    ),
                ));
            }
            items.len()
        }
        JVal::Str(s) => {
            let at = node.location();
            let base64 = || base64_decode(&latin1(s));
            match element {
                ElementType::Float | ElementType::Bfloat16 => {
                    let bytes = base64().map_err(|m| iae_at(&at, m))?;
                    if bytes.len() % 4 != 0 {
                        return Err(parsing_at(
                            node,
                            format!("Failed to parse object: Base64 decoded vector byte length [{}] is not a multiple of [4]", bytes.len()),
                        ));
                    }
                    bytes.len() / 4
                }
                ElementType::Byte | ElementType::Bit => {
                    let hex_error = |e: crate::java_codec::HexError| {
                        let cause = if e.number_format {
                            DocError { java: true, ..DocError::new("number_format_exception", e.message) }
                        } else {
                            DocError::iae(e.message)
                        };
                        failed_to_parse(&at, cause)
                    };
                    let bytes = if s.encode_utf16().count() % 4 != 0 {
                        match parse_hex(s) {
                            Ok(b) => b,
                            Err(_) => base64().map_err(|m| iae_at(&at, m))?,
                        }
                    } else {
                        match base64() {
                            Ok(b) => b,
                            Err(_) => parse_hex(s).map_err(hex_error)?,
                        }
                    };
                    dims_of(element, bytes.len())
                }
            }
        }
        _ => return Err(unsupported(node)),
    };
    // Element.parseDimensionCount counts array elements; BitElement's
    // counts 8 dimensions for each
    let dims = match (&node.val, element) {
        (JVal::Arr(_), ElementType::Bit) => count * 8,
        _ => count,
    };
    Ok(dims.min(i32::MAX as usize) as i32)
}

/// The binary doc value: the elements, then the magnitude (index versions
/// since MAGNITUDE_STORED_INDEX_VERSION and LITTLE_ENDIAN_FLOAT_STORED_INDEX_VERSION).
fn encode(element: ElementType, values: &Values) -> Vec<u8> {
    match values {
        Values::Floats(v) => {
            let mut out = Vec::with_capacity(v.len() * 4 + 4);
            for &f in v {
                match element {
                    ElementType::Bfloat16 => out.extend_from_slice(&float_to_bfloat16(f).to_le_bytes()),
                    _ => out.extend_from_slice(&f.to_le_bytes()),
                }
            }
            // FloatElement.computeSquaredMagnitude on the floats as parsed
            let magnitude = (squared_magnitude(v) as f64).sqrt() as f32;
            out.extend_from_slice(&magnitude.to_le_bytes());
            out
        }
        Values::Bytes(b) => {
            let squared: i64 = match element {
                // BitElement.computeSquaredMagnitude: the bits set
                ElementType::Bit => b.iter().map(|x| x.count_ones() as i64).sum(),
                // ESVectorUtil.dotProduct(byte[], byte[])
                _ => b.iter().map(|&x| (x as i8 as i64) * (x as i8 as i64)).sum(),
            };
            let magnitude = (squared as f64).sqrt() as f32;
            let mut out = Vec::with_capacity(b.len() + 4);
            out.extend_from_slice(b);
            out.extend_from_slice(&magnitude.to_be_bytes());
            out
        }
    }
}

/// ESVectorUtil.dotProduct(v, v) for float vectors as the native library's
/// AVX2 tier computes it (vec_dotf32): four accumulators of eight lanes
/// over each block of 32 elements, each lane a fused multiply-add; the
/// lanes reduced pairwise ((a0 + a1) + (a2 + a3) per lane, then the upper
/// four lanes onto the lower four, then lanes (2 + 0) + (3 + 1)); the
/// remaining elements added one by one, multiplied and added separately.
pub fn squared_magnitude(v: &[f32]) -> f32 {
    let blocks = v.len() & !31;
    let mut acc = [[0f32; 8]; 4];
    for block in v[..blocks].chunks_exact(32) {
        for (a, lanes) in acc.iter_mut().zip(block.chunks_exact(8)) {
            for (s, &x) in a.iter_mut().zip(lanes) {
                *s = x.mul_add(x, *s);
            }
        }
    }
    let mut t = [0f32; 8];
    for (l, t) in t.iter_mut().enumerate() {
        *t = (acc[0][l] + acc[1][l]) + (acc[2][l] + acc[3][l]);
    }
    let q = [t[0] + t[4], t[1] + t[5], t[2] + t[6], t[3] + t[7]];
    let mut r = (q[2] + q[0]) + (q[3] + q[1]);
    for &x in &v[blocks..] {
        r += x * x;
    }
    r
}

/// BFloat16Support.floatToBFloat16: rounded to nearest, ties to even
/// (Float.floatToIntBits: one NaN pattern).
pub fn float_to_bfloat16(f: f32) -> u16 {
    let bits = if f.is_nan() { 0x7fc0_0000 } else { f.to_bits() as i32 };
    let rounding_bias = 0x7fff + ((bits >> 16) & 1);
    (bits.wrapping_add(rounding_bias) >> 16) as u16
}

/// BFloat16Support.bFloat16ToFloat
pub fn bfloat16_to_float(bf: u16) -> f32 {
    f32::from_bits((bf as u32) << 16)
}

/// IndexedSyntheticFieldLoader.copyVectorAsList: an indexed field's vector
/// as the source shows it, in the layout doc_value_json reads: each float
/// element (bfloat16 ones read back from the vector index as floats)
/// multiplied by the document's magnitude doc value (a float's raw bits)
/// when it has one; byte and bit elements as they are.
pub fn indexed_value(dv: &DenseVector, raw: &[u8], magnitude: Option<i64>) -> Vec<u8> {
    match (dv.element_type, magnitude) {
        (ElementType::Float | ElementType::Bfloat16, Some(bits)) => {
            let magnitude = f32::from_bits(bits as i32 as u32);
            raw.chunks_exact(4)
                .flat_map(|p| (f32::from_le_bytes([p[0], p[1], p[2], p[3]]) * magnitude).to_le_bytes())
                .collect()
        }
        _ => raw.to_vec(),
    }
}

/// Why the vectors of a field in a segment could not be read.
#[derive(Debug)]
pub enum VectorsError {
    /// written in a vectors format this node cannot read yet
    NotSupported(String),
    /// the segment's files could not be read
    Read(String),
}

impl std::fmt::Display for VectorsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VectorsError::NotSupported(m) | VectorsError::Read(m) => f.write_str(m),
        }
    }
}

/// syntheticVectorsLoader over one segment: the vectors of field `name` by
/// document, read where the vector lives: the vector index when the field
/// is indexed (IndexedSyntheticFieldLoader), its binary doc values
/// otherwise; None when the segment has none.
pub fn vectors_by_doc(seg: &SegmentHandle, name: &str, dv: &DenseVector) -> Result<Option<Vec<Option<Vec<u8>>>>, VectorsError> {
    let Some(info) = seg.field(name) else {
        return Ok(None);
    };
    if info.vector_dimension == 0 {
        return seg.binary_dv_by_doc(name).map_err(|e| VectorsError::Read(e.to_string()));
    }
    let Some(field) = es_codec::flat_vectors::knn_resolver(seg, info).map_err(|e| VectorsError::Read(e.to_string()))? else {
        let format = info.attributes.get(core_codec_lucene::vectors::PER_FIELD_FORMAT_KEY).map_or("", String::as_str);
        return Err(VectorsError::NotSupported(format!(
            "reading the vectors of field [{name}] in format [{format}] is not supported yet"
        )));
    };
    let mut by_doc = field.by_doc(seg.max_doc);
    // shouldNormalize (an index created on or after NORMALIZE_COSINE under
    // the cosine similarity); only float and bfloat16 vectors check for a
    // magnitude
    if matches!(dv.element_type, ElementType::Float | ElementType::Bfloat16) && dv.similarity == Some(VectorSimilarity::Cosine) {
        let magnitudes = seg
            .numeric_dv_by_doc(&format!("{name}{COSINE_MAGNITUDE_FIELD_SUFFIX}"))
            .map_err(|e| VectorsError::Read(e.to_string()))?;
        for (value, magnitude) in by_doc.iter_mut().zip(magnitudes.unwrap_or_default()) {
            if let (Some(bytes), Some(&bits)) = (value.as_mut(), magnitude.first()) {
                *bytes = indexed_value(dv, bytes, Some(bits));
            }
        }
    }
    Ok(Some(by_doc))
}

/// The values of a field by document as its synthetic vectors loader
/// reads them: a dense_vector's bytes (vectors_by_doc), a sparse_vector's
/// JSON object (sparse_vectors_by_doc), a binary field's base64 values
/// (binary_values_by_doc).
pub fn field_vectors_by_doc(seg: &mut SegmentHandle, f: &crate::mapping::FieldMapping) -> Result<Option<Vec<Option<Vec<u8>>>>, VectorsError> {
    let name = f.full_path.as_str();
    match &f.kind {
        LeafKind::DenseVector(dv) => vectors_by_doc(seg, name, dv),
        LeafKind::SparseVector(_) => sparse_vectors_by_doc(seg, name),
        LeafKind::Binary => match f.columnar_binary() {
            Some(single_valued) => binary_values_by_doc(seg, name, single_valued),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// BinaryFieldMapper.syntheticVectorsLoader over one segment: each
/// document's values from the field's ColumNAR doc values, written as JSON
/// (binary_value_json); None when no document holds one.
pub fn binary_values_by_doc(seg: &SegmentHandle, name: &str, single_valued: bool) -> Result<Option<Vec<Option<Vec<u8>>>>, VectorsError> {
    let Some(by_doc) = seg.binary_dv_by_doc(name).map_err(|e| VectorsError::Read(e.to_string()))? else {
        return Ok(None);
    };
    by_doc
        .into_iter()
        .map(|raw| match raw {
            Some(raw) => binary_value_json(single_valued, &raw).map(|json| json.map(String::into_bytes)),
            None => Ok(None),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// A binary field's doc value as its synthetic vectors loader patches it
/// into the source: one value as a base64 string, more as an array of
/// them (a PLAIN column holds one value, a COLUMNAR_PAYLOAD its slots);
/// None when the document holds no value.
pub fn binary_value_json(single_valued: bool, raw: &[u8]) -> Result<Option<String>, VectorsError> {
    let values: Vec<Vec<u8>> = match single_valued {
        true => vec![raw.to_vec()],
        false => es_codec::columnar_string::decode_payload(raw)
            .map_err(|e| VectorsError::Read(format!("a binary payload: {e}")))?
            .into_iter()
            .flatten()
            .collect(),
    };
    let strings: Vec<String> = values.iter().map(|v| crate::json::string(&crate::xcontent_data::base64(v))).collect();
    Ok(match strings.len() {
        0 => None,
        1 => strings.into_iter().next(),
        _ => Some(format!("[{}]", strings.join(","))),
    })
}

/// SparseVectorFieldMapper.SparseVectorSyntheticFieldLoader over one
/// segment: a document holds a value when _field_names names the field (an
/// empty object too), and the value is its term vector's features, in
/// term order, each with its weight decoded from the term frequency,
/// written as the JSON object copyAsMap gives; None when no document holds
/// one.
pub fn sparse_vectors_by_doc(seg: &mut SegmentHandle, name: &str) -> Result<Option<Vec<Option<Vec<u8>>>>, VectorsError> {
    let read = |e: BoxErr| VectorsError::Read(e.to_string());
    let state = match seg.field_data("_field_names").map_err(read)? {
        Some(data) => data.terms.get(name.as_bytes()).cloned(),
        None => None,
    };
    let Some(state) = state else {
        return Ok(None);
    };
    let docs = seg.postings("_field_names", &state).map_err(read)?;
    let number = seg.field(name).filter(|f| f.store_term_vector).map(|f| f.number);
    let tv = match number {
        Some(_) => seg.term_vectors_view().map_err(read)?,
        None => None,
    };
    let mut by_doc: Vec<Option<Vec<u8>>> = vec![None; seg.max_doc.max(0) as usize];
    for (doc, _) in docs {
        let terms = tv
            .as_ref()
            .and_then(|tv| tv.docs.get(doc as usize))
            .and_then(|fields| fields.iter().find(|f| Some(f.number) == number))
            .map(|f| f.terms.iter().map(|t| (t.term.clone(), t.freq)).collect::<Vec<_>>())
            .unwrap_or_default();
        by_doc[doc as usize] = Some(sparse_vector_json(&terms).into_bytes());
    }
    Ok(Some(by_doc))
}

/// A sparse vector's features (term bytes and term frequency, in term
/// order) as the JSON object copyAsMap gives: each weight
/// XFeatureField.decodeFeatureValue, written as a float.
pub fn sparse_vector_json(terms: &[(Vec<u8>, u32)]) -> String {
    let parts: Vec<String> = terms
        .iter()
        .map(|(term, freq)| {
            let weight = crate::document::decode_feature_value(*freq);
            format!("{}:{}", crate::json::string(&String::from_utf8_lossy(term)), java_float(weight))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// A vector as field_vectors_by_doc gives it, written as JSON: a dense
/// vector's array (doc_value_json), a sparse vector's object as it is.
pub fn vector_json(kind: &LeafKind, bytes: &[u8]) -> Option<String> {
    match kind {
        LeafKind::DenseVector(dv) => doc_value_json(dv, bytes),
        LeafKind::SparseVector(_) | LeafKind::Binary => String::from_utf8(bytes.to_vec()).ok(),
        _ => None,
    }
}

/// A vector of a document, as the synthetic vectors loader puts it back:
/// the field, the nested objects it sits in (outermost first, each with the
/// offset of the object among its parent's objects of that path:
/// NestedOffsetSyntheticVectorPath), and its bytes as vectors_by_doc gives
/// them, or why the segment's vectors of the field cannot be read yet.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorValue {
    pub field: String,
    pub nested: Vec<(String, usize)>,
    pub value: Result<Vec<u8>, String>,
}

/// The documents of a block of nested documents and their roots, by
/// nested path (NestedPathFieldMapper's terms) and as roots (the documents
/// with a primary term: Queries.newNonNestedFilter).
#[derive(Clone, Debug, Default)]
pub struct NestedDocs {
    root: Vec<bool>,
    by_path: HashMap<String, Vec<bool>>,
}

impl NestedDocs {
    /// The segment's nested documents; None when it holds none.
    pub fn load(seg: &mut SegmentHandle) -> Result<Option<NestedDocs>, BoxErr> {
        let Some(postings) = seg.all_postings(crate::document::NESTED_PATH)? else {
            return Ok(None);
        };
        let max_doc = seg.max_doc as usize;
        let mut root = vec![false; max_doc];
        for d in seg.numeric_dv_docs("_primary_term")?.unwrap_or_default() {
            root[d as usize] = true;
        }
        let mut by_path = HashMap::new();
        for (term, docs) in postings {
            let mut bits = vec![false; max_doc];
            for (d, ..) in docs {
                bits[d as usize] = true;
            }
            by_path.insert(String::from_utf8_lossy(&term).into_owned(), bits);
        }
        Ok(Some(NestedDocs { root, by_path }))
    }

    /// The documents of one block in shard index order (each nested
    /// document before its parent, the root last), given each document's
    /// nested path (None: the root).
    pub fn of_block(paths: &[Option<String>]) -> NestedDocs {
        let n = paths.len();
        let mut docs = NestedDocs { root: paths.iter().map(Option::is_none).collect(), by_path: HashMap::new() };
        for (d, p) in paths.iter().enumerate() {
            if let Some(p) = p {
                docs.by_path.entry(p.clone()).or_insert_with(|| vec![false; n])[d] = true;
            }
        }
        docs
    }

    /// NestedDocuments.loadNestedIdentity: the identity of nested
    /// document `doc`, outermost first: at each level the path relative
    /// to its nested parent (`nested_parent`: NestedLookup.getNestedParent)
    /// and the offset among that path's documents since the previous
    /// document of the parent level. None for a root document, or one no
    /// path holds.
    pub fn identity(&self, doc: usize, nested_parent: &dyn Fn(&str) -> Option<String>) -> Option<Vec<(String, usize)>> {
        if self.root.get(doc).copied().unwrap_or(true) {
            return None;
        }
        // findObjectPath: the shortest path whose documents hold it
        let mut path = self.by_path.iter().filter(|(_, bits)| bits[doc]).map(|(p, _)| p).min_by_key(|p| p.len())?.clone();
        let mut levels = Vec::new();
        let mut current = doc;
        loop {
            let parent = nested_parent(&path);
            let parents = match &parent {
                None => &self.root,
                Some(p) => self.by_path.get(p)?,
            };
            let kids = self.by_path.get(&path)?;
            let start = (0..current).rev().find(|&d| parents[d]).map_or(0, |d| d + 1);
            let offset = (start..current).filter(|&d| kids[d]).count();
            let relative = match &parent {
                None => path.clone(),
                Some(p) => path[p.len() + 1..].to_string(),
            };
            levels.push((relative, offset));
            current = (current..parents.len()).find(|&d| parents[d])?;
            match parent {
                None => break,
                Some(p) => path = p,
            }
        }
        levels.reverse();
        Some(levels)
    }

    /// The root document a nested document belongs to: the first root
    /// document at or after it (a root document is its own).
    pub fn root_of(&self, doc: usize) -> Option<usize> {
        (doc..self.root.len()).find(|&d| self.root[d])
    }

    /// collectChildren (and NestedInnerHitSubContext.topDocs): the documents
    /// of nested path `path` between the previous document of the parent
    /// level (the roots, or the nested documents of `parent_path`) and
    /// `parent`, in order; a child's offset is its index in the list.
    pub fn children(&self, parent_path: Option<&str>, parent: usize, path: &str) -> Vec<usize> {
        let parents = match parent_path {
            None => Some(&self.root),
            Some(p) => self.by_path.get(p),
        };
        let (Some(parents), Some(kids)) = (parents, self.by_path.get(path)) else {
            return Vec::new();
        };
        let start = (0..parent).rev().find(|&d| parents[d]).map_or(0, |d| d + 1);
        (start..parent).filter(|&d| kids[d]).collect()
    }
}

/// The nested objects above a field, outermost first.
pub fn nested_chain(mapping: &Mapping, field: &str) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    let mut at = field;
    while let Some(parent) = mapping.nested_parent(at) {
        chain.insert(0, parent.to_string());
        at = parent;
    }
    chain
}

/// The vectors of a root document `doc`: each vector field of the mapping
/// (in its order) with its values by document (or why they cannot be
/// read), a field inside nested objects (`chain_of`: nested_chain) read
/// from the document's nested documents (the nested objects' wrapped
/// loaders, innermost first).
pub fn doc_vectors(
    chain_of: &dyn Fn(&str) -> Vec<String>,
    fields: &[(String, Result<Vec<Option<Vec<u8>>>, String>)],
    nested: Option<&NestedDocs>,
    doc: usize,
) -> Vec<VectorValue> {
    let mut out = Vec::new();
    for (field, values) in fields {
        let by_doc = match values {
            Ok(by_doc) => by_doc,
            Err(reason) => {
                out.push(VectorValue { field: field.clone(), nested: Vec::new(), value: Err(reason.clone()) });
                continue;
            }
        };
        let chain = chain_of(field);
        if chain.is_empty() {
            if let Some(Some(v)) = by_doc.get(doc) {
                out.push(VectorValue { field: field.clone(), nested: Vec::new(), value: Ok(v.clone()) });
            }
            continue;
        }
        let Some(nested) = nested else { continue };
        let mut stack: Vec<(usize, Vec<(String, usize)>)> = vec![(doc, Vec::new())];
        let mut found = Vec::new();
        while let Some((d, offsets)) = stack.pop() {
            let level = offsets.len();
            if level == chain.len() {
                if let Some(Some(v)) = by_doc.get(d) {
                    found.push(VectorValue { field: field.clone(), nested: offsets, value: Ok(v.clone()) });
                }
                continue;
            }
            let parent_path = if level == 0 { None } else { Some(chain[level - 1].as_str()) };
            for (offset, child) in nested.children(parent_path, d, &chain[level]).into_iter().enumerate().rev() {
                let mut o = offsets.clone();
                o.push((chain[level].clone(), offset));
                stack.push((child, o));
            }
        }
        out.extend(found);
    }
    out
}

/// A vector as vectors_by_doc gives it, written as a JSON array the way
/// XContentBuilder writes those numbers: from the vector index of an
/// indexed field (FloatVectorValues: floats, bfloat16 ones widened), from
/// the binary doc value of an unindexed one (Element.readValue: floats,
/// bfloat16 values, bytes). Only an indexed field has a similarity (the
/// mapping refuses one with index: false), which tells the two apart. None
/// when the bytes do not hold a vector of the field's dimension count.
pub fn doc_value_json(dv: &DenseVector, bytes: &[u8]) -> Option<String> {
    let dims = dv.dims? as usize;
    let length = vector_length(dv.element_type, dims);
    let indexed = dv.similarity.is_some();
    let parts: Vec<String> = match dv.element_type {
        ElementType::Float | ElementType::Bfloat16 if dv.element_type == ElementType::Float || indexed => bytes
            .get(..length * 4)?
            .chunks_exact(4)
            .map(|p| java_float(f32::from_le_bytes([p[0], p[1], p[2], p[3]])))
            .collect(),
        ElementType::Float | ElementType::Bfloat16 => bytes
            .get(..length * 2)?
            .chunks_exact(2)
            .map(|p| java_float(bfloat16_to_float(u16::from_le_bytes([p[0], p[1]]))))
            .collect(),
        ElementType::Byte | ElementType::Bit => bytes.get(..length)?.iter().map(|&b| (b as i8).to_string()).collect(),
    };
    Some(format!("[{}]", parts.join(",")))
}

/// A knn query vector as the request gives it (VectorData): floats, or an
/// encoded (hex or base64) string resolved against the field.
#[derive(Clone, Debug, PartialEq)]
pub enum QueryVectorInput {
    Floats(Vec<f32>),
    Encoded(String),
}

/// A knn query vector resolved against its field: floats for float fields,
/// bytes for byte and bit fields (eight dimensions a byte).
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedQueryVector {
    Floats(Vec<f32>),
    Bytes(Vec<u8>),
}

/// Element.checkDimensions (BitElement: eight dimensions a query byte).
fn check_query_dimensions(element: ElementType, dims: i32, query_length: usize) -> Result<(), String> {
    let qv = if element == ElementType::Bit { query_length * 8 } else { query_length };
    if dims as usize != qv {
        return Err(format!("The query vector has a different number of dimensions [{qv}] than the document vectors [{dims}]."));
    }
    Ok(())
}

/// VectorData.asByteVector of float values: ByteElement.checkVectorBounds
/// (NaN and infinite values, then decimals and the byte range, the first
/// failing dimension previewed), then a cast of each value.
fn floats_as_bytes(v: &[f32]) -> Result<Vec<u8>, String> {
    check_vector_bounds(ElementType::Byte, v)?;
    for (index, &value) in v.iter().enumerate() {
        let mut msg = if value % 1.0 != 0.0 {
            format!(
                "element_type [byte] vectors only support non-decimal values but found decimal value [{}] at dim [{index}];",
                java_float(value)
            )
        } else if !(-128.0..=127.0).contains(&value) {
            format!(
                "element_type [byte] vectors only support integers between [-128, 127] but found [{}] at dim [{index}];",
                java_float(value)
            )
        } else {
            continue;
        };
        append_error_elements(&mut msg, v);
        return Err(msg);
    }
    Ok(v.iter().map(|&x| x as i8 as u8).collect())
}

/// DenseVectorFieldType.resolveQueryVector, then Element.resolveAndValidate
/// for the field's own similarity: an encoded vector is decoded (hex when
/// it is hex of the vector's length, else base64); byte values widen to
/// floats for a float field, float values narrow to bytes for a byte or
/// bit field; the dimensions are checked; float fields refuse NaN and
/// infinite values; dot_product and cosine fields check the magnitude
/// (computed with ESVectorUtil.dotProduct), and a cosine float query that
/// is not unit length is normalized (normalizeQueryVector). Err is the
/// IllegalArgumentException message. bfloat16 fields are not served.
pub fn resolve_query_vector(dv: &DenseVector, dims: i32, input: &QueryVectorInput) -> Result<ResolvedQueryVector, String> {
    let normalized = is_normalized(dv.similarity);
    resolve_query_vector_for(dv, dims, input, dv.similarity, false, normalized).map(|(v, _)| v)
}

/// resolve_query_vector for an effective similarity (Element.resolveAndValidate):
/// the magnitude checks follow `similarity`; a float query is normalized
/// only for a `normalized` field's own similarity (not `overridden`). The
/// flag returned is ResolvedVector.Floats.denormalize: a similarity other
/// than cosine overriding a normalized field's, which scores against the
/// vectors as given.
pub fn resolve_query_vector_for(
    dv: &DenseVector,
    dims: i32,
    input: &QueryVectorInput,
    similarity: Option<VectorSimilarity>,
    overridden: bool,
    normalized: bool,
) -> Result<(ResolvedQueryVector, bool), String> {
    enum Data {
        Floats(Vec<f32>),
        Bytes(Vec<u8>),
    }
    let data = match input {
        QueryVectorInput::Floats(v) => Data::Floats(v.clone()),
        QueryVectorInput::Encoded(text) => match decode(text, dv.element_type, dims as usize, true)? {
            Decoded::Bytes(b) => Data::Bytes(b),
            Decoded::Floats(f) => Data::Floats(f),
        },
    };
    match dv.element_type {
        // a bfloat16 field's query stays a float vector (BFloat16Element
        // is a FloatElement)
        element @ (ElementType::Float | ElementType::Bfloat16) => {
            let mut v = match data {
                Data::Floats(f) => f,
                Data::Bytes(b) => b.iter().map(|&x| x as i8 as f32).collect(),
            };
            check_query_dimensions(element, dims, v.len())?;
            check_vector_bounds(element, &v)?;
            if matches!(similarity, Some(VectorSimilarity::DotProduct | VectorSimilarity::Cosine)) {
                let squared = squared_magnitude(&v);
                check_float_magnitude(element, &v, squared, similarity)?;
                if !overridden && normalized && !is_unit_vector(element, squared) {
                    let length = (squared as f64).sqrt() as f32;
                    for x in &mut v {
                        *x /= length;
                    }
                }
            }
            let denormalize = overridden && normalized && similarity != Some(VectorSimilarity::Cosine);
            Ok((ResolvedQueryVector::Floats(v), denormalize))
        }
        ElementType::Byte | ElementType::Bit => {
            let element = dv.element_type;
            let b = match data {
                Data::Bytes(b) => b,
                Data::Floats(f) => floats_as_bytes(&f)?,
            };
            check_query_dimensions(element, dims, b.len())?;
            if element == ElementType::Byte && matches!(similarity, Some(VectorSimilarity::DotProduct | VectorSimilarity::Cosine)) {
                let squared = b.iter().map(|&x| (x as i8 as i32) * (x as i8 as i32)).sum::<i32>() as f32;
                check_byte_magnitude(&b, squared, similarity)?;
            }
            Ok((ResolvedQueryVector::Bytes(b), false))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_identities() {
        // root A: n[0] {i[0], i[1]}, n[1]; root B: n[0] {i[0]}
        let paths: Vec<Option<String>> = [Some("n.i"), Some("n.i"), Some("n"), Some("n"), None, Some("n.i"), Some("n"), None]
            .iter()
            .map(|p| p.map(str::to_string))
            .collect();
        let nested = NestedDocs::of_block(&paths);
        let parent = |p: &str| (p == "n.i").then(|| "n".to_string());
        let id = |d: usize| nested.identity(d, &parent);
        let lv = |l: &[(&str, usize)]| Some(l.iter().map(|(p, o)| (p.to_string(), *o)).collect::<Vec<_>>());
        assert_eq!(id(1), lv(&[("n", 0), ("i", 1)]));
        assert_eq!(id(3), lv(&[("n", 1)]));
        assert_eq!(id(5), lv(&[("n", 0), ("i", 0)]));
        assert_eq!(id(6), lv(&[("n", 0)]));
        assert_eq!(id(4), None);
        assert_eq!(nested.children(None, 4, "n"), vec![2, 3]);
        assert_eq!(nested.children(None, 7, "n.i"), vec![5]);
        assert_eq!(nested.children(Some("n"), 2, "n.i"), vec![0, 1]);
        assert_eq!(nested.children(Some("n"), 3, "n.i"), Vec::<usize>::new());
    }

    #[test]
    fn nested_vectors_carry_their_offsets() {
        // a block: n[0] with inner objects i0, i1 (i1 without a vector),
        // n[1] without a vector, n[2]; then the root
        let paths: Vec<Option<String>> = ["n.i", "n.i", "n", "n", "n"]
            .iter()
            .map(|p| Some(p.to_string()))
            .chain(std::iter::once(None))
            .collect();
        let nested = NestedDocs::of_block(&paths);
        let v = |b: u8| Some(vec![b]);
        let fields = vec![
            ("n.vec".to_string(), Ok(vec![None, None, v(1), None, v(3), None])),
            ("n.i.vec".to_string(), Ok(vec![v(7), None, None, None, None, None])),
            ("top".to_string(), Ok(vec![None, None, None, None, None, v(9)])),
            ("bad".to_string(), Err("unreadable".to_string())),
        ];
        let chain = |f: &str| -> Vec<String> {
            match f {
                "n.vec" => vec!["n".into()],
                "n.i.vec" => vec!["n".into(), "n.i".into()],
                _ => Vec::new(),
            }
        };
        let got = doc_vectors(&chain, &fields, Some(&nested), 5);
        let at = |field: &str, nested: &[(&str, usize)], b: u8| VectorValue {
            field: field.into(),
            nested: nested.iter().map(|(p, o)| (p.to_string(), *o)).collect(),
            value: Ok(vec![b]),
        };
        assert_eq!(
            got,
            vec![
                at("n.vec", &[("n", 0)], 1),
                at("n.vec", &[("n", 2)], 3),
                at("n.i.vec", &[("n", 0), ("n.i", 0)], 7),
                at("top", &[], 9),
                VectorValue { field: "bad".into(), nested: Vec::new(), value: Err("unreadable".into()) },
            ]
        );
    }

    #[test]
    fn query_vectors() {
        let dv = |element, similarity| DenseVector { element_type: element, dims: Some(2), similarity, index_options: None };
        let cosine = dv(ElementType::Float, Some(VectorSimilarity::Cosine));
        let r = resolve_query_vector(&cosine, 2, &QueryVectorInput::Floats(vec![3.0, 4.0])).unwrap();
        assert_eq!(r, ResolvedQueryVector::Floats(vec![0.6, 0.8]));
        let e = resolve_query_vector(&cosine, 2, &QueryVectorInput::Floats(vec![3.0])).unwrap_err();
        assert_eq!(e, "The query vector has a different number of dimensions [1] than the document vectors [2].");
        let bytes = dv(ElementType::Byte, Some(VectorSimilarity::L2Norm));
        let e = resolve_query_vector(&bytes, 2, &QueryVectorInput::Floats(vec![1.5, 2.0])).unwrap_err();
        assert!(e.starts_with("element_type [byte] vectors only support non-decimal values but found decimal value [1.5] at dim [0];"));
        let r = resolve_query_vector(&bytes, 2, &QueryVectorInput::Encoded("01ff".into())).unwrap();
        assert_eq!(r, ResolvedQueryVector::Bytes(vec![1, 255]));
        let bits = DenseVector { dims: Some(16), ..dv(ElementType::Bit, Some(VectorSimilarity::L2Norm)) };
        let e = resolve_query_vector(&bits, 16, &QueryVectorInput::Floats(vec![1.0])).unwrap_err();
        assert_eq!(e, "The query vector has a different number of dimensions [8] than the document vectors [16].");
    }

    #[test]
    fn bfloat16_rounds_to_nearest_even() {
        assert_eq!(bfloat16_to_float(float_to_bfloat16(0.1)), 0.100097656);
        assert_eq!(bfloat16_to_float(float_to_bfloat16(3.3333)), 3.328125);
        assert_eq!(bfloat16_to_float(float_to_bfloat16(1.5)), 1.5);
        assert_eq!(float_to_bfloat16(1.0), 0x3f80);
    }

    #[test]
    fn short_vectors_sum_in_order() {
        let v = [1.0f32, 2.5, -0.1];
        assert_eq!(squared_magnitude(&v), (1.0f32 + 6.25) + 0.010000001);
    }

    #[test]
    fn decodes_like_decoded_vector() {
        // "0102" is hex of 2 bytes, not 3: base64 then
        match decode("0102", ElementType::Byte, 3, true).unwrap() {
            Decoded::Bytes(b) => assert_eq!(b.iter().map(|&x| x as i8).collect::<Vec<_>>(), vec![-45, 93, 54]),
            _ => panic!(),
        }
        match decode("01027f", ElementType::Byte, 3, true).unwrap() {
            Decoded::Bytes(b) => assert_eq!(b, vec![1, 2, 0x7f]),
            _ => panic!(),
        }
        assert_eq!(
            decode("010203", ElementType::Bit, 16, true).err().unwrap(),
            "failed to decode vector: hex-decoded vector has a different number of dimensions [24] than the expected [16]"
        );
        assert_eq!(
            decode("zzz", ElementType::Float, 3, false).err().unwrap(),
            "failed to decode vector: Base64 decoded vector byte length [2] does not match the expected length of [12] or [6] for dimension count [3]"
        );
        match decode("P4BAAEBA", ElementType::Float, 3, false).unwrap() {
            Decoded::Floats(v) => assert_eq!(v, vec![1.0, 2.0, 3.0]),
            _ => panic!(),
        }
    }

    #[test]
    fn rehydrates_values() {
        let dv = |element_type| DenseVector { element_type, dims: Some(3), similarity: None, index_options: None };
        let floats = encode(ElementType::Float, &Values::Floats(vec![1.0, 2.5, -0.1]));
        assert_eq!(floats.len(), 16);
        assert_eq!(doc_value_json(&dv(ElementType::Float), &floats).unwrap(), "[1.0,2.5,-0.1]");
        let halves = encode(ElementType::Bfloat16, &Values::Floats(vec![0.1, 1.5, 3.3333]));
        assert_eq!(halves.len(), 10);
        assert_eq!(doc_value_json(&dv(ElementType::Bfloat16), &halves).unwrap(), "[0.100097656,1.5,3.328125]");
        // an indexed bfloat16 field reads its vectors back as floats
        let indexed = DenseVector { similarity: Some(VectorSimilarity::L2Norm), ..dv(ElementType::Bfloat16) };
        let widened: Vec<u8> = [0.100097656f32, 1.5, 3.328125].iter().flat_map(|f| f.to_le_bytes()).collect();
        assert_eq!(doc_value_json(&indexed, &widened).unwrap(), "[0.100097656,1.5,3.328125]");
        let bytes = encode(ElementType::Byte, &Values::Bytes(vec![1, 0xfe, 127]));
        assert_eq!(&bytes[3..], &((1f64 + 4.0 + 16129.0).sqrt() as f32).to_be_bytes());
        assert_eq!(doc_value_json(&dv(ElementType::Byte), &bytes).unwrap(), "[1,-2,127]");
    }
}
