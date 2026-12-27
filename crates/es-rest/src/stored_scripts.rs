// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestPutStoredScriptAction.java,
//     RestGetStoredScriptAction.java, RestDeleteStoredScriptAction.java
//   action/admin/cluster/storedscripts/PutStoredScriptRequest.java,
//     GetStoredScriptRequest.java, DeleteStoredScriptRequest.java (validate),
//     GetStoredScriptResponse.java (toXContent, status)
//   script/StoredScriptSource.java (parse, PARSER, Builder.setSource and
//     build)
//   script/ScriptService.java (putStoredScript: the size limit, the
//     language, the context's compilation; SCRIPT_MAX_SIZE_IN_BYTES)
//   script/ScriptContext.java (allowStoredScript) and the contexts of
//     script/*.java (their names; the runtime field contexts' refusal)
//
// The stored script APIs: PUT and POST /_scripts/{id}[/{context}],
// GET /_scripts/{id} and DELETE /_scripts/{id}. A script stored without a
// context is not compiled until a request uses it; one stored with a
// context is compiled in it first, for the contexts this node compiles
// Painless in.

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::stored_scripts::StoredScriptSource;

use crate::action::Node;
use crate::http::Response;
use crate::rest::RestRequest;
use crate::script_score::ScriptContext;

/// ScriptService.SCRIPT_MAX_SIZE_IN_BYTES's default (65535)
const MAX_SIZE_IN_BYTES: usize = 65_535;
/// Script.CONTENT_TYPE_OPTION
const CONTENT_TYPE_OPTION: &str = "content_type";
/// The languages of the default distribution's script engines
const LANGS: [&str; 3] = ["expression", "mustache", "painless"];
/// The contexts the runtime fields compile in: no stored script may be
/// stored for them (AbstractFieldScript.newContext's allowStoredScript)
const RUNTIME_FIELD_CONTEXTS: [&str; 9] = [
    "boolean_field",
    "composite_field",
    "date_field",
    "double_field",
    "geo_point_field",
    "geometry_field",
    "ip_field",
    "keyword_field",
    "long_field",
];
fn parsing(reason: impl Into<String>) -> EsException {
    EsException::new("parsing_exception", reason, 400)
}

/// The id checks of the three requests' validate()
fn validate_id(id: &str) -> Result<(), EsException> {
    if id.is_empty() {
        return Err(EsException::validation(&["must specify id for stored script".to_string()]));
    }
    if id.contains('#') {
        return Err(EsException::validation(&["id cannot contain '#' for stored script".to_string()]));
    }
    Ok(())
}

/// StoredScriptSource.parse: `{"script": {...}}`, its first field only
fn parse_source(body: &[u8]) -> Result<StoredScriptSource, EsException> {
    let root = es_data::json::parse(body).map_err(|e| EsException::java("x_content_parse_exception", e.message))?;
    let JVal::Obj(fields) = &root.val else {
        return Err(parsing(format!("unexpected token [{}], expected [{{]", root.val.token_name())));
    };
    let Some((name, value)) = fields.first() else {
        // the message's closing bracket is missing in Elasticsearch too
        return Err(parsing("unexpected token [END_OBJECT, expected [script]"));
    };
    if name != "script" {
        return Err(parsing(format!("unexpected field [{name}], expected [script]")));
    }
    let JVal::Obj(inner) = &value.val else {
        return Err(parsing(format!("unexpected token [{}], expected [{{, <source>]", value.val.token_name())));
    };
    parse_inner(inner)
}

/// PARSER ("stored script source", unknown fields ignored), then
/// Builder.build(false)
fn parse_inner(fields: &[(String, JNode)]) -> Result<StoredScriptSource, EsException> {
    let unsupported = |field: &str, v: &JNode| {
        EsException::java(
            "x_content_parse_exception",
            format!("[{}] [stored script source] {field} doesn't support values of type: {}", v.location(), v.val.token_name()),
        )
    };
    let mut lang: Option<String> = None;
    let mut source: Option<String> = None;
    // a HashMap: (key, value) in insertion order
    let mut options: Vec<(String, String)> = Vec::new();
    let put = |options: &mut Vec<(String, String)>, k: &str, v: String| match options.iter_mut().find(|(e, _)| e == k) {
        Some(e) => e.1 = v,
        None => options.push((k.to_string(), v)),
    };
    for (field, v) in fields {
        match field.as_str() {
            // declareString
            "lang" => match &v.val {
                JVal::Str(s) => lang = Some(s.clone()),
                _ => return Err(unsupported(field, v)),
            },
            // OBJECT_OR_STRING: an object (a search template) kept as its
            // JSON, with the content type option
            "source" => match &v.val {
                JVal::Obj(_) => {
                    let mut json = String::new();
                    es_data::token_filter::write_node(v, &mut json);
                    source = Some(json);
                    // XContentType.JSON.mediaType()
                    put(&mut options, CONTENT_TYPE_OPTION, "application/json;charset=utf-8".to_string());
                }
                JVal::Str(s) => source = Some(s.clone()),
                _ => return Err(unsupported(field, v)),
            },
            // mapStrings, then putAll
            "options" => match &v.val {
                JVal::Obj(entries) => {
                    for (k, value) in entries {
                        let Some(text) = value.val.text() else {
                            return Err(EsException::java(
                                "x_content_parse_exception",
                                format!("[{}] [stored script source] failed to parse field [options]", v.location()),
                            ));
                        };
                        put(&mut options, k, text);
                    }
                }
                _ => return Err(unsupported(field, v)),
            },
            _ => {}
        }
    }
    let Some(lang) = lang else {
        return Err(EsException::illegal_argument("must specify lang for stored script"));
    };
    if lang.is_empty() {
        return Err(EsException::illegal_argument("lang cannot be empty"));
    }
    let Some(source) = source else {
        return Err(EsException::illegal_argument("must specify source for stored script"));
    };
    if source.is_empty() {
        return Err(EsException::illegal_argument("source cannot be empty"));
    }
    if options.len() > 1 || (options.len() == 1 && options[0].0 != CONTENT_TYPE_OPTION) {
        let keys: Vec<&str> = options.iter().map(|(k, _)| k.as_str()).collect();
        let entries: Vec<String> = core_codec_lucene::java_hash::hash_map_order(&keys)
            .into_iter()
            .map(|i| format!("{}={}", options[i].0, options[i].1))
            .collect();
        return Err(EsException::illegal_argument(format!("illegal compiler options [{{{}}}] specified", entries.join(", "))));
    }
    Ok(StoredScriptSource { lang, source, options })
}

/// The Painless context this node compiles a stored script of `context`
/// in, if it compiles any
fn painless_context(context: &str) -> Option<&'static painless::Context> {
    Some(match context {
        "score" => crate::script_score::painless_context(ScriptContext::Score),
        "field" => crate::script_score::painless_context(ScriptContext::Field),
        "filter" => crate::script_score::painless_context(ScriptContext::Filter),
        "number_sort" => crate::script_score::painless_context(ScriptContext::NumberSort),
        "string_sort" => crate::script_score::painless_context(ScriptContext::StringSort),
        "bytesref_sort" => crate::script_score::painless_context(ScriptContext::BytesRefSort),
        "terms_set" => crate::script_score::painless_context(ScriptContext::TermsSet),
        "aggs_map" => crate::script_score::painless_context(ScriptContext::AggsMap),
        "aggs" => crate::script_score::painless_context(ScriptContext::Aggs),
        "interval" => crate::intervals_query::interval_context(),
        "aggs_init" | "aggs_combine" | "aggs_reduce" => crate::aggs::scripted_metric_context(context),
        "update" | "update_by_query" | "reindex" => crate::write_script::painless_context(),
        "bucket_aggregation" | "aggregation_selector" | "moving-function" => crate::aggs::pipeline_script_context(context),
        _ => return None,
    })
}

/// ScriptService.putStoredScript's checks before the update task: the
/// size of the body, the language, and with a context its compilation
fn check_put(id: &str, context: Option<&str>, size: usize, source: &StoredScriptSource) -> Result<(), EsException> {
    if size > MAX_SIZE_IN_BYTES {
        return Err(EsException::illegal_argument(format!(
            "exceeded max allowed stored script size in bytes [{MAX_SIZE_IN_BYTES}] with size [{size}] for script [{id}]"
        )));
    }
    if !LANGS.contains(&source.lang.as_str()) {
        return Err(EsException::illegal_argument(format!(
            "unable to put stored script with unsupported lang [{}]",
            source.lang
        )));
    }
    let Some(context) = context else {
        return Ok(());
    };
    // anything but a ScriptException is wrapped
    let wrapped = |reason: String| {
        let mut out = EsException::illegal_argument(format!("failed to parse/compile stored script [{id}]"));
        out.caused_by = Some(Box::new(EsException::illegal_argument(reason)));
        out
    };
    if !crate::script_info::is_context(context) {
        return Err(wrapped(format!("Unknown context [{context}]")));
    }
    if RUNTIME_FIELD_CONTEXTS.contains(&context) {
        return Err(wrapped(format!("cannot store a script for context [{context}]")));
    }
    match (source.lang.as_str(), painless_context(context)) {
        ("painless", Some(ctx)) => {
            painless::compile(&source.source, ctx).map_err(crate::script_score::script_exception)?;
            Ok(())
        }
        (lang, _) => Err(EsException::not_supported(format!(
            "compiling a stored [{lang}] script in the [{context}] context is not supported yet"
        ))),
    }
}

fn acknowledged() -> Response {
    Response::json(200, r#"{"acknowledged":true}"#.to_string())
}

/// RestPutStoredScriptAction: PUT|POST /_scripts/{id}[/{context}]
pub fn put_script(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let body = req.required_content()?.to_vec();
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let id = req.param("id").unwrap_or_default();
    let context = req.param("context");
    // StoredScriptSource.parse runs in prepareRequest, before the
    // unconsumed parameters are checked
    let source = parse_source(&body)?;
    req.finish_prepare()?;
    validate_id(&id)?;
    check_put(&id, context.as_deref(), body.len(), &source)?;
    node.indices_service()?.put_stored_script(&id, source)?;
    Ok(acknowledged())
}

/// RestGetStoredScriptAction: GET /_scripts/{id}; 404 when none is
/// stored under it
pub fn get_script(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let id = req.param("id").unwrap_or_default();
    req.finish_prepare()?;
    validate_id(&id)?;
    let found = node.indices_service()?.stored_script(&id);
    let id_json = serde_json::Value::String(id.clone()).to_string();
    Ok(match found {
        Some(s) => Response::json(200, format!(r#"{{"_id":{id_json},"found":true,"script":{}}}"#, s.to_json())),
        None => Response::json(404, format!(r#"{{"_id":{id_json},"found":false}}"#)),
    })
}

/// RestDeleteStoredScriptAction: DELETE /_scripts/{id}
pub fn delete_script(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let id = req.param("id").unwrap_or_default();
    req.finish_prepare()?;
    validate_id(&id)?;
    node.indices_service()?.delete_stored_script(&id)?;
    Ok(acknowledged())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(body: &str) -> String {
        parse_source(body.as_bytes()).unwrap_err().reason
    }

    #[test]
    fn the_source_parser_checks_as_elasticsearch_does() {
        assert_eq!(reason("[]"), "unexpected token [START_ARRAY], expected [{]");
        assert_eq!(reason("{}"), "unexpected token [END_OBJECT, expected [script]");
        assert_eq!(reason(r#"{"x":1}"#), "unexpected field [x], expected [script]");
        assert_eq!(reason(r#"{"script":"x"}"#), "unexpected token [VALUE_STRING], expected [{, <source>]");
        assert_eq!(reason(r#"{"script":{"source":"1"}}"#), "must specify lang for stored script");
        assert_eq!(reason(r#"{"script":{"lang":"","source":"1"}}"#), "lang cannot be empty");
        assert_eq!(reason(r#"{"script":{"lang":"painless"}}"#), "must specify source for stored script");
        assert_eq!(reason(r#"{"script":{"lang":"painless","source":""}}"#), "source cannot be empty");
        assert_eq!(
            reason(r#"{"script":{"lang":"painless","source":"1","options":{"a":"b"}}}"#),
            "illegal compiler options [{a=b}] specified"
        );
        let s = parse_source(br#"{"script":{"lang":"mustache","source":{"query":{"match_all":{}}},"junk":1}}"#).unwrap();
        assert_eq!(s.source, r#"{"query":{"match_all":{}}}"#);
        assert_eq!(s.options, vec![("content_type".to_string(), "application/json;charset=utf-8".to_string())]);
    }

    #[test]
    fn put_checks_language_and_context() {
        let painless = |s: &str| StoredScriptSource { lang: "painless".into(), source: s.into(), options: Vec::new() };
        assert!(check_put("a", None, 10, &painless("not compiled")).is_ok());
        assert!(check_put("a", Some("score"), 10, &painless("_score * 2")).is_ok());
        assert_eq!(check_put("a", Some("score"), 10, &painless("_score *")).unwrap_err().error_type, "script_exception");
        let e = check_put("a", Some("nope"), 10, &painless("1")).unwrap_err();
        assert_eq!(e.reason, "failed to parse/compile stored script [a]");
        assert_eq!(e.caused_by.unwrap().reason, "Unknown context [nope]");
        let e = check_put("a", Some("long_field"), 10, &painless("1")).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "cannot store a script for context [long_field]");
        let other = StoredScriptSource { lang: "groovy".into(), ..painless("1") };
        assert_eq!(check_put("a", None, 10, &other).unwrap_err().reason, "unable to put stored script with unsupported lang [groovy]");
        assert_eq!(
            check_put("a", None, 70_000, &painless("1")).unwrap_err().reason,
            "exceeded max allowed stored script size in bytes [65535] with size [70000] for script [a]"
        );
    }
}
