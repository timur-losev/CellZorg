// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/aggregations/src/main/java/org/elasticsearch/aggregations/metric/:
//   MatrixStatsParser.java, ArrayValuesSourceParser.java (parse, token,
//     parseMissingAndAdd)
//   MatrixStatsAggregationBuilder.java, ArrayValuesSourceAggregationBuilder.java
//     (resolveConfig, LeafOnly)
//   MatrixStatsAggregatorFactory.java, ArrayValuesSourceAggregatorFactory.java
//     (createInternal, doCreateInternal)
//   ArrayValuesSource.java (NumericArrayValuesSource.getField)
//   MatrixStatsAggregator.java (getLeafCollector, includeDocument,
//     buildAggregation)
//   RunningStats.java (add, updateCovariance, missingFieldNames, merge,
//     mergeCovariance)
//   MatrixStatsResults.java (compute, getValFromUpperTriangularMatrix)
//   InternalMatrixStats.java (doXContentBody, getProperty, getLeaderReducer)
// and (from the repository root) server/src/main/java/org/elasticsearch/:
//   search/aggregations/support/ValuesSourceConfig.java (internalResolve,
//     hasValues), CoreValuesSourceType.java (NUMERIC.replaceMissing),
//   search/aggregations/AggregationErrors.java (unsupportedValuesSourceType),
//   search/MultiValueMode.java (select), common/util/Maps.java
//     (newMapWithExpectedSize)
//
// The `matrix_stats` aggregation: over the docs holding a value in every
// field, each field's count, mean, variance, skewness and kurtosis, and the
// covariance and correlation of each pair of fields. Each shard keeps the
// running moments (RunningStats); the reduce merges them and the final
// results normalise them.
//
// The fields run in the iteration order of the java.util.HashMaps the
// factory passes them through (the configs map, the values sources map,
// then one pre-sized for them): that order picks which field of a pair
// keys the covariance's upper triangle, and so the operand order of its
// floating-point updates. The response lists the fields in the order of
// the reduced counts map.
//
// A field whose values source is not numeric (a keyword or ip field, or an
// unmapped field given a `missing` value, which resolves to the KEYWORD
// default) fails the shard as in Elasticsearch, the values source named by
// its Object.toString: the identity hash there is per JVM start, so the
// message carries a hash computed from the class name (DIVERGENCES D-0095).

use std::sync::Arc;

use core_codec_lucene::java_hash::{string_hash_code, JavaHashSet};
use core_codec_lucene::reader::IndexReader;
use serde_json::{Map, Value};

use super::composite::reduce_failure;
use super::reduced::{Prop, Property, PathError, Reduced};
use super::weighted_avg::{self, FieldConfig, Numeric, Side};
use super::{token_name, unsupported, AggKind, ShardAgg};
use crate::dsl::{DslError, FieldKind, FieldTypes};
use crate::function_score::MultiValueMode;
use crate::json::string;
use crate::sort::json_double;

pub const NAME: &str = "matrix_stats";

/// A `missing` value as XContentParser.objectText gave it
#[derive(Clone, Debug, PartialEq)]
pub enum Missing {
    Number(f64),
    Text(String),
}

/// MatrixStatsAggregationBuilder
#[derive(Clone, Debug, PartialEq)]
pub struct MatrixSpec {
    /// the fields, in request order (a list: duplicates kept)
    pub(crate) fields: Vec<String>,
    /// the missing map, in request order
    pub(crate) missing: Vec<(String, Missing)>,
    pub(crate) format: Option<String>,
    pub(crate) mode: MultiValueMode,
}

fn parsing(reason: String) -> DslError {
    DslError { kind: "parsing_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", reason, to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// ArrayValuesSourceParser.parse with MatrixStatsParser.token: `fields` (a
/// string or an array of strings), `format`, `missing` (an object), `mode`
/// (a string); scripts and value type hints are refused.
pub(super) fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let unexpected = |token: &str, field: &str| parsing(format!("Unexpected token {token} [{field}] in [{name}]."));
    let no_scripts = |token: &str, field: &str| {
        parsing(format!("Unexpected token {token} [{field}] in [{name}]. Multi-field aggregations do not support scripts."))
    };
    let mut fields: Option<Vec<String>> = None;
    let mut format = None;
    let mut missing: Option<Vec<(String, Missing)>> = None;
    let mut mode: Option<String> = None;
    for (k, v) in b {
        let token = token_name(v);
        match v {
            Value::String(s) => match k.as_str() {
                "fields" => fields = Some(vec![s.clone()]),
                "format" => format = Some(s.clone()),
                "value_type" | "valueType" => return Err(no_scripts(token, k)),
                "mode" => mode = Some(s.clone()),
                _ => return Err(unexpected(token, k)),
            },
            Value::Object(o) => match k.as_str() {
                "missing" => {
                    let mut map: Vec<(String, Missing)> = Vec::new();
                    for (field, value) in o {
                        // parseMissingAndAdd: objectText of the value
                        let m = match value {
                            Value::Number(n) => Missing::Number(n.as_f64().unwrap_or(f64::NAN)),
                            Value::String(s) => Missing::Text(s.clone()),
                            Value::Bool(b) => Missing::Text(b.to_string()),
                            // a null missing value is none
                            Value::Null => continue,
                            other => {
                                return Err(unsupported(format!(
                                    "[{NAME}] a missing value of type {} is not supported yet",
                                    token_name(other)
                                )))
                            }
                        };
                        map.retain(|(f, _)| f != field);
                        map.push((field.clone(), m));
                    }
                    missing = Some(map);
                }
                "script" => return Err(no_scripts(token, k)),
                _ => return Err(unexpected(token, k)),
            },
            Value::Array(items) => match k.as_str() {
                "script" => return Err(no_scripts(token, k)),
                "fields" => {
                    let mut list = Vec::with_capacity(items.len());
                    for item in items {
                        match item {
                            Value::String(s) => list.push(s.clone()),
                            other => return Err(unexpected(token_name(other), k)),
                        }
                    }
                    fields = Some(list);
                }
                _ => return Err(unexpected(token, k)),
            },
            _ => return Err(unexpected(token, k)),
        }
    }
    let mode = match mode {
        // MultiValueMode.fromString
        Some(text) => MultiValueMode::from_text(&text).map_err(|e| iae(e.reason))?,
        None => MultiValueMode::Avg,
    };
    let spec = MatrixSpec { fields: fields.unwrap_or_default(), missing: missing.unwrap_or_default(), format, mode };
    Ok((AggKind::MatrixStats(Box::new(spec)), String::new()))
}

/// A field's resolved values source on one shard
#[derive(Clone, Debug)]
enum FieldSource {
    Numeric(Side),
    /// a ValuesSource.Bytes, by its toString
    Bytes(String),
}

/// The numeric values sources of a shard, in the order of the factory's
/// maps; None when no field has values (createUnmapped)
#[derive(Clone, Debug)]
pub struct Sources {
    fields: Option<Vec<(FieldConfig, Side)>>,
}

/// The fields in the order `new HashMap<>(capacity)`s filled with them in
/// the given order iterate
fn hash_ordered(fields: Vec<String>, capacity: usize) -> Vec<String> {
    crate::profile::hash_map_ordered(fields.into_iter().map(|f| (f, ())).collect(), capacity)
        .into_iter()
        .map(|(f, ())| f)
        .collect()
}

/// Object.toString of a values source: the class name and its identity
/// hash, here a hash of the class name (DIVERGENCES D-0095)
fn object_text(class: &str) -> String {
    format!("{class}@{:x}", string_hash_code(class) as u32)
}

/// The KEYWORD (or IP) values source of a field:
/// ValuesSource.Bytes.WithOrdinals.FieldData, or for `missing` on an
/// unmapped field MissingValues' anonymous replacement of the empty one
/// (the sixth anonymous class of MissingValues).
fn bytes_source(missing: bool) -> String {
    if missing {
        format!(
            "anon ValuesSource.Bytes.WithOrdinals of [{}]",
            object_text("org.elasticsearch.search.aggregations.support.MissingValues$6")
        )
    } else {
        object_text("org.elasticsearch.search.aggregations.support.ValuesSource$Bytes$WithOrdinals$FieldData")
    }
}

/// ValuesSourceConfig.resolveUnregistered of one field against the KEYWORD
/// default, then hasValues: None for an unmapped field without `missing`.
fn resolve_field(field: &str, missing: Option<&Missing>, types: &FieldTypes, index: &str) -> Result<Option<FieldSource>, DslError> {
    types.require_mapped(field)?;
    if let Some(e) = types.unsearchable(field) {
        return Err(e);
    }
    let kind = types.kind(field);
    if let FieldKind::Runtime(_) = kind {
        return Err(crate::runtime_fields::not_supported("an aggregation", field));
    }
    let mapped = types.mapped(field);
    let values = match kind {
        FieldKind::Unmapped => {
            return Ok(missing.map(|_| FieldSource::Bytes(bytes_source(true))));
        }
        FieldKind::Text => {
            let readable = mapped.is_some_and(|m| m.doc_values || m.text_fielddata.is_some());
            if !readable {
                return Err(iae(format!(
                    "Fielddata is disabled on [{field}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to load field data by uninverting the inverted index. Note that this can use significant memory."
                )));
            }
            return Err(unsupported(format!("[{NAME}] on the text field [{field}] is not supported yet")));
        }
        FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Keyword | FieldKind::Ip => {
            let m = mapped.expect("a mapped field");
            // the fielddataBuilder's failIfNoDocValues
            if !m.doc_values {
                return Err(iae(format!(
                    "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
                    m.type_name
                )));
            }
            match kind {
                FieldKind::Number(t) if t.is_integral() => Numeric::Long { nanos: false },
                FieldKind::Number(t) => Numeric::Double(t),
                FieldKind::Boolean => Numeric::Long { nanos: false },
                FieldKind::Date(_, resolution) => Numeric::Long { nanos: resolution == es_data::date::Resolution::Nanoseconds },
                // KEYWORD and IP both read ordinals
                FieldKind::Keyword | FieldKind::Ip if missing.is_none() => {
                    return Ok(Some(FieldSource::Bytes(bytes_source(false))))
                }
                _ => {
                    return Err(unsupported(format!(
                        "[{NAME}] on the field [{field}] of type [{}]{} is not supported yet",
                        m.type_name,
                        if missing.is_some() { " with a missing value" } else { "" }
                    )))
                }
            }
        }
        other => return Err(unsupported(format!("[{NAME}] on the field [{field}] ({other:?}) is not supported yet"))),
    };
    // CoreValuesSourceType.NUMERIC.replaceMissing: a Number as is, else the
    // text through the format's parseDouble (RAW: Double.parseDouble)
    let missing = match missing {
        None => None,
        Some(Missing::Number(n)) => Some(*n),
        Some(Missing::Text(text)) => {
            if !matches!(kind, FieldKind::Number(_)) {
                return Err(unsupported(format!("[{NAME}] a missing value given as a string on the field [{field}] is not supported yet")));
            }
            Some(es_data::java_fmt::java_parse_double(text).map_err(|e| match e {
                es_data::java_fmt::JavaNumberError::Format(m) => {
                    DslError { kind: "number_format_exception", ..iae(m) }
                }
                es_data::java_fmt::JavaNumberError::Unsupported(m) => {
                    unsupported(format!("[{NAME}] missing given as a {m} is not supported yet"))
                }
            })?)
        }
    };
    Ok(Some(FieldSource::Numeric(Side::new(Some(values), missing))))
}

/// ArrayValuesSourceAggregationBuilder.resolveConfig and the factory's
/// createInternal / doCreateInternal on one shard, for the aggregation
/// named `name`.
pub(super) fn resolve(name: &str, spec: &MatrixSpec, types: &FieldTypes, index: &str) -> Result<Sources, DslError> {
    if spec.format.is_some() {
        return Err(unsupported(format!("[{NAME}] option [format] is not supported yet")));
    }
    // resolveConfig: a HashMap of the configs, by field
    let configs = hash_ordered(spec.fields.clone(), 16);
    // createInternal: a HashMap of the configs that have values
    let mut with_values: Vec<(String, FieldSource)> = Vec::new();
    for field in configs {
        let missing = spec.missing.iter().find(|(f, _)| *f == field).map(|(_, m)| m);
        if let Some(source) = resolve_field(&field, missing, types, index)? {
            with_values.push((field, source));
        }
    }
    if with_values.is_empty() {
        return Ok(Sources { fields: None });
    }
    // doCreateInternal: Maps.newMapWithExpectedSize, filled in the values
    // sources' order, each checked to be numeric
    let mut typed = Vec::with_capacity(with_values.len());
    for (field, source) in with_values {
        match source {
            FieldSource::Numeric(side) => typed.push((field, side)),
            FieldSource::Bytes(text) => {
                return Err(iae(format!("ValuesSource type [{text}] is not supported for aggregation [{name}]")));
            }
        }
    }
    let capacity = crate::profile::maps_capacity(typed.len());
    let order = hash_ordered(typed.iter().map(|(f, _)| f.clone()).collect(), capacity);
    let fields = order
        .into_iter()
        .map(|f| {
            let side = typed.iter().find(|(t, _)| *t == f).expect("an ordered field").1;
            (FieldConfig { field: f, missing: None }, side)
        })
        .collect();
    Ok(Sources { fields: Some(fields) })
}

/// RunningStats' moments of one field
#[derive(Clone, Debug, PartialEq)]
struct Moments {
    count: i64,
    sum: f64,
    mean: f64,
    variance: f64,
    skewness: f64,
    kurtosis: f64,
}

/// RunningStats: the doc count, each field's moments and the covariances'
/// upper triangle (a row per field, a column per field after it). The
/// maps are kept in the order their keys were first put; the order a
/// java.util.HashMap iterates is derived where it shows (render).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunningStats {
    doc_count: i64,
    fields: Vec<(String, Moments)>,
    covariances: Vec<(String, Vec<(String, f64)>)>,
}

fn get<'a, V>(map: &'a [(String, V)], key: &str) -> Option<&'a V> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn get_mut<'a, V>(map: &'a mut [(String, V)], key: &str) -> Option<&'a mut V> {
    map.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
}

impl RunningStats {
    /// add: one doc's values of the fields
    fn add(&mut self, names: &[String], vals: &[f64]) {
        self.doc_count += 1;
        let dc = self.doc_count;
        let n = dc as f64;
        let mut deltas = Vec::with_capacity(names.len());
        for (name, &v) in names.iter().zip(vals) {
            match get_mut(&mut self.fields, name) {
                Some(m) => {
                    m.count += 1;
                    m.sum = v + m.sum;
                    deltas.push(v * n - m.sum);
                    // the running mean, variance, skewness and kurtosis
                    let m1 = m.mean;
                    let d = v - m1;
                    m.mean = m1 + d / n;
                    let dn = d / n;
                    let t1 = d * dn * (dc - 1) as f64;
                    let m2 = m.variance;
                    m.variance = m2 + t1;
                    let m3 = m.skewness;
                    m.skewness = m3 + (t1 * dn * (n - 2.0) - 3.0 * dn * m2);
                    let dn2 = dn * dn;
                    let m4 = t1 * dn2 * (dc.wrapping_mul(dc) as f64 - 3.0 * n + 3.0) + 6.0 * dn2 * m2 - 4.0 * dn * m3;
                    m.kurtosis += m4;
                }
                None => {
                    // the count and sum start from 0 (an int 0 widened)
                    let sum = v + 0.0;
                    deltas.push(v * n - sum);
                    self.fields.push((
                        name.clone(),
                        Moments { count: 1, sum, mean: v, variance: 0.0, skewness: 0.0, kurtosis: 0.0 },
                    ));
                }
            }
        }
        self.update_covariance(names, &deltas);
    }

    /// updateCovariance: each field's row holds the fields after it
    fn update_covariance(&mut self, names: &[String], deltas: &[f64]) {
        let dc = self.doc_count as f64;
        for (i, name) in names.iter().enumerate() {
            let d_r = deltas[i];
            let mut row = match get(&self.covariances, name) {
                Some(r) => r.clone(),
                None => Vec::new(),
            };
            for (j, c) in names.iter().enumerate().skip(i + 1) {
                match get_mut(&mut row, c) {
                    Some(v) => *v += 1.0 / (dc * (dc - 1.0)) * d_r * deltas[j],
                    None => row.push((c.clone(), 0.0)),
                }
            }
            if !row.is_empty() {
                match get_mut(&mut self.covariances, name) {
                    Some(r) => *r = row,
                    None => self.covariances.push((name.clone(), row)),
                }
            }
        }
    }

    /// missingFieldNames: the fields only one side holds, sorted (the
    /// TreeSet of the failure)
    pub(super) fn missing_field_names(&self, other: &RunningStats) -> Vec<String> {
        if self.doc_count == 0 || other.doc_count == 0 {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        for (k, _) in &self.fields {
            if get(&other.fields, k).is_none() {
                out.push(k.clone());
            }
        }
        for (k, _) in &other.fields {
            if get(&self.fields, k).is_none() {
                out.push(k.clone());
            }
        }
        out.sort();
        out
    }

    /// merge: the moments of two sets of docs combined
    pub(super) fn merge(&mut self, other: &RunningStats) {
        if self.doc_count == 0 {
            for (name, m) in &other.fields {
                self.fields.push((name.clone(), m.clone()));
                if let Some(row) = get(&other.covariances, name) {
                    self.covariances.push((name.clone(), row.clone()));
                }
                self.doc_count = other.doc_count;
            }
            return;
        }
        let n_a = self.doc_count as f64;
        let n_b = other.doc_count as f64;
        self.doc_count += other.doc_count;
        let dc = self.doc_count;
        let total = dc as f64;
        let mut deltas: Vec<(String, f64)> = Vec::with_capacity(other.fields.len());
        for (name, b) in &other.fields {
            // (a field the other holds and this does not fails
            // missingFieldNames first)
            let a = get_mut(&mut self.fields, name).expect("missingFieldNames checked");
            let (mean_a, var_a, skew_a, kurt_a) = (a.mean, a.variance, a.skewness, a.kurtosis);
            let (mean_b, var_b, skew_b, kurt_b) = (b.mean, b.variance, b.skewness, b.kurtosis);
            a.count += b.count;
            a.mean = (n_a * a.mean + n_b * b.mean) / (n_a + n_b);
            deltas.push((name.clone(), b.sum / n_b - a.sum / n_a));
            a.sum += b.sum;
            let d = mean_b - mean_a;
            let d2 = d * d;
            let d3 = d * d2;
            let d4 = d2 * d2;
            let n2 = dc.wrapping_mul(dc) as f64;
            let n_a2 = n_a * n_a;
            let n_b2 = n_b * n_b;
            a.variance = var_a + var_b + d2 * n_a * other.doc_count as f64 / total;
            let new_skew = skew_a + skew_b + d3 * n_a * n_b * (n_a - n_b) / n2;
            a.skewness = new_skew + 3.0 * d * (n_a * var_b - n_b * var_a) / total;
            let nk = kurt_a + kurt_b + d4 * n_a * n_b * (n_a2 - n_a * n_b + n_b2) / (n2 * total);
            a.kurtosis = nk + 6.0 * d2 * (n_a2 * var_b + n_b2 * var_a) / n2 + 4.0 * d * (n_a * skew_b - n_b * skew_a) / total;
        }
        self.merge_covariance(other, &deltas);
    }

    /// mergeCovariance
    fn merge_covariance(&mut self, other: &RunningStats, deltas: &[(String, f64)]) {
        let count_a = (self.doc_count - other.doc_count) as f64;
        let f = count_a * other.doc_count as f64 / self.doc_count as f64;
        for (name, _) in &other.fields {
            let d_r = *get(deltas, name).expect("a delta per field");
            let Some(row) = get_mut(&mut self.covariances, name) else { continue };
            for (c, v) in row.iter_mut() {
                let other_value = match get(&other.covariances, name).and_then(|r| get(r, c)) {
                    Some(o) => *o,
                    // the pair keyed the other way round there
                    None => get(&other.covariances, c).and_then(|r| get(r, name)).copied().unwrap_or(f64::NAN),
                };
                let delta_c = get(deltas, c).copied().unwrap_or(f64::NAN);
                *v += other_value + f * d_r * delta_c;
            }
        }
    }
}

/// The order a `new HashMap<>()` filled with `keys` (by put, in this
/// order) iterates them
fn java_order<V: Clone>(entries: &[(String, V)]) -> Vec<(String, V)> {
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| entries[i].clone()).collect()
}

impl RunningStats {
    /// RunningStats' stream form: its maps in the order their HashMaps
    /// iterate (each filled by put in the order kept here)
    pub(super) fn to_wire(&self) -> es_transport::aggregations::MatrixRunningStats {
        let fields = java_order(&self.fields);
        let part = |f: fn(&Moments) -> f64| fields.iter().map(|(k, m)| (k.clone(), f(m))).collect::<Vec<_>>();
        let rows: Vec<(String, Vec<(String, f64)>)> = self.covariances.iter().map(|(k, row)| (k.clone(), java_order(row))).collect();
        es_transport::aggregations::MatrixRunningStats {
            doc_count: self.doc_count,
            field_sum: part(|m| m.sum),
            counts: fields.iter().map(|(k, m)| (k.clone(), m.count)).collect(),
            means: part(|m| m.mean),
            variances: part(|m| m.variance),
            skewness: part(|m| m.skewness),
            kurtosis: part(|m| m.kurtosis),
            covariances: java_order(&rows),
        }
    }

    /// RunningStats(StreamInput): the maps as read, in their iteration
    /// order (a copy put in that order iterates the same)
    pub(super) fn from_wire(w: &es_transport::aggregations::MatrixRunningStats) -> RunningStats {
        let value = |m: &[(String, f64)], k: &str| m.iter().find(|(f, _)| f == k).map_or(f64::NAN, |(_, v)| *v);
        let fields = w
            .means
            .iter()
            .map(|(k, mean)| {
                let count = w.counts.iter().find(|(f, _)| f == k).map_or(0, |(_, c)| *c);
                let m = Moments {
                    count,
                    sum: value(&w.field_sum, k),
                    mean: *mean,
                    variance: value(&w.variances, k),
                    skewness: value(&w.skewness, k),
                    kurtosis: value(&w.kurtosis, k),
                };
                (k.clone(), m)
            })
            .collect();
        RunningStats { doc_count: w.doc_count, fields, covariances: w.covariances.clone() }
    }
}

/// MatrixStatsResults: the reduced moments normalised, and the
/// correlations
#[derive(Clone, Debug, Default)]
pub struct Results {
    stats: RunningStats,
    correlation: Vec<(String, Vec<(String, f64)>)>,
}

impl Results {
    /// compute
    fn of(mut stats: RunningStats) -> Results {
        let n = stats.doc_count as f64;
        let n_m1 = n - 1.0;
        for (_, m) in stats.fields.iter_mut() {
            let var = m.variance;
            m.skewness = n.sqrt() * m.skewness / var.powf(1.5);
            m.kurtosis = n * m.kurtosis / (var * var);
            m.variance /= n_m1;
        }
        let mut correlation = Vec::with_capacity(stats.covariances.len());
        for (row_name, row) in stats.covariances.iter_mut() {
            let var_r = get(&stats.fields, row_name).map_or(f64::NAN, |m| m.variance);
            let mut cor_row = Vec::with_capacity(row.len());
            for (col_name, cov) in row.iter_mut() {
                *cov /= n_m1;
                let var_c = get(&stats.fields, col_name).map_or(f64::NAN, |m| m.variance);
                // no variance in the data: the correlation is NaN
                let cor = if var_r == 0.0 || var_c == 0.0 { f64::NAN } else { *cov / (var_r.sqrt() * var_c.sqrt()) };
                cor_row.push((col_name.clone(), cor));
            }
            correlation.push((row_name.clone(), cor_row));
        }
        Results { stats, correlation }
    }

    fn moments(&self, field: &str) -> Option<&Moments> {
        get(&self.stats.fields, field)
    }

    /// getCovariance: the variance on the diagonal
    fn covariance(&self, x: &str, y: &str) -> Result<f64, DslError> {
        if x == y {
            return self.moments(x).map(|m| m.variance).ok_or_else(|| iae(format!("field {x} does not exist")));
        }
        upper_triangular(&self.stats.covariances, x, y)
    }

    /// getCorrelation: 1 on the diagonal
    fn correlation(&self, x: &str, y: &str) -> Result<f64, DslError> {
        if x == y {
            return Ok(1.0);
        }
        upper_triangular(&self.correlation, x, y)
    }

    /// The fields in the iteration order of the counts map: a HashMap the
    /// first merge filled
    fn field_order(&self) -> Vec<String> {
        let mut set = JavaHashSet::new();
        for (k, _) in &self.stats.fields {
            set.insert(k);
        }
        set.iter().map(str::to_string).collect()
    }
}

/// getValFromUpperTriangularMatrix
fn upper_triangular(map: &[(String, Vec<(String, f64)>)], x: &str, y: &str) -> Result<f64, DslError> {
    let row_x = get(map, x);
    let row_y = get(map, y);
    if row_x.is_none() && row_y.is_none() {
        return Err(iae(format!("neither field {x} nor {y} exist")));
    }
    let value = match row_x.and_then(|r| get(r, y)) {
        Some(v) => Some(*v),
        None => row_y.and_then(|r| get(r, x)).copied(),
    };
    value.ok_or_else(|| iae(format!("Coefficient not computed between fields: {x} and {y}")))
}

/// MatrixStatsAggregator on one shard: the running stats of the docs with
/// a value of every field (none when no doc has: buildAggregation's null
/// stats, or an unmapped aggregator)
pub(super) fn collect(reader: &IndexReader, matching: &[Vec<i32>], spec: &MatrixSpec, sources: &Sources) -> Result<ShardAgg, DslError> {
    let Some(fields) = &sources.fields else {
        return Ok(ShardAgg::MatrixStats(None));
    };
    let names: Vec<String> = fields.iter().map(|(c, _)| c.field.clone()).collect();
    let mut stats: Option<RunningStats> = None;
    let mut vals = vec![0.0; names.len()];
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let mut per_field = Vec::with_capacity(fields.len());
        for (config, side) in fields {
            per_field.push(weighted_avg::leaf_values(leaf, config, *side, docs)?);
        }
        'docs: for i in 0..docs.len() {
            // includeDocument: every field has a value, none -Infinity
            for (f, values) in per_field.iter().enumerate() {
                let v = &values[i];
                if v.is_empty() {
                    continue 'docs;
                }
                // MultiValueMode.select: a single value as is
                let value = if v.len() == 1 { v[0] } else { spec.mode.pick(v) };
                if value == f64::NEG_INFINITY {
                    continue 'docs;
                }
                vals[f] = value;
            }
            stats.get_or_insert_with(RunningStats::default).add(&names, &vals);
        }
    }
    Ok(ShardAgg::MatrixStats(stats.map(Box::new)))
}

/// What getProperty reads: the final results
pub(crate) type Props = Results;

/// InternalMatrixStats' leader reducer (final) and doXContentBody
pub(super) fn reduce(name: &str, aggs: &[&ShardAgg]) -> Result<Reduced, DslError> {
    let mut running: Option<RunningStats> = None;
    for a in aggs {
        let ShardAgg::MatrixStats(stats) = a else { unreachable!("a matrix_stats' shard results are matrix stats") };
        let Some(stats) = stats else { continue };
        let r = running.get_or_insert_with(RunningStats::default);
        let missing = r.missing_field_names(stats);
        if !missing.is_empty() {
            return Err(reduce_failure(iae(format!(
                "Aggregation [{name}] all fields must exist in all indices, but some indices are missing these fields [{}]",
                missing.join(", ")
            ))));
        }
        r.merge(stats);
    }
    // all stats null: an empty MatrixStatsResults
    let mut results = running.map(Results::of).unwrap_or_default();
    // InternalMatrixStats.finalizeSampling (MatrixStatsResults): the
    // counts scaled up after the results are computed
    results.stats.doc_count = super::random_sampler::up_signed(results.stats.doc_count);
    for (_, m) in results.stats.fields.iter_mut() {
        m.count = super::random_sampler::up_signed(m.count);
    }
    let mut json = format!(r#"{{"doc_count":{}"#, results.stats.doc_count);
    let order = results.field_order();
    if !order.is_empty() {
        json.push_str(r#","fields":["#);
        for (i, field) in order.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            let m = results.moments(field).expect("an ordered field");
            json.push_str(&format!(
                r#"{{"name":{},"count":{},"mean":{},"variance":{},"skewness":{},"kurtosis":{},"covariance":{{"#,
                string(field),
                m.count,
                json_double(m.mean),
                json_double(m.variance),
                json_double(m.skewness),
                json_double(m.kurtosis)
            ));
            for (j, b) in order.iter().enumerate() {
                if j > 0 {
                    json.push(',');
                }
                json.push_str(&format!("{}:{}", string(b), json_double(results.covariance(field, b)?)));
            }
            json.push_str(r#"},"correlation":{"#);
            for (j, b) in order.iter().enumerate() {
                if j > 0 {
                    json.push(',');
                }
                json.push_str(&format!("{}:{}", string(b), json_double(results.correlation(field, b)?)));
            }
            json.push_str("}}");
        }
        json.push(']');
    }
    json.push('}');
    Ok(Reduced::leaf(name, NAME, "InternalMatrixStats", json, Prop::Matrix(Arc::new(results))))
}

/// InternalMatrixStats.getProperty
pub(super) fn property<'a>(name: &str, results: &'a Props, path: &[String]) -> Result<Property<'a>, PathError> {
    let failure = |reason: String| PathError::Failure(iae(reason));
    let known = ["counts", "means", "variances", "skewness", "kurtosis", "covariance", "correlation"];
    match path {
        [] => Ok(Property::Other("InternalMatrixStats")),
        [element] => {
            if known.contains(&element.as_str()) {
                // Collections.unmodifiableMap
                Ok(Property::Other("UnmodifiableMap"))
            } else {
                Err(failure(format!("Found unknown path element [{element}] in [{name}]")))
            }
        }
        [field, element] => {
            // the field's leading and trailing quotes dropped
            let field = field.trim_start_matches(['"', '\'']).trim_end_matches(['"', '\'']);
            let checked = |pick: fn(&Moments) -> f64| match results.moments(field) {
                Some(m) => Ok(Property::Number(pick(m))),
                None => Err(failure(format!("field {field} does not exist"))),
            };
            match element.as_str() {
                "counts" => Ok(Property::Number(results.moments(field).map_or(0.0, |m| m.count as f64))),
                "means" => checked(|m| m.mean),
                "variances" | "covariance" => checked(|m| m.variance),
                "skewness" => checked(|m| m.skewness),
                "kurtosis" => checked(|m| m.kurtosis),
                "correlation" => Ok(Property::Number(1.0)),
                _ => Err(failure(format!("Found unknown path element [{element}] in [{name}]"))),
            }
        }
        _ => Err(failure(format!("path not supported for [{name}]: [{}]", path.join(", ")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_json(s: &str) -> Result<MatrixSpec, DslError> {
        let v: Value = serde_json::from_str(s).unwrap();
        match parse("mfs", v.as_object().unwrap())?.0 {
            AggKind::MatrixStats(spec) => Ok(*spec),
            _ => unreachable!(),
        }
    }

    #[test]
    fn parses_like_the_array_values_source_parser() {
        let spec = parse_json(r#"{"fields":["a","b"],"missing":{"b":10,"a":"2.5"},"mode":"max"}"#).unwrap();
        assert_eq!(spec.fields, vec!["a", "b"]);
        assert_eq!(spec.missing, vec![("b".into(), Missing::Number(10.0)), ("a".into(), Missing::Text("2.5".into()))]);
        assert_eq!(spec.mode, MultiValueMode::Max);
        assert_eq!(parse_json(r#"{"fields":"a"}"#).unwrap().fields, vec!["a"]);

        let e = parse_json(r#"{"fields":["a"],"script":{"source":"1"}}"#).unwrap_err();
        assert_eq!(
            (e.kind, e.reason.as_str()),
            ("parsing_exception", "Unexpected token START_OBJECT [script] in [mfs]. Multi-field aggregations do not support scripts.")
        );
        let e = parse_json(r#"{"fields":["a"],"value_type":"long"}"#).unwrap_err();
        assert_eq!(e.reason, "Unexpected token VALUE_STRING [value_type] in [mfs]. Multi-field aggregations do not support scripts.");
        let e = parse_json(r#"{"fields":[1]}"#).unwrap_err();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER [fields] in [mfs].");
        let e = parse_json(r#"{"mode":3}"#).unwrap_err();
        assert_eq!(e.reason, "Unexpected token VALUE_NUMBER [mode] in [mfs].");
        let e = parse_json(r#"{"mode":"x"}"#).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "Illegal sort mode: x"));
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    /// the moments computed directly, the textbook way
    fn direct(xs: &[f64]) -> (f64, f64, f64, f64) {
        let n = xs.len() as f64;
        let mean = xs.iter().sum::<f64>() / n;
        let m2: f64 = xs.iter().map(|x| (x - mean).powi(2)).sum();
        let m3: f64 = xs.iter().map(|x| (x - mean).powi(3)).sum();
        let m4: f64 = xs.iter().map(|x| (x - mean).powi(4)).sum();
        (mean, m2 / (n - 1.0), n.sqrt() * m3 / m2.powf(1.5), n * m4 / (m2 * m2))
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
    }

    #[test]
    fn running_and_merged_moments_match_the_direct_ones() {
        let xs = [1.9, -5.2, 18.3, -53.2, -578.9, 16.2, -4222.63, 782.7, -1.2, 0.0, 0.1];
        let ys = [3.1, -3.4, 104.4, -322.4, 69.9, 17.2, 316.44, 789.7, 6.3, 1.11, 0.92];
        let fields = names(&["x", "y"]);
        // one shard, and the same docs split over two shards then merged
        let mut one = RunningStats::default();
        let (mut a, mut b) = (RunningStats::default(), RunningStats::default());
        for (i, (x, y)) in xs.iter().zip(&ys).enumerate() {
            one.add(&fields, &[*x, *y]);
            if i < 4 { a.add(&fields, &[*x, *y]) } else { b.add(&fields, &[*x, *y]) }
        }
        let mut merged = RunningStats::default();
        merged.merge(&a);
        merged.merge(&b);
        let (mean, var, skew, kurt) = direct(&xs);
        for stats in [one, merged] {
            let r = Results::of(stats);
            let m = r.moments("x").unwrap();
            assert_eq!(m.count, 11);
            assert!(close(m.mean, mean) && close(m.variance, var) && close(m.skewness, skew) && close(m.kurtosis, kurt));
            let n = xs.len() as f64;
            let (mx, my) = (xs.iter().sum::<f64>() / n, ys.iter().sum::<f64>() / n);
            let cov: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum::<f64>() / (n - 1.0);
            assert!(close(r.covariance("x", "y").unwrap(), cov));
            assert!(close(r.covariance("y", "x").unwrap(), cov));
            let vy = r.moments("y").unwrap().variance;
            assert!(close(r.correlation("x", "y").unwrap(), cov / (var.sqrt() * vy.sqrt())));
            assert_eq!(r.correlation("y", "y").unwrap(), 1.0);
        }
    }

    #[test]
    fn a_constant_field_has_no_correlation() {
        let fields = names(&["x", "c"]);
        let mut s = RunningStats::default();
        for x in [1.0, 2.0, 4.0] {
            s.add(&fields, &[x, 2.3]);
        }
        let r = Results::of(s);
        assert!(r.correlation("x", "c").unwrap().is_nan());
        assert_eq!(r.moments("c").unwrap().variance, 0.0);
    }

    #[test]
    fn shards_with_other_fields_fail_the_reduce() {
        let mut a = RunningStats::default();
        a.add(&names(&["x", "y"]), &[1.0, 2.0]);
        let mut b = RunningStats::default();
        b.add(&names(&["x"]), &[1.0]);
        assert_eq!(a.missing_field_names(&b), vec!["y"]);
        assert!(RunningStats::default().missing_field_names(&b).is_empty());
        let shards = [ShardAgg::MatrixStats(Some(Box::new(a))), ShardAgg::MatrixStats(Some(Box::new(b)))];
        let refs: Vec<&ShardAgg> = shards.iter().collect();
        let e = reduce("mfs", &refs).err().unwrap();
        let cause = e.exception.unwrap().caused_by.unwrap();
        assert_eq!(cause.reason, "Aggregation [mfs] all fields must exist in all indices, but some indices are missing these fields [y]");
    }

    #[test]
    fn empty_results_have_a_zero_doc_count() {
        let shards = [ShardAgg::MatrixStats(None)];
        let refs: Vec<&ShardAgg> = shards.iter().collect();
        let r = reduce("mfs", &refs).unwrap();
        let super::super::reduced::Body::Leaf { json, .. } = &r.body else { unreachable!() };
        assert_eq!(json, r#"{"doc_count":0}"#);
    }
}
