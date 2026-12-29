// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/metrics/:
//   AbstractPercentilesAggregationBuilder.java (createParser, the constructor)
//   PercentilesAggregationBuilder.java (DEFAULT_PERCENTS, validatePercentiles)
//   PercentileRanksAggregationBuilder.java
//   PercentilesMethod.java (TDIGEST_PARSER, HDR_PARSER)
//   PercentilesConfig.java (TDigest: setCompression, parseExecutionHint)
//   TDigestExecutionHint.java (parse)
//   PercentilesAggregatorFactory.java, PercentileRanksAggregatorFactory.java
//     (registerAggregators: NUMERIC, DATE, BOOLEAN, COUNTER)
//   AbstractTDigestPercentilesAggregator.java (getLeafCollector, buildAggregation)
//   HistogramUnionState.java (create, add, compress; its t-digest half)
//   TDigestState.java (create: HYBRID, or AVL_TREE for high_accuracy)
//   AbstractInternalTDigestPercentiles.java (the constructor's compress,
//     getLeaderReducer, doXContentBody)
//   InternalTDigestPercentiles.java, InternalTDigestPercentileRanks.java
//     (percentile, percentileRank)
//   MedianAbsoluteDeviationAggregationBuilder.java, MedianAbsoluteDeviationAggregator.java,
//   MedianAbsoluteDeviationAggregatorFactory.java (NUMERIC, COUNTER),
//   InternalMedianAbsoluteDeviation.java (computeMedianAbsoluteDeviation,
//     getLeaderReducer, doXContentBody)
//
// The percentiles, percentile_ranks and median_absolute_deviation
// aggregations over Elasticsearch's t-digest (core_codec_lucene::tdigest).
// Each shard feeds its digest the values of its matching docs as the
// collectors do (leaf by leaf, doc by doc, a doc's values in their sorted
// order), the shard result compresses it, and the reduction adds each
// shard's centroids, in shard order, to a fresh digest of the same kind.
// The `hdr` method records the values in HdrHistogram's DoubleHistogram
// (core_codec_lucene::hdr_histogram) as AbstractHDRPercentilesAggregator
// does, refusing negative values, and reduces the shards' histograms into an
// empty one shaped as the first (AbstractInternalHDRPercentiles). `script`
// and `value_type` are explicit errors, and so is `missing` on a date_nanos
// field. A `format` prints each value
// (aggs::resolve_format). The `search.aggs.tdigest_execution_hint` cluster
// setting is not registered, so the default hint is always `default`.

use serde_json::{Map, Value};

use core_codec_lucene::hdr_histogram::{DoubleHistogram, HdrError};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::tdigest::TDigest;
use es_data::java_fmt::java_parse_double;

use super::histogram::{bool_value, double_value, setter_failure, string_value, type_failure};
use super::{date_value_string, decode_floating, field_failure, internal, nanos_to_millis, unsupported, AggSpec, Format, Resolved, ShardAgg, Source};
use super::reduced::{Prop, Reduced, ValueError};
use crate::dsl::{DslError, NumberType};
use crate::json::{java_double, string};

pub const PERCENTILES: &str = "percentiles";
pub const RANKS: &str = "percentile_ranks";
pub const MAD: &str = "median_absolute_deviation";

/// PercentilesAggregationBuilder.DEFAULT_PERCENTS
const DEFAULT_PERCENTS: [f64; 7] = [1.0, 5.0, 25.0, 50.0, 75.0, 95.0, 99.0];
/// PercentilesConfig.Hdr.DEFAULT_NUMBER_SIG_FIGS
const DEFAULT_NUMBER_SIG_FIGS: i32 = 3;
/// PercentilesConfig.TDigest.DEFAULT_COMPRESSION
const DEFAULT_COMPRESSION: f64 = 100.0;
/// MedianAbsoluteDeviationAggregationBuilder's compression default
const MAD_COMPRESSION: f64 = 1000.0;

/// TDigestExecutionHint
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    Default,
    HighAccuracy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Percentiles,
    Ranks,
    Mad,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PercentilesSpec {
    pub kind: Kind,
    /// the percents or the rank values, sorted (none for MAD)
    pub keys: Vec<f64>,
    pub keyed: bool,
    pub compression: f64,
    pub hint: Hint,
    /// the hdr method's number of significant value digits, when it is the
    /// method
    pub hdr: Option<i32>,
    /// the value of the docs without one
    pub missing: Option<Value>,
}

impl PercentilesSpec {
    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Percentiles => PERCENTILES,
            Kind::Ranks => RANKS,
            Kind::Mad => MAD,
        }
    }

    /// TDigestState.create(compression, hint): the hybrid digest, or the
    /// AVL tree digest for high_accuracy
    fn new_digest(&self) -> TDigest {
        match self.hint {
            Hint::Default => TDigest::hybrid(self.compression),
            Hint::HighAccuracy => TDigest::avl_tree(self.compression),
        }
    }
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

fn parse_failure(reason: String) -> DslError {
    DslError { kind: "x_content_parse_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// An inner ObjectParser's failure under the outer parser's field
/// (ObjectParser.parseValue wrapping it); an explicit refusal stays as is.
fn nested(ty: &str, field: &str, inner: DslError) -> DslError {
    if inner.kind == "unsupported_query_exception" {
        return inner;
    }
    let mut causes = vec![(inner.kind, inner.reason)];
    causes.extend(inner.caused_by);
    field_failure(ty, field, causes)
}

/// TDigestExecutionHint.parse
fn parse_hint(value: &str) -> Result<Hint, DslError> {
    match value {
        "high_accuracy" | "HIGH_ACCURACY" => Ok(Hint::HighAccuracy),
        "default" | "" | "DEFAULT" => Ok(Hint::Default),
        _ => Err(iae(format!("Invalid execution_hint [{value}], valid values are [default, high_accuracy]"))),
    }
}

/// PercentilesMethod.TDIGEST_PARSER: the compression and the hint.
fn parse_tdigest(fields: &Map<String, Value>) -> Result<(f64, Option<Hint>), DslError> {
    const TY: &str = "tdigest";
    let (mut compression, mut hint) = (DEFAULT_COMPRESSION, None);
    for (k, v) in fields {
        match k.as_str() {
            "compression" => {
                let c = double_value(TY, k, v)?;
                if c < 0.0 {
                    return Err(setter_failure(
                        TY,
                        k,
                        format!("[compression] must be greater than or equal to 0. Found [{}]", java_double(c)),
                    ));
                }
                compression = c;
            }
            "execution_hint" => {
                let text = string_value(TY, k, v)?;
                hint = Some(parse_hint(text).map_err(|e| setter_failure(TY, k, e.reason))?);
            }
            _ => return Err(parse_failure(crate::aliases::unknown_field(TY, k, &["compression", "execution_hint"]))),
        }
    }
    Ok((compression, hint))
}

/// PercentilesMethod.HDR_PARSER: the number of significant value digits.
fn parse_hdr(fields: &Map<String, Value>) -> Result<i32, DslError> {
    const TY: &str = "hdr";
    const DIGITS: &str = "number_of_significant_value_digits";
    let mut digits = DEFAULT_NUMBER_SIG_FIGS;
    for (k, v) in fields {
        match k.as_str() {
            DIGITS => {
                let d = int_value(TY, k, v)?;
                if !(0..=5).contains(&d) {
                    return Err(setter_failure(TY, k, "[numberOfSignificantValueDigits] must be between 0 and 5"));
                }
                digits = d;
            }
            _ => return Err(parse_failure(crate::aliases::unknown_field(TY, k, &[DIGITS]))),
        }
    }
    Ok(digits)
}

/// declareInt: XContentParser.intValue with coercion, a long out of an
/// int's range refused as Jackson refuses it.
fn int_value(ty: &str, field: &str, v: &Value) -> Result<i32, DslError> {
    let long = super::histogram::long_value(ty, field, v)?;
    i32::try_from(long).map_err(|_| match v {
        Value::Number(n) => {
            let m = format!("Numeric value ({n}) out of range of int (-2147483648 - 2147483647)");
            field_failure(ty, field, vec![("x_content_parse_exception", m.clone()), ("input_coercion_exception", m)])
        }
        _ => unsupported(format!("[{ty}] [{field}] given as a string beyond an int is not supported yet")),
    })
}

/// A histogram's exception, as the class it throws.
fn hdr_failure(e: HdrError) -> DslError {
    let kind = match e {
        HdrError::IndexOutOfBounds(_) => "array_index_out_of_bounds_exception",
        HdrError::IllegalArgument(_) => "illegal_argument_exception",
        HdrError::IllegalState(_) => "illegal_state_exception",
    };
    DslError { kind, reason: e.message().to_string(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// declareDoubleArray: an array of numbers (or numeric strings), or one value.
fn double_array(ty: &str, field: &str, v: &Value) -> Result<Vec<f64>, DslError> {
    let items: Vec<&Value> = match v {
        Value::Array(items) => items.iter().collect(),
        Value::Number(_) | Value::String(_) => vec![v],
        other => return Err(type_failure(ty, field, other)),
    };
    items
        .into_iter()
        .map(|item| match item {
            Value::Number(_) | Value::String(_) => double_value(ty, field, item),
            other => Err(unsupported(format!("[{ty}] [{field}] holding a {} is not supported yet", super::token_name(other)))),
        })
        .collect()
}

/// "Failed to build [ty] after last required field arrived": the
/// constructor's failure, as ConstructingObjectParser.buildTarget wraps it.
fn build_failure(ty: &str, e: DslError) -> DslError {
    DslError {
        kind: "x_content_parse_exception",
        reason: format!("Failed to build [{ty}] after last required field arrived"),
        to_query_cause: None,
        caused_by: vec![(e.kind, e.reason)],
        exception: None,
    }
}

/// AbstractPercentilesAggregationBuilder.createParser's parser over the
/// body: the field, the keys, keyed, and one method; then the
/// constructor's checks (the keys sorted, the percents validated).
pub fn parse(name: &str, ty: &str, b: &Map<String, Value>) -> Result<(PercentilesSpec, String), DslError> {
    if ty == MAD {
        return parse_mad(name, b);
    }
    let kind = if ty == PERCENTILES { Kind::Percentiles } else { Kind::Ranks };
    let keys_field = if kind == Kind::Percentiles { "percents" } else { "values" };
    let (mut field, mut keys, mut keyed) = (None, None, true);
    let (mut tdigest, mut hdr) = (None, None);
    let mut missing = None;
    // the constructor runs as soon as its three arguments have arrived
    let mut args = 0;
    let mut built = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "keyed" => keyed = bool_value(ty, k, v)?,
            "missing" => missing = Some(super::missing::parse(ty, name, v)?),
            // (aggs::metric_format reads it)
            "format" => {}
            "script" | "value_type" => {
                return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet")))
            }
            f if f == keys_field => {
                keys = Some(double_array(ty, k, v)?);
                args += 1;
            }
            // ParseField("tdigest", "TDigest", "TDIGEST")
            "tdigest" | "TDigest" | "TDIGEST" => {
                let Value::Object(m) = v else {
                    return Err(type_failure(ty, k, v));
                };
                tdigest = Some(parse_tdigest(m).map_err(|e| nested(ty, k, e))?);
                args += 1;
            }
            "hdr" | "HDR" => {
                let Value::Object(m) = v else {
                    return Err(type_failure(ty, k, v));
                };
                hdr = Some(parse_hdr(m).map_err(|e| nested(ty, k, e))?);
                args += 1;
            }
            _ => {
                return Err(parse_failure(crate::aliases::unknown_field(
                    ty,
                    k,
                    &["field", "missing", "value_type", "format", "script", keys_field, "keyed", "tdigest", "hdr"],
                )))
            }
        }
        if args == 3 && built.is_none() {
            built = Some(construct(name, kind, keys.clone(), tdigest, hdr).map_err(|e| build_failure(ty, e))?);
        }
    }
    let spec = match built {
        Some(spec) => spec,
        None => construct(name, kind, keys, tdigest, hdr).map_err(|e| build_failure(ty, e))?,
    };
    let Some(field) = field else {
        return Err(iae("Required one of fields [field, script], but none were specified.".into()));
    };
    Ok((PercentilesSpec { keyed, missing, ..spec }, field))
}

/// The parser's constructor: one method at most, the default keys of
/// percentiles, the percents' range and uniqueness, the keys sorted.
fn construct(
    name: &str,
    kind: Kind,
    keys: Option<Vec<f64>>,
    tdigest: Option<(f64, Option<Hint>)>,
    hdr: Option<i32>,
) -> Result<PercentilesSpec, DslError> {
    if tdigest.is_some() && hdr.is_some() {
        return Err(iae("Only one percentiles method should be declared.".into()));
    }
    let keys_field = if kind == Kind::Percentiles { "percents" } else { "values" };
    let keys = match (kind, keys) {
        (Kind::Percentiles, None) => DEFAULT_PERCENTS.to_vec(),
        (Kind::Percentiles, Some(p)) => validate_percents(p, name)?,
        (_, None) => return Err(iae(format!("[{keys_field}] must not be null: [{name}]"))),
        (_, Some(v)) => v,
    };
    if keys.is_empty() {
        return Err(iae(format!("[{keys_field}] must not be an empty array: [{name}]")));
    }
    let mut keys = keys;
    keys.sort_by(|a, b| a.total_cmp(b));
    let (compression, hint) = tdigest.unwrap_or((DEFAULT_COMPRESSION, None));
    Ok(PercentilesSpec { kind, keys, keyed: true, compression, hint: hint.unwrap_or(Hint::Default), hdr, missing: None })
}

/// PercentilesAggregationBuilder.validatePercentiles
fn validate_percents(mut percents: Vec<f64>, name: &str) -> Result<Vec<f64>, DslError> {
    if percents.is_empty() {
        return Err(iae(format!("[percents] must not be empty: [{name}]")));
    }
    percents.sort_by(|a, b| a.total_cmp(b));
    let mut previous = -1.0;
    for &p in &percents {
        if !(0.0..=100.0).contains(&p) && !p.is_nan() {
            return Err(iae(format!("percent must be in [0,100], got [{}]: [{name}]", java_double(p))));
        }
        if p == previous {
            return Err(iae(format!("percent [{}] has been specified twice: [{name}]", java_double(p))));
        }
        previous = p;
    }
    Ok(percents)
}

/// MedianAbsoluteDeviationAggregationBuilder.PARSER
fn parse_mad(name: &str, b: &Map<String, Value>) -> Result<(PercentilesSpec, String), DslError> {
    let (mut field, mut compression, mut hint) = (None, MAD_COMPRESSION, Hint::Default);
    let mut missing = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(MAD, k, v)?.to_string()),
            "compression" => {
                let c = double_value(MAD, k, v)?;
                if c <= 0.0 {
                    return Err(setter_failure(
                        MAD,
                        k,
                        format!("[compression] must be greater than 0. Found [{}] in [{name}]", java_double(c)),
                    ));
                }
                compression = c;
            }
            "execution_hint" => {
                let text = string_value(MAD, k, v)?;
                hint = parse_hint(text).map_err(|e| setter_failure(MAD, k, e.reason))?;
            }
            "missing" => missing = Some(super::missing::parse(MAD, name, v)?),
            // (aggs::metric_format reads it)
            "format" => {}
            "script" | "value_type" => {
                return Err(unsupported(format!("[{MAD}] option [{k}] is not supported yet")))
            }
            _ => {
                return Err(parse_failure(crate::aliases::unknown_field(
                    MAD,
                    k,
                    &["field", "missing", "value_type", "format", "script", "compression", "execution_hint"],
                )))
            }
        }
    }
    let Some(field) = field else {
        return Err(iae("Required one of fields [field, script], but none were specified.".into()));
    };
    Ok((PercentilesSpec { kind: Kind::Mad, keys: Vec::new(), keyed: true, compression, hint, hdr: None, missing }, field))
}

/// The aggregator on one shard: its digest fed every value of the
/// matching docs, none when no doc held a value (the empty result). A doc
/// without a value reads the missing value (the values source's
/// replaceMissing: its doubleValue); an unmapped field with one is an
/// empty NUMERIC source, the value parsed by RAW.
pub fn collect(reader: &IndexReader, matching: &[Vec<i32>], spec: &AggSpec, p: &PercentilesSpec, r: &Resolved) -> Result<ShardAgg, DslError> {
    let (format, nanos, floating) = match r.source {
        Source::Range(..) => unreachable!("only the histograms resolve a range source"),
        Source::Unmapped if p.missing.is_none() => {
            let format = r.format.unwrap_or(Format::Raw);
            if p.hdr.is_some() {
                return Ok(ShardAgg::Hdr { format, histogram: None });
            }
            return Ok(ShardAgg::Digest { format, digest: None })
        }
        Source::Unmapped => (r.format.unwrap_or(Format::Raw), false, None),
        Source::Long { format, nanos } => (r.format.unwrap_or(format), nanos, None),
        Source::Double(t) => (r.format.unwrap_or(Format::Raw), false, Some(t)),
        Source::Bytes(_) | Source::GeoPoint => unreachable!("resolve refuses a non-numeric source for {}", p.name()),
    };
    if nanos && p.missing.is_some() {
        return Err(unsupported(format!("[{}] a [missing] value on a date_nanos field is not supported yet", p.name())));
    }
    let missing = match &p.missing {
        Some(v) => Some(super::missing::number(v, format)?.double),
        None => None,
    };
    if let Some(digits) = p.hdr {
        // AbstractHDRPercentilesAggregator: a histogram per bucket, made
        // to auto-resize; a negative value fails the shard
        let mut histogram: Option<DoubleHistogram> = None;
        for_each_value(reader, matching, spec, r, missing, floating, nanos, &mut |x| {
            if x < 0.0 {
                return Err(iae("Negative values are not supported by HDR aggregation".into()));
            }
            let state = match &mut histogram {
                Some(h) => h,
                None => {
                    let mut h = DoubleHistogram::new(digits).map_err(hdr_failure)?;
                    h.set_auto_resize(true);
                    histogram.insert(h)
                }
            };
            state.record_value(x).map_err(hdr_failure)
        })?;
        return Ok(ShardAgg::Hdr { format, histogram: histogram.map(Box::new) });
    }
    let mut digest: Option<TDigest> = None;
    for_each_value(reader, matching, spec, r, missing, floating, nanos, &mut |x| {
        digest.get_or_insert_with(|| p.new_digest()).add(x, 1).map_err(iae)
    })?;
    if p.kind != Kind::Mad {
        // the shard result's constructor compresses its state
        if let Some(d) = &mut digest {
            d.compress().map_err(iae)?;
        }
    } else if let Some(d) = &mut digest {
        // InternalMedianAbsoluteDeviation's constructor computes the
        // deviation, which merges the sketch's buffered values
        mad_of(d)?;
    }
    Ok(ShardAgg::Digest { format, digest: digest.map(Box::new) })
}

/// The values the matching docs feed an aggregator, leaf by leaf, doc by
/// doc, a doc's values in their sorted order; a doc without a value reads
/// the missing value.
#[allow(clippy::too_many_arguments)]
fn for_each_value(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    missing: Option<f64>,
    floating: Option<NumberType>,
    nanos: bool,
    record: &mut dyn FnMut(f64) -> Result<(), DslError>,
) -> Result<(), DslError> {
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let values = match r.source {
            Source::Unmapped => None,
            _ => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)?,
        };
        let Some(values) = values else {
            if let Some(x) = missing {
                for _ in docs {
                    record(x)?;
                }
            }
            continue;
        };
        for d in docs {
            let doc_values = &values[*d as usize];
            if doc_values.is_empty() {
                if let Some(x) = missing {
                    record(x)?;
                }
                continue;
            }
            for &v in doc_values {
                let x = match floating {
                    Some(t) => decode_floating(t, v),
                    None if nanos => nanos_to_millis(v)? as f64,
                    None => v as f64,
                };
                record(x)?;
            }
        }
    }
    Ok(())
}

/// InternalMedianAbsoluteDeviation.computeMedianAbsoluteDeviation: the
/// median of the centroids' distances from the median.
pub(super) fn mad_of(sketch: &mut TDigest) -> Result<Option<f64>, DslError> {
    if sketch.size() == 0 {
        return Ok(None);
    }
    let median = sketch.quantile(0.5).map_err(iae)?;
    let mut deviations = fresh_like(sketch);
    for c in sketch.centroids() {
        deviations.add((median - c.mean).abs(), c.count).map_err(iae)?;
    }
    Ok(Some(deviations.quantile(0.5).map_err(iae)?))
}

/// TDigestState.createUsingParamsFrom: an empty digest of the same kind.
fn fresh_like(d: &TDigest) -> TDigest {
    match d {
        TDigest::Hybrid(h) => TDigest::hybrid(h.compression()),
        TDigest::AvlTree(a) => TDigest::avl_tree(a.compression()),
        TDigest::Merging(m) => TDigest::merging(m.public_compression()),
        TDigest::Sorting(_) => TDigest::sorting(),
    }
}

/// The reductions and their rendering: the shards' digests added, in
/// order, to a fresh digest of the first one's kind, compressed.
pub(super) fn reduce(name: &str, p: &PercentilesSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    if p.hdr.is_some() {
        return reduce_hdr(name, p, aggs);
    }
    let mut merged: Option<TDigest> = None;
    let mut format = Format::Raw;
    for a in aggs {
        let ShardAgg::Digest { format: f, digest } = a else {
            unreachable!("a percentiles aggregation's shard results are digests")
        };
        if !matches!(f, Format::Raw) {
            format = *f;
        }
        if let Some(d) = digest {
            let mut shard = (**d).clone();
            let target = merged.get_or_insert_with(|| fresh_like(&shard));
            target.add_digest(&mut shard).map_err(iae)?;
        }
    }
    if p.kind == Kind::Mad {
        let value = match &mut merged {
            Some(d) => mad_of(d)?,
            None => None,
        };
        let shown = value.map_or("null".to_string(), crate::sort::json_double);
        // InternalMedianAbsoluteDeviation.doXContentBody: the text of a
        // value in a format other than RAW
        let json = match value.map(|v| super::value_text(format, v)).transpose()?.flatten() {
            Some(t) => format!(r#"{{"value":{shown},"value_as_string":{t}}}"#),
            None => format!(r#"{{"value":{shown}}}"#),
        };
        return Ok(Reduced::leaf(name, MAD, "InternalMedianAbsoluteDeviation", json, Prop::Single(value.unwrap_or(f64::NAN))));
    }
    if let Some(d) = &mut merged {
        d.compress().map_err(iae)?;
    }
    let size = merged.as_ref().map_or(0, TDigest::size);
    let mut values = Vec::with_capacity(p.keys.len());
    for &key in &p.keys {
        values.push(match (&mut merged, size) {
            (Some(d), 1..) => Some(match p.kind {
                Kind::Percentiles => d.quantile(key / 100.0).map_err(iae)?,
                // InternalTDigestPercentileRanks.percentileRank: the cdf
                // clamped to [0, 1], as a percentage
                _ => d.cdf(key).map_err(iae)?.clamp(0.0, 1.0) * 100.0,
            }),
            _ => None,
        });
    }
    let (ty, class) = if p.kind == Kind::Percentiles {
        ("tdigest_percentiles", "InternalTDigestPercentiles")
    } else {
        ("tdigest_percentile_ranks", "InternalTDigestPercentileRanks")
    };
    render(name, p, format, &values, ty, class, value_of(name, p, merged))
}

/// The reduction of the hdr method (AbstractInternalHDRPercentiles'
/// reducer): an empty histogram shaped as the first shard's, made to
/// auto-resize, then each shard's histogram added to it, in shard order (to
/// the one with more significant digits, which is the merged one, all
/// shards using the request's digits).
fn reduce_hdr(name: &str, p: &PercentilesSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mut merged: Option<DoubleHistogram> = None;
    let mut format = Format::Raw;
    for a in aggs {
        let ShardAgg::Hdr { format: f, histogram } = a else {
            unreachable!("an hdr percentiles aggregation's shard results are histograms")
        };
        if !matches!(f, Format::Raw) {
            format = *f;
        }
        if let Some(state) = histogram {
            let target = match &mut merged {
                Some(m) => m,
                None => {
                    let mut m = DoubleHistogram::with_shape_of(state).map_err(hdr_failure)?;
                    m.set_auto_resize(true);
                    merged.insert(m)
                }
            };
            target.set_auto_resize(true);
            target.add(state).map_err(hdr_failure)?;
        }
    }
    let merged = merged.filter(|m| m.total_count() > 0);
    let mut values = Vec::with_capacity(p.keys.len());
    let mut render_fails = false;
    for &key in &p.keys {
        values.push(match &merged {
            // doXContentBody computes each value: a key the histogram
            // refuses (a negative rank value) throws while the response
            // is encoded
            Some(m) => match hdr_value(m, p.kind, key) {
                Ok(v) => Some(v),
                Err(_) => {
                    render_fails = true;
                    None
                }
            },
            None => None,
        });
    }
    let (ty, class) = if p.kind == Kind::Percentiles {
        ("hdr_percentiles", "InternalHDRPercentiles")
    } else {
        ("hdr_percentile_ranks", "InternalHDRPercentileRanks")
    };
    let (shared_name, keys, kind) = (name.to_string(), p.keys.clone(), p.kind);
    let value_of: super::reduced::ValueOf = std::sync::Arc::new(move |asked: &str| {
        let key = if keys.len() == 1 && asked == shared_name {
            keys[0]
        } else {
            java_parse_double(asked).map_err(|_| ValueError::NumberFormat)?
        };
        match &merged {
            None => Ok(f64::NAN),
            Some(m) => hdr_value(m, kind, key).map_err(ValueError::Other),
        }
    });
    if render_fails {
        let leaf = Reduced::leaf(name, ty, class, super::reduced::RENDER_FAILS.to_string(), Prop::Multi(value_of));
        return Ok(leaf);
    }
    render(name, p, format, &values, ty, class, value_of)
}

/// InternalHDRPercentiles.percentile and InternalHDRPercentileRanks.
/// percentileRank (clamped to [0, 100]) of a histogram with values.
fn hdr_value(m: &DoubleHistogram, kind: Kind, key: f64) -> Result<f64, DslError> {
    Ok(match kind {
        Kind::Percentiles => m.value_at_percentile(key).map_err(hdr_failure)?,
        _ => m.percentile_at_or_below_value(key).map_err(hdr_failure)?.clamp(0.0, 100.0),
    })
}

/// doXContentBody of both methods: each key's value (null without
/// values), with its text in a format other than RAW.
fn render(
    name: &str,
    p: &PercentilesSpec,
    format: Format,
    values: &[Option<f64>],
    ty: &'static str,
    class: &'static str,
    value_of: super::reduced::ValueOf,
) -> Result<Reduced, DslError> {
    let as_string = |x: f64| -> Result<Option<String>, DslError> {
        Ok(match format {
            Format::Raw => None,
            // DocValueFormat.BOOLEAN.format(double)
            Format::Boolean => Some(string(if x != 0.0 { "true" } else { "false" })),
            // DocValueFormat.DateTime.format(double): the value cast to a long
            Format::Date(f) => Some(match x as i64 {
                i64::MIN | i64::MAX => "null".to_string(),
                v => string(&date_value_string(f, v)?),
            }),
            // DocValueFormat.Decimal.format(double)
            Format::Decimal(f) => Some(string(&f.format_double(x))),
        })
    };
    let mut parts = Vec::with_capacity(p.keys.len());
    for (&key, &value) in p.keys.iter().zip(values) {
        let shown = value.map_or("null".to_string(), crate::sort::json_double);
        let text = match value {
            Some(v) => as_string(v)?,
            None => None,
        };
        parts.push(if p.keyed {
            let k = java_double(key);
            match text {
                Some(t) => format!(r#"{}:{shown},{}:{t}"#, string(&k), string(&format!("{k}_as_string"))),
                None => format!(r#"{}:{shown}"#, string(&k)),
            }
        } else {
            match text {
                Some(t) => format!(r#"{{"key":{},"value":{shown},"value_as_string":{t}}}"#, java_double(key)),
                None => format!(r#"{{"key":{},"value":{shown}}}"#, java_double(key)),
            }
        });
    }
    let body = if p.keyed { format!(r#"{{"values":{{{}}}}}"#, parts.join(",")) } else { format!(r#"{{"values":[{}]}}"#, parts.join(",")) };
    Ok(Reduced::leaf(name, ty, class, body, Prop::Multi(value_of)))
}

/// AbstractInternalTDigestPercentiles.value(String): the only key's value
/// under the aggregation's own name, else the value of the key the name
/// parses to (Double.parseDouble), as percentile or percent compute it
/// from the digest (NaN without values).
fn value_of(name: &str, p: &PercentilesSpec, digest: Option<TDigest>) -> super::reduced::ValueOf {
    let (name, keys, ranks) = (name.to_string(), p.keys.clone(), p.kind != Kind::Percentiles);
    let digest = std::sync::Mutex::new(digest);
    std::sync::Arc::new(move |asked: &str| {
        let key = if keys.len() == 1 && asked == name {
            keys[0]
        } else {
            java_parse_double(asked).map_err(|_| ValueError::NumberFormat)?
        };
        let mut guard = digest.lock().expect("not poisoned");
        let Some(d) = guard.as_mut().filter(|d| d.size() > 0) else {
            return Ok(f64::NAN);
        };
        let value = if ranks { d.cdf(key).map(|r| r.clamp(0.0, 1.0) * 100.0) } else { d.quantile(key / 100.0) };
        value.map_err(|e| ValueError::Other(iae(e)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_json(ty: &str, s: &str) -> Result<(PercentilesSpec, String), DslError> {
        let v: Value = serde_json::from_str(s).unwrap();
        parse("p", ty, v.as_object().unwrap())
    }

    #[test]
    fn parses_like_the_constructing_parser() {
        let (spec, field) = parse_json(PERCENTILES, r#"{"field":"f","percents":[99,1],"keyed":false}"#).unwrap();
        assert_eq!(field, "f");
        assert_eq!(spec.keys, vec![1.0, 99.0]);
        assert!(!spec.keyed);
        let (spec, _) = parse_json(PERCENTILES, r#"{"field":"f"}"#).unwrap();
        assert_eq!(spec.keys, DEFAULT_PERCENTS.to_vec());
        assert_eq!(spec.compression, 100.0);

        let e = parse_json(PERCENTILES, r#"{"field":"f","percents":[1,1]}"#).unwrap_err();
        assert_eq!(e.reason, "Failed to build [percentiles] after last required field arrived");
        assert_eq!(e.caused_by[0].1, "percent [1.0] has been specified twice: [p]");
        let e = parse_json(PERCENTILES, r#"{"field":"f","percents":[101]}"#).unwrap_err();
        assert_eq!(e.caused_by[0].1, "percent must be in [0,100], got [101.0]: [p]");
        let e = parse_json(RANKS, r#"{"field":"f"}"#).unwrap_err();
        assert_eq!(e.caused_by[0].1, "[values] must not be null: [p]");
        let e = parse_json(PERCENTILES, r#"{"field":"f","tdigest":{"compression":-1}}"#).unwrap_err();
        assert_eq!(e.reason, "[percentiles] failed to parse field [tdigest]");
        assert_eq!(e.caused_by[0].1, "[tdigest] failed to parse field [compression]");
        assert_eq!(e.caused_by[1].1, "[compression] must be greater than or equal to 0. Found [-1.0]");
        let e = parse_json(PERCENTILES, r#"{"field":"f","tdigest":{"execution_hint":"x"}}"#).unwrap_err();
        assert_eq!(e.caused_by[1].1, "Invalid execution_hint [x], valid values are [default, high_accuracy]");
        let e = parse_json(MAD, r#"{"field":"f","compression":0}"#).unwrap_err();
        assert_eq!(e.caused_by[0].1, "[compression] must be greater than 0. Found [0.0] in [p]");
    }

    fn leaf_json(r: &Reduced) -> String {
        match &r.body {
            super::super::reduced::Body::Leaf { json, .. } => json.clone(),
            _ => panic!("a leaf"),
        }
    }

    #[test]
    fn renders_the_counter_test_percentiles() {
        let spec = parse_json(PERCENTILES, r#"{"field":"f","keyed":false}"#).unwrap().0;
        let mut d = TDigest::hybrid(100.0);
        for v in [10.0, 20.0, 22.0, 28.0] {
            d.add(v, 1).unwrap();
        }
        d.compress().unwrap();
        let shards = [ShardAgg::Digest { format: Format::Raw, digest: Some(Box::new(d)) }, ShardAgg::Digest { format: Format::Raw, digest: None }];
        let refs: Vec<&ShardAgg> = shards.iter().collect();
        let r = reduce("p", &spec, &refs).unwrap();
        let (ty, body) = (r.ty, leaf_json(&r));
        assert_eq!(ty, "tdigest_percentiles");
        assert!(body.starts_with(r#"{"values":[{"key":1.0,"value":10.3},{"key":5.0,"value":11.5}"#), "{body}");
        let spec = parse_json(PERCENTILES, r#"{"field":"f","percents":[50]}"#).unwrap().0;
        let body = leaf_json(&reduce("p", &spec, &[&ShardAgg::Digest { format: Format::Raw, digest: None }]).unwrap());
        assert_eq!(body, r#"{"values":{"50.0":null}}"#);
    }

    #[test]
    fn computes_the_median_absolute_deviation() {
        let mut d = TDigest::hybrid(1000.0);
        for v in [10.0, 20.0, 22.0, 28.0] {
            d.add(v, 1).unwrap();
        }
        // median 21, deviations 11, 1, 1, 7: their median 4
        assert_eq!(mad_of(&mut d).unwrap(), Some(4.0));
    }
}
