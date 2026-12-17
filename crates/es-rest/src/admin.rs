// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestCreateIndexAction.java
//     (prepareRequest, prepareMappings)
//   server/src/main/java/org/elasticsearch/action/admin/indices/create/CreateIndexRequest.java (source)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java (map(): HashMaps)
//   server/src/main/java/org/elasticsearch/action/admin/indices/flush/FlushRequest.java (validate)
//   server/src/main/java/org/elasticsearch/action/admin/indices/create/CreateIndexResponse.java
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestDeleteIndexAction.java
//   server/src/main/java/org/elasticsearch/action/support/DestructiveOperations.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/delete/{DeleteIndexRequest,TransportDeleteIndexAction}.java
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/{RestRefreshAction,RestFlushAction}.java
//   server/src/main/java/org/elasticsearch/action/support/IndicesOptions.java (fromRequest parameters)
//   server/src/main/java/org/elasticsearch/action/support/broadcast/{BaseBroadcastResponse,BroadcastRequest}.java
//     (_shards, default indices options)
//   server/src/main/java/org/elasticsearch/action/support/replication/TransportBroadcastReplicationAction.java
//     (concrete indices)
//
// Index administration: create, delete, refresh, flush. Delete, refresh and
// flush resolve index expressions (wildcards, exclusions) like
// Elasticsearch; the indices options parameters of refresh and flush are
// explicit feature_not_supported errors.

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::errors::EsException;
use es_index::indices::CreateIndexRequest;
use es_index::settings::{flatten_settings, normalize_index_prefix, parse_active_shard_count, validate_create_settings};
use serde_json::Value;

use crate::action::{Node, Resolved};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// The order-preserving tree es-data reads, as serde_json values.
pub fn to_value(n: &JNode) -> Value {
    match &n.val {
        JVal::Null => Value::Null,
        JVal::Bool(b) => Value::Bool(*b),
        JVal::Num { raw, .. } => serde_json::from_str::<serde_json::Number>(raw)
            .map(Value::Number)
            .unwrap_or_else(|_| raw.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).unwrap_or(Value::Null)),
        JVal::Str(s) => Value::String(s.clone()),
        JVal::Arr(items) => Value::Array(items.iter().map(to_value).collect()),
        JVal::Obj(fields) => Value::Object(fields.iter().map(|(k, v)| (k.clone(), to_value(v))).collect()),
    }
}

/// A request body that failed to parse as JSON.
pub fn body_parse_error(e: es_data::json::JsonError) -> EsException {
    let reason = format!("[{}:{}] {}", e.line, e.column, e.message);
    EsException::java("x_content_parse_exception", reason.clone()).with_cause(EsException::java("json_parse_exception", e.message))
}

/// IndicesOptions.fromRequest: the expression-resolution options.
pub(crate) fn reject_indices_options(req: &RestRequest) -> Result<(), EsException> {
    for p in ["expand_wildcards", "ignore_unavailable", "allow_no_indices", "ignore_throttled"] {
        if req.param(p).is_some() {
            return Err(EsException::not_supported(format!("[{p}] is not supported yet")));
        }
    }
    Ok(())
}

/// TransportBroadcastReplicationAction's concrete indices (the request's
/// default options, data streams included); indices given as name=dir are
/// named exactly (all of them for none or `_all`).
fn resolve_names<'n>(node: &'n Node, expr: Option<&str>) -> Result<Vec<Resolved<'n>>, EsException> {
    if node.indices.is_some() {
        let project = Project::from_node(node)?;
        let expressions = split_string_by_comma(expr.unwrap_or(""));
        let names = concrete_index_names(&project, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED, true, &expressions)?;
        return names.iter().map(|n| node.resolve(n).ok_or_else(|| EsException::index_not_found(n))).collect();
    }
    let names: Vec<&str> = match expr {
        None | Some("_all") | Some("") => return Ok(node.all_visible()),
        Some(e) => e.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
    };
    let mut out = Vec::new();
    for name in names {
        if name.contains('*') || name.starts_with('-') || name == "_all" {
            return Err(EsException::not_supported(format!("index expression [{name}] is not supported yet")));
        }
        match node.resolve(name) {
            Some(r) => out.push(r),
            None => return Err(EsException::index_not_found(name)),
        }
    }
    Ok(out)
}

/// XContentParser.map() reads every object of the body into a
/// java.util.HashMap, and CreateIndexRequest.mapping re-serializes it: the
/// mapping MappingParser walks has every object's keys in the order a
/// HashMap filled in document order iterates (which error a mapping with
/// several problems reports depends on it).
fn java_hash_map_order(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<Option<(String, Value)>> = map.into_iter().map(Some).collect();
            let order = {
                let keys: Vec<&str> = entries.iter().map(|e| e.as_ref().expect("all present").0.as_str()).collect();
                hash_map_order(&keys)
            };
            Value::Object(
                order
                    .into_iter()
                    .map(|i| {
                        let (k, v) = entries[i].take().expect("each index once");
                        (k, java_hash_map_order(v))
                    })
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(java_hash_map_order).collect()),
        other => other,
    }
}

/// RestCreateIndexAction.prepareRequest + MetadataCreateIndexService.
pub fn create_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let name = req.param("index").unwrap_or_default();
    let mut create = CreateIndexRequest { name: name.clone(), ..Default::default() };
    if req.has_content() {
        let parsed = parse_json(req.content()).map_err(body_parse_error)?;
        let fields: Vec<(String, JNode)> = match parsed.val {
            JVal::Obj(fields) => fields,
            JVal::Arr(items) if items.is_empty() => Vec::new(),
            other => {
                return Err(EsException::not_supported(format!(
                    "a create index body starting with [{}] is not supported yet",
                    other.token_name()
                )))
            }
        };
        // prepareMappings
        if let Some((_, m)) = fields.iter().find(|(k, _)| k == "mappings") {
            if let JVal::Obj(inner) = &m.val {
                if inner.len() == 1 && inner[0].0 == "_doc" {
                    return Err(EsException::illegal_argument("The mapping definition cannot be nested under a type [_doc]."));
                }
            }
        }
        // CreateIndexRequest.source walks the java.util.HashMap the body was read into
        let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        for i in hash_map_order(&keys) {
            let (key, value) = &fields[i];
            let JVal::Obj(_) = &value.val else {
                if matches!(key.as_str(), "settings" | "mappings" | "aliases") {
                    return Err(EsException::new("parse_exception", format!("key [{key}] must be an object"), 400));
                }
                return Err(EsException::new("parse_exception", format!("unknown key [{key}] for create index"), 400));
            };
            let Value::Object(map) = to_value(value) else { unreachable!() };
            match key.as_str() {
                "settings" => create.settings = flatten_settings(&map)?,
                "mappings" => create.mapping = (!map.is_empty()).then(|| java_hash_map_order(Value::Object(map))),
                "aliases" => create.aliases = crate::aliases::create_index_aliases(&Value::Object(map))?,
                _ => return Err(EsException::new("parse_exception", format!("unknown key [{key}] for create index"), 400)),
            }
        }
    }
    let _ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;
    // only the primary ever becomes active here: ALL is satisfiable
    // without replicas, any count above one never is
    let needs_more = match wait_for {
        None | Some(0) | Some(1) => false,
        Some(-1) => validate_create_settings(&normalize_index_prefix(create.settings.clone())).is_ok_and(|s| s.replicas > 0),
        Some(_) => true,
    };
    if needs_more {
        return Err(EsException::not_supported(
            "waiting for more than one active shard copy is not supported yet (replicas stay unassigned)",
        ));
    }
    // TransportCreateIndexAction.masterOperation: the index is created
    // under the date math resolution of the requested name, which stays
    // the provided_name setting
    let resolved = crate::resolver::resolve_date_math(&name)?;
    if resolved != name {
        create.provided_name = Some(std::mem::replace(&mut create.name, resolved));
    }
    // resolveAndValidateAliases resolves date math in alias names
    for (alias, _) in create.aliases.iter_mut() {
        *alias = crate::resolver::resolve_date_math(alias)?;
    }
    let indices = node.indices_service()?;
    indices.create_index(&create, &crate::aliases::validate_alias_filter)?;
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":true,"shards_acknowledged":true,"index":{}}}"#, string(&create.name)),
    ))
}

/// DeleteIndexRequest.DEFAULT_INDICES_OPTIONS: open and closed indices,
/// aliases never resolve, no selectors.
const DELETE_INDEX_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: false,
    allow_closed_indices: true,
    allow_selectors: false,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: true,
};

/// DestructiveOperations.failDestructive
pub(crate) fn fail_destructive(requires_name: bool, expressions: &[String]) -> Result<(), EsException> {
    if !requires_name {
        return Ok(());
    }
    let wildcard = |e: &String| e == "_all" || e.contains('*');
    let refused = match expressions {
        [] => true,
        [one] => wildcard(one),
        // MATCH_NONE_PATTERN operates on no indices
        [a, b] if a == "*" && b == "-*" => false,
        many => many.iter().any(wildcard),
    };
    if refused {
        return Err(EsException::illegal_argument("Wildcard expressions or all indices are not allowed"));
    }
    Ok(())
}

/// RestDeleteIndexAction + TransportDeleteIndexAction + MetadataDeleteIndexService.
pub fn delete_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, DELETE_INDEX_OPTIONS)?;
    req.finish_prepare()?;
    // TransportAction.execute: validate, then doExecute
    if expressions.is_empty() {
        return Err(EsException::validation(&["index / indices is missing".to_string()]));
    }
    fail_destructive(node.settings.destructive_requires_name, &expressions)?;
    // masterOperation: concreteIndices against the cluster state
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, &expressions)?;
    if !names.is_empty() {
        node.indices_service()?.delete_indices(&names)?;
    }
    Ok(Response::json(200, r#"{"acknowledged":true}"#.into()))
}

fn shards_body(total: u32, successful: u32) -> String {
    format!(r#"{{"_shards":{{"total":{total},"successful":{successful},"failed":0}}}}"#)
}

/// RestRefreshAction / RestFlushAction: every primary of each index,
/// replicas counted in the total but unassigned.
pub fn refresh_or_flush(node: &Node, req: &RestRequest, flush: bool) -> Result<Response, EsException> {
    let expr = req.param("index");
    reject_indices_options(req)?;
    let force = if flush { req.param_as_bool("force", false)? } else { false };
    // wait_if_ongoing=false lets InternalEngine.flush skip when another
    // flush holds its lock. Here a flush runs under the shard mutex, so a
    // request that gets the mutex finds no flush ongoing: always the
    // "not ongoing" branch of that race, never a skipped flush.
    let wait_if_ongoing = if flush { req.param_as_bool("wait_if_ongoing", true)? } else { true };
    req.finish_prepare()?;
    // FlushRequest.validate
    if force && !wait_if_ongoing {
        return Err(EsException::validation(&["wait_if_ongoing must be true for a force flush".to_string()]));
    }
    let targets = resolve_names(node, expr.as_deref())?;
    let (mut total, mut successful) = (0u32, 0u32);
    for t in targets {
        match t {
            Resolved::Managed(svc) => {
                if flush {
                    svc.flush(force)?;
                } else {
                    svc.refresh()?;
                }
                total += svc.number_of_shards() * (1 + svc.number_of_replicas());
                successful += svc.number_of_shards();
            }
            // read-only copies: nothing buffered to refresh or commit
            Resolved::Static(entry) => {
                total += entry.number_of_shards * (1 + entry.replicas);
                successful += entry.number_of_shards;
            }
        }
    }
    Ok(Response::json(200, shards_body(total, successful)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_operations_need_names() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let refused = |xs: &[&str]| fail_destructive(true, &v(xs)).is_err();
        assert!(refused(&[]));
        assert!(refused(&["_all"]));
        assert!(refused(&["logs-*"]));
        assert!(refused(&["a", "b*"]));
        assert!(!refused(&["*", "-*"]));
        assert!(refused(&["-*", "*"]));
        assert!(!refused(&["a", "b"]));
        assert!(fail_destructive(false, &v(&["*"])).is_ok());
        assert_eq!(
            fail_destructive(true, &v(&["*"])).unwrap_err().reason,
            "Wildcard expressions or all indices are not allowed"
        );
    }

    #[test]
    fn bodies_convert_with_number_text() {
        let n = parse_json(br#"{"a":1,"b":[true,null,"x"],"c":1.5}"#).unwrap();
        assert_eq!(to_value(&n), serde_json::json!({"a":1,"b":[true,null,"x"],"c":1.5}));
    }
}
