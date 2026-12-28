// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/AnalysisNoriPlugin.java
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/NoriAnalyzerProvider.java
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/NoriTokenizerFactory.java
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/NoriPartOfSpeechStopFilterFactory.java
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/NoriReadingFormFilterFactory.java
//   plugins/analysis-nori/src/main/java/org/elasticsearch/plugin/analysis/nori/NoriNumberFilterFactory.java
//   server/src/main/java/org/elasticsearch/index/analysis/Analysis.java (getWordList with its duplicate check)
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/util/CSVUtil.java (apache/lucene releases/lucene/10.5.2, Apache-2.0: parse)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port

//! The analysis-nori plugin's components: the `nori` analyzer, the
//! `nori_tokenizer` tokenizer, and the `nori_part_of_speech`,
//! `nori_readingform` and `nori_number` token filters, over Lucene's nori
//! module (core-analysis-lucene). Each works without settings too.

use std::collections::BTreeSet;
use std::sync::Arc;

use core_analysis_lucene::chain::{Chain, TokenFilter, Tokenizer};
use core_analysis_lucene::nori::{default_stop_tags, DecompoundMode, KoreanTokenizerConfig};
use core_analysis_lucene::nori_dict::{Tag, UserDictionary};
use core_analysis_lucene::Analyzer;

use super::{
    get, get_as_boolean, get_as_list, get_word_list, AnalysisError, AnalysisPlugin, ComponentSettings, NamedAnalyzer,
    TokenFilterFactory, TokenizerFactory,
};

/// AnalysisNoriPlugin's registrations.
pub static PLUGIN: AnalysisPlugin = AnalysisPlugin {
    analyzers: &["nori"],
    tokenizers: &["nori_tokenizer"],
    filters: &["nori_part_of_speech", "nori_readingform", "nori_number"],
    analyzer,
    tokenizer,
    filter,
};

/// Registers the plugin's components (the node found it installed).
pub fn install() {
    super::install_plugin(&PLUGIN);
}

const USER_DICT_PATH_OPTION: &str = "user_dictionary";
const USER_DICT_RULES_OPTION: &str = "user_dictionary_rules";
const LENIENT: &str = "lenient";

/// NoriTokenizerFactory.getMode: `decompound_mode`, DISCARD by default.
fn get_mode(s: &ComponentSettings) -> Result<DecompoundMode, AnalysisError> {
    let setting = get(s, "decompound_mode").map(|v| v.into_owned()).unwrap_or_else(|| "DISCARD".into());
    // DecompoundMode.valueOf(modeSetting.toUpperCase(Locale.ENGLISH))
    let upper = setting.to_uppercase();
    match upper.as_str() {
        "NONE" => Ok(DecompoundMode::None),
        "DISCARD" => Ok(DecompoundMode::Discard),
        "MIXED" => Ok(DecompoundMode::Mixed),
        _ => Err(AnalysisError::IllegalArgument(format!(
            "No enum constant org.apache.lucene.analysis.ko.KoreanTokenizer.DecompoundMode.{upper}"
        ))),
    }
}

/// CSVUtil.parse: the comma-separated values of a line (quoted values
/// unquoted, doubled quotes unescaped); none when its quotes are unbalanced.
fn csv_parse(line: &str) -> Vec<String> {
    fn un_quote_un_escape(original: &str) -> String {
        let mut result = original.to_string();
        if result.contains('"') {
            // ^"([^"]+)"$
            if original.len() > 2 && original.starts_with('"') && original.ends_with('"') {
                let inner = &original[1..original.len() - 1];
                if !inner.contains('"') {
                    result = inner.to_string();
                }
            }
            if result.contains("\"\"") {
                result = result.replace("\"\"", "\"");
            }
        }
        result
    }
    let mut inside_quote = false;
    let mut result = Vec::new();
    let mut quote_count = 0;
    let mut sb = String::new();
    for c in line.chars() {
        if c == '"' {
            inside_quote = !inside_quote;
            quote_count += 1;
        }
        if c == ',' && !inside_quote {
            result.push(un_quote_un_escape(&sb));
            sb.clear();
            continue;
        }
        sb.push(c);
    }
    result.push(sb);
    if quote_count % 2 != 0 {
        return Vec::new();
    }
    result
}

/// Analysis.deDuplicateRules: the rules but those whose first CSV value an
/// earlier rule had (comment lines kept); a duplicate fails unless lenient.
fn de_duplicate_rules(rules: Vec<String>, fail_on_duplicate: bool) -> Result<Vec<String>, AnalysisError> {
    let mut keys = BTreeSet::new();
    let mut deduplicated = Vec::with_capacity(rules.len());
    for (line_num, line) in rules.into_iter().enumerate() {
        if line.starts_with('#') {
            deduplicated.push(line);
            continue;
        }
        let Some(key) = csv_parse(&line).into_iter().next() else {
            // values[0] of an empty array
            return Err(AnalysisError::Rendered {
                kind: "array_index_out_of_bounds_exception".into(),
                reason: "Index 0 out of bounds for length 0".into(),
                status: 500,
                own_xcontent: None,
                java: true,
                null_reason: false,
                cause: None,
            });
        };
        if !keys.insert(key.clone()) {
            if fail_on_duplicate {
                return Err(AnalysisError::IllegalArgument(format!(
                    "Found duplicate term [{key}] in user dictionary at line [{}]",
                    line_num + 1
                )));
            }
            // logged as a warning: "Ignoring duplicate term ..."
        } else {
            deduplicated.push(line);
        }
    }
    Ok(deduplicated)
}

/// NoriTokenizerFactory.getUserDictionary: the rules of `user_dictionary`
/// (a file of the config directory, comments kept) or
/// `user_dictionary_rules`, duplicates checked (as for every index created
/// since 8.12), as a user dictionary; none without rules.
fn get_user_dictionary(s: &ComponentSettings) -> Result<Option<Arc<UserDictionary>>, AnalysisError> {
    if get(s, USER_DICT_PATH_OPTION).is_some() && get(s, USER_DICT_RULES_OPTION).is_some() {
        return Err(AnalysisError::IllegalArgument(format!(
            "It is not allowed to use [{USER_DICT_PATH_OPTION}] in conjunction with [{USER_DICT_RULES_OPTION}]"
        )));
    }
    // Analysis.getWordList(env, settings, path, list, lenient, false, true)
    let lenient = get_as_boolean(s, LENIENT, false)?;
    let rules = match get(s, USER_DICT_PATH_OPTION) {
        Some(path) => Some(crate::environment::word_list(USER_DICT_PATH_OPTION, &path, false)?),
        None if s.contains_key(USER_DICT_RULES_OPTION) => Some(get_as_list(s, USER_DICT_RULES_OPTION)),
        None => None,
    };
    let rules = match rules {
        Some(rules) if !rules.is_empty() => de_duplicate_rules(rules, !lenient)?,
        _ => return Ok(None),
    };
    if rules.is_empty() {
        return Ok(None);
    }
    let mut text = String::new();
    for line in &rules {
        text.push_str(line);
        text.push('\n');
    }
    UserDictionary::open(&text).map(|d| d.map(Arc::new)).map_err(AnalysisError::IllegalArgument)
}

/// NoriPartOfSpeechStopFilterFactory.resolvePOSList over `stoptags`, the
/// default stop tags without it.
fn stop_tags(s: &ComponentSettings) -> Result<BTreeSet<Tag>, AnalysisError> {
    match get_word_list(s, "stoptags")? {
        Some(tags) => tags.iter().map(|t| Tag::resolve(t).map_err(AnalysisError::IllegalArgument)).collect(),
        None => Ok(default_stop_tags()),
    }
}

/// NoriAnalyzerProvider: KoreanAnalyzer(userDictionary, mode, stopTags,
/// false): KoreanTokenizer (punctuation discarded),
/// KoreanPartOfSpeechStopFilter, KoreanReadingFormFilter, LowerCaseFilter;
/// normalize lowercases.
fn analyzer(_kind: &str, name: &str, s: &ComponentSettings) -> Result<NamedAnalyzer, AnalysisError> {
    let mode = get_mode(s)?;
    let user_dictionary = get_user_dictionary(s)?;
    let stop_tags = stop_tags(s)?;
    let tokenizer = Tokenizer::Korean(Arc::new(KoreanTokenizerConfig {
        user_dictionary,
        mode,
        output_unknown_unigrams: false,
        discard_punctuation: true,
    }));
    let chain = Chain::new(
        tokenizer,
        vec![
            TokenFilter::KoreanPartOfSpeechStop { stop_tags: Arc::new(stop_tags) },
            TokenFilter::KoreanReadingForm,
            TokenFilter::LowerCase,
        ],
    );
    Ok(NamedAnalyzer::built_in(name, Analyzer::Chain(Arc::new(chain)), vec![TokenFilter::LowerCase]))
}

/// NoriTokenizerFactory
fn tokenizer(_kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenizerFactory, AnalysisError> {
    let mode = get_mode(s)?;
    let user_dictionary = get_user_dictionary(s)?;
    let discard_punctuation = get_as_boolean(s, "discard_punctuation", true)?;
    let config = KoreanTokenizerConfig { user_dictionary, mode, output_unknown_unigrams: false, discard_punctuation };
    Ok(TokenizerFactory { name: name.into(), tokenizer: Ok(Tokenizer::Korean(Arc::new(config))) })
}

fn filter(kind: &str, name: &str, s: &ComponentSettings) -> Result<TokenFilterFactory, AnalysisError> {
    match kind {
        // NoriPartOfSpeechStopFilterFactory
        "nori_part_of_speech" => {
            let stop_tags = stop_tags(s)?;
            Ok(TokenFilterFactory::plain(name, vec![TokenFilter::KoreanPartOfSpeechStop { stop_tags: Arc::new(stop_tags) }], false))
        }
        // NoriReadingFormFilterFactory
        "nori_readingform" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::KoreanReadingForm], false)),
        // NoriNumberFilterFactory
        "nori_number" => Ok(TokenFilterFactory::plain(name, vec![TokenFilter::KoreanNumber], false)),
        _ => unreachable!("a nori filter type"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::index_metadata::SettingValue;

    fn settings(pairs: &[(&str, SettingValue)]) -> ComponentSettings {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn components() {
        install();
        let a = analyzer("nori", "nori", &ComponentSettings::new()).unwrap();
        let terms: Vec<String> = a.analyzer.analyze("뿌리가 깊은 나무").tokens.into_iter().map(|t| t.term).collect();
        assert_eq!(terms, ["뿌리", "깊", "나무"]);
        let err = tokenizer("nori_tokenizer", "t", &settings(&[("decompound_mode", SettingValue::Str("foo".into()))])).unwrap_err();
        assert_eq!(
            err,
            AnalysisError::IllegalArgument("No enum constant org.apache.lucene.analysis.ko.KoreanTokenizer.DecompoundMode.FOO".into())
        );
        let s = settings(&[
            ("user_dictionary", SettingValue::Str("dict.txt".into())),
            ("user_dictionary_rules", SettingValue::List(vec!["c++".into()])),
        ]);
        assert_eq!(
            tokenizer("nori_tokenizer", "t", &s).unwrap_err(),
            AnalysisError::IllegalArgument("It is not allowed to use [user_dictionary] in conjunction with [user_dictionary_rules]".into())
        );
        let dup = settings(&[("user_dictionary_rules", SettingValue::List(vec!["c++".into(), "세종".into(), "c++".into()]))]);
        assert_eq!(
            tokenizer("nori_tokenizer", "t", &dup).unwrap_err(),
            AnalysisError::IllegalArgument("Found duplicate term [c++] in user dictionary at line [3]".into())
        );
        let mut lenient = dup.clone();
        lenient.insert("lenient".into(), SettingValue::Str("true".into()));
        assert!(tokenizer("nori_tokenizer", "t", &lenient).is_ok());
        let bad = settings(&[("stoptags", SettingValue::List(vec!["NNG".into(), "xx".into()]))]);
        assert_eq!(
            filter("nori_part_of_speech", "f", &bad).unwrap_err(),
            AnalysisError::IllegalArgument("No enum constant org.apache.lucene.analysis.ko.POS.Tag.XX".into())
        );
    }

    #[test]
    fn csv() {
        assert_eq!(csv_parse("a,b"), ["a", "b"]);
        assert_eq!(csv_parse("\"a,b\",c"), ["a,b", "c"]);
        assert!(csv_parse("\"a").is_empty());
        assert_eq!(csv_parse("세종시 세종 시"), ["세종시 세종 시"]);
    }
}
