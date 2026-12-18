// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (parseBinaryDocValuesVectorAndIndex, checkDimensionExceeded, checkDimensionMatches,
//     ElementType.vectorLength / dims, Element.parseDimensionCount / checkVectorBounds /
//     checkNanAndInfinite, ByteElement, FloatElement, BFloat16Element and BitElement:
//     parseKnnVector, parseVectorArray, parseEncodedVector, parseBase64EncodedVector,
//     parseDimensionCount, checkVectorErrors, checkVectorMagnitude, appendErrorElements,
//     computeSquaredMagnitude, createByteBuffer, writeValues, readValue)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DecodedVector.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/BFloat16.java
//   libs/simdvec/src/main/java/org/elasticsearch/simdvec/BFloat16Support.java
//   libs/simdvec/native/src/vec/c/amd64/vec_f32_1.cpp (vec_dotf32)
//
// The value of an unindexed dense_vector field (index: false) in a
// document: a JSON array of numbers or an encoded string (base64, or hex
// for byte and bit elements), checked against the mapping's dimension
// count, and stored as one BINARY doc value - the elements (floats
// little-endian, bfloat16 values little-endian, bytes as they are) and the
// vector's magnitude as a float (little-endian after floats and bfloat16,
// big-endian after bytes: the byte buffer's order, which only the float
// elements set). Fetching reads the doc value back into the list of values
// the source shows.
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

use crate::document::{failed_to_parse, java_parse_float, DocError};
use crate::java_codec::{base64_decode, is_hex_digit, latin1, parse_hex};
use crate::java_fmt::java_float;
use crate::json::{JVal, Node};
use crate::mapping::dense_vector::{DenseVector, ElementType};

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
            if node.key.is_none() {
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
            Values::Floats(parse_float_array(&f, element, items, &node.end_location())?)
        }
        (JVal::Str(s), ElementType::Float | ElementType::Bfloat16) => Values::Floats(parse_float_string(&f, element, s, node)?),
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
/// checkVectorMagnitude (both at the array's end).
fn parse_float_array(f: &Field, element: ElementType, items: &[Node], end: &str) -> Result<Vec<f32>, DocError> {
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
    check_float_magnitude(&vector, squared_magnitude).map_err(|m| iae_at(end, m))?;
    Ok(vector)
}

/// FloatElement.parseBase64EncodedVector (no hex for float elements), then
/// the checks, all at the string.
fn parse_float_string(f: &Field, element: ElementType, s: &str, node: &Node) -> Result<Vec<f32>, DocError> {
    let vector = match decode(s, element, f.dims, false).map_err(|m| parsing_at(node, m))? {
        Decoded::Floats(v) => v,
        Decoded::Bytes(_) => unreachable!("float elements decode to floats"),
    };
    let at = node.location();
    check_vector_bounds(element, &vector).map_err(|m| iae_at(&at, m))?;
    check_float_magnitude(&vector, squared_magnitude(&vector)).map_err(|m| iae_at(&at, m))?;
    Ok(vector)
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
fn check_vector_bounds(element: ElementType, vector: &[f32]) -> Result<(), String> {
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
fn check_float_magnitude(vector: &[f32], squared_magnitude: f32) -> Result<(), String> {
    if squared_magnitude.is_finite() {
        return Ok(());
    }
    let mut msg =
        "NaN or Infinite magnitude detected, this usually means the vector values are too extreme to fit within a float.".to_string();
    append_error_elements(&mut msg, vector);
    Err(msg)
}

/// FloatElement.appendErrorElements: the first five elements, and ", ..."
/// from five elements on.
fn append_error_elements(msg: &mut String, vector: &[f32]) {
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

/// The values of a vector stored in a binary doc value as the synthetic
/// vectors loader reads them (Element.readValue: Float for float and
/// bfloat16 elements, Byte for byte and bit ones), written as a JSON array
/// the way XContentBuilder writes those numbers. None when the bytes do
/// not hold a vector of the field's dimension count.
pub fn doc_value_json(dv: &DenseVector, bytes: &[u8]) -> Option<String> {
    let dims = dv.dims? as usize;
    let length = vector_length(dv.element_type, dims);
    let parts: Vec<String> = match dv.element_type {
        ElementType::Float => bytes
            .get(..length * 4)?
            .chunks_exact(4)
            .map(|p| java_float(f32::from_le_bytes([p[0], p[1], p[2], p[3]])))
            .collect(),
        ElementType::Bfloat16 => bytes
            .get(..length * 2)?
            .chunks_exact(2)
            .map(|p| java_float(bfloat16_to_float(u16::from_le_bytes([p[0], p[1]]))))
            .collect(),
        ElementType::Byte | ElementType::Bit => bytes.get(..length)?.iter().map(|&b| (b as i8).to_string()).collect(),
    };
    Some(format!("[{}]", parts.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let bytes = encode(ElementType::Byte, &Values::Bytes(vec![1, 0xfe, 127]));
        assert_eq!(&bytes[3..], &((1f64 + 4.0 + 16129.0).sqrt() as f32).to_be_bytes());
        assert_eq!(doc_value_json(&dv(ElementType::Byte), &bytes).unwrap(), "[1,-2,127]");
    }
}
