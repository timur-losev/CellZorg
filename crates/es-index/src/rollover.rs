// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/rollover/Condition.java (toString, Stats, Result)
//   action/admin/indices/rollover/MaxAgeCondition.java, MaxDocsCondition.java, MaxSizeCondition.java,
//     MaxPrimaryShardSizeCondition.java, MaxPrimaryShardDocsCondition.java, MinAgeCondition.java,
//     MinDocsCondition.java, MinSizeCondition.java, MinPrimaryShardSizeCondition.java,
//     MinPrimaryShardDocsCondition.java (evaluate, toXContent)
//   action/admin/indices/rollover/RolloverConditions.java (PARSER, areConditionsMet,
//     hasMinConditions, hasMaxConditions)
//   action/admin/indices/rollover/TransportRolloverAction.java (evaluateConditions, buildStats)
//   action/admin/indices/rollover/MetadataRolloverService.java (generateRolloverIndexName,
//     INDEX_NAME_PATTERN)
//   libs/core/src/main/java/org/elasticsearch/core/TimeValue.java (getStringRep, toString)
//
// The conditions of a rollover request, evaluated against the statistics
// of the index the alias writes to. RolloverConditions keeps them in a
// java.util.HashMap by name and evaluateConditions collects the results
// into another, keyed by each condition's toString ("[max_docs: 1]"): the
// conditions iterate in the hash order of their names, the results in the
// hash order of their keys, which is what the response and the index's
// rollover_info show.

use core_codec_lucene::java_hash::{hash_map_copy_order, hash_map_order};
use es_codec::index_metadata::ConditionValue;

use crate::byte_size::{parse_bytes_size_value, ByteSizeValue};
use crate::errors::EsException;
use crate::settings::{human_readable_time, parse_time_parts};

/// Condition.Type (AUTOMATIC, the optimal shard count of data stream auto
/// sharding, takes no part here)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionType {
    Min,
    Max,
}

/// A parsed TimeValue: its duration and the nanoseconds of its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeValue {
    pub duration: i64,
    pub nanos_per_unit: i128,
}

impl TimeValue {
    /// TimeValue.parseTimeValue(sValue, settingName)
    pub fn parse(value: &str, setting: &str) -> Result<TimeValue, EsException> {
        let (duration, nanos_per_unit) = parse_time_parts(value, setting)?;
        Ok(TimeValue { duration, nanos_per_unit })
    }

    /// TimeValue.millis(): truncating, saturating
    pub fn millis(&self) -> i64 {
        (self.duration as i128 * self.nanos_per_unit / 1_000_000).clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }

    /// TimeValue.getStringRep: the duration in the unit it was given in
    pub fn string_rep(&self) -> String {
        const MS: i128 = 1_000_000;
        if self.duration < 0 && self.nanos_per_unit == MS {
            return self.duration.to_string();
        }
        let suffix = match self.nanos_per_unit {
            1 => "nanos",
            1_000 => "micros",
            MS => "ms",
            1_000_000_000 => "s",
            60_000_000_000 => "m",
            3_600_000_000_000 => "h",
            _ => "d",
        };
        format!("{}{suffix}", self.duration)
    }

    /// TimeValue.toString: toHumanReadableString(1)
    pub fn to_java_string(&self) -> String {
        human_readable_time(self.duration, self.nanos_per_unit)
    }
}

/// The value a condition holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Threshold {
    Age(TimeValue),
    Docs(i64),
    Size(ByteSizeValue),
}

/// A rollover condition: its name (one of CONDITION_NAMES) and value.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub name: &'static str,
    pub threshold: Threshold,
}

/// RolloverConditions.PARSER's fields, in declaration order
pub const CONDITION_NAMES: [&str; 10] = [
    "max_age",
    "max_docs",
    "max_size",
    "max_primary_shard_size",
    "max_primary_shard_docs",
    "min_age",
    "min_docs",
    "min_size",
    "min_primary_shard_size",
    "min_primary_shard_docs",
];

/// Condition.Stats: what the conditions are evaluated against
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub num_docs: i64,
    /// the index's creation date, in milliseconds
    pub index_created: i64,
    pub index_size: i64,
    pub max_primary_shard_size: i64,
    pub max_primary_shard_docs: i64,
}

impl Condition {
    /// The condition a field of the conditions object declares: the ages
    /// and sizes from a string, the document counts from a long. `None`
    /// for a name that is not a condition.
    pub fn of(name: &str, value: ConditionInput) -> Option<Result<Condition, EsException>> {
        let name: &'static str = CONDITION_NAMES.iter().find(|n| **n == name)?;
        let threshold = match (name, value) {
            ("max_age" | "min_age", ConditionInput::Text(s)) => TimeValue::parse(s, name).map(Threshold::Age),
            ("max_docs" | "min_docs" | "max_primary_shard_docs" | "min_primary_shard_docs", ConditionInput::Long(l)) => {
                Ok(Threshold::Docs(l))
            }
            (_, ConditionInput::Text(s)) if name.ends_with("size") => parse_bytes_size_value(s, name).map(Threshold::Size),
            _ => return None,
        };
        Some(threshold.map(|threshold| Condition { name, threshold }))
    }

    pub fn condition_type(&self) -> ConditionType {
        if self.name.starts_with("min_") {
            ConditionType::Min
        } else {
            ConditionType::Max
        }
    }

    /// Condition.toString: "[name: value]" with the value's toString
    pub fn key(&self) -> String {
        let value = match &self.threshold {
            Threshold::Age(t) => t.to_java_string(),
            Threshold::Docs(d) => d.to_string(),
            Threshold::Size(s) => s.to_java_string(),
        };
        format!("[{}: {value}]", self.name)
    }

    /// The condition's toXContent value: an age or a size as its string
    /// representation, a count as a number.
    pub fn xcontent_value(&self) -> ConditionValue {
        match &self.threshold {
            Threshold::Age(t) => ConditionValue::Text(t.string_rep()),
            Threshold::Docs(d) => ConditionValue::Long(*d),
            Threshold::Size(s) => ConditionValue::Text(s.string_rep()),
        }
    }

    /// Condition.evaluate
    pub fn evaluate(&self, stats: &Stats, now_millis: i64) -> bool {
        match (self.name, &self.threshold) {
            ("max_age" | "min_age", Threshold::Age(t)) => t.millis() <= now_millis - stats.index_created,
            ("max_docs" | "min_docs", Threshold::Docs(d)) => *d <= stats.num_docs,
            ("max_primary_shard_docs" | "min_primary_shard_docs", Threshold::Docs(d)) => *d <= stats.max_primary_shard_docs,
            ("max_size" | "min_size", Threshold::Size(s)) => stats.index_size >= s.bytes,
            ("max_primary_shard_size" | "min_primary_shard_size", Threshold::Size(s)) => stats.max_primary_shard_size >= s.bytes,
            _ => unreachable!("a condition's threshold matches its name"),
        }
    }
}

/// A conditions object field's value as the parser declares it
#[derive(Debug, Clone, Copy)]
pub enum ConditionInput<'a> {
    Text(&'a str),
    Long(i64),
}

/// RolloverConditions: by name, iterated in java.util.HashMap order
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RolloverConditions {
    conditions: Vec<Condition>,
}

impl RolloverConditions {
    /// Builder.addXCondition: a condition replaces the one of its name
    pub fn put(&mut self, condition: Condition) {
        self.conditions.retain(|c| c.name != condition.name);
        self.conditions.push(condition);
        let names: Vec<&str> = self.conditions.iter().map(|c| c.name).collect();
        let order = hash_map_order(&names);
        let mut sorted: Vec<Condition> = order.into_iter().map(|i| self.conditions[i].clone()).collect();
        std::mem::swap(&mut self.conditions, &mut sorted);
    }

    /// getConditionValues: in the map's order
    pub fn values(&self) -> &[Condition] {
        &self.conditions
    }

    pub fn has_conditions(&self) -> bool {
        !self.conditions.is_empty()
    }

    pub fn has_min_conditions(&self) -> bool {
        self.conditions.iter().any(|c| c.condition_type() == ConditionType::Min)
    }

    pub fn has_max_conditions(&self) -> bool {
        self.conditions.iter().any(|c| c.condition_type() == ConditionType::Max)
    }

    pub fn max_size(&self) -> Option<&Condition> {
        self.conditions.iter().find(|c| c.name == "max_size")
    }

    /// TransportRolloverAction.evaluateConditions: each condition's result
    /// by its key, in the results map's order; all false without stats.
    pub fn evaluate(&self, stats: Option<&Stats>, now_millis: i64) -> ConditionResults {
        let results: Vec<(String, bool)> =
            self.conditions.iter().map(|c| (c.key(), stats.is_some_and(|s| c.evaluate(s, now_millis)))).collect();
        let keys: Vec<&str> = results.iter().map(|(k, _)| k.as_str()).collect();
        let order = hash_map_order(&keys);
        ConditionResults(order.into_iter().map(|i| results[i].clone()).collect())
    }

    /// areConditionsMet: no results at all, or every min condition and
    /// some max condition met
    pub fn are_conditions_met(&self, results: &ConditionResults) -> bool {
        let met = |c: &Condition| results.get(&c.key()).unwrap_or(false);
        let all_min = self.conditions.iter().filter(|c| c.condition_type() == ConditionType::Min).all(met);
        let any_max = self.conditions.iter().filter(|c| c.condition_type() == ConditionType::Max).any(met);
        results.0.is_empty() || (all_min && any_max)
    }

    /// The conditions met, in the conditions' order (RolloverInfo's
    /// metConditions).
    pub fn met(&self, results: &ConditionResults) -> Vec<(String, ConditionValue)> {
        self.conditions
            .iter()
            .filter(|c| results.get(&c.key()).unwrap_or(false))
            .map(|c| (c.name.to_string(), c.xcontent_value()))
            .collect()
    }
}

/// The results of evaluateConditions, in the HashMap's order
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConditionResults(pub Vec<(String, bool)>);

impl ConditionResults {
    pub fn get(&self, key: &str) -> Option<bool> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }

    /// `new HashMap<>(results)`, the results a rollover's response reports
    /// (a table pre-sized for them, so the order can change)
    pub fn copied(&self) -> ConditionResults {
        let keys: Vec<&str> = self.0.iter().map(|(k, _)| k.as_str()).collect();
        ConditionResults(hash_map_copy_order(&keys).into_iter().map(|i| self.0[i].clone()).collect())
    }
}

/// MetadataRolloverService.generateRolloverIndexName: the name's counter
/// after the last '-' incremented and zero-padded to six digits, inside
/// the date math expression when the name is one.
/// `resolve_date_math` resolves the name for the pattern check.
pub fn generate_rollover_index_name(
    source_index_name: &str,
    resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
) -> Result<String, EsException> {
    let resolved = resolve_date_math(source_index_name)?;
    let is_date_math = resolved != source_index_name;
    // INDEX_NAME_PATTERN: ^.*-\d+$ (`.` stops at line terminators)
    let matches = resolved.rfind('-').is_some_and(|i| {
        let digits = &resolved[i + 1..];
        !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
            && !resolved[..i].contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
    });
    if !matches {
        return Err(EsException::illegal_argument(format!(
            "index name [{source_index_name}] does not match pattern '^.*-\\d+$'"
        )));
    }
    let number_index = source_index_name.rfind('-').expect("a separator '-'");
    let end = if is_date_math { source_index_name.len() - 1 } else { source_index_name.len() };
    // Integer.parseInt
    let counter: i32 = source_index_name[number_index + 1..end].parse().map_err(|_| {
        EsException::java(
            "number_format_exception",
            format!("For input string: \"{}\"", &source_index_name[number_index + 1..end]),
        )
    })?;
    let next = counter.wrapping_add(1);
    let padded = if next < 0 { format!("-{:05}", -(next as i64)) } else { format!("{next:06}") };
    Ok(format!("{}-{padded}{}", &source_index_name[..number_index], if is_date_math { ">" } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(name: &str, value: ConditionInput) -> Condition {
        Condition::of(name, value).expect("a condition").expect("parses")
    }

    #[test]
    fn conditions_print_and_evaluate_as_elasticsearch_does() {
        let age = cond("max_age", ConditionInput::Text("90s"));
        assert_eq!(age.key(), "[max_age: 1.5m]");
        assert_eq!(age.xcontent_value(), ConditionValue::Text("90s".into()));
        let size = cond("max_size", ConditionInput::Text("1100b"));
        assert_eq!(size.key(), "[max_size: 1kb]");
        assert_eq!(size.xcontent_value(), ConditionValue::Text("1100b".into()));
        let docs = cond("min_primary_shard_docs", ConditionInput::Long(2));
        assert_eq!(docs.key(), "[min_primary_shard_docs: 2]");
        assert_eq!(docs.condition_type(), ConditionType::Min);
        let stats = Stats { num_docs: 3, index_created: 1_000, index_size: 1_200, max_primary_shard_size: 10, max_primary_shard_docs: 2 };
        assert!(age.evaluate(&stats, 91_000));
        assert!(!age.evaluate(&stats, 90_999));
        assert!(size.evaluate(&stats, 0));
        assert!(docs.evaluate(&stats, 0));
        assert!(Condition::of("max_docs", ConditionInput::Text("1")).is_none());
        assert!(Condition::of("nope", ConditionInput::Long(1)).is_none());
    }

    #[test]
    fn min_conditions_need_a_max_condition_met() {
        let mut c = RolloverConditions::default();
        c.put(cond("min_docs", ConditionInput::Long(1)));
        c.put(cond("max_docs", ConditionInput::Long(5)));
        let stats = Stats { num_docs: 2, ..Stats::default() };
        let results = c.evaluate(Some(&stats), 0);
        assert_eq!(results.get("[min_docs: 1]"), Some(true));
        assert_eq!(results.get("[max_docs: 5]"), Some(false));
        assert!(!c.are_conditions_met(&results));
        let stats = Stats { num_docs: 5, ..Stats::default() };
        let results = c.evaluate(Some(&stats), 0);
        assert!(c.are_conditions_met(&results));
        assert_eq!(c.met(&results).len(), 2);
        assert!(RolloverConditions::default().are_conditions_met(&ConditionResults::default()));
        let none = c.evaluate(None, 0);
        assert!(none.0.iter().all(|(_, v)| !v));
    }

    #[test]
    fn rollover_names_increment_the_counter() {
        let plain = |s: &str| Ok(s.to_string());
        assert_eq!(generate_rollover_index_name("logs-1", &plain).unwrap(), "logs-000002");
        assert_eq!(generate_rollover_index_name("a-b-000009", &plain).unwrap(), "a-b-000010");
        assert_eq!(generate_rollover_index_name("x-1234567", &plain).unwrap(), "x-1234568");
        let e = generate_rollover_index_name("logs", &plain).unwrap_err();
        assert_eq!(e.reason, "index name [logs] does not match pattern '^.*-\\d+$'");
        let math = |s: &str| Ok(if s.starts_with('<') { "logs-2026.12.22-1".to_string() } else { s.to_string() });
        assert_eq!(generate_rollover_index_name("<logs-{now/d}-1>", &math).unwrap(), "<logs-{now/d}-000002>");
    }
}
