// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/MetadataDataStreamsService.java (updateSettings,
//     createDataStreamForUpdatedDataStreamSettings, getEffectiveSettings,
//     addSettingsFromIndexSettingProviders)
//   cluster/metadata/DataStream.java (getSettings, Builder.setSettings,
//     toXContent's settings)
//   index/IndexSettingProviders.java (AdditionalSettings.applyTo)
//   common/settings/Settings.java (merge, Builder.put, Builder.remove)
//
// A data stream's own settings (the data stream settings API): stored in
// the data stream, merged over its template's by its effective template
// (ComposableIndexTemplate.mergeSettings, in index_templates.rs) when a
// backing index is created, and reported as the effective settings: the
// template's with them, the index setting providers' added for the data
// stream's name.

use es_codec::settings_tree::{structured, SettingsNode};
use es_codec::smile::SmileValue;
use es_codec::index_metadata::SettingValue;

use crate::data_streams::{lookup_template_for_data_stream, with_data_stream, DATA_STREAM_CUSTOM};
use crate::errors::EsException;
use crate::gateway::DataStreams;
use crate::index_templates::{data_stream_providers, merge_template_settings, resolve_settings, ProviderInputs, Templates};
use crate::indices::IndicesService;
use crate::templates::TemplateSettings;

/// ComposableIndexTemplate.EMPTY_MAPPINGS: what a data stream without
/// mappings of its own holds
const EMPTY_MAPPINGS: &[u8] = b"{}";

/// A data stream's settings after an update: its own, its effective ones,
/// and its backing indices, the write index last.
pub struct UpdatedDataStreamSettings {
    pub settings: TemplateSettings,
    pub effective: TemplateSettings,
    pub indices: Vec<String>,
}

/// createDataStreamForUpdatedDataStreamSettings's merge: the existing
/// settings with the overrides put over them, a null override removing the
/// setting (so the template's value, if any, applies again).
fn merge_overrides(existing: &TemplateSettings, overrides: &TemplateSettings) -> TemplateSettings {
    let mut out: TemplateSettings = existing.iter().filter(|(_, v)| v.is_some()).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, v) in overrides {
        match v {
            Some(v) => {
                out.insert(k.clone(), Some(v.clone()));
            }
            None => {
                out.remove(k);
            }
        }
    }
    out
}

/// Settings.toXContent without flat_settings (the gateway's form): the
/// settings as nested objects.
fn settings_value(settings: &TemplateSettings) -> SmileValue {
    fn node(n: &SettingsNode) -> SmileValue {
        match n {
            SettingsNode::Value(None) => SmileValue::Null,
            SettingsNode::Value(Some(SettingValue::Str(s))) => SmileValue::String(s.clone()),
            SettingsNode::Value(Some(SettingValue::List(l))) => SmileValue::Array(l.iter().map(|s| SmileValue::String(s.clone())).collect()),
            SettingsNode::Map(m) => SmileValue::Object(m.iter().map(|(k, v)| (k.clone(), node(v))).collect()),
            SettingsNode::Array(items) => SmileValue::Array(items.iter().map(node).collect()),
        }
    }
    SmileValue::Object(structured(settings.iter().map(|(k, v)| (k, v.as_ref()))).iter().map(|(k, v)| (k.clone(), node(v))).collect())
}

/// DataStream.copy().setSettings in the stored form: the settings in their
/// place.
fn with_settings(ds: &SmileValue, settings: &TemplateSettings) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let value = settings_value(settings);
    let mut out = fields.clone();
    match out.iter_mut().find(|(k, _)| k == "settings") {
        Some((_, v)) => *v = value,
        None => out.push(("settings".to_string(), value)),
    }
    SmileValue::Object(out)
}

impl IndicesService {
    /// GetDataStreamSettingsAction's entry for a data stream: its own
    /// settings and its effective settings.
    pub fn data_stream_settings(&self, name: &str) -> Result<(TemplateSettings, TemplateSettings), EsException> {
        let (templates, streams) = {
            let gateway = self.gateway.lock().unwrap();
            let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
            (gateway.templates(), streams)
        };
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        let effective = self.effective_settings(&templates, &streams, name, &ds.settings)?;
        Ok((ds.settings.clone(), effective))
    }

    /// MetadataDataStreamsService.updateSettings: the data stream with
    /// `overrides` merged into its own settings, validated
    /// (createDataStreamForUpdatedDataStreamSettings), then published unless
    /// this is a dry run. Applying the settings to the backing indices is
    /// the caller's (TransportUpdateDataStreamSettingsAction's) part.
    pub fn update_data_stream_settings(&self, name: &str, overrides: &TemplateSettings, dry_run: bool) -> Result<UpdatedDataStreamSettings, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let Some(info) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        let merged = merge_overrides(&info.settings, overrides);
        // validateTemplate over the template's settings with the merged
        // ones, and the data stream's effective mappings
        let own_mappings = info.mappings.clone().unwrap_or_else(|| EMPTY_MAPPINGS.to_vec());
        let effective_mappings = self.effective_mappings(&templates, &streams, name, &own_mappings)?;
        self.validate_effective_template(&templates, &streams, name, &merged, &effective_mappings)?;
        let effective = self.effective_settings(&templates, &streams, name, &merged)?;
        let indices = info.indices.clone();
        if !dry_run {
            let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
            let Some(ds) = before.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
                return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
            };
            let after = with_data_stream(before.as_ref(), name, with_settings(ds, &merged));
            gateway.set_project_custom(DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
            if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
                if let Some(before) = before {
                    let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before);
                }
                return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
            }
        }
        Ok(UpdatedDataStreamSettings { settings: merged, effective, indices })
    }

    /// MetadataDataStreamsService.getEffectiveSettings with `ds_settings` as
    /// the data stream's own: the template's settings with them merged over
    /// (Settings.merge), the providers' settings for the data stream's name
    /// applied as defaults (AdditionalSettings.applyTo: a value given wins,
    /// none of this node's providers overrules; null values are left out).
    fn effective_settings(&self, templates: &Templates, streams: &DataStreams, name: &str, ds_settings: &TemplateSettings) -> Result<TemplateSettings, EsException> {
        let Some(ds) = streams.streams.iter().find(|s| s.name == name) else {
            return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
        };
        let (_, template) = lookup_template_for_data_stream(templates, name)?;
        let user = merge_template_settings(&resolve_settings(&template, templates)?, ds_settings);
        let own_mappings = ds.mappings.clone().unwrap_or_else(|| EMPTY_MAPPINGS.to_vec());
        let effective_mappings = self.effective_mappings(templates, streams, name, &own_mappings)?;
        let sources = [serde_json::to_vec(&effective_mappings).expect("a map writes")];
        let inputs = ProviderInputs {
            index: name,
            existing: self.existing_data_stream(streams, name),
            resolved_at_ms: crate::shard::now_millis(),
            mappings: &sources,
        };
        // the provider order of collectAdditionalSettings (DataTier's
        // default allocation first) does not matter: no two give one key
        let mut provided = crate::simulate_templates::default_hot_allocation(&user, true);
        provided.extend(data_stream_providers(&user, &inputs)?);
        let mut out = TemplateSettings::new();
        for (k, v) in &provided {
            if v.is_some() && !user.contains_key(k) {
                out.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &user {
            if v.is_some() {
                out.insert(k.clone(), v.clone());
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(kv: &[(&str, Option<&str>)]) -> TemplateSettings {
        kv.iter().map(|(k, v)| (k.to_string(), v.map(|v| SettingValue::Str(v.to_string())))).collect()
    }

    #[test]
    fn a_null_override_removes_the_setting() {
        let existing = s(&[("index.number_of_shards", Some("2")), ("index.lifecycle.prefer_ilm", Some("true"))]);
        let overrides = s(&[("index.number_of_shards", None), ("index.refresh_interval", Some("29s"))]);
        assert_eq!(
            merge_overrides(&existing, &overrides),
            s(&[("index.lifecycle.prefer_ilm", Some("true")), ("index.refresh_interval", Some("29s"))])
        );
    }

    #[test]
    fn the_settings_are_stored_nested_in_place() {
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("settings".into(), SmileValue::Object(vec![])),
            ("mappings".into(), SmileValue::Null),
        ]);
        let updated = with_settings(&ds, &s(&[("index.refresh_interval", Some("47s"))]));
        let SmileValue::Object(fields) = &updated else { panic!("an object") };
        assert_eq!(fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["name", "settings", "mappings"]);
        assert_eq!(
            fields[1].1,
            SmileValue::Object(vec![("index".into(), SmileValue::Object(vec![("refresh_interval".into(), SmileValue::String("47s".into()))]))])
        );
    }
}
