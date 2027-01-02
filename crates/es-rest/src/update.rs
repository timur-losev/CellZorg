// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/document/RestUpdateAction.java
//   server/src/main/java/org/elasticsearch/action/update/UpdateRequest.java (PARSER, validate, setters, toString)
//   server/src/main/java/org/elasticsearch/action/update/TransportUpdateAction.java
//     (doExecute, AsyncSingleAction.doStart, resolveRequest, shards, shardOperation,
//     handleUpdateFailureWithRetry)
//   server/src/main/java/org/elasticsearch/action/update/UpdateHelper.java (prepare, prepareUpsert,
//     calculateRouting, prepareUpdateIndexRequest, extractGetResult)
//   server/src/main/java/org/elasticsearch/action/update/UpdateResponse.java, index/get/GetResult.java
//     (toXContentEmbedded)
//   server/src/main/java/org/elasticsearch/action/support/AutoCreateIndex.java (shouldAutoCreate)
//   server/src/main/java/org/elasticsearch/common/xcontent/XContentHelper.java (update, convertToMap)
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java, Engine.java
//     (get with if_seq_no / if_primary_term)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java (ExtractFromSource.updateShard,
//     IdAndRoutingOnly.updateShard: checkRoutingRequired)
//   server/src/main/java/org/elasticsearch/index/engine/UpdateNotSupportedException.java (UpdateHelper.prepare with sequence numbers disabled)
//
// The update API: POST /{index}/_update/{id}. A partial document merges
// into the stored source (XContentHelper.update), which is written back
// with the seq_no / primary term it was read at; a missing document is
// created from `upsert` or, with doc_as_upsert, from `doc`. A script runs
// over the document's ctx map (write_script.rs's update context): its op
// indexes the source it leaves, deletes the document or does nothing; a
// scripted upsert runs over the upsert document and creates it or not.
//
// The merge works on maps as Java holds them: the stored source parsed
// ordered (LinkedHashMap), the partial document unordered (HashMap, which
// iterates in hash order), numbers as Integer / Long / BigInteger or
// Double, compared with Java's typed equality (1 and 1.0 differ, so do
// 0.0 and -0.0, maps compare as sets). The merged map is written back as
// XContentBuilder writes it.

use std::sync::Arc;

use core_codec_lucene::java_hash::hash_map_order;
use es_codec::translog_ops::UNASSIGNED_SEQ_NO;
use es_data::json::{parse, parse_prefix, JVal, Node as JNode};
use es_index::engine::EngineError;
use es_index::blocks::{index_blocked_exception, BlockLevel};
use es_index::errors::EsException;
use es_index::index_templates::{index_not_found_named, patterns_string, ComposableIndexTemplate};
use es_index::indices::{CreateIndexRequest, IndexService};
use es_index::settings::parse_active_shard_count;

use crate::action::{Node, Resolved};
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::documents::{
    check_if_primary_term, check_if_seq_no, execute_writes, index_not_found_because, index_request_string, long_value,
    parse_refresh, parse_routing_or_slice, parse_version, request_timeout, shard_get, url_encode, ActiveShardWait, ItemOutcome, RefreshPolicy,
    VersionType, WriteItem, MATCH_ANY, UNASSIGNED_PRIMARY_TERM,
};
use crate::http::Response;
use crate::json::{java_double, string};
use crate::resolver::{resolve_write_index, resolve_write_index_routing, Project};
use crate::rest::RestRequest;
use crate::script::{parse_script, Script};
use crate::source_filter::{detected_as_json, FetchSourceContext};
use es_data::token_filter::write_node;

// ------------------------------------------------------------ the request

/// An UpdateRequest as the REST layer (or a bulk line) builds it.
#[derive(Clone, Debug)]
pub(crate) struct UpdateRequest {
    pub(crate) index: String,
    /// a bulk item with neither `_index` nor a default index
    pub(crate) index_missing: bool,
    pub(crate) id: String,
    /// the request's routing: as given, then as resolveRequest resolves it
    /// for an alias
    pub(crate) routing: Option<String>,
    /// UpdateRequest.isRoutingFromSlice: the routing is the `_slice`
    pub(crate) routing_from_slice: bool,
    /// the routing RestUpdateAction gives the doc request (as given; a
    /// bulk line gives it none)
    doc_routing: Option<String>,
    /// parsed, never run
    script: Option<Script>,
    scripted_upsert: bool,
    /// the upsert document as copyCurrentStructure wrote it
    upsert: Option<Vec<u8>>,
    upsert_version: i64,
    /// the partial document: as copyCurrentStructure wrote it, and as
    /// sourceAsMap reads it
    doc: Option<(Vec<u8>, JMap)>,
    doc_version: i64,
    doc_as_upsert: bool,
    detect_noop: bool,
    pub(crate) fetch: Option<FetchSourceContext>,
    pub(crate) retry_on_conflict: i32,
    pub(crate) if_seq_no: i64,
    pub(crate) if_primary_term: i64,
    pub(crate) require_alias: bool,
}

/// UpdateRequest.PARSER's fields
const FIELDS: [&str; 9] =
    ["script", "scripted_upsert", "upsert", "doc", "doc_as_upsert", "detect_noop", "_source", "if_seq_no", "if_primary_term"];

/// The ObjectParser.ValueType each field is declared with accepts the
/// token.
fn supports(field: &str, kind: Option<Kind>) -> bool {
    let Some(kind) = kind else { return false };
    match field {
        // OBJECT_OR_STRING
        "script" => matches!(kind, Kind::StartObject | Kind::String),
        // BOOLEAN
        "scripted_upsert" | "doc_as_upsert" | "detect_noop" => matches!(kind, Kind::Boolean | Kind::String),
        // OBJECT
        "upsert" | "doc" => kind == Kind::StartObject,
        // OBJECT_ARRAY_BOOLEAN_OR_STRING
        "_source" => matches!(kind, Kind::StartObject | Kind::StartArray | Kind::Boolean | Kind::String),
        // LONG
        "if_seq_no" | "if_primary_term" => matches!(kind, Kind::Number { .. } | Kind::String),
        _ => false,
    }
}

impl UpdateRequest {
    pub(crate) fn new(index: String, id: String) -> UpdateRequest {
        UpdateRequest {
            index,
            index_missing: false,
            id,
            routing: None,
            routing_from_slice: false,
            doc_routing: None,
            script: None,
            scripted_upsert: false,
            upsert: None,
            upsert_version: MATCH_ANY,
            doc: None,
            doc_version: MATCH_ANY,
            doc_as_upsert: false,
            detect_noop: true,
            fetch: None,
            retry_on_conflict: 0,
            if_seq_no: UNASSIGNED_SEQ_NO,
            if_primary_term: UNASSIGNED_PRIMARY_TERM,
            require_alias: false,
        }
    }

    /// An update request read off the wire (UpdateRequest(StreamInput)):
    /// the partial document and the upsert as their requests carry them
    /// (each source with its request's version, the doc's with its
    /// routing), parsed as the request body's fields are.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_wire(
        index: String,
        id: String,
        routing: Option<String>,
        script: Option<Script>,
        scripted_upsert: bool,
        upsert: Option<(&[u8], i64)>,
        doc: Option<(&[u8], i64, Option<String>)>,
        doc_as_upsert: bool,
        detect_noop: bool,
        fetch: Option<FetchSourceContext>,
        retry_on_conflict: i32,
        if_seq_no: i64,
        if_primary_term: i64,
        require_alias: bool,
    ) -> Result<UpdateRequest, EsException> {
        let mut r = UpdateRequest::new(index, id);
        r.routing = routing;
        r.script = script;
        r.scripted_upsert = scripted_upsert;
        if let Some((bytes, version)) = upsert {
            let (root, _) = parse_prefix(bytes).map_err(body_parse_error)?;
            r.upsert = Some(copy_structure(&root));
            r.upsert_version = version;
        }
        if let Some((bytes, version, routing)) = doc {
            let (root, _) = parse_prefix(bytes).map_err(body_parse_error)?;
            let Value::Map(map) = from_node(&root, true) else {
                return Err(EsException::illegal_argument("an update's partial document that is not an object"));
            };
            r.doc = Some((copy_structure(&root), map));
            r.doc_version = version;
            r.doc_routing = routing;
        }
        r.doc_as_upsert = doc_as_upsert;
        r.detect_noop = detect_noop;
        r.fetch = fetch;
        r.retry_on_conflict = retry_on_conflict;
        r.if_seq_no = if_seq_no;
        r.if_primary_term = if_primary_term;
        r.require_alias = require_alias;
        Ok(r)
    }

    /// The upsert document, if any.
    /// UpdateRequest.toString, as a shard request a refusal names prints
    /// it (None with a script: Script.toString prints options and params,
    /// which are not kept here). The doc and the upsert are index
    /// requests without an index or an id.
    pub(crate) fn to_java_string(&self, index: &str) -> Option<String> {
        if self.script.is_some() {
            return None;
        }
        let mut res = format!("update {{[{index}][{}], doc_as_upsert[{}]", self.id, self.doc_as_upsert);
        if let Some((doc, _)) = &self.doc {
            res.push_str(&format!(", doc[{}]", index_request_string("null", None, doc)));
        }
        if let Some(upsert) = &self.upsert {
            res.push_str(&format!(", upsert[{}]", index_request_string("null", None, upsert)));
        }
        res.push_str(&format!(", scripted_upsert[{}], detect_noop[{}]}}", self.scripted_upsert, self.detect_noop));
        Some(res)
    }

    pub(crate) fn has_upsert(&self) -> bool {
        self.upsert.is_some()
    }

    /// The index request ingest pipelines run on
    /// (TransportAbstractBulkAction.getIndexWriteRequest): the doc with
    /// doc_as_upsert, else the upsert document; its source, its version,
    /// and whether the bulk request's pipeline is its own
    /// (BulkRequestParser sets it on the upsert request only).
    pub(crate) fn ingest_target(&self) -> Option<(Vec<u8>, i64, bool)> {
        if self.doc_as_upsert {
            self.doc.as_ref().map(|(doc, _)| (doc.clone(), self.doc_version, false))
        } else {
            self.upsert.as_ref().map(|upsert| (upsert.clone(), self.upsert_version, true))
        }
    }

    /// The source the pipelines wrote back into that index request
    pub(crate) fn set_ingested(&mut self, source: Vec<u8>) -> Result<(), EsException> {
        if self.doc_as_upsert {
            let root = es_data::json::parse(&source).map_err(crate::admin::body_parse_error)?;
            let map = match from_node(&root, true) {
                Value::Map(m) => m,
                _ => return Err(EsException::illegal_argument("the ingested doc is not an object")),
            };
            self.doc = Some((source, map));
        } else {
            self.upsert = Some(source);
        }
        Ok(())
    }

    /// UpdateRequest.fromXContent over a request body or a bulk line: the
    /// parser stops at the end of the root object.
    pub(crate) fn from_body(&mut self, body: &[u8]) -> Result<(), EsException> {
        if es_data::json::skip_insignificant(body, 0).map_err(body_parse_error)? == body.len() {
            // ObjectParser.parse finds no token (Jackson's token location
            // before the first token)
            return Err(xcp((1, 0), "[UpdateRequest] Expected START_OBJECT but was: null"));
        }
        let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
        self.parse_body(&root)
    }

    /// UpdateRequest.fromXContent: PARSER.parse over the body.
    fn parse_body(&mut self, root: &JNode) -> Result<(), EsException> {
        const P: &str = "UpdateRequest";
        let mut c = Cursor::new(root);
        expect_start_object(&mut c, P)?;
        while let Some((name, name_loc)) = c.next_field_name() {
            let kind = c.next().map(|t| t.kind);
            let Some(field) = FIELDS.iter().copied().find(|f| *f == name) else {
                return Err(xcp(name_loc, unknown_field(P, &name, &FIELDS)));
            };
            if !supports(field, kind) {
                return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
            }
            let node = c.current().expect("on the value").node;
            // a failing field parser fails where the parser stands
            let mut fail_at: Option<(usize, usize)> = None;
            let parsed = (|| -> Result<(), EsException> {
                match field {
                    "script" => self.script = Some(parse_script(&mut c)?),
                    "scripted_upsert" => self.scripted_upsert = c.boolean_value()?,
                    "upsert" => {
                        self.upsert = Some(copy_structure(node));
                        c.skip_children();
                    }
                    "doc" => {
                        let map = match from_node(node, true) {
                            Value::Map(m) => m,
                            _ => unreachable!("an object"),
                        };
                        self.doc = Some((copy_structure(node), map));
                        c.skip_children();
                    }
                    "doc_as_upsert" => self.doc_as_upsert = c.boolean_value()?,
                    "detect_noop" => self.detect_noop = c.boolean_value()?,
                    "_source" => {
                        let ctx = FetchSourceContext::from_xcontent_located(node).map_err(|(e, at)| {
                            fail_at = Some(at);
                            e
                        })?;
                        self.fetch = Some(ctx);
                        c.skip_children();
                    }
                    "if_seq_no" => self.if_seq_no = check_if_seq_no(long_value(&node.val)?)?,
                    "if_primary_term" => self.if_primary_term = check_if_primary_term(long_value(&node.val)?)?,
                    _ => unreachable!("declared fields only"),
                }
                Ok(())
            })();
            if let Err(e) = parsed {
                return Err(xcp(fail_at.unwrap_or_else(|| c.loc()), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
            }
        }
        Ok(())
    }

    /// UpdateRequest.validate
    pub(crate) fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.index_missing {
            errors.push("index is missing".to_string());
        }
        if self.upsert.is_some() && self.upsert_version != MATCH_ANY {
            errors.push("can't provide version in upsert request".to_string());
        }
        if self.id.is_empty() {
            errors.push("id is missing".to_string());
        }
        // DocWriteRequest.validateSeqNoBasedCASParams (an update has no
        // version of its own)
        if self.if_primary_term == UNASSIGNED_PRIMARY_TERM && self.if_seq_no != UNASSIGNED_SEQ_NO {
            errors.push("ifSeqNo is set, but primary term is [0]".to_string());
        }
        if self.if_primary_term != UNASSIGNED_PRIMARY_TERM && self.if_seq_no == UNASSIGNED_SEQ_NO {
            errors.push(format!("ifSeqNo is unassigned, but primary term is [{}]", self.if_primary_term));
        }
        // DocWriteRequest.validateDocIdLength
        if self.id.len() > MAX_DOCUMENT_ID_LENGTH_IN_BYTES {
            errors.push(format!(
                "id [{}] is too long, must be no longer than {MAX_DOCUMENT_ID_LENGTH_IN_BYTES} bytes but was: {}",
                self.id,
                self.id.len()
            ));
        }
        if self.if_seq_no != UNASSIGNED_SEQ_NO {
            if self.retry_on_conflict > 0 {
                errors.push("compare and write operations can not be retried".to_string());
            }
            if self.doc_as_upsert {
                errors.push("compare and write operations can not be used with upsert".to_string());
            }
            if self.upsert.is_some() {
                errors.push("upsert requests don't support `if_seq_no` and `if_primary_term`".to_string());
            }
        }
        if self.script.is_none() && self.doc.is_none() {
            errors.push("script or doc is missing".to_string());
        }
        if self.script.is_some() && self.doc.is_some() {
            errors.push("can't provide both script and doc".to_string());
        }
        if self.doc.is_none() && self.doc_as_upsert {
            errors.push("doc must be specified if doc_as_upsert is enabled".to_string());
        }
        errors
    }
}

/// DocWriteRequest.MAX_DOCUMENT_ID_LENGTH_IN_BYTES
const MAX_DOCUMENT_ID_LENGTH_IN_BYTES: usize = 512;

/// XContentBuilder.copyCurrentStructure over a JSON parser (Jackson's
/// copyCurrentStructure): the object re-written compactly, integers as
/// the int / long / BigInteger they hold, other numbers as doubles,
/// comments dropped.
fn copy_structure(n: &JNode) -> Vec<u8> {
    let mut out = String::new();
    write_node(n, &mut out);
    out.into_bytes()
}

// ------------------------------------------------------------ REST layer

/// RestUpdateAction.prepareRequest, then the transport action.
pub fn update_document(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut r = UpdateRequest::new(req.param("index").unwrap_or_default(), req.param("id").unwrap_or_default());
    // UpdateRequest.routing and the doc's IndexRequest.routing: an empty
    // routing is none
    let (routing, routing_from_slice) = parse_routing_or_slice(req)?;
    r.routing = routing.filter(|r| !r.is_empty());
    r.routing_from_slice = routing_from_slice;
    r.doc_routing = r.routing.clone();
    let (timeout_ms, timeout) = request_timeout(req)?;
    let refresh = parse_refresh(req.param("refresh"))?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    r.doc_as_upsert = req.param_as_bool("doc_as_upsert", r.doc_as_upsert)?;
    if let Some(ctx) = FetchSourceContext::parse_from_rest_request(req)? {
        r.fetch = Some(ctx);
    }
    if let Some(n) = req.param_as_int("retry_on_conflict")? {
        r.retry_on_conflict = n;
    }
    if req.has_param("version") || req.has_param("version_type") {
        return Err(EsException::validation(&[
            "internal versioning can not be used for optimistic concurrency control. Please use `if_seq_no` and `if_primary_term` instead"
                .to_string(),
        ]));
    }
    r.if_seq_no = check_if_seq_no(req.param_as_long("if_seq_no", r.if_seq_no)?)?;
    r.if_primary_term = check_if_primary_term(req.param_as_long("if_primary_term", r.if_primary_term)?)?;
    r.require_alias = req.param_as_bool("require_alias", false)?;
    // RestUtils.getIncludeSourceOnError: false only redacts the source in
    // the `at [Source: ...]` suffix of Jackson's parse errors, which this
    // node does not write (DIVERGENCES D-0001)
    req.param_as_bool("include_source_on_error", true)?;
    // applyContentParser: only with a body (a `source` parameter is not
    // read, so it is unrecognized)
    if req.has_content() {
        r.from_body(req.content())?;
        if r.upsert.is_some() {
            r.upsert_version = parse_version(req)?;
        }
        if r.doc.is_some() {
            r.doc_version = parse_version(req)?;
        }
    }
    req.finish_prepare()?;

    // TransportAction.execute: request validation
    let errors = r.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    execute(node, r, refresh, &ActiveShardWait { count: wait_for, timeout_ms, timeout })
}

// ------------------------------------------------------- transport action

/// TransportUpdateAction.doExecute + AsyncSingleAction + shardOperation
/// with its retries.
fn execute(node: &Node, mut r: UpdateRequest, refresh: RefreshPolicy, wait: &ActiveShardWait) -> Result<Response, EsException> {
    if r.require_alias && !Project::from_node(node).is_ok_and(|p| p.has_alias(&r.index)) {
        return Err(index_not_found_because(&r.index, &format!("[require_alias] request flag is [true] and [{}] is not an alias", r.index)));
    }
    auto_create(node, &r.index)?;
    let (svc, routing) = resolve_target(node, &r.index, r.routing.clone())?;
    // TransportUpdateAction.requireSliceRoutingWhenEnabled
    crate::documents::require_slice_routing(&svc, r.routing_from_slice, r.routing.as_deref(), "update request", &r.index)?;
    // resolveRequest sets the routing on the request (which the Location
    // header reads back)
    r.routing = routing;
    // ClusterBlocks.indexBlockedException(WRITE): the index's write
    // blocks (a closed index carries INDEX_CLOSED_BLOCK)
    if let Some(e) = index_blocked_exception(BlockLevel::Write, svc.name(), &svc.blocks()) {
        return Err(e);
    }
    // shards(): IndexRouting.updateShard (a time_series index takes none;
    // a required _routing must be given)
    svc.check_update_routing()?;
    svc.check_routing_required(&r.id, r.routing.as_deref())?;
    let done = update_on_shard(node, &r, &svc, refresh, wait)?;
    Ok(render(&r, svc.name(), done))
}

/// TransportUpdateAction.shardOperation, retried on a version conflict of
/// its write as often as the request allows
pub(crate) fn update_on_shard(
    node: &Node,
    r: &UpdateRequest,
    svc: &Arc<IndexService>,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
) -> Result<UpdateDone, EsException> {
    let mut retry_count = 0;
    loop {
        match shard_update(node, r, svc, refresh, wait) {
            Err(Failure::Write(e)) if e.error_type == "version_conflict_engine_exception" && retry_count < r.retry_on_conflict => {
                retry_count += 1;
            }
            Err(Failure::Get(e) | Failure::Write(e)) => return Err(e),
            Ok(done) => return Ok(done),
        }
    }
}

/// AutoCreateIndex.shouldAutoCreate, then a create index request (cause
/// "auto(update api)"); an index created meanwhile is fine.
fn auto_create(node: &Node, index: &str) -> Result<(), EsException> {
    // hasIndexAbstraction resolves the name's date math; the create index
    // request creates the index it resolves to
    let resolved = crate::resolver::resolve_date_math(index)?;
    if node.resolve(&resolved).is_some() {
        return Ok(());
    }
    if Project::from_node(node).is_ok_and(|p| p.has_abstraction(&resolved)) {
        return Ok(());
    }
    // without --data the missing target is refused when it is resolved
    let Some(indices) = node.indices.as_ref() else {
        return Ok(());
    };
    // the dot-prefix validation module's filter on AutoCreateAction
    crate::dot_prefix::validate_index(None, index);
    let check = |template: Option<(&str, &ComposableIndexTemplate)>| -> Result<(), EsException> {
        // templates can override action.auto_create_index
        match template.and_then(|(_, t)| t.allow_auto_create.map(|a| (a, t))) {
            Some((true, _)) => Ok(()),
            Some((false, t)) => {
                Err(index_not_found_named(&format!("composable template {} forbids index auto creation", patterns_string(t))))
            }
            None => node.auto_create_index().check(index),
        }
    };
    let request = CreateIndexRequest { name: resolved.clone(), ..Default::default() };
    let created = if resolved == index {
        indices.auto_create_index(&request, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math, &check)
    } else {
        // shouldAutoCreate matches the templates against the name as
        // requested; the create index request then resolves it
        indices.check_auto_create(index, &check).and_then(|()| {
            indices.create_index(&request, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)
        })
    };
    match created {
        Ok(_) => Ok(()),
        Err(e) if e.error_type == "resource_already_exists_exception" => Ok(()),
        Err(e) => Err(e),
    }
}

/// AsyncSingleAction.doStart: the concrete write index
/// (IndexNameExpressionResolver.concreteWriteIndex, data streams excluded),
/// then resolveRequest's resolveWriteIndexRouting.
fn resolve_target(node: &Node, index: &str, routing: Option<String>) -> Result<(Arc<IndexService>, Option<String>), EsException> {
    let read_only =
        |name: &str| EsException::not_supported(format!("updating a document of index [{name}], which this node serves read-only, is not supported yet"));
    // concreteWriteIndex resolves the name's date math; resolveRequest
    // the routing of the name as requested
    let requested = index;
    let resolved = crate::resolver::resolve_date_math(index)?;
    let index = resolved.as_str();
    match node.resolve(index) {
        Some(Resolved::Managed(svc)) => return Ok((svc, routing)),
        Some(Resolved::Static(_)) => return Err(read_only(index)),
        None => {}
    }
    if let Some(p) = Project::from_node(node).ok().filter(|p| p.has_abstraction(index)) {
        let write_index = resolve_write_index(&p, index, false).map_err(|e| {
            if e.metadata.iter().any(|(k, _)| k == "excluded_ds") {
                EsException::illegal_argument("only write ops with an op_type of create are allowed in data streams")
            } else {
                e
            }
        })?;
        let routing = resolve_write_index_routing(&p, routing, requested)?;
        return match node.resolve(&write_index) {
            Some(Resolved::Managed(svc)) => Ok((svc, routing)),
            Some(Resolved::Static(_)) => Err(read_only(&write_index)),
            None => Err(EsException::index_not_found(&write_index)),
        };
    }
    if node.indices.is_none() {
        return Err(EsException::not_supported(format!(
            "index [{index}] does not exist, and auto-creating it needs a node started with --data"
        )));
    }
    Err(EsException::index_not_found(index))
}

/// Where a shard operation failed: reading the document, or writing it
/// (only a write's version conflict is retried).
enum Failure {
    Get(EsException),
    Write(EsException),
}

/// UpdateHelper.prepare's outcome.
pub(crate) enum Prepared {
    /// NOOP: the document as read (an unassigned sequence number for a
    /// scripted upsert that did nothing), and the get result
    Noop { version: i64, seq_no: i64, primary_term: i64, get: Option<String> },
    /// CREATED (an upsert) or UPDATED (a merge or a script): the index
    /// request to run
    Index(WriteItem),
    /// DELETED (a script's `delete` op): the delete request to run, and
    /// the source the script left (the get result reads it)
    Delete { item: WriteItem, source: Vec<u8> },
}

/// UpdateHelper.executeScript: a failure of the script (its compile
/// included) is wrapped as the update's; one of its context (the ctx map
/// built) is not, nor is what this node refuses.
fn script_failure(e: crate::write_script::Ran) -> EsException {
    match e {
        crate::write_script::Ran::Before(e) | crate::write_script::Ran::Write(e) => e,
        crate::write_script::Ran::Script(e) if e.error_type == "feature_not_supported" => e,
        crate::write_script::Ran::Script(e) => {
            let mut out = EsException::illegal_argument("failed to execute script");
            out.caused_by = Some(Box::new(e));
            out
        }
    }
}

/// scriptService.compile(script, UpdateScript.CONTEXT)
fn compile_update_script(flavor: crate::write_script::Flavor, script: &crate::script::Script) -> Result<crate::write_script::Applier, EsException> {
    crate::write_script::Applier::compile(flavor, script).map_err(|e| script_failure(crate::write_script::Ran::Script(e)))
}

/// UpdateHelper.prepare over the document as ShardGetService.getForUpdate
/// reads it (realtime, the request's seq_no and primary term checked
/// against a found document): prepareUpsert for a missing document, else
/// prepareUpdateIndexRequest. `r.routing` is the routing as resolved.
pub(crate) fn prepare(r: &UpdateRequest, svc: &IndexService) -> Result<Prepared, EsException> {
    // UpdateHelper.prepare: the requests it builds take their routing from
    // the slice when the update's does, or in a slice-enabled index
    let routing_from_slice = r.routing_from_slice || (svc.mapping().slice_enabled && r.routing.is_some());
    Ok(match prepare_requests(r, svc)? {
        Prepared::Index(mut item) => {
            item.routing_from_slice = routing_from_slice;
            Prepared::Index(item)
        }
        Prepared::Delete { mut item, source } => {
            item.routing_from_slice = routing_from_slice;
            Prepared::Delete { item, source }
        }
        noop => noop,
    })
}

fn prepare_requests(r: &UpdateRequest, svc: &IndexService) -> Result<Prepared, EsException> {
    let shard = svc.shard_for(&r.id, r.routing.as_deref())?;
    let shard_error = |e: EsException| e.with_shard(svc.name(), svc.uuid(), shard);
    // UpdateNotSupportedException, before the document is read
    if svc.mapping().seq_no_disabled {
        return Err(EsException::new(
            "update_not_supported_exception",
            "Updates are not supported on indices with sequence numbers disabled",
            400,
        )
        .with_shard(svc.name(), svc.uuid(), shard));
    }
    let found = shard_get(svc, &r.id, r.routing.as_deref(), true, false, MATCH_ANY, VersionType::Internal, false)?;
    if let Some(g) = &found {
        if r.if_seq_no != UNASSIGNED_SEQ_NO && (r.if_seq_no != g.seq_no || r.if_primary_term != g.primary_term) {
            let reason = format!(
                "[{}]: version conflict, required seqNo [{}], primary term [{}]. current document has seqNo [{}] and primary term [{}]",
                r.id, r.if_seq_no, r.if_primary_term, g.seq_no, g.primary_term
            );
            return Err(EsException::from_engine(EngineError::VersionConflict { reason }, svc.name(), svc.uuid(), shard));
        }
    }
    let Some(mut g) = found else {
        // prepareUpsert
        if r.upsert.is_none() && !r.doc_as_upsert {
            return Err(shard_error(EsException::new("document_missing_exception", format!("[{}]: document missing", r.id), 404)));
        }
        if let Some(script) = r.script.as_ref().filter(|_| r.scripted_upsert) {
            // executeScriptedUpsert over the upsert document
            let upsert = r.upsert.as_ref().ok_or_else(|| shard_error(EsException::new("document_missing_exception", format!("[{}]: document missing", r.id), 404)))?;
            let applier = compile_update_script(crate::write_script::Flavor::Upsert, script)?;
            let (create, source) = applier.upsert(svc.name(), &r.id, upsert).map_err(script_failure)?;
            if !create {
                // NONE: the missing document's get result, unread
                return Ok(Prepared::Noop { version: -1, seq_no: UNASSIGNED_SEQ_NO, primary_term: 0, get: Some(r#"{"found":false}"#.to_string()) });
            }
            // a new index request of the script's source: the upsert's
            // version and version type are not carried over
            let mut item = WriteItem::new(r.index.clone());
            item.id = Some(r.id.clone());
            item.routing = r.routing.clone();
            item.create = true;
            item.source = source;
            return Ok(Prepared::Index(item));
        }
        let (source, version) = match (&r.doc, &r.upsert) {
            (Some((doc, _)), _) if r.doc_as_upsert => (doc.clone(), r.doc_version),
            (_, Some(upsert)) => (upsert.clone(), r.upsert_version),
            _ => unreachable!("checked above"),
        };
        let mut item = WriteItem::new(r.index.clone());
        item.id = Some(r.id.clone());
        item.routing = r.routing.clone();
        item.create = true;
        item.version = version;
        item.source = source;
        return Ok(Prepared::Index(item));
    };
    // calculateRouting: a slice-enabled index's _slice stands for _routing
    if g.routing.is_none() {
        g.routing = g.slice.clone();
    }
    if g.source.is_empty() || !svc.mapping().source_enabled() {
        return Err(shard_error(EsException::new("document_source_missing_exception", format!("[{}]: document source missing", r.id), 400)));
    }
    // getForUpdate reads with FETCH_ALL_SOURCE: the vectors put back
    g.source = crate::synthetic_vectors::source_for_update(&svc.mapping(), &g.source, &g.vectors)?;
    let (Some((_, changes)), None) = (&r.doc, &r.script) else {
        let script = r.script.as_ref().expect("validated: a script or a doc");
        return prepare_update_script(r, svc, &g, script);
    };
    // prepareUpdateIndexRequest
    if !detected_as_json(&g.source) {
        return Err(EsException::not_supported(
            "updating a document whose _source does not start with an object (a leading comment) is not supported yet",
        ));
    }
    let stored = parse(&g.source).map_err(body_parse_error)?;
    let Value::Map(mut merged) = from_node(&stored, false) else {
        return Err(EsException::not_supported("updating a document whose _source is not a JSON object is not supported yet"));
    };
    let noop = !update(&mut merged, changes, r.detect_noop);
    let mut merged_bytes = String::new();
    write_map(&merged, &mut merged_bytes);
    let merged_bytes = merged_bytes.into_bytes();
    if r.detect_noop && noop {
        let get = get_result(r, g.seq_no, g.primary_term, &g.source, &merged_bytes)?;
        return Ok(Prepared::Noop { version: g.version, seq_no: g.seq_no, primary_term: g.primary_term, get });
    }
    // calculateRouting: the doc request's routing, else the stored one,
    // else the request's as resolved
    let mut item = WriteItem::new(r.index.clone());
    item.id = Some(r.id.clone());
    item.routing = r.doc_routing.clone().or(g.routing.clone()).or(r.routing.clone());
    item.if_seq_no = g.seq_no;
    item.if_primary_term = g.primary_term;
    item.source = merged_bytes;
    Ok(Prepared::Index(item))
}

/// UpdateHelper.prepareUpdateScriptRequest: the script run over the
/// document as read; its op indexes the source it leaves, deletes the
/// document, or does nothing (any other op).
fn prepare_update_script(r: &UpdateRequest, svc: &IndexService, g: &es_index::engine::GetResult, script: &crate::script::Script) -> Result<Prepared, EsException> {
    use crate::write_script::UpdateOp;
    if !detected_as_json(&g.source) {
        return Err(EsException::not_supported("running an update script on a _source that is not JSON is not supported yet"));
    }
    // calculateRouting: the stored routing, else the request's as resolved
    let routing = g.routing.clone().or(r.routing.clone());
    let applier = compile_update_script(crate::write_script::Flavor::Update, script)?;
    let doc = crate::write_script::UpdateDoc { index: svc.name(), id: &r.id, version: g.version, routing: routing.as_deref() };
    let (op, source) = applier.update(&doc, &g.source).map_err(script_failure)?;
    let mut item = WriteItem::new(r.index.clone());
    item.id = Some(r.id.clone());
    item.routing = routing;
    item.if_seq_no = g.seq_no;
    item.if_primary_term = g.primary_term;
    Ok(match op {
        UpdateOp::Index => {
            item.source = source;
            Prepared::Index(item)
        }
        UpdateOp::Delete => {
            item.delete = true;
            Prepared::Delete { item, source }
        }
        UpdateOp::Noop => {
            // the get result: the source as read, or the script's filtered
            let get = get_result(r, g.seq_no, g.primary_term, &g.source, &source)?;
            Prepared::Noop { version: g.version, seq_no: g.seq_no, primary_term: g.primary_term, get }
        }
    })
}

impl UpdateRequest {
    /// The partial document's length (UpdateRequest.doc's source), which
    /// a shard bulk request's size counts.
    /// UpdateRequest.ramBytesUsed: its shallow size, its id, and the index
    /// requests of its partial document and upsert (neither has an id)
    pub(crate) fn ram_bytes_used(&self) -> i64 {
        use crate::write_pressure::{size_of_string, INDEX_REQUEST_SHALLOW_SIZE, UPDATE_REQUEST_SHALLOW_SIZE};
        let doc = self.doc.as_ref().map_or(0, |(bytes, _)| INDEX_REQUEST_SHALLOW_SIZE + bytes.len() as i64);
        let upsert = self.upsert.as_ref().map_or(0, |bytes| INDEX_REQUEST_SHALLOW_SIZE + bytes.len() as i64);
        UPDATE_REQUEST_SHALLOW_SIZE + size_of_string(Some(&self.id)) + doc + upsert
    }

    /// A scripted upsert: the script creates the missing document
    /// (UpdateHelper.prepareUpsert's new index request of its source)
    pub(crate) fn is_scripted_upsert(&self) -> bool {
        self.scripted_upsert && self.script.is_some()
    }

    pub(crate) fn doc_size_in_bytes(&self) -> usize {
        self.doc.as_ref().map_or(0, |(bytes, _)| bytes.len())
    }
}

/// TransportUpdateAction.shardOperation: UpdateHelper.prepare, then the
/// single-item bulk.
/// What an update did: nothing (a noop, with the version, sequence
/// number and primary term of the document as it is), or a write (its
/// outcome); each with the get result the request fetches.
pub(crate) enum UpdateDone {
    Noop { version: i64, seq_no: i64, primary_term: i64, get: Option<String> },
    Written { outcome: ItemOutcome, get: Option<String> },
}

fn shard_update(
    node: &Node,
    r: &UpdateRequest,
    svc: &Arc<IndexService>,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
) -> Result<UpdateDone, Failure> {
    match prepare(r, svc).map_err(Failure::Get)? {
        Prepared::Noop { version, seq_no, primary_term, get } => {
            let shard = svc.id_shard(&r.id, r.routing.as_deref()).map_err(Failure::Get)?;
            svc.shard_metrics(shard).map_err(Failure::Get)?.noop_update();
            Ok(UpdateDone::Noop { version, seq_no, primary_term, get })
        }
        Prepared::Index(item) => {
            // the get result reads the source written back as an ordered map
            let source = item.source.clone();
            let outcome = write(node, item, refresh, wait)?;
            let get = written_get(r, &outcome, Some(&source), &source)?;
            Ok(UpdateDone::Written { outcome, get })
        }
        Prepared::Delete { item, source } => {
            // the get result of a delete has no source bytes, only the map
            let outcome = write(node, item, refresh, wait)?;
            let get = written_get(r, &outcome, None, &source)?;
            Ok(UpdateDone::Written { outcome, get })
        }
    }
}

/// The get result over the source a write wrote
fn written_get(r: &UpdateRequest, outcome: &ItemOutcome, raw: Option<&[u8]>, as_map: &[u8]) -> Result<Option<String>, Failure> {
    let Ok((w, _)) = &outcome.result else { unreachable!("checked by write") };
    get_result_of(r, w.seq_no, w.primary_term, raw, as_map).map_err(Failure::Get)
}

/// The UpdateResponse's body: a noop's has an empty ShardInfo (and the
/// unassigned sequence number of a document that was not there); a
/// write's has DocWriteResponse's fields, 201 with a Location header for
/// a created document.
fn render(r: &UpdateRequest, index: &str, done: UpdateDone) -> Response {
    match done {
        UpdateDone::Noop { version, seq_no, primary_term, get } => {
            let mut body = format!(
                r#"{{"_index":{},"_id":{},"_version":{version},"result":"noop","_shards":{{"total":0,"successful":0,"failed":0}},"_seq_no":{seq_no},"_primary_term":{primary_term}"#,
                string(index),
                string(&r.id),
            );
            if let Some(get) = get {
                body.push_str(&format!(r#","get":{get}"#));
            }
            body.push('}');
            Response::json(200, body)
        }
        UpdateDone::Written { outcome, get } => respond(r, outcome, get),
    }
}

/// toSingleItemBulkRequest: the write as a one-item bulk (BulkRequest
/// validation first).
fn write(node: &Node, item: WriteItem, refresh: RefreshPolicy, wait: &ActiveShardWait) -> Result<ItemOutcome, Failure> {
    let errors = item.validate();
    if !errors.is_empty() {
        return Err(Failure::Write(EsException::validation(&errors)));
    }
    let mut outcomes = execute_writes(node, vec![item], refresh, wait, crate::write_pressure::CoordinatingCharge::Request).map_err(Failure::Write)?;
    let outcome = outcomes.pop().expect("one item");
    if let Err(e) = &outcome.result {
        return Err(Failure::Write(e.clone()));
    }
    Ok(outcome)
}

/// The UpdateResponse of a write: DocWriteResponse's fields and the get
/// result over the source written; 201 with a Location header for a
/// created document.
fn respond(r: &UpdateRequest, outcome: ItemOutcome, get: Option<String>) -> Response {
    let Ok((w, total)) = &outcome.result else { unreachable!("checked by write") };
    let mut body = format!("{{{}", outcome.response_fields(w, total));
    if let Some(get) = get {
        body.push_str(&format!(r#","get":{get}"#));
    }
    body.push('}');
    let status = w.result.status();
    let mut resp = Response::json(status, body);
    if status == 201 {
        // DocWriteResponse.getLocation with the request's routing
        let mut location = format!("/{}/_doc/{}", url_encode(&outcome.index), url_encode(outcome.id.as_deref().unwrap_or("")));
        if let Some(routing) = &r.routing {
            location.push_str(&format!("?routing={}", url_encode(routing)));
        }
        resp.headers.push(("Location".into(), location));
    }
    resp
}

/// UpdateHelper.extractGetResult + GetResult.toXContentEmbedded: none
/// unless the source is fetched; unfiltered, the source as bytes
/// (`raw`); filtered, the map (`as_map`, written in its iteration order)
/// through SourceFilter.filterMap.
pub(crate) fn get_result(r: &UpdateRequest, seq_no: i64, primary_term: i64, raw: &[u8], as_map: &[u8]) -> Result<Option<String>, EsException> {
    get_result_of(r, seq_no, primary_term, Some(raw), as_map)
}

/// get_result where the source bytes may be missing (a delete's): then
/// unfiltered, the get result has no `_source`.
/// The source of a get result as get_result_of writes it (its other
/// fields are numbers and a boolean, so the first `_source` key is it)
pub(crate) fn get_result_source(get: &str) -> Option<&str> {
    const KEY: &str = r#","_source":"#;
    get.find(KEY).map(|i| &get[i + KEY.len()..get.len() - 1])
}

pub(crate) fn get_result_of(r: &UpdateRequest, seq_no: i64, primary_term: i64, raw: Option<&[u8]>, as_map: &[u8]) -> Result<Option<String>, EsException> {
    let Some(fetch) = r.fetch.as_ref().filter(|f| f.fetch) else {
        return Ok(None);
    };
    let source = if fetch.has_filter() { Some(fetch.filter().filter_map_bytes(as_map)?) } else { raw.map(<[u8]>::to_vec) };
    let source = source.map(|s| format!(r#","_source":{}"#, String::from_utf8_lossy(&s))).unwrap_or_default();
    Ok(Some(format!(r#"{{"_seq_no":{seq_no},"_primary_term":{primary_term},"found":true{source}}}"#)))
}

// ------------------------------------------------------------- Java maps

/// A value of a map XContentHelper.convertToMap returns.
#[derive(Clone, Debug)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    /// an Integer, Long or BigInteger as its decimal text (which of them
    /// follows from the value, so equal values are of one class)
    Integer(String),
    Double(f64),
    Str(String),
    List(Vec<Value>),
    Map(JMap),
    /// a value already written as JSON (the list of Float or Byte values
    /// a vector is put back into a source as)
    Raw(String),
}

/// A java.util.Map: a HashMap (an unordered parse, iterating in hash
/// order) or a LinkedHashMap (an ordered parse, in insertion order).
#[derive(Clone, Debug)]
pub(crate) struct JMap {
    /// in insertion order
    pub(crate) entries: Vec<(String, Value)>,
    pub(crate) hashed: bool,
}

impl JMap {
    fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// the entry positions in iteration order
    pub(crate) fn iteration_order(&self) -> Vec<usize> {
        if self.hashed {
            let keys: Vec<&str> = self.entries.iter().map(|(k, _)| k.as_str()).collect();
            hash_map_order(&keys)
        } else {
            (0..self.entries.len()).collect()
        }
    }
}

/// Objects.equals
impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Integer(a), Value::Integer(b)) => a == b,
            // Double.equals: doubleToLongBits, so -0.0 != 0.0 and NaN == NaN
            (Value::Double(a), Value::Double(b)) => a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()),
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Raw(a), Value::Raw(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            // AbstractMap.equals: the same mappings, in any order
            (Value::Map(a), Value::Map(b)) => {
                a.entries.len() == b.entries.len() && a.entries.iter().all(|(k, v)| b.get(k).is_some_and(|w| v == w))
            }
            _ => false,
        }
    }
}

/// The value XContentParser.map() / mapOrdered() reads for a node
/// (numberValue: Integer, Long or BigInteger for an integer, Double for
/// any other number).
pub(crate) fn from_node(n: &JNode, hashed: bool) -> Value {
    match &n.val {
        JVal::Null => Value::Null,
        JVal::Bool(b) => Value::Bool(*b),
        JVal::Str(s) => Value::Str(s.clone()),
        JVal::Num { raw, is_int: true } => {
            let digits = raw.strip_prefix('-').unwrap_or(raw);
            Value::Integer(if digits.bytes().all(|b| b == b'0') { "0".to_string() } else { raw.clone() })
        }
        JVal::Num { raw, is_int: false } => Value::Double(raw.parse().unwrap_or(0.0)),
        JVal::Arr(items) => Value::List(items.iter().map(|i| from_node(i, hashed)).collect()),
        JVal::Obj(fields) => {
            Value::Map(JMap { entries: fields.iter().map(|(k, v)| (k.clone(), from_node(v, hashed))).collect(), hashed })
        }
    }
}

/// XContentHelper.update: merges `changes` into `source`, maps into maps
/// recursively, anything else replacing what it meets; whether that
/// changed the source (compared only while `check_updates_are_unequal`;
/// once a change is seen, later values are not compared).
fn update(source: &mut JMap, changes: &JMap, check_updates_are_unequal: bool) -> bool {
    let mut modified = false;
    for i in changes.iteration_order() {
        let (key, value) = &changes.entries[i];
        let Some(pos) = source.entries.iter().position(|(k, _)| k == key) else {
            // safe to copy, the change does not exist in the source
            source.entries.push((key.clone(), value.clone()));
            modified = true;
            continue;
        };
        let old = &mut source.entries[pos].1;
        if let (Value::Map(old_map), Value::Map(new_map)) = (&mut *old, value) {
            modified |= update(old_map, new_map, check_updates_are_unequal && !modified);
            continue;
        }
        let previous = std::mem::replace(old, value.clone());
        if modified {
            continue;
        }
        if !check_updates_are_unequal {
            modified = true;
            continue;
        }
        modified = previous != *value;
    }
    modified
}

/// XContentBuilder.map
pub(crate) fn write_map(m: &JMap, out: &mut String) {
    out.push('{');
    for (n, i) in m.iteration_order().into_iter().enumerate() {
        if n > 0 {
            out.push(',');
        }
        let (k, v) = &m.entries[i];
        out.push_str(&string(k));
        out.push(':');
        write_value(v, out);
    }
    out.push('}');
}

/// XContentBuilder.value: a Double as Double.toString, a non-finite one
/// as a quoted string (Jackson's default for them).
pub(crate) fn write_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Integer(s) => out.push_str(s),
        Value::Double(d) if d.is_nan() => out.push_str("\"NaN\""),
        Value::Double(d) if d.is_infinite() => out.push_str(if *d > 0.0 { "\"Infinity\"" } else { "\"-Infinity\"" }),
        Value::Double(d) => out.push_str(&java_double(*d)),
        Value::Str(s) => out.push_str(&string(s)),
        Value::Raw(json) => out.push_str(json),
        Value::List(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Map(m) => write_map(m, out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(json: &str, hashed: bool) -> JMap {
        match from_node(&parse(json.as_bytes()).unwrap(), hashed) {
            Value::Map(m) => m,
            _ => panic!("an object"),
        }
    }

    fn merged(source: &str, changes: &str, check: bool) -> (String, bool) {
        let mut s = map(source, false);
        let modified = update(&mut s, &map(changes, true), check);
        let mut out = String::new();
        write_map(&s, &mut out);
        (out, modified)
    }

    #[test]
    fn merges_maps_and_appends_new_keys_in_hash_order() {
        let (out, modified) = merged(r#"{"a":1,"b":{"c":2}}"#, r#"{"b":{"d":3,"c":2},"zz":1,"aa":2,"a":1}"#, true);
        assert!(modified);
        // HashMap order of b / zz / aa / a: "zz" (3904) and "aa" (3104)
        // share bucket 0 in insertion order, "a" (97) and "b" (98) follow
        assert_eq!(out, r#"{"a":1,"b":{"c":2,"d":3},"zz":1,"aa":2}"#);
    }

    #[test]
    fn detects_noops_with_java_equality() {
        assert!(!merged(r#"{"a":1,"b":{"c":2}}"#, r#"{"a":1,"b":{"c":2}}"#, true).1);
        // Integer 1 and Double 1.0 differ, as do 0.0 and -0.0
        assert!(merged(r#"{"a":1}"#, r#"{"a":1.0}"#, true).1);
        assert!(merged(r#"{"a":0.0}"#, r#"{"a":-0.0}"#, true).1);
        assert!(!merged(r#"{"a":1e2}"#, r#"{"a":100.0}"#, true).1);
        // maps compare as sets, lists in order
        assert!(!merged(r#"{"l":[{"x":1,"y":2}]}"#, r#"{"l":[{"y":2,"x":1}]}"#, true).1);
        assert!(merged(r#"{"l":[1,2]}"#, r#"{"l":[2,1]}"#, true).1);
        // without the check every change counts, an empty one does not
        assert!(merged(r#"{"a":1}"#, r#"{"a":1}"#, false).1);
        assert!(!merged(r#"{"a":1}"#, r#"{}"#, false).1);
        // a map replacing a scalar and back
        assert_eq!(merged(r#"{"a":1}"#, r#"{"a":{"k":1}}"#, true), (r#"{"a":{"k":1}}"#.to_string(), true));
        assert_eq!(merged(r#"{"a":{"k":1}}"#, r#"{"a":null}"#, true), (r#"{"a":null}"#.to_string(), true));
    }

    #[test]
    fn writes_numbers_as_java_does() {
        let (out, _) = merged(r#"{"e":1e2,"z":-0,"f":-0.0,"big":123456789012345678901234567890,"inf":1e400}"#, "{}", true);
        assert_eq!(out, r#"{"e":100.0,"z":0,"f":-0.0,"big":123456789012345678901234567890,"inf":"Infinity"}"#);
    }
}
