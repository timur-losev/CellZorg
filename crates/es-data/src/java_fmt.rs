// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (output formats observed from Elasticsearch 9.6.0, whose
// JSON layer writes floats with Java's Float.toString / Double.toString rules;
// number parsing follows the grammars documented for Double.valueOf and
// BigDecimal(String)).
//
// Java-compatible rendering of floating-point numbers: ES prints doubles in
// responses and error messages with Double.toString. Java-compatible
// parsing of numeric text: Double.parseDouble / Float.parseFloat, the exact
// decimals of BigDecimal(String), and BytesRef's rendering in messages.

/// A float as Elasticsearch's JSON writes it: Float.toString, a value
/// that is not finite in quotes (Jackson's QUOTE_NON_NUMERIC_NUMBERS)
pub fn json_float(f: f32) -> String {
    if f.is_finite() {
        java_float(f)
    } else {
        format!("\"{}\"", java_float(f))
    }
}

/// Render an f32 exactly like Java's Float.toString (JDK 19+ shortest
/// representation): plain decimal for decimal exponents -3..=6 (always at
/// least one fractional digit), otherwise d.dddE[-]n.
pub fn java_float(f: f32) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = format!("{:e}", f); // shortest round-trip digits, e.g. "8.7546873e-1"
    let (mant, exp) = sci.split_once('e').expect("scientific format");
    let exp: i32 = exp.parse().expect("exponent");
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let rounds = |t: &str| t.parse::<f32>().ok() == Some(f.abs());
    let approx = format!("{:.40e}", f.abs());
    let (digits, exp) = two_digits_when_closer(digits, exp, approx.clone(), rounds);
    // an f32's decimal expansion has at most 112 significant digits
    let (digits, exp) = even_on_tie(digits, exp, &approx, || format!("{:.120e}", f.abs()), rounds);
    let mut out = String::new();
    if f < 0.0 {
        out.push('-');
    }
    if (-3..7).contains(&exp) {
        if exp >= 0 {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                out.push_str(&digits);
                out.push_str(&"0".repeat(int_len - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_len]);
                out.push('.');
                out.push_str(&digits[int_len..]);
            }
        } else {
            out.push_str("0.");
            out.push_str(&"0".repeat((-exp - 1) as usize));
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() > 1 {
            out.push_str(&digits[1..]);
        } else {
            out.push('0');
        }
        out.push('E');
        out.push_str(&exp.to_string());
    }
    out
}

/// Render an f64 exactly like Java's Double.toString (shortest repr; plain
/// decimal for decimal exponents -3..=6, otherwise d.dddE[-]n).
pub fn java_double(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = format!("{:e}", f);
    let (mant, exp) = sci.split_once('e').expect("scientific format");
    let exp: i32 = exp.parse().expect("exponent");
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let rounds = |t: &str| t.parse::<f64>().ok() == Some(f.abs());
    let approx = format!("{:.40e}", f.abs());
    let (digits, exp) = two_digits_when_closer(digits, exp, approx.clone(), rounds);
    // an f64's decimal expansion has at most 767 significant digits
    let (digits, exp) = even_on_tie(digits, exp, &approx, || format!("{:.800e}", f.abs()), rounds);
    java_layout(f < 0.0, &digits, exp)
}

/// Float.toString / Double.toString since JDK 19 choose among the decimals
/// that round to the value those of the shortest length, but when that
/// length is 1 those of length 2 as well, and take the one closest to the
/// value: a value with a wide rounding interval (the smallest subnormals)
/// prints two digits (Float.MIN_VALUE is 1.4E-45, not 1.0E-45). `exact`
/// is the value's decimal expansion ("d.ddd...e<n>"), `rounds` whether a
/// decimal rounds to the value. The digits and the exponent of the first.
fn two_digits_when_closer(digits: String, exp: i32, exact: String, rounds: impl Fn(&str) -> bool) -> (String, i32) {
    if digits.len() != 1 {
        return (digits, exp);
    }
    let (mant, e) = exact.split_once('e').expect("scientific format");
    let e: i32 = e.parse().expect("exponent");
    // the value in units of 10^(exp - 2)
    let v: f64 = mant.parse::<f64>().expect("digits") * 10f64.powi(e - exp + 2);
    // two-digit decimals c * 10^(exp - 1) and c * 10^(exp - 2), in units
    // of 10^(exp - 2)
    let mut candidates: Vec<(f64, u32, i32)> = (10..=99u32).flat_map(|c| [(c as f64 * 10.0, c, exp - 1), (c as f64, c, exp - 2)]).collect();
    candidates.sort_by(|a, b| (a.0 - v).abs().partial_cmp(&(b.0 - v).abs()).expect("finite"));
    for (_, c, q) in candidates {
        if rounds(&format!("{c}e{q}")) {
            return if c % 10 == 0 { ((c / 10).to_string(), q + 1) } else { (c.to_string(), q + 1) };
        }
    }
    (digits, exp)
}

/// Of two decimals of the shortest length equally close to the value,
/// Float.toString / Double.toString take the one with the even
/// significand, where Rust's shortest formatting takes the greater: a
/// value lying exactly halfway between them (0.126953125f prints
/// 0.12695312). `approx` is the value's decimal expansion to 41
/// significant digits ("d.ddd...e<n>"), `exact` gives it in full (asked
/// for only when `approx` shows a tie), `rounds` whether a decimal rounds
/// to the value. The digits and the exponent of the decimal.
fn even_on_tie(digits: String, exp: i32, approx: &str, exact: impl Fn() -> String, rounds: impl Fn(&str) -> bool) -> (String, i32) {
    let n = digits.len();
    // the expansion's digits when the value lies halfway after its n-th
    // significant digit, within the decade of `digits`
    let halfway = |expansion: &str| -> Option<u64> {
        let (mant, e) = expansion.split_once('e')?;
        if e.parse::<i32>().ok()? != exp {
            return None;
        }
        let all: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).collect();
        if all.len() <= n || all[n] != b'5' || all[n + 1..].iter().any(|&d| d != b'0') {
            return None;
        }
        std::str::from_utf8(&all[..n]).ok()?.parse().ok()
    };
    if halfway(approx).is_none() {
        return (digits, exp);
    }
    let Some(below) = halfway(&exact()) else { return (digits, exp) };
    let q = exp - n as i32 + 1;
    for c in [below, below + 1] {
        if c % 2 == 0 && rounds(&format!("{c}e{q}")) {
            let text = c.to_string();
            let trimmed = text.trim_end_matches('0');
            return (trimmed.to_string(), q + text.len() as i32 - 1);
        }
    }
    (digits, exp)
}

fn java_layout(negative: bool, digits: &str, exp: i32) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if (-3..7).contains(&exp) {
        if exp >= 0 {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                out.push_str(digits);
                out.push_str(&"0".repeat(int_len - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_len]);
                out.push('.');
                out.push_str(&digits[int_len..]);
            }
        } else {
            out.push_str("0.");
            out.push_str(&"0".repeat((-exp - 1) as usize));
            out.push_str(digits);
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() > 1 {
            out.push_str(&digits[1..]);
        } else {
            out.push('0');
        }
        out.push('E');
        out.push_str(&exp.to_string());
    }
    out
}

/// Why Double.parseDouble / Float.parseFloat rejected a text.
#[derive(Debug, PartialEq)]
pub enum JavaNumberError {
    /// NumberFormatException with this message
    Format(String),
    /// valid Java (a hexadecimal floating-point literal) that this port
    /// does not parse
    Unsupported(String),
}

/// String.trim: the characters up to U+0020 off both ends.
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// The decimal form of a Java floating-point literal (Double.valueOf's
/// grammar, after trimming): its text as Rust parses it, or None.
fn java_float_literal(t: &str) -> Option<String> {
    let (sign, body) = match t.as_bytes().first() {
        Some(b'+') | Some(b'-') => t.split_at(1),
        _ => ("", t),
    };
    match body {
        "NaN" => return Some("NaN".into()),
        "Infinity" => return Some(format!("{sign}inf")),
        _ => {}
    }
    let body = body.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(body);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || !digits(frac) || int.len() + frac.len() == 0 {
        return None;
    }
    if let Some(e) = exponent {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        if e.is_empty() || !digits(e) {
            return None;
        }
    }
    Some(format!("{sign}{body}"))
}

/// A hexadecimal floating-point literal: 0x, hex digits with an optional
/// point, a binary exponent (p, required), an optional f/F/d/D suffix.
fn is_java_hex_float(t: &str) -> bool {
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    let Some(rest) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) else {
        return false;
    };
    let rest = rest.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(rest);
    let Some((mantissa, exponent)) = rest.split_once(['p', 'P']) else {
        return false;
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    hex(int) && hex(frac) && int.len() + frac.len() > 0 && !exponent.is_empty() && exponent.bytes().all(|b| b.is_ascii_digit())
}

fn java_parse<T: std::str::FromStr>(s: &str) -> Result<T, JavaNumberError> {
    let t = java_trim(s);
    if t.is_empty() {
        return Err(JavaNumberError::Format("empty String".into()));
    }
    if is_java_hex_float(t) {
        return Err(JavaNumberError::Unsupported(format!("hexadecimal floating-point literal [{t}]")));
    }
    // a second decimal point among the leading digits and points (after
    // a sign; not in NaN or Infinity) is its own message (observed:
    // `1.2.3.4`, `..5`)
    let unsigned = t.strip_prefix(['-', '+']).unwrap_or(t);
    if unsigned.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').filter(|b| *b == b'.').count() > 1 {
        return Err(JavaNumberError::Format("multiple points".into()));
    }
    java_float_literal(t)
        .and_then(|lit| lit.parse().ok())
        .ok_or_else(|| JavaNumberError::Format(format!("For input string: \"{t}\"")))
}

/// The stack frames of the NumberFormatException Double.parseDouble
/// throws for `s`, innermost first, as the JDK that Elasticsearch 9.6.0
/// bundles reports them. Observed: a text empty once trimmed fails in
/// readJavaFormatString itself; a symbolic text (after a sign, starting
/// with I or N) in scanSymbolic, at the line of its first letter; a second
/// point in checkMultiplePoints; a text without digits, an exponent
/// without digits, a hexadecimal text and characters after the number
/// each in check, called from their own line.
pub fn parse_double_frames(s: &str) -> Vec<String> {
    const FD: &str = "java.base/jdk.internal.math.FloatingDecimal";
    let read = |line: u32| format!("{FD}.readJavaFormatString(FloatingDecimal.java:{line})");
    let check = || format!("{FD}.check(FloatingDecimal.java:1751)");
    let t = java_trim(s);
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    let mut frames = if t.is_empty() {
        vec![read(1319)]
    } else if body.starts_with('I') || body.starts_with('N') {
        let line = if body.starts_with('I') { 1335 } else { 1339 };
        vec![check(), format!("{FD}.scanSymbolic(FloatingDecimal.java:1724)"), read(line)]
    } else if body.starts_with("0x") || body.starts_with("0X") {
        vec![check(), read(1407)]
    } else {
        let digits_end = body.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(body.len());
        let mantissa = &body[..digits_end];
        let rest = &body[digits_end..];
        let line = if mantissa.matches('.').count() > 1 {
            0
        } else if !mantissa.chars().any(|c| c.is_ascii_digit()) {
            1374
        } else {
            match rest.strip_prefix(['e', 'E']) {
                Some(exp) => {
                    let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
                    if exp.starts_with(|c: char| c.is_ascii_digit()) {
                        1415
                    } else {
                        1396
                    }
                }
                None => 1415,
            }
        };
        match line {
            0 => vec![format!("{FD}.checkMultiplePoints(FloatingDecimal.java:1735)"), read(1369)],
            line => vec![check(), read(line)],
        }
    };
    frames.push(format!("{FD}.parseDouble(FloatingDecimal.java:61)"));
    frames.push("java.base/java.lang.Double.parseDouble(Double.java:993)".to_string());
    frames
}

/// Double.parseDouble: the trimmed text as a decimal literal (optional
/// sign, digits with an optional point and exponent, an optional f/F/d/D
/// suffix), NaN or Infinity, correctly rounded.
pub fn java_parse_double(s: &str) -> Result<f64, JavaNumberError> {
    java_parse(s)
}

/// Float.parseFloat: Double.parseDouble's grammar, rounded once, to float.
pub fn java_parse_float(s: &str) -> Result<f32, JavaNumberError> {
    java_parse(s)
}

/// BytesRef.toString: the bytes in lowercase hex between brackets,
/// separated by spaces (`[61 62]`); ES prints query values that came as
/// strings this way in some messages.
pub fn bytes_ref_string(s: &str) -> String {
    let hex: Vec<String> = s.bytes().map(|b| format!("{b:x}")).collect();
    format!("[{}]", hex.join(" "))
}

/// An exact decimal as BigDecimal(String) reads it: digits * 10^exponent.
#[derive(Debug, Clone, PartialEq)]
pub struct JavaDecimal {
    pub negative: bool,
    /// ASCII digits without leading zeros (empty for zero)
    pub digits: Vec<u8>,
    pub exponent: i64,
}

impl JavaDecimal {
    /// BigDecimal(String): an optional sign, digits with at most one
    /// decimal point, an optional exponent. A character outside that
    /// grammar fails with BigDecimal's NumberFormatException message.
    pub fn parse(s: &str) -> Result<JavaDecimal, String> {
        let bytes = s.as_bytes();
        let mut i = 0;
        let negative = matches!(bytes.first(), Some(b'-'));
        if matches!(bytes.first(), Some(b'-') | Some(b'+')) {
            i = 1;
        }
        let mut digits = Vec::new();
        let mut scale: i64 = 0;
        let mut dot = false;
        let mut exponent: i64 = 0;
        let mut seen_digit = false;
        let bad = |c: char| format!("Character {c} is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.");
        let chars: Vec<char> = s[i..].chars().collect();
        let mut k = 0;
        while k < chars.len() {
            let c = chars[k];
            match c {
                '0'..='9' => {
                    seen_digit = true;
                    digits.push(c as u8);
                    if dot {
                        scale += 1;
                    }
                }
                '.' if dot => return Err("Character array contains more than one decimal point.".into()),
                '.' => dot = true,
                'e' | 'E' => {
                    let rest: String = chars[k + 1..].iter().collect();
                    let unsigned = rest.strip_prefix(['+', '-']).unwrap_or(&rest);
                    if unsigned.is_empty() {
                        return Err("No exponent digits.".into());
                    }
                    if let Some(c) = unsigned.chars().find(|c| !c.is_ascii_digit()) {
                        return Err(bad(c));
                    }
                    exponent = rest.parse::<i64>().map_err(|_| "Exponent overflow.".to_string())?;
                    if i32::try_from(exponent).is_err() {
                        return Err("Exponent overflow.".into());
                    }
                    break;
                }
                c => return Err(bad(c)),
            }
            k += 1;
        }
        if !seen_digit {
            return Err("No digits found.".into());
        }
        let first = digits.iter().position(|d| *d != b'0').unwrap_or(digits.len());
        Ok(JavaDecimal { negative, digits: digits[first..].to_vec(), exponent: exponent - scale })
    }

    /// The value truncated toward zero (BigDecimal.toBigInteger) when it
    /// fits an i128, and whether a fraction was cut off.
    fn integer_part(&self) -> Option<(i128, bool)> {
        if self.digits.is_empty() {
            return Some((0, false));
        }
        let int_len = self.digits.len() as i64 + self.exponent;
        if int_len > 38 {
            return None;
        }
        if int_len <= 0 {
            return Some((0, true));
        }
        let int_len = int_len as usize;
        let mut int: i128 = 0;
        for k in 0..int_len {
            let d = self.digits.get(k).map_or(0, |d| (d - b'0') as i128);
            int = int * 10 + d;
        }
        let frac = self.digits.iter().skip(int_len).any(|d| *d != b'0');
        Some((if self.negative { -int } else { int }, frac))
    }

    /// compareTo against an integer.
    pub fn cmp_integer(&self, bound: i128) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match self.integer_part() {
            None => {
                if self.negative {
                    Less
                } else {
                    Greater
                }
            }
            Some((int, frac)) => match int.cmp(&bound) {
                Equal if frac => {
                    if self.negative {
                        Less
                    } else {
                        Greater
                    }
                }
                // a fraction never crosses the next integer
                o => o,
            },
        }
    }

    /// BigDecimal.toBigInteger().longValue() for a value within the long
    /// range.
    pub fn truncated_long(&self) -> Option<i64> {
        self.integer_part().and_then(|(int, _)| i64::try_from(int).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_double_failures_have_the_frames_observed() {
        let lines = |s: &str| {
            parse_double_frames(s)
                .iter()
                .filter(|f| f.contains("FloatingDecimal.") && !f.contains(".parseDouble("))
                .map(|f| f.rsplit(':').next().unwrap().trim_end_matches(')').parse::<u32>().unwrap())
                .collect::<Vec<_>>()
        };
        for (s, expected) in [
            ("", vec![1319]),
            (" ", vec![1319]),
            ("abc", vec![1751, 1374]),
            ("-.", vec![1751, 1374]),
            ("e5", vec![1751, 1374]),
            ("--1", vec![1751, 1374]),
            ("1e", vec![1751, 1396]),
            ("1.e", vec![1751, 1396]),
            ("1ee5", vec![1751, 1396]),
            ("1.5e3z", vec![1751, 1415]),
            ("1x2", vec![1751, 1415]),
            (" 1 2", vec![1751, 1415]),
            ("0x10", vec![1751, 1407]),
            ("Infinityx", vec![1751, 1724, 1335]),
            ("N", vec![1751, 1724, 1339]),
            ("1.2.3", vec![1735, 1369]),
        ] {
            assert_eq!(lines(s), expected, "{s:?}");
        }
        assert!(parse_double_frames("x").last().unwrap().ends_with("Double.parseDouble(Double.java:993)"));
    }

    #[test]
    fn java_float_formats() {
        assert_eq!(java_float(1.0), "1.0");
        assert_eq!(java_float(0.87546873), "0.87546873");
        assert_eq!(java_float(1.9967283e-5), "1.9967283E-5");
        assert_eq!(java_float(100.0), "100.0");
        assert_eq!(java_float(0.001), "0.001");
        assert_eq!(java_float(1.0e7), "1.0E7");
        assert_eq!(java_float(9_999_999.0), "9999999.0");
        assert_eq!(java_float(-2.5), "-2.5");
        assert_eq!(java_double(12_345_678.0), "1.2345678E7");
        assert_eq!(java_double(3.0), "3.0");
        assert_eq!(java_double(1_796_520_000_000.0), "1.79652E12");
        assert_eq!(java_double(0.1 + 0.2), "0.30000000000000004");
        // JDK 19+: two digits when closer than the shortest one
        assert_eq!(java_float(f32::from_bits(1)), "1.4E-45");
        assert_eq!(java_float(f32::from_bits(2)), "2.8E-45");
        assert_eq!(java_float(f32::from_bits(3)), "4.2E-45");
        assert_eq!(java_double(f64::from_bits(1)), "4.9E-324");
        assert_eq!(java_double(f64::from_bits(2)), "9.9E-324");
        assert_eq!(java_float(0.1), "0.1");
        assert_eq!(java_float(2.0), "2.0");
        assert_eq!(java_float(1.0e10), "1.0E10");
        // halfway between two shortest decimals: the even one (as
        // Elasticsearch prints these _score values)
        assert_eq!(java_float(0.126953125), "0.12695312");
        assert_eq!(java_float(0.0556640625), "0.055664062");
        assert_eq!(java_float(0.158203125), "0.15820312");
        assert_eq!(java_float(0.87546873), "0.87546873");
    }

    #[test]
    fn halfway_values_take_the_even_decimal() {
        // every f32 k / 2^m printed as Rust prints it differs from Java's
        // choice only on a tie, and then by one in the last digit
        for m in 1..=30 {
            for k in (1u32..2000).step_by(7) {
                let f = k as f32 / (1u64 << m) as f32;
                let java = java_float(f);
                let back: f32 = java.parse().unwrap();
                assert_eq!(back, f, "{java} does not round to {f}");
                let last = java.trim_end_matches(|c: char| !c.is_ascii_digit()).chars().last().unwrap();
                let rust = format!("{f}");
                if java.replace("E", "e") != rust && !java.contains('E') {
                    assert!(last.to_digit(10).unwrap() % 2 == 0, "{java} (rust {rust})");
                }
            }
        }
    }

    #[test]
    fn java_number_parsing() {
        assert_eq!(java_parse_double(" 1.5 "), Ok(1.5));
        assert_eq!(java_parse_double("1e2f"), Ok(100.0));
        assert_eq!(java_parse_double("-Infinity"), Ok(f64::NEG_INFINITY));
        assert!(java_parse_double("NaN").unwrap().is_nan());
        assert_eq!(java_parse_double(".5"), Ok(0.5));
        let multiple = Err(JavaNumberError::Format("multiple points".into()));
        assert_eq!(java_parse_double("1.2.3.4"), multiple);
        assert_eq!(java_parse_double("-..5"), multiple);
        assert_eq!(java_parse_double("1.2.x"), multiple);
        assert_eq!(java_parse_double("1.2e3.4"), Err(JavaNumberError::Format("For input string: \"1.2e3.4\"".into())));
        assert_eq!(java_parse_double("5."), Ok(5.0));
        assert_eq!(java_parse_double(" abc "), Err(JavaNumberError::Format("For input string: \"abc\"".into())));
        assert_eq!(java_parse_double("inf"), Err(JavaNumberError::Format("For input string: \"inf\"".into())));
        assert_eq!(java_parse_double("0x10"), Err(JavaNumberError::Format("For input string: \"0x10\"".into())));
        assert_eq!(java_parse_double("0x1.8p1"), Err(JavaNumberError::Unsupported("hexadecimal floating-point literal [0x1.8p1]".into())));
        assert_eq!(java_parse_double(""), Err(JavaNumberError::Format("empty String".into())));
        assert_eq!(java_parse_double("1e"), Err(JavaNumberError::Format("For input string: \"1e\"".into())));
        assert_eq!(java_parse_float("0.1"), Ok(0.1f32));
        assert_eq!(bytes_ref_string("Infinity"), "[49 6e 66 69 6e 69 74 79]");
    }

    #[test]
    fn big_decimals() {
        use std::cmp::Ordering::*;
        let d = |s: &str| JavaDecimal::parse(s).unwrap();
        assert_eq!(d("1.0E10").truncated_long(), Some(10_000_000_000));
        assert_eq!(d("-1.9").truncated_long(), Some(-1));
        assert_eq!(d("9223372036854775807.5").cmp_integer(i64::MAX as i128), Greater);
        assert_eq!(d("-9223372036854775808.5").cmp_integer(i64::MIN as i128), Less);
        assert_eq!(d("9223372036854775807").cmp_integer(i64::MAX as i128), Equal);
        assert_eq!(d("1e40").cmp_integer(i64::MAX as i128), Greater);
        assert_eq!(d("0.000").truncated_long(), Some(0));
        assert_eq!(
            JavaDecimal::parse(" 1").unwrap_err(),
            "Character   is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark."
        );
        assert!(JavaDecimal::parse("true").unwrap_err().starts_with("Character t is neither"));
    }
}
