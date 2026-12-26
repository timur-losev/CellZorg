// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/DataStream.java (getEffectiveMappings, getMappings,
//     Builder.setMappings, toXContent's mappings)
//   cluster/metadata/MetadataDataStreamsService.java (updateMappings,
//     createDataStreamForUpdatedDataStreamMappings, getEffectiveSettings,
//     addSettingsFromIndexSettingProviders, the update-data-stream-mappings executor)
//   cluster/metadata/MetadataIndexTemplateService.java (validateTemplate)
//
// A data stream's own mappings (the data stream mappings API): stored in
// the data stream as the request gave them, merged over its template's by
// its effective template (ComposableIndexTemplate.mergeMappings, in
// index_templates.rs) when a backing index is created, and reported as the
// effective mappings: the template's collected mappings with them, merged
// in the write index's settings as a template is.

use es_codec::index_metadata::compress;
use es_codec::smile::SmileValue;
use es_data::mapping_source::mapping_source_bytes;
use serde_json::Value;

use crate::data_streams::{lookup_template_for_data_stream, with_data_stream, DATA_STREAM_CUSTOM};
use crate::errors::EsException;
use crate::gateway::DataStreams;
use crate::index_templates::{collect_mappings, compose_mappings, data_stream_providers, merge_mappings, resolve_settings, ProviderInputs, Templates};
use crate::indices::IndicesService;
use crate::templates::validate_template;

/// ComposableIndexTemplate.EMPTY_MAPPINGS: what a data stream without
/// mappings of its own holds
const EMPTY_MAPPINGS: &[u8] = b"{}";

/// DataStream.copy().setMappings in the stored form: the mappings,
/// compressed (the gateway's binary form), in their place.
fn with_mappings(ds: &SmileValue, mappings: &[u8]) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let value = SmileValue::Binary(compress(mappings));
    let mut out = fields.clone();
    match out.iter_mut().find(|(k, _)| k == "mappings") {
        Some((_, v)) => *v = value,
        None => out.push(("mappings".to_string(), value)),
    }
    SmileValue::Object(out)
}

impl IndicesService {
    /// GetDataStreamMappingsAction's entry for a data stream: its own
    /// mappings (EMPTY_MAPPINGS for none) and its effective mappings.
    pub fn data_stream_mappings(&self, name: &str) -> Result<(Vec<u8>, Value), EsException> {
        let (templates, streams) = self.templates_and_streams()?;
        let own = streams.streams.iter().find(|s| s.name == name).and_then(|s| s.mappings.clone()).unwrap_or_else(|| EMPTY_MAPPINGS.to_vec());
        let effective = self.effective_mappings(&templates, &streams, name, &own)?;
        Ok((own, effective))
    }

    /// MetadataDataStreamsService.updateMappings: the data stream with
    /// `overrides` as its own mappings, validated
    /// (createDataStreamForUpdatedDataStreamMappings), then published unless
    /// this is a dry run. Returns the effective mappings of the data stream
    /// so updated.
    pub fn update_data_stream_mappings(&self, name: &str, overrides: &[u8], dry_run: bool) -> Result<Value, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let effective = self.effective_mappings(&templates, &streams, name, overrides)?;
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        self.validate_effective_template(&templates, &streams, name, &ds.settings, &effective)?;
        if dry_run {
            return Ok(effective);
        }
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let Some(ds) = before.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        let after = with_data_stream(before.as_ref(), name, with_mappings(ds, overrides));
        gateway.set_project_custom(DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            if let Some(before) = before {
                let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        Ok(effective)
    }

    fn templates_and_streams(&self) -> Result<(Templates, DataStreams), EsException> {
        let gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        Ok((gateway.templates(), streams))
    }

    /// DataStream.getEffectiveMappings: the matching template with
    /// `overrides` merged in, its mappings collected for the write index,
    /// then merged (MergeReason.INDEX_TEMPLATE) in an index of the write
    /// index's settings and analyzers; the `_doc` root taken off.
    pub(crate) fn effective_mappings(&self, templates: &Templates, streams: &DataStreams, name: &str, overrides: &[u8]) -> Result<Value, EsException> {
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        let (winner, template) = lookup_template_for_data_stream(templates, name)?;
        template.modelled(&winner)?;
        let merged = merge_mappings(&template, overrides)?;
        let write_index = ds.indices.last().cloned().unwrap_or_default();
        let sources = collect_mappings(&merged, templates, &write_index)?;
        let Some(svc) = self.get(&write_index) else {
            return Err(EsException::not_supported(format!(
                "the effective mappings of data stream [{name}], whose write index [{write_index}] this node does not serve, are not supported yet"
            )));
        };
        let analysis = svc.mapping().analysis.clone();
        // the temporary index service of the write index: a template whose
        // own settings changed the index mode since (and the routing path
        // with it) has the mode and routing path corrected to its own
        let mut corrected: Vec<(&str, Option<String>)> = Vec::new();
        if let Some(own) = merged.template.as_ref().and_then(|t| t.settings.as_ref()) {
            let own_text = |k: &str| own.get(k).and_then(|v| v.as_ref()).map(crate::templates::setting_value_text);
            let write_mode = crate::settings::settings_index_mode(&|k: &str| svc.setting_text(k)).name();
            let template_mode = own_text(crate::settings::INDEX_MODE);
            let routing_path = own_text(crate::settings::INDEX_ROUTING_PATH);
            if template_mode.as_deref() != Some(write_mode) && routing_path != svc.setting_text(crate::settings::INDEX_ROUTING_PATH) {
                corrected.push((crate::settings::INDEX_MODE, template_mode));
                corrected.push((crate::settings::INDEX_ROUTING_PATH, routing_path));
            }
        }
        let get = |k: &str| match corrected.iter().find(|(n, _)| *n == k) {
            Some((_, v)) => v.clone(),
            None => svc.setting_text(k),
        };
        let columnar = crate::settings::columnar_defaults(&get)?;
        let Some(mapping) = compose_mappings(&sources, &analysis, columnar, crate::settings::is_vectordb(&get))? else {
            return Ok(Value::Object(Default::default()));
        };
        // DocumentMapper.validate in the index's mode
        let mode = crate::indices::ModeContext {
            mode: crate::settings::settings_index_mode(&get),
            temporality: get(crate::time_series::INDEX_TIME_SERIES_TEMPORALITY_FIELD),
            routing_paths: match get(crate::settings::INDEX_ROUTING_PATH) {
                Some(p) => crate::time_series::routing_paths(Some(&crate::settings::SettingRaw::Str(p))),
                None => Vec::new(),
            },
            columnar,
            vectordb: crate::settings::is_vectordb(&get),
        };
        crate::indices::check_new_mapping(&mode, svc.mapping().source.mode, &mapping)?;
        let source: Value = serde_json::from_slice(&mapping_source_bytes(&mapping)).expect("a mapping source is JSON");
        Ok(match source {
            Value::Object(mut root) if root.contains_key("_doc") => root.remove("_doc").expect("checked"),
            other => other,
        })
    }

    /// createDataStreamForUpdatedDataStreamMappings's (and
    /// createDataStreamForUpdatedDataStreamSettings's)
    /// MetadataIndexTemplateService.validateTemplate: the effective mappings
    /// merged into a throwaway index of the data stream's effective settings
    /// (the template's, the data stream's own `ds_settings` over them, and
    /// the index setting providers' for the data stream's name).
    pub(crate) fn validate_effective_template(
        &self,
        templates: &Templates,
        streams: &DataStreams,
        name: &str,
        ds_settings: &crate::templates::TemplateSettings,
        effective: &Value,
    ) -> Result<(), EsException> {
        let (_, template) = lookup_template_for_data_stream(templates, name)?;
        let template_settings = crate::index_templates::merge_template_settings(&resolve_settings(&template, templates)?, ds_settings);
        let effective_source = serde_json::to_vec(effective).expect("a map writes");
        let sources = [effective_source];
        let inputs = ProviderInputs {
            index: name,
            existing: self.existing_data_stream(streams, name),
            resolved_at_ms: crate::shard::now_millis(),
            mappings: &sources,
        };
        let mut settings = data_stream_providers(&template_settings, &inputs)?;
        settings.extend(template_settings);
        let index_settings = validate_template(Some(&settings), None)?;
        let temporary = format!("validate-template-{}:{name}", crate::uuids::random_base64_uuid().to_lowercase());
        let mode = crate::indices::ModeContext::of(&index_settings);
        let analysis = index_settings.analyzers(&temporary)?;
        if let Some(m) = compose_mappings(&sources, &analysis, mode.columnar, mode.vectordb)? {
            crate::indices::check_new_mapping(&mode, index_settings.source.mode, &m)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mappings_replace_the_stored_ones_in_place() {
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("settings".into(), SmileValue::Object(vec![])),
            ("mappings".into(), SmileValue::Binary(compress(b"{}"))),
        ]);
        let updated = with_mappings(&ds, br#"{"properties":{"a":{"type":"keyword"}}}"#);
        let SmileValue::Object(fields) = &updated else { panic!("an object") };
        assert_eq!(fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["name", "settings", "mappings"]);
        assert_eq!(fields[2].1, SmileValue::Binary(compress(br#"{"properties":{"a":{"type":"keyword"}}}"#)));
    }
}
