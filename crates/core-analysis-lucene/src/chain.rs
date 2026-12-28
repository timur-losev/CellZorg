// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/{Analyzer,TokenFilter,FilteringTokenFilter,
//     StopFilter,LowerCaseFilter,CharArraySet,CharArrayMap,CharacterUtils}.java, standard/StandardTokenizer.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/{core/{KeywordTokenizer,WhitespaceTokenizer,
//     LetterTokenizer,UpperCaseFilter},util/CharTokenizer,miscellaneous/{ASCIIFoldingFilter,TrimFilter}}.java
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/synonym/{SynonymFilter,SynonymGraphFilter}.java
//     (the filters are in synonym.rs); miscellaneous/SetKeywordMarkerFilter.java and
//     miscellaneous/KeywordMarkerFilter.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// An analysis chain: a tokenizer and the token filters after it, as a
// Lucene Analyzer's TokenStreamComponents wire them. Lucene pulls tokens
// one at a time through reused attributes; a field value is short and is
// analyzed whole, so each stage here maps the whole token list of the stage
// before it (JVM artifact: attribute reuse and captured states). What each
// stage emits - terms, offsets, position increments and lengths, types,
// and the end() state - is Lucene's.

use std::collections::HashSet;
use std::sync::Arc;

use crate::ascii_folding_table::FOLDING;
use crate::char_filter::{CharFilter, Filtered};
use crate::filters::{self, JavaPattern};
use crate::normalizers;
use crate::language::{self, StemmerOverrideMap};
use crate::stemmers::Stemmer;
use crate::tokenizers::{self, Dfa};
use crate::core::{char_tokenize, java_is_letter, java_is_whitespace, keyword_analyze};
use crate::ngram::{ngram_tokenize, CharClass};
use crate::standard::{java_to_lower, java_to_upper, Analyzed, StandardTokenizer};
use crate::synonym::{synonym_filter, synonym_graph_filter, SynonymMap};

/// StandardTokenizer.MAX_TOKEN_LENGTH_LIMIT (also CharTokenizer's and
/// KeywordTokenizer's limit)
pub const MAX_TOKEN_LENGTH_LIMIT: usize = 1024 * 1024;

/// A tokenizer and its configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tokenizer {
    /// StandardTokenizer with setMaxTokenLength
    Standard { max_token_length: i64 },
    /// KeywordTokenizer(bufferSize): the buffer is a JVM artifact, its
    /// bounds check is not
    Keyword { buffer_size: i64 },
    /// WhitespaceTokenizer(factory, maxTokenLen)
    Whitespace { max_token_length: i64 },
    /// LetterTokenizer (CharTokenizer's default maximum, 255)
    Letter,
    /// NGramTokenizer(minGram, maxGram), or EdgeNGramTokenizer when
    /// `edges_only`; isTokenChar accepts a char any of `token_chars`
    /// accepts, every char when None
    NGram { min_gram: i32, max_gram: i32, edges_only: bool, token_chars: Option<Vec<CharClass>> },
    /// ClassicTokenizer with setMaxTokenLength
    Classic { max_token_length: i64 },
    /// UAX29URLEmailTokenizer with setMaxTokenLength
    UaxUrlEmail { max_token_length: i64 },
    /// PathHierarchyTokenizer(bufferSize, delimiter, replacement, skip), or
    /// ReversePathHierarchyTokenizer when `reverse`
    PathHierarchy { buffer_size: i32, delimiter: u16, replacement: u16, skip: i32, reverse: bool },
    /// PatternTokenizer(pattern, group)
    Pattern { pattern: JavaPattern, group: i32 },
    /// SimplePatternTokenizer(dfa)
    SimplePattern(Dfa),
    /// SimplePatternSplitTokenizer(dfa)
    SimplePatternSplit(Dfa),
    /// HMMChineseTokenizer (the smartcn module)
    SmartChinese,
    /// KoreanTokenizer (the nori module)
    Korean(Arc<crate::nori::KoreanTokenizerConfig>),
    /// A tokenizer defined outside Lucene (an Elasticsearch one)
    Extension(TokenizerExtension),
}

/// A tokenizer defined outside this crate: Elasticsearch's own tokenizers
/// plug in here.
pub trait StreamTokenizer: Send + Sync + std::fmt::Debug {
    /// The checks the tokenizer's constructor makes (an
    /// IllegalArgumentException with this message).
    fn validate(&self) -> Result<(), String>;

    /// The tokens of a value and the end() state.
    fn tokenize(&self, text: &str) -> Analyzed;

    /// The tokenizer's configuration: two tokenizers of equal keys are the
    /// same (a factory's sharingKey).
    fn sharing_key(&self) -> String;
}

/// A StreamTokenizer in a chain.
#[derive(Clone, Debug)]
pub struct TokenizerExtension(pub Arc<dyn StreamTokenizer>);

impl PartialEq for TokenizerExtension {
    fn eq(&self, other: &TokenizerExtension) -> bool {
        self.0.sharing_key() == other.0.sharing_key()
    }
}

impl Eq for TokenizerExtension {}

impl Tokenizer {
    /// The tokenizer adds nori's PartOfSpeechAttribute and
    /// ReadingAttribute to the stream (KoreanTokenizer does).
    pub fn adds_korean_attributes(&self) -> bool {
        matches!(self, Tokenizer::Korean(_))
    }

    /// The checks the tokenizer's constructor makes (an
    /// IllegalArgumentException with this message).
    pub fn validate(&self) -> Result<(), String> {
        match *self {
            Tokenizer::Standard { max_token_length } | Tokenizer::UaxUrlEmail { max_token_length } => {
                if max_token_length < 1 {
                    Err("maxTokenLength must be greater than zero".into())
                } else if max_token_length > MAX_TOKEN_LENGTH_LIMIT as i64 {
                    Err(format!("maxTokenLength may not exceed {MAX_TOKEN_LENGTH_LIMIT}"))
                } else {
                    Ok(())
                }
            }
            Tokenizer::Keyword { buffer_size: len } | Tokenizer::Whitespace { max_token_length: len } => {
                if len > MAX_TOKEN_LENGTH_LIMIT as i64 || len <= 0 {
                    Err(format!("maxTokenLen must be greater than 0 and less than {MAX_TOKEN_LENGTH_LIMIT} passed: {len}"))
                } else {
                    Ok(())
                }
            }
            Tokenizer::Letter => Ok(()),
            Tokenizer::Classic { max_token_length } => tokenizers::check_classic(max_token_length),
            Tokenizer::NGram { min_gram, max_gram, .. } => crate::ngram::check_grams(min_gram, max_gram),
            Tokenizer::PathHierarchy { buffer_size, skip, .. } => tokenizers::check_path_hierarchy(buffer_size, skip),
            Tokenizer::Pattern { ref pattern, group } => tokenizers::check_pattern_group(pattern, group),
            Tokenizer::SimplePattern(_) | Tokenizer::SimplePatternSplit(_) | Tokenizer::SmartChinese | Tokenizer::Korean(_) => Ok(()),
            Tokenizer::Extension(ref e) => e.0.validate(),
        }
    }

    /// The tokens of a value and the end() state. The tokenizer must be
    /// valid.
    pub fn tokenize(&self, text: &str) -> Analyzed {
        match self {
            Tokenizer::Standard { max_token_length } => {
                let mut tokenizer =
                    StandardTokenizer::new(text, *max_token_length as usize).expect("a validated tokenizer");
                let mut tokens = Vec::new();
                while let Some(t) = tokenizer.next_token() {
                    tokens.push(t);
                }
                let (final_offset, final_position_increment) = tokenizer.end();
                Analyzed { tokens, final_offset, final_position_increment, exhausted: None }
            }
            Tokenizer::Keyword { .. } => keyword_analyze(text),
            Tokenizer::Classic { max_token_length } => tokenizers::classic(text, *max_token_length),
            Tokenizer::UaxUrlEmail { max_token_length } => tokenizers::uax_url_email(text, *max_token_length),
            Tokenizer::Whitespace { max_token_length } => {
                let (tokens, final_offset) = char_tokenize(text, *max_token_length as usize, |c| !java_is_whitespace(c));
                Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
            }
            Tokenizer::Letter => {
                let (tokens, final_offset) =
                    char_tokenize(text, crate::standard::DEFAULT_MAX_TOKEN_LENGTH, java_is_letter);
                Analyzed { tokens, final_offset, final_position_increment: 0, exhausted: None }
            }
            Tokenizer::NGram { min_gram, max_gram, edges_only, token_chars } => {
                let (min, max) = (*min_gram as usize, *max_gram as usize);
                match token_chars {
                    None => ngram_tokenize(text, min, max, *edges_only, |_| true),
                    Some(classes) => ngram_tokenize(text, min, max, *edges_only, |c| classes.iter().any(|k| k.matches(c))),
                }
            }
            Tokenizer::PathHierarchy { delimiter, replacement, skip, reverse, .. } => {
                let skip = *skip as usize;
                if *reverse {
                    tokenizers::reverse_path_hierarchy(text, *delimiter, *replacement, skip)
                } else {
                    tokenizers::path_hierarchy(text, *delimiter, *replacement, skip)
                }
            }
            Tokenizer::Pattern { pattern, group } => tokenizers::pattern_tokenize(text, pattern, *group),
            Tokenizer::SimplePattern(dfa) => tokenizers::simple_pattern(text, dfa),
            Tokenizer::SimplePatternSplit(dfa) => tokenizers::simple_pattern_split(text, dfa),
            Tokenizer::SmartChinese => crate::smartcn::tokenize(text),
            Tokenizer::Korean(config) => crate::nori::tokenize(text, config),
            Tokenizer::Extension(e) => e.0.tokenize(text),
        }
    }
}

/// CharArraySet: a set of words, matched exactly or, when it ignores case,
/// after Character.toLowerCase of every code point (of the words as they
/// are added and of the term looked up).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CharArraySet {
    words: HashSet<String>,
    ignore_case: bool,
}

impl CharArraySet {
    pub fn new<'a>(words: impl IntoIterator<Item = &'a str>, ignore_case: bool) -> CharArraySet {
        let mut set = CharArraySet { words: HashSet::new(), ignore_case };
        for w in words {
            set.add(w);
        }
        set
    }

    pub fn add(&mut self, word: &str) {
        let key = if self.ignore_case { lower(word) } else { word.to_string() };
        self.words.insert(key);
    }

    pub fn contains(&self, term: &str) -> bool {
        if self.ignore_case {
            self.words.contains(&lower(term))
        } else {
            self.words.contains(term)
        }
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
    /// The words as stored (lowercased when the set ignores case).
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(String::as_str)
    }
}

fn lower(s: &str) -> String {
    s.chars().map(java_to_lower).collect()
}

/// A token filter and its configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenFilter {
    /// LowerCaseFilter
    LowerCase,
    /// UpperCaseFilter
    UpperCase,
    /// ASCIIFoldingFilter(input, preserveOriginal)
    AsciiFolding { preserve_original: bool },
    /// StopFilter(input, stopWords)
    Stop { stop_words: Arc<CharArraySet> },
    /// TrimFilter
    Trim,
    /// SynonymFilter(input, map, false)
    Synonym { map: Arc<SynonymMap> },
    /// SynonymGraphFilter(input, map, false)
    SynonymGraph { map: Arc<SynonymMap> },
    /// EdgeNGramTokenFilter(input, minGram, maxGram, preserveOriginal)
    EdgeNGram { min_gram: usize, max_gram: usize, preserve_original: bool },
    /// NGramTokenFilter(input, minGram, maxGram, preserveOriginal)
    NGram { min_gram: usize, max_gram: usize, preserve_original: bool },
    /// ReverseStringFilter
    Reverse,
    /// KoreanPartOfSpeechStopFilter(input, stopTags)
    KoreanPartOfSpeechStop { stop_tags: Arc<std::collections::BTreeSet<crate::nori_dict::Tag>> },
    /// KoreanReadingFormFilter
    KoreanReadingForm,
    /// KoreanNumberFilter
    KoreanNumber,
    /// PorterStemFilter
    PorterStem,
    /// EnglishPossessiveFilter
    EnglishPossessive,
    /// SetKeywordMarkerFilter(input, keywordSet)
    KeywordMarker { keywords: Arc<CharArraySet> },
    /// ShingleFilter with its setters
    Shingle(Arc<crate::shingle::ShingleConfig>),
    /// FixedShingleFilter(input, shingleSize, tokenSeparator, fillerToken)
    FixedShingle { shingle_size: usize, separator: String, filler: String },
    /// ApostropheFilter
    Apostrophe,
    /// ClassicFilter
    Classic,
    /// SnowballFilter of the stemmer of this class name
    Snowball(Arc<str>),
    /// ElisionFilter(input, articles)
    Elision { articles: Arc<CharArraySet> },
    /// LengthFilter(input, min, max), its bounds checked
    Length { min: i32, max: i32 },
    /// TruncateTokenFilter(input, nChars)
    Truncate { length: usize },
    /// LimitTokenCountFilter(input, maxTokenCount, consumeAllTokens)
    Limit { max_token_count: usize, consume_all: bool },
    /// KeepWordFilter(input, words)
    KeepWords { words: Arc<CharArraySet> },
    /// TypeTokenFilter(input, types, useWhiteList)
    KeepTypes { types: Arc<Vec<String>>, use_white_list: bool },
    /// DecimalDigitFilter
    DecimalDigit,
    /// FingerprintFilter(input, maxOutputTokenSize, separator)
    Fingerprint { max_output_size: i32, separator: u16 },
    /// RemoveDuplicatesTokenFilter
    RemoveDuplicates,
    /// CJKWidthFilter
    CjkWidth,
    /// ScandinavianFoldingFilter
    ScandinavianFolding,
    /// ScandinavianNormalizationFilter
    ScandinavianNormalization,
    /// GermanNormalizationFilter
    GermanNormalization,
    /// PatternReplaceFilter(input, pattern, replacement, all)
    PatternReplace { pattern: JavaPattern, replacement: String, all: bool },
    /// PatternCaptureGroupTokenFilter(input, preserveOriginal, patterns)
    PatternCapture { patterns: Arc<Vec<JavaPattern>>, preserve_original: bool },
    /// ArabicNormalizationFilter
    ArabicNormalization,
    /// PersianNormalizationFilter
    PersianNormalization,
    /// SoraniNormalizationFilter
    SoraniNormalization,
    /// HindiNormalizationFilter
    HindiNormalization,
    /// BengaliNormalizationFilter
    BengaliNormalization,
    /// IndicNormalizationFilter
    IndicNormalization,
    /// SerbianNormalizationFilter
    SerbianNormalization,
    /// IrishLowerCaseFilter
    IrishLowerCase,
    /// TurkishLowerCaseFilter
    TurkishLowerCase,
    /// GreekLowerCaseFilter
    GreekLowerCase,
    /// RomanianNormalizationFilter
    RomanianNormalization,
    /// StemmerOverrideFilter(input, map)
    StemmerOverride(Arc<StemmerOverrideMap>),
    /// One of Lucene's other stem filters
    Stem(Stemmer),
    /// MinHashFilter(input, hashCount, bucketCount, hashSetSize, withRotation)
    MinHash { hash_count: i32, bucket_count: i32, hash_set_size: i32, with_rotation: bool },
    /// CJKBigramFilter(input, flags, outputUnigrams)
    CjkBigram { flags: i32, output_unigrams: bool },
    /// CommonGramsFilter(input, commonWords), wrapped in a
    /// CommonGramsQueryFilter in query mode
    CommonGrams { words: Arc<CharArraySet>, query_mode: bool },
    /// FlattenGraphFilter
    FlattenGraph,
    /// KeywordRepeatFilter
    KeywordRepeat,
    /// WordDelimiterFilter(input, charTypeTable, flags, protWords)
    WordDelimiter(Arc<crate::word_delimiter::WordDelimiterConfig>),
    /// WordDelimiterGraphFilter(input, adjustInternalOffsets, charTypeTable,
    /// flags, protWords)
    WordDelimiterGraph(Arc<crate::word_delimiter::WordDelimiterConfig>),
    /// DictionaryCompoundWordTokenFilter(input, dictionary, ...)
    DictionaryCompound { dictionary: Arc<CharArraySet>, config: crate::compound::CompoundConfig },
    /// A filter defined outside Lucene (an Elasticsearch one)
    Extension(Extension),
}

/// A token filter defined outside this crate: Elasticsearch's own filters
/// (unique, and the ones over other filters) plug in here.
pub trait StreamFilter: Send + Sync + std::fmt::Debug {
    /// The filter over the stream of the stage before it.
    fn apply(&self, input: Analyzed) -> Analyzed;

    /// The filter's configuration: two filters of equal keys are the same
    /// (a factory's sharingKey).
    fn sharing_key(&self) -> String;

    /// The filter reads a token after the current one before it is done
    /// with the current one (TokenFilter::reads_ahead).
    fn reads_ahead(&self) -> bool {
        false
    }

    /// The filter adds a KeywordAttribute to the stream
    /// (TokenFilter::adds_keyword_attribute).
    fn adds_keyword_attribute(&self) -> bool {
        false
    }

    /// The filter adds a PayloadAttribute to the stream, which the
    /// stream's attributes then report.
    fn adds_payload_attribute(&self) -> bool {
        false
    }
}

/// A StreamFilter in a chain.
#[derive(Clone, Debug)]
pub struct Extension(pub Arc<dyn StreamFilter>);

impl PartialEq for Extension {
    fn eq(&self, other: &Extension) -> bool {
        self.0.sharing_key() == other.0.sharing_key()
    }
}

impl Eq for Extension {}

impl TokenFilter {
    /// The filter adds a KeywordAttribute to the stream
    /// (SetKeywordMarkerFilter, PorterStemFilter, TruncateTokenFilter and
    /// the Hindi and Bengali normalization filters do), which the stream's
    /// attributes then report.
    pub fn adds_keyword_attribute(&self) -> bool {
        matches!(
            self,
            TokenFilter::KeywordMarker { .. }
                | TokenFilter::PorterStem
                | TokenFilter::Snowball(_)
                | TokenFilter::StemmerOverride(_)
                | TokenFilter::Stem(_)
                | TokenFilter::KeywordRepeat
                | TokenFilter::WordDelimiter(_)
                | TokenFilter::WordDelimiterGraph(_)
                | TokenFilter::Truncate { .. }
                | TokenFilter::HindiNormalization
                | TokenFilter::BengaliNormalization
                | TokenFilter::KoreanNumber
        ) || matches!(self, TokenFilter::Extension(e) if e.0.adds_keyword_attribute())
    }

    /// The filter adds a PayloadAttribute to the stream
    /// (DelimitedPayloadTokenFilter does).
    pub fn adds_payload_attribute(&self) -> bool {
        matches!(self, TokenFilter::Extension(e) if e.0.adds_payload_attribute())
    }

    /// The filter adds nori's PartOfSpeechAttribute to the stream
    /// (KoreanPartOfSpeechStopFilter does).
    pub fn adds_part_of_speech_attribute(&self) -> bool {
        matches!(self, TokenFilter::KoreanPartOfSpeechStop { .. })
    }

    /// The filter adds nori's ReadingAttribute to the stream
    /// (KoreanReadingFormFilter does).
    pub fn adds_reading_attribute(&self) -> bool {
        matches!(self, TokenFilter::KoreanReadingForm)
    }

    /// The filter reads the tokens after the current one before it has
    /// emitted all of the current one's (a lookahead: shingles, grams of
    /// adjacent tokens, synonyms that may span tokens, filters that
    /// consume the stream or reorder a graph), which a
    /// ConditionalTokenFilter's condition can observe
    /// (conditional::conditional_filter).
    pub fn reads_ahead(&self) -> bool {
        match self {
            TokenFilter::Synonym { .. }
            | TokenFilter::SynonymGraph { .. }
            | TokenFilter::Shingle(_)
            | TokenFilter::FixedShingle { .. }
            | TokenFilter::Fingerprint { .. }
            | TokenFilter::MinHash { .. }
            | TokenFilter::CjkBigram { .. }
            | TokenFilter::CommonGrams { .. }
            | TokenFilter::FlattenGraph => true,
            TokenFilter::Extension(Extension(filter)) => filter.reads_ahead(),
            _ => false,
        }
    }

    /// The filter over the stream of the stage before it.
    pub fn apply(&self, input: Analyzed) -> Analyzed {
        match self {
            TokenFilter::LowerCase => map_terms(input, |t| t.chars().map(java_to_lower).collect()),
            TokenFilter::UpperCase => map_terms(input, |t| t.chars().map(java_to_upper).collect()),
            TokenFilter::Trim => map_terms(input, trim),
            TokenFilter::AsciiFolding { preserve_original } => ascii_folding(input, *preserve_original),
            TokenFilter::Stop { stop_words } => filters::filtering(input, |t| !stop_words.contains(&t.term)),
            TokenFilter::Synonym { map } => synonym_filter(input, map),
            TokenFilter::SynonymGraph { map } => synonym_graph_filter(input, map),
            TokenFilter::EdgeNGram { min_gram, max_gram, preserve_original } => {
                crate::ngram::edge_ngram_filter(input, *min_gram, *max_gram, *preserve_original)
            }
            TokenFilter::NGram { min_gram, max_gram, preserve_original } => {
                crate::ngram::ngram_filter(input, *min_gram, *max_gram, *preserve_original)
            }
            TokenFilter::Reverse => crate::ngram::reverse_filter(input),
            TokenFilter::KoreanPartOfSpeechStop { stop_tags } => crate::nori::part_of_speech_stop_filter(input, stop_tags),
            TokenFilter::KoreanReadingForm => crate::nori::reading_form_filter(input),
            TokenFilter::KoreanNumber => crate::nori::number_filter(input),
            TokenFilter::PorterStem => crate::en::porter_stem_filter(input),
            TokenFilter::EnglishPossessive => crate::en::english_possessive_filter(input),
            TokenFilter::Shingle(config) => crate::shingle::shingle_filter(input, config),
            TokenFilter::FixedShingle { shingle_size, separator, filler } => {
                crate::fixed_shingle::fixed_shingle_filter(&input, *shingle_size, separator, filler)
            }
            TokenFilter::Apostrophe => filters::apostrophe(input),
            TokenFilter::Classic => filters::classic(input),
            TokenFilter::Snowball(class) => filters::snowball(input, class),
            TokenFilter::Elision { articles } => filters::elision(input, articles),
            TokenFilter::Length { min, max } => filters::length(input, *min, *max),
            TokenFilter::Truncate { length } => filters::truncate(input, *length),
            TokenFilter::Limit { max_token_count, consume_all } => filters::limit(input, *max_token_count, *consume_all),
            TokenFilter::KeepWords { words } => filters::keep_words(input, words),
            TokenFilter::KeepTypes { types, use_white_list } => filters::keep_types(input, types, *use_white_list),
            TokenFilter::DecimalDigit => filters::decimal_digit(input),
            TokenFilter::Fingerprint { max_output_size, separator } => filters::fingerprint(input, *max_output_size, *separator),
            TokenFilter::RemoveDuplicates => filters::remove_duplicates(input),
            TokenFilter::CjkWidth => filters::cjk_width(input),
            TokenFilter::ScandinavianFolding => filters::scandinavian_folding(input),
            TokenFilter::ScandinavianNormalization => filters::scandinavian_normalization(input),
            TokenFilter::GermanNormalization => filters::german_normalization(input),
            TokenFilter::PatternReplace { pattern, replacement, all } => {
                filters::pattern_replace(input, &pattern.0, replacement, *all)
            }
            TokenFilter::PatternCapture { patterns, preserve_original } => {
                filters::pattern_capture(input, patterns, *preserve_original)
            }
            TokenFilter::ArabicNormalization => normalizers::arabic_normalization(input),
            TokenFilter::PersianNormalization => normalizers::persian_normalization(input),
            TokenFilter::SoraniNormalization => normalizers::sorani_normalization(input),
            TokenFilter::HindiNormalization => normalizers::hindi_normalization(input),
            TokenFilter::BengaliNormalization => normalizers::bengali_normalization(input),
            TokenFilter::IndicNormalization => normalizers::indic_normalization(input),
            TokenFilter::SerbianNormalization => normalizers::serbian_normalization(input),
            TokenFilter::IrishLowerCase => language::irish_lower_case(input),
            TokenFilter::TurkishLowerCase => language::turkish_lower_case(input),
            TokenFilter::GreekLowerCase => language::greek_lower_case(input),
            TokenFilter::RomanianNormalization => language::romanian_normalization(input),
            TokenFilter::StemmerOverride(map) => language::stemmer_override(input, map),
            TokenFilter::Stem(stemmer) => crate::stemmers::stem_filter(input, *stemmer),
            TokenFilter::MinHash { hash_count, bucket_count, hash_set_size, with_rotation } => {
                crate::min_hash::min_hash_filter(input, *hash_count, *bucket_count, *hash_set_size, *with_rotation)
            }
            TokenFilter::CjkBigram { flags, output_unigrams } => {
                crate::cjk::cjk_bigram_filter(input, *flags, *output_unigrams)
            }
            TokenFilter::CommonGrams { words, query_mode } => {
                let grams = crate::common_grams::common_grams_filter(input, words);
                if *query_mode {
                    crate::common_grams::common_grams_query_filter(grams)
                } else {
                    grams
                }
            }
            TokenFilter::FlattenGraph => crate::flatten_graph::flatten_graph_filter(input),
            TokenFilter::KeywordRepeat => filters::keyword_repeat(input),
            TokenFilter::WordDelimiter(config) => crate::word_delimiter::word_delimiter_filter(input, config),
            TokenFilter::WordDelimiterGraph(config) => crate::word_delimiter::word_delimiter_graph_filter(input, config),
            TokenFilter::DictionaryCompound { dictionary, config } => {
                crate::compound::dictionary_compound_filter(input, dictionary, config)
            }
            TokenFilter::Extension(Extension(filter)) => filter.apply(input),
            TokenFilter::KeywordMarker { keywords } => {
                let mut input = input;
                for t in &mut input.tokens {
                    if keywords.contains(&t.term) {
                        t.keyword = true;
                    }
                }
                input
            }
        }
    }
}

fn map_terms(mut input: Analyzed, f: impl Fn(&str) -> String) -> Analyzed {
    for t in &mut input.tokens {
        t.term = f(&t.term);
    }
    input
}

/// TrimFilter: Character.isWhitespace chars (UTF-16 units: a surrogate is
/// never whitespace) are cut from both ends; an all-whitespace term
/// becomes empty. Offsets are kept.
fn trim(term: &str) -> String {
    term.trim_matches(|c: char| (c as u32) < 0x10000 && java_is_whitespace(c)).to_string()
}

/// ASCIIFoldingFilter.foldToASCII: each UTF-16 char the switch names is
/// replaced by its ASCII text, any other kept (a supplementary char's
/// surrogates included).
pub fn fold_to_ascii(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for c in term.chars() {
        let folded = (c as u32) < 0x10000 && (c as u32) >= 0x80;
        match folded.then(|| FOLDING.binary_search_by_key(&(c as u16), |&(k, _)| k).ok()).flatten() {
            Some(i) => out.push_str(FOLDING[i].1),
            None => out.push(c),
        }
    }
    out
}

/// ASCIIFoldingFilter: the folded token; with preserveOriginal, a token
/// that folding changes is followed by the original, at the same position
/// (increment 0).
fn ascii_folding(input: Analyzed, preserve_original: bool) -> Analyzed {
    let mut tokens = Vec::with_capacity(input.tokens.len());
    for t in input.tokens {
        // a term of ASCII chars only is passed through as is
        if t.term.is_ascii() {
            tokens.push(t);
            continue;
        }
        let folded = fold_to_ascii(&t.term);
        if preserve_original && folded != t.term {
            let mut original = t.clone();
            original.position_increment = 0;
            tokens.push(crate::standard::Token { term: folded, ..t });
            tokens.push(original);
        } else {
            tokens.push(crate::standard::Token { term: folded, ..t });
        }
    }
    Analyzed { tokens, ..input }
}

/// Char filters, a tokenizer and its token filters (an Analyzer's
/// initReader and TokenStreamComponents).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    pub char_filters: Vec<CharFilter>,
    pub tokenizer: Tokenizer,
    pub filters: Vec<TokenFilter>,
}

impl Chain {
    /// A tokenizer and its token filters, with no char filter.
    pub fn new(tokenizer: Tokenizer, filters: Vec<TokenFilter>) -> Chain {
        Chain { char_filters: Vec::new(), tokenizer, filters }
    }

    /// The chain's tokens for a value.
    pub fn analyze(&self, text: &str) -> Analyzed {
        self.analyze_filtered(&self.filter_chars(text), self.filters.len())
    }

    /// The value through the char filters.
    pub fn filter_chars(&self, text: &str) -> Filtered {
        Filtered::new(&self.char_filters, text)
    }

    /// The tokenizer over a filtered value, its offsets corrected to the
    /// original value's (Tokenizer.correctOffset, end()'s final offset
    /// too), then the first `filters` token filters.
    pub fn analyze_filtered(&self, filtered: &Filtered, filters: usize) -> Analyzed {
        let mut stream = self.tokenizer.tokenize(&filtered.text);
        if !self.char_filters.is_empty() {
            for t in &mut stream.tokens {
                t.start_offset = filtered.correct_offset(t.start_offset);
                t.end_offset = filtered.correct_offset(t.end_offset);
            }
            stream.final_offset = filtered.correct_offset(stream.final_offset);
        }
        self.filters[..filters].iter().fold(stream, |stream, f| f.apply(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(a: &Analyzed) -> Vec<(&str, u32)> {
        a.tokens.iter().map(|t| (t.term.as_str(), t.position_increment)).collect()
    }

    #[test]
    fn folding_follows_the_switch() {
        assert_eq!(fold_to_ascii("Àçßǅﬃ½⑽x😀"), "AcssDzffi½(10)x😀");
        let chain = Chain { char_filters: Vec::new(), tokenizer: Tokenizer::Whitespace { max_token_length: 255 }, filters: vec![
            TokenFilter::AsciiFolding { preserve_original: true },
        ] };
        let a = chain.analyze("café cafe");
        assert_eq!(terms(&a), vec![("cafe", 1), ("café", 0), ("cafe", 1)]);
        assert_eq!((a.tokens[1].start_offset, a.tokens[1].end_offset), (0, 4));
    }

    #[test]
    fn case_filters_map_code_points_one_to_one() {
        let chain = Chain { char_filters: Vec::new(), tokenizer: Tokenizer::Keyword { buffer_size: 256 }, filters: vec![TokenFilter::UpperCase] };
        // ß and ŉ have no simple uppercase; ᾀ maps to ᾈ
        assert_eq!(chain.analyze("straße ŉ ᾀ").tokens[0].term, "STRAßE ŉ ᾈ");
        let chain = Chain { char_filters: Vec::new(), tokenizer: Tokenizer::Keyword { buffer_size: 256 }, filters: vec![TokenFilter::LowerCase] };
        assert_eq!(chain.analyze("İSTANBUL").tokens[0].term, "istanbul");
    }

    #[test]
    fn stop_words_pass_their_positions_on() {
        let words = Arc::new(CharArraySet::new(["The", "of"], true));
        let chain = Chain {
            char_filters: Vec::new(),
            tokenizer: Tokenizer::Standard { max_token_length: 255 },
            filters: vec![TokenFilter::Stop { stop_words: words }, TokenFilter::Trim],
        };
        let a = chain.analyze("the Lord OF the rings the");
        assert_eq!(terms(&a), vec![("Lord", 2), ("rings", 3)]);
        assert_eq!(a.final_position_increment, 1);
        let exact = CharArraySet::new(["The"], false);
        assert!(exact.contains("The") && !exact.contains("the"));
    }

    #[test]
    fn trim_cuts_java_whitespace() {
        assert_eq!(trim(" \u{2003}a b\t"), "a b");
        assert_eq!(trim("   "), "");
        assert_eq!(trim("\u{a0}a"), "\u{a0}a");
    }

    #[test]
    fn tokenizer_bounds_are_checked() {
        assert_eq!(Tokenizer::Standard { max_token_length: -1 }.validate().unwrap_err(), "maxTokenLength must be greater than zero");
        assert_eq!(
            Tokenizer::Keyword { buffer_size: 0 }.validate().unwrap_err(),
            "maxTokenLen must be greater than 0 and less than 1048576 passed: 0"
        );
        assert!(Tokenizer::Whitespace { max_token_length: 1048576 }.validate().is_ok());
        assert!(Tokenizer::Whitespace { max_token_length: 1048577 }.validate().is_err());
        let a = Tokenizer::Whitespace { max_token_length: 3 }.tokenize("abcdefg h");
        assert_eq!(terms(&a), vec![("abc", 1), ("def", 1), ("g", 1), ("h", 1)]);
    }
}
