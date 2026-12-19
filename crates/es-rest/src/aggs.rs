// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/:
//   aggregations/bucket/terms/{TermsAggregationBuilder,TermsAggregatorFactory,
//     InternalTerms,StringTerms,LongTerms,UnmappedTerms,AbstractInternalTerms}.java
//   aggregations/bucket/BucketUtils.java
//   aggregations/{InternalAggregation,InternalAggregations,AggregatorsReducer,
//     TopBucketBuilder}.java
//   aggregations/metrics/{Min,Max,Sum,InternalAvg,InternalValueCount,
//     InternalStats,MinAggregator,CompensatedSum}.java
//   DocValueFormat.java
//   aggregations/bucket/DocCountProvider.java
//   aggregations/support/ValuesSourceConfig.java (resolve: the fielddata builder)
//   aggregations/support/ValuesSourceRegistry.java (getAggregator: an unsupported source)
//   aggregations/metrics/ValueCountAggregator.java (the values of a bytes source)
//   (and server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java: failIfNoDocValues;
//   index/mapper/{IdFieldMapper,TsidExtractingIdFieldMapper,TimeSeriesIdFieldMapper,
//   TimeSeriesRoutingHashFieldMapper}.java: fielddataBuilder, docValueFormat)
//
// Top-level aggregations over the query's live matching docs, from doc
// values: `terms` on keyword and long/integer/date fields (order _count desc
// then _key asc, size default 10; a doc counts once per distinct value) and
// the numeric metrics min/max/sum/avg/value_count/stats on long/integer/date
// fields (Kahan-compensated sums in collection order; date metrics add
// *_as_string). Unmapped fields give the empty result with the raw format,
// as ES's unmapped values source does. Sub-aggregations and other types are
// explicit errors.
//
// Each shard collects its partial result (`collect`); the coordinating
// node reduces the shard results in shard order (`reduce`) as
// InternalAggregations.topLevelReduce does: one shard result is rendered
// in request order, several are merged by name through a java.util.HashMap
// (filled by computeIfAbsent, which puts a new key at the head of its
// bucket) and so come out in its iteration order. A terms shard result holds its
// top shard_size buckets (size * 1.5 + 10); the reduce sums them by key,
// keeps the top `size`, and bounds the error with each full shard queue's
// smallest count. The first shard result that can lead the reduction (a
// mapped one for terms, min and max; the first for the other metrics)
// gives the result its format.

use std::collections::{BTreeMap, HashMap};

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::reader::{IndexReader, Leaf};
use serde_json::Value;

use es_data::date::DateFormatter;

use crate::dsl::{DslError, FieldKind, FieldTypes, NumberType};
use crate::json::{java_double, string};

pub enum AggKind {
    Terms { size: usize },
    Min,
    Max,
    Sum,
    Avg,
    ValueCount,
    Stats,
}

impl AggKind {
    /// The aggregation's type name (ValuesSourceRegistry's key)
    fn name(&self) -> &'static str {
        match self {
            AggKind::Terms { .. } => "terms",
            AggKind::Min => "min",
            AggKind::Max => "max",
            AggKind::Sum => "sum",
            AggKind::Avg => "avg",
            AggKind::ValueCount => "value_count",
            AggKind::Stats => "stats",
        }
    }
}

pub struct AggSpec {
    pub name: String,
    pub field: String,
    pub kind: AggKind,
}

fn unsupported(reason: impl Into<String>) -> DslError {
    DslError { kind: "unsupported_query_exception", reason: reason.into(), to_query_cause: None }
}

/// XContentParser.intValue() with coerce: integers, floats (truncated) and
/// numeric strings (Double.parseDouble, truncated), within int range.
pub fn coerce_int(v: &Value) -> Option<i32> {
    let f = match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => return i32::try_from(i).ok(),
            None => n.as_f64()?,
        },
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (f.is_finite() && f >= i32::MIN as f64 && f <= i32::MAX as f64).then_some(f as i32)
}

pub fn parse_aggs(v: &Value) -> Result<Vec<AggSpec>, DslError> {
    let obj = v.as_object().ok_or_else(|| unsupported("aggregations must be an object"))?;
    let mut out = Vec::new();
    for (name, def) in obj {
        let d = def.as_object().ok_or_else(|| unsupported(format!("aggregation [{name}] malformed")))?;
        if d.contains_key("aggs") || d.contains_key("aggregations") {
            return Err(unsupported(format!("sub-aggregations of [{name}] are not supported yet")));
        }
        if d.len() != 1 {
            return Err(unsupported(format!("aggregation [{name}] must have exactly one type")));
        }
        let (ty, body) = d.iter().next().expect("one entry");
        let b = body.as_object().ok_or_else(|| unsupported(format!("[{ty}] body malformed")))?;
        let allowed: &[&str] = if ty == "terms" { &["field", "size"] } else { &["field"] };
        for k in b.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(unsupported(format!("[{ty}] option [{k}] is not supported yet")));
            }
        }
        let field = b
            .get("field")
            .and_then(Value::as_str)
            .ok_or_else(|| unsupported(format!("[{ty}] without field is not supported yet")))?
            .to_string();
        let kind = match ty.as_str() {
            "terms" => {
                let size = match b.get("size") {
                    None => 10,
                    Some(v) => coerce_int(v).ok_or_else(|| DslError {
                        kind: "x_content_parse_exception",
                        reason: format!("[terms] failed to parse field [size]: {v}"),
                        to_query_cause: None,
                    })?,
                };
                if size <= 0 {
                    return Err(DslError {
                        kind: "illegal_argument_exception",
                        reason: format!("[size] must be greater than 0. Found [{size}] in [{name}]"),
                        to_query_cause: None,
                    });
                }
                AggKind::Terms { size: size as usize }
            }
            "min" => AggKind::Min,
            "max" => AggKind::Max,
            "sum" => AggKind::Sum,
            "avg" => AggKind::Avg,
            "value_count" => AggKind::ValueCount,
            "stats" => AggKind::Stats,
            other => return Err(unsupported(format!("aggregation type [{other}] is not supported yet"))),
        };
        out.push(AggSpec { name: name.clone(), field, kind });
    }
    Ok(out)
}

/// CompensatedSum (Kahan summation), as ES metrics aggregators use.
struct Kahan {
    value: f64,
    delta: f64,
}

impl Kahan {
    fn new() -> Self {
        Kahan { value: 0.0, delta: 0.0 }
    }
    fn add(&mut self, v: f64) {
        if !self.value.is_finite() || !v.is_finite() {
            self.value += v;
            return;
        }
        let corrected = v - self.delta;
        let new_sum = self.value + corrected;
        self.delta = (new_sum - self.value) - corrected;
        self.value = new_sum;
    }
}

/// DocValueFormat for date fields: strict_date_optional_time printer, UTC.
pub(crate) fn format_date_millis(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    let (h, mi, s, milli) = (rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000);
    // YEAR printed with SignStyle.EXCEEDS_PAD: '+' once it exceeds 4 digits
    let year = if y > 9999 {
        format!("+{y}")
    } else if y < 0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    };
    format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// The DocValueFormat a field's values are rendered with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Raw,
    /// DocValueFormat.DateTime: the field's formatter, at UTC
    Date(&'static DateFormatter),
}

/// DocValueFormat.DateTime.format(long): the formatter's text, a value it
/// cannot print an IllegalArgumentException.
pub(crate) fn date_value_string(f: &DateFormatter, millis: i64) -> Result<String, DslError> {
    f.format_millis(millis).map_err(|_| DslError {
        kind: "illegal_argument_exception",
        reason: format!("Failed formatting value [{millis}] as date with pattern [{}]", f.pattern()),
        to_query_cause: None,
    })
}

/// One shard's terms buckets: its top shard_size buckets, by key (the
/// reduce order shard results travel in).
#[derive(Debug)]
pub enum TermBuckets {
    /// UnmappedTerms: cannot lead the reduction
    Unmapped,
    /// StringTerms, the keys in the field's DocValueFormat
    Bytes(KeyFormat, Vec<(Vec<u8>, u64)>),
    /// LongTerms (long, integer and date fields)
    Long(Format, Vec<(i64, u64)>),
}

/// The DocValueFormat of a StringTerms key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFormat {
    /// DocValueFormat.RAW: the UTF-8 term
    Raw,
    /// DocValueFormat.TIME_SERIES_ID
    Tsid,
    /// TimeSeriesRoutingHashFieldMapper's: Uid.decodeId of the term
    RoutingHash,
}

impl KeyFormat {
    fn format(self, term: &[u8]) -> Result<String, DslError> {
        Ok(match self {
            KeyFormat::Raw => String::from_utf8_lossy(term).into_owned(),
            KeyFormat::Tsid => es_data::time_series::format_tsid(term).ok_or_else(|| {
                unsupported("a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet")
            })?,
            KeyFormat::RoutingHash if term.is_empty() => String::new(),
            KeyFormat::RoutingHash => es_codec::uid::decode_id(term),
        })
    }
}

/// One shard's result of one aggregation: the InternalAggregation it
/// sends to the coordinating node.
#[derive(Debug)]
pub enum ShardAgg {
    Terms {
        buckets: TermBuckets,
        /// doc counts of the buckets outside the shard's top shard_size
        other: u64,
        shard_size: usize,
    },
    Metric {
        format: Format,
        /// the field is mapped on the shard (an unmapped min or max cannot
        /// lead the reduction)
        mapped: bool,
        count: u64,
        min: f64,
        max: f64,
        /// the shard's compensated sum
        sum: f64,
    },
}

/// BucketUtils.suggestShardSideQueueSize: the shard_size of a terms
/// aggregation not ordered by key whose request leaves it unset.
pub fn suggest_shard_side_queue_size(size: usize) -> usize {
    ((size as f64 * 1.5 + 10.0) as i64).min(i32::MAX as i64) as usize
}

/// A shard's top buckets by (count desc, key asc) and the doc counts of the
/// rest; the kept ones in key order.
fn shard_top<K: Ord>(counts: HashMap<K, u64>, shard_size: usize) -> (Vec<(K, u64)>, u64) {
    let mut buckets: Vec<(K, u64)> = counts.into_iter().collect();
    buckets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let other = buckets.iter().skip(shard_size).map(|b| b.1).sum();
    buckets.truncate(shard_size);
    buckets.sort_by(|a, b| a.0.cmp(&b.0));
    (buckets, other)
}

fn num_or_null(v: Option<f64>) -> String {
    v.map(java_double).unwrap_or_else(|| "null".into())
}

/// DocCountProvider: the number of documents a bucket aggregation counts
/// for a doc, the `_doc_count` the document gave (1 without one).
struct DocCounts(Option<Vec<Vec<i64>>>);

impl DocCounts {
    /// setLeafReaderContext: the leaf's `_doc_count` doc values, if any
    fn load(leaf: &Leaf) -> Result<DocCounts, Box<dyn std::error::Error + Send + Sync>> {
        Ok(DocCounts(leaf.seg.numeric_dv_by_doc(es_data::document::DOC_COUNT)?))
    }

    fn of(&self, doc: i32) -> u64 {
        match self.0.as_ref().and_then(|col| col.get(doc as usize)).and_then(|v| v.first()) {
            Some(&count) => count as u64,
            None => 1,
        }
    }
}

/// The shard-level aggregation: every aggregation of the request over one
/// shard's matching docs, in request order.
pub fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    specs: &[AggSpec],
    types: &FieldTypes,
) -> Result<Vec<ShardAgg>, DslError> {
    let internal = |e: Box<dyn std::error::Error + Send + Sync>| DslError { kind: "exception", reason: e.to_string(), to_query_cause: None };
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let kind = types.kind(&spec.field);
        // ValuesSourceConfig.resolve: the field type's fielddataBuilder
        // (TsidExtractingIdFieldMapper's in a time_series index, else
        // IdFieldMapper's, behind indices.id_field_data.enabled, which
        // is off)
        if kind == FieldKind::Id {
            return Err(DslError {
                kind: "illegal_argument_exception",
                reason: if types.time_series() {
                    "Fielddata is not supported on [_id] field in [time_series] indices"
                } else {
                    "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster setting: indices.id_field_data.enabled"
                }
                .into(),
                to_query_cause: None,
            });
        }
        // the ordinal doc values of a keyword field, _tsid and
        // _ts_routing_hash (CoreValuesSourceType.KEYWORD), with the type
        // name and the format of their keys
        let bytes_source = match kind {
            FieldKind::Keyword => {
                Some((types.mapped(&spec.field).map_or("keyword", |m| m.type_name), KeyFormat::Raw))
            }
            FieldKind::Unsupported if spec.field == es_data::document::TSID_FIELD => Some(("_tsid", KeyFormat::Tsid)),
            FieldKind::Unsupported if spec.field == es_data::document::TS_ROUTING_HASH_FIELD => {
                Some(("_ts_routing_hash", KeyFormat::RoutingHash))
            }
            _ => None,
        };
        // (MappedFieldType.failIfNoDocValues for keyword, numeric and date
        // fields)
        if let Some(m) = types.mapped(&spec.field) {
            if !m.doc_values && matches!(kind, FieldKind::Keyword | FieldKind::Number(_) | FieldKind::Date(_)) {
                return Err(DslError {
                    kind: "illegal_argument_exception",
                    reason: format!(
                        "Can't load fielddata on [{}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
                        spec.field, m.type_name
                    ),
                    to_query_cause: None,
                });
            }
        }
        let agg = match &spec.kind {
            AggKind::Terms { size } => {
                let shard_size = suggest_shard_side_queue_size(*size);
                match kind {
                    FieldKind::Unmapped => ShardAgg::Terms { buckets: TermBuckets::Unmapped, other: 0, shard_size },
                    _ if bytes_source.is_some() => {
                        let format = bytes_source.expect("a bytes source").1;
                        let mut counts: HashMap<Vec<u8>, u64> = HashMap::new();
                        for (leaf, docs) in reader.leaves.iter().zip(matching) {
                            let Some((ords, terms)) = leaf.seg.ordinal_dv_by_doc(&spec.field).map_err(internal)? else {
                                continue;
                            };
                            let doc_counts = DocCounts::load(leaf).map_err(internal)?;
                            for d in docs {
                                for o in &ords[*d as usize] {
                                    *counts.entry(terms[*o as usize].clone()).or_insert(0) += doc_counts.of(*d);
                                }
                            }
                        }
                        let (buckets, other) = shard_top(counts, shard_size);
                        ShardAgg::Terms { buckets: TermBuckets::Bytes(format, buckets), other, shard_size }
                    }
                    FieldKind::Date(_) | FieldKind::Number(NumberType::Byte | NumberType::Short | NumberType::Integer | NumberType::Long) => {
                        let mut counts: HashMap<i64, u64> = HashMap::new();
                        for (leaf, docs) in reader.leaves.iter().zip(matching) {
                            let Some(values) = leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? else {
                                continue;
                            };
                            let doc_counts = DocCounts::load(leaf).map_err(internal)?;
                            for d in docs {
                                // sorted per doc; a repeated value counts the doc once
                                let mut prev = None;
                                for v in &values[*d as usize] {
                                    if prev != Some(*v) {
                                        *counts.entry(*v).or_insert(0) += doc_counts.of(*d);
                                        prev = Some(*v);
                                    }
                                }
                            }
                        }
                        let format = match kind {
                            FieldKind::Date(f) => Format::Date(f),
                            _ => Format::Raw,
                        };
                        let (buckets, other) = shard_top(counts, shard_size);
                        ShardAgg::Terms { buckets: TermBuckets::Long(format, buckets), other, shard_size }
                    }
                    _ => {
                        return Err(unsupported(format!(
                            "terms aggregation on [{}] ({kind:?}) is not supported yet",
                            spec.field
                        )))
                    }
                }
            }
            // ValueCountAggregator counts the values of any source; the
            // numeric metrics are not registered for KEYWORD
            // (ValuesSourceRegistry.getAggregator)
            _ if bytes_source.is_some() => {
                let (type_name, _) = bytes_source.expect("a bytes source");
                if !matches!(spec.kind, AggKind::ValueCount) {
                    return Err(DslError {
                        kind: "illegal_argument_exception",
                        reason: format!(
                            "Field [{}] of type [{type_name}] is not supported for aggregation [{}]",
                            spec.field,
                            spec.kind.name()
                        ),
                        to_query_cause: None,
                    });
                }
                let mut count = 0u64;
                for (leaf, docs) in reader.leaves.iter().zip(matching) {
                    let Some((ords, _)) = leaf.seg.ordinal_dv_by_doc(&spec.field).map_err(internal)? else {
                        continue;
                    };
                    count += docs.iter().map(|d| ords[*d as usize].len() as u64).sum::<u64>();
                }
                ShardAgg::Metric { format: Format::Raw, mapped: true, count, min: f64::INFINITY, max: f64::NEG_INFINITY, sum: 0.0 }
            }
            _ => {
                let integral = matches!(kind, FieldKind::Number(t) if t.is_integral());
                if !integral && !matches!(kind, FieldKind::Date(_) | FieldKind::Unmapped) {
                    return Err(unsupported(format!(
                        "metric aggregation on [{}] ({kind:?}) is not supported yet",
                        spec.field
                    )));
                }
                let (mut count, mut min, mut max, mut sum) = (0u64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new());
                for (leaf, docs) in reader.leaves.iter().zip(matching) {
                    let Some(values) = leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? else {
                        continue;
                    };
                    for d in docs {
                        for v in &values[*d as usize] {
                            let x = *v as f64;
                            count += 1;
                            min = min.min(x);
                            max = max.max(x);
                            sum.add(x);
                        }
                    }
                }
                ShardAgg::Metric {
                    format: match kind {
                        FieldKind::Date(f) => Format::Date(f),
                        _ => Format::Raw,
                    },
                    mapped: kind != FieldKind::Unmapped,
                    count,
                    min,
                    max,
                    sum: sum.value,
                }
            }
        };
        out.push(agg);
    }
    Ok(out)
}

/// The final reduce of the shard results (in shard order, one entry per
/// shard, each in request order): the JSON object of "aggregations".
pub fn reduce(specs: &[AggSpec], shards: &[Vec<ShardAgg>]) -> Result<String, DslError> {
    let n = shards.len();
    // InternalAggregations.reduce: one result keeps its list; several go
    // through AggregatorsReducer's HashMap, sized by the first result's
    // aggregation count and filled by computeIfAbsent for every
    // aggregation of every result (each lists them in request order)
    let order: Vec<usize> = if n == 1 {
        (0..specs.len()).collect()
    } else {
        let mut names = JavaHashSet::with_capacity(specs.len());
        for _ in shards {
            for spec in specs {
                names.compute_if_absent(&spec.name);
            }
        }
        names.iter().map(|name| specs.iter().position(|s| s.name == name).expect("inserted")).collect()
    };
    let mut parts = Vec::with_capacity(specs.len());
    for i in order {
        let spec = &specs[i];
        let aggs: Vec<&ShardAgg> = shards.iter().map(|s| &s[i]).collect();
        let body = match &spec.kind {
            AggKind::Terms { size } => reduce_terms(&spec.name, *size, &aggs, n)?,
            metric => reduce_metric(metric, &aggs)?,
        };
        parts.push(format!("{}:{}", string(&spec.name), body));
    }
    Ok(format!("{{{}}}", parts.join(",")))
}

/// A merged terms key.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Bytes(Vec<u8>),
    Long(i64),
}

/// AbstractInternalTerms.TermsAggregationReducer (final reduce, order
/// _count desc then _key asc, min_doc_count 1) behind
/// InternalAggregation.getReducer's search for a leader.
fn reduce_terms(name: &str, size: usize, aggs: &[&ShardAgg], n: usize) -> Result<String, DslError> {
    fn terms(a: &ShardAgg) -> (&TermBuckets, u64, usize) {
        match a {
            ShardAgg::Terms { buckets, other, shard_size } => (buckets, *other, *shard_size),
            ShardAgg::Metric { .. } => unreachable!("a terms aggregation's shard results are terms"),
        }
    }
    let Some(leader) = aggs.iter().position(|a| !matches!(terms(a).0, TermBuckets::Unmapped)) else {
        // UnmappedTerms everywhere: the first one is the result
        return Ok(r#"{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[]}"#.into());
    };
    let format = match terms(aggs[leader]).0 {
        TermBuckets::Long(f, _) => Some(*f),
        _ => None,
    };
    let key_format = match terms(aggs[leader]).0 {
        TermBuckets::Bytes(f, _) => *f,
        _ => KeyFormat::Raw,
    };
    let mut merged: BTreeMap<Key, u64> = BTreeMap::new();
    let (mut other, mut sum_error) = (0u64, 0u64);
    for agg in &aggs[leader..] {
        let (buckets, shard_other, shard_size) = terms(agg);
        let counts: Vec<(Key, u64)> = match (buckets, format) {
            (TermBuckets::Unmapped, _) => continue,
            (TermBuckets::Bytes(f, b), None) if *f == key_format => b.iter().map(|(k, c)| (Key::Bytes(k.clone()), *c)).collect(),
            (TermBuckets::Bytes(..), None) => {
                return Err(unsupported(format!(
                    "terms aggregation [{name}] over fields with different formats in different indices is not supported yet"
                )))
            }
            (TermBuckets::Long(_, b), Some(_)) => b.iter().map(|(k, c)| (Key::Long(*k), *c)).collect(),
            // AggregationErrors.reduceTypeMismatch
            _ => {
                return Err(unsupported(format!(
                    "terms aggregation [{name}] over a field of different types in different indices is not supported yet"
                )))
            }
        };
        other += shard_other;
        // getDocCountError: a shard that filled its queue may have missed
        // up to its smallest count of any term it did not return
        if !counts.is_empty() && counts.len() >= shard_size {
            sum_error += counts.iter().map(|(_, c)| *c).min().expect("not empty");
        }
        for (k, c) in counts {
            *merged.entry(k).or_insert(0) += c;
        }
    }
    // TopBucketBuilder: the top `size` stay, the others add to other
    let mut buckets: Vec<(Key, u64)> = merged.into_iter().collect();
    buckets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    other += buckets.iter().skip(size).map(|b| b.1).sum::<u64>();
    buckets.truncate(size);
    // reducing a single aggregation has no error
    let error = if n == 1 { 0 } else { sum_error };
    let shown: Vec<String> = buckets
        .iter()
        .map(|(k, c)| {
            Ok(match (k, format) {
                (Key::Bytes(b), _) => format!(r#"{{"key":{},"doc_count":{c}}}"#, string(&key_format.format(b)?)),
                (Key::Long(v), Some(Format::Date(f))) => {
                    format!(r#"{{"key":{v},"key_as_string":{},"doc_count":{c}}}"#, string(&date_value_string(f, *v)?))
                }
                (Key::Long(v), _) => format!(r#"{{"key":{v},"doc_count":{c}}}"#),
            })
        })
        .collect::<Result<_, DslError>>()?;
    Ok(format!(
        r#"{{"doc_count_error_upper_bound":{error},"sum_other_doc_count":{other},"buckets":[{}]}}"#,
        shown.join(",")
    ))
}

/// The metric reducers (Min, Max, Sum, InternalAvg, InternalValueCount,
/// InternalStats) and their rendering.
fn reduce_metric(kind: &AggKind, aggs: &[&ShardAgg]) -> Result<String, DslError> {
    let metric = |a: &ShardAgg| match a {
        ShardAgg::Metric { format, mapped, count, min, max, sum } => (*format, *mapped, *count, *min, *max, *sum),
        ShardAgg::Terms { .. } => unreachable!("a metric aggregation's shard results are metrics"),
    };
    // Min and Max: only a non-empty (mapped) result leads; with none the
    // first result stands. The others: the first result leads.
    let leader = match kind {
        AggKind::Min | AggKind::Max => aggs.iter().position(|a| metric(a).1),
        _ => Some(0),
    };
    let (format, from) = match leader {
        Some(l) => (metric(aggs[l]).0, l),
        None => (metric(aggs[0]).0, aggs.len()),
    };
    let (mut count, mut min, mut max, mut sum) = (0u64, f64::INFINITY, f64::NEG_INFINITY, Kahan::new());
    for a in &aggs[from..] {
        let (_, _, c, lo, hi, s) = metric(a);
        count += c;
        min = min.min(lo);
        max = max.max(hi);
        sum.add(s);
    }
    let date = match format {
        Format::Date(f) => Some(f),
        Format::Raw => None,
    };
    let avg = (count > 0).then(|| sum.value / count as f64);
    let some = |x: f64| x.is_finite().then_some(x);
    // DocValueFormat.format(double): the value cast to a long
    let as_string = |x: f64| -> Result<Option<String>, DslError> {
        date.map(|f| date_value_string(f, x as i64).map(|s| string(&s))).transpose()
    };
    Ok(match kind {
        AggKind::Min | AggKind::Max => {
            let v = some(if matches!(kind, AggKind::Min) { min } else { max });
            match v.map(as_string).transpose()?.flatten() {
                Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(v)),
                None => format!(r#"{{"value":{}}}"#, num_or_null(v)),
            }
        }
        AggKind::Sum => match as_string(sum.value)? {
            Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, java_double(sum.value)),
            None => format!(r#"{{"value":{}}}"#, java_double(sum.value)),
        },
        AggKind::Avg => match avg.map(as_string).transpose()?.flatten() {
            Some(s) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(avg)),
            None => format!(r#"{{"value":{}}}"#, num_or_null(avg)),
        },
        AggKind::ValueCount => format!(r#"{{"value":{count}}}"#),
        AggKind::Stats => {
            let mut s = format!(
                r#"{{"count":{count},"min":{},"max":{},"avg":{},"sum":{}"#,
                num_or_null(some(min)),
                num_or_null(some(max)),
                num_or_null(avg),
                java_double(sum.value)
            );
            if let (Some(_), true) = (date, count > 0) {
                let text = |x: f64| as_string(x).map(|t| t.expect("a date format"));
                s.push_str(&format!(
                    r#","min_as_string":{},"max_as_string":{},"avg_as_string":{},"sum_as_string":{}"#,
                    text(min)?,
                    text(max)?,
                    text(avg.expect("count > 0"))?,
                    text(sum.value)?
                ));
            }
            s.push('}');
            s
        }
        AggKind::Terms { .. } => unreachable!(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_printer_years() {
        assert_eq!(format_date_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(format_date_millis(253_402_300_799_999), "9999-12-31T23:59:59.999Z");
        // SignStyle.EXCEEDS_PAD: '+' once the year needs more than 4 digits
        assert_eq!(format_date_millis(253_402_300_800_000), "+10000-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_135_596_800_000), "0001-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_167_219_200_000), "0000-01-01T00:00:00.000Z");
        assert_eq!(format_date_millis(-62_198_755_200_000), "-0001-01-01T00:00:00.000Z");
    }

    #[test]
    fn int_coercion() {
        use serde_json::json;
        assert_eq!(coerce_int(&json!(3)), Some(3));
        assert_eq!(coerce_int(&json!("3")), Some(3));
        assert_eq!(coerce_int(&json!(" 5 ")), Some(5));
        assert_eq!(coerce_int(&json!(1.7)), Some(1));
        assert_eq!(coerce_int(&json!("2.9")), Some(2));
        assert_eq!(coerce_int(&json!(-4)), Some(-4));
        assert_eq!(coerce_int(&json!(2_147_483_648i64)), None);
        assert_eq!(coerce_int(&json!(true)), None);
        assert_eq!(coerce_int(&json!("x")), None);
    }

    #[test]
    fn compensated_sum() {
        let mut k = Kahan::new();
        for v in [1e16, 1.0, 1.0] {
            k.add(v);
        }
        assert_eq!(k.value, 1e16 + 2.0); // a plain f64 sum stays at 1e16
        let mut k = Kahan::new();
        k.add(f64::INFINITY);
        k.add(1.0);
        assert_eq!(k.value, f64::INFINITY);
    }

    fn metric(format: Format, mapped: bool, values: &[f64]) -> ShardAgg {
        let mut sum = Kahan::new();
        for v in values {
            sum.add(*v);
        }
        ShardAgg::Metric {
            format,
            mapped,
            count: values.len() as u64,
            min: values.iter().copied().fold(f64::INFINITY, f64::min),
            max: values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            sum: sum.value,
        }
    }

    fn long_terms(buckets: &[(i64, u64)], size: usize) -> ShardAgg {
        let counts: HashMap<i64, u64> = buckets.iter().copied().collect();
        let shard_size = suggest_shard_side_queue_size(size);
        let (b, other) = shard_top(counts, shard_size);
        ShardAgg::Terms { buckets: TermBuckets::Long(Format::Raw, b), other, shard_size }
    }

    fn spec(name: &str, kind: AggKind) -> AggSpec {
        AggSpec { name: name.into(), field: "f".into(), kind }
    }

    #[test]
    fn shard_size_heuristic() {
        assert_eq!(suggest_shard_side_queue_size(1), 11);
        assert_eq!(suggest_shard_side_queue_size(10), 25);
        assert_eq!(suggest_shard_side_queue_size(3), 14);
        assert_eq!(suggest_shard_side_queue_size(2_000_000_000), i32::MAX as usize);
    }

    #[test]
    fn single_shard_terms_order_and_other() {
        let specs = [spec("t", AggKind::Terms { size: 2 })];
        let shard = vec![long_terms(&[(7, 2), (3, 5), (9, 5), (1, 1)], 2)];
        assert_eq!(
            reduce(&specs, &[shard]).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":3,"buckets":[{"key":3,"doc_count":5},{"key":9,"doc_count":5}]}}"#
        );
    }

    #[test]
    fn formatted_keys_keep_the_order_of_their_bytes() {
        // _ts_routing_hash keys show as Uid.decodeId (base64 here): 0x10...
        // sorts before 0xF0... though "8AAAAA" < "EAAAAA" as text
        let specs = [spec("t", AggKind::Terms { size: 10 })];
        let buckets = vec![(vec![0xF0, 0, 0, 0], 2), (vec![0x10, 0, 0, 0], 2)];
        let shard = vec![ShardAgg::Terms { buckets: TermBuckets::Bytes(KeyFormat::RoutingHash, buckets), other: 0, shard_size: 25 }];
        assert_eq!(
            reduce(&specs, &[shard]).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":"EAAAAA","doc_count":2},{"key":"8AAAAA","doc_count":2}]}}"#
        );
        // a _tsid whose first byte is 0 reads as an empty dimension map
        assert!(KeyFormat::Tsid.format(&[0, 1, 2]).is_err());
        assert_eq!(KeyFormat::Tsid.format(&[0x24, 0x7b]).unwrap(), "JHs");
    }

    #[test]
    fn terms_reduce_sums_by_key_and_bounds_the_error() {
        // size 1: shard_size 11; a shard with more than 11 terms fills its queue
        let specs = [spec("t", AggKind::Terms { size: 1 })];
        let many: Vec<(i64, u64)> = (0..12).map(|k| (k, if k == 0 { 9 } else { 2 })).collect();
        let shards = vec![vec![long_terms(&many, 1)], vec![long_terms(&[(5, 4), (6, 1)], 1)]];
        // shard 0 keeps key 0 (9) and keys 1..=10 (2 each), key 11 goes to
        // its other (2), and its error is its smallest kept count, 2; the
        // merged top is key 0, and other = 2 + 10 * 2 (keys 1..=10) + 4 + 1
        assert_eq!(
            reduce(&specs, &shards).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":2,"sum_other_doc_count":27,"buckets":[{"key":0,"doc_count":9}]}}"#
        );
        // an unmapped first shard does not lead; a mapped one later does
        let shards = vec![
            vec![ShardAgg::Terms { buckets: TermBuckets::Unmapped, other: 0, shard_size: 11 }],
            vec![long_terms(&[(5, 4)], 1)],
        ];
        assert_eq!(
            reduce(&specs, &shards).unwrap(),
            r#"{"t":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":5,"doc_count":4}]}}"#
        );
        let bytes = ShardAgg::Terms { buckets: TermBuckets::Bytes(KeyFormat::Raw, vec![(b"a".to_vec(), 1)]), other: 0, shard_size: 11 };
        let shards = vec![vec![bytes], vec![long_terms(&[(5, 4)], 1)]];
        assert_eq!(reduce(&specs, &shards).unwrap_err().kind, "unsupported_query_exception");
    }

    #[test]
    fn metric_leaders_and_formats() {
        let specs = [spec("m", AggKind::Min)];
        // an unmapped min cannot lead: the mapped date result gives the format
        let shards = vec![vec![metric(Format::Raw, false, &[])], vec![metric(Format::Date(es_data::date::default_formatter()), true, &[0.0])]];
        assert_eq!(reduce(&specs, &shards).unwrap(), r#"{"m":{"value":0.0,"value_as_string":"1970-01-01T00:00:00.000Z"}}"#);
        // a sum is led by the first result, whatever its mapping
        let specs = [spec("s", AggKind::Sum)];
        assert_eq!(reduce(&specs, &shards).unwrap(), r#"{"s":{"value":0.0}}"#);
        let specs = [spec("a", AggKind::Avg)];
        let shards = vec![vec![metric(Format::Raw, true, &[1.0, 2.0])], vec![metric(Format::Raw, true, &[6.0])]];
        assert_eq!(reduce(&specs, &shards).unwrap(), r#"{"a":{"value":3.0}}"#);
    }

    #[test]
    fn several_results_come_out_in_hash_map_order() {
        let specs = [spec("zz", AggKind::ValueCount), spec("a", AggKind::ValueCount), spec("m", AggKind::ValueCount)];
        let one = || vec![metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0])];
        // a single result keeps the request order
        assert_eq!(reduce(&specs, &[one()]).unwrap(), r#"{"zz":{"value":1},"a":{"value":1},"m":{"value":1}}"#);
        // HashMap(3): 4 buckets; "zz" (3904) in 0, "a" (97) and "m" (109)
        // in 1, the later one first (computeIfAbsent prepends)
        assert_eq!(
            reduce(&specs, &[one(), one()]).unwrap(),
            r#"{"zz":{"value":2},"m":{"value":2},"a":{"value":2}}"#
        );
        // HashMap(7): 8 buckets hold a,q,i,y in 1 and e,u,m in 5; the second
        // result's first call grows it to 16 (as Elasticsearch answers)
        let names = ["a", "q", "i", "y", "e", "u", "m"];
        let specs: Vec<AggSpec> = names.iter().map(|n| spec(n, AggKind::ValueCount)).collect();
        let seven = || names.iter().map(|_| metric(Format::Raw, true, &[1.0])).collect::<Vec<_>>();
        let keys: Vec<String> = serde_json::from_str::<serde_json::Map<String, Value>>(&reduce(&specs, &[seven(), seven()]).unwrap())
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(keys, ["q", "a", "u", "e", "y", "i", "m"]);
        let specs = [spec("m", AggKind::ValueCount), spec("b", AggKind::ValueCount)];
        let two = || vec![metric(Format::Raw, true, &[1.0]), metric(Format::Raw, true, &[1.0])];
        // HashMap(2): 2 buckets, grown to 4 by the second result's first
        // call (size 2 exceeds the threshold 1): "m" (109) in 1, "b" (98) in 2
        assert_eq!(reduce(&specs, &[two(), two()]).unwrap(), r#"{"m":{"value":2},"b":{"value":2}}"#);
    }
}
