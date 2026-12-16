// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/Uid.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// _id term encoding: positive-numeric ids pack as BCD nibbles behind a 0xFE
// flag byte (0xF terminator nibble for odd lengths); everything else that the
// demo needs uses the 0xFF UTF-8 flag. Base64 ids (0xFD escape) not yet ported.

pub const NUMERIC: u8 = 0xFE;
pub const UTF8: u8 = 0xFF;

pub fn encode_id(id: &str) -> Vec<u8> {
    assert!(!id.is_empty(), "ids can't be empty");
    if is_positive_numeric(id) {
        encode_numeric_id(id)
    } else {
        assert!(
            !is_url_base64_without_padding(id),
            "base64-shaped ids need the 0xFD escape encoding (not ported yet): {id}"
        );
        let mut b = Vec::with_capacity(1 + id.len());
        b.push(UTF8);
        b.extend_from_slice(id.as_bytes());
        b
    }
}

fn is_positive_numeric(id: &str) -> bool {
    // Numbers.isPositiveNumeric: digits only, no leading zero (unless "0"... Java
    // rejects leading zeros entirely for len > 1)
    let b = id.as_bytes();
    if b.is_empty() || (b.len() > 1 && b[0] == b'0') {
        return false;
    }
    b.iter().all(|c| c.is_ascii_digit())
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

fn is_url_base64_without_padding(id: &str) -> bool {
    // conservative mirror: length that could be unpadded base64 and charset check
    id.len() % 4 != 1
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
