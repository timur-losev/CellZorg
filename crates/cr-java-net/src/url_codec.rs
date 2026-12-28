// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-net/urlcodec.md
// No Elastic source code consulted.

//! java.net.URLEncoder.encode(s, UTF_8) and URLDecoder.decode(s, UTF_8)
//! as the JDK bundled with the reference distribution behaves.
//!
//! A Rust string holds no unpaired surrogate, which Java strings can pass
//! through the decoder and name in its message (spec §4): such a unit is
//! never input here, and a message naming one of a pair's halves shows it
//! as U+FFFD.

/// The decoder's IllegalArgumentException
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IllegalArgument {
    message: String,
}

impl IllegalArgument {
    pub fn class_name(&self) -> &'static str {
        "java.lang.IllegalArgumentException"
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

/// URLEncoder.encode(s, UTF_8) (spec §1): `a-z A-Z 0-9 . - * _` kept, a
/// space as `+`, every other character as `%XX` of its UTF-8 bytes in
/// upper-case hex.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '*' | '_' => out.push(c),
            ' ' => out.push('+'),
            _ => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

/// An ASCII hex digit's value (spec §2.2: no other digit is accepted)
fn hex_value(unit: u16) -> Option<u8> {
    match unit {
        0x30..=0x39 => Some((unit - 0x30) as u8),
        0x41..=0x46 => Some((unit - 0x41 + 10) as u8),
        0x61..=0x66 => Some((unit - 0x61 + 10) as u8),
        _ => None,
    }
}

/// URLDecoder.decode(s, UTF_8) (spec §2): `+` as a space, each run of
/// `%XX` escapes decoded as UTF-8 on its own, every other unit copied.
/// The first failure from the left fails the whole value.
pub fn decode(s: &str) -> Result<String, IllegalArgument> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let n = units.len();
    let mut out: Vec<u16> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        match units[i] {
            0x2B => {
                out.push(0x20);
                i += 1;
            }
            0x25 => {
                let mut bytes = Vec::new();
                while i < n && units[i] == 0x25 {
                    // fewer than two units after the `%`
                    if n - (i + 1) < 2 {
                        return Err(IllegalArgument { message: "URLDecoder: Incomplete trailing escape (%) pattern".into() });
                    }
                    let mut value = 0u8;
                    for &unit in &units[i + 1..i + 3] {
                        let Some(v) = hex_value(unit) else {
                            return Err(IllegalArgument {
                                message: format!(
                                    "URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"{}\" = {unit}",
                                    String::from_utf16_lossy(&[unit])
                                ),
                            });
                        };
                        value = value * 16 + v;
                    }
                    bytes.push(value);
                    i += 3;
                }
                out.extend(decode_utf8(&bytes));
            }
            unit => {
                out.push(unit);
                i += 1;
            }
        }
    }
    Ok(String::from_utf16_lossy(&out))
}

/// A run's bytes as UTF-8 (spec §2.3): each maximal invalid subpart as one
/// U+FFFD, except that ED takes A0..BF as its second byte, a complete or
/// incomplete surrogate sequence then being one U+FFFD.
fn decode_utf8(bytes: &[u8]) -> Vec<u16> {
    const REPLACEMENT: u16 = 0xFFFD;
    const CONT: (u8, u8) = (0x80, 0xBF);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let lead = bytes[i];
        let ranges: &[(u8, u8)] = match lead {
            0x00..=0x7F => {
                out.push(lead as u16);
                i += 1;
                continue;
            }
            0xC2..=0xDF => &[CONT],
            0xE0 => &[(0xA0, 0xBF), CONT],
            0xE1..=0xEF => &[CONT, CONT],
            0xF0 => &[(0x90, 0xBF), CONT, CONT],
            0xF1..=0xF3 => &[CONT, CONT, CONT],
            0xF4 => &[(0x80, 0x8F), CONT, CONT],
            _ => {
                out.push(REPLACEMENT);
                i += 1;
                continue;
            }
        };
        let mut accepted = 0;
        while accepted < ranges.len() {
            let (lo, hi) = ranges[accepted];
            match bytes.get(i + 1 + accepted) {
                Some(&b) if (lo..=hi).contains(&b) => accepted += 1,
                _ => break,
            }
        }
        if accepted < ranges.len() {
            out.push(REPLACEMENT);
            i += 1 + accepted;
            continue;
        }
        let seq = &bytes[i..i + 1 + accepted];
        i += 1 + accepted;
        if lead == 0xED && seq[1] >= 0xA0 {
            out.push(REPLACEMENT);
            continue;
        }
        let cp = match seq.len() {
            2 => (u32::from(seq[0] & 0x1F) << 6) | u32::from(seq[1] & 0x3F),
            3 => (u32::from(seq[0] & 0x0F) << 12) | (u32::from(seq[1] & 0x3F) << 6) | u32::from(seq[2] & 0x3F),
            _ => {
                (u32::from(seq[0] & 0x07) << 18)
                    | (u32::from(seq[1] & 0x3F) << 12)
                    | (u32::from(seq[2] & 0x3F) << 6)
                    | u32::from(seq[3] & 0x3F)
            }
        };
        let c = char::from_u32(cp).expect("a scalar value");
        let mut buf = [0u16; 2];
        out.extend_from_slice(c.encode_utf16(&mut buf));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> String {
        decode(s).unwrap()
    }

    fn e(s: &str) -> String {
        decode(s).unwrap_err().message().to_string()
    }

    #[test]
    fn encoding() {
        assert_eq!(encode(""), "");
        assert_eq!(encode("aZ09.-*_"), "aZ09.-*_");
        assert_eq!(encode("a b"), "a+b");
        assert_eq!(encode("~&=+/%"), "%7E%26%3D%2B%2F%25");
        assert_eq!(encode("\u{e9}"), "%C3%A9");
        assert_eq!(encode("\u{1F600}"), "%F0%9F%98%80");
        assert_eq!(encode("entity_3789"), "entity_3789");
        assert_eq!(encode("Apple Inc"), "Apple+Inc");
    }

    #[test]
    fn decoding() {
        assert_eq!(d(""), "");
        assert_eq!(d("%41+%42"), "A B");
        assert_eq!(d("a%41b"), "aAb");
        assert_eq!(d("%2B"), "+");
        assert_eq!(d("%2541"), "%41");
        assert_eq!(d("%c3%a9"), "\u{e9}");
        assert_eq!(d("caf%C3%A9+%E2%82%AC%F0%9F%98%80.txt"), "caf\u{e9} \u{20ac}\u{1F600}.txt");
        // runs broken by `+` or a plain unit
        assert_eq!(d("%C3+%A9"), "\u{FFFD} \u{FFFD}");
        assert_eq!(d("%E2+%82%AC"), "\u{FFFD} \u{FFFD}\u{FFFD}");
        assert_eq!(d("%C3%2B%A9"), "\u{FFFD}+\u{FFFD}");
    }

    #[test]
    fn replacements() {
        let cases: &[(&str, &str)] = &[
            ("%80%80%80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%FF%41", "\u{FFFD}A"),
            ("%C3%C3%A9", "\u{FFFD}\u{e9}"),
            ("%E2%82", "\u{FFFD}"),
            ("%E2%41%AC", "\u{FFFD}A\u{FFFD}"),
            ("%F0%41%98%80", "\u{FFFD}A\u{FFFD}\u{FFFD}"),
            ("%F0%9F%98%F0%9F%98%80", "\u{FFFD}\u{1F600}"),
            ("%C0%80", "\u{FFFD}\u{FFFD}"),
            ("%E0%80%80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%E0%A0%80", "\u{800}"),
            ("%F0%80%80%80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%ED%A0%80", "\u{FFFD}"),
            ("%ED%A0%BD%ED%B8%80", "\u{FFFD}\u{FFFD}"),
            ("%ED%A0", "\u{FFFD}"),
            ("%ED%80", "\u{FFFD}"),
            ("%ED%9F%BF", "\u{D7FF}"),
            ("%F4%90%80%80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%F4%90%80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%F4%8F%BF%BF", "\u{10FFFF}"),
            ("%FC%84%80%80%80%80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("%EF%BB%BFabc", "\u{FEFF}abc"),
        ];
        for (input, expected) in cases {
            assert_eq!(d(input), *expected, "{input}");
        }
    }

    #[test]
    fn failures() {
        const INCOMPLETE: &str = "URLDecoder: Incomplete trailing escape (%) pattern";
        for s in ["%", "a%", "%%", "%4", "%g", "%+", "%\u{e9}", "%41%", "%41%4", "%C3%A9%"] {
            assert_eq!(e(s), INCOMPLETE, "{s}");
        }
        let illegal = |c: &str, n: u32| {
            format!("URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"{c}\" = {n}")
        };
        assert_eq!(e("%4g"), illegal("g", 103));
        assert_eq!(e("%zg"), illegal("z", 122));
        assert_eq!(e("%%41"), illegal("%", 37));
        assert_eq!(e("%-1"), illegal("-", 45));
        assert_eq!(e("%\u{22}4"), illegal("\"", 34));
        assert_eq!(e("%\u{ff10}\u{ff11}"), illegal("\u{ff10}", 65296));
        assert_eq!(e("%\u{664}\u{661}"), illegal("\u{664}", 1636));
        assert_eq!(e("%C3%A9%zz"), illegal("z", 122));
        // the high surrogate of a pair, named alone (shown as U+FFFD)
        assert_eq!(e("%\u{1F600}"), illegal("\u{FFFD}", 55357));
    }
}
