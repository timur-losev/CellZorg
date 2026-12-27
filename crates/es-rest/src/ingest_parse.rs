// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/:
//   TerminateProcessor.java, DotExpanderProcessor.java, ConvertProcessor.java,
//   JsonProcessor.java, CsvProcessor.java, CsvParser.java,
//   KeyValueProcessor.java, ForEachProcessor.java (the asynchronous execute
//   CompoundProcessor calls), UriPartsProcessor.java, RecoverFailureDocumentProcessor.java,
// libs/web-utils/src/main/java/org/elasticsearch/web/UriParts.java
// and server/src/main/java/org/elasticsearch/ingest/ConfigurationUtils.java
//   (readList, readOptionalList, readMap)
//
// The ingest processors that turn a field's text into structure (convert,
// json, csv, kv, uri_parts, dot_expander), terminate, recover_failure_document
// (a failure store document back to the one that failed), and foreach, which runs one
// processor over each element of a list or map. Each reads its
// configuration as its factory does and changes the document as its
// execute does, failing with the same messages.
//
// Integer.decode, Integer.parseInt and Long.parseLong are written here
// from their documented contracts (a sign, then decimal digits, or for
// decode `0x` and hexadecimal digits), over ASCII digits: the other
// Unicode digits Character.digit accepts are refused as not numbers.

use core_codec_lucene::java_hash::{hash_map_copy_order, hash_map_order};
use cr_java_regex::Pattern;
use es_data::java_fmt::{java_double, java_float, java_parse_double, java_parse_float};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{class_of, configuration_exception, java_to_string, read_boolean, read_optional_string, read_string, ConfigMap};
use crate::ingest_doc::{class_name, compile_template, is_metadata_key, node, string_node, IngestDoc, MediaType, Template};
use crate::ingest_pipeline::{Kind, Processor};

fn illegal(msg: String) -> EsException {
    EsException::illegal_argument(msg)
}

/// ConfigurationUtils.readStringProperty with a default value.
pub(crate) fn read_string_or(processor_type: &str, tag: Option<&str>, config: &mut ConfigMap, property: &str, default: &str) -> Result<String, EsException> {
    Ok(read_optional_string(Some(processor_type), tag, config, property)?.unwrap_or_else(|| default.to_string()))
}

/// ConfigurationUtils.readOptionalList: None when absent (or null).
pub(crate) fn read_optional_list<'a>(processor_type: &str, tag: Option<&str>, config: &mut ConfigMap<'a>, property: &str) -> Result<Option<&'a [JNode]>, EsException> {
    match config.remove(property) {
        None | Some(JNode { val: JVal::Null, .. }) => Ok(None),
        Some(JNode { val: JVal::Arr(items), .. }) => Ok(Some(items)),
        Some(other) => Err(configuration_exception(
            Some(processor_type),
            tag,
            Some(property),
            &format!("property isn't a list, but of type [{}]", class_of(other)),
        )),
    }
}

/// The strings of a list read as List<String>; an element of another type
/// fails in Elasticsearch where it is first used as a string, a failure
/// not modelled here.
pub(crate) fn string_list(property: &str, items: &[JNode]) -> Result<Vec<String>, EsException> {
    items
        .iter()
        .map(|i| match &i.val {
            JVal::Str(s) => Ok(s.clone()),
            _ => Err(EsException::not_supported(format!("a [{property}] list holding a value other than a string is not supported yet"))),
        })
        .collect()
}

fn long_node(n: i64) -> JNode {
    node(JVal::Num { raw: n.to_string(), is_int: true })
}

// ------------------------------------------------------------ the processors

#[derive(Debug)]
pub(crate) enum Parse {
    Terminate,
    DotExpander { path: Option<String>, field: String, override_enabled: bool },
    Convert { field: String, target_field: String, convert_type: ConvertType, ignore_missing: bool },
    Json(JsonProcessor),
    Csv(CsvProcessor),
    Kv(Box<KvProcessor>),
    UriParts { field: String, target_field: String, remove_if_successful: bool, keep_original: bool, ignore_missing: bool },
    RecoverFailureDocument,
}

impl Parse {
    pub(crate) fn processor_type(&self) -> &'static str {
        match self {
            Parse::Terminate => "terminate",
            Parse::DotExpander { .. } => "dot_expander",
            Parse::Convert { .. } => "convert",
            Parse::Json(_) => "json",
            Parse::Csv(_) => "csv",
            Parse::Kv(_) => "kv",
            Parse::UriParts { .. } => "uri_parts",
            Parse::RecoverFailureDocument => "recover_failure_document",
        }
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        match self {
            Parse::Terminate => {
                doc.terminate();
                Ok(())
            }
            Parse::DotExpander { path, field, override_enabled } => dot_expand(doc, path.as_deref(), field, *override_enabled),
            Parse::Convert { field, target_field, convert_type, ignore_missing } => {
                let Some(old) = doc.get_field_value(field, *ignore_missing)? else {
                    if *ignore_missing {
                        return Ok(());
                    }
                    return Err(illegal(format!("Field [{field}] is null, cannot be converted to type [{}]", convert_type.name())));
                };
                let new = match &old.val {
                    JVal::Arr(items) => node(JVal::Arr(items.iter().map(|v| convert_type.convert(v)).collect::<Result<_, _>>()?)),
                    _ => convert_type.convert(&old)?,
                };
                doc.set_field_value(target_field, new)
            }
            Parse::Json(p) => p.execute(doc),
            Parse::Csv(p) => p.execute(doc),
            Parse::Kv(p) => p.execute(doc),
            Parse::UriParts { field, target_field, remove_if_successful, keep_original, ignore_missing } => {
                let value = doc.get_field_string(field, *ignore_missing)?;
                let Some(value) = value else {
                    if *ignore_missing {
                        return Ok(());
                    }
                    // new URI(null)
                    return Err(EsException { status: 500, null_reason: true, ..EsException::java("null_pointer_exception", "") });
                };
                let mut parts = uri_parts(&value)?;
                if *keep_original {
                    parts.push(("original".to_string(), string_node(&value)));
                }
                if *remove_if_successful && target_field != field {
                    doc.remove_field(field, false)?;
                }
                doc.set_field_value(target_field, node(JVal::Obj(parts)))
            }
            Parse::RecoverFailureDocument => recover_failure_document(doc),
        }
    }
}

/// TerminateProcessor.Factory.create
pub(crate) fn create_terminate(_tag: Option<&str>, _config: &mut ConfigMap) -> Result<Kind, EsException> {
    Ok(Kind::Parse(Parse::Terminate))
}

// ------------------------------------------------------------ dot_expander

/// DotExpanderProcessor.Factory.create: the field's checks fail with the
/// tag key where the processor type belongs (as Elasticsearch builds them)
pub(crate) fn create_dot_expander(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "dot_expander";
    const TAG_KEY: &str = "tag";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    if !field.contains('.') && field != "*" {
        return Err(configuration_exception(Some(TAG_KEY), tag, Some("field"), "field does not contain a dot and is not a wildcard"));
    }
    if field.starts_with('.') || field.ends_with('.') {
        return Err(configuration_exception(Some(TAG_KEY), tag, Some("field"), "Field can't start or end with a dot"));
    }
    if field.contains("..") {
        return Err(configuration_exception(Some(TAG_KEY), tag, Some("field"), "No space between dots"));
    }
    let path = read_optional_string(Some(TYPE), tag, config, "path")?;
    let override_enabled = read_boolean(Some(TYPE), tag, config, "override", false)?;
    Ok(Kind::Parse(Parse::DotExpander { path, field, override_enabled }))
}

/// DotExpanderProcessor.execute
fn dot_expand(doc: &mut IngestDoc, path: Option<&str>, field: &str, override_enabled: bool) -> Result<(), EsException> {
    let prefixed = |key: &str| match path {
        Some(p) => format!("{p}.{key}"),
        None => key.to_string(),
    };
    if field == "*" {
        // the keys of the map (a HashMap) in its order, copied first
        let keys: Vec<String> = {
            let fields = doc.map_fields_mut(path)?;
            let names: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
            hash_map_order(&names).into_iter().map(|i| names[i].to_string()).collect()
        };
        for key in keys {
            if key.find('.').is_some_and(|i| i > 0) {
                expand_dot(doc, path, &prefixed(&key), &key, override_enabled)?;
            }
        }
        Ok(())
    } else {
        // the map is read (and so must exist) before anything else
        doc.map_fields_mut(path)?;
        expand_dot(doc, path, &prefixed(field), field, override_enabled)
    }
}

fn expand_dot(doc: &mut IngestDoc, path: Option<&str>, to_expand: &str, key: &str, override_enabled: bool) -> Result<(), EsException> {
    if !doc.map_fields_mut(path)?.iter().any(|(k, _)| k == key) {
        return Ok(());
    }
    let take = |doc: &mut IngestDoc| -> Result<JNode, EsException> {
        let fields = doc.map_fields_mut(path)?;
        let i = fields.iter().position(|(k, _)| k == key).expect("checked above");
        Ok(fields.remove(i).1)
    };
    if doc.has_field(to_expand)? {
        let value = take(doc)?;
        return if override_enabled { doc.set_field_value(to_expand, value) } else { doc.append_field_value(to_expand, value, true, false) };
    }
    for (index, _) in to_expand.match_indices('.') {
        let partial = &to_expand[..index];
        if !doc.has_field(partial)? {
            break;
        }
        let value = doc.get_field_value(partial, false)?;
        if !matches!(value.map(|v| v.val), Some(JVal::Obj(_))) {
            return Err(illegal(format!("cannot expand [{to_expand}], because [{partial}] is not an object field, but a value field")));
        }
    }
    let value = take(doc)?;
    doc.set_field_value(to_expand, value)
}

// ------------------------------------------------------------ convert

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ConvertType {
    Integer,
    Long,
    Double,
    Float,
    Boolean,
    Ip,
    String,
    Auto,
}

/// ConvertProcessor.Factory.create
pub(crate) fn create_convert(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "convert";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let type_property = read_string(Some(TYPE), tag, config, "type")?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", &field)?;
    // Type.valueOf(type.toUpperCase(Locale.ROOT))
    let convert_type = match type_property.to_uppercase().as_str() {
        "INTEGER" => ConvertType::Integer,
        "LONG" => ConvertType::Long,
        "DOUBLE" => ConvertType::Double,
        "FLOAT" => ConvertType::Float,
        "BOOLEAN" => ConvertType::Boolean,
        "IP" => ConvertType::Ip,
        "STRING" => ConvertType::String,
        "AUTO" => ConvertType::Auto,
        _ => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("type"),
                &format!("type [{type_property}] not supported, cannot convert field."),
            ))
        }
    };
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    Ok(Kind::Parse(Parse::Convert { field, target_field, convert_type, ignore_missing }))
}

/// A sign and ASCII decimal digits (or, `hex`, hexadecimal ones), within
/// [min, max]: Integer/Long.parseInt with a radix.
fn parse_radix(s: &str, radix: u32, min: i64, max: i64) -> Option<i64> {
    let (negative, digits) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    for c in digits.chars() {
        value = value * radix as i128 + c.to_digit(radix)? as i128;
        if value > max as i128 + 1 {
            return None;
        }
    }
    let value = if negative { -value } else { value };
    (min as i128..=max as i128).contains(&value).then_some(value as i64)
}

/// Integer.decode / Long.decode of a text that starts with `0x` or `-0x`
/// (the only ones the convert processor decodes).
fn decode_hex(s: &str, min: i64, max: i64) -> Option<i64> {
    let (negative, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let digits = rest.strip_prefix("0x")?;
    if digits.starts_with(['-', '+']) {
        // "Sign character in wrong position"
        return None;
    }
    parse_radix(&format!("{}{digits}", if negative { "-" } else { "" }), 16, min, max)
}

impl ConvertType {
    fn name(self) -> &'static str {
        match self {
            ConvertType::Integer => "integer",
            ConvertType::Long => "long",
            ConvertType::Double => "double",
            ConvertType::Float => "float",
            ConvertType::Boolean => "boolean",
            ConvertType::Ip => "ip",
            ConvertType::String => "string",
            ConvertType::Auto => "auto",
        }
    }

    /// Type.convert
    fn convert(self, value: &JNode) -> Result<JNode, EsException> {
        if matches!(value.val, JVal::Null) && self != ConvertType::Auto {
            // value.toString() on a null element of a list
            let reason = if self == ConvertType::Ip {
                r#"Cannot invoke "String.length()" because "ipString" is null"#
            } else {
                r#"Cannot invoke "Object.toString()" because "value" is null"#
            };
            return Err(EsException { status: 500, ..EsException::java("null_pointer_exception", reason) });
        }
        let text = || java_to_string(value);
        let unable = |to: &str| illegal(format!("unable to convert [{}] to {to}", java_to_string(value)));
        match self {
            ConvertType::Integer | ConvertType::Long => {
                let (min, max, to) = if self == ConvertType::Integer {
                    (i32::MIN as i64, i32::MAX as i64, "integer")
                } else {
                    (i64::MIN, i64::MAX, "long")
                };
                let s = text();
                let parsed = if s.starts_with("0x") || s.starts_with("-0x") { decode_hex(&s, min, max) } else { parse_radix(&s, 10, min, max) };
                parsed.map(long_node).ok_or_else(|| unable(to))
            }
            ConvertType::Double => match java_parse_double(&text()) {
                Ok(d) => Ok(double_node(d)),
                Err(_) => Err(unable("double")),
            },
            ConvertType::Float => match java_parse_float(&text()) {
                Ok(f) => Ok(float_node(f)),
                Err(_) => Err(unable("float")),
            },
            ConvertType::Boolean => {
                let s = text();
                if s.eq_ignore_ascii_case("true") {
                    Ok(node(JVal::Bool(true)))
                } else if s.eq_ignore_ascii_case("false") {
                    Ok(node(JVal::Bool(false)))
                } else {
                    Err(illegal(format!("[{s}] is not a boolean value, cannot convert to boolean")))
                }
            }
            ConvertType::Ip => {
                let JVal::Str(s) = &value.val else {
                    let class = class_name(value);
                    let reason = format!(
                        "class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')"
                    );
                    return Err(EsException { status: 500, ..EsException::java("class_cast_exception", reason) });
                };
                es_data::inet::for_string(s).map_err(illegal)?;
                Ok(value.clone())
            }
            ConvertType::String => Ok(string_node(&text())),
            ConvertType::Auto => {
                if !matches!(value.val, JVal::Str(_)) {
                    return Ok(value.clone());
                }
                for t in [ConvertType::Boolean, ConvertType::Integer, ConvertType::Long, ConvertType::Float, ConvertType::Double] {
                    if let Ok(v) = t.convert(value) {
                        return Ok(v);
                    }
                }
                Ok(value.clone())
            }
        }
    }
}

/// A Double as the document holds it (one that is not finite is written
/// as a string, Jackson's QUOTE_NON_NUMERIC_NUMBERS).
fn double_node(d: f64) -> JNode {
    if d.is_finite() {
        node(JVal::Num { raw: java_double(d), is_int: false })
    } else {
        string_node(&java_double(d))
    }
}

fn float_node(f: f32) -> JNode {
    if f.is_finite() {
        node(JVal::Num { raw: java_float(f), is_int: false })
    } else {
        string_node(&java_float(f))
    }
}

// ------------------------------------------------------------ json

#[derive(Debug)]
pub(crate) struct JsonProcessor {
    field: String,
    target_field: String,
    add_to_root: bool,
    merge: bool,
    allow_duplicate_keys: bool,
    strict_json_parsing: bool,
}

/// JsonProcessor.Factory.create
pub(crate) fn create_json(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "json";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_optional_string(Some(TYPE), tag, config, "target_field")?;
    let add_to_root = read_boolean(Some(TYPE), tag, config, "add_to_root", false)?;
    let allow_duplicate_keys = read_boolean(Some(TYPE), tag, config, "allow_duplicate_keys", false)?;
    let strategy = read_optional_string(Some(TYPE), tag, config, "add_to_root_conflict_strategy")?;
    let merge = match strategy.as_deref().map(str::to_uppercase).as_deref() {
        None | Some("REPLACE") => false,
        Some("MERGE") => true,
        Some(_) => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("add_to_root_conflict_strategy"),
                &format!("conflict strategy [{}] not supported, cannot convert field.", strategy.unwrap_or_default()),
            ))
        }
    };
    if add_to_root && target_field.is_some() {
        return Err(configuration_exception(Some(TYPE), tag, Some("target_field"), "Cannot set a target field while also setting `add_to_root` to true"));
    }
    if !add_to_root && strategy.is_some() {
        return Err(configuration_exception(
            Some(TYPE),
            tag,
            Some("add_to_root_conflict_strategy"),
            "Cannot set `add_to_root_conflict_strategy` if `add_to_root` is false",
        ));
    }
    let strict_json_parsing = read_boolean(Some(TYPE), tag, config, "strict_json_parsing", true)?;
    let target_field = target_field.unwrap_or_else(|| field.clone());
    Ok(Kind::Parse(Parse::Json(JsonProcessor { field, target_field, add_to_root, merge, allow_duplicate_keys, strict_json_parsing })))
}

/// JsonProcessor.apply(Object, allowDuplicateKeys, strictJsonParsing): the
/// value's text (Object.toString, "null" for null) read as one JSON value.
pub(crate) fn parse_json(value: Option<&JNode>, allow_duplicate_keys: bool, strict: bool) -> Result<JNode, EsException> {
    let text = match value {
        None => "null".to_string(),
        Some(v) => java_to_string(v),
    };
    parse_json_text(&text, allow_duplicate_keys, strict)
}

/// parse_json of a value's text.
pub(crate) fn parse_json_text(text: &str, allow_duplicate_keys: bool, strict: bool) -> Result<JNode, EsException> {
    let bytes = text.as_bytes();
    let start = es_data::json::skip_insignificant(bytes, 0).map_err(crate::admin::body_parse_error)?;
    if start == bytes.len() {
        // no token at all: null (and nothing after it)
        return Ok(node(JVal::Null));
    }
    let (parsed, end) = es_data::json::parse_prefix_with(bytes, 0, allow_duplicate_keys).map_err(crate::admin::body_parse_error)?;
    if strict {
        let message = format!("The input {text} is not valid JSON and the strict_json_parsing parameter is true");
        let next = es_data::json::skip_insignificant(bytes, end).map_err(|e| illegal(message.clone()).with_cause(crate::admin::body_parse_error(e)))?;
        if next < bytes.len() {
            // the next token: one that does not read fails with its cause
            return Err(match es_data::json::parse_prefix_with(bytes, next, allow_duplicate_keys) {
                Ok(_) => illegal(message),
                Err(e) => illegal(message).with_cause(crate::admin::body_parse_error(e)),
            });
        }
    }
    Ok(strip_locations(parsed))
}

/// The value as the document keeps it (no source location).
fn strip_locations(n: JNode) -> JNode {
    let val = match n.val {
        JVal::Arr(items) => JVal::Arr(items.into_iter().map(strip_locations).collect()),
        JVal::Obj(fields) => JVal::Obj(fields.into_iter().map(|(k, v)| (k, strip_locations(v))).collect()),
        other => other,
    };
    node(val)
}

/// JsonProcessor.recursiveMerge over a map's entries.
pub(crate) fn recursive_merge(target: &mut Vec<(String, JNode)>, from: Vec<(String, JNode)>) {
    for (key, from_value) in from {
        match target.iter_mut().find(|(k, _)| *k == key) {
            Some((_, target_value)) => match (&mut target_value.val, from_value.val) {
                (JVal::Obj(t), JVal::Obj(f)) => recursive_merge(t, f),
                (_, f) => *target_value = node(f),
            },
            None => target.push((key, from_value)),
        }
    }
}

impl JsonProcessor {
    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let value = doc.get_field_value(&self.field, false)?;
        let parsed = parse_json(value.as_ref(), self.allow_duplicate_keys, self.strict_json_parsing)?;
        if !self.add_to_root {
            return doc.set_field_value(&self.target_field, parsed);
        }
        // mergeParsedJson into the ctx map: a metadata key sets the
        // metadata, any other the source's key as it is
        let JVal::Obj(fields) = parsed.val else {
            return Err(illegal("cannot add non-map fields to root of document".into()));
        };
        let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        let order = hash_map_order(&keys);
        let mut slots: Vec<Option<(String, JNode)>> = fields.into_iter().map(Some).collect();
        for i in order {
            let (key, value) = slots[i].take().expect("each once");
            if is_metadata_key(&key) {
                doc.set_field_value(&key, value)?;
                continue;
            }
            let target_is_map = matches!(doc.source_get(&key).map(|v| &v.val), Some(JVal::Obj(_)));
            match (self.merge && target_is_map, value.val) {
                (true, JVal::Obj(from)) => {
                    if let Some(JVal::Obj(target)) = doc.map_fields_mut(None)?.iter_mut().find(|(k, _)| *k == key).map(|(_, v)| &mut v.val) {
                        recursive_merge(target, from);
                    }
                }
                (_, v) => doc.source_put(&key, node(v)),
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------ csv

#[derive(Debug)]
pub(crate) struct CsvProcessor {
    field: String,
    headers: Vec<String>,
    trim: bool,
    quote: u16,
    separator: u16,
    ignore_missing: bool,
    empty_value: Option<JNode>,
}

/// CsvProcessor.Factory.create
pub(crate) fn create_csv(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "csv";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let quote: Vec<u16> = read_string_or(TYPE, tag, config, "quote", "\"")?.encode_utf16().collect();
    if quote.len() != 1 {
        return Err(configuration_exception(Some(TYPE), tag, Some("quote"), "quote has to be single character like \" or '"));
    }
    let separator: Vec<u16> = read_string_or(TYPE, tag, config, "separator", ",")?.encode_utf16().collect();
    if separator.len() != 1 {
        return Err(configuration_exception(Some(TYPE), tag, Some("separator"), "separator has to be single character like , or ;"));
    }
    let trim = read_boolean(Some(TYPE), tag, config, "trim", false)?;
    let empty_value = if config.contains_key("empty_value") {
        match config.remove("empty_value") {
            Some(JNode { val: JVal::Null, .. }) | None => {
                return Err(configuration_exception(Some(TYPE), tag, Some("empty_value"), "required property is missing"))
            }
            Some(v) => Some(strip_locations(v.clone())),
        }
    } else {
        None
    };
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let headers = match read_optional_list(TYPE, tag, config, "target_fields")? {
        None => return Err(configuration_exception(Some(TYPE), tag, Some("target_fields"), "required property is missing")),
        Some(items) => string_list("target_fields", items)?,
    };
    if headers.is_empty() {
        return Err(configuration_exception(Some(TYPE), tag, Some("target_fields"), "target fields list can't be empty"));
    }
    Ok(Kind::Parse(Parse::Csv(CsvProcessor { field, headers, trim, quote: quote[0], separator: separator[0], ignore_missing, empty_value })))
}

impl CsvProcessor {
    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        if self.headers.is_empty() {
            return Ok(());
        }
        let Some(line) = doc.get_field_string(&self.field, self.ignore_missing)? else {
            if self.ignore_missing {
                return Ok(());
            }
            return Err(illegal(format!("field [{}] is null, cannot process it.", self.field)));
        };
        let line: Vec<u16> = line.encode_utf16().collect();
        CsvParser { p: self, doc, line: &line, builder: Vec::new(), state: CsvState::Start, current_header: 0, start: 0, index: 0 }.process()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CsvState {
    Start,
    Unquoted,
    Quoted,
    QuotedEnd,
}

/// CsvParser: the line's UTF-16 units through the states of a CSV field,
/// each field set on its header as it ends.
struct CsvParser<'a> {
    p: &'a CsvProcessor,
    doc: &'a mut IngestDoc,
    line: &'a [u16],
    builder: Vec<u16>,
    state: CsvState,
    current_header: usize,
    start: usize,
    index: usize,
}

const LF: u16 = b'\n' as u16;
const CR: u16 = b'\r' as u16;

fn is_csv_whitespace(c: u16) -> bool {
    c == b' ' as u16 || c == b'\t' as u16
}

impl CsvParser<'_> {
    fn process(mut self) -> Result<(), EsException> {
        let length = self.line.len();
        while self.index < length {
            match self.state {
                CsvState::Start => {
                    if self.process_start()? {
                        return Ok(());
                    }
                }
                CsvState::Unquoted => {
                    if self.process_unquoted()? {
                        return Ok(());
                    }
                }
                CsvState::Quoted => self.process_quoted(),
                CsvState::QuotedEnd => {
                    if self.process_quoted_end()? {
                        return Ok(());
                    }
                }
            }
            self.index += 1;
        }
        match self.state {
            CsvState::Unquoted => {
                self.set_field(length)?;
            }
            CsvState::QuotedEnd => {
                self.set_field(length - 1)?;
            }
            CsvState::Quoted => return Err(illegal("Unmatched quote".into())),
            CsvState::Start => {}
        }
        Ok(())
    }

    fn process_start(&mut self) -> Result<bool, EsException> {
        while self.index < self.line.len() {
            let c = self.line[self.index];
            if c == self.p.quote {
                self.state = CsvState::Quoted;
                self.builder.clear();
                self.start = self.index + 1;
                return Ok(false);
            } else if c == self.p.separator {
                self.start += 1;
                self.builder.clear();
                if self.set_field(self.start)? {
                    return Ok(true);
                }
            } else if is_csv_whitespace(c) {
                if self.p.trim {
                    self.start += 1;
                }
            } else {
                self.state = CsvState::Unquoted;
                self.builder.clear();
                return Ok(false);
            }
            self.index += 1;
        }
        Ok(true)
    }

    fn process_unquoted(&mut self) -> Result<bool, EsException> {
        let mut space_count = 0;
        while self.index < self.line.len() {
            let c = self.line[self.index];
            if c == LF || c == CR || c == self.p.quote {
                return Err(illegal(format!("Illegal character inside unquoted field at {}", self.index)));
            } else if c == self.p.separator {
                self.state = CsvState::Start;
                if self.set_field(self.index - space_count)? {
                    return Ok(true);
                }
                self.start = self.index + 1;
                return Ok(false);
            } else if self.p.trim && is_csv_whitespace(c) {
                space_count += 1;
            } else {
                space_count = 0;
            }
            self.index += 1;
        }
        Ok(false)
    }

    fn process_quoted(&mut self) {
        while self.index < self.line.len() {
            if self.line[self.index] == self.p.quote {
                self.state = CsvState::QuotedEnd;
                break;
            }
            self.index += 1;
        }
    }

    fn process_quoted_end(&mut self) -> Result<bool, EsException> {
        let c = self.line[self.index];
        if c == self.p.quote {
            self.builder.extend_from_slice(&self.line[self.start..self.index - 1]);
            self.builder.push(self.p.quote);
            self.start = self.index + 1;
            self.state = CsvState::Quoted;
            return Ok(false);
        }
        let mut should_set_field = true;
        while self.index < self.line.len() {
            let c = self.line[self.index];
            if c == self.p.separator {
                if should_set_field && self.set_field(self.index - 1)? {
                    return Ok(true);
                }
                self.start = self.index + 1;
                self.state = CsvState::Start;
                return Ok(false);
            } else if is_csv_whitespace(c) {
                if should_set_field {
                    if self.set_field(self.index - 1)? {
                        return Ok(true);
                    }
                    should_set_field = false;
                }
            } else {
                let shown = String::from_utf16_lossy(&[c]);
                return Err(illegal(format!("character '{shown}' after quoted field at {}", self.index)));
            }
            self.index += 1;
        }
        Ok(true)
    }

    fn set_field(&mut self, end: usize) -> Result<bool, EsException> {
        // an empty builder: the line's slice alone (the builder left
        // empty); else the slice appended to the builder
        let was_empty = self.builder.is_empty();
        let mut value = std::mem::take(&mut self.builder);
        value.extend_from_slice(&self.line[self.start..end]);
        if !was_empty {
            self.builder = value.clone();
        }
        let header = &self.p.headers[self.current_header];
        if !value.is_empty() {
            self.doc.set_field_value(header, string_node(&String::from_utf16_lossy(&value)))?;
        } else if let Some(empty) = &self.p.empty_value {
            self.doc.set_field_value(header, empty.clone())?;
        }
        self.current_header += 1;
        Ok(self.current_header == self.p.headers.len())
    }
}

// ------------------------------------------------------------ kv

#[derive(Debug)]
pub(crate) struct KvProcessor {
    field: Template,
    target_field: Option<Template>,
    field_split: Splitter,
    value_split: Splitter,
    value_split_text: String,
    include_keys: Option<Vec<String>>,
    exclude_keys: Option<Vec<String>>,
    ignore_missing: bool,
    trim_key: Option<Pattern>,
    trim_value: Option<Pattern>,
    strip_brackets: bool,
    prefix: Option<String>,
}

/// buildSplitter: a pattern of more than one character (but an escaped
/// one) compiled at once; any other split with String.split, whose
/// pattern compiles where it is used.
#[derive(Debug)]
struct Splitter {
    text: String,
    compiled: Option<Pattern>,
}

impl Splitter {
    fn new(split: &str) -> Result<Splitter, EsException> {
        let units: Vec<u16> = split.encode_utf16().collect();
        let compiled = if units.len() > 2 || (units.len() == 2 && units[0] != b'\\' as u16) {
            Some(crate::ingest_mutate::compile_pattern(split)?)
        } else {
            None
        };
        Ok(Splitter { text: split.to_string(), compiled })
    }

    fn split(&self, value: &str, limit: i32) -> Result<Vec<String>, EsException> {
        match &self.compiled {
            Some(p) => crate::ingest_mutate::pattern_split(p, value, limit),
            None => crate::ingest_mutate::java_split(value, &self.text, limit),
        }
    }
}

/// buildTrimmer's pattern: the characters at either end.
fn trimmer(trim: &str) -> Result<Pattern, EsException> {
    crate::ingest_mutate::compile_pattern(&format!("(^([{trim}]+))|([{trim}]+$)"))
}

/// KeyValueProcessor.Factory.create
pub(crate) fn create_kv(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "kv";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let field = compile_template(TYPE, tag, "field", &field, MediaType::Json)?;
    let target_field = match read_optional_string(Some(TYPE), tag, config, "target_field")? {
        Some(t) => Some(compile_template(TYPE, tag, "target_field", &t, MediaType::Json)?),
        None => None,
    };
    let field_split = read_string(Some(TYPE), tag, config, "field_split")?;
    let value_split = read_string(Some(TYPE), tag, config, "value_split")?;
    let trim_key = read_optional_string(Some(TYPE), tag, config, "trim_key")?;
    let trim_value = read_optional_string(Some(TYPE), tag, config, "trim_value")?;
    let prefix = read_optional_string(Some(TYPE), tag, config, "prefix")?;
    let strip_brackets = read_boolean(Some(TYPE), tag, config, "strip_brackets", false)?;
    let include_keys = read_optional_list(TYPE, tag, config, "include_keys")?.map(|l| keys_of(l)).transpose()?;
    let exclude_keys = read_optional_list(TYPE, tag, config, "exclude_keys")?.map(|l| keys_of(l)).transpose()?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    // the constructor's buildExecution: the splitters, then the trimmers
    Ok(Kind::Parse(Parse::Kv(Box::new(KvProcessor {
        field,
        target_field,
        field_split: Splitter::new(&field_split)?,
        value_split: Splitter::new(&value_split)?,
        value_split_text: value_split,
        include_keys,
        exclude_keys,
        ignore_missing,
        trim_key: trim_key.as_deref().map(trimmer).transpose()?,
        trim_value: trim_value.as_deref().map(trimmer).transpose()?,
        strip_brackets,
        prefix,
    }))))
}

/// Set.copyOf of the keys: a null one fails, one of another type matches
/// no key.
fn keys_of(items: &[JNode]) -> Result<Vec<String>, EsException> {
    let mut keys = Vec::new();
    for item in items {
        match &item.val {
            JVal::Str(s) => keys.push(s.clone()),
            JVal::Null => return Err(EsException { status: 500, null_reason: true, ..EsException::java("null_pointer_exception", "") }),
            _ => {}
        }
    }
    Ok(keys)
}

/// replaceAll(pattern, "") on a text.
fn remove_all(pattern: &Pattern, text: &str) -> Result<String, EsException> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let out = pattern.matcher(units, None).replace_all("").map_err(crate::ingest_mutate::regex_match_error)?;
    Ok(String::from_utf16_lossy(&out))
}

fn strip_brackets_pattern() -> &'static Pattern {
    static P: std::sync::OnceLock<Pattern> = std::sync::OnceLock::new();
    P.get_or_init(|| Pattern::compile(r#"(^[\(\[<"'])|([\]\)>"']$)"#, 0).ok().expect("a valid pattern"))
}

impl KvProcessor {
    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let target = match &self.target_field {
            Some(t) => doc.render(t)?,
            None => String::new(),
        };
        let key_prefix = self.prefix.as_deref().unwrap_or("");
        let path_prefix = if target.is_empty() { key_prefix.to_string() } else { format!("{target}.{key_prefix}") };
        let path = doc.render(&self.field)?;
        if path.is_empty() || !doc.has_field_checked(&path, true)? {
            if self.ignore_missing {
                return Ok(());
            }
            return Err(illegal(format!("field [{path}] doesn't exist")));
        }
        let Some(value) = doc.get_field_string(&path, self.ignore_missing)? else {
            if self.ignore_missing {
                return Ok(());
            }
            return Err(illegal(format!("field [{path}] is null, cannot extract key-value pairs.")));
        };
        for part in self.field_split.split(&value, 0)? {
            let kv = self.value_split.split(&part, 2)?;
            if kv.len() != 2 {
                return Err(illegal(format!("field [{path}] does not contain value_split [{}]", self.value_split_text)));
            }
            let key = match &self.trim_key {
                Some(p) => remove_all(p, &kv[0])?,
                None => kv[0].clone(),
            };
            let included = self.include_keys.as_ref().is_none_or(|keys| keys.contains(&key));
            let excluded = self.exclude_keys.as_ref().is_some_and(|keys| keys.contains(&key));
            if !included || excluded {
                continue;
            }
            let mut v = kv[1].clone();
            if self.strip_brackets {
                v = remove_all(strip_brackets_pattern(), &v)?;
            }
            if let Some(p) = &self.trim_value {
                v = remove_all(p, &v)?;
            }
            let target_field = format!("{path_prefix}{key}");
            if doc.has_field(&target_field)? {
                doc.append_field_value(&target_field, string_node(&v), true, false)?;
            } else {
                doc.set_field_value(&target_field, string_node(&v))?;
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------ uri_parts

/// UriPartsProcessor.Factory.create
pub(crate) fn create_uri_parts(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "uri_parts";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", "url")?;
    let remove_if_successful = read_boolean(Some(TYPE), tag, config, "remove_if_successful", false)?;
    let keep_original = read_boolean(Some(TYPE), tag, config, "keep_original", true)?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    Ok(Kind::Parse(Parse::UriParts { field, target_field, remove_if_successful, keep_original, ignore_missing }))
}

/// UriParts.parse: the parts of a URI java.net.URI reads; one it refuses
/// is read as a java.net.URL, which this node does only so far as to see
/// that the URL constructor fails too (no protocol, or one the JDK has
/// no handler for).
pub(crate) fn uri_parts(text: &str) -> Result<Vec<(String, JNode)>, EsException> {
    use es_data::java_uri;
    let uri = match java_uri::parse(text) {
        Ok(uri) => uri,
        Err(_) => {
            if java_uri::url_protocol(text).is_some_and(|p| java_uri::URL_PROTOCOLS.contains(&p.as_str())) {
                return Err(EsException::not_supported(format!(
                    "reading [{text}], which is not a java.net.URI, as a java.net.URL is not supported yet"
                )));
            }
            return Err(illegal(format!("unable to parse URI [{text}]")));
        }
    };
    let mut parts = Vec::new();
    let mut put = |key: &str, value: JNode| parts.push((key.to_string(), value));
    if let Some(domain) = &uri.host {
        put("domain", string_node(domain));
    }
    if let Some(fragment) = &uri.fragment {
        put("fragment", string_node(fragment));
    }
    if let Some(path) = &uri.path {
        put("path", string_node(path));
        if let Some(slash) = path.rfind('/') {
            let last_segment = &path[slash..];
            if let Some(period) = last_segment.rfind('.') {
                put("extension", string_node(&last_segment[period + 1..]));
            }
        }
    }
    if uri.port >= 0 {
        put("port", long_node(uri.port as i64));
    }
    if let Some(query) = &uri.query {
        put("query", string_node(query));
    }
    if let Some(scheme) = &uri.scheme {
        put("scheme", string_node(scheme));
    }
    if let Some(user_info) = &uri.user_info {
        put("user_info", string_node(user_info));
        if let Some(colon) = user_info.find(':') {
            put("username", string_node(&user_info[..colon]));
            put("password", string_node(&user_info[colon + 1..]));
        }
    }
    Ok(parts)
}

// ------------------------------------------------------------ recover_failure_document

/// RecoverFailureDocumentProcessor.Factory.create
pub(crate) fn create_recover_failure_document(_tag: Option<&str>, _config: &mut ConfigMap) -> Result<Kind, EsException> {
    Ok(Kind::Parse(Parse::RecoverFailureDocument))
}

/// The ClassCastException of a cast to `to`.
fn class_cast(value: &JNode, to: &str) -> EsException {
    let class = class_name(value);
    let reason = format!("class {class} cannot be cast to class {to} ({class} and {to} are in module java.base of loader 'bootstrap')");
    EsException { status: 500, ..EsException::java("class_cast_exception", reason) }
}

/// RecoverFailureDocumentProcessor.execute
fn recover_failure_document(doc: &mut IngestDoc) -> Result<(), EsException> {
    const PREFIX: &str = "failure store document has unexpected structure, missing required";
    if !doc.has_field("document")? {
        return Err(illegal(format!("{PREFIX} [document] field")));
    }
    if !doc.has_field("document.source")? {
        return Err(illegal(format!("{PREFIX} [document.source] field")));
    }
    if !doc.has_field("error")? {
        return Err(illegal(format!("{PREFIX} [error] field")));
    }
    // storePreRecoveryData: the ctx map's entries, the document's without
    // its source
    let mut pre_recovery: Vec<(String, JNode)> = Vec::new();
    for (key, value) in doc.source_fields().iter().chain(doc.meta_entries()) {
        let value = match (&**key, &value.val) {
            ("document", JVal::Obj(fields)) => node(JVal::Obj(fields.iter().filter(|(k, _)| k != "source").cloned().collect())),
            _ => value.clone(),
        };
        pre_recovery.push((key.clone(), value));
    }
    ingest_put(doc, "pre_recovery", Some(node(JVal::Obj(pre_recovery))));
    let failed = match doc.get_field_value("document", false)? {
        Some(JNode { val: JVal::Obj(fields), .. }) => fields,
        Some(other) => return Err(illegal(format!("field [document] of type [{}] cannot be cast to [java.util.Map]", class_name(&other)))),
        None => return Err(EsException { status: 500, null_reason: true, ..EsException::java("null_pointer_exception", "") }),
    };
    let get = |key: &str| failed.iter().find(|(k, _)| k == key).map(|(_, v)| v).filter(|v| !matches!(v.val, JVal::Null));
    for (key, metadata) in [("index", "_index"), ("routing", "_routing"), ("id", "_id")] {
        match get(key) {
            None => {}
            Some(JNode { val: JVal::Str(s), .. }) => doc.set_field_value(metadata, string_node(s))?,
            Some(other) => return Err(class_cast(other, "java.lang.String")),
        }
    }
    let source = match get("source") {
        Some(JNode { val: JVal::Obj(fields), .. }) => fields.clone(),
        Some(other) => return Err(class_cast(other, "java.util.Map")),
        // putAll(null)
        None => return Err(EsException { status: 500, null_reason: true, ..EsException::java("null_pointer_exception", "") }),
    };
    let fields = doc.map_fields_mut(None)?;
    fields.clear();
    fields.extend(source);
    Ok(())
}

// ------------------------------------------------------------ foreach

#[derive(Debug)]
pub(crate) struct ForEach {
    field: String,
    processor: Processor,
    ignore_missing: bool,
}

/// ForEachProcessor.Factory.create
pub(crate) fn create_foreach(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "foreach";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let entries = match config.remove("processor") {
        None | Some(JNode { val: JVal::Null, .. }) => {
            return Err(configuration_exception(Some(TYPE), tag, Some("processor"), "required property is missing"))
        }
        Some(JNode { val: JVal::Obj(entries), .. }) => entries,
        Some(other) => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("processor"),
                &format!("property isn't a map, but of type [{}]", class_of(other)),
            ))
        }
    };
    if entries.len() != 1 {
        return Err(configuration_exception(Some(TYPE), tag, Some("processor"), "Must specify exactly one processor type"));
    }
    let (processor_type, value) = &entries[0];
    let processor = crate::ingest::read_processor(processor_type, value)?;
    Ok(Kind::ForEach(Box::new(ForEach { field, processor, ignore_missing })))
}

/// Map.put on the `_ingest` map: the value it had (None for none or null)
fn ingest_put(doc: &mut IngestDoc, key: &str, value: Option<JNode>) -> Option<JNode> {
    let value = value.unwrap_or_else(|| node(JVal::Null));
    let map = doc.ingest_map_mut();
    let previous = match map.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => Some(std::mem::replace(v, value)),
        None => {
            map.push((key.to_string(), value));
            None
        }
    };
    previous.filter(|v| !matches!(v.val, JVal::Null))
}

fn ingest_get(doc: &mut IngestDoc, key: &str) -> Option<JNode> {
    doc.ingest_map_mut().iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).filter(|v| !matches!(v.val, JVal::Null))
}

impl ForEach {
    /// ForEachProcessor.execute(document, handler): Ok(false) when the
    /// processor dropped the document. `run` runs the wrapped processor.
    pub(crate) fn execute(
        &self,
        doc: &mut IngestDoc,
        run: &mut dyn FnMut(&Processor, &mut IngestDoc) -> Result<bool, EsException>,
    ) -> Result<bool, EsException> {
        let field = &self.field;
        let Some(value) = doc.get_field_value(field, self.ignore_missing)? else {
            if self.ignore_missing {
                return Ok(true);
            }
            return Err(illegal(format!("field [{field}] is null, cannot loop over its elements.")));
        };
        match value.val {
            JVal::Obj(entries) => {
                // a copy of the map (a HashMap of a HashMap), its keys in
                // the copy's order
                let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
                let original: Vec<usize> = hash_map_order(&keys);
                let original_keys: Vec<&str> = original.iter().map(|&i| keys[i]).collect();
                let order: Vec<usize> = hash_map_copy_order(&original_keys).into_iter().map(|j| original[j]).collect();
                let mut new_values: Vec<(String, JNode)> = Vec::new();
                for i in order {
                    let (key, value) = &entries[i];
                    let previous_key = ingest_put(doc, "_key", Some(string_node(key)));
                    let previous_value = ingest_put(doc, "_value", Some(value.clone()));
                    let result = run(&self.processor, doc);
                    let new_key = ingest_get(doc, "_key");
                    if let Some(JNode { val: JVal::Str(k), .. }) = &new_key {
                        if k.chars().any(|c| !c.is_whitespace()) {
                            let v = ingest_put(doc, "_value", previous_value).unwrap_or_else(|| node(JVal::Null));
                            match new_values.iter_mut().find(|(nk, _)| nk == k) {
                                Some((_, slot)) => *slot = v,
                                None => new_values.push((k.clone(), v)),
                            }
                        }
                    } else if let Some(other) = new_key {
                        // the (String) cast of the key
                        let class = class_name(&other);
                        let reason = format!(
                            "class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')"
                        );
                        return Err(EsException { status: 500, ..EsException::java("class_cast_exception", reason) });
                    }
                    ingest_put(doc, "_key", previous_key);
                    match result {
                        Ok(true) => {}
                        other => return other,
                    }
                }
                doc.set_field_value(field, node(JVal::Obj(new_values)))?;
                Ok(true)
            }
            JVal::Arr(items) => {
                let mut new_values = Vec::with_capacity(items.len());
                for value in items {
                    let previous_value = ingest_put(doc, "_value", Some(value));
                    let result = run(&self.processor, doc);
                    new_values.push(ingest_put(doc, "_value", previous_value).unwrap_or_else(|| node(JVal::Null)));
                    match result {
                        Ok(true) => {}
                        other => return other,
                    }
                }
                doc.set_field_value(field, node(JVal::Arr(new_values)))?;
                Ok(true)
            }
            _ => Err(illegal(format!("field [{field}] of type [{}] cannot be cast to a list or map", class_name(&value)))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> JNode {
        string_node(s)
    }

    #[test]
    fn convert_numbers() {
        let raw = |r: Result<JNode, EsException>| match r.unwrap().val {
            JVal::Num { raw, .. } => raw,
            JVal::Bool(b) => b.to_string(),
            JVal::Str(s) => format!("'{s}'"),
            _ => "?".into(),
        };
        assert_eq!(raw(ConvertType::Integer.convert(&n("0x1F"))), "31");
        assert_eq!(raw(ConvertType::Integer.convert(&n("-0x80000000"))), "-2147483648");
        assert!(ConvertType::Integer.convert(&n("0x80000000")).is_err());
        assert!(ConvertType::Integer.convert(&n("0x")).is_err());
        assert!(ConvertType::Integer.convert(&n("0x-1")).is_err());
        assert_eq!(raw(ConvertType::Integer.convert(&n("+12"))), "12");
        assert_eq!(raw(ConvertType::Long.convert(&n("9223372036854775807"))), "9223372036854775807");
        assert_eq!(
            ConvertType::Integer.convert(&n("1.5")).unwrap_err().reason,
            "unable to convert [1.5] to integer"
        );
        assert_eq!(raw(ConvertType::Float.convert(&n("1.1"))), "1.1");
        assert_eq!(raw(ConvertType::Double.convert(&n("1e3"))), "1000.0");
        assert_eq!(raw(ConvertType::Boolean.convert(&n("TRUE"))), "true");
        assert_eq!(raw(ConvertType::Auto.convert(&n("123"))), "123");
        assert_eq!(raw(ConvertType::Auto.convert(&n("1.5"))), "1.5");
        assert_eq!(raw(ConvertType::Auto.convert(&n("false"))), "false");
        assert_eq!(raw(ConvertType::Auto.convert(&n("abc"))), "'abc'");
        assert_eq!(raw(ConvertType::String.convert(&long_node(5))), "'5'");
    }

    #[test]
    fn json_parsing() {
        let p = |s: &str, dup, strict| parse_json(Some(&n(s)), dup, strict);
        assert!(matches!(p("", false, true).unwrap().val, JVal::Null));
        assert!(matches!(p("{\"a\":1}", false, true).unwrap().val, JVal::Obj(_)));
        assert_eq!(p("{\"a\":1,\"a\":2}", false, true).unwrap_err().error_type, "x_content_parse_exception");
        match p("{\"a\":1,\"a\":2}", true, true).unwrap().val {
            JVal::Obj(f) => assert_eq!(f.len(), 1),
            _ => panic!(),
        }
        assert_eq!(
            p("123 456", false, true).unwrap_err().reason,
            "The input 123 456 is not valid JSON and the strict_json_parsing parameter is true"
        );
        assert!(matches!(p("123 456", false, false).unwrap().val, JVal::Num { .. }));
    }
}
