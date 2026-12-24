// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/IndexTemplateMetadata.java (fields, equals, mappings(),
//     Builder.toXContentWithTypes, toInnerXContent, reduceEmptyMapping, fromXContent)
//   cluster/metadata/ProjectMetadata.java (the "templates" map: Builder.put(IndexTemplateMetadata),
//     removeTemplate, toXContentChunked and fromXContent of "templates")
//   cluster/metadata/MetadataIndexTemplateService.java (putTemplate, innerPutTemplate,
//     removeTemplates, findV1Templates, resolveSettings(List), resolveAliases(List))
//   cluster/metadata/MetadataCreateIndexService.java (parseV1Mappings)
//   action/admin/indices/template/put/TransportPutIndexTemplateAction.java (masterOperation)
//   common/xcontent/XContentHelper.java (mergeDefaults: merge without a custom merge)
//   index/mapper/MapperService.java (parseMapping)
//
// Legacy index templates: the default project's "templates", a map of
// name to IndexTemplateMetadata written in the global metadata document as
// {name: {order, version, index_patterns, settings, mappings, aliases}},
// the mapping under its type (`_doc`), an empty one written as `{}`.
//
// The map is an HPPC ObjectObjectHashMap, whose iteration order (what the
// gateway document and the get API list, and the order findV1Templates
// meets templates of equal `order` in) follows HPPC's hashing; this node
// keeps the templates in name order (DIVERGENCES D-0017). A template's
// aliases are a Map.copyOf, iterated in an order salted per JVM start; this
// node keeps them in name order (DIVERGENCES D-0018).
//
// A new index that no composable template matches takes the legacy
// templates matching its name, highest `order` first: their settings
// applied from the last to the first (so the first wins), their mappings
// merged into the request's with mergeDefaults (what is set first is
// kept), the request's aliases then each template's (indices.rs runs the
// creation).

use core_codec_lucene::java_hash::hash_map_order;
use es_codec::index_metadata::{AliasMetadata, SettingValue};
use es_codec::settings_tree::{flatten, structured};
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;
use serde_json::{Map, Value};

use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::glob::glob_match;
use crate::index_templates::{find_conflicting_v2, index_template_missing};
use crate::indices::IndicesService;
use crate::templates::{
    java_hash_ordered, validate, validate_template, validate_template_settings, write_settings_node, Template, TemplateSettings,
    Unmodelled, INDEX_HIDDEN,
};

/// The project field holding the legacy templates.
const TEMPLATES_FIELD: &str = "templates";

/// IndexTemplateMetadata
#[derive(Clone, Debug, Default)]
pub struct IndexTemplateMetadata {
    pub order: i32,
    pub version: Option<i32>,
    pub patterns: Vec<String>,
    /// flat keys with the `index.` prefix; a null value is kept
    pub settings: TemplateSettings,
    /// the mapping with its type as the single root (`{"_doc": {...}}`),
    /// as CompressedXContent holds it; none when the template has no
    /// mapping
    pub mappings: Option<Value>,
    /// in name order (DIVERGENCES D-0018)
    pub aliases: Vec<(String, AliasMetadata)>,
}

impl PartialEq for IndexTemplateMetadata {
    /// IndexTemplateMetadata.equals: the mappings compare as
    /// CompressedXContent does (by the bytes of their JSON), the aliases as
    /// a map
    fn eq(&self, other: &Self) -> bool {
        let mapping_bytes = |m: &Option<Value>| m.as_ref().map(|v| serde_json::to_vec(v).expect("JSON serializes"));
        self.order == other.order
            && mapping_bytes(&self.mappings) == mapping_bytes(&other.mappings)
            && self.settings == other.settings
            && self.patterns == other.patterns
            && self.aliases.len() == other.aliases.len()
            && self.aliases.iter().all(|a| other.aliases.contains(a))
            && self.version == other.version
    }
}

impl IndexTemplateMetadata {
    /// Builder.toXContentWithTypes with the gateway's parameters (the
    /// template's fields; the caller writes its name).
    pub fn to_gateway(&self) -> SmileValue {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_name("order").int(self.order);
        if let Some(v) = self.version {
            g.field_name("version").int(v);
        }
        g.field_name("index_patterns").start_array();
        for p in &self.patterns {
            g.string(p);
        }
        g.end_array();
        g.field_name("settings").start_object();
        for (k, n) in structured(self.settings.iter().map(|(k, v)| (k, v.as_ref()))) {
            g.field_name(&k);
            write_settings_node(&mut g, &n);
        }
        g.end_object();
        g.field_name("mappings");
        match &self.mappings {
            Some(m) => {
                g.json(&reduce_empty_mapping(m));
            }
            None => {
                g.start_object().end_object();
            }
        }
        g.field_name("aliases").start_object();
        for (name, a) in &self.aliases {
            a.to_xcontent(name, &mut g);
        }
        g.end_object();
        g.end_object();
        smile::decode_tree(&g.finish()).expect("generated smile decodes")
    }

    /// Builder.fromXContent over a stored template: settings get the
    /// `index.` prefix, a mapping is kept under its type (an empty
    /// `mappings` object is no mapping), value fields other than order and
    /// version are ignored; an object field it does not know is a parse
    /// failure there, recorded here.
    pub fn from_gateway(v: &SmileValue) -> Result<IndexTemplateMetadata, Unmodelled> {
        let SmileValue::Object(fields) = v else { return Err(Unmodelled("template".into())) };
        let mut t = IndexTemplateMetadata::default();
        for (k, x) in fields {
            match (k.as_str(), x) {
                ("settings", SmileValue::Object(_)) => {
                    let flat = flatten(&x.to_json()).ok_or_else(|| Unmodelled("settings".into()))?;
                    t.settings = normalize_prefix(flat);
                }
                ("mappings", SmileValue::Object(types)) => {
                    // putMapping(type, {type: mapOrdered()}); mappings() is
                    // the first one
                    if let Some((ty, m)) = types.iter().find(|(_, m)| matches!(m, SmileValue::Object(_))) {
                        if t.mappings.is_none() {
                            t.mappings = Some(Value::Object(Map::from_iter([(ty.clone(), m.to_json())])));
                        }
                    }
                }
                ("mappings", SmileValue::Array(items)) => {
                    for item in items {
                        if let Value::Object(m) = item.to_json() {
                            if m.len() == 1 && t.mappings.is_none() {
                                t.mappings = Some(Value::Object(m));
                            }
                        }
                    }
                }
                ("aliases", SmileValue::Object(entries)) => {
                    let mut parsed = entries
                        .iter()
                        .map(|(name, a)| AliasMetadata::from_value(name, &a.to_json()).map(|m| (name.clone(), m)))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| Unmodelled("aliases".into()))?;
                    parsed.sort_by(|a, b| a.0.cmp(&b.0));
                    t.aliases = parsed;
                }
                ("index_patterns", SmileValue::Array(items)) => {
                    t.patterns = items.iter().map(|p| p.as_str().map(str::to_string).unwrap_or_else(|| p.to_json().to_string())).collect();
                }
                ("order", _) => t.order = x.as_i64().unwrap_or(0) as i32,
                ("version", _) => t.version = x.as_i64().map(|v| v as i32),
                (other, SmileValue::Object(_)) => return Err(Unmodelled(other.to_string())),
                _ => {}
            }
        }
        Ok(t)
    }

    /// IndexMetadata.INDEX_HIDDEN_SETTING.get(settings) when it exists
    /// (Booleans.parseBoolean; a null reads as the default, false)
    fn hidden(&self) -> Result<Option<bool>, EsException> {
        let text = match self.settings.get(INDEX_HIDDEN) {
            None => return Ok(None),
            Some(None) => return Ok(Some(false)),
            Some(Some(SettingValue::Str(s))) => s.clone(),
            Some(Some(SettingValue::List(l))) => format!("[{}]", l.join(", ")),
        };
        match text.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            other => Err(EsException::illegal_argument(format!("Failed to parse value [{other}] as only [true] or [false] are allowed."))),
        }
    }
}

/// Builder.reduceEmptyMapping: a single empty `_doc` is written as `{}`
fn reduce_empty_mapping(m: &Value) -> Value {
    match m {
        Value::Object(o) if o.len() == 1 && o.get("_doc").is_some_and(|d| d.as_object().is_some_and(Map::is_empty)) => {
            Value::Object(Map::new())
        }
        other => other.clone(),
    }
}

/// Settings.Builder.normalizePrefix("index.")
fn normalize_prefix(flat: TemplateSettings) -> TemplateSettings {
    flat.into_iter().map(|(k, v)| if k.starts_with("index.") { (k, v) } else { (format!("index.{k}"), v) }).collect()
}

/// AbstractCollection.toString
fn list_string(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

// ---------------------------------------------------------------- storage

impl GatewayState {
    /// ProjectMetadata.templates(), as stored, in the stored order.
    pub fn legacy_templates(&self) -> Vec<(String, SmileValue)> {
        match self.project().and_then(|p| p.get(TEMPLATES_FIELD)) {
            Some(SmileValue::Object(entries)) => entries.clone(),
            _ => Vec::new(),
        }
    }

    /// The stored legacy templates, parsed.
    pub fn parsed_legacy_templates(&self) -> Vec<(String, Result<IndexTemplateMetadata, Unmodelled>)> {
        self.legacy_templates().into_iter().map(|(k, v)| (k, IndexTemplateMetadata::from_gateway(&v))).collect()
    }

    /// The stored legacy templates' patterns, in the stored order.
    pub fn legacy_template_patterns(&self) -> Vec<(String, Vec<String>)> {
        self.parsed_legacy_templates().into_iter().filter_map(|(k, t)| t.ok().map(|t| (k, t.patterns))).collect()
    }

    /// The legacy templates written back in name order (DIVERGENCES D-0017).
    pub(crate) fn store_legacy_templates(&mut self, mut entries: Vec<(String, SmileValue)>) -> Result<(), EsException> {
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        self.set_project_field(TEMPLATES_FIELD, SmileValue::Object(entries)).map_err(|e| EsException::internal(e.to_string()))
    }
}

// ---------------------------------------------------------------- actions

/// A put legacy template request as the transport action receives it.
#[derive(Clone, Debug, Default)]
pub struct PutLegacyTemplate {
    pub name: String,
    pub patterns: Vec<String>,
    pub order: i32,
    pub version: Option<i32>,
    pub create: bool,
    /// flat; the `index.` prefix is put here
    pub settings: TemplateSettings,
    /// `{"_doc": {...}}`, as PutIndexTemplateRequest.mapping builds it
    pub mappings: Option<Value>,
    /// in the order of the request's HashSet<Alias>
    pub aliases: Vec<(String, AliasMetadata)>,
}

impl IndicesService {
    /// The stored legacy templates, in the stored order.
    pub fn legacy_templates(&self) -> Vec<(String, Result<IndexTemplateMetadata, Unmodelled>)> {
        self.gateway.lock().unwrap().parsed_legacy_templates()
    }

    /// TransportPutIndexTemplateAction.masterOperation, then
    /// MetadataIndexTemplateService.putTemplate: the settings validated,
    /// then the request, then (in the cluster state task) the settings and
    /// mapping on a throwaway index, then innerPutTemplate. A template equal
    /// to the stored one changes nothing.
    pub fn put_legacy_template(&self, req: PutLegacyTemplate) -> Result<(), EsException> {
        let settings = normalize_prefix(req.settings);
        validate_template_settings(&settings)?;
        let as_template = Template { settings: Some(settings.clone()), aliases: Some(req.aliases.clone()), ..Default::default() };
        validate(&req.name, &as_template, &req.patterns)?;
        let mapping_bytes = req.mappings.as_ref().map(|m| serde_json::to_vec(m).expect("JSON serializes"));
        let mut gateway = self.gateway.lock().unwrap();
        validate_template(Some(&settings), mapping_bytes.as_deref())?;
        if let Some(m) = &req.mappings {
            es_data::mapping::dynamic_template::warn_duplicate_dynamic_templates(m, &format!("template [{}]", req.name));
        }
        // innerPutTemplate
        let stored = gateway.legacy_templates();
        let existing = stored.iter().find(|(k, _)| *k == req.name).map(|(_, v)| IndexTemplateMetadata::from_gateway(v));
        if req.create && existing.is_some() {
            return Err(EsException::illegal_argument(format!("index_template [{}] already exists", req.name)));
        }
        let existing = match existing {
            Some(Ok(t)) => Some(t),
            Some(Err(u)) => return Err(u.into_legacy_template_exception(&req.name)),
            None => None,
        };
        let unchanged_patterns = existing.as_ref().is_some_and(|e| e.patterns == req.patterns);
        let overlaps = find_conflicting_v2(&gateway.templates().index, &req.name, &req.patterns, false, 0)?;
        if !overlaps.is_empty() {
            let names = overlaps.keys().cloned().collect::<Vec<_>>().join(",");
            let detail = overlaps.iter().map(|(k, v)| format!("{k} => {}", list_string(v))).collect::<Vec<_>>().join(",");
            // an update keeping its patterns, or a match-all template, is
            // only warned about
            if unchanged_patterns || req.patterns.iter().any(|p| p == "*") {
                es_data::header_warning::add_warning(&format!(
                    "legacy template [{}] has index patterns {} matching patterns from existing composable templates [{names}] \
                     with patterns ({detail}); this template [{}] may be ignored in favor of a composable template at index \
                     creation time",
                    req.name,
                    list_string(&req.patterns),
                    req.name
                ));
            } else {
                return Err(EsException::illegal_argument(format!(
                    "legacy template [{}] has index patterns {} matching patterns from existing composable templates [{names}] with patterns ({detail}), use composable templates (/_index_template) instead",
                    req.name,
                    list_string(&req.patterns)
                )));
            }
        }
        let mut aliases = req.aliases;
        aliases.sort_by(|a, b| a.0.cmp(&b.0));
        let template =
            IndexTemplateMetadata { order: req.order, version: req.version, patterns: req.patterns, settings, mappings: req.mappings, aliases };
        if existing.as_ref() == Some(&template) {
            return Ok(());
        }
        let mut entries = stored;
        let value = template.to_gateway();
        match entries.iter_mut().find(|(k, _)| *k == req.name) {
            Some((_, slot)) => *slot = value,
            None => entries.push((req.name.clone(), value)),
        }
        gateway.store_legacy_templates(entries)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(format!("failed to publish the cluster state: {e}")))?;
        Ok(())
    }

    /// MetadataIndexTemplateService.removeTemplates: every template the
    /// pattern matches (Regex.simpleMatch); none is an error unless the
    /// pattern is `*`.
    pub fn delete_legacy_templates(&self, pattern: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let stored = gateway.legacy_templates();
        let (removed, kept): (Vec<_>, Vec<_>) = stored.into_iter().partition(|(k, _)| glob_match(pattern, k));
        if removed.is_empty() {
            if pattern == "*" {
                return Ok(());
            }
            return Err(index_template_missing(pattern));
        }
        gateway.store_legacy_templates(kept)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(format!("failed to publish the cluster state: {e}")))?;
        Ok(())
    }
}

// ------------------------------------------------------ index creation

/// MetadataIndexTemplateService.findV1Templates for an index whose request
/// does not say whether it is hidden (index.hidden is not a setting this
/// node creates indices with): the templates with a pattern matching the
/// name, stably sorted by order, highest first; when the first of them to
/// set index.hidden makes the index hidden, the match-all templates are
/// left out, and that must not change which template sets it.
pub(crate) fn find_v1_templates(gateway: &GatewayState, index: &str) -> Result<Vec<(String, IndexTemplateMetadata)>, EsException> {
    let mut matched: Vec<(String, IndexTemplateMetadata)> = Vec::new();
    for (name, t) in gateway.parsed_legacy_templates() {
        let t = match t {
            Ok(t) => t,
            Err(u) => {
                let patterns: Vec<String> = match gateway.legacy_templates().into_iter().find(|(k, _)| *k == name) {
                    Some((_, SmileValue::Object(f))) => match f.iter().find(|(k, _)| k == "index_patterns") {
                        Some((_, SmileValue::Array(a))) => a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                if patterns.iter().any(|p| glob_match(p, index)) {
                    return Err(u.into_legacy_template_exception(&name));
                }
                continue;
            }
        };
        if t.patterns.iter().any(|p| glob_match(p, index)) {
            matched.push((name, t));
        }
    }
    matched.sort_by_key(|(_, t)| std::cmp::Reverse(t.order));
    let first_hidden = |list: &[(String, IndexTemplateMetadata)]| list.iter().position(|(_, t)| t.settings.contains_key(INDEX_HIDDEN));
    if let Some(i) = first_hidden(&matched) {
        let (name, t) = matched[i].clone();
        if t.hidden()? == Some(true) {
            matched.retain(|(_, t)| !t.patterns.iter().any(|p| p == "*"));
        }
        let after = first_hidden(&matched).map(|j| matched[j].0.clone());
        if after.as_deref() != Some(name.as_str()) {
            return Err(EsException {
                status: 500,
                ..EsException::java(
                    "illegal_state_exception",
                    format!("A global index template [{name}] defined the index hidden setting, which is not allowed"),
                )
            });
        }
    }
    Ok(matched)
}

/// MetadataIndexTemplateService.resolveSettings(List): applied from the
/// last template to the first, nulls included.
pub(crate) fn resolve_v1_settings(templates: &[(String, IndexTemplateMetadata)]) -> TemplateSettings {
    let mut out = TemplateSettings::new();
    for (_, t) in templates.iter().rev() {
        out.extend(t.settings.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    out
}

/// MetadataIndexTemplateService.resolveAliases(List): each template's
/// aliases as a HashMap (hash order).
pub(crate) fn resolve_v1_aliases(templates: &[(String, IndexTemplateMetadata)]) -> Vec<Vec<(String, AliasMetadata)>> {
    templates
        .iter()
        .map(|(_, t)| {
            let names: Vec<&str> = t.aliases.iter().map(|(n, _)| n.as_str()).collect();
            hash_map_order(&names).into_iter().map(|i| t.aliases[i].clone()).collect()
        })
        .collect()
}

/// MetadataCreateIndexService.parseV1Mappings: the request's mapping (read
/// with XContentParser.map(), a HashMap at every level), the templates'
/// merged into it in order with mergeDefaults, each re-rooted at `_doc`;
/// the merged mapping as the single source MapperService merges, none when
/// it is empty.
pub(crate) fn v1_mapping_sources(request: Option<&Value>, templates: &[(String, IndexTemplateMetadata)]) -> Vec<Vec<u8>> {
    let mut mappings: Option<Map<String, Value>> = request.map(|r| Map::from_iter([("_doc".to_string(), java_hash_ordered(r))]));
    for (_, t) in templates {
        let Some(Value::Object(m)) = t.mappings.as_ref().map(java_hash_ordered) else { continue };
        let Some(inner) = m.into_iter().next().map(|(_, v)| v) else { continue };
        let template_mapping = Map::from_iter([("_doc".to_string(), inner)]);
        match mappings.as_mut() {
            None => mappings = Some(template_mapping),
            Some(base) => merge_defaults(base, &template_mapping),
        }
    }
    match mappings {
        Some(m) => vec![serde_json::to_vec(&java_hash_ordered(&Value::Object(m))).expect("JSON serializes")],
        None => Vec::new(),
    }
}

/// XContentHelper.merge(first, second, null): what the first map lacks is
/// copied over; maps in both are merged recursively; lists in both are
/// merged by key when all their entries are single-key maps (the first
/// list's entries, then the second's new ones), else combined (the second
/// list's values, then the first's not among them); any other value of
/// the first is kept.
pub(crate) fn merge_defaults(first: &mut Map<String, Value>, second: &Map<String, Value>) {
    for (key, incoming) in second {
        let Some(base) = first.get_mut(key) else {
            first.insert(key.clone(), incoming.clone());
            continue;
        };
        match (base, incoming) {
            (Value::Object(b), Value::Object(i)) => merge_defaults(b, i),
            (Value::Array(b), Value::Array(i)) => {
                let maps_of_one = |l: &[Value]| l.iter().all(|v| v.as_object().is_some_and(|m| m.len() == 1));
                if maps_of_one(i) && maps_of_one(b) {
                    // a LinkedHashMap keyed by each entry's single key
                    let mut processed: Vec<(String, Map<String, Value>)> = Vec::new();
                    for v in b.iter() {
                        let m = v.as_object().expect("checked").clone();
                        let k = m.keys().next().expect("one key").clone();
                        match processed.iter_mut().find(|(pk, _)| *pk == k) {
                            Some(slot) => slot.1 = m,
                            None => processed.push((k, m)),
                        }
                    }
                    for v in i {
                        let m = v.as_object().expect("checked");
                        let k = m.keys().next().expect("one key").clone();
                        match processed.iter_mut().find(|(pk, _)| *pk == k) {
                            Some(slot) => merge_defaults(&mut slot.1, m),
                            None => processed.push((k, m.clone())),
                        }
                    }
                    *b = processed.into_iter().map(|(_, m)| Value::Object(m)).collect();
                } else {
                    let mut merged = i.clone();
                    for v in b.iter() {
                        if !merged.contains(v) {
                            merged.push(v.clone());
                        }
                    }
                    *b = merged;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template(order: i32, settings: &[(&str, Option<&str>)], mappings: Option<Value>) -> IndexTemplateMetadata {
        IndexTemplateMetadata {
            order,
            patterns: vec!["x*".into()],
            settings: settings.iter().map(|(k, v)| (k.to_string(), v.map(|v| SettingValue::Str(v.into())))).collect(),
            mappings,
            ..Default::default()
        }
    }

    #[test]
    fn merge_defaults_keeps_what_is_set_first() {
        // probed on Elasticsearch 9.6.0: templates d (order 2) and c (order 1)
        let d = template(
            2,
            &[("index.number_of_shards", Some("3"))],
            Some(json!({"_doc": {"properties": {"b": {"type": "integer"}, "d": {"type": "date"}},
                "dynamic_templates": [{"t2": {"match": "l_*", "mapping": {"type": "long"}}}, {"t1": {"match": "x_*", "mapping": {"type": "text"}}}]}})),
        );
        let c = template(
            1,
            &[("index.number_of_shards", Some("2")), ("index.refresh_interval", Some("7s"))],
            Some(json!({"_doc": {"properties": {"a": {"type": "keyword"}, "b": {"type": "long"}},
                "dynamic_templates": [{"t1": {"match": "s_*", "mapping": {"type": "keyword"}}}]}})),
        );
        let list = vec![("d".to_string(), d), ("c".to_string(), c)];
        let settings = resolve_v1_settings(&list);
        assert_eq!(settings.get("index.number_of_shards"), Some(&Some(SettingValue::Str("3".into()))));
        assert_eq!(settings.get("index.refresh_interval"), Some(&Some(SettingValue::Str("7s".into()))));
        let sources = v1_mapping_sources(None, &list);
        let merged: Value = serde_json::from_slice(&sources[0]).unwrap();
        assert_eq!(merged["_doc"]["properties"]["b"], json!({"type": "integer"}));
        assert_eq!(merged["_doc"]["properties"]["a"], json!({"type": "keyword"}));
        assert_eq!(
            merged["_doc"]["dynamic_templates"],
            json!([{"t2": {"match": "l_*", "mapping": {"type": "long"}}}, {"t1": {"match": "x_*", "mapping": {"type": "text"}}}])
        );
        // the request's mapping beats both
        let sources = v1_mapping_sources(Some(&json!({"properties": {"b": {"type": "keyword"}}})), &list);
        let merged: Value = serde_json::from_slice(&sources[0]).unwrap();
        assert_eq!(merged["_doc"]["properties"]["b"], json!({"type": "keyword"}));
        assert_eq!(merged["_doc"]["properties"]["d"], json!({"type": "date"}));
        // no mapping anywhere: no source
        assert!(v1_mapping_sources(None, &[("e".to_string(), template(0, &[], None))]).is_empty());
    }

    #[test]
    fn lists_of_values_put_the_second_list_first() {
        let mut first = json!({"a": [1, 2]}).as_object().unwrap().clone();
        merge_defaults(&mut first, json!({"a": [2, 3]}).as_object().unwrap());
        assert_eq!(Value::Object(first), json!({"a": [2, 3, 1]}));
    }

    #[test]
    fn a_higher_order_null_unsets_a_lower_order_value() {
        let high = template(2, &[("index.refresh_interval", None)], None);
        let low = template(1, &[("index.refresh_interval", Some("5s"))], None);
        let settings = resolve_v1_settings(&[("h".into(), high), ("l".into(), low)]);
        assert_eq!(settings.get("index.refresh_interval"), Some(&None));
    }

    #[test]
    fn stored_templates_round_trip() {
        let t = IndexTemplateMetadata {
            order: 3,
            version: Some(7),
            patterns: vec!["zz-lti-a*".into()],
            settings: [("index.number_of_shards".to_string(), Some(SettingValue::Str("2".into()))), ("index.refresh_interval".to_string(), None)]
                .into_iter()
                .collect(),
            mappings: Some(json!({"_doc": {"dynamic": "strict"}})),
            aliases: vec![("a1".into(), AliasMetadata::default())],
        };
        let back = IndexTemplateMetadata::from_gateway(&t.to_gateway()).unwrap();
        assert_eq!(back, t);
        // an empty mapping is written as {} and reads back as none
        let empty = IndexTemplateMetadata { mappings: Some(json!({"_doc": {}})), ..t.clone() };
        assert_eq!(IndexTemplateMetadata::from_gateway(&empty.to_gateway()).unwrap().mappings, None);
    }
}
