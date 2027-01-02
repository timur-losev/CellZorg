// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/MoreLikeThisQueryBuilder.java
//     (fromXContent, Item.parse, doToQuery, handleItems, handleExclude)
//   server/src/main/java/org/elasticsearch/common/lucene/search/MoreLikeThisQuery.java
//     (rewrite, createQuery, handleUnlike)
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//     (applyMinimumShouldMatch)
//
// The more_like_this query: the documents like the given texts and
// documents (their term vectors, fetched through the node's multi term
// vectors path), unlike the unliked ones. The term selection itself is
// XMoreLikeThis, ported in core-codec-lucene's more_like_this module.

use std::collections::HashSet;
use std::sync::Arc;

use core_analysis_lucene::Analyzer;
use core_codec_lucene::more_like_this::{self as xmlt, MoreLikeThis, Token, VectorFields};
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use es_data::analysis::Resolved;
use es_index::errors::EsException;
use es_index::version_type::VersionType;
use serde_json::Value;

use crate::dsl::{boost_value, err, to_query_failure, unsupported, value_to_string, DslError, FieldTypes};
use crate::term_vectors::MltTermVectorsItem;

const NAME: &str = "more_like_this";
/// Versions.MATCH_ANY
const MATCH_ANY: i64 = -3;

/// MoreLikeThisQueryBuilder.Item
#[derive(Debug, Clone, PartialEq)]
struct Item {
    index: Option<String>,
    id: Option<String>,
    /// the artificial document, as written
    doc: Option<String>,
    fields: Option<Vec<String>>,
    per_field_analyzer: Option<Vec<(String, String)>>,
    routing: Option<String>,
    version: i64,
    version_type: VersionType,
}

/// The parsed builder (its fields, as fromXContent sets them).
#[derive(Debug, Clone)]
struct Builder {
    fields: Option<Vec<String>>,
    like_texts: Vec<String>,
    unlike_texts: Vec<String>,
    like_items: Vec<Item>,
    unlike_items: Vec<Item>,
    max_query_terms: i32,
    min_term_freq: i32,
    min_doc_freq: i32,
    max_doc_freq: i32,
    min_word_length: i32,
    max_word_length: i32,
    stop_words: Option<Vec<String>>,
    analyzer: Option<String>,
    minimum_should_match: String,
    boost_terms: f32,
    include: bool,
    fail_on_unsupported_field: bool,
    boost: f32,
    name: Option<String>,
}

/// ElasticsearchParseException
fn parse_exception(reason: impl Into<String>) -> DslError {
    err("parse_exception", reason)
}

/// ParsingException "[mlt] query does not support [field]"
fn not_supported_field(field: &str) -> DslError {
    err("parsing_exception", format!("[mlt] query does not support [{field}]"))
}

/// XContentParser.text() of a value token (a null, object or array is
/// not one).
fn text(key: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => value_to_string(v),
        other => Err(unsupported(format!("[{NAME}] a [{key}] of [{other}] is not supported yet"))),
    }
}

/// XContentParser.longValue() (coercing).
fn long_value(key: &str, v: &Value) -> Result<i64, DslError> {
    let parsed = match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    };
    parsed.ok_or_else(|| unsupported(format!("[{NAME}] a [{key}] of [{v}] is not supported yet")))
}

/// The class parser.map() gives a value, as readPerFieldAnalyzer names it.
fn java_class(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "class java.lang.Boolean",
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) if i32::try_from(i).is_ok() => "class java.lang.Integer",
            (Some(_), _) => "class java.lang.Long",
            (None, Some(_)) => "class java.math.BigInteger",
            _ => "class java.lang.Double",
        },
        Value::Array(_) => "class java.util.ArrayList",
        Value::Object(_) => "class java.util.HashMap",
        Value::String(_) => "class java.lang.String",
        Value::Null => "null",
    }
}

/// TermVectorsRequest.readPerFieldAnalyzer(parser.map()): the entries in
/// HashMap order, each analyzer a string.
fn per_field_analyzer(v: &Value) -> Result<Option<Vec<(String, String)>>, DslError> {
    let Value::Object(o) = v else {
        return Err(unsupported(format!("[{NAME}] a [per_field_analyzer] of [{v}] is not supported yet")));
    };
    let keys: Vec<&str> = o.keys().map(String::as_str).collect();
    let mut out = Vec::new();
    for i in core_codec_lucene::java_hash::hash_map_order(&keys) {
        let (k, v) = (keys[i], &o[keys[i]]);
        match v {
            Value::String(s) => out.push((k.to_string(), s.clone())),
            Value::Null => {
                return Err(DslError {
                    exception: Some(Box::new(EsException::new(
                        "null_pointer_exception",
                        "Cannot invoke \"Object.getClass()\" because the return value of \"java.util.Map$Entry.getValue()\" is null",
                        500,
                    ))),
                    ..err("null_pointer_exception", "")
                });
            }
            other => {
                return Err(parse_exception(format!(
                    "expecting the analyzer at [{k}] to be a String, but found [{}] instead",
                    java_class(other)
                )))
            }
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

/// Item.parse
fn parse_item(o: &serde_json::Map<String, Value>) -> Result<Item, DslError> {
    let mut item = Item {
        index: None,
        id: None,
        doc: None,
        fields: None,
        per_field_analyzer: None,
        routing: None,
        version: MATCH_ANY,
        version_type: VersionType::Internal,
    };
    for (k, v) in o {
        match k.as_str() {
            "_index" => item.index = Some(text(k, v)?),
            "_id" => item.id = Some(text(k, v)?),
            // jsonBuilder().copyCurrentStructure(parser)
            "doc" => item.doc = Some(v.to_string()),
            "fields" => match v {
                Value::Array(a) => item.fields = Some(a.iter().map(|e| text(k, e)).collect::<Result<_, _>>()?),
                _ => return Err(parse_exception("failed to parse More Like This item. field [fields] must be an array")),
            },
            "per_field_analyzer" => item.per_field_analyzer = per_field_analyzer(v)?,
            "routing" => item.routing = Some(text(k, v)?),
            "version" => item.version = long_value(k, v)?,
            "version_type" => {
                item.version_type =
                    VersionType::from_string(&text(k, v)?).map_err(|e| err("illegal_argument_exception", e.reason))?
            }
            _ => return Err(parse_exception(format!("failed to parse More Like This item. unknown field [{k}]"))),
        }
    }
    if item.id.is_some() && item.doc.is_some() {
        return Err(parse_exception(
            "failed to parse More Like This item. either [id] or [doc] can be specified, but not both!",
        ));
    }
    if item.id.is_none() && item.doc.is_none() {
        return Err(parse_exception("failed to parse More Like This item. neither [id] nor [doc] is specified!"));
    }
    Ok(item)
}

/// parseLikeField: a text, or an item.
fn parse_like_field(v: &Value, texts: &mut Vec<String>, items: &mut Vec<Item>) -> Result<(), DslError> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => texts.push(value_to_string(v)?),
        Value::Object(o) => items.push(parse_item(o)?),
        _ => {
            return Err(err("illegal_argument_exception", "Content of 'like' parameter should either be a string or an object"))
        }
    }
    Ok(())
}

/// fromXContent
fn parse(body: &Value) -> Result<Builder, DslError> {
    let o = body.as_object().ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed")))?;
    let mut b = Builder {
        fields: None,
        like_texts: Vec::new(),
        unlike_texts: Vec::new(),
        like_items: Vec::new(),
        unlike_items: Vec::new(),
        max_query_terms: xmlt::DEFAULT_MAX_QUERY_TERMS,
        min_term_freq: xmlt::DEFAULT_MIN_TERM_FREQ,
        min_doc_freq: xmlt::DEFAULT_MIN_DOC_FREQ,
        max_doc_freq: xmlt::DEFAULT_MAX_DOC_FREQ,
        min_word_length: xmlt::DEFAULT_MIN_WORD_LENGTH,
        max_word_length: xmlt::DEFAULT_MAX_WORD_LENGTH,
        stop_words: None,
        analyzer: None,
        minimum_should_match: "30%".to_string(),
        boost_terms: 0.0,
        include: false,
        fail_on_unsupported_field: true,
        boost: 1.0,
        name: None,
    };
    let int = |k: &str, v: &Value| crate::multi_term::int_value(NAME, k, v);
    let boolean = |k: &str, v: &Value| crate::multi_term::boolean_value(NAME, k, v);
    for (k, v) in o {
        match v {
            // a null token matches none of the parser's branches
            Value::Null => {}
            Value::String(_) | Value::Number(_) | Value::Bool(_) => match k.as_str() {
                "like" => parse_like_field(v, &mut b.like_texts, &mut b.like_items)?,
                "unlike" => parse_like_field(v, &mut b.unlike_texts, &mut b.unlike_items)?,
                "max_query_terms" => b.max_query_terms = int(k, v)?,
                "min_term_freq" => b.min_term_freq = int(k, v)?,
                "min_doc_freq" => b.min_doc_freq = int(k, v)?,
                "max_doc_freq" => b.max_doc_freq = int(k, v)?,
                "min_word_length" => b.min_word_length = int(k, v)?,
                "max_word_length" => b.max_word_length = int(k, v)?,
                "analyzer" => b.analyzer = Some(value_to_string(v)?),
                "minimum_should_match" => b.minimum_should_match = value_to_string(v)?,
                "boost_terms" => b.boost_terms = boost_value(NAME, v)?,
                "include" => b.include = boolean(k, v)?,
                "fail_on_unsupported_field" => b.fail_on_unsupported_field = boolean(k, v)?,
                "boost" => b.boost = boost_value(NAME, v)?,
                "_name" => b.name = Some(value_to_string(v)?),
                _ => return Err(not_supported_field(k)),
            },
            Value::Array(a) => match k.as_str() {
                "fields" => b.fields = Some(a.iter().map(|e| text(k, e)).collect::<Result<_, _>>()?),
                "like" => {
                    for e in a {
                        parse_like_field(e, &mut b.like_texts, &mut b.like_items)?;
                    }
                }
                "unlike" => {
                    for e in a {
                        parse_like_field(e, &mut b.unlike_texts, &mut b.unlike_items)?;
                    }
                }
                "stop_words" => b.stop_words = Some(a.iter().map(|e| text(k, e)).collect::<Result<_, _>>()?),
                _ => return Err(not_supported_field(k)),
            },
            Value::Object(_) => match k.as_str() {
                "like" => parse_like_field(v, &mut b.like_texts, &mut b.like_items)?,
                "unlike" => parse_like_field(v, &mut b.unlike_texts, &mut b.unlike_items)?,
                _ => return Err(not_supported_field(k)),
            },
        }
    }
    if b.like_texts.is_empty() && b.like_items.is_empty() {
        return Err(err("parsing_exception", "more_like_this requires 'like' to be specified"));
    }
    if b.fields.as_ref().is_some_and(Vec::is_empty) {
        return Err(err("parsing_exception", "more_like_this requires 'fields' to be non-empty"));
    }
    // the builder's maxQueryTerms setter
    if b.max_query_terms <= 0 {
        return Err(err("illegal_argument_exception", "requires 'maxQueryTerms' to be greater than 0"));
    }
    Ok(b)
}

/// The query of a more_like_this body, and its name.
pub(crate) fn more_like_this_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let b = parse(body)?;
    crate::dsl::check_boost(NAME, body, b.boost)?;
    // parsed only, or on the coordinator: the query is built on the shards
    let FieldTypes::Mapping(m) = types;
    if m.parse_only || m.coordinator {
        return Ok((Query::MatchAll, b.name));
    }
    let query = to_query(&b, types)?;
    Ok((Query::boosted(query, b.boost), b.name))
}

/// What a field name is to the query: a text or keyword field (by the
/// name its type gives), unmapped, or a field of another type.
enum FieldUse {
    Usable(String),
    Unmapped,
    Other,
}

/// SearchExecutionContext.getFieldType, and the text/keyword check.
fn field_use(types: &FieldTypes, field: &str) -> Result<FieldUse, DslError> {
    let resolved = types.resolve(field);
    if types.is_runtime(resolved) || resolved == "_id" || types.is_metadata(resolved) {
        return Ok(FieldUse::Other);
    }
    if let Some(m) = types.mapped(resolved) {
        return match m.type_name {
            // TextFieldType (annotated_text's too) or KeywordFieldType
            "text" | "keyword" | es_data::mapping::annotated_text::ANNOTATED_TEXT => Ok(FieldUse::Usable(resolved.to_string())),
            "" => Err(unsupported(format!("[{NAME}] on field [{field}], of a type this node does not map, is not supported yet"))),
            _ => Ok(FieldUse::Other),
        };
    }
    if types.flattened_key(resolved).is_some() {
        return Ok(FieldUse::Other);
    }
    types.require_mapped(field)?;
    Ok(FieldUse::Unmapped)
}

/// doToQuery
fn to_query(b: &Builder, types: &FieldTypes) -> Result<Query, DslError> {
    // the analyzer: the named one the index has, else each field's index
    // analyzer (getIndexAnalyzer, failing for a field without one)
    let named = match &b.analyzer {
        Some(name) => match types.analyzers().get(name) {
            Resolved::Found(a) => Some(a.analyzer.clone()),
            Resolved::NotSupported(e) => return Err(unsupported(e.to_string())),
            Resolved::Missing => None,
        },
        None => None,
    };
    let use_default_field = b.fields.is_none();
    let mut more_like_fields: Vec<String> = Vec::new();
    match &b.fields {
        None => {
            more_like_fields = types.default_fields().into_iter().map(|(f, _)| f).collect();
            if more_like_fields == ["*"] && (!b.like_texts.is_empty() || !b.unlike_texts.is_empty()) {
                return Err(to_query_failure(err(
                    "illegal_argument_exception",
                    "[more_like_this] query cannot infer the field to analyze the free text, you should update the \
                     [index.query.default_field] index setting to a field that exists in the mapping or set the [fields] \
                     option in the query.",
                )));
            }
        }
        Some(fields) => {
            for field in fields {
                match field_use(types, field)? {
                    FieldUse::Usable(name) => more_like_fields.push(name),
                    FieldUse::Unmapped => more_like_fields.push(field.clone()),
                    FieldUse::Other if b.fail_on_unsupported_field => {
                        return Err(to_query_failure(err(
                            "illegal_argument_exception",
                            format!("more_like_this only supports text/keyword fields: [{field}]"),
                        )));
                    }
                    FieldUse::Other => {}
                }
            }
        }
    }
    if more_like_fields.is_empty() {
        // doToQuery returns null, which the queries holding it leave out
        return Err(unsupported(format!("a [{NAME}] query left with no text or keyword field is not supported yet")));
    }
    let analyzer = named.or_else(|| types.mapped(&more_like_fields[0]).and_then(|m| m.index_analyzer.clone()));
    let mut mlt = MltQuery {
        like_text: (!b.like_texts.is_empty()).then(|| b.like_texts.clone()),
        like_fields: None,
        unlike_text: (!b.unlike_texts.is_empty()).then(|| b.unlike_texts.clone()),
        unlike_fields: None,
        more_like_fields: more_like_fields.clone(),
        analyzer,
        minimum_should_match: b.minimum_should_match.clone(),
        min_term_freq: b.min_term_freq,
        max_query_terms: b.max_query_terms,
        stop_words: b.stop_words.clone(),
        min_doc_freq: b.min_doc_freq,
        max_doc_freq: b.max_doc_freq,
        min_word_len: b.min_word_length,
        max_word_len: b.max_word_length,
        // boost terms when boost_terms is not 0
        boost_terms: b.boost_terms != 0.0,
        boost_terms_factor: if b.boost_terms != 0.0 { b.boost_terms } else { 1.0 },
    };
    if b.like_items.is_empty() {
        return Ok(custom(mlt));
    }
    // handleItems
    let node = types
        .client()
        .node()
        .ok_or_else(|| unsupported(format!("[{NAME}] liked documents are not supported where no node runs the query")))?;
    let FieldTypes::Mapping(m) = types;
    let defaults = |items: &[Item]| -> Vec<MltTermVectorsItem> {
        items
            .iter()
            .map(|item| {
                // setDefaultIndexTypeFields
                let fields = match &item.fields {
                    Some(f) if !f.is_empty() => Some(f.clone()),
                    _ if item.doc.is_some() => item.fields.clone(),
                    _ if use_default_field => Some(vec!["*".to_string()]),
                    _ => Some(more_like_fields.clone()),
                };
                MltTermVectorsItem {
                    index: item.index.clone().unwrap_or_else(|| m.index_name.clone()),
                    id: item.id.clone(),
                    doc: item.doc.clone(),
                    fields,
                    per_field_analyzer: item.per_field_analyzer.clone(),
                    routing: item.routing.clone(),
                    version: item.version,
                    version_type: item.version_type,
                }
            })
            .collect()
    };
    let mut like_items = defaults(&b.like_items);
    let mut unlike_items = defaults(&b.unlike_items);
    let fetch_failure = |e: EsException| DslError { exception: Some(Box::new(e)), ..err("exception", "") };
    mlt.like_fields = Some(crate::term_vectors::mlt_term_vectors(&node, &mut like_items).map_err(fetch_failure)?);
    if !unlike_items.is_empty() {
        let unlike = crate::term_vectors::mlt_term_vectors(&node, &mut unlike_items).map_err(fetch_failure)?;
        if !unlike.is_empty() {
            mlt.unlike_fields = Some(unlike);
        }
    }
    let mut must_not = Vec::new();
    // handleExclude: the liked documents themselves (an artificial one
    // has a random id), unless the index maps nothing
    if !b.include && types.has_mappings() {
        let ids: Vec<String> = like_items.iter().filter(|i| i.doc.is_none()).filter_map(|i| i.id.clone()).collect();
        if !ids.is_empty() {
            must_not.push(crate::dsl::encoded_ids(&ids, types)?);
        }
    }
    Ok(Query::Bool { must: Vec::new(), should: vec![custom(mlt)], must_not, filter: Vec::new(), minimum_should_match: 0 })
}

fn custom(mlt: MltQuery) -> Query {
    Query::Custom(CustomQuery(Arc::new(mlt)))
}

/// MoreLikeThisQuery: what it selects terms from and how.
#[derive(Debug, Clone, PartialEq)]
struct MltQuery {
    like_text: Option<Vec<String>>,
    like_fields: Option<Vec<VectorFields>>,
    unlike_text: Option<Vec<String>>,
    unlike_fields: Option<Vec<VectorFields>>,
    more_like_fields: Vec<String>,
    /// the analyzer of the texts, None when the first field has none
    analyzer: Option<Analyzer>,
    minimum_should_match: String,
    min_term_freq: i32,
    max_query_terms: i32,
    stop_words: Option<Vec<String>>,
    min_doc_freq: i32,
    max_doc_freq: i32,
    min_word_len: i32,
    max_word_len: i32,
    boost_terms: bool,
    boost_terms_factor: f32,
}

impl MltQuery {
    /// analyzer.tokenStream(field, text): its terms; the index analyzer of
    /// a field without one fails.
    fn tokens(&self, text: &str) -> Result<Vec<Token>, BoxErr> {
        let field = &self.more_like_fields[0];
        let analyzer = self.analyzer.as_ref().ok_or_else(|| -> BoxErr {
            Box::new(EsException::illegal_argument(format!("No analyzer configured for field {field}")))
        })?;
        Ok(analyzer.analyze(text).tokens.into_iter().map(|t| Token { term: t.term, term_freq: 1 }).collect())
    }

    /// handleUnlike: the terms of the unliked texts (in the first field)
    /// and documents, never selected.
    fn skip_terms(&self) -> Result<Option<HashSet<(String, String)>>, BoxErr> {
        let mut skip = HashSet::new();
        for text in self.unlike_text.iter().flatten() {
            let field = &self.more_like_fields[0];
            for t in self.tokens(text)? {
                skip.insert((field.clone(), t.term));
            }
        }
        for fields in self.unlike_fields.iter().flatten() {
            for (field, terms) in fields {
                for (term, _) in terms {
                    skip.insert((field.clone(), term.clone()));
                }
            }
        }
        Ok((!skip.is_empty()).then_some(skip))
    }
}

impl ReaderRewrite for MltQuery {
    /// rewrite: XMoreLikeThis over the reader, then createQuery.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mlt = MoreLikeThis {
            field_names: self.more_like_fields.clone(),
            min_term_freq: self.min_term_freq,
            min_doc_freq: self.min_doc_freq,
            max_doc_freq: self.max_doc_freq,
            max_query_terms: self.max_query_terms,
            min_word_len: self.min_word_len,
            max_word_len: self.max_word_len,
            stop_words: self.stop_words.as_ref().map(|s| s.iter().cloned().collect()),
            boost: self.boost_terms,
            boost_factor: self.boost_terms_factor,
            skip_terms: self.skip_terms()?,
            max_clause_count: core_codec_lucene::intervals::max_clause_count(),
        };
        let msm = |q: Query| -> Result<Query, BoxErr> {
            crate::queries::apply_minimum_should_match(q, Some(&self.minimum_should_match)).map_err(|e| -> BoxErr { Box::new(e) })
        };
        let mut should = Vec::new();
        if let Some(like_fields) = &self.like_fields {
            should.push(msm(mlt.like_fields(reader, like_fields)?)?);
        }
        if let Some(texts) = &self.like_text {
            let tokens: Vec<Vec<Token>> = texts.iter().map(|t| self.tokens(t)).collect::<Result<_, _>>()?;
            should.push(msm(mlt.like_texts(reader, &self.more_like_fields[0], &tokens)?)?);
        }
        Ok(Query::Bool { must: Vec::new(), should, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<MltQuery>().is_some_and(|o| o == self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure(body: Value) -> String {
        let e = parse(&body).unwrap_err();
        format!("{}: {}", e.kind, e.reason)
    }

    #[test]
    fn parses_as_from_x_content() {
        let b = parse(&json!({"like": [{"_id": "1"}, "text"], "fields": ["title"], "min_doc_freq": 0, "max_query_terms": null}))
            .unwrap();
        assert_eq!(b.like_texts, ["text"]);
        assert_eq!(b.like_items[0].id.as_deref(), Some("1"));
        assert_eq!(b.min_doc_freq, 0);
        // a null value is skipped
        assert_eq!(b.max_query_terms, 25);
        let b = parse(&json!({"like": {"_index": "i", "_id": "1"}, "unlike": "x", "include": "true"})).unwrap();
        assert!(b.include);
        assert_eq!(b.unlike_texts, ["x"]);
    }

    #[test]
    fn refuses_as_from_x_content() {
        assert_eq!(failure(json!({"fields": ["a"]})), "parsing_exception: more_like_this requires 'like' to be specified");
        assert_eq!(failure(json!({"like": "a", "fields": []})), "parsing_exception: more_like_this requires 'fields' to be non-empty");
        assert_eq!(failure(json!({"like": "a", "fields": "a"})), "parsing_exception: [mlt] query does not support [fields]");
        assert_eq!(failure(json!({"like": "a", "nope": 1})), "parsing_exception: [mlt] query does not support [nope]");
        assert_eq!(failure(json!({"like": "a", "nope": {}})), "parsing_exception: [mlt] query does not support [nope]");
        assert_eq!(
            failure(json!({"like": [["a"]]})),
            "illegal_argument_exception: Content of 'like' parameter should either be a string or an object"
        );
        assert_eq!(
            failure(json!({"like": {"_id": "1", "doc": {}}})),
            "parse_exception: failed to parse More Like This item. either [id] or [doc] can be specified, but not both!"
        );
        assert_eq!(
            failure(json!({"like": {"_index": "i"}})),
            "parse_exception: failed to parse More Like This item. neither [id] nor [doc] is specified!"
        );
        assert_eq!(
            failure(json!({"like": {"_id": "1", "fields": "a"}})),
            "parse_exception: failed to parse More Like This item. field [fields] must be an array"
        );
        assert_eq!(
            failure(json!({"like": {"_id": "1", "x": 1}})),
            "parse_exception: failed to parse More Like This item. unknown field [x]"
        );
        assert_eq!(
            failure(json!({"like": "a", "max_query_terms": 0})),
            "illegal_argument_exception: requires 'maxQueryTerms' to be greater than 0"
        );
    }
}
