// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/RuntimeField.java (Builder.parse, parseRuntimeFields,
//     collectFieldTypes, parseScript)
//   index/mapper/AbstractScriptFieldType.java (Builder: script,
//     on_script_error, createRuntimeField, createChildRuntimeField)
//   index/mapper/DateScriptFieldType.java (Builder: format, locale)
//   index/mapper/CompositeRuntimeField.java (PARSER, toXContent, parseFields)
//   index/mapper/LookupRuntimeFieldType.java (Builder, parseFetchFields)
//   index/mapper/LeafRuntimeField.java (toXContent)
//   index/mapper/RootObjectMapper.java (runtime: processField, doXContent,
//     Builder.merge, getTotalFieldsCount)
//   index/mapper/MappingLookup.java (validateDoesNotShadow)
//   index/mapper/FieldMapper.java (Parameter: isConfigured, validate's
//     requires, restrictedEnumParam, metaParam, stringParam)
//   script/Script.java (parse(Object), the constructor's checks, toXContent)
//   script/ScriptType.java (the source / id parse fields)
//   script/ScriptModule.java (RUNTIME_FIELDS_CONTEXTS)
//
// The `runtime` section of a mapping: its fields parsed and validated the
// way Elasticsearch does when the mapping is parsed (each field's
// parameters in the order its HashMap holds them, then each parameter's
// validation in the builder's order, then the field created: its script
// compiled, a date's format built, a composite's sub-fields parsed), the
// checks MappingLookup makes once the mapping is built, the mapping source,
// and the merge of a mapping update.
//
// Scripts compile in the runtime field contexts through a compiler the
// node installs (install_script_compiler): Painless lives in a crate that
// depends on this one. Without one, a runtime field with a script is
// refused as not supported.
//
// JVM artifacts not carried over: the Parameter<T> objects and the
// RuntimeField class hierarchy (one struct with the types' fields here).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::{failed, iae, java_class_and_text, java_class_name, java_text, mpe, parse_meta, ErrorCause, MappingError, Pending};
use crate::java_time::Locale;

/// The runtime field types (the runtime field parsers ServerPlugins and
/// the modules register). geo_shape comes from the x-pack spatial plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeType {
    Boolean,
    Date,
    Double,
    GeoPoint,
    Ip,
    Keyword,
    Long,
    Composite,
    Lookup,
}

impl RuntimeType {
    pub fn from_name(name: &str) -> Option<RuntimeType> {
        Some(match name {
            "boolean" => RuntimeType::Boolean,
            "date" => RuntimeType::Date,
            "double" => RuntimeType::Double,
            "geo_point" => RuntimeType::GeoPoint,
            "ip" => RuntimeType::Ip,
            "keyword" => RuntimeType::Keyword,
            "long" => RuntimeType::Long,
            "composite" => RuntimeType::Composite,
            "lookup" => RuntimeType::Lookup,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            RuntimeType::Boolean => "boolean",
            RuntimeType::Date => "date",
            RuntimeType::Double => "double",
            RuntimeType::GeoPoint => "geo_point",
            RuntimeType::Ip => "ip",
            RuntimeType::Keyword => "keyword",
            RuntimeType::Long => "long",
            RuntimeType::Composite => "composite",
            RuntimeType::Lookup => "lookup",
        }
    }

    /// The script context a script of the type compiles in (the
    /// ScriptContext names of ScriptModule.RUNTIME_FIELDS_CONTEXTS); a
    /// lookup field has no script.
    pub fn context_name(self) -> Option<&'static str> {
        Some(match self {
            RuntimeType::Boolean => "boolean_field",
            RuntimeType::Date => "date_field",
            RuntimeType::Double => "double_field",
            RuntimeType::GeoPoint => "geo_point_field",
            RuntimeType::Ip => "ip_field",
            RuntimeType::Keyword => "keyword_field",
            RuntimeType::Long => "long_field",
            RuntimeType::Composite => "composite_field",
            RuntimeType::Lookup => return None,
        })
    }
}

/// An inline script as Script.parse gives it (a stored one is refused).
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeScript {
    pub source: String,
    pub lang: String,
    /// compile options, in the order given
    pub options: Map<String, Value>,
    /// in the order given
    pub params: Map<String, Value>,
}

/// OnScriptError
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnScriptError {
    Fail,
    Continue,
}

/// A lookup field's parameters (LookupRuntimeFieldType.Builder)
#[derive(Clone, Debug, PartialEq)]
pub struct LookupParams {
    pub target_index: String,
    pub input_field: String,
    pub target_field: String,
    /// FieldAndFormat: a field and its format
    pub fetch_fields: Vec<(String, Option<String>)>,
}

/// A runtime field of the mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeField {
    /// the name it is declared under (a composite's sub-field: its own
    /// name, without the parent's)
    pub name: String,
    pub ty: RuntimeType,
    /// `meta` when configured (a non-empty map)
    pub meta: Option<Map<String, Value>>,
    /// the script: none for a script-less field (it reads _source), and
    /// for a composite's sub-fields (the parent's emits their values)
    pub script: Option<RuntimeScript>,
    /// on_script_error as given (a sub-field takes its parent's)
    pub on_script_error: Option<OnScriptError>,
    /// a date's format and locale as given (null is not given)
    pub format: Option<String>,
    pub locale: Option<Locale>,
    /// a composite's `fields` as given, and its sub-fields
    pub fields_source: Option<Map<String, Value>>,
    pub children: Vec<RuntimeField>,
    /// a lookup field's parameters
    pub lookup: Option<LookupParams>,
}

impl RuntimeField {
    /// The full names of the field types the field exposes
    /// (asMappedFieldTypes): its own, or a composite's sub-fields' as
    /// parent.child (a lookup field below a composite keeps its own
    /// name, which collectFieldTypes then refuses).
    pub fn field_type_names(&self) -> Vec<String> {
        if self.ty != RuntimeType::Composite {
            return vec![self.name.clone()];
        }
        self.children
            .iter()
            .map(|c| if c.ty == RuntimeType::Lookup { c.name.clone() } else { format!("{}.{}", self.name, c.name) })
            .collect()
    }

    /// The mapped field types the field exposes: full name and type.
    pub fn field_types(&self) -> Vec<(String, RuntimeType)> {
        if self.ty != RuntimeType::Composite {
            return vec![(self.name.clone(), self.ty)];
        }
        self.field_type_names().into_iter().zip(self.children.iter().map(|c| c.ty)).collect()
    }

    /// LeafRuntimeField / CompositeRuntimeField.toXContent: the type, then
    /// each parameter that is configured, in the builder's order.
    pub fn to_xcontent(&self) -> Value {
        let mut out = Map::new();
        out.insert("type".into(), self.ty.name().into());
        if let Some(meta) = &self.meta {
            out.insert("meta".into(), Value::Object(meta.clone()));
        }
        if let Some(l) = &self.lookup {
            out.insert("target_index".into(), l.target_index.clone().into());
            out.insert("input_field".into(), l.input_field.clone().into());
            out.insert("target_field".into(), l.target_field.clone().into());
            let fetch = l
                .fetch_fields
                .iter()
                .map(|(field, format)| {
                    let mut f = Map::new();
                    f.insert("field".into(), field.clone().into());
                    if let Some(format) = format {
                        f.insert("format".into(), format.clone().into());
                    }
                    Value::Object(f)
                })
                .collect();
            out.insert("fetch_fields".into(), Value::Array(fetch));
            return Value::Object(out);
        }
        if let Some(s) = &self.script {
            out.insert("script".into(), script_xcontent(s));
        }
        if let Some(fields) = &self.fields_source {
            out.insert("fields".into(), hash_ordered(&Value::Object(fields.clone())));
        }
        if self.on_script_error == Some(OnScriptError::Continue) {
            out.insert("on_script_error".into(), "continue".into());
        }
        // DateScriptFieldType.Builder: a format other than the default, a
        // locale other than DEFAULT_LOCALE (ENGLISH)
        if let Some(format) = self.format.as_deref().filter(|f| *f != super::DEFAULT_DATE_FORMAT) {
            out.insert("format".into(), format.into());
        }
        if let Some(locale) = self.locale.filter(|l| *l != Locale::English) {
            out.insert("locale".into(), crate::date::locale_string(locale).into());
        }
        Value::Object(out)
    }
}

/// Script.toXContent: source, lang, the options and params when not empty
/// (in the order of the HashMaps they were parsed into).
fn script_xcontent(s: &RuntimeScript) -> Value {
    let mut out = Map::new();
    out.insert("source".into(), s.source.clone().into());
    out.insert("lang".into(), s.lang.clone().into());
    if !s.options.is_empty() {
        out.insert("options".into(), hash_ordered(&Value::Object(s.options.clone())));
    }
    if !s.params.is_empty() {
        out.insert("params".into(), hash_ordered(&Value::Object(s.params.clone())));
    }
    Value::Object(out)
}

/// A parsed map value as the HashMaps it was parsed into iterate it, at
/// every level.
fn hash_ordered(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let keys: Vec<&str> = o.keys().map(String::as_str).collect();
            let entries: Vec<(&String, &Value)> = o.iter().collect();
            Value::Object(
                core_codec_lucene::java_hash::hash_map_order(&keys)
                    .into_iter()
                    .map(|i| (entries[i].0.clone(), hash_ordered(entries[i].1)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(hash_ordered).collect()),
        other => other.clone(),
    }
}

/// The entries of a parsed map in the order the HashMap it was parsed
/// into iterates them.
fn parsed_order(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let keys: Vec<&str> = o.keys().map(String::as_str).collect();
    let entries: Vec<(&String, &Value)> = o.iter().collect();
    core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| entries[i]).collect()
}

/// The entries of a parsed map in the order `new HashMap<>(map)` iterates
/// them.
fn copied_order(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let parsed = parsed_order(o);
    let keys: Vec<&str> = parsed.iter().map(|(k, _)| k.as_str()).collect();
    core_codec_lucene::java_hash::hash_map_copy_order(&keys).into_iter().map(|i| parsed[i]).collect()
}

/// Why a script failed to compile.
#[derive(Clone, Debug, PartialEq)]
pub enum CompileFailure {
    /// the exception the script service throws (a script_exception, or an
    /// illegal_argument_exception for a language it does not have)
    Error(ErrorCause),
    /// a script this port cannot compile yet
    Unsupported(String),
}

/// ScriptCompiler.compile for a runtime field context: the type whose
/// context the script compiles in, and the script.
pub type ScriptCompiler = fn(RuntimeType, &RuntimeScript) -> Result<(), CompileFailure>;

static COMPILER: OnceLock<ScriptCompiler> = OnceLock::new();

/// Installs the compiler runtime field scripts compile with (once, at
/// node start).
pub fn install_script_compiler(compiler: ScriptCompiler) {
    let _ = COMPILER.set(compiler);
}

fn compile(ty: RuntimeType, script: &RuntimeScript, pending: &mut Pending) -> Result<(), MappingError> {
    let Some(compiler) = COMPILER.get() else {
        pending.unsupported("runtime field scripts are not supported without a script service");
        return Ok(());
    };
    match compiler(ty, script) {
        Ok(()) => Ok(()),
        Err(CompileFailure::Unsupported(m)) => {
            pending.unsupported(m);
            Ok(())
        }
        Err(CompileFailure::Error(cause)) => Err(MappingError::with_cause(cause)),
    }
}

/// A mapped field's index-time script, compiled in its type's field
/// script context where the field mapper is built
pub(super) fn compile_field_script(ty: RuntimeType, script: &RuntimeScript, pending: &mut Pending) -> Result<(), MappingError> {
    compile(ty, script, pending)
}

/// What parsing a `runtime` section gives: the fields, and the names an
/// update sets to null (to be removed).
#[derive(Default)]
pub(super) struct Section {
    pub fields: BTreeMap<String, RuntimeField>,
    pub removed: Vec<String>,
}

/// RuntimeField.parseRuntimeFields over a mapping's `runtime` object (null
/// removes a field).
pub(super) fn parse_section(node: &Map<String, Value>, pending: &mut Pending) -> Result<Section, MappingError> {
    let mut section = Section::default();
    for (name, value) in parsed_order(node) {
        if value.is_null() {
            section.fields.remove(name);
            section.removed.push(name.clone());
            continue;
        }
        if let Some(field) = parse_field(name, value, None, pending)? {
            section.removed.retain(|r| r != name);
            section.fields.insert(name.clone(), field);
        }
    }
    Ok(section)
}

/// RuntimeField.parseRuntimeFields over a search request's
/// runtime_mappings (`new HashMap<>(map)`, removal not supported: a null
/// fails).
pub(super) fn parse_request_section(
    node: &Map<String, Value>,
    pending: &mut Pending,
) -> Result<BTreeMap<String, RuntimeField>, MappingError> {
    let mut fields = BTreeMap::new();
    for (name, value) in copied_order(node) {
        if let Some(field) = parse_field(name, value, None, pending)? {
            fields.insert(name.clone(), field);
        }
    }
    Ok(fields)
}

/// One field of a runtime section; `parent` is the composite field whose
/// sub-fields are parsed (removal is not supported there). None: a type
/// this port does not support (recorded).
fn parse_field(
    name: &str,
    value: &Value,
    parent: Option<&RuntimeField>,
    pending: &mut Pending,
) -> Result<Option<RuntimeField>, MappingError> {
    let Value::Object(node) = value else {
        if value.is_null() {
            return Err(mpe(format!("Runtime field [{name}] was set to null but its removal is not supported in this context")));
        }
        return Err(mpe(format!(
            "Expected map for runtime field [{name}] definition but got a {}",
            java_class_name(value)
        )));
    };
    let type_name = match node.get("type") {
        None | Some(Value::Null) => return Err(mpe(format!("No type specified for runtime field [{name}]"))),
        Some(t) => java_text(t),
    };
    let Some(ty) = RuntimeType::from_name(&type_name) else {
        if type_name == "geo_shape" {
            // registered by the x-pack spatial plugin
            pending.unsupported(format!("runtime field type [geo_shape] on runtime field [{name}] is not supported"));
            return Ok(None);
        }
        return Err(mpe(format!(
            "The mapper type [{type_name}] declared on runtime field [{name}] does not exist. \
             It might have been created within a future version or requires a plugin to be installed. Check the documentation."
        )));
    };
    let mut f = RuntimeField {
        name: name.to_string(),
        ty,
        meta: None,
        script: None,
        on_script_error: None,
        format: None,
        locale: None,
        fields_source: None,
        children: Vec::new(),
        lookup: None,
    };
    // RuntimeField.Builder.parse: each parameter in the copied map's
    // order (type removed)
    let params: &[&str] = match ty {
        RuntimeType::Composite => &["meta", "script", "fields", "on_script_error"],
        RuntimeType::Lookup => &["meta", "target_index", "input_field", "target_field", "fetch_fields"],
        RuntimeType::Date => &["meta", "script", "on_script_error", "format", "locale"],
        _ => &["meta", "script", "on_script_error"],
    };
    let accepts_null = |p: &str| ty == RuntimeType::Date && matches!(p, "format" | "locale");
    let mut lookup_strings: [Option<String>; 3] = [None, None, None];
    let mut fetch_fields: Vec<(String, Option<String>)> = Vec::new();
    for (param, v) in copied_order(node) {
        if param == "type" {
            continue;
        }
        if !params.contains(&param.as_str()) {
            return Err(mpe(format!("unknown parameter [{param}] on runtime field [{name}] of type [{type_name}]")));
        }
        if v.is_null() && !accepts_null(param) {
            return Err(mpe(format!(
                "[{param}] on runtime field [{name}] of type [{type_name}] must not have a [null] value"
            )));
        }
        match param.as_str() {
            "meta" => f.meta = parse_meta(name, v)?,
            "script" => f.script = Some(parse_script(name, v)?),
            "on_script_error" => {
                f.on_script_error = Some(match java_text(v).as_str() {
                    "fail" => OnScriptError::Fail,
                    "continue" => OnScriptError::Continue,
                    other => {
                        return Err(mpe(format!(
                            "Unknown value [{other}] for field [on_script_error] - accepted values are [fail, continue]"
                        )))
                    }
                })
            }
            "format" => f.format = (!v.is_null()).then(|| java_text(v)),
            "locale" => {
                f.locale = None;
                if !v.is_null() {
                    // LocaleUtils.parse, for the locales this port has the
                    // texts of
                    match crate::date::parse_locale(&java_text(v)) {
                        Some(l) => f.locale = Some(l),
                        None => pending.unsupported(format!(
                            "[locale] [{}] on runtime field [{name}] is not supported yet",
                            java_text(v)
                        )),
                    }
                }
            }
            "fields" => {
                let Value::Object(fields) = v else {
                    let (class, text) = java_class_and_text(v);
                    return Err(mpe(format!("[fields] must be an object, got {class}[{text}] for field [{name}]")));
                };
                f.fields_source = Some(fields.clone());
            }
            "target_index" => lookup_strings[0] = Some(java_text(v)),
            "input_field" => lookup_strings[1] = Some(java_text(v)),
            "target_field" => lookup_strings[2] = Some(java_text(v)),
            "fetch_fields" => fetch_fields = parse_fetch_fields(v)?,
            _ => unreachable!("a listed parameter"),
        }
    }
    // Parameter.validate, in the builder's order
    match ty {
        RuntimeType::Lookup => {
            let [target_index, input_field, target_field] = lookup_strings;
            let given = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.is_empty());
            if !given(&target_index) {
                return Err(iae("[target_index] parameter must be specified"));
            }
            if !given(&input_field) {
                return Err(iae("[input_field] parameter must be specified"));
            }
            if input_field.as_deref() == Some(name) {
                return Err(iae(format!("lookup field [{name}] can't use input from itself")));
            }
            if !given(&target_field) {
                return Err(iae("[target_field] parameter must be specified"));
            }
            if fetch_fields.is_empty() {
                return Err(mpe("[fetch_fields] parameter must not be empty"));
            }
            f.lookup = Some(LookupParams {
                target_index: target_index.unwrap_or_default(),
                input_field: input_field.unwrap_or_default(),
                target_field: target_field.unwrap_or_default(),
                fetch_fields,
            });
        }
        RuntimeType::Composite => {
            if f.script.is_none() {
                return Err(iae(format!("composite runtime field [{name}] must declare a [script]")));
            }
            if f.fields_source.as_ref().is_none_or(Map::is_empty) {
                return Err(iae(format!("composite runtime field [{name}] must declare its [fields]")));
            }
        }
        _ => {}
    }
    // on_script_error requires script (when configured: set, and not the
    // default fail)
    if f.on_script_error == Some(OnScriptError::Continue) && f.script.is_none() {
        return Err(iae("Field [on_script_error] requires field [script] to be configured"));
    }
    // the field created: a sub-field by its parent, the others compile
    // their script
    if let Some(parent) = parent {
        match ty {
            RuntimeType::Composite => {
                return Err(iae(format!("Composite field [{name}] cannot be a child of composite field [{}]", parent.name)))
            }
            RuntimeType::Lookup => {}
            _ => {
                if f.script.is_some() {
                    return Err(iae(format!(
                        "Cannot use [script] parameter on sub-field [{name}] of composite field [{}]",
                        parent.name
                    )));
                }
                f.on_script_error = parent.on_script_error;
            }
        }
    } else if let Some(script) = &f.script {
        compile(ty, script, pending)?;
    }
    if ty == RuntimeType::Date {
        // createFieldType: DateFormatter.forPattern(format).withLocale(locale)
        let format = f.format.as_deref().unwrap_or(super::DEFAULT_DATE_FORMAT);
        match crate::date::mapped_formatter(format, f.locale.unwrap_or(Locale::English)) {
            Ok(_) => {}
            Err(crate::date::FormatError::Unsupported(m)) => pending.unsupported(m),
            Err(crate::date::FormatError::Invalid(m, cause)) => {
                return Err(MappingError {
                    nested: cause.map(|c| ("illegal_argument_exception", c)).into_iter().collect(),
                    ..MappingError::parse_iae(format!("Failed to parse mapping: {m}"))
                })
            }
        }
    }
    if ty == RuntimeType::Composite {
        // the sub-fields, from a copy of `fields`
        let fields = f.fields_source.clone().unwrap_or_default();
        for (child, value) in copied_order(&fields) {
            if let Some(c) = parse_field(child, value, Some(&f), pending)? {
                f.children.push(c);
            }
        }
    }
    Ok(Some(f))
}

/// Script.parse(Object), then RuntimeField.parseScript's refusal of a
/// stored script.
fn parse_script(name: &str, v: &Value) -> Result<RuntimeScript, MappingError> {
    let parse_exception = |m: String| failed("parse_exception", m);
    let config = match v {
        Value::String(s) => {
            return Ok(RuntimeScript {
                source: s.clone(),
                lang: "painless".into(),
                options: Map::new(),
                params: Map::new(),
            })
        }
        Value::Object(o) => o,
        _ => return Err(iae("Script value should be a String or a Map")),
    };
    let mut code: Option<String> = None;
    let mut stored = false;
    let mut lang: Option<String> = None;
    let mut params: Option<Map<String, Value>> = Some(Map::new());
    let mut options: Option<Map<String, Value>> = Some(Map::new());
    for (key, value) in parsed_order(config) {
        match key.as_str() {
            "lang" => match value {
                Value::String(s) => lang = Some(s.clone()),
                Value::Null => lang = None,
                _ => return Err(parse_exception(format!("Value must be of type String: [{key}]"))),
            },
            "params" => match value {
                Value::Object(p) => params = Some(p.clone()),
                Value::Null => params = None,
                _ => return Err(parse_exception(format!("Value must be of type Map: [{key}]"))),
            },
            "options" => match value {
                Value::Object(o) => options = Some(o.clone()),
                Value::Null => options = None,
                _ => return Err(parse_exception(format!("Value must be of type Map: [{key}]"))),
            },
            "source" | "inline" | "id" | "stored" => match value {
                Value::String(s) => {
                    code = Some(s.clone());
                    stored = matches!(key.as_str(), "id" | "stored");
                }
                Value::Null => {
                    code = None;
                    stored = matches!(key.as_str(), "id" | "stored");
                }
                _ => return Err(parse_exception(format!("Value must be of type String: [{key}]"))),
            },
            _ => return Err(parse_exception(format!("Unsupported field [{key}]"))),
        }
    }
    let Some(code) = code else {
        return Err(parse_exception("Expected one of [source] or [id] fields, but found none".into()));
    };
    // the Script constructor: params (and an inline script's options)
    // must not be null
    let npe = || failed("null_pointer_exception", "null");
    if stored {
        if lang.is_some() {
            return Err(iae("[lang] cannot be specified for stored scripts"));
        }
        params.ok_or_else(npe)?;
        return Err(iae(format!("stored scripts are not supported for runtime field [{name}]")));
    }
    let params = params.ok_or_else(npe)?;
    let options = options.ok_or_else(npe)?;
    Ok(RuntimeScript { source: code, lang: lang.unwrap_or_else(|| "painless".into()), options, params })
}

/// LookupRuntimeFieldType.Builder.parseFetchFields
fn parse_fetch_fields(v: &Value) -> Result<Vec<(String, Option<String>)>, MappingError> {
    let cast = |v: &Value, to: &str| {
        let class = java_class_name(v);
        failed(
            "class_cast_exception",
            format!("class {class} cannot be cast to class {to} ({class} and {to} are in module java.base of loader 'bootstrap')"),
        )
    };
    let Value::Array(values) = v else {
        return Err(cast(v, "java.util.List"));
    };
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        match value {
            Value::Object(m) => {
                let text = |key: &str| match m.get(key) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) => Ok(Some(s.clone())),
                    Some(other) => Err(cast(other, "java.lang.String")),
                };
                let field = text("field")?;
                let format = text("format")?;
                let Some(field) = field else {
                    return Err(mpe("[field] parameter of [fetch_fields] must be provided"));
                };
                out.push((field, format));
            }
            Value::String(s) => out.push((s.clone(), None)),
            other => return Err(mpe(format!("unexpected value [{}] for [fetch_fields] parameter", java_text(other)))),
        }
    }
    Ok(out)
}

/// RuntimeField.collectFieldTypes over the fields of a mapping (in the
/// order its HashMap holds them): a composite's sub-fields must be named
/// below it, and no two field types may share a name. Thrown as the
/// MappingLookup is built.
pub fn check_field_types(fields: &BTreeMap<String, RuntimeField>) -> Result<(), (&'static str, String)> {
    let names: Vec<&str> = fields.keys().map(String::as_str).collect();
    let mut seen = std::collections::HashSet::new();
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        let field = &fields[names[i]];
        let outside: Vec<String> = field
            .field_type_names()
            .into_iter()
            .filter(|n| {
                n != &field.name && !(n.starts_with(&format!("{}.", field.name)) && n.len() > field.name.len() + 1)
            })
            .collect();
        if !outside.is_empty() {
            return Err((
                "illegal_state_exception",
                format!("Found sub-fields with name not belonging to the parent field they are part of [{}]", outside.join(", ")),
            ));
        }
        for name in field.field_type_names() {
            if !seen.insert(name.clone()) {
                return Err(("illegal_argument_exception", format!("Found two runtime fields with same name [{name}]")));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::mapping::Mapping;
    use crate::mapping_source::mapping_source;

    /// A compiler that accepts every script but `fail()`, which fails as a
    /// Painless compile error does.
    fn compiler(_: RuntimeType, s: &RuntimeScript) -> Result<(), CompileFailure> {
        if s.source != "fail()" {
            return Ok(());
        }
        Err(CompileFailure::Error(ErrorCause {
            error_type: "script_exception".into(),
            reason: Some("compile error".into()),
            is_elasticsearch: true,
            own_xcontent: None,
            caused_by: None,
        }))
    }

    fn parse(runtime: Value) -> Result<Mapping, MappingError> {
        install_script_compiler(compiler);
        Mapping::parse(&json!({"properties": {"n": {"type": "long"}}, "runtime": runtime}))
    }

    fn runtime_source(runtime: Value) -> Value {
        mapping_source(&parse(runtime).unwrap())["_doc"]["runtime"].clone()
    }

    /// The mapping source of runtime fields as Elasticsearch returns it
    /// (probed): sorted by name, each parameter that is configured in the
    /// builder's order, script params and a composite's fields in HashMap
    /// order.
    #[test]
    fn runtime_fields_serialize_as_elasticsearch_does() {
        let source = runtime_source(json!({
            "k": {"type": "keyword", "script": {"source": "emit(params.v)", "params": {"v": "x", "b": 1, "a": 2, "zz": 3, "aa": 4}}},
            "d": {"type": "date", "locale": "ROOT", "format": "strict_date_optional_time||epoch_millis"},
            "e": {"type": "long", "script": "emit(1)", "on_script_error": "continue", "meta": {"u": "x"}},
            "f": {"type": "keyword", "script": "emit('a')", "on_script_error": "fail"},
            "c": {"type": "composite", "script": "emit('a',1)", "on_script_error": "continue",
                  "fields": {"x": {"type": "keyword", "meta": {"q": "r"}}, "y": {"type": "date", "format": "yyyy"}}},
            "l": {"type": "lookup", "target_index": 1, "input_field": true, "target_field": "b", "fetch_fields": ["x", {"field": "y", "format": "z"}]},
            "s": {"type": "double"},
        }));
        assert_eq!(
            serde_json::to_string(&source).unwrap(),
            concat!(
                r#"{"c":{"type":"composite","script":{"source":"emit('a',1)","lang":"painless"},"#,
                r#""fields":{"x":{"meta":{"q":"r"},"type":"keyword"},"y":{"format":"yyyy","type":"date"}},"on_script_error":"continue"},"#,
                r#""d":{"type":"date","locale":""},"#,
                r#""e":{"type":"long","meta":{"u":"x"},"script":{"source":"emit(1)","lang":"painless"},"on_script_error":"continue"},"#,
                r#""f":{"type":"keyword","script":{"source":"emit('a')","lang":"painless"}},"#,
                r#""k":{"type":"keyword","script":{"source":"emit(params.v)","lang":"painless","params":{"zz":3,"aa":4,"a":2,"b":1,"v":"x"}}},"#,
                r#""l":{"type":"lookup","target_index":"1","input_field":"true","target_field":"b","fetch_fields":[{"field":"x"},{"field":"y","format":"z"}]},"#,
                r#""s":{"type":"double"}}"#
            )
        );
        // runtime before properties; the fields count against the limit
        let m = parse(json!({"k": {"type": "keyword"}, "gone": null})).unwrap();
        let keys: Vec<String> = mapping_source(&m)["_doc"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["runtime", "properties"]);
        assert_eq!(m.total_fields_count(), 2);
        assert_eq!(m.runtime.keys().collect::<Vec<_>>(), ["k"]);
    }

    /// RuntimeField.parseRuntimeFields and the builders' failures, each as
    /// Elasticsearch reports it (probed): the reason and the cause's type.
    #[test]
    fn runtime_fields_fail_as_elasticsearch_does() {
        let missing_type = "The mapper type [invalid] declared on runtime field [k] does not exist. It might have been created within a future version or requires a plugin to be installed. Check the documentation.";
        for (runtime, reason, cause) in [
            (json!({"k": {"type": "invalid"}}), missing_type, "mapper_parsing_exception"),
            (json!({"k": {}}), "No type specified for runtime field [k]", "mapper_parsing_exception"),
            (json!({"k": "x"}), "Expected map for runtime field [k] definition but got a java.lang.String", "mapper_parsing_exception"),
            (json!({"k": {"type": "keyword", "foo": 1}}), "unknown parameter [foo] on runtime field [k] of type [keyword]", "mapper_parsing_exception"),
            (json!({"k": {"type": "keyword", "script": null}}), "[script] on runtime field [k] of type [keyword] must not have a [null] value", "mapper_parsing_exception"),
            (json!({"k": {"type": "keyword", "on_script_error": "continue"}}), "Field [on_script_error] requires field [script] to be configured", "illegal_argument_exception"),
            (json!({"k": {"type": "keyword", "script": {"id": "stored"}}}), "stored scripts are not supported for runtime field [k]", "illegal_argument_exception"),
            (json!({"k": {"type": "keyword", "on_script_error": "bad", "script": "emit('a')"}}), "Unknown value [bad] for field [on_script_error] - accepted values are [fail, continue]", "mapper_parsing_exception"),
            (json!({"k": {"type": "keyword", "script": {"source": "emit('a')", "foo": 1}}}), "Unsupported field [foo]", "parse_exception"),
            (json!({"k": {"type": "keyword", "script": {"lang": "painless"}}}), "Expected one of [source] or [id] fields, but found none", "parse_exception"),
            (json!({"k": {"type": "keyword", "script": {"source": 1}}}), "Value must be of type String: [source]", "parse_exception"),
            (json!({"k": {"type": "keyword", "script": 5}}), "Script value should be a String or a Map", "illegal_argument_exception"),
            (json!({"k": {"type": "keyword", "script": {"source": "x", "params": null}}}), "null", "null_pointer_exception"),
            (json!({"k": {"type": "keyword", "meta": {"a": 1}}}), "[meta] values can only be strings, but got Integer[1] for field [k]", "mapper_parsing_exception"),
            (json!({"k": {"type": "keyword", "script": "fail()"}}), "compile error", "script_exception"),
            (json!({"d": {"type": "date", "format": "yyyy-MM-ddXX invalid {", "script": "emit(1L)"}}), "Invalid format: [yyyy-MM-ddXX invalid {]: Unknown pattern letter: i", "illegal_argument_exception"),
            (json!({"c": {"type": "composite", "fields": {"x": {"type": "keyword"}}}}), "composite runtime field [c] must declare a [script]", "illegal_argument_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)"}}), "composite runtime field [c] must declare its [fields]", "illegal_argument_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": "x"}}), "[fields] must be an object, got String[x] for field [c]", "mapper_parsing_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": null}}}), "Runtime field [x] was set to null but its removal is not supported in this context", "mapper_parsing_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": {"type": "keyword", "script": "emit('a')"}}}}), "Cannot use [script] parameter on sub-field [x] of composite field [c]", "illegal_argument_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": {"type": "composite"}}}}), "composite runtime field [x] must declare a [script]", "illegal_argument_exception"),
            (json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": {"type": "composite", "script": "s", "fields": {"y": {"type": "long"}}}}}}), "Composite field [x] cannot be a child of composite field [c]", "illegal_argument_exception"),
            (json!({"l": {"type": "lookup", "target_index": "t", "input_field": "l", "target_field": "b", "fetch_fields": ["x"]}}), "lookup field [l] can't use input from itself", "illegal_argument_exception"),
            (json!({"l": {"type": "lookup", "target_index": "t", "input_field": "a", "target_field": "b", "fetch_fields": []}}), "[fetch_fields] parameter must not be empty", "mapper_parsing_exception"),
            (json!({"l": {"type": "lookup"}}), "[target_index] parameter must be specified", "illegal_argument_exception"),
            (json!({"l": {"type": "lookup", "target_index": "t", "input_field": "a", "target_field": "b", "fetch_fields": [{"format": "x"}]}}), "[field] parameter of [fetch_fields] must be provided", "mapper_parsing_exception"),
            (json!({"l": {"type": "lookup", "target_index": "t", "input_field": "a", "target_field": "b", "fetch_fields": [1]}}), "unexpected value [1] for [fetch_fields] parameter", "mapper_parsing_exception"),
        ] {
            let e = parse(runtime.clone()).unwrap_err();
            assert_eq!(e.reason, format!("Failed to parse mapping: {reason}"), "{runtime}");
            assert_eq!(e.cause_type, cause, "{runtime}");
        }
        // thrown as the mapping lookup is built, unwrapped
        let e = parse(json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": {"type": "keyword"}}}, "c.x": {"type": "long"}}))
            .unwrap_err();
        assert_eq!((e.error_type, e.reason.as_str()), ("illegal_argument_exception", "Found two runtime fields with same name [c.x]"));
        let lookup_child = json!({"type": "lookup", "target_index": "t", "input_field": "a", "target_field": "b", "fetch_fields": ["x"]});
        let e = parse(json!({"c": {"type": "composite", "script": "emit('a',1)", "fields": {"x": lookup_child}}})).unwrap_err();
        assert_eq!(
            (e.error_type, e.reason.as_str()),
            ("illegal_state_exception", "Found sub-fields with name not belonging to the parent field they are part of [x]")
        );
        // the spatial plugin's type, and a locale without its texts here
        for runtime in [json!({"g": {"type": "geo_shape"}}), json!({"d": {"type": "date", "locale": "es"}})] {
            assert_eq!(parse(runtime).unwrap_err().error_type, "feature_not_supported");
        }
    }

    /// RootObjectMapper.Builder.merge: null removes a runtime field, another
    /// replaces the one of its name, a new one takes from the budget.
    #[test]
    fn runtime_fields_merge_by_name() {
        let m = parse(json!({"a": {"type": "keyword"}, "b": {"type": "long"}})).unwrap();
        let update = Mapping::parse_put(&json!({"runtime": {"a": null, "b": {"type": "double"}, "c": {"type": "ip"}}})).unwrap();
        let merged = m.merge_update(&update).unwrap();
        assert_eq!(
            serde_json::to_string(&mapping_source(&merged)["_doc"]["runtime"]).unwrap(),
            r#"{"b":{"type":"double"},"c":{"type":"ip"}}"#
        );
    }
}
