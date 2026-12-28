// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/analysis/ (package layout; AnalyzerWrapper.java: Analyzer::Wrapped)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/core/ (core.rs)
//   lucene/suggest/src/java/org/apache/lucene/search/spell/ (string_distance.rs)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/synonym/ (synonym.rs)
//   lucene/core/src/java/org/apache/lucene/util/graph/ (graph.rs)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/en/ (en.rs)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/{ngram,reverse}/ (ngram.rs)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/shingle/ (shingle.rs, fixed_shingle.rs)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene text analysis. Tokens carry Lucene's observable attributes: term
// text, UTF-16 start/end offsets, position increment and type.

mod ascii_folding_table;
pub mod chain;
pub mod cjk;
pub mod common_grams;
pub mod conditional;
pub mod compound;
pub mod char_filter;
pub mod concatenate_graph;
pub mod core;
pub mod en;
pub mod filters;
pub mod flatten_graph;
pub mod fixed_shingle;
pub mod graph;
pub mod html_strip;
mod jflex;
mod java_char_tables;
pub mod language;
pub mod min_hash;
pub mod morph;
pub mod ngram;
pub mod nori;
pub mod nori_dict;
pub mod normalizers;
pub mod payloads;
pub mod shingle;
pub mod smartcn;
pub mod snowball;
pub mod standard;
pub mod stemmers;
pub mod stopwords;
mod standard_tables;
pub mod string_distance;
pub mod synonym;
pub mod tokenizers;
pub mod word_delimiter;

pub use standard::{standard_analyze, Analyzed, StandardTokenizer, Token, TokenType};

/// The Lucene analyzers Elasticsearch pre-builds (PreBuiltAnalyzers) that
/// are ported, each with its pre-built configuration, and the analyzers an
/// index configures as a chain of components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Analyzer {
    /// StandardAnalyzer(CharArraySet.EMPTY_SET): no stop words, max token
    /// length 255
    Standard,
    /// KeywordAnalyzer
    Keyword,
    /// WhitespaceAnalyzer
    Whitespace,
    /// SimpleAnalyzer
    Simple,
    /// StopAnalyzer(EnglishAnalyzer.ENGLISH_STOP_WORDS_SET)
    Stop,
    /// a tokenizer and its token filters
    Chain(std::sync::Arc<chain::Chain>),
    /// AnalyzerWrapper: the wrapped analyzer's stream through more token
    /// filters (wrapComponents)
    Wrapped(std::sync::Arc<Analyzer>, std::sync::Arc<Vec<chain::TokenFilter>>),
    /// AnalyzerWrapper whose wrapComponents gives the wrapped analyzer's
    /// components a source of its own: what the tokenizer reads, and the
    /// stream after the wrapped filters, are the wrapper's
    Components(std::sync::Arc<Analyzer>, ComponentsWrapperRef),
}

/// AnalyzerWrapper.wrapComponents with new TokenStreamComponents: given
/// the value as the wrapped analyzer's char filters left it
/// (AnalyzerWrapper.initReader delegates to the wrapped analyzer), the
/// wrapper decides what the wrapped tokenizer and filters analyze and
/// what becomes of their tokens.
pub trait ComponentsWrapper: std::fmt::Debug + Send + Sync {
    /// The wrapper's kind, which also decides equality of two wrappers.
    fn name(&self) -> &str;

    /// The tokens of a value through the wrapper's components.
    fn analyze(&self, wrapped: &Analyzer, filtered: &char_filter::Filtered) -> Analyzed;
}

/// A shared ComponentsWrapper, equal to another of the same name.
#[derive(Clone, Debug)]
pub struct ComponentsWrapperRef(pub std::sync::Arc<dyn ComponentsWrapper>);

impl PartialEq for ComponentsWrapperRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.name() == other.0.name()
    }
}

impl Eq for ComponentsWrapperRef {}

impl Analyzer {
    /// The wrapped analyzer's tokenizer and filters over a text that no
    /// char filter reads: TokenStreamComponents.getSource().accept(new
    /// StringReader(text)) sets the tokenizer's reader directly, so no
    /// offset is corrected.
    pub fn analyze_unfiltered(&self, text: &str) -> Analyzed {
        self.analyze_filtered(&char_filter::Filtered::new(&[], text))
    }
}

impl Analyzer {
    /// The value through the analyzer's char filters (initReader).
    pub fn filter_chars(&self, text: &str) -> char_filter::Filtered {
        match self {
            Analyzer::Chain(chain) => chain.filter_chars(text),
            Analyzer::Wrapped(inner, _) | Analyzer::Components(inner, _) => inner.filter_chars(text),
            _ => char_filter::Filtered::new(&[], text),
        }
    }

    /// The tokens of a value already through filter_chars.
    pub fn analyze_filtered(&self, filtered: &char_filter::Filtered) -> Analyzed {
        match self {
            Analyzer::Chain(chain) => chain.analyze_filtered(filtered, chain.filters.len()),
            Analyzer::Wrapped(inner, filters) => {
                filters.iter().fold(inner.analyze_filtered(filtered), |stream, f| f.apply(stream))
            }
            Analyzer::Components(inner, wrapper) => wrapper.0.analyze(inner, filtered),
            // no char filter: the filtered text is the value
            other => other.analyze(&filtered.text),
        }
    }

    pub fn analyze(&self, text: &str) -> Analyzed {
        match self {
            Analyzer::Standard => standard_analyze(text, standard::DEFAULT_MAX_TOKEN_LENGTH, &|_| false)
                .expect("the default max token length is valid"),
            Analyzer::Keyword => core::keyword_analyze(text),
            Analyzer::Whitespace => core::whitespace_analyze(text),
            Analyzer::Simple => core::simple_analyze(text),
            Analyzer::Stop => core::stop_analyze(text, core::ENGLISH_STOP_WORDS),
            Analyzer::Chain(chain) => chain.analyze(text),
            Analyzer::Wrapped(inner, filters) => filters.iter().fold(inner.analyze(text), |stream, f| f.apply(stream)),
            Analyzer::Components(inner, wrapper) => wrapper.0.analyze(inner, &inner.filter_chars(text)),
        }
    }
}
