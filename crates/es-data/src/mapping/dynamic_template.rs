// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/DynamicTemplate.java
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (parseDynamicTemplates,
//     validateDynamicTemplate, validate, containsSnippet; doXContent of dynamic_templates)
//
// A mapping's dynamic templates: each parsed and checked against every
// value type it can match (RootObjectMapper.validateDynamicTemplate), kept
// in order, serialized as DynamicTemplate.toXContent writes it, and matched
// against the fields dynamic mapping meets (the first matching template
// wins; document.rs applies it).
//
// Not ported: templates that define runtime fields (runtime fields are not
// ported) and `match_pattern: regex` templates with patterns (they need
// java.util.regex semantics): both fail with feature_not_supported. The
// deprecation warning for repeated template names is raised by the callers
// that know the index or template the mapping belongs to
// (warn_duplicate_dynamic_templates); the one for a default pattern that
// looks like a regex is not sent (DIVERGENCES D-0006).
//
// JVM artifact not carried over: the lazily evaluated streams of parse,
// kept only for the order in which their conversions fail.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::{failed, iae, java_class_and_text, java_class_name, mpe, MappingError, Pending, KNOWN_TYPES};
use crate::glob::glob_match;

/// DynamicTemplate.XContentFieldType: the type of a value as the document
/// parser meets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XContentFieldType {
    Object,
    String,
    Long,
    Double,
    Boolean,
    Date,
    Binary,
}

impl XContentFieldType {
    /// values(), in declaration order
    const ALL: [XContentFieldType; 7] = [
        XContentFieldType::Object,
        XContentFieldType::String,
        XContentFieldType::Long,
        XContentFieldType::Double,
        XContentFieldType::Boolean,
        XContentFieldType::Date,
        XContentFieldType::Binary,
    ];

    /// toString(): the lowercase name
    pub fn name(self) -> &'static str {
        match self {
            XContentFieldType::Object => "object",
            XContentFieldType::String => "string",
            XContentFieldType::Long => "long",
            XContentFieldType::Double => "double",
            XContentFieldType::Boolean => "boolean",
            XContentFieldType::Date => "date",
            XContentFieldType::Binary => "binary",
        }
    }

    fn from_string(value: &str) -> Result<Self, MappingError> {
        Self::ALL.into_iter().find(|t| t.name() == value).ok_or_else(|| {
            iae(format!(
                "No field type matched on [{value}], possible values are [object, string, long, double, boolean, date, binary]"
            ))
        })
    }

    /// defaultMappingType: text for strings, float for doubles
    pub fn default_mapping_type(self) -> &'static str {
        match self {
            XContentFieldType::String => "text",
            XContentFieldType::Double => "float",
            other => other.name(),
        }
    }

    /// supportsRuntimeField
    fn supports_runtime_field(self) -> bool {
        !matches!(self, XContentFieldType::Object | XContentFieldType::Binary)
    }
}

/// DynamicTemplate.MatchType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchType {
    /// no match_pattern given: simple matching
    Default,
    Simple,
    Regex,
}

impl MatchType {
    fn name(self) -> &'static str {
        match self {
            MatchType::Default => "default",
            MatchType::Simple => "simple",
            MatchType::Regex => "regex",
        }
    }

    fn from_string(value: &str) -> Result<Self, MappingError> {
        [MatchType::Default, MatchType::Simple, MatchType::Regex]
            .into_iter()
            .find(|t| t.name() == value)
            .ok_or_else(|| iae(format!("No matching pattern matched on [{value}]")))
    }
}

#[derive(Clone, Debug)]
pub struct DynamicTemplate {
    name: String,
    path_match: Vec<String>,
    path_unmatch: Vec<String>,
    match_: Vec<String>,
    unmatch: Vec<String>,
    match_mapping_type: Vec<String>,
    unmatch_mapping_type: Vec<String>,
    /// the value types the template matches
    types: Vec<XContentFieldType>,
    match_type: MatchType,
    /// the mapping (or runtime) object as given
    mapping: Map<String, Value>,
    runtime: bool,
}

/// `entry.getValue().toString()` on a null value
fn null_value_to_string() -> MappingError {
    failed(
        "null_pointer_exception",
        "Cannot invoke \"Object.toString()\" because the return value of \"java.util.Map$Entry.getValue()\" is null",
    )
}

/// `(Map<String, Object>) value` on a value that is not a map
fn class_cast_to_map(v: &Value) -> MappingError {
    let class = java_class_name(v);
    failed(
        "class_cast_exception",
        format!(
            "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"
        ),
    )
}

/// Object.toString() of an entry's value
fn entry_text(v: &Value) -> Result<String, MappingError> {
    match v {
        Value::Null => Err(null_value_to_string()),
        other => Ok(java_class_and_text(other).1),
    }
}

/// DynamicTemplate.addEntriesToPatternList: the strings of a list, or the
/// text of a single value.
fn add_entries(list: &mut Vec<String>, prop: &str, value: &Value) -> Result<(), MappingError> {
    match value {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::String(s) => list.push(s.clone()),
                    _ => {
                        return Err(mpe(format!(
                            "[{prop}] values must either be a string or list of strings, but was [{}]",
                            java_class_and_text(value).1
                        )))
                    }
                }
            }
        }
        other => list.push(entry_text(other)?),
    }
    Ok(())
}

impl DynamicTemplate {
    /// DynamicTemplate.isTimeSeriesDimension: the mapping's
    /// time_series_dimension is the boolean true
    pub fn is_time_series_dimension(&self) -> bool {
        matches!(self.mapping.get("time_series_dimension"), Some(Value::Bool(true)))
    }

    /// DynamicTemplate.pathMatch
    pub fn path_match(&self) -> &[String] {
        &self.path_match
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// isRuntimeMapping
    pub fn is_runtime(&self) -> bool {
        self.runtime
    }

    /// DynamicTemplate.parse: the template's parameters in the order given.
    fn parse(name: &str, conf: &Map<String, Value>) -> Result<DynamicTemplate, MappingError> {
        let (mut match_, mut path_match, mut unmatch, mut path_unmatch) = (vec![], vec![], vec![], vec![]);
        let (mut match_mapping_type, mut unmatch_mapping_type) = (vec![], vec![]);
        let mut mapping: Option<Map<String, Value>> = None;
        let mut runtime = false;
        let mut match_pattern = MatchType::Default.name().to_string();
        for (prop, value) in conf {
            match prop.as_str() {
                "match" => add_entries(&mut match_, prop, value)?,
                "path_match" => add_entries(&mut path_match, prop, value)?,
                "unmatch" => add_entries(&mut unmatch, prop, value)?,
                "path_unmatch" => add_entries(&mut path_unmatch, prop, value)?,
                "match_mapping_type" => add_entries(&mut match_mapping_type, prop, value)?,
                "unmatch_mapping_type" => add_entries(&mut unmatch_mapping_type, prop, value)?,
                "match_pattern" => match_pattern = entry_text(value)?,
                "mapping" | "runtime" => {
                    if mapping.is_some() {
                        return Err(mpe(format!(
                            "mapping and runtime cannot be both specified in the same dynamic template [{name}]"
                        )));
                    }
                    mapping = match value {
                        Value::Object(o) => Some(o.clone()),
                        Value::Null => None,
                        other => return Err(class_cast_to_map(other)),
                    };
                    runtime = prop == "runtime";
                }
                _ => return Err(iae(format!("Illegal dynamic template parameter: [{prop}]"))),
            }
        }
        let Some(mapping) = mapping else {
            return Err(mpe(format!("template [{name}] must have either mapping or runtime set")));
        };
        // match, path_match and unmatch_mapping_type imply
        // "match_mapping_type: *" when it is not given
        let wildcard = (match_mapping_type.is_empty()
            && (!match_.is_empty() || !path_match.is_empty() || !unmatch_mapping_type.is_empty()))
            || (match_mapping_type.len() == 1 && match_mapping_type[0] == "*");
        if !wildcard && runtime {
            let mut unsupported = Vec::new();
            for t in &match_mapping_type {
                let t = XContentFieldType::from_string(t)?;
                if !t.supports_runtime_field() {
                    unsupported.push(t.name());
                }
            }
            if !unsupported.is_empty() {
                let one = unsupported.len() == 1;
                return Err(mpe(format!(
                    "Dynamic template [{name}] defines a runtime field but type{} [{}] {} not supported as runtime field",
                    if one { "" } else { "s" },
                    unsupported.join(", "),
                    if one { "is" } else { "are" }
                )));
            }
        }
        // the unmatched set is collected first; the matched types are
        // converted as the filter consumes them
        let unmatched =
            unmatch_mapping_type.iter().map(|t| XContentFieldType::from_string(t)).collect::<Result<Vec<_>, _>>()?;
        let mut types = Vec::new();
        if wildcard {
            types.extend(XContentFieldType::ALL.into_iter().filter(|t| !runtime || t.supports_runtime_field()));
            types.retain(|t| !unmatched.contains(t));
        } else {
            for t in &match_mapping_type {
                let t = XContentFieldType::from_string(t)?;
                if !unmatched.contains(&t) {
                    types.push(t);
                }
            }
        }
        let match_type = MatchType::from_string(&match_pattern)?;
        Ok(DynamicTemplate {
            name: name.to_string(),
            path_match,
            path_unmatch,
            match_,
            unmatch,
            match_mapping_type,
            unmatch_mapping_type,
            types,
            match_type,
            mapping,
            runtime,
        })
    }

    /// The patterns MatchType.validate checks.
    fn patterns(&self) -> impl Iterator<Item = &String> {
        self.match_.iter().chain(&self.unmatch).chain(&self.path_match).chain(&self.path_unmatch)
    }

    /// DynamicTemplate.match: by name when the request names a template
    /// for the field, else by value type, then patterns.
    pub fn matches(&self, template_name: Option<&str>, path: &str, field_name: &str, ty: XContentFieldType) -> bool {
        if let Some(name) = template_name {
            return name == self.name;
        }
        if !self.types.contains(&ty) {
            return false;
        }
        let any = |patterns: &[String], value: &str| patterns.iter().any(|p| self.pattern_matches(p, value));
        if !self.path_match.is_empty() && !any(&self.path_match, path) {
            return false;
        }
        if !self.match_.is_empty() && !any(&self.match_, field_name) {
            return false;
        }
        if any(&self.path_unmatch, path) || any(&self.unmatch, field_name) {
            return false;
        }
        !(self.runtime && !ty.supports_runtime_field())
    }

    /// MatchType.matches: Regex.simpleMatch (a regex template with
    /// patterns is refused when parsed, so never matches here)
    fn pattern_matches(&self, pattern: &str, value: &str) -> bool {
        match self.match_type {
            MatchType::Default | MatchType::Simple => glob_match(pattern, value),
            MatchType::Regex => false,
        }
    }

    /// DynamicTemplate.mappingType: the mapping's type with the
    /// dynamic-type placeholders replaced, or the value's default type; an
    /// unset or substituted `text` with `index: not_analyzed` or `no` is a
    /// keyword field.
    pub fn mapping_type(&self, dynamic_type: &str) -> Result<String, MappingError> {
        let given = self.mapping.get("type");
        let ty = match given {
            None => dynamic_type.to_string(),
            Some(Value::Null) => {
                return Err(failed(
                    "null_pointer_exception",
                    "Cannot invoke \"Object.toString()\" because the return value of \"java.util.Map.get(Object)\" is null",
                ))
            }
            Some(v) => java_class_and_text(v)
                .1
                .replace("{{dynamic_type}}", dynamic_type)
                .replace("{dynamic_type}", dynamic_type)
                .replace("{{dynamicType}}", dynamic_type)
                .replace("{dynamicType}", dynamic_type),
        };
        let unchanged = matches!(given, Some(Value::String(s)) if *s == ty);
        if !unchanged && ty == "text" {
            if let Some(Value::String(index)) = self.mapping.get("index") {
                if index == "not_analyzed" || index == "no" {
                    return Ok("keyword".into());
                }
            }
        }
        Ok(ty)
    }

    /// Whether the mapping names a type (FieldMapper.Builder.parse removes
    /// it, and names the type in its messages, null when absent).
    pub fn has_type(&self) -> bool {
        self.mapping.contains_key("type")
    }

    /// DynamicTemplate.mappingForName: the mapping with `{name}`,
    /// `{dynamic_type}` and `{{param}}` placeholders replaced in every key
    /// and string, each map rebuilt as the HashMap Elasticsearch builds.
    pub fn mapping_for_name(&self, name: &str, dynamic_type: &str, params: &HashMap<String, String>) -> Map<String, Value> {
        process_map(&self.mapping, name, dynamic_type, params)
    }

    /// DynamicTemplate.toXContent: the patterns (one as a string, several
    /// as a list), match_pattern when given, then the mapping with its top
    /// level keys sorted (a TreeMap).
    pub fn to_xcontent(&self) -> Value {
        let mut o = Map::new();
        for (key, list) in [
            ("match", &self.match_),
            ("path_match", &self.path_match),
            ("unmatch", &self.unmatch),
            ("path_unmatch", &self.path_unmatch),
            ("match_mapping_type", &self.match_mapping_type),
            ("unmatch_mapping_type", &self.unmatch_mapping_type),
        ] {
            match list.as_slice() {
                [] => {}
                [one] => {
                    o.insert(key.into(), Value::String(one.clone()));
                }
                many => {
                    o.insert(key.into(), Value::Array(many.iter().cloned().map(Value::String).collect()));
                }
            }
        }
        if self.match_type != MatchType::Default {
            o.insert("match_pattern".into(), self.match_type.name().into());
        }
        let mut keys: Vec<&String> = self.mapping.keys().collect();
        // String.compareTo: UTF-16 code units
        keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let sorted: Map<String, Value> = keys.into_iter().map(|k| (k.clone(), self.mapping[k].clone())).collect();
        o.insert(if self.runtime { "runtime" } else { "mapping" }.into(), Value::Object(sorted));
        Value::Object(o)
    }

    /// RootObjectMapper.validateDynamicTemplate: the template's mapping
    /// must parse for at least one of the value types it matches (a
    /// mapping that names the field cannot be checked up front).
    fn validate(&self, analysis: &std::sync::Arc<crate::analysis::IndexAnalyzers>) -> Result<(), MappingError> {
        if contains_snippet_map(&self.mapping, "{name}") {
            return Ok(());
        }
        let mut last_error: Option<MappingError> = None;
        for &ty in &self.types {
            let dynamic_type = ty.default_mapping_type();
            let mapping_type = self.mapping_type(dynamic_type)?;
            match self.validate_type(dynamic_type, &mapping_type, analysis) {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(e) => last_error = Some(e),
            }
        }
        let Some(cause) = last_error else { return Ok(()) };
        let types: Vec<&str> = self.types.iter().map(|t| t.name()).collect();
        let content = serde_json::to_string(&self.to_xcontent()).expect("a JSON value always serializes");
        let message = format!(
            "dynamic template [{}] has invalid content [{content}], attempted to validate it with the following match_mapping_type: [{}]",
            self.name,
            types.join(", ")
        );
        // IllegalArgumentException(message, lastError), as MapperService
        // wraps it
        let inner = cause.reason.strip_prefix("Failed to parse mapping: ").unwrap_or(&cause.reason).to_string();
        let mut nested = vec![(cause.cause_type, inner)];
        nested.extend(cause.nested);
        Err(MappingError { nested, ..iae(message) })
    }

    /// RootObjectMapper.validate for one value type: the mapping for the
    /// name `__dynamic__<template>` parsed and built by the type's parser,
    /// leaving no parameter unread. A mapping only this port cannot build
    /// yet is valid (Elasticsearch builds it).
    fn validate_type(
        &self,
        dynamic_type: &str,
        mapping_type: &str,
        analysis: &std::sync::Arc<crate::analysis::IndexAnalyzers>,
    ) -> Result<(), MappingError> {
        if !KNOWN_TYPES.contains(&mapping_type) {
            return Err(iae(format!("No mapper found for type [{mapping_type}]")));
        }
        let name = format!("__dynamic__{}", self.name);
        let config = self.mapping_for_name(&name, dynamic_type, &HashMap::new());
        match super::template_mapper(&name, &name, mapping_type, &config, true, analysis) {
            Ok(_) => Ok(()),
            Err(e) if e.error_type == "feature_not_supported" => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// What this port cannot do with the template.
    fn unsupported(&self) -> Option<String> {
        if self.runtime {
            return Some(format!(
                "dynamic template [{}] defining runtime fields ([runtime]) is not supported yet",
                self.name
            ));
        }
        if self.match_type == MatchType::Regex && self.patterns().next().is_some() {
            return Some(format!("[match_pattern] [regex] of dynamic template [{}] is not supported yet", self.name));
        }
        None
    }
}

/// RootObjectMapper.parseDynamicTemplates: an array of single-key objects,
/// each parsed and validated in turn.
pub(super) fn parse_dynamic_templates(v: &Value, pending: &mut Pending) -> Result<Vec<DynamicTemplate>, MappingError> {
    let Value::Array(nodes) = v else {
        return Err(mpe("Dynamic template syntax error. An array of named objects is expected."));
    };
    let mut templates = Vec::with_capacity(nodes.len());
    for node in nodes {
        let tmpl = match node {
            Value::Object(o) => o,
            Value::Null => {
                return Err(failed("null_pointer_exception", "Cannot invoke \"java.util.Map.size()\" because \"tmpl\" is null"))
            }
            other => return Err(class_cast_to_map(other)),
        };
        if tmpl.len() != 1 {
            return Err(mpe("A dynamic template must be defined with a name"));
        }
        let (name, params) = tmpl.iter().next().expect("one entry");
        let conf = match params {
            Value::Object(o) => o,
            Value::Null => {
                return Err(failed(
                    "null_pointer_exception",
                    "Cannot invoke \"java.util.Map.entrySet()\" because \"conf\" is null",
                ))
            }
            other => return Err(class_cast_to_map(other)),
        };
        let template = DynamicTemplate::parse(name, conf)?;
        match template.unsupported() {
            // Elasticsearch validates these with what is not ported
            Some(reason) => pending.unsupported(reason),
            None => template.validate(&pending.analysis)?,
        }
        templates.push(template);
    }
    Ok(templates)
}

/// The template a value at `path` (named `field_name`) gets: the one the
/// request names for the path, else the first that matches.
/// (DocumentParserContext.findDynamicTemplate; None with a name means the
/// name matches no template, which the caller reports.)
pub fn find<'t>(
    templates: &'t [DynamicTemplate],
    requested: Option<&str>,
    path: &str,
    field_name: &str,
    ty: XContentFieldType,
) -> Option<&'t DynamicTemplate> {
    templates.iter().find(|t| t.matches(requested, path, field_name, ty))
}

fn process_map(map: &Map<String, Value>, name: &str, dynamic_type: &str, params: &HashMap<String, String>) -> Map<String, Value> {
    // new HashMap<>() filled in the source's order (a key repeated by the
    // substitution keeps its first place and its last value)
    let mut keys: Vec<String> = Vec::with_capacity(map.len());
    let mut values: Vec<Value> = Vec::with_capacity(map.len());
    for (k, v) in map {
        let key = process_string(k, name, dynamic_type, params);
        let value = extract_value(v, name, dynamic_type, params);
        match keys.iter().position(|x| *x == key) {
            Some(i) => values[i] = value,
            None => {
                keys.push(key);
                values.push(value);
            }
        }
    }
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    core_codec_lucene::java_hash::hash_map_order(&refs)
        .into_iter()
        .map(|i| (keys[i].clone(), values[i].clone()))
        .collect()
}

fn extract_value(value: &Value, name: &str, dynamic_type: &str, params: &HashMap<String, String>) -> Value {
    match value {
        Value::Object(m) => Value::Object(process_map(m, name, dynamic_type, params)),
        Value::Array(items) => Value::Array(items.iter().map(|v| extract_value(v, name, dynamic_type, params)).collect()),
        Value::String(s) => Value::String(process_string(s, name, dynamic_type, params)),
        other => other.clone(),
    }
}

/// DynamicTemplate.processString
fn process_string(s: &str, name: &str, dynamic_type: &str, params: &HashMap<String, String>) -> String {
    let mut s = s.to_string();
    if s.contains("{{") {
        s = s.replace("{{name}}", name).replace("{{dynamic_type}}", dynamic_type).replace("{{dynamicType}}", dynamic_type);
    }
    if s.contains('{') {
        s = s.replace("{name}", name).replace("{dynamic_type}", dynamic_type).replace("{dynamicType}", dynamic_type);
    }
    if !s.contains("{{") {
        return s;
    }
    replace_params(&s, params)
}

/// The `\{\{(.*?)}}` matches of a string (`.` stops at line terminators)
/// replaced by the parameters they name, an unknown one by nothing.
fn replace_params(s: &str, params: &HashMap<String, String>) -> String {
    let is_terminator = |c: char| matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut copied = 0;
    while i < s.len() {
        if s[i..].starts_with("{{") {
            let body = &s[i + 2..];
            let mut end = None;
            for (j, c) in body.char_indices() {
                if body[j..].starts_with("}}") {
                    end = Some(j);
                    break;
                }
                if is_terminator(c) {
                    break;
                }
            }
            if let Some(j) = end {
                out.push_str(&s[copied..i]);
                out.push_str(params.get(&body[..j]).map(String::as_str).unwrap_or(""));
                i += 2 + j + 2;
                copied = i;
                continue;
            }
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&s[copied..]);
    out
}

fn contains_snippet_map(map: &Map<String, Value>, snippet: &str) -> bool {
    map.iter().any(|(k, v)| k.contains(snippet) || contains_snippet(v, snippet))
}

fn contains_snippet(value: &Value, snippet: &str) -> bool {
    match value {
        Value::Object(m) => contains_snippet_map(m, snippet),
        Value::Array(items) => items.iter().any(|v| contains_snippet(v, snippet)),
        Value::String(s) => s.contains(snippet),
        _ => false,
    }
}

/// RootObjectMapper.parseDynamicTemplates' warning for names given more
/// than once (in the order they repeat, a LinkedHashSet), for a mapping
/// source (with or without its `_doc` wrapper) parsed into the index or
/// throwaway template index `source_description` names: `index [x]` or
/// `template [t]`.
pub fn warn_duplicate_dynamic_templates(mapping: &Value, source_description: &str) {
    let root = match mapping.as_object() {
        Some(o) if o.len() == 1 && o.contains_key("_doc") => &o["_doc"],
        _ => mapping,
    };
    let Some(Value::Array(templates)) = root.get("dynamic_templates") else {
        return;
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut duplicates: Vec<&str> = Vec::new();
    for t in templates {
        let Some(name) = t.as_object().filter(|o| o.len() == 1).and_then(|o| o.keys().next()) else {
            continue;
        };
        if seen.contains(&name.as_str()) {
            if !duplicates.contains(&name.as_str()) {
                duplicates.push(name);
            }
        } else {
            seen.push(name);
        }
    }
    if duplicates.is_empty() {
        return;
    }
    let names = format!("[{}]", duplicates.join(", "));
    let first_sentence = if duplicates.len() == 1 {
        format!("Dynamic template {names} in {source_description} is defined more than once.")
    } else {
        format!("Dynamic templates {names} in {source_description} are defined more than once.")
    };
    crate::header_warning::add_warning(&format!(
        "{first_sentence} It is not defined which of the duplicate definitions takes effect. \
         Defining multiple dynamic templates with the same name will be rejected in a future version."
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template(conf: Value) -> Result<DynamicTemplate, MappingError> {
        DynamicTemplate::parse("t", conf.as_object().unwrap())
    }

    #[test]
    fn match_mapping_types_as_elasticsearch_reads_them() {
        let t = template(json!({"match": "*name", "mapping": {"type": "keyword"}})).unwrap();
        assert_eq!(t.types.len(), 7);
        let t = template(json!({"mapping": {"type": "keyword"}})).unwrap();
        assert!(t.types.is_empty());
        let t = template(json!({"match_mapping_type": "*", "unmatch_mapping_type": ["object", "boolean"], "mapping": {}})).unwrap();
        let names: Vec<&str> = t.types.iter().map(|t| t.name()).collect();
        assert_eq!(names, ["string", "long", "double", "date", "binary"]);
        let t = template(json!({"runtime": {}, "match": "x"})).unwrap();
        assert_eq!(t.types.len(), 5);
        // the unmatched types convert first
        let e = template(json!({"match_mapping_type": "nope", "unmatch_mapping_type": "bad", "mapping": {}})).unwrap_err();
        assert!(e.reason.ends_with("No field type matched on [bad], possible values are [object, string, long, double, boolean, date, binary]"));
        let e = template(json!({"match_mapping_type": ["object", "binary"], "runtime": {}})).unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse mapping: Dynamic template [t] defines a runtime field but types [object, binary] are not supported as runtime field"
        );
        let e = template(json!({"match": 1, "foo": 1, "mapping": {}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Illegal dynamic template parameter: [foo]");
        let e = template(json!({"match": ["a", 1], "mapping": {}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: [match] values must either be a string or list of strings, but was [[a, 1]]");
        let e = template(json!({"mapping": {}, "runtime": {}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: mapping and runtime cannot be both specified in the same dynamic template [t]");
        let e = template(json!({"match": "x"})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: template [t] must have either mapping or runtime set");
        let e = template(json!({"match_pattern": "glob", "mapping": {}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: No matching pattern matched on [glob]");
    }

    #[test]
    fn matching_and_substitution() {
        let t = template(json!({
            "match": ["*name", "user*"], "unmatch": "*one", "path_unmatch": "*.middle",
            "mapping": {"type": "{dynamic_type}", "meta": {"{name}": "{{unit}} of {{other}}", "u": "{{unit"}}
        }))
        .unwrap();
        let ty = XContentFieldType::String;
        assert!(t.matches(None, "a.username", "username", ty));
        assert!(!t.matches(None, "a.userone", "userone", ty));
        assert!(!t.matches(None, "x.middle", "middle", ty));
        assert!(t.matches(Some("t"), "q", "q", XContentFieldType::Object));
        assert!(!t.matches(Some("u"), "a.username", "username", ty));
        assert_eq!(t.mapping_type("long").unwrap(), "long");
        let params = HashMap::from([("unit".to_string(), "ms".to_string())]);
        let m = t.mapping_for_name("f", "text", &params);
        assert_eq!(Value::Object(m), json!({"meta": {"f": "ms of ", "u": "{{unit"}, "type": "text"}));
        let t = template(json!({"mapping": {"index": "not_analyzed"}})).unwrap();
        assert_eq!(t.mapping_type("text").unwrap(), "keyword");
        assert_eq!(t.mapping_type("long").unwrap(), "long");
        assert_eq!(replace_params("{{{a}}x{{b\n}}{{", &HashMap::new()), "x{{b\n}}{{");
    }

    #[test]
    fn serialized_as_elasticsearch_writes_it() {
        let t = template(json!({
            "mapping": {"type": "keyword", "doc_values": false, "a": {"z": 1, "b": 2}},
            "match_mapping_type": "string", "match": ["a", "b"], "match_pattern": "simple"
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_string(&t.to_xcontent()).unwrap(),
            r#"{"match":["a","b"],"match_mapping_type":"string","match_pattern":"simple","mapping":{"a":{"z":1,"b":2},"doc_values":false,"type":"keyword"}}"#
        );
    }
}
