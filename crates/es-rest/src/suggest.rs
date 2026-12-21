// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/suggest/: SuggestBuilder, SuggestionBuilder, Suggest,
//   SuggestPhase, Suggester, completion/{CompletionSuggestionBuilder, CompletionSuggestionContext,
//   CompletionSuggester, CompletionSuggestion, FuzzyOptions, RegexOptions, TopSuggestGroupDocsCollector};
//   server/.../index/mapper/CompletionFieldMapper.java (prefixQuery, fuzzyQuery, regexpQuery);
//   server/.../action/search/SearchPhaseController.java (mergeSuggest)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The search body's `suggest` section with the completion suggester:
// parsed with the body, built against each shard's mapping, run over the
// shard's completion fields, reduced across shards, its options' hits
// fetched with the search's hits. The term and phrase suggesters, and
// context queries (no completion field takes context mappings here), are
// refused explicitly.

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
    /// the contexts were given (kept as given until the mapping reads them)
    contexts: bool,
    skip_duplicates: bool,
}

/// SuggestionBuilder: the suggester and the texts given beside it.
#[derive(Clone, Debug)]
pub(crate) struct Suggestion {
    text: Option<String>,
    prefix: Option<String>,
    regex: Option<String>,
    completion: CompletionSpec,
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
    let mut completion = None;
    for (name, v) in fields {
        match &v.val {
            JVal::Obj(_) => {
                completion = Some(match name.as_str() {
                    "completion" => parse_completion(v)?,
                    "term" | "phrase" => {
                        return Err(EsException::not_supported(format!("the [{name}] suggester is not supported yet")))
                    }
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
    let Some(completion) = completion else {
        return Err(EsException::new("parse_exception", "missing suggestion object", 400));
    };
    Ok(Suggestion { text, prefix, regex, completion })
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
            "contexts" | "context" => spec.contexts = true,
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
}

/// SuggestBuilder.build on a shard: each suggestion's context, in the
/// section's order.
fn build(section: &SuggestSection, types: &dsl::FieldTypes, mapping: &Mapping) -> Result<Vec<Context>, EsException> {
    let dsl::FieldTypes::Mapping(map) = types;
    let mut out = Vec::with_capacity(section.suggestions.len());
    for (name, s) in &section.suggestions {
        let spec = &s.completion;
        // SuggestionBuilder.populateCommonFields
        if !types.is_field_mapped(&spec.field) {
            return Err(EsException::illegal_argument(format!("no mapping found for field [{}]", spec.field)));
        }
        if let Some(analyzer) = &spec.analyzer {
            if matches!(map.analyzers.get(analyzer), es_data::analysis::Resolved::Missing) {
                return Err(EsException::illegal_argument(format!("analyzer [{analyzer}] doesn't exists")));
            }
        }
        let field_name = types.resolve(&spec.field).to_string();
        let size = spec.size.unwrap_or(DEFAULT_SIZE);
        let shard_size = spec.shard_size.unwrap_or(size.max(5));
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
        // CompletionSuggestionBuilder.build
        let completion = match mapping.lookup(&field_name).map(|f| &f.kind) {
            Some(LeafKind::Completion(c)) => c,
            _ => {
                return Err(EsException::illegal_argument(format!("Field [{}] is not a completion suggest field", spec.field)))
            }
        };
        if spec.contexts {
            return Err(EsException::illegal_argument(format!("suggester [{field_name}] doesn't expect any context")));
        }
        // SuggestBuilder.build: the global text when the suggestion has none
        let text = match text.or_else(|| section.global_text.clone()) {
            Some(t) => t,
            None => return Err(EsException::illegal_argument("The required text option is missing")),
        };
        out.push(Context {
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
        });
    }
    Ok(out)
}

/// A built section, ready to run on the shard's reader.
pub(crate) struct ShardSuggest {
    contexts: Vec<Context>,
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

/// A shard's option: its document (the shard's doc id), surface form and
/// score.
#[derive(Clone, Debug)]
pub(crate) struct ShardOption {
    pub(crate) doc: i32,
    pub(crate) text: String,
    pub(crate) score: f32,
}

/// A shard's CompletionSuggestion: one entry.
#[derive(Clone, Debug)]
pub(crate) struct ShardSuggestion {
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
    if let Some(prefix) = &ctx.prefix {
        prefix_query(prefix)
    } else if let Some(regex) = &ctx.regex {
        if ctx.fuzzy.is_some() {
            return Err(EsException::illegal_argument("can not use 'fuzzy' options with 'regex"));
        }
        let options = ctx.regex_options.clone().unwrap_or_default();
        validate(regex)?;
        let a = suggest_lookup::regex_automaton(regex, options.flags, options.max_determinized_states)
            .map_err(automaton_exception)?;
        Ok((a, CompletionWeight::Plain))
    } else {
        prefix_query(&ctx.text)
    }
}

impl ShardSuggest {
    /// SuggestPhase.execute: each suggestion over the shard's reader.
    pub(crate) fn execute(&self, reader: &IndexReader) -> Result<Vec<ShardSuggestion>, EsException> {
        let mut out = Vec::with_capacity(self.contexts.len());
        for ctx in &self.contexts {
            let mut suggestion = ShardSuggestion {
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
            out.push(suggestion);
        }
        Ok(out)
    }

    /// CompletionSuggester.innerExecute
    fn lookup(&self, ctx: &Context, reader: &IndexReader) -> Result<Vec<ShardOption>, EsException> {
        let (automaton, weight) = to_query(&self.mapping, ctx)?;
        let mut collector = TopSuggestDocsCollector::new(ctx.shard_size, ctx.skip_duplicates, true);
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
            .map(|d| ShardOption { doc: d.doc, text: d.key, score: d.score })
            .collect())
    }
}

/// A reduced option: the shard it comes from with its document.
#[derive(Clone, Debug)]
pub(crate) struct ReducedOption {
    pub(crate) shard: usize,
    pub(crate) doc: i32,
    pub(crate) text: String,
    pub(crate) score: f32,
}

/// A reduced suggestion, its options' hits to fetch.
#[derive(Clone, Debug)]
pub(crate) struct Reduced {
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
/// name, each reduced (CompletionSuggestion.reduce), sorted by name (new
/// Suggest).
pub(crate) fn reduce(per_shard: Vec<Vec<ShardSuggestion>>) -> Vec<Reduced> {
    let mut grouped: Vec<(String, Vec<(usize, ShardSuggestion)>)> = Vec::new();
    for (shard, suggestions) in per_shard.into_iter().enumerate() {
        for s in suggestions {
            match grouped.iter_mut().find(|(n, _)| *n == s.name) {
                Some((_, list)) => list.push((shard, s)),
                None => grouped.push((s.name.clone(), vec![(shard, s)])),
            }
        }
    }
    let mut out: Vec<Reduced> = grouped
        .into_iter()
        .map(|(name, list)| {
            let (leader_shard, leader) = &list[0];
            let with_shard = |shard: usize, o: &ShardOption| ReducedOption { shard, doc: o.doc, text: o.text.clone(), score: o.score };
            if list.len() == 1 {
                let options = leader.options.iter().map(|o| with_shard(*leader_shard, o)).collect();
                return Reduced { name, text: leader.text.clone(), options };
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
            Reduced { name, text: leader.text.clone(), options }
        })
        .collect();
    out.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    out
}

/// Suggest.toXContent: each suggestion's entry with its options, each
/// option's text before its hit (`hits`: the fetched hits of the options,
/// in order, as SearchHit renders them).
pub(crate) fn render(reduced: &[Reduced], hits: &[String]) -> String {
    let mut hits = hits.iter();
    let mut out = String::from(r#""suggest":{"#);
    for (i, s) in reduced.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let length = s.text.encode_utf16().count();
        out.push_str(&format!(r#"{}:[{{"text":{},"offset":0,"length":{length},"options":["#, string(&s.name), string(&s.text)));
        for (j, o) in s.options.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            match hits.next() {
                // the hit's own fields after the option's text
                Some(hit) => out.push_str(&format!(r#"{{"text":{},{}"#, string(&o.text), &hit[1..])),
                // Option.toXContent of an option without its hit
                None => out.push_str(&format!(r#"{{"text":{},"score":{}}}"#, string(&o.text), java_float(o.score))),
            }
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
    fn parses_completion_suggestions() {
        let n = node(r#"{"text":"g","b":{"prefix":"x","completion":{"field":"f","size":3,"skip_duplicates":true,"fuzzy":true}},"a":{"regex":"r.*","completion":{"field":"f","regex":{"flags":"ALL"}}}}"#);
        let s = parse(&n).unwrap();
        assert_eq!(s.global_text.as_deref(), Some("g"));
        // HashMap order: "a" before "b"
        assert_eq!(s.suggestions.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        let b = &s.suggestions[1].1;
        assert_eq!(b.prefix.as_deref(), Some("x"));
        assert_eq!(b.completion.size, Some(3));
        assert!(b.completion.skip_duplicates);
        assert_eq!(b.completion.fuzzy, Some(FuzzyOptions::default()));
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
            vec![ShardSuggestion {
                name: "s".into(),
                text: "b".into(),
                size: 3,
                skip_duplicates: true,
                options: opts.iter().map(|&(doc, t, score)| ShardOption { doc, text: t.into(), score }).collect(),
            }]
        };
        let r = reduce(vec![shard(&[(0, "bar", 3.0), (1, "baz", 1.0)]), shard(&[(0, "bar", 3.0), (5, "bat", 2.0)])]);
        let got: Vec<(usize, i32, &str)> = r[0].options.iter().map(|o| (o.shard, o.doc, o.text.as_str())).collect();
        assert_eq!(got, vec![(0, 0, "bar"), (1, 5, "bat"), (0, 1, "baz")]);
        let json = render(&r, &[r#"{"_index":"i","_id":"1","_score":3.0}"#.to_string()]);
        assert!(json.starts_with(r#""suggest":{"s":[{"text":"b","offset":0,"length":1,"options":[{"text":"bar","_index":"i","_id":"1","_score":3.0}"#));
    }
}
