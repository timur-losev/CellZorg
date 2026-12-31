// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/CompletionFieldMapper.java (Builder,
//     Defaults, getParameters, buildAnalyzer, build)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (Parameter.analyzerParam,
//     boolParam, intParam, Builder.parse, toXContent)
//   server/src/main/java/org/elasticsearch/search/suggest/completion/context/: ContextMappings
//     (load, toXContent, toString), ContextMapping (Type, toXContent, equals, hashCode, toString),
//     CategoryContextMapping (load, toInnerXContent, equals, hashCode), GeoContextMapping (load,
//     toInnerXContent, equals, hashCode, Builder.precision)
//
// The `completion` field mapper's parameters: the index analyzer (`simple`
// unless given; never checked against an analysis mode), the search
// analyzer (the index analyzer unless given), whether separators and
// position increments are kept, the input length limit, and the context
// mappings (category and geo ones). The analyzers, the limit and the
// contexts are what the document parser and the completion suggester
// read.

use serde_json::{Map, Value};

use super::{
    bool_param, builder_param, int_param, java_text, mpe, parse_meta, Echo, FieldMapping, LeafKind, MappingError, Pending,
};
use crate::analysis::Resolved;

/// CompletionFieldMapper.Defaults
pub const DEFAULT_PRESERVE_SEPARATORS: bool = true;
pub const DEFAULT_POSITION_INCREMENTS: bool = true;
pub const DEFAULT_MAX_INPUT_LENGTH: i32 = 50;
/// the builder's default analyzer: IndexAnalyzers.get("simple")
pub const DEFAULT_ANALYZER: &str = "simple";
/// CompletionFieldMapper.COMPLETION_CONTEXTS_LIMIT
pub const COMPLETION_CONTEXTS_LIMIT: usize = 10;
/// Builder.getParameters() order
const PARAMS: [&str; 7] =
    ["analyzer", "search_analyzer", "preserve_separators", "preserve_position_increments", "max_input_length", "contexts", "meta"];

/// The completion mapper's own parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// the index analyzer as given (None: `simple`)
    pub analyzer: Option<String>,
    /// the search analyzer as given (None: the index analyzer)
    pub search_analyzer: Option<String>,
    pub preserve_separators: bool,
    pub preserve_position_increments: bool,
    pub max_input_length: i32,
    /// ContextMappings: the context mappings in the order given (their
    /// index is the type id written before each context)
    pub contexts: Option<Vec<ContextMapping>>,
}

/// ContextMapping.Type and what each type keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextKind {
    /// CategoryContextMapping
    Category,
    /// GeoContextMapping: the geohash level of its contexts
    Geo { precision: i32 },
}

/// GeoContextMapping.DEFAULT_PRECISION
pub const DEFAULT_GEO_PRECISION: i32 = 6;

/// A ContextMapping: its name, type and the field (`path`) whose values
/// a document adds to its contexts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextMapping {
    pub name: String,
    pub kind: ContextKind,
    pub path: Option<String>,
}

impl ContextMapping {
    /// ContextMapping.toXContent: name, type (the enum's name), then the
    /// type's own fields (CategoryContextMapping: the path when set).
    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".into(), self.name.clone().into());
        match self.kind {
            ContextKind::Category => {
                m.insert("type".into(), "CATEGORY".into());
            }
            // GeoContextMapping.toInnerXContent: the precision always
            ContextKind::Geo { precision } => {
                m.insert("type".into(), "GEO".into());
                m.insert("precision".into(), precision.into());
            }
        }
        if let Some(path) = &self.path {
            m.insert("path".into(), path.clone().into());
        }
        Value::Object(m)
    }

    /// ContextMapping.toString: toXContent into a builder that has no
    /// object open fails, so Object.toString prints the class name and
    /// the hash code: CategoryContextMapping.hashCode =
    /// Objects.hash(Objects.hash(type, name), fieldName),
    /// GeoContextMapping.hashCode = Objects.hash(Objects.hash(type, name),
    /// precision, fieldName). The type enum's identity hash is not
    /// reproducible; its name's String.hashCode stands in for it
    /// (DIVERGENCES D-0021).
    fn java_to_string(&self) -> String {
        use core_codec_lucene::java_hash::string_hash_code;
        let hash = |items: &[i32]| items.iter().fold(1i32, |h, &x| h.wrapping_mul(31).wrapping_add(x));
        let path = self.path.as_deref().map_or(0, string_hash_code);
        let (class, h) = match self.kind {
            ContextKind::Category => {
                ("CategoryContextMapping", hash(&[hash(&[string_hash_code("CATEGORY"), string_hash_code(&self.name)]), path]))
            }
            ContextKind::Geo { precision } => {
                ("GeoContextMapping", hash(&[hash(&[string_hash_code("GEO"), string_hash_code(&self.name)]), precision, path]))
            }
        };
        format!("org.elasticsearch.search.suggest.completion.context.{class}@{:x}", h as u32)
    }
}

impl Completion {
    pub fn analyzer_name(&self) -> &str {
        self.analyzer.as_deref().unwrap_or(DEFAULT_ANALYZER)
    }

    pub fn search_analyzer_name(&self) -> &str {
        self.search_analyzer.as_deref().unwrap_or_else(|| self.analyzer_name())
    }

    /// FieldMapper.Builder.toXContent: analyzer, preserve_separators,
    /// preserve_position_increments and max_input_length always
    /// (alwaysSerialize), the search analyzer when it differs from its
    /// default, in getParameters order (meta is written by the caller).
    pub fn write_params(&self, include_defaults: bool, put: &mut impl FnMut(&str, Value)) {
        put("analyzer", self.analyzer_name().into());
        if include_defaults || self.search_analyzer_name() != self.analyzer_name() {
            put("search_analyzer", self.search_analyzer_name().into());
        }
        put("preserve_separators", self.preserve_separators.into());
        put("preserve_position_increments", self.preserve_position_increments.into());
        put("max_input_length", self.max_input_length.into());
        if let Some(contexts) = &self.contexts {
            put("contexts", Value::Array(contexts.iter().map(ContextMapping::to_json).collect()));
        }
    }

    /// The `contexts` parameter's conflict serializer, Objects::toString:
    /// "null", or ContextMappings.toString, each mapping's toString in
    /// brackets.
    pub fn contexts_conflict_text(&self) -> String {
        match &self.contexts {
            None => "null".to_string(),
            Some(list) => format!("[{}]", list.iter().map(ContextMapping::java_to_string).collect::<Vec<_>>().join(",")),
        }
    }
}

/// ContextMappings.load: a list of context mappings (at least one) or one.
fn load_contexts(v: &Value) -> Result<Vec<ContextMapping>, MappingError> {
    match v {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                // (Map<String, Object>) contextConfig
                match item {
                    Value::Object(m) => out.push(load_context(m)?),
                    Value::Null => {
                        return Err(super::failed(
                            "null_pointer_exception",
                            "Cannot invoke \"java.util.Map.get(Object)\" because \"contextConfig\" is null",
                        ))
                    }
                    other => {
                        let class = super::java_class_name(other);
                        return Err(super::failed(
                            "class_cast_exception",
                            format!(
                                "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module \
                                 java.base of loader 'bootstrap')"
                            ),
                        ));
                    }
                }
            }
            if out.is_empty() {
                return Err(super::failed("parse_exception", "expected at least one context mapping"));
            }
            Ok(out)
        }
        Value::Object(m) => Ok(vec![load_context(m)?]),
        _ => Err(super::failed("parse_exception", "expected a list or an entry of context mapping")),
    }
}

/// GeoContextMapping.Builder.precision(double meters): the levels for the
/// distance, one fewer when its cells are smaller than the distance.
fn geo_precision_of_meters(meters: f64) -> i32 {
    let level = crate::geo::geohash_levels_for_precision(meters);
    if crate::geo::geohash_cell_size(level) < meters {
        (level - 1).max(1)
    } else {
        level
    }
}

/// ContextMappings.load of one mapping: the name and type required (their
/// toString), the type's own parameters, then no other one.
fn load_context(config: &Map<String, Value>) -> Result<ContextMapping, MappingError> {
    let mut used = vec!["name", "type"];
    let required = |key: &str| match config.get(key) {
        None | Some(Value::Null) => Err(super::failed("parse_exception", format!("missing [{key}] in context mapping"))),
        Some(v) => Ok(java_text(v)),
    };
    let name = required("name")?;
    let ty = required("type")?;
    // ContextMapping.Type.fromString
    let kind = if ty.eq_ignore_ascii_case("category") {
        ContextKind::Category
    } else if ty.eq_ignore_ascii_case("geo") {
        // GeoContextMapping.load: an Integer is a level; a Long, Double
        // or Float a distance in meters; anything else a distance's text
        let precision = match config.get("precision") {
            None | Some(Value::Null) => DEFAULT_GEO_PRECISION,
            Some(v) => {
                used.push("precision");
                let (class, text) = super::java_class_and_text(v);
                match (class, v) {
                    ("Integer", Value::Number(n)) => n.as_i64().expect("an int") as i32,
                    ("Long" | "Double", Value::Number(n)) => geo_precision_of_meters(n.as_f64().expect("a number")),
                    _ => match crate::geo::parse_distance_meters(&text) {
                        Ok(meters) => geo_precision_of_meters(meters),
                        Err(crate::java_fmt::JavaNumberError::Format(m)) => {
                            return Err(super::failed("number_format_exception", m))
                        }
                        Err(crate::java_fmt::JavaNumberError::Unsupported(m)) => return Err(MappingError::not_supported(m)),
                    },
                }
            }
        };
        ContextKind::Geo { precision }
    } else {
        return Err(super::iae(format!("No context type for [{ty}]")));
    };
    // CategoryContextMapping.load / GeoContextMapping.load: the path's
    // toString when not null
    let path = match config.get("path") {
        None | Some(Value::Null) => None,
        Some(v) => {
            used.push("path");
            Some(java_text(v))
        }
    };
    // MappingParser.checkNoRemainingFields
    let remaining: Vec<(&String, &Value)> = config.iter().filter(|(k, _)| !used.contains(&k.as_str())).collect();
    if !remaining.is_empty() {
        return Err(mpe(format!("Mapping definition for [{name}] has unsupported parameters: {}", super::remaining_fields(&remaining))));
    }
    Ok(ContextMapping { name, kind, path })
}

/// Builder.parse for a completion mapper named `name` (full path `full`).
pub(super) fn parse(
    full: &str,
    name: &str,
    obj: &Map<String, Value>,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let mut copy_to = Vec::new();
    let unsupported = |k: &str| format!("parameter [{k}] on field [{full}] of type [completion] is not supported yet");
    let mut c = Completion {
        analyzer: None,
        search_analyzer: None,
        preserve_separators: DEFAULT_PRESERVE_SEPARATORS,
        preserve_position_increments: DEFAULT_POSITION_INCREMENTS,
        max_input_length: DEFAULT_MAX_INPUT_LENGTH,
        contexts: None,
    };
    let mut meta = None;
    for (k, v) in obj {
        if builder_param(k, v, full, name, in_multi_field, &mut multi_fields, &mut source_keep, &mut copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        // the deprecated name of max_input_length (its use warns)
        if k == "max_input_len" {
            pending.unsupported(unsupported(k));
            continue;
        }
        if !PARAMS.contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [completion]")));
        }
        if v.is_null() {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [completion] must not have a [null] value")));
        }
        match k {
            // Parameter.analyzerParam: IndexAnalyzers.get(o.toString())
            "analyzer" | "search_analyzer" => {
                let analyzer = java_text(v);
                match pending.analysis.get(&analyzer) {
                    Resolved::Missing => {
                        return Err(super::iae(format!("analyzer [{analyzer}] has not been configured in mappings")))
                    }
                    Resolved::NotSupported(e) => pending.unsupported(e.reason()),
                    Resolved::Found(_) => {
                        if k == "analyzer" {
                            c.analyzer = Some(analyzer);
                        } else {
                            c.search_analyzer = Some(analyzer);
                        }
                    }
                }
            }
            "preserve_separators" => c.preserve_separators = bool_param(v, k)?,
            "preserve_position_increments" => c.preserve_position_increments = bool_param(v, k)?,
            "max_input_length" => {
                let n = int_param(v)?;
                if n <= 0 {
                    return Err(super::iae(format!("[max_input_length] must be > 0 but was [{n}]")));
                }
                c.max_input_length = n;
            }
            "contexts" => c.contexts = Some(load_contexts(v)?),
            _ => meta = parse_meta(name, v)?,
        }
    }
    // Builder.checkCompletionContextsLimit (an index created on 8.0 or
    // later)
    if c.contexts.as_ref().is_some_and(|list| list.len() > COMPLETION_CONTEXTS_LIMIT) {
        return Err(super::iae(format!("Limit of completion field contexts [{COMPLETION_CONTEXTS_LIMIT}] has been exceeded")));
    }
    multi_fields.sort_by(|a: &FieldMapping, b: &FieldMapping| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::Completion(Box::new(c)),
        index: true,
        doc_values: false,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields,
        echo: Echo { meta, ..Echo::default() },
        source_keep,
        copy_to,
        seq,
        script: None,
    })
}
