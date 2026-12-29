// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestPutMappingAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/mapping/put/PutMappingRequest.java
//     (default indices options, validate)
//   server/src/main/java/org/elasticsearch/action/admin/indices/mapping/put/TransportPutMappingAction.java
//     (masterOperation, resolveIndices, performMappingUpdate)
//   server/src/main/java/org/elasticsearch/action/admin/indices/mapping/put/PutMappingClusterStateUpdateRequest.java
//   server/src/main/java/org/elasticsearch/common/compress/CompressedXContent.java (fromJSON)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingParser.java (convertToMap: ordered)
//
// PUT/POST /{index}/_mapping[s]: the mapping update of every concrete index
// the expressions name, as one task (IndicesService::put_mapping).

use es_data::json::parse as parse_json;
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;

use crate::action::{Node, Resolved};
use crate::admin::to_value;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, concrete_write_index, Project};
use crate::rest::RestRequest;

/// PutMappingRequest's default indices options: unavailable targets fail,
/// wildcards expand to open and closed indices and must match one at least,
/// aliases may name several indices, no selectors.
const PUT_MAPPING_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: false,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// CompressedXContent.fromJSON copying a malformed body: Jackson's
/// exception (an unexpected end of input is a JsonEOFException), with the
/// builder's failed close suppressed when a container was left open
/// (DIVERGENCES D-0001: our message text).
fn malformed_body(body: &[u8], e: es_data::json::JsonError) -> EsException {
    // the 1-based line and column of the failure as an offset: at the end
    // of the body, the input ended unexpectedly
    let mut offset = 0usize;
    let mut line = 1usize;
    while offset < body.len() && line < e.line {
        if body[offset] == b'\n' {
            line += 1;
        }
        offset += 1;
    }
    offset += e.column.saturating_sub(1);
    let at_end = offset >= body.len() || e.message.contains("end of input");
    let kind = if at_end { "json_e_o_f_exception" } else { "json_parse_exception" };
    let mut ex = EsException::java(kind, e.message);
    ex.status = 500;
    let opened = body.iter().find(|b| !b.is_ascii_whitespace()).is_some_and(|b| matches!(b, b'{' | b'['));
    if opened {
        ex.suppressed.push(
            EsException::java("illegal_state_exception", "Failed to close the XContentBuilder")
                .with_cause(EsException::java("i_o_exception", "Unclosed object or array found")),
        );
    }
    ex
}

/// RestPutMappingAction.prepareRequest, then TransportPutMappingAction.
pub fn put_mapping(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let body = req.required_content()?;
    let ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, PUT_MAPPING_OPTIONS)?;
    let write_index_only = req.param_as_bool("write_index_only", false)?;
    req.finish_prepare()?;
    // validate(): requiredContent leaves no empty source
    let acknowledged = execute_put_mapping(node, &expressions, options, write_index_only, body, ack_timeout)?;
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// TransportPutMappingAction from checkBlock on, for a JSON source:
/// whether the update was acknowledged
pub(crate) fn execute_put_mapping(
    node: &Node,
    expressions: &[String],
    options: IndicesOptions,
    write_index_only: bool,
    body: &[u8],
    ack_timeout: Option<i64>,
) -> Result<bool, EsException> {
    let indices = node.indices_service()?;
    let project = Project::from_node(node)?;
    // checkBlock: the concrete indices of the expressions, whatever
    // write_index_only
    project.check_blocks(BlockLevel::MetadataWrite, &concrete_index_names(&project, options, true, expressions)?)?;
    // masterOperation: resolveIndices
    let names: Vec<String> = if write_index_only {
        let mut out: Vec<String> = Vec::new();
        for e in expressions {
            // a null write index (allowed by allow_no_indices) names nothing here
            if let Some(name) = concrete_write_index(&project, options, e, true)? {
                out.push(name);
            }
        }
        out
    } else {
        concrete_index_names(&project, options, true, expressions)?
    };
    for name in &names {
        if !matches!(node.resolve(name), Some(Resolved::Managed(_))) {
            return Err(EsException::not_supported(format!("updating the mapping of index [{name}] is not supported yet")));
        }
    }
    // performMappingUpdate: the cluster state update request normalizes the
    // source (CompressedXContent.fromJSON), MapperService.merge reads it
    // into an ordered map
    let parsed = parse_json(body).map_err(|e| malformed_body(body, e))?;
    let started = std::time::Instant::now();
    let published = indices.put_mapping(&names, &to_value(&parsed))?;
    Ok(crate::ack::acknowledged(ack_timeout, published, started.elapsed()))
}
