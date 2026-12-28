// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/analysis-smartcn/src/main/java/org/elasticsearch/plugin/analysis/smartcn/AnalysisSmartChinesePlugin.java
//   plugins/analysis-smartcn/src/main/java/org/elasticsearch/plugin/analysis/smartcn/SmartChineseAnalyzerProvider.java
//   plugins/analysis-smartcn/src/main/java/org/elasticsearch/plugin/analysis/smartcn/SmartChineseTokenizerTokenizerFactory.java
//   plugins/analysis-smartcn/src/main/java/org/elasticsearch/plugin/analysis/smartcn/SmartChineseStopTokenFilterFactory.java
//   plugins/analysis-smartcn/src/main/java/org/elasticsearch/plugin/analysis/smartcn/SmartChineseNoOpTokenFilterFactory.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! The analysis-smartcn plugin's components: the `smartcn` analyzer, the
//! `smartcn_tokenizer` tokenizer (and its old alias `smartcn_sentence`),
//! and the `smartcn_stop` and no-op `smartcn_word` token filters, over
//! Lucene's smartcn module (core-analysis-lucene). None needs settings.

use std::sync::Arc;

use core_analysis_lucene::chain::{Chain, CharArraySet, TokenFilter, Tokenizer};
use core_analysis_lucene::{smartcn, Analyzer};

use super::{
    get_as_boolean, parse_words_named, AnalysisError, AnalysisPlugin, ComponentSettings, NamedAnalyzer,
    TokenFilterFactory, TokenizerFactory,
};

/// AnalysisSmartChinesePlugin's registrations.
pub static PLUGIN: AnalysisPlugin = AnalysisPlugin {
    analyzers: &["smartcn"],
    tokenizers: &["smartcn_tokenizer", "smartcn_sentence"],
    filters: &["smartcn_stop", "smartcn_word"],
    analyzer,
    tokenizer,
    filter,
};

/// Registers the plugin's components (the node found it installed).
pub fn install() {
    super::install_plugin(&PLUGIN);
}

fn default_stop_set() -> CharArraySet {
    CharArraySet::new(smartcn::default_stop_words().iter().copied(), false)
}

/// SmartChineseAnalyzerProvider: SmartChineseAnalyzer with its default
/// stop words, whatever the settings (HMMChineseTokenizer, PorterStemFilter,
/// StopFilter; normalize lowercases).
fn analyzer(_kind: &str, name: &str, _s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    let chain = Chain::new(
        Tokenizer::SmartChinese,
        vec![TokenFilter::PorterStem, TokenFilter::Stop { stop_words: Arc::new(default_stop_set()) }],
    );
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), vec![TokenFilter::LowerCase]))
}

/// SmartChineseTokenizerTokenizerFactory, under both names.
fn tokenizer(_kind: &str, name: &str, _s: &ComponentSettings) -> Result<TokenizerFactory, AnalysisError> {
    Ok(TokenizerFactory { name: name.into(), tokenizer: Ok(Tokenizer::SmartChinese) })
}

fn filter(kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenFilterFactory, AnalysisError> {
    match kind {
        // SmartChineseStopTokenFilterFactory: Analysis.parseWords with
        // `_smartcn_` its one named set
        "smartcn_stop" => {
            let ignore_case = get_as_boolean(s, "ignore_case", false)?;
            let remove_trailing = get_as_boolean(s, "remove_trailing", true)?;
            let named: &[(&str, &[&str])] = &[("_smartcn_", smartcn::default_stop_words())];
            let stop_words = parse_words_named(s, "stopwords", named, ignore_case)?.unwrap_or_else(default_stop_set);
            if !remove_trailing {
                // SuggestStopFilter, as the stop filter's
                return Err(AnalysisError::NotSupported("[remove_trailing] set to [false] is not supported yet".into()));
            }
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::Stop { stop_words: Arc::new(stop_words) }], false))
        }
        // SmartChineseNoOpTokenFilterFactory: the stream as it is
        "smartcn_word" => Ok(TokenFilterFactory::plain(name, Vec::new(), false)),
        _ => unreachable!("a smartcn filter type"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components() {
        install();
        let a = analyzer("smartcn", "smartcn", &ComponentSettings::new()).unwrap();
        let terms: Vec<String> = a.analyzer.analyze("我购买了道具和服装。").tokens.into_iter().map(|t| t.term).collect();
        assert_eq!(terms, ["我", "购买", "了", "道具", "和", "服装"]);
        assert_eq!(tokenizer("smartcn_sentence", "t", &ComponentSettings::new()).unwrap().create().unwrap(), Tokenizer::SmartChinese);
        assert!(super::super::plugin_of(super::super::Component::Filter, "smartcn_word").is_some());
    }
}
