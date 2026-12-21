// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotInfo.java
//     (fromXContentInternal, toXContent in the SNAPSHOT context,
//     IndexSnapshotDetails)
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotShardFailure.java
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotFeatureInfo.java
//   server/src/main/java/org/elasticsearch/snapshots/SnapshotState.java
//
// A snapshot's metadata as its snap-<uuid>.dat blob holds it: the body
// {"snapshot":{...}} of BlobStoreRepository.SNAPSHOT_FORMAT.

use es_codec::smile_gen::SmileGenerator;
use serde_json::{Map, Value};

use crate::errors::EsException;

/// SnapshotState, by its name
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotState {
    InProgress,
    Success,
    Failed,
    Partial,
    Incompatible,
}

impl SnapshotState {
    pub fn name(self) -> &'static str {
        match self {
            SnapshotState::InProgress => "IN_PROGRESS",
            SnapshotState::Success => "SUCCESS",
            SnapshotState::Failed => "FAILED",
            SnapshotState::Partial => "PARTIAL",
            SnapshotState::Incompatible => "INCOMPATIBLE",
        }
    }

    /// SnapshotState.value(): the byte RepositoryData stores
    pub fn value(self) -> u8 {
        match self {
            SnapshotState::InProgress => 0,
            SnapshotState::Success => 1,
            SnapshotState::Failed => 2,
            SnapshotState::Partial => 3,
            SnapshotState::Incompatible => 4,
        }
    }

    /// SnapshotState.fromValue
    pub fn from_value(v: u8) -> Option<SnapshotState> {
        [Self::InProgress, Self::Success, Self::Failed, Self::Partial, Self::Incompatible].into_iter().find(|s| s.value() == v)
    }

    /// SnapshotState.valueOf
    pub fn from_name(name: &str) -> Option<SnapshotState> {
        [Self::InProgress, Self::Success, Self::Failed, Self::Partial, Self::Incompatible].into_iter().find(|s| s.name() == name)
    }

    /// SnapshotState.completed()
    pub fn completed(self) -> bool {
        matches!(self, SnapshotState::Success | SnapshotState::Partial | SnapshotState::Failed)
    }
}

/// SnapshotShardFailure
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotShardFailure {
    pub index: String,
    /// IndexMetadata.INDEX_UUID_NA_VALUE when the blob has none
    pub index_uuid: String,
    pub shard_id: i32,
    pub reason: Option<String>,
    pub node_id: Option<String>,
    /// a RestStatus name
    pub status: String,
}

/// SnapshotFeatureInfo
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotFeatureInfo {
    pub feature_name: String,
    pub indices: Vec<String>,
}

/// SnapshotInfo.IndexSnapshotDetails
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IndexSnapshotDetails {
    pub shard_count: i32,
    pub size_in_bytes: i64,
    pub max_segments_per_shard: i32,
}

/// SnapshotInfo as the repository stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotInfo {
    pub name: String,
    pub uuid: String,
    /// an IndexVersion id
    pub version_id: i32,
    pub indices: Vec<String>,
    pub data_streams: Vec<String>,
    pub state: SnapshotState,
    pub reason: Option<String>,
    pub include_global_state: Option<bool>,
    /// a HashMap in Elasticsearch, whatever order its keys come in
    pub user_metadata: Option<Map<String, Value>>,
    pub start_time: i64,
    pub end_time: i64,
    pub total_shards: i32,
    pub successful_shards: i32,
    pub shard_failures: Vec<SnapshotShardFailure>,
    pub feature_states: Vec<SnapshotFeatureInfo>,
    /// a HashMap in Elasticsearch, keyed by index name
    pub index_details: Vec<(String, IndexSnapshotDetails)>,
}

/// IndexMetadata.INDEX_UUID_NA_VALUE
const INDEX_UUID_NA_VALUE: &str = "_na_";

fn corrupt(msg: impl Into<String>) -> EsException {
    EsException::new("parsing_exception", msg.into(), 400)
}

fn text(v: &Value, field: &str) -> Result<String, EsException> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(corrupt(format!("[{field}] expected a value but found [{v}]"))),
    }
}

fn long(v: &Value, field: &str) -> Result<i64, EsException> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).ok_or_else(|| corrupt(format!("[{field}] is not a number"))),
        Value::String(s) => s.parse().map_err(|_| corrupt(format!("[{field}] is not a number"))),
        _ => Err(corrupt(format!("[{field}] is not a number"))),
    }
}

fn strings(v: &Value, field: &str) -> Result<Vec<String>, EsException> {
    match v {
        Value::Array(items) => items.iter().map(|x| text(x, field)).collect(),
        Value::Null => Ok(Vec::new()),
        _ => Err(corrupt(format!("[{field}] expected an array"))),
    }
}

impl SnapshotInfo {
    /// SnapshotInfo.fromXContentInternal over the blob's body.
    pub fn from_xcontent(body: &Value) -> Result<SnapshotInfo, EsException> {
        let snapshot = body
            .as_object()
            .and_then(|o| o.get("snapshot"))
            .and_then(Value::as_object)
            .ok_or_else(|| corrupt("Failed to parse object: expecting field with name [snapshot]"))?;
        let mut info = SnapshotInfo {
            name: String::new(),
            uuid: String::new(),
            version_id: es_codec::index_metadata::INDEX_VERSION_CURRENT,
            indices: Vec::new(),
            data_streams: Vec::new(),
            state: SnapshotState::InProgress,
            reason: None,
            include_global_state: None,
            user_metadata: None,
            start_time: 0,
            end_time: 0,
            total_shards: 0,
            successful_shards: 0,
            shard_failures: Vec::new(),
            feature_states: Vec::new(),
            index_details: Vec::new(),
        };
        let mut name = None;
        let mut uuid = None;
        for (field, v) in snapshot {
            match field.as_str() {
                "name" => name = Some(text(v, field)?),
                "uuid" => uuid = Some(text(v, field)?),
                "state" => {
                    let s = text(v, field)?;
                    info.state = SnapshotState::from_name(&s).ok_or_else(|| {
                        EsException::illegal_argument(format!("No enum constant org.elasticsearch.snapshots.SnapshotState.{s}"))
                    })?;
                }
                "reason" => info.reason = Some(text(v, field)?),
                "start_time" => info.start_time = long(v, field)?,
                "end_time" => info.end_time = long(v, field)?,
                "total_shards" => info.total_shards = long(v, field)? as i32,
                "successful_shards" => info.successful_shards = long(v, field)? as i32,
                "version_id" => info.version_id = long(v, field)? as i32,
                "include_global_state" => info.include_global_state = v.as_bool(),
                "data_streams" => info.data_streams = strings(v, field)?,
                "indices" => info.indices = strings(v, field)?,
                "failures" => {
                    for f in v.as_array().into_iter().flatten() {
                        info.shard_failures.push(shard_failure(f)?);
                    }
                }
                "feature_states" => {
                    for f in v.as_array().into_iter().flatten() {
                        let name = f.get("feature_name").map(|x| text(x, "feature_name")).transpose()?;
                        let indices = f.get("indices").map(|x| strings(x, "indices")).transpose()?;
                        match (name, indices) {
                            (Some(feature_name), Some(indices)) => info.feature_states.push(SnapshotFeatureInfo { feature_name, indices }),
                            _ => return Err(corrupt("Failed to build [feature_info] after last required field arrived")),
                        }
                    }
                }
                "metadata" => match v {
                    Value::Null => {}
                    Value::Object(m) => info.user_metadata = Some(m.clone()),
                    _ => return Err(corrupt(format!("Failed to parse object: expecting token of type [START_OBJECT] but found [{v}]"))),
                },
                "index_details" => {
                    let m = v.as_object().ok_or_else(|| corrupt("Failed to parse object: expecting token of type [START_OBJECT]"))?;
                    for (index, d) in m {
                        let get = |k: &str| d.get(k).map(|x| long(x, k)).transpose();
                        match (get("shard_count")?, get("size_in_bytes")?, get("max_segments_per_shard")?) {
                            (Some(c), Some(s), Some(m)) => info.index_details.push((
                                index.clone(),
                                IndexSnapshotDetails { shard_count: c as i32, size_in_bytes: s, max_segments_per_shard: m as i32 },
                            )),
                            _ => return Err(corrupt("Failed to build [IndexSnapshotDetails] after last required field arrived")),
                        }
                    }
                }
                // probably created by a newer version: ignored
                _ => {}
            }
        }
        info.name = name.unwrap_or_default();
        // the old format had no uuid
        info.uuid = uuid.unwrap_or_else(|| info.name.clone());
        Ok(info)
    }

    /// SnapshotInfo.toXContent in the SNAPSHOT context, as the blob's body.
    pub fn to_smile(&self) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object().field_name("snapshot").start_object();
        g.field_string("name", &self.name).field_string("uuid", &self.uuid);
        g.field_name("version_id").int(self.version_id);
        g.field_name("indices").start_array();
        for i in &self.indices {
            g.string(i);
        }
        g.end_array().field_name("data_streams").start_array();
        for d in &self.data_streams {
            g.string(d);
        }
        g.end_array();
        g.field_string("state", self.state.name());
        if let Some(r) = &self.reason {
            g.field_string("reason", r);
        }
        if let Some(b) = self.include_global_state {
            g.field_bool("include_global_state", b);
        }
        if let Some(m) = &self.user_metadata {
            g.field_name("metadata");
            smile_value(&mut g, &Value::Object(m.clone()));
        }
        g.field_long("start_time", self.start_time).field_long("end_time", self.end_time);
        g.field_name("total_shards").int(self.total_shards);
        g.field_name("successful_shards").int(self.successful_shards);
        g.field_name("failures").start_array();
        for f in &self.shard_failures {
            g.start_object().field_string("index", &f.index).field_string("index_uuid", &f.index_uuid);
            g.field_name("shard_id").int(f.shard_id);
            g.field_name("reason");
            match &f.reason {
                Some(r) => g.string(r),
                None => g.null(),
            };
            if let Some(n) = &f.node_id {
                g.field_string("node_id", n);
            }
            g.field_string("status", &f.status).end_object();
        }
        g.end_array().field_name("feature_states").start_array();
        for f in &self.feature_states {
            g.start_object().field_string("feature_name", &f.feature_name).field_name("indices").start_array();
            for i in &f.indices {
                g.string(i);
            }
            g.end_array().end_object();
        }
        g.end_array().field_name("index_details").start_object();
        for (index, d) in &self.index_details {
            g.field_name(index).start_object();
            g.field_name("shard_count").int(d.shard_count);
            g.field_long("size_in_bytes", d.size_in_bytes);
            g.field_name("max_segments_per_shard").int(d.max_segments_per_shard);
            g.end_object();
        }
        g.end_object().end_object().end_object();
        g.finish()
    }

    /// SnapshotInfo.failedShards()
    pub fn failed_shards(&self) -> i32 {
        self.total_shards - self.successful_shards
    }
}

/// SnapshotShardFailure.SNAPSHOT_SHARD_FAILURE_PARSER
fn shard_failure(v: &Value) -> Result<SnapshotShardFailure, EsException> {
    let get = |k: &str| v.get(k).filter(|x| !x.is_null()).map(|x| text(x, k)).transpose();
    let index = get("index")?.ok_or_else(|| EsException::new("parse_exception", "index name was not set", 400))?;
    let shard_id = v
        .get("shard_id")
        .map(|x| long(x, "shard_id"))
        .transpose()?
        .ok_or_else(|| EsException::new("parse_exception", "index shard was not set", 400))?;
    Ok(SnapshotShardFailure {
        index,
        index_uuid: get("index_uuid")?.unwrap_or_else(|| INDEX_UUID_NA_VALUE.to_string()),
        shard_id: shard_id as i32,
        reason: get("reason")?,
        node_id: get("node_id")?,
        status: get("status")?.unwrap_or_else(|| "INTERNAL_SERVER_ERROR".to_string()),
    })
}

/// A JSON tree written as SMILE (XContentBuilder.map / value).
fn smile_value(g: &mut SmileGenerator, v: &Value) {
    match v {
        Value::Null => {
            g.null();
        }
        Value::Bool(b) => {
            g.bool(*b);
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                match i32::try_from(i) {
                    Ok(i) => g.int(i),
                    Err(_) => g.long(i),
                };
            } else {
                g.double(n.as_f64().unwrap_or(0.0));
            }
        }
        Value::String(s) => {
            g.string(s);
        }
        Value::Array(items) => {
            g.start_array();
            for x in items {
                smile_value(g, x);
            }
            g.end_array();
        }
        Value::Object(m) => {
            g.start_object();
            for (k, x) in m {
                g.field_name(k);
                smile_value(g, x);
            }
            g.end_object();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_blob() {
        let mut meta = Map::new();
        meta.insert("taken_by".into(), Value::from("x"));
        let info = SnapshotInfo {
            name: "s1".into(),
            uuid: "u1".into(),
            version_id: 9_127_000,
            indices: vec!["a".into()],
            data_streams: vec![],
            state: SnapshotState::Partial,
            reason: None,
            include_global_state: Some(true),
            user_metadata: Some(meta),
            start_time: 5,
            end_time: 9,
            total_shards: 2,
            successful_shards: 1,
            shard_failures: vec![SnapshotShardFailure {
                index: "a".into(),
                index_uuid: "iu".into(),
                shard_id: 1,
                reason: Some("boom".into()),
                node_id: Some("n".into()),
                status: "INTERNAL_SERVER_ERROR".into(),
            }],
            feature_states: vec![SnapshotFeatureInfo { feature_name: "f".into(), indices: vec![".f".into()] }],
            index_details: vec![("a".into(), IndexSnapshotDetails { shard_count: 2, size_in_bytes: 100, max_segments_per_shard: 1 })],
        };
        let blob = crate::blob_store_format::serialize(crate::blob_store_format::SNAPSHOT_CODEC, &info.to_smile(), true);
        let body = crate::blob_store_format::deserialize(crate::blob_store_format::SNAPSHOT_CODEC, &blob).unwrap();
        assert_eq!(SnapshotInfo::from_xcontent(&body).unwrap(), info);
    }

    #[test]
    fn old_blobs_take_the_name_as_uuid() {
        let body: Value = serde_json::from_str(r#"{"snapshot":{"name":"old","state":"SUCCESS","future":{"x":1}}}"#).unwrap();
        let info = SnapshotInfo::from_xcontent(&body).unwrap();
        assert_eq!(info.uuid, "old");
        assert_eq!(info.state, SnapshotState::Success);
    }
}
