// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-math/biginteger.md (§3.1)
// No Elastic source code consulted. No JDK source code consulted.

//! `Character.digit(char, radix)` as the number parsers apply it to each
//! UTF-16 unit: any decimal digit (general category Nd) of the Basic
//! Multilingual Plane, and for radixes above 10 the ASCII and fullwidth
//! Latin letters.

/// Character.getType's DECIMAL_DIGIT_NUMBER
const ND: u8 = 9;

/// The digit value of a UTF-16 unit in a radix (2..=36), if it is one.
pub(crate) fn digit(unit: u16, radix: u32) -> Option<u32> {
    let c = u32::from(unit);
    let value = match c {
        0x30..=0x39 => c - 0x30,
        0x41..=0x5a => c - 0x41 + 10,
        0x61..=0x7a => c - 0x61 + 10,
        // FULLWIDTH LATIN CAPITAL and SMALL LETTER A..Z
        0xff21..=0xff3a => c - 0xff21 + 10,
        0xff41..=0xff5a => c - 0xff41 + 10,
        _ if cr_java_regex::character_type(c) == ND => nd_value(c),
        _ => return None,
    };
    (value < radix).then_some(value)
}

/// A decimal digit's value: Unicode lays the Nd characters out in runs of
/// ten, zero first, so the value is the distance from the start of the
/// contiguous Nd range modulo ten.
fn nd_value(c: u32) -> u32 {
    let mut start = c;
    while start > 0 && cr_java_regex::character_type(start - 1) == ND {
        start -= 1;
    }
    (c - start) % 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_of_any_script() {
        assert_eq!(digit(u16::from(b'7'), 10), Some(7));
        assert_eq!(digit(u16::from(b'f'), 16), Some(15));
        assert_eq!(digit(u16::from(b'F'), 15), None);
        assert_eq!(digit(0x0663, 10), Some(3));
        assert_eq!(digit(0xff12, 10), Some(2));
        assert_eq!(digit(0xff21, 16), Some(10));
        assert_eq!(digit(0x00b2, 10), None);
        assert_eq!(digit(0x2163, 10), None);
        assert_eq!(digit(0x2212, 10), None);
        assert_eq!(digit(0xd835, 10), None);
    }
}
