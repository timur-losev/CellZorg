// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/{StringFieldType,TextFamilyFieldType,MappedFieldType}.java (the allowExpensiveQueries refusals)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (prefixQuery of the root, ShingleFieldType and PrefixFieldType)
//   index/mapper/{AbstractScriptFieldType,KeywordScriptFieldType}.java
//     (prefixQuery, wildcardQuery, regexpQuery and their refusals)
//   index/query/{PrefixQueryBuilder,WildcardQueryBuilder,RegexpQueryBuilder,RegexpFlag,
//     TermQueryBuilder}.java (fromXContent, doIndexMetadataRewrite, doToQuery)
//   index/query/support/QueryParsers.java (parseRewriteMethod)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (MatchOnlyTextFieldType.termQuery; a path from the repository root)
//   index/mapper/ConstantFieldType.java (prefixQuery, wildcardQuery, termQueryCaseInsensitive)
//   common/lucene/search/{AutomatonQueries,CaseInsensitivePrefixQuery,CaseInsensitiveWildcardQuery,
//     CaseInsensitiveTermQuery,SharedAutomatonQuery}.java (and the queries' toString)
//   index/mapper/{StringFieldType,TermBasedFieldType,KeywordFieldMapper,TextFieldMapper,
//     MappedFieldType,IdFieldMapper}.java (the query factories of the field types)
//   search/runtime/{StringScriptFieldTermQuery,StringScriptFieldPrefixQuery,
//     StringScriptFieldWildcardQuery}.java (case-insensitive queries over doc values)
//   lucene/queries/BinaryDocValuesQueries.java (forFormat)
//   lucene/queries/ColumnarBinaryDocValuesQueries.java (the documents each query matches)
// and libs/core/src/main/java/org/elasticsearch/core/Booleans.java (parseBoolean),
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java
//   (booleanValue)
//
// The prefix, wildcard and regexp queries, the case-insensitive term query,
// and the term queries of a keyword field that indexes no terms.
//
// On a keyword or text field that indexes terms, each is an automaton query
// over the field's terms under its rewrite method: a constant-score one
// (the default, constant_score_blended, or constant_score), or Lucene's
// boolean and top-terms rewrites (core_codec_lucene::multi_term), whose
// clause limit is 1024 here (DIVERGENCES D-0045). On a key of a flattened
// field the scoring rewrites are refused. On a keyword field with doc
// values only, the queries read the doc values, as
// Elasticsearch's DOC_VALUES_REWRITE and string script-field queries do
// (the rewrite parameter is read and ignored there, as there). A prefix or
// wildcard query on an unmapped field matches nothing before anything is
// checked; a regexp query is checked and its automaton built first.
//
// Not modeled: the request circuit breaker's accounting of automata
// (CircuitBreakingOperations, the SharedAutomaton cache): the same
// determinization work limit applies, no memory estimate trips; and
// search.allow_expensive_queries (StringFieldType's refusals).

use std::sync::Arc;

use core_codec_lucene::automaton::{self as ops, Automaton, AutomatonError, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::regexp;
use core_codec_lucene::search::{AutomatonText, BinarySplit, DvMatcher, Query, RewriteMethod, TermSelector};
use serde_json::Value;

use crate::dsl::{boost_value, check_boost, err, name_text, unsupported, value_to_string, DslError, FieldKind, FieldTypes};

/// RegexpFlag.ALL (RegexpQueryBuilder.DEFAULT_FLAGS_VALUE): every syntax
/// flag, the deprecated complement included
pub(crate) const ALL_FLAGS: i32 = regexp::ALL | regexp::DEPRECATED_COMPLEMENT;

/// The mapped types whose query factories are MappedFieldType's defaults
/// for prefix, wildcard and regexp queries.
const NON_STRING_TYPES: &[&str] =
    &["long", "integer", "short", "byte", "double", "float", "half_float", "date", "date_nanos", "boolean", "ip", "binary", "geo_point",
      "dense_vector", "sparse_vector", "scaled_float", crate::lookup_fields::TYPE];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MultiTerm {
    Prefix,
    Wildcard,
    Regexp,
}

impl MultiTerm {
    pub(crate) fn name(self) -> &'static str {
        match self {
            MultiTerm::Prefix => "prefix",
            MultiTerm::Wildcard => "wildcard",
            MultiTerm::Regexp => "regexp",
        }
    }
}

/// A prefix, wildcard or regexp query as its builder holds it once parsed.
#[derive(Debug)]
pub(crate) struct Parsed {
    pub kind: MultiTerm,
    pub field: String,
    pub value: String,
    pub boost: f32,
    pub name: Option<String>,
    pub rewrite: Option<String>,
    pub case_insensitive: bool,
    pub flags: i32,
    pub max_determinized_states: i32,
}

/// fromXContent: `{"field": "value"}` or `{"field": {options}}`.
pub(crate) fn parse(kind: MultiTerm, body: &Value) -> Result<Parsed, DslError> {
    let parsed = parse_options(kind, body)?;
    check_boost(kind.name(), body, parsed.boost)?;
    Ok(parsed)
}

/// What fromXContent reads, up to the builder's boost check.
pub(crate) fn parse_options(kind: MultiTerm, body: &Value) -> Result<Parsed, DslError> {
    let q = kind.name();
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{q}] query malformed, no start_object after query name")))?;
    let mut field: Option<&str> = None;
    let mut value = None;
    let mut boost = 1.0f32;
    let mut name = None;
    let mut rewrite = None;
    let mut case_insensitive = false;
    let mut flags = ALL_FLAGS;
    let mut max_determinized_states = DEFAULT_DETERMINIZE_WORK_LIMIT;
    for (key, v) in obj {
        if let Some(f) = field {
            return Err(err("parsing_exception", format!("[{q}] query doesn't support multiple fields, found [{f}] and [{key}]")));
        }
        field = Some(key);
        let Value::Object(options) = v else {
            value = value_text(kind, key, v)?;
            continue;
        };
        for (k, ov) in options {
            match (kind, k.as_str()) {
                (_, "_name") => name = Some(name_text(q, ov)?),
                (_, "value") | (MultiTerm::Wildcard, "wildcard") => value = value_text(kind, k, ov)?,
                (_, "boost") => boost = boost_value(q, ov)?,
                (_, "rewrite") => rewrite = text_or_null(q, k, ov)?,
                (_, "case_insensitive") => case_insensitive = boolean_value(q, k, ov)?,
                (MultiTerm::Regexp, "flags") => flags = resolve_flags(text_or_null(q, k, ov)?.as_deref())?,
                (MultiTerm::Regexp, "max_determinized_states") => max_determinized_states = int_value(q, k, ov)?,
                (MultiTerm::Regexp, "flags_value") => flags = int_value(q, k, ov)?,
                _ => return Err(err("parsing_exception", format!("[{q}] query does not support [{k}]"))),
            }
        }
    }
    // the builder's constructor, then its setters
    let field = match field {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => return Err(err("illegal_argument_exception", "field name is null or empty")),
    };
    let Some(value) = value else {
        return Err(err("illegal_argument_exception", "value cannot be null"));
    };
    Ok(Parsed { kind, field, value, boost, name, rewrite, case_insensitive, flags, max_determinized_states })
}

/// The value as the parser reads it: parser.text() for a wildcard query
/// (a null is an error there), parser.textOrNull() for the others.
fn value_text(kind: MultiTerm, key: &str, v: &Value) -> Result<Option<String>, DslError> {
    if kind == MultiTerm::Wildcard && v.is_null() {
        return Err(unsupported(format!("[wildcard] a [{key}] of [null] is not supported yet")));
    }
    text_or_null(kind.name(), key, v)
}

/// XContentParser.textOrNull() of a value token. (The parser's error on
/// an object or array names its location in the request, which is not
/// modeled.)
pub(crate) fn text_or_null(q: &str, key: &str, v: &Value) -> Result<Option<String>, DslError> {
    match v {
        Value::Null => Ok(None),
        Value::String(_) | Value::Number(_) | Value::Bool(_) => value_to_string(v).map(Some),
        other => Err(unsupported(format!("[{q}] a [{key}] of [{other}] is not supported yet"))),
    }
}

/// XContentParser.booleanValue(): a boolean, or a string Booleans
/// .parseBoolean reads (blank: false).
pub(crate) fn boolean_value(q: &str, key: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if !s.chars().any(|c| !java_is_whitespace(c)) => Ok(false),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" => Ok(false),
        Value::String(s) => Err(err(
            "illegal_argument_exception",
            format!("Failed to parse value [{s}] as only [true] or [false] are allowed."),
        )),
        other => Err(unsupported(format!("[{q}] a [{key}] of [{other}] is not supported yet"))),
    }
}

/// Character.isWhitespace
fn java_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | '\u{1C}'..='\u{1F}'
            | ' '
            | '\u{1680}'
            | '\u{2000}'..='\u{2006}'
            | '\u{2008}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// XContentParser.intValue() (coercing).
pub(crate) fn int_value(q: &str, key: &str, v: &Value) -> Result<i32, DslError> {
    crate::aggs::coerce_int(v).ok_or_else(|| unsupported(format!("[{q}] a [{key}] of [{v}] is not supported yet")))
}

/// RegexpFlag.resolveValue: flags joined by `|`, upper-cased; none (or
/// an empty text) is RegExp.ALL, which leaves out the complement.
pub(crate) fn resolve_flags(flags: Option<&str>) -> Result<i32, DslError> {
    let Some(flags) = flags.filter(|f| !f.is_empty()) else {
        return Ok(regexp::ALL);
    };
    let mut magic = regexp::NONE;
    for s in flags.split('|').filter(|s| !s.is_empty()) {
        let flag = match s.to_uppercase().as_str() {
            "INTERSECTION" => regexp::INTERSECTION,
            "COMPLEMENT" => regexp::DEPRECATED_COMPLEMENT,
            "EMPTY" => regexp::EMPTY,
            "ANYSTRING" => regexp::ANYSTRING,
            "INTERVAL" => regexp::INTERVAL,
            "NONE" => continue,
            "ALL" => return Ok(ALL_FLAGS),
            _ => return Err(err("illegal_argument_exception", format!("Unknown regexp flag [{s}]"))),
        };
        magic |= flag;
    }
    Ok(magic)
}

/// A failure while the query is built, which SearchExecutionContext
/// .toQuery wraps (the cause's own type is not kept: DIVERGENCES D-0001).
pub(crate) fn failed(message: impl std::fmt::Display) -> DslError {
    err("query_shard_exception", format!("failed to create query: {message}"))
}

pub(crate) fn automaton_error(e: AutomatonError) -> DslError {
    match e {
        AutomatonError::Unsupported(m) => unsupported(m),
        other => failed(other.message()),
    }
}

/// QueryParsers.parseRewriteMethod of a named method: Lucene's rewrite
/// method, or the IllegalArgumentException (a NumberFormatException for a
/// size that is not an int) SearchExecutionContext.toQuery wraps.
pub(crate) fn rewrite_method(r: &str) -> Result<RewriteMethod, DslError> {
    match r {
        "constant_score" => return Ok(RewriteMethod::ConstantScore),
        "scoring_boolean" => return Ok(RewriteMethod::ScoringBoolean),
        "constant_score_boolean" => return Ok(RewriteMethod::ConstantScoreBoolean),
        "constant_score_blended" => return Ok(RewriteMethod::ConstantScoreBlended),
        _ => {}
    }
    // Character.isDigit and Integer.parseInt read any Unicode decimal
    // digit; ASCII ones are read here, the others refused
    if r.chars().any(|c| c.is_numeric() && !c.is_ascii()) {
        return Err(unsupported(format!("a [rewrite] of [{r}] is not supported yet")));
    }
    if let Some(first_digit) = r.find(|c: char| c.is_ascii_digit()) {
        let size = &r[first_digit..];
        let size = match size.parse::<i32>() {
            Ok(n) if size.bytes().all(|b| b.is_ascii_digit()) => n as usize,
            _ => return Err(failed(format!("For input string: \"{size}\""))),
        };
        match &r[..first_digit] {
            "top_terms_" => return Ok(RewriteMethod::TopTerms(size)),
            "top_terms_boost_" => return Ok(RewriteMethod::TopTermsBoost(size)),
            "top_terms_blended_freqs_" => return Ok(RewriteMethod::TopTermsBlendedFreqs(size)),
            _ => {}
        }
    }
    Err(failed(format!("Failed to parse rewrite_method [{r}]")))
}

/// QueryParsers.parseRewriteMethod(rewrite, CONSTANT_SCORE_BLENDED_REWRITE)
fn method_of(p: &Parsed) -> Result<RewriteMethod, DslError> {
    Ok(p.rewrite.as_deref().map(rewrite_method).transpose()?.unwrap_or(RewriteMethod::ConstantScoreBlended))
}

/// A constant-score method: the automaton query matches its terms' documents
/// with a constant score.
fn is_constant_score(method: RewriteMethod) -> bool {
    matches!(method, RewriteMethod::ConstantScore | RewriteMethod::ConstantScoreBlended)
}

/// Where a string field's queries look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Lookup {
    /// its terms
    Terms,
    /// its doc values (a keyword field that indexes no terms), binary
    /// ones read through the split
    DocValues(Option<BinarySplit>),
}

/// The doc values query of a field without terms: over its SORTED_SET
/// values, or its binary doc values read through the split.
pub(crate) fn doc_values_query(field: &str, matcher: DvMatcher, split: Option<BinarySplit>) -> Query {
    match split {
        None => Query::DocValues { field: field.into(), matcher },
        Some(split) => Query::BinaryDocValues { field: field.into(), matcher, split },
    }
}

/// MappedFieldType.failIfNotIndexedNorDocValuesFallback: where the queries
/// of a field look (`Terms`: its terms, or a numeric or date field's
/// points).
pub(crate) fn field_lookup(field: &str, types: &FieldTypes) -> Result<Lookup, DslError> {
    match types.mapped(field) {
        // a flattened root has no doc values of its own without terms:
        // StringFieldType's failIfNotIndexed
        // and a search_as_you_type structure's root (StringFieldType's
        // failIfNotIndexed: no doc values fallback)
        Some(m) if (m.type_name == "flattened" || m.sayt.is_some()) && !m.indexed => {
            Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")))
        }
        // TextFamilyFieldType.*QueryFromValues: the query built over the
        // tokens, answered from the values (from_values)
        Some(m) if m.values.is_some() => Ok(Lookup::Terms),
        Some(m) if !m.indexed && m.doc_values => {
            // a query only the doc values answer reads every document
            types.check_expensive(|| crate::dsl::expensive::not_indexed(field))?;
            Ok(Lookup::DocValues(m.binary_split))
        }
        Some(m) if !m.indexed => {
            Err(failed(format!("Cannot search on field [{field}] since it is not indexed nor has doc values.")))
        }
        _ => Ok(Lookup::Terms),
    }
}

/// KeywordFieldType.termsQuery (termQuery for one value): a TermInSetQuery
/// (a TermQuery) over the terms, or the slow doc values set query.
pub(crate) fn string_terms_query(field: &str, mut terms: Vec<Vec<u8>>, single: bool, types: &FieldTypes) -> Result<Query, DslError> {
    let q = match field_lookup(field, types)? {
        // MatchOnlyTextFieldType.termQuery of a field indexing terms: the
        // field weighs no term
        Lookup::Terms if single && types.mapped(field).is_some_and(|m| m.phrase_values.is_some()) => {
            Query::ConstantScore(Box::new(Query::Term { field: field.into(), term: terms.pop().expect("one term") }))
        }
        Lookup::Terms if single => Query::Term { field: field.into(), term: terms.pop().expect("one term") },
        Lookup::Terms => Query::TermSet { field: field.into(), terms },
        // XSortedSetDocValuesRangeQuery.newSlowExactQuery for one value;
        // SortedSetDocValuesField.newSlowSetQuery, a TermInSetQuery under
        // DOC_VALUES_REWRITE, for more
        Lookup::DocValues(None) if single => Query::DocValues {
            field: field.into(),
            matcher: DvMatcher::exact(terms.pop().expect("one term")),
        },
        Lookup::DocValues(None) => doc_values_rewrite(field, DvMatcher::term_set(terms)),
        Lookup::DocValues(split) => doc_values_query(field, DvMatcher::Terms(terms), split),
    };
    from_values(field, types, q)
}

/// MultiTermQuery.DOC_VALUES_REWRITE: a constant score query around the
/// MultiTermQueryDocValuesWrapper of the query over the field's sorted
/// set doc values.
pub(crate) fn doc_values_rewrite(field: &str, matcher: DvMatcher) -> Query {
    Query::ConstantScore(Box::new(Query::DocValues { field: field.into(), matcher }))
}

/// TextFamilyFieldType.toReanalyzingQuery for a text field that indexes no
/// terms in a strictly columnar index (failIfExpensiveQueriesDisallowed
/// first); any other field's query as it is.
pub(crate) fn from_values(field: &str, types: &FieldTypes, q: Query) -> Result<Query, DslError> {
    Ok(match types.mapped(field).and_then(|m| m.values.as_ref()) {
        Some(values) => {
            types.check_expensive(|| crate::dsl::expensive::not_indexed(field))?;
            crate::reanalyzing::reading_values(field, q, values)
        }
        None => q,
    })
}

/// When a query over a string field's terms is StringFieldType's
/// (KeywordFieldType and TextFieldType run it for a field indexing terms),
/// its search.allow_expensive_queries refusal: for a field that indexes
/// terms, and for one that does not when `unindexed_too` (the types whose
/// query is StringFieldType's own, which refuses before failIfNotIndexed).
/// A field answered from its values refuses in from_values, one with only
/// doc values in field_lookup.
pub(crate) fn check_string_query(
    field: &str,
    types: &FieldTypes,
    unindexed_too: impl FnOnce(&crate::dsl::MappedField) -> bool,
    refusal: impl FnOnce() -> String,
) -> Result<(), DslError> {
    match types.mapped(field) {
        Some(m) if m.values.is_none() && (m.indexed || unindexed_too(m)) => types.check_expensive(refusal),
        _ => Ok(()),
    }
}

/// A flattened root's queries are StringFieldType's
fn is_flattened(m: &crate::dsl::MappedField) -> bool {
    m.type_name == "flattened"
}

/// The field a prefix, wildcard or regexp query runs against: a string
/// field's terms or doc values; MappedFieldType's default (a
/// QueryShardException, not wrapped) for the other types.
fn multi_term_lookup(kind: MultiTerm, field: &str, types: &FieldTypes) -> Result<Lookup, DslError> {
    let q = kind.name();
    match types.kind(field) {
        FieldKind::Keyword | FieldKind::Text => field_lookup(field, types),
        // AbstractScriptFieldType's refusal; a keyword runtime field's
        // queries are built by to_query alone
        FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::Keyword) => {
            Err(crate::runtime_fields::query_not_supported(&format!("a [{q}] query from this query"), field, types))
        }
        // TextFieldType and MatchOnlyTextFieldType's prefix, wildcard and
        // regexp queries of a field with neither terms nor values
        _ if crate::match_builders::is_unindexed_text(field, types) => {
            Err(crate::match_builders::not_indexed_nor_doc_values(field))
        }
        FieldKind::Runtime(_) => Err(match kind {
            MultiTerm::Regexp => crate::runtime_fields::not_on_runtime("regexp", "keyword and text", field, types),
            _ => crate::runtime_fields::not_on_runtime(q, "keyword, text and wildcard", field, types),
        }),
        field_kind => {
            // IdFieldMapper's AbstractIdFieldType keeps MappedFieldType's
            // defaults too
            let type_name = match field_kind {
                FieldKind::Id => Some("_id"),
                // ConstantFieldType keeps MappedFieldType's regexpQuery
                _ if types.is_constant(field) => Some(field),
                _ => types.mapped(field).map(|m| m.type_name).filter(|t| NON_STRING_TYPES.contains(t)),
            };
            let Some(t) = type_name else {
                return Err(unsupported(format!("[{q}] queries on field [{field}] of this type are not supported yet")));
            };
            Err(err(
                "query_shard_exception",
                match kind {
                    MultiTerm::Regexp => {
                        format!("Can only use regexp queries on keyword and text fields - not on [{field}] which is of type [{t}]")
                    }
                    _ => format!(
                        "Can only use {q} queries on keyword, text and wildcard fields - not on [{field}] which is of type [{t}]"
                    ),
                },
            ))
        }
    }
}

/// MappedFieldType.prefixQuery(value, null, false, context): the field's
/// prefix query under the default rewrite (the index.max_regex_length
/// check is PrefixQueryBuilder's, not the field type's).
pub(crate) fn field_prefix_query(field: &str, value: &str, types: &FieldTypes) -> Result<Query, DslError> {
    field_prefix_query_with(field, value, RewriteMethod::ConstantScoreBlended, types)
}

/// MappedFieldType.prefixQuery(value, method, false, context): the
/// field's prefix query under the rewrite method given. A key of a
/// flattened field takes the constant-score methods only.
pub(crate) fn field_prefix_query_with(field: &str, value: &str, method: RewriteMethod, types: &FieldTypes) -> Result<Query, DslError> {
    if let Some(keyed) = types.flattened_key(field) {
        let q = keyed.prefix(value, false)?;
        if keyed.indexed && !is_constant_score(method) {
            return Err(unsupported("a prefix query under a scoring rewrite on a key of a flattened field is not supported yet"));
        }
        return Ok(q);
    }
    if types.kind(field) == FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::Keyword) {
        return crate::runtime_fields::prefix_query(field, value, false, types);
    }
    // ConstantFieldType.prefixQuery: the prefix and a wildcard
    if types.is_constant(field) {
        return types.constant_query(field, &format!("{value}*"), false);
    }
    if let Some(q) = indexed_prefix_query(field, value, false, method, types)? {
        return Ok(q);
    }
    check_string_query(field, types, is_flattened, crate::dsl::expensive::prefix)?;
    let lookup = multi_term_lookup(MultiTerm::Prefix, field, types)?;
    let value = crate::dsl::indexed_value_for_search(field, value.to_string(), types);
    let text = plain_text(format!("{value}*"));
    from_values(field, types, automaton_query(field, lookup, ops::prefix_automaton(value.as_bytes()), true, method, text))
}

/// The prefix queries a prefix sub-field answers: a search_as_you_type
/// field and its shingle fields, and a text field with index_prefixes,
/// send a prefix the prefix field holds to it (a constant score query
/// under the constant-score rewrites), else (None) they run
/// StringFieldType's; a search_as_you_type prefix field answers its own.
fn indexed_prefix_query(
    field: &str,
    value: &str,
    case_insensitive: bool,
    method: RewriteMethod,
    types: &FieldTypes,
) -> Result<Option<Query>, DslError> {
    use crate::dsl::SaytField;
    let Some(m) = types.mapped(field) else { return Ok(None) };
    let length = value.encode_utf16().count();
    let constant = |q: Query| if is_constant_score(method) { Query::ConstantScore(Box::new(q)) } else { q };
    if let Some(sayt) = &m.sayt {
        let parent = sayt.parent(field);
        let min = es_data::mapping::SAYT_MIN_GRAM;
        return Ok(match sayt {
            SaytField::Prefix { .. } => Some(prefix_field_query(field, parent, min, value, case_insensitive, false, method)?),
            _ if crate::match_query::sayt_prefix_length_within_bounds(value) => {
                let prefix_field = es_data::mapping::prefix_field_name(parent);
                Some(constant(prefix_field_query(&prefix_field, parent, min, value, case_insensitive, false, method)?))
            }
            _ => None,
        });
    }
    // TextFieldType.prefixQuery: PrefixFieldType.accept
    match m.index_prefixes.filter(|_| types.kind(field) == FieldKind::Text) {
        Some((min, max)) if length + 1 >= min as usize && length <= max as usize => {
            let prefix_field = format!("{field}{}", es_data::mapping::FAST_PREFIX_SUFFIX);
            let q = prefix_field_query(&prefix_field, field, min as usize, value, case_insensitive, case_insensitive, method)?;
            Ok(Some(constant(q)))
        }
        _ => Ok(None),
    }
}

/// PrefixFieldType.prefixQuery (a text field's and a search_as_you_type
/// field's): a prefix of at least min_chars characters is the prefix
/// field's term (case-insensitive when asked); a shorter one an automaton
/// of it and as many more characters as it lacks (case-insensitive only
/// for a text field's), or the parent's term.
fn prefix_field_query(
    prefix_field: &str,
    parent: &str,
    min_chars: usize,
    value: &str,
    case_insensitive: bool,
    case_insensitive_automaton: bool,
    method: RewriteMethod,
) -> Result<Query, DslError> {
    let length = value.encode_utf16().count();
    if length >= min_chars {
        // termQueryCaseInsensitive / termQuery
        return Ok(if case_insensitive {
            case_insensitive_term(prefix_field, value)
        } else {
            Query::Term { field: prefix_field.to_string(), term: value.as_bytes().to_vec() }
        });
    }
    // Automata.makeString (makeCaseInsensitiveString) of the value, then
    // makeAnyChar() for each character short of the minimum
    let code_points: Vec<i32> = value.chars().map(|c| c as i32).collect();
    let head = if case_insensitive_automaton {
        ops::make_case_insensitive_string(&code_points)
    } else {
        ops::make_string(&code_points)
    };
    let mut parts = vec![head];
    parts.extend((length..min_chars).map(|_| ops::make_any_char()));
    let automaton = ops::concatenate(&parts.iter().collect::<Vec<_>>()).map_err(automaton_error)?;
    let any = automaton_query(prefix_field, Lookup::Terms, automaton, false, method, None);
    let parent_term = Query::Term { field: parent.to_string(), term: value.as_bytes().to_vec() };
    Ok(Query::Bool { must: vec![], should: vec![any, parent_term], must_not: vec![], filter: vec![], minimum_should_match: 0 })
}

/// MappedFieldType.normalizedWildcardQuery(value, method, context): the
/// pattern's literal runs normalized by the field's search analyzer (a
/// text field's analyzer, a keyword field's normalizer; the keyword
/// analyzer leaves what the pattern matches as it is), then
/// StringFieldType's WildcardQuery (the default determinization limit),
/// over the terms or a keyword field's doc values. A key of a flattened
/// field refuses wildcards.
pub(crate) fn normalized_wildcard_query(field: &str, value: &str, method: RewriteMethod, types: &FieldTypes) -> Result<Query, DslError> {
    if types.flattened_key(field).is_some() {
        return Err(crate::flattened_query::unsupported_on_keyed("wildcard"));
    }
    // ConstantFieldType.normalizedWildcardQuery: no normalization
    if types.is_constant(field) {
        return types.constant_query(field, value, false);
    }
    let lookup = multi_term_lookup(MultiTerm::Wildcard, field, types)?;
    check_string_query(field, types, |_| false, || crate::dsl::expensive::queries("wildcard"))?;
    let normalizer = match types.kind(field) {
        FieldKind::Text => types.mapped(field).and_then(|m| m.search_named.clone()),
        _ => types.mapped(field).and_then(|m| m.keyword_search.clone()),
    };
    let pattern = match normalizer {
        Some(a) => normalize_wildcard_pattern(value, &a),
        None => value.to_string(),
    };
    let automaton = ops::wildcard_automaton(&pattern, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_error)?;
    let text = plain_text(pattern.clone());
    from_values(field, types, automaton_query(field, lookup, automaton, false, method, text))
}

/// MappedFieldType.regexpQuery(value, syntaxFlags, 0, maxDeterminizedStates,
/// method, context) of a mapped field: StringFieldType's RegexpQuery of
/// the value as indexedValueForSearch gives it. A key of a flattened field
/// refuses regular expressions.
pub(crate) fn field_regexp_query(
    field: &str,
    value: &str,
    syntax_flags: i32,
    max_determinized_states: i32,
    method: RewriteMethod,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    if types.flattened_key(field).is_some() {
        return Err(crate::flattened_query::unsupported_on_keyed("regexp"));
    }
    check_string_query(field, types, is_flattened, || crate::dsl::expensive::queries("regexp"))?;
    let lookup = multi_term_lookup(MultiTerm::Regexp, field, types)?;
    let pattern = crate::dsl::indexed_value_for_search(field, value.to_string(), types);
    let automaton = regexp::regexp_automaton(&pattern, syntax_flags, 0, max_determinized_states).map_err(automaton_error)?;
    let text = plain_text(format!("/{pattern}/"));
    from_values(field, types, automaton_query(field, lookup, automaton, false, method, text))
}

/// StringFieldType.rangeQuery (KeywordFieldType's over doc values when
/// the field indexes no terms): a TermRangeQuery over the bounds as
/// indexedValueForSearch gives them (a keyword field's normalizer), an
/// open bound inclusive. A text field that indexes no terms fails
/// (failIfNotIndexed).
pub(crate) fn string_range_query(
    field: &str,
    lower: Option<&str>,
    upper: Option<&str>,
    include_lower: bool,
    include_upper: bool,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    // StringFieldType.rangeQuery refuses before failIfNotIndexed;
    // KeywordFieldType's falls back to the doc values first
    check_string_query(field, types, |m| m.type_name != "keyword", crate::dsl::expensive::range)?;
    let lookup = match types.kind(field) {
        FieldKind::Text if types.mapped(field).is_some_and(|m| !m.indexed) => {
            return Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")));
        }
        _ if crate::match_builders::is_unindexed_text(field, types) => {
            return Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")));
        }
        FieldKind::Text => Lookup::Terms,
        _ => field_lookup(field, types)?,
    };
    let lower = lower.map(|l| crate::dsl::indexed_value_for_search(field, l.to_string(), types));
    let upper = upper.map(|u| crate::dsl::indexed_value_for_search(field, u.to_string(), types));
    Ok(term_range_query(
        field,
        lookup,
        lower.as_deref().map(str::as_bytes),
        upper.as_deref().map(str::as_bytes),
        include_lower,
        include_upper,
    ))
}

/// A TermRangeQuery (its constant-score blended rewrite) over the field's
/// terms, or the slow doc values query over the same range.
pub(crate) fn term_range_query(
    field: &str,
    lookup: Lookup,
    lower: Option<&[u8]>,
    upper: Option<&[u8]>,
    include_lower: bool,
    include_upper: bool,
) -> Query {
    // XSortedSetDocValuesRangeQuery.newSlowRangeQuery over the sorted set
    // doc values
    if let Lookup::DocValues(None) = lookup {
        let matcher = DvMatcher::range(lower.map(<[u8]>::to_vec), upper.map(<[u8]>::to_vec), include_lower, include_upper);
        return Query::DocValues { field: field.into(), matcher };
    }
    let automaton = ops::term_range_automaton(lower, upper, include_lower, include_upper);
    let text = term_range_text(lower, upper, include_lower, include_upper);
    automaton_query(field, lookup, automaton, true, RewriteMethod::ConstantScoreBlended, text)
}

/// The automaton query over the field's terms, rewritten by its method,
/// or over its doc values (where the method is read and not used).
pub(crate) fn automaton_query(
    field: &str,
    lookup: Lookup,
    automaton: Automaton,
    binary: bool,
    method: RewriteMethod,
    text: Option<AutomatonText>,
) -> Query {
    let automaton = Arc::new(automaton);
    match lookup {
        Lookup::Terms if is_constant_score(method) => Query::Automaton { field: field.into(), automaton, binary, text },
        Lookup::Terms => Query::MultiTerm { field: field.into(), terms: TermSelector::Automaton { automaton, binary }, method },
        Lookup::DocValues(None) => doc_values_rewrite(field, DvMatcher::Automaton { automaton, binary, text }),
        Lookup::DocValues(split) => doc_values_query(field, DvMatcher::Automaton { automaton, binary, text: None }, split),
    }
}

/// WildcardQuery, PrefixQuery (the prefix and `*`), RegexpQuery (`/regexp/`)
/// and TermRangeQuery print their term's text, the field first unless it
/// is the default one (SharedAutomatonQuery.fieldPrefixed alike)
pub(crate) fn plain_text(text: impl Into<String>) -> Option<AutomatonText> {
    Some(AutomatonText::Plain(text.into().into()))
}

/// TermRangeQuery.toString's bounds: `*` for an open one, `\*` for the
/// bound `*`, brackets by inclusion
pub(crate) fn term_range_text(lower: Option<&[u8]>, upper: Option<&[u8]>, include_lower: bool, include_upper: bool) -> Option<AutomatonText> {
    let bound = |b: Option<&[u8]>| match b {
        None => "*".to_string(),
        Some(b) => match std::str::from_utf8(b) {
            Ok("*") => "\\*".to_string(),
            Ok(s) => s.to_string(),
            Err(_) => core_codec_lucene::weight_explain::bytes_ref_string(b),
        },
    };
    plain_text(format!(
        "{}{} TO {}{}",
        if include_lower { '[' } else { '{' },
        bound(lower),
        bound(upper),
        if include_upper { ']' } else { '}' }
    ))
}

/// The index.max_regex_length check of prefix and regexp queries (the
/// value's length in UTF-16 units).
fn check_length(kind: MultiTerm, value: &str, types: &FieldTypes) -> Result<(), DslError> {
    let max = types.limits().max_regex_length;
    let length = value.encode_utf16().count();
    if length <= max {
        return Ok(());
    }
    let what = match kind {
        MultiTerm::Regexp => "regex [",
        _ => "prefix [",
    };
    let query = match kind {
        MultiTerm::Regexp => "Regexp",
        _ => "Prefix",
    };
    Err(failed(format!(
        "The length of {what}{length}] used in the {query} Query request has exceeded the allowed maximum of [{max}]. \
         This maximum can be set by changing the [index.max_regex_length] index level setting."
    )))
}

/// doIndexMetadataRewrite, then doToQuery and the field type's factory.
pub(crate) fn to_query(p: &Parsed, types: &FieldTypes) -> Result<Query, DslError> {
    // getFieldType: a pass-through alias reaches its source field
    let field = types.resolve(p.field.as_str());
    if let Some(keyed) = types.flattened_key(field) {
        return keyed_query(p, keyed, types);
    }
    types.require_mapped(field)?;
    let unmapped = types.kind(field) == FieldKind::Unmapped;
    if let FieldKind::Runtime(ty) = types.kind(field) {
        return runtime_query(p, field, ty, types);
    }
    // PrefixQueryBuilder and WildcardQueryBuilder rewrite a constant
    // field's query (maybeRewriteBasedOnConstantFields) to match_all or
    // match_none, before any of the queries' own checks
    if types.is_constant(field) {
        match p.kind {
            MultiTerm::Prefix => return types.constant_query(field, &format!("{}*", p.value), p.case_insensitive),
            MultiTerm::Wildcard => return types.constant_query(field, &p.value, p.case_insensitive),
            MultiTerm::Regexp => {}
        }
    }
    match p.kind {
        MultiTerm::Prefix => {
            if unmapped {
                return Ok(Query::MatchNone);
            }
            check_length(p.kind, &p.value, types)?;
            let method = method_of(p)?;
            if let Some(q) = indexed_prefix_query(field, &p.value, p.case_insensitive, method, types)? {
                return Ok(q);
            }
            check_string_query(field, types, is_flattened, crate::dsl::expensive::prefix)?;
            let lookup = multi_term_lookup(p.kind, field, types)?;
            let value = crate::dsl::indexed_value_for_search(field, p.value.clone(), types);
            let q = match (lookup, p.case_insensitive) {
                // PrefixQuery: a binary automaton of the prefix's bytes
                (_, false) => {
                    let text = plain_text(format!("{value}*"));
                    automaton_query(field, lookup, ops::prefix_automaton(value.as_bytes()), true, method, text)
                }
                // CaseInsensitivePrefixQuery over the terms
                (Lookup::Terms, true) => {
                    let text = Some(AutomatonText::DefaultField { class: "CaseInsensitivePrefixQuery", text: value.as_str().into() });
                    automaton_query(field, lookup, case_insensitive_prefix(&value).map_err(automaton_error)?, false, method, text)
                }
                // StringScriptFieldPrefixQuery over the doc values
                (Lookup::DocValues(split), true) => doc_values_query(field, DvMatcher::StartsWithIgnoreCase(value), split),
            };
            from_values(field, types, q)
        }
        MultiTerm::Wildcard => {
            if unmapped {
                return Ok(Query::MatchNone);
            }
            let method = method_of(p)?;
            let lookup = multi_term_lookup(p.kind, field, types)?;
            check_string_query(field, types, |_| false, || crate::dsl::expensive::queries("wildcard"))?;
            // a keyword field's pattern goes through its search analyzer
            // (normalizeWildcardPattern); with the keyword analyzer that
            // leaves what the pattern matches as it is
            let pattern = match types.mapped(field).and_then(|m| m.keyword_search.as_deref()) {
                Some(a) => normalize_wildcard_pattern(&p.value, a),
                None => p.value.clone(),
            };
            let automaton = if p.case_insensitive {
                ops::wildcard_nfa(&pattern, ops::make_case_insensitive_char)
                    .and_then(|nfa| ops::determinize(nfa, DEFAULT_DETERMINIZE_WORK_LIMIT))
            } else {
                ops::wildcard_automaton(&pattern, DEFAULT_DETERMINIZE_WORK_LIMIT)
            };
            let automaton = automaton.map_err(automaton_error)?;
            let text = if p.case_insensitive {
                Some(AutomatonText::DefaultField { class: "CaseInsensitiveWildcardQuery", text: pattern.as_str().into() })
            } else {
                plain_text(pattern.clone())
            };
            from_values(field, types, automaton_query(field, lookup, automaton, false, method, text))
        }
        MultiTerm::Regexp => {
            check_length(p.kind, &p.value, types)?;
            let method = method_of(p)?;
            let match_flags = if p.case_insensitive { regexp::CASE_INSENSITIVE } else { 0 };
            // for BWC the irrelevant bits are masked, the deprecated
            // complement kept
            let syntax_flags = p.flags & (regexp::ALL | (p.flags & regexp::DEPRECATED_COMPLEMENT));
            check_string_query(field, types, is_flattened, || crate::dsl::expensive::queries("regexp"))?;
            let lookup = if unmapped { None } else { Some(multi_term_lookup(p.kind, field, types)?) };
            // StringFieldType.regexpQuery: the collapsed pattern through
            // indexedValueForSearch (a keyword field's normalizer)
            let pattern = crate::dsl::indexed_value_for_search(field, collapse_consecutive_quantifiers(&p.value), types);
            let automaton =
                regexp::regexp_automaton(&pattern, syntax_flags, match_flags, p.max_determinized_states).map_err(automaton_error)?;
            Ok(match lookup {
                // an AutomatonQuery over a field with no terms
                None => Query::MatchNone,
                Some(lookup) => from_values(field, types, automaton_query(field, lookup, automaton, false, method, plain_text(format!("/{pattern}/"))))?,
            })
        }
    }
}

/// KeywordScriptFieldType's prefix, wildcard and regexp queries
/// (StringScriptFieldPrefixQuery, StringScriptFieldWildcardQuery,
/// StringScriptFieldRegexpQuery); the other runtime types refuse them.
fn runtime_query(p: &Parsed, field: &str, ty: es_data::mapping::runtime::RuntimeType, types: &FieldTypes) -> Result<Query, DslError> {
    use crate::runtime_fields::{automaton_query as runtime_automaton, not_on_runtime, prefix_query};
    if p.kind != MultiTerm::Wildcard {
        check_length(p.kind, &p.value, types)?;
    }
    method_of(p)?;
    if ty != es_data::mapping::runtime::RuntimeType::Keyword {
        return Err(match p.kind {
            MultiTerm::Regexp => not_on_runtime("regexp", "keyword and text", field, types),
            _ => not_on_runtime(p.kind.name(), "keyword, text and wildcard", field, types),
        });
    }
    match p.kind {
        MultiTerm::Prefix => prefix_query(field, &p.value, p.case_insensitive, types),
        MultiTerm::Wildcard => {
            // AutomatonQueries.toWildcardByteRunAutomaton
            let automaton = if p.case_insensitive {
                ops::wildcard_nfa(&p.value, ops::make_case_insensitive_char)
                    .and_then(|nfa| ops::determinize(nfa, DEFAULT_DETERMINIZE_WORK_LIMIT))
            } else {
                ops::wildcard_automaton(&p.value, DEFAULT_DETERMINIZE_WORK_LIMIT)
            };
            let automaton = automaton.map_err(automaton_error)?;
            runtime_automaton(field, automaton, "StringScriptFieldWildcardQuery", p.value.clone(), types)
        }
        MultiTerm::Regexp => {
            if p.case_insensitive {
                // KeywordScriptFieldType.regexpQuery: matchFlags is
                // RegExp.ASCII_CASE_INSENSITIVE
                return Err(crate::dsl::to_query_failure(err(
                    "illegal_argument_exception",
                    format!("Match flags not yet implemented [{}]", regexp::CASE_INSENSITIVE),
                )));
            }
            let syntax_flags = p.flags & (regexp::ALL | (p.flags & regexp::DEPRECATED_COMPLEMENT));
            let automaton = regexp::regexp_automaton(&collapse_consecutive_quantifiers(&p.value), syntax_flags, 0, p.max_determinized_states)
                .map_err(automaton_error)?;
            runtime_automaton(field, automaton, "StringScriptFieldRegexpQuery", format!("/{}/", p.value), types)
        }
    }
}

/// The queries of a key of a flattened field: its prefix query; the
/// wildcard and regexp queries are refused once the builder has read the
/// rewrite method (and checked the pattern's length).
fn keyed_query(p: &Parsed, keyed: crate::flattened_query::KeyedField, types: &FieldTypes) -> Result<Query, DslError> {
    match p.kind {
        MultiTerm::Prefix => {
            check_length(p.kind, &p.value, types)?;
            let method = method_of(p)?;
            let q = keyed.prefix(&p.value, p.case_insensitive)?;
            if keyed.indexed && !is_constant_score(method) {
                return Err(unsupported(format!(
                    "[prefix] a [rewrite] of [{}] on a key of a flattened field is not supported yet",
                    p.rewrite.as_deref().unwrap_or_default()
                )));
            }
            Ok(q)
        }
        MultiTerm::Wildcard => {
            method_of(p)?;
            Err(crate::flattened_query::unsupported_on_keyed("wildcard"))
        }
        MultiTerm::Regexp => {
            check_length(p.kind, &p.value, types)?;
            method_of(p)?;
            Err(crate::flattened_query::unsupported_on_keyed("regexp"))
        }
    }
}

/// StringFieldType.normalizeWildcardPattern: each run of literal text (an
/// escaped character is literal) normalized as a whole, the `?` and `*`
/// operators kept, and any operator or backslash the normalizer made
/// escaped again.
pub(crate) fn normalize_wildcard_pattern(value: &str, normalizer: &es_data::analysis::NamedAnalyzer) -> String {
    fn append_normalized(out: &mut String, normalizer: &es_data::analysis::NamedAnalyzer, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        for c in normalizer.normalize(chunk).chars() {
            if matches!(c, '*' | '?' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    let mut out = String::with_capacity(value.len());
    let mut literal = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // (\\.): an escape (DOTALL: any character); a lone trailing
            // backslash is literal text
            '\\' if chars.peek().is_some() => literal.push(chars.next().expect("peeked")),
            // ([?*]+): the operators, verbatim
            '?' | '*' => {
                append_normalized(&mut out, normalizer, &literal);
                literal.clear();
                out.push(c);
                while let Some(&op) = chars.peek().filter(|&&n| n == '?' || n == '*') {
                    out.push(op);
                    chars.next();
                }
            }
            _ => literal.push(c),
        }
    }
    append_normalized(&mut out, normalizer, &literal);
    out
}

/// AutomatonQueries.caseInsensitivePrefix: each code point in either case,
/// then any string.
pub(crate) fn case_insensitive_prefix(s: &str) -> Result<Automaton, AutomatonError> {
    let mut list: Vec<Automaton> = s.chars().map(|c| ops::make_case_insensitive_char(c as i32)).collect();
    list.push(ops::make_any_string());
    ops::concatenate(&list.iter().collect::<Vec<_>>())
}

/// AutomatonQueries.collapseConsecutiveQuantifiers: a run of `+`, `*` and
/// `?` outside escapes, character classes and quoted strings becomes one
/// operator of the same language (the same operator, else `*`).
pub(crate) fn collapse_consecutive_quantifiers(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let (mut in_char_class, mut in_quoted_string, mut prev_was_quantifier) = (false, false, false);
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some() {
            out.push(c);
            out.push(chars.next().expect("peeked"));
            prev_was_quantifier = false;
        } else if in_quoted_string {
            out.push(c);
            in_quoted_string = c != '"';
            prev_was_quantifier = false;
        } else if in_char_class {
            out.push(c);
            in_char_class = c != ']';
            prev_was_quantifier = false;
        } else if c == '"' || c == '[' {
            out.push(c);
            in_quoted_string = c == '"';
            in_char_class = c == '[';
            prev_was_quantifier = false;
        } else if matches!(c, '+' | '*' | '?') {
            if prev_was_quantifier {
                let existing = out.pop().expect("a quantifier");
                out.push(if existing == c { c } else { '*' });
            } else {
                out.push(c);
                prev_was_quantifier = true;
            }
        } else {
            out.push(c);
            prev_was_quantifier = false;
        }
    }
    out
}

/// TermQueryBuilder.doToQuery with case_insensitive: the field type's
/// termQueryCaseInsensitive (an unmapped field was rewritten to match
/// nothing).
pub(crate) fn term_query_case_insensitive(field: &str, value: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    match types.kind(field) {
        FieldKind::Unmapped => Ok(Query::MatchNone),
        FieldKind::FlattenedKeyed => types.flattened_key(field).expect("a key").term_case_insensitive(&value_to_string(value)?),
        FieldKind::Keyword | FieldKind::Text => {
            let text = crate::dsl::indexed_value_for_search(field, value_to_string(value)?, types);
            Ok(match field_lookup(field, types)? {
                // TermBasedFieldType: an empty value is a plain term query
                Lookup::Terms if text.is_empty() => Query::Term { field: field.into(), term: Vec::new() },
                Lookup::Terms => case_insensitive_term(field, &text),
                // StringScriptFieldTermQuery: String.equalsIgnoreCase
                Lookup::DocValues(split) => doc_values_query(field, DvMatcher::EqualsIgnoreCase(text), split),
            })
        }
        // TermBasedFieldType over the indexed value, T or F
        FieldKind::Boolean if types.mapped(field).is_none_or(|m| m.indexed) => {
            match crate::dsl::term_query(field, value, types)? {
                Query::Term { term, .. } => Ok(case_insensitive_term(field, &String::from_utf8_lossy(&term))),
                other => Ok(other),
            }
        }
        // IdFieldMapper's AbstractIdFieldType keeps TermBasedFieldType's:
        // the automaton runs over the value's UTF-8, not Uid.encodeId of it,
        // so it meets only the terms of base64 ids that decode to those
        // bytes; an empty value is the plain (failing) ids term query
        FieldKind::Id => {
            let text = value_to_string(value)?;
            if text.is_empty() {
                return crate::dsl::term_query(field, value, types);
            }
            Ok(case_insensitive_term(field, &text))
        }
        // ConstantFieldType.termQueryCaseInsensitive
        FieldKind::Unsupported if types.is_constant(field) => types.constant_query(field, &value_to_string(value)?, true),
        // KeywordScriptFieldType.termQueryCaseInsensitive; the other
        // runtime types keep MappedFieldType's refusal
        FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::Keyword) => {
            crate::runtime_fields::term_query(field, value, true, types).map_err(crate::dsl::to_query_failure)
        }
        FieldKind::Runtime(ty) => Err(err(
            "query_shard_exception",
            format!("[{field}] field which is of type [{}], does not support case insensitive term queries", ty.name()),
        )),
        _ => {
            let mapped = types.mapped(field);
            match mapped.map(|m| (m.type_name, m.indexed)) {
                // TermBasedFieldType.failIfNotIndexed
                Some(("boolean", false)) => Err(failed(format!("Cannot search on field [{field}] since it is not indexed."))),
                Some((t, _)) if t != "boolean" && NON_STRING_TYPES.contains(&t) => Err(err(
                    "query_shard_exception",
                    format!("[{field}] field which is of type [{t}], does not support case insensitive term queries"),
                )),
                _ => Err(unsupported(format!(
                    "case insensitive [term] queries on field [{field}] of this type are not supported yet"
                ))),
            }
        }
    }
}

/// CaseInsensitiveTermQuery: Automata.makeCaseInsensitiveString of the term.
fn case_insensitive_term(field: &str, text: &str) -> Query {
    let code_points: Vec<i32> = text.chars().map(|c| c as i32).collect();
    Query::Automaton {
        field: field.into(),
        automaton: Arc::new(ops::make_case_insensitive_string(&code_points)),
        binary: false,
        text: Some(AutomatonText::Wrapped { class: "CaseInsensitiveTermQuery", text: text.into() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_patterns_normalize_their_literal_runs() {
        let Some(lowercase) = es_data::analysis::IndexAnalyzers::none().keyword_normalizer(Some("lowercase")) else {
            panic!("the built-in lowercase normalizer");
        };
        let n = |p: &str| normalize_wildcard_pattern(p, &lowercase);
        assert_eq!(n("F?o Ba*"), "f?o ba*");
        assert_eq!(n("**?A"), "**?a");
        // an escape is literal: the operator it escapes is escaped again,
        // another character loses its backslash
        assert_eq!(n("A\\*B*"), "a\\*b*");
        assert_eq!(n("C\\Eme"), "ceme");
        // a lone trailing backslash is literal text, escaped again
        assert_eq!(n("X\\"), "x\\\\");
        assert_eq!(n(""), "");
    }
    use serde_json::json;

    #[test]
    fn quantifier_runs_collapse() {
        assert_eq!(collapse_consecutive_quantifiers("a+++b**?c?+"), "a+b*c*");
        assert_eq!(collapse_consecutive_quantifiers("[+*?]+\"++\"\\++"), "[+*?]+\"++\"\\++");
        assert_eq!(collapse_consecutive_quantifiers("a?*"), "a*");
    }

    #[test]
    fn flags_resolve() {
        assert_eq!(resolve_flags(None).unwrap(), 0xff);
        assert_eq!(resolve_flags(Some("")).unwrap(), 0xff);
        assert_eq!(resolve_flags(Some("intersection|complement")).unwrap(), 0x10001);
        assert_eq!(resolve_flags(Some("NONE||EMPTY")).unwrap(), 4);
        assert_eq!(resolve_flags(Some("EMPTY|ALL")).unwrap(), 0x100ff);
        assert_eq!(resolve_flags(Some("EMPTY|foo")).unwrap_err().reason, "Unknown regexp flag [foo]");
    }

    #[test]
    fn rewrite_methods_parse() {
        assert_eq!(rewrite_method("constant_score_blended").unwrap(), RewriteMethod::ConstantScoreBlended);
        assert_eq!(rewrite_method("constant_score").unwrap(), RewriteMethod::ConstantScore);
        assert_eq!(rewrite_method("top_terms_boost_10").unwrap(), RewriteMethod::TopTermsBoost(10));
        assert_eq!(rewrite_method("top_terms_blended_freqs_3").unwrap(), RewriteMethod::TopTermsBlendedFreqs(3));
        assert_eq!(rewrite_method("foo5").unwrap_err().reason, "failed to create query: Failed to parse rewrite_method [foo5]");
        assert_eq!(rewrite_method("top_terms_5x").unwrap_err().reason, "failed to create query: For input string: \"5x\"");
        assert_eq!(rewrite_method("x").unwrap_err().reason, "failed to create query: Failed to parse rewrite_method [x]");
    }

    #[test]
    fn parse_forms_and_errors() {
        let p = parse(MultiTerm::Prefix, &json!({"k": "ab"})).unwrap();
        assert_eq!((p.field.as_str(), p.value.as_str()), ("k", "ab"));
        let p = parse(MultiTerm::Wildcard, &json!({"k": {"wildcard": "a*", "case_insensitive": "true", "boost": 2}})).unwrap();
        assert!(p.case_insensitive && p.boost == 2.0 && p.value == "a*");
        let p = parse(MultiTerm::Regexp, &json!({"k": {"value": "a.*", "flags": "", "max_determinized_states": "20"}})).unwrap();
        assert_eq!((p.flags, p.max_determinized_states), (0xff, 20));
        let e = |kind, body| parse(kind, &body).unwrap_err();
        assert_eq!(e(MultiTerm::Prefix, json!({"k": {"foo": 1}})).reason, "[prefix] query does not support [foo]");
        assert_eq!(e(MultiTerm::Prefix, json!({"k": null})).reason, "value cannot be null");
        assert_eq!(e(MultiTerm::Prefix, json!({})).reason, "field name is null or empty");
        assert_eq!(
            e(MultiTerm::Regexp, json!({"a": "x", "b": "y"})).reason,
            "[regexp] query doesn't support multiple fields, found [a] and [b]"
        );
        assert_eq!(
            e(MultiTerm::Wildcard, json!({"k": {"value": "a", "case_insensitive": "yes"}})).reason,
            "Failed to parse value [yes] as only [true] or [false] are allowed."
        );
        assert_eq!(e(MultiTerm::Prefix, json!({"k": {"value": "x"}, "boost": 2})).kind, "parsing_exception");
    }
}
