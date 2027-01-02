// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/SimpleQueryStringBuilder.java
//   server/src/main/java/org/elasticsearch/index/query/SimpleQueryStringFlag.java
//   server/src/main/java/org/elasticsearch/index/search/SimpleQueryStringQueryParser.java
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//     (maybeApplyMinimumShouldMatch)
//   server/src/main/java/org/elasticsearch/common/Strings.java (cleanTruncate)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java
//     (fieldExistsInIndex, which no searcher answers with false)
//
// The simple_query_string query: a query string in Lucene's simple
// syntax (core_codec_lucene::simple_query_parser: `+`, `|`, `-`, quoted
// phrases with a slop, `*` prefixes, `~` fuzzy terms, parentheses) over
// several fields, whose parts become queries as Elasticsearch's parser
// makes them:
//
// - a term: a multi_match query of the query's type (most_fields by
//   default) over the fields, which drops out when the analysis leaves no
//   token (the zero terms option NULL);
// - a phrase: a phrase multi_match over the fields, or over each field's
//   `quote_field_suffix` variant where that is mapped;
// - a fuzzy term or a prefix: each field's fuzzy or prefix query of the
//   text its search analyzer normalizes, the fields' queries in a
//   disjunction summing their scores; with `analyze_wildcard`, a prefix is
//   analyzed, the last position's tokens taken as prefixes.
//
// A field that cannot take a part fails the query, unless lenient: then
// that part matches nothing there. Lenient is the default when the fields
// are (or default to) every field, `*`.
//
// The builder's fields are a HashMap (filled by putAll, which pre-sizes
// the table) and the resolved fields another: their Java iteration order
// decides the order of the clauses and which failure is reported first.
//
// minimum_should_match applies to the parsed query when it is a
// BooleanQuery. A disjunction over several fields is a
// DisjunctionMaxQuery there, which this port may hold as the BooleanQuery
// it rewrites to (a tie breaker of 1), so whether the parsed query is one
// is followed apart.
//
// The parse recurses per parenthesis; Elasticsearch catches the stack
// overflow of a query nested too deep (`query is too deeply nested`),
// whose depth its thread's stack decides: here a fixed limit (DIVERGENCES
// D-0046).
//
// Not ported: index.query.default_field (refused at index creation, so
// always `*`); fuzzy and prefix parts over a field of a type this node
// does not serve, refused as unsupported.

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use core_analysis_lucene::Analyzed;
use core_codec_lucene::automaton::prefix_automaton;
use core_codec_lucene::multi_term::TooManyClauses;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_codec_lucene::simple_query_parser::{
    Factories, Refusal, SimpleQueryParser, AND_OPERATOR, ESCAPE_OPERATOR, FUZZY_OPERATOR, NEAR_OPERATOR, NOT_OPERATOR,
    OR_OPERATOR, PHRASE_OPERATOR, PRECEDENCE_OPERATORS, PREFIX_OPERATOR, WHITESPACE_OPERATOR,
};
use es_data::analysis::NamedAnalyzer;
use serde_json::Value;

use crate::dsl::{
    boost_value, err, name_text, operator_from_string, to_query_failure, unsupported, DslError, FieldKind, FieldMap,
    FieldTypes,
};
use crate::fuzziness::Fuzziness;
use crate::json::{java_float, string};
use crate::match_builders::{illegal, named_analyzer, no_text_search, parsing, text, token_name, MappedType};
use crate::match_query::{is_unserved, keyword_analyzed, FuzzyOptions, MatchField, MatchQueryParser, ZeroTermsQuery};
use crate::multi_match::{
    parse_fields_and_weights, resolve_mapping_fields, search_analyzer, MultiMatchQueryParser, MultiMatchType, SearchAnalyzer,
};
use crate::aggs::IntFailure;
use crate::multi_term::{boolean_value, text_or_null};

const NAME: &str = "simple_query_string";

/// SimpleQueryStringFlag.ALL
const ALL_FLAGS: i32 = -1;

/// The deepest nesting of parentheses parsed (DIVERGENCES D-0046): the
/// connection threads' stack (`crate::http::CONNECTION_STACK_SIZE`) holds
/// the recursion of a query this deep many times over.
pub(crate) const MAX_NESTING: usize = 1000;

/// The flags by name (SimpleQueryStringFlag; NEAR and SLOP alike).
const FLAGS: &[(&str, i32)] = &[
    ("AND", AND_OPERATOR),
    ("NOT", NOT_OPERATOR),
    ("OR", OR_OPERATOR),
    ("PREFIX", PREFIX_OPERATOR),
    ("PHRASE", PHRASE_OPERATOR),
    ("PRECEDENCE", PRECEDENCE_OPERATORS),
    ("ESCAPE", ESCAPE_OPERATOR),
    ("WHITESPACE", WHITESPACE_OPERATOR),
    ("FUZZY", FUZZY_OPERATOR),
    ("NEAR", NEAR_OPERATOR),
    ("SLOP", NEAR_OPERATOR),
];

/// SimpleQueryStringBuilder: what it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SimpleQueryString {
    query: String,
    /// fieldsAndWeights, in its HashMap's iteration order
    fields: Vec<(String, f32)>,
    analyzer: Option<String>,
    /// the default operator is AND
    must: bool,
    minimum_should_match: Option<String>,
    flags: i32,
    /// lenient, when given (lenientSet)
    lenient: Option<bool>,
    analyze_wildcard: bool,
    quote_field_suffix: Option<String>,
    auto_generate_synonyms_phrase_query: bool,
    fuzzy_prefix_length: i32,
    fuzzy_max_expansions: i32,
    fuzzy_transpositions: bool,
    kind: MultiMatchType,
    boost: f32,
    name: Option<String>,
}

/// SimpleQueryStringFlag.resolveFlags: names joined by `|`, any case
/// (Locale.ROOT); NONE or ALL decides alone, where it stands.
pub(crate) fn resolve_flags(flags: &str) -> Result<i32, DslError> {
    if flags.is_empty() {
        return Ok(ALL_FLAGS);
    }
    let mut magic = 0;
    for s in flags.split('|') {
        if s.is_empty() {
            continue;
        }
        match s.to_uppercase().as_str() {
            "NONE" => return Ok(0),
            "ALL" => return Ok(ALL_FLAGS),
            upper => match FLAGS.iter().find(|(n, _)| *n == upper) {
                Some((_, v)) => magic |= v,
                None => return Err(illegal(format!("Unknown {NAME} flag [{s}]"))),
            },
        }
    }
    Ok(magic)
}

/// XContentParser.text() of an item of `fields`: no text for null, an
/// object or an array (DIVERGENCES D-0001: the message without the
/// token's location).
pub(crate) fn item_text(query: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => text(query, "fields", v),
        other => Err(illegal(format!("Expected text but found {}", token_name(other)))),
    }
}

/// A Jackson JsonParseException the content parser rethrows (D-0001:
/// without its location).
pub(crate) fn json_parse(message: String) -> DslError {
    DslError {
        kind: "x_content_parse_exception",
        reason: message.clone(),
        to_query_cause: None,
        caused_by: vec![("json_parse_exception", message)],
        exception: None,
    }
}

/// Jackson's name of a value's token (JsonToken), which its messages
/// print.
fn jackson_token(v: &Value) -> &'static str {
    match v {
        Value::Bool(true) => "VALUE_TRUE",
        Value::Bool(false) => "VALUE_FALSE",
        Value::Number(n) if n.is_f64() => "VALUE_NUMBER_FLOAT",
        Value::Number(_) => "VALUE_NUMBER_INT",
        Value::String(_) => "VALUE_STRING",
        Value::Null => "VALUE_NULL",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

/// Jackson's refusal of a numeric accessor on a token that is no number.
pub(crate) fn not_numeric(v: &Value) -> DslError {
    json_parse(format!("Current token ({}) not numeric, can not use numeric value accessors", jackson_token(v)))
}

/// XContentParser.intValue (with coercion), whose failure fromXContent
/// throws as it is.
pub(crate) fn int_param(query: &str, v: &Value) -> Result<i32, DslError> {
    crate::aggs::x_content_int(v).map_err(|e| match e {
        IntFailure::Chain(mut causes) => {
            let (kind, reason) = causes.remove(0);
            DslError { kind, reason, to_query_cause: None, caused_by: causes, exception: None }
        }
        IntFailure::Unserved(m) => unsupported(format!("[{query}] a number given as a {m} is not supported yet")),
        IntFailure::Token(_) => not_numeric(v),
    })
}

/// XContentParser.booleanValue: a string as Booleans.parseBoolean reads
/// it (blank: false), else the token's own boolean.
pub(crate) fn bool_param(query: &str, k: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Number(_) => Err(json_parse(format!("Current token ({}) not of boolean type", jackson_token(v)))),
        _ => boolean_value(query, k, v),
    }
}

/// AbstractQueryBuilder.checkNegativeBoost: below zero by Float.compare
/// (-0.0 among them, NaN not).
pub(crate) fn is_negative(boost: f32) -> bool {
    boost < 0.0 || (boost == 0.0 && boost.is_sign_negative())
}

/// SimpleQueryStringBuilder.fromXContent, then the builder's setters in
/// the order it calls them.
fn parse(body: &Value) -> Result<SimpleQueryString, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut query = None;
    let mut boost = 1.0f32;
    let mut query_name = None;
    let mut minimum_should_match = None;
    let mut fields = None;
    let mut must = false;
    let mut analyzer = None;
    let mut flags = ALL_FLAGS;
    let mut lenient = None;
    let mut analyze_wildcard = false;
    let mut quote_field_suffix = None;
    let mut auto_generate = true;
    let mut fuzzy_prefix_length = 0;
    let mut fuzzy_max_expansions = 50;
    let mut fuzzy_transpositions = true;
    let mut kind = MultiMatchType::MostFields;
    for (k, v) in obj {
        match v {
            Value::Array(items) => {
                if k != "fields" {
                    return Err(parsing(format!("[{NAME}] query does not support [{k}]")));
                }
                let texts = items.iter().map(|v| item_text(NAME, v)).collect::<Result<Vec<_>, _>>()?;
                fields = Some(parse_fields_and_weights(&texts)?);
            }
            // no value token (Token.isValue)
            Value::Object(_) | Value::Null => {
                return Err(parsing(format!("[{NAME}] unknown token [{}] after [{k}]", token_name(v))));
            }
            _ => match k.as_str() {
                "query" => query = Some(text(NAME, k, v)?),
                // XContentParser.floatValue
                "boost" if v.is_boolean() => return Err(not_numeric(v)),
                "boost" => boost = boost_value(NAME, v)?,
                "analyzer" => analyzer = Some(text(NAME, k, v)?),
                "default_operator" => must = operator_from_string(v)? == "and",
                "flags" => {
                    flags = match v {
                        Value::Number(_) => {
                            let f = int_param(NAME, v)?;
                            if f < 0 {
                                ALL_FLAGS
                            } else {
                                f
                            }
                        }
                        _ => resolve_flags(&text(NAME, k, v)?)?,
                    }
                }
                "lenient" => lenient = Some(bool_param(NAME, k, v)?),
                "analyze_wildcard" => analyze_wildcard = bool_param(NAME, k, v)?,
                "_name" => query_name = Some(name_text(NAME, v)?),
                "minimum_should_match" => minimum_should_match = text_or_null(NAME, k, v)?,
                "quote_field_suffix" => quote_field_suffix = text_or_null(NAME, k, v)?,
                "auto_generate_synonyms_phrase_query" => auto_generate = bool_param(NAME, k, v)?,
                "fuzzy_prefix_length" => fuzzy_prefix_length = int_param(NAME, v)?,
                "fuzzy_max_expansions" => fuzzy_max_expansions = int_param(NAME, v)?,
                "fuzzy_transpositions" => fuzzy_transpositions = bool_param(NAME, k, v)?,
                "type" => kind = MultiMatchType::parse(&text(NAME, k, v)?)?,
                _ => return Err(parsing(format!("[{NAME}] unsupported field [{k}]"))),
            },
        }
    }
    let query = query.ok_or_else(|| parsing(format!("[{NAME}] query text missing")))?;
    let mut q = SimpleQueryString {
        query,
        fields: Vec::new(),
        analyzer: None,
        must: false,
        minimum_should_match: None,
        flags: ALL_FLAGS,
        lenient: None,
        analyze_wildcard: false,
        quote_field_suffix: None,
        auto_generate_synonyms_phrase_query: true,
        fuzzy_prefix_length: 0,
        fuzzy_max_expansions: 50,
        fuzzy_transpositions: true,
        kind: MultiMatchType::MostFields,
        boost: 1.0,
        name: None,
    };
    if let Some(map) = fields {
        // fields(map): every boost checked before any is put, the builder
        // holding its text alone
        if map.iter().any(|(_, b)| is_negative(*b)) {
            return Err(illegal(q.boost_message()));
        }
        // putAll into the builder's empty HashMap: a pre-sized copy
        let keys: Vec<&str> = map.iter().map(|(f, _)| f.as_str()).collect();
        q.fields = core_codec_lucene::java_hash::hash_map_copy_order(&keys).into_iter().map(|i| map[i].clone()).collect();
    }
    if is_negative(boost) {
        return Err(illegal(q.boost_message()));
    }
    q.boost = boost;
    q.analyzer = analyzer;
    q.name = query_name;
    q.minimum_should_match = minimum_should_match;
    q.flags = flags;
    q.must = must;
    q.lenient = lenient;
    q.analyze_wildcard = analyze_wildcard;
    q.quote_field_suffix = quote_field_suffix;
    q.auto_generate_synonyms_phrase_query = auto_generate;
    q.fuzzy_prefix_length = fuzzy_prefix_length;
    q.fuzzy_max_expansions = fuzzy_max_expansions;
    q.fuzzy_transpositions = fuzzy_transpositions;
    q.kind = kind;
    Ok(q)
}

/// A failure of the parse: the query's own, or a refusal of the parser.
enum Failure {
    Dsl(DslError),
    Refused(Refusal),
}

impl From<DslError> for Failure {
    fn from(e: DslError) -> Self {
        Failure::Dsl(e)
    }
}

impl From<Refusal> for Failure {
    fn from(e: Refusal) -> Self {
        Failure::Refused(e)
    }
}

impl From<TooManyClauses> for Failure {
    fn from(e: TooManyClauses) -> Self {
        Failure::Dsl(too_many_clauses(e))
    }
}

/// IndexSearcher.TooManyClauses, as BooleanQuery.Builder.add throws it.
pub(crate) fn too_many_clauses(e: TooManyClauses) -> DslError {
    err("too_many_clauses", format!("maxClauseCount is set to {}", e.max_clause_count))
}

/// Strings.cleanTruncate: the first `length` UTF-16 units, one fewer
/// where the cut would split a surrogate pair.
pub(crate) fn clean_truncate(s: &str, length: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units + c.len_utf16() > length {
            return &s[..i];
        }
        units += c.len_utf16();
    }
    s
}

impl SimpleQueryString {
    /// doXContent: the builder's object (compact).
    fn to_xcontent(&self) -> String {
        let mut members = vec![format!("{}:{}", string("query"), string(&self.query))];
        if !self.fields.is_empty() {
            let fields: Vec<String> = self.fields.iter().map(|(f, b)| string(&format!("{f}^{}", java_float(*b)))).collect();
            members.push(format!("{}:[{}]", string("fields"), fields.join(",")));
        }
        if let Some(a) = &self.analyzer {
            members.push(format!("{}:{}", string("analyzer"), string(a)));
        }
        if self.flags != ALL_FLAGS {
            members.push(format!("{}:{}", string("flags"), self.flags));
        }
        if self.must {
            members.push(format!("{}:{}", string("default_operator"), string("and")));
        }
        if let Some(l) = self.lenient {
            members.push(format!("{}:{l}", string("lenient")));
        }
        if self.analyze_wildcard {
            members.push(format!("{}:true", string("analyze_wildcard")));
        }
        if let Some(s) = &self.quote_field_suffix {
            members.push(format!("{}:{}", string("quote_field_suffix"), string(s)));
        }
        if let Some(m) = &self.minimum_should_match {
            members.push(format!("{}:{}", string("minimum_should_match"), string(m)));
        }
        if !self.auto_generate_synonyms_phrase_query {
            members.push(format!("{}:false", string("auto_generate_synonyms_phrase_query")));
        }
        if self.fuzzy_prefix_length != 0 {
            members.push(format!("{}:{}", string("fuzzy_prefix_length"), self.fuzzy_prefix_length));
        }
        if self.fuzzy_max_expansions != 50 {
            members.push(format!("{}:{}", string("fuzzy_max_expansions"), self.fuzzy_max_expansions));
        }
        if !self.fuzzy_transpositions {
            members.push(format!("{}:false", string("fuzzy_transpositions")));
        }
        if self.kind != MultiMatchType::MostFields {
            members.push(format!("{}:{}", string("type"), string(self.kind.preferred_name())));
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

    /// checkNegativeBoost's message, of the builder as it is.
    fn boost_message(&self) -> String {
        crate::query_builder_json::boost_message(&format!("{{{}:{}}}", string(NAME), self.to_xcontent()))
    }

    /// The fields given, else the default fields (parseFieldsAndWeights
    /// of index.query.default_field, `*`).
    fn fields_or_default(&self, types: &FieldTypes) -> Vec<(String, f32)> {
        if self.fields.is_empty() {
            types.default_fields()
        } else {
            self.fields.clone()
        }
    }

    /// doToQuery; a pattern among the fields defers it to each shard's
    /// reader.
    fn to_query(&self, types: &FieldTypes) -> Result<Query, DslError> {
        if self.fields_or_default(types).iter().any(|(f, _)| crate::glob::is_simple_match_pattern(f)) {
            let FieldTypes::Mapping(kinds) = types;
            return Ok(Query::Custom(CustomQuery(Arc::new(DeferredSimpleQueryString {
                query: self.clone(),
                kinds: Arc::new((*kinds).clone()),
            }))));
        }
        self.build(types, &|_| true)
    }

    /// doToQuery's failures as SearchExecutionContext.toQuery reports them.
    fn build(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, DslError> {
        self.build_query(types, in_index).map_err(to_query_failure)
    }

    /// doToQuery: the fields resolved, lenient when every field is
    /// searched, the analyzer named, the string parsed, then the minimum
    /// should match.
    fn build_query(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, DslError> {
        let resolved = resolve_mapping_fields(NAME, types, &self.fields_or_default(types), None, in_index)?;
        let all_field = self.fields.is_empty() || self.fields.iter().any(|(f, _)| crate::glob::is_match_all_pattern(f));
        let lenient = self.lenient.unwrap_or(all_field);
        let named = named_analyzer(NAME, &self.analyzer, types)?;
        let parser = MatchQueryParser {
            must: self.must,
            lenient,
            zero_terms_query: ZeroTermsQuery::Null,
            auto_generate_synonyms_phrase_query: self.auto_generate_synonyms_phrase_query,
            ..MatchQueryParser::default()
        };
        let mut factories =
            SqsFactories { q: self, types, named: named.as_deref(), parser, weights: &resolved, in_index, given: 0, last: None };
        let sqp = SimpleQueryParser {
            flags: self.flags,
            default_operator_must: self.must,
            max_clause_count: core_codec_lucene::intervals::max_clause_count(),
            max_nesting: MAX_NESTING,
        };
        let top = match sqp.parse(&self.query, &mut factories) {
            Ok(q) => q,
            Err(Failure::Dsl(e)) => return Err(e),
            Err(Failure::Refused(Refusal::TooDeeplyNested)) => {
                return Err(err(
                    "query_shard_exception",
                    format!("Failed to parse query [{}]: query is too deeply nested", clean_truncate(&self.query, 1024)),
                ));
            }
            Err(Failure::Refused(Refusal::NonAsciiNumerals(n))) => {
                return Err(unsupported(format!(
                    "[{NAME}] a slop or fuzziness [{n}] written with numerals other than ASCII digits is not supported yet"
                )));
            }
        };
        // maybeApplyMinimumShouldMatch: a BooleanQuery only; the parsed
        // query is one when buildQueryTree made it, else when the one
        // query a factory gave is
        let boolean = match &factories.last {
            Some((q, boolean)) if factories.given == 1 && *q == top => *boolean,
            _ => matches!(top, Query::Bool { .. }),
        };
        if boolean {
            crate::queries::apply_minimum_should_match(top, self.minimum_should_match.as_deref())
        } else {
            Ok(top)
        }
    }
}

/// SimpleQueryStringQueryParser: the factories of the parts.
struct SqsFactories<'a> {
    q: &'a SimpleQueryString,
    types: &'a FieldTypes<'a>,
    /// the analyzer the query names
    named: Option<&'a NamedAnalyzer>,
    /// the MultiMatchQueryParser's settings
    parser: MatchQueryParser,
    /// weights: the resolved fields and their boosts
    weights: &'a [(String, f32)],
    in_index: &'a dyn Fn(&str) -> bool,
    /// the queries given, and the last with whether Elasticsearch's is a
    /// BooleanQuery
    given: usize,
    last: Option<(Query, bool)>,
}

/// wrapWithBoost: a query matching nothing as it is.
fn wrap_with_boost(q: Query, boost: f32) -> Query {
    if q == Query::MatchNone || boost == 1.0 {
        q
    } else {
        Query::Boost { query: Box::new(q), boost }
    }
}

/// new PrefixQuery(new Term(field, prefix)): Lucene's own, under its
/// default constant-score rewrite.
fn lucene_prefix_query(field: &str, prefix: &str) -> Query {
    Query::Automaton {
        field: field.to_string(),
        automaton: Arc::new(prefix_automaton(prefix.as_bytes())),
        binary: true,
        text: crate::multi_term::plain_text(format!("{prefix}*")),
    }
}

impl SqsFactories<'_> {
    fn multi_match(&self, parser: MatchQueryParser) -> MultiMatchQueryParser<'_> {
        MultiMatchQueryParser { parser, types: self.types, named: self.named, tie_breaker: None }
    }

    /// The query given, counted.
    fn given(&mut self, q: Option<(Query, bool)>) -> Option<Query> {
        let (q, boolean) = q?;
        self.given += 1;
        self.last = Some((q.clone(), boolean));
        Some(q)
    }

    /// rethrowUnlessLenient: a query matching nothing in place of the
    /// failure, when lenient.
    fn lenient_or(&self, e: DslError) -> Result<Query, DslError> {
        if self.parser.lenient && !is_unserved(&e) {
            Ok(Query::MatchNone)
        } else {
            Err(e)
        }
    }

    /// A field of a type this node does not serve, which searches text.
    fn refuse_unserved(&self, field: &str, what: &str) -> Result<(), DslError> {
        if self.types.kind(field) == FieldKind::Unsupported
            && !no_text_search(field, self.types)
            && !crate::match_builders::is_unindexed_text(field, self.types)
        {
            return Err(unsupported(format!("[{NAME}] {what} queries over field [{field}] of this type are not supported yet")));
        }
        Ok(())
    }

    /// getAnalyzer: the query's analyzer, else the field's search analyzer.
    fn analyzer(&self, field: &str) -> Result<SearchAnalyzer, DslError> {
        if self.named.is_some() {
            return Ok(SearchAnalyzer::Query);
        }
        search_analyzer(field, self.types, &|| format!("[{NAME}] queries over field [{field}] of this type are not supported yet"))
    }

    /// Analyzer.normalize of the text, as getAnalyzer gives it.
    fn normalize(&self, field: &str, text: &str) -> Result<String, DslError> {
        Ok(match self.analyzer(field)? {
            SearchAnalyzer::Named(a) => a.normalize(text),
            SearchAnalyzer::Query => self.named.expect("the query's analyzer").normalize(text),
            // the keyword analyzer and the analyzer of no text normalize
            // nothing
            SearchAnalyzer::Keyword | SearchAnalyzer::Forbidden => text.to_string(),
        })
    }

    /// Analyzer.tokenStream of the text, as getAnalyzer gives it.
    fn analyze(&self, field: &str, text: &str) -> Result<Analyzed, DslError> {
        Ok(match self.analyzer(field)? {
            SearchAnalyzer::Named(a) => a.analyze(text),
            SearchAnalyzer::Query => self.named.expect("the query's analyzer").analyze(text),
            SearchAnalyzer::Keyword => keyword_analyzed(text),
            // createComponents throws
            SearchAnalyzer::Forbidden => return Err(err("unsupported_operation_exception", "null")),
        })
    }

    /// newPossiblyAnalyzedQuery: the text analyzed into positions (each
    /// token normalized); one token a prefix query, more a BooleanQuery
    /// (the default operator) of a term or synonym query per position and
    /// prefix queries at the last; none without tokens.
    fn possibly_analyzed_query(&self, field: &str, text: &str) -> Result<Option<Query>, DslError> {
        let analyzed = self.analyze(field, text)?;
        let mut tlist: Vec<Vec<String>> = Vec::new();
        let mut current: Vec<String> = Vec::new();
        for t in &analyzed.tokens {
            if !current.is_empty() && t.position_increment > 0 {
                tlist.push(std::mem::take(&mut current));
            }
            current.push(self.normalize(field, &t.term)?);
        }
        if !current.is_empty() {
            tlist.push(current);
        }
        if tlist.is_empty() {
            return Ok(None);
        }
        if tlist.len() == 1 && tlist[0].len() == 1 {
            return Ok(Some(lucene_prefix_query(field, &tlist[0][0])));
        }
        let max = core_codec_lucene::intervals::max_clause_count();
        let add = |clauses: &mut Vec<Query>, q: Query| -> Result<(), DslError> {
            if clauses.len() >= max {
                return Err(too_many_clauses(TooManyClauses { max_clause_count: max }));
            }
            clauses.push(q);
            Ok(())
        };
        let mut clauses = Vec::new();
        for (pos, plist) in tlist.iter().enumerate() {
            let last = pos == tlist.len() - 1;
            let q = if plist.len() == 1 {
                if last {
                    lucene_prefix_query(field, &plist[0])
                } else {
                    // newTermQuery: the field type's term query
                    MappedType::new(field, self.types).term_query(&plist[0])?
                }
            } else if !last {
                Query::synonym(field, plist.iter().map(|t| t.as_bytes().to_vec()).collect())
            } else {
                let mut inner = Vec::new();
                for token in plist {
                    add(&mut inner, lucene_prefix_query(field, token))?;
                }
                Query::Bool { must: vec![], should: inner, must_not: vec![], filter: vec![], minimum_should_match: 0 }
            };
            add(&mut clauses, q)?;
        }
        Ok(Some(if self.q.must {
            Query::Bool { must: clauses, should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 }
        } else {
            Query::Bool { must: vec![], should: clauses, must_not: vec![], filter: vec![], minimum_should_match: 0 }
        }))
    }

    /// The disjunction of the fields' queries (tie breaker 1): one as
    /// itself.
    fn disjunction(mut disjuncts: Vec<Query>) -> Result<(Query, bool), DslError> {
        if disjuncts.len() == 1 {
            let q = disjuncts.pop().expect("one");
            let boolean = matches!(q, Query::Bool { .. });
            return Ok((q, boolean));
        }
        Ok((Query::dis_max(disjuncts, 1.0).map_err(illegal)?, false))
    }
}

impl Factories for SqsFactories<'_> {
    type Error = Failure;

    /// newDefaultQuery: the multi_match query of the query's type.
    fn new_default_query(&mut self, text: &str) -> Result<Option<Query>, Failure> {
        let mm = self.multi_match(self.parser);
        let r = mm.parse_grouped(self.q.kind, self.weights, &Value::String(text.to_string()), None)?;
        let r = r.map(|(q, dis_max)| {
            let boolean = !dis_max && matches!(q, Query::Bool { .. });
            (q, boolean)
        });
        Ok(self.given(r))
    }

    /// newFuzzyQuery: each field's fuzzy query of the normalized text.
    fn new_fuzzy_query(&mut self, text: &str, fuzziness: i32) -> Result<Option<Query>, Failure> {
        let mut disjuncts = Vec::new();
        for (field, boost) in self.weights {
            if self.types.kind(field) == FieldKind::Unmapped {
                disjuncts.push(Query::MatchNone);
                continue;
            }
            let r = self.refuse_unserved(field, "fuzzy").and_then(|_| {
                let term = self.normalize(field, text)?;
                let fuzzy = FuzzyOptions {
                    fuzziness: Fuzziness::Edits(fuzziness),
                    prefix_length: self.q.fuzzy_prefix_length,
                    max_expansions: self.q.fuzzy_max_expansions,
                    transpositions: self.q.fuzzy_transpositions,
                    rewrite: None,
                };
                MappedType::new(field, self.types).fuzzy_query(&term, &fuzzy)
            });
            disjuncts.push(match r {
                Ok(q) => wrap_with_boost(q, *boost),
                Err(e) => self.lenient_or(e)?,
            });
        }
        let r = Self::disjunction(disjuncts)?;
        Ok(self.given(Some(r)))
    }

    /// newPhraseQuery: the phrase multi_match query with the slop, over
    /// each field's `quote_field_suffix` variant where it is mapped.
    fn new_phrase_query(&mut self, text: &str, slop: i32) -> Result<Option<Query>, Failure> {
        let weights = match &self.q.quote_field_suffix {
            Some(s) => resolve_mapping_fields(NAME, self.types, self.weights, Some(s), self.in_index)?,
            None => self.weights.to_vec(),
        };
        let mm = self.multi_match(MatchQueryParser { phrase_slop: slop, ..self.parser });
        let r = mm.parse_grouped(MultiMatchType::Phrase, &weights, &Value::String(text.to_string()), None)?;
        let r = r.map(|(q, dis_max)| {
            let boolean = !dis_max && matches!(q, Query::Bool { .. });
            (q, boolean)
        });
        Ok(self.given(r))
    }

    /// newPrefixQuery: each field's prefix query of the normalized text,
    /// or of the analyzed text; none when no field gives one.
    fn new_prefix_query(&mut self, text: &str) -> Result<Option<Query>, Failure> {
        let mut disjuncts = Vec::new();
        for (field, boost) in self.weights {
            if self.types.kind(field) == FieldKind::Unmapped {
                disjuncts.push(Query::MatchNone);
                continue;
            }
            let r = self.refuse_unserved(field, "prefix").and_then(|_| {
                if self.q.analyze_wildcard {
                    self.possibly_analyzed_query(field, text)
                } else {
                    let term = self.normalize(field, text)?;
                    MappedType::new(field, self.types).prefix_query(&term).map(Some)
                }
            });
            match r {
                Ok(Some(q)) => disjuncts.push(wrap_with_boost(q, *boost)),
                Ok(None) => {}
                Err(e) => disjuncts.push(self.lenient_or(e)?),
            }
        }
        if disjuncts.is_empty() {
            return Ok(None);
        }
        let r = Self::disjunction(disjuncts)?;
        Ok(self.given(Some(r)))
    }
}

/// A simple_query_string query whose fields hold a pattern, built against
/// each shard's reader: the pattern reaches the fields its segments hold.
#[derive(Debug)]
struct DeferredSimpleQueryString {
    query: SimpleQueryString,
    /// the field types of the index (the shard's mapping)
    kinds: Arc<FieldMap>,
}

/// Whether a custom query is this builder's doToQuery, deferred to the
/// shard's reader.
pub(crate) fn is_deferred(q: &dyn ReaderRewrite) -> bool {
    q.as_any().is::<DeferredSimpleQueryString>()
}

impl ReaderRewrite for DeferredSimpleQueryString {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        // SearchExecutionContext.fieldExistsInIndex: the field infos of
        // every leaf
        let in_index: HashSet<&str> =
            reader.leaves.iter().flat_map(|l| l.seg.fields.iter().map(|f| f.name.as_str())).collect();
        let types = FieldTypes::Mapping(&self.kinds);
        self.query.build(&types, &|f| self.kinds.all_fields_exist || in_index.contains(f)).map_err(|e| -> BoxErr { Box::new(e) })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other
            .as_any()
            .downcast_ref::<DeferredSimpleQueryString>()
            .is_some_and(|o| o.query == self.query && o.kinds == self.kinds)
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

/// The simple_query_string query: the query (boosted) and its name.
pub(crate) fn simple_query_string_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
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

    fn reason(r: Result<SimpleQueryString, DslError>) -> String {
        let e = r.expect_err("a failure");
        format!("{}: {}", e.kind, e.reason)
    }

    #[test]
    fn bodies_parse_as_from_x_content_reads_them() {
        let q = parse(&json!({"query": "a", "flags": "and|Prefix||OR", "default_operator": "AND", "type": "phrase"})).unwrap();
        assert_eq!(q.flags, AND_OPERATOR | PREFIX_OPERATOR | OR_OPERATOR);
        assert!(q.must);
        assert_eq!(q.kind, MultiMatchType::Phrase);
        assert_eq!(parse(&json!({"query": "a", "flags": "AND|NONE|OR"})).unwrap().flags, 0);
        assert_eq!(parse(&json!({"query": "a", "flags": "AND|ALL|bogus"})).unwrap().flags, -1);
        assert_eq!(parse(&json!({"query": "a", "flags": ""})).unwrap().flags, -1);
        assert_eq!(parse(&json!({"query": "a", "flags": -7})).unwrap().flags, -1);
        assert_eq!(parse(&json!({"query": "a", "flags": 5})).unwrap().flags, 5);
        assert_eq!(reason(parse(&json!({"query": "a", "flags": "AND| OR"}))), "illegal_argument_exception: Unknown simple_query_string flag [ OR]");
        assert_eq!(reason(parse(&json!({"query": "a", "flags": true}))), "illegal_argument_exception: Unknown simple_query_string flag [true]");
        assert_eq!(reason(parse(&json!({"query": "a", "fields": "t"}))), "parsing_exception: [simple_query_string] unsupported field [fields]");
        assert_eq!(reason(parse(&json!({"query": "a", "foo": [1]}))), "parsing_exception: [simple_query_string] query does not support [foo]");
        assert_eq!(reason(parse(&json!({"query": null}))), "parsing_exception: [simple_query_string] unknown token [VALUE_NULL] after [query]");
        assert_eq!(reason(parse(&json!({"fields": ["a"]}))), "parsing_exception: [simple_query_string] query text missing");
        assert_eq!(reason(parse(&json!({"query": "a", "fields": [null]}))), "illegal_argument_exception: Expected text but found VALUE_NULL");
        // XContentParser's int, float and boolean accessors
        assert_eq!(reason(parse(&json!({"query": "a", "fuzzy_max_expansions": "x"}))), "number_format_exception: For input string: \"x\"");
        assert_eq!(parse(&json!({"query": "a", "fuzzy_max_expansions": "2.9"})).unwrap().fuzzy_max_expansions, 2);
        assert_eq!(parse(&json!({"query": "a", "flags": 1.9})).unwrap().flags, 1);
        assert_eq!(
            reason(parse(&json!({"query": "a", "flags": 3000000000u64}))),
            "x_content_parse_exception: Numeric value (3000000000) out of range of int (-2147483648 - 2147483647)"
        );
        assert_eq!(
            reason(parse(&json!({"query": "a", "fuzzy_prefix_length": true}))),
            "x_content_parse_exception: Current token (VALUE_TRUE) not numeric, can not use numeric value accessors"
        );
        assert_eq!(
            reason(parse(&json!({"query": "a", "boost": false}))),
            "x_content_parse_exception: Current token (VALUE_FALSE) not numeric, can not use numeric value accessors"
        );
        assert_eq!(reason(parse(&json!({"query": "a", "lenient": 1}))), "x_content_parse_exception: Current token (VALUE_NUMBER_INT) not of boolean type");
        assert_eq!(reason(parse(&json!({"query": "a", "lenient": 1.5}))), "x_content_parse_exception: Current token (VALUE_NUMBER_FLOAT) not of boolean type");
        assert_eq!(parse(&json!({"query": "a", "lenient": " "})).unwrap().lenient, Some(false));
        // the fields: parseFieldsAndWeights (whose duplicate check looks
        // up the whole text), then the builder's copy
        assert_eq!(reason(parse(&json!({"query": "a", "fields": ["b^2^5"]}))), "number_format_exception: For input string: \"2^5\"");
        let q = parse(&json!({"query": "a", "fields": ["b^2", "a", "a^3", "b"]})).unwrap();
        let mut fields = q.fields.clone();
        fields.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(fields, [("a".to_string(), 3.0), ("b".to_string(), 2.0)]);
    }

    #[test]
    fn negative_boosts_print_the_builder_as_it_is() {
        let m = reason(parse(&json!({"fields": ["a^-1"], "query": "x", "analyzer": "s"})));
        assert!(m.contains("negative [boost] are not allowed in [{\n  \"simple_query_string\" : {\n    \"query\" : \"x\"\n  }\n}]"), "{m}");
        let m = reason(parse(&json!({"boost": -0.0, "query": "x", "fields": ["a^2"], "analyzer": "s"})));
        assert!(m.contains("\"query\" : \"x\",\n    \"fields\" : [\n      \"a^2.0\"\n    ]\n  }\n}]"), "{m}");
        assert!(parse(&json!({"query": "x", "boost": "NaN"})).is_ok());
    }

    #[test]
    fn prints_as_do_x_content() {
        let q = parse(&json!({"query": "x", "flags": "AND", "default_operator": "and", "lenient": false,
            "analyze_wildcard": true, "quote_field_suffix": ".q", "minimum_should_match": "2",
            "auto_generate_synonyms_phrase_query": false, "fuzzy_prefix_length": 1, "fuzzy_max_expansions": 7,
            "fuzzy_transpositions": false, "type": "best_fields", "boost": 2, "_name": "n", "analyzer": "s"}))
        .unwrap();
        assert_eq!(
            q.to_xcontent(),
            r#"{"query":"x","analyzer":"s","flags":1,"default_operator":"and","lenient":false,"analyze_wildcard":true,"quote_field_suffix":".q","minimum_should_match":"2","auto_generate_synonyms_phrase_query":false,"fuzzy_prefix_length":1,"fuzzy_max_expansions":7,"fuzzy_transpositions":false,"type":"best_fields","boost":2.0,"_name":"n"}"#
        );
    }

    #[test]
    fn truncation_keeps_surrogate_pairs_whole() {
        assert_eq!(clean_truncate("abc", 2), "ab");
        assert_eq!(clean_truncate("abc", 3), "abc");
        assert_eq!(clean_truncate("a\u{1F600}b", 2), "a");
        assert_eq!(clean_truncate("a\u{1F600}b", 3), "a\u{1F600}");
    }
}
