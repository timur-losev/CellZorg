// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/{AnalysisPredicateScript,
//     ScriptedConditionTokenFilterFactory,PredicateTokenFilterScriptFactory}.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The scripted token filters of analysis-common: predicate_token_filter
// (a FilteringTokenFilter that keeps the tokens an analysis script
// accepts) and condition (a ConditionalTokenFilter whose script picks the
// tokens its filters run on). The scripts are AnalysisPredicateScripts,
// compiled where the node's script service is (es-rest registers the
// compiler with set_script_compiler); this crate only runs them.
//
// A script that fails while a stream is analyzed throws out of
// incrementToken in Elasticsearch, failing the whole analysis. Filters
// here return their stream, so the failure is recorded for the thread
// (record_failure) and the filter stops accepting; whoever analyzed takes
// it (take_failure) and fails as Elasticsearch would.
//
// JVM artifact: the Token view over the stream's attribute source. Here
// the script is handed each token and its position.

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use core_analysis_lucene::chain::{StreamFilter, TokenFilter};
use core_analysis_lucene::conditional::conditional_filter;
use core_analysis_lucene::filters::filtering;
use core_analysis_lucene::standard::{Analyzed, Token};

use crate::analysis::{AnalysisError, ComponentSettings};

/// An AnalysisPredicateScript, compiled (its factory's newInstance).
pub trait TokenPredicate: Send + Sync + std::fmt::Debug {
    /// execute(token): the token, and its position (Token.getPosition:
    /// the increments of the stream's tokens so far, from -1)
    fn test(&self, token: &Token, position: i32) -> Result<bool, AnalysisError>;
}

/// ScriptService.compile of a scripted filter's `script` settings
/// (Settings.getAsSettings("script"), its keys without the prefix) in the
/// analysis context, with the filter's name for Script.parse's errors;
/// refusing stored scripts as the factories do.
pub type ScriptCompiler = fn(script: &ComponentSettings, filter: &str) -> Result<Arc<dyn TokenPredicate>, AnalysisError>;

static COMPILER: OnceLock<ScriptCompiler> = OnceLock::new();

/// The node's analysis script compiler (set once, when the node starts).
pub fn set_script_compiler(compiler: ScriptCompiler) {
    let _ = COMPILER.set(compiler);
}

/// The script of a scripted filter, compiled; without a script service
/// (a node that registered none) the filter is not supported.
pub(crate) fn compile(script: &ComponentSettings, filter: &str, kind: &str) -> Result<Arc<dyn TokenPredicate>, AnalysisError> {
    match COMPILER.get() {
        Some(compile) => compile(script, filter),
        None => Err(AnalysisError::NotSupported(format!("the [{kind}] token filter is not supported without a script service"))),
    }
}

thread_local! {
    /// the first script failure of the analysis on this thread
    static FAILURE: RefCell<Option<AnalysisError>> = const { RefCell::new(None) };
}

/// A script failed while a stream was analyzed: the first failure is kept.
pub fn record_failure(e: AnalysisError) {
    FAILURE.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            *f = Some(e);
        }
    });
}

/// The script failure of the analysis on this thread since the last take,
/// cleared.
pub fn take_failure() -> Option<AnalysisError> {
    FAILURE.with(|f| f.borrow_mut().take())
}

fn failed() -> bool {
    FAILURE.with(|f| f.borrow().is_some())
}

/// The script's verdict on each token of the stream, positions counted as
/// Token.updatePosition does; after a failure no token is accepted.
fn verdicts(script: &dyn TokenPredicate, tokens: &[Token]) -> Vec<bool> {
    let mut position: i32 = -1;
    tokens
        .iter()
        .map(|t| {
            position = position.wrapping_add(t.position_increment as i32);
            if failed() {
                return false;
            }
            match script.test(t, position) {
                Ok(accept) => accept,
                Err(e) => {
                    record_failure(e);
                    false
                }
            }
        })
        .collect()
}

/// PredicateTokenFilterScriptFactory's ScriptFilteringTokenFilter: the
/// tokens the script accepts (a FilteringTokenFilter: the positions of
/// the others carried on).
#[derive(Debug)]
pub struct ScriptFilter {
    pub script: Arc<dyn TokenPredicate>,
}

impl StreamFilter for ScriptFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        let keep = verdicts(&*self.script, &input.tokens);
        let mut keep = keep.into_iter();
        filtering(input, |_| keep.next().unwrap_or(false))
    }

    fn sharing_key(&self) -> String {
        format!("predicate_token_filter {:p}", Arc::as_ptr(&self.script))
    }

    fn adds_keyword_attribute(&self) -> bool {
        // AnalysisPredicateScript.Token reads the stream's KeywordAttribute
        true
    }
}

/// ScriptedConditionTokenFilterFactory's ScriptedConditionTokenFilter:
/// the filters run on the tokens the script accepts (a
/// ConditionalTokenFilter).
#[derive(Debug)]
pub struct ConditionFilter {
    pub script: Arc<dyn TokenPredicate>,
    pub filters: Vec<TokenFilter>,
}

impl StreamFilter for ConditionFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        let selected = verdicts(&*self.script, &input.tokens);
        conditional_filter(input, &selected, |run| self.filters.iter().fold(run, |run, f| f.apply(run))).0
    }

    fn sharing_key(&self) -> String {
        format!("condition {:p} {:?}", Arc::as_ptr(&self.script), self.filters)
    }

    fn reads_ahead(&self) -> bool {
        // a token is read when its turn comes; the filters may read ahead
        self.filters.iter().any(TokenFilter::reads_ahead)
    }

    fn adds_keyword_attribute(&self) -> bool {
        // the script's Token reads the KeywordAttribute
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_analysis_lucene::core::whitespace_analyze;

    /// a script keeping tokens longer than `min` from position `from`, or
    /// failing on the term `fail`
    #[derive(Debug)]
    struct Longer {
        min: usize,
        from: i32,
    }

    impl TokenPredicate for Longer {
        fn test(&self, token: &Token, position: i32) -> Result<bool, AnalysisError> {
            if token.term == "fail" {
                return Err(AnalysisError::IllegalArgument("failed".into()));
            }
            Ok(token.term.chars().count() > self.min && position >= self.from)
        }
    }

    fn terms(a: &Analyzed) -> Vec<(String, u32)> {
        a.tokens.iter().map(|t| (t.term.clone(), t.position_increment)).collect()
    }

    // 60_analysis_scripting: script_filter and script_filter_position
    #[test]
    fn keeps_the_tokens_the_script_accepts() {
        let filter = ScriptFilter { script: Arc::new(Longer { min: 5, from: 0 }) };
        let out = filter.apply(whitespace_analyze("Vorsprung Durch Technik"));
        assert_eq!(terms(&out), [("Vorsprung".to_string(), 1), ("Technik".to_string(), 2)]);
        let filter = ScriptFilter { script: Arc::new(Longer { min: 0, from: 4 }) };
        let out = filter.apply(whitespace_analyze("a b c d e f g h"));
        assert_eq!(out.tokens.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), ["e", "f", "g", "h"]);
        assert_eq!(out.tokens[0].position_increment, 5);
    }

    // 60_analysis_scripting: condition
    #[test]
    fn runs_the_filters_on_the_tokens_the_script_accepts() {
        let filter = ConditionFilter { script: Arc::new(Longer { min: 5, from: 0 }), filters: vec![TokenFilter::LowerCase] };
        let out = filter.apply(whitespace_analyze("Vorsprung Durch Technik"));
        assert_eq!(out.tokens.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), ["vorsprung", "Durch", "technik"]);
    }

    // a failing script is recorded once for the thread and taken
    #[test]
    fn records_a_failure() {
        let _ = take_failure();
        let filter = ScriptFilter { script: Arc::new(Longer { min: 0, from: 0 }) };
        let out = filter.apply(whitespace_analyze("ab fail cd"));
        assert_eq!(out.tokens.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(), ["ab"]);
        assert_eq!(take_failure(), Some(AnalysisError::IllegalArgument("failed".into())));
        assert_eq!(take_failure(), None);
    }
}
