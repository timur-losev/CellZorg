// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   common/unit/ByteSizeValue.java (of, newByteSizeValue, parseBytesSizeValue,
//     parse, parseBytes, parseDecimal, convertToBytes, toString, getStringRep)
//   common/unit/ByteSizeUnit.java (the units and their suffixes)
//   common/Strings.java (format1Decimals)
//
// A size in bytes as settings and request bodies give it ("64gb", "1.5mb",
// "512b") and as Elasticsearch writes it back: toString picks the largest
// unit the size reaches and keeps one decimal, so a size that is no whole
// number of tenths of that unit comes back rounded down ("1100b" reads as
// "1.0kb"). The desired unit survives only in getStringRep.
//
// JVM artifact: BigDecimal only carries the decimal form of the number
// (JavaDecimal: digits and an exponent) to the multiplication by the unit,
// rounded up; integer arithmetic over the same digits gives the same bytes.

use es_data::java_fmt::{java_double, JavaDecimal};

use crate::errors::EsException;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Bytes,
    Kb,
    Mb,
    Gb,
    Tb,
    Pb,
}

impl Unit {
    pub fn to_bytes(self) -> i64 {
        match self {
            Unit::Bytes => 1,
            Unit::Kb => 1 << 10,
            Unit::Mb => 1 << 20,
            Unit::Gb => 1 << 30,
            Unit::Tb => 1 << 40,
            Unit::Pb => 1 << 50,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Bytes => "b",
            Unit::Kb => "kb",
            Unit::Mb => "mb",
            Unit::Gb => "gb",
            Unit::Tb => "tb",
            Unit::Pb => "pb",
        }
    }
}

/// ByteSizeValue: the size in bytes and the unit it was given in. Two
/// values are equal when their bytes are.
#[derive(Debug, Clone, Copy)]
pub struct ByteSizeValue {
    pub bytes: i64,
    pub desired_unit: Unit,
}

impl PartialEq for ByteSizeValue {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl ByteSizeValue {
    pub const ZERO: ByteSizeValue = ByteSizeValue { bytes: 0, desired_unit: Unit::Bytes };
    pub const ONE: ByteSizeValue = ByteSizeValue { bytes: 1, desired_unit: Unit::Bytes };
    pub const MINUS_ONE: ByteSizeValue = ByteSizeValue { bytes: -1, desired_unit: Unit::Bytes };

    /// ByteSizeValue.ofBytes
    pub fn of_bytes(bytes: i64) -> ByteSizeValue {
        ByteSizeValue { bytes, desired_unit: Unit::Bytes }
    }

    /// ByteSizeValue.of
    pub fn of(size: i64, unit: Unit) -> Result<ByteSizeValue, EsException> {
        if size < -1 || (size == -1 && unit != Unit::Bytes) {
            return Err(EsException::illegal_argument(format!(
                "Values less than -1 bytes are not supported: {size}{}",
                unit.suffix()
            )));
        }
        if size > i64::MAX / unit.to_bytes() {
            return Err(EsException::illegal_argument(format!(
                "Values greater than {} bytes are not supported: {size}{}",
                i64::MAX,
                unit.suffix()
            )));
        }
        Ok(ByteSizeValue { bytes: size * unit.to_bytes(), desired_unit: unit })
    }

    /// ByteSizeValue.toString: the largest unit reached, one decimal.
    pub fn to_java_string(&self) -> String {
        const UNITS: [Unit; 5] = [Unit::Pb, Unit::Tb, Unit::Gb, Unit::Mb, Unit::Kb];
        let bytes = self.bytes;
        for unit in UNITS {
            if bytes >= unit.to_bytes() {
                return format_1_decimals(bytes as f64 / unit.to_bytes() as f64, unit.suffix());
            }
        }
        format_1_decimals(bytes as f64, Unit::Bytes.suffix())
    }

    /// ByteSizeValue.getStringRep: whole units of the desired unit, else
    /// bytes.
    pub fn string_rep(&self) -> String {
        if self.bytes <= 0 {
            return self.bytes.to_string();
        }
        let per = self.desired_unit.to_bytes();
        if self.bytes % per == 0 {
            format!("{}{}", self.bytes / per, self.desired_unit.suffix())
        } else {
            format!("{}b", self.bytes)
        }
    }
}

/// Strings.format1Decimals: Double.toString cut after the first decimal,
/// a zero decimal dropped, an exponent kept.
pub fn format_1_decimals(value: f64, suffix: &str) -> String {
    let p = java_double(value);
    let ix = p.find('.').map_or(0, |i| i + 1);
    let ex = p.find('E');
    let fraction = p.as_bytes().get(ix).copied().unwrap_or(b'0') as char;
    let exponent = ex.map(|e| &p[e..]).unwrap_or("");
    if fraction == '0' {
        format!("{}{exponent}{suffix}", &p[..ix.saturating_sub(1)])
    } else {
        format!("{}{fraction}{exponent}{suffix}", &p[..ix])
    }
}

fn parse_exception(reason: String) -> EsException {
    EsException::new("parse_exception", reason, 400)
}

fn number_format(s: &str) -> EsException {
    EsException::java("number_format_exception", format!("For input string: \"{s}\""))
}

/// Long.parseLong over ASCII digits.
fn parse_long(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// ByteSizeValue.parseBytesSizeValue
pub fn parse_bytes_size_value(s_value: &str, setting_name: &str) -> Result<ByteSizeValue, EsException> {
    match s_value {
        "0" | "0b" | "0B" => return Ok(ByteSizeValue::ZERO),
        // "1" is deliberately omitted: every value but 0 and -1 needs a unit
        "1b" | "1B" => return Ok(ByteSizeValue::ONE),
        "-1" | "-1b" | "-1B" => return Ok(ByteSizeValue::MINUS_ONE),
        _ => {}
    }
    let lower = s_value.to_lowercase();
    let lower = lower.trim_matches(|c: char| c <= ' ');
    const SUFFIXES: [(&str, Unit); 10] = [
        ("k", Unit::Kb),
        ("kb", Unit::Kb),
        ("m", Unit::Mb),
        ("mb", Unit::Mb),
        ("g", Unit::Gb),
        ("gb", Unit::Gb),
        ("t", Unit::Tb),
        ("tb", Unit::Tb),
        ("p", Unit::Pb),
        ("pb", Unit::Pb),
    ];
    for (suffix, unit) in SUFFIXES {
        if lower.ends_with(suffix) {
            return parse(s_value, lower, suffix, unit, setting_name);
        }
    }
    if lower.ends_with('b') {
        return parse_bytes(lower, setting_name, s_value);
    }
    Err(parse_exception(format!(
        "failed to parse setting [{setting_name}] with value [{s_value}] as a size in bytes: unit is missing or unrecognized"
    )))
}

fn parse_bytes(lower: &str, setting_name: &str, initial: &str) -> Result<ByteSizeValue, EsException> {
    let s = lower[..lower.len() - 1].trim_matches(|c: char| c <= ' ');
    let Some(n) = parse_long(s) else {
        return Err(parse_exception(format!("failed to parse setting [{setting_name}] with value [{initial}]")).with_cause(number_format(s)));
    };
    ByteSizeValue::of(n, Unit::Bytes).map_err(|e| {
        parse_exception(format!("failed to parse setting [{setting_name}] with value [{initial}] as a size in bytes")).with_cause(e)
    })
}

fn parse(initial: &str, normalized: &str, suffix: &str, unit: Unit, setting_name: &str) -> Result<ByteSizeValue, EsException> {
    let s = normalized[..normalized.len() - suffix.len()].trim_matches(|c: char| c <= ' ');
    let as_size_in_bytes =
        |e: EsException| parse_exception(format!("failed to parse setting [{setting_name}] with value [{initial}] as a size in bytes")).with_cause(e);
    if let Some(n) = parse_long(s) {
        return ByteSizeValue::of(n, unit).map_err(as_size_in_bytes);
    }
    // not an integer: perhaps a number with decimals
    let original = number_format(s);
    let decimal = match JavaDecimal::parse(s) {
        Ok(d) => d,
        Err(message) => {
            let mut e = parse_exception(format!("failed to parse setting [{setting_name}] with value [{initial}]")).with_cause(original);
            e.suppressed.push(EsException::java("number_format_exception", message));
            return Err(e);
        }
    };
    // BigDecimal.signum and scale: digits * 10^exponent has scale -exponent
    if decimal.negative && !decimal.digits.is_empty() {
        return Err(parse_exception(format!("failed to parse setting [{setting_name}] with value [{initial}]")));
    }
    if -decimal.exponent > 2 {
        return Err(parse_exception(format!(
            "failed to parse setting [{setting_name}] with more than two decimals in value [{initial}]"
        )));
    }
    let Some(bytes) = times_rounded_up(&decimal, unit.to_bytes()) else {
        let mut e = parse_exception(format!(
            "failed to parse setting [{setting_name}] with value beyond {}: [{initial}]",
            i64::MAX
        ))
        .with_cause(EsException::java("arithmetic_exception", "Overflow"));
        e.suppressed.push(original);
        return Err(e);
    };
    Ok(ByteSizeValue { bytes, desired_unit: unit })
}

/// (decimal * factor).setScale(0, RoundingMode.UP).longValueExact() of a
/// decimal that is not negative; None past Long.MAX_VALUE.
fn times_rounded_up(decimal: &JavaDecimal, factor: i64) -> Option<i64> {
    if decimal.digits.is_empty() {
        return Some(0);
    }
    let mut unscaled: u128 = 0;
    for d in &decimal.digits {
        unscaled = unscaled.checked_mul(10)?.checked_add((d - b'0') as u128)?;
    }
    let mut product = unscaled.checked_mul(factor as u128)?;
    if decimal.exponent >= 0 {
        for _ in 0..decimal.exponent {
            product = product.checked_mul(10)?;
        }
    } else {
        let mut divisor: u128 = 1;
        for _ in 0..-decimal.exponent {
            divisor = divisor.checked_mul(10)?;
        }
        product = product.div_ceil(divisor);
    }
    i64::try_from(product).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(s: &str) -> (i64, String) {
        let v = parse_bytes_size_value(s, "memory").unwrap();
        (v.bytes, v.to_java_string())
    }

    #[test]
    fn sizes_parse_and_print_like_elasticsearch() {
        assert_eq!(parsed("64gb"), (64 << 30, "64gb".into()));
        assert_eq!(parsed("1tb"), (1 << 40, "1tb".into()));
        assert_eq!(parsed("1.5mb"), (1_572_864, "1.5mb".into()));
        assert_eq!(parsed("1100b"), (1100, "1kb".into()));
        assert_eq!(parsed("1.1KB"), (1127, "1.1kb".into()));
        assert_eq!(parsed(" 2 g "), (2 << 30, "2gb".into()));
        assert_eq!(parsed("0"), (0, "0b".into()));
        assert_eq!(parsed("-1"), (-1, "-1b".into()));
        assert_eq!(parsed("1e3k"), (1_024_000, "1000kb".into()));
        assert_eq!(parse_bytes_size_value("100mb", "x").unwrap().string_rep(), "100mb");
    }

    #[test]
    fn bad_sizes_fail_like_elasticsearch() {
        let e = parse_bytes_size_value("64", "memory").unwrap_err();
        assert_eq!(e.reason, "failed to parse setting [memory] with value [64] as a size in bytes: unit is missing or unrecognized");
        let e = parse_bytes_size_value("1.123gb", "memory").unwrap_err();
        assert_eq!(e.reason, "failed to parse setting [memory] with more than two decimals in value [1.123gb]");
        let e = parse_bytes_size_value("-2gb", "storage").unwrap_err();
        assert_eq!(e.reason, "failed to parse setting [storage] with value [-2gb] as a size in bytes");
        assert_eq!(e.caused_by.unwrap().reason, "Values less than -1 bytes are not supported: -2gb");
        let e = parse_bytes_size_value("xb", "memory").unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "For input string: \"x\"");
        let e = parse_bytes_size_value("99999999999pb", "memory").unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "Values greater than 9223372036854775807 bytes are not supported: 99999999999pb");
        let e = parse_bytes_size_value("9999999.5pb", "memory").unwrap_err();
        assert_eq!(e.reason, "failed to parse setting [memory] with value beyond 9223372036854775807: [9999999.5pb]");
    }
}
