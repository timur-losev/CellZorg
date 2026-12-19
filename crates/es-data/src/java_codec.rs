// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (behavior of the JDK's java.util.Base64 basic and URL
// decoders and java.util.HexFormat as Elasticsearch 9.6.0 exposes them in
// dense_vector error messages and time series ids; no JDK or Elastic source
// consulted for this file).
//
// The decoders dense_vector values go through: Base64.getDecoder() (the
// RFC 4648 basic alphabet, padding optional, nothing but the alphabet
// allowed) and HexFormat.of().parseHex (upper and lower case digits, no
// delimiters). Their IllegalArgumentException messages reach responses, so
// they are reproduced as the JDK words them. Base64.getUrlDecoder() decodes
// the same way with the URL and filename safe alphabet (a time series id
// that fails it is an invalid id).

/// The value of an input byte in the basic alphabet (or the URL and
/// filename safe one); -2 for the pad, -1 for anything else.
fn base64_value(b: u8, url: bool) -> i32 {
    match b {
        b'A'..=b'Z' => (b - b'A') as i32,
        b'a'..=b'z' => (b - b'a') as i32 + 26,
        b'0'..=b'9' => (b - b'0') as i32 + 52,
        b'+' if !url => 62,
        b'/' if !url => 63,
        b'-' if url => 62,
        b'_' if url => 63,
        b'=' => -2,
        _ => -1,
    }
}

/// Base64.Decoder.decode on bytes (a String goes in as its ISO-8859-1
/// bytes: see latin1). Err is the IllegalArgumentException message.
pub fn base64_decode(src: &[u8]) -> Result<Vec<u8>, String> {
    decode(src, false)
}

/// Base64.getUrlDecoder().decode: the same with the URL and filename safe
/// alphabet.
pub fn base64_url_decode(src: &[u8]) -> Result<Vec<u8>, String> {
    decode(src, true)
}

fn decode(src: &[u8], url: bool) -> Result<Vec<u8>, String> {
    let sl = src.len();
    if sl == 0 {
        return Ok(Vec::new());
    }
    if sl < 2 {
        return Err("Input byte[] should at least have 2 bytes for base64 bytes".into());
    }
    let mut dst = Vec::with_capacity(sl / 4 * 3 + 3);
    let mut sp = 0;
    let mut bits: u32 = 0;
    let mut shiftto: i32 = 18;
    while sp < sl {
        let raw = src[sp];
        sp += 1;
        let b = base64_value(raw, url);
        if b < 0 {
            if b == -2 {
                // "=" with nothing before it in the unit, or a unit of two
                // characters whose pad is not doubled
                if (shiftto == 6 && (sp == sl || {
                    let next = src[sp];
                    sp += 1;
                    next != b'='
                })) || shiftto == 18
                {
                    return Err("Input byte array has wrong 4-byte ending unit".into());
                }
                break;
            }
            // Integer.toString of the (signed) byte, in base 16
            return Err(format!("Illegal base64 character {}", java_hex(raw as i8 as i32)));
        }
        bits |= (b as u32) << shiftto;
        shiftto -= 6;
        if shiftto < 0 {
            dst.push((bits >> 16) as u8);
            dst.push((bits >> 8) as u8);
            dst.push(bits as u8);
            shiftto = 18;
            bits = 0;
        }
    }
    match shiftto {
        6 => dst.push((bits >> 16) as u8),
        0 => {
            dst.push((bits >> 16) as u8);
            dst.push((bits >> 8) as u8);
        }
        12 => return Err("Last unit does not have enough valid bits".into()),
        _ => {}
    }
    if sp < sl {
        return Err(format!("Input byte array has incorrect ending byte at {sp}"));
    }
    Ok(dst)
}

/// Integer.toString(v, 16)
fn java_hex(v: i32) -> String {
    if v < 0 {
        format!("-{:x}", -(v as i64))
    } else {
        format!("{v:x}")
    }
}

/// String.getBytes(ISO_8859_1): a char past U+00FF becomes '?'. Base64
/// decoding a String goes through these bytes.
pub fn latin1(s: &str) -> Vec<u8> {
    s.encode_utf16().map(|c| if c <= 0xFF { c as u8 } else { b'?' }).collect()
}

/// HexFormat.isHexDigit
pub fn is_hex_digit(c: u32) -> bool {
    matches!(c, 0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66)
}

fn hex_digit_value(c: u32) -> Option<u8> {
    char::from_u32(c).and_then(|c| c.to_digit(16)).filter(|_| is_hex_digit(c)).map(|d| d as u8)
}

/// HexFormat.of().parseHex(String): an even number of hex digits. The
/// failure is an IllegalArgumentException, or a NumberFormatException for a
/// character that is not a digit (`number_format` set).
pub fn parse_hex(s: &str) -> Result<Vec<u8>, HexError> {
    let chars: Vec<u16> = s.encode_utf16().collect();
    if chars.len() % 2 != 0 {
        return Err(HexError { number_format: false, message: format!("string length not even: {}", chars.len()) });
    }
    let mut out = Vec::with_capacity(chars.len() / 2);
    for pair in chars.chunks(2) {
        let mut byte = 0u8;
        for &c in pair {
            let Some(d) = hex_digit_value(c as u32) else {
                let shown = char::from_u32(c as u32).map(String::from).unwrap_or_else(|| String::from_utf16_lossy(&[c]));
                return Err(HexError { number_format: true, message: format!("not a hexadecimal digit: \"{shown}\" = {c}") });
            };
            byte = (byte << 4) | d;
        }
        out.push(byte);
    }
    Ok(out)
}

/// A HexFormat failure.
#[derive(Debug, PartialEq)]
pub struct HexError {
    /// a NumberFormatException (else an IllegalArgumentException)
    pub number_format: bool,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_like_the_jdk() {
        assert_eq!(base64_decode(b"AQID").unwrap(), vec![1, 2, 3]);
        assert_eq!(base64_decode(b"AQI=").unwrap(), vec![1, 2]);
        assert_eq!(base64_decode(b"AQI").unwrap(), vec![1, 2]);
        assert_eq!(base64_decode(b"AQ==").unwrap(), vec![1]);
        assert_eq!(base64_decode(b"AQ").unwrap(), vec![1]);
        assert_eq!(base64_decode(b"").unwrap(), Vec::<u8>::new());
        assert_eq!(base64_decode(b"0102").unwrap(), vec![0xd3, 0x5d, 0x36]);
        assert_eq!(base64_decode(b"A").unwrap_err(), "Input byte[] should at least have 2 bytes for base64 bytes");
        assert_eq!(base64_decode(b"AQIDB").unwrap_err(), "Last unit does not have enough valid bits");
        assert_eq!(base64_decode(b"AQ=A").unwrap_err(), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(base64_decode(b"=AAA").unwrap_err(), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(base64_decode(b"AQ==AQ").unwrap_err(), "Input byte array has incorrect ending byte at 4");
        assert_eq!(base64_decode(b"zz_z").unwrap_err(), "Illegal base64 character 5f");
        assert_eq!(base64_decode(&[b'A', 0xC3, b'A', b'A']).unwrap_err(), "Illegal base64 character -3d");
    }

    #[test]
    fn hex_like_the_jdk() {
        assert_eq!(parse_hex("01027f").unwrap(), vec![1, 2, 0x7f]);
        assert_eq!(parse_hex("ABcd").unwrap(), vec![0xab, 0xcd]);
        assert_eq!(parse_hex("010").unwrap_err().message, "string length not even: 3");
        let e = parse_hex("0g").unwrap_err();
        assert!(e.number_format);
        assert_eq!(e.message, "not a hexadecimal digit: \"g\" = 103");
    }
}
