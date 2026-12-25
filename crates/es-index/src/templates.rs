// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/metadata/Template.java
//     (fields, equals, mappingsEquals, reduceMapping, toXContent, PARSER)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ComponentTemplate.java
//     (fields, contentEquals, toXContent, PARSER)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ComponentTemplateMetadata.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/ProjectMetadata.java
//     (Builder.put(String, ComponentTemplate), Builder.removeComponentTemplate)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexTemplateService.java
//     (addComponentTemplate, validateTemplate, validate, innerRemoveComponentTemplate,
//      validateCanBeRemoved)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (getAsInt)
//
// Component templates: the default project's "component_template" custom,
// {"component_template": {name: ComponentTemplate}}, kept in the persisted
// global metadata document. The map is a java.util.HashMap that every
// change copies (`new HashMap<>(old)`) before putting or removing one
// entry, and its iteration order is what the gateway document and the GET
// API print; the order model tracks that history.
//
// A template read from disk that holds what this node does not model
// (data stream options) is kept as stored and
// written back unchanged; the APIs refuse to render or compare it
// (feature_not_supported) rather than drop those parts.

use std::collections::BTreeMap;

use core_codec_lucene::java_hash::{hash_map_order, JavaHashSet};
use es_codec::cluster_state::{uncompress, DEFLATE_HEADER};
use es_codec::index_metadata::{compress, AliasMetadata, SettingValue};
use es_codec::settings_tree::{flatten, structured, SettingsNode};
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;
use es_data::mapping::Mapping;
use serde_json::Value;

use crate::aliases::validate_alias_standalone;
use crate::engine::BoxErr;
use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::shard::now_millis;
use crate::index_templates::{check_global_users_hidden, component_users};
use crate::data_stream_options::OptionsTemplate;
use crate::lifecycle_template::{LifecycleTemplate, Resettable};
use crate::indices::{mapping_exception, FilterValidator, IndicesService, INVALID_FILENAME_CHARS};
use crate::settings::{
    parse_int_setting, validate_create_settings, SettingRaw, INDEX_NUMBER_OF_REPLICAS, INDEX_NUMBER_OF_SHARDS, MAX_NUMBER_OF_SHARDS,
};
use crate::uuids::random_base64_uuid;

/// ComponentTemplateMetadata.TYPE, also the name of its single field
pub const COMPONENT_TEMPLATE_CUSTOM: &str = "component_template";
/// ComposableIndexTemplateMetadata.TYPE
pub const INDEX_TEMPLATE_CUSTOM: &str = "index_template";

/// Template settings: flat keys, sorted; a null value is kept (it unsets
/// the setting when templates are composed).
pub type TemplateSettings = BTreeMap<String, Option<SettingValue>>;

/// Template: the settings, mappings, aliases and data stream lifecycle a
/// template applies.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Template {
    pub settings: Option<TemplateSettings>,
    /// the mapping source (CompressedXContent, uncompressed JSON)
    pub mappings: Option<Vec<u8>>,
    /// CompressedXContent's compressed bytes when known: as stored, or as
    /// the constructor Elasticsearch builds them with made them (the
    /// one-shot or the streamed form); compress() otherwise
    pub mappings_compressed: Option<Vec<u8>>,
    /// HashMap<String, AliasMetadata>, in iteration order
    pub aliases: Option<Vec<(String, AliasMetadata)>>,
    pub lifecycle: Option<LifecycleTemplate>,
    /// ResettableValue<DataStreamOptions.Template>
    pub data_stream_options: Resettable<OptionsTemplate>,
}

impl Template {
    /// Template.equals
    pub fn content_equals(&self, other: &Template) -> bool {
        self.settings == other.settings
            && mappings_equals(self.mappings.as_deref(), other.mappings.as_deref())
            && match (&self.aliases, &other.aliases) {
                (None, None) => true,
                (Some(a), Some(b)) => a.len() == b.len() && a.iter().all(|x| b.contains(x)),
                _ => false,
            }
            && self.lifecycle == other.lifecycle
            && self.data_stream_options == other.data_stream_options
    }

    /// The mappings as Template.toXContent prints them outside the
    /// gateway: none when the source is an empty map, else reduced (a
    /// single `_doc` level dropped, so `{"_doc":{}}` prints as `{}`).
    pub fn reduced_mappings(&self) -> Option<Value> {
        let m: Value = serde_json::from_slice(self.mappings.as_deref()?).ok()?;
        match m {
            Value::Object(o) if o.is_empty() => None,
            other => Some(reduce_mapping(other)),
        }
    }

    /// Template.toXContent with the gateway's parameters (binary): settings
    /// nested, mappings compressed, aliases with compressed filters.
    pub(crate) fn write_gateway(&self, g: &mut SmileGenerator) {
        g.start_object();
        if let Some(s) = &self.settings {
            g.field_name("settings").start_object();
            for (k, n) in structured(s.iter().map(|(k, v)| (k, v.as_ref()))) {
                g.field_name(&k);
                write_settings_node(g, &n);
            }
            g.end_object();
        }
        if let Some(m) = &self.mappings {
            let bytes = self.mappings_compressed.clone().unwrap_or_else(|| compress(m));
            g.field_name("mappings").binary(&bytes);
        }
        if let Some(aliases) = &self.aliases {
            g.field_name("aliases").start_object();
            for (name, a) in aliases {
                a.to_xcontent(name, g);
            }
            g.end_object();
        }
        if let Some(l) = &self.lifecycle {
            g.field_name("lifecycle").json(&l.to_json(true, false));
        }
        if let Some(o) = OptionsTemplate::member_json(&self.data_stream_options, true) {
            g.field_name("data_stream_options").json(&o);
        }
        g.end_object();
    }

    /// Template.PARSER over a stored template.
    pub(crate) fn from_gateway(v: &SmileValue) -> Result<Template, Unmodelled> {
        let SmileValue::Object(fields) = v else { return Err(Unmodelled("template".into())) };
        let mut t = Template::default();
        for (k, x) in fields {
            match k.as_str() {
                "settings" => t.settings = Some(flatten(&x.to_json()).ok_or_else(|| Unmodelled("settings".into()))?),
                "mappings" => {
                    t.mappings = Some(match x {
                        SmileValue::Binary(b) if b.starts_with(DEFLATE_HEADER) => {
                            t.mappings_compressed = Some(b.clone());
                            uncompress(b).map_err(|_| Unmodelled("mappings".into()))?
                        }
                        SmileValue::Binary(b) => b.clone(),
                        SmileValue::Object(_) => serde_json::to_vec(&x.to_json()).expect("json"),
                        _ => return Err(Unmodelled("mappings".into())),
                    })
                }
                "aliases" => {
                    let SmileValue::Object(entries) = x else { return Err(Unmodelled("aliases".into())) };
                    let parsed = entries
                        .iter()
                        .map(|(name, a)| AliasMetadata::from_value(name, &a.to_json()).map(|m| (name.clone(), m)))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| Unmodelled("aliases".into()))?;
                    // new HashMap<>() filled in document order
                    let names: Vec<&str> = parsed.iter().map(|(n, _)| n.as_str()).collect();
                    let order = hash_map_order(&names);
                    t.aliases = Some(order.into_iter().map(|i| parsed[i].clone()).collect());
                }
                "lifecycle" => {
                    t.lifecycle = Some(LifecycleTemplate::from_json(&x.to_json()).ok_or_else(|| Unmodelled("lifecycle".into()))?)
                }
                "data_stream_options" => {
                    t.data_stream_options =
                        OptionsTemplate::member_from_json(&x.to_json()).ok_or_else(|| Unmodelled("data_stream_options".into()))?
                }
                other => return Err(Unmodelled(other.to_string())),
            }
        }
        Ok(t)
    }
}

/// A part of a stored template this node does not model.
#[derive(Debug, Clone, PartialEq)]
pub struct Unmodelled(pub String);

impl Unmodelled {
    pub fn into_exception(self, name: &str) -> EsException {
        EsException::not_supported(format!("component template [{name}] holds [{}], which is not supported yet", self.0))
    }

    pub fn into_index_template_exception(self, name: &str) -> EsException {
        EsException::not_supported(format!("index template [{name}] holds [{}], which is not supported yet", self.0))
    }

    pub fn into_legacy_template_exception(self, name: &str) -> EsException {
        EsException::not_supported(format!("legacy index template [{name}] holds [{}], which is not supported yet", self.0))
    }
}

/// Template.reduceMapping
pub fn reduce_mapping(m: Value) -> Value {
    match m {
        Value::Object(mut o) if o.len() == 1 && o.contains_key("_doc") => o.remove("_doc").expect("checked"),
        other => other,
    }
}

/// Template.mappingsEquals: equal sources, or equal reduced maps.
fn mappings_equals(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) if a == b => true,
        (Some(a), Some(b)) => match (serde_json::from_slice::<Value>(a), serde_json::from_slice::<Value>(b)) {
            (Ok(x), Ok(y)) => reduce_mapping(x) == reduce_mapping(y),
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn write_settings_node(g: &mut SmileGenerator, n: &SettingsNode) {
    match n {
        SettingsNode::Value(None) => {
            g.null();
        }
        SettingsNode::Value(Some(SettingValue::Str(s))) => {
            g.string(s);
        }
        SettingsNode::Value(Some(SettingValue::List(l))) => {
            g.start_array();
            for s in l {
                g.string(s);
            }
            g.end_array();
        }
        SettingsNode::Map(m) => {
            g.start_object();
            for (k, v) in m {
                g.field_name(k);
                write_settings_node(g, v);
            }
            g.end_object();
        }
        SettingsNode::Array(items) => {
            g.start_array();
            for v in items {
                write_settings_node(g, v);
            }
            g.end_array();
        }
    }
}

/// ComponentTemplate
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ComponentTemplate {
    pub template: Template,
    pub version: Option<i64>,
    /// `_meta`, read with XContentParser.map(): HashMaps at every level,
    /// members in their iteration order
    pub meta: Option<Value>,
    pub deprecated: Option<bool>,
    pub created_date_millis: Option<i64>,
    pub modified_date_millis: Option<i64>,
}

impl ComponentTemplate {
    /// ComponentTemplate.contentEquals: everything but the dates.
    pub fn content_equals(&self, other: &ComponentTemplate) -> bool {
        self.template.content_equals(&other.template)
            && self.version == other.version
            && self.meta == other.meta
            && self.deprecated == other.deprecated
    }

    /// ComponentTemplate.toXContent with the gateway's parameters.
    pub fn to_gateway(&self) -> SmileValue {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_name("template");
        self.template.write_gateway(&mut g);
        if let Some(v) = self.version {
            g.field_long("version", v);
        }
        if let Some(m) = &self.meta {
            g.field_name("_meta").json(m);
        }
        if let Some(d) = self.deprecated {
            g.field_bool("deprecated", d);
        }
        if let Some(c) = self.created_date_millis {
            g.field_long("created_date_millis", c);
        }
        if let Some(m) = self.modified_date_millis {
            g.field_long("modified_date_millis", m);
        }
        g.end_object();
        smile::decode_tree(&g.finish()).expect("generated smile decodes")
    }

    /// ComponentTemplate.PARSER over a stored template.
    pub fn from_gateway(v: &SmileValue) -> Result<ComponentTemplate, Unmodelled> {
        let SmileValue::Object(fields) = v else { return Err(Unmodelled("component_template".into())) };
        let mut t = ComponentTemplate::default();
        for (k, x) in fields {
            match k.as_str() {
                "template" => t.template = Template::from_gateway(x)?,
                "version" => t.version = x.as_i64(),
                "_meta" => t.meta = Some(java_hash_ordered(&x.to_json())),
                "deprecated" => t.deprecated = Some(matches!(x, SmileValue::Bool(true))),
                "created_date_millis" => t.created_date_millis = x.as_i64(),
                "modified_date_millis" => t.modified_date_millis = x.as_i64(),
                other => return Err(Unmodelled(other.to_string())),
            }
        }
        Ok(t)
    }
}

/// A JSON tree as XContentParser.map() reads it: each object a
/// `new HashMap<>()` filled in document order.
pub fn java_hash_ordered(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let keys: Vec<&str> = m.keys().map(String::as_str).collect();
            let entries: Vec<(&String, &Value)> = m.iter().collect();
            Value::Object(hash_map_order(&keys).into_iter().map(|i| (entries[i].0.clone(), java_hash_ordered(entries[i].1))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(java_hash_ordered).collect()),
        other => other.clone(),
    }
}

// ------------------------------------------------------------- validation

/// Settings.getAsInt: Integer.parseInt of the text, failing as a
/// SettingsException (a 500) that wraps the NumberFormatException.
fn get_as_int(settings: &TemplateSettings, key: &str, default: i64) -> Result<i64, EsException> {
    let text = match settings.get(key) {
        None | Some(None) => return Ok(default),
        Some(Some(SettingValue::Str(s))) => s.clone(),
        Some(Some(SettingValue::List(l))) => format!("[{}]", l.join(", ")),
    };
    java_parse_int(&text).ok_or_else(|| {
        EsException { status: 500, ..EsException::new("settings_exception", format!("Failed to parse int setting [{key}] with value [{text}]"), 500) }
            .with_cause(EsException::java("number_format_exception", format!("For input string: \"{text}\"")))
    })
}

/// Integer.parseInt (radix 10)
fn java_parse_int(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = s.parse().ok()?;
    (i32::MIN as i64..=i32::MAX as i64).contains(&v).then_some(v)
}

/// Settings.get of a stored value (a list reads as List.toString).
pub fn setting_value_text(v: &SettingValue) -> String {
    match v {
        SettingValue::Str(s) => s.clone(),
        SettingValue::List(l) => format!("[{}]", l.join(", ")),
    }
}

/// MetadataIndexTemplateService.validateTemplate: the settings make a
/// throwaway index (shard and replica counts read with getAsInt, then
/// checked by IndexMetadata.Builder.build, then the index's settings
/// read), into which the mappings are merged.
pub fn validate_template(
    settings: Option<&TemplateSettings>,
    mappings: Option<&[u8]>,
) -> Result<crate::settings::CreateIndexSettings, EsException> {
    let empty = TemplateSettings::new();
    let settings = settings.unwrap_or(&empty);
    let shards = get_as_int(settings, INDEX_NUMBER_OF_SHARDS, 1)?;
    let replicas = get_as_int(settings, INDEX_NUMBER_OF_REPLICAS, 0)?;
    parse_int_setting(&shards.to_string(), 1, MAX_NUMBER_OF_SHARDS, INDEX_NUMBER_OF_SHARDS)?;
    parse_int_setting(&replicas.to_string(), 0, i32::MAX as i64, INDEX_NUMBER_OF_REPLICAS)?;
    // IndexMetadata.Builder.build: IndexMode.fromString of the lowercased
    // mode
    if let Some(Some(v)) = settings.get(crate::settings::INDEX_MODE) {
        crate::settings::index_mode_from_string(&setting_value_text(v).to_lowercase())?;
    }
    // a null value reads as the setting's default
    let mut dummy: BTreeMap<String, SettingRaw> = settings
        .iter()
        .filter_map(|(k, v)| {
            v.as_ref().map(|v| {
                let raw = match v {
                    SettingValue::Str(s) => SettingRaw::Str(s.clone()),
                    SettingValue::List(l) => SettingRaw::List(l.clone()),
                };
                (k.clone(), raw)
            })
        })
        .collect();
    for k in settings.keys().filter(|k| settings[*k].is_none()) {
        if !crate::settings::is_supported_index_setting(k) {
            return Err(EsException::not_supported(format!("index setting [{k}] is not supported yet")));
        }
    }
    dummy.insert(INDEX_NUMBER_OF_SHARDS.into(), SettingRaw::Str(shards.to_string()));
    dummy.insert(INDEX_NUMBER_OF_REPLICAS.into(), SettingRaw::Str(replicas.to_string()));
    let dummy_settings = validate_create_settings(&dummy)?;
    // withTempIndexService: the throwaway index (named by a random UUID)
    // builds its analyzers
    let temp_name = random_base64_uuid();
    let analysis = dummy_settings.analyzers(&temp_name)?;
    if let Some(m) = mappings {
        // MapperService.merge(_doc, mappings, INDEX_TEMPLATE) into an empty
        // index: the source read in its own order
        let v: Value = serde_json::from_slice(m).map_err(|e| EsException::internal(format!("stored mapping is not JSON: {e}")))?;
        let mapping = Mapping::parse_with(&v, &analysis).map_err(mapping_exception)?;
        // MappingParser.parse with MergeReason.INDEX_TEMPLATE: a `_source`
        // that sets `mode` is a critical deprecation
        let root = match v.as_object() {
            Some(o) if o.len() == 1 && o.contains_key("_doc") => &o["_doc"],
            _ => &v,
        };
        if root.get("_source").and_then(Value::as_object).is_some_and(|s| s.contains_key("mode")) {
            es_data::header_warning::add_warning(
                "Configuring source mode in mappings is deprecated and will be removed in future versions. \
                 Use [index.mapping.source.mode] index setting instead.",
            );
        }
        // DocumentMapper.validate, in the index mode of the settings
        let mode = crate::indices::ModeContext::of(&dummy_settings);
        crate::indices::check_new_mapping(&mode, dummy_settings.source.mode, &mapping)?;
        crate::indices::check_partitioned_mapping(&temp_name, dummy_settings.routing_partition_size(), &mapping)?;
        crate::index_sort::validate_sort_mapping(&dummy_settings.index_sort, &mapping)?;
    }
    Ok(dummy_settings)
}

/// MetadataIndexTemplateService.validate(name, template, indexPatterns,
/// null): the name and pattern rules, collected into an
/// InvalidIndexTemplateException; then each alias, standalone.
pub fn validate(name: &str, template: &Template, index_patterns: &[String]) -> Result<(), EsException> {
    validate_with_provided(name, template, index_patterns, None)
}

/// MetadataIndexTemplateService.validate with the settings the index
/// setting providers gave (systemProvided): a private setting whose value
/// is theirs is allowed (MetadataCreateIndexService.isSystemProvided).
pub fn validate_with_provided(
    name: &str,
    template: &Template,
    index_patterns: &[String],
    system_provided: Option<&TemplateSettings>,
) -> Result<(), EsException> {
    let mut errors = Vec::new();
    if name.contains(' ') {
        errors.push("name must not contain a space".to_string());
    }
    if name.contains(',') {
        errors.push("name must not contain a ','".into());
    }
    if name.contains('#') {
        errors.push("name must not contain a '#'".into());
    }
    if name.contains('*') {
        errors.push("name must not contain a '*'".into());
    }
    if name.starts_with('_') {
        errors.push("name must not start with '_'".into());
    }
    if name.to_lowercase() != name {
        errors.push("name must be lower cased".into());
    }
    for p in index_patterns {
        if p.contains(' ') {
            errors.push(format!("index_patterns [{p}] must not contain a space"));
        }
        if p.contains(',') {
            errors.push(format!("index_pattern [{p}] must not contain a ','"));
        }
        if p.contains('#') {
            errors.push(format!("index_pattern [{p}] must not contain a '#'"));
        }
        if p.contains(':') {
            errors.push(format!("index_pattern [{p}] must not contain a ':'"));
        }
        if p.starts_with('_') {
            errors.push(format!("index_pattern [{p}] must not start with '_'"));
        }
        if !valid_file_name_excluding_astrix(p) {
            errors.push(format!("index_pattern [{p}] must not contain the following characters {INVALID_FILENAME_CHARS}"));
        }
    }
    let empty = TemplateSettings::new();
    let settings = template.settings.as_ref().unwrap_or(&empty);
    // indexScopedSettings.validate(settings, true): its failure and the
    // failures it suppressed
    errors.extend(settings_validation_errors(settings)?);
    // getIndexSettingsValidationErrors(settings, systemProvided, true)
    let provided_value = |k: &String| match (settings.get(k), system_provided.and_then(|p| p.get(k))) {
        (Some(Some(v)), Some(Some(p))) => setting_value_text(v) == setting_value_text(p),
        _ => false,
    };
    errors.extend(crate::settings::private_setting_errors(settings.keys().filter(|k| !provided_value(k))));
    if index_patterns.iter().any(|p| p == "*") && settings.contains_key(INDEX_HIDDEN) {
        errors.push(format!("global templates may not specify the setting {INDEX_HIDDEN}"));
    }
    if !errors.is_empty() {
        let mut reason = String::from("Validation Failed: ");
        for (i, e) in errors.iter().enumerate() {
            reason.push_str(&format!("{}: {e};", i + 1));
        }
        return Err(invalid_index_template(name, &reason));
    }
    for (alias, meta) in template.aliases.iter().flatten() {
        validate_alias_standalone(alias, meta.index_routing.as_deref())?;
        if index_patterns.iter().any(|p| p == alias) {
            return Err(EsException::illegal_argument(format!(
                "alias [{alias}] cannot be the same as any pattern in [{}]",
                index_patterns.join(", ")
            )));
        }
    }
    Ok(())
}

/// IndexMetadata.SETTING_INDEX_HIDDEN
pub use crate::settings::INDEX_HIDDEN;

/// InvalidIndexTemplateException
pub fn invalid_index_template(name: &str, cause: &str) -> EsException {
    EsException::new("invalid_index_template_exception", format!("index_template [{name}] invalid, cause [{cause}]"), 400)
}

/// IndexScopedSettings.validate(settings, true) as MetadataIndexTemplateService
/// .validate collects it: the message of its failure and those of the
/// failures it suppressed. A null value reads as the setting's default. A
/// setting outside the supported set fails as feature_not_supported
/// (DIVERGENCES D-0004).
fn settings_validation_errors(settings: &TemplateSettings) -> Result<Vec<String>, EsException> {
    match validate_template_settings(settings) {
        Ok(()) => Ok(Vec::new()),
        Err(e) if e.error_type == "feature_not_supported" => Err(e),
        Err(e) => Ok(std::iter::once(e.reason).chain(e.suppressed.into_iter().map(|s| s.reason)).collect()),
    }
}

/// IndexScopedSettings.validate(settings, true) as a failure: the first
/// problem, the others suppressed by it (TransportPutIndexTemplateAction
/// runs it before the template service). A null value reads as the
/// setting's default; a setting outside the supported set fails as
/// feature_not_supported (DIVERGENCES D-0004).
pub(crate) fn validate_template_settings(settings: &TemplateSettings) -> Result<(), EsException> {
    let mut given = BTreeMap::new();
    for (k, v) in settings {
        if !crate::settings::is_supported_index_setting(k) {
            return Err(EsException::not_supported(format!("index setting [{k}] is not supported yet")));
        }
        if let Some(v) = v {
            let raw = match v {
                SettingValue::Str(s) => SettingRaw::Str(s.clone()),
                SettingValue::List(l) => SettingRaw::List(l.clone()),
            };
            given.insert(k.clone(), raw);
        }
    }
    validate_create_settings(&given).map(|_| ())
}

/// Strings.validFileNameExcludingAstrix
fn valid_file_name_excluding_astrix(name: &str) -> bool {
    !name.chars().any(|c| matches!(c, '\\' | '/' | '?' | '"' | '<' | '>' | '|' | ' ' | ','))
}

// ---------------------------------------------------------------- storage

impl GatewayState {
    /// The default project's component templates, in the map's iteration
    /// order, as stored.
    pub fn component_templates(&self) -> Vec<(String, SmileValue)> {
        self.template_entries(COMPONENT_TEMPLATE_CUSTOM)
    }

    /// The composable index templates' names and the component templates
    /// each is composed of, in the map's order.
    pub fn index_template_compositions(&self) -> Vec<(String, Vec<String>)> {
        self.template_entries(INDEX_TEMPLATE_CUSTOM)
            .into_iter()
            .map(|(name, t)| {
                let composed = match t.get("composed_of") {
                    Some(SmileValue::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                    _ => Vec::new(),
                };
                (name, composed)
            })
            .collect()
    }

    /// ProjectMetadata.Builder.put(name, componentTemplate): a copy of the
    /// map with the entry put.
    pub fn put_component_template(&mut self, name: &str, template: SmileValue) -> Result<(), EsException> {
        self.put_template_entry(COMPONENT_TEMPLATE_CUSTOM, name, template)
    }

    /// ProjectMetadata.Builder.removeComponentTemplate for each name, in
    /// the given order.
    pub fn remove_component_templates(&mut self, names: &[String]) -> Result<(), EsException> {
        self.remove_template_entries(COMPONENT_TEMPLATE_CUSTOM, names)
    }

    /// The entries of a template map custom (component_template or
    /// index_template), in the map's iteration order, as stored.
    pub(crate) fn template_entries(&self, custom: &str) -> Vec<(String, SmileValue)> {
        let Some(SmileValue::Object(entries)) = self.project().and_then(|p| p.get(custom)).and_then(|c| c.get(custom)) else {
            return Vec::new();
        };
        entries.clone()
    }

    fn template_order(&self, custom: &str) -> &JavaHashSet {
        if custom == COMPONENT_TEMPLATE_CUSTOM {
            &self.component_order
        } else {
            &self.index_template_order
        }
    }

    /// ProjectMetadata.Builder.put: `new HashMap<>(existing)`, then put.
    /// ProjectMetadata.Builder.removeCustom of a template map custom:
    /// none left, its order a fresh map's.
    pub(crate) fn remove_template_custom(&mut self, custom: &str) -> Result<(), crate::engine::BoxErr> {
        if let SmileValue::Object(fields) = self.project_mut()? {
            fields.retain(|(k, _)| k != custom);
        }
        if custom == COMPONENT_TEMPLATE_CUSTOM {
            self.component_order = JavaHashSet::new();
        } else {
            self.index_template_order = JavaHashSet::new();
        }
        Ok(())
    }

    pub(crate) fn put_template_entry(&mut self, custom: &str, name: &str, template: SmileValue) -> Result<(), EsException> {
        let mut order = self.template_order(custom).copy_of_map();
        order.insert(name);
        let mut entries = self.template_entries(custom);
        match entries.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => *slot = template,
            None => entries.push((name.to_string(), template)),
        }
        self.store_template_entries(custom, order, entries)
    }

    /// ProjectMetadata.Builder.removeComponentTemplate /
    /// removeIndexTemplate for each name, in the given order: a copy of the
    /// map for each name it holds.
    pub(crate) fn remove_template_entries(&mut self, custom: &str, names: &[String]) -> Result<(), EsException> {
        let mut order = self.template_order(custom).clone();
        let mut entries = self.template_entries(custom);
        for name in names {
            if order.contains(name) {
                order = order.copy_of_map();
                order.remove(name);
                entries.retain(|(k, _)| k != name);
            }
        }
        self.store_template_entries(custom, order, entries)
    }

    pub(crate) fn store_template_entries(&mut self, custom: &str, order: JavaHashSet, entries: Vec<(String, SmileValue)>) -> Result<(), EsException> {
        let mut ordered = Vec::with_capacity(entries.len());
        for k in order.iter() {
            let v = entries.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).expect("ordered names are the entries");
            ordered.push((k.to_string(), v));
        }
        let value = SmileValue::Object(vec![(custom.to_string(), SmileValue::Object(ordered))]);
        self.set_project_custom(custom, value).map_err(|e| EsException::internal(e.to_string()))?;
        if custom == COMPONENT_TEMPLATE_CUSTOM {
            self.component_order = order;
        } else {
            self.index_template_order = order;
        }
        Ok(())
    }
}

/// ComponentTemplateMetadata.fromXContent's (and
/// ComposableIndexTemplateMetadata's) map at load: `new HashMap<>()` filled
/// in document order. The stored entries are put in that order (the order
/// Elasticsearch writes them back in).
pub(crate) fn load_template_order(project: &mut SmileValue, custom: &str) -> JavaHashSet {
    let mut order = JavaHashSet::new();
    let Some(SmileValue::Object(entries)) = project.get_mut(custom).and_then(|c| c.get_mut(custom)) else {
        return order;
    };
    for (k, _) in entries.iter() {
        order.insert(k);
    }
    let mut reordered = Vec::with_capacity(entries.len());
    for k in order.iter() {
        let i = entries.iter().position(|(n, _)| n == k).expect("present");
        reordered.push(entries[i].clone());
    }
    *entries = reordered;
    order
}

/// MetadataIndexTemplateService.validateCanBeRemoved: no composable
/// template may still use a component template being removed.
pub fn validate_can_be_removed(gateway: &GatewayState, names: &[String], glob: &dyn Fn(&str, &str) -> bool) -> Result<(), EsException> {
    let matches = |t: &str| if names.len() > 1 { names.iter().any(|n| n == t) } else { glob(&names[0], t) };
    let matching: Vec<String> = gateway.component_templates().into_iter().map(|(k, _)| k).filter(|k| matches(k)).collect();
    // componentsBeingUsed: a HashSet filled template by template
    let mut used = JavaHashSet::new();
    let mut still_using = Vec::new();
    for (index_template, composed) in gateway.index_template_compositions() {
        let mut intersecting = false;
        for c in &composed {
            if matching.contains(c) {
                used.insert(c);
                intersecting = true;
            }
        }
        if intersecting {
            still_using.push(index_template);
        }
    }
    if !still_using.is_empty() {
        return Err(EsException::illegal_argument(format!(
            "component templates [{}] cannot be removed as they are still in use by index templates [{}]",
            used.iter().collect::<Vec<_>>().join(", "),
            still_using.join(", ")
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------- actions

impl IndicesService {
    /// The stored component templates, in the map's iteration order.
    pub fn component_templates(&self) -> Vec<(String, SmileValue)> {
        self.gateway.lock().unwrap().component_templates()
    }

    /// MetadataIndexTemplateService.addComponentTemplate for a normalized
    /// template (settings prefixed, mappings wrapped in `_doc`), with the
    /// checks TransportPutComponentTemplateAction makes first: a template
    /// that exists fails with `create`, and one of equal content is left
    /// as is (no new cluster state, its dates unchanged).
    pub fn put_component_template(
        &self,
        name: &str,
        create: bool,
        template: ComponentTemplate,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let existing = gateway.component_templates().into_iter().find(|(k, _)| k == name).map(|(_, v)| v);
        if let Some(stored) = &existing {
            if create {
                return Err(EsException::illegal_argument(format!("component template [{name}] already exists")));
            }
            if ComponentTemplate::from_gateway(stored).is_ok_and(|e| template.content_equals(&e)) {
                return Ok(());
            }
        }
        let users = component_users(&gateway, name);
        check_global_users_hidden(name, create, &template, &users)?;
        let now = now_millis() as i64;
        let mut t = template;
        t.created_date_millis = match &existing {
            None => Some(now),
            Some(stored) => stored.get("created_date_millis").and_then(SmileValue::as_i64),
        };
        t.modified_date_millis = Some(now);
        validate_template(t.template.settings.as_ref(), t.template.mappings.as_deref())?;
        // the throwaway index validateTemplate parses the mapping into is
        // named for the template
        if let Some(m) = t.template.mappings.as_deref().and_then(|m| serde_json::from_slice::<Value>(m).ok()) {
            es_data::mapping::dynamic_template::warn_duplicate_dynamic_templates(&m, &format!("template [{name}]"));
        }
        validate(name, &t.template, &[])?;
        self.validate_component_users(&gateway, name, &t, &users, validate_filter, resolve_alias_name)?;
        // the template's lifecycle warns when the global retention overrides
        // it (not known to belong to an internal data stream)
        if let Some(l) = &t.template.lifecycle {
            if let Some(w) = l.retention_warning(self.cluster_settings().global_retention(false).as_ref(), false, false) {
                es_data::header_warning::add_warning(&w);
            }
        }
        gateway.put_component_template(name, t.to_gateway())?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }

    /// MetadataIndexTemplateService.removeComponentTemplate: one name or
    /// pattern (Regex.simpleMatch, given as `simple_match`), or several
    /// exact names that must all exist.
    pub fn delete_component_templates(&self, names: &[String], simple_match: &dyn Fn(&str, &str) -> bool) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        validate_can_be_removed(&gateway, names, simple_match)?;
        let stored: Vec<String> = gateway.component_templates().into_iter().map(|(k, _)| k).collect();
        // templateNames: a HashSet
        let mut template_names = JavaHashSet::new();
        if names.len() > 1 {
            let mut missing: Vec<String> = Vec::new();
            for n in names {
                if stored.contains(n) {
                    template_names.insert(n);
                } else if !missing.contains(n) {
                    missing.push(n.clone());
                }
            }
            if !missing.is_empty() {
                return Err(resource_not_found(&missing.join(",")));
            }
        } else {
            for t in &stored {
                if simple_match(&names[0], t) {
                    template_names.insert(t);
                }
            }
            if template_names.is_empty() {
                // Regex.isMatchAllPattern: nothing to remove is no error
                if names[0] == "*" {
                    return Ok(());
                }
                return Err(resource_not_found(&names[0]));
            }
        }
        let ordered: Vec<String> = template_names.iter().map(str::to_string).collect();
        gateway.remove_component_templates(&ordered)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }
}

/// ResourceNotFoundException
pub fn resource_not_found(reason: &str) -> EsException {
    EsException::new("resource_not_found_exception", reason, 404)
}

fn publish_failed(e: BoxErr) -> EsException {
    EsException::internal(format!("failed to publish the cluster state: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_round_trip_keeps_the_template() {
        let mut settings = TemplateSettings::new();
        settings.insert("index.number_of_shards".into(), Some(SettingValue::Str("1".into())));
        settings.insert("index.refresh_interval".into(), None);
        let t = ComponentTemplate {
            template: Template {
                settings: Some(settings),
                mappings: Some(br#"{"_doc":{"properties":{"a":{"type":"keyword"}}}}"#.to_vec()),
                aliases: Some(vec![("a1".into(), AliasMetadata { filter: Some(br#"{"term":{"x":1}}"#.to_vec()), ..Default::default() })]),
                mappings_compressed: None,
                lifecycle: None,
                data_stream_options: Resettable::Reset,
            },
            version: Some(3),
            meta: Some(serde_json::json!({"b": 1, "a": {"z": [1, 2]}})),
            deprecated: Some(false),
            created_date_millis: Some(1_797_528_956_296),
            modified_date_millis: Some(1_797_528_956_296),
        };
        let stored = t.to_gateway();
        let SmileValue::Object(fields) = &stored else { panic!() };
        let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["template", "version", "_meta", "deprecated", "created_date_millis", "modified_date_millis"]);
        assert!(matches!(stored.get("template").and_then(|t| t.get("mappings")), Some(SmileValue::Binary(b)) if b.starts_with(DEFLATE_HEADER)));
        let back = ComponentTemplate::from_gateway(&stored).unwrap();
        assert!(back.content_equals(&t));
        assert_eq!(back.template.reduced_mappings(), Some(serde_json::json!({"properties": {"a": {"type": "keyword"}}})));
        let empty = |m: &[u8]| Template { mappings: Some(m.to_vec()), ..Default::default() }.reduced_mappings();
        assert_eq!((empty(b"{}"), empty(br#"{"_doc":{}}"#)), (None, Some(serde_json::json!({}))));
        let mut with_lifecycle = stored.clone();
        if let SmileValue::Object(f) = with_lifecycle.get_mut("template").unwrap() {
            f.push(("lifecycle".into(), SmileValue::Object(vec![("enabled".into(), SmileValue::Bool(true))])));
        }
        assert!(ComponentTemplate::from_gateway(&with_lifecycle).unwrap().template.lifecycle.is_some());
        // the explicit null of the options is stored and read back
        assert_eq!(stored.get("template").and_then(|t| t.get("data_stream_options")), Some(&SmileValue::Null));
        // a failure store with no value is not one the parser reads
        let mut with_options = stored.clone();
        if let SmileValue::Object(f) = with_options.get_mut("template").unwrap() {
            f.retain(|(k, _)| k != "data_stream_options");
            f.push(("data_stream_options".into(), SmileValue::Object(vec![("failure_store".into(), SmileValue::Object(vec![]))])));
        }
        assert_eq!(ComponentTemplate::from_gateway(&with_options), Err(Unmodelled("data_stream_options".into())));
    }

    #[test]
    fn settings_are_checked_like_a_throwaway_index() {
        let s = |pairs: &[(&str, Option<&str>)]| -> TemplateSettings {
            pairs.iter().map(|(k, v)| (k.to_string(), v.map(|v| SettingValue::Str(v.into())))).collect()
        };
        let e = validate_template(Some(&s(&[("index.number_of_shards", Some("x"))])), None).unwrap_err();
        assert_eq!((e.status, e.error_type.as_str()), (500, "settings_exception"));
        assert_eq!(e.reason, "Failed to parse int setting [index.number_of_shards] with value [x]");
        let e = validate_template(Some(&s(&[("index.number_of_replicas", Some("-1")), ("index.number_of_shards", Some("0"))])), None)
            .unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [0] for setting [index.number_of_shards] must be >= 1");
        assert!(validate_template(Some(&s(&[("index.number_of_shards", None), ("index.refresh_interval", None)])), None).is_ok());
        let e = validate_template(Some(&s(&[("index.foo", None)])), None).unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
        assert_eq!(java_parse_int("+7"), Some(7));
        assert_eq!(java_parse_int("2147483648"), None);
        assert_eq!(java_parse_int("1.0"), None);
    }

    #[test]
    fn name_rules_collect_every_failure() {
        let e = validate("ZZ bad", &Template::default(), &[]).unwrap_err();
        assert_eq!(
            e.reason,
            "index_template [ZZ bad] invalid, cause [Validation Failed: 1: name must not contain a space;2: name must be lower cased;]"
        );
    }
}
