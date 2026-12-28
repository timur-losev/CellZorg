// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   bucket/histogram/{HistogramAggregationBuilder,DateHistogramAggregationBuilder,
//     DateIntervalWrapper,DoubleBounds,LongBounds,AbstractHistogramAggregator,
//     NumericHistogramAggregator,DateHistogramAggregator,InternalHistogram,
//     InternalDateHistogram,RangeHistogramAggregator,
//     DateRangeHistogramAggregator}.java
//   support/MissingValues.java (replaceMissing)
//   bucket/BucketReducer.java, support/ValuesSourceAggregationBuilder.java
//     (declareFields), support/CoreValuesSourceType.java (getFormatter)
//   (and libs/x-content/src/main/java/org/elasticsearch/xcontent/{ObjectParser,
//   support/AbstractXContentParser}.java: field failures, booleanValue, longValue;
//   search/DocValueFormat.java: RAW.parseLong, DateTime.parseLong and format,
//   Decimal.format;
//   index/mapper/MappedFieldType.java: checkNoFormat, checkNoTimeZone;
//   index/mapper/RangeFieldMapper.java: docValueFormat;
//   index/mapper/RangeType.java: doubleValue, decodeRanges)
//
// The `histogram` and `date_histogram` aggregations. A histogram puts each
// value v in the bucket floor((v - offset) / interval) * interval + offset;
// a date histogram puts it in the bucket its Rounding gives (a calendar unit
// or a fixed interval, in a time zone, shifted by the offset; a region's
// daylight saving time transitions as es-data's rounding handles them).
// A doc counts once per distinct bucket. Each shard returns its buckets by
// key ascending, with the empty results of the sub-aggregations when
// min_doc_count is 0 (EmptyBucketInfo). The reduce merges the shards'
// lists through Lucene's PriorityQueue, reduces each key's buckets through
// a BucketReducer (whose AggregatorsReducer HashMap orders the
// sub-aggregations, even for one bucket), drops buckets below
// min_doc_count, fills the gaps (and the extended bounds) with empty
// buckets when it is 0, and orders the result. The first shard result
// leads: its format and its empty-bucket info stand for all.
//
// A number's `format` is a DocValueFormat.Decimal: the keys print in it
// (key_as_string).
//
// With `missing`, a document without values reads the missing value
// (MissingValues.replaceMissing): a histogram its doubleValue, a date
// histogram its longValue.
//
// Over a range field (RangeHistogramAggregator,
// DateRangeHistogramAggregator) each of a doc's ranges, clamped to the
// hard bounds, puts the doc in every bucket from its start's to its end's.
//
// Not ported, each an explicit error: `script`, `value_type`, `missing`
// on a date_nanos field, a range reaching more than 65,536 buckets,
// bounds given as text with a numeric format other than plain decimal
// numbers (DecimalFormat.parse), the SystemV/ time zones,
// date math ("now", "||") in bounds, boolean fields,
// and a result of more buckets than search.max_buckets (65536) allows.

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::segment_writer::sortable_long_to_double;
use es_data::date::{DateFormatter, DateMathError, Resolution};
use es_data::java_fmt::{java_parse_double, JavaNumberError};
use es_data::java_text::DecimalFormat;
use es_data::java_time::TimeZone;
use es_data::rounding::{DateTimeUnit, Rounding};

use super::{
    collect_level, decode_floating, double_to_sortable_long, field_failure, int_value, merge_sorted, nanos_to_millis,
    parse_order, reduce_aggs, reduce_aggs_hashed, terms_buckets, token_name, unsupported, AggKind, AggSpec, Bucket, Format,
    Key, OrderBy, Resolved, ShardAgg, Source, TermsOrder,
};
use super::buckets;
use super::reduced::{self, BucketKey, Reduced};
use crate::dsl::{DslError, FieldTypes};
use crate::json::{java_double, string};

/// DoubleBounds: a histogram's extended or hard bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoubleBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl DoubleBounds {
    fn contain(&self, v: f64) -> bool {
        !(self.max.is_some_and(|m| v > m) || self.min.is_some_and(|m| v < m))
    }

    /// toString: "min--max", an absent bound empty
    fn text(&self) -> String {
        format!("{}--{}", self.min.map(java_double).unwrap_or_default(), self.max.map(java_double).unwrap_or_default())
    }
}

/// One bound of a LongBounds as the request gave it.
#[derive(Debug, Clone, PartialEq)]
pub enum LongBound {
    Long(i64),
    Text(String),
}

/// LongBounds before parseAndValidate: a date histogram's extended or hard
/// bounds as the request gave them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LongBounds {
    pub min: Option<LongBound>,
    pub max: Option<LongBound>,
}

impl LongBounds {
    /// toString of the unparsed bounds: each bound's number or text
    fn text(&self) -> String {
        let one = |b: &Option<LongBound>| match b {
            Some(LongBound::Long(v)) => v.to_string(),
            Some(LongBound::Text(s)) => s.clone(),
            None => String::new(),
        };
        format!("{}--{}", one(&self.min), one(&self.max))
    }
}

/// A `histogram` request.
#[derive(Debug, Clone, PartialEq)]
pub struct HistogramSpec {
    pub interval: f64,
    pub offset: f64,
    pub order: TermsOrder,
    pub keyed: bool,
    pub min_doc_count: i64,
    pub extended: Option<DoubleBounds>,
    pub hard: Option<DoubleBounds>,
    pub format: Option<String>,
    /// the `missing` value, as parsed (missing::parse)
    pub missing: Option<Value>,
}

/// DateIntervalWrapper: no interval yet, a calendar unit or a fixed
/// interval in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DateInterval {
    None,
    Calendar(DateTimeUnit),
    Fixed(i64),
}

/// A `date_histogram` request.
#[derive(Debug, Clone, PartialEq)]
pub struct DateHistogramSpec {
    pub interval: DateInterval,
    pub offset: i64,
    /// the time zone; None: UTC, unset
    pub zone: Option<TimeZone>,
    pub format: Option<String>,
    pub order: TermsOrder,
    pub keyed: bool,
    pub min_doc_count: i64,
    pub extended: Option<LongBounds>,
    pub hard: Option<LongBounds>,
    /// the `missing` value, as parsed (missing::parse)
    pub missing: Option<Value>,
}

/// The DocValueFormat of a histogram's keys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HistFormat {
    Raw,
    /// DocValueFormat.DateTime: a formatter in a time zone
    Date(&'static DateFormatter, TimeZone),
    /// DocValueFormat.Decimal: a java.text.DecimalFormat pattern
    Decimal(&'static DecimalFormat),
}

/// What a histogram's factory resolved (ValuesSourceConfig.resolve and
/// innerBuild): the key format and, for a date histogram, the rounding and
/// the parsed, rounded bounds.
#[derive(Debug, Clone, Copy)]
pub struct Built {
    format: HistFormat,
    rounding: Option<Rounding>,
    extended: Option<(Option<i64>, Option<i64>)>,
    hard: Option<(Option<i64>, Option<i64>)>,
    /// an auto_date_histogram's: whether it collects a single parent
    /// bucket's docs (auto_date_histogram::from_single)
    single: bool,
}

impl Built {
    /// the key format
    pub(super) fn format(&self) -> HistFormat {
        self.format
    }

    /// a date histogram's rounding
    pub(super) fn rounding(&self) -> Option<Rounding> {
        self.rounding
    }

    /// a date histogram's hard bounds, parsed
    pub(super) fn hard(&self) -> Option<(Option<i64>, Option<i64>)> {
        self.hard
    }

    /// an auto_date_histogram's aggregator: FromSingle, else FromMany
    pub(super) fn single(&self) -> bool {
        self.single
    }
}

// ------------------------------------------------------------- parsing

/// ObjectParser's failure for a value of a token the field's ValueType
/// does not take.
pub(super) fn type_failure(ty: &str, field: &str, v: &Value) -> DslError {
    DslError {
        kind: "x_content_parse_exception",
        reason: format!("[{ty}] {field} doesn't support values of type: {}", token_name(v)),
        to_query_cause: None,
        caused_by: Vec::new(),
        exception: None,
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// A setter's IllegalArgumentException under ObjectParser's field failure.
pub(super) fn setter_failure(ty: &str, field: &str, reason: impl Into<String>) -> DslError {
    field_failure(ty, field, vec![("illegal_argument_exception", reason.into())])
}

/// AbstractXContentParser.checkNumericStringLength
fn numeric_length(ty: &str, field: &str, text: &str) -> Result<(), DslError> {
    let len = text.encode_utf16().count();
    if len > 1000 {
        return Err(setter_failure(ty, field, format!("Numeric value length [{len}] exceeds the maximum of [1000]")));
    }
    Ok(())
}

pub(super) fn string_value<'v>(ty: &str, field: &str, v: &'v Value) -> Result<&'v str, DslError> {
    match v {
        Value::String(s) => Ok(s),
        other => Err(type_failure(ty, field, other)),
    }
}

/// declareDouble: XContentParser.doubleValue (a string through
/// Double.parseDouble)
pub(super) fn double_value(ty: &str, field: &str, v: &Value) -> Result<f64, DslError> {
    match v {
        Value::Number(n) => Ok(n.as_f64().expect("a JSON number")),
        Value::String(text) => {
            numeric_length(ty, field, text)?;
            java_parse_double(text).map_err(|e| match e {
                JavaNumberError::Format(m) => field_failure(ty, field, vec![("number_format_exception", m)]),
                JavaNumberError::Unsupported(m) => unsupported(format!("[{ty}] [{field}] given as a {m} is not supported yet")),
            })
        }
        other => Err(type_failure(ty, field, other)),
    }
}

/// declareBoolean: XContentParser.booleanValue (a string through
/// Booleans.parseBoolean, an empty one false)
pub(super) fn bool_value(ty: &str, field: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" || s.is_empty() => Ok(false),
        Value::String(s) => {
            Err(setter_failure(ty, field, format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")))
        }
        other => Err(type_failure(ty, field, other)),
    }
}

/// declareLong: XContentParser.longValue with coercion (a string through
/// toLong, a fraction truncated)
pub(super) fn long_value(ty: &str, field: &str, v: &Value) -> Result<i64, DslError> {
    match v {
        Value::Number(n) => {
            let in_range = match n.as_i64() {
                Some(i) => Some(i),
                None if n.is_u64() => None,
                None => n.as_f64().filter(|f| *f >= i64::MIN as f64 && *f <= i64::MAX as f64).map(|f| f as i64),
            };
            // Jackson's InputCoercionException, rethrown as an
            // XContentParseException (D-0001: without its source location)
            in_range.ok_or_else(|| {
                let m = format!("Numeric value ({n}) out of range of long (-9223372036854775808 - 9223372036854775807)");
                field_failure(ty, field, vec![("x_content_parse_exception", m.clone()), ("input_coercion_exception", m)])
            })
        }
        Value::String(text) => {
            numeric_length(ty, field, text)?;
            es_data::document::to_long(text, true).map_err(|e| setter_failure(ty, field, e.reason))
        }
        other => Err(type_failure(ty, field, other)),
    }
}

/// The default order of a histogram: BucketOrder.key(true)
fn key_asc() -> TermsOrder {
    TermsOrder(vec![(OrderBy::Key, true)])
}

/// ValuesSourceAggregationBuilder's required field set: `field` or
/// `script`.
fn required_field(field: Option<String>) -> Result<String, DslError> {
    field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))
}

/// An option of ValuesSourceAggregationBuilder.declareFields this port
/// does not take, or an unknown one.
fn other_option(ty: &str, key: &str) -> DslError {
    unsupported(format!("[{ty}] option [{key}] is not supported yet"))
}

/// DoubleBounds.PARSER (min and max, each a double or null), then the
/// constructor's checks. The parser builds the bounds when its last
/// constructor argument arrives: inside the second of min and max to be
/// read when both are, after the object otherwise.
fn double_bounds(ty: &str, field: &str, v: &Value) -> Result<DoubleBounds, DslError> {
    let Value::Object(o) = v else { return Err(type_failure(ty, field, v)) };
    let mut b = DoubleBounds { min: None, max: None };
    let both = o.contains_key("min") && o.contains_key("max");
    let last = o.keys().rfind(|k| *k == "min" || *k == "max").cloned().unwrap_or_default();
    let inner = |e: DslError| {
        let mut causes = vec![(e.kind, e.reason)];
        causes.extend(e.caused_by);
        field_failure(ty, field, causes)
    };
    for (k, x) in o {
        let slot = match k.as_str() {
            "min" => &mut b.min,
            "max" => &mut b.max,
            _ => {
                return Err(inner(DslError {
                    kind: "x_content_parse_exception",
                    reason: format!("[double_bounds] unknown field [{k}]"),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                }))
            }
        };
        *slot = match x {
            Value::Null => None,
            _ => Some(double_value("double_bounds", k, x).map_err(inner)?),
        };
    }
    let failure = |m: String| {
        let mut causes = Vec::new();
        if both {
            causes.push(("x_content_parse_exception", format!("[double_bounds] failed to parse field [{last}]")));
        }
        causes.extend([
            ("x_content_parse_exception", "Failed to build [double_bounds] after last required field arrived".into()),
            (
                "illegal_argument_exception",
                "Cannot instantiate an object of org.elasticsearch.search.aggregations.bucket.histogram.DoubleBounds".into(),
            ),
            ("invocation_target_exception", String::new()),
            ("illegal_argument_exception", m),
        ]);
        field_failure(ty, field, causes)
    };
    if let Some(m) = b.min.filter(|m| !m.is_finite()) {
        return Err(failure(format!("min bound must be finite, got: {}", java_double(m))));
    }
    if let Some(m) = b.max.filter(|m| !m.is_finite()) {
        return Err(failure(format!("max bound must be finite, got: {}", java_double(m))));
    }
    if let (Some(lo), Some(hi)) = (b.min, b.max) {
        if hi < lo {
            return Err(failure(format!("max bound [{}] must be greater than min bound [{}]", java_double(hi), java_double(lo))));
        }
    }
    Ok(b)
}

/// LongBounds.PARSER: min and max, each a long, a string or null.
fn long_bounds(ty: &str, field: &str, v: &Value) -> Result<LongBounds, DslError> {
    let Value::Object(o) = v else { return Err(type_failure(ty, field, v)) };
    let mut b = LongBounds::default();
    for (k, x) in o {
        let slot = match k.as_str() {
            "min" => &mut b.min,
            "max" => &mut b.max,
            _ => {
                return Err(field_failure(ty, field, vec![("x_content_parse_exception", format!("[bounds] unknown field [{k}]"))]))
            }
        };
        *slot = match x {
            Value::Null => None,
            Value::String(s) => Some(LongBound::Text(s.clone())),
            Value::Number(n) => match n.as_i64() {
                Some(i) => Some(LongBound::Long(i)),
                None => return Err(unsupported(format!("[{ty}] a [{field}.{k}] of [{n}] is not supported yet"))),
            },
            // ValueType.LONG_OR_NULL
            other => {
                let e = type_failure("bounds", k, other);
                return Err(field_failure(ty, field, vec![(e.kind, e.reason)]));
            }
        };
    }
    Ok(b)
}

/// HistogramAggregationBuilder.PARSER: the fields in the body's order,
/// each setter failing as it is called.
pub(super) fn parse_histogram(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let ty = "histogram";
    let mut spec = HistogramSpec {
        interval: 0.0,
        offset: 0.0,
        order: key_asc(),
        keyed: false,
        min_doc_count: 0,
        extended: None,
        hard: None,
        format: None,
        missing: None,
    };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "format" => spec.format = Some(string_value(ty, k, v)?.to_string()),
            "interval" => {
                let d = double_value(ty, k, v)?;
                if d <= 0.0 {
                    return Err(setter_failure(ty, k, format!("[interval] must be >0 for histogram aggregation [{name}]")));
                }
                spec.interval = d;
            }
            "offset" => spec.offset = double_value(ty, k, v)?,
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "min_doc_count" => spec.min_doc_count = min_doc_count(ty, name, v)?,
            "extended_bounds" => spec.extended = Some(double_bounds(ty, k, v)?),
            "hard_bounds" => spec.hard = Some(double_bounds(ty, k, v)?),
            "order" => spec.order = parse_order(ty, v)?,
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            other => return Err(other_option(ty, other)),
        }
    }
    Ok((AggKind::Histogram(Box::new(spec)), required_field(field)?))
}

fn min_doc_count(ty: &str, name: &str, v: &Value) -> Result<i64, DslError> {
    let n = long_value(ty, "min_doc_count", v)?;
    if n < 0 {
        return Err(setter_failure(
            ty,
            "min_doc_count",
            format!("[minDocCount] must be greater than or equal to 0. Found [{n}] in [{name}]"),
        ));
    }
    Ok(n)
}

/// DateHistogramAggregationBuilder.PARSER
pub(super) fn parse_date_histogram(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let ty = "date_histogram";
    let mut spec = DateHistogramSpec {
        interval: DateInterval::None,
        offset: 0,
        zone: None,
        format: None,
        order: key_asc(),
        keyed: false,
        min_doc_count: 0,
        extended: None,
        hard: None,
        missing: None,
    };
    let mut field = None;
    for (k, v) in b {
        if date_option(ty, k, v, &mut spec)? {
            continue;
        }
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "min_doc_count" => spec.min_doc_count = min_doc_count(ty, name, v)?,
            "extended_bounds" => spec.extended = Some(long_bounds(ty, k, v)?),
            "hard_bounds" => spec.hard = Some(long_bounds(ty, k, v)?),
            "order" => spec.order = parse_order(ty, v)?,
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            other => return Err(other_option(ty, other)),
        }
    }
    Ok((AggKind::DateHistogram(Box::new(spec)), required_field(field)?))
}

/// The fields DateHistogramAggregationBuilder and the composite's
/// DateHistogramValuesSourceBuilder declare alike: format, the
/// DateIntervalWrapper's calendar_interval and fixed_interval, offset and
/// time_zone. Ok(false): `k` is none of them.
pub(super) fn date_option(ty: &str, k: &str, v: &Value, spec: &mut DateHistogramSpec) -> Result<bool, DslError> {
    // DateIntervalWrapper.setIntervalType
    let set_type = |current: DateInterval, calendar: bool, field: &str| -> Result<(), DslError> {
        match (current, calendar) {
            (DateInterval::Fixed(_), true) => {
                Err(setter_failure(ty, field, "Cannot use [calendar_interval] with [fixed_interval] configuration option."))
            }
            (DateInterval::Calendar(_), false) => {
                Err(setter_failure(ty, field, "Cannot use [fixed_interval] with [calendar_interval] configuration option."))
            }
            _ => Ok(()),
        }
    };
    match k {
        "format" => spec.format = Some(string_value(ty, k, v)?.to_string()),
        "calendar_interval" => {
            let text = string_value(ty, k, v)?;
            if text.is_empty() {
                return Err(setter_failure(ty, k, "[interval] must not be null: [date_histogram]"));
            }
            let unit = DateTimeUnit::of_calendar_interval(text).ok_or_else(|| {
                setter_failure(ty, k, format!("The supplied interval [{text}] could not be parsed as a calendar interval."))
            })?;
            set_type(spec.interval, true, k)?;
            spec.interval = DateInterval::Calendar(unit);
        }
        "fixed_interval" => {
            let text = string_value(ty, k, v)?;
            if text.is_empty() {
                return Err(setter_failure(ty, k, "[interval] must not be null: [date_histogram]"));
            }
            set_type(spec.interval, false, k)?;
            let millis = es_index::settings::parse_time_value(text, "date_histogram.fixedInterval")
                .map_err(|e| field_failure(ty, k, vec![(es_kind(&e.error_type), e.reason)]))?;
            spec.interval = DateInterval::Fixed(millis);
        }
        "offset" => {
            spec.offset = match v {
                Value::Number(_) => long_value(ty, k, v)?,
                Value::String(text) => parse_string_offset(text).map_err(|(kind, m)| field_failure(ty, k, vec![(kind, m)]))?,
                other => return Err(type_failure(ty, k, other)),
            }
        }
        "time_zone" => spec.zone = Some(parse_zone(ty, k, v)?),
        _ => return Ok(false),
    }
    Ok(true)
}

/// The aggregation's `time_zone`: ZoneId.of a string (an offset, a
/// fixed id or a region of the tz database), ZoneOffset.ofHours a number
pub(super) fn parse_zone(ty: &str, k: &str, v: &Value) -> Result<TimeZone, DslError> {
    Ok(match v {
        Value::String(text) => match TimeZone::of(text) {
            Some(zone) => zone,
            // the SystemV/ zones the JDK still offers
            None if text.starts_with("SystemV/") => {
                return Err(unsupported(format!("[{ty}] the [time_zone] [{text}] is not supported yet")));
            }
            // ZoneRegion.ofId: a region id the tz database does not have
            None if es_data::java_time::is_region_id(text) => {
                return Err(field_failure(
                    ty,
                    k,
                    vec![("zone_rules_exception", format!("Unknown time-zone ID: {text}"))],
                ));
            }
            None => return Err(unsupported(format!("[{ty}] the invalid [time_zone] [{text}] is not supported yet"))),
        },
        Value::Number(_) => {
            // ZoneOffset.ofHours(intValue)
            let hours = int_value(ty, k, v)?;
            if !(-18..=18).contains(&hours) {
                return Err(field_failure(
                    ty,
                    k,
                    vec![(
                        "date_time_exception",
                        format!("Zone offset hours not in valid range: value {hours} is not in the range -18 to 18"),
                    )],
                ));
            }
            TimeZone::Fixed(hours * 3600)
        }
        other => return Err(type_failure(ty, k, other)),
    })
}

/// An EsException's type as the static name a DslError cause carries.
fn es_kind(t: &str) -> &'static str {
    match t {
        "illegal_argument_exception" => "illegal_argument_exception",
        "parse_exception" => "parse_exception",
        "number_format_exception" => "number_format_exception",
        _ => "exception",
    }
}

/// DateHistogramAggregationBuilder.parseStringOffset: a leading '-'
/// negates the time value, a leading '+' is skipped.
fn parse_string_offset(text: &str) -> Result<i64, (&'static str, String)> {
    let setting = "DateHistogramAggregationBuilder.parseOffset";
    let parse = |s: &str| es_index::settings::parse_time_value(s, setting).map_err(|e| (es_kind(&e.error_type), e.reason));
    match text.chars().next() {
        None => Err(("string_index_out_of_bounds_exception", "Index 0 out of bounds for length 0".into())),
        Some('-') => Ok(parse(&text[1..])?.wrapping_neg()),
        Some('+') => parse(&text[1..]),
        Some(_) => parse(text),
    }
}

// ------------------------------------------------- the factory's checks

/// The factory build of a histogram (after its values source resolved):
/// the key format, the rounding and bounds of a date histogram, and their
/// checks. None for other aggregations.
pub(super) fn build(spec: &AggSpec, source: Source, types: &FieldTypes, ancestors: &[&AggKind]) -> Result<Option<Built>, DslError> {
    match &spec.kind {
        AggKind::Histogram(h) => {
            let format = numeric_format(spec, source, types, h.format.as_deref(), None)?;
            if let (Some(hard), Some(ext)) = (h.hard, h.extended) {
                let outside = matches!((hard.max, ext.max), (Some(a), Some(b)) if a < b)
                    || matches!((hard.min, ext.min), (Some(a), Some(b)) if a > b);
                if outside {
                    let shown = |b: Option<f64>| b.map_or_else(|| "null".to_string(), java_double);
                    return Err(iae(format!(
                        "Extended bounds have to be inside hard bounds, hard bounds: [{}], extended bounds: [{}--{}]",
                        hard.text(),
                        shown(ext.min),
                        shown(ext.max)
                    )));
                }
            }
            // RangeHistogramAggregator's constructor
            if let Source::Range(ty @ es_data::range::RangeType::Ip, _) = source {
                return Err(iae(format!("Expected numeric range type but found non-numeric range [{}]", ty.name())));
            }
            Ok(Some(Built { format, rounding: None, extended: None, hard: None, single: true }))
        }
        AggKind::DateHistogram(d) => {
            let format = numeric_format(spec, source, types, d.format.as_deref(), Some(d.zone))?;
            let zone = d.zone.unwrap_or(TimeZone::UTC);
            // DateIntervalWrapper.createRounding
            let rounding = match d.interval {
                DateInterval::None => return Err(iae("Invalid interval specified, must be non-null and non-empty")),
                DateInterval::Calendar(unit) => Rounding::of_unit(unit, zone, d.offset),
                DateInterval::Fixed(ms) => Rounding::of_interval(ms, zone, d.offset).map_err(iae)?,
            };
            let parse = |b: &LongBounds, what: &str| -> Result<(Option<i64>, Option<i64>), DslError> {
                let one = |x: &Option<LongBound>| -> Result<Option<i64>, DslError> {
                    match x {
                        None => Ok(None),
                        Some(LongBound::Long(v)) => Ok(Some(*v)),
                        Some(LongBound::Text(s)) => parse_long(format, s).map(Some),
                    }
                };
                let (min, max) = (one(&b.min)?, one(&b.max)?);
                if let (Some(lo), Some(hi)) = (min, max) {
                    if lo > hi {
                        return Err(iae(format!(
                            "[{what}.min][{lo}] cannot be greater than [{what}.max][{hi}] for histogram aggregation [{}]",
                            spec.name
                        )));
                    }
                }
                let plain = rounding.without_offset();
                let round = |v: Option<i64>| v.map(|v| plain.round(v)).transpose().map_err(iae);
                Ok((round(min)?, round(max)?))
            };
            let extended = d.extended.as_ref().map(|b| parse(b, "extended_bounds")).transpose()?;
            let hard = d.hard.as_ref().map(|b| parse(b, "hard_bounds")).transpose()?;
            if let (Some(ext), Some(hb)) = (extended, hard) {
                let outside = matches!((ext.1, hb.1), (Some(a), Some(b)) if a > b)
                    || matches!((ext.0, hb.0), (Some(a), Some(b)) if a < b);
                if outside {
                    return Err(iae(format!(
                        "Extended bounds have to be inside hard bounds, hard bounds: [{}], extended bounds: [{}]",
                        d.hard.as_ref().expect("hard").text(),
                        d.extended.as_ref().expect("extended").text()
                    )));
                }
            }
            // DateRangeHistogramAggregator's constructor
            if let Source::Range(ty, _) = source {
                if ty != es_data::range::RangeType::Date {
                    return Err(iae(format!("Expected date range type but found range type [{}]", ty.name())));
                }
            }
            Ok(Some(Built { format, rounding: Some(rounding), extended, hard, single: true }))
        }
        // AutoDateHistogramAggregationBuilder.innerBuild: after the values
        // source config (and its format) resolved
        AggKind::AutoDateHistogram(a) => {
            let format = numeric_format(spec, source, types, a.format.as_deref(), Some(a.zone))?;
            super::auto_date_histogram::check_buckets(a)?;
            let single = super::auto_date_histogram::from_single(ancestors);
            Ok(Some(Built { format, rounding: None, extended: None, hard: None, single }))
        }
        // VariableWidthHistogramAggregationBuilder.innerBuild, after the
        // values source config (its format; a numeric default type)
        AggKind::VariableWidthHistogram(v) => {
            let zone = if matches!(source, Source::Unmapped) { None } else { v.zone.map(Some) };
            let format = numeric_format(spec, source, types, v.format.as_deref(), zone)?;
            super::variable_width_histogram::check(spec, v, types)?;
            super::variable_width_histogram::under_nested_check(spec, ancestors)?;
            let single = super::auto_date_histogram::from_single(ancestors);
            Ok(Some(Built { format, rounding: None, extended: None, hard: None, single }))
        }
        _ => Ok(None),
    }
}

/// The key format the values source config resolves: a date field's
/// DocValueFormat.DateTime (its formatter, or the `format` pattern in its
/// locale; at the time zone, else UTC); a number's RAW; an unmapped
/// field's that of the aggregation's default values source type (DATE for
/// a date histogram, NUMERIC for a histogram). `zone`: Some for a date
/// histogram, holding its time zone if set.
pub(super) fn numeric_format(
    spec: &AggSpec,
    source: Source,
    types: &FieldTypes,
    pattern: Option<&str>,
    zone: Option<Option<TimeZone>>,
) -> Result<HistFormat, DslError> {
    let with_pattern = |p: &str, locale| match es_data::date::mapped_formatter(p, locale) {
        Ok(f) => Ok(f),
        Err(es_data::date::FormatError::Invalid(m, _)) => Err(iae(m)),
        Err(es_data::date::FormatError::Unsupported(m)) => Err(unsupported(m)),
    };
    let offset = zone.flatten().unwrap_or(TimeZone::UTC);
    let decimal = |p: &str| match super::decimal_format(p)? {
        Format::Decimal(f) => Ok(HistFormat::Decimal(f)),
        _ => unreachable!("a decimal format"),
    };
    match source {
        Source::Long { format: Format::Date(f), .. } => {
            let f = match pattern {
                Some(p) => with_pattern(p, f.locale())?,
                None => f,
            };
            Ok(HistFormat::Date(f, offset))
        }
        Source::Unmapped if zone.is_some() => {
            let f = match pattern {
                Some(p) => with_pattern(p, es_data::java_time::Locale::Root)?,
                None => es_data::date::default_formatter(),
            };
            Ok(HistFormat::Date(f, offset))
        }
        Source::Unmapped => match pattern {
            Some(p) => decimal(p),
            None => Ok(HistFormat::Raw),
        },
        // RangeFieldType.docValueFormat: a date range's DateTime (its
        // formatter, or the pattern in its locale; at the time zone, else
        // UTC); any other range's checkNoFormat and checkNoTimeZone, then RAW
        Source::Range(es_data::range::RangeType::Date, f) => {
            let f = match pattern {
                Some(p) => with_pattern(p, f.locale())?,
                None => f,
            };
            Ok(HistFormat::Date(f, offset))
        }
        Source::Range(ty, _) => {
            let refused = |what: &str| iae(format!("Field [{}] of type [{}] does not support custom {what}", spec.field, ty.name()));
            if pattern.is_some() {
                return Err(refused("formats"));
            }
            if zone.flatten().is_some() {
                return Err(refused("time zones"));
            }
            Ok(HistFormat::Raw)
        }
        _ => {
            // NumberFieldType.docValueFormat: checkNoTimeZone, then RAW or
            // a DocValueFormat.Decimal
            if zone.flatten().is_some() {
                let type_name = types.mapped(&spec.field).map_or("long", |m| m.type_name);
                return Err(iae(format!("Field [{}] of type [{type_name}] does not support custom time zones", spec.field)));
            }
            match pattern {
                Some(p) => decimal(p),
                None => Ok(HistFormat::Raw),
            }
        }
    }
}

/// DocValueFormat.Decimal.parseDouble: DecimalFormat.parse of a plain
/// decimal text; any other text an explicit error
pub(super) fn decimal_parse(f: &DecimalFormat, text: &str) -> Result<f64, DslError> {
    f.parse_plain(text).ok_or_else(|| {
        unsupported(format!(
            "a value [{text}] given as text with a numeric [format] (DecimalFormat.parse) other than a plain decimal number is not supported yet"
        ))
    })
}

/// DocValueFormat.parseLong (roundUp false) of a bound given as text: a
/// date through the format's parser at its time zone; RAW through
/// Long.parseLong, else Double.parseDouble floored and rounded.
pub(super) fn parse_long(format: HistFormat, text: &str) -> Result<i64, DslError> {
    match format {
        // DocValueFormat.Decimal.parseLong: DecimalFormat.parse, floored,
        // Math.round (saturating)
        HistFormat::Decimal(f) => Ok(decimal_parse(f, text)?.floor() as i64),
        HistFormat::Date(f, zone) => {
            if text.starts_with("now") || text.contains("||") {
                return Err(unsupported(format!("date math [{text}] is not supported yet")));
            }
            f.parse_date_math_in(text, false, Resolution::Milliseconds, zone).map_err(|e| match e {
                DateMathError::Parse(reason, _) => DslError {
                    kind: "parse_exception",
                    reason,
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                },
                DateMathError::Convert(e) => iae(e.message()),
                DateMathError::Unsupported(m) => unsupported(m),
            })
        }
        HistFormat::Raw => {
            let digits_from = usize::from(text.starts_with(['-', '+']));
            if text.len() > digits_from && text[digits_from..].bytes().all(|c| c.is_ascii_digit()) {
                if let Ok(v) = text.strip_prefix('+').unwrap_or(text).parse::<i64>() {
                    return Ok(v);
                }
            }
            let d = java_parse_double(text).map_err(|e| match e {
                JavaNumberError::Format(m) => DslError {
                    kind: "number_format_exception",
                    reason: m,
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                },
                JavaNumberError::Unsupported(m) => unsupported(format!("a bound given as a {m} is not supported yet")),
            })?;
            // Math.round(Math.floor(d)): NaN 0, saturating
            Ok(d.floor() as i64)
        }
    }
}

/// The checks of aggregator creation, after every factory is built:
/// VariableWidthHistogramAggregatorFactory's cardinality (before the
/// aggregator and its sub-aggregators exist), AbstractHistogramAggregator's
/// interval (its sub-aggregators are created first, in its super
/// constructor).
/// (`resolved`: the factories, when built)
pub(super) fn creation_checks(specs: &[AggSpec], resolved: &[Resolved]) -> Result<(), DslError> {
    for (i, spec) in specs.iter().enumerate() {
        let r = resolved.get(i);
        if let (AggKind::VariableWidthHistogram(_), Some(r)) = (&spec.kind, r) {
            super::variable_width_histogram::creation_check(r)?;
        }
        creation_checks(&spec.subs, r.map_or(&[][..], |r| &r.subs))?;
        if let AggKind::Histogram(h) = &spec.kind {
            if h.interval <= 0.0 {
                return Err(iae(format!("interval must be positive, got: {}", java_double(h.interval))));
            }
        }
    }
    Ok(())
}

// ----------------------------------------------------------- collection

/// A histogram's shard result: its buckets by key ascending, each holding
/// the docs with a value in it; the sub-aggregations' empty results when
/// min_doc_count is 0.
pub(super) fn collect_histogram(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let built = r.histogram.expect("a histogram's factory");
    let leaves = reader.leaves.len();
    let mut keyed: Vec<Vec<(i32, i64, u64)>> = Vec::with_capacity(leaves);
    let min_doc_count = match &spec.kind {
        AggKind::Histogram(h) => h.min_doc_count,
        AggKind::DateHistogram(d) => d.min_doc_count,
        _ => unreachable!("a histogram"),
    };
    let missing = missing_value(spec, r.source, built.format)?;
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let mut pairs = Vec::new();
        if let Source::Range(ty, _) = r.source {
            collect_ranges(leaf, docs, spec, ty, &built, &mut pairs)?;
            keyed.push(pairs);
            continue;
        }
        let values = match r.source {
            Source::Unmapped => None,
            _ => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(super::internal)?,
        };
        if values.is_some() || missing.is_some() {
            let doc_counts = super::DocCounts::load(leaf).map_err(super::internal)?;
            for &d in docs {
                let n = doc_counts.of(d);
                let raw: &[i64] = values.as_ref().map_or(&[], |v| v[d as usize].as_slice());
                match &spec.kind {
                    AggKind::Histogram(h) => {
                        // NumericHistogramAggregator: a doc's values in
                        // order, a repeat of the previous key skipped
                        let mut previous = f64::NEG_INFINITY;
                        let doubles: Vec<f64> = match missing {
                            Some(m) if raw.is_empty() => vec![m.double],
                            _ => raw.iter().map(|&v| double_of(r.source, v)).collect::<Result<_, _>>()?,
                        };
                        for x in doubles {
                            let key = ((x - h.offset) / h.interval).floor();
                            if key == previous {
                                continue;
                            }
                            let bucket = key * h.interval + h.offset;
                            if h.hard.is_none_or(|b| b.contain(bucket)) {
                                pairs.push((d, double_to_sortable_long(bucket), n));
                            }
                            previous = key;
                        }
                    }
                    AggKind::DateHistogram(_) => {
                        // DateHistogramAggregator: the long values rounded
                        let rounding = built.rounding.expect("a date histogram's rounding");
                        let mut previous = i64::MIN;
                        let longs: Vec<i64> = match missing {
                            Some(m) if raw.is_empty() => vec![m.long],
                            _ => raw.iter().map(|&v| long_of(r.source, v)).collect::<Result<_, _>>()?,
                        };
                        for v in longs {
                            let rounded = rounding.round(v).map_err(iae)?;
                            if rounded == previous {
                                continue;
                            }
                            // LongBounds.contain: min <= v < max
                            let inside = built.hard.is_none_or(|(lo, hi)| {
                                !(hi.is_some_and(|m| rounded >= m) || lo.is_some_and(|m| rounded < m))
                            });
                            if inside {
                                pairs.push((d, rounded, n));
                            }
                            previous = rounded;
                        }
                    }
                    _ => unreachable!("a histogram"),
                }
            }
        }
        keyed.push(pairs);
    }
    let order = key_asc();
    let thresholds = super::Thresholds { shard_size: usize::MAX, shard_min: 0, order: &order, below_min_uncounted: false };
    let (buckets, _) = terms_buckets(reader, keyed, Vec::new(), spec, r, types, &thresholds)?;
    // EmptyBucketInfo: buildEmptySubAggregations
    let empty = if min_doc_count == 0 {
        // (built as empty aggregations, not as owning buckets)
        let _not_owning = super::profile::Suspend::new();
        let mut empty = collect_level(reader, &vec![Vec::new(); leaves], &spec.subs, &r.subs, types, super::Top::default())?;
        super::empty_scripted_metrics(&spec.subs, &mut empty);
        Some(empty)
    } else {
        None
    };
    Ok(ShardAgg::Histogram { format: built.format, buckets, empty, bounds: built.extended })
}

/// The most buckets one range of a document may reach before the
/// collection refuses it (search.max_buckets' default): the buckets of an
/// unbounded range are counted only once collected.
const MAX_RANGE_BUCKETS: usize = 65_536;

/// RangeHistogramAggregator and DateRangeHistogramAggregator: each of a
/// document's ranges (decoded in order of their starts), clamped to the
/// hard bounds, puts the doc in every bucket from the one of its start to
/// the one of its end, those an earlier range reached skipped.
fn collect_ranges(
    leaf: &core_codec_lucene::reader::Leaf,
    docs: &[i32],
    spec: &AggSpec,
    ty: es_data::range::RangeType,
    built: &Built,
    pairs: &mut Vec<(i32, i64, u64)>,
) -> Result<(), DslError> {
    use es_data::range::Bound;
    if docs.is_empty() {
        return Ok(());
    }
    let Some(values) = leaf.seg.binary_dv_by_doc(&spec.field).map_err(super::internal)? else { return Ok(()) };
    let doc_counts = super::DocCounts::load(leaf).map_err(super::internal)?;
    let too_many = || {
        unsupported(format!(
            "[{}] aggregation [{}] over a range that reaches more than {MAX_RANGE_BUCKETS} buckets is not supported yet",
            spec.kind.name(),
            spec.name
        ))
    };
    for &d in docs {
        let Some(bytes) = &values[d as usize] else { continue };
        let n = doc_counts.of(d);
        let ranges = es_data::range::decode_ranges(ty, bytes).map_err(|e| super::internal(e.into()))?;
        match &spec.kind {
            AggKind::Histogram(h) => {
                // RangeType.doubleValue
                let double = |b: Bound| match b {
                    Bound::Int(v) => f64::from(v),
                    Bound::Long(v) => v as f64,
                    Bound::Float(v) => f64::from(v),
                    Bound::Double(v) => v,
                    Bound::Ip(_) => unreachable!("the constructor refuses an ip_range"),
                };
                let mut previous = f64::NEG_INFINITY;
                for range in ranges {
                    let (mut from, mut to) = (double(range.from), double(range.to));
                    if let Some(min) = h.hard.and_then(|b| b.min) {
                        from = from.max(min);
                    }
                    if let Some(max) = h.hard.and_then(|b| b.max) {
                        to = to.min(max);
                    }
                    let start = ((from - h.offset) / h.interval).floor();
                    let end = ((to - h.offset) / h.interval).floor();
                    if end - start.max(previous) >= MAX_RANGE_BUCKETS as f64 {
                        return Err(too_many());
                    }
                    let mut key = start.max(previous);
                    while key <= end {
                        if key != previous {
                            pairs.push((d, double_to_sortable_long(key * h.interval + h.offset), n));
                        }
                        key += 1.0;
                    }
                    if end > previous {
                        previous = end;
                    }
                }
            }
            AggKind::DateHistogram(_) => {
                let rounding = built.rounding.expect("a date histogram's rounding");
                let long = |b: Bound| match b {
                    Bound::Long(v) => v,
                    _ => unreachable!("the constructor refuses a range other than a date_range"),
                };
                let mut previous = i64::MIN;
                for range in ranges {
                    let (mut from, mut to) = (long(range.from), long(range.to));
                    if let Some((lo, hi)) = built.hard {
                        if let Some(min) = lo {
                            from = from.max(min);
                        }
                        if let Some(max) = hi {
                            to = to.min(max);
                        }
                    }
                    let start = rounding.round(from).map_err(iae)?;
                    let end = rounding.round(to).map_err(iae)?;
                    let mut key = start.max(previous);
                    let mut reached = 0usize;
                    while key <= end {
                        if key != previous {
                            reached += 1;
                            if reached > MAX_RANGE_BUCKETS {
                                return Err(too_many());
                            }
                            pairs.push((d, key, n));
                        }
                        let next = rounding.next_rounding_value(key).map_err(iae)?;
                        if next <= key {
                            break;
                        }
                        key = next;
                    }
                    if end > previous {
                        previous = end;
                    }
                }
            }
            _ => unreachable!("a histogram"),
        }
    }
    Ok(())
}

/// The `missing` value of a histogram or date histogram as its numeric
/// source's replaceMissing reads it: a number as given, a text through
/// the config's format (a date's parser in its time zone, a Decimal
/// format, else RAW).
fn missing_value(spec: &AggSpec, source: Source, format: HistFormat) -> Result<Option<super::missing::Number>, DslError> {
    let missing = match &spec.kind {
        AggKind::Histogram(h) => h.missing.as_ref(),
        AggKind::DateHistogram(d) => d.missing.as_ref(),
        _ => None,
    };
    let Some(v) = missing else { return Ok(None) };
    // RANGE.replaceMissing
    if let Source::Range(..) = source {
        return Err(iae("Can't apply missing values on a class org.elasticsearch.search.aggregations.support.ValuesSource$Range"));
    }
    if matches!(source, Source::Long { nanos: true, .. }) {
        return Err(unsupported(format!("[{}] option [missing] on a date_nanos field is not supported yet", spec.name)));
    }
    let format = match format {
        // DocValueFormat.DateTime.parseLong: the parser in the format's
        // time zone
        HistFormat::Date(f, zone) => {
            if let Value::String(text) = v {
                let millis = crate::dsl::parse_date_in_zone(f, text, false, Resolution::Milliseconds, zone, None)?;
                return Ok(Some(super::missing::Number { long: millis, double: millis as f64 }));
            }
            Format::Date(f)
        }
        HistFormat::Decimal(f) => Format::Decimal(f),
        HistFormat::Raw => Format::Raw,
    };
    super::missing::number(v, format).map(Some)
}

/// A value of a numeric values source as a double
/// (SortedNumericDoubleValues): a date_nanos value in milliseconds.
pub(super) fn double_of(source: Source, v: i64) -> Result<f64, DslError> {
    Ok(match source {
        Source::Long { nanos: true, .. } => nanos_to_millis(v)? as f64,
        Source::Long { .. } => v as f64,
        Source::Double(t) => decode_floating(t, v),
        _ => unreachable!("a numeric source"),
    })
}

/// A value of a numeric values source as a long (SortedNumericLongValues):
/// a floating point value cast as Java's (long) does.
pub(super) fn long_of(source: Source, v: i64) -> Result<i64, DslError> {
    Ok(match source {
        Source::Long { nanos: true, .. } => nanos_to_millis(v)?,
        Source::Long { .. } => v,
        Source::Double(t) => decode_floating(t, v) as i64,
        _ => unreachable!("a numeric source"),
    })
}

// --------------------------------------------------------------- reduce

/// InternalHistogram and InternalDateHistogram's leader reducer, final.
pub(super) fn reduce_histogram(spec: &AggSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    type Parts<'a> = (HistFormat, &'a [Bucket<i64>], Option<&'a [ShardAgg]>, Option<(Option<i64>, Option<i64>)>);
    fn parts(a: &ShardAgg) -> Parts<'_> {
        match a {
            ShardAgg::Histogram { format, buckets, empty, bounds } => (*format, buckets, empty.as_deref(), *bounds),
            _ => unreachable!("a histogram's shard results are histograms"),
        }
    }
    let (order, keyed, min_doc_count) = match &spec.kind {
        AggKind::Histogram(h) => (&h.order, h.keyed, h.min_doc_count),
        AggKind::DateHistogram(d) => (&d.order, d.keyed, d.min_doc_count),
        _ => unreachable!("a histogram"),
    };
    let double = matches!(spec.kind, AggKind::Histogram(_));
    // the first result leads
    let (format, _, empty, bounds) = parts(aggs[0]);
    let lists: Vec<Vec<(Key, (u64, &[ShardAgg]))>> = aggs
        .iter()
        .map(|a| parts(a).1.iter().map(|b| (Key::Long(b.key), (b.count, b.subs.as_slice()))).collect())
        .collect();
    // reduceBuckets: the merge by key, each key's buckets through a
    // BucketReducer, kept when they reach min_doc_count
    let mut buckets: Vec<(i64, u64, Vec<Reduced>)> = Vec::new();
    for (k, held) in merge_sorted(&lists, false) {
        let Key::Long(key) = k else { unreachable!("long keys") };
        let count: u64 = held.iter().map(|(c, _)| c).sum();
        let sub_lists: Vec<&[ShardAgg]> = held.into_iter().map(|(_, subs)| subs).collect();
        let subs = reduce_aggs_hashed(&spec.subs, &sub_lists)?;
        // a bucket counts when kept; one dropped takes back what its
        // reduce counted
        if count >= min_doc_count as u64 {
            buckets::consume(1)?;
            buckets.push((key, count, subs));
        } else {
            buckets::consume(-buckets::count_inner(&subs))?;
        }
    }
    if min_doc_count == 0 {
        let keys: Vec<i64> = buckets.iter().map(|b| b.0).collect();
        // addEmptyBuckets: the empty buckets planned are counted as they
        // are planned, by REPORT_EMPTY_EVERY, then the rest
        let filled = match &spec.kind {
            AggKind::Histogram(h) => empty_double_keys(h, &keys)?,
            AggKind::DateHistogram(d) => {
                let rounding = match d.interval {
                    DateInterval::Calendar(unit) => Rounding::of_unit(unit, d.zone.unwrap_or(TimeZone::UTC), 0),
                    DateInterval::Fixed(ms) => Rounding::of_interval(ms, d.zone.unwrap_or(TimeZone::UTC), 0).map_err(iae)?,
                    DateInterval::None => unreachable!("built"),
                };
                empty_long_keys(rounding, d.offset, bounds, &keys)?
            }
            _ => unreachable!("a histogram"),
        };
        buckets::consume(filled.len() as i64 % buckets::REPORT_EMPTY_EVERY)?;
        // then the empty buckets' sub-aggregations, reduced once, and the
        // empty buckets counted again (by REPORT_EMPTY_EVERY only) as made
        let empty_subs = match empty {
            Some(list) => reduce_aggs(&spec.subs, &[list])?,
            None => Vec::new(),
        };
        for _ in 0..filled.len() as i64 / buckets::REPORT_EMPTY_EVERY {
            buckets::consume(buckets::REPORT_EMPTY_EVERY)?;
        }
        // the empty keys, in order, merged between the buckets
        let mut all = Vec::with_capacity(buckets.len() + filled.len());
        let mut it = buckets.into_iter().peekable();
        for key in filled {
            // (histogram keys as sortable longs order as Double.compare)
            while let Some(b) = it.next_if(|b| b.0 < key) {
                all.push(b);
            }
            all.push((key, 0, empty_subs.clone()));
        }
        all.extend(it);
        buckets = all;
    }
    if order.0[0] == (OrderBy::Key, false) {
        buckets.reverse();
    } else if order.has_paths() {
        // the reduced sub-aggregations' sort values
        let mut valued = Vec::with_capacity(buckets.len());
        for b in buckets {
            let values = super::order::sort_values(order, &b.2)?;
            valued.push((b, values));
        }
        valued.sort_by(|a, b| order.compare_with((&a.0 .0, a.0 .1, &a.1), (&b.0 .0, b.0 .1, &b.1), false));
        buckets = valued.into_iter().map(|(b, _)| b).collect();
    } else if order.0[0] != (OrderBy::Key, true) {
        buckets.sort_by(|a, b| order.compare((&a.0, a.1), (&b.0, b.1)));
    }
    let mut shown = Vec::with_capacity(buckets.len());
    for (key, count, subs) in buckets {
        let (key_json, key_text) = if double {
            let k = sortable_long_to_double(key);
            let text = match format {
                HistFormat::Raw => java_double(k),
                // DocValueFormat.DateTime.format(double): the value cast to a long
                HistFormat::Date(f, zone) => date_text(f, k as i64, zone)?,
                HistFormat::Decimal(f) => f.format_double(k),
            };
            (if k.is_finite() { java_double(k) } else { string(&java_double(k)) }, text)
        } else {
            let text = match format {
                HistFormat::Raw => key.to_string(),
                HistFormat::Date(f, zone) => date_text(f, key, zone)?,
                HistFormat::Decimal(f) => f.format_long(key),
            };
            (key.to_string(), text)
        };
        // InternalHistogram and InternalDateHistogram.finalizeSampling
        let count = super::random_sampler::up(count);
        let mut fields = String::new();
        if format != HistFormat::Raw {
            fields.push_str(&format!(r#""key_as_string":{},"#, string(&key_text)));
        }
        fields.push_str(&format!(r#""key":{key_json},"doc_count":{count}"#));
        // getKey: a Double, or a ZonedDateTime
        let bucket_key = if double { BucketKey::Double(sortable_long_to_double(key)) } else { BucketKey::Date(key) };
        shown.push(reduced::Bucket { name: None, key_text, key: bucket_key, doc_count: count, fields, aggs: subs });
    }
    let (ty, class) = if double { ("histogram", "InternalHistogram") } else { ("date_histogram", "InternalDateHistogram") };
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty,
        body: reduced::Body::Multi(reduced::Multi {
            class,
            head: String::new(),
            tail: String::new(),
            keyed,
            histogram: Some(reduced::Histogram { min_doc_count: min_doc_count as u64 }),
            buckets: shown,
        }),
    })
}

/// DocValueFormat.DateTime.format(long): the instant at the zone,
/// printed.
pub(super) fn date_text(f: &DateFormatter, millis: i64, zone: TimeZone) -> Result<String, DslError> {
    f.format_millis_in(millis, zone)
        .map_err(|_| iae(format!("Failed formatting value [{millis}] as date with pattern [{}]", f.pattern())))
}

/// The empty-bucket planner's counter: every REPORT_EMPTY_EVERY keys
/// planned are counted against search.max_buckets before more are.
fn plan_empty<T>(key: T, out: &mut Vec<T>) -> Result<(), DslError> {
    out.push(key);
    if out.len() as i64 % buckets::REPORT_EMPTY_EVERY == 0 {
        buckets::consume(buckets::REPORT_EMPTY_EVERY)?;
    }
    Ok(())
}

/// InternalHistogram.iterateEmptyBuckets: the keys of the empty buckets
/// (as sortable longs), before, between and after the buckets' keys.
fn empty_double_keys(h: &HistogramSpec, keys: &[i64]) -> Result<Vec<i64>, DslError> {
    let round = |key: f64| ((key - h.offset) / h.interval).floor() * h.interval + h.offset;
    let next = |key: f64| round(key + h.interval + h.interval / 2.0);
    let min_bound = h.extended.and_then(|b| b.min).unwrap_or(f64::INFINITY);
    let max_bound = h.extended.and_then(|b| b.max).unwrap_or(f64::NEG_INFINITY);
    let mut out = Vec::new();
    let emit = |key: f64, out: &mut Vec<i64>| plan_empty(double_to_sortable_long(key), out);
    let as_double = |k: i64| sortable_long_to_double(k);
    if keys.is_empty() {
        let mut key = round(min_bound);
        while key <= max_bound {
            emit(key, &mut out)?;
            key = next(key);
        }
        return Ok(out);
    }
    let first = as_double(keys[0]);
    if min_bound.is_finite() {
        let mut key = round(min_bound);
        while key < first {
            emit(key, &mut out)?;
            key = next(key);
        }
    }
    for pair in keys.windows(2) {
        let (last, following) = (as_double(pair[0]), as_double(pair[1]));
        let mut key = next(last);
        while key < following {
            emit(key, &mut out)?;
            key = next(key);
        }
    }
    let mut key = next(as_double(*keys.last().expect("not empty")));
    while key <= max_bound {
        emit(key, &mut out)?;
        key = next(key);
    }
    Ok(out)
}

/// InternalDateHistogram.iterateEmptyBuckets with the rounding without
/// its offset (nextKey: the next rounding value of key - offset, plus
/// offset) and the shard's rounded extended bounds.
fn empty_long_keys(
    rounding: Rounding,
    offset: i64,
    bounds: Option<(Option<i64>, Option<i64>)>,
    keys: &[i64],
) -> Result<Vec<i64>, DslError> {
    let next = |key: i64| -> Result<i64, DslError> {
        Ok(rounding.next_rounding_value(key.wrapping_sub(offset)).map_err(iae)?.wrapping_add(offset))
    };
    let mut out = Vec::new();
    let emit = |key: i64, out: &mut Vec<i64>| plan_empty(key, out);
    if let Some((min, max)) = bounds {
        match keys.first() {
            None => {
                if let (Some(min), Some(max)) = (min, max) {
                    let (mut key, max) = (min.wrapping_add(offset), max.wrapping_add(offset));
                    while key <= max {
                        emit(key, &mut out)?;
                        key = next(key)?;
                    }
                }
            }
            Some(&first) => {
                if let Some(min) = min {
                    let mut key = min.wrapping_add(offset);
                    while key < first {
                        emit(key, &mut out)?;
                        key = next(key)?;
                    }
                }
            }
        }
    }
    for pair in keys.windows(2) {
        let mut key = next(pair[0])?;
        while key < pair[1] {
            emit(key, &mut out)?;
            key = next(key)?;
        }
    }
    if let (Some((_, Some(max))), Some(&last)) = (bounds, keys.last()) {
        let max = max.wrapping_add(offset);
        if max > last {
            let mut key = next(last)?;
            while key <= max {
                emit(key, &mut out)?;
                key = next(key)?;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(v: Value) -> HistogramSpec {
        match parse_histogram("h", v.as_object().expect("an object")).expect("parses").0 {
            AggKind::Histogram(h) => *h,
            _ => unreachable!(),
        }
    }

    #[test]
    fn missing_is_kept_as_given() {
        assert_eq!(spec(json!({"field": "n", "interval": 5, "missing": 0})).missing, Some(json!(0)));
        let e = parse_histogram("h", json!({"field": "n", "interval": 5, "missing": null}).as_object().expect("an object"));
        assert!(e.is_err());
    }

    #[test]
    fn histogram_options_fail_as_their_setters_do() {
        let err = |v: Value| parse_histogram("h", v.as_object().expect("an object")).err().expect("fails");
        let e = err(json!({"field": "n", "interval": 0}));
        assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", "[histogram] failed to parse field [interval]"));
        assert_eq!(e.caused_by[0].1, "[interval] must be >0 for histogram aggregation [h]");
        let e = err(json!({"field": "n", "interval": 5, "min_doc_count": -1}));
        assert_eq!(e.caused_by[0].1, "[minDocCount] must be greater than or equal to 0. Found [-1] in [h]");
        let e = err(json!({"interval": 5}));
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "Required one of fields [field, script], but none were specified."));
        let e = err(json!({"field": "n", "interval": 5, "extended_bounds": {"min": 10, "max": 0}}));
        assert_eq!(e.caused_by[0].1, "[double_bounds] failed to parse field [max]");
        assert_eq!(e.caused_by.last().expect("a cause").1, "max bound [0.0] must be greater than min bound [10.0]");
        // a missing interval passes the parser and fails the aggregator
        let specs = parse_aggs_of(json!({"h": {"histogram": {"field": "n"}}}));
        assert_eq!(creation_checks(&specs, &[]).err().expect("fails").reason, "interval must be positive, got: 0.0");
    }

    fn parse_aggs_of(v: Value) -> Vec<AggSpec> {
        super::super::parse_aggs(&v).expect("parses").aggs
    }

    #[test]
    fn empty_histogram_buckets_fill_gaps_and_bounds() {
        let keys = |xs: &[f64]| xs.iter().map(|x| double_to_sortable_long(*x)).collect::<Vec<_>>();
        let back = |ks: Vec<i64>| ks.into_iter().map(sortable_long_to_double).collect::<Vec<_>>();
        let h = spec(json!({"field": "n", "interval": 5}));
        assert_eq!(back(empty_double_keys(&h, &keys(&[0.0, 15.0])).expect("fits")), vec![5.0, 10.0]);
        let h = spec(json!({"field": "n", "interval": 5, "extended_bounds": {"min": -7, "max": 26}}));
        assert_eq!(
            back(empty_double_keys(&h, &keys(&[0.0, 15.0])).expect("fits")),
            vec![-10.0, -5.0, 5.0, 10.0, 20.0, 25.0]
        );
        // no bucket: the bounds alone, from the rounded minimum
        assert_eq!(back(empty_double_keys(&h, &[]).expect("fits")).len(), 8);
        let h = spec(json!({"field": "n", "interval": 2.5, "offset": 1}));
        assert_eq!(back(empty_double_keys(&h, &keys(&[-1.5, 6.0])).expect("fits")), vec![1.0, 3.5]);
    }

    #[test]
    fn empty_date_buckets_step_by_the_rounding() {
        let month = Rounding::of_unit(DateTimeUnit::MonthOfYear, TimeZone::UTC, 0);
        // 2020-01-01 and 2020-04-01
        let (jan, apr) = (1_577_836_800_000, 1_585_699_200_000);
        let feb_mar = empty_long_keys(month, 0, None, &[jan, apr]).expect("fits");
        assert_eq!(feb_mar, vec![1_580_515_200_000, 1_583_020_800_000]);
        // extended bounds after the last bucket, with an offset of a day
        let day = 86_400_000;
        let after = empty_long_keys(month, day, Some((None, Some(apr))), &[jan + day]).expect("fits");
        assert_eq!(after, vec![1_580_515_200_000 + day, 1_583_020_800_000 + day, apr + day]);
    }

    #[test]
    fn string_offsets_parse_as_signed_time_values() {
        assert_eq!(parse_string_offset("-1d"), Ok(-86_400_000));
        assert_eq!(parse_string_offset("+6h"), Ok(21_600_000));
        assert_eq!(parse_string_offset("90m"), Ok(5_400_000));
        assert_eq!(parse_string_offset("").err().expect("fails").0, "string_index_out_of_bounds_exception");
    }
}
