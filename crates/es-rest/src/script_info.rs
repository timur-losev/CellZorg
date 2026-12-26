// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestGetScriptContextAction.java,
//     RestGetScriptLanguageAction.java
//   action/admin/cluster/storedscripts/GetScriptContextResponse.java,
//     GetScriptLanguageResponse.java (toXContent)
//   script/ScriptContextInfo.java (toXContent: execute, then the getters
//     by name), script/ScriptLanguagesInfo.java (toXContent: sorted)
//   the script contexts of the server and the modules (their names, and
//     the execute and getter signatures ScriptContextInfo reflects from
//     their classes, as the reference node reports them)
//
// GET /_script_context and GET /_script_language: the contexts and the
// languages' contexts of the server and the modules of the default
// distribution. The x-pack contexts are not this node's.

use crate::http::Response;
use crate::rest::RestRequest;
use es_index::errors::EsException;

/// A ScriptContextInfo: the execute method's return type and parameters
/// (type, name), and the getters (return type, name), by name
struct ContextInfo {
    name: &'static str,
    returns: &'static str,
    params: &'static [(&'static str, &'static str)],
    getters: &'static [(&'static str, &'static str)],
}

/// The contexts, by name
const CONTEXTS: [ContextInfo; 38] = [
    ContextInfo {
        name: "aggregation_selector",
        returns: "boolean",
        params: &[],
        getters: &[("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "aggs",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("java.lang.Number", "get_score"), ("java.lang.Object", "get_value")],
    },
    ContextInfo {
        name: "aggs_combine",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getParams"), ("java.util.Map", "getState")],
    },
    ContextInfo {
        name: "aggs_init",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getParams"), ("java.lang.Object", "getState")],
    },
    ContextInfo {
        name: "aggs_map",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("java.util.Map", "getState"), ("double", "get_score")],
    },
    ContextInfo {
        name: "aggs_reduce",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getParams"), ("java.util.List", "getStates")],
    },
    ContextInfo {
        name: "analysis",
        returns: "boolean",
        params: &[("org.elasticsearch.analysis.common.AnalysisPredicateScript$Token", "token")],
        getters: &[],
    },
    ContextInfo {
        name: "boolean_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "bucket_aggregation",
        returns: "java.lang.Number",
        params: &[],
        getters: &[("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "bytesref_sort",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("double", "get_score")],
    },
    ContextInfo {
        name: "composite_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getFieldValues"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "date_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "double_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "double_values",
        returns: "double",
        params: &[],
        getters: &[],
    },
    ContextInfo {
        name: "field",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "filter",
        returns: "boolean",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "geo_point_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "geometry_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "ingest",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getCtx"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "ingest_template",
        returns: "java.lang.String",
        params: &[],
        getters: &[("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "interval",
        returns: "boolean",
        params: &[("org.elasticsearch.index.query.IntervalFilterScript$Interval", "interval")],
        getters: &[],
    },
    ContextInfo {
        name: "ip_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "keyword_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("java.util.List", "getValues")],
    },
    ContextInfo {
        name: "long_field",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "moving-function",
        returns: "double",
        params: &[("java.util.Map", "params"), ("double[]", "values")],
        getters: &[],
    },
    ContextInfo {
        name: "number_sort",
        returns: "double",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("double", "get_score")],
    },
    ContextInfo {
        name: "painless_test",
        returns: "java.lang.Object",
        params: &[],
        getters: &[("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "processor_conditional",
        returns: "boolean",
        params: &[],
        getters: &[("java.util.Map", "getCtx"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "reindex",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getCtx"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "score",
        returns: "double",
        params: &[("org.elasticsearch.script.ScoreScript$ExplanationHolder", "explanation")],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("double", "get_score"), ("org.elasticsearch.script.ScriptTermStats", "get_termStats")],
    },
    ContextInfo {
        name: "script_heuristic",
        returns: "double",
        params: &[("java.util.Map", "params")],
        getters: &[],
    },
    ContextInfo {
        name: "similarity",
        returns: "double",
        params: &[("double", "weight"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Query", "query"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Field", "field"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Term", "term"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Doc", "doc")],
        getters: &[],
    },
    ContextInfo {
        name: "similarity_weight",
        returns: "double",
        params: &[("org.elasticsearch.index.similarity.ScriptedSimilarity$Query", "query"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Field", "field"), ("org.elasticsearch.index.similarity.ScriptedSimilarity$Term", "term")],
        getters: &[],
    },
    ContextInfo {
        name: "string_sort",
        returns: "java.lang.String",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams"), ("double", "get_score")],
    },
    ContextInfo {
        name: "template",
        returns: "java.lang.String",
        params: &[],
        getters: &[("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "terms_set",
        returns: "java.lang.Number",
        params: &[],
        getters: &[("java.util.Map", "getDoc"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "update",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getCtx"), ("java.util.Map", "getParams")],
    },
    ContextInfo {
        name: "update_by_query",
        returns: "void",
        params: &[],
        getters: &[("java.util.Map", "getCtx"), ("java.util.Map", "getParams")],
    },
];
const EXPRESSION_CONTEXTS: [&str; 9] = ["aggregation_selector", "aggs", "bucket_aggregation", "double_values", "field", "filter", "number_sort", "score", "terms_set"];
const MUSTACHE_CONTEXTS: [&str; 2] = ["ingest_template", "template"];

fn json(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

fn method_xcontent(name: &str, returns: &str, params: &[(&str, &str)]) -> String {
    let params: Vec<String> = params.iter().map(|(ty, n)| format!(r#"{{"type":{},"name":{}}}"#, json(ty), json(n))).collect();
    format!(r#"{{"name":{},"return_type":{},"params":[{}]}}"#, json(name), json(returns), params.join(","))
}

/// GetScriptContextResponse.toXContent
fn contexts_xcontent() -> String {
    let contexts: Vec<String> = CONTEXTS
        .iter()
        .map(|c| {
            let mut methods = vec![method_xcontent("execute", c.returns, c.params)];
            methods.extend(c.getters.iter().map(|(ret, n)| method_xcontent(n, ret, &[])));
            format!(r#"{{"name":{},"methods":[{}]}}"#, json(c.name), methods.join(","))
        })
        .collect();
    format!(r#"{{"contexts":[{}]}}"#, contexts.join(","))
}

/// ScriptLanguagesInfo.toXContent: the types, then each language's
/// contexts, all sorted (painless runs in every context)
fn languages_xcontent() -> String {
    let painless: Vec<&str> = CONTEXTS.iter().map(|c| c.name).collect();
    let languages = [("expression", &EXPRESSION_CONTEXTS[..]), ("mustache", &MUSTACHE_CONTEXTS[..]), ("painless", &painless[..])];
    let languages: Vec<String> = languages
        .iter()
        .map(|(lang, contexts)| {
            let mut contexts = contexts.to_vec();
            contexts.sort_unstable();
            let contexts: Vec<String> = contexts.iter().map(|c| json(c)).collect();
            format!(r#"{{"language":{},"contexts":[{}]}}"#, json(lang), contexts.join(","))
        })
        .collect();
    format!(r#"{{"types_allowed":["inline","stored"],"language_contexts":[{}]}}"#, languages.join(","))
}

/// RestGetScriptContextAction: GET /_script_context
pub fn get_script_context(req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    Ok(Response::json(200, contexts_xcontent()))
}

/// RestGetScriptLanguageAction: GET /_script_language
pub fn get_script_languages(req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    Ok(Response::json(200, languages_xcontent()))
}

/// Whether a context of this name exists
pub(crate) fn is_context(name: &str) -> bool {
    CONTEXTS.iter().any(|c| c.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_are_sorted_and_render_execute_first() {
        assert!(CONTEXTS.windows(2).all(|w| w[0].name < w[1].name));
        let v: serde_json::Value = serde_json::from_str(&contexts_xcontent()).unwrap();
        assert_eq!(v["contexts"][0]["name"], "aggregation_selector");
        assert_eq!(v["contexts"][0]["methods"][0]["name"], "execute");
        assert_eq!(v["contexts"][0]["methods"][0]["return_type"], "boolean");
        assert!(is_context("moving-function") && !is_context("watcher_condition"));
        let v: serde_json::Value = serde_json::from_str(&languages_xcontent()).unwrap();
        assert_eq!(v["language_contexts"][1]["contexts"], serde_json::json!(["ingest_template", "template"]));
    }
}
