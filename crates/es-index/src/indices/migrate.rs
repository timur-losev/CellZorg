// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/MetadataMigrateToDataStreamService.java (migrateToDataStream,
//     validateRequest, validateBackingIndices, prepareBackingIndex, TIMESTAMP_MAPPING)
//   cluster/metadata/MetadataCreateDataStreamService.java (createDataStream with existing
//     backing indices and write index)
//   cluster/metadata/IndexAbstraction.java (Alias: its indices and write index)
//   cluster/metadata/AliasMetadata.java (getFirstAliasMetadata, filteringRequired)
//
// Migrating an alias to a data stream: the alias (one without a filter or
// routing, with a write index, whose indices hold no other alias) gives way
// to a data stream of the same name. Its indices become the backing
// indices, hidden, without the alias, with the data stream timestamp field
// mapper enabled; the write index is the data stream's write index, the
// others precede it. The data stream is the one createDataStream makes from
// the matching data stream template, at generation 1.
//
// The order of an alias's indices is the order in which Elasticsearch's
// indices lookup meets them (a per-JVM hash order); here it is the order of
// their names.

use std::sync::Arc;

use es_codec::index_metadata::{IndexMetadata, SettingValue};
use es_codec::smile::SmileValue;
use es_data::mapping::Mapping;
use serde_json::Value;

use super::{merge_mapping_update, IndexService, IndicesService};
use crate::errors::EsException;

impl IndicesService {
    /// MetadataMigrateToDataStreamService.migrateToDataStream: the alias
    /// `alias_name` replaced by a data stream of its indices, in one
    /// cluster state update.
    pub fn migrate_to_data_stream(&self, alias_name: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let does_not_exist = || EsException::illegal_argument(format!("alias [{alias_name}] does not exist"));
        // the indices lookup: an alias of this name over the indices
        let mut holders: Vec<Arc<IndexService>> = self.all().into_iter().filter(|s| s.metadata().aliases.contains_key(alias_name)).collect();
        holders.sort_by(|a, b| a.name().cmp(b.name()));
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        if streams.has_alias(alias_name) {
            return Err(EsException::not_supported(format!(
                "migrating data stream alias [{alias_name}] to a data stream is not supported yet"
            )));
        }
        if let Some((name, _)) = self.foreign.iter().find(|(_, f)| f.aliases.contains_key(alias_name)) {
            return Err(EsException::not_supported(format!(
                "migrating alias [{alias_name}], which index [{name}] served read-only holds, to a data stream is not supported yet"
            )));
        }
        // validateRequest
        if holders.is_empty() {
            return Err(does_not_exist());
        }
        let alias_of = |svc: &IndexService| svc.metadata().aliases.get(alias_name).cloned().expect("a holder of the alias");
        let explicit = holders.iter().find(|s| alias_of(s).write_index == Some(true));
        let write_index = match explicit {
            Some(w) => Some(w.clone()),
            None if holders.len() == 1 && alias_of(&holders[0]).write_index != Some(false) => Some(holders[0].clone()),
            None => None,
        };
        let Some(write_index) = write_index else {
            return Err(EsException::illegal_argument(format!("alias [{alias_name}] must specify a write index")));
        };
        let first = alias_of(&holders[0]);
        if first.filter.is_some() || first.index_routing.is_some() || first.search_routing.is_some() {
            return Err(EsException::illegal_argument(format!("alias [{alias_name}] may not have custom filtering or routing")));
        }
        // validateBackingIndices: no other alias on the indices
        let with_other_aliases: Vec<&str> = holders.iter().filter(|s| s.metadata().aliases.len() > 1).map(|s| s.name()).collect();
        if !with_other_aliases.is_empty() {
            return Err(EsException::illegal_argument(format!(
                "other aliases referencing indices [{}] must be removed before migrating to a data stream",
                with_other_aliases.join(",")
            )));
        }
        // prepareBackingIndex(removeAlias: true) for each index of the alias
        let mut changed: Vec<(Arc<IndexService>, Mapping, IndexMetadata)> = Vec::with_capacity(holders.len());
        for svc in &holders {
            let current = svc.metadata();
            let empty = match &current.mapping {
                None => true,
                Some(bytes) => serde_json::from_slice::<Value>(bytes).is_ok_and(|v| v == serde_json::json!({"_doc": {}})),
            };
            if empty {
                return Err(EsException::illegal_argument(format!(
                    "backing index [{}] must have mappings for a timestamp field",
                    svc.name()
                )));
            }
            let timestamp_mapping = serde_json::json!({"_doc": {"_data_stream_timestamp": {"enabled": true}}});
            let (merged, mut meta) = merge_mapping_update(svc, &timestamp_mapping, true)?.expect("a forced update");
            meta.settings = current.settings.clone();
            meta.settings_version = current.settings_version;
            meta.aliases = current.aliases.clone();
            meta.aliases.remove(alias_name);
            meta.version = current.version + 1;
            if meta.setting(crate::settings::INDEX_HIDDEN) != Some("true") {
                meta.settings.insert(crate::settings::INDEX_HIDDEN.to_string(), SettingValue::Str("true".into()));
                meta.settings_version += 1;
            }
            meta.system = false;
            changed.push((svc.clone(), merged, meta));
        }
        // createDataStream with the indices: the name checks, the matching
        // data stream template, the data stream at generation 1
        crate::data_streams::check_new_data_stream_name(alias_name, &streams)?;
        let templates = gateway.templates();
        let (winner, template) = crate::data_streams::lookup_template_for_data_stream(&templates, alias_name)?;
        template.modelled(&winner)?;
        if crate::index_templates::resolve_aliases(&template, &templates)?.iter().any(|m| !m.is_empty()) {
            return Err(EsException::not_supported(format!(
                "migrating alias [{alias_name}] to a data stream whose template [{winner}] has aliases is not supported yet"
            )));
        }
        let first_entry = crate::data_streams::new_data_stream(alias_name, &template, &templates, (write_index.name(), write_index.uuid()))?;
        let backing: Vec<(&str, &str)> =
            holders.iter().filter(|s| s.name() != write_index.name()).map(|s| (s.name(), s.uuid())).collect();
        let entry = with_backing_indices_first(&first_entry, &backing);
        let before = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        crate::data_streams::put_data_stream(&mut gateway, alias_name, entry)?;
        let without: Vec<&str> = changed.iter().map(|c| c.0.name()).collect();
        let mut owned = self.owned_metadata(None, &without);
        owned.extend(changed.iter().map(|c| c.2.clone()));
        if let Err(e) = gateway.publish(&owned, &[]) {
            if let Some(before) = before {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        // the data node applies the new metadata
        for (svc, merged, meta) in changed {
            let applied = (|| -> Result<(), super::BoxErr> {
                super::state_format::write_and_cleanup(super::INDEX_STATE_PREFIX, &svc.path, &meta.to_state_bytes())?;
                svc.apply_mapping(merged, meta)
            })();
            applied.map_err(|e| EsException::internal(format!("failed to apply the migration of [{}]: {e}", svc.name())))?;
        }
        Ok(())
    }
}

/// The data stream with `backing` before its indices, in that order, its
/// generation as it was (the DataStream constructor takes the list whole).
fn with_backing_indices_first(ds: &SmileValue, backing: &[(&str, &str)]) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let entries = backing.iter().map(|(name, uuid)| {
        SmileValue::Object(vec![
            ("index_name".into(), SmileValue::String(name.to_string())),
            ("index_uuid".into(), SmileValue::String(uuid.to_string())),
        ])
    });
    SmileValue::Object(
        fields
            .iter()
            .map(|(k, v)| match (k.as_str(), v) {
                ("indices", SmileValue::Array(existing)) => {
                    (k.clone(), SmileValue::Array(entries.clone().chain(existing.iter().cloned()).collect()))
                }
                _ => (k.clone(), v.clone()),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backing_indices_precede_the_write_index() {
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            (
                "indices".into(),
                SmileValue::Array(vec![SmileValue::Object(vec![
                    ("index_name".into(), SmileValue::String("w".into())),
                    ("index_uuid".into(), SmileValue::String("uw".into())),
                ])]),
            ),
            ("generation".into(), SmileValue::Long(1)),
        ]);
        let out = with_backing_indices_first(&ds, &[("a", "ua"), ("b", "ub")]);
        let names: Vec<String> = match out.get("indices") {
            Some(SmileValue::Array(list)) => list.iter().filter_map(|e| e.get("index_name").and_then(|n| n.as_str()).map(str::to_string)).collect(),
            _ => panic!("indices"),
        };
        assert_eq!(names, ["a", "b", "w"]);
        assert_eq!(out.get("generation"), Some(&SmileValue::Long(1)));
    }
}
