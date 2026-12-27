// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (implements the behaviour the Java SE API specification
// documents for java.time.format.DateTimeFormatter, DateTimeFormatterBuilder,
// ResolverStyle, SignStyle, IsoFields and WeekFields; details the
// specification leaves open were checked black-box against an Elasticsearch
// 9.6.0 node; no JDK or Elasticsearch source was transcribed)
//
// Elasticsearch parses and prints dates with java.time formatters: its named
// formats (built in date_formatters.rs from builder calls) and any pattern a
// mapping or request gives (DateTimeFormatterBuilder.appendPattern, Locale.ROOT
// or the field's locale, ResolverStyle.STRICT). This module is that engine:
//
// * `Builder` mirrors the DateTimeFormatterBuilder calls Elasticsearch makes,
//   including "adjacent value parsing": a variable-width number followed by
//   fixed-width numbers leaves them the digits they need ("yyyyMMdd").
// * Parsing is the two phases the specification describes. The first phase
//   matches the text item by item and collects field values (an optional
//   section that fails is skipped as a whole); the second resolves them
//   (`resolve`): STRICT checks every value it combines against its range,
//   keeps a year-of-era without an era unresolved, builds a time only from an
//   hour with the finer fields present in order, and cross-checks leftover
//   fields against the resolved date and time.
// * Printing formats a date-time at an offset (Elasticsearch prints
//   instants in UTC, or at a time zone's offset at that instant, which the
//   tz rules of tz.rs give for a region).
//
// Month and day names, AM/PM, eras and quarters are the texts of
// Locale.ROOT, English, French and German (checked black-box). A region
// time zone id (Europe/Paris) in a parsed text is reported as unsupported,
// never guessed.
// Pattern letters this port does not implement are refused by `compile`.

use std::collections::BTreeMap;
use std::fmt;

// ---------------------------------------------------------------------------
// Calendar arithmetic (proleptic Gregorian, ISO 8601)
// ---------------------------------------------------------------------------

pub fn is_leap(year: i64) -> bool {
    year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
}

pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01.
pub fn epoch_day(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01.
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

const MONTH_ENUM: [&str; 12] = [
    "JANUARY", "FEBRUARY", "MARCH", "APRIL", "MAY", "JUNE", "JULY", "AUGUST", "SEPTEMBER", "OCTOBER", "NOVEMBER",
    "DECEMBER",
];
const DAY_ENUM: [&str; 7] = ["MONDAY", "TUESDAY", "WEDNESDAY", "THURSDAY", "FRIDAY", "SATURDAY", "SUNDAY"];

/// A local date (LocalDate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn of_epoch_day(days: i64) -> Date {
        let (year, month, day) = civil(days);
        Date { year, month, day }
    }

    pub fn epoch_day(&self) -> i64 {
        epoch_day(self.year, self.month, self.day)
    }

    /// LocalDate.of: the fields are in range, the day exists.
    pub fn of(year: i64, month: i64, day: i64) -> Result<Date, String> {
        check_valid(Field::Year, year)?;
        check_valid(Field::MonthOfYear, month)?;
        check_valid(Field::DayOfMonth, day)?;
        let (month, day) = (month as u32, day as u32);
        if day > 28 && day > days_in_month(year, month) {
            return Err(if day == 29 {
                format!("Invalid date 'February 29' as '{year}' is not a leap year")
            } else {
                format!("Invalid date '{} {day}'", MONTH_ENUM[month as usize - 1])
            });
        }
        Ok(Date { year, month, day })
    }

    /// LocalDate.ofYearDay.
    pub fn of_year_day(year: i64, doy: i64) -> Result<Date, String> {
        check_valid(Field::Year, year)?;
        check_valid(Field::DayOfYear, doy)?;
        if doy == 366 && !is_leap(year) {
            return Err(format!("Invalid date 'DayOfYear 366' as '{year}' is not a leap year"));
        }
        Ok(Date::of_epoch_day(epoch_day(year, 1, 1) + doy - 1))
    }

    /// 1 = Monday ... 7 = Sunday.
    pub fn day_of_week(&self) -> i64 {
        (self.epoch_day() + 3).rem_euclid(7) + 1
    }

    pub fn day_of_year(&self) -> i64 {
        self.epoch_day() - epoch_day(self.year, 1, 1) + 1
    }

    fn plus_months(&self, months: i64) -> Date {
        let total = self.year * 12 + (self.month as i64 - 1) + months;
        let year = total.div_euclid(12);
        let month = (total.rem_euclid(12) + 1) as u32;
        let day = self.day.min(days_in_month(year, month));
        Date { year, month, day }
    }

    pub fn get(&self, field: Field) -> Option<i64> {
        Some(match field {
            Field::Era => (self.year >= 1) as i64,
            Field::YearOfEra => {
                if self.year >= 1 {
                    self.year
                } else {
                    1 - self.year
                }
            }
            Field::Year => self.year,
            Field::QuarterOfYear => (self.month as i64 - 1) / 3 + 1,
            Field::MonthOfYear => self.month as i64,
            Field::DayOfMonth => self.day as i64,
            Field::DayOfYear => self.day_of_year(),
            Field::DayOfWeek => self.day_of_week(),
            Field::IsoWeekBasedYear => week_fields(WeekDef::ISO, *self).0,
            Field::IsoWeekOfWeekBasedYear => week_fields(WeekDef::ISO, *self).1,
            Field::WeekBasedYear(def) => week_fields(def, *self).0,
            Field::WeekOfWeekBasedYear(def) => week_fields(def, *self).1,
            Field::LocalDayOfWeek(def) => def.local_day_of_week(self.day_of_week()),
            _ => return None,
        })
    }
}

impl fmt::Display for Date {
    /// LocalDate.toString.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let y = self.year;
        if y.abs() < 1000 {
            if y < 0 {
                write!(f, "-{:04}", -y)?;
            } else {
                write!(f, "{y:04}")?;
            }
        } else if y > 9999 {
            write!(f, "+{y}")?;
        } else {
            write!(f, "{y}")?;
        }
        write!(f, "-{:02}-{:02}", self.month, self.day)
    }
}

/// A local time (LocalTime).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Time {
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub nano: u32,
}

impl Time {
    pub fn nano_of_day(&self) -> i64 {
        ((self.hour as i64 * 60 + self.minute as i64) * 60 + self.second as i64) * 1_000_000_000 + self.nano as i64
    }

    pub fn get(&self, field: Field) -> Option<i64> {
        let h = self.hour as i64;
        Some(match field {
            Field::AmPmOfDay => h / 12,
            Field::HourOfAmPm => h % 12,
            Field::ClockHourOfAmPm => {
                if h % 12 == 0 {
                    12
                } else {
                    h % 12
                }
            }
            Field::HourOfDay => h,
            Field::ClockHourOfDay => {
                if h == 0 {
                    24
                } else {
                    h
                }
            }
            Field::MinuteOfHour => self.minute as i64,
            Field::SecondOfMinute => self.second as i64,
            Field::NanoOfSecond => self.nano as i64,
            Field::MilliOfDay => self.nano_of_day() / 1_000_000,
            Field::NanoOfDay => self.nano_of_day(),
            _ => return None,
        })
    }
}

impl fmt::Display for Time {
    /// LocalTime.toString.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)?;
        if self.second > 0 || self.nano > 0 {
            write!(f, ":{:02}", self.second)?;
            if self.nano > 0 {
                if self.nano % 1_000_000 == 0 {
                    write!(f, ".{:03}", self.nano / 1_000_000)?;
                } else if self.nano % 1000 == 0 {
                    write!(f, ".{:06}", self.nano / 1000)?;
                } else {
                    write!(f, ".{:09}", self.nano)?;
                }
            }
        }
        Ok(())
    }
}

/// A week definition (WeekFields): the first day of the week (1 = Monday ...
/// 7 = Sunday) and the minimal number of days in the first week of a year.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WeekDef {
    pub first_day: u8,
    pub min_days: u8,
}

impl WeekDef {
    pub const ISO: WeekDef = WeekDef { first_day: 1, min_days: 4 };

    /// The day of the week counted from the first day (1-7).
    pub fn local_day_of_week(&self, iso_dow: i64) -> i64 {
        (iso_dow - self.first_day as i64).rem_euclid(7) + 1
    }

    fn iso_day_of_week(&self, local_dow: i64) -> i64 {
        (local_dow - 1 + self.first_day as i64 - 1).rem_euclid(7) + 1
    }

    /// The first day of week 1 of a week-based year.
    pub fn start_of_year(&self, year: i64) -> i64 {
        let jan1 = epoch_day(year, 1, 1);
        let jan1_dow = self.local_day_of_week(Date::of_epoch_day(jan1).day_of_week());
        let days_in_first = 8 - jan1_dow;
        if days_in_first >= self.min_days as i64 {
            jan1 - (jan1_dow - 1)
        } else {
            jan1 + days_in_first
        }
    }

    pub fn weeks_in_year(&self, year: i64) -> i64 {
        (self.start_of_year(year + 1) - self.start_of_year(year)) / 7
    }

    /// The date of a day of a week of a week-based year.
    pub fn date_of(&self, year: i64, week: i64, local_dow: i64) -> Date {
        Date::of_epoch_day(self.start_of_year(year) + (week - 1) * 7 + (local_dow - 1))
    }

    fn label(&self) -> String {
        format!("WeekFields[{},{}]", DAY_ENUM[self.first_day as usize - 1], self.min_days)
    }
}

/// (week-based year, week of week-based year) of a date.
pub fn week_fields(def: WeekDef, date: Date) -> (i64, i64) {
    let day = date.epoch_day();
    let mut year = date.year;
    let mut start = def.start_of_year(year);
    if day < start {
        year -= 1;
        start = def.start_of_year(year);
    } else {
        let next = def.start_of_year(year + 1);
        if day >= next {
            year += 1;
            start = next;
        }
    }
    (year, (day - start) / 7 + 1)
}

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

/// The temporal fields formatters use: ChronoField, IsoFields and the fields
/// of a WeekFields definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Era,
    YearOfEra,
    Year,
    QuarterOfYear,
    MonthOfYear,
    DayOfMonth,
    DayOfYear,
    DayOfWeek,
    AmPmOfDay,
    HourOfAmPm,
    ClockHourOfAmPm,
    HourOfDay,
    ClockHourOfDay,
    MinuteOfHour,
    SecondOfMinute,
    NanoOfSecond,
    MilliOfDay,
    NanoOfDay,
    OffsetSeconds,
    /// IsoFields.WEEK_BASED_YEAR
    IsoWeekBasedYear,
    /// IsoFields.WEEK_OF_WEEK_BASED_YEAR
    IsoWeekOfWeekBasedYear,
    /// WeekFields.weekBasedYear()
    WeekBasedYear(WeekDef),
    /// WeekFields.weekOfWeekBasedYear()
    WeekOfWeekBasedYear(WeekDef),
    /// WeekFields.dayOfWeek()
    LocalDayOfWeek(WeekDef),
}

const YEAR_MAX: i64 = 999_999_999;

impl Field {
    /// The field's toString().
    pub fn name(&self) -> String {
        match self {
            Field::Era => "Era".into(),
            Field::YearOfEra => "YearOfEra".into(),
            Field::Year => "Year".into(),
            Field::QuarterOfYear => "QuarterOfYear".into(),
            Field::MonthOfYear => "MonthOfYear".into(),
            Field::DayOfMonth => "DayOfMonth".into(),
            Field::DayOfYear => "DayOfYear".into(),
            Field::DayOfWeek => "DayOfWeek".into(),
            Field::AmPmOfDay => "AmPmOfDay".into(),
            Field::HourOfAmPm => "HourOfAmPm".into(),
            Field::ClockHourOfAmPm => "ClockHourOfAmPm".into(),
            Field::HourOfDay => "HourOfDay".into(),
            Field::ClockHourOfDay => "ClockHourOfDay".into(),
            Field::MinuteOfHour => "MinuteOfHour".into(),
            Field::SecondOfMinute => "SecondOfMinute".into(),
            Field::NanoOfSecond => "NanoOfSecond".into(),
            Field::MilliOfDay => "MilliOfDay".into(),
            Field::NanoOfDay => "NanoOfDay".into(),
            Field::OffsetSeconds => "OffsetSeconds".into(),
            Field::IsoWeekBasedYear => "WeekBasedYear".into(),
            Field::IsoWeekOfWeekBasedYear => "WeekOfWeekBasedYear".into(),
            Field::WeekBasedYear(d) => format!("WeekBasedYear[{}]", d.label()),
            Field::WeekOfWeekBasedYear(d) => format!("WeekOfWeekBasedYear[{}]", d.label()),
            Field::LocalDayOfWeek(d) => format!("DayOfWeek[{}]", d.label()),
        }
    }

    /// (minimum, smallest maximum, largest maximum)
    fn range(&self) -> (i64, i64, i64) {
        match self {
            Field::Era => (0, 1, 1),
            Field::YearOfEra => (1, YEAR_MAX, YEAR_MAX + 1),
            Field::Year | Field::IsoWeekBasedYear | Field::WeekBasedYear(_) => (-YEAR_MAX, YEAR_MAX, YEAR_MAX),
            Field::QuarterOfYear => (1, 4, 4),
            Field::MonthOfYear => (1, 12, 12),
            Field::DayOfMonth => (1, 28, 31),
            Field::DayOfYear => (1, 365, 366),
            Field::DayOfWeek | Field::LocalDayOfWeek(_) => (1, 7, 7),
            Field::AmPmOfDay => (0, 1, 1),
            Field::HourOfAmPm => (0, 11, 11),
            Field::ClockHourOfAmPm => (1, 12, 12),
            Field::HourOfDay => (0, 23, 23),
            Field::ClockHourOfDay => (1, 24, 24),
            Field::MinuteOfHour | Field::SecondOfMinute => (0, 59, 59),
            Field::NanoOfSecond => (0, 999_999_999, 999_999_999),
            Field::MilliOfDay => (0, 86_399_999, 86_399_999),
            Field::NanoOfDay => (0, 86_399_999_999_999, 86_399_999_999_999),
            Field::OffsetSeconds => (-64_800, 64_800, 64_800),
            Field::IsoWeekOfWeekBasedYear | Field::WeekOfWeekBasedYear(_) => (1, 52, 53),
        }
    }

    fn is_date_based(&self) -> bool {
        matches!(
            self,
            Field::Era
                | Field::YearOfEra
                | Field::Year
                | Field::QuarterOfYear
                | Field::MonthOfYear
                | Field::DayOfMonth
                | Field::DayOfYear
                | Field::DayOfWeek
                | Field::IsoWeekBasedYear
                | Field::IsoWeekOfWeekBasedYear
                | Field::WeekBasedYear(_)
                | Field::WeekOfWeekBasedYear(_)
                | Field::LocalDayOfWeek(_)
        )
    }
}

fn range_text(min: i64, max_small: i64, max_large: i64) -> String {
    if max_small == max_large {
        format!("{min} - {max_small}")
    } else {
        format!("{min} - {max_small}/{max_large}")
    }
}

/// ValueRange.checkValidValue: the DateTimeException message.
pub fn check_valid(field: Field, value: i64) -> Result<(), String> {
    let (min, small, large) = field.range();
    if value < min || value > large {
        return Err(format!(
            "Invalid value for {} (valid values {}): {value}",
            field.name(),
            range_text(min, small, large)
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Builder items
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignStyle {
    Normal,
    Always,
    Never,
    NotNegative,
    ExceedsPad,
}

impl SignStyle {
    fn name(&self) -> &'static str {
        match self {
            SignStyle::Normal => "NORMAL",
            SignStyle::Always => "ALWAYS",
            SignStyle::Never => "NEVER",
            SignStyle::NotNegative => "NOT_NEGATIVE",
            SignStyle::ExceedsPad => "EXCEEDS_PAD",
        }
    }

    /// Whether a parsed sign is accepted (strict: as SignStyle documents).
    fn accepts(&self, positive: bool, strict: bool, fixed_width: bool) -> bool {
        match self {
            SignStyle::Normal => !positive || !strict,
            SignStyle::Always | SignStyle::ExceedsPad => true,
            SignStyle::Never | SignStyle::NotNegative => !strict && !fixed_width,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    Full,
    FullStandalone,
    Short,
    ShortStandalone,
    Narrow,
    NarrowStandalone,
}

impl TextStyle {
    /// Every style: the texts a lenient parse tries.
    const ALL: [TextStyle; 6] = [
        TextStyle::Full,
        TextStyle::FullStandalone,
        TextStyle::Short,
        TextStyle::ShortStandalone,
        TextStyle::Narrow,
        TextStyle::NarrowStandalone,
    ];

    fn name(&self) -> &'static str {
        match self {
            TextStyle::Full => "FULL",
            TextStyle::FullStandalone => "FULL_STANDALONE",
            TextStyle::Short => "SHORT",
            TextStyle::ShortStandalone => "SHORT_STANDALONE",
            TextStyle::Narrow => "NARROW",
            TextStyle::NarrowStandalone => "NARROW_STANDALONE",
        }
    }

    /// The style a standalone pattern letter (`L`, `q`, `c`) asks for.
    fn standalone(self) -> TextStyle {
        match self {
            TextStyle::Full | TextStyle::FullStandalone => TextStyle::FullStandalone,
            TextStyle::Short | TextStyle::ShortStandalone => TextStyle::ShortStandalone,
            TextStyle::Narrow | TextStyle::NarrowStandalone => TextStyle::NarrowStandalone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolverStyle {
    Strict,
    /// the default of ofPattern and toFormatter
    Smart,
    Lenient,
}

/// The localized week fields of the `Y`, `w` and `e`/`c` pattern letters:
/// which WeekFields they use depends on the formatter's locale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeekLetter {
    Year,
    Week,
    Day,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldRef {
    Fixed(Field),
    Localized(WeekLetter),
}

impl FieldRef {
    fn field(&self, week: WeekDef) -> Field {
        match self {
            FieldRef::Fixed(f) => *f,
            FieldRef::Localized(WeekLetter::Year) => Field::WeekBasedYear(week),
            FieldRef::Localized(WeekLetter::Week) => Field::WeekOfWeekBasedYear(week),
            FieldRef::Localized(WeekLetter::Day) => Field::LocalDayOfWeek(week),
        }
    }

    fn name(&self) -> String {
        match self {
            FieldRef::Fixed(f) => f.name(),
            FieldRef::Localized(WeekLetter::Year) => "WeekBasedYear".into(),
            FieldRef::Localized(WeekLetter::Week) => "WeekOfWeekBasedYear".into(),
            FieldRef::Localized(WeekLetter::Day) => "DayOfWeek".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Number {
    field: FieldRef,
    min: usize,
    max: usize,
    sign: SignStyle,
    /// appendValueReduced: the base value
    base: Option<i64>,
    /// digits reserved for the fixed-width values that follow (adjacent
    /// value parsing)
    subsequent: usize,
}

impl Number {
    fn is_fixed(&self) -> bool {
        self.min == self.max && self.sign == SignStyle::NotNegative
    }
}

/// An offset pattern of appendOffset ("+HH", "+HH:mm", "+HHMMss", ...):
/// minutes and seconds absent, optional (lower case) or mandatory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    No,
    Optional,
    Mandatory,
}

#[derive(Clone, Debug, PartialEq)]
struct OffsetPattern {
    text: &'static str,
    colon: bool,
    minutes: Part,
    seconds: Part,
}

const OFFSET_PATTERNS: [&str; 11] =
    ["+HH", "+HHmm", "+HH:mm", "+HHMM", "+HH:MM", "+HHMMss", "+HH:MM:ss", "+HHMMSS", "+HH:MM:SS", "+HHmmss", "+HH:mm:ss"];

impl OffsetPattern {
    fn of(pattern: &str) -> Result<OffsetPattern, String> {
        let text = OFFSET_PATTERNS
            .iter()
            .find(|p| **p == pattern)
            .ok_or_else(|| format!("Invalid zone offset pattern: {pattern}"))?;
        let rest = &text[3..].replace(':', "");
        let part = |s: &str| match s {
            "" => Part::No,
            s if s.chars().all(|c| c.is_ascii_lowercase()) => Part::Optional,
            _ => Part::Mandatory,
        };
        Ok(OffsetPattern {
            text,
            colon: text.contains(':'),
            minutes: part(rest.get(0..2).unwrap_or("")),
            seconds: part(rest.get(2..4).unwrap_or("")),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Value(Number),
    Fraction { field: Field, min: usize, max: usize, decimal_point: bool },
    Char(char),
    Str(String),
    Text { field: FieldRef, style: TextStyle },
    Offset { pattern: OffsetPattern, no_offset: String },
    ZoneId { zone_or_offset: bool },
    Composite { items: Vec<Item>, optional: bool },
    CaseSensitive(bool),
    Strict(bool),
    Default { field: Field, value: i64 },
}

/// The locales this port formats with: Locale.ROOT, and the languages
/// English, French and German without a country. All have a week that
/// starts on Sunday with a first week of one day: what `Y`, `w` and `e` do
/// with each locale on a 9.6.0 node (whose JVM gives a locale without a
/// country the week data of the United States).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    Root,
    English,
    /// en_US: English's texts and the United States' week data
    EnglishUs,
    French,
    German,
}

impl Locale {
    /// WeekFields.of(locale), as the JDK's CLDR data defines it.
    pub fn week_def(&self) -> WeekDef {
        match self {
            Locale::Root | Locale::English | Locale::EnglishUs | Locale::French | Locale::German => {
                WeekDef { first_day: 7, min_days: 1 }
            }
        }
    }

    /// The locale whose texts this one prints (a country's locale prints
    /// its language's).
    fn language(self) -> Locale {
        match self {
            Locale::EnglishUs => Locale::English,
            l => l,
        }
    }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

struct Level {
    items: Vec<Item>,
    /// the active variable-width value adjacent fixed-width values attach to
    value_index: Option<usize>,
}

impl Level {
    fn new() -> Level {
        Level { items: Vec::new(), value_index: None }
    }
}

/// DateTimeFormatterBuilder.
pub struct Builder {
    levels: Vec<Level>,
}

impl Default for Builder {
    fn default() -> Self {
        Builder::new()
    }
}

impl Builder {
    pub fn new() -> Builder {
        Builder { levels: vec![Level::new()] }
    }

    fn level(&mut self) -> &mut Level {
        self.levels.last_mut().expect("a level")
    }

    fn push(&mut self, item: Item) -> &mut Builder {
        let level = self.level();
        level.items.push(item);
        level.value_index = None;
        self
    }

    /// appendValue(pp): adjacent value parsing. A fixed-width value after an
    /// active value adds its width to the digits the active one leaves; a
    /// variable-width value becomes the new active value.
    fn push_value(&mut self, n: Number, fixed: bool) -> &mut Builder {
        let level = self.level();
        match level.value_index {
            Some(i) if fixed => {
                if let Item::Value(active) = &mut level.items[i] {
                    active.subsequent += n.max;
                }
                level.items.push(Item::Value(n));
            }
            _ => {
                level.items.push(Item::Value(n));
                level.value_index = Some(level.items.len() - 1);
            }
        }
        self
    }

    /// appendValue(field): 1 to 19 digits, SignStyle.NORMAL.
    pub fn value(&mut self, field: Field) -> &mut Builder {
        self.value_range(field, 1, 19, SignStyle::Normal)
    }

    /// appendValue(field, width): exactly `width` digits.
    pub fn value_fixed(&mut self, field: Field, width: usize) -> &mut Builder {
        let n = Number { field: FieldRef::Fixed(field), min: width, max: width, sign: SignStyle::NotNegative, base: None, subsequent: 0 };
        self.push_value(n, true)
    }

    /// appendValue(field, minWidth, maxWidth, signStyle).
    pub fn value_range(&mut self, field: Field, min: usize, max: usize, sign: SignStyle) -> &mut Builder {
        self.number(FieldRef::Fixed(field), min, max, sign)
    }

    fn number(&mut self, field: FieldRef, min: usize, max: usize, sign: SignStyle) -> &mut Builder {
        let n = Number { field, min, max, sign, base: None, subsequent: 0 };
        let fixed = n.is_fixed();
        self.push_value(n, fixed)
    }

    /// appendValueReduced(field, width, maxWidth, baseValue).
    pub fn value_reduced(&mut self, field: Field, width: usize, max: usize, base: i64) -> &mut Builder {
        self.reduced(FieldRef::Fixed(field), width, max, base)
    }

    fn reduced(&mut self, field: FieldRef, width: usize, max: usize, base: i64) -> &mut Builder {
        let n = Number { field, min: width, max, sign: SignStyle::NotNegative, base: Some(base), subsequent: 0 };
        let fixed = width == max;
        self.push_value(n, fixed)
    }

    /// appendFraction(field, minWidth, maxWidth, decimalPoint); a fixed
    /// width without a decimal point takes part in adjacent value parsing.
    pub fn fraction(&mut self, field: Field, min: usize, max: usize, decimal_point: bool) -> &mut Builder {
        let item = Item::Fraction { field, min, max, decimal_point };
        if min == max && !decimal_point {
            let level = self.level();
            match level.value_index {
                Some(i) => {
                    if let Item::Value(active) = &mut level.items[i] {
                        active.subsequent += max;
                    }
                    level.items.push(item);
                }
                None => {
                    level.items.push(item);
                    level.value_index = None;
                }
            }
            self
        } else {
            self.push(item)
        }
    }

    pub fn literal_char(&mut self, c: char) -> &mut Builder {
        self.push(Item::Char(c))
    }

    pub fn literal(&mut self, s: &str) -> &mut Builder {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (None, _) => self,
            (Some(c), None) => self.push(Item::Char(c)),
            _ => self.push(Item::Str(s.to_string())),
        }
    }

    pub fn text(&mut self, field: Field, style: TextStyle) -> &mut Builder {
        self.push(Item::Text { field: FieldRef::Fixed(field), style })
    }

    /// appendOffset(pattern, noOffsetText).
    pub fn offset(&mut self, pattern: &str, no_offset: &str) -> &mut Builder {
        let pattern = OffsetPattern::of(pattern).expect("a known offset pattern");
        self.push(Item::Offset { pattern, no_offset: no_offset.to_string() })
    }

    /// appendZoneId(): a zone id or an offset.
    pub fn zone_id(&mut self) -> &mut Builder {
        self.push(Item::ZoneId { zone_or_offset: false })
    }

    /// appendZoneOrOffsetId().
    pub fn zone_or_offset_id(&mut self) -> &mut Builder {
        self.push(Item::ZoneId { zone_or_offset: true })
    }

    pub fn optional_start(&mut self) -> &mut Builder {
        self.levels.push(Level::new());
        self
    }

    pub fn optional_end(&mut self) -> &mut Builder {
        if self.levels.len() > 1 {
            let level = self.levels.pop().expect("an optional level");
            if level.items.is_empty() {
                self.level().value_index = None;
            } else {
                self.push(Item::Composite { items: level.items, optional: true });
            }
        }
        self
    }

    pub fn parse_case_insensitive(&mut self) -> &mut Builder {
        self.push(Item::CaseSensitive(false))
    }

    pub fn parse_strict(&mut self) -> &mut Builder {
        self.push(Item::Strict(true))
    }

    /// parseDefaulting(field, value).
    pub fn default_value(&mut self, field: Field, value: i64) -> &mut Builder {
        self.push(Item::Default { field, value })
    }

    /// append(formatter).
    pub fn append(&mut self, f: &Formatter) -> &mut Builder {
        self.push(Item::Composite { items: f.items.clone(), optional: false })
    }

    /// appendPattern(pattern); the error is IllegalArgumentException's
    /// message, or `Unsupported` for letters this port does not implement.
    pub fn pattern(&mut self, pattern: &str) -> Result<&mut Builder, PatternError> {
        compile_pattern(self, pattern)?;
        Ok(self)
    }

    /// toFormatter(locale).withResolverStyle(style): open optional sections
    /// close.
    pub fn build(&mut self, style: ResolverStyle) -> Formatter {
        while self.levels.len() > 1 {
            self.optional_end();
        }
        let items = std::mem::take(&mut self.level().items);
        Formatter { items, resolver: style, locale: Locale::Root }
    }
}

/// Why appendPattern rejected a pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum PatternError {
    /// IllegalArgumentException: the message
    Invalid(String),
    /// valid for Java, not implemented here
    Unsupported(String),
}

fn compile_pattern(b: &mut Builder, pattern: &str) -> Result<(), PatternError> {
    let chars: Vec<char> = pattern.chars().collect();
    let invalid = |m: String| Err(PatternError::Invalid(m));
    let unsupported =
        |what: &str| Err(PatternError::Unsupported(format!("{what} in date format [{pattern}] is not supported yet")));
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() {
            let mut n = 1;
            while i + n < chars.len() && chars[i + n] == c {
                n += 1;
            }
            i += n;
            let too_many = || PatternError::Invalid(format!("Too many pattern letters: {c}"));
            let at_most = |max: usize| if n > max { Err(too_many()) } else { Ok(()) };
            let field = |c: char| match c {
                'd' => Field::DayOfMonth,
                'h' => Field::ClockHourOfAmPm,
                'H' => Field::HourOfDay,
                'k' => Field::ClockHourOfDay,
                'K' => Field::HourOfAmPm,
                'm' => Field::MinuteOfHour,
                _ => Field::SecondOfMinute,
            };
            // appendPattern: `L`, `q` and `c` ask for the standalone texts
            let standalone = |s: TextStyle| if matches!(c, 'L' | 'q' | 'c') { s.standalone() } else { s };
            match c {
                'p' => return unsupported("the pad modifier 'p'"),
                'u' | 'y' => {
                    let f = if c == 'u' { Field::Year } else { Field::YearOfEra };
                    match n {
                        2 => {
                            b.value_reduced(f, 2, 2, 2000);
                        }
                        1 | 3 => {
                            b.value_range(f, n, 19, SignStyle::Normal);
                        }
                        n if n <= 19 => {
                            b.value_range(f, n, 19, SignStyle::ExceedsPad);
                        }
                        n => return invalid(format!("The minimum width must be from 1 to 19 inclusive but was {n}")),
                    }
                }
                'Y' => match n {
                    2 => {
                        b.reduced(FieldRef::Localized(WeekLetter::Year), 2, 2, 2000);
                    }
                    1 | 3 => {
                        b.number(FieldRef::Localized(WeekLetter::Year), n, 19, SignStyle::Normal);
                    }
                    n if n <= 19 => {
                        b.number(FieldRef::Localized(WeekLetter::Year), n, 19, SignStyle::ExceedsPad);
                    }
                    n => return invalid(format!("The minimum width must be from 1 to 19 inclusive but was {n}")),
                },
                'M' | 'L' => match n {
                    1 => {
                        b.value(Field::MonthOfYear);
                    }
                    2 => {
                        b.value_fixed(Field::MonthOfYear, 2);
                    }
                    3 => {
                        b.text(Field::MonthOfYear, standalone(TextStyle::Short));
                    }
                    4 => {
                        b.text(Field::MonthOfYear, standalone(TextStyle::Full));
                    }
                    5 => {
                        b.text(Field::MonthOfYear, standalone(TextStyle::Narrow));
                    }
                    _ => return Err(too_many()),
                },
                'Q' | 'q' => match n {
                    1 => {
                        b.value(Field::QuarterOfYear);
                    }
                    2 => {
                        b.value_fixed(Field::QuarterOfYear, 2);
                    }
                    3 => {
                        b.text(Field::QuarterOfYear, standalone(TextStyle::Short));
                    }
                    4 => {
                        b.text(Field::QuarterOfYear, standalone(TextStyle::Full));
                    }
                    5 => {
                        b.text(Field::QuarterOfYear, standalone(TextStyle::Narrow));
                    }
                    _ => return Err(too_many()),
                },
                'd' | 'h' | 'H' | 'k' | 'K' | 'm' | 's' => {
                    at_most(2)?;
                    if n == 1 {
                        b.value(field(c));
                    } else {
                        b.value_fixed(field(c), 2);
                    }
                }
                'D' => match n {
                    1 => {
                        b.value(Field::DayOfYear);
                    }
                    2 => {
                        b.value_range(Field::DayOfYear, 2, 3, SignStyle::NotNegative);
                    }
                    3 => {
                        b.value_fixed(Field::DayOfYear, 3);
                    }
                    _ => return Err(too_many()),
                },
                'E' => match n {
                    1..=3 => {
                        b.text(Field::DayOfWeek, TextStyle::Short);
                    }
                    4 => {
                        b.text(Field::DayOfWeek, TextStyle::Full);
                    }
                    5 => {
                        b.text(Field::DayOfWeek, TextStyle::Narrow);
                    }
                    _ => return Err(too_many()),
                },
                'e' | 'c' => match n {
                    2 if c == 'c' => return invalid("Invalid pattern \"cc\"".into()),
                    1 | 2 => {
                        b.number(FieldRef::Localized(WeekLetter::Day), n, 2, SignStyle::NotNegative);
                    }
                    3 => {
                        b.text(Field::DayOfWeek, standalone(TextStyle::Short));
                    }
                    4 => {
                        b.text(Field::DayOfWeek, standalone(TextStyle::Full));
                    }
                    5 => {
                        b.text(Field::DayOfWeek, standalone(TextStyle::Narrow));
                    }
                    _ => return Err(too_many()),
                },
                'w' => {
                    at_most(2)?;
                    b.number(FieldRef::Localized(WeekLetter::Week), n, 2, SignStyle::NotNegative);
                }
                'a' => {
                    at_most(1)?;
                    b.text(Field::AmPmOfDay, TextStyle::Short);
                }
                'G' => match n {
                    1..=3 => {
                        b.text(Field::Era, TextStyle::Short);
                    }
                    4 => {
                        b.text(Field::Era, TextStyle::Full);
                    }
                    5 => {
                        b.text(Field::Era, TextStyle::Narrow);
                    }
                    _ => return Err(too_many()),
                },
                'S' => {
                    if n > 9 {
                        return invalid(format!("Minimum width must be from 0 to 9 inclusive but was {n}"));
                    }
                    b.fraction(Field::NanoOfSecond, n, n, false);
                }
                'n' | 'N' | 'A' => {
                    if n > 19 {
                        return invalid(format!("The minimum width must be from 1 to 19 inclusive but was {n}"));
                    }
                    let f = match c {
                        'n' => Field::NanoOfSecond,
                        'N' => Field::NanoOfDay,
                        _ => Field::MilliOfDay,
                    };
                    b.value_range(f, n, 19, SignStyle::NotNegative);
                }
                'V' => {
                    if n != 2 {
                        return invalid("Pattern letter count must be 2: V".into());
                    }
                    b.zone_id();
                }
                'X' | 'x' => {
                    at_most(5)?;
                    let p = ["+HHmm", "+HHMM", "+HH:MM", "+HHMMss", "+HH:MM:ss"][n - 1];
                    let zero = if c == 'X' { "Z" } else { ["+00", "+0000", "+00:00", "+0000", "+00:00"][n - 1] };
                    b.offset(p, zero);
                }
                'Z' => match n {
                    1..=3 => {
                        b.offset("+HHMM", "+0000");
                    }
                    4 => return unsupported("the localized offset 'ZZZZ'"),
                    5 => {
                        b.offset("+HH:MM:ss", "Z");
                    }
                    _ => return Err(too_many()),
                },
                'O' => {
                    if n != 1 && n != 4 {
                        return invalid("Pattern letter count must be 1 or 4: O".into());
                    }
                    return unsupported("the localized offset 'O'");
                }
                'z' => {
                    at_most(4)?;
                    return unsupported("time zone names ('z')");
                }
                'v' => {
                    if n != 1 && n != 4 {
                        return invalid("Wrong number of pattern letters: v".into());
                    }
                    return unsupported("generic time zone names ('v')");
                }
                'W' | 'F' | 'g' | 'B' => return unsupported(&format!("the pattern letter '{c}'")),
                _ => return invalid(format!("Unknown pattern letter: {c}")),
            }
        } else if c == '\'' {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                i += 1;
            }
            if i >= chars.len() {
                return invalid(format!("Pattern ends with an incomplete string literal: {pattern}"));
            }
            let s: String = chars[start + 1..i].iter().collect();
            if s.is_empty() {
                b.literal_char('\'');
            } else {
                b.literal(&s.replace("''", "'"));
            }
            i += 1;
        } else {
            match c {
                '[' => {
                    b.optional_start();
                }
                ']' => {
                    if b.levels.len() < 2 {
                        return invalid("Pattern invalid as it contains ] without previous [".into());
                    }
                    b.optional_end();
                }
                '{' | '}' | '#' => return invalid(format!("Pattern includes reserved character: '{c}'")),
                _ => {
                    b.literal_char(c);
                }
            }
            i += 1;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Texts: Locale.ROOT, English, French and German, as a 9.6.0 node's JVM
// (its CLDR locale data) prints and parses them
// ---------------------------------------------------------------------------

const MONTHS_FULL: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const MONTHS_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_NARROW: [&str; 12] = ["J", "F", "M", "A", "M", "J", "J", "A", "S", "O", "N", "D"];
const MONTHS_NUMERIC: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12"];
const DAYS_FULL: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAYS_NARROW: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
const QUARTERS_FULL: [&str; 4] = ["1st quarter", "2nd quarter", "3rd quarter", "4th quarter"];
const QUARTERS_SHORT: [&str; 4] = ["Q1", "Q2", "Q3", "Q4"];
const QUARTERS_NUMERIC: [&str; 4] = ["1", "2", "3", "4"];
const AM_PM: [&str; 2] = ["AM", "PM"];

const FR_MONTHS_FULL: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre",
    "décembre",
];
const FR_MONTHS_SHORT: [&str; 12] =
    ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
const FR_DAYS_FULL: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
const FR_DAYS_SHORT: [&str; 7] = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];
const FR_DAYS_NARROW: [&str; 7] = ["L", "M", "M", "J", "V", "S", "D"];
const FR_QUARTERS_FULL: [&str; 4] = ["1er trimestre", "2e trimestre", "3e trimestre", "4e trimestre"];
const FR_QUARTERS_SHORT: [&str; 4] = ["T1", "T2", "T3", "T4"];

const DE_MONTHS_FULL: [&str; 12] = [
    "Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November",
    "Dezember",
];
const DE_MONTHS_SHORT: [&str; 12] =
    ["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."];
const DE_MONTHS_SHORT_STANDALONE: [&str; 12] =
    ["Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez"];
const DE_DAYS_FULL: [&str; 7] = ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"];
const DE_DAYS_SHORT: [&str; 7] = ["Mo.", "Di.", "Mi.", "Do.", "Fr.", "Sa.", "So."];
const DE_DAYS_SHORT_STANDALONE: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
const DE_DAYS_NARROW: [&str; 7] = ["M", "D", "M", "D", "F", "S", "S"];
const DE_QUARTERS_FULL: [&str; 4] = ["1. Quartal", "2. Quartal", "3. Quartal", "4. Quartal"];

/// The text of `value` of `field` (a day of the week, a month) in
/// `style` and `locale`, as DateTimeFormatterBuilder.appendText prints it;
/// None where the locale has no text for it (the value is printed).
pub fn display_text(locale: Locale, field: Field, style: TextStyle, value: i64) -> Option<&'static str> {
    let (texts, first) = texts(locale, field, style)?;
    usize::try_from(value - first).ok().and_then(|i| texts.get(i)).copied()
}

/// The texts of `field` in `style` and `locale`, and the value of the
/// first text. Locale.ROOT has no full texts (its full style prints the
/// abbreviated ones), prints narrow months and abbreviated standalone
/// quarters as numbers, and has the eras BCE and CE in every style.
fn texts(locale: Locale, field: Field, style: TextStyle) -> Option<(&'static [&'static str], i64)> {
    use Locale::{English, French, German, Root};
    use TextStyle::*;
    Some(match (locale.language(), field, style) {
        (English, Field::AmPmOfDay, Narrow | NarrowStandalone) => (&["a", "p"], 0),
        (_, Field::AmPmOfDay, _) => (&AM_PM, 0),

        (English, Field::MonthOfYear, Full | FullStandalone) => (&MONTHS_FULL, 1),
        (English | Root, Field::MonthOfYear, Short | ShortStandalone) => (&MONTHS_SHORT, 1),
        (English, Field::MonthOfYear, Narrow | NarrowStandalone) => (&MONTHS_NARROW, 1),
        (English, Field::DayOfWeek, Full | FullStandalone) => (&DAYS_FULL, 1),
        (English | Root, Field::DayOfWeek, Short | ShortStandalone) => (&DAYS_SHORT, 1),
        (English | Root, Field::DayOfWeek, Narrow | NarrowStandalone) => (&DAYS_NARROW, 1),
        (English, Field::Era, Full | FullStandalone) => (&["Before Christ", "Anno Domini"], 0),
        (English, Field::Era, Short | ShortStandalone) => (&["BC", "AD"], 0),
        (English, Field::Era, Narrow | NarrowStandalone) => (&["B", "A"], 0),
        (English, Field::QuarterOfYear, Full | FullStandalone) => (&QUARTERS_FULL, 1),
        (English, Field::QuarterOfYear, Short | ShortStandalone) => (&QUARTERS_SHORT, 1),
        (English, Field::QuarterOfYear, Narrow | NarrowStandalone) => (&QUARTERS_NUMERIC, 1),

        (Root, Field::MonthOfYear, Full | FullStandalone) => (&MONTHS_SHORT, 1),
        (Root, Field::MonthOfYear, Narrow | NarrowStandalone) => (&MONTHS_NUMERIC, 1),
        (Root, Field::DayOfWeek, Full | FullStandalone) => (&DAYS_SHORT, 1),
        (Root, Field::Era, _) => (&["BCE", "CE"], 0),
        (Root, Field::QuarterOfYear, Full | FullStandalone | Short) => (&QUARTERS_SHORT, 1),
        (Root, Field::QuarterOfYear, ShortStandalone | Narrow | NarrowStandalone) => (&QUARTERS_NUMERIC, 1),

        (French, Field::MonthOfYear, Full | FullStandalone) => (&FR_MONTHS_FULL, 1),
        (French, Field::MonthOfYear, Short | ShortStandalone) => (&FR_MONTHS_SHORT, 1),
        (French, Field::MonthOfYear, Narrow | NarrowStandalone) => (&MONTHS_NARROW, 1),
        (French, Field::DayOfWeek, Full | FullStandalone) => (&FR_DAYS_FULL, 1),
        (French, Field::DayOfWeek, Short | ShortStandalone) => (&FR_DAYS_SHORT, 1),
        (French, Field::DayOfWeek, Narrow | NarrowStandalone) => (&FR_DAYS_NARROW, 1),
        (French, Field::Era, Full | FullStandalone) => (&["avant Jésus-Christ", "après Jésus-Christ"], 0),
        (French, Field::Era, _) => (&["av. J.-C.", "ap. J.-C."], 0),
        (French, Field::QuarterOfYear, Full | FullStandalone) => (&FR_QUARTERS_FULL, 1),
        (French, Field::QuarterOfYear, Short | ShortStandalone) => (&FR_QUARTERS_SHORT, 1),
        (French, Field::QuarterOfYear, Narrow | NarrowStandalone) => (&QUARTERS_NUMERIC, 1),

        (German, Field::MonthOfYear, Full | FullStandalone) => (&DE_MONTHS_FULL, 1),
        (German, Field::MonthOfYear, Short) => (&DE_MONTHS_SHORT, 1),
        (German, Field::MonthOfYear, ShortStandalone) => (&DE_MONTHS_SHORT_STANDALONE, 1),
        (German, Field::MonthOfYear, Narrow | NarrowStandalone) => (&MONTHS_NARROW, 1),
        (German, Field::DayOfWeek, Full | FullStandalone) => (&DE_DAYS_FULL, 1),
        (German, Field::DayOfWeek, Short) => (&DE_DAYS_SHORT, 1),
        (German, Field::DayOfWeek, ShortStandalone) => (&DE_DAYS_SHORT_STANDALONE, 1),
        (German, Field::DayOfWeek, Narrow | NarrowStandalone) => (&DE_DAYS_NARROW, 1),
        (German, Field::Era, _) => (&["v. Chr.", "n. Chr."], 0),
        (German, Field::QuarterOfYear, Full | FullStandalone) => (&DE_QUARTERS_FULL, 1),
        (German, Field::QuarterOfYear, Short | ShortStandalone) => (&QUARTERS_SHORT, 1),
        (German, Field::QuarterOfYear, Narrow | NarrowStandalone) => (&QUARTERS_NUMERIC, 1),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// A parsed zone: a ZoneOffset, or a ZoneId with fixed rules ("UTC",
/// "GMT+01:00").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    /// None for a ZoneOffset
    pub id: Option<String>,
    pub offset: i32,
}

impl Zone {
    pub fn offset(seconds: i32) -> Zone {
        Zone { id: None, offset: seconds }
    }

    /// ZoneOffset.getId / ZoneId.getId
    pub fn id(&self) -> String {
        match &self.id {
            Some(id) => id.clone(),
            None => offset_id(self.offset),
        }
    }
}

/// A ZoneId as a date histogram or a range holds it: a fixed offset (a
/// ZoneOffset, or an id whose rules are one offset, such as "UTC" or
/// "Etc/GMT+5"), or a region of the tz database with its rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeZone {
    /// the offset in seconds
    Fixed(i32),
    Region(&'static crate::tz::Region),
}

impl TimeZone {
    pub const UTC: TimeZone = TimeZone::Fixed(0);

    /// ZoneId.of(text) (no normalization): None where it throws a
    /// DateTimeException.
    pub fn of(text: &str) -> Option<TimeZone> {
        match zone_id_of(text) {
            Ok(Some(zone)) => Some(TimeZone::Fixed(zone.offset)),
            Ok(None) => None,
            Err(_) => crate::tz::region(text).map(TimeZone::Region),
        }
    }

    /// ZoneRules.getOffset(Instant) of an instant in milliseconds: the
    /// offset in seconds.
    pub fn offset_at_millis(&self, millis: i64) -> i32 {
        match self {
            TimeZone::Fixed(offset) => *offset,
            TimeZone::Region(r) => r.rules.offset_at(millis.div_euclid(1000)),
        }
    }

    /// ZoneRules.getOffset(Instant) of an epoch second.
    pub fn offset_at_second(&self, epoch_second: i64) -> i32 {
        match self {
            TimeZone::Fixed(offset) => *offset,
            TimeZone::Region(r) => r.rules.offset_at(epoch_second),
        }
    }

    /// ZonedDateTime.ofLocal(local, zone, preferredOffset): a local
    /// date-time (seconds since the epoch read as UTC) and the offset it
    /// takes. Where the local time occurs twice the preferred offset is
    /// kept if it is one of the two, else the earlier instant's; a local
    /// time a gap skips moves later by the length of the gap.
    pub fn resolve_local(&self, local: i64, preferred: Option<i32>) -> (i64, i32) {
        use crate::tz::ValidOffsets;
        match self {
            TimeZone::Fixed(offset) => (local, *offset),
            TimeZone::Region(r) => match r.rules.valid_offsets(local) {
                ValidOffsets::One(offset) => (local, offset),
                ValidOffsets::Overlap(t) => match preferred {
                    Some(p) if p == t.before || p == t.after => (local, p),
                    _ => (local, t.before),
                },
                ValidOffsets::Gap(t) => (local + (t.after - t.before) as i64, t.after),
            },
        }
    }

    /// The offset when the rules have only one (ZoneRules.isFixedOffset).
    pub fn fixed_offset(&self) -> Option<i32> {
        match self {
            TimeZone::Fixed(offset) => Some(*offset),
            TimeZone::Region(r) => r.rules.fixed_offset(),
        }
    }

    /// The region's id, None for a fixed offset.
    pub fn region_id(&self) -> Option<&'static str> {
        match self {
            TimeZone::Fixed(_) => None,
            TimeZone::Region(r) => Some(r.id),
        }
    }

    /// ZoneId.getId / toString of a region; of an offset, ZoneOffset's
    pub fn id(&self) -> String {
        match self {
            TimeZone::Fixed(offset) => offset_id(*offset),
            TimeZone::Region(r) => r.id.to_string(),
        }
    }
}

/// ZoneOffset.getId: "Z", "+01:00", "-05:30:15".
pub fn offset_id(total: i32) -> String {
    if total == 0 {
        return "Z".into();
    }
    let abs = total.unsigned_abs();
    let (h, m, s) = (abs / 3600, abs / 60 % 60, abs % 60);
    let sign = if total < 0 { '-' } else { '+' };
    if s == 0 {
        format!("{sign}{h:02}:{m:02}")
    } else {
        format!("{sign}{h:02}:{m:02}:{s:02}")
    }
}

#[derive(Debug)]
enum Fail {
    /// the error index
    At(usize),
    /// valid input this port cannot interpret
    Unsupported(String),
}

#[derive(Clone)]
struct State {
    fields: BTreeMap<Field, i64>,
    zone: Option<Zone>,
}

struct Ctx<'a> {
    text: &'a [char],
    case_sensitive: bool,
    strict: bool,
    week: WeekDef,
    locale: Locale,
    state: State,
}

impl Ctx<'_> {
    fn char_eq(&self, a: char, b: char) -> bool {
        a == b
            || (!self.case_sensitive
                && (a.to_uppercase().eq(b.to_uppercase()) || a.to_lowercase().eq(b.to_lowercase())))
    }

    fn matches(&self, pos: usize, s: &str) -> bool {
        let mut p = pos;
        for c in s.chars() {
            match self.text.get(p) {
                Some(&t) if self.char_eq(t, c) => p += 1,
                _ => return false,
            }
        }
        true
    }

    fn digit(&self, pos: usize) -> Option<u32> {
        self.text.get(pos).and_then(|c| c.to_digit(10).filter(|_| c.is_ascii_digit()))
    }

    /// DateTimeParseContext.setParsedField: a second, different value for a
    /// field is an error at `start`.
    fn set(&mut self, field: Field, value: i64, start: usize, end: usize) -> Result<usize, Fail> {
        match self.state.fields.insert(field, value) {
            Some(old) if old != value => Err(Fail::At(start)),
            _ => Ok(end),
        }
    }
}

impl Item {
    fn parse(&self, ctx: &mut Ctx, pos: usize) -> Result<usize, Fail> {
        let len = ctx.text.len();
        match self {
            Item::Composite { items, optional } => {
                if *optional {
                    let saved = ctx.state.clone();
                    let mut p = pos;
                    for item in items {
                        match item.parse(ctx, p) {
                            Ok(next) => p = next,
                            Err(Fail::At(_)) => {
                                ctx.state = saved;
                                return Ok(pos);
                            }
                            Err(e) => return Err(e),
                        }
                    }
                    Ok(p)
                } else {
                    let mut p = pos;
                    for item in items {
                        p = item.parse(ctx, p)?;
                    }
                    Ok(p)
                }
            }
            Item::Char(c) => {
                if pos < len && ctx.char_eq(ctx.text[pos], *c) {
                    Ok(pos + 1)
                } else {
                    Err(Fail::At(pos))
                }
            }
            Item::Str(s) => {
                if ctx.matches(pos, s) {
                    Ok(pos + s.chars().count())
                } else {
                    Err(Fail::At(pos))
                }
            }
            Item::CaseSensitive(v) => {
                ctx.case_sensitive = *v;
                Ok(pos)
            }
            Item::Strict(v) => {
                ctx.strict = *v;
                Ok(pos)
            }
            Item::Default { field, value } => {
                ctx.state.fields.entry(*field).or_insert(*value);
                Ok(pos)
            }
            Item::Value(n) => parse_number(n, ctx, pos),
            Item::Fraction { field, min, max, decimal_point } => {
                parse_fraction(*field, *min, *max, *decimal_point, ctx, pos)
            }
            Item::Text { field, style } => {
                let field = field.field(ctx.week);
                let styles: &[TextStyle] =
                    if ctx.strict { std::slice::from_ref(style) } else { &TextStyle::ALL };
                let mut candidates: Vec<(&str, i64)> = Vec::new();
                for s in styles {
                    if let Some((names, first)) = texts(ctx.locale, field, *s) {
                        candidates.extend(names.iter().enumerate().map(|(i, n)| (*n, first + i as i64)));
                    }
                }
                candidates.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
                for (name, value) in candidates {
                    if ctx.matches(pos, name) {
                        return ctx.set(field, value, pos, pos + name.chars().count());
                    }
                }
                if ctx.strict {
                    return Err(Fail::At(pos));
                }
                let n = Number { field: FieldRef::Fixed(field), min: 1, max: 19, sign: SignStyle::Normal, base: None, subsequent: 0 };
                parse_number(&n, ctx, pos)
            }
            Item::Offset { pattern, no_offset } => parse_offset(pattern, no_offset, ctx, pos),
            Item::ZoneId { .. } => parse_zone_id(ctx, pos),
        }
    }
}

fn parse_number(n: &Number, ctx: &mut Ctx, pos: usize) -> Result<usize, Fail> {
    let len = ctx.text.len();
    if pos >= len {
        return Err(Fail::At(pos));
    }
    let field = n.field.field(ctx.week);
    let (eff_min, eff_max) = if ctx.strict { (n.min, n.max) } else { (1, 9.max(n.max.min(19))) };
    let mut p = pos;
    let (mut positive, mut negative) = (false, false);
    match ctx.text[p] {
        '+' => {
            if !n.sign.accepts(true, ctx.strict, n.min == n.max) {
                return Err(Fail::At(p));
            }
            positive = true;
            p += 1;
        }
        '-' => {
            if !n.sign.accepts(false, ctx.strict, n.min == n.max) {
                return Err(Fail::At(p));
            }
            negative = true;
            p += 1;
        }
        _ => {
            if n.sign == SignStyle::Always && ctx.strict {
                return Err(Fail::At(p));
            }
        }
    }
    let start = p;
    if start + eff_min > len {
        return Err(Fail::At(start));
    }
    let mut max_width = eff_max + n.subsequent;
    let mut count;
    let mut pass = 0;
    loop {
        count = 0;
        while count < max_width && start + count < len {
            if ctx.digit(start + count).is_none() {
                break;
            }
            count += 1;
        }
        if count < eff_min {
            return Err(Fail::At(start));
        }
        if pass == 0 && n.subsequent > 0 {
            max_width = eff_min.max(count.saturating_sub(n.subsequent));
            pass = 1;
            continue;
        }
        break;
    }
    // a value beyond 63 bits drops its last digits
    let mut digits: Vec<u32> = (0..count).map(|i| ctx.digit(start + i).unwrap_or(0)).collect();
    let mut value: i128;
    loop {
        value = digits.iter().fold(0i128, |a, d| a * 10 + *d as i128);
        if value <= i64::MAX as i128 || digits.is_empty() {
            break;
        }
        digits.pop();
    }
    let end = start + digits.len();
    let parse_len = digits.len();
    let mut value = value as i64;
    if negative {
        if value == 0 && ctx.strict {
            return Err(Fail::At(start - 1));
        }
        value = -value;
    } else if n.sign == SignStyle::ExceedsPad && ctx.strict {
        if positive {
            if parse_len <= n.min {
                return Err(Fail::At(start - 1));
            }
        } else if parse_len > n.min {
            return Err(Fail::At(start));
        }
    }
    if let Some(base) = n.base {
        if parse_len == n.min && value >= 0 {
            let range = 10i64.pow(n.min as u32);
            let last = base % range;
            let base_part = base - last;
            value = if base > 0 { base_part + value } else { base_part - value };
            if value < base {
                value += range;
            }
        }
    }
    ctx.set(field, value, start, end)
}

fn parse_fraction(field: Field, min: usize, max: usize, decimal_point: bool, ctx: &mut Ctx, pos: usize) -> Result<usize, Fail> {
    let len = ctx.text.len();
    let (eff_min, eff_max) = if ctx.strict { (min, max) } else { (0, 9) };
    if pos == len {
        return if eff_min > 0 { Err(Fail::At(pos)) } else { Ok(pos) };
    }
    let mut p = pos;
    if decimal_point {
        if ctx.text[p] != '.' {
            return if eff_min > 0 { Err(Fail::At(pos)) } else { Ok(pos) };
        }
        p += 1;
    }
    let start = p;
    if start + eff_min > len {
        return Err(Fail::At(start));
    }
    let mut count = 0;
    let mut total: i64 = 0;
    while count < eff_max && start + count < len {
        match ctx.digit(start + count) {
            Some(d) => total = total * 10 + d as i64,
            None => break,
        }
        count += 1;
    }
    if count < eff_min {
        return Err(Fail::At(start));
    }
    let value = total * 10i64.pow((9 - count) as u32);
    let (lo, _, hi) = field.range();
    let value = lo + (value as i128 * (hi - lo + 1) as i128 / 1_000_000_000) as i64;
    ctx.set(field, value, start, start + count)
}

/// Two digits at `pos`.
fn two_digits(ctx: &Ctx, pos: usize) -> Option<i64> {
    Some((ctx.digit(pos)? * 10 + ctx.digit(pos + 1)?) as i64)
}

fn parse_offset(pattern: &OffsetPattern, no_offset: &str, ctx: &mut Ctx, pos: usize) -> Result<usize, Fail> {
    let len = ctx.text.len();
    if no_offset.is_empty() {
        if pos == len {
            return ctx.set(Field::OffsetSeconds, 0, pos, pos);
        }
    } else {
        if pos == len {
            return Err(Fail::At(pos));
        }
        if ctx.matches(pos, no_offset) {
            return ctx.set(Field::OffsetSeconds, 0, pos, pos + no_offset.chars().count());
        }
    }
    let sign = match ctx.text[pos] {
        '+' => 1,
        '-' => -1,
        _ => {
            return if no_offset.is_empty() { ctx.set(Field::OffsetSeconds, 0, pos, pos) } else { Err(Fail::At(pos)) };
        }
    };
    let fail = || Err(Fail::At(pos));
    let mut p = pos + 1;
    let Some(hours) = two_digits(ctx, p) else { return fail() };
    p += 2;
    // a later part: mandatory parts must be there, optional ones may be
    let part = |p: &mut usize, kind: Part| -> Result<Option<i64>, ()> {
        if kind == Part::No {
            return Ok(None);
        }
        let mut q = *p;
        if pattern.colon {
            if ctx.text.get(q) != Some(&':') {
                return if kind == Part::Mandatory { Err(()) } else { Ok(None) };
            }
            q += 1;
        }
        match two_digits(ctx, q) {
            Some(v) if v <= 59 => {
                *p = q + 2;
                Ok(Some(v))
            }
            _ => {
                if kind == Part::Mandatory {
                    Err(())
                } else {
                    Ok(None)
                }
            }
        }
    };
    let Ok(minutes) = part(&mut p, pattern.minutes) else { return fail() };
    let seconds = if minutes.is_some() || pattern.minutes == Part::No {
        let Ok(s) = part(&mut p, pattern.seconds) else { return fail() };
        s
    } else {
        None
    };
    let total = sign * (hours * 3600 + minutes.unwrap_or(0) * 60 + seconds.unwrap_or(0));
    ctx.set(Field::OffsetSeconds, total, pos, p)
}

const NAMED_ZONES: &str = "named time zones are not supported yet";

/// The region ids of the tz database (ZoneId.getAvailableZoneIds) that
/// have no '/', and the areas of those that have one. Without the rules of
/// each region this port knows only whether an id may name one.
const TOP_LEVEL_REGIONS: [&str; 42] = [
    "CET", "CST6CDT", "Cuba", "EET", "EST", "EST5EDT", "Egypt", "Eire", "GB", "GB-Eire", "GMT", "GMT0", "Greenwich",
    "HST", "Hongkong", "Iceland", "Iran", "Israel", "Jamaica", "Japan", "Kwajalein", "Libya", "MET", "MST",
    "MST7MDT", "NZ", "NZ-CHAT", "Navajo", "PRC", "PST8PDT", "Poland", "Portugal", "ROC", "ROK", "Singapore",
    "Turkey", "UCT", "UTC", "Universal", "W-SU", "WET", "Zulu",
];
const REGION_AREAS: [&str; 16] = [
    "Africa/", "America/", "Antarctica/", "Arctic/", "Asia/", "Atlantic/", "Australia/", "Brazil/", "Canada/",
    "Chile/", "Etc/", "Europe/", "Indian/", "Mexico/", "Pacific/", "US/",
];

/// A region of the tz database whose rules are one fixed offset (the
/// links to UTC, and Etc/GMT±n, whose sign is POSIX's, inverted): its
/// offset in seconds.
fn fixed_region(id: &str) -> Option<i32> {
    const UTC_LINKS: [&str; 13] = [
        "Zulu", "UCT", "Universal", "Greenwich", "Etc/UTC", "Etc/UCT", "Etc/Universal", "Etc/Zulu", "Etc/GMT",
        "Etc/GMT0", "Etc/GMT-0", "Etc/GMT+0", "Etc/Greenwich",
    ];
    if UTC_LINKS.contains(&id) {
        return Some(0);
    }
    let rest = id.strip_prefix("Etc/GMT")?;
    let (sign, digits) = match rest.as_bytes().first()? {
        b'+' => (-1, &rest[1..]),
        b'-' => (1, &rest[1..]),
        _ => return None,
    };
    if digits.is_empty() || digits.len() > 2 || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i32 = digits.parse().ok()?;
    let max = if sign < 0 { 12 } else { 14 };
    (hours <= max).then_some(sign * hours * 3600)
}

/// ZoneId.of reads `text` as a region id: not an offset ("+01:00"), not
/// "UTC", "GMT" or "UT" followed by one, and of the region id syntax
/// [A-Za-z][A-Za-z0-9~/._+-]+ (an unknown one fails with "Unknown
/// time-zone ID").
pub fn is_region_id(text: &str) -> bool {
    let offset_based = ["UTC+", "UTC-", "GMT+", "GMT-", "UT+", "UT-"].iter().any(|p| text.starts_with(p));
    let mut chars = text.chars();
    let first = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    !offset_based && text.len() >= 2 && first && chars.all(|c| c.is_ascii_alphanumeric() || "~/._+-".contains(c))
}

/// Whether a region id may name a region of the tz database.
fn may_be_region(id: &str) -> bool {
    TOP_LEVEL_REGIONS.contains(&id) || REGION_AREAS.iter().any(|a| id.len() > a.len() && id.starts_with(a))
}

/// Whether some region id of the tz database may begin the text: the
/// parser matches the longest id that does.
fn may_begin_region(text: &str, case_sensitive: bool) -> bool {
    let begins = |id: &str| match case_sensitive {
        true => text.starts_with(id),
        false => text.to_ascii_lowercase().starts_with(&id.to_ascii_lowercase()),
    };
    TOP_LEVEL_REGIONS.iter().any(|r| begins(r)) || REGION_AREAS.iter().any(|a| begins(a))
}

/// appendZoneId / appendZoneOrOffsetId: an offset, "Z", "UTC"/"GMT"/"UT"
/// optionally followed by an offset, or a region id (unsupported).
fn parse_zone_id(ctx: &mut Ctx, pos: usize) -> Result<usize, Fail> {
    let len = ctx.text.len();
    if pos >= len {
        return Err(Fail::At(pos));
    }
    let id_pattern = OffsetPattern::of("+HH:MM:ss").expect("a valid pattern");
    let c = ctx.text[pos];
    if c == '+' || c == '-' {
        return zone_with_prefix(ctx, pos, pos, &id_pattern, "Z", true);
    }
    if pos + 2 <= len {
        let c2 = ctx.text[pos + 1];
        if ctx.char_eq(c, 'U') && ctx.char_eq(c2, 'T') {
            if pos + 3 <= len && ctx.char_eq(ctx.text[pos + 2], 'C') {
                return zone_with_prefix(ctx, pos, pos + 3, &id_pattern, "0", false);
            }
            return zone_with_prefix(ctx, pos, pos + 2, &id_pattern, "0", false);
        }
        if ctx.char_eq(c, 'G') && pos + 3 <= len && ctx.char_eq(c2, 'M') && ctx.char_eq(ctx.text[pos + 2], 'T') {
            if pos + 4 <= len && ctx.char_eq(ctx.text[pos + 3], '0') {
                ctx.state.zone = Some(Zone { id: Some("GMT0".into()), offset: 0 });
                return Ok(pos + 4);
            }
            return zone_with_prefix(ctx, pos, pos + 3, &id_pattern, "0", false);
        }
    }
    if c.is_ascii_alphabetic() {
        // a region id such as "Europe/Paris" (or "Z", which is no region id;
        // ids that begin with Z, like "Zulu", are regions)
        let run: String = ctx.text[pos..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || "~/._+-".contains(**c))
            .collect();
        if let Some(offset) = fixed_region(&run) {
            ctx.state.zone = Some(Zone { id: Some(run.clone()), offset });
            return Ok(pos + run.chars().count());
        }
        if may_begin_region(&run, ctx.case_sensitive) {
            return Err(Fail::Unsupported(NAMED_ZONES.into()));
        }
        if ctx.char_eq(c, 'Z') {
            ctx.state.zone = Some(Zone::offset(0));
            return Ok(pos + 1);
        }
    }
    Err(Fail::At(pos))
}

/// ZoneId.of(text): `Ok(Some)` for an offset ("Z", "+01", "-05:30"), a
/// fixed-offset id ("UTC", "GMT", "UT", optionally followed by an offset)
/// or "GMT0"; `Ok(None)` where ZoneId.of throws DateTimeException;
/// `Err` for a region id (which needs the tz database).
pub fn zone_id_of(text: &str) -> Result<Option<Zone>, String> {
    let chars: Vec<char> = text.chars().collect();
    if text == "Z" {
        return Ok(Some(Zone::offset(0)));
    }
    if chars.len() <= 1 {
        return Ok(None);
    }
    if text.starts_with('+') || text.starts_with('-') {
        return Ok(zone_offset_of(text).map(Zone::offset));
    }
    if text == "GMT0" {
        return Ok(Some(Zone { id: Some("GMT0".into()), offset: 0 }));
    }
    for prefix in ["UTC", "GMT", "UT"] {
        if text == prefix {
            return Ok(Some(Zone { id: Some(prefix.into()), offset: 0 }));
        }
        if let Some(rest) = text.strip_prefix(prefix) {
            if rest.starts_with('+') || rest.starts_with('-') {
                return Ok(zone_offset_of(rest).map(|total| {
                    if total == 0 {
                        Zone { id: Some(prefix.into()), offset: 0 }
                    } else {
                        Zone { id: Some(format!("{prefix}{}", offset_id(total))), offset: total }
                    }
                }));
            }
        }
    }
    // a region id: [A-Za-z][A-Za-z0-9~/._+-]+, of the tz database
    // (ZoneRulesException, a DateTimeException, for any other)
    let region = chars[0].is_ascii_alphabetic()
        && chars[1..].iter().all(|c| c.is_ascii_alphanumeric() || "~/._+-".contains(*c));
    if let Some(offset) = fixed_region(text).filter(|_| region) {
        return Ok(Some(Zone { id: Some(text.into()), offset }));
    }
    if region && may_be_region(text) {
        Err(NAMED_ZONES.into())
    } else {
        Ok(None)
    }
}

/// ZoneOffset.of(text): "+h", "+hh", "+hh:mm", "+hhmm", "+hh:mm:ss",
/// "+hhmmss" (or '-'), at most 18 hours; the total seconds.
fn zone_offset_of(text: &str) -> Option<i32> {
    let b = text.as_bytes();
    let sign = match b.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let num = |from: usize, to: usize| -> Option<i32> {
        let s = b.get(from..to)?;
        s.iter().all(u8::is_ascii_digit).then(|| s.iter().fold(0, |a, d| a * 10 + (d - b'0') as i32))
    };
    let (h, m, sec) = match b.len() {
        2 => (num(1, 2)?, 0, 0),
        3 => (num(1, 3)?, 0, 0),
        5 => (num(1, 3)?, num(3, 5)?, 0),
        6 if b[3] == b':' => (num(1, 3)?, num(4, 6)?, 0),
        7 => (num(1, 3)?, num(3, 5)?, num(5, 7)?),
        9 if b[3] == b':' && b[6] == b':' => (num(1, 3)?, num(4, 6)?, num(7, 9)?),
        _ => return None,
    };
    if h > 18 || m > 59 || sec > 59 || (h == 18 && (m > 0 || sec > 0)) {
        return None;
    }
    Some(sign * (h * 3600 + m * 60 + sec))
}

/// The text from `prefix_pos` to `pos` names a zone prefix ("" for a bare
/// offset, "UTC", "GMT", "UT"); an offset may follow it.
fn zone_with_prefix(
    ctx: &mut Ctx,
    prefix_pos: usize,
    pos: usize,
    pattern: &OffsetPattern,
    no_offset: &str,
    bare: bool,
) -> Result<usize, Fail> {
    let prefix: String = ctx.text[prefix_pos..pos].iter().collect::<String>().to_uppercase();
    let fixed = |prefix: &str| Zone { id: Some(prefix.to_string()), offset: 0 };
    if pos >= ctx.text.len() {
        ctx.state.zone = Some(fixed(&prefix));
        return Ok(pos);
    }
    let next = ctx.text[pos];
    if !bare && (next == '0' || ctx.char_eq(next, 'Z')) {
        ctx.state.zone = Some(fixed(&prefix));
        return Ok(pos);
    }
    let saved = ctx.state.clone();
    ctx.state.fields.remove(&Field::OffsetSeconds);
    let parsed = parse_offset(pattern, no_offset, ctx, pos);
    let offset = ctx.state.fields.get(&Field::OffsetSeconds).copied();
    ctx.state = saved;
    match (parsed, offset) {
        (Ok(end), Some(total)) => {
            if total.abs() > 64_800 {
                return Err(Fail::At(prefix_pos));
            }
            let total = total as i32;
            ctx.state.zone = Some(if bare {
                Zone::offset(total)
            } else if total == 0 {
                fixed(&prefix)
            } else {
                Zone { id: Some(format!("{prefix}{}", offset_id(total))), offset: total }
            });
            Ok(end)
        }
        (Err(e @ Fail::Unsupported(_)), _) => Err(e),
        _ => {
            if bare {
                Err(Fail::At(prefix_pos))
            } else {
                ctx.state.zone = Some(fixed(&prefix));
                Ok(pos)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Resolving
// ---------------------------------------------------------------------------

/// The result of parsing and resolving (java.time.format.Parsed).
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// the fields resolving did not combine
    pub fields: BTreeMap<Field, i64>,
    pub date: Option<Date>,
    pub time: Option<Time>,
    pub zone: Option<Zone>,
}

impl Resolved {
    /// TemporalAccessor.isSupported.
    pub fn is_supported(&self, field: Field) -> bool {
        self.fields.contains_key(&field)
            || self.date.is_some_and(|d| d.get(field).is_some())
            || self.time.is_some_and(|t| t.get(field).is_some())
    }

    /// TemporalAccessor.getLong.
    pub fn get_long(&self, field: Field) -> Option<i64> {
        self.fields
            .get(&field)
            .copied()
            .or_else(|| self.date.and_then(|d| d.get(field)))
            .or_else(|| self.time.and_then(|t| t.get(field)))
    }

    /// TemporalAccessor.get: the value, checked against the field's range.
    pub fn get(&self, field: Field) -> Result<i64, String> {
        let v = self.get_long(field).ok_or_else(|| format!("Unsupported field: {}", field.name()))?;
        check_valid(field, v)?;
        Ok(v)
    }

    /// TemporalQueries.zone(): the parsed zone, else the parsed offset.
    pub fn zone_or_offset(&self) -> Result<Option<Zone>, String> {
        if let Some(z) = &self.zone {
            return Ok(Some(z.clone()));
        }
        match self.fields.get(&Field::OffsetSeconds) {
            Some(&v) => {
                check_valid(Field::OffsetSeconds, v)?;
                Ok(Some(Zone::offset(v as i32)))
            }
            None => Ok(None),
        }
    }

    /// TemporalQueries.offset().
    pub fn offset(&self) -> Result<Option<i32>, String> {
        match self.fields.get(&Field::OffsetSeconds) {
            Some(&v) => {
                check_valid(Field::OffsetSeconds, v)?;
                Ok(Some(v as i32))
            }
            None => Ok(None),
        }
    }
}

impl fmt::Display for Resolved {
    /// Parsed.toString: "{DayOfMonth=5},ISO".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let body: Vec<String> = self.fields.iter().map(|(k, v)| format!("{}={v}", k.name())).collect();
        write!(f, "{{{}}},ISO", body.join(", "))?;
        if let Some(z) = &self.zone {
            write!(f, ",{}", z.id())?;
        }
        if self.date.is_some() || self.time.is_some() {
            write!(f, " resolved to ")?;
            match (self.date, self.time) {
                (Some(d), Some(t)) => write!(f, "{d}T{t}")?,
                (Some(d), None) => write!(f, "{d}")?,
                (None, Some(t)) => write!(f, "{t}")?,
                _ => {}
            }
        }
        Ok(())
    }
}

/// "Conflict found: ..." when a field resolves to two values.
fn put_checked(fields: &mut BTreeMap<Field, i64>, field: Field, value: i64) -> Result<(), String> {
    match fields.insert(field, value) {
        Some(old) if old != value => {
            Err(format!("Conflict found: {} {old} differs from {} {value}", field.name(), field.name()))
        }
        _ => Ok(()),
    }
}

fn resolve(state: State, style: ResolverStyle) -> Result<Resolved, String> {
    let strict = style == ResolverStyle::Strict;
    let lenient = style == ResolverStyle::Lenient;
    let mut fields = state.fields;
    let mut date: Option<Date> = None;

    // week-based fields
    if let (Some(&wby), Some(&week), Some(&dow)) = (
        fields.get(&Field::IsoWeekBasedYear),
        fields.get(&Field::IsoWeekOfWeekBasedYear),
        fields.get(&Field::DayOfWeek),
    ) {
        check_valid(Field::IsoWeekBasedYear, wby)?;
        let def = WeekDef::ISO;
        let d = if !lenient {
            check_valid(Field::DayOfWeek, dow)?;
            if strict {
                let weeks = def.weeks_in_year(wby);
                if week < 1 || week > weeks {
                    return Err(format!("Invalid value for WeekOfWeekBasedYear (valid values 1 - {weeks}): {week}"));
                }
            } else {
                check_valid(Field::IsoWeekOfWeekBasedYear, week)?;
            }
            def.date_of(wby, week, dow)
        } else {
            Date::of_epoch_day(def.start_of_year(wby) + (week - 1) * 7 + (dow - 1))
        };
        fields.remove(&Field::IsoWeekBasedYear);
        fields.remove(&Field::IsoWeekOfWeekBasedYear);
        fields.remove(&Field::DayOfWeek);
        date = Some(d);
    }
    let week_defs: Vec<WeekDef> = fields
        .keys()
        .filter_map(|f| if let Field::WeekBasedYear(d) = f { Some(*d) } else { None })
        .collect();
    for def in week_defs {
        if date.is_some() {
            break;
        }
        let (Some(&wby), Some(&week)) =
            (fields.get(&Field::WeekBasedYear(def)), fields.get(&Field::WeekOfWeekBasedYear(def)))
        else {
            continue;
        };
        let local_dow = match (fields.get(&Field::LocalDayOfWeek(def)), fields.get(&Field::DayOfWeek)) {
            (Some(&l), _) => {
                if !lenient {
                    check_valid(Field::LocalDayOfWeek(def), l)?;
                }
                l
            }
            (None, Some(&iso)) => {
                check_valid(Field::DayOfWeek, iso)?;
                def.local_day_of_week(iso)
            }
            _ => continue,
        };
        check_valid(Field::WeekBasedYear(def), wby)?;
        let d = if !lenient {
            check_valid(Field::WeekOfWeekBasedYear(def), week)?;
            let d = def.date_of(wby, week, local_dow);
            if strict && week_fields(def, d).0 != wby {
                return Err("Strict mode rejected resolved date as it is in a different week-based-year".into());
            }
            d
        } else {
            def.date_of(wby, week, local_dow)
        };
        fields.remove(&Field::WeekBasedYear(def));
        fields.remove(&Field::WeekOfWeekBasedYear(def));
        fields.remove(&Field::LocalDayOfWeek(def));
        if fields.get(&Field::DayOfWeek) == Some(&def.iso_day_of_week(local_dow)) {
            fields.remove(&Field::DayOfWeek);
        }
        date = Some(d);
    }

    // year of era
    if let Some(yoe) = fields.remove(&Field::YearOfEra) {
        if !lenient {
            check_valid(Field::YearOfEra, yoe)?;
        }
        match fields.remove(&Field::Era) {
            Some(era) => {
                if !lenient {
                    check_valid(Field::Era, era)?;
                }
                let year = if era == 1 { yoe } else { 1 - yoe };
                put_checked(&mut fields, Field::Year, year)?;
            }
            None => {
                if let Some(&year) = fields.get(&Field::Year) {
                    put_checked(&mut fields, Field::Year, if year > 0 { yoe } else { 1 - yoe })?;
                } else if strict {
                    // STRICT invents no era: the field stays unresolved
                    fields.insert(Field::YearOfEra, yoe);
                } else {
                    fields.insert(Field::Year, yoe);
                }
            }
        }
    }

    // year-month-day and year-day
    if date.is_none() {
        if let Some(&year) = fields.get(&Field::Year) {
            if fields.contains_key(&Field::MonthOfYear) && fields.contains_key(&Field::DayOfMonth) {
                let month = fields[&Field::MonthOfYear];
                let day = fields[&Field::DayOfMonth];
                let d = if strict {
                    Date::of(year, month, day)?
                } else if !lenient {
                    // SMART: a day past the month's end becomes its last day
                    check_valid(Field::Year, year)?;
                    check_valid(Field::MonthOfYear, month)?;
                    check_valid(Field::DayOfMonth, day)?;
                    Date::of(year, month, day.min(days_in_month(year, month as u32) as i64))?
                } else {
                    check_valid(Field::Year, year)?;
                    let first = Date { year, month: 1, day: 1 }.plus_months(month - 1);
                    Date::of_epoch_day(first.epoch_day() + day - 1)
                };
                for f in [Field::Year, Field::MonthOfYear, Field::DayOfMonth] {
                    fields.remove(&f);
                }
                date = Some(d);
            } else if let Some(&doy) = fields.get(&Field::DayOfYear) {
                let d = if !lenient {
                    Date::of_year_day(year, doy)?
                } else {
                    check_valid(Field::Year, year)?;
                    Date::of_epoch_day(epoch_day(year, 1, 1) + doy - 1)
                };
                fields.remove(&Field::Year);
                fields.remove(&Field::DayOfYear);
                date = Some(d);
            }
        }
    }

    // time fields
    if let Some(v) = fields.remove(&Field::ClockHourOfDay) {
        if strict || (!lenient && v != 0) {
            check_valid(Field::ClockHourOfDay, v)?;
        }
        put_checked(&mut fields, Field::HourOfDay, if v == 24 { 0 } else { v })?;
    }
    if let Some(v) = fields.remove(&Field::ClockHourOfAmPm) {
        if strict || (!lenient && v != 0) {
            check_valid(Field::ClockHourOfAmPm, v)?;
        }
        put_checked(&mut fields, Field::HourOfAmPm, if v == 12 { 0 } else { v })?;
    }
    if let (Some(&ap), Some(&hap)) = (fields.get(&Field::AmPmOfDay), fields.get(&Field::HourOfAmPm)) {
        if !lenient {
            check_valid(Field::AmPmOfDay, ap)?;
            check_valid(Field::HourOfAmPm, hap)?;
        }
        fields.remove(&Field::AmPmOfDay);
        fields.remove(&Field::HourOfAmPm);
        put_checked(&mut fields, Field::HourOfDay, ap * 12 + hap)?;
    }
    if let Some(v) = fields.remove(&Field::NanoOfDay) {
        if !lenient {
            check_valid(Field::NanoOfDay, v)?;
        }
        put_checked(&mut fields, Field::HourOfDay, v / 3_600_000_000_000)?;
        put_checked(&mut fields, Field::MinuteOfHour, v / 60_000_000_000 % 60)?;
        put_checked(&mut fields, Field::SecondOfMinute, v / 1_000_000_000 % 60)?;
        put_checked(&mut fields, Field::NanoOfSecond, v % 1_000_000_000)?;
    }
    if let Some(v) = fields.remove(&Field::MilliOfDay) {
        if !lenient {
            check_valid(Field::MilliOfDay, v)?;
        }
        put_checked(&mut fields, Field::HourOfDay, v / 3_600_000)?;
        put_checked(&mut fields, Field::MinuteOfHour, v / 60_000 % 60)?;
        put_checked(&mut fields, Field::SecondOfMinute, v / 1000 % 60)?;
        let milli = v % 1000;
        match fields.get(&Field::NanoOfSecond) {
            Some(&nos) => {
                if nos / 1_000_000 != milli {
                    return Err(format!(
                        "Conflict found: NanoOfSecond {nos} differs from NanoOfSecond {} while resolving  MilliOfSecond",
                        milli * 1_000_000
                    ));
                }
            }
            None => {
                fields.insert(Field::NanoOfSecond, milli * 1_000_000);
            }
        }
    }
    let mut time = None;
    if let Some(&hod) = fields.get(&Field::HourOfDay) {
        let moh = fields.get(&Field::MinuteOfHour).copied();
        let som = fields.get(&Field::SecondOfMinute).copied();
        let nos = fields.get(&Field::NanoOfSecond).copied();
        let gap = (moh.is_none() && (som.is_some() || nos.is_some())) || (moh.is_some() && som.is_none() && nos.is_some());
        if !gap {
            let (m, s, n) = (moh.unwrap_or(0), som.unwrap_or(0), nos.unwrap_or(0));
            if !strict && !lenient && hod == 24 && m == 0 && s == 0 && n == 0 {
                // SMART: 24:00 is midnight of the next day
                time = Some(Time::default());
                if let Some(d) = date {
                    date = Some(Date::of_epoch_day(d.epoch_day() + 1));
                }
            } else if !lenient {
                check_valid(Field::HourOfDay, hod)?;
                check_valid(Field::MinuteOfHour, m)?;
                check_valid(Field::SecondOfMinute, s)?;
                check_valid(Field::NanoOfSecond, n)?;
                time = Some(Time { hour: hod as u32, minute: m as u32, second: s as u32, nano: n as u32 });
            } else {
                let total = hod * 3_600_000_000_000 + m * 60_000_000_000 + s * 1_000_000_000 + n;
                let excess = total.div_euclid(86_400_000_000_000);
                let nod = total.rem_euclid(86_400_000_000_000);
                time = Some(Time {
                    hour: (nod / 3_600_000_000_000) as u32,
                    minute: (nod / 60_000_000_000 % 60) as u32,
                    second: (nod / 1_000_000_000 % 60) as u32,
                    nano: (nod % 1_000_000_000) as u32,
                });
                if let Some(d) = date {
                    date = Some(Date::of_epoch_day(d.epoch_day() + excess));
                }
            }
            for f in [Field::HourOfDay, Field::MinuteOfHour, Field::SecondOfMinute, Field::NanoOfSecond] {
                fields.remove(&f);
            }
        }
    }

    // cross-check what is left against the resolved date and time
    let leftover: Vec<(Field, i64)> = fields.iter().map(|(f, v)| (*f, *v)).collect();
    for (field, value) in leftover {
        let (derived, target) = if field.is_date_based() {
            (date.and_then(|d| d.get(field)), date.map(|d| d.to_string()))
        } else {
            (time.and_then(|t| t.get(field)), time.map(|t| t.to_string()))
        };
        if let (Some(derived), Some(target)) = (derived, target) {
            if derived != value {
                let name = field.name();
                return Err(format!("Conflict found: Field {name} {derived} differs from {name} {value} derived from {target}"));
            }
            fields.remove(&field);
        }
    }

    Ok(Resolved { fields, date, time, zone: state.zone })
}

// ---------------------------------------------------------------------------
// Formatter
// ---------------------------------------------------------------------------

/// Why parsing failed.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    /// DateTimeParseException: the message
    Invalid(String),
    /// DateTimeParseException of a failed resolve: its message and that of
    /// the DateTimeException it wraps
    Resolve(String, String),
    /// the input needs something this port lacks
    Unsupported(String),
}

/// A DateTimeFormatter.
#[derive(Clone, Debug, PartialEq)]
pub struct Formatter {
    items: Vec<Item>,
    resolver: ResolverStyle,
    locale: Locale,
}

/// DateTimeParseException's text: inputs over 64 characters are cut.
fn abbreviate(text: &[char]) -> String {
    if text.len() > 64 {
        format!("{}...", text[..64].iter().collect::<String>())
    } else {
        text.iter().collect()
    }
}

/// A character index as a UTF-16 index.
fn utf16_index(text: &[char], pos: usize) -> usize {
    text[..pos.min(text.len())].iter().map(|c| c.len_utf16()).sum()
}

impl Formatter {
    /// DateTimeFormatter.ofPattern(pattern, Locale.ROOT) with STRICT
    /// resolving (the default for ofPattern is SMART; Elasticsearch always
    /// asks for STRICT).
    pub fn of_pattern(pattern: &str) -> Result<Formatter, PatternError> {
        Formatter::of_pattern_with(pattern, ResolverStyle::Strict)
    }

    pub fn of_pattern_with(pattern: &str, style: ResolverStyle) -> Result<Formatter, PatternError> {
        let mut b = Builder::new();
        b.pattern(pattern)?;
        Ok(b.build(style))
    }

    pub fn with_locale(&self, locale: Locale) -> Formatter {
        Formatter { locale, ..self.clone() }
    }

    pub fn with_resolver(&self, resolver: ResolverStyle) -> Formatter {
        Formatter { resolver, ..self.clone() }
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    /// builder.append(this).parseDefaulting(field, value)... .toFormatter()
    pub fn with_defaults(&self, defaults: &[(Field, i64)]) -> Formatter {
        let mut b = Builder::new();
        b.append(self);
        for (f, v) in defaults {
            b.default_value(*f, *v);
        }
        Formatter { locale: self.locale, ..b.build(self.resolver) }
    }

    /// Whether the formatter's toString() names a field ("DayOfYear",
    /// "ClockHourOfAmPm", "WeekBasedYear" ...), as JavaDateFormatter's
    /// round-up builder checks.
    pub fn mentions(&self, field_name: &str) -> bool {
        self.to_string().contains(field_name)
    }

    fn parse_state(&self, text: &[char]) -> Result<(State, usize), Fail> {
        let mut ctx = Ctx {
            text,
            case_sensitive: true,
            strict: true,
            week: self.locale.week_def(),
            locale: self.locale,
            state: State { fields: BTreeMap::new(), zone: None },
        };
        let mut pos = 0;
        for item in &self.items {
            pos = item.parse(&mut ctx, pos)?;
        }
        Ok((ctx.state, pos))
    }

    /// DateTimeFormatter.parse(text).
    pub fn parse(&self, text: &str) -> Result<Resolved, ParseError> {
        let chars: Vec<char> = text.chars().collect();
        let abbr = || abbreviate(&chars);
        match self.parse_state(&chars) {
            Err(Fail::Unsupported(m)) => Err(ParseError::Unsupported(m)),
            Err(Fail::At(p)) => Err(ParseError::Invalid(format!(
                "Text '{}' could not be parsed at index {}",
                abbr(),
                utf16_index(&chars, p)
            ))),
            Ok((_, end)) if end < chars.len() => Err(ParseError::Invalid(format!(
                "Text '{}' could not be parsed, unparsed text found at index {}",
                abbr(),
                utf16_index(&chars, end)
            ))),
            Ok((state, _)) => resolve(state, self.resolver)
                .map_err(|m| ParseError::Resolve(format!("Text '{}' could not be parsed: {m}", abbr()), m)),
        }
    }

    /// toFormat().parseObject(text, position) from 0: the whole text must
    /// parse and resolve. `Err` only for input this port cannot interpret;
    /// `Ok(Err(index))` is a failed parse.
    pub fn try_parse(&self, text: &str) -> Result<Result<Resolved, usize>, String> {
        let chars: Vec<char> = text.chars().collect();
        match self.parse_state(&chars) {
            Err(Fail::Unsupported(m)) => Err(m),
            Err(Fail::At(p)) => Ok(Err(utf16_index(&chars, p))),
            Ok((_, end)) if end < chars.len() => Ok(Err(utf16_index(&chars, end))),
            Ok((state, end)) => Ok(resolve(state, self.resolver).map_err(|_| utf16_index(&chars, end))),
        }
    }

    /// DateTimeFormatter.format of a date-time.
    pub fn format(&self, dt: &DateTimeValue) -> Result<String, String> {
        let mut out = String::new();
        let week = self.locale.week_def();
        for item in &self.items {
            item.print(dt, week, self.locale, &mut out)?;
        }
        Ok(out)
    }
}

impl fmt::Display for Formatter {
    /// DateTimeFormatter.toString (the printer-parser description).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for item in &self.items {
            write!(f, "{item}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Value(n) => {
                let name = n.field.name();
                match n.base {
                    Some(base) => write!(f, "ReducedValue({name},{},{},{base})", n.min, n.max),
                    None if n.min == 1 && n.max == 19 && n.sign == SignStyle::Normal => write!(f, "Value({name})"),
                    None if n.min == n.max && n.sign == SignStyle::NotNegative => write!(f, "Value({name},{})", n.min),
                    None => write!(f, "Value({name},{},{},{})", n.min, n.max, n.sign.name()),
                }
            }
            Item::Fraction { field, min, max, decimal_point } => {
                write!(f, "Fraction({},{min},{max}{})", field.name(), if *decimal_point { ",DecimalPoint" } else { "" })
            }
            Item::Char(c) => {
                if *c == '\'' {
                    write!(f, "''")
                } else {
                    write!(f, "'{c}'")
                }
            }
            Item::Str(s) => write!(f, "'{}'", s.replace('\'', "''")),
            Item::Text { field, style } => write!(f, "Text({},{})", field.name(), style.name()),
            Item::Offset { pattern, no_offset } => {
                write!(f, "Offset({},'{}')", pattern.text, no_offset.replace('\'', "''"))
            }
            Item::ZoneId { zone_or_offset } => {
                write!(f, "{}", if *zone_or_offset { "ZoneOrOffsetId()" } else { "ZoneId()" })
            }
            Item::Composite { items, optional } => {
                write!(f, "{}", if *optional { '[' } else { '(' })?;
                for i in items {
                    write!(f, "{i}")?;
                }
                write!(f, "{}", if *optional { ']' } else { ')' })
            }
            Item::CaseSensitive(v) => write!(f, "ParseCaseSensitive({v})"),
            Item::Strict(v) => write!(f, "ParseStrict({v})"),
            Item::Default { field, value } => write!(f, "Default({},{value})", field.name()),
        }
    }
}

// ---------------------------------------------------------------------------
// Printing
// ---------------------------------------------------------------------------

/// A date-time at an offset (a ZonedDateTime), with the id of its zone
/// when that is a region rather than the offset itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTimeValue {
    pub date: Date,
    pub time: Time,
    pub offset: i32,
    pub region: Option<&'static str>,
}

impl DateTimeValue {
    /// The instant `seconds` + `nanos` since the epoch at `offset`.
    pub fn of_epoch(seconds: i64, nanos: u32, offset: i32) -> DateTimeValue {
        let local = seconds + offset as i64;
        let days = local.div_euclid(86_400);
        let sod = local.rem_euclid(86_400);
        DateTimeValue {
            date: Date::of_epoch_day(days),
            time: Time { hour: (sod / 3600) as u32, minute: (sod / 60 % 60) as u32, second: (sod % 60) as u32, nano: nanos },
            offset,
            region: None,
        }
    }

    /// Milliseconds since the epoch, at `offset`.
    pub fn of_millis(millis: i64, offset: i32) -> DateTimeValue {
        DateTimeValue::of_epoch(millis.div_euclid(1000), (millis.rem_euclid(1000) * 1_000_000) as u32, offset)
    }

    pub fn get(&self, field: Field) -> Option<i64> {
        if field == Field::OffsetSeconds {
            return Some(self.offset as i64);
        }
        self.date.get(field).or_else(|| self.time.get(field))
    }
}

impl Item {
    fn print(&self, dt: &DateTimeValue, week: WeekDef, locale: Locale, out: &mut String) -> Result<(), String> {
        match self {
            Item::Composite { items, .. } => {
                for i in items {
                    i.print(dt, week, locale, out)?;
                }
            }
            Item::Char(c) => out.push(*c),
            Item::Str(s) => out.push_str(s),
            Item::CaseSensitive(_) | Item::Strict(_) | Item::Default { .. } => {}
            Item::Value(n) => {
                let field = n.field.field(week);
                let value = dt.get(field).ok_or_else(|| format!("Unsupported field: {}", field.name()))?;
                print_number(n, field, value, out)?;
            }
            Item::Fraction { field, min, max, decimal_point } => {
                let value = dt.get(*field).ok_or_else(|| format!("Unsupported field: {}", field.name()))?;
                let mut digits = format!("{value:09}");
                while digits.ends_with('0') {
                    digits.pop();
                }
                if digits.is_empty() {
                    if *min > 0 {
                        if *decimal_point {
                            out.push('.');
                        }
                        out.push_str(&"0".repeat(*min));
                    }
                } else {
                    let scale = digits.len().max(*min).min(*max);
                    let mut s = format!("{value:09}");
                    s.truncate(scale);
                    if *decimal_point {
                        out.push('.');
                    }
                    out.push_str(&s);
                }
            }
            Item::Text { field, style } => {
                let field = field.field(week);
                let value = dt.get(field).ok_or_else(|| format!("Unsupported field: {}", field.name()))?;
                match texts(locale, field, *style) {
                    Some((names, first)) => out.push_str(names[(value - first) as usize]),
                    None => out.push_str(&value.to_string()),
                }
            }
            Item::Offset { pattern, no_offset } => {
                let total = dt.offset;
                if total == 0 {
                    out.push_str(no_offset);
                } else {
                    let abs = total.unsigned_abs();
                    let (h, m, s) = (abs / 3600, abs / 60 % 60, abs % 60);
                    out.push(if total < 0 { '-' } else { '+' });
                    out.push_str(&format!("{h:02}"));
                    let sep = if pattern.colon { ":" } else { "" };
                    let show_m = match pattern.minutes {
                        Part::No => false,
                        Part::Mandatory => true,
                        Part::Optional => m != 0 || (pattern.seconds != Part::No && s != 0),
                    };
                    if show_m {
                        out.push_str(&format!("{sep}{m:02}"));
                        let show_s = match pattern.seconds {
                            Part::No => false,
                            Part::Mandatory => true,
                            Part::Optional => s != 0,
                        };
                        if show_s {
                            out.push_str(&format!("{sep}{s:02}"));
                        }
                    }
                }
            }
            Item::ZoneId { .. } => match dt.region {
                Some(id) => out.push_str(id),
                None => out.push_str(&offset_id(dt.offset)),
            },
        }
        Ok(())
    }
}

fn print_number(n: &Number, field: Field, value: i64, out: &mut String) -> Result<(), String> {
    let name = field.name();
    if let Some(base) = n.base {
        let abs = value.unsigned_abs() as i64;
        let range_min = 10i64.pow(n.min as u32);
        let v = if value >= base && value < base + range_min { abs % range_min } else { abs % 10i64.pow(n.max as u32) };
        out.push_str(&format!("{v:0width$}", width = n.min));
        return Ok(());
    }
    let digits = value.unsigned_abs().to_string();
    if digits.len() > n.max {
        return Err(format!("Field {name} cannot be printed as the value {value} exceeds the maximum print width of {}", n.max));
    }
    if value >= 0 {
        match n.sign {
            SignStyle::ExceedsPad => {
                if n.min < 19 && digits.len() > n.min {
                    out.push('+');
                }
            }
            SignStyle::Always => out.push('+'),
            _ => {}
        }
    } else {
        match n.sign {
            SignStyle::Normal | SignStyle::ExceedsPad | SignStyle::Always => out.push('-'),
            SignStyle::NotNegative => {
                return Err(format!(
                    "Field {name} cannot be printed as the value {value} cannot be negative according to the SignStyle"
                ))
            }
            SignStyle::Never => {}
        }
    }
    for _ in digits.len()..n.min {
        out.push('0');
    }
    out.push_str(&digits);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pattern: &str, text: &str) -> Result<Resolved, ParseError> {
        Formatter::of_pattern(pattern).unwrap().parse(text)
    }

    #[test]
    fn calendar() {
        assert_eq!(epoch_day(1970, 1, 1), 0);
        assert_eq!(civil(epoch_day(2020, 2, 29)), (2020, 2, 29));
        assert_eq!(civil(epoch_day(-1, 12, 31)), (-1, 12, 31));
        assert_eq!(Date { year: 2020, month: 1, day: 1 }.day_of_week(), 3);
        assert_eq!(week_fields(WeekDef::ISO, Date { year: 2021, month: 1, day: 3 }), (2020, 53));
        assert_eq!(week_fields(WeekDef::ISO, Date { year: 2026, month: 12, day: 18 }), (2026, 51));
        assert_eq!(Date { year: -1, month: 1, day: 2 }.to_string(), "-0001-01-02");
        assert_eq!(Date { year: 12020, month: 1, day: 2 }.to_string(), "+12020-01-02");
        assert_eq!(Time { hour: 10, minute: 5, second: 0, nano: 0 }.to_string(), "10:05");
        assert_eq!(Time { hour: 10, minute: 5, second: 1, nano: 120_000_000 }.to_string(), "10:05:01.120");
    }

    #[test]
    fn strict_patterns() {
        // year-of-era stays unresolved without an era
        let r = p("yyyy/MM/dd", "2020/02/30").unwrap();
        assert_eq!(r.date, None);
        assert_eq!(r.fields.get(&Field::DayOfMonth), Some(&30));
        // a proleptic year resolves and checks the day
        assert_eq!(
            p("uuuu/MM/dd", "2020/02/30").unwrap_err(),
            ParseError::Resolve(
                "Text '2020/02/30' could not be parsed: Invalid date 'FEBRUARY 30'".into(),
                "Invalid date 'FEBRUARY 30'".into()
            )
        );
        assert_eq!(
            p("uuuu-MM-dd", "2019-02-29").unwrap_err(),
            ParseError::Resolve(
                "Text '2019-02-29' could not be parsed: Invalid date 'February 29' as '2019' is not a leap year".into(),
                "Invalid date 'February 29' as '2019' is not a leap year".into()
            )
        );
        assert_eq!(
            p("uuuu-MM-dd", "2019-13-01").unwrap_err(),
            ParseError::Resolve(
                "Text '2019-13-01' could not be parsed: Invalid value for MonthOfYear (valid values 1 - 12): 13".into(),
                "Invalid value for MonthOfYear (valid values 1 - 12): 13".into()
            )
        );
        assert_eq!(
            p("yyyy/MM/dd", "2020/1/01").unwrap_err(),
            ParseError::Invalid("Text '2020/1/01' could not be parsed at index 5".into())
        );
        assert_eq!(
            p("yyyy", "2020x").unwrap_err(),
            ParseError::Invalid("Text '2020x' could not be parsed, unparsed text found at index 4".into())
        );
        // EXCEEDS_PAD: more than four digits need the sign
        assert!(p("yyyy", "12020").is_err());
        assert_eq!(p("yyyy", "+12020").unwrap().fields.get(&Field::YearOfEra), Some(&12020));
        assert!(p("yyyy", "+2020").is_err());
        assert!(p("yyyy", "0000").is_err());
        // adjacent value parsing
        let r = p("yyyyMMddHHmmssSSS", "20200102030405678").unwrap();
        assert_eq!(r.fields.get(&Field::YearOfEra), Some(&2020));
        assert_eq!(r.time, Some(Time { hour: 3, minute: 4, second: 5, nano: 678_000_000 }));
        // reduced years
        assert_eq!(p("yy", "99").unwrap().fields.get(&Field::YearOfEra), Some(&2099));
        // hours of am/pm need the am/pm marker to resolve
        let r = p("hh:mm", "10:30").unwrap();
        assert_eq!(r.time, None);
        assert_eq!(p("hh:mm a", "10:30 PM").unwrap().time, Some(Time { hour: 22, minute: 30, second: 0, nano: 0 }));
        // texts
        let r = p("dd MMM uuuu", "05 Mar 2021").unwrap();
        assert_eq!(r.date, Some(Date { year: 2021, month: 3, day: 5 }));
        assert!(p("dd MMM uuuu", "05 mar 2021").is_err());
        assert!(p("EEE, dd MMM uuuu", "Sat, 06 Mar 2021").is_ok());
        assert_eq!(
            p("EEE, dd MMM uuuu", "Fri, 06 Mar 2021").unwrap_err(),
            ParseError::Resolve(
                "Text 'Fri, 06 Mar 2021' could not be parsed: Conflict found: Field DayOfWeek 6 differs from DayOfWeek 5 derived from 2021-03-06"
                    .into(),
                "Conflict found: Field DayOfWeek 6 differs from DayOfWeek 5 derived from 2021-03-06".into()
            )
        );
    }

    #[test]
    fn offsets_and_zones() {
        let r = p("uuuu-MM-dd'T'HH:mmXXX", "2020-01-01T10:00+05:30").unwrap();
        assert_eq!(r.zone_or_offset().unwrap(), Some(Zone::offset(19_800)));
        assert!(p("uuuu-MM-dd'T'HH:mmXXX", "2020-01-01T10:00+0530").is_err());
        assert_eq!(p("HH:mmZ", "10:00-0100").unwrap().offset().unwrap(), Some(-3600));
        assert_eq!(p("HH:mmX", "10:00Z").unwrap().offset().unwrap(), Some(0));
        assert_eq!(p("HH:mmX", "10:00+01").unwrap().offset().unwrap(), Some(3600));
        let r = p("HH:mmVV", "10:00UTC+01:00").unwrap();
        assert_eq!(r.zone, Some(Zone { id: Some("UTC+01:00".into()), offset: 3600 }));
        assert_eq!(p("HH:mmVV", "10:00Europe/Paris").unwrap_err(), ParseError::Unsupported(NAMED_ZONES.into()));
        assert_eq!(p("HH:mmVV", "10:00foo").unwrap_err(), ParseError::Invalid("Text '10:00foo' could not be parsed at index 5".into()));
        assert_eq!(zone_id_of("Zulu"), Ok(Some(Zone { id: Some("Zulu".into()), offset: 0 })));
        assert_eq!(zone_id_of("Etc/GMT+5"), Ok(Some(Zone { id: Some("Etc/GMT+5".into()), offset: -18_000 })));
        assert_eq!(zone_id_of("Europe/Paris"), Err(NAMED_ZONES.into()));
        assert_eq!(zone_id_of("foo"), Ok(None));
        assert_eq!(zone_id_of("UTC+01:00"), Ok(Some(Zone { id: Some("UTC+01:00".into()), offset: 3600 })));
    }

    #[test]
    fn pattern_errors() {
        let e = |p: &str| Formatter::of_pattern(p).unwrap_err();
        assert_eq!(e("yyyy-bb"), PatternError::Invalid("Unknown pattern letter: b".into()));
        assert_eq!(e("ddd"), PatternError::Invalid("Too many pattern letters: d".into()));
        assert_eq!(e("yyyy'T"), PatternError::Invalid("Pattern ends with an incomplete string literal: yyyy'T".into()));
        assert_eq!(e("yyyy]"), PatternError::Invalid("Pattern invalid as it contains ] without previous [".into()));
        assert_eq!(e("yyyy#"), PatternError::Invalid("Pattern includes reserved character: '#'".into()));
        assert!(matches!(e("yyyy z"), PatternError::Unsupported(_)));
    }

    #[test]
    fn printing() {
        let dt = DateTimeValue::of_millis(1_609_459_200_123, 0); // 2021-01-01T00:00:00.123Z
        let f = |p: &str| Formatter::of_pattern(p).unwrap().format(&dt).unwrap();
        assert_eq!(f("yyyy-MM-dd'T'HH:mm:ss.SSSXXX"), "2021-01-01T00:00:00.123Z");
        assert_eq!(f("EEE, d MMM yyyy hh:mm a"), "Fri, 1 Jan 2021 12:00 AM");
        assert_eq!(f("uuuuu"), "02021");
        assert_eq!(f("yy"), "21");
        assert_eq!(f("Z"), "+0000");
        let mut b = Builder::new();
        let year = b.value_range(Field::Year, 4, 9, SignStyle::ExceedsPad).build(ResolverStyle::Strict);
        assert_eq!(year.format(&DateTimeValue::of_millis(253_402_300_800_000, 0)).unwrap(), "+10000");
        let neg = DateTimeValue::of_millis(-62_198_755_200_000, 3600);
        assert_eq!(Formatter::of_pattern("uuuu").unwrap().format(&neg).unwrap(), "-0001");
        assert_eq!(Formatter::of_pattern("ZZZZZ").unwrap().format(&neg).unwrap(), "+01:00");
    }

    /// The texts each locale prints and a strict parse reads, as a 9.6.0
    /// node prints and parses them
    #[test]
    fn locale_texts() {
        let wed = DateTimeValue::of_millis(1_798_038_000_000, 0); // 2026-12-23T15:00:00Z
        let sat = DateTimeValue::of_millis(1_797_638_400_000, 0); // 2026-12-19T00:00:00Z
        let bc = DateTimeValue::of_millis(-63_555_000_000_000, 0); // 45 BC, a Monday in January at 17:00
        let f = |l: Locale, p: &str, dt: &DateTimeValue| Formatter::of_pattern(p).unwrap().with_locale(l).format(dt).unwrap();
        let all = |l: Locale, p: &str| format!("{}|{}|{}", f(l, p, &wed), f(l, p, &sat), f(l, p, &bc));
        use Locale::*;
        // Locale.ROOT
        assert_eq!(all(Root, "MMM MMMM MMMMM LLL LLLL LLLLL"), "Dec Dec 12 Dec Dec 12|Dec Dec 12 Dec Dec 12|Jan Jan 1 Jan Jan 1");
        assert_eq!(all(Root, "E EEEE EEEEE ccc cccc ccccc eee eeee"), "Wed Wed W Wed Wed W Wed Wed|Sat Sat S Sat Sat S Sat Sat|Mon Mon M Mon Mon M Mon Mon");
        assert_eq!(f(Root, "QQQ QQQQ QQQQQ qqq qqqq qqqqq", &wed), "Q4 Q4 4 4 Q4 4");
        assert_eq!(all(Root, "G GGGG GGGGG a"), "CE CE CE PM|CE CE CE AM|BCE BCE BCE PM");
        // Locale.ENGLISH
        assert_eq!(all(English, "MMM MMMM MMMMM LLLL"), "Dec December D December|Dec December D December|Jan January J January");
        assert_eq!(f(English, "E EEEE EEEEE cccc", &sat), "Sat Saturday S Saturday");
        assert_eq!(f(English, "QQQ QQQQ qqq qqqq", &wed), "Q4 4th quarter Q4 4th quarter");
        assert_eq!(all(English, "G GGGG GGGGG"), "AD Anno Domini A|AD Anno Domini A|BC Before Christ B");
        // French
        assert_eq!(f(French, "MMM MMMM MMMMM LLL", &wed), "déc. décembre D déc.");
        assert_eq!(f(French, "E EEEE EEEEE ccc cccc", &sat), "sam. samedi S sam. samedi");
        assert_eq!(f(French, "QQQ QQQQ qqq qqqq a", &wed), "T4 4e trimestre T4 4e trimestre PM");
        assert_eq!(all(French, "G|GGGG|GGGGG"), "ap. J.-C.|après Jésus-Christ|ap. J.-C.|ap. J.-C.|après Jésus-Christ|ap. J.-C.|av. J.-C.|avant Jésus-Christ|av. J.-C.");
        // German: the standalone abbreviations have no period
        assert_eq!(all(German, "MMM LLL MMMM"), "Dez. Dez Dezember|Dez. Dez Dezember|Jan. Jan Januar");
        assert_eq!(f(German, "E ccc EEEE EEEEE", &wed), "Mi. Mi Mittwoch M");
        assert_eq!(f(German, "QQQ QQQQ G GGGG", &wed), "Q4 4. Quartal n. Chr. n. Chr.");
        assert_eq!(f(German, "G", &bc), "v. Chr.");
        // a strict parse reads the style asked for, in the locale's texts
        let parses = |l: Locale, p: &str, t: &str| Formatter::of_pattern(p).unwrap().with_locale(l).parse(t).is_ok();
        assert!(parses(Root, "EEEE d MMMM yyyy", "Wed 23 Dec 2026"));
        assert!(!parses(Root, "EEEE d MMMM yyyy", "Wednesday 23 December 2026"));
        assert!(parses(Root, "QQQQ yyyy", "Q4 2026"));
        assert!(!parses(Root, "QQQQ yyyy", "4th quarter 2026"));
        assert!(parses(Root, "yyyy G", "2026 CE"));
        assert!(!parses(Root, "yyyy G", "2026 AD"));
        assert!(parses(English, "EEEE d MMMM yyyy", "Wednesday 23 December 2026"));
        assert!(!parses(English, "EEE d MMM yyyy", "wed 23 dec 2026"));
        assert!(parses(French, "EEEE d MMMM yyyy", "mercredi 23 décembre 2026"));
        assert!(parses(French, "E, d MMM yyyy HH:mm:ss Z", "mer., 6 déc. 2000 02:55:00 -0800"));
        assert!(!parses(French, "EEE d MMM yyyy", "mer 23 déc 2026"));
        assert!(parses(French, "QQQQ yyyy", "4e trimestre 2026"));
        assert!(parses(French, "yyyy G", "2026 ap. J.-C."));
        assert!(parses(German, "EEE d MMM yyyy", "Mi. 23 Dez. 2026"));
        assert!(parses(German, "QQQQ yyyy", "4. Quartal 2026"));
        assert!(parses(German, "yyyy G", "2026 n. Chr."));
        assert!(!parses(German, "yyyy G", "2026 AD"));
    }
}
