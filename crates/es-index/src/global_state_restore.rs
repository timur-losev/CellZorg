// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   snapshots/RestoreService.java (RestoreSnapshotStateTask
//     .applyGlobalStateRestore)
//   cluster/metadata/Metadata.java (Custom.isRestorable, the customs'
//     contexts, fromXContent of the snapshot's single-project form)
//   cluster/metadata/DataStreamMetadata.java (isRestorable)
//   cluster/metadata/ComponentTemplateMetadata.java,
//     ComposableIndexTemplateMetadata.java (fromXContent)
//   common/settings/AbstractScopedSettings.java (validateUpdate)
//   ingest/IngestMetadata.java (fromXContent, context)
//   script/ScriptMetadata.java (fromXContent, context)
//   persistent/ClusterPersistentTasksCustomMetadata.java (context: restorable)
//
// Restoring the global state of a snapshot: its persistent settings
// replace the cluster's, its legacy templates are put over the cluster's
// (templates it does not hold are kept), and its restorable customs (the
// component and composable index templates, the ingest pipelines and the
// stored scripts here)
// replace the cluster's
// restorable customs, which go even when the snapshot holds none. Data
// streams are not restored this way, and the snapshot's reserved state is
// not restored at all.
//
// A snapshot holding a restorable custom this node does not model (the
// x-pack customs), or a persistent setting
// outside the modelled set, is refused (feature_not_supported) before
// anything is restored, as is a cluster holding such a custom of its own
// (the restore would remove it).

use es_codec::smile::SmileValue;

use crate::cluster_settings::{is_modelled, validate_value, FlatSettings, ARCHIVED_SETTINGS_PREFIX};
use crate::errors::EsException;
use crate::index_templates::ComposableIndexTemplate;
use crate::ingest::{pipelines_of, PipelineConfiguration, INGEST_CUSTOM};
use crate::indices::IndicesService;
use crate::legacy_templates::IndexTemplateMetadata;
use crate::stored_scripts::{scripts_of, StoredScriptSource, STORED_SCRIPTS_CUSTOM};
use es_codec::index_metadata::SettingValue;
use crate::templates::{load_template_order, ComponentTemplate, COMPONENT_TEMPLATE_CUSTOM, INDEX_TEMPLATE_CUSTOM};

/// Metadata's own fields in the snapshot's single-project form
const METADATA_FIELDS: [&str; 5] = ["version", "cluster_uuid", "cluster_uuid_committed", "cluster_coordination", "reserved_state"];
/// DataStreamMetadata: in the snapshot, but not restorable (data streams
/// are restored with their indices)
const DATA_STREAM_CUSTOM: &str = "data_stream";
/// The restorable customs this node models
const RESTORABLE_CUSTOMS: [&str; 4] = [COMPONENT_TEMPLATE_CUSTOM, INDEX_TEMPLATE_CUSTOM, INGEST_CUSTOM, STORED_SCRIPTS_CUSTOM];
/// Project customs of the cluster that are not restorable (not in the
/// SNAPSHOT context, or DataStreamMetadata)
const PROJECT_CUSTOMS_KEPT: [&str; 3] = ["index-graveyard", "repositories", DATA_STREAM_CUSTOM];
/// Cluster customs of the cluster that are not restorable
const CLUSTER_CUSTOMS_KEPT: [&str; 1] = ["desired_nodes"];

fn unsupported_custom(name: &str) -> EsException {
    EsException::not_supported(format!("restoring the cluster state custom [{name}] of a snapshot is not supported yet"))
}

/// The global state a snapshot holds, read for restoring (the snapshot's
/// Metadata, parsed): everything in the cluster's stored form.
#[derive(Debug, Clone, Default)]
pub struct GlobalStateToRestore {
    pub persistent_settings: FlatSettings,
    /// the legacy templates, in the snapshot's order
    pub legacy_templates: Vec<(String, SmileValue)>,
    /// each restorable custom the snapshot holds: its entries, in the
    /// snapshot's order
    pub customs: Vec<(String, Vec<(String, SmileValue)>)>,
    /// the snapshot's IngestMetadata, when it holds one
    pub ingest: Option<Vec<PipelineConfiguration>>,
    /// the snapshot's ScriptMetadata, when it holds one
    pub stored_scripts: Option<Vec<(String, StoredScriptSource)>>,
    /// the snapshot's cluster scoped persistent tasks, in their stored
    /// form, when it holds some
    pub persistent_tasks: Option<SmileValue>,
}

/// Settings.toXContent of the persistent settings, read back flat
fn flat_settings(v: &SmileValue, prefix: &str, out: &mut FlatSettings) {
    let text = |v: &SmileValue| match v {
        SmileValue::String(s) => Some(s.clone()),
        SmileValue::Bool(b) => Some(b.to_string()),
        SmileValue::Int(i) => Some(i.to_string()),
        SmileValue::Long(l) => Some(l.to_string()),
        _ => None,
    };
    match v {
        SmileValue::Object(fields) => {
            for (k, child) in fields {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flat_settings(child, &key, out);
            }
        }
        SmileValue::Array(items) => {
            out.insert(prefix.to_string(), SettingValue::List(items.iter().filter_map(text).collect()));
        }
        scalar => {
            if let Some(t) = text(scalar) {
                out.insert(prefix.to_string(), SettingValue::Str(t));
            }
        }
    }
}

/// A template map custom's entries ({custom: {name: template}}), each
/// parsed and written in the cluster's stored form
fn template_entries(
    name: &str,
    v: &SmileValue,
    convert: &dyn Fn(&str, &SmileValue) -> Result<SmileValue, EsException>,
) -> Result<Vec<(String, SmileValue)>, EsException> {
    let Some(SmileValue::Object(entries)) = v.get(name) else {
        return Err(EsException::internal(format!("the snapshot's [{name}] custom holds no [{name}] map")));
    };
    entries.iter().map(|(k, t)| Ok((k.clone(), convert(k, t)?))).collect()
}

/// Metadata.fromXContent over the snapshot's global metadata blob body
/// (`{"meta-data": {...}}`): the parts a restore of the global state
/// applies.
pub fn global_state_from_snapshot(doc: &SmileValue) -> Result<GlobalStateToRestore, EsException> {
    let Some(SmileValue::Object(fields)) = doc.get("meta-data") else {
        return Err(EsException::internal("the snapshot's global metadata holds no [meta-data]"));
    };
    let mut out = GlobalStateToRestore::default();
    for (k, v) in fields {
        match k.as_str() {
            name if METADATA_FIELDS.contains(&name) => {}
            "settings" => flat_settings(v, "", &mut out.persistent_settings),
            "templates" => {
                let SmileValue::Object(entries) = v else {
                    return Err(EsException::internal("the snapshot's [templates] is not an object"));
                };
                for (name, t) in entries {
                    let parsed = IndexTemplateMetadata::from_gateway(t).map_err(|u| u.into_legacy_template_exception(name))?;
                    out.legacy_templates.push((name.clone(), parsed.to_gateway()));
                }
            }
            DATA_STREAM_CUSTOM => {}
            COMPONENT_TEMPLATE_CUSTOM => {
                let entries = template_entries(k, v, &|name, t| {
                    ComponentTemplate::from_gateway(t).map(|c| c.to_gateway()).map_err(|u| u.into_exception(name))
                })?;
                out.customs.push((k.clone(), entries));
            }
            INDEX_TEMPLATE_CUSTOM => {
                let entries = template_entries(k, v, &|_, t| Ok(ComposableIndexTemplate::from_gateway(t).to_gateway()))?;
                out.customs.push((k.clone(), entries));
            }
            INGEST_CUSTOM => out.ingest = Some(pipelines_of(v)),
            STORED_SCRIPTS_CUSTOM => out.stored_scripts = Some(scripts_of(v)),
            "persistent_tasks" => {
                // Metadata.Builder splits the combined tasks by their
                // executors' scope: the health node task is the only one
                // this node runs, and it is cluster scoped
                let tasks = crate::persistent_tasks::ClusterPersistentTasks::from_gateway(v)?;
                if let Some(t) = tasks.tasks.iter().find(|t| t.task_name != crate::persistent_tasks::HEALTH_NODE_TASK) {
                    return Err(EsException::not_supported(format!(
                        "restoring the persistent task [{}] of a snapshot is not supported yet",
                        t.task_name
                    )));
                }
                out.persistent_tasks = Some(tasks.to_gateway());
            }
            other => return Err(unsupported_custom(other)),
        }
    }
    // AbstractScopedSettings.validateUpdate: each modelled setting's value
    for (key, value) in &out.persistent_settings {
        if key.starts_with(ARCHIVED_SETTINGS_PREFIX) {
            continue;
        }
        if !is_modelled(key) {
            return Err(EsException::not_supported(format!(
                "restoring the persistent cluster setting [{key}] of a snapshot is not supported yet"
            )));
        }
        let text = match value {
            SettingValue::Str(s) => s.clone(),
            SettingValue::List(l) => l.join(","),
        };
        validate_value(key, &text)?;
    }
    Ok(out)
}

impl IndicesService {
    /// The cluster's customs a restore of the global state would remove
    /// without being able to put them back: refused before any restore
    /// starts.
    pub fn check_global_state_restorable(&self) -> Result<(), EsException> {
        let gateway = self.gateway.lock().unwrap();
        for (k, _) in gateway.project_fields() {
            match k.as_str() {
                "templates" => {}
                name if PROJECT_CUSTOMS_KEPT.contains(&name) || RESTORABLE_CUSTOMS.contains(&name) => {}
                other => return Err(unsupported_custom(other)),
            }
        }
        if let Some(SmileValue::Object(fields)) = gateway.global_metadata().and_then(|g| g.get("meta-data")) {
            for (k, _) in fields {
                match k.as_str() {
                    "version" | "cluster_uuid" | "cluster_uuid_committed" | "cluster_coordination" | "settings" | "projects"
                    | "reserved_state" => {}
                    // restorable: replaced by the snapshot's tasks, then
                    // assigned again
                    crate::persistent_tasks::TYPE => {}
                    name if CLUSTER_CUSTOMS_KEPT.contains(&name) => {}
                    other => return Err(unsupported_custom(other)),
                }
            }
        }
        Ok(())
    }

    /// RestoreSnapshotStateTask.applyGlobalStateRestore: the persistent
    /// settings replaced, the legacy templates put, the restorable customs
    /// replaced; then the state is published.
    pub fn restore_global_state(&self, state: &GlobalStateToRestore) -> Result<(), EsException> {
        let publish_failed = |e: crate::engine::BoxErr| EsException::internal(format!("failed to publish the cluster state: {e}"));
        let mut gateway = self.gateway.task();
        let mut settings = self.cluster_settings();
        settings.persistent = state.persistent_settings.clone();
        settings.validate_update()?;
        gateway.set_persistent_settings(&settings.persistent).map_err(publish_failed)?;
        // the legacy templates: put, the others kept
        let mut entries = gateway.legacy_templates();
        for (name, t) in &state.legacy_templates {
            match entries.iter_mut().find(|(k, _)| k == name) {
                Some((_, slot)) => *slot = t.clone(),
                None => entries.push((name.clone(), t.clone())),
            }
        }
        gateway.store_legacy_templates(entries)?;
        // removeCustomIf(isRestorable), then the snapshot's restorable
        // customs, each map as fromXContent built it
        match &state.ingest {
            Some(pipelines) => gateway.set_ingest_pipelines(pipelines.clone())?,
            None => gateway.remove_ingest_custom()?,
        }
        match &state.stored_scripts {
            Some(scripts) => gateway.set_stored_scripts(scripts.clone())?,
            None => gateway.remove_stored_scripts_custom()?,
        }
        for custom in [COMPONENT_TEMPLATE_CUSTOM, INDEX_TEMPLATE_CUSTOM] {
            match state.customs.iter().find(|(k, _)| k == custom) {
                Some((_, entries)) => {
                    let mut project = SmileValue::Object(vec![(
                        custom.to_string(),
                        SmileValue::Object(vec![(custom.to_string(), SmileValue::Object(entries.clone()))]),
                    )]);
                    let order = load_template_order(&mut project, custom);
                    let Some(SmileValue::Object(ordered)) = project.get(custom).and_then(|c| c.get(custom)) else {
                        unreachable!("built above")
                    };
                    gateway.store_template_entries(custom, order, ordered.clone())?;
                }
                None => gateway.remove_template_custom(custom).map_err(publish_failed)?,
            }
        }
        // the cluster's persistent tasks: the snapshot's, unassigned (the
        // caller assigns them again)
        gateway.set_cluster_custom(crate::persistent_tasks::TYPE, state.persistent_tasks.clone()).map_err(publish_failed)?;
        gateway.persistent_tasks = None;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        *self.cluster_settings.write().unwrap() = settings;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::smile_gen::SmileGenerator;

    fn tree(json: &str) -> SmileValue {
        let mut g = SmileGenerator::new();
        g.json(&serde_json::from_str(json).unwrap());
        es_codec::smile::decode_tree(&g.finish()).unwrap()
    }

    #[test]
    fn the_snapshot_form_is_read_for_restoring() {
        let doc = tree(
            r#"{"meta-data":{"version":3,"cluster_uuid":"u","cluster_uuid_committed":true,"cluster_coordination":{},
            "settings":{"search.default_keep_alive":"2m"},
            "templates":{"t1":{"order":1,"index_patterns":["a*"],"settings":{},"mappings":{},"aliases":{}}},
            "component_template":{"component_template":{"c1":{"template":{"settings":{"index":{"number_of_shards":"1"}}}}}},
            "data_stream":{"data_stream":{},"data_stream_aliases":{}},"reserved_state":{}}}"#,
        );
        let state = global_state_from_snapshot(&doc).unwrap();
        assert_eq!(state.persistent_settings.get("search.default_keep_alive"), Some(&SettingValue::Str("2m".into())));
        assert_eq!(state.legacy_templates.len(), 1);
        assert_eq!(state.customs.len(), 1);
        assert_eq!(state.customs[0].0, COMPONENT_TEMPLATE_CUSTOM);
    }

    #[test]
    fn unknown_customs_and_settings_are_refused() {
        let doc = tree(r#"{"meta-data":{"some_xpack_custom":{"x":{}}}}"#);
        assert_eq!(global_state_from_snapshot(&doc).unwrap_err().error_type, "feature_not_supported");
        let doc = tree(r#"{"meta-data":{"stored_scripts":{"s":{"lang":"painless","source":"1"},"empty":{"lang":"painless"}}}}"#);
        let scripts = global_state_from_snapshot(&doc).unwrap().stored_scripts.unwrap();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].1.source, "1");
        let doc = tree(r#"{"meta-data":{"ingest":{"pipeline":[{"id":"p","config":{"processors":[]}}]}}}"#);
        assert_eq!(global_state_from_snapshot(&doc).unwrap().ingest.unwrap()[0].id, "p");
        let doc = tree(r#"{"meta-data":{"settings":{"some.unknown.setting":"x"}}}"#);
        assert_eq!(global_state_from_snapshot(&doc).unwrap_err().error_type, "feature_not_supported");
    }
}
