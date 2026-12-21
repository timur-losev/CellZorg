// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshot.java (FileInfo,
//     toXContent, fromXContent)
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshots.java
//   index/snapshots/blobstore/SnapshotFiles.java
//   index/store/StoreFileMetadata.java (hashEqualsContents, isSame)
//
// A shard's files in a snapshot repository. Each snapshot of a shard
// writes indices/<index id>/<shard>/snap-<snapshot uuid>.dat (the files
// that snapshot holds) and a new index-<generation> blob beside it (every
// snapshot of the shard with the files it uses); a file's data is the
// blob named after it ("__" + uuid), split into ".partN" blobs past the
// repository's chunk size. A file whose metadata hash is its whole
// content ("v__" + uuid, segments_N and .si files) has no data blob.

use serde_json::{Map, Value};

use es_codec::smile_gen::SmileGenerator;

use crate::errors::EsException;

/// BlobStoreRepository.VIRTUAL_DATA_BLOB_PREFIX
pub const VIRTUAL_DATA_BLOB_PREFIX: &str = "v__";
/// BlobStoreRepository.UPLOADED_DATA_BLOB_PREFIX
pub const UPLOADED_DATA_BLOB_PREFIX: &str = "__";

/// BlobStoreIndexShardSnapshot.FileInfo with its StoreFileMetadata
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    /// the blob name
    pub name: String,
    /// the Lucene file name
    pub physical_name: String,
    pub length: i64,
    /// the footer checksum in base 36 (Store.digestToString)
    pub checksum: String,
    pub part_size: Option<i64>,
    pub written_by: String,
    /// the file's content for segments_N and .si files, else empty
    pub meta_hash: Vec<u8>,
    /// empty when unavailable (never written)
    pub writer_uuid: Vec<u8>,
}

impl FileInfo {
    fn part_bytes_max(&self) -> i64 {
        match self.part_size {
            Some(p) if p > 0 => p,
            _ => i64::MAX,
        }
    }

    /// FileInfo.numberOfParts
    pub fn number_of_parts(&self) -> i64 {
        if self.length == 0 {
            1
        } else {
            1 + (self.length - 1) / self.part_bytes_max()
        }
    }

    /// FileInfo.partName
    pub fn part_name(&self, part: i64) -> String {
        if self.number_of_parts() > 1 {
            format!("{}.part{part}", self.name)
        } else {
            self.name.clone()
        }
    }

    /// FileInfo.partBytes
    pub fn part_bytes(&self, part: i64) -> i64 {
        let max = self.part_bytes_max();
        if part + 1 < self.number_of_parts() {
            max
        } else {
            self.length - max * (self.number_of_parts() - 1)
        }
    }

    /// StoreFileMetadata.hashEqualsContents: the hash is the whole file
    pub fn hash_equals_contents(&self) -> bool {
        self.meta_hash.len() as i64 == self.length && self.length >= 16 && {
            let at = self.meta_hash.len() - 8;
            let checksum = i64::from_be_bytes(self.meta_hash[at..].try_into().expect("8 bytes"));
            to_base36(checksum) == self.checksum
        }
    }

    /// StoreFileMetadata.isSame: the same file of the same writer
    pub fn is_same(&self, other: &FileInfo) -> bool {
        if self.checksum != other.checksum || self.length != other.length {
            return false;
        }
        if self.hash_equals_contents() {
            return self.meta_hash == other.meta_hash;
        }
        if !self.writer_uuid.is_empty() && !other.writer_uuid.is_empty() {
            return self.writer_uuid == other.writer_uuid;
        }
        self.meta_hash == other.meta_hash
    }

    /// FileInfo.toXContent
    fn write(&self, g: &mut SmileGenerator) {
        g.start_object();
        g.field_string("name", &self.name).field_string("physical_name", &self.physical_name);
        g.field_long("length", self.length).field_string("checksum", &self.checksum);
        if let Some(p) = self.part_size {
            g.field_long("part_size", p);
        }
        g.field_string("written_by", &self.written_by);
        if !self.meta_hash.is_empty() {
            g.field_name("meta_hash").binary(&self.meta_hash);
        }
        if !self.writer_uuid.is_empty() {
            g.field_name("writer_uuid").binary(&self.writer_uuid);
        }
        g.end_object();
    }

    /// FileInfo.fromXContent
    fn parse(v: &Value) -> Result<FileInfo, EsException> {
        let o = v.as_object().ok_or_else(|| parse_error("a file is not an object"))?;
        let mut name = None;
        let mut physical_name = None;
        let mut length = -1;
        let mut checksum = None;
        let mut part_size = None;
        let mut written_by = None;
        let mut meta_hash = Vec::new();
        let mut writer_uuid = Vec::new();
        for (k, x) in o {
            match k.as_str() {
                "name" => name = text(x),
                "physical_name" => physical_name = text(x),
                "length" => length = long(x)?,
                "checksum" => checksum = text(x),
                "part_size" => part_size = Some(long(x)?),
                "written_by" => written_by = text(x),
                "meta_hash" => meta_hash = binary(x)?,
                "writer_uuid" => {
                    writer_uuid = binary(x)?;
                    if writer_uuid.is_empty() {
                        return Err(parse_error("invalid (empty) writer uuid"));
                    }
                }
                other => return Err(parse_error(format!("unknown field [{other}]"))),
            }
        }
        let name = name.ok_or_else(|| parse_error("missing or invalid file name [null]"))?;
        let physical_name = physical_name.ok_or_else(|| parse_error("missing or invalid physical file name [null]"))?;
        if length < 0 {
            return Err(parse_error("missing or invalid file length"));
        }
        let written_by = written_by.ok_or_else(|| parse_error("missing or invalid written_by [null]"))?;
        let checksum = checksum.ok_or_else(|| parse_error(format!("missing checksum for name [{name}]")))?;
        Ok(FileInfo { name, physical_name, length, checksum, part_size, written_by, meta_hash, writer_uuid })
    }
}

/// FileInfo.canonicalName: a part blob's file blob name
pub fn canonical_name(blob: &str) -> &str {
    blob.find(".part").map_or(blob, |at| &blob[..at])
}

/// Long.toString(v, 36)
pub fn to_base36(v: i64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if v == 0 {
        return "0".into();
    }
    let negative = v < 0;
    let mut n = (v as i128).unsigned_abs();
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    if negative {
        out.push(b'-');
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

fn parse_error(msg: impl Into<String>) -> EsException {
    EsException::new("parse_exception", msg, 400)
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn long(v: &Value) -> Result<i64, EsException> {
    match v {
        Value::Number(n) => n.as_i64().ok_or_else(|| parse_error("not a long")),
        Value::String(s) => s.parse().map_err(|_| parse_error(format!("For input string: \"{s}\""))),
        _ => Err(parse_error("not a number")),
    }
}

/// binary values read back as their base64 text
fn binary(v: &Value) -> Result<Vec<u8>, EsException> {
    match v {
        Value::String(s) => es_codec::cluster_state::base64_std_decode(s).map_err(|e| parse_error(e.to_string())),
        _ => Err(parse_error("not a binary value")),
    }
}

/// BlobStoreIndexShardSnapshot: one snapshot of a shard
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardSnapshot {
    pub snapshot: String,
    pub start_time: i64,
    pub time: i64,
    pub incremental_file_count: i32,
    pub incremental_size: i64,
    pub files: Vec<FileInfo>,
}

impl ShardSnapshot {
    /// BlobStoreIndexShardSnapshot.toXContent, as the blob's body
    pub fn to_smile(&self) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object();
        g.field_string("name", &self.snapshot);
        // pre-8.9.0 versions require it present and non-negative
        g.field_name("index_version").int(0);
        g.field_long("start_time", self.start_time).field_long("time", self.time);
        g.field_name("number_of_files").int(self.incremental_file_count);
        g.field_long("total_size", self.incremental_size);
        g.field_name("files").start_array();
        for f in &self.files {
            f.write(&mut g);
        }
        g.end_array().end_object();
        g.finish()
    }

    /// BlobStoreIndexShardSnapshot.fromXContent
    pub fn from_xcontent(v: &Value) -> Result<ShardSnapshot, EsException> {
        let o = v.as_object().ok_or_else(|| parse_error("a shard snapshot is not an object"))?;
        let mut s = ShardSnapshot { snapshot: String::new(), start_time: 0, time: 0, incremental_file_count: 0, incremental_size: 0, files: vec![] };
        let mut name = None;
        for (k, x) in o {
            match k.as_str() {
                "name" => name = text(x),
                "index_version" | "index-version" => {
                    long(x)?;
                }
                "start_time" => s.start_time = long(x)?,
                "time" => s.time = long(x)?,
                "number_of_files" => s.incremental_file_count = long(x)? as i32,
                "total_size" => s.incremental_size = long(x)?,
                "files" => {
                    for f in x.as_array().into_iter().flatten() {
                        s.files.push(FileInfo::parse(f)?);
                    }
                }
                other => return Err(parse_error(format!("unknown field [{other}]"))),
            }
        }
        s.snapshot = name.ok_or_else(|| EsException::new("corrupt_state_exception", "snapshot missing", 500))?;
        Ok(s)
    }

    /// The total size of its files.
    pub fn total_size(&self) -> i64 {
        self.files.iter().map(|f| f.length).sum()
    }
}

/// SnapshotFiles: a snapshot's files within BlobStoreIndexShardSnapshots
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFiles {
    pub snapshot: String,
    /// the blob names of its files
    pub files: Vec<String>,
    pub shard_state_id: Option<String>,
}

/// BlobStoreIndexShardSnapshots: every snapshot of a shard
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShardSnapshots {
    /// each file once, by blob name
    pub files: Vec<FileInfo>,
    pub snapshots: Vec<SnapshotFiles>,
}

impl ShardSnapshots {
    pub fn file(&self, name: &str) -> Option<&FileInfo> {
        self.files.iter().find(|f| f.name == name)
    }

    /// BlobStoreIndexShardSnapshots.findPhysicalIndexFiles: the stored
    /// files of that physical name
    pub fn find_physical<'a>(&'a self, physical_name: &'a str) -> impl Iterator<Item = &'a FileInfo> + 'a {
        self.files.iter().filter(move |f| f.physical_name == physical_name)
    }

    /// BlobStoreIndexShardSnapshots.withAddedSnapshot
    pub fn with_added(&self, snapshot: SnapshotFiles, files: &[FileInfo]) -> ShardSnapshots {
        let mut next = self.clone();
        for f in files {
            if next.file(&f.name).is_none() {
                next.files.push(f.clone());
            }
        }
        next.snapshots.push(snapshot);
        next
    }

    /// BlobStoreIndexShardSnapshots.withRetainedSnapshots: the snapshots of
    /// those names, with only the files they use.
    pub fn with_retained(&self, names: &[&str]) -> ShardSnapshots {
        let mut next = ShardSnapshots::default();
        for s in self.snapshots.iter().filter(|s| names.contains(&s.snapshot.as_str())) {
            for f in &s.files {
                if next.file(f).is_none() {
                    if let Some(info) = self.file(f) {
                        next.files.push(info.clone());
                    }
                }
            }
            next.snapshots.push(s.clone());
        }
        next
    }

    /// BlobStoreIndexShardSnapshots.toXContent, as the blob's body
    pub fn to_smile(&self) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object().field_name("files").start_array();
        for f in &self.files {
            f.write(&mut g);
        }
        g.end_array().field_name("snapshots").start_object();
        for s in &self.snapshots {
            g.field_name(&s.snapshot).start_object().field_name("files").start_array();
            for f in &s.files {
                g.string(f);
            }
            g.end_array();
            if let Some(id) = &s.shard_state_id {
                g.field_string("shard_state_id", id);
            }
            g.end_object();
        }
        g.end_object().end_object();
        g.finish()
    }

    /// BlobStoreIndexShardSnapshots.fromXContent
    pub fn from_xcontent(v: &Value) -> Result<ShardSnapshots, EsException> {
        let o = v.as_object().ok_or_else(|| parse_error("expected an object"))?;
        let mut out = ShardSnapshots::default();
        for (k, x) in o {
            match (k.as_str(), x) {
                ("files", Value::Array(items)) => {
                    for f in items {
                        let f = FileInfo::parse(f)?;
                        match out.files.iter_mut().find(|e| e.name == f.name) {
                            Some(e) => *e = f,
                            None => out.files.push(f),
                        }
                    }
                }
                ("snapshots", Value::Object(snaps)) => {
                    for (name, s) in snaps {
                        let s: &Map<String, Value> = s.as_object().ok_or_else(|| parse_error("a snapshot is not an object"))?;
                        let files = match s.get("files") {
                            Some(Value::Array(items)) => items.iter().filter_map(text).collect(),
                            _ => continue,
                        };
                        let shard_state_id = s.get("shard_state_id").and_then(text);
                        out.snapshots.push(SnapshotFiles { snapshot: name.clone(), files, shard_state_id });
                    }
                }
                (other, _) => return Err(parse_error(format!("unknown field [{other}]"))),
            }
        }
        for s in &out.snapshots {
            for f in &s.files {
                if out.file(f).is_none() {
                    return Err(EsException::java("illegal_state_exception", format!("shard index inconsistent at file [{f}]")));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_store_format::{deserialize, serialize, INDEX_SHARD_SNAPSHOTS_CODEC, SNAPSHOT_CODEC};

    fn segments_file() -> FileInfo {
        let mut content = vec![1u8; 20];
        let crc: i64 = 0x1234_5678;
        content[12..].copy_from_slice(&crc.to_be_bytes());
        FileInfo {
            name: "v__abc".into(),
            physical_name: "segments_3".into(),
            length: 20,
            checksum: to_base36(crc),
            part_size: None,
            written_by: "10.3.2".into(),
            meta_hash: content,
            writer_uuid: vec![7; 16],
        }
    }

    #[test]
    fn parts_split_at_the_chunk_size() {
        let f = FileInfo { length: 25, part_size: Some(10), name: "__x".into(), ..segments_file() };
        assert_eq!(f.number_of_parts(), 3);
        assert_eq!((f.part_name(0), f.part_bytes(0), f.part_bytes(2)), ("__x.part0".to_string(), 10, 5));
        assert_eq!(FileInfo { length: 0, ..f.clone() }.number_of_parts(), 1);
        assert_eq!(to_base36(1_234_567_890), "kf12oi");
    }

    #[test]
    fn round_trips_through_blobs() {
        let f = segments_file();
        assert!(f.hash_equals_contents());
        let s = ShardSnapshot { snapshot: "s1".into(), start_time: 1, time: 2, incremental_file_count: 1, incremental_size: 20, files: vec![f.clone()] };
        let blob = serialize(SNAPSHOT_CODEC, &s.to_smile(), true);
        assert_eq!(ShardSnapshot::from_xcontent(&deserialize(SNAPSHOT_CODEC, &blob).unwrap()).unwrap(), s);
        let all = ShardSnapshots::default().with_added(
            SnapshotFiles { snapshot: "s1".into(), files: vec![f.name.clone()], shard_state_id: Some("h".into()) },
            &[f],
        );
        let blob = serialize(INDEX_SHARD_SNAPSHOTS_CODEC, &all.to_smile(), false);
        assert_eq!(ShardSnapshots::from_xcontent(&deserialize(INDEX_SHARD_SNAPSHOTS_CODEC, &blob).unwrap()).unwrap(), all);
    }

    #[test]
    fn retained_snapshots_keep_only_their_files() {
        let a = FileInfo { name: "__a".into(), ..segments_file() };
        let b = FileInfo { name: "__b".into(), ..segments_file() };
        let c = FileInfo { name: "__c".into(), ..segments_file() };
        let snap = |name: &str, files: &[&FileInfo]| SnapshotFiles {
            snapshot: name.into(),
            files: files.iter().map(|f| f.name.clone()).collect(),
            shard_state_id: None,
        };
        let all = ShardSnapshots::default()
            .with_added(snap("s1", &[&a, &b]), &[a.clone(), b.clone()])
            .with_added(snap("s2", &[&b, &c]), &[c.clone()])
            .with_added(snap("s3", &[&a]), &[]);
        let kept = all.with_retained(&["s2"]);
        assert_eq!(kept.snapshots.iter().map(|s| s.snapshot.as_str()).collect::<Vec<_>>(), ["s2"]);
        assert_eq!(kept.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["__b", "__c"]);
        assert!(all.with_retained(&["s9"]).snapshots.is_empty());
        assert_eq!((canonical_name("__x.part3"), canonical_name("__x")), ("__x", "__x"));
    }
}
