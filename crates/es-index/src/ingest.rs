// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   ingest/IngestMetadata.java (TYPE, toXContentChunked, fromXContent)
//   ingest/PipelineConfiguration.java (PARSER, toXContent, getVersion,
//     serializedSizeInBytes, writeTo)
//   ingest/IngestService.java (PIPELINE_TASK_EXECUTOR,
//     DeletePipelineClusterStateUpdateTask, validateNotInUse, innerGetPipelines,
//     validatePipelineLimits, isNoOpPipelineUpdate, PutPipelineClusterStateUpdateTask,
//     NOOP_PIPELINE_NAME, Pipelines, resolvePipelinesFromMetadata,
//     resolvePipelinesFromIndexTemplates)
//   ingest/IngestSettings.java (MAX_PIPELINES, MAX_PIPELINE_SIZE, MAX_TOTAL_METADATA_SIZE)
//   ingest/Pipeline.java (CREATED_DATE_MILLIS, MODIFIED_DATE_MILLIS)
//   index/IndexSettings.java (DEFAULT_PIPELINE, FINAL_PIPELINE)
//   common/io/stream/StreamOutput.java (writeGenericValue, writeGenericList, writeMap)
//   common/io/stream/CountingStreamOutput.java (writeString, writeGenericString)
//
// The ingest pipelines of the default project: the "ingest" project custom
// ({"pipeline":[{"id":..,"config":{..}}]}), its put and delete tasks and
// the limits they enforce. A pipeline's config is kept as given (an
// ordered map), with the system's created_date_millis and
// modified_date_millis appended.
//
// IngestMetadata holds its pipelines in a Map.copyOf, whose iteration
// order is salted per JVM start: no order is a contract, and this node
// keeps them in id order (DIVERGENCES D-0078).

use serde_json::{Map, Value};

use es_codec::smile::SmileValue;
use es_codec::smile_gen::SmileGenerator;

use crate::byte_size::ByteSizeValue;
use crate::cluster_settings::ClusterSettings;
use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::glob::glob_match;
use crate::indices::IndicesService;

/// IngestMetadata.TYPE
pub const INGEST_CUSTOM: &str = "ingest";
/// IngestSettings.MAX_PIPELINES (int >= 1, default 10000, Dynamic, NodeScope)
pub const MAX_PIPELINES: &str = "ingest.pipeline.max_pipelines";
pub const DEFAULT_MAX_PIPELINES: i64 = 10_000;
/// IngestSettings.MAX_PIPELINE_SIZE (byte size, default 1mb, Dynamic, NodeScope)
pub const MAX_PIPELINE_SIZE: &str = "ingest.pipeline.max_pipeline_size";
/// IngestSettings.MAX_TOTAL_METADATA_SIZE (byte size, default 25mb, Dynamic, NodeScope)
pub const MAX_TOTAL_METADATA_SIZE: &str = "ingest.pipeline.max_total_metadata_size";
/// Pipeline.CREATED_DATE_MILLIS
pub const CREATED_DATE_MILLIS: &str = "created_date_millis";
/// Pipeline.MODIFIED_DATE_MILLIS
pub const MODIFIED_DATE_MILLIS: &str = "modified_date_millis";
/// IndexSettings.DEFAULT_PIPELINE, IndexSettings.FINAL_PIPELINE
pub const DEFAULT_PIPELINE_SETTING: &str = "index.default_pipeline";
pub const FINAL_PIPELINE_SETTING: &str = "index.final_pipeline";
/// IngestService.NOOP_PIPELINE_NAME: the default of both settings
pub const NOOP_PIPELINE_NAME: &str = "_none";

/// IngestService.Pipelines: the default and final pipelines of a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipelines {
    pub default_pipeline: String,
    pub final_pipeline: String,
}

impl Pipelines {
    /// Pipelines.NO_PIPELINES_DEFINED
    pub fn none() -> Pipelines {
        Pipelines { default_pipeline: NOOP_PIPELINE_NAME.to_string(), final_pipeline: NOOP_PIPELINE_NAME.to_string() }
    }

    /// IndexSettings.DEFAULT_PIPELINE.get and FINAL_PIPELINE.get over
    /// settings read with `get` (an unset or null setting is "_none").
    pub fn from_settings(get: impl Fn(&str) -> Option<String>) -> Pipelines {
        Pipelines {
            default_pipeline: get(DEFAULT_PIPELINE_SETTING).unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()),
            final_pipeline: get(FINAL_PIPELINE_SETTING).unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()),
        }
    }
}

/// PipelineConfiguration: an id and its config (an ordered map).
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineConfiguration {
    pub id: String,
    pub config: Map<String, Value>,
}

impl PipelineConfiguration {
    /// PipelineConfiguration.getVersion: a number's int value
    /// (Number.intValue), else an IllegalStateException.
    pub fn version(&self) -> Result<Option<i32>, EsException> {
        match self.config.get("version") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => Ok(Some(number_int_value(n))),
            Some(other) => Err(EsException {
                status: 500,
                ..EsException::java("illegal_state_exception", format!("unexpected version type [{}]", java_class(other)))
            }),
        }
    }

    /// PipelineConfiguration.serializedSizeInBytes: the bytes writeTo
    /// writes (the id, then the config as a generic map).
    pub fn serialized_size(&self) -> Result<i64, EsException> {
        serialized_size(&self.id, &self.config)
    }
}

/// Number.intValue of a parsed number: an Integer as is, a Long or a
/// Double narrowed as Java narrows them.
fn number_int_value(n: &serde_json::Number) -> i32 {
    if let Some(i) = n.as_i64() {
        i as i32
    } else if let Some(u) = n.as_u64() {
        u as i32
    } else {
        // (int) of a double: saturating, NaN to 0, as Rust's cast
        n.as_f64().unwrap_or(0.0) as i32
    }
}

/// The class Jackson reads a value as (XContentParser.map()).
pub fn java_class(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "java.lang.String",
        Value::Bool(_) => "java.lang.Boolean",
        Value::Number(n) => match n.as_i64() {
            Some(i) if i32::try_from(i).is_ok() => "java.lang.Integer",
            Some(_) => "java.lang.Long",
            None if n.is_u64() => "java.math.BigInteger",
            None => "java.lang.Double",
        },
        Value::Array(_) => "java.util.ArrayList",
        Value::Object(_) => "java.util.HashMap",
        Value::Null => "null",
    }
}

/// PipelineConfiguration.serializedSizeInBytes(id, config): a
/// CountingStreamOutput's position after writeString(id) and
/// writeGenericMap(config).
pub fn serialized_size(id: &str, config: &Map<String, Value>) -> Result<i64, EsException> {
    let mut size = string_size(id);
    size += map_size(config)?;
    Ok(size)
}

/// StreamOutput.writeVInt
fn vint_size(i: usize) -> i64 {
    let mut i = i as u32;
    let mut n = 1;
    while i & !0x7F != 0 {
        n += 1;
        i >>= 7;
    }
    n
}

/// CountingStreamOutput.writeString: the UTF-16 length as a vint, then
/// one byte per char up to 0x7F, two up to 0x7FF, three above (each half
/// of a surrogate pair counts as a char).
fn string_size(s: &str) -> i64 {
    let mut chars = 0usize;
    let mut bytes = 0i64;
    for c in s.encode_utf16() {
        chars += 1;
        bytes += if c > 0x07FF {
            3
        } else if c > 0x007F {
            2
        } else {
            1
        };
    }
    vint_size(chars) + bytes
}

/// writeGenericValue of a map: its type byte, the size as a vint, then
/// each key and value as generic values.
fn map_size(m: &Map<String, Value>) -> Result<i64, EsException> {
    let mut size = 1 + vint_size(m.len());
    for (k, v) in m {
        size += 1 + string_size(k);
        size += generic_size(v)?;
    }
    Ok(size)
}

/// StreamOutput.writeGenericValue over a value XContentParser.map() read
fn generic_size(v: &Value) -> Result<i64, EsException> {
    Ok(match v {
        // writeGenericNull
        Value::Null => 1,
        Value::Bool(_) => 2,
        Value::String(s) => 1 + string_size(s),
        Value::Number(_) => match java_class(v) {
            "java.lang.Integer" => 5,
            "java.lang.Long" | "java.lang.Double" => 9,
            _ => {
                return Err(EsException::illegal_argument("can not write type [class java.math.BigInteger]"));
            }
        },
        // writeGenericList: GENERIC_LIST_HEADER, then writeCollection
        Value::Array(items) => {
            let mut size = 1 + vint_size(items.len());
            for item in items {
                size += generic_size(item)?;
            }
            size
        }
        Value::Object(m) => map_size(m)?,
    })
}

/// IngestSettings.PipelineLimits: the three limits, read together.
#[derive(Debug, Clone, Copy)]
pub struct PipelineLimits {
    pub max_pipelines: i64,
    pub max_pipeline_size: ByteSizeValue,
    pub max_total_size: ByteSizeValue,
}

impl PipelineLimits {
    /// PipelineLimits.from(clusterSettings)
    pub fn from(settings: &ClusterSettings) -> PipelineLimits {
        PipelineLimits {
            max_pipelines: settings.max_pipelines(),
            max_pipeline_size: settings.max_pipeline_size(),
            max_total_size: settings.max_total_pipeline_metadata_size(),
        }
    }
}

/// IngestService.validatePipelineLimits(pipelineId, newSize,
/// existingPipelines, limits)
pub fn validate_pipeline_limits(
    id: &str,
    new_size: i64,
    existing: &[PipelineConfiguration],
    limits: &PipelineLimits,
) -> Result<(), EsException> {
    let max_size = limits.max_pipeline_size;
    if new_size > max_size.bytes {
        return Err(EsException::illegal_argument(format!(
            "pipeline [{id}] of size [{}] exceeds the maximum allowed size of [{}]; this limit is controlled by the [{MAX_PIPELINE_SIZE}] setting",
            ByteSizeValue::of_bytes(new_size).to_java_string(),
            max_size.to_java_string()
        )));
    }
    let replaced = existing.iter().find(|p| p.id == id);
    if replaced.is_none() && existing.len() as i64 >= limits.max_pipelines {
        return Err(EsException::illegal_argument(format!(
            "could not create pipeline [{id}] because the maximum number of pipelines [{}] would be exceeded; this limit is controlled by the [{MAX_PIPELINES}] setting",
            limits.max_pipelines
        )));
    }
    let replaced_size = match replaced {
        Some(p) => p.serialized_size()?,
        None => 0,
    };
    if new_size <= replaced_size {
        return Ok(());
    }
    let mut total = new_size;
    for p in existing {
        if p.id != id {
            total += p.serialized_size()?;
        }
    }
    if total > limits.max_total_size.bytes {
        return Err(EsException::illegal_argument(format!(
            "could not store pipeline [{id}] because the total size of all ingest pipelines [{}] would exceed the maximum allowed size of [{}]; this limit is controlled by the [{MAX_TOTAL_METADATA_SIZE}] setting",
            ByteSizeValue::of_bytes(total).to_java_string(),
            limits.max_total_size.to_java_string()
        )));
    }
    Ok(())
}

/// IngestService.isNoOpPipelineUpdate: no `if_version`, a stored pipeline
/// of that id, and a config equal to the stored one without its system
/// properties (Map.equals: order does not matter).
pub fn is_no_op_update(stored: Option<&[PipelineConfiguration]>, id: &str, config: &Map<String, Value>, if_version: Option<i32>) -> bool {
    if if_version.is_some() {
        return false;
    }
    let Some(current) = stored.and_then(|s| s.iter().find(|p| p.id == id)) else {
        return false;
    };
    let mut without = current.config.clone();
    without.remove(CREATED_DATE_MILLIS);
    without.remove(MODIFIED_DATE_MILLIS);
    java_map_equals(&without, config)
}

/// Map.equals over parsed values: the same keys with equal values in any
/// order; numbers equal when their boxed classes and values are.
fn java_map_equals(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| java_equals(v, w)))
}

fn java_equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => java_map_equals(x, y),
        // List.equals: element by element, in order
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(v, w)| java_equals(v, w)),
        (Value::Number(x), Value::Number(y)) => {
            // Double.equals compares the bits
            java_class(a) == java_class(b)
                && if java_class(a) == "java.lang.Double" { x.as_f64().map(f64::to_bits) == y.as_f64().map(f64::to_bits) } else { x == y }
        }
        _ => a == b,
    }
}

/// IngestService.innerGetPipelines: all of them for no ids; else for each
/// id in turn the pipelines a pattern (Regex.simpleMatch) matches, or the
/// one of that exact id.
pub fn get_pipelines(stored: &[PipelineConfiguration], ids: &[String]) -> Vec<PipelineConfiguration> {
    if ids.is_empty() {
        return stored.to_vec();
    }
    let mut out = Vec::new();
    for id in ids {
        if crate::glob::is_simple_match_pattern(id) {
            out.extend(stored.iter().filter(|p| glob_match(id, &p.id)).cloned());
        } else if let Some(p) = stored.iter().find(|p| &p.id == id) {
            out.push(p.clone());
        }
    }
    out
}

/// The config as the gateway stores it.
fn smile_of(v: &Value) -> Result<SmileValue, EsException> {
    let mut g = SmileGenerator::new();
    g.json(v);
    es_codec::smile::decode_tree(&g.finish()).map_err(|e| EsException::internal(e.to_string()))
}

impl GatewayState {
    /// The default project's IngestMetadata (None: the custom is absent),
    /// its pipelines in id order.
    pub(crate) fn ingest_pipelines(&self) -> Option<Vec<PipelineConfiguration>> {
        Some(pipelines_of(self.project()?.get(INGEST_CUSTOM)?))
    }

    /// The ids of the pipelines whose configuration holds `deprecated:
    /// true` (Boolean.TRUE.equals of the value).
    pub(crate) fn deprecated_pipeline_ids(&self) -> Vec<String> {
        self.ingest_pipelines()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.config.get("deprecated") == Some(&Value::Bool(true)))
            .map(|p| p.id)
            .collect()
    }

    /// ProjectMetadata.Builder.removeCustom(IngestMetadata.TYPE)
    pub(crate) fn remove_ingest_custom(&mut self) -> Result<(), EsException> {
        if let SmileValue::Object(fields) = self.project_mut().map_err(|e| EsException::internal(e.to_string()))? {
            fields.retain(|(k, _)| k != INGEST_CUSTOM);
        }
        Ok(())
    }

    /// ProjectMetadata.Builder.putCustom(IngestMetadata.TYPE, ...)
    pub(crate) fn set_ingest_pipelines(&mut self, mut pipelines: Vec<PipelineConfiguration>) -> Result<(), EsException> {
        pipelines.sort_by(|a, b| a.id.cmp(&b.id));
        let mut items = Vec::with_capacity(pipelines.len());
        for p in pipelines {
            items.push(SmileValue::Object(vec![
                ("id".to_string(), SmileValue::String(p.id)),
                ("config".to_string(), smile_of(&Value::Object(p.config))?),
            ]));
        }
        let custom = SmileValue::Object(vec![("pipeline".to_string(), SmileValue::Array(items))]);
        self.set_project_custom(INGEST_CUSTOM, custom).map_err(|e| EsException::internal(e.to_string()))
    }
}

/// IngestMetadata.fromXContent over the custom's body
/// (`{"pipeline": [{"id", "config"}]}`): its pipelines, in id order.
pub(crate) fn pipelines_of(custom: &SmileValue) -> Vec<PipelineConfiguration> {
    let mut out = Vec::new();
    if let Some(SmileValue::Array(items)) = custom.get("pipeline") {
        for item in items {
            // PipelineConfiguration.PARSER: lenient, id and config
            let Some(id) = item.get("id").and_then(SmileValue::as_str) else {
                continue;
            };
            let config = match item.get("config").map(SmileValue::to_json) {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            out.push(PipelineConfiguration { id: id.to_string(), config });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// IngestService.validateNotInUse over (index name, its default and
/// final pipeline settings).
fn validate_not_in_use(pipeline: &str, indices: &[(String, Option<String>, Option<String>)]) -> Result<(), EsException> {
    let mut default_indices: Vec<&str> = Vec::new();
    let mut final_indices: Vec<&str> = Vec::new();
    for (name, default_pipeline, final_pipeline) in indices {
        if default_pipeline.as_deref() == Some(pipeline) {
            default_indices.push(name);
        }
        if final_pipeline.as_deref() == Some(pipeline) {
            final_indices.push(name);
        }
    }
    if default_indices.is_empty() && final_indices.is_empty() {
        return Ok(());
    }
    let listed = |v: &mut Vec<&str>| {
        v.sort();
        v.iter().take(3).copied().collect::<Vec<_>>().join(",")
    };
    let mut reason = format!("pipeline [{pipeline}] cannot be deleted because it is ");
    if !default_indices.is_empty() {
        reason.push_str(&format!("the default pipeline for {} index(es) including [{}]", default_indices.len(), listed(&mut default_indices)));
    }
    if !default_indices.is_empty() && !final_indices.is_empty() {
        reason.push_str(" and ");
    }
    if !final_indices.is_empty() {
        reason.push_str(&format!("the final pipeline for {} index(es) including [{}]", final_indices.len(), listed(&mut final_indices)));
    }
    Err(EsException::illegal_argument(reason))
}

/// A template setting's text: None when unset or null.
fn template_setting(settings: &crate::templates::TemplateSettings, key: &str) -> Option<String> {
    match settings.get(key)? {
        Some(es_codec::index_metadata::SettingValue::Str(s)) => Some(s.clone()),
        Some(es_codec::index_metadata::SettingValue::List(l)) => Some(format!("[{}]", l.join(", "))),
        None => None,
    }
}

impl IndicesService {
    /// IngestService.resolvePipelinesFromIndexTemplates for a target that
    /// does not exist: the settings a matching composable template
    /// resolves to, else for each of the default and final pipelines the
    /// first legacy template (highest order first) that sets it.
    pub fn template_pipelines(&self, index: &str) -> Result<Pipelines, EsException> {
        let gateway = self.gateway.lock().unwrap();
        match crate::index_templates::creation_templates(&gateway, index)? {
            crate::index_templates::CreationTemplates::Composable { template, templates, .. } => {
                let settings = crate::index_templates::resolve_settings(&template, &templates)?;
                Ok(Pipelines::from_settings(|k| template_setting(&settings, k)))
            }
            crate::index_templates::CreationTemplates::Legacy(list) => {
                // Setting.exists: the key is present, even with a null
                // value (which reads as the default)
                let mut default_pipeline: Option<String> = None;
                let mut final_pipeline: Option<String> = None;
                for (_, t) in &list {
                    if default_pipeline.is_none() && t.settings.contains_key(DEFAULT_PIPELINE_SETTING) {
                        default_pipeline =
                            Some(template_setting(&t.settings, DEFAULT_PIPELINE_SETTING).unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()));
                    }
                    if final_pipeline.is_none() && t.settings.contains_key(FINAL_PIPELINE_SETTING) {
                        final_pipeline =
                            Some(template_setting(&t.settings, FINAL_PIPELINE_SETTING).unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()));
                    }
                    if default_pipeline.is_some() && final_pipeline.is_some() {
                        break;
                    }
                }
                Ok(Pipelines {
                    default_pipeline: default_pipeline.unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()),
                    final_pipeline: final_pipeline.unwrap_or_else(|| NOOP_PIPELINE_NAME.to_string()),
                })
            }
            crate::index_templates::CreationTemplates::None => Ok(Pipelines::none()),
        }
    }

    /// The default project's pipelines in id order (None: no
    /// IngestMetadata).
    pub fn ingest_pipelines(&self) -> Option<Vec<PipelineConfiguration>> {
        self.gateway.lock().unwrap().ingest_pipelines()
    }

    /// IngestService.PutPipelineClusterStateUpdateTask.execute for a
    /// config that passed validation (`config` as given, ordered), then
    /// the publication of the new state. `now_millis` stands for the
    /// task's InstantSource.
    pub fn put_pipeline(
        &self,
        id: &str,
        mut config: Map<String, Value>,
        if_version: Option<i32>,
        limits: &PipelineLimits,
        now_millis: i64,
    ) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut pipelines = gateway.ingest_pipelines().unwrap_or_default();
        let existing = pipelines.iter().find(|p| p.id == id).cloned();
        if let Some(required) = if_version {
            let Some(existing) = &existing else {
                return Err(EsException::illegal_argument(format!(
                    "version conflict, required version [{required}] for pipeline [{id}] but no pipeline was found"
                )));
            };
            let current = existing.version()?;
            if current != Some(required) {
                return Err(EsException::illegal_argument(format!(
                    "version conflict, required version [{required}] for pipeline [{id}] but current version is [{}]",
                    current.map_or("null".to_string(), |v| v.to_string())
                )));
            }
            // (Integer) newPipelineConfig.get("version")
            let specified = match config.get("version") {
                None | Some(Value::Null) => None,
                Some(v @ Value::Number(n)) if java_class(v) == "java.lang.Integer" => Some(n.as_i64().unwrap_or_default() as i32),
                Some(other) => {
                    let class = java_class(other);
                    let reason = format!(
                        "class {class} cannot be cast to class java.lang.Integer ({class} and java.lang.Integer are in module java.base of loader 'bootstrap')"
                    );
                    return Err(EsException { status: 500, ..EsException::java("class_cast_exception", reason) });
                }
            };
            if config.contains_key("version") && specified == current {
                return Err(EsException::illegal_argument(format!(
                    "cannot update pipeline [{id}] with the same version [{required}]"
                )));
            }
            if specified.is_none() {
                config.insert("version".to_string(), Value::from(required as i64 + 1));
            }
        }
        match &existing {
            None => {
                config.insert(CREATED_DATE_MILLIS.to_string(), Value::from(now_millis));
            }
            Some(existing) => {
                // a created date is carried over only if the existing
                // pipeline has one
                if let Some(created) = existing.config.get(CREATED_DATE_MILLIS).filter(|v| !v.is_null()) {
                    config.insert(CREATED_DATE_MILLIS.to_string(), created.clone());
                }
            }
        }
        config.insert(MODIFIED_DATE_MILLIS.to_string(), Value::from(now_millis));
        let new_pipeline = PipelineConfiguration { id: id.to_string(), config };
        validate_pipeline_limits(id, new_pipeline.serialized_size()?, &pipelines, limits)?;
        match pipelines.iter_mut().find(|p| p.id == id) {
            Some(slot) => *slot = new_pipeline,
            None => pipelines.push(new_pipeline),
        }
        gateway.set_ingest_pipelines(pipelines)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }

    /// IngestService.DeletePipelineClusterStateUpdateTask.execute: the
    /// pipelines `id` (Regex.simpleMatch) names;
    /// none is no error for a match-all pattern, and nothing at all is
    /// deleted (nor any error raised) without IngestMetadata.
    pub fn delete_pipelines(&self, id: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let Some(pipelines) = gateway.ingest_pipelines() else {
            return Ok(());
        };
        let to_remove: Vec<String> = pipelines.iter().filter(|p| glob_match(id, &p.id)).map(|p| p.id.clone()).collect();
        if to_remove.is_empty() {
            if crate::glob::is_match_all_pattern(id) {
                return Ok(());
            }
            return Err(EsException::new("resource_not_found_exception", format!("pipeline [{id}] is missing"), 404));
        }
        let indices: Vec<(String, Option<String>, Option<String>)> = self
            .owned_metadata(None, &[])
            .into_iter()
            .map(|m| {
                let text = |k: &str| match m.settings.get(k) {
                    Some(es_codec::index_metadata::SettingValue::Str(s)) => Some(s.clone()),
                    _ => None,
                };
                let (d, f) = (text(DEFAULT_PIPELINE_SETTING), text(FINAL_PIPELINE_SETTING));
                (m.name, d, f)
            })
            .collect();
        for name in &to_remove {
            validate_not_in_use(name, &indices)?;
        }
        let kept: Vec<PipelineConfiguration> = pipelines.into_iter().filter(|p| !to_remove.contains(&p.id)).collect();
        gateway.set_ingest_pipelines(kept)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }
}

fn publish_failed(e: crate::engine::BoxErr) -> EsException {
    EsException::internal(format!("failed to publish the cluster state: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn serialized_sizes() {
        // writeString("p") = 2; map: type 1 + vint(0) 1
        assert_eq!(serialized_size("p", &Map::new()).unwrap(), 4);
        // + key "processors" (1 + 1 + 10) + empty list (1 + 1)
        assert_eq!(serialized_size("p", &config(json!({"processors": []}))).unwrap(), 4 + 12 + 2);
        // integers, longs, doubles, booleans, null, non-ASCII text
        let c = config(json!({"a": 1, "b": 5_000_000_000i64, "c": 1.5, "d": true, "e": null, "f": "é€"}));
        let keys = 6 * 3;
        let values = 5 + 9 + 9 + 2 + 1 + (1 + 1 + 2 + 3);
        assert_eq!(serialized_size("p", &c).unwrap(), 2 + 2 + keys + values);
        assert_eq!(vint_size(127), 1);
        assert_eq!(vint_size(128), 2);
    }

    #[test]
    fn limits() {
        let limits = PipelineLimits {
            max_pipelines: 1,
            max_pipeline_size: ByteSizeValue::of_bytes(100),
            max_total_size: ByteSizeValue::of_bytes(10),
        };
        let e = validate_pipeline_limits("p", 101, &[], &limits).unwrap_err();
        assert_eq!(
            e.reason,
            "pipeline [p] of size [101b] exceeds the maximum allowed size of [100b]; this limit is controlled by the [ingest.pipeline.max_pipeline_size] setting"
        );
        let existing = vec![PipelineConfiguration { id: "q".into(), config: Map::new() }];
        let e = validate_pipeline_limits("p", 4, &existing, &limits).unwrap_err();
        assert!(e.reason.starts_with("could not create pipeline [p] because the maximum number of pipelines [1]"));
        // replacing with a pipeline no larger always passes
        assert!(validate_pipeline_limits("q", 4, &existing, &limits).is_ok());
        let e = validate_pipeline_limits("q", 11, &existing, &limits).unwrap_err();
        assert!(e.reason.starts_with("could not store pipeline [q] because the total size of all ingest pipelines [11b]"));
    }

    #[test]
    fn no_op_updates_ignore_order_and_system_properties() {
        let stored = vec![PipelineConfiguration {
            id: "p".into(),
            config: config(json!({"description": "d", "processors": [], "created_date_millis": 1, "modified_date_millis": 2})),
        }];
        assert!(is_no_op_update(Some(&stored), "p", &config(json!({"processors": [], "description": "d"})), None));
        assert!(!is_no_op_update(Some(&stored), "p", &config(json!({"processors": [], "description": "d"})), Some(1)));
        assert!(!is_no_op_update(Some(&stored), "p", &config(json!({"processors": []})), None));
        assert!(!is_no_op_update(Some(&stored), "q", &config(json!({"processors": [], "description": "d"})), None));
        // Integer 1 and Double 1.0 differ
        let v = vec![PipelineConfiguration { id: "p".into(), config: config(json!({"version": 1})) }];
        assert!(!is_no_op_update(Some(&v), "p", &config(json!({"version": 1.0})), None));
    }

    #[test]
    fn not_in_use_message() {
        let indices = vec![
            ("c".to_string(), Some("p".to_string()), None),
            ("a".to_string(), Some("p".to_string()), Some("p".to_string())),
            ("b".to_string(), None, None),
        ];
        let e = validate_not_in_use("p", &indices).unwrap_err();
        assert_eq!(
            e.reason,
            "pipeline [p] cannot be deleted because it is the default pipeline for 2 index(es) including [a,c] and the final pipeline for 1 index(es) including [a]"
        );
        assert!(validate_not_in_use("x", &indices).is_ok());
    }
}
