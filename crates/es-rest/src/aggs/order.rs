// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/{InternalOrder,BucketOrder,Aggregator,
//     AggregationExecutionException,InternalAggregations,
//     InternalAggregation}.java
//   search/aggregations/support/AggregationPath.java (toString)
//   search/aggregations/bucket/{BucketsAggregator,
//     InternalSingleBucketAggregation}.java
//   search/aggregations/bucket/filter/FilterAggregationBuilder.java
//     (FilterAggregator's sort path)
//   search/aggregations/metrics/{NumericMetricsAggregator,
//     InternalNumericMetricsAggregation,StatsAggregator,
//     ExtendedStatsAggregator,InternalExtendedStats,
//     AbstractTDigestPercentilesAggregator,PercentilesConfig}.java
//   common/util/{Comparators,ArrayUtils}.java
//
// Bucket orders on a sub-aggregation path (InternalOrder.Aggregation):
// `agg1>agg2>agg3`, `agg3.metric` or `agg3[metric]`, every element but
// the last a single-bucket aggregation, the last a single-bucket
// aggregation (its doc count) or a numeric metrics aggregation (its value,
// or the named value of a multi-value one). The aggregator validates the
// path against its sub-aggregators as it is created (BucketOrder.validate
// builds the comparator), an error an InvalidPath over the
// IllegalArgumentException. A shard compares the values of its own
// sub-aggregations (Comparators.compareDiscardNaN: NaN last either way);
// the reduce compares the reduced sub-aggregations' sort values
// (SortValue.compareTo, Double.compare, reversed for desc: NaN first
// when descending).

use std::cmp::Ordering;

use es_data::java_fmt::{java_parse_double, JavaNumberError};

use super::percentiles::Kind as PercentilesKind;
use super::pipeline::{parse_path as parse_elements, PathElement};
use super::reduced::{java_double_compare, Body, Prop, Reduced, ValueError};
use super::{field_failure, parsing, AggKind, AggSpec, OrderBy, Resolved, TermsOrder};
use crate::dsl::DslError;

/// InternalOrder.Aggregation's AggregationPath: its elements as given
/// (trimmed, the empty ones dropped) and parsed
#[derive(Debug, PartialEq, Eq)]
pub struct OrderPath {
    raw: Vec<String>,
    elements: Vec<PathElement>,
}

impl OrderPath {
    /// AggregationPath.toString: the elements joined by `>`
    pub(super) fn text(&self) -> String {
        self.raw.join(">")
    }

    /// AggregationPath.resolveTopmostAggregator: the path's first
    /// aggregation
    pub(super) fn first(&self) -> &str {
        &self.elements[0].name
    }
}

/// BucketOrder.aggregation(path, asc) as InternalOrder.Parser calls it:
/// AggregationPath.parse, its IllegalArgumentException under the order
/// field's failure
pub(super) fn parse(ty: &str, path: &str) -> Result<OrderPath, DslError> {
    let fail = |reason: String| field_failure(ty, "order", vec![("illegal_argument_exception", reason)]);
    let elements = parse_elements(path).map_err(fail)?;
    if elements.is_empty() {
        return Err(fail("Invalid path []".into()));
    }
    let raw = path.split('>').map(str::trim).filter(|e| !e.is_empty()).map(str::to_string).collect();
    Ok(OrderPath { raw, elements })
}

/// AggregationExecutionException.InvalidPath over the comparator's
/// IllegalArgumentException
/// (NumberFormatException, an IllegalArgumentException, keeps its type)
fn invalid_path(path: &OrderPath, (kind, cause): (&'static str, String)) -> DslError {
    let reason = format!("Invalid aggregation order path [{}]. {cause}", path.text());
    DslError { kind: "invalid_path", caused_by: vec![(kind, cause)], ..parsing(reason) }
}

/// The comparator's IllegalArgumentException
fn iae(reason: String) -> (&'static str, String) {
    ("illegal_argument_exception", reason)
}

const SORT_PATH: &str = "Buckets can only be sorted on a sub-aggregator path that is built out of zero or more single-bucket aggregations within the path and a final single-bucket or a metrics aggregation at the path end.";

/// An aggregator implementing SingleBucketAggregator: filter, global,
/// missing, and a nested or reverse_nested aggregation at a mapped path
/// (an unmapped one is a NonCollectingAggregator)
fn single_bucket(kind: &AggKind, r: &Resolved) -> bool {
    match kind {
        AggKind::Filter(_) | AggKind::Global | AggKind::Missing(_) => true,
        AggKind::Nested(_) | AggKind::ReverseNested(_) | AggKind::Join(_) => !r.queries.is_empty(),
        _ => false,
    }
}

/// The numeric metrics aggregators: single-value or multi-value
enum Metric<'a> {
    Single,
    Stats(bool),
    Percentiles(&'a [f64]),
}

fn metric(kind: &AggKind) -> Option<Metric<'_>> {
    match kind {
        AggKind::Min
        | AggKind::Max
        | AggKind::Sum
        | AggKind::Avg
        | AggKind::ValueCount
        | AggKind::Cardinality(_)
        | AggKind::WeightedAvg(_) => Some(Metric::Single),
        AggKind::Percentiles(p) => match p.kind {
            PercentilesKind::Mad => Some(Metric::Single),
            PercentilesKind::Percentiles | PercentilesKind::Ranks => Some(Metric::Percentiles(&p.keys)),
        },
        AggKind::Stats => Some(Metric::Stats(false)),
        AggKind::ExtendedStats { .. } => Some(Metric::Stats(true)),
        _ => None,
    }
}

/// InternalStats.Metrics and InternalExtendedStats.Metrics
const STATS: &[&str] = &["count", "sum", "min", "max", "avg"];
const EXTENDED_STATS: &[&str] = &[
    "count",
    "sum",
    "min",
    "max",
    "avg",
    "sum_of_squares",
    "variance",
    "variance_population",
    "variance_sampling",
    "std_deviation",
    "std_deviation_population",
    "std_deviation_sampling",
    "std_upper",
    "std_lower",
    "std_upper_population",
    "std_lower_population",
    "std_upper_sampling",
    "std_lower_sampling",
];

/// PercentilesConfig.indexOfKey: ArrayUtils.binarySearch with a
/// tolerance of 0.001 (the nearer neighbour of a missing key, the lower
/// one on a tie, when strictly within it)
fn has_key(keys: &[f64], key: f64) -> bool {
    if keys.is_empty() {
        return false;
    }
    // Arrays.binarySearch: Double.compare order
    match keys.binary_search_by(|k| java_double_compare(*k, key)) {
        Ok(_) => true,
        Err(high) => {
            let low = high as isize - 1;
            let low_error = if low >= 0 { key - keys[low as usize] } else { f64::INFINITY };
            let high_error = if high < keys.len() { keys[high] - key } else { f64::INFINITY };
            if high_error < low_error {
                high_error < 0.001
            } else {
                low_error < 0.001
            }
        }
    }
}

/// The bucket comparator of the aggregator at the path's end
/// (bucketComparator(key, order)): its checks
fn check_comparator(spec: &AggSpec, r: &Resolved, key: Option<&str>) -> Result<(), (&'static str, String)> {
    let name = &spec.name;
    // FilterAggregator: doc_count, else Aggregator.bucketComparator
    if let AggKind::Filter(_) = spec.kind {
        return match key {
            None | Some("doc_count") => Ok(()),
            Some(_) => Err(iae(SORT_PATH.into())),
        };
    }
    if single_bucket(&spec.kind, r) {
        // BucketsAggregator.bucketComparator
        return match key {
            None | Some("doc_count") => Ok(()),
            Some(_) => Err(iae(format!(
                "Ordering on a single-bucket aggregation can only be done on its doc_count. Either drop the key (a la \"{name}\") or change it to \"doc_count\" (a la \"{name}.doc_count\") or \"key\"."
            ))),
        };
    }
    match metric(&spec.kind) {
        Some(Metric::Single) => match key {
            None | Some("value") => Ok(()),
            Some(_) => Err(iae(format!(
                "Ordering on a single-value metrics aggregation can only be done on its value. Either drop the key (a la \"{name}\") or change it to \"value\" (a la \"{name}.value\")"
            ))),
        },
        Some(multi) => {
            let Some(key) = key else {
                return Err(iae("When ordering on a multi-value metrics aggregation a metric name must be specified.".into()));
            };
            let known = match multi {
                Metric::Stats(extended) => (if extended { EXTENDED_STATS } else { STATS }).contains(&key),
                // Double.parseDouble's NumberFormatException is an
                // IllegalArgumentException
                Metric::Percentiles(keys) => match java_parse_double(key) {
                    Ok(v) => has_key(keys, v),
                    Err(JavaNumberError::Format(message) | JavaNumberError::Unsupported(message)) => {
                        return Err(("number_format_exception", message))
                    }
                },
                Metric::Single => unreachable!("a multi-value metric"),
            };
            if known {
                Ok(())
            } else {
                Err(iae(format!("Unknown metric name [{key}] on multi-value metrics aggregation [{name}]")))
            }
        }
        None => Err(iae(SORT_PATH.into())),
    }
}

/// AggregationPath.bucketComparator against the aggregator's
/// sub-aggregators: resolveSortPathOnValidAgg element by element, then
/// the last aggregator's comparator
fn check_path(path: &OrderPath, mut specs: &[AggSpec], mut resolved: &[Resolved]) -> Result<(), (&'static str, String)> {
    let last = path.elements.len() - 1;
    for (i, element) in path.elements.iter().enumerate() {
        let Some(at) = specs.iter().position(|s| s.name == element.name) else {
            return Err(iae(format!(
                "The provided aggregation [{}] either does not exist, or is a pipeline aggregation and cannot be used to sort the buckets.",
                path.raw[i]
            )));
        };
        let (spec, r) = (&specs[at], &resolved[at]);
        if i == last {
            return check_comparator(spec, r, element.key.as_deref().or(element.metric.as_deref()));
        }
        if element.key.is_some() {
            return Err(iae(format!("Key only allowed on last aggregation path element but got [{}]", path.raw[i])));
        }
        // resolveSortPath: on a single-bucket aggregator alone
        if !single_bucket(&spec.kind, r) {
            return Err(iae(format!(
                "Buckets can only be sorted on a sub-aggregator path that is built out of zero or more single-bucket aggregations within the path and a final single-bucket or a metrics aggregation at the path end. [{}] is not single-bucket.",
                spec.name
            )));
        }
        specs = &spec.subs;
        resolved = &r.subs;
    }
    unreachable!("a path has elements")
}

/// BucketOrder.validate: each sub-aggregation path of the order checked
/// against the aggregation's resolved sub-aggregations
pub(super) fn validate(order: &TermsOrder, specs: &[AggSpec], resolved: &[Resolved]) -> Result<(), DslError> {
    for (by, _) in &order.0 {
        if let OrderBy::Path(path) = by {
            check_path(path, specs, resolved).map_err(|reason| invalid_path(path, reason))?;
        }
    }
    Ok(())
}

/// InternalAggregation.sortValue(key) of the path's last aggregation
fn leaf_value(agg: &Reduced, key: Option<&str>) -> Result<f64, String> {
    match &agg.body {
        // InternalSingleBucketAggregation.sortValue
        Body::Single(s) => match key {
            None | Some("doc_count") => Ok(s.doc_count as f64),
            Some(key) => Err(format!(
                "Unknown value key [{key}] for single-bucket aggregation [{}]. Either use [doc_count] as key or drop the key all together.",
                agg.name
            )),
        },
        Body::Leaf { prop: Prop::Single(v), .. } => match key {
            None | Some("value") => Ok(*v),
            Some(key) => Err(format!(
                "Unknown value key [{key}] for single-value metric aggregation [{}]. Either use [value] as key or drop the key all together",
                agg.name
            )),
        },
        Body::Leaf { prop: Prop::Multi(value), .. } => match key {
            None => Err("Missing value key in [null] which refers to a multi-value metric aggregation".into()),
            Some(key) => value(key).map_err(|e| match e {
                ValueError::NumberFormat => format!("For input string: \"{key}\""),
                ValueError::Other(e) => e.reason,
            }),
        },
        _ => Err(format!("Can't sort a [{}] aggregation [{}]", agg.ty, agg.name)),
    }
}

/// InternalAggregations.sortValue down the path's elements
fn path_value(path: &OrderPath, aggs: &[Reduced]) -> Result<f64, String> {
    let mut aggs = aggs;
    let mut i = 0;
    loop {
        let element = &path.elements[i];
        let Some(agg) = aggs.iter().find(|a| a.name == element.name) else {
            return Err(format!("Cannot find aggregation named [{}]", element.name));
        };
        if i + 1 == path.elements.len() {
            // the `[value]` or the `.value`
            return leaf_value(agg, element.key.as_deref().or(element.metric.as_deref()));
        }
        let next = &path.raw[i + 1];
        match &agg.body {
            Body::Single(s) => aggs = &s.aggs,
            Body::Leaf { prop: Prop::Single(_) | Prop::Multi(_), .. } => {
                return Err(format!("Metrics aggregations cannot have sub-aggregations (at [>{next}]"));
            }
            _ => return Err(format!("Can't sort by a descendant of a [{}] aggregation [{next}]", agg.ty)),
        }
        i += 1;
    }
}

/// Each sub-aggregation path's value of a bucket's aggregations, in the
/// order's element order (AggregationPath.resolveValue)
pub(super) fn sort_values(order: &TermsOrder, aggs: &[Reduced]) -> Result<Vec<f64>, DslError> {
    let mut out = Vec::new();
    for (by, _) in &order.0 {
        if let OrderBy::Path(path) = by {
            let value = path_value(path, aggs).map_err(|reason| DslError {
                kind: "illegal_argument_exception",
                ..parsing(format!("Invalid aggregation order path [{}]. {reason}", path.text()))
            })?;
            out.push(value);
        }
    }
    Ok(out)
}

/// The comparison of two path values: on a shard the aggregators'
/// (Comparators.compareDiscardNaN), in the reduce the sort values'
/// (Double.compare, reversed when descending)
pub(super) fn compare_values(a: f64, b: f64, asc: bool, shard: bool) -> Ordering {
    if shard {
        return match (a.is_nan(), b.is_nan()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) if asc => java_double_compare(a, b),
            (false, false) => java_double_compare(b, a),
        };
    }
    let o = java_double_compare(a, b);
    if asc {
        o
    } else {
        o.reverse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths() {
        let p = parse("terms", " a > b.avg ").unwrap();
        assert_eq!(p.text(), "a>b.avg");
        assert_eq!(p.elements.len(), 2);
        let e = parse("terms", ">").err().unwrap();
        assert_eq!((e.kind, e.caused_by[0].1.as_str()), ("x_content_parse_exception", "Invalid path []"));
        let e = parse("terms", "a.").err().unwrap();
        assert_eq!(e.caused_by[0].1, "Invalid path element [a.] in path [a.]");
    }

    #[test]
    fn percentile_keys_have_a_tolerance() {
        let keys = [1.0, 50.0, 99.0];
        assert!(has_key(&keys, 50.0));
        assert!(has_key(&keys, 50.0009));
        assert!(has_key(&keys, 98.9995));
        assert!(!has_key(&keys, 50.002));
        assert!(!has_key(&keys, f64::NAN));
        assert!(!has_key(&[], 1.0));
    }

    #[test]
    fn shard_comparisons_put_nan_last() {
        assert_eq!(compare_values(f64::NAN, 1.0, true, true), Ordering::Greater);
        assert_eq!(compare_values(f64::NAN, 1.0, false, true), Ordering::Greater);
        assert_eq!(compare_values(2.0, 1.0, false, true), Ordering::Less);
        // the reduce: Double.compare reversed
        assert_eq!(compare_values(f64::NAN, 1.0, false, false), Ordering::Less);
        assert_eq!(compare_values(f64::NAN, 1.0, true, false), Ordering::Greater);
    }
}
