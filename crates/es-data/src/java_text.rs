// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (implements the behaviour the Java SE API specification
// documents for java.text.DecimalFormat with the symbols of Locale.ROOT;
// details the specification leaves open were checked black-box against the
// JDK bundled with Elasticsearch 9.6.0, on a corpus of random patterns and
// values; no JDK or Elasticsearch source was transcribed)
//
// Elasticsearch formats numbers with a java.text.DecimalFormat pattern
// wherever a request gives a numeric `format` (DocValueFormat.Decimal: doc
// value fields, aggregation keys and values). This module compiles such a
// pattern and formats longs and doubles as the JDK does:
//
// * The pattern is a positive subpattern and an optional negative one
//   (`;`): prefix, number, suffix. The number has an integer part (`#`
//   digits, then `0` digits, `,` grouping), an optional fraction (`0` digits,
//   then `#` digits) and an optional exponent (`E` and `0` digits). A
//   negative subpattern gives only the negative prefix and suffix. Affixes
//   take quoted text, `%` (times 100) and `‰` (times 1000).
// * A double is written with its shortest representation's digits (those
//   of Double.toString), padded with zeros, and rounded HALF_EVEN on its
//   exact binary value (0.15 rounds to 0.1, as it is 0.1499...).
// * Scientific notation: with more maximum than minimum integer digits
//   (and more than one) the exponent is a multiple of the maximum
//   ("engineering"); otherwise the mantissa has exactly the minimum number of
//   integer digits. The mantissa has at most maxInt + maxFrac significant
//   digits and at least minInt + minFrac.
//
// Number characters in a suffix resume the number (`0x0` has two integer
// digits and the suffix x), as the JDK reads them. Patterns that also put
// an exponent there are refused as not supported, never guessed. The
// currency sign is Locale.ROOT's: the symbol ¤, doubled the code XXX.
//
// Parsing (DecimalFormat.parse) is lenient in the JDK: it reads the longest
// number at the start of the text and ignores the rest ("12a" is 12, "1e5"
// is 1). Only plain decimal texts under a pattern without affixes or
// multiplier are parsed here (parse_plain), where the result is the text's
// decimal value correctly rounded to a double; checked black-box on random
// texts of up to 18 digits. Callers refuse every other text explicitly.

use std::cmp::Ordering;

/// A pattern the JDK refuses (IllegalArgumentException, its message) or
/// one this port does not model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternError {
    Illegal(String),
    NotSupported(String),
}

/// A compiled java.text.DecimalFormat over DecimalFormatSymbols(Locale.ROOT)
/// with the default rounding mode, HALF_EVEN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecimalFormat {
    pos_prefix: String,
    pos_suffix: String,
    neg_prefix: String,
    neg_suffix: String,
    multiplier: i32,
    /// the grouping size, when grouping is used
    grouping: Option<usize>,
    min_int: usize,
    /// `usize::MAX` outside scientific notation
    max_int: usize,
    min_frac: usize,
    max_frac: usize,
    always_point: bool,
    /// the minimum exponent digits of scientific notation
    min_exp: Option<usize>,
}

const ZERO: u8 = b'0';
const INFINITY: &str = "\u{221E}";

fn malformed(pattern: &str) -> PatternError {
    PatternError::Illegal(format!("Malformed pattern \"{pattern}\""))
}

/// Affix text and the multiplier characters met while reading it.
struct Affix {
    text: String,
    percent: usize,
    per_mille: usize,
}

/// Reads affix characters from `chars[*i..]` until a number character or
/// `;`; quotes give literal text. `marks`
/// counts the percent and per mille characters of the subpattern: a second
/// one fails at once. A suffix after an exponent (`after_exponent`) may
/// not hold another `E`.
fn read_affix(
    pattern: &str,
    chars: &[char],
    i: &mut usize,
    marks: &mut usize,
    after_exponent: bool,
) -> Result<Affix, PatternError> {
    let mut affix = Affix { text: String::new(), percent: 0, per_mille: 0 };
    while *i < chars.len() {
        let c = chars[*i];
        match c {
            '0' | '#' | ',' | '.' | ';' => return Ok(affix),
            '\'' => {
                *i += 1;
                if chars.get(*i) == Some(&'\'') {
                    // '' is a quote
                    affix.text.push('\'');
                    *i += 1;
                    continue;
                }
                loop {
                    match chars.get(*i) {
                        None => return Err(malformed(pattern)),
                        Some('\'') if chars.get(*i + 1) == Some(&'\'') => {
                            affix.text.push('\'');
                            *i += 2;
                        }
                        Some('\'') => {
                            *i += 1;
                            break;
                        }
                        Some(&q) => {
                            affix.text.push(q);
                            *i += 1;
                        }
                    }
                }
                continue;
            }
            '%' | '\u{2030}' => {
                *marks += 1;
                if *marks > 1 {
                    return Err(PatternError::Illegal(format!(
                        "Too many percent/per mille characters in pattern \"{pattern}\""
                    )));
                }
                if c == '%' {
                    affix.percent += 1;
                } else {
                    affix.per_mille += 1;
                }
            }
            'E' if after_exponent => {
                return Err(PatternError::NotSupported(format!(
                    "the number format pattern [{pattern}] (an exponent character in the suffix of an exponent) is not supported yet"
                )))
            }
            // Locale.ROOT's currency (XXX): its symbol, doubled its code
            '\u{00A4}' if chars.get(*i + 1) == Some(&'\u{00A4}') => {
                affix.text.push_str("XXX");
                *i += 2;
                continue;
            }
            _ => {}
        }
        affix.text.push(c);
        *i += 1;
    }
    Ok(affix)
}

/// The counts of the number part of a positive subpattern.
#[derive(Default)]
struct Number {
    digit_left: usize,
    zero: usize,
    digit_right: usize,
    decimal_pos: Option<usize>,
    /// digits since the last grouping separator of the integer part
    grouping: Option<usize>,
    min_exp: Option<usize>,
}

/// Reads number characters into `n`: those of a number and, when a
/// suffix holds number characters, the ones that resume it.
fn read_number(pattern: &str, chars: &[char], i: &mut usize, n: &mut Number) -> Result<(), PatternError> {
    while *i < chars.len() {
        match chars[*i] {
            '#' => {
                if n.zero > 0 {
                    n.digit_right += 1;
                } else {
                    n.digit_left += 1;
                }
                if n.decimal_pos.is_none() {
                    if let Some(g) = n.grouping.as_mut() {
                        *g += 1;
                    }
                }
            }
            '0' => {
                if n.digit_right > 0 {
                    return Err(PatternError::Illegal(format!("Unexpected '0' in pattern \"{pattern}\"")));
                }
                n.zero += 1;
                if n.decimal_pos.is_none() {
                    if let Some(g) = n.grouping.as_mut() {
                        *g += 1;
                    }
                }
            }
            ',' => n.grouping = Some(0),
            '.' => {
                if n.decimal_pos.is_some() {
                    return Err(PatternError::Illegal(format!("Multiple decimal separators in pattern \"{pattern}\"")));
                }
                n.decimal_pos = Some(n.digit_left + n.zero + n.digit_right);
            }
            'E' => {
                *i += 1;
                let mut digits = 0;
                while chars.get(*i) == Some(&'0') {
                    digits += 1;
                    *i += 1;
                }
                if digits == 0 || n.digit_left + n.zero == 0 {
                    return Err(PatternError::Illegal(format!("Malformed exponential pattern \"{pattern}\"")));
                }
                n.min_exp = Some(digits);
                return Ok(());
            }
            _ => return Ok(()),
        }
        *i += 1;
    }
    Ok(())
}

impl DecimalFormat {
    /// new DecimalFormat(pattern, DecimalFormatSymbols(Locale.ROOT))
    pub fn new(pattern: &str) -> Result<DecimalFormat, PatternError> {
        if pattern.is_empty() {
            // the JDK's own pattern: grouping by three, all fraction digits
            return Ok(DecimalFormat {
                pos_prefix: String::new(),
                pos_suffix: String::new(),
                neg_prefix: "-".into(),
                neg_suffix: String::new(),
                multiplier: 1,
                grouping: Some(3),
                min_int: 0,
                max_int: usize::MAX,
                min_frac: 0,
                max_frac: 340,
                always_point: false,
                min_exp: None,
            });
        }
        let chars: Vec<char> = pattern.chars().collect();
        let mut i = 0;
        // the positive subpattern
        let mut marks = 0;
        let prefix = read_affix(pattern, &chars, &mut i, &mut marks, false)?;
        if chars.get(i) == Some(&';') {
            return Err(PatternError::Illegal(format!("Unquoted special character ';' in pattern \"{pattern}\"")));
        }
        let mut n = Number::default();
        read_number(pattern, &chars, &mut i, &mut n)?;
        let mut suffix = read_affix(pattern, &chars, &mut i, &mut marks, n.min_exp.is_some())?;
        // number characters in the suffix resume the number
        while i < chars.len() && chars[i] != ';' {
            let unsupported = || {
                PatternError::NotSupported(format!(
                    "the number format pattern [{pattern}] (an exponent and number characters after a suffix) is not supported yet"
                ))
            };
            if n.min_exp.is_some() {
                return Err(unsupported());
            }
            read_number(pattern, &chars, &mut i, &mut n)?;
            if n.min_exp.is_some() {
                return Err(unsupported());
            }
            let more = read_affix(pattern, &chars, &mut i, &mut marks, n.min_exp.is_some())?;
            suffix.text.push_str(&more.text);
            suffix.percent += more.percent;
            suffix.per_mille += more.per_mille;
        }
        let multiplier = if prefix.percent + suffix.percent > 0 {
            100
        } else if prefix.per_mille + suffix.per_mille > 0 {
            1000
        } else {
            1
        };
        // the counts of `#.#`, `#.` and `.#`: the digit before the point,
        // or after it when there is none, is a zero
        if n.zero == 0 && n.digit_left > 0 {
            if let Some(pos) = n.decimal_pos {
                let at = pos.max(1);
                n.digit_right = n.digit_left - at;
                n.digit_left = at - 1;
                n.zero = 1;
            }
        }
        let total = n.digit_left + n.zero + n.digit_right;
        let bad_point = match n.decimal_pos {
            None => n.digit_right > 0,
            Some(pos) => pos < n.digit_left || pos > n.digit_left + n.zero,
        };
        if bad_point || n.grouping == Some(0) {
            return Err(malformed(pattern));
        }
        let int_end = n.decimal_pos.unwrap_or(total);
        let min_int = int_end - n.digit_left;
        let (min_frac, max_frac) = match n.decimal_pos {
            Some(pos) => ((n.digit_left + n.zero).saturating_sub(pos), total - pos),
            None => (0, 0),
        };
        let max_int = if n.min_exp.is_some() { n.digit_left + min_int } else { usize::MAX };
        let always_point = matches!(n.decimal_pos, Some(pos) if pos == 0 || pos == total);
        // the negative subpattern gives its prefix and suffix only
        let (neg_prefix, neg_suffix) = if chars.get(i) == Some(&';') && i + 1 < chars.len() {
            i += 1;
            let mut marks = 0;
            let np = read_affix(pattern, &chars, &mut i, &mut marks, false)?;
            if chars.get(i) == Some(&';') {
                return Err(PatternError::Illegal(format!("Unquoted special character ';' in pattern \"{pattern}\"")));
            }
            // its number characters are skipped, wherever they are
            let mut ns = String::new();
            loop {
                while i < chars.len() && matches!(chars[i], '0' | '#' | ',' | '.' | 'E') {
                    i += 1;
                }
                if i == chars.len() || chars[i] == ';' {
                    break;
                }
                ns.push_str(&read_affix(pattern, &chars, &mut i, &mut marks, false)?.text);
            }
            if i < chars.len() {
                return Err(PatternError::Illegal(format!("Unquoted special character ';' in pattern \"{pattern}\"")));
            }
            if np.text == prefix.text && ns == suffix.text {
                // the positive affixes: the default negative form
                (format!("-{}", prefix.text), suffix.text.clone())
            } else {
                (np.text, ns)
            }
        } else {
            (format!("-{}", prefix.text), suffix.text.clone())
        };
        Ok(DecimalFormat {
            pos_prefix: prefix.text,
            pos_suffix: suffix.text,
            neg_prefix,
            neg_suffix,
            multiplier,
            grouping: n.grouping.filter(|g| *g > 0),
            min_int,
            max_int,
            min_frac,
            max_frac,
            always_point,
            min_exp: n.min_exp,
        })
    }

    /// DecimalFormat.parse(text).doubleValue() of a plain decimal text: an
    /// optional minus sign, then ASCII digits (1 to 18) with at most one
    /// decimal point, under a pattern whose affixes are the default ones
    /// (no prefix or suffix, the negative prefix "-") and whose multiplier
    /// is 1. None for any other text or pattern, which this port does not
    /// parse.
    pub fn parse_plain(&self, text: &str) -> Option<f64> {
        let plain_pattern = self.pos_prefix.is_empty()
            && self.pos_suffix.is_empty()
            && self.neg_prefix == "-"
            && self.neg_suffix.is_empty()
            && self.multiplier == 1;
        if !plain_pattern {
            return None;
        }
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let digits = unsigned.bytes().filter(u8::is_ascii_digit).count();
        let points = unsigned.bytes().filter(|&c| c == b'.').count();
        if !(1..=18).contains(&digits) || points > 1 || digits + points != unsigned.len() {
            return None;
        }
        // (the shortest round trip: the correctly rounded double, "-0" -0.0)
        text.parse::<f64>().ok()
    }

    /// DecimalFormat.format(long): the exact digits, multiplied exactly
    pub fn format_long(&self, v: i64) -> String {
        let v = i128::from(v) * i128::from(self.multiplier);
        let negative = v < 0;
        let text = v.unsigned_abs().to_string();
        let digits: Vec<u8> = text.bytes().map(|b| b - ZERO).collect();
        let at = digits.len() as i64;
        let mut d = Digits { digits, decimal_at: at, exact: None };
        d.strip();
        if v == 0 {
            d = Digits { digits: Vec::new(), decimal_at: 0, exact: None };
        }
        self.write(negative, d)
    }

    /// DecimalFormat.format(double): the multiplier applied in double
    /// arithmetic, then the shortest representation's digits rounded
    /// HALF_EVEN on the exact value
    pub fn format_double(&self, v: f64) -> String {
        if v.is_nan() {
            return "NaN".into();
        }
        let v = if self.multiplier == 1 { v } else { v * f64::from(self.multiplier) };
        let negative = v.is_sign_negative();
        if v.is_infinite() {
            let (p, s) = if negative { (&self.neg_prefix, &self.neg_suffix) } else { (&self.pos_prefix, &self.pos_suffix) };
            return format!("{p}{INFINITY}{s}");
        }
        self.write(negative, Digits::of(v.abs()))
    }

    fn write(&self, negative: bool, mut d: Digits) -> String {
        let (prefix, suffix) = if negative { (&self.neg_prefix, &self.neg_suffix) } else { (&self.pos_prefix, &self.pos_suffix) };
        let mut out = String::from(prefix.as_str());
        match self.min_exp {
            None => {
                d.round(d.decimal_at + self.max_frac as i64);
                self.write_fixed(&d, &mut out);
            }
            Some(min_exp) => {
                d.round((self.max_int + self.max_frac) as i64);
                self.write_scientific(&d, min_exp, &mut out);
            }
        }
        out.push_str(suffix);
        out
    }

    fn write_fixed(&self, d: &Digits, out: &mut String) {
        let int_count = d.decimal_at.max(0) as usize;
        let int_width = int_count.max(self.min_int);
        // the fraction digits up to the last non-zero one, at least min_frac
        let frac_end = (d.digits.len() as i64 - d.decimal_at).max(0) as usize;
        let frac_count = frac_end.max(self.min_frac);
        let digit = |pos: i64| -> char {
            // the digit at `pos` places after the decimal point's left
            let idx = d.decimal_at + pos;
            if idx >= 0 && (idx as usize) < d.digits.len() {
                char::from(ZERO + d.digits[idx as usize])
            } else {
                '0'
            }
        };
        if int_width == 0 && frac_count == 0 {
            out.push('0');
        }
        for k in 0..int_width {
            // places to the left of the decimal point, counted from 1
            let place = (int_width - k) as i64;
            out.push(digit(-place));
            if let Some(g) = self.grouping {
                let left = int_width - k - 1;
                if left > 0 && left % g == 0 {
                    out.push(',');
                }
            }
        }
        if frac_count > 0 || self.always_point {
            out.push('.');
        }
        for k in 0..frac_count {
            out.push(digit(k as i64));
        }
    }

    fn write_scientific(&self, d: &Digits, min_exp: usize, out: &mut String) {
        let engineering = self.max_int > self.min_int && self.max_int > 1;
        let min_int = if engineering { 1 } else { self.min_int };
        let (exponent, int_digits) = if d.digits.is_empty() {
            (0, min_int)
        } else if engineering {
            let e = d.decimal_at - 1;
            let m = self.max_int as i64;
            let exponent = e.div_euclid(m) * m;
            (exponent, (e - exponent + 1) as usize)
        } else {
            (d.decimal_at - self.min_int as i64, self.min_int)
        };
        let total = d.digits.len().max(min_int + self.min_frac).max(int_digits);
        let digit = |k: usize| d.digits.get(k).map_or('0', |&x| char::from(ZERO + x));
        for k in 0..int_digits {
            out.push(digit(k));
        }
        if total > int_digits || self.always_point {
            out.push('.');
        }
        for k in int_digits..total {
            out.push(digit(k));
        }
        out.push('E');
        if exponent < 0 {
            out.push('-');
        }
        let e = exponent.unsigned_abs().to_string();
        for _ in e.len()..min_exp {
            out.push('0');
        }
        out.push_str(&e);
    }
}

/// The pattern compiled once for the process, as the date formatters of
/// date::mapped_formatter are: formats outlive the requests that name them.
pub fn interned(pattern: &str) -> Result<&'static DecimalFormat, PatternError> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static DecimalFormat>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(f) = cache.lock().expect("the number format cache").get(pattern) {
        return Ok(f);
    }
    let built: &'static DecimalFormat = Box::leak(Box::new(DecimalFormat::new(pattern)?));
    Ok(*cache.lock().expect("the number format cache").entry(pattern.to_string()).or_insert(built))
}

/// A non-negative value as 0.d1d2... × 10^decimal_at, without trailing
/// zeros (no digits for zero); `exact` keeps the double whose shortest
/// digits these are, for ties.
struct Digits {
    digits: Vec<u8>,
    decimal_at: i64,
    exact: Option<f64>,
}

impl Digits {
    /// the shortest representation of a finite non-negative double
    fn of(v: f64) -> Digits {
        if v == 0.0 {
            return Digits { digits: Vec::new(), decimal_at: 0, exact: None };
        }
        let sci = format!("{v:e}");
        let (mantissa, exp) = sci.split_once('e').expect("scientific format");
        let exp: i64 = exp.parse().expect("exponent");
        let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - ZERO).collect();
        let mut d = Digits { digits, decimal_at: exp + 1, exact: Some(v) };
        d.strip();
        d
    }

    fn strip(&mut self) {
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
    }

    /// Keeps `keep` digits, rounding HALF_EVEN; a tie of the shortest
    /// digits is settled on the exact binary value.
    fn round(&mut self, keep: i64) {
        if keep < 0 {
            self.digits.clear();
            self.decimal_at = 0;
            return;
        }
        let keep = keep as usize;
        if keep >= self.digits.len() {
            return;
        }
        let first = self.digits[keep];
        let up = match first.cmp(&5) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal if self.digits.len() > keep + 1 => true,
            Ordering::Equal => match self.exact.map(|v| self.cmp_exact(v)) {
                Some(Ordering::Greater) => false,
                Some(Ordering::Less) => true,
                // a true tie: to the even neighbour
                _ => keep > 0 && self.digits[keep - 1] % 2 == 1,
            },
        };
        self.digits.truncate(keep);
        if up {
            let mut k = keep;
            loop {
                if k == 0 {
                    self.digits.insert(0, 1);
                    self.decimal_at += 1;
                    break;
                }
                k -= 1;
                if self.digits[k] == 9 {
                    self.digits[k] = 0;
                } else {
                    self.digits[k] += 1;
                    break;
                }
            }
        }
        self.strip();
        if self.digits.is_empty() {
            self.decimal_at = 0;
        }
    }

    /// How these digits compare with the exact value of `v`.
    fn cmp_exact(&self, v: f64) -> Ordering {
        // a double's exact expansion has at most 767 significant digits
        let sci = format!("{v:.800e}");
        let (mantissa, exp) = sci.split_once('e').expect("scientific format");
        let exp: i64 = exp.parse().expect("exponent");
        let exact: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - ZERO).collect();
        match (self.decimal_at).cmp(&(exp + 1)) {
            Ordering::Equal => {}
            other => return other,
        }
        for k in 0..exact.len().max(self.digits.len()) {
            let a = self.digits.get(k).copied().unwrap_or(0);
            let b = exact.get(k).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                other => return other,
            }
        }
        Ordering::Equal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(pattern: &str, v: f64) -> String {
        DecimalFormat::new(pattern).unwrap().format_double(v)
    }

    fn l(pattern: &str, v: i64) -> String {
        DecimalFormat::new(pattern).unwrap().format_long(v)
    }

    fn err(pattern: &str) -> String {
        match DecimalFormat::new(pattern).unwrap_err() {
            PatternError::Illegal(m) => m,
            PatternError::NotSupported(m) => format!("not supported: {m}"),
        }
    }

    /// Outputs of the JDK bundled with Elasticsearch 9.6.0.
    #[test]
    fn fixed_notation_as_the_jdk_prints_it() {
        assert_eq!(l("#.0", 1), "1.0");
        assert_eq!(d("#.0", 0.5), ".5");
        assert_eq!(d("#", 0.0), "0");
        assert_eq!(d("#", 0.3), "0");
        assert_eq!(d("#", -0.3), "-0");
        assert_eq!(d("#.#", 0.15), "0.1");
        assert_eq!(d("#.#", 0.25), "0.2");
        assert_eq!(d("#.#", 0.35), "0.3");
        assert_eq!(d("#", 1e23), "100000000000000000000000");
        assert_eq!(d("0.00", -0.0), "-0.00");
        assert_eq!(d("0.00", f64::INFINITY), "\u{221E}");
        assert_eq!(d("#,##0.00", -1234567.891), "-1,234,567.89");
        assert_eq!(d("#.", 0.3), "0.");
        assert_eq!(d(".##", 0.0), ".0");
        assert_eq!(d(".##", 5.0), "5.0");
        assert_eq!(d(".00", -0.3), "-.30");
        assert_eq!(d("0.00", -0.001), "-0.00");
        assert_eq!(d("0.00", 0.025), "0.03");
        assert_eq!(d("0.00", 2.675), "2.67");
        assert_eq!(d("#,##0.###", 0.0005), "0.001");
        assert_eq!(d("0", 2.5), "2");
        assert_eq!(d("0", 1.5), "2");
        assert_eq!(d("0.0", 0.95), "0.9");
        assert_eq!(d("0.##%", 0.07), "7%");
        assert_eq!(d("0.##%", f64::NEG_INFINITY), "-\u{221E}%");
        assert_eq!(d("0.##%", f64::NAN), "NaN");
        assert_eq!(d("0.################%", 1.1), "110.00000000000001%");
        assert_eq!(d("0.################%", f64::MAX), "\u{221E}%");
        assert_eq!(l("0%", i64::MAX), "922337203685477580700%");
        assert_eq!(l("#,###", i64::MIN), "-9,223,372,036,854,775,808");
        assert_eq!(d("0.00", 12345678901234567890.0), "12345678901234567000.00");
        assert_eq!(d("#,#", -1234.5), "-1,2,3,4");
        assert_eq!(d("0.0;(#)", -1234.5), "(1234.5)");
        assert_eq!(d("0;0%", -1234.5), "1234%");
        assert_eq!(d("%0;0", -1234.5), "123450");
        assert_eq!(d("'a''b'0", -1234.5), "-a'b1234");
        assert_eq!(d("1#", -1234.5), "-11234");
        assert_eq!(d("E0", -1234.5), "-E1234");
        // number characters in a suffix resume the number
        assert_eq!(d("0x0", -1234.5), "-1234x");
        assert_eq!(d("0x0", 5.0), "05x");
        assert_eq!(d("##.x;.", -1234.5678), "1235.");
    }

    #[test]
    fn scientific_notation_as_the_jdk_prints_it() {
        assert_eq!(d("0.###E0", 12345.0), "1.234E4");
        assert_eq!(d("0.###E0", 0.00012345), "1.234E-4");
        assert_eq!(d("##0.##E0", 12345.0), "12.345E3");
        assert_eq!(d("##0.##E0", 1e-10), "100E-12");
        assert_eq!(d("##0.##E0", 0.5), "500E-3");
        assert_eq!(d("00.##E00", 1.0), "10E-01");
        assert_eq!(d("00.##E00", 0.0), "00E00");
        assert_eq!(d("#E0", 1.0), ".1E1");
        assert_eq!(d("#E0", 0.0), "E0");
        assert_eq!(d("#E0", -0.0), "-E0");
        assert_eq!(d("#,##0E0", 0.5), "5000E-4");
        assert_eq!(d("##0.0E0", 1e300), "1.0E300");
        assert_eq!(d("##0.0E0", 99999.0), "100E3");
        assert_eq!(d(".00E0", 12345.0), ".12E5");
        assert_eq!(d("#.E0", 12345.0), "1.E4");
        assert_eq!(d("000.###E0", 1.0), "100E-2");
        assert_eq!(d("000.###E0", 123456789.0), "123.457E6");
        assert_eq!(d("0.0E0", 0.0), "0.0E0");
        assert_eq!(d("0E0%", -1234.5), "-1E5%");
        assert_eq!(l("##0.##E0", i64::MIN), "-9.2234E18");
        assert_eq!(l("00.##E00", i64::MAX), "92.23E17");
    }

    #[test]
    fn plain_texts_parse_as_the_jdk_parses_them() {
        let f = DecimalFormat::new("#,##0.00").unwrap();
        assert_eq!(f.parse_plain("5"), Some(5.0));
        assert_eq!(f.parse_plain("-.5"), Some(-0.5));
        assert_eq!(f.parse_plain("5."), Some(5.0));
        assert_eq!(f.parse_plain("-0").map(f64::to_bits), Some((-0.0f64).to_bits()));
        assert_eq!(f.parse_plain("0.30000000000000004"), Some(0.30000000000000004));
        assert_eq!(f.parse_plain("0.300000000000000044"), None, "more than 18 digits");
        assert_eq!(f.parse_plain("123456789012345678"), Some(123456789012345678.0));
        // the JDK reads 1 of "1e5", 1 of "1,000", 12 of "12a" and refuses
        // "+5", " 5", "" and "-": none is plain
        for text in ["1e5", "1,000", "12a", "+5", " 5", "5 ", "", "-", ".", "1.2.3"] {
            assert_eq!(f.parse_plain(text), None, "{text}");
        }
        assert_eq!(DecimalFormat::new("0.0;-0.0").unwrap().parse_plain("-2.5"), Some(-2.5));
        for pattern in ["0%", "'x'0", "0;(0)", "0 USD"] {
            assert_eq!(DecimalFormat::new(pattern).unwrap().parse_plain("1"), None, "{pattern}");
        }
    }

    #[test]
    fn malformed_patterns_fail_as_the_jdk_fails_them() {
        assert_eq!(err("#.#.#"), "Multiple decimal separators in pattern \"#.#.#\"");
        assert_eq!(err("#.###,###"), "Malformed pattern \"#.###,###\"");
        assert_eq!(err("#,###,"), "Malformed pattern \"#,###,\"");
        assert_eq!(err("0.#0"), "Unexpected '0' in pattern \"0.#0\"");
        assert_eq!(err("#.#0"), "Malformed pattern \"#.#0\"");
        assert_eq!(err("0#"), "Malformed pattern \"0#\"");
        assert_eq!(err(".E0"), "Malformed exponential pattern \".E0\"");
        assert_eq!(err("0E+0"), "Malformed exponential pattern \"0E+0\"");
        assert_eq!(err("%0%"), "Too many percent/per mille characters in pattern \"%0%\"");
        assert_eq!(err(";0"), "Unquoted special character ';' in pattern \";0\"");
        assert_eq!(err("0;a;b"), "Unquoted special character ';' in pattern \"0;a;b\"");
        assert_eq!(err("0'x"), "Malformed pattern \"0'x\"");
        assert!(err("#E0E").starts_with("not supported"));
        assert!(err("-#-00E0").starts_with("not supported"));
        assert_eq!(d("\u{00A4}0", 1.5), "\u{00A4}2");
        assert_eq!(d("\u{00A4}\u{00A4}0.00", -1.5), "-XXX1.50");
        assert_eq!(d("\u{00A4}\u{00A4}\u{00A4}0", 1.5), "XXX\u{00A4}2");
        assert_eq!(d("", 1234.5678), "1,234.5678");
        assert_eq!(d("", -1e-7), "-.0000001");
        assert_eq!(d("", 1.23456789012345678), "1.2345678901234567");
    }
}
