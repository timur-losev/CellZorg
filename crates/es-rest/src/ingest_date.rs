// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/:
//   DateFormat.java, DateProcessor.java, DateIndexNameProcessor.java
//
// The date processor, which reads a field with the first of its formats
// that parses it and writes the date in its output format, and the
// date_index_name processor, which sends the document to an index named
// by date math over the date it reads.
//
// JVM artifact: DateProcessor.Cache keeps the parsing functions of each
// (format, zone, locale) as soft references against rebuilding them; the
// functions are cheap here and are built where they are used.

use es_data::date::{instant_in, parse_locale, Accessor, DateFormatter, DateParseError, FormatError};
use es_data::java_fmt::java_parse_double;
use es_data::java_time::{offset_id, zone_id_of, Field, Locale, TimeZone, WeekDef};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{class_of, configuration_exception, java_to_string, read_optional_string, read_string, ConfigMap};
use crate::ingest_doc::{compile_template, string_node, IngestDoc, MediaType, Template};
use crate::ingest_pipeline::Kind;

fn illegal(msg: String) -> EsException {
    EsException::illegal_argument(msg)
}

fn npe() -> EsException {
    EsException { status: 500, null_reason: true, ..EsException::java("null_pointer_exception", "") }
}

/// A date-time as the formats leave it: its instant and its zone.
#[derive(Clone, Copy)]
struct ZonedInstant {
    second: i64,
    nano: i64,
    zone: TimeZone,
}

/// DateFormat.fromString
#[derive(Debug, Clone)]
enum DateFormat {
    Iso8601,
    Unix,
    UnixMs,
    Tai64n,
    Java(String),
}

impl DateFormat {
    fn from_string(format: &str) -> DateFormat {
        match format {
            "ISO8601" => DateFormat::Iso8601,
            "UNIX" => DateFormat::Unix,
            "UNIX_MS" => DateFormat::UnixMs,
            "TAI64N" => DateFormat::Tai64n,
            other => DateFormat::Java(other.to_string()),
        }
    }
}

/// DateFormatter.forPattern's failure as the exception it throws.
fn format_error(e: FormatError) -> EsException {
    match e {
        FormatError::Invalid(message, cause) => {
            let e = illegal(message);
            match cause {
                Some(c) => e.with_cause(EsException::illegal_argument(c)),
                None => e,
            }
        }
        FormatError::Unsupported(m) => EsException::not_supported(m),
    }
}

/// A conversion's failure (DateFormatters.from) as the exception chain it
/// is.
fn parse_error(e: DateParseError) -> EsException {
    if let DateParseError::Unsupported(m) = e {
        return EsException::not_supported(m);
    }
    let chain = e.chain();
    let mut out: Option<EsException> = None;
    for (kind, reason) in chain.into_iter().rev() {
        let mut next = EsException::java(kind, reason);
        if let Some(cause) = out.take() {
            next = next.with_cause(cause);
        }
        out = Some(next);
    }
    out.unwrap_or_else(|| EsException::internal("an empty date failure".to_string()))
}

/// StacklessDateTimeException
fn failed_to_parse(input: &str, pattern: &str) -> EsException {
    EsException::java("date_time_exception", format!("failed to parse date field [{input}] with format [{pattern}]"))
}

/// Long.parseLong(s, radix): the NumberFormatException's message on
/// failure.
fn parse_long_radix(s: &str, radix: u32) -> Result<i64, EsException> {
    let fail = || {
        let suffix = if radix == 10 { String::new() } else { format!(" under radix {radix}") };
        EsException::java("number_format_exception", format!("For input string: \"{s}\"{suffix}"))
    };
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return Err(fail());
    }
    let mut value: i128 = 0;
    for c in digits.chars() {
        value = value * radix as i128 + c.to_digit(radix).ok_or_else(fail)? as i128;
        if value > i64::MAX as i128 + 1 {
            return Err(fail());
        }
    }
    let value = if negative { -value } else { value };
    i64::try_from(value).map_err(|_| fail())
}

/// String.substring(begin, end), over UTF-16 units
fn substring(s: &str, begin: usize, end: usize) -> Result<String, EsException> {
    let units: Vec<u16> = s.encode_utf16().collect();
    if end > units.len() || begin > end {
        return Err(EsException {
            status: 500,
            ..EsException::java("string_index_out_of_bounds_exception", format!("begin {begin}, end {end}, length {}", units.len()))
        });
    }
    Ok(String::from_utf16_lossy(&units[begin..end]))
}

/// WeekFields.ISO
const ISO_WEEK: WeekDef = WeekDef { first_day: 1, min_days: 4 };

impl DateFormat {
    /// The pattern a Java format's formatter is built from ("8" prefix
    /// dropped).
    fn java_formatter(format: &str, locale: Locale) -> Result<DateFormatter, EsException> {
        let format = format.strip_prefix('8').unwrap_or(format);
        Ok(DateFormatter::for_pattern(format).map_err(format_error)?.with_locale(locale))
    }

    /// getFunction(format, zone, locale).apply(date)
    fn parse(&self, date: Option<&str>, zone: TimeZone, locale: Locale) -> Result<ZonedInstant, EsException> {
        let at = |millis: i64| ZonedInstant { second: millis.div_euclid(1000), nano: millis.rem_euclid(1000) * 1_000_000, zone };
        match self {
            DateFormat::Iso8601 => {
                let date = date.ok_or_else(npe)?;
                let formatter = DateFormatter::for_pattern("iso8601").map_err(format_error)?;
                let accessor = try_parse(&formatter, date)?;
                let (second, nano) = instant_in(&accessor, Locale::Root, zone).map_err(parse_error)?;
                Ok(ZonedInstant { second, nano, zone })
            }
            DateFormat::Unix => {
                let date = date.ok_or_else(npe)?;
                let d = java_parse_double(date).map_err(|e| match e {
                    es_data::java_fmt::JavaNumberError::Format(m) => EsException::java("number_format_exception", m),
                    es_data::java_fmt::JavaNumberError::Unsupported(m) => EsException::not_supported(m),
                })?;
                // the (long) cast: saturating, NaN to 0
                Ok(at((d * 1000.0) as i64))
            }
            DateFormat::UnixMs => match date {
                None => Err(EsException::java("number_format_exception", "Cannot parse null string: null")),
                Some(date) => Ok(at(parse_long_radix(date, 10)?)),
            },
            DateFormat::Tai64n => {
                let date = date.ok_or_else(npe)?;
                let date = date.strip_prefix('@').unwrap_or(date);
                let base = parse_long_radix(&substring(date, 1, 16)?, 16)?;
                let rest = parse_long_radix(&substring(date, 16, 24)?, 16)?;
                Ok(at(base.wrapping_mul(1000).wrapping_sub(10000).wrapping_add(rest / 1_000_000)))
            }
            DateFormat::Java(format) => {
                let formatter = DateFormat::java_formatter(format, locale)?;
                let date = date.ok_or_else(npe)?;
                let accessor = try_parse(&formatter, date)?;
                if !has_year(&accessor, locale) {
                    return Ok(this_year(&accessor, zone));
                }
                let (second, nano) = instant_in(&accessor, locale, zone).map_err(parse_error)?;
                Ok(ZonedInstant { second, nano, zone })
            }
        }
    }
}

/// DateFormatter.tryParse, a failure the StacklessDateTimeException
fn try_parse(formatter: &DateFormatter, date: &str) -> Result<Accessor, EsException> {
    match formatter.parse(date) {
        Ok(a) => Ok(a),
        Err(DateParseError::Unsupported(m)) => Err(EsException::not_supported(m)),
        Err(_) => Err(failed_to_parse(date, formatter.pattern())),
    }
}

/// Whether the parsed fields hold a year (YEAR, YEAR_OF_ERA, a week-based
/// year of ISO or of the locale) or an instant.
fn has_year(accessor: &Accessor, locale: Locale) -> bool {
    match accessor {
        Accessor::Fast(_) | Accessor::Epoch { .. } => true,
        Accessor::Java { resolved, .. } => {
            resolved.date.is_some()
                || [Field::Year, Field::YearOfEra, Field::WeekBasedYear(ISO_WEEK), Field::WeekBasedYear(locale.week_def())]
                    .into_iter()
                    .any(|f| resolved.is_supported(f))
        }
    }
}

/// A date without a year: the start of this year (UTC) with the fields
/// parsed set on it in DateFormat's order (nano-of-second, the time of
/// day, day-of-month, month), then taken as a local date-time in the zone.
fn this_year(accessor: &Accessor, zone: TimeZone) -> ZonedInstant {
    use es_data::java_time::Date;
    let Accessor::Java { resolved, .. } = accessor else {
        unreachable!("only a java.time parse lacks a year")
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let year = Date::of_epoch_day(now.div_euclid(86_400)).year;
    let (mut month, mut day) = (1i64, 1i64);
    let (mut hour, mut minute, mut second, mut nano) = (0i64, 0i64, 0i64, 0i64);
    if let Some(t) = resolved.time {
        nano = t.nano as i64;
        hour = t.hour as i64;
        minute = t.minute as i64;
        second = t.second as i64;
    } else {
        if let Some(n) = resolved.get_long(Field::NanoOfSecond) {
            nano = n;
        }
        if let Some(h) = resolved.get_long(Field::HourOfDay) {
            hour = h;
        }
    }
    if let Some(d) = resolved.get_long(Field::DayOfMonth) {
        day = d;
    }
    if let Some(m) = resolved.get_long(Field::MonthOfYear) {
        month = m;
        // with(MONTH_OF_YEAR) keeps the day within the month
        while day > 28 && Date::of(year, month, day).is_err() {
            day -= 1;
        }
    }
    let date = Date::of(year, month, day).unwrap_or_else(|_| Date::of_epoch_day(0));
    let local = date.epoch_day() * 86_400 + hour * 3600 + minute * 60 + second;
    let (local, offset) = zone.resolve_local(local, None);
    ZonedInstant { second: local - offset as i64, nano, zone }
}

/// ZoneId.of(text), its DateTimeException as an exception.
fn zone_of(text: &str) -> Result<TimeZone, EsException> {
    TimeZone::of(text).ok_or_else(|| {
        if es_data::java_time::is_region_id(text) && !text.starts_with("SystemV/") {
            EsException { status: 500, ..EsException::java("zone_rules_exception", format!("Unknown time-zone ID: {text}")) }
        } else {
            EsException::not_supported(format!("the time zone [{text}] is not supported yet"))
        }
    })
}

/// LocaleUtils.parse, for the locales this node has the data of.
fn locale_of(text: &str) -> Result<Locale, EsException> {
    parse_locale(text).ok_or_else(|| EsException::not_supported(format!("the locale [{text}] is not supported yet")))
}

/// The date formats tried in turn: the first failure, the others
/// suppressed by it (ExceptionsHelper.useOrSuppress), when none parses.
fn first_failure(failures: Vec<EsException>) -> Option<EsException> {
    EsException::first_suppressing_others(failures)
}

/// A field's value as the processors read it (Object.toString).
fn field_text(doc: &IngestDoc, field: &str) -> Result<Option<String>, EsException> {
    Ok(doc.get_field_value(field, false)?.map(|v| java_to_string(&v)))
}

/// ConfigurationUtils.readList of strings (an element of another type
/// fails where it is used as a string in Elasticsearch, a failure not
/// modelled here)
fn read_string_list(processor_type: &str, tag: Option<&str>, config: &mut ConfigMap, property: &str, required: bool) -> Result<Option<Vec<String>>, EsException> {
    match config.remove(property) {
        None | Some(JNode { val: JVal::Null, .. }) if required => {
            Err(configuration_exception(Some(processor_type), tag, Some(property), "required property is missing"))
        }
        None | Some(JNode { val: JVal::Null, .. }) => Ok(None),
        Some(JNode { val: JVal::Arr(items), .. }) => items
            .iter()
            .map(|i| match &i.val {
                JVal::Str(s) => Ok(s.clone()),
                _ => Err(EsException::not_supported(format!("a [{property}] list holding a value other than a string is not supported yet"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(other) => Err(configuration_exception(
            Some(processor_type),
            tag,
            Some(property),
            &format!("property isn't a list, but of type [{}]", class_of(other)),
        )),
    }
}

// ------------------------------------------------------------ date

#[derive(Debug)]
pub(crate) struct DateProcessor {
    timezone: Option<Template>,
    locale: Option<Template>,
    field: String,
    target_field: String,
    formats: Vec<String>,
    output: DateFormatter,
}

/// DateProcessor.Factory.create
pub(crate) fn create_date(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "date";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_optional_string(Some(TYPE), tag, config, "target_field")?.unwrap_or_else(|| "@timestamp".to_string());
    let timezone = match read_optional_string(Some(TYPE), tag, config, "timezone")? {
        Some(t) => Some(compile_template(TYPE, tag, "timezone", &t, MediaType::Json)?),
        None => None,
    };
    let locale = match read_optional_string(Some(TYPE), tag, config, "locale")? {
        Some(l) => Some(compile_template(TYPE, tag, "locale", &l, MediaType::Json)?),
        None => None,
    };
    let formats = read_string_list(TYPE, tag, config, "formats", true)?.unwrap_or_default();
    let output_format =
        read_optional_string(Some(TYPE), tag, config, "output_format")?.unwrap_or_else(|| "yyyy-MM-dd'T'HH:mm:ss.SSSXXX".to_string());
    let output = DateFormatter::for_pattern(&output_format)
        .map_err(|e| illegal(format!("invalid output format [{output_format}]")).with_cause(format_error(e)))?;
    Ok(Kind::Date(Box::new(DateKind::Date(DateProcessor { timezone, locale, field, target_field, formats, output }))))
}

impl DateProcessor {
    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let value = field_text(doc, &self.field)?;
        let shown = value.clone().unwrap_or_else(|| "null".to_string());
        let unable = || illegal(format!("unable to parse date [{shown}]"));
        // getTimezone and getLocale, their failures wrapped
        let zone = match &self.timezone {
            None => TimeZone::UTC,
            Some(t) => zone_of(&doc.render(t)?).map_err(|e| if e.error_type == "feature_not_supported" { e } else { unable().with_cause(e) })?,
        };
        let locale = match &self.locale {
            None => Locale::English,
            Some(t) => locale_of(&doc.render(t)?)?,
        };
        let mut failures = Vec::new();
        let mut parsed = None;
        for format in &self.formats {
            match DateFormat::from_string(format).parse(value.as_deref(), zone, locale) {
                Ok(z) => {
                    parsed = Some(z);
                    break;
                }
                Err(e) if e.error_type == "feature_not_supported" => return Err(e),
                Err(e) => failures.push(e),
            }
        }
        let Some(z) = parsed else {
            let e = unable();
            return Err(match first_failure(failures) {
                Some(cause) => e.with_cause(cause),
                None => e,
            });
        };
        let text = self
            .output
            .format_zoned(z.second, z.nano, z.zone.offset_at_second(z.second), z.zone.region_id())
            .map_err(|m| EsException::java("date_time_exception", m))?;
        doc.set_field_value(&self.target_field, string_node(&text))
    }
}

// ------------------------------------------------------------ date_index_name

#[derive(Debug)]
pub(crate) struct DateIndexNameProcessor {
    field: String,
    formats: Vec<DateFormat>,
    timezone: TimeZone,
    /// the zone as the index name's date math names it
    zone_name: String,
    locale: Locale,
    prefix: Template,
    rounding: Template,
    index_name_format: Template,
}

/// ZoneId.getId of the zone a text names ("UTC" for ZoneOffset.UTC).
fn zone_name(text: &str, zone: TimeZone) -> String {
    match zone_id_of(text) {
        Ok(Some(z)) => match z.id {
            Some(id) => id,
            None if z.offset == 0 => "UTC".to_string(),
            None => offset_id(z.offset),
        },
        _ => zone.region_id().unwrap_or(text).to_string(),
    }
}

/// DateIndexNameProcessor.Factory.create
pub(crate) fn create_date_index_name(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "date_index_name";
    let locale_string = read_optional_string(Some(TYPE), tag, config, "locale")?;
    let timezone_string = read_optional_string(Some(TYPE), tag, config, "timezone")?;
    let (timezone, zone_name) = match &timezone_string {
        None => (TimeZone::UTC, "UTC".to_string()),
        Some(t) => {
            let zone = zone_of(t)?;
            (zone, zone_name(t, zone))
        }
    };
    // Locale.Builder.setLanguageTag
    let locale = match &locale_string {
        None => Locale::English,
        Some(tag_text) if tag_text.is_empty() => Locale::Root,
        Some(tag_text) => match parse_locale(tag_text) {
            Some(l) if !tag_text.eq_ignore_ascii_case("root") => l,
            _ if tag_text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !tag_text.contains('_') => {
                return Err(EsException::not_supported(format!("the locale [{tag_text}] is not supported yet")))
            }
            _ => return Err(illegal(format!("Invalid language tag specified: {tag_text}"))),
        },
    };
    let format_strings =
        read_string_list(TYPE, tag, config, "date_formats", false)?.unwrap_or_else(|| vec!["yyyy-MM-dd'T'HH:mm:ss.SSSXX".to_string()]);
    let mut formats = Vec::with_capacity(format_strings.len());
    for format in &format_strings {
        let f = DateFormat::from_string(format);
        // getFunction builds a Java format's formatter at once
        if let DateFormat::Java(pattern) = &f {
            DateFormat::java_formatter(pattern, locale)?;
        }
        formats.push(f);
    }
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let prefix = read_optional_string(Some(TYPE), tag, config, "index_name_prefix")?.unwrap_or_default();
    let prefix = compile_template(TYPE, tag, "index_name_prefix", &prefix, MediaType::Json)?;
    let rounding = read_string(Some(TYPE), tag, config, "date_rounding")?;
    let rounding = compile_template(TYPE, tag, "date_rounding", &rounding, MediaType::Json)?;
    let index_name_format = read_optional_string(Some(TYPE), tag, config, "index_name_format")?.unwrap_or_else(|| "yyyy-MM-dd".to_string());
    let index_name_format = compile_template(TYPE, tag, "index_name_format", &index_name_format, MediaType::Json)?;
    Ok(Kind::Date(Box::new(DateKind::DateIndexName(DateIndexNameProcessor {
        field,
        formats,
        timezone,
        zone_name,
        locale,
        prefix,
        rounding,
        index_name_format,
    }))))
}

impl DateIndexNameProcessor {
    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let date = field_text(doc, &self.field)?;
        // every format is tried; the last that parses wins
        let mut parsed = None;
        let mut failures = Vec::new();
        for format in &self.formats {
            match format.parse(date.as_deref(), self.timezone, self.locale) {
                Ok(z) => parsed = Some(z),
                Err(e) if e.error_type == "feature_not_supported" => return Err(e),
                Err(e) => failures.push(e),
            }
        }
        let Some(z) = parsed else {
            let e = illegal(format!("unable to parse date [{}]", date.unwrap_or_else(|| "null".to_string())));
            return Err(match first_failure(failures) {
                Some(cause) => e.with_cause(cause),
                None => e,
            });
        };
        let prefix = doc.render(&self.prefix)?;
        let format = doc.render(&self.index_name_format)?;
        let rounding = doc.render(&self.rounding)?;
        let formatter = DateFormatter::for_pattern(&format).map_err(format_error)?;
        let date_text = formatter
            .format_zoned(z.second, z.nano, z.zone.offset_at_second(z.second), z.zone.region_id())
            .map_err(|m| EsException::java("date_time_exception", m))?;
        let name = format!("<{prefix}{{{date_text}||/{rounding}{{{format}|{}}}}}>", self.zone_name);
        doc.set_field_value("_index", string_node(&name))
    }
}

// ------------------------------------------------------------ the kinds

#[derive(Debug)]
pub(crate) enum DateKind {
    Date(DateProcessor),
    DateIndexName(DateIndexNameProcessor),
}

impl DateKind {
    pub(crate) fn processor_type(&self) -> &'static str {
        match self {
            DateKind::Date(_) => "date",
            DateKind::DateIndexName(_) => "date_index_name",
        }
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        match self {
            DateKind::Date(p) => p.execute(doc),
            DateKind::DateIndexName(p) => p.execute(doc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iso(format: &str, date: &str, zone: TimeZone) -> String {
        let z = DateFormat::from_string(format).parse(Some(date), zone, Locale::English).unwrap();
        let out = DateFormatter::for_pattern("yyyy-MM-dd'T'HH:mm:ss.SSSXXX").unwrap();
        out.format_zoned(z.second, z.nano, z.zone.offset_at_second(z.second), z.zone.region_id()).unwrap()
    }

    #[test]
    fn formats() {
        assert_eq!(iso("UNIX", "1", TimeZone::UTC), "1970-01-01T00:00:01.000Z");
        assert_eq!(iso("UNIX_MS", "1", TimeZone::UTC), "1970-01-01T00:00:00.001Z");
        assert_eq!(iso("TAI64N", "4000000050d506482dbdf024", TimeZone::UTC), "2012-12-22T01:00:46.767Z");
        assert_eq!(iso("ISO8601", "2018-02-05T13:44:56.657+0100", TimeZone::UTC), "2018-02-05T12:44:56.657Z");
        assert_eq!(iso("yyyy-MM-dd HH:mm:ss Z", "2017-04-04 13:43:09 +0200", TimeZone::UTC), "2017-04-04T11:43:09.000Z");
        assert_eq!(iso("ISO8601", "2010-06-01T00:00:00.000", TimeZone::Fixed(3600)), "2010-06-01T00:00:00.000+01:00");
        assert_eq!(iso("epoch_second", "1688548995.987654321", TimeZone::UTC), "2023-07-05T09:23:15.987Z");
    }

    #[test]
    fn failures() {
        let e = DateFormat::from_string("UNIX_MS").parse(Some("abc"), TimeZone::UTC, Locale::English).err().unwrap();
        assert_eq!(e.reason, "For input string: \"abc\"");
        let e = DateFormat::from_string("TAI64N").parse(Some("@40"), TimeZone::UTC, Locale::English).err().unwrap();
        assert_eq!(e.reason, "begin 1, end 16, length 2");
        let e = DateFormat::from_string("yyyy").parse(Some("x"), TimeZone::UTC, Locale::English).err().unwrap();
        assert_eq!(e.reason, "failed to parse date field [x] with format [yyyy]");
        assert_eq!(zone_name("+01:00", TimeZone::Fixed(3600)), "+01:00");
        assert_eq!(zone_name("Z", TimeZone::UTC), "UTC");
        assert_eq!(zone_name("UTC", TimeZone::UTC), "UTC");
    }
}
