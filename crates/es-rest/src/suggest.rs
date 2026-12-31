// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/suggest/: SuggestBuilder, SuggestionBuilder, Suggest,
//   SuggestPhase, Suggester, completion/{CompletionSuggestionBuilder, CompletionSuggestionContext,
//   CompletionSuggester, CompletionSuggestion, FuzzyOptions, RegexOptions, TopSuggestGroupDocsCollector},
//   completion/context/{ContextMappings, ContextMapping, CategoryContextMapping, CategoryQueryContext,
//   GeoContextMapping, GeoQueryContext} (the query side); server/.../index/mapper/CompletionFieldMapper
//   (prefixQuery, fuzzyQuery, regexpQuery); server/.../action/search/SearchPhaseController (mergeSuggest);
//   server/.../common/geo/GeoUtils.java (parsePrecision, checkPrecisionRange)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The search body's `suggest` section with the completion suggester:
// parsed with the body, built against each shard's mapping, run over the
// shard's completion fields (with their context mappings, a context
// query over the query contexts given), reduced across shards, its
// options' hits fetched with the search's hits. The term and phrase
// suggesters are refused explicitly.

use std::collections::HashMap;

use core_codec_lucene::automaton::{self, Automaton};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::suggest_lookup::{self, CompletionWeight, LeafSuggest, TopSuggestDocsCollector};
use es_data::json::{JVal, Node as JNode};
use es_data::mapping::{LeafKind, Mapping};
use es_index::errors::EsException;

use crate::aliases::{unknown_field, xcp};
use crate::dsl;
use crate::fuzziness::Fuzziness;
use crate::json::{java_float, string};

/// FuzzyCompletionQuery / Operations defaults
const DEFAULT_MAX_EDITS: i32 = 1;
const DEFAULT_TRANSPOSITIONS: bool = true;
const DEFAULT_MIN_FUZZY_LENGTH: i32 = 3;
const DEFAULT_NON_FUZZY_PREFIX: i32 = 1;
const DEFAULT_UNICODE_AWARE: bool = false;
const DEFAULT_DETERMINIZE_WORK_LIMIT: i32 = automaton::DEFAULT_DETERMINIZE_WORK_LIMIT;
/// SuggestionSearchContext.SuggestionContext's default size
const DEFAULT_SIZE: i32 = 5;

/// FuzzyOptions
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FuzzyOptions {
    edit_distance: i32,
    transpositions: bool,
    min_length: i32,
    prefix_length: i32,
    unicode_aware: bool,
    max_determinized_states: i32,
}

impl Default for FuzzyOptions {
    fn default() -> Self {
        FuzzyOptions {
            edit_distance: DEFAULT_MAX_EDITS,
            transpositions: DEFAULT_TRANSPOSITIONS,
            min_length: DEFAULT_MIN_FUZZY_LENGTH,
            prefix_length: DEFAULT_NON_FUZZY_PREFIX,
            unicode_aware: DEFAULT_UNICODE_AWARE,
            max_determinized_states: DEFAULT_DETERMINIZE_WORK_LIMIT,
        }
    }
}

/// RegexOptions
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RegexOptions {
    flags: i32,
    max_determinized_states: i32,
}

impl Default for RegexOptions {
    fn default() -> Self {
        RegexOptions { flags: core_codec_lucene::regexp::ALL, max_determinized_states: DEFAULT_DETERMINIZE_WORK_LIMIT }
    }
}

/// CompletionSuggestionBuilder
#[derive(Clone, Debug, Default)]
pub(crate) struct CompletionSpec {
    field: String,
    analyzer: Option<String>,
    size: Option<i32>,
    shard_size: Option<i32>,
    fuzzy: Option<FuzzyOptions>,
    regex: Option<RegexOptions>,
    /// the contexts as given (kept until the field's context mappings read
    /// them)
    contexts: Option<JNode>,
    skip_duplicates: bool,
}

impl CompletionSpec {
    /// CompletionSuggestionBuilder.doWriteTo's options: the contexts as
    /// the compact JSON they were copied into
    fn wire_options(&self) -> es_transport::search::CompletionSuggestionOptions {
        es_transport::search::CompletionSuggestionOptions {
            fuzzy: self.fuzzy.as_ref().map(|f| es_transport::search::CompletionFuzzyOptions {
                transpositions: f.transpositions,
                unicode_aware: f.unicode_aware,
                edit_distance: f.edit_distance,
                min_length: f.min_length,
                prefix_length: f.prefix_length,
                max_determinized_states: f.max_determinized_states,
            }),
            regex: self.regex.as_ref().map(|r| (r.flags, r.max_determinized_states)),
            contexts: self.contexts.as_ref().map(|c| serde_json::to_vec(&crate::admin::to_value(c)).expect("JSON")),
            skip_duplicates: self.skip_duplicates,
        }
    }
}

/// SuggestionBuilder: the suggester and the texts given beside it.
#[derive(Clone, Debug)]
pub(crate) struct Suggestion {
    text: Option<String>,
    prefix: Option<String>,
    regex: Option<String>,
    suggester: Suggester,
}

/// The suggester of a suggestion.
#[derive(Clone, Debug)]
enum Suggester {
    Completion(CompletionSpec),
    Term(crate::term_suggest::TermSpec),
    Phrase(crate::phrase_suggest::PhraseSpec),
}

impl Suggester {
    /// SuggestionBuilder's common fields: field, analyzer, size, shard size
    fn common(&self) -> (&str, Option<&str>, Option<i32>, Option<i32>) {
        match self {
            Suggester::Completion(c) => (&c.field, c.analyzer.as_deref(), c.size, c.shard_size),
            Suggester::Term(t) => (&t.field, t.analyzer.as_deref(), t.size, t.shard_size),
            Suggester::Phrase(p) => (&p.field, p.analyzer.as_deref(), p.size, p.shard_size),
        }
    }
}

impl SuggestSection {
    /// SuggestBuilder as the transport writes it: the global text and the
    /// suggestions in the order of its HashMap
    pub(crate) fn wire(&self) -> Result<es_transport::search::Suggest, String> {
        use es_transport::search::SuggesterOptions;
        let mut suggestions = Vec::with_capacity(self.suggestions.len());
        for (name, s) in &self.suggestions {
            let options = match &s.suggester {
                Suggester::Term(t) => SuggesterOptions::Term(t.wire_options()),
                Suggester::Phrase(p) => SuggesterOptions::Phrase(p.wire_options()),
                Suggester::Completion(c) => SuggesterOptions::Completion(c.wire_options()),
            };
            let (field, analyzer, size, shard_size) = s.suggester.common();
            suggestions.push((
                name.clone(),
                es_transport::search::SuggestionBuilder {
                    field: field.to_string(),
                    text: s.text.clone(),
                    prefix: s.prefix.clone(),
                    regex: s.regex.clone(),
                    analyzer: analyzer.map(str::to_string),
                    size,
                    shard_size,
                    options,
                },
            ));
        }
        Ok(es_transport::search::Suggest { global_text: self.global_text.clone(), suggestions })
    }

    /// The fields the suggestions read.
    pub(crate) fn fields(&self) -> Vec<&str> {
        self.suggestions.iter().map(|(_, s)| s.suggester.common().0).collect()
    }
}

/// SuggestBuilder: the global text and the named suggestions, in the
/// order of its HashMap of them.
#[derive(Clone, Debug, Default)]
pub(crate) struct SuggestSection {
    global_text: Option<String>,
    suggestions: Vec<(String, Suggestion)>,
}

fn at(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

/// SuggestBuilder.fromXContent
pub(crate) fn parse(node: &JNode) -> Result<SuggestSection, EsException> {
    let JVal::Obj(fields) = &node.val else {
        unreachable!("the body's suggest key is read from an object");
    };
    let mut global_text = None;
    let mut named: Vec<(String, Suggestion)> = Vec::new();
    for (name, v) in fields {
        match &v.val {
            JVal::Obj(_) => {
                let suggestion = parse_suggestion(v)?;
                // SuggestBuilder.addSuggestion
                if named.iter().any(|(n, _)| n == name) {
                    return Err(EsException::illegal_argument(format!("already added another suggestion with name [{name}]")));
                }
                named.push((name.clone(), suggestion));
            }
            JVal::Arr(_) => {
                return Err(EsException::parsing(v.line, v.column, format!("unexpected token [START_ARRAY] after [{name}]")));
            }
            _ if name == "text" => global_text = Some(v.val.text().unwrap_or_default()),
            _ => return Err(EsException::illegal_argument(format!("[suggest] does not support [{name}]"))),
        }
    }
    let names: Vec<&str> = named.iter().map(|(n, _)| n.as_str()).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&names);
    let mut slots: Vec<Option<(String, Suggestion)>> = named.into_iter().map(Some).collect();
    let suggestions = order.into_iter().map(|i| slots[i].take().expect("each once")).collect();
    Ok(SuggestSection { global_text, suggestions })
}

/// SuggestionBuilder.fromXContent: the texts, then the one suggester
/// object (the last one given).
fn parse_suggestion(node: &JNode) -> Result<Suggestion, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let (mut text, mut prefix, mut regex) = (None, None, None);
    let mut suggester = None;
    for (name, v) in fields {
        match &v.val {
            JVal::Obj(_) => {
                suggester = Some(match name.as_str() {
                    "completion" => Suggester::Completion(parse_completion(v)?),
                    "term" => Suggester::Term(crate::term_suggest::parse(v)?),
                    "phrase" => Suggester::Phrase(crate::phrase_suggest::parse(v)?),
                    // NamedXContentRegistry.parseNamedObject, where the
                    // parser stands: the object's start
                    _ => {
                        return Err(EsException::java(
                            "named_object_not_found_exception",
                            format!("[{}:{}] unknown field [{name}]", v.line, v.column),
                        ));
                    }
                });
            }
            JVal::Arr(_) => {}
            _ => {
                let value = v.val.text().unwrap_or_default();
                match name.as_str() {
                    "text" => text = Some(value),
                    "prefix" => prefix = Some(value),
                    "regex" => regex = Some(value),
                    _ => return Err(EsException::parsing(v.line, v.column, format!("suggestion does not support [{name}]"))),
                }
            }
        }
    }
    let Some(suggester) = suggester else {
        return Err(EsException::new("parse_exception", "missing suggestion object", 400));
    };
    Ok(Suggestion { text, prefix, regex, suggester })
}

/// A failure of an ObjectParser, where the parser stood.
struct Fail {
    loc: (usize, usize),
    e: EsException,
}

/// ObjectParser.ValueType of each declared field of the parsers here.
fn supports(parser: &str, name: &str, v: &JVal) -> bool {
    let string = matches!(v, JVal::Str(_));
    let number = matches!(v, JVal::Num { .. }) || string;
    let boolean = matches!(v, JVal::Bool(_)) || string;
    match (parser, name) {
        ("completion", "fuzzy") => matches!(v, JVal::Obj(_) | JVal::Bool(_)),
        ("completion", "regex" | "contexts" | "context") => matches!(v, JVal::Obj(_)),
        ("completion", "field" | "analyzer") => string,
        ("completion", "size" | "shard_size") => number,
        ("completion", "skip_duplicates") => boolean,
        ("fuzzy", "min_length" | "max_determinized_states" | "prefix_length") => number,
        ("fuzzy", "unicode_aware" | "transpositions") => boolean,
        ("fuzzy", "fuzziness") | ("regex", "flags" | "flags_value") => {
            matches!(v, JVal::Bool(_) | JVal::Null | JVal::Num { .. } | JVal::Str(_))
        }
        ("regex", "max_determinized_states") => number,
        // GeoQueryContext's parser
        ("geo", "context") => matches!(v, JVal::Obj(_)),
        ("geo", "boost" | "precision" | "lat" | "lon") => number,
        ("geo", "neighbours") => matches!(v, JVal::Arr(_)) || number,
        _ => false,
    }
}

/// The ObjectParser loop over `node`'s fields.
fn object_parser(
    node: &JNode,
    parser: &str,
    declared: &[&str],
    set: &mut dyn FnMut(&str, &JNode) -> Result<(), Fail>,
) -> Result<(), Fail> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    for (name, v) in fields {
        if !declared.contains(&name.as_str()) {
            let key = v.key.unwrap_or(at(v));
            return Err(Fail { loc: at(v), e: xcp(key, unknown_field(parser, name, declared)) });
        }
        if !supports(parser, name, &v.val) {
            let reason = format!("[{parser}] {name} doesn't support values of type: {}", v.val.token_name());
            return Err(Fail { loc: at(v), e: xcp(at(v), reason) });
        }
        if let Err(Fail { loc, e }) = set(name, v) {
            return Err(Fail { loc, e: xcp(loc, format!("[{parser}] failed to parse field [{name}]")).with_cause(e) });
        }
    }
    Ok(())
}

fn int(v: &JNode) -> Result<i32, Fail> {
    crate::documents::int_value(v).map_err(|e| Fail { loc: at(v), e })
}

fn boolean(v: &JNode) -> Result<bool, Fail> {
    crate::documents::bool_value(&v.val).map_err(|e| Fail { loc: at(v), e })
}

fn iae(v: &JNode, reason: &str) -> Fail {
    Fail { loc: at(v), e: EsException::illegal_argument(reason) }
}

/// CompletionSuggestionBuilder.fromXContent
fn parse_completion(node: &JNode) -> Result<CompletionSpec, EsException> {
    const DECLARED: &[&str] =
        &["fuzzy", "regex", "field", "analyzer", "size", "shard_size", "contexts", "context", "skip_duplicates"];
    let mut spec = CompletionSpec::default();
    let mut field = None;
    let mut set = |name: &str, v: &JNode| -> Result<(), Fail> {
        match name {
            "fuzzy" => match &v.val {
                JVal::Bool(b) => {
                    if *b {
                        spec.fuzzy = Some(FuzzyOptions::default());
                    }
                }
                _ => spec.fuzzy = Some(parse_fuzzy(v)?),
            },
            "regex" => spec.regex = Some(parse_regex(v)?),
            "field" => field = Some(v.val.text().unwrap_or_default()),
            "analyzer" => spec.analyzer = Some(v.val.text().unwrap_or_default()),
            // SuggestionBuilder.size / shardSize
            "size" => {
                let n = int(v)?;
                if n <= 0 {
                    return Err(iae(v, "size must be positive"));
                }
                spec.size = Some(n);
            }
            // checked once built (SuggestionContext.setShardSize)
            "shard_size" => spec.shard_size = Some(int(v)?),
            // XContentBuilder.copyCurrentStructure into the builder's
            // bytes, parsed again when built on a shard: locations are
            // those of the object's compact JSON
            "contexts" | "context" => {
                let compact = serde_json::to_string(&crate::admin::to_value(v)).expect("JSON");
                spec.contexts = Some(es_data::json::parse(compact.as_bytes()).expect("JSON it wrote"));
            }
            "skip_duplicates" => spec.skip_duplicates = boolean(v)?,
            other => unreachable!("an undeclared field [{other}]"),
        }
        Ok(())
    };
    object_parser(node, "completion", DECLARED, &mut set).map_err(|f| f.e)?;
    match field {
        Some(f) => {
            spec.field = f;
            Ok(spec)
        }
        None => Err(EsException::new("parse_exception", "the required field option [field] is missing", 400)),
    }
}

/// FuzzyOptions.parse
fn parse_fuzzy(node: &JNode) -> Result<FuzzyOptions, Fail> {
    const DECLARED: &[&str] =
        &["transpositions", "min_length", "prefix_length", "unicode_aware", "max_determinized_states", "fuzziness"];
    let mut o = FuzzyOptions::default();
    let mut set = |name: &str, v: &JNode| -> Result<(), Fail> {
        match name {
            "min_length" => {
                let n = int(v)?;
                if n < 0 {
                    return Err(iae(v, "fuzzyMinLength must not be negative"));
                }
                o.min_length = n;
            }
            "max_determinized_states" => {
                let n = int(v)?;
                if n < 0 {
                    return Err(iae(v, "maxDeterminizedStates must not be negative"));
                }
                o.max_determinized_states = n;
            }
            "unicode_aware" => o.unicode_aware = boolean(v)?,
            "prefix_length" => {
                let n = int(v)?;
                if n < 0 {
                    return Err(iae(v, "fuzzyPrefixLength must not be negative"));
                }
                o.prefix_length = n;
            }
            "transpositions" => o.transpositions = boolean(v)?,
            // Fuzziness.parse, then setFuzziness(Fuzziness.asDistance())
            "fuzziness" => {
                let fuzziness = Fuzziness::parse("fuzzy", &crate::admin::to_value(v))
                    .map_err(|e| Fail { loc: at(v), e: crate::action::dsl_exception(e) })?;
                // asDistance(null): AUTO reads a term of 5 code points
                o.edit_distance = fuzziness.as_distance("12345");
            }
            other => unreachable!("an undeclared field [{other}]"),
        }
        Ok(())
    };
    object_parser(node, "fuzzy", DECLARED, &mut set)?;
    Ok(o)
}

/// RegexOptions.parse
fn parse_regex(node: &JNode) -> Result<RegexOptions, Fail> {
    const DECLARED: &[&str] = &["max_determinized_states", "flags", "flags_value"];
    let mut o = RegexOptions::default();
    let mut set = |name: &str, v: &JNode| -> Result<(), Fail> {
        match (name, &v.val) {
            ("max_determinized_states", _) => {
                let n = int(v)?;
                if n < 0 {
                    return Err(iae(v, "maxDeterminizedStates must not be negative"));
                }
                o.max_determinized_states = n;
            }
            (_, JVal::Str(s)) => {
                o.flags = crate::multi_term::resolve_flags(Some(s))
                    .map_err(|e| Fail { loc: at(v), e: crate::action::dsl_exception(e) })?
            }
            (_, JVal::Num { .. }) => o.flags = int(v)?,
            _ => {
                return Err(Fail {
                    loc: at(v),
                    e: EsException::new("parse_exception", "regex flags supports string or number", 400),
                })
            }
        }
        Ok(())
    };
    object_parser(node, "regex", DECLARED, &mut set)?;
    Ok(o)
}

/// The completion field a suggestion reads: its name and mapping.
struct FieldInfo {
    name: String,
    search_analyzer: String,
    preserve_separators: bool,
    preserve_position_increments: bool,
}

/// CompletionSuggestionContext once built on a shard.
struct Context {
    name: String,
    field: FieldInfo,
    size: usize,
    shard_size: usize,
    text: String,
    prefix: Option<String>,
    regex: Option<String>,
    fuzzy: Option<FuzzyOptions>,
    regex_options: Option<RegexOptions>,
    skip_duplicates: bool,
    /// the field's context mappings (their names, by type id) and the
    /// query contexts given, by type id: (category, boost, prefix)
    contexts: Option<(Vec<String>, Vec<(usize, String, i32, bool)>)>,
}

/// A suggestion built on a shard.
enum Built {
    Completion(Context),
    Term(crate::term_suggest::TermContext),
    Phrase(crate::phrase_suggest::PhraseContext),
}

/// SuggestBuilder.build on a shard: each suggestion's context, in the
/// section's order.
fn build(section: &SuggestSection, types: &dsl::FieldTypes, mapping: &Mapping) -> Result<Vec<Built>, EsException> {
    let dsl::FieldTypes::Mapping(map) = types;
    let mut out = Vec::with_capacity(section.suggestions.len());
    for (name, s) in &section.suggestions {
        let (field, analyzer, size, shard_size) = s.suggester.common();
        // SuggestionBuilder.populateCommonFields
        if !types.is_field_mapped(field) {
            return Err(EsException::illegal_argument(format!("no mapping found for field [{field}]")));
        }
        let named_analyzer = match analyzer {
            Some(analyzer) => match map.analyzers.get(analyzer) {
                es_data::analysis::Resolved::Missing => {
                    return Err(EsException::illegal_argument(format!("analyzer [{analyzer}] doesn't exists")))
                }
                es_data::analysis::Resolved::Found(a) => Some(Ok(a)),
                es_data::analysis::Resolved::NotSupported(e) => Some(Err(e)),
            },
            None => None,
        };
        let field_name = types.resolve(field).to_string();
        let size = size.unwrap_or(DEFAULT_SIZE);
        let shard_size = shard_size.unwrap_or(size.max(5));
        if shard_size <= 0 {
            return Err(EsException::illegal_argument(format!("ShardSize must be positive but was: {shard_size}")));
        }
        let mut text = s.text.clone();
        let mut prefix = s.prefix.clone();
        if s.text.is_some() && s.prefix.is_none() {
            prefix = s.text.clone();
        } else if s.text.is_none() && s.prefix.is_some() {
            text = s.prefix.clone();
        } else if s.text.is_none() && s.regex.is_some() {
            text = s.regex.clone();
        }
        // SuggestBuilder.build: the global text when the suggestion has none
        let missing_text = || EsException::illegal_argument("The required text option is missing");
        let spec = match &s.suggester {
            Suggester::Completion(spec) => spec,
            Suggester::Term(spec) => {
                // the analyzer named, else the field's search analyzer
                let analyzer = match named_analyzer {
                    Some(Ok(a)) => a.analyzer.clone(),
                    Some(Err(e)) => return Err(EsException::not_supported(e.to_string())),
                    None => search_analyzer(types, &field_name, "term")?,
                };
                let text = text.or_else(|| section.global_text.clone()).ok_or_else(missing_text)?;
                out.push(Built::Term(crate::term_suggest::build(name, spec, field_name, analyzer, text, size as usize, shard_size)));
                continue;
            }
            Suggester::Phrase(spec) => {
                // the analyzer named, else the field's search analyzer, and
                // the first shingle filter factory among its filters
                let (analyzer, named) = match named_analyzer {
                    Some(Ok(a)) => (a.analyzer.clone(), Some(a)),
                    Some(Err(e)) => return Err(EsException::not_supported(e.to_string())),
                    None => (search_analyzer(types, &field_name, "phrase")?, search_named(types, &field_name)),
                };
                let shingle = named.as_ref().and_then(|a| a.components.as_ref()).and_then(|c| c.shingle);
                let mut ctx = crate::phrase_suggest::build(
                    name,
                    spec,
                    field_name,
                    analyzer,
                    shingle,
                    &map.analyzers,
                    size as usize,
                    shard_size,
                )?;
                ctx.set_text(text.or_else(|| section.global_text.clone()).ok_or_else(missing_text)?);
                out.push(Built::Phrase(ctx));
                continue;
            }
        };
        // CompletionSuggestionBuilder.build
        let completion = match mapping.lookup(&field_name).map(|f| &f.kind) {
            Some(LeafKind::Completion(c)) => c,
            _ => {
                return Err(EsException::illegal_argument(format!("Field [{}] is not a completion suggest field", spec.field)))
            }
        };
        // an option of a nested document is fetched as a nested hit (its
        // root's _id and its nested identity), which this fetch does not do
        if let Some(nested) = mapping.nested_parent(&field_name) {
            return Err(EsException::not_supported(format!(
                "a completion suggestion over the field [{field_name}] inside the nested object [{nested}] is not supported yet"
            )));
        }
        let contexts = match (&completion.contexts, &spec.contexts) {
            (Some(mappings), given) => {
                let names: Vec<String> = mappings.iter().map(|m| m.name.clone()).collect();
                let query = match given {
                    Some(given) => parse_query_contexts(given, mappings)?,
                    None => Vec::new(),
                };
                Some((names, query))
            }
            (None, Some(_)) => {
                return Err(EsException::illegal_argument(format!("suggester [{field_name}] doesn't expect any context")))
            }
            (None, None) => None,
        };
        let text = text.or_else(|| section.global_text.clone()).ok_or_else(missing_text)?;
        out.push(Built::Completion(Context {
            name: name.clone(),
            field: FieldInfo {
                name: field_name,
                search_analyzer: completion.search_analyzer_name().to_string(),
                preserve_separators: completion.preserve_separators,
                preserve_position_increments: completion.preserve_position_increments,
            },
            size: size as usize,
            shard_size: shard_size as usize,
            text,
            prefix,
            regex: s.regex.clone(),
            fuzzy: spec.fuzzy.clone(),
            regex_options: spec.regex.clone(),
            skip_duplicates: spec.skip_duplicates,
            contexts,
        }));
    }
    Ok(out)
}

/// TextSearchInfo.searchAnalyzer of the field a term or phrase suggestion
/// reads: a text field's search analyzer, a keyword field's (its
/// normalizer, or the keyword analyzer), Lucene.KEYWORD_ANALYZER for the
/// numeric, date, boolean and ip types (SIMPLE_MATCH_ONLY /
/// SIMPLE_MATCH_WITHOUT_TERMS).
fn search_analyzer(types: &dsl::FieldTypes, field: &str, kind: &str) -> Result<core_analysis_lucene::Analyzer, EsException> {
    use core_analysis_lucene::Analyzer;
    let unsupported =
        |ty: &str| EsException::not_supported(format!("{kind} suggestions on a field of type [{ty}] are not supported yet"));
    let Some(f) = types.mapped(field) else {
        return Err(unsupported("flattened key"));
    };
    match f.type_name {
        "text" if f.kind != dsl::FieldKind::Unsupported => Ok(f.search_analyzer.clone()),
        "keyword" => Ok(f.keyword_search.as_ref().map_or(Analyzer::Keyword, |a| a.analyzer.clone())),
        "long" | "integer" | "short" | "byte" | "double" | "float" | "half_float" | "unsigned_long" | "scaled_float" | "date"
        | "date_nanos" | "boolean" | "ip" => Ok(Analyzer::Keyword),
        "" => Err(unsupported("unknown")),
        other => Err(unsupported(other)),
    }
}

/// The named analyzer behind a field's search analyzer, when it has one
/// (a text field's, a keyword field's normalizer)
fn search_named(types: &dsl::FieldTypes, field: &str) -> Option<std::sync::Arc<es_data::analysis::NamedAnalyzer>> {
    let f = types.mapped(field)?;
    match f.type_name {
        "text" | es_data::mapping::annotated_text::ANNOTATED_TEXT => f.search_named.clone(),
        "keyword" => f.keyword_search.clone(),
        _ => None,
    }
}

/// CompletionSuggestionBuilder.parseContextBytes: each named context's
/// query contexts (ContextMapping.parseQueryContext: an array of them or
/// one), with the type id of the mapping its name resolves to (the last of
/// a repeated name, ContextMappings' name map), in the order given.
fn parse_query_contexts(
    given: &JNode,
    mappings: &[es_data::mapping::completion::ContextMapping],
) -> Result<Vec<(usize, String, i32, bool)>, EsException> {
    let JVal::Obj(by_name) = &given.val else { unreachable!("an object, as the parser declares it") };
    // Maps.newMapWithExpectedSize: a context named again replaces the
    // first one's
    let mut parsed: Vec<(String, Vec<(String, i32, bool)>)> = Vec::new();
    for (name, v) in by_name {
        // ContextMappings.get: the last mapping of the name
        let Some(mapping) = mappings.iter().rev().find(|m| &m.name == name) else {
            let mut keys: Vec<&str> = mappings.iter().map(|m| m.name.as_str()).collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            keys.dedup();
            return Err(EsException::illegal_argument(format!(
                "Unknown context name [{name}], must be one of [{}]",
                keys.join(", ")
            )));
        };
        let one = |v: &JNode| -> Result<Vec<(String, i32, bool)>, EsException> {
            match mapping.kind {
                es_data::mapping::completion::ContextKind::Category => Ok(vec![category_query_context(v)?]),
                es_data::mapping::completion::ContextKind::Geo { precision } => geo_query_contexts(v, precision),
            }
        };
        let mut list = Vec::new();
        match &v.val {
            JVal::Arr(items) => {
                for item in items {
                    list.extend(one(item)?);
                }
            }
            _ => list.extend(one(v)?),
        }
        match parsed.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = list,
            None => parsed.push((name.clone(), list)),
        }
    }
    // ContextMappings.toContextQuery: by type id, each mapping's by name
    let mut out = Vec::new();
    for (type_id, m) in mappings.iter().enumerate() {
        if let Some((_, list)) = parsed.iter().find(|(n, _)| *n == m.name) {
            out.extend(list.iter().map(|(c, boost, prefix)| (type_id, c.clone(), *boost, *prefix)));
        }
    }
    Ok(out)
}

/// CategoryQueryContext.fromXContent: a string, number or boolean (the
/// category), or an object of context, boost (> 0) and prefix; any failure
/// of the object's parser is reported as one.
fn category_query_context(v: &JNode) -> Result<(String, i32, bool), EsException> {
    let unparsable = || EsException::java("x_content_parse_exception", "category context must be a string, number or boolean");
    match &v.val {
        JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_) => Ok((v.val.text().expect("a scalar"), 1, false)),
        JVal::Obj(fields) => {
            let (mut category, mut boost, mut prefix) = (None, 1, false);
            for (name, f) in fields {
                match (name.as_str(), &f.val) {
                    ("context", JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_)) => category = f.val.text(),
                    ("boost", JVal::Num { .. } | JVal::Str(_)) => {
                        boost = crate::documents::int_value(f).map_err(|_| unparsable())?;
                        if boost <= 0 {
                            return Err(unparsable());
                        }
                    }
                    ("prefix", JVal::Bool(_) | JVal::Str(_)) => {
                        prefix = crate::documents::bool_value(&f.val).map_err(|_| unparsable())?
                    }
                    _ => return Err(unparsable()),
                }
            }
            // Builder.build: Objects.requireNonNull
            match category {
                Some(c) => Ok((c, boost, prefix)),
                None => Err(EsException { status: 500, ..EsException::java("null_pointer_exception", "category must not be null") }),
            }
        }
        _ => Err(EsException::java("x_content_parse_exception", "category context must be an object, string, number or boolean")),
    }
}

/// GeoQueryContext.fromXContent, then GeoContextMapping
/// .toInternalQueryContexts against the mapping's precision: the point's
/// geohash at the lesser of the two precisions, with its neighbours when
/// none are asked for and it is at the mapping's precision, or each asked
/// neighbour level's cell (shorter than the geohash) and its neighbours;
/// each a prefix context when shorter than the mapping's precision.
fn geo_query_contexts(v: &JNode, mapping_precision: i32) -> Result<Vec<(String, i32, bool)>, EsException> {
    let doc_error = |e: es_data::document::DocError| EsException::from(e);
    let (point, boost, precision, neighbours) = match &v.val {
        JVal::Obj(_) => {
            const DECLARED: &[&str] = &["context", "boost", "precision", "neighbours", "lat", "lon"];
            let (mut point, mut boost, mut precision, mut neighbours) = (None, 1, 12, Vec::new());
            let (mut lat, mut lon) = (f64::NAN, f64::NAN);
            let mut set = |name: &str, f: &JNode| -> Result<(), Fail> {
                let fail = |e: EsException| Fail { loc: at(f), e };
                match name {
                    "context" => point = Some(es_data::geo::parse_point(f, false).map_err(|e| fail(doc_error(e)))?),
                    "boost" => {
                        boost = int(f)?;
                        if boost <= 0 {
                            return Err(iae(f, "boost must be greater than 0"));
                        }
                    }
                    "precision" => {
                        precision = parse_precision(f).map_err(fail)?;
                        if !(1..=12).contains(&precision) {
                            return Err(iae(f, "precision must be between 1 and 12"));
                        }
                    }
                    "neighbours" => {
                        let items: Vec<&JNode> = match &f.val {
                            JVal::Arr(items) => items.iter().collect(),
                            _ => vec![f],
                        };
                        // an item fails where it stands; the values are
                        // checked once the array is read, at its end
                        let mut levels = Vec::with_capacity(items.len());
                        for item in items {
                            levels.push(parse_precision(item).map_err(|e| Fail { loc: at(item), e })?);
                        }
                        if levels.iter().any(|n| !(1..=12).contains(n)) {
                            return Err(Fail { loc: f.end, e: EsException::illegal_argument("neighbour value must be between 1 and 12") });
                        }
                        neighbours = levels;
                    }
                    _ => {
                        let d = match &f.val {
                            JVal::Num { raw, .. } => raw.parse::<f64>().expect("a JSON number"),
                            JVal::Str(text) => match es_data::java_fmt::java_parse_double(text) {
                                Ok(d) => d,
                                Err(es_data::java_fmt::JavaNumberError::Format(m)) => {
                                    return Err(fail(EsException::java("number_format_exception", m)))
                                }
                                Err(es_data::java_fmt::JavaNumberError::Unsupported(m)) => return Err(fail(EsException::not_supported(m))),
                            },
                            _ => unreachable!("a number, as the parser declares it"),
                        };
                        if name == "lat" {
                            lat = d;
                        } else {
                            lon = d;
                        }
                    }
                }
                Ok(())
            };
            object_parser(v, "geo", DECLARED, &mut set).map_err(|f| f.e)?;
            // Builder.build
            if point.is_none() && !lat.is_nan() && !lon.is_nan() {
                point = Some(es_data::geo::GeoPoint { lat, lon });
            }
            (point, boost, precision, neighbours)
        }
        JVal::Str(geohash) => (Some(es_data::geo::reset_from_geohash(geohash).map_err(doc_error)?), 1, 12, Vec::new()),
        _ => return Err(EsException::new("parse_exception", "geo context must be an object or string", 400)),
    };
    let Some(point) = point else {
        return Err(EsException { status: 500, ..EsException::java("null_pointer_exception", "geoPoint must not be null") });
    };
    let geohash = es_data::geo::string_encode(point.lon, point.lat, mapping_precision.min(precision));
    let mut locations = vec![geohash.clone()];
    let add = |l: String, locations: &mut Vec<String>| {
        if !locations.contains(&l) {
            locations.push(l);
        }
    };
    if neighbours.is_empty() && geohash.len() as i32 == mapping_precision {
        for n in es_data::geo::neighbors(&geohash) {
            add(n, &mut locations);
        }
    } else {
        for level in neighbours.iter().filter(|&&n| (n as usize) < geohash.len()) {
            let truncated = geohash[..*level as usize].to_string();
            add(truncated.clone(), &mut locations);
            for n in es_data::geo::neighbors(&truncated) {
                add(n, &mut locations);
            }
        }
    }
    Ok(locations.into_iter().map(|l| {
        let prefix = (l.len() as i32) < mapping_precision;
        (l, boost, prefix)
    }).collect())
}

/// GeoUtils.parsePrecision: a number is a level; a string a level when an
/// integer, else a distance whose level must be within 1 to 12.
fn parse_precision(v: &JNode) -> Result<i32, EsException> {
    match &v.val {
        JVal::Num { .. } => crate::documents::int_value(v),
        _ => {
            let text = v.val.text().unwrap_or_default();
            if let Ok(level) = text.parse::<i32>() {
                return Ok(level);
            }
            let meters = es_data::geo::parse_distance_meters(&text).map_err(|e| match e {
                es_data::java_fmt::JavaNumberError::Format(m) => EsException::java("number_format_exception", m),
                es_data::java_fmt::JavaNumberError::Unsupported(m) => EsException::not_supported(m),
            })?;
            let level = es_data::geo::geohash_levels_for_precision(meters);
            if !(1..=12).contains(&level) {
                return Err(EsException::illegal_argument(format!("precision too high [{text}]")).with_cause(
                    EsException::illegal_argument(format!(
                        "Invalid geohash aggregation precision of {level}. Must be between 1 and 12."
                    )),
                ));
            }
            Ok(level)
        }
    }
}

/// A built section, ready to run on the shard's reader.
pub(crate) struct ShardSuggest {
    contexts: Vec<Built>,
    mapping: std::sync::Arc<Mapping>,
}

/// SuggestBuilder.build against the shard's mapping (SearchService
/// .parseSource).
pub(crate) fn build_on_shard(
    section: &SuggestSection,
    types: &dsl::FieldTypes,
    mapping: Option<std::sync::Arc<Mapping>>,
) -> Result<ShardSuggest, EsException> {
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported("suggesting over an index given by its directory is not supported yet"));
    };
    let contexts = build(section, types, &mapping)?;
    Ok(ShardSuggest { contexts, mapping })
}

/// A shard's option: its document (the shard's doc id), surface form,
/// score and contexts (by name, each name's values, in the order of
/// ContextMappings.getNamedContexts' HashMap and HashSets).
#[derive(Clone, Debug)]
pub(crate) struct ShardOption {
    pub(crate) doc: i32,
    pub(crate) text: String,
    pub(crate) score: f32,
    pub(crate) contexts: Vec<(String, Vec<String>)>,
}

/// ContextMappings.getNamedContexts: each raw context's type id (its first
/// char) names its mapping; a HashMap sized for the raw contexts, a
/// HashSet of values per name.
fn named_contexts(names: &[String], raw: &[String]) -> Vec<(String, Vec<String>)> {
    use core_codec_lucene::java_hash::JavaHashSet;
    if raw.is_empty() {
        return Vec::new();
    }
    // Maps.capacity
    let n = raw.len();
    let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
    let mut keys = JavaHashSet::with_capacity(capacity);
    let mut values: Vec<(String, JavaHashSet)> = Vec::new();
    for context in raw {
        let mut chars = context.chars();
        let type_id = chars.next().expect("a typed context") as usize;
        let name = &names[type_id];
        keys.compute_if_absent(name);
        let slot = match values.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None => {
                values.push((name.clone(), JavaHashSet::new()));
                values.len() - 1
            }
        };
        values[slot].1.insert(chars.as_str());
    }
    keys.iter()
        .map(|k| {
            let set = &values.iter().find(|(n, _)| n == k).expect("a name's values").1;
            (k.to_string(), set.iter().map(str::to_string).collect())
        })
        .collect()
}

/// A shard's suggestion.
#[derive(Clone, Debug)]
pub(crate) enum ShardSuggestion {
    Completion(CompletionShard),
    Term(crate::term_suggest::TermSuggestion),
    Phrase(crate::phrase_suggest::PhraseSuggestion),
}

impl ShardSuggestion {
    fn name(&self) -> &str {
        match self {
            ShardSuggestion::Completion(c) => &c.name,
            ShardSuggestion::Term(t) => &t.name,
            ShardSuggestion::Phrase(p) => &p.name,
        }
    }
}

/// A shard's suggestions as another node sent them
pub(crate) fn from_wire(list: Vec<es_transport::search::SuggestionResult>) -> Vec<ShardSuggestion> {
    use es_transport::search::SuggestionKind;
    list.into_iter()
        .map(|s| match s.kind {
            SuggestionKind::Term { sort } => ShardSuggestion::Term(crate::term_suggest::TermSuggestion::from_wire(s, sort)),
            SuggestionKind::Phrase => ShardSuggestion::Phrase(crate::phrase_suggest::PhraseSuggestion::from_wire(s)),
            SuggestionKind::Completion { skip_duplicates } => ShardSuggestion::Completion(CompletionShard::from_wire(s, skip_duplicates)),
        })
        .collect()
}

impl CompletionShard {
    /// A shard's CompletionSuggestion as another node sent it: its one
    /// entry's text and options
    fn from_wire(s: es_transport::search::SuggestionResult, skip_duplicates: bool) -> CompletionShard {
        let entry = s.entries.into_iter().next();
        CompletionShard {
            name: s.name,
            text: entry.as_ref().map(|e| e.text.clone()).unwrap_or_default(),
            size: s.size.max(0) as usize,
            skip_duplicates,
            options: entry
                .map(|e| e.options)
                .unwrap_or_default()
                .into_iter()
                .map(|o| ShardOption { doc: o.doc, text: o.text, score: o.score, contexts: o.contexts })
                .collect(),
        }
    }

    /// The suggestion in its wire form: one entry, the whole text
    fn wire(&self) -> es_transport::search::SuggestionResult {
        es_transport::search::SuggestionResult {
            name: self.name.clone(),
            size: self.size as i32,
            entries: vec![es_transport::search::SuggestionEntry {
                text: self.text.clone(),
                offset: 0,
                length: self.text.encode_utf16().count() as i32,
                options: self
                    .options
                    .iter()
                    .map(|o| es_transport::search::SuggestionOption {
                        text: o.text.clone(),
                        highlighted: None,
                        score: o.score,
                        collate_match: None,
                        freq: 0,
                        doc: o.doc,
                        contexts: o.contexts.clone(),
                    })
                    .collect(),
                cutoff: 0.0,
            }],
            kind: es_transport::search::SuggestionKind::Completion { skip_duplicates: self.skip_duplicates },
        }
    }
}

/// A shard's suggestions in their wire form: ordered by name (as Suggest
/// sorts them)
pub(crate) fn wire_suggestions(mut list: Vec<ShardSuggestion>) -> Vec<es_transport::search::SuggestionResult> {
    list.sort_by(|a, b| a.name().encode_utf16().cmp(b.name().encode_utf16()));
    list.iter()
        .map(|s| match s {
            ShardSuggestion::Term(t) => t.wire(),
            ShardSuggestion::Phrase(p) => p.wire(),
            ShardSuggestion::Completion(c) => c.wire(),
        })
        .collect()
}

/// A shard's CompletionSuggestion: one entry.
#[derive(Clone, Debug)]
pub(crate) struct CompletionShard {
    name: String,
    text: String,
    size: usize,
    skip_duplicates: bool,
    options: Vec<ShardOption>,
}

/// CompletionQuery.validate on the term's text
fn validate(text: &str) -> Result<(), EsException> {
    for c in text.encode_utf16() {
        match c {
            0x1e => {
                return Err(EsException::illegal_argument(
                    "Term text cannot contain HOLE character U+001E; this character is reserved",
                ))
            }
            0x1f => {
                return Err(EsException::illegal_argument(
                    "Term text cannot contain unit separator character U+001F; this character is reserved",
                ))
            }
            _ => {}
        }
    }
    Ok(())
}

/// The exception RegExp or the determinization throws, as is (the suggest
/// phase does not wrap it).
fn automaton_exception(e: automaton::AutomatonError) -> EsException {
    match e {
        automaton::AutomatonError::IllegalArgument(m) => EsException::illegal_argument(m),
        automaton::AutomatonError::IllegalArgumentNumberFormat { message, number_format } => {
            EsException::illegal_argument(message).with_cause(es_index::settings::analysis_number_format(number_format))
        }
        automaton::AutomatonError::NumberFormat(m) => EsException::java("number_format_exception", m),
        e @ automaton::AutomatonError::TooComplex { .. } => {
            EsException { status: 500, ..EsException::java("too_complex_to_determinize_exception", e.message()) }
        }
        automaton::AutomatonError::Unsupported(m) => EsException::not_supported(m),
    }
}

/// The analyzed form the field's search analyzer gives (the completion
/// analyzer's ConcatenateGraphFilter over it).
fn analyzed(mapping: &Mapping, field: &FieldInfo, text: &str) -> Result<Option<Vec<u8>>, EsException> {
    let analyzer = mapping.analysis.analyzer(&field.search_analyzer);
    let tokens = analyzer.analyze(text);
    core_analysis_lucene::concatenate_graph::concatenate(&tokens, field.preserve_separators, field.preserve_position_increments)
        .map_err(EsException::not_supported)
}

/// CompletionSuggestionContext.toQuery: the query's automaton and weight.
fn to_query(mapping: &Mapping, ctx: &Context) -> Result<(Automaton, CompletionWeight), EsException> {
    let prefix_query = |value: &str| -> Result<(Automaton, CompletionWeight), EsException> {
        validate(value)?;
        let form = analyzed(mapping, &ctx.field, value)?;
        match &ctx.fuzzy {
            None => Ok((suggest_lookup::prefix_automaton(form.as_deref()), CompletionWeight::Plain)),
            Some(f) if f.unicode_aware => {
                Err(EsException::not_supported("a fuzzy completion suggestion with [unicode_aware] is not supported yet"))
            }
            Some(f) => Ok(suggest_lookup::fuzzy_automaton(
                form.as_deref(),
                f.edit_distance,
                f.transpositions,
                f.prefix_length as usize,
                f.min_length as usize,
            )),
        }
    };
    let (a, weight) = if let Some(prefix) = &ctx.prefix {
        prefix_query(prefix)?
    } else if let Some(regex) = &ctx.regex {
        if ctx.fuzzy.is_some() {
            return Err(EsException::illegal_argument("can not use 'fuzzy' options with 'regex"));
        }
        let options = ctx.regex_options.clone().unwrap_or_default();
        validate(regex)?;
        let a = suggest_lookup::regex_automaton(regex, options.flags, options.max_determinized_states)
            .map_err(automaton_exception)?;
        (a, CompletionWeight::Plain)
    } else {
        prefix_query(&ctx.text)?
    };
    let Some((_, query)) = &ctx.contexts else {
        return Ok((a, weight));
    };
    // ContextMappings.toContextQuery: each query context typed (its
    // mapping's index as a char), checked as ContextQuery.addContext
    // checks it
    let mut contexts = Vec::with_capacity(query.len());
    for (type_id, category, boost, prefix) in query {
        let type_char = char::from_u32(*type_id as u32).expect("a context mapping index");
        let typed = format!("{type_char}{category}");
        core_codec_lucene::completion::validate_context(&typed).map_err(EsException::illegal_argument)?;
        contexts.push((typed.into_bytes(), *boost as f32, !*prefix));
    }
    if contexts.is_empty() {
        return Err(EsException::illegal_argument("Missing mandatory contexts in context query"));
    }
    suggest_lookup::context_query(a, weight, &contexts).map_err(automaton_exception)
}

impl ShardSuggest {
    /// SuggestPhase.execute: each suggestion over the shard's reader.
    pub(crate) fn execute(&self, reader: &mut IndexReader) -> Result<Vec<ShardSuggestion>, EsException> {
        let mut out = Vec::with_capacity(self.contexts.len());
        for built in &self.contexts {
            let ctx = match built {
                Built::Completion(ctx) => ctx,
                Built::Term(term) => {
                    out.push(ShardSuggestion::Term(term.execute(reader)?));
                    continue;
                }
                Built::Phrase(phrase) => {
                    out.push(ShardSuggestion::Phrase(phrase.execute(reader)?));
                    continue;
                }
            };
            let mut suggestion = CompletionShard {
                name: ctx.name.clone(),
                text: ctx.text.clone(),
                size: ctx.size,
                skip_duplicates: ctx.skip_duplicates,
                options: Vec::new(),
            };
            // Suggester.execute: an empty shard answers an empty suggestion
            if reader.num_docs() > 0 {
                suggestion.options = self.lookup(ctx, reader)?;
            }
            out.push(ShardSuggestion::Completion(suggestion));
        }
        Ok(out)
    }

    /// CompletionSuggester.innerExecute
    fn lookup(&self, ctx: &Context, reader: &IndexReader) -> Result<Vec<ShardOption>, EsException> {
        let (automaton, weight) = to_query(&self.mapping, ctx)?;
        let group = TopSuggestGroupDocsCollector::default();
        let mut collector = TopSuggestDocsCollector::with_hook(ctx.shard_size, ctx.skip_duplicates, group);
        let failure = |e: &dyn std::fmt::Display| EsException::internal(format!("I/O exception during suggest phase: {e}"));
        for leaf in &reader.leaves {
            let Some(suggester) = leaf.seg.completion_suggester(&ctx.field.name).map_err(|e| failure(&e))? else {
                continue;
            };
            let num_docs = match &leaf.live {
                None => leaf.seg.max_doc,
                Some(bits) => bits.iter().filter(|b| **b).count() as i32,
            };
            let leaf_suggest =
                LeafSuggest { suggester: &suggester, live_docs: leaf.live.as_deref(), num_docs, max_doc: leaf.seg.max_doc };
            collector.set_doc_base(leaf.doc_base);
            // a CollectionTerminatedException ends the leaf's collection
            let _ = suggest_lookup::lookup(&leaf_suggest, &automaton, &weight, &mut collector).map_err(|e| failure(&e))?;
            collector.finish_leaf();
        }
        Ok(collector
            .get()
            .into_iter()
            .take(ctx.size)
            .map(|d| {
                let contexts = match &ctx.contexts {
                    Some((names, _)) => named_contexts(names, collector.hook().contexts(d.doc)),
                    None => Vec::new(),
                };
                ShardOption { doc: d.doc, text: d.key, score: d.score, contexts }
            })
            .collect())
    }
}

/// TopSuggestGroupDocsCollector: a document is collected once, with its
/// first suggestion, and the contexts of all its suggestions are kept, in
/// collection order (the order getContexts gives them).
#[derive(Default)]
struct TopSuggestGroupDocsCollector {
    doc_contexts: HashMap<i32, Vec<String>>,
}

impl TopSuggestGroupDocsCollector {
    fn contexts(&self, doc: i32) -> &[String] {
        self.doc_contexts.get(&doc).map_or(&[], Vec::as_slice)
    }
}

impl suggest_lookup::CollectHook for TopSuggestGroupDocsCollector {
    fn collect(&mut self, doc: i32, _key: &str, context: Option<&str>, _score: f32) -> bool {
        let is_new = !self.doc_contexts.contains_key(&doc);
        self.doc_contexts.entry(doc).or_default().extend(context.map(str::to_string));
        is_new
    }
}

/// CompletionSuggestionBuilder.SUGGESTION_NAME, the writeable name of a
/// CompletionSuggestion
const SUGGESTION_NAME: &str = "completion";

/// A reduced option: the shard it comes from with its document.
#[derive(Clone, Debug)]
pub(crate) struct ReducedOption {
    pub(crate) shard: usize,
    pub(crate) doc: i32,
    pub(crate) text: String,
    pub(crate) score: f32,
    pub(crate) contexts: Vec<(String, Vec<String>)>,
}

/// A reduced suggestion.
#[derive(Clone, Debug)]
pub(crate) enum Reduced {
    Completion(ReducedCompletion),
    Term(crate::term_suggest::TermSuggestion),
    Phrase(crate::phrase_suggest::PhraseSuggestion),
}

impl Reduced {
    fn name(&self) -> &str {
        match self {
            Reduced::Completion(c) => &c.name,
            Reduced::Term(t) => &t.name,
            Reduced::Phrase(p) => &p.name,
        }
    }

    /// The options whose hits the fetch phase loads (a completion
    /// suggestion's).
    pub(crate) fn hit_options(&self) -> &[ReducedOption] {
        match self {
            Reduced::Completion(c) => &c.options,
            Reduced::Term(_) | Reduced::Phrase(_) => &[],
        }
    }
}

/// A reduced completion suggestion, its options' hits to fetch.
#[derive(Clone, Debug)]
pub(crate) struct ReducedCompletion {
    name: String,
    text: String,
    pub(crate) options: Vec<ReducedOption>,
}

/// Suggest.COMPARATOR: the higher score first, then the text (by its
/// UTF-8 bytes)
fn option_compare(a: &ReducedOption, b: &ReducedOption) -> std::cmp::Ordering {
    b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.text.as_bytes().cmp(b.text.as_bytes()))
}

/// SearchPhaseController.reducedQueryPhase's suggestions: grouped by
/// name, each reduced (CompletionSuggestion.reduce, Suggestion.reduce),
/// sorted by name (new Suggest).
pub(crate) fn reduce(per_shard: Vec<Vec<ShardSuggestion>>) -> Result<Vec<Reduced>, EsException> {
    let mut grouped: Vec<(String, Vec<(usize, ShardSuggestion)>)> = Vec::new();
    for (shard, suggestions) in per_shard.into_iter().enumerate() {
        for s in suggestions {
            match grouped.iter_mut().find(|(n, _)| n == s.name()) {
                Some((_, list)) => list.push((shard, s)),
                None => grouped.push((s.name().to_string(), vec![(shard, s)])),
            }
        }
    }
    let mut out: Vec<Reduced> = Vec::with_capacity(grouped.len());
    for (name, list) in grouped {
        let list: Vec<(usize, CompletionShard)> = match list[0].1 {
            ShardSuggestion::Term(_) => {
                let terms = list
                    .into_iter()
                    .map(|(_, s)| match s {
                        ShardSuggestion::Term(t) => t,
                        _ => unreachable!("one suggester per name"),
                    })
                    .collect();
                out.push(Reduced::Term(crate::term_suggest::reduce(terms)?));
                continue;
            }
            ShardSuggestion::Phrase(_) => {
                let phrases = list
                    .into_iter()
                    .map(|(_, s)| match s {
                        ShardSuggestion::Phrase(p) => p,
                        _ => unreachable!("one suggester per name"),
                    })
                    .collect();
                out.push(Reduced::Phrase(crate::phrase_suggest::reduce(phrases)?));
                continue;
            }
            ShardSuggestion::Completion(_) => list
                .into_iter()
                .map(|(shard, s)| match s {
                    ShardSuggestion::Completion(c) => (shard, c),
                    _ => unreachable!("one suggester per name"),
                })
                .collect(),
        };
        out.push(Reduced::Completion(reduce_completion(name, list)));
    }
    out.sort_by(|a, b| a.name().encode_utf16().cmp(b.name().encode_utf16()));
    Ok(out)
}

/// CompletionSuggestion.reduce of one name's shard suggestions.
fn reduce_completion(name: String, list: Vec<(usize, CompletionShard)>) -> ReducedCompletion {
    let (leader_shard, leader) = &list[0];
    let with_shard = |shard: usize, o: &ShardOption| ReducedOption {
        shard,
        doc: o.doc,
        text: o.text.clone(),
        score: o.score,
        contexts: o.contexts.clone(),
    };
    if list.len() == 1 {
        let options = leader.options.iter().map(|o| with_shard(*leader_shard, o)).collect();
        return ReducedCompletion { name, text: leader.text.clone(), options };
    }
    // OptionPriorityQueue over each shard's options in order
    let mut cursors: Vec<(usize, std::iter::Peekable<std::slice::Iter<ShardOption>>)> =
        list.iter().map(|(shard, s)| (*shard, s.options.iter().peekable())).collect();
    let mut seen = std::collections::HashSet::new();
    let mut options = Vec::new();
    loop {
        let mut best: Option<(usize, ReducedOption)> = None;
        for (i, (shard, it)) in cursors.iter_mut().enumerate() {
            if let Some(o) = it.peek() {
                let candidate = with_shard(*shard, o);
                let better = match &best {
                    None => true,
                    Some((_, b)) => match option_compare(&candidate, b) {
                        std::cmp::Ordering::Less => true,
                        std::cmp::Ordering::Greater => false,
                        std::cmp::Ordering::Equal => {
                            (candidate.shard, candidate.doc) < (b.shard, b.doc)
                        }
                    },
                };
                if better {
                    best = Some((i, candidate));
                }
            }
        }
        let Some((i, current)) = best else { break };
        cursors[i].1.next();
        if !leader.skip_duplicates || seen.insert(current.text.clone()) {
            options.push(current);
            if options.len() >= leader.size {
                break;
            }
        }
    }
    ReducedCompletion { name, text: leader.text.clone(), options }
}

/// Suggest.toXContent: each suggestion's entry with its options, each
/// option's text before its hit (`hits`: the fetched hits of the options,
/// in order, as SearchHit renders them).
pub(crate) fn render(reduced: &[Reduced], hits: &[String], typed_keys: bool) -> String {
    let mut hits = hits.iter();
    let mut out = String::from(r#""suggest":{"#);
    for (i, s) in reduced.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let s = match s {
            Reduced::Completion(s) => s,
            // Suggestion.toXContent: `term#name` with typed_keys
            Reduced::Term(t) => {
                let key = if typed_keys { format!("{}#{}", crate::term_suggest::SUGGESTION_NAME, t.name) } else { t.name.clone() };
                out.push_str(&crate::term_suggest::render(t, &key));
                continue;
            }
            // `phrase#name` with typed_keys
            Reduced::Phrase(p) => {
                let key = if typed_keys { format!("{}#{}", crate::phrase_suggest::SUGGESTION_NAME, p.name) } else { p.name.clone() };
                out.push_str(&crate::phrase_suggest::render(p, &key));
                continue;
            }
        };
        let length = s.text.encode_utf16().count();
        // Suggestion.toXContent: `completion#name` with typed_keys
        let key = if typed_keys { format!("{}#{}", SUGGESTION_NAME, s.name) } else { s.name.clone() };
        out.push_str(&format!(r#"{}:[{{"text":{},"offset":0,"length":{length},"options":["#, string(&key), string(&s.text)));
        for (j, o) in s.options.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            match hits.next() {
                // the hit's own fields after the option's text
                Some(hit) => out.push_str(&format!(r#"{{"text":{},{}"#, string(&o.text), &hit[1..hit.len() - 1])),
                // Option.toXContent of an option without its hit
                None => out.push_str(&format!(r#"{{"text":{},"score":{}"#, string(&o.text), java_float(o.score))),
            }
            // then its contexts, when it has any
            if !o.contexts.is_empty() {
                out.push_str(r#","contexts":{"#);
                for (k, (name, values)) in o.contexts.iter().enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    let values: Vec<String> = values.iter().map(|v| string(v)).collect();
                    out.push_str(&format!("{}:[{}]", string(name), values.join(",")));
                }
                out.push('}');
            }
            out.push('}');
        }
        out.push_str("]}]");
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(json: &str) -> JNode {
        es_data::json::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn group_collector_takes_a_document_once_with_all_its_contexts() {
        use suggest_lookup::CollectHook;
        let mut g = TopSuggestGroupDocsCollector::default();
        assert!(g.collect(3, "a", Some("\u{0}red"), 2.0));
        assert!(!g.collect(3, "b", Some("\u{0}blue"), 1.0));
        assert!(!g.collect(3, "c", None, 1.0));
        assert!(g.collect(4, "a", None, 1.0));
        assert_eq!(g.contexts(3), ["\u{0}red", "\u{0}blue"]);
        assert!(g.contexts(4).is_empty() && g.contexts(5).is_empty());
    }

    #[test]
    fn term_suggestions_go_on_the_wire_and_come_back() {
        use es_transport::search::{SuggesterOptions, SuggestionEntry, SuggestionKind, SuggestionOption, SuggestionResult};
        let term_of = |o: &SuggesterOptions| match o {
            SuggesterOptions::Term(t) => t.clone(),
            other => panic!("a term suggester: {other:?}"),
        };
        let n = node(r#"{"text":"g","t":{"term":{"field":"f","suggest_mode":"always","sort":"frequency","string_distance":"ngram","max_edits":1,"size":2}}}"#);
        let w = parse(&n).unwrap().wire().unwrap();
        assert_eq!(w.global_text.as_deref(), Some("g"));
        let (name, t) = &w.suggestions[0];
        assert_eq!((name.as_str(), t.field.as_str(), t.size, t.text.as_deref()), ("t", "f", Some(2), None));
        let o = term_of(&t.options);
        assert_eq!((o.suggest_mode, o.sort, o.string_distance, o.max_edits), (2, 1, 4, 1));
        // TermSuggestionBuilder's defaults
        let w = parse(&node(r#"{"t":{"text":"x","term":{"field":"f"}}}"#)).unwrap().wire().unwrap();
        let o = term_of(&w.suggestions[0].1.options);
        assert_eq!((o.suggest_mode, o.accuracy, o.sort, o.string_distance), (0, 0.5, 0, 0));
        assert_eq!((o.max_edits, o.max_inspections, o.max_term_freq, o.prefix_length, o.min_word_length, o.min_doc_freq), (2, 5, 0.01, 1, 4, 0.0));
        // a completion suggester's options as given; its contexts as
        // their compact JSON
        let n = node(r#"{"c":{"prefix":"x","completion":{"field":"f","skip_duplicates":true,"fuzzy":{"fuzziness":2},"contexts":{"cat": ["a"]}}}}"#);
        let w = parse(&n).unwrap().wire().unwrap();
        let SuggesterOptions::Completion(c) = &w.suggestions[0].1.options else { panic!("a completion suggester") };
        assert_eq!((c.skip_duplicates, c.regex, c.contexts.as_deref()), (true, None, Some(&br#"{"cat":["a"]}"#[..])));
        assert_eq!(c.fuzzy.map(|f| (f.edit_distance, f.transpositions, f.min_length, f.prefix_length)), Some((2, true, 3, 1)));
        // a shard's result read back is what it wrote
        let option = |text: &str, highlighted: Option<&str>, score, freq| SuggestionOption {
            text: text.into(),
            highlighted: highlighted.map(str::to_string),
            score,
            collate_match: None,
            freq,
            doc: 0,
            contexts: Vec::new(),
        };
        let shard = SuggestionResult {
            name: "t".into(),
            size: 2,
            entries: vec![SuggestionEntry { text: "rad".into(), offset: 0, length: 3, options: vec![option("red", None, 0.6, 4)], cutoff: 0.0 }],
            kind: SuggestionKind::Term { sort: 1 },
        };
        let phrase = SuggestionResult {
            name: "p".into(),
            size: 5,
            entries: vec![SuggestionEntry {
                text: "rad fox".into(),
                offset: 0,
                length: 7,
                options: vec![option("red fox", Some("<em>red</em> fox"), 0.25, 0)],
                cutoff: 0.003,
            }],
            kind: SuggestionKind::Phrase,
        };
        let back = from_wire(vec![shard.clone(), phrase.clone()]);
        let ShardSuggestion::Term(t) = &back[0] else { panic!("a term suggestion") };
        assert_eq!(t.wire(), shard);
        let ShardSuggestion::Phrase(p) = &back[1] else { panic!("a phrase suggestion") };
        assert_eq!(p.wire(), phrase);
        let completion = SuggestionResult {
            name: "c".into(),
            size: 5,
            entries: vec![SuggestionEntry {
                text: "ne".into(),
                offset: 0,
                length: 2,
                options: vec![SuggestionOption { doc: 3, contexts: vec![("cat".into(), vec!["x".into()])], ..option("nemo", None, 4.0, 0) }],
                cutoff: 0.0,
            }],
            kind: SuggestionKind::Completion { skip_duplicates: false },
        };
        let back = from_wire(vec![completion.clone()]);
        let ShardSuggestion::Completion(c) = &back[0] else { panic!("a completion suggestion") };
        assert_eq!(c.wire(), completion);
    }

    #[test]
    fn phrase_suggestions_go_on_the_wire() {
        use es_transport::search::{SmoothingModel, SuggesterOptions};
        let n = node(r#"{"p":{"text":"x","phrase":{"field":"f","size":3,"gram_size":2,"highlight":{"pre_tag":"<b>","post_tag":"</b>"},"smoothing":{"laplace":{"alpha":0.7}},"direct_generator":[{"field":"f","suggest_mode":"always","min_word_length":2}]}}}"#);
        let w = parse(&n).unwrap().wire().unwrap();
        let (name, b) = &w.suggestions[0];
        assert_eq!((name.as_str(), b.field.as_str(), b.size, b.text.as_deref()), ("p", "f", Some(3), Some("x")));
        let SuggesterOptions::Phrase(p) = &b.options else { panic!("a phrase suggester") };
        assert_eq!((p.gram_size, p.pre_tag.as_deref(), p.post_tag.as_deref()), (Some(2), Some("<b>"), Some("</b>")));
        assert_eq!(p.model, Some(SmoothingModel::Laplace { alpha: 0.7 }));
        assert_eq!(p.generators.len(), 1);
        assert_eq!((p.generators[0].suggest_mode.as_deref(), p.generators[0].min_word_length, p.generators[0].size), (Some("always"), Some(2), None));
        // PhraseSuggestionBuilder's defaults
        let w = parse(&node(r#"{"p":{"text":"x","phrase":{"field":"f"}}}"#)).unwrap().wire().unwrap();
        let SuggesterOptions::Phrase(p) = &w.suggestions[0].1.options else { panic!("a phrase suggester") };
        assert_eq!((p.max_errors, p.real_word_error_likelihood, p.confidence, p.separator.as_str()), (0.5, 0.95, 1.0, " "));
        assert_eq!((p.gram_size, p.model, p.force_unigrams, p.token_limit, p.generators.len()), (None, None, true, 10, 0));
    }

    #[test]
    fn parses_completion_suggestions() {
        let n = node(r#"{"text":"g","b":{"prefix":"x","completion":{"field":"f","size":3,"skip_duplicates":true,"fuzzy":true}},"a":{"regex":"r.*","completion":{"field":"f","regex":{"flags":"ALL"}}}}"#);
        let s = parse(&n).unwrap();
        assert_eq!(s.global_text.as_deref(), Some("g"));
        // HashMap order: "a" before "b"
        assert_eq!(s.suggestions.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        let b = &s.suggestions[1].1;
        assert_eq!(b.prefix.as_deref(), Some("x"));
        let Suggester::Completion(c) = &b.suggester else { panic!("a completion suggester") };
        assert_eq!(c.size, Some(3));
        assert!(c.skip_duplicates);
        assert_eq!(c.fuzzy, Some(FuzzyOptions::default()));
    }

    #[test]
    fn parse_failures() {
        let reason = |json: &str| {
            let e = parse(&node(json)).unwrap_err();
            (e.error_type.clone(), e.reason.clone(), e.caused_by.map(|c| c.reason))
        };
        assert_eq!(reason(r#"{"size":1}"#).1, "[suggest] does not support [size]");
        assert_eq!(reason(r#"{"s":{"text":"x"}}"#).1, "missing suggestion object");
        assert_eq!(reason(r#"{"s":{"completion":{}}}"#).1, "the required field option [field] is missing");
        assert_eq!(reason(r#"{"s":{"foo":1,"completion":{"field":"f"}}}"#).1, "suggestion does not support [foo]");
        let (t, r, c) = reason(r#"{"s":{"completion":{"field":"f","size":0}}}"#);
        assert_eq!((t.as_str(), r.as_str()), ("x_content_parse_exception", "[1:40] [completion] failed to parse field [size]"));
        assert_eq!(c.as_deref(), Some("size must be positive"));
        assert_eq!(reason(r#"{"s":{"completion":{"field":"f","bogus":1}}}"#).1, "[1:33] [completion] unknown field [bogus]");
    }

    #[test]
    fn reduce_merges_shards_by_score_then_text() {
        let shard = |opts: &[(i32, &str, f32)]| {
            vec![ShardSuggestion::Completion(CompletionShard {
                name: "s".into(),
                text: "b".into(),
                size: 3,
                skip_duplicates: true,
                options: opts
                    .iter()
                    .map(|&(doc, t, score)| ShardOption { doc, text: t.into(), score, contexts: Vec::new() })
                    .collect(),
            })]
        };
        let r = reduce(vec![shard(&[(0, "bar", 3.0), (1, "baz", 1.0)]), shard(&[(0, "bar", 3.0), (5, "bat", 2.0)])]).unwrap();
        let got: Vec<(usize, i32, &str)> = r[0].hit_options().iter().map(|o| (o.shard, o.doc, o.text.as_str())).collect();
        assert_eq!(got, vec![(0, 0, "bar"), (1, 5, "bat"), (0, 1, "baz")]);
        let json = render(&r, &[r#"{"_index":"i","_id":"1","_score":3.0}"#.to_string()], false);
        assert!(json.starts_with(r#""suggest":{"s":[{"text":"b","offset":0,"length":1,"options":[{"text":"bar","_index":"i","_id":"1","_score":3.0}"#));
    }
}
