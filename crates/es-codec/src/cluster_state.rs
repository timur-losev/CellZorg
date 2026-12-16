// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/gateway/PersistedClusterStateService.java
//   server/src/main/java/org/elasticsearch/common/compress/DeflateCompressor.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Reads the persisted cluster state (data/_state, a Lucene index):
// documents of type global / index (keyed by index_uuid) / mapping (keyed
// by mapping_hash), each a paged "data" blob = DeflateCompressor("DFL\0" +
// raw deflate) over SMILE. Pages of one key are concatenated in page order
// before decompression, exactly like consumeFromType.

use std::collections::BTreeMap;
use std::path::Path;

use core_codec_lucene::reader::SegmentHandle;
use core_codec_lucene::stored_fields::StoredValue;
use serde_json::Value;

use crate::smile;

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

pub const DEFLATE_HEADER: &[u8] = b"DFL\0";

/// CompressorFactory.COMPRESSOR.uncompress: "DFL\0" + raw deflate stream.
pub fn uncompress(data: &[u8]) -> Result<Vec<u8>, BoxErr> {
    let body = data
        .strip_prefix(DEFLATE_HEADER)
        .ok_or("compressed blob without DFL header")?;
    miniz_oxide::inflate::decompress_to_vec(body).map_err(|e| format!("inflate failed: {e:?}").into())
}

/// Decode an XContent blob that may be compressed and may be SMILE or JSON.
pub fn decode_xcontent(data: &[u8]) -> Result<Value, BoxErr> {
    let plain = if data.starts_with(DEFLATE_HEADER) { uncompress(data)? } else { data.to_vec() };
    if plain.starts_with(b":)\n") {
        Ok(smile::decode(&plain)?)
    } else {
        Ok(serde_json::from_slice(&plain)?)
    }
}

#[derive(Debug)]
pub struct IndexState {
    pub name: String,
    pub uuid: String,
    /// decoded IndexMetadata body (settings, mappings_hash, ...)
    pub metadata: Value,
    /// resolved mapping source ({"_doc": {"properties": ...}} or similar)
    pub mapping: Option<Value>,
}

#[derive(Debug)]
pub struct ClusterState {
    pub global: Option<Value>,
    pub indices: Vec<IndexState>,
}

pub fn read(state_dir: &Path) -> Result<ClusterState, BoxErr> {
    // key -> (page -> bytes); key = ("global"|"index"|"mapping", id)
    let mut pages: BTreeMap<(String, String), BTreeMap<i64, Vec<u8>>> = BTreeMap::new();
    for seg in SegmentHandle::open_all(state_dir)? {
        let live = seg.hard_live_docs()?;
        let docs = seg.stored_documents()?;
        for (doc_id, doc) in docs.iter().enumerate() {
            if live.as_ref().is_some_and(|l| !l[doc_id]) {
                continue;
            }
            let mut kind = ("global".to_string(), "global".to_string());
            let (mut page, mut data) = (0i64, Vec::new());
            for sf in doc {
                let name = seg
                    .fields
                    .iter()
                    .find(|f| f.number == sf.field_number)
                    .map(|f| f.name.as_str())
                    .unwrap_or("");
                match (name, &sf.value) {
                    ("index_uuid", StoredValue::Str(s)) => kind = ("index".into(), s.clone()),
                    ("mapping_hash", StoredValue::Str(s)) => kind = ("mapping".into(), s.clone()),
                    ("page", StoredValue::Int(p)) => page = *p as i64,
                    ("data", StoredValue::Binary(b)) => data = b.clone(),
                    _ => {}
                }
            }
            pages.entry(kind).or_default().insert(page, data);
        }
    }

    let mut decoded: BTreeMap<(String, String), Value> = BTreeMap::new();
    for (key, by_page) in pages {
        let blob: Vec<u8> = by_page.into_values().flatten().collect();
        decoded.insert(key, decode_xcontent(&blob)?);
    }

    // mapping docs: {"content": <compressed mapping source>} keyed by hash
    let mut mappings: BTreeMap<String, Value> = BTreeMap::new();
    for ((kind, hash), v) in &decoded {
        if kind == "mapping" {
            let content = v.get("content").and_then(Value::as_str).ok_or("mapping doc without content")?;
            let raw = base64_std_decode(content)?;
            mappings.insert(hash.clone(), decode_xcontent(&raw)?);
        }
    }

    let mut indices = Vec::new();
    for ((kind, uuid), v) in &decoded {
        if kind != "index" {
            continue;
        }
        let obj = v.as_object().ok_or("index metadata is not an object")?;
        let (name, metadata) = obj.iter().next().ok_or("empty index metadata")?;
        // gateway-context IndexMetadata references its mapping by hash
        let mapping = metadata
            .get("mappings_hash")
            .and_then(Value::as_str)
            .and_then(|h| mappings.get(h).cloned());
        indices.push(IndexState { name: name.clone(), uuid: uuid.clone(), metadata: metadata.clone(), mapping });
    }
    let global = decoded.remove(&("global".to_string(), "global".to_string()));
    Ok(ClusterState { global, indices })
}

pub fn base64_std_decode(s: &str) -> Result<Vec<u8>, BoxErr> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return Err(format!("bad base64 byte {c}").into()),
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}
