// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (reads the IANA tz database as compiled to TZif, RFC 8536,
// with its POSIX TZ footer, POSIX.1-2017 section 8.3 and RFC 8536 section
// 3.3; answers the questions the Java SE API specification documents for
// java.time.zone.ZoneRules and ZoneOffsetTransition; no JDK or
// Elasticsearch source was transcribed)
//
// The rules of a region time zone (Europe/Paris): the offsets from UTC it
// has had and will have. The data is the IANA tz database the jiff-tzdb
// crate bundles (release 2026f; the JDK Elasticsearch 9.6.0 bundles has
// 2026e: DIVERGENCES D-0094). A zone's TZif data lists its transitions up to
// some year, then a POSIX TZ string gives the rule every later year follows.
//
// As java.time models them, the transitions are those where the offset
// changes (TZif also lists changes of the abbreviation or of the daylight
// saving flag alone, which are dropped here); before the first one the
// zone has its first local time type's offset (local mean time).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// A change of a zone's offset (ZoneOffsetTransition): at `epoch_second`
/// the offset goes from `before` to `after` (seconds east of UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub epoch_second: i64,
    pub before: i32,
    pub after: i32,
}

impl Transition {
    /// isGap: the local time jumps forward, skipping local times
    pub fn is_gap(&self) -> bool {
        self.after > self.before
    }

    /// getDateTimeBefore, as local seconds since the epoch
    pub fn local_before(&self) -> i64 {
        self.epoch_second + self.before as i64
    }

    /// getDateTimeAfter, as local seconds since the epoch
    pub fn local_after(&self) -> i64 {
        self.epoch_second + self.after as i64
    }
}

/// The offsets valid at a local date-time (ZoneRules.getValidOffsets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidOffsets {
    /// one offset: the local time occurs once
    One(i32),
    /// none: the local time falls in the gap of the transition
    Gap(Transition),
    /// two: the local time occurs twice, first at the transition's
    /// offset before (the earlier instant), then at its offset after
    Overlap(Transition),
}

/// A rule's day in a year (POSIX TZ "date")
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleDay {
    /// Jn: day n (1 to 365) of a year without February 29
    Julian(u16),
    /// n: day n (0 to 365), counting February 29
    ZeroBased(u16),
    /// Mm.w.d: weekday d (0 Sunday) of week w (1 to 5, 5 the last) of
    /// month m
    MonthWeekDay { month: u8, week: u8, weekday: u8 },
}

/// A change in the POSIX rule: a day, and the local time of day (seconds,
/// possibly negative or past 24 hours) in the offset in effect before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuleChange {
    day: RuleDay,
    time: i32,
}

/// A POSIX TZ string's rule: the standard offset, and if the zone observes
/// daylight saving time its offset and the changes into and out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PosixRule {
    std: i32,
    dst: Option<(i32, RuleChange, RuleChange)>,
}

/// The rules of a zone (ZoneRules).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneRules {
    /// the offset before the first transition
    initial: i32,
    /// the transitions TZif lists, where the offset changes, in order
    transitions: Vec<Transition>,
    /// the rule after the last listed transition
    rule: Option<PosixRule>,
}

/// The time zone ids java.time does not offer although the tz database
/// compiles them (the JDK of Elasticsearch 9.6.0 answers "Unknown
/// time-zone ID" for these; checked black-box against all 598 ids). The
/// JDK still offers the SystemV/ zones the tz database dropped in 2020b;
/// those are not here.
const EXCLUDED: [&str; 7] = ["EST", "Factory", "HST", "MST", "ROC", "localtime", "posixrules"];

/// A region of the tz database: its id and rules (a ZoneRegion).
#[derive(Debug, PartialEq, Eq)]
pub struct Region {
    pub id: &'static str,
    pub rules: ZoneRules,
}

/// The tz database region `id` (ZoneRulesProvider): ids are case
/// sensitive. None when the database has no such region. Each region is
/// read once and kept for the life of the process (the database holds a
/// few hundred), so zones are plain references.
pub fn region(id: &str) -> Option<&'static Region> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static Region>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut held = cache.lock().expect("the zone cache");
    if let Some(r) = held.get(id) {
        return Some(r);
    }
    if EXCLUDED.contains(&id) {
        return None;
    }
    let (canonical, data) = jiff_tzdb::get(id)?;
    if canonical != id {
        return None;
    }
    let region: &'static Region = Box::leak(Box::new(Region { id: canonical, rules: ZoneRules::from_tzif(data)? }));
    held.insert(canonical, region);
    Some(region)
}

/// The IANA release of the bundled database
pub fn database_version() -> &'static str {
    jiff_tzdb::VERSION
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be_i64(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

impl ZoneRules {
    /// A zone with one offset for all time
    pub fn fixed(offset: i32) -> ZoneRules {
        ZoneRules { initial: offset, transitions: Vec::new(), rule: None }
    }

    /// Reads TZif data (version 2 or later: the 64-bit block and the
    /// footer).
    pub fn from_tzif(data: &[u8]) -> Option<ZoneRules> {
        if data.get(..4)? != b"TZif" || *data.get(4)? < b'2' {
            return None;
        }
        let counts = |at: usize| -> Option<[usize; 6]> {
            let mut c = [0usize; 6];
            for (i, slot) in c.iter_mut().enumerate() {
                *slot = be_u32(data, at + 20 + 4 * i)? as usize;
            }
            Some(c)
        };
        // the version 1 block, skipped
        let [isut, isstd, leap, time, types, chars] = counts(0)?;
        let v1 = time * 4 + time + types * 6 + chars + leap * 8 + isstd + isut;
        let at = 44 + v1;
        if data.get(at..at + 4)? != b"TZif" {
            return None;
        }
        let [isut, isstd, leap, time, types, chars] = counts(at)?;
        let mut p = at + 44;
        let times: Vec<i64> = (0..time).map(|i| be_i64(data, p + 8 * i)).collect::<Option<_>>()?;
        p += time * 8;
        let indexes: Vec<usize> = data.get(p..p + time)?.iter().map(|&b| b as usize).collect();
        p += time;
        let mut offsets = Vec::with_capacity(types);
        for i in 0..types {
            offsets.push(be_u32(data, p + 6 * i)? as i32);
        }
        p += types * 6 + chars + leap * 12 + isstd + isut;
        let footer = data.get(p..)?;
        let rule = match footer.strip_prefix(b"\n").and_then(|f| f.iter().position(|&b| b == b'\n').map(|e| &f[..e])) {
            Some(text) if !text.is_empty() => Some(parse_posix(std::str::from_utf8(text).ok()?)?),
            _ => None,
        };
        // RFC 8536: local time type 0 before the first transition
        let initial = *offsets.first()?;
        let mut transitions = Vec::new();
        let mut current = initial;
        for (t, &i) in times.iter().zip(&indexes) {
            let after = *offsets.get(i)?;
            if after != current {
                transitions.push(Transition { epoch_second: *t, before: current, after });
                current = after;
            }
        }
        Some(ZoneRules { initial, transitions, rule })
    }

    /// isFixedOffset: the zone never changes its offset; its offset
    pub fn fixed_offset(&self) -> Option<i32> {
        let rule_fixed = match self.rule {
            None => true,
            Some(r) => r.dst.is_none() && r.std == self.last_offset(),
        };
        (self.transitions.is_empty() && rule_fixed).then_some(self.initial)
    }

    fn last_offset(&self) -> i32 {
        self.transitions.last().map_or(self.initial, |t| t.after)
    }

    /// The transitions the rule gives in `year` (by the UTC year of the
    /// local dates), in order, those that change nothing left out.
    fn rule_transitions(&self, year: i64) -> Vec<Transition> {
        let Some(rule) = self.rule else { return Vec::new() };
        let Some((dst, start, end)) = rule.dst else { return Vec::new() };
        let into = local_seconds(year, start) - rule.std as i64;
        let out = local_seconds(year, end) - dst as i64;
        let mut v = vec![
            Transition { epoch_second: into, before: rule.std, after: dst },
            Transition { epoch_second: out, before: dst, after: rule.std },
        ];
        v.sort_by_key(|t| t.epoch_second);
        v.retain(|t| t.before != t.after);
        v
    }

    /// The transitions in force after the listed ones whose instants lie
    /// in [from, to] (seconds), in order: the rule's, from the year of the
    /// last listed transition on.
    fn ruled_between(&self, from: i64, to: i64) -> Vec<Transition> {
        // (beyond +-1,000,000 years no date is read)
        const LIMIT: i64 = 1_000_000 * 366 * 86_400;
        let (from, to) = (from.max(-LIMIT), to.min(LIMIT));
        if self.rule.is_none() || from > to {
            return Vec::new();
        }
        let last = self.transitions.last().map(|t| t.epoch_second);
        let first_year = year_of(from.max(last.unwrap_or(-LIMIT))) - 1;
        let last_year = year_of(to) + 1;
        let mut out: Vec<Transition> = Vec::new();
        let mut offset = self.last_offset();
        let mut year = first_year;
        while year <= last_year {
            for t in self.rule_transitions(year) {
                if last.is_some_and(|l| t.epoch_second <= l) {
                    continue;
                }
                // the offset in effect carries over: a transition into the
                // offset already in effect changes nothing
                if t.after == offset {
                    continue;
                }
                let t = Transition { before: offset, ..t };
                offset = t.after;
                if t.epoch_second >= from && t.epoch_second <= to {
                    out.push(t);
                }
            }
            year += 1;
        }
        out
    }

    /// getOffset(Instant): the offset at an instant (seconds)
    pub fn offset_at(&self, epoch_second: i64) -> i32 {
        match self.previous_or_at(epoch_second) {
            Some(t) => t.after,
            None => self.initial,
        }
    }

    /// The last transition at or before an instant (seconds)
    fn previous_or_at(&self, epoch_second: i64) -> Option<Transition> {
        let listed_end = self.transitions.last().map(|t| t.epoch_second);
        if self.rule.is_some() && listed_end.is_none_or(|l| epoch_second > l) {
            // the rule's transitions over the past two years, then the last
            // listed one
            let ruled = self.ruled_between(epoch_second.saturating_sub(2 * 366 * 86_400), epoch_second);
            // a rule observing daylight saving time changes the offset
            // every year: none in the window means none since the listed ones
            if let Some(t) = ruled.last() {
                return Some(*t);
            }
            return self.transitions.last().copied();
        }
        let i = self.transitions.partition_point(|t| t.epoch_second <= epoch_second);
        (i > 0).then(|| self.transitions[i - 1])
    }

    /// previousTransition(Instant) at millisecond precision: the last
    /// transition strictly before `epoch_milli`
    pub fn previous_transition_millis(&self, epoch_milli: i64) -> Option<Transition> {
        // a transition at second s is before the instant when s*1000 < ms
        let second = epoch_milli.div_euclid(1000) - i64::from(epoch_milli.rem_euclid(1000) == 0);
        self.previous_or_at(second)
    }

    /// nextTransition(Instant) at second precision: the first transition
    /// strictly after `epoch_second`
    pub fn next_transition(&self, epoch_second: i64) -> Option<Transition> {
        let i = self.transitions.partition_point(|t| t.epoch_second <= epoch_second);
        if i < self.transitions.len() {
            return Some(self.transitions[i]);
        }
        self.rule?;
        let from = epoch_second.saturating_add(1);
        // a rule changes the offset at least every other year, or never
        for span in [2i64, 50] {
            let ruled = self.ruled_between(from, from.saturating_add(span * 366 * 86_400));
            if let Some(t) = ruled.first() {
                return Some(*t);
            }
        }
        None
    }

    /// The transitions whose instants lie in [from, to] (seconds), in
    /// order (getTransitions and getTransitionRules together).
    pub fn transitions_between(&self, from: i64, to: i64) -> Vec<Transition> {
        let mut out: Vec<Transition> =
            self.transitions.iter().filter(|t| t.epoch_second >= from && t.epoch_second <= to).copied().collect();
        out.extend(self.ruled_between(from, to));
        out
    }

    /// getValidOffsets / getTransition of a local date-time (seconds since
    /// the epoch, read as UTC)
    pub fn valid_offsets(&self, local_second: i64) -> ValidOffsets {
        // the transitions near the local time: offsets are within 18 hours
        let window = 19 * 3600;
        for t in self.transitions_between(local_second - 2 * window, local_second + 2 * window) {
            let (low, high) = if t.is_gap() { (t.local_before(), t.local_after()) } else { (t.local_after(), t.local_before()) };
            if local_second >= low && local_second < high {
                return if t.is_gap() { ValidOffsets::Gap(t) } else { ValidOffsets::Overlap(t) };
            }
        }
        // no transition window holds it: the offset of the instant it is
        // at either offset
        let guess = self.offset_at(local_second - self.offset_at(local_second) as i64);
        ValidOffsets::One(self.offset_at(local_second - guess as i64))
    }
}

/// The UTC year of an epoch second
fn year_of(epoch_second: i64) -> i64 {
    crate::java_time::civil(epoch_second.div_euclid(86_400)).0
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// The local date-time of a rule change in `year`, as seconds since the
/// epoch read as UTC
fn local_seconds(year: i64, change: RuleChange) -> i64 {
    let jan1 = crate::java_time::epoch_day(year, 1, 1);
    let day = match change.day {
        RuleDay::Julian(n) => {
            let n = n as i64;
            jan1 + n - 1 + i64::from(is_leap(year) && n >= 60)
        }
        RuleDay::ZeroBased(n) => jan1 + n as i64,
        RuleDay::MonthWeekDay { month, week, weekday } => {
            let first = crate::java_time::epoch_day(year, month as u32, 1);
            // 1970-01-01 was a Thursday (4)
            let first_weekday = (first + 4).rem_euclid(7);
            let mut day = first + (weekday as i64 - first_weekday).rem_euclid(7) + (week as i64 - 1) * 7;
            let next_month = if month == 12 {
                crate::java_time::epoch_day(year + 1, 1, 1)
            } else {
                crate::java_time::epoch_day(year, month as u32 + 1, 1)
            };
            while day >= next_month {
                day -= 7;
            }
            day
        }
    };
    day * 86_400 + change.time as i64
}

/// A POSIX TZ string: "std offset [dst [offset] [,start[/time],end[/time]]]"
fn parse_posix(text: &str) -> Option<PosixRule> {
    let b = text.as_bytes();
    let mut p = 0;
    name(b, &mut p)?;
    let std = -hms(b, &mut p, 24)?;
    if p == b.len() {
        return Some(PosixRule { std, dst: None });
    }
    name(b, &mut p)?;
    let dst = if p < b.len() && b[p] != b',' { -hms(b, &mut p, 24)? } else { std + 3600 };
    if b.get(p) != Some(&b',') {
        // no rule: POSIX's default rule is implementation defined; zic
        // always writes one
        return None;
    }
    p += 1;
    let start = change(b, &mut p)?;
    if b.get(p) != Some(&b',') {
        return None;
    }
    p += 1;
    let end = change(b, &mut p)?;
    (p == b.len()).then_some(PosixRule { std, dst: Some((dst, start, end)) })
}

/// A zone abbreviation: "<...>" or at least three letters
fn name(b: &[u8], p: &mut usize) -> Option<()> {
    if b.get(*p) == Some(&b'<') {
        let end = b[*p..].iter().position(|&c| c == b'>')?;
        *p += end + 1;
        return Some(());
    }
    let start = *p;
    while *p < b.len() && b[*p].is_ascii_alphabetic() {
        *p += 1;
    }
    (*p - start >= 3).then_some(())
}

/// [+-]hh[:mm[:ss]] in seconds (hours up to `max_hours`)
fn hms(b: &[u8], p: &mut usize, max_hours: i64) -> Option<i32> {
    let sign = match b.get(*p) {
        Some(b'-') => {
            *p += 1;
            -1
        }
        Some(b'+') => {
            *p += 1;
            1
        }
        _ => 1,
    };
    let number = |p: &mut usize| -> Option<i64> {
        let start = *p;
        while *p < b.len() && b[*p].is_ascii_digit() {
            *p += 1;
        }
        std::str::from_utf8(&b[start..*p]).ok()?.parse().ok()
    };
    let hours = number(p)?;
    if hours > max_hours {
        return None;
    }
    let mut total = hours * 3600;
    if b.get(*p) == Some(&b':') {
        *p += 1;
        total += number(p)? * 60;
        if b.get(*p) == Some(&b':') {
            *p += 1;
            total += number(p)?;
        }
    }
    Some((sign * total) as i32)
}

/// A rule change: a date, then "/time" (2:00 by default; RFC 8536 allows
/// -167 to 167 hours)
fn change(b: &[u8], p: &mut usize) -> Option<RuleChange> {
    let number = |p: &mut usize| -> Option<u16> {
        let start = *p;
        while *p < b.len() && b[*p].is_ascii_digit() {
            *p += 1;
        }
        std::str::from_utf8(&b[start..*p]).ok()?.parse().ok()
    };
    let day = match b.get(*p)? {
        b'J' => {
            *p += 1;
            let n = number(p)?;
            if !(1..=365).contains(&n) {
                return None;
            }
            RuleDay::Julian(n)
        }
        b'M' => {
            *p += 1;
            let month = number(p)?;
            if b.get(*p) != Some(&b'.') {
                return None;
            }
            *p += 1;
            let week = number(p)?;
            if b.get(*p) != Some(&b'.') {
                return None;
            }
            *p += 1;
            let weekday = number(p)?;
            if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
                return None;
            }
            RuleDay::MonthWeekDay { month: month as u8, week: week as u8, weekday: weekday as u8 }
        }
        c if c.is_ascii_digit() => {
            let n = number(p)?;
            if n > 365 {
                return None;
            }
            RuleDay::ZeroBased(n)
        }
        _ => return None,
    };
    let time = if b.get(*p) == Some(&b'/') {
        *p += 1;
        hms(b, p, 167)?
    } else {
        7200
    };
    Some(RuleChange { day, time })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        crate::java_time::epoch_day(y, m, d) * 86_400 + h * 3600 + mi * 60
    }

    #[test]
    fn reads_posix_rules() {
        let r = parse_posix("CET-1CEST,M3.5.0,M10.5.0/3").expect("a rule");
        assert_eq!(r.std, 3600);
        let (dst, start, end) = r.dst.expect("dst");
        assert_eq!(dst, 7200);
        assert_eq!(start, RuleChange { day: RuleDay::MonthWeekDay { month: 3, week: 5, weekday: 0 }, time: 7200 });
        assert_eq!(end.time, 3 * 3600);
        assert_eq!(parse_posix("<+0330>-3:30").expect("fixed"), PosixRule { std: 12_600, dst: None });
        assert_eq!(parse_posix("<-03>3<-02>,M3.5.0/-2,M10.5.0/-1").expect("negative times").dst.expect("dst").1.time, -7200);
    }

    #[test]
    fn paris_offsets_and_transitions() {
        let paris = &region("Europe/Paris").expect("Europe/Paris").rules;
        assert!(region("europe/paris").is_none(), "ids are case sensitive");
        assert!(region("Nowhere/Land").is_none());
        // CET in winter, CEST in summer, through the listed and ruled years
        assert_eq!(paris.offset_at(at(2000, 1, 15, 12, 0)), 3600);
        assert_eq!(paris.offset_at(at(2000, 7, 15, 12, 0)), 7200);
        assert_eq!(paris.offset_at(at(2090, 1, 15, 12, 0)), 3600);
        assert_eq!(paris.offset_at(at(2090, 7, 15, 12, 0)), 7200);
        // 2026-03-29 01:00 UTC: CET to CEST
        let spring = at(2026, 3, 29, 1, 0);
        assert_eq!(paris.offset_at(spring - 1), 3600);
        assert_eq!(paris.offset_at(spring), 7200);
        let next = paris.next_transition(at(2026, 1, 1, 0, 0)).expect("a transition");
        assert_eq!(next, Transition { epoch_second: spring, before: 3600, after: 7200 });
        assert_eq!(paris.previous_transition_millis(spring * 1000), paris.previous_transition_millis(spring * 1000 - 1));
        assert_eq!(paris.previous_transition_millis(spring * 1000 + 1), Some(next));
        // 02:30 local that day does not exist; 02:30 on 2026-10-25 twice
        assert!(matches!(paris.valid_offsets(at(2026, 3, 29, 2, 30)), ValidOffsets::Gap(t) if t == next));
        assert!(matches!(paris.valid_offsets(at(2026, 10, 25, 2, 30)), ValidOffsets::Overlap(t) if t.before == 7200));
        assert_eq!(paris.valid_offsets(at(2026, 6, 1, 12, 0)), ValidOffsets::One(7200));
        // local mean time before the first transition (+0:09:21)
        assert_eq!(paris.offset_at(at(1850, 1, 1, 0, 0)), 561);
        assert!(paris.fixed_offset().is_none());
    }

    #[test]
    fn fixed_and_southern_zones() {
        let kolkata = &region("Asia/Kolkata").expect("Asia/Kolkata").rules;
        assert_eq!(kolkata.offset_at(at(2026, 1, 1, 0, 0)), 19_800);
        assert!(kolkata.next_transition(at(2026, 1, 1, 0, 0)).is_none());
        let utc = &region("Etc/UTC").expect("Etc/UTC").rules;
        assert_eq!(utc.fixed_offset(), Some(0));
        // Sydney: AEDT (+11) in January, AEST (+10) in July
        let sydney = &region("Australia/Sydney").expect("Australia/Sydney").rules;
        assert_eq!(sydney.offset_at(at(2080, 1, 15, 0, 0)), 39_600);
        assert_eq!(sydney.offset_at(at(2080, 7, 15, 0, 0)), 36_000);
        let between = sydney.transitions_between(at(2080, 1, 1, 0, 0), at(2080, 12, 31, 0, 0));
        assert_eq!(between.len(), 2);
        assert_eq!((between[0].before, between[0].after, between[1].after), (39_600, 36_000, 39_600));
    }
}
