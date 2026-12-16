// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/aggregations/bucket/terms/
//     {TermsAggregationBuilder,InternalTerms,StringTerms}.java
//   server/src/main/java/org/elasticsearch/search/aggregations/metrics/
//     {InternalMin,InternalMax,InternalSum,InternalAvg,InternalValueCount,
//      InternalStats,CompensatedSum}.java
//   server/src/main/java/org/elasticsearch/search/DocValueFormat.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Top-level aggregations over the query's live matching docs, from doc
// values: `terms` on keyword and long/integer/date fields (order _count desc
// then _key asc, size default 10, single-shard doc_count_error_upper_bound
// 0; a doc counts once per distinct value) and the numeric metrics
// min/max/sum/avg/value_count/stats on long/integer/date fields
// (Kahan-compensated sums in collection order; date metrics add
// *_as_string). Unmapped fields give the empty result with the raw format,
// as ES's unmapped values source does. Sub-aggregations and other types are
// explicit errors.

use std::collections::HashMap;

use core_codec_lucene::reader::IndexReader;
use serde_json::Value;

use crate::dsl::{DslError, FieldKind, FieldTypes};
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

pub struct AggSpec {
    pub name: String,
    pub field: String,
    pub kind: AggKind,
}

fn unsupported(reason: impl Into<String>) -> DslError {
    DslError { kind: "unsupported_query_exception", reason: reason.into() }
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
                    })?,
                };
                if size <= 0 {
                    return Err(DslError {
                        kind: "illegal_argument_exception",
                        reason: format!("[size] must be greater than 0. Found [{size}] in [{name}]"),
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
fn format_date_millis(ms: i64) -> String {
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

/// Terms response: buckets by _count desc then _key asc, first `size` shown.
fn terms_body<K: Ord>(counts: HashMap<K, u64>, size: usize, key: impl Fn(&K) -> String) -> String {
    let mut buckets: Vec<(K, u64)> = counts.into_iter().collect();
    buckets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let other: u64 = buckets.iter().skip(size).map(|b| b.1).sum();
    let shown: Vec<String> =
        buckets.iter().take(size).map(|(k, c)| format!(r#"{{{},"doc_count":{c}}}"#, key(k))).collect();
    format!(
        r#"{{"doc_count_error_upper_bound":0,"sum_other_doc_count":{other},"buckets":[{}]}}"#,
        shown.join(",")
    )
}

fn num_or_null(v: Option<f64>) -> String {
    v.map(java_double).unwrap_or_else(|| "null".into())
}

/// Compute all aggregations; returns the JSON object body for "aggregations".
pub fn compute(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    specs: &[AggSpec],
    types: &FieldTypes,
) -> Result<String, DslError> {
    let internal = |e: Box<dyn std::error::Error + Send + Sync>| DslError { kind: "exception", reason: e.to_string() };
    let mut parts = Vec::with_capacity(specs.len());
    for spec in specs {
        let kind = types.kind(&spec.field);
        let body = match &spec.kind {
            AggKind::Terms { size } => match kind {
                FieldKind::Keyword | FieldKind::Unmapped => {
                    let mut counts: HashMap<Vec<u8>, u64> = HashMap::new();
                    for (leaf, docs) in reader.leaves.iter().zip(matching) {
                        let Some((ords, terms)) = leaf.seg.ordinal_dv_by_doc(&spec.field).map_err(internal)? else {
                            continue;
                        };
                        for d in docs {
                            for o in &ords[*d as usize] {
                                *counts.entry(terms[*o as usize].clone()).or_insert(0) += 1;
                            }
                        }
                    }
                    terms_body(counts, *size, |k| format!(r#""key":{}"#, string(&String::from_utf8_lossy(k))))
                }
                FieldKind::Long | FieldKind::Int | FieldKind::Date => {
                    let mut counts: HashMap<i64, u64> = HashMap::new();
                    for (leaf, docs) in reader.leaves.iter().zip(matching) {
                        let Some(values) = leaf.seg.numeric_dv_by_doc(&spec.field).map_err(internal)? else {
                            continue;
                        };
                        for d in docs {
                            // sorted per doc; a repeated value counts the doc once
                            let mut prev = None;
                            for v in &values[*d as usize] {
                                if prev != Some(*v) {
                                    *counts.entry(*v).or_insert(0) += 1;
                                    prev = Some(*v);
                                }
                            }
                        }
                    }
                    let is_date = kind == FieldKind::Date;
                    terms_body(counts, *size, |k| match is_date {
                        true => format!(r#""key":{k},"key_as_string":{}"#, string(&format_date_millis(*k))),
                        false => format!(r#""key":{k}"#),
                    })
                }
                _ => {
                    return Err(unsupported(format!(
                        "terms aggregation on [{}] ({kind:?}) is not supported yet",
                        spec.field
                    )))
                }
            },
            metric => {
                if !matches!(kind, FieldKind::Long | FieldKind::Int | FieldKind::Date | FieldKind::Unmapped) {
                    return Err(unsupported(format!(
                        "metric aggregation on [{}] ({kind:?}) is not supported yet",
                        spec.field
                    )));
                }
                let is_date = kind == FieldKind::Date;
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
                let avg = (count > 0).then(|| sum.value / count as f64);
                let some = |x: f64| x.is_finite().then_some(x);
                let as_string = |x: Option<f64>| x.map(|v| string(&format_date_millis(v as i64)));
                match metric {
                    AggKind::Min | AggKind::Max => {
                        let v = some(if matches!(metric, AggKind::Min) { min } else { max });
                        match (is_date, as_string(v)) {
                            (true, Some(s)) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(v)),
                            _ => format!(r#"{{"value":{}}}"#, num_or_null(v)),
                        }
                    }
                    AggKind::Sum => match is_date {
                        true => format!(
                            r#"{{"value":{},"value_as_string":{}}}"#,
                            java_double(sum.value),
                            string(&format_date_millis(sum.value as i64))
                        ),
                        false => format!(r#"{{"value":{}}}"#, java_double(sum.value)),
                    },
                    AggKind::Avg => match (is_date, as_string(avg)) {
                        (true, Some(s)) => format!(r#"{{"value":{},"value_as_string":{s}}}"#, num_or_null(avg)),
                        _ => format!(r#"{{"value":{}}}"#, num_or_null(avg)),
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
                        if is_date && count > 0 {
                            s.push_str(&format!(
                                r#","min_as_string":{},"max_as_string":{},"avg_as_string":{},"sum_as_string":{}"#,
                                string(&format_date_millis(min as i64)),
                                string(&format_date_millis(max as i64)),
                                string(&format_date_millis(avg.expect("count > 0") as i64)),
                                string(&format_date_millis(sum.value as i64))
                            ));
                        }
                        s.push('}');
                        s
                    }
                    AggKind::Terms { .. } => unreachable!(),
                }
            }
        };
        parts.push(format!("{}:{}", string(&spec.name), body));
    }
    Ok(format!("{{{}}}", parts.join(",")))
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

    #[test]
    fn terms_order_and_other() {
        let counts: HashMap<i64, u64> = [(7, 2), (3, 5), (9, 5), (1, 1)].into_iter().collect();
        assert_eq!(
            terms_body(counts, 2, |k| format!(r#""key":{k}"#)),
            r#"{"doc_count_error_upper_bound":0,"sum_other_doc_count":3,"buckets":[{"key":3,"doc_count":5},{"key":9,"doc_count":5}]}"#
        );
    }
}
