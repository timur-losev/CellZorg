// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/ComposableIndexTemplate.java (fields, equals,
//     componentTemplatesEquals, priorityOrZero, toXContent, DataStreamTemplate,
//     mergeMappings, merge, convertMappingMapToXContent)
//   cluster/metadata/ComposableIndexTemplateMetadata.java
//   cluster/metadata/DataStreamFailureStoreDefinition.java (DATA_STREAM_FAILURE_STORE_MAPPING)
//   cluster/metadata/ProjectMetadata.java (Builder.put(String, ComposableIndexTemplate),
//     Builder.removeIndexTemplate)
//   cluster/metadata/MetadataIndexTemplateService.java (validateV2TemplateRequest,
//     addIndexTemplateV2, v2TemplateOverlaps, validateIndexTemplateV2, validateLifecycle,
//     resolveLifecycle, validateDataStreamOptions, resolveDataStreamOptions,
//     maybeValidateDataStreamsStillReferenced, validateDataStreamsStillReferenced,
//     findConflictingV2Templates, innerRemoveIndexTemplateV2,
//     dataStreamsExclusivelyUsingTemplates, findV1Templates, findV2Template,
//     findV2CandidateTemplates, isGlobalAndHasIndexHiddenSetting, collectMappings,
//     resolveSettings, resolveAliases, validateCompositeTemplate, addComponentTemplate,
//     isDataStreamIndex, DEFAULT_TIMESTAMP_MAPPING_WITHOUT_ROUTING/_WITH_ROUTING)
//   cluster/metadata/MetadataCreateIndexService.java (resolveAndValidateAliases,
//     applyCreateIndexRequest, applyCreateIndexRequestWithV2Template, collectV2Mappings,
//     aggregateIndexSettings)
//   index/IndexSettingProviders.java (AdditionalSettings.applyTo without providers)
//   index/IndexMode.java (IndexModeSettingsProvider, VECTORDB_MODE_PRELOAD_EXTENSIONS)
//   cluster/metadata/DataStream.java (BACKING_INDEX_PREFIX, FAILURE_STORE_PREFIX)
//   cluster/metadata/MetadataCreateDataStreamService.java (validateTimestampFieldMapping)
//   cluster/metadata/ProjectMetadata.java (retrieveIndexModeFromTemplate)
//   indices/IndexNotFoundException.java (the one-argument form)
//   index/mapper/MapperService.java (merge(String, List<CompressedXContent>, MergeReason),
//     RawFieldMappingMerge)
//   common/xcontent/XContentHelper.java (merge, update)
//   common/regex/Regex.java (simpleMatchToNonDeterminizedAutomaton)
//
// Composable index templates: the default project's "index_template"
// custom, {"index_template": {name: ComposableIndexTemplate}}, a
// java.util.HashMap copied on every change like the component templates'
// (templates.rs), with the validation MetadataIndexTemplateService runs
// before putting one: the request checks, the same-priority overlap check,
// and the template composed with its component templates, its settings,
// aliases and mappings checked on a throwaway index.
//
// Whether two templates' patterns overlap is the emptiness of the
// intersection of the automata Regex builds from them (a union of the
// patterns, `*` matching any run of characters). For such patterns that is
// decided directly on pattern positions: JVM artifact (Lucene automata as
// the means), the answer is the contract.
//
// A new index takes the composable template that matches its name with
// the highest priority: the template's settings (its component templates'
// first) under the request's, its mappings and the request's merged as
// MapperService merges template mappings, the request's aliases then the
// templates' (indices.rs runs the creation). Without one, the legacy
// templates that match apply (legacy_templates.rs).
//
// A data stream template (`data_stream`) is validated as Elasticsearch
// validates it: the index setting providers given a data stream name, its
// mappings with the default @timestamp mapping first and the
// _data_stream_timestamp snippet last (a backing index name), the
// timestamp field checked, a lifecycle allowed. An index it matches is
// refused as Elasticsearch refuses it; creating its data stream is not
// served (documents.rs refuses the auto-creation).
//
// Not modelled here, each refused explicitly: data stream options in
// templates (templates.rs), the time_series data stream templates (the
// data-streams module's TimeSeriesIndexSettingsProvider is not ported),
// failure store indices.

use crate::lifecycle_template::LifecycleTemplate;
use std::collections::BTreeMap;

use core_codec_lucene::java_hash::{hash_map_order, JavaHashSet};
use es_codec::index_metadata::{AliasMetadata, IndexMetadata, IndexState, SettingValue};
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;
use es_data::mapping::Mapping;
use serde_json::{Map, Value};

use crate::aliases::{check_not_system_name, validate_alias};
use crate::errors::EsException;
use crate::gateway::{DataStreams, GatewayState};
use crate::glob::glob_match;
use crate::indices::{mapping_exception, FilterValidator, IndicesService};
use crate::legacy_templates::{find_v1_templates, resolve_v1_aliases, resolve_v1_settings, v1_mapping_sources, IndexTemplateMetadata};
use crate::settings::SettingRaw;
use crate::shard::now_millis;
use crate::templates::{
    invalid_index_template, java_hash_ordered, setting_value_text, validate_template, ComponentTemplate, Template,
    TemplateSettings, Unmodelled,
    COMPONENT_TEMPLATE_CUSTOM, INDEX_HIDDEN, INDEX_TEMPLATE_CUSTOM,
};
use crate::uuids::random_base64_uuid;

/// ComposableIndexTemplate.DataStreamTemplate
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DataStreamTemplate {
    pub hidden: bool,
    pub allow_custom_routing: bool,
}

/// ComposableIndexTemplate
#[derive(Clone, Debug, Default)]
pub struct ComposableIndexTemplate {
    pub index_patterns: Vec<String>,
    pub template: Option<Template>,
    /// never null: the constructor turns a missing list into an empty one
    pub composed_of: Vec<String>,
    pub priority: Option<i64>,
    pub version: Option<i64>,
    /// `_meta`, read with XContentParser.map(): HashMaps at every level
    pub meta: Option<Value>,
    pub data_stream: Option<DataStreamTemplate>,
    pub allow_auto_create: Option<bool>,
    pub ignore_missing_component_templates: Option<Vec<String>>,
    pub deprecated: Option<bool>,
    pub registry_installed: bool,
    pub created_date_millis: Option<i64>,
    pub modified_date_millis: Option<i64>,
    /// what a stored template holds that this node does not model (its
    /// template is then unknown)
    pub unmodelled: Option<Unmodelled>,
}

impl ComposableIndexTemplate {
    /// ComposableIndexTemplate.priorityOrZero
    pub fn priority_or_zero(&self) -> i64 {
        self.priority.unwrap_or(0)
    }

    /// ComposableIndexTemplate.equals with the dates left out (the caller
    /// compares with the existing template's dates put in).
    pub fn content_equals(&self, other: &ComposableIndexTemplate) -> bool {
        self.unmodelled.is_none()
            && other.unmodelled.is_none()
            && self.index_patterns == other.index_patterns
            && match (&self.template, &other.template) {
                (None, None) => true,
                (Some(a), Some(b)) => a.content_equals(b),
                _ => false,
            }
            && self.composed_of == other.composed_of
            && self.priority == other.priority
            && self.version == other.version
            && self.meta == other.meta
            && self.data_stream == other.data_stream
            && self.allow_auto_create == other.allow_auto_create
            && self.ignore_missing_component_templates == other.ignore_missing_component_templates
            && self.deprecated == other.deprecated
            && self.registry_installed == other.registry_installed
    }

    /// The template, or the not-supported error of one that holds parts
    /// this node does not model.
    pub fn modelled(&self, name: &str) -> Result<&ComposableIndexTemplate, EsException> {
        match &self.unmodelled {
            Some(u) => Err(u.clone().into_index_template_exception(name)),
            None => Ok(self),
        }
    }

    /// ComposableIndexTemplate.toXContent with the gateway's parameters.
    pub fn to_gateway(&self) -> SmileValue {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_name("index_patterns").start_array();
        for p in &self.index_patterns {
            g.string(p);
        }
        g.end_array();
        if let Some(t) = &self.template {
            g.field_name("template");
            t.write_gateway(&mut g);
        }
        g.field_name("composed_of").start_array();
        for c in &self.composed_of {
            g.string(c);
        }
        g.end_array();
        if let Some(p) = self.priority {
            g.field_long("priority", p);
        }
        if let Some(v) = self.version {
            g.field_long("version", v);
        }
        if let Some(m) = &self.meta {
            g.field_name("_meta").json(m);
        }
        if let Some(ds) = &self.data_stream {
            g.field_name("data_stream").start_object();
            g.field_bool("hidden", ds.hidden);
            g.field_bool("allow_custom_routing", ds.allow_custom_routing);
            g.end_object();
        }
        if let Some(a) = self.allow_auto_create {
            g.field_bool("allow_auto_create", a);
        }
        if let Some(list) = &self.ignore_missing_component_templates {
            g.field_name("ignore_missing_component_templates").start_array();
            for c in list {
                g.string(c);
            }
            g.end_array();
        }
        if let Some(d) = self.deprecated {
            g.field_bool("deprecated", d);
        }
        if self.registry_installed {
            g.field_bool("registry_installed", true);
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

    /// ComposableIndexTemplate.PARSER over a stored template. What is not
    /// modelled is recorded; the rest (patterns, priority, composition) is
    /// read regardless, as the other templates' checks need it.
    pub fn from_gateway(v: &SmileValue) -> ComposableIndexTemplate {
        let mut t = ComposableIndexTemplate::default();
        let SmileValue::Object(fields) = v else {
            t.unmodelled = Some(Unmodelled("index_template".into()));
            return t;
        };
        let strings = |x: &SmileValue| -> Vec<String> {
            match x {
                SmileValue::Array(a) => a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect(),
                _ => Vec::new(),
            }
        };
        for (k, x) in fields {
            match k.as_str() {
                "index_patterns" => t.index_patterns = strings(x),
                "template" => match Template::from_gateway(x) {
                    Ok(tpl) => t.template = Some(tpl),
                    Err(u) => t.unmodelled = Some(u),
                },
                "composed_of" => t.composed_of = strings(x),
                "priority" => t.priority = x.as_i64(),
                "version" => t.version = x.as_i64(),
                "_meta" => t.meta = Some(java_hash_ordered(&x.to_json())),
                "data_stream" => {
                    let flag = |name: &str| matches!(x.get(name), Some(SmileValue::Bool(true)));
                    t.data_stream = Some(DataStreamTemplate { hidden: flag("hidden"), allow_custom_routing: flag("allow_custom_routing") });
                }
                "allow_auto_create" => t.allow_auto_create = Some(matches!(x, SmileValue::Bool(true))),
                "ignore_missing_component_templates" => t.ignore_missing_component_templates = Some(strings(x)),
                "deprecated" => t.deprecated = Some(matches!(x, SmileValue::Bool(true))),
                "registry_installed" => t.registry_installed = matches!(x, SmileValue::Bool(true)),
                "created_date_millis" => t.created_date_millis = x.as_i64(),
                "modified_date_millis" => t.modified_date_millis = x.as_i64(),
                other => t.unmodelled = Some(Unmodelled(other.to_string())),
            }
        }
        t
    }
}

/// IndexTemplateMissingException
pub fn index_template_missing(name: &str) -> EsException {
    EsException::new("index_template_missing_exception", format!("index_template [{name}] missing"), 404)
}

/// AbstractCollection.toString
fn list_string(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

// ------------------------------------------------------------- the maps

/// The default project's template maps, read for validation, each in its
/// map's iteration order.
#[derive(Clone, Debug, Default)]
pub struct Templates {
    pub components: Vec<(String, Result<ComponentTemplate, Unmodelled>)>,
    pub index: Vec<(String, ComposableIndexTemplate)>,
    /// the index templates map's order model
    pub index_order: JavaHashSet,
}

impl Templates {
    fn component(&self, name: &str) -> Option<&Result<ComponentTemplate, Unmodelled>> {
        self.components.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn index_template(&self, name: &str) -> Option<&ComposableIndexTemplate> {
        self.index.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// ProjectMetadata.Builder.put: a copy of the map with the entry put
    pub(crate) fn with_index_template(&self, name: &str, t: ComposableIndexTemplate) -> Templates {
        let mut order = self.index_order.copy_of_map();
        order.insert(name);
        let mut entries = self.index.clone();
        match entries.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => *slot = t,
            None => entries.push((name.to_string(), t)),
        }
        let index = order.iter().map(|k| entries.iter().find(|(n, _)| n == k).expect("ordered names are the entries").clone()).collect();
        Templates { components: self.components.clone(), index, index_order: order }
    }

    /// the component templates map with one put (its order is not looked
    /// at by the checks)
    fn with_component(&self, name: &str, c: ComponentTemplate) -> Templates {
        let mut out = self.clone();
        match out.components.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => *slot = Ok(c),
            None => out.components.push((name.to_string(), Ok(c))),
        }
        out
    }
}

impl GatewayState {
    /// The default project's component and composable index templates.
    pub fn templates(&self) -> Templates {
        Templates {
            components: self
                .template_entries(COMPONENT_TEMPLATE_CUSTOM)
                .into_iter()
                .map(|(k, v)| {
                    let parsed = ComponentTemplate::from_gateway(&v);
                    (k, parsed)
                })
                .collect(),
            index: self.template_entries(INDEX_TEMPLATE_CUSTOM).into_iter().map(|(k, v)| (k, ComposableIndexTemplate::from_gateway(&v))).collect(),
            index_order: self.index_template_order.clone(),
        }
    }

    /// The stored composable index templates, in the map's order.
    pub fn index_templates(&self) -> Vec<(String, SmileValue)> {
        self.template_entries(INDEX_TEMPLATE_CUSTOM)
    }
}

// ------------------------------------------------------------ resolution

fn component_settings<'a>(templates: &'a Templates, name: &str) -> Result<Option<&'a ComponentTemplate>, EsException> {
    match templates.component(name) {
        None => Ok(None),
        Some(Err(u)) => Err(u.clone().into_exception(name)),
        Some(Ok(c)) => Ok(Some(c)),
    }
}

/// MetadataIndexTemplateService.resolveSettings(template, componentTemplates):
/// the component templates' settings in order, then the template's, each
/// put over the earlier (Settings.Builder.put, null values included).
pub fn resolve_settings(t: &ComposableIndexTemplate, templates: &Templates) -> Result<TemplateSettings, EsException> {
    let mut out = TemplateSettings::new();
    for name in &t.composed_of {
        if let Some(s) = component_settings(templates, name)?.and_then(|c| c.template.settings.as_ref()) {
            out.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    if let Some(s) = t.template.as_ref().and_then(|t| t.settings.as_ref()) {
        out.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Ok(out)
}

/// DataStream.BACKING_INDEX_PREFIX
pub const BACKING_INDEX_PREFIX: &str = ".ds-";
/// DataStream.FAILURE_STORE_PREFIX
pub const FAILURE_STORE_PREFIX: &str = ".fs-";

/// MetadataIndexTemplateService.isDataStreamIndex
fn is_data_stream_index(index: &str) -> bool {
    index.starts_with(BACKING_INDEX_PREFIX) || index.starts_with(FAILURE_STORE_PREFIX)
}

/// MetadataIndexTemplateService.DEFAULT_TIMESTAMP_MAPPING_WITHOUT_ROUTING and
/// _WITH_ROUTING: `_routing.required` as the template allows custom
/// routing, and @timestamp a date with ignore_malformed "false" (so the
/// index's ignore_malformed setting does not reach it).
fn default_timestamp_mapping(allow_custom_routing: bool) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"_doc": {
        "_routing": {"required": allow_custom_routing},
        "properties": {"@timestamp": {"type": "date", "ignore_malformed": "false"}}
    }}))
    .expect("JSON serializes")
}

/// ComposableIndexTemplate.DataStreamTemplate.DATA_STREAM_MAPPING_SNIPPET
const DATA_STREAM_MAPPING_SNIPPET: &[u8] = br#"{"_doc":{"_data_stream_timestamp":{"enabled":true}}}"#;

/// DataStreamFailureStoreDefinition.DATA_STREAM_FAILURE_STORE_MAPPING: not
/// dynamic, routing not required, @timestamp a date that is never
/// malformed, the failed document's id, routing and index as keywords (its
/// source unmapped) and the error's message, stack trace, type and
/// pipeline details.
pub(crate) fn failure_store_mapping() -> Vec<u8> {
    let keyword = || serde_json::json!({"type": "keyword"});
    serde_json::to_vec(&serde_json::json!({"_doc": {
        "dynamic": false,
        "_routing": {"required": false},
        "properties": {
            "@timestamp": {"type": "date", "ignore_malformed": false},
            "document": {"properties": {"id": keyword(), "routing": keyword(), "index": keyword()}},
            "error": {"properties": {
                "message": {"type": "match_only_text"},
                "stack_trace": {"type": "text"},
                "type": keyword(),
                "pipeline": keyword(),
                "pipeline_trace": keyword(),
                "processor_tag": keyword(),
                "processor_type": keyword()
            }}
        }
    }}))
    .expect("JSON serializes")
}

/// MetadataIndexTemplateService.collectMappings(template, componentTemplates,
/// indexName): the component templates' mappings in order, then the
/// template's; for a data stream template and a backing index name, the
/// default timestamp mapping first and the timestamp snippet last.
pub(crate) fn collect_mappings(t: &ComposableIndexTemplate, templates: &Templates, index: &str) -> Result<Vec<Vec<u8>>, EsException> {
    // a failure store index: its mappings are predefined
    if t.data_stream.is_some() && index.starts_with(FAILURE_STORE_PREFIX) {
        return Ok(vec![failure_store_mapping(), DATA_STREAM_MAPPING_SNIPPET.to_vec()]);
    }
    let mut out = Vec::new();
    for name in &t.composed_of {
        if let Some(m) = component_settings(templates, name)?.and_then(|c| c.template.mappings.as_ref()) {
            out.push(m.clone());
        }
    }
    if let Some(m) = t.template.as_ref().and_then(|t| t.mappings.as_ref()) {
        out.push(m.clone());
    }
    if let (Some(ds), true) = (&t.data_stream, is_data_stream_index(index)) {
        out.insert(0, default_timestamp_mapping(ds.allow_custom_routing));
        out.push(DATA_STREAM_MAPPING_SNIPPET.to_vec());
    }
    Ok(out)
}

/// MetadataIndexTemplateService.resolveAliases(template, componentTemplates):
/// the template's aliases first, then the component templates' from the
/// last to the first.
pub(crate) fn resolve_aliases(t: &ComposableIndexTemplate, templates: &Templates) -> Result<Vec<Vec<(String, AliasMetadata)>>, EsException> {
    let mut out = Vec::new();
    for name in &t.composed_of {
        if let Some(a) = component_settings(templates, name)?.and_then(|c| c.template.aliases.as_ref()) {
            out.push(a.clone());
        }
    }
    if let Some(a) = t.template.as_ref().and_then(|t| t.aliases.as_ref()) {
        out.push(a.clone());
    }
    out.reverse();
    Ok(out)
}

/// MetadataIndexTemplateService.isGlobalAndHasIndexHiddenSetting
fn is_global_and_has_index_hidden(t: &ComposableIndexTemplate, templates: &Templates) -> Result<bool, EsException> {
    Ok(t.index_patterns.iter().any(|p| p == "*") && resolve_settings(t, templates)?.contains_key(INDEX_HIDDEN))
}

/// MetadataIndexTemplateService.findV2CandidateTemplates (exitOnFirstMatch
/// false): the matching templates in map order, then stably sorted by
/// priority, highest first.
fn find_v2_candidates<'a>(index: &'a [(String, ComposableIndexTemplate)], name: &str, is_hidden: bool) -> Vec<&'a (String, ComposableIndexTemplate)> {
    let mut candidates: Vec<&(String, ComposableIndexTemplate)> = Vec::new();
    for entry in index {
        let t = &entry.1;
        // match-all templates are not applied to hidden indices, except
        // data stream backing indices
        if t.index_patterns.iter().any(|p| p == "*") && is_hidden && t.data_stream.is_none() {
            continue;
        }
        if t.index_patterns.iter().any(|p| glob_match(p, name)) {
            candidates.push(entry);
        }
    }
    candidates.sort_by_key(|e| std::cmp::Reverse(e.1.priority_or_zero()));
    candidates
}

/// MetadataIndexTemplateService.findV2Template: the name of the template
/// that applies to an index of this name, if any.
pub fn find_v2_template(templates: &Templates, index: &[(String, ComposableIndexTemplate)], name: &str, is_hidden: bool) -> Result<Option<String>, EsException> {
    let candidates = find_v2_candidates(index, name, is_hidden);
    let Some((winner_name, winner)) = candidates.first().map(|e| (&e.0, &e.1)) else { return Ok(None) };
    if is_global_and_has_index_hidden(winner, templates)? {
        return Err(EsException {
            status: 500,
            ..EsException::java(
                "illegal_state_exception",
                format!(
                    "global index template [{winner_name}], composed of component templates [{}] defined the index.hidden setting, which is not allowed",
                    winner.composed_of.join(",")
                ),
            )
        });
    }
    Ok(Some(winner_name.clone()))
}

// --------------------------------------------------------------- overlaps

/// Regex.simpleMatchToNonDeterminizedAutomaton(String...) intersected with
/// another's (Operations.intersection, then isEmpty): whether some name
/// matches a pattern of each list.
pub fn patterns_overlap(a: &[String], b: &[String]) -> Result<bool, EsException> {
    if a.is_empty() || b.is_empty() {
        return Err(EsException::illegal_argument("There must be at least one pattern, zero given"));
    }
    Ok(a.iter().any(|x| b.iter().any(|y| globs_intersect(x, y))))
}

/// Whether two `*` patterns match a common string: a search over pairs of
/// pattern positions, a `*` matching any run of characters.
fn globs_intersect(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let width = b.len() + 1;
    let mut seen = vec![false; (a.len() + 1) * width];
    let mut stack = vec![(0usize, 0usize)];
    while let Some((i, j)) = stack.pop() {
        if seen[i * width + j] {
            continue;
        }
        seen[i * width + j] = true;
        if i == a.len() && j == b.len() {
            return true;
        }
        let star_a = a.get(i) == Some(&'*');
        let star_b = b.get(j) == Some(&'*');
        // a star matching nothing
        if star_a {
            stack.push((i + 1, j));
        }
        if star_b {
            stack.push((i, j + 1));
        }
        // one character read by both
        match (a.get(i), b.get(j)) {
            (Some(&x), Some(&y)) if !star_a && !star_b && x == y => stack.push((i + 1, j + 1)),
            (Some(_), Some(_)) if star_a && !star_b => stack.push((i, j + 1)),
            (Some(_), Some(_)) if !star_a && star_b => stack.push((i + 1, j)),
            _ => {}
        }
    }
    false
}

/// MetadataIndexTemplateService.findConflictingV2Templates: the templates
/// (by name, sorted: a TreeMap) whose patterns overlap the given ones, of
/// the given priority when checkPriority; the candidate itself left out.
pub(crate) fn find_conflicting_v2(
    index: &[(String, ComposableIndexTemplate)],
    candidate: &str,
    patterns: &[String],
    check_priority: bool,
    priority: i64,
) -> Result<BTreeMap<String, Vec<String>>, EsException> {
    if patterns.is_empty() {
        return Err(EsException::illegal_argument("There must be at least one pattern, zero given"));
    }
    let mut out = BTreeMap::new();
    for (name, t) in index {
        if patterns_overlap(patterns, &t.index_patterns)? && (!check_priority || priority == t.priority_or_zero()) {
            out.insert(name.clone(), t.index_patterns.clone());
        }
    }
    out.remove(candidate);
    Ok(out)
}

/// MetadataIndexTemplateService.v2TemplateOverlaps with validate: no other
/// template of the same priority may match the same names.
fn v2_template_overlaps(index: &[(String, ComposableIndexTemplate)], name: &str, t: &ComposableIndexTemplate) -> Result<(), EsException> {
    let overlaps = find_conflicting_v2(index, name, &t.index_patterns, true, t.priority_or_zero())?;
    if !overlaps.is_empty() {
        return Err(EsException::illegal_argument(format!(
            "index template [{name}] has index patterns {} matching patterns from existing templates [{}] with patterns ({}) that have the same priority [{}], multiple index templates may not match during index creation, please use a different priority",
            list_string(&t.index_patterns),
            overlaps.keys().cloned().collect::<Vec<_>>().join(","),
            overlaps.iter().map(|(k, v)| format!("{k} => {}", list_string(v))).collect::<Vec<_>>().join(","),
            t.priority_or_zero()
        )));
    }
    Ok(())
}

// ------------------------------------------------------------ validation

/// What template validation needs beyond the template maps.
pub struct TemplateChecks<'a> {
    /// AliasValidator's lookup: an index, data stream (or other index
    /// abstraction than an alias) has this name
    pub name_taken: &'a dyn Fn(&str) -> bool,
    /// AliasValidator.validateAliasFilter on an index without mappings
    pub validate_filter: &'a FilterValidator<'a>,
    /// IndexService.dateMathExpressionResolverAt: an alias name's date math
    pub resolve_alias_name: &'a dyn Fn(&str) -> Result<String, EsException>,
    pub data_streams: &'a DataStreams,
    /// the legacy templates' patterns, in the stored order
    /// (findConflictingV1Templates)
    pub legacy: &'a [(String, Vec<String>)],
    /// the ids of the pipelines whose configuration sets `deprecated: true`
    /// (validateUseOfDeprecatedIngestPipelines)
    pub deprecated_pipelines: &'a [String],
    /// DataStreamLifecycleSettings.getGlobalRetention(false) and (true)
    pub global_retention: Option<crate::lifecycle_template::GlobalRetention>,
    pub failures_global_retention: Option<crate::lifecycle_template::GlobalRetention>,
}

/// MetadataIndexTemplateService.validateV2TemplateRequest
pub fn validate_v2_request(templates: &Templates, name: &str, t: &ComposableIndexTemplate, raw_settings: Option<&TemplateSettings>) -> Result<(), EsException> {
    if t.created_date_millis.is_some() {
        return Err(invalid_index_template(name, "provided a template property which is managed by the system: created_date"));
    }
    if t.modified_date_millis.is_some() {
        return Err(invalid_index_template(name, "provided a template property which is managed by the system: modified_date"));
    }
    if t.index_patterns.iter().any(|p| p == "*") {
        // the request's settings, before their "index." prefix is added
        let mut raw = t.clone();
        if let Some(tpl) = raw.template.as_mut() {
            tpl.settings = raw_settings.cloned();
        }
        if resolve_settings(&raw, templates)?.contains_key(INDEX_HIDDEN) {
            return Err(invalid_index_template(name, &format!("global composable templates may not specify the setting {INDEX_HIDDEN}")));
        }
    }
    let ignore: &[String] = t.ignore_missing_component_templates.as_deref().unwrap_or(&[]);
    let missing: Vec<String> =
        t.composed_of.iter().filter(|c| templates.component(c).is_none()).filter(|c| !ignore.contains(c)).cloned().collect();
    if !missing.is_empty() && ignore.is_empty() {
        return Err(invalid_index_template(
            name,
            &format!("index template [{name}] specifies component templates {} that do not exist", list_string(&missing)),
        ));
    }
    if !missing.is_empty() {
        return Err(invalid_index_template(
            name,
            &format!(
                "index template [{name}] specifies a missing component templates {} that does not exist and is not part of 'ignore_missing_component_templates'",
                list_string(&missing)
            ),
        ));
    }
    Ok(())
}

/// MetadataIndexTemplateService.addIndexTemplateV2 (V2 overlaps validated),
/// after validateV2TemplateRequest: the template as it would be stored,
/// None when it equals the existing one (nothing changes).
pub(crate) fn add_index_template_v2(
    templates: &Templates,
    create: bool,
    name: &str,
    template: ComposableIndexTemplate,
    checks: &TemplateChecks,
) -> Result<Option<ComposableIndexTemplate>, EsException> {
    let existing = templates.index_template(name);
    if create && existing.is_some() {
        return Err(EsException::illegal_argument(format!("index template [{name}] already exists")));
    }
    v2_template_overlaps(&templates.index, name, &template)?;
    // findConflictingV1Templates: overlapping legacy templates are a
    // warning, named in java.util.HashMap order
    let mut overlaps: Vec<(&str, &Vec<String>)> = Vec::new();
    for (legacy, patterns) in checks.legacy {
        if patterns_overlap(&template.index_patterns, patterns)? {
            overlaps.push((legacy, patterns));
        }
    }
    if !overlaps.is_empty() {
        let keys: Vec<&str> = overlaps.iter().map(|(k, _)| *k).collect();
        let ordered: Vec<(&str, &Vec<String>)> = hash_map_order(&keys).into_iter().map(|i| overlaps[i]).collect();
        es_data::header_warning::add_warning(&format!(
            "index template [{name}] has index patterns {} matching patterns from existing older templates [{}] with patterns ({}); \
             this template [{name}] will take precedence during new index creation",
            list_string(&template.index_patterns),
            ordered.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(","),
            ordered.iter().map(|(k, v)| format!("{k} => {}", list_string(v))).collect::<Vec<_>>().join(","),
        ));
    }
    let now = now_millis() as i64;
    let mut t = template;
    match existing {
        None => {
            t.created_date_millis = Some(now);
            t.modified_date_millis = Some(now);
        }
        Some(e) => {
            if t.content_equals(e) {
                return Ok(None);
            }
            t.created_date_millis = e.created_date_millis;
            t.modified_date_millis = Some(now);
        }
    }
    validate_index_template_v2(templates, name, &t, checks)?;
    Ok(Some(t))
}

/// The index setting providers for an index of a data stream that
/// `template` (named `name`) makes: IndexMode.IndexModeSettingsProvider
/// with the template's index mode (ProjectMetadata
/// .retrieveIndexModeFromTemplate: IndexMode.fromString of the resolved
/// settings' mode), which also disables sequence numbers in a strictly
/// columnar mode unless the settings give them; then, for a time_series
/// template, the TimeSeriesIndexSettingsProvider of the data-streams
/// module.
pub(crate) fn data_stream_providers(settings: &TemplateSettings, inputs: &ProviderInputs) -> Result<TemplateSettings, EsException> {
    let mut out = index_mode_provider(settings)?;
    let mode = match settings.get(crate::settings::INDEX_MODE) {
        Some(Some(v)) => Some(crate::settings::index_mode_from_string(&setting_value_text(v))?),
        _ => None,
    };
    if mode == Some(crate::settings::IndexMode::TimeSeries) {
        let raw = aggregate_settings(settings, &BTreeMap::new());
        let get = |k: &str| raw.get(k).and_then(SettingRaw::as_text);
        let mapping = time_series_dimension_mapping(inputs.index, &raw, inputs.mappings)?;
        let provided = crate::time_series_provider::provide_additional_settings(
            &inputs.existing,
            inputs.resolved_at_ms,
            &get,
            mapping.as_ref(),
            es_codec::index_metadata::INDEX_VERSION_CURRENT,
        )?;
        for (k, v) in provided {
            let v = match v {
                SettingRaw::Str(s) => SettingValue::Str(s),
                SettingRaw::List(l) => SettingValue::List(l),
                SettingRaw::Null => continue,
            };
            out.insert(k, Some(v));
        }
    }
    if mode.is_some_and(|m| m.is_strict_columnar()) && !settings.contains_key(crate::settings::INDEX_DISABLE_SEQUENCE_NUMBERS) {
        out.insert(crate::settings::INDEX_DISABLE_SEQUENCE_NUMBERS.to_string(), Some(SettingValue::Str("true".into())));
    }
    Ok(out)
}

/// What the TimeSeriesIndexSettingsProvider reads besides the settings:
/// the new index's name, the data stream of that name as the project has
/// it, the instant the index name was resolved at and the template's
/// mappings as collected for the index.
pub(crate) struct ProviderInputs<'a> {
    pub index: &'a str,
    pub existing: crate::time_series_provider::ExistingDataStream,
    pub resolved_at_ms: i64,
    pub mappings: &'a [Vec<u8>],
}

/// TimeSeriesIndexSettingsProvider.findDimensionFields's throwaway index:
/// the settings with the time_series mode and a placeholder routing path
/// (so a missing one does not fail), the template's mappings merged into
/// it. None without mappings.
fn time_series_dimension_mapping(
    index: &str,
    settings: &BTreeMap<String, SettingRaw>,
    sources: &[Vec<u8>],
) -> Result<Option<Mapping>, EsException> {
    if sources.is_empty() {
        return Ok(None);
    }
    let mut s = settings.clone();
    s.insert(crate::settings::INDEX_MODE.to_string(), SettingRaw::Str("time_series".into()));
    s.insert(crate::settings::INDEX_ROUTING_PATH.to_string(), SettingRaw::List(vec!["path".into()]));
    let created = crate::settings::validate_create_settings(&s)?;
    let mode = crate::indices::ModeContext::of(&created);
    let analysis = created.analyzers(index)?;
    compose_mappings(sources, &analysis, mode.columnar, mode.vectordb)
}

/// IndexModeSettingsProvider.VECTORDB_MODE_PRELOAD_EXTENSIONS: the vector
/// files a vectordb mode preloads (the graph, the quantized vectors, the
/// IVF centroids; not the raw vectors nor the metadata files)
const VECTORDB_MODE_PRELOAD_EXTENSIONS: [&str; 4] = ["vex", "veq", "veb", "cenivf"];

/// The settings the index setting providers give a data stream's backing
/// index made from the template `name` with `settings`: the hot tier
/// preference (DefaultHotAllocationSettingProvider) and the index mode's
/// (data_stream_providers), null markers left out.
pub(crate) fn data_stream_creation_defaults(settings: &TemplateSettings, inputs: &ProviderInputs) -> Result<Vec<(String, SettingRaw)>, EsException> {
    let mut provided = crate::simulate_templates::default_hot_allocation(settings, true);
    provided.extend(data_stream_providers(settings, inputs)?);
    Ok(provided
        .into_iter()
        .filter_map(|(k, v)| {
            let raw = match v? {
                SettingValue::Str(s) => SettingRaw::Str(s),
                SettingValue::List(l) => SettingRaw::List(l),
            };
            Some((k, raw))
        })
        .collect())
}

/// IndexModeSettingsProvider for an index made outside a data stream
/// (MetadataCreateIndexService.aggregateIndexSettings): the mode of the
/// composable template that matches (ProjectMetadata
/// .retrieveIndexModeFromTemplate) when it gives one, else the one the
/// template and request settings give. Its settings, null markers left
/// out.
pub(crate) fn creation_index_mode_defaults(
    template_mode: Option<&str>,
    combined: &BTreeMap<String, SettingRaw>,
) -> Result<Vec<(String, SettingRaw)>, EsException> {
    let mut settings: TemplateSettings = combined
        .iter()
        .map(|(k, v)| {
            let v = match v {
                SettingRaw::Str(s) => Some(SettingValue::Str(s.clone())),
                SettingRaw::List(l) => Some(SettingValue::List(l.clone())),
                SettingRaw::Null => None,
            };
            (k.clone(), v)
        })
        .collect();
    if let Some(mode) = template_mode {
        settings.insert(crate::settings::INDEX_MODE.to_string(), Some(SettingValue::Str(mode.to_string())));
    }
    Ok(index_mode_provider(&settings)?
        .into_iter()
        .filter_map(|(k, v)| {
            let raw = match v? {
                SettingValue::Str(s) => SettingRaw::Str(s),
                SettingValue::List(l) => SettingRaw::List(l),
            };
            Some((k, raw))
        })
        .collect())
}

/// IndexMode.IndexModeSettingsProvider outside data streams:
/// IndexMode.fromString of the mode the settings give, one shard for a
/// lookup index, and for a vectordb mode the source vectors excluded (a
/// request setting false is refused), the vector files preloaded,
/// intra-merge parallelism on and merge auto-throttling off, each unless
/// the settings give it.
pub(crate) fn index_mode_provider(settings: &TemplateSettings) -> Result<TemplateSettings, EsException> {
    use crate::settings::IndexMode;
    let mut out = TemplateSettings::new();
    if let Some(Some(v)) = settings.get(crate::settings::INDEX_MODE) {
        let text = match v {
            SettingValue::Str(s) => s.clone(),
            SettingValue::List(l) => format!("[{}]", l.join(", ")),
        };
        let mode = crate::settings::index_mode_from_string(&text)?;
        if mode == IndexMode::Lookup {
            out.insert(crate::settings::INDEX_NUMBER_OF_SHARDS.to_string(), Some(SettingValue::Str("1".into())));
        }
        if matches!(mode, IndexMode::VectordbDocument | IndexMode::VectordbColumnar) {
            let exclude = crate::settings::INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS;
            if let Some(Some(v)) = settings.get(exclude) {
                // Booleans.parseBoolean
                if !crate::settings::parse_bool_setting(&setting_value_text(v))? {
                    return Err(EsException::illegal_argument(format!(
                        "[{exclude}] cannot be set to [false] when [{}={}]",
                        crate::settings::INDEX_MODE,
                        mode.name()
                    )));
                }
            }
            out.insert(exclude.to_string(), Some(SettingValue::Str("true".into())));
            // Setting.exists: the key is given, even as null
            let mut default = |key: &str, value: SettingValue| {
                if !settings.contains_key(key) {
                    out.insert(key.to_string(), Some(value));
                }
            };
            default("index.store.preload", SettingValue::List(VECTORDB_MODE_PRELOAD_EXTENSIONS.map(String::from).to_vec()));
            default("index.merge.intra_merge_parallelism_enabled", SettingValue::Str("true".into()));
            default("index.merge.scheduler.auto_throttle", SettingValue::Str("false".into()));
        }
    }
    Ok(out)
}

/// MetadataIndexTemplateService.validateIndexTemplateV2
fn validate_index_template_v2(templates: &Templates, name: &str, t: &ComposableIndexTemplate, checks: &TemplateChecks) -> Result<(), EsException> {
    t.modelled(name)?;
    let combined = resolve_settings(t, templates)?;
    let combined_text = |key: &str| match combined.get(key) {
        Some(Some(v)) => Some(setting_value_text(v)),
        _ => None,
    };
    let pipelines = [combined_text("index.default_pipeline"), combined_text("index.final_pipeline")];
    // the index setting providers that act on a template making no data
    // stream (the tier preference is validated with no setting of its own)
    let provided = match t.data_stream {
        Some(_) => {
            // the providers are given a placeholder index and data stream
            // name, and the mappings collected for an index that is no
            // backing index
            let mappings = collect_mappings(t, templates, "tmp_idx")?;
            let inputs = ProviderInputs {
                index: "validate-index-name",
                existing: crate::time_series_provider::ExistingDataStream::None,
                resolved_at_ms: crate::shard::now_millis(),
                mappings: &mappings,
            };
            data_stream_providers(&combined, &inputs)?
        }
        None => index_mode_provider(&combined)?,
    };
    let mut final_settings = provided.clone();
    final_settings.extend(combined);
    if let Some(s) = t.template.as_ref().and_then(|t| t.settings.as_ref()) {
        final_settings.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let mut to_validate = t.template.clone().unwrap_or_default();
    to_validate.settings = Some(final_settings);
    let mut with_final = t.clone();
    with_final.template = Some(to_validate.clone());
    crate::templates::validate_with_provided(name, &to_validate, &t.index_patterns, Some(&provided))?;
    maybe_validate_data_streams_still_referenced(templates, name, &with_final, checks.data_streams)?;
    // validateLifecycle and validateDataStreamOptions: only a data stream
    // template takes them; a retention the global retention overrides
    // warns, unless every index pattern starts with a dot (taken as the
    // patterns of internal data streams)
    let internal = t.index_patterns.iter().all(|p| p.starts_with('.'));
    if let Some(l) = resolve_lifecycle(t, templates) {
        if t.data_stream.is_none() {
            return Err(EsException::illegal_argument(format!(
                "index template [{name}] specifies lifecycle configuration that can only be used in combination with a data stream"
            )));
        }
        if let Some(w) = l.retention_warning(checks.global_retention.as_ref(), internal, false) {
            es_data::header_warning::add_warning(&w);
        }
    }
    if let Some(options) = resolve_data_stream_options(t, templates) {
        if t.data_stream.is_none() {
            return Err(EsException::illegal_argument(format!(
                "index template [{name}] specifies data stream options that can only be used in combination with a data stream"
            )));
        }
        if let Some(l) = options.build().and_then(|f| f.lifecycle) {
            if let Some(w) = l.retention_warning(checks.failures_global_retention.as_ref(), internal, true) {
                es_data::header_warning::add_warning(&w);
            }
        }
    }
    // validateUseOfDeprecatedComponentTemplates and
    // validateUseOfDeprecatedIngestPipelines (the default, then the final
    // pipeline the combined settings name), for a template that is not
    // deprecated itself
    if t.deprecated != Some(true) {
        for c in &t.composed_of {
            if matches!(templates.component(c), Some(Ok(ct)) if ct.deprecated == Some(true)) {
                es_data::header_warning::add_warning(&format!("index template [{name}] uses deprecated component template [{c}]"));
            }
        }
        for p in pipelines.iter().flatten() {
            if checks.deprecated_pipelines.contains(p) {
                es_data::header_warning::add_warning(&format!("index template [{name}] uses deprecated ingest pipeline [{p}]"));
            }
        }
    }
    validate_composite_template(templates, name, &with_final, checks).map_err(|e| {
        if e.error_type == "feature_not_supported" {
            return e;
        }
        let with = if t.composed_of.is_empty() { String::new() } else { format!("with component templates {} ", list_string(&t.composed_of)) };
        EsException::illegal_argument(format!("composable template [{name}] template after composition {with}is invalid")).with_cause(e)
    })
}

/// Settings.merge: `over`'s values replace `base`'s, a null removes the
/// setting.
pub(crate) fn merge_template_settings(base: &crate::templates::TemplateSettings, over: &crate::templates::TemplateSettings) -> crate::templates::TemplateSettings {
    let mut out = base.clone();
    for (k, v) in over {
        match v {
            None => {
                out.remove(k);
            }
            Some(v) => {
                out.insert(k.clone(), Some(v.clone()));
            }
        }
    }
    out
}

/// ComposableIndexTemplate.mergeSettings: the template with a data
/// stream's own settings merged over its own (Settings.merge); empty
/// settings leave it as it is.
pub(crate) fn merge_settings(t: &ComposableIndexTemplate, settings: &crate::templates::TemplateSettings) -> ComposableIndexTemplate {
    if settings.is_empty() {
        return t.clone();
    }
    let mut out = t.clone();
    let template = out.template.get_or_insert_with(Template::default);
    template.settings = Some(match &template.settings {
        None => settings.clone(),
        Some(own) => merge_template_settings(own, settings),
    });
    out
}

/// ComposableIndexTemplate.mergeMappings: the template with a data
/// stream's own mappings merged over its own (the effective template of
/// DataStream.getEffectiveIndexTemplate). Mapping.EMPTY's source over a
/// template with mappings leaves it as it is.
pub(crate) fn merge_mappings(t: &ComposableIndexTemplate, mappings: &[u8]) -> Result<ComposableIndexTemplate, EsException> {
    let own = t.template.as_ref().and_then(|x| x.mappings.as_ref());
    let is_empty_mapping = serde_json::from_slice::<Value>(mappings).ok() == Some(serde_json::json!({"_doc": {}}));
    if is_empty_mapping && own.is_some() {
        return Ok(t.clone());
    }
    let merged = match own {
        None => mappings.to_vec(),
        Some(own) => merge_mapping_sources(own, mappings)?,
    };
    let mut out = t.clone();
    let template = out.template.get_or_insert_with(Template::default);
    template.mappings = Some(merged);
    template.mappings_compressed = None;
    Ok(out)
}

/// ComposableIndexTemplate.merge: the original mapping (unwrapped from
/// `_doc`) with the addition merged in by XContentHelper.update, written
/// back as JSON; EMPTY_MAPPINGS (`{}`) when nothing is left.
fn merge_mapping_sources(original: &[u8], addition: &[u8]) -> Result<Vec<u8>, EsException> {
    let parse = |b: &[u8]| match serde_json::from_slice::<Value>(b) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(EsException::illegal_argument("Unexpected token: START_ARRAY")),
        Err(e) => Err(EsException::internal(format!("stored mapping is not JSON: {e}"))),
    };
    let addition = parse(addition)?;
    let original = parse(original)?;
    let mut combined = match original.get("_doc") {
        Some(Value::Object(inner)) => inner.clone(),
        _ => original,
    };
    xcontent_update(&mut combined, &addition, true);
    Ok(match combined.is_empty() {
        true => b"{}".to_vec(),
        false => Value::Object(combined).to_string().into_bytes(),
    })
}

/// XContentHelper.update: `changes` merged into `source`, maps into maps
/// recursively, anything else replacing what it meets; whether that
/// changed the source (compared only while `check_updates_are_unequal`).
fn xcontent_update(source: &mut Map<String, Value>, changes: &Map<String, Value>, check_updates_are_unequal: bool) -> bool {
    let mut modified = false;
    for (key, value) in changes {
        let Some(old) = source.get_mut(key) else {
            source.insert(key.clone(), value.clone());
            modified = true;
            continue;
        };
        if let (Value::Object(old_map), Value::Object(new_map)) = (&mut *old, value) {
            modified |= xcontent_update(old_map, new_map, check_updates_are_unequal && !modified);
            continue;
        }
        let previous = std::mem::replace(old, value.clone());
        if modified {
            continue;
        }
        modified = !check_updates_are_unequal || previous != *value;
    }
    modified
}

/// MetadataIndexTemplateService.resolveLifecycle: the lifecycles of the
/// component templates that exist, then the template's own, composed.
pub fn resolve_lifecycle(t: &ComposableIndexTemplate, templates: &Templates) -> Option<LifecycleTemplate> {
    let components = t.composed_of.iter().filter_map(|n| match templates.component(n) {
        Some(Ok(c)) => c.template.lifecycle.as_ref(),
        _ => None,
    });
    let own = t.template.as_ref().and_then(|x| x.lifecycle.as_ref());
    crate::lifecycle_template::compose(components.chain(own))
}

/// MetadataIndexTemplateService.resolveDataStreamOptions: the defined
/// options of the component templates that exist, then the template's own,
/// composed.
pub fn resolve_data_stream_options(t: &ComposableIndexTemplate, templates: &Templates) -> Option<crate::data_stream_options::OptionsBuilder> {
    let components = t.composed_of.iter().filter_map(|n| match templates.component(n) {
        Some(Ok(c)) => Some(&c.template.data_stream_options),
        _ => None,
    });
    let own = t.template.as_ref().map(|x| &x.data_stream_options);
    crate::data_stream_options::compose_options(components.chain(own))
}

/// MetadataIndexTemplateService.validateCompositeTemplate: the composed
/// settings make a throwaway index, the composed aliases are resolved for
/// it, then the composed mappings merged into it.
fn validate_composite_template(templates: &Templates, name: &str, t: &ComposableIndexTemplate, checks: &TemplateChecks) -> Result<(), EsException> {
    let temporary = format!("validate-template-{}:{name}", random_base64_uuid().to_lowercase());
    let resolved = resolve_settings(t, templates)?;
    let settings = validate_template(Some(&resolved), None)?;
    resolve_and_validate_template_aliases(&temporary, &resolve_aliases(t, templates)?, checks)?;
    // a backing index name, which takes the data stream mappings
    let mappings = collect_mappings(t, templates, &format!("{BACKING_INDEX_PREFIX}{temporary}"))?;
    // merged into the throwaway index, in the index mode of its settings:
    // DocumentMapper.validate
    let mode = crate::indices::ModeContext::of(&settings);
    let analysis = settings.analyzers(&temporary)?;
    let composed = compose_mappings(&mappings, &analysis, mode.columnar, mode.vectordb).and_then(|m| match &m {
        Some(m) => {
            // the throwaway index's ParseFieldLimits: the names within its
            // field name length limit
            let limit = |k: &str| settings.limit_settings.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            let limits = crate::settings::field_limits(&limit)?;
            m.check_field_name_lengths(&limits).map_err(mapping_exception)?;
            crate::indices::check_new_mapping(&mode, settings.source.mode, m)?;
            // MetadataCreateDataStreamService.validateTimestampFieldMapping
            match t.data_stream {
                Some(_) => crate::time_series::validate_timestamp_mapping(m),
                None => Ok(()),
            }
        }
        None => Ok(()),
    });
    composed.map_err(|e| {
        if e.error_type == "feature_not_supported" {
            return e;
        }
        EsException::illegal_argument(format!("invalid composite mappings for [{name}]")).with_cause(e)
    })?;
    // each source parsed into the throwaway index named for the template
    for m in mappings.iter().filter_map(|m| serde_json::from_slice::<Value>(m).ok()) {
        es_data::mapping::dynamic_template::warn_duplicate_dynamic_templates(&m, &format!("template [{name}]"));
    }
    Ok(())
}

/// MetadataCreateIndexService.resolveAndValidateAliases for the aliases of
/// templates (no request aliases): the first alias of each name wins, an
/// `{index}` in its name becomes the index name, and each is validated for
/// the index (a name taken by an index or data stream fails) with its
/// filter parsed against it.
fn resolve_and_validate_template_aliases(index: &str, alias_maps: &[Vec<(String, AliasMetadata)>], checks: &TemplateChecks) -> Result<(), EsException> {
    let throwaway = throwaway_index(index);
    let mut seen: Vec<String> = Vec::new();
    for map in alias_maps {
        for (key, meta) in map {
            let resolved = (checks.resolve_alias_name)(key)?;
            if seen.contains(key) {
                continue;
            }
            let alias = if resolved.contains("{index}") { resolved.replace("{index}", index) } else { resolved };
            // system aliases are made hidden there; refused here
            check_not_system_name(&alias)?;
            validate_alias(&alias, index, meta.index_routing.as_deref(), |n| (checks.name_taken)(n))?;
            if let Some(filter) = meta.filter.as_deref() {
                (checks.validate_filter)(&throwaway, &alias, filter)?;
            }
            seen.push(alias);
        }
    }
    Ok(())
}

/// The throwaway index metadata templates are validated against: no
/// mappings yet (aliases are resolved before the mappings are merged).
pub(crate) fn throwaway_index(name: &str) -> IndexMetadata {
    IndexMetadata {
        name: name.to_string(),
        version: 1,
        transport_version: String::new(),
        mapping_version: 1,
        settings_version: 1,
        aliases_version: 1,
        routing_num_shards: 1,
        state: IndexState::Open,
        settings: BTreeMap::new(),
        mapping: None,
        aliases: BTreeMap::new(),
        primary_terms: vec![1],
        in_sync_allocations: BTreeMap::new(),
        mappings_updated_version: 0,
        system: false,
        rollover_infos: BTreeMap::new(),
        stats: None,
        write_load_forecast: None,
        shard_size_forecast: None,
    }
}

/// MetadataIndexTemplateService.maybeValidateDataStreamsStillReferenced
fn maybe_validate_data_streams_still_referenced(
    templates: &Templates,
    name: &str,
    new: &ComposableIndexTemplate,
    streams: &DataStreams,
) -> Result<(), EsException> {
    if let Some(existing) = templates.index_template(name) {
        let hidden = |t: &ComposableIndexTemplate| -> Option<Option<SettingValue>> {
            t.template.as_ref().and_then(|t| t.settings.as_ref()).and_then(|s| s.get(INDEX_HIDDEN).cloned())
        };
        let flatten = |v: Option<Option<SettingValue>>| v.flatten();
        if existing.index_patterns == new.index_patterns
            && flatten(hidden(existing)) == flatten(hidden(new))
            && existing.data_stream.is_some() == new.data_stream.is_some()
            && existing.priority_or_zero() == new.priority_or_zero()
        {
            return Ok(());
        }
    }
    if streams.streams.iter().all(|s| s.system) {
        return Ok(());
    }
    let unreferenced = |t: &Templates| -> Result<Vec<String>, EsException> {
        let mut out = Vec::new();
        for ds in streams.streams.iter().filter(|s| !s.system) {
            match find_v2_template(t, &t.index, &ds.name, false)? {
                None => out.push(ds.name.clone()),
                Some(m) if t.index_template(&m).is_some_and(|x| x.data_stream.is_none()) => out.push(ds.name.clone()),
                Some(_) => {}
            }
        }
        Ok(out)
    };
    let current = unreferenced(templates)?;
    let updated = templates.with_index_template(name, new.clone());
    let newly = unreferenced(&updated)?;
    if newly.len() > current.len() {
        // a HashSet
        let refs: Vec<&str> = newly.iter().map(String::as_str).collect();
        let ordered: Vec<String> = hash_map_order(&refs).into_iter().map(|i| newly[i].clone()).collect();
        return Err(EsException::illegal_argument(format!(
            "composable template [{name}] with index patterns {}, priority [{}] {}would cause data streams {} to no longer match a data stream template",
            list_string(&new.index_patterns),
            new.priority.map_or("null".to_string(), |p| p.to_string()),
            if new.data_stream.is_none() { "and no data stream configuration " } else { "" },
            list_string(&ordered)
        )));
    }
    Ok(())
}

// ------------------------------------------------------- mapping composition

/// A raw mapping map as MapperService merges it: a LinkedHashMap (as
/// parsed) or a HashMap (built by RawFieldMappingMerge), whose members are
/// in insertion order here and reordered by hash when converted.
#[derive(Clone, Debug)]
enum Raw {
    Map { hash: bool, entries: Vec<(String, Raw)> },
    List(Vec<Raw>),
    Leaf(Value),
}

impl Raw {
    fn from_json(v: &Value) -> Raw {
        match v {
            Value::Object(m) => Raw::Map { hash: false, entries: m.iter().map(|(k, v)| (k.clone(), Raw::from_json(v))).collect() },
            Value::Array(a) => Raw::List(a.iter().map(Raw::from_json).collect()),
            other => Raw::Leaf(other.clone()),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Raw::Map { hash, entries } => {
                let order: Vec<usize> = if *hash {
                    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
                    hash_map_order(&keys)
                } else {
                    (0..entries.len()).collect()
                };
                Value::Object(order.into_iter().map(|i| (entries[i].0.clone(), entries[i].1.to_json())).collect::<Map<String, Value>>())
            }
            Raw::List(items) => Value::Array(items.iter().map(Raw::to_json).collect()),
            Raw::Leaf(v) => v.clone(),
        }
    }

    fn get(&self, key: &str) -> Option<&Raw> {
        match self {
            Raw::Map { entries, .. } => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Map.put: replace in place, else append
    fn put(&mut self, key: &str, value: Raw) {
        if let Raw::Map { entries, .. } = self {
            match entries.iter_mut().find(|(k, _)| k == key) {
                Some((_, slot)) => *slot = value,
                None => entries.push((key.to_string(), value)),
            }
        }
    }

    fn is_map(&self) -> bool {
        matches!(self, Raw::Map { .. })
    }

    /// Object.equals (maps compare as maps)
    fn equals(&self, other: &Raw) -> bool {
        self.to_json() == other.to_json()
    }
}

/// MapperService.merge(type, mappingSources, INDEX_TEMPLATE) into an empty
/// index: each source given a single `_doc` root, the raw maps merged in
/// order with RawFieldMappingMerge, the result parsed as one mapping.
pub fn compose_mappings(
    sources: &[Vec<u8>],
    analysis: &std::sync::Arc<es_data::analysis::IndexAnalyzers>,
    columnar: Option<es_data::mapping::ColumnarDefaults>,
    vectordb: bool,
) -> Result<Option<Mapping>, EsException> {
    let mut merged: Option<Raw> = None;
    for source in sources {
        let v: Value = serde_json::from_slice(source).map_err(|e| EsException::internal(format!("stored mapping is not JSON: {e}")))?;
        let mut raw = Raw::from_json(&v);
        match &raw {
            Raw::Map { entries, .. } if entries.iter().any(|(k, _)| k == "_doc") => {
                if entries.len() > 1 {
                    return Err(EsException::new("mapper_parsing_exception", "cannot merge a map with multiple roots, one of which is [_doc]", 400));
                }
            }
            _ => raw = Raw::Map { hash: false, entries: vec![("_doc".to_string(), raw)] },
        }
        merged = Some(match merged {
            None => raw,
            Some(mut base) => {
                xcontent_merge(Some("_doc"), &mut base, &raw)?;
                base
            }
        });
    }
    let Some(merged) = merged else { return Ok(None) };
    let Raw::Map { entries, .. } = &merged else { unreachable!("a map") };
    if entries.len() > 1 {
        return Err(EsException::new("mapper_parsing_exception", "cannot merge mapping sources with different roots", 400));
    }
    let doc = merged.get("_doc").map(Raw::to_json).unwrap_or(Value::Object(Map::new()));
    let definition = match doc {
        Value::Object(m) => Value::Object(m),
        _ => Value::Object(Map::new()),
    };
    let mut mapping = Mapping::parse_in_mode(&definition, analysis, columnar, vectordb).map_err(mapping_exception)?;
    mapping.merge_dynamic_templates_by_name();
    Ok(Some(mapping))
}

/// XContentHelper.merge(parent, first, second, RawFieldMappingMerge)
fn xcontent_merge(parent: Option<&str>, first: &mut Raw, second: &Raw) -> Result<(), EsException> {
    let Raw::Map { entries: incoming, .. } = second else { return Ok(()) };
    for (key, new_value) in incoming {
        let Some(base) = first.get(key).cloned() else {
            first.put(key, new_value.clone());
            continue;
        };
        if base.is_map() && new_value.is_map() {
            match raw_field_mapping_merge(parent, key, &base, new_value)? {
                Some(merged) => first.put(key, merged),
                None => {
                    let mut b = base;
                    xcontent_merge(Some(key), &mut b, new_value)?;
                    first.put(key, b);
                }
            }
        } else if let (Raw::List(base_list), Raw::List(new_list)) = (&base, new_value) {
            let maps_of_one = |l: &[Raw]| l.iter().all(|x| matches!(x, Raw::Map { entries, .. } if entries.len() == 1));
            if maps_of_one(new_list) && maps_of_one(base_list) {
                // merged by their single keys, base entries first
                let mut processed: Vec<(String, Raw)> = Vec::new();
                for o in base_list {
                    let Raw::Map { entries, .. } = o else { unreachable!() };
                    let k = entries[0].0.clone();
                    match processed.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => slot.1 = o.clone(),
                        None => processed.push((k, o.clone())),
                    }
                }
                for o in new_list {
                    let Raw::Map { entries, .. } = o else { unreachable!() };
                    let k = entries[0].0.clone();
                    match processed.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => xcontent_merge(Some(key), &mut slot.1, o)?,
                        None => processed.push((k, o.clone())),
                    }
                }
                first.put(key, Raw::List(processed.into_iter().map(|(_, v)| v).collect()));
            } else {
                // the second list's values, then the first's not among them
                let mut merged = new_list.clone();
                for o in base_list {
                    if !merged.iter().any(|m| m.equals(o)) {
                        merged.push(o.clone());
                    }
                }
                first.put(key, Raw::List(merged));
            }
        } else if let Some(v) = raw_field_mapping_merge(parent, key, &base, new_value)? {
            first.put(key, v);
        }
    }
    Ok(())
}

/// MapperService.RawFieldMappingMerge.merge
fn raw_field_mapping_merge(parent: Option<&str>, key: &str, old: &Raw, new: &Raw) -> Result<Option<Raw>, EsException> {
    if old.is_map() && new.is_map() {
        if parent == Some("properties") {
            if should_merge_field_mappings(old, new) {
                // keep the base's properties and subobjects, let the rest
                // be overridden
                let mut merged = Raw::Map { hash: true, entries: Vec::new() };
                if let Some(Raw::Map { entries, .. }) = old.get("properties") {
                    merged.put("properties", Raw::Map { hash: true, entries: entries.clone() });
                }
                if let Some(s) = old.get("subobjects") {
                    merged.put("subobjects", s.clone());
                }
                xcontent_merge(None, &mut merged, new)?;
                return Ok(Some(merged));
            }
            return Ok(Some(new.clone()));
        }
        return Ok(None);
    }
    if key == "required" && parent == Some("_routing") && !same_boxed_value(old, new) {
        return Err(EsException::new("mapper_parsing_exception", "contradicting `_routing.required` settings", 400));
    }
    // the new value; a null one (Java null) leaves the base's in place
    if matches!(new, Raw::Leaf(Value::Null)) {
        return Ok(None);
    }
    Ok(Some(new.clone()))
}

/// `oldValue != newValue` on boxed values: Booleans and small Integers are
/// cached instances, any other two values are different objects.
fn same_boxed_value(a: &Raw, b: &Raw) -> bool {
    match (a, b) {
        (Raw::Leaf(Value::Bool(x)), Raw::Leaf(Value::Bool(y))) => x == y,
        (Raw::Leaf(Value::Number(x)), Raw::Leaf(Value::Number(y))) => {
            matches!((x.as_i64(), y.as_i64()), (Some(p), Some(q)) if p == q && (-128..=127).contains(&p))
        }
        _ => false,
    }
}

/// RawFieldMappingMerge.shouldMergeFieldMappings: both object or nested
fn should_merge_field_mappings(a: &Raw, b: &Raw) -> bool {
    let type_of = |m: &Raw| -> Option<String> {
        match m.get("type") {
            Some(Raw::Leaf(Value::String(s))) => Some(s.clone()),
            _ if m.get("properties").is_some_and(|p| !matches!(p, Raw::Leaf(Value::Null))) => Some("object".into()),
            _ => None,
        }
    };
    match (type_of(a), type_of(b)) {
        (Some(x), Some(y)) => matches!(x.as_str(), "object" | "nested") && matches!(y.as_str(), "object" | "nested"),
        _ => false,
    }
}

// ---------------------------------------------------------------- actions

impl IndicesService {
    /// The stored composable index templates, in the map's order.
    pub fn index_templates(&self) -> Vec<(String, SmileValue)> {
        self.gateway.lock().unwrap().index_templates()
    }

    /// The default project's component and composable index templates,
    /// parsed, each in its map's order.
    pub fn templates(&self) -> Templates {
        self.gateway.lock().unwrap().templates()
    }

    fn template_checks_inputs(&self, gateway: &GatewayState) -> Result<DataStreams, EsException> {
        gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))
    }

    /// MetadataIndexTemplateService.putIndexTemplateV2 for a parsed
    /// template whose settings and mappings are normalized (`raw_settings`:
    /// its settings as the request gave them).
    pub fn put_index_template(
        &self,
        name: &str,
        create: bool,
        template: ComposableIndexTemplate,
        raw_settings: Option<&TemplateSettings>,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        let templates = gateway.templates();
        validate_v2_request(&templates, name, &template, raw_settings)?;
        let streams = self.template_checks_inputs(&gateway)?;
        let taken = |n: &str| self.name_taken(n, &streams);
        let legacy = gateway.legacy_template_patterns();
        let deprecated_pipelines = gateway.deprecated_pipeline_ids();
        let checks = TemplateChecks {
            name_taken: &taken,
            validate_filter,
            resolve_alias_name,
            data_streams: &streams,
            legacy: &legacy,
            deprecated_pipelines: &deprecated_pipelines,
            global_retention: self.cluster_settings().global_retention(false),
            failures_global_retention: self.cluster_settings().global_retention(true),
        };
        let Some(t) = add_index_template_v2(&templates, create, name, template, &checks)? else { return Ok(()) };
        gateway.put_template_entry(INDEX_TEMPLATE_CUSTOM, name, t.to_gateway())?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }

    /// MetadataIndexTemplateService.removeIndexTemplateV2: one name or
    /// pattern (Regex.simpleMatch), or several exact names that must all
    /// exist.
    pub fn delete_index_templates(&self, names: &[String]) -> Result<(), EsException> {
        let mut gateway = self.gateway.task();
        let templates = gateway.templates();
        let mut template_names = JavaHashSet::new();
        if names.len() > 1 {
            let mut missing: Vec<String> = Vec::new();
            for n in names {
                if templates.index_template(n).is_some() {
                    template_names.insert(n);
                } else if !missing.contains(n) {
                    missing.push(n.clone());
                }
            }
            if !missing.is_empty() {
                return Err(index_template_missing(&missing.join(",")));
            }
        } else {
            for (t, _) in &templates.index {
                if glob_match(&names[0], t) {
                    template_names.insert(t);
                }
            }
            if template_names.is_empty() {
                if names[0] == "*" {
                    return Ok(());
                }
                return Err(index_template_missing(&names[0]));
            }
        }
        let removing: Vec<String> = template_names.iter().map(str::to_string).collect();
        let streams = self.template_checks_inputs(&gateway)?;
        let using = data_streams_exclusively_using(&templates, &removing, &streams)?;
        if !using.is_empty() {
            let mut sorted_names = removing.clone();
            sorted_names.sort();
            return Err(EsException::illegal_argument(format!(
                "unable to remove composable templates {} as they are in use by a data streams {}",
                list_string(&sorted_names),
                list_string(&using)
            )));
        }
        gateway.remove_template_entries(INDEX_TEMPLATE_CUSTOM, &removing)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }

    /// The composable index templates using a component template are
    /// checked again with the component template replaced; the first
    /// failure is reported, the others suppressed by it
    /// (MetadataIndexTemplateService.addComponentTemplate).
    pub(crate) fn validate_component_users(
        &self,
        gateway: &GatewayState,
        name: &str,
        component: &ComponentTemplate,
        users: &[(String, ComposableIndexTemplate)],
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<(), EsException> {
        if users.is_empty() {
            return Ok(());
        }
        let with_component = gateway.templates().with_component(name, component.clone());
        let streams = self.template_checks_inputs(gateway)?;
        let taken = |n: &str| self.name_taken(n, &streams);
        let legacy = gateway.legacy_template_patterns();
        let deprecated_pipelines = gateway.deprecated_pipeline_ids();
        let checks = TemplateChecks {
            name_taken: &taken,
            validate_filter,
            resolve_alias_name,
            data_streams: &streams,
            legacy: &legacy,
            deprecated_pipelines: &deprecated_pipelines,
            global_retention: self.cluster_settings().global_retention(false),
            failures_global_retention: self.cluster_settings().global_retention(true),
        };
        let mut failure: Option<EsException> = None;
        for (user, t) in users {
            if let Err(e) = validate_index_template_v2(&with_component, user, t, &checks) {
                if e.error_type == "feature_not_supported" {
                    return Err(e);
                }
                match failure.as_mut() {
                    None => {
                        failure = Some(
                            EsException::illegal_argument(format!(
                                "updating component template [{name}] results in invalid composable template [{user}] after templates are merged"
                            ))
                            .with_cause(e),
                        )
                    }
                    Some(f) => f.suppressed.push(e),
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

}

// ------------------------------------------------------ index creation

/// What MetadataCreateIndexService.applyCreateIndexRequest applies to a new
/// index: the composable template findV2Template picks, else the legacy
/// templates findV1Templates matches, else none.
pub(crate) enum CreationTemplates {
    None,
    Composable { name: String, template: ComposableIndexTemplate, templates: Templates },
    /// the legacy templates matching, highest order first (never empty)
    Legacy(Vec<(String, IndexTemplateMetadata)>),
}

impl CreationTemplates {
    /// the composable template, for AutoCreateAction and AutoCreateIndex
    pub(crate) fn composable(&self) -> Option<(&str, &ComposableIndexTemplate)> {
        match self {
            CreationTemplates::Composable { name, template, .. } => Some((name, template)),
            _ => None,
        }
    }

    /// The templates' settings aggregateIndexSettings starts from
    /// (resolveSettings), none without templates.
    /// ProjectMetadata.retrieveIndexModeFromTemplate: the index mode the
    /// composable template's resolved settings give, as written.
    pub(crate) fn composable_index_mode(&self) -> Result<Option<String>, EsException> {
        match self {
            CreationTemplates::Composable { template, templates, .. } => {
                Ok(match resolve_settings(template, templates)?.get(crate::settings::INDEX_MODE) {
                    Some(Some(v)) => Some(setting_value_text(v)),
                    _ => None,
                })
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn settings(&self) -> Result<Option<TemplateSettings>, EsException> {
        match self {
            CreationTemplates::None => Ok(None),
            CreationTemplates::Composable { template, templates, .. } => resolve_settings(template, templates).map(Some),
            CreationTemplates::Legacy(list) => Ok(Some(resolve_v1_settings(list))),
        }
    }

    /// The mapping sources MapperService merges for the new index: the
    /// composable template's and the request's (collectV2Mappings), or the
    /// request's with the legacy templates' merged in (parseV1Mappings).
    pub(crate) fn mapping_sources(&self, index: &str, request: Option<&Value>) -> Result<Vec<Vec<u8>>, EsException> {
        match self {
            CreationTemplates::None => Ok(request.map(|r| serde_json::to_vec(r).expect("JSON serializes")).into_iter().collect()),
            CreationTemplates::Composable { template, templates, .. } => creation_mappings(template, templates, index, request),
            CreationTemplates::Legacy(list) => Ok(v1_mapping_sources(request, list)),
        }
    }

    /// The templates' alias maps resolveAndValidateAliases takes after the
    /// request's (resolveAliases).
    pub(crate) fn alias_maps(&self) -> Result<Vec<Vec<(String, AliasMetadata)>>, EsException> {
        match self {
            CreationTemplates::None => Ok(Vec::new()),
            CreationTemplates::Composable { template, templates, .. } => resolve_aliases(template, templates),
            CreationTemplates::Legacy(list) => Ok(resolve_v1_aliases(list)),
        }
    }
}

/// The templates a new index of this name (date math resolved, not hidden:
/// index.hidden is not a setting this node creates indices with) takes.
pub(crate) fn creation_templates(gateway: &GatewayState, index: &str) -> Result<CreationTemplates, EsException> {
    let templates = gateway.templates();
    if let Some(name) = find_v2_template(&templates, &templates.index, index, false)? {
        let template = templates.index_template(&name).expect("the winner is a template").clone();
        return Ok(CreationTemplates::Composable { name, template, templates });
    }
    let legacy = find_v1_templates(gateway, index)?;
    Ok(if legacy.is_empty() { CreationTemplates::None } else { CreationTemplates::Legacy(legacy) })
}

/// MetadataCreateIndexService.applyCreateIndexRequestWithV2Template(name):
/// a data stream template creates data streams only.
pub(crate) fn check_not_data_stream_template(index: &str, name: &str, t: &ComposableIndexTemplate) -> Result<(), EsException> {
    if t.data_stream.is_some() {
        return Err(EsException::illegal_argument(format!(
            "cannot create index with name [{index}], because it matches with template [{name}] that creates data streams only, use create data stream api instead"
        )));
    }
    Ok(())
}

/// aggregateIndexSettings without index setting providers (they provide
/// settings for data streams and index modes only): the template's
/// settings, an explicit null among them dropped (IndexSettingProviders
/// .AdditionalSettings.applyTo keeps the nulls of the request only), then
/// the request's settings, nulls included, over them.
pub(crate) fn aggregate_settings(template: &TemplateSettings, request: &BTreeMap<String, SettingRaw>) -> BTreeMap<String, SettingRaw> {
    let mut out: BTreeMap<String, SettingRaw> = template
        .iter()
        .filter_map(|(k, v)| {
            let v = match v.as_ref()? {
                SettingValue::Str(s) => SettingRaw::Str(s.clone()),
                SettingValue::List(l) => SettingRaw::List(l.clone()),
            };
            Some((k.clone(), v))
        })
        .collect();
    out.extend(request.iter().map(|(k, v)| (k.clone(), v.clone())));
    out
}

/// MetadataCreateIndexService.collectV2Mappings: the template's mappings in
/// order (with the data stream mappings for a data stream's backing
/// index), then the request's when it holds any.
pub(crate) fn creation_mappings(
    t: &ComposableIndexTemplate,
    templates: &Templates,
    index: &str,
    request: Option<&Value>,
) -> Result<Vec<Vec<u8>>, EsException> {
    let mut sources = collect_mappings(t, templates, index)?;
    if let Some(def) = request.filter(|d| d.as_object().is_some_and(|m| !m.is_empty())) {
        sources.push(serde_json::to_vec(def).expect("JSON serializes"));
    }
    Ok(sources)
}

/// resolveAndValidateAliases for the templates' aliases, after the
/// request's: an alias of a name the request gave (date math resolved) or
/// of a key already taken is skipped, `{index}` becomes the index name,
/// each is validated for the index and its filter parsed against it. The
/// aliases to add, in order.
pub(crate) fn resolve_template_aliases(
    index: &str,
    request_aliases: &[String],
    alias_maps: &[Vec<(String, AliasMetadata)>],
    resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    validate: &mut dyn FnMut(&str, &AliasMetadata) -> Result<(), EsException>,
) -> Result<Vec<(String, AliasMetadata)>, EsException> {
    // templatesAliases: keyed by the resolved names, looked up by the keys
    let mut taken: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for map in alias_maps {
        for (key, meta) in map {
            let resolved = resolve_alias_name(key)?;
            if request_aliases.contains(&resolved) || taken.contains(key) {
                continue;
            }
            let alias = if resolved.contains("{index}") { resolved.replace("{index}", index) } else { resolved };
            // system aliases are made hidden there; refused here as the
            // request's are
            check_not_system_name(&alias)?;
            validate(&alias, meta)?;
            taken.push(alias.clone());
            out.push((alias, meta.clone()));
        }
    }
    Ok(out)
}

/// IndexNotFoundException(String index), the form shouldAutoCreate throws
/// with a message as the index.
pub fn index_not_found_named(what: &str) -> EsException {
    EsException::new("index_not_found_exception", format!("no such index [{what}]"), 404).with_index(what, "_na_")
}

/// AbstractCollection.toString of a template's patterns
pub fn patterns_string(t: &ComposableIndexTemplate) -> String {
    list_string(&t.index_patterns)
}

/// The composable index templates composed of a component template, as
/// addComponentTemplate collects them (Collectors.toMap: a HashMap filled in
/// the index templates map's order).
pub(crate) fn component_users(gateway: &GatewayState, name: &str) -> Vec<(String, ComposableIndexTemplate)> {
    let using: Vec<(String, ComposableIndexTemplate)> =
        gateway.templates().index.into_iter().filter(|(_, t)| t.composed_of.iter().any(|c| c == name)).collect();
    let keys: Vec<&str> = using.iter().map(|e| e.0.as_str()).collect();
    hash_map_order(&keys).into_iter().map(|i| using[i].clone()).collect()
}

/// addComponentTemplate: an update setting index.hidden may not reach a
/// global template.
pub(crate) fn check_global_users_hidden(
    name: &str,
    create: bool,
    component: &ComponentTemplate,
    users: &[(String, ComposableIndexTemplate)],
) -> Result<(), EsException> {
    if !create && component.template.settings.as_ref().is_some_and(|s| s.contains_key(INDEX_HIDDEN)) {
        let global: Vec<String> = users.iter().filter(|e| e.1.index_patterns.iter().any(|p| p == "*")).map(|e| e.0.clone()).collect();
        if !global.is_empty() {
            return Err(EsException::illegal_argument(format!(
                "cannot update component template [{name}] because the following global templates would resolve to specifying the [{INDEX_HIDDEN}] setting: [{}]",
                global.join(",")
            )));
        }
    }
    Ok(())
}

/// MetadataIndexTemplateService.dataStreamsExclusivelyUsingTemplates: the
/// data streams (sorted, as printed from a TreeSet) that no template other
/// than the given ones could serve.
fn data_streams_exclusively_using(templates: &Templates, names: &[String], streams: &DataStreams) -> Result<Vec<String>, EsException> {
    let patterns: Vec<&String> = names.iter().filter_map(|n| templates.index_template(n)).flat_map(|t| t.index_patterns.iter()).collect();
    let mut out = Vec::new();
    for ds in &streams.streams {
        if !patterns.iter().any(|p| glob_match(p, &ds.name)) {
            continue;
        }
        let candidates = find_v2_candidates(&templates.index, &ds.name, ds.hidden);
        if candidates.is_empty() {
            return Err(EsException {
                status: 500,
                ..EsException::java("illegal_state_exception", format!("Data stream {} did not match any composable index templates.", ds.name))
            });
        }
        let mut other_usable = false;
        for (n, t) in candidates.iter().map(|e| (&e.0, &e.1)) {
            if !names.contains(n) && !is_global_and_has_index_hidden(t, templates)? {
                other_usable = true;
                break;
            }
        }
        if !other_usable {
            out.push(ds.name.clone());
        }
    }
    out.sort();
    Ok(out)
}

fn publish_failed(e: crate::engine::BoxErr) -> EsException {
    EsException::internal(format!("failed to publish the cluster state: {e}"))
}

#[cfg(test)]
mod tests {
    fn compose_mappings_for_test(sources: &[Vec<u8>]) -> Result<Option<Mapping>, EsException> {
        compose_mappings(sources, &es_data::analysis::IndexAnalyzers::none(), None, false)
    }

    use super::*;

    fn pats(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn patterns_overlap_as_automata_intersect() {
        let o = |a: &[&str], b: &[&str]| patterns_overlap(&pats(a), &pats(b)).unwrap();
        assert!(o(&["zz-it-o*"], &["zz-it-o1*", "zz-it-q"]));
        assert!(!o(&["zz-it-a*"], &["zz-it-b*"]));
        assert!(o(&["*-logs"], &["app-*"]));
        assert!(!o(&["a*b"], &["c*"]));
        assert!(o(&["a*b"], &["*ab*"]));
        assert!(o(&["abc"], &["a*c"]));
        assert!(!o(&["abc"], &["abd"]));
        assert!(o(&["*"], &["x"]));
        assert!(!o(&["a*b*c"], &["a*b*d"]));
        assert!(o(&["a*b*c"], &["a*c"]));
        assert_eq!(patterns_overlap(&[], &pats(&["a"])).unwrap_err().reason, "There must be at least one pattern, zero given");
    }

    #[test]
    fn template_aliases_follow_the_request_and_the_first_template() {
        let routed = |r: &str| AliasMetadata { index_routing: Some(r.into()), ..Default::default() };
        // the index template's map first, then the component templates'
        let maps = vec![
            vec![("a".to_string(), routed("index-template")), ("b".to_string(), routed("index-template"))],
            vec![("a".to_string(), routed("component")), ("c".to_string(), routed("component"))],
        ];
        let mut seen = Vec::new();
        let out = resolve_template_aliases("i", &["b".to_string()], &maps, &|n| Ok(n.to_string()), &mut |n, _| {
            seen.push(n.to_string());
            Ok(())
        })
        .unwrap();
        let names: Vec<(&str, &str)> = out.iter().map(|(n, m)| (n.as_str(), m.index_routing.as_deref().unwrap())).collect();
        assert_eq!(names, [("a", "index-template"), ("c", "component")]);
        assert_eq!(seen, ["a", "c"]);
        // a template's null setting is dropped, the request's kept
        let t = TemplateSettings::from([("index.a".to_string(), None), ("index.b".to_string(), Some(SettingValue::Str("1".into())))]);
        let r = BTreeMap::from([("index.c".to_string(), SettingRaw::Null), ("index.b".to_string(), SettingRaw::Str("2".into()))]);
        let combined = aggregate_settings(&t, &r);
        assert_eq!(combined, BTreeMap::from([("index.b".to_string(), SettingRaw::Str("2".into())), ("index.c".to_string(), SettingRaw::Null)]));
    }

    #[test]
    fn mappings_compose_as_raw_maps() {
        let m = |s: &str| s.as_bytes().to_vec();
        // an object merged into an object keeps both sides' fields
        let composed = compose_mappings_for_test(&[
            m(r#"{"_doc":{"properties":{"o":{"properties":{"x":{"type":"long"}}}}}}"#),
            m(r#"{"properties":{"o":{"properties":{"y":{"type":"keyword"}}}}}"#),
        ])
        .unwrap()
        .unwrap();
        let mut a = Raw::from_json(&serde_json::json!({"_doc": {"properties": {"o": {"properties": {"x": {"type": "long"}}}}}}));
        let b = Raw::from_json(&serde_json::json!({"_doc": {"properties": {"o": {"properties": {"y": {"type": "keyword"}}}}}}));
        xcontent_merge(Some("_doc"), &mut a, &b).unwrap();
        let o = a.to_json()["_doc"]["properties"]["o"]["properties"].clone();
        assert_eq!(o, serde_json::json!({"x": {"type": "long"}, "y": {"type": "keyword"}}));
        drop(composed);
        // a leaf field is replaced whole: its type goes with the rest
        let mut a = Raw::from_json(&serde_json::json!({"_doc": {"properties": {"f": {"type": "keyword", "ignore_above": 5}}}}));
        let b = Raw::from_json(&serde_json::json!({"_doc": {"properties": {"f": {"fields": {"raw": {"type": "keyword"}}}}}}));
        xcontent_merge(Some("_doc"), &mut a, &b).unwrap();
        assert_eq!(a.to_json()["_doc"]["properties"]["f"], serde_json::json!({"fields": {"raw": {"type": "keyword"}}}));
        let e = compose_mappings_for_test(&[m(r#"{"_doc":{"a":1},"b":2}"#)]).unwrap_err();
        assert_eq!(e.reason, "cannot merge a map with multiple roots, one of which is [_doc]");
        assert!(compose_mappings_for_test(&[]).unwrap().is_none());
    }

    #[test]
    fn data_stream_templates_add_the_timestamp_mappings_to_backing_indices() {
        let t = |routing: bool, mappings: &str| ComposableIndexTemplate {
            index_patterns: pats(&["logs-*"]),
            template: Some(Template { mappings: Some(mappings.as_bytes().to_vec()), ..Default::default() }),
            data_stream: Some(DataStreamTemplate { hidden: false, allow_custom_routing: routing }),
            ..Default::default()
        };
        let templates = Templates::default();
        let own = r#"{"_doc":{"properties":{"message":{"type":"text"}}}}"#;
        // a backing index: the default timestamp mapping first, the snippet last
        let sources = collect_mappings(&t(true, own), &templates, ".ds-logs-a-2026.12.25-000001").unwrap();
        assert_eq!(sources.len(), 3);
        let first: Value = serde_json::from_slice(&sources[0]).unwrap();
        assert_eq!(
            first,
            serde_json::json!({"_doc": {"_routing": {"required": true},
                "properties": {"@timestamp": {"type": "date", "ignore_malformed": "false"}}}})
        );
        assert_eq!(sources[1], own.as_bytes());
        assert_eq!(sources[2], DATA_STREAM_MAPPING_SNIPPET);
        let mapping = compose_mappings_for_test(&sources).unwrap().unwrap();
        crate::time_series::validate_timestamp_mapping(&mapping).unwrap();
        // another index name takes the template's mappings only
        assert_eq!(collect_mappings(&t(false, own), &templates, "logs-a").unwrap().len(), 1);
        // a failure store index takes the failure store mapping, not the template's
        let sources = collect_mappings(&t(true, own), &templates, ".fs-logs-a-2026.12.25-000002").unwrap();
        assert_eq!(sources, [failure_store_mapping(), DATA_STREAM_MAPPING_SNIPPET.to_vec()]);
        let mapping = compose_mappings_for_test(&sources).unwrap().unwrap();
        crate::time_series::validate_timestamp_mapping(&mapping).unwrap();
        // a @timestamp of another type fails the timestamp field check
        let keyword = r#"{"_doc":{"properties":{"@timestamp":{"type":"keyword"}}}}"#;
        let sources = collect_mappings(&t(false, keyword), &templates, ".ds-x").unwrap();
        let mapping = compose_mappings_for_test(&sources).unwrap().unwrap();
        assert!(crate::time_series::validate_timestamp_mapping(&mapping).is_err());
    }

    #[test]
    fn data_stream_mappings_merge_over_the_template_mappings() {
        let t = |mappings: Option<&str>| ComposableIndexTemplate {
            index_patterns: pats(&["logs-*"]),
            template: Some(Template { mappings: mappings.map(|m| m.as_bytes().to_vec()), ..Default::default() }),
            ..Default::default()
        };
        let mapping = |t: &ComposableIndexTemplate| -> Value {
            serde_json::from_slice(t.template.as_ref().unwrap().mappings.as_ref().unwrap()).unwrap()
        };
        let own = r#"{"_doc":{"properties":{"a":{"type":"keyword"},"b":{"type":"keyword"}}}}"#;
        // the _doc root is taken off, maps merge, other values replace
        let merged = merge_mappings(&t(Some(own)), br#"{"properties":{"a":{"type":"text"},"c":{"type":"text"}}}"#).unwrap();
        assert_eq!(
            mapping(&merged),
            serde_json::json!({"properties": {"a": {"type": "text"}, "b": {"type": "keyword"}, "c": {"type": "text"}}})
        );
        // Mapping.EMPTY's source leaves a template with mappings as it is
        assert_eq!(merge_mappings(&t(Some(own)), br#"{"_doc":{}}"#).unwrap().template.unwrap().mappings.unwrap(), own.as_bytes());
        // without mappings of its own the template takes the data stream's
        assert_eq!(mapping(&merge_mappings(&t(None), b"{}").unwrap()), serde_json::json!({}));
        // nothing left is EMPTY_MAPPINGS
        assert_eq!(merge_mappings(&t(Some(r#"{"_doc":{}}"#)), b"{}").unwrap().template.unwrap().mappings.unwrap(), b"{}");
    }

    #[test]
    fn data_stream_providers_follow_the_template_index_mode() {
        let settings = |kv: &[(&str, &str)]| -> TemplateSettings {
            kv.iter().map(|(k, v)| (k.to_string(), Some(SettingValue::Str(v.to_string())))).collect()
        };
        let mapping = br#"{"_doc":{"properties":{"@timestamp":{"type":"date"},"host":{"type":"keyword","time_series_dimension":true}}}}"#;
        let mappings = vec![mapping.to_vec()];
        let inputs = ProviderInputs {
            index: ".ds-t-2023.11.14-000001",
            existing: crate::time_series_provider::ExistingDataStream::None,
            // 2023-11-14T22:13:20.123Z
            resolved_at_ms: 1_700_000_000_123,
            mappings: &mappings,
        };
        let providers = |s: &TemplateSettings| data_stream_providers(s, &inputs);
        assert!(providers(&settings(&[])).unwrap().is_empty());
        let lookup = providers(&settings(&[("index.mode", "lookup")])).unwrap();
        assert_eq!(lookup.get("index.number_of_shards"), Some(&Some(SettingValue::Str("1".into()))));
        // the first time series index: two hours back, nine minutes ahead,
        // to the second; the dimensions found in the mappings
        let ts = providers(&settings(&[("index.mode", "time_series")])).unwrap();
        let text = |m: &TemplateSettings, k: &str| m.get(k).cloned().flatten();
        assert_eq!(text(&ts, "index.time_series.start_time"), Some(SettingValue::Str("2023-11-14T20:13:20.000Z".into())));
        assert_eq!(text(&ts, "index.time_series.end_time"), Some(SettingValue::Str("2023-11-14T22:22:20.000Z".into())));
        assert_eq!(text(&ts, "index.dimensions"), Some(SettingValue::List(vec!["host".into()])));
        for key in ["index.disable_sequence_numbers", "index.mapping.synthetic_id", "index.mapping.combine_dynamic_updates"] {
            assert_eq!(text(&ts, key), Some(SettingValue::Str("true".into())), "{key}");
        }
        // a routing path given, or the strategy off
        let given = providers(&settings(&[("index.mode", "time_series"), ("index.routing_path", "host")])).unwrap();
        assert!(given.get("index.dimensions").is_none() && given.get("index.routing_path").is_none());
        let off = providers(&settings(&[("index.mode", "time_series"), ("index.dimensions_tsid_strategy_enabled", "false")])).unwrap();
        assert_eq!(text(&off, "index.routing_path"), Some(SettingValue::List(vec!["host".into()])));
        // a later index starts where the write index ends
        let later = ProviderInputs {
            existing: crate::time_series_provider::ExistingDataStream::TimeSeries {
                write_index: ".ds-t-2023.11.14-000001".into(),
                end_ms: Some(1_700_003_000_000),
            },
            ..inputs
        };
        let next = data_stream_providers(&settings(&[("index.mode", "time_series"), ("index.look_ahead_time", "1h")]), &later).unwrap();
        assert_eq!(text(&next, "index.time_series.start_time"), Some(SettingValue::Str("2023-11-14T23:03:20.000Z".into())));
        assert_eq!(text(&next, "index.time_series.end_time"), Some(SettingValue::Str("2023-11-15T00:03:20.000Z".into())));
        let missing = ProviderInputs {
            existing: crate::time_series_provider::ExistingDataStream::TimeSeries { write_index: "w".into(), end_ms: None },
            ..later
        };
        let e = data_stream_providers(&settings(&[("index.mode", "time_series")]), &missing).unwrap_err();
        assert_eq!(e.reason, "backing index [w] in tsdb mode doesn't have the [index.time_series.end_time] index setting");
        // a strictly columnar data stream drops sequence numbers unless given
        let columnar = providers(&settings(&[("index.mode", "columnar")])).unwrap();
        assert_eq!(columnar.get("index.disable_sequence_numbers"), Some(&Some(SettingValue::Str("true".into()))));
        let given = providers(&settings(&[("index.mode", "columnar"), ("index.disable_sequence_numbers", "false")]));
        assert!(given.unwrap().get("index.disable_sequence_numbers").is_none());
        // the vectordb modes: forced exclusion, the others unless given
        let v = index_mode_provider(&settings(&[("index.mode", "vectordb_document"), ("index.merge.scheduler.auto_throttle", "true")])).unwrap();
        assert_eq!(v.get("index.mapping.exclude_source_vectors"), Some(&Some(SettingValue::Str("true".into()))));
        assert_eq!(v.get("index.merge.intra_merge_parallelism_enabled"), Some(&Some(SettingValue::Str("true".into()))));
        assert!(v.get("index.merge.scheduler.auto_throttle").is_none());
        assert_eq!(
            v.get("index.store.preload"),
            Some(&Some(SettingValue::List(["vex", "veq", "veb", "cenivf"].map(String::from).to_vec())))
        );
        let e = index_mode_provider(&settings(&[("index.mode", "vectordb_columnar"), ("index.mapping.exclude_source_vectors", "false")]));
        assert_eq!(
            e.unwrap_err().reason,
            "[index.mapping.exclude_source_vectors] cannot be set to [false] when [index.mode=vectordb_columnar]"
        );
    }
}
