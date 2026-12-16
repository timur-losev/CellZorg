// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/query/{BoolQueryBuilder,
//   TermQueryBuilder,TermsQueryBuilder,MatchQueryBuilder,MatchPhraseQueryBuilder,
//   RangeQueryBuilder,MatchAllQueryBuilder,MatchNoneQueryBuilder}.java
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Query DSL subset -> Lucene query tree, building exactly what ES builds:
// empty bool -> MatchAllDocs; purely negative bool -> + MatchAllDocs FILTER
// (fixNegativeQueryIfNeeded); match on text -> analyzed term / boolean
// (operator or|and); term on numbers -> exact point range; terms on
// keywords -> TermInSet (constant score); range on long/int -> point range.
// Spike limits (explicit errors, never silent): field types are inferred
// from Lucene field infos instead of the index mapping; text analysis is
// the standard analyzer restricted to ASCII alphanumeric input.

use core_codec_lucene::field_infos::IndexOptions;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    Text,
    Keyword,
    Long,
    Int,
    Unmapped,
    Unsupported,
}

pub fn field_kind(reader: &IndexReader, field: &str) -> FieldKind {
    for leaf in &reader.leaves {
        if let Some(f) = leaf.seg.field(field) {
            if f.point_data_dims == 1 {
                return match f.point_num_bytes {
                    8 => FieldKind::Long,
                    4 => FieldKind::Int,
                    _ => FieldKind::Unsupported,
                };
            }
            return match f.index_options {
                IndexOptions::DocsAndFreqsAndPositions
                | IndexOptions::DocsAndFreqsAndPositionsAndOffsets => FieldKind::Text,
                IndexOptions::Docs | IndexOptions::DocsAndFreqs => FieldKind::Keyword,
                _ => FieldKind::Unsupported,
            };
        }
    }
    FieldKind::Unmapped
}

pub struct DslError {
    pub kind: &'static str,
    pub reason: String,
}

fn err(kind: &'static str, reason: impl Into<String>) -> DslError {
    DslError { kind, reason: reason.into() }
}

fn unsupported(reason: impl Into<String>) -> DslError {
    err("unsupported_query_exception", reason)
}

/// StandardAnalyzer (StandardTokenizer + LowerCaseFilter) for ASCII
/// alphanumeric input; anything else is an explicit error until the full
/// UAX#29 tokenizer is ported.
pub fn analyze_standard(text: &str) -> Result<Vec<String>, DslError> {
    if !text.chars().all(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace()) {
        return Err(unsupported(format!(
            "analysis of [{text}]: only ASCII alphanumeric text is supported so far"
        )));
    }
    Ok(text.split_ascii_whitespace().map(|t| t.to_ascii_lowercase()).collect())
}

fn value_to_string(v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        other => Err(err("parsing_exception", format!("unsupported value [{other}]"))),
    }
}

fn value_to_i64(v: &Value) -> Result<i64, DslError> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| unsupported(format!("non-integral numeric value [{n}]"))),
        Value::String(s) => s
            .parse::<i64>()
            .map_err(|_| err("number_format_exception", format!("For input string: \"{s}\""))),
        other => Err(err("parsing_exception", format!("unsupported value [{other}]"))),
    }
}

fn exact_numeric(field: &str, kind: FieldKind, v: i64) -> Result<Query, DslError> {
    match kind {
        FieldKind::Long => Ok(Query::LongRange { field: field.into(), lo: v, hi: v }),
        FieldKind::Int => {
            let iv = i32::try_from(v)
                .map_err(|_| unsupported(format!("value [{v}] out of range for an integer field")))?;
            Ok(Query::IntRange { field: field.into(), lo: iv, hi: iv })
        }
        _ => unreachable!("numeric kinds only"),
    }
}

/// The single (field, body) entry of a leaf query object like {"term":{"f":..}}.
fn single_field<'a>(name: &str, body: &'a Value) -> Result<(&'a str, &'a Value), DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{name}] query malformed")))?;
    if obj.len() != 1 {
        return Err(err(
            "parsing_exception",
            format!("[{name}] query doesn't support multiple fields"),
        ));
    }
    let (k, v) = obj.iter().next().expect("one entry");
    Ok((k.as_str(), v))
}

/// Accept only these keys in an options object; anything else is an error.
fn check_keys(name: &str, obj: &serde_json::Map<String, Value>, allowed: &[&str]) -> Result<(), DslError> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(unsupported(format!("[{name}] option [{k}] is not supported yet")));
        }
    }
    Ok(())
}

pub fn parse_query(v: &Value, reader: &IndexReader) -> Result<Query, DslError> {
    let obj = v
        .as_object()
        .ok_or_else(|| err("parsing_exception", "query malformed, must start with start_object"))?;
    if obj.len() != 1 {
        return Err(err(
            "parsing_exception",
            "[_na] query malformed, no start_object after query name",
        ));
    }
    let (name, body) = obj.iter().next().expect("one entry");
    match name.as_str() {
        "match_all" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[match_all] malformed"))?;
            check_keys("match_all", o, &[])?;
            Ok(Query::MatchAll)
        }
        "match_none" => Ok(Query::MatchNone),
        "term" => {
            let (field, spec) = single_field("term", body)?;
            let value = match spec {
                Value::Object(o) => {
                    check_keys("term", o, &["value"])?;
                    o.get("value").ok_or_else(|| err("parsing_exception", "[term] value missing"))?
                }
                other => other,
            };
            term_query(field, value, reader)
        }
        "terms" => {
            let (field, spec) = single_field("terms", body)?;
            let arr = spec
                .as_array()
                .ok_or_else(|| unsupported("[terms] lookup form is not supported yet"))?;
            match field_kind(reader, field) {
                FieldKind::Keyword | FieldKind::Text => Ok(Query::TermSet {
                    field: field.into(),
                    terms: arr
                        .iter()
                        .map(|v| value_to_string(v).map(String::into_bytes))
                        .collect::<Result<_, _>>()?,
                }),
                FieldKind::Unmapped => Ok(Query::MatchNone),
                k => Err(unsupported(format!("[terms] on {k:?} fields is not supported yet"))),
            }
        }
        "match" | "match_phrase" => {
            let (field, spec) = single_field(name, body)?;
            let (text, operator) = match spec {
                Value::Object(o) => {
                    if name == "match" {
                        check_keys("match", o, &["query", "operator"])?;
                    } else {
                        check_keys("match_phrase", o, &["query"])?;
                    }
                    let q = o.get("query").ok_or_else(|| err("parsing_exception", "[match] requires query"))?;
                    let op = o.get("operator").and_then(|v| v.as_str()).unwrap_or("or").to_ascii_lowercase();
                    (q, op)
                }
                other => (other, "or".to_string()),
            };
            match field_kind(reader, field) {
                FieldKind::Text => {
                    let tokens = analyze_standard(&value_to_string(text)?)?;
                    let mut terms: Vec<Query> = tokens
                        .iter()
                        .map(|t| Query::Term { field: field.into(), term: t.as_bytes().to_vec() })
                        .collect();
                    if terms.is_empty() {
                        return Ok(Query::MatchNone); // zero_terms_query: none
                    }
                    if terms.len() == 1 {
                        return Ok(terms.pop().expect("one"));
                    }
                    if name == "match_phrase" {
                        return Ok(Query::Phrase {
                            field: field.into(),
                            terms: tokens.into_iter().map(String::into_bytes).collect(),
                        });
                    }
                    match operator.as_str() {
                        "or" => Ok(Query::Bool { must: vec![], should: terms, must_not: vec![], filter: vec![] }),
                        "and" => Ok(Query::Bool { must: terms, should: vec![], must_not: vec![], filter: vec![] }),
                        o => Err(err("illegal_argument_exception", format!("No enum constant for operator [{o}]"))),
                    }
                }
                _ => term_query(field, text, reader),
            }
        }
        "range" => {
            let (field, spec) = single_field("range", body)?;
            let o = spec.as_object().ok_or_else(|| err("parsing_exception", "[range] malformed"))?;
            check_keys("range", o, &["gte", "gt", "lte", "lt"])?;
            let kind = field_kind(reader, field);
            let (min, max) = match kind {
                FieldKind::Long => (i64::MIN, i64::MAX),
                FieldKind::Int => (i32::MIN as i64, i32::MAX as i64),
                FieldKind::Unmapped => return Ok(Query::MatchNone),
                k => return Err(unsupported(format!("[range] on {k:?} fields is not supported yet"))),
            };
            let mut lo = min;
            let mut hi = max;
            if let Some(v) = o.get("gte") {
                lo = value_to_i64(v)?;
            }
            if let Some(v) = o.get("gt") {
                let g = value_to_i64(v)?;
                if g == max {
                    return Ok(Query::MatchNone);
                }
                lo = g + 1;
            }
            if let Some(v) = o.get("lte") {
                hi = value_to_i64(v)?;
            }
            if let Some(v) = o.get("lt") {
                let l = value_to_i64(v)?;
                if l == min {
                    return Ok(Query::MatchNone);
                }
                hi = l - 1;
            }
            if lo > hi {
                return Ok(Query::MatchNone);
            }
            Ok(match kind {
                FieldKind::Long => Query::LongRange { field: field.into(), lo, hi },
                _ => Query::IntRange { field: field.into(), lo: lo as i32, hi: hi as i32 },
            })
        }
        "bool" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[bool] malformed"))?;
            check_keys("bool", o, &["must", "should", "must_not", "filter"])?;
            let clauses = |key: &str| -> Result<Vec<Query>, DslError> {
                match o.get(key) {
                    None => Ok(vec![]),
                    Some(Value::Array(a)) => a.iter().map(|q| parse_query(q, reader)).collect(),
                    Some(q @ Value::Object(_)) => Ok(vec![parse_query(q, reader)?]),
                    Some(_) => Err(err("parsing_exception", format!("[bool] malformed {key}"))),
                }
            };
            let (must, should, must_not, mut filter) =
                (clauses("must")?, clauses("should")?, clauses("must_not")?, clauses("filter")?);
            if must.is_empty() && should.is_empty() && must_not.is_empty() && filter.is_empty() {
                return Ok(Query::MatchAll); // ALL_DOCS_INSTANCE
            }
            if must.is_empty() && should.is_empty() && filter.is_empty() {
                filter.push(Query::MatchAll); // fixNegativeQueryIfNeeded
            }
            // Lucene rewrites a single MUST or SHOULD clause to the clause itself
            if must.len() + should.len() + must_not.len() + filter.len() == 1 {
                if let Some(q) = must.into_iter().chain(should).next() {
                    return Ok(q);
                }
                return Ok(Query::Bool { must: vec![], should: vec![], must_not, filter });
            }
            Ok(Query::Bool { must, should, must_not, filter })
        }
        other => Err(err(
            "parsing_exception",
            format!("unknown query [{other}]"),
        )),
    }
}

fn term_query(field: &str, value: &Value, reader: &IndexReader) -> Result<Query, DslError> {
    match field_kind(reader, field) {
        FieldKind::Keyword | FieldKind::Text => Ok(Query::Term {
            field: field.into(),
            term: value_to_string(value)?.into_bytes(),
        }),
        k @ (FieldKind::Long | FieldKind::Int) => exact_numeric(field, k, value_to_i64(value)?),
        FieldKind::Unmapped => Ok(Query::MatchNone),
        FieldKind::Unsupported => Err(unsupported(format!("term query on field [{field}]"))),
    }
}

/// URI search `q=field:value` (a single query_string clause).
pub fn parse_uri_query(q: &str, reader: &IndexReader) -> Result<Query, DslError> {
    let (field, value) = q
        .split_once(':')
        .ok_or_else(|| unsupported(format!("query_string [{q}]: only field:value is supported yet")))?;
    if value.contains(' ') || field.contains(' ') {
        return Err(unsupported(format!("query_string [{q}]: only a single field:value clause is supported yet")));
    }
    let body = serde_json::json!({ field: value });
    match field_kind(reader, field) {
        FieldKind::Text => parse_query(&serde_json::json!({ "match": body }), reader),
        _ => parse_query(&serde_json::json!({ "term": body }), reader),
    }
}
