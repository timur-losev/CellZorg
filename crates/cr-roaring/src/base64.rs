// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/roaring/errors.md (§2)
// No Elastic source code consulted. No JDK source code consulted.

//! The standard (RFC 4648 basic) base64 decoding of a `bitmap_terms`
//! value, with the exact failure of each input the reference node
//! refuses (errors.md §2).

use crate::JavaError;

fn illegal(reason: String) -> JavaError {
    JavaError::new("illegal_argument_exception", Some(reason))
}

fn sextet(b: u8) -> Option<u32> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// Decodes `text` (errors.md §2, steps 0 to 5).
pub fn decode(text: &str) -> Result<Vec<u8>, JavaError> {
    // step 0: one byte per UTF-16 unit, a unit past U+00FF as `?`
    let src: Vec<u8> = text.encode_utf16().map(|u| if u <= 0xFF { u as u8 } else { 0x3F }).collect();
    // step 1
    if src.is_empty() {
        return Ok(Vec::new());
    }
    // step 2
    if src.len() == 1 {
        return Err(illegal("Input byte[] should at least have 2 bytes for base64 bytes".into()));
    }
    let wrong_ending = || illegal("Input byte array has wrong 4-byte ending unit".into());
    let mut out = Vec::with_capacity(src.len() / 4 * 3 + 2);
    let mut bits: u32 = 0;
    let mut k = 0;
    let mut pos = 0;
    // step 3: scan until the end or a stop at padding
    while pos < src.len() {
        let b = src[pos];
        if b == b'=' {
            match k {
                0 => return Err(wrong_ending()),
                1 => break,
                2 => {
                    if src.get(pos + 1) != Some(&b'=') {
                        return Err(wrong_ending());
                    }
                    pos += 2;
                    break;
                }
                _ => {
                    pos += 1;
                    break;
                }
            }
        }
        let Some(s) = sextet(b) else {
            // the byte as a signed value in lowercase hex
            let signed = b as i8 as i32;
            let shown = if signed < 0 { format!("-{:x}", -signed) } else { format!("{signed:x}") };
            return Err(illegal(format!("Illegal base64 character {shown}")));
        };
        bits = (bits << 6) | s;
        k += 1;
        pos += 1;
        if k == 4 {
            out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            bits = 0;
            k = 0;
        }
    }
    // step 4: the last unit (its unused low bits are not checked)
    match k {
        1 => return Err(illegal("Last unit does not have enough valid bits".into())),
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => {}
    }
    // step 5: characters after the stop
    if pos < src.len() {
        return Err(illegal(format!("Input byte array has incorrect ending byte at {pos}")));
    }
    Ok(out)
}

/// The standard base64 encoding, with padding (format.md §1).
pub fn encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let v = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= n {
                out.push(ALPHABET[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(s: &str) -> String {
        decode(s).unwrap_err().reason.unwrap_or_default()
    }

    #[test]
    fn decodes_like_the_reference() {
        assert_eq!(decode("OjAAAAEAAAAAAAEAEAAAAAUACgA=").unwrap(), decode("OjAAAAEAAAAAAAEAEAAAAAUACgA").unwrap());
        assert_eq!(encode(&decode("OjAAAAEAAAAAAAEAEAAAAAUACgA=").unwrap()), "OjAAAAEAAAAAAAEAEAAAAAUACgA=");
        assert_eq!(decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(reason("A"), "Input byte[] should at least have 2 bytes for base64 bytes");
        assert_eq!(reason("=="), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(reason("AAAA="), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(reason("AA=B"), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(reason("A==="), "Last unit does not have enough valid bits");
        assert_eq!(reason("AAAAA"), "Last unit does not have enough valid bits");
        assert_eq!(reason("AA==!"), "Input byte array has incorrect ending byte at 4");
        assert_eq!(reason("A-"), "Illegal base64 character 2d");
        assert_eq!(reason("A\u{e9}"), "Illegal base64 character -17");
        assert_eq!(reason("A\n"), "Illegal base64 character a");
        // non-zero unused bits are accepted
        assert_eq!(decode("AB==").unwrap(), vec![0]);
    }
}
