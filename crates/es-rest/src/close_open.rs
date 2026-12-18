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

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::settings::parse_active_shard_count;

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

/// ActiveShardsObserver over the indices the request waits for: only the
/// primaries ever become active here, so ALL is met when no index has
/// replicas and a count above one never is. Whether the wait is met; when
/// it is not, the observer gives up at the ack timeout and the response
/// says shards_acknowledged: false. An ack timeout of -1 never gives up:
/// such a request would hang, and is refused instead.
fn active_shards_met(
    project: &Project,
    wait_for: Option<i32>,
    waited: &[String],
    ack_timeout: Option<i64>,
) -> Result<bool, EsException> {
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
    let needs_more = match wait_for {
        None | Some(0) | Some(1) => false,
        Some(-1) => waited.iter().any(|n| replicas(n) > 0),
        Some(_) => !waited.is_empty(),
    };
    if needs_more && ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS) < 0 {
        return Err(EsException::not_supported(
            "waiting without a timeout for shard copies that never start (replicas stay unassigned) is not supported",
        ));
    }
    Ok(!needs_more)
}

/// AcknowledgedRequest.DEFAULT_ACK_TIMEOUT
const DEFAULT_ACK_TIMEOUT_MS: i64 = 30_000;

/// The observer's wait for copies that never start: the ack timeout.
fn wait_out(ack_timeout: Option<i64>) {
    let ms = ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS).max(0) as u64;
    std::thread::sleep(std::time::Duration::from_millis(ms));
}

/// RestCloseIndexAction + TransportCloseIndexAction.
pub fn close_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let options = IndicesOptions::from_request(req, CLOSE_OPTIONS)?;
    let wait_for = match req.param("wait_for_active_shards") {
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
    if expressions.is_empty() {
        return Err(EsException::validation(&["index is missing".to_string()]));
    }
    fail_destructive(node.settings.destructive_requires_name, &expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, &expressions)?;
    // TransportCloseIndexAction.checkBlock
    project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    if names.is_empty() {
        return Ok(Response::json(200, r#"{"acknowledged":true,"shards_acknowledged":false,"indices":{}}"#.into()));
    }
    // the indices this request closes are the ones waited for
    let closing: Vec<String> = names.iter().filter(|n| project.indices.get(*n).is_some_and(|m| m.open)).cloned().collect();
    let met = active_shards_met(&project, wait_for, &closing, ack_timeout)?;
    let closed = node.indices_service()?.close_indices(&names)?;
    if closed.is_empty() {
        // CloseIndexResponse.EMPTY
        return Ok(Response::json(200, r#"{"acknowledged":true,"shards_acknowledged":false,"indices":{}}"#.into()));
    }
    if !met {
        wait_out(ack_timeout);
    }
    let members: Vec<String> = closed.iter().map(|(name, _)| format!(r#"{}:{{"closed":true}}"#, string(name))).collect();
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":true,"shards_acknowledged":{met},"indices":{{{}}}}}"#, members.join(",")),
    ))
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
    if expressions.is_empty() {
        return Err(EsException::validation(&["index is missing".to_string()]));
    }
    fail_destructive(node.settings.destructive_requires_name, &expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    // TransportOpenIndexAction.checkBlock
    project.check_blocks(BlockLevel::MetadataWrite, &names)?;
    if names.is_empty() {
        return Ok(Response::json(200, r#"{"acknowledged":true,"shards_acknowledged":true}"#.into()));
    }
    // every concrete index is waited for, open already or not
    let met = active_shards_met(&project, wait_for, &names, ack_timeout)?;
    node.indices_service()?.open_indices(&names)?;
    if !met {
        wait_out(ack_timeout);
    }
    Ok(Response::json(200, format!(r#"{{"acknowledged":true,"shards_acknowledged":{met}}}"#)))
}
