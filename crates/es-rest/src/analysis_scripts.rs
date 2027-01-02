// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/{
//     ScriptedConditionTokenFilterFactory,PredicateTokenFilterScriptFactory}.java
//     (the script compiled when the factory is made)
//   server/src/main/java/org/elasticsearch/script/Script.java (parse(Settings))
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The node's compiler of analysis scripts (AnalysisPredicateScript): the
// scripted token filters of es-data hand it their `script` settings.

use std::sync::Arc;

use core_analysis_lucene::standard::Token;
use es_data::analysis::{AnalysisError, ComponentSettings};
use es_data::analysis_scripts::TokenPredicate;
use es_index::errors::EsException;
use es_codec::index_metadata::SettingValue;
use serde_json::{Map, Value};

use crate::script::ScriptType;
use crate::script_score::script_exception;

/// Registers the compiler with the analysis of this node.
pub fn install() {
    es_data::analysis_scripts::set_script_compiler(compile);
}

/// Script.parse(Settings): the settings rendered as XContent (every value
/// a string, a dotted key an object), then parsed as a script; a stored
/// script refused; ScriptService.compile in the analysis context.
fn compile(script: &ComponentSettings, filter: &str) -> Result<Arc<dyn TokenPredicate>, AnalysisError> {
    // Script.parse reads no stored script, and a stored script is refused
    // here: parsed without the node's stored scripts (whose cluster state
    // an index being created may hold)
    let parsed = {
        let _scope = crate::script::StoredScriptsScope::enter(None);
        crate::script::parse_script_json(&structured(script)).map_err(rendered)?
    };
    if parsed.script_type == ScriptType::Stored {
        return Err(AnalysisError::IllegalArgument(format!("Cannot use stored scripts in tokenfilter [{filter}]")));
    }
    let lang = parsed.lang.as_deref().unwrap_or(crate::script::DEFAULT_SCRIPT_LANG);
    // the other engines of the default distribution know no analysis
    // context: ScriptService.compile wraps their refusal
    let refusal = match lang {
        "painless" => None,
        "expression" => Some("expression engine does not know how to handle script context [analysis]"),
        "mustache" => Some("mustache engine does not know how to handle context [analysis]"),
        other => return Err(AnalysisError::IllegalArgument(format!("script_lang not supported [{other}]"))),
    };
    if let Some(refusal) = refusal {
        return Err(rendered(
            EsException::new(
                "general_script_exception",
                format!("Failed to compile inline script [{}] using lang [{lang}]", parsed.id_or_code),
                400,
            )
            .with_cause(EsException::illegal_argument(refusal)),
        ));
    }
    let compiled = painless::compile(&parsed.id_or_code, &painless::analysis::analysis_context())
        .map_err(|e| rendered(script_exception(e)))?;
    // the factory's newInstance takes no params: a script reads none
    Ok(Arc::new(Predicate { compiled }))
}

/// Settings.toXContent: the flat keys as nested objects.
pub(crate) fn structured(settings: &ComponentSettings) -> Value {
    let mut root = Map::new();
    for (key, value) in settings {
        let value = match value {
            SettingValue::Str(s) => Value::String(s.clone()),
            SettingValue::List(l) => Value::Array(l.iter().cloned().map(Value::String).collect()),
        };
        let mut parts: Vec<&str> = key.split('.').collect();
        let last = parts.pop().unwrap_or_default();
        let mut map = &mut root;
        for part in parts {
            let entry = map.entry(part.to_string()).or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            let Value::Object(inner) = entry else { unreachable!() };
            map = inner;
        }
        map.entry(last.to_string()).or_insert(value);
    }
    Value::Object(root)
}

/// An exception of the node's services, carried through analysis.
pub(crate) fn rendered(e: EsException) -> AnalysisError {
    AnalysisError::Rendered {
        kind: e.error_type,
        reason: e.reason,
        status: e.status,
        own_xcontent: e.own_xcontent,
        java: !e.is_elasticsearch,
        null_reason: e.null_reason,
        cause: e.caused_by.map(|c| Box::new(rendered(*c))),
    }
}

/// A compiled AnalysisPredicateScript.
struct Predicate {
    compiled: painless::Script,
}

impl std::fmt::Debug for Predicate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AnalysisPredicateScript")
    }
}

impl TokenPredicate for Predicate {
    fn test(&self, token: &Token, position: i32) -> Result<bool, AnalysisError> {
        let view = painless::analysis::TokenView {
            term: token.term.clone(),
            position,
            position_increment: token.position_increment as i32,
            position_length: token.position_length as i32,
            start_offset: token.start_offset as i32,
            end_offset: token.end_offset as i32,
            token_type: token.token_type.as_str().to_string(),
            keyword: token.keyword,
        };
        painless::analysis::execute_predicate(&self.compiled, &view).map_err(|e| rendered(script_exception(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> ComponentSettings {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    #[test]
    fn compiles_and_runs_a_predicate() {
        let script = compile(&settings(&[("source", "token.term.length() > 4")]), "f").unwrap();
        let token = core_analysis_lucene::core::whitespace_analyze("Quick ab").tokens;
        assert!(script.test(&token[0], 0).unwrap());
        assert!(!script.test(&token[1], 1).unwrap());
    }
}
