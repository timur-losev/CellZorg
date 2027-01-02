// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (ShingleFieldType, PrefixFieldType: mayExistInIndex)
//   server/src/main/java/org/elasticsearch/index/query/MultiMatchQueryBuilder.java
//     (Type, fromXContent, parseFieldAndBoost, the setters' checks, doToQuery)
//   server/src/main/java/org/elasticsearch/index/search/MultiMatchQueryParser.java
//   server/src/main/java/org/elasticsearch/index/search/QueryParserHelper.java
//     (resolveMappingFields, resolveMappingField, checkForTooManyFields,
//     hasAllFieldsWildcard)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java
//     (fieldExistsInIndex, defaultFields)
//
// The multi_match query: a match query of one value over several fields
// (field names or patterns, each with a boost), combined by type. The
// best_fields, most_fields, phrase, phrase_prefix and bool_prefix types
// make the match query of each field (MatchQueryParser, match_query.rs)
// and take their disjunction (DisjunctionMaxQuery with the type's tie
// breaker: 1.0, a sum, for most_fields and bool_prefix). The cross_fields
// type groups the fields by the analyzer that searches them and analyzes
// the value once per group: a group of one field makes that field's match
// query; a group of several makes a match query whose every term is
// looked up in each of the group's fields and blended
// (BlendedTermQuery, blended_term_query.rs).
//
// No field given: the index's default fields (index.query.default_field,
// `*`, the only value here: the setting is refused at index creation),
// which a strictly columnar index expands to its fields with terms or
// points (SearchExecutionContext.defaultFields); lenient either way.
// A pattern (any field holding `*`) reaches only the fields that search
// text and that this shard's segments hold (the field infos of its
// leaves: SearchExecutionContext.fieldExistsInIndex): such a query is
// built per shard, as the reader is rewritten against (a `Query::Custom`),
// and the failures of its building are reported from there.
//
// The groups of cross_fields are a HashMap keyed by the analyzers, which
// are equal when their names are (NamedAnalyzer.equals and hashCode); the
// groups, like the HashMaps of fields and boosts, keep their Java
// iteration order (java_hash), which decides the order of the clauses and
// which failure is reported first.
//
// JVM artifact: the order in which a pattern's fields are found
// (Collectors.toUnmodifiableSet, salted per JVM run): here the mapping's
// order, which matters only where two fields share a bucket of the
// HashMap they are put into.
//
// Not ported: index.query.default_field (refused at index creation, so
// always `*`); field aliases and the types this node does not serve,
// which answer unsupported_query_exception as they are queried; text
// fields answering from their values (strict columnar indices).

use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite};
use core_analysis_lucene::Token;
use es_data::analysis::NamedAnalyzer;
use serde_json::Value;

use crate::blended_term_query::BlendedTermQuery;
use crate::dsl::{
    boost_value, err, name_text, operator_from_string, to_query_failure, unsupported, value_to_string, DslError, FieldKind,
    FieldMap, FieldTypes,
};
use crate::fuzziness::Fuzziness;
use crate::match_builders::{
    fuzzy_rewrite_method, illegal, named_analyzer, no_text_search, object_text, parse_field, parsing, text, token_name,
    zero_terms_query, MappedType,
};
use crate::match_query::{
    field_phrase_query, is_unserved, keyword_analyzed, CrossFields, FuzzyOptions, MatchField, MatchQueryParser, MatchType,
    ZeroTermsQuery,
};
use crate::multi_term::{boolean_value, int_value, text_or_null};

const NAME: &str = "multi_match";

/// MultiMatchQueryBuilder.Type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MultiMatchType {
    BestFields,
    MostFields,
    CrossFields,
    Phrase,
    PhrasePrefix,
    BoolPrefix,
}

impl MultiMatchType {
    const ALL: [MultiMatchType; 6] = [
        MultiMatchType::BestFields,
        MultiMatchType::MostFields,
        MultiMatchType::CrossFields,
        MultiMatchType::Phrase,
        MultiMatchType::PhrasePrefix,
        MultiMatchType::BoolPrefix,
    ];

    /// parseField().getPreferredName(), also the enum's name lower-cased
    /// (doXContent prints it so)
    pub(crate) fn preferred_name(self) -> &'static str {
        match self {
            MultiMatchType::BestFields => "best_fields",
            MultiMatchType::MostFields => "most_fields",
            MultiMatchType::CrossFields => "cross_fields",
            MultiMatchType::Phrase => "phrase",
            MultiMatchType::PhrasePrefix => "phrase_prefix",
            MultiMatchType::BoolPrefix => "bool_prefix",
        }
    }

    /// Type.parse: a name its ParseField matches exactly (best_fields also
    /// as the deprecated `boolean`, with a deprecation warning).
    pub(crate) fn parse(value: &str) -> Result<MultiMatchType, DslError> {
        if value == "boolean" {
            es_data::header_warning::add_warning("Deprecated field [boolean] used, expected [best_fields] instead");
            return Ok(MultiMatchType::BestFields);
        }
        MultiMatchType::ALL.into_iter().find(|t| t.preferred_name() == value).ok_or_else(|| {
            err("parse_exception", format!("failed to parse [{NAME}] query type [{value}]. unknown type."))
        })
    }

    /// matchQueryType
    fn match_type(self) -> MatchType {
        match self {
            MultiMatchType::BestFields | MultiMatchType::MostFields | MultiMatchType::CrossFields => MatchType::Boolean,
            MultiMatchType::Phrase => MatchType::Phrase,
            MultiMatchType::PhrasePrefix => MatchType::PhrasePrefix,
            MultiMatchType::BoolPrefix => MatchType::BooleanPrefix,
        }
    }

    /// tieBreaker: the type's default
    pub(crate) fn tie_breaker(self) -> f32 {
        match self {
            MultiMatchType::MostFields | MultiMatchType::BoolPrefix => 1.0,
            _ => 0.0,
        }
    }
}

/// A multi_match query as MultiMatchQueryBuilder holds it once parsed.
#[derive(Debug, Clone, PartialEq)]
struct MultiMatch {
    value: Value,
    /// fieldsBoosts: a TreeMap
    fields: BTreeMap<String, f32>,
    kind: MultiMatchType,
    analyzer: Option<String>,
    slop: i32,
    fuzziness: Option<Fuzziness>,
    prefix_length: i32,
    max_expansions: i32,
    /// Operator.AND
    must: bool,
    minimum_should_match: Option<String>,
    fuzzy_rewrite: Option<String>,
    tie_breaker: Option<f32>,
    lenient: Option<bool>,
    zero_terms_query: ZeroTermsQuery,
    auto_generate_synonyms_phrase_query: bool,
    transpositions: bool,
    boost: f32,
    name: Option<String>,
}

/// parseFieldAndBoost: the text of a value (parser.textCharacters()), up
/// to its first `^` the field, after it the boost (Float.parseFloat);
/// put into the HashMap, a later one replacing an earlier one.
fn field_and_boost(v: &Value, fields: &mut HashMap<String, f32>) -> Result<(), DslError> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => value_to_string(v)?,
        Value::Null => "null".to_string(),
        other => {
            return Err(unsupported(format!("[{NAME}] a field of [fields] given as [{other}] is not supported yet")));
        }
    };
    let (field, boost) = match text.split_once('^') {
        Some((f, b)) => {
            let boost = es_data::java_fmt::java_parse_float(b).map_err(crate::number_query::java_number_error)?;
            (f.to_string(), boost)
        }
        None => (text, 1.0),
    };
    fields.insert(field, boost);
    Ok(())
}

/// The fields of a multi_match body (its `fields` member, as
/// fromXContent reads it), sorted as the builder's TreeMap keeps them;
/// None when they cannot be read.
pub(crate) fn printed_fields(o: &serde_json::Map<String, Value>) -> Option<BTreeMap<String, f32>> {
    let mut fields = HashMap::new();
    for (k, v) in o {
        if k != "fields" {
            continue;
        }
        match v {
            Value::Array(items) => {
                for item in items {
                    field_and_boost(item, &mut fields).ok()?;
                }
            }
            Value::Object(_) | Value::Null => return None,
            v => field_and_boost(v, &mut fields).ok()?,
        }
    }
    Some(fields.into_iter().collect())
}

/// MultiMatchQueryBuilder.fromXContent, then the builder's setters in the
/// order it calls them.
fn parse_multi_match(body: &Value) -> Result<MultiMatch, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing(format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut value = None;
    let mut fields: HashMap<String, f32> = HashMap::new();
    let mut kind = MultiMatchType::BestFields;
    let mut analyzer = None;
    let mut slop = 0;
    let mut fuzziness = None;
    let mut prefix_length = 0;
    let mut max_expansions = 50;
    let mut must = false;
    let mut minimum_should_match = None;
    let mut fuzzy_rewrite = None;
    let mut tie_breaker = None;
    let mut lenient = None;
    let mut zero_terms = ZeroTermsQuery::None;
    let mut auto_generate = true;
    let mut transpositions = true;
    let mut boost = 1.0f32;
    let mut name = None;
    for (k, v) in obj {
        if k == "fields" {
            match v {
                Value::Array(items) => {
                    for item in items {
                        field_and_boost(item, &mut fields)?;
                    }
                }
                // an object, or null: no value token (Token.isValue);
                // inside the array, a null is read as its text
                Value::Object(_) | Value::Null => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
                v => field_and_boost(v, &mut fields)?,
            }
            continue;
        }
        if matches!(v, Value::Object(_) | Value::Array(_) | Value::Null) {
            return Err(parsing(format!("[{NAME}] unknown token [{}] after [{k}]", token_name(v))));
        }
        match k.as_str() {
            "query" => value = object_text(v),
            "type" => kind = MultiMatchType::parse(&text(NAME, k, v)?)?,
            "analyzer" => analyzer = Some(text(NAME, k, v)?),
            "boost" => boost = boost_value(NAME, v)?,
            "slop" => slop = int_value(NAME, k, v)?,
            "fuzziness" => fuzziness = Some(Fuzziness::parse(NAME, v)?),
            "prefix_length" => prefix_length = int_value(NAME, k, v)?,
            "max_expansions" => max_expansions = int_value(NAME, k, v)?,
            "operator" => must = operator_from_string(v)? == "and",
            "minimum_should_match" => minimum_should_match = text_or_null(NAME, k, v)?,
            "fuzzy_rewrite" => fuzzy_rewrite = text_or_null(NAME, k, v)?,
            "tie_breaker" => tie_breaker = Some(boost_value(NAME, v)?),
            "lenient" => lenient = Some(boolean_value(NAME, k, v)?),
            "zero_terms_query" => zero_terms = zero_terms_query(NAME, k, v)?,
            "_name" => name = Some(name_text(NAME, v)?),
            "auto_generate_synonyms_phrase_query" => auto_generate = boolean_value(NAME, k, v)?,
            "fuzzy_transpositions" => transpositions = boolean_value(NAME, k, v)?,
            _ => return Err(parsing(format!("[{NAME}] query does not support [{k}]"))),
        }
    }
    let value = value.ok_or_else(|| parsing("No text specified for multi_match query"))?;
    if fuzziness.is_some()
        && matches!(kind, MultiMatchType::CrossFields | MultiMatchType::Phrase | MultiMatchType::PhrasePrefix)
    {
        return Err(parsing(format!("Fuzziness not allowed for type [{}]", kind.preferred_name())));
    }
    if slop != 0 && kind == MultiMatchType::BoolPrefix {
        return Err(parsing(format!("[slop] not allowed for type [{}]", kind.preferred_name())));
    }
    // fields(map): every boost checked before any is added, the builder
    // printing as it was made, of the value alone
    if fields.values().any(|b| *b < 0.0 || (*b == 0.0 && b.is_sign_negative())) {
        return Err(match crate::query_builder_json::multi_match_unset_message(value) {
            Some(m) => illegal(m),
            None => unsupported(format!("a negative field boost on a [{NAME}] query whose value cannot be printed is not supported yet")),
        });
    }
    if max_expansions <= 0 {
        return Err(illegal("Max expansions must be strictly great than zero."));
    }
    if prefix_length < 0 {
        return Err(illegal("No negative prefix length allowed."));
    }
    if slop < 0 {
        return Err(illegal("No negative slop allowed."));
    }
    crate::dsl::check_boost(NAME, body, boost)?;
    Ok(MultiMatch {
        value: value.clone(),
        fields: fields.into_iter().collect(),
        kind,
        analyzer,
        slop,
        fuzziness,
        prefix_length,
        max_expansions,
        must,
        minimum_should_match,
        fuzzy_rewrite,
        tie_breaker,
        lenient,
        zero_terms_query: zero_terms,
        auto_generate_synonyms_phrase_query: auto_generate,
        transpositions,
        boost,
        name,
    })
}

/// A multi_match query: the query (boosted) and its name.
pub(crate) fn multi_match_query(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let m = parse_multi_match(body)?;
    let q = m.to_query(types)?;
    Ok((Query::boosted(q, m.boost), m.name.clone()))
}

impl MultiMatch {
    /// The fields and patterns the query searches: those given, else the
    /// default fields (parseFieldsAndWeights of defaultFields()).
    fn fields_or_default(&self, types: &FieldTypes) -> BTreeMap<String, f32> {
        if self.fields.is_empty() {
            types.default_fields().into_iter().collect()
        } else {
            self.fields.clone()
        }
    }

    /// doToQuery up to the resolution of the fields: the analyzer named
    /// (a QueryShardException), the parser's settings. A pattern among
    /// the fields defers the rest to each shard's reader.
    fn to_query(&self, types: &FieldTypes) -> Result<Query, DslError> {
        named_analyzer(NAME, &self.analyzer, types)?;
        self.parser().map_err(to_query_failure)?;
        if self.fields_or_default(types).keys().any(|f| crate::glob::is_simple_match_pattern(f)) {
            let FieldTypes::Mapping(kinds) = types;
            return Ok(Query::Custom(CustomQuery(Arc::new(DeferredMultiMatch {
                query: self.clone(),
                kinds: Arc::new((*kinds).clone()),
            }))));
        }
        self.build(types, &|_| true)
    }

    /// The MultiMatchQueryParser doToQuery sets up; lenient when the
    /// fields are (or default to) every field and lenient is not given.
    fn parser(&self) -> Result<MatchQueryParser, DslError> {
        let rewrite = fuzzy_rewrite_method(&self.fuzzy_rewrite)?;
        // no fields: hasAllFieldsWildcardDefaultField, true here
        let all_fields = self.fields.is_empty() || self.fields.contains_key("*");
        Ok(MatchQueryParser {
            must: self.must,
            phrase_slop: self.slop,
            max_expansions: self.max_expansions,
            fuzzy: self.fuzziness.map(|fuzziness| FuzzyOptions {
                fuzziness,
                prefix_length: self.prefix_length,
                max_expansions: self.max_expansions,
                transpositions: self.transpositions,
                rewrite,
            }),
            lenient: self.lenient.unwrap_or(all_fields),
            zero_terms_query: self.zero_terms_query,
            auto_generate_synonyms_phrase_query: self.auto_generate_synonyms_phrase_query,
        })
    }

    /// The rest of doToQuery: the fields resolved (a pattern's only among
    /// the fields `in_index` says this shard holds), then
    /// MultiMatchQueryParser.parse. Failures as SearchExecutionContext
    /// .toQuery reports them.
    fn build(&self, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> Result<Query, DslError> {
        let named = named_analyzer(NAME, &self.analyzer, types)?;
        let parser = self.parser().map_err(to_query_failure)?;
        let fields: Vec<(String, f32)> = self.fields_or_default(types).into_iter().collect();
        let resolved = resolve_mapping_fields(NAME, types, &fields, None, in_index).map_err(to_query_failure)?;
        let mm = MultiMatchQueryParser { parser, types, named: named.as_deref(), tie_breaker: self.tie_breaker };
        let q = mm.parse(self.kind, &resolved, &self.value, self.minimum_should_match.as_deref()).map_err(to_query_failure)?;
        // the none and all options give a query
        Ok(q.expect("a query"))
    }
}

/// A multi_match query whose fields hold a pattern, built against each
/// shard's reader: the pattern reaches the fields its segments hold.
#[derive(Debug)]
struct DeferredMultiMatch {
    query: MultiMatch,
    /// the field types of the index (the shard's mapping)
    kinds: Arc<FieldMap>,
}

/// Whether a custom query is this builder's doToQuery, deferred to the
/// shard's reader.
pub(crate) fn is_deferred(q: &dyn ReaderRewrite) -> bool {
    q.as_any().is::<DeferredMultiMatch>()
}

impl ReaderRewrite for DeferredMultiMatch {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        // SearchExecutionContext.fieldExistsInIndex: the field infos of
        // every leaf
        let in_index: HashSet<&str> = reader.leaves.iter().flat_map(|l| l.seg.fields.iter().map(|f| f.name.as_str())).collect();
        let types = FieldTypes::Mapping(&self.kinds);
        let q = self.query.build(&types, &|f| self.kinds.all_fields_exist || in_index.contains(f)).map_err(|e| -> BoxErr { Box::new(e) })?;
        Ok(q)
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<DeferredMultiMatch>().is_some_and(|o| o.query == self.query && o.kinds == self.kinds)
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

/// A HashMap<String, Float> of fields and boosts: the boosts by name, the
/// names in the order Java iterates them.
struct FieldWeights {
    order: JavaHashSet,
    boosts: HashMap<String, f32>,
}

impl FieldWeights {
    fn new() -> Self {
        FieldWeights { order: JavaHashSet::new(), boosts: HashMap::new() }
    }

    fn get(&self, field: &str) -> Option<f32> {
        self.boosts.get(field).copied()
    }

    fn put(&mut self, field: &str, boost: f32) {
        self.order.insert(field);
        self.boosts.insert(field.to_string(), boost);
    }

    fn entries(&self) -> Vec<(String, f32)> {
        self.order.iter().map(|f| (f.to_string(), self.boosts[f])).collect()
    }
}

/// QueryParserHelper.resolveMappingFields: each field or pattern's fields
/// (in the order given, the iteration order of the map they come from)
/// with its boost, multiplied for a field reached twice; a field whose
/// name with `suffix` is mapped as that field; more fields than the max
/// clause count fail. `query` names the query in this port's refusals.
pub(crate) fn resolve_mapping_fields(
    query: &str,
    types: &FieldTypes,
    fields: &[(String, f32)],
    suffix: Option<&str>,
    in_index: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, f32)>, DslError> {
    let mut resolved = FieldWeights::new();
    for (pattern, weight) in fields {
        let all_field = crate::glob::is_match_all_pattern(pattern);
        let multi_field = crate::glob::is_simple_match_pattern(pattern);
        let field_map = resolve_mapping_field(query, types, pattern, *weight, !multi_field, !all_field, suffix, in_index)?;
        for (field, boost) in field_map.entries() {
            let boost = match resolved.get(&field) {
                Some(prev) => boost * prev,
                None => boost,
            };
            resolved.put(&field, boost);
        }
    }
    check_for_too_many_fields(resolved.boosts.len(), None)?;
    let entries = resolved.entries();
    refuse_runtime_fields(query, types, &entries)?;
    Ok(entries)
}

/// A runtime field among a query's resolved fields: the multi-field
/// queries do not serve them yet, but simple_query_string, whose parts
/// are each field's own queries (MappedFieldType.termQuery, prefixQuery,
/// fuzzyQuery, the runtime field's).
fn refuse_runtime_fields(query: &str, types: &FieldTypes, fields: &[(String, f32)]) -> Result<(), DslError> {
    if query == "simple_query_string" {
        return Ok(());
    }
    match fields.iter().find(|(f, _)| matches!(types.kind(f), FieldKind::Runtime(_))) {
        Some((f, _)) => Err(crate::runtime_fields::query_not_supported(&format!("a [{query}] query"), f, types)),
        None => Ok(()),
    }
}

/// QueryParserHelper.resolveMappingField of one field or pattern: its
/// fields with the weight, in the HashMap's iteration order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_one_mapping_field(
    query: &str,
    types: &FieldTypes,
    pattern: &str,
    weight: f32,
    accept_all_types: bool,
    accept_metadata_field: bool,
    suffix: Option<&str>,
    in_index: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, f32)>, DslError> {
    let entries = resolve_mapping_field(query, types, pattern, weight, accept_all_types, accept_metadata_field, suffix, in_index)?.entries();
    refuse_runtime_fields(query, types, &entries)?;
    Ok(entries)
}

/// QueryParserHelper.resolveMappingField: the fields a name or pattern
/// matches (getMatchingFieldNames), each replaced by its name with the
/// suffix when that is mapped; a pattern only those of a type that
/// searches text and that may exist in this shard (mayExistInIndex), `*`
/// none of the metadata fields.
#[allow(clippy::too_many_arguments)]
fn resolve_mapping_field(
    query: &str,
    types: &FieldTypes,
    pattern: &str,
    weight: f32,
    accept_all_types: bool,
    accept_metadata_field: bool,
    suffix: Option<&str>,
    in_index: &dyn Fn(&str) -> bool,
) -> Result<FieldWeights, DslError> {
    let all_fields = if crate::glob::is_match_all_pattern(pattern) {
        // every field type, the metadata ones among them, which `*` skips
        let FieldTypes::Mapping(m) = types;
        m.keys().cloned().collect()
    } else {
        types.matching_field_names(pattern)?
    };
    let mut fields = FieldWeights::new();
    for name in &all_fields {
        let suffixed = suffix.map(|s| format!("{name}{s}")).filter(|f| types.kind(f) != FieldKind::Unmapped);
        let name = suffixed.as_ref().unwrap_or(name);
        if !accept_metadata_field && name.starts_with('_') {
            continue;
        }
        // a type whose search info (and presence in the shard) is not
        // known here
        if !accept_all_types
            && types.mapped(name).is_some_and(|m| m.type_name.is_empty() && types.kind(name) == FieldKind::Unsupported)
        {
            return Err(unsupported(format!(
                "[{query}] a field pattern [{pattern}] that reaches field [{name}] of a type this node does not serve is not supported yet"
            )));
        }
        if !accept_all_types && (no_text_search(name, types) || !may_exist_in_index(name, types, in_index)) {
            continue;
        }
        let w = fields.get(name).unwrap_or(1.0);
        fields.put(name, w * weight);
    }
    Ok(fields)
}

/// MappedFieldType.mayExistInIndex: the term-based, numeric, date, ip and
/// boolean types ask the field infos (fieldExistsInIndex); the others may.
fn may_exist_in_index(field: &str, types: &FieldTypes, in_index: &dyn Fn(&str) -> bool) -> bool {
    // a search_as_you_type field's subfields (ShingleFieldType,
    // PrefixFieldType) never do
    if types.mapped(field).is_some_and(|m| matches!(m.sayt, Some(crate::dsl::SaytField::Shingle { .. } | crate::dsl::SaytField::Prefix { .. }))) {
        return false;
    }
    match types.kind(field) {
        FieldKind::Text
        | FieldKind::Keyword
        | FieldKind::Number(_)
        | FieldKind::Date(..)
        | FieldKind::Boolean
        | FieldKind::Ip
        | FieldKind::Range(..) => in_index(field),
        FieldKind::Unsupported if types.mapped(field).is_some_and(|m| m.type_name == "text") => in_index(field),
        _ => true,
    }
}

/// QueryParserHelper.checkForTooManyFields (IndexSearcher
/// .getMaxClauseCount, DIVERGENCES D-0045), naming the pattern expanded
/// when there is one.
pub(crate) fn check_for_too_many_fields(number_of_fields: usize, input_pattern: Option<&str>) -> Result<(), DslError> {
    let limit = core_codec_lucene::intervals::max_clause_count();
    if number_of_fields > limit {
        let pattern = input_pattern.map(|p| format!("for [{p}] ")).unwrap_or_default();
        return Err(illegal(format!("field expansion {pattern}matches too many fields, limit: {limit}, got: {number_of_fields}")));
    }
    Ok(())
}

/// MultiMatchQueryParser, with what its builder set on it.
pub(crate) struct MultiMatchQueryParser<'a> {
    pub(crate) parser: MatchQueryParser,
    pub(crate) types: &'a FieldTypes<'a>,
    /// the analyzer the query names
    pub(crate) named: Option<&'a NamedAnalyzer>,
    /// groupTieBreaker
    pub(crate) tie_breaker: Option<f32>,
}

/// The analyzer getAnalyzer gives a field of a cross_fields query; the
/// HashMap of groups compares them by name.
#[derive(Clone)]
pub(crate) enum SearchAnalyzer {
    /// Lucene.KEYWORD_ANALYZER (TextSearchInfo.SIMPLE_MATCH_ONLY)
    Keyword,
    /// TextSearchInfo.NONE's analyzer, which fails to analyze anything
    Forbidden,
    /// an analyzer of the index (a normalizer among them)
    Named(Arc<NamedAnalyzer>),
    /// the analyzer the query names, the one every field gets
    Query,
}

impl SearchAnalyzer {
    /// NamedAnalyzer.name: Lucene.KEYWORD_ANALYZER's `_keyword`,
    /// TextSearchInfo.FORBIDDEN_ANALYZER's empty name.
    fn name<'n>(&'n self, query: Option<&'n NamedAnalyzer>) -> &'n str {
        match self {
            SearchAnalyzer::Keyword => "_keyword",
            SearchAnalyzer::Forbidden => "",
            SearchAnalyzer::Named(a) => &a.name,
            SearchAnalyzer::Query => &query.expect("the query's analyzer").name,
        }
    }
}

/// A field of a cross_fields group with its boost (FieldAndBoost).
struct FieldAndBoost<'a> {
    field: MappedType<'a>,
    boost: f32,
}

impl<'a> MultiMatchQueryParser<'a> {
    /// parse: the query of each mapped field, combined; nothing mapped
    /// matches nothing (newUnmappedFieldsQuery); none when no field's
    /// analysis gives a token and the zero terms option is null.
    pub(crate) fn parse(
        &self,
        kind: MultiMatchType,
        fields: &[(String, f32)],
        value: &Value,
        msm: Option<&str>,
    ) -> Result<Option<Query>, DslError> {
        Ok(self.parse_grouped(kind, fields, value, msm)?.map(|(q, _)| q))
    }

    /// parse, telling whether Elasticsearch's query is the
    /// DisjunctionMaxQuery of combineGrouped, which this port may hold as
    /// what it rewrites to (a BooleanQuery for a tie breaker of 1).
    pub(crate) fn parse_grouped(
        &self,
        kind: MultiMatchType,
        fields: &[(String, f32)],
        value: &Value,
        msm: Option<&str>,
    ) -> Result<Option<(Query, bool)>, DslError> {
        if !fields.iter().any(|(f, _)| self.types.kind(f) != FieldKind::Unmapped) {
            return Ok(Some((Query::MatchNone, false)));
        }
        let tie_breaker = self.tie_breaker.unwrap_or(kind.tie_breaker());
        let queries = match kind {
            MultiMatchType::CrossFields => self.build_cross_field_query(fields, value, msm, tie_breaker)?,
            _ => self.build_field_queries(kind, fields, value, msm)?,
        };
        let dis_max = queries.len() > 1;
        Ok(self.combine_grouped(queries, tie_breaker)?.map(|q| (q, dis_max)))
    }

    /// combineGrouped
    fn combine_grouped(&self, mut queries: Vec<Query>, tie_breaker: f32) -> Result<Option<Query>, DslError> {
        match queries.len() {
            0 => Ok(self.parser.zero_terms_query.as_query()),
            1 => Ok(queries.pop()),
            _ => dis_max(queries, tie_breaker).map(Some),
        }
    }

    /// buildFieldQueries: each mapped field's match query with the
    /// minimum should match, boosted by the field's boost unless it
    /// matches nothing.
    fn build_field_queries(
        &self,
        kind: MultiMatchType,
        fields: &[(String, f32)],
        value: &Value,
        msm: Option<&str>,
    ) -> Result<Vec<Query>, DslError> {
        let mut queries = Vec::new();
        for (field, boost) in fields {
            if self.types.kind(field) == FieldKind::Unmapped {
                continue;
            }
            let Some(q) = parse_field(&self.parser, kind.match_type(), field, self.named, value, self.types)? else {
                continue;
            };
            let q = crate::queries::maybe_apply_minimum_should_match(q, msm)?;
            queries.push(if *boost != 1.0 && q != Query::MatchNone { Query::boosted(q, *boost) } else { q });
        }
        Ok(queries)
    }

    /// getAnalyzer(fieldType, false): the query's analyzer, else the
    /// field's search analyzer.
    fn search_analyzer(&self, field: &str) -> Result<SearchAnalyzer, DslError> {
        if self.named.is_some() {
            return Ok(SearchAnalyzer::Query);
        }
        search_analyzer(field, self.types, &|| {
            format!("[{NAME}] queries in [cross_fields] mode over field [{field}] of this type are not supported yet")
        })
    }


    /// buildCrossFieldQuery: the mapped fields grouped by their search
    /// analyzer; per group, the value analyzed once into a boolean query,
    /// the field's own match query for a group of one (boosted by its
    /// boost), its terms blended over the fields for a larger group.
    fn build_cross_field_query(
        &self,
        fields: &[(String, f32)],
        value: &Value,
        msm: Option<&str>,
        tie_breaker: f32,
    ) -> Result<Vec<Query>, DslError> {
        let mut groups: Vec<(SearchAnalyzer, Vec<FieldAndBoost>)> = Vec::new();
        for (name, boost) in fields {
            if self.types.kind(name) == FieldKind::Unmapped {
                continue;
            }
            let analyzer = self.search_analyzer(name)?;
            let field = FieldAndBoost { field: MappedType::new(name, self.types), boost: *boost };
            let key = analyzer.name(self.named).to_string();
            match groups.iter_mut().find(|(a, _)| a.name(self.named) == key) {
                Some((_, group)) => group.push(field),
                None => groups.push((analyzer, vec![field])),
            }
        }
        // the HashMap's order: by Objects.hash(name), puts in field order
        let hashes: Vec<i32> = groups
            .iter()
            .map(|(a, _)| 31i32.wrapping_add(core_codec_lucene::java_hash::string_hash_code(a.name(self.named))))
            .collect();
        let text = value_to_string(value)?;
        let mut queries = Vec::new();
        for i in core_codec_lucene::java_hash::hash_code_order(&hashes) {
            let (analyzer, group) = &groups[i];
            let (analyzed, graph) = match analyzer {
                SearchAnalyzer::Keyword => (keyword_analyzed(&text), true),
                SearchAnalyzer::Named(a) => (a.analyze(&text), !a.disables_graph()),
                SearchAnalyzer::Query => {
                    let a = self.named.expect("the query's analyzer");
                    (a.analyze(&text), !a.disables_graph())
                }
                // Analyzer.tokenStream: createComponents throws
                SearchAnalyzer::Forbidden => return Err(err("unsupported_operation_exception", "null")),
            };
            // the representative field: the group's first
            let first = &group[0].field;
            let q = if group.len() == 1 {
                self.parser.create_boolean_query(first, &analyzed, None, graph)?
            } else {
                let cross = CrossFieldsQueryBuilder { fields: group, tie_breaker, lenient: self.parser.lenient };
                self.parser.create_boolean_query(first, &analyzed, Some(&cross), graph)?
            };
            let Some(q) = q.or_else(|| self.parser.zero_terms_query.as_query()) else {
                continue;
            };
            let q = crate::queries::maybe_apply_minimum_should_match(q, msm)?;
            // the boost of a group of one field
            queries.push(if group.len() == 1 { Query::boosted(q, group[0].boost) } else { q });
        }
        Ok(queries)
    }
}

/// TextSearchInfo.searchAnalyzer of a field: a text field's search
/// analyzer, a keyword field's normalizer (or the keyword analyzer), the
/// keyword analyzer for the types matched by their value, the analyzer
/// that fails to analyze for a type that searches no text; a type this
/// node does not serve fails with `refusal`.
pub(crate) fn search_analyzer(field: &str, types: &FieldTypes, refusal: &dyn Fn() -> String) -> Result<SearchAnalyzer, DslError> {
    Ok(match types.kind(field) {
        FieldKind::Text => SearchAnalyzer::Named(types.mapped(field).and_then(|m| m.search_named.clone()).expect("a text field's analyzer")),
        FieldKind::Unsupported
            if types.mapped(field).is_some_and(|m| m.type_name == "text" && m.search_named.is_some())
                || crate::match_builders::is_unindexed_text(field, types) =>
        {
            SearchAnalyzer::Named(types.mapped(field).and_then(|m| m.search_named.clone()).expect("checked"))
        }
        FieldKind::Keyword => match types.mapped(field).and_then(|m| m.keyword_search.clone()) {
            Some(a) => SearchAnalyzer::Named(a),
            None => SearchAnalyzer::Keyword,
        },
        FieldKind::FlattenedKeyed => {
            let root = types.flattened_key(field).map(|k| k.root);
            match root.and_then(|r| types.mapped(r)).and_then(|m| m.keyword_search.clone()) {
                Some(a) => SearchAnalyzer::Named(a),
                None => SearchAnalyzer::Keyword,
            }
        }
        FieldKind::Id | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Ip | FieldKind::Range(..) => {
            SearchAnalyzer::Keyword
        }
        // AbstractScriptFieldType: TextSearchInfo.SIMPLE_MATCH_WITHOUT_TERMS
        FieldKind::Runtime(_) => SearchAnalyzer::Keyword,
        _ if no_text_search(field, types) => SearchAnalyzer::Forbidden,
        _ => return Err(unsupported(refusal())),
    })
}

/// A field and its boost (the text after the first `^`, Float
/// .parseFloat) for each text: QueryParserHelper.parseFieldsAndWeights,
/// whose HashMap's duplicate check looks up the whole text rather than the
/// field; in the HashMap's iteration order.
pub(crate) fn parse_fields_and_weights(fields: &[String]) -> Result<Vec<(String, f32)>, DslError> {
    let mut names: Vec<String> = Vec::new();
    let mut boosts: HashMap<String, f32> = HashMap::new();
    for field in fields {
        let (name, mut boost) = match field.find('^') {
            Some(i) => (
                &field[..i],
                es_data::java_fmt::java_parse_float(&field[i + 1..]).map_err(crate::number_query::java_number_error)?,
            ),
            None => (field.as_str(), 1.0f32),
        };
        if let Some(prev) = boosts.get(field.as_str()) {
            boost *= prev;
        }
        if boosts.insert(name.to_string(), boost).is_none() {
            names.push(name.to_string());
        }
    }
    let keys: Vec<&str> = names.iter().map(String::as_str).collect();
    Ok(core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| (names[i].clone(), boosts[&names[i]])).collect())
}

/// MultiMatchQueryParser.CrossFieldsQueryBuilder: the builder of a group
/// of fields sharing an analyzer.
struct CrossFieldsQueryBuilder<'a, 'b> {
    fields: &'b [FieldAndBoost<'a>],
    tie_breaker: f32,
    lenient: bool,
}

impl CrossFieldsQueryBuilder<'_, '_> {
    /// blendTerms: each field's term query of each value, its boost
    /// times any the query carries; the term queries blended into one
    /// BlendedTermQuery (last), the others kept as they are (boosted
    /// unless they match nothing); one query as it is, more in a
    /// DisjunctionMaxQuery.
    fn blend_terms(&self, values: &[&str]) -> Result<Query, DslError> {
        let mut queries = Vec::new();
        let mut terms = Vec::new();
        let mut boosts = Vec::new();
        for ft in self.fields {
            for value in values {
                let mut q = match ft.field.term_query(value) {
                    Ok(q) => q,
                    // newLenientFieldQuery
                    Err(e) if self.lenient && !is_unserved(&e) => Query::MatchNone,
                    Err(e) => return Err(e),
                };
                let mut boost = ft.boost;
                while let Query::Boost { query, boost: b } = q {
                    boost *= b;
                    q = *query;
                }
                match q {
                    Query::Term { field, term } => {
                        terms.push((field, term));
                        boosts.push(boost);
                    }
                    q => queries.push(if boost != 1.0 && q != Query::MatchNone { Query::boosted(q, boost) } else { q }),
                }
            }
        }
        if !terms.is_empty() {
            queries.push(BlendedTermQuery::dismax(terms, boosts, self.tie_breaker));
        }
        if queries.len() == 1 {
            return Ok(queries.pop().expect("one"));
        }
        dis_max(queries, self.tie_breaker)
    }
}

impl CrossFields for CrossFieldsQueryBuilder<'_, '_> {
    /// newTermQuery: blendTerm
    fn term_query(&self, term: &str) -> Result<Query, DslError> {
        self.blend_terms(&[term])
    }

    /// newSynonymQuery: blendTerms
    fn synonym_query(&self, terms: &[&str]) -> Result<Query, DslError> {
        self.blend_terms(terms)
    }

    /// analyzePhrase / analyzeMultiPhrase: each field's phrase query,
    /// boosted by its boost, in a DisjunctionMaxQuery
    fn phrase_query(&self, tokens: &[Token], end: Option<u32>, slop: i32, multi: bool) -> Result<Query, DslError> {
        let mut disjunctions = Vec::new();
        for ft in self.fields {
            let q = field_phrase_query(&ft.field, tokens, end, slop, multi)?;
            disjunctions.push(Query::boosted(q, ft.boost));
        }
        dis_max(disjunctions, self.tie_breaker)
    }
}

/// new DisjunctionMaxQuery(disjuncts, tieBreaker): a tie breaker outside
/// [0, 1] is an IllegalArgumentException.
fn dis_max(disjuncts: Vec<Query>, tie_breaker: f32) -> Result<Query, DslError> {
    Query::dis_max(disjuncts, tie_breaker).map_err(illegal)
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
    fn bodies_parse_as_the_builder_reads_them() {
        let m = parse_multi_match(&json!({"query": "x", "fields": ["a^2", "b", "a^3"], "type": "boolean"})).unwrap();
        assert_eq!(m.fields, BTreeMap::from([("a".to_string(), 3.0), ("b".to_string(), 1.0)]));
        assert_eq!(m.kind, MultiMatchType::BestFields);
        let m = parse_multi_match(&json!({"query": 5, "fields": "a", "type": "cross_fields", "tie_breaker": "0.5"})).unwrap();
        assert_eq!((m.value, m.tie_breaker), (json!(5), Some(0.5)));
        assert_eq!(reason(parse_multi_match(&json!({"fields": ["a"]}))), "parsing_exception: No text specified for multi_match query");
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "type": "BEST_FIELDS"}))),
            "parse_exception: failed to parse [multi_match] query type [BEST_FIELDS]. unknown type."
        );
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "fields": {"a": 1}}))),
            "parsing_exception: [multi_match] query does not support [fields]"
        );
        assert_eq!(
            reason(parse_multi_match(&json!({"query": ["x"]}))),
            "parsing_exception: [multi_match] unknown token [START_ARRAY] after [query]"
        );
        assert_eq!(reason(parse_multi_match(&json!({"query": "x", "bogus": 1}))), "parsing_exception: [multi_match] query does not support [bogus]");
    }

    #[test]
    fn checks_run_in_the_builders_order() {
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "type": "phrase", "fuzziness": 1}))),
            "parsing_exception: Fuzziness not allowed for type [phrase]"
        );
        // the type's check before the setters'
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "type": "bool_prefix", "slop": -1}))),
            "parsing_exception: [slop] not allowed for type [bool_prefix]"
        );
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "slop": -1, "max_expansions": 0}))),
            "illegal_argument_exception: Max expansions must be strictly great than zero."
        );
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "slop": -1, "prefix_length": -1}))),
            "illegal_argument_exception: No negative prefix length allowed."
        );
        // a negative field boost: the builder holds its value alone
        assert_eq!(
            reason(parse_multi_match(&json!({"query": "x", "fields": ["a^-0", "b"], "max_expansions": 0}))),
            "illegal_argument_exception: negative [boost] are not allowed in [{\n  \"multi_match\" : {\n    \"query\" : \"x\",\n    \"fields\" : [ ]\n  }\n}], use a value between 0 and 1 to deboost"
        );
        // the query's own boost: what the builder holds then
        let r = reason(parse_multi_match(&json!({"query": "x", "fields": ["b", "a^2"], "type": "most_fields", "lenient": true, "boost": -1})));
        assert!(
            r.contains("\"fields\" : [\n      \"a^2.0\",\n      \"b^1.0\"\n    ],\n    \"type\" : \"most_fields\"\n  }"),
            "{r}"
        );
    }

    #[test]
    fn patterns_reach_the_text_fields_the_shard_holds() {
        let map = crate::dsl::kinds_from_mapping(&json!({"properties": {
            "title": {"type": "text"},
            "body": {"type": "text"},
            "kw": {"type": "keyword"},
            "bin": {"type": "binary"},
            "n": {"properties": {"a": {"type": "text"}, "b": {"type": "long"}}},
        }}));
        let types = FieldTypes::Mapping(&map);
        let fields = |pairs: &[(&str, f32)]| pairs.iter().map(|(f, b)| (f.to_string(), *b)).collect::<Vec<_>>();
        let names = |r: Vec<(String, f32)>| {
            let mut v: Vec<String> = r.into_iter().map(|(f, b)| format!("{f}^{b}")).collect();
            v.sort();
            v
        };
        // `*`: every field but those searching no text and those absent
        let r = resolve_mapping_fields(NAME, &types, &fields(&[("*", 2.0)]), None, &|f| f != "body").unwrap();
        assert_eq!(names(r), ["kw^2", "n.a^2", "n.b^2", "title^2"]);
        // a name is taken as it is, a field reached twice multiplies
        let r = resolve_mapping_fields(NAME, &types, &fields(&[("bin", 1.0), ("body", 3.0), ("t*", 2.0), ("title", 5.0)]), None, &|_| true)
            .unwrap();
        assert_eq!(names(r), ["bin^1", "body^3", "title^10"]);
        let r = resolve_mapping_fields(NAME, &types, &fields(&[("n.*", 1.0), ("missing", 1.0)]), None, &|f| f == "n.b").unwrap();
        assert_eq!(names(r), ["n.b^1"]);
    }

    #[test]
    fn unmapped_fields_match_nothing() {
        let map = crate::dsl::kinds_from_mapping(&json!({"properties": {"title": {"type": "text"}}}));
        let types = FieldTypes::Mapping(&map);
        let m = parse_multi_match(&json!({"query": "x", "fields": ["a", "b"]})).unwrap();
        assert_eq!(m.to_query(&types).unwrap(), Query::MatchNone);
        let m = parse_multi_match(&json!({"query": "x", "fields": ["title", "b"], "type": "phrase"})).unwrap();
        assert_eq!(m.to_query(&types).unwrap(), Query::Term { field: "title".into(), term: b"x".to_vec() });
        // a pattern waits for the shard's reader
        let m = parse_multi_match(&json!({"query": "x", "fields": ["t*"]})).unwrap();
        assert!(matches!(m.to_query(&types).unwrap(), Query::Custom(_)));
    }
}
