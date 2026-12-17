// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/{BoolQueryBuilder,
//   TermQueryBuilder,TermsQueryBuilder,MatchQueryBuilder,MatchPhraseQueryBuilder,
//   RangeQueryBuilder,MatchAllQueryBuilder,MatchNoneQueryBuilder,
//   IdsQueryBuilder}.java
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//   server/src/main/java/org/elasticsearch/index/mapper/IdFieldMapper.java
//     (AbstractIdFieldType.termsQuery / termQuery)
//   server/src/main/java/org/elasticsearch/indices/IndicesModule.java
//     (initBuiltInMetadataMappers: the metadata field names)
//   server/src/main/java/org/elasticsearch/search/SearchModule.java,
//   modules/{parent-join,percolator,mapper-extras,bitmap}: the registered
//     query names
//
// Query DSL subset -> Lucene query tree, building exactly what ES builds:
// empty bool -> MatchAllDocs; purely negative bool -> + MatchAllDocs FILTER
// (fixNegativeQueryIfNeeded); match on text -> analyzed term / boolean
// (operator or|and); term on numbers -> exact point range; terms on
// keywords -> TermInSet (constant score); range on long/int -> point range.
// Field types come from the index mapping (persisted cluster state); only
// the explicit name=dir serving mode falls back to inferring them from
// Lucene field infos. Text analysis is the standard analyzer restricted to
// ASCII alphanumeric input (explicit error otherwise).

use core_codec_lucene::field_infos::IndexOptions;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
use serde_json::Value;

/// IndicesModule.initBuiltInMetadataMappers: every metadata field a 9.6.0
/// index has. `_id` is queryable here; a query on any other one is refused
/// explicitly (they are not in the mapping's properties, and treating them
/// as unmapped would silently match nothing).
const METADATA_FIELDS: &[&str] = &[
    "_ignored",
    "_id",
    "_routing",
    "_tsid",
    "_ts_routing_hash",
    "_slice_key",
    "_index",
    "_index_mode",
    "_source",
    "_ignored_source",
    "_nested_path",
    "_version",
    "_seq_no",
    "_doc_count",
    "_data_stream_timestamp",
    "_unmapped",
    "_field_names",
];

/// The query names SearchModule and the bundled modules register: a name
/// among them that the translator does not implement is refused as not
/// supported, not as unknown. (Names registered only by x-pack plugins
/// cannot be listed from this repository's sources; they answer as
/// unknown.)
const REGISTERED_QUERIES: &[&str] = &[
    "bitmap_terms",
    "bool",
    "boosting",
    "combined_fields",
    "constant_score",
    "dense_vector",
    "dis_max",
    "distance_feature",
    "exact_knn",
    "exists",
    "field_masking_span",
    "function_score",
    "fuzzy",
    "geo_bounding_box",
    "geo_distance",
    "geo_shape",
    "has_child",
    "has_parent",
    "ids",
    "intervals",
    "knn",
    "knn_score_doc",
    "match",
    "match_all",
    "match_bool_prefix",
    "match_none",
    "match_phrase",
    "match_phrase_prefix",
    "more_like_this",
    "multi_match",
    "nested",
    "parent_id",
    "percolate",
    "prefix",
    "query_string",
    "random_sampling",
    "range",
    "rank_feature",
    "regexp",
    "script",
    "script_score",
    "simple_query_string",
    "span_containing",
    "span_field_masking",
    "span_first",
    "span_gap",
    "span_multi",
    "span_near",
    "span_not",
    "span_or",
    "span_term",
    "span_within",
    "term",
    "terms",
    "terms_set",
    "wildcard",
    "wrapper",
];

/// IndexSettings.MAX_RESULT_WINDOW_SETTING default (the only value an index
/// served here can have)
const MAX_RESULT_WINDOW: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    /// the `_id` metadata field: terms are Uid.encodeId bytes
    Id,
    Text,
    Keyword,
    Long,
    Int,
    Boolean,
    /// ES `date`: epoch millis in 1D long points, default format
    Date,
    Unmapped,
    Unsupported,
}

/// Where field types come from.
pub enum FieldTypes<'a> {
    /// flattened mapping: full field path -> kind
    Mapping(&'a std::collections::BTreeMap<String, FieldKind>),
    /// fallback: infer from Lucene field infos (name=dir serving mode)
    Inferred(&'a IndexReader),
}

impl FieldTypes<'_> {
    pub fn kind(&self, field: &str) -> FieldKind {
        if field == "_id" {
            return FieldKind::Id;
        }
        if METADATA_FIELDS.contains(&field) {
            return FieldKind::Unsupported;
        }
        match self {
            FieldTypes::Mapping(m) => m.get(field).copied().unwrap_or(FieldKind::Unmapped),
            FieldTypes::Inferred(reader) => field_kind(reader, field),
        }
    }
}

/// Flatten an ES mapping ({"_doc":{"properties":..}} or {"properties":..})
/// into field path -> kind, including object sub-properties and multi-fields.
pub fn kinds_from_mapping(mapping: &Value) -> std::collections::BTreeMap<String, FieldKind> {
    let mut out = std::collections::BTreeMap::new();
    let root = mapping.get("_doc").unwrap_or(mapping);
    if let Some(props) = root.get("properties").and_then(Value::as_object) {
        flatten_props("", props, &mut out);
    }
    out
}

/// The query kind of a mapped field. Queries read dates with the default
/// format only, so a date field with another format is not queryable yet;
/// float and double fields are not either.
fn mapped_kind(ty: &str, def: &Value) -> FieldKind {
    match ty {
        "text" => FieldKind::Text,
        "keyword" => FieldKind::Keyword,
        "long" => FieldKind::Long,
        "integer" | "short" | "byte" => FieldKind::Int,
        "boolean" => FieldKind::Boolean,
        "date" if def.get("format").is_none() => FieldKind::Date,
        _ => FieldKind::Unsupported,
    }
}

fn flatten_props(
    prefix: &str,
    props: &serde_json::Map<String, Value>,
    out: &mut std::collections::BTreeMap<String, FieldKind>,
) {
    for (name, def) in props {
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        match def.get("type").and_then(Value::as_str) {
            Some(ty) if ty != "object" => {
                out.insert(path.clone(), mapped_kind(ty, def));
            }
            _ => {}
        }
        if let Some(sub) = def.get("properties").and_then(Value::as_object) {
            flatten_props(&path, sub, out);
        }
        if let Some(multi) = def.get("fields").and_then(Value::as_object) {
            for (sub, sdef) in multi {
                if let Some(ty) = sdef.get("type").and_then(Value::as_str) {
                    out.insert(format!("{path}.{sub}"), mapped_kind(ty, sdef));
                }
            }
        }
    }
}

/// Snapshot inferred kinds of every field (name=dir serving mode).
pub fn infer_kinds(reader: &IndexReader) -> std::collections::BTreeMap<String, FieldKind> {
    let mut out = std::collections::BTreeMap::new();
    for leaf in &reader.leaves {
        for f in &leaf.seg.fields {
            out.entry(f.name.clone()).or_insert_with(|| field_kind(reader, &f.name));
        }
    }
    out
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

#[derive(Debug)]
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

/// Elasticsearch's default `standard` analyzer: Lucene StandardAnalyzer with
/// max_token_length 255 and no stop words.
pub fn analyze_standard(text: &str) -> Result<Vec<String>, DslError> {
    let analyzed = core_analysis_lucene::standard_analyze(
        text,
        core_analysis_lucene::standard::DEFAULT_MAX_TOKEN_LENGTH,
        &|_| false,
    )
    .map_err(|e| err("illegal_argument_exception", e))?;
    Ok(analyzed.tokens.into_iter().map(|t| t.term).collect())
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

pub fn parse_query(v: &Value, types: &FieldTypes) -> Result<Query, DslError> {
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
            term_query(field, value, types)
        }
        "terms" => {
            let (field, spec) = single_field("terms", body)?;
            let arr = spec
                .as_array()
                .ok_or_else(|| unsupported("[terms] lookup form is not supported yet"))?;
            match types.kind(field) {
                FieldKind::Keyword | FieldKind::Text => Ok(Query::TermSet {
                    field: field.into(),
                    terms: arr
                        .iter()
                        .map(|v| value_to_string(v).map(String::into_bytes))
                        .collect::<Result<_, _>>()?,
                }),
                FieldKind::Id => id_terms(arr),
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
            match types.kind(field) {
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
                _ => term_query(field, text, types),
            }
        }
        "range" => {
            let (field, spec) = single_field("range", body)?;
            let o = spec.as_object().ok_or_else(|| err("parsing_exception", "[range] malformed"))?;
            check_keys("range", o, &["gte", "gt", "lte", "lt"])?;
            let kind = types.kind(field);
            if kind == FieldKind::Date {
                return date_range(field, o);
            }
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
        "ids" => {
            // IdsQueryBuilder: a set of ids; none rewrites to match_none
            // (so does an index without mappings, which holds no documents
            // either); toQuery is the _id field type's termsQuery
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[ids] malformed"))?;
            check_keys("ids", o, &["values"])?;
            let values = match o.get("values") {
                None => return Ok(Query::MatchNone),
                Some(Value::Array(a)) => a,
                Some(_) => return Err(err("parsing_exception", "[ids] values must be an array")),
            };
            let mut ids: Vec<String> = Vec::new();
            for v in values {
                let id = value_to_string(v)?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return Ok(Query::MatchNone);
            }
            if ids.len() > MAX_RESULT_WINDOW {
                return Err(err(
                    "illegal_argument_exception",
                    format!("Too many ids specified, allowed max result window is [{MAX_RESULT_WINDOW}]"),
                ));
            }
            encoded_ids(&ids)
        }
        "bool" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[bool] malformed"))?;
            check_keys("bool", o, &["must", "should", "must_not", "filter"])?;
            let clauses = |key: &str| -> Result<Vec<Query>, DslError> {
                match o.get(key) {
                    None => Ok(vec![]),
                    Some(Value::Array(a)) => a.iter().map(|q| parse_query(q, types)).collect(),
                    Some(q @ Value::Object(_)) => Ok(vec![parse_query(q, types)?]),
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
        other if REGISTERED_QUERIES.contains(&other) => Err(unsupported(format!("the [{other}] query is not supported yet"))),
        other => Err(err(
            "parsing_exception",
            format!("unknown query [{other}]"),
        )),
    }
}

/// AbstractIdFieldType.termsQuery: a TermInSetQuery over the encoded ids.
fn id_terms(values: &[Value]) -> Result<Query, DslError> {
    let ids: Vec<String> = values.iter().map(value_to_string).collect::<Result<_, _>>()?;
    encoded_ids(&ids)
}

/// Uid.encodeId of each id. An empty one fails query creation (ES reports
/// it as a shard failure; the bare cause here, DIVERGENCES D-0001).
fn encoded_ids(ids: &[String]) -> Result<Query, DslError> {
    if ids.iter().any(String::is_empty) {
        return Err(err("illegal_argument_exception", "Ids can't be empty"));
    }
    Ok(Query::TermSet { field: "_id".into(), terms: ids.iter().map(|i| es_codec::uid::encode_id(i)).collect() })
}

fn term_query(field: &str, value: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    match types.kind(field) {
        // termQuery is termsQuery of the one value
        FieldKind::Id => id_terms(std::slice::from_ref(value)),
        FieldKind::Keyword | FieldKind::Text => Ok(Query::Term {
            field: field.into(),
            term: value_to_string(value)?.into_bytes(),
        }),
        k @ (FieldKind::Long | FieldKind::Int) => exact_numeric(field, k, value_to_i64(value)?),
        FieldKind::Date => {
            // termQuery -> rangeQuery(v, v, true, true): [parse(v), parse_up(v)]
            let text = value_to_string(value)?;
            let lo = parse_date(&text, false)?;
            let hi = parse_date(&text, true)?;
            Ok(Query::LongRange { field: field.into(), lo, hi })
        }
        FieldKind::Boolean => {
            let b = match value {
                Value::Bool(b) => *b,
                Value::String(s) if s == "true" => true,
                Value::String(s) if s == "false" => false,
                other => {
                    return Err(err(
                        "illegal_argument_exception",
                        format!("Can't parse boolean value [{other}], expected [true] or [false]"),
                    ))
                }
            };
            Ok(Query::Term { field: field.into(), term: if b { b"T".to_vec() } else { b"F".to_vec() } })
        }
        FieldKind::Unmapped => Ok(Query::MatchNone),
        FieldKind::Unsupported => Err(unsupported(format!("term query on field [{field}] of this type is not supported yet"))),
    }
}

/// URI search `q=field:value` (a single query_string clause).
pub fn parse_uri_query(q: &str, types: &FieldTypes) -> Result<Query, DslError> {
    let (field, value) = q
        .split_once(':')
        .ok_or_else(|| unsupported(format!("query_string [{q}]: only field:value is supported yet")))?;
    if value.contains(' ') || field.contains(' ') {
        return Err(unsupported(format!("query_string [{q}]: only a single field:value clause is supported yet")));
    }
    let body = serde_json::json!({ field: value });
    match types.kind(field) {
        FieldKind::Text => parse_query(&serde_json::json!({ "match": body }), types),
        _ => parse_query(&serde_json::json!({ "term": body }), types),
    }
}

fn parse_date(text: &str, round_up: bool) -> Result<i64, DslError> {
    es_data::date::parse_to_millis(text, round_up).map_err(|e| err("parse_exception", e.0))
}

/// DateFieldType.dateRangeQuery: lower bound parsed with roundUp =
/// !includeLower (then +1 if exclusive), upper with roundUp = includeUpper
/// (then -1 if exclusive).
fn date_range(field: &str, o: &serde_json::Map<String, Value>) -> Result<Query, DslError> {
    let mut lo = i64::MIN;
    let mut hi = i64::MAX;
    if let Some(v) = o.get("gte") {
        lo = parse_date(&value_to_string(v)?, false)?;
    }
    if let Some(v) = o.get("gt") {
        lo = parse_date(&value_to_string(v)?, true)?.saturating_add(1);
    }
    if let Some(v) = o.get("lte") {
        hi = parse_date(&value_to_string(v)?, true)?;
    }
    if let Some(v) = o.get("lt") {
        hi = parse_date(&value_to_string(v)?, false)?.saturating_sub(1);
    }
    if lo > hi {
        return Ok(Query::MatchNone);
    }
    Ok(Query::LongRange { field: field.into(), lo, hi })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn parse(q: Value) -> Result<Query, DslError> {
        let m = BTreeMap::from([("k".to_string(), FieldKind::Keyword)]);
        parse_query(&q, &FieldTypes::Mapping(&m))
    }

    fn failure(q: Value) -> DslError {
        match parse(q) {
            Err(e) => e,
            Ok(_) => panic!("expected an error"),
        }
    }

    /// the (encoded) terms of a TermInSet on _id
    fn id_set(q: Value) -> Vec<Vec<u8>> {
        match parse(q).unwrap() {
            Query::TermSet { field, terms } if field == "_id" => terms,
            _ => panic!("expected a TermInSet on _id"),
        }
    }

    fn encoded(ids: &[&str]) -> Vec<Vec<u8>> {
        ids.iter().map(|i| es_codec::uid::encode_id(i)).collect()
    }

    fn matches_none(q: Value) -> bool {
        matches!(parse(q).unwrap(), Query::MatchNone)
    }

    #[test]
    fn id_queries_are_term_in_set_over_encoded_ids() {
        // "1" is numeric, "x" base64-like: two different Uid encodings
        assert_eq!(id_set(json!({"term": {"_id": "1"}})), encoded(&["1"]));
        assert_eq!(id_set(json!({"term": {"_id": {"value": 12}}})), encoded(&["12"]));
        assert_eq!(id_set(json!({"match": {"_id": "9"}})), encoded(&["9"]));
        assert_eq!(id_set(json!({"terms": {"_id": ["1", "x"]}})), encoded(&["1", "x"]));
        assert_eq!(id_set(json!({"ids": {"values": ["5", "5", 6]}})), encoded(&["5", "6"]));
        assert!(matches_none(json!({"ids": {"values": []}})));
        assert!(matches_none(json!({"ids": {}})));
        let e = failure(json!({"ids": {"values": ["1", ""]}}));
        assert_eq!((e.kind, e.reason.as_str()), ("illegal_argument_exception", "Ids can't be empty"));
        assert_eq!(failure(json!({"term": {"_id": ""}})).reason, "Ids can't be empty");
        let many: Vec<String> = (0..=MAX_RESULT_WINDOW).map(|i| i.to_string()).collect();
        let e = failure(json!({"ids": {"values": many}}));
        assert_eq!(e.reason, "Too many ids specified, allowed max result window is [10000]");
    }

    #[test]
    fn metadata_fields_and_registered_queries_are_refused_explicitly() {
        // a metadata field is not unmapped: matching nothing would be wrong
        assert_eq!(failure(json!({"term": {"_routing": "r"}})).kind, "unsupported_query_exception");
        assert_eq!(failure(json!({"terms": {"_index": ["i"]}})).kind, "unsupported_query_exception");
        // a field that is merely unmapped still matches nothing
        assert!(matches_none(json!({"term": {"_other": "v"}})));
        let e = failure(json!({"nested": {"path": "p", "query": {"match_all": {}}}}));
        assert_eq!((e.kind, e.reason.as_str()), ("unsupported_query_exception", "the [nested] query is not supported yet"));
        let e = failure(json!({"bogus": {}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "unknown query [bogus]"));
    }
}
