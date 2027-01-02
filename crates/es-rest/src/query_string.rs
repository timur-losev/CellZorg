// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/QueryStringQueryBuilder.java
//   server/src/main/java/org/elasticsearch/index/search/QueryStringQueryParser.java
//   server/src/main/java/org/elasticsearch/index/search/QueryParserHelper.java
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//     (fixNegativeQueryIfNeeded, newUnmappedFieldQuery, newLenientFieldQuery)
//   server/src/main/java/org/elasticsearch/index/query/AbstractQueryBuilder.java
//     (addValidationError)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java
//     (fieldExistsInIndex, which no searcher answers with false)
//
// The query_string query: a query string in Lucene's classic syntax
// (core_codec_lucene::classic_query_parser: fields, boolean operators and
// modifiers, groups, phrases with a slop, prefixes, wildcards, regular
// expressions, fuzzy terms, ranges, boosts), whose parts become queries as
// Elasticsearch's parser makes them:
//
// - a term or a run of terms: a multi_match query of the query's type
//   (best_fields by default) over the fields; `field:>5`, `field:<=5`
//   and the like are one-sided ranges; `_exists_:field` is an exists
//   query;
// - a phrase: a phrase multi_match over the fields, or over each field's
//   `quote_field_suffix` variant where that is mapped;
// - a range, a fuzzy term, a prefix, a wildcard or a regular expression:
//   each field's query of that kind (its text normalized by the field's
//   search analyzer, or the query's analyzer), the fields' queries in a
//   disjunction with the tie breaker.
//
// The fields of a part are its own field (a name or a pattern), else the
// query's: `fields`, `default_field`, or every field (`*`). A field that
// cannot take a part fails the query, unless lenient: then that part
// matches nothing there. Lenient is the default when every field is
// searched, else index.query_string.lenient.
//
// Elasticsearch post-processes the parsed query when it is a
// BooleanQuery (a query of only prohibited clauses gets a match_all
// filter; minimum_should_match applies). A disjunction over several fields
// is a DisjunctionMaxQuery there, which this port may hold as the
// BooleanQuery it rewrites to (a tie breaker of 1), so whether a query is
// a BooleanQuery is followed apart (`Built`).
//
// Lucene's ParseException becomes a QueryShardException ("Failed to parse
// query [...]") caused by it. Its messages end their lines with the JVM's
// line separator: "\n" on Linux, which this port writes; a node on Windows
// writes "\r\n" (DIVERGENCES D-0048). The parse recurses per parenthesis;
// Elasticsearch catches the stack overflow of a query nested too deep,
// here a fixed limit (DIVERGENCES D-0046).
//
// The fields a pattern reaches depend on the shard's segments
// (mayExistInIndex): the query is built against each shard's reader.
//
// Not ported: index.query.default_field (refused at index creation, so
// always `*`); the node settings indices.query.query_string.* (their
// defaults: leading wildcards allowed, wildcards not analyzed); a
// `time_zone` that does not parse (ZoneId.of's DateTimeException, a server
// error there) and `enable_position_increments` set to false, refused as
// unsupported.

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use core_codec_lucene::automaton as ops;
use core_codec_lucene::classic_query_parser::{
    self as classic, ClassicFactories, ClassicQueryParser, Clause, Occur, ParseCause, ParseFailure, Thrown,
};
use core_codec_lucene::multi_term::TooManyClauses;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::regexp;
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite, RewriteMethod};
use es_data::analysis::{NamedAnalyzer, Resolved};
use es_data::java_time::TimeZone;
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{
    boost_value, err, exists_query, name_text, operator_from_string, to_query_failure, unsupported, DslError, FieldKind,
    FieldMap, FieldTypes,
};
use crate::fuzziness::Fuzziness;
use crate::json::{java_float, string};
use crate::match_builders::{illegal, named_analyzer, no_text_search, parsing, text, token_name, MappedType};
use crate::match_query::{is_unserved, keyword_analyzed, FuzzyOptions, MatchField, MatchQueryParser, ZeroTermsQuery};
use crate::multi_match::{
    check_for_too_many_fields, parse_fields_and_weights, resolve_mapping_fields, resolve_one_mapping_field, search_analyzer,
    MultiMatchQueryParser, MultiMatchType, SearchAnalyzer,
};
use crate::multi_term::{automaton_error, automaton_query, collapse_consecutive_quantifiers, rewrite_method, text_or_null, Lookup};
use crate::simple_query_string::{bool_param, clean_truncate, int_param, is_negative, item_text, not_numeric, MAX_NESTING};

const NAME: &str = "query_string";

/// QueryStringQueryParser.EXISTS_FIELD
const EXISTS_FIELD: &str = "_exists_";

/// QueryStringQueryBuilder.MAX_QUERY_LENGTH_IN_ERROR
const MAX_QUERY_LENGTH_IN_ERROR: usize = 1024;

/// DEFAULT_MAX_DETERMINED_STATES (Operations.DEFAULT_DETERMINIZE_WORK_LIMIT)
const DEFAULT_MAX_DETERMINIZED_STATES: i32 = 10_000;

/// QueryStringQueryBuilder: what it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QueryString {
    query: String,
    default_field: Option<String>,
    /// fieldsAndWeights, a TreeMap: by name
    fields: Vec<(String, f32)>,
    /// the default operator is AND
    must: bool,
    analyzer: Option<String>,
    quote_analyzer: Option<String>,
    quote_field_suffix: Option<String>,
    allow_leading_wildcard: Option<bool>,
    analyze_wildcard: Option<bool>,
    enable_position_increments: bool,
    fuzziness: Fuzziness,
    /// the fuzziness is DEFAULT_FUZZINESS itself (the AUTO instance: not
    /// given, or given as `auto`), which doXContent leaves out
    default_fuzziness: bool,
    fuzzy_prefix_length: i32,
    fuzzy_max_expansions: i32,
    fuzzy_rewrite: Option<String>,
    phrase_slop: i32,
    rewrite: Option<String>,
    kind: MultiMatchType,
    tie_breaker: Option<f32>,
    minimum_should_match: Option<String>,
    lenient: Option<bool>,
    /// ZoneId.of: its id and offset in seconds
    time_zone: Option<(String, TimeZone)>,
    escape: bool,
    max_determinized_states: i32,
    auto_generate_synonyms_phrase_query: bool,
    fuzzy_transpositions: bool,
    boost: f32,
    name: Option<String>,
}

impl QueryString {
    /// new QueryStringQueryBuilder(queryString): the defaults.
    fn new(query: String) -> QueryString {
        QueryString {
            query,
            default_field: None,
            fields: Vec::new(),
            must: false,
            analyzer: None,
            quote_analyzer: None,
            quote_field_suffix: None,
            allow_leading_wildcard: None,
            analyze_wildcard: None,
            enable_position_increments: true,
            fuzziness: Fuzziness::AUTO,
            default_fuzziness: true,
            fuzzy_prefix_length: 0,
            fuzzy_max_expansions: 50,
            fuzzy_rewrite: None,
            phrase_slop: 0,
            rewrite: None,
            kind: MultiMatchType::BestFields,
            tie_breaker: None,
            minimum_should_match: None,
            lenient: None,
            time_zone: None,
            escape: false,
            max_determinized_states: DEFAULT_MAX_DETERMINIZED_STATES,
            auto_generate_synonyms_phrase_query: true,
            fuzzy_transpositions: true,
            boost: 1.0,
            name: None,
        }
    }
}

/// String.compareTo: by UTF-16 units (a TreeMap's order of its keys).
fn java_string_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// QueryStringQueryBuilder.fromXContent, then the builder's setters in
/// the order it calls them.
fn parse(body: &Value) -> Result<QueryString, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut query = None;
    let mut default_field = None;
    let mut analyzer = None;
    let mut quote_analyzer = None;
    let mut query_name = None;
    let mut boost = 1.0f32;
    let mut max_determinized_states = DEFAULT_MAX_DETERMINIZED_STATES;
    let mut enable_position_increments = true;
    let mut escape = false;
    let mut fuzzy_prefix_length = 0;
    let mut fuzzy_max_expansions = 50;
    let mut phrase_slop = 0;
    let mut kind = MultiMatchType::BestFields;
    let mut tie_breaker = None;
    let mut analyze_wildcard = None;
    let mut allow_leading_wildcard = None;
    let mut minimum_should_match = None;
    let mut quote_field_suffix = None;
    let mut lenient = None;
    let mut must = false;
    let mut time_zone = None;
    let mut fuzziness = (Fuzziness::AUTO, true);
    let mut fuzzy_rewrite = None;
    let mut rewrite = None;
    let mut fields = None;
    let mut auto_generate = true;
    let mut fuzzy_transpositions = true;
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
                "default_field" => default_field = Some(text(NAME, k, v)?),
                "default_operator" => must = operator_from_string(v)? == "and",
                "analyzer" => analyzer = Some(text(NAME, k, v)?),
                "quote_analyzer" => quote_analyzer = Some(text(NAME, k, v)?),
                "allow_leading_wildcard" => allow_leading_wildcard = Some(bool_param(NAME, k, v)?),
                "max_determinized_states" => max_determinized_states = int_param(NAME, v)?,
                "enable_position_increments" => enable_position_increments = bool_param(NAME, k, v)?,
                "escape" => escape = bool_param(NAME, k, v)?,
                "fuzzy_prefix_length" => fuzzy_prefix_length = int_param(NAME, v)?,
                "fuzzy_max_expansions" => fuzzy_max_expansions = int_param(NAME, v)?,
                "fuzzy_rewrite" => fuzzy_rewrite = text_or_null(NAME, k, v)?,
                "phrase_slop" => phrase_slop = int_param(NAME, v)?,
                // Fuzziness.parse: fromString gives the AUTO instance for
                // `auto` in any case
                "fuzziness" => {
                    let default = matches!(v, Value::String(s) if s.to_uppercase() == "AUTO");
                    fuzziness = (Fuzziness::parse(NAME, v)?, default);
                }
                // XContentParser.floatValue
                "boost" if v.is_boolean() => return Err(not_numeric(v)),
                "boost" => boost = boost_value(NAME, v)?,
                "type" => kind = MultiMatchType::parse(&text(NAME, k, v)?)?,
                "tie_breaker" if v.is_boolean() => return Err(not_numeric(v)),
                "tie_breaker" => tie_breaker = Some(boost_value(NAME, v)?),
                "analyze_wildcard" => analyze_wildcard = Some(bool_param(NAME, k, v)?),
                "rewrite" => rewrite = text_or_null(NAME, k, v)?,
                "minimum_should_match" => minimum_should_match = text_or_null(NAME, k, v)?,
                "quote_field_suffix" => quote_field_suffix = text_or_null(NAME, k, v)?,
                "lenient" => lenient = Some(bool_param(NAME, k, v)?),
                "time_zone" => time_zone = Some(text(NAME, k, v)?),
                "_name" => query_name = Some(name_text(NAME, v)?),
                "auto_generate_synonyms_phrase_query" => auto_generate = bool_param(NAME, k, v)?,
                "fuzzy_transpositions" => fuzzy_transpositions = bool_param(NAME, k, v)?,
                _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
            },
        }
    }
    let query = query.ok_or_else(|| parsing(format!("[{NAME}] must be provided with a [query]")))?;
    let mut q = QueryString::new(query);
    if let Some(mut map) = fields {
        // fields(map): every boost checked before any is put, the builder
        // holding its text alone; then putAll into the TreeMap
        if map.iter().any(|(_, b)| is_negative(*b)) {
            return Err(illegal(q.boost_message()));
        }
        map.sort_by(|a, b| java_string_order(&a.0, &b.0));
        q.fields = map;
    }
    q.default_field = default_field;
    q.must = must;
    q.analyzer = analyzer;
    q.quote_analyzer = quote_analyzer;
    q.allow_leading_wildcard = allow_leading_wildcard;
    q.max_determinized_states = max_determinized_states;
    q.enable_position_increments = enable_position_increments;
    q.escape = escape;
    q.fuzzy_prefix_length = fuzzy_prefix_length;
    q.fuzzy_max_expansions = fuzzy_max_expansions;
    q.fuzzy_rewrite = fuzzy_rewrite;
    q.phrase_slop = phrase_slop;
    (q.fuzziness, q.default_fuzziness) = fuzziness;
    q.kind = kind;
    q.tie_breaker = tie_breaker;
    q.analyze_wildcard = analyze_wildcard;
    q.rewrite = rewrite;
    q.minimum_should_match = minimum_should_match;
    q.quote_field_suffix = quote_field_suffix;
    q.lenient = lenient;
    // timeZone(String): ZoneId.of, whose DateTimeException fails the
    // request as a server error, which this port does not model
    if let Some(tz) = time_zone {
        match es_data::java_time::zone_id_of(&tz) {
            Ok(Some(zone)) => q.time_zone = Some((zone.id(), TimeZone::Fixed(zone.offset))),
            Ok(None) => return Err(unsupported(format!("[{NAME}] the invalid [time_zone] [{tz}] is not supported yet"))),
            Err(_) => match TimeZone::of(&tz) {
                Some(zone) => q.time_zone = Some((tz.clone(), zone)),
                None => return Err(unsupported(format!("[{NAME}] the invalid [time_zone] [{tz}] is not supported yet"))),
            },
        }
    }
    if is_negative(boost) {
        return Err(illegal(q.boost_message()));
    }
    q.boost = boost;
    q.name = query_name;
    q.auto_generate_synonyms_phrase_query = auto_generate;
    q.fuzzy_transpositions = fuzzy_transpositions;
    Ok(q)
}

/// Java's String.trim().isEmpty(): every character at most U+0020.
fn is_java_blank(s: &str) -> bool {
    s.chars().all(|c| c <= ' ')
}

/// A failure of doToQuery: a DslError, or the QueryShardException of a
/// ParseException. The latter's causes are Lucene's exceptions, plain Java
/// ones the response's root cause does not reach into, though Lucene's
/// ParseException prints the name of ElasticsearchParseException.
#[derive(Debug)]
enum BuildFailure {
    Dsl(DslError),
    Parse(EsException),
}

impl From<DslError> for BuildFailure {
    fn from(e: DslError) -> Self {
        BuildFailure::Dsl(e)
    }
}

/// The QueryShardException of a ParseException: "Failed to parse query
/// [...]" over the query as given (cleanTruncate), caused by the parse
/// exception and its own cause; a message longer than twice the limit
/// (truncateParseException) is cut to the query and the cause's message,
/// each truncated, without the cause.
fn parse_failure(original: &str, rewritten: &str, message: String, cause: ParseCause) -> EsException {
    let reason = format!("Failed to parse query [{}]", clean_truncate(original, MAX_QUERY_LENGTH_IN_ERROR));
    let parse_exception = if message.encode_utf16().count() <= 2 * MAX_QUERY_LENGTH_IN_ERROR {
        let kind = match cause {
            ParseCause::Parse(_) => "parse_exception",
            ParseCause::Lexical(_) => "token_mgr_error",
            ParseCause::TooManyClauses(_) => "too_many_clauses",
        };
        EsException::java("parse_exception", message).with_cause(EsException::java(kind, cause.message()))
    } else {
        let detail = cause.message();
        EsException::java(
            "parse_exception",
            format!(
                "Cannot parse '{}': {}",
                clean_truncate(rewritten, MAX_QUERY_LENGTH_IN_ERROR),
                clean_truncate(&detail, MAX_QUERY_LENGTH_IN_ERROR)
            ),
        )
    };
    EsException::new("query_shard_exception", reason, 400).with_cause(parse_exception)
}

/// Queries.fixNegativeQueryIfNeeded: a BooleanQuery of prohibited clauses
/// only gets a match_all filter.
fn fix_negative_query_if_needed(q: Query) -> Query {
    match q {
        Query::Bool { must, should, must_not, filter, .. }
            if must.is_empty() && should.is_empty() && filter.is_empty() && !must_not.is_empty() =>
        {
            Query::Bool { must, should, must_not, filter: vec![Query::MatchAll], minimum_should_match: 0 }
        }
        q => q,
    }
}

impl QueryString {
    /// doXContent: the builder's object (compact).
    fn to_xcontent(&self) -> String {
        let mut members = vec![format!("{}:{}", string("query"), string(&self.query))];
        let mut member = |k: &str, v: String| members.push(format!("{}:{v}", string(k)));
        if let Some(d) = &self.default_field {
            member("default_field", string(d));
        }
        let fields: Vec<String> = self.fields.iter().map(|(f, b)| string(&format!("{f}^{}", java_float(*b)))).collect();
        member("fields", format!("[{}]", fields.join(",")));
        if self.kind != MultiMatchType::BestFields {
            member("type", string(self.kind.preferred_name()));
        }
        if let Some(t) = self.tie_breaker {
            member("tie_breaker", java_float(t));
        }
        if self.must {
            member("default_operator", string("and"));
        }
        if let Some(a) = &self.analyzer {
            member("analyzer", string(a));
        }
        if let Some(a) = &self.quote_analyzer {
            member("quote_analyzer", string(a));
        }
        if self.max_determinized_states != DEFAULT_MAX_DETERMINIZED_STATES {
            member("max_determinized_states", self.max_determinized_states.to_string());
        }
        if let Some(b) = self.allow_leading_wildcard {
            member("allow_leading_wildcard", b.to_string());
        }
        if !self.enable_position_increments {
            member("enable_position_increments", "false".into());
        }
        if !self.default_fuzziness {
            member("fuzziness", string(&self.fuzziness.as_string()));
        }
        if self.fuzzy_prefix_length != 0 {
            member("fuzzy_prefix_length", self.fuzzy_prefix_length.to_string());
        }
        if self.fuzzy_max_expansions != 50 {
            member("fuzzy_max_expansions", self.fuzzy_max_expansions.to_string());
        }
        if let Some(r) = &self.fuzzy_rewrite {
            member("fuzzy_rewrite", string(r));
        }
        if self.phrase_slop != 0 {
            member("phrase_slop", self.phrase_slop.to_string());
        }
        if let Some(b) = self.analyze_wildcard {
            member("analyze_wildcard", b.to_string());
        }
        if let Some(r) = &self.rewrite {
            member("rewrite", string(r));
        }
        if let Some(m) = &self.minimum_should_match {
            member("minimum_should_match", string(m));
        }
        if let Some(s) = &self.quote_field_suffix {
            member("quote_field_suffix", string(s));
        }
        if let Some(l) = self.lenient {
            member("lenient", l.to_string());
        }
        if let Some((id, _)) = &self.time_zone {
            member("time_zone", string(id));
        }
        if self.escape {
            member("escape", "true".into());
        }
        if !self.auto_generate_synonyms_phrase_query {
            member("auto_generate_synonyms_phrase_query", "false".into());
        }
        if !self.fuzzy_transpositions {
            member("fuzzy_transpositions", "false".into());
        }
        // boostAndQueryNameToXContent
        if self.boost != 1.0 {
            member("boost", java_float(self.boost));
        }
        if let Some(n) = &self.name {
            member("_name", string(n));
        }
        format!("{{{}}}", members.join(","))
    }

    /// checkNegativeBoost's message, of the builder as it is.
    fn boost_message(&self) -> String {
        crate::query_builder_json::boost_message(&format!("{{{}:{}}}", string(NAME), self.to_xcontent()))
    }

    /// doToQuery, against each shard's reader.
    fn to_query(&self, types: &FieldTypes) -> Query {
        let FieldTypes::Mapping(kinds) = types;
        Query::Custom(CustomQuery(Arc::new(DeferredQueryString { query: self.clone(), kinds: Arc::new((*kinds).clone()) })))
    }

    /// doToQuery's failures as SearchExecutionContext.toQuery reports them.
    fn build(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, BuildFailure> {
        self.build_query(types, in_index).map_err(|f| match f {
            BuildFailure::Dsl(e) => BuildFailure::Dsl(to_query_failure(e)),
            parse => parse,
        })
    }

    /// doToQuery: the parser set up, the string parsed, then the parsed
    /// query's BoostQuery wrappers taken off for the negative fix and the
    /// minimum should match, and put back.
    fn build_query(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, BuildFailure> {
        let query_text = if self.escape { classic::escape(&self.query) } else { self.query.clone() };
        if !self.fields.is_empty() && self.default_field.is_some() {
            // addValidationError's QueryValidationException, an
            // IllegalArgumentException toQuery wraps
            return Err(DslError {
                to_query_cause: Some("query_validation_exception"),
                ..crate::multi_term::failed("Validation Failed: 1: [query_string] cannot use [fields] parameter in conjunction with [default_field];")
            }.into());
        }
        let is_lenient = self.lenient.unwrap_or(types.limits().query_string_lenient);
        let all_fields = |in_index: &dyn Fn(&str) -> bool| resolve_one_mapping_field(NAME, types, "*", 1.0, false, false, None, in_index);
        let (field, weights, lenient) = match &self.default_field {
            Some(d) if crate::glob::is_match_all_pattern(d) => (Some("*"), all_fields(in_index), self.lenient.unwrap_or(true)),
            Some(d) => (Some(d.as_str()), Ok(Vec::new()), is_lenient),
            None if !self.fields.is_empty() => {
                let resolved = resolve_mapping_fields(NAME, types, &self.fields, None, in_index);
                let all = self.fields.iter().any(|(f, _)| crate::glob::is_match_all_pattern(f));
                (None, resolved, if all { self.lenient.unwrap_or(true) } else { is_lenient })
            }
            // context.defaultFields(): index.query.default_field, `*`;
            // in a strictly columnar index the fields it expands to,
            // lenient as the wildcard is (hasAllFieldsWildcardDefaultField)
            None => match types.default_fields() {
                d if d.len() == 1 && d[0].0 == "*" => (Some("*"), all_fields(in_index), self.lenient.unwrap_or(true)),
                d => (None, resolve_mapping_fields(NAME, types, &d, None, in_index), self.lenient.unwrap_or(true)),
            },
        };
        let force_analyzer = named_analyzer(NAME, &self.analyzer, types)?;
        let force_quote_analyzer = match &self.quote_analyzer {
            None => None,
            Some(name) => match types.analyzers().get(name) {
                Resolved::Found(a) => Some(a),
                Resolved::Missing => {
                    return Err(err("query_shard_exception", format!("[{NAME}] quote_analyzer [{name}] not found")).into());
                }
                Resolved::NotSupported(_) => {
                    return Err(unsupported(format!("[{NAME}] the quote_analyzer [{name}] is not supported yet")).into());
                }
            },
        };
        if !self.enable_position_increments {
            return Err(unsupported(format!("[{NAME}] [enable_position_increments] set to [false] is not supported yet")).into());
        }
        // QueryParsers.parseRewriteMethod of both (the fuzzy one serves
        // newFuzzyQuery, which getFuzzyQuery's override leaves unused)
        self.fuzzy_rewrite.as_deref().map(rewrite_method).transpose()?;
        let rewrite = self.rewrite.as_deref().map(rewrite_method).transpose()?.unwrap_or(RewriteMethod::ConstantScoreBlended);
        // QueryStringQueryParser.parse: a blank string matches nothing
        if is_java_blank(&query_text) {
            return Ok(Query::MatchNone);
        }
        let parser = MatchQueryParser {
            must: self.must,
            phrase_slop: self.phrase_slop,
            lenient,
            zero_terms_query: ZeroTermsQuery::Null,
            auto_generate_synonyms_phrase_query: self.auto_generate_synonyms_phrase_query,
            ..MatchQueryParser::default()
        };
        let mut factories = QsFactories {
            q: self,
            types,
            in_index,
            field,
            weights,
            lenient,
            force_analyzer,
            force_quote_analyzer,
            parser,
            tie_breaker: self.tie_breaker.unwrap_or(self.kind.tie_breaker()),
            allow_leading_wildcard: self.allow_leading_wildcard.unwrap_or(true),
            analyze_wildcard: self.analyze_wildcard.unwrap_or(false),
            rewrite,
        };
        let cqp = ClassicQueryParser {
            field: field.map(str::to_string),
            default_operator_and: self.must,
            split_on_whitespace: false,
            phrase_slop: self.phrase_slop,
            max_nesting: MAX_NESTING,
        };
        let Built { mut query, boolean } = match cqp.parse(&query_text, &mut factories) {
            Ok(b) => b,
            Err(ParseFailure::Parse { message, cause }) => return Err(BuildFailure::Parse(parse_failure(&self.query, &query_text, message, cause))),
            Err(ParseFailure::TooDeeplyNested) => {
                return Err(err(
                    "query_shard_exception",
                    format!(
                        "Failed to parse query [{}]: query is too deeply nested",
                        clean_truncate(&self.query, MAX_QUERY_LENGTH_IN_ERROR)
                    ),
                ).into());
            }
            Err(ParseFailure::Other(e)) => return Err(e.into()),
        };
        let mut boosts = Vec::new();
        while let Query::Boost { query: inner, boost } = query {
            boosts.push(boost);
            query = *inner;
        }
        if boolean {
            query = fix_negative_query_if_needed(query);
            query = crate::queries::apply_minimum_should_match(query, self.minimum_should_match.as_deref())?;
        }
        for boost in boosts.into_iter().rev() {
            query = Query::Boost { query: Box::new(query), boost };
        }
        Ok(query)
    }
}

/// A query the parser builds, with whether Elasticsearch's is a
/// BooleanQuery under any BoostQuery wrappers.
#[derive(Debug, Clone)]
struct Built {
    query: Query,
    boolean: bool,
}

impl Built {
    /// A query that is no BooleanQuery.
    fn other(query: Query) -> Built {
        Built { query, boolean: false }
    }

    /// A query a factory of this port built: a BooleanQuery when it is one
    /// here and may be one there.
    fn of(query: Query, may_be_boolean: bool) -> Built {
        let boolean = may_be_boolean && is_boolean(&query);
        Built { query, boolean }
    }
}

/// A Query::Bool, under any boosts.
fn is_boolean(q: &Query) -> bool {
    match q {
        Query::Boost { query, .. } => is_boolean(query),
        Query::Bool { .. } => true,
        _ => false,
    }
}

/// applyBoost: a BoostQuery unless the boost is 1.
fn apply_boost(b: Built, boost: f32) -> Built {
    if boost == 1.0 {
        return b;
    }
    Built { query: Query::Boost { query: Box::new(b.query), boost }, boolean: b.boolean }
}

/// A failure of a factory as the parser sees it: IndexSearcher
/// .TooManyClauses, which QueryParserBase.parse turns into a
/// ParseException, apart.
impl From<DslError> for Thrown<DslError> {
    fn from(e: DslError) -> Self {
        if e.kind == "too_many_clauses" {
            Thrown::TooManyClauses(TooManyClauses { max_clause_count: core_codec_lucene::intervals::max_clause_count() })
        } else {
            Thrown::Other(e)
        }
    }
}

type R<T> = Result<T, Thrown<DslError>>;

/// The analyzer a part is normalized and analyzed with.
enum PartAnalyzer {
    Named(Arc<NamedAnalyzer>),
    /// Lucene.KEYWORD_ANALYZER
    Keyword,
    /// TextSearchInfo.NONE's analyzer
    Forbidden,
}

impl PartAnalyzer {
    /// Analyzer.normalize
    fn normalize(&self, text: &str) -> String {
        match self {
            PartAnalyzer::Named(a) => a.normalize(text),
            PartAnalyzer::Keyword | PartAnalyzer::Forbidden => text.to_string(),
        }
    }
}

/// QueryStringQueryParser: the factories of the parts, with what doToQuery
/// set on it.
struct QsFactories<'a> {
    q: &'a QueryString,
    types: &'a FieldTypes<'a>,
    in_index: &'a dyn Fn(&str) -> bool,
    /// QueryParser's field: the default field (`*` for every field), None
    /// when the parser was given fields
    field: Option<&'a str>,
    /// fieldsAndWeights: the resolved fields, or why this node cannot
    /// resolve them (a pattern reaching a field of a type it does not
    /// serve), which fails only the parts that use them
    weights: Result<Vec<(String, f32)>, DslError>,
    lenient: bool,
    force_analyzer: Option<Arc<NamedAnalyzer>>,
    force_quote_analyzer: Option<Arc<NamedAnalyzer>>,
    /// the MultiMatchQueryParser's settings
    parser: MatchQueryParser,
    /// groupTieBreaker
    tie_breaker: f32,
    allow_leading_wildcard: bool,
    analyze_wildcard: bool,
    /// the multi-term rewrite method
    rewrite: RewriteMethod,
}

impl QsFactories<'_> {
    /// extractMultiFields: the fields of a part.
    fn extract_multi_fields(&self, field: Option<&str>, quoted: bool) -> Result<Vec<(String, f32)>, DslError> {
        let suffix = if quoted { self.q.quote_field_suffix.as_deref() } else { None };
        let extracted = match field {
            Some(f) => {
                let all_fields = crate::glob::is_match_all_pattern(f);
                if all_fields && self.field == Some(f) {
                    // `*` is the default field
                    self.weights.clone()?
                } else {
                    let multi_fields = crate::glob::is_simple_match_pattern(f);
                    resolve_one_mapping_field(NAME, self.types, f, 1.0, !all_fields, !multi_fields, suffix, self.in_index)?
                }
            }
            None if suffix.is_some() => {
                resolve_mapping_fields(NAME, self.types, self.weights.as_ref().map_err(Clone::clone)?, suffix, self.in_index)?
            }
            None => self.weights.clone()?,
        };
        check_for_too_many_fields(extracted.len(), field)?;
        Ok(extracted)
    }

    /// existsQuery
    fn exists(&self, field: &str) -> Result<Built, DslError> {
        Ok(Built::other(exists_query(field, self.types)?))
    }

    /// The disjunction of the fields' queries (one as itself).
    fn disjunction(&self, mut queries: Vec<Built>) -> R<Option<Built>> {
        if queries.len() <= 1 {
            return Ok(queries.pop());
        }
        let q = Query::dis_max(queries.into_iter().map(|b| b.query).collect(), self.tie_breaker).map_err(illegal)?;
        Ok(Some(Built::other(q)))
    }

    /// The `catch (RuntimeException e)` of the factories of one field:
    /// when lenient, a query matching nothing in place of the failure
    /// (newLenientFieldQuery). A ParseException passes.
    fn lenient_or<T>(&self, r: R<T>, nothing: impl FnOnce() -> T) -> R<T> {
        match r {
            Err(Thrown::Other(e)) if self.lenient && !is_unserved(&e) => Ok(nothing()),
            Err(Thrown::TooManyClauses(_)) if self.lenient => Ok(nothing()),
            r => r,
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

    /// A field the per-field factories skip: not mapped, or of a type that
    /// searches no text (TextSearchInfo.NONE).
    fn no_field(&self, field: &str) -> bool {
        self.types.kind(field) == FieldKind::Unmapped || no_text_search(field, self.types)
    }

    /// The forced analyzer, else the field's search analyzer.
    fn analyzer_of(&self, field: &str) -> Result<PartAnalyzer, DslError> {
        if let Some(a) = &self.force_analyzer {
            return Ok(PartAnalyzer::Named(a.clone()));
        }
        let refusal = || format!("[{NAME}] queries over field [{field}] of this type are not supported yet");
        Ok(match search_analyzer(field, self.types, &refusal)? {
            SearchAnalyzer::Named(a) => PartAnalyzer::Named(a),
            SearchAnalyzer::Keyword | SearchAnalyzer::Query => PartAnalyzer::Keyword,
            SearchAnalyzer::Forbidden => PartAnalyzer::Forbidden,
        })
    }

    /// TextSearchInfo.isTokenized: a text field's.
    fn is_tokenized(&self, field: &str) -> bool {
        self.types.kind(field) == FieldKind::Text
    }

    /// getRangeQuerySingle
    fn range_single(&self, field: &str, part1: Option<&str>, part2: Option<&str>, start: bool, end: bool) -> R<Query> {
        if self.no_field(field) {
            return Ok(Query::MatchNone);
        }
        let r = (|| -> Result<Query, DslError> {
            self.refuse_unserved(field, "range")?;
            let a = self.analyzer_of(field)?;
            let part1 = part1.map(|p| a.normalize(p));
            let part2 = part2.map(|p| a.normalize(p));
            // rangeQuery(part1, part2, startInclusive, endInclusive, null,
            // timeZone, null, context): every field type receives the zone
            let zone = self.q.time_zone.as_ref().map_or(TimeZone::UTC, |(_, z)| *z);
            crate::dsl::text_range_query(field, part1.as_deref(), part2.as_deref(), start, end, zone, self.types)
        })();
        self.lenient_or(r.map_err(Thrown::from), || Query::MatchNone)
    }

    /// getFuzzyQuerySingle
    fn fuzzy_single(&self, field: &str, term: &str, min_similarity: i32) -> R<Query> {
        if self.no_field(field) {
            return Ok(Query::MatchNone);
        }
        let r = (|| -> Result<Query, DslError> {
            self.refuse_unserved(field, "fuzzy")?;
            let term = self.analyzer_of(field)?.normalize(term);
            let fuzzy = FuzzyOptions {
                fuzziness: Fuzziness::from_edits(min_similarity as i64)?,
                prefix_length: self.q.fuzzy_prefix_length,
                max_expansions: self.q.fuzzy_max_expansions,
                transpositions: self.q.fuzzy_transpositions,
                rewrite: None,
            };
            MappedType::new(field, self.types).fuzzy_query(&term, &fuzzy)
        })();
        self.lenient_or(r.map_err(Thrown::from), || Query::MatchNone)
    }

    /// getPrefixQuerySingle
    fn prefix_single(&self, field: &str, term: &str) -> R<Option<Built>> {
        if self.no_field(field) {
            return Ok(Some(Built::other(Query::MatchNone)));
        }
        let r = (|| -> R<Option<Built>> {
            self.refuse_unserved(field, "prefix")?;
            let a = self.analyzer_of(field)?;
            if !self.is_tokenized(field) {
                let q = crate::multi_term::field_prefix_query_with(field, term, self.rewrite, self.types)?;
                return Ok(Some(Built::other(q)));
            }
            self.possibly_analyzed_prefix_query(field, term, &a)
        })();
        self.lenient_or(r, || Some(Built::other(Query::MatchNone)))
    }

    /// getPossiblyAnalyzedPrefixQuery: the term normalized into one prefix
    /// query; with analyze_wildcard, the term analyzed into positions, one
    /// token a prefix query, more a boolean query (the default operator)
    /// of a term or synonym query per position and prefix queries at the
    /// last; none without tokens.
    fn possibly_analyzed_prefix_query(&self, field: &str, term: &str, a: &PartAnalyzer) -> R<Option<Built>> {
        let prefix = |t: &str| crate::multi_term::field_prefix_query_with(field, t, self.rewrite, self.types);
        if !self.analyze_wildcard {
            return Ok(Some(Built::other(prefix(&a.normalize(term))?)));
        }
        let analyzed = match a {
            PartAnalyzer::Named(n) => n.analyze(term),
            PartAnalyzer::Keyword => keyword_analyzed(term),
            // Analyzer.tokenStream: createComponents throws
            PartAnalyzer::Forbidden => return Err(err("unsupported_operation_exception", "null").into()),
        };
        let mut tlist: Vec<Vec<String>> = Vec::new();
        let mut current: Vec<String> = Vec::new();
        for t in &analyzed.tokens {
            if !current.is_empty() && t.position_increment > 0 {
                tlist.push(std::mem::take(&mut current));
            }
            current.push(t.term.clone());
        }
        if !current.is_empty() {
            tlist.push(current);
        }
        if tlist.is_empty() {
            return Ok(None);
        }
        if tlist.len() == 1 && tlist[0].len() == 1 {
            return Ok(Some(Built::other(prefix(&tlist[0][0])?)));
        }
        let occur = if self.q.must { Occur::Must } else { Occur::Should };
        let mut clauses = Vec::new();
        for (pos, plist) in tlist.iter().enumerate() {
            let last = pos == tlist.len() - 1;
            let q = if plist.len() == 1 {
                if last {
                    prefix(&plist[0])?
                } else {
                    // newTermQuery: Lucene's TermQuery
                    Query::Term { field: field.to_string(), term: plist[0].as_bytes().to_vec() }
                }
            } else if !last {
                Query::synonym(field, plist.iter().map(|t| t.as_bytes().to_vec()).collect())
            } else {
                let mut inner = Vec::new();
                for token in plist {
                    inner.push(Clause { query: Built::other(self.lucene_prefix_query(field, token, a)?), occur: Occur::Should });
                }
                boolean_query(inner)?.expect("clauses").query
            };
            clauses.push(Clause { query: Built::other(q), occur });
        }
        boolean_query(clauses)
    }

    /// QueryParserBase.getPrefixQuery: Lucene's PrefixQuery of the
    /// normalized term over the field's terms.
    fn lucene_prefix_query(&self, field: &str, term: &str, a: &PartAnalyzer) -> R<Query> {
        if !self.allow_leading_wildcard && term.starts_with('*') {
            return Err(Thrown::Parse(classic::LEADING_PREFIX_WILDCARD.to_string()));
        }
        let term = a.normalize(term);
        let text = crate::multi_term::plain_text(format!("{term}*"));
        Ok(automaton_query(field, Lookup::Terms, ops::prefix_automaton(term.as_bytes()), true, self.rewrite, text))
    }

    /// getWildcardQuerySingle
    fn wildcard_single(&self, field: &str, term: &str) -> R<Query> {
        if term == "*" {
            return Ok(self.exists(field)?.query);
        }
        if self.types.kind(field) == FieldKind::Unmapped {
            return Ok(Query::MatchNone);
        }
        let r = (|| -> R<Query> {
            if let Some(force) = &self.force_analyzer {
                if self.analyze_wildcard || self.is_tokenized(field) {
                    // QueryParserBase.getWildcardQuery under the forced
                    // analyzer: Lucene's WildcardQuery over the terms
                    if !self.allow_leading_wildcard && (term.starts_with('*') || term.starts_with('?')) {
                        return Err(Thrown::Parse(classic::LEADING_WILDCARD.to_string()));
                    }
                    let bytes = classic::analyze_wildcard::<DslError>(term, &mut |chunk| Ok(force.normalize(chunk).into_bytes()))?;
                    let pattern = String::from_utf8_lossy(&bytes).into_owned();
                    let automaton =
                        ops::wildcard_automaton(&pattern, self.q.max_determinized_states).map_err(automaton_error)?;
                    let text = crate::multi_term::plain_text(pattern.clone());
                    return Ok(automaton_query(field, Lookup::Terms, automaton, false, self.rewrite, text));
                }
            }
            if !self.allow_leading_wildcard && (term.starts_with('*') || term.starts_with('?')) {
                return Err(Thrown::Parse(classic::LEADING_WILDCARD.to_string()));
            }
            Ok(crate::multi_term::normalized_wildcard_query(field, term, self.rewrite, self.types)?)
        })();
        self.lenient_or(r, || Query::MatchNone)
    }

    /// getRegexpQuerySingle
    fn regexp_single(&self, field: &str, term: &str) -> R<Query> {
        if self.types.kind(field) == FieldKind::Unmapped {
            return Ok(Query::MatchNone);
        }
        let r = match &self.force_analyzer {
            // QueryParserBase.getRegexpQuery under the forced analyzer:
            // Lucene's RegexpQuery (RegExp.ALL) of the normalized term
            Some(force) => {
                let normalized = force.normalize(term);
                regexp::regexp_automaton(&normalized, regexp::ALL, 0, self.q.max_determinized_states)
                    .map_err(automaton_error)
                    .map(|a| automaton_query(field, Lookup::Terms, a, false, self.rewrite, crate::multi_term::plain_text(format!("/{normalized}/"))))
            }
            None => crate::multi_term::field_regexp_query(
                field,
                term,
                regexp::ALL | regexp::DEPRECATED_COMPLEMENT,
                self.q.max_determinized_states,
                self.rewrite,
                self.types,
            ),
        };
        self.lenient_or(r.map_err(Thrown::from), || Query::MatchNone)
    }

    /// A per-field query over the part's fields, each boosted by its
    /// field's boost, in a disjunction; nothing mapped matches nothing.
    fn over_fields(
        &self,
        field: Option<&str>,
        mut single: impl FnMut(&Self, &str) -> R<Option<Built>>,
    ) -> R<Option<Built>> {
        let fields = self.extract_multi_fields(field, false)?;
        if fields.is_empty() {
            // newUnmappedFieldQuery
            return Ok(Some(Built::other(Query::MatchNone)));
        }
        let mut queries = Vec::new();
        for (f, boost) in &fields {
            if let Some(b) = single(self, f)? {
                queries.push(apply_boost(b, *boost));
            }
        }
        self.disjunction(queries)
    }
}

/// QueryParserBase.getBooleanQuery (none without clauses; BooleanQuery
/// .Builder.add refuses a clause past the limit), then
/// fixNegativeQueryIfNeeded.
fn boolean_query(clauses: Vec<Clause<Built>>) -> R<Option<Built>> {
    if clauses.is_empty() {
        return Ok(None);
    }
    let max = core_codec_lucene::intervals::max_clause_count();
    if clauses.len() > max {
        return Err(Thrown::TooManyClauses(TooManyClauses { max_clause_count: max }));
    }
    let (mut must, mut should, mut must_not, mut filter) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for c in clauses {
        match c.occur {
            Occur::Must => must.push(c.query.query),
            Occur::Should => should.push(c.query.query),
            Occur::MustNot => must_not.push(c.query.query),
            Occur::Filter => filter.push(c.query.query),
        }
    }
    let q = Query::Bool { must, should, must_not, filter, minimum_should_match: 0 };
    Ok(Some(Built { query: fix_negative_query_if_needed(q), boolean: true }))
}

impl ClassicFactories for QsFactories<'_> {
    type Query = Built;
    type Error = DslError;

    /// getFieldQuery: `_exists_`, a phrase, the one-sided ranges of
    /// `>`, `>=`, `<` and `<=`, a date as a range under a time zone, else
    /// the multi_match query of the query's type.
    fn get_field_query(&mut self, field: Option<&str>, text: &str, quoted: bool) -> R<Option<Built>> {
        if field == Some(EXISTS_FIELD) {
            return Ok(Some(self.exists(text)?));
        }
        if quoted {
            let slop = self.q.phrase_slop;
            return self.get_field_query_slop(field, text, slop);
        }
        if let Some(f) = field {
            let length = text.encode_utf16().count();
            if length > 1 {
                if text.starts_with('>') {
                    if length > 2 && text[1..].starts_with('=') {
                        return self.get_range_query(field, Some(&text[2..]), None, true, true);
                    }
                    return self.get_range_query(field, Some(&text[1..]), None, false, true);
                } else if text.starts_with('<') {
                    if length > 2 && text[1..].starts_with('=') {
                        return self.get_range_query(field, None, Some(&text[2..]), true, true);
                    }
                    return self.get_range_query(field, None, Some(&text[1..]), true, false);
                }
                // a single date field under a time zone: a range (the
                // field type asked for first: a name the mapping lacks
                // fails where unmapped fields are not allowed, the pattern
                // `*` among them)
                self.types.require_mapped(f)?;
                if matches!(self.types.kind(f), FieldKind::Date(..)) && self.q.time_zone.is_some() {
                    return self.get_range_query(field, Some(text), Some(text), true, true);
                }
            }
        }
        let fields = self.extract_multi_fields(field, false)?;
        if fields.is_empty() {
            return Ok(Some(Built::other(Query::MatchNone)));
        }
        let mm = MultiMatchQueryParser {
            parser: self.parser,
            types: self.types,
            named: self.force_analyzer.as_deref(),
            tie_breaker: Some(self.tie_breaker),
        };
        let r = mm.parse_grouped(self.q.kind, &fields, &Value::String(text.to_string()), None)?;
        Ok(r.map(|(q, dis_max)| Built::of(q, !dis_max)))
    }

    /// getFieldQuery(field, text, slop): the phrase multi_match query over
    /// the fields (their quote_field_suffix variants), under the quote
    /// analyzer or the forced one.
    fn get_field_query_slop(&mut self, field: Option<&str>, text: &str, slop: i32) -> R<Option<Built>> {
        if field == Some(EXISTS_FIELD) {
            return Ok(Some(self.exists(text)?));
        }
        let fields = self.extract_multi_fields(field, true)?;
        if fields.is_empty() {
            return Ok(Some(Built::other(Query::MatchNone)));
        }
        let mm = MultiMatchQueryParser {
            parser: MatchQueryParser { phrase_slop: slop, ..self.parser },
            types: self.types,
            named: self.force_quote_analyzer.as_deref().or(self.force_analyzer.as_deref()),
            tie_breaker: Some(self.tie_breaker),
        };
        // applySlop: the phrase queries carry the slop already
        let r = mm.parse_grouped(MultiMatchType::Phrase, &fields, &Value::String(text.to_string()), None)?;
        Ok(r.map(|(q, dis_max)| Built::of(q, !dis_max)))
    }

    /// getRangeQuery: `*` is an open bound; each field's range query of
    /// the normalized bounds.
    fn get_range_query(
        &mut self,
        field: Option<&str>,
        part1: Option<&str>,
        part2: Option<&str>,
        start_inclusive: bool,
        end_inclusive: bool,
    ) -> R<Option<Built>> {
        let part1 = part1.filter(|p| *p != "*");
        let part2 = part2.filter(|p| *p != "*");
        self.over_fields(field, |s, f| {
            Ok(Some(Built::other(s.range_single(f, part1, part2, start_inclusive, end_inclusive)?)))
        })
    }

    /// getWildcardQuery: `*` alone is a match_all over every field, else
    /// an exists query of the field; each field's wildcard query.
    fn get_wildcard_query(&mut self, field: Option<&str>, term: &str) -> R<Option<Built>> {
        if term == "*" {
            if let Some(actual) = field.or(self.field) {
                if crate::glob::is_match_all_pattern(actual) {
                    return Ok(Some(Built::other(Query::MatchAll)));
                }
                return Ok(Some(self.exists(actual)?));
            }
        }
        self.over_fields(field, |s, f| Ok(Some(Built::other(s.wildcard_single(f, term)?))))
    }

    /// getPrefixQuery: each field's prefix query; none when no field
    /// gives one.
    fn get_prefix_query(&mut self, field: Option<&str>, term: &str) -> R<Option<Built>> {
        self.over_fields(field, |s, f| s.prefix_single(f, term))
    }

    /// getRegexpQuery: the index.max_regex_length check, the stacked
    /// quantifiers collapsed, each field's regexp query.
    fn get_regexp_query(&mut self, field: Option<&str>, term: &str) -> R<Option<Built>> {
        let max = self.types.limits().max_regex_length;
        let length = term.encode_utf16().count();
        if length > max {
            return Err(illegal(format!(
                "The length of regex [{length}] used in the [{NAME}] has exceeded the allowed maximum of [{max}]. \
                 This maximum can be set by changing the [index.max_regex_length] index level setting."
            ))
            .into());
        }
        let term = collapse_consecutive_quantifiers(term);
        self.over_fields(field, |s, f| Ok(Some(Built::other(s.regexp_single(f, &term)?))))
    }

    /// getFuzzyQuery: each field's fuzzy query of the normalized term at
    /// the edit distance (an int).
    fn get_fuzzy_query(&mut self, field: Option<&str>, term: &str, min_similarity: f32) -> R<Option<Built>> {
        self.over_fields(field, |s, f| Ok(Some(Built::other(s.fuzzy_single(f, term, min_similarity as i32)?))))
    }

    /// getFuzzyDistance: the query's fuzziness for a bare `~`, else the
    /// fuzziness written after it, for the term.
    fn get_fuzzy_distance(&mut self, fuzzy_image: &str, term: &str) -> R<f32> {
        if fuzzy_image.encode_utf16().count() == 1 {
            return Ok(self.q.fuzziness.as_distance(term) as f32);
        }
        Ok(Fuzziness::from_string(&fuzzy_image[1..])?.as_distance(term) as f32)
    }

    fn get_boolean_query(&mut self, clauses: Vec<Clause<Built>>) -> R<Option<Built>> {
        boolean_query(clauses)
    }

    fn empty_boolean_query(&mut self) -> Built {
        Built { query: Query::Bool { must: vec![], should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 }, boolean: true }
    }

    /// new BoostQuery(q, boost): a boost that is not finite fails.
    fn boost_query(&mut self, q: Built, boost: f32) -> R<Built> {
        if !boost.is_finite() || boost < 0.0 {
            return Err(illegal(format!("boost must be a positive float, got {}", java_float(boost))).into());
        }
        Ok(Built { query: Query::Boost { query: Box::new(q.query), boost }, boolean: q.boolean })
    }

    /// The clauses of a BooleanQuery, by occur in the order Lucene's
    /// scorers take them.
    fn boolean_clauses(&self, q: &Built) -> Option<Vec<(Clause<Built>, bool)>> {
        if !q.boolean {
            return None;
        }
        let Query::Bool { must, should, must_not, filter, .. } = &q.query else {
            return None;
        };
        let mut out = Vec::new();
        for (queries, occur) in [(must, Occur::Must), (should, Occur::Should), (must_not, Occur::MustNot), (filter, Occur::Filter)] {
            for c in queries {
                let term = matches!(c, Query::Term { .. });
                out.push((Clause { query: Built::of(c.clone(), true), occur }, term));
            }
        }
        Some(out)
    }

    fn parse_float(&self, text: &str) -> Option<f32> {
        es_data::java_fmt::java_parse_float(text).ok()
    }
}

/// A query_string query built against each shard's reader: its patterns
/// reach the fields its segments hold.
#[derive(Debug)]
struct DeferredQueryString {
    query: QueryString,
    /// the field types of the index (the shard's mapping)
    kinds: Arc<FieldMap>,
}

/// Whether a custom query is this builder's doToQuery, deferred to the
/// shard's reader.
pub(crate) fn is_deferred(q: &dyn ReaderRewrite) -> bool {
    q.as_any().is::<DeferredQueryString>()
}

impl ReaderRewrite for DeferredQueryString {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        // SearchExecutionContext.fieldExistsInIndex: the field infos of
        // every leaf
        let in_index: HashSet<&str> =
            reader.leaves.iter().flat_map(|l| l.seg.fields.iter().map(|f| f.name.as_str())).collect();
        let types = FieldTypes::Mapping(&self.kinds);
        self.query.build(&types, &|f| self.kinds.all_fields_exist || in_index.contains(f)).map_err(|f| -> BoxErr {
            match f {
                BuildFailure::Dsl(e) => Box::new(e),
                BuildFailure::Parse(e) => Box::new(e),
            }
        })
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<DeferredQueryString>().is_some_and(|o| o.query == self.query && o.kinds == self.kinds)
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
        Some(self.query.build(&types, &|_| all).map_err(|f| -> BoxErr {
            match f {
                BuildFailure::Dsl(e) => Box::new(e),
                BuildFailure::Parse(e) => Box::new(e),
            }
        }))
    }
}

/// The query_string query: the query (boosted) and its name.
pub(crate) fn query_string_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let q = parse(body)?;
    Ok((Query::boosted(q.to_query(types), q.boost), q.name.clone()))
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

    fn reason(r: Result<QueryString, DslError>) -> String {
        let e = r.expect_err("a failure");
        format!("{}: {}", e.kind, e.reason)
    }

    #[test]
    fn bodies_parse_as_from_x_content_reads_them() {
        let q = parse(&json!({"query": "a", "default_operator": "AND", "type": "phrase", "fuzziness": "1", "tie_breaker": "0.5"})).unwrap();
        assert!(q.must);
        assert_eq!(q.kind, MultiMatchType::Phrase);
        assert_eq!((q.fuzziness, q.default_fuzziness), (Fuzziness::Edits(1), false));
        assert_eq!(q.tie_breaker, Some(0.5));
        assert!(parse(&json!({"query": "a", "fuzziness": "Auto"})).unwrap().default_fuzziness);
        assert!(!parse(&json!({"query": "a", "fuzziness": "AUTO:3,6"})).unwrap().default_fuzziness);
        assert_eq!(reason(parse(&json!({"query": "a", "foo": [1]}))), "parsing_exception: [query_string] query does not support [foo]");
        assert_eq!(reason(parse(&json!({"query": "a", "foo": 1}))), "parsing_exception: [query_string] query does not support [foo]");
        assert_eq!(reason(parse(&json!({"query": null}))), "parsing_exception: [query_string] unknown token [VALUE_NULL] after [query]");
        assert_eq!(reason(parse(&json!({"fields": ["a"]}))), "parsing_exception: [query_string] must be provided with a [query]");
        assert_eq!(
            reason(parse(&json!({"query": "a", "default_operator": "xor"}))),
            "illegal_argument_exception: No enum constant org.elasticsearch.index.query.Operator.XOR"
        );
        assert_eq!(
            reason(parse(&json!({"query": "a", "phrase_slop": true}))),
            "x_content_parse_exception: Current token (VALUE_TRUE) not numeric, can not use numeric value accessors"
        );
        // the fields: a TreeMap, by UTF-16 units
        let q = parse(&json!({"query": "a", "fields": ["b^2", "a", "\u{FF21}", "\u{1F600}"]})).unwrap();
        let names: Vec<&str> = q.fields.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(names, ["a", "b", "\u{1F600}", "\u{FF21}"]);
        let q = parse(&json!({"query": "a", "time_zone": "+01:00"})).unwrap();
        assert_eq!(q.time_zone, Some(("+01:00".to_string(), TimeZone::Fixed(3600))));
        assert_eq!(reason(parse(&json!({"query": "a", "time_zone": "+25:00"}))).split(':').next(), Some("unsupported_query_exception"));
    }

    #[test]
    fn negative_boosts_print_the_builder_as_it_is() {
        let m = reason(parse(&json!({"fields": ["a^-1"], "query": "x", "analyzer": "s"})));
        assert!(m.contains("negative [boost] are not allowed in [{\n  \"query_string\" : {\n    \"query\" : \"x\",\n    \"fields\" : [ ]\n  }\n}]"), "{m}");
        let m = reason(parse(&json!({"boost": -1, "query": "x", "fields": ["a^2"], "_name": "n", "lenient": true})));
        assert!(m.contains("\"fields\" : [\n      \"a^2.0\"\n    ],\n    \"lenient\" : true\n  }\n}]"), "{m}");
    }

    #[test]
    fn prints_as_do_x_content() {
        let q = parse(&json!({"query": "x", "default_field": "d", "type": "most_fields", "tie_breaker": 0.25,
            "default_operator": "and", "analyzer": "s", "quote_analyzer": "q", "max_determinized_states": 7,
            "allow_leading_wildcard": false, "fuzziness": 2, "fuzzy_prefix_length": 1, "fuzzy_max_expansions": 3,
            "fuzzy_rewrite": "constant_score", "phrase_slop": 2, "analyze_wildcard": true, "rewrite": "scoring_boolean",
            "minimum_should_match": "1", "quote_field_suffix": ".e", "lenient": false, "time_zone": "Z", "escape": true,
            "auto_generate_synonyms_phrase_query": false, "fuzzy_transpositions": false, "boost": 2, "_name": "n"}))
        .unwrap();
        assert_eq!(
            q.to_xcontent(),
            r#"{"query":"x","default_field":"d","fields":[],"type":"most_fields","tie_breaker":0.25,"default_operator":"and","analyzer":"s","quote_analyzer":"q","max_determinized_states":7,"allow_leading_wildcard":false,"fuzziness":"2","fuzzy_prefix_length":1,"fuzzy_max_expansions":3,"fuzzy_rewrite":"constant_score","phrase_slop":2,"analyze_wildcard":true,"rewrite":"scoring_boolean","minimum_should_match":"1","quote_field_suffix":".e","lenient":false,"time_zone":"Z","escape":true,"auto_generate_synonyms_phrase_query":false,"fuzzy_transpositions":false,"boost":2.0,"_name":"n"}"#
        );
    }

    #[test]
    fn parse_failures_keep_their_causes_or_are_cut() {
        let chain = |e: &EsException| {
            let mut out = vec![(e.error_type.clone(), e.reason.clone(), e.is_elasticsearch)];
            let mut c = e.caused_by.as_deref();
            while let Some(x) = c {
                out.push((x.error_type.clone(), x.reason.clone(), x.is_elasticsearch));
                c = x.caused_by.as_deref();
            }
            out
        };
        let e = parse_failure("a:", "a:", "Cannot parse 'a:': x".into(), ParseCause::Parse("x".into()));
        let s = |t: &str| t.to_string();
        assert_eq!(
            chain(&e),
            [
                (s("query_shard_exception"), s("Failed to parse query [a:]"), true),
                (s("parse_exception"), s("Cannot parse 'a:': x"), false),
                (s("parse_exception"), s("x"), false),
            ]
        );
        let long = "q".repeat(3000);
        let e = parse_failure(&long, &long, format!("Cannot parse '{long}': y"), ParseCause::Lexical("y".into()));
        assert_eq!(
            chain(&e),
            [
                (s("query_shard_exception"), format!("Failed to parse query [{}]", &long[..1024]), true),
                (s("parse_exception"), format!("Cannot parse '{}': y", &long[..1024]), false),
            ]
        );
        assert!(is_java_blank(" \t\u{1}"));
        assert!(!is_java_blank(" \u{a0}"));
    }
}
