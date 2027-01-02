// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/{MatchQueryBuilder,
//   MatchPhraseQueryBuilder,MatchPhrasePrefixQueryBuilder,
//   MatchBoolPrefixQueryBuilder,FuzzyQueryBuilder,Operator}.java
//   (fromXContent, the setters' checks, doToQuery, doRewrite)
//   server/src/main/java/org/elasticsearch/index/mapper/{MappedFieldType,
//   StringFieldType,KeywordFieldMapper}.java (fuzzyQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/{TextFieldMapper,
//   TextFamilyFieldType}.java (termQuery, prefixQuery of a text field that
//   indexes nothing: failIfNotIndexedNorDocValuesFallback)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//   (answersPositionsFromValues)
//   server/src/main/java/org/elasticsearch/lucene/search/FuzzyQueries.java (create)
//   server/src/main/java/org/elasticsearch/index/mapper/UnsearchableFieldType.java (TextSearchInfo.NONE)
//
// The match, match_phrase, match_phrase_prefix, match_bool_prefix and
// fuzzy queries: their
// bodies read as the builders' fromXContent reads them (a field holding
// either the value or its options), checked as their setters check them,
// then built into Lucene queries through MatchQueryParser (match_query.rs)
// or the field type's fuzzy query.
//
// A match or match_phrase query whose analyzer is a KeywordAnalyzer is
// rewritten by Elasticsearch into a term query (doIndexMetadataRewrite):
// the same TermQuery MatchQueryParser makes of the one token that analyzer
// gives, so that rewrite is not a separate path here.
//
// Not modeled: the request circuit breaker's accounting of fuzzy queries
// (FuzzyQueries.estimateBytes); the location of a parser's failures (DIVERGENCES D-0001):
// a value that is an array, which the parser fails on with its location,
// answers unsupported_query_exception.

use core_codec_lucene::levenshtein;
use core_codec_lucene::search::{DvMatcher, Query, RewriteMethod, TermSelector};
use es_data::analysis::Resolved;
use serde_json::Value;

use crate::dsl::{
    boost_value, check_boost, err, name_text, operator_from_string, term_query, to_query_failure, unsupported, value_to_string,
    DslError, FieldKind, FieldTypes,
};
use crate::fuzziness::Fuzziness;
use crate::match_query::{Analysis, FuzzyOptions, MatchField, MatchQueryParser, MatchType, ZeroTermsQuery};
use crate::multi_term::{boolean_value, failed, field_lookup, int_value, rewrite_method, text_or_null, Lookup};

/// FuzzyQuery.defaultPrefixLength, defaultMaxExpansions,
/// defaultTranspositions
const DEFAULT_PREFIX_LENGTH: i32 = levenshtein::FUZZY_DEFAULT_PREFIX_LENGTH;
const DEFAULT_MAX_EXPANSIONS: i32 = levenshtein::FUZZY_DEFAULT_MAX_EXPANSIONS;
const DEFAULT_TRANSPOSITIONS: bool = levenshtein::FUZZY_DEFAULT_TRANSPOSITIONS;

pub(crate) fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

pub(crate) fn illegal(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

/// The token a value starts with, as XContentParser.Token names it.
pub(crate) fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

/// The loop every builder's fromXContent runs: each field of the body,
/// an object of options (each option a value, handed to `option` in
/// document order) or the value itself; a second field fails. The field
/// and the value given directly (null: none) come back.
fn read_body<'a>(
    name: &str,
    body: &'a Value,
    mut option: impl FnMut(&'a str, &'a Value) -> Result<(), DslError>,
) -> Result<(Option<&'a str>, Option<&'a Value>), DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{name}] query malformed, no start_object after query name")))?;
    let mut field: Option<&'a str> = None;
    let mut value = None;
    for (key, v) in obj {
        // throwParsingExceptionOnMultipleFields
        if let Some(prev) = field {
            return Err(parsing(format!("[{name}] query doesn't support multiple fields, found [{prev}] and [{key}]")));
        }
        field = Some(key.as_str());
        match v {
            Value::Object(options) => {
                for (k, ov) in options {
                    if matches!(ov, Value::Object(_) | Value::Array(_)) {
                        return Err(parsing(format!("[{name}] unknown token [{}] after [{k}]", token_name(ov))));
                    }
                    option(k.as_str(), ov)?;
                }
            }
            Value::Array(_) => return Err(unsupported(format!("[{name}] a value of [{key}] that is an array is not supported yet"))),
            Value::Null => value = None,
            v => value = Some(v),
        }
    }
    Ok((field, value))
}

/// parser.objectText() of an option: the value, None for null.
pub(crate) fn object_text(v: &Value) -> Option<&Value> {
    (!v.is_null()).then_some(v)
}

/// parser.text() of an option.
pub(crate) fn text(name: &str, key: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => value_to_string(v),
        other => Err(unsupported(format!("[{name}] a [{key}] of [{other}] is not supported yet"))),
    }
}

/// The zero_terms_query option: none or all, either case.
pub(crate) fn zero_terms_query(name: &str, key: &str, v: &Value) -> Result<ZeroTermsQuery, DslError> {
    let value = text(name, key, v)?;
    if value.eq_ignore_ascii_case("none") {
        Ok(ZeroTermsQuery::None)
    } else if value.eq_ignore_ascii_case("all") {
        Ok(ZeroTermsQuery::All)
    } else {
        Err(parsing(format!("Unsupported zero_terms_query value [{value}]")))
    }
}

/// The options of a match or match_bool_prefix query (match_bool_prefix
/// takes no lenient, zero_terms_query or auto_generate_synonyms_phrase_query).
#[derive(Debug, Clone)]
struct MatchOptions<'a> {
    field: &'a str,
    value: &'a Value,
    analyzer: Option<String>,
    boost: f32,
    name: Option<String>,
    must: bool,
    minimum_should_match: Option<String>,
    fuzziness: Option<Fuzziness>,
    prefix_length: i32,
    max_expansions: i32,
    transpositions: bool,
    fuzzy_rewrite: Option<String>,
    lenient: bool,
    zero_terms_query: ZeroTermsQuery,
    auto_generate_synonyms_phrase_query: bool,
}

/// MatchQueryBuilder.fromXContent, then its setters.
fn parse_match(body: &Value) -> Result<MatchOptions<'_>, DslError> {
    const NAME: &str = "match";
    let mut value = None;
    let mut analyzer = None;
    let mut boost = 1.0f32;
    let mut fuzziness = None;
    let mut prefix_length = DEFAULT_PREFIX_LENGTH;
    let mut max_expansions = DEFAULT_MAX_EXPANSIONS;
    let mut must = false;
    let mut minimum_should_match = None;
    let mut fuzzy_rewrite = None;
    let mut transpositions = DEFAULT_TRANSPOSITIONS;
    let mut lenient = false;
    let mut zero_terms = ZeroTermsQuery::None;
    let mut auto_generate = true;
    let mut name = None;
    let (field, direct) = read_body(NAME, body, |k, v| {
        match k {
            "query" => value = object_text(v),
            "analyzer" => analyzer = Some(text(NAME, k, v)?),
            "boost" => boost = boost_value(NAME, v)?,
            "fuzziness" => fuzziness = Some(Fuzziness::parse(NAME, v)?),
            "prefix_length" => prefix_length = int_value(NAME, k, v)?,
            "max_expansions" => max_expansions = int_value(NAME, k, v)?,
            "operator" => must = operator_from_string(v)? == "and",
            "minimum_should_match" => minimum_should_match = text_or_null(NAME, k, v)?,
            "fuzzy_rewrite" => fuzzy_rewrite = text_or_null(NAME, k, v)?,
            "fuzzy_transpositions" => transpositions = boolean_value(NAME, k, v)?,
            "lenient" => lenient = boolean_value(NAME, k, v)?,
            "zero_terms_query" => zero_terms = zero_terms_query(NAME, k, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            "auto_generate_synonyms_phrase_query" => auto_generate = boolean_value(NAME, k, v)?,
            _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
        }
        Ok(())
    })?;
    let value = direct.or(value).ok_or_else(|| parsing("No text specified for text query"))?;
    let field = field.expect("a value comes with its field");
    // the setters, in the order fromXContent calls them
    if prefix_length < 0 {
        return Err(illegal("[match] requires prefix length to be non-negative."));
    }
    if max_expansions <= 0 {
        return Err(illegal("[match] requires maxExpansions to be positive."));
    }
    check_boost(NAME, body, boost)?;
    Ok(MatchOptions {
        field,
        value,
        analyzer,
        boost,
        name,
        must,
        minimum_should_match,
        fuzziness,
        prefix_length,
        max_expansions,
        transpositions,
        fuzzy_rewrite,
        lenient,
        zero_terms_query: zero_terms,
        auto_generate_synonyms_phrase_query: auto_generate,
    })
}

/// MatchBoolPrefixQueryBuilder.fromXContent, then its constructor and
/// setters.
fn parse_match_bool_prefix(body: &Value) -> Result<MatchOptions<'_>, DslError> {
    const NAME: &str = "match_bool_prefix";
    let mut value = None;
    let mut analyzer = None;
    let mut boost = 1.0f32;
    let mut fuzziness = None;
    let mut prefix_length = DEFAULT_PREFIX_LENGTH;
    let mut max_expansions = DEFAULT_MAX_EXPANSIONS;
    let mut must = false;
    let mut minimum_should_match = None;
    let mut fuzzy_rewrite = None;
    let mut transpositions = DEFAULT_TRANSPOSITIONS;
    let mut name = None;
    let (field, direct) = read_body(NAME, body, |k, v| {
        match k {
            "query" => value = object_text(v),
            "analyzer" => analyzer = Some(text(NAME, k, v)?),
            "operator" => must = operator_from_string(v)? == "and",
            "minimum_should_match" => minimum_should_match = text_or_null(NAME, k, v)?,
            "fuzziness" => fuzziness = Some(Fuzziness::parse(NAME, v)?),
            "prefix_length" => prefix_length = int_value(NAME, k, v)?,
            "max_expansions" => max_expansions = int_value(NAME, k, v)?,
            "fuzzy_transpositions" => transpositions = boolean_value(NAME, k, v)?,
            "fuzzy_rewrite" => fuzzy_rewrite = text_or_null(NAME, k, v)?,
            "boost" => boost = boost_value(NAME, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
        }
        Ok(())
    })?;
    let value = direct.or(value);
    // the constructor
    let field = match field {
        Some(f) if !f.is_empty() => f,
        _ => return Err(illegal("[match_bool_prefix] requires fieldName")),
    };
    let value = value.ok_or_else(|| illegal("[match_bool_prefix] requires query value"))?;
    // the setters: the boost before the fuzzy options
    check_boost(NAME, body, boost)?;
    if prefix_length < 0 {
        return Err(illegal("[match_bool_prefix] requires prefix length to be non-negative."));
    }
    if max_expansions <= 0 {
        return Err(illegal("[match_bool_prefix] requires maxExpansions to be positive."));
    }
    Ok(MatchOptions {
        field,
        value,
        analyzer,
        boost,
        name,
        must,
        minimum_should_match,
        fuzziness,
        prefix_length,
        max_expansions,
        transpositions,
        fuzzy_rewrite,
        lenient: false,
        zero_terms_query: ZeroTermsQuery::None,
        auto_generate_synonyms_phrase_query: true,
    })
}

/// The options of a match_phrase query.
struct PhraseOptions<'a> {
    field: &'a str,
    value: &'a Value,
    analyzer: Option<String>,
    boost: f32,
    name: Option<String>,
    slop: i32,
    zero_terms_query: ZeroTermsQuery,
}

/// MatchPhraseQueryBuilder.fromXContent, then its constructor and setters.
fn parse_match_phrase(body: &Value) -> Result<PhraseOptions<'_>, DslError> {
    const NAME: &str = "match_phrase";
    let mut value = None;
    let mut analyzer = None;
    let mut boost = 1.0f32;
    let mut slop = 0;
    let mut zero_terms = ZeroTermsQuery::None;
    let mut name = None;
    let (field, direct) = read_body(NAME, body, |k, v| {
        match k {
            "query" => value = object_text(v),
            "analyzer" => analyzer = Some(text(NAME, k, v)?),
            "boost" => boost = boost_value(NAME, v)?,
            "slop" => slop = int_value(NAME, k, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            "zero_terms_query" => zero_terms = zero_terms_query(NAME, k, v)?,
            _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
        }
        Ok(())
    })?;
    let value = direct.or(value);
    let field = match field {
        Some(f) if !f.is_empty() => f,
        _ => return Err(illegal("[match_phrase] requires fieldName")),
    };
    let value = value.ok_or_else(|| illegal("[match_phrase] requires query value"))?;
    if slop < 0 {
        return Err(illegal("No negative slop allowed."));
    }
    check_boost(NAME, body, boost)?;
    Ok(PhraseOptions { field, value, analyzer, boost, name, slop, zero_terms_query: zero_terms })
}

/// The options of a match_phrase_prefix query.
struct PhrasePrefixOptions<'a> {
    field: &'a str,
    value: &'a Value,
    analyzer: Option<String>,
    boost: f32,
    name: Option<String>,
    slop: i32,
    max_expansions: i32,
    zero_terms_query: ZeroTermsQuery,
}

/// MatchPhrasePrefixQueryBuilder.fromXContent, then its constructor and
/// setters (analyzer, slop, maxExpansions, queryName, boost,
/// zeroTermsQuery).
fn parse_match_phrase_prefix(body: &Value) -> Result<PhrasePrefixOptions<'_>, DslError> {
    const NAME: &str = "match_phrase_prefix";
    let mut value = None;
    let mut analyzer = None;
    let mut boost = 1.0f32;
    let mut slop = 0;
    let mut max_expansions = DEFAULT_MAX_EXPANSIONS;
    let mut zero_terms = ZeroTermsQuery::None;
    let mut name = None;
    let (field, direct) = read_body(NAME, body, |k, v| {
        match k {
            "query" => value = object_text(v),
            "analyzer" => analyzer = Some(text(NAME, k, v)?),
            "boost" => boost = boost_value(NAME, v)?,
            "slop" => slop = int_value(NAME, k, v)?,
            "max_expansions" => max_expansions = int_value(NAME, k, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            "zero_terms_query" => zero_terms = zero_terms_query(NAME, k, v)?,
            _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
        }
        Ok(())
    })?;
    let value = direct.or(value);
    // the constructor refuses only a null field name
    let field = field.ok_or_else(|| illegal("[match_phrase_prefix] requires fieldName"))?;
    let value = value.ok_or_else(|| illegal("[match_phrase_prefix] requires query value"))?;
    if slop < 0 {
        return Err(illegal("No negative slop allowed."));
    }
    if max_expansions < 0 {
        return Err(illegal("No negative maxExpansions allowed."));
    }
    check_boost(NAME, body, boost)?;
    Ok(PhrasePrefixOptions { field, value, analyzer, boost, name, slop, max_expansions, zero_terms_query: zero_terms })
}

/// doToQuery's check of the analyzer a query names (a
/// QueryShardException), and the analyzer.
pub(crate) fn named_analyzer(
    query: &str,
    analyzer: &Option<String>,
    types: &FieldTypes,
) -> Result<Option<std::sync::Arc<es_data::analysis::NamedAnalyzer>>, DslError> {
    let Some(name) = analyzer else { return Ok(None) };
    match types.analyzers().get(name) {
        Resolved::Found(a) => Ok(Some(a)),
        Resolved::Missing => Err(err("query_shard_exception", format!("[{query}] analyzer [{name}] not found"))),
        Resolved::NotSupported(_) => Err(unsupported(format!("[{query}] the analyzer [{name}] is not supported yet"))),
    }
}

/// QueryParsers.parseRewriteMethod with no default: None when no method
/// is named (an IllegalArgumentException SearchExecutionContext.toQuery
/// wraps when the name is not one).
pub(crate) fn fuzzy_rewrite_method(rewrite: &Option<String>) -> Result<Option<RewriteMethod>, DslError> {
    rewrite.as_deref().map(rewrite_method).transpose()
}

/// A mapped field as MatchQueryParser sees its type.
pub(crate) struct MappedType<'a> {
    field: &'a str,
    types: &'a FieldTypes<'a>,
    kind: FieldKind,
    type_name: &'a str,
    has_positions: bool,
    /// MappedFieldType.name: a flattened key's type is its root's
    /// `_keyed` field
    type_field_name: String,
    /// A text field that indexes no terms and keeps no values to read
    /// (its analyzers ported): a TextFieldType whose term and prefix
    /// queries fail in failIfNotIndexedNorDocValuesFallback, whose phrases
    /// fail for want of positions (a match_only_text field's in
    /// failIfNotIndexedForPhraseQueries).
    unindexed_text: bool,
}

/// A text or match_only_text field that indexes nothing and keeps no doc
/// values (outside a strictly columnar index, which cz refuses, it has no
/// values a query could read instead: TextFieldType.answersFromValues,
/// MatchOnlyTextFieldType.answersTextQueryFromValues).
pub(crate) fn is_unindexed_text(field: &str, types: &FieldTypes) -> bool {
    types.kind(field) == FieldKind::Unsupported
        && types.mapped(field).is_some_and(|m| {
            (m.type_name == "text" || m.match_only_text) && !m.indexed && !m.doc_values && m.search_named.is_some()
        })
}

/// The types whose TextSearchInfo is NONE, of those mapped here.
const NO_TEXT_SEARCH: &[&str] = &["binary", "geo_point", "dense_vector", crate::lookup_fields::TYPE];

/// A field whose TextSearchInfo is NONE: it searches no text.
pub(crate) fn no_text_search(field: &str, types: &FieldTypes) -> bool {
    types.kind(field) == FieldKind::Unsupported && types.mapped(field).is_some_and(|m| NO_TEXT_SEARCH.contains(&m.type_name))
}

impl<'a> MappedType<'a> {
    pub(crate) fn new(field: &'a str, types: &'a FieldTypes<'a>) -> Self {
        let kind = types.kind(field);
        let mapped = types.mapped(field);
        let type_name = match kind {
            FieldKind::Id => "_id",
            FieldKind::FlattenedKeyed => "flattened",
            // SeqNoFieldMapper.UNSEARCHABLE
            _ if types.unsearchable(field).is_some() => "_seq_no",
            _ => mapped.map_or("", |m| m.type_name),
        };
        let has_positions = kind == FieldKind::Text && mapped.is_some_and(|m| m.has_positions);
        let unindexed_text = is_unindexed_text(field, types);
        let type_field_name = match types.flattened_key(field) {
            Some(k) if kind == FieldKind::FlattenedKeyed => format!("{}._keyed", k.root),
            _ => field.to_string(),
        };
        MappedType { field, types, kind, type_name, has_positions, type_field_name, unindexed_text }
    }

    /// getAnalyzer (the analyzer the query names, else the field's search
    /// or search quote analyzer) applied to the value, after the check for
    /// a field that searches no text.
    fn analysis(&self, kind: MatchType, named: Option<&es_data::analysis::NamedAnalyzer>, value: &str) -> Analysis {
        // UnsearchableFieldType's TextSearchInfo.NONE
        // (and Murmur3FieldType's, MappedFieldType.getTextSearchInfo)
        if self.kind == FieldKind::Unsupported && NO_TEXT_SEARCH.contains(&self.type_name)
            || self.types.unsearchable(self.field).is_some()
            || self.types.is_murmur3(self.field)
        {
            return Analysis::NoText;
        }
        if let Some(a) = named {
            return Analysis::Analyzed(a.analyze(value), !a.disables_graph());
        }
        match self.kind {
            _ if self.unindexed_text => {
                let m = self.types.mapped(self.field).expect("a text field is mapped");
                let (a, disables) = if kind.quoted() {
                    (&m.search_quote_analyzer, m.quote_disables_graph)
                } else {
                    (&m.search_analyzer, m.search_disables_graph)
                };
                Analysis::Analyzed(a.analyze(value), !disables)
            }
            FieldKind::Text => {
                let m = self.types.mapped(self.field).expect("a text field is mapped");
                let (a, disables) = if kind.quoted() {
                    (&m.search_quote_analyzer, m.quote_disables_graph)
                } else {
                    (&m.search_analyzer, m.search_disables_graph)
                };
                Analysis::Analyzed(a.analyze(value), !disables)
            }
            // a keyword field's normalizer or whitespace analyzer; a key
            // searches with its root's
            FieldKind::Keyword | FieldKind::FlattenedKeyed => {
                let m = self.types.mapped(self.field).or_else(|| self.types.flattened_key(self.field).and_then(|k| self.types.mapped(k.root)));
                let a = m.and_then(|m| if kind.quoted() { m.keyword_quote.clone() } else { m.keyword_search.clone() });
                match a {
                    Some(a) => Analysis::Analyzed(a.analyze(value), !a.disables_graph()),
                    None => Analysis::KeywordAnalyzer,
                }
            }
            _ => Analysis::KeywordAnalyzer,
        }
    }
}

impl MatchField for MappedType<'_> {
    fn name(&self) -> &str {
        self.field
    }

    fn type_name(&self) -> &str {
        self.type_name
    }

    fn type_field_name(&self) -> &str {
        &self.type_field_name
    }

    fn has_positions(&self) -> bool {
        self.has_positions
    }

    fn positions_from_values(&self) -> crate::match_query::PositionsFromValues {
        use crate::match_query::PositionsFromValues;
        match self.types.mapped(self.field).filter(|_| self.kind == FieldKind::Text || self.unindexed_text) {
            Some(m) if m.values.is_some() => PositionsFromValues::Scan(m.values.clone().expect("values")),
            Some(m) => match &m.phrase_values {
                Some(p) => match p.values(self.field) {
                    Ok(values) => PositionsFromValues::Scan(values.clone()),
                    Err(e) => PositionsFromValues::Fails(e),
                },
                None if m.positions_from_values => match &m.positions_values {
                    Some(values) => PositionsFromValues::Indexed(values.clone()),
                    None => PositionsFromValues::No,
                },
                None if m.match_only_text && !m.indexed => PositionsFromValues::Refused,
                None => PositionsFromValues::No,
            },
            _ => PositionsFromValues::No,
        }
    }

    fn is_text_or_keyword(&self) -> bool {
        self.is_text() || (self.kind == FieldKind::Keyword && self.type_name != "flattened")
    }

    /// (a search_as_you_type prefix field is a StringFieldType without
    /// phrases)
    fn is_text(&self) -> bool {
        (self.kind == FieldKind::Text || self.unindexed_text) && !matches!(self.sayt(), Some(crate::dsl::SaytField::Prefix { .. }))
    }

    fn sayt(&self) -> Option<&crate::dsl::SaytField> {
        self.types.mapped(self.field).and_then(|m| m.sayt.as_ref())
    }

    fn index_prefixes(&self) -> Option<(i32, i32)> {
        self.types.mapped(self.field).filter(|_| self.kind == FieldKind::Text).and_then(|m| m.index_prefixes)
    }

    fn index_phrases(&self) -> bool {
        self.types.mapped(self.field).is_some_and(|m| self.kind == FieldKind::Text && m.index_phrases)
    }

    fn term_query(&self, term: &str) -> Result<Query, DslError> {
        if self.unindexed_text {
            return Err(not_indexed_nor_doc_values(self.field));
        }
        term_query(self.field, &Value::String(term.to_string()), self.types)
    }

    fn fuzzy_query(&self, term: &str, fuzzy: &FuzzyOptions) -> Result<Query, DslError> {
        fuzzy_field_query(self.field, term, fuzzy, self.types)
    }

    fn prefix_query(&self, term: &str) -> Result<Query, DslError> {
        if self.unindexed_text {
            return Err(not_indexed_nor_doc_values(self.field));
        }
        crate::multi_term::field_prefix_query(self.field, term, self.types)
    }
}

/// MappedFieldType.failIfNotIndexedNorDocValuesFallback.
pub(crate) fn not_indexed_nor_doc_values(field: &str) -> DslError {
    failed(format!("Cannot search on field [{field}] since it is not indexed nor has doc values."))
}

/// MatchQueryParser.parse for a field: an unmapped one matches nothing
/// (newUnmappedFieldQuery); none when the analysis gives no token and the
/// zero terms option is null.
pub(crate) fn parse_field(
    parser: &MatchQueryParser,
    kind: MatchType,
    field: &str,
    named: Option<&es_data::analysis::NamedAnalyzer>,
    value: &Value,
    types: &FieldTypes,
) -> Result<Option<Query>, DslError> {
    // getFieldType: a pass-through alias reaches its source field
    let field = types.resolve(field);
    if types.kind(field) == FieldKind::Unmapped {
        return Ok(Some(Query::MatchNone));
    }
    let value = value_to_string(value)?;
    let mapped = MappedType::new(field, types);
    let analysis = mapped.analysis(kind, named, &value);
    parser.parse(kind, &mapped, analysis, &value)
}

/// The query of a match builder, whose zero terms option (none or all)
/// always gives one.
fn built(q: Option<Query>) -> Query {
    q.expect("the none and all options give a query")
}

/// The fuzzy options a match or match_bool_prefix query gives its parser.
fn fuzzy_options(o: &MatchOptions, rewrite: Option<RewriteMethod>) -> Option<FuzzyOptions> {
    o.fuzziness.map(|fuzziness| FuzzyOptions {
        fuzziness,
        prefix_length: o.prefix_length,
        max_expansions: o.max_expansions,
        transpositions: o.transpositions,
        rewrite,
    })
}

/// MatchQueryBuilder / MatchBoolPrefixQueryBuilder.doToQuery: the query,
/// the minimum should match applied to it.
fn match_to_query(o: &MatchOptions, kind: MatchType, types: &FieldTypes) -> Result<Query, DslError> {
    let named = named_analyzer(kind.query_name(), &o.analyzer, types)?;
    let rewrite = fuzzy_rewrite_method(&o.fuzzy_rewrite).map_err(to_query_failure)?;
    let parser = MatchQueryParser {
        must: o.must,
        phrase_slop: 0,
        max_expansions: o.max_expansions,
        fuzzy: fuzzy_options(o, rewrite),
        lenient: o.lenient,
        zero_terms_query: o.zero_terms_query,
        auto_generate_synonyms_phrase_query: o.auto_generate_synonyms_phrase_query,
    };
    let q = parse_field(&parser, kind, o.field, named.as_deref(), o.value, types).map_err(to_query_failure)?;
    crate::queries::maybe_apply_minimum_should_match(built(q), o.minimum_should_match.as_deref()).map_err(to_query_failure)
}

/// A match query: the query (boosted) and its name.
pub(crate) fn match_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let o = parse_match(body)?;
    types.require_mapped(o.field)?;
    let q = match_to_query(&o, MatchType::Boolean, types)?;
    Ok((Query::boosted(q, o.boost), o.name))
}

/// A match_bool_prefix query: the query (boosted) and its name.
pub(crate) fn match_bool_prefix_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let o = parse_match_bool_prefix(body)?;
    types.require_mapped(o.field)?;
    let q = match_to_query(&o, MatchType::BooleanPrefix, types)?;
    Ok((Query::boosted(q, o.boost), o.name))
}

/// A match_phrase query (MatchPhraseQueryBuilder.doToQuery): the query
/// (boosted) and its name.
pub(crate) fn match_phrase_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let o = parse_match_phrase(body)?;
    let named = named_analyzer("match_phrase", &o.analyzer, types)?;
    types.require_mapped(o.field)?;
    let parser = MatchQueryParser { phrase_slop: o.slop, zero_terms_query: o.zero_terms_query, ..MatchQueryParser::default() };
    let q = parse_field(&parser, MatchType::Phrase, o.field, named.as_deref(), o.value, types).map_err(to_query_failure)?;
    Ok((Query::boosted(built(q), o.boost), o.name))
}

/// A match_phrase_prefix query: the query (boosted) and its name.
pub(crate) fn match_phrase_prefix_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let o = parse_match_phrase_prefix(body)?;
    let named = named_analyzer("match_phrase_prefix", &o.analyzer, types)?;
    types.require_mapped(o.field)?;
    let parser = MatchQueryParser {
        phrase_slop: o.slop,
        max_expansions: o.max_expansions,
        zero_terms_query: o.zero_terms_query,
        ..MatchQueryParser::default()
    };
    let q = parse_field(&parser, MatchType::PhrasePrefix, o.field, named.as_deref(), o.value, types).map_err(to_query_failure)?;
    Ok((Query::boosted(built(q), o.boost), o.name))
}

// ---------------- fuzzy ----------------

/// The options of a fuzzy query.
struct FuzzyQueryOptions<'a> {
    field: &'a str,
    value: &'a Value,
    fuzziness: Fuzziness,
    prefix_length: i32,
    max_expansions: i32,
    transpositions: bool,
    rewrite: Option<String>,
    boost: f32,
    name: Option<String>,
}

/// FuzzyQueryBuilder.fromXContent, then its constructor and setters.
fn parse_fuzzy(body: &Value) -> Result<FuzzyQueryOptions<'_>, DslError> {
    const NAME: &str = "fuzzy";
    let mut value = None;
    let mut fuzziness = Fuzziness::AUTO;
    let mut prefix_length = DEFAULT_PREFIX_LENGTH;
    let mut max_expansions = DEFAULT_MAX_EXPANSIONS;
    let mut transpositions = DEFAULT_TRANSPOSITIONS;
    let mut rewrite = None;
    let mut name = None;
    let mut boost = 1.0f32;
    let (field, direct) = read_body(NAME, body, |k, v| {
        match k {
            "term" | "value" => value = object_text(v),
            "boost" => boost = boost_value(NAME, v)?,
            "fuzziness" => fuzziness = Fuzziness::parse(NAME, v)?,
            "prefix_length" => prefix_length = int_value(NAME, k, v)?,
            "max_expansions" => max_expansions = int_value(NAME, k, v)?,
            "transpositions" => transpositions = boolean_value(NAME, k, v)?,
            "rewrite" => rewrite = text_or_null(NAME, k, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            _ => return Err(parsing(format!("[fuzzy] query does not support [{k}]"))),
        }
        Ok(())
    })?;
    let value = direct.or(value);
    let field = match field {
        Some(f) if !f.is_empty() => f,
        _ => return Err(illegal("field name cannot be null or empty")),
    };
    let value = value.ok_or_else(|| illegal("query value cannot be null"))?;
    check_boost(NAME, body, boost)?;
    Ok(FuzzyQueryOptions { field, value, fuzziness, prefix_length, max_expansions, transpositions, rewrite, boost, name })
}

/// A fuzzy query (doRewrite: an unmapped field matches nothing; then
/// doToQuery): the query (boosted) and its name.
pub(crate) fn fuzzy_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let o = parse_fuzzy(body)?;
    // getFieldType: a pass-through alias reaches its source field
    let field = types.resolve(o.field);
    types.require_mapped(field)?;
    if types.kind(field) == FieldKind::Unmapped {
        return Ok((Query::MatchNone, o.name));
    }
    let rewrite = fuzzy_rewrite_method(&o.rewrite).map_err(to_query_failure)?;
    let value = value_to_string(o.value)?;
    let options = FuzzyOptions {
        fuzziness: o.fuzziness,
        prefix_length: o.prefix_length,
        max_expansions: o.max_expansions,
        transpositions: o.transpositions,
        rewrite,
    };
    let q = fuzzy_field_query(field, &value, &options, types).map_err(to_query_failure)?;
    Ok((Query::boosted(q, o.boost), o.name))
}

/// The field type's fuzzyQuery: StringFieldType's over a keyword or text
/// field's terms (a keyword field with doc values only reads them, under
/// DOC_VALUES_REWRITE), a key of a flattened field refusing it, and
/// MappedFieldType's refusal for the other types.
/// MappedFieldType.fuzzyQuery of the field; under a constant score for a
/// match_only_text field that indexes terms (its fuzzyQuery disables
/// scoring).
fn fuzzy_field_query(field: &str, value: &str, f: &FuzzyOptions, types: &FieldTypes) -> Result<Query, DslError> {
    let q = field_fuzzy_query(field, value, f, types)?;
    Ok(match types.mapped(field) {
        Some(m) if m.match_only_text && m.indexed && types.kind(field) == FieldKind::Text => Query::ConstantScore(Box::new(q)),
        _ => q,
    })
}

fn field_fuzzy_query(field: &str, value: &str, f: &FuzzyOptions, types: &FieldTypes) -> Result<Query, DslError> {
    let kind = types.kind(field);
    // StringFieldType.fuzzyQuery refuses first; KeywordFieldType's falls
    // back to the doc values (field_lookup) before it
    if kind == FieldKind::Text
        || is_unindexed_text(field, types)
        || (kind == FieldKind::Keyword && types.mapped(field).is_some_and(|m| m.indexed || m.type_name != "keyword"))
    {
        types.check_expensive(|| crate::dsl::expensive::queries("fuzzy"))?;
    }
    let lookup = match kind {
        FieldKind::Keyword => field_lookup(field, types)?,
        // StringFieldType.failIfNotIndexed
        _ if is_unindexed_text(field, types) => {
            return Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")));
        }
        FieldKind::Text => {
            // StringFieldType.failIfNotIndexed
            if types.mapped(field).is_some_and(|m| !m.indexed) {
                return Err(failed(format!("Cannot search on field [{field}] since it is not indexed.")));
            }
            Lookup::Terms
        }
        FieldKind::FlattenedKeyed => return Err(crate::flattened_query::unsupported_on_keyed("fuzzy")),
        FieldKind::Unmapped => return Ok(Query::MatchNone),
        // KeywordScriptFieldType.fuzzyQuery: StringScriptFieldFuzzyQuery
        // over the run automaton of FuzzyQueries.create's FuzzyQuery (max
        // expansions 1, the request's unused), its toString the
        // FuzzyQuery's
        FieldKind::Runtime(es_data::mapping::runtime::RuntimeType::Keyword) => {
            // applyScriptContext first
            types.check_expensive(crate::dsl::expensive::runtime)?;
            let max_edits = f.fuzziness.as_distance(value);
            levenshtein::check_fuzzy_query(max_edits, f.prefix_length, 1).map_err(|e| illegal(e.message()))?;
            let automaton = levenshtein::fuzzy_automaton(value, max_edits, f.prefix_length, f.transpositions);
            let display = format!("{value}~{max_edits}");
            return crate::runtime_fields::automaton_query(field, automaton, "StringScriptFieldFuzzyQuery", display, types);
        }
        FieldKind::Runtime(_) => return Err(crate::runtime_fields::not_on_runtime("fuzzy", "keyword and text", field, types)),
        k => {
            let type_name = match k {
                FieldKind::Id => "_id",
                // ConstantFieldType keeps MappedFieldType's fuzzyQuery
                _ if types.is_constant(field) => field,
                _ => types.mapped(field).map_or("", |m| m.type_name),
            };
            if type_name.is_empty() {
                return Err(unsupported(format!("[fuzzy] queries on field [{field}] of this type are not supported yet")));
            }
            return Err(illegal(format!(
                "Can only use fuzzy queries on keyword and text fields - not on [{field}] which is of type [{type_name}]"
            )));
        }
    };
    // Term(name(), indexedValueForSearch(value)); the distance of the
    // value as given
    let term = crate::dsl::indexed_value_for_search(field, value.to_string(), types);
    let max_edits = f.fuzziness.as_distance(value);
    // FuzzyQuery's constructor
    levenshtein::check_fuzzy_query(max_edits, f.prefix_length, f.max_expansions)
        .map_err(|e| illegal(e.message()))?;
    Ok(match lookup {
        Lookup::Terms => Query::MultiTerm {
            field: field.to_string(),
            terms: TermSelector::Fuzzy {
                term,
                max_edits,
                prefix_length: f.prefix_length,
                max_expansions: f.max_expansions,
                transpositions: f.transpositions,
            },
            method: f.rewrite.unwrap_or_else(|| RewriteMethod::fuzzy_default(f.max_expansions)),
        },
        // DOC_VALUES_REWRITE: the doc values' terms FuzzyTermsEnum accepts,
        // those of the automaton for its edits; an empty term accepts
        // itself alone (its first bottomChanged takes the edits to 0)
        Lookup::DocValues(split) => {
            let edits = if term.is_empty() { 0 } else { max_edits };
            let automaton = std::sync::Arc::new(levenshtein::fuzzy_automaton(&term, edits, f.prefix_length, f.transpositions));
            match split {
                // the FuzzyQuery's text (FuzzyQuery.toString: the term, `~`
                // and its max edits) in the wrapper of its rewrite
                None => {
                    let text = crate::multi_term::plain_text(format!("{term}~{max_edits}"));
                    crate::multi_term::doc_values_rewrite(field, DvMatcher::Automaton { automaton, binary: false, text })
                }
                Some(_) => crate::multi_term::doc_values_query(field, DvMatcher::Automaton { automaton, binary: false, text: None }, split),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reason<T>(r: Result<T, DslError>) -> String {
        match r {
            Ok(_) => "ok".into(),
            Err(e) => format!("{}: {}", e.kind, e.reason),
        }
    }

    #[test]
    fn bodies_parse_as_the_builders_read_them() {
        let body = json!({"f": "x"});
        let o = parse_match(&body).unwrap();
        assert_eq!((o.field, o.value), ("f", &json!("x")));
        let body = json!({"f": {"query": 5, "operator": "AND", "fuzziness": "AUTO:2,4", "lenient": "true"}});
        let o = parse_match(&body).unwrap();
        assert!(o.must && o.lenient);
        assert_eq!(o.fuzziness, Some(Fuzziness::Auto { low: 2, high: 4 }));
        assert_eq!(reason(parse_match(&json!({"f": {"operator": "or"}}))), "parsing_exception: No text specified for text query");
        assert_eq!(reason(parse_match(&json!({"f": null}))), "parsing_exception: No text specified for text query");
        assert_eq!(
            reason(parse_match(&json!({"f": "x", "g": "y"}))),
            "parsing_exception: [match] query doesn't support multiple fields, found [f] and [g]"
        );
        assert_eq!(reason(parse_match(&json!({"f": {"query": "x", "slop": 1}}))), "parsing_exception: [match] query does not support [slop]");
        assert_eq!(
            reason(parse_match(&json!({"f": {"query": ["x"]}}))),
            "parsing_exception: [match] unknown token [START_ARRAY] after [query]"
        );
        assert_eq!(
            reason(parse_match(&json!({"f": {"query": "x", "zero_terms_query": "some"}}))),
            "parsing_exception: Unsupported zero_terms_query value [some]"
        );
        assert_eq!(
            reason(parse_match(&json!({"f": {"query": "x", "prefix_length": -1, "max_expansions": 0}}))),
            "illegal_argument_exception: [match] requires prefix length to be non-negative."
        );
        assert_eq!(
            reason(parse_match(&json!({"f": {"query": "x", "max_expansions": 0}}))),
            "illegal_argument_exception: [match] requires maxExpansions to be positive."
        );
        assert_eq!(reason(parse_match_phrase(&json!({"f": {"slop": 1}}))), "illegal_argument_exception: [match_phrase] requires query value");
        assert_eq!(reason(parse_match_phrase(&json!({}))), "illegal_argument_exception: [match_phrase] requires fieldName");
        assert_eq!(
            reason(parse_match_phrase(&json!({"f": {"query": "x", "slop": -1}}))),
            "illegal_argument_exception: No negative slop allowed."
        );
        assert_eq!(reason(parse_match_bool_prefix(&json!({"": "x"}))), "illegal_argument_exception: [match_bool_prefix] requires fieldName");
        assert_eq!(reason(parse_fuzzy(&json!({"f": {"fuzziness": 1}}))), "illegal_argument_exception: query value cannot be null");
        assert_eq!(reason(parse_fuzzy(&json!({}))), "illegal_argument_exception: field name cannot be null or empty");
        let body = json!({"f": {"term": "ab", "value": "cd"}});
        let o = parse_fuzzy(&body).unwrap();
        assert_eq!(o.value, &json!("cd"));
        assert_eq!(reason(parse_fuzzy(&json!({"f": {"value": "x", "slop": 1}}))), "parsing_exception: [fuzzy] query does not support [slop]");
    }
}
