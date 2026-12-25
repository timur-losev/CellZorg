// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestCreateDataStreamAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportCreateDataStreamAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestGetDataStreamsAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportGetDataStreamsAction.java
//     (innerOperation: the temporal ranges; collectIndexSettingsValues, getDataStreams)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (isMinimumLifecycleApplicable, getEffectiveDataLifecycle)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamLifecycleSettings.java
//     (minimumLifecycleEnabled)
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestMigrateToDataStreamAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportMigrateToDataStreamAction.java
//   server/src/main/java/org/elasticsearch/action/datastreams/MigrateToDataStreamAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestDeleteDataStreamAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportDeleteDataStreamAction.java
//     (removeDataStream)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateDataStreamService.java
//     (createDataStream(request, listener): acknowledged once the first backing
//     index's primaries are active)
//   server/src/main/java/org/elasticsearch/action/datastreams/GetDataStreamAction.java
//     (Request's indices options, Response.DataStreamInfo.toXContent, ManagedBy)
//   server/src/main/java/org/elasticsearch/action/datastreams/DeleteDataStreamAction.java
//     (Request's indices options)
//   server/src/main/java/org/elasticsearch/action/datastreams/DataStreamsActionUtil.java
//     (getDataStreamNames, updateIndicesOptions)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (lifecycleManagedBy, getFailuresLifecycle, isInternal)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamLifecycleSettings.java
//     (FAILURES_DEFAULT_RETENTION)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamLifecycle.java
//     (toXContent with the effective retention, getEffectiveDataRetentionWithSource)
//
// The data stream APIs of the data-streams module. Creating one: PUT
// /_data_stream/{name} with master_timeout and timeout; the data stream
// and its first backing index are made by es-index (data_streams.rs).
// Getting them: GET /_data_stream[/{name}], each data stream as stored with
// its health, template, lifecycle and the backing indices' lifecycle
// properties, the lifecycles with the global retention. This node has no
// ILM: no index or template holds an ILM policy.
// The failure store shows as its options say, with the failures lifecycle
// and the default failures retention; verbose adds the maximum timestamp
// the data streams stats API finds. Refused explicitly: data streams with
// auto sharding events. A time_series data stream shows its temporal
// ranges.
// Deleting them: DELETE /_data_stream/{name}, the data streams removed with
// their indices in one cluster state update.

use es_codec::index_metadata::SettingValue;
use es_index::errors::EsException;
use es_index::lifecycle_template::{effective_retention, GlobalRetention};
use serde_json::{Map, Value};

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::resolver::Project;
use crate::rest::RestRequest;

/// GetDataStreamAction.Request's indices options: unavailable targets are
/// errors, aliases do not resolve, wildcards match open and closed data
/// streams but not hidden ones, empty expressions allowed.
const GET_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: true,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: true,
};

/// DeleteDataStreamAction.Request's indices options: as the get request's,
/// hidden ones excluded, with neither aliases to several indices nor
/// selectors.
pub(crate) const DELETE_OPTIONS: IndicesOptions = IndicesOptions {
    allow_alias_to_multiple_indices: false,
    allow_selectors: false,
    ..GET_OPTIONS
};

/// GetDataStreamAction.Response.ManagedBy display values
const MANAGED_BY_LIFECYCLE: &str = "Data stream lifecycle";
const MANAGED_BY_UNMANAGED: &str = "Unmanaged";

/// DataStreamsActionUtil.getDataStreamNames: the options matching open
/// data streams whatever expand_wildcards says, then the data stream names
/// the expressions resolve to.
pub(crate) fn data_stream_names(project: &Project, mut options: IndicesOptions, names: &[String]) -> Result<Vec<String>, EsException> {
    options.match_open = true;
    crate::resolver::data_stream_names(project, options, names)
}

/// RestMigrateToDataStreamAction: POST /_data_stream/_migrate/{name}; the
/// response waits for the write index's primaries (ActiveShardCount
/// .DEFAULT), active here once the migration is published.
pub fn migrate_to_data_stream(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let name = req.param("name").unwrap_or_default();
    req.finish_prepare()?;
    let started = std::time::Instant::now();
    node.indices_service()?.migrate_to_data_stream(&name)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, true, started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// RestCreateDataStreamAction: PUT /_data_stream/{name}
pub fn create_data_stream(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("name").unwrap_or_default();
    // RestUtils.getMasterNodeTimeout, getAckTimeout
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    let indices = node.indices_service()?;
    let started = std::time::Instant::now();
    indices.create_data_stream(&name, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)?;
    // an acknowledged creation waits for the backing index's primaries,
    // active here when the index is created; the response says whether
    // the cluster state was acknowledged
    let acknowledged = crate::ack::acknowledged(ack_timeout, true, started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// RestGetDataStreamsAction: GET /_data_stream[/{name}]
pub fn get_data_streams(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let options = IndicesOptions::from_request(req, GET_OPTIONS)?;
    let verbose = req.param_as_bool("verbose", false)?;
    req.finish_prepare()?;
    // verbose: the data streams stats of the request's names first, their
    // maximum timestamps by data stream
    let maximum_timestamps = match verbose {
        true => Some(crate::data_streams_stats::maximum_timestamps(node, &names)?),
        false => None,
    };
    let project = Project::from_node(node)?;
    let mut selected = data_stream_names(&project, options, &names)?;
    selected.sort();
    let indices = node.indices_service()?;
    let custom = indices.data_stream_custom();
    let mut out = Vec::with_capacity(selected.len());
    for name in &selected {
        let Some(stored) = custom.as_ref().and_then(|c| c.get("data_stream")).and_then(|s| s.get(name)) else {
            return Err(EsException::internal(format!("data stream [{name}] is not in the project")));
        };
        let maximum_timestamp = maximum_timestamps.as_ref().and_then(|m| m.iter().find(|(n, _)| n == name)).map(|(_, t)| *t);
        out.push(data_stream_info(&project, &indices, name, &stored.to_json(), include_defaults, maximum_timestamp)?);
    }
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, out.join(","))))
}

/// A boolean index setting, `default` when absent.
fn bool_setting(settings: &crate::settings_xcontent::Settings, key: &str, default: bool) -> bool {
    match settings.get(key) {
        Some(SettingValue::Str(v)) => v == "true",
        _ => default,
    }
}

/// A list of `{"index_name", "index_uuid"}` as stored.
fn stored_indices(ds: &Value, field: &str) -> Vec<(String, String)> {
    ds.get(field)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|i| {
                    let s = |k: &str| i.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                    (s("index_name"), s("index_uuid"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// DataStreamLifecycle.toXContent with the effective retention parameter
/// (getEffectiveDataRetentionWithSource under the global retention, which
/// an internal data stream ignores) and, with include_defaults, the
/// default rollover evaluated for that retention.
pub(crate) fn lifecycle_xcontent(
    stored: &Map<String, Value>,
    include_defaults: bool,
    global: Option<&GlobalRetention>,
    internal: bool,
    failures: bool,
) -> Result<String, EsException> {
    let enabled = stored.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let retention = stored.get("data_retention").and_then(Value::as_str);
    let mut fields = vec![format!(r#""enabled":{enabled}"#)];
    if let Some(r) = retention {
        fields.push(format!(r#""data_retention":{}"#, string(r)));
    }
    let own = retention.map(|r| es_index::rollover::TimeValue::parse(r, "data_retention")).transpose()?;
    let (effective, source) = effective_retention(enabled, own.as_ref(), global, internal, failures);
    if let Some(e) = &effective {
        fields.push(format!(r#""effective_retention":{}"#, string(&e.string_rep())));
        fields.push(format!(r#""retention_determined_by":{}"#, string(source.display_name())));
    }
    for key in ["downsampling", "downsampling_method", "frozen_after"] {
        if let Some(v) = stored.get(key) {
            fields.push(format!("{}:{}", string(key), json_value(v)));
        }
    }
    if include_defaults {
        let rollover = es_index::lifecycle_template::default_rollover_json(effective.as_ref());
        fields.push(format!(r#""rollover":{}"#, json_value(&rollover)));
    }
    Ok(format!("{{{}}}", fields.join(",")))
}

/// TransportGetDataStreamsAction.innerOperation's temporal ranges of a
/// time_series data stream: the ranges of its time_series backing indices,
/// sorted by start then end, adjacent ones merged (a range overlapping the
/// one before is left out).
fn temporal_ranges(project: &Project, backing: &[(String, String)]) -> Vec<(i64, i64)> {
    let mut sorted: Vec<(i64, i64)> = backing
        .iter()
        .filter_map(|(index, _)| {
            let meta = project.indices.get(index)?;
            let text = |key: &str| meta.settings.get(key).map(es_index::templates::setting_value_text);
            if !text("index.mode").is_some_and(|m| m.eq_ignore_ascii_case("time_series")) {
                return None;
            }
            let bound = |key: &str| es_index::time_series::date_setting(key, &|k| text(k)).ok();
            Some((bound(es_index::time_series::INDEX_TIME_SERIES_START_TIME)?, bound(es_index::time_series::INDEX_TIME_SERIES_END_TIME)?))
        })
        .collect();
    sorted.sort();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    let mut current: Option<(i64, i64)> = None;
    for (start, end) in sorted {
        current = match current {
            None => Some((start, end)),
            Some((s, e)) if e == start => Some((s, end)),
            Some(range) if range.1 < start => {
                merged.push(range);
                Some((start, end))
            }
            keep => keep,
        };
    }
    merged.extend(current);
    merged
}

/// GetDataStreamAction.Response.DataStreamInfo.toXContent of one data
/// stream, with what TransportGetDataStreamsAction.innerOperation finds for
/// it.
fn data_stream_info(
    project: &Project,
    indices: &es_index::indices::IndicesService,
    name: &str,
    ds: &Value,
    include_defaults: bool,
    maximum_timestamp: Option<i64>,
) -> Result<String, EsException> {
    for unmodelled in ["auto_sharding", "failure_auto_sharding"] {
        if ds.get(unmodelled).is_some() {
            return Err(EsException::not_supported(format!(
                "getting data stream [{name}], which has [{unmodelled}], is not supported yet"
            )));
        }
    }
    let ds_index_mode = ds.get("index_mode").and_then(Value::as_str);
    let lifecycle = ds.get("lifecycle").and_then(Value::as_object);
    // DataStream.isMinimumLifecycleApplicable: a time_series data stream
    // without a lifecycle of its own takes the default lifecycle when
    // DataStreamLifecycleSettings.minimumLifecycleEnabled holds, which it
    // does by default where ILM registers data_streams.lifecycle.minimum
    // .enabled (the default distribution; the cluster setting is not taken
    // here)
    let minimum_lifecycle = lifecycle.is_none() && ds_index_mode == Some("time_series");
    let lifecycle_enabled = minimum_lifecycle || lifecycle.is_some_and(|l| l.get("enabled").and_then(Value::as_bool).unwrap_or(true));
    // the template, and the index mode and prefer_ilm its settings give
    let template = indices.data_stream_template(name)?;
    let (template_mode, template_prefer_ilm) = match &template {
        Some((_, settings)) => {
            let text = |k: &str| match settings.get(k) {
                Some(Some(v)) => Some(es_index::templates::setting_value_text(v)),
                _ => None,
            };
            // IndexMode.fromIndexSettingsWithoutValidation
            let mode = match text("index.mode") {
                Some(m) => es_index::settings::index_mode_from_string(&m).map(|m| m.name().to_string()).unwrap_or_else(|_| "standard".into()),
                None => "standard".to_string(),
            };
            (mode, text("index.lifecycle.prefer_ilm").map_or(true, |v| v == "true"))
        }
        None => (ds_index_mode.unwrap_or("standard").to_string(), true),
    };
    let backing = stored_indices(ds, "indices");
    let failures = stored_indices(ds, "failure_indices");
    // ClusterStateHealth over the backing indices: a copy unassigned on
    // this single node for each replica
    let yellow = backing.iter().any(|(n, _)| {
        project.indices.get(n).is_some_and(|m| !matches!(m.settings.get("index.number_of_replicas"), Some(SettingValue::Str(r)) if r == "0"))
    });
    let status = if yellow { "YELLOW" } else { "GREEN" };
    // getFailuresLifecycle: the configured failures lifecycle, else the
    // default (enabled) one, there being failure indices
    let failures_lifecycle_enabled = crate::data_stream_options::data_stream_failure_store(ds)
        .and_then(|f| f.lifecycle)
        .and_then(|l| l.to_json(false, false).get("enabled").and_then(Value::as_bool))
        .unwrap_or(true);
    // collectIndexSettingsValues
    let index_entries = |list: &[(String, String)], failure: bool| -> String {
        let entries: Vec<String> = list
            .iter()
            .map(|(index, uuid)| {
                let mut fields = vec![format!(r#""index_name":{}"#, string(index)), format!(r#""index_uuid":{}"#, string(uuid))];
                if let Some(meta) = project.indices.get(index) {
                    let mode = match meta.settings.get("index.mode") {
                        Some(SettingValue::Str(m)) => m.to_lowercase(),
                        _ => "standard".to_string(),
                    };
                    // DataStream.lifecycleManagedBy without an ILM policy: the
                    // backing indices follow the data stream's lifecycle, the
                    // failure indices the failures lifecycle
                    let managed = if mode != "lookup" && (if failure { failures_lifecycle_enabled } else { lifecycle_enabled }) {
                        MANAGED_BY_LIFECYCLE
                    } else {
                        MANAGED_BY_UNMANAGED
                    };
                    fields.push(format!(r#""managed_by":{}"#, string(managed)));
                    if !failure {
                        fields.push(format!(r#""prefer_ilm":{}"#, bool_setting(&meta.settings, "index.lifecycle.prefer_ilm", true)));
                        fields.push(format!(r#""index_mode":{}"#, string(&mode)));
                    }
                }
                format!("{{{}}}", fields.join(","))
            })
            .collect();
        format!("[{}]", entries.join(","))
    };
    let mut fields = vec![
        format!(r#""name":{}"#, string(name)),
        r#""timestamp_field":{"name":"@timestamp"}"#.to_string(),
        format!(r#""indices":{}"#, index_entries(&backing, false)),
        format!(r#""generation":{}"#, ds.get("generation").cloned().unwrap_or(Value::from(1))),
    ];
    if let Some(meta) = ds.get("_meta") {
        fields.push(format!(r#""_meta":{}"#, json_value(meta)));
    }
    fields.push(format!(r#""status":{}"#, string(status)));
    if let Some((t, _)) = &template {
        fields.push(format!(r#""template":{}"#, string(t)));
    }
    if let Some(l) = lifecycle {
        let global = indices.cluster_settings().global_retention(false);
        fields.push(format!(r#""lifecycle":{}"#, lifecycle_xcontent(l, include_defaults, global.as_ref(), internal_data_stream(name, ds), false)?));
    } else if minimum_lifecycle {
        fields.push(r#""minimum_lifecycle_enabled":true"#.to_string());
    }
    // getNextGenerationManagedBy: the template's index mode decides lookup
    let next = if template_mode != "lookup" && lifecycle_enabled { MANAGED_BY_LIFECYCLE } else { MANAGED_BY_UNMANAGED };
    fields.push(format!(r#""next_generation_managed_by":{}"#, string(next)));
    fields.push(format!(r#""prefer_ilm":{template_prefer_ilm}"#));
    let flag = |k: &str| ds.get(k).and_then(Value::as_bool).unwrap_or(false);
    fields.push(format!(r#""hidden":{}"#, flag("hidden")));
    fields.push(format!(r#""system":{}"#, flag("system")));
    fields.push(format!(r#""allow_custom_routing":{}"#, flag("allow_custom_routing")));
    fields.push(format!(r#""replicated":{}"#, flag("replicated")));
    fields.push(format!(r#""rollover_on_write":{}"#, flag("rollover_on_write")));
    if let Some(t) = maximum_timestamp {
        fields.push(format!(r#""maximum_timestamp":{t}"#));
    }
    fields.push(format!(r#""index_mode":{}"#, string(&template_mode)));
    if ds_index_mode == Some("time_series") {
        let ranges: Vec<String> = temporal_ranges(project, &backing)
            .into_iter()
            .map(|(start, end)| {
                let f = es_index::time_series_provider::format_bound;
                format!(r#"{{"start":{},"end":{}}}"#, string(&f(start)), string(&f(end)))
            })
            .collect();
        fields.push(format!(r#""time_series":{{"temporal_ranges":[{}]}}"#, ranges.join(",")));
    }
    fields.push(format!(r#""settings":{}"#, json_value(ds.get("settings").unwrap_or(&Value::Object(Map::new())))));
    fields.push(format!(r#""mappings":{}"#, json_value(&stored_mappings(ds))));
    // the failure store: enabled as its options say, else as the cluster
    // setting's name patterns say (isFailureStoreEffectivelyEnabled); its
    // lifecycle the configured one, else the default one when it is
    // enabled or has indices (getFailuresLifecycle)
    let options = crate::data_stream_options::data_stream_failure_store(ds);
    let internal = flag("system") || name.starts_with('.');
    let enabled = es_index::data_stream_options::failure_store_effectively_enabled(options.as_ref(), name, internal, &indices.cluster_settings().failure_store_enabled_patterns());
    let mut failure_store = vec![
        format!(r#""enabled":{enabled}"#),
        format!(r#""rollover_on_write":{}"#, ds.get("failure_rollover_on_write").and_then(Value::as_bool).unwrap_or(failures.is_empty())),
        format!(r#""indices":{}"#, index_entries(&failures, true)),
    ];
    let failures_lifecycle = match options.as_ref().and_then(|f| f.lifecycle.as_ref()) {
        Some(l) => l.to_json(false, false).as_object().cloned(),
        None if enabled || !failures.is_empty() => {
            let mut l = Map::new();
            l.insert("enabled".into(), Value::Bool(true));
            Some(l)
        }
        None => None,
    };
    if let Some(l) = failures_lifecycle {
        let global = indices.cluster_settings().global_retention(true);
        failure_store.push(format!(r#""lifecycle":{}"#, lifecycle_xcontent(&l, include_defaults, global.as_ref(), internal, true)?));
    }
    fields.push(format!(r#""failure_store":{{{}}}"#, failure_store.join(",")));
    Ok(format!("{{{}}}", fields.join(",")))
}

/// DataStream.isInternal: a system or dot-prefixed data stream.
pub(crate) fn internal_data_stream(name: &str, ds: &Value) -> bool {
    ds.get("system").and_then(Value::as_bool).unwrap_or(false) || name.starts_with('.')
}

/// The data stream's own mappings as a map: stored compressed (the
/// gateway form) or as a map.
fn stored_mappings(ds: &Value) -> Value {
    match ds.get("mappings") {
        Some(Value::String(base64)) => {
            let bytes = es_codec::cluster_state::base64_std_decode(base64).unwrap_or_default();
            let raw = if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) {
                es_codec::cluster_state::uncompress(&bytes).unwrap_or_default()
            } else {
                bytes
            };
            serde_json::from_slice(&raw).unwrap_or_else(|_| Value::Object(Map::new()))
        }
        Some(m @ Value::Object(_)) => m.clone(),
        _ => Value::Object(Map::new()),
    }
}

/// RestDeleteDataStreamAction: DELETE /_data_stream/{name}
pub fn delete_data_streams(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, DELETE_OPTIONS)?;
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    // TransportDeleteDataStreamAction.removeDataStream
    let found = data_stream_names(&project, options, &names)?;
    if found.is_empty() {
        let wildcards = names.iter().any(|n| n.contains('*'));
        if !wildcards {
            return Err(EsException::new(
                "resource_not_found_exception",
                format!("data streams [{}] not found", names.join(", ")),
                404,
            ));
        }
    } else {
        node.indices_service()?.delete_data_streams(&found)?;
    }
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}
