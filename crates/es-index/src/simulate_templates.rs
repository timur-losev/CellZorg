// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/template/post/TransportSimulateIndexTemplateAction.java
//     (localClusterStateOperation, removeExistingAbstractions, resolveTemplate,
//     collectMappings, collectSettings)
//   action/admin/indices/template/post/TransportSimulateTemplateAction.java
//     (localClusterStateOperation)
//   cluster/metadata/MetadataIndexTemplateService.java (findConflictingV1Templates,
//     findConflictingV2Templates(project, name, patterns))
//   cluster/routing/allocation/DataTier.java (DefaultHotAllocationSettingProvider)
//   index/IndexMode.java (IndexModeSettingsProvider)
//   cluster/metadata/DataStream.java (getDefaultBackingIndexName)
//   action/bulk/TransportSimulateBulkAction.java (validateMappings: the templates' mapping of a
//     target that does not exist), cluster/metadata/MetadataCreateIndexService.java (parseV1Mappings)
//
// The simulate APIs resolve what a composable template gives a new index
// without changing the cluster state: a template given in the request is
// put into a copy of the template map the way a put would put it (every
// validation included), the template that applies is resolved there, and
// its settings, merged mapping and aliases are returned with the templates
// whose patterns overlap its own.
//
// Index setting providers: of those a node registers, two add settings
// here: DefaultHotAllocationSettingProvider (the tier preference,
// data_content, or data_hot for a data stream template) and
// IndexModeSettingsProvider (one shard for a lookup index; no sequence
// numbers for a strictly columnar data stream). The ES95 codec provider
// acts for time-series indices only and the data stream module's
// time-series provider for time_series data streams, neither of which is
// served here (a time_series data stream template is refused). A data
// stream template is simulated for the first backing index of a data
// stream of the given name, its lifecycle composed.

use std::collections::BTreeMap;

use core_codec_lucene::java_hash::hash_map_order;
use es_codec::index_metadata::{AliasMetadata, SettingValue};
use es_data::mapping_source::mapping_source_bytes;
use serde_json::Value;

use crate::aliases::validate_alias;
use crate::errors::EsException;
use crate::index_templates::{
    add_index_template_v2, collect_mappings, compose_mappings, find_conflicting_v2, find_v2_template, patterns_overlap, resolve_aliases,
    index_mode_provider, resolve_settings, resolve_template_aliases, throwaway_index, validate_v2_request, ComposableIndexTemplate, TemplateChecks, Templates,
};
use crate::indices::{FilterValidator, IndicesService};
use crate::templates::TemplateSettings;
use crate::uuids::random_base64_uuid;

/// DataTier.TIER_PREFERENCE
const TIER_PREFERENCE: &str = "index.routing.allocation.include._tier_preference";

/// A composable template given in a simulate request, as put would take
/// it: settings and mappings normalized, `raw_settings` the settings as the
/// request gave them.
pub struct SimulateBody {
    pub template: ComposableIndexTemplate,
    pub raw_settings: Option<TemplateSettings>,
    pub create: bool,
}

/// TransportSimulateIndexTemplateAction.resolveTemplate's Template with the
/// overlapping templates of the response.
pub struct ResolvedTemplate {
    /// the providers' settings, then the templates' over them (nulls kept)
    pub settings: TemplateSettings,
    /// the merged mapping source (`{"_doc": ...}`), none when no template
    /// holds a mapping
    pub mapping: Option<Value>,
    /// in the order of the HashMap Collectors.toMap fills
    pub aliases: Vec<(String, AliasMetadata)>,
    /// template name and patterns, in the order of the HashMap the V1 then
    /// the V2 conflicts are put into
    pub overlapping: Vec<(String, Vec<String>)>,
    /// the composed lifecycle of the matching template (resolveLifecycle)
    pub lifecycle: Option<crate::lifecycle_template::LifecycleTemplate>,
    /// the composed data stream options of the matching template
    /// (resolveDataStreamOptions, then buildTemplate)
    pub data_stream_options: Option<crate::data_stream_options::OptionsTemplate>,
}

impl IndicesService {
    /// TransportSimulateIndexTemplateAction: what a new index of this name
    /// would take from the composable templates (none: no template
    /// matches).
    pub fn simulate_index_template(
        &self,
        index: &str,
        body: Option<SimulateBody>,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<Option<ResolvedTemplate>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let simulated = match body {
            None => templates,
            Some(body) => {
                let name = format!("simulate_index_template_{}", random_base64_uuid().to_lowercase());
                validate_v2_request(&templates, &name, &body.template, body.raw_settings.as_ref())?;
                // addIndexTemplateV2 validates against the cluster state as it is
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
                match add_index_template_v2(&templates, body.create, &name, body.template, &checks)? {
                    Some(t) => templates.with_index_template(&name, t),
                    None => templates,
                }
            }
        };
        // removeExistingAbstractions: every index and the data stream of
        // this name are left out; the temporary index of this name is put in
        let Some(matching) = find_v2_template(&simulated, &simulated.index, index, false)? else { return Ok(None) };
        let taken = |n: &str| n == index || (n != index && streams.streams.iter().any(|s| s.name == n));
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
        // the data stream of this name, whose own settings and mappings
        // are merged in
        let data_stream = streams.streams.iter().find(|s| s.name == index);
        let mut resolved = resolve_template(&simulated, &matching, index, data_stream, &checks)?;
        let template = simulated.index_template(&matching).expect("the matched template exists");
        resolved.overlapping = overlapping(&gateway.parsed_legacy_templates(), &simulated, &matching, template)?;
        Ok(Some(resolved))
    }

    /// TransportSimulateTemplateAction: what a new index would take from a
    /// composable template, given by name or in the request (with a name:
    /// replacing the template of that name).
    pub fn simulate_template(
        &self,
        name: Option<&str>,
        body: Option<SimulateBody>,
        validate_filter: &FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<ResolvedTemplate, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let uuid = random_base64_uuid().to_lowercase();
        let temporary_index = format!("simulate_template_index_{uuid}");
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
        let (simulated, added) = match body {
            None => (templates, None),
            Some(body) => {
                let added = name.map(str::to_string).unwrap_or_else(|| format!("simulate_template_{uuid}"));
                validate_v2_request(&templates, &added, &body.template, body.raw_settings.as_ref())?;
                let simulated = match add_index_template_v2(&templates, body.create, &added, body.template, &checks)? {
                    Some(t) => templates.with_index_template(&added, t),
                    None => templates,
                };
                (simulated, Some(added))
            }
        };
        let Some(matching) = name.map(str::to_string).or(added) else {
            return Err(EsException::illegal_argument("a template name to match or a new template body must be specified"));
        };
        let Some(template) = simulated.index_template(&matching) else {
            return Err(EsException::illegal_argument(format!("unable to simulate template [{matching}] that does not exist")));
        };
        let overlaps = overlapping(&gateway.parsed_legacy_templates(), &simulated, &matching, template)?;
        // the temporary index is in the project the aliases are checked in
        let taken = |n: &str| n == temporary_index || self.name_taken(n, &streams);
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
        // a temporary index never matches a data stream
        let mut resolved = resolve_template(&simulated, &matching, &temporary_index, None, &checks)?;
        resolved.overlapping = overlaps;
        Ok(resolved)
    }
}

/// What simulating ingest finds for a target that is not an index, alias
/// or data stream (TransportSimulateBulkAction.validateMappings): the
/// mapping source (`{"_doc": ...}`) a matching composable template resolves
/// to (TransportSimulateIndexTemplateAction.resolveTemplate's mappings),
/// else the matching legacy templates' mappings merged as
/// MetadataCreateIndexService.parseV1Mappings merges them, else none. The
/// outer error refuses the request; the inner one is the document's
/// validation failure.
pub type TemplateMapping = Result<Option<Value>, EsException>;

impl IndicesService {
    pub fn simulated_template_mapping(&self, index: &str) -> Result<TemplateMapping, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let creation = match crate::index_templates::creation_templates(&gateway, index) {
            Ok(c) => c,
            Err(e) => return Ok(Err(e)),
        };
        Ok(match creation {
            crate::index_templates::CreationTemplates::None => Ok(None),
            crate::index_templates::CreationTemplates::Composable { name, template, templates } => {
                (|| {
                    template.modelled(&name)?;
                    let template_settings = resolve_settings(&template, &templates)?;
                    // resolveTemplate: a data stream template's mappings are
                    // collected for the data stream's first backing index
                    let simulated_index = match template.data_stream.is_some() && !index.starts_with(crate::index_templates::BACKING_INDEX_PREFIX) {
                        true => default_backing_index_name(index, 1),
                        false => index.to_string(),
                    };
                    let mappings = collect_mappings(&template, &templates, &simulated_index)?;
                    let analysis_settings = template_settings
                        .iter()
                        .filter(|(k, _)| {
                            k.starts_with(crate::settings::INDEX_ANALYSIS_PREFIX)
                                || *k == crate::settings::INDEX_MAX_NGRAM_DIFF
                                || *k == crate::settings::INDEX_MAX_SHINGLE_DIFF
                                || *k == crate::settings::INDEX_ANALYZE_MAX_TOKEN_COUNT
                        })
                        .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
                        .collect();
                    let analysis = crate::settings::index_analyzers(&analysis_settings, index)?;
                    let get = |k: &str| {
                        template_settings.iter().find(|(n, _)| n.as_str() == k).and_then(|(_, v)| match v {
                            Some(SettingValue::Str(s)) => Some(s.clone()),
                            _ => None,
                        })
                    };
                    let columnar = crate::settings::columnar_defaults(&get)?;
                    Ok(compose_mappings(&mappings, &analysis, columnar, crate::settings::is_vectordb(&get))?
                        .map(|m| serde_json::from_slice::<Value>(&mapping_source_bytes(&m)).expect("a mapping source is JSON")))
                })()
            }
            crate::index_templates::CreationTemplates::Legacy(list) => Ok(crate::legacy_templates::v1_mapping_sources(None, &list)
                .first()
                .map(|bytes| serde_json::from_slice::<Value>(bytes).expect("merged template mappings are JSON"))),
        })
    }
}

/// DataStream.getDefaultBackingIndexName(dataStreamName, generation) at
/// this time: `.ds-<name>-<uuuu.MM.dd>-<generation, 6 digits>`.
fn default_backing_index_name(data_stream: &str, generation: u64) -> String {
    let day = es_data::date::DateFormatter::for_pattern("uuuu.MM.dd")
        .expect("a valid pattern")
        .format_millis(crate::shard::now_millis() as i64)
        .expect("the current time prints");
    format!("{}{data_stream}-{day}-{generation:06}", crate::index_templates::BACKING_INDEX_PREFIX)
}

/// TransportSimulateIndexTemplateAction.resolveTemplate for an index that is
/// not in a data stream (the overlapping templates are left empty). For a
/// data stream template the index is the data stream's name: the mappings
/// are collected for its first backing index, and the providers given it.
fn resolve_template(
    templates: &Templates,
    matching: &str,
    index: &str,
    stream: Option<&crate::gateway::DataStreamInfo>,
    checks: &TemplateChecks,
) -> Result<ResolvedTemplate, EsException> {
    let template = templates.index_template(matching).expect("the matched template exists");
    template.modelled(matching)?;
    let data_stream = template.data_stream.is_some();
    let alias_maps = resolve_aliases(template, templates)?;
    // collectSettings: a data stream's own settings merged over the
    // template's
    let template_settings = match (data_stream, stream) {
        (true, Some(s)) => crate::index_templates::merge_template_settings(&resolve_settings(template, templates)?, &s.settings),
        _ => resolve_settings(template, templates)?,
    };
    let simulated_index = match data_stream && !index.starts_with(crate::index_templates::BACKING_INDEX_PREFIX) {
        true => default_backing_index_name(index, 1),
        false => index.to_string(),
    };
    let mut mappings = collect_mappings(template, templates, &simulated_index)?;
    // collectMappings: a data stream's own mappings, unless EMPTY_MAPPINGS
    if data_stream {
        if let Some(own) = stream.and_then(|s| s.mappings.as_ref()) {
            if serde_json::from_slice::<Value>(own).ok() != Some(serde_json::json!({})) {
                mappings.push(own.clone());
            }
        }
    }
    let mut additional = default_hot_allocation(&template_settings, data_stream);
    additional.extend(match data_stream {
        // the data stream of the simulated name is left out of the project
        true => {
            let inputs = crate::index_templates::ProviderInputs {
                index,
                existing: crate::time_series_provider::ExistingDataStream::None,
                resolved_at_ms: crate::shard::now_millis(),
                mappings: &mappings,
            };
            crate::index_templates::data_stream_providers(&template_settings, &inputs)?
        }
        false => index_mode_provider(&template_settings)?,
    });
    // the aliases are resolved and validated on an index without mappings
    let throwaway = throwaway_index(index);
    let mut validate = |alias: &str, meta: &AliasMetadata| -> Result<(), EsException> {
        validate_alias(alias, index, meta.index_routing.as_deref(), |n| (checks.name_taken)(n))?;
        if let Some(filter) = meta.filter.as_deref() {
            (checks.validate_filter)(&throwaway, alias, filter)?;
        }
        Ok(())
    };
    let aliases = resolve_template_aliases(index, &[], &alias_maps, checks.resolve_alias_name, &mut validate)?;
    // Collectors.toMap: a HashMap of the aliases by name
    let names: Vec<&str> = aliases.iter().map(|(n, _)| n.as_str()).collect();
    let aliases = hash_map_order(&names).into_iter().map(|i| aliases[i].clone()).collect();
    // withTempIndexService: the simulated index builds its analyzers
    let analysis_settings = template_settings
        .iter()
        .filter(|(k, _)| k.starts_with(crate::settings::INDEX_ANALYSIS_PREFIX) || *k == crate::settings::INDEX_MAX_NGRAM_DIFF
            || *k == crate::settings::INDEX_MAX_SHINGLE_DIFF
            || *k == crate::settings::INDEX_ANALYZE_MAX_TOKEN_COUNT)
        .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
        .collect();
    let analysis = crate::settings::index_analyzers(&analysis_settings, index)?;
    let get = |k: &str| {
        template_settings.iter().find(|(n, _)| n.as_str() == k).and_then(|(_, v)| match v {
            Some(es_codec::index_metadata::SettingValue::Str(s)) => Some(s.clone()),
            _ => None,
        })
    };
    let columnar = crate::settings::columnar_defaults(&get)?;
    let mapping = compose_mappings(&mappings, &analysis, columnar, crate::settings::is_vectordb(&get))?
        .map(|m| serde_json::from_slice::<Value>(&mapping_source_bytes(&m)).expect("a mapping source is JSON"));
    let mut settings = additional;
    settings.extend(template_settings);
    let lifecycle = crate::index_templates::resolve_lifecycle(template, templates);
    let data_stream_options = crate::index_templates::resolve_data_stream_options(template, templates).map(|b| b.build_template());
    Ok(ResolvedTemplate { settings, mapping, aliases, overlapping: Vec::new(), lifecycle, data_stream_options })
}

/// DataTier.DefaultHotAllocationSettingProvider: a null marker when the
/// templates give the tier preference, nothing when they filter allocation
/// otherwise, else data_hot for a data stream's index, data_content for
/// another.
pub(crate) fn default_hot_allocation(settings: &TemplateSettings, data_stream: bool) -> TemplateSettings {
    let mut out = BTreeMap::new();
    if settings.contains_key(TIER_PREFERENCE) {
        out.insert(TIER_PREFERENCE.to_string(), None);
    } else if !settings.keys().any(|k| {
        ["index.routing.allocation.require.", "index.routing.allocation.exclude.", "index.routing.allocation.include."]
            .iter()
            .any(|p| k.starts_with(p))
    }) {
        // the hot tier for a data stream's index, else the content tier
        let tier = if data_stream { "data_hot" } else { "data_content" };
        out.insert(TIER_PREFERENCE.to_string(), Some(SettingValue::Str(tier.into())));
    }
    out
}

/// findConflictingV1Templates then findConflictingV2Templates (unchecked
/// priority, the template itself left out), put into one HashMap.
fn overlapping(
    legacy: &[(String, Result<crate::legacy_templates::IndexTemplateMetadata, crate::templates::Unmodelled>)],
    templates: &Templates,
    matching: &str,
    template: &ComposableIndexTemplate,
) -> Result<Vec<(String, Vec<String>)>, EsException> {
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    // a HashMap filled in the legacy map's order
    let mut v1: Vec<(String, Vec<String>)> = Vec::new();
    for (name, t) in legacy {
        let t = t.as_ref().map_err(|u| u.clone().into_legacy_template_exception(name))?;
        if patterns_overlap(&template.index_patterns, &t.patterns)? {
            v1.push((name.clone(), t.patterns.clone()));
        }
    }
    let v1_names: Vec<&str> = v1.iter().map(|(n, _)| n.as_str()).collect();
    for i in hash_map_order(&v1_names) {
        entries.push(v1[i].clone());
    }
    // putAll of the V2 TreeMap: a name already there keeps its place
    for (name, patterns) in find_conflicting_v2(&templates.index, matching, &template.index_patterns, false, 0)? {
        match entries.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = patterns,
            None => entries.push((name, patterns)),
        }
    }
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    Ok(hash_map_order(&names).into_iter().map(|i| entries[i].clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tier_preference_is_added_unless_allocation_is_filtered() {
        let s = |pairs: &[&str]| -> TemplateSettings { pairs.iter().map(|k| (k.to_string(), Some(SettingValue::Str("x".into())))).collect() };
        assert_eq!(default_hot_allocation(&s(&[]), false).get(TIER_PREFERENCE), Some(&Some(SettingValue::Str("data_content".into()))));
        assert_eq!(default_hot_allocation(&s(&[]), true).get(TIER_PREFERENCE), Some(&Some(SettingValue::Str("data_hot".into()))));
        assert_eq!(default_hot_allocation(&s(&[TIER_PREFERENCE]), false).get(TIER_PREFERENCE), Some(&None));
        assert!(default_hot_allocation(&s(&["index.routing.allocation.require.box"]), false).is_empty());
        assert_eq!(default_hot_allocation(&s(&["index.number_of_shards"]), false).len(), 1);
    }
}
