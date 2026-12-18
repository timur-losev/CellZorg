// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/XContentDataHelper.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The self-describing encoding synthetic _source keeps a value in when it
// cannot rebuild the value from doc values (_ignored_source entries,
// malformed values): a one-byte type tag, then the value. Scalars carry
// their parsed value (little-endian numbers, UTF-8 text); an object or an
// array carries its XContent, as the document's builder copied it.
//
// This node reads JSON documents only: a value of a CBOR, YAML or SMILE
// document (tags c, y, s) is never written here, and reading one that
// Elasticsearch wrote is refused.

use crate::json::{self, JVal, Node};

const STRING: u8 = b'S';
const INTEGER: u8 = b'I';
const LONG: u8 = b'L';
const DOUBLE: u8 = b'D';
const FLOAT: u8 = b'F';
const BIG_INTEGER: u8 = b'i';
const BIG_DECIMAL: u8 = b'd';
const FALSE: u8 = b'f';
const TRUE: u8 = b't';
const BINARY: u8 = b'b';
const NULL: u8 = b'n';
const CBOR_OBJECT: u8 = b'c';
const JSON_OBJECT: u8 = b'j';
const YAML_OBJECT: u8 = b'y';
const SMILE_OBJECT: u8 = b's';
const VOID: u8 = b'v';

/// encodeToken: the value at the parser's token (an object or an array is
/// copied whole). JSON numbers have Jackson's number types: an integer is
/// an int, a long or a BigInteger, whichever holds it first; any other
/// number is a double.
pub fn encode_token(n: &Node) -> Vec<u8> {
    match &n.val {
        JVal::Str(s) => encode_string(s.as_bytes()),
        JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
            Ok(v) if i32::try_from(v).is_ok() => {
                let mut out = vec![INTEGER];
                out.extend_from_slice(&(v as i32).to_le_bytes());
                out
            }
            Ok(v) => {
                let mut out = vec![LONG];
                out.extend_from_slice(&v.to_le_bytes());
                out
            }
            Err(_) => {
                let mut out = vec![BIG_INTEGER];
                out.extend(big_integer_to_byte_array(raw));
                out
            }
        },
        JVal::Num { raw, is_int: false } => {
            let mut out = vec![DOUBLE];
            let d = crate::java_fmt::java_parse_double(raw).unwrap_or(0.0);
            out.extend_from_slice(&d.to_le_bytes());
            out
        }
        JVal::Bool(true) => vec![TRUE],
        JVal::Bool(false) => vec![FALSE],
        JVal::Null => vec![NULL],
        JVal::Obj(_) | JVal::Arr(_) => {
            let mut text = String::new();
            json::copy_structure(n, &mut text);
            encode_json(&text)
        }
    }
}

/// encodeString: UTF-8 text.
pub fn encode_string(utf8: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(utf8.len() + 1);
    out.push(STRING);
    out.extend_from_slice(utf8);
    out
}

/// encodeXContentBuilder of a JSON builder: its bytes.
pub fn encode_json(json: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(json.len() + 1);
    out.push(JSON_OBJECT);
    out.extend_from_slice(json.as_bytes());
    out
}

/// voidValue: the placeholder that holds no data.
pub fn void_value() -> Vec<u8> {
    vec![VOID]
}

/// isDataPresent: anything but the void placeholder.
pub fn is_data_present(encoded: &[u8]) -> bool {
    encoded.first() != Some(&VOID)
}

/// isEncodedObject: an object or array in some XContent.
pub fn is_encoded_object(encoded: &[u8]) -> bool {
    matches!(encoded.first(), Some(&(CBOR_OBJECT | JSON_OBJECT | YAML_OBJECT | SMILE_OBJECT)))
}

/// Why an encoded value cannot be written.
#[derive(Debug, Clone, PartialEq)]
pub enum DecodeError {
    /// IllegalArgumentException "Can't decode ..." (a value that is not
    /// one of the encodings)
    Invalid(String),
    /// a value this node cannot read (an object in a binary XContent)
    Unsupported(String),
}

/// decodeAndWrite: the value as the JSON builder writes it (nothing for
/// the void placeholder).
pub fn decode_and_write(out: &mut String, r: &[u8]) -> Result<(), DecodeError> {
    let invalid = || DecodeError::Invalid(format!("Can't decode {}", bytes_ref_string(r)));
    let Some(&tag) = r.first() else {
        return Err(invalid());
    };
    let body = &r[1..];
    match tag {
        STRING => out.push_str(&json::string(&String::from_utf8_lossy(body))),
        INTEGER => out.push_str(&i32::from_le_bytes(fixed(body).ok_or_else(invalid)?).to_string()),
        LONG => out.push_str(&i64::from_le_bytes(fixed(body).ok_or_else(invalid)?).to_string()),
        DOUBLE => out.push_str(&double_text(f64::from_le_bytes(fixed(body).ok_or_else(invalid)?))),
        FLOAT => out.push_str(&float_text(f32::from_le_bytes(fixed(body).ok_or_else(invalid)?))),
        BIG_INTEGER => out.push_str(&big_integer_string(body)),
        BIG_DECIMAL => {
            if r.len() < 5 {
                return Err(invalid());
            }
            let scale = i32::from_le_bytes(fixed(&body[..4]).ok_or_else(invalid)?);
            out.push_str(&big_decimal_string(&big_integer_string(&body[4..]), scale));
        }
        TRUE | FALSE => {
            if r.len() != 1 {
                return Err(invalid());
            }
            out.push_str(if tag == TRUE { "true" } else { "false" });
        }
        NULL => out.push_str("null"),
        BINARY => out.push_str(&json::string(&base64(body))),
        JSON_OBJECT => {
            let node = json::parse(body).map_err(|_| invalid())?;
            json::copy_structure(&node, out);
        }
        CBOR_OBJECT | YAML_OBJECT | SMILE_OBJECT => {
            return Err(DecodeError::Unsupported(
                "reading a synthetic _source value kept from a CBOR, YAML or SMILE document is not supported yet".into(),
            ))
        }
        VOID => {}
        _ => return Err(invalid()),
    }
    Ok(())
}

/// writeMerged: the values one field kept, as `"name":value` for one and
/// `"name":[...]` for several (an encoded array among several is spliced
/// into the outer array); None when no part holds anything.
pub fn write_merged(field_name: &str, parts: &[&[u8]]) -> Result<Option<String>, DecodeError> {
    if parts.is_empty() {
        return Ok(None);
    }
    let is_array = parts.len() > 1;
    let mut out = String::new();
    let mut started = false;
    let mut first_in_array = true;
    for part in parts {
        let mut value = String::new();
        if is_encoded_object(part) {
            if part.len() == 1 {
                // no token at all
                continue;
            }
            if part[0] != JSON_OBJECT {
                decode_and_write(&mut value, part)?;
            }
            let node = json::parse(&part[1..])
                .map_err(|_| DecodeError::Invalid(format!("Can't decode {}", bytes_ref_string(part))))?;
            start_field(&mut out, &mut started, field_name, is_array);
            match (&node.val, is_array) {
                (JVal::Arr(items), true) => {
                    for item in items {
                        separate(&mut out, &mut first_in_array);
                        json::copy_structure(item, &mut out);
                    }
                }
                _ => {
                    if is_array {
                        separate(&mut out, &mut first_in_array);
                    }
                    json::copy_structure(&node, &mut out);
                }
            }
        } else {
            start_field(&mut out, &mut started, field_name, is_array);
            if is_array {
                separate(&mut out, &mut first_in_array);
            }
            decode_and_write(&mut value, part)?;
            out.push_str(&value);
        }
    }
    if !started {
        return Ok(None);
    }
    if is_array {
        out.push(']');
    }
    Ok(Some(out))
}

fn start_field(out: &mut String, started: &mut bool, name: &str, is_array: bool) {
    if !*started {
        out.push_str(&json::string(name));
        out.push(':');
        if is_array {
            out.push('[');
        }
        *started = true;
    }
}

fn separate(out: &mut String, first: &mut bool) {
    if !*first {
        out.push(',');
    }
    *first = false;
}

fn fixed<const N: usize>(b: &[u8]) -> Option<[u8; N]> {
    b.get(..N).and_then(|s| s.try_into().ok())
}

/// Jackson's writeNumber(double): Double.toString, a non-finite value as
/// a quoted string.
fn double_text(d: f64) -> String {
    if d.is_finite() {
        crate::java_fmt::java_double(d)
    } else {
        json::string(&crate::java_fmt::java_double(d))
    }
}

fn float_text(f: f32) -> String {
    if f.is_finite() {
        crate::java_fmt::java_float(f)
    } else {
        json::string(&crate::java_fmt::java_float(f))
    }
}

/// BytesRef.toString: `[` hex bytes `]`.
fn bytes_ref_string(b: &[u8]) -> String {
    let hex: Vec<String> = b.iter().map(|x| format!("{x:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// Base64.getEncoder (Jackson's writeBinary default variant, padded).
pub(crate) fn base64(b: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// BigInteger(decimal text).toByteArray(): the minimal big-endian two's
/// complement bytes.
fn big_integer_to_byte_array(decimal: &str) -> Vec<u8> {
    let (negative, digits) = match decimal.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, decimal.strip_prefix('+').unwrap_or(decimal)),
    };
    // the magnitude, big-endian
    let mut mag: Vec<u8> = vec![0];
    for c in digits.bytes() {
        let mut carry = u32::from(c - b'0');
        for byte in mag.iter_mut().rev() {
            let v = u32::from(*byte) * 10 + carry;
            *byte = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            mag.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    if negative {
        // two's complement: invert, add one
        for byte in mag.iter_mut() {
            *byte = !*byte;
        }
        for byte in mag.iter_mut().rev() {
            let (v, overflow) = byte.overflowing_add(1);
            *byte = v;
            if !overflow {
                break;
            }
        }
        mag.insert(0, 0xff);
    } else {
        mag.insert(0, 0);
    }
    // minimal: drop sign-extension bytes that the next byte repeats
    while mag.len() > 1 && ((mag[0] == 0 && mag[1] & 0x80 == 0) || (mag[0] == 0xff && mag[1] & 0x80 != 0)) {
        mag.remove(0);
    }
    mag
}

/// new BigInteger(bytes).toString(): the decimal text of big-endian two's
/// complement bytes.
fn big_integer_string(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "0".into();
    }
    let negative = bytes[0] & 0x80 != 0;
    let mut mag: Vec<u8> = bytes.to_vec();
    if negative {
        for byte in mag.iter_mut() {
            *byte = !*byte;
        }
        for byte in mag.iter_mut().rev() {
            let (v, overflow) = byte.overflowing_add(1);
            *byte = v;
            if !overflow {
                break;
            }
        }
    }
    // repeated division by 10 of the big-endian magnitude
    let mut digits = Vec::new();
    while mag.iter().any(|&b| b != 0) {
        let mut rem = 0u32;
        for byte in mag.iter_mut() {
            let v = (rem << 8) | u32::from(*byte);
            *byte = (v / 10) as u8;
            rem = v % 10;
        }
        digits.push(b'0' + rem as u8);
    }
    if digits.is_empty() {
        digits.push(b'0');
    }
    if negative {
        digits.push(b'-');
    }
    digits.reverse();
    String::from_utf8(digits).expect("ASCII digits")
}

/// BigDecimal.toString of an unscaled value and a scale: plain notation
/// when the scale is not negative and the adjusted exponent is at least
/// -6, otherwise scientific notation.
fn big_decimal_string(unscaled: &str, scale: i32) -> String {
    let (sign, digits) = match unscaled.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", unscaled),
    };
    let adjusted = -(scale as i64) + (digits.len() as i64 - 1);
    if scale >= 0 && adjusted >= -6 {
        if scale == 0 {
            return format!("{sign}{digits}");
        }
        let scale = scale as usize;
        if digits.len() > scale {
            let (int, frac) = digits.split_at(digits.len() - scale);
            format!("{sign}{int}.{frac}")
        } else {
            format!("{sign}0.{}{digits}", "0".repeat(scale - digits.len()))
        }
    } else {
        let mut out = format!("{sign}{}", &digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        if adjusted >= 0 {
            out.push('+');
        }
        out.push_str(&adjusted.to_string());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(text: &str) -> Node {
        json::parse(text.as_bytes()).unwrap()
    }

    fn round_trip(text: &str) -> String {
        let mut out = String::new();
        decode_and_write(&mut out, &encode_token(&node(text))).unwrap();
        out
    }

    #[test]
    fn scalars_keep_jackson_number_types() {
        assert_eq!(encode_token(&node("5")), vec![b'I', 5, 0, 0, 0]);
        assert_eq!(encode_token(&node("-1")), vec![b'I', 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(encode_token(&node("2147483648"))[0], b'L');
        assert_eq!(encode_token(&node("9223372036854775808"))[0], b'i');
        assert_eq!(encode_token(&node("1.5"))[0], b'D');
        assert_eq!(encode_token(&node("\"ab\"")), b"Sab".to_vec());
        assert_eq!(encode_token(&node("true")), b"t".to_vec());
        assert_eq!(encode_token(&node("null")), b"n".to_vec());
        assert_eq!(encode_token(&node(r#"{"a": [1, 2.50]}"#)), br#"j{"a":[1,2.5]}"#.to_vec());
        for (text, shown) in [
            ("5", "5"),
            ("-0", "0"),
            ("2147483648", "2147483648"),
            ("9223372036854775808", "9223372036854775808"),
            ("-9223372036854775809", "-9223372036854775809"),
            ("1e2", "100.0"),
            ("\"x\\\"y\"", "\"x\\\"y\""),
            ("false", "false"),
            ("[1,{\"b\":null}]", "[1,{\"b\":null}]"),
        ] {
            assert_eq!(round_trip(text), shown, "{text}");
        }
    }

    #[test]
    fn big_numbers_use_java_layouts() {
        assert_eq!(big_integer_to_byte_array("128"), vec![0x00, 0x80]);
        assert_eq!(big_integer_to_byte_array("-128"), vec![0x80]);
        assert_eq!(big_integer_to_byte_array("-129"), vec![0xff, 0x7f]);
        assert_eq!(big_integer_to_byte_array("0"), vec![0x00]);
        assert_eq!(big_integer_string(&[0xff, 0x7f]), "-129");
        assert_eq!(big_decimal_string("12345", 2), "123.45");
        assert_eq!(big_decimal_string("5", 3), "0.005");
        assert_eq!(big_decimal_string("5", 10), "5E-10");
        assert_eq!(big_decimal_string("123", -2), "1.23E+4");
        let mut out = String::new();
        decode_and_write(&mut out, &[b'd', 2, 0, 0, 0, 0x30, 0x39]).unwrap();
        assert_eq!(out, "123.45");
    }

    #[test]
    fn merged_values() {
        let a = encode_token(&node("1"));
        let b = encode_token(&node("[2,3]"));
        let c = encode_token(&node(r#"{"x":1}"#));
        assert_eq!(write_merged("f", &[&a]).unwrap().unwrap(), r#""f":1"#);
        assert_eq!(write_merged("f", &[&a, &b]).unwrap().unwrap(), r#""f":[1,2,3]"#);
        assert_eq!(write_merged("f", &[&b]).unwrap().unwrap(), r#""f":[2,3]"#);
        assert_eq!(write_merged("f", &[&c, &a]).unwrap().unwrap(), r#""f":[{"x":1},1]"#);
        assert_eq!(write_merged("f", &[]).unwrap(), None);
        assert!(!is_data_present(&void_value()));
        assert!(is_encoded_object(&c));
    }
}
