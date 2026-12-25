// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/DataStreamLifecycle.java (Template: its constructor checks, toXContent,
//     Builder.composeTemplate; DownsamplingRound: its constructor check, validateRoundsIncorrectly,
//     toXContent; CLUSTER_LIFECYCLE_DEFAULT_ROLLOVER_SETTING),
//   cluster/metadata/ResettableValue.java (toXContent, shouldDisplayResetValue),
//   cluster/metadata/MetadataIndexTemplateService.java (resolveLifecycle, composeDataLifecycles),
//   action/downsample/DownsampleConfig.java (SamplingMethod, validateSourceAndTargetIntervals),
//   search/aggregations/bucket/histogram/DateHistogramInterval.java (estimateMillis),
//   search/aggregations/bucket/histogram/DateHistogramAggregationBuilder.java (DATE_FIELD_UNITS),
//   common/Rounding.java (DateTimeUnit fields),
//   action/admin/indices/rollover/RolloverConfiguration.java (evaluateAndConvertToXContent,
//     evaluateMaxAgeCondition), action/admin/indices/rollover/RolloverConditions.java
//     (toXContentFragment)
//
// The data stream lifecycle of a template (DataStreamLifecycle.Template of
// the data type): enabled, and the retention, downsampling rounds, sampling
// method and frozen-after age, each of which a template may leave out, set,
// or reset with an explicit null when templates are composed.

use serde_json::{Map, Value};

use core_codec_lucene::java_hash::hash_map_order;

use crate::errors::EsException;
use crate::rollover::TimeValue;

/// ResettableValue: undefined, reset (an explicit null) or a value.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Resettable<T> {
    #[default]
    Undefined,
    Reset,
    Value(T),
}

impl<T> Resettable<T> {
    pub fn is_defined(&self) -> bool {
        !matches!(self, Resettable::Undefined)
    }

    pub fn get(&self) -> Option<&T> {
        match self {
            Resettable::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// DownsampleConfig.SamplingMethod
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplingMethod {
    Aggregate,
    LastValue,
}

impl SamplingMethod {
    /// SamplingMethod.fromString (case-insensitive)
    pub fn from_label(label: &str) -> Result<SamplingMethod, EsException> {
        match label.to_lowercase().as_str() {
            "aggregate" => Ok(SamplingMethod::Aggregate),
            "last_value" => Ok(SamplingMethod::LastValue),
            _ => Err(EsException::illegal_argument(format!(
                "Sampling method [{label}] is not one of the accepted methods [aggregate, last_value]."
            ))),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SamplingMethod::Aggregate => "aggregate",
            SamplingMethod::LastValue => "last_value",
        }
    }
}

/// DateHistogramInterval.estimateMillis: a calendar unit's estimated
/// duration (ChronoUnit's), or the expression read as a TimeValue.
pub fn estimate_millis(expression: &str) -> Result<i64, EsException> {
    const YEAR_SECONDS: i64 = 31_556_952;
    let seconds = match expression {
        "year" | "1y" | "years" => Some(YEAR_SECONDS),
        "quarter" | "1q" => Some(YEAR_SECONDS / 4),
        "month" | "1M" | "months" => Some(YEAR_SECONDS / 12),
        "week" | "1w" => Some(7 * 86_400),
        "day" | "1d" => Some(86_400),
        "hour" | "1h" => Some(3_600),
        "minute" | "1m" => Some(60),
        "second" | "1s" => Some(1),
        _ => None,
    };
    match seconds {
        Some(s) => Ok(s * 1000),
        None => Ok(TimeValue::parse(expression, "DateHistogramInterval#estimateMillis")?.millis()),
    }
}

/// FIVE_MINUTES_MILLIS
const FIVE_MINUTES_MILLIS: i64 = 5 * 60 * 1000;

/// DataStreamLifecycle.DownsamplingRound
#[derive(Debug, Clone, PartialEq)]
pub struct DownsamplingRound {
    pub after: TimeValue,
    /// the DateHistogramInterval's expression
    pub fixed_interval: String,
}

impl DownsamplingRound {
    /// The record's constructor check.
    pub fn new(after: TimeValue, fixed_interval: String) -> Result<DownsamplingRound, EsException> {
        if estimate_millis(&fixed_interval)? < FIVE_MINUTES_MILLIS {
            return Err(EsException::illegal_argument(format!(
                "A downsampling round must have a fixed interval of at least five minutes but found: {fixed_interval}"
            )));
        }
        Ok(DownsamplingRound { after, fixed_interval })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("after".into(), Value::String(self.after.string_rep()));
        m.insert("fixed_interval".into(), Value::String(self.fixed_interval.clone()));
        Value::Object(m)
    }
}

/// TimeValue.compareTo: the durations in nanoseconds
fn compare_time(a: &TimeValue, b: &TimeValue) -> std::cmp::Ordering {
    (a.duration as i128 * a.nanos_per_unit).cmp(&(b.duration as i128 * b.nanos_per_unit))
}

/// DownsamplingRound.validateRoundsIncorrectly: the check a template's
/// rounds get, which compares every round with the first one only (the
/// state stored by earlier versions must still load).
fn validate_rounds_incorrectly(rounds: &[DownsamplingRound]) -> Result<(), EsException> {
    if rounds.is_empty() {
        return Err(EsException::illegal_argument("Downsampling configuration should have at least one round configured."));
    }
    if rounds.len() > 10 {
        return Err(EsException::illegal_argument(format!(
            "Downsampling configuration supports maximum 10 configured rounds. Found: {}",
            rounds.len()
        )));
    }
    let first = &rounds[0];
    for round in &rounds[1..] {
        if compare_time(&round.after, &first.after).is_lt() {
            return Err(EsException::illegal_argument(format!(
                "A downsampling round must have a later 'after' value than the proceeding, {} is not after {}.",
                round.after.string_rep(),
                first.after.string_rep()
            )));
        }
        validate_source_and_target_intervals(&first.fixed_interval, &round.fixed_interval)?;
    }
    Ok(())
}

/// DownsampleConfig.validateSourceAndTargetIntervals
fn validate_source_and_target_intervals(source: &str, target: &str) -> Result<(), EsException> {
    let source_millis = estimate_millis(source)?;
    let target_millis = estimate_millis(target)?;
    if source_millis >= target_millis {
        return Err(EsException::illegal_argument(format!(
            "Downsampling interval [{target}] must be greater than the source index interval [{source}]."
        )));
    }
    if target_millis % source_millis != 0 {
        return Err(EsException::illegal_argument(format!(
            "Downsampling interval [{target}] must be a multiple of the source index interval [{source}]."
        )));
    }
    Ok(())
}

/// DataStreamLifecycle.Template of the data type.
#[derive(Debug, Clone, PartialEq)]
pub struct LifecycleTemplate {
    pub enabled: bool,
    pub data_retention: Resettable<TimeValue>,
    pub downsampling: Resettable<Vec<DownsamplingRound>>,
    pub downsampling_method: Resettable<SamplingMethod>,
    pub frozen_after: Resettable<TimeValue>,
}

/// DOWNSAMPLING_METHOD_WITHOUT_ROUNDS_ERROR
const DOWNSAMPLING_METHOD_WITHOUT_ROUNDS_ERROR: &str =
    "Downsampling method can only be set when there is at least one downsampling round.";
/// DOWNSAMPLING_NOT_SUPPORTED_ERROR_MESSAGE
pub const FAILURES_DOWNSAMPLING_NOT_SUPPORTED: &str =
    "Failure store lifecycle does not support downsampling, please remove the downsampling configuration.";
/// FROZEN_AFTER_NOT_SUPPORTED_ON_FAILURES_ERROR_MESSAGE
pub const FAILURES_FROZEN_AFTER_NOT_SUPPORTED: &str =
    "Failure store lifecycle does not support freezing, please remove the frozen_after configuration.";

impl LifecycleTemplate {
    /// The record's constructor checks.
    pub fn new(
        enabled: bool,
        data_retention: Resettable<TimeValue>,
        downsampling: Resettable<Vec<DownsamplingRound>>,
        downsampling_method: Resettable<SamplingMethod>,
        frozen_after: Resettable<TimeValue>,
    ) -> Result<LifecycleTemplate, EsException> {
        if let Resettable::Value(rounds) = &downsampling {
            validate_rounds_incorrectly(rounds)?;
        } else if downsampling_method.get().is_some() {
            return Err(EsException::illegal_argument(DOWNSAMPLING_METHOD_WITHOUT_ROUNDS_ERROR));
        }
        Ok(LifecycleTemplate { enabled, data_retention, downsampling, downsampling_method, frozen_after })
    }

    /// The constructor checks of a lifecycle of the failures type (the
    /// failure store's): no downsampling rounds, before the checks every
    /// lifecycle takes.
    pub fn new_failures(
        enabled: bool,
        data_retention: Resettable<TimeValue>,
        downsampling: Resettable<Vec<DownsamplingRound>>,
        downsampling_method: Resettable<SamplingMethod>,
        frozen_after: Resettable<TimeValue>,
    ) -> Result<LifecycleTemplate, EsException> {
        if downsampling.get().is_some() {
            return Err(EsException::illegal_argument(FAILURES_DOWNSAMPLING_NOT_SUPPORTED));
        }
        LifecycleTemplate::new(enabled, data_retention, downsampling, downsampling_method, frozen_after)
    }

    /// Template.toXContent: `display_reset` false hides the explicit nulls
    /// (ResettableValue.hideResetValues); with `rollover`, the default
    /// rollover configuration evaluated for the template's retention.
    pub fn to_json(&self, display_reset: bool, rollover: bool) -> Value {
        fn put<T>(m: &mut Map<String, Value>, name: &str, v: &Resettable<T>, display_reset: bool, f: impl Fn(&T) -> Value) {
            match v {
                Resettable::Undefined => {}
                Resettable::Reset => {
                    if display_reset {
                        m.insert(name.into(), Value::Null);
                    }
                }
                Resettable::Value(x) => {
                    m.insert(name.into(), f(x));
                }
            }
        }
        let mut m = Map::new();
        m.insert("enabled".into(), Value::Bool(self.enabled));
        put(&mut m, "data_retention", &self.data_retention, display_reset, |t| Value::String(t.string_rep()));
        put(&mut m, "downsampling", &self.downsampling, display_reset, |r| {
            Value::Array(r.iter().map(DownsamplingRound::to_json).collect())
        });
        put(&mut m, "downsampling_method", &self.downsampling_method, display_reset, |s| Value::String(s.label().into()));
        put(&mut m, "frozen_after", &self.frozen_after, display_reset, |t| Value::String(t.string_rep()));
        if rollover {
            // getEffectiveDataRetention without a global retention: the
            // template's own, none when the lifecycle is disabled
            let retention = if self.enabled { self.data_retention.get() } else { None };
            m.insert("rollover".into(), default_rollover_json(retention));
        }
        Value::Object(m)
    }

    /// DataStreamLifecycle.Template.PARSER over a stored template (its
    /// values as Template.toXContent wrote them); None when it holds
    /// what that parser would not read.
    pub fn from_json(v: &Value) -> Option<LifecycleTemplate> {
        let Value::Object(m) = v else { return None };
        let mut enabled = true;
        let mut data_retention = Resettable::Undefined;
        let mut downsampling = Resettable::Undefined;
        let mut downsampling_method = Resettable::Undefined;
        let mut frozen_after = Resettable::Undefined;
        let time = |x: &Value, name: &str| -> Option<Resettable<TimeValue>> {
            match x {
                Value::Null => Some(Resettable::Reset),
                Value::String(s) => TimeValue::parse(s, name).ok().map(Resettable::Value),
                _ => None,
            }
        };
        for (k, x) in m {
            match k.as_str() {
                "enabled" => enabled = x.as_bool()?,
                "data_retention" => data_retention = time(x, "data_retention")?,
                "frozen_after" => frozen_after = time(x, "frozen_after")?,
                "downsampling" => {
                    downsampling = match x {
                        Value::Null => Resettable::Reset,
                        Value::Array(rounds) => Resettable::Value(
                            rounds
                                .iter()
                                .map(|r| {
                                    let after = TimeValue::parse(r.get("after")?.as_str()?, "after").ok()?;
                                    DownsamplingRound::new(after, r.get("fixed_interval")?.as_str()?.to_string()).ok()
                                })
                                .collect::<Option<Vec<_>>>()?,
                        ),
                        _ => return None,
                    }
                }
                "downsampling_method" => {
                    downsampling_method = match x {
                        Value::Null => Resettable::Reset,
                        Value::String(s) => Resettable::Value(SamplingMethod::from_label(s).ok()?),
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        LifecycleTemplate::new(enabled, data_retention, downsampling, downsampling_method, frozen_after).ok()
    }
}

/// MetadataIndexTemplateService.composeDataLifecycles: each template's
/// defined values replace the earlier ones, `enabled` always.
pub fn compose<'a>(lifecycles: impl IntoIterator<Item = &'a LifecycleTemplate>) -> Option<LifecycleTemplate> {
    let mut composed: Option<LifecycleTemplate> = None;
    for current in lifecycles {
        match &mut composed {
            None => composed = Some(current.clone()),
            Some(c) => {
                c.enabled = current.enabled;
                if current.data_retention.is_defined() {
                    c.data_retention = current.data_retention.clone();
                }
                if current.downsampling.is_defined() {
                    c.downsampling = current.downsampling.clone();
                }
                if current.downsampling_method.is_defined() {
                    c.downsampling_method = current.downsampling_method.clone();
                }
                if current.frozen_after.is_defined() {
                    c.frozen_after = current.frozen_after.clone();
                }
            }
        }
    }
    composed
}

/// RolloverConfiguration.evaluateMaxAgeCondition
fn evaluate_max_age(retention: Option<&TimeValue>) -> TimeValue {
    const DAY: i128 = 86_400_000_000_000;
    let days = |n: i64| TimeValue { duration: n, nanos_per_unit: DAY };
    let Some(r) = retention else { return days(30) };
    if compare_time(r, &days(1)).is_le() {
        return TimeValue { duration: 1, nanos_per_unit: 3_600_000_000_000 };
    }
    if compare_time(r, &days(14)).is_le() {
        return days(1);
    }
    if compare_time(r, &days(90)).is_le() {
        return days(7);
    }
    days(30)
}

/// RolloverConfiguration.evaluateAndConvertToXContent of the default of
/// cluster.lifecycle.default.rollover
/// ("max_age=auto,max_primary_shard_size=50gb,min_docs=1,max_primary_shard_docs=200000000"):
/// the concrete conditions in their HashMap's order, then max_age.
pub fn default_rollover_json(retention: Option<&TimeValue>) -> Value {
    let concrete: [(&str, Value); 3] = [
        ("max_primary_shard_size", Value::String("50gb".into())),
        ("min_docs", Value::from(1)),
        ("max_primary_shard_docs", Value::from(200_000_000)),
    ];
    let names: Vec<&str> = concrete.iter().map(|(n, _)| *n).collect();
    let mut m = Map::new();
    for i in hash_map_order(&names) {
        m.insert(concrete[i].0.into(), concrete[i].1.clone());
    }
    m.insert("max_age".into(), Value::String(format!("{} [automatic]", evaluate_max_age(retention).string_rep())));
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tv(s: &str) -> TimeValue {
        TimeValue::parse(s, "t").unwrap()
    }

    fn round(after: &str, interval: &str) -> DownsamplingRound {
        DownsamplingRound::new(tv(after), interval.into()).unwrap()
    }

    #[test]
    fn rounds_are_checked_against_the_first_one() {
        let e = DownsamplingRound::new(tv("1d"), "1m".into()).unwrap_err();
        assert_eq!(e.reason, "A downsampling round must have a fixed interval of at least five minutes but found: 1m");
        let t = |rounds| LifecycleTemplate::new(true, Resettable::Undefined, Resettable::Value(rounds), Resettable::Undefined, Resettable::Undefined);
        assert!(t(vec![round("1d", "5m"), round("2d", "10m")]).is_ok());
        let e = t(vec![round("1d", "10m"), round("2d", "15m")]).unwrap_err();
        assert_eq!(e.reason, "Downsampling interval [15m] must be a multiple of the source index interval [10m].");
        let e = t(vec![round("2d", "5m"), round("1d", "10m")]).unwrap_err();
        assert_eq!(e.reason, "A downsampling round must have a later 'after' value than the proceeding, 1d is not after 2d.");
        // the third round is compared with the first, not the second
        assert!(t(vec![round("1d", "5m"), round("3d", "1h"), round("2d", "10m")]).is_ok());
        let e = t(vec![]).unwrap_err();
        assert_eq!(e.reason, "Downsampling configuration should have at least one round configured.");
    }

    #[test]
    fn a_method_needs_rounds() {
        let e = LifecycleTemplate::new(
            true,
            Resettable::Undefined,
            Resettable::Undefined,
            Resettable::Value(SamplingMethod::LastValue),
            Resettable::Undefined,
        )
        .unwrap_err();
        assert_eq!(e.reason, DOWNSAMPLING_METHOD_WITHOUT_ROUNDS_ERROR);
    }

    #[test]
    fn composition_keeps_what_later_templates_leave_undefined() {
        let a = LifecycleTemplate::new(true, Resettable::Value(tv("10d")), Resettable::Undefined, Resettable::Undefined, Resettable::Undefined)
            .unwrap();
        let b = LifecycleTemplate::new(false, Resettable::Undefined, Resettable::Undefined, Resettable::Undefined, Resettable::Reset)
            .unwrap();
        let c = compose([&a, &b]).unwrap();
        assert_eq!(c.to_json(true, false).to_string(), r#"{"enabled":false,"data_retention":"10d","frozen_after":null}"#);
        assert_eq!(c.to_json(false, false).to_string(), r#"{"enabled":false,"data_retention":"10d"}"#);
        assert_eq!(LifecycleTemplate::from_json(&c.to_json(true, false)), Some(c));
    }

    #[test]
    fn the_default_rollover_follows_the_retention() {
        let max_age = |r: Option<&str>| {
            let t = r.map(tv);
            default_rollover_json(t.as_ref())["max_age"].as_str().unwrap().to_string()
        };
        assert_eq!(max_age(None), "30d [automatic]");
        assert_eq!(max_age(Some("1d")), "1h [automatic]");
        assert_eq!(max_age(Some("7d")), "1d [automatic]");
        assert_eq!(max_age(Some("10d")), "1d [automatic]");
        assert_eq!(max_age(Some("30d")), "7d [automatic]");
        assert_eq!(max_age(Some("365d")), "30d [automatic]");
    }
}
