// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/CustomMustacheFactory.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/CustomObjectHandler.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MustacheScriptEngine.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MustacheInvalidParameterException.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's side of its Mustache templates, over the engine of
// mustache.rs: the encoders of the media types, the functions a section
// may name ({{#toJson}}, {{#join}}, {{#join delimiter='...'}}, {{#url}}),
// the binding that looks names up (a dotted name whole first, then part
// by part, lists answering `size` and their indices), how values are
// written (Object.toString, a list as the map of its indices), the
// detect_missing_params option and the size limit of the output.
//
// JVM artifacts: the bindings' reflection guards (the model is always a
// map), the factory's caches and the thread-local writers.

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::mustache::{self, CompileError, Node, Shape};

/// mustache.max_output_size_bytes (1mb), counted in characters as the
/// SizeLimitingStringWriter counts them.
pub(crate) const MAX_OUTPUT_CHARS: usize = 1024 * 1024;

/// MustacheScriptEngine.NAME: the language of templates
pub(crate) const LANG: &str = "mustache";

/// Script.CONTENT_TYPE_OPTION
pub(crate) const CONTENT_TYPE_OPTION: &str = "content_type";
/// MustacheScriptEngine.DETECT_MISSING_PARAMS_OPTION
pub(crate) const DETECT_MISSING_PARAMS_OPTION: &str = "detect_missing_params";

/// CustomMustacheFactory.Encoder
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Encoder {
    /// JsonEscapeEncoder
    Json,
    /// DefaultEncoder
    Plain,
    /// UrlEncoder
    Url,
}

impl Encoder {
    /// createEncoder: by media type
    pub(crate) fn for_media_type(media_type: &str) -> Result<Encoder, EsException> {
        match media_type {
            "application/json; charset=UTF-8" | "application/json;charset=utf-8" | "application/json" => Ok(Encoder::Json),
            "text/plain" => Ok(Encoder::Plain),
            "application/x-www-form-urlencoded" => Ok(Encoder::Url),
            _ => Err(EsException::illegal_argument(format!("No encoder found for media type [{media_type}]"))),
        }
    }

    pub(crate) fn encode(self, s: &str, out: &mut String) {
        match self {
            Encoder::Plain => out.push_str(s),
            // JsonStringEncoder.quoteAsString
            Encoder::Json => {
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\u{8}' => out.push_str("\\b"),
                        '\t' => out.push_str("\\t"),
                        '\n' => out.push_str("\\n"),
                        '\u{c}' => out.push_str("\\f"),
                        '\r' => out.push_str("\\r"),
                        c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
                        c => out.push(c),
                    }
                }
            }
            // URLEncoder.encode(s, UTF_8)
            Encoder::Url => {
                for b in s.bytes() {
                    match b {
                        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'*' | b'_' => out.push(b as char),
                        b' ' => out.push('+'),
                        _ => out.push_str(&format!("%{b:02X}")),
                    }
                }
            }
        }
    }
}

/// The functions of CustomMustacheVisitor.iterable: sections it compiles
/// into codes of its own.
#[derive(Debug, Clone)]
pub(crate) enum Function {
    /// ToJsonCode: the variable's value as JSON (None: the section's one
    /// code is a tag, whose identity names no value)
    ToJson { variable: Option<String> },
    /// JoinerCode and CustomJoinerCode: a list's values joined, or else
    /// the section's code rendered
    Join { variable: Option<String>, delimiter: String, children: Vec<Node<Function>>, line: usize },
    /// UrlEncoderCode: each of the section's codes rendered, then URL
    /// encoded
    Url { children: Vec<Node<Function>> },
}

/// A compiled template (a TemplateScript.Factory of the engine)
#[derive(Debug, Clone)]
pub(crate) struct Template {
    nodes: Vec<Node<Function>>,
    encoder: Encoder,
    detect_missing_params: bool,
}

impl Template {
    /// Object.toString of the compiled template: its class and an
    /// identity hash (here the template's address)
    fn identity(&self) -> String {
        let hash = (self as *const Template as usize) as u32;
        format!("com.github.mustachejava.codes.DefaultMustache@{hash:x}")
    }
}

/// CustomCode.extractVariableName: the one code of a function's section,
/// its text; a code that is not text names no value.
fn extract_variable_name(function: &str, children: &[Node<Function>]) -> Result<Option<String>, String> {
    match children {
        [Node::Text(t)] => Ok(Some(t.clone())),
        [_] => Ok(None),
        _ => Err(format!("Mustache function [{function}] must contain one and only one identifier")),
    }
}

/// CustomJoinerCode.PATTERN: `^join delimiter='(.*)'$`
fn custom_join_delimiter(name: &str) -> Option<&str> {
    name.strip_prefix("join delimiter='")?.strip_suffix('\'')
}

/// CustomMustacheVisitor.iterable: a section's function, if its name
/// names one
fn function_of(name: &str, children: Vec<Node<Function>>, line: usize) -> mustache::HookResult<Function> {
    if name.eq_ignore_ascii_case("toJson") {
        let variable = extract_variable_name("toJson", &children)?;
        return Ok(Ok(Function::ToJson { variable }));
    }
    if name.eq_ignore_ascii_case("join") {
        let variable = extract_variable_name("join", &children)?;
        return Ok(Ok(Function::Join { variable, delimiter: ",".into(), children, line }));
    }
    if let Some(delimiter) = custom_join_delimiter(name) {
        let variable = extract_variable_name("join", &children)?;
        return Ok(Ok(Function::Join { variable, delimiter: delimiter.to_string(), children, line }));
    }
    if name.eq_ignore_ascii_case("url") {
        return Ok(Ok(Function::Url { children }));
    }
    Ok(Err(children))
}

/// MustacheScriptEngine.compile with the template's options: a failure
/// is a ScriptException over the engine's message; any other exception is
/// ScriptService.compile's, naming the script by `label` (`inline script
/// [source]`, `stored script [id]`).
pub(crate) fn compile(source: &str, options: &[(String, String)], label: &str) -> Result<Template, EsException> {
    let option = |key: &str| options.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let encoder = Encoder::for_media_type(option(CONTENT_TYPE_OPTION).unwrap_or("application/json"))?;
    let detect_missing_params = match option(DETECT_MISSING_PARAMS_OPTION) {
        // Booleans.parseBoolean
        Some("true") => true,
        Some("false") | None => false,
        Some(other) => {
            return Err(EsException::illegal_argument(format!(
                "Failed to parse value [{other}] as only [true] or [false] are allowed."
            )))
        }
    };
    match mustache::compile(source, TEMPLATE_NAME, &mut |name, children, line| function_of(name, children, line)) {
        Ok(nodes) => Ok(Template { nodes, encoder, detect_missing_params }),
        Err(CompileError::Mustache(message)) => Err(script_exception(&message, source, "mustache_exception")),
        Err(CompileError::NotFound(message)) => Err(script_exception(&message, source, "mustache_not_found_exception")),
        // ScriptService.compile: an exception that is not a script's
        Err(CompileError::Java { error_type, reason }) => Err(EsException::new(
            "general_script_exception",
            format!("Failed to compile {label} using lang [mustache]"),
            400,
        )
        .with_cause(EsException::java(error_type, reason))),
        Err(CompileError::NotSupported(message)) => Err(EsException::not_supported(message)),
    }
}

/// The name MustacheScriptEngine compiles a template under
const TEMPLATE_NAME: &str = "query-template";

/// A MustacheException of the engine, at a tag's line
fn mustache_error(message: impl std::fmt::Display, line: usize) -> EsException {
    EsException::java("mustache_exception", format!("{message} @[{TEMPLATE_NAME}:{line}]"))
}

/// The value of a name the engine cannot read (an empty one): the
/// StringIndexOutOfBoundsException it meets
fn empty_name_error(line: usize) -> EsException {
    mustache_error("Index 0 out of bounds for length 0", line)
        .with_cause(EsException::java("string_index_out_of_bounds_exception", "Index 0 out of bounds for length 0"))
}

fn failed_to_get(name: &str, line: usize, cause: EsException) -> EsException {
    mustache_error(format!("Failed to get value for {name}"), line).with_cause(cause)
}

/// ScriptException(message, cause, [], source, "mustache") over a
/// MustacheException
pub(crate) fn script_exception(message: &str, source: &str, cause_type: &str) -> EsException {
    let mut out = EsException::new("script_exception", message.to_string(), 400);
    let json = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    out.own_xcontent = Some(format!("\"script_stack\":[],\"script\":{},\"lang\":\"mustache\"", json(source)));
    out.caused_by = Some(Box::new(EsException::java(cause_type, message.to_string())));
    out
}

// ------------------------------------------------------------ the model

/// A map a model offers besides the JSON values: the root of an ingest
/// document, its `_source` and `_ingest` views.
pub(crate) trait MapView<'a> {
    /// Map.getOrDefault(key, NOT_FOUND): None when absent
    fn get(&self, key: &str) -> Option<Value<'a>>;
    /// Object.toString
    fn to_java_string(&self) -> String;
    /// XContentBuilder.map
    fn write_json(&self, out: &mut String) -> Result<(), EsException>;
    /// The map cannot be the value of `.` (an ingest document's root
    /// map, whose view does not support what the engine asks of it)
    fn refuses_dot(&self) -> bool {
        false
    }
}

/// A value of a template's model, coerced as CustomObjectHandler.coerce
/// leaves it
#[derive(Clone)]
pub(crate) enum Value<'a> {
    Node(&'a JNode),
    /// a list's `size`
    Int(usize),
    /// a value that writes as this text (a ZonedDateTime)
    Text(String),
    Map(std::rc::Rc<dyn MapView<'a> + 'a>),
}

/// The template's model: its root map, and how values are written
pub(crate) struct Model<'a> {
    root: Value<'a>,
    encoder: Encoder,
    detect_missing_params: bool,
}

/// Map.getOrDefault over a coerced value: None when it is no map or lacks
/// the key
fn map_get<'a>(scope: &Value<'a>, key: &str) -> Option<Value<'a>> {
    match scope {
        Value::Map(m) => m.get(key),
        Value::Node(n) => match &n.val {
            JVal::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| Value::Node(v)),
            // CollectionMap.get: `size`, or an index; a null element is as
            // absent as a missing one
            JVal::Arr(items) => {
                if key == "size" {
                    return Some(Value::Int(items.len()));
                }
                let index = crate::ingest_doc::java_parse_int(key)?;
                let item = items.get(usize::try_from(index).ok()?)?;
                (!matches!(item.val, JVal::Null)).then_some(Value::Node(item))
            }
            _ => None,
        },
        _ => None,
    }
}

fn is_map(v: &Value) -> bool {
    matches!(v, Value::Map(_)) || matches!(v, Value::Node(n) if matches!(n.val, JVal::Obj(_) | JVal::Arr(_)))
}

fn is_null(v: &Value) -> bool {
    matches!(v, Value::Node(n) if matches!(n.val, JVal::Null))
}

fn missing(name: &str) -> EsException {
    EsException::java("mustache_invalid_parameter_exception", format!("Parameter [{name}] is missing"))
}

impl<'a> Model<'a> {
    pub(crate) fn new(root: Value<'a>, template: &Template) -> Model<'a> {
        Model { root, encoder: template.encoder, detect_missing_params: template.detect_missing_params }
    }

    /// DirectMapBinding.get (and DetectMissingParamsDirectBinding.get,
    /// which fails a variable whose value is missing)
    fn binding_get(&self, scopes: &[Value<'a>], name: &str, variable: bool, line: usize) -> Result<Option<Value<'a>>, EsException> {
        if name == "." {
            // the innermost scope that is not null
            let top = scopes.iter().rev().find(|s| !is_null(s)).cloned();
            if let (true, Some(Value::Map(m))) = (variable, &top) {
                if m.refuses_dot() {
                    let mut uoe = EsException::java("unsupported_operation_exception", "");
                    uoe.null_reason = true;
                    return Err(failed_to_get(name, line, uoe));
                }
            }
            return Ok(top);
        }
        if name.is_empty() || name.starts_with('.') {
            return Err(if variable { failed_to_get(name, line, empty_name_error(line)) } else { empty_name_error(line) });
        }
        let throw = self.detect_missing_params && variable;
        let dot = name.find('.');
        if dot.is_some() {
            // the dotted name as a literal key first
            for scope in scopes.iter().rev() {
                if let Some(found) = map_get(scope, name) {
                    return Ok(Some(found));
                }
            }
        }
        let first = &name[..dot.unwrap_or(name.len())];
        let mut value = scopes.iter().rev().find_map(|scope| map_get(scope, first));
        let Some(dot) = dot else {
            return match value {
                None if throw => Err(missing(name)),
                v => Ok(v.filter(|v| !is_null(v))),
            };
        };
        if value.is_none() && throw {
            return Err(missing(name));
        }
        // String.split("\\.") drops trailing empty parts
        let rest = &name[dot + 1..];
        let mut parts: Vec<&str> = rest.split('.').collect();
        while parts.len() > 1 && parts.last() == Some(&"") {
            parts.pop();
        }
        for part in parts {
            let coerced = match &value {
                Some(v) if is_map(v) => v.clone(),
                _ => return if throw { Err(missing(name)) } else { Ok(None) },
            };
            value = map_get(&coerced, part);
            if value.is_none() && throw {
                return Err(missing(name));
            }
        }
        Ok(value.filter(|v| !is_null(v)))
    }

    /// CustomObjectHandler.stringify: a String as it is, anything else its
    /// toString (a list's as the map of its indices)
    fn stringify(&self, v: &Value) -> String {
        match v {
            Value::Node(n) => match &n.val {
                JVal::Str(s) => s.clone(),
                JVal::Arr(items) => format!(
                    "{{{}}}",
                    items.iter().enumerate().map(|(i, v)| format!("{i}={}", crate::ingest::java_to_string(v))).collect::<Vec<_>>().join(", ")
                ),
                _ => crate::ingest::java_to_string(n),
            },
            Value::Int(i) => i.to_string(),
            Value::Text(t) => t.clone(),
            Value::Map(m) => m.to_java_string(),
        }
    }

    /// XContentBuilder.value / map of a value, for toJson
    fn write_json(&self, v: &Value, out: &mut String) -> Result<(), EsException> {
        match v {
            Value::Node(n) => crate::ingest::write_as_map(n, out),
            Value::Int(i) => {
                out.push_str(&i.to_string());
                Ok(())
            }
            Value::Text(t) => {
                out.push_str(&crate::json::string(t));
                Ok(())
            }
            Value::Map(m) => m.write_json(out),
        }
    }

    /// ToJsonCode.createFunction: an iterable as a JSON array, a map as an
    /// object, anything else stringified; nothing for no value
    fn to_json(&self, resolved: Option<&Value>) -> Result<Option<String>, EsException> {
        let Some(v) = resolved else { return Ok(None) };
        let mut out = String::new();
        match v {
            Value::Node(JNode { val: JVal::Arr(items), .. }) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    crate::ingest::write_as_map(item, &mut out)?;
                }
                out.push(']');
            }
            Value::Node(JNode { val: JVal::Obj(_), .. }) | Value::Map(_) => self.write_json(v, &mut out)?,
            other => return Ok(Some(self.stringify(other))),
        }
        Ok(Some(out))
    }

    /// Render a template over this model: TemplateScript.execute
    pub(crate) fn execute(&self, template: &Template) -> Result<String, EsException> {
        let mut out = String::new();
        let mut scopes = vec![self.root.clone()];
        match mustache::render(&template.nodes, self, &mut scopes, &mut out) {
            Ok(()) => Ok(out),
            // MustacheExecutableScript.execute: the engine's failures as a
            // GeneralScriptException naming the template object
            Err(e) if e.error_type == "mustache_exception" || e.error_type == "mustache_invalid_parameter_exception" => {
                Err(EsException::new("general_script_exception", format!("Error running {}", template.identity()), 400).with_cause(e))
            }
            Err(e) => Err(e),
        }
    }
}

impl<'a> mustache::Model<Function> for Model<'a> {
    type V = Value<'a>;

    fn get(&self, scopes: &[Value<'a>], name: &str, variable: bool, line: usize) -> Result<Option<Value<'a>>, EsException> {
        self.binding_get(scopes, name, variable, line)
    }

    fn shape(&self, value: &Value<'a>) -> Shape<Value<'a>> {
        match value {
            Value::Node(n) => match &n.val {
                JVal::Bool(false) | JVal::Null => Shape::Falsy,
                JVal::Str(s) if s.is_empty() => Shape::Falsy,
                JVal::Arr(items) if items.is_empty() => Shape::Falsy,
                JVal::Arr(items) => Shape::Each(items.iter().map(Value::Node).collect()),
                _ => Shape::Once,
            },
            _ => Shape::Once,
        }
    }

    fn write(&self, value: &Value<'a>, escaped: bool, out: &mut String) -> Result<(), EsException> {
        let text = self.stringify(value);
        if escaped {
            self.encoder.encode(&text, out);
        } else {
            out.push_str(&text);
        }
        Ok(())
    }

    fn ext(&self, ext: &Function, scopes: &mut Vec<Value<'a>>, out: &mut String) -> Result<(), EsException> {
        match ext {
            Function::ToJson { variable } => {
                let resolved = match variable {
                    Some(v) => self.binding_get(scopes, v, false, 0)?,
                    None => None,
                };
                if let Some(s) = self.to_json(resolved.as_ref())? {
                    out.push_str(&s);
                }
            }
            Function::Join { variable, delimiter, children, line } => {
                let resolved = match variable {
                    Some(v) => self.binding_get(scopes, v, false, *line)?,
                    None => None,
                };
                match resolved {
                    Some(Value::Node(JNode { val: JVal::Arr(items), .. })) => {
                        let mut parts = Vec::with_capacity(items.len());
                        for item in items {
                            if matches!(item.val, JVal::Null) {
                                let npe = EsException::java("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"object\" is null");
                                return Err(mustache_error("Function failure", *line).with_cause(npe));
                            }
                            // String.valueOf: no coercion of the items
                            parts.push(crate::ingest::java_to_string(item));
                        }
                        out.push_str(&parts.join(delimiter));
                    }
                    // the section's code, rendered
                    _ => mustache::render(children, self, scopes, out)?,
                }
            }
            Function::Url { children } => {
                for child in children {
                    let mut capture = String::new();
                    mustache::render(std::slice::from_ref(child), self, scopes, &mut capture)?;
                    Encoder::Url.encode(&capture, out);
                }
            }
        }
        Ok(())
    }

    fn check(&self, out: &str) -> Result<(), EsException> {
        if out.len() > MAX_OUTPUT_CHARS && out.chars().count() > MAX_OUTPUT_CHARS {
            return Err(EsException::new("parse_exception", "Mustache script result size limit exceeded", 400));
        }
        Ok(())
    }
}
