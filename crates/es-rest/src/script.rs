// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/script/Script.java (parse, parse(Object), PARSER, Builder, toString)
//   server/src/main/java/org/elasticsearch/script/ScriptType.java (field names)
//   server/src/main/java/org/elasticsearch/index/reindex/AbstractBulkIndexByPaginatedSearchRequest.java (appendScript)
//   server/src/main/java/org/elasticsearch/common/TruncatedAppender.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Script.parse: a script given as a string (an inline script in the
// default language) or as an object (inline `source`, or the `id` of a
// stored script, with `lang`, `options` and `params`), checked as
// Script.Builder.build checks it. Nothing here compiles or runs a script.
// The params are kept as JSON (XContentParser.map).

use core_codec_lucene::java_hash::hash_map_order;
use es_index::errors::EsException;

use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use es_data::token_filter::write_node;

/// Script.DEFAULT_SCRIPT_LANG
pub(crate) const DEFAULT_SCRIPT_LANG: &str = "painless";
/// Script.CONTENT_TYPE_OPTION
const CONTENT_TYPE_OPTION: &str = "content_type";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptType {
    Inline,
    Stored,
}

/// A parsed script.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub(crate) script_type: ScriptType,
    /// None for a stored script
    pub(crate) lang: Option<String>,
    pub(crate) id_or_code: String,
    /// the `params` object, empty when not given
    pub(crate) params: serde_json::Map<String, serde_json::Value>,
    /// the compiler options of an inline script, in insertion order
    /// (None for a stored script)
    pub(crate) options: Option<Vec<(String, String)>>,
    /// a stored script's source as the cluster state held it when the
    /// request was parsed (None: no script of that id), read where
    /// ScriptService.compile reads the cluster state
    pub(crate) stored: Option<std::sync::Arc<es_index::stored_scripts::StoredScriptSource>>,
}

thread_local! {
    /// The stored scripts the request this thread handles reads
    static STORED_SCRIPTS: std::cell::RefCell<Option<std::sync::Arc<es_index::indices::IndicesService>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the node's stored scripts the ones this thread's script
/// parsers resolve while it lives.
pub(crate) struct StoredScriptsScope(Option<std::sync::Arc<es_index::indices::IndicesService>>);

impl StoredScriptsScope {
    pub(crate) fn enter(indices: Option<std::sync::Arc<es_index::indices::IndicesService>>) -> Self {
        StoredScriptsScope(STORED_SCRIPTS.with(|s| s.replace(indices)))
    }
}

impl Drop for StoredScriptsScope {
    fn drop(&mut self) {
        STORED_SCRIPTS.with(|s| *s.borrow_mut() = self.0.take());
    }
}

/// The source stored under `id`, if this thread's request has a node
fn lookup_stored(id: &str) -> Option<std::sync::Arc<es_index::stored_scripts::StoredScriptSource>> {
    STORED_SCRIPTS.with(|s| s.borrow().as_ref().and_then(|i| i.stored_script(id)).map(std::sync::Arc::new))
}

/// A script read off the wire (Script(StreamInput)): an inline one with
/// its language and options, a stored one with the source the cluster
/// state holds under its id (looked up as the request's parse looks it
/// up).
pub(crate) fn script_from_wire(
    stored_type: bool,
    lang: Option<String>,
    id_or_code: String,
    options: Vec<(String, String)>,
    params: serde_json::Map<String, serde_json::Value>,
) -> Script {
    match stored_type {
        false => Script { script_type: ScriptType::Inline, lang, id_or_code, params, options: Some(options), stored: None },
        true => {
            let stored = lookup_stored(&id_or_code);
            Script { script_type: ScriptType::Stored, lang: None, id_or_code, params, options: None, stored }
        }
    }
}

/// What ScriptService.compile compiles: the language and source of an
/// inline script, or those of the stored script its id names
/// (getScriptFromClusterState: a ResourceNotFoundException without one)
pub(crate) struct Compilable<'a> {
    pub(crate) lang: &'a str,
    pub(crate) source: &'a str,
}

impl Script {
    pub(crate) fn compilable(&self) -> Result<Compilable<'_>, EsException> {
        match self.script_type {
            ScriptType::Inline => Ok(Compilable {
                lang: self.lang.as_deref().unwrap_or(DEFAULT_SCRIPT_LANG),
                source: &self.id_or_code,
            }),
            ScriptType::Stored => match &self.stored {
                Some(s) => Ok(Compilable { lang: &s.lang, source: &s.source }),
                None => Err(EsException::new(
                    "resource_not_found_exception",
                    format!("unable to find script [{}] in cluster state", self.id_or_code),
                    404,
                )),
            },
        }
    }
}

impl Script {
    /// Script.toString: its maps printed as the HashMaps they are.
    pub(crate) fn to_java_string(&self) -> String {
        let script_type = match self.script_type {
            ScriptType::Inline => "inline",
            ScriptType::Stored => "stored",
        };
        let options = match &self.options {
            Some(o) => hash_map_string(o),
            None => "null".to_string(),
        };
        format!(
            "Script{{type={script_type}, lang='{}', idOrCode='{}', options={options}, params={}}}",
            self.lang.as_deref().unwrap_or("null"),
            self.id_or_code,
            json_map_string(&self.params)
        )
    }

    /// AbstractBulkIndexByPaginatedSearchRequest.appendScript: the text of
    /// Script.toString with the params cut after 1024 characters
    /// (TruncatedAppender, never leaving half a surrogate pair), then
    /// "..." when cut.
    pub(crate) fn description_string(&self) -> String {
        const MAX_DESCRIPTION_PARAMS_LENGTH: usize = 1024;
        let script_type = match self.script_type {
            ScriptType::Inline => "inline",
            ScriptType::Stored => "stored",
        };
        let options = match &self.options {
            Some(o) => hash_map_string(o),
            None => "null".to_string(),
        };
        let params: Vec<u16> = json_map_string(&self.params).encode_utf16().collect();
        let shown = if params.len() <= MAX_DESCRIPTION_PARAMS_LENGTH {
            String::from_utf16_lossy(&params)
        } else {
            let mut room = MAX_DESCRIPTION_PARAMS_LENGTH;
            if (0xD800..0xDC00).contains(&params[room - 1]) {
                room -= 1;
            }
            format!("{}...", String::from_utf16_lossy(&params[..room]))
        };
        format!(
            "Script{{type={script_type}, lang='{}', idOrCode='{}', options={options}, params={shown}}}",
            self.lang.as_deref().unwrap_or("null"),
            self.id_or_code
        )
    }
}

/// Script.PARSER's field names (ScriptType.INLINE and STORED with their
/// deprecated names, LANG, OPTIONS, PARAMS)
const FIELDS: [&str; 7] = ["source", "inline", "id", "stored", "lang", "options", "params"];

/// Script.parse(parser, DEFAULT_SCRIPT_LANG) on the current token (a
/// string or an object start); an object leaves the cursor on its end.
pub(crate) fn parse_script(c: &mut Cursor) -> Result<Script, EsException> {
    if c.kind() == Some(Kind::String) {
        return Ok(Script {
            script_type: ScriptType::Inline,
            lang: Some(DEFAULT_SCRIPT_LANG.to_string()),
            id_or_code: c.text()?,
            params: serde_json::Map::new(),
            options: Some(Vec::new()),
            stored: None,
        });
    }
    const P: &str = "script";
    expect_start_object(c, P)?;
    let mut script_type: Option<ScriptType> = None;
    let mut id_or_code: Option<String> = None;
    let mut lang: Option<String> = None;
    // a HashMap: (key, value) in insertion order
    let mut options: Vec<(String, String)> = Vec::new();
    let mut params = serde_json::Map::new();
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &FIELDS)));
        };
        // ObjectParser's ParseField.match: the deprecated names of
        // ScriptType.INLINE and STORED warn (without the `[script][l:c] `
        // prefix, DIVERGENCES D-0084)
        if let Some(modern) = match field {
            "inline" => Some("source"),
            "stored" => Some("id"),
            _ => None,
        } {
            es_data::header_warning::add_warning(&format!("Deprecated field [{field}] used, expected [{modern}] instead"));
        }
        let supported = match field {
            // OBJECT_OR_STRING
            "source" | "inline" => matches!(kind, Some(Kind::StartObject | Kind::String)),
            // STRING
            "id" | "stored" | "lang" => kind == Some(Kind::String),
            // OBJECT
            _ => kind == Some(Kind::StartObject),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "source" | "inline" => {
                    // Builder.setInline
                    if script_type.is_some() {
                        return Err(only_one_of_type());
                    }
                    script_type = Some(ScriptType::Inline);
                    if kind == Some(Kind::StartObject) {
                        // a search template, kept as its JSON
                        let mut json = String::new();
                        write_node(c.current().expect("on the value").node, &mut json);
                        c.skip_children();
                        id_or_code = Some(json);
                        put(&mut options, CONTENT_TYPE_OPTION, "application/json");
                    } else {
                        id_or_code = Some(c.text()?);
                    }
                }
                "id" | "stored" => {
                    // Builder.setStored
                    let id = c.text()?;
                    if script_type.is_some() {
                        return Err(only_one_of_type());
                    }
                    script_type = Some(ScriptType::Stored);
                    id_or_code = Some(id);
                }
                "lang" => lang = Some(c.text()?),
                "options" => {
                    // XContentParser.mapStrings, then putAll
                    for (k, v) in map_strings(c)? {
                        put(&mut options, &k, &v);
                    }
                }
                "params" => {
                    let mut json = String::new();
                    write_node(c.current().expect("on the value").node, &mut json);
                    c.skip_children();
                    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&json) {
                        params = map;
                    }
                }
                _ => unreachable!("declared fields only"),
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    // Builder.build
    let Some(script_type) = script_type else {
        return Err(EsException::illegal_argument("must specify either [source] for an inline script or [id] for a stored script"));
    };
    match script_type {
        ScriptType::Inline => {
            let lang = lang.unwrap_or_else(|| DEFAULT_SCRIPT_LANG.to_string());
            let Some(id_or_code) = id_or_code else {
                return Err(EsException::illegal_argument("must specify <id> for an inline script"));
            };
            let content_type_only = options.len() == 1 && options[0].0 == CONTENT_TYPE_OPTION;
            if options.len() > 1 || (options.len() == 1 && !content_type_only) {
                options.retain(|(k, _)| k != CONTENT_TYPE_OPTION);
                return Err(EsException::illegal_argument(format!("illegal compiler options [{}] specified", hash_map_string(&options))));
            }
            Ok(Script { script_type, lang: Some(lang), id_or_code, params, options: Some(options), stored: None })
        }
        ScriptType::Stored => {
            if lang.is_some() {
                return Err(EsException::illegal_argument("illegally specified <lang> for a stored script"));
            }
            let Some(id_or_code) = id_or_code else {
                return Err(EsException::illegal_argument("must specify <code> for a stored script"));
            };
            if !options.is_empty() {
                return Err(EsException::illegal_argument("field [options] cannot be specified using a stored script"));
            }
            let stored = lookup_stored(&id_or_code);
            Ok(Script { script_type, lang: None, id_or_code, params, options: None, stored })
        }
    }
}

/// Script.parse(Object): a script read from a map of the request body
/// (a string, or a map whose entries are checked in the HashMap's order).
pub(crate) fn parse_script_object(v: &es_data::json::Node) -> Result<Script, EsException> {
    use es_data::json::JVal;
    let parse_exception = |reason: String| EsException::new("parse_exception", reason, 400);
    let entries = match &v.val {
        JVal::Str(code) => {
            return Ok(Script {
                script_type: ScriptType::Inline,
                lang: Some(DEFAULT_SCRIPT_LANG.to_string()),
                id_or_code: code.clone(),
                params: serde_json::Map::new(),
                options: Some(Vec::new()),
                stored: None,
            })
        }
        JVal::Obj(entries) => entries,
        _ => return Err(EsException::illegal_argument("Script value should be a String or a Map")),
    };
    // Objects.requireNonNull of a map value given as null
    let null_pointer = || {
        let mut e = EsException::java("null_pointer_exception", "");
        e.status = 500;
        e
    };
    let mut script: Option<String> = None;
    let mut script_type: Option<ScriptType> = None;
    let mut lang: Option<String> = None;
    let mut params: Option<serde_json::Map<String, serde_json::Value>> = Some(serde_json::Map::new());
    let mut options: Option<Vec<(String, String)>> = Some(Vec::new());
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    for at in hash_map_order(&keys) {
        let (name, value) = &entries[at];
        let string_value = || match &value.val {
            JVal::Str(s) => Ok(Some(s.clone())),
            JVal::Null => Ok(None),
            _ => Err(parse_exception(format!("Value must be of type String: [{name}]"))),
        };
        // ParseField.match: a deprecated name warns
        if let Some(modern) = match name.as_str() {
            "inline" => Some("source"),
            "stored" => Some("id"),
            _ => None,
        } {
            es_data::header_warning::add_warning(&format!("Deprecated field [{name}] used, expected [{modern}] instead"));
        }
        match name.as_str() {
            "lang" => lang = string_value()?,
            "params" | "options" => {
                let map = match &value.val {
                    JVal::Obj(_) => Some(crate::admin::to_value(value)),
                    JVal::Null => None,
                    _ => return Err(parse_exception(format!("Value must be of type Map: [{name}]"))),
                };
                let map = map.and_then(|m| m.as_object().cloned());
                if name == "params" {
                    params = map;
                } else {
                    options = map.map(|m| {
                        m.into_iter().map(|(k, v)| (k, v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect()
                    });
                }
            }
            "source" | "inline" => {
                script = string_value()?;
                script_type = Some(ScriptType::Inline);
            }
            "id" | "stored" => {
                script = string_value()?;
                script_type = Some(ScriptType::Stored);
            }
            _ => return Err(parse_exception(format!("Unsupported field [{name}]"))),
        }
    }
    let Some(script) = script else {
        return Err(parse_exception("Expected one of [source] or [id] fields, but found none".to_string()));
    };
    let params = params.ok_or_else(null_pointer)?;
    match script_type.expect("a script has a type") {
        ScriptType::Stored => {
            if lang.is_some() {
                return Err(EsException::illegal_argument("[lang] cannot be specified for stored scripts"));
            }
            let stored = lookup_stored(&script);
            Ok(Script { script_type: ScriptType::Stored, lang: None, id_or_code: script, params, options: None, stored })
        }
        ScriptType::Inline => Ok(Script {
            script_type: ScriptType::Inline,
            lang: Some(lang.unwrap_or_else(|| DEFAULT_SCRIPT_LANG.to_string())),
            id_or_code: script,
            params,
            options: Some(options.ok_or_else(null_pointer)?),
            stored: None,
        }),
    }
}

/// Script.parse of a value of a request body
pub(crate) fn parse_script_node(v: &es_data::json::Node) -> Result<Script, EsException> {
    let mut c = Cursor::new(v);
    c.next();
    parse_script(&mut c)
}

/// Script.parse of a value of a query body (the DSL's JSON): its text
/// parsed again (positions are the value's own, DIVERGENCES D-0001).
pub(crate) fn parse_script_json(v: &serde_json::Value) -> Result<Script, EsException> {
    let text = v.to_string();
    let root = es_data::json::parse(text.as_bytes()).map_err(|e| EsException::java("x_content_parse_exception", e.message))?;
    let mut c = Cursor::new(&root);
    c.next();
    parse_script(&mut c)
}

/// Builder.throwOnlyOneOfType
fn only_one_of_type() -> EsException {
    EsException::illegal_argument("must only use one of [source, id] when specifying a script")
}

/// HashMap.put on a map kept in insertion order
fn put(map: &mut Vec<(String, String)>, key: &str, value: &str) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value.to_string(),
        None => map.push((key.to_string(), value.to_string())),
    }
}

/// AbstractMap.toString of a HashMap: `{k=v, k2=v2}` in hash order
fn hash_map_string(map: &[(String, String)]) -> String {
    let keys: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
    let entries: Vec<String> = hash_map_order(&keys).into_iter().map(|i| format!("{}={}", map[i].0, map[i].1)).collect();
    format!("{{{}}}", entries.join(", "))
}

/// Object.toString of a value XContentParser.map read: a map as a
/// HashMap prints, a list as an ArrayList, a number as its Integer, Long
/// or Double.
fn json_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(f) if !n.is_i64() && !n.is_u64() => es_data::java_fmt::java_double(f),
            _ => n.to_string(),
        },
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => {
            format!("[{}]", items.iter().map(json_string).collect::<Vec<_>>().join(", "))
        }
        serde_json::Value::Object(map) => json_map_string(map),
    }
}

/// AbstractMap.toString of a HashMap read from JSON.
fn json_map_string(map: &serde_json::Map<String, serde_json::Value>) -> String {
    let keys: Vec<&str> = map.keys().map(String::as_str).collect();
    let values: Vec<&serde_json::Value> = map.values().collect();
    let entries: Vec<String> =
        hash_map_order(&keys).into_iter().map(|i| format!("{}={}", keys[i], json_string(values[i]))).collect();
    format!("{{{}}}", entries.join(", "))
}

/// XContentParser.mapStrings on a START_OBJECT: each value's text()
/// (which refuses objects, arrays and null); the cursor ends on the
/// object's end.
fn map_strings(c: &mut Cursor) -> Result<Vec<(String, String)>, EsException> {
    let mut out = Vec::new();
    while let Some((name, _)) = c.next_field_name() {
        c.next();
        out.push((name, c.text()?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_data::json::parse;

    fn script(json: &str) -> Result<Script, EsException> {
        let root = parse(json.as_bytes()).unwrap();
        let mut c = Cursor::new(&root);
        c.next();
        parse_script(&mut c)
    }

    #[test]
    fn parses_inline_and_stored_scripts() {
        let s = script(r#""ctx._source.a = 1""#).unwrap();
        assert_eq!((s.script_type, s.lang.as_deref(), s.id_or_code.as_str()), (ScriptType::Inline, Some("painless"), "ctx._source.a = 1"));
        let s = script(r#"{"source": {"query": {"x": 1}}, "lang": "mustache", "params": {"p": [1]}}"#).unwrap();
        assert_eq!((s.lang.as_deref(), s.id_or_code.as_str()), (Some("mustache"), r#"{"query":{"x":1}}"#));
        let s = script(r#"{"id": "my-script"}"#).unwrap();
        assert_eq!((s.script_type, s.lang), (ScriptType::Stored, None));
    }

    #[test]
    fn refuses_what_the_builder_refuses() {
        let reason = |json: &str| script(json).unwrap_err().reason;
        assert_eq!(reason("{}"), "must specify either [source] for an inline script or [id] for a stored script");
        assert_eq!(reason(r#"{"id": "s", "lang": "painless"}"#), "illegally specified <lang> for a stored script");
        assert_eq!(reason(r#"{"id": "s", "options": {"a": "b"}}"#), "field [options] cannot be specified using a stored script");
        assert_eq!(reason(r#"{"source": "x", "options": {"b": "1", "a": "2"}}"#), "illegal compiler options [{a=2, b=1}] specified");
        assert_eq!(reason(r#"{"source": {}, "options": {"x": "y"}}"#), "illegal compiler options [{x=y}] specified");
        assert!(script(r#"{"source": "x", "options": {"content_type": "text/plain"}}"#).is_ok());
        assert_eq!(reason(r#"{"bogus": 1}"#), "[1:2] [script] unknown field [bogus]");
        assert_eq!(reason(r#"{"lang": 1}"#), "[1:10] [script] lang doesn't support values of type: VALUE_NUMBER");
        assert_eq!(reason(r#"{"source": "x", "id": "y"}"#), "[1:23] [script] failed to parse field [id]");
    }
}
