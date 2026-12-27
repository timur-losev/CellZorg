// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/TermsSetQueryBuilder.java
//     (fromXContent and its setters, doToQuery, createTermQueries,
//     createValuesSource, ScriptLongValueSource, FieldValuesSource)
//   server/src/main/java/org/elasticsearch/script/TermsSetQueryScript.java
//     (params with num_terms and the lookup's variables, doc; execute's
//     Number, null when the document has no minimum)
//
// The `terms_set` query: the documents matching at least a minimum number
// of the given terms, the minimum a constant (minimum_should_match, which
// CoveringQuery.rewrite turns into a BooleanQuery), a numeric field's doc
// value, or a script's result per document.

use std::any::Any;
use std::sync::Arc;

use core_codec_lucene::covering::{ConstantMinimum, LeafMinimumMatch, MinimumMatch, MinimumMatchSource};
use core_codec_lucene::reader::{BoxErr, SegmentHandle};
use core_codec_lucene::search::Query;
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{err, unsupported, Cx, DslError, FieldKind, FieldTypes, NumberType};
use crate::script_score::{LeafScript, ScoreScript, ScriptContext};

const NAME: &str = "terms_set";

/// How the minimum is given (the three are exclusive).
enum Minimum {
    Value(String),
    Field(String),
    Script(crate::script::Script),
}

/// TermsSetQueryBuilder.fromXContent, then doToQuery on the shard
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut entries = obj.iter();
    let Some((field, spec)) = entries.next() else {
        return Err(unknown_token("END_OBJECT"));
    };
    let Value::Object(spec_obj) = spec else {
        return Err(unknown_token(token_name(spec)));
    };
    let mut values: Vec<Value> = Vec::new();
    let mut minimum_field = None;
    let mut minimum_value = None;
    let mut minimum_script = None;
    let mut query_name = None;
    let mut boost = 1.0f32;
    let does_not_support = |k: &str| err("parsing_exception", format!("[{NAME}] query does not support [{k}]"));
    for (k, v) in spec_obj {
        match v {
            Value::Array(items) if k == "terms" => {
                // TermsQueryBuilder.parseValues
                values = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::Null => return Err(err("parsing_exception", "No value specified for terms query")),
                        Value::Object(_) | Value::Array(_) => {
                            return Err(unsupported(format!("[{NAME}] terms that are objects or arrays are not supported yet")))
                        }
                        _ => values.push(item.clone()),
                    }
                }
            }
            Value::Array(_) => return Err(does_not_support(k)),
            Value::Object(_) if k == "minimum_should_match_script" => {
                minimum_script = Some(crate::script::parse_script_json(v).map_err(exception)?);
            }
            Value::Object(_) => return Err(does_not_support(k)),
            Value::Null => return Err(err("parsing_exception", format!("[{NAME}] unknown token [VALUE_NULL] after [{k}]"))),
            _ => match k.as_str() {
                "minimum_should_match_field" => minimum_field = Some(text(v)),
                "minimum_should_match" => minimum_value = Some(text(v)),
                "boost" => boost = crate::dsl::boost_value("boost", v)?,
                "_name" => query_name = Some(crate::dsl::name_text(NAME, v)?),
                _ => return Err(does_not_support(k)),
            },
        }
    }
    if entries.next().is_some() {
        return Err(unknown_token("FIELD_NAME"));
    }
    crate::dsl::check_boost(NAME, body, boost)?;
    // the builder's setters, in the parser's order: field, value, script
    let illegal = |m: &str| err("illegal_argument_exception", m.to_string());
    let mut minimum = minimum_field.map(Minimum::Field);
    if let Some(v) = minimum_value {
        if minimum.is_some() {
            return Err(illegal("A field or script has already been specified. Cannot specify both a value and a script or field"));
        }
        minimum = Some(Minimum::Value(v));
    }
    if let Some(s) = minimum_script {
        if minimum.is_some() {
            return Err(illegal("A field or value has already been specified. Cannot specify both a script and a field or value"));
        }
        minimum = Some(Minimum::Script(s));
    }
    let FieldTypes::Mapping(map) = types;
    // the coordinator's mapping-free parse only checks the body
    if map.parse_only || map.coordinator {
        return crate::dsl::named(cx, NAME, query_name, Query::boosted(Query::MatchAll, boost));
    }
    let query = to_query(field, &values, minimum, types)?;
    crate::dsl::named(cx, NAME, query_name, Query::boosted(query, boost))
}

/// doToQuery
fn to_query(field: &str, values: &[Value], minimum: Option<Minimum>, types: &FieldTypes) -> Result<Query, DslError> {
    if values.is_empty() {
        return Ok(Query::MatchNone);
    }
    let max = core_codec_lucene::intervals::max_clause_count();
    if values.len() > max {
        return Err(DslError {
            to_query_cause: Some("too_many_clauses"),
            ..crate::multi_term::failed(format!("maxClauseCount is set to {max}"))
        });
    }
    // createTermQueries: the field type's term query of each value, a
    // plain term query on a field that is not mapped
    let field = types.resolve(field);
    types.require_mapped(field)?;
    let mut queries = Vec::with_capacity(values.len());
    for value in values {
        queries.push(match types.kind(field) {
            FieldKind::Unmapped => Query::Term { field: field.to_string(), term: crate::dsl::value_to_string(value)?.into_bytes() },
            _ => crate::dsl::term_query(field, value, types)?,
        });
    }
    let source: Arc<dyn MinimumMatchSource> = match minimum {
        None => {
            return Err(DslError {
                to_query_cause: Some("illegal_state_exception"),
                ..crate::multi_term::failed("No minimum should match has been specified")
            })
        }
        // LongValuesSource.constant, which CoveringQuery.rewrite turns into
        // a BooleanQuery of the queries as SHOULD clauses
        Some(Minimum::Value(spec)) => {
            Arc::new(ConstantMinimum(crate::queries::calculate_min_should_match(values.len() as i32, &spec)? as i64))
        }
        Some(Minimum::Field(name)) => Arc::new(field_source(&name, types)?),
        Some(Minimum::Script(script)) => {
            let FieldTypes::Mapping(map) = types;
            // context.compile(script, TermsSetQueryScript.CONTEXT); a
            // compile error is SearchExecutionContext.toQuery's "failed to
            // create query: " over it
            let compiled = crate::script_score::compile_for(ScriptContext::TermsSet, NAME, &script, map, |cause| {
                let mut out = EsException::new("query_shard_exception", format!("failed to create query: {}", cause.reason), 400);
                out.caused_by = Some(Box::new(cause));
                DslError { exception: Some(Box::new(out)), ..err("query_shard_exception", "compile error") }
            })?;
            // the factory's params: the script's, then num_terms
            let compiled = compiled.with_param("num_terms", Value::from(values.len()));
            Arc::new(ScriptSource { script: Arc::new(compiled) })
        }
    };
    Ok(Query::Covering { queries, minimum: MinimumMatch(source) })
}

/// The minimum_should_match_field's values: the field must be a mapped
/// field with numeric field data
fn field_source(name: &str, types: &FieldTypes) -> Result<FieldSource, DslError> {
    let name = types.resolve(name);
    types.require_mapped(name)?;
    let decode = match types.kind(name) {
        FieldKind::Unmapped => {
            return Err(err("query_shard_exception", format!("failed to find minimum_should_match field [{name}]")));
        }
        FieldKind::Number(t @ (NumberType::HalfFloat | NumberType::Float | NumberType::Double | NumberType::ScaledFloat(_))) => {
            Decode::Floating(t)
        }
        FieldKind::Number(_) | FieldKind::Boolean | FieldKind::Date(_, es_data::date::Resolution::Milliseconds) => Decode::Long,
        FieldKind::Date(_, es_data::date::Resolution::Nanoseconds) => Decode::Nanos,
        // the cast of a keyword's ordinals field data to numeric field data
        FieldKind::Keyword => {
            const ORDINALS: &str = "org.elasticsearch.index.fielddata.plain.SortedSetOrdinalsIndexFieldData";
            const NUMERIC: &str = "org.elasticsearch.index.fielddata.IndexNumericFieldData";
            return Err(DslError {
                to_query_cause: Some("class_cast_exception"),
                ..crate::multi_term::failed(format!(
                    "class {ORDINALS} cannot be cast to class {NUMERIC} ({ORDINALS} and {NUMERIC} are in module org.elasticsearch.server@9.6.0 of loader 'app')"
                ))
            });
        }
        _ => {
            return Err(unsupported(format!(
                "[{NAME}] a minimum_should_match_field [{name}] without numeric doc values is not supported yet"
            )))
        }
    };
    Ok(FieldSource { field: name.to_string(), decode })
}

/// How a field's doc values read as longs (IndexNumericFieldData
/// .getLongValues).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decode {
    Long,
    /// a decimal type: the double, cast to a long
    Floating(NumberType),
    /// date_nanos: NanoSecondFieldData's milliseconds
    Nanos,
}

/// TermsSetQueryBuilder.FieldValuesSource: a document's first numeric doc
/// value
#[derive(Debug)]
struct FieldSource {
    field: String,
    decode: Decode,
}

/// LongValuesSource.fromIntField / fromLongField: a document's numeric
/// doc value
pub(crate) fn long_field_minimum(field: &str) -> MinimumMatch {
    MinimumMatch(Arc::new(FieldSource { field: field.to_string(), decode: Decode::Long }))
}

struct FieldLeaf {
    values: Option<Vec<Vec<i64>>>,
    decode: Decode,
}

impl LeafMinimumMatch for FieldLeaf {
    fn value(&mut self, doc: i32) -> Result<Option<i64>, BoxErr> {
        let Some(&raw) = self.values.as_ref().and_then(|v| v.get(doc as usize)).and_then(|v| v.first()) else {
            return Ok(None);
        };
        Ok(Some(match self.decode {
            Decode::Long => raw,
            Decode::Floating(t) => crate::aggs::decode_floating(t, raw) as i64,
            Decode::Nanos => es_data::date::nanos_to_millis(raw)
                .map_err(|m| Box::new(err("illegal_argument_exception", m)) as BoxErr)?,
        }))
    }
}

impl MinimumMatchSource for FieldSource {
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafMinimumMatch + 'a>, BoxErr> {
        Ok(Box::new(FieldLeaf { values: seg.numeric_dv_by_doc(&self.field)?, decode: self.decode }))
    }

    fn to_string(&self) -> String {
        format!("long({})", self.field)
    }

    fn equals(&self, other: &dyn MinimumMatchSource) -> bool {
        other.as_any().downcast_ref::<FieldSource>().is_some_and(|o| o.field == self.field)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// TermsSetQueryBuilder.ScriptLongValueSource: a script instance per
/// segment
#[derive(Debug)]
struct ScriptSource {
    script: Arc<ScoreScript>,
}

struct ScriptLeaf<'a> {
    script: LeafScript<'a>,
}

impl LeafMinimumMatch for ScriptLeaf<'_> {
    /// setDocument, then execute: no value for a null
    fn value(&mut self, doc: i32) -> Result<Option<i64>, BoxErr> {
        self.script.minimum_match(doc)
    }
}

impl MinimumMatchSource for ScriptSource {
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafMinimumMatch + 'a>, BoxErr> {
        Ok(Box::new(ScriptLeaf { script: self.script.leaf(seg) }))
    }

    fn to_string(&self) -> String {
        format!("script({})", self.script.display())
    }

    fn equals(&self, other: &dyn MinimumMatchSource) -> bool {
        other.as_any().downcast_ref::<ScriptSource>().is_some_and(|o| o.script == self.script)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn unknown_token(token: &str) -> DslError {
    err("parsing_exception", format!("[{NAME}] unknown token [{token}]"))
}

/// The token a JSON value starts with.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

/// parser.text() of a value token
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => crate::json::value(other),
    }
}

/// A failure that is a whole exception.
fn exception(e: EsException) -> DslError {
    let kind = crate::script_score::leak_kind(&e.error_type);
    DslError { exception: Some(Box::new(e.clone())), ..err(kind, e.reason) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{ExistsVia, FieldMap, MappedField};
    use serde_json::json;

    fn query(body: Value) -> Result<Query, DslError> {
        let mut m = FieldMap::new();
        m.insert("tags".into(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        m.insert("req".into(), MappedField::new(FieldKind::Number(NumberType::Long), ExistsVia::FieldExists));
        crate::dsl::parse_query(&json!({ "terms_set": body }), &FieldTypes::Mapping(&m))
    }

    fn reason(body: Value) -> String {
        query(body).expect_err("a failure").reason
    }

    #[test]
    fn the_minimum_is_a_constant_a_field_or_a_script() {
        let Query::Covering { queries, minimum } = query(json!({"tags": {"terms": ["a", "b"], "minimum_should_match": "1"}})).unwrap() else {
            panic!("a covering query");
        };
        assert_eq!(queries.len(), 2);
        assert_eq!(minimum.0.constant(), Some(1));
        let Query::Covering { minimum, .. } = query(json!({"tags": {"terms": ["a"], "minimum_should_match_field": "req"}})).unwrap() else {
            panic!("a covering query");
        };
        assert_eq!(minimum.0.to_string(), "long(req)");
        assert_eq!(query(json!({"tags": {"terms": [], "minimum_should_match": "1"}})).unwrap(), Query::MatchNone);
    }

    #[test]
    fn parse_failures() {
        assert_eq!(reason(json!({"tags": {"terms": ["a"], "foo": 1}})), "[terms_set] query does not support [foo]");
        assert_eq!(reason(json!({"tags": {"terms": ["a", null]}})), "No value specified for terms query");
        assert_eq!(reason(json!({"tags": "a"})), "[terms_set] unknown token [VALUE_STRING]");
        assert_eq!(reason(json!({"tags": {"terms": ["a"]}, "k": {}})), "[terms_set] unknown token [FIELD_NAME]");
        assert_eq!(
            reason(json!({"tags": {"terms": ["a"], "minimum_should_match_field": null}})),
            "[terms_set] unknown token [VALUE_NULL] after [minimum_should_match_field]"
        );
        assert_eq!(
            reason(json!({"tags": {"terms": ["a"], "minimum_should_match_field": "req", "minimum_should_match": "1"}})),
            "A field or script has already been specified. Cannot specify both a value and a script or field"
        );
        assert_eq!(reason(json!({"tags": {"terms": ["a"]}})), "failed to create query: No minimum should match has been specified");
        assert_eq!(
            reason(json!({"tags": {"terms": ["a"], "minimum_should_match_field": "nope"}})),
            "failed to find minimum_should_match field [nope]"
        );
    }
}
