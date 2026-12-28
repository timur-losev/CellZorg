// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-net/idn.md
// No Elastic source code consulted.
//
// java.net.IDN.toUnicode(String) with flag 0: the input split into labels
// at the four IDNA separators and joined again with '.', each ACE label
// ("xn--", any ASCII case) Punycode-decoded (RFC 3492) and kept only when
// the ToASCII round trip gives the label back, ignoring ASCII case; every
// other label, and every label that fails, returned as it was.
//
// Nameprep (RFC 3491) is implemented only so far as the round trip needs
// to see that it would change or refuse the decoded text: the prohibited
// code points of RFC 3454's tables C.1.2 and C.2.2 to C.9 (and the code
// points B.1 maps to nothing) fail, and so does a non-ASCII character that
// is not its own lower case, which B.2's case folding would change (an
// ASCII one is lowered too, but the comparison ignores ASCII case). The rest of it,
// NFKC and B.2 beyond lower-casing under the Unicode 3.2 tables, the
// unassigned code points of table A.1 and the bidi rule, is not implemented
// (DIVERGENCES D-0130): an ACE label whose decoded text only those would
// change or refuse is decoded where the JDK returns it unchanged, and a
// non-ASCII label that nameprep would turn into an ACE label is returned
// unchanged instead of decoded (spec §5.3). ACE labels written by an IDNA
// encoder, which the public suffix rules are, decode as the JDK decodes
// them.

use std::borrow::Cow;

/// The label separators: FULL STOP, IDEOGRAPHIC FULL STOP, FULLWIDTH FULL
/// STOP and HALFWIDTH IDEOGRAPHIC FULL STOP (spec §2.1).
fn is_separator(c: char) -> bool {
    matches!(c, '.' | '\u{3002}' | '\u{FF0E}' | '\u{FF61}')
}

/// IDN.toUnicode(s): borrowed when nothing changes.
pub fn to_unicode(s: &str) -> Cow<'_, str> {
    let mut out: Option<String> = None;
    let mut start = 0;
    let mut labels = s.char_indices().filter(|&(_, c)| is_separator(c)).map(|(i, c)| (i, i + c.len_utf8())).collect::<Vec<_>>();
    labels.push((s.len(), s.len()));
    for (index, &(end, next)) in labels.iter().enumerate() {
        let label = &s[start..end];
        let converted = label_to_unicode(label);
        let separator_kept = next == end || &s[end..next] == ".";
        if out.is_none() && (converted.is_some() || !separator_kept) {
            out = Some(s[..start].to_string());
        }
        if let Some(o) = &mut out {
            o.push_str(converted.as_deref().unwrap_or(label));
            if index + 1 < labels.len() {
                o.push('.');
            }
        }
        start = next;
    }
    match out {
        Some(o) => Cow::Owned(o),
        None => Cow::Borrowed(s),
    }
}

/// The per-label rule (spec §3): Some(decoded) on success, None when the
/// label is returned as it was.
fn label_to_unicode(label: &str) -> Option<String> {
    if !label.is_ascii() {
        // nameprep is not implemented (D-0130): the label is returned as
        // it was, as for every non-ASCII label nameprep keeps non-ACE
        return None;
    }
    let prefix = label.get(..4)?;
    if !prefix.eq_ignore_ascii_case("xn--") {
        return None;
    }
    let decoded = punycode_decode(&label[4..])?;
    let ascii = round_trip_to_ascii(&decoded)?;
    ascii.eq_ignore_ascii_case(label).then_some(decoded)
}

/// ToASCII of the decoded text, as the round trip applies it (spec §7):
/// None where ToASCII fails or splits the text into other labels.
fn round_trip_to_ascii(decoded: &str) -> Option<String> {
    if decoded.chars().any(is_separator) {
        // ToASCII splits the text into labels of its own: the result is
        // not the one label decoded
        return None;
    }
    if decoded.chars().any(|c| prohibited_or_mapped(c) || (!c.is_ascii() && c.to_lowercase().ne(std::iter::once(c)))) {
        // nameprep refuses the text, or maps it to another one: either way
        // the round trip cannot give the label back
        return None;
    }
    if decoded.is_ascii() {
        // returned unchanged, so never equal to an ACE label (or too long)
        return (1..=63).contains(&decoded.len()).then(|| decoded.to_string());
    }
    if decoded.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xn--")) {
        // "The input starts with the ACE Prefix"
        return None;
    }
    let ace = format!("xn--{}", punycode_encode(decoded)?);
    (1..=63).contains(&ace.len()).then_some(ace)
}

/// RFC 3454 tables C.1.2, C.2.2, C.3, C.4, C.5, C.6, C.7, C.8 and C.9
/// (the prohibitions nameprep lists), and table B.1 (mapped to nothing).
fn prohibited_or_mapped(c: char) -> bool {
    let c = c as u32;
    matches!(c,
        // C.1.2 non-ASCII space characters
        0x00A0 | 0x1680 | 0x2000..=0x200B | 0x202F | 0x205F | 0x3000
        // C.2.2 non-ASCII control characters
        | 0x0080..=0x009F | 0x06DD | 0x070F | 0x180E | 0x200C | 0x200D | 0x2028 | 0x2029
        | 0x2060..=0x2063 | 0x206A..=0x206F | 0xFEFF | 0xFFF9..=0xFFFC | 0x1D173..=0x1D17A
        // C.3 private use
        | 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
        // C.4 non-character code points
        | 0xFDD0..=0xFDEF
        // C.5 surrogates (never in a Rust string), C.6, C.7
        | 0xD800..=0xDFFF | 0xFFFD | 0x2FF0..=0x2FFB
        // C.8 change display properties or deprecated
        | 0x0340 | 0x0341 | 0x200E | 0x200F | 0x202A..=0x202E
        // C.9 tagging characters
        | 0xE0001 | 0xE0020..=0xE007F
        // B.1 commonly mapped to nothing
        | 0x00AD | 0x034F | 0x1806 | 0x180B..=0x180D | 0xFE00..=0xFE0F
    ) || (c & 0xFFFE) == 0xFFFE
}

// RFC 3492 §5 parameters
const BASE: u32 = 36;
const TMIN: u32 = 1;
const TMAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 128;

/// RFC 3492 §6.1
fn adapt(mut delta: u32, num_points: u32, first_time: bool) -> u32 {
    delta = if first_time { delta / DAMP } else { delta / 2 };
    delta += delta / num_points;
    let mut k = 0;
    while delta > ((BASE - TMIN) * TMAX) / 2 {
        delta /= BASE - TMIN;
        k += BASE;
    }
    k + (((BASE - TMIN + 1) * delta) / (delta + SKEW))
}

/// The digit values: a-z 0..25, 0-9 26..35, either case (spec §3.1).
fn digit_value(c: u8) -> Option<u32> {
    match c {
        b'a'..=b'z' => Some((c - b'a') as u32),
        b'A'..=b'Z' => Some((c - b'A') as u32),
        b'0'..=b'9' => Some((c - b'0') as u32 + 26),
        _ => None,
    }
}

fn encode_digit(d: u32) -> char {
    if d < 26 {
        (b'a' + d as u8) as char
    } else {
        (b'0' + (d - 26) as u8) as char
    }
}

fn threshold(k: u32, bias: u32) -> u32 {
    if k <= bias {
        TMIN
    } else if k >= bias + TMAX {
        TMAX
    } else {
        k - bias
    }
}

/// RFC 3492 §6.2 over an ASCII input: the basic code points before the
/// last '-', then the deltas; no mixed-case annotation. A code point
/// beyond U+10FFFF, a surrogate (which nameprep prohibits) and an overflow
/// fail.
fn punycode_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let (basic, digits) = match bytes.iter().rposition(|&b| b == b'-') {
        Some(d) => (&bytes[..d], &bytes[d + 1..]),
        None => (&bytes[..0], bytes),
    };
    let mut output: Vec<char> = basic.iter().map(|&b| b as char).collect();
    let (mut n, mut i, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    let mut pos = 0;
    while pos < digits.len() {
        let old_i = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            let digit = digit_value(*digits.get(pos)?)?;
            pos += 1;
            i = i.checked_add(digit.checked_mul(w)?)?;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k += BASE;
        }
        let len = output.len() as u32 + 1;
        bias = adapt(i - old_i, len, old_i == 0);
        n = n.checked_add(i / len)?;
        i %= len;
        output.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(output.into_iter().collect())
}

/// RFC 3492 §6.3: lowercase digits, the basic code points as they are.
fn punycode_encode(input: &str) -> Option<String> {
    let chars: Vec<u32> = input.chars().map(|c| c as u32).collect();
    let mut output: String = input.chars().filter(char::is_ascii).collect();
    let b = output.len() as u32;
    let mut h = b;
    if b > 0 {
        output.push('-');
    }
    let (mut n, mut delta, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    while (h as usize) < chars.len() {
        let m = chars.iter().copied().filter(|&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(h + 1)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    output.push(encode_digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                output.push(encode_digit(q));
                bias = adapt(delta, h + 1, h == b);
                delta = 0;
                h += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_split_and_joined_with_full_stops() {
        for (input, expected) in [
            ("", ""),
            (".", "."),
            ("..", ".."),
            ("\u{3002}", "."),
            (".\u{3002}\u{FF0E}\u{FF61}", "...."),
            ("a\u{3002}b", "a.b"),
            ("A\u{3002}B", "A.B"),
            ("a\u{FF0E}", "a."),
            ("\u{FF0E}a", ".a"),
            ("xn--p1ai\u{3002}\u{3002}xn--p1ai", "\u{440}\u{444}..\u{440}\u{444}"),
            (".xn--p1ai.", ".\u{440}\u{444}."),
            ("\u{516C}\u{53F8}\u{3002}\u{9999}\u{6E2F}", "\u{516C}\u{53F8}.\u{9999}\u{6E2F}"),
            ("a\u{FE52}b", "a\u{FE52}b"),
            ("COM", "COM"),
        ] {
            assert_eq!(to_unicode(input), expected, "{input:?}");
        }
        assert!(matches!(to_unicode("www.example.com"), Cow::Borrowed(_)));
    }

    #[test]
    fn ace_labels_decode_when_they_round_trip() {
        for (input, expected) in [
            ("xn--p1ai", "\u{440}\u{444}"),
            ("XN--P1AI", "\u{440}\u{444}"),
            ("Xn--p1ai", "\u{440}\u{444}"),
            ("xn--55qx5d", "\u{516C}\u{53F8}"),
            ("XN--55QX5D", "\u{516C}\u{53F8}"),
            ("xn--ABC-dma", "ABC\u{E9}"),
            ("XN--ABC-DMA", "ABC\u{E9}"),
            ("XN--9CA", "\u{E9}"),
            ("xn--a b-dma", "a b\u{E9}"),
            ("xn-- -bga", " \u{E9}"),
            ("xn--4xa", "\u{3C3}"),
            ("xn--j50i", "\u{20000}"),
            ("xn--zzzzzzz", "\u{7BA5}\u{7CEA}\u{7E16}"),
            ("xn--zz!.xn--p1ai", "xn--zz!.\u{440}\u{444}"),
            ("xn--p1ai\u{3002}xn--zz!", "\u{440}\u{444}.xn--zz!"),
        ] {
            assert_eq!(to_unicode(input), expected, "{input:?}");
        }
        let long_ok = format!("xn--{}-u3e", "a".repeat(55));
        assert_eq!(to_unicode(&long_ok), format!("{}\u{E9}", "a".repeat(55)));
    }

    #[test]
    fn failing_labels_come_back_unchanged() {
        let too_long = format!("xn--{}-v6e", "a".repeat(56));
        for input in [
            "xn--", "xn---", "xn----", "xn--abc-", "xn--ABC-", "xn--a!b", "xn--zz!", "xn--55qx5d!", "xn--_", "xn--55qx5d-",
            "xn--p1ai-", "xn--p1ai--", "xn---p1ai", "xn--a-b-c", "xn--99999999999999a", "xn--zzzzzzzzzzzzzzzzzz",
            "xn--ab-cja0439b", "xn--a.b-dma", "xn--a", "xn--p1ai-a", "xn--bc-3fa", "xn--s0ai", "xn--ci8c", "xn--zn7c",
            "xn--1n7c", "xn--0y0c", "xn--1426e", "xn--ab-cja0003a", "xn--ab-cja6992a", "xn--ab-5da5v", "xn--ib9b", "xn--a-9z5g", "xn-", "xn-p1ai", "ab--p1ai", &too_long,
        ] {
            assert_eq!(to_unicode(input), input, "{input:?}");
        }
    }

    #[test]
    fn encoding_matches_the_rfc_samples() {
        assert_eq!(punycode_encode("\u{440}\u{444}").as_deref(), Some("p1ai"));
        assert_eq!(punycode_encode("\u{516C}\u{53F8}").as_deref(), Some("55qx5d"));
        assert_eq!(punycode_encode("abc\u{E9}").as_deref(), Some("abc-dma"));
        // RFC 3492 §7.1 (L): Japanese, with basic code points kept as given
        assert_eq!(
            punycode_encode("3\u{5E74}B\u{7D44}\u{91D1}\u{516B}\u{5148}\u{751F}").as_deref(),
            Some("3B-ww4c5e180e575a65lsy2b")
        );
    }
}
