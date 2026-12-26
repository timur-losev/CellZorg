// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/script/:
//   ScriptMetadata.java (TYPE, Builder.storeScript/deleteScript,
//     fromXContent, toXContentChunked)
//   StoredScriptSource.java (toXContent, fromXContent with ignoreEmpty)
//   ScriptService.java (putStoredScript's and deleteStoredScript's cluster
//     state update tasks, getScriptFromClusterState, getStoredScript)
//
// The stored scripts of the default project: the "stored_scripts" project
// custom ({id: {"lang", "source", "options"?}}), its put and delete tasks
// and the lookups that read it. ScriptMetadata keeps its scripts in a
// java.util.HashMap: they are listed here in the order a HashMap filled
// with them iterates.

use es_codec::smile::SmileValue;

use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::indices::IndicesService;

/// ScriptMetadata.TYPE
pub const STORED_SCRIPTS_CUSTOM: &str = "stored_scripts";

/// StoredScriptSource: a script's language, source and compiler options
/// (at most the content type of a template given as an object)
#[derive(Clone, Debug, PartialEq)]
pub struct StoredScriptSource {
    pub lang: String,
    pub source: String,
    pub options: Vec<(String, String)>,
}

impl StoredScriptSource {
    /// StoredScriptSource.toXContent: lang, source, and the options when
    /// there are any, as JSON
    pub fn to_json(&self) -> String {
        let text = |s: &str| serde_json::Value::String(s.to_string()).to_string();
        let mut out = format!(r#"{{"lang":{},"source":{}"#, text(&self.lang), text(&self.source));
        if !self.options.is_empty() {
            let options: Vec<String> = self.options.iter().map(|(k, v)| format!("{}:{}", text(k), text(v))).collect();
            out.push_str(&format!(r#","options":{{{}}}"#, options.join(",")));
        }
        out.push('}');
        out
    }

    fn to_smile(&self) -> SmileValue {
        let mut fields = vec![
            ("lang".to_string(), SmileValue::String(self.lang.clone())),
            ("source".to_string(), SmileValue::String(self.source.clone())),
        ];
        if !self.options.is_empty() {
            let options = self.options.iter().map(|(k, v)| (k.clone(), SmileValue::String(v.clone()))).collect();
            fields.push(("options".to_string(), SmileValue::Object(options)));
        }
        SmileValue::Object(fields)
    }
}

/// ScriptMetadata.fromXContent over the custom's body: each id's
/// StoredScriptSource (fromXContent with ignoreEmpty: a missing source is
/// empty), a script whose source is empty dropped
pub(crate) fn scripts_of(custom: &SmileValue) -> Vec<(String, StoredScriptSource)> {
    let mut out = Vec::new();
    let SmileValue::Object(entries) = custom else {
        return out;
    };
    for (id, body) in entries {
        let text = |k: &str| body.get(k).and_then(SmileValue::as_str).map(str::to_string);
        let (Some(lang), source) = (text("lang"), text("source").unwrap_or_default()) else {
            continue;
        };
        if source.is_empty() {
            continue;
        }
        let options = match body.get("options") {
            Some(SmileValue::Object(o)) => {
                o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect()
            }
            _ => Vec::new(),
        };
        out.push((id.clone(), StoredScriptSource { lang, source, options }));
    }
    hash_ordered(out)
}

/// The scripts in the order a java.util.HashMap holding them iterates
fn hash_ordered(scripts: Vec<(String, StoredScriptSource)>) -> Vec<(String, StoredScriptSource)> {
    let keys: Vec<&str> = scripts.iter().map(|(id, _)| id.as_str()).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&keys);
    let mut slots: Vec<Option<(String, StoredScriptSource)>> = scripts.into_iter().map(Some).collect();
    order.into_iter().map(|i| slots[i].take().expect("each index once")).collect()
}

impl GatewayState {
    /// The default project's ScriptMetadata (None: the custom is absent)
    pub(crate) fn stored_scripts(&self) -> Option<Vec<(String, StoredScriptSource)>> {
        Some(scripts_of(self.project()?.get(STORED_SCRIPTS_CUSTOM)?))
    }

    /// ProjectMetadata.Builder.removeCustom(ScriptMetadata.TYPE)
    pub(crate) fn remove_stored_scripts_custom(&mut self) -> Result<(), EsException> {
        if let SmileValue::Object(fields) = self.project_mut().map_err(|e| EsException::internal(e.to_string()))? {
            fields.retain(|(k, _)| k != STORED_SCRIPTS_CUSTOM);
        }
        Ok(())
    }

    /// ProjectMetadata.Builder.putCustom(ScriptMetadata.TYPE, ...)
    pub(crate) fn set_stored_scripts(&mut self, scripts: Vec<(String, StoredScriptSource)>) -> Result<(), EsException> {
        let fields = hash_ordered(scripts).into_iter().map(|(id, s)| (id, s.to_smile())).collect();
        self.set_project_custom(STORED_SCRIPTS_CUSTOM, SmileValue::Object(fields)).map_err(|e| EsException::internal(e.to_string()))
    }
}

fn publish_failed(e: crate::engine::BoxErr) -> EsException {
    EsException::internal(format!("failed to publish the cluster state: {e}"))
}

impl IndicesService {
    /// The stored scripts, in their HashMap order (none without the custom)
    pub fn stored_scripts(&self) -> Vec<(String, StoredScriptSource)> {
        self.gateway.lock().unwrap().stored_scripts().unwrap_or_default()
    }

    /// ScriptService.getStoredScript: the script stored under `id`
    pub fn stored_script(&self, id: &str) -> Option<StoredScriptSource> {
        self.stored_scripts().into_iter().find(|(i, _)| i == id).map(|(_, s)| s)
    }

    /// ScriptService.putStoredScript's cluster state update task:
    /// ScriptMetadata.putStoredScript, then the publication
    pub fn put_stored_script(&self, id: &str, source: StoredScriptSource) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut scripts = gateway.stored_scripts().unwrap_or_default();
        match scripts.iter_mut().find(|(i, _)| i == id) {
            Some(slot) => slot.1 = source,
            None => scripts.push((id.to_string(), source)),
        }
        gateway.set_stored_scripts(scripts)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }

    /// ScriptService.deleteStoredScript's cluster state update task:
    /// ScriptMetadata.Builder.deleteScript, then the publication
    pub fn delete_stored_script(&self, id: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut scripts = gateway.stored_scripts().unwrap_or_default();
        let Some(at) = scripts.iter().position(|(i, _)| i == id) else {
            return Err(EsException::new(
                "resource_not_found_exception",
                format!("stored script [{id}] does not exist and cannot be deleted"),
                404,
            ));
        };
        scripts.remove(at);
        gateway.set_stored_scripts(scripts)?;
        gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(s: &str) -> StoredScriptSource {
        StoredScriptSource { lang: "painless".into(), source: s.into(), options: Vec::new() }
    }

    #[test]
    fn empty_sources_are_dropped_when_read() {
        let custom = SmileValue::Object(vec![
            ("a".into(), source("1").to_smile()),
            ("b".into(), SmileValue::Object(vec![("lang".into(), SmileValue::String("painless".into()))])),
        ]);
        let scripts = scripts_of(&custom);
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].0, "a");
    }

    #[test]
    fn options_render_only_when_present() {
        assert_eq!(source("x").to_json(), r#"{"lang":"painless","source":"x"}"#);
        let with = StoredScriptSource { options: vec![("content_type".into(), "application/json".into())], ..source("x") };
        assert_eq!(with.to_json(), r#"{"lang":"painless","source":"x","options":{"content_type":"application/json"}}"#);
    }
}
