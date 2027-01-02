// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/CombinedFieldsQueryBuilder.java
//   server/src/main/java/org/elasticsearch/index/search/QueryParserHelper.java
//     (parseFieldsAndWeights)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java
//     (fieldExistsInIndex, which no searcher answers with false)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/{ObjectParser,
//     ConstructingObjectParser,AbstractObjectParser}.java (the tokens each
//     field takes, how failures nest, the fields queued until the query
//     arrives and replayed last first)
//
// The combined_fields query: the value analyzed once, by the search
// analyzer all its fields share, each term looked up in every field as if
// the fields were one (Lucene's CombinedFieldQuery, BM25F); a multi-word
// synonym, on fields with positions, a disjunction of the fields' phrases.
// Text fields only, each with the index's default similarity.
//
// The body is read as its ConstructingObjectParser reads it: a field
// parser's failure is `[combined_fields] failed to parse field [f]`
// around the cause; the setters of fields before `query` wait until the
// query arrives and then run last first, so a failing one nests twice more
// (`[combined_fields] failed to parse field [query]` around `failed to
// build [combined_fields] after last required field arrived`). A negative
// boost prints the builder as it is at that moment.
//
// A pattern among the fields reaches only fields the shard holds (its
// field infos), so such a query is built as it is rewritten against each
// shard's reader, as multi_match's is (`resolve_mapping_fields`).
//
// The resolved fields keep the iteration order of their Java HashMap,
// which decides the first failure, the field the value is analyzed for,
// and the order of a phrase's clauses.
//
// A match_only_text field (family type text) is read as a text field
// without norms or frequencies.
//
// Not ported: a field of a type this node does not serve, a metadata field
// other than `_id`, a text field whose analyzers do not resolve:
// unsupported_query_exception.

use std::any::Any;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use core_analysis_lucene::Token;
use core_codec_lucene::combined_field::{CombinedFieldBuilder, CombinedFieldError};
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, FieldSimilarity, Query, ReaderRewrite};
use es_data::analysis::NamedAnalyzer;
use serde_json::Value;

use crate::dsl::{
    boost_value, err, operator_from_string, to_query_failure, unsupported, value_to_string, DslError, FieldKind,
    FieldMap, FieldTypes,
};
use crate::json::{java_float, string};
use crate::match_builders::{illegal, is_unindexed_text, parsing, token_name, MappedType};
use crate::match_query::{field_phrase_query, is_unserved, CrossFields, MatchField, MatchQueryParser, ZeroTermsQuery};
use crate::multi_term::{boolean_value, text_or_null};

const NAME: &str = "combined_fields";

/// The fields the parser declares (ObjectParser's field parsers, which
/// an unknown field's suggestions come from).
const DECLARED: &[&str] = &[
    "query",
    "fields",
    "operator",
    "minimum_should_match",
    "auto_generate_synonyms_phrase_query",
    "zero_terms_query",
    "boost",
    "_name",
];

/// CombinedFieldsQueryBuilder: what it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CombinedFields {
    value: String,
    /// fieldsAndBoosts, a TreeMap
    fields: BTreeMap<String, f32>,
    /// Operator.AND
    must: bool,
    minimum_should_match: Option<String>,
    zero_terms_query: ZeroTermsQuery,
    auto_generate_synonyms_phrase_query: bool,
    boost: f32,
    name: Option<String>,
}

/// A setter the parser calls with a field's parsed value.
enum Setter {
    Fields(Vec<String>),
    Operator(bool),
    MinimumShouldMatch(Option<String>),
    AutoGenerate(bool),
    ZeroTerms(ZeroTermsQuery),
    Boost(f32),
    Name(String),
}

/// A field's parsed value: the constructor argument, or a setter's.
enum Parsed {
    Query(String),
    Set(Setter),
}

/// An XContentParseException around a failure (DIVERGENCES D-0001: no
/// positions). This port's refusals of what it does not serve stay bare.
fn wrapped(reason: String, inner: DslError) -> DslError {
    if is_unserved(&inner) {
        return inner;
    }
    let mut caused_by = vec![(inner.kind, inner.reason)];
    caused_by.extend(inner.caused_by);
    DslError { kind: "x_content_parse_exception", reason, to_query_cause: None, caused_by, exception: None }
}

/// ObjectParser.parseValue's wrapping of a field parser's failure.
fn failed_to_parse(field: &str, inner: DslError) -> DslError {
    wrapped(format!("[{NAME}] failed to parse field [{field}]"), inner)
}

/// ObjectParser.ValueType of each declared field: STRING_ARRAY,
/// INT_OR_NULL, BOOLEAN, FLOAT, else STRING.
fn supports(field: &str, v: &Value) -> bool {
    match field {
        "fields" => matches!(v, Value::Array(_) | Value::String(_)),
        "minimum_should_match" => matches!(v, Value::Number(_) | Value::String(_) | Value::Null),
        "auto_generate_synonyms_phrase_query" => matches!(v, Value::Bool(_) | Value::String(_)),
        "boost" => matches!(v, Value::Number(_) | Value::String(_)),
        _ => matches!(v, Value::String(_)),
    }
}

/// XContentParser.text() of a value (a field of `fields`): no text for
/// null or an object (DIVERGENCES D-0001: the message without the token's
/// location), a nested array refused by parseArray.
fn item_text(v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(_) | Value::Bool(_) => value_to_string(v),
        Value::Null | Value::Object(_) => Err(illegal(format!("Expected text but found {}", token_name(v)))),
        Value::Array(_) => Err(err("illegal_state_exception", "expected value but got [START_ARRAY]")),
    }
}

/// A declared field's parser: its value read, the setter's argument made.
fn parse_value(field: &str, v: &Value) -> Result<Parsed, DslError> {
    let text = || match v {
        Value::String(s) => s.clone(),
        _ => unreachable!("STRING fields take strings only"),
    };
    Ok(match field {
        "query" => Parsed::Query(text()),
        // declareStringArray: AbstractObjectParser.parseArray of text()
        "fields" => Parsed::Set(Setter::Fields(match v {
            Value::Array(items) => items.iter().map(item_text).collect::<Result<_, _>>()?,
            v => vec![item_text(v)?],
        })),
        // Operator.fromString
        "operator" => Parsed::Set(Setter::Operator(operator_from_string(v)? == "and")),
        "minimum_should_match" => Parsed::Set(Setter::MinimumShouldMatch(text_or_null(NAME, field, v)?)),
        "auto_generate_synonyms_phrase_query" => Parsed::Set(Setter::AutoGenerate(boolean_value(NAME, field, v)?)),
        "zero_terms_query" => {
            let value = text();
            Parsed::Set(Setter::ZeroTerms(if value.eq_ignore_ascii_case("none") {
                ZeroTermsQuery::None
            } else if value.eq_ignore_ascii_case("all") {
                ZeroTermsQuery::All
            } else {
                return Err(illegal(format!("Unsupported [zero_terms_query] value [{value}]")));
            }))
        }
        "boost" => Parsed::Set(Setter::Boost(boost_value(NAME, v)?)),
        _ => Parsed::Set(Setter::Name(text())),
    })
}

/// CombinedFieldsQueryBuilder.fromXContent: the ConstructingObjectParser
/// over the body.
fn parse(body: &Value) -> Result<CombinedFields, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut target: Option<CombinedFields> = None;
    let mut queued: Vec<(&str, Setter)> = Vec::new();
    for (k, v) in obj {
        if !DECLARED.contains(&k.as_str()) {
            return Err(err("x_content_parse_exception", crate::aliases::unknown_field(NAME, k, DECLARED)));
        }
        if !supports(k, v) {
            return Err(err(
                "x_content_parse_exception",
                format!("[{NAME}] {k} doesn't support values of type: {}", token_name(v)),
            ));
        }
        match parse_value(k, v).map_err(|e| failed_to_parse(k, e))? {
            // the constructor argument: the target built, the queued
            // setters run last first
            Parsed::Query(value) => {
                let mut built = CombinedFields::new(value);
                while let Some((field, setter)) = queued.pop() {
                    built.apply(setter).map_err(|e| {
                        let replayed = failed_to_parse(field, e);
                        if is_unserved(&replayed) {
                            return replayed;
                        }
                        failed_to_parse(
                            k,
                            wrapped(format!("failed to build [{NAME}] after last required field arrived"), replayed),
                        )
                    })?;
                }
                target = Some(built);
            }
            Parsed::Set(setter) => match target.as_mut() {
                Some(t) => t.apply(setter).map_err(|e| failed_to_parse(k, e))?,
                None => queued.push((k, setter)),
            },
        }
    }
    // Target.finish: the query never came
    target.ok_or_else(|| illegal("Required [query]"))
}

impl CombinedFields {
    fn new(value: String) -> Self {
        CombinedFields {
            value,
            fields: BTreeMap::new(),
            must: false,
            minimum_should_match: None,
            zero_terms_query: ZeroTermsQuery::None,
            auto_generate_synonyms_phrase_query: true,
            boost: 1.0,
            name: None,
        }
    }

    /// The setters, with their checks.
    fn apply(&mut self, setter: Setter) -> Result<(), DslError> {
        match setter {
            Setter::Fields(values) => {
                // fields(map): every boost validated before any is put
                // (validateFieldBoost; a NaN passes)
                let map = crate::multi_match::parse_fields_and_weights(&values)?;
                if map.iter().any(|(_, b)| *b < 1.0) {
                    return Err(illegal(format!("[{NAME}] requires field boosts to be >= 1.0")));
                }
                self.fields.extend(map);
            }
            Setter::Operator(must) => self.must = must,
            Setter::MinimumShouldMatch(m) => self.minimum_should_match = m,
            Setter::AutoGenerate(b) => self.auto_generate_synonyms_phrase_query = b,
            Setter::ZeroTerms(z) => self.zero_terms_query = z,
            // AbstractQueryBuilder.boost: negative by Float.compare
            Setter::Boost(b) => {
                if b < 0.0 || (b == 0.0 && b.is_sign_negative()) {
                    let json = format!("{{{}:{}}}", string(NAME), self.to_xcontent());
                    return Err(illegal(crate::query_builder_json::boost_message(&json)));
                }
                self.boost = b;
            }
            Setter::Name(n) => self.name = Some(n),
        }
        Ok(())
    }

    /// doXContent: the builder's object (compact).
    pub(crate) fn to_xcontent(&self) -> String {
        let mut members = vec![format!("{}:{}", string("query"), string(&self.value))];
        let fields: Vec<String> = self.fields.iter().map(|(f, b)| string(&format!("{f}^{}", java_float(*b)))).collect();
        members.push(format!("{}:[{}]", string("fields"), fields.join(",")));
        if self.must {
            members.push(format!("{}:{}", string("operator"), string("AND")));
        }
        if let Some(m) = &self.minimum_should_match {
            members.push(format!("{}:{}", string("minimum_should_match"), string(m)));
        }
        if self.zero_terms_query == ZeroTermsQuery::All {
            members.push(format!("{}:{}", string("zero_terms_query"), string("ALL")));
        }
        if !self.auto_generate_synonyms_phrase_query {
            members.push(format!("{}:false", string("auto_generate_synonyms_phrase_query")));
        }
        // boostAndQueryNameToXContent
        if self.boost != 1.0 {
            members.push(format!("{}:{}", string("boost"), java_float(self.boost)));
        }
        if let Some(n) = &self.name {
            members.push(format!("{}:{}", string("_name"), string(n)));
        }
        format!("{{{}}}", members.join(","))
    }

    /// doToQuery up to the resolution of the fields; a pattern among them
    /// defers the rest to each shard's reader.
    fn to_query(&self, types: &FieldTypes) -> Result<Query, DslError> {
        if self.fields.is_empty() {
            return Err(to_query_failure(illegal(format!("In [{NAME}] query, at least one field must be provided"))));
        }
        if self.fields.keys().any(|f| crate::glob::is_simple_match_pattern(f)) {
            let FieldTypes::Mapping(kinds) = types;
            return Ok(Query::Custom(CustomQuery(Arc::new(DeferredCombinedFields {
                query: self.clone(),
                kinds: Arc::new((*kinds).clone()),
            }))));
        }
        self.build(types, &|_| true)
    }

    /// The rest of doToQuery, its failures as SearchExecutionContext
    /// .toQuery reports them.
    fn build(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, DslError> {
        self.build_query(types, in_index).map_err(to_query_failure)
    }

    fn build_query(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, DslError> {
        let fields: Vec<(String, f32)> = self.fields.iter().map(|(f, b)| (f.clone(), *b)).collect();
        let resolved = crate::multi_match::resolve_mapping_fields(NAME, types, &fields, None, in_index)?;
        let mapped = |f: &str| types.kind(f) != FieldKind::Unmapped;
        // Queries.newUnmappedFieldsQuery
        if !resolved.iter().any(|(f, _)| mapped(f)) {
            return Ok(Query::MatchNone);
        }
        // validateSimilarity: no field names a similarity, and the
        // index's default one (SearchExecutionContext.getDefaultSimilarity)
        // is BM25
        if resolved.iter().any(|(f, _)| mapped(f) && types.mapped(f).is_some_and(|m| m.similarity)) {
            return Err(illegal(format!("[{NAME}] queries cannot be used with per-field similarities")));
        }
        let FieldTypes::Mapping(kinds) = types;
        if !matches!(kinds.analyzers.similarities().default_similarity(), FieldSimilarity::Bm25 { .. }) {
            return Err(illegal(format!("[{NAME}] queries can only be used with the [BM25] similarity")));
        }
        let mut shared: Option<Arc<NamedAnalyzer>> = None;
        let mut fields: Vec<(MappedType, f32)> = Vec::new();
        for (name, boost) in &resolved {
            if !mapped(name) {
                continue;
            }
            let ft = MappedType::new(name, types);
            let analyzer = text_search_analyzer(name, &ft, types)?;
            if shared.as_ref().is_some_and(|s| s.name != analyzer.name) {
                return Err(illegal(format!("All fields in [{NAME}] query must have the same search analyzer")));
            }
            shared = Some(analyzer);
            fields.push((ft, *boost));
        }
        let analyzer = shared.expect("a mapped field");
        let can_generate =
            self.auto_generate_synonyms_phrase_query && fields.iter().all(|(ft, _)| ft.has_positions());
        let parser = MatchQueryParser {
            must: self.must,
            auto_generate_synonyms_phrase_query: can_generate,
            ..MatchQueryParser::default()
        };
        let builder = CombinedFieldsBuilder { fields: &fields };
        // the placeholder field: the first
        let analyzed = analyzer.analyze(&self.value);
        Ok(match parser.create_boolean_query(&fields[0].0, &analyzed, Some(&builder), !analyzer.disables_graph())? {
            Some(q) => crate::queries::maybe_apply_minimum_should_match(q, self.minimum_should_match.as_deref())?,
            // none or all, which give a query
            None => self.zero_terms_query.as_query().expect("a query"),
        })
    }
}

/// The search analyzer of a field of a text family (its
/// TextSearchInfo.searchAnalyzer); any other type is refused, the fields
/// of a search_as_you_type structure too (their family is their own).
fn text_search_analyzer(name: &str, ft: &MappedType, types: &FieldTypes) -> Result<Arc<NamedAnalyzer>, DslError> {
    let search_named = types.mapped(name).and_then(|m| m.search_named.clone());
    let sayt = types.mapped(name).is_some_and(|m| m.sayt.is_some());
    if (ft.is_text() || is_unindexed_text(name, types)) && !sayt {
        if let Some(a) = search_named {
            return Ok(a);
        }
    }
    // a metadata field of every index: its type is named as the field is
    // (each mapper's CONTENT_TYPE is its NAME); `_slice_key` and
    // `_unmapped`, mapped only where their feature is on, stay refused
    if types.is_metadata(name) && !matches!(name, "_slice_key" | "_unmapped") {
        return Err(illegal(format!("Field [{name}] of type [{name}] does not support [{NAME}] queries")));
    }
    if ft.type_name().is_empty() || ft.type_name() == "text" {
        return Err(unsupported(format!("[{NAME}] over the field [{name}] is not supported yet")));
    }
    Err(illegal(format!(
        "Field [{}] of type [{}] does not support [{NAME}] queries",
        ft.type_field_name(),
        ft.type_name()
    )))
}

/// CombinedFieldsBuilder: Lucene's QueryBuilder whose terms and synonyms
/// are CombinedFieldQuery over every field, and whose phrases are a
/// disjunction of the fields' phrases.
struct CombinedFieldsBuilder<'a, 'b> {
    fields: &'b [(MappedType<'a>, f32)],
}

/// The failures of CombinedFieldQuery.Builder.
fn builder_failure(e: CombinedFieldError) -> DslError {
    match e {
        CombinedFieldError::Weight => illegal(e.to_string()),
        CombinedFieldError::TooManyClauses { .. } => err("too_many_clauses", e.to_string()),
    }
}

impl CrossFields for CombinedFieldsBuilder<'_, '_> {
    fn term_query(&self, term: &str) -> Result<Query, DslError> {
        self.synonym_query(&[term])
    }

    fn synonym_query(&self, terms: &[&str]) -> Result<Query, DslError> {
        let max = core_codec_lucene::intervals::max_clause_count();
        let mut query = CombinedFieldBuilder::new();
        for t in terms {
            query.add_term(t.as_bytes(), max).map_err(builder_failure)?;
        }
        for (ft, boost) in self.fields {
            query.add_field(ft.name(), *boost).map_err(builder_failure)?;
        }
        query.build(max).map_err(builder_failure)
    }

    /// analyzePhrase: each field's phrase query, boosted unless its boost
    /// is 1, as SHOULD clauses. A multi-phrase (QueryBuilder's own
    /// analyzeMultiPhrase, over the placeholder field) is not reached: a
    /// boolean query's phrases come from the paths of a token graph, which
    /// stack no tokens.
    fn phrase_query(&self, tokens: &[Token], end: Option<u32>, slop: i32, multi: bool) -> Result<Query, DslError> {
        if multi {
            return field_phrase_query(&self.fields[0].0, tokens, end, slop, true);
        }
        let mut should = Vec::with_capacity(self.fields.len());
        for (ft, boost) in self.fields {
            let q = field_phrase_query(ft, tokens, end, slop, false)?;
            should.push(if *boost != 1.0 { Query::Boost { query: Box::new(q), boost: *boost } } else { q });
        }
        Ok(Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 })
    }
}

/// A combined_fields query whose fields hold a pattern, built against
/// each shard's reader: the pattern reaches the fields its segments hold.
#[derive(Debug)]
struct DeferredCombinedFields {
    query: CombinedFields,
    /// the field types of the index (the shard's mapping)
    kinds: Arc<FieldMap>,
}

/// Whether a custom query is this builder's doToQuery, deferred to the
/// shard's reader.
pub(crate) fn is_deferred(q: &dyn ReaderRewrite) -> bool {
    q.as_any().is::<DeferredCombinedFields>()
}

impl ReaderRewrite for DeferredCombinedFields {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        // SearchExecutionContext.fieldExistsInIndex: the field infos of
        // every leaf
        let in_index: HashSet<&str> =
            reader.leaves.iter().flat_map(|l| l.seg.fields.iter().map(|f| f.name.as_str())).collect();
        let types = FieldTypes::Mapping(&self.kinds);
        self.query.build(&types, &|f| self.kinds.all_fields_exist || in_index.contains(f)).map_err(|e| -> BoxErr { Box::new(e) })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<DeferredCombinedFields>().is_some_and(|o| o.query == self.query && o.kinds == self.kinds)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// SearchExecutionContext.fieldExistsInIndex without a searcher: no
    /// field, unless the context says every field may exist (the
    /// percolator's)
    fn without_reader(&self) -> Option<Result<Query, BoxErr>> {
        let types = FieldTypes::Mapping(&self.kinds);
        let all = self.kinds.all_fields_exist;
        Some(self.query.build(&types, &|_| all).map_err(|e| -> BoxErr { Box::new(e) }))
    }
}

/// The combined_fields query: the query (boosted) and its name.
pub(crate) fn combined_fields_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let q = parse(body)?;
    let query = q.to_query(types)?;
    Ok((Query::boosted(query, q.boost), q.name.clone()))
}

/// The builder of a body as it prints once parsed (an inner query of a
/// query whose negative boost prints it); None when the body fails.
pub(crate) fn printed_body(body: &Value) -> Option<String> {
    parse(body).ok().map(|q| q.to_xcontent())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure(body: Value) -> String {
        let e = parse(&body).unwrap_err();
        let mut out = format!("{}: {}", e.kind, e.reason);
        for (kind, reason) in &e.caused_by {
            out.push_str(&format!(" / {kind}: {reason}"));
        }
        out
    }

    #[test]
    fn fields_parse_as_parse_fields_and_weights_reads_them() {
        let q = parse(&json!({"query": "x", "fields": ["a^2", "b", "a^3", "c^2", "c"]})).unwrap();
        // "a^3" is not the key "a^2" was put under; "c" finds "c" (boost 2)
        let fields: Vec<(&str, f32)> = q.fields.iter().map(|(f, b)| (f.as_str(), *b)).collect();
        assert_eq!(fields, vec![("a", 3.0), ("b", 1.0), ("c", 2.0)]);
        let q = parse(&json!({"query": "x", "fields": "a^1.5"})).unwrap();
        assert_eq!(q.fields.get("a"), Some(&1.5));
    }

    #[test]
    fn failures_nest_as_the_parsers_wrap_them() {
        assert_eq!(failure(json!({"fields": ["a"]})), "illegal_argument_exception: Required [query]");
        assert_eq!(
            failure(json!({"query": 5})),
            "x_content_parse_exception: [combined_fields] query doesn't support values of type: VALUE_NUMBER"
        );
        assert_eq!(
            failure(json!({"query": "x", "field": ["a"]})),
            "x_content_parse_exception: [combined_fields] unknown field [field] did you mean [fields]?"
        );
        assert_eq!(
            failure(json!({"query": "x", "fields": ["a^0.5"]})),
            "x_content_parse_exception: [combined_fields] failed to parse field [fields] / illegal_argument_exception: [combined_fields] requires field boosts to be >= 1.0"
        );
        assert_eq!(
            failure(json!({"fields": ["a^0.5"], "query": "x"})),
            "x_content_parse_exception: [combined_fields] failed to parse field [query] / x_content_parse_exception: failed to build [combined_fields] after last required field arrived / x_content_parse_exception: [combined_fields] failed to parse field [fields] / illegal_argument_exception: [combined_fields] requires field boosts to be >= 1.0"
        );
        assert_eq!(
            failure(json!({"query": "x", "fields": ["a^x"]})),
            "x_content_parse_exception: [combined_fields] failed to parse field [fields] / number_format_exception: For input string: \"x\""
        );
        assert_eq!(
            failure(json!({"query": "x", "zero_terms_query": "some"})),
            "x_content_parse_exception: [combined_fields] failed to parse field [zero_terms_query] / illegal_argument_exception: Unsupported [zero_terms_query] value [some]"
        );
    }

    #[test]
    fn queued_setters_run_last_first() {
        // the boost runs before the fields queued ahead of it: it prints
        // none of them
        let e = parse(&json!({"fields": ["a"], "boost": -1, "query": "x"})).unwrap_err();
        let (_, reason) = e.caused_by.last().unwrap();
        assert!(reason.contains("\"fields\" : [ ]"), "{reason}");
        let e = parse(&json!({"boost": -1, "fields": ["a"], "query": "x"})).unwrap_err();
        let (_, reason) = e.caused_by.last().unwrap();
        assert!(reason.contains("\"a^1.0\""), "{reason}");
    }

    #[test]
    fn prints_as_do_x_content() {
        let q = parse(&json!({"query": "x", "fields": ["b^2", "a"], "operator": "and", "minimum_should_match": 2,
            "zero_terms_query": "all", "auto_generate_synonyms_phrase_query": false, "boost": 3, "_name": "n"}))
        .unwrap();
        assert_eq!(
            q.to_xcontent(),
            r#"{"query":"x","fields":["a^1.0","b^2.0"],"operator":"AND","minimum_should_match":"2","zero_terms_query":"ALL","auto_generate_synonyms_phrase_query":false,"boost":3.0,"_name":"n"}"#
        );
    }
}
