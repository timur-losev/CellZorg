// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   common/Rounding.java (DateTimeUnit, Builder, TimeUnitRounding with its
//     FixedToMidnightRounding, FixedNotToMidnightRounding and
//     JavaTimeToMidnightRounding.nextRoundingValue, TimeIntervalRounding with
//     its FixedRounding and roundKey, OffsetRounding)
//   common/time/DateUtils.java (roundFloor, roundWeekOfWeekYear,
//     roundMonthOfYear, roundQuarterOfYear, roundYear)
//   common/LocalTimeOffset.java (utcToLocalTime, localToUtcInThisOffset of a
//     fixed offset)
//   search/aggregations/bucket/histogram/DateHistogramAggregationBuilder.java
//     (DATE_FIELD_UNITS)
//
// The rounding of a date histogram: a calendar unit (TimeUnitRounding) or a
// fixed interval (TimeIntervalRounding) in a time zone, shifted by an
// offset (OffsetRounding). Only time zones with a fixed offset are modeled
// (UTC and ZoneOffsets), where Rounding.prepare always picks the fixed
// preparations: the local time is the UTC time plus the offset, rounded
// there and shifted back. Zones with transitions need the tz database and
// are refused by the callers.
//
// JVM artifact: the prepared-rounding classes, their array of precomputed
// values (maybeUseArray) and the LocalTimeOffset lookup tree only speed up
// the same arithmetic; here one value type computes it directly.
//
// Java's long arithmetic wraps; so does this (wrapping operations).

use crate::java_time::{civil, epoch_day};

const DAY_MILLIS: i64 = 86_400_000;

/// Rounding.DateTimeUnit
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateTimeUnit {
    WeekOfWeekyear,
    YearOfCentury,
    QuarterOfYear,
    MonthOfYear,
    DayOfMonth,
    HourOfDay,
    MinuteOfHour,
    SecondOfMinute,
    YearsOfCentury,
    MonthsOfYear,
}

impl DateTimeUnit {
    /// DateHistogramAggregationBuilder.DATE_FIELD_UNITS: the calendar
    /// intervals a date histogram accepts.
    pub fn of_calendar_interval(text: &str) -> Option<DateTimeUnit> {
        Some(match text {
            "year" | "1y" => DateTimeUnit::YearOfCentury,
            "quarter" | "1q" => DateTimeUnit::QuarterOfYear,
            "month" | "1M" => DateTimeUnit::MonthOfYear,
            "week" | "1w" => DateTimeUnit::WeekOfWeekyear,
            "day" | "1d" => DateTimeUnit::DayOfMonth,
            "hour" | "1h" => DateTimeUnit::HourOfDay,
            "minute" | "1m" => DateTimeUnit::MinuteOfHour,
            "second" | "1s" => DateTimeUnit::SecondOfMinute,
            "years" => DateTimeUnit::YearsOfCentury,
            "months" => DateTimeUnit::MonthsOfYear,
            _ => return None,
        })
    }

    /// DateTimeUnit.roundFloor with the multiplier 1 (the only one a date
    /// histogram builds)
    fn round_floor(self, utc: i64) -> i64 {
        match self {
            DateTimeUnit::WeekOfWeekyear => round_week_of_week_year(utc),
            DateTimeUnit::YearOfCentury | DateTimeUnit::YearsOfCentury => round_year(utc),
            DateTimeUnit::QuarterOfYear => round_quarter_of_year(utc),
            DateTimeUnit::MonthOfYear | DateTimeUnit::MonthsOfYear => round_month_of_year(utc),
            DateTimeUnit::DayOfMonth => round_floor(utc, DAY_MILLIS),
            DateTimeUnit::HourOfDay => round_floor(utc, 3_600_000),
            DateTimeUnit::MinuteOfHour => round_floor(utc, 60_000),
            DateTimeUnit::SecondOfMinute => round_floor(utc, 1_000),
        }
    }

    /// The duration of the unit's field's base unit, in millis, when it is
    /// not longer than an hour (TimeUnitRounding.unitRoundsToMidnight is
    /// false); None for the units that round to midnight.
    fn sub_day_millis(self) -> Option<i64> {
        match self {
            DateTimeUnit::HourOfDay => Some(3_600_000),
            DateTimeUnit::MinuteOfHour => Some(60_000),
            DateTimeUnit::SecondOfMinute => Some(1_000),
            _ => None,
        }
    }

    /// JavaTimeToMidnightRounding.nextRelevantMidnight: the local midnight
    /// one unit after `midnight` (local millis at the unit's start).
    fn next_midnight(self, midnight: i64) -> i64 {
        let months = |n: i64| {
            let (y, m, d) = civil(midnight.div_euclid(DAY_MILLIS));
            let total = y * 12 + (m as i64 - 1) + n;
            epoch_day(total.div_euclid(12), (total.rem_euclid(12) + 1) as u32, d).wrapping_mul(DAY_MILLIS)
        };
        match self {
            DateTimeUnit::DayOfMonth => midnight.wrapping_add(DAY_MILLIS),
            DateTimeUnit::WeekOfWeekyear => midnight.wrapping_add(7 * DAY_MILLIS),
            DateTimeUnit::MonthOfYear | DateTimeUnit::MonthsOfYear => months(1),
            DateTimeUnit::QuarterOfYear => months(3),
            DateTimeUnit::YearOfCentury | DateTimeUnit::YearsOfCentury => months(12),
            _ => unreachable!("a unit that rounds to midnight"),
        }
    }
}

/// DateUtils.roundFloor
pub fn round_floor(utc: i64, unit: i64) -> i64 {
    if utc >= 0 {
        utc - utc % unit
    } else {
        let u = utc.wrapping_add(1);
        u.wrapping_sub(u % unit).wrapping_sub(unit)
    }
}

/// DateUtils.roundWeekOfWeekYear: the Monday that starts the ISO week
fn round_week_of_week_year(utc: i64) -> i64 {
    round_floor(utc.wrapping_add(3 * DAY_MILLIS), 7 * DAY_MILLIS).wrapping_sub(3 * DAY_MILLIS)
}

/// The proleptic year and month of an instant
fn year_month(utc: i64) -> (i64, u32) {
    let (y, m, _) = civil(utc.div_euclid(DAY_MILLIS));
    (y, m)
}

/// DateUtils.roundMonthOfYear
fn round_month_of_year(utc: i64) -> i64 {
    let (y, m) = year_month(utc);
    epoch_day(y, m, 1).wrapping_mul(DAY_MILLIS)
}

/// DateUtils.roundQuarterOfYear
fn round_quarter_of_year(utc: i64) -> i64 {
    let (y, m) = year_month(utc);
    epoch_day(y, ((m - 1) / 3) * 3 + 1, 1).wrapping_mul(DAY_MILLIS)
}

/// DateUtils.roundYear
fn round_year(utc: i64) -> i64 {
    epoch_day(year_month(utc).0, 1, 1).wrapping_mul(DAY_MILLIS)
}

/// TimeIntervalRounding.roundKey
fn round_key(value: i64, interval: i64) -> i64 {
    if value < 0 {
        value.wrapping_sub(interval).wrapping_add(1) / interval
    } else {
        value / interval
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Unit(DateTimeUnit),
    Interval(i64),
}

/// A date histogram's Rounding, prepared: its unit or interval, the time
/// zone's fixed offset in millis and the offset of an OffsetRounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rounding {
    kind: Kind,
    zone_millis: i64,
    offset: i64,
}

impl Rounding {
    /// Rounding.builder(unit).timeZone(zone).offset(offset).build()
    pub fn of_unit(unit: DateTimeUnit, zone_offset_seconds: i32, offset: i64) -> Rounding {
        Rounding { kind: Kind::Unit(unit), zone_millis: zone_offset_seconds as i64 * 1000, offset }
    }

    /// Rounding.builder(TimeValue).timeZone(zone).offset(offset).build()
    pub fn of_interval(interval: i64, zone_offset_seconds: i32, offset: i64) -> Result<Rounding, String> {
        if interval < 1 {
            return Err("Zero or negative time interval not supported".into());
        }
        Ok(Rounding { kind: Kind::Interval(interval), zone_millis: zone_offset_seconds as i64 * 1000, offset })
    }

    /// Rounding.offset()
    pub fn offset(&self) -> i64 {
        self.offset
    }

    /// Rounding.withoutOffset()
    pub fn without_offset(&self) -> Rounding {
        Rounding { offset: 0, ..*self }
    }

    /// Prepared.round: the start of the bucket holding `utc`
    pub fn round(&self, utc: i64) -> i64 {
        self.round_in_zone(utc.wrapping_sub(self.offset)).wrapping_add(self.offset)
    }

    /// Prepared.nextRoundingValue: the start of the bucket after the one
    /// holding `utc`
    pub fn next_rounding_value(&self, utc: i64) -> i64 {
        self.next_in_zone(utc.wrapping_sub(self.offset)).wrapping_add(self.offset)
    }

    /// FixedToMidnightRounding, FixedNotToMidnightRounding, FixedRounding:
    /// round in local time, back to UTC
    fn round_in_zone(&self, utc: i64) -> i64 {
        let local = utc.wrapping_add(self.zone_millis);
        let rounded = match self.kind {
            Kind::Unit(unit) => unit.round_floor(local),
            Kind::Interval(interval) => round_key(local, interval).wrapping_mul(interval),
        };
        rounded.wrapping_sub(self.zone_millis)
    }

    fn next_in_zone(&self, utc: i64) -> i64 {
        match self.kind {
            // FixedNotToMidnightRounding: the rounding one unit later
            Kind::Unit(unit) if unit.sub_day_millis().is_some() => {
                self.round_in_zone(utc.wrapping_add(unit.sub_day_millis().expect("sub-day")))
            }
            // JavaTimeToMidnightRounding.nextRoundingValue: the next local
            // midnight of the unit, at the zone's (only) offset
            Kind::Unit(unit) => {
                let local = utc.wrapping_add(self.zone_millis);
                unit.next_midnight(unit.round_floor(local)).wrapping_sub(self.zone_millis)
            }
            Kind::Interval(interval) => {
                let local = utc.wrapping_add(self.zone_millis);
                round_key(local, interval).wrapping_add(1).wrapping_mul(interval).wrapping_sub(self.zone_millis)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    #[test]
    fn calendar_units_round_in_utc() {
        // 2020-02-13T10:20:30.400Z (a Thursday)
        let t = 1_581_589_230_400;
        let r = |u| Rounding::of_unit(u, 0, 0);
        assert_eq!(r(DateTimeUnit::SecondOfMinute).round(t), 1_581_589_230_000);
        assert_eq!(r(DateTimeUnit::MinuteOfHour).round(t), 1_581_589_200_000);
        assert_eq!(r(DateTimeUnit::HourOfDay).round(t), 1_581_588_000_000);
        assert_eq!(r(DateTimeUnit::DayOfMonth).round(t), 1_581_552_000_000);
        // Monday 2020-02-10
        assert_eq!(r(DateTimeUnit::WeekOfWeekyear).round(t), 1_581_292_800_000);
        assert_eq!(r(DateTimeUnit::MonthOfYear).round(t), 1_580_515_200_000);
        assert_eq!(r(DateTimeUnit::QuarterOfYear).round(t), 1_577_836_800_000);
        assert_eq!(r(DateTimeUnit::YearOfCentury).round(t), 1_577_836_800_000);
        // next: 2020-03-01, 2020-04-01, 2021-01-01, 2020-02-17
        assert_eq!(r(DateTimeUnit::MonthOfYear).next_rounding_value(t), 1_583_020_800_000);
        assert_eq!(r(DateTimeUnit::QuarterOfYear).next_rounding_value(t), 1_585_699_200_000);
        assert_eq!(r(DateTimeUnit::YearOfCentury).next_rounding_value(t), 1_609_459_200_000);
        assert_eq!(r(DateTimeUnit::WeekOfWeekyear).next_rounding_value(t), 1_581_897_600_000);
        assert_eq!(r(DateTimeUnit::HourOfDay).next_rounding_value(t), 1_581_591_600_000);
        // before the epoch: 1969-12-31T23:00:00Z rounds to that day
        assert_eq!(r(DateTimeUnit::DayOfMonth).round(-H), -24 * H);
        assert_eq!(r(DateTimeUnit::MonthOfYear).round(-1), -31 * 24 * H);
        // December rolls into the next year
        assert_eq!(r(DateTimeUnit::MonthOfYear).next_rounding_value(-1), 0);
    }

    #[test]
    fn fixed_zones_and_offsets() {
        // a day at +05:00 starts at 19:00Z the day before
        let day = Rounding::of_unit(DateTimeUnit::DayOfMonth, 5 * 3600, 0);
        assert_eq!(day.round(0), -5 * H);
        assert_eq!(day.next_rounding_value(0), 19 * H);
        // an offset shifts the buckets: days starting at 06:00Z
        let shifted = Rounding::of_unit(DateTimeUnit::DayOfMonth, 0, 6 * H);
        assert_eq!(shifted.round(5 * H), -18 * H);
        assert_eq!(shifted.next_rounding_value(5 * H), 6 * H);
        assert_eq!(shifted.without_offset().round(5 * H), 0);
        // fixed intervals floor toward negative infinity
        let iv = Rounding::of_interval(90 * 60_000, 0, 0).unwrap();
        assert_eq!(iv.round(-1), -90 * 60_000);
        assert_eq!(iv.next_rounding_value(0), 90 * 60_000);
        let iv = Rounding::of_interval(3 * H, -3600, 0).unwrap();
        assert_eq!(iv.round(0), -2 * H);
        assert!(Rounding::of_interval(0, 0, 0).is_err());
    }
}
