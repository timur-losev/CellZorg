// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestUpdateSettingsAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/settings/put/UpdateSettingsRequest.java
//     (DEFAULT_INDICES_OPTIONS, fromXContent, checkMixedRequest, validate, includeDataStreams)
//   server/src/main/java/org/elasticsearch/action/admin/indices/settings/put/TransportUpdateSettingsAction.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java (readMapSafe)
//
// PUT /{index}/_settings and PUT /_settings: the settings update of every
// concrete index the expressions name (IndicesService::update_settings).

use es_data::json::{parse_prefix, JVal};
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::indices::SettingsUpdate;
use es_index::settings::flatten_settings;
use serde_json::Value;

use crate::action::{Node, Resolved};
use crate::admin::{body_parse_error, to_value};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// UpdateSettingsRequest.DEFAULT_INDICES_OPTIONS:
/// IndicesOptions.fromOptions(false, false, true, true).
const UPDATE_SETTINGS_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: false,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: true,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// UpdateSettingsRequest.fromXContent: parser.map() (a body that is not
/// an object reads as an empty map), the settings either at the top level
/// or wrapped in `settings`, which must then be alone.
fn settings_from_body(body: &[u8]) -> Result<serde_json::Map<String, Value>, EsException> {
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    if !matches!(root.val, JVal::Obj(_)) {
        return Ok(serde_json::Map::new());
    }
    let Value::Object(map) = to_value(&root) else {
        unreachable!("an object")
    };
    match map.get("settings") {
        Some(Value::Object(inner)) => {
            if map.len() > 1 {
                return Err(EsException::new("parse_exception", "mix of settings map and top-level properties", 400));
            }
            Ok(inner.clone())
        }
        _ => Ok(map),
    }
}

/// RestUpdateSettingsAction.prepareRequest, then TransportUpdateSettingsAction.
pub fn put_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let ack_timeout = req.param_as_time("timeout")?;
    let preserve_existing = req.param_as_bool("preserve_existing", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, UPDATE_SETTINGS_OPTIONS)?;
    let reopen = req.param_as_bool("reopen", false)?;
    let body = req.required_content()?;
    let settings = flatten_settings(&settings_from_body(body)?)?;
    req.finish_prepare()?;
    let acknowledged = execute_put_settings(node, &expressions, options, SettingsUpdate { settings, preserve_existing, reopen }, ack_timeout)?;
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// TransportUpdateSettingsAction from TransportAction.execute's
/// validation on: whether the update was acknowledged
pub(crate) fn execute_put_settings(
    node: &Node,
    expressions: &[String],
    options: IndicesOptions,
    update: SettingsUpdate,
    ack_timeout: Option<i64>,
) -> Result<bool, EsException> {
    let settings = &update.settings;
    // validate()
    if settings.is_empty() {
        return Err(EsException::validation(&["no settings to update".to_string()]));
    }
    let indices = node.indices_service()?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, expressions)?;
    // checkBlock: the request's own keys (flattened, not normalized) decide
    // whether METADATA_WRITE blocks apply: never to the metadata block
    // alone, nor to any request naming read_only or read_only_allow_delete
    // (so blocked indices can be unblocked; sic, the operator precedence)
    let exempt = (settings.len() == 1 && settings.contains_key("index.blocks.metadata"))
        || settings.contains_key("index.blocks.read_only")
        || settings.contains_key("index.blocks.read_only_allow_delete");
    if !exempt {
        project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    }
    for name in &names {
        if !matches!(node.resolve(name), Some(Resolved::Managed(_))) {
            return Err(EsException::not_supported(format!("updating the settings of index [{name}] is not supported yet")));
        }
    }
    if let Some(name) = names.iter().find(|n| indices.get(n).is_some_and(|s| s.metadata().system)) {
        // checkForSystemIndexViolations compares with the descriptors
        return Err(EsException::not_supported(format!("updating the settings of system index [{name}] is not supported yet")));
    }
    let started = std::time::Instant::now();
    let published = indices.update_settings(&names, &update)?;
    Ok(crate::ack::acknowledged(ack_timeout, published, started.elapsed()))
}
