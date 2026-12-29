// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/aggregations/support/ValuesSourceConfig.java (internalResolve,
//     constructValuesSource)
//   search/aggregations/support/ValuesSource.java (Bytes.Script,
//     Bytes.WithScript.BytesValues, Numeric.WithScript and its LongValues
//     and DoubleValues, Numeric.Script)
//   search/aggregations/support/CoreValuesSourceType.java (getScript,
//     getField)
//   search/aggregations/support/values/ScriptBytesValues.java
//   search/aggregations/support/values/ScriptDoubleValues.java
//   search/aggregations/support/values/ScriptLongValues.java
//   search/aggregations/support/ValuesSourceAggregationBuilder.java
//     (declareFields: script)
//   search/aggregations/AggregationErrors.java (unsupportedScriptValue)
//   search/aggregations/support/ValuesSourceConfig.java (getDescription)
//   script/AggregationScript.java (get_score, get_value, runAsLong,
//     runAsDouble)
//   search/aggregations/bucket/terms/TermsAggregatorFactory.java (a
//     source without ordinals collects in the map mode; isFloatingPoint
//     picks DoubleTerms)
//   search/aggregations/metrics/ValueCountAggregator.java (longValues of a
//     numeric source, else bytesValues)
//
// The `script` of a terms aggregation and of the numeric metrics: a
// script alone, or a value script over a field's values. Lucene's
// per-document iterators (advanceExact and nextValue over a reused
// array) are a JVM artifact here: each matching document's values are
// computed into a vector, sorted as SortingBinaryDocValues and
// SortingNumericDoubleValues sort them.

use std::cmp::Ordering;

use core_codec_lucene::reader::IndexReader;
use painless::Value as PValue;
use serde_json::{Map, Value};

use super::{
    double_to_sortable_long, include_exclude, internal, leaf_ordinals, parsing, scripted_metric, terms_buckets, unsupported,
    AggKind, AggSpec, DocCounts, Format, KeyFormat, Resolved, ShardAgg, Source, TermBuckets, TermsOpts, TermsOrder, Thresholds,
};
use crate::dsl::{DslError, FieldTypes};
use crate::script::{Script, ScriptType};
use crate::script_score::{ScoreScript, ScriptContext};

/// The aggregations whose builder declares `script` here
/// (ValuesSourceAggregationBuilder.declareFields with scriptable)
const SCRIPTED: [&str; 8] = ["terms", "min", "max", "sum", "avg", "value_count", "stats", "extended_stats"];

/// The `script` of an aggregation of type `ty` (Script.parse of an object
/// or a string), if it gives one
pub(super) fn parse(ty: &str, b: &Map<String, Value>) -> Result<Option<Script>, DslError> {
    if !SCRIPTED.contains(&ty) {
        return Ok(None);
    }
    let Some(v) = b.get("script") else { return Ok(None) };
    if !matches!(v, Value::Object(_) | Value::String(_)) {
        return Err(super::histogram::type_failure(ty, "script", v));
    }
    crate::script::parse_script_json(v)
        .map(Some)
        .map_err(|e| super::field_failure(ty, "script", vec![(crate::script_score::leak_kind(&e.error_type), e.reason)]))
}

/// Whether the aggregations below may read `_score` through a script: an
/// inline script that names it, or any stored script (needs_score is
/// known once compiled; the scores are kept for one that may)
pub(super) fn may_read_score(spec: &AggSpec) -> bool {
    spec.script.as_ref().is_some_and(|s| s.script_type == ScriptType::Stored || s.id_or_code.contains("_score"))
}

/// What a script values source reads of a document
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// Bytes.Script (ScriptBytesValues): each value's String.valueOf
    Bytes,
    /// Numeric.Script: ScriptDoubleValues, or ScriptLongValues when the
    /// value type is long
    Doubles,
    Longs,
    /// Bytes.WithScript.BytesValues: each of the field's values, as a
    /// String, through the script
    FieldBytes,
    /// Numeric.WithScript's DoubleValues and LongValues: each of the
    /// field's values (a Double, a Long) through the script, runAsDouble
    /// or runAsLong
    FieldDoubles,
    FieldLongs,
}

/// A script values source, built (ValuesSourceConfig.resolve and
/// constructValuesSource)
pub(super) struct Built {
    script: ScoreScript,
    read: Read,
    /// the field a value script reads
    field: Source,
}

/// What a values source of a script reads per document
#[derive(Clone, Debug)]
enum Values {
    Bytes(Vec<Vec<u8>>),
    Doubles(Vec<f64>),
    Longs(Vec<i64>),
}

/// ValuesSourceConfig.internalResolve's createScript: the script
/// compiled in the aggs context, before the field is looked up
pub(super) fn compile(spec: &AggSpec, script: &Script, types: &FieldTypes) -> Result<ScoreScript, DslError> {
    let name = spec.kind.name();
    let FieldTypes::Mapping(field_map) = types;
    let compiled = crate::script_score::compile_for(ScriptContext::Aggs, name, script, field_map, |e| DslError {
        kind: "script_exception",
        exception: Some(Box::new(e)),
        ..parsing(String::new())
    })?;
    if compiled.reads_source() && !field_map.source_stored {
        return Err(unsupported(format!(
            "a [{name}] script reading the _source of an index whose source is not stored is not supported yet"
        )));
    }
    Ok(compiled)
}

/// The rest of internalResolve and constructValuesSource with a script:
/// dropped over an unmapped field; `source` is the field's resolved
/// source (Unmapped without a field). None when no script reads the
/// values.
pub(super) fn build(spec: &AggSpec, compiled: ScoreScript, source: Source, types: &FieldTypes) -> Result<Option<Built>, DslError> {
    let name = spec.kind.name();
    use super::value_type::ValueType;
    let value_type = match &spec.kind {
        AggKind::Terms { opts, .. } => opts.value_type,
        _ => None,
    };
    let counting = matches!(spec.kind, AggKind::ValueCount);
    let terms = matches!(spec.kind, AggKind::Terms { .. });
    let read = if spec.field.is_empty() {
        // valueSourceType().getScript(script, scriptValueType): the type
        // the value_type hint names, else the builder's default (KEYWORD
        // for terms and value_count, NUMERIC for the other metrics)
        match value_type {
            None if terms || counting => Read::Bytes,
            None => Read::Doubles,
            Some(ValueType::String) => Read::Bytes,
            // Numeric.Script.isFloatingPoint: the hint is DOUBLE
            Some(ValueType::Long) => Read::Longs,
            Some(ValueType::Double) => Read::Doubles,
            Some(other) => {
                return Err(unsupported(format!("a [{name}] script with the value_type [{other:?}] is not supported yet")))
            }
        }
    } else {
        // the hint's values source type reads the field (getField)
        match (value_type, source) {
            (_, Source::Unmapped) | (None, _) => {}
            // NUMERIC.getField over a field without numeric field data
            (Some(ValueType::Long | ValueType::Double), Source::Bytes(_)) => {
                let type_name = types.mapped(&spec.field).map_or("", |m| m.type_name);
                return Err(DslError {
                    kind: "illegal_argument_exception",
                    ..parsing(format!("Expected numeric type on field [{}], but got [{type_name}]", spec.field))
                });
            }
            (Some(ValueType::Long | ValueType::Double), Source::Long { .. } | Source::Double(_))
            | (Some(ValueType::String), Source::Bytes(_)) => {}
            (Some(other), _) => {
                return Err(unsupported(format!(
                    "a [{name}] value script on the field [{}] with the value_type [{other:?}] is not supported yet",
                    spec.field
                )))
            }
        }
        match source {
            // Value scripts are not allowed on unmapped fields
            Source::Unmapped => return Ok(None),
            // CoreValuesSourceType.KEYWORD.getField: Bytes.WithScript
            Source::Bytes(KeyFormat::Raw) => Read::FieldBytes,
            // Numeric.WithScript: isFloatingPoint, so the terms are
            // DoubleTerms and the metrics read doubleValues;
            // ValueCountAggregator reads longValues
            Source::Long { format: Format::Raw, nanos: false } | Source::Double(_) => {
                if counting {
                    Read::FieldLongs
                } else {
                    Read::FieldDoubles
                }
            }
            // GEOPOINT.getField: the field's points, the script unused
            // (value_count is the one metric here that takes them)
            Source::GeoPoint => return Ok(None),
            _ => {
                return Err(unsupported(format!(
                    "a [{name}] value script on the field [{}] is not supported yet",
                    spec.field
                )))
            }
        }
    };
    // a missing value replaces a script's missing values
    // (replaceMissing over the script's source)
    let missing = match &spec.kind {
        AggKind::Terms { opts, .. } => opts.missing.is_some(),
        _ => spec.missing.is_some(),
    };
    if missing {
        return Err(unsupported(format!("a [{name}] [missing] value with a [script] is not supported yet")));
    }
    Ok(Some(Built { script: compiled, read, field: source }))
}

/// ValuesSourceConfig.getDescription with a script: the registry's
/// refusal of the field's type names the script and its value type
/// (ValueType.getPreferredName), not the field
pub(super) fn registry_failure(spec: &AggSpec, e: DslError) -> DslError {
    const SUFFIX: &str = " is not supported for aggregation [";
    if spec.script.is_none() || e.kind != "illegal_argument_exception" || !e.reason.starts_with("Field [") {
        return e;
    }
    let Some(at) = e.reason.find(SUFFIX) else { return e };
    use super::value_type::ValueType;
    let value_type = match &spec.kind {
        AggKind::Terms { opts, .. } => opts.value_type,
        _ => None,
    };
    let name = match value_type {
        None => "unknown type",
        Some(ValueType::String) => "string",
        Some(ValueType::Long) => "long",
        Some(ValueType::Double) => "double",
        Some(ValueType::Date) => "date",
        Some(ValueType::Ip) => "ip",
        Some(ValueType::Boolean) => "boolean",
    };
    DslError { reason: format!("Script yielding [{name}]{}", &e.reason[at..]), ..e }
}

/// Java's Number: the boxed numbers a script returns (not a Character)
fn number(v: &PValue) -> bool {
    matches!(v, PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) | PValue::Float(_) | PValue::Double(_))
}

/// ScriptDoubleValues.toDoubleValue
fn to_double(o: &PValue) -> Result<f64, DslError> {
    match o {
        o if number(o) => Ok(o.as_f64().expect("a number")),
        PValue::Obj(painless::time::Obj::Zoned(z)) => Ok(z.epoch_milli() as f64),
        PValue::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        other => Err(unsupported_value(other)),
    }
}

/// ScriptLongValues.toLongValue
fn to_long(o: &PValue) -> Result<i64, DslError> {
    match o {
        o if number(o) => Ok(o.as_i64().expect("a number")),
        PValue::Obj(painless::time::Obj::Zoned(z)) => Ok(z.epoch_milli()),
        PValue::Bool(b) => Ok(*b as i64),
        other => Err(unsupported_value(other)),
    }
}

/// AggregationErrors.unsupportedScriptValue
fn unsupported_value(o: &PValue) -> DslError {
    DslError {
        kind: "illegal_argument_exception",
        ..parsing(format!("Unsupported script value [{}], expected a number, date, or boolean", o.to_java_string()))
    }
}

/// AggregationScript.runAsDouble and runAsLong: `((Number) execute())`,
/// a null result's NullPointerException, another's ClassCastException
fn run_as_number(v: &PValue, method: &str) -> Result<PValue, DslError> {
    match v {
        v if number(v) => Ok(v.clone()),
        PValue::Null => Err(java_failure(
            "null_pointer_exception",
            format!(
                "Cannot invoke \"java.lang.Number.{method}()\" because the return value of \"org.elasticsearch.script.AggregationScript.execute()\" is null"
            ),
        )),
        other => {
            let class = other.class_name();
            let module = if class.starts_with("java.") {
                format!("{class} and java.lang.Number are in module java.base of loader 'bootstrap'")
            } else {
                return Err(unsupported(format!("a value script returning a [{class}] is not supported yet")));
            };
            Err(java_failure("class_cast_exception", format!("class {class} cannot be cast to class java.lang.Number ({module})")))
        }
    }
}

/// A JDK runtime exception the collection throws: ExceptionsHelper.status
/// gives it 500 (black-box: the JDK's messages)
fn java_failure(kind: &'static str, reason: String) -> DslError {
    let mut e = es_index::errors::EsException::java(kind, reason.clone());
    e.status = 500;
    DslError { kind, exception: Some(Box::new(e)), ..parsing(reason) }
}

/// Double.compare's order, which Arrays.sort of a double[] follows
fn double_order(a: &f64, b: &f64) -> Ordering {
    a.partial_cmp(b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan())).then_with(|| {
        // -0.0 before 0.0
        (a.to_bits() as i64 >= 0).cmp(&(b.to_bits() as i64 >= 0))
    })
}

impl Built {
    /// The values of each matching doc (per leaf, in doc order), the docs
    /// without any left out; `scores` the request's (the scorer a script
    /// reading `_score` is given)
    fn values(
        &self,
        reader: &IndexReader,
        matching: &[Vec<i32>],
        spec: &AggSpec,
        r: &Resolved,
        types: &FieldTypes,
    ) -> Result<Vec<Vec<(i32, Values)>>, DslError> {
        let mut out = Vec::with_capacity(matching.len());
        for (i, (leaf, docs)) in reader.leaves.iter().zip(matching).enumerate() {
            let mut entries = Vec::new();
            if docs.is_empty() {
                out.push(entries);
                continue;
            }
            let script = self.script.leaf(&leaf.seg);
            let leaf_scores = r.scores.as_ref().and_then(|s| s.get(i));
            // params._source: the document's stored source
            let sources = match script.reads_source() {
                true => Some(super::significant::stored_sources(&leaf.seg)?),
                false => None,
            };
            // a value script's field values
            let ordinals = match self.read {
                Read::FieldBytes => leaf_ordinals(i, leaf, &spec.field, types, r.text.as_ref())?,
                _ => None,
            };
            let numbers = match self.read {
                Read::FieldDoubles | Read::FieldLongs => leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)?,
                _ => None,
            };
            for &doc in docs {
                let source = match &sources {
                    Some(sources) => Some(match sources.get(doc as usize).and_then(Option::as_ref) {
                        Some(b) => {
                            let parsed = es_data::json::parse(b).map_err(|e| internal(e.message.into()))?;
                            crate::runtime_fields::source_to_painless(&crate::update::from_node(&parsed, false))
                        }
                        None => PValue::map(Vec::new()),
                    }),
                    None => None,
                };
                // AggregationScript.get_score: the scorer's score, 0.0
                // without a scorer
                let score = leaf_scores
                    .and_then(|s| s.binary_search_by_key(&doc, |&(d, _)| d).ok().map(|at| s[at].1 as f64))
                    .unwrap_or(0.0);
                let run = |value: PValue| {
                    script.agg_value(doc, score, value, source.clone()).map_err(|e| DslError {
                        kind: "script_exception",
                        exception: Some(Box::new(e)),
                        ..parsing(String::new())
                    })
                };
                let values = match self.read {
                    Read::Bytes => {
                        // ScriptBytesValues.advanceExact
                        let v = run(PValue::Null)?;
                        if v.is_null() {
                            continue;
                        }
                        let items = match script.collection(doc, &v).map_err(script_failure)? {
                            Some(items) => items,
                            None => vec![v],
                        };
                        if items.is_empty() {
                            continue;
                        }
                        let mut bytes = Vec::with_capacity(items.len());
                        for o in &items {
                            if o.is_null() {
                                bytes.push(Vec::new());
                            } else {
                                scripted_metric::ensure_no_self_references(o, "ScriptBytesValues value")?;
                                bytes.push(o.to_java_string().into_bytes());
                            }
                        }
                        bytes.sort();
                        Values::Bytes(bytes)
                    }
                    Read::Doubles | Read::Longs => {
                        // ScriptDoubleValues and ScriptLongValues.advanceExact
                        let v = run(PValue::Null)?;
                        if v.is_null() {
                            continue;
                        }
                        let items = match script.collection(doc, &v).map_err(script_failure)? {
                            Some(items) => items,
                            None => vec![v],
                        };
                        if items.is_empty() {
                            continue;
                        }
                        if self.read == Read::Longs {
                            let mut longs = items.iter().map(to_long).collect::<Result<Vec<_>, _>>()?;
                            longs.sort();
                            Values::Longs(longs)
                        } else {
                            let mut doubles = items.iter().map(to_double).collect::<Result<Vec<_>, _>>()?;
                            doubles.sort_by(double_order);
                            Values::Doubles(doubles)
                        }
                    }
                    Read::FieldBytes => {
                        // Bytes.WithScript.BytesValues.advanceExact: each
                        // value through the script, a null result dropped
                        let Some((ords, terms)) = &ordinals else { continue };
                        let doc_ords = &ords[doc as usize];
                        let mut bytes = Vec::with_capacity(doc_ords.len());
                        for o in doc_ords {
                            let value = PValue::str(&String::from_utf8_lossy(&terms[*o as usize]));
                            let v = run(value)?;
                            if !v.is_null() {
                                scripted_metric::ensure_no_self_references(&v, "ValuesSource.BytesValues script")?;
                                bytes.push(v.to_java_string().into_bytes());
                            }
                        }
                        if bytes.is_empty() {
                            continue;
                        }
                        bytes.sort();
                        Values::Bytes(bytes)
                    }
                    Read::FieldDoubles | Read::FieldLongs => {
                        // Numeric.WithScript's DoubleValues and LongValues
                        let Some(columns) = &numbers else { continue };
                        let raw = &columns[doc as usize];
                        if raw.is_empty() {
                            continue;
                        }
                        let field_value = |v: i64| match self.field {
                            Source::Double(t) => super::decode_floating(t, v),
                            _ => v as f64,
                        };
                        if self.read == Read::FieldLongs {
                            let mut longs = Vec::with_capacity(raw.len());
                            for v in raw {
                                // the field's longValues: a double's (long)
                                let value = match self.field {
                                    Source::Double(_) => field_value(*v) as i64,
                                    _ => *v,
                                };
                                longs.push(run_as_number(&run(PValue::Long(value))?, "longValue")?.as_i64().expect("a number"));
                            }
                            longs.sort();
                            Values::Longs(longs)
                        } else {
                            let mut doubles = Vec::with_capacity(raw.len());
                            for v in raw {
                                let value = PValue::Double(field_value(*v));
                                doubles.push(run_as_number(&run(value)?, "doubleValue")?.as_f64().expect("a number"));
                            }
                            doubles.sort_by(double_order);
                            Values::Doubles(doubles)
                        }
                    }
                };
                entries.push((doc, values));
            }
            out.push(entries);
        }
        Ok(out)
    }
}

/// A refusal of what a script returned, as the aggregation's error
fn script_failure(e: es_index::errors::EsException) -> DslError {
    DslError { kind: "script_exception", exception: Some(Box::new(e)), ..parsing(String::new()) }
}

/// A terms aggregation over a script's values: MapStringTermsAggregator
/// (the map mode: no ordinals), or NumericTermsAggregator's DoubleTerms
/// and LongTerms; each doc's distinct values counted once. With
/// min_doc_count 0, collectZeroDocEntriesIfNeeded runs the script over
/// every live doc of each segment for the keys of no matching doc,
/// unless ordering by count desc finds `size` keys already.
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_terms(
    built: &Built,
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
    size: usize,
    order: &TermsOrder,
    opts: &TermsOpts,
) -> Result<ShardAgg, DslError> {
    let (shard_size, shard_min) = opts.adjusted(size, order);
    // (the hint is read, whatever the mode a source without ordinals takes)
    opts.execution_mode(false)?;
    let thresholds = Thresholds { shard_size, shard_min, order, below_min_uncounted: false };
    let mut doc_counts = Vec::with_capacity(reader.leaves.len());
    for leaf in &reader.leaves {
        doc_counts.push(DocCounts::load(leaf).map_err(internal)?);
    }
    // every live doc of each segment, for the keys at 0
    let live_docs = || -> Vec<Vec<i32>> {
        reader
            .leaves
            .iter()
            .map(|leaf| (0..leaf.seg.max_doc as i32).filter(|d| leaf.live.as_ref().is_none_or(|l| l[*d as usize])).collect())
            .collect()
    };
    let floating = matches!(built.read, Read::Doubles | Read::FieldDoubles);
    match built.read {
        Read::Bytes | Read::FieldBytes => {
            let filter = match &opts.include_exclude {
                Some(ie) => Some(include_exclude::bytes_filter(ie, &spec.name, KeyFormat::Raw)?),
                None => None,
            };
            let accept = |k: &[u8]| filter.as_ref().is_none_or(|f| f.accept(k));
            let keys = |v: Values| match v {
                Values::Bytes(mut keys) => {
                    keys.dedup();
                    keys
                }
                _ => unreachable!("bytes"),
            };
            let values = built.values(reader, matching, spec, r, types)?;
            let keyed: Vec<Vec<(i32, Vec<u8>, u64)>> = values
                .into_iter()
                .zip(&doc_counts)
                .map(|(leaf, counts)| {
                    leaf.into_iter()
                        .flat_map(|(doc, v)| keys(v).into_iter().map(move |k| (doc, k)))
                        .filter(|(_, k)| accept(k))
                        .map(|(doc, k)| (doc, k, counts.of(doc)))
                        .collect()
                })
                .collect();
            let mut zero_keys = Vec::new();
            if opts.min_doc_count == 0 && !enough(&keyed, order, size) {
                for (_, v) in built.values(reader, &live_docs(), spec, r, types)?.into_iter().flatten() {
                    zero_keys.extend(keys(v).into_iter().filter(|k| accept(k)));
                }
            }
            let (b, other) = terms_buckets(reader, keyed, zero_keys, spec, r, types, &thresholds)?;
            Ok(ShardAgg::Terms { buckets: TermBuckets::Bytes(KeyFormat::Raw, b), other, shard_size, no_values: false })
        }
        _ => {
            let filter = match &opts.include_exclude {
                Some(ie) if floating => Some(include_exclude::long_filter(ie, &spec.name, include_exclude::double_value)?),
                Some(ie) => Some(include_exclude::long_filter(ie, &spec.name, |t| include_exclude::long_value(Format::Raw, t))?),
                None => None,
            };
            let accept = |k: i64| filter.as_ref().is_none_or(|f| f.accept(k));
            // the doubles as sortable longs (DoubleTerms' keys)
            let keys = |v: Values| {
                let mut keys: Vec<i64> = match v {
                    Values::Doubles(d) => d.into_iter().map(double_to_sortable_long).collect(),
                    Values::Longs(l) => l,
                    Values::Bytes(_) => unreachable!("numbers"),
                };
                keys.dedup();
                keys
            };
            let values = built.values(reader, matching, spec, r, types)?;
            let keyed: Vec<Vec<(i32, i64, u64)>> = values
                .into_iter()
                .zip(&doc_counts)
                .map(|(leaf, counts)| {
                    leaf.into_iter()
                        .flat_map(|(doc, v)| keys(v).into_iter().map(move |k| (doc, k)))
                        .filter(|(_, k)| accept(*k))
                        .map(|(doc, k)| (doc, k, counts.of(doc)))
                        .collect()
                })
                .collect();
            let mut zero_keys = Vec::new();
            if opts.min_doc_count == 0 && !enough(&keyed, order, size) {
                for (_, v) in built.values(reader, &live_docs(), spec, r, types)?.into_iter().flatten() {
                    zero_keys.extend(keys(v).into_iter().filter(|k| accept(*k)));
                }
            }
            let (b, other) = terms_buckets(reader, keyed, zero_keys, spec, r, types, &thresholds)?;
            let format = r.format.unwrap_or(Format::Raw);
            let buckets = if floating { TermBuckets::Double(format, b) } else { TermBuckets::Long(format, b) };
            Ok(ShardAgg::Terms { buckets, other, shard_size, no_values: false })
        }
    }
}

/// Whether ordering by count desc has `size` distinct keys already (the
/// zero-count keys are then not collected)
fn enough<K: Eq + std::hash::Hash>(keyed: &[Vec<(i32, K, u64)>], order: &TermsOrder, size: usize) -> bool {
    let distinct: std::collections::HashSet<&K> = keyed.iter().flatten().map(|(_, k, _)| k).collect();
    order.is_count_desc() && distinct.len() >= size
}

/// A metric aggregation over a script's values: the count, extremes and
/// compensated sums of the doubles (value_count: the number of values)
pub(super) fn collect_metric(
    built: &Built,
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    r: &Resolved,
    types: &FieldTypes,
) -> Result<ShardAgg, DslError> {
    let values = built.values(reader, matching, spec, r, types)?;
    let (mut count, mut min, mut max) = (0u64, f64::INFINITY, f64::NEG_INFINITY);
    let (mut sum, mut sum_of_squares) = (super::Kahan::new(), super::Kahan::new());
    for (_, v) in values.into_iter().flatten() {
        let doubles: Vec<f64> = match v {
            Values::Doubles(d) => d,
            Values::Longs(l) => l.into_iter().map(|x| x as f64).collect(),
            // value_count counts the values
            Values::Bytes(b) => {
                count += b.len() as u64;
                continue;
            }
        };
        for x in doubles {
            count += 1;
            min = super::java_min(min, x);
            max = super::java_max(max, x);
            sum.add(x);
            sum_of_squares.add(x * x);
        }
    }
    let format = match spec.kind {
        AggKind::ValueCount => Format::Raw,
        _ => r.format.unwrap_or(Format::Raw),
    };
    Ok(ShardAgg::Metric {
        format,
        mapped: true,
        count,
        min,
        max,
        sum: sum.value,
        sum_of_squares: sum_of_squares.value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_values_convert_as_java_numbers() {
        assert_eq!(to_double(&PValue::Int(3)).unwrap(), 3.0);
        assert_eq!(to_double(&PValue::Bool(true)).unwrap(), 1.0);
        assert_eq!(to_long(&PValue::Double(2.9)).unwrap(), 2);
        let e = to_double(&PValue::str("x")).unwrap_err();
        assert_eq!(e.reason, "Unsupported script value [x], expected a number, date, or boolean");
        // a Character is no Number
        assert!(to_double(&PValue::Char(65)).is_err());
        let e = run_as_number(&PValue::Null, "doubleValue").unwrap_err();
        assert_eq!(e.kind, "null_pointer_exception");
        let mut d = vec![1.0, -0.0, f64::NAN, 0.0, -1.0];
        d.sort_by(double_order);
        assert_eq!(format!("{d:?}"), "[-1.0, -0.0, 0.0, 1.0, NaN]");
    }
}
