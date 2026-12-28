// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/bucket/range/{AbstractRangeBuilder,
//     RangeAggregationBuilder,DateRangeAggregationBuilder,RangeAggregator,
//     InternalRange,InternalDateRange}.java
//   search/aggregations/support/ValuesSourceConfig.java
//     (reduceToStoredPrecisionFunction)
//   index/mapper/NumberFieldMapper.java (reduceToStoredPrecision)
//   index/mapper/{BooleanFieldMapper,MappedFieldType}.java (docValueFormat)
//   search/DocValueFormat.java (RAW, DateTime and Decimal: format,
//     parseDouble)
//
// The `range` and `date_range` aggregations over numeric and date
// fields: a bucket per range [from, to), the ranges sorted by from then
// to. A bound given as text goes through the source's format (a date
// field's formatter, with date math and `now`); date_range also re-reads
// a numeric bound as the text of its long. The bounds the collector
// compares are reduced to the field's stored precision (a float or
// half_float field's), the ones the response shows are as given. A doc
// counts once in each range one of its values falls in (the
// NoOverlap/Overlap collectors' binary searches give that set); with
// `missing`, a doc without values reads the missing value. A number's
// `format` (DocValueFormat.Decimal) prints the generated keys and the
// bounds (*_as_string); text read through it (DecimalFormat.parse) is
// parsed when it is a plain decimal number, else an explicit error.

use serde_json::{Map, Value};

use core_codec_lucene::half_float::{half_float_to_sortable_short, sortable_short_to_half_float};
use core_codec_lucene::reader::{IndexReader, Leaf};
use es_data::date::{DateMathError, Now, Resolution};
use es_data::java_fmt::{java_parse_double, JavaNumberError};

use super::histogram::{bool_value, date_text, double_of, numeric_format, parse_zone, string_value, type_failure, HistFormat};
use super::reduced::{java_double_compare, Body, Bucket, BucketKey, Multi, Reduced};
use super::{
    collect_level, field_failure, internal, reduce_aggs, unsupported, AggKind, AggSpec, DocCounts, Format,
    Resolved, ShardAgg, Source,
};
use crate::dsl::{DslError, FieldTypes, NumberType};
use crate::json::{java_double, string};

pub(super) const RANGE: &str = "range";
pub(super) const DATE_RANGE: &str = "date_range";

/// A bound of a range as parsed: absent (or null), a number, or text the
/// source's format parses
#[derive(Debug, Clone, PartialEq)]
pub enum Bound {
    Unbounded,
    Number(f64),
    Text(String),
}

/// RangeAggregator.Range as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct RangeDef {
    pub key: Option<String>,
    pub from: Bound,
    pub to: Bound,
}

/// RangeAggregationBuilder and DateRangeAggregationBuilder as parsed
#[derive(Debug, Clone, PartialEq)]
pub struct RangeSpec {
    pub date: bool,
    pub ranges: Vec<RangeDef>,
    pub keyed: bool,
    /// the `format` option
    pub format: Option<String>,
    /// the `missing` value
    pub missing: Option<Value>,
    /// date_range's `time_zone`
    pub zone: Option<es_data::java_time::TimeZone>,
}

impl RangeSpec {
    pub(super) fn name(&self) -> &'static str {
        if self.date {
            DATE_RANGE
        } else {
            RANGE
        }
    }
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", ..super::parsing(reason) }
}

/// The builder's PARSER: the values source's fields, `keyed` and
/// `ranges`, in the body's order
pub(super) fn parse(name: &str, ty: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let date = ty == DATE_RANGE;
    let mut spec = RangeSpec { date, ranges: Vec::new(), keyed: false, format: None, missing: None, zone: None };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(ty, k, v)?.to_string()),
            "keyed" => spec.keyed = bool_value(ty, k, v)?,
            "format" => spec.format = Some(string_value(ty, k, v)?.to_string()),
            "missing" => spec.missing = Some(super::missing::parse(ty, name, v)?),
            "ranges" => {
                // declareObjectArray: an array of objects, or one object
                let items: Vec<&Value> = match v {
                    Value::Array(items) => items.iter().collect(),
                    Value::Object(_) => vec![v],
                    other => return Err(type_failure(ty, k, other)),
                };
                for item in items {
                    let range = parse_range(item).map_err(|e| {
                        field_failure(ty, k, std::iter::once((e.kind, e.reason)).chain(e.caused_by).collect())
                    })?;
                    spec.ranges.push(range);
                }
            }
            "script" | "value_type" => return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet"))),
            "time_zone" if date => spec.zone = Some(parse_zone(ty, k, v)?),
            other => {
                let mut fields = vec!["field", "missing", "value_type", "script", "format", "keyed", "ranges"];
                if date {
                    fields.push("time_zone");
                }
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..super::parsing(crate::aliases::unknown_field(ty, other, &fields))
                });
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field, script], but none were specified."))?;
    Ok((AggKind::Range(Box::new(spec)), field))
}

/// RangeAggregator.Range.PARSER: `key` (a string or number, as text),
/// `from` and `to` (a string, a number or null)
fn parse_range(v: &Value) -> Result<RangeDef, DslError> {
    let Value::Object(m) = v else { return Err(type_failure(RANGE, "ranges", v)) };
    let mut range = RangeDef { key: None, from: Bound::Unbounded, to: Bound::Unbounded };
    for (k, v) in m {
        match k.as_str() {
            "key" => {
                range.key = Some(match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    other => return Err(type_failure(RANGE, k, other)),
                })
            }
            "from" | "to" => {
                let bound = match v {
                    Value::String(s) => Bound::Text(s.clone()),
                    Value::Number(n) => Bound::Number(n.as_f64().expect("a JSON number")),
                    Value::Null => Bound::Unbounded,
                    other => return Err(type_failure(RANGE, k, other)),
                };
                if k == "from" {
                    range.from = bound;
                } else {
                    range.to = bound;
                }
            }
            other => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    ..super::parsing(crate::aliases::unknown_field(RANGE, other, &["key", "from", "to"]))
                })
            }
        }
    }
    Ok(range)
}

/// The source's DocValueFormat: RAW, a date's, or a boolean field's
/// DocValueFormat.BOOLEAN
#[derive(Debug, Clone, Copy)]
pub enum RangeFormat {
    Numeric(HistFormat),
    Boolean,
}

/// DocValueFormat.format(double) as the key reads it: Double.toString,
/// the date of the long value at the format's zone, or true / false
fn format_bound(format: RangeFormat, v: f64) -> Result<String, DslError> {
    match format {
        RangeFormat::Numeric(HistFormat::Raw) => Ok(java_double(v)),
        RangeFormat::Numeric(HistFormat::Date(f, zone)) => date_text(f, v as i64, zone),
        RangeFormat::Numeric(HistFormat::Decimal(f)) => Ok(f.format_double(v)),
        RangeFormat::Boolean => Ok((v != 0.0).to_string()),
    }
}

/// DocValueFormat.parseDouble (roundUp false): Double.parseDouble, or the
/// format's date math at its zone, or a boolean's true / false
fn parse_bound(format: RangeFormat, text: &str, types: &FieldTypes) -> Result<f64, DslError> {
    let format = match format {
        RangeFormat::Numeric(f) => f,
        RangeFormat::Boolean => {
            return match text {
                "false" => Ok(0.0),
                "true" => Ok(1.0),
                _ => Err(iae(format!(
                    "Cannot parse boolean [{}], expected either [true] or [false]",
                    es_data::date::truncate_for_error(text)
                ))),
            }
        }
    };
    match format {
        // DocValueFormat.Decimal.parseDouble: DecimalFormat.parse
        HistFormat::Decimal(f) => super::histogram::decimal_parse(f, text),
        HistFormat::Raw => java_parse_double(text).map_err(|e| match e {
            JavaNumberError::Format(m) => DslError { kind: "number_format_exception", ..super::parsing(m) },
            JavaNumberError::Unsupported(m) => unsupported(format!("a range bound given as a {m} is not supported yet")),
        }),
        HistFormat::Date(f, zone) => {
            let now = match types.now_millis() {
                Some(ms) => Now::At(ms),
                None => Now::Unsupported,
            };
            f.parse_date_math_now_in(text, now, false, Resolution::Milliseconds, zone).map(|ms| ms as f64).map_err(|e| match e {
                DateMathError::Parse(reason, _) => DslError { kind: "parse_exception", ..super::parsing(reason) },
                DateMathError::Convert(e) => iae(e.message()),
                DateMathError::Unsupported(m) => unsupported(m),
            })
        }
    }
}

/// One range as the aggregator holds it: the bounds it compares (reduced
/// to the field's precision) and the ones its bucket shows
#[derive(Debug, Clone)]
pub struct Built {
    pub key: Option<String>,
    pub(super) from: f64,
    pub(super) to: f64,
    pub original_from: f64,
    pub original_to: f64,
}

impl Built {
    /// A range whose bounds need no precision reduction
    pub(super) fn exact(key: Option<String>, from: f64, to: f64) -> Built {
        Built { key, from, to, original_from: from, original_to: to }
    }
}

/// AbstractRangeBuilder.sortRanges: by from, then to (InPlaceMergeSorter,
/// stable)
pub(super) fn sort_ranges(ranges: &mut [Built]) {
    ranges.sort_by(|a, b| java_double_compare(a.from, b.from).then(java_double_compare(a.to, b.to)));
}

/// The factory's ranges and format (innerBuild), sorted
pub(super) struct BuiltRanges {
    pub format: RangeFormat,
    pub ranges: Vec<Built>,
}

impl BuiltRanges {
    /// RangeAggregator.hasOverlap: a range starting before the previous
    /// one (in sorted order) ends
    pub(super) fn has_overlap(&self) -> bool {
        let Some(first) = self.ranges.first() else {
            return false;
        };
        let mut last_end = first.to;
        for r in &self.ranges[1..] {
            if r.from < last_end {
                return true;
            }
            last_end = r.to;
        }
        false
    }
}

/// NumberFieldType.reduceToStoredPrecision of the field's type
fn stored_precision(t: Option<NumberType>, v: f64) -> f64 {
    if v.is_infinite() {
        return v;
    }
    match t {
        Some(NumberType::Float) => v as f32 as f64,
        Some(NumberType::HalfFloat) => sortable_short_to_half_float(half_float_to_sortable_short(v as f32)) as f64,
        _ => v,
    }
}

/// innerBuild: the source's format, each range's bounds parsed, the
/// ranges sorted (InPlaceMergeSorter, stable: by from, then to)
pub(super) fn build(spec: &AggSpec, r: &RangeSpec, source: Source, types: &FieldTypes) -> Result<BuiltRanges, DslError> {
    let ty = r.name();
    let precision = match source {
        Source::Bytes(_) | Source::GeoPoint => {
            return Err(unsupported(format!("[{ty}] aggregation on [{}] is not supported yet", spec.field)))
        }
        Source::Double(t) => Some(t),
        _ => None,
    };
    let boolean = matches!(source, Source::Long { format: Format::Boolean, .. });
    let format = if boolean {
        // BooleanFieldType.docValueFormat: checkNoFormat, checkNoTimeZone
        let refused = match (&r.format, r.zone) {
            (Some(_), _) => Some("formats"),
            (None, Some(_)) => Some("time zones"),
            (None, None) => None,
        };
        if let Some(what) = refused {
            return Err(iae(format!("Field [{}] of type [boolean] does not support custom {what}", spec.field)));
        }
        RangeFormat::Boolean
    } else {
        // the builder's default values source type: DATE for date_range,
        // so an unmapped field reads dates; NUMERIC for range
        RangeFormat::Numeric(numeric_format(spec, source, types, r.format.as_deref(), r.date.then_some(r.zone))?)
    };
    let mut ranges = Vec::with_capacity(r.ranges.len());
    for def in &r.ranges {
        let bound = |b: &Bound, unbounded: f64| -> Result<f64, DslError> {
            Ok(match b {
                Bound::Unbounded => unbounded,
                Bound::Text(t) => parse_bound(format, t, types)?,
                // DateRangeAggregationBuilder: a number re-read as the
                // text of its long
                Bound::Number(n) if r.date && n.is_finite() => parse_bound(format, &(*n as i64).to_string(), types)?,
                Bound::Number(n) => *n,
            })
        };
        let from = bound(&def.from, f64::NEG_INFINITY)?;
        let to = bound(&def.to, f64::INFINITY)?;
        let (fixed_from, fixed_to) = if r.date { (from, to) } else { (stored_precision(precision, from), stored_precision(precision, to)) };
        ranges.push(Built { key: def.key.clone(), from: fixed_from, to: fixed_to, original_from: from, original_to: to });
    }
    sort_ranges(&mut ranges);
    if ranges.is_empty() {
        return Err(iae(format!("No [ranges] specified for the [{}] aggregation", spec.name)));
    }
    if boolean && r.date {
        // the registry's BOOLEAN supplier for date_range logs "Running
        // Range or DateRange aggregations on [boolean] fields is
        // deprecated", a response warning this port does not emit yet
        return Err(unsupported(format!("[{ty}] aggregation on a [boolean] field (deprecated) is not supported yet")));
    }
    Ok(BuiltRanges { format, ranges })
}

/// A shard's InternalRange: the ranges, their format, and each range's
/// doc count and sub-aggregations
#[derive(Debug, Clone)]
pub struct ShardRange {
    pub format: RangeFormat,
    pub ranges: Vec<Built>,
    pub buckets: Vec<(u64, Vec<ShardAgg>)>,
}

/// RangeAggregator's collection: per range, the matching docs with a
/// value in it (with `missing`, a doc without values reads that value)
pub(super) fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &RangeSpec,
    resolved: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let built = resolved.ranges.as_ref().expect("built ranges");
    let missing = match (&r.missing, resolved.source) {
        (None, _) => None,
        // a text through the config's format: DocValueFormat.Decimal.parseDouble
        (Some(v @ (Value::String(_) | Value::Bool(_))), _) if matches!(built.format, RangeFormat::Numeric(HistFormat::Decimal(_))) => {
            let RangeFormat::Numeric(HistFormat::Decimal(f)) = built.format else { unreachable!("matched") };
            Some(super::histogram::decimal_parse(f, &super::missing::java_text(v))?)
        }
        (Some(v), Source::Long { format, .. }) => Some(super::missing::number(v, format)?.double),
        (Some(v), _) => Some(super::missing::number(v, Format::Raw)?.double),
    };
    let source = resolved.source;
    collect_with(reader, matching, spec, resolved, types, built, |leaf| {
        let values = match source {
            Source::Long { .. } | Source::Double(_) => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)?,
            _ => None,
        };
        Ok(Box::new(move |d: i32| {
            let raw: &[i64] = values.as_ref().map_or(&[], |v| v[d as usize].as_slice());
            if raw.is_empty() {
                Ok(missing.into_iter().collect())
            } else {
                // a date_nanos value in milliseconds
                raw.iter().map(|&v| double_of(source, v)).collect()
            }
        }))
    })
}

/// A leaf's values of a document, as the aggregator's numeric source
/// reads them (with `missing` for a document without values)
pub(super) type DocValues = Box<dyn Fn(i32) -> Result<Vec<f64>, DslError>>;

/// RangeAggregator's collection over a numeric source: per range, the
/// matching docs with a value in it; each range's doc count (summing
/// _doc_count) and sub-aggregations
pub(super) fn collect_with(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    resolved: &Resolved,
    types: &FieldTypes,
    built: &BuiltRanges,
    mut leaf_values: impl FnMut(&Leaf) -> Result<DocValues, DslError>,
) -> Result<ShardAgg, DslError> {
    let n = built.ranges.len();
    let mut per_range: Vec<Vec<Vec<i32>>> = vec![Vec::with_capacity(matching.len()); n];
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let values = if docs.is_empty() { None } else { Some(leaf_values(leaf)?) };
        let mut leaf_docs: Vec<Vec<i32>> = vec![Vec::new(); n];
        for &d in docs {
            let doubles = values.as_ref().expect("loaded for matching docs")(d)?;
            for (i, range) in built.ranges.iter().enumerate() {
                if doubles.iter().any(|&x| x >= range.from && x < range.to) {
                    leaf_docs[i].push(d);
                }
            }
        }
        for (i, docs) in leaf_docs.into_iter().enumerate() {
            per_range[i].push(docs);
        }
    }
    let mut buckets = Vec::with_capacity(n);
    for docs in &per_range {
        let mut count = 0;
        for (leaf, docs) in reader.leaves.iter().zip(docs) {
            if !docs.is_empty() {
                let counts = DocCounts::load(leaf).map_err(internal)?;
                count += docs.iter().map(|&d| counts.of(d)).sum::<u64>();
            }
        }
        buckets.push((count, collect_level(reader, docs, &spec.subs, &resolved.subs, types, super::Top::default())?));
    }
    Ok(ShardAgg::Range(Box::new(ShardRange { format: built.format, ranges: built.ranges.clone(), buckets })))
}

/// InternalRange's reduce (each bucket's doc counts summed and
/// sub-aggregations reduced, the first result's ranges and format) and
/// Bucket.bucketToXContent
pub(super) fn reduce(spec: &AggSpec, r: &RangeSpec, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let class = if r.date { "InternalDateRange" } else { "InternalRange" };
    reduce_ranges(spec, r.keyed, r.name(), class, aggs)
}

/// InternalRange's reduce for any of its kinds (the type and class name
/// what they render)
pub(super) fn reduce_ranges(
    spec: &AggSpec,
    keyed: bool,
    ty: &'static str,
    class: &'static str,
    aggs: &[&ShardAgg],
) -> Result<Reduced, DslError> {
    let shards: Vec<&ShardRange> = aggs
        .iter()
        .map(|a| match a {
            ShardAgg::Range(s) => s.as_ref(),
            _ => unreachable!("a range result"),
        })
        .collect();
    let lead = shards[0];
    // FixedMultiBucketAggregatorsReducer: its buckets, counted first
    super::buckets::consume(lead.ranges.len() as i64)?;
    let mut buckets = Vec::with_capacity(lead.ranges.len());
    for (i, range) in lead.ranges.iter().enumerate() {
        let count: u64 = shards.iter().map(|s| s.buckets[i].0).sum();
        let lists: Vec<&[ShardAgg]> = shards.iter().map(|s| s.buckets[i].1.as_slice()).collect();
        let (from, to) = (range.original_from, range.original_to);
        let key = match &range.key {
            Some(k) => k.clone(),
            // generateKey
            None => format!(
                "{}-{}",
                if from.is_infinite() { "*".to_string() } else { format_bound(lead.format, from)? },
                if to.is_infinite() { "*".to_string() } else { format_bound(lead.format, to)? }
            ),
        };
        let mut fields = String::new();
        if !keyed {
            fields.push_str(&format!(r#""key":{},"#, string(&key)));
        }
        for (name, v) in [("from", from), ("to", to)] {
            if !v.is_infinite() {
                fields.push_str(&format!(r#""{name}":{},"#, java_double(v)));
                // getFromAsString when the format is not RAW: a boolean's
                // as a JSON boolean
                match lead.format {
                    RangeFormat::Numeric(HistFormat::Raw) => {}
                    RangeFormat::Numeric(HistFormat::Date(..) | HistFormat::Decimal(_)) => {
                        fields.push_str(&format!(r#""{name}_as_string":{},"#, string(&format_bound(lead.format, v)?)))
                    }
                    RangeFormat::Boolean => fields.push_str(&format!(r#""{name}_as_string":{},"#, v != 0.0)),
                }
            }
        }
        // InternalRange.finalizeSampling
        let count = super::random_sampler::up(count);
        fields.push_str(&format!(r#""doc_count":{count}"#));
        buckets.push(Bucket {
            name: None,
            key_text: key.clone(),
            key: BucketKey::Text(key),
            doc_count: count,
            fields,
            aggs: reduce_aggs(&spec.subs, &lists)?,
        });
    }
    Ok(Reduced {
        meta: None,
        name: spec.name.clone(),
        ty,
        body: Body::Multi(Multi {
            class,
            head: String::new(),
            tail: String::new(),
            keyed,
            histogram: None,
            buckets,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_ranges_overlap_when_one_starts_before_the_previous_ends() {
        let ranges = |bounds: &[(f64, f64)]| BuiltRanges {
            format: RangeFormat::Boolean,
            ranges: bounds.iter().map(|&(from, to)| Built::exact(None, from, to)).collect(),
        };
        let inf = f64::INFINITY;
        assert!(!ranges(&[(-inf, 3.0), (3.0, 6.0), (6.0, inf)]).has_overlap());
        assert!(ranges(&[(-inf, 5.0), (3.0, inf)]).has_overlap());
        // a gap is no overlap
        assert!(!ranges(&[(0.0, 1.0), (2.0, 3.0)]).has_overlap());
        assert!(!ranges(&[]).has_overlap());
    }

    fn obj(s: &str) -> Map<String, Value> {
        match serde_json::from_str(s).unwrap() {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn parses_ranges() {
        let (kind, field) =
            parse("r", RANGE, &obj(r#"{"field":"v","keyed":"true","ranges":[{"to":5},{"key":7,"from":"5","to":null}]}"#)).unwrap();
        assert_eq!(field, "v");
        let AggKind::Range(r) = kind else { panic!() };
        assert!(r.keyed && !r.date);
        assert_eq!(r.ranges[0], RangeDef { key: None, from: Bound::Unbounded, to: Bound::Number(5.0) });
        assert_eq!(r.ranges[1], RangeDef { key: Some("7".into()), from: Bound::Text("5".into()), to: Bound::Unbounded });
        let e = parse("r", RANGE, &obj(r#"{"field":"v","ranges":[{"form":1}]}"#)).err().unwrap();
        assert_eq!(e.reason, "[range] failed to parse field [ranges]");
        assert_eq!(e.caused_by[0].1, "[range] unknown field [form]");
        let e = parse("r", RANGE, &obj(r#"{"ranges":[]}"#)).err().unwrap();
        assert_eq!(e.reason, "Required one of fields [field, script], but none were specified.");
    }

    #[test]
    fn reduces_bounds_to_the_stored_precision() {
        assert_eq!(stored_precision(Some(NumberType::Float), 0.04), 0.04f32 as f64);
        assert_eq!(stored_precision(Some(NumberType::HalfFloat), 0.0152), 0.015197753906250);
        assert_eq!(stored_precision(Some(NumberType::Double), 0.04), 0.04);
        assert_eq!(stored_precision(Some(NumberType::Float), f64::INFINITY), f64::INFINITY);
    }
}
