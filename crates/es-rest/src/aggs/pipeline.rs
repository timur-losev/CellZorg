// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   AggregatorFactories.java (parseAggregators: pipeline builders,
//     Builder.validate, validatePipelines, validateChildren,
//     resolvePipelineAggregatorOrder, buildPipelineTree)
//   PipelineAggregationBuilder.java (subAggregations, ValidationContext)
//   AggregationBuilder.java (validateSequentiallyOrdered,
//     validateSequentiallyOrderedWithoutGaps, bucketCardinality)
//   bucket/histogram/{HistogramAggregationBuilder,DateHistogramAggregationBuilder}.java
//     (validateSequentiallyOrdered, validateSequentiallyOrderedWithoutGaps)
//   InternalAggregations.java (topLevelReduce: maybeExecuteFinalReduce)
//   AggregationReduceContext.java (ForFinal: the pipeline tree built first)
//   InternalAggregation.java (reducePipelines)
//   InternalMultiBucketAggregation.java (reducePipelines, reducePipelineBuckets,
//     copyWithRewritenBuckets)
//   support/AggregationPath.java (parse, pathElementsAsStringList,
//     pathElementContainsBucketKey)
//   AggregationErrors.java (invalidPathElement)
//   pipeline/{PipelineAggregator,SiblingPipelineAggregator,BucketHelpers,
//     AbstractPipelineAggregationBuilder,BucketMetricsParser,
//     BucketMetricsPipelineAggregationBuilder,BucketMetricsPipelineAggregator,
//     AvgBucketPipelineAggregator,MaxBucketPipelineAggregator,
//     MinBucketPipelineAggregator,SumBucketPipelineAggregator,
//     StatsBucketPipelineAggregator,ExtendedStatsBucketParser,
//     ExtendedStatsBucketPipelineAggregationBuilder,
//     ExtendedStatsBucketPipelineAggregator,
//     PercentilesBucketPipelineAggregationBuilder,
//     PercentilesBucketPipelineAggregator,InternalPercentilesBucket,
//     InternalSimpleValue,InternalBucketMetricValue,InternalStatsBucket,
//     InternalExtendedStatsBucket,CumulativeSumPipelineAggregationBuilder,
//     CumulativeSumPipelineAggregator,SerialDiffPipelineAggregationBuilder,
//     SerialDiffPipelineAggregator}.java
//   (and modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/:
//   DerivativePipelineAggregationBuilder.java, DerivativePipelineAggregator.java,
//   Derivative.java, BucketSortPipelineAggregationBuilder.java,
//   BucketSortPipelineAggregator.java)
//   (and server/src/main/java/org/elasticsearch/common/Rounding.java,
//   DateHistogramAggregationBuilder.DATE_FIELD_UNITS: the derivative's units)
//
// The pipeline aggregations: the sibling ones that summarize a
// multi-bucket aggregation's buckets (avg_bucket, max_bucket, min_bucket,
// sum_bucket, stats_bucket, extended_stats_bucket, percentiles_bucket) and
// the parent ones that rewrite their parent's buckets (derivative,
// cumulative_sum, serial_diff, bucket_sort). They are parsed beside the
// aggregations of a level, validated with the request (each level's
// pipelines ordered by their dependencies, their buckets_path checked
// against the aggregations) and run on the final reduce's tree
// (aggs/reduced.rs): each aggregation's own pipelines after those of its
// buckets' aggregations, then the top level's. A `format` is a
// DocValueFormat.Decimal (a java.text.DecimalFormat pattern) built with
// the final reduce's pipeline tree, before any pipeline runs; the results
// print their values in it (*_as_string). bucket_script and bucket_selector run in aggs/bucket_script.rs, moving_fn
// in aggs/moving_fn.rs.

use std::cmp::Ordering;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use serde_json::{Map, Value};

use es_data::java_fmt::{java_parse_double, JavaNumberError};
use es_data::java_text::DecimalFormat;
use es_index::errors::EsException;

use super::reduced::{bucket_property, java_double_compare, Body, Bucket, BucketKey, PathError, Prop, Property, Reduced, ValueError};
use super::{composite, extended_stats, histogram, int_value, parsing, stats_value_of, token_name, unsupported, AggKind, AggSpec};
use crate::dsl::DslError;
use crate::json::{java_double, string};
use crate::sort::{json_double, Order};

pub const AVG_BUCKET: &str = "avg_bucket";
pub const MAX_BUCKET: &str = "max_bucket";
pub const MIN_BUCKET: &str = "min_bucket";
pub const SUM_BUCKET: &str = "sum_bucket";
pub const STATS_BUCKET: &str = "stats_bucket";
pub const EXTENDED_STATS_BUCKET: &str = "extended_stats_bucket";
pub const PERCENTILES_BUCKET: &str = "percentiles_bucket";
pub const DERIVATIVE: &str = "derivative";
pub const CUMULATIVE_SUM: &str = "cumulative_sum";
pub const SERIAL_DIFF: &str = "serial_diff";
pub const BUCKET_SORT: &str = "bucket_sort";

pub(super) const BUCKETS_PATH: &str = "buckets_path";

/// The pipeline aggregation types this node runs
pub(super) fn is_pipeline(ty: &str) -> bool {
    matches!(
        ty,
        AVG_BUCKET
            | MAX_BUCKET
            | MIN_BUCKET
            | SUM_BUCKET
            | STATS_BUCKET
            | EXTENDED_STATS_BUCKET
            | PERCENTILES_BUCKET
            | DERIVATIVE
            | CUMULATIVE_SUM
            | SERIAL_DIFF
            | BUCKET_SORT
            | super::bucket_script::BUCKET_SCRIPT
            | super::bucket_script::BUCKET_SELECTOR
            | super::moving_fn::MOVING_FN
    )
}

/// BucketHelpers.GapPolicy
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapPolicy {
    InsertZeros,
    Skip,
    KeepValues,
}

impl GapPolicy {
    /// GapPolicy.parse: the name the text matches
    pub(super) fn parse(text: &str) -> Result<GapPolicy, DslError> {
        match text {
            "insert_zeros" => Ok(GapPolicy::InsertZeros),
            "skip" => Ok(GapPolicy::Skip),
            "keep_values" => Ok(GapPolicy::KeepValues),
            _ => Err(parsing(format!("Invalid gap policy: [{text}], accepted values: [insert_zeros, skip, keep_values]"))),
        }
    }

    pub(super) fn is_skippable(self) -> bool {
        self != GapPolicy::InsertZeros
    }

    /// processValue: a bucket's value under the policy (NaN for a gap
    /// that is skipped)
    fn process(self, doc_count: u64, value: f64) -> f64 {
        match self {
            GapPolicy::InsertZeros if value.is_infinite() || value.is_nan() || doc_count == 0 => 0.0,
            GapPolicy::Skip if value.is_infinite() || doc_count == 0 => f64::NAN,
            GapPolicy::KeepValues if value.is_infinite() || value.is_nan() => f64::NAN,
            _ => value,
        }
    }
}

/// What a pipeline aggregation computes.
#[derive(Clone, Debug, PartialEq)]
pub enum PipeKind {
    Avg,
    Max,
    Min,
    Sum,
    Stats,
    ExtendedStats { sigma: f64 },
    Percentiles { percents: Vec<f64>, keyed: bool },
    /// the x axis units' milliseconds, or the text that failed to parse
    Derivative { units: Option<String> },
    CumulativeSum,
    SerialDiff { lag: usize },
    BucketSort { sorts: Vec<(String, Order)>, from: usize, size: Option<usize> },
    /// the variables (name, buckets path) in request order, and the script
    BucketScript { vars: Vec<(String, String)>, script: Box<crate::script::Script> },
    BucketSelector { vars: Vec<(String, String)>, script: Box<crate::script::Script> },
    MovingFn { script: Box<crate::script::Script>, window: i32, shift: i32 },
}

/// A PipelineAggregationBuilder.
#[derive(Clone, Debug, PartialEq)]
pub struct PipeSpec {
    pub name: String,
    pub ty: &'static str,
    pub paths: Vec<String>,
    pub gap_policy: GapPolicy,
    pub kind: PipeKind,
    /// the `meta` of the definition, rendered
    pub meta: Option<String>,
    /// the `format` (formatter(): a DocValueFormat.Decimal, else RAW)
    pub format: Option<String>,
}

impl PipeSpec {
    fn is_bucket_metric(&self) -> bool {
        matches!(
            self.kind,
            PipeKind::Avg
                | PipeKind::Max
                | PipeKind::Min
                | PipeKind::Sum
                | PipeKind::Stats
                | PipeKind::ExtendedStats { .. }
                | PipeKind::Percentiles { .. }
        )
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// parser.text() of a buckets_path array element
fn path_text(ty: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        other => Err(unsupported(format!("[{ty}] a [{BUCKETS_PATH}] element of type {} is not supported yet", token_name(other)))),
    }
}

/// The builder of pipeline aggregation type `ty` from its body.
pub(super) fn parse(name: &str, ty: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    match ty {
        DERIVATIVE => parse_derivative(name, b),
        SERIAL_DIFF => parse_serial_diff(name, b),
        CUMULATIVE_SUM => parse_cumulative_sum(name, b),
        BUCKET_SORT => parse_bucket_sort(name, b),
        super::bucket_script::BUCKET_SCRIPT => super::bucket_script::parse_bucket_script(name, b),
        super::bucket_script::BUCKET_SELECTOR => super::bucket_script::parse_bucket_selector(name, b),
        super::moving_fn::MOVING_FN => super::moving_fn::parse_moving_fn(name, b),
        _ => parse_bucket_metric(name, ty, b),
    }
}

/// BucketMetricsParser.parse, with the extended_stats_bucket and
/// percentiles_bucket tokens; the builder gets the first path only.
fn parse_bucket_metric(name: &str, ty: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let ty: &'static str = match ty {
        AVG_BUCKET => AVG_BUCKET,
        MAX_BUCKET => MAX_BUCKET,
        MIN_BUCKET => MIN_BUCKET,
        SUM_BUCKET => SUM_BUCKET,
        STATS_BUCKET => STATS_BUCKET,
        EXTENDED_STATS_BUCKET => EXTENDED_STATS_BUCKET,
        _ => PERCENTILES_BUCKET,
    };
    let mut paths: Option<Vec<String>> = None;
    let mut gap_policy = GapPolicy::Skip;
    let (mut sigma, mut percents, mut keyed) = (None, None, None);
    let mut format = None;
    let unexpected = |field: &str, v: &Value| parsing(format!("Unexpected token {} [{field}] in [{name}]", token_name(v)));
    for (field, v) in b {
        match v {
            Value::String(s) => match field.as_str() {
                "format" => format = Some(s.clone()),
                BUCKETS_PATH => paths = Some(vec![s.clone()]),
                "gap_policy" => gap_policy = GapPolicy::parse(s)?,
                _ => return Err(unexpected(field, v)),
            },
            Value::Array(items) => match field.as_str() {
                BUCKETS_PATH => paths = Some(items.iter().map(|i| path_text(ty, i)).collect::<Result<_, _>>()?),
                "percents" if ty == PERCENTILES_BUCKET => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        out.push(match item {
                            Value::Number(n) => n.as_f64().expect("a JSON number"),
                            Value::String(text) => java_parse_double(text).map_err(|e| match e {
                                JavaNumberError::Format(m) => DslError { kind: "number_format_exception", ..parsing(m) },
                                JavaNumberError::Unsupported(m) => unsupported(format!("[{ty}] [percents] given as a {m} is not supported yet")),
                            })?,
                            other => {
                                return Err(unsupported(format!("[{ty}] a [percents] element of type {} is not supported yet", token_name(other))))
                            }
                        });
                    }
                    percents = Some(out);
                }
                _ => return Err(unexpected(field, v)),
            },
            Value::Number(n) if field == "sigma" && ty == EXTENDED_STATS_BUCKET => {
                let s = n.as_f64().expect("a JSON number");
                // ExtendedStatsBucketPipelineAggregationBuilder.sigma
                if s < 0.0 {
                    return Err(iae("sigma must be a non-negative double"));
                }
                sigma = Some(s);
            }
            Value::Bool(k) if field == "keyed" && ty == PERCENTILES_BUCKET => keyed = Some(*k),
            _ => return Err(unexpected(field, v)),
        }
    }
    let Some(paths) = paths else {
        return Err(parsing(format!("Missing required field [{BUCKETS_PATH}] for aggregation [{name}]")));
    };
    let Some(first) = paths.into_iter().next() else {
        return Err(DslError { kind: "array_index_out_of_bounds_exception", ..parsing("Index 0 out of bounds for length 0") });
    };
    let kind = match ty {
        AVG_BUCKET => PipeKind::Avg,
        MAX_BUCKET => PipeKind::Max,
        MIN_BUCKET => PipeKind::Min,
        SUM_BUCKET => PipeKind::Sum,
        STATS_BUCKET => PipeKind::Stats,
        EXTENDED_STATS_BUCKET => PipeKind::ExtendedStats { sigma: sigma.unwrap_or(2.0) },
        _ => {
            // setPercents
            let percents = percents.unwrap_or_else(|| vec![1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0]);
            if percents.iter().any(|p| !(0.0..=100.0).contains(p)) {
                return Err(iae("percents must only contain non-null doubles from 0.0-100.0 inclusive"));
            }
            PipeKind::Percentiles { percents, keyed: keyed.unwrap_or(true) }
        }
    };
    Ok(PipeSpec { name: name.to_string(), ty, paths: vec![first], gap_policy, kind, meta: None, format })
}

/// The hand-written parsers' loop (DerivativePipelineAggregationBuilder
/// and SerialDiffPipelineAggregationBuilder.parse): strings, arrays and
/// numbers by field, anything else refused.
fn parse_derivative(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let mut paths: Option<Vec<String>> = None;
    let (mut gap_policy, mut units, mut format) = (GapPolicy::Skip, None, None);
    for (field, v) in b {
        match v {
            Value::String(s) => match field.as_str() {
                "format" => format = Some(s.clone()),
                BUCKETS_PATH => paths = Some(vec![s.clone()]),
                "gap_policy" => gap_policy = GapPolicy::parse(s)?,
                "unit" => units = Some(s.clone()),
                _ => return Err(parsing(format!("Unknown key for a VALUE_STRING in [{name}]: [{field}]."))),
            },
            Value::Array(items) if field == BUCKETS_PATH => {
                paths = Some(items.iter().map(|i| path_text(DERIVATIVE, i)).collect::<Result<_, _>>()?)
            }
            Value::Array(_) => return Err(parsing(format!("Unknown key for a START_ARRAY in [{name}]: [{field}]."))),
            other => return Err(parsing(format!("Unexpected token {} in [{name}].", token_name(other)))),
        }
    }
    let Some(paths) = paths else {
        return Err(parsing(format!("Missing required field [{BUCKETS_PATH}] for derivative aggregation [{name}]")));
    };
    let Some(first) = paths.into_iter().next() else {
        return Err(DslError { kind: "array_index_out_of_bounds_exception", ..parsing("Index 0 out of bounds for length 0") });
    };
    Ok(PipeSpec { name: name.to_string(), ty: DERIVATIVE, paths: vec![first], gap_policy, kind: PipeKind::Derivative { units }, meta: None, format })
}

fn parse_serial_diff(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let mut paths: Option<Vec<String>> = None;
    let (mut gap_policy, mut lag, mut format) = (GapPolicy::Skip, 1usize, None);
    for (field, v) in b {
        match v {
            Value::String(s) => match field.as_str() {
                "format" => format = Some(s.clone()),
                BUCKETS_PATH => paths = Some(vec![s.clone()]),
                "gap_policy" => gap_policy = GapPolicy::parse(s)?,
                _ => return Err(parsing(format!("Unknown key for a VALUE_STRING in [{name}]: [{field}]."))),
            },
            Value::Number(_) if field == "lag" => {
                // intValue(true): a fraction truncated
                let n = int_value(SERIAL_DIFF, "lag", v)?;
                if n <= 0 {
                    return Err(parsing(format!(
                        "Lag must be a positive, non-zero integer.  Value supplied was{n} in [{name}]: [{field}]."
                    )));
                }
                lag = n as usize;
            }
            Value::Number(_) => return Err(parsing(format!("Unknown key for a VALUE_NUMBER in [{name}]: [{field}]."))),
            Value::Array(items) if field == BUCKETS_PATH => {
                paths = Some(items.iter().map(|i| path_text(SERIAL_DIFF, i)).collect::<Result<_, _>>()?)
            }
            Value::Array(_) => return Err(parsing(format!("Unknown key for a START_ARRAY in [{name}]: [{field}]."))),
            other => return Err(parsing(format!("Unexpected token {} in [{name}].", token_name(other)))),
        }
    }
    let Some(paths) = paths else {
        return Err(parsing(format!("Missing required field [{BUCKETS_PATH}] for derivative aggregation [{name}]")));
    };
    let Some(first) = paths.into_iter().next() else {
        return Err(DslError { kind: "array_index_out_of_bounds_exception", ..parsing("Index 0 out of bounds for length 0") });
    };
    Ok(PipeSpec { name: name.to_string(), ty: SERIAL_DIFF, paths: vec![first], gap_policy, kind: PipeKind::SerialDiff { lag }, meta: None, format })
}

/// ObjectParser's message for an unknown field
fn unknown_field(ty: &str, field: &str, candidates: &[&str]) -> DslError {
    DslError { kind: "x_content_parse_exception", ..parsing(crate::aliases::unknown_field(ty, field, candidates)) }
}

/// declareStringArray: a string, or an array of values' text
fn string_array(ty: &str, field: &str, v: &Value) -> Result<Vec<String>, DslError> {
    match v {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(items) => items.iter().map(|i| path_text(ty, i)).collect(),
        other => Err(histogram::type_failure(ty, field, other)),
    }
}

/// CumulativeSumPipelineAggregationBuilder.PARSER (a
/// ConstructingObjectParser over `buckets_path`)
fn parse_cumulative_sum(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let (mut paths, mut format) = (None, None);
    for (field, v) in b {
        match field.as_str() {
            BUCKETS_PATH => paths = Some(string_array(CUMULATIVE_SUM, field, v)?),
            "format" => format = Some(histogram::string_value(CUMULATIVE_SUM, field, v)?.to_string()),
            _ => return Err(unknown_field(CUMULATIVE_SUM, field, &[BUCKETS_PATH, "format"])),
        }
    }
    let Some(paths) = paths else { return Err(iae(format!("Required [{BUCKETS_PATH}]"))) };
    Ok(PipeSpec { name: name.to_string(), ty: CUMULATIVE_SUM, paths, gap_policy: GapPolicy::InsertZeros, kind: PipeKind::CumulativeSum, meta: None, format })
}

/// A field of BucketSortPipelineAggregationBuilder.PARSER whose setter
/// waits for the builder (ConstructingObjectParser queues it until `sort`
/// arrives, or until the object ends without it).
enum Queued {
    From(i32),
    Size(i32),
    GapPolicy(GapPolicy),
}

/// "failed to build [bucket_sort] after last required field arrived" over
/// a queued setter's field failure
fn sort_build_failure(inner: DslError) -> DslError {
    DslError {
        kind: "x_content_parse_exception",
        caused_by: std::iter::once((inner.kind, inner.reason)).chain(inner.caused_by).collect(),
        ..parsing(format!("failed to build [{BUCKET_SORT}] after last required field arrived"))
    }
}

/// BucketSortPipelineAggregationBuilder.PARSER: `sort` (field sorts only,
/// the optional constructor argument), `from`, `size` and `gap_policy`
fn parse_bucket_sort(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    let (mut sorts, mut from, mut size, mut gap_policy) = (Vec::new(), 0usize, None, GapPolicy::Skip);
    let mut built = false;
    let mut queued: Vec<Queued> = Vec::new();
    // the setters
    let set = |q: Queued, from: &mut usize, size: &mut Option<usize>, gap_policy: &mut GapPolicy| -> Result<(), DslError> {
        match q {
            Queued::From(n) => {
                if n < 0 {
                    return Err(histogram::setter_failure(BUCKET_SORT, "from", format!("[from] must be a non-negative integer: [{n}]")));
                }
                *from = n as usize;
            }
            Queued::Size(n) => {
                if n <= 0 {
                    return Err(histogram::setter_failure(BUCKET_SORT, "size", format!("[size] must be a positive integer: [{n}]")));
                }
                *size = Some(n as usize);
            }
            Queued::GapPolicy(g) => *gap_policy = g,
        }
        Ok(())
    };
    for (field, v) in b {
        match field.as_str() {
            "sort" => {
                if !matches!(v, Value::Object(_) | Value::Array(_) | Value::String(_)) {
                    return Err(histogram::type_failure(BUCKET_SORT, field, v));
                }
                let text = v.to_string();
                let node = es_data::json::parse(text.as_bytes()).map_err(|e| iae(e.message))?;
                let parsed = crate::sort::parse_body(&node).map_err(|e| super::histogram::setter_failure(BUCKET_SORT, field, e.reason))?;
                sorts = Vec::with_capacity(parsed.len());
                for s in parsed {
                    match s {
                        crate::sort::SortSpec::Field(f) => sorts.push((f.field, f.order)),
                        _ => return Err(unsupported(format!("[{BUCKET_SORT}] a sort that is not a field sort is not supported yet"))),
                    }
                }
                // the builder, then the queued setters, last first
                built = true;
                while let Some(q) = queued.pop() {
                    set(q, &mut from, &mut size, &mut gap_policy).map_err(|e| {
                        // under the field failure of `sort`, whose arrival
                        // built it
                        let built = sort_build_failure(e);
                        super::field_failure(BUCKET_SORT, "sort", std::iter::once((built.kind, built.reason)).chain(built.caused_by).collect())
                    })?;
                }
                continue;
            }
            "from" | "size" | "gap_policy" => {}
            _ => return Err(unknown_field(BUCKET_SORT, field, &["sort", "from", "size", "gap_policy"])),
        }
        // the field's value, parsed as it arrives
        let q = match field.as_str() {
            "from" => Queued::From(int_value(BUCKET_SORT, field, v)?),
            "size" => Queued::Size(int_value(BUCKET_SORT, field, v)?),
            _ => {
                let Value::String(s) = v else {
                    return Err(histogram::setter_failure(BUCKET_SORT, field, format!("Unsupported token [{}]", token_name(v))));
                };
                Queued::GapPolicy(
                    GapPolicy::parse(&s.to_lowercase()).map_err(|e| super::field_failure(BUCKET_SORT, field, vec![(e.kind, e.reason)]))?,
                )
            }
        };
        if built {
            set(q, &mut from, &mut size, &mut gap_policy)?;
        } else {
            queued.push(q);
        }
    }
    // built at the object's end without `sort`
    while let Some(q) = queued.pop() {
        set(q, &mut from, &mut size, &mut gap_policy).map_err(sort_build_failure)?;
    }
    let paths = sorts.iter().map(|(f, _)| f.clone()).collect();
    Ok(PipeSpec { name: name.to_string(), ty: BUCKET_SORT, paths, gap_policy, kind: PipeKind::BucketSort { sorts, from, size }, meta: None, format: None })
}

// ---------------------------------------------------------------------------
// AggregationPath
// ---------------------------------------------------------------------------

/// AggregationPath.PathElement
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PathElement {
    pub name: String,
    pub key: Option<String>,
    pub metric: Option<String>,
}

/// AggregationPath.parse: the `>`-separated elements (trimmed, empty ones
/// dropped), each `name[key]`, and the last one `name.metric` or
/// `name[key].metric` too.
pub(super) fn parse_path(path: &str) -> Result<Vec<PathElement>, String> {
    let elements: Vec<&str> = path.split('>').map(str::trim).filter(|e| !e.is_empty()).collect();
    let invalid = |element: &str| format!("Invalid path element [{element}] in path [{path}]");
    let mut out = Vec::with_capacity(elements.len());
    for (i, element) in elements.iter().enumerate() {
        let units: Vec<u16> = element.encode_utf16().collect();
        let text = |from: usize, to: usize| String::from_utf16_lossy(&units[from..to]);
        let last_of = |c: u16| units.iter().rposition(|&u| u == c);
        let len = units.len();
        let key_index = last_of(u16::from(b'['));
        if i == elements.len() - 1 {
            let metric_index = last_of(u16::from(b'.'));
            if let Some(k) = key_index {
                if k == 0 || k + 3 > len {
                    return Err(invalid(element));
                }
                let end = last_of(u16::from(b']'));
                let Some(end) = end.filter(|&e| e >= k) else { return Err(invalid(element)) };
                if metric_index.is_none() && end != len - 1 {
                    return Err(invalid(element));
                }
                // aggs and metrics can have `.` in the name: a metric only
                // after the brackets
                let metric = match metric_index {
                    Some(m) if m > end => Some(text(m + 1, len)),
                    _ => None,
                };
                out.push(PathElement { name: text(0, k), key: Some(text(k + 1, end)), metric });
                continue;
            }
            let Some(m) = metric_index else {
                out.push(PathElement { name: element.to_string(), key: None, metric: None });
                continue;
            };
            if m == 0 || m + 2 > len {
                return Err(invalid(element));
            }
            out.push(PathElement { name: text(0, m), key: None, metric: Some(text(m + 1, len)) });
        } else {
            if let Some(k) = key_index {
                if k == 0 || k + 3 > len || units[len - 1] != u16::from(b']') {
                    return Err(invalid(element));
                }
                out.push(PathElement { name: text(0, k), key: Some(text(k + 1, len - 1)), metric: None });
                continue;
            }
            out.push(PathElement { name: element.to_string(), key: None, metric: None });
        }
    }
    Ok(out)
}

/// AggregationPath.pathElementsAsStringList
fn as_string_list(elements: &[PathElement]) -> Vec<String> {
    let mut out = Vec::new();
    for e in elements {
        out.push(e.name.clone());
        out.extend(e.key.iter().cloned());
        out.extend(e.metric.iter().cloned());
    }
    out
}

/// AggregationPath.pathElementContainsBucketKey: a quoted key
fn contains_bucket_key(e: &PathElement) -> bool {
    e.key.as_ref().is_some_and(|k| k.starts_with('\'') && k.ends_with('\''))
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// AggregationBuilder.BucketCardinality
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cardinality {
    None,
    One,
    Many,
}

fn cardinality(kind: &AggKind) -> Cardinality {
    match kind {
        AggKind::Terms { .. }
        | AggKind::Histogram(_)
        | AggKind::DateHistogram(_)
        | AggKind::AutoDateHistogram(_)
        | AggKind::VariableWidthHistogram(_)
        | AggKind::GeoGrid(_)
        | AggKind::SignificantTerms(_)
        | AggKind::SignificantText(_)
        | AggKind::AdjacencyMatrix(_)
        | AggKind::RareTerms(_)
        | AggKind::TimeSeries(_) => Cardinality::Many,
        // CompositeAggregationBuilder: its buckets cannot be used by
        // pipelines
        AggKind::Filter(_)
        | AggKind::Global
        | AggKind::Missing(_)
        | AggKind::Nested(_)
        | AggKind::ReverseNested(_)
        | AggKind::Join(_)
        | AggKind::Sampler(_)
        | AggKind::Diversified(_)
        | AggKind::RandomSampler(_) => Cardinality::One,
        AggKind::Filters(_) | AggKind::Range(_) | AggKind::IpRange(_) | AggKind::GeoDistance(_) | AggKind::IpPrefix(_) => {
            Cardinality::Many
        }
        _ => Cardinality::None,
    }
}

/// The aggregation builder's class name
fn builder_class(kind: &AggKind) -> &'static str {
    match kind {
        AggKind::Min => "org.elasticsearch.search.aggregations.metrics.MinAggregationBuilder",
        AggKind::Max => "org.elasticsearch.search.aggregations.metrics.MaxAggregationBuilder",
        AggKind::Sum => "org.elasticsearch.search.aggregations.metrics.SumAggregationBuilder",
        AggKind::Avg => "org.elasticsearch.search.aggregations.metrics.AvgAggregationBuilder",
        AggKind::ValueCount => "org.elasticsearch.search.aggregations.metrics.ValueCountAggregationBuilder",
        AggKind::Stats => "org.elasticsearch.search.aggregations.metrics.StatsAggregationBuilder",
        AggKind::ExtendedStats { .. } => "org.elasticsearch.search.aggregations.metrics.ExtendedStatsAggregationBuilder",
        AggKind::WeightedAvg(_) => "org.elasticsearch.search.aggregations.metrics.WeightedAvgAggregationBuilder",
        AggKind::MatrixStats(_) => "org.elasticsearch.aggregations.metric.MatrixStatsAggregationBuilder",
        AggKind::ScriptedMetric(_) => "org.elasticsearch.search.aggregations.metrics.ScriptedMetricAggregationBuilder",
        AggKind::Cardinality(_) => "org.elasticsearch.search.aggregations.metrics.CardinalityAggregationBuilder",
        AggKind::RoaringBitmap(_) => "org.elasticsearch.index.query.bitmapterms.RoaringBitmapAggregationBuilder",
        AggKind::Percentiles(p) => match p.name() {
            super::percentiles::PERCENTILES => "org.elasticsearch.search.aggregations.metrics.PercentilesAggregationBuilder",
            super::percentiles::RANKS => "org.elasticsearch.search.aggregations.metrics.PercentileRanksAggregationBuilder",
            _ => "org.elasticsearch.search.aggregations.metrics.MedianAbsoluteDeviationAggregationBuilder",
        },
        AggKind::GeoBounds { .. } => "org.elasticsearch.search.aggregations.metrics.GeoBoundsAggregationBuilder",
        AggKind::GeoCentroid => "org.elasticsearch.search.aggregations.metrics.GeoCentroidAggregationBuilder",
        AggKind::Composite(_) => "org.elasticsearch.search.aggregations.bucket.composite.CompositeAggregationBuilder",
        AggKind::Terms { .. } => "org.elasticsearch.search.aggregations.bucket.terms.TermsAggregationBuilder",
        AggKind::Histogram(_) => "org.elasticsearch.search.aggregations.bucket.histogram.HistogramAggregationBuilder",
        AggKind::DateHistogram(_) => "org.elasticsearch.search.aggregations.bucket.histogram.DateHistogramAggregationBuilder",
        AggKind::AutoDateHistogram(_) => "org.elasticsearch.aggregations.bucket.histogram.AutoDateHistogramAggregationBuilder",
        AggKind::VariableWidthHistogram(_) => {
            "org.elasticsearch.search.aggregations.bucket.histogram.VariableWidthHistogramAggregationBuilder"
        }
        AggKind::RandomSampler(_) => "org.elasticsearch.search.aggregations.bucket.sampler.random.RandomSamplerAggregationBuilder",
        AggKind::TimeSeries(_) => "org.elasticsearch.aggregations.bucket.timeseries.TimeSeriesAggregationBuilder",
        AggKind::GeoGrid(_) => "org.elasticsearch.search.aggregations.bucket.geogrid.GeoGridAggregationBuilder",
        AggKind::Filter(_) => "org.elasticsearch.search.aggregations.bucket.filter.FilterAggregationBuilder",
        AggKind::Filters(_) => "org.elasticsearch.search.aggregations.bucket.filter.FiltersAggregationBuilder",
        AggKind::Global => "org.elasticsearch.search.aggregations.bucket.global.GlobalAggregationBuilder",
        AggKind::Missing(_) => "org.elasticsearch.search.aggregations.bucket.missing.MissingAggregationBuilder",
        AggKind::Range(r) if r.date => "org.elasticsearch.search.aggregations.bucket.range.DateRangeAggregationBuilder",
        AggKind::Range(_) => "org.elasticsearch.search.aggregations.bucket.range.RangeAggregationBuilder",
        AggKind::IpRange(_) => "org.elasticsearch.search.aggregations.bucket.range.IpRangeAggregationBuilder",
        AggKind::GeoDistance(_) => "org.elasticsearch.search.aggregations.bucket.range.GeoDistanceAggregationBuilder",
        AggKind::IpPrefix(_) => "org.elasticsearch.search.aggregations.bucket.prefix.IpPrefixAggregationBuilder",
        AggKind::Nested(_) => "org.elasticsearch.search.aggregations.bucket.nested.NestedAggregationBuilder",
        AggKind::ReverseNested(_) => "org.elasticsearch.search.aggregations.bucket.nested.ReverseNestedAggregationBuilder",
        AggKind::Join(j) => j.builder_class(),
        AggKind::Sampler(_) => "org.elasticsearch.search.aggregations.bucket.sampler.SamplerAggregationBuilder",
        AggKind::Diversified(_) => "org.elasticsearch.search.aggregations.bucket.sampler.DiversifiedAggregationBuilder",
        AggKind::SignificantTerms(_) => "org.elasticsearch.search.aggregations.bucket.terms.SignificantTermsAggregationBuilder",
        AggKind::SignificantText(_) => "org.elasticsearch.search.aggregations.bucket.terms.SignificantTextAggregationBuilder",
        AggKind::TopHits(_) => "org.elasticsearch.search.aggregations.metrics.TopHitsAggregationBuilder",
        AggKind::AdjacencyMatrix(_) => "org.elasticsearch.aggregations.bucket.adjacency.AdjacencyMatrixAggregationBuilder",
        AggKind::RareTerms(_) => "org.elasticsearch.search.aggregations.bucket.terms.RareTermsAggregationBuilder",
    }
}

/// PipelineAggregationBuilder.ValidationContext: the tree's root, or
/// inside an aggregation.
#[derive(Clone, Copy)]
enum Context<'a> {
    Root,
    Inside(&'a AggSpec),
}

impl Context<'_> {
    fn validate_has_parent(self, ty: &str, name: &str, errors: &mut Vec<String>) {
        if let Context::Root = self {
            errors.push(format!("{ty} aggregation [{name}] must be declared inside of another aggregation"));
        }
    }

    /// validateParentAggSequentiallyOrdered, or WithoutSkips
    fn validate_parent_ordered(self, ty: &str, name: &str, without_gaps: bool, errors: &mut Vec<String>) {
        let min_doc_count = match self {
            Context::Root => {
                errors.push(format!(
                    "{ty} aggregation [{name}] must have a histogram, date_histogram or auto_date_histogram as parent but doesn't have a parent"
                ));
                return;
            }
            Context::Inside(parent) => match &parent.kind {
                AggKind::Histogram(h) => h.min_doc_count,
                AggKind::DateHistogram(d) => d.min_doc_count,
                // no min_doc_count: its buckets have no gaps
                AggKind::AutoDateHistogram(_) => 0,
                _ => {
                    errors.push(format!("{ty} aggregation [{name}] must have a histogram, date_histogram or auto_date_histogram as parent"));
                    return;
                }
            },
        };
        if without_gaps && min_doc_count != 0 {
            errors.push(format!("parent histogram of {ty} aggregation [{name}] must have min_doc_count of 0"));
        }
    }
}

/// AggregatorFactories.Builder.validate: the top level's pipelines, then
/// every aggregation's, depth first. Each message as the validation
/// exception lists it.
pub(super) fn validation_errors(aggs: &[AggSpec], pipes: &[PipeSpec]) -> Vec<String> {
    let mut errors = Vec::new();
    validate_pipelines(Context::Root, aggs, pipes, &mut errors);
    validate_children(aggs, &mut errors);
    errors
}

fn validate_children(aggs: &[AggSpec], errors: &mut Vec<String>) {
    for agg in aggs {
        validate_pipelines(Context::Inside(agg), &agg.subs, &agg.pipes, errors);
        validate_children(&agg.subs, errors);
    }
}

fn validate_pipelines(ctx: Context, siblings: &[AggSpec], pipes: &[PipeSpec], errors: &mut Vec<String>) {
    let ordered = match resolve_order(pipes, siblings) {
        Ok(o) => o,
        Err(e) => {
            errors.push(e);
            return;
        }
    };
    for i in ordered {
        validate(&pipes[i], ctx, siblings, errors);
    }
}

/// Each builder's validate
fn validate(p: &PipeSpec, ctx: Context, siblings: &[AggSpec], errors: &mut Vec<String>) {
    let name = &p.name;
    if p.is_bucket_metric() {
        // BucketMetricsPipelineAggregationBuilder.validate
        if p.paths.len() != 1 {
            errors.push(format!("{BUCKETS_PATH} must contain a single entry for aggregation [{name}]"));
            return;
        }
        let Ok(path) = parse_path(&p.paths[0]) else { return };
        let mut pos = 0;
        let mut current = &path[pos];
        pos += 1;
        let mut agg = siblings.iter().find(|s| s.name == current.name);
        if agg.is_none() {
            errors.push(format!("{BUCKETS_PATH} aggregation does not exist for aggregation [{name}]: {}", p.paths[0]));
            return;
        }
        // through single-bucket aggregations with sub-aggregations, and
        // multi-bucket ones by a bucket key
        while let Some(a) = agg {
            let through = match cardinality(&a.kind) {
                Cardinality::Many => contains_bucket_key(current),
                Cardinality::One => !a.subs.is_empty(),
                Cardinality::None => false,
            };
            if !(pos < path.len() && through) {
                break;
            }
            current = &path[pos];
            pos += 1;
            agg = a.subs.iter().find(|s| s.name == current.name);
        }
        let Some(agg) = agg else {
            errors.push(format!(
                "{BUCKETS_PATH} aggregation does not exist for aggregation [{name}]: [{}]",
                as_string_list(&path[..pos]).join(", ")
            ));
            return;
        };
        if cardinality(&agg.kind) != Cardinality::Many {
            errors.push(format!(
                "Unable to find unqualified multi-bucket aggregation in {BUCKETS_PATH}. Path must include a multi-bucket aggregation for aggregation [{name}] found :{} for buckets path: {}",
                builder_class(&agg.kind),
                p.paths[0]
            ));
        }
        if let PipeKind::ExtendedStats { sigma } = p.kind {
            if sigma < 0.0 {
                errors.push("sigma must be a non-negative double".to_string());
            }
        }
        return;
    }
    match &p.kind {
        PipeKind::Derivative { .. } => {
            if p.paths.len() != 1 {
                errors.push(format!("{BUCKETS_PATH} must contain a single entry for aggregation [{name}]"));
            }
            ctx.validate_parent_ordered(DERIVATIVE, name, true, errors);
        }
        PipeKind::CumulativeSum => {
            if p.paths.len() != 1 {
                errors.push(format!("{BUCKETS_PATH} must contain a single entry for aggregation [{name}]"));
            }
            ctx.validate_parent_ordered(CUMULATIVE_SUM, name, true, errors);
        }
        PipeKind::SerialDiff { .. } => ctx.validate_parent_ordered(SERIAL_DIFF, name, false, errors),
        PipeKind::BucketSort { sorts, from, size } => {
            ctx.validate_has_parent(BUCKET_SORT, name, errors);
            if sorts.is_empty() && size.is_none() && *from == 0 {
                errors.push(format!("[{name}] is configured to perform nothing. Please set either of [sort, size, from] to use {BUCKET_SORT}"));
            }
        }
        PipeKind::BucketScript { .. } | PipeKind::BucketSelector { .. } => ctx.validate_has_parent(p.ty, name, errors),
        PipeKind::MovingFn { window, .. } => {
            if *window <= 0 {
                errors.push("[window] must be a positive, non-zero integer.".to_string());
            }
            ctx.validate_parent_ordered(super::moving_fn::MOVING_FN, name, true, errors);
        }
        _ => unreachable!("a bucket metric"),
    }
}

/// resolvePipelineAggregatorOrder: the pipelines in an order where each
/// follows the pipelines its paths start with, every path checked
/// against the aggregations it names.
fn resolve_order(pipes: &[PipeSpec], aggs: &[AggSpec]) -> Result<Vec<usize>, String> {
    let mut ordered = Vec::with_capacity(pipes.len());
    let mut unmarked: Vec<usize> = (0..pipes.len()).collect();
    let mut temporary = HashSet::new();
    while let Some(&first) = unmarked.first() {
        visit(first, pipes, aggs, &mut ordered, &mut unmarked, &mut temporary)?;
    }
    Ok(ordered)
}

fn visit(
    i: usize,
    pipes: &[PipeSpec],
    aggs: &[AggSpec],
    ordered: &mut Vec<usize>,
    unmarked: &mut Vec<usize>,
    temporary: &mut HashSet<usize>,
) -> Result<(), String> {
    if temporary.contains(&i) {
        return Err(format!("Cyclical dependency found with pipeline aggregator [{}]", pipes[i].name));
    }
    if !unmarked.contains(&i) {
        return Ok(());
    }
    temporary.insert(i);
    for path in &pipes[i].paths {
        let elements = parse_path(path)?;
        let Some(first) = elements.first() else {
            return Err(format!("No aggregation found for path [{path}]"));
        };
        if path == "_count" || path == "_key" {
            continue;
        }
        // (the maps keep the last of a name)
        if let Some(mut agg) = aggs.iter().rev().find(|a| a.name == first.name) {
            for (j, element) in elements.iter().enumerate().skip(1) {
                let last = j == elements.len() - 1;
                if last && (element.name.eq_ignore_ascii_case("_key") || element.name == "_count") {
                    break;
                }
                // the non-pipeline sub-aggregations, then the last
                // element among the pipeline ones
                let mut found = false;
                if let Some(sub) = agg.subs.iter().find(|s| s.name == element.name) {
                    agg = sub;
                    found = true;
                }
                if !found && last && agg.pipes.iter().any(|p| p.name == element.name) {
                    found = true;
                }
                if !found {
                    return Err(format!("No aggregation [{}] found for path [{path}]", element.name));
                }
            }
            continue;
        }
        match pipes.iter().rposition(|p| p.name == first.name) {
            Some(j) => visit(j, pipes, aggs, ordered, unmarked, temporary)?,
            None => return Err(format!("No aggregation found for path [{path}]")),
        }
    }
    unmarked.retain(|&u| u != i);
    temporary.remove(&i);
    ordered.push(i);
    Ok(())
}

// ---------------------------------------------------------------------------
// The final reduce
// ---------------------------------------------------------------------------

/// Whether the request has a pipeline aggregation anywhere
pub(super) fn any(aggs: &[AggSpec], pipes: &[PipeSpec]) -> bool {
    !pipes.is_empty() || aggs.iter().any(|a| any(&a.subs, &a.pipes))
}

/// InternalAggregations.maybeExecuteFinalReduce: each aggregation's
/// pipelines, then the top level's (all sibling pipelines), each result
/// added after the aggregations.
pub(super) fn reduce_top(aggs: &mut Vec<Reduced>, specs: &[AggSpec], pipes: &[PipeSpec]) -> Result<(), DslError> {
    // AggregationReduceContext.ForFinal: the pipeline tree, built first
    check_formats(specs, pipes)?;
    for agg in aggs.iter_mut() {
        if let Some(spec) = specs.iter().find(|s| s.name == agg.name) {
            reduce_pipelines(agg, spec)?;
        }
    }
    for i in resolve_order(pipes, specs).map_err(iae)? {
        let result = bucket_metric(&pipes[i], aggs)?;
        aggs.push(with_meta(result, &pipes[i]));
    }
    Ok(())
}

/// PipelineAggregationBuilder.create of every pipeline (buildPipelineTree):
/// each formatter, the first bad pattern's failure
fn check_formats(specs: &[AggSpec], pipes: &[PipeSpec]) -> Result<(), DslError> {
    for spec in specs {
        check_formats(&spec.subs, &spec.pipes)?;
    }
    for p in pipes {
        output_format(p)?;
    }
    Ok(())
}

/// The pipeline's formatter(): DocValueFormat.Decimal of its `format`
/// (its constructor's IllegalArgumentException), else RAW
pub(super) fn output_format(p: &PipeSpec) -> Result<Option<&'static DecimalFormat>, DslError> {
    match p.format.as_deref() {
        None => Ok(None),
        Some(pattern) => match super::decimal_format(pattern)? {
            super::Format::Decimal(f) => Ok(Some(f)),
            _ => unreachable!("a decimal format"),
        },
    }
}

/// InternalAggregation.reducePipelines (InternalMultiBucketAggregation's:
/// first the pipelines of the aggregations in its buckets)
fn reduce_pipelines(agg: &mut Reduced, spec: &AggSpec) -> Result<(), DslError> {
    if !spec.subs.is_empty() {
        let mut lists: Vec<&mut Vec<Reduced>> = match &mut agg.body {
            Body::Multi(m) => m.buckets.iter_mut().map(|b| &mut b.aggs).collect(),
            // InternalSingleBucketAggregation.reducePipelines
            Body::Single(s) => vec![&mut s.aggs],
            Body::Leaf { .. } => Vec::new(),
        };
        for aggs in lists.iter_mut() {
            for sub in aggs.iter_mut() {
                if let Some(sub_spec) = spec.subs.iter().find(|s| s.name == sub.name) {
                    reduce_pipelines(sub, sub_spec)?;
                }
            }
        }
    }
    for i in resolve_order(&spec.pipes, &spec.subs).map_err(iae)? {
        apply(&spec.pipes[i], agg)?;
    }
    Ok(())
}

/// A pipeline's result carries the pipeline's metadata
fn with_meta(mut result: Reduced, p: &PipeSpec) -> Reduced {
    result.meta = p.meta.clone();
    result
}

/// PipelineAggregator.reduce of one pipeline on its parent's result
fn apply(p: &PipeSpec, agg: &mut Reduced) -> Result<(), DslError> {
    let name = agg.name.clone();
    let class = agg.class();
    // SiblingPipelineAggregator.reduce through
    // InternalSingleBucketAggregation.copyWithRewritenBuckets
    if let (Body::Single(s), true) = (&mut agg.body, p.is_bucket_metric()) {
        let result = bucket_metric(p, &s.aggs)?;
        s.aggs.push(with_meta(result, p));
        return Ok(());
    }
    let Body::Multi(m) = &mut agg.body else {
        if p.is_bucket_metric() {
            // InternalAggregation.copyWithRewritenBuckets
            return Err(DslError {
                kind: "illegal_state_exception",
                ..parsing(format!("Aggregation [{name}] must be a bucket aggregation but was [{}]", agg.ty))
            });
        }
        return Err(iae(format!("Expected a multi bucket aggregation but got [{class}] for aggregation [{}]", p.name)));
    };
    if p.is_bucket_metric() {
        // SiblingPipelineAggregator.reduce: each bucket's aggregations
        // with the pipeline's result added
        for bucket in &mut m.buckets {
            let result = bucket_metric(p, &bucket.aggs)?;
            bucket.aggs.push(with_meta(result, p));
        }
        return Ok(());
    }
    let factory_key = |b: &Bucket| match b.key {
        BucketKey::Double(v) => v,
        BucketKey::Date(ms) => ms as f64,
        _ => f64::NAN,
    };
    if let PipeKind::BucketScript { .. } | PipeKind::BucketSelector { .. } = p.kind {
        return super::bucket_script::reduce(p, &name, class, &mut m.buckets, |r| with_meta(r, p));
    }
    if m.histogram.is_none() && !matches!(p.kind, PipeKind::BucketSort { .. }) {
        return Err(DslError {
            kind: "class_cast_exception",
            ..parsing(format!("class {class} cannot be cast to class org.elasticsearch.search.aggregations.bucket.histogram.HistogramFactory"))
        });
    }
    let format = output_format(p)?;
    match &p.kind {
        PipeKind::Derivative { units } => {
            let units = units.as_deref().map(x_axis_units).transpose()?;
            let path = path_list(&p.paths[0])?;
            let (mut last_key, mut last_value): (f64, Option<f64>) = (0.0, None);
            for bucket in &mut m.buckets {
                let this_key = factory_key(bucket);
                let this_value = resolve_bucket_value(&name, class, bucket, &path, p.gap_policy)?;
                if let (Some(last), Some(this)) = (last_value, this_value) {
                    let gradient = this - last;
                    let x_diff = units.map_or(-1.0, |u| (this_key - last_key) / u);
                    bucket.aggs.push(with_meta(derivative(&p.name, gradient, x_diff, format), p));
                }
                last_key = this_key;
                last_value = this_value;
            }
        }
        PipeKind::CumulativeSum => {
            let path = path_list(&p.paths[0])?;
            let mut sum = 0.0;
            for bucket in &mut m.buckets {
                let value = resolve_bucket_value(&name, class, bucket, &path, GapPolicy::InsertZeros)?;
                if let Some(v) = value.filter(|v| v.is_finite()) {
                    sum += v;
                }
                bucket.aggs.push(with_meta(simple_value(&p.name, sum, format), p));
            }
        }
        PipeKind::SerialDiff { lag } => {
            let lag = *lag;
            if lag >= m.buckets.len() {
                return Ok(());
            }
            let path = path_list(&p.paths[0])?;
            // an EvictingQueue of the last `lag` values
            let mut window: VecDeque<f64> = VecDeque::with_capacity(lag);
            for (counter, bucket) in m.buckets.iter_mut().enumerate() {
                let this = resolve_bucket_value(&name, class, bucket, &path, p.gap_policy)?.unwrap_or(f64::NAN);
                let lagged = if counter < lag { f64::NAN } else { window.front().copied().unwrap_or(f64::NAN) };
                if !this.is_nan() && !lagged.is_nan() {
                    bucket.aggs.push(with_meta(simple_value(&p.name, this - lagged, format), p));
                }
                if window.len() == lag {
                    window.pop_front();
                }
                window.push_back(this);
            }
        }
        PipeKind::BucketSort { sorts, from, size } => bucket_sort(&name, class, m, sorts, *from, *size, p.gap_policy)?,
        PipeKind::MovingFn { .. } => super::moving_fn::reduce(p, &name, class, &mut m.buckets, |r| with_meta(r, p))?,
        _ => unreachable!("a bucket metric"),
    }
    Ok(())
}

/// The derivative's x axis units: DateHistogramAggregationBuilder
/// .DATE_FIELD_UNITS' unit (its base duration), else a time value.
fn x_axis_units(units: &str) -> Result<f64, DslError> {
    let ms: i64 = match units {
        "year" | "1y" => 31_556_952_000,
        "quarter" | "1q" => 7_889_238_000,
        "month" | "1M" => 2_629_746_000,
        "week" | "1w" => 604_800_000,
        "day" | "1d" => 86_400_000,
        "hour" | "1h" => 3_600_000,
        "minute" | "1m" => 60_000,
        "second" | "1s" => 1_000,
        _ => {
            es_index::settings::parse_time_value(units, "DerivativePipelineAggregationBuilder.unit")
                .map_err(|e| DslError { exception: Some(Box::new(e)), ..parsing("") })?
        }
    };
    Ok(ms as f64)
}

/// AggregationPath.parse(path).getPathElementsAsStringList()
pub(super) fn path_list(path: &str) -> Result<Vec<String>, DslError> {
    parse_path(path).map(|e| as_string_list(&e)).map_err(iae)
}

/// BucketHelpers.resolveBucketValue: the value at `path` in a bucket of
/// the aggregation `name` under the gap policy (none when the path does
/// not lead to an aggregation; NaN for a skipped gap).
pub(super) fn resolve_bucket_value(name: &str, class: &'static str, bucket: &Bucket, path: &[String], gap: GapPolicy) -> Result<Option<f64>, DslError> {
    let value = match bucket_property(bucket, path) {
        Err(PathError::InvalidPath) => return Ok(None),
        Err(PathError::Failure(e)) => return Err(e),
        Ok(Property::Number(v) | Property::Single(v)) => v,
        Ok(Property::Multi(f)) => match f(path.last().map_or("", String::as_str)) {
            Ok(v) => v,
            Err(ValueError::NumberFormat) => return Err(format_resolution_error(name, class, path, None)),
            Err(ValueError::Other(e)) => return Err(e),
        },
        Ok(Property::Other(other)) => return Err(format_resolution_error(name, class, path, Some(other))),
    };
    // doc count never has missing values
    if path.len() == 1 && path[0] == "_count" {
        return Ok(Some(value));
    }
    Ok(Some(gap.process(bucket.doc_count, value)))
}

/// BucketHelpers.formatResolutionError: `other` is the class of what the
/// path reached (none: a multi-value metric)
fn format_resolution_error(name: &str, class: &'static str, path: &[String], other: Option<&'static str>) -> DslError {
    let (agg_name, reached) = match path.first() {
        None => (name, Some(class)),
        Some(first) => (first.as_str(), other),
    };
    match reached {
        None => iae(format!(
            "{BUCKETS_PATH} must reference either a number value or a single value numeric metric aggregation, but [{agg_name}] contains multiple values. Please specify which to use."
        )),
        Some(c) => iae(format!(
            "{BUCKETS_PATH} must reference either a number value or a single value numeric metric aggregation, got: [{c}] at aggregation [{agg_name}]"
        )),
    }
}

/// AggregationExecutionException.InvalidPath
fn invalid_path(reason: String) -> DslError {
    DslError { exception: Some(Box::new(EsException::new("invalid_path", reason, 400))), ..parsing("") }
}

/// BucketMetricsPipelineAggregator.doReduce over a level's aggregations:
/// the values its path reads from the buckets of the multi-bucket
/// aggregation it names, those that are not NaN collected.
fn bucket_metric(p: &PipeSpec, aggs: &[Reduced]) -> Result<Reduced, DslError> {
    let path_text = &p.paths[0];
    let parsed = parse_path(path_text).map_err(iae)?;
    let mut values: Vec<(String, f64)> = Vec::new();
    for agg in aggs.iter().filter(|a| a.name == parsed[0].name) {
        let mut at = 0;
        let mut current = Some(agg);
        while at < parsed.len() - 1 {
            let Some(c) = current else {
                return Err(invalid_path(format!(
                    "bucket_path [{path_text}] expected aggregation with name [{}] but was missing in search response",
                    parsed[at].name
                )));
            };
            if let Body::Single(s) = &c.body {
                at += 1;
                current = s.aggs.iter().find(|a| a.name == parsed[at].name);
                continue;
            }
            if !contains_bucket_key(&parsed[at]) {
                break;
            }
            let key = parsed[at].key.as_deref().expect("a key");
            let Body::Multi(m) = &c.body else {
                return Err(invalid_path(format!(
                    "bucket_path [{path_text}] indicates bucket_key [{key}] at position [{at}] but encountered on agg [{}] which is not a multi_bucket aggregation",
                    c.name
                )));
            };
            // getProperty(key): the bucket with that key as string
            let wanted = key.get(1..key.len().saturating_sub(1)).unwrap_or("");
            let Some(bucket) = m.buckets.iter().find(|b| key.len() >= 2 && b.key_text == wanted) else {
                return Err(DslError {
                    kind: "invalid_aggregation_path_exception",
                    ..parsing(format!("Cannot find an key [{key}] in [{}]", c.name))
                });
            };
            at += 1;
            current = bucket.aggs.iter().find(|a| a.name == parsed[at].name);
        }
        let Some(c) = current else {
            return Err(invalid_path("did not find multi-bucket aggregation for extraction.".into()));
        };
        let Body::Multi(m) = &c.body else {
            return Err(invalid_path(format!("did not find multi-bucket aggregation for extraction. Found [{}]", c.name)));
        };
        let sub = as_string_list(&parsed[at..]).split_off(1);
        for bucket in &m.buckets {
            if let Some(v) = resolve_bucket_value(&c.name, c.class(), bucket, &sub, p.gap_policy)? {
                if !v.is_nan() {
                    values.push((bucket.key_text.clone(), v));
                }
            }
        }
    }
    build_bucket_metric(p, &values)
}

/// The aggregators' collectBucketValue and buildAggregation
fn build_bucket_metric(p: &PipeSpec, values: &[(String, f64)]) -> Result<Reduced, DslError> {
    let name = &p.name;
    let format = output_format(p)?;
    Ok(match &p.kind {
        PipeKind::Avg => {
            let sum: f64 = values.iter().fold(0.0, |s, (_, v)| s + v);
            simple_value(name, if values.is_empty() { f64::NAN } else { sum / values.len() as f64 }, format)
        }
        PipeKind::Sum => simple_value(name, values.iter().fold(0.0, |s, (_, v)| s + v), format),
        PipeKind::Max | PipeKind::Min => {
            let max = matches!(p.kind, PipeKind::Max);
            let mut best = if max { f64::NEG_INFINITY } else { f64::INFINITY };
            let mut keys: Vec<String> = Vec::new();
            for (key, v) in values {
                if (max && *v > best) || (!max && *v < best) {
                    keys.clear();
                    keys.push(key.clone());
                    best = *v;
                } else if v.to_bits() == best.to_bits() {
                    // Double.equals
                    keys.push(key.clone());
                }
            }
            bucket_metric_value(name, best, keys, format)
        }
        PipeKind::Stats | PipeKind::ExtendedStats { .. } => {
            let (mut count, mut sum, mut min, mut max, mut squares) = (0u64, 0.0, f64::INFINITY, f64::NEG_INFINITY, 0.0);
            for (_, v) in values {
                sum += v;
                min = super::java_min(min, *v);
                max = super::java_max(max, *v);
                count += 1;
                squares += v * v;
            }
            if let PipeKind::ExtendedStats { sigma } = p.kind {
                // InternalExtendedStats.doXContentBody
                let json = extended_stats(count, min, max, sum, squares, sigma, &|x: f64| Ok(format.map(|f| as_string(f, x))))?;
                let prop = Prop::Multi(super::extended_stats_value_of(count, min, max, sum, squares, sigma));
                return Ok(Reduced::leaf(name, EXTENDED_STATS_BUCKET, "InternalExtendedStatsBucket", json, prop));
            }
            // InternalStats.doXContentBody
            let json = if count == 0 {
                r#"{"count":0,"min":null,"max":null,"avg":null,"sum":0.0}"#.to_string()
            } else {
                let avg = sum / count as f64;
                let mut json = format!(
                    r#"{{"count":{count},"min":{},"max":{},"avg":{},"sum":{}"#,
                    json_double(min),
                    json_double(max),
                    json_double(avg),
                    json_double(sum)
                );
                if let Some(f) = format {
                    json.push_str(&format!(
                        r#","min_as_string":{},"max_as_string":{},"avg_as_string":{},"sum_as_string":{}"#,
                        as_string(f, min),
                        as_string(f, max),
                        as_string(f, avg),
                        as_string(f, sum)
                    ));
                }
                json.push('}');
                json
            };
            Reduced::leaf(name, STATS_BUCKET, "InternalStatsBucket", json, Prop::Multi(stats_value_of(count, min, max, sum)))
        }
        PipeKind::Percentiles { percents, keyed } => {
            let mut data: Vec<f64> = values.iter().map(|(_, v)| *v).collect();
            data.sort_by(|a, b| java_double_compare(*a, *b));
            let computed: Vec<f64> = percents
                .iter()
                .map(|p| {
                    if data.is_empty() {
                        f64::NAN
                    } else {
                        // Math.round
                        let index = ((p / 100.0) * (data.len() - 1) as f64 + 0.5).floor() as usize;
                        data[index]
                    }
                })
                .collect();
            percentiles_bucket(name, percents, &computed, *keyed, format)
        }
        _ => unreachable!("a bucket metric"),
    })
}

/// DocValueFormat.Decimal.format(double), as a JSON string
fn as_string(f: &DecimalFormat, x: f64) -> String {
    string(&f.format_double(x))
}

/// InternalSimpleValue: a finite value in the format too
pub(super) fn simple_value(name: &str, value: f64, format: Option<&DecimalFormat>) -> Reduced {
    let json = match format.filter(|_| value.is_finite()) {
        Some(f) => format!(r#"{{"value":{},"value_as_string":{}}}"#, java_double(value), as_string(f, value)),
        None => format!(r#"{{"value":{}}}"#, finite_or_null(value)),
    };
    Reduced::leaf(name, "simple_value", "InternalSimpleValue", json, Prop::Single(value))
}

fn finite_or_null(v: f64) -> String {
    if v.is_finite() {
        java_double(v)
    } else {
        "null".to_string()
    }
}

/// InternalBucketMetricValue: the value (null when infinite; when not, in
/// the format too) and the keys of the buckets holding it
fn bucket_metric_value(name: &str, value: f64, keys: Vec<String>, format: Option<&DecimalFormat>) -> Reduced {
    let mut shown = if value.is_infinite() { "null".to_string() } else { json_double(value) };
    if let Some(f) = format.filter(|_| !value.is_infinite()) {
        shown.push_str(&format!(r#","value_as_string":{}"#, as_string(f, value)));
    }
    let keys_json: Vec<String> = keys.iter().map(|k| string(k)).collect();
    let json = format!(r#"{{"value":{shown},"keys":[{}]}}"#, keys_json.join(","));
    Reduced::leaf(name, "bucket_metric_value", "InternalBucketMetricValue", json, Prop::BucketMetric(value))
}

/// Derivative: an InternalSimpleValue with its value normalized by the
/// x axis' units when the factor is positive
fn derivative(name: &str, value: f64, factor: f64, format: Option<&DecimalFormat>) -> Reduced {
    let normalized = if factor > 0.0 { value / factor } else { value };
    let mut json = format!(r#"{{"value":{}"#, finite_or_null(value));
    if let Some(f) = format.filter(|_| value.is_finite()) {
        json.push_str(&format!(r#","value_as_string":{}"#, as_string(f, value)));
    }
    if factor > 0.0 {
        json.push_str(&format!(r#","normalized_value":{}"#, finite_or_null(normalized)));
        if let Some(f) = format.filter(|_| normalized.is_finite()) {
            json.push_str(&format!(r#","normalized_value_as_string":{}"#, as_string(f, normalized)));
        }
    }
    json.push('}');
    Reduced::leaf(name, DERIVATIVE, "Derivative", json, Prop::Derivative { value, normalized })
}

/// InternalPercentilesBucket: the values keyed by their percent (a
/// HashMap: the last of equal percents), rendered keyed or as a list
fn percentiles_bucket(name: &str, percents: &[f64], computed: &[f64], keyed: bool, format: Option<&DecimalFormat>) -> Reduced {
    // (Double keys: equal by their bits)
    let lookup = |p: f64| -> Option<f64> { percents.iter().zip(computed).rev().find(|(q, _)| q.to_bits() == p.to_bits()).map(|(_, v)| *v) };
    let mut parts = Vec::with_capacity(percents.len());
    for &p in percents {
        let value = lookup(p).expect("a computed percent");
        // percentileAsString of a finite value
        let text = format.filter(|_| value.is_finite()).map(|f| format!(r#",{}:{}"#, string(&format!("{}_as_string", java_double(p))), as_string(f, value)));
        let text = text.unwrap_or_default();
        if keyed {
            parts.push(format!("{}:{}{text}", string(&java_double(p)), finite_or_null(value)));
        } else {
            parts.push(format!(r#"{{"key":{},"value":{}{text}}}"#, java_double(p), finite_or_null(value)));
        }
    }
    let json = if keyed { format!(r#"{{"values":{{{}}}}}"#, parts.join(",")) } else { format!(r#"{{"values":[{}]}}"#, parts.join(",")) };
    // value(String): percentile(Double.parseDouble(name)), the only
    // percent under the aggregation's own name
    let (own, percents, computed) = (name.to_string(), percents.to_vec(), computed.to_vec());
    let value_of: super::reduced::ValueOf = Arc::new(move |asked: &str| {
        let p = if percents.len() == 1 && asked == own {
            percents[0]
        } else {
            java_parse_double(asked).map_err(|_| ValueError::NumberFormat)?
        };
        match percents.iter().zip(&computed).rev().find(|(q, _)| q.to_bits() == p.to_bits()) {
            Some((_, v)) => Ok(*v),
            None => {
                let available: Vec<String> = percents.iter().map(|q| java_double(*q)).collect();
                Err(ValueError::Other(iae(format!(
                    "Percent requested [{}] was not one of the computed percentiles.  Available keys are: [{}]",
                    java_double(p),
                    available.join(", ")
                ))))
            }
        }
    });
    Reduced::leaf(name, PERCENTILES_BUCKET, "InternalPercentilesBucket", json, Prop::Multi(value_of))
}

/// A bucket's value for one bucket_sort sort: its key, or a number
#[derive(Clone)]
enum SortValue {
    Key(BucketKey),
    Number(f64),
}

/// BucketSortPipelineAggregator.reduce: the buckets with a value for some
/// sort, stably sorted (a missing value last), then `from` and `size`.
fn bucket_sort(
    name: &str,
    class: &'static str,
    m: &mut super::reduced::Multi,
    sorts: &[(String, Order)],
    from: usize,
    size: Option<usize>,
    gap: GapPolicy,
) -> Result<(), DslError> {
    let count = m.buckets.len();
    let size = size.unwrap_or(count);
    if from >= count {
        m.buckets.clear();
        return Ok(());
    }
    if sorts.is_empty() {
        let end = from.saturating_add(size).min(count);
        m.buckets = m.buckets.drain(from..end).collect();
        return Ok(());
    }
    // ComparableBucket: each sort's value (absent when skipped)
    let mut ordered: Vec<(Vec<Option<Option<SortValue>>>, Bucket)> = Vec::with_capacity(count);
    for bucket in std::mem::take(&mut m.buckets) {
        let mut resolved = Vec::with_capacity(sorts.len());
        for (field, _) in sorts {
            if field == "_key" {
                resolved.push(Some(Some(SortValue::Key(bucket.key.clone()))));
                continue;
            }
            let value = resolve_bucket_value(name, class, &bucket, &path_list(field)?, gap)?;
            if gap.is_skippable() && value.is_none_or(f64::is_nan) {
                resolved.push(None);
                continue;
            }
            resolved.push(Some(value.map(SortValue::Number)));
        }
        if resolved.iter().any(Option::is_some) {
            ordered.push((resolved, bucket));
        }
    }
    ordered.sort_by(|(a, _), (b, _)| {
        for (i, (_, order)) in sorts.iter().enumerate() {
            let (this, that) = (a[i].clone().flatten(), b[i].clone().flatten());
            let c = match (this, that) {
                (None, None) => continue,
                (None, Some(_)) => return Ordering::Greater,
                (Some(_), None) => return Ordering::Less,
                (Some(x), Some(y)) => {
                    let c = match (x, y) {
                        (SortValue::Number(x), SortValue::Number(y)) => java_double_compare(x, y),
                        (SortValue::Key(x), SortValue::Key(y)) => x.compare(&y),
                        _ => Ordering::Equal,
                    };
                    if *order == Order::Desc {
                        c.reverse()
                    } else {
                        c
                    }
                }
            };
            if c != Ordering::Equal {
                return c;
            }
        }
        Ordering::Equal
    });
    let limit = from.saturating_add(size).min(ordered.len());
    m.buckets = ordered.into_iter().take(limit).skip(from).map(|(_, b)| b).collect();
    Ok(())
}

/// A failure of the final reduce
pub(super) fn reduce_failure(e: DslError) -> DslError {
    composite::reduce_failure(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf_json(r: &Reduced) -> &str {
        match &r.body {
            Body::Leaf { json, .. } => json,
            _ => panic!("a leaf"),
        }
    }

    fn spec(ty: &str, body: &str) -> PipeSpec {
        let b: Map<String, Value> = serde_json::from_str(body).unwrap();
        parse("p", ty, &b).unwrap()
    }

    #[test]
    fn formats_print_pipeline_values() {
        let f = Some(es_data::java_text::interned("0.00").unwrap());
        assert_eq!(leaf_json(&simple_value("v", 1.5, f)), r#"{"value":1.5,"value_as_string":"1.50"}"#);
        // no string for a value that is not finite
        assert_eq!(leaf_json(&simple_value("v", f64::NAN, f)), r#"{"value":null}"#);
        assert_eq!(
            leaf_json(&bucket_metric_value("v", 2.0, vec!["k".into()], f)),
            r#"{"value":2.0,"value_as_string":"2.00","keys":["k"]}"#
        );
        assert_eq!(
            leaf_json(&derivative("v", 3.0, 2.0, f)),
            r#"{"value":3.0,"value_as_string":"3.00","normalized_value":1.5,"normalized_value_as_string":"1.50"}"#
        );
        assert_eq!(
            leaf_json(&percentiles_bucket("v", &[50.0], &[4.0], true, f)),
            r#"{"values":{"50.0":4.0,"50.0_as_string":"4.00"}}"#
        );
        assert_eq!(
            leaf_json(&percentiles_bucket("v", &[50.0], &[4.0], false, f)),
            r#"{"values":[{"key":50.0,"value":4.0,"50.0_as_string":"4.00"}]}"#
        );
        // the builders keep the pattern; the reduce builds the formatter
        let p = spec(STATS_BUCKET, r#"{"buckets_path":"a>b","format":"0.0"}"#);
        assert_eq!(p.format.as_deref(), Some("0.0"));
        let json = build_bucket_metric(&p, &[("x".into(), 1.0), ("y".into(), 2.0)]).unwrap();
        assert_eq!(
            leaf_json(&json),
            r#"{"count":2,"min":1.0,"max":2.0,"avg":1.5,"sum":3.0,"min_as_string":"1.0","max_as_string":"2.0","avg_as_string":"1.5","sum_as_string":"3.0"}"#
        );
        let bad = spec(SUM_BUCKET, r#"{"buckets_path":"a>b","format":"0.0.0"}"#);
        let e = build_bucket_metric(&bad, &[]).err().unwrap();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", r#"Multiple decimal separators in pattern "0.0.0""#));
        assert_eq!(check_formats(&[], &[bad]).err().unwrap().kind, "illegal_argument_exception");
        for ty in [DERIVATIVE, SERIAL_DIFF, CUMULATIVE_SUM] {
            assert_eq!(spec(ty, r##"{"buckets_path":"a","format":"#"}"##).format.as_deref(), Some("#"));
        }
    }

    fn el(name: &str, key: Option<&str>, metric: Option<&str>) -> PathElement {
        PathElement { name: name.into(), key: key.map(Into::into), metric: metric.map(Into::into) }
    }

    #[test]
    fn parses_aggregation_paths() {
        assert_eq!(parse_path("a>b.c").unwrap(), vec![el("a", None, None), el("b", None, Some("c"))]);
        assert_eq!(parse_path(" a > b[99.9]").unwrap(), vec![el("a", None, None), el("b", Some("99.9"), None)]);
        assert_eq!(parse_path("a['k']>b").unwrap(), vec![el("a", Some("'k'"), None), el("b", None, None)]);
        assert_eq!(parse_path("@time.stamp>v").unwrap(), vec![el("@time.stamp", None, None), el("v", None, None)]);
        assert_eq!(parse_path("b[k].m").unwrap(), vec![el("b", Some("k"), Some("m"))]);
        assert_eq!(parse_path("a.").unwrap_err(), "Invalid path element [a.] in path [a.]");
        assert_eq!(parse_path("[a]").unwrap_err(), "Invalid path element [[a]] in path [[a]]");
        assert_eq!(as_string_list(&parse_path("a>b[99.9]").unwrap()), vec!["a", "b", "99.9"]);
        assert!(contains_bucket_key(&el("a", Some("'k'"), None)));
        assert!(!contains_bucket_key(&el("a", Some("k"), None)));
    }

    #[test]
    fn gap_policies_process_values() {
        assert_eq!(GapPolicy::InsertZeros.process(0, 5.0), 0.0);
        assert_eq!(GapPolicy::InsertZeros.process(1, f64::NAN), 0.0);
        assert!(GapPolicy::Skip.process(0, 5.0).is_nan());
        assert_eq!(GapPolicy::Skip.process(1, 5.0), 5.0);
        assert_eq!(GapPolicy::KeepValues.process(0, 5.0), 5.0);
        assert!(GapPolicy::KeepValues.process(1, f64::INFINITY).is_nan());
        assert_eq!(GapPolicy::parse("x").unwrap_err().reason, "Invalid gap policy: [x], accepted values: [insert_zeros, skip, keep_values]");
    }

    #[test]
    fn parses_pipeline_bodies() {
        let body = |s: &str| serde_json::from_str::<Map<String, Value>>(s).unwrap();
        let p = parse("d", MAX_BUCKET, &body(r#"{"buckets_path":"h>v","gap_policy":"insert_zeros"}"#)).unwrap();
        assert_eq!((p.paths, p.gap_policy, p.kind), (vec!["h>v".to_string()], GapPolicy::InsertZeros, PipeKind::Max));
        let e = parse("d", AVG_BUCKET, &body(r#"{"gap_policy":"skip"}"#)).unwrap_err();
        assert_eq!(e.reason, "Missing required field [buckets_path] for aggregation [d]");
        let e = parse("d", AVG_BUCKET, &body(r#"{"buckets_path":"a","sigma":1}"#)).unwrap_err();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER [sigma] in [d]");
        let p = parse("d", PERCENTILES_BUCKET, &body(r#"{"buckets_path":"a","percents":[50],"keyed":false}"#)).unwrap();
        assert_eq!(p.kind, PipeKind::Percentiles { percents: vec![50.0], keyed: false });
        let e = parse("d", PERCENTILES_BUCKET, &body(r#"{"buckets_path":"a","percents":[101]}"#)).unwrap_err();
        assert_eq!(e.reason, "percents must only contain non-null doubles from 0.0-100.0 inclusive");
        let e = parse("d", DERIVATIVE, &body(r#"{"buckets_path":"a","lag":1}"#)).unwrap_err();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER in [d].");
        let e = parse("d", SERIAL_DIFF, &body(r#"{"buckets_path":"a","lag":0}"#)).unwrap_err();
        assert_eq!(e.reason, "Lag must be a positive, non-zero integer.  Value supplied was0 in [d]: [lag].");
        let e = parse("d", CUMULATIVE_SUM, &body(r#"{"bucket_path":"a"}"#)).unwrap_err();
        assert_eq!(e.reason, "[cumulative_sum] unknown field [bucket_path] did you mean [buckets_path]?");
        let p = parse("d", BUCKET_SORT, &body(r#"{"sort":[{"v":"desc"},"_key"],"size":2}"#)).unwrap();
        assert_eq!(p.paths, vec!["v", "_key"]);
        assert_eq!(p.kind, PipeKind::BucketSort { sorts: vec![("v".into(), Order::Desc), ("_key".into(), Order::Asc)], from: 0, size: Some(2) });
        // the setters queued until `sort` arrives, or the object ends
        let e = parse("d", BUCKET_SORT, &body(r#"{"size":0}"#)).unwrap_err();
        assert_eq!(e.reason, "failed to build [bucket_sort] after last required field arrived");
        assert_eq!(e.caused_by[0].1, "[bucket_sort] failed to parse field [size]");
        let e = parse("d", BUCKET_SORT, &body(r#"{"from":-1,"sort":["_key"]}"#)).unwrap_err();
        assert_eq!(e.reason, "[bucket_sort] failed to parse field [sort]");
        assert_eq!(e.caused_by[0].1, "failed to build [bucket_sort] after last required field arrived");
        let e = parse("d", BUCKET_SORT, &body(r#"{"sort":["_key"],"size":0}"#)).unwrap_err();
        assert_eq!(e.reason, "[bucket_sort] failed to parse field [size]");
        let e = parse("d", EXTENDED_STATS_BUCKET, &body(r#"{"buckets_path":"a","sigma":-1}"#)).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "sigma must be a non-negative double"));
    }
}
