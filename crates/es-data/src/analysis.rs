// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (files listed below the header)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Ported from:
//   server/src/main/java/org/elasticsearch/index/analysis/{AnalysisRegistry,AnalyzerComponents,
//     CustomAnalyzerProvider,CustomNormalizerProvider,CustomAnalyzer,NamedAnalyzer,IndexAnalyzers,
//     AnalysisMode,Analysis,StopTokenFilterFactory,StandardTokenizerFactory,StandardAnalyzerProvider,
//     LowercaseNormalizerProvider,LowercaseNormalizer,PreConfiguredTokenFilter,
//     NormalizingTokenFilterFactory,NameOrDefinition}.java
//   server/src/main/java/org/elasticsearch/indices/analysis/{AnalysisModule,PreBuiltAnalyzers,
//     PreBuiltTokenizers}.java
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/{CommonAnalysisPlugin,
//     LowerCaseTokenFilterFactory,UpperCaseTokenFilterFactory,ASCIIFoldingTokenFilterFactory,
//     TrimTokenFilterFactory,EdgeNGramTokenFilterFactory,NGramTokenFilterFactory,ReverseTokenFilterFactory,
//     PorterStemTokenFilterFactory,KeywordMarkerTokenFilterFactory,EnglishAnalyzerProvider,KeywordTokenizerFactory,WhitespaceTokenizerFactory,LetterTokenizerFactory,
//     NGramTokenizerFactory,EdgeNGramTokenizerFactory,CharMatcher,
//     StopAnalyzerProvider,SimpleAnalyzerProvider,WhitespaceAnalyzerProvider,KeywordAnalyzerProvider,
//     SynonymTokenFilterFactory,SynonymGraphTokenFilterFactory,ESSynonymMapBuilder,ESSolrSynonymParser,
//     ESWordnetSynonymParser,MappingCharFilterFactory,PatternReplaceCharFilterFactory,
//     HtmlStripCharFilterFactory,ApostropheFilterFactory,ElisionTokenFilterFactory,
//     LengthTokenFilterFactory,LimitTokenCountFilterFactory,TruncateTokenFilterFactory,KeepWordFilterFactory,
//     KeepTypesFilterFactory,DecimalDigitFilterFactory,FingerprintTokenFilterFactory,
//     FingerprintAnalyzerProvider,RemoveDuplicatesTokenFilterFactory,CJKWidthFilterFactory,
//     ScandinavianFoldingFilterFactory,ScandinavianNormalizationFilterFactory,
//     GermanNormalizationFilterFactory,PatternReplaceTokenFilterFactory,
//     PatternCaptureGroupTokenFilterFactory,UniqueTokenFilterFactory,ArabicNormalizationFilterFactory,
//     PersianNormalizationFilterFactory,SoraniNormalizationFilterFactory,HindiNormalizationFilterFactory,
//     BengaliNormalizationFilterFactory,IndicNormalizationFilterFactory,SerbianNormalizationFilterFactory,
//     PathHierarchyTokenizerFactory,PatternTokenizerFactory,SimplePatternTokenizerFactory,
//     SimplePatternSplitTokenizerFactory,XLowerCaseTokenizerFactory,CharGroupTokenizerFactory,
//     ClassicTokenizerFactory,UAX29URLEmailTokenizerFactory,ClassicFilterFactory,
//     SnowballTokenFilterFactory,StemmerTokenFilterFactory,StemmerOverrideTokenFilterFactory,
//     WordDelimiterTokenFilterFactory,WordDelimiterGraphTokenFilterFactory,CJKBigramFilterFactory,
//     CjkAnalyzerProvider,CommonGramsTokenFilterFactory,FlattenGraphTokenFilterFactory,
//     MinHashTokenFilterFactory,AbstractCompoundWordTokenFilterFactory,
//     DictionaryCompoundWordTokenFilterFactory,MultiplexerTokenFilterFactory,
//     ReferringFilterResolver,ScriptedConditionTokenFilterFactory,
//     PredicateTokenFilterScriptFactory,DelimitedPayloadTokenFilterFactory}.java
//   server/src/main/java/org/elasticsearch/index/analysis/PreConfiguredCharFilter.java
//   server/src/main/java/org/elasticsearch/index/analysis/NormalizingCharFilterFactory.java
//   server/src/main/java/org/elasticsearch/common/regex/Regex.java (compile, flagsFromString)
//   server/src/main/java/org/elasticsearch/index/analysis/TokenFilterFactory.java
//     (getChainAwareTokenFilterFactory, getSynonymFilter, IDENTITY_FILTER)
//   server/src/main/java/org/elasticsearch/index/analysis/{Analysis,ReloadableCustomAnalyzer,
//     CustomAnalyzerProvider,IndexAnalyzers}.java (getReaderFromIndex, usesResource, reload) and
//     AnalysisRegistry.reloadAnalyzerInPlace (one analyzer at a time)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (getGroups, getAsInt,
//     getAsBoolean, getAsList, loadFromMap, toString)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (buildFieldType: a
//     keyword field's normalizer and search analyzers; normalizer_skip_store_original_value's default)
//   server/src/main/java/org/elasticsearch/common/lucene/Lucene.java (WHITESPACE_ANALYZER)
//   server/src/main/java/org/elasticsearch/index/analysis/Analysis.java (parseStemExclusion, getWordSet)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (MAX_NGRAM_DIFF_SETTING,
//     MAX_TOKEN_COUNT_SETTING)
//
// The analyzers and normalizers of an index: the components its
// `index.analysis.*` settings define (char filters, tokenizers, token
// filters, analyzers, normalizers), the components every index has without
// settings (the registered types that need none and the pre-configured
// ones), and the analyzers and normalizers built from them, as
// AnalysisRegistry.build gives IndexAnalyzers.
//
// Every component name Elasticsearch registers is known here, so an
// unknown type or a missing name fails as it does there. The components
// this port runs are listed in PORTED_*; a definition or a reference to any
// other registered component answers feature_not_supported (COMPATIBILITY
// §5), never a substitute.
//
// JVM artifacts not carried over: the node-level cache that shares
// analyzers between indices (behind a feature flag, off in releases), the
// factories' sharing keys, and reference counting. A reload builds new
// analyzers for the index to swap in rather than mutating shared ones in
// place (ReloadableCustomAnalyzer's components, reload tokens): what each
// index's searches see after it is the same. The circuit breaker
// ESSynonymMapBuilder checks while it adds and builds rules guards the
// JVM heap: this port's map has no such limit.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use core_analysis_lucene::chain::{CharArraySet, Chain, TokenFilter, Tokenizer};
use core_analysis_lucene::char_filter::{CharFilter, NormalizeCharMapBuilder};
use core_analysis_lucene::html_strip::EscapedTags;
use core_analysis_lucene::filters::{self, JavaPattern};
use core_analysis_lucene::chain::{Extension, TokenizerExtension};
use core_analysis_lucene::tokenizers::Dfa;

use crate::analysis_filters::{
    CharGroupTokenizer, DelimitedPayloadFilter, LowerCaseTokenizer, MultiplexFilter, PayloadEncoding, UniqueTokenFilter,
};
use crate::analysis_scripts::{self, ConditionFilter, ScriptFilter, TokenPredicate};
use core_analysis_lucene::core::{java_category_constants, ENGLISH_STOP_WORDS, JAVA_DECIMAL_DIGIT_NUMBER};
use core_analysis_lucene::ngram::CharClass;
use core_analysis_lucene::shingle;
use core_analysis_lucene::language::StemmerOverrideMap;
use core_analysis_lucene::stemmers::Stemmer;
use core_analysis_lucene::compound::{self, CompoundConfig};
use core_analysis_lucene::min_hash;
use core_analysis_lucene::cjk;
use core_analysis_lucene::word_delimiter::WordDelimiterConfig;
use core_analysis_lucene::stopwords;
use core_codec_lucene::java_hash::JavaHashSet;
use core_analysis_lucene::synonym::{self, RuleError, RuleSink, SynonymMapBuilder};
use core_analysis_lucene::standard::{java_to_lower, java_to_upper, DEFAULT_MAX_TOKEN_LENGTH};
use core_analysis_lucene::{Analyzed, Analyzer};
use es_codec::index_metadata::SettingValue;

/// TextFieldMapper.Defaults.POSITION_INCREMENT_GAP
pub const DEFAULT_POSITION_INCREMENT_GAP: i32 = 100;
/// Analyzer.getOffsetGap
pub const DEFAULT_OFFSET_GAP: i32 = 1;

pub const DEFAULT_ANALYZER_NAME: &str = "default";
pub const DEFAULT_SEARCH_ANALYZER_NAME: &str = "default_search";
pub const DEFAULT_SEARCH_QUOTED_ANALYZER_NAME: &str = "default_search_quoted";

const INDEX_ANALYSIS_CHAR_FILTER: &str = "index.analysis.char_filter";
const INDEX_ANALYSIS_FILTER: &str = "index.analysis.filter";
const INDEX_ANALYSIS_ANALYZER: &str = "index.analysis.analyzer";
const INDEX_ANALYSIS_TOKENIZER: &str = "index.analysis.tokenizer";
const INDEX_ANALYSIS_NORMALIZER: &str = "index.analysis.normalizer";

/// Why analysis could not be configured, as Elasticsearch fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisError {
    /// IllegalArgumentException
    IllegalArgument(String),
    /// SettingsException (a 500), with the NumberFormatException it wraps
    /// when there is one
    Settings { reason: String, number_format: Option<String> },
    /// a valid configuration this port does not run (feature_not_supported)
    NotSupported(String),
    /// IllegalStateException
    IllegalState(String),
    /// MapperException
    Mapper(String),
    /// IllegalArgumentException caused by a NumberFormatException, of
    /// this message (None: the cause has none)
    IllegalArgumentNumberFormat { reason: String, number_format: Option<String> },
    /// an exception of another type (`kind`, as Elasticsearch names it),
    /// with the one it wraps
    Wrapped { kind: &'static str, reason: String, cause: Option<Box<AnalysisError>> },
    /// an exception the node's services built and rendered (a script's
    /// ScriptException): its type, reason, status, the JSON members it
    /// adds itself, whether it is a plain Java exception, whether its
    /// reason is null, and its cause
    Rendered {
        kind: String,
        reason: String,
        status: u16,
        own_xcontent: Option<String>,
        java: bool,
        null_reason: bool,
        cause: Option<Box<AnalysisError>>,
    },
}

/// What a synonym filter reads its `synonyms_set` rules with
/// (SynonymsManagementAPIService.getSynonymSetRules over the `.synonyms`
/// index, as Analysis.getReaderFromIndex calls it).
pub trait SynonymSetsReader {
    /// The rules of the sets, those of every set that exists in the order
    /// the service reads them. A missing set fails (a
    /// resource_not_found_exception) unless `ignore_missing`, and when no
    /// set exists.
    fn rules(&self, sets: &[String], ignore_missing: bool) -> Result<Vec<String>, AnalysisError>;
}

/// IndexService.IndexCreationContext, as the synonym filters read it.
#[derive(Clone, Copy)]
pub enum BuildContext<'a> {
    /// CREATE_INDEX and METADATA_VERIFICATION: a `synonyms_set` filter has
    /// no rules (none are read on the master thread)
    CreateIndex,
    /// RELOAD_ANALYZERS (a shard's recovery, a reload, the _analyze API):
    /// the rules are read from the synonyms sets
    Reload(&'a dyn SynonymSetsReader),
}

/// Java's AbstractCollection.toString of a set of names: "[a, b]".
fn set_string(names: &[String]) -> String {
    format!("[{}]", names.join(", "))
}

impl AnalysisError {
    pub(crate) fn iae(reason: impl Into<String>) -> AnalysisError {
        AnalysisError::IllegalArgument(reason.into())
    }

    pub fn reason(&self) -> &str {
        match self {
            AnalysisError::IllegalArgument(r)
            | AnalysisError::NotSupported(r)
            | AnalysisError::IllegalState(r)
            | AnalysisError::Mapper(r) => r,
            AnalysisError::Settings { reason, .. }
            | AnalysisError::Wrapped { reason, .. }
            | AnalysisError::Rendered { reason, .. }
            | AnalysisError::IllegalArgumentNumberFormat { reason, .. } => reason,
        }
    }
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

/// The kind of an analysis component, as its messages name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Analyzer,
    Normalizer,
    CharFilter,
    Tokenizer,
    Filter,
}

impl fmt::Display for Component {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Component::Analyzer => "analyzer",
            Component::Normalizer => "normalizer",
            Component::CharFilter => "char_filter",
            Component::Tokenizer => "tokenizer",
            Component::Filter => "filter",
        })
    }
}

// ---------------------------------------------------------------------
// the registries (AnalysisModule, CommonAnalysisPlugin)

/// The token filter types, and whether a type needs settings
/// (requiresAnalysisSettings): those that need none exist in every index
/// under their own name.
const FILTER_TYPES: &[(&str, bool)] = &[
    ("stop", false), ("standard", false), ("shingle", false), ("hunspell", true),
    ("apostrophe", false), ("arabic_normalization", false), ("arabic_stem", false), ("asciifolding", false),
    ("bengali_normalization", false), ("brazilian_stem", false), ("cjk_bigram", false), ("cjk_width", false),
    ("classic", false), ("czech_stem", false), ("common_grams", true), ("condition", true),
    ("decimal_digit", false), ("delimited_payload", false), ("dictionary_decompounder", true), ("dutch_stem", false),
    ("edge_ngram", false), ("edgeNGram", false), ("elision", true), ("fingerprint", false), ("flatten_graph", false),
    ("french_stem", false), ("german_normalization", false), ("german_stem", false), ("hindi_normalization", false),
    ("hyphenation_decompounder", true), ("indic_normalization", false), ("keep", true), ("keep_types", true),
    ("keyword_marker", true), ("kstem", false), ("length", false), ("limit", false), ("lowercase", false),
    ("min_hash", false), ("multiplexer", false), ("ngram", false), ("nGram", false), ("pattern_capture", true),
    ("pattern_replace", true), ("persian_normalization", false), ("persian_stem", false), ("porter_stem", false),
    ("predicate_token_filter", true), ("remove_duplicates", false), ("reverse", false), ("russian_stem", false),
    ("scandinavian_folding", false), ("scandinavian_normalization", false), ("serbian_normalization", false),
    ("snowball", false), ("sorani_normalization", false), ("stemmer_override", true), ("stemmer", false),
    ("synonym", true), ("synonym_graph", true), ("trim", false), ("truncate", true), ("unique", false),
    ("uppercase", false), ("word_delimiter_graph", false), ("word_delimiter", false),
];

/// The pre-configured token filters (getPreConfiguredTokenFilters and
/// AnalysisModule's), each in every index under its name.
const PRE_CONFIGURED_FILTERS: &[&str] = &[
    "lowercase", "standard", "apostrophe", "arabic_normalization", "arabic_stem", "asciifolding",
    "bengali_normalization", "brazilian_stem", "cjk_bigram", "cjk_width", "classic", "common_grams", "czech_stem",
    "decimal_digit", "delimited_payload", "dutch_stem", "edge_ngram", "elision", "french_stem",
    "german_normalization", "german_stem", "hindi_normalization", "indic_normalization", "keyword_repeat", "kstem",
    "length", "limit", "ngram", "persian_normalization", "porter_stem", "reverse", "russian_stem",
    "scandinavian_folding", "scandinavian_normalization", "shingle", "snowball", "sorani_normalization", "stemmer",
    "stop", "trim", "truncate", "type_as_payload", "unique", "uppercase", "word_delimiter", "word_delimiter_graph",
];

const TOKENIZER_TYPES: &[(&str, bool)] = &[
    ("standard", false), ("simple_pattern", false), ("simple_pattern_split", false), ("thai", false),
    ("nGram", false), ("ngram", false), ("edgeNGram", false), ("edge_ngram", false), ("char_group", false),
    ("classic", false), ("letter", false), ("lowercase", false), ("path_hierarchy", false),
    ("PathHierarchy", false), ("pattern", false), ("uax_url_email", false), ("whitespace", false),
    ("keyword", false),
];

const PRE_CONFIGURED_TOKENIZERS: &[&str] = &[
    "standard", "keyword", "classic", "uax_url_email", "path_hierarchy", "letter", "whitespace", "ngram",
    "edge_ngram", "pattern", "thai", "lowercase", "nGram", "edgeNGram", "PathHierarchy",
];

const CHAR_FILTER_TYPES: &[(&str, bool)] = &[("html_strip", false), ("pattern_replace", true), ("mapping", true)];

const PRE_CONFIGURED_CHAR_FILTERS: &[&str] = &["html_strip"];

/// The analyzer types (AnalysisModule's and analysis-common's; `custom` is
/// handled apart), none needing settings.
const ANALYZER_TYPES: &[&str] = &[
    "default", "standard", "fingerprint", "keyword", "pattern", "simple", "snowball", "stop", "whitespace",
    "arabic", "armenian", "basque", "bengali", "brazilian", "bulgarian", "catalan", "chinese", "cjk", "czech",
    "danish", "dutch", "english", "estonian", "finnish", "french", "galician", "german", "greek", "hindi",
    "hungarian", "indonesian", "irish", "italian", "latvian", "lithuanian", "norwegian", "persian", "portuguese",
    "romanian", "russian", "serbian", "sorani", "spanish", "swedish", "turkish", "thai",
];

/// The pre-built analyzers (PreBuiltAnalyzers) besides the types.
const PRE_BUILT_ANALYZERS: &[&str] = &["standard", "default", "keyword", "stop", "whitespace", "simple", "classic"];

const PORTED_FILTERS: &[&str] = &[
    "lowercase", "uppercase", "asciifolding", "stop", "trim", "standard", "synonym", "synonym_graph", "edge_ngram",
    "edgeNGram", "ngram", "nGram", "reverse", "porter_stem", "keyword_marker", "shingle", "apostrophe", "elision",
    "length", "limit", "truncate", "keep", "keep_types", "decimal_digit", "fingerprint", "remove_duplicates",
    "cjk_width", "scandinavian_folding", "scandinavian_normalization", "german_normalization", "pattern_replace",
    "pattern_capture", "unique", "arabic_normalization", "persian_normalization", "sorani_normalization",
    "hindi_normalization", "bengali_normalization", "indic_normalization", "serbian_normalization", "classic",
    "snowball", "stemmer", "arabic_stem", "brazilian_stem", "czech_stem", "dutch_stem", "french_stem", "german_stem",
    "kstem", "persian_stem", "russian_stem", "stemmer_override", "min_hash", "dictionary_decompounder",
    "word_delimiter", "word_delimiter_graph", "cjk_bigram", "common_grams", "flatten_graph", "multiplexer", "delimited_payload",
    "predicate_token_filter", "condition",
];
const PORTED_TOKENIZERS: &[&str] = &[
    "standard", "keyword", "whitespace", "letter", "ngram", "nGram", "edge_ngram", "edgeNGram", "path_hierarchy",
    "PathHierarchy", "pattern", "simple_pattern", "simple_pattern_split", "lowercase", "char_group", "classic",
    "uax_url_email",
];
const PORTED_ANALYZERS: &[&str] = &[
    "default", "standard", "keyword", "whitespace", "simple", "stop", "english", "snowball", "fingerprint", "pattern", "chinese", "cjk", "armenian", "basque",
    "catalan", "danish", "dutch", "estonian", "finnish", "hungarian", "irish", "lithuanian", "norwegian", "romanian",
    "russian", "serbian", "swedish", "turkish", "arabic", "bengali", "brazilian", "bulgarian", "czech", "french",
    "galician", "german", "greek", "hindi", "indonesian", "italian", "latvian", "persian", "portuguese", "sorani",
    "spanish",
];

/// IndexSettings.MAX_NGRAM_DIFF_SETTING's default
pub const DEFAULT_MAX_NGRAM_DIFF: i32 = 1;
/// IndexSettings.MAX_SHINGLE_DIFF_SETTING's default
pub const DEFAULT_MAX_SHINGLE_DIFF: i32 = 3;

/// IndexSettings.MAX_TOKEN_COUNT_SETTING's default
const DEFAULT_MAX_TOKEN_COUNT: i32 = 10_000;

/// The IndexSettings limits the factories read: index.max_ngram_diff,
/// index.max_shingle_diff and index.analyze.max_token_count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_ngram_diff: i32,
    pub max_shingle_diff: i32,
    /// index.analyze.max_token_count
    pub max_token_count: i32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_ngram_diff: DEFAULT_MAX_NGRAM_DIFF,
            max_shingle_diff: DEFAULT_MAX_SHINGLE_DIFF,
            max_token_count: DEFAULT_MAX_TOKEN_COUNT,
        }
    }
}

fn registered(types: &[(&str, bool)], name: &str) -> Option<bool> {
    types.iter().find(|(n, _)| *n == name).map(|&(_, needs)| needs)
}

/// The components an analysis plugin registers (AnalysisPlugin's
/// getAnalyzers, getTokenizers and getTokenFilters), by type name, none
/// needing settings, and their providers.
pub struct AnalysisPlugin {
    pub analyzers: &'static [&'static str],
    pub tokenizers: &'static [&'static str],
    pub filters: &'static [&'static str],
    analyzer: fn(&str, &str, &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError>,
    tokenizer: fn(&str, &str, &ComponentSettings) -> Result<TokenizerFactory, AnalysisError>,
    filter: fn(&str, &str, &ComponentSettings) -> Result<TokenFilterFactory, AnalysisError>,
}

pub mod nori;
pub mod smartcn;

/// The analysis plugins the node found installed (AnalysisModule adds
/// their providers to its registries at startup).
static PLUGINS: RwLock<Vec<&'static AnalysisPlugin>> = RwLock::new(Vec::new());

fn install_plugin(plugin: &'static AnalysisPlugin) {
    let mut plugins = PLUGINS.write().expect("the plugin registry");
    if !plugins.iter().any(|p| std::ptr::eq(*p, plugin)) {
        plugins.push(plugin);
    }
}

/// The installed plugin that registers a component type.
fn plugin_of(component: Component, kind: &str) -> Option<&'static AnalysisPlugin> {
    let plugins = PLUGINS.read().expect("the plugin registry");
    plugins.iter().copied().find(|p| {
        let names = match component {
            Component::Analyzer => p.analyzers,
            Component::Tokenizer => p.tokenizers,
            Component::Filter => p.filters,
            Component::CharFilter | Component::Normalizer => &[],
        };
        names.contains(&kind)
    })
}

/// Whether a type of a chain component is registered, and whether it
/// needs settings: the node's own types, then the installed plugins'.
fn registered_type(component: Component, name: &str) -> Option<bool> {
    let types = match component {
        Component::Filter => FILTER_TYPES,
        Component::Tokenizer => TOKENIZER_TYPES,
        Component::CharFilter => CHAR_FILTER_TYPES,
        Component::Analyzer | Component::Normalizer => return None,
    };
    registered(types, name).or_else(|| plugin_of(component, name).map(|_| false))
}

/// Whether a name refers to a component every index has: a registered type
/// that needs no settings, or a pre-configured component.
fn exists_without_settings(component: Component, name: &str) -> bool {
    match component {
        Component::Filter => {
            registered_type(component, name) == Some(false) || PRE_CONFIGURED_FILTERS.contains(&name)
        }
        Component::Tokenizer => {
            registered_type(component, name) == Some(false) || PRE_CONFIGURED_TOKENIZERS.contains(&name)
        }
        Component::CharFilter => {
            registered_type(component, name) == Some(false) || PRE_CONFIGURED_CHAR_FILTERS.contains(&name)
        }
        Component::Analyzer => {
            ANALYZER_TYPES.contains(&name)
                || PRE_BUILT_ANALYZERS.contains(&name)
                || plugin_of(component, name).is_some()
        }
        Component::Normalizer => name == "lowercase",
    }
}

fn not_supported(component: Component, kind: &str) -> AnalysisError {
    let what = match component {
        Component::CharFilter => "char filter",
        Component::Filter => "token filter",
        other => return AnalysisError::NotSupported(format!("the [{kind}] {other} is not supported yet")),
    };
    AnalysisError::NotSupported(format!("the [{kind}] {what} is not supported yet"))
}

// ---------------------------------------------------------------------
// settings access (Settings)

/// The settings of one component: its keys below the component's name.
pub type ComponentSettings = BTreeMap<String, SettingValue>;

pub(crate) fn get<'a>(s: &'a ComponentSettings, key: &str) -> Option<std::borrow::Cow<'a, str>> {
    match s.get(key)? {
        SettingValue::Str(v) => Some(std::borrow::Cow::Borrowed(v)),
        // Settings.get of a list: List.toString
        SettingValue::List(l) => Some(std::borrow::Cow::Owned(format!("[{}]", l.join(", ")))),
    }
}

/// Integer.parseInt: an optional sign, then ASCII digits, in range.
fn java_parse_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = if digits.len() > 11 { return None } else { digits.parse().ok()? };
    let v = if s.starts_with('-') { -v } else { v };
    i32::try_from(v).ok()
}

/// Settings.getAsInt
fn get_as_int(s: &ComponentSettings, key: &str, default: i32) -> Result<i32, AnalysisError> {
    let Some(v) = get(s, key) else { return Ok(default) };
    java_parse_int(&v).ok_or_else(|| AnalysisError::Settings {
        reason: format!("Failed to parse int setting [{key}] with value [{v}]"),
        number_format: Some(format!("For input string: \"{v}\"")),
    })
}

/// Settings.getAsBoolean (Booleans.parseBoolean)
pub(crate) fn get_as_boolean(s: &ComponentSettings, key: &str, default: bool) -> Result<bool, AnalysisError> {
    match get(s, key).as_deref() {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => Err(AnalysisError::iae(format!("Failed to parse value [{other}] as only [true] or [false] are allowed."))),
    }
}

/// Settings.getAsList: a list as given; a string split at its commas
/// (Strings.splitStringByCommaToArray), each part trimmed; empty when
/// absent or without parts.
/// Settings.getAsSettings: the settings under `prefix.`, without it.
fn sub_settings(s: &ComponentSettings, prefix: &str) -> ComponentSettings {
    let start = format!("{prefix}.");
    s.iter().filter_map(|(k, v)| k.strip_prefix(&start).map(|k| (k.to_string(), v.clone()))).collect()
}

/// Analysis.getWordList's file: `<key>_path`, when set, read from the
/// node's config directory (comments removed).
fn word_list_file(s: &ComponentSettings, key: &str) -> Result<Option<Vec<String>>, AnalysisError> {
    let setting = format!("{key}_path");
    match get(s, &setting) {
        Some(path) => crate::environment::word_list(&setting, &path, true).map(Some),
        None => Ok(None),
    }
}

/// Analysis.getWordList: `<key>_path` (a file of the config directory)
/// first, else the `<key>` list, else none.
fn get_word_list(s: &ComponentSettings, key: &str) -> Result<Option<Vec<String>>, AnalysisError> {
    match word_list_file(s, key)? {
        Some(words) => Ok(Some(words)),
        None if s.contains_key(key) => Ok(Some(get_as_list(s, key))),
        None => Ok(None),
    }
}

fn get_as_list(s: &ComponentSettings, key: &str) -> Vec<String> {
    match s.get(key) {
        None => Vec::new(),
        Some(SettingValue::List(l)) => l.clone(),
        Some(SettingValue::Str(v)) if v.is_empty() => Vec::new(),
        Some(SettingValue::Str(v)) => {
            let mut parts: Vec<&str> = v.split(',').collect();
            // String.split drops trailing empty strings
            while parts.last() == Some(&"") {
                parts.pop();
            }
            parts.iter().map(|p| p.trim().to_string()).collect()
        }
    }
}

/// Settings.getGroups(prefix): the settings below `prefix.<name>.`, by name.
/// A key directly below the prefix has no group: a SettingsException.
fn get_groups(
    settings: &BTreeMap<String, SettingValue>,
    prefix: &str,
) -> Result<BTreeMap<String, ComponentSettings>, AnalysisError> {
    let dotted = format!("{prefix}.");
    let mut groups: BTreeMap<String, ComponentSettings> = BTreeMap::new();
    for (key, value) in settings.range(dotted.clone()..) {
        let Some(rest) = key.strip_prefix(&dotted) else { break };
        let Some((name, sub)) = rest.split_once('.') else {
            return Err(AnalysisError::Settings {
                reason: format!(
                    "Failed to get setting group for [{dotted}] setting prefix and setting [{key}] because of a missing '.'"
                ),
                number_format: None,
            });
        };
        groups.entry(name.to_string()).or_default().insert(sub.to_string(), value.clone());
    }
    Ok(groups)
}

/// Settings.getGroups gives a HashMap: the groups in the order it
/// iterates them (which decides the definition whose failure is reported).
fn java_order(groups: BTreeMap<String, ComponentSettings>) -> Vec<(String, ComponentSettings)> {
    let keys: Vec<&str> = groups.keys().map(String::as_str).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&keys);
    let mut entries: Vec<Option<(String, ComponentSettings)>> = groups.into_iter().map(Some).collect();
    order.into_iter().map(|i| entries[i].take().expect("each index once")).collect()
}

// ---------------------------------------------------------------------
// component factories

/// AnalysisMode: where an analyzer may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisMode {
    IndexTime,
    SearchTime,
    All,
}

impl AnalysisMode {
    /// AnalysisMode.merge
    fn merge(self, other: AnalysisMode) -> Result<AnalysisMode, AnalysisError> {
        match (self, other) {
            (AnalysisMode::All, m) | (m, AnalysisMode::All) => Ok(m),
            (a, b) if a == b => Ok(a),
            _ => Err(AnalysisError::IllegalState("Cannot merge SEARCH_TIME and INDEX_TIME analysis mode.".into())),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AnalysisMode::IndexTime => "INDEX_TIME",
            AnalysisMode::SearchTime => "SEARCH_TIME",
            AnalysisMode::All => "ALL",
        }
    }

    pub fn readable_name(self) -> &'static str {
        match self {
            AnalysisMode::IndexTime => "index time",
            AnalysisMode::SearchTime => "search time",
            AnalysisMode::All => "all",
        }
    }
}

/// A tokenizer factory: its name and the tokenizer create() gives (or the
/// exception it throws, which only an analyzer that uses it raises).
#[derive(Debug, Clone)]
pub struct TokenizerFactory {
    pub name: String,
    /// the tokenizer, or the exception create() throws (a factory that
    /// builds its tokenizer's parts lazily)
    tokenizer: Result<Tokenizer, AnalysisError>,
}

impl TokenizerFactory {
    /// TokenizerFactory.create
    pub fn create(&self) -> Result<Tokenizer, AnalysisError> {
        let tokenizer = self.tokenizer.clone()?;
        tokenizer.validate().map_err(AnalysisError::IllegalArgument)?;
        Ok(tokenizer)
    }
}

/// An automaton's exception as Elasticsearch renders it.
fn automaton_error(e: core_codec_lucene::automaton::AutomatonError) -> AnalysisError {
    use core_codec_lucene::automaton::AutomatonError as E;
    match e {
        E::IllegalArgument(m) => AnalysisError::IllegalArgument(m),
        E::IllegalArgumentNumberFormat { message, number_format } => {
            AnalysisError::IllegalArgumentNumberFormat { reason: message, number_format }
        }
        E::Unsupported(m) => AnalysisError::NotSupported(m),
        e @ (E::NumberFormat(_) | E::TooComplex { .. }) => {
            AnalysisError::Wrapped { kind: e.java_type(), reason: e.message(), cause: None }
        }
    }
}

/// A one-char setting of PathHierarchyTokenizerFactory: the char, or
/// `default` when it is not set.
fn one_char(s: &ComponentSettings, key: &str, default: u16) -> Result<u16, AnalysisError> {
    match get(s, key) {
        None => Ok(default),
        Some(v) => {
            let units: Vec<u16> = v.encode_utf16().collect();
            if units.len() != 1 {
                return Err(AnalysisError::iae(format!("{key} must be a one char value")));
            }
            Ok(units[0])
        }
    }
}

/// CharGroupTokenizerFactory: tokenize_on_chars' entries are chars,
/// escapes or group names.
fn char_group_tokenizer(s: &ComponentSettings) -> Result<CharGroupTokenizer, AnalysisError> {
    let runtime = |reason: String| AnalysisError::Wrapped { kind: "runtime_exception", reason, cause: None };
    let mut t = CharGroupTokenizer { max_token_length: get_as_int(s, "max_token_length", 255)?, ..Default::default() };
    let classes = token_char_matchers();
    let group = |name: &str| classes.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()).expect("a basic matcher");
    for c in get_as_list(s, "tokenize_on_chars") {
        let units: Vec<u16> = c.encode_utf16().collect();
        if units.is_empty() {
            return Err(runtime("[tokenize_on_chars] cannot contain empty characters".into()));
        }
        if units.len() == 1 {
            t.chars.push(units[0]);
        } else if units[0] == u16::from(b'\\') {
            // parseEscapedChar
            let unit = match units[1] {
                0x5c => 0x5c,
                0x6e => 0x0a, // n
                0x74 => 0x09, // t
                0x72 => 0x0d, // r
                0x62 => 0x08, // b
                0x66 => 0x0c, // f
                0x75 => {
                    // u: Integer.parseInt of the rest, radix 16
                    if units.len() > 6 {
                        return Err(runtime(format!("Invalid escaped char in [{c}]")));
                    }
                    let digits = String::from_utf16_lossy(&units[2..]);
                    java_parse_hex_int(&digits).ok_or_else(|| AnalysisError::Wrapped {
                        kind: "number_format_exception",
                        reason: format!("For input string: \"{digits}\" under radix 16"),
                        cause: None,
                    })? as u16
                }
                other => {
                    let other = String::from_utf16_lossy(&[other]);
                    return Err(runtime(format!("Invalid escaped char {other} in [{c}]")));
                }
            };
            t.chars.push(unit);
        } else {
            match c.as_str() {
                "letter" => t.on_letter = true,
                "digit" => t.on_digit = true,
                "whitespace" => t.on_whitespace = true,
                "punctuation" => t.punctuation = group("punctuation"),
                "symbol" => t.symbol = group("symbol"),
                _ => return Err(runtime(format!("Invalid escaped char in [{c}]"))),
            }
        }
    }
    Ok(t)
}

/// A char filter factory.
#[derive(Debug, Clone)]
pub struct CharFilterFactory {
    pub name: String,
    filter: CharFilter,
    /// a NormalizingCharFilterFactory: normalize() is create(), and a
    /// normalizer may use it
    normalizing: bool,
}

/// The char filter factories of analysis-common (CommonAnalysisPlugin's
/// getCharFilters).
fn char_filter_factory(kind: &str, name: &str, s: &ComponentSettings) -> Result<CharFilterFactory, AnalysisError> {
    let filter = match kind {
        // HtmlStripCharFilterFactory: not a NormalizingCharFilterFactory
        "html_strip" => {
            let tags = get_as_list(s, "escaped_tags");
            let filter = CharFilter::HtmlStrip(Arc::new(EscapedTags::new(tags.iter().map(String::as_str))));
            return Ok(CharFilterFactory { name: name.to_string(), filter, normalizing: false });
        }
        // MappingCharFilterFactory
        "mapping" => {
            let Some(rules) = get_word_list(s, "mappings")? else {
                return Err(AnalysisError::iae("mapping requires either `mappings` or `mappings_path` to be configured"));
            };
            let mut builder = NormalizeCharMapBuilder::default();
            for rule in rules {
                let (lhs, rhs) = parse_mapping_rule(&rule)?;
                builder.add(&lhs, &rhs).map_err(AnalysisError::IllegalArgument)?;
            }
            CharFilter::Mapping(Arc::new(builder.build()))
        }
        // PatternReplaceCharFilterFactory
        "pattern_replace" => {
            let pattern = get(s, "pattern").unwrap_or_default();
            if pattern.is_empty() {
                return Err(AnalysisError::iae(format!(
                    "pattern is missing for [{name}] char filter of type 'pattern_replace'"
                )));
            }
            let pattern = regex_compile(&pattern, get(s, "flags").as_deref())?;
            let replacement = get(s, "replacement").map(|r| r.into_owned()).unwrap_or_default();
            // Matcher.appendReplacement throws once a match is replaced: the
            // filter is refused when it is made instead
            CharFilter::pattern_replace(pattern, replacement.clone()).map_err(|e| {
                AnalysisError::NotSupported(format!(
                    "a pattern_replace char filter whose replacement [{replacement}] fails on a match ({}) is not supported yet",
                    match_error_reason(e)
                ))
            })?
        }
        _ => return Err(not_supported(Component::CharFilter, kind)),
    };
    Ok(CharFilterFactory { name: name.to_string(), filter, normalizing: true })
}

/// MappingCharFilterFactory.parseRules: `source => target`, each side
/// trimmed and unescaped.
fn parse_mapping_rule(rule: &str) -> Result<(Vec<u16>, Vec<u16>), AnalysisError> {
    static RULE: OnceLock<cr_java_regex::Pattern> = OnceLock::new();
    let pattern = RULE.get_or_init(|| {
        cr_java_regex::Pattern::compile("(.*)\\s*=>\\s*(.*)\\s*$", 0).expect("the rule pattern compiles")
    });
    let invalid = || AnalysisError::Wrapped { kind: "runtime_exception", reason: format!("Invalid Mapping Rule : [{rule}]"), cause: None };
    let mut m = pattern.matcher(rule.encode_utf16().collect(), None);
    if !m.find().unwrap_or(false) {
        return Err(invalid());
    }
    let side = |n: i64| -> Result<Vec<u16>, AnalysisError> {
        let group = m.group(n).ok().flatten().unwrap_or_default();
        parse_mapping_string(java_trim(&group))
    };
    Ok((side(1)?, side(2)?))
}

/// String.trim: the code units up to U+0020 cut from both ends.
fn java_trim(s: &[u16]) -> &[u16] {
    let start = s.iter().position(|&u| u > 0x20).unwrap_or(s.len());
    let end = s.iter().rposition(|&u| u > 0x20).map_or(start, |i| i + 1);
    &s[start..end]
}

/// MappingCharFilterFactory.parseString: the backslash escapes of a rule
/// side (`\\`, `\n`, `\t`, `\r`, `\b`, `\f`, `\uXXXX`; any other escaped
/// char stands for itself), into its 256-char buffer.
fn parse_mapping_string(s: &[u16]) -> Result<Vec<u16>, AnalysisError> {
    let invalid = || AnalysisError::Wrapped {
        kind: "runtime_exception",
        reason: format!("Invalid escaped char in [{}]", String::from_utf16_lossy(s)),
        cause: None,
    };
    let mut out = Vec::new();
    let mut read = 0;
    while read < s.len() {
        let mut c = s[read];
        read += 1;
        if c == u16::from(b'\\') {
            if read >= s.len() {
                return Err(invalid());
            }
            c = s[read];
            read += 1;
            c = match c {
                0x6e => 0x0a, // n
                0x74 => 0x09, // t
                0x72 => 0x0d, // r
                0x62 => 0x08, // b
                0x66 => 0x0c, // f
                0x75 => {
                    // u: Integer.parseInt of the next four chars, radix 16
                    if read + 3 >= s.len() {
                        return Err(invalid());
                    }
                    let digits = String::from_utf16_lossy(&s[read..read + 4]);
                    read += 4;
                    java_parse_hex_int(&digits).ok_or_else(|| AnalysisError::Wrapped {
                        kind: "number_format_exception",
                        reason: format!("For input string: \"{digits}\" under radix 16"),
                        cause: None,
                    })? as u16
                }
                other => other,
            };
        }
        // the factory's char[256] buffer
        if out.len() == 256 {
            return Err(AnalysisError::Wrapped {
                kind: "array_index_out_of_bounds_exception",
                reason: "Index 256 out of bounds for length 256".into(),
                cause: None,
            });
        }
        out.push(c);
    }
    Ok(out)
}

/// Integer.parseInt(s, 16): an optional sign, then hex digits (any
/// Unicode digit Character.digit takes is not modelled: ASCII only).
fn java_parse_hex_int(s: &str) -> Option<i32> {
    let (negative, digits) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = i64::from_str_radix(digits, 16).ok()?;
    i32::try_from(if negative { -v } else { v }).ok()
}

/// Regex.compile(regex, flags): java.util.regex with the flags
/// flagsFromString reads.
fn regex_compile(regex: &str, flags: Option<&str>) -> Result<cr_java_regex::Pattern, AnalysisError> {
    let mut bits = 0;
    for flag in flags.unwrap_or_default().split('|') {
        if flag.is_empty() {
            continue;
        }
        let flag = flag.to_uppercase();
        bits |= match flag.as_str() {
            "CASE_INSENSITIVE" => cr_java_regex::CASE_INSENSITIVE,
            "MULTILINE" => cr_java_regex::MULTILINE,
            "DOTALL" => cr_java_regex::DOTALL,
            "UNICODE_CASE" => cr_java_regex::UNICODE_CASE,
            "CANON_EQ" => cr_java_regex::CANON_EQ,
            "UNIX_LINES" => cr_java_regex::UNIX_LINES,
            "LITERAL" => cr_java_regex::LITERAL,
            "COMMENTS" => cr_java_regex::COMMENTS,
            "UNICODE_CHAR_CLASS" | "UNICODE_CHARACTER_CLASS" => cr_java_regex::UNICODE_CHARACTER_CLASS,
            _ => return Err(AnalysisError::iae(format!("Unknown regex flag [{flag}]"))),
        };
    }
    cr_java_regex::Pattern::compile(regex, bits).map_err(|e| match e {
        // a PatternSyntaxException, an IllegalArgumentException
        cr_java_regex::CompileError::Syntax(e) => {
            AnalysisError::Wrapped { kind: "pattern_syntax_exception", reason: e.message(), cause: None }
        }
        cr_java_regex::CompileError::Unsupported(what) => {
            AnalysisError::NotSupported(format!("regular expressions using {what} are not supported yet"))
        }
        // the OutOfMemoryError "Pattern too complex" Regex.compile turns
        // into an IllegalArgumentException
        cr_java_regex::CompileError::TooComplex => AnalysisError::Wrapped {
            kind: "illegal_argument_exception",
            reason: "Too complex regex pattern".into(),
            cause: Some(Box::new(AnalysisError::Wrapped {
                kind: "out_of_memory_error",
                reason: "Pattern too complex".into(),
                cause: None,
            })),
        },
    })
}

/// A token filter factory.
#[derive(Debug, Clone)]
pub struct TokenFilterFactory {
    pub name: String,
    /// create(): the filters, or what it throws
    create: Result<Vec<TokenFilter>, AnalysisError>,
    /// normalize() of a NormalizingTokenFilterFactory (None: not one; its
    /// normalize is the identity, and a normalizer may not use it)
    normalize: Option<Vec<TokenFilter>>,
    mode: AnalysisMode,
    /// getSynonymFilter when it is not the factory itself: the filters the
    /// analyzer that parses a later synonym filter's rules runs for this one
    synonym_filter: Option<Vec<TokenFilter>>,
    /// getSynonymFilter throws: the filter cannot be used to parse synonyms
    rejects_synonyms: bool,
    /// breaksFastVectorHighlighter: the filter breaks the offsets the fvh
    /// highlighter reads
    breaks_fvh: bool,
    /// create() adds a DisableGraphAttribute to the stream: queries do not
    /// build graphs of its tokens
    disables_graph: bool,
    /// a ShingleTokenFilterFactory: its inner factory's sizes
    shingle: Option<ShingleSizes>,
    /// a synonym or synonym_graph factory, specialized for each chain it is
    /// in (getChainAwareTokenFilterFactory)
    synonyms: Option<Arc<SynonymFactory>>,
    /// a multiplexer or condition, which resolves the filters it refers
    /// to for each chain it is in (getChainAwareTokenFilterFactory)
    refers: Option<Arc<Refers>>,
    /// getResourceNames of a resolved multiplexer: the synonyms sets of the
    /// filters in it
    resources: Vec<String>,
}

/// ReferringFilterResolver.enter: the referring filters being expanded,
/// with this one; a filter already among them is a cycle.
fn enter(name: &str, path: &[String]) -> Result<Vec<String>, AnalysisError> {
    if path.iter().any(|p| p == name) {
        return Err(AnalysisError::iae(format!(
            "Token filter [{name}] refers to itself, either directly or via a cycle of filters [{}]",
            path.join(", ")
        )));
    }
    let mut path = path.to_vec();
    path.push(name.to_string());
    Ok(path)
}

/// The filters that refer to others by name.
#[derive(Debug)]
enum Refers {
    /// MultiplexerTokenFilterFactory's settings: `filters` (each a filter
    /// name or a comma-separated chain of them) and `preserve_original`
    Multiplexer(MultiplexerSpec),
    /// ScriptedConditionTokenFilterFactory's: its compiled script and
    /// `filter`, the chain the tokens it selects run through
    Condition { script: Arc<dyn TokenPredicate>, filters: Vec<String> },
}

impl PartialEq for Refers {
    fn eq(&self, other: &Refers) -> bool {
        match (self, other) {
            (Refers::Multiplexer(a), Refers::Multiplexer(b)) => a == b,
            (Refers::Condition { script: a, filters: fa }, Refers::Condition { script: b, filters: fb }) => {
                Arc::ptr_eq(a, b) && fa == fb
            }
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq)]
struct MultiplexerSpec {
    filters: Vec<String>,
    preserve_original: bool,
}

impl TokenFilterFactory {
    fn with_create(self, create: Result<Vec<TokenFilter>, AnalysisError>) -> TokenFilterFactory {
        TokenFilterFactory { create, ..self }
    }

    fn plain(name: &str, filters: Vec<TokenFilter>, normalizing: bool) -> TokenFilterFactory {
        TokenFilterFactory {
            name: name.to_string(),
            normalize: normalizing.then(|| filters.clone()),
            create: Ok(filters),
            mode: AnalysisMode::All,
            synonym_filter: None,
            rejects_synonyms: false,
            breaks_fvh: false,
            disables_graph: false,
            shingle: None,
            synonyms: None,
            refers: None,
            resources: Vec::new(),
        }
    }

    pub fn create(&self) -> Result<Vec<TokenFilter>, AnalysisError> {
        self.create.clone()
    }

    pub fn analysis_mode(&self) -> AnalysisMode {
        self.mode
    }

    pub fn is_normalizing(&self) -> bool {
        self.normalize.is_some()
    }
}

/// ShingleTokenFilterFactory.Factory's getters, which the phrase
/// suggester reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShingleSizes {
    pub min_shingle_size: i32,
    pub max_shingle_size: i32,
    pub output_unigrams: bool,
}

/// Analysis.parseStopWords: `stopwords` (`_none_`, or a list whose
/// `_<language>_` entries stand for that language's set), else
/// `stopwords_path`, else the default; `ignore_case` folds case.
fn parse_stop_words(s: &ComponentSettings, default: &[&str], ignore_case: bool) -> Result<CharArraySet, AnalysisError> {
    if let Some(value) = get(s, "stopwords") {
        if value == "_none_" {
            return Ok(CharArraySet::new([], ignore_case));
        }
        let mut set = CharArraySet::new([], ignore_case);
        for word in get_as_list(s, "stopwords") {
            match named_stop_words(&word)? {
                Some(named) => named.iter().for_each(|w| set.add(w)),
                None => set.add(&word),
            }
        }
        return Ok(set);
    }
    if let Some(words) = word_list_file(s, "stopwords")? {
        return resolve_named_words(&words, ignore_case);
    }
    // the default set as it is: Lucene's sets (WordlistLoader's, and
    // ENGLISH_STOP_WORDS_SET) are case-sensitive
    Ok(CharArraySet::new(default.iter().copied(), false))
}

/// Analysis.parseWords without a default or named sets other than the
/// stop word ones: `_none_` (an empty set), a list (its `_<language>_`
/// entries standing for that set), else none.
fn parse_words(s: &ComponentSettings, key: &str, ignore_case: bool) -> Result<Option<CharArraySet>, AnalysisError> {
    if let Some(value) = get(s, key) {
        let mut set = CharArraySet::new([], ignore_case);
        if value == "_none_" {
            return Ok(Some(set));
        }
        for word in get_as_list(s, key) {
            match named_stop_words(&word)? {
                Some(named) => named.iter().for_each(|w| set.add(w)),
                None => set.add(&word),
            }
        }
        return Ok(Some(set));
    }
    match word_list_file(s, key)? {
        Some(words) => resolve_named_words(&words, ignore_case).map(Some),
        None => Ok(None),
    }
}

/// Analysis.parseWords with the named sets a factory gives it (the
/// default left to the caller): `_none_` (an empty set), a list, else the
/// `<key>_path` file, each entry naming a set standing for it.
fn parse_words_named(
    s: &ComponentSettings,
    key: &str,
    named: &[(&str, &[&str])],
    ignore_case: bool,
) -> Result<Option<CharArraySet>, AnalysisError> {
    let resolve = |words: Vec<String>| {
        let mut set = CharArraySet::new([], ignore_case);
        for word in &words {
            match named.iter().find(|(n, _)| n == word) {
                Some((_, set_words)) => set_words.iter().for_each(|w| set.add(w)),
                None => set.add(word),
            }
        }
        set
    };
    if let Some(value) = get(s, key) {
        if value == "_none_" {
            return Ok(Some(CharArraySet::new([], ignore_case)));
        }
        return Ok(Some(resolve(get_as_list(s, key))));
    }
    Ok(word_list_file(s, key)?.map(resolve))
}

/// Analysis.resolveNamedWords with the named stop word sets: each
/// `_<language>_` entry stands for that set.
fn resolve_named_words(words: &[String], ignore_case: bool) -> Result<CharArraySet, AnalysisError> {
    let mut set = CharArraySet::new([], ignore_case);
    for word in words {
        match named_stop_words(word)? {
            Some(named) => named.iter().for_each(|w| set.add(w)),
            None => set.add(word),
        }
    }
    Ok(set)
}

/// The settings of WordDelimiterTokenFilterFactory and (`graph`)
/// WordDelimiterGraphTokenFilterFactory: `type_table`
/// (Analysis.getWordList), the flags, `protected_words`
/// (Analysis.getWordSet, `protected_words_case`), and the graph's
/// `ignore_keywords` and `adjust_offsets`.
fn word_delimiter_config(s: &ComponentSettings, graph: bool) -> Result<WordDelimiterConfig, AnalysisError> {
    use core_analysis_lucene::word_delimiter as wd;
    let char_type_table = match get_word_list(s, "type_table")? {
        Some(values) => parse_word_delimiter_types(&values)?,
        None => wd::default_char_type_table(),
    };
    let mut options = vec![
        (wd::GENERATE_WORD_PARTS, "generate_word_parts", true),
        (wd::GENERATE_NUMBER_PARTS, "generate_number_parts", true),
        (wd::CATENATE_WORDS, "catenate_words", false),
        (wd::CATENATE_NUMBERS, "catenate_numbers", false),
        (wd::CATENATE_ALL, "catenate_all", false),
        (wd::SPLIT_ON_CASE_CHANGE, "split_on_case_change", true),
        (wd::PRESERVE_ORIGINAL, "preserve_original", false),
        (wd::SPLIT_ON_NUMERICS, "split_on_numerics", true),
        (wd::STEM_ENGLISH_POSSESSIVE, "stem_english_possessive", true),
    ];
    if graph {
        options.push((wd::IGNORE_KEYWORDS, "ignore_keywords", false));
    }
    let mut flags = 0;
    for (flag, key, default) in options {
        if get_as_boolean(s, key, default)? {
            flags |= flag;
        }
    }
    // Analysis.getWordSet
    let protected_words = match get_word_list(s, "protected_words")? {
        Some(words) => {
            let ignore_case = get_as_boolean(s, "protected_words_case", false)?;
            Some(CharArraySet::new(words.iter().map(String::as_str), ignore_case))
        }
        None => None,
    };
    let adjust_internal_offsets = graph && get_as_boolean(s, "adjust_offsets", true)?;
    Ok(WordDelimiterConfig { flags, char_type_table, protected_words, adjust_internal_offsets })
}

/// WordDelimiterTokenFilterFactory.parseTypes: `c => TYPE` rules (the
/// mapping rule pattern; the char unescaped as MappingCharFilterFactory
/// does) over the default table, grown to the highest char mapped.
fn parse_word_delimiter_types(rules: &[String]) -> Result<Vec<u8>, AnalysisError> {
    use core_analysis_lucene::word_delimiter as wd;
    static RULE: OnceLock<cr_java_regex::Pattern> = OnceLock::new();
    let pattern = RULE.get_or_init(|| {
        cr_java_regex::Pattern::compile("(.*)\\s*=>\\s*(.*)\\s*$", 0).expect("the rule pattern compiles")
    });
    let mut types: BTreeMap<u16, u8> = BTreeMap::new();
    for rule in rules {
        let invalid = |what: &str| AnalysisError::Wrapped {
            kind: "runtime_exception",
            reason: format!("Invalid Mapping Rule : [{rule}]{what}"),
            cause: None,
        };
        let mut m = pattern.matcher(rule.encode_utf16().collect(), None);
        if !m.find().unwrap_or(false) {
            return Err(invalid(""));
        }
        let lhs = parse_mapping_string(java_trim(&m.group(1).ok().flatten().unwrap_or_default()))?;
        let rhs = String::from_utf16_lossy(java_trim(&m.group(2).ok().flatten().unwrap_or_default()));
        let rhs = match rhs.as_str() {
            "LOWER" => Some(wd::LOWER),
            "UPPER" => Some(wd::UPPER),
            "ALPHA" => Some(wd::ALPHA),
            "DIGIT" => Some(wd::DIGIT),
            "ALPHANUM" => Some(wd::ALPHANUM),
            "SUBWORD_DELIM" => Some(wd::SUBWORD_DELIM),
            _ => None,
        };
        if lhs.len() != 1 {
            return Err(invalid(". Only a single character is allowed."));
        }
        let Some(rhs) = rhs else {
            return Err(invalid(". Illegal type."));
        };
        types.insert(lhs[0], rhs);
    }
    let default = wd::default_char_type_table();
    let last = types.keys().next_back().map_or(0, |&k| k as usize + 1);
    let mut table: Vec<u8> = (0..last.max(default.len())).map(|i| wd::get_type(i as u32)).collect();
    for (c, t) in types {
        table[c as usize] = t;
    }
    Ok(table)
}

/// Analysis.parseStemExclusion with an empty default: `_none_` or no
/// setting is none, a list is the words (case-sensitive).
fn parse_stem_exclusion(s: &ComponentSettings) -> CharArraySet {
    match get(s, "stem_exclusion").as_deref() {
        Some("_none_") | None => CharArraySet::new([], false),
        Some(_) => CharArraySet::new(get_as_list(s, "stem_exclusion").iter().map(String::as_str), false),
    }
}

/// The named stop word sets of Analysis.NAMED_STOP_WORDS: `_english_`
/// and `_<language>_`, the default stop set of each language analyzer.
fn named_stop_words(word: &str) -> Result<Option<&'static [&'static str]>, AnalysisError> {
    const NAMED: &[&str] = &[
        "_arabic_", "_armenian_", "_basque_", "_bengali_", "_brazilian_", "_bulgarian_", "_catalan_", "_czech_",
        "_danish_", "_dutch_", "_estonian_", "_finnish_", "_french_", "_galician_", "_german_", "_greek_", "_hindi_",
        "_hungarian_", "_indonesian_", "_irish_", "_italian_", "_latvian_", "_lithuanian_", "_norwegian_",
        "_persian_", "_portuguese_", "_romanian_", "_russian_", "_serbian_", "_sorani_", "_spanish_", "_swedish_",
        "_thai_", "_turkish_",
    ];
    if word == "_english_" {
        return Ok(Some(ENGLISH_STOP_WORDS));
    }
    if NAMED.contains(&word) {
        let language = &word[1..word.len() - 1];
        return Ok(Some(stopwords::default_set(language).expect("a generated stop word set")));
    }
    Ok(None)
}

/// The factory of a token filter type with its settings (the providers'
/// get), or the exception its constructor throws.
fn filter_factory(kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenFilterFactory, AnalysisError> {
    filter_factory_in(kind, name, s, Limits::default())
}

/// The grams of an n-gram factory (getAsInt of min_gram and max_gram,
/// defaults 1 and 2), and create(): the filter, or the exception of its
/// constructor's checks.
fn grams(s: &ComponentSettings) -> Result<(i32, i32), AnalysisError> {
    Ok((get_as_int(s, "min_gram", 1)?, get_as_int(s, "max_gram", 2)?))
}

fn gram_filter(min_gram: i32, max_gram: i32, filter: impl Fn(usize, usize) -> TokenFilter) -> Result<TokenFilter, AnalysisError> {
    core_analysis_lucene::ngram::check_grams(min_gram, max_gram).map_err(AnalysisError::IllegalArgument)?;
    Ok(filter(min_gram as usize, max_gram as usize))
}

/// A factory that may not parse synonyms (its getSynonymFilter throws).
fn no_synonyms(name: &str, create: Result<Vec<TokenFilter>, AnalysisError>) -> TokenFilterFactory {
    TokenFilterFactory {
        name: name.into(),
        create,
        normalize: None,
        mode: AnalysisMode::All,
        synonym_filter: None,
        rejects_synonyms: true,
        breaks_fvh: false,
        disables_graph: false,
        shingle: None,
        synonyms: None,
        refers: None,
        resources: Vec::new(),
    }
}

/// filter_factory in an index of these limits.
fn filter_factory_in(kind: &str, name: &str, s: &ComponentSettings, limits: Limits) -> Result<TokenFilterFactory, AnalysisError> {
    let max_ngram_diff = limits.max_ngram_diff;
    if let Some(plugin) = plugin_of(Component::Filter, kind) {
        return (plugin.filter)(kind, name, s);
    }
    if !PORTED_FILTERS.contains(&kind) {
        return Err(not_supported(Component::Filter, kind));
    }
    Ok(match kind {
        // EdgeNGramTokenFilterFactory: side=back wraps the filter in
        // ReverseStringFilters
        "edge_ngram" | "edgeNGram" => {
            let (min_gram, max_gram) = grams(s)?;
            if get(s, "side").is_some() {
                // deprecationLogger.critical(ANALYSIS, "edge_ngram_side_deprecated", ...)
                crate::header_warning::add_warning(
                    "The [side] parameter is deprecated and will be removed. Use a [reverse] before and after the \
                     [edge_ngram] instead.",
                );
            }
            let side = get(s, "side").map(|v| v.into_owned()).unwrap_or_else(|| "front".into());
            let back = match side.as_str() {
                "front" => false,
                "back" => true,
                other => return Err(AnalysisError::iae(format!("invalid side: {other}"))),
            };
            let preserve_original = get_as_boolean(s, "preserve_original", false)?;
            let create = if kind == "edgeNGram" {
                Err(AnalysisError::iae(
                    "The [edgeNGram] token filter name was deprecated in 6.4 and cannot be used in new indices. Please change \
                     the filter name to [edge_ngram] instead.",
                ))
            } else {
                gram_filter(min_gram, max_gram, |min_gram, max_gram| TokenFilter::EdgeNGram { min_gram, max_gram, preserve_original })
                    .map(|f| if back { vec![TokenFilter::Reverse, f, TokenFilter::Reverse] } else { vec![f] })
            };
            TokenFilterFactory { breaks_fvh: true, ..no_synonyms(name, create) }
        }
        // NGramTokenFilterFactory: the grams' spread bounded by the index
        "ngram" | "nGram" => {
            let (min_gram, max_gram) = grams(s)?;
            let diff = max_gram.wrapping_sub(min_gram);
            if diff > max_ngram_diff {
                return Err(AnalysisError::iae(format!(
                    "The difference between max_gram and min_gram in NGram Tokenizer must be less than or equal to: \
                     [{max_ngram_diff}] but was [{diff}]. This limit can be set by changing the [index.max_ngram_diff] index \
                     level setting."
                )));
            }
            let preserve_original = get_as_boolean(s, "preserve_original", false)?;
            let create = if kind == "nGram" {
                Err(AnalysisError::iae(
                    "The [nGram] token filter name was deprecated in 6.4 and cannot be used in new indices. Please change the \
                     filter name to [ngram] instead.",
                ))
            } else {
                gram_filter(min_gram, max_gram, |min_gram, max_gram| TokenFilter::NGram { min_gram, max_gram, preserve_original })
                    .map(|f| vec![f])
            };
            no_synonyms(name, create)
        }
        "reverse" => TokenFilterFactory::plain(name, vec![TokenFilter::Reverse], false),
        "porter_stem" => TokenFilterFactory::plain(name, vec![TokenFilter::PorterStem], false),
        // SnowballTokenFilterFactory: the stemmer class is looked up when a
        // filter is made
        "snowball" => {
            let language = get(s, "language").or_else(|| get(s, "name")).map(|v| v.into_owned());
            let class = capitalize(language.as_deref().unwrap_or("English"));
            TokenFilterFactory { create: snowball_filter(&class).map(|f| vec![f]), ..TokenFilterFactory::plain(name, vec![], false) }
        }
        // ArabicStemTokenFilterFactory, CzechStemTokenFilterFactory,
        // KStemTokenFilterFactory, PersianStemTokenFilterFactory,
        // RussianStemTokenFilterFactory (SnowballFilter(input, "Russian"))
        "arabic_stem" => TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Arabic)], false),
        "czech_stem" => TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Czech)], false),
        "kstem" => TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::KStem)], false),
        "persian_stem" => TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Persian)], false),
        "russian_stem" => TokenFilterFactory::plain(name, vec![TokenFilter::Snowball("Russian".into())], false),
        // BrazilianStemTokenFilterFactory, GermanStemTokenFilterFactory,
        // DutchStemTokenFilterFactory, FrenchStemTokenFilterFactory: the
        // stem exclusions marked keywords (a marker even when there are
        // none), then the stemmer
        "brazilian_stem" | "german_stem" | "dutch_stem" | "french_stem" => {
            let marker = TokenFilter::KeywordMarker { keywords: Arc::new(parse_stem_exclusion(s)) };
            let stem = match kind {
                "brazilian_stem" => TokenFilter::Stem(Stemmer::Brazilian),
                "german_stem" => TokenFilter::Stem(Stemmer::German),
                "dutch_stem" => TokenFilter::Snowball("Dutch".into()),
                _ => TokenFilter::Snowball("French".into()),
            };
            TokenFilterFactory::plain(name, vec![marker, stem], false)
        }
        // PredicateTokenFilterScriptFactory: the script compiled when the
        // factory is made
        "predicate_token_filter" => {
            let script = analysis_scripts::compile(&sub_settings(s, "script"), name, kind)?;
            TokenFilterFactory::plain(name, vec![TokenFilter::Extension(Extension(Arc::new(ScriptFilter { script })))], false)
        }
        // ScriptedConditionTokenFilterFactory: the script, then `filter`;
        // create() before getChainAwareTokenFilterFactory throws
        "condition" => {
            let script = analysis_scripts::compile(&sub_settings(s, "script"), name, kind)?;
            let filters = get_as_list(s, "filter");
            if filters.is_empty() {
                return Err(AnalysisError::iae(format!("Empty list of filters provided to tokenfilter [{name}]")));
            }
            TokenFilterFactory {
                refers: Some(Arc::new(Refers::Condition { script, filters })),
                ..TokenFilterFactory::plain(name, Vec::new(), false).with_create(Err(AnalysisError::Wrapped {
                    kind: "unsupported_operation_exception",
                    reason: "getChainAwareTokenFilterFactory should be called first".into(),
                    cause: None,
                }))
            }
        }
        // MultiplexerTokenFilterFactory: create() before
        // getChainAwareTokenFilterFactory throws
        "multiplexer" => TokenFilterFactory {
            refers: Some(Arc::new(Refers::Multiplexer(MultiplexerSpec {
                filters: get_as_list(s, "filters"),
                preserve_original: get_as_boolean(s, "preserve_original", true)?,
            }))),
            ..no_synonyms(
                name,
                Err(AnalysisError::Wrapped {
                    kind: "unsupported_operation_exception",
                    reason: "TokenFilterFactory.getChainAwareTokenFilterFactory() must be called first".into(),
                    cause: None,
                }),
            )
        },
        // WordDelimiterTokenFilterFactory, WordDelimiterGraphTokenFilterFactory
        "word_delimiter" => {
            let config = word_delimiter_config(s, false)?;
            TokenFilterFactory {
                breaks_fvh: true,
                ..no_synonyms(name, Ok(vec![TokenFilter::WordDelimiter(Arc::new(config))]))
            }
        }
        "word_delimiter_graph" => {
            let config = word_delimiter_config(s, true)?;
            no_synonyms(name, Ok(vec![TokenFilter::WordDelimiterGraph(Arc::new(config))]))
        }
        // CJKBigramFilterFactory: the scripts not ignored; with unigrams the
        // stream is no graph (DisableGraphAttribute) and parses no synonyms
        "cjk_bigram" => {
            let output_unigrams = get_as_boolean(s, "output_unigrams", false)?;
            let ignored = get_as_list(s, "ignored_scripts");
            let flags = [("han", cjk::HAN), ("hiragana", cjk::HIRAGANA), ("katakana", cjk::KATAKANA), ("hangul", cjk::HANGUL)]
                .iter()
                .filter(|(script, _)| !ignored.iter().any(|i| i == script))
                .fold(0, |flags, (_, flag)| flags | flag);
            let filters = vec![TokenFilter::CjkBigram { flags, output_unigrams }];
            if output_unigrams {
                TokenFilterFactory { disables_graph: true, ..no_synonyms(name, Ok(filters)) }
            } else {
                TokenFilterFactory::plain(name, filters, false)
            }
        }
        // CommonGramsTokenFilterFactory: `common_words`
        // (Analysis.parseCommonWords, `_none_` an empty set), required
        "common_grams" => {
            let ignore_case = get_as_boolean(s, "ignore_case", false)?;
            let query_mode = get_as_boolean(s, "query_mode", false)?;
            let Some(words) = parse_words(s, "common_words", ignore_case)? else {
                return Err(AnalysisError::iae(
                    "missing or empty [common_words] or [common_words_path] configuration for common_grams token filter",
                ));
            };
            no_synonyms(name, Ok(vec![TokenFilter::CommonGrams { words: Arc::new(words), query_mode }]))
        }
        // FlattenGraphTokenFilterFactory
        "flatten_graph" => TokenFilterFactory::plain(name, vec![TokenFilter::FlattenGraph], false),
        // DelimitedPayloadTokenFilterFactory: the delimiter's first char,
        // the encoding float, int or identity (anything else: float)
        "delimited_payload" => {
            let delimiter = match get(s, "delimiter") {
                None => core_analysis_lucene::payloads::DEFAULT_DELIMITER,
                // String.charAt(0)
                Some(d) => d.encode_utf16().next().ok_or_else(|| AnalysisError::Wrapped {
                    kind: "string_index_out_of_bounds_exception",
                    reason: "Index 0 out of bounds for length 0".into(),
                    cause: None,
                })?,
            };
            let encoding = match get(s, "encoding").as_deref() {
                Some("int") => PayloadEncoding::Integer,
                Some("identity") => PayloadEncoding::Identity,
                _ => PayloadEncoding::Float,
            };
            let filter = DelimitedPayloadFilter { delimiter, encoding };
            TokenFilterFactory::plain(name, vec![TokenFilter::Extension(Extension(Arc::new(filter)))], false)
        }
        // MinHashTokenFilterFactory: the settings bounded, then handed to
        // Lucene's MinHashFilterFactory (withRotation parsed leniently,
        // defaulting to bucketCount > 1); MinHashFilter checks the counts
        "min_hash" => {
            const MAX: i32 = 10_000;
            let hash_count = get_as_int(s, "hash_count", min_hash::DEFAULT_HASH_COUNT)?;
            let bucket_count = get_as_int(s, "bucket_count", min_hash::DEFAULT_BUCKET_COUNT)?;
            let hash_set_size = get_as_int(s, "hash_set_size", min_hash::DEFAULT_HASH_SET_SIZE)?;
            let params = [("hash_count", hash_count), ("bucket_count", bucket_count), ("hash_set_size", hash_set_size)];
            for (key, value) in params {
                if get(s, key).is_some() && value > MAX {
                    return Err(AnalysisError::iae(format!("[{key}] must not exceed [{MAX}] but was [{value}]")));
                }
            }
            if params.iter().any(|(key, _)| get(s, key).is_some()) {
                let max_token_count = limits.max_token_count as i64;
                let max_output_tokens = hash_count as i64 * bucket_count as i64 * hash_set_size as i64;
                if max_output_tokens > max_token_count {
                    return Err(AnalysisError::iae(format!(
                        "The product of hash_count [{hash_count}], bucket_count [{bucket_count}], and hash_set_size \
                         [{hash_set_size}] is [{max_output_tokens}], which exceeds the maximum token count limit \
                         [{max_token_count}]. This limit can be set by changing the [index.analyze.max_token_count] \
                         index level setting."
                    )));
                }
            }
            let with_rotation = match get(s, "with_rotation") {
                Some(v) => v.eq_ignore_ascii_case("true"),
                None => min_hash::default_with_rotation(bucket_count),
            };
            let create = min_hash::check_min_hash_args(hash_count, bucket_count, hash_set_size)
                .map(|()| vec![TokenFilter::MinHash { hash_count, bucket_count, hash_set_size, with_rotation }])
                .map_err(AnalysisError::IllegalArgument);
            TokenFilterFactory { rejects_synonyms: false, ..no_synonyms(name, create) }
        }
        // DictionaryCompoundWordTokenFilterFactory: `word_list`
        // (Analysis.getWordSet, `word_list_case`); the factory passes
        // reuseChars = true where Lucene 10 takes
        // onlyLongestMatchIgnoreSubwords, so subwords are always skipped;
        // the dictionary is not decompounded while a later filter parses
        // synonyms (IDENTITY_FILTER)
        "dictionary_decompounder" => {
            let config = CompoundConfig {
                min_word_size: get_as_int(s, "min_word_size", compound::DEFAULT_MIN_WORD_SIZE)?,
                min_subword_size: get_as_int(s, "min_subword_size", compound::DEFAULT_MIN_SUBWORD_SIZE)?,
                max_subword_size: get_as_int(s, "max_subword_size", compound::DEFAULT_MAX_SUBWORD_SIZE)?,
                only_longest_match: get_as_boolean(s, "only_longest_match", false)?,
                only_longest_match_ignore_subwords: true,
            };
            let Some(word_list) = get_word_list(s, "word_list")? else {
                return Err(AnalysisError::iae(format!(
                    "word_list must be provided for [{name}], either as a path to a file, or directly"
                )));
            };
            let ignore_case = get_as_boolean(s, "word_list_case", false)?;
            let words = CharArraySet::new(word_list.iter().map(String::as_str), ignore_case);
            let create = config
                .check()
                .map(|()| vec![TokenFilter::DictionaryCompound { dictionary: Arc::new(words), config }])
                .map_err(AnalysisError::IllegalArgument);
            TokenFilterFactory {
                synonym_filter: Some(Vec::new()),
                rejects_synonyms: false,
                ..no_synonyms(name, create)
            }
        }
        // StemmerOverrideTokenFilterFactory: `rules` (Analysis.getWordList),
        // each "key, key => stem"
        "stemmer_override" => {
            let Some(rules) = get_word_list(s, "rules")? else {
                return Err(AnalysisError::iae(
                    "stemmer override filter requires either `rules` or `rules_path` to be configured",
                ));
            };
            let map = stemmer_override_rules(&rules)?;
            TokenFilterFactory::plain(name, vec![TokenFilter::StemmerOverride(Arc::new(map))], false)
        }
        // StemmerTokenFilterFactory: the language is checked when the
        // factory is made
        "stemmer" => {
            let language = get(s, "language").or_else(|| get(s, "name")).map(|v| v.into_owned());
            let language = capitalize(language.as_deref().unwrap_or("porter"));
            TokenFilterFactory::plain(name, vec![stemmer_filter(&language)?], false)
        }
        // ShingleTokenFilterFactory: the sizes' spread bounded by the index
        "shingle" => {
            let max_shingle_size = get_as_int(s, "max_shingle_size", shingle::DEFAULT_MAX_SHINGLE_SIZE)?;
            let min_shingle_size = get_as_int(s, "min_shingle_size", shingle::DEFAULT_MIN_SHINGLE_SIZE)?;
            let output_unigrams = get_as_boolean(s, "output_unigrams", true)?;
            let shingle_diff = max_shingle_size
                .wrapping_sub(min_shingle_size)
                .wrapping_add(if output_unigrams { 1 } else { 0 });
            if shingle_diff > limits.max_shingle_diff {
                return Err(AnalysisError::iae(format!(
                    "In Shingle TokenFilter the difference between max_shingle_size and min_shingle_size (and +1 if \
                     outputting unigrams) must be less than or equal to: [{}] but was [{shingle_diff}]. This limit can be \
                     set by changing the [index.max_shingle_diff] index level setting.",
                    limits.max_shingle_diff
                )));
            }
            let output_unigrams_if_no_shingles = get_as_boolean(s, "output_unigrams_if_no_shingles", false)?;
            let token_separator = get(s, "token_separator").map(|v| v.into_owned());
            let filler_token = get(s, "filler_token").map(|v| v.into_owned());
            // Factory.create: the filter's constructor checks the sizes
            let create = shingle::ShingleConfig::new(min_shingle_size, max_shingle_size)
                .map(|mut c| {
                    c.output_unigrams = output_unigrams;
                    c.output_unigrams_if_no_shingles = output_unigrams_if_no_shingles;
                    c.token_separator = token_separator.unwrap_or_else(|| shingle::DEFAULT_TOKEN_SEPARATOR.into());
                    c.filler_token = filler_token.unwrap_or_else(|| shingle::DEFAULT_FILLER_TOKEN.into());
                    vec![TokenFilter::Shingle(Arc::new(c))]
                })
                .map_err(AnalysisError::IllegalArgument);
            TokenFilterFactory {
                // shingles of different sizes are not aligned in positions
                disables_graph: output_unigrams || min_shingle_size != max_shingle_size,
                shingle: Some(ShingleSizes { min_shingle_size, max_shingle_size, output_unigrams }),
                ..no_synonyms(name, create)
            }
        }
        // KeywordMarkerTokenFilterFactory
        "keyword_marker" => {
            let ignore_case = get_as_boolean(s, "ignore_case", false)?;
            if get(s, "keywords_pattern").is_some() {
                if get(s, "keywords").is_some() || get(s, "keywords_path").is_some() {
                    return Err(AnalysisError::iae("cannot specify both `keywords_pattern` and `keywords` or `keywords_path`"));
                }
                return Err(AnalysisError::NotSupported("[keywords_pattern] is not supported yet".into()));
            }
            // Analysis.getWordSet: the file or the list, as a set of
            // keywords_case
            let Some(list) = get_word_list(s, "keywords")? else {
                return Err(AnalysisError::iae(
                    "keyword filter requires either `keywords`, `keywords_path`, or `keywords_pattern` to be configured",
                ));
            };
            let words_case = get_as_boolean(s, "keywords_case", false)?;
            let words = CharArraySet::new(list.iter().map(String::as_str), words_case);
            let keywords = CharArraySet::new(words.iter(), ignore_case);
            let updateable = get_as_boolean(s, "updateable", false)?;
            let mut f = TokenFilterFactory::plain(name, vec![TokenFilter::KeywordMarker { keywords: Arc::new(keywords) }], false);
            if updateable {
                f.mode = AnalysisMode::SearchTime;
            }
            f
        }
        // LowerCaseTokenFilterFactory: the language is checked by create()
        "lowercase" => {
            let lang = get(s, "language").map(|l| l.into_owned());
            let create = match lang.as_deref() {
                None => Ok(vec![TokenFilter::LowerCase]),
                Some(l) if java_equals_ignore_case(l, "greek") => Ok(vec![TokenFilter::GreekLowerCase]),
                Some(l) if java_equals_ignore_case(l, "irish") => Ok(vec![TokenFilter::IrishLowerCase]),
                Some(l) if java_equals_ignore_case(l, "turkish") => Ok(vec![TokenFilter::TurkishLowerCase]),
                Some(l) => Err(AnalysisError::iae(format!("language [{l}] not support for lower case"))),
            };
            TokenFilterFactory {
                name: name.into(),
                normalize: create.clone().ok(),
                create,
                mode: AnalysisMode::All,
                synonym_filter: None,
                rejects_synonyms: false,
                breaks_fvh: false,
                disables_graph: false,
                shingle: None,
                synonyms: None,
                refers: None,
                resources: Vec::new(),
            }
        }
        "uppercase" => TokenFilterFactory::plain(name, vec![TokenFilter::UpperCase], true),
        "asciifolding" => {
            let preserve_original = get_as_boolean(s, "preserve_original", false)?;
            TokenFilterFactory {
                name: name.into(),
                create: Ok(vec![TokenFilter::AsciiFolding { preserve_original }]),
                // normalization emits one token: never the original too
                normalize: Some(vec![TokenFilter::AsciiFolding { preserve_original: false }]),
                mode: AnalysisMode::All,
                // synonym rules are parsed without the originals too
                // (LUCENE-7536)
                synonym_filter: preserve_original.then(|| vec![TokenFilter::AsciiFolding { preserve_original: false }]),
                rejects_synonyms: false,
                breaks_fvh: false,
                disables_graph: false,
                shingle: None,
                synonyms: None,
                refers: None,
                resources: Vec::new(),
            }
        }
        "trim" => {
            if s.contains_key("update_offsets") {
                return Err(AnalysisError::iae("update_offsets is not supported anymore. Please fix your analysis chain"));
            }
            TokenFilterFactory::plain(name, vec![TokenFilter::Trim], true)
        }
        "stop" => {
            let ignore_case = get_as_boolean(s, "ignore_case", false)?;
            let remove_trailing = get_as_boolean(s, "remove_trailing", true)?;
            let stop_words = parse_stop_words(s, ENGLISH_STOP_WORDS, ignore_case)?;
            if s.contains_key("enable_position_increments") {
                return Err(AnalysisError::iae(
                    "enable_position_increments is not supported anymore. Please fix your analysis chain",
                ));
            }
            if !remove_trailing {
                // SuggestStopFilter
                return Err(AnalysisError::NotSupported("[remove_trailing] set to [false] is not supported yet".into()));
            }
            TokenFilterFactory::plain(name, vec![TokenFilter::Stop { stop_words: Arc::new(stop_words) }], false)
        }
        "apostrophe" => TokenFilterFactory::plain(name, vec![TokenFilter::Apostrophe], false),
        "classic" => TokenFilterFactory::plain(name, vec![TokenFilter::Classic], false),
        "decimal_digit" => TokenFilterFactory::plain(name, vec![TokenFilter::DecimalDigit], true),
        "cjk_width" => TokenFilterFactory::plain(name, vec![TokenFilter::CjkWidth], true),
        "scandinavian_folding" => TokenFilterFactory::plain(name, vec![TokenFilter::ScandinavianFolding], true),
        "scandinavian_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::ScandinavianNormalization], true),
        "german_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::GermanNormalization], true),
        "remove_duplicates" => TokenFilterFactory::plain(name, vec![TokenFilter::RemoveDuplicates], false),
        "arabic_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::ArabicNormalization], true),
        "persian_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::PersianNormalization], true),
        "sorani_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::SoraniNormalization], true),
        "hindi_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::HindiNormalization], true),
        "bengali_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::BengaliNormalization], true),
        "indic_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::IndicNormalization], true),
        "serbian_normalization" => TokenFilterFactory::plain(name, vec![TokenFilter::SerbianNormalization], true),
        // ElisionTokenFilterFactory: Analysis.parseArticles
        "elision" => {
            let articles_case = get_as_boolean(s, "articles_case", false)?;
            let articles = match get(s, "articles") {
                Some(v) if v == "_none_" => CharArraySet::new([], articles_case),
                Some(_) => CharArraySet::new(get_as_list(s, "articles").iter().map(String::as_str), articles_case),
                None => match word_list_file(s, "articles")? {
                    Some(words) => CharArraySet::new(words.iter().map(String::as_str), articles_case),
                    None => return Err(AnalysisError::iae("elision filter requires [articles] or [articles_path] setting")),
                },
            };
            TokenFilterFactory::plain(name, vec![TokenFilter::Elision { articles: Arc::new(articles) }], true)
        }
        // LengthTokenFilterFactory; LengthFilter checks the bounds
        "length" => {
            let min = get_as_int(s, "min", 0)?;
            let max = get_as_int(s, "max", i32::MAX)?;
            if s.contains_key("enable_position_increments") {
                return Err(AnalysisError::iae(
                    "enable_position_increments is not supported anymore. Please fix your analysis chain",
                ));
            }
            let create = filters::check_length(min, max)
                .map(|()| vec![TokenFilter::Length { min, max }])
                .map_err(AnalysisError::IllegalArgument);
            TokenFilterFactory { rejects_synonyms: false, ..no_synonyms(name, create) }
        }
        // LimitTokenCountFilterFactory; LimitTokenCountFilter checks the count
        "limit" => {
            let max_token_count = get_as_int(s, "max_token_count", 1)?;
            let consume_all = get_as_boolean(s, "consume_all_tokens", false)?;
            let create = filters::check_limit(max_token_count)
                .map(|()| vec![TokenFilter::Limit { max_token_count: max_token_count as usize, consume_all }])
                .map_err(AnalysisError::IllegalArgument);
            TokenFilterFactory { rejects_synonyms: false, ..no_synonyms(name, create) }
        }
        // TruncateTokenFilterFactory
        "truncate" => {
            let length = get_as_int(s, "length", -1)?;
            if length <= 0 {
                return Err(AnalysisError::iae("length parameter must be provided"));
            }
            TokenFilterFactory::plain(name, vec![TokenFilter::Truncate { length: length as usize }], false)
        }
        // KeepWordFilterFactory: Analysis.getWordSet
        "keep" => {
            let words = s.contains_key("keep_words");
            let path = s.contains_key("keep_words_path");
            if words == path {
                return Err(AnalysisError::iae("keep requires either `keep_words` or `keep_words_path` to be configured"));
            }
            if s.contains_key("enable_position_increments") {
                return Err(AnalysisError::iae(
                    "enable_position_increments is not supported anymore. Please fix your analysis chain",
                ));
            }
            let keep_words = get_word_list(s, "keep_words")?.unwrap_or_default();
            let ignore_case = get_as_boolean(s, "keep_words_case", false)?;
            let words = CharArraySet::new(keep_words.iter().map(String::as_str), ignore_case);
            TokenFilterFactory::plain(name, vec![TokenFilter::KeepWords { words: Arc::new(words) }], false)
        }
        // KeepTypesFilterFactory
        "keep_types" => {
            if !s.contains_key("types") {
                return Err(AnalysisError::iae("keep_types requires `types` to be configured"));
            }
            let mode = get(s, "mode").map(|m| m.into_owned()).unwrap_or_else(|| "include".into());
            let use_white_list = match mode.to_lowercase().as_str() {
                "include" => true,
                "exclude" => false,
                _ => {
                    return Err(AnalysisError::iae(format!(
                        "`keep_types` tokenfilter mode can only be [include] or [exclude] but was [{mode}]."
                    )))
                }
            };
            let types = Arc::new(get_as_list(s, "types"));
            TokenFilterFactory::plain(name, vec![TokenFilter::KeepTypes { types, use_white_list }], false)
        }
        // FingerprintTokenFilterFactory: FingerprintAnalyzerProvider.parseSeparator
        "fingerprint" => {
            let separator = parse_separator(s)?;
            let max_output_size = get_as_int(s, "max_output_size", 255)?;
            no_synonyms(name, Ok(vec![TokenFilter::Fingerprint { max_output_size, separator }]))
        }
        // PatternReplaceTokenFilterFactory
        "pattern_replace" => {
            let Some(pattern) = get(s, "pattern") else {
                return Err(AnalysisError::iae(format!("pattern is missing for [{name}] token filter of type 'pattern_replace'")));
            };
            let pattern = regex_compile(&pattern, get(s, "flags").as_deref())?;
            let replacement = get(s, "replacement").map(|r| r.into_owned()).unwrap_or_default();
            let all = get_as_boolean(s, "all", true)?;
            // Matcher.appendReplacement throws once a match is replaced: the
            // filter is refused when it is made instead
            cr_java_regex::check_replacement(&pattern, &replacement).map_err(|e| {
                AnalysisError::NotSupported(format!(
                    "a pattern_replace token filter whose replacement [{replacement}] fails on a match ({}) is not supported yet",
                    match_error_reason(e)
                ))
            })?;
            let filter = TokenFilter::PatternReplace { pattern: JavaPattern(Arc::new(pattern)), replacement, all };
            TokenFilterFactory::plain(name, vec![filter], true)
        }
        // PatternCaptureGroupTokenFilterFactory: getAsList(patterns, null,
        // false), so a string is one pattern
        "pattern_capture" => {
            let regexes = match s.get("patterns") {
                None => {
                    return Err(AnalysisError::iae(format!("required setting 'patterns' is missing for token filter [{name}]")))
                }
                Some(SettingValue::List(l)) => l.clone(),
                Some(SettingValue::Str(v)) => vec![v.clone()],
            };
            let mut patterns = Vec::with_capacity(regexes.len());
            for regex in &regexes {
                patterns.push(JavaPattern(Arc::new(regex_compile(regex, None)?)));
            }
            let preserve_original = get_as_boolean(s, "preserve_original", true)?;
            let filter = TokenFilter::PatternCapture { patterns: Arc::new(patterns), preserve_original };
            TokenFilterFactory::plain(name, vec![filter], false)
        }
        // UniqueTokenFilterFactory
        "unique" => {
            let only_on_same_position = get_as_boolean(s, "only_on_same_position", false)?;
            TokenFilterFactory::plain(name, vec![unique_filter(only_on_same_position)], false)
        }
        // AnalysisModule's "standard": removed for indices created since 7.0
        "standard" => return Err(AnalysisError::iae("The [standard] token filter has been removed.")),
        "synonym" | "synonym_graph" => synonym_factory(kind, name, s)?,
        _ => unreachable!("every ported filter type is handled"),
    })
}

/// A pre-configured token filter (no settings): `None` when the name has
/// none.
fn pre_configured_filter(name: &str) -> Option<Result<TokenFilterFactory, AnalysisError>> {
    if !PRE_CONFIGURED_FILTERS.contains(&name) {
        return None;
    }
    Some(match name {
        // PreConfiguredTokenFilter.singleton(name, useFilterForMultitermQueries, ...)
        "lowercase" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::LowerCase], true)),
        "uppercase" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::UpperCase], true)),
        "asciifolding" => {
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::AsciiFolding { preserve_original: false }], true))
        }
        "trim" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Trim], true)),
        // singleton(name, false, false, ...): no synonym parsing
        "edge_ngram" => Ok(no_synonyms(name, Ok(vec![TokenFilter::EdgeNGram { min_gram: 1, max_gram: 1, preserve_original: false }]))),
        "ngram" => Ok(no_synonyms(name, Ok(vec![TokenFilter::NGram { min_gram: 1, max_gram: 2, preserve_original: false }]))),
        "porter_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::PorterStem], false)),
        "snowball" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Snowball("English".into())], false)),
        "stemmer" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::PorterStem], false)),
        "arabic_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Arabic)], false)),
        "brazilian_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Brazilian)], false)),
        "czech_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::Czech)], false)),
        "dutch_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Snowball("Dutch".into())], false)),
        "french_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Snowball("French".into())], false)),
        "german_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::German)], false)),
        "kstem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stem(Stemmer::KStem)], false)),
        "russian_stem" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Snowball("Russian".into())], false)),
        "reverse" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Reverse], false)),
        "cjk_bigram" => Ok(TokenFilterFactory::plain(
            name,
            vec![TokenFilter::CjkBigram { flags: cjk::HAN | cjk::HIRAGANA | cjk::KATAKANA | cjk::HANGUL, output_unigrams: false }],
            false,
        )),
        "keyword_repeat" => Ok(no_synonyms(name, Ok(vec![TokenFilter::KeywordRepeat]))),
        "delimited_payload" => {
            let filter = DelimitedPayloadFilter { delimiter: core_analysis_lucene::payloads::DEFAULT_DELIMITER, encoding: PayloadEncoding::Float };
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Extension(Extension(Arc::new(filter)))], false))
        }
        // PreConfiguredTokenFilter.singleton("type_as_payload", false, ...)
        "type_as_payload" => {
            let filter = crate::analysis_filters::TypeAsPayloadFilter;
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Extension(Extension(Arc::new(filter)))], false))
        }
        "common_grams" => Ok(no_synonyms(
            name,
            Ok(vec![TokenFilter::CommonGrams { words: Arc::new(CharArraySet::new([], false)), query_mode: false }]),
        )),
        // WordDelimiterFilter and (indices since 7.3.0, offsets adjusted)
        // WordDelimiterGraphFilter: the default table and flags, no
        // protected words
        "word_delimiter" | "word_delimiter_graph" => {
            use core_analysis_lucene::word_delimiter as wd;
            let config = WordDelimiterConfig {
                flags: wd::GENERATE_WORD_PARTS
                    | wd::GENERATE_NUMBER_PARTS
                    | wd::SPLIT_ON_CASE_CHANGE
                    | wd::SPLIT_ON_NUMERICS
                    | wd::STEM_ENGLISH_POSSESSIVE,
                char_type_table: wd::default_char_type_table(),
                protected_words: None,
                adjust_internal_offsets: name == "word_delimiter_graph",
            };
            let filter = if name == "word_delimiter" {
                TokenFilter::WordDelimiter(Arc::new(config))
            } else {
                TokenFilter::WordDelimiterGraph(Arc::new(config))
            };
            Ok(no_synonyms(name, Ok(vec![filter])))
        }
        // singleton("shingle", false, false, ...): new ShingleFilter(input)
        // with a DisableGraphAttribute
        "shingle" => {
            let config = shingle::ShingleConfig::new(shingle::DEFAULT_MIN_SHINGLE_SIZE, shingle::DEFAULT_MAX_SHINGLE_SIZE)
                .expect("the default sizes are valid");
            Ok(TokenFilterFactory {
                disables_graph: true,
                ..no_synonyms(name, Ok(vec![TokenFilter::Shingle(Arc::new(config))]))
            })
        }
        "apostrophe" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Apostrophe], false)),
        "classic" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Classic], false)),
        "arabic_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::ArabicNormalization], true)),
        "persian_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::PersianNormalization], true)),
        "sorani_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::SoraniNormalization], true)),
        "hindi_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::HindiNormalization], true)),
        "bengali_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::BengaliNormalization], true)),
        "indic_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::IndicNormalization], true)),
        "cjk_width" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::CjkWidth], true)),
        "decimal_digit" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::DecimalDigit], true)),
        "elision" => {
            let articles = Arc::new(CharArraySet::new(filters::FRENCH_ARTICLES.iter().copied(), true));
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Elision { articles }], true))
        }
        "german_normalization" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::GermanNormalization], true)),
        "length" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Length { min: 0, max: i32::MAX }], false)),
        "limit" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Limit { max_token_count: 1, consume_all: false }], false)),
        "scandinavian_folding" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::ScandinavianFolding], true)),
        "scandinavian_normalization" => {
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::ScandinavianNormalization], true))
        }
        "truncate" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Truncate { length: 10 }], false)),
        "unique" => Ok(TokenFilterFactory::plain(name, vec![unique_filter(false)], false)),
        "stop" => {
            let words = Arc::new(CharArraySet::new(ENGLISH_STOP_WORDS.iter().copied(), false));
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stop { stop_words: words }], false))
        }
        // the pre-configured "standard" throws when a stream is created
        "standard" => Ok(TokenFilterFactory {
            name: name.into(),
            create: Err(AnalysisError::iae("The [standard] token filter has been removed.")),
            normalize: Some(Vec::new()),
            mode: AnalysisMode::All,
            synonym_filter: None,
            rejects_synonyms: false,
            breaks_fvh: false,
            disables_graph: false,
            shingle: None,
            synonyms: None,
            refers: None,
            resources: Vec::new(),
        }),
        other => Err(not_supported(Component::Filter, other)),
    })
}

/// Where a synonym filter's rules come from (SynonymsSource).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SynonymsSource {
    /// `synonyms`: the rules in the settings
    Inline,
    /// `synonyms_set`: the synonyms sets of the `.synonyms` index
    Index,
    /// `synonyms_path`: a file in the config directory
    LocalFile,
}

/// A synonym or synonym_graph filter's settings (SynonymTokenFilterFactory,
/// SynonymGraphTokenFilterFactory).
#[derive(Debug, PartialEq)]
struct SynonymFactory {
    graph: bool,
    source: SynonymsSource,
    settings: ComponentSettings,
    expand: bool,
    /// `format` is "wordnet" (any case); any other value is Solr's
    wordnet: bool,
    lenient: bool,
}

/// Settings.hasValue
fn has_value(s: &ComponentSettings, key: &str) -> bool {
    s.contains_key(key)
}

/// SynonymTokenFilterFactory's constructor: the source, `expand` (true),
/// `format`, `updateable` (search time only) and `lenient` (updateable's
/// value, for indices created since LENIENT_UPDATEABLE_SYNONYMS).
fn synonym_factory(kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenFilterFactory, AnalysisError> {
    let source = if has_value(s, "synonyms") {
        SynonymsSource::Inline
    } else if has_value(s, "synonyms_set") {
        SynonymsSource::Index
    } else if has_value(s, "synonyms_path") {
        SynonymsSource::LocalFile
    } else {
        return Err(AnalysisError::iae(
            "synonym requires either `synonyms`, `synonyms_set` or `synonyms_path` to be configured",
        ));
    };
    let expand = get_as_boolean(s, "expand", true)?;
    let format = get(s, "format").map(|f| f.into_owned()).unwrap_or_default();
    let updateable = get_as_boolean(s, "updateable", false)?;
    let lenient = get_as_boolean(s, "lenient", updateable)?;
    let graph = kind == "synonym_graph";
    let method = if graph { "createPerAnalyzerSynonymGraphFactory" } else { "createPerAnalyzerSynonymFactory" };
    Ok(TokenFilterFactory {
        name: name.into(),
        create: Err(AnalysisError::IllegalState(format!(
            "Call {method} to specialize this factory for an analysis chain first"
        ))),
        normalize: None,
        mode: if updateable { AnalysisMode::SearchTime } else { AnalysisMode::All },
        synonym_filter: None,
        rejects_synonyms: false,
        breaks_fvh: false,
        disables_graph: false,
        shingle: None,
        synonyms: Some(Arc::new(SynonymFactory {
            graph,
            source,
            settings: s.clone(),
            expand,
            wordnet: format.eq_ignore_ascii_case("wordnet"),
            lenient,
        })),
        refers: None,
        resources: Vec::new(),
    })
}

/// The analyzer that parses a synonym filter's rules (buildSynonymAnalyzer):
/// the chain's char filters and tokenizer and the getSynonymFilter of the
/// filters before it,
/// or the IllegalArgumentException a component throws when it is run.
struct RuleAnalyzer {
    chain: Result<Chain, String>,
    builder: SynonymMapBuilder,
    lenient: bool,
}

/// ESSolrSynonymParser and ESWordnetSynonymParser: lenient, a phrase that
/// fails to analyze becomes empty and the rules with an empty side are
/// left out.
impl RuleSink for RuleAnalyzer {
    fn analyze(&mut self, text: &str) -> Result<String, String> {
        let result = match &self.chain {
            Ok(chain) => synonym::analyze_phrase(text, &chain.analyze(text)),
            Err(e) => Err(e.clone()),
        };
        match result {
            Err(_) if self.lenient => Ok(String::new()),
            other => other,
        }
    }

    fn add(&mut self, input: &str, output: &str, include_orig: bool) -> Result<(), String> {
        if !self.lenient || (!input.is_empty() && !output.is_empty()) {
            self.builder.add(input, output, include_orig)?;
        }
        Ok(())
    }
}

impl TokenFilterFactory {
    /// MultiplexerTokenFilterFactory.getChainAwareTokenFilterFactory: the
    /// filters it refers to, each resolved and made chain-aware after the
    /// filters before the multiplexer (those of a comma-separated chain
    /// after the ones before them in it too), behind an identity branch
    /// when it preserves the original; its mode merges theirs.
    #[allow(clippy::too_many_arguments)]
    fn multiplexer(
        self,
        spec: &MultiplexerSpec,
        char_filters: &[CharFilter],
        tokenizer: Result<&Tokenizer, &AnalysisError>,
        previous: &[TokenFilterFactory],
        context: BuildContext,
        resolve: &dyn Fn(&str) -> Result<Option<TokenFilterFactory>, AnalysisError>,
        path: &[String],
    ) -> Result<TokenFilterFactory, AnalysisError> {
        let path = enter(&self.name, path)?;
        let lookup = |name: &str| -> Result<TokenFilterFactory, AnalysisError> {
            resolve(name)?.ok_or_else(|| {
                AnalysisError::iae(format!("Multiplexing filter [{}] refers to undefined tokenfilter [{name}]", self.name))
            })
        };
        let mut mode = AnalysisMode::All;
        let mut resources: Vec<String> = Vec::new();
        let mut add_resources = |f: &TokenFilterFactory| {
            for set in f.synonyms.as_ref().and_then(|s| s.sets()).unwrap_or_default().into_iter().chain(f.resources.clone()) {
                if !resources.contains(&set) {
                    resources.push(set);
                }
            }
        };
        // each branch: its name and its filters' create()
        let mut branches: Vec<(String, Result<Vec<TokenFilter>, AnalysisError>)> = Vec::new();
        if spec.preserve_original {
            branches.push((String::new(), Ok(Vec::new())));
        }
        for filter in &spec.filters {
            // Strings.tokenizeToStringArray(filter, ","): trimmed, the
            // empty ones dropped
            let parts: Vec<&str> =
                filter.split(',').map(|p| p.trim_matches(|c: char| c <= ' ')).filter(|p| !p.is_empty()).collect();
            if parts.len() == 1 {
                let factory = lookup(parts[0])?;
                add_resources(&factory);
                let factory = factory.chain_aware(char_filters, tokenizer, previous, context, resolve, &path)?;
                mode = mode.merge(factory.mode)?;
                add_resources(&factory);
                branches.push((filter.clone(), factory.create.clone()));
            } else {
                let mut existing = previous.to_vec();
                let mut chain: Result<Vec<TokenFilter>, AnalysisError> = Ok(Vec::new());
                for part in parts {
                    let factory = lookup(part)?;
                    add_resources(&factory);
                    let factory = factory.chain_aware(char_filters, tokenizer, &existing, context, resolve, &path)?;
                    mode = mode.merge(factory.mode)?;
                    add_resources(&factory);
                    if let Ok(filters) = &mut chain {
                        match &factory.create {
                            Ok(f) => filters.extend(f.iter().cloned()),
                            Err(e) => chain = Err(e.clone()),
                        }
                    }
                    existing.push(factory);
                }
                branches.push((filter.clone(), chain));
            }
        }
        // a branch that reads a token ahead before it emits a copy's tokens
        // moves the multiplexer's selector first, so the next branch filters
        // those tokens too (MultiplexTokenFilter's ConditionalTokenFilters
        // select by the selector): not reproduced, refused but in the last
        // branch, after which no branch selects
        let last = branches.len().saturating_sub(1);
        let create = branches
            .into_iter()
            .enumerate()
            .map(|(i, (name, filters))| {
                let filters = filters?;
                if i < last && filters.iter().any(TokenFilter::reads_ahead) {
                    return Err(AnalysisError::NotSupported(format!(
                        "a [multiplexer] filter with a branch [{name}] that reads tokens ahead (shingles, synonyms and \
                         other filters over several tokens) before its last branch is not supported yet"
                    )));
                }
                Ok(filters)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|branches| vec![TokenFilter::Extension(Extension(Arc::new(MultiplexFilter { branches })))]);
        Ok(TokenFilterFactory {
            name: self.name,
            create,
            normalize: None,
            mode,
            synonym_filter: None,
            rejects_synonyms: true,
            breaks_fvh: false,
            disables_graph: false,
            shingle: None,
            synonyms: None,
            refers: None,
            resources,
        })
    }

    /// ScriptedConditionTokenFilterFactory.getChainAwareTokenFilterFactory:
    /// its filters resolved and made chain-aware one after the other,
    /// after the filters before it; the factory it gives keeps the default
    /// analysis mode and resource names, and parses synonyms as itself.
    #[allow(clippy::too_many_arguments)]
    fn condition(
        self,
        script: &Arc<dyn TokenPredicate>,
        filters: &[String],
        char_filters: &[CharFilter],
        tokenizer: Result<&Tokenizer, &AnalysisError>,
        previous: &[TokenFilterFactory],
        context: BuildContext,
        resolve: &dyn Fn(&str) -> Result<Option<TokenFilterFactory>, AnalysisError>,
        path: &[String],
    ) -> Result<TokenFilterFactory, AnalysisError> {
        let path = enter(&self.name, path)?;
        let mut existing = previous.to_vec();
        let mut chain: Result<Vec<TokenFilter>, AnalysisError> = Ok(Vec::new());
        for filter in filters {
            let factory = resolve(filter)?.ok_or_else(|| {
                AnalysisError::iae(format!(
                    "ScriptedConditionTokenFilter [{}] refers to undefined token filter [{filter}]",
                    self.name
                ))
            })?;
            let factory = factory.chain_aware(char_filters, tokenizer, &existing, context, resolve, &path)?;
            if let Ok(filters) = &mut chain {
                match &factory.create {
                    Ok(f) => filters.extend(f.iter().cloned()),
                    Err(e) => chain = Err(e.clone()),
                }
            }
            existing.push(factory);
        }
        let script = script.clone();
        let create = chain.map(|filters| vec![TokenFilter::Extension(Extension(Arc::new(ConditionFilter { script, filters })))]);
        Ok(TokenFilterFactory { create, ..TokenFilterFactory::plain(&self.name, Vec::new(), false) })
    }

    /// getChainAwareTokenFilterFactory: a synonym factory builds its map
    /// with the analyzer of the chain before it, and becomes the filter of
    /// that map (none for a map without rules); a multiplexer resolves the
    /// filters it refers to (`resolve`: allFilters, which answers None for
    /// a name it does not know; `path`: the referring filters being
    /// expanded, ReferringFilterResolver's); any other factory is itself.
    fn chain_aware(
        self,
        char_filters: &[CharFilter],
        tokenizer: Result<&Tokenizer, &AnalysisError>,
        previous: &[TokenFilterFactory],
        context: BuildContext,
        resolve: &dyn Fn(&str) -> Result<Option<TokenFilterFactory>, AnalysisError>,
        path: &[String],
    ) -> Result<TokenFilterFactory, AnalysisError> {
        if let Some(refers) = self.refers.clone() {
            return match &*refers {
                Refers::Multiplexer(spec) => self.multiplexer(spec, char_filters, tokenizer, previous, context, resolve, path),
                Refers::Condition { script, filters } => {
                    self.condition(script, filters, char_filters, tokenizer, previous, context, resolve, path)
                }
            };
        }
        let Some(factory) = self.synonyms.clone() else { return Ok(self) };
        // buildSynonymAnalyzer: each earlier filter's getSynonymFilter
        if let Some(f) = previous.iter().find(|f| f.rejects_synonyms) {
            return Err(AnalysisError::iae(format!("Token filter [{}] cannot be used to parse synonyms", f.name)));
        }
        let chain = tokenizer.map_err(|e| e.reason().to_string()).and_then(|tokenizer| {
            let mut filters = Vec::new();
            for f in previous {
                match &f.synonym_filter {
                    Some(own) => filters.extend(own.iter().cloned()),
                    None => filters.extend(f.create.clone().map_err(|e| e.reason().to_string())?),
                }
            }
            Ok(Chain { char_filters: char_filters.to_vec(), tokenizer: tokenizer.clone(), filters })
        });
        let (rules, origin) = factory.rules(&self.name, self.mode, context)?;
        let mut parser = RuleAnalyzer { chain, builder: SynonymMapBuilder::new(true), lenient: factory.lenient };
        let parsed = if factory.wordnet {
            synonym::parse_wordnet(&rules, factory.expand, &mut parser)
        } else {
            synonym::parse_solr(&rules, factory.expand, &mut parser)
        };
        if let Err(e) = parsed {
            let cause = match e {
                RuleError::Invalid { line, cause } => AnalysisError::Wrapped {
                    kind: "parse_exception",
                    reason: format!("Invalid synonym rule at line {line}"),
                    cause: Some(Box::new(AnalysisError::IllegalArgument(cause))),
                },
                RuleError::IndexOutOfBounds(reason) => {
                    AnalysisError::Wrapped { kind: "string_index_out_of_bounds_exception", reason, cause: None }
                }
            };
            return Err(AnalysisError::Wrapped {
                kind: "illegal_argument_exception",
                reason: format!("failed to build synonyms from [{origin}]"),
                cause: Some(Box::new(cause)),
            });
        }
        let map = parser.builder.build();
        let filters = if map.is_empty() {
            Vec::new()
        } else if factory.graph {
            vec![TokenFilter::SynonymGraph { map: Arc::new(map) }]
        } else {
            vec![TokenFilter::Synonym { map: Arc::new(map) }]
        };
        Ok(TokenFilterFactory {
            name: self.name,
            create: Ok(filters),
            normalize: None,
            mode: self.mode,
            // a synonym filter does not run while a later one parses its
            // rules (IDENTITY_FILTER)
            synonym_filter: Some(Vec::new()),
            rejects_synonyms: false,
            breaks_fvh: false,
            disables_graph: false,
            shingle: None,
            synonyms: None,
            refers: None,
            resources: Vec::new(),
        })
    }
}

/// SynonymTokenFilterFactory.MAX_SYNONYM_SETS_PER_FILTER
const MAX_SYNONYM_SETS_PER_FILTER: usize = 100;

impl SynonymFactory {
    /// The synonyms sets a `synonyms_set` filter reads (the setting's
    /// list, a repeated name once: a LinkedHashSet), its resources.
    fn sets(&self) -> Option<Vec<String>> {
        if self.source != SynonymsSource::Index {
            return None;
        }
        let mut sets: Vec<String> = Vec::new();
        for s in get_as_list(&self.settings, "synonyms_set") {
            if !sets.contains(&s) {
                sets.push(s);
            }
        }
        Some(sets)
    }

    /// getRulesReader: the rules and their origin, as the build failure
    /// names it.
    fn rules(&self, name: &str, mode: AnalysisMode, context: BuildContext) -> Result<(String, String), AnalysisError> {
        match self.source {
            SynonymsSource::Inline => {
                // Analysis.getWordList: a `synonyms_path` comes first
                if has_value(&self.settings, "synonyms_path") {
                    return Err(AnalysisError::NotSupported("[synonyms_path] is not supported yet".into()));
                }
                // each rule a line (System.lineSeparator)
                let mut rules = String::new();
                for line in get_as_list(&self.settings, "synonyms") {
                    rules.push_str(&line);
                    rules.push('\n');
                }
                Ok((rules, format!("'{name}' analyzer settings")))
            }
            SynonymsSource::Index => {
                if mode != AnalysisMode::SearchTime {
                    return Err(AnalysisError::iae(
                        "Can't apply [synonyms_set]! Loading synonyms from index is supported only for search time synonyms!",
                    ));
                }
                let sets = self.sets().expect("a synonyms_set filter");
                if sets.is_empty() {
                    return Ok((String::new(), format!("empty synonyms_set {}", set_string(&sets))));
                }
                if sets.len() > MAX_SYNONYM_SETS_PER_FILTER {
                    return Err(AnalysisError::iae(format!(
                        "At most {MAX_SYNONYM_SETS_PER_FILTER} synonym sets may be specified in [synonyms_set]"
                    )));
                }
                match context {
                    // empty synonyms on index creation and metadata checks
                    BuildContext::CreateIndex => {
                        Ok((String::new(), format!("fake empty {} synonyms_set in .synonyms index", set_string(&sets))))
                    }
                    // Analysis.getReaderFromIndex: a lenient filter reads
                    // no rules from sets that fail to load
                    BuildContext::Reload(reader) => {
                        let rules = match reader.rules(&sets, self.lenient) {
                            Ok(rules) => rules,
                            Err(_) if self.lenient => Vec::new(),
                            Err(e) => return Err(e),
                        };
                        let mut text = String::new();
                        for rule in rules {
                            text.push_str(&rule);
                            text.push('\n');
                        }
                        Ok((text, format!("{} synonyms_sets in .synonyms index", set_string(&sets))))
                    }
                }
            }
            // Analysis.getReaderFromFile, named by the setting's value
            // (a file that does not decode fails the synonyms' build)
            SynonymsSource::LocalFile => {
                let path = get(&self.settings, "synonyms_path").map(|p| p.into_owned()).unwrap_or_default();
                match crate::environment::file_text("synonyms", &path)? {
                    Ok(text) => Ok((text, path)),
                    Err(malformed) => Err(AnalysisError::Wrapped {
                        kind: "illegal_argument_exception",
                        reason: format!("failed to build synonyms from [{path}]"),
                        cause: Some(Box::new(malformed.exception())),
                    }),
                }
            }
        }
    }
}

fn tokenizer_factory(kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenizerFactory, AnalysisError> {
    tokenizer_factory_in(kind, name, s, Limits::default())
}

/// NGramTokenizerFactory.MATCHERS: the token_chars classes CharMatcher
/// offers - letter, digit, whitespace, punctuation, symbol and each general
/// category constant of java.lang.Character lowercased - in the order of
/// their puts.
fn token_char_matchers() -> Vec<(String, Vec<CharClass>)> {
    // CharMatcher.Basic: PUNCTUATION and SYMBOL by Character.getType
    const PUNCTUATION: &[u8] = &[21, 22, 24, 23, 20, 29, 30];
    const SYMBOL: &[u8] = &[26, 25, 28, 27];
    let mut m: Vec<(String, Vec<CharClass>)> = vec![
        ("letter".into(), vec![CharClass::Letter]),
        ("digit".into(), vec![CharClass::Category(JAVA_DECIMAL_DIGIT_NUMBER)]),
        ("whitespace".into(), vec![CharClass::Whitespace]),
        ("punctuation".into(), PUNCTUATION.iter().map(|&t| CharClass::Category(t)).collect()),
        ("symbol".into(), SYMBOL.iter().map(|&t| CharClass::Category(t)).collect()),
    ];
    for &(field, value) in java_category_constants() {
        let key = field.to_lowercase();
        let entry = (key.clone(), vec![CharClass::Category(value)]);
        match m.iter().position(|(k, _)| *k == key) {
            Some(i) => m[i] = entry,
            None => m.push(entry),
        }
    }
    m
}

/// NGramTokenizerFactory.parseTokenChars: None without token_chars, else
/// the classes a char may match any of.
fn parse_token_chars(s: &ComponentSettings) -> Result<Option<Vec<CharClass>>, AnalysisError> {
    let classes = get_as_list(s, "token_chars");
    if classes.is_empty() {
        return Ok(None);
    }
    let matchers = token_char_matchers();
    let mut out: Vec<CharClass> = Vec::new();
    for class in classes {
        // toLowerCase(Locale.ROOT), then String.trim
        let class = class.to_lowercase();
        let class = class.trim_matches(|c: char| c <= ' ');
        let found = match matchers.iter().find(|(k, _)| k == class) {
            Some((_, m)) => m.clone(),
            None => {
                if class != "custom" {
                    // the matchers' keys and "custom" collected into a
                    // HashSet, in its iteration order
                    let mut map = JavaHashSet::new();
                    for (k, _) in &matchers {
                        map.insert(k);
                    }
                    let mut set = JavaHashSet::new();
                    for k in map.iter().chain(std::iter::once("custom")) {
                        set.insert(k);
                    }
                    let all: Vec<&str> = set.iter().collect();
                    return Err(AnalysisError::iae(format!(
                        "Unknown token type: '{class}', must be one of [{}]",
                        all.join(", ")
                    )));
                }
                let Some(custom) = get(s, "custom_token_chars") else {
                    return Err(AnalysisError::iae("Token type: 'custom' requires setting `custom_token_chars`"));
                };
                // customCharacters.chars(): the UTF-16 units
                let mut units: Vec<u16> = custom.encode_utf16().collect();
                units.sort_unstable();
                units.dedup();
                vec![CharClass::Units(units)]
            }
        };
        out.extend(found);
    }
    Ok(Some(out))
}

/// Strings.capitalize: the first char upper-cased.
fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => java_to_upper(first).to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// String.equalsIgnoreCase, char by char: equal, or equal upper-cased, or
/// equal upper- then lower-cased.
fn java_equals_ignore_case(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    a.len() == b.len()
        && a.iter().zip(&b).all(|(&x, &y)| {
            let (ux, uy) = (java_to_upper(x), java_to_upper(y));
            x == y || ux == uy || java_to_lower(ux) == java_to_lower(uy)
        })
}

/// new SnowballFilter(in, name): the stemmer of org.tartarus.snowball.ext,
/// or the IllegalArgumentException of a class that is not there.
fn snowball_filter(name: &str) -> Result<TokenFilter, AnalysisError> {
    match filters::snowball_class(name) {
        Some(class) => Ok(TokenFilter::Snowball(class.into())),
        None => {
            let class = if name == "German2" { "German" } else { name };
            Err(AnalysisError::Wrapped {
                kind: "illegal_argument_exception",
                reason: format!("Invalid stemmer class specified: {class}"),
                cause: Some(Box::new(AnalysisError::Wrapped {
                    kind: "class_not_found_exception",
                    reason: format!("org.tartarus.snowball.ext.{class}Stemmer"),
                    cause: None,
                })),
            })
        }
    }
}

/// StemmerTokenFilterFactory.create: the filter of a language (compared
/// ignoring case), any other name being a Snowball stemmer class.
fn stemmer_filter(language: &str) -> Result<TokenFilter, AnalysisError> {
    use core_analysis_lucene::stemmers::norwegian::{BOKMAAL, NYNORSK};
    use core_analysis_lucene::stemmers::Stemmer as S;
    const SNOWBALL: &[(&str, &str)] = &[
        ("armenian", "Armenian"), ("basque", "Basque"), ("catalan", "Catalan"), ("danish", "Danish"),
        ("dutch", "Dutch"), ("porter2", "English"), ("estonian", "Estonian"), ("finnish", "Finnish"),
        ("french", "French"), ("german", "German"), ("hungarian", "Hungarian"), ("irish", "Irish"),
        ("italian", "Italian"), ("lithuanian", "Lithuanian"), ("norwegian", "Norwegian"), ("portuguese", "Portuguese"),
        ("romanian", "Romanian"), ("russian", "Russian"), ("serbian", "Serbian"), ("spanish", "Spanish"),
        ("swedish", "Swedish"), ("turkish", "Turkish"),
    ];
    // Lucene's own stem filters, by the names that select them (compared
    // ignoring case; create() compares minimalNorwegian with equals, which
    // the capitalized language never is, so it falls through to Snowball)
    const LUCENE: &[(&[&str], S)] = &[
        (&["arabic"], S::Arabic),
        (&["bengali"], S::Bengali),
        (&["brazilian"], S::Brazilian),
        (&["bulgarian"], S::Bulgarian),
        (&["czech"], S::Czech),
        (&["light_english", "lightEnglish", "kstem"], S::KStem),
        (&["minimal_english", "minimalEnglish"], S::EnglishMinimal),
        (&["light_finish", "lightFinish", "light_finnish", "lightFinnish"], S::FinnishLight),
        (&["light_french", "lightFrench"], S::FrenchLight),
        (&["minimal_french", "minimalFrench"], S::FrenchMinimal),
        (&["galician"], S::Galician),
        (&["minimal_galician"], S::GalicianMinimal),
        (&["light_german", "lightGerman"], S::GermanLight),
        (&["minimal_german", "minimalGerman"], S::GermanMinimal),
        (&["greek"], S::Greek),
        (&["hindi"], S::Hindi),
        (&["light_hungarian", "lightHungarian"], S::HungarianLight),
        (&["indonesian"], S::Indonesian { stem_derivational: true }),
        (&["light_italian", "lightItalian"], S::ItalianLight),
        (&["latvian"], S::Latvian),
        (&["light_norwegian", "lightNorwegian"], S::NorwegianLight { flags: BOKMAAL }),
        (&["minimal_norwegian"], S::NorwegianMinimal { flags: BOKMAAL }),
        (&["light_nynorsk", "lightNynorsk"], S::NorwegianLight { flags: NYNORSK }),
        (&["minimal_nynorsk", "minimalNynorsk"], S::NorwegianMinimal { flags: NYNORSK }),
        (&["persian"], S::Persian),
        (&["light_portuguese", "lightPortuguese"], S::PortugueseLight),
        (&["minimal_portuguese", "minimalPortuguese"], S::PortugueseMinimal),
        (&["portuguese_rslp"], S::PortugueseRslp),
        (&["light_russian", "lightRussian"], S::RussianLight),
        (&["light_spanish", "lightSpanish"], S::SpanishLight),
        (&["spanish_plural"], S::SpanishPlural),
        (&["sorani"], S::Sorani),
        (&["light_swedish", "lightSwedish"], S::SwedishLight),
    ];
    let is = |name: &str| java_equals_ignore_case(name, language);
    // the order of create()'s checks: the first match wins
    if let Some((_, class)) = SNOWBALL.iter().find(|(l, _)| is(l)) {
        return Ok(TokenFilter::Snowball((*class).into()));
    }
    if is("english") || is("porter") {
        return Ok(TokenFilter::PorterStem);
    }
    if is("possessive_english") || is("possessiveEnglish") {
        return Ok(TokenFilter::EnglishPossessive);
    }
    // the removed stemmers: a critical deprecation warning, then a filter
    // that gives no tokens
    if is("dutch_kp") || is("dutchKp") || is("kp") {
        crate::header_warning::add_warning("The [dutch_kp] stemmer is deprecated and will be removed in a future version.");
        return Ok(TokenFilter::Extension(Extension(Arc::new(crate::analysis_filters::NoTokensFilter))));
    }
    if is("lovins") {
        crate::header_warning::add_warning("The [lovins] stemmer is deprecated and will be removed in a future version.");
        return Ok(TokenFilter::Extension(Extension(Arc::new(crate::analysis_filters::NoTokensFilter))));
    }
    if is("german2") {
        crate::header_warning::add_warning(
            "The 'german2' stemmer has been deprecated and folded into the 'german' Stemmer. Replace all usages of \
             'german2' with 'german'.",
        );
        return Ok(TokenFilter::Snowball("German".into()));
    }
    if let Some((_, stemmer)) = LUCENE.iter().find(|(names, _)| names.iter().any(|n| is(n))) {
        return Ok(TokenFilter::Stem(*stemmer));
    }
    snowball_filter(language)
}

/// tokenizer_factory in an index of these limits.
fn tokenizer_factory_in(kind: &str, name: &str, s: &ComponentSettings, limits: Limits) -> Result<TokenizerFactory, AnalysisError> {
    let max_ngram_diff = limits.max_ngram_diff;
    if let Some(plugin) = plugin_of(Component::Tokenizer, kind) {
        return (plugin.tokenizer)(kind, name, s);
    }
    if !PORTED_TOKENIZERS.contains(&kind) {
        return Err(not_supported(Component::Tokenizer, kind));
    }
    let max = DEFAULT_MAX_TOKEN_LENGTH as i32;
    let tokenizer = match kind {
        "standard" => Tokenizer::Standard { max_token_length: get_as_int(s, "max_token_length", max)?.into() },
        "keyword" => Tokenizer::Keyword { buffer_size: get_as_int(s, "buffer_size", 256)?.into() },
        "whitespace" => Tokenizer::Whitespace { max_token_length: get_as_int(s, "max_token_length", max)?.into() },
        "letter" => Tokenizer::Letter,
        // ClassicTokenizerFactory, UAX29URLEmailTokenizerFactory
        "classic" => Tokenizer::Classic { max_token_length: get_as_int(s, "max_token_length", max)?.into() },
        "uax_url_email" => Tokenizer::UaxUrlEmail { max_token_length: get_as_int(s, "max_token_length", max)?.into() },
        // PathHierarchyTokenizerFactory (under both names)
        "path_hierarchy" | "PathHierarchy" => {
            let buffer_size = get_as_int(s, "buffer_size", 1024)?;
            let delimiter = one_char(s, "delimiter", u16::from(b'/'))?;
            let replacement = one_char(s, "replacement", delimiter)?;
            let skip = get_as_int(s, "skip", 0)?;
            let reverse = get_as_boolean(s, "reverse", false)?;
            Tokenizer::PathHierarchy { buffer_size, delimiter, replacement, skip, reverse }
        }
        // PatternTokenizerFactory
        "pattern" => {
            let pattern = get(s, "pattern").map(|p| p.into_owned()).unwrap_or_else(|| "\\W+".into());
            let pattern = regex_compile(&pattern, get(s, "flags").as_deref())?;
            let group = get_as_int(s, "group", -1)?;
            Tokenizer::Pattern { pattern: JavaPattern(Arc::new(pattern)), group }
        }
        // SimplePatternTokenizerFactory, SimplePatternSplitTokenizerFactory:
        // the automaton is made when a tokenizer is created
        "simple_pattern" | "simple_pattern_split" => {
            let pattern = get(s, "pattern").map(|p| p.into_owned()).unwrap_or_default();
            let tokenizer = Dfa::new(&pattern).map_err(automaton_error).map(|dfa| {
                if kind == "simple_pattern" {
                    Tokenizer::SimplePattern(dfa)
                } else {
                    Tokenizer::SimplePatternSplit(dfa)
                }
            });
            return Ok(TokenizerFactory { name: name.into(), tokenizer });
        }
        "lowercase" => Tokenizer::Extension(TokenizerExtension(Arc::new(LowerCaseTokenizer))),
        "char_group" => Tokenizer::Extension(TokenizerExtension(Arc::new(char_group_tokenizer(s)?))),
        // CommonAnalysisPlugin: the camel-case names are refused for
        // indices created in 8.0 and later
        "nGram" => {
            return Err(AnalysisError::iae(
                "The [nGram] tokenizer name was deprecated in 7.6. Please use the tokenizer name to [ngram] for indices \
                 created in versions 8 or higher instead.",
            ))
        }
        "edgeNGram" => {
            return Err(AnalysisError::iae(
                "The [edgeNGram] tokenizer name was deprecated in 7.6. Please use the tokenizer name to [edge_nGram] for \
                 indices created in versions 8 or higher instead.",
            ))
        }
        // NGramTokenizerFactory: the grams' spread bounded by the index
        "ngram" => {
            let (min_gram, max_gram) = grams(s)?;
            let diff = max_gram.wrapping_sub(min_gram);
            if diff > max_ngram_diff {
                return Err(AnalysisError::iae(format!(
                    "The difference between max_gram and min_gram in NGram Tokenizer must be less than or equal to: \
                     [{max_ngram_diff}] but was [{diff}]. This limit can be set by changing the [index.max_ngram_diff] index \
                     level setting."
                )));
            }
            Tokenizer::NGram { min_gram, max_gram, edges_only: false, token_chars: parse_token_chars(s)? }
        }
        // EdgeNGramTokenizerFactory
        "edge_ngram" => {
            let (min_gram, max_gram) = grams(s)?;
            Tokenizer::NGram { min_gram, max_gram, edges_only: true, token_chars: parse_token_chars(s)? }
        }
        _ => unreachable!("every ported tokenizer type is handled"),
    };
    Ok(TokenizerFactory { name: name.into(), tokenizer: Ok(tokenizer) })
}

fn pre_configured_tokenizer(name: &str) -> Option<Result<TokenizerFactory, AnalysisError>> {
    if !PRE_CONFIGURED_TOKENIZERS.contains(&name) {
        return None;
    }
    let ngram = |edges_only| Tokenizer::NGram { min_gram: 1, max_gram: 2, edges_only, token_chars: None };
    Some(match name {
        "standard" | "keyword" | "whitespace" | "letter" | "lowercase" | "path_hierarchy" | "PathHierarchy" | "pattern"
        | "classic" | "uax_url_email" => {
            tokenizer_factory(name, name, &ComponentSettings::new())
        }
        // NGramTokenizer(); EdgeNGramTokenizer(DEFAULT_MIN_NGRAM_SIZE,
        // DEFAULT_MAX_NGRAM_SIZE) for indices created in 7.3 and later
        "ngram" => Ok(TokenizerFactory { name: name.into(), tokenizer: Ok(ngram(false)) }),
        "edge_ngram" => Ok(TokenizerFactory { name: name.into(), tokenizer: Ok(ngram(true)) }),
        "nGram" => Err(AnalysisError::iae(
            "The [nGram] tokenizer name was deprecated in 7.6. Please use the tokenizer name to [ngram] for indices \
             created in versions 8 or higher instead.",
        )),
        "edgeNGram" => Err(AnalysisError::iae(
            "The [edgeNGram] tokenizer name was deprecated in 7.6. Please use the tokenizer name to [edge_ngram] for \
             indices created in versions 8 or higher instead.",
        )),
        other => Err(not_supported(Component::Tokenizer, other)),
    })
}

/// The factory of a component that needs no definition: the pre-configured
/// one when there is one, else the registered type with no settings.
fn default_factory<T>(
    component: Component,
    name: &str,
    pre_configured: fn(&str) -> Option<Result<T, AnalysisError>>,
    from_type: fn(&str, &str, &ComponentSettings) -> Result<T, AnalysisError>,
) -> Option<Result<T, AnalysisError>> {
    if let Some(f) = pre_configured(name) {
        return Some(f);
    }
    exists_without_settings(component, name).then(|| from_type(name, name, &ComponentSettings::new()))
}

// ---------------------------------------------------------------------
// analyzers

/// An analyzer under its name (NamedAnalyzer), with what the field and the
/// index writer read from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedAnalyzer {
    pub name: String,
    pub analyzer: Analyzer,
    /// Analyzer.getPositionIncrementGap
    pub position_increment_gap: i32,
    /// Analyzer.getOffsetGap
    pub offset_gap: i32,
    /// the char filters Analyzer.normalize reads a value through
    /// (initReaderForNormalization)
    pub normalize_char_filters: Vec<CharFilter>,
    /// what Analyzer.normalize applies to a whole value
    pub normalize_filters: Vec<TokenFilter>,
    pub mode: AnalysisMode,
    /// the token filters' names and modes (checkAllowedInMode names the
    /// offending ones)
    pub filter_modes: Vec<(String, AnalysisMode)>,
    /// the components of a CustomAnalyzer (AnalyzerComponentsProvider),
    /// which the _analyze API's explain shows one by one
    pub components: Option<Arc<AnalyzerComponents>>,
    /// the external resources its filters read (the synonyms sets of
    /// `synonyms_set` filters), a ReloadableCustomAnalyzer's resources
    pub resources: Vec<String>,
}

/// AnalyzerComponents: a custom analyzer's tokenizer and token filters
/// under their names, and the CustomAnalyzer's own gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzerComponents {
    /// each char filter factory's name and the filter it creates
    pub char_filters: Vec<(String, CharFilter)>,
    pub tokenizer_name: String,
    pub tokenizer: Tokenizer,
    /// each factory's name and the filters it creates
    pub filters: Vec<(String, Vec<TokenFilter>)>,
    /// CustomAnalyzer.getPositionIncrementGap
    pub position_increment_gap: i32,
    /// CustomAnalyzer.getOffsetGap
    pub offset_gap: i32,
    /// a filter factory breaks the fvh highlighter
    /// (NamedAnalyzer.containsBrokenAnalysis)
    pub breaks_fvh: bool,
    /// a filter adds a DisableGraphAttribute to the stream
    pub disables_graph: bool,
    /// the first ShingleTokenFilterFactory among the filters
    /// (PhraseSuggestionBuilder.getShingleFilterFactory)
    pub shingle: Option<ShingleSizes>,
}

impl NamedAnalyzer {
    fn built_in(name: &str, analyzer: Analyzer, normalize_filters: Vec<TokenFilter>) -> NamedAnalyzer {
        NamedAnalyzer {
            name: name.into(),
            analyzer,
            position_increment_gap: DEFAULT_POSITION_INCREMENT_GAP,
            offset_gap: DEFAULT_OFFSET_GAP,
            normalize_char_filters: Vec::new(),
            normalize_filters,
            mode: AnalysisMode::All,
            filter_modes: Vec::new(),
            components: None,
            resources: Vec::new(),
        }
    }

    /// Its streams carry a DisableGraphAttribute (a filter added one):
    /// MatchQueryParser and the combined_fields query build no graph query.
    pub fn disables_graph(&self) -> bool {
        self.components.as_ref().is_some_and(|c| c.disables_graph)
    }

    /// CustomAnalyzerProvider: a custom analyzer for search time only is a
    /// ReloadableCustomAnalyzer.
    pub fn reloadable(&self) -> bool {
        self.mode == AnalysisMode::SearchTime && self.components.is_some()
    }

    /// ReloadableCustomAnalyzer.usesResource: every one for no resource,
    /// else whether its filters read it.
    pub fn uses_resource(&self, resource: Option<&str>) -> bool {
        match resource {
            None => true,
            Some(r) => self.resources.iter().any(|x| x == r),
        }
    }

    pub fn analyze(&self, text: &str) -> Analyzed {
        self.analyzer.analyze(text)
    }

    /// Analyzer.normalize: the value through the normalizing char filters,
    /// then the normalizing token filters over it as one token.
    pub fn normalize(&self, text: &str) -> String {
        let filtered = core_analysis_lucene::char_filter::Filtered::new(&self.normalize_char_filters, text);
        let text = filtered.text.as_str();
        let len = text.encode_utf16().count();
        let one = Analyzed {
            tokens: vec![core_analysis_lucene::Token {
                term: text.to_string(),
                start_offset: 0,
                end_offset: len,
                position_increment: 1,
                position_length: 1,
                token_type: core_analysis_lucene::TokenType::Word,
                keyword: false,
                payload: None,
                morph: None,
            }],
            final_offset: len,
            final_position_increment: 0,
            exhausted: None,
        };
        let out = self.normalize_filters.iter().fold(one, |s, f| f.apply(s));
        out.tokens.into_iter().next().map(|t| t.term).unwrap_or_default()
    }

    /// KeywordFieldMapper.normalizeValue: the one token this analyzer (a
    /// normalizer) makes of a value; Err with the number of tokens it made
    /// instead (none or more than one).
    pub fn normalize_value(&self, value: &str) -> Result<String, usize> {
        let mut tokens = self.analyze(value).tokens.into_iter();
        match (tokens.next(), tokens.next()) {
            (Some(t), None) => Ok(t.term),
            (None, _) => Err(0),
            (Some(_), Some(_)) => Err(2),
        }
    }

    /// NamedAnalyzer.checkAllowedInMode
    pub fn check_allowed_in_mode(&self, mode: AnalysisMode) -> Result<(), AnalysisError> {
        if self.mode == AnalysisMode::All || self.mode == mode {
            return Ok(());
        }
        let offending: Vec<&str> = self
            .filter_modes
            .iter()
            .filter(|(_, m)| *m != AnalysisMode::All && *m != mode)
            .map(|(n, _)| n.as_str())
            .collect();
        Err(AnalysisError::Mapper(format!(
            "analyzer [{}] contains filters [{}] that are not allowed to run in {} mode.",
            self.name,
            offending.join(", "),
            mode.readable_name()
        )))
    }
}

/// The pre-built analyzer of a name every index has, or None for a name
/// that has none. An unported one is an error.
fn pre_built_analyzer(name: &str) -> Option<Result<NamedAnalyzer, AnalysisError>> {
    if !exists_without_settings(Component::Analyzer, name) {
        return None;
    }
    Some(analyzer_of_type(name, name, &ComponentSettings::new()))
}

/// The analyzer of a type other than `custom`, with its settings.
fn analyzer_of_type(kind: &str, name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    if let Some(plugin) = plugin_of(Component::Analyzer, kind) {
        return (plugin.analyzer)(kind, name, s);
    }
    if !PORTED_ANALYZERS.contains(&kind) {
        return Err(not_supported(Component::Analyzer, kind));
    }
    let lower = vec![TokenFilter::LowerCase];
    Ok(match kind {
        // StandardAnalyzerProvider: no stop words by default
        "standard" | "default" => {
            let stop_words = parse_stop_words(s, &[], get_as_boolean(s, "stopwords_case", false)?)?;
            let max_token_length = get_as_int(s, "max_token_length", DEFAULT_MAX_TOKEN_LENGTH as i32)?;
            if stop_words.is_empty() && max_token_length == DEFAULT_MAX_TOKEN_LENGTH as i32 {
                NamedAnalyzer::built_in(name, Analyzer::Standard, lower)
            } else {
                let tokenizer = Tokenizer::Standard { max_token_length: max_token_length.into() };
                tokenizer.validate().map_err(AnalysisError::IllegalArgument)?;
                let chain = Chain {
                    char_filters: Vec::new(),
                    tokenizer,
                    filters: vec![TokenFilter::LowerCase, TokenFilter::Stop { stop_words: Arc::new(stop_words) }],
                };
                NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), lower)
            }
        }
        // StopAnalyzerProvider: English stop words by default
        "stop" => {
            let stop_words = parse_stop_words(s, ENGLISH_STOP_WORDS, get_as_boolean(s, "stopwords_case", false)?)?;
            let chain = Chain {
                char_filters: Vec::new(),
                tokenizer: Tokenizer::Letter,
                filters: vec![TokenFilter::LowerCase, TokenFilter::Stop { stop_words: Arc::new(stop_words) }],
            };
            NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), lower)
        }
        // EnglishAnalyzerProvider: EnglishAnalyzer(stop words, stem
        // exclusions)
        "english" => {
            let stop_words = parse_stop_words(s, ENGLISH_STOP_WORDS, get_as_boolean(s, "stopwords_case", false)?)?;
            let exclusions = parse_stem_exclusion(s);
            let mut filters = vec![
                TokenFilter::EnglishPossessive,
                TokenFilter::LowerCase,
                TokenFilter::Stop { stop_words: Arc::new(stop_words) },
            ];
            if !exclusions.is_empty() {
                filters.push(TokenFilter::KeywordMarker { keywords: Arc::new(exclusions) });
            }
            filters.push(TokenFilter::PorterStem);
            let chain = Chain::new(Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 }, filters);
            NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), lower)
        }
        // ChineseAnalyzerProvider: StandardAnalyzer(ENGLISH_STOP_WORDS_SET),
        // whatever the settings say
        "chinese" => {
            let stop_words = CharArraySet::new(ENGLISH_STOP_WORDS.iter().copied(), false);
            let chain = Chain::new(
                Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 },
                vec![TokenFilter::LowerCase, TokenFilter::Stop { stop_words: Arc::new(stop_words) }],
            );
            NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), lower)
        }
        // CjkAnalyzerProvider: CJKAnalyzer(parseStopWords(default set))
        "cjk" => {
            let default = stopwords::default_set("cjk").expect("the CJK stop words");
            let stop_words = parse_stop_words(s, default, get_as_boolean(s, "stopwords_case", false)?)?;
            let all = cjk::HAN | cjk::HIRAGANA | cjk::KATAKANA | cjk::HANGUL;
            let chain = Chain::new(
                Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 },
                vec![
                    TokenFilter::CjkWidth,
                    TokenFilter::LowerCase,
                    TokenFilter::CjkBigram { flags: all, output_unigrams: false },
                    TokenFilter::Stop { stop_words: Arc::new(stop_words) },
                ],
            );
            NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), vec![TokenFilter::CjkWidth, TokenFilter::LowerCase])
        }
        "snowball" => snowball_analyzer(name, s)?,
        "fingerprint" => fingerprint_analyzer(name, s)?,
        "pattern" => pattern_analyzer(name, s)?,
        "arabic" | "bengali" | "brazilian" | "bulgarian" | "czech" | "french" | "galician" | "german" | "greek"
        | "hindi" | "indonesian" | "italian" | "latvian" | "persian" | "portuguese" | "sorani" | "spanish" => {
            lucene_stem_analyzer(kind, name, s)?
        }
        "armenian" | "basque" | "catalan" | "danish" | "dutch" | "estonian" | "finnish" | "hungarian" | "irish"
        | "lithuanian" | "norwegian" | "romanian" | "russian" | "serbian" | "swedish" | "turkish" => {
            language_analyzer(kind, name, s)?
        }
        "keyword" => NamedAnalyzer::built_in(name, Analyzer::Keyword, Vec::new()),
        "whitespace" => NamedAnalyzer::built_in(name, Analyzer::Whitespace, Vec::new()),
        "simple" => NamedAnalyzer::built_in(name, Analyzer::Simple, lower),
        _ => unreachable!("every ported analyzer type is handled"),
    })
}

/// StemmerOverrideTokenFilterFactory.parseRules with "=>": a rule is keys
/// (split on commas) and one stem, each trimmed (String.trim); a malformed
/// rule is a RuntimeException.
fn stemmer_override_rules(rules: &[String]) -> Result<StemmerOverrideMap, AnalysisError> {
    let trim = |t: &str| t.trim_matches(|c: char| c <= ' ').to_string();
    let invalid = |rule: &str| AnalysisError::Wrapped {
        kind: "runtime_exception",
        reason: format!("Invalid Keyword override Rule:{rule}"),
        cause: None,
    };
    let mut map = StemmerOverrideMap::new(false);
    for rule in rules {
        let sides: Vec<&str> = rule.split("=>").collect();
        if sides.len() != 2 {
            return Err(invalid(rule));
        }
        let stem = trim(sides[1]);
        if stem.is_empty() || stem.contains(',') {
            return Err(invalid(rule));
        }
        for key in sides[0].split(',') {
            let key = trim(key);
            if key.is_empty() {
                return Err(invalid(rule));
            }
            map.add(&key, &stem);
        }
    }
    Ok(map)
}

/// FingerprintAnalyzerProvider.parseSeparator: one UTF-16 unit, a space
/// by default.
fn parse_separator(s: &ComponentSettings) -> Result<u16, AnalysisError> {
    match get(s, "separator") {
        None => Ok(u16::from(b' ')),
        Some(sep) => {
            let units: Vec<u16> = sep.encode_utf16().collect();
            if units.len() != 1 {
                return Err(AnalysisError::iae(format!(
                    "Setting [separator] must be a single, non-null character. [{sep}] was provided."
                )));
            }
            Ok(units[0])
        }
    }
}

/// FingerprintAnalyzerProvider: FingerprintAnalyzer(stop words (none by
/// default), separator, max_output_size), which has no normalize.
fn fingerprint_analyzer(name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    let separator = parse_separator(s)?;
    let max_output_size = get_as_int(s, "max_output_size", 255)?;
    let stop_words = parse_stop_words(s, &[], get_as_boolean(s, "stopwords_case", false)?)?;
    let filters = vec![
        TokenFilter::LowerCase,
        TokenFilter::AsciiFolding { preserve_original: false },
        TokenFilter::Stop { stop_words: Arc::new(stop_words) },
        TokenFilter::Fingerprint { max_output_size, separator },
    ];
    let chain = Chain::new(Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 }, filters);
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), Vec::new()))
}

/// PatternAnalyzerProvider: PatternAnalyzer(pattern (\W+ by default) with
/// its flags, lowercase (true by default), stop words (none by default)):
/// PatternTokenizer(pattern, -1), the lower casing, the stop words.
fn pattern_analyzer(name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    let lowercase = get_as_boolean(s, "lowercase", true)?;
    let stop_words = parse_stop_words(s, &[], get_as_boolean(s, "stopwords_case", false)?)?;
    let pattern = get(s, "pattern").map(|p| p.into_owned()).unwrap_or_else(|| "\\W+".into());
    let pattern = regex_compile(&pattern, get(s, "flags").as_deref())?;
    let mut filters = Vec::new();
    if lowercase {
        filters.push(TokenFilter::LowerCase);
    }
    filters.push(TokenFilter::Stop { stop_words: Arc::new(stop_words) });
    let tokenizer = Tokenizer::Pattern { pattern: JavaPattern(Arc::new(pattern)), group: -1 };
    let chain = Chain::new(tokenizer, filters);
    let normalize = if lowercase { vec![TokenFilter::LowerCase] } else { Vec::new() };
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), normalize))
}

/// SnowballAnalyzerProvider: SnowballAnalyzer(language, stop words) of the
/// `language` (or `name`) setting, English by default; the default stop
/// words are those of the English, Dutch, German and French analyzers.
fn snowball_analyzer(name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    let language = get(s, "language").or_else(|| get(s, "name")).map_or("English".to_string(), |l| l.into_owned());
    let default: &[&str] = match language.as_str() {
        "English" => ENGLISH_STOP_WORDS,
        "Dutch" => stopwords::default_set("dutch").expect("the dutch stop words"),
        "German" | "German2" => stopwords::default_set("german").expect("the german stop words"),
        "French" => stopwords::default_set("french").expect("the french stop words"),
        _ => &[],
    };
    let stop_words = parse_stop_words(s, default, get_as_boolean(s, "stopwords_case", false)?)?;
    // SnowballFilter(input, name): no stemmer class of the name fails when
    // the analyzer's components are built
    let snowball = snowball_filter(&language)?;
    let mut filters = Vec::new();
    if language == "English" || language == "Porter" || language == "Lovins" {
        filters.push(TokenFilter::EnglishPossessive);
    }
    filters.push(if language == "Turkish" { TokenFilter::TurkishLowerCase } else { TokenFilter::LowerCase });
    filters.push(TokenFilter::Stop { stop_words: Arc::new(stop_words) });
    filters.push(snowball);
    let chain = Chain::new(Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 }, filters);
    // SnowballAnalyzer has no normalize: Analyzer's leaves terms as they are
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), Vec::new()))
}

/// The <Language>AnalyzerProvider of a language analyzer whose Lucene
/// analyzer stems with Snowball: <Language>Analyzer(stop words, stem
/// exclusions) - StandardTokenizer, the language's lower casing, its stop
/// words (the language's own by default), the stem exclusions marked
/// keywords, its Snowball stemmer.
fn language_analyzer(language: &str, name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    use core_analysis_lucene::language::{
        StemmerOverrideMap, CATALAN_ARTICLES, DUTCH_STEM_DICT, IRISH_ARTICLES, IRISH_HYPHENATIONS,
    };
    let default = stopwords::default_set(language).expect("a language analyzer's stop words");
    let stop_words = parse_stop_words(s, default, get_as_boolean(s, "stopwords_case", false)?)?;
    let exclusions = parse_stem_exclusion(s);
    let set = |words: &[&str]| Arc::new(CharArraySet::new(words.iter().copied(), true));
    let class = capitalize(language);
    let mut filters = Vec::new();
    let normalize = match language {
        "catalan" => {
            filters.extend([TokenFilter::Elision { articles: set(CATALAN_ARTICLES) }, TokenFilter::LowerCase]);
            vec![TokenFilter::Elision { articles: set(CATALAN_ARTICLES) }, TokenFilter::LowerCase]
        }
        "irish" => {
            filters.extend([
                TokenFilter::Stop { stop_words: set(IRISH_HYPHENATIONS) },
                TokenFilter::Elision { articles: set(IRISH_ARTICLES) },
                TokenFilter::IrishLowerCase,
            ]);
            vec![TokenFilter::Elision { articles: set(IRISH_ARTICLES) }, TokenFilter::IrishLowerCase]
        }
        "turkish" => {
            filters.extend([TokenFilter::Apostrophe, TokenFilter::TurkishLowerCase]);
            vec![TokenFilter::TurkishLowerCase]
        }
        "romanian" => {
            filters.push(TokenFilter::LowerCase);
            vec![TokenFilter::LowerCase, TokenFilter::RomanianNormalization]
        }
        _ => {
            filters.push(TokenFilter::LowerCase);
            vec![TokenFilter::LowerCase]
        }
    };
    filters.push(TokenFilter::Stop { stop_words: Arc::new(stop_words) });
    // RomanianAnalyzer normalizes after the stop words (the index versions
    // before Lucene 10, which did not, are not created here)
    if language == "romanian" {
        filters.push(TokenFilter::RomanianNormalization);
    }
    if !exclusions.is_empty() {
        filters.push(TokenFilter::KeywordMarker { keywords: Arc::new(exclusions) });
    }
    if language == "dutch" {
        // DutchAnalyzer.DEFAULT_STEM_DICT, built case-sensitive
        let mut map = StemmerOverrideMap::new(false);
        for (word, stem) in DUTCH_STEM_DICT {
            map.add(word, stem);
        }
        filters.push(TokenFilter::StemmerOverride(Arc::new(map)));
    }
    filters.push(TokenFilter::Snowball(class.into()));
    if language == "serbian" {
        filters.push(TokenFilter::SerbianNormalization);
    }
    let chain = Chain::new(Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 }, filters);
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), normalize))
}

/// The <Language>AnalyzerProvider of a language analyzer whose Lucene
/// analyzer stems with one of Lucene's own stemmers: <Language>Analyzer(stop
/// words, stem exclusions) (the greek and persian providers take no stem
/// exclusions), each with its Lucene analyzer's chain and normalize.
fn lucene_stem_analyzer(language: &str, name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    use core_analysis_lucene::filters::FRENCH_ARTICLES;
    use core_analysis_lucene::language::ITALIAN_ARTICLES;
    use TokenFilter as F;
    let default = stopwords::default_set(language).expect("a language analyzer's stop words");
    let stop_words = parse_stop_words(s, default, get_as_boolean(s, "stopwords_case", false)?)?;
    let stop = F::Stop { stop_words: Arc::new(stop_words) };
    let exclusions = if language == "greek" || language == "persian" { None } else { Some(parse_stem_exclusion(s)) };
    // SetKeywordMarkerFilter, where the analyzer adds it: only for some
    // exclusions (GermanAnalyzer adds it always)
    let marker = |always: bool| -> Vec<TokenFilter> {
        match &exclusions {
            Some(e) if always || !e.is_empty() => vec![F::KeywordMarker { keywords: Arc::new(e.clone()) }],
            _ => Vec::new(),
        }
    };
    let elision = |articles: &[&str]| F::Elision { articles: Arc::new(CharArraySet::new(articles.iter().copied(), true)) };
    let (filters, normalize): (Vec<TokenFilter>, Vec<TokenFilter>) = match language {
        "arabic" => (
            [vec![F::LowerCase, F::DecimalDigit, stop, F::ArabicNormalization], marker(false), vec![F::Stem(Stemmer::Arabic)]]
                .concat(),
            vec![F::LowerCase, F::DecimalDigit, F::ArabicNormalization],
        ),
        "bengali" => (
            [
                vec![F::LowerCase, F::DecimalDigit],
                marker(false),
                vec![F::IndicNormalization, F::BengaliNormalization, stop, F::Stem(Stemmer::Bengali)],
            ]
            .concat(),
            vec![F::LowerCase, F::DecimalDigit, F::IndicNormalization, F::BengaliNormalization],
        ),
        "hindi" => (
            [
                vec![F::LowerCase, F::DecimalDigit],
                marker(false),
                vec![F::IndicNormalization, F::HindiNormalization, stop, F::Stem(Stemmer::Hindi)],
            ]
            .concat(),
            vec![F::LowerCase, F::DecimalDigit, F::IndicNormalization, F::HindiNormalization],
        ),
        "french" => (
            [vec![elision(FRENCH_ARTICLES), F::LowerCase, stop], marker(false), vec![F::Stem(Stemmer::FrenchLight)]].concat(),
            vec![elision(FRENCH_ARTICLES), F::LowerCase],
        ),
        "italian" => (
            [vec![elision(ITALIAN_ARTICLES), F::LowerCase, stop], marker(false), vec![F::Stem(Stemmer::ItalianLight)]]
                .concat(),
            vec![elision(ITALIAN_ARTICLES), F::LowerCase],
        ),
        "german" => (
            [vec![F::LowerCase, stop], marker(true), vec![F::GermanNormalization, F::Stem(Stemmer::GermanLight)]].concat(),
            vec![F::LowerCase, F::GermanNormalization],
        ),
        "greek" => (vec![F::GreekLowerCase, stop, F::Stem(Stemmer::Greek)], vec![F::GreekLowerCase]),
        "persian" => (
            vec![F::LowerCase, F::DecimalDigit, F::ArabicNormalization, F::PersianNormalization, stop, F::Stem(Stemmer::Persian)],
            vec![F::LowerCase, F::DecimalDigit, F::ArabicNormalization, F::PersianNormalization],
        ),
        "sorani" => (
            [vec![F::SoraniNormalization, F::LowerCase, F::DecimalDigit, stop], marker(false), vec![F::Stem(Stemmer::Sorani)]]
                .concat(),
            vec![F::SoraniNormalization, F::LowerCase, F::DecimalDigit],
        ),
        _ => {
            let stemmer = match language {
                "brazilian" => Stemmer::Brazilian,
                "bulgarian" => Stemmer::Bulgarian,
                "czech" => Stemmer::Czech,
                "galician" => Stemmer::Galician,
                "indonesian" => Stemmer::Indonesian { stem_derivational: true },
                "latvian" => Stemmer::Latvian,
                "portuguese" => Stemmer::PortugueseLight,
                "spanish" => Stemmer::SpanishLight,
                _ => unreachable!("a language analyzer on Lucene's stemmers"),
            };
            ([vec![F::LowerCase, stop], marker(false), vec![F::Stem(stemmer)]].concat(), vec![F::LowerCase])
        }
    };
    // PersianAnalyzer.initReader: PersianCharFilter (Analyzer.normalize
    // reads through initReaderForNormalization, which has no char filter)
    let char_filters = if language == "persian" { vec![CharFilter::Persian] } else { Vec::new() };
    let tokenizer = Tokenizer::Standard { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 };
    let chain = Chain { char_filters, tokenizer, filters };
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), normalize))
}

/// The components an index's settings define, by name.
struct Factories {
    char_filters: BTreeMap<String, CharFilterFactory>,
    tokenizers: BTreeMap<String, TokenizerFactory>,
    filters: BTreeMap<String, TokenFilterFactory>,
}

impl Factories {
    fn tokenizer(&self, name: &str) -> Option<Result<TokenizerFactory, AnalysisError>> {
        match self.tokenizers.get(name) {
            Some(f) => Some(Ok(f.clone())),
            None => default_factory(Component::Tokenizer, name, pre_configured_tokenizer, tokenizer_factory),
        }
    }

    fn filter(&self, name: &str) -> Option<Result<TokenFilterFactory, AnalysisError>> {
        match self.filters.get(name) {
            Some(f) => Some(Ok(f.clone())),
            None => default_factory(Component::Filter, name, pre_configured_filter, filter_factory),
        }
    }

    fn char_filter(&self, name: &str) -> Option<Result<CharFilterFactory, AnalysisError>> {
        match self.char_filters.get(name) {
            Some(f) => Some(Ok(f.clone())),
            None => default_factory(Component::CharFilter, name, pre_configured_char_filter, char_filter_factory),
        }
    }
}

/// The char filters a custom analyzer's normalize() reads a value through:
/// the NormalizingCharFilterFactory ones (the others normalize to the
/// value itself).
fn normalizing_char_filters(factories: &[CharFilterFactory]) -> Vec<CharFilter> {
    factories.iter().filter(|f| f.normalizing).map(|f| f.filter.clone()).collect()
}

/// buildMapping's lookup of a defined component's type
/// (getAnalysisProvider).
fn component_type(component: Component, name: &str, s: &ComponentSettings) -> Result<String, AnalysisError> {
    let Some(kind) = get(s, "type") else {
        return Err(AnalysisError::iae(format!("{component} [{name}] must specify either an analyzer type, or a tokenizer")));
    };
    let known = match component {
        Component::Filter | Component::Tokenizer | Component::CharFilter => {
            registered_type(component, &kind).is_some()
        }
        Component::Analyzer => ANALYZER_TYPES.contains(&kind.as_ref()) || plugin_of(component, &kind).is_some(),
        Component::Normalizer => kind == "lowercase",
    };
    if !known {
        return Err(AnalysisError::iae(format!("Unknown {component} type [{kind}] for [{name}]")));
    }
    Ok(kind.into_owned())
}

/// The analysis chain components of a custom analyzer or normalizer
/// (AnalyzerComponents.createComponents, CustomNormalizerProvider.build).
fn custom_chain(
    factories: &Factories,
    name: &str,
    s: &ComponentSettings,
    normalizer: bool,
    context: BuildContext,
) -> Result<NamedAnalyzer, AnalysisError> {
    let label = if normalizer { "Custom normalizer" } else { "Custom Analyzer" };
    let (tokenizer_name, tokenizer) = if normalizer {
        if s.contains_key("tokenizer") {
            return Err(AnalysisError::iae(format!("Custom normalizer [{name}] cannot configure a tokenizer")));
        }
        // TokenizerFactory.newFactory("keyword", KeywordTokenizer::new)
        ("keyword".to_string(), Tokenizer::Keyword { buffer_size: 256 })
    } else {
        let Some(tokenizer_name) = get(s, "tokenizer") else {
            return Err(AnalysisError::iae(format!("Custom Analyzer [{name}] must be configured with a tokenizer")));
        };
        match factories.tokenizer(&tokenizer_name) {
            Some(f) => {
                let f = f?;
                (f.name.clone(), f.create()?)
            }
            None => {
                return Err(AnalysisError::iae(format!(
                    "Custom Analyzer [{name}] failed to find tokenizer under name [{tokenizer_name}]"
                )))
            }
        }
    };
    let mut char_filters: Vec<CharFilterFactory> = Vec::new();
    for char_filter in get_as_list(s, "char_filter") {
        let factory = match factories.char_filter(&char_filter) {
            Some(f) => f?,
            None => {
                return Err(AnalysisError::iae(format!(
                    "{label} [{name}] failed to find char_filter under name [{char_filter}]"
                )))
            }
        };
        if normalizer && !factory.normalizing {
            return Err(AnalysisError::iae(format!("Custom normalizer [{name}] may not use char filter [{char_filter}]")));
        }
        char_filters.push(factory);
    }
    let chain_char_filters: Vec<CharFilter> = char_filters.iter().map(|f| f.filter.clone()).collect();
    let mut filters = Vec::new();
    let mut named_filters = Vec::new();
    let mut normalize_filters = Vec::new();
    let mut mode = AnalysisMode::All;
    let mut filter_modes = Vec::new();
    let mut previous: Vec<TokenFilterFactory> = Vec::new();
    let mut resources: Vec<String> = Vec::new();
    for filter_name in get_as_list(s, "filter") {
        let Some(factory) = factories.filter(&filter_name) else {
            // CustomNormalizerProvider says "Custom Analyzer" here too
            return Err(AnalysisError::iae(format!(
                "Custom Analyzer [{name}] failed to find filter under name [{filter_name}]"
            )));
        };
        let factory = factory?;
        if normalizer && !factory.is_normalizing() {
            return Err(AnalysisError::iae(format!("Custom normalizer [{name}] may not use filter [{filter_name}]")));
        }
        for set in factory.synonyms.as_ref().and_then(|f| f.sets()).unwrap_or_default() {
            if !resources.contains(&set) {
                resources.push(set);
            }
        }
        let resolve = |n: &str| factories.filter(n).transpose();
        let factory = factory.chain_aware(&chain_char_filters, Ok(&tokenizer), &previous, context, &resolve, &[])?;
        for set in &factory.resources {
            if !resources.contains(set) {
                resources.push(set.clone());
            }
        }
        previous.push(factory.clone());
        mode = mode.merge(factory.mode)?;
        filter_modes.push((factory.name.clone(), factory.mode));
        normalize_filters.extend(factory.normalize.clone().unwrap_or_default());
        let created = factory.create()?;
        named_filters.push((factory.name.clone(), created.clone()));
        filters.extend(created);
    }
    let (position_increment_gap, offset_gap) = if normalizer {
        (0, DEFAULT_OFFSET_GAP)
    } else {
        let gap = get_as_int(s, "position_increment_gap", DEFAULT_POSITION_INCREMENT_GAP)?;
        // CustomAnalyzer.getOffsetGap: a negative gap is Analyzer's
        let offset_gap = get_as_int(s, "offset_gap", -1)?;
        (gap, if offset_gap < 0 { DEFAULT_OFFSET_GAP } else { offset_gap })
    };
    let components = AnalyzerComponents {
        char_filters: char_filters.iter().map(|f| (f.name.clone(), f.filter.clone())).collect(),
        tokenizer_name,
        tokenizer: tokenizer.clone(),
        filters: named_filters,
        position_increment_gap,
        offset_gap,
        breaks_fvh: previous.iter().any(|f| f.breaks_fvh),
        disables_graph: previous.iter().any(|f| f.disables_graph),
        shingle: previous.iter().find_map(|f| f.shingle),
    };
    Ok(NamedAnalyzer {
        name: name.to_string(),
        normalize_char_filters: normalizing_char_filters(&char_filters),
        analyzer: Analyzer::Chain(Arc::new(Chain { char_filters: chain_char_filters, tokenizer, filters })),
        position_increment_gap,
        offset_gap,
        normalize_filters,
        mode,
        filter_modes,
        components: Some(Arc::new(components)),
        resources,
    })
}

// ---------------------------------------------------------------------
// the _analyze API's components

/// A component the _analyze API names, or defines inline
/// (NameOrDefinition).
#[derive(Debug, Clone, PartialEq)]
pub enum NameOrDefinition {
    Name(String),
    /// Settings.Builder.loadFromMap of the definition
    Definition(ComponentSettings),
}

/// Settings.Builder.loadFromMap: nested objects flattened under dotted
/// keys, arrays as lists of their items' text, other values as their text
/// (a null is no value).
pub fn definition_settings(map: &serde_json::Map<String, serde_json::Value>) -> ComponentSettings {
    use serde_json::Value;
    fn text(v: &Value) -> Option<String> {
        match v {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }
    fn put(prefix: &str, map: &serde_json::Map<String, Value>, out: &mut ComponentSettings) {
        for (k, v) in map {
            let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match v {
                Value::Object(inner) => put(&key, inner, out),
                Value::Array(items) => {
                    out.insert(key, SettingValue::List(items.iter().filter_map(text).collect()));
                }
                other => {
                    if let Some(t) = text(other) {
                        out.insert(key, SettingValue::Str(t));
                    }
                }
            }
        }
    }
    let mut out = ComponentSettings::new();
    put("", map, &mut out);
    out
}

/// Settings.toString: the flat settings as JSON.
fn settings_json(s: &ComponentSettings) -> String {
    let map: serde_json::Map<String, serde_json::Value> = s
        .iter()
        .map(|(k, v)| {
            let v = match v {
                SettingValue::Str(t) => serde_json::Value::String(t.clone()),
                SettingValue::List(l) => serde_json::Value::Array(l.iter().cloned().map(serde_json::Value::String).collect()),
            };
            (k.clone(), v)
        })
        .collect();
    serde_json::Value::Object(map).to_string()
}

/// AnalysisRegistry.getComponentFactory: an inline definition builds its
/// type (a registered one, else a pre-configured component of that name)
/// as `__anonymous__<type>`; a name is looked up in the index (its
/// definitions, then the registered types with no settings, then the
/// pre-configured components) or, without an index, among the
/// pre-configured components, then the registered types.
fn analyze_component<T>(
    index: Option<&IndexAnalyzers>,
    nod: &NameOrDefinition,
    component: Component,
    pre_configured: fn(&str) -> Option<Result<T, AnalysisError>>,
    from_type: fn(&str, &str, &ComponentSettings, Limits) -> Result<T, AnalysisError>,
) -> Result<T, AnalysisError> {
    // the index's IndexSettings (its limits), else the defaults
    let limits = index.map(|ix| ix.limits).unwrap_or_default();
    let from_type = |kind: &str, name: &str, s: &ComponentSettings| from_type(kind, name, s, limits);
    let prefix = match component {
        Component::Tokenizer => INDEX_ANALYSIS_TOKENIZER,
        Component::Filter => INDEX_ANALYSIS_FILTER,
        Component::CharFilter => INDEX_ANALYSIS_CHAR_FILTER,
        Component::Analyzer | Component::Normalizer => unreachable!("not a chain component"),
    };
    match nod {
        NameOrDefinition::Definition(s) => {
            let Some(kind) = get(s, "type") else {
                return Err(AnalysisError::iae(format!(
                    "Missing [type] setting for anonymous {component}: {}",
                    settings_json(s)
                )));
            };
            if registered_type(component, &kind).is_some() {
                return from_type(&kind, &format!("__anonymous__{kind}"), s);
            }
            match pre_configured(&kind) {
                Some(f) => f,
                None => Err(AnalysisError::iae(format!("failed to find global {component} under [{kind}]"))),
            }
        }
        NameOrDefinition::Name(name) => match index {
            None => {
                if let Some(f) = pre_configured(name) {
                    return f;
                }
                match registered_type(component, name) {
                    Some(false) => from_type(name, name, &ComponentSettings::new()),
                    // AnalysisProvider.get(Environment, String)
                    Some(true) => Err(AnalysisError::iae("Analysis settings required - can't instantiate analysis factory")),
                    None => Err(AnalysisError::iae(format!("failed to find global {component} under [{name}]"))),
                }
            }
            Some(ix) => {
                if let Some(s) = get_groups(&ix.settings, prefix)?.get(name.as_str()) {
                    let kind = component_type(component, name, s)?;
                    return from_type(&kind, name, s);
                }
                if registered_type(component, name).is_some() {
                    return from_type(name, name, &ComponentSettings::new());
                }
                match pre_configured(name) {
                    Some(f) => f,
                    None => Err(AnalysisError::iae(format!("failed to find {component} under [{name}]"))),
                }
            }
        },
    }
}

fn char_filter_from_type(kind: &str, name: &str, s: &ComponentSettings, _limits: Limits) -> Result<CharFilterFactory, AnalysisError> {
    char_filter_factory(kind, name, s)
}

/// The reason of a replacement Matcher.appendReplacement refuses.
fn match_error_reason(e: cr_java_regex::MatchError) -> String {
    match e {
        cr_java_regex::MatchError::IllegalState(r)
        | cr_java_regex::MatchError::IndexOutOfBounds(r)
        | cr_java_regex::MatchError::IllegalArgument(r) => r,
        cr_java_regex::MatchError::LimitExceeded => "limit exceeded".into(),
    }
}

/// UniqueTokenFilter (analysis_filters.rs) in a chain.
fn unique_filter(only_on_same_position: bool) -> TokenFilter {
    TokenFilter::Extension(Extension(Arc::new(UniqueTokenFilter { only_on_same_position })))
}

/// The pre-configured char filters (CommonAnalysisPlugin): html_strip,
/// with no escaped tags and not normalizing.
fn pre_configured_char_filter(name: &str) -> Option<Result<CharFilterFactory, AnalysisError>> {
    PRE_CONFIGURED_CHAR_FILTERS.contains(&name).then(|| {
        Ok(CharFilterFactory {
            name: name.to_string(),
            filter: CharFilter::HtmlStrip(Arc::new(EscapedTags::new([]))),
            normalizing: false,
        })
    })
}

/// AnalysisRegistry.buildCustomAnalyzer: the analyzer the _analyze API
/// makes of the components it names or defines (`index`: the request's
/// index, when it names one), under the name `__custom__`. A normalizer
/// (filters without a tokenizer) takes normalizing filters only.
pub fn build_custom_analyzer(
    index: Option<&IndexAnalyzers>,
    normalizer: bool,
    tokenizer: &NameOrDefinition,
    char_filters: &[NameOrDefinition],
    filters: &[NameOrDefinition],
    context: BuildContext,
) -> Result<NamedAnalyzer, AnalysisError> {
    let tokenizer_factory = analyze_component(
        index,
        tokenizer,
        Component::Tokenizer,
        pre_configured_tokenizer,
        tokenizer_factory_in,
    )?;
    let mut char_filter_factories: Vec<CharFilterFactory> = Vec::new();
    for nod in char_filters {
        char_filter_factories.push(analyze_component(
            index,
            nod,
            Component::CharFilter,
            pre_configured_char_filter,
            char_filter_from_type,
        )?);
    }
    let chain_char_filters: Vec<CharFilter> = char_filter_factories.iter().map(|f| f.filter.clone()).collect();
    let mut factories: Vec<TokenFilterFactory> = Vec::new();
    let created_tokenizer = tokenizer_factory.create();
    for nod in filters {
        let factory = analyze_component(index, nod, Component::Filter, pre_configured_filter, filter_factory_in)?;
        if normalizer && !factory.is_normalizing() {
            return Err(AnalysisError::iae(format!("Custom normalizer may not use filter [{}]", factory.name)));
        }
        // allFilters: getComponentFactory of the name, the index's or else
        // the global ones
        let resolve = |n: &str| {
            let nod = NameOrDefinition::Name(n.to_string());
            analyze_component(index, &nod, Component::Filter, pre_configured_filter, filter_factory_in).map(Some)
        };
        let factory =
            factory.chain_aware(&chain_char_filters, created_tokenizer.as_ref(), &factories, context, &resolve, &[])?;
        factories.push(factory);
    }
    // CustomAnalyzer.createComponents: each factory's create()
    let tokenizer = tokenizer_factory.create()?;
    let mut named_filters = Vec::new();
    let mut chain_filters = Vec::new();
    let mut normalize_filters = Vec::new();
    for f in &factories {
        let created = f.create()?;
        normalize_filters.extend(f.normalize.clone().unwrap_or_default());
        chain_filters.extend(created.clone());
        named_filters.push((f.name.clone(), created));
    }
    let components = AnalyzerComponents {
        char_filters: char_filter_factories.iter().map(|f| (f.name.clone(), f.filter.clone())).collect(),
        tokenizer_name: tokenizer_factory.name.clone(),
        tokenizer: tokenizer.clone(),
        filters: named_filters,
        // new CustomAnalyzer(tokenizer, charFilters, tokenFilters): gaps 0
        // and -1 (Analyzer's offset gap)
        position_increment_gap: 0,
        offset_gap: DEFAULT_OFFSET_GAP,
        breaks_fvh: factories.iter().any(|f| f.breaks_fvh),
        disables_graph: factories.iter().any(|f| f.disables_graph),
        shingle: factories.iter().find_map(|f| f.shingle),
    };
    // produceAnalyzer: not a CustomAnalyzerProvider, so the NamedAnalyzer
    // takes TextFieldMapper's gap
    Ok(NamedAnalyzer {
        name: "__custom__".into(),
        normalize_char_filters: normalizing_char_filters(&char_filter_factories),
        analyzer: Analyzer::Chain(Arc::new(Chain { char_filters: chain_char_filters, tokenizer, filters: chain_filters })),
        position_increment_gap: DEFAULT_POSITION_INCREMENT_GAP,
        offset_gap: DEFAULT_OFFSET_GAP,
        normalize_filters,
        mode: AnalysisMode::All,
        filter_modes: factories.iter().map(|f| (f.name.clone(), f.mode)).collect(),
        components: Some(Arc::new(components)),
        resources: Vec::new(),
    })
}

/// IndexAnalyzers.reload's outcome.
pub struct Reloaded {
    /// the analyzers that use the resource
    pub names: Vec<String>,
    /// the analyzers with those that were rebuilt swapped in: None when none
    /// was (a preview, or the first failed)
    pub analyzers: Option<IndexAnalyzers>,
    /// the failure of the analyzer that failed to rebuild; the ones after it
    /// were not rebuilt, the ones before it were
    pub failure: Option<AnalysisError>,
}

/// The analyzers and normalizers of an index (IndexAnalyzers): those its
/// settings configure; the pre-built ones are resolved by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexAnalyzers {
    analyzers: HashMap<String, Arc<NamedAnalyzer>>,
    normalizers: HashMap<String, Arc<NamedAnalyzer>>,
    whitespace_normalizers: HashMap<String, Arc<NamedAnalyzer>>,
    /// the index's `index.analysis.*` settings, as given
    settings: BTreeMap<String, SettingValue>,
    /// index.max_ngram_diff and index.max_shingle_diff
    limits: Limits,
    /// the index's similarities (SimilarityService), which its mapping's
    /// fields name as they name its analyzers: both come from the index
    /// settings and reach the mapping parser together
    /// (MappingParserContext.getSimilarity)
    similarities: Arc<crate::similarity::IndexSimilarities>,
}

/// What a name resolves to among an index's analyzers.
#[derive(Debug, Clone)]
pub enum Resolved {
    Found(Arc<NamedAnalyzer>),
    /// an analyzer Elasticsearch has that this port does not run
    NotSupported(AnalysisError),
    Missing,
}

impl IndexAnalyzers {
    /// The analyzers of an index without analysis settings.
    pub fn none() -> Arc<IndexAnalyzers> {
        static NONE: OnceLock<Arc<IndexAnalyzers>> = OnceLock::new();
        NONE.get_or_init(|| Arc::new(IndexAnalyzers::default())).clone()
    }

    /// AnalysisRegistry.build over the index's settings, then its
    /// SimilarityService (every setting of the index: only
    /// `index.analysis.*` and `index.similarity.*` are read).
    pub fn build(settings: &BTreeMap<String, SettingValue>, index_name: &str) -> Result<IndexAnalyzers, AnalysisError> {
        let mut built = Self::build_analyzers(settings, index_name)?;
        built.similarities = Arc::new(crate::similarity::IndexSimilarities::build(settings)?);
        Ok(built)
    }

    /// The index's similarities.
    pub fn similarities(&self) -> &crate::similarity::IndexSimilarities {
        &self.similarities
    }

    /// AnalysisRegistry.build over the index's settings.
    fn build_analyzers(settings: &BTreeMap<String, SettingValue>, index_name: &str) -> Result<IndexAnalyzers, AnalysisError> {
        let analysis: BTreeMap<String, SettingValue> =
            settings.range("index.analysis.".to_string()..).take_while(|(k, _)| k.starts_with("index.analysis.")).map(|(k, v)| (k.clone(), v.clone())).collect();
        if analysis.is_empty() {
            return Ok(IndexAnalyzers::default());
        }
        let limit = |key: &str| match settings.get(key) {
            Some(SettingValue::Str(v)) => java_parse_int(v),
            _ => None,
        };
        let limits = Limits {
            max_ngram_diff: limit("index.max_ngram_diff").unwrap_or(DEFAULT_MAX_NGRAM_DIFF),
            max_shingle_diff: limit("index.max_shingle_diff").unwrap_or(DEFAULT_MAX_SHINGLE_DIFF),
            max_token_count: limit("index.analyze.max_token_count").unwrap_or(DEFAULT_MAX_TOKEN_COUNT),
        };
        let factories = Self::factories(&analysis, limits)?;
        let context = BuildContext::CreateIndex;

        let analyzer_settings = java_order(get_groups(&analysis, INDEX_ANALYSIS_ANALYZER)?);
        // buildMapping(ANALYZER): a definition without a type needs a
        // tokenizer; `custom` builds later
        for (name, s) in &analyzer_settings {
            match get(s, "type").as_deref() {
                None if s.contains_key("tokenizer") => {}
                None => {
                    return Err(AnalysisError::iae(format!(
                        "analyzer [{name}] must specify either an analyzer type, or a tokenizer"
                    )))
                }
                Some("custom") => {}
                Some(_) => {
                    component_type(Component::Analyzer, name, s)?;
                }
            }
        }
        let normalizer_settings = java_order(get_groups(&analysis, INDEX_ANALYSIS_NORMALIZER)?);
        for (name, s) in &normalizer_settings {
            match get(s, "type").as_deref() {
                None | Some("custom") => {}
                Some(_) => {
                    component_type(Component::Normalizer, name, s)?;
                }
            }
        }

        let mut analyzers = HashMap::new();
        for (name, s) in &analyzer_settings {
            let analyzer = match get(s, "type").as_deref() {
                None | Some("custom") => custom_chain(&factories, name, s, false, context)?,
                Some(kind) => analyzer_of_type(kind, name, s)?,
            };
            analyzers.insert(name.clone(), Arc::new(analyzer));
        }
        let mut normalizers = HashMap::new();
        let mut whitespace_normalizers = HashMap::new();
        for (name, s) in &normalizer_settings {
            let normalizer = match get(s, "type").as_deref() {
                None | Some("custom") => custom_chain(&factories, name, s, true, context)?,
                // LowercaseNormalizerProvider
                Some(_) => lowercase_normalizer(name),
            };
            // processNormalizerFactory with the whitespace tokenizer: a
            // CustomNormalizerProvider builds with it, a LowercaseNormalizer
            // keeps its keyword tokenizer
            let mut whitespace = normalizer.clone();
            if let (Analyzer::Chain(chain), Some(_)) = (&normalizer.analyzer, &normalizer.components) {
                let mut chain = (**chain).clone();
                chain.tokenizer = Tokenizer::Whitespace { max_token_length: DEFAULT_MAX_TOKEN_LENGTH as i64 };
                whitespace.analyzer = Analyzer::Chain(Arc::new(chain));
            }
            normalizers.insert(name.clone(), Arc::new(normalizer));
            whitespace_normalizers.insert(name.clone(), Arc::new(whitespace));
        }
        if let Some(default) = analyzers.get(DEFAULT_ANALYZER_NAME) {
            default.check_allowed_in_mode(AnalysisMode::All)?;
        }
        if analyzers.contains_key("default_index") {
            return Err(AnalysisError::iae(format!(
                "setting [index.analysis.analyzer.default_index] is not supported anymore, use [index.analysis.analyzer.default] instead for index [{index_name}]"
            )));
        }
        if let Some((name, _)) = analyzer_settings.iter().find(|(n, _)| n.starts_with('_')) {
            return Err(AnalysisError::iae(format!("analyzer name must not start with '_'. got \"{name}\"")));
        }
        Ok(IndexAnalyzers { analyzers, normalizers, whitespace_normalizers, settings: analysis, limits, similarities: Default::default() })
    }

    /// buildCharFilterFactories, buildTokenizerFactories,
    /// buildTokenFilterFactories: every definition is built.
    fn factories(analysis: &BTreeMap<String, SettingValue>, limits: Limits) -> Result<Factories, AnalysisError> {
        let mut char_filters = BTreeMap::new();
        for (name, s) in java_order(get_groups(analysis, INDEX_ANALYSIS_CHAR_FILTER)?) {
            let kind = component_type(Component::CharFilter, &name, &s)?;
            char_filters.insert(name.clone(), char_filter_factory(&kind, &name, &s)?);
        }
        let mut tokenizers = BTreeMap::new();
        for (name, s) in java_order(get_groups(analysis, INDEX_ANALYSIS_TOKENIZER)?) {
            let kind = component_type(Component::Tokenizer, &name, &s)?;
            tokenizers.insert(name.clone(), tokenizer_factory_in(&kind, &name, &s, limits)?);
        }
        let mut filters = BTreeMap::new();
        for (name, s) in java_order(get_groups(analysis, INDEX_ANALYSIS_FILTER)?) {
            let kind = component_type(Component::Filter, &name, &s)?;
            filters.insert(name.clone(), filter_factory_in(&kind, &name, &s, limits)?);
        }
        Ok(Factories { char_filters, tokenizers, filters })
    }

    /// IndexAnalyzers.reload: the reloadable analyzers that use `resource`
    /// (all of them for none), in the order the analyzers map iterates them,
    /// and unless `preview` each rebuilt in turn
    /// (AnalysisRegistry.reloadAnalyzerInPlace; RELOAD_ANALYZERS: their
    /// synonyms sets read with `sets`) until one fails.
    pub fn reload(&self, resource: Option<&str>, preview: bool, sets: &dyn SynonymSetsReader) -> Reloaded {
        let candidates: Vec<&str> = self
            .analyzers
            .iter()
            .filter(|(_, a)| a.reloadable() && a.uses_resource(resource))
            .map(|(n, _)| n.as_str())
            .collect();
        let names: Vec<String> = core_codec_lucene::java_hash::hash_map_order(&candidates)
            .into_iter()
            .map(|i| candidates[i].to_string())
            .collect();
        let mut out = Reloaded { names, analyzers: None, failure: None };
        if out.names.is_empty() || preview {
            return out;
        }
        let built = Self::factories(&self.settings, self.limits)
            .and_then(|f| Ok((f, get_groups(&self.settings, INDEX_ANALYSIS_ANALYZER)?)));
        let (factories, groups) = match built {
            Ok(b) => b,
            Err(e) => {
                out.failure = Some(e);
                return out;
            }
        };
        let mut reloaded = self.clone();
        for name in &out.names {
            let s = groups.get(name).expect("a configured analyzer has settings");
            match custom_chain(&factories, name, s, false, BuildContext::Reload(sets)) {
                Ok(analyzer) => {
                    reloaded.analyzers.insert(name.clone(), Arc::new(analyzer));
                    out.analyzers = Some(reloaded.clone());
                }
                Err(e) => {
                    out.failure = Some(e);
                    break;
                }
            }
        }
        out
    }

    /// The index's analysis settings (`index.analysis.*`).
    pub fn settings(&self) -> &BTreeMap<String, SettingValue> {
        &self.settings
    }

    /// Whether the index configures an analyzer of this name.
    pub fn configures(&self, name: &str) -> bool {
        self.analyzers.contains_key(name)
    }

    /// IndexAnalyzers.get: the analyzer of a name.
    pub fn get(&self, name: &str) -> Resolved {
        if let Some(a) = self.analyzers.get(name) {
            return Resolved::Found(a.clone());
        }
        // PreBuiltAnalyzers: one instance per name, shared by every index
        // (built once: building one allocates its word sets)
        static PRE_BUILT: OnceLock<Mutex<HashMap<String, Arc<NamedAnalyzer>>>> = OnceLock::new();
        let cache = PRE_BUILT.get_or_init(Default::default);
        if let Some(a) = cache.lock().unwrap().get(name) {
            return Resolved::Found(a.clone());
        }
        match pre_built_analyzer(name) {
            Some(Ok(a)) => {
                let a = Arc::new(a);
                cache.lock().unwrap().insert(name.to_string(), a.clone());
                Resolved::Found(a)
            }
            Some(Err(e)) => Resolved::NotSupported(e),
            None => Resolved::Missing,
        }
    }

    /// IndexAnalyzers.getNormalizer
    pub fn get_normalizer(&self, name: &str) -> Resolved {
        match self.normalizers.get(name) {
            Some(n) => Resolved::Found(n.clone()),
            None if name == "lowercase" => Resolved::Found(builtin_lowercase()),
            None => Resolved::Missing,
        }
    }

    /// IndexAnalyzers.getWhitespaceNormalizer
    pub fn get_whitespace_normalizer(&self, name: &str) -> Resolved {
        match self.whitespace_normalizers.get(name) {
            Some(n) => Resolved::Found(n.clone()),
            // a LowercaseNormalizer keeps its keyword tokenizer
            None if name == "lowercase" => Resolved::Found(builtin_lowercase()),
            None => Resolved::Missing,
        }
    }

    /// The default of a keyword field's normalizer_skip_store_original_value
    /// (KeywordFieldMapper.Builder): its normalizer is named `lowercase`
    /// and is a LowercaseNormalizer (not a custom normalizer the index
    /// defines under that name).
    pub fn skips_original_value_by_default(&self, normalizer: &str) -> bool {
        normalizer == "lowercase" && matches!(self.get_normalizer(normalizer), Resolved::Found(n) if n.components.is_none())
    }

    /// The normalizer a keyword field indexes with
    /// (KeywordFieldType.normalizer()); None for Lucene.KEYWORD_ANALYZER,
    /// a field without one. A mapping names only normalizers that resolve.
    pub fn keyword_normalizer(&self, normalizer: Option<&str>) -> Option<Arc<NamedAnalyzer>> {
        match self.get_normalizer(normalizer?) {
            Resolved::Found(n) => Some(n),
            _ => None,
        }
    }

    /// The search analyzer of a keyword field's TextSearchInfo
    /// (KeywordFieldMapper.Builder.buildFieldType): its normalizer, the
    /// whitespace variant of it with split_queries_on_whitespace, or
    /// Lucene.WHITESPACE_ANALYZER for a field without a normalizer that
    /// splits; None for Lucene.KEYWORD_ANALYZER.
    pub fn keyword_search_analyzer(&self, normalizer: Option<&str>, split_on_whitespace: bool) -> Option<Arc<NamedAnalyzer>> {
        match (normalizer, split_on_whitespace) {
            (Some(n), true) => match self.get_whitespace_normalizer(n) {
                Resolved::Found(a) => Some(a),
                _ => None,
            },
            (Some(_), false) => self.keyword_normalizer(normalizer),
            (None, true) => Some(whitespace_analyzer()),
            (None, false) => None,
        }
    }

    /// The quote analyzer of a keyword field's TextSearchInfo: its
    /// normalizer; None for Lucene.KEYWORD_ANALYZER.
    pub fn keyword_quote_analyzer(&self, normalizer: Option<&str>) -> Option<Arc<NamedAnalyzer>> {
        self.keyword_normalizer(normalizer)
    }

    /// The analyzer of a name that resolves (a mapping admits no other).
    pub fn analyzer(&self, name: &str) -> Arc<NamedAnalyzer> {
        match self.get(name) {
            Resolved::Found(a) => a,
            _ => panic!("analyzer [{name}] was resolved when the mapping was parsed"),
        }
    }
}

/// The LowercaseNormalizer every index has under `lowercase` unless it
/// defines a normalizer of that name; built once (it depends on no
/// setting). It is its own whitespace variant: only a custom normalizer
/// takes the tokenizer AnalysisRegistry hands it.
fn builtin_lowercase() -> Arc<NamedAnalyzer> {
    static A: OnceLock<Arc<NamedAnalyzer>> = OnceLock::new();
    A.get_or_init(|| Arc::new(lowercase_normalizer("lowercase"))).clone()
}

/// Lucene.WHITESPACE_ANALYZER: WhitespaceAnalyzer as `_whitespace`.
fn whitespace_analyzer() -> Arc<NamedAnalyzer> {
    static A: OnceLock<Arc<NamedAnalyzer>> = OnceLock::new();
    A.get_or_init(|| Arc::new(NamedAnalyzer::built_in("_whitespace", Analyzer::Whitespace, Vec::new()))).clone()
}

/// LowercaseNormalizer: KeywordTokenizer then LowerCaseFilter.
fn lowercase_normalizer(name: &str) -> NamedAnalyzer {
    NamedAnalyzer {
        name: name.into(),
        analyzer: Analyzer::Chain(Arc::new(Chain {
            char_filters: Vec::new(),
            tokenizer: Tokenizer::Keyword { buffer_size: 256 },
            filters: vec![TokenFilter::LowerCase],
        })),
        position_increment_gap: 0,
        offset_gap: DEFAULT_OFFSET_GAP,
        normalize_char_filters: Vec::new(),
        normalize_filters: vec![TokenFilter::LowerCase],
        mode: AnalysisMode::All,
        filter_modes: Vec::new(),
        components: None,
        resources: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, SettingValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    fn err(pairs: &[(&str, &str)]) -> AnalysisError {
        IndexAnalyzers::build(&settings(pairs), "i").unwrap_err()
    }

    fn tokens(a: &NamedAnalyzer, text: &str) -> Vec<String> {
        a.analyze(text).tokens.into_iter().map(|t| t.term).collect()
    }

    #[test]
    fn char_filters_map_text_and_offsets() {
        let list = |v: &[&str]| SettingValue::List(v.iter().map(|s| s.to_string()).collect());
        let mut s = settings(&[
            ("index.analysis.analyzer.a.tokenizer", "whitespace"),
            ("index.analysis.char_filter.m.type", "mapping"),
            ("index.analysis.char_filter.p.type", "pattern_replace"),
            ("index.analysis.char_filter.p.pattern", "(\\d+)-(\\d+)"),
            ("index.analysis.char_filter.p.replacement", "$1$2"),
            ("index.analysis.normalizer.n.type", "custom"),
            ("index.analysis.normalizer.n.filter", "lowercase"),
        ]);
        s.insert("index.analysis.char_filter.m.mappings".into(), list(&["ph => f", "\\u0041 => b", " qu=>q "]));
        s.insert("index.analysis.analyzer.a.char_filter".into(), list(&["m", "p"]));
        s.insert("index.analysis.normalizer.n.char_filter".into(), list(&["m"]));
        let ia = IndexAnalyzers::build(&s, "i").unwrap();
        let Resolved::Found(a) = ia.get("a") else { panic!() };
        let analyzed = a.analyze("phone 12-34 quA");
        let terms: Vec<(&str, usize, usize)> =
            analyzed.tokens.iter().map(|t| (t.term.as_str(), t.start_offset, t.end_offset)).collect();
        assert_eq!(terms, [("fone", 0, 5), ("1234", 6, 11), ("qb", 12, 15)]);
        assert_eq!(analyzed.final_offset, 15);
        let Resolved::Found(n) = ia.get_normalizer("n") else { panic!() };
        assert_eq!(n.normalize("PHph"), "phf");

        let fails = |pairs: &[(&str, &str)]| IndexAnalyzers::build(&settings(pairs), "i").unwrap_err();
        assert_eq!(
            fails(&[("index.analysis.char_filter.m.type", "mapping")]).reason(),
            "mapping requires either `mappings` or `mappings_path` to be configured"
        );
        assert_eq!(
            fails(&[("index.analysis.char_filter.m.type", "mapping"), ("index.analysis.char_filter.m.mappings", "a=b")])
                .reason(),
            "Invalid Mapping Rule : [a=b]"
        );
        assert_eq!(
            fails(&[("index.analysis.char_filter.p.type", "pattern_replace")]).reason(),
            "pattern is missing for [p] char filter of type 'pattern_replace'"
        );
        assert_eq!(
            fails(&[
                ("index.analysis.char_filter.p.type", "pattern_replace"),
                ("index.analysis.char_filter.p.pattern", "a"),
                ("index.analysis.char_filter.p.flags", "CASE_INSENSITIVE|bogus"),
            ])
            .reason(),
            "Unknown regex flag [BOGUS]"
        );
        assert_eq!(
            fails(&[
                ("index.analysis.char_filter.h.type", "html_strip"),
                ("index.analysis.normalizer.n.type", "custom"),
                ("index.analysis.normalizer.n.char_filter", "h"),
            ])
            .reason(),
            "Custom normalizer [n] may not use char filter [h]"
        );
    }

    #[test]
    fn whitespace_normalizers_split_only_custom_normalizers() {
        let a = IndexAnalyzers::build(
            &settings(&[
                ("index.analysis.normalizer.c.type", "custom"),
                ("index.analysis.normalizer.c.filter", "uppercase"),
                ("index.analysis.normalizer.l.type", "lowercase"),
            ]),
            "i",
        )
        .unwrap();
        let ws = |name: &str| match a.get_whitespace_normalizer(name) {
            Resolved::Found(n) => n,
            _ => panic!("{name}"),
        };
        assert_eq!(tokens(&ws("c"), "a B"), ["A", "B"]);
        // a LowercaseNormalizer keeps its keyword tokenizer
        assert_eq!(tokens(&ws("l"), "a B"), ["a b"]);
        assert_eq!(tokens(&ws("lowercase"), "a B"), ["a b"]);
        assert!(matches!(a.get_whitespace_normalizer("nope"), Resolved::Missing));
        // normalizer_skip_store_original_value's default
        assert!(a.skips_original_value_by_default("lowercase"));
        assert!(!a.skips_original_value_by_default("l"));
        assert!(!a.skips_original_value_by_default("c"));
        // the search analyzers of keyword fields
        assert!(a.keyword_search_analyzer(None, false).is_none());
        assert_eq!(tokens(&a.keyword_search_analyzer(None, true).unwrap(), "a  B"), ["a", "B"]);
        assert_eq!(tokens(&a.keyword_search_analyzer(Some("c"), true).unwrap(), "a b"), ["A", "B"]);
        assert_eq!(tokens(&a.keyword_quote_analyzer(Some("c")).unwrap(), "a b"), ["A B"]);
        assert_eq!(a.keyword_normalizer(Some("c")).unwrap().normalize_value(" x "), Ok(" X ".to_string()));
    }

    #[test]
    fn ngram_tokenizers_take_their_token_chars() {
        let list = |v: &[&str]| SettingValue::List(v.iter().map(|s| s.to_string()).collect());
        let mut s = settings(&[
            ("index.analysis.analyzer.n.tokenizer", "t"),
            ("index.analysis.tokenizer.t.type", "ngram"),
            ("index.analysis.tokenizer.t.min_gram", "2"),
            ("index.analysis.tokenizer.t.max_gram", "3"),
            ("index.analysis.tokenizer.t.custom_token_chars", "-"),
            ("index.analysis.analyzer.e.tokenizer", "edge_ngram"),
        ]);
        s.insert("index.analysis.tokenizer.t.token_chars".into(), list(&["letter", " DIGIT", "custom"]));
        let ia = IndexAnalyzers::build(&s, "i").unwrap();
        let Resolved::Found(n) = ia.get("n") else { panic!() };
        assert_eq!(tokens(&n, "a-1 b"), ["a-", "a-1", "-1"]);
        let Resolved::Found(e) = ia.get("e") else { panic!() };
        assert_eq!(tokens(&e, "ab c"), ["a", "ab"]);
        // the spread of an ngram tokenizer's grams
        let e = err(&[("index.analysis.tokenizer.t.type", "ngram"), ("index.analysis.tokenizer.t.max_gram", "4")]);
        assert!(e.to_string().contains("must be less than or equal to: [1] but was [3]"), "{e}");
        let e = err(&[
            ("index.analysis.tokenizer.t.type", "edge_ngram"),
            ("index.analysis.tokenizer.t.token_chars", "letter,nope"),
        ]);
        let msg = e.to_string();
        assert!(msg.contains("Unknown token type: 'nope', must be one of ["), "{msg}");
        for k in ["custom", "symbol", "math_symbol", "unassigned", "final_quote_punctuation"] {
            assert!(msg.contains(k), "{k}");
        }
        let e = err(&[("index.analysis.tokenizer.t.type", "ngram"), ("index.analysis.tokenizer.t.token_chars", "custom")]);
        assert!(e.to_string().contains("Token type: 'custom' requires setting `custom_token_chars`"));
        let e = err(&[("index.analysis.tokenizer.t.type", "nGram")]);
        assert!(e.to_string().contains("[nGram] tokenizer name was deprecated in 7.6"));
    }

    #[test]
    fn custom_analyzers_chain_their_components() {
        let mut s = settings(&[
            ("index.analysis.analyzer.a.tokenizer", "whitespace"),
            ("index.analysis.analyzer.a.position_increment_gap", "7"),
            ("index.analysis.filter.f.type", "stop"),
            ("index.analysis.filter.f.ignore_case", "true"),
            ("index.number_of_shards", "1"),
        ]);
        s.insert("index.analysis.analyzer.a.filter".into(), SettingValue::List(vec!["lowercase".into(), "f".into()]));
        s.insert("index.analysis.filter.f.stopwords".into(), SettingValue::List(vec!["_english_".into(), "Foo".into()]));
        let ia = IndexAnalyzers::build(&s, "i").unwrap();
        let Resolved::Found(a) = ia.get("a") else { panic!() };
        let terms: Vec<_> = a.analyze("The FOO bar").tokens.into_iter().map(|t| (t.term, t.position_increment)).collect();
        assert_eq!(terms, vec![("bar".to_string(), 3)]);
        assert_eq!((a.position_increment_gap, a.offset_gap), (7, 1));
        assert_eq!(a.normalize("ÀB c"), "àb c");
        assert!(matches!(ia.get("standard"), Resolved::Found(_)));
        assert!(matches!(ia.get("thai"), Resolved::NotSupported(_)));
        assert!(matches!(ia.get("nope"), Resolved::Missing));
    }

    #[test]
    fn synonym_filters_parse_their_rules_with_the_chain_before_them() {
        let list = |v: &[&str]| SettingValue::List(v.iter().map(|s| s.to_string()).collect());
        let mut s = settings(&[
            ("index.analysis.analyzer.a.tokenizer", "whitespace"),
            ("index.analysis.analyzer.u.tokenizer", "whitespace"),
            ("index.analysis.analyzer.u.filter", "upd"),
            ("index.analysis.filter.s1.type", "synonym"),
            ("index.analysis.filter.s2.type", "synonym_graph"),
            ("index.analysis.filter.upd.type", "synonym"),
            ("index.analysis.filter.upd.updateable", "true"),
            ("index.analysis.filter.upd.synonyms", "x"),
        ]);
        s.insert("index.analysis.analyzer.a.filter".into(), list(&["lowercase", "s1", "s2"]));
        s.insert("index.analysis.filter.s1.synonyms".into(), list(&["A, B"]));
        // parsed without s1: "a => c" does not become "a, b => c"
        s.insert("index.analysis.filter.s2.synonyms".into(), list(&["a => c"]));
        let ia = IndexAnalyzers::build(&s, "i").unwrap();
        let Resolved::Found(a) = ia.get("a") else { panic!() };
        assert_eq!(tokens(&a, "A"), ["c", "b"]);
        // s1's stacked "a" goes on through s2 (as Elasticsearch gives it)
        assert_eq!(tokens(&a, "b"), ["b", "c"]);
        let Resolved::Found(u) = ia.get("u") else { panic!() };
        assert_eq!(u.mode, AnalysisMode::SearchTime);
        assert!(u.check_allowed_in_mode(AnalysisMode::IndexTime).is_err());

        // a rule the chain eliminates: the build fails, wrapped as Elasticsearch wraps it
        s.insert("index.analysis.analyzer.a.filter".into(), list(&["stop", "s1"]));
        s.insert("index.analysis.filter.s1.synonyms".into(), list(&["the, a"]));
        let Err(AnalysisError::Wrapped { kind, reason, cause: Some(cause) }) = IndexAnalyzers::build(&s, "i") else {
            panic!()
        };
        assert_eq!((kind, reason.as_str()), ("illegal_argument_exception", "failed to build synonyms from ['s1' analyzer settings]"));
        assert_eq!(cause.reason(), "Invalid synonym rule at line 1");
        // lenient: the rule is left out
        s.insert("index.analysis.filter.s1.lenient".into(), SettingValue::Str("true".into()));
        assert!(IndexAnalyzers::build(&s, "i").is_ok());
        assert_eq!(
            err(&[("index.analysis.filter.s.type", "synonym")]),
            AnalysisError::IllegalArgument(
                "synonym requires either `synonyms`, `synonyms_set` or `synonyms_path` to be configured".into()
            )
        );
    }

    /// Synonyms sets by name.
    struct Sets(Vec<(&'static str, Vec<&'static str>)>);

    impl SynonymSetsReader for Sets {
        fn rules(&self, sets: &[String], ignore_missing: bool) -> Result<Vec<String>, AnalysisError> {
            let missing = sets.iter().filter(|s| !self.0.iter().any(|(n, _)| n == s)).count();
            if missing == sets.len() || (missing > 0 && !ignore_missing) {
                return Err(AnalysisError::Wrapped { kind: "resource_not_found_exception", reason: "not found".into(), cause: None });
            }
            Ok(self.0.iter().filter(|(n, _)| sets.iter().any(|s| s == n)).flat_map(|(_, r)| r.iter().map(|r| r.to_string())).collect())
        }
    }

    #[test]
    fn synonyms_sets_load_when_analyzers_reload() {
        let list = |v: &[&str]| SettingValue::List(v.iter().map(|s| s.to_string()).collect());
        let mut s = settings(&[
            ("index.analysis.analyzer.a.tokenizer", "whitespace"),
            ("index.analysis.analyzer.b.tokenizer", "whitespace"),
            ("index.analysis.analyzer.c.tokenizer", "whitespace"),
            ("index.analysis.filter.s.type", "synonym"),
            ("index.analysis.filter.s.updateable", "true"),
            ("index.analysis.filter.t.type", "synonym_graph"),
            ("index.analysis.filter.t.updateable", "true"),
            ("index.analysis.filter.t.lenient", "false"),
        ]);
        s.insert("index.analysis.analyzer.a.filter".into(), list(&["s"]));
        s.insert("index.analysis.analyzer.b.filter".into(), list(&["t"]));
        s.insert("index.analysis.filter.s.synonyms_set".into(), list(&["one", "two", "one"]));
        s.insert("index.analysis.filter.t.synonyms_set".into(), SettingValue::Str("two".into()));
        // created without the sets' rules
        let ia = IndexAnalyzers::build(&s, "i").unwrap();
        let Resolved::Found(a) = ia.get("a") else { panic!() };
        assert_eq!(tokens(&a, "hi"), ["hi"]);
        assert_eq!(a.resources, ["one", "two"]);
        assert!(a.reloadable());
        let Resolved::Found(c) = ia.get("c") else { panic!() };
        assert!(!c.reloadable());

        let sets = Sets(vec![("one", vec!["hi, hello"]), ("two", vec!["bye => ciao"])]);
        let r = ia.reload(Some("none"), false, &sets);
        assert!(r.names.is_empty() && r.analyzers.is_none() && r.failure.is_none());
        let r = ia.reload(Some("two"), true, &sets);
        assert_eq!(r.names, ["a", "b"]);
        assert!(r.analyzers.is_none() && r.failure.is_none());
        let r = ia.reload(Some("one"), false, &sets);
        assert_eq!(r.names, ["a"]);
        assert!(r.failure.is_none());
        let reloaded = r.analyzers.unwrap();
        let Resolved::Found(a) = reloaded.get("a") else { panic!() };
        assert_eq!(tokens(&a, "hi bye"), ["hi", "hello", "ciao"]);
        let Resolved::Found(b) = reloaded.get("b") else { panic!() };
        assert_eq!(tokens(&b, "bye"), ["bye"]);
        // a lenient filter reads no rules from sets that fail to load; a
        // strict one fails
        let one = Sets(vec![("one", vec!["hi, hey"])]);
        let r = ia.reload(Some("one"), false, &one);
        let Resolved::Found(a) = r.analyzers.unwrap().get("a") else { panic!() };
        assert_eq!(tokens(&a, "hi"), ["hi", "hey"]);
        // the analyzers before the one that fails keep their rebuild
        let r = ia.reload(None, false, &one);
        assert_eq!(r.names, ["a", "b"]);
        assert!(r.failure.is_some());
        let Resolved::Found(a) = r.analyzers.unwrap().get("a") else { panic!() };
        assert_eq!(tokens(&a, "hi"), ["hi", "hey"]);
        let r = ia.reload(Some("two"), false, &Sets(vec![("two", vec!["x, y"])]));
        assert!(r.failure.is_none());
        // a lenient filter loads nothing from sets that fail to load
        let r = r.analyzers.unwrap().reload(Some("two"), false, &Sets(vec![]));
        assert!(r.failure.is_some());
        let Resolved::Found(a) = r.analyzers.unwrap().get("a") else { panic!() };
        assert_eq!(tokens(&a, "hi x"), ["hi", "x"]);
    }

    #[test]
    fn definitions_fail_as_the_registry_does() {
        assert_eq!(
            err(&[("index.analysis.filter.f.type", "nope")]),
            AnalysisError::IllegalArgument("Unknown filter type [nope] for [f]".into())
        );
        assert_eq!(
            err(&[("index.analysis.filter.f.x", "1")]).reason(),
            "filter [f] must specify either an analyzer type, or a tokenizer"
        );
        assert_eq!(
            err(&[("index.analysis.analyzer.a.filter", "lowercase")]).reason(),
            "analyzer [a] must specify either an analyzer type, or a tokenizer"
        );
        assert_eq!(
            err(&[("index.analysis.analyzer.a.tokenizer", "nope")]).reason(),
            "Custom Analyzer [a] failed to find tokenizer under name [nope]"
        );
        assert_eq!(
            err(&[("index.analysis.analyzer.a.tokenizer", "standard"), ("index.analysis.analyzer.a.filter", "nope")])
                .reason(),
            "Custom Analyzer [a] failed to find filter under name [nope]"
        );
        assert_eq!(
            err(&[("index.analysis.normalizer.n.filter", "stop")]).reason(),
            "Custom normalizer [n] may not use filter [stop]"
        );
        assert_eq!(
            err(&[("index.analysis.analyzer._a.tokenizer", "standard")]).reason(),
            "analyzer name must not start with '_'. got \"_a\""
        );
        assert!(matches!(
            err(&[("index.analysis.tokenizer.t.type", "standard"), ("index.analysis.tokenizer.t.max_token_length", "x")]),
            AnalysisError::Settings { .. }
        ));
        assert!(matches!(err(&[("index.analysis.filter.f", "x")]), AnalysisError::Settings { .. }));
        // a definition no analyzer uses is built, but not created
        assert!(IndexAnalyzers::build(
            &settings(&[("index.analysis.filter.f.type", "lowercase"), ("index.analysis.filter.f.language", "klingon")]),
            "i"
        )
        .is_ok());
        assert_eq!(
            err(&[
                ("index.analysis.filter.f.type", "lowercase"),
                ("index.analysis.filter.f.language", "klingon"),
                ("index.analysis.analyzer.a.tokenizer", "standard"),
                ("index.analysis.analyzer.a.filter", "f"),
            ])
            .reason(),
            "language [klingon] not support for lower case"
        );
        // registered but not ported
        assert!(matches!(err(&[("index.analysis.filter.f.type", "hunspell")]), AnalysisError::NotSupported(_)));
    }

    #[test]
    fn settings_read_as_elasticsearch_reads_them() {
        let s: ComponentSettings = [("a".to_string(), SettingValue::Str(" x , y,,".into()))].into_iter().collect();
        assert_eq!(get_as_list(&s, "a"), vec!["x", "y"]);
        assert_eq!(java_parse_int("+12"), Some(12));
        assert_eq!(java_parse_int("-2147483648"), Some(i32::MIN));
        assert_eq!(java_parse_int("2147483648"), None);
        assert_eq!(java_parse_int(" 1"), None);
    }
}
