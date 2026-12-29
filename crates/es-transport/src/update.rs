// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/update/TransportUpdateAction.java (NAME, the shard action's
//     [s])
//   action/update/UpdateRequest.java (StreamInput constructor, doWrite:
//     thin as a shard request's item, else in full)
//   action/update/UpdateResponse.java (writeTo: the get result)
//   script/Script.java (StreamInput constructor, writeTo)
//   script/ScriptType.java (the ids)
//   common/io/stream/StreamOutput.java (writeMapWithConsistentOrder)
//
// The update request a node sends to the node holding the shard (alone,
// or as an item of a shard bulk request), the script it may carry, and
// the response to the single one.

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::bulk::{DocWriteResponse, IndexRequest};
use crate::get::ShardId;
use crate::replication::WireRefreshPolicy;
use crate::search::{read_parent_task, write_parent_task, FetchSource, ParentTask, WireError};
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// TransportUpdateAction.NAME with the shard action's [s]
pub const UPDATE_SHARD_ACTION_NAME: &str = "indices:data/write/update[s]";

fn split_version() -> TransportVersion {
    TransportVersion::from_name("update_split_shard_count_summary")
}

/// ScriptType ids
pub const SCRIPT_INLINE: i32 = 0;
pub const SCRIPT_STORED: i32 = 1;

/// A Script: its type, language, source or stored id, the compiler options
/// and the params (each a generic map, null when absent)
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub script_type: i32,
    pub lang: Option<String>,
    pub id_or_code: String,
    pub options: Generic,
    pub params: Generic,
}

impl Script {
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<Script> {
        let script_type = input.read_vint()?;
        if script_type != SCRIPT_INLINE && script_type != SCRIPT_STORED {
            return Err(StreamError(format!("Unexpected value read for ScriptType got [{script_type}] expected one of [0] or [1]")).into());
        }
        Ok(Script {
            script_type,
            lang: input.read_optional_string()?,
            id_or_code: input.read_string()?,
            options: input.read_generic()?,
            params: input.read_generic()?,
        })
    }

    pub(crate) fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.script_type);
        out.write_optional_string(self.lang.as_deref());
        out.write_string(&self.id_or_code);
        // writeMapWithConsistentOrder: a map in key order
        out.write_generic(&self.options);
        out.write_generic(&self.params);
    }
}

/// UpdateRequest
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateRequest {
    pub parent_task: ParentTask,
    pub index: String,
    /// read in full only (an item takes its shard request's)
    pub shard_id: Option<ShardId>,
    pub timeout: TimeValue,
    pub concrete_index: Option<String>,
    pub wait_for_active_shards: i32,
    pub id: String,
    pub routing: Option<String>,
    pub script: Option<Script>,
    pub retry_on_conflict: i32,
    pub refresh_policy: WireRefreshPolicy,
    pub doc: Option<IndexRequest>,
    pub fetch_source: Option<FetchSource>,
    pub upsert: Option<IndexRequest>,
    pub doc_as_upsert: bool,
    pub if_seq_no: i64,
    pub if_primary_term: i64,
    pub detect_noop: bool,
    pub scripted_upsert: bool,
    pub require_alias: bool,
    pub split_shard_count_summary: Option<i32>,
}

fn read_index_request(input: &mut StreamIn<'_>, shard: Option<&ShardId>, version: TransportVersion) -> Result<Option<IndexRequest>> {
    Ok(if input.read_bool()? { Some(IndexRequest::read(input, shard, version)?) } else { None })
}

impl UpdateRequest {
    /// UpdateRequest(shardId, in): thin when `shard` is given
    pub fn read(input: &mut StreamIn<'_>, shard: Option<&ShardId>, version: TransportVersion) -> Result<UpdateRequest> {
        let parent_task = read_parent_task(input)?;
        let (index, shard_id) = match shard {
            Some(s) => (if input.read_bool()? { input.read_string()? } else { s.index.clone() }, Some(s.clone())),
            None => {
                let index = input.read_string()?;
                (index, if input.read_bool()? { Some(ShardId::read(input)?) } else { None })
            }
        };
        let timeout = read_time_value(input)?;
        let concrete_index = input.read_optional_string()?;
        let wait_for_active_shards = input.read_int()?;
        let id = input.read_string()?;
        let routing = input.read_optional_string()?;
        let script = if input.read_bool()? { Some(Script::read(input)?) } else { None };
        let retry_on_conflict = input.read_vint()?;
        let refresh_policy = WireRefreshPolicy::read(input)?;
        // the doc and upsert requests are read as this request is: thin
        // with the shard, else in full
        let doc = read_index_request(input, shard, version)?;
        let fetch_source = if input.read_bool()? { Some(FetchSource::read(input, version)?) } else { None };
        let upsert = read_index_request(input, shard, version)?;
        let doc_as_upsert = input.read_bool()?;
        let if_seq_no = input.read_zlong()?;
        let if_primary_term = input.read_vlong()?;
        let detect_noop = input.read_bool()?;
        let scripted_upsert = input.read_bool()?;
        let require_alias = input.read_bool()?;
        let split_shard_count_summary = match version.supports(split_version()) {
            true => Some(input.read_vint()?),
            false => None,
        };
        Ok(UpdateRequest {
            parent_task,
            index,
            shard_id,
            timeout,
            concrete_index,
            wait_for_active_shards,
            id,
            routing,
            script,
            retry_on_conflict,
            refresh_policy,
            doc,
            fetch_source,
            upsert,
            doc_as_upsert,
            if_seq_no,
            if_primary_term,
            detect_noop,
            scripted_upsert,
            require_alias,
            split_shard_count_summary,
        })
    }

    /// A single update request's body (UpdateRequest(null, in)), nothing
    /// left after it
    pub fn read_request(body: &[u8], version: TransportVersion) -> Result<UpdateRequest> {
        let mut input = StreamIn::new(body);
        let r = UpdateRequest::read(&mut input, None, version)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the update request has {} bytes left after its end", input.remaining())).into());
        }
        Ok(r)
    }

    /// doWrite: writeThin when `thin`, else writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion, thin: bool) {
        write_parent_task(&self.parent_task, out);
        if thin {
            match &self.shard_id {
                Some(s) if s.index == self.index => out.write_bool(false),
                _ => {
                    out.write_bool(true);
                    out.write_string(&self.index);
                }
            }
        } else {
            out.write_string(&self.index);
            match &self.shard_id {
                Some(s) => {
                    out.write_bool(true);
                    s.write(out);
                }
                None => out.write_bool(false),
            }
        }
        write_time_value(&self.timeout, out);
        out.write_optional_string(self.concrete_index.as_deref());
        out.write_int(self.wait_for_active_shards);
        out.write_string(&self.id);
        out.write_optional_string(self.routing.as_deref());
        match &self.script {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.retry_on_conflict);
        self.refresh_policy.write(out);
        for (i, request) in [&self.doc, &self.upsert].into_iter().enumerate() {
            if i == 1 {
                match &self.fetch_source {
                    Some(f) => {
                        out.write_bool(true);
                        f.write(out, version);
                    }
                    None => out.write_bool(false),
                }
            }
            match request {
                Some(r) => {
                    out.write_bool(true);
                    r.write(out, version, thin);
                }
                None => out.write_bool(false),
            }
        }
        out.write_bool(self.doc_as_upsert);
        out.write_zlong(self.if_seq_no);
        out.write_vlong(self.if_primary_term);
        out.write_bool(self.detect_noop);
        out.write_bool(self.scripted_upsert);
        out.write_bool(self.require_alias);
        if version.supports(split_version()) {
            out.write_vint(self.split_shard_count_summary.unwrap_or(0));
        }
    }
}

/// UpdateResponse.writeTo of a single update: the DocWriteResponse with
/// its shard, then the get result
pub fn write_update_response(response: &DocWriteResponse, shard: &ShardId, out: &mut StreamOut) {
    response.write(Some(shard), out);
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use crate::bulk::ResponseKind;
    use crate::get::WireVersionType;
    use crate::replication::ReplicationHeader;

    fn shard() -> ShardId {
        ShardId { index: "i".to_string(), index_uuid: "u".to_string(), shard: 0 }
    }

    fn doc(shard_id: Option<ShardId>) -> IndexRequest {
        IndexRequest {
            header: ReplicationHeader {
                parent_task: None,
                shard_id,
                wait_for_active_shards: -2,
                timeout: TimeValue::parse("1m", "timeout").unwrap(),
                index: "i".to_string(),
                routed_based_on_cluster_version: 0,
            },
            refresh_policy: WireRefreshPolicy::None,
            id: Some("1".to_string()),
            routing: None,
            content_type: Some(0),
            source: br#"{"f":2}"#.to_vec(),
            op_type: 0,
            version: -3,
            version_type: WireVersionType::Internal,
            pipeline: None,
            final_pipeline: None,
            is_pipeline_resolved: false,
            is_retry: false,
            auto_generated_timestamp: -1,
            if_seq_no: -2,
            if_primary_term: 0,
            require_alias: false,
            dynamic_templates: Vec::new(),
            list_executed_pipelines: false,
            executed_pipelines: None,
            require_data_stream: false,
            include_source_on_error: true,
            tsid: None,
            dynamic_template_params: Vec::new(),
        }
    }

    fn update(shard_id: Option<ShardId>) -> UpdateRequest {
        UpdateRequest {
            parent_task: Some(("n".to_string(), 1)),
            index: "i".to_string(),
            shard_id: shard_id.clone(),
            timeout: TimeValue::parse("1m", "timeout").unwrap(),
            concrete_index: Some("i".to_string()),
            wait_for_active_shards: -2,
            id: "1".to_string(),
            routing: None,
            script: Some(Script {
                script_type: SCRIPT_INLINE,
                lang: Some("painless".to_string()),
                id_or_code: "ctx._source.f++".to_string(),
                options: Generic::Map { linked: false, entries: Vec::new() },
                params: Generic::Map {
                    linked: false,
                    entries: vec![(Generic::String("p".to_string()), Generic::Int(1))],
                },
            }),
            retry_on_conflict: 2,
            refresh_policy: WireRefreshPolicy::Immediate,
            doc: None,
            fetch_source: None,
            upsert: Some(doc(shard_id)),
            doc_as_upsert: false,
            if_seq_no: -2,
            if_primary_term: 0,
            detect_noop: true,
            scripted_upsert: false,
            require_alias: false,
            split_shard_count_summary: Some(1),
        }
    }

    #[test]
    fn update_requests_read_back_thin_and_full() {
        let v = TransportVersion::current();
        let thin = update(Some(shard()));
        let mut out = StreamOut::new();
        thin.write(&mut out, v, true);
        let bytes = out.into_bytes();
        assert_eq!(UpdateRequest::read(&mut StreamIn::new(&bytes), Some(&shard()), v).unwrap(), thin);
        let full = update(Some(shard()));
        let mut out = StreamOut::new();
        full.write(&mut out, v, false);
        assert_eq!(UpdateRequest::read_request(&out.into_bytes(), v).unwrap(), full);
    }

    #[test]
    fn an_update_response_ends_with_its_get_result() {
        let response = DocWriteResponse {
            shard_info: crate::replication::ShardInfo { total: 1, successful: 1 },
            id: "1".to_string(),
            version: 2,
            seq_no: 1,
            primary_term: 1,
            forced_refresh: false,
            result: crate::bulk::RESULT_UPDATED,
            kind: ResponseKind::Update { get: None },
        };
        let mut out = StreamOut::new();
        write_update_response(&response, &shard(), &mut out);
        assert_eq!(out.into_bytes(), [1, 1, 0, 1, b'i', 1, b'u', 0, 1, b'1', 4, 2, 1, 0, 1, 0]);
    }
}
