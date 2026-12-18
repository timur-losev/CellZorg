// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (output formats observed from Elasticsearch 9.6.0, whose
// JSON layer writes floats with Java's Float.toString / Double.toString rules).
//
// Java-compatible rendering of floating-point numbers: ES prints doubles in
// responses and error messages with Double.toString.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
