// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestResizeHandler.java (prepareRequest; the shrink, split and clone routes)
//   action/admin/indices/shrink/ResizeRequest.java (PARSER, validate)
//   action/admin/indices/shrink/TransportResizeAction.java (masterOperation: the names' date math,
//     the response)
//   action/admin/indices/create/CreateIndexRequest.java (validate; settings and aliases from maps)
//   cluster/metadata/MetadataCreateIndexService.java (createIndex: the wait for active shards)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/ObjectParser.java (the unknown field and
//     failed-to-parse messages)
//
// POST|PUT /{index}/_shrink|_split|_clone/{target}: the body is a
// "resize_request" ObjectParser (settings, aliases, max_primary_shard_size);
// the response is a create index response for the target.

use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::byte_size::parse_bytes_size_value;
use es_index::errors::EsException;
use es_index::indices::ResizeRequest;
use es_index::resize::ResizeType;
use es_index::settings::{flatten_settings, parse_active_shard_count};
use serde_json::Value;

use crate::action::Node;
use crate::admin::{body_parse_error, to_value};
use crate::aliases::did_you_mean;
use crate::http::Response;
use crate::json::string;
use crate::rest::RestRequest;

/// ResizeRequest.PARSER's fields
const RESIZE_FIELDS: [&str; 3] = ["settings", "aliases", "max_primary_shard_size"];

/// XContentParseException at a token's location
fn xcp(at: (usize, usize), message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", at.0, at.1))
}

fn at(n: &JNode) -> (usize, usize) {
    (n.line, n.column)
}

/// ResizeRequest.fromXContent into `req`
fn parse_body(root: &JNode, req: &mut ResizeRequest) -> Result<(), EsException> {
    let JVal::Obj(fields) = &root.val else {
        return Err(xcp(at(root), format!("[resize_request] Expected START_OBJECT but was: {}", root.val.token_name())));
    };
    for (key, value) in fields {
        if !RESIZE_FIELDS.contains(&key.as_str()) {
            let key_at = value.key.unwrap_or(at(value));
            return Err(xcp(key_at, format!("[resize_request] unknown field [{key}]{}", did_you_mean(key, &RESIZE_FIELDS))));
        }
        let failed = |inner: EsException, where_: (usize, usize)| {
            xcp(where_, format!("[resize_request] failed to parse field [{key}]")).with_cause(inner)
        };
        match (key.as_str(), &value.val) {
            ("max_primary_shard_size", JVal::Str(s)) => {
                let size = parse_bytes_size_value(s, "max_primary_shard_size").map_err(|e| failed(e, at(value)))?;
                req.max_primary_shard_size = Some(size.bytes);
            }
            ("settings" | "aliases", JVal::Obj(_)) => {
                let Value::Object(map) = to_value(value) else { unreachable!("an object") };
                if key == "settings" {
                    req.settings = flatten_settings(&map).map_err(|e| failed(e, value.end))?;
                } else {
                    req.aliases =
                        crate::aliases::create_index_aliases(&Value::Object(map)).map_err(|e| failed(e, value.end))?;
                }
            }
            _ => {
                return Err(xcp(
                    at(value),
                    format!("[resize_request] {key} doesn't support values of type: {}", value.val.token_name()),
                ))
            }
        }
    }
    Ok(())
}

/// RestResizeHandler.prepareRequest, then TransportResizeAction
pub fn resize(node: &Node, req: &RestRequest, ty: ResizeType) -> Result<Response, EsException> {
    let source = req.param("index").unwrap_or_default();
    let target = req.param("target").unwrap_or_default();
    let ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let mut request = ResizeRequest {
        ty,
        source: source.clone(),
        target: target.clone(),
        provided_name: None,
        settings: Default::default(),
        aliases: Vec::new(),
        max_primary_shard_size: None,
        wait_for_active_shards: None,
    };
    if req.has_content() {
        let root = parse_json(req.content()).map_err(body_parse_error)?;
        parse_body(&root, &mut request)?;
    }
    request.wait_for_active_shards = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;
    // ResizeRequest.validate
    let mut errors = Vec::new();
    if request.settings.keys().any(|k| k.starts_with("index.sort.")) {
        errors.push("can't override index sort when resizing an index".to_string());
    }
    if ty == ResizeType::Split && !request.settings.contains_key("index.number_of_shards") {
        errors.push("index.number_of_shards is required for split operations".to_string());
    }
    if request.max_primary_shard_size.is_some_and(|b| b <= 0) {
        errors.push("max_primary_shard_size must be greater than 0".to_string());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    // masterOperation: both names' date math
    request.source = crate::resolver::resolve_date_math(&source)?;
    let resolved = crate::resolver::resolve_date_math(&target)?;
    if resolved != target {
        request.provided_name = Some(target);
    }
    request.target = resolved;
    for (alias, _) in request.aliases.iter_mut() {
        *alias = crate::resolver::resolve_date_math(alias)?;
    }
    let indices = node.indices_service()?;
    let started = std::time::Instant::now();
    let svc = indices.resize_index(&request, &crate::aliases::validate_alias_filter)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, true, started.elapsed());
    let wait_for = request.wait_for_active_shards;
    let reachable = match wait_for {
        None | Some(0) | Some(1) => true,
        Some(-1) => svc.number_of_replicas() == 0,
        Some(_) => false,
    };
    let shards = acknowledged && crate::ack::shards_acknowledged(wait_for == Some(0), reachable, true, ack_timeout);
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":{acknowledged},"shards_acknowledged":{shards},"index":{}}}"#, string(&request.target)),
    ))
}
