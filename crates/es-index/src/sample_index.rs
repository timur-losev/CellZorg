// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/action/PainlessExecuteAction.java
//   modules/percolator/src/main/java/org/elasticsearch/percolator/PercolateQueryBuilder.java
//   (createMultiDocumentSearcher, MemoryIndex.fromDocument), and
//   apache/lucene 10.5.2 lucene/memory/src/java/org/apache/lucene/index/memory/MemoryIndex.java
//   (a term's frequency: its tokens counted; Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// PainlessExecuteAction.prepareRamIndex: the one-document index the
// painless execute API runs a script against. Elasticsearch writes it to a
// ByteBuffersDirectory; this writer works on files, so the index lives in
// a directory of its own under the system temporary directory that is
// removed with it (JVM artifact: the in-memory Directory, replaced by a
// scratch directory; nothing of it is observable).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use core_codec_lucene::index_writer::{IndexWriter, WriterConfig};
use core_codec_lucene::reader::IndexReader;
use es_codec::translog_ops::UNASSIGNED_SEQ_NO;
use es_data::document::{es_norm, parse_routed_document, DocError, SeqNos};
use es_data::mapping::Mapping;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// Why the sample document could not be indexed.
#[derive(Debug)]
pub enum SampleError {
    /// DocumentMapper.parse failed (its DocumentParsingException)
    Document(DocError),
    /// IndexWriter.addDocuments refused the document (an
    /// IllegalArgumentException, such as an immense term)
    Rejected(String),
    /// the scratch directory could not be written or read
    Io(BoxErr),
}

impl From<BoxErr> for SampleError {
    fn from(e: BoxErr) -> SampleError {
        SampleError::Io(e)
    }
}

/// The index of one document, open for reading. Dropping it removes it.
pub struct SampleIndex {
    dir: PathBuf,
    reader: Option<IndexReader>,
}

impl SampleIndex {
    pub fn reader(&self) -> &IndexReader {
        self.reader.as_ref().expect("open until dropped")
    }

    pub fn reader_mut(&mut self) -> &mut IndexReader {
        self.reader.as_mut().expect("open until dropped")
    }
}

impl Drop for SampleIndex {
    fn drop(&mut self) {
        // the reader's files are closed before the directory goes
        self.reader = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// prepareRamIndex: `source` parsed with the index's mapping (a
/// time_series index's document gets no id and the dummy routing hash,
/// TimeSeriesRoutingHashFieldMapper.DUMMY_ENCODED_VALUE; any other gets
/// the id `_id`), its dynamic mapping update dropped (unmapped fields stay
/// out of doc values), and only the root document indexed ("nested docs
/// are not supported in painless anyways"), then a reader opened on it.
pub fn sample_index(mapping: &Arc<Mapping>, source: &[u8]) -> Result<SampleIndex, SampleError> {
    let (id, routing) = match mapping.time_series.is_some() {
        true => (None, Some(es_data::time_series::encode_routing_hash(0))),
        false => (Some("_id"), None),
    };
    // a SourceToParse's document before any sequence number is assigned
    let seq = SeqNos { version: 1, seq_no: UNASSIGNED_SEQ_NO, primary_term: 0 };
    let parsed = parse_routed_document(mapping, id, routing.as_deref(), source, &seq).map_err(SampleError::Document)?;
    let root = parsed.fields;

    write_index(mapping, "cz-painless-execute", &[root])
}

/// PercolateQueryBuilder.doToQuery's index of the documents to percolate:
/// each source parsed with the index's mapping under the id `_temp_id`
/// (SearchExecutionContext.parseDocument), nested documents included, the
/// blocks written in the order given (createMultiDocumentSearcher). One
/// root document without nested ones is MemoryIndex.fromDocument, whose
/// reader answers the same but for the term frequencies: MemoryIndex counts
/// each token once and reads no TermFrequencyAttribute, so a feature
/// (rank_feature, rank_features, sparse_vector) has the frequency 1. The
/// first source that does not parse fails it.
pub fn percolate_index(mapping: &Arc<Mapping>, sources: &[Vec<u8>]) -> Result<SampleIndex, SampleError> {
    let seq = SeqNos { version: 1, seq_no: UNASSIGNED_SEQ_NO, primary_term: 0 };
    let mut docs = Vec::new();
    for source in sources {
        let parsed = parse_routed_document(mapping, Some("_temp_id"), None, source, &seq).map_err(SampleError::Document)?;
        docs.extend(parsed.nested);
        docs.push(parsed.fields);
    }
    if let [doc] = docs.as_mut_slice() {
        for f in doc.iter_mut() {
            if let Some((_, _, core_codec_lucene::indexing_chain::InvertValue::Feature { freq, .. })) = f.invert.as_mut() {
                *freq = 1;
            }
        }
    }
    write_index(mapping, "cz-percolate", &docs)
}

/// The documents written to a scratch directory and a reader opened on it
fn write_index(mapping: &Arc<Mapping>, prefix: &str, docs: &[Vec<core_codec_lucene::indexing_chain::DocField>]) -> Result<SampleIndex, SampleError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut index = SampleIndex { dir: dir.clone(), reader: None };
    es_codec::register_formats();
    // new IndexWriterConfig(defaultAnalyzer): no soft deletes, no sort
    let config =
        WriterConfig { soft_deletes_field: None, retention_field: None, index_sort: Vec::new(), parent_field: None, keep_commits: false };
    let mut writer = IndexWriter::create(&dir, crate::engine::standalone_codec(mapping.clone()), config)?;
    writer.add_documents(docs, &es_norm).map_err(SampleError::Rejected)?;
    let mut keep_none = || i64::MAX;
    writer.commit(Vec::new(), &mut keep_none)?;
    drop(writer);
    let mut reader = IndexReader::open(&dir, None)?;
    reader.set_postings_resolver(es_codec::synthetic_id::postings_resolver);
    reader.set_knn_resolver(es_codec::flat_vectors::knn_resolver);
    index.reader = Some(reader);
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_the_root_document_alone_and_removes_itself() {
        let mapping = Arc::new(
            Mapping::parse(&serde_json::json!({"properties": {"rank": {"type": "long"}, "n": {"type": "nested"}}})).expect("a mapping"),
        );
        let index = sample_index(&mapping, br#"{"rank":4,"n":[{"a":1},{"a":2}],"unmapped":"x"}"#).expect("indexed");
        assert_eq!(index.reader().num_docs(), 1);
        let dir = index.dir.clone();
        assert!(dir.exists());
        drop(index);
        assert!(!dir.exists());
    }

    #[test]
    fn a_document_that_does_not_parse_is_its_parse_failure() {
        let mapping = Arc::new(Mapping::parse(&serde_json::json!({"properties": {"rank": {"type": "long"}}})).expect("a mapping"));
        match sample_index(&mapping, br#"{"rank":"x"}"#) {
            Err(SampleError::Document(e)) => assert_eq!(e.error_type, "document_parsing_exception"),
            other => panic!("expected a parse failure, got {:?}", other.err()),
        }
    }
}
