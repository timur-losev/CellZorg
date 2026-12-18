// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (prints a UTC instant the way java.time.format.
// DateTimeFormatter prints the documented pattern letters it supports; the
// behaviour follows the public DateTimeFormatter / DateTimeFormatterBuilder
// documentation, no JDK or Elasticsearch source was transcribed)
//
// Elasticsearch formats dates for responses with java.time printers: its
// own built-in formats (DateFormatters, ported where they are named) and
// any pattern a request gives (DateTimeFormatter.ofPattern). A printer
// here is a list of items compiled from such a pattern. Only the letters
// listed in `compile` are supported; any other letter is reported so that
// the caller can refuse the format explicitly. Dates are always printed in
// UTC, as the fetch phase prints them.

/// How a year is printed (DateTimeFormatterBuilder.appendValue /
/// appendValueReduced for `y` and `u`).
#[derive(Clone, Debug, PartialEq)]
enum YearStyle {
    /// one letter: the value as is (SignStyle.NORMAL)
    Normal,
    /// two letters: the last two digits
    Reduced,
    /// three letters: at least three digits (SignStyle.NORMAL)
    Min3,
    /// four or more: at least that many digits, a '+' when the value has
    /// more (SignStyle.EXCEEDS_PAD)
    ExceedsPad(usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Literal(String),
    /// `u` (proleptic year, may be negative) or `y` (year of era)
    Year { of_era: bool, style: YearStyle },
    /// a numeric field printed with at least `width` digits (1 or 2)
    Month(usize),
    MonthText(TextStyle),
    Day(usize),
    Hour(usize),
    /// `h`: clock hour of am/pm, 1-12
    ClockHourAmPm(usize),
    Minute(usize),
    Second(usize),
    /// `S`: the fraction of the second, truncated to this many digits
    Fraction(usize),
    AmPm,
    DayOfWeekText(TextStyle),
    /// the UTC offset, which prints as this text
    Offset(&'static str),
    /// the instant as milliseconds since the epoch
    EpochMillis,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TextStyle {
    Short,
    Full,
    Narrow,
}

/// A compiled printer.
#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    items: Vec<Item>,
}

/// Why a pattern cannot be printed here.
#[derive(Debug, PartialEq)]
pub enum PatternError {
    /// DateTimeFormatter.ofPattern rejects it (an IllegalArgumentException
    /// with this message)
    Invalid(String),
    /// valid, but uses something this printer does not support
    NotSupported(String),
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl Printer {
    /// DateTimeFormatter.ofPattern(pattern): letters repeat to set the
    /// width, text between single quotes is literal ('' is a quote),
    /// `[` and `]` delimit optional sections (always printed, a UTC date
    /// has every field), and any other character outside A-Z and a-z is
    /// literal. `english`: month and day names, and AM/PM, print in
    /// English (the printer's locale is English); with another locale
    /// they are not supported.
    pub fn compile(pattern: &str, english: bool) -> Result<Printer, PatternError> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut items: Vec<Item> = Vec::new();
        let mut i = 0;
        let text = |items: &mut Vec<Item>, item: Item| {
            if english {
                items.push(item);
                Ok(())
            } else {
                Err(PatternError::NotSupported(format!("printing month or day names in date format [{pattern}]")))
            }
        };
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_alphabetic() {
                let mut n = 1;
                while i + n < chars.len() && chars[i + n] == c {
                    n += 1;
                }
                let too_many = || PatternError::Invalid(format!("Too many pattern letters: {c}"));
                let two = |f: fn(usize) -> Item| if n <= 2 { Ok(f(n)) } else { Err(too_many()) };
                match c {
                    'y' | 'u' => {
                        let style = match n {
                            1 => YearStyle::Normal,
                            2 => YearStyle::Reduced,
                            3 => YearStyle::Min3,
                            n if n <= 19 => YearStyle::ExceedsPad(n),
                            _ => return Err(too_many()),
                        };
                        items.push(Item::Year { of_era: c == 'y', style });
                    }
                    'M' => match n {
                        1 | 2 => items.push(Item::Month(n)),
                        3 => text(&mut items, Item::MonthText(TextStyle::Short))?,
                        4 => text(&mut items, Item::MonthText(TextStyle::Full))?,
                        5 => text(&mut items, Item::MonthText(TextStyle::Narrow))?,
                        _ => return Err(too_many()),
                    },
                    'd' => items.push(two(Item::Day)?),
                    'H' => items.push(two(Item::Hour)?),
                    'h' => items.push(two(Item::ClockHourAmPm)?),
                    'm' => items.push(two(Item::Minute)?),
                    's' => items.push(two(Item::Second)?),
                    'S' => {
                        if n > 9 {
                            return Err(PatternError::NotSupported(format!(
                                "a fraction of more than 9 digits in date format [{pattern}]"
                            )));
                        }
                        items.push(Item::Fraction(n));
                    }
                    'a' => {
                        if n > 1 {
                            return Err(too_many());
                        }
                        text(&mut items, Item::AmPm)?;
                    }
                    'E' => match n {
                        1..=3 => text(&mut items, Item::DayOfWeekText(TextStyle::Short))?,
                        4 => text(&mut items, Item::DayOfWeekText(TextStyle::Full))?,
                        5 => text(&mut items, Item::DayOfWeekText(TextStyle::Narrow))?,
                        _ => return Err(too_many()),
                    },
                    // the offset of UTC under each documented width
                    'X' => match n {
                        1..=5 => items.push(Item::Offset("Z")),
                        _ => return Err(too_many()),
                    },
                    'x' => match n {
                        1 => items.push(Item::Offset("+00")),
                        2 | 4 => items.push(Item::Offset("+0000")),
                        3 | 5 => items.push(Item::Offset("+00:00")),
                        _ => return Err(too_many()),
                    },
                    'Z' => match n {
                        1..=3 => items.push(Item::Offset("+0000")),
                        4 => items.push(Item::Offset("GMT")),
                        5 => items.push(Item::Offset("Z")),
                        _ => return Err(too_many()),
                    },
                    _ => {
                        return Err(PatternError::NotSupported(format!(
                            "the pattern letter [{c}] in date format [{pattern}]"
                        )))
                    }
                }
                i += n;
            } else if c == '\'' {
                // a quoted literal; '' inside or outside quotes is a quote
                let mut lit = String::new();
                let mut j = i + 1;
                if j < chars.len() && chars[j] == '\'' {
                    items.push(Item::Literal("'".into()));
                    i = j + 1;
                    continue;
                }
                loop {
                    if j >= chars.len() {
                        return Err(PatternError::Invalid(format!("Pattern ends with an incomplete string literal: {pattern}")));
                    }
                    if chars[j] == '\'' {
                        if j + 1 < chars.len() && chars[j + 1] == '\'' {
                            lit.push('\'');
                            j += 2;
                            continue;
                        }
                        break;
                    }
                    lit.push(chars[j]);
                    j += 1;
                }
                items.push(Item::Literal(lit));
                i = j + 1;
            } else if c == '[' || c == ']' {
                i += 1;
            } else if matches!(c, '{' | '}' | '#') {
                return Err(PatternError::Invalid(format!("Pattern includes reserved character: '{c}'")));
            } else {
                items.push(Item::Literal(c.to_string()));
                i += 1;
            }
        }
        Ok(Printer { items })
    }

    /// DateFormatters' strict_date_optional_time printer
    /// (STRICT_DATE_OPTIONAL_TIME_PRINTER): the year with at least four
    /// digits (EXCEEDS_PAD over YEAR), then -MM-dd'T'HH:mm:ss.SSS and the
    /// offset (Z for UTC).
    pub fn strict_date_optional_time() -> Printer {
        let lit = |s: &str| Item::Literal(s.to_string());
        Printer {
            items: vec![
                Item::Year { of_era: false, style: YearStyle::ExceedsPad(4) },
                lit("-"),
                Item::Month(2),
                lit("-"),
                Item::Day(2),
                lit("T"),
                Item::Hour(2),
                lit(":"),
                Item::Minute(2),
                lit(":"),
                Item::Second(2),
                lit("."),
                Item::Fraction(3),
                Item::Offset("Z"),
            ],
        }
    }

    /// Elasticsearch's epoch_millis printer for a millisecond instant:
    /// the count itself (no fraction is left to print).
    pub fn epoch_millis() -> Printer {
        Printer { items: vec![Item::EpochMillis] }
    }

    /// The instant `millis` after the epoch, printed in UTC.
    pub fn print_millis(&self, millis: i64) -> String {
        let days = millis.div_euclid(86_400_000);
        let ms_of_day = millis.rem_euclid(86_400_000);
        let (year, month, day) = civil_from_days(days);
        let hour = ms_of_day / 3_600_000;
        let minute = ms_of_day / 60_000 % 60;
        let second = ms_of_day / 1000 % 60;
        let nanos = (ms_of_day % 1000) * 1_000_000;
        // 1970-01-01 was a Thursday (index 3, Monday first)
        let dow = (days.rem_euclid(7) + 3) % 7;
        let mut out = String::new();
        let pad = |out: &mut String, v: i64, width: usize| out.push_str(&format!("{v:0width$}"));
        for item in &self.items {
            match item {
                Item::Literal(s) => out.push_str(s),
                Item::Year { of_era, style } => {
                    let v = if *of_era && year <= 0 { 1 - year } else { year };
                    match style {
                        YearStyle::Normal => out.push_str(&v.to_string()),
                        // appendValueReduced prints |value| mod 100
                        YearStyle::Reduced => pad(&mut out, v.abs() % 100, 2),
                        YearStyle::Min3 => {
                            if v < 0 {
                                out.push('-');
                            }
                            pad(&mut out, v.abs(), 3);
                        }
                        YearStyle::ExceedsPad(width) => {
                            let digits = v.unsigned_abs().to_string();
                            if v < 0 {
                                out.push('-');
                            } else if digits.len() > *width {
                                out.push('+');
                            }
                            for _ in digits.len()..*width {
                                out.push('0');
                            }
                            out.push_str(&digits);
                        }
                    }
                }
                Item::Month(w) => pad(&mut out, month, *w),
                Item::MonthText(style) => out.push_str(&text(MONTHS[(month - 1) as usize], *style)),
                Item::Day(w) => pad(&mut out, day, *w),
                Item::Hour(w) => pad(&mut out, hour, *w),
                Item::ClockHourAmPm(w) => pad(&mut out, if hour % 12 == 0 { 12 } else { hour % 12 }, *w),
                Item::Minute(w) => pad(&mut out, minute, *w),
                Item::Second(w) => pad(&mut out, second, *w),
                Item::Fraction(n) => {
                    let all = format!("{nanos:09}");
                    out.push_str(&all[..*n]);
                }
                Item::AmPm => out.push_str(if hour < 12 { "AM" } else { "PM" }),
                Item::DayOfWeekText(style) => out.push_str(&text(DAYS[dow as usize], *style)),
                Item::Offset(s) => out.push_str(s),
                Item::EpochMillis => out.push_str(&millis.to_string()),
            }
        }
        out
    }
}

fn text(full: &str, style: TextStyle) -> String {
    match style {
        TextStyle::Full => full.to_string(),
        TextStyle::Short => full.chars().take(3).collect(),
        TextStyle::Narrow => full.chars().take(1).collect(),
    }
}

/// The proleptic Gregorian (year, month, day) of a day count from
/// 1970-01-01 (the civil-from-days algorithm).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 662_509_800_000; // 1990-12-29T22:30:00Z, a Saturday

    #[test]
    fn prints_the_iso_printer() {
        let p = Printer::strict_date_optional_time();
        assert_eq!(p.print_millis(T), "1990-12-29T22:30:00.000Z");
        assert_eq!(p.print_millis(T + 7), "1990-12-29T22:30:00.007Z");
        assert_eq!(p.print_millis(-1), "1969-12-31T23:59:59.999Z");
        // year 10000 and the year before year 1
        assert_eq!(p.print_millis(253_402_300_800_000), "+10000-01-01T00:00:00.000Z");
        assert_eq!(p.print_millis(-62_167_219_200_000), "0000-01-01T00:00:00.000Z");
        assert_eq!(p.print_millis(-62_198_755_200_000), "-0001-01-01T00:00:00.000Z");
    }

    #[test]
    fn prints_patterns() {
        let p = |pattern: &str| Printer::compile(pattern, true).unwrap().print_millis(T + 45);
        assert_eq!(p("yyyy/MM/dd"), "1990/12/29");
        assert_eq!(p("yyyy/MM/dd HH:mm:ss"), "1990/12/29 22:30:00");
        assert_eq!(p("yy-M-d h:m:s a"), "90-12-29 10:30:0 PM");
        assert_eq!(p("uuuu-MM-dd'T'HH:mm:ss.SSSXXX"), "1990-12-29T22:30:00.045Z");
        assert_eq!(p("EEE, d MMM yyyy"), "Sat, 29 Dec 1990");
        assert_eq!(p("EEEE MMMM ''yy"), "Saturday December '90");
        assert_eq!(p("[yyyy]S"), "19900");
        assert_eq!(Printer::compile("ddd", true), Err(PatternError::Invalid("Too many pattern letters: d".into())));
        assert!(matches!(Printer::compile("D", true), Err(PatternError::NotSupported(_))));
        assert!(matches!(Printer::compile("MMM", false), Err(PatternError::NotSupported(_))));
    }
}
