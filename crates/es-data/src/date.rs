// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/time/FastDateTimeParser.java
//   server/src/main/java/org/elasticsearch/common/time/JavaDateFormatter.java (defaultRoundUp, combined parsers)
//   server/src/main/java/org/elasticsearch/common/time/DateFormatters.java (genericPatternFormatter, from)
//   server/src/main/java/org/elasticsearch/common/time/EpochTime.java (epoch_millis)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (bounds)
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (dynamic date formats)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Two date formats: DateFieldMapper's default "strict_date_optional_time||
// epoch_millis", and "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis", the
// second format dynamic mapping detects. A combined format tries its parsers
// in order; the first that consumes the whole input wins.
//
// The default format has ES's round-up semantics for queries: normal parsing
// fills missing parts with January 1st / 00:00:00.000; round-up parsing fills
// MONTH=1, DAY=1 but HOUR=23, MINUTE=59, SECOND=59, NANO=999_999_999 (so
// "2026-12-12" covers the whole day while "2026-12" covers only December
// 1st). A 4-digit input is a year before epoch_millis is tried. Named time
// zones and query date math ("now", "||") are explicit errors until ported.
//
// "yyyy/MM/dd ..." is a java.time pattern compiled with ResolverStyle.STRICT
// (DateFormatters.genericPatternFormatter): `yyyy` is year-of-era with
// SignStyle.EXCEEDS_PAD (exactly four digits, or a '+' and more than four),
// the other fields exactly two digits; values out of range and days the
// month does not have fail the parse.

#[derive(Debug)]
pub struct DateError(pub String);

/// FastDateTimeParser reached a region-based zone id, which needs the tz
/// database (not ported).
const NAMED_ZONES_NOT_SUPPORTED: &str = "named time zones are not supported yet";

/// The date formats this port parses and indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateFormat {
    /// strict_date_optional_time||epoch_millis
    Default,
    /// yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis
    Slash,
}

impl DateFormat {
    pub fn pattern(self) -> &'static str {
        match self {
            DateFormat::Default => "strict_date_optional_time||epoch_millis",
            DateFormat::Slash => "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis",
        }
    }

    pub fn from_pattern(p: &str) -> Option<DateFormat> {
        [DateFormat::Default, DateFormat::Slash].into_iter().find(|f| f.pattern() == p)
    }

    /// RootObjectMapper.Defaults.DYNAMIC_DATE_TIME_FORMATTERS, in order.
    pub const DYNAMIC: [DateFormat; 2] = [DateFormat::Default, DateFormat::Slash];
}

/// Why DateFormatter.parseMillis rejected an input.
#[derive(Debug, PartialEq)]
pub enum ParseFailure {
    /// no parser of the format accepts it (DateTimeParseException)
    Invalid,
    /// valid for ES, but needs something this port lacks
    Unsupported(String),
}

struct Parts {
    year: i64,
    month: Option<u32>,
    day: Option<u32>,
    hour: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    nanos: Option<u32>,
    offset_seconds: i64,
}

fn int_at(s: &[u8], from: usize, to: usize) -> Option<u32> {
    if s.len() < to {
        return None;
    }
    let mut v = 0u32;
    for &c in &s[from..to] {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + (c - b'0') as u32;
    }
    Some(v)
}

fn is_zone_start(c: u8) -> bool {
    c == b'+' || c == b'-' || c.is_ascii_alphabetic()
}

/// FastDateTimeParser.parseZoneId (offset forms only; named zones are an error).
fn parse_offset(s: &[u8], mut pos: usize) -> Result<i64, DateError> {
    let len = s.len();
    if s[pos] == b'Z' && len == pos + 1 {
        return Ok(0);
    }
    let positive = match s[pos] {
        b'+' => true,
        b'-' => false,
        _ => return Err(DateError(NAMED_ZONES_NOT_SUPPORTED.into())),
    };
    pos += 1;
    let bad = || DateError("invalid offset".into());
    let hours = int_at(s, pos, pos + 2).filter(|h| *h <= 23).ok_or_else(bad)?;
    pos += 2;
    let mut total = hours as i64 * 3600;
    if len != pos {
        let has_colon = s[pos] == b':';
        if has_colon {
            pos += 1;
        }
        let minutes = int_at(s, pos, pos + 2).filter(|m| *m <= 59).ok_or_else(bad)?;
        pos += 2;
        total += minutes as i64 * 60;
        if len != pos {
            if (s[pos] == b':') != has_colon {
                return Err(bad());
            }
            if has_colon {
                pos += 1;
            }
            let seconds = int_at(s, pos, pos + 2).filter(|x| *x <= 59).ok_or_else(bad)?;
            pos += 2;
            total += seconds as i64;
            if len != pos {
                return Err(bad());
            }
        }
    }
    Ok(if positive { total } else { -total })
}

/// strict_date_optional_time grammar (FastDateTimeParser with no mandatory
/// fields, optional timezone, '.' or ',' decimal separator).
fn parse_strict(s: &[u8]) -> Result<Parts, DateError> {
    let fail = || DateError("not strict_date_optional_time".into());
    let len = s.len();
    let year = int_at(s, 0, 4).ok_or_else(fail)? as i64;
    let mut p = Parts { year, month: None, day: None, hour: None, minute: None, second: None, nanos: None, offset_seconds: 0 };
    if len == 4 {
        return Ok(p);
    }
    if s[4] != b'-' {
        return Err(fail());
    }
    p.month = Some(int_at(s, 5, 7).filter(|m| *m <= 12).ok_or_else(fail)?);
    if len == 7 {
        return Ok(p);
    }
    if s[7] != b'-' {
        return Err(fail());
    }
    p.day = Some(int_at(s, 8, 10).filter(|d| *d <= 31).ok_or_else(fail)?);
    if len == 10 {
        return Ok(p);
    }
    if s[10] != b'T' {
        return Err(fail());
    }
    if len == 11 {
        return Ok(p);
    }
    p.hour = Some(int_at(s, 11, 13).filter(|h| *h <= 23).ok_or_else(fail)?);
    if len == 13 {
        return Ok(p);
    }
    if is_zone_start(s[13]) {
        p.offset_seconds = parse_offset(s, 13)?;
        return Ok(p);
    }
    if s[13] != b':' {
        return Err(fail());
    }
    p.minute = Some(int_at(s, 14, 16).filter(|m| *m <= 59).ok_or_else(fail)?);
    if len == 16 {
        return Ok(p);
    }
    if is_zone_start(s[16]) {
        p.offset_seconds = parse_offset(s, 16)?;
        return Ok(p);
    }
    if s[16] != b':' {
        return Err(fail());
    }
    p.second = Some(int_at(s, 17, 19).filter(|x| *x <= 59).ok_or_else(fail)?);
    if len == 19 {
        return Ok(p);
    }
    if is_zone_start(s[19]) {
        p.offset_seconds = parse_offset(s, 19)?;
        return Ok(p);
    }
    if s[19] != b'.' && s[19] != b',' {
        return Err(fail());
    }
    let mut nanos: u32 = 0;
    let mut pos = 20;
    while pos < len && pos < 29 && s[pos].is_ascii_digit() {
        nanos = nanos * 10 + (s[pos] - b'0') as u32;
        pos += 1;
    }
    if pos == 20 {
        return Err(fail());
    }
    nanos *= 10u32.pow((29 - pos) as u32);
    p.nanos = Some(nanos);
    if len == pos {
        return Ok(p);
    }
    if is_zone_start(s[pos]) {
        p.offset_seconds = parse_offset(s, pos)?;
        return Ok(p);
    }
    Err(fail())
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => if is_leap(y) { 29 } else { 28 },
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn to_millis(p: &Parts, round_up: bool) -> Result<i64, DateError> {
    // FastDateTimeParser: date-level gaps use the defaults map (round-up:
    // M=1, D=1, H=23; normal: empty -> 1/1/0); once the hour is present,
    // missing finer parts use defaultZero (round-up: 59/59/999_999_999).
    let month = p.month.unwrap_or(1);
    let day = p.day.unwrap_or(1);
    let (dh, dmin, dsec, dnano) = if round_up { (23, 59, 59, 999_999_999) } else { (0, 0, 0, 0) };
    let hour = p.hour.unwrap_or(dh);
    let minute = p.minute.unwrap_or(dmin);
    let second = p.second.unwrap_or(dsec);
    let nanos = p.nanos.unwrap_or(dnano);
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(p.year, month) {
        return Err(DateError("invalid calendar date".into()));
    }
    let days = days_from_civil(p.year, month, day);
    let secs = days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64 - p.offset_seconds;
    Ok(secs * 1000 + (nanos / 1_000_000) as i64)
}

/// EpochTime epoch_millis: optional '-', digits, optional '.' fraction
/// (sub-millisecond digits, truncated at millisecond resolution).
fn parse_epoch_millis(s: &str) -> Option<i64> {
    let (int_part, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let digits = int_part.strip_prefix('-').unwrap_or(int_part);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if let Some(f) = frac {
        if f.is_empty() || f.len() > 6 || !f.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    int_part.parse::<i64>().ok()
}

/// strict_date_optional_time through FastDateTimeParser (leading '-' negates
/// the year); None when the grammar or the calendar rejects the input.
fn parse_default_date(text: &str, round_up: bool) -> Result<Option<i64>, ParseFailure> {
    let b = text.as_bytes();
    if b.is_empty() {
        return Ok(None);
    }
    let (neg, body) = if b[0] == b'-' { (true, &b[1..]) } else { (false, b) };
    match parse_strict(body) {
        Ok(mut p) => {
            if neg {
                p.year = -p.year;
            }
            Ok(to_millis(&p, round_up).ok())
        }
        Err(e) if e.0 == NAMED_ZONES_NOT_SUPPORTED => Err(ParseFailure::Unsupported(format!(
            "date [{text}] names a time zone; named time zones are not supported yet"
        ))),
        Err(_) => Ok(None),
    }
}

/// java.time NumberPrinterParser for `yyyy` (YEAR_OF_ERA, min 4, max 19,
/// EXCEEDS_PAD, strict): returns the year and the position after it.
fn parse_year_of_era(s: &[u8]) -> Option<(i64, usize)> {
    let (sign, start) = match s.first() {
        Some(b'+') => (1, 1),
        Some(b'-') => (-1, 1),
        _ => (0, 0),
    };
    let mut pos = start;
    while pos < s.len() && pos - start < 19 && s[pos].is_ascii_digit() {
        pos += 1;
    }
    let len = pos - start;
    if len < 4 {
        return None;
    }
    // EXCEEDS_PAD in strict parsing: '+' only beyond the pad width, and a
    // value beyond it must carry the '+'
    match sign {
        1 if len <= 4 => return None,
        0 if len > 4 => return None,
        _ => {}
    }
    let v: i64 = std::str::from_utf8(&s[start..pos]).ok()?.parse().ok()?;
    // a negative year of era, or zero, is out of the field's range (1..999_999_999)
    if sign == -1 || !(1..=999_999_999).contains(&v) {
        return None;
    }
    Some((v, pos))
}

/// "yyyy/MM/dd HH:mm:ss", then "yyyy/MM/dd" (ResolverStyle.STRICT; the
/// time is UTC). None when neither consumes the whole input.
fn parse_slash_date(text: &str) -> Option<i64> {
    let s = text.as_bytes();
    let (year, mut pos) = parse_year_of_era(s)?;
    let two = |pos: &mut usize, sep: u8| -> Option<u32> {
        if s.get(*pos) != Some(&sep) {
            return None;
        }
        let v = int_at(s, *pos + 1, *pos + 3)?;
        *pos += 3;
        Some(v)
    };
    let month = two(&mut pos, b'/')?;
    let day = two(&mut pos, b'/')?;
    let (hour, minute, second) = if pos == s.len() {
        (0, 0, 0)
    } else {
        let h = two(&mut pos, b' ')?;
        let m = two(&mut pos, b':')?;
        let sec = two(&mut pos, b':')?;
        if pos != s.len() {
            return None;
        }
        (h, m, sec)
    };
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64) * 1000)
}

/// DateFormatter.parseMillis for `format` (no date math: "now" is just text
/// no parser accepts).
pub fn parse_millis(text: &str, format: DateFormat) -> Result<i64, ParseFailure> {
    let parsed = match format {
        DateFormat::Default => parse_default_date(text, false)?,
        DateFormat::Slash => parse_slash_date(text),
    };
    parsed.or_else(|| parse_epoch_millis(text)).ok_or(ParseFailure::Invalid)
}

/// DateFieldType.parseToLong with the default formatter, millisecond resolution.
pub fn parse_to_millis(text: &str, round_up: bool) -> Result<i64, DateError> {
    if text.starts_with("now") || text.contains("||") {
        return Err(DateError(format!("date math [{text}] is not supported yet")));
    }
    let b = text.as_bytes();
    if b.is_empty() {
        return Err(DateError("empty date".into()));
    }
    // FastDateTimeParser.tryParse: leading '-' negates the year
    let (neg, body) = if b[0] == b'-' { (true, &b[1..]) } else { (false, b) };
    if let Ok(mut p) = parse_strict(body) {
        if neg {
            p.year = -p.year;
        }
        if let Ok(ms) = to_millis(&p, round_up) {
            return Ok(ms);
        }
    }
    parse_epoch_millis(text).ok_or_else(|| {
        DateError(format!(
            "failed to parse date field [{text}] with format [strict_date_optional_time||epoch_millis]"
        ))
    })
}

/// DateFieldType.parseToLong with DateFieldMapper's EPOCH_MILLIS_PARSER,
/// which a range query uses when one of its bounds is a JSON number
/// (resolveDateMathParser); millisecond resolution, so rounding up changes
/// nothing.
pub fn parse_epoch_millis_to_millis(text: &str) -> Result<i64, DateError> {
    if text.starts_with("now") || text.contains("||") {
        return Err(DateError(format!("date math [{text}] is not supported yet")));
    }
    parse_epoch_millis(text)
        .ok_or_else(|| DateError(format!("failed to parse date field [{text}] with format [epoch_millis]")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_millis_parser() {
        assert_eq!(parse_epoch_millis_to_millis("2020").unwrap(), 2020);
        assert_eq!(parse_epoch_millis_to_millis("-5").unwrap(), -5);
        assert_eq!(
            parse_epoch_millis_to_millis("2021-01-01").unwrap_err().0,
            "failed to parse date field [2021-01-01] with format [epoch_millis]"
        );
    }

    #[test]
    fn round_up_semantics() {
        let day = parse_to_millis("2026-12-12", false).unwrap();
        assert_eq!(day, 1_797_033_600_000);
        assert_eq!(parse_to_millis("2026-12-12", true).unwrap(), day + 86_400_000 - 1);
        // month: round-up stays on the FIRST day (MONTH/DAY default to 1)
        let dec1 = parse_to_millis("2026-12-01", false).unwrap();
        assert_eq!(parse_to_millis("2026-12", true).unwrap(), dec1 + 86_400_000 - 1);
        // hour present: minutes/seconds/nanos round up
        assert_eq!(parse_to_millis("2026-12-12T10", true).unwrap(), day + 11 * 3_600_000 - 1);
        assert_eq!(parse_to_millis("2026-12-12T00:00:00Z", true).unwrap(), day + 999);
        assert_eq!(parse_to_millis("2026-12-12T00:00:00.5", true).unwrap(), day + 500);
        assert_eq!(parse_to_millis("2026-12-12T02:00:00+02:00", false).unwrap(), day);
        // 4 digits are a year; long numbers are epoch millis
        assert_eq!(parse_to_millis("1970", false).unwrap(), 0);
        assert_eq!(parse_to_millis("1797033600000", false).unwrap(), day);
        assert!(parse_to_millis("2026-02-30", false).is_err());
    }

    #[test]
    fn parse_millis_per_format() {
        let day = 1_420_070_400_000; // 2015-01-01T00:00:00Z
        assert_eq!(parse_millis("2015-01-01", DateFormat::Default), Ok(day));
        assert_eq!(parse_millis("now", DateFormat::Default), Err(ParseFailure::Invalid));
        assert!(matches!(
            parse_millis("2015-01-01T10:00:00Europe/Berlin", DateFormat::Default),
            Err(ParseFailure::Unsupported(_))
        ));
        assert_eq!(parse_millis("2015/01/01", DateFormat::Default), Err(ParseFailure::Invalid));
        // the slash format: both patterns, then epoch_millis
        assert_eq!(parse_millis("2015/01/01", DateFormat::Slash), Ok(day));
        assert_eq!(parse_millis("2015/01/01 12:10:30", DateFormat::Slash), Ok(day + 43_830_000));
        assert_eq!(parse_millis("1420070400000", DateFormat::Slash), Ok(day));
        assert_eq!(parse_millis("2015-01-01", DateFormat::Slash), Err(ParseFailure::Invalid));
        // what a live 9.6.0 node detects as dates and what it maps as text
        assert!(parse_millis("+12015/01/01", DateFormat::Slash).is_ok());
        for text in ["0000/01/01", "2015/1/01", "2015/01/01 24:00:00", "2015/02/30", "12015/01/01", "+2015/01/01", "-2015/01/01"] {
            assert_eq!(parse_millis(text, DateFormat::Slash), Err(ParseFailure::Invalid), "{text}");
        }
    }
}
