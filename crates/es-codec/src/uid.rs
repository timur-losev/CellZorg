// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/Uid.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// _id term encoding: numeric ids (ASCII digits, leading zeros included) pack
// as BCD nibbles behind a 0xFE flag byte (0xF terminator nibble for odd
// lengths); ids that are URL-safe base64 without padding are stored as their
// decoded bytes (0xFD escape byte in front when the first byte is >= 0xFD, so
// they cannot be mistaken for the other two forms); everything else is UTF-8
// behind a 0xFF flag byte.

pub const NUMERIC: u8 = 0xFE;
pub const UTF8: u8 = 0xFF;

/// Uid.encodeId
pub fn encode_id(id: &str) -> Vec<u8> {
    assert!(!id.is_empty(), "Ids can't be empty");
    if is_positive_numeric(id) {
        encode_numeric_id(id)
    } else if is_url_base64_without_padding(id) {
        let mut b = base64_url_decode(id.as_bytes());
        if b[0] >= BASE64_ESCAPE {
            b.insert(0, BASE64_ESCAPE);
        }
        b
    } else {
        let mut b = Vec::with_capacity(1 + id.len());
        b.push(UTF8);
        b.extend_from_slice(id.as_bytes());
        b
    }
}

/// Numbers.isPositiveNumeric: every char is an ASCII digit (leading zeros
/// allowed; the BCD form keeps them).
fn is_positive_numeric(id: &str) -> bool {
    id.bytes().all(|c| c.is_ascii_digit())
}

fn encode_numeric_id(id: &str) -> Vec<u8> {
    let b = id.as_bytes();
    let mut out = Vec::with_capacity(1 + (b.len() + 1) / 2);
    out.push(NUMERIC);
    let mut i = 0;
    while i < b.len() {
        let b1 = b[i] - b'0';
        let b2 = if i + 1 == b.len() { 0x0F } else { b[i + 1] - b'0' };
        out.push((b1 << 4) | b2);
        i += 2;
    }
    out
}

/// Uid.isURLBase64WithoutPadding: a length that unpadded base64 can have, a
/// last symbol whose unused low bits are zero, and only URL-safe symbols.
fn is_url_base64_without_padding(id: &str) -> bool {
    let length = id.encode_utf16().count();
    let last = id.chars().last().unwrap_or(' ');
    match length & 3 {
        1 => return false,
        2 if !matches!(last, 'A' | 'Q' | 'g' | 'w') => return false,
        3 if !matches!(last, 'A' | 'E' | 'I' | 'M' | 'Q' | 'U' | 'Y' | 'c' | 'g' | 'k' | 'o' | 's' | 'w' | '0' | '4' | '8') => {
            return false
        }
        _ => {}
    }
    id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Base64.getUrlDecoder().decode for unpadded input already validated by
/// is_url_base64_without_padding.
fn base64_url_decode(s: &[u8]) -> Vec<u8> {
    fn sextet(c: u8) -> u32 {
        match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'-' => 62,
            _ => 63,
        }
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (k, c) in chunk.iter().enumerate() {
            n |= sextet(*c) << (18 - 6 * k);
        }
        let bytes = chunk.len() * 6 / 8;
        for k in 0..bytes {
            out.push((n >> (16 - 8 * k)) as u8);
        }
    }
    out
}

/// Base64.getUrlDecoder().decode where its bytes are certain: URL-safe
/// symbols, unpadded or padded with `=` to a multiple of 4 (the decoder
/// takes padding as the end of the data without requiring it), and no
/// bits set past the last byte. None for anything else, which the decoder
/// rejects or reads leniently; callers refuse those. (Plumbing over
/// isURLBase64WithoutPadding, no further port.)
pub fn url_base64_decode(text: &str) -> Option<Vec<u8>> {
    let unpadded = match text.len() % 4 {
        0 if text.ends_with("==") => &text[..text.len() - 2],
        0 if text.ends_with('=') => &text[..text.len() - 1],
        _ => text,
    };
    let padded = unpadded.len() != text.len();
    if (padded && unpadded.len() % 4 == 0) || !is_url_base64_without_padding(unpadded) {
        return None;
    }
    Some(base64_url_decode(unpadded.as_bytes()))
}

/// Uid.decodeId: 0xFE numeric BCD (0xF terminator), 0xFF UTF-8, otherwise
/// URL-safe unpadded base64 of the bytes (0xFD escape byte stripped).
pub fn decode_id(b: &[u8]) -> String {
    assert!(!b.is_empty(), "ids can't be empty");
    match b[0] {
        NUMERIC => {
            let mut out = String::with_capacity((b.len() - 1) * 2);
            for (i, byte) in b[1..].iter().enumerate() {
                out.push((b'0' + (byte >> 4)) as char);
                let low = byte & 0x0F;
                if i == b.len() - 2 && low == 0x0F {
                    break;
                }
                out.push((b'0' + low) as char);
            }
            out
        }
        UTF8 => String::from_utf8_lossy(&b[1..]).into_owned(),
        BASE64_ESCAPE => base64_url_nopad(&b[1..]),
        _ => base64_url_nopad(b),
    }
}

pub const BASE64_ESCAPE: u8 = 0xFD;

/// Strings.BASE_64_NO_PADDING_URL_ENCODER
pub fn base64_url_nopad(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = match chunk.len() {
            3 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8 | chunk[2] as u32,
            2 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8,
            _ => (chunk[0] as u32) << 16,
        };
        let chars = chunk.len() + 1;
        for k in 0..chars {
            out.push(ALPHABET[(n >> (18 - 6 * k) & 0x3F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_base64_decodes_only_certain_input() {
        assert_eq!(url_base64_decode(""), Some(vec![]));
        assert_eq!(url_base64_decode("QUJD"), Some(b"ABC".to_vec()));
        assert_eq!(url_base64_decode("QQ"), Some(b"A".to_vec()));
        assert_eq!(url_base64_decode("QQ=="), Some(b"A".to_vec()));
        assert_eq!(url_base64_decode("QUI="), Some(b"AB".to_vec()));
        assert_eq!(url_base64_decode("_-8"), Some(vec![0xff, 0xef]));
        for bad in ["A", "QR", "QQ=", "Q===", "QUJD====", "!!", "QU+D", "QU/D", "QQ==QQ"] {
            assert_eq!(url_base64_decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn numeric_ids_round_trip() {
        for id in ["0", "7", "42", "123", "1000000"] {
            assert_eq!(decode_id(&encode_id(id)), id);
        }
    }

    #[test]
    fn base64_ids_round_trip_and_escape() {
        // "d0": a 2-symbol tail must end in A/Q/g/w, so this is UTF-8
        assert_eq!(encode_id("d0"), vec![UTF8, b'd', b'0']);
        // "dA" is base64 for the single byte 0x74
        assert_eq!(encode_id("dA"), vec![0x74]);
        for id in ["d0", "dA", "AAAA", "_w", "__8", "-_-_", "Zm9vYmFy", "QQ"] {
            assert_eq!(decode_id(&encode_id(id)), id, "{id}");
        }
        // first decoded byte 0xFF -> escaped
        assert_eq!(encode_id("_w"), vec![BASE64_ESCAPE, 0xFF]);
        assert_eq!(encode_id("007"), vec![NUMERIC, 0x00, 0x7F]);
        assert_eq!(decode_id(&encode_id("007")), "007");
    }

    #[test]
    fn utf8_ids_round_trip() {
        for id in ["abc!", "x y", "id-with:colon"] {
            assert_eq!(decode_id(&encode_id(id)), id);
        }
    }
}
