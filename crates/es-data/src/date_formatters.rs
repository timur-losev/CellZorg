// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/time/DateFormatters.java
//   server/src/main/java/org/elasticsearch/common/time/FormatNames.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The built-in date formats by name, DateFormatters.forPattern (a name, the
// two fast patterns, else a java.time pattern compiled STRICT with
// Locale.ROOT), and DateFormatters.from, which turns whatever a parser read
// into a date-time with defaults for the missing parts: midnight, the first
// of the month, January 1st, 1970 for a time alone.
//
// Each named format is the printer and parsers Elasticsearch builds, call
// for call: `newDateFormatter(name, printer, parsers...)` prints with the
// first formatter and parses with the others (or with the only one).
// Formatters built with ofPattern or a bare toFormatter resolve SMART;
// the others ask for STRICT (strict_date's parser is LENIENT). The zone
// formatters of the *_time formats come in three: the printer appends an
// offset "+HH:MM" printing UTC as "Z", one parser takes a zone id or
// offset, the other an offset without a colon.
//
// JVM artifact not carried over: the formatters as static singletons; the
// table is built once and cloned out.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::date::{
    Accessor, DateFormatter, DateParseError, DecimalSeparator, Epoch, FastField, FastParser, FormatError, Parser, Printer,
    TimezonePresence, Zoned,
};
use crate::java_time::{check_valid, Builder, Date, Field, Formatter, Locale, PatternError, ResolverStyle, SignStyle, Time, WeekDef, Zone};

const STRICT: ResolverStyle = ResolverStyle::Strict;
const NN: SignStyle = SignStyle::NotNegative;
const XP: SignStyle = SignStyle::ExceedsPad;
const NORMAL: SignStyle = SignStyle::Normal;

trait Pattern {
    /// appendPattern of a pattern known to be valid
    fn pat(&mut self, p: &str) -> &mut Self;
}

impl Pattern for Builder {
    fn pat(&mut self, p: &str) -> &mut Self {
        self.pattern(p).expect("a valid built-in pattern")
    }
}

fn b() -> Builder {
    Builder::new()
}

/// DateTimeFormatter.ofPattern(p, Locale.ROOT): SMART resolving.
fn of_pattern(p: &str) -> Formatter {
    Formatter::of_pattern_with(p, ResolverStyle::Smart).expect("a valid built-in pattern")
}

/// newDateFormatter(format, formatter): one formatter prints and parses.
fn single(name: &str, f: Formatter) -> DateFormatter {
    DateFormatter::new(name, Printer::java(f.clone()), vec![Parser::java(f)])
}

/// newDateFormatter(format, printer, parsers...).
fn printing(name: &str, printer: Formatter, parsers: Vec<Formatter>) -> DateFormatter {
    DateFormatter::new(name, Printer::java(printer), parsers.into_iter().map(Parser::java).collect())
}

/// JavaDateFormatter(format, printer, FastDateTimeParser).
fn fast(name: &str, printer: Formatter, parser: FastParser) -> DateFormatter {
    DateFormatter::new(name, Printer::java(printer), vec![Parser::Fast(parser)])
}

/// builder.append(base).appendOffset("+HH:MM", "Z"), STRICT.
fn with_offset(base: &Formatter) -> Formatter {
    b().append(base).offset("+HH:MM", "Z").build(STRICT)
}

/// builder.append(base).appendZoneOrOffsetId(), STRICT.
fn with_zone(base: &Formatter) -> Formatter {
    b().append(base).zone_or_offset_id().build(STRICT)
}

/// builder.append(parts...), STRICT.
fn concat(parts: &[&Formatter]) -> Formatter {
    let mut builder = b();
    for p in parts {
        builder.append(p);
    }
    builder.build(STRICT)
}

/// The usual zoned format: `printer` with an offset; parsers `parser`
/// with a zone id or offset, and with an offset without colon.
fn zoned(name: &str, printer: &Formatter, parser: &Formatter, no_colon: &Formatter) -> DateFormatter {
    printing(name, with_offset(printer), vec![with_zone(parser), concat(&[parser, no_colon])])
}

/// DateTimeFormatter.ISO_LOCAL_DATE with a resolver style.
fn iso_local_date(style: ResolverStyle) -> Formatter {
    b().value_range(Field::Year, 4, 10, XP)
        .literal_char('-')
        .value_fixed(Field::MonthOfYear, 2)
        .literal_char('-')
        .value_fixed(Field::DayOfMonth, 2)
        .build(style)
}

/// The built-in formats by name.
#[allow(clippy::too_many_lines)]
fn build_table() -> HashMap<&'static str, DateFormatter> {
    use FastField::{Day, Hour, Minute, Month, Nano, Second};
    use Field::{
        DayOfMonth, DayOfWeek, DayOfYear, HourOfDay, IsoWeekBasedYear, IsoWeekOfWeekBasedYear, MinuteOfHour, MonthOfYear,
        NanoOfSecond, SecondOfMinute, Year,
    };
    let wby = Field::WeekBasedYear(WeekDef::ISO);
    let wowby = Field::WeekOfWeekBasedYear(WeekDef::ISO);
    let local_dow = Field::LocalDayOfWeek(WeekDef::ISO);
    let mut t: HashMap<&'static str, DateFormatter> = HashMap::new();
    let mut add = |f: DateFormatter| {
        let name: &'static str = Box::leak(f.pattern().to_string().into_boxed_str());
        t.insert(name, f);
    };

    let tz_no_colon = b().offset("+HHmm", "Z").build(STRICT);
    let strict_year_month_day_printer = b()
        .value_range(Year, 4, 9, XP)
        .optional_start()
        .literal("-")
        .value_range(MonthOfYear, 2, 2, NN)
        .optional_start()
        .literal_char('-')
        .value_range(DayOfMonth, 2, 2, NN)
        .optional_end()
        .optional_end()
        .build(STRICT);
    let strict_year_month_day = b()
        .value_range(Year, 4, 4, XP)
        .optional_start()
        .literal("-")
        .value_range(MonthOfYear, 2, 2, NN)
        .optional_start()
        .literal_char('-')
        .value_range(DayOfMonth, 2, 2, NN)
        .optional_end()
        .optional_end()
        .build(STRICT);
    let strict_hour_minute_second = b()
        .value_range(HourOfDay, 2, 2, NN)
        .literal_char(':')
        .value_range(MinuteOfHour, 2, 2, NN)
        .literal_char(':')
        .value_range(SecondOfMinute, 2, 2, NN)
        .build(STRICT);
    let optional_time_printer = |fraction_max: usize| {
        b().append(&strict_year_month_day_printer)
            .literal_char('T')
            .optional_start()
            .value_range(HourOfDay, 2, 2, NN)
            .optional_start()
            .literal_char(':')
            .value_range(MinuteOfHour, 2, 2, NN)
            .optional_start()
            .literal_char(':')
            .value_range(SecondOfMinute, 2, 2, NN)
            .optional_start()
            .fraction(NanoOfSecond, 3, fraction_max, true)
            .optional_end()
            .optional_end()
            .optional_start()
            .offset("+HH:MM", "Z")
            .optional_end()
            .optional_end()
            .optional_end()
            .build(STRICT)
    };
    let strict_date_optional_time_printer = optional_time_printer(3);
    let all = DecimalSeparator::Both;
    let optional_zone = TimezonePresence::Optional;
    let no_zone = TimezonePresence::Forbidden;
    let zone = TimezonePresence::Mandatory;

    add(fast(
        "strict_date_optional_time",
        strict_date_optional_time_printer.clone(),
        FastParser::new(&[], false, None, all, optional_zone),
    ));
    add(fast(
        "strict_date_optional_time_nanos",
        optional_time_printer(9),
        FastParser::new(&[Hour, Minute, Second], true, None, all, optional_zone),
    ));
    add(fast("iso8601", strict_date_optional_time_printer.clone(), FastParser::new(&[], false, None, all, optional_zone)));
    add(fast(
        "yyyy-MM-dd HH:mm:ss",
        b().pat("yyyy-MM-dd HH:mm:ss").build(STRICT),
        FastParser::new(&[Month, Day, Hour, Minute, Second], false, Some(Second), all, no_zone).with_separator(' '),
    ));
    add(fast(
        "yyyy-MM-dd",
        b().pat("yyyy-MM-dd").build(STRICT),
        FastParser::new(&[Month, Day], false, Some(Day), all, no_zone),
    ));

    // basic formats
    let basic_time_no_millis_base = b()
        .value_range(HourOfDay, 2, 2, NN)
        .value_range(MinuteOfHour, 2, 2, NN)
        .value_range(SecondOfMinute, 2, 2, NN)
        .build(STRICT);
    add(zoned("basic_time_no_millis", &basic_time_no_millis_base, &basic_time_no_millis_base, &tz_no_colon));
    let basic_time = |fraction_min: usize, fraction_max: usize| {
        b().value_range(HourOfDay, 2, 2, NN)
            .value_range(MinuteOfHour, 2, 2, NN)
            .value_range(SecondOfMinute, 2, 2, NN)
            .fraction(NanoOfSecond, fraction_min, fraction_max, true)
            .build(STRICT)
    };
    let basic_time_formatter = basic_time(1, 9);
    let basic_time_printer = basic_time(3, 3);
    add(zoned("basic_time", &basic_time_printer, &basic_time_formatter, &tz_no_colon));
    let basic_t_time_printer = b().literal("T").append(&basic_time_printer).build(STRICT);
    let basic_t_time_formatter = b().literal("T").append(&basic_time_formatter).build(STRICT);
    add(printing(
        "basic_t_time",
        with_offset(&basic_t_time_printer),
        vec![
            with_zone(&basic_t_time_formatter),
            // toFormatter(Locale.ROOT) without a resolver style: SMART
            b().append(&basic_t_time_formatter).append(&tz_no_colon).build(ResolverStyle::Smart),
        ],
    ));
    let t_basic_time_no_millis = b().literal("T").append(&basic_time_no_millis_base).build(STRICT);
    add(zoned("basic_t_time_no_millis", &t_basic_time_no_millis, &t_basic_time_no_millis, &tz_no_colon));
    let basic_year_month_day = |year_max: usize| {
        b().value_range(Year, 4, year_max, NORMAL)
            .value_range(MonthOfYear, 2, 2, NN)
            .value_range(DayOfMonth, 2, 2, NN)
            .build(STRICT)
    };
    let basic_year_month_day_printer = basic_year_month_day(10);
    let basic_year_month_day_formatter = basic_year_month_day(4);
    let basic_date_time_formatter = concat(&[&basic_year_month_day_formatter, &basic_t_time_formatter]);
    let basic_date_time_printer = concat(&[&basic_year_month_day_printer, &basic_t_time_printer]);
    add(zoned("basic_date_time", &basic_date_time_printer, &basic_date_time_formatter, &tz_no_colon));
    let basic_date_t = b().append(&basic_year_month_day_formatter).literal("T").build(STRICT);
    let basic_date_t_printer = b().append(&basic_year_month_day_printer).literal("T").build(STRICT);
    add(zoned(
        "basic_date_time_no_millis",
        &concat(&[&basic_date_t_printer, &basic_time_no_millis_base]),
        &concat(&[&basic_date_t, &basic_time_no_millis_base]),
        &tz_no_colon,
    ));
    add(single("basic_ordinal_date", of_pattern("uuuuDDD")));
    let yyyy_ddd = b().pat("yyyyDDD").build(STRICT);
    add(zoned(
        "basic_ordinal_date_time",
        &concat(&[&yyyy_ddd, &basic_t_time_printer]),
        &concat(&[&yyyy_ddd, &basic_t_time_formatter]),
        &tz_no_colon,
    ));
    let uuuu_ddd_t = b().pat("uuuuDDD").literal("T").append(&basic_time_no_millis_base).build(STRICT);
    add(zoned("basic_ordinal_date_time_no_millis", &uuuu_ddd_t, &uuuu_ddd_t, &tz_no_colon));
    let basic_week_date_formatter = b()
        .value(IsoWeekBasedYear)
        .literal("W")
        .value_range(IsoWeekOfWeekBasedYear, 1, 2, SignStyle::Never)
        .value(DayOfWeek)
        .build(STRICT);
    let strict_basic_week_date_formatter = b()
        .parse_strict()
        .value_fixed(IsoWeekBasedYear, 4)
        .literal("W")
        .value_range(IsoWeekOfWeekBasedYear, 1, 2, SignStyle::Never)
        .value(DayOfWeek)
        .build(STRICT);
    let strict_basic_week_date_printer = b()
        .parse_strict()
        .value_range(IsoWeekBasedYear, 4, 10, NORMAL)
        .literal("W")
        .value_range(IsoWeekOfWeekBasedYear, 2, 2, SignStyle::Never)
        .value(DayOfWeek)
        .build(STRICT);
    add(printing("strict_basic_week_date", strict_basic_week_date_printer.clone(), vec![strict_basic_week_date_formatter.clone()]));
    let sbwd_t_hms = b()
        .append(&strict_basic_week_date_printer)
        .literal("T")
        .value_range(HourOfDay, 2, 2, NN)
        .value_range(MinuteOfHour, 2, 2, NN)
        .value_range(SecondOfMinute, 2, 2, NN)
        .build(STRICT);
    add(zoned("strict_basic_week_date_time_no_millis", &sbwd_t_hms, &sbwd_t_hms, &tz_no_colon));
    let sbwd_t_fraction = b()
        .append(&strict_basic_week_date_formatter)
        .literal("T")
        .value_range(HourOfDay, 2, 2, NN)
        .value_range(MinuteOfHour, 2, 2, NN)
        .value_range(SecondOfMinute, 2, 2, NN)
        .fraction(NanoOfSecond, 1, 9, true)
        .build(STRICT);
    add(printing(
        "strict_basic_week_date_time",
        concat(&[&strict_basic_week_date_printer, &of_pattern("'T'HHmmss.SSSX")]),
        vec![with_zone(&sbwd_t_fraction), concat(&[&sbwd_t_fraction, &tz_no_colon])],
    ));

    // strict formats
    add(single("strict_date", iso_local_date(ResolverStyle::Lenient)));
    add(single("strict_date_hour", of_pattern("uuuu-MM-dd'T'HH")));
    add(single("strict_date_hour_minute", of_pattern("uuuu-MM-dd'T'HH:mm")));
    add(single("strict_year_month_day", strict_year_month_day.clone()));
    add(fast(
        "strict_year_month",
        b().value_range(Year, 4, 4, XP).literal("-").value_range(MonthOfYear, 2, 2, NN).build(STRICT),
        FastParser::new(&[Month], false, Some(Month), all, no_zone),
    ));
    add(fast(
        "strict_year",
        b().value_range(Year, 4, 4, XP).build(STRICT),
        FastParser::new(&[], false, Some(FastField::Year), all, no_zone),
    ));
    add(single("strict_hour_minute_second", strict_hour_minute_second.clone()));
    let strict_date_printer = b()
        .append(&strict_year_month_day)
        .literal_char('T')
        .append(&strict_hour_minute_second)
        .fraction(NanoOfSecond, 3, 9, true)
        .offset("+HH:MM", "Z")
        .build(STRICT);
    add(fast(
        "strict_date_time",
        strict_date_printer,
        FastParser::new(&[Month, Day, Hour, Minute, Second], false, None, DecimalSeparator::Dot, zone),
    ));
    let strict_ordinal_date_time_no_millis_base = b()
        .value_range(Year, 4, 4, XP)
        .literal_char('-')
        .value_range(DayOfYear, 3, 3, NN)
        .literal_char('T')
        .append(&strict_hour_minute_second)
        .build(STRICT);
    add(zoned(
        "strict_ordinal_date_time_no_millis",
        &strict_ordinal_date_time_no_millis_base,
        &strict_ordinal_date_time_no_millis_base,
        &tz_no_colon,
    ));
    let strict_date_time_no_millis_formatter = b()
        .append(&strict_year_month_day)
        .literal_char('T')
        .append(&strict_hour_minute_second)
        .build(STRICT);
    add(fast(
        "strict_date_time_no_millis",
        with_offset(&strict_date_time_no_millis_formatter),
        FastParser::new(&[Month, Day, Hour, Minute, Second], false, Some(Second), all, zone),
    ));
    let strict_hms_millis_formatter = b().append(&strict_hour_minute_second).fraction(NanoOfSecond, 1, 9, true).build(STRICT);
    let strict_hms_millis_printer = b().append(&strict_hour_minute_second).fraction(NanoOfSecond, 3, 3, true).build(STRICT);
    add(printing("strict_hour_minute_second_millis", strict_hms_millis_printer.clone(), vec![strict_hms_millis_formatter.clone()]));
    add(printing("strict_hour_minute_second_fraction", strict_hms_millis_printer.clone(), vec![strict_hms_millis_formatter.clone()]));
    let date_t_hms_millis_printer = b().append(&strict_year_month_day).literal("T").append(&strict_hms_millis_printer).build(STRICT);
    for name in ["strict_date_hour_minute_second_fraction", "strict_date_hour_minute_second_millis"] {
        add(fast(
            name,
            date_t_hms_millis_printer.clone(),
            FastParser::new(&[Month, Day, Hour, Minute, Second, Nano], false, None, DecimalSeparator::Dot, no_zone),
        ));
    }
    add(single("strict_hour", of_pattern("HH")));
    add(single("strict_hour_minute", of_pattern("HH:mm")));
    let strict_ordinal_date_time = |fraction_min: usize| {
        b().value_range(Year, 4, 4, XP)
            .literal_char('-')
            .value_range(DayOfYear, 3, 3, NN)
            .literal_char('T')
            .pat("HH:mm")
            .optional_start()
            .literal_char(':')
            .value_range(SecondOfMinute, 2, 2, NN)
            .fraction(NanoOfSecond, fraction_min, 9, true)
            .optional_end()
            .build(STRICT)
    };
    let strict_ordinal_date_time_printer = strict_ordinal_date_time(3);
    add(zoned(
        "strict_ordinal_date_time",
        &strict_ordinal_date_time_printer,
        &strict_ordinal_date_time(1),
        &tz_no_colon,
    ));
    let strict_time = |fraction: Option<(usize, usize)>| {
        let mut builder = b();
        builder
            .value_range(HourOfDay, 2, 2, NN)
            .literal_char(':')
            .value_range(MinuteOfHour, 2, 2, NN)
            .literal_char(':')
            .value_range(SecondOfMinute, 2, 2, NN);
        if let Some((min, max)) = fraction {
            builder.fraction(NanoOfSecond, min, max, true);
        }
        builder.build(STRICT)
    };
    let strict_time_formatter_base = strict_time(Some((1, 9)));
    let strict_time_printer = strict_time(Some((3, 3)));
    let strict_time_no_millis_base = strict_time(None);
    add(zoned("strict_time", &strict_time_printer, &strict_time_formatter_base, &tz_no_colon));
    let tee = |f: &Formatter| b().literal_char('T').append(f).build(STRICT);
    add(zoned("strict_t_time", &tee(&strict_time_printer), &tee(&strict_time_formatter_base), &tz_no_colon));
    add(zoned("strict_time_no_millis", &strict_time_no_millis_base, &strict_time_no_millis_base, &tz_no_colon));
    let t_strict_time_no_millis = tee(&strict_time_no_millis_base);
    add(zoned("strict_t_time_no_millis", &t_strict_time_no_millis, &t_strict_time_no_millis, &tz_no_colon));
    let iso_week_date = b()
        .parse_case_insensitive()
        .value_range(IsoWeekBasedYear, 4, 10, XP)
        .literal("-W")
        .value_fixed(IsoWeekOfWeekBasedYear, 2)
        .literal_char('-')
        .value_fixed(DayOfWeek, 1)
        .build(STRICT);
    let iso_week_date_t = b().append(&iso_week_date).literal_char('T').build(STRICT);
    add(single("strict_week_date", iso_week_date.clone()));
    let iwdt_no_millis = concat(&[&iso_week_date_t, &strict_time_no_millis_base]);
    add(zoned("strict_week_date_time_no_millis", &iwdt_no_millis, &iwdt_no_millis, &tz_no_colon));
    add(zoned(
        "strict_week_date_time",
        &concat(&[&iso_week_date_t, &strict_time_printer]),
        &concat(&[&iso_week_date_t, &strict_time_formatter_base]),
        &tz_no_colon,
    ));
    add(single("strict_weekyear", b().value_range(wby, 4, 10, XP).build(STRICT)));
    let strict_weekyear_week_formatter =
        b().value_range(wby, 4, 10, XP).literal("-W").value_range(wowby, 2, 2, NN).build(STRICT);
    add(single("strict_weekyear_week", strict_weekyear_week_formatter.clone()));
    let strict_weekyear_week_day = b().append(&strict_weekyear_week_formatter).literal("-").value(local_dow).build(STRICT);
    add(single("strict_weekyear_week_day", strict_weekyear_week_day.clone()));
    add(fast(
        "strict_date_hour_minute_second",
        of_pattern("uuuu-MM-dd'T'HH:mm:ss"),
        FastParser::new(&[Month, Day, Hour, Minute, Second], false, Some(Second), all, no_zone),
    ));
    add(DateFormatter::new(
        "basic_date",
        Printer::Java {
            formatter: b()
                .value_range(Year, 4, 10, NORMAL)
                .value_range(MonthOfYear, 2, 2, NN)
                .value_range(DayOfMonth, 2, 2, NN)
                .build(STRICT),
            utc: true,
        },
        vec![Parser::Java {
            formatter: b()
                .value_range(Year, 1, 4, NORMAL)
                .value_range(MonthOfYear, 1, 2, NN)
                .value_range(DayOfMonth, 1, 2, NN)
                .build(STRICT),
            utc: true,
        }],
    ));
    let strict_ordinal_date_formatter = b()
        .parse_case_insensitive()
        .value_range(Year, 4, 4, XP)
        .literal_char('-')
        .value_fixed(DayOfYear, 3)
        .optional_start()
        .build(STRICT);
    add(single("strict_ordinal_date", strict_ordinal_date_formatter));

    // lenient formats
    let date_formatter = b()
        .value_range(Year, 1, 9, NORMAL)
        .optional_start()
        .literal_char('-')
        .value_range(MonthOfYear, 1, 2, NN)
        .optional_start()
        .literal_char('-')
        .value_range(DayOfMonth, 1, 2, NN)
        .optional_end()
        .optional_end()
        .build(STRICT);
    let hour_minute_formatter =
        b().value_range(HourOfDay, 1, 2, NN).literal_char(':').value_range(MinuteOfHour, 1, 2, NN).build(STRICT);
    add(printing(
        "date_optional_time",
        strict_date_optional_time_printer.clone(),
        vec![b()
            .append(&date_formatter)
            .optional_start()
            .literal_char('T')
            .optional_start()
            .value_range(HourOfDay, 1, 2, NN)
            .optional_start()
            .literal_char(':')
            .value_range(MinuteOfHour, 1, 2, NN)
            .optional_start()
            .literal_char(':')
            .value_range(SecondOfMinute, 1, 2, NN)
            .optional_end()
            .optional_start()
            .fraction(NanoOfSecond, 1, 9, true)
            .optional_end()
            .optional_start()
            .literal_char(',')
            .fraction(NanoOfSecond, 1, 9, false)
            .optional_end()
            .optional_start()
            .zone_or_offset_id()
            .optional_end()
            .optional_start()
            .offset("+HHmm", "Z")
            .optional_end()
            .optional_end()
            .optional_end()
            .optional_end()
            .build(STRICT)],
    ));
    let hour_minute_second_formatter =
        b().append(&hour_minute_formatter).literal(":").value_range(SecondOfMinute, 1, 2, NN).build(STRICT);
    let hms_fraction = |max: usize| {
        b().value_range(HourOfDay, 1, 2, NN)
            .literal_char(':')
            .value_range(MinuteOfHour, 1, 2, NN)
            .literal_char(':')
            .value_range(SecondOfMinute, 1, 2, NN)
            .fraction(NanoOfSecond, 1, max, true)
            .build(STRICT)
    };
    let hour_minute_second_millis_formatter = hms_fraction(3);
    let hour_minute_second_fraction_formatter = hms_fraction(9);
    let ordinal_date_formatter =
        b().value_range(Year, 4, 10, XP).literal_char('-').value_range(DayOfYear, 1, 3, NN).build(STRICT);
    let ordinal_date_printer = b().value_range(Year, 4, 10, XP).literal_char('-').value_range(DayOfYear, 3, 3, NN).build(STRICT);
    add(printing("ordinal_date", ordinal_date_printer, vec![ordinal_date_formatter.clone()]));
    let time_no_millis_formatter = b()
        .value_range(HourOfDay, 1, 2, NN)
        .literal_char(':')
        .value_range(MinuteOfHour, 1, 2, NN)
        .literal_char(':')
        .value_range(SecondOfMinute, 1, 2, NN)
        .build(STRICT);
    let t_time_no_millis_formatter = b().literal("T").append(&time_no_millis_formatter).build(STRICT);
    let time_prefix = b().append(&time_no_millis_formatter).fraction(NanoOfSecond, 1, 9, true).build(STRICT);
    let week_date_formatter = b()
        .value_range(IsoWeekBasedYear, 4, 10, XP)
        .literal("-W")
        .value_range(IsoWeekOfWeekBasedYear, 1, 2, NN)
        .literal_char('-')
        .value_fixed(DayOfWeek, 1)
        .build(STRICT);
    add(single("weekyear", b().value(wby).build(STRICT)));
    add(single("year", b().value(Year).build(STRICT)));
    let date_t = |f: &Formatter| b().append(&date_formatter).literal("T").append(f).build(STRICT);
    add(printing(
        "date_hour",
        of_pattern("uuuu-MM-dd'T'HH"),
        vec![b().append(&date_formatter).literal("T").value_range(HourOfDay, 1, 2, NN).build(STRICT)],
    ));
    add(printing(
        "date_hour_minute_second_millis",
        date_t_hms_millis_printer.clone(),
        vec![date_t(&hour_minute_second_millis_formatter)],
    ));
    add(printing(
        "date_hour_minute_second_fraction",
        date_t_hms_millis_printer.clone(),
        vec![date_t(&hour_minute_second_fraction_formatter)],
    ));
    add(printing("date_hour_minute", of_pattern("uuuu-MM-dd'T'HH:mm"), vec![date_t(&hour_minute_formatter)]));
    add(printing("date_hour_minute_second", of_pattern("uuuu-MM-dd'T'HH:mm:ss"), vec![date_t(&hour_minute_second_formatter)]));
    let date_time_formatter = b()
        .append(&date_formatter)
        .literal_char('T')
        .append(&hour_minute_formatter)
        .optional_start()
        .literal_char(':')
        .value_range(SecondOfMinute, 1, 2, NN)
        .fraction(NanoOfSecond, 1, 9, true)
        .optional_end()
        .build(STRICT);
    add(printing(
        "date_time",
        strict_date_optional_time_printer.clone(),
        vec![with_offset(&date_time_formatter), concat(&[&date_time_formatter, &tz_no_colon])],
    ));
    add(printing("basic_week_date", strict_basic_week_date_printer.clone(), vec![basic_week_date_formatter.clone()]));
    add(printing("date", iso_local_date(STRICT), vec![date_formatter.clone()]));
    let date_time_no_millis_printer = b()
        .append(&iso_local_date(ResolverStyle::Lenient))
        .literal_char('T')
        .pat("HH:mm")
        .literal_char(':')
        .value_range(SecondOfMinute, 2, 2, NN)
        .zone_id()
        .build(STRICT);
    let date_time_prefix = b()
        .append(&date_formatter)
        .literal_char('T')
        .append(&hour_minute_formatter)
        .optional_start()
        .literal_char(':')
        .value_range(SecondOfMinute, 1, 2, NN)
        .optional_end()
        .build(STRICT);
    add(printing(
        "date_time_no_millis",
        date_time_no_millis_printer,
        vec![
            with_offset(&date_time_prefix),
            concat(&[&date_time_prefix, &tz_no_colon]),
            b().append(&date_time_prefix).optional_start().zone_or_offset_id().optional_end().build(STRICT),
            b().append(&date_time_prefix).optional_start().append(&tz_no_colon).optional_end().build(STRICT),
        ],
    ));
    add(printing("hour_minute_second_millis", strict_hms_millis_printer.clone(), vec![hour_minute_second_millis_formatter]));
    add(printing("hour_minute_second_fraction", strict_hms_millis_printer, vec![hour_minute_second_fraction_formatter]));
    add(printing("hour_minute", of_pattern("HH:mm"), vec![hour_minute_formatter.clone()]));
    add(printing(
        "hour_minute_second",
        strict_hour_minute_second.clone(),
        vec![b().append(&hour_minute_formatter).literal(":").value_range(SecondOfMinute, 1, 2, NN).build(STRICT)],
    ));
    add(printing("hour", of_pattern("HH"), vec![b().value_range(HourOfDay, 1, 2, NN).build(STRICT)]));
    let ordinal_date_time_formatter_base = b()
        .append(&ordinal_date_formatter)
        .literal_char('T')
        .append(&hour_minute_formatter)
        .optional_start()
        .literal_char(':')
        .value_range(SecondOfMinute, 1, 2, NN)
        .fraction(NanoOfSecond, 1, 9, true)
        .optional_end()
        .build(STRICT);
    add(zoned("ordinal_date_time", &strict_ordinal_date_time_printer, &ordinal_date_time_formatter_base, &tz_no_colon));
    let ordinal_date_time_no_millis_base =
        b().append(&ordinal_date_formatter).literal_char('T').append(&hour_minute_second_formatter).build(STRICT);
    add(zoned(
        "ordinal_date_time_no_millis",
        &strict_ordinal_date_time_no_millis_base,
        &ordinal_date_time_no_millis_base,
        &tz_no_colon,
    ));
    let wd_t_time_prefix = b().append(&week_date_formatter).literal("T").append(&time_prefix).build(STRICT);
    add(zoned(
        "week_date_time",
        &concat(&[&iso_week_date_t, &strict_time_printer]),
        &wd_t_time_prefix,
        &tz_no_colon,
    ));
    add(zoned(
        "week_date_time_no_millis",
        &iwdt_no_millis,
        &concat(&[&week_date_formatter, &t_time_no_millis_formatter]),
        &tz_no_colon,
    ));
    add(printing(
        "basic_week_date_time",
        concat(&[&strict_basic_week_date_printer, &of_pattern("'T'HHmmss.SSSX")]),
        {
            let base = concat(&[&basic_week_date_formatter, &basic_t_time_formatter]);
            vec![with_zone(&base), concat(&[&base, &tz_no_colon])]
        },
    ));
    add(printing(
        "basic_week_date_time_no_millis",
        concat(&[&strict_basic_week_date_printer, &of_pattern("'T'HHmmssX")]),
        {
            let base = b().append(&basic_week_date_formatter).literal("T").append(&basic_time_no_millis_base).build(STRICT);
            vec![with_zone(&base), concat(&[&base, &tz_no_colon])]
        },
    ));
    add(zoned("time", &strict_time_printer, &time_prefix, &tz_no_colon));
    add(zoned("time_no_millis", &strict_time_no_millis_base, &time_no_millis_formatter, &tz_no_colon));
    add(zoned(
        "t_time",
        &tee(&strict_time_printer),
        &b().literal("T").append(&time_prefix).build(STRICT),
        &tz_no_colon,
    ));
    add(zoned("t_time_no_millis", &b().literal("T").append(&strict_time_no_millis_base).build(STRICT), &t_time_no_millis_formatter, &tz_no_colon));
    add(printing(
        "year_month",
        b().value_range(Year, 4, 10, XP).literal("-").value_range(MonthOfYear, 2, 2, NN).build(STRICT),
        vec![b().value(Year).literal("-").value(MonthOfYear).build(STRICT)],
    ));
    add(printing(
        "year_month_day",
        strict_year_month_day.clone(),
        vec![b().value(Year).literal("-").value(MonthOfYear).literal("-").value(DayOfMonth).build(STRICT)],
    ));
    add(printing("week_date", iso_week_date, vec![week_date_formatter]));
    add(printing(
        "weekyear_week",
        strict_weekyear_week_formatter.clone(),
        vec![b().value(wby).literal("-W").value(wowby).build(STRICT)],
    ));
    add(printing(
        "weekyear_week_day",
        strict_weekyear_week_day,
        vec![b().value(wby).literal("-W").value(wowby).literal("-").value(local_dow).build(STRICT)],
    ));

    // EpochTime
    add(DateFormatter::new(
        "epoch_second",
        Printer::EpochSecond,
        vec![Parser::Epoch(Epoch::Seconds { round_up: false }), Parser::Epoch(Epoch::SecondsEndingInPeriod { round_up: false })],
    ));
    add(DateFormatter::with_round_up(
        "epoch_millis",
        Printer::EpochMillis,
        vec![
            Parser::Epoch(Epoch::MillisWoNanosRounding),
            Parser::Epoch(Epoch::MillisWNanos),
            Parser::Epoch(Epoch::MillisEndingInPeriod),
        ],
        vec![
            Parser::Epoch(Epoch::MillisWoNanos),
            Parser::Epoch(Epoch::MillisWNanos),
            Parser::Epoch(Epoch::MillisEndingInPeriod),
        ],
    ));
    t
}

fn table() -> &'static HashMap<&'static str, DateFormatter> {
    static T: OnceLock<HashMap<&'static str, DateFormatter>> = OnceLock::new();
    T.get_or_init(build_table)
}

/// Whether `name` is a built-in format (FormatNames).
pub fn is_named(name: &str) -> bool {
    table().contains_key(name) && name != "yyyy-MM-dd" && name != "yyyy-MM-dd HH:mm:ss"
}

/// DateFormatters.forPattern: a built-in name (FormatNames, snake case),
/// the two patterns with fast parsers, else a pattern.
pub(crate) fn for_pattern(input: &str) -> Result<DateFormatter, FormatError> {
    // String.trim
    let input = input.trim_matches(|c: char| c <= ' ');
    if input.is_empty() {
        return Err(FormatError::Invalid("No date pattern provided".into(), None));
    }
    if let Some(f) = table().get(input) {
        return Ok(f.clone());
    }
    generic_pattern_formatter(input)
}

/// DateFormatters.genericPatternFormatter: appendPattern, Locale.ROOT,
/// STRICT.
fn generic_pattern_formatter(input: &str) -> Result<DateFormatter, FormatError> {
    let mut builder = b();
    match builder.pattern(input) {
        Ok(_) => Ok(single(input, builder.build(STRICT))),
        Err(PatternError::Invalid(m)) => Err(FormatError::Invalid(format!("Invalid format: [{input}]: {m}"), Some(m))),
        Err(PatternError::Unsupported(m)) => Err(FormatError::Unsupported(m)),
    }
}

// ---------------------------------------------------------------------------
// DateFormatters.from
// ---------------------------------------------------------------------------

const MIDNIGHT: Time = Time { hour: 0, minute: 0, second: 0, nano: 0 };

/// Instant.MIN and Instant.MAX in epoch seconds.
const INSTANT_MIN: i64 = -31_557_014_167_219_200;
const INSTANT_MAX: i64 = 31_556_889_864_403_199;
/// ChronoField.EPOCH_DAY's range.
const EPOCH_DAY_MIN: i64 = -365_243_219_162;
const EPOCH_DAY_MAX: i64 = 365_241_780_471;

/// DateFormatters.from(accessor, locale, defaultZone): a date-time out of
/// what a parser read, defaulting what it lacks.
pub fn from(acc: &Accessor, locale: Locale, default_zone: &Zone) -> Result<Zoned, DateParseError> {
    let dt = |m: String| DateParseError::DateTime(m, None);
    let zone = acc.zone().map_err(dt)?.unwrap_or_else(|| default_zone.clone());
    let at = |date: Date, time: Time| Ok(Zoned { date, time, zone: zone.clone() });

    let local_date = local_date_query(acc).map_err(dt)?;
    let local_time = acc.local_time();
    if let (Some(d), Some(t)) = (local_date, local_time) {
        return at(d, t);
    }
    if let Some((seconds, nanos)) = acc.instant() {
        // Instant.from(accessor).atZone(zoneId)
        if !(INSTANT_MIN..=INSTANT_MAX).contains(&seconds) {
            return Err(DateParseError::DateTime(
                format!("Unable to obtain Instant from TemporalAccessor: {acc} of type java.time.format.Parsed"),
                Some("Instant exceeds minimum or maximum instant".into()),
            ));
        }
        let local = seconds + zone.offset as i64;
        let day = local.div_euclid(86_400);
        if !(EPOCH_DAY_MIN..=EPOCH_DAY_MAX).contains(&day) {
            return Err(dt(format!(
                "Invalid value for EpochDay (valid values {EPOCH_DAY_MIN} - {EPOCH_DAY_MAX}): {day}"
            )));
        }
        let sod = local.rem_euclid(86_400);
        let time = Time { hour: (sod / 3600) as u32, minute: (sod / 60 % 60) as u32, second: (sod % 60) as u32, nano: nanos as u32 };
        return at(Date::of_epoch_day(day), time);
    }
    if let Some(d) = local_date {
        return at(d, MIDNIGHT);
    }
    if let Some(t) = local_time {
        return at(get_local_date(acc, locale).map_err(dt)?, t);
    }
    if acc.is_supported(Field::Year) || acc.is_supported(Field::YearOfEra) {
        if acc.is_supported(Field::MonthOfYear) {
            let first = Date::of(get_year(acc).map_err(dt)?, acc.get(Field::MonthOfYear).map_err(dt)?, 1);
            return at(first.map_err(dt)?, MIDNIGHT);
        }
        // Year.of(year).atDay(1)
        let year = get_year(acc).map_err(dt)?;
        check_valid(Field::Year, year).map_err(dt)?;
        return at(Date::of(year, 1, 1).map_err(dt)?, MIDNIGHT);
    }
    if acc.is_supported(Field::MonthOfYear) {
        return at(get_local_date(acc, locale).map_err(dt)?, MIDNIGHT);
    }
    if acc.is_supported(Field::WeekBasedYear(WeekDef::ISO)) {
        return at(local_date_from_week_based_date(acc, WeekDef::ISO).map_err(dt)?, MIDNIGHT);
    }
    let locale_weeks = locale.week_def();
    if acc.is_supported(Field::WeekBasedYear(locale_weeks)) {
        return at(local_date_from_week_based_date(acc, locale_weeks).map_err(dt)?, MIDNIGHT);
    }
    Err(DateParseError::IllegalArgument(format!("temporal accessor [{acc}] cannot be converted to zoned date time")))
}

/// localDateFromWeekBasedDate: the epoch day moved to the week-based year
/// (1970-01-01 lies in week 1 of its week-based year under both week
/// definitions used, so it keeps week 1 and its day of the week), then to
/// the week by whole weeks, then back to the first day of that week.
fn local_date_from_week_based_date(acc: &Accessor, weeks: WeekDef) -> Result<Date, String> {
    let year = acc.get(Field::WeekBasedYear(weeks))?;
    let epoch = Date::of_epoch_day(0);
    let mut date = weeks.date_of(year, 1, weeks.local_day_of_week(epoch.day_of_week()));
    if acc.is_supported(Field::WeekOfWeekBasedYear(weeks)) {
        let week = acc.get(Field::WeekOfWeekBasedYear(weeks))?;
        date = Date::of_epoch_day(date.epoch_day() + (week - 1) * 7);
    }
    // TemporalAdjusters.previousOrSame(firstDayOfWeek)
    let back = (date.day_of_week() - weeks.first_day as i64).rem_euclid(7);
    Ok(Date::of_epoch_day(date.epoch_day() - back))
}

/// LOCAL_DATE_QUERY: TemporalQueries.localDate, extended to a year of era.
fn local_date_query(acc: &Accessor) -> Result<Option<Date>, String> {
    if let Some(r) = acc.fast_local_date() {
        return r;
    }
    if let Some(d) = acc.resolved_date() {
        return Ok(Some(d));
    }
    if acc.is_supported(Field::YearOfEra) || acc.is_supported(Field::Year) {
        let year = get_year(acc)?;
        if acc.is_supported(Field::MonthOfYear) && acc.is_supported(Field::DayOfMonth) {
            return Date::of(year, acc.get(Field::MonthOfYear)?, acc.get(Field::DayOfMonth)?).map(Some);
        } else if acc.is_supported(Field::DayOfYear) {
            return Date::of_year_day(year, acc.get(Field::DayOfYear)?).map(Some);
        }
    }
    Ok(None)
}

fn get_local_date(acc: &Accessor, locale: Locale) -> Result<Date, String> {
    let locale_weeks = locale.week_def();
    if acc.is_supported(Field::WeekBasedYear(WeekDef::ISO)) {
        return local_date_from_week_based_date(acc, WeekDef::ISO);
    } else if acc.is_supported(Field::WeekBasedYear(locale_weeks)) {
        return local_date_from_week_based_date(acc, locale_weeks);
    } else if acc.is_supported(Field::MonthOfYear) {
        let year = get_year(acc)?;
        let day = if acc.is_supported(Field::DayOfMonth) { acc.get(Field::DayOfMonth)? } else { 1 };
        return Date::of(year, acc.get(Field::MonthOfYear)?, day);
    }
    Ok(Date::of_epoch_day(0))
}

fn get_year(acc: &Accessor) -> Result<i64, String> {
    if acc.is_supported(Field::Year) {
        return acc.get(Field::Year);
    }
    if acc.is_supported(Field::YearOfEra) {
        return acc.get(Field::YearOfEra);
    }
    Ok(1970)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a live 9.6.0 node prints for these instants, format by format
    /// (sort values with a `format`).
    #[test]
    fn named_formats_print_like_elasticsearch() {
        let instants = [-62_167_219_200_000_i64, -1, 0, 1_583_392_089_000, 1_583_392_089_123, 1_609_027_200_000];
        let cases: &[(&str, [&str; 6])] = &[
            ("iso8601", ["0000-01-01T00:00:00.000Z", "1969-12-31T23:59:59.999Z", "1970-01-01T00:00:00.000Z", "2020-03-05T07:08:09.000Z", "2020-03-05T07:08:09.123Z", "2020-12-27T00:00:00.000Z"]),
            ("basic_date", ["00000101", "19691231", "19700101", "20200305", "20200305", "20201227"]),
            ("basic_date_time", ["00000101T000000.000Z", "19691231T235959.999Z", "19700101T000000.000Z", "20200305T070809.000Z", "20200305T070809.123Z", "20201227T000000.000Z"]),
            ("basic_ordinal_date", ["0000001", "1969365", "1970001", "2020065", "2020065", "2020362"]),
            ("basic_ordinal_date_time", ["0001001T000000.000Z", "1969365T235959.999Z", "1970001T000000.000Z", "2020065T070809.000Z", "2020065T070809.123Z", "2020362T000000.000Z"]),
            ("basic_week_date", ["-0001W526", "1970W013", "1970W014", "2020W104", "2020W104", "2020W527"]),
            ("basic_week_date_time", ["-0001W526T000000.000Z", "1970W013T235959.999Z", "1970W014T000000.000Z", "2020W104T070809.000Z", "2020W104T070809.123Z", "2020W527T000000.000Z"]),
            ("week_date", ["-0001-W52-6", "1970-W01-3", "1970-W01-4", "2020-W10-4", "2020-W10-4", "2020-W52-7"]),
            ("weekyear", ["-1", "1970", "1970", "2020", "2020", "2020"]),
            ("weekyear_week_day", ["-0001-W52-6", "1970-W01-3", "1970-W01-4", "2020-W10-4", "2020-W10-4", "2020-W52-7"]),
            ("date_time_no_millis", ["0000-01-01T00:00:00Z", "1969-12-31T23:59:59Z", "1970-01-01T00:00:00Z", "2020-03-05T07:08:09Z", "2020-03-05T07:08:09Z", "2020-12-27T00:00:00Z"]),
            ("year", ["0", "1969", "1970", "2020", "2020", "2020"]),
            ("epoch_second", ["-62167219200", "-0.001", "0", "1583392089", "1583392089.123", "1609027200"]),
            ("epoch_millis", ["-62167219200000", "-1", "0", "1583392089000", "1583392089123", "1609027200000"]),
            ("strict_date", ["0000-01-01", "1969-12-31", "1970-01-01", "2020-03-05", "2020-03-05", "2020-12-27"]),
            ("basic_t_time", ["T000000.000Z", "T235959.999Z", "T000000.000Z", "T070809.000Z", "T070809.123Z", "T000000.000Z"]),
        ];
        for (name, expected) in cases {
            let f = DateFormatter::for_pattern_locale(name, Locale::English).unwrap();
            for (ms, want) in instants.iter().zip(expected) {
                assert_eq!(f.format_millis(*ms).as_deref(), Ok(*want), "{name} {ms}");
            }
        }
        let f = DateFormatter::for_pattern_locale("YYYY-ww-e", Locale::English).unwrap();
        assert_eq!(f.format_millis(1_609_027_200_000).unwrap(), "2021-01-1");
        assert_eq!(f.format_millis(0).unwrap(), "1970-01-5");
        let f = DateFormatter::for_pattern_locale("EEE, dd MMM yyyy HH:mm:ss Z", Locale::English).unwrap();
        assert_eq!(f.format_millis(-62_167_219_200_000).unwrap(), "Sat, 01 Jan 0001 00:00:00 +0000");
        let f = DateFormatter::for_pattern("strict_year").unwrap();
        assert_eq!(
            f.format_millis(253_402_300_800_000).unwrap_err(),
            "Field Year cannot be printed as the value 10000 exceeds the maximum print width of 4"
        );
        assert_eq!(DateFormatter::for_pattern("date").unwrap().format_millis(253_402_300_800_000).unwrap(), "+10000-01-01");
    }

    #[test]
    fn every_name_builds() {
        for name in table().keys() {
            let f = for_pattern(name).unwrap();
            assert_eq!(f.pattern(), *name);
            f.format_millis(1_583_392_089_123).unwrap();
        }
        // the 80 FormatNames and DateFormatters.forPattern's two fast patterns
        assert_eq!(table().len(), 82);
    }

    #[test]
    fn named_formats_parse() {
        let p = |name: &str, text: &str| DateFormatter::for_pattern(name).unwrap().parse_field_millis(text);
        let t = 1_583_392_089_123;
        assert_eq!(p("basic_date_time", "20200305T070809.123Z").unwrap(), t);
        assert_eq!(p("basic_date_time", "20200305T080809.123+0100").unwrap(), t);
        assert_eq!(p("date_time", "2020-03-05T07:08:09.123Z").unwrap(), t);
        assert_eq!(p("date_optional_time", "2020-3-5T7:8:9.123Z").unwrap(), t);
        assert_eq!(p("date_optional_time", "2020-3-5").unwrap(), 1_583_366_400_000);
        assert_eq!(p("strict_date_time", "2020-03-05T07:08:09.123Z").unwrap(), t);
        assert!(p("strict_date_time", "2020-03-05T07:08:09.123").is_err());
        assert_eq!(p("week_date", "2020-W10-4").unwrap(), 1_583_366_400_000);
        assert_eq!(p("strict_weekyear_week", "2020-W10").unwrap(), 1_583_107_200_000);
        assert_eq!(p("ordinal_date", "2020-65").unwrap(), 1_583_366_400_000);
        assert_eq!(p("strict_date", "2020-13-01").unwrap(), 1_609_459_200_000);
        assert_eq!(p("basic_date", "20200305").unwrap(), 1_583_366_400_000);
        assert_eq!(p("basic_ordinal_date", "2020065").unwrap(), 1_583_366_400_000);
        assert_eq!(p("hour_minute", "7:08").unwrap(), 25_680_000);
        assert_eq!(p("epoch_millis", "1583392089123").unwrap(), t);
    }
}
