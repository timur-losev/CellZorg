// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/gateway/MetadataStateFormat.java
//   server/src/main/java/org/elasticsearch/index/shard/ShardStateMetadata.java
//   server/src/main/java/org/elasticsearch/cluster/routing/AllocationId.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/seqno/RetentionLeases.java (FORMAT, toXContent)
//   server/src/main/java/org/elasticsearch/index/seqno/RetentionLease.java (toXContent)
//
// Checksummed Smile state files `<prefix><generation>.st` under a `_state`
// directory: Lucene codec header "state" version 2 (LE_VERSION), the
// XContentType ordinal as a little-endian int (SMILE = 1), the Smile body of
// one object, CRC32 footer. A write goes to `<name>.tmp`, is fsynced, renamed
// into place, and (writeAndCleanup) every other file with the prefix is
// removed afterwards.
//
// JVM artifacts not carried over: the multi-location copy (one data path
// per node here) and the IndexOutputOutputStream close-suppression wrapper.

use std::path::{Path, PathBuf};

use core_codec_lucene::codec_util;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use serde_json::Value;

use crate::smile_gen::SmileGenerator;

pub const STATE_DIR_NAME: &str = "_state";
pub const STATE_FILE_EXTENSION: &str = ".st";
const STATE_FILE_CODEC: &str = "state";
const MIN_COMPATIBLE_STATE_FILE_VERSION: i32 = 1;
const LE_VERSION: i32 = 2;
const CURRENT_VERSION: i32 = LE_VERSION;
/// XContentType.SMILE.index()
const SMILE_FORMAT_INDEX: i32 = 1;

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// File bytes of one state document; `body` writes the fields between the
/// outer startObject/endObject.
pub fn encode(body: impl FnOnce(&mut SmileGenerator)) -> Vec<u8> {
    let mut g = SmileGenerator::new();
    g.start_object();
    body(&mut g);
    g.end_object();
    let mut out = Output::new();
    out.write_header(STATE_FILE_CODEC, CURRENT_VERSION);
    out.write_le_i32(SMILE_FORMAT_INDEX);
    out.write_bytes(&g.finish());
    out.write_footer();
    out.buf
}

/// Verify checksum and header, return the decoded Smile document.
pub fn decode(file: &[u8]) -> Result<Value, BoxErr> {
    codec_util::check_footer(file)?;
    let mut input = ByteSliceInput::new(file);
    let version =
        codec_util::check_header(&mut input, STATE_FILE_CODEC, MIN_COMPATIBLE_STATE_FILE_VERSION, CURRENT_VERSION)?;
    let format = if version < LE_VERSION { input.read_be_i32()? } else { input.read_le_i32()? };
    if format != SMILE_FORMAT_INDEX {
        return Err(format!("expected state to be SMILE format but was xcontent type {format}").into());
    }
    let start = input.position();
    let end = file.len() - 16; // CodecUtil.footerLength()
    Ok(crate::smile::decode(&file[start..end])?)
}

fn generation_of(prefix: &str, file_name: &str) -> Option<u64> {
    let rest = file_name.strip_prefix(prefix)?;
    let digits = rest.strip_suffix(STATE_FILE_EXTENSION).unwrap_or(rest);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Highest generation of `prefix` files in `<location>/_state`, -1 if none.
pub fn find_max_generation(prefix: &str, location: &Path) -> std::io::Result<i64> {
    let dir = location.join(STATE_DIR_NAME);
    let mut max = -1i64;
    if dir.exists() {
        for e in std::fs::read_dir(&dir)? {
            let name = e?.file_name();
            if let Some(g) = generation_of(prefix, &name.to_string_lossy()) {
                max = max.max(g as i64);
            }
        }
    }
    Ok(max)
}

pub fn state_file_name(prefix: &str, generation: u64) -> String {
    format!("{prefix}{generation}{STATE_FILE_EXTENSION}")
}

/// MetadataStateFormat.writeAndCleanup for one location: write generation
/// max+1 atomically, then delete every other `prefix` file. Returns the new
/// generation.
pub fn write_and_cleanup(prefix: &str, location: &Path, bytes: &[u8]) -> std::io::Result<u64> {
    let generation = (find_max_generation(prefix, location)? + 1) as u64;
    let dir = location.join(STATE_DIR_NAME);
    std::fs::create_dir_all(&dir)?;
    let file_name = state_file_name(prefix, generation);
    let tmp = dir.join(format!("{file_name}.tmp"));
    let result = (|| {
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, dir.join(&file_name))?;
        fsync_dir(&dir)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    cleanup_old_files(prefix, &dir, &file_name);
    Ok(generation)
}

fn cleanup_old_files(prefix: &str, dir: &Path, keep: &str) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && name != keep {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Directory metadata fsync (IOUtils.fsync on a directory); not possible on
/// Windows, where Elasticsearch skips it as well.
pub fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// The newest `prefix` state in `<location>/_state`: (generation, path, document).
pub fn load_latest(prefix: &str, location: &Path) -> Result<Option<(u64, PathBuf, Value)>, BoxErr> {
    let max = find_max_generation(prefix, location)?;
    if max < 0 {
        return Ok(None);
    }
    let path = location.join(STATE_DIR_NAME).join(state_file_name(prefix, max as u64));
    let doc = decode(&std::fs::read(&path)?)?;
    Ok(Some((max as u64, path, doc)))
}

// ---------------------------------------------------------------- shard state

pub const SHARD_STATE_PREFIX: &str = "state-";

#[derive(Debug, Clone, PartialEq)]
pub struct ShardStateMetadata {
    pub primary: bool,
    pub index_uuid: String,
    /// AllocationId: (id, relocation_id)
    pub allocation_id: Option<(String, Option<String>)>,
}

impl ShardStateMetadata {
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(|g| {
            g.field_bool("primary", self.primary);
            g.field_string("index_uuid", &self.index_uuid);
            if let Some((id, relocation)) = &self.allocation_id {
                g.field_name("allocation_id").start_object();
                g.field_string("id", id);
                if let Some(r) = relocation {
                    g.field_string("relocation_id", r);
                }
                g.end_object();
            }
        })
    }

    pub fn from_document(v: &Value) -> Result<Self, BoxErr> {
        let obj = v.as_object().ok_or("shard state must be an object")?;
        let mut primary = None;
        let mut index_uuid = "_na_".to_string(); // IndexMetadata.INDEX_UUID_NA_VALUE
        let mut allocation_id = None;
        for (k, v) in obj {
            match (k.as_str(), v) {
                ("primary", Value::Bool(b)) => primary = Some(*b),
                ("index_uuid", Value::String(s)) => index_uuid = s.clone(),
                ("allocation_id", Value::Object(a)) => {
                    let id = a.get("id").and_then(Value::as_str).ok_or("allocation_id without id")?;
                    let relocation = a.get("relocation_id").and_then(Value::as_str).map(str::to_string);
                    allocation_id = Some((id.to_string(), relocation));
                }
                _ => return Err(format!("unexpected field in shard state [{k}]").into()),
            }
        }
        let primary = primary.ok_or("missing value for [primary] in shard state")?;
        Ok(ShardStateMetadata { primary, index_uuid, allocation_id })
    }
}

// ----------------------------------------------------------- retention leases

pub const RETENTION_LEASES_PREFIX: &str = "retention-leases-";

#[derive(Debug, Clone, PartialEq)]
pub struct RetentionLease {
    pub id: String,
    pub retaining_sequence_number: i64,
    pub timestamp: i64,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RetentionLeases {
    pub primary_term: i64,
    pub version: i64,
    /// in insertion order (the Java collection is a LinkedHashMap by id)
    pub leases: Vec<RetentionLease>,
}

impl RetentionLeases {
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(|g| {
            g.field_long("primary_term", self.primary_term);
            g.field_long("version", self.version);
            g.field_name("leases").start_array();
            for l in &self.leases {
                g.start_object();
                g.field_string("id", &l.id);
                g.field_long("retaining_sequence_number", l.retaining_sequence_number);
                g.field_long("timestamp", l.timestamp);
                g.field_string("source", &l.source);
                g.end_object();
            }
            g.end_array();
        })
    }

    pub fn from_document(v: &Value) -> Result<Self, BoxErr> {
        let long = |o: &Value, k: &str| o.get(k).and_then(Value::as_i64).ok_or_else(|| format!("missing [{k}]"));
        let string = |o: &Value, k: &str| {
            o.get(k).and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("missing [{k}]"))
        };
        let mut leases = Vec::new();
        for l in v.get("leases").and_then(Value::as_array).ok_or("missing [leases]")? {
            leases.push(RetentionLease {
                id: string(l, "id")?,
                retaining_sequence_number: long(l, "retaining_sequence_number")?,
                timestamp: long(l, "timestamp")?,
                source: string(l, "source")?,
            });
        }
        Ok(RetentionLeases { primary_term: long(v, "primary_term")?, version: long(v, "version")?, leases })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/state").join(name)).unwrap()
    }

    #[test]
    fn shard_state_matches_elasticsearch_file() {
        let es = fixture("shard-state-0.st");
        let doc = decode(&es).unwrap();
        let state = ShardStateMetadata::from_document(&doc).unwrap();
        assert!(state.primary);
        assert_eq!(state.to_bytes(), es);
    }

    #[test]
    fn retention_leases_match_elasticsearch_files() {
        for name in ["retention-leases-1.st", "probe-retention-leases-1.st"] {
            let es = fixture(name);
            let leases = RetentionLeases::from_document(&decode(&es).unwrap()).unwrap();
            assert_eq!(leases.leases.len(), 1);
            assert!(leases.leases[0].id.starts_with("peer_recovery/"));
            assert_eq!(leases.to_bytes(), es, "{name}");
        }
    }

    #[test]
    fn generations_and_cleanup() {
        let dir = std::env::temp_dir().join(format!("cz-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = ShardStateMetadata { primary: true, index_uuid: "u".into(), allocation_id: None };
        assert_eq!(write_and_cleanup(SHARD_STATE_PREFIX, &dir, &s.to_bytes()).unwrap(), 0);
        assert_eq!(write_and_cleanup(SHARD_STATE_PREFIX, &dir, &s.to_bytes()).unwrap(), 1);
        let names: Vec<String> =
            std::fs::read_dir(dir.join("_state")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names, vec!["state-1.st".to_string()]);
        let (generation, _, doc) = load_latest(SHARD_STATE_PREFIX, &dir).unwrap().unwrap();
        assert_eq!(generation, 1);
        assert_eq!(ShardStateMetadata::from_document(&doc).unwrap(), s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
