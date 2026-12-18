// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestAddIndexBlockAction.java
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestRemoveIndexBlockAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/readonly/AddIndexBlockRequest.java
//     (default indices options, validate; RemoveIndexBlockRequest.java likewise)
//   server/src/main/java/org/elasticsearch/action/admin/indices/readonly/TransportAddIndexBlockAction.java
//     (doExecute, checkBlock, masterOperation; TransportRemoveIndexBlockAction.java likewise)
//   server/src/main/java/org/elasticsearch/action/admin/indices/readonly/AddIndexBlockResponse.java
//     (toXContent of the response, AddBlockResult, AddBlockShardResult, Failure; RemoveIndexBlockResponse.java)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java (APIBlock.fromName)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexStateService.java
//     (addIndexBlock: the data stream write indices)
//   server/src/main/java/org/elasticsearch/cluster/service/MasterService.java
//     (AckCountDownListener: when an acked update times out)
//   server/src/main/java/org/elasticsearch/action/support/DefaultShardOperationFailedException.java (toXContent)
//   server/src/main/java/org/elasticsearch/rest/RestStatus.java (the names of the error statuses)
//
// PUT /{index}/_block/{block} and DELETE /{index}/_block/{block}: the REST
// layer and transport actions around IndicesService::add_index_block and
// ::remove_index_block.

use std::time::{Duration, Instant};

use es_index::blocks::{BlockLevel, ClusterBlock, API_BLOCKS};
use es_index::errors::EsException;
use es_index::indices::AddBlockResult;

use crate::action::{Node, Resolved};
use crate::admin::fail_destructive;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::{exception_fields, failure_xcontent, RestRequest};

/// AddIndexBlockRequest's and RemoveIndexBlockRequest's default indices
/// options (strictExpandOpen()).
const BLOCK_OPTIONS: IndicesOptions = IndicesOptions::STRICT_EXPAND_OPEN;

/// AcknowledgedRequest.DEFAULT_ACK_TIMEOUT
const DEFAULT_ACK_TIMEOUT_MS: i64 = 30_000;

/// An IndexMetadata.APIBlock: name, setting, block.
type ApiBlock = (&'static str, &'static str, &'static ClusterBlock);

/// IndexMetadata.APIBlock.fromName
fn api_block(name: Option<String>) -> Result<ApiBlock, EsException> {
    let name = name.unwrap_or_else(|| "null".into());
    API_BLOCKS
        .iter()
        .copied()
        .find(|(n, _, _)| *n == name)
        .ok_or_else(|| EsException::illegal_argument(format!("No block found with name {name}")))
}

/// AddIndexBlockRequest.validate, RemoveIndexBlockRequest.validate
fn validate(expressions: &[String], block: ApiBlock) -> Result<(), EsException> {
    let mut errors = Vec::new();
    if expressions.is_empty() {
        errors.push("index is missing".to_string());
    }
    if block.0 == "read_only_allow_delete" {
        errors.push("read_only_allow_delete block is for internal use only".to_string());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(EsException::validation(&errors))
    }
}

/// The transport actions' checkBlock: a block with the METADATA_WRITE level
/// (read_only, metadata) is not checked against the indices' blocks, so it
/// can be added to and removed from an index that has one; the others are
/// refused on indices with a METADATA_WRITE block. No global block exists
/// on this node.
fn check_block(project: &Project, block: ApiBlock, names: &[String]) -> Result<(), EsException> {
    if block.2.contains(BlockLevel::MetadataWrite) {
        return Ok(());
    }
    project.check_blocks(BlockLevel::MetadataWrite, names)
}

/// Blocks are set on the indices this node manages.
fn ensure_managed(node: &Node, names: &[String], what: &str) -> Result<(), EsException> {
    match names.iter().find(|n| !matches!(node.resolve(n), Some(Resolved::Managed(_)))) {
        Some(name) => Err(EsException::not_supported(format!("{what} index [{name}] is not supported yet"))),
        None => Ok(()),
    }
}

/// AckCountDownListener on one node: the update is acknowledged when the
/// node applied it before the ack timeout ran out (a timeout of zero never
/// waits; -1 waits for ever).
fn acknowledged(ack_timeout: Option<i64>, elapsed: Duration) -> bool {
    let timeout = ack_timeout.unwrap_or(DEFAULT_ACK_TIMEOUT_MS);
    timeout < 0 || elapsed.as_millis() < timeout as u128
}

/// RestStatus.name() of an error status.
fn status_name(status: u16) -> &'static str {
    match status {
        400 => "BAD_REQUEST",
        401 => "UNAUTHORIZED",
        402 => "PAYMENT_REQUIRED",
        403 => "FORBIDDEN",
        404 => "NOT_FOUND",
        405 => "METHOD_NOT_ALLOWED",
        406 => "NOT_ACCEPTABLE",
        407 => "PROXY_AUTHENTICATION",
        408 => "REQUEST_TIMEOUT",
        409 => "CONFLICT",
        410 => "GONE",
        411 => "LENGTH_REQUIRED",
        412 => "PRECONDITION_FAILED",
        413 => "REQUEST_ENTITY_TOO_LARGE",
        414 => "REQUEST_URI_TOO_LONG",
        415 => "UNSUPPORTED_MEDIA_TYPE",
        416 => "REQUESTED_RANGE_NOT_SATISFIED",
        417 => "EXPECTATION_FAILED",
        422 => "UNPROCESSABLE_ENTITY",
        423 => "LOCKED",
        424 => "FAILED_DEPENDENCY",
        429 => "TOO_MANY_REQUESTS",
        501 => "NOT_IMPLEMENTED",
        502 => "BAD_GATEWAY",
        503 => "SERVICE_UNAVAILABLE",
        504 => "GATEWAY_TIMEOUT",
        505 => "HTTP_VERSION_NOT_SUPPORTED",
        507 => "INSUFFICIENT_STORAGE",
        _ => "INTERNAL_SERVER_ERROR",
    }
}

/// AddBlockResult.toXContent: a shard whose verification failed is listed
/// with its failure (DefaultShardOperationFailedException, no node: the
/// shard request itself failed).
fn add_result_json(r: &AddBlockResult) -> String {
    if r.failed_shards.is_empty() {
        return format!(r#"{{"name":{},"blocked":true}}"#, string(&r.index));
    }
    let shards: Vec<String> = r
        .failed_shards
        .iter()
        .map(|(id, e)| {
            format!(
                r#"{{"id":"{id}","failures":[{{"shard":{id},"index":{},"status":"{}","reason":{{{}}}}}]}}"#,
                string(&r.index),
                status_name(e.status),
                exception_fields(e, false)
            )
        })
        .collect();
    format!(r#"{{"name":{},"failed_shards":[{}]}}"#, string(&r.index), shards.join(","))
}

/// RestAddIndexBlockAction + TransportAddIndexBlockAction.
pub fn add_index_block(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let block = api_block(req.param("block"))?;
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    // the shards verify and acknowledge before this node answers
    let _ack_timeout = req.param_as_time("timeout")?;
    let options = IndicesOptions::from_request(req, BLOCK_OPTIONS)?;
    req.finish_prepare()?;
    validate(&expressions, block)?;
    fail_destructive(node.settings.destructive_requires_name, &expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, &expressions)?;
    check_block(&project, block, &names)?;
    const EMPTY: &str = r#"{"acknowledged":true,"shards_acknowledged":false,"indices":[]}"#;
    if names.is_empty() {
        return Ok(Response::json(200, EMPTY.into()));
    }
    // MetadataIndexStateService.addIndexBlock
    let write_indices: Vec<&str> = names
        .iter()
        .filter(|n| {
            let parent = project.indices.get(*n).and_then(|m| m.data_stream.as_ref());
            parent.and_then(|ds| project.data_streams.get(ds)).and_then(|ds| ds.indices.last()) == Some(*n)
        })
        .map(String::as_str)
        .collect();
    if !write_indices.is_empty() {
        return Err(EsException::illegal_argument(format!(
            "cannot add a block to the following data stream write indices [{}]",
            write_indices.join(",")
        )));
    }
    ensure_managed(node, &names, "adding a block to")?;
    let results = node.indices_service()?.add_index_block(&names, block.2, block.1, true)?;
    if results.is_empty() {
        return Ok(Response::json(200, EMPTY.into()));
    }
    let acknowledged = results.iter().all(|r| r.failed_shards.is_empty());
    let entries: Vec<String> = results.iter().map(add_result_json).collect();
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":{acknowledged},"shards_acknowledged":{acknowledged},"indices":[{}]}}"#, entries.join(",")),
    ))
}

/// RestRemoveIndexBlockAction + TransportRemoveIndexBlockAction.
pub fn remove_index_block(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let block = api_block(req.param("block"))?;
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, BLOCK_OPTIONS)?;
    req.finish_prepare()?;
    validate(&expressions, block)?;
    fail_destructive(node.settings.destructive_requires_name, &expressions)?;
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, &expressions)?;
    check_block(&project, block, &names)?;
    if names.is_empty() {
        // RemoveIndexBlockResponse.EMPTY
        return Ok(Response::json(200, r#"{"acknowledged":true,"indices":[]}"#.into()));
    }
    ensure_managed(node, &names, "removing a block from")?;
    let started = Instant::now();
    let results = node.indices_service()?.remove_index_block(&names, block.2, block.1)?;
    let acknowledged = acknowledged(ack_timeout, started.elapsed());
    let entries: Vec<String> = results
        .iter()
        .map(|(name, failure)| match failure {
            None => format!(r#"{{"name":{},"unblocked":true}}"#, string(name)),
            Some(e) => format!(r#"{{"name":{},"exception":{{{}}}}}"#, string(name), failure_xcontent(e)),
        })
        .collect();
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged},"indices":[{}]}}"#, entries.join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_block_names_as_given() {
        assert_eq!(api_block(Some("write".into())).unwrap().1, "index.blocks.write");
        assert_eq!(api_block(Some("WRITE".into())).unwrap_err().reason, "No block found with name WRITE");
        assert_eq!(api_block(None).unwrap_err().reason, "No block found with name null");
    }

    #[test]
    fn validates_like_the_requests() {
        let rod = api_block(Some("read_only_allow_delete".into())).unwrap();
        assert_eq!(
            validate(&[], rod).unwrap_err().reason,
            "Validation Failed: 1: index is missing;2: read_only_allow_delete block is for internal use only;"
        );
        assert!(validate(&["i".into()], api_block(Some("read".into())).unwrap()).is_ok());
    }

    #[test]
    fn acknowledges_within_the_ack_timeout() {
        assert!(acknowledged(None, Duration::from_millis(5)));
        assert!(!acknowledged(Some(0), Duration::ZERO));
        assert!(!acknowledged(Some(1), Duration::from_millis(1)));
        assert!(acknowledged(Some(-1), Duration::from_secs(60)));
    }
}
