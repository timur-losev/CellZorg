// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/data-streams/src/main/java/org/elasticsearch/datastreams/:
//   rest/RestGetDataStreamSettingsAction.java, rest/RestUpdateDataStreamSettingsAction.java,
//   action/TransportGetDataStreamSettingsAction.java, action/TransportUpdateDataStreamSettingsAction.java
// and server/src/main/java/org/elasticsearch/:
//   action/datastreams/GetDataStreamSettingsAction.java (Response, DataStreamSettingsResponse.toXContent),
//   action/datastreams/UpdateDataStreamSettingsAction.java (Response, DataStreamSettingsResponse,
//     IndicesSettingsResult and IndexSettingError toXContent),
//   common/settings/Settings.java (fromXContent, toXContent)
//
// The data stream settings API: GET and PUT /_data_stream/{name}/_settings.
// The names resolve with IndicesOptions.DEFAULT. An update stores the
// settings in the data stream, then applies each one's effective value to
// the backing indices its kind names: the write index, all of them, or
// none. Each data stream's update succeeds or fails on its own, and so does
// each index's, a failure reported in its entry.

use std::collections::BTreeMap;

use core_codec_lucene::java_hash::JavaHashSet;
use es_data::json::{parse_prefix, JVal};
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::indices::SettingsUpdate;
use es_index::settings::SettingRaw;
use es_index::templates::TemplateSettings;
use es_codec::index_metadata::SettingValue;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::Cursor;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::Project;
use crate::rest::RestRequest;
use crate::settings_xcontent::to_xcontent_nullable;

/// The settings applied to the data stream and its write index
const APPLY_TO_WRITE_INDEX: &[&str] = &["index.number_of_replicas"];
/// The settings applied to the data stream and all its backing indices
const APPLY_TO_ALL_BACKING_INDICES: &[&str] = &["index.lifecycle.name", "index.lifecycle.prefer_ilm", "index.refresh_interval"];
/// The settings applied to the data stream only (its next backing index)
const APPLY_TO_DATA_STREAM_ONLY: &[&str] = &["index.number_of_shards"];

/// The data stream names a request's expression resolves to
/// (IndexNameExpressionResolver.dataStreamNames with IndicesOptions.DEFAULT).
fn data_stream_names(node: &Node, names: &[String]) -> Result<Vec<String>, EsException> {
    let project = Project::from_node(node)?;
    crate::data_streams::data_stream_names(&project, IndicesOptions::STRICT_EXPAND_OPEN, names)
}

/// Settings.toXContent without flat_settings, as an object.
fn settings_object(settings: &TemplateSettings) -> String {
    format!("{{{}}}", to_xcontent_nullable(settings.iter().map(|(k, v)| (k, v.as_ref())), false))
}

/// RestGetDataStreamSettingsAction: GET /_data_stream/{name}/_settings
pub fn get_data_stream_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    req.finish_prepare()?;
    let selected = data_stream_names(node, &names)?;
    let indices = node.indices_service()?;
    let mut entries = Vec::with_capacity(selected.len());
    for name in &selected {
        let (own, effective) = indices.data_stream_settings(name)?;
        entries.push(format!(
            r#"{{"name":{},"settings":{},"effective_settings":{}}}"#,
            string(name),
            settings_object(&own),
            settings_object(&effective)
        ));
    }
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, entries.join(","))))
}

/// Settings.fromXContent over the request body: an object, nested objects
/// as dotted keys, nulls kept.
fn parse_body(body: &[u8]) -> Result<TemplateSettings, EsException> {
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    if !matches!(root.val, JVal::Obj(_)) {
        return Err(EsException::parsing(
            root.line,
            root.column,
            format!("Failed to parse object: expecting token of type [START_OBJECT] but found [{}]", root.val.token_name()),
        ));
    }
    let mut c = Cursor::new(&root);
    c.next();
    crate::templates::parse_settings(&mut c)
}

/// One data stream's entry of UpdateDataStreamSettingsAction.Response.
struct Entry {
    name: String,
    error: Option<String>,
    settings: TemplateSettings,
    effective: TemplateSettings,
    only: Vec<String>,
    write: Vec<String>,
    backing: Vec<String>,
    index_errors: Vec<(String, String)>,
}

impl Entry {
    fn failed(name: &str, error: String) -> Entry {
        Entry {
            name: name.to_string(),
            error: Some(error),
            settings: TemplateSettings::new(),
            effective: TemplateSettings::new(),
            only: Vec::new(),
            write: Vec::new(),
            backing: Vec::new(),
            index_errors: Vec::new(),
        }
    }

    /// DataStreamSettingsResponse.toXContent
    fn render(&self) -> String {
        let list = |l: &[String]| format!("[{}]", l.iter().map(|s| string(s)).collect::<Vec<_>>().join(","));
        let mut out = format!(r#"{{"name":{},"applied_to_data_stream":{}"#, string(&self.name), self.error.is_none());
        if let Some(e) = &self.error {
            out.push_str(&format!(r#","error":{}"#, string(e)));
        }
        out.push_str(&format!(
            r#","settings":{},"effective_settings":{},"index_settings_results":{{"applied_to_data_stream_only":{},"applied_to_data_stream_and_write_indices":{},"applied_to_data_stream_and_backing_indices":{}"#,
            settings_object(&self.settings),
            settings_object(&self.effective),
            list(&self.only),
            list(&self.write),
            list(&self.backing)
        ));
        if !self.index_errors.is_empty() {
            let errors: Vec<String> =
                self.index_errors.iter().map(|(i, e)| format!(r#"{{"index":{},"error":{}}}"#, string(i), string(e))).collect();
            out.push_str(&format!(r#","errors":[{}]"#, errors.join(",")));
        }
        out.push_str("}}");
        out
    }
}

/// RestUpdateDataStreamSettingsAction: PUT /_data_stream/{name}/_settings
pub fn put_data_stream_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let settings = parse_body(req.required_content()?)?;
    let dry_run = req.param_as_bool("dry_run", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    req.finish_prepare()?;
    let selected = data_stream_names(node, &names)?;
    let entries: Vec<String> = selected.iter().map(|name| update_single_data_stream(node, name, &settings, dry_run).map(|e| e.render())).collect::<Result<_, _>>()?;
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, entries.join(","))))
}

/// TransportUpdateDataStreamSettingsAction.updateSingleDataStream
fn update_single_data_stream(node: &Node, name: &str, overrides: &TemplateSettings, dry_run: bool) -> Result<Entry, EsException> {
    // the settings of none of the three kinds, in HashSet order
    let mut reject = JavaHashSet::new();
    for key in overrides.keys() {
        let k = key.as_str();
        if !APPLY_TO_WRITE_INDEX.contains(&k) && !APPLY_TO_ALL_BACKING_INDICES.contains(&k) && !APPLY_TO_DATA_STREAM_ONLY.contains(&k) {
            reject.insert(k);
        }
    }
    if !reject.is_empty() {
        let names: Vec<&str> = reject.iter().collect();
        return Ok(Entry::failed(name, format!("Cannot set the following settings on a data stream: [{}]", names.join(","))));
    }
    let indices = node.indices_service()?;
    let system = indices
        .data_stream_custom()
        .as_ref()
        .and_then(|c| c.get(es_index::data_streams::DATA_STREAM_CUSTOM))
        .and_then(|d| d.get(name))
        .is_some_and(|ds| matches!(ds.get("system"), Some(es_codec::smile::SmileValue::Bool(true))));
    if system {
        return Ok(Entry::failed(name, "Cannot update a system data stream".to_string()));
    }
    let updated = match indices.update_data_stream_settings(name, overrides, dry_run) {
        Ok(u) => u,
        Err(e) => return Ok(Entry::failed(name, e.reason)),
    };
    // updateSettingsOnIndices: each setting's effective value, for the
    // write index or for all backing indices (a missing one is null, which
    // resets the index's setting)
    let effective_value = |k: &str| match updated.effective.get(k) {
        Some(Some(SettingValue::Str(s))) => SettingRaw::Str(s.clone()),
        Some(Some(SettingValue::List(l))) => SettingRaw::List(l.clone()),
        _ => SettingRaw::Null,
    };
    let mut entry = Entry {
        name: name.to_string(),
        error: None,
        settings: updated.settings.clone(),
        effective: updated.effective.clone(),
        only: Vec::new(),
        write: Vec::new(),
        backing: Vec::new(),
        index_errors: Vec::new(),
    };
    let mut to_write: BTreeMap<String, SettingRaw> = BTreeMap::new();
    let mut to_others: BTreeMap<String, SettingRaw> = BTreeMap::new();
    for key in overrides.keys() {
        let k = key.as_str();
        if APPLY_TO_WRITE_INDEX.contains(&k) {
            to_write.insert(key.clone(), effective_value(k));
            entry.write.push(key.clone());
        } else if APPLY_TO_ALL_BACKING_INDICES.contains(&k) {
            to_write.insert(key.clone(), effective_value(k));
            to_others.insert(key.clone(), effective_value(k));
            entry.backing.push(key.clone());
        } else if APPLY_TO_DATA_STREAM_ONLY.contains(&k) {
            entry.only.push(key.clone());
        }
    }
    let write_index = updated.indices.last().cloned();
    let project = Project::from_node(node)?;
    for index in &updated.indices {
        let settings = if Some(index) == write_index.as_ref() { &to_write } else { &to_others };
        if settings.is_empty() {
            continue;
        }
        // updateSettingsOnSingleIndex: a METADATA_WRITE block is this
        // index's error; a dry run goes no further
        if let Err(e) = project.check_blocks(BlockLevel::MetadataWrite, std::slice::from_ref(index)) {
            entry.index_errors.push((index.clone(), e.reason));
            continue;
        }
        if dry_run {
            continue;
        }
        // OnExisting.OVERWRITE, OnStaticSetting.REOPEN_INDICES
        let update = SettingsUpdate { settings: settings.clone(), preserve_existing: false, reopen: true };
        if let Err(e) = indices.update_settings(std::slice::from_ref(index), &update) {
            entry.index_errors.push((index.clone(), e.reason));
        }
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_reads_as_dotted_settings_with_nulls() {
        let s = parse_body(br#"{"index":{"number_of_shards":2,"lifecycle":{"name":null}}}"#).unwrap();
        assert_eq!(s.get("index.number_of_shards"), Some(&Some(SettingValue::Str("2".into()))));
        assert_eq!(s.get("index.lifecycle.name"), Some(&None));
        let e = parse_body(b"[]").unwrap_err();
        assert_eq!(e.reason, "Failed to parse object: expecting token of type [START_OBJECT] but found [START_ARRAY]");
    }

    #[test]
    fn a_failed_entry_renders_empty_results() {
        let e = Entry::failed("d", "Cannot update a system data stream".into());
        assert_eq!(
            e.render(),
            r#"{"name":"d","applied_to_data_stream":false,"error":"Cannot update a system data stream","settings":{},"effective_settings":{},"index_settings_results":{"applied_to_data_stream_only":[],"applied_to_data_stream_and_write_indices":[],"applied_to_data_stream_and_backing_indices":[]}}"#
        );
    }
}
