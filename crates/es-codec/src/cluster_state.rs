// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/gateway/PersistedClusterStateService.java
//   server/src/main/java/org/elasticsearch/common/compress/DeflateCompressor.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The persisted cluster state (`<data>/_state`, a Lucene index). Each
// document is one of
//   global  - type:global, the Metadata ("meta-data") without indices;
//   mapping - type:mapping, mapping_hash, project_id: {"content": <binary
//             compressed mapping source>} keyed by the source's SHA-256;
//   index   - type:index, index_uuid, project_id: {"<name>": IndexMetadata}
//             with the mapping referenced by hash;
// plus page / last_page / data. `data` is a page of DeflateCompressor
// output ("DFL\0" + raw deflate) over SMILE; a document longer than
// cluster_state.document_page_size (1 MiB) spans several pages, which are
// concatenated in page order before decompression (consumeFromType,
// PaginatedDocumentReader). The commit's user data carries the current term,
// the last accepted cluster state version, the node id and version, the
// oldest index version and the cluster UUID.
//
// Writing ports Writer.writeFullStateAndCommit: every document is replaced
// (IndexWriter.deleteAll), the new ones added in Java's order (global, then
// per project its mappings and its indices), flushed and committed with the
// user data. The writer is a CREATE-mode IndexWriter with the default
// Lucene codec, compound segments.
//
// JVM artifact not carried over: the thread-local 1 MiB page buffer reused
// across documents; pages are slices of one compressed buffer.

use std::collections::BTreeMap;
use std::path::Path;

use core_codec_lucene::index_writer::{IndexWriter, WriterConfig};
use core_codec_lucene::indexing_chain::{compute_norm, DocField, IndexOptions, InvertValue};
use core_codec_lucene::lucene104_codec::Lucene104Codec;
use core_codec_lucene::reader::SegmentHandle;
use core_codec_lucene::segment_infos;
use core_codec_lucene::segment_writer::StoredW;
use core_codec_lucene::stored_fields::StoredValue;
use serde_json::Value;

use crate::smile;

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

pub const DEFLATE_HEADER: &[u8] = b"DFL\0";

/// cluster_state.document_page_size default (1 MiB)
pub const DOCUMENT_PAGE_SIZE: usize = 1 << 20;
const TYPE_FIELD_NAME: &str = "type";
const DATA_FIELD_NAME: &str = "data";
const INDEX_UUID_FIELD_NAME: &str = "index_uuid";
const MAPPING_HASH_FIELD_NAME: &str = "mapping_hash";
const PROJECT_ID_FIELD_NAME: &str = "project_id";
const PAGE_FIELD_NAME: &str = "page";
const LAST_PAGE_FIELD_NAME: &str = "last_page";
const IS_LAST_PAGE: i32 = 1;
const IS_NOT_LAST_PAGE: i32 = 0;

pub const CURRENT_TERM_KEY: &str = "current_term";
pub const LAST_ACCEPTED_VERSION_KEY: &str = "last_accepted_version";
pub const NODE_ID_KEY: &str = "node_id";
pub const CLUSTER_UUID_KEY: &str = "cluster_uuid";
pub const CLUSTER_UUID_COMMITTED_KEY: &str = "cluster_uuid_committed";
pub const NODE_VERSION_KEY: &str = "node_version";
pub const OLDEST_INDEX_VERSION_KEY: &str = "oldest_index_version";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocKind {
    Global,
    Mapping,
    Index,
}

impl DocKind {
    fn type_name(self) -> &'static str {
        match self {
            DocKind::Global => "global",
            DocKind::Mapping => "mapping",
            DocKind::Index => "index",
        }
    }
}

/// One logical document of the persisted cluster state.
#[derive(Debug, Clone, PartialEq)]
pub struct StateDoc {
    pub kind: DocKind,
    /// the index UUID (index docs), the mapping hash (mapping docs), "global"
    pub key: String,
    /// the project the document belongs to (None for the global document)
    pub project_id: Option<String>,
    /// the uncompressed SMILE document
    pub smile: Vec<u8>,
}

/// The documents and commit user data of the latest commit.
#[derive(Debug, Clone)]
pub struct OnDiskState {
    pub user_data: BTreeMap<String, String>,
    /// global first, then mapping documents, then index documents, each in
    /// index order (the order loadOnDiskState consumes them in)
    pub docs: Vec<StateDoc>,
}

/// PaginatedDocumentReader: pages of one key, in any order.
#[derive(Default)]
struct PageCollector {
    pages: Vec<Option<Vec<u8>>>,
    empty_pages: usize,
    page_count: Option<usize>,
}

impl PageCollector {
    /// The whole document once every page has arrived.
    fn add_page(&mut self, key: &str, bytes: Vec<u8>, page: usize, is_last: bool) -> Result<Option<Vec<u8>>, BoxErr> {
        while self.pages.len() < page {
            if let Some(count) = self.page_count {
                return Err(format!("found page [{page}] but last page was [{count}] when reading key [{key}] from cluster state index").into());
            }
            self.empty_pages += 1;
            self.pages.push(None);
        }
        if self.pages.len() == page {
            self.pages.push(Some(bytes));
        } else {
            if self.pages[page].is_some() {
                return Err(format!("found duplicate page [{page}] when reading key [{key}] from cluster state index").into());
            }
            self.empty_pages -= 1;
            self.pages[page] = Some(bytes);
        }
        if is_last {
            if let Some(count) = self.page_count {
                return Err(format!(
                    "already read page count {count} but page {page} is also marked as the last page when reading key [{key}] from cluster state index"
                )
                .into());
            }
            self.page_count = Some(page + 1);
            if self.pages.len() != page + 1 {
                return Err(format!("already read {} pages but page {page} is marked as the last page", self.pages.len()).into());
            }
        }
        if self.page_count.is_some() && self.empty_pages == 0 {
            Ok(Some(self.pages.iter().flatten().flatten().copied().collect()))
        } else {
            Ok(None)
        }
    }
}

/// loadOnDiskState for one data path: the live documents of the latest
/// commit, pages joined and decompressed. None when there is no commit.
pub fn load(state_dir: &Path) -> Result<Option<OnDiskState>, BoxErr> {
    let Ok(entries) = std::fs::read_dir(state_dir) else {
        return Ok(None);
    };
    let names: Vec<String> = entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    let Some((segments_file, generation)) = segment_infos::latest_segments_file(&names) else {
        return Ok(None);
    };
    let commit = segment_infos::read_commit(&std::fs::read(state_dir.join(&segments_file))?, generation)?;

    // every live document of the commit, as stored fields
    struct RawDoc {
        kind: DocKind,
        key: String,
        project_id: Option<String>,
        page: Option<i32>,
        last_page: bool,
        data: Vec<u8>,
    }
    let mut raw: Vec<RawDoc> = Vec::new();
    for seg in SegmentHandle::open_all(state_dir)? {
        let live = seg.hard_live_docs()?;
        let docs = seg.stored_documents()?;
        for (doc_id, doc) in docs.iter().enumerate() {
            if live.as_ref().is_some_and(|l| !l[doc_id]) {
                continue;
            }
            // the type field is indexed only; index and mapping documents
            // store their key, the global document stores neither
            let mut d = RawDoc {
                kind: DocKind::Global,
                key: "global".into(),
                project_id: None,
                page: None,
                last_page: false,
                data: Vec::new(),
            };
            for sf in doc {
                let name = seg.fields.iter().find(|f| f.number == sf.field_number).map(|f| f.name.as_str()).unwrap_or("");
                match (name, &sf.value) {
                    (INDEX_UUID_FIELD_NAME, StoredValue::Str(s)) => (d.kind, d.key) = (DocKind::Index, s.clone()),
                    (MAPPING_HASH_FIELD_NAME, StoredValue::Str(s)) => (d.kind, d.key) = (DocKind::Mapping, s.clone()),
                    (PROJECT_ID_FIELD_NAME, StoredValue::Str(s)) => d.project_id = Some(s.clone()),
                    (PAGE_FIELD_NAME, StoredValue::Int(p)) => d.page = Some(*p),
                    (LAST_PAGE_FIELD_NAME, StoredValue::Int(p)) => d.last_page = *p == IS_LAST_PAGE,
                    (DATA_FIELD_NAME, StoredValue::Binary(b)) => d.data = b.clone(),
                    _ => {}
                }
            }
            raw.push(d);
        }
    }

    let mut out = Vec::new();
    for kind in [DocKind::Global, DocKind::Mapping, DocKind::Index] {
        let mut collectors: BTreeMap<String, PageCollector> = BTreeMap::new();
        for d in raw.iter().filter(|d| d.kind == kind) {
            let page = d.page.ok_or("cluster state document without pages (legacy format) is not supported")?;
            let whole = if page == 0 && d.last_page {
                Some(d.data.clone())
            } else {
                let c = collectors.entry(d.key.clone()).or_default();
                let whole = c.add_page(&d.key, d.data.clone(), page as usize, d.last_page)?;
                if whole.is_some() {
                    collectors.remove(&d.key);
                }
                whole
            };
            if let Some(blob) = whole {
                if kind == DocKind::Global && out.iter().any(|x: &StateDoc| x.kind == DocKind::Global) {
                    return Err(format!("duplicate global metadata found in [{}]", state_dir.display()).into());
                }
                out.push(StateDoc { kind, key: d.key.clone(), project_id: d.project_id.clone(), smile: uncompress(&blob)? });
            }
        }
        if !collectors.is_empty() {
            let keys: Vec<&String> = collectors.keys().collect();
            return Err(format!("incomplete paginated documents {keys:?} when reading cluster state index [type={}]", kind.type_name()).into());
        }
        if kind == DocKind::Global && out.is_empty() {
            return Err(format!("no global metadata found in [{}]", state_dir.display()).into());
        }
    }
    Ok(Some(OnDiskState { user_data: commit.user_data, docs: out }))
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

/// The persisted cluster state decoded to JSON (for inspection and for
/// serving indices read-only).
pub fn read(state_dir: &Path) -> Result<ClusterState, BoxErr> {
    let state = load(state_dir)?.ok_or("no persisted cluster state")?;
    let mut global = None;
    // mapping docs: {"content": <compressed mapping source>} keyed by hash
    let mut mappings: BTreeMap<String, Value> = BTreeMap::new();
    let mut indices = Vec::new();
    for doc in &state.docs {
        let v = smile::decode(&doc.smile)?;
        match doc.kind {
            DocKind::Global => global = Some(v),
            DocKind::Mapping => {
                let content = v.get("content").and_then(Value::as_str).ok_or("mapping doc without content")?;
                let raw = base64_std_decode(content)?;
                mappings.insert(doc.key.clone(), decode_xcontent(&raw)?);
            }
            DocKind::Index => {
                let obj = v.as_object().ok_or("index metadata is not an object")?;
                let (name, metadata) = obj.iter().next().ok_or("empty index metadata")?;
                indices.push((doc.key.clone(), name.clone(), metadata.clone()));
            }
        }
    }
    let indices = indices
        .into_iter()
        .map(|(uuid, name, metadata)| {
            // gateway-context IndexMetadata references its mapping by hash
            let mapping = metadata.get("mappings_hash").and_then(Value::as_str).and_then(|h| mappings.get(h).cloned());
            IndexState { name, uuid, metadata, mapping }
        })
        .collect();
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

// ------------------------------------------------------------------ writing

/// The commit user data of a cluster state commit.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitData {
    pub current_term: i64,
    pub last_accepted_version: i64,
    /// BuildVersion.toNodeMetadata()
    pub node_version: String,
    pub oldest_index_version: i32,
    pub node_id: String,
    pub cluster_uuid: String,
    pub cluster_uuid_committed: bool,
}

impl CommitData {
    /// The entries in the order Lucene writes them: ES fills a HashMap
    /// (Maps.newMapWithExpectedSize(7): 16 buckets) that Lucene copies into
    /// another 16-bucket HashMap, so the bucket order of the keys decides.
    fn entries(&self) -> Vec<(String, String)> {
        let entries = [
            (CURRENT_TERM_KEY, self.current_term.to_string()),
            (LAST_ACCEPTED_VERSION_KEY, self.last_accepted_version.to_string()),
            (NODE_VERSION_KEY, self.node_version.clone()),
            (OLDEST_INDEX_VERSION_KEY, self.oldest_index_version.to_string()),
            (NODE_ID_KEY, self.node_id.clone()),
            (CLUSTER_UUID_KEY, self.cluster_uuid.clone()),
            (CLUSTER_UUID_COMMITTED_KEY, self.cluster_uuid_committed.to_string()),
        ];
        let keys: Vec<&str> = entries.iter().map(|(k, _)| *k).collect();
        core_codec_lucene::java_hash::hash_map_order(&keys)
            .into_iter()
            .map(|i| (entries[i].0.to_string(), entries[i].1.clone()))
            .collect()
    }

    /// loadOnDiskStateMetadataFromUserData plus the node keys.
    pub fn from_user_data(user_data: &BTreeMap<String, String>) -> Result<CommitData, BoxErr> {
        let get = |k: &str| user_data.get(k).ok_or_else(|| format!("cluster state commit without [{k}]"));
        Ok(CommitData {
            current_term: get(CURRENT_TERM_KEY)?.parse()?,
            last_accepted_version: get(LAST_ACCEPTED_VERSION_KEY)?.parse()?,
            node_version: get(NODE_VERSION_KEY)?.clone(),
            oldest_index_version: match user_data.get(OLDEST_INDEX_VERSION_KEY) {
                Some(v) => v.parse()?,
                None => 0, // IndexVersions.ZERO
            },
            node_id: get(NODE_ID_KEY)?.clone(),
            cluster_uuid: get(CLUSTER_UUID_KEY)?.clone(),
            // Booleans.parseBoolean: only "true" and "false"
            cluster_uuid_committed: match get(CLUSTER_UUID_COMMITTED_KEY)?.as_str() {
                "true" => true,
                "false" => false,
                other => return Err(format!("Failed to parse value [{other}] as only [true] or [false] are allowed.").into()),
            },
        })
    }
}

fn string_field(name: &str, value: &str, store: bool) -> DocField {
    let mut f = DocField::new(name);
    // StringField: untokenized, DOCS, norms omitted
    f.invert = Some((IndexOptions::Docs, true, InvertValue::Term(value.as_bytes().to_vec())));
    if store {
        f.stored = Some(StoredW::Str(value.to_string()));
    }
    f
}

fn stored_int(name: &str, value: i32) -> DocField {
    let mut f = DocField::new(name);
    f.stored = Some(StoredW::Int(value));
    f
}

fn stored_binary(name: &str, value: &[u8]) -> DocField {
    let mut f = DocField::new(name);
    f.stored = Some(StoredW::Bin(value.to_vec()));
    f
}

/// The Lucene documents of one state document: writePages over the
/// compressed SMILE, one document per page, fields in the order the
/// add*Documents methods add them.
fn page_documents(doc: &StateDoc, page_size: usize) -> Vec<Vec<DocField>> {
    let compressed = crate::index_metadata::compress(&doc.smile);
    let pages: Vec<&[u8]> = compressed.chunks(page_size).collect();
    let last = pages.len() - 1;
    pages
        .iter()
        .enumerate()
        .map(|(i, data)| {
            let last_page = if i == last { IS_LAST_PAGE } else { IS_NOT_LAST_PAGE };
            let mut fields = vec![string_field(TYPE_FIELD_NAME, doc.kind.type_name(), false)];
            match doc.kind {
                DocKind::Global => {}
                DocKind::Mapping => fields.push(string_field(MAPPING_HASH_FIELD_NAME, &doc.key, true)),
                DocKind::Index => fields.push(string_field(INDEX_UUID_FIELD_NAME, &doc.key, true)),
            }
            fields.push(stored_int(PAGE_FIELD_NAME, i as i32));
            fields.push(stored_int(LAST_PAGE_FIELD_NAME, last_page));
            fields.push(stored_binary(DATA_FIELD_NAME, data));
            if let Some(project) = &doc.project_id {
                fields.push(string_field(PROJECT_ID_FIELD_NAME, project, true));
            }
            fields
        })
        .collect()
}

/// PersistedClusterStateService.Writer over one data path.
pub struct StateWriter {
    writer: IndexWriter,
    page_size: usize,
}

impl StateWriter {
    /// createWriter: an IndexWriter in OpenMode.CREATE on `<data>/_state`
    /// (the existing commit stays until the first write commits).
    pub fn open(state_dir: &Path) -> Result<StateWriter, BoxErr> {
        let config = WriterConfig {
            soft_deletes_field: None,
            retention_field: None,
            index_sort: Vec::new(),
            parent_field: None,
            keep_commits: false,
        };
        let writer = IndexWriter::create(state_dir, Box::new(Lucene104Codec { compound: true }), config)?;
        Ok(StateWriter { writer, page_size: DOCUMENT_PAGE_SIZE })
    }

    /// writeFullStateAndCommit: replace every document with `docs` (global
    /// first, then per project mappings and indices), flush, commit.
    pub fn write_full_state(&mut self, docs: &[StateDoc], commit: &CommitData) -> Result<(), BoxErr> {
        self.writer.delete_all();
        let norm = |_: &str, opts: IndexOptions, state: &core_codec_lucene::indexing_chain::InvertState| compute_norm(opts, state);
        for doc in docs {
            for fields in page_documents(doc, self.page_size) {
                self.writer.add_document(&fields, &norm)?;
            }
        }
        // prepareCommit (setLiveCommitData) + commit; flush happens inside
        self.writer.commit(commit.entries(), &mut || 0)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smile_gen::SmileGenerator;

    fn smile_doc(field: &str, value: &str) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object().field_string(field, value).end_object();
        g.finish()
    }

    #[test]
    fn full_states_round_trip_and_replace_each_other() {
        let dir = std::env::temp_dir().join(format!("cz-persisted-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let commit = CommitData {
            current_term: 3,
            last_accepted_version: 17,
            node_version: "9060099".into(),
            oldest_index_version: 9_127_000,
            node_id: "n1".into(),
            cluster_uuid: "c1".into(),
            cluster_uuid_committed: true,
        };
        let big: String = (0..40_000).map(|i| format!("{i:x}")).collect();
        let docs = vec![
            StateDoc { kind: DocKind::Global, key: "global".into(), project_id: None, smile: smile_doc("g", "1") },
            StateDoc { kind: DocKind::Mapping, key: "h1".into(), project_id: Some("default".into()), smile: smile_doc("m", "x") },
            StateDoc { kind: DocKind::Index, key: "u1".into(), project_id: Some("default".into()), smile: smile_doc("i", &big) },
        ];
        let mut w = StateWriter::open(&dir).unwrap();
        w.page_size = 64; // force multi-page documents
        w.write_full_state(&docs, &commit).unwrap();
        let state = load(&dir).unwrap().unwrap();
        assert_eq!(state.docs, docs);
        assert_eq!(CommitData::from_user_data(&state.user_data).unwrap(), commit);

        // a second full write replaces the first; its files go away
        let docs2 = vec![docs[0].clone()];
        let commit2 = CommitData { current_term: 4, ..commit.clone() };
        w.write_full_state(&docs2, &commit2).unwrap();
        let state = load(&dir).unwrap().unwrap();
        assert_eq!(state.docs, docs2);
        assert_eq!(state.user_data[CURRENT_TERM_KEY], "4");
        drop(w);
        let segs: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".si"))
            .collect();
        assert_eq!(segs, ["_1.si"]);

        // a new writer starts empty but the commit stays until it writes
        let w = StateWriter::open(&dir).unwrap();
        assert_eq!(load(&dir).unwrap().unwrap().docs, docs2);
        drop(w);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_pages_are_corruption() {
        let mut c = PageCollector::default();
        assert_eq!(c.add_page("k", vec![1], 0, false).unwrap(), None);
        assert!(c.add_page("k", vec![1], 0, false).unwrap_err().to_string().contains("found duplicate page [0]"));
        let mut c = PageCollector::default();
        assert_eq!(c.add_page("k", vec![2], 1, true).unwrap(), None);
        assert!(c.add_page("k", vec![1], 0, true).unwrap_err().to_string().contains("already read page count 2"));
        let mut c = PageCollector::default();
        assert_eq!(c.add_page("k", vec![2], 1, false).unwrap(), None);
        assert_eq!(c.add_page("k", vec![1], 0, false).unwrap(), None);
        assert_eq!(c.add_page("k", vec![3], 2, true).unwrap(), Some(vec![1, 2, 3]));
    }
}
