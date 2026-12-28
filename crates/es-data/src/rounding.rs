// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   common/Rounding.java (DateTimeUnit, Builder, TimeUnitRounding with its
//     FixedToMidnightRounding, FixedNotToMidnightRounding,
//     JavaTimeToMidnightRounding and JavaTimeNotToMidnightRounding,
//     TimeIntervalRounding with its FixedRounding, JavaTimeRounding and
//     roundKey, OffsetRounding)
//   common/time/DateUtils.java (roundFloor, roundWeekOfWeekYear,
//     roundMonthOfYear, roundQuarterOfYear, roundYear)
//   common/LocalTimeOffset.java (utcToLocalTime, localToUtcInThisOffset of a
//     fixed offset; lookup, collectTransitions, fixedInRange and
//     movesBackToPreviousDay, for fixedRoundingPoints)
//   search/aggregations/bucket/histogram/DateHistogramAggregationBuilder.java
//     (DATE_FIELD_UNITS)
// and, for its tests, server/src/test/java/org/elasticsearch/common/
// RoundingTests.java (testTimeUnitRoundingDST, the CET, Kathmandu and
// not-divisible interval cases, the hard nextRoundingValue cases).
//
// The rounding of a date histogram: a calendar unit (TimeUnitRounding) or a
// fixed interval (TimeIntervalRounding) in a time zone, shifted by an
// offset (OffsetRounding). In a zone with one fixed offset the local time
// is the UTC time plus the offset, rounded there and shifted back. In a
// region whose offset changes (tz.rs gives its rules) the java.time
// preparations apply: round the local time, then map it back through the
// offsets valid there (the first instant of a local midnight a gap skips is
// the transition's; a sub-day or interval rounding that lands before the
// last transition retries from just before it).
//
// Rounding.prepare picks, from the range of values a shard holds, either
// a fixed offset (when no transition falls in it), a LocalTimeOffset
// lookup over the range's transitions, or the java.time preparation; the
// first two are speedups whose results equal the java.time preparation's
// over the range (RoundingTests asserts as much for every unit and
// interval), as are the precomputed arrays of maybeUseArray. Here the
// java.time algorithm always computes the value: JVM artifact (a lookup
// tree and value arrays standing in for the same arithmetic), not ported.
// Which preparation is chosen shows only in Prepared.fixedRoundingPoints,
// which a date histogram's profile reveals (an array of points becomes a
// range aggregation): fixed_rounding_points ports that choice.
//
// Java's long arithmetic wraps; so does this (wrapping operations).

use crate::java_time::{civil, epoch_day, TimeZone};
use crate::tz::{ValidOffsets, ZoneRules};

const DAY_MILLIS: i64 = 86_400_000;
/// LocalTimeOffset.MAX_TRANSITIONS: a range with more transitions is
/// prepared with java.time
const MAX_TRANSITIONS: usize = 5000;
/// The most points Rounding.prepare realizes (maybeUseArray's max)
const MAX_FIXED_POINTS: usize = 128;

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

    /// DateTimeUnit.extraLocalOffsetLookup
    fn extra_local_offset_lookup(self) -> i64 {
        match self {
            DateTimeUnit::WeekOfWeekyear => 7 * DAY_MILLIS,
            DateTimeUnit::YearOfCentury | DateTimeUnit::YearsOfCentury => 366 * DAY_MILLIS,
            DateTimeUnit::QuarterOfYear => 92 * DAY_MILLIS,
            DateTimeUnit::MonthOfYear | DateTimeUnit::MonthsOfYear => 31 * DAY_MILLIS,
            DateTimeUnit::DayOfMonth => DAY_MILLIS,
            DateTimeUnit::HourOfDay => 3_600_000,
            DateTimeUnit::MinuteOfHour => 60_000,
            DateTimeUnit::SecondOfMinute => 1_000,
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

/// A date histogram's Rounding, prepared: its unit or interval, its time
/// zone and the offset of an OffsetRounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rounding {
    kind: Kind,
    zone: TimeZone,
    offset: i64,
}

impl Rounding {
    /// Rounding.builder(unit).timeZone(zone).offset(offset).build()
    pub fn of_unit(unit: DateTimeUnit, zone: TimeZone, offset: i64) -> Rounding {
        Rounding { kind: Kind::Unit(unit), zone, offset }
    }

    /// Rounding.builder(TimeValue).timeZone(zone).offset(offset).build()
    pub fn of_interval(interval: i64, zone: TimeZone, offset: i64) -> Result<Rounding, String> {
        if interval < 1 {
            return Err("Zero or negative time interval not supported".into());
        }
        Ok(Rounding { kind: Kind::Interval(interval), zone, offset })
    }

    /// Rounding.offset()
    pub fn offset(&self) -> i64 {
        self.offset
    }

    /// Rounding.withoutOffset()
    pub fn without_offset(&self) -> Rounding {
        Rounding { offset: 0, ..*self }
    }

    /// Rounding.prepare(min, max).fixedRoundingPoints(): the bucket starts
    /// from the one holding `min` up to `max`, when there are at most 128
    /// of them and the prepared rounding realizes them (maybeUseArray).
    /// OffsetRounding prepares its delegate over the range moved by the
    /// offset and moves the points back.
    pub fn fixed_rounding_points(&self, min: i64, max: i64) -> Result<Option<Vec<i64>>, String> {
        let (lo, hi) = (min.wrapping_sub(self.offset), max.wrapping_sub(self.offset));
        let delegate = self.without_offset();
        if !delegate.realizes_points(lo, hi) {
            return Ok(None);
        }
        let mut rounded = delegate.round(lo)?;
        let mut values = vec![rounded];
        loop {
            rounded = delegate.next_rounding_value(rounded)?;
            if rounded > hi {
                break;
            }
            if values.len() >= MAX_FIXED_POINTS {
                return Ok(None);
            }
            values.push(rounded);
        }
        Ok(Some(values.into_iter().map(|v| v.wrapping_add(self.offset)).collect()))
    }

    /// Whether the rounding prepared for [min, max] keeps
    /// PreparedRounding.maybeUseArray: every preparation does but those of
    /// a unit rounding to midnight in a zone whose offset changes in the
    /// range, where ToMidnightRounding declines when a transition moves the
    /// local time back to the previous day, and JavaTimeToMidnightRounding
    /// (a range too long for a lookup) always declines.
    fn realizes_points(&self, min: i64, max: i64) -> bool {
        // TimeIntervalRounding: FixedRounding, VariableRounding, JavaTimeRounding
        let Kind::Unit(unit) = self.kind else {
            return true;
        };
        // FixedNotToMidnightRounding, NotToMidnightRounding, JavaTimeNotToMidnightRounding
        if unit.sub_day_millis().is_some() {
            return true;
        }
        // LocalTimeOffset.checkForFixedZone
        let TimeZone::Region(region) = self.zone else {
            return true;
        };
        if region.rules.fixed_offset().is_some() {
            return true;
        }
        // TimeUnitRounding.prepareOffsetOrJavaTimeRounding: the lookup
        // reaches two units' worth back
        let min_lookup = min.wrapping_sub(2 * unit.extra_local_offset_lookup());
        let max_lookup = max;
        // LocalTimeOffset.collectTransitions, at second precision (Java's
        // division truncates)
        let transitions = region.rules.transitions_between(min_lookup / 1000, max_lookup / 1000);
        if transitions.len() > MAX_TRANSITIONS {
            return false;
        }
        // Lookup.fixedInRange: the offset at the maximum holds back to the
        // minimum (FixedToMidnightRounding)
        let inside = |t: &crate::tz::Transition| {
            let start = t.epoch_second.wrapping_mul(1000);
            start > min_lookup && start <= max_lookup
        };
        if !transitions.iter().any(inside) {
            return true;
        }
        !transitions.iter().any(moves_back_to_previous_day)
    }

    /// Prepared.round: the start of the bucket holding `utc`. The error is
    /// the message of the IllegalArgumentException a fixed interval throws
    /// when rounding walks back through too many transitions.
    pub fn round(&self, utc: i64) -> Result<i64, String> {
        Ok(self.round_in_zone(utc.wrapping_sub(self.offset))?.wrapping_add(self.offset))
    }

    /// Prepared.nextRoundingValue: the start of the bucket after the one
    /// holding `utc`
    pub fn next_rounding_value(&self, utc: i64) -> Result<i64, String> {
        Ok(self.next_in_zone(utc.wrapping_sub(self.offset))?.wrapping_add(self.offset))
    }

    fn round_in_zone(&self, utc: i64) -> Result<i64, String> {
        match self.zone.fixed_offset() {
            Some(seconds) => Ok(self.round_fixed(utc, seconds as i64 * 1000)),
            None => self.round_region(utc),
        }
    }

    fn next_in_zone(&self, utc: i64) -> Result<i64, String> {
        match self.zone.fixed_offset() {
            Some(seconds) => Ok(self.next_fixed(utc, seconds as i64 * 1000)),
            None => self.next_region(utc),
        }
    }

    /// FixedToMidnightRounding, FixedNotToMidnightRounding, FixedRounding:
    /// round in local time, back to UTC
    fn round_fixed(&self, utc: i64, zone_millis: i64) -> i64 {
        let local = utc.wrapping_add(zone_millis);
        let rounded = match self.kind {
            Kind::Unit(unit) => unit.round_floor(local),
            Kind::Interval(interval) => round_key(local, interval).wrapping_mul(interval),
        };
        rounded.wrapping_sub(zone_millis)
    }

    fn next_fixed(&self, utc: i64, zone_millis: i64) -> i64 {
        match self.kind {
            // FixedNotToMidnightRounding: the rounding one unit later
            Kind::Unit(unit) if unit.sub_day_millis().is_some() => {
                self.round_fixed(utc.wrapping_add(unit.sub_day_millis().expect("sub-day")), zone_millis)
            }
            // JavaTimeToMidnightRounding.nextRoundingValue: the next local
            // midnight of the unit, at the zone's (only) offset
            Kind::Unit(unit) => {
                let local = utc.wrapping_add(zone_millis);
                unit.next_midnight(unit.round_floor(local)).wrapping_sub(zone_millis)
            }
            Kind::Interval(interval) => {
                let local = utc.wrapping_add(zone_millis);
                round_key(local, interval).wrapping_add(1).wrapping_mul(interval).wrapping_sub(zone_millis)
            }
        }
    }

    /// The rules of a zone whose offset changes
    fn rules(&self) -> &'static ZoneRules {
        match self.zone {
            TimeZone::Region(r) => &r.rules,
            TimeZone::Fixed(_) => unreachable!("a fixed offset rounds in round_fixed"),
        }
    }

    /// JavaTimeToMidnightRounding.round, JavaTimeNotToMidnightRounding.round,
    /// TimeIntervalRounding.JavaTimeRounding.round
    fn round_region(&self, utc: i64) -> Result<i64, String> {
        let rules = self.rules();
        match self.kind {
            Kind::Unit(unit) => match unit.sub_day_millis() {
                None => Ok(first_time_on_day(rules, unit.round_floor(local_of(rules, utc)))),
                Some(_) => Ok(round_not_to_midnight(rules, unit, utc)),
            },
            Kind::Interval(interval) => self.round_interval(rules, interval, utc, 5000),
        }
    }

    /// JavaTimeToMidnightRounding.nextRoundingValue,
    /// AbstractNotToMidnightRounding.nextRoundingValue,
    /// JavaTimeRounding.nextRoundingValue
    fn next_region(&self, utc: i64) -> Result<i64, String> {
        let rules = self.rules();
        match self.kind {
            Kind::Unit(unit) => match unit.sub_day_millis() {
                None => {
                    let midnight = unit.round_floor(local_of(rules, utc));
                    Ok(first_time_on_day(rules, unit.next_midnight(midnight)))
                }
                Some(unit_millis) => {
                    let once = round_not_to_midnight(rules, unit, utc.wrapping_add(unit_millis));
                    if utc < once {
                        Ok(once)
                    } else {
                        Ok(round_not_to_midnight(rules, unit, utc.wrapping_add(2 * unit_millis)))
                    }
                }
            },
            Kind::Interval(interval) => {
                // the smallest rounded value above the rounding of `utc`:
                // step up by the interval, halving the step back and forth
                // around a transition
                let previous = self.round_interval(rules, interval, utc, 5000)?;
                let mut increment = interval;
                let mut from = previous;
                let mut iterations = 0;
                while {
                    iterations += 1;
                    iterations < 100
                } {
                    from = from.wrapping_add(increment);
                    let rounded = self.round_interval(rules, interval, from, 5000)?;
                    if rounded <= previous {
                        if increment < 0 {
                            increment = -increment / 2;
                        }
                        continue;
                    }
                    if self.round_interval(rules, interval, rounded.wrapping_sub(1), 5000)? > previous {
                        if increment > 0 {
                            increment = -increment / 2;
                        }
                        continue;
                    }
                    return Ok(rounded);
                }
                self.round_interval(rules, interval, from, 5000)
            }
        }
    }

    /// JavaTimeRounding.round(utcMillis, maxAttempts): round in local
    /// time, then take the latest offset valid there that does not put the
    /// result after `utc`; a result before the last transition retries
    /// from just before that transition.
    fn round_interval(&self, rules: &ZoneRules, interval: i64, original: i64, max_attempts: u32) -> Result<i64, String> {
        let mut utc = original;
        let mut attempts = 0;
        'attempt: while attempts < max_attempts {
            let rounded = round_key(local_of(rules, utc), interval).wrapping_mul(interval);
            let offsets = match valid_offsets(rules, rounded) {
                Ok(offsets) => offsets,
                Err(gap_start) => return Ok(gap_start),
            };
            let previous = rules.previous_transition_millis(utc.wrapping_add(1)).map(|t| t.epoch_second * 1000);
            for offset in offsets.iter().rev().flatten() {
                let instant = rounded.wrapping_sub(*offset as i64 * 1000);
                if let Some(transition) = previous.filter(|p| instant < *p) {
                    attempts += 1;
                    utc = transition - 1;
                    continue 'attempt;
                }
                if utc >= instant {
                    return Ok(instant);
                }
            }
            let first = offsets[0].expect("one offset at least");
            return Ok(rounded.wrapping_sub(first as i64 * 1000));
        }
        Err(format!(
            "Rounding[{interval} in {}][java.time] failed to round {utc} down: transitioned backwards through too many daylight savings time transitions",
            self.zone.id()
        ))
    }
}

/// The local time of an instant in a zone (LocalDateTime.ofInstant), as
/// milliseconds since the epoch read as UTC
fn local_of(rules: &ZoneRules, utc: i64) -> i64 {
    utc.wrapping_add(rules.offset_at(utc.div_euclid(1000)) as i64 * 1000)
}

/// ZoneRules.getValidOffsets of a local time (milliseconds): one offset,
/// or two in an overlap (the earlier instant's first); Err with the
/// instant of the transition (ZoneRules.getTransition) in a gap.
fn valid_offsets(rules: &ZoneRules, local: i64) -> Result<[Option<i32>; 2], i64> {
    match rules.valid_offsets(local.div_euclid(1000)) {
        ValidOffsets::One(offset) => Ok([Some(offset), None]),
        ValidOffsets::Overlap(t) => Ok([Some(t.before), Some(t.after)]),
        ValidOffsets::Gap(t) => Err(t.epoch_second * 1000),
    }
}

/// JavaTimeToMidnightRounding.firstTimeOnDay: the first instant of a
/// local midnight, the transition's when a gap skips it
fn first_time_on_day(rules: &ZoneRules, midnight: i64) -> i64 {
    match valid_offsets(rules, midnight) {
        Ok([Some(first), _]) => midnight.wrapping_sub(first as i64 * 1000),
        Ok([None, _]) => unreachable!("one offset at least"),
        Err(transition) => transition,
    }
}

/// JavaTimeNotToMidnightRounding.round: truncate the local time; a
/// result before the last transition retries from just before it.
fn round_not_to_midnight(rules: &ZoneRules, unit: DateTimeUnit, utc: i64) -> i64 {
    let mut instant = utc;
    loop {
        let truncated = truncate_as_local_time(rules, unit, instant);
        match (truncated, rules.previous_transition_millis(instant)) {
            (Some(t), None) => return t,
            (Some(t), Some(p)) if p.epoch_second * 1000 <= t => return t,
            (_, Some(p)) => instant = p.epoch_second * 1000 - 1,
            // a truncated time in a gap follows that gap's transition
            (None, None) => unreachable!("a gap without a transition"),
        }
    }
}

/// JavaTimeNotToMidnightRounding.truncateAsLocalTime: the truncated local
/// time at the latest valid offset not after `instant`; None in a gap.
fn truncate_as_local_time(rules: &ZoneRules, unit: DateTimeUnit, instant: i64) -> Option<i64> {
    let truncated = unit.round_floor(local_of(rules, instant));
    let offsets = valid_offsets(rules, truncated).ok()?;
    offsets.iter().rev().flatten().map(|o| truncated.wrapping_sub(*o as i64 * 1000)).find(|r| *r <= instant)
}

/// LocalTimeOffset.Lookup.movesBackToPreviousDay: an overlap whose local
/// time goes back into the previous day of the month, unless it changes
/// at midnight exactly.
fn moves_back_to_previous_day(t: &crate::tz::Transition) -> bool {
    if t.is_gap() {
        return false;
    }
    let (before, after) = (t.local_before(), t.local_after());
    let day = |local: i64| civil(local.div_euclid(86_400)).2;
    day(before) != day(after) && before.rem_euclid(86_400) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    #[test]
    fn calendar_units_round_in_utc() {
        // 2020-02-13T10:20:30.400Z (a Thursday)
        let t = 1_581_589_230_400;
        let r = |u| Rounding::of_unit(u, TimeZone::UTC, 0);
        assert_eq!(r(DateTimeUnit::SecondOfMinute).round(t).unwrap(), 1_581_589_230_000);
        assert_eq!(r(DateTimeUnit::MinuteOfHour).round(t).unwrap(), 1_581_589_200_000);
        assert_eq!(r(DateTimeUnit::HourOfDay).round(t).unwrap(), 1_581_588_000_000);
        assert_eq!(r(DateTimeUnit::DayOfMonth).round(t).unwrap(), 1_581_552_000_000);
        // Monday 2020-02-10
        assert_eq!(r(DateTimeUnit::WeekOfWeekyear).round(t).unwrap(), 1_581_292_800_000);
        assert_eq!(r(DateTimeUnit::MonthOfYear).round(t).unwrap(), 1_580_515_200_000);
        assert_eq!(r(DateTimeUnit::QuarterOfYear).round(t).unwrap(), 1_577_836_800_000);
        assert_eq!(r(DateTimeUnit::YearOfCentury).round(t).unwrap(), 1_577_836_800_000);
        // next: 2020-03-01, 2020-04-01, 2021-01-01, 2020-02-17
        assert_eq!(r(DateTimeUnit::MonthOfYear).next_rounding_value(t).unwrap(), 1_583_020_800_000);
        assert_eq!(r(DateTimeUnit::QuarterOfYear).next_rounding_value(t).unwrap(), 1_585_699_200_000);
        assert_eq!(r(DateTimeUnit::YearOfCentury).next_rounding_value(t).unwrap(), 1_609_459_200_000);
        assert_eq!(r(DateTimeUnit::WeekOfWeekyear).next_rounding_value(t).unwrap(), 1_581_897_600_000);
        assert_eq!(r(DateTimeUnit::HourOfDay).next_rounding_value(t).unwrap(), 1_581_591_600_000);
        // before the epoch: 1969-12-31T23:00:00Z rounds to that day
        assert_eq!(r(DateTimeUnit::DayOfMonth).round(-H).unwrap(), -24 * H);
        assert_eq!(r(DateTimeUnit::MonthOfYear).round(-1).unwrap(), -31 * 24 * H);
        // December rolls into the next year
        assert_eq!(r(DateTimeUnit::MonthOfYear).next_rounding_value(-1).unwrap(), 0);
    }

    #[test]
    fn fixed_rounding_points_stop_at_128() {
        const D: i64 = 24 * H;
        let day = Rounding::of_unit(DateTimeUnit::DayOfMonth, TimeZone::UTC, 0);
        // 2020-01-01T05:00Z to 2020-01-05T00:00Z: five days
        let jan1 = 1_577_836_800_000;
        assert_eq!(day.fixed_rounding_points(jan1 + 5 * H, jan1 + 4 * D).unwrap(), Some((0..5).map(|i| jan1 + i * D).collect()));
        // an offset moves the range, then the points
        let shifted = Rounding::of_unit(DateTimeUnit::DayOfMonth, TimeZone::UTC, 6 * H);
        assert_eq!(shifted.fixed_rounding_points(jan1, jan1 + D).unwrap(), Some(vec![jan1 - D + 6 * H, jan1 + 6 * H]));
        // 128 points realized, 129 not
        assert_eq!(day.fixed_rounding_points(jan1, jan1 + 127 * D).unwrap().map(|p| p.len()), Some(128));
        assert_eq!(day.fixed_rounding_points(jan1, jan1 + 128 * D).unwrap(), None);
    }

    #[test]
    fn regions_realize_points_unless_an_overlap_moves_back_a_day() {
        const D: i64 = 24 * H;
        let berlin = TimeZone::of("Europe/Berlin").expect("a region");
        let day = Rounding::of_unit(DateTimeUnit::DayOfMonth, berlin, 0);
        // January: no transition; a local midnight is 23:00Z
        let jan1 = 1_577_836_800_000 - H;
        assert_eq!(day.fixed_rounding_points(jan1, jan1 + 2 * D).unwrap(), Some(vec![jan1, jan1 + D, jan1 + 2 * D]));
        // over the spring gap and the autumn overlap (both inside a day):
        // a lookup with transitions, whose points are still realized
        let mar28 = 1_585_350_000_000;
        assert_eq!(day.fixed_rounding_points(mar28, mar28 + 2 * D).unwrap().map(|p| p.len()), Some(3));
        let oct24 = 1_603_490_400_000;
        assert_eq!(day.fixed_rounding_points(oct24, oct24 + 2 * D + H).unwrap().map(|p| p.len()), Some(3));
        // a sub-day unit and an interval always realize theirs
        let hour = Rounding::of_unit(DateTimeUnit::HourOfDay, berlin, 0);
        assert!(hour.fixed_rounding_points(oct24, oct24 + 10 * H).unwrap().is_some());
        let interval = Rounding::of_interval(3 * H, berlin, 0).unwrap();
        assert!(interval.fixed_rounding_points(oct24, oct24 + 10 * H).unwrap().is_some());
    }

    #[test]
    fn fixed_zones_and_offsets() {
        // a day at +05:00 starts at 19:00Z the day before
        let day = Rounding::of_unit(DateTimeUnit::DayOfMonth, TimeZone::Fixed(5 * 3600), 0);
        assert_eq!(day.round(0).unwrap(), -5 * H);
        assert_eq!(day.next_rounding_value(0).unwrap(), 19 * H);
        // an offset shifts the buckets: days starting at 06:00Z
        let shifted = Rounding::of_unit(DateTimeUnit::DayOfMonth, TimeZone::UTC, 6 * H);
        assert_eq!(shifted.round(5 * H).unwrap(), -18 * H);
        assert_eq!(shifted.next_rounding_value(5 * H).unwrap(), 6 * H);
        assert_eq!(shifted.without_offset().round(5 * H).unwrap(), 0);
        // fixed intervals floor toward negative infinity
        let iv = Rounding::of_interval(90 * 60_000, TimeZone::UTC, 0).unwrap();
        assert_eq!(iv.round(-1).unwrap(), -90 * 60_000);
        assert_eq!(iv.next_rounding_value(0).unwrap(), 90 * 60_000);
        let iv = Rounding::of_interval(3 * H, TimeZone::Fixed(-3600), 0).unwrap();
        assert_eq!(iv.round(0).unwrap(), -2 * H);
        assert!(Rounding::of_interval(0, TimeZone::UTC, 0).is_err());
    }

    /// An instant written "2014-10-26T01:01:01+02:00", in milliseconds
    fn time(text: &str) -> i64 {
        let n = |a: usize, b: usize| text[a..b].parse::<i64>().unwrap();
        let local = (epoch_day(n(0, 4), n(5, 7) as u32, n(8, 10) as u32) * 86_400 + n(11, 13) * 3600 + n(14, 16) * 60 + n(17, 19)) * 1000;
        let sign = if &text[19..20] == "+" { 1 } else { -1 };
        local - sign * (n(20, 22) * 3600 + n(23, 25) * 60) * 1000
    }

    fn zone(id: &str) -> TimeZone {
        TimeZone::of(id).unwrap_or_else(|| panic!("{id}"))
    }

    // RoundingTests.testTimeUnitRoundingDST
    #[test]
    fn hours_across_daylight_saving_time() {
        let hour = Rounding::of_unit(DateTimeUnit::HourOfDay, zone("CET"), 0);
        assert_eq!(hour.round(time("2014-10-26T01:01:01+02:00")).unwrap(), time("2014-10-26T01:00:00+02:00"));
        assert_eq!(hour.next_rounding_value(time("2014-10-26T01:00:00+02:00")).unwrap(), time("2014-10-26T02:00:00+02:00"));
        assert_eq!(hour.next_rounding_value(time("2014-10-26T02:00:00+02:00")).unwrap(), time("2014-10-26T02:00:00+01:00"));
        assert_eq!(hour.round(time("2014-03-30T01:01:01+01:00")).unwrap(), time("2014-03-30T01:00:00+01:00"));
        assert_eq!(hour.next_rounding_value(time("2014-03-30T01:00:00+01:00")).unwrap(), time("2014-03-30T03:00:00+02:00"));
        assert_eq!(hour.next_rounding_value(time("2014-03-30T03:00:00+02:00")).unwrap(), time("2014-03-30T04:00:00+02:00"));
        let chicago = Rounding::of_unit(DateTimeUnit::HourOfDay, zone("America/Chicago"), 0);
        assert_eq!(chicago.round(time("2014-03-09T03:01:01-05:00")).unwrap(), time("2014-03-09T03:00:00-05:00"));
        assert_eq!(chicago.round(time("2013-11-03T06:01:01-06:00")).unwrap(), time("2013-11-03T06:00:00-06:00"));
    }

    #[test]
    fn days_and_months_start_at_local_midnight() {
        let berlin = zone("Europe/Berlin");
        let day = Rounding::of_unit(DateTimeUnit::DayOfMonth, berlin, 0);
        // winter +01:00, summer +02:00
        assert_eq!(day.round(time("2026-01-15T12:00:00+00:00")).unwrap(), time("2026-01-15T00:00:00+01:00"));
        assert_eq!(day.round(time("2026-07-15T12:00:00+00:00")).unwrap(), time("2026-07-15T00:00:00+02:00"));
        // the day of the switch lasts 23 hours
        let switch = time("2026-03-29T00:00:00+01:00");
        assert_eq!(day.next_rounding_value(switch).unwrap(), time("2026-03-30T00:00:00+02:00"));
        let month = Rounding::of_unit(DateTimeUnit::MonthOfYear, berlin, 0);
        assert_eq!(month.next_rounding_value(time("2026-03-15T00:00:00+01:00")).unwrap(), time("2026-04-01T00:00:00+02:00"));
        // a midnight skipped by a gap starts at the transition: Sao Paulo
        // moved its clocks from 00:00 to 01:00 on 2018-11-04
        let sao_paulo = Rounding::of_unit(DateTimeUnit::DayOfMonth, zone("America/Sao_Paulo"), 0);
        assert_eq!(sao_paulo.round(time("2018-11-04T12:00:00-02:00")).unwrap(), time("2018-11-04T01:00:00-02:00"));
    }

    // RoundingTests.testTimeIntervalCET_DST_End, _DST_Start,
    // testTimeInterval_Kathmandu_DST_Start, testIntervalRounding_NotDivisibleInteval
    #[test]
    fn intervals_across_transitions() {
        let r = Rounding::of_interval(20 * 60_000, zone("CET"), 0).unwrap();
        for (at, expected) in [
            ("2015-10-25T01:55:00+02:00", "2015-10-25T01:40:00+02:00"),
            ("2015-10-25T02:15:00+02:00", "2015-10-25T02:00:00+02:00"),
            ("2015-10-25T02:55:00+02:00", "2015-10-25T02:40:00+02:00"),
            ("2015-10-25T02:15:00+01:00", "2015-10-25T02:00:00+01:00"),
            ("2015-10-25T03:15:00+01:00", "2015-10-25T03:00:00+01:00"),
            ("2016-03-27T01:55:00+01:00", "2016-03-27T01:40:00+01:00"),
            ("2016-03-27T02:00:00+01:00", "2016-03-27T03:00:00+02:00"),
            ("2016-03-27T03:35:00+02:00", "2016-03-27T03:20:00+02:00"),
        ] {
            assert_eq!(r.round(time(at)).unwrap(), time(expected), "{at}");
        }
        let r = Rounding::of_interval(20 * 60_000, zone("Asia/Kathmandu"), 0).unwrap();
        assert_eq!(r.round(time("1985-12-31T23:55:00+05:30")).unwrap(), time("1985-12-31T23:40:00+05:30"));
        assert_eq!(r.round(time("1986-01-01T00:16:00+05:45")).unwrap(), time("1986-01-01T00:15:00+05:45"));
        assert_eq!(r.round(time("1986-01-01T00:26:00+05:45")).unwrap(), time("1986-01-01T00:20:00+05:45"));
        let r = Rounding::of_interval(14 * 60_000, zone("CET"), 0).unwrap();
        assert_eq!(r.round(time("2016-03-27T01:59:00+01:00")).unwrap(), time("2016-03-27T01:58:00+01:00"));
        assert_eq!(r.round(time("2016-03-27T03:12:00+02:00")).unwrap(), time("2016-03-27T03:08:00+02:00"));
    }

    // RoundingTests.testHardNewtonsMethod, testOtherHardNewtonsMethod,
    // testHugeTimeInterval
    #[test]
    fn next_interval_values_and_huge_intervals() {
        let r = Rounding::of_interval(19_800_000, zone("Asia/Jerusalem"), 0).unwrap();
        assert_eq!(r.next_rounding_value(1_824_929_914_182).unwrap(), time("2027-10-31T01:30:00+03:00"));
        let r = Rounding::of_interval(13_800_000, zone("America/Glace_Bay"), 0).unwrap();
        assert_eq!(r.next_rounding_value(1_383_463_147_373).unwrap(), time("2013-11-03T03:40:00-04:00"));
        let r = Rounding::of_interval(480_000, zone("Portugal"), 0).unwrap();
        let rounded = r.round(972_780_720_000).unwrap();
        assert!(r.next_rounding_value(rounded).unwrap() > rounded);
        let r = Rounding::of_interval(80_000 * 86_400_000, zone("Asia/Tehran"), 0).unwrap();
        assert_eq!(r.round(time("2078-11-10T02:51:22+00:00") + 662).unwrap(), time("1970-01-01T00:00:00+03:30"));
    }
}
