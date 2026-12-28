// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.time.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.time.temporal.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.time.chrono.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.time.format.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.txt
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/api/Augmentation.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The java.time classes of the Painless whitelist that scripts here reach:
// ZonedDateTime (the values of date fields, ZonedDateTime.parse), Instant
// (ZonedDateTime.toInstant: its epoch values, comparisons), DayOfWeek
// and Month, and the constants of ChronoField, ChronoUnit, IsoFields,
// TextStyle and Locale. What each method does is what the Java SE API
// specification documents; the calendar and the zone rules are es-data's
// (java_time, tz). The augmentations are Augmentation.java's: getMillis and
// toEpochMilli, getDayOfWeekEnum, and the Joda-era getters that now throw.

use std::rc::Rc;
use std::sync::OnceLock;

use es_data::java_time::{
    check_valid, days_in_month, display_text, offset_id, Builder, Date, DateTimeValue, Field, Formatter, Locale as JLocale,
    ResolverStyle, SignStyle, TextStyle as JStyle, Time, TimeZone,
};

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT, STRING};
use crate::value::Value;

pub const ZONED: &str = "java.time.ZonedDateTime";
pub const INSTANT: &str = "java.time.Instant";
pub const DAY_OF_WEEK: &str = "java.time.DayOfWeek";
pub const MONTH: &str = "java.time.Month";
pub const CHRONO_FIELD: &str = "java.time.temporal.ChronoField";
pub const CHRONO_UNIT: &str = "java.time.temporal.ChronoUnit";
/// IsoFields' TemporalField constants are of its nested enum
pub const ISO_FIELD: &str = "java.time.temporal.IsoFields.Field";
pub const TEXT_STYLE: &str = "java.time.format.TextStyle";
pub const LOCALE: &str = "java.util.Locale";
pub const ZONE_ID: &str = "java.time.ZoneId";
/// the runtime classes of a ZoneId: an offset, or a region (an id with
/// its rules; java.time.ZoneRegion is no whitelisted class)
const ZONE_OFFSET: &str = "java.time.ZoneOffset";
const ZONE_REGION: &str = "java.time.ZoneRegion";
const ISO_FIELDS: &str = "java.time.temporal.IsoFields";
const CHRONO_ZONED: &str = "java.time.chrono.ChronoZonedDateTime";
const TEMPORAL: &str = "java.time.temporal.Temporal";
const TEMPORAL_ACCESSOR: &str = "java.time.temporal.TemporalAccessor";
const TEMPORAL_ADJUSTER: &str = "java.time.temporal.TemporalAdjuster";
const TEMPORAL_FIELD: &str = "java.time.temporal.TemporalField";
const TEMPORAL_UNIT: &str = "java.time.temporal.TemporalUnit";
const ENUM: &str = "java.lang.Enum";
const COMPARABLE: &str = "java.lang.Comparable";

/// A value of one of these classes, or a StringBuilder
/// (crate::string_builder), the other mutable object scripts make.
#[derive(Clone, Debug)]
pub enum Obj {
    Zoned(Rc<Zoned>),
    /// an Instant: seconds from the epoch and the nanosecond of the second
    Instant(i64, u32),
    /// a constant of its class: an enum's (ChronoField.YEAR, DayOfWeek.MONDAY)
    /// or Locale's (Locale.ENGLISH)
    Const(&'static str, &'static str),
    StringBuilder(Rc<std::cell::RefCell<crate::string_builder::Builder>>),
    /// an IPAddress (crate::net)
    Ip(Rc<es_data::inet::Addr>),
    /// a GeoPoint and a GeoBoundingBox (crate::geo)
    GeoPoint(Rc<crate::geo::Point>),
    GeoBox(Rc<crate::geo::BoundingBox>),
    /// a BytesRef and a ByteBuffer (crate::nio)
    BytesRef(Rc<crate::nio::BytesRef>),
    ByteBuffer(Rc<crate::nio::Buffer>),
    /// a write script's field, a nested document, and the Iterable of
    /// a field's documents (crate::write_field)
    WriteField(Rc<crate::write_field::WriteField>),
    NestedDocument(Rc<crate::write_field::NestedDocument>),
    NestedDocs(Rc<crate::write_field::Docs>),
    /// a java.util.Iterator (a list's, a single value's, an empty one)
    Iter(Rc<crate::iterator::Iter>),
    /// the stream API's objects (crate::stream)
    Stream(Rc<crate::stream::Object>),
    /// an exception a catch took (crate::exceptions)
    Exception(Rc<crate::exceptions::Thrown>),
    /// a java.util.regex Pattern and Matcher, and the Predicate
    /// Pattern.asPredicate makes (crate::regex)
    Pattern(cr_java_regex::Pattern),
    Matcher(Rc<std::cell::RefCell<crate::regex::MatcherObj>>),
    PatternPredicate(cr_java_regex::Pattern),
    /// a ZoneId: its rules, and its id when it is no ZoneOffset
    Zone(TimeZone, Option<Rc<str>>),
    /// a grok or dissect NamedGroupExtractor (crate::extractor)
    Extractor(crate::extractor::Extractor),
    /// the java.math values (crate::math)
    BigInteger(Rc<cr_java_math::BigInteger>),
    BigDecimal(Rc<cr_java_math::BigDecimal>),
    MathContext(cr_java_math::MathContext),
    RoundingMode(cr_java_math::RoundingMode),
}

/// Object.equals: a ZonedDateTime's by value, a StringBuilder's and an
/// IPAddress's identity
impl PartialEq for Obj {
    fn eq(&self, other: &Obj) -> bool {
        match (self, other) {
            (Obj::Zoned(a), Obj::Zoned(b)) => a == b,
            (Obj::Instant(a, x), Obj::Instant(b, y)) => a == b && x == y,
            (Obj::Const(a, x), Obj::Const(b, y)) => a == b && x == y,
            (Obj::StringBuilder(a), Obj::StringBuilder(b)) => Rc::ptr_eq(a, b),
            (Obj::Ip(a), Obj::Ip(b)) => Rc::ptr_eq(a, b),
            (Obj::GeoPoint(a), Obj::GeoPoint(b)) => a == b,
            (Obj::GeoBox(a), Obj::GeoBox(b)) => a == b,
            // BytesRef.equals: bytesEquals; ByteBuffer.equals: the
            // remaining bytes
            (Obj::BytesRef(a), Obj::BytesRef(b)) => crate::nio::bytes_ref_equals(a, b),
            (Obj::ByteBuffer(a), Obj::ByteBuffer(b)) => a.content_equals(b),
            (Obj::WriteField(a), Obj::WriteField(b)) => Rc::ptr_eq(a, b),
            (Obj::NestedDocument(a), Obj::NestedDocument(b)) => Rc::ptr_eq(a, b),
            (Obj::NestedDocs(a), Obj::NestedDocs(b)) => Rc::ptr_eq(a, b),
            (Obj::Iter(a), Obj::Iter(b)) => Rc::ptr_eq(a, b),
            // Optional.equals: by value; the others by identity
            (Obj::Stream(a), Obj::Stream(b)) => a.equals(b).unwrap_or_else(|| Rc::ptr_eq(a, b)),
            (Obj::Exception(a), Obj::Exception(b)) => Rc::ptr_eq(a, b),
            (Obj::Pattern(a), Obj::Pattern(b)) | (Obj::PatternPredicate(a), Obj::PatternPredicate(b)) => a.same(b),
            (Obj::Matcher(a), Obj::Matcher(b)) => Rc::ptr_eq(a, b),
            // ZoneRegion.equals: the ids; ZoneOffset.equals: the offsets
            (Obj::Zone(a, x), Obj::Zone(b, y)) => x == y && (x.is_some() || a == b),
            (Obj::Extractor(a), Obj::Extractor(b)) => a == b,
            // BigInteger.equals and MathContext.equals: by value;
            // BigDecimal.equals: the value and the scale; a RoundingMode
            // equals itself alone
            (Obj::BigInteger(a), Obj::BigInteger(b)) => a == b,
            (Obj::BigDecimal(a), Obj::BigDecimal(b)) => a == b,
            (Obj::MathContext(a), Obj::MathContext(b)) => a == b,
            (Obj::RoundingMode(a), Obj::RoundingMode(b)) => a == b,
            _ => false,
        }
    }
}

/// A ZonedDateTime: an instant, the offset its zone has there, and the
/// zone: the offset itself (a ZoneOffset), or an id with its rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Zoned {
    pub seconds: i64,
    pub nanos: u32,
    pub offset: i32,
    pub zone: TimeZone,
    /// the zone's id when the zone is no ZoneOffset
    pub zone_id: Option<Rc<str>>,
}

impl Zoned {
    /// ZonedDateTime.ofInstant(instant, ZoneOffset.UTC): how the doc
    /// values of a date field reach a script.
    pub fn utc(seconds: i64, nanos: u32) -> Zoned {
        Zoned { seconds, nanos, offset: 0, zone: TimeZone::UTC, zone_id: None }
    }

    /// The instant at UTC, in epoch milliseconds.
    pub fn utc_millis(millis: i64) -> Zoned {
        Zoned::utc(millis.div_euclid(1000), (millis.rem_euclid(1000) * 1_000_000) as u32)
    }

    /// The local date-time and offset.
    pub fn local(&self) -> DateTimeValue {
        DateTimeValue::of_epoch(self.seconds, self.nanos, self.offset)
    }

    /// The region id, for a printer that prints it.
    pub fn region(&self) -> Option<&'static str> {
        self.zone.region_id()
    }

    /// Augmentation.toEpochMilli: INSTANT_SECONDS * 1000 plus the
    /// milliseconds of the nano of second.
    pub fn epoch_milli(&self) -> i64 {
        self.seconds.wrapping_mul(1000).wrapping_add((self.nanos / 1_000_000) as i64)
    }

    /// ZonedDateTime.ofInstant at this zone.
    fn at_instant(&self, seconds: i64, nanos: u32) -> Zoned {
        Zoned { seconds, nanos, offset: self.zone.offset_at_second(seconds), ..self.clone() }
    }

    /// ZonedDateTime.ofLocal(local, zone, this offset): the date-based
    /// arithmetic's result (resolveLocal).
    fn at_local(&self, date: Date, time: Time) -> Result<Zoned, Cause> {
        check_valid(Field::Year, date.year).map_err(date_time)?;
        let local = date.epoch_day() * 86_400 + (time.hour * 3600 + time.minute * 60 + time.second) as i64;
        let (local, offset) = self.zone.resolve_local(local, Some(self.offset));
        Ok(Zoned { seconds: local - offset as i64, nanos: time.nano, offset, ..self.clone() })
    }

    /// ZonedDateTime.toString: the local date-time, the offset's id, and
    /// a zone that is no offset in brackets.
    pub fn to_java_string(&self) -> String {
        let dt = self.local();
        let mut s = format!("{}T{}{}", date_string(dt.date), time_string(dt.time), offset_id(self.offset));
        if let Some(id) = &self.zone_id {
            s.push('[');
            s.push_str(id);
            s.push(']');
        }
        s
    }
}

/// LocalDate.toString: four digits at least, a sign past 9999.
fn date_string(d: Date) -> String {
    let y = d.year;
    let year = if y.abs() < 1000 {
        if y < 0 {
            format!("-{:04}", -y)
        } else {
            format!("{y:04}")
        }
    } else if y > 9999 {
        format!("+{y}")
    } else {
        y.to_string()
    };
    format!("{year}-{:02}-{:02}", d.month, d.day)
}

/// LocalTime.toString: the shortest of HH:mm, HH:mm:ss, HH:mm:ss.SSS,
/// HH:mm:ss.SSSSSS and HH:mm:ss.SSSSSSSSS that holds the whole value.
fn time_string(t: Time) -> String {
    let mut s = format!("{:02}:{:02}", t.hour, t.minute);
    if t.second > 0 || t.nano > 0 {
        s.push_str(&format!(":{:02}", t.second));
        if t.nano > 0 {
            if t.nano % 1_000_000 == 0 {
                s.push_str(&format!(".{:03}", t.nano / 1_000_000));
            } else if t.nano % 1000 == 0 {
                s.push_str(&format!(".{:06}", t.nano / 1000));
            } else {
                s.push_str(&format!(".{:09}", t.nano));
            }
        }
    }
    s
}

const DAYS: [&str; 7] = ["MONDAY", "TUESDAY", "WEDNESDAY", "THURSDAY", "FRIDAY", "SATURDAY", "SUNDAY"];
const MONTHS: [&str; 12] =
    ["JANUARY", "FEBRUARY", "MARCH", "APRIL", "MAY", "JUNE", "JULY", "AUGUST", "SEPTEMBER", "OCTOBER", "NOVEMBER", "DECEMBER"];
/// ChronoField's constants in declaration order, with their toString
const CHRONO_FIELDS: [(&str, &str); 30] = [
    ("NANO_OF_SECOND", "NanoOfSecond"),
    ("NANO_OF_DAY", "NanoOfDay"),
    ("MICRO_OF_SECOND", "MicroOfSecond"),
    ("MICRO_OF_DAY", "MicroOfDay"),
    ("MILLI_OF_SECOND", "MilliOfSecond"),
    ("MILLI_OF_DAY", "MilliOfDay"),
    ("SECOND_OF_MINUTE", "SecondOfMinute"),
    ("SECOND_OF_DAY", "SecondOfDay"),
    ("MINUTE_OF_HOUR", "MinuteOfHour"),
    ("MINUTE_OF_DAY", "MinuteOfDay"),
    ("HOUR_OF_AMPM", "HourOfAmPm"),
    ("CLOCK_HOUR_OF_AMPM", "ClockHourOfAmPm"),
    ("HOUR_OF_DAY", "HourOfDay"),
    ("CLOCK_HOUR_OF_DAY", "ClockHourOfDay"),
    ("AMPM_OF_DAY", "AmPmOfDay"),
    ("DAY_OF_WEEK", "DayOfWeek"),
    ("ALIGNED_DAY_OF_WEEK_IN_MONTH", "AlignedDayOfWeekInMonth"),
    ("ALIGNED_DAY_OF_WEEK_IN_YEAR", "AlignedDayOfWeekInYear"),
    ("DAY_OF_MONTH", "DayOfMonth"),
    ("DAY_OF_YEAR", "DayOfYear"),
    ("EPOCH_DAY", "EpochDay"),
    ("ALIGNED_WEEK_OF_MONTH", "AlignedWeekOfMonth"),
    ("ALIGNED_WEEK_OF_YEAR", "AlignedWeekOfYear"),
    ("MONTH_OF_YEAR", "MonthOfYear"),
    ("PROLEPTIC_MONTH", "ProlepticMonth"),
    ("YEAR_OF_ERA", "YearOfEra"),
    ("YEAR", "Year"),
    ("ERA", "Era"),
    ("INSTANT_SECONDS", "InstantSeconds"),
    ("OFFSET_SECONDS", "OffsetSeconds"),
];
/// ChronoUnit's constants in declaration order, with their toString
const CHRONO_UNITS: [(&str, &str); 16] = [
    ("NANOS", "Nanos"),
    ("MICROS", "Micros"),
    ("MILLIS", "Millis"),
    ("SECONDS", "Seconds"),
    ("MINUTES", "Minutes"),
    ("HOURS", "Hours"),
    ("HALF_DAYS", "HalfDays"),
    ("DAYS", "Days"),
    ("WEEKS", "Weeks"),
    ("MONTHS", "Months"),
    ("YEARS", "Years"),
    ("DECADES", "Decades"),
    ("CENTURIES", "Centuries"),
    ("MILLENNIA", "Millennia"),
    ("ERAS", "Eras"),
    ("FOREVER", "Forever"),
];
/// IsoFields' TemporalField constants (the nested enum's order), with
/// their toString
const ISO_FIELD_NAMES: [(&str, &str); 4] = [
    ("DAY_OF_QUARTER", "DayOfQuarter"),
    ("QUARTER_OF_YEAR", "QuarterOfYear"),
    ("WEEK_OF_WEEK_BASED_YEAR", "WeekOfWeekBasedYear"),
    ("WEEK_BASED_YEAR", "WeekBasedYear"),
];
const TEXT_STYLES: [&str; 6] = ["FULL", "FULL_STANDALONE", "SHORT", "SHORT_STANDALONE", "NARROW", "NARROW_STANDALONE"];
/// The Locale constants of the whitelist and their toString
const LOCALES: [(&str, &str); 22] = [
    ("CANADA", "en_CA"),
    ("CANADA_FRENCH", "fr_CA"),
    ("CHINA", "zh_CN"),
    ("CHINESE", "zh"),
    ("ENGLISH", "en"),
    ("FRANCE", "fr_FR"),
    ("FRENCH", "fr"),
    ("GERMAN", "de"),
    ("GERMANY", "de_DE"),
    ("ITALIAN", "it"),
    ("ITALY", "it_IT"),
    ("JAPAN", "ja_JP"),
    ("JAPANESE", "ja"),
    ("KOREA", "ko_KR"),
    ("KOREAN", "ko"),
    ("PRC", "zh_CN"),
    ("ROOT", ""),
    ("SIMPLIFIED_CHINESE", "zh_CN"),
    ("TAIWAN", "zh_TW"),
    ("TRADITIONAL_CHINESE", "zh_TW"),
    ("UK", "en_GB"),
    ("US", "en_US"),
];

/// The Joda-era getters Augmentation keeps only to point at their
/// replacements: each throws an UnsupportedOperationException.
fn removed(name: &str) -> Option<&'static str> {
    Some(match name {
        "getCenturyOfEra" => "[getCenturyOfEra] is no longer available; use [get(ChronoField.YEAR_OF_ERA) / 100] instead",
        "getEra" => "[getEra] is no longer available; use [get(ChronoField.ERA)] instead",
        "getHourOfDay" => "[getHourOfDay] is no longer available; use [getHour()] instead",
        "getMillisOfDay" => "[getMillisOfDay] is no longer available; use [get(ChronoField.MILLI_OF_DAY)] instead",
        "getMillisOfSecond" => "[getMillisOfSecond] is no longer available; use [get(ChronoField.MILLI_OF_SECOND)] instead",
        "getMinuteOfDay" => "[getMinuteOfDay] is no longer available; use [get(ChronoField.MINUTE_OF_DAY)] instead",
        "getMinuteOfHour" => "[getMinuteOfHour] is no longer available; use [getMinute()] instead",
        "getMonthOfYear" => "[getMonthOfYear] is no longer available; use [getMonthValue()] instead",
        "getSecondOfDay" => "[getSecondOfDay] is no longer available; use [get(ChronoField.SECOND_OF_DAY)] instead",
        "getSecondOfMinute" => "[getSecondOfMinute] is no longer available; use [getSecond()] instead",
        "getWeekOfWeekyear" => "[getWeekOfWeekyear] is no longer available; use [get(IsoFields.WEEK_OF_WEEK_BASED_YEAR)] instead",
        "getWeekyear" => "[getWeekyear] is no longer available; use [get(IsoFields.WEEK_BASED_YEAR)] instead",
        "getYearOfCentury" => "[getYearOfCentury] is no longer available; use [get(ChronoField.YEAR_OF_ERA) % 100] instead",
        "getYearOfEra" => "[getYearOfEra] is no longer available; use [get(ChronoField.YEAR_OF_ERA)] instead",
        _ => return None,
    })
}

/// The simple names a script imports these classes by
pub fn resolve_class(name: &str) -> Option<&'static str> {
    Some(match name {
        "ZonedDateTime" | "java.time.ZonedDateTime" => ZONED,
        "Instant" | "java.time.Instant" => INSTANT,
        "DayOfWeek" | "java.time.DayOfWeek" => DAY_OF_WEEK,
        "Month" | "java.time.Month" => MONTH,
        "ChronoField" | "java.time.temporal.ChronoField" => CHRONO_FIELD,
        "ChronoUnit" | "java.time.temporal.ChronoUnit" => CHRONO_UNIT,
        "IsoFields" | "java.time.temporal.IsoFields" => ISO_FIELDS,
        "TextStyle" | "java.time.format.TextStyle" => TEXT_STYLE,
        "Locale" | "java.util.Locale" => LOCALE,
        "ChronoZonedDateTime" | "java.time.chrono.ChronoZonedDateTime" => CHRONO_ZONED,
        "Temporal" | "java.time.temporal.Temporal" => TEMPORAL,
        "TemporalAccessor" | "java.time.temporal.TemporalAccessor" => TEMPORAL_ACCESSOR,
        "TemporalAdjuster" | "java.time.temporal.TemporalAdjuster" => TEMPORAL_ADJUSTER,
        "TemporalField" | "java.time.temporal.TemporalField" => TEMPORAL_FIELD,
        "TemporalUnit" | "java.time.temporal.TemporalUnit" => TEMPORAL_UNIT,
        "Enum" | "java.lang.Enum" => ENUM,
        "ZoneId" | "java.time.ZoneId" => ZONE_ID,
        _ => return None,
    })
}

/// The supertypes of these classes, the class first
pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        ZONED => &[ZONED, CHRONO_ZONED, TEMPORAL, TEMPORAL_ACCESSOR, COMPARABLE, OBJECT],
        CHRONO_ZONED => &[CHRONO_ZONED, TEMPORAL, TEMPORAL_ACCESSOR, COMPARABLE, OBJECT],
        INSTANT => &[INSTANT, TEMPORAL, TEMPORAL_ACCESSOR, TEMPORAL_ADJUSTER, COMPARABLE, OBJECT],
        TEMPORAL => &[TEMPORAL, TEMPORAL_ACCESSOR, OBJECT],
        DAY_OF_WEEK => &[DAY_OF_WEEK, TEMPORAL_ACCESSOR, TEMPORAL_ADJUSTER, ENUM, COMPARABLE, OBJECT],
        MONTH => &[MONTH, TEMPORAL_ACCESSOR, TEMPORAL_ADJUSTER, ENUM, COMPARABLE, OBJECT],
        CHRONO_FIELD | ISO_FIELD => &[CHRONO_FIELD, TEMPORAL_FIELD, ENUM, COMPARABLE, OBJECT],
        CHRONO_UNIT => &[CHRONO_UNIT, TEMPORAL_UNIT, ENUM, COMPARABLE, OBJECT],
        TEXT_STYLE => &[TEXT_STYLE, ENUM, COMPARABLE, OBJECT],
        ENUM => &[ENUM, COMPARABLE, OBJECT],
        LOCALE => &[LOCALE, OBJECT],
        ZONE_ID => &[ZONE_ID, OBJECT],
        ZONE_OFFSET => &[ZONE_OFFSET, ZONE_ID, TEMPORAL_ACCESSOR, TEMPORAL_ADJUSTER, COMPARABLE, OBJECT],
        ZONE_REGION => &[ZONE_REGION, ZONE_ID, OBJECT],
        _ => return None,
    })
}

/// A constant of one of these classes, as its static field reads it
pub fn static_field(class: &str, name: &str) -> Option<(Ty, Value)> {
    let find = |names: &[&'static str]| names.iter().copied().find(|n| *n == name);
    let pair = |pairs: &[(&'static str, &'static str)]| pairs.iter().map(|(n, _)| *n).find(|n| *n == name);
    let (ty, class, name) = match class {
        CHRONO_FIELD => (CHRONO_FIELD, CHRONO_FIELD, pair(&CHRONO_FIELDS)?),
        CHRONO_UNIT => (CHRONO_UNIT, CHRONO_UNIT, pair(&CHRONO_UNITS)?),
        ISO_FIELDS => (TEMPORAL_FIELD, ISO_FIELD, pair(&ISO_FIELD_NAMES)?),
        DAY_OF_WEEK => (DAY_OF_WEEK, DAY_OF_WEEK, find(&DAYS)?),
        MONTH => (MONTH, MONTH, find(&MONTHS)?),
        TEXT_STYLE => (TEXT_STYLE, TEXT_STYLE, find(&TEXT_STYLES)?),
        LOCALE => (LOCALE, LOCALE, pair(&LOCALES)?),
        _ => return None,
    };
    Some((Ty::class(ty), konst(class, name)))
}

fn konst(class: &'static str, name: &'static str) -> Value {
    Value::Obj(Obj::Const(class, name))
}

fn int() -> Ty {
    Ty::Prim(Prim::Int)
}

fn long() -> Ty {
    Ty::Prim(Prim::Long)
}

fn boolean() -> Ty {
    Ty::Prim(Prim::Boolean)
}

fn class(c: &str) -> Ty {
    Ty::class(c)
}

/// A static method of these classes
pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    match (class, name, arity) {
        (ZONED, "parse", 1) => s(vec![self::class("java.lang.CharSequence")], self::class(ZONED)),
        (DAY_OF_WEEK, "of", 1) => s(vec![int()], self::class(DAY_OF_WEEK)),
        (MONTH, "of", 1) => s(vec![int()], self::class(MONTH)),
        (ZONED, "ofInstant", 2) => s(vec![self::class(INSTANT), self::class(ZONE_ID)], self::class(ZONED)),
        (INSTANT, "ofEpochMilli" | "ofEpochSecond", 1) => s(vec![long()], self::class(INSTANT)),
        (ZONE_ID, "of", 1) => s(vec![self::class(STRING)], self::class(ZONE_ID)),
        _ => None,
    }
}

/// An instance method these classes declare
pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    match (class, name, arity) {
        (
            ZONED,
            "getYear" | "getMonthValue" | "getDayOfMonth" | "getDayOfYear" | "getHour" | "getMinute" | "getSecond" | "getNano",
            0,
        ) => s(vec![], int()),
        (ZONED, n, 0) if removed(n).is_some() => s(vec![], int()),
        (ZONED, "getDayOfWeek" | "getDayOfWeekEnum", 0) => s(vec![], self::class(DAY_OF_WEEK)),
        (ZONED, "getMonth", 0) => s(vec![], self::class(MONTH)),
        (
            ZONED,
            "plusYears" | "plusMonths" | "plusWeeks" | "plusDays" | "plusHours" | "plusMinutes" | "plusSeconds" | "plusNanos"
            | "minusYears" | "minusMonths" | "minusWeeks" | "minusDays" | "minusHours" | "minusMinutes" | "minusSeconds"
            | "minusNanos",
            1,
        ) => s(vec![long()], self::class(ZONED)),
        (ZONED, "plus" | "minus", 2) => s(vec![long(), self::class(TEMPORAL_UNIT)], self::class(ZONED)),
        (
            ZONED,
            "withYear" | "withMonth" | "withDayOfMonth" | "withDayOfYear" | "withHour" | "withMinute" | "withSecond" | "withNano",
            1,
        ) => s(vec![int()], self::class(ZONED)),
        (ZONED, "truncatedTo", 1) => s(vec![self::class(TEMPORAL_UNIT)], self::class(ZONED)),
        (CHRONO_ZONED, "toEpochSecond", 0) => s(vec![], long()),
        (CHRONO_ZONED, "toInstant", 0) => s(vec![], self::class(INSTANT)),
        (INSTANT, "getEpochSecond", 0) => s(vec![], long()),
        (INSTANT, "getNano", 0) => s(vec![], int()),
        (INSTANT, "isAfter" | "isBefore", 1) => s(vec![self::class(INSTANT)], boolean()),
        (INSTANT, "compareTo", 1) => s(vec![self::class(INSTANT)], int()),
        (CHRONO_ZONED, "isBefore" | "isAfter" | "isEqual", 1) => s(vec![self::class(CHRONO_ZONED)], boolean()),
        (CHRONO_ZONED, "compareTo", 1) => s(vec![self::class(CHRONO_ZONED)], int()),
        (TEMPORAL_ACCESSOR, "get", 1) => s(vec![self::class(TEMPORAL_FIELD)], int()),
        (TEMPORAL_ACCESSOR, "getLong", 1) => s(vec![self::class(TEMPORAL_FIELD)], long()),
        (TEMPORAL_ACCESSOR, "isSupported", 1) => s(vec![self::class(TEMPORAL_FIELD)], boolean()),
        (TEMPORAL_ACCESSOR, "toEpochMilli" | "getMillis", 0) => s(vec![], long()),
        (DAY_OF_WEEK | MONTH, "getValue", 0) => s(vec![], int()),
        (DAY_OF_WEEK | MONTH, "getDisplayName", 2) => s(vec![self::class(TEXT_STYLE), self::class(LOCALE)], self::class(STRING)),
        (DAY_OF_WEEK | MONTH, "plus" | "minus", 1) => s(vec![long()], self::class(if class == MONTH { MONTH } else { DAY_OF_WEEK })),
        (MONTH, "length", 1) => s(vec![boolean()], int()),
        (MONTH, "maxLength" | "minLength", 0) => s(vec![], int()),
        (ENUM, "name", 0) => s(vec![], self::class(STRING)),
        (ENUM, "ordinal", 0) => s(vec![], int()),
        (TEXT_STYLE, "isStandalone", 0) => s(vec![], boolean()),
        (ZONE_ID, "getId", 0) => s(vec![], self::class(STRING)),
        (TEXT_STYLE, "asNormal" | "asStandalone", 0) => s(vec![], self::class(TEXT_STYLE)),
        _ => None,
    }
}

/// getClass().getCanonicalName()
pub fn class_name(o: &Obj) -> &'static str {
    match o {
        Obj::Zoned(_) => ZONED,
        Obj::Instant(..) => INSTANT,
        Obj::Const(class, _) => class,
        Obj::StringBuilder(_) => crate::string_builder::STRING_BUILDER,
        Obj::Ip(_) => crate::net::IP_ADDRESS,
        Obj::GeoPoint(_) => crate::geo::GEO_POINT,
        Obj::GeoBox(_) => crate::geo::GEO_BOUNDING_BOX,
        Obj::BytesRef(_) => crate::nio::BYTES_REF,
        Obj::ByteBuffer(_) => crate::nio::HEAP_BYTE_BUFFER,
        Obj::WriteField(f) => f.class_name(),
        Obj::NestedDocument(_) => crate::write_field::NESTED_DOCUMENT,
        Obj::NestedDocs(_) => crate::write_field::DOCS,
        Obj::Iter(i) => i.class_name(),
        Obj::Stream(s) => s.class_name(),
        Obj::Exception(e) => e.class,
        Obj::Pattern(_) | Obj::Matcher(_) | Obj::PatternPredicate(_) => crate::regex::class_name(o).unwrap_or(OBJECT),
        Obj::Zone(_, None) => ZONE_OFFSET,
        Obj::Zone(_, Some(_)) => ZONE_REGION,
        Obj::Extractor(_) => crate::extractor::NAMED_GROUP_EXTRACTOR,
        Obj::BigInteger(_) => crate::math::BIG_INTEGER,
        Obj::BigDecimal(_) => crate::math::BIG_DECIMAL,
        Obj::MathContext(_) => crate::math::MATH_CONTEXT,
        Obj::RoundingMode(_) => crate::math::ROUNDING_MODE,
    }
}

/// toString
pub fn to_java_string(o: &Obj) -> String {
    match o {
        Obj::Zoned(z) => z.to_java_string(),
        Obj::Instant(seconds, nanos) => instant_string(*seconds, *nanos),
        Obj::StringBuilder(b) => b.borrow().text(),
        Obj::Ip(a) => crate::net::to_java_string(a),
        Obj::GeoPoint(p) => p.to_java_string(),
        Obj::GeoBox(b) => b.to_java_string(),
        Obj::BytesRef(r) => crate::nio::bytes_ref_string(r),
        Obj::ByteBuffer(b) => crate::nio::buffer_string(b),
        // Object.toString: the class and an identity hash
        Obj::WriteField(f) => format!("{}@{:x}", f.class_name(), Rc::as_ptr(f) as usize as u32),
        Obj::NestedDocument(d) => format!("{}@{:x}", crate::write_field::NESTED_DOCUMENT, Rc::as_ptr(d) as usize as u32),
        Obj::NestedDocs(d) => format!("{}@{:x}", crate::write_field::DOCS, Rc::as_ptr(d) as usize as u32),
        Obj::Iter(i) => format!("{}@{:x}", i.class_name(), Rc::as_ptr(i) as usize as u32),
        Obj::Stream(s) => s.to_java_string(),
        Obj::Exception(e) => crate::exceptions::to_java_string(e),
        Obj::Pattern(p) => p.pattern().to_string(),
        Obj::Matcher(m) => crate::regex::matcher_string(m),
        Obj::PatternPredicate(p) => format!("{}@{:x}", crate::regex::PREDICATE_LAMBDA, p.id() as u32),
        Obj::Zone(zone, id) => zone_id_string(zone, id),
        Obj::Extractor(e) => format!("{}@{:x}", e.0.binary_name(), std::sync::Arc::as_ptr(&e.0) as *const () as usize as u32),
        Obj::BigInteger(_) | Obj::BigDecimal(_) | Obj::MathContext(_) | Obj::RoundingMode(_) => {
            crate::math::to_java_string(o).expect("a java.math object")
        }
        Obj::Const(crate::dense_vector::EMPTY_CLASS, _) => crate::dense_vector::empty_string(),
        Obj::Const(CHRONO_FIELD, n) => display(&CHRONO_FIELDS, n).to_string(),
        Obj::Const(CHRONO_UNIT, n) => display(&CHRONO_UNITS, n).to_string(),
        Obj::Const(ISO_FIELD, n) => display(&ISO_FIELD_NAMES, n).to_string(),
        Obj::Const(LOCALE, n) => display(&LOCALES, n).to_string(),
        Obj::Const(_, n) => n.to_string(),
    }
}

fn display(pairs: &[(&'static str, &'static str)], name: &str) -> &'static str {
    pairs.iter().find(|(n, _)| *n == name).map_or("", |(_, d)| d)
}

fn date_time(message: String) -> Cause {
    Cause::new("date_time_exception", message)
}

fn unsupported_temporal(message: String) -> Cause {
    Cause::new("unsupported_temporal_type_exception", message)
}

fn overflow() -> Cause {
    Cause::new("arithmetic_exception", "long overflow")
}

fn not_supported(what: String) -> Cause {
    Cause::new("unsupported_operation_exception", format!("{what} is not supported yet"))
}

/// A TemporalField argument: a ChronoField or an IsoFields field.
fn field_arg(v: &Value) -> Result<(&'static str, &'static str), Cause> {
    match v {
        Value::Obj(Obj::Const(c @ (CHRONO_FIELD | ISO_FIELD), n)) => Ok((c, n)),
        Value::Null => Err(Cause::null_reason("null_pointer_exception")),
        other => Err(not_supported(format!("a TemporalField of class [{}]", other.class_name()))),
    }
}

/// A TemporalUnit argument: a ChronoUnit.
fn unit_arg(v: &Value) -> Result<&'static str, Cause> {
    match v {
        Value::Obj(Obj::Const(CHRONO_UNIT, n)) => Ok(n),
        Value::Null => Err(Cause::null_reason("null_pointer_exception")),
        other => Err(not_supported(format!("a TemporalUnit of class [{}]", other.class_name()))),
    }
}

/// The fields whose values do not fit an int: get() refuses them.
fn long_valued(class: &str, name: &str) -> bool {
    class == CHRONO_FIELD && matches!(name, "NANO_OF_DAY" | "MICRO_OF_DAY" | "EPOCH_DAY" | "PROLEPTIC_MONTH" | "INSTANT_SECONDS")
}

/// ZonedDateTime.getLong(field)
fn zoned_field(z: &Zoned, class: &str, name: &str) -> Result<i64, Cause> {
    let dt = z.local();
    let (d, t) = (dt.date, dt.time);
    let (h, m, s) = (t.hour as i64, t.minute as i64, t.second as i64);
    let nano_of_day = (h * 3600 + m * 60 + s) * 1_000_000_000 + t.nano as i64;
    let (day, doy, month) = (d.day as i64, d.day_of_year(), d.month as i64);
    let iso = |f: Field| d.get(f).ok_or_else(|| not_supported(format!("the field [{name}]")));
    Ok(match (class, name) {
        (ISO_FIELD, "WEEK_BASED_YEAR") => iso(Field::IsoWeekBasedYear)?,
        (ISO_FIELD, "WEEK_OF_WEEK_BASED_YEAR") => iso(Field::IsoWeekOfWeekBasedYear)?,
        (ISO_FIELD, "QUARTER_OF_YEAR") => (month - 1) / 3 + 1,
        (ISO_FIELD, "DAY_OF_QUARTER") => {
            let first = Date { year: d.year, month: ((month - 1) / 3 * 3 + 1) as u32, day: 1 };
            doy - first.day_of_year() + 1
        }
        (_, "NANO_OF_SECOND") => t.nano as i64,
        (_, "NANO_OF_DAY") => nano_of_day,
        (_, "MICRO_OF_SECOND") => t.nano as i64 / 1000,
        (_, "MICRO_OF_DAY") => nano_of_day / 1000,
        (_, "MILLI_OF_SECOND") => t.nano as i64 / 1_000_000,
        (_, "MILLI_OF_DAY") => nano_of_day / 1_000_000,
        (_, "SECOND_OF_MINUTE") => s,
        (_, "SECOND_OF_DAY") => h * 3600 + m * 60 + s,
        (_, "MINUTE_OF_HOUR") => m,
        (_, "MINUTE_OF_DAY") => h * 60 + m,
        (_, "HOUR_OF_AMPM") => h % 12,
        (_, "CLOCK_HOUR_OF_AMPM") => match h % 12 {
            0 => 12,
            x => x,
        },
        (_, "HOUR_OF_DAY") => h,
        (_, "CLOCK_HOUR_OF_DAY") => match h {
            0 => 24,
            x => x,
        },
        (_, "AMPM_OF_DAY") => h / 12,
        (_, "DAY_OF_WEEK") => d.day_of_week(),
        (_, "ALIGNED_DAY_OF_WEEK_IN_MONTH") => (day - 1) % 7 + 1,
        (_, "ALIGNED_DAY_OF_WEEK_IN_YEAR") => (doy - 1) % 7 + 1,
        (_, "DAY_OF_MONTH") => day,
        (_, "DAY_OF_YEAR") => doy,
        (_, "EPOCH_DAY") => d.epoch_day(),
        (_, "ALIGNED_WEEK_OF_MONTH") => (day - 1) / 7 + 1,
        (_, "ALIGNED_WEEK_OF_YEAR") => (doy - 1) / 7 + 1,
        (_, "MONTH_OF_YEAR") => month,
        (_, "PROLEPTIC_MONTH") => d.year * 12 + month - 1,
        (_, "YEAR_OF_ERA") => {
            if d.year >= 1 {
                d.year
            } else {
                1 - d.year
            }
        }
        (_, "YEAR") => d.year,
        (_, "ERA") => i64::from(d.year >= 1),
        (_, "INSTANT_SECONDS") => z.seconds,
        (_, "OFFSET_SECONDS") => z.offset as i64,
        _ => return Err(not_supported(format!("the field [{name}]"))),
    })
}

/// TemporalAccessor.get: getLong for a field whose values fit an int.
fn get_int(class: &str, name: &str, value: impl FnOnce() -> Result<i64, Cause>) -> Result<Value, Cause> {
    if long_valued(class, name) {
        return Err(unsupported_temporal(format!(
            "Invalid field '{}' for get() method, use getLong() instead",
            display(&CHRONO_FIELDS, name)
        )));
    }
    Ok(Value::Int(value()? as i32))
}

fn field_display(class: &str, name: &str) -> &'static str {
    if class == ISO_FIELD {
        display(&ISO_FIELD_NAMES, name)
    } else {
        display(&CHRONO_FIELDS, name)
    }
}

/// Runs a method of one of these values.
pub fn call(o: &Obj, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match o {
        Obj::Zoned(z) => zoned_call(z, name, args),
        Obj::Instant(seconds, nanos) => instant_call(*seconds, *nanos, name, args),
        Obj::StringBuilder(b) => crate::string_builder::call(b, name, args),
        Obj::Ip(a) => crate::net::call(a, name, args),
        Obj::GeoPoint(p) => crate::geo::point_call(p, name, args),
        Obj::GeoBox(b) => crate::geo::box_call(b, name, args),
        Obj::BytesRef(r) => crate::nio::bytes_ref_call(r, name, args),
        Obj::ByteBuffer(b) => crate::nio::buffer_call(b, name, args),
        Obj::WriteField(f) => crate::write_field::call(f, name, args),
        Obj::NestedDocument(d) => crate::write_field::nested_call(d, name, args),
        Obj::NestedDocs(d) => crate::write_field::docs_call(d, name, args),
        Obj::Iter(i) => crate::iterator::call(i, name, args),
        Obj::Stream(s) => crate::stream::call(s, name, args),
        Obj::Const(crate::nio::BYTE_ORDER, _) => crate::nio::order_call(name, args),
        Obj::Exception(e) => crate::exceptions::call(e, name, args),
        Obj::Pattern(p) => crate::regex::pattern_call(p, name, args),
        Obj::Matcher(m) => crate::regex::matcher_call(m, name, args),
        Obj::PatternPredicate(p) => match (name, args) {
            ("test", [a]) => crate::regex::predicate_test(p, a),
            (n, a) => Err(not_supported(format!("the method [{}, {n}/{}]", crate::regex::PREDICATE_LAMBDA, a.len()))),
        },
        Obj::Extractor(e) => crate::extractor::call(&e.0, name, args),
        Obj::BigInteger(v) => crate::math::call(v, name, args),
        Obj::BigDecimal(v) => crate::math::decimal_call(v, name, args),
        Obj::MathContext(c) => crate::math::context_call(c, name, args),
        Obj::RoundingMode(m) => crate::math::mode_call(*m, name, args),
        Obj::Zone(zone, id) => match (name, args.len()) {
            ("getId" | "toString", 0) => Ok(Value::str(&zone_id_string(zone, id))),
            (n, a) => Err(not_supported(format!("the method [{ZONE_ID}, {n}/{a}]"))),
        },
        Obj::Const(crate::dense_vector::EMPTY_CLASS, _) => crate::dense_vector::empty_call(name, args),
        Obj::Const(class @ (DAY_OF_WEEK | MONTH), n) => calendar_enum_call(class, n, name, args),
        Obj::Const(class, n) => match (name, args.len()) {
            ("name", 0) => Ok(Value::str(n)),
            ("ordinal", 0) => Ok(Value::Int(ordinal(class, n))),
            ("isStandalone", 0) if *class == TEXT_STYLE => Ok(Value::Bool(n.ends_with("_STANDALONE"))),
            ("asNormal", 0) if *class == TEXT_STYLE => Ok(konst(TEXT_STYLE, TEXT_STYLES[(ordinal(class, n) & !1) as usize])),
            ("asStandalone", 0) if *class == TEXT_STYLE => Ok(konst(TEXT_STYLE, TEXT_STYLES[(ordinal(class, n) | 1) as usize])),
            _ => Err(not_supported(format!("the method [{class}, {name}/{}]", args.len()))),
        },
    }
}

fn ordinal(class: &str, name: &str) -> i32 {
    let names: Vec<&str> = match class {
        CHRONO_FIELD => CHRONO_FIELDS.iter().map(|(n, _)| *n).collect(),
        CHRONO_UNIT => CHRONO_UNITS.iter().map(|(n, _)| *n).collect(),
        ISO_FIELD => ISO_FIELD_NAMES.iter().map(|(n, _)| *n).collect(),
        DAY_OF_WEEK => DAYS.to_vec(),
        MONTH => MONTHS.to_vec(),
        TEXT_STYLE => TEXT_STYLES.to_vec(),
        _ => Vec::new(),
    };
    names.iter().position(|n| *n == name).map_or(0, |i| i as i32)
}

/// DayOfWeek and Month: an enum whose value is its ordinal plus one
fn calendar_enum_call(class: &'static str, n: &str, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let (names, field, chrono): (&[&'static str], Field, &str) =
        if class == MONTH { (&MONTHS, Field::MonthOfYear, "MONTH_OF_YEAR") } else { (&DAYS, Field::DayOfWeek, "DAY_OF_WEEK") };
    let index = names.iter().position(|x| *x == n).unwrap_or(0) as i64;
    let count = names.len() as i64;
    let value = index + 1;
    let unsupported_field = |f: (&str, &str)| unsupported_temporal(format!("Unsupported field: {}", field_display(f.0, f.1)));
    Ok(match (name, args.len()) {
        ("getValue", 0) => Value::Int(value as i32),
        ("name", 0) => Value::str(n),
        ("ordinal", 0) => Value::Int(index as i32),
        ("plus" | "minus", 1) => {
            let amount = args[0].as_i64().unwrap_or(0) % count;
            let amount = if name == "minus" { -amount } else { amount };
            konst(class, names[(index + amount + count).rem_euclid(count) as usize])
        }
        ("getDisplayName", 2) => {
            let style = match &args[0] {
                Value::Obj(Obj::Const(TEXT_STYLE, s)) => *s,
                _ => return Err(Cause::null_reason("null_pointer_exception")),
            };
            let locale = match &args[1] {
                Value::Obj(Obj::Const(LOCALE, l)) => *l,
                _ => return Err(Cause::null_reason("null_pointer_exception")),
            };
            let locale = match locale {
                "ENGLISH" | "US" | "UK" | "CANADA" => JLocale::English,
                "FRENCH" | "FRANCE" | "CANADA_FRENCH" => JLocale::French,
                "GERMAN" | "GERMANY" => JLocale::German,
                "ROOT" => JLocale::Root,
                other => return Err(not_supported(format!("the texts of the [{}] locale", display(&LOCALES, other)))),
            };
            let style = match style {
                "FULL" => JStyle::Full,
                "FULL_STANDALONE" => JStyle::FullStandalone,
                "SHORT" => JStyle::Short,
                "SHORT_STANDALONE" => JStyle::ShortStandalone,
                "NARROW" => JStyle::Narrow,
                _ => JStyle::NarrowStandalone,
            };
            Value::str(&display_text(locale, field, style, value).map_or_else(|| value.to_string(), str::to_string))
        }
        ("isSupported", 1) => Value::Bool(matches!(field_arg(&args[0]), Ok((CHRONO_FIELD, f)) if f == chrono)),
        ("get" | "getLong", 1) => {
            let f = field_arg(&args[0])?;
            if f != (CHRONO_FIELD, chrono) {
                return Err(unsupported_field(f));
            }
            if name == "get" {
                Value::Int(value as i32)
            } else {
                Value::Long(value)
            }
        }
        ("toEpochMilli" | "getMillis", 0) => return Err(unsupported_field((CHRONO_FIELD, "INSTANT_SECONDS"))),
        ("length", 1) if class == MONTH => {
            let leap = matches!(args[0], Value::Bool(true));
            Value::Int(month_length(value as u32, leap) as i32)
        }
        ("maxLength", 0) if class == MONTH => Value::Int(month_length(value as u32, true) as i32),
        ("minLength", 0) if class == MONTH => Value::Int(month_length(value as u32, false) as i32),
        _ => return Err(not_supported(format!("the method [{class}, {name}/{}]", args.len()))),
    })
}

fn month_length(month: u32, leap: bool) -> u32 {
    // 2000 is a leap year, 2001 is not
    days_in_month(if leap { 2000 } else { 2001 }, month)
}

fn zoned_call(z: &Zoned, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let dt = z.local();
    let (d, t) = (dt.date, dt.time);
    let long = |i: usize| args[i].as_i64().unwrap_or(0);
    let int = |i: usize| args[i].as_i32().unwrap_or(0) as i64;
    let zoned = |z: Zoned| Value::Obj(Obj::Zoned(Rc::new(z)));
    if let Some(message) = removed(name).filter(|_| args.is_empty()) {
        return Err(Cause::new("unsupported_operation_exception", message));
    }
    Ok(match (name, args.len()) {
        ("getYear", 0) => Value::Int(d.year as i32),
        ("getMonthValue", 0) => Value::Int(d.month as i32),
        ("getDayOfMonth", 0) => Value::Int(d.day as i32),
        ("getDayOfYear", 0) => Value::Int(d.day_of_year() as i32),
        ("getHour", 0) => Value::Int(t.hour as i32),
        ("getMinute", 0) => Value::Int(t.minute as i32),
        ("getSecond", 0) => Value::Int(t.second as i32),
        ("getNano", 0) => Value::Int(t.nano as i32),
        ("getDayOfWeek" | "getDayOfWeekEnum", 0) => konst(DAY_OF_WEEK, DAYS[d.day_of_week() as usize - 1]),
        ("getMonth", 0) => konst(MONTH, MONTHS[d.month as usize - 1]),
        ("toEpochSecond", 0) => Value::Long(z.seconds),
        ("toInstant", 0) => Value::Obj(Obj::Instant(z.seconds, z.nanos)),
        ("toEpochMilli" | "getMillis", 0) => Value::Long(z.epoch_milli()),
        ("get", 1) => {
            let (class, field) = field_arg(&args[0])?;
            get_int(class, field, || zoned_field(z, class, field))?
        }
        ("getLong", 1) => {
            let (class, field) = field_arg(&args[0])?;
            Value::Long(zoned_field(z, class, field)?)
        }
        ("isSupported", 1) => Value::Bool(match &args[0] {
            Value::Obj(Obj::Const(CHRONO_FIELD | ISO_FIELD, _)) => true,
            _ => false,
        }),
        ("isBefore" | "isAfter" | "isEqual" | "compareTo", 1) => {
            let other = match &args[0] {
                Value::Obj(Obj::Zoned(o)) => o,
                _ => return Err(Cause::null_reason("null_pointer_exception")),
            };
            let order = (z.seconds, z.nanos).cmp(&(other.seconds, other.nanos));
            match name {
                "isBefore" => Value::Bool(order.is_lt()),
                "isAfter" => Value::Bool(order.is_gt()),
                "isEqual" => Value::Bool(order.is_eq()),
                // ChronoZonedDateTime.compareTo: the instant, then the
                // local date-time, then the zone id (the sign alone)
                _ => {
                    let local = |x: &Zoned| {
                        let l = x.local();
                        (l.date.year, l.date.month, l.date.day, l.time.hour, l.time.minute, l.time.second, l.time.nano)
                    };
                    let id = |x: &Zoned| x.zone_id.as_deref().map_or_else(|| offset_id(x.offset), str::to_string);
                    let order = order.then_with(|| local(z).cmp(&local(other))).then_with(|| id(z).cmp(&id(other)));
                    Value::Int(order as i32)
                }
            }
        }
        ("plusYears", 1) => zoned(plus_years(z, long(0))?),
        ("minusYears", 1) => zoned(plus_years(z, negate(long(0))?)?),
        ("plusMonths", 1) => zoned(plus_months(z, long(0))?),
        ("minusMonths", 1) => zoned(plus_months(z, negate(long(0))?)?),
        ("plusWeeks", 1) => zoned(plus_days(z, long(0).checked_mul(7).ok_or_else(overflow)?)?),
        ("minusWeeks", 1) => zoned(plus_days(z, negate(long(0))?.checked_mul(7).ok_or_else(overflow)?)?),
        ("plusDays", 1) => zoned(plus_days(z, long(0))?),
        ("minusDays", 1) => zoned(plus_days(z, negate(long(0))?)?),
        ("plusHours", 1) => zoned(plus_nanos(z, long(0) as i128 * 3_600_000_000_000)?),
        ("minusHours", 1) => zoned(plus_nanos(z, -(long(0) as i128) * 3_600_000_000_000)?),
        ("plusMinutes", 1) => zoned(plus_nanos(z, long(0) as i128 * 60_000_000_000)?),
        ("minusMinutes", 1) => zoned(plus_nanos(z, -(long(0) as i128) * 60_000_000_000)?),
        ("plusSeconds", 1) => zoned(plus_nanos(z, long(0) as i128 * 1_000_000_000)?),
        ("minusSeconds", 1) => zoned(plus_nanos(z, -(long(0) as i128) * 1_000_000_000)?),
        ("plusNanos", 1) => zoned(plus_nanos(z, long(0) as i128)?),
        ("minusNanos", 1) => zoned(plus_nanos(z, -(long(0) as i128))?),
        ("plus", 2) => zoned(plus_unit(z, long(0), unit_arg(&args[1])?)?),
        ("minus", 2) => zoned(plus_unit(z, negate(long(0))?, unit_arg(&args[1])?)?),
        ("withYear", 1) => {
            let year = int(0);
            check_valid(Field::Year, year).map_err(date_time)?;
            let day = d.day.min(days_in_month(year, d.month));
            zoned(z.at_local(Date { year, month: d.month, day }, t)?)
        }
        ("withMonth", 1) => {
            let month = int(0);
            check_valid(Field::MonthOfYear, month).map_err(date_time)?;
            let day = d.day.min(days_in_month(d.year, month as u32));
            zoned(z.at_local(Date { year: d.year, month: month as u32, day }, t)?)
        }
        ("withDayOfMonth", 1) => zoned(z.at_local(Date::of(d.year, d.month as i64, int(0)).map_err(date_time)?, t)?),
        ("withDayOfYear", 1) => zoned(z.at_local(Date::of_year_day(d.year, int(0)).map_err(date_time)?, t)?),
        ("withHour" | "withMinute" | "withSecond" | "withNano", 1) => {
            let (field, value) = (
                match name {
                    "withHour" => Field::HourOfDay,
                    "withMinute" => Field::MinuteOfHour,
                    "withSecond" => Field::SecondOfMinute,
                    _ => Field::NanoOfSecond,
                },
                int(0),
            );
            check_valid(field, value).map_err(date_time)?;
            let v = value as u32;
            let time = match name {
                "withHour" => Time { hour: v, ..t },
                "withMinute" => Time { minute: v, ..t },
                "withSecond" => Time { second: v, ..t },
                _ => Time { nano: v, ..t },
            };
            zoned(z.at_local(d, time)?)
        }
        ("truncatedTo", 1) => {
            let unit = unit_arg(&args[0])?;
            let unit_nanos: i64 = match unit {
                "NANOS" => 1,
                "MICROS" => 1000,
                "MILLIS" => 1_000_000,
                "SECONDS" => 1_000_000_000,
                "MINUTES" => 60_000_000_000,
                "HOURS" => 3_600_000_000_000,
                "HALF_DAYS" => 43_200_000_000_000,
                "DAYS" => 86_400_000_000_000,
                _ => return Err(unsupported_temporal("Unit is too large to be used for truncation".into())),
            };
            let nod = (t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64) * 1_000_000_000 + t.nano as i64;
            let nod = nod / unit_nanos * unit_nanos;
            let time = Time {
                hour: (nod / 3_600_000_000_000) as u32,
                minute: (nod / 60_000_000_000 % 60) as u32,
                second: (nod / 1_000_000_000 % 60) as u32,
                nano: (nod % 1_000_000_000) as u32,
            };
            zoned(z.at_local(d, time)?)
        }
        _ => return Err(not_supported(format!("the method [{ZONED}, {name}/{}]", args.len()))),
    })
}

/// Instant.toString (DateTimeFormatter.ISO_INSTANT): the UTC date and
/// time with seconds, the fraction in groups of three digits as needed
pub fn instant_string(seconds: i64, nanos: u32) -> String {
    let z = Zoned::utc(seconds, nanos);
    let dt = z.local();
    let t = dt.time;
    let mut s = format!("{}T{:02}:{:02}:{:02}", date_string(dt.date), t.hour, t.minute, t.second);
    if t.nano > 0 {
        if t.nano % 1_000_000 == 0 {
            s.push_str(&format!(".{:03}", t.nano / 1_000_000));
        } else if t.nano % 1000 == 0 {
            s.push_str(&format!(".{:06}", t.nano / 1000));
        } else {
            s.push_str(&format!(".{:09}", t.nano));
        }
    }
    s.push('Z');
    s
}

/// The Instant methods served
fn instant_call(seconds: i64, nanos: u32, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let other = |v: &Value| match v {
        Value::Obj(Obj::Instant(s, n)) => Ok((*s, *n)),
        _ => Err(not_supported(format!("the method [{INSTANT}, {name}/{}] with a [{}]", args.len(), v.class_name()))),
    };
    Ok(match (name, args.len()) {
        // Instant.toEpochMilli: Math.multiplyExact and addExact
        ("toEpochMilli", 0) => {
            let millis = seconds.checked_mul(1000).and_then(|m| m.checked_add((nanos / 1_000_000) as i64));
            Value::Long(millis.ok_or_else(|| Cause::new("arithmetic_exception", "long overflow"))?)
        }
        ("getEpochSecond", 0) => Value::Long(seconds),
        ("getNano", 0) => Value::Int(nanos as i32),
        ("isAfter", 1) => Value::Bool((seconds, nanos) > other(&args[0])?),
        ("isBefore", 1) => Value::Bool((seconds, nanos) < other(&args[0])?),
        ("compareTo", 1) => {
            let (s, n) = other(&args[0])?;
            // Long.compare of the seconds, else the nanos' difference
            Value::Int(if seconds != s { if seconds < s { -1 } else { 1 } } else { nanos as i32 - n as i32 })
        }
        _ => return Err(not_supported(format!("the method [{INSTANT}, {name}/{}]", args.len()))),
    })
}

/// minusX(n) is plusX(-n), Long.MIN_VALUE overflowing
fn negate(n: i64) -> Result<i64, Cause> {
    n.checked_neg().ok_or_else(overflow)
}

/// LocalDate.plusYears: the year checked, the day of month kept where
/// the month has it, else its last day
fn plus_years(z: &Zoned, years: i64) -> Result<Zoned, Cause> {
    let dt = z.local();
    let year = dt.date.year.checked_add(years).ok_or_else(overflow)?;
    check_valid(Field::Year, year).map_err(date_time)?;
    let day = dt.date.day.min(days_in_month(year, dt.date.month));
    z.at_local(Date { year, month: dt.date.month, day }, dt.time)
}

/// LocalDate.plusMonths: as plusYears, through the proleptic month
fn plus_months(z: &Zoned, months: i64) -> Result<Zoned, Cause> {
    let dt = z.local();
    let count = (dt.date.year * 12 + dt.date.month as i64 - 1).checked_add(months).ok_or_else(overflow)?;
    let year = count.div_euclid(12);
    check_valid(Field::Year, year).map_err(date_time)?;
    let month = (count.rem_euclid(12) + 1) as u32;
    let day = dt.date.day.min(days_in_month(year, month));
    z.at_local(Date { year, month, day }, dt.time)
}

/// LocalDate.plusDays: through the epoch day
fn plus_days(z: &Zoned, days: i64) -> Result<Zoned, Cause> {
    let dt = z.local();
    let epoch_day = dt.date.epoch_day().checked_add(days).ok_or_else(overflow)?;
    const MIN: i64 = -365_243_219_162;
    const MAX: i64 = 365_241_780_471;
    if !(MIN..=MAX).contains(&epoch_day) {
        return Err(date_time(format!("Invalid value for EpochDay (valid values {MIN} - {MAX}): {epoch_day}")));
    }
    z.at_local(Date::of_epoch_day(epoch_day), dt.time)
}

/// The time-based arithmetic: on the instant, the offset the zone has
/// at the result (resolveInstant)
fn plus_nanos(z: &Zoned, nanos: i128) -> Result<Zoned, Cause> {
    let total = z.seconds as i128 * 1_000_000_000 + z.nanos as i128 + nanos;
    let seconds = i64::try_from(total.div_euclid(1_000_000_000)).map_err(|_| overflow())?;
    let result = z.at_instant(seconds, total.rem_euclid(1_000_000_000) as u32);
    check_valid(Field::Year, result.local().date.year).map_err(date_time)?;
    Ok(result)
}

/// ZonedDateTime.plus(amount, ChronoUnit): the date units on the local
/// date-time, the time units on the instant
fn plus_unit(z: &Zoned, amount: i64, unit: &str) -> Result<Zoned, Cause> {
    let times = |factor: i64| amount.checked_mul(factor).ok_or_else(overflow);
    let nanos = |factor: i128| plus_nanos(z, amount as i128 * factor);
    match unit {
        "NANOS" => nanos(1),
        "MICROS" => nanos(1000),
        "MILLIS" => nanos(1_000_000),
        "SECONDS" => nanos(1_000_000_000),
        "MINUTES" => nanos(60_000_000_000),
        "HOURS" => nanos(3_600_000_000_000),
        "HALF_DAYS" => nanos(43_200_000_000_000),
        "DAYS" => plus_days(z, amount),
        "WEEKS" => plus_days(z, times(7)?),
        "MONTHS" => plus_months(z, amount),
        "YEARS" => plus_years(z, amount),
        "DECADES" => plus_years(z, times(10)?),
        "CENTURIES" => plus_years(z, times(100)?),
        "MILLENNIA" => plus_years(z, times(1000)?),
        "ERAS" => Err(not_supported("ZonedDateTime.plus in [Eras]".into())),
        _ => Err(unsupported_temporal(format!("Unsupported unit: {}", display(&CHRONO_UNITS, unit)))),
    }
}

/// DateTimeFormatter.ISO_ZONED_DATE_TIME
fn iso_zoned_date_time() -> &'static Formatter {
    static FORMATTER: OnceLock<Formatter> = OnceLock::new();
    FORMATTER.get_or_init(|| {
        Builder::new()
            .parse_case_insensitive()
            .value_range(Field::Year, 4, 10, SignStyle::ExceedsPad)
            .literal_char('-')
            .value_fixed(Field::MonthOfYear, 2)
            .literal_char('-')
            .value_fixed(Field::DayOfMonth, 2)
            .literal_char('T')
            .value_fixed(Field::HourOfDay, 2)
            .literal_char(':')
            .value_fixed(Field::MinuteOfHour, 2)
            .optional_start()
            .literal_char(':')
            .value_fixed(Field::SecondOfMinute, 2)
            .optional_start()
            .fraction(Field::NanoOfSecond, 0, 9, true)
            .optional_end()
            .optional_end()
            .offset("+HH:MM:ss", "Z")
            .optional_start()
            .literal_char('[')
            .zone_id()
            .literal_char(']')
            .build(ResolverStyle::Strict)
    })
}

/// Runs a static method of these classes.
pub fn call_static(class: &str, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    Some(match (class, name, args.len()) {
        (ZONED, "parse", 1) => parse(&args[0]),
        (DAY_OF_WEEK | MONTH, "of", 1) => {
            let n = args[0].as_i64().unwrap_or(0);
            let (names, what): (&[&'static str], &str) = if class == MONTH { (&MONTHS, "MonthOfYear") } else { (&DAYS, "DayOfWeek") };
            match usize::try_from(n - 1).ok().and_then(|i| names.get(i)) {
                Some(c) => Ok(konst(if class == MONTH { MONTH } else { DAY_OF_WEEK }, c)),
                None => Err(date_time(format!("Invalid value for {what}: {n}"))),
            }
        }
        // Instant.ofEpochMilli and ofEpochSecond: every long is in range
        (INSTANT, "ofEpochMilli", 1) => {
            let millis = args[0].as_i64().unwrap_or(0);
            Ok(Value::Obj(Obj::Instant(millis.div_euclid(1000), (millis.rem_euclid(1000) * 1_000_000) as u32)))
        }
        (INSTANT, "ofEpochSecond", 1) => {
            let seconds = args[0].as_i64().unwrap_or(0);
            if !(-31_557_014_167_219_200..=31_556_889_864_403_199).contains(&seconds) {
                return Some(Err(date_time("Instant exceeds minimum or maximum instant".into())));
            }
            Ok(Value::Obj(Obj::Instant(seconds, 0)))
        }
        (ZONE_ID, "of", 1) => zone_of(&args[0]),
        // ZonedDateTime.ofInstant(instant, zone): Objects.requireNonNull
        (ZONED, "ofInstant", 2) => match (&args[0], &args[1]) {
            (Value::Null, _) => Err(Cause::new("null_pointer_exception", "instant")),
            (_, Value::Null) => Err(Cause::new("null_pointer_exception", "zone")),
            (Value::Obj(Obj::Instant(seconds, nanos)), Value::Obj(Obj::Zone(zone, id))) => {
                let offset = zone.offset_at_second(*seconds);
                Ok(Value::Obj(Obj::Zoned(Rc::new(Zoned { seconds: *seconds, nanos: *nanos, offset, zone: *zone, zone_id: id.clone() }))))
            }
            (a, b) => Err(not_supported(format!("ZonedDateTime.ofInstant of a [{}] and a [{}]", a.class_name(), b.class_name()))),
        },
        _ => return None,
    })
}

/// ZoneId.of(text): a ZoneOffset (Z, +hh:mm and the like), an id with a
/// fixed offset (UTC, GMT+2), or a region of the tz database.
fn zone_of(text: &Value) -> Result<Value, Cause> {
    let text = match text {
        Value::Null => return Err(Cause::new("null_pointer_exception", "zoneId")),
        v => v.to_java_string(),
    };
    match es_data::java_time::zone_id_of(&text) {
        Ok(Some(es_data::java_time::Zone { id, offset })) => {
            Ok(Value::Obj(Obj::Zone(TimeZone::Fixed(offset), id.map(|i| Rc::from(i.as_str())))))
        }
        Err(_) => match es_data::tz::region(&text) {
            Some(region) => Ok(Value::Obj(Obj::Zone(TimeZone::Region(region), Some(Rc::from(text.as_str()))))),
            None => Err(Cause::new("zone_rules_exception", format!("Unknown time-zone ID: {text}"))),
        },
        Ok(None) => {
            let chars: Vec<char> = text.chars().collect();
            let region_form = chars.len() > 1
                && chars[0].is_ascii_alphabetic()
                && chars[1..].iter().all(|c| c.is_ascii_alphanumeric() || "~/._+-".contains(*c));
            if text.starts_with('+') || text.starts_with('-') {
                Err(date_time(format!("Invalid ID for ZoneOffset, invalid format: {text}")))
            } else if region_form {
                Err(Cause::new("zone_rules_exception", format!("Unknown time-zone ID: {text}")))
            } else {
                Err(date_time(format!("Invalid ID for region-based ZoneId, invalid format: {text}")))
            }
        }
    }
}

/// ZoneId.getId: a region's id, or a ZoneOffset's ("Z", "+05:30",
/// "-01:02:03")
fn zone_id_string(zone: &TimeZone, id: &Option<Rc<str>>) -> String {
    if let Some(id) = id {
        return id.to_string();
    }
    let TimeZone::Fixed(total) = zone else { return String::new() };
    if *total == 0 {
        return "Z".into();
    }
    let a = total.unsigned_abs();
    let (h, m, sec) = (a / 3600, a / 60 % 60, a % 60);
    let sign = if *total < 0 { '-' } else { '+' };
    if sec == 0 {
        format!("{sign}{h:02}:{m:02}")
    } else {
        format!("{sign}{h:02}:{m:02}:{sec:02}")
    }
}

/// ZonedDateTime.parse(text): ISO_ZONED_DATE_TIME, then
/// ZonedDateTime.from (the zone the text names, at the parsed instant).
fn parse(text: &Value) -> Result<Value, Cause> {
    let text = match text {
        Value::Null => return Err(Cause::new("null_pointer_exception", "text")),
        v => v.to_java_string(),
    };
    let resolved = iso_zoned_date_time().parse(&text).map_err(|e| match e {
        es_data::java_time::ParseError::Invalid(m) | es_data::java_time::ParseError::Resolve(m, _) => {
            Cause::new("date_time_parse_exception", m)
        }
        // the message already says what is not supported
        es_data::java_time::ParseError::Unsupported(m) => Cause::new("unsupported_operation_exception", m),
    })?;
    let (Some(date), Some(time)) = (resolved.date, resolved.time) else {
        return Err(not_supported(format!("ZonedDateTime.parse of [{text}]")));
    };
    let offset = resolved.offset().map_err(date_time)?.unwrap_or(0);
    let local = date.epoch_day() * 86_400 + (time.hour * 3600 + time.minute * 60 + time.second) as i64;
    let seconds = local - offset as i64;
    let zone = resolved.zone_or_offset().map_err(date_time)?;
    let (rules, zone_id) = match zone {
        Some(es_data::java_time::Zone { id: Some(id), offset }) => (TimeZone::Fixed(offset), Some(Rc::from(id.as_str()))),
        _ => (TimeZone::Fixed(offset), None),
    };
    let offset = rules.offset_at_second(seconds);
    Ok(Value::Obj(Obj::Zoned(Rc::new(Zoned { seconds, nanos: time.nano, offset, zone: rules, zone_id }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoned_date_times_print_as_java_does() {
        assert_eq!(Zoned::utc_millis(1_483_272_672_000).to_java_string(), "2017-01-01T12:11:12Z");
        assert_eq!(Zoned::utc(1_420_114_230, 123_456_789).to_java_string(), "2015-01-01T12:10:30.123456789Z");
        assert_eq!(Zoned::utc(1_420_114_230, 120_000_000).to_java_string(), "2015-01-01T12:10:30.120Z");
        assert_eq!(Zoned::utc(1_420_114_200, 0).to_java_string(), "2015-01-01T12:10Z");
    }

    #[test]
    fn instants_print_and_compare_as_java_does() {
        let z = Zoned::utc(1_420_114_200, 0);
        let instant = zoned_call(&z, "toInstant", &[]).unwrap();
        assert_eq!(instant.to_java_string(), "2015-01-01T12:10:00Z");
        assert_eq!(instant_string(1_420_114_230, 120_000_000), "2015-01-01T12:10:30.120Z");
        let Value::Obj(o) = &instant else { panic!() };
        assert_eq!(call(o, "toEpochMilli", &[]).unwrap().as_i64(), Some(1_420_114_200_000));
        let later = Value::Obj(Obj::Instant(1_420_114_200, 5));
        assert!(matches!(call(o, "isBefore", &[later.clone()]).unwrap(), Value::Bool(true)));
        assert!(matches!(call(o, "compareTo", &[later]).unwrap(), Value::Int(-5)));
        let err = call(&Obj::Instant(i64::MAX / 100, 0), "toEpochMilli", &[]).unwrap_err();
        assert_eq!(err.kind, "arithmetic_exception");
    }

    #[test]
    fn calendar_arithmetic_keeps_the_day_where_it_can() {
        let z = |v: Value| match v {
            Value::Obj(Obj::Zoned(z)) => z.to_java_string(),
            other => panic!("{other:?}"),
        };
        let jan31 = Zoned::utc_millis(1_485_820_800_000); // 2017-01-31T00:00Z
        assert_eq!(z(zoned_call(&jan31, "plusMonths", &[Value::Long(1)]).unwrap()), "2017-02-28T00:00Z");
        assert_eq!(z(zoned_call(&jan31, "plusDays", &[Value::Long(1)]).unwrap()), "2017-02-01T00:00Z");
        assert_eq!(z(zoned_call(&jan31, "minusHours", &[Value::Long(1)]).unwrap()), "2017-01-30T23:00Z");
        let weeks = konst(CHRONO_UNIT, "WEEKS");
        assert_eq!(z(zoned_call(&jan31, "plus", &[Value::Long(2), weeks]).unwrap()), "2017-02-14T00:00Z");
        let err = zoned_call(&jan31, "withMonth", &[Value::Int(13)]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("Invalid value for MonthOfYear (valid values 1 - 12): 13"));
    }

    #[test]
    fn fields_read_as_chrono_field_defines_them() {
        let z = Zoned::utc_millis(1_483_272_672_000); // 2017-01-01T12:11:12Z, a Sunday
        let get = |name: &'static str| zoned_call(&z, "get", &[konst(CHRONO_FIELD, name)]).map(|v| v.as_i64().unwrap());
        assert_eq!(get("YEAR_OF_ERA").unwrap() / 100, 20);
        assert_eq!(get("ERA").unwrap(), 1);
        assert_eq!(get("MILLI_OF_DAY").unwrap(), 43_872_000);
        assert_eq!(get("DAY_OF_WEEK").unwrap(), 7);
        assert_eq!(get("EPOCH_DAY").unwrap_err().kind, "unsupported_temporal_type_exception");
        let dow = zoned_call(&z, "getDayOfWeekEnum", &[]).unwrap();
        let Value::Obj(o) = &dow else { panic!() };
        let name = call(o, "getDisplayName", &[konst(TEXT_STYLE, "FULL"), konst(LOCALE, "ENGLISH")]).unwrap();
        assert_eq!(name.to_java_string(), "Sunday");
        let err = zoned_call(&z, "getHourOfDay", &[]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("[getHourOfDay] is no longer available; use [getHour()] instead"));
    }

    #[test]
    fn parse_reads_iso_zoned_date_times() {
        let Ok(Value::Obj(Obj::Zoned(z))) = parse(&Value::str("2018-01-01T12:11:12.000Z")) else { panic!() };
        assert_eq!((z.epoch_milli(), z.offset), (1_514_808_672_000, 0));
        let Ok(Value::Obj(Obj::Zoned(z))) = parse(&Value::str("2018-01-01T12:11:12+01:00")) else { panic!() };
        assert_eq!((z.epoch_milli(), z.to_java_string().as_str()), (1_514_805_072_000, "2018-01-01T12:11:12+01:00"));
        assert_eq!(parse(&Value::str("2018-01-01")).unwrap_err().kind, "date_time_parse_exception");
    }
}
