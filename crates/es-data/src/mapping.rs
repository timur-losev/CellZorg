// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/MappingParser.java
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (TypeParser, dotted names)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parameter parsing, MultiFields order)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/BooleanFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java (lenient values)
//
// The mapping model for the field types the write path supports: object,
// text, keyword, long, integer, short, byte, date, boolean. Every parameter
// ES accepts for these types is either honoured or rejected with an explicit
// "not supported yet" error; unknown parameters and types fail the way ES
// fails them. Multi-fields are kept sorted by full path (MultiFields sorts
// its mappers so), object properties by name.
//
// JVM artifact not carried over: the Parameter<T> builder/merge machinery,
// which exists to support mapping updates and serialization; this model is
// parsed once from the final mapping.

use std::collections::BTreeMap;

use serde_json::Value;

/// Lucene IndexWriter.MAX_TERM_LENGTH, the keyword preflight limit.
pub const MAX_TERM_LENGTH: usize = 32766;
/// TextFieldMapper.Defaults.POSITION_INCREMENT_GAP
pub const POSITION_INCREMENT_GAP: u32 = 100;
/// The default date format.
pub const DEFAULT_DATE_FORMAT: &str = "strict_date_optional_time||epoch_millis";

#[derive(Debug, Clone)]
pub struct MappingError {
    /// mapper_parsing_exception, or feature_not_supported for valid ES
    /// mappings this port does not handle yet (COMPATIBILITY §5)
    pub error_type: &'static str,
    pub reason: String,
    /// Type of the exception MapperService wrapped into "Failed to parse
    /// mapping: ..." (mapper_parsing_exception, or illegal_argument_exception
    /// for field-name validation).
    pub cause_type: &'static str,
}

impl MappingError {
    pub fn parse(reason: impl Into<String>) -> Self {
        MappingError {
            error_type: "mapper_parsing_exception",
            reason: reason.into(),
            cause_type: "mapper_parsing_exception",
        }
    }
    /// An IllegalArgumentException wrapped by MapperService.
    pub fn parse_iae(reason: impl Into<String>) -> Self {
        MappingError { cause_type: "illegal_argument_exception", ..Self::parse(reason) }
    }
    pub fn not_supported(reason: impl Into<String>) -> Self {
        MappingError { error_type: "feature_not_supported", reason: reason.into(), cause_type: "feature_not_supported" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dynamic {
    True,
    False,
    Strict,
    Runtime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberType {
    Long,
    Integer,
    Short,
    Byte,
}

impl NumberType {
    pub fn name(self) -> &'static str {
        match self {
            NumberType::Long => "long",
            NumberType::Integer => "integer",
            NumberType::Short => "short",
            NumberType::Byte => "byte",
        }
    }
}

/// Postings detail requested through `index_options`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexOptionsParam {
    Docs,
    Freqs,
    Positions,
}

#[derive(Clone, Debug)]
pub enum LeafKind {
    Text { position_increment_gap: u32, norms: bool, index_options: IndexOptionsParam },
    Keyword { ignore_above: Option<usize>, null_value: Option<String>, norms: bool, index_options: IndexOptionsParam },
    Number { ty: NumberType, coerce: bool, ignore_malformed: bool, null_value: Option<i64> },
    Date { ignore_malformed: bool, null_value: Option<i64> },
    Boolean { null_value: Option<bool> },
}

impl LeafKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            LeafKind::Text { .. } => "text",
            LeafKind::Keyword { .. } => "keyword",
            LeafKind::Number { ty, .. } => ty.name(),
            LeafKind::Date { .. } => "date",
            LeafKind::Boolean { .. } => "boolean",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldMapping {
    pub full_path: String,
    pub kind: LeafKind,
    pub index: bool,
    pub doc_values: bool,
    pub store: bool,
    /// sorted by full path
    pub multi_fields: Vec<FieldMapping>,
    /// parameters that change no indexing behaviour here but are part of
    /// the mapping source Elasticsearch stores and returns
    pub echo: Echo,
}

/// Explicitly given parameter values kept for the mapping source
/// (mapping_source.rs). `None` / false = not given or default.
#[derive(Clone, Debug, Default)]
pub struct Echo {
    pub meta: Option<serde_json::Map<String, Value>>,
    pub eager_global_ordinals: bool,
    pub split_queries_on_whitespace: bool,
    pub similarity: Option<String>,
    pub analyzer: Option<String>,
    pub search_analyzer: Option<String>,
    pub search_quote_analyzer: Option<String>,
    /// text: position_increment_gap as given (default: the analyzer's gap)
    pub position_increment_gap: Option<u32>,
    pub fielddata: bool,
    pub fielddata_frequency_filter: Option<Value>,
    /// date: format as given
    pub format: Option<String>,
    /// date: null_value as given (a string)
    pub null_value_text: Option<String>,
    /// numbers: coerce / ignore_malformed were given (Explicit<Boolean>
    /// parameters are serialized whenever given, default value or not)
    pub explicit_coerce: bool,
    pub explicit_ignore_malformed: bool,
}

#[derive(Clone, Debug)]
pub struct ObjectMapping {
    pub full_path: String,
    pub enabled: bool,
    /// None = inherit from the parent (the root inherits `true`)
    pub dynamic: Option<Dynamic>,
    pub properties: BTreeMap<String, Mapper>,
}

#[derive(Clone, Debug)]
pub enum Mapper {
    Leaf(FieldMapping),
    Object(ObjectMapping),
}

#[derive(Clone, Debug)]
pub struct Mapping {
    pub root: ObjectMapping,
    /// the root `_meta` object, if given
    pub meta: Option<serde_json::Map<String, Value>>,
}

fn err<T>(msg: impl Into<String>) -> Result<T, MappingError> {
    Err(MappingError::parse(msg))
}

fn nyi<T>(msg: impl Into<String>) -> Result<T, MappingError> {
    Err(MappingError::not_supported(msg))
}

/// XContentMapValues.nodeBooleanValue(node, name)
fn bool_param(v: &Value, name: &str) -> Result<bool, MappingError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" => Ok(false),
        other => {
            let shown = match other {
                Value::String(s) => s.clone(),
                o => o.to_string(),
            };
            err(format!(
                "Could not convert [{name}] to boolean: Failed to parse value [{shown}] as only [true] or [false] are allowed."
            ))
        }
    }
}

fn int_param(v: &Value, name: &str) -> Result<i64, MappingError> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .ok_or_else(|| MappingError::parse(format!("unable to parse [{name}]"))),
        Value::String(s) => s.parse::<i64>().map_err(|_| MappingError::parse(format!("For input string: \"{s}\""))),
        _ => err(format!("unable to parse [{name}]")),
    }
}

fn parse_dynamic(v: &Value) -> Result<Dynamic, MappingError> {
    let s = match v {
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::String(s) => s.to_lowercase(),
        other => other.to_string(),
    };
    match s.as_str() {
        "true" => Ok(Dynamic::True),
        "false" => Ok(Dynamic::False),
        "strict" => Ok(Dynamic::Strict),
        "runtime" => Ok(Dynamic::Runtime),
        _ => err(format!("No enum constant org.elasticsearch.index.mapper.ObjectMapper.Dynamic.{}", s.to_uppercase())),
    }
}

fn index_options(v: &Value, field: &str, allowed: &[&str]) -> Result<IndexOptionsParam, MappingError> {
    let s = v.as_str().unwrap_or_default();
    if !allowed.contains(&s) {
        return err(format!(
            "Unknown value [{s}] for field [index_options] - accepted values are {}",
            format!("{allowed:?}").replace('"', "")
        ));
    }
    match s {
        "docs" => Ok(IndexOptionsParam::Docs),
        "freqs" => Ok(IndexOptionsParam::Freqs),
        "positions" => Ok(IndexOptionsParam::Positions),
        _ => nyi(format!("[index_options] [{s}] on field [{field}] is not supported yet")),
    }
}

impl Mapping {
    /// Parse a mapping as given to create-index (`{"properties": ...}`) or as
    /// persisted in the cluster state (`{"_doc": {...}}`).
    pub fn parse(v: &Value) -> Result<Mapping, MappingError> {
        let Some(mut obj) = v.as_object() else {
            return err("Failed to parse mapping: mapping must be an object");
        };
        if obj.len() == 1 {
            if let Some(Value::Object(inner)) = obj.get("_doc") {
                obj = inner;
            }
        }
        let mut root =
            ObjectMapping { full_path: String::new(), enabled: true, dynamic: None, properties: BTreeMap::new() };
        let mut meta = None;
        let mut unsupported: Vec<String> = Vec::new();
        for (k, val) in obj {
            match k.as_str() {
                "properties" => parse_properties(val, "", &mut root.properties)?,
                "dynamic" => root.dynamic = Some(parse_dynamic(val)?),
                "enabled" => root.enabled = bool_param(val, "enabled")?,
                "_meta" => match val {
                    Value::Object(m) => meta = Some(m.clone()),
                    Value::Null => meta = None,
                    _ => return nyi("a non-object root [_meta] is not supported yet"),
                },
                "date_detection" | "numeric_detection" | "dynamic_templates" | "dynamic_date_formats"
                | "_source" | "_routing" | "runtime" | "subobjects" | "_field_names" | "_data_stream_timestamp" => {
                    return nyi(format!("root mapping parameter [{k}] is not supported yet"));
                }
                _ => unsupported.push(format!("{k} : {val}")),
            }
        }
        if !unsupported.is_empty() {
            return err(format!(
                "Failed to parse mapping: Root mapping definition has unsupported parameters:  [{}]",
                unsupported.join("] [")
            ));
        }
        Ok(Mapping { root, meta })
    }

    /// The mapper at a full dotted path, if mapped (multi-fields included).
    pub fn lookup(&self, full_path: &str) -> Option<&FieldMapping> {
        fn find<'m>(o: &'m ObjectMapping, path: &str) -> Option<&'m FieldMapping> {
            for (name, m) in &o.properties {
                match m {
                    Mapper::Leaf(f) => {
                        if f.full_path == path {
                            return Some(f);
                        }
                        if let Some(sub) = f.multi_fields.iter().find(|s| s.full_path == path) {
                            return Some(sub);
                        }
                    }
                    Mapper::Object(child) => {
                        let prefix = if o.full_path.is_empty() { name.clone() } else { format!("{}.{name}", o.full_path) };
                        if path.starts_with(&format!("{prefix}.")) {
                            if let Some(f) = find(child, path) {
                                return Some(f);
                            }
                        }
                    }
                }
            }
            None
        }
        find(&self.root, full_path)
    }
}

/// Character.isWhitespace (what String.isBlank tests): Unicode space,
/// line and paragraph separators except the non-breaking ones, plus the
/// ASCII controls \t \n \u000B \f \r and \u001C-\u001F.
fn java_is_whitespace(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}' | ' ' | '\u{1680}'
        | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}')
}

/// ObjectMapper.validateFieldName (IllegalArgumentExceptions).
fn validate_field_name(name: &str) -> Result<(), MappingError> {
    if name.is_empty() {
        return Err(MappingError::parse_iae("Failed to parse mapping: field name cannot be an empty string"));
    }
    if name.chars().all(java_is_whitespace) {
        return Err(MappingError::parse_iae("Failed to parse mapping: field name cannot contain only whitespaces"));
    }
    Ok(())
}

/// The mapper types the default distribution registers (server, modules
/// and the bundled plugins; probed against a live 9.6.0 node, since the
/// x-pack registrations cannot be read).
const KNOWN_TYPES: &[&str] = &[
    "object", "text", "keyword", "long", "integer", "short", "byte", "date", "boolean", "double", "float",
    "half_float", "scaled_float", "unsigned_long", "ip", "binary", "nested", "flattened", "geo_point",
    "geo_shape", "point", "shape", "date_nanos", "match_only_text", "wildcard", "constant_keyword", "version",
    "completion", "search_as_you_type", "token_count", "dense_vector", "sparse_vector", "rank_feature",
    "rank_features", "percolator", "join", "alias", "integer_range", "float_range", "long_range",
    "double_range", "date_range", "ip_range", "histogram", "exponential_histogram", "aggregate_metric_double",
    "counted_keyword", "semantic_text", "passthrough", "rank_vectors", "pattern_text", "tdigest",
];

fn unknown_type<T>(ty: &str, key: &str) -> Result<T, MappingError> {
    err(format!(
        "Failed to parse mapping: The mapper type [{ty}] declared on field [{key}] does not exist. It might have been created within a future version or requires a plugin to be installed. Check the documentation."
    ))
}

/// ObjectMapper.TypeParser.parseProperties: the declared or derived type of
/// one property (`key` as written in the mapping).
fn property_type(key: &str, obj: &serde_json::Map<String, Value>) -> Result<String, MappingError> {
    let ty = match obj.get("type") {
        None | Some(Value::Null) => {
            let has = |k: &str| obj.get(k).is_some_and(|v| !v.is_null());
            if has("properties") || (obj.len() == 1 && has("enabled")) {
                "object".to_string()
            } else {
                return err(format!("Failed to parse mapping: No type specified for field [{key}]"));
            }
        }
        Some(Value::String(t)) => t.clone(),
        Some(other) => java_class_and_text(other).1, // typeNode.toString()
    };
    if !KNOWN_TYPES.contains(&ty.as_str()) {
        return unknown_type(&ty, key);
    }
    Ok(ty)
}

fn parse_properties(v: &Value, parent: &str, out: &mut BTreeMap<String, Mapper>) -> Result<(), MappingError> {
    let Some(props) = v.as_object() else {
        return err("Failed to parse mapping: [properties] must be an object");
    };
    for (key, def) in props {
        validate_field_name(key)?;
        let obj = match def {
            Value::Object(o) => o,
            // an empty array stands for an empty map (clients that cannot send one)
            Value::Array(a) if a.is_empty() => continue,
            // sic: ES prints the class of the field name
            _ => {
                return err(format!(
                    "Failed to parse mapping: Expected map for property [fields] on field [{key}] but got a class java.lang.String"
                ))
            }
        };
        let ty = property_type(key, obj)?;
        // "a.b" in properties means object a with property b; Java's
        // String.split drops trailing empty strings
        let mut parts: Vec<&str> = key.split('.').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let Some((leaf, intermediates)) = parts.split_last() else {
            return Err(MappingError::parse_iae("Failed to parse mapping: field name cannot contain only dots"));
        };
        validate_field_name(leaf)?;
        let full = if parent.is_empty() { parts.join(".") } else { format!("{parent}.{}", parts.join(".")) };
        let mapper = parse_mapper(&full, &ty, obj)?;
        for p in intermediates.iter().rev() {
            validate_field_name(p)?;
        }
        insert_path(out, parent, &parts, mapper)?;
    }
    Ok(())
}

fn insert_path(out: &mut BTreeMap<String, Mapper>, parent: &str, parts: &[&str], m: Mapper) -> Result<(), MappingError> {
    let name = parts[0];
    let full = if parent.is_empty() { name.to_string() } else { format!("{parent}.{name}") };
    if parts.len() == 1 {
        match (out.get_mut(name), m) {
            (Some(Mapper::Object(existing)), Mapper::Object(new)) => existing.properties.extend(new.properties),
            (_, m) => {
                out.insert(name.to_string(), m);
            }
        }
        return Ok(());
    }
    let entry = out.entry(name.to_string()).or_insert_with(|| {
        Mapper::Object(ObjectMapping { full_path: full.clone(), enabled: true, dynamic: None, properties: BTreeMap::new() })
    });
    match entry {
        Mapper::Object(o) => insert_path(&mut o.properties, &full, &parts[1..], m),
        Mapper::Leaf(_) => err(format!("Failed to parse mapping: field [{full}] is both a leaf and an object")),
    }
}

fn parse_mapper(full: &str, ty: &str, obj: &serde_json::Map<String, Value>) -> Result<Mapper, MappingError> {
    if ty == "object" {
        let mut o = ObjectMapping { full_path: full.to_string(), enabled: true, dynamic: None, properties: BTreeMap::new() };
        for (k, v) in obj {
            match k.as_str() {
                "type" => {}
                "properties" => parse_properties(v, full, &mut o.properties)?,
                "enabled" => o.enabled = bool_param(v, "enabled")?,
                "dynamic" => o.dynamic = Some(parse_dynamic(v)?),
                "subobjects" => return nyi(format!("[subobjects] on object [{full}] is not supported yet")),
                _ => {
                    return err(format!("Failed to parse mapping: unknown parameter [{k}] on mapper [{full}] of type [object]"))
                }
            }
        }
        return Ok(Mapper::Object(o));
    }
    Ok(Mapper::Leaf(parse_leaf(full, ty, obj, false)?))
}

fn parse_leaf(
    full: &str,
    ty: &str,
    obj: &serde_json::Map<String, Value>,
    in_multi_field: bool,
) -> Result<FieldMapping, MappingError> {
    let mut f = FieldMapping {
        full_path: full.to_string(),
        kind: match ty {
            "text" => LeafKind::Text {
                position_increment_gap: POSITION_INCREMENT_GAP,
                norms: true,
                index_options: IndexOptionsParam::Positions,
            },
            "keyword" => {
                LeafKind::Keyword { ignore_above: None, null_value: None, norms: false, index_options: IndexOptionsParam::Docs }
            }
            "long" | "integer" | "short" | "byte" => LeafKind::Number {
                ty: match ty {
                    "long" => NumberType::Long,
                    "integer" => NumberType::Integer,
                    "short" => NumberType::Short,
                    _ => NumberType::Byte,
                },
                coerce: true,
                ignore_malformed: false,
                null_value: None,
            },
            "date" => LeafKind::Date { ignore_malformed: false, null_value: None },
            "boolean" => LeafKind::Boolean { null_value: None },
            _ if KNOWN_TYPES.contains(&ty) => {
                return nyi(format!("field type [{ty}] on field [{full}] is not supported yet"));
            }
            _ => return unknown_type(ty, full.rsplit('.').next().unwrap_or(full)),
        },
        index: true,
        doc_values: !matches!(ty, "text"),
        store: false,
        multi_fields: Vec::new(),
        echo: Echo::default(),
    };
    let unknown = |k: &str| MappingError::parse(format!("Failed to parse mapping: unknown parameter [{k}] on mapper [{full}] of type [{ty}]"));
    let unsupported = |k: &str| MappingError::not_supported(format!("parameter [{k}] on field [{full}] of type [{ty}] is not supported yet"));
    for (k, v) in obj {
        match (k.as_str(), &mut f.kind) {
            ("type", _) => {}
            ("index", _) => f.index = bool_param(v, "index")?,
            ("store", _) => f.store = bool_param(v, "store")?,
            ("doc_values", LeafKind::Text { .. }) => {
                if bool_param(v, "doc_values")? {
                    return Err(unsupported(k));
                }
            }
            ("doc_values", _) => f.doc_values = bool_param(v, "doc_values")?,
            ("meta", _) => f.echo.meta = parse_meta(full, v)?,
            ("fields", LeafKind::Text { .. } | LeafKind::Keyword { .. } | LeafKind::Number { .. } | LeafKind::Date { .. } | LeafKind::Boolean { .. }) => {
                if in_multi_field {
                    // ES ignores multi-fields of multi-fields with a deprecation warning
                    // since 8.0 it is an error for new indices
                    return err(format!("Failed to parse mapping: Field [{full}] cannot have multi-fields: multi-fields of multi-fields are not supported"));
                }
                let Some(subs) = v.as_object() else {
                    return err(format!("Failed to parse mapping: Expected map for property [fields] on field [{full}]"));
                };
                for (sub_name, sub_def) in subs {
                    let Some(sub_obj) = sub_def.as_object() else {
                        return err(format!("Failed to parse mapping: Expected map for property [fields] on field [{sub_name}]"));
                    };
                    let sub_ty = match sub_obj.get("type") {
                        None | Some(Value::Null) => {
                            return err(format!("Failed to parse mapping: no type specified for property [{sub_name}]"))
                        }
                        Some(Value::String(t)) => t.clone(),
                        Some(other) => java_class_and_text(other).1,
                    };
                    if !KNOWN_TYPES.contains(&sub_ty.as_str()) {
                        return unknown_type(&sub_ty, sub_name);
                    }
                    if sub_ty == "object" || sub_ty == "nested" {
                        return err(format!("Failed to parse mapping: Type [{sub_ty}] cannot be used in multi field"));
                    }
                    f.multi_fields.push(parse_leaf(&format!("{full}.{sub_name}"), &sub_ty, sub_obj, true)?);
                }
            }
            ("copy_to" | "script" | "on_script_error" | "time_series_dimension" | "time_series_metric" | "synthetic_source_keep", _) => {
                return Err(unsupported(k));
            }
            // ---- text
            ("analyzer" | "search_analyzer" | "search_quote_analyzer", LeafKind::Text { .. }) => {
                if v.as_str() != Some("standard") {
                    return Err(unsupported(&format!("{k}={v}")));
                }
                let slot = match k.as_str() {
                    "analyzer" => &mut f.echo.analyzer,
                    "search_analyzer" => &mut f.echo.search_analyzer,
                    _ => &mut f.echo.search_quote_analyzer,
                };
                *slot = Some("standard".to_string());
            }
            ("position_increment_gap", LeafKind::Text { position_increment_gap, .. }) => {
                let g = int_param(v, k)?;
                if g < 0 {
                    return err("[position_increment_gap] must be positive, got [".to_string() + &g.to_string() + "]");
                }
                *position_increment_gap = g as u32;
                f.echo.position_increment_gap = Some(g as u32);
            }
            ("norms", LeafKind::Text { norms, .. }) => *norms = bool_param(v, "norms")?,
            ("index_options", LeafKind::Text { index_options: io, .. }) => {
                *io = index_options(v, full, &["docs", "freqs", "positions", "offsets"])?
            }
            ("fielddata", LeafKind::Text { .. }) => f.echo.fielddata = bool_param(v, k)?,
            ("eager_global_ordinals", LeafKind::Text { .. } | LeafKind::Keyword { .. }) => {
                f.echo.eager_global_ordinals = bool_param(v, k)?
            }
            ("fielddata_frequency_filter", LeafKind::Text { .. }) => {
                return Err(unsupported(k));
            }
            ("similarity", LeafKind::Text { .. } | LeafKind::Keyword { .. }) => {
                if v.as_str() != Some("BM25") {
                    return Err(unsupported(&format!("{k}={v}")));
                }
                f.echo.similarity = Some("BM25".to_string());
            }
            ("index_phrases" | "index_prefixes" | "term_vector", LeafKind::Text { .. }) => return Err(unsupported(k)),
            // ---- keyword
            ("ignore_above", LeafKind::Keyword { ignore_above, .. }) => {
                let n = int_param(v, k)?;
                if n < 0 {
                    return err(format!("[ignore_above] must be positive, got [{n}]"));
                }
                *ignore_above = Some(n.min(i32::MAX as i64) as usize);
            }
            ("null_value", LeafKind::Keyword { null_value, .. }) => {
                *null_value = match v {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                }
            }
            ("norms", LeafKind::Keyword { norms, .. }) => *norms = bool_param(v, "norms")?,
            ("index_options", LeafKind::Keyword { index_options: io, .. }) => {
                *io = index_options(v, full, &["docs", "freqs"])?
            }
            ("split_queries_on_whitespace", LeafKind::Keyword { .. }) => {
                f.echo.split_queries_on_whitespace = bool_param(v, k)?
            }
            ("normalizer", LeafKind::Keyword { .. }) => return Err(unsupported(k)),
            // ---- numbers
            ("coerce", LeafKind::Number { coerce, .. }) => {
                *coerce = bool_param(v, "coerce")?;
                f.echo.explicit_coerce = true;
            }
            ("ignore_malformed", LeafKind::Number { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, "ignore_malformed")?;
                f.echo.explicit_ignore_malformed = true;
            }
            ("ignore_malformed", LeafKind::Date { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, "ignore_malformed")?
            }
            ("null_value", LeafKind::Number { ty, null_value, .. }) => {
                *null_value = match v {
                    Value::Null => None,
                    other => Some(number_null_value(other, *ty, full)?),
                }
            }
            // ---- date
            ("format", LeafKind::Date { .. }) => {
                if v.as_str() != Some(DEFAULT_DATE_FORMAT) {
                    return Err(unsupported(&format!("{k}={v}")));
                }
                f.echo.format = Some(DEFAULT_DATE_FORMAT.to_string());
            }
            ("null_value", LeafKind::Date { null_value, .. }) => {
                let text = match v {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                };
                *null_value = match &text {
                    None => None,
                    Some(t) => Some(crate::date::parse_to_millis(t, false).map_err(|e| {
                        MappingError::parse(format!("Failed to parse mapping: Error parsing [null_value] on field [{full}]: {}", e.0))
                    })?),
                };
                f.echo.null_value_text = text;
            }
            ("locale", LeafKind::Date { .. }) => return Err(unsupported(k)),
            // ---- boolean
            ("null_value", LeafKind::Boolean { null_value }) => {
                *null_value = match v {
                    Value::Null => None,
                    other => Some(bool_param(other, "null_value")?),
                }
            }
            ("ignore_malformed", LeafKind::Boolean { .. }) => return Err(unsupported(k)),
            _ => return Err(unknown(k)),
        }
    }
    if matches!(f.kind, LeafKind::Text { .. }) && !f.index && f.echo.fielddata {
        // TextFieldMapper's constructor check
        return err(format!("Failed to parse mapping: Cannot enable fielddata on a [text] field that is not indexed: [{full}]"));
    }
    f.multi_fields.sort_by(|a, b| {
        // Java String.compareTo: UTF-16 code unit order
        a.full_path.encode_utf16().cmp(b.full_path.encode_utf16())
    });
    Ok(f)
}

/// Class.getSimpleName() and toString() of a parsed JSON value as Java
/// shows them in error messages.
fn java_class_and_text(v: &Value) -> (&'static str, String) {
    fn text(v: &Value) -> String {
        match v {
            Value::Null => "null".into(),
            Value::String(s) => s.clone(),
            Value::Array(a) => format!("[{}]", a.iter().map(text).collect::<Vec<_>>().join(", ")),
            Value::Object(o) => {
                format!("{{{}}}", o.iter().map(|(k, v)| format!("{k}={}", text(v))).collect::<Vec<_>>().join(", "))
            }
            other => other.to_string(),
        }
    }
    let class = match v {
        Value::Null => "null",
        Value::Bool(_) => "Boolean",
        Value::Number(n) if n.is_f64() => "Double",
        Value::Number(n) if n.as_i64().is_some_and(|i| i32::try_from(i).is_ok()) => "Integer",
        Value::Number(n) if n.as_i64().is_some() => "Long",
        Value::Number(_) => "BigInteger",
        Value::String(_) => "String",
        Value::Array(_) => "ArrayList",
        Value::Object(_) => "LinkedHashMap",
    };
    (class, text(v))
}

/// TypeParsers.parseMeta: at most 5 entries, keys up to 20 and values up to
/// 50 code points, string values only; kept sorted by key (a TreeMap).
fn parse_meta(field: &str, v: &Value) -> Result<Option<serde_json::Map<String, Value>>, MappingError> {
    let Value::Object(meta) = v else {
        let (class, text) = java_class_and_text(v);
        return err(format!("Failed to parse mapping: [meta] must be an object, got {class}[{text}] for field [{field}]"));
    };
    if meta.is_empty() {
        return Ok(None);
    }
    if meta.len() > 5 {
        return err(format!("Failed to parse mapping: [meta] can't have more than 5 entries, but got {} on field [{field}]", meta.len()));
    }
    for key in meta.keys() {
        if key.chars().count() > 20 {
            return err(format!("Failed to parse mapping: [meta] keys can't be longer than 20 chars, but got [{key}] for field [{field}]"));
        }
    }
    for value in meta.values() {
        match value {
            Value::String(s) if s.chars().count() > 50 => {
                return err(format!("Failed to parse mapping: [meta] values can't be longer than 50 chars, but got [{s}] for field [{field}]"))
            }
            Value::String(_) => {}
            Value::Null => return err(format!("Failed to parse mapping: [meta] values can't be null (field [{field}])")),
            other => {
                let (class, text) = java_class_and_text(other);
                return err(format!("Failed to parse mapping: [meta] values can only be strings, but got {class}[{text}] for field [{field}]"));
            }
        }
    }
    let mut sorted: Vec<(&String, &Value)> = meta.iter().collect();
    sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Ok(Some(sorted.into_iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
}

fn number_null_value(v: &Value, ty: NumberType, full: &str) -> Result<i64, MappingError> {
    let text = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let n = crate::document::parse_integer_text(&text, true, ty)
        .map_err(|e| MappingError::parse(format!("Failed to parse mapping: Error parsing [null_value] on field [{full}]: {e}")))?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_types_defaults_and_multi_fields() {
        let m = Mapping::parse(&json!({"_doc": {"properties": {
            "title": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 256}, "len": {"type": "integer"}}},
            "a.b": {"type": "long", "doc_values": false},
            "a": {"properties": {"c": {"type": "date"}}},
            "flag": {"type": "boolean", "null_value": "true"}
        }}}))
        .unwrap();
        let t = m.lookup("title").unwrap();
        assert!(!t.doc_values);
        let subs: Vec<&str> = t.multi_fields.iter().map(|s| s.full_path.as_str()).collect();
        assert_eq!(subs, vec!["title.len", "title.raw"]);
        assert!(matches!(m.lookup("title.raw").unwrap().kind, LeafKind::Keyword { ignore_above: Some(256), .. }));
        assert!(!m.lookup("a.b").unwrap().doc_values);
        assert!(m.lookup("a.c").is_some());
        assert!(matches!(m.lookup("flag").unwrap().kind, LeafKind::Boolean { null_value: Some(true) }));
    }

    #[test]
    fn rejects_unknown_and_unsupported() {
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "foo": 1}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: unknown parameter [foo] on mapper [k] of type [keyword]");
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "nope"}}})).unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse mapping: The mapper type [nope] declared on field [k] does not exist. It might have been created within a future version or requires a plugin to be installed. Check the documentation."
        );
        let e = Mapping::parse(&json!({"properties": {"o": {"properties": {"x.y": {"type": 5}}}}})).unwrap_err();
        assert!(e.reason.contains("The mapper type [5] declared on field [x.y] does not exist"), "{}", e.reason);
        let e = Mapping::parse(&json!({"properties": {".": {"type": "keyword"}}})).unwrap_err();
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: field name cannot contain only dots", "illegal_argument_exception"));
        let e = Mapping::parse(&json!({"properties": {"a..b": {"type": "keyword"}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: field name cannot be an empty string");
        let e = Mapping::parse(&json!({"properties": {"d": {"dynamic": false}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: No type specified for field [d]");
        // a trailing dot is dropped by Java's split; an empty array is an empty map
        let m = Mapping::parse(&json!({"properties": {"a.": {"type": "keyword"}, "e": []}})).unwrap();
        assert!(m.lookup("a").is_some() && m.lookup("e").is_none());
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "double"}}})).is_err());
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "normalizer": "lowercase"}}})).is_err());
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "text", "analyzer": "english"}}})).is_err());
    }
}
