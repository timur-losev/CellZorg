// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/document/RestIndexAction.java
//     (CreateHandler, AutoIdHandler, parameter order)
//   server/src/main/java/org/elasticsearch/rest/action/document/RestGetAction.java, RestGetSourceAction.java
//   server/src/main/java/org/elasticsearch/rest/action/document/RestDeleteAction.java
//   server/src/main/java/org/elasticsearch/action/delete/DeleteRequest.java (validate), DeleteResponse.java (status)
//   server/src/main/java/org/elasticsearch/rest/action/document/RestBulkAction.java
//   server/src/main/java/org/elasticsearch/action/bulk/TransportBulkAction.java
//     (populateMissingTargets, createMissingIndicesAndIndexData, createIndices,
//     maybeQueueTimeSeriesCreateIndexOperation, isEligibleForPastIndexCreation,
//     createPastTimeSeriesIndices, failRequestsWhenPrerequisiteActionFailed)
//   server/src/main/java/org/elasticsearch/action/admin/indices/create/AutoCreateAction.java
//     (the data stream template check, resolveTemplate)
//   server/src/main/java/org/elasticsearch/action/support/AutoCreateIndex.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java (resolveDataStream)
//     (shouldAutoCreate: a template's allow_auto_create)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkRequestParser.java (action/metadata lines,
//     update body lines, the per-line FetchSourceContext)
//   server/src/main/java/org/elasticsearch/action/bulk/TransportShardBulkAction.java
//     (executeBulkItemRequest: update items, onComplete retries), BulkPrimaryExecutionContext.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java
//     (intValue, parseInt)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkRequest.java (validate)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkItemResponse.java, BulkResponse.java (toXContent)
//   server/src/main/java/org/elasticsearch/action/index/IndexRequest.java (validate, opType, autoGenerateId)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java (preProcess: empty _id,
//     autoGenerateTimeBasedId in a logsdb index)
//   server/src/main/java/org/elasticsearch/action/DocWriteRequest.java (validateSeqNoBasedCASParams, id length)
//   server/src/main/java/org/elasticsearch/action/DocWriteResponse.java (innerToXContent, getLocation)
//   server/src/main/java/org/elasticsearch/action/get/GetResponse.java, index/get/GetResult.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/get/ShardGetService.java (stored fields: fetch_doc_fields.rs)
//   server/src/main/java/org/elasticsearch/action/support/replication/TransportReplicationAction.java,
//     TransportWriteAction.java (ReroutePhase: WRITE blocks fail a shard request; retries until
//     the request's timeout), ReplicationOperation.java (checkActiveShardCount),
//     ReplicationRequest.java (DEFAULT_TIMEOUT)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardCount.java (enoughShardsActive, toString)
//   server/src/main/java/org/elasticsearch/action/UnavailableShardsException.java (buildMessage)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkShardRequest.java (toString)
//   server/src/main/java/org/elasticsearch/action/index/IndexRequest.java (toString), DeleteRequest.java (toString)
//   server/src/main/java/org/elasticsearch/action/index/IndexRequest.java, DeleteRequest.java,
//     update/UpdateRequest.java (routing: an empty routing is none)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkOperation.java (a missing required routing
//     fails the item under the index as requested; ConcreteIndices, validateWriteIndex,
//     addFailureIfRequiresDataStreamAndNoParentDataStream, processFailure)
//   server/src/main/java/org/elasticsearch/action/bulk/TransportBulkAction.java
//     (prohibitCustomRoutingOnDataStream, prohibitAppendWritesInBackingIndices, resolveFailureStore)
//   server/src/main/java/org/elasticsearch/action/bulk/TransportAbstractBulkAction.java (the ingest
//     failure handler), BulkRequestModifier.java (markItemAsFailed),
//     IndexDocFailureStoreStatus.java (toXContent)
//   server/src/main/java/org/elasticsearch/action/support/single/shard/TransportSingleShardAction.java
//     (checkRequestBlock: READ)
//   server/src/main/java/org/elasticsearch/action/support/WriteRequest.java (RefreshPolicy.parse)
//   server/src/main/java/org/elasticsearch/index/VersionType.java (fromString, validateVersionForWrites,
//     validateVersionForReads, isVersionConflictForReads, explainConflictForReads)
//   server/src/main/java/org/elasticsearch/action/get/GetRequest.java (validate)
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java, Engine.java (get: read version check)
//   server/src/main/java/org/elasticsearch/index/SliceIndexing.java (parseRoutingOrSliceWithProvenance)
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourceContext.java (parseFromRestRequest)
//   server/src/main/java/org/elasticsearch/index/IndexNotFoundException.java (require_alias message)
//   server/src/main/java/org/elasticsearch/action/bulk/BulkOperation.java (groupRequestsByShards,
//     addFailureIfRequiresAliasAndAliasIsMissing, ConcreteIndices.resolveIfAbsent, a failed
//     shard request's items naming the index as requested)
//   server/src/main/java/org/elasticsearch/action/support/single/shard/TransportSingleShardAction.java,
//     action/get/TransportGetAction.java (resolveRequest: alias routing)
//
// Document write and read APIs: index / create / auto-id, delete, get,
// bulk. A single-document index or delete request runs as a one-item bulk,
// as in Elasticsearch; writes to missing indices create them first
// (action.auto_create_index, or the allow_auto_create of the composable
// template that matches). Bulk update items are translated on their shard
// in item order (crate::update::prepare). What this node cannot do yet
// (versioning other than internal, ingest pipelines, scripted updates,
// writes to indices served read-only, date math index names, waiting for
// more than one active copy, auto-creating a data stream) is an explicit
// feature_not_supported error.

use std::sync::Arc;
use std::time::Instant;

use core_codec_lucene::java_hash::hash_map_order;
use es_codec::translog_ops::{UNASSIGNED_SEQ_NO, UNSET_AUTO_GENERATED_TIMESTAMP};
use es_data::document::{string_long_value, RequestTemplates};
use std::collections::HashMap;
use es_data::json::{parse_prefix, JVal, Node as JNode};
use es_index::engine::{DeleteOp, DocResult, EngineError, IndexOp, OpType, WriteOp, WriteResult};
use es_index::blocks::{index_blocked_exception, BlockLevel};
use es_index::errors::EsException;
use es_index::index_templates::{index_not_found_named, patterns_string, ComposableIndexTemplate};
use es_index::indices::{CreateIndexRequest, IndexService};
use es_index::byte_size::{ByteSizeValue, Unit as ByteUnit};
use es_index::settings::{parse_active_shard_count, parse_time_value, time_value_string};
use es_index::shard::now_millis;
use es_index::uuids::{base64_k_ordered_uuid, base64_uuid};

use crate::action::{Node, Resolved};
use crate::admin::body_parse_error;
use crate::http::Response;
use crate::json::string;
use crate::write_replication::ShardsInfo;
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, resolve_index_routing, resolve_write_index, resolve_write_index_routing, Project};
use crate::rest::{exception_fields, java_parse_long, number_format, parse_boolean, RestRequest};
use crate::source_filter::{detected_as_json, not_x_content, FetchSourceContext};
use crate::update::{get_result, prepare, Prepared, UpdateRequest};

pub use es_index::version_type::{VersionType, MATCH_ANY, MATCH_DELETED};
pub(crate) const UNASSIGNED_PRIMARY_TERM: i64 = 0;
/// DocWriteRequest.MAX_DOCUMENT_ID_LENGTH_IN_BYTES
const MAX_DOCUMENT_ID_LENGTH_IN_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshPolicy {
    None,
    Immediate,
    WaitUntil,
}

/// WriteRequest.RefreshPolicy.parse (absent = NONE)
pub fn parse_refresh(v: Option<String>) -> Result<RefreshPolicy, EsException> {
    match v.as_deref() {
        None | Some("false") => Ok(RefreshPolicy::None),
        Some("true") | Some("") => Ok(RefreshPolicy::Immediate),
        Some("wait_for") => Ok(RefreshPolicy::WaitUntil),
        Some(other) => Err(EsException::illegal_argument(format!("Unknown value for refresh: [{other}]."))),
    }
}

/// SliceIndexing.parseRoutingOrSliceWithProvenance: the routing, and
/// whether it is the `_slice` (which needs the slice_indexing feature
/// flag).
pub fn parse_routing_or_slice(req: &RestRequest) -> Result<(Option<String>, bool), EsException> {
    let routing = req.param("routing");
    let slice = req.param(es_data::slice::FIELD_NAME);
    if slice.is_some() && !es_data::feature_flags::slice_indexing() {
        return Err(EsException::illegal_argument("request does not support [_slice]"));
    }
    if let Some(s) = &slice {
        es_data::slice::validate_user_slice_value(s).map_err(EsException::illegal_argument)?;
    }
    if slice.is_some() && routing.is_some() {
        return Err(EsException::illegal_argument("[routing] is not allowed together with [_slice]"));
    }
    Ok(match slice {
        Some(s) => (Some(s), true),
        None => (routing, false),
    })
}

/// The refusal of a `_slice` on an API whose slice handling is not served
/// yet: Elasticsearch's own with the slice_indexing feature flag off.
pub fn slice_not_served(what: &str) -> EsException {
    match es_data::feature_flags::slice_indexing() {
        true => EsException::not_supported(format!("[_slice] on {what} is not supported yet")),
        false => EsException::illegal_argument("request does not support [_slice]"),
    }
}

/// parse_routing_or_slice for an API whose `_slice` is not served yet.
pub fn parse_routing(req: &RestRequest) -> Result<Option<String>, EsException> {
    match parse_routing_or_slice(req)? {
        (_, true) => Err(EsException::not_supported(format!("[_slice] on [{}] is not supported yet", req.path))),
        (routing, false) => Ok(routing),
    }
}

/// IndexRequest.setIfSeqNo / setIfPrimaryTerm argument checks
pub(crate) fn check_if_seq_no(v: i64) -> Result<i64, EsException> {
    if v < 0 && v != UNASSIGNED_SEQ_NO {
        return Err(EsException::illegal_argument(format!("sequence numbers must be non negative. got [{v}].")));
    }
    Ok(v)
}

pub(crate) fn check_if_primary_term(v: i64) -> Result<i64, EsException> {
    if v < 0 {
        return Err(EsException::illegal_argument(format!("primary term must be non negative. got [{v}]")));
    }
    Ok(v)
}

/// RestActions.parseVersion
pub(crate) fn parse_version(req: &RestRequest) -> Result<i64, EsException> {
    if req.has_param("version") {
        return req.param_as_long("version", MATCH_ANY);
    }
    match req.header("If-Match") {
        Some(v) => java_parse_long(v).ok_or_else(|| number_format(v)),
        None => Ok(MATCH_ANY),
    }
}

/// One index / create / delete operation of a request.
#[derive(Debug, Clone)]
pub struct WriteItem {
    pub index: String,
    pub id: Option<String>,
    pub routing: Option<String>,
    /// DocWriteRequest.isRoutingFromSlice: the routing is the `_slice`
    pub routing_from_slice: bool,
    pub create: bool,
    pub delete: bool,
    pub version: i64,
    pub version_type: VersionType,
    pub if_seq_no: i64,
    pub if_primary_term: i64,
    pub pipeline: Option<String>,
    pub require_alias: bool,
    pub require_data_stream: bool,
    pub list_executed_pipelines: bool,
    /// the action line's dynamic_templates and dynamic_template_params
    pub templates: RequestTemplates,
    pub source: Vec<u8>,
    /// no `_index` in the action line and no default index in the path
    index_missing: bool,
    /// an update item (a bulk `update` action): the request its body line
    /// parsed to
    pub(crate) update: Option<Box<UpdateRequest>>,
    /// IndexRequest.executedPipelines: the pipelines that ran on the
    /// document, noted when list_executed_pipelines asks for them
    pub(crate) executed_pipelines: Vec<String>,
    /// IndexRequest.isWriteToFailureStore: a failure document, written to
    /// the failure store of the data stream `index` names
    pub(crate) write_to_failure_store: bool,
}

impl WriteItem {
    pub(crate) fn new(index: String) -> WriteItem {
        WriteItem {
            index,
            id: None,
            routing: None,
            routing_from_slice: false,
            create: false,
            delete: false,
            version: MATCH_ANY,
            version_type: VersionType::Internal,
            if_seq_no: UNASSIGNED_SEQ_NO,
            if_primary_term: UNASSIGNED_PRIMARY_TERM,
            pipeline: None,
            require_alias: false,
            require_data_stream: false,
            list_executed_pipelines: false,
            templates: RequestTemplates::default(),
            source: Vec::new(),
            index_missing: false,
            update: None,
            executed_pipelines: Vec::new(),
            write_to_failure_store: false,
        }
    }

    /// DocWriteRequest.isRequireDataStream: false for deletes and updates
    fn requires_data_stream(&self) -> bool {
        self.require_data_stream && !self.delete && self.update.is_none()
    }

    /// DocWriteRequest.version: an update request's is always MATCH_ANY,
    /// a create request's MATCH_ANY reads as MATCH_DELETED
    /// (IndexRequest.resolveVersionDefaults).
    pub(crate) fn request_version(&self) -> i64 {
        if self.update.is_some() {
            MATCH_ANY
        } else if self.create && !self.delete && self.version == MATCH_ANY {
            MATCH_DELETED
        } else {
            self.version
        }
    }

    fn op_name(&self) -> &'static str {
        if self.update.is_some() {
            "update"
        } else if self.delete {
            "delete"
        } else if self.create {
            "create"
        } else {
            "index"
        }
    }

    /// DocWriteRequest.validateSeqNoBasedCASParams
    fn validate_cas_params(&self, errors: &mut Vec<String>) {
        if !self.version_type.validate_version_for_writes(self.version) {
            errors.push(format!("illegal version value [{}] for version type [{}]", self.version, self.version_type.name()));
        }
        if self.version_type == VersionType::Internal && self.version != MATCH_ANY && self.version != MATCH_DELETED {
            errors.push(
                "internal versioning can not be used for optimistic concurrency control. Please use `if_seq_no` and `if_primary_term` instead"
                    .to_string(),
            );
        }
        if self.if_seq_no != UNASSIGNED_SEQ_NO && (self.version_type != VersionType::Internal || self.version != MATCH_ANY) {
            errors.push("compare and write operations can not use versioning".to_string());
        }
        if self.if_primary_term == UNASSIGNED_PRIMARY_TERM && self.if_seq_no != UNASSIGNED_SEQ_NO {
            errors.push("ifSeqNo is set, but primary term is [0]".to_string());
        }
        if self.if_primary_term != UNASSIGNED_PRIMARY_TERM && self.if_seq_no == UNASSIGNED_SEQ_NO {
            errors.push(format!("ifSeqNo is unassigned, but primary term is [{}]", self.if_primary_term));
        }
    }

    /// IndexRequest.validate / DeleteRequest.validate (ReplicationRequest
    /// .validate first)
    pub(crate) fn validate(&self) -> Vec<String> {
        if let Some(update) = &self.update {
            return update.validate();
        }
        let mut errors = Vec::new();
        if self.delete {
            if self.index_missing {
                errors.push("index is missing".to_string());
            }
            if self.id.as_deref().unwrap_or("").is_empty() {
                errors.push("id is missing".to_string());
            }
            self.validate_cas_params(&mut errors);
            return errors;
        }
        if self.index_missing {
            errors.push("index is missing".to_string());
        }
        let resolved = if self.create && self.version == MATCH_ANY { MATCH_DELETED } else { self.version };
        if self.create {
            if self.version_type != VersionType::Internal {
                errors.push("create operations only support internal versioning. use index instead".to_string());
                return errors;
            }
            if resolved != MATCH_DELETED {
                errors.push("create operations do not support explicit versions. use index instead".to_string());
                return errors;
            }
            if self.if_seq_no != UNASSIGNED_SEQ_NO || self.if_primary_term != UNASSIGNED_PRIMARY_TERM {
                errors.push("create operations do not support compare and set. use index instead".to_string());
                return errors;
            }
        }
        if self.id.is_none()
            && (self.version_type != VersionType::Internal || (resolved != MATCH_DELETED && resolved != MATCH_ANY))
        {
            errors.push("an id must be provided if version type or value are set".to_string());
        }
        self.validate_cas_params(&mut errors);
        if let Some(id) = &self.id {
            if id.len() > MAX_DOCUMENT_ID_LENGTH_IN_BYTES {
                errors.push(format!(
                    "id [{id}] is too long, must be no longer than {MAX_DOCUMENT_ID_LENGTH_IN_BYTES} bytes but was: {}",
                    id.len()
                ));
            }
        }
        if self.pipeline.as_deref() == Some("") {
            errors.push("pipeline cannot be an empty string".to_string());
        }
        errors
    }
}

/// The outcome of one item.
pub struct ItemOutcome {
    op: &'static str,
    pub(crate) index: String,
    pub(crate) id: Option<String>,
    /// the routing the shard request carried: the request's own, or the one
    /// an alias set (BulkOperation mutates the request; the index API's
    /// Location header reads it back)
    pub(crate) routing: Option<String>,
    pub(crate) result: Result<(WriteResult, ShardsInfo), EsException>,
    pub(crate) forced_refresh: bool,
    /// an update item's get result (UpdateResponse.getGetResult)
    pub(crate) get: Option<String>,
    /// IndexResponse.executedPipelines (IndexRequest.getExecutedPipelines:
    /// none unless list_executed_pipelines asked for them)
    executed_pipelines: Option<Vec<String>>,
    /// the document went to a failure store (IndexDocFailureStoreStatus
    /// .USED on the IndexResponse)
    failure_store_used: bool,
    /// an ingest processor dropped the document
    /// (BulkRequestModifier.markItemAsDropped: a noop UpdateResponse on no
    /// shard, without a sequence number)
    dropped: bool,
}

impl ItemOutcome {
    /// DocWriteResponse.innerToXContent
    pub(crate) fn response_fields(&self, r: &WriteResult, shards: &ShardsInfo) -> String {
        if self.dropped {
            return format!(
                r#""_index":{},"_id":{},"_version":{},"result":"noop","_shards":{{"total":0,"successful":0,"failed":0}},"_seq_no":{},"_primary_term":{}"#,
                string(&self.index),
                string(self.id.as_deref().unwrap_or("")),
                r.version,
                r.seq_no,
                r.primary_term
            );
        }
        format!(
            r#""_index":{},"_id":{},"_version":{},"result":"{}",{}"_shards":{},"_seq_no":{},"_primary_term":{}"#,
            string(&self.index),
            string(self.id.as_deref().unwrap_or("")),
            r.version,
            r.result.lowercase(),
            if self.forced_refresh { r#""forced_refresh":true,"# } else { "" },
            shards.json(),
            r.seq_no,
            r.primary_term
        ) + &self
            .executed_pipelines
            .as_ref()
            .map(|p| format!(r#","executed_pipelines":[{}]"#, p.iter().map(|x| string(x)).collect::<Vec<_>>().join(",")))
            .unwrap_or_default()
            + if self.failure_store_used { r#","failure_store":"used""# } else { "" }
    }

    /// BulkItemResponse.toXContent
    fn bulk_item(&self) -> String {
        let inner = match &self.result {
            Ok((r, total)) => format!(
                r#"{}{},"status":{}"#,
                self.response_fields(r, total),
                self.get.as_ref().map(|g| format!(r#","get":{g}"#)).unwrap_or_default(),
                r.result.status()
            ),
            // the failure store status goes before the error, which
            // renders the cause itself
            Err(e) => format!(
                r#""_index":{},"_id":{},"status":{},{}"error":{{{}}}"#,
                string(&self.index),
                self.id.as_deref().map(string).unwrap_or_else(|| "null".into()),
                e.status,
                e.failure_store.map(|s| format!(r#""failure_store":"{s}","#)).unwrap_or_default(),
                exception_fields(&EsException { failure_store: None, ..e.clone() }, false)
            ),
        };
        format!(r#"{{"{}":{{{inner}}}}}"#, self.op)
    }
}

/// URLEncoder.encode (application/x-www-form-urlencoded, UTF-8)
pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'*' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// IndexNotFoundException(message, index)
pub(crate) fn index_not_found_because(index: &str, why: &str) -> EsException {
    EsException::new("index_not_found_exception", format!("no such index [{index}] and {why}"), 404).with_index(index, "_na_")
}

/// How often a write short of active copies checks them again (the
/// ClusterStateObserver's wait for the next cluster state, which this node
/// publishes itself)
pub(crate) const SHORT_COPIES_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// A write request's wait_for_active_shards and timeout
/// (ReplicationRequest.waitForActiveShards and timeout).
pub struct ActiveShardWait {
    /// None: DEFAULT, the index's index.write.wait_for_active_shards (one
    /// copy, the only value here); -1: ALL; 0: NONE
    pub count: Option<i32>,
    pub timeout_ms: i64,
    /// the timeout as TimeValue.toString prints it
    pub timeout: String,
}

/// RestRequest.paramAsTime("timeout", ReplicationRequest.DEFAULT_TIMEOUT):
/// the timeout in milliseconds and as TimeValue prints it.
pub(crate) fn request_timeout(req: &RestRequest) -> Result<(i64, String), EsException> {
    match req.param("timeout") {
        None => Ok((60_000, "1m".to_string())),
        Some(v) => Ok((parse_time_value(&v, "timeout")?, time_value_string(&v, "timeout")?)),
    }
}

/// ReplicationOperation.checkActiveShardCount on a shard: None when
/// enough of its copies are active (ActiveShardCount.enoughShardsActive:
/// the primary and the started replicas), else the reason.
pub(crate) fn active_shard_count_failure(count: Option<i32>, svc: &IndexService, shard: u32) -> Option<String> {
    let copies = 1 + svc.number_of_replicas();
    let active = active_copies(svc, shard);
    let (enough, shown, needed) = match count {
        None | Some(0) => return None,
        Some(-1) => (active >= copies, "ALL".to_string(), copies.to_string()),
        Some(n) => (active as i64 >= n as i64, n.to_string(), n.to_string()),
    };
    (!enough).then(|| format!("Not enough active copies to meet shard count of [{shown}] (have {active}, needed {needed})."))
}

/// The active copies of one of this node's primaries: the primary and
/// its started replicas on other nodes
pub(crate) fn active_copies(svc: &IndexService, shard: u32) -> u32 {
    let copies = svc.replica_copies();
    let started = copies
        .get(shard as usize)
        .map_or(0, |c| c.iter().filter(|c| c.assigned().is_some_and(|a| a.started)).count());
    1 + started as u32
}

/// IndexRequest.toString: a source of up to MAX_SOURCE_LENGTH_IN_TOSTRING
/// (2kb) bytes as XContentHelper.convertToJson gives it back (a JSON
/// source as sent; one not detected as any content type fails there and
/// prints as `_na_`).
pub(crate) fn index_request_string(index: &str, id: Option<&str>, source: &[u8]) -> String {
    let shown = if source.len() > 2048 {
        let actual = ByteSizeValue::of(source.len() as i64, ByteUnit::Bytes).map(|b| b.to_java_string()).unwrap_or_default();
        format!("n/a, actual length: [{actual}], max length: 2kb")
    } else if detected_as_json(source) {
        // BytesReference.utf8ToString (malformed input replaced)
        String::from_utf8_lossy(source).into_owned()
    } else {
        "_na_".to_string()
    };
    format!("index {{[{index}][{}], source[{shown}]}}", id.unwrap_or("null"))
}

/// DocWriteRequest.toString of a shard request's item, which names the
/// index as requested (None: an update with a script, whose
/// Script.toString prints options and params that are not kept here).
fn write_request_string(item: &WriteItem, index: &str) -> Option<String> {
    let id = item.id.as_deref().unwrap_or("null");
    match &item.update {
        Some(update) => update.to_java_string(index),
        None if item.delete => Some(format!("delete {{[{index}][{id}]}}")),
        None => Some(index_request_string(index, item.id.as_deref(), &item.source)),
    }
}

/// UnavailableShardsException for a shard request short of active copies:
/// "[index][shard] reason Timeout: [t], request: [BulkShardRequest.toString]".
pub(crate) fn unavailable_shards(
    index: &str,
    shard: u32,
    reason: &str,
    wait: &ActiveShardWait,
    list: &[(usize, WriteItem, i64, String)],
    refresh: RefreshPolicy,
) -> EsException {
    let items = match list {
        [(_, item, _, requested)] => match write_request_string(item, requested) {
            Some(s) => s + "]",
            None => {
                return EsException::not_supported(
                    "waiting for active shard copies in a shard request of one scripted update is not supported yet",
                )
            }
        },
        _ => format!("{}] requests", list.len()),
    };
    let refresh = match refresh {
        RefreshPolicy::None => "",
        RefreshPolicy::Immediate => " and a refresh",
        RefreshPolicy::WaitUntil => " blocking until refresh",
    };
    let message = format!(
        "[{index}][{shard}] {reason} Timeout: [{}], request: [BulkShardRequest [[{index}][{shard}]] containing [{items}{refresh}]",
        wait.timeout
    );
    EsException::new("unavailable_shards_exception", message, 503)
}

/// What this node cannot do yet for an item that reached its index.
fn unsupported_reason(item: &WriteItem) -> Option<&'static str> {
    if let Some(update) = &item.update {
        // BulkRequestParser gives the pipeline and list_executed_pipelines
        // to the upsert request only
        return if !update.has_upsert() {
            None
        } else if item.pipeline.as_deref().is_some_and(|p| p != "_none") {
            Some("ingest pipelines are not supported yet")
        } else if item.list_executed_pipelines {
            Some("[list_executed_pipelines] is not supported yet")
        } else {
            None
        };
    }
    None
}

/// XContentParser.mapStrings: each value's text() (a string, number or
/// boolean as written; any other token fails).
fn map_strings(entries: &[(String, JNode)]) -> Result<HashMap<String, String>, EsException> {
    let mut out = HashMap::with_capacity(entries.len());
    for (k, v) in entries {
        let Some(text) = v.val.text() else {
            return Err(EsException::illegal_argument(format!(
                "Expected text at {}:{} but found {}",
                v.line,
                v.column,
                v.val.token_name()
            )));
        };
        out.insert(k.clone(), text);
    }
    Ok(out)
}

/// An index name that is a date math expression (`<...>`), which
/// IndexNameExpressionResolver.resolveDateMathExpression would resolve.
pub(crate) fn is_date_math(index: &str) -> bool {
    index.len() > 1 && index.starts_with('<') && index.ends_with('>')
}

/// TransportBulkAction.populateMissingTargets + createIndices +
/// AutoCreateAction: before any item runs, every missing index an index or
/// create item targets is created (in the order of the HashMap the bulk
/// action collects them in), unless an item for it requires an alias. The
/// result holds the failed creations; each fails all items of its index.
/// Items this node refuses anyway trigger no creation (an ingest pipeline,
/// for one, may send its document elsewhere first).
fn auto_create_missing(node: &Node, items: &[WriteItem], targets: &[String], ingest_failed: &[bool]) -> Vec<(String, EsException)> {
    let Some(indices) = node.indices.as_ref() else {
        return Vec::new();
    };
    let mut project: Option<Project> = None;
    let mut exists = |name: &str| -> bool {
        if node.resolve(name).is_some() {
            return true;
        }
        if project.is_none() {
            project = Project::from_node(node).ok();
        }
        project.as_ref().is_some_and(|p| p.has_abstraction(name))
    };
    // (index as requested, requireDataStream, the name its date math
    // resolves to, a failure store request names it)
    let mut to_create: Vec<(String, bool, String, bool)> = Vec::new();
    let mut require_alias: Vec<String> = Vec::new();
    for ((item, target), _) in items.iter().zip(targets).zip(ingest_failed).filter(|(_, failed)| !**failed) {
        // deletes never create their index (external versioning would);
        // hasIndexAbstraction resolves the name's date math
        if item.delete || exists(target) {
            continue;
        }
        if unsupported_reason(item).is_some() {
            continue;
        }
        if item.require_alias {
            if !require_alias.contains(&item.index) {
                require_alias.push(item.index.clone());
                to_create.retain(|(n, _, _, _)| n != &item.index);
            }
        } else if !require_alias.contains(&item.index) {
            // TransportBulkAction.populateMissingTargets: a failure store
            // request initializes the failure store of the data stream
            // its creation makes
            match to_create.iter_mut().find(|(n, _, _, _)| n == &item.index) {
                Some(entry) => {
                    entry.1 |= item.requires_data_stream();
                    entry.3 |= item.write_to_failure_store;
                }
                None => to_create.push((item.index.clone(), item.requires_data_stream(), target.clone(), item.write_to_failure_store)),
            }
        }
    }
    let names: Vec<&str> = to_create.iter().map(|(n, _, _, _)| n.as_str()).collect();
    let mut failures = Vec::new();
    for i in hash_map_order(&names) {
        // AutoCreateAction creates the index its date math resolves to
        let (requested, require_data_stream, name, initialize_failure_store) = &to_create[i];
        // the dot-prefix validation module's filter on AutoCreateAction
        crate::dot_prefix::validate_index(None, requested);
        // AutoCreateAction builds a system index from its descriptor
        if crate::features::is_system_name(name) {
            failures.push((requested.clone(), crate::features::system_index_creation_unsupported(name)));
            continue;
        }
        // AutoCreateAction, against the composable template that matches
        // (a data stream template only ever reaches it for a data stream:
        // IndicesService::auto_create creates the index otherwise)
        let check = |template: Option<(&str, &ComposableIndexTemplate)>| -> Result<(), EsException> {
            if let Some((_, t)) = template.filter(|(_, t)| t.data_stream.is_some()) {
                if t.allow_auto_create == Some(false) {
                    return Err(index_not_found_because(
                        requested,
                        &format!("composable template {} forbids index auto creation", patterns_string(t)),
                    ));
                }
                return Ok(());
            }
            if *require_data_stream {
                return Err(index_not_found_because(
                    name,
                    "the index creation request requires a data stream, but no matching index template with data stream template was found for it",
                ));
            }
            // AutoCreateIndex.shouldAutoCreate: the template's
            // allow_auto_create overrides action.auto_create_index
            match template.and_then(|(_, t)| t.allow_auto_create.map(|a| (a, t))) {
                Some((true, _)) => Ok(()),
                Some((false, t)) => {
                    Err(index_not_found_named(&format!("composable template {} forbids index auto creation", patterns_string(t))))
                }
                None => node.auto_create_index().check(name),
            }
        };
        let request = CreateIndexRequest { name: name.clone(), initialize_failure_store: *initialize_failure_store, ..Default::default() };
        let created =
            match indices.auto_create(requested, &request, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math, &check) {
                // created meanwhile by another request
                Err(e) if e.error_type == "resource_already_exists_exception" => Ok(()),
                r => r.map(|_| ()),
            };
        if let Err(e) = created {
            failures.push((requested.clone(), e));
        }
    }
    failures
}

/// TransportBulkAction.populateMissingTargets and rollOverDataStreams: each
/// data stream an item names (as requested, not through its date math)
/// that is marked rollover_on_write rolls over once before the items run
/// (LazyRolloverAction); deletes without external versioning take no part.
/// A failure store request rolls over the failure store instead, when it
/// is marked. The data streams whose rollover failed, with the failure,
/// then those whose failure store's rollover failed.
fn lazy_rollovers(node: &Node, items: &[WriteItem], ingest_failed: &[bool]) -> (Vec<(String, EsException)>, Vec<(String, EsException)>) {
    let Some(indices) = node.indices.as_ref() else {
        return (Vec::new(), Vec::new());
    };
    let Ok(streams) = indices.data_streams() else {
        return (Vec::new(), Vec::new());
    };
    let mut marked: Vec<String> = Vec::new();
    let mut failure_stores: Vec<String> = Vec::new();
    for (item, _) in items.iter().zip(ingest_failed).filter(|(_, failed)| !**failed) {
        let external = matches!(item.version_type, VersionType::External | VersionType::ExternalGte);
        if item.delete && !external {
            continue;
        }
        let Some(ds) = streams.streams.iter().find(|s| s.name == item.index) else {
            continue;
        };
        // only rolling over applies to a failure store
        if item.write_to_failure_store {
            if ds.failure_rollover_on_write && !failure_stores.contains(&item.index) {
                failure_stores.push(item.index.clone());
            }
        } else if ds.rollover_on_write && !marked.contains(&item.index) {
            marked.push(item.index.clone());
        }
    }
    let mut failures = Vec::new();
    for name in marked {
        if let Err(e) = indices.lazy_rollover(&name, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math) {
            failures.push((name, e));
        }
    }
    let mut failure_store_failures = Vec::new();
    for name in failure_stores {
        if let Err(e) =
            indices.lazy_rollover_failure_store(&name, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)
        {
            failure_store_failures.push((name, e));
        }
    }
    (failures, failure_store_failures)
}

/// The failures of a request's past time series backing indices: by data
/// stream, the timestamps whose creation failed, with the failure.
type PastIndexFailures = Vec<(String, Vec<(i64, EsException)>)>;

/// TransportBulkAction's past time series indices, with
/// data_stream.past_tsdb_index_creation_enabled: each create item into a
/// time_series data stream that is not a system one (by its name as
/// requested; deletes without external versioning and failure store items
/// take no part) whose timestamp no backing index covers, that is not after
/// the request's start nor before the data stream's eligible write window,
/// queues its timestamp; each data stream then creates the backing indices
/// its timestamps need (TransportPastTimeSeriesIndexCreationAction). An
/// item whose timestamp cannot be read is left to fail on its own. The
/// items are weighed against the cluster state as the request found it
/// (`before`, read when the setting is enabled): a data stream the request
/// auto-creates gets no past index.
fn past_time_series_indices(
    node: &Node,
    before: Option<Project>,
    items: &[WriteItem],
    ingest_failed: &[bool],
    request_start: i64,
) -> PastIndexFailures {
    let (Some(indices), Some(project)) = (node.indices.as_ref(), before) else { return Vec::new() };
    let settings = indices.cluster_settings();
    let mut queued: Vec<(String, Vec<i64>)> = Vec::new();
    // the eligible write window's start per data stream, located once
    let mut window_starts: Vec<(String, i64)> = Vec::new();
    for (item, _) in items.iter().zip(ingest_failed).filter(|(_, failed)| !**failed) {
        let external = matches!(item.version_type, VersionType::External | VersionType::ExternalGte);
        if (item.delete && !external) || item.write_to_failure_store || !item.create {
            continue;
        }
        let Some(ds) = project.data_streams.get(&item.index) else { continue };
        if ds.system || ds.index_mode.as_deref() != Some("time_series") {
            continue;
        }
        let Ok(timestamp) = crate::ts_routing::time_series_timestamp(&item.source) else { continue };
        if crate::resolver::select_time_series_write_index(&project, ds, timestamp).is_some() || timestamp > request_start {
            continue;
        }
        let window_start = match window_starts.iter().find(|(n, _)| *n == ds.name) {
            Some((_, start)) => *start,
            None => {
                let start = crate::data_stream_lifecycle::eligible_write_window_start(node, &ds.name, request_start).unwrap_or(-1);
                window_starts.push((ds.name.clone(), start));
                start
            }
        };
        if timestamp < window_start {
            continue;
        }
        match queued.iter_mut().find(|(n, _)| *n == ds.name) {
            Some((_, timestamps)) => timestamps.push(timestamp),
            None => queued.push((ds.name.clone(), vec![timestamp])),
        }
    }
    let mut failures = Vec::new();
    for (name, timestamps) in queued {
        let window_start = window_starts.iter().find(|(n, _)| *n == name).map_or(-1, |(_, s)| *s);
        let created = indices.create_past_time_series_indices(
            &name,
            &timestamps,
            request_start,
            window_start,
            settings.past_tsdb_index_interval_ms(),
            &crate::aliases::validate_alias_filter,
            &crate::resolver::resolve_date_math,
        );
        // a rejected timestamp is not a failure: the item's own timestamp
        // error follows (and may go to the failure store)
        if let Err(e) = created {
            failures.push((name, timestamps.into_iter().map(|t| (t, e.clone())).collect()));
        }
    }
    failures
}

/// TransportBulkAction.prohibitAppendWritesInBackingIndices: an index or
/// create item that names a data stream's backing index itself may only
/// overwrite a document it read (if_seq_no and if_primary_term), unless the
/// index keeps no sequence numbers and the item has an id.
fn prohibit_append_writes_in_backing_indices(project: &Project, item: &WriteItem, svc: &IndexService) -> Result<(), EsException> {
    if item.delete || item.update.is_some() {
        return Ok(());
    }
    let Some(data_stream) = crate::resolver::data_stream_of(project, svc.name()) else {
        return Ok(());
    };
    if item.create {
        return Err(EsException::illegal_argument(format!(
            "index request with op_type=create targeting backing indices is disallowed, target corresponding data stream [{data_stream}] instead"
        )));
    }
    if item.id.is_some() && svc.mapping().seq_no_disabled {
        return Ok(());
    }
    if item.if_primary_term == UNASSIGNED_PRIMARY_TERM && item.if_seq_no == UNASSIGNED_SEQ_NO {
        return Err(EsException::illegal_argument(format!(
            "index request with op_type=index and no if_primary_term and if_seq_no set targeting backing indices is disallowed, target corresponding data stream [{data_stream}] instead"
        )));
    }
    Ok(())
}

/// IndexDocFailureStoreStatus.NOT_ENABLED's label
const NOT_ENABLED: &str = "not_enabled";
/// IndexDocFailureStoreStatus.FAILED's label
const FAILED: &str = "failed";
/// IndexDocFailureStoreStatus.USED's label
const USED: &str = "used";

/// DataStream.isFailureStoreEffectivelyEnabled with the node's
/// DataStreamFailureStoreSettings
fn failure_store_effectively_enabled(node: &Node, ds: &es_index::gateway::DataStreamInfo) -> bool {
    let patterns = node.indices.as_ref().map(|i| i.cluster_settings().failure_store_enabled_patterns()).unwrap_or_default();
    let options = es_index::data_stream_options::FailureStore { enabled: ds.failure_store_option, lifecycle: None };
    let internal = ds.system || ds.name.starts_with('.');
    es_index::data_stream_options::failure_store_effectively_enabled(Some(&options), &ds.name, internal, &patterns)
}

/// TransportBulkAction.resolveFailureStore: for a name that is a data
/// stream (its date math resolved), whether its failure store is enabled;
/// for a name nothing holds, whether the data stream template it matches
/// enables one (resolveFailureStoreFromTemplate); None otherwise.
fn resolve_failure_store(node: &Node, project: Option<&Project>, index: &str, now: i64) -> Option<bool> {
    let resolved = crate::resolver::resolve_date_math_at(index, now).ok()?;
    if let Some(ds) = project.and_then(|p| p.data_streams.get(&resolved)) {
        return Some(failure_store_effectively_enabled(node, ds));
    }
    if project.is_some_and(|p| p.has_abstraction(&resolved)) {
        return None;
    }
    node.indices.as_ref()?.template_failure_store(&resolved).ok().flatten()
}

/// The failure of an index or create item whose index is still missing
/// after the creation phase and was not refused by it.
fn missing_write_target(node: &Node, item: &WriteItem) -> EsException {
    if let Some(msg) = unsupported_reason(item) {
        return EsException::not_supported(msg);
    }
    if node.indices.is_none() {
        return EsException::not_supported(format!(
            "index [{}] does not exist, and auto-creating it needs a node started with --data",
            item.index
        ));
    }
    // deleted again before the item ran
    EsException::index_not_found(&item.index)
}

/// TransportBulkAction for index / create / delete items: create missing
/// indices, resolve each target index, route each item to its shard
/// (BulkOperation.groupRequestsByShards: IndexRouting over the id, or the
/// routing), run each shard's items as one shard request, apply the
/// refresh policy to the shards written. Items keep their order.
///
/// The request's coordinating stage is charged to the node's indexing
/// pressure first (`charge`); a rejection fails the whole request.
pub fn execute_writes(
    node: &Node,
    items: Vec<WriteItem>,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
    charge: crate::write_pressure::CoordinatingCharge,
) -> Result<Vec<ItemOutcome>, EsException> {
    execute_writes_with_ingest(node, items, refresh, wait, charge, &[]).map(|(outcomes, _)| outcomes)
}

/// execute_writes, with how long the ingest phase took (None: no item had
/// an ingest pipeline): the streams checks first (doStreamsChecks, over
/// the request's parameter names `params_used`), then the items' pipelines
/// (TransportAbstractBulkAction.applyPipelines); an item either fails
/// takes no further part.
pub fn execute_writes_with_ingest(
    node: &Node,
    mut items: Vec<WriteItem>,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
    charge: crate::write_pressure::CoordinatingCharge,
    params_used: &[String],
) -> Result<(Vec<ItemOutcome>, Option<u128>), EsException> {
    let _coordinating = crate::write_pressure::mark_coordinating(node, &items, charge)?;
    let stream_failures = crate::streams::check_items(node, &items, params_used);
    let skip: Vec<bool> = stream_failures.iter().map(Option::is_some).collect();
    let mut ingest = crate::ingest::run_pipelines(node, &mut items, &skip)?;
    for (i, failure) in stream_failures.into_iter().enumerate() {
        if let Some(e) = failure {
            ingest.failures[i] = Some(e);
            ingest.stores[i] = Some(crate::ingest::FailedIngest::unchanged(&items[i]));
        }
    }
    let now = crate::resolver::now_millis();
    let mut ingest_failures = ingest.failures;
    redirect_ingest_failures(node, &mut items, &mut ingest_failures, &ingest.stores, now);
    // the dropped items take no further part either
    let mut dropped: Vec<(usize, ItemOutcome)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if ingest.dropped[i] {
            ingest_failures[i] = Some(EsException::internal("dropped by an ingest processor"));
            let id = item.id.clone().unwrap_or_else(|| "auto-generated".to_string());
            let result = WriteResult { id: id.clone(), version: item.request_version(), seq_no: -2, primary_term: 0, result: DocResult::Noop };
            dropped.push((
                i,
                ItemOutcome {
                    op: item.op_name(),
                    index: item.index.clone(),
                    id: Some(id),
                    routing: item.routing.clone(),
                    result: Ok((result, ShardsInfo { total: 0, successful: 0, failures: Vec::new() })),
                    forced_refresh: false,
                    get: None,
                    executed_pipelines: None,
                    failure_store_used: false,
                    dropped: true,
                },
            ));
        }
    }
    // TransportBulkAction.preprocessBulkRequest, over the items still in
    // the request
    if es_data::feature_flags::slice_indexing() {
        let project = Project::from_node(node)?;
        for (i, item) in items.iter().enumerate() {
            if ingest_failures[i].is_none() && !ingest.dropped[i] {
                require_slice_routing_when_enabled(&project, item)?;
            }
        }
    }
    let mut outcomes = write_items(node, items, ingest_failures, now, refresh, wait)?;
    for (i, outcome) in dropped {
        outcomes[i] = outcome;
    }
    Ok((outcomes, ingest.took_millis))
}

/// SliceIndexing.validateSliceRoutingRequirement of a bulk item whose
/// target's write index is (or is not) slice-enabled.
fn item_slice_requirement(item: &WriteItem, slice_enabled: bool) -> Result<(), EsException> {
    es_data::slice::validate_slice_routing_requirement(slice_enabled, item.routing_from_slice, item.routing.as_deref(), "bulk item", &item.index)
        .map_err(EsException::illegal_argument)
}

/// TransportBulkAction.requireSliceRoutingWhenEnabled: an item whose
/// target exists (its date math resolved) takes `_slice` when that
/// target's write index is slice-enabled, and only then; a target to be
/// auto-created is checked once it is created (the shard's parse).
fn require_slice_routing_when_enabled(project: &Project, item: &WriteItem) -> Result<(), EsException> {
    let concrete = crate::resolver::resolve_date_math(&item.index)?;
    if project.lookup_exists(&concrete) {
        let slice_enabled = project.write_index_meta(&concrete).is_some_and(|m| m.slice_enabled());
        es_data::slice::validate_slice_routing_requirement(
            slice_enabled,
            item.routing_from_slice,
            item.routing.as_deref(),
            "bulk item",
            &item.index,
        )
        .map_err(EsException::illegal_argument)?;
    }
    Ok(())
}

/// TransportAbstractBulkAction's ingest failure handler with
/// TransportBulkAction.resolveFailureStore: a document whose pipeline
/// failed, the index that pipeline ran for being a data stream (its date
/// math resolved) or a name a data stream template matches, becomes a
/// failure store document when that failure store is enabled
/// (BulkRequestModifier.markItemForFailureStore: the document back to its
/// metadata before ingest, then a create request for the failure store of
/// the index the pipeline ran for, its pipelines resolved to none), else
/// fails NOT_ENABLED. A failure this node raises for want of a feature is
/// not redirected, nor one of a source that did not parse.
fn redirect_ingest_failures(
    node: &Node,
    items: &mut [WriteItem],
    failures: &mut [Option<EsException>],
    stores: &[Option<crate::ingest::FailedIngest>],
    now: i64,
) {
    if failures.iter().all(Option::is_none) {
        return;
    }
    let project = Project::from_node(node).ok();
    for ((item, failure), store) in items.iter_mut().zip(failures.iter_mut()).zip(stores) {
        let Some(e) = failure.take() else {
            continue;
        };
        let Some(store) = store else {
            *failure = Some(e);
            continue;
        };
        *failure = Some(match resolve_failure_store(node, project.as_ref(), &store.failed_index, now) {
            Some(true) if e.error_type != "feature_not_supported" => {
                let mut original = item.clone();
                store.restore(&mut original);
                let converted = crate::failure_store_docs::failure_store_item(
                    &original,
                    &original.index,
                    &store.failed_index,
                    &e,
                    crate::cached_time::absolute_time_in_millis(),
                );
                match converted {
                    Ok(redirected) => {
                        *item = redirected;
                        continue;
                    }
                    // the conversion's exception is suppressed by the original
                    Err(conversion) => {
                        store.restore(item);
                        let mut e = EsException { failure_store: Some(FAILED), ..e };
                        e.suppressed.push(conversion);
                        e
                    }
                }
            }
            Some(false) => EsException { failure_store: Some(NOT_ENABLED), ..e },
            _ => e,
        });
    }
}

/// TransportBulkAction (create the missing indices, roll over the data
/// streams and failure stores marked for it) and BulkOperation (the items
/// grouped into shard requests, a document that fails on its shard
/// redirected to its data stream's failure store) for items past the
/// ingest phase; an item with an ingest failure takes no further part.
fn write_items(
    node: &Node,
    items: Vec<WriteItem>,
    mut ingest_failures: Vec<Option<EsException>>,
    now: i64,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
) -> Result<Vec<ItemOutcome>, EsException> {
    let ingest_failed: Vec<bool> = ingest_failures.iter().map(Option::is_some).collect();
    // TransportBulkAction.preprocessBulkRequest: the date math of every
    // item's index resolves (an invalid expression fails the request)
    let mut targets = Vec::with_capacity(items.len());
    for (item, failed) in items.iter().zip(&ingest_failed) {
        targets.push(if *failed { item.index.clone() } else { crate::resolver::resolve_date_math_at(&item.index, now)? });
    }
    // TransportBulkAction.populateMissingTargets reads the cluster state
    // before any prerequisite action: the past time series indices are
    // weighed against it
    let request_start = es_index::shard::now_millis();
    let before = node
        .indices
        .as_ref()
        .filter(|i| i.cluster_settings().past_tsdb_index_creation_enabled())
        .and_then(|_| Project::from_node(node).ok());
    let creation_failures = auto_create_missing(node, &items, &targets, &ingest_failed);
    let (rollover_failures, failure_store_rollover_failures) = lazy_rollovers(node, &items, &ingest_failed);
    let past_index_failures = past_time_series_indices(node, before, &items, &ingest_failed, request_start);
    // the cluster state the items resolve against, once created indices
    // are in it (read when an item needs aliases or data streams)
    let mut project: Option<Option<Project>> = None;
    let mut project = move || -> Option<Project> { project.get_or_insert_with(|| Project::from_node(node).ok()).clone() };
    let mut outcomes: Vec<Option<ItemOutcome>> = Vec::new();
    // BulkOperation.ConcreteIndices: the requested names a create resolved
    // to a data stream (resolveIfAbsent caches the abstraction)
    let mut cached_data_streams: std::collections::HashSet<String> = std::collections::HashSet::new();
    // shard requests: (service, shard id, [(item position, item, generated
    // timestamp, the index as requested)])
    let mut groups: Vec<(Arc<IndexService>, u32, Vec<(usize, WriteItem, i64, String)>)> = Vec::new();
    // the items whose time_series data stream found no backing index for
    // their timestamp (a DataStream.TimestampError): processed as failures
    // that may go to the failure store, before the shard requests
    let mut timestamp_failures: Vec<(usize, WriteItem)> = Vec::new();
    for (i, (mut item, target_name)) in items.into_iter().zip(targets).enumerate() {
        // IndexRequest, DeleteRequest and UpdateRequest.routing: an empty
        // routing is none
        item.routing = item.routing.filter(|r| !r.is_empty());
        let pos = outcomes.len();
        // BulkOperation.processFailure: a failure store request that fails
        // is FAILED
        let fail = |item: &WriteItem, e: EsException| ItemOutcome {
            op: item.op_name(),
            index: item.index.clone(),
            id: item.id.clone(),
            routing: item.routing.clone(),
            result: Err(if item.write_to_failure_store && e.failure_store.is_none() {
                EsException { failure_store: Some(FAILED), ..e }
            } else {
                e
            }),
            forced_refresh: false,
            get: None,
            executed_pipelines: None,
            failure_store_used: false,
            dropped: false,
        };
        // BulkRequestModifier.markItemAsFailed: failed in the ingest phase
        if let Some(e) = ingest_failures[i].take() {
            let mut failed = fail(&item, e);
            // DROPPED_OR_FAILED_ITEM_WITH_AUTO_GENERATED_ID
            failed.id = failed.id.or_else(|| Some("auto-generated".to_string()));
            outcomes.push(Some(failed));
            continue;
        }
        let read_only = |name: &str| {
            EsException::not_supported(format!("writing to index [{name}], which this node serves read-only, is not supported yet"))
        };
        let target = (|| -> Result<(Arc<IndexService>, Option<String>), EsException> {
            // TransportBulkAction.failRequestsWhenPrerequisiteActionFailed:
            // the lazy rollover of the data stream the item names failed
            if !creation_failures.iter().any(|(n, _)| n == &item.index) {
                // an index request's past time series index first (the
                // failure of its own timestamp, if that one failed)
                let index_request = !item.delete && item.update.is_none() && !item.write_to_failure_store;
                match past_index_failures.iter().find(|(n, _)| index_request && n == &item.index) {
                    Some((_, failed)) => {
                        let timestamp = crate::ts_routing::time_series_timestamp(&item.source).ok();
                        if let Some((_, e)) = failed.iter().find(|(t, _)| Some(*t) == timestamp) {
                            return Err(e.clone());
                        }
                    }
                    None => {
                        let rollover_failures =
                            if item.write_to_failure_store { &failure_store_rollover_failures } else { &rollover_failures };
                        if let Some((_, e)) = rollover_failures.iter().find(|(n, _)| n == &item.index) {
                            return Err(e.clone());
                        }
                    }
                }
            }
            // BulkOperation.addFailureIfRequiresAliasAndAliasIsMissing
            // (DeleteRequest.isRequireAlias() is false)
            if item.require_alias && !item.delete && !project().is_some_and(|p| p.has_alias(&item.index)) {
                return Err(index_not_found_because(
                    &item.index,
                    &format!("[require_alias] request flag is [true] and [{}] is not an alias", item.index),
                ));
            }
            // BulkOperation.addFailureIfRequiresDataStreamAndNoParentDataStream
            // (ProjectMetadata.indexIsADataStream of the name as requested),
            // after a failed creation has failed the item
            if item.requires_data_stream() && !project().is_some_and(|p| p.data_streams.contains_key(&item.index)) {
                if let Some((_, e)) = creation_failures.iter().find(|(n, _)| n == &item.index) {
                    return Err(e.clone());
                }
                return Err(EsException::new(
                    "resource_not_found_exception",
                    format!("[require_data_stream] request flag is [true] and [{}] is not a data stream", item.index),
                    404,
                ));
            }
            // resolveWriteIndexAbstraction resolves the name's date math
            match node.resolve(&target_name) {
                Some(Resolved::Managed(svc)) => {
                    // TransportBulkAction.requireSliceRoutingWhenEnabled,
                    // once BulkOperation resolved the target (an index it
                    // created included)
                    item_slice_requirement(&item, svc.mapping().slice_enabled)?;
                    if let Some(p) = project() {
                        prohibit_append_writes_in_backing_indices(&p, &item, &svc)?;
                    }
                    return Ok((svc, item.routing.clone()));
                }
                Some(Resolved::Static(_)) => return Err(read_only(&target_name)),
                None => {}
            }
            // an alias or a data stream: ConcreteIndices.resolveIfAbsent,
            // resolveWriteIndexRouting (of the name as requested, so not of
            // a date math alias), getConcreteWriteIndex
            if let Some(p) = project().filter(|p| p.has_abstraction(&target_name)) {
                const CREATE_ONLY: &str = "only write ops with an op_type of create are allowed in data streams";
                // a name a create already resolved fails validateWriteIndex,
                // without a cause; a fresh one fails resolveIfAbsent
                if !item.create && cached_data_streams.contains(&item.index) {
                    return Err(EsException::illegal_argument(CREATE_ONLY));
                }
                let excluded = |e: EsException| {
                    if e.metadata.iter().any(|(k, _)| k == "excluded_ds") {
                        EsException::illegal_argument(CREATE_ONLY).with_cause(e)
                    } else {
                        e
                    }
                };
                if item.create && (p.data_streams.contains_key(&target_name) || p.aliases.get(&target_name).is_some_and(|a| a.data_stream)) {
                    cached_data_streams.insert(item.index.clone());
                }
                item_slice_requirement(&item, p.write_index_meta(&target_name).is_some_and(|m| m.slice_enabled()))?;
                // TransportBulkAction.prohibitCustomRoutingOnDataStream, once
                // the abstraction resolved (which only a create does for a
                // data stream)
                if let Some(ds) = p.data_streams.get(&target_name).filter(|_| item.create) {
                    if item.routing.is_some() && !ds.allow_custom_routing {
                        return Err(EsException::illegal_argument(format!(
                            "index request targeting data stream [{}] specifies a custom routing but the [allow_custom_routing] setting was not enabled in the data stream's template.",
                            ds.name
                        )));
                    }
                }
                let write_index = if item.write_to_failure_store {
                    // IndexRequest.getConcreteWriteIndex: the failure store's
                    // write index
                    p.data_streams
                        .get(&target_name)
                        .and_then(|ds| ds.failure_indices.last().cloned())
                        .ok_or_else(|| EsException::index_not_found(&target_name))?
                } else {
                    match item.create {
                        true => crate::resolver::resolve_create_write_index(&p, &target_name, &item.source),
                        false => resolve_write_index(&p, &target_name, false),
                    }
                    .map_err(excluded)?
                };
                let routing = resolve_write_index_routing(&p, item.routing.clone(), &item.index)?;
                return match node.resolve(&write_index) {
                    Some(Resolved::Managed(svc)) => Ok((svc, routing)),
                    Some(Resolved::Static(_)) => Err(read_only(&write_index)),
                    None => Err(EsException::index_not_found(&write_index)),
                };
            }
            // deletes never auto-create their index
            if item.delete {
                return Err(EsException::index_not_found(&target_name));
            }
            match creation_failures.iter().find(|(n, _)| n == &item.index) {
                Some((_, e)) => Err(e.clone()),
                None => Err(missing_write_target(node, &item)),
            }
        })();
        let (svc, routing) = match target {
            Ok(t) => t,
            Err(e) => {
                if e.error_type == "timestamp_error" && !item.write_to_failure_store {
                    timestamp_failures.push((pos, item.clone()));
                }
                outcomes.push(Some(fail(&item, e)));
                continue;
            }
        };
        // BulkOperation.addFailureIfIndexIsClosed
        if svc.is_closed() {
            outcomes.push(Some(fail(&item, EsException::index_closed(svc.name(), svc.uuid()))));
            continue;
        }
        // BulkOperation routing: IndexRequest.preRoutingProcess ->
        // IndexRouting.preProcess (after the ingest phase)
        if !item.delete && item.id.as_deref() == Some("") {
            outcomes.push(Some(fail(&item, EsException::illegal_argument("if _id is specified it must not be empty"))));
            continue;
        }
        if let Some(msg) = unsupported_reason(&item) {
            outcomes.push(Some(fail(&item, EsException::not_supported(msg))));
            continue;
        }
        // DocWriteRequest.process and route: a time_series index's
        // IndexRouting.ExtractFromSource refuses updates and routing
        // values, routes an index request by the hash of its routing
        // fields (which postProcess makes its routing) and a delete by the
        // hash its id carries
        let routed = match item.update {
            Some(_) => svc.check_update_routing().map(|()| None),
            None => svc.check_document_routing(routing.as_deref()).and_then(|()| {
                if !svc.routing().is_extract_from_source() {
                    return Ok(None);
                }
                if item.delete {
                    return svc.id_shard(item.id.as_deref().unwrap_or_default(), None).map(|s| Some((s, RoutedBy::Id)));
                }
                let hash = match svc.tsid_dimensions() {
                    // ForIndexDimensions: the hash of the tsid
                    Some((dimensions, version)) => crate::ts_routing::tsid_routing_hash(&item.source, &dimensions, version)?,
                    None => crate::ts_routing::routing_hash(&item.source, &svc.routing_paths())?,
                };
                if svc.routing().id_with_routing_hash() {
                    // a logsdb index routed on its sort fields: postProcess
                    // names the document by a K-ordered id carrying the
                    // hash (autoGenerateTimeBasedId, over any id given)
                    return Ok(Some((svc.hash_shard(hash), RoutedBy::IdWithHash(hash))));
                }
                Ok(Some((svc.hash_shard(hash), RoutedBy::Routing(es_data::time_series::encode_routing_hash(hash)))))
            }),
        };
        let time_series_route = match routed {
            Ok(r) => r,
            Err(e) => {
                outcomes.push(Some(fail(&item, e)));
                continue;
            }
        };
        outcomes.push(None);
        // IndexRequest.autoGenerateId
        // the shard request answers for the concrete index, with the
        // routing an alias may have set; a failure of the whole shard
        // request names the index as requested (BulkItemRequest.index())
        let requested = std::mem::replace(&mut item.index, svc.name().to_string());
        item.routing = routing;
        let mut timestamp = UNSET_AUTO_GENERATED_TIMESTAMP;
        let shard = match time_series_route {
            // a time_series document is named by the _id its parse derives
            Some((shard, routed_by)) => {
                match routed_by {
                    RoutedBy::Routing(routing_hash) => item.routing = Some(routing_hash),
                    RoutedBy::IdWithHash(hash) => {
                        timestamp = now_millis().max(0);
                        item.id = Some(es_index::uuids::base64_k_ordered_uuid_with_hash(hash));
                    }
                    RoutedBy::Id => {}
                }
                shard
            }
            None => {
                if item.id.is_none() && !item.delete {
                    timestamp = now_millis().max(0);
                    // autoGenerateTimeBasedId in a logsdb index
                    item.id = Some(if svc.uses_time_based_ids() { base64_k_ordered_uuid() } else { base64_uuid() });
                }
                // indexShard / updateShard / deleteShard check a required
                // _routing (a partitioned index needs one anyway);
                // BulkOperation names the index as requested
                let id = item.id.as_deref().expect("assigned");
                let shard = svc
                    .check_routing_required(id, item.routing.as_deref())
                    .and_then(|()| svc.shard_for(id, item.routing.as_deref()));
                match shard {
                    Ok(shard) => shard,
                    Err(e) => {
                        outcomes[pos] = Some(ItemOutcome {
                            op: item.op_name(),
                            index: requested,
                            id: item.id.clone(),
                            routing: item.routing.clone(),
                            result: Err(e),
                            forced_refresh: false,
                            get: None,
                            executed_pipelines: None,
                            failure_store_used: false,
                            dropped: false,
                        });
                        continue;
                    }
                }
            }
        };
        match groups.iter_mut().find(|(s, id, _)| Arc::ptr_eq(s, &svc) && *id == shard) {
            Some((_, _, list)) => list.push((pos, item, timestamp, requested)),
            None => groups.push((svc, shard, vec![(pos, item, timestamp, requested)])),
        }
    }

    // TransportReplicationAction.ReroutePhase (TransportWriteAction checks
    // WRITE blocks): a blocked index fails the whole shard request. Then
    // ReplicationOperation.checkActiveShardCount, retried until the
    // request's timeout (a timeout of zero or less gives up at once): a
    // shard request short of active copies waits for replicas to start,
    // checked again every SHORT_COPIES_POLL. The shard requests run
    // concurrently in Elasticsearch: one wait covers them all.
    let check = || -> Vec<(Option<EsException>, Option<String>)> {
        groups
            .iter()
            .map(|(svc, shard, _)| match index_blocked_exception(BlockLevel::Write, svc.name(), &svc.blocks()) {
                Some(e) => (Some(e), None),
                // retryBecauseUnavailable: the primary has no active copy
                None if !svc.primary_active(*shard) => (None, Some("primary shard is not active".to_string())),
                None => (None, active_shard_count_failure(wait.count, svc, *shard)),
            })
            .collect()
    };
    let mut checks = check();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait.timeout_ms.max(0) as u64);
    while checks.iter().any(|(_, short)| short.is_some()) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(SHORT_COPIES_POLL.min(deadline - now));
        checks = check();
    }
    // BulkOperation.processFailure for a shard-level failure: a failure
    // store request is FAILED; an item that names a data stream
    // (getRedirectTargetCandidate, the name as requested) whose failure
    // store is enabled is redirected to it when the error allows
    // (shouldRedirectRequestToFailureStore), converted now and written in
    // the second round (USED once it is); a data stream without one is
    // NOT_ENABLED
    let mut redirect_project: Option<Option<crate::resolver::Project>> = None;
    // (item position, the failure document, the data stream)
    let mut redirects: Vec<(usize, WriteItem, String)> = Vec::new();
    let mut process_failure = |pos: usize, item: &WriteItem, requested: &str, e: EsException| -> EsException {
        if item.write_to_failure_store {
            return EsException { failure_store: Some(FAILED), ..e };
        }
        // DataStream.resolveDataStream: a data stream, or the parent data
        // stream of a data stream alias's write index
        let Some(p) = redirect_project.get_or_insert_with(|| project()) else {
            return e;
        };
        let ds = match p.data_streams.get(requested) {
            Some(ds) => ds,
            None => {
                let parent = p
                    .aliases
                    .get(requested)
                    .filter(|a| a.data_stream)
                    .and_then(|a| a.write_index.as_ref())
                    .and_then(|w| p.indices.get(w))
                    .and_then(|m| m.data_stream.as_ref())
                    .and_then(|d| p.data_streams.get(d));
                let Some(ds) = parent else {
                    return e;
                };
                ds
            }
        };
        if !failure_store_effectively_enabled(node, ds) {
            return EsException { failure_store: Some(NOT_ENABLED), ..e };
        }
        if !crate::failure_store_docs::redirectable(&e) {
            return e;
        }
        // the document as it reached the shard, under the name requested
        let mut document = item.clone();
        document.index = requested.to_string();
        match crate::failure_store_docs::failure_store_item(&document, requested, &ds.name, &e, crate::cached_time::absolute_time_in_millis()) {
            Ok(redirected) => {
                redirects.push((pos, redirected, ds.name.clone()));
                EsException { failure_store: Some(USED), ..e }
            }
            // addFailureStoreFailure
            Err(conversion) => EsException { failure_store: Some(FAILED), failure_store_cause: Some(Box::new(conversion)), ..e },
        }
    };
    // BulkOperation.groupRequestsByShards: a TimestampError goes through
    // processFailure (under the name as requested), before any shard
    // request runs
    for (pos, item) in timestamp_failures {
        if let Some(ItemOutcome { result: Err(e), .. }) = &mut outcomes[pos] {
            *e = process_failure(pos, &item, &item.index, e.clone());
        }
    }
    // Elasticsearch runs the shard requests concurrently; here they run
    // one after the other, in the order their first item came
    for ((svc, shard, list), (blocked, short)) in groups.into_iter().zip(checks) {
        // the shard request's primary stage on this node: its bytes once
        // the reroute phase passed the blocks (TransportWriteAction.
        // checkPrimaryLimits), then, with enough active copies, the memory
        // its operations may expand to (TransportShardBulkAction); both
        // held until it answers
        let mut _primary = None;
        let mut _expansion = None;
        let failure = blocked.or_else(|| {
            let items: Vec<&WriteItem> = list.iter().map(|(_, item, _, _)| item).collect();
            match crate::write_pressure::mark_primary_local(&items) {
                Err(e) => return Some(e),
                Ok(guard) => _primary = Some(guard),
            }
            if let Some(reason) = short {
                // the reroute phase retries a shard request short of active
                // copies once more when its timeout ends (or at once,
                // without one), and that attempt charges its primary stage
                // again
                if let Err(e) = crate::write_pressure::mark_primary_local(&items) {
                    return Some(e);
                }
                return Some(unavailable_shards(svc.name(), shard, &reason, wait, &list, refresh));
            }
            match crate::write_pressure::track_primary_expansion(&items, svc.is_system()) {
                Err(e) => Some(e),
                Ok(guard) => {
                    _expansion = Some(guard);
                    None
                }
            }
        });
        if let Some(e) = failure {
            for (pos, item, _, requested) in list {
                let e = process_failure(pos, &item, &requested, e.clone());
                outcomes[pos] = Some(ItemOutcome {
                    op: item.op_name(),
                    index: requested,
                    id: item.id,
                    routing: item.routing,
                    result: Err(e),
                    forced_refresh: false,
                    get: None,
                    executed_pipelines: None,
                    failure_store_used: false,
                    dropped: false,
                });
            }
            continue;
        }
        let items: Vec<(&WriteItem, i64)> = list.iter().map(|(_, item, timestamp, _)| (item, *timestamp)).collect();
        let ShardBulk { results, parsed_ids, forced, refresh_error, shards } = shard_bulk(node, &svc, shard, &items, refresh, None);
        let seq_no_disabled = svc.mapping().seq_no_disabled;
        for (((pos, item, _, requested), result), parsed_id) in list.into_iter().zip(results).zip(parsed_ids) {
            // Engine.IndexResult's id: the request's, else the one the
            // document's parse derived (a failure after the parse names it)
            let id = item.id.clone().or(parsed_id);
            let (result, get) = match (&refresh_error, result) {
                (Some(e), Ok(_)) => (Err(e.clone()), None),
                // BulkOperation.maybeRedactSequenceNumber: a successful
                // item of an index whose sequence numbers are disabled
                // answers DocWriteResponse.withoutSequenceNumber
                (_, Ok((mut w, get))) => {
                    if seq_no_disabled {
                        w.seq_no = UNASSIGNED_SEQ_NO;
                        w.primary_term = UNASSIGNED_PRIMARY_TERM;
                    }
                    (Ok((w, shards.clone())), get)
                }
                (_, Err(e)) => (Err(e), None),
            };
            let result = result.map_err(|e| process_failure(pos, &item, &requested, e));
            let failure_store_used = item.write_to_failure_store && result.is_ok();
            let executed_pipelines =
                (item.list_executed_pipelines && item.update.is_none() && !item.delete).then(|| item.executed_pipelines.clone());
            outcomes[pos] = Some(ItemOutcome {
                op: item.op_name(),
                index: item.index,
                id,
                routing: item.routing,
                result,
                forced_refresh: forced,
                get,
                executed_pipelines,
                failure_store_used,
                dropped: false,
            });
        }
    }
    if !redirects.is_empty() {
        redirect_failures(node, &mut outcomes, redirects, now, refresh, wait)?;
    }
    Ok(outcomes.into_iter().map(|o| o.expect("every item answered")).collect())
}

/// What a shard request's primary stage answers: each item's result (with
/// the GetResult an update fetched), the _id each operation's parse
/// derived, whether the refresh it asked for was forced, the failure of
/// that refresh (which fails the items written), and the copies the
/// operation replicated to.
pub(crate) struct ShardBulk {
    pub(crate) results: Vec<Result<(WriteResult, Option<String>), EsException>>,
    pub(crate) parsed_ids: Vec<Option<String>>,
    pub(crate) forced: bool,
    pub(crate) refresh_error: Option<EsException>,
    pub(crate) shards: ShardsInfo,
}

/// TransportShardBulkAction's primary stage for the items of one shard
/// request (each with the timestamp of its generated id): the items in
/// order, an update item translated against the shard as the items before
/// it left it, the shard's bulk statistics, the replication of the items
/// to the copies on other nodes, then PostWriteRefresh.
/// `split_summary` is the shard request's split shard count summary, when
/// it came over the transport protocol.
pub(crate) fn shard_bulk(
    node: &Node,
    svc: &Arc<IndexService>,
    shard: u32,
    items: &[(&WriteItem, i64)],
    refresh: RefreshPolicy,
    split_summary: Option<i32>,
) -> ShardBulk {
    let Some(indices) = node.indices.as_deref() else {
        let e = EsException::internal("a managed index without the indices service");
        return ShardBulk {
            results: items.iter().map(|_| Err(e.clone())).collect(),
            parsed_ids: vec![None; items.len()],
            forced: false,
            refresh_error: None,
            shards: ShardsInfo::primary_only(1 + svc.number_of_replicas()),
        };
    };
    let bulk_started = std::time::Instant::now();
    // TransportShardBulkAction: the items in order, an update item
    // translated against the shard as the items before it left it
    let mut results: Vec<Result<(WriteResult, Option<String>), EsException>> = Vec::with_capacity(items.len());
    // the _id each operation's parse derived (a time_series document's)
    let mut parsed_ids: Vec<Option<String>> = Vec::with_capacity(items.len());
    // the request each update item that wrote was translated to
    // (BulkPrimaryExecutionContext's requestToExecute), which its copies
    // on other nodes run
    let mut translated: Vec<Option<WriteItem>> = Vec::with_capacity(items.len());
    let mut batch: Vec<usize> = Vec::new();
    for i in 0..=items.len() {
        if i < items.len() && items[i].0.update.is_none() {
            batch.push(i);
            continue;
        }
        if !batch.is_empty() {
            let ops: Vec<WriteOp> = batch.iter().map(|&b| write_op(items[b].0, items[b].1)).collect();
            // replicated below
            let written = {
                let _replicated = es_index::shard::replicated_writes();
                indices.write_ops_with_ids(svc, shard, &ops)
            };
            match written {
                Ok(r) => {
                    for (result, id) in r {
                        results.push(result.map(|w| (w, None)));
                        parsed_ids.push(id);
                        translated.push(None);
                    }
                }
                Err(e) => {
                    results.extend(ops.iter().map(|_| Err(e.clone())));
                    parsed_ids.extend(ops.iter().map(|_| None));
                    translated.extend(ops.iter().map(|_| None));
                }
            }
            batch.clear();
        }
        if i < items.len() {
            let (result, request) = match execute_update(indices, svc, shard, items[i].0) {
                Ok((w, get, request)) => (Ok((w, get)), request),
                Err(e) => (Err(e), None),
            };
            results.push(result);
            parsed_ids.push(None);
            translated.push(request);
        }
    }
    if let Err(e) = indices.finish_shard_request(svc, shard) {
        for r in results.iter_mut() {
            *r = Err(e.clone());
        }
    }
    let shards = crate::write_replication::replicate_bulk(node, svc, shard, items, &translated, &results, refresh, split_summary);
    // ShardBulkStats.afterBulk: BulkShardRequest.totalSizeInBytes
    // counts index sources and update items' partial documents
    let size: usize = items
        .iter()
        .map(|(item, _)| match &item.update {
            Some(u) => u.doc_size_in_bytes(),
            None if item.delete => 0,
            None => item.source.len(),
        })
        .sum();
    if let Ok(m) = svc.shard_metrics(shard) {
        m.after_bulk(size as i64, bulk_started.elapsed());
    }
    // the last operation written (a noop writes none)
    let max_seq_no = results
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .filter(|(w, _)| w.result != DocResult::Noop)
        .map(|(w, _)| w.seq_no)
        .max();
    // PostWriteRefresh, on the shard of this shard request
    let forced = match refresh {
        RefreshPolicy::None => Ok(false),
        RefreshPolicy::Immediate => svc.refresh_shard(shard).map(|_| true),
        RefreshPolicy::WaitUntil => match max_seq_no {
            Some(s) => svc.wait_for_refresh(shard, s),
            None => Ok(false),
        },
    };
    let (forced, refresh_error) = match forced {
        Ok(f) => (f, None),
        Err(e) => (false, Some(e)),
    };
    crate::write_replication::maybe_sync_global_checkpoint(node, svc, shard);
    ShardBulk { results, parsed_ids, forced, refresh_error, shards }
}

/// BulkOperation.doRedirectFailures: the failure stores marked
/// rollover_on_write roll over first (LazyRolloverAction on
/// `<data stream>::failures`; one that fails fails its documents), then
/// the failure documents run as a second round of shard requests. A
/// document stored answers for the item; one that fails again leaves the
/// original failure, FAILED, with the second failure suppressed by it
/// (addFailureStoreFailure).
fn redirect_failures(
    node: &Node,
    outcomes: &mut [Option<ItemOutcome>],
    redirects: Vec<(usize, WriteItem, String)>,
    now: i64,
    refresh: RefreshPolicy,
    wait: &ActiveShardWait,
) -> Result<(), EsException> {
    let add_failure_store_failure = |outcome: &mut Option<ItemOutcome>, failure: EsException| {
        if let Some(ItemOutcome { result: Err(e), .. }) = outcome {
            e.failure_store = Some(FAILED);
            e.failure_store_cause = Some(Box::new(EsException { failure_store: None, ..failure }));
        }
    };
    let indices = node.indices_service()?;
    let mut names: Vec<&str> = Vec::new();
    for (_, _, ds) in &redirects {
        if !names.contains(&ds.as_str()) {
            names.push(ds);
        }
    }
    let mut rollover_failures: Vec<(String, EsException)> = Vec::new();
    for name in names {
        if let Err(e) =
            indices.lazy_rollover_failure_store(name, &crate::aliases::validate_alias_filter, &crate::resolver::resolve_date_math)
        {
            rollover_failures.push((name.to_string(), e));
        }
    }
    let mut positions = Vec::new();
    let mut round = Vec::new();
    for (pos, item, ds) in redirects {
        if let Some((_, e)) = rollover_failures.iter().find(|(n, _)| *n == ds) {
            add_failure_store_failure(&mut outcomes[pos], e.clone());
            continue;
        }
        positions.push(pos);
        round.push(item);
    }
    let failures = vec![None; round.len()];
    for (pos, outcome) in positions.into_iter().zip(write_items(node, round, failures, now, refresh, wait)?) {
        match outcome.result {
            Ok(_) => outcomes[pos] = Some(outcome),
            Err(e) => add_failure_store_failure(&mut outcomes[pos], e),
        }
    }
    Ok(())
}

/// The engine operation of an index, create or delete item.
fn write_op(item: &WriteItem, auto_generated_id_timestamp: i64) -> WriteOp<'_> {
    let id = item.id.as_deref();
    let if_seq_no = (item.if_seq_no != UNASSIGNED_SEQ_NO).then_some((item.if_seq_no, item.if_primary_term));
    let (version, version_type) = (item.version, item.version_type);
    if item.delete {
        WriteOp::Delete(DeleteOp {
            id: id.expect("a delete names its document"),
            routing: item.routing.as_deref(),
            if_seq_no,
            version,
            version_type,
        })
    } else {
        WriteOp::Index(IndexOp {
            id,
            source: &item.source,
            routing: item.routing.as_deref(),
            op_type: if item.create { OpType::Create } else { OpType::Index },
            if_seq_no,
            auto_generated_id_timestamp,
            templates: (!item.templates.is_empty()).then_some(&item.templates),
            version,
            version_type,
        })
    }
}

/// TransportShardBulkAction.executeBulkItemRequest for an update item:
/// UpdateHelper.prepare against the shard, the translated index request
/// run on it, again from the read while a version conflict leaves
/// retry_on_conflict retries (onComplete's resetForUpdateRetry); then
/// processUpdateResponse's get result, and the request that wrote (none
/// for a noop). A failure to translate fails the item. The write is
/// replicated with the shard request (as the request it was translated
/// to).
fn execute_update(
    indices: &es_index::indices::IndicesService,
    svc: &IndexService,
    shard: u32,
    item: &WriteItem,
) -> Result<(WriteResult, Option<String>, Option<WriteItem>), EsException> {
    let mut update = (**item.update.as_ref().expect("an update item")).clone();
    // the concrete index and the routing as BulkOperation resolved them
    update.index = item.index.clone();
    update.routing = item.routing.clone();
    update.routing_from_slice = item.routing_from_slice;
    let mut retries = 0;
    loop {
        match prepare(&update, svc)? {
            Prepared::Noop { version, seq_no, primary_term, get } => {
                svc.shard_metrics(shard)?.noop_update();
                return Ok((WriteResult { id: update.id.clone(), version, seq_no, primary_term, result: DocResult::Noop }, get, None));
            }
            Prepared::Index(translated) => {
                let op = write_op(&translated, UNSET_AUTO_GENERATED_TIMESTAMP);
                let result = {
                    let _replicated = es_index::shard::replicated_writes();
                    indices.write_ops(svc, shard, std::slice::from_ref(&op))?.pop().expect("one operation")
                };
                match result {
                    Err(e) if e.error_type == "version_conflict_engine_exception" && retries < update.retry_on_conflict => {
                        retries += 1;
                    }
                    Err(e) => return Err(e),
                    Ok(w) => {
                        let get = get_result(&update, w.seq_no, w.primary_term, &translated.source, &translated.source)?;
                        return Ok((w, get, Some(translated)));
                    }
                }
            }
            Prepared::Delete { item: translated, source } => {
                let op = write_op(&translated, UNSET_AUTO_GENERATED_TIMESTAMP);
                let result = {
                    let _replicated = es_index::shard::replicated_writes();
                    indices.write_ops(svc, shard, std::slice::from_ref(&op))?.pop().expect("one operation")
                };
                match result {
                    Err(e) if e.error_type == "version_conflict_engine_exception" && retries < update.retry_on_conflict => {
                        retries += 1;
                    }
                    Err(e) => return Err(e),
                    Ok(w) => {
                        let get = crate::update::get_result_of(&update, w.seq_no, w.primary_term, None, &source)?;
                        return Ok((w, get, Some(translated)));
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------- index API

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IndexHandler {
    /// PUT|POST /{index}/_doc/{id}
    Index,
    /// PUT|POST /{index}/_create/{id}
    Create,
    /// POST /{index}/_doc
    AutoId,
}

/// RestIndexAction.prepareRequest (+ the transport action's validation and
/// execution).
pub fn index_document(node: &Node, req: &RestRequest, handler: IndexHandler) -> Result<Response, EsException> {
    match handler {
        IndexHandler::Create => {
            if let Some(op) = req.param("op_type") {
                if op.to_lowercase() != "create" {
                    return Err(EsException::illegal_argument(format!("opType must be 'create', found: [{op}]")));
                }
            }
        }
        IndexHandler::AutoId | IndexHandler::Index => {}
    }
    let source = req.required_content()?.to_vec();
    let index = req.param("index").unwrap_or_default();
    // the create and auto-id handlers put op_type in the parameters first
    let mut params_used: Vec<String> = req.param_order().to_vec();
    if handler != IndexHandler::Index && !params_used.iter().any(|p| p == "op_type") {
        params_used.push("op_type".to_string());
    }
    crate::streams::validate_index_params(node, &index, &params_used)?;
    let mut item = WriteItem::new(index);
    item.id = req.param("id");
    (item.routing, item.routing_from_slice) = parse_routing_or_slice(req)?;
    item.pipeline = req.param("pipeline");
    item.source = source;
    let (timeout_ms, timeout) = request_timeout(req)?;
    let refresh = parse_refresh(req.param("refresh"))?;
    item.version = parse_version(req)?;
    if let Some(vt) = req.param("version_type") {
        item.version_type = VersionType::from_string(&vt)?;
    }
    item.if_seq_no = check_if_seq_no(req.param_as_long("if_seq_no", UNASSIGNED_SEQ_NO)?)?;
    item.if_primary_term = check_if_primary_term(req.param_as_long("if_primary_term", UNASSIGNED_PRIMARY_TERM)?)?;
    item.require_alias = req.param_as_bool("require_alias", false)?;
    item.require_data_stream = req.param_as_bool("require_data_stream", false)?;
    let include_source_on_error = req.param_as_bool("include_source_on_error", true)?;
    let op_type = match handler {
        IndexHandler::Create => Some("create".to_string()),
        IndexHandler::AutoId => Some(req.param("op_type").unwrap_or_else(|| "create".into())),
        IndexHandler::Index => req.param("op_type"),
    };
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    if let Some(op) = op_type {
        match op.to_lowercase().as_str() {
            "create" => item.create = true,
            "index" => item.create = false,
            _ => return Err(EsException::illegal_argument(format!("opType must be 'create' or 'index', found: [{op}]"))),
        }
    }
    req.finish_prepare()?;

    // TransportAction.execute: request validation
    let errors = item.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    if !include_source_on_error {
        return Err(EsException::not_supported("[include_source_on_error=false] is not supported yet"));
    }
    let wait = ActiveShardWait { count: wait_for, timeout_ms, timeout };
    let mut outcome = execute_writes(node, vec![item], refresh, &wait, crate::write_pressure::CoordinatingCharge::Request)?;
    let outcome = outcome.pop().expect("one item");
    match &outcome.result {
        Err(e) => Err(e.clone()),
        Ok((r, total)) => {
            let status = r.result.status();
            let mut resp = Response::json(status, format!("{{{}}}", outcome.response_fields(r, total)));
            if status == 201 {
                let mut location = format!(
                    "/{}/_doc/{}",
                    url_encode(&outcome.index),
                    url_encode(outcome.id.as_deref().unwrap_or(""))
                );
                if let Some(r) = &outcome.routing {
                    location.push_str(&format!("?routing={}", url_encode(&r)));
                }
                resp.headers.push(("Location".into(), location));
            }
            Ok(resp)
        }
    }
}

// ------------------------------------------------------------ delete API

/// RestDeleteAction.prepareRequest (+ the transport action's validation and
/// execution).
pub fn delete_document(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let (routing, routing_from_slice) = parse_routing_or_slice(req)?;
    let mut item = WriteItem::new(req.param("index").unwrap_or_default());
    item.delete = true;
    item.id = req.param("id");
    item.routing = routing;
    item.routing_from_slice = routing_from_slice;
    let (timeout_ms, timeout) = request_timeout(req)?;
    let refresh = parse_refresh(req.param("refresh"))?;
    item.version = parse_version(req)?;
    if let Some(vt) = req.param("version_type") {
        item.version_type = VersionType::from_string(&vt)?;
    }
    item.if_seq_no = check_if_seq_no(req.param_as_long("if_seq_no", UNASSIGNED_SEQ_NO)?)?;
    item.if_primary_term = check_if_primary_term(req.param_as_long("if_primary_term", UNASSIGNED_PRIMARY_TERM)?)?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    req.finish_prepare()?;

    let errors = item.validate();
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let wait = ActiveShardWait { count: wait_for, timeout_ms, timeout };
    let mut outcome = execute_writes(node, vec![item], refresh, &wait, crate::write_pressure::CoordinatingCharge::Request)?;
    let outcome = outcome.pop().expect("one item");
    match &outcome.result {
        Err(e) => Err(e.clone()),
        Ok((r, total)) => Ok(Response::json(r.result.status(), format!("{{{}}}", outcome.response_fields(r, total)))),
    }
}

// --------------------------------------------------------------- get API

/// RestGetAction.prepareRequest + TransportGetAction on the shard.
pub fn get_document(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let (routing, routing_from_slice) = parse_routing_or_slice(req)?;
    let index = req.param("index").unwrap_or_default();
    let id = req.param("id").unwrap_or_default();
    let refresh = req.param_as_bool("refresh", false)?;
    let preference = req.param("preference");
    let realtime = req.param_as_bool("realtime", true)?;
    if req.param("fields").is_some() {
        return Err(EsException::illegal_argument(
            "the parameter [fields] is no longer supported, please use [stored_fields] to retrieve stored fields or [_source] to load the field from _source",
        ));
    }
    // RestGetAction: Strings.splitStringByCommaToArray (an empty value
    // names no field, yet is a list)
    let stored_fields = req.param("stored_fields").map(|s| crate::indices_options::split_string_by_comma(&s));
    let version = parse_version(req)?;
    let version_type = match req.param("version_type") {
        Some(v) => VersionType::from_string(&v)?,
        None => VersionType::Internal,
    };
    let fetch = FetchSourceContext::parse_from_rest_request(req)?;
    let force_synthetic = req.param_as_bool("force_synthetic_source", false)?;
    req.finish_prepare()?;
    // GetRequest.validate
    let mut errors = Vec::new();
    if id.is_empty() {
        errors.push("id is missing".to_string());
    }
    if !version_type.validate_version_for_reads(version) {
        errors.push(format!("illegal version value [{version}] for version type [{}]", version_type.name()));
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }

    let unsupported = if preference.as_deref().is_some_and(|p| p.starts_with('_')) {
        Some("[preference] values starting with '_' are not supported yet")
    } else {
        None
    };
    if let Some(msg) = unsupported {
        return Err(EsException::not_supported(msg));
    }
    let (svc, routing) = resolve_get_target(node, &index, routing)?;
    // TransportGetAction.requireSliceRoutingWhenEnabled
    require_slice_routing(&svc, routing_from_slice, routing.as_deref(), "get request", &index)?;
    let index = svc.name().to_string();
    let fetch = crate::fetch_doc_fields::get_fetch_source(fetch.as_ref(), stored_fields.as_deref());
    let request = crate::synthetic_vectors::source_request(&svc.mapping(), fetch.as_ref(), force_synthetic);
    let found = shard_get_with_source(
        &svc,
        &id,
        routing.as_deref(),
        realtime,
        refresh,
        version,
        version_type,
        stored_fields.is_some(),
        &request,
    )?;
    let fields = match &found {
        Some(g) => Some(crate::fetch_doc_fields::get_fields(
            &svc.mapping(),
            stored_fields.as_deref(),
            fetch.as_ref().is_none_or(|f| f.fetch),
            &g.stored,
            g.routing.as_deref(),
            g.slice.as_deref(),
            &g.ignored,
        )?),
        None => None,
    };
    let source = match &found {
        Some(g) => {
            let raw = fetch.as_ref().is_none_or(|f| f.fetch && !f.has_filter());
            let has_source = svc.mapping().source_enabled() && !g.source.is_empty();
            if raw && has_source && !detected_as_json(&g.source) {
                // GetResult.toXContent's writeRawField fails with the
                // response object open
                let mut e = not_x_content();
                e.suppressed.push(
                    EsException::java("illegal_state_exception", "Failed to close the XContentBuilder")
                        .with_cause(EsException::java("i_o_exception", "Unclosed object or array found")),
                );
                return Err(e);
            }
            crate::synthetic_vectors::get_source(&svc.mapping(), g, fetch.as_ref())?
        }
        None => None,
    };
    let status = if found.is_some() { 200 } else { 404 };
    let body = get_result_xcontent(&index, &id, found.as_ref(), source.as_deref(), fields.as_ref());
    Ok(Response::json(status, if head { String::new() } else { body }))
}

/// TransportSingleShardAction's concreteSingleIndex (GetRequest's indices
/// options), then TransportGetAction.resolveRequest's resolveIndexRouting
/// and checkRequestBlock (READ): the index service a get by id reads and
/// the routing it reads with. A closed index fails later, as the resolver
/// would have failed it, never on its closed block.
/// SliceIndexing.validateSliceRoutingRequirement against the index `svc`
/// serves, when the slice_indexing feature flag is on: `request` names the
/// request, `target` the index as the request gives it.
pub(crate) fn require_slice_routing(
    svc: &IndexService,
    routing_from_slice: bool,
    routing: Option<&str>,
    request: &str,
    target: &str,
) -> Result<(), EsException> {
    if !es_data::feature_flags::slice_indexing() {
        return Ok(());
    }
    es_data::slice::validate_slice_routing_requirement(svc.mapping().slice_enabled, routing_from_slice, routing, request, target)
        .map_err(EsException::illegal_argument)
}

pub(crate) fn resolve_get_target(node: &Node, index: &str, routing: Option<String>) -> Result<(Arc<IndexService>, Option<String>), EsException> {
    let (svc, routing) = resolve_get_index(node, index, routing)?;
    read_block(&svc)?;
    Ok((svc, routing))
}

/// TransportSingleShardAction.checkRequestBlock: the READ blocks of an
/// open index (a closed one is refused by its resolution or its shard).
pub(crate) fn read_block(svc: &IndexService) -> Result<(), EsException> {
    match svc.is_closed() {
        true => Ok(()),
        false => index_blocked_exception(BlockLevel::Read, svc.name(), &svc.blocks()).map_or(Ok(()), Err),
    }
}

pub(crate) fn resolve_get_index(node: &Node, index: &str, routing: Option<String>) -> Result<(Arc<IndexService>, Option<String>), EsException> {
    let read_only = |name: &str| {
        EsException::not_supported(format!("get by id on index [{name}], which this node serves read-only, is not supported yet"))
    };
    match node.resolve(index) {
        Some(Resolved::Managed(svc)) => Ok((svc, routing)),
        Some(Resolved::Static(_)) => Err(read_only(index)),
        None => {
            let Ok(project) = Project::from_node(node) else {
                return Err(EsException::index_not_found(index));
            };
            let concrete = concrete_index_names(
                &project,
                IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED,
                false,
                &[index.to_string()],
            )?;
            let [name] = concrete.as_slice() else {
                return Err(EsException::illegal_argument(
                    "unable to return a single index as the index and options provided got resolved to multiple indices",
                ));
            };
            let routing = resolve_index_routing(&project, routing, index)?;
            match node.resolve(name) {
                Some(Resolved::Managed(svc)) => Ok((svc, routing)),
                Some(Resolved::Static(_)) => Err(read_only(name)),
                None => Err(EsException::index_not_found(name)),
            }
        }
    }
}

/// How IndexRouting.ExtractFromSource routed a write: by the hash its id
/// carries (a delete), by a routing hash it sets as the routing
/// (time_series), or by a K-ordered id it generates around the hash
/// (logsdb routed on its sort fields).
enum RoutedBy {
    Id,
    Routing(String),
    IdWithHash(i32),
}

/// The shard-level get (ShardGetService.get through the engine): the
/// document IndexRouting.getShard routes the id to, realtime from the
/// version map or from the last refreshed searcher (refreshed first when
/// asked to); a found document of another version than the requested one
/// is a conflict (InternalEngine.get / Engine.getFromSearcher).
#[allow(clippy::too_many_arguments)]
pub(crate) fn shard_get(
    svc: &IndexService,
    id: &str,
    routing: Option<&str>,
    realtime: bool,
    refresh: bool,
    version: i64,
    version_type: VersionType,
    stored_fields: bool,
) -> Result<Option<es_index::engine::GetResult>, EsException> {
    let request = es_index::engine::SourceRequest::default();
    shard_get_with_source(svc, id, routing, realtime, refresh, version, version_type, stored_fields, &request)
}

/// ShardGetService.get, the source rebuilt by the mapping's synthetic
/// loader when `force_synthetic` (GetRequest.forceSyntheticSource).
#[allow(clippy::too_many_arguments)]
pub(crate) fn shard_get_with_source(
    svc: &IndexService,
    id: &str,
    routing: Option<&str>,
    realtime: bool,
    refresh: bool,
    version: i64,
    version_type: VersionType,
    stored_fields: bool,
    source: &es_index::engine::SourceRequest,
) -> Result<Option<es_index::engine::GetResult>, EsException> {
    // IndexRouting.getShard: a time_series index's ExtractFromSource takes
    // the routing hash the id carries
    let shard_id = svc.id_shard(id, routing)?;
    if !svc.primary_active(shard_id) {
        // TransportSingleShardAction: no copy of the shard to send the get
        // to (GetRequest.toString)
        return Err(EsException::new(
            "no_shard_available_action_exception",
            format!("No shard available for [get [{}][{id}]: routing [{}]]", svc.name(), routing.unwrap_or("null")),
            503,
        ));
    }
    if refresh && !realtime {
        svc.refresh_shard(shard_id)?;
    }
    let mut shard = svc.shard(shard_id)?;
    // ShardGetService.doGet: a get that fails (a version conflict) counts
    // only while it runs
    let metrics = shard.engine.metrics().clone();
    metrics.get.current.inc(1);
    let started = std::time::Instant::now();
    // the document's uid (id and slice in a slice-enabled index)
    let key = shard.engine.uid_key(id, routing).map_err(|e| EsException::from_engine(e, svc.name(), svc.uuid(), shard_id))?;
    let found = if realtime {
        shard.engine.get_with_source(&key, stored_fields, source)
    } else {
        shard.engine.get_from_searcher_with_source(&key, source)
    };
    let searched = shard.engine.doc_count(es_index::engine::Scope::Internal) > 0;
    drop(shard);
    if let Ok(found) = &found {
        crate::field_usage::shard_get(svc.shard_metrics(shard_id).ok(), searched, found.as_ref(), stored_fields);
    }
    let mut found = found.map_err(|e| EsException::from_engine(e, svc.name(), svc.uuid(), shard_id));
    // Engine.getFromSearcher: no sequence number is loaded where they are
    // disabled
    if svc.mapping().seq_no_disabled {
        if let Ok(Some(g)) = &mut found {
            g.seq_no = UNASSIGNED_SEQ_NO;
            g.primary_term = UNASSIGNED_PRIMARY_TERM;
        }
    }
    // the engine checks a document it found
    let checked = found.and_then(|found| match &found {
        Some(g) if version_type.is_version_conflict_for_reads(g.version, version) => {
            let reason = format!("[{id}]: version conflict, {}", version_type.explain_conflict_for_reads(g.version, version));
            Err(EsException::from_engine(EngineError::VersionConflict { reason }, svc.name(), svc.uuid(), shard_id))
        }
        _ => Ok(found),
    });
    if let Ok(found) = &checked {
        metrics.get_done(started, found.is_some());
    }
    metrics.get.current.dec(1);
    checked
}

/// What a shard's get returns: the document, its source as fetched (None:
/// not fetched) and the fields of a found document.
pub(crate) type ShardGot = (Option<es_index::engine::GetResult>, Option<Vec<u8>>, Option<crate::fetch_doc_fields::GetFields>);

/// ShardGetService.get with its fetch (innerGetFetch): the document, the
/// source as the fetch source context (normalizeFetchSourceContent) asks
/// for it, and the requested stored fields with the metadata fields.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shard_get_fetch(
    svc: &IndexService,
    id: &str,
    routing: Option<&str>,
    realtime: bool,
    refresh: bool,
    version: i64,
    version_type: VersionType,
    stored: Option<&[String]>,
    fetch_source: Option<&FetchSourceContext>,
    force_synthetic: bool,
) -> Result<ShardGot, EsException> {
    let fetch = crate::fetch_doc_fields::get_fetch_source(fetch_source, stored);
    let request = crate::synthetic_vectors::source_request(&svc.mapping(), fetch.as_ref(), force_synthetic);
    let found = shard_get_with_source(svc, id, routing, realtime, refresh, version, version_type, stored.is_some(), &request)?;
    let fields = match &found {
        Some(g) => Some(crate::fetch_doc_fields::get_fields(
            &svc.mapping(),
            stored,
            fetch.as_ref().is_none_or(|f| f.fetch),
            &g.stored,
            g.routing.as_deref(),
            g.slice.as_deref(),
            &g.ignored,
        )?),
        None => None,
    };
    let source = match &found {
        Some(g) => crate::synthetic_vectors::get_source(&svc.mapping(), g, fetch.as_ref())?,
        None => None,
    };
    Ok((found, source, fields))
}

/// GetResult.toXContent; `source` is the source fetched (None: not
/// fetched); `fields` the fields of the result (without, the metadata is
/// the document's _routing).
pub(crate) fn get_result_xcontent(
    index: &str,
    id: &str,
    found: Option<&es_index::engine::GetResult>,
    source: Option<&[u8]>,
    fields: Option<&crate::fetch_doc_fields::GetFields>,
) -> String {
    let Some(g) = found else {
        return format!(r#"{{"_index":{},"_id":{},"found":false}}"#, string(index), string(id));
    };
    let embedded = get_result_embedded(g, source, fields);
    format!(r#"{{"_index":{},"_id":{},"_version":{},{}"#, string(index), string(id), g.version, &embedded[1..])
}

/// GetResult.toXContentEmbedded of a found document: its sequence
/// number, metadata fields, source and fields.
pub(crate) fn get_result_embedded(
    g: &es_index::engine::GetResult,
    source: Option<&[u8]>,
    fields: Option<&crate::fetch_doc_fields::GetFields>,
) -> String {
    // seqNo may not be assigned (read without it)
    let mut b = if g.seq_no != UNASSIGNED_SEQ_NO {
        format!(r#"{{"_seq_no":{},"_primary_term":{}"#, g.seq_no, g.primary_term)
    } else {
        "{".to_string()
    };
    match fields {
        // _ignored as its values, the others as their first value
        Some(f) => {
            for m in &f.meta {
                let mut values: Vec<String> = m
                    .values
                    .iter()
                    .map(|v| {
                        let mut s = String::new();
                        crate::fetch_fields::write_fetched(v, &mut s);
                        s
                    })
                    .collect();
                let value = match m.name.as_str() {
                    "_ignored" => format!("[{}]", values.join(",")),
                    _ if values.is_empty() => "null".to_string(),
                    _ => values.swap_remove(0),
                };
                b.push_str(&format!(",{}:{value}", string(&m.name)));
            }
        }
        None => {
            if let Some(r) = &g.routing {
                b.push_str(&format!(r#","_routing":{}"#, string(r)));
            }
            if let Some(s) = &g.slice {
                b.push_str(&format!(r#","_slice":{}"#, string(s)));
            }
        }
    }
    b.push_str(r#","found":true"#);
    if let Some(source) = source {
        b.push_str(r#","_source":"#);
        b.push_str(&String::from_utf8_lossy(source));
    }
    if let Some(f) = fields {
        crate::fetch_fields::render(&f.doc, &mut b);
    }
    b.push('}');
    // without a sequence number the first field opens the object
    if b.starts_with("{,") {
        b.remove(1);
    }
    b
}

/// RestGetSourceAction: GET|HEAD /{index}/_source/{id}, the document's
/// source as the response body.
pub fn get_source(node: &Node, req: &RestRequest, head: bool) -> Result<Response, EsException> {
    let index = req.param("index").unwrap_or_default();
    let id = req.param("id").unwrap_or_default();
    let refresh = req.param_as_bool("refresh", false)?;
    let routing = req.param("routing");
    let preference = req.param("preference");
    let realtime = req.param_as_bool("realtime", true)?;
    let fetch = FetchSourceContext::parse_from_rest_request(req)?;
    req.finish_prepare()?;
    if fetch.as_ref().is_some_and(|f| !f.fetch) {
        return Err(EsException::validation(&["fetching source can not be disabled".to_string()]));
    }
    // GetRequest.validate: the route holds an id
    if preference.as_deref().is_some_and(|p| p.starts_with('_')) {
        return Err(EsException::not_supported("[preference] values starting with '_' are not supported yet"));
    }
    let (svc, routing) = resolve_get_target(node, &index, routing)?;
    let index = svc.name().to_string();
    let request = crate::synthetic_vectors::source_request(&svc.mapping(), fetch.as_ref(), false);
    let found =
        shard_get_with_source(&svc, &id, routing.as_deref(), realtime, refresh, -3, VersionType::Internal, false, &request)?;
    let source = match &found {
        Some(g) => crate::synthetic_vectors::get_source(&svc.mapping(), g, fetch.as_ref())?.unwrap_or_default(),
        None => Vec::new(),
    };
    // RestGetSourceResponseListener.checkResource
    if found.is_none() {
        return Err(EsException::new("resource_not_found_exception", format!("Document not found [{index}]/[{id}]"), 404));
    }
    if source.is_empty() {
        return Err(EsException::new("resource_not_found_exception", format!("Source not found [{index}]/[{id}]"), 404));
    }
    // RestGetSourceAction writes the source with an unfiltered builder
    let body = if head { String::new() } else { String::from_utf8_lossy(&source).into_owned() };
    Ok(Response { unfiltered: true, ..Response::json(200, body) })
}

// -------------------------------------------------------------- bulk API

/// XContentParser.longValue (coercing)
pub(crate) fn long_value(v: &JVal) -> Result<i64, EsException> {
    match v {
        JVal::Num { raw, is_int: true } => {
            raw.parse::<i64>().map_err(|_| EsException::illegal_argument(format!("Numeric value ({raw}) out of range of long")))
        }
        JVal::Num { raw, .. } => Ok(raw.parse::<f64>().unwrap_or(0.0) as i64),
        JVal::Str(s) => string_long_value(s).map_err(EsException::from),
        other => Err(EsException::illegal_argument(format!(
            "Current token ({}) not numeric, can not use numeric value accessors",
            other.token_name()
        ))),
    }
}

/// A failure of Jackson's numeric accessors on an action line's value:
/// ES wraps it in an x_content_parse_exception located after the token.
/// The message leaves out Jackson's `at [Source: ...]` suffix
/// (DIVERGENCES D-0001).
fn jackson_numeric_error(v: &JNode, kind: &str, message: String) -> EsException {
    let width = match &v.val {
        JVal::Num { raw, .. } => raw.chars().count(),
        JVal::Bool(true) => 4,
        JVal::Bool(false) => 5,
        _ => 0,
    };
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", v.line, v.column + width))
        .with_cause(EsException::java(kind, message))
}

/// Jackson's "Current token (VALUE_TRUE) not numeric" for a boolean.
pub(crate) fn not_numeric(v: &JNode) -> EsException {
    let token = if matches!(v.val, JVal::Bool(true)) { "VALUE_TRUE" } else { "VALUE_FALSE" };
    jackson_numeric_error(v, "json_parse_exception", format!("Current token ({token}) not numeric, can not use numeric value accessors"))
}

/// XContentParser.longValue (coercing) on an action line's value: a string
/// through Numbers.toLong, a number through Jackson's getLongValue (a
/// float truncated).
fn action_long_value(v: &JNode) -> Result<i64, EsException> {
    let out_of_range =
        |raw: &str| format!("Numeric value ({raw}) out of range of long (-9223372036854775808 - 9223372036854775807)");
    match &v.val {
        JVal::Num { raw, is_int: true } => {
            raw.parse::<i64>().map_err(|_| jackson_numeric_error(v, "input_coercion_exception", out_of_range(raw)))
        }
        JVal::Num { raw, .. } => {
            let d: f64 = raw.parse().unwrap_or(0.0);
            if d < i64::MIN as f64 || d > i64::MAX as f64 {
                return Err(jackson_numeric_error(v, "input_coercion_exception", out_of_range(raw)));
            }
            Ok(d as i64)
        }
        JVal::Bool(_) => Err(not_numeric(v)),
        other => long_value(other),
    }
}

/// XContentParser.intValue (coercing): a string through
/// AbstractXContentParser.parseInt (Double.parseDouble, range-checked,
/// truncated), a number through Jackson's getIntValue.
pub(crate) fn int_value(v: &JNode) -> Result<i32, EsException> {
    match &v.val {
        JVal::Str(s) => {
            let d = java_parse_double(s)?;
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(EsException::illegal_argument(format!("Value [{s}] is out of range for an integer")));
            }
            Ok(d as i32)
        }
        JVal::Num { raw, is_int } => {
            let in_range = if *is_int {
                raw.parse::<i64>().ok().and_then(|n| i32::try_from(n).ok())
            } else {
                let d = raw.parse::<f64>().unwrap_or(f64::NAN);
                (d >= i32::MIN as f64 && d <= i32::MAX as f64).then_some(d as i32)
            };
            in_range.ok_or_else(|| {
                jackson_numeric_error(
                    v,
                    "input_coercion_exception",
                    format!("Numeric value ({raw}) out of range of int ({} - {})", i32::MIN, i32::MAX),
                )
            })
        }
        JVal::Bool(_) => Err(not_numeric(v)),
        other => long_value(other).map(|n| n as i32),
    }
}

/// Double.parseDouble over decimal literals (surrounding whitespace
/// trimmed, an f/d suffix allowed, NaN and Infinity); a failure is its
/// NumberFormatException.
fn java_parse_double(s: &str) -> Result<f64, EsException> {
    let t = s.trim_matches(|c: char| c <= ' ');
    if t.is_empty() {
        return Err(EsException::java("number_format_exception", "empty String"));
    }
    let body = t.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(t);
    let unsigned = body.strip_prefix(['+', '-']).unwrap_or(body);
    let parsed = match unsigned {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(if body.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY }),
        u if !u.is_empty() && u.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) => {
            body.parse().ok()
        }
        _ => None,
    };
    parsed.ok_or_else(|| EsException::java("number_format_exception", format!("For input string: \"{s}\"")))
}

/// XContentParser.booleanValue (strings "true"/"false" accepted)
pub(crate) fn bool_value(v: &JVal) -> Result<bool, EsException> {
    match v {
        JVal::Bool(b) => Ok(*b),
        JVal::Str(s) => parse_boolean(s),
        other => Err(EsException::illegal_argument(format!(
            "Failed to parse value [{}] as only [true] or [false] are allowed.",
            other.text().unwrap_or_default()
        ))),
    }
}

struct BulkDefaults {
    index: Option<String>,
    routing: Option<String>,
    /// the default routing is the request's `_slice`
    routing_from_slice: bool,
    pipeline: Option<String>,
    require_alias: bool,
    require_data_stream: bool,
    list_executed_pipelines: bool,
    /// the REST `_source*` parameters (currentFetchSourceContext's reset)
    fetch: Option<FetchSourceContext>,
    /// a request of REST API version 8, whose malformed action lines are
    /// accepted with a deprecation warning
    v8: bool,
}

/// BulkRequestParser.STRICT_ACTION_PARSING_WARNING_KEY's messages
const UNCLOSED_ACTION_WARNING: &str =
    "A bulk action wasn't closed properly with the closing brace. Malformed objects are currently accepted but will be rejected in a future version.";
const MULTIPLE_KEYS_WARNING: &str =
    "A bulk action object contained multiple keys. Additional keys are currently ignored but will be rejected in a future version.";
const TRAILING_DATA_WARNING: &str =
    "A bulk action contained trailing data after the closing brace. This is currently ignored but will be rejected in a future version.";

/// FetchSourceContext.fromXContent on an action line's `_source`: a
/// ParsingException is not an IllegalArgumentException, so
/// RestBulkAction.parseFailureException wraps it.
fn action_line_fetch(v: &JNode) -> Result<FetchSourceContext, EsException> {
    FetchSourceContext::from_xcontent_located(v).map_err(|(e, _)| {
        if e.error_type == "parsing_exception" {
            EsException::new("parse_exception", "could not parse bulk request body", 400).with_cause(e)
        } else {
            e
        }
    })
}

fn malformed(line: usize, what: String) -> EsException {
    EsException::illegal_argument(format!("Malformed action/metadata line [{line}], {what}"))
}

/// BulkRequestParser.parseActionLine for one line; None for a blank line.
/// An update item's request carries the line's FetchSourceContext, which
/// its body line then overrides the body's `_source` with.
/// The checks a streaming parser's nextToken makes on the first byte of
/// what follows a root value at `at` (a further root value is a token);
/// the messages are Jackson's main messages.
fn trailing_token(bytes: &[u8], at: usize) -> Result<(), es_data::json::JsonError> {
    let fail = |message: String| Err(es_data::json::JsonError { message, line: 1, column: at + 1, at_end: false });
    let rest = &bytes[at..];
    match rest[0] {
        b'}' => fail("Unexpected close marker '}': no open Object to close".into()),
        b']' => fail("Unexpected close marker ']': no open Array to close".into()),
        b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' => Ok(()),
        _ if [&b"true"[..], b"false", b"null"].iter().any(|literal| rest.starts_with(literal)) => Ok(()),
        c @ (b',' | b':') => fail(format!("Unexpected character ('{}' (code {c})): expected a value", c as char)),
        _ => {
            let token: String = String::from_utf8_lossy(rest)
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            let token = if token.is_empty() { String::from_utf8_lossy(&rest[..1]).into_owned() } else { token };
            fail(format!(
                "Unrecognized token '{token}': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')"
            ))
        }
    }
}

fn parse_action_line(bytes: &[u8], line: usize, d: &BulkDefaults) -> Result<Option<WriteItem>, EsException> {
    if bytes.iter().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
        return Ok(None);
    }
    // An XContentParseException is an IllegalArgumentException, which
    // RestBulkAction.parseFailureException passes through unwrapped.
    // Version 8 reads an action whose object ends with the line (its last
    // brace missing) as closed: this parses the line with the brace put
    // back, which needs the rest of the line to be whole JSON (Elasticsearch
    // stops reading after the action's object)
    let mut unclosed = false;
    let (root, end) = match parse_prefix(bytes) {
        Ok(parsed) => parsed,
        Err(e) if d.v8 => {
            let mut closed = bytes.to_vec();
            closed.push(b'}');
            match parse_prefix(&closed) {
                Ok((root, end)) if end == closed.len() => {
                    unclosed = true;
                    (root, end)
                }
                _ => return Err(body_parse_error(e)),
            }
        }
        Err(e) => return Err(body_parse_error(e)),
    };
    let JVal::Obj(fields) = &root.val else {
        return Err(malformed(line, format!("expected START_OBJECT but found [{}]", root.val.token_name())));
    };
    let Some((action, value)) = fields.first() else {
        return Err(malformed(line, "expected FIELD_NAME but found [END_OBJECT]".into()));
    };
    let op: &'static str = match action.as_str() {
        "create" => "create",
        "delete" => "delete",
        "index" => "index",
        "update" => "update",
        _ => {
            return Err(malformed(
                line,
                format!("expected field [create], [delete], [index] or [update] but found [{action}]"),
            ))
        }
    };
    let mut item = WriteItem::new(d.index.clone().unwrap_or_default());
    item.index_missing = d.index.is_none();
    item.routing = d.routing.clone();
    item.routing_from_slice = d.routing_from_slice;
    let mut routing_provided = false;
    let mut slice_provided = false;
    item.pipeline = d.pipeline.clone();
    item.require_alias = d.require_alias;
    item.require_data_stream = d.require_data_stream;
    item.list_executed_pipelines = d.list_executed_pipelines;
    let mut op_type: Option<String> = None;
    let mut retry_on_conflict = 0;
    let mut fetch = d.fetch.clone();
    let mut templates = RequestTemplates::default();
    match &value.val {
        JVal::Obj(meta) => {
            for (k, v) in meta {
                let key = k.as_str();
                match &v.val {
                    JVal::Null => {}
                    JVal::Arr(_) => {
                        return Err(malformed(line, format!("expected a simple value for field [{key}] but found [START_ARRAY]")))
                    }
                    JVal::Obj(o) => match key {
                        // parser.mapStrings(), and a map of those
                        "dynamic_templates" => templates.names = map_strings(o)?,
                        "dynamic_template_params" => {
                            for (field, params) in o {
                                let params = match &params.val {
                                    JVal::Obj(p) => map_strings(p)?,
                                    JVal::Arr(_) => {
                                        return Err(EsException::not_supported(
                                            "a [dynamic_template_params] entry that is an array is not supported yet",
                                        ))
                                    }
                                    // findNonEmptyMapStart: no map
                                    _ => HashMap::new(),
                                };
                                templates.params.insert(field.clone(), params);
                            }
                        }
                        "_source" => fetch = Some(action_line_fetch(v)?),
                        _ => {
                            return Err(malformed(
                                line,
                                format!("expected a simple value for field [{key}] but found [START_OBJECT]"),
                            ))
                        }
                    },
                    scalar => {
                        let text = scalar.text().unwrap_or_default();
                        match key {
                            "_index" => {
                                item.index = text;
                                item.index_missing = false;
                            }
                            "_id" => item.id = Some(text),
                            "routing" => {
                                if slice_provided || d.routing_from_slice {
                                    return Err(EsException::illegal_argument(format!(
                                        "Action/metadata line [{line}] contains both [routing] and [_slice]"
                                    )));
                                }
                                item.routing = Some(text);
                                item.routing_from_slice = false;
                                routing_provided = true;
                            }
                            "_slice" => {
                                if !es_data::feature_flags::slice_indexing() {
                                    return Err(EsException::illegal_argument("request does not support [_slice]"));
                                }
                                es_data::slice::validate_user_slice_value(&text).map_err(EsException::illegal_argument)?;
                                if routing_provided {
                                    return Err(EsException::illegal_argument(format!(
                                        "Action/metadata line [{line}] contains both [routing] and [_slice]"
                                    )));
                                }
                                item.routing = Some(text);
                                item.routing_from_slice = true;
                                slice_provided = true;
                            }
                            "op_type" => op_type = Some(text),
                            "version" => item.version = action_long_value(v)?,
                            "version_type" => item.version_type = VersionType::from_string(&text)?,
                            "if_seq_no" => item.if_seq_no = check_if_seq_no(action_long_value(v)?)?,
                            "if_primary_term" => item.if_primary_term = check_if_primary_term(action_long_value(v)?)?,
                            "retry_on_conflict" => retry_on_conflict = int_value(v)?,
                            "pipeline" => item.pipeline = Some(text),
                            "_source" => fetch = Some(action_line_fetch(v)?),
                            "require_alias" => item.require_alias = bool_value(scalar)?,
                            "require_data_stream" => item.require_data_stream = bool_value(scalar)?,
                            "list_executed_pipelines" => item.list_executed_pipelines = bool_value(scalar)?,
                            _ => {
                                return Err(EsException::illegal_argument(format!(
                                    "Action/metadata line [{line}] contains an unknown parameter [{key}]"
                                )))
                            }
                        }
                    }
                }
            }
        }
        other => {
            return Err(malformed(line, format!("expected START_OBJECT or END_OBJECT but found [{}]", other.token_name())));
        }
    }
    // checkBulkActionIsProperlyClosed: version 8 warns where the current
    // version fails, and stops checking at the first warning
    if fields.len() > 1 {
        if !d.v8 {
            return Err(malformed(line, "expected END_OBJECT but found [FIELD_NAME]".into()));
        }
        es_data::header_warning::add_warning(MULTIPLE_KEYS_WARNING);
    } else if unclosed {
        es_data::header_warning::add_warning(UNCLOSED_ACTION_WARNING);
    } else if let Some(next) = Some(es_data::json::skip_insignificant(bytes, end).map_err(body_parse_error)?)
        .filter(|&next| next < bytes.len())
    {
        // parser.nextToken() != null: comments are skipped, a broken one
        // fails, and so does a byte no token starts with
        trailing_token(bytes, next).map_err(body_parse_error)?;
        if !d.v8 {
            return Err(malformed(line, "unexpected data after the closing brace".into()));
        }
        es_data::header_warning::add_warning(TRAILING_DATA_WARNING);
    }
    let (dynamic_templates, dynamic_template_params) = (!templates.names.is_empty(), !templates.params.is_empty());
    let refuse_dynamic = |request: &str, field: &str| {
        Err(EsException::illegal_argument(format!("{request} request in line [{line}] does not accept {field}")))
    };
    Ok(Some(match op {
        "index" | "create" => {
            item.create = op == "create" || op_type.as_deref() == Some("create");
            item.templates = templates;
            item
        }
        "delete" => {
            if dynamic_templates {
                return refuse_dynamic("Delete", "dynamic_templates");
            }
            if dynamic_template_params {
                // sic: the delete branch names an update request
                return refuse_dynamic("Update", "dynamic_template_params");
            }
            item.delete = true;
            item
        }
        "update" => {
            if item.version != MATCH_ANY || item.version_type != VersionType::Internal {
                return Err(EsException::illegal_argument(
                    "Update requests do not support versioning. Please use `if_seq_no` and `if_primary_term` instead",
                ));
            }
            if item.require_data_stream {
                return Err(EsException::illegal_argument(
                    "Update requests do not support the `require_data_stream` flag, as data streams do not support update operations",
                ));
            }
            if dynamic_templates {
                return refuse_dynamic("Update", "dynamic_templates");
            }
            if dynamic_template_params {
                return refuse_dynamic("Update", "dynamic_template_params");
            }
            let mut update = UpdateRequest::new(item.index.clone(), item.id.clone().unwrap_or_default());
            update.index_missing = item.index_missing;
            update.routing = item.routing.clone();
            update.retry_on_conflict = retry_on_conflict;
            update.if_seq_no = item.if_seq_no;
            update.if_primary_term = item.if_primary_term;
            update.require_alias = item.require_alias;
            update.fetch = fetch;
            item.update = Some(Box::new(update));
            item
        }
        _ => unreachable!("op is one of the four actions"),
    }))
}

/// BulkRequestParser.parse over newline-delimited lines: an action line,
/// then (but for a delete) its document line. An update item's body line
/// is parsed as it comes (UpdateRequest.fromXContent; its failure fails
/// the request), then the line's FetchSourceContext, if any, replaces the
/// body's `_source`. An action line whose document line never came is
/// dropped (the parser stops at the missing newline).
fn parse_bulk_lines(content: &[u8], defaults: &BulkDefaults) -> Result<Vec<WriteItem>, EsException> {
    let mut parsed: Vec<WriteItem> = Vec::new();
    let mut pending: Option<WriteItem> = None;
    let mut from = 0usize;
    let mut line = 0usize;
    while from < content.len() {
        let Some(rel) = content[from..].iter().position(|b| *b == b'\n') else {
            return Err(EsException::illegal_argument("The bulk request must be terminated by a newline [\\n]"));
        };
        let next = from + rel;
        line += 1;
        let slice = &content[from..next];
        match pending.take() {
            None => match parse_action_line(slice, line, defaults)? {
                None => {}
                Some(item) if item.delete => parsed.push(item),
                Some(item) => pending = Some(item),
            },
            Some(mut item) => {
                // sliceTrimmingCarriageReturn
                let doc = slice.strip_suffix(b"\r").unwrap_or(slice);
                if let Some(update) = item.update.as_mut() {
                    let line_fetch = update.fetch.take();
                    update.from_body(doc)?;
                    if line_fetch.is_some() {
                        update.fetch = line_fetch;
                    }
                } else {
                    item.source = doc.to_vec();
                }
                parsed.push(item);
            }
        }
        from = next + 1;
    }
    Ok(parsed)
}

/// RestBulkAction.prepareRequest + BulkRequest.validate + TransportBulkAction.
/// SimulateBulkRequest.add over the bulk lines RestSimulateIngestAction
/// builds: explicit indices allowed, the executed pipelines listed; then
/// BulkRequest.validate.
pub(crate) fn simulate_items(content: &[u8], index: Option<String>, pipeline: Option<String>, v8: bool) -> Result<Vec<WriteItem>, EsException> {
    let defaults = BulkDefaults {
        index,
        routing: None,
        routing_from_slice: false,
        pipeline,
        require_alias: false,
        require_data_stream: false,
        list_executed_pipelines: true,
        fetch: None,
        v8,
    };
    let parsed = parse_bulk_lines(content, &defaults)?;
    let mut errors = Vec::new();
    if parsed.is_empty() {
        errors.push("no requests added".to_string());
    }
    for item in &parsed {
        errors.extend(item.validate());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    Ok(parsed)
}

pub fn bulk(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let started = Instant::now();
    let default_index = req.param("index");
    let (default_routing, default_routing_from_slice) = parse_routing_or_slice(req)?;
    // the FetchSourceContext of update items with no `_source` of their own
    let default_fetch = FetchSourceContext::parse_from_rest_request(req)?;
    let default_pipeline = req.param("pipeline");
    let list_executed_pipelines = req.param_as_bool("list_executed_pipelines", false)?;
    let wait_for = match req.param("wait_for_active_shards") {
        Some(w) => Some(parse_active_shard_count(&w)?),
        None => None,
    };
    let require_alias = req.param_as_bool("require_alias", false)?;
    let require_data_stream = req.param_as_bool("require_data_stream", false)?;
    let (timeout_ms, timeout) = request_timeout(req)?;
    let refresh = parse_refresh(req.param("refresh"))?;
    let include_source_on_error = req.param_as_bool("include_source_on_error", true)?;
    let content = req.required_content()?;
    let defaults = BulkDefaults {
        index: default_index,
        routing: default_routing,
        routing_from_slice: default_routing_from_slice,
        pipeline: default_pipeline,
        require_alias,
        require_data_stream,
        list_executed_pipelines,
        fetch: default_fetch,
        v8: req.media.rest_api_version == Some(8),
    };

    // BulkRequestParser over newline-delimited lines; RestBulkAction hands
    // a parse failure to the channel, after the parameters are checked
    let parsed = parse_bulk_lines(content, &defaults);
    req.finish_prepare()?;
    let parsed = parsed?;

    // BulkRequest.validate
    let mut errors = Vec::new();
    if parsed.is_empty() {
        errors.push("no requests added".to_string());
    }
    for item in &parsed {
        errors.extend(item.validate());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    if !include_source_on_error {
        return Err(EsException::not_supported("[include_source_on_error=false] is not supported yet"));
    }
    let wait = ActiveShardWait { count: wait_for, timeout_ms, timeout };
    // RestBulkAction streams its body: IncrementalBulkService charges the items
    // BulkRequest.requestParamsUsed: the request's parameter names
    let params_used: Vec<String> = req.param_order().to_vec();
    let (outcomes, ingest_took) =
        execute_writes_with_ingest(node, parsed, refresh, &wait, crate::write_pressure::CoordinatingCharge::Streamed, &params_used)?;
    let errors = outcomes.iter().any(|o| o.result.is_err());
    let items: Vec<String> = outcomes.iter().map(ItemOutcome::bulk_item).collect();
    // BulkResponse.toXContent: ingest_took when the ingest phase ran
    let ingest_took = ingest_took.map(|t| format!(r#""ingest_took":{t},"#)).unwrap_or_default();
    Ok(Response::json(
        200,
        format!(r#"{{"errors":{errors},"took":{},{ingest_took}"items":[{}]}}"#, started.elapsed().as_millis(), items.join(",")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> BulkDefaults {
        BulkDefaults {
            index: Some("d".into()),
            routing: None,
            routing_from_slice: false,
            pipeline: None,
            require_alias: false,
            require_data_stream: false,
            list_executed_pipelines: false,
            fetch: None,
            v8: false,
        }
    }

    fn err(line: &str) -> String {
        match parse_action_line(line.as_bytes(), 1, &defaults()) {
            Err(e) => e.reason,
            Ok(_) => "ok".into(),
        }
    }

    #[test]
    fn action_lines_fail_like_elasticsearch() {
        assert_eq!(err(r#"{"bogus":{}}"#), "Malformed action/metadata line [1], expected field [create], [delete], [index] or [update] but found [bogus]");
        assert_eq!(err(r#"{"index":{"_id":[1]}}"#), "Malformed action/metadata line [1], expected a simple value for field [_id] but found [START_ARRAY]");
        assert_eq!(err(r#"{"index":{},"x":1}"#), "Malformed action/metadata line [1], expected END_OBJECT but found [FIELD_NAME]");
        assert_eq!(err(r#"{"index":{}} {}"#), "Malformed action/metadata line [1], unexpected data after the closing brace");
        assert_eq!(
            err(r#"{"index":{}} x"#),
            "[1:14] Unrecognized token 'x': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')"
        );
        assert_eq!(err(r#"{"index":{}}}"#), "[1:13] Unexpected close marker '}': no open Object to close");
        assert_eq!(err(r#"{"index":{"_type":"t"}}"#), "Action/metadata line [1] contains an unknown parameter [_type]");
        assert_eq!(err(r#"{"index":5}"#), "Malformed action/metadata line [1], expected START_OBJECT or END_OBJECT but found [VALUE_NUMBER]");
        assert_eq!(err("[]"), "Malformed action/metadata line [1], expected START_OBJECT but found [START_ARRAY]");
        assert_eq!(err("{}"), "Malformed action/metadata line [1], expected FIELD_NAME but found [END_OBJECT]");
        assert_eq!(err("   "), "ok");
        let Ok(Some(item)) = parse_action_line(br#"{"index":{"_id":7,"op_type":"create"}}"#, 1, &defaults()) else {
            panic!()
        };
        assert_eq!((item.index.as_str(), item.id.as_deref(), item.create), ("d", Some("7"), true));
    }

    #[test]
    fn version_8_action_lines_warn_where_the_current_version_fails() {
        let v8 = BulkDefaults { v8: true, ..defaults() };
        let warned = |line: &str| {
            es_data::header_warning::take_warnings();
            let parsed = parse_action_line(line.as_bytes(), 1, &v8).map(|item| item.map(|i| i.id));
            (parsed.map_err(|e| e.reason), es_data::header_warning::take_warnings())
        };
        let warning = |message: &str| vec![es_data::header_warning::format_warning(message)];
        assert_eq!(warned(r#"{"index":{"_id":"1"}"#), (Ok(Some(Some("1".into()))), warning(UNCLOSED_ACTION_WARNING)));
        assert_eq!(warned(r#"{"index":{"_id":"2"},"delete":{}}"#), (Ok(Some(Some("2".into()))), warning(MULTIPLE_KEYS_WARNING)));
        assert_eq!(warned(r#"{"index":{"_id":"3"}} {}"#), (Ok(Some(Some("3".into()))), warning(TRAILING_DATA_WARNING)));
        // a byte no token starts with fails on either version
        assert_eq!(
            warned(r#"{"index":{}}}"#),
            (Err("[1:13] Unexpected close marker '}': no open Object to close".into()), vec![])
        );
        // more than the last brace missing is still a parse failure
        assert!(warned(r#"{"index":{"_id":"4""#).0.is_err());
    }

    #[test]
    fn index_requests_validate_like_elasticsearch() {
        let mut item = WriteItem::new("i".into());
        item.id = Some("1".into());
        item.if_seq_no = 3;
        assert_eq!(item.validate(), ["ifSeqNo is set, but primary term is [0]"]);
        item.create = true;
        assert_eq!(item.validate(), ["create operations do not support compare and set. use index instead"]);
        let mut item = WriteItem::new("i".into());
        item.version = 5;
        assert_eq!(
            item.validate(),
            [
                "an id must be provided if version type or value are set",
                "internal versioning can not be used for optimistic concurrency control. Please use `if_seq_no` and `if_primary_term` instead"
            ]
        );
        assert_eq!(url_encode("a b/é"), "a+b%2F%C3%A9");
    }

    #[test]
    fn int_values_coerce_like_the_x_content_parser() {
        let int = |json: &str| {
            let (node, _) = parse_prefix(json.as_bytes()).unwrap();
            int_value(&node).map_err(|e| (e.error_type, e.reason))
        };
        assert_eq!(int("3"), Ok(3));
        assert_eq!(int("3.7"), Ok(3));
        assert_eq!(int(r#""1.9""#), Ok(1));
        assert_eq!(int(r#"" 2 ""#), Ok(2));
        assert_eq!(int(r#""1e1""#), Ok(10));
        assert_eq!(int(r#""NaN""#), Ok(0));
        assert_eq!(int(r#""abc""#), Err(("number_format_exception".into(), r#"For input string: "abc""#.into())));
        assert_eq!(int(r#""""#), Err(("number_format_exception".into(), "empty String".into())));
        assert_eq!(int(r#""0x10""#), Err(("number_format_exception".into(), r#"For input string: "0x10""#.into())));
        assert_eq!(
            int(r#""3000000000""#),
            Err(("illegal_argument_exception".into(), "Value [3000000000] is out of range for an integer".into()))
        );
        assert_eq!(
            int("3000000000"),
            Err((
                "x_content_parse_exception".into(),
                "[1:11] Numeric value (3000000000) out of range of int (-2147483648 - 2147483647)".into()
            ))
        );
        assert_eq!(
            int("true"),
            Err(("x_content_parse_exception".into(), "[1:5] Current token (VALUE_TRUE) not numeric, can not use numeric value accessors".into()))
        );
    }

    #[test]
    fn update_action_lines_build_update_requests() {
        assert_eq!(err(r#"{"update":{"_id":"1","dynamic_templates":{"a":"b"}}}"#), "Update request in line [1] does not accept dynamic_templates");
        assert_eq!(
            err(r#"{"update":{"_id":"1","dynamic_template_params":{"a":{}}}}"#),
            "Update request in line [1] does not accept dynamic_template_params"
        );
        assert_eq!(err(r#"{"delete":{"_id":"1","dynamic_templates":{"a":"b"}}}"#), "Delete request in line [1] does not accept dynamic_templates");
        assert_eq!(
            err(r#"{"delete":{"_id":"1","dynamic_template_params":{"a":{}}}}"#),
            "Update request in line [1] does not accept dynamic_template_params"
        );
        assert_eq!(err(r#"{"update":{"_id":"1","dynamic_templates":{}}}"#), "ok");
        match parse_action_line(br#"{"update":{"_id":"1","_source":5}}"#, 1, &defaults()) {
            Err(e) => {
                assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("parse_exception", "could not parse bulk request body"));
                assert_eq!(e.caused_by.map(|c| c.error_type), Some("parsing_exception".into()));
            }
            Ok(_) => panic!(),
        }
        let Ok(Some(item)) = parse_action_line(br#"{"update":{"_id":"1","retry_on_conflict":"2","_source":"a","routing":"r"}}"#, 1, &defaults())
        else {
            panic!()
        };
        assert_eq!(item.op_name(), "update");
        let update = item.update.expect("an update item");
        assert_eq!((update.retry_on_conflict, update.routing.as_deref()), (2, Some("r")));
        assert_eq!(update.fetch.map(|f| f.includes), Some(vec!["a".to_string()]));

        // the line's FetchSourceContext replaces the body's
        let lines = b"{\"update\":{\"_id\":\"1\",\"_source\":false}}\n{\"doc\":{\"a\":1},\"_source\":true}\n{\"update\":{\"_id\":\"2\"}}\n{\"doc\":{},\"_source\":\"b\"}\n";
        let items = parse_bulk_lines(lines, &defaults()).unwrap();
        let fetch: Vec<_> = items.iter().map(|i| i.update.as_ref().unwrap().fetch.clone().map(|f| (f.fetch, f.includes))).collect();
        assert_eq!(fetch, [Some((false, vec![])), Some((true, vec!["b".to_string()]))]);
        match parse_bulk_lines(b"{\"update\":{\"_id\":\"1\"}}\n \n", &defaults()) {
            Err(e) => assert_eq!(e.reason, "[1:0] [UpdateRequest] Expected START_OBJECT but was: null"),
            Ok(_) => panic!(),
        }
    }
}
