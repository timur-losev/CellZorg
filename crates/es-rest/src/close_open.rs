// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestCloseIndexAction.java
//     (prepareRequest, handleIndexSettingWaitForActiveShards)
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestOpenIndexAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/close/CloseIndexRequest.java
//     (default indices options, validate)
//   server/src/main/java/org/elasticsearch/action/admin/indices/open/OpenIndexRequest.java
//     (DEFAULT_INDICES_OPTIONS, includeDataStreams, validate)
//   server/src/main/java/org/elasticsearch/action/admin/indices/close/TransportCloseIndexAction.java
//     (doExecute, masterOperation)
//   server/src/main/java/org/elasticsearch/action/admin/indices/open/TransportOpenIndexAction.java
//     (doExecute, masterOperation)
//   server/src/main/java/org/elasticsearch/action/admin/indices/close/CloseIndexResponse.java (toXContent)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardsObserver.java (what is waited for)
//
// POST /_close, /{index}/_close, /_open, /{index}/_open: the REST layer
// and transport actions around IndicesService::close_indices and
// ::open_indices. cluster.indices.close.enable is a dynamic cluster setting
// (default true) and this node serves no cluster settings API, so closing
// is always enabled.

use std::time::Instant;

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::settings::parse_active_shard_count;

use crate::ack::{acknowledged, shards_acknowledged};
use crate::action::Node;
use crate::admin::fail_destructive;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// CloseIndexRequest's default indices options (strictExpandOpen()).
const CLOSE_OPTIONS: IndicesOptions = IndicesOptions::STRICT_EXPAND_OPEN;

/// OpenIndexRequest.DEFAULT_INDICES_OPTIONS: IndicesOptions.fromOptions(
/// false, true, false, true), wildcards expanding to closed indices only.
const OPEN_OPTIONS: IndicesOptions =
    IndicesOptions { match_open: false, match_closed: true, ..IndicesOptions::STRICT_EXPAND_OPEN };

/// Whether the primaries of `waited`, the only copies that ever become
/// active here, can meet the requested count: ALL when no index has
/// replicas, a count above one never (but for no index at all).
fn reachable(project: &Project, wait_for: Option<i32>, waited: &[String]) -> bool {
    let replicas = |name: &String| {
        project
            .indices
            .get(name)
            .and_then(|m| m.settings.get("index.number_of_replicas"))
            .and_then(|v| match v {
                es_codec::index_metadata::SettingValue::Str(s) => s.parse::<u32>().ok(),
                _ => None,
            })
            .unwrap_or(1)
    };
    match wait_for {
        None | Some(0) | Some(1) => true,
        Some(-1) => !waited.iter().any(|n| replicas(n) > 0),
        Some(_) => waited.is_empty(),
    }
}

/// RestCloseIndexAction + TransportCloseIndexAction.
pub fn close_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let options = IndicesOptions::from_request(req, CLOSE_OPTIONS)?;
    let wait_for = match req.param("wait_for_active_shards") {
        // REST API version 8: a deprecation, the default kept
        Some(w) if w.eq_ignore_ascii_case("index-setting") && req.media.rest_api_version == Some(8) => {
            es_data::header_warning::add_warning(
                "?wait_for_active_shards=index-setting is now the default behaviour; the 'index-setting' value for this parameter \
                 should no longer be used since it will become unsupported in version 9",
            );
            None
        }
        Some(w) if w.eq_ignore_ascii_case("index-setting") => {
            return Err(EsException::illegal_argument(
                "The 'index-setting' value for parameter 'wait_for_active_shards' is the default behaviour and this \
                 configuration value is not supported anymore. Please remove 'wait_for_active_shards=index-setting'.",
            ))
        }
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;
    let (met, closed) = execute_close_index(node, &expressions, options, wait_for, ack_timeout)?;
    let members: Vec<String> = closed.iter().map(|(name, _)| format!(r#"{}:{{"closed":true}}"#, string(name))).collect();
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":true,"shards_acknowledged":{met},"indices":{{{}}}}}"#, members.join(",")),
    ))
}

/// TransportCloseIndexAction from TransportAction.execute's validation
/// on: always acknowledged; whether the shards acknowledged, and the
/// closed indices (name, uuid), none for CloseIndexResponse.EMPTY
pub(crate) fn execute_close_index(
    node: &Node,
    expressions: &[String],
    options: IndicesOptions,
    wait_for: Option<i32>,
    ack_timeout: Option<i64>,
) -> Result<(bool, Vec<(String, String)>), EsException> {
    if expressions.is_empty() {
        return Err(EsException::validation(&["index is missing".to_string()]));
    }
    fail_destructive(node.destructive_requires_name(), expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, expressions)?;
    // TransportCloseIndexAction.checkBlock
    project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    if names.is_empty() {
        return Ok((false, Vec::new()));
    }
    // the indices this request closes are the ones waited for
    let closing: Vec<String> = names.iter().filter(|n| project.indices.get(*n).is_some_and(|m| m.open)).cloned().collect();
    let reachable = reachable(&project, wait_for, &closing);
    // TransportVerifyShardBeforeCloseAction reaches every copy
    let svc = node.indices_service()?;
    for name in &closing {
        if let Some(index) = svc.get(name) {
            crate::admin::refuse_copies_elsewhere(&index, "closing")?;
        }
    }
    let closed = svc.close_indices(&names)?;
    if closed.is_empty() {
        // CloseIndexResponse.EMPTY
        return Ok((false, closed));
    }
    // acknowledged: no shard failed its verification; the closed copies
    // are reassigned in the closed state, so they are initializing when
    // the observer first looks
    Ok((shards_acknowledged(wait_for == Some(0), reachable, true, ack_timeout), closed))
}

/// RestOpenIndexAction + TransportOpenIndexAction.
pub fn open_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, OPEN_OPTIONS)?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;
    let (acknowledged, met) = execute_open_index(node, &expressions, options, wait_for, ack_timeout)?;
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged},"shards_acknowledged":{met}}}"#)))
}

/// TransportOpenIndexAction from TransportAction.execute's validation
/// on: whether the opening and the shards were acknowledged
pub(crate) fn execute_open_index(
    node: &Node,
    expressions: &[String],
    options: IndicesOptions,
    wait_for: Option<i32>,
    ack_timeout: Option<i64>,
) -> Result<(bool, bool), EsException> {
    if expressions.is_empty() {
        return Err(EsException::validation(&["index is missing".to_string()]));
    }
    fail_destructive(node.destructive_requires_name(), expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, expressions)?;
    // TransportOpenIndexAction.checkBlock
    project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    if names.is_empty() {
        return Ok((true, true));
    }
    // every concrete index is waited for, open already or not; the copies
    // of the indices opened now are initializing when first looked at
    let reachable = reachable(&project, wait_for, &names);
    let started = Instant::now();
    let indices = node.indices_service()?;
    let opened = indices.open_indices(&names)?;
    let acknowledged = acknowledged(ack_timeout, opened, started.elapsed());
    // a primary whose recovery failed never becomes active
    let reachable = reachable && names.iter().all(|n| indices.get(n).is_none_or(|s| !s.has_unassigned_primary()));
    let met = acknowledged && shards_acknowledged(wait_for == Some(0), reachable, opened, ack_timeout);
    Ok((acknowledged, met))
}
