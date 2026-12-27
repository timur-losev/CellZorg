// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/
//     MovFnPipelineAggregationBuilder.java (PARSER, the window check,
//     validate)
//     MovFnPipelineAggregator.java (reduce, clamp)
//     MovingFunctionScript.java (the moving-function context: params and
//     values, a double returned)
//   modules/aggregations/src/main/resources/org/elasticsearch/aggregations/
//     moving_function_whitelist.txt (the MovingFunctions methods)
//   server/src/main/java/org/elasticsearch/search/aggregations/pipeline/
//     MovingFunctions.java
//
// The moving_fn pipeline: for each bucket of a histogram or date_histogram
// whose value at buckets_path is not a gap, a Painless script computes a
// double from the window of values before it (`window` values, moved by
// `shift`), usually through the MovingFunctions methods. The script's
// params map is one map for all the buckets, as the aggregator's is. A
// `format` (DocValueFormat.Decimal) prints the values as strings too.
//
// JVM artifact not carried over: DoubleStream; its sum's compensated
// summation (Collectors.sumWithCompensation, computeFinalSum) is kept, as
// it decides the result's bits.

use serde_json::{Map, Value};

use painless::{Cause, Prim, Sig, Ty, Value as PValue};

use super::pipeline::{resolve_bucket_value, simple_value, GapPolicy, PipeKind, PipeSpec, BUCKETS_PATH};
use super::reduced::{Bucket, Reduced};
use super::{histogram, int_value, parsing, token_name};
use crate::dsl::DslError;
use crate::script::Script;

pub const MOVING_FN: &str = "moving_fn";

/// MovingFunctions' methods as the whitelist declares them, in the order
/// of the context's bindings
const METHODS: [(&str, &[&str]); 9] = [
    ("max", &["double[]"]),
    ("min", &["double[]"]),
    ("sum", &["double[]"]),
    ("stdDev", &["double[]", "double"]),
    ("unweightedAvg", &["double[]"]),
    ("linearWeightedAvg", &["double[]"]),
    ("ewma", &["double[]", "double"]),
    ("holt", &["double[]", "double", "double"]),
    ("holtWinters", &["double[]", "double", "double", "double", "int", "boolean"]),
];

fn ty(name: &str) -> Ty {
    match Prim::from_name(name) {
        Some(p) => Ty::Prim(p),
        None => Ty::class(name),
    }
}

/// The moving function whitelist's bindings, in the order of
/// MovingFunctionBindings' indices
pub(crate) fn whitelist_bindings() -> Vec<(String, Sig)> {
    METHODS
        .iter()
        .map(|(name, params)| {
            (format!("MovingFunctions.{name}"), Sig { params: params.iter().map(|p| ty(p)).collect(), ret: Ty::Prim(Prim::Double) })
        })
        .collect()
}

/// The moving function whitelist's class
pub(crate) fn whitelist_classes() -> Vec<(String, String)> {
    vec![("MovingFunctions".into(), "org.elasticsearch.search.aggregations.pipeline.MovingFunctions".into())]
}

/// MovingFunctionScript.CONTEXT with the moving function whitelist
pub(super) fn context() -> &'static painless::Context {
    use std::sync::OnceLock;
    static CONTEXT: OnceLock<painless::Context> = OnceLock::new();
    CONTEXT.get_or_init(|| painless::Context {
        return_type: Some(Ty::Prim(Prim::Double)),
        compile_time: Vec::new(),
        globals: vec![("params".into(), Ty::class("java.util.Map")), ("values".into(), Ty::class("double[]"))],
        bindings: whitelist_bindings(),
        classes: whitelist_classes(),
    })
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// "failed to build [moving_fn] after last required field arrived" over
/// a queued setter's parse failure, "Failed to build ..." over any other
/// failure of the constructor
fn build_failure(inner: DslError) -> DslError {
    let verb = if inner.kind == "x_content_parse_exception" { "failed" } else { "Failed" };
    DslError {
        kind: "x_content_parse_exception",
        caused_by: std::iter::once((inner.kind, inner.reason)).chain(inner.caused_by).collect(),
        ..parsing(format!("{verb} to build [{MOVING_FN}] after last required field arrived"))
    }
}

/// MovFnPipelineAggregationBuilder.PARSER: a ConstructingObjectParser over
/// `buckets_path`, `script` and `window`, with `shift`, `format` and
/// `gap_policy`. The constructor runs when its last argument arrives; the
/// setters of the fields before it wait for it.
pub(super) fn parse_moving_fn(name: &str, b: &Map<String, Value>) -> Result<PipeSpec, DslError> {
    const FIELDS: [&str; 6] = [BUCKETS_PATH, "script", "window", "shift", "format", "gap_policy"];
    let (mut path, mut script, mut window): (Option<String>, Option<Script>, Option<i32>) = (None, None, None);
    let (mut shift, mut format, mut gap_policy) = (0i32, None::<String>, GapPolicy::Skip);
    let mut built = false;
    // a queued setter's failure: the empty format
    let mut queued_format: Option<String> = None;
    let format_setter = |text: &str| -> Result<String, DslError> {
        if text.is_empty() {
            return Err(iae("[format] must not be null or an empty string."));
        }
        Ok(text.to_string())
    };
    for (field, v) in b {
        match field.as_str() {
            BUCKETS_PATH => path = Some(histogram::string_value(MOVING_FN, field, v)?.to_string()),
            "script" => {
                if !matches!(v, Value::Object(_) | Value::String(_)) {
                    return Err(histogram::type_failure(MOVING_FN, field, v));
                }
                let parsed = crate::script::parse_script_json(v).map_err(|e| {
                    super::field_failure(MOVING_FN, field, vec![(crate::script_score::leak_kind(&e.error_type), e.reason)])
                })?;
                script = Some(parsed);
            }
            "window" => window = Some(int_value(MOVING_FN, field, v)?),
            "shift" => shift = int_value(MOVING_FN, field, v)?,
            "format" => {
                let text = histogram::string_value(MOVING_FN, field, v)?;
                if built {
                    format = Some(format_setter(text).map_err(|e| super::field_failure(MOVING_FN, field, vec![(e.kind, e.reason)]))?);
                } else {
                    queued_format = Some(text.to_string());
                }
                continue;
            }
            "gap_policy" => {
                let Value::String(s) = v else {
                    return Err(histogram::setter_failure(MOVING_FN, field, format!("Unsupported token [{}]", token_name(v))));
                };
                gap_policy = GapPolicy::parse(&s.to_lowercase())
                    .map_err(|e| super::field_failure(MOVING_FN, field, vec![(e.kind, e.reason)]))?;
                continue;
            }
            _ => return Err(DslError { kind: "x_content_parse_exception", ..parsing(crate::aliases::unknown_field(MOVING_FN, field, &FIELDS)) }),
        }
        // the constructor, once its three arguments have arrived
        if !built && path.is_some() && script.is_some() && window.is_some() {
            built = true;
            let mut build = || -> Result<Option<String>, DslError> {
                if window.expect("arrived") <= 0 {
                    return Err(iae("[window] must be a positive, non-zero integer."));
                }
                // the queued setter's failure, as the parse of its field
                queued_format
                    .take()
                    .map(|f| format_setter(&f).map_err(|e| super::field_failure(MOVING_FN, "format", vec![(e.kind, e.reason)])))
                    .transpose()
            };
            match build() {
                Ok(f) => format = f.or(format),
                Err(e) => {
                    let built = build_failure(e);
                    return Err(super::field_failure(MOVING_FN, field, std::iter::once((built.kind, built.reason)).chain(built.caused_by).collect()));
                }
            }
        }
    }
    let missing: Vec<&str> = [(BUCKETS_PATH, path.is_none()), ("script", script.is_none()), ("window", window.is_none())]
        .iter()
        .filter(|(_, m)| *m)
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(iae(format!("Required [{}]", missing.join(", "))));
    }
    Ok(PipeSpec {
        name: name.to_string(),
        ty: MOVING_FN,
        paths: vec![path.expect("checked")],
        gap_policy,
        kind: PipeKind::MovingFn { script: Box::new(script.expect("checked")), window: window.expect("checked"), shift },
        meta: None,
        format,
    })
}

/// The MovingFunctions methods, by their binding index
pub(crate) struct Functions;

impl painless::Bindings for Functions {
    fn call(&self, index: usize, args: &[PValue]) -> Result<PValue, Cause> {
        let values: Vec<f64> = match &args[0] {
            PValue::PrimArray(_, items) => items.borrow().iter().filter_map(PValue::as_f64).collect(),
            PValue::Null => return Err(null_values(index)),
            _ => unreachable!("the compiler casts to double[]"),
        };
        let d = |i: usize| args[i].as_f64().unwrap_or(0.0);
        Ok(PValue::Double(match index {
            0 => max(&values),
            1 => min(&values),
            2 => sum(&values),
            3 => std_dev(&values, d(1)),
            4 => unweighted_avg(&values),
            5 => linear_weighted_avg(&values),
            6 => ewma(&values, d(1)),
            7 => holt(&values, d(1), d(2)),
            _ => {
                let period = args[4].as_i32().unwrap_or(0);
                let multiplicative = matches!(args[5], PValue::Bool(true));
                holt_winters(&values, d(1), d(2), d(3), period, multiplicative)?
            }
        }))
    }

    fn host_call(&self, _: u64, _: &str, _: &[PValue]) -> Option<Result<PValue, Cause>> {
        None
    }
}

/// MovingFunctions.java's location of a frame of the stack trace
fn frame(method: &str, line: u32) -> String {
    format!("{SERVER}/org.elasticsearch.search.aggregations.pipeline.MovingFunctions.{method}(MovingFunctions.java:{line})")
}

const SERVER: &str = "org.elasticsearch.server@9.6.0";

/// The NullPointerException a method raises on a null array: its helpful
/// message names the variable the JVM read the length of (an unnamed local
/// for a for-each loop's array copy), and the script stack shows the frames
/// from the throwing one to the script's
fn null_values(index: usize) -> Cause {
    let (method, line, variable) = match index {
        0 => ("max", 24, "array"),
        1 => ("min", 32, "array"),
        2 => ("sum", 40, "values"),
        3 => ("stdDev", 83, "<local7>"),
        4 => ("unweightedAvg", 61, "<local5>"),
        5 => ("linearWeightedAvg", 106, "<local7>"),
        6 => ("ewma", 134, "<local6>"),
        7 => ("holt", 164, "values"),
        _ => ("holtWinters", 225, "values"),
    };
    let mut frames = Vec::new();
    if index <= 1 {
        // Arrays.stream(values) reads the length
        frames.push("java.base/java.util.Arrays.stream(Arrays.java:5555)".to_string());
    }
    frames.push(frame(method, line));
    let mut cause = Cause::new("null_pointer_exception", format!("Cannot read the array length because \"{variable}\" is null"));
    cause.frames = frames;
    cause
}

/// Math.max (NaN if either is)
fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else if a >= b {
        a
    } else {
        b
    }
}

/// Math.min (NaN if either is)
fn math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { a } else { b }
    } else if a <= b {
        a
    } else {
        b
    }
}

/// Arrays.stream(values).max(): NaN when empty
pub(super) fn max(values: &[f64]) -> f64 {
    values.iter().copied().reduce(math_max).unwrap_or(f64::NAN)
}

pub(super) fn min(values: &[f64]) -> f64 {
    values.iter().copied().reduce(math_min).unwrap_or(f64::NAN)
}

/// DoubleStream.sum of the values with NaN as 0: compensated summation
/// (Collectors.sumWithCompensation), the simple sum kept for infinities
/// (computeFinalSum)
pub(super) fn sum(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let (mut sum, mut compensation, mut simple) = (0.0f64, 0.0f64, 0.0f64);
    for &v in values {
        let v = if v.is_nan() { 0.0 } else { v };
        let tmp = v - compensation;
        let velvel = sum + tmp;
        compensation = (velvel - sum) - tmp;
        sum = velvel;
        simple += v;
    }
    let tmp = sum - compensation;
    if tmp.is_nan() && simple.is_infinite() {
        simple
    } else {
        tmp
    }
}

pub(super) fn unweighted_avg(values: &[f64]) -> f64 {
    let (mut avg, mut count) = (0.0, 0i64);
    for &v in values.iter().filter(|v| !v.is_nan()) {
        avg += v;
        count += 1;
    }
    if count == 0 { f64::NAN } else { avg / count as f64 }
}

pub(super) fn std_dev(values: &[f64], avg: f64) -> f64 {
    if avg.is_nan() {
        return f64::NAN;
    }
    let (mut squared_mean, mut count) = (0.0, 0i64);
    for &v in values.iter().filter(|v| !v.is_nan()) {
        squared_mean += (v - avg) * (v - avg);
        count += 1;
    }
    (squared_mean / count as f64).sqrt()
}

pub(super) fn linear_weighted_avg(values: &[f64]) -> f64 {
    let (mut avg, mut total_weight, mut current) = (0.0, 0i64, 1i64);
    for &v in values.iter().filter(|v| !v.is_nan()) {
        avg += v * current as f64;
        total_weight += current;
        current += 1;
    }
    if total_weight == 0 { f64::NAN } else { avg / total_weight as f64 }
}

pub(super) fn ewma(values: &[f64], alpha: f64) -> f64 {
    let mut avg = f64::NAN;
    let mut first = true;
    for &v in values.iter().filter(|v| !v.is_nan()) {
        if first {
            avg = v;
            first = false;
        } else {
            avg = (v * alpha) + (avg * (1.0 - alpha));
        }
    }
    avg
}

pub(super) fn holt(values: &[f64], alpha: f64, beta: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let (mut s, mut last_s, mut last_b) = (0.0, 0.0, 0.0);
    let mut counter = 0;
    for &v in values.iter().filter(|v| !v.is_nan()) {
        let b;
        if counter == 0 {
            s = v;
            // (v - last, with last = v)
            b = v - v;
        } else {
            s = alpha * v + (1.0 - alpha) * (last_s + last_b);
            b = beta * (s - last_s) + (1.0 - beta) * last_b;
        }
        counter += 1;
        last_s = s;
        last_b = b;
    }
    if counter == 0 {
        return f64::NAN;
    }
    s
}

pub(super) fn holt_winters(values: &[f64], alpha: f64, beta: f64, gamma: f64, period: i32, multiplicative: bool) -> Result<f64, Cause> {
    if values.is_empty() {
        return Ok(f64::NAN);
    }
    let padding = if multiplicative { 0.0000000001 } else { 0.0 };
    let len = values.len();
    if (len as i64) < period as i64 * 2 {
        return Err(Cause::new(
            "illegal_argument_exception",
            format!(
                "Holt-Winters aggregation requires at least (2 * period == 2 * {period} == {}) data-points to function.  Only [{len}] were provided.",
                2 * period
            ),
        )
        .with_frames(&[&frame("holtWinters", 233)]));
    }
    let period = period.max(0) as usize;
    let (mut s, mut b, mut last_b) = (0.0f64, 0.0f64, 0.0f64);
    let mut seasonal = vec![0.0f64; len];
    let mut vs = vec![0.0f64; len];
    let mut counter = 0;
    for &v in values.iter().filter(|v| !v.is_nan()) {
        vs[counter] = v + padding;
        counter += 1;
    }
    if counter == 0 {
        return Ok(f64::NAN);
    }
    for i in 0..period {
        s += vs[i];
        b += (vs[i + period] - vs[i]) / period as f64;
    }
    s /= period as f64;
    b /= period as f64;
    let mut last_s = s;
    if s != 0.0 {
        for i in 0..period {
            seasonal[i] = vs[i] / s;
        }
    }
    for i in period..len {
        s = if multiplicative {
            alpha * (vs[i] / seasonal[i - period]) + (1.0 - alpha) * (last_s + last_b)
        } else {
            alpha * (vs[i] - seasonal[i - period]) + (1.0 - alpha) * (last_s + last_b)
        };
        b = beta * (s - last_s) + (1.0 - beta) * last_b;
        seasonal[i] = if multiplicative {
            gamma * (vs[i] / (last_s + last_b)) + (1.0 - gamma) * seasonal[i - period]
        } else {
            gamma * (vs[i] - (last_s - last_b)) + (1.0 - gamma) * seasonal[i - period]
        };
        last_s = s;
        last_b = b;
    }
    let idx = len - period;
    Ok(if multiplicative { (s + b) * seasonal[idx] } else { s + b + seasonal[idx] })
}

/// MovFnPipelineAggregator.clamp
fn clamp(index: i64, len: usize) -> usize {
    if index < 0 {
        0
    } else {
        (index as usize).min(len)
    }
}

/// MovFnPipelineAggregator.reduce over a histogram's buckets
pub(super) fn reduce(
    p: &PipeSpec,
    name: &str,
    class: &'static str,
    buckets: &mut [Bucket],
    with_meta: impl Fn(Reduced) -> Reduced,
) -> Result<(), DslError> {
    let PipeKind::MovingFn { script, window, shift } = &p.kind else { unreachable!("a moving_fn") };
    let format = super::pipeline::output_format(p)?;
    let compiled = super::bucket_script::compile_in(MOVING_FN, "moving-function", script, context())?;
    // one params map for every bucket
    let params = super::bucket_script::params(script, Vec::new());
    let path = super::pipeline::path_list(&p.paths[0])?;
    let mut resolved = Vec::with_capacity(buckets.len());
    for bucket in buckets.iter() {
        resolved.push(resolve_bucket_value(name, class, bucket, &path, p.gap_policy)?.filter(|v| !v.is_nan()));
    }
    let values: Vec<f64> = resolved.iter().flatten().copied().collect();
    let (window, shift) = (*window as i64, *shift as i64);
    let mut index: i64 = 0;
    for (bucket, value) in buckets.iter_mut().zip(resolved) {
        if value.is_none() {
            continue;
        }
        let from = clamp(index - window + shift, values.len());
        let to = clamp(index + shift, values.len());
        let window_values = if from < to { &values[from..to] } else { &values[0..0] };
        let globals = [params.clone(), PValue::double_array(window_values)];
        let returned = compiled.execute(&globals, &Functions).map_err(super::bucket_script::script_error)?;
        let result = returned.as_f64().unwrap_or(0.0);
        bucket.aggs.push(with_meta(simple_value(&p.name, result, format)));
        index += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_functions_compute_as_elasticsearch() {
        let v = [1.0, 2.0, 4.0, 8.0];
        assert_eq!(max(&v), 8.0);
        assert_eq!(min(&v), 1.0);
        assert!(max(&[]).is_nan());
        assert_eq!(sum(&v), 15.0);
        assert_eq!(sum(&[]), 0.0);
        assert_eq!(unweighted_avg(&v), 3.75);
        assert_eq!(linear_weighted_avg(&v), (1.0 + 4.0 + 12.0 + 32.0) / 10.0);
        assert_eq!(ewma(&[1.0, 3.0], 0.5), 2.0);
        assert_eq!(holt(&[1.0, 3.0], 0.5, 0.5), 2.0);
        assert!((std_dev(&v, 3.75) - (((1.0f64 - 3.75).powi(2) + (2.0f64 - 3.75).powi(2) + 0.25f64.powi(2) + 4.25f64.powi(2)) / 4.0).sqrt()).abs() < 1e-12);
        let e = holt_winters(&[1.0, 2.0, 3.0], 0.3, 0.1, 0.1, 2, false).err().unwrap();
        assert_eq!(e.kind, "illegal_argument_exception");
    }

    #[test]
    fn the_window_is_checked_when_built() {
        let obj = |s: &str| -> Map<String, Value> { serde_json::from_str(s).unwrap() };
        let e = parse_moving_fn("m", &obj(r#"{"buckets_path":"b","script":"1","window":-1}"#)).err().unwrap();
        assert_eq!(e.reason, "[moving_fn] failed to parse field [window]");
        assert_eq!(e.caused_by.last().unwrap().1, "[window] must be a positive, non-zero integer.");
        let e = parse_moving_fn("m", &obj(r#"{"buckets_path":"b","script":"1"}"#)).err().unwrap();
        assert_eq!(e.reason, "Required [window]");
        let p = parse_moving_fn("m", &obj(r#"{"buckets_path":"b","script":"1","window":2,"shift":1}"#)).unwrap();
        assert!(matches!(p.kind, PipeKind::MovingFn { window: 2, shift: 1, .. }));
    }
}
