// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/time/{DateFormatter,JavaDateFormatter,
//     FastDateTimeParser,DateTime,EpochTime}.java
//   server/src/main/java/org/elasticsearch/common/time/{JavaTimeDateTimeParser,JavaTimeDateTimePrinter,
//     DecimalSeparator,TimezonePresence,ParseResult}.java
//   server/src/main/java/org/elasticsearch/common/time/DateUtils.java (toLongMillis, toLong, toInstant,
//     toMilliSeconds, toNanoSeconds), and index/mapper/DateFieldMapper.java (Resolution)
//   server/src/main/java/org/elasticsearch/common/time/JavaDateMathParser.java (parse, parseMath)
//   server/src/main/java/org/elasticsearch/common/util/LocaleUtils.java (parse)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// A DateFormatter is a format name (`strict_date_optional_time`,
// `yyyy/MM/dd`, or several joined by `||`), one printer and a list of
// parsers, plus the round-up parsers range queries use for upper bounds
// (and exclusive lower ones). Parsers come in three kinds:
//
// * FastDateTimeParser: ES's hand-written ISO 8601 parser behind
//   strict_date_optional_time and friends. Each field sits at a fixed
//   position; formats differ in the fields they require, the last field
//   they allow, the decimal separator and whether a zone is optional,
//   required or forbidden. Its result (the DateTime record) is checked only
//   when converted: "2020-02-30" parses, then fails as "Invalid date
//   'FEBRUARY 30'".
// * a java.time formatter (java_time.rs) for the other named formats and
//   for any pattern.
// * EpochTime: epoch_millis and epoch_second, a sign, digits and an
//   optional fraction, resolved to an instant. A negative input with a
//   fraction lies further from the epoch: "-123.5" is -124 ms.
//
// A formatter with several parsers tries them in order and reports
// "Failed to parse with all enclosed parsers" when none takes the whole
// input; a single parser reports its own failure. Either is wrapped in
// "failed to parse date field [...] with format [...]".
//
// Round-up parsers fill the fields the input lacks with the last instant
// they could mean: hour 23, minute 59, second 59, nanosecond 999_999_999,
// and month and day 1 (so "2020-05" rounds up to May 1st 23:59:59.999,
// not to the end of May). A java.time round-up parser is a new formatter
// around the original, and such formatters resolve SMART, not STRICT: a
// round-up "2020/02/30" is February 29th.
//
// JVM artifacts not carried over: FastDateTimeParser's thread-local cache
// of the last ZoneOffset, CharSubSequence (a slice here), and the formatter
// objects shared as static singletons (formatters are values here).

use std::fmt;
use std::sync::OnceLock;

use crate::date_formatters;
use crate::java_time::{
    self, check_valid, Builder, Date, DateTimeValue, Field, Formatter, Locale, ParseError as JavaParseError, Resolved,
    ResolverStyle, Time, TimeZone, Zone,
};

/// DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER's pattern.
pub const DEFAULT_FORMAT: &str = "strict_date_optional_time||epoch_millis";

/// DateFieldMapper.DEFAULT_DATE_TIME_NANOS_FORMATTER's pattern.
pub const DEFAULT_NANOS_FORMAT: &str = "strict_date_optional_time_nanos||epoch_millis";

/// DateFieldMapper.Resolution: what the long a date field stores counts,
/// milliseconds (`date`) or nanoseconds (`date_nanos`) since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resolution {
    Milliseconds,
    Nanoseconds,
}

/// DateUtils.MAX_NANOSECOND_INSTANT, 2262-04-11T23:47:16.854775807Z:
/// its epoch second and nano-of-second.
const MAX_NANOSECOND_INSTANT: (i64, i64) = (9_223_372_036, 854_775_807);

impl Resolution {
    /// Resolution.type(): the mapper's type name.
    pub fn type_name(self) -> &'static str {
        match self {
            Resolution::Milliseconds => "date",
            Resolution::Nanoseconds => "date_nanos",
        }
    }

    /// The Builder's default `format`.
    pub fn default_format(self) -> &'static str {
        match self {
            Resolution::Milliseconds => DEFAULT_FORMAT,
            Resolution::Nanoseconds => DEFAULT_NANOS_FORMAT,
        }
    }

    /// The default format with DEFAULT_LOCALE (ENGLISH).
    pub fn default_formatter(self) -> &'static DateFormatter {
        match self {
            Resolution::Milliseconds => default_formatter(),
            Resolution::Nanoseconds => {
                static F: OnceLock<DateFormatter> = OnceLock::new();
                F.get_or_init(|| {
                    DateFormatter::for_pattern_locale(DEFAULT_NANOS_FORMAT, Locale::English).expect("the default nanos format")
                })
            }
        }
    }

    /// convert(Instant): DateUtils.toLongMillis, or DateUtils.toLong,
    /// which refuses instants outside 1970-01-01T00:00:00Z ..
    /// 2262-04-11T23:47:16.854775807Z.
    pub fn of_instant(self, seconds: i64, nano: i64) -> Result<i64, DateParseError> {
        match self {
            Resolution::Milliseconds => instant_to_millis(seconds, nano),
            Resolution::Nanoseconds => {
                if seconds < 0 {
                    return Err(DateParseError::IllegalArgument(format!(
                        "date[{}] is before the epoch in 1970 and cannot be stored in nanosecond resolution",
                        instant_string(seconds, nano)
                    )));
                }
                if (seconds, nano) > MAX_NANOSECOND_INSTANT {
                    return Err(DateParseError::IllegalArgument(format!(
                        "date[{}] is after 2262-04-11T23:47:16.854775807 and cannot be stored in nanosecond resolution",
                        instant_string(seconds, nano)
                    )));
                }
                Ok(seconds * 1_000_000_000 + nano)
            }
        }
    }

    /// convert(long epochMillis): TimeUnit.MILLISECONDS.toNanos, which
    /// saturates at the long range instead of checking the instant.
    pub fn of_epoch_millis(self, millis: i64) -> i64 {
        match self {
            Resolution::Milliseconds => millis,
            Resolution::Nanoseconds => millis.saturating_mul(1_000_000),
        }
    }

    /// toInstant(long): the epoch second and nano-of-second; a negative
    /// nanosecond value is DateUtils.toInstant's IllegalArgumentException.
    pub fn to_instant(self, value: i64) -> Result<(i64, i64), String> {
        match self {
            Resolution::Milliseconds => Ok((value.div_euclid(1_000), value.rem_euclid(1_000) * 1_000_000)),
            Resolution::Nanoseconds if value < 0 => Err(format!(
                "nanoseconds [{value}] are before the epoch in 1970 and cannot be processed in nanosecond resolution"
            )),
            Resolution::Nanoseconds => Ok((value / 1_000_000_000, value % 1_000_000_000)),
        }
    }
}

/// DateUtils.toMilliSeconds: a nanosecond value in milliseconds, a
/// negative one an IllegalArgumentException.
pub fn nanos_to_millis(nanos: i64) -> Result<i64, String> {
    if nanos < 0 {
        return Err(format!(
            "nanoseconds are [{nanos}] are before the epoch in 1970 and cannot be converted to milliseconds"
        ));
    }
    Ok(nanos / 1_000_000)
}

/// DateUtils.toNanoSeconds: a millisecond value in nanoseconds, one
/// outside the nanosecond range an IllegalArgumentException.
pub fn millis_to_nanos(millis: i64) -> Result<i64, String> {
    // MAX_NANOSECOND_IN_MILLIS: the maximum instant's toEpochMilli
    const MAX_NANOSECOND_IN_MILLIS: i64 = 9_223_372_036_854;
    if millis < 0 {
        return Err(format!("milliSeconds [{millis}] are before the epoch in 1970 and cannot be converted to nanoseconds"));
    }
    if millis > MAX_NANOSECOND_IN_MILLIS {
        return Err(format!(
            "milliSeconds [{millis}] are after 2262-04-11T23:47:16.854775807 and cannot be converted to nanoseconds"
        ));
    }
    Ok(millis * 1_000_000)
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why DateFormatter.forPattern rejected a format.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatError {
    /// IllegalArgumentException: its message, and that of the
    /// IllegalArgumentException it wraps (appendPattern's, for a pattern)
    Invalid(String, Option<String>),
    /// a valid format this port cannot honour
    Unsupported(String),
}

/// A failed parse or conversion, as the exception Elasticsearch throws.
#[derive(Debug, Clone, PartialEq)]
pub enum DateParseError {
    /// JavaDateFormatter.parse: IllegalArgumentException(`message`) caused
    /// by DateTimeParseException(`parse`), itself caused by a
    /// DateTimeException(`resolve`) when resolving the fields failed
    Parse { message: String, parse: String, resolve: Option<String> },
    /// IllegalArgumentException without a cause ("cannot parse empty
    /// datetime", DateFormatters.from's "cannot be converted")
    IllegalArgument(String),
    /// DateTimeException, possibly caused by another one
    DateTime(String, Option<String>),
    /// DateUtils.toLongMillis: IllegalArgumentException caused by
    /// ArithmeticException("long overflow")
    TooFar(String),
    /// the input needs something this port lacks (a region time zone)
    Unsupported(String),
}

impl DateParseError {
    /// Throwable.getMessage of the outermost exception.
    pub fn message(&self) -> &str {
        match self {
            DateParseError::Parse { message, .. } => message,
            DateParseError::IllegalArgument(m)
            | DateParseError::DateTime(m, _)
            | DateParseError::TooFar(m)
            | DateParseError::Unsupported(m) => m,
        }
    }

    /// The exception and its causes as (type, reason), outermost first.
    /// Unsupported inputs are not exceptions of Elasticsearch: empty.
    pub fn chain(&self) -> Vec<(&'static str, String)> {
        match self {
            DateParseError::Parse { message, parse, resolve } => {
                let mut v = vec![("illegal_argument_exception", message.clone()), ("date_time_parse_exception", parse.clone())];
                if let Some(r) = resolve {
                    v.push(("date_time_exception", r.clone()));
                }
                v
            }
            DateParseError::IllegalArgument(m) => vec![("illegal_argument_exception", m.clone())],
            DateParseError::DateTime(m, cause) => {
                let mut v = vec![("date_time_exception", m.clone())];
                if let Some(c) = cause {
                    v.push(("date_time_exception", c.clone()));
                }
                v
            }
            DateParseError::TooFar(m) => {
                vec![("illegal_argument_exception", m.clone()), ("arithmetic_exception", "long overflow".into())]
            }
            DateParseError::Unsupported(_) => Vec::new(),
        }
    }
}

/// Strings.truncateForError: inputs over 1024 characters are cut.
pub fn truncate_for_error(input: &str) -> String {
    const MAX: usize = 1024;
    if input.chars().count() > MAX {
        format!("{}...", input.chars().take(MAX).collect::<String>())
    } else {
        input.to_string()
    }
}

// ---------------------------------------------------------------------------
// FastDateTimeParser
// ---------------------------------------------------------------------------

/// The fields FastDateTimeParser knows, in ISO order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FastField {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Nano,
}

/// DecimalSeparator: what may precede the fraction of a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecimalSeparator {
    Dot,
    /// in the enum, used by no built-in format
    #[allow(dead_code)]
    Comma,
    Both,
}

/// TimezonePresence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimezonePresence {
    Optional,
    Mandatory,
    Forbidden,
}

/// FastDateTimeParser (its Engine).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FastParser {
    /// the fields that must be present, the year always among them
    mandatory: Vec<FastField>,
    /// a time is optional even when `mandatory` names time fields
    optional_time: bool,
    /// the most specific field allowed in the text
    max_allowed: Option<FastField>,
    decimal: DecimalSeparator,
    timezone: TimezonePresence,
    /// values of absent fields (the round-up parser's)
    defaults: Vec<(FastField, i64)>,
    /// the character between date and time
    separator: char,
}

/// The DateTime record: what FastDateTimeParser read.
#[derive(Clone, Debug, PartialEq)]
pub struct FastDateTime {
    pub years: i64,
    pub months: Option<i64>,
    pub days: Option<i64>,
    pub hours: Option<i64>,
    pub minutes: Option<i64>,
    pub seconds: Option<i64>,
    pub nanos: Option<i64>,
    /// the zone id; a ZoneOffset when its `id` is None
    pub zone: Option<Zone>,
}

impl FastDateTime {
    /// The DateTime record's toString: each component, null when absent;
    /// the zone id, and the offset when the zone is one.
    pub fn record_string(&self) -> String {
        let opt = |v: Option<i64>| v.map_or("null".to_string(), |v| v.to_string());
        format!(
            "DateTime[years={}, months={}, days={}, hours={}, minutes={}, seconds={}, nanos={}, zoneId={}, offset={}]",
            self.years,
            opt(self.months),
            opt(self.days),
            opt(self.hours),
            opt(self.minutes),
            opt(self.seconds),
            opt(self.nanos),
            self.zone.as_ref().map_or("null".to_string(), Zone::id),
            self.offset().map_or("null".to_string(), java_time::offset_id),
        )
    }

    /// TemporalQueries.offset(): only a zone that is a ZoneOffset.
    pub fn offset(&self) -> Option<i32> {
        self.zone.as_ref().filter(|z| z.id.is_none()).map(|z| z.offset)
    }
}

fn digits(s: &[char], from: usize, to: usize) -> Option<i64> {
    if s.len() < to {
        return None;
    }
    let mut v = 0;
    for &c in &s[from..to] {
        v = v * 10 + c.to_digit(10).filter(|_| c.is_ascii_digit())? as i64;
    }
    Some(v)
}

/// What FastDateTimeParser read, or the index where it stopped; `Err` for
/// a region time zone.
type FastResult = Result<Result<FastDateTime, usize>, String>;

impl FastParser {
    pub(crate) fn new(
        mandatory: &[FastField],
        optional_time: bool,
        max_allowed: Option<FastField>,
        decimal: DecimalSeparator,
        timezone: TimezonePresence,
    ) -> FastParser {
        let mut m = vec![FastField::Year];
        m.extend_from_slice(mandatory);
        FastParser { mandatory: m, optional_time, max_allowed, decimal, timezone, defaults: Vec::new(), separator: 'T' }
    }

    /// The constructor with a date-time separator other than 'T'.
    pub(crate) fn with_separator(mut self, separator: char) -> FastParser {
        self.separator = separator;
        self
    }

    fn with_defaults(&self, defaults: &[(FastField, i64)]) -> FastParser {
        FastParser { defaults: defaults.to_vec(), ..self.clone() }
    }

    fn is_optional(&self, f: FastField) -> bool {
        !self.mandatory.contains(&f)
    }

    fn default(&self, f: FastField) -> Option<i64> {
        self.defaults.iter().find(|(k, _)| *k == f).map(|(_, v)| *v)
    }

    fn default_zero(&self, f: FastField) -> Option<i64> {
        Some(self.default(f).unwrap_or(0))
    }

    /// Engine.tryParse: a leading '-' negates the year.
    fn try_parse(&self, s: &[char]) -> FastResult {
        if s.first() == Some(&'-') {
            return Ok(match self.parse(&s[1..])? {
                Ok(mut dt) => {
                    dt.years = -dt.years;
                    Ok(dt)
                }
                Err(i) => Err(i + 1),
            });
        }
        self.parse(s)
    }

    #[allow(clippy::too_many_arguments)]
    fn date_time(
        years: i64,
        months: Option<i64>,
        days: Option<i64>,
        hours: Option<i64>,
        minutes: Option<i64>,
        seconds: Option<i64>,
        nanos: Option<i64>,
        zone: Option<Zone>,
    ) -> FastResult {
        Ok(Ok(FastDateTime { years, months, days, hours, minutes, seconds, nanos, zone }))
    }

    fn parse(&self, s: &[char]) -> FastResult {
        use FastField::*;
        let len = s.len();
        let fail = |i: usize| Ok(Err(i));
        let d = |f| self.default(f);
        let z = |f| self.default_zero(f);

        let Some(years) = digits(s, 0, 4) else { return fail(0) };
        if len == 4 {
            return if self.is_optional(Month) {
                Self::date_time(years, d(Month), d(Day), d(Hour), d(Minute), d(Second), d(Nano), None)
            } else {
                fail(4)
            };
        }
        if s[4] != '-' || self.max_allowed == Some(Year) {
            return fail(4);
        }

        let Some(months) = digits(s, 5, 7).filter(|m| *m <= 12) else { return fail(5) };
        let months = Some(months);
        if len == 7 {
            return if self.is_optional(Day) {
                Self::date_time(years, months, d(Day), d(Hour), d(Minute), d(Second), d(Nano), None)
            } else {
                fail(7)
            };
        }
        if s[7] != '-' || self.max_allowed == Some(Month) {
            return fail(7);
        }

        let Some(days) = digits(s, 8, 10).filter(|v| *v <= 31) else { return fail(8) };
        let days = Some(days);
        if len == 10 {
            return if self.optional_time || self.is_optional(Hour) {
                Self::date_time(years, months, days, d(Hour), d(Minute), d(Second), d(Nano), None)
            } else {
                fail(10)
            };
        }
        if s[10] != self.separator || self.max_allowed == Some(Day) {
            return fail(10);
        }
        if len == 11 {
            return if self.is_optional(Hour) {
                Self::date_time(years, months, days, d(Hour), d(Minute), d(Second), d(Nano), None)
            } else {
                fail(11)
            };
        }

        // hours, then a zone or the minutes
        let Some(hours) = digits(s, 11, 13).filter(|v| *v <= 23) else { return fail(11) };
        let hours = Some(hours);
        if len == 13 {
            return if self.is_optional(Minute) && self.timezone != TimezonePresence::Mandatory {
                Self::date_time(years, months, days, hours, z(Minute), z(Second), z(Nano), None)
            } else {
                fail(13)
            };
        }
        if is_zone_start(s[13]) {
            let zone = self.parse_zone(s, 13)?;
            return if zone.is_some() && self.is_optional(Minute) {
                Self::date_time(years, months, days, hours, z(Minute), z(Second), z(Nano), zone)
            } else {
                fail(13)
            };
        }
        if s[13] != ':' || self.max_allowed == Some(Hour) {
            return fail(13);
        }

        let Some(minutes) = digits(s, 14, 16).filter(|v| *v <= 59) else { return fail(14) };
        let minutes = Some(minutes);
        if len == 16 {
            return if self.is_optional(Second) && self.timezone != TimezonePresence::Mandatory {
                Self::date_time(years, months, days, hours, minutes, z(Second), z(Nano), None)
            } else {
                fail(16)
            };
        }
        if is_zone_start(s[16]) {
            let zone = self.parse_zone(s, 16)?;
            return if zone.is_some() && self.is_optional(Second) {
                Self::date_time(years, months, days, hours, minutes, z(Second), z(Nano), zone)
            } else {
                fail(16)
            };
        }
        if s[16] != ':' || self.max_allowed == Some(Minute) {
            return fail(16);
        }

        let Some(seconds) = digits(s, 17, 19).filter(|v| *v <= 59) else { return fail(17) };
        let seconds = Some(seconds);
        if len == 19 {
            return if self.is_optional(Nano) && self.timezone != TimezonePresence::Mandatory {
                Self::date_time(years, months, days, hours, minutes, seconds, z(Nano), None)
            } else {
                fail(19)
            };
        }
        if is_zone_start(s[19]) {
            let zone = self.parse_zone(s, 19)?;
            return if zone.is_some() {
                Self::date_time(years, months, days, hours, minutes, seconds, z(Nano), zone)
            } else {
                fail(19)
            };
        }
        if !self.is_decimal_separator(s[19]) || self.max_allowed == Some(Second) {
            return fail(19);
        }

        // the fraction: millis, nanos or anything between, up to 9 digits
        let mut nanos = 0;
        let mut pos = 20;
        while pos < len && pos < 29 && s[pos].is_ascii_digit() {
            nanos = nanos * 10 + s[pos].to_digit(10).expect("a digit") as i64;
            pos += 1;
        }
        if pos == 20 {
            return fail(20);
        }
        nanos *= 10_i64.pow((29 - pos) as u32);
        let nanos = Some(nanos);
        if len == pos {
            return if self.timezone != TimezonePresence::Mandatory {
                Self::date_time(years, months, days, hours, minutes, seconds, nanos, None)
            } else {
                fail(pos)
            };
        }
        if is_zone_start(s[pos]) {
            let zone = self.parse_zone(s, pos)?;
            return if zone.is_some() {
                Self::date_time(years, months, days, hours, minutes, seconds, nanos, zone)
            } else {
                fail(pos)
            };
        }
        fail(pos)
    }

    fn is_decimal_separator(&self, c: char) -> bool {
        match self.decimal {
            DecimalSeparator::Dot => c == '.',
            DecimalSeparator::Comma => c == ',',
            DecimalSeparator::Both => c == '.' || c == ',',
        }
    }

    /// Engine.parseZoneId: numeric offsets directly, anything else through
    /// ZoneId.of. `Ok(None)` is an invalid zone.
    fn parse_zone(&self, s: &[char], mut pos: usize) -> Result<Option<Zone>, String> {
        if self.timezone == TimezonePresence::Forbidden {
            return Ok(None);
        }
        let len = s.len();
        let first = s[pos];
        if first == 'Z' && len == pos + 1 {
            return Ok(Some(Zone::offset(0)));
        }
        let positive = match first {
            '+' => true,
            '-' => false,
            _ => return java_time::zone_id_of(&s[pos..].iter().collect::<String>()),
        };
        pos += 1;
        let Some(hours) = digits(s, pos, pos + 2).filter(|h| *h <= 23) else { return Ok(None) };
        pos += 2;
        let offset = |h: i64, m: i64, sec: i64| {
            let total = h * 3600 + m * 60 + sec;
            // ZoneOffset.ofTotalSeconds: at most 18 hours either way
            (total <= 18 * 3600).then(|| Zone::offset((if positive { total } else { -total }) as i32))
        };
        if len == pos {
            return Ok(offset(hours, 0, 0));
        }
        let colon = s[pos] == ':';
        if colon {
            pos += 1;
        }
        let Some(minutes) = digits(s, pos, pos + 2).filter(|m| *m <= 59) else { return Ok(None) };
        pos += 2;
        if len == pos {
            return Ok(offset(hours, minutes, 0));
        }
        // both separators are colons, or neither is
        if (s[pos] == ':') != colon {
            return Ok(None);
        }
        if colon {
            pos += 1;
        }
        let Some(seconds) = digits(s, pos, pos + 2).filter(|v| *v <= 59) else { return Ok(None) };
        pos += 2;
        if len == pos {
            return Ok(offset(hours, minutes, seconds));
        }
        Ok(None)
    }
}

/// Region zone ids start with a letter; so do Z and UT/UTC/GMT.
fn is_zone_start(c: char) -> bool {
    c == '+' || c == '-' || c.is_ascii_alphabetic()
}

// ---------------------------------------------------------------------------
// EpochTime
// ---------------------------------------------------------------------------

/// The parsers of epoch_millis and epoch_second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Epoch {
    /// MILLISECONDS_PARSER_WO_NANOS: `-?\d{1,19}`
    MillisWoNanos,
    /// MILLISECONDS_PARSER_WO_NANOS_ROUNDING: the same, rounding up
    MillisWoNanosRounding,
    /// MILLISECONDS_PARSER_W_NANOS: an optional fraction of up to six digits
    MillisWNanos,
    /// MILLISECONDS_PARSER_ENDING_IN_PERIOD: digits and a '.'
    MillisEndingInPeriod,
    /// SECONDS_FORMATTER1: an optional fraction of up to nine digits; the
    /// round-up parser defaults the nanosecond to 999_999_999
    Seconds { round_up: bool },
    /// SECONDS_FORMATTER2: digits and a '.'
    SecondsEndingInPeriod { round_up: bool },
}

/// The optional '-' (the NEGATIVE_SIGN_FIELD text) and 1 to 19 digits of
/// a SignStyle.NOT_NEGATIVE value: (negative, value, position after).
fn epoch_digits(s: &[char]) -> Option<(bool, i64, usize)> {
    let negative = s.first() == Some(&'-');
    let start = negative as usize;
    let mut pos = start;
    let mut value: i64 = 0;
    while pos < s.len() && pos - start < 19 && s[pos].is_ascii_digit() {
        value = value.checked_mul(10)?.checked_add(s[pos].to_digit(10)? as i64)?;
        pos += 1;
    }
    (pos > start).then_some((negative, value, pos))
}

/// appendFraction(field, 0, max, true): '.' and up to `max` digits, as a
/// value of the field's range scaled to `scale`; None without a '.'.
fn epoch_fraction(s: &[char], pos: usize, max: usize, scale: i64) -> (Option<i64>, usize) {
    if s.get(pos) != Some(&'.') {
        return (None, pos);
    }
    let mut end = pos + 1;
    let mut value = 0;
    while end < s.len() && end - pos - 1 < max && s[end].is_ascii_digit() {
        value = value * 10 + s[end].to_digit(10).expect("a digit") as i64;
        end += 1;
    }
    let n = end - pos - 1;
    if n == 0 {
        return (None, end);
    }
    (Some(value * scale / 10_i64.pow(n as u32)), end)
}

impl Epoch {
    /// The instant (seconds, nano-of-second) the whole text means, or None.
    fn parse(self, s: &[char]) -> Option<(i64, i64)> {
        let (negative, value, pos) = epoch_digits(s)?;
        match self {
            Epoch::MillisWoNanos | Epoch::MillisWoNanosRounding => {
                (pos == s.len()).then_some(())?;
                let round_up = self == Epoch::MillisWoNanosRounding;
                Some(resolve_millis(negative, value, round_up.then_some(999_999), round_up))
            }
            Epoch::MillisWNanos => {
                let (nanos_of_milli, end) = epoch_fraction(s, pos, 6, 1_000_000);
                (end == s.len()).then_some(())?;
                Some(resolve_millis(negative, value, nanos_of_milli, false))
            }
            Epoch::MillisEndingInPeriod => {
                (s.get(pos) == Some(&'.') && pos + 1 == s.len()).then_some(())?;
                Some(resolve_millis(negative, value, None, false))
            }
            Epoch::Seconds { round_up } => {
                let (nanos, end) = epoch_fraction(s, pos, 9, 1_000_000_000);
                (end == s.len()).then_some(())?;
                resolve_seconds(negative, value, nanos, round_up)
            }
            Epoch::SecondsEndingInPeriod { round_up } => {
                (s.get(pos) == Some(&'.') && pos + 1 == s.len()).then_some(())?;
                resolve_seconds(negative, value, None, round_up)
            }
        }
    }
}

/// UNSIGNED_MILLIS.resolve. A user's fraction moves a negative value
/// further from the epoch; the rounding default (999_999 nanoseconds)
/// moves it toward positive infinity.
fn resolve_millis(negative: bool, value: i64, nanos_of_milli: Option<i64>, round_up: bool) -> (i64, i64) {
    if negative {
        let seconds_and_millis = -value;
        let mut seconds = seconds_and_millis / 1_000;
        let mut nanos = seconds_and_millis % 1_000 * 1_000_000;
        if let Some(n) = nanos_of_milli {
            if round_up {
                nanos += n;
            } else {
                nanos -= n;
            }
        }
        if nanos < 0 {
            seconds -= 1;
            nanos += 1_000_000_000;
        }
        (seconds, nanos)
    } else {
        (value / 1_000, value % 1_000 * 1_000_000 + nanos_of_milli.unwrap_or(0))
    }
}

/// UNSIGNED_SECONDS.resolve, then the nanosecond's range check: "-1.0"
/// resolves to nanosecond 1_000_000_000 and fails. Without a fraction the
/// nanosecond is the round-up default, else zero.
fn resolve_seconds(negative: bool, value: i64, nanos: Option<i64>, round_up: bool) -> Option<(i64, i64)> {
    let mut seconds = value;
    let mut nanos = nanos;
    if negative {
        seconds = -seconds;
        if let Some(n) = nanos {
            seconds -= 1;
            nanos = Some(1_000_000_000 - n);
        }
    }
    let nanos = nanos.unwrap_or(if round_up { 999_999_999 } else { 0 });
    (nanos < 1_000_000_000).then_some((seconds, nanos))
}

/// EpochTime's printers: the instant (seconds, nano-of-second).
fn print_epoch(seconds: i64, nanos: i64, millis: bool) -> String {
    let mut out = String::new();
    // NEGATIVE_SIGN_FIELD: printed for instants before the epoch
    if seconds < 0 {
        out.push('-');
    }
    if millis {
        // UNSIGNED_MILLIS, then NANOS_OF_MILLI when the nanos are not whole
        // milliseconds
        let mut ms = seconds as i128 * 1_000;
        let unsigned = if ms >= 0 {
            ms + (nanos / 1_000_000) as i128
        } else {
            if nanos % 1_000_000 != 0 {
                ms += 1;
            }
            -(ms + (nanos / 1_000_000) as i128)
        };
        out.push_str(&unsigned.to_string());
        if nanos % 1_000_000 != 0 {
            let fraction = if seconds < 0 { (1_000_000_000 - nanos) % 1_000_000 } else { nanos % 1_000_000 };
            push_fraction(&mut out, fraction, 6);
        }
    } else {
        // UNSIGNED_SECONDS, then NANOS_OF_SECOND
        let unsigned = if seconds >= 0 {
            seconds as i128
        } else {
            -(seconds as i128 + (nanos != 0) as i128)
        };
        out.push_str(&unsigned.to_string());
        let fraction = if seconds < 0 { (1_000_000_000 - nanos) % 1_000_000_000 } else { nanos };
        push_fraction(&mut out, fraction, 9);
    }
    out
}

/// appendFraction(field, 0, width, true) printing a value of a range with
/// `width` digits: trailing zeros dropped, nothing for zero.
fn push_fraction(out: &mut String, value: i64, width: usize) {
    if value == 0 {
        return;
    }
    let digits = format!("{value:0width$}");
    out.push('.');
    out.push_str(digits.trim_end_matches('0'));
}

// ---------------------------------------------------------------------------
// What a parser read
// ---------------------------------------------------------------------------

/// The TemporalAccessor a parser returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Accessor {
    /// FastDateTimeParser's DateTime record
    Fast(FastDateTime),
    /// a java.time Parsed; `utc`: the formatter's override zone is UTC
    /// (DateTimeFormatter.withZone), which is the zone when none was parsed
    Java { resolved: Resolved, utc: bool },
    /// EpochTime's fields: instant seconds and nano-of-second
    Epoch { seconds: i64, nanos: i64 },
}

impl Accessor {
    /// TemporalQueries.zone(): the zone id, else the offset.
    pub(crate) fn zone(&self) -> Result<Option<Zone>, String> {
        match self {
            Accessor::Fast(dt) => Ok(dt.zone.clone()),
            Accessor::Java { resolved, utc } => {
                let parsed = resolved.zone_or_offset()?;
                Ok(parsed.or_else(|| utc.then(|| Zone::offset(0))))
            }
            Accessor::Epoch { .. } => Ok(None),
        }
    }

    /// TemporalQueries.offset().
    pub fn offset(&self) -> Result<Option<i32>, String> {
        match self {
            Accessor::Fast(dt) => Ok(dt.offset()),
            Accessor::Java { resolved, .. } => resolved.offset(),
            Accessor::Epoch { .. } => Ok(None),
        }
    }

    /// TemporalQueries.zoneId(): a parsed zone id that is not an offset.
    pub fn zone_id(&self) -> Option<Zone> {
        match self {
            Accessor::Fast(dt) => dt.zone.clone(),
            Accessor::Java { resolved, utc } => resolved.zone.clone().or_else(|| utc.then(|| Zone::offset(0))),
            Accessor::Epoch { .. } => None,
        }
    }

    /// TemporalAccessor.isSupported.
    pub(crate) fn is_supported(&self, field: Field) -> bool {
        self.get_long(field).is_some()
    }

    /// TemporalAccessor.getLong of the fields DateFormatters.from asks for.
    pub(crate) fn get_long(&self, field: Field) -> Option<i64> {
        match self {
            Accessor::Fast(dt) => match field {
                Field::Year => Some(dt.years),
                Field::MonthOfYear => dt.months,
                Field::DayOfMonth => dt.days,
                Field::HourOfDay => dt.hours,
                Field::MinuteOfHour => dt.minutes,
                Field::SecondOfMinute => dt.seconds,
                Field::NanoOfSecond => dt.hours.and(dt.minutes).and(dt.seconds).map(|_| dt.nanos.unwrap_or(0)),
                Field::OffsetSeconds => dt.offset().map(i64::from),
                _ => None,
            },
            Accessor::Java { resolved, .. } => resolved.get_long(field),
            Accessor::Epoch { nanos, .. } => (field == Field::NanoOfSecond).then_some(*nanos),
        }
    }

    /// TemporalAccessor.get: the value, checked against the field's range.
    pub(crate) fn get(&self, field: Field) -> Result<i64, String> {
        let v = self.get_long(field).ok_or_else(|| format!("Unsupported field: {}", field.name()))?;
        check_valid(field, v)?;
        Ok(v)
    }

    /// The DateTime record's LOCAL_DATE_QUERY shortcut: LocalDate.of with
    /// both month and day, else no date. None for other accessors.
    pub(crate) fn fast_local_date(&self) -> Option<Result<Option<Date>, String>> {
        match self {
            Accessor::Fast(dt) => Some(match (dt.months, dt.days) {
                (Some(m), Some(d)) => Date::of(dt.years, m, d).map(Some),
                _ => Ok(None),
            }),
            _ => None,
        }
    }

    /// TemporalQueries.localTime().
    pub(crate) fn local_time(&self) -> Option<Time> {
        match self {
            Accessor::Fast(dt) => match (dt.hours, dt.minutes, dt.seconds) {
                (Some(h), Some(m), Some(s)) => {
                    Some(Time { hour: h as u32, minute: m as u32, second: s as u32, nano: dt.nanos.unwrap_or(0) as u32 })
                }
                _ => None,
            },
            Accessor::Java { resolved, .. } => resolved.time,
            Accessor::Epoch { .. } => None,
        }
    }

    pub(crate) fn resolved_date(&self) -> Option<Date> {
        match self {
            Accessor::Java { resolved, .. } => resolved.date,
            _ => None,
        }
    }

    /// Instant.from(accessor), as Setting.dateSetting applies it to what
    /// DateFormatter.parse read: the instant's seconds and nanoseconds,
    /// or the DateTimeException and its cause (type, reason). The DateTime
    /// record has INSTANT_SECONDS only with a full date and time, read at
    /// its offset (UTC without one: a region zone is not applied).
    /// Formatter-built accessors (none of the date settings' format)
    /// are not converted here: None.
    pub fn to_instant(&self) -> Option<Result<(i64, i64), Vec<(&'static str, String)>>> {
        match self {
            Accessor::Epoch { seconds, nanos } => Some(Ok((*seconds, *nanos))),
            Accessor::Fast(dt) => {
                let unable = |cause: String, cause_type: &'static str| {
                    vec![
                        (
                            "date_time_exception",
                            format!(
                                "Unable to obtain Instant from TemporalAccessor: {} of type org.elasticsearch.common.time.DateTime",
                                dt.record_string()
                            ),
                        ),
                        (cause_type, cause),
                    ]
                };
                let (Some(months), Some(days), Some(hours), Some(minutes), Some(seconds)) =
                    (dt.months, dt.days, dt.hours, dt.minutes, dt.seconds)
                else {
                    return Some(Err(unable("No InstantSeconds value available".into(), "unsupported_temporal_type_exception")));
                };
                // LocalDateTime.of(years, months, days, hours, minutes, seconds)
                let checked = Date::of(dt.years, months, days).and_then(|date| {
                    check_valid(Field::HourOfDay, hours)?;
                    check_valid(Field::MinuteOfHour, minutes)?;
                    check_valid(Field::SecondOfMinute, seconds)?;
                    Ok(date)
                });
                let date = match checked {
                    Ok(d) => d,
                    Err(m) => return Some(Err(unable(m, "date_time_exception"))),
                };
                let offset = dt.offset().unwrap_or(0) as i64;
                let epoch_second = date.epoch_day() * 86_400 + hours * 3_600 + minutes * 60 + seconds - offset;
                Some(Ok((epoch_second, dt.nanos.unwrap_or(0))))
            }
            Accessor::Java { .. } => None,
        }
    }

    /// INSTANT_SECONDS and NANO_OF_SECOND, for epoch inputs.
    pub(crate) fn instant(&self) -> Option<(i64, i64)> {
        match self {
            Accessor::Epoch { seconds, nanos } => Some((*seconds, *nanos)),
            _ => None,
        }
    }
}

impl fmt::Display for Accessor {
    /// toString(), as DateFormatters.from's error quotes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Accessor::Fast(dt) => write!(f, "{dt:?}"),
            Accessor::Java { resolved, .. } => write!(f, "{resolved}"),
            Accessor::Epoch { seconds, nanos } => write!(
                f,
                "{{NanoOfSecond={nanos}, InstantSeconds={seconds}, MicroOfSecond={}, MilliOfSecond={}}},ISO",
                nanos / 1_000,
                nanos / 1_000_000
            ),
        }
    }
}

/// A ZonedDateTime (at a zone with a fixed offset).
#[derive(Clone, Debug, PartialEq)]
pub struct Zoned {
    pub date: Date,
    pub time: Time,
    pub zone: Zone,
}

impl Zoned {
    /// Instant.getEpochSecond.
    pub fn epoch_second(&self) -> i64 {
        self.date.epoch_day() * 86_400 + self.time.nano_of_day() / 1_000_000_000 - self.zone.offset as i64
    }

    /// DateUtils.toLongMillis(toInstant()): milliseconds since the epoch,
    /// an error beyond a long.
    pub fn to_epoch_millis(&self) -> Result<i64, DateParseError> {
        instant_to_millis(self.epoch_second(), self.time.nano as i64)
    }

    /// Resolution.convert(toInstant()).
    pub fn to_value(&self, resolution: Resolution) -> Result<i64, DateParseError> {
        resolution.of_instant(self.epoch_second(), self.time.nano as i64)
    }
}

/// DateUtils.toLongMillis: Instant.toEpochMilli, its overflow an
/// IllegalArgumentException.
fn instant_to_millis(seconds: i64, nano: i64) -> Result<i64, DateParseError> {
    let millis = seconds as i128 * 1_000 + (nano / 1_000_000) as i128;
    i64::try_from(millis).map_err(|_| {
        let when = if millis > 0 { "future" } else { "past" };
        DateParseError::TooFar(format!(
            "date[{}] is too far in the {when} to be represented in a long milliseconds variable",
            instant_string(seconds, nano)
        ))
    })
}

/// Instant.toString (DateTimeFormatter.ISO_INSTANT).
pub fn instant_string(seconds: i64, nanos: i64) -> String {
    let date = Date::of_epoch_day(seconds.div_euclid(86_400));
    let sod = seconds.rem_euclid(86_400);
    let year = if date.year > 9999 {
        format!("+{}", date.year)
    } else if date.year < 0 {
        format!("-{:04}", -date.year)
    } else {
        format!("{:04}", date.year)
    };
    let fraction = if nanos == 0 {
        String::new()
    } else if nanos % 1_000_000 == 0 {
        format!(".{:03}", nanos / 1_000_000)
    } else if nanos % 1_000 == 0 {
        format!(".{:06}", nanos / 1_000)
    } else {
        format!(".{nanos:09}")
    };
    format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
        date.month,
        date.day,
        sod / 3600,
        sod / 60 % 60,
        sod % 60
    )
}

// ---------------------------------------------------------------------------
// Parsers and printers
// ---------------------------------------------------------------------------

/// A DateTimeParser.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Parser {
    Fast(FastParser),
    /// JavaTimeDateTimeParser; `utc`: the formatter's override zone is UTC
    Java { formatter: Formatter, utc: bool },
    Epoch(Epoch),
}

/// Why one parser rejected the text.
enum ParserFailure {
    /// DateTimeParseException: its message, and the resolve failure it wraps
    Invalid(String, Option<String>),
    Unsupported(String),
}

impl Parser {
    pub(crate) fn java(formatter: Formatter) -> Parser {
        Parser::Java { formatter, utc: false }
    }

    /// DateTimeParser.tryParse: the accessor, or the index of the error;
    /// `Err` for input this port cannot interpret.
    fn try_parse(&self, text: &str) -> Result<Result<Accessor, usize>, String> {
        match self {
            Parser::Fast(p) => {
                let chars: Vec<char> = text.chars().collect();
                Ok(p.try_parse(&chars)?.map(Accessor::Fast))
            }
            Parser::Java { formatter, utc } => {
                Ok(formatter.try_parse(text)?.map(|resolved| Accessor::Java { resolved, utc: *utc }))
            }
            Parser::Epoch(e) => {
                let chars: Vec<char> = text.chars().collect();
                Ok(e.parse(&chars).map(|(seconds, nanos)| Accessor::Epoch { seconds, nanos }).ok_or(0))
            }
        }
    }

    /// DateTimeParser.parse.
    fn parse(&self, text: &str) -> Result<Accessor, ParserFailure> {
        match self {
            Parser::Java { formatter, utc } => match formatter.parse(text) {
                Ok(resolved) => Ok(Accessor::Java { resolved, utc: *utc }),
                Err(JavaParseError::Invalid(m)) => Err(ParserFailure::Invalid(m, None)),
                Err(JavaParseError::Resolve(m, cause)) => Err(ParserFailure::Invalid(m, Some(cause))),
                Err(JavaParseError::Unsupported(m)) => Err(ParserFailure::Unsupported(m)),
            },
            _ => match self.try_parse(text) {
                Ok(Ok(a)) => Ok(a),
                // FastDateTimeParser.parse; an epoch formatter always has
                // several parsers, so its own message is never seen
                Ok(Err(_)) => Err(ParserFailure::Invalid("Could not fully parse datetime".into(), None)),
                Err(m) => Err(ParserFailure::Unsupported(m)),
            },
        }
    }

    fn with_locale(&self, locale: Locale) -> Parser {
        match self {
            Parser::Java { formatter, utc } => Parser::Java { formatter: formatter.with_locale(locale), utc: *utc },
            other => other.clone(),
        }
    }

    /// JavaDateFormatter.defaultRoundUp. The java.time parser becomes a new
    /// formatter (SMART resolving, the original's locale) that defaults
    /// the fields the formatter's description does not name.
    pub(crate) fn default_round_up(&self) -> Parser {
        match self {
            Parser::Fast(p) => Parser::Fast(p.with_defaults(&[
                (FastField::Month, 1),
                (FastField::Day, 1),
                (FastField::Hour, 23),
                (FastField::Minute, 59),
                (FastField::Second, 59),
                (FastField::Nano, 999_999_999),
            ])),
            Parser::Java { formatter, utc } => {
                let mut b = Builder::new();
                b.append(formatter);
                if formatter.mentions(Field::DayOfYear.name().as_str()) {
                    b.default_value(Field::DayOfYear, 1);
                } else if !formatter.mentions("WeekBasedYear") {
                    b.default_value(Field::MonthOfYear, 1);
                    b.default_value(Field::DayOfMonth, 1);
                }
                if formatter.mentions("ClockHourOfAmPm") {
                    b.default_value(Field::ClockHourOfAmPm, 11);
                    b.default_value(Field::AmPmOfDay, 1);
                } else if formatter.mentions("HourOfAmPm") {
                    b.default_value(Field::HourOfAmPm, 11);
                    b.default_value(Field::AmPmOfDay, 1);
                } else {
                    b.default_value(Field::HourOfDay, 23);
                }
                b.default_value(Field::MinuteOfHour, 59);
                b.default_value(Field::SecondOfMinute, 59);
                b.default_value(Field::NanoOfSecond, 999_999_999);
                let f = b.build(ResolverStyle::Smart).with_locale(formatter.locale());
                Parser::Java { formatter: f, utc: *utc }
            }
            Parser::Epoch(e) => Parser::Epoch(match e {
                Epoch::Seconds { .. } => Epoch::Seconds { round_up: true },
                Epoch::SecondsEndingInPeriod { .. } => Epoch::SecondsEndingInPeriod { round_up: true },
                // epoch_millis lists its round-up parsers explicitly
                other => *other,
            }),
        }
    }
}

/// A DateTimePrinter.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Printer {
    /// JavaTimeDateTimePrinter; `utc`: the override zone is UTC, so a
    /// date-time is printed as its instant at UTC
    Java { formatter: Formatter, utc: bool },
    EpochMillis,
    EpochSecond,
}

impl Printer {
    pub(crate) fn java(formatter: Formatter) -> Printer {
        Printer::Java { formatter, utc: false }
    }

    fn with_locale(&self, locale: Locale) -> Printer {
        match self {
            Printer::Java { formatter, utc } => Printer::Java { formatter: formatter.with_locale(locale), utc: *utc },
            other => other.clone(),
        }
    }

    /// DateTimeFormatter.format of an instant at `offset`, in the region
    /// `region` if any.
    fn format(&self, seconds: i64, nanos: i64, offset: i32, region: Option<&'static str>) -> Result<String, String> {
        match self {
            Printer::Java { formatter, utc } => {
                let dt = match utc {
                    true => DateTimeValue::of_epoch(seconds, nanos as u32, 0),
                    false => DateTimeValue { region, ..DateTimeValue::of_epoch(seconds, nanos as u32, offset) },
                };
                formatter.format(&dt)
            }
            Printer::EpochMillis => Ok(print_epoch(seconds, nanos, true)),
            Printer::EpochSecond => Ok(print_epoch(seconds, nanos, false)),
        }
    }
}

// ---------------------------------------------------------------------------
// DateFormatter
// ---------------------------------------------------------------------------

/// A DateFormatter (JavaDateFormatter): the format it was built from, its
/// printer, parsers and round-up parsers, and its locale.
#[derive(Clone, Debug)]
pub struct DateFormatter {
    format: String,
    printer: Printer,
    parsers: Vec<Parser>,
    round_up: Vec<Parser>,
    locale: Locale,
}

impl PartialEq for DateFormatter {
    /// JavaDateFormatter.equals: the format and the locale (the zone of the
    /// formatters built here is that of their format).
    fn eq(&self, other: &Self) -> bool {
        self.format == other.format && self.locale == other.locale
    }
}

impl DateFormatter {
    /// JavaDateFormatter(format, printer, parsers...): round-up parsers by
    /// defaultRoundUp.
    pub(crate) fn new(format: &str, printer: Printer, parsers: Vec<Parser>) -> DateFormatter {
        let round_up = parsers.iter().map(Parser::default_round_up).collect();
        DateFormatter::with_round_up(format, printer, round_up, parsers)
    }

    /// JavaDateFormatter(format, printer, roundupParsers, parsers).
    pub(crate) fn with_round_up(format: &str, printer: Printer, round_up: Vec<Parser>, parsers: Vec<Parser>) -> DateFormatter {
        DateFormatter { format: format.to_string(), printer, parsers, round_up, locale: Locale::Root }
    }

    /// JavaDateFormatter.combined: the first formatter's printer, all the
    /// parsers in order.
    fn combined(input: &str, formatters: Vec<DateFormatter>) -> DateFormatter {
        let printer = formatters[0].printer.clone();
        let locale = formatters[0].locale;
        let mut parsers = Vec::new();
        let mut round_up = Vec::new();
        for f in formatters {
            parsers.extend(f.parsers);
            round_up.extend(f.round_up);
        }
        DateFormatter { format: input.to_string(), printer, parsers, round_up, locale }
    }

    /// DateFormatter.forPattern: an optional leading "8" (the 6.x way of
    /// asking for java.time), then formats joined by "||".
    pub fn for_pattern(input: &str) -> Result<DateFormatter, FormatError> {
        if input.is_empty() {
            return Err(FormatError::Invalid("No date pattern provided".into(), None));
        }
        let input = input.strip_prefix('8').unwrap_or(input);
        let patterns: Vec<&str> = input.split("||").collect();
        if patterns.iter().any(|p| p.is_empty()) {
            return Err(FormatError::Invalid(
                format!("Cannot have empty element in multi date format pattern: {input}"),
                None,
            ));
        }
        let mut formatters = Vec::with_capacity(patterns.len());
        for p in patterns {
            formatters.push(date_formatters::for_pattern(p)?);
        }
        if formatters.len() == 1 {
            return Ok(formatters.pop().expect("one formatter"));
        }
        Ok(DateFormatter::combined(input, formatters))
    }

    /// DateFormatter.forPattern(format).withLocale(locale).
    pub fn for_pattern_locale(input: &str, locale: Locale) -> Result<DateFormatter, FormatError> {
        Ok(DateFormatter::for_pattern(input)?.with_locale(locale))
    }

    /// withLocale: the printer and every parser in that locale.
    pub fn with_locale(&self, locale: Locale) -> DateFormatter {
        if locale == self.locale {
            return self.clone();
        }
        DateFormatter {
            format: self.format.clone(),
            printer: self.printer.with_locale(locale),
            parsers: self.parsers.iter().map(|p| p.with_locale(locale)).collect(),
            round_up: self.round_up.iter().map(|p| p.with_locale(locale)).collect(),
            locale,
        }
    }

    /// pattern(): the format as given (a combined one whole).
    pub fn pattern(&self) -> &str {
        &self.format
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    /// Whether the printer's override zone is UTC (zone() is UTC).
    pub fn zone_is_utc(&self) -> bool {
        matches!(self.printer, Printer::Java { utc: true, .. })
    }

    /// JavaDateFormatter.parse.
    pub fn parse(&self, input: &str) -> Result<Accessor, DateParseError> {
        self.parse_with(input, &self.parsers)
    }

    /// JavaDateFormatter.roundupParse.
    pub fn round_up_parse(&self, input: &str) -> Result<Accessor, DateParseError> {
        self.parse_with(input, &self.round_up)
    }

    fn parse_with(&self, input: &str, parsers: &[Parser]) -> Result<Accessor, DateParseError> {
        if input.is_empty() {
            return Err(DateParseError::IllegalArgument("cannot parse empty datetime".into()));
        }
        let failed = |parse: String, resolve: Option<String>| DateParseError::Parse {
            message: format!("failed to parse date field [{}] with format [{}]", truncate_for_error(input), self.format),
            parse,
            resolve,
        };
        // doParse
        if parsers.len() > 1 {
            for p in parsers {
                match p.try_parse(input) {
                    Ok(Ok(a)) => return Ok(a),
                    Ok(Err(_)) => {}
                    Err(m) => return Err(unsupported_input(input, &m)),
                }
            }
            return Err(failed("Failed to parse with all enclosed parsers".into(), None));
        }
        match parsers[0].parse(input) {
            Ok(a) => Ok(a),
            Err(ParserFailure::Invalid(m, resolve)) => Err(failed(m, resolve)),
            Err(ParserFailure::Unsupported(m)) => Err(unsupported_input(input, &m)),
        }
    }

    /// DateFormatter.parseMillis: parse, DateFormatters.from (Locale.ROOT,
    /// UTC), then milliseconds since the epoch.
    pub fn parse_millis(&self, input: &str) -> Result<i64, DateParseError> {
        let accessor = self.parse(input)?;
        date_formatters::from(&accessor, Locale::Root, &Zone::offset(0))?.to_epoch_millis()
    }

    /// DateFieldType.parse: the field's formatter, DateFormatters.from with
    /// the formatter's locale, milliseconds since the epoch.
    pub fn parse_field_millis(&self, input: &str) -> Result<i64, DateParseError> {
        self.parse_field(input, Resolution::Milliseconds)
    }

    /// DateFieldType.parse in the field's resolution.
    pub fn parse_field(&self, input: &str, resolution: Resolution) -> Result<i64, DateParseError> {
        let accessor = self.parse(input)?;
        date_formatters::from(&accessor, self.locale, &Zone::offset(0))?.to_value(resolution)
    }

    /// The printer's text of an instant at UTC (formatter.format of
    /// Resolution.toInstant(value).atZone(UTC)); the error is the
    /// DateTimeException's message.
    pub fn format_instant(&self, seconds: i64, nanos: i64) -> Result<String, String> {
        self.printer.format(seconds, nanos, 0, None)
    }

    /// The printer's text of a ZonedDateTime: the instant at `offset`, a
    /// zone id pattern printing `region`.
    pub fn format_zoned(&self, seconds: i64, nanos: i64, offset: i32, region: Option<&'static str>) -> Result<String, String> {
        self.printer.format(seconds, nanos, offset, region)
    }

    /// DateFormatter.formatMillis: the instant at the formatter's zone,
    /// else UTC. The error is the DateTimeException's message.
    pub fn format_millis(&self, millis: i64) -> Result<String, String> {
        self.format_millis_at(millis, 0)
    }

    /// The instant `millis` at `offset` (DocValueFormat.DateTime with a
    /// fixed-offset time zone), printed.
    pub fn format_millis_at(&self, millis: i64, offset: i32) -> Result<String, String> {
        self.printer.format(millis.div_euclid(1_000), millis.rem_euclid(1_000) * 1_000_000, offset, None)
    }

    /// The instant `millis` in `zone` (DocValueFormat.DateTime: the
    /// instant atZone the time zone), printed: at the zone's offset at that
    /// instant, a zone id pattern printing a region's id.
    pub fn format_millis_in(&self, millis: i64, zone: TimeZone) -> Result<String, String> {
        let (seconds, nanos) = (millis.div_euclid(1_000), millis.rem_euclid(1_000) * 1_000_000);
        self.printer.format(seconds, nanos, zone.offset_at_millis(millis), zone.region_id())
    }

    /// DateMathParser.parse of a date without math ("now" and "||" are
    /// the caller's): the formatter's parser, or its round-up parser, then
    /// DateFormatters.from at UTC. Errors are JavaDateMathParser's
    /// parse_exception reason: "failed to parse date field [...] with
    /// format [...]: [<the cause's message>]", with the cause.
    pub fn parse_date_math_millis(&self, text: &str, round_up: bool) -> Result<i64, DateMathError> {
        self.parse_date_math(text, round_up, Resolution::Milliseconds)
    }

    /// parse_date_math_millis, then Resolution.convert of the instant (its
    /// failure DateMathError::Convert).
    pub fn parse_date_math(&self, text: &str, round_up: bool, resolution: Resolution) -> Result<i64, DateMathError> {
        self.parse_date_math_at(text, round_up, resolution, 0)
    }

    /// parse_date_math with the parser's time zone a fixed offset of
    /// `offset` seconds (JavaDateMathParser.parse with a ZoneOffset): the
    /// zone of a date that does not name its own.
    pub fn parse_date_math_at(
        &self,
        text: &str,
        round_up: bool,
        resolution: Resolution,
        offset: i32,
    ) -> Result<i64, DateMathError> {
        self.parse_date_math_in(text, round_up, resolution, TimeZone::Fixed(offset))
    }

    /// parse_date_math with the parser's time zone `zone`
    /// (JavaDateMathParser.parse with that ZoneId): the zone of a date
    /// that does not name its own.
    pub fn parse_date_math_in(
        &self,
        text: &str,
        round_up: bool,
        resolution: Resolution,
        zone: TimeZone,
    ) -> Result<i64, DateMathError> {
        let (seconds, nano) = self.parse_instant_in(text, round_up, zone)?;
        resolution.of_instant(seconds, nano).map_err(DateMathError::Convert)
    }

    /// JavaDateMathParser.parse: "now" and what follows it, a date and the
    /// math after its "||", or a date alone (parse_date_math_at); the math
    /// applied at the fixed offset `offset` (UTC when the parser has no
    /// time zone), then Resolution.convert.
    pub fn parse_date_math_now(
        &self,
        text: &str,
        now: Now,
        round_up: bool,
        resolution: Resolution,
        offset: i32,
    ) -> Result<i64, DateMathError> {
        self.parse_date_math_now_in(text, now, round_up, resolution, TimeZone::Fixed(offset))
    }

    /// parse_date_math_now in the time zone `zone`: the math applies to
    /// the date-time in that zone (ZonedDateTime.ofInstant).
    pub fn parse_date_math_now_in(
        &self,
        text: &str,
        now: Now,
        round_up: bool,
        resolution: Resolution,
        zone: TimeZone,
    ) -> Result<i64, DateMathError> {
        let (seconds, nano, math) = if text.starts_with("now") {
            match now {
                // the supplier throws; parse wraps what it throws
                Now::Indexing => {
                    return Err(DateMathError::Parse(
                        "could not read the current timestamp".into(),
                        Some(DateParseError::IllegalArgument("now is not used at indexing time".into())),
                    ));
                }
                Now::Unsupported => {
                    return Err(DateMathError::Unsupported(format!(
                        "date math [{}] is not supported yet",
                        truncate_for_error(text)
                    )));
                }
                Now::At(millis) => (millis.div_euclid(1000), millis.rem_euclid(1000) * 1_000_000, &text["now".len()..]),
            }
        } else {
            match text.find("||") {
                None => return self.parse_date_math_in(text, round_up, resolution, zone),
                Some(i) => {
                    let (seconds, nano) = self.parse_instant_in(&text[..i], false, zone)?;
                    (seconds, nano, &text[i + 2..])
                }
            }
        };
        let (seconds, nano) = date_math(math, seconds, nano, round_up, zone)?;
        resolution.of_instant(seconds, nano).map_err(DateMathError::Convert)
    }

    /// JavaDateMathParser.parseDateTime: the instant (epoch second, nano)
    /// of a date without math.
    ///
    /// A date without a zone or offset of its own is a local date-time in
    /// `zone` (DateFormatters.from at UTC, then withZoneSameLocal: where
    /// the local time occurs twice, +00:00 is kept if it is one of the
    /// offsets); epoch inputs are instants whatever the zone.
    fn parse_instant_in(&self, text: &str, round_up: bool, zone: TimeZone) -> Result<(i64, i64), DateMathError> {
        if text.is_empty() {
            return Err(DateMathError::Parse("cannot parse empty datetime".into(), None));
        }
        let parsed = if round_up { self.round_up_parse(text) } else { self.parse(text) };
        let zoned = parsed.and_then(|a| zoned_in(&a, Locale::Root, zone));
        match zoned {
            Ok(z) => Ok((z.epoch_second(), z.time.nano as i64)),
            Err(DateParseError::Unsupported(m)) => Err(DateMathError::Unsupported(m)),
            Err(e) => Err(DateMathError::Parse(
                format!(
                    "failed to parse date field [{}] with format [{}]: [{}]",
                    truncate_for_error(text),
                    self.format,
                    e.message()
                ),
                Some(e),
            )),
        }
    }
}

/// Why JavaDateMathParser rejected a date.
/// What "now" reads in date math (JavaDateMathParser.parse's LongSupplier).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    /// a mapper parsing a document: its supplier throws "now is not used
    /// at indexing time"
    Indexing,
    /// a request whose fixed current time this port does not hold yet
    Unsupported,
    /// a request's fixed current time in epoch milliseconds
    /// (SearchExecutionContext.nowInMillis; Instant.ofEpochMilli of it)
    At(i64),
}

/// A ZonedDateTime as date math moves it: the local date (epoch day), time
/// of day and nano, and the offset.
struct ZonedMath {
    day: i64,
    second_of_day: i64,
    nano: i64,
    offset: i32,
}

impl ZonedMath {
    fn local(&self) -> i64 {
        self.day * 86_400 + self.second_of_day
    }

    fn set_local(&mut self, local: i64) {
        self.day = local.div_euclid(86_400);
        self.second_of_day = local.rem_euclid(86_400);
    }

    /// ZonedDateTime.resolveLocal: the changed local date-time keeps the
    /// offset where it still is one (always, at a fixed offset)
    fn resolve(&mut self, zone: TimeZone) {
        let (local, offset) = zone.resolve_local(self.local(), Some(self.offset));
        self.set_local(local);
        self.offset = offset;
    }

    /// ZonedDateTime.resolveInstant: time-based units move the instant
    fn plus_instant(&mut self, zone: TimeZone, seconds: i64, nanos: i64) {
        let nano = self.nano + nanos;
        let instant = self.local() + seconds + nano.div_euclid(1_000_000_000) - self.offset as i64;
        self.nano = nano.rem_euclid(1_000_000_000);
        self.offset = zone.offset_at_second(instant);
        self.set_local(instant + self.offset as i64);
    }
}

/// JavaDateMathParser.parseMath in a time zone: each operation (`+`n
/// unit, `-`n unit, `/`unit) applied in turn to the date-time in that
/// zone; a rounding that rounds up ends one millisecond before the next
/// unit. Years and months keep the day of month where the month allows
/// it (LocalDate.plusMonths' resolvePreviousValid). Rounding and the
/// date-based units (years, months, weeks, days) change the local
/// date-time, which then resolves in the zone (each `with` of a rounding
/// on its own); hours, minutes and seconds move the instant.
fn date_math(math: &str, seconds: i64, nano: i64, round_up: bool, zone: TimeZone) -> Result<(i64, i64), DateMathError> {
    let quoted = truncate_for_error(math);
    let parse_error = |m: String| DateMathError::Parse(m, None);
    let chars: Vec<char> = math.chars().collect();
    // ZonedDateTime.ofInstant
    let offset = zone.offset_at_second(seconds);
    let mut z = ZonedMath { day: 0, second_of_day: 0, nano, offset };
    z.set_local(seconds + offset as i64);
    // LocalDate's year range: beyond it java.time throws DateTimeException
    let in_range = |day: i64| (-999_999_999..=999_999_999).contains(&Date::of_epoch_day(day).year);
    let beyond = || DateMathError::Unsupported(format!("date math [{quoted}] beyond the year range is not supported yet"));
    let plus_months = |day: i64, months: i64| -> Result<i64, DateMathError> {
        let d = Date::of_epoch_day(day);
        let total = (d.year * 12 + d.month as i64 - 1).checked_add(months).ok_or_else(beyond)?;
        let (year, month) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
        if !(-999_999_999..=999_999_999).contains(&year) {
            return Err(beyond());
        }
        let dom = d.day.min(crate::java_time::days_in_month(year, month));
        Ok(crate::java_time::epoch_day(year, month, dom))
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let (round, sign) = match c {
            '/' => (true, 1i64),
            '+' => (false, 1),
            '-' => (false, -1),
            _ => return Err(parse_error(format!("operator not supported for date math [{quoted}]"))),
        };
        if i >= chars.len() {
            return Err(parse_error(format!("truncated date math [{quoted}]")));
        }
        // Character.isDigit and Integer.parseInt also read the decimal
        // digits of other scripts; ASCII digits only here (FEATURE_MATRIX)
        let num: i64 = if !chars[i].is_ascii_digit() {
            1
        } else {
            let from = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i >= chars.len() {
                return Err(parse_error(format!("truncated date math [{quoted}]")));
            }
            let digits: String = chars[from..i].iter().collect();
            match digits.parse::<i32>() {
                Ok(n) => n as i64,
                Err(_) => return Err(parse_error(format!("invalid number in date math [{quoted}]"))),
            }
        };
        if round && num != 1 {
            return Err(parse_error(format!("rounding `/` can only be used on single unit types [{quoted}]")));
        }
        let unit = chars[i];
        i += 1;
        let n = sign * num;
        // with(LocalTime.MIN)
        let midnight = |z: &mut ZonedMath| {
            (z.second_of_day, z.nano) = (0, 0);
            z.resolve(zone);
        };
        match unit {
            'y' => {
                if round {
                    // withDayOfYear(1)
                    z.day = crate::java_time::epoch_day(Date::of_epoch_day(z.day).year, 1, 1);
                    z.resolve(zone);
                    midnight(&mut z);
                    if round_up {
                        z.day = plus_months(z.day, 12)?;
                        z.resolve(zone);
                    }
                } else {
                    z.day = plus_months(z.day, n.checked_mul(12).ok_or_else(beyond)?)?;
                    z.resolve(zone);
                }
            }
            'M' => {
                if round {
                    // withDayOfMonth(1)
                    let d = Date::of_epoch_day(z.day);
                    z.day = crate::java_time::epoch_day(d.year, d.month, 1);
                    z.resolve(zone);
                    midnight(&mut z);
                    if round_up {
                        z.day = plus_months(z.day, 1)?;
                        z.resolve(zone);
                    }
                } else {
                    z.day = plus_months(z.day, n)?;
                    z.resolve(zone);
                }
            }
            'w' => {
                if round {
                    // TemporalAdjusters.previousOrSame(MONDAY)
                    z.day -= Date::of_epoch_day(z.day).day_of_week() - 1;
                    z.resolve(zone);
                    midnight(&mut z);
                    if round_up {
                        z.day += 7;
                        z.resolve(zone);
                    }
                } else {
                    z.day += n * 7;
                    z.resolve(zone);
                }
            }
            'd' => {
                if round {
                    midnight(&mut z);
                    if round_up {
                        z.day += 1;
                        z.resolve(zone);
                    }
                } else {
                    z.day += n;
                    z.resolve(zone);
                }
            }
            'h' | 'H' => {
                if round {
                    // withMinute(0), withSecond(0), withNano(0)
                    z.second_of_day -= z.second_of_day % 3_600 - z.second_of_day % 60;
                    z.resolve(zone);
                    z.second_of_day -= z.second_of_day % 60;
                    z.resolve(zone);
                    z.nano = 0;
                    z.resolve(zone);
                    if round_up {
                        z.plus_instant(zone, 3_600, 0);
                    }
                } else {
                    z.plus_instant(zone, n * 3_600, 0);
                }
            }
            'm' => {
                if round {
                    // withSecond(0), withNano(0)
                    z.second_of_day -= z.second_of_day % 60;
                    z.resolve(zone);
                    z.nano = 0;
                    z.resolve(zone);
                    if round_up {
                        z.plus_instant(zone, 60, 0);
                    }
                } else {
                    z.plus_instant(zone, n * 60, 0);
                }
            }
            's' => {
                if round {
                    z.nano = 0;
                    z.resolve(zone);
                    if round_up {
                        z.plus_instant(zone, 1, 0);
                    }
                } else {
                    z.plus_instant(zone, n, 0);
                }
            }
            _ => {
                return Err(parse_error(format!("unit [{unit}] not supported for date math [{quoted}]")));
            }
        }
        if round && round_up {
            // minus one millisecond: the largest inclusive value
            z.plus_instant(zone, 0, -1_000_000);
        }
        if !in_range(z.day) {
            return Err(beyond());
        }
    }
    Ok((z.local() - z.offset as i64, z.nano))
}

#[derive(Debug, Clone, PartialEq)]
pub enum DateMathError {
    /// ElasticsearchParseException (parse_exception): its reason and the
    /// exception it wraps
    Parse(String, Option<DateParseError>),
    /// the instant does not fit in a long (DateUtils.toLongMillis)
    Convert(DateParseError),
    Unsupported(String),
}

fn unsupported_input(input: &str, why: &str) -> DateParseError {
    DateParseError::Unsupported(format!("date [{}]: {why}", truncate_for_error(input)))
}

/// DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER: the default format with
/// Locale.ENGLISH.
pub fn default_formatter() -> &'static DateFormatter {
    static F: OnceLock<DateFormatter> = OnceLock::new();
    F.get_or_init(|| {
        DateFormatter::for_pattern_locale(DEFAULT_FORMAT, Locale::English).expect("the default date format")
    })
}

/// DateFieldMapper's EPOCH_MILLIS_FORMATTER, which range queries use when a
/// bound is a JSON number.
pub fn epoch_millis_formatter() -> &'static DateFormatter {
    static F: OnceLock<DateFormatter> = OnceLock::new();
    F.get_or_init(|| DateFormatter::for_pattern_locale("epoch_millis", Locale::English).expect("epoch_millis"))
}

/// RootObjectMapper.Defaults.DYNAMIC_DATE_TIME_FORMATTERS, in order: the
/// default formatter, then "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis"
/// with Locale.ROOT.
pub fn dynamic_formatters() -> &'static [DateFormatter; 2] {
    static F: OnceLock<[DateFormatter; 2]> = OnceLock::new();
    F.get_or_init(|| {
        [
            default_formatter().clone(),
            DateFormatter::for_pattern("yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis").expect("the dynamic date format"),
        ]
    })
}

/// The formatter of a mapped date field (its `format` and `locale`
/// parameters), interned so that mappings and the queries over them share
/// it by reference. Only mapping formats come here, so the set stays as
/// small as the distinct formats of the mappings seen.
pub fn mapped_formatter(format: &str, locale: Locale) -> Result<&'static DateFormatter, FormatError> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: OnceLock<Mutex<HashMap<(String, Locale), &'static DateFormatter>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (format.to_string(), locale);
    if let Some(f) = cache.lock().expect("the formatter cache").get(&key) {
        return Ok(f);
    }
    let built: &'static DateFormatter = Box::leak(Box::new(DateFormatter::for_pattern_locale(format, locale)?));
    Ok(*cache.lock().expect("the formatter cache").entry(key).or_insert(built))
}

/// DateFormatters.from(accessor, locale, zone): the date-time a parse
/// read, in its own zone, else in `zone` (a local date-time in a region
/// resolved by its rules).
fn zoned_in(a: &Accessor, locale: Locale, zone: TimeZone) -> Result<Zoned, DateParseError> {
    match zone {
        TimeZone::Fixed(offset) => date_formatters::from(a, locale, &Zone::offset(offset)),
        TimeZone::Region(_) => {
            let own = a.zone().map_err(|m| DateParseError::DateTime(m, None))?.is_some() || a.instant().is_some();
            let utc = date_formatters::from(a, locale, &Zone::offset(0))?;
            if own {
                return Ok(utc);
            }
            let (local, offset) = zone.resolve_local(utc.epoch_second(), Some(0));
            let (day, second) = (local.div_euclid(86_400), local.rem_euclid(86_400));
            let time = Time { hour: (second / 3600) as u32, minute: (second / 60 % 60) as u32, second: (second % 60) as u32, ..utc.time };
            let id = zone.region_id().map(str::to_string);
            Ok(Zoned { date: Date::of_epoch_day(day), time, zone: Zone { id, offset } })
        }
    }
}

/// DateFormatters.from(accessor, locale, zone) then withZoneSameInstant:
/// the instant of what a parse read (epoch second, nano-of-second).
pub fn instant_in(a: &Accessor, locale: Locale, zone: TimeZone) -> Result<(i64, i64), DateParseError> {
    zoned_in(a, locale, zone).map(|z| (z.epoch_second(), z.time.nano as i64))
}

/// LocaleUtils.parse for the locales this port has the texts and week
/// data of: "" and "root" are Locale.ROOT, "en", "fr" and "de" the
/// languages without a country.
pub fn parse_locale(s: &str) -> Option<Locale> {
    match s {
        "" => Some(Locale::Root),
        _ if s.eq_ignore_ascii_case("root") => Some(Locale::Root),
        // Locale.of lowercases the language
        _ if s.eq_ignore_ascii_case("en") => Some(Locale::English),
        _ if s.eq_ignore_ascii_case("fr") => Some(Locale::French),
        _ if s.eq_ignore_ascii_case("de") => Some(Locale::German),
        // language-country, either separator (Locale.of: the language
        // lowercased, the country uppercased)
        _ => {
            let sep = s.chars().find(|c| *c == '-' || *c == '_')?;
            let (language, country) = s.split_once(sep)?;
            (language.eq_ignore_ascii_case("en") && country.eq_ignore_ascii_case("us")).then_some(Locale::EnglishUs)
        }
    }
}

/// Locale.toString.
pub fn locale_string(l: Locale) -> &'static str {
    match l {
        Locale::Root => "",
        Locale::English => "en",
        Locale::EnglishUs => "en_US",
        Locale::French => "fr",
        Locale::German => "de",
    }
}

#[cfg(test)]
mod tests {

    /// A local date in a region resolves through its gaps and overlaps
    /// (withZoneSameLocal from UTC), and date math moves the local
    /// date-time for days and the instant for hours (checked against an
    /// Elasticsearch 9.6.0 node's range queries).
    #[test]
    fn dates_parse_and_move_in_region_zones() {
        let f = DateFormatter::for_pattern("strict_date_optional_time||epoch_millis").unwrap();
        let berlin = TimeZone::of("Europe/Berlin").unwrap();
        let london = TimeZone::of("Europe/London").unwrap();
        let at = |text: &str, round_up: bool, zone: TimeZone| {
            f.parse_date_math_now_in(text, Now::Indexing, round_up, Resolution::Milliseconds, zone).unwrap()
        };
        let utc = |text: &str| f.parse_date_math(text, false, Resolution::Milliseconds).unwrap();
        assert_eq!(at("2026-03-29", false, berlin), utc("2026-03-28T23:00:00Z"));
        // the day the clocks go forward ends at 22:00Z
        assert_eq!(at("2026-03-29||/d", true, berlin), utc("2026-03-29T21:59:59.999Z"));
        // 02:30 does not exist that day: 03:30 at +02:00
        assert_eq!(at("2026-03-29T02:30:00", false, berlin), utc("2026-03-29T01:30:00Z"));
        // 02:30 occurs twice on 2026-10-25: the earlier, then one hour on
        assert_eq!(at("2026-10-25T02:30:00", false, berlin), utc("2026-10-25T00:30:00Z"));
        assert_eq!(at("2026-10-25T02:30:00||+1h", false, berlin), utc("2026-10-25T01:30:00Z"));
        // where +00:00 is one of the two offsets it is kept
        assert_eq!(at("2026-10-25T01:30:00", false, london), utc("2026-10-25T01:30:00Z"));
        // an offset of its own, or an epoch, is not moved by the zone
        assert_eq!(at("2026-10-25T00:30:00Z", false, berlin), utc("2026-10-25T00:30:00Z"));
        assert_eq!(at("1774740600000", false, berlin), 1_774_740_600_000);
    }

    /// JavaDateMathParserTests (testBasicMath, testMultipleAdjustments,
    /// testRounding at UTC and fixed offsets, testIllegalMathFormat)
    #[test]
    fn date_math_applies_its_operations() {
        let f = DateFormatter::for_pattern("strict_date_optional_time||epoch_millis").unwrap();
        let at = |text: &str, round_up: bool, offset: i32| {
            f.parse_date_math_now(text, Now::Indexing, round_up, Resolution::Milliseconds, offset).unwrap()
        };
        let millis = |text: &str| f.parse_date_math(text, false, Resolution::Milliseconds).unwrap();
        for (math, expected) in [
            ("2014-11-18||+y", "2015-11-18"),
            ("2014-11-18||-2y", "2012-11-18"),
            ("2014-11-18||+3M", "2015-02-18"),
            ("2014-11-18||-M", "2014-10-18"),
            ("2014-11-18||+1w", "2014-11-25"),
            ("2014-11-18||-3w", "2014-10-28"),
            ("2014-11-18||+22d", "2014-12-10"),
            ("2014-11-18||-423d", "2013-09-21"),
            ("2014-11-18T14:27:32||+60s", "2014-11-18T14:28:32"),
            ("2014-11-18T14:27:32||-3600s", "2014-11-18T13:27:32"),
            ("2014-11-18||+1M-1M", "2014-11-18"),
            ("2014-11-18||+1M-1m", "2014-12-17T23:59"),
            ("2014-11-18||-1m+1M", "2014-12-17T23:59"),
            ("2014-11-18||+1M/M", "2014-12-01"),
            ("2014-11-18||+1M/M+1h", "2014-12-01T01"),
            ("2014-01-31||+1M", "2014-02-28"),
            ("2016-02-29||+1y", "2017-02-28"),
        ] {
            assert_eq!(at(math, false, 0), millis(expected), "{math}");
        }
        for (math, down, up) in [
            ("2014-11-18||/y", "2014-01-01", "2014-12-31T23:59:59.999"),
            ("2014-11-18||/M", "2014-11-01", "2014-11-30T23:59:59.999"),
            ("2014-11-18||/w", "2014-11-17", "2014-11-23T23:59:59.999"),
            ("2014-11-18||/d", "2014-11-18", "2014-11-18T23:59:59.999"),
            ("2014-11-18T14:27:32||/m", "2014-11-18T14:27", "2014-11-18T14:27:59.999"),
            ("2014-11-18T14:27:32||/s", "2014-11-18T14:27:32", "2014-11-18T14:27:32.999"),
        ] {
            assert_eq!(at(math, false, 0), millis(down), "{math}");
            assert_eq!(at(math, true, 0), millis(up), "{math}");
        }
        // the rounding happens at the parser's offset
        assert_eq!(at("2014-11-18||/w", false, 3_600), millis("2014-11-16T23:00:00.000Z"));
        assert_eq!(at("2014-11-18||/w", false, -3_600), millis("2014-11-17T01:00:00.000Z"));
        let fail = |text: &str| match f.parse_date_math_now(text, Now::Indexing, false, Resolution::Milliseconds, 0) {
            Err(DateMathError::Parse(m, _)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(fail("2014-11-18||*5"), "operator not supported for date math [*5]");
        assert_eq!(fail("2014-11-18||/2m"), "rounding `/` can only be used on single unit types [/2m]");
        assert_eq!(fail("2014-11-18||+2a"), "unit [a] not supported for date math [+2a]");
        assert_eq!(fail("2014-11-18||+12"), "truncated date math [+12]");
        assert_eq!(fail("2014-11-18||-"), "truncated date math [-]");
        assert_eq!(fail("2014-11-18||+99999999999d"), "invalid number in date math [+99999999999d]");
        assert_eq!(fail("now+1d"), "could not read the current timestamp");
    }
    use super::*;

    fn f(p: &str) -> DateFormatter {
        DateFormatter::for_pattern(p).unwrap()
    }

    #[test]
    fn nanosecond_resolution_bounds_and_conversions() {
        let n = Resolution::Nanoseconds;
        let d = n.default_formatter();
        assert_eq!(d.pattern(), DEFAULT_NANOS_FORMAT);
        assert_eq!(d.parse_field("2018-10-29T12:12:12.123456789Z", n).unwrap(), 1_540_815_132_123_456_789);
        assert_eq!(d.parse_field("1540815132123.456789", n).unwrap(), 1_540_815_132_123_456_789);
        assert_eq!(d.parse_field("2262-04-11T23:47:16.854775807Z", n).unwrap(), i64::MAX);
        let msg = |r: Result<i64, DateParseError>| match r {
            Err(DateParseError::IllegalArgument(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            msg(d.parse_field("1969-12-31T23:59:59.999999999Z", n)),
            "date[1969-12-31T23:59:59.999999999Z] is before the epoch in 1970 and cannot be stored in nanosecond resolution"
        );
        assert_eq!(
            msg(d.parse_field("2262-04-11T23:47:16.854775808Z", n)),
            "date[2262-04-11T23:47:16.854775808Z] is after 2262-04-11T23:47:16.854775807 and cannot be stored in nanosecond resolution"
        );
        // TimeUnit.toNanos saturates
        assert_eq!(n.of_epoch_millis(-5_000_000_000), -5_000_000_000_000_000);
        assert_eq!(n.of_epoch_millis(i64::MAX), i64::MAX);
        assert_eq!(Resolution::Milliseconds.of_epoch_millis(-5), -5);
        assert_eq!(n.to_instant(1_500_000_000).unwrap(), (1, 500_000_000));
        assert_eq!(Resolution::Milliseconds.to_instant(-1).unwrap(), (-1, 999_000_000));
        assert_eq!(
            n.to_instant(-1).unwrap_err(),
            "nanoseconds [-1] are before the epoch in 1970 and cannot be processed in nanosecond resolution"
        );
        assert_eq!(d.format_instant(1_540_815_132, 123_456_789).unwrap(), "2018-10-29T12:12:12.123456789Z");
        assert_eq!(default_formatter().format_instant(1_540_815_132, 123_456_789).unwrap(), "2018-10-29T12:12:12.123Z");
        assert_eq!(nanos_to_millis(1_540_815_132_123_456_789).unwrap(), 1_540_815_132_123);
        assert_eq!(
            nanos_to_millis(-1).unwrap_err(),
            "nanoseconds are [-1] are before the epoch in 1970 and cannot be converted to milliseconds"
        );
        assert_eq!(millis_to_nanos(9_223_372_036_854).unwrap(), 9_223_372_036_854_000_000);
        assert!(millis_to_nanos(9_223_372_036_855).unwrap_err().starts_with("milliSeconds [9223372036855] are after"));
        assert!(millis_to_nanos(-1).unwrap_err().starts_with("milliSeconds [-1] are before the epoch"));
        // date math bounds round up within the nanosecond
        assert_eq!(d.parse_date_math("2018-10-29", true, n).unwrap(), 1_540_857_599_999_999_999);
        assert!(matches!(d.parse_date_math("1960-01-01", false, n), Err(DateMathError::Convert(_))));
    }

    fn millis(p: &str, text: &str) -> Result<i64, DateParseError> {
        f(p).parse_field_millis(text)
    }

    #[test]
    fn default_format() {
        let d = default_formatter();
        let day = 1_797_033_600_000; // 2026-12-12
        assert_eq!(d.parse_millis("2026-12-12").unwrap(), day);
        assert_eq!(d.parse_date_math_millis("2026-12-12", true).unwrap(), day + 86_400_000 - 1);
        // month: round-up stays on the first day
        let dec1 = d.parse_millis("2026-12-01").unwrap();
        assert_eq!(d.parse_date_math_millis("2026-12", true).unwrap(), dec1 + 86_400_000 - 1);
        assert_eq!(d.parse_date_math_millis("2026-12-12T10", true).unwrap(), day + 11 * 3_600_000 - 1);
        assert_eq!(d.parse_date_math_millis("2026-12-12T00:00:00Z", true).unwrap(), day + 999);
        assert_eq!(d.parse_millis("2026-12-12T02:00:00+02:00").unwrap(), day);
        assert_eq!(d.parse_millis("1970").unwrap(), 0);
        assert_eq!(d.parse_millis("1797033600000").unwrap(), day);
        assert_eq!(d.parse_millis("2020-01-01T10:00:00UTC").unwrap(), 1_577_872_800_000);
        assert_eq!(d.parse_millis("2020-01-01T10:00:00GMT+01:00").unwrap(), 1_577_869_200_000);
        // values a live 9.6.0 node gives
        assert_eq!(d.parse_millis("-123.5").unwrap(), -124);
        assert_eq!(d.parse_millis("-0.5").unwrap(), -1);
        assert_eq!(d.parse_millis("123.").unwrap(), 123);
        assert_eq!(
            d.parse_millis("2020-02-30").unwrap_err(),
            DateParseError::DateTime("Invalid date 'FEBRUARY 30'".into(), None)
        );
        assert_eq!(
            d.parse_millis("2020-00").unwrap_err(),
            DateParseError::DateTime("Invalid value for MonthOfYear (valid values 1 - 12): 0".into(), None)
        );
        for bad in ["2020-13", "2020-01-01T24:00", "+2020-01-01", "2020-01-01T10:00:00foo", "9999999999999999999", "2020-1-1"] {
            assert_eq!(
                d.parse_millis(bad).unwrap_err().chain(),
                vec![
                    (
                        "illegal_argument_exception",
                        format!("failed to parse date field [{bad}] with format [strict_date_optional_time||epoch_millis]")
                    ),
                    ("date_time_parse_exception", "Failed to parse with all enclosed parsers".into()),
                ],
                "{bad}"
            );
        }
        assert_eq!(d.parse_millis("").unwrap_err(), DateParseError::IllegalArgument("cannot parse empty datetime".into()));
        assert!(matches!(d.parse_millis("2020-01-01T10:00:00Europe/Paris"), Err(DateParseError::Unsupported(_))));
    }

    #[test]
    fn single_parser_messages() {
        let e = millis("yyyy-MM-dd", "2020-1-1").unwrap_err();
        assert_eq!(
            e.chain(),
            vec![
                ("illegal_argument_exception", "failed to parse date field [2020-1-1] with format [yyyy-MM-dd]".into()),
                ("date_time_parse_exception", "Could not fully parse datetime".into()),
            ]
        );
        assert_eq!(millis("yyyy", "2020").unwrap(), 1_577_836_800_000);
        assert_eq!(
            millis("yyyy", "0000").unwrap_err().chain(),
            vec![
                ("illegal_argument_exception", "failed to parse date field [0000] with format [yyyy]".into()),
                (
                    "date_time_parse_exception",
                    "Text '0000' could not be parsed: Invalid value for YearOfEra (valid values 1 - 999999999/1000000000): 0".into()
                ),
                ("date_time_exception", "Invalid value for YearOfEra (valid values 1 - 999999999/1000000000): 0".into()),
            ]
        );
        assert_eq!(
            millis("hh:mm", "10:30").unwrap_err(),
            DateParseError::IllegalArgument(
                "temporal accessor [{HourOfAmPm=10, MinuteOfHour=30},ISO] cannot be converted to zoned date time".into()
            )
        );
        assert_eq!(
            millis("yyyy/MM/dd", "2020/13/01").unwrap_err(),
            DateParseError::DateTime("Invalid value for MonthOfYear (valid values 1 - 12): 13".into(), None)
        );
    }

    #[test]
    fn week_based_dates() {
        // both locales count weeks from Sunday, the first week holding Jan 1st
        let root = DateFormatter::for_pattern_locale("YYYY-ww", Locale::Root).unwrap();
        let en = DateFormatter::for_pattern_locale("YYYY-ww", Locale::English).unwrap();
        for f in [&root, &en] {
            assert_eq!(f.parse_field_millis("2021-01").unwrap(), 1_609_027_200_000);
            assert_eq!(f.parse_field_millis("2020-53").unwrap(), 1_609_027_200_000);
        }
    }

    #[test]
    fn epoch_formats() {
        let s = f("epoch_second");
        assert_eq!(s.parse_field_millis("-1.").unwrap(), -1_000);
        assert_eq!(s.parse_field_millis("1.5").unwrap(), 1_500);
        assert_eq!(s.parse_field_millis("-1.5").unwrap(), -1_500);
        for bad in ["-1.0", "1.0000000001", "+5", "1e3"] {
            assert!(matches!(s.parse_field_millis(bad), Err(DateParseError::Parse { .. })), "{bad}");
        }
        assert_eq!(s.parse_date_math_millis("1", true).unwrap(), 1_999);
        assert_eq!(s.parse_date_math_millis("-1", true).unwrap(), -1);
        assert_eq!(
            s.parse_field_millis("31556889864403200").unwrap_err(),
            DateParseError::DateTime(
                "Unable to obtain Instant from TemporalAccessor: {NanoOfSecond=0, InstantSeconds=31556889864403200, MicroOfSecond=0, MilliOfSecond=0},ISO of type java.time.format.Parsed".into(),
                Some("Instant exceeds minimum or maximum instant".into())
            )
        );
        assert_eq!(
            s.parse_field_millis("31556889864403199").unwrap_err(),
            DateParseError::DateTime("Invalid value for EpochDay (valid values -365243219162 - 365241780471): 365241780837".into(), None)
        );
        let m = f("epoch_millis");
        assert_eq!(m.parse_field_millis("9223372036854775807").unwrap(), i64::MAX);
        assert_eq!(m.parse_field_millis("-9223372036854775807").unwrap(), -i64::MAX);
        assert!(m.parse_field_millis("-9223372036854775808").is_err());
        assert!(m.parse_field_millis("1.1234567").is_err());
        assert_eq!(m.parse_date_math_millis("-5", true).unwrap(), -5);
        // printing
        assert_eq!(m.format_millis(-1).unwrap(), "-1");
        assert_eq!(s.format_millis(-1).unwrap(), "-0.001");
        assert_eq!(s.format_millis(1_583_392_089_123).unwrap(), "1583392089.123");
        assert_eq!(s.format_millis(-62_167_219_200_000).unwrap(), "-62167219200");
    }

    #[test]
    fn year_beyond_a_long() {
        assert_eq!(
            millis("uuuuuuuuuu", "0999999999").unwrap_err().chain(),
            vec![
                (
                    "illegal_argument_exception",
                    "date[+999999999-01-01T00:00:00Z] is too far in the future to be represented in a long milliseconds variable"
                        .into()
                ),
                ("arithmetic_exception", "long overflow".into()),
            ]
        );
        assert_eq!(
            millis("uuuuuuuuuu", "1000000000").unwrap_err(),
            DateParseError::DateTime("Invalid value for Year (valid values -999999999 - 999999999): 1000000000".into(), None)
        );
    }

    #[test]
    fn round_up_resolves_smart() {
        let s = f("yyyy/MM/dd");
        let feb29 = s.parse_field_millis("2020/02/29").unwrap();
        assert_eq!(s.parse_date_math_millis("2020/02/30", true).unwrap(), feb29 + 86_400_000 - 1);
        let e = s.parse_date_math_millis("2020/02/30", false).unwrap_err();
        assert_eq!(
            e,
            DateMathError::Parse(
                "failed to parse date field [2020/02/30] with format [yyyy/MM/dd]: [Invalid date 'FEBRUARY 30']".into(),
                Some(DateParseError::DateTime("Invalid date 'FEBRUARY 30'".into(), None))
            )
        );
        assert_eq!(f("hh").parse_date_math_millis("11", true).unwrap(), 86_400_000 - 1);
    }

    #[test]
    fn format_patterns() {
        assert_eq!(DateFormatter::for_pattern("").unwrap_err(), FormatError::Invalid("No date pattern provided".into(), None));
        assert_eq!(
            DateFormatter::for_pattern("yyyy||").unwrap_err(),
            FormatError::Invalid("Cannot have empty element in multi date format pattern: yyyy||".into(), None)
        );
        assert_eq!(
            DateFormatter::for_pattern("yyyy-MM-ddd").unwrap_err(),
            FormatError::Invalid(
                "Invalid format: [yyyy-MM-ddd]: Too many pattern letters: d".into(),
                Some("Too many pattern letters: d".into())
            )
        );
        assert_eq!(
            DateFormatter::for_pattern("date_tim").unwrap_err(),
            FormatError::Invalid(
                "Invalid format: [date_tim]: Unknown pattern letter: t".into(),
                Some("Unknown pattern letter: t".into())
            )
        );
        assert_eq!(f("8yyyy").pattern(), "yyyy");
        assert_eq!(f(" yyyy-MM ").pattern(), "yyyy-MM");
        assert_eq!(f("yyyy||epoch_millis").pattern(), "yyyy||epoch_millis");
    }
}
