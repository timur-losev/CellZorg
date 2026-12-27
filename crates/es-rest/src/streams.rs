// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/streams/src/main/java/org/elasticsearch/rest/streams/logs/RestSetLogStreamsEnabledAction.java
//   modules/streams/src/main/java/org/elasticsearch/rest/streams/logs/RestStreamsStatusAction.java
//   modules/streams/src/main/java/org/elasticsearch/rest/streams/logs/StreamsStatusAction.java
//   modules/streams/src/main/java/org/elasticsearch/rest/streams/logs/TransportStreamsStatusAction.java
//   server/src/main/java/org/elasticsearch/action/bulk/TransportAbstractBulkAction.java (doStreamsChecks)
//   server/src/main/java/org/elasticsearch/rest/action/document/RestIndexAction.java
//     (validateStreamsParamRestrictions)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The streams APIs (enable, disable, status) and the checks on writes to
// an enabled stream: no direct write to a child stream, no pipeline of the
// request's own, and only the parameters STREAMS_ALLOWED_PARAMS names.

use core_codec_lucene::java_hash::hash_map_order;
use es_index::errors::EsException;
use es_index::streams::{StreamType, StreamsMetadata, STREAM_TYPES};

use crate::documents::WriteItem;
use crate::http::Response;
use crate::action::Node;
use crate::rest::RestRequest;

/// TransportAbstractBulkAction.STREAMS_ALLOWED_PARAMS, as the anonymous
/// HashSet is filled (RestRequest.INTERNAL_MARKER_REQUEST_PARAMETERS last;
/// that Set.of iterates in a per-JVM order, which only decides the order
/// of two keys within a hash bucket)
const STREAMS_ALLOWED_PARAMS: [&str; 13] = [
    "error_trace",
    "filter_path",
    "id",
    "index",
    "op_type",
    "pretty",
    "refresh",
    "require_data_stream",
    "_slice",
    "timeout",
    "include_source_on_error",
    "serverlessRequest",
    "operatorRequest",
];

/// AbstractCollection.toString of a HashSet filled with `keys`
fn hash_set_text(keys: &[&str]) -> String {
    let order = hash_map_order(keys);
    format!("[{}]", order.iter().map(|&i| keys[i]).collect::<Vec<_>>().join(", "))
}

/// The restricted-parameters failure, when `params` holds one that is not
/// allowed (Sets.difference(params, STREAMS_ALLOWED_PARAMS) not empty).
/// `params` are the names of the request's RequestParams, a
/// LinkedHashMap: the query parameters as they came, then the path's.
fn restricted_params_failure(params: &[String]) -> Option<EsException> {
    if params.iter().all(|p| STREAMS_ALLOWED_PARAMS.contains(&p.as_str())) {
        return None;
    }
    let allowed = hash_set_text(&STREAMS_ALLOWED_PARAMS);
    Some(EsException::illegal_argument(format!(
        "When writing to a stream, only the following parameters are allowed: [{}] however the following were used: [{}]",
        &allowed[1..allowed.len() - 1],
        params.join(", ")
    )))
}

fn streams_metadata(node: &Node) -> StreamsMetadata {
    node.indices.as_ref().map(|s| s.streams_metadata()).unwrap_or_default()
}

/// RestIndexAction.validateStreamsParamRestrictions: a write to an enabled
/// stream by the index API with a parameter not allowed. `params` are the
/// request's parameter names, op_type included when the handler sets it.
pub(crate) fn validate_index_params(node: &Node, index: &str, params: &[String]) -> Result<(), EsException> {
    let Some(stream) = STREAM_TYPES.into_iter().find(|t| t.stream_name() == index) else {
        return Ok(());
    };
    if streams_metadata(node).is_enabled(stream) {
        if let Some(e) = restricted_params_failure(params) {
            return Err(e);
        }
    }
    Ok(())
}

/// TransportAbstractBulkAction.doStreamsChecks over the items of a request
/// (its BulkRequest.requestParamsUsed in `params`): per index or create
/// item, the failure its write to a stream meets, before any pipeline runs.
pub(crate) fn check_items(node: &Node, items: &[WriteItem], params: &[String]) -> Vec<Option<EsException>> {
    let mut out: Vec<Option<EsException>> = vec![None; items.len()];
    let Some(svc) = node.indices.as_ref() else {
        return out;
    };
    let metadata = svc.streams_metadata();
    if metadata == StreamsMetadata::default() {
        return out;
    }
    for (i, item) in items.iter().enumerate() {
        // an IndexRequest whose pipelines are not resolved yet
        if item.delete || item.update.is_some() || item.write_to_failure_store {
            continue;
        }
        if let Some(parent) = metadata.enabled_parent_stream_of(&item.index) {
            out[i] = Some(EsException::illegal_argument(format!(
                "Direct writes to child streams are prohibited. Index directly into the [{}] stream instead",
                parent.stream_name()
            )));
            continue;
        }
        if let Some(target) = metadata.exact_enabled_stream_match(&item.index) {
            if let Some(pipeline) = &item.pipeline {
                out[i] = Some(EsException::illegal_argument(format!(
                    "Cannot provide a pipeline when writing to a stream however the [{pipeline}] pipeline was provided when writing to the [{}] stream",
                    target.stream_name()
                )));
                continue;
            }
            out[i] = restricted_params_failure(params);
        }
    }
    out
}

/// IngestService's check on a pipeline's change of the target index: the
/// enabled stream the new index is a child of, when the document has not
/// passed through that stream.
pub(crate) fn rerouted_into_child_stream(node: &Node, new_index: &str, history: &[String]) -> Option<StreamType> {
    let parent = streams_metadata(node).enabled_parent_stream_of(new_index)?;
    (!history.iter().any(|h| h == parent.stream_name())).then_some(parent)
}

/// RestSetLogStreamsEnabledAction (POST /_streams/{name}/_enable and
/// /_disable), run as TransportLogsStreamsToggleActivation.
pub fn set_enabled(node: &Node, req: &RestRequest, enable: bool) -> Result<Response, EsException> {
    let stream = StreamType::from_string(&req.param("name").unwrap_or_default())?;
    if stream == StreamType::Logs {
        es_data::header_warning::add_warning(
            "The 'logs' stream is deprecated. Use individual stream names such as 'logs.otel' and 'logs.ecs' instead",
        );
    }
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    node.indices_service()?.toggle_stream(stream, enable)?;
    Ok(Response::json(200, r#"{"acknowledged":true}"#.to_string()))
}

/// RestStreamsStatusAction (GET /_streams/status): each stream's state, by
/// StreamType order (the response's TreeMap).
pub fn status(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    let metadata = node.indices_service()?.streams_metadata();
    let fields: Vec<String> = STREAM_TYPES
        .into_iter()
        .map(|t| format!(r#"{}:{{"enabled":{}}}"#, crate::json::string(t.stream_name()), metadata.is_enabled(t)))
        .collect();
    Ok(Response::json(200, format!("{{{}}}", fields.join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_params_are_reported() {
        assert!(restricted_params_failure(&["index".to_string(), "refresh".to_string()]).is_none());
        let e = restricted_params_failure(&["index".to_string(), "list_executed_pipelines".to_string()]).unwrap();
        assert!(e.reason.starts_with("When writing to a stream, only the following parameters are allowed: ["));
        assert!(e.reason.contains("however the following were used: ["));
        assert!(e.reason.contains("list_executed_pipelines"));
    }
}
