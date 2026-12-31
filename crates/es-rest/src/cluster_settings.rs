// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestClusterUpdateSettingsAction.java
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestClusterGetSettingsAction.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/settings/ClusterUpdateSettingsRequest.java (validate)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/settings/ClusterUpdateSettingsResponse.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/settings/RestClusterGetSettingsResponse.java
//   server/src/main/java/org/elasticsearch/action/admin/cluster/settings/TransportClusterGetSettingsAction.java
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (toXContent, loadFromMap)
//   server/src/main/java/org/elasticsearch/common/settings/SettingsFilter.java (filterSettings)
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestClusterGetSettingsAction.java
//     (response: the defaults, crate::cluster_setting_defaults)
//
// GET and PUT /_cluster/settings: the metadata's persistent and transient
// settings (es_index::cluster_settings holds the update logic and the
// registry of the settings this node honours).

use std::collections::BTreeMap;

use es_data::json::{parse_prefix, JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::settings::{flatten_settings, SettingRaw};
use serde_json::Value;

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::http::Response;
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::{remove_filtered, to_xcontent, Settings};

/// The Java class Jackson's parser.map() gives a JSON value.
fn java_class(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Null => "null",
        JVal::Bool(_) => "java.lang.Boolean",
        JVal::Num { raw, is_int: true } => match raw.parse::<i128>() {
            Ok(v) if i32::try_from(v).is_ok() => "java.lang.Integer",
            Ok(v) if i64::try_from(v).is_ok() => "java.lang.Long",
            _ => "java.math.BigInteger",
        },
        JVal::Num { .. } => "java.lang.Double",
        JVal::Str(_) => "java.lang.String",
        JVal::Arr(_) => "java.util.ArrayList",
        JVal::Obj(_) => "java.util.Map",
    }
}

/// RestClusterUpdateSettingsAction: `(Map<String, ?>) source.get(key)`
/// handed to Settings.Builder.loadFromMap.
fn scope_settings(value: &JNode) -> Result<BTreeMap<String, SettingRaw>, EsException> {
    match java_class(value) {
        "java.util.Map" => {
            let Value::Object(map) = to_value(value) else {
                unreachable!("an object")
            };
            flatten_settings(&map)
        }
        // loadFromMap(null) writes `null`, which loadFromSource refuses
        "null" => {
            let mut cause = EsException::new(
                "parsing_exception",
                "Failed to parse object: expecting token of type [START_OBJECT] but found [VALUE_NULL]",
                500,
            );
            cause.parse_location = Some((1, 1));
            Err(EsException::new("settings_exception", "Failed to load settings from [null]", 500).with_cause(cause))
        }
        class => {
            let mut e = EsException::java(
                "class_cast_exception",
                format!(
                    "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"
                ),
            );
            e.status = 500;
            Err(e)
        }
    }
}

/// Settings.toXContent's params: settings_filter, then flat_settings (read
/// with paramAsBoolean while the response renders; a bad value fails the
/// response with the object left open).
struct Format {
    flat: bool,
    filter: Vec<String>,
}

fn format(flat_settings: Option<String>, settings_filter: Option<String>) -> Result<Format, EsException> {
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => parse_boolean(v).map_err(|mut e| {
            e.suppressed.push(
                EsException::java("illegal_state_exception", "Failed to close the XContentBuilder")
                    .with_cause(EsException::java("i_o_exception", "Unclosed object or array found")),
            );
            e
        })?,
    };
    // Strings.commaDelimitedListToSet
    let filter = settings_filter.filter(|p| !p.is_empty()).map(|p| p.split(',').map(str::to_string).collect()).unwrap_or_default();
    Ok(Format { flat, filter })
}

fn render(settings: &Settings, f: &Format) -> String {
    format!("{{{}}}", to_xcontent(&remove_filtered(settings, &f.filter), f.flat))
}

/// RestClusterUpdateSettingsAction.prepareRequest, then
/// TransportClusterUpdateSettingsAction.
pub fn put_cluster_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    // responseParams = Settings.FORMAT_PARAMS
    let flat_settings = req.param("flat_settings");
    let settings_filter = req.param("settings_filter");
    let body = req.required_content()?;
    // parser.map(): a body that is not an object reads as an empty map
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let field = |name: &str| match &root.val {
        JVal::Obj(fields) => fields.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v),
        _ => None,
    };
    let transient = field("transient").map(scope_settings).transpose()?.unwrap_or_default();
    let persistent = field("persistent").map(scope_settings).transpose()?.unwrap_or_default();
    req.finish_prepare()?;
    // ClusterUpdateSettingsRequest.validate
    if transient.is_empty() && persistent.is_empty() {
        return Err(EsException::validation(&["no settings to update".to_string()]));
    }
    let indices = node.indices_service()?;
    let started = std::time::Instant::now();
    let update = indices.update_cluster_settings(&transient, &persistent)?;
    // ClusterSettingsLinkedProjectConfigService's update consumer
    if update.changed {
        crate::remote_clusters::settings_changed(node, transient.keys().chain(persistent.keys()).cloned());
    }
    let acknowledged = crate::ack::acknowledged(ack_timeout, update.changed, started.elapsed());
    let f = format(flat_settings, settings_filter)?;
    Ok(Response::json(
        200,
        format!(
            r#"{{"acknowledged":{acknowledged},"persistent":{},"transient":{}}}"#,
            render(&update.persistent_updates, &f),
            render(&update.transient_updates, &f)
        ),
    ))
}

/// RestClusterGetSettingsAction.prepareRequest, then
/// TransportClusterGetSettingsAction (the local cluster state's metadata).
pub fn get_cluster_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    // RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
    // deprecation warning)
    req.consume_deprecated_local_parameter()?;
    let flat_settings = req.param("flat_settings");
    let settings_filter = req.param("settings_filter");
    req.finish_prepare()?;
    let settings = node.indices_service()?.cluster_settings();
    let f = format(flat_settings, settings_filter)?;
    // clusterSettings.diff(the metadata's settings, the node's settings),
    // rendered when not empty
    let defaults = if include_defaults {
        let figures = crate::cluster_setting_defaults::NodeFigures {
            available_processors: crate::thread_pool::available_processors(),
            allocated_processors: crate::thread_pool::allocated_processors(),
            heap: es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total),
        };
        let d = crate::cluster_setting_defaults::cluster_defaults(&settings.merged(), &node.settings.given, figures);
        let d = remove_filtered(&d, &f.filter);
        if d.is_empty() {
            String::new()
        } else {
            format!(r#","defaults":{{{}}}"#, to_xcontent(&d, f.flat))
        }
    } else {
        String::new()
    };
    Ok(Response::json(
        200,
        format!(
            r#"{{"persistent":{},"transient":{}{defaults}}}"#,
            render(&settings.persistent, &f),
            render(&settings.transient, &f)
        ),
    ))
}
