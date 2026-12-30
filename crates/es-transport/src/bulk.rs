// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/bulk/TransportShardBulkAction.java (ACTION_NAME)
//   action/bulk/BulkShardRequest.java, BulkItemRequest.java (StreamInput
//     constructors, writeTo, THIN_WRITER)
//   action/DocWriteRequest.java (readDocumentRequest,
//     writeDocumentRequestThin: the request type byte)
//   action/index/IndexRequest.java, IndexSource.java (StreamInput
//     constructors, writeThin)
//   action/delete/DeleteRequest.java (StreamInput constructor, writeThin)
//   action/bulk/BulkShardResponse.java, BulkItemResponse.java (THIN_WRITER,
//     the response type byte, Failure.writeTo)
//   action/DocWriteResponse.java (writeThin, Result ids)
//   action/index/IndexResponse.java (writeThin)
//   action/bulk/IndexDocFailureStoreStatus.java (a byte)
//   action/DocWriteRequest.java (OpType ids)
//
// The shard bulk request a node sends to the node holding a shard's
// primary, with its index and delete items, and the response with each
// item's result or failure.

use es_codec::stream::{StreamError, StreamIn, StreamOut};

use crate::exception::WireException;
use crate::get::{GetResult, ShardId, WireVersionType};
use crate::replication::{read_split_summary, write_split_summary, ReplicationHeader, ShardInfo, WireRefreshPolicy};
use crate::search::WireError;
use crate::update::UpdateRequest;
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// TransportShardBulkAction.ACTION_NAME: TransportBulkAction.NAME with [s]
pub const BULK_SHARD_ACTION_NAME: &str = "indices:data/write/bulk[s]";

fn index_source_version() -> TransportVersion {
    TransportVersion::from_name("index_source")
}

fn include_tsid_version() -> TransportVersion {
    TransportVersion::from_name("index_request_include_tsid")
}

fn dynamic_template_params_version() -> TransportVersion {
    TransportVersion::from_name("ingest_request_dynamic_template_params")
}

fn bulk_shard_batch_version() -> TransportVersion {
    TransportVersion::from_name("bulk_shard_batch")
}

fn failure_store_cause_version() -> TransportVersion {
    TransportVersion::from_name("bulk_item_failure_store_cause")
}

/// DocWriteRequest.OpType ids
pub const OP_INDEX: u8 = 0;
pub const OP_CREATE: u8 = 1;
pub const OP_UPDATE: u8 = 2;
pub const OP_DELETE: u8 = 3;

/// DocWriteResponse.Result ids
pub const RESULT_CREATED: u8 = 0;
pub const RESULT_UPDATED: u8 = 1;
pub const RESULT_DELETED: u8 = 2;
pub const RESULT_NOT_FOUND: u8 = 3;
pub const RESULT_NOOP: u8 = 4;

fn read_string_map(input: &mut StreamIn<'_>) -> Result<Vec<(String, String)>> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| Ok((input.read_string()?, input.read_string()?))).collect()
}

fn write_string_map(map: &[(String, String)], out: &mut StreamOut) {
    out.write_vint(map.len() as i32);
    for (k, v) in map {
        out.write_string(k);
        out.write_string(v);
    }
}

fn read_optional_strings(input: &mut StreamIn<'_>) -> Result<Option<Vec<String>>> {
    Ok(if input.read_bool()? { Some(input.read_string_collection()?) } else { None })
}

fn write_optional_strings(v: Option<&[String]>, out: &mut StreamOut) {
    match v {
        Some(v) => {
            out.write_bool(true);
            out.write_string_collection(v);
        }
        None => out.write_bool(false),
    }
}

/// IndexRequest (read thin, as an item of a shard request)
#[derive(Debug, Clone, PartialEq)]
pub struct IndexRequest {
    pub header: ReplicationHeader,
    pub refresh_policy: WireRefreshPolicy,
    pub id: Option<String>,
    pub routing: Option<String>,
    /// the XContentType ordinal of the source (0 JSON, 1 SMILE, 2 YAML,
    /// 3 CBOR, ...)
    pub content_type: Option<u8>,
    pub source: Vec<u8>,
    pub op_type: u8,
    pub version: i64,
    pub version_type: WireVersionType,
    pub pipeline: Option<String>,
    pub final_pipeline: Option<String>,
    pub is_pipeline_resolved: bool,
    pub is_retry: bool,
    pub auto_generated_timestamp: i64,
    pub if_seq_no: i64,
    pub if_primary_term: i64,
    pub require_alias: bool,
    pub dynamic_templates: Vec<(String, String)>,
    pub list_executed_pipelines: bool,
    pub executed_pipelines: Option<Vec<String>>,
    pub require_data_stream: bool,
    pub include_source_on_error: bool,
    pub tsid: Option<Vec<u8>>,
    pub dynamic_template_params: Vec<(String, Vec<(String, String)>)>,
}

impl IndexRequest {
    /// IndexRequest(shardId, in): thin as an item of a shard request
    /// (`shard` given), else in full
    pub(crate) fn read(input: &mut StreamIn<'_>, shard: Option<&ShardId>, version: TransportVersion) -> Result<IndexRequest> {
        let header = match shard {
            Some(shard) => ReplicationHeader::read_thin(input, shard)?,
            None => ReplicationHeader::read(input, version)?,
        };
        let refresh_policy = WireRefreshPolicy::read(input)?;
        let id = input.read_optional_string()?;
        let routing = input.read_optional_string()?;
        let before_source_context = !version.supports(index_source_version());
        let mut content_type = None;
        let source;
        if before_source_context {
            source = input.read_byte_array()?;
        } else {
            content_type = if input.read_bool()? { Some(input.read_byte()?) } else { None };
            source = input.read_byte_array()?;
        }
        let op_type = input.read_byte()?;
        let doc_version = input.read_long()?;
        let version_type = WireVersionType::read(input)?;
        let pipeline = input.read_optional_string()?;
        let final_pipeline = input.read_optional_string()?;
        let is_pipeline_resolved = input.read_bool()?;
        let is_retry = input.read_bool()?;
        let auto_generated_timestamp = input.read_long()?;
        if before_source_context {
            content_type = if input.read_bool()? { Some(input.read_byte()?) } else { None };
        }
        let if_seq_no = input.read_zlong()?;
        let if_primary_term = input.read_vlong()?;
        let require_alias = input.read_bool()?;
        let dynamic_templates = read_string_map(input)?;
        let list_executed_pipelines = input.read_bool()?;
        let executed_pipelines = if list_executed_pipelines { read_optional_strings(input)? } else { None };
        let require_data_stream = input.read_bool()?;
        let include_source_on_error = input.read_bool()?;
        let tsid = match version.supports(include_tsid_version()) {
            true => Some(input.read_byte_array()?).filter(|b| !b.is_empty()),
            false => None,
        };
        let mut dynamic_template_params = Vec::new();
        if version.supports(dynamic_template_params_version()) {
            let n = input.read_vint()?;
            for _ in 0..n.max(0) {
                let name = input.read_string()?;
                dynamic_template_params.push((name, read_string_map(input)?));
            }
        }
        Ok(IndexRequest {
            header,
            refresh_policy,
            id,
            routing,
            content_type,
            source,
            op_type,
            version: doc_version,
            version_type,
            pipeline,
            final_pipeline,
            is_pipeline_resolved,
            is_retry,
            auto_generated_timestamp,
            if_seq_no,
            if_primary_term,
            require_alias,
            dynamic_templates,
            list_executed_pipelines,
            executed_pipelines,
            require_data_stream,
            include_source_on_error,
            tsid,
            dynamic_template_params,
        })
    }

    /// writeThin, or writeTo when not `thin`
    pub(crate) fn write(&self, out: &mut StreamOut, version: TransportVersion, thin: bool) {
        match thin {
            true => self.header.write_thin(out),
            false => self.header.write(out, version),
        }
        self.refresh_policy.write(out);
        out.write_optional_string(self.id.as_deref());
        out.write_optional_string(self.routing.as_deref());
        let before_source_context = !version.supports(index_source_version());
        let write_content_type = |out: &mut StreamOut| match self.content_type {
            Some(t) => {
                out.write_bool(true);
                out.write_byte(t);
            }
            None => out.write_bool(false),
        };
        if !before_source_context {
            write_content_type(out);
        }
        out.write_byte_array(&self.source);
        out.write_byte(self.op_type);
        out.write_long(self.version);
        self.version_type.write(out);
        out.write_optional_string(self.pipeline.as_deref());
        out.write_optional_string(self.final_pipeline.as_deref());
        out.write_bool(self.is_pipeline_resolved);
        out.write_bool(self.is_retry);
        out.write_long(self.auto_generated_timestamp);
        if before_source_context {
            write_content_type(out);
        }
        out.write_zlong(self.if_seq_no);
        out.write_vlong(self.if_primary_term);
        out.write_bool(self.require_alias);
        write_string_map(&self.dynamic_templates, out);
        out.write_bool(self.list_executed_pipelines);
        if self.list_executed_pipelines {
            write_optional_strings(self.executed_pipelines.as_deref(), out);
        }
        out.write_bool(self.require_data_stream);
        out.write_bool(self.include_source_on_error);
        if version.supports(include_tsid_version()) {
            out.write_byte_array(self.tsid.as_deref().unwrap_or_default());
        }
        if version.supports(dynamic_template_params_version()) {
            out.write_vint(self.dynamic_template_params.len() as i32);
            for (name, params) in &self.dynamic_template_params {
                out.write_string(name);
                write_string_map(params, out);
            }
        }
    }
}

/// DeleteRequest (read thin)
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteRequest {
    pub header: ReplicationHeader,
    pub refresh_policy: WireRefreshPolicy,
    pub id: String,
    pub routing: Option<String>,
    pub version: i64,
    pub version_type: WireVersionType,
    pub if_seq_no: i64,
    pub if_primary_term: i64,
}

impl DeleteRequest {
    fn read(input: &mut StreamIn<'_>, shard: &ShardId) -> Result<DeleteRequest> {
        Ok(DeleteRequest {
            header: ReplicationHeader::read_thin(input, shard)?,
            refresh_policy: WireRefreshPolicy::read(input)?,
            id: input.read_string()?,
            routing: input.read_optional_string()?,
            version: input.read_long()?,
            version_type: WireVersionType::read(input)?,
            if_seq_no: input.read_zlong()?,
            if_primary_term: input.read_vlong()?,
        })
    }

    fn write_thin(&self, out: &mut StreamOut) {
        self.header.write_thin(out);
        self.refresh_policy.write(out);
        out.write_string(&self.id);
        out.write_optional_string(self.routing.as_deref());
        out.write_long(self.version);
        self.version_type.write(out);
        out.write_zlong(self.if_seq_no);
        out.write_vlong(self.if_primary_term);
    }
}

/// A document write request of a shard request
#[derive(Debug, Clone, PartialEq)]
pub enum DocWriteRequest {
    Index(IndexRequest),
    Delete(DeleteRequest),
    Update(Box<UpdateRequest>),
}

/// BulkItemRequest: the item's position in the bulk request, its request
/// and, once the primary ran it, the primary's response (which the
/// replicas apply)
#[derive(Debug, Clone, PartialEq)]
pub struct BulkItemRequest {
    pub id: i32,
    pub request: DocWriteRequest,
    pub primary_response: Option<BulkItemResponse>,
}

/// BulkShardRequest
#[derive(Debug, Clone, PartialEq)]
pub struct BulkShardRequest {
    pub header: ReplicationHeader,
    pub refresh_policy: WireRefreshPolicy,
    /// an item is absent when the coordinating node dropped it
    pub items: Vec<Option<BulkItemRequest>>,
    pub is_simulated: bool,
    pub split_shard_count_summary: Option<i32>,
}

impl BulkShardRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<BulkShardRequest> {
        let mut input = StreamIn::new(body);
        let request = Self::read_from(&mut input, version)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the shard bulk request has {} bytes left after its end", input.remaining())).into());
        }
        Ok(request)
    }

    /// The request, from a stream it may not end
    pub fn read_from(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<BulkShardRequest> {
        let header = ReplicationHeader::read(input, version)?;
        let refresh_policy = WireRefreshPolicy::read(input)?;
        let shard = header.shard_id.clone().ok_or_else(|| StreamError("a shard bulk request without its shard".to_string()))?;
        let n = input.read_vint()?;
        let mut items = Vec::new();
        for _ in 0..n.max(0) {
            if !input.read_bool()? {
                items.push(None);
                continue;
            }
            let id = input.read_vint()?;
            let request = match input.read_byte()? {
                0 => DocWriteRequest::Index(IndexRequest::read(input, Some(&shard), version)?),
                1 => DocWriteRequest::Delete(DeleteRequest::read(input, &shard)?),
                2 => DocWriteRequest::Update(Box::new(UpdateRequest::read(input, Some(&shard), version)?)),
                t => return Err(StreamError(format!("invalid request type [{t} ]")).into()),
            };
            let primary_response = if input.read_bool()? { Some(read_item_response(input, version)?) } else { None };
            items.push(Some(BulkItemRequest { id, request, primary_response }));
        }
        let is_simulated = input.read_bool()?;
        if version.supports(bulk_shard_batch_version()) && input.read_bool()? {
            return Err(WireError::NotSupported("the source batch of a shard bulk request".to_string()));
        }
        let split_shard_count_summary = read_split_summary(input, version)?;
        Ok(BulkShardRequest { header, refresh_policy, items, is_simulated, split_shard_count_summary })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out, version);
        self.refresh_policy.write(out);
        out.write_vint(self.items.len() as i32);
        for item in &self.items {
            let Some(item) = item else {
                out.write_bool(false);
                continue;
            };
            out.write_bool(true);
            out.write_vint(item.id);
            match &item.request {
                DocWriteRequest::Index(r) => {
                    out.write_byte(0);
                    r.write(out, version, true);
                }
                DocWriteRequest::Delete(r) => {
                    out.write_byte(1);
                    r.write_thin(out);
                }
                DocWriteRequest::Update(r) => {
                    out.write_byte(2);
                    r.write(out, version, true);
                }
            }
            match &item.primary_response {
                Some(r) => {
                    out.write_bool(true);
                    write_item_response(r, out, version);
                }
                None => out.write_bool(false),
            }
        }
        out.write_bool(self.is_simulated);
        if version.supports(bulk_shard_batch_version()) {
            out.write_bool(false);
        }
        write_split_summary(self.split_shard_count_summary, out, version);
    }
}

/// What a DocWriteResponse adds to the fields every one has: an
/// IndexResponse the pipelines it ran (when listed) and its failure store
/// status, an UpdateResponse the get result it fetched.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseKind {
    Index { executed_pipelines: Option<Vec<String>>, failure_store_status: u8 },
    Delete,
    Update { get: Option<GetResult> },
}

/// A DocWriteResponse: the shard info, the id, version, sequence number
/// and primary term, whether a refresh was forced, the result, and what
/// its kind adds.
#[derive(Debug, Clone, PartialEq)]
pub struct DocWriteResponse {
    pub shard_info: ShardInfo,
    pub id: String,
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub forced_refresh: bool,
    pub result: u8,
    pub kind: ResponseKind,
}

impl DocWriteResponse {
    /// BulkItemResponse's response type byte (2 is no response)
    fn type_byte(&self) -> u8 {
        match self.kind {
            ResponseKind::Index { .. } => 0,
            ResponseKind::Delete => 1,
            ResponseKind::Update { .. } => 3,
        }
    }

    /// The StreamInput constructors with no shard: what writeThin wrote,
    /// for the response type byte `kind` (0 index, 1 delete, 3 update)
    pub fn read_thin(input: &mut StreamIn<'_>, kind: u8) -> Result<DocWriteResponse> {
        let shard_info = ShardInfo::read(input)?;
        let id = input.read_string()?;
        let version = input.read_zlong()?;
        let seq_no = input.read_zlong()?;
        let primary_term = input.read_vlong()?;
        let forced_refresh = input.read_bool()?;
        let result = input.read_byte()?;
        let kind = match kind {
            0 => ResponseKind::Index { executed_pipelines: read_optional_strings(input)?, failure_store_status: input.read_byte()? },
            1 => ResponseKind::Delete,
            _ => ResponseKind::Update { get: if input.read_bool()? { Some(GetResult::read(input)?) } else { None } },
        };
        Ok(DocWriteResponse { shard_info, id, version, seq_no, primary_term, forced_refresh, result, kind })
    }

    /// writeThin, or writeTo (with the shard) when `shard` is given
    pub fn write(&self, shard: Option<&ShardId>, out: &mut StreamOut) {
        self.shard_info.write(out);
        if let Some(shard) = shard {
            shard.write(out);
        }
        out.write_string(&self.id);
        out.write_zlong(self.version);
        out.write_zlong(self.seq_no);
        out.write_vlong(self.primary_term);
        out.write_bool(self.forced_refresh);
        out.write_byte(self.result);
        match &self.kind {
            ResponseKind::Index { executed_pipelines, failure_store_status } => {
                write_optional_strings(executed_pipelines.as_deref(), out);
                out.write_byte(*failure_store_status);
            }
            ResponseKind::Delete => {}
            ResponseKind::Update { get } => match get {
                Some(g) => {
                    out.write_bool(true);
                    g.write(out);
                }
                None => out.write_bool(false),
            },
        }
    }
}

/// BulkItemResponse.Failure
#[derive(Debug, Clone, PartialEq)]
pub struct BulkItemFailure {
    pub index: String,
    pub id: Option<String>,
    pub cause: WireException,
    pub seq_no: i64,
    pub term: i64,
    pub aborted: bool,
    pub failure_store_status: u8,
}

/// A BulkItemResponse: the item's position, its op type, and its response
/// or its failure
#[derive(Debug, Clone, PartialEq)]
pub struct BulkItemResponse {
    pub id: i32,
    pub op_type: u8,
    pub outcome: std::result::Result<DocWriteResponse, BulkItemFailure>,
}

/// BulkShardResponse.writeTo: the shard info, the shard, then each item
/// thin
pub fn write_bulk_shard_response(
    shard_info: ShardInfo,
    shard: &ShardId,
    items: &[BulkItemResponse],
    out: &mut StreamOut,
    version: TransportVersion,
) {
    shard_info.write(out);
    shard.write(out);
    out.write_vint(items.len() as i32);
    for item in items {
        write_item_response(item, out, version);
    }
}

/// BulkItemResponse.THIN_WRITER
pub fn write_item_response(item: &BulkItemResponse, out: &mut StreamOut, version: TransportVersion) {
    out.write_vint(item.id);
    out.write_byte(item.op_type);
    match &item.outcome {
        Ok(r) => {
            out.write_byte(r.type_byte());
            r.write(None, out);
            out.write_bool(false);
        }
        Err(f) => {
            out.write_byte(2);
            out.write_bool(true);
            out.write_string(&f.index);
            out.write_optional_string(f.id.as_deref());
            f.cause.write(out);
            out.write_zlong(f.seq_no);
            out.write_vlong(f.term);
            out.write_bool(f.aborted);
            out.write_byte(f.failure_store_status);
            if version.supports(failure_store_cause_version()) {
                out.write_bool(false);
            }
        }
    }
}

/// BulkItemResponse(ShardId, StreamInput): an item's response as the thin
/// writer wrote it. A failure is not read (its exception would be): an
/// error.
pub fn read_item_response(input: &mut StreamIn<'_>, _version: TransportVersion) -> Result<BulkItemResponse> {
    let id = input.read_vint()?;
    let op_type = input.read_byte()?;
    let kind = input.read_byte()?;
    let response = match kind {
        2 => None,
        0..=1 | 3 => Some(DocWriteResponse::read_thin(input, kind)?),
        t => return Err(StreamError(format!("invalid response type [{t}]")).into()),
    };
    if input.read_bool()? {
        return Err(WireError::NotSupported("the failure of a shard bulk request's item".to_string()));
    }
    let outcome = response.ok_or_else(|| StreamError("an item response with neither a response nor a failure".to_string()))?;
    Ok(BulkItemResponse { id, op_type, outcome: Ok(outcome) })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_index::rollover::TimeValue;

    fn shard() -> ShardId {
        ShardId { index: "i".to_string(), index_uuid: "u".to_string(), shard: 0 }
    }

    fn header(index: &str) -> ReplicationHeader {
        ReplicationHeader {
            parent_task: Some(("n".to_string(), 9)),
            shard_id: Some(shard()),
            wait_for_active_shards: -2,
            timeout: TimeValue::parse("1m", "timeout").unwrap(),
            index: index.to_string(),
            routed_based_on_cluster_version: 4,
        }
    }

    fn index_request() -> IndexRequest {
        IndexRequest {
            header: header("i"),
            refresh_policy: WireRefreshPolicy::None,
            id: Some("1".to_string()),
            routing: None,
            content_type: Some(0),
            source: br#"{"f":1}"#.to_vec(),
            op_type: OP_CREATE,
            version: -4,
            version_type: WireVersionType::Internal,
            pipeline: Some("_none".to_string()),
            final_pipeline: Some("_none".to_string()),
            is_pipeline_resolved: true,
            is_retry: false,
            auto_generated_timestamp: -1,
            if_seq_no: -2,
            if_primary_term: 0,
            require_alias: false,
            dynamic_templates: vec![("f".to_string(), "t".to_string())],
            list_executed_pipelines: true,
            executed_pipelines: Some(vec!["p".to_string()]),
            require_data_stream: false,
            include_source_on_error: true,
            tsid: None,
            dynamic_template_params: vec![("t".to_string(), vec![("k".to_string(), "v".to_string())])],
        }
    }

    #[test]
    fn a_shard_bulk_request_reads_back() {
        let delete = DeleteRequest {
            header: header("alias"),
            refresh_policy: WireRefreshPolicy::None,
            id: "2".to_string(),
            routing: Some("r".to_string()),
            version: -3,
            version_type: WireVersionType::Internal,
            if_seq_no: 5,
            if_primary_term: 1,
        };
        let r = BulkShardRequest {
            header: header("i"),
            refresh_policy: WireRefreshPolicy::WaitUntil,
            items: vec![
                Some(BulkItemRequest { id: 0, request: DocWriteRequest::Index(index_request()), primary_response: None }),
                None,
                Some(BulkItemRequest { id: 2, request: DocWriteRequest::Delete(delete), primary_response: None }),
            ],
            is_simulated: false,
            split_shard_count_summary: Some(1),
        };
        for v in [TransportVersion::current(), TransportVersion::from_id(8_841_000)] {
            let mut out = StreamOut::new();
            r.write(&mut out, v);
            let mut expected = r.clone();
            if !v.supports(dynamic_template_params_version()) {
                if let Some(Some(BulkItemRequest { request: DocWriteRequest::Index(i), .. })) = expected.items.get_mut(0) {
                    i.dynamic_template_params.clear();
                }
            }
            if !v.supports(TransportVersion::from_name("index_reshard_shardcount_removed")) {
                expected.split_shard_count_summary = None;
            }
            assert_eq!(BulkShardRequest::read(&out.into_bytes(), v).unwrap(), expected, "{v:?}");
        }
    }

    #[test]
    fn a_shard_bulk_response_writes_each_item() {
        let ok = BulkItemResponse {
            id: 0,
            op_type: OP_INDEX,
            outcome: Ok(DocWriteResponse {
                shard_info: ShardInfo { total: 1, successful: 1 },
                id: "1".to_string(),
                version: 1,
                seq_no: 0,
                primary_term: 1,
                forced_refresh: false,
                result: RESULT_CREATED,
                kind: ResponseKind::Index { executed_pipelines: None, failure_store_status: 0 },
            }),
        };
        let mut out = StreamOut::new();
        write_bulk_shard_response(ShardInfo { total: 1, successful: 1 }, &shard(), &[ok], &mut out, TransportVersion::current());
        let bytes = out.into_bytes();
        // shard info, shard [i][u][0], one item at 0, op index, an index
        // response with its shard info, id 1, version 1, seq no 0, term 1,
        // no forced refresh, created, no pipelines, no failure store, no
        // failure
        assert_eq!(bytes, [1, 1, 0, 1, b'i', 1, b'u', 0, 1, 0, 0, 0, 1, 1, 0, 1, b'1', 2, 0, 1, 0, 0, 0, 0, 0]);
    }

    // An Elasticsearch 9.6.0 primary replicating a one-document shard bulk
    // request to the copy a peer recovery started on another node (seq_no
    // 10, the global checkpoint 9), and the copy's answer.
    #[test]
    fn a_replica_bulk_request_reads_and_writes_back() {
        use crate::replication::{ReplicaResponse, ReplicaTarget};
        let version = TransportVersion::current();
        let body = include_bytes!("../testdata/bulk_replica_request.bin");
        let (target, request) = ReplicaTarget::read(body, |input| BulkShardRequest::read_from(input, version)).unwrap();
        assert_eq!(target.target_allocation_id, "ErSJPhbMRradq8GknO8OkQ");
        assert_eq!((target.primary_term, target.global_checkpoint, target.max_seq_no_of_updates_or_deletes), (1, 9, 9));
        let item = request.items[0].as_ref().unwrap();
        let primary = item.primary_response.as_ref().unwrap();
        let response = primary.outcome.as_ref().unwrap();
        assert_eq!((response.id.as_str(), response.seq_no, response.version, response.result), ("10", 10, 1, RESULT_CREATED));
        // the primary coordinated the bulk itself: its items were never read
        // thin, so their shard id is null and their index written
        let mut request = request;
        for item in request.items.iter_mut().flatten() {
            if let DocWriteRequest::Index(r) = &mut item.request {
                r.header.shard_id = None;
            }
        }
        let mut out = StreamOut::new();
        target.write(&mut out, |out| request.write(out, version));
        assert_eq!(out.into_bytes(), body);
        let answer = ReplicaResponse::read(&[0x14, 0x12]).unwrap();
        assert_eq!((answer.local_checkpoint, answer.global_checkpoint), (10, 9));
    }
}
