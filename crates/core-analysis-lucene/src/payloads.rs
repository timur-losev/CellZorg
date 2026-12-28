// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/payloads/
//     {DelimitedPayloadTokenFilter,TypeAsPayloadTokenFilter,IntegerEncoder,
//     IdentityEncoder,PayloadHelper}.java
//   lucene/core/src/java/org/apache/lucene/util/ArrayUtil.java (parseInt)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// DelimitedPayloadTokenFilter: a term's text after the first delimiter
// becomes its payload, encoded by a PayloadEncoder, and is cut off. The
// float encoder is Float.parseFloat over the text (the JDK's), which the
// caller supplies with the other encoders here.

use crate::standard::{Analyzed, Token};

/// DelimitedPayloadTokenFilter.DEFAULT_DELIMITER
pub const DEFAULT_DELIMITER: u16 = b'|' as u16;

/// DelimitedPayloadTokenFilter: each term cut at its first `delimiter`
/// (a UTF-16 unit), the text after it encoded as the token's payload; a
/// term without the delimiter has no payload. An encoder's failure is the
/// stream's (incrementToken throws).
pub fn delimited_payload_filter<E>(
    mut input: Analyzed,
    delimiter: u16,
    mut encode: impl FnMut(&[u16]) -> Result<Vec<u8>, E>,
) -> Result<Analyzed, E> {
    for t in &mut input.tokens {
        set_payload(t, delimiter, &mut encode)?;
    }
    Ok(input)
}

fn set_payload<E>(t: &mut Token, delimiter: u16, encode: &mut impl FnMut(&[u16]) -> Result<Vec<u8>, E>) -> Result<(), E> {
    let units: Vec<u16> = t.term.encode_utf16().collect();
    match units.iter().position(|&u| u == delimiter) {
        Some(i) => {
            t.payload = Some(encode(&units[i + 1..])?);
            // termAtt.setLength(i): the delimiter is a whole unit, so the
            // cut never splits a pair a term of chars holds
            t.term = String::from_utf16_lossy(&units[..i]);
        }
        None => t.payload = None,
    }
    Ok(())
}

/// TypeAsPayloadTokenFilter: each token's type, in UTF-8, as its payload
/// (every token has a type here, none empty).
pub fn type_as_payload_filter(mut input: Analyzed) -> Analyzed {
    for t in &mut input.tokens {
        t.payload = Some(t.token_type.as_str().as_bytes().to_vec());
    }
    input
}

/// PayloadHelper.encodeFloat: the float's bits, big-endian.
pub fn encode_float(value: f32) -> Vec<u8> {
    value.to_bits().to_be_bytes().to_vec()
}

/// IntegerEncoder: ArrayUtil.parseInt of the text, big-endian
/// (PayloadHelper.encodeInt); the NumberFormatException's message.
pub fn encode_integer(units: &[u16]) -> Result<Vec<u8>, String> {
    Ok(parse_int(units)?.to_be_bytes().to_vec())
}

/// IdentityEncoder: the text in UTF-8.
pub fn encode_identity(units: &[u16]) -> Vec<u8> {
    String::from_utf16_lossy(units).into_bytes()
}

/// ArrayUtil.parseInt(chars, offset, len) in radix 10: an optional
/// minus, then digits as Character.digit reads them (every Unicode
/// decimal digit of the BMP), accumulated negatively so that
/// Integer.MIN_VALUE parses.
pub fn parse_int(units: &[u16]) -> Result<i32, String> {
    if units.is_empty() {
        return Err("chars length is 0".into());
    }
    let negative = units[0] == u16::from(b'-');
    if negative && units.len() == 1 {
        return Err("can't convert to an int".into());
    }
    let digits = if negative { &units[1..] } else { units };
    let unable = || "Unable to parse".to_string();
    const RADIX: i32 = 10;
    let max = i32::MIN / RADIX;
    let mut result: i32 = 0;
    for &u in digits {
        let digit = char::from_u32(u32::from(u)).and_then(java_digit).ok_or_else(unable)?;
        if max > result {
            return Err(unable());
        }
        let next = result.wrapping_mul(RADIX).wrapping_sub(digit);
        if next > result {
            return Err(unable());
        }
        result = next;
    }
    if !negative {
        result = result.wrapping_neg();
        if result < 0 {
            return Err(unable());
        }
    }
    Ok(result)
}

/// Character.digit(ch, 10) of a BMP char (a lone surrogate is none).
fn java_digit(c: char) -> Option<i32> {
    crate::core::java_is_digit(c).then(|| crate::filters::decimal_digit_value(c) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::whitespace_analyze;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn cuts_terms_at_the_delimiter() {
        let out = delimited_payload_filter(whitespace_analyze("foo|bar baz a|b|c |x"), DEFAULT_DELIMITER, |u| {
            Ok::<_, ()>(encode_identity(u))
        })
        .unwrap();
        let got: Vec<(&str, Option<&[u8]>)> = out.tokens.iter().map(|t| (t.term.as_str(), t.payload.as_deref())).collect();
        assert_eq!(
            got,
            [("foo", Some(&b"bar"[..])), ("baz", None), ("a", Some(&b"b|c"[..])), ("", Some(&b"x"[..]))]
        );
    }

    #[test]
    fn parses_ints_as_array_util_does() {
        assert_eq!(parse_int(&units("42")), Ok(42));
        assert_eq!(parse_int(&units("-2147483648")), Ok(i32::MIN));
        assert_eq!(parse_int(&units("2147483647")), Ok(i32::MAX));
        assert_eq!(parse_int(&units("2147483648")), Err("Unable to parse".into()));
        assert_eq!(parse_int(&units("")), Err("chars length is 0".into()));
        assert_eq!(parse_int(&units("-")), Err("can't convert to an int".into()));
        assert_eq!(parse_int(&units("+1")), Err("Unable to parse".into()));
        assert_eq!(parse_int(&units("١٢")), Ok(12));
        assert_eq!(encode_integer(&units("258")), Ok(vec![0, 0, 1, 2]));
        assert_eq!(encode_float(1.0), vec![0x3f, 0x80, 0, 0]);
    }
}
