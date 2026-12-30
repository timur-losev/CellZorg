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
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (createIndex: the wait for active shards after an acknowledged creation)
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestDeleteIndexAction.java
//   server/src/main/java/org/elasticsearch/action/support/DestructiveOperations.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/delete/{DeleteIndexRequest,TransportDeleteIndexAction}.java
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/{RestRefreshAction,RestFlushAction}.java
//   server/src/main/java/org/elasticsearch/action/support/IndicesOptions.java (fromRequest parameters)
//   server/src/main/java/org/elasticsearch/action/support/broadcast/{BaseBroadcastResponse,BroadcastRequest}.java
//     (_shards, default indices options)
//   server/src/main/java/org/elasticsearch/action/support/replication/TransportBroadcastReplicationAction.java
//     (concrete indices, the replicas' failures as shard failures)
//   server/src/main/java/org/elasticsearch/action/admin/indices/flush/TransportFlushAction.java
//     (the shard requests: each primary flushed, then its copies)
//   server/src/main/java/org/elasticsearch/action/support/DefaultShardOperationFailedException.java
//   server/src/main/java/org/elasticsearch/rest/action/RestActions.java (buildBroadcastShardsHeader)
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestForceMergeAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/forcemerge/{ForceMergeRequest,TransportForceMergeAction}.java
//   server/src/main/java/org/elasticsearch/action/support/broadcast/node/TransportBroadcastByNodeAction.java
//     (blocks after resolution)
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestClearIndicesCacheAction.java
//   server/src/main/java/org/elasticsearch/action/admin/indices/cache/clear/TransportClearIndicesCacheAction.java
//   server/src/main/java/org/elasticsearch/indices/IndicesService.java (clearIndexShardCache)
//   server/src/main/java/org/elasticsearch/index/IndexService.java (clearCaches)
//
// Index administration: create, delete, refresh, flush. Delete, refresh and
// flush resolve index expressions (wildcards, exclusions) like
// Elasticsearch; the indices options parameters of refresh and flush are
// explicit feature_not_supported errors.

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{parse as parse_json, JVal, Node as JNode};
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::indices::CreateIndexRequest;
use es_index::settings::{flatten_settings, parse_active_shard_count};
use es_transport::broadcast_by_node::{
    BroadcastRequest, ClearIndicesCacheRequest, ForceMergeRequest, CLEAR_CACHE_ACTION_NAME, FORCE_MERGE_ACTION_NAME,
};
use es_transport::replication::FlushRequest;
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
    if e.at_end {
        // JsonXContentParser.handleParserException: a JsonEOFException
        let reason = format!("[{}:{}] Unexpected end of file", e.line, e.column);
        return EsException::java("x_content_e_o_f_exception", reason).with_cause(EsException::java("json_e_o_f_exception", e.message));
    }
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
    resolve_names_with(node, expr, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)
}

/// resolve_names with the request's indices options.
fn resolve_names_with<'n>(node: &'n Node, expr: Option<&str>, options: IndicesOptions) -> Result<Vec<Resolved<'n>>, EsException> {
    if node.indices.is_some() {
        let project = Project::from_node(node)?;
        let expressions = split_string_by_comma(expr.unwrap_or(""));
        let names = concrete_index_names(&project, options, true, &expressions)?;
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
pub(crate) fn java_hash_map_order(v: Value) -> Value {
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
    let ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;
    // the dot-prefix validation module's action filter
    crate::dot_prefix::validate_index(Some(req), &name);
    // checked against the index's settings once templates are applied
    create.wait_for_active_shards = wait_for;
    create.ack_timeout = ack_timeout;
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
    let mut wait_for = wait_for;
    if crate::features::is_system_name(&create.name) {
        create = crate::features::managed_system_index_request(&create)?;
        create.ack_timeout = ack_timeout;
        // ActiveShardCount.ALL
        wait_for = Some(-1);
        create.wait_for_active_shards = wait_for;
    }
    let indices = node.indices_service()?;
    let started = std::time::Instant::now();
    let svc = indices.create_index(&create, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, true, started.elapsed());
    // MetadataCreateIndexService.createIndex: an acknowledged creation then
    // waits for its new copies. Only the primary ever becomes active on
    // this node: ALL is met once the replicas expanded to none, a count
    // above one copy never is, and the wait runs the timeout out.
    let reachable = match wait_for {
        None | Some(0) | Some(1) => true,
        Some(-1) => svc.number_of_replicas() == 0,
        Some(_) => false,
    };
    // a primary the enable decider keeps unassigned, or whose recovery
    // failed, never becomes active
    let reachable = reachable && !svc.has_unassigned_primary();
    let shards = acknowledged && crate::ack::shards_acknowledged(wait_for == Some(0), reachable, true, ack_timeout);
    Ok(Response::json(
        200,
        format!(r#"{{"acknowledged":{acknowledged},"shards_acknowledged":{shards},"index":{}}}"#, string(&create.name)),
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
    let ack_timeout = req.param_as_time("timeout")?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, DELETE_INDEX_OPTIONS)?;
    req.finish_prepare()?;
    let acknowledged = execute_delete_index(node, &expressions, options, ack_timeout)?;
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// TransportDeleteIndexAction from TransportAction.execute on: the
/// request validated, doExecute's destructive operations check, then
/// masterOperation. Whether the deletion was acknowledged.
pub(crate) fn execute_delete_index(
    node: &Node,
    expressions: &[String],
    options: IndicesOptions,
    ack_timeout: Option<i64>,
) -> Result<bool, EsException> {
    if expressions.is_empty() {
        return Err(EsException::validation(&["index / indices is missing".to_string()]));
    }
    fail_destructive(node.destructive_requires_name(), expressions)?;
    // masterOperation: concreteIndices against the cluster state
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, false, expressions)?;
    // TransportDeleteIndexAction.checkBlock: indicesAllowReleaseResources
    project.check_release_resources(&names)?;
    let mut acknowledged = true;
    if !names.is_empty() {
        let started = std::time::Instant::now();
        let published = node.indices_service()?.delete_indices(&names)?;
        acknowledged = crate::ack::acknowledged(ack_timeout, published, started.elapsed());
    }
    Ok(acknowledged)
}

fn shards_body(total: u32, successful: u32) -> String {
    format!(r#"{{"_shards":{{"total":{total},"successful":{successful},"failed":0}}}}"#)
}

/// RestRefreshAction / RestFlushAction: every primary of each index,
/// replicas counted in the total but unassigned.
pub fn refresh_or_flush(node: &Node, req: &RestRequest, flush: bool) -> Result<Response, EsException> {
    let expr = req.param("index");
    // RefreshRequest / FlushRequest: BroadcastRequest's default options
    // (indices named as directories take none)
    if node.indices.is_none() {
        reject_indices_options(req)?;
    }
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?;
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
    let targets = resolve_names_with(node, expr.as_deref(), options)?;
    let (mut total, mut successful) = (0u32, 0u32);
    let mut failures: Vec<crate::write_replication::CopyFailure> = Vec::new();
    let mut flush_request: Option<FlushRequest> = None;
    for t in targets {
        match t {
            Resolved::Managed(svc) if !flush => {
                svc.refresh()?;
                // TransportShardRefreshAction: each active primary's
                // refresh replicated to its copies on other nodes
                for shard in 0..svc.number_of_shards() {
                    if !svc.primary_active(shard) {
                        total += 1 + svc.number_of_replicas();
                        continue;
                    }
                    let info = crate::write_replication::replicate_refresh(node, &svc, shard);
                    total += info.total;
                    successful += info.successful;
                    failures.extend(info.failures);
                }
            }
            Resolved::Managed(svc) => {
                // TransportShardFlushAction: each active primary flushed,
                // then its copies on other nodes
                let request = flush_request.get_or_insert_with(|| FlushRequest {
                    parent_task: None,
                    // RestFlushAction: Strings.splitStringByCommaToArray
                    indices: split_string_by_comma(expr.as_deref().unwrap_or_default()),
                    indices_options: options.to_wire(),
                    timeout: None,
                    force,
                    wait_if_ongoing,
                });
                for shard in 0..svc.number_of_shards() {
                    if !svc.primary_active(shard) {
                        total += 1 + svc.number_of_replicas();
                        continue;
                    }
                    svc.flush_shard(shard, force)?;
                    let info = crate::write_replication::replicate_flush(node, &svc, shard, request);
                    total += info.total;
                    successful += info.successful;
                    failures.extend(info.failures);
                }
            }
            // read-only copies: nothing buffered to refresh or commit
            Resolved::Static(entry) => {
                total += entry.number_of_shards * (1 + entry.replicas);
                successful += entry.number_of_shards;
            }
        }
    }
    if failures.is_empty() {
        return Ok(Response::json(200, shards_body(total, successful)));
    }
    Ok(Response::json(200, format!(r#"{{"_shards":{}}}"#, broadcast_replication_shards(total, successful, &failures))))
}

/// RestActions.buildBroadcastShardsHeader of a broadcast replication
/// (TransportBroadcastReplicationAction): each replica failure as a
/// DefaultShardOperationFailedException
fn broadcast_replication_shards(total: u32, successful: u32, failures: &[crate::write_replication::CopyFailure]) -> String {
    let failures: Vec<crate::broadcast_by_node::ShardFailure> = failures
        .iter()
        .map(|f| crate::broadcast_by_node::ShardFailure { index: f.index.clone(), shard: f.shard, cause: f.cause.clone() })
        .collect();
    crate::broadcast_by_node::shards_header(total, successful, &failures)
}

/// RestForceMergeAction + TransportForceMergeAction: every shard of each
/// index merged (all shard copies counted; unassigned replicas do not
/// succeed), then flushed and refreshed unless flush=false. The copies on
/// the nodes that joined this one are merged there
/// (indices:admin/forcemerge[n]), with the same merge uuid.
pub fn force_merge(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expr = req.param("index");
    reject_indices_options(req)?;
    // ForceMergeRequest.Defaults
    let max_num_segments = req.param_as_int("max_num_segments")?.unwrap_or(-1);
    let only_expunge_deletes = req.param_as_bool("only_expunge_deletes", false)?;
    let flush = req.param_as_bool("flush", true)?;
    let wait_for_completion = req.param_as_bool("wait_for_completion", true)?;
    req.finish_prepare()?;
    // ForceMergeRequest.validate (also before forking a task)
    if only_expunge_deletes && max_num_segments != -1 {
        return Err(EsException::validation(&["cannot set only_expunge_deletes and max_num_segments at the same time, those two parameters are mutually exclusive".to_string()]));
    }
    if !wait_for_completion {
        return force_merge_in_background(node, expr, flush, max_num_segments, only_expunge_deletes);
    }
    let body = merge_targets(node, expr.as_deref(), flush, max_num_segments, only_expunge_deletes)?;
    Ok(Response::json(200, body))
}

/// RestForceMergeAction with wait_for_completion=false: the request
/// (validated already) runs as a task of its own, which stores its result
/// in `.tasks` when it ends (setShouldStoreResult); the response names the
/// task (sendTask).
fn force_merge_in_background(
    node: &Node,
    expr: Option<String>,
    flush: bool,
    max_num_segments: i32,
    only_expunge_deletes: bool,
) -> Result<Response, EsException> {
    let shared = node
        .this
        .client()
        .node()
        .ok_or_else(|| EsException::not_supported("[wait_for_completion=false] on [_forcemerge] where the node is not shared"))?;
    let request_task = crate::tasks::current();
    let headers = request_task.as_ref().map(|t| t.headers.clone()).unwrap_or_default();
    // ForceMergeRequest.getDescription: Arrays.toString of the indices
    let indices = expr.as_deref().map(split_string_by_comma).unwrap_or_default();
    let description = format!(
        "Force-merge indices [{}], maxSegments[{max_num_segments}], onlyExpungeDeletes[{only_expunge_deletes}], flush[{flush}]",
        indices.join(", ")
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("forcemerge-task".to_string())
        .stack_size(crate::http::CONNECTION_STACK_SIZE)
        .spawn(move || {
            let node = shared;
            let guard = node.tasks.register(crate::tasks::NewTask {
                kind: "transport",
                action: "indices:admin/forcemerge",
                description,
                parent: crate::tasks::TaskId::empty(),
                headers,
                cancellable: false,
            });
            let _current = crate::tasks::enter(Some(guard.task.clone()));
            let _ = sender.send(guard.task.id);
            // TaskResultStoringActionListener: the response, or the
            // failure, stored before the task unregisters
            let outcome = merge_targets(&node, expr.as_deref(), flush, max_num_segments, only_expunge_deletes);
            if let Err(e) = crate::task_results::store(&node, &guard.task, &outcome) {
                eprintln!("couldn't store the result of task [{}:{}]: {}", node.local.id, guard.task.id, e.reason);
            }
            drop(guard);
        })
        .map_err(|e| EsException::internal(format!("could not start the task's thread: {e}")))?;
    let id = receiver.recv().map_err(|_| EsException::internal("the task's thread ended before it registered"))?;
    let body = format!(r#"{{"task":{}}}"#, crate::json::string(&format!("{}:{id}", node.local.id)));
    Ok(Response::json(200, body))
}

/// TransportForceMergeAction: each target's shards merged; the
/// BroadcastResponse's body.
fn merge_targets(
    node: &Node,
    expr: Option<&str>,
    flush: bool,
    max_num_segments: i32,
    only_expunge_deletes: bool,
) -> Result<String, EsException> {
    let targets = resolve_names(node, expr)?;
    // TransportBroadcastByNodeAction: METADATA_WRITE blocks of the
    // concrete indices
    if node.indices.is_some() {
        let names: Vec<String> = targets
            .iter()
            .filter_map(|t| match t {
                Resolved::Managed(svc) => Some(svc.name().to_string()),
                Resolved::Static(_) => None,
            })
            .collect();
        Project::from_node(node)?.check_blocks(BlockLevel::MetadataWrite, &names)?;
    }
    // ForceMergeRequest: one random uuid for every shard of the request
    let uuid = es_index::uuids::random_base64_uuid();
    let (mut total, mut successful) = (0u32, 0u32);
    let mut names = Vec::new();
    for t in targets {
        match t {
            Resolved::Managed(svc) => {
                names.push(svc.name().to_string());
                svc.force_merge(flush, max_num_segments, only_expunge_deletes, &uuid)?;
                total += svc.number_of_shards() * (1 + svc.number_of_replicas());
                successful += svc.number_of_shards();
            }
            // indices served from their directories are read-only
            Resolved::Static(_) => {
                return Err(EsException::not_supported("force merging an index served read-only is not supported"));
            }
        }
    }
    // the copies on the nodes that joined this one, merged there
    let request = ForceMergeRequest {
        broadcast: broadcast_request(expr),
        max_num_segments,
        only_expunge_deletes,
        flush,
        force_merge_uuid: uuid,
    };
    let (answered, failures) =
        crate::broadcast_by_node::send_empty(node, FORCE_MERGE_ACTION_NAME, &names, &|out, version| request.write(out, version))?;
    Ok(broadcast_body(total, successful + answered, &failures))
}

/// The BroadcastRequest a node request carries: the indices as requested,
/// BroadcastRequest's default options (the only ones taken here), no
/// timeout
fn broadcast_request(expr: Option<&str>) -> BroadcastRequest {
    BroadcastRequest {
        parent_task: None,
        indices: expr.map(split_string_by_comma).unwrap_or_default(),
        indices_options: IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED.to_wire(),
        timeout: None,
    }
}

/// BroadcastResponse: the shards header alone
fn broadcast_body(total: u32, successful: u32, failures: &[crate::broadcast_by_node::ShardFailure]) -> String {
    format!(r#"{{"_shards":{}}}"#, crate::broadcast_by_node::shards_header(total, successful, failures))
}

/// IndicesService.clearIndexShardCache: the field data when asked for, or
/// when no cache is named (of the named fields only, when fields are
/// given); the request cache when asked for, or when nothing is named.
/// This node keeps no query cache.
pub(crate) fn clear_shard_caches(
    node: &Node,
    svc: &es_index::indices::IndexService,
    shard: u32,
    query: bool,
    fielddata: bool,
    request: bool,
    fields: &[String],
) -> Result<(), EsException> {
    let metrics = svc.shard_metrics(shard)?;
    if fielddata || (!query && !request) {
        if fields.is_empty() {
            metrics.field_data.clear();
        } else {
            for f in fields {
                metrics.field_data.clear_field(f);
            }
        }
    }
    if request || (!query && !fielddata && fields.is_empty()) {
        node.request_cache.clear(&metrics.request_cache);
    }
    Ok(())
}

/// The actions that reach this node's copies only: an index with a copy
/// assigned to another node is refused until they reach those too.
pub(crate) fn refuse_copies_elsewhere(svc: &es_index::indices::IndexService, action: &str) -> Result<(), EsException> {
    if svc.has_assigned_replicas() {
        return Err(EsException::not_supported(format!(
            "{action} index [{}], which has copies on other nodes, is not supported yet",
            svc.name()
        )));
    }
    Ok(())
}

/// RestClearIndicesCacheAction + TransportClearIndicesCacheAction: on
/// every shard of each index, IndexService.clearCaches. Field data is
/// cleared when asked for, or when no cache is named (of the named fields
/// only, when fields are given); the request cache when asked for, or
/// when nothing is named. This node keeps no query cache, so clearing it
/// has nothing to do. The copies on the nodes that joined this one are
/// cleared there (indices:admin/cache/clear[n]).
pub fn clear_cache(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expr = req.param("index");
    reject_indices_options(req)?;
    let query = req.param_as_bool("query", false)?;
    let request = req.param_as_bool("request", false)?;
    let fielddata = req.param_as_bool("fielddata", false)?;
    let fields = req.param("fields").map(|v| split_string_by_comma(&v)).unwrap_or_default();
    req.finish_prepare()?;
    let targets = resolve_names(node, expr.as_deref())?;
    // TransportBroadcastByNodeAction: METADATA_WRITE blocks of the
    // concrete indices
    if node.indices.is_some() {
        let names: Vec<String> = targets
            .iter()
            .filter_map(|t| match t {
                Resolved::Managed(svc) => Some(svc.name().to_string()),
                Resolved::Static(_) => None,
            })
            .collect();
        Project::from_node(node)?.check_blocks(BlockLevel::MetadataWrite, &names)?;
    }
    let (mut total, mut successful) = (0u32, 0u32);
    let mut names = Vec::new();
    for t in targets {
        match t {
            Resolved::Managed(svc) => {
                names.push(svc.name().to_string());
                for shard in 0..svc.number_of_shards() {
                    clear_shard_caches(node, &svc, shard, query, fielddata, request, &fields)?;
                }
                total += svc.number_of_shards() * (1 + svc.number_of_replicas());
                successful += svc.number_of_shards();
            }
            // read-only copies cache no field data
            Resolved::Static(entry) => {
                total += entry.number_of_shards * (1 + entry.replicas);
                successful += entry.number_of_shards;
            }
        }
    }
    // the copies on the nodes that joined this one, cleared there
    let wire = ClearIndicesCacheRequest {
        broadcast: broadcast_request(expr.as_deref()),
        query_cache: query,
        field_data_cache: fielddata,
        fields,
        request_cache: request,
    };
    let (answered, failures) =
        crate::broadcast_by_node::send_empty(node, CLEAR_CACHE_ACTION_NAME, &names, &|out, version| wire.write(out, version))?;
    Ok(Response::json(200, broadcast_body(total, successful + answered, &failures)))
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
