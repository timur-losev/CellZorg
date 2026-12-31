// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/index/IndexingChain.java
//   lucene/core/src/java/org/apache/lucene/index/FieldInvertState.java
//   lucene/core/src/java/org/apache/lucene/index/FreqProxTermsWriterPerField.java
//   lucene/core/src/java/org/apache/lucene/document/FeatureField.java (FeatureTokenStream: one token
//     with a custom TermFrequencyAttribute), TermVectorsConsumerPerField.java (newTerm, addTerm, writeProx)
//   lucene/core/src/java/org/apache/lucene/index/SortedNumericDocValuesWriter.java
//   lucene/core/src/java/org/apache/lucene/index/SortedSetDocValuesWriter.java
//   lucene/core/src/java/org/apache/lucene/index/BinaryDocValuesWriter.java
//   lucene/core/src/java/org/apache/lucene/index/FieldInfo.java (verifySamePointsOptions,
//     verifySameVectorOptions)
//   lucene/core/src/java/org/apache/lucene/index/VectorValuesConsumer.java (addField)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99FlatVectorsWriter.java
//     (FieldWriter.addValue)
//   lucene/core/src/java/org/apache/lucene/index/FreqProxTermsWriter.java (flush: SortingTerms),
//     NormValuesWriter.java, NumericDocValuesWriter.java, PointValuesWriter.java
//     (MutableSortingPointValues), SortingStoredFieldsConsumer.java (flush with a sort map)
//
// With a parent field (IndexWriterConfig.setParentField), the field is
// added to the field hash when the buffer is created, takes its number when
// the first document ending a block arrives (before that document's own
// fields), and every such document gets the value -1 in it.
//
// A sorted flush (IndexingChain.flush with a sort map) renumbers every
// document: postings, norms and doc values are written in the new order,
// points keep their buffer order with new doc ids (the BKD writers order
// them themselves), stored documents are copied in the new order.
//
// The in-memory indexing chain of one segment: documents arrive as lists of
// fields (Lucene IndexableFields: an inverted part, a doc value, a point and
// a stored value, each optional) and are accumulated per field — postings
// with positions and per-doc norms, doc-values columns, points, stored docs —
// exactly as IndexingChain builds them: field numbers from the writer's
// global map (field_numbers.rs; new fields in order of first appearance),
// positions from -1 plus increments, end() increments and the
// analyzer's position-increment gap between values, length/overlap/unique
// term counts for norms, per-doc sorting of SORTED_NUMERIC values and
// sort+dedup of SORTED_SET values. The chained field hash table
// (String.hashCode() & mask, head insertion, doubling at 50% load) is kept
// because its iteration order is the order doc values and points are
// flushed in, which is visible in the files.
//
// JVM artifacts not carried over: the byte-block pools, int-block slices and
// parallel postings arrays of TermsHashPerField (they exist to avoid object
// churn under GC); plain maps hold the same content.

use std::collections::{BTreeMap, HashMap};

use crate::dv_writer::DvColumn;
use crate::field_numbers::FieldNumbers;
use crate::postings_writer::Posting;
use crate::segment_writer::StoredW;

/// IndexWriter.MAX_TERM_LENGTH (BYTE_BLOCK_SIZE - 2)
pub const MAX_TERM_LENGTH: usize = 32766;
/// IndexWriter.MAX_POSITION
pub const MAX_POSITION: i64 = i32::MAX as i64 - 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndexOptions {
    None,
    Docs,
    DocsAndFreqs,
    DocsAndFreqsAndPositions,
    DocsAndFreqsAndPositionsAndOffsets,
}

impl IndexOptions {
    /// Lucene94FieldInfosFormat byte
    pub fn to_byte(self) -> u8 {
        match self {
            IndexOptions::None => 0,
            IndexOptions::Docs => 1,
            IndexOptions::DocsAndFreqs => 2,
            IndexOptions::DocsAndFreqsAndPositions => 3,
            IndexOptions::DocsAndFreqsAndPositionsAndOffsets => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocValuesKind {
    None,
    Numeric,
    Binary,
    Sorted,
    SortedSet,
    SortedNumeric,
}

impl DocValuesKind {
    /// DocValuesType.name()
    pub fn name(self) -> &'static str {
        match self {
            DocValuesKind::None => "NONE",
            DocValuesKind::Numeric => "NUMERIC",
            DocValuesKind::Binary => "BINARY",
            DocValuesKind::Sorted => "SORTED",
            DocValuesKind::SortedSet => "SORTED_SET",
            DocValuesKind::SortedNumeric => "SORTED_NUMERIC",
        }
    }

    /// Lucene94FieldInfosFormat byte
    pub fn to_byte(self) -> u8 {
        match self {
            DocValuesKind::None => 0,
            DocValuesKind::Numeric => 1,
            DocValuesKind::Binary => 2,
            DocValuesKind::Sorted => 3,
            DocValuesKind::SortedSet => 4,
            DocValuesKind::SortedNumeric => 5,
        }
    }
}

/// One analyzed token: term bytes, position increment, offsets, payload.
#[derive(Clone, Debug)]
pub struct InvertToken {
    pub term: Vec<u8>,
    pub position_increment: u32,
    pub start_offset: usize,
    pub end_offset: usize,
    /// PayloadAttribute (None or empty: no payload); kept by a field
    /// indexing positions
    pub payload: Option<Vec<u8>>,
}

/// The indexed part of a field.
#[derive(Clone, Debug)]
pub enum InvertValue {
    /// Untokenized value (invertableType BINARY): one term.
    Term(Vec<u8>),
    /// Analyzed value: the analyzer's tokens, its end() state and gaps.
    Tokens {
        tokens: Vec<InvertToken>,
        final_offset: usize,
        final_position_increment: u32,
        position_increment_gap: u32,
        offset_gap: u32,
    },
    /// A value whose token stream fails when the field is inverted (such
    /// as ContextSuggestField.wrapTokenStream's checks): the failure fails
    /// the document.
    Failing(String),
    /// One token with its own TermFrequencyAttribute (FeatureField's
    /// FeatureTokenStream): the term's frequency in the document is the
    /// sum of the frequencies its tokens carry.
    Feature { term: Vec<u8>, freq: u32 },
}

#[derive(Clone, Debug)]
pub enum DocValue {
    Numeric(i64),
    /// BinaryDocValuesField: one value per document
    Binary(Vec<u8>),
    SortedNumeric(i64),
    Sorted(Vec<u8>),
    SortedSet(Vec<u8>),
}

/// The vector attributes of a field's FieldInfo, and the per-field
/// KnnVectorsFormat the codec writes it with (PerFieldKnnVectorsFormat).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorSchema {
    pub dims: u32,
    /// VectorEncoding ordinal: 0 BYTE, 1 FLOAT32
    pub encoding: u8,
    /// VectorSimilarityFunction ordinal: 0 EUCLIDEAN, 1 DOT_PRODUCT,
    /// 2 COSINE, 3 MAXIMUM_INNER_PRODUCT
    pub similarity: u8,
    pub format: String,
    /// the per-field options of that format, which the codec interprets
    pub format_options: Vec<(String, String)>,
}

impl VectorSchema {
    fn encoding_name(&self) -> &'static str {
        if self.encoding == 0 { "BYTE" } else { "FLOAT32" }
    }

    fn similarity_name(&self) -> &'static str {
        ["EUCLIDEAN", "DOT_PRODUCT", "COSINE", "MAXIMUM_INNER_PRODUCT"].get(self.similarity as usize).copied().unwrap_or("?")
    }
}

/// A KnnFloatVectorField or KnnByteVectorField: the vector in the form the
/// flat format writes it (little-endian floats, or the bytes).
#[derive(Clone, Debug)]
pub struct KnnVector {
    pub schema: VectorSchema,
    pub data: Vec<u8>,
}

/// One IndexableField of a document.
#[derive(Clone, Debug)]
pub struct DocField {
    pub name: String,
    /// (index options, omit norms, value) when the field is indexed
    pub invert: Option<(IndexOptions, bool, InvertValue)>,
    pub doc_value: Option<DocValue>,
    /// packed point value: `point_dims` dimensions of equal width
    pub point: Option<Vec<u8>>,
    /// the point's dimension count (data and index dimensions alike)
    pub point_dims: usize,
    pub stored: Option<StoredW>,
    pub vector: Option<KnnVector>,
    /// DocValuesSkipIndexType.RANGE: the doc values carry a skip index
    pub dv_skip_index: bool,
    /// the field type's term vector options (an indexed field only)
    pub term_vectors: TermVectorOptions,
    /// Field.stringValue of an analyzed string field: the value its
    /// tokens come from, for readers of a parsed document
    pub text: Option<String>,
}

/// IndexableFieldType.storeTermVectors and its positions, offsets and
/// payloads options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermVectorOptions {
    pub store: bool,
    pub positions: bool,
    pub offsets: bool,
    pub payloads: bool,
}

impl DocField {
    pub fn new(name: impl Into<String>) -> Self {
        DocField {
            name: name.into(),
            invert: None,
            doc_value: None,
            point: None,
            point_dims: 1,
            stored: None,
            vector: None,
            dv_skip_index: false,
            term_vectors: TermVectorOptions::default(),
            text: None,
        }
    }
}

/// FieldInvertState as a similarity sees it when computing the norm.
#[derive(Clone, Debug, Default)]
pub struct InvertState {
    pub position: i64,
    pub length: i64,
    pub num_overlap: i64,
    pub offset: i64,
    pub unique_term_count: i64,
    pub last_start_offset: i64,
    pub last_position: i64,
}

impl InvertState {
    fn reset(&mut self) {
        *self = InvertState { position: -1, ..Default::default() };
    }
}

/// Similarity.computeNorm (the default every Lucene similarity, BM25
/// included, inherits) with discountOverlaps = true.
pub fn compute_norm(index_options: IndexOptions, state: &InvertState) -> i64 {
    let num_terms = if index_options == IndexOptions::Docs {
        state.unique_term_count
    } else {
        state.length - state.num_overlap
    };
    crate::norms::length_norm(num_terms as i32)
}

/// Everything one segment holds for a field after the last document.
#[derive(Debug)]
pub struct FieldData {
    pub name: String,
    pub number: i32,
    pub index_options: IndexOptions,
    pub omit_norms: bool,
    /// FieldInfo.hasTermVectors
    pub store_term_vector: bool,
    /// FieldInfo.hasPayloads: a document indexed a non-empty payload
    /// (FreqProxTermsWriterPerField.sawPayloads)
    pub store_payloads: bool,
    /// the writer's soft-deletes field (FieldInfo.isSoftDeletesField)
    pub soft_deletes: bool,
    /// the writer's parent field (FieldInfo.isParentField)
    pub parent_field: bool,
    pub dv_kind: DocValuesKind,
    /// DocValuesSkipIndexType.RANGE (the doc values carry a skip index)
    pub dv_skip_index: bool,
    /// bytes per dimension of the points (0 = no points)
    pub point_bytes: usize,
    /// dimension count of the points (0 = no points)
    pub point_dims: usize,
    /// term -> postings in docID order (norm = the doc's norm, 1 without norms)
    pub postings: BTreeMap<Vec<u8>, Vec<Posting>>,
    /// (doc, norm) for docs where the field was indexed
    pub norms: Vec<(i32, i64)>,
    /// NUMERIC / SORTED_NUMERIC values
    pub dv_numbers: DvColumn,
    /// SORTED / SORTED_SET values per doc (sorted, unique for SORTED_SET)
    pub dv_terms: Vec<(i32, Vec<Vec<u8>>)>,
    /// BINARY values in docID order
    pub dv_binary: Vec<(i32, Vec<u8>)>,
    pub points: Vec<(Vec<u8>, i32)>,
    /// the field's vector attributes, when it has vectors
    pub vector: Option<VectorSchema>,
    /// (doc, vector bytes) in docID order
    pub vectors: Vec<(i32, Vec<u8>)>,
    /// a flush with an index sort: each vector's ordinal before the sort,
    /// by its ordinal after it (KnnVectorsWriter.mapOldOrdToNewOrd's
    /// new2OldOrd; the HNSW writer builds a graph in the order vectors were
    /// added, then renumbers it)
    pub vector_unsorted_ords: Option<Vec<i32>>,
    /// a merged float vector field: what the inputs' readers tell of their
    /// vectors (a scalar-quantized writer derives its centroid from it)
    pub centroid_merge: Option<crate::scalar_quantized::CentroidMergeState>,
    /// a merged vector field: the merge inputs that hold vectors of it, in
    /// reader order, with their HNSW graphs (what an HNSW writer's merge
    /// builds the merged graph from); None outside merges
    pub graph_merge: Option<Vec<crate::hnsw_merge::GraphMergeReader>>,
    /// a merged field with doc values: per merge input (in reader order),
    /// the state its doc-values producer offers the merge (see
    /// SegmentHandle::dv_merge_state; None for an input without the field
    /// or without such state); None when no input offers any, and outside
    /// merges
    pub dv_merge_states: Option<Vec<Option<Vec<u8>>>>,
}

impl FieldData {
    pub fn new(name: &str, number: i32) -> Self {
        FieldData {
            name: name.to_string(),
            number,
            index_options: IndexOptions::None,
            omit_norms: false,
            store_term_vector: false,
            store_payloads: false,
            soft_deletes: false,
            parent_field: false,
            dv_kind: DocValuesKind::None,
            dv_skip_index: false,
            point_bytes: 0,
            point_dims: 0,
            postings: BTreeMap::new(),
            norms: Vec::new(),
            dv_numbers: DvColumn::new(),
            dv_terms: Vec::new(),
            dv_binary: Vec::new(),
            points: Vec::new(),
            vector: None,
            vectors: Vec::new(),
            vector_unsorted_ords: None,
            centroid_merge: None,
            graph_merge: None,
            dv_merge_states: None,
        }
    }

    pub fn has_norms(&self) -> bool {
        self.index_options != IndexOptions::None && !self.omit_norms
    }

    /// Lucene94FieldInfosFormat field bits (STORE_TERMVECTOR = 0x1,
    /// OMIT_NORMS = 0x2 for indexed fields without norms,
    /// SOFT_DELETES_FIELD = 0x8, PARENT_FIELD_FIELD = 0x10).
    pub fn bits(&self) -> u8 {
        let mut bits = 0;
        if self.store_term_vector {
            bits |= 0x01;
        }
        if self.index_options != IndexOptions::None && self.omit_norms {
            bits |= 0x02;
        }
        if self.store_payloads {
            bits |= 0x04;
        }
        if self.soft_deletes {
            bits |= 0x08;
        }
        if self.parent_field {
            bits |= 0x10;
        }
        bits
    }

    /// SORTED / SORTED_SET column as (ordinals per doc, sorted unique terms).
    pub fn ordinals(&self) -> (DvColumn, Vec<Vec<u8>>) {
        let mut terms: Vec<Vec<u8>> = self.dv_terms.iter().flat_map(|(_, ts)| ts.iter().cloned()).collect();
        terms.sort();
        terms.dedup();
        let mut col = DvColumn::new();
        for (doc, ts) in &self.dv_terms {
            let ords: Vec<i64> = ts
                .iter()
                .map(|t| terms.binary_search(t).expect("term in dictionary") as i64)
                .collect();
            col.push(*doc, &ords);
        }
        (col, terms)
    }
}

/// Per-document state of one field.
#[derive(Default)]
struct DocFieldState {
    invert: InvertState,
    /// term -> positions in this doc (or occurrence count via len)
    terms: HashMap<Vec<u8>, Vec<i32>>,
    term_order: Vec<Vec<u8>>,
    indexed: bool,
    /// the term vector options of the document's first value of the field
    tv: TermVectorOptions,
    /// term -> (start, end) offsets of its occurrences, kept for a term
    /// vector with offsets
    tv_offsets: HashMap<Vec<u8>, Vec<(i32, i32)>>,
    /// term -> (start, end) offsets of its occurrences, for a field
    /// indexing offsets in its postings
    offsets: HashMap<Vec<u8>, Vec<(i32, i32)>>,
    /// term -> the payload of each of its occurrences, for a term one of
    /// whose occurrences carried one (a positional field)
    payloads: HashMap<Vec<u8>, Vec<Vec<u8>>>,
    saw_payloads: bool,
    /// term -> the sum of the custom frequencies of its tokens
    /// (TermFrequencyAttribute), for terms indexed with one
    custom_freqs: HashMap<Vec<u8>, i64>,
    dv_numbers: Vec<i64>,
    dv_terms: Vec<Vec<u8>>,
    dv_binary: Option<Vec<u8>>,
    dv_seen: bool,
    vector: Option<Vec<u8>>,
}

/// The finished in-memory segment.
pub struct InvertedSegment {
    pub max_doc: i32,
    pub fields: Vec<FieldData>,
    /// field numbers in IndexingChain.fieldHash iteration order (the order
    /// writeDocValues and writePoints visit fields)
    pub flush_order: Vec<i32>,
    /// per doc: encoded stored-fields blob and number of stored fields
    pub stored: Vec<(Vec<u8>, u32)>,
    /// numbers of the vector fields in the order the buffer first met them
    /// (VectorValuesConsumer.addField: the order the vectors writer holds
    /// its fields in)
    pub vector_order: Vec<i32>,
    /// SegmentInfo.hasBlocks: a block of more than one document was added
    /// (DocumentsWriterPerThread.updateDocuments), or, at a merge, a merged
    /// segment had blocks (IndexWriter._mergeInit)
    pub has_blocks: bool,
    /// SegmentInfo.getIndexSort: the writer's index sort (empty: none),
    /// the documents already in its order
    pub index_sort: Vec<crate::index_sort::SortField>,
    /// the term vectors writer's documents, one per document, once a field
    /// storing term vectors was indexed in the buffer (TermVectorsConsumer
    /// hasVectors); None: the segment has no term vectors files
    pub term_vectors: Option<Vec<crate::term_vectors::TvDoc>>,
    /// how many vector fields the buffer had met when the term vectors
    /// writer created its files (they follow those fields' files)
    pub term_vectors_after: usize,
}

impl InvertedSegment {
    /// IndexingChain.flush with a sort map: every document renumbered by
    /// `old_to_new`.
    pub fn sort_docs(&mut self, old_to_new: &[i32]) {
        let map = |d: i32| old_to_new[d as usize];
        for f in &mut self.fields {
            for plist in f.postings.values_mut() {
                for p in plist.iter_mut() {
                    p.doc = map(p.doc);
                }
                plist.sort_by_key(|p| p.doc);
            }
            for n in &mut f.norms {
                n.0 = map(n.0);
            }
            f.norms.sort_by_key(|n| n.0);
            f.dv_numbers = f.dv_numbers.remapped(old_to_new);
            for t in &mut f.dv_terms {
                t.0 = map(t.0);
            }
            f.dv_terms.sort_by_key(|t| t.0);
            for b in &mut f.dv_binary {
                b.0 = map(b.0);
            }
            f.dv_binary.sort_by_key(|b| b.0);
            // MutableSortingPointValues: the buffer order, new doc ids
            for p in &mut f.points {
                p.1 = map(p.1);
            }
            for v in &mut f.vectors {
                v.0 = map(v.0);
            }
            if !f.vectors.is_empty() {
                let mut new_to_old: Vec<i32> = (0..f.vectors.len() as i32).collect();
                new_to_old.sort_by_key(|&o| f.vectors[o as usize].0);
                f.vector_unsorted_ords = Some(new_to_old);
            }
            f.vectors.sort_by_key(|v| v.0);
        }
        let mut stored: Vec<Option<(Vec<u8>, u32)>> = vec![None; self.stored.len()];
        for (old, doc) in std::mem::take(&mut self.stored).into_iter().enumerate() {
            stored[old_to_new[old] as usize] = Some(doc);
        }
        self.stored = stored.into_iter().map(|d| d.expect("a doc map is a permutation")).collect();
        // SortingTermVectorsConsumer: the documents copied in their new order
        if let Some(docs) = self.term_vectors.take() {
            let mut sorted: Vec<Option<crate::term_vectors::TvDoc>> = vec![None; docs.len()];
            for (old, doc) in docs.into_iter().enumerate() {
                sorted[old_to_new[old] as usize] = Some(doc);
            }
            self.term_vectors = Some(sorted.into_iter().map(|d| d.expect("a doc map is a permutation")).collect());
        }
    }

    /// The keys an index sort field gives the documents of this buffer
    /// (IndexSorter.getDocComparator over the buffer's doc values).
    pub fn sort_keys(&self, field: &crate::index_sort::SortField) -> Result<Vec<i64>, String> {
        let max_doc = self.max_doc as usize;
        let Some(fd) = self.fields.iter().find(|f| f.name == field.field()) else {
            // DocValues.emptySortedNumeric / emptySortedSet
            return Ok(field.keys(max_doc, std::iter::empty(), false));
        };
        match fd.dv_kind {
            DocValuesKind::None => Ok(field.keys(max_doc, std::iter::empty(), false)),
            // DocValues.checkField
            kind if !field.doc_values_types().contains(&kind.name()) => Err(field.unexpected_doc_values(kind.name())),
            _ if field.reads_ordinals() => {
                let (ords, _) = fd.ordinals();
                Ok(field.keys(max_doc, ords.iter(), false))
            }
            // BinarySorter.getDocComparator: each document's key from its
            // bytes (and its companion's value: the subclass advances the
            // companion with nextDoc to the document)
            _ if matches!(field, crate::index_sort::SortField::Binary { .. }) => {
                let companion: Option<std::collections::HashMap<i32, i64>> = field
                    .binary_companion()
                    .and_then(|c| self.fields.iter().find(|f| f.name == c))
                    .map(|c| c.dv_numbers.iter().filter_map(|(d, v)| v.first().map(|v| (d, *v))).collect());
                let mut keys = vec![None; max_doc];
                for (doc, blob) in &fd.dv_binary {
                    let count = companion.as_ref().map(|c| c.get(doc).copied().unwrap_or(0));
                    keys[*doc as usize] = field.binary_key(blob, count)?;
                }
                Ok(field.binary_ranks(&[keys]).pop().expect("one reader"))
            }
            _ => Ok(field.keys(max_doc, fd.dv_numbers.iter(), false)),
        }
    }

    /// The documents ending a block: those with a value of the parent
    /// field.
    pub fn parent_docs(&self) -> Option<Vec<bool>> {
        let fd = self.fields.iter().find(|f| f.parent_field)?;
        let mut parents = vec![false; self.max_doc as usize];
        for (d, _) in fd.dv_numbers.iter() {
            parents[d as usize] = true;
        }
        Some(parents)
    }
}

pub struct IndexingChain {
    /// the writer's global field numbers (carried from buffer to buffer)
    numbers: FieldNumbers,
    fields: Vec<FieldData>,
    by_name: HashMap<String, usize>,
    /// fieldHash: buckets of field indices, chain head first
    field_hash: Vec<Vec<usize>>,
    max_doc: i32,
    stored: Vec<(Vec<u8>, u32)>,
    vector_order: Vec<i32>,
    has_blocks: bool,
    /// the parent field's entry in `fields` (IndexWriterConfig.getParentField)
    parent: Option<usize>,
    /// TermVectorsConsumer: the documents written so far, from the first
    /// one after a field with term vectors was indexed (the earlier ones
    /// filled in empty)
    term_vectors: Option<Vec<crate::term_vectors::TvDoc>>,
    term_vectors_after: usize,
    /// the bytes the buffered documents hold (DocumentsWriterPerThread's
    /// bytesUsed): what each committed document added to the structures
    bytes_used: i64,
}

impl Default for IndexingChain {
    fn default() -> Self {
        Self::new()
    }
}

/// The cause IndexingChain wraps into the immense-term failure of an
/// analyzed field (BytesRefHash.MaxBytesLengthExceededException, whose
/// message the failure repeats after "original message: "): its message.
pub fn immense_term_cause(failure: &str) -> Option<&str> {
    if !failure.starts_with("Document contains at least one immense term in field=") {
        return None;
    }
    let (_, cause) = failure.rsplit_once(", original message: ")?;
    cause.starts_with("bytes can be at most ").then_some(cause)
}

fn immense_term(field: &str, term: &[u8], analyzed: bool) -> String {
    let prefix: Vec<String> = term.iter().take(30).map(|b| (*b as i8).to_string()).collect();
    if analyzed {
        format!(
            "Document contains at least one immense term in field=\"{field}\" (whose UTF8 encoding is longer than the max length {MAX_TERM_LENGTH}), all of which were skipped.  Please correct the analyzer to not produce such terms.  The prefix of the first immense term is: '[{}]...', original message: bytes can be at most {MAX_TERM_LENGTH} in length; got {}",
            prefix.join(", "),
            term.len()
        )
    } else {
        format!(
            "Document contains at least one immense term in field=\"{field}\" (whose length is longer than the max length {MAX_TERM_LENGTH}), all of which were skipped. The prefix of the first immense term is: '[{}]...'",
            prefix.join(", ")
        )
    }
}

impl IndexingChain {
    pub fn new() -> Self {
        Self::with_field_numbers(FieldNumbers::new(None))
    }

    /// A buffer of an IndexWriter whose global field numbers are `numbers`
    /// (and whose parent field is theirs).
    pub fn with_field_numbers(numbers: FieldNumbers) -> Self {
        let parent_field = numbers.parent_field().map(str::to_string);
        let mut chain = IndexingChain {
            numbers,
            fields: Vec::new(),
            by_name: HashMap::new(),
            field_hash: vec![Vec::new(); 2],
            max_doc: 0,
            stored: Vec::new(),
            vector_order: Vec::new(),
            has_blocks: false,
            parent: None,
            term_vectors: None,
            term_vectors_after: 0,
            bytes_used: 0,
        };
        if let Some(name) = parent_field {
            // the constructor's getOrAddPerField: in the hash, no number yet
            chain.parent = Some(chain.add_per_field(&name, -1));
        }
        chain
    }

    /// SegmentInfo.setHasBlocks, once a block of more than one document is
    /// in the buffer whole.
    pub fn set_has_blocks(&mut self) {
        self.has_blocks = true;
    }

    pub fn max_doc(&self) -> i32 {
        self.max_doc
    }

    pub fn field_numbers(&self) -> &FieldNumbers {
        &self.numbers
    }

    /// The vectors the buffer holds for field `name` (the node count of
    /// its vectors writer).
    pub fn pending_vectors(&self, name: &str) -> usize {
        self.by_name.get(name).map_or(0, |&i| self.fields[i].vectors.len())
    }

    pub fn field_numbers_mut(&mut self) -> &mut FieldNumbers {
        &mut self.numbers
    }

    fn field_index(&mut self, name: &str) -> usize {
        if let Some(&i) = self.by_name.get(name) {
            if self.fields[i].number < 0 {
                // the parent field's first document: initializeFieldInfo
                self.fields[i].number = self.numbers.add_or_get(name, -1);
            }
            return i;
        }
        // FieldInfos.Builder.add: the global number (consumed even when the
        // document fails later, as Lucene's initializeFieldInfo does)
        let number = self.numbers.add_or_get(name, -1);
        self.add_per_field(name, number)
    }

    /// getOrAddPerField for a field not in the hash yet.
    fn add_per_field(&mut self, name: &str, number: i32) -> usize {
        let i = self.fields.len();
        let mut fd = FieldData::new(name, number);
        fd.soft_deletes = self.numbers.is_soft_deletes_field(name);
        fd.parent_field = self.numbers.is_parent_field(name);
        self.fields.push(fd);
        self.by_name.insert(name.to_string(), i);
        // getOrAddPerField: head insertion, rehash at 50% load
        let mask = self.field_hash.len() - 1;
        let pos = crate::java_hash::string_hash_code(name) as u32 as usize & mask;
        self.field_hash[pos].insert(0, i);
        if self.fields.len() >= self.field_hash.len() / 2 {
            self.rehash();
        }
        i
    }

    fn rehash(&mut self) {
        let new_len = self.field_hash.len() * 2;
        let mut table: Vec<Vec<usize>> = vec![Vec::new(); new_len];
        for chain in &self.field_hash {
            for &fi in chain {
                let pos = crate::java_hash::string_hash_code(&self.fields[fi].name) as u32 as usize & (new_len - 1);
                table[pos].insert(0, fi);
            }
        }
        self.field_hash = table;
    }

    /// DocumentsWriterPerThread.ramBytesUsed: the bytes the buffered
    /// documents hold. Lucene adds up the sizes of the pool blocks and
    /// arrays it allocates for them (sized for the JVM's objects); this
    /// buffer keeps them in its own structures, and adds up what each
    /// document put there: the terms new to the buffer, each posting with
    /// its positions, offsets and payloads, the norms, doc values, points,
    /// vectors, term vectors and stored fields.
    pub fn ram_bytes_used(&self) -> i64 {
        self.bytes_used
    }

    /// processDocument of a document on its own (the last of its block).
    pub fn add_document(
        &mut self,
        doc: &[DocField],
        norm: &dyn Fn(&str, IndexOptions, &InvertState) -> i64,
    ) -> Result<(), String> {
        self.add_document_in_block(doc, norm, true)
    }

    /// processDocument. `norm` computes a field's norm from its invert state
    /// (the similarity's computeNorm); `last_in_block`: the document ends
    /// its block (it gets the parent field's value). On error nothing of
    /// the document is kept and no docID is consumed.
    pub fn add_document_in_block(
        &mut self,
        doc: &[DocField],
        norm: &dyn Fn(&str, IndexOptions, &InvertState) -> i64,
        last_in_block: bool,
    ) -> Result<(), String> {
        if let Some(p) = self.parent {
            let name = &self.fields[p].name;
            if let Some(f) = doc.iter().find(|f| &f.name == name) {
                return Err(format!("\"{}\" is a reserved field and should not be added to any document", f.name));
            }
        }
        // the parent field first, before the document's own fields
        let parent_value: Option<DocField> = match (self.parent, last_in_block) {
            (Some(p), true) => {
                Some(DocField { doc_value: Some(DocValue::Numeric(-1)), ..DocField::new(self.fields[p].name.clone()) })
            }
            _ => None,
        };
        let doc_id = self.max_doc;
        let fields_before = self.fields.len();
        // schema checks and per-doc accumulation (nothing is committed yet)
        let mut states: HashMap<usize, DocFieldState> = HashMap::new();
        let mut order: Vec<usize> = Vec::new();
        let mut schema: HashMap<usize, (IndexOptions, bool, DocValuesKind, usize, usize, bool)> = HashMap::new();
        let mut vector_schema: HashMap<usize, VectorSchema> = HashMap::new();
        let mut vector_new: Vec<usize> = Vec::new();
        let mut stored: Vec<(i32, StoredW)> = Vec::new();
        // FieldSchema.storeTermVector of the indexed fields
        let mut tv_schema: HashMap<usize, bool> = HashMap::new();

        let result = (|| -> Result<(), String> {
            for f in parent_value.iter().chain(doc.iter()) {
                let fi = self.field_index(&f.name);
                let fd = &self.fields[fi];
                let sch = schema
                    .entry(fi)
                    .or_insert((fd.index_options, fd.omit_norms, fd.dv_kind, fd.point_bytes, fd.point_dims, fd.dv_skip_index));
                let st = states.entry(fi).or_insert_with(|| {
                    order.push(fi);
                    DocFieldState::default()
                });
                if let Some((opts, omit_norms, value)) = &f.invert {
                    if sch.0 == IndexOptions::None {
                        sch.0 = *opts;
                        sch.1 = *omit_norms;
                    } else if sch.0 != *opts {
                        return Err(format!(
                            "cannot change field \"{}\" from index options={:?} to inconsistent index options={:?}",
                            f.name, sch.0, opts
                        ));
                    }
                    // FieldSchema.setIndexOptions, then FieldInfo.verifySameSchema
                    let known = (fd.index_options != IndexOptions::None).then_some(fd.store_term_vector);
                    let store_tv = *tv_schema.entry(fi).or_insert(known.unwrap_or(f.term_vectors.store));
                    if store_tv != f.term_vectors.store {
                        return Err(format!(
                            "cannot change field \"{}\" from storeTermVector={store_tv} to inconsistent storeTermVector={}",
                            f.name, f.term_vectors.store
                        ));
                    }
                    if !st.indexed {
                        st.invert.reset();
                        st.indexed = true;
                        st.tv = f.term_vectors;
                    } else if st.tv != f.term_vectors {
                        // TermVectorsConsumerPerField.start for a later value
                        let which = if st.tv.store != f.term_vectors.store {
                            "storeTermVectors"
                        } else if st.tv.positions != f.term_vectors.positions {
                            "storeTermVectorPositions"
                        } else if st.tv.offsets != f.term_vectors.offsets {
                            "storeTermVectorOffsets"
                        } else {
                            "storeTermVectorPayloads"
                        };
                        return Err(format!(
                            "all instances of a given field name must have the same term vectors settings ({which} changed for field=\"{}\")",
                            f.name
                        ));
                    }
                    invert(&f.name, *opts, value, st)?;
                }
                if f.invert.is_none() {
                    // IndexingChain.verifyUnIndexedFieldType
                    let tv = f.term_vectors;
                    let what = if tv.store {
                        Some("term vectors")
                    } else if tv.positions {
                        Some("term vector positions")
                    } else if tv.offsets {
                        Some("term vector offsets")
                    } else if tv.payloads {
                        Some("term vector payloads")
                    } else {
                        None
                    };
                    if let Some(what) = what {
                        return Err(format!("cannot store {what} for a field that is not indexed (field=\"{}\")", f.name));
                    }
                }
                if let Some(dv) = &f.doc_value {
                    let kind = match dv {
                        DocValue::Numeric(_) => DocValuesKind::Numeric,
                        DocValue::Binary(_) => DocValuesKind::Binary,
                        DocValue::SortedNumeric(_) => DocValuesKind::SortedNumeric,
                        DocValue::Sorted(_) => DocValuesKind::Sorted,
                        DocValue::SortedSet(_) => DocValuesKind::SortedSet,
                    };
                    if sch.2 == DocValuesKind::None {
                        sch.2 = kind;
                        sch.5 = f.dv_skip_index;
                    } else if sch.2 != kind {
                        return Err(format!(
                            "cannot change field \"{}\" from doc values type={:?} to inconsistent doc values type={:?}",
                            f.name, sch.2, kind
                        ));
                    } else if sch.5 != f.dv_skip_index {
                        // FieldInfo.verifySameDocValuesSkipIndex
                        let name = |range: bool| if range { "RANGE" } else { "NONE" };
                        return Err(format!(
                            "cannot change field \"{}\" from docValuesSkipIndexType={} to inconsistent docValuesSkipIndexType={}",
                            f.name,
                            name(sch.5),
                            name(f.dv_skip_index)
                        ));
                    }
                    let single = matches!(kind, DocValuesKind::Numeric | DocValuesKind::Binary | DocValuesKind::Sorted);
                    if single && st.dv_seen {
                        return Err(format!(
                            "DocValuesField \"{}\" appears more than once in this document (only one value is allowed per field)",
                            f.name
                        ));
                    }
                    st.dv_seen = true;
                    match dv {
                        DocValue::Numeric(v) | DocValue::SortedNumeric(v) => st.dv_numbers.push(*v),
                        DocValue::Binary(b) => st.dv_binary = Some(b.clone()),
                        DocValue::Sorted(b) | DocValue::SortedSet(b) => {
                            if b.len() > MAX_TERM_LENGTH {
                                return Err(format!(
                                    "DocValuesField \"{}\" is too large, must be <= {MAX_TERM_LENGTH}",
                                    f.name
                                ));
                            }
                            st.dv_terms.push(b.clone())
                        }
                    }
                }
                if let Some(p) = &f.point {
                    let bytes = p.len() / f.point_dims;
                    if sch.3 == 0 {
                        sch.3 = bytes;
                        sch.4 = f.point_dims;
                    } else if (sch.3, sch.4) != (bytes, f.point_dims) {
                        // FieldInfo.verifySamePointsOptions
                        return Err(format!(
                            "cannot change field \"{}\" from points dimensionCount={}, indexDimensionCount={}, numBytes={} \
                             to inconsistent dimensionCount={}, indexDimensionCount={}, numBytes={}",
                            f.name, sch.4, sch.4, sch.3, f.point_dims, f.point_dims, bytes
                        ));
                    }
                }
                if let Some(v) = &f.vector {
                    match vector_schema.get(&fi).or(self.fields[fi].vector.as_ref()) {
                        None => {
                            vector_schema.insert(fi, v.schema.clone());
                            vector_new.push(fi);
                        }
                        Some(had)
                            if had.dims != v.schema.dims
                                || had.encoding != v.schema.encoding
                                || had.similarity != v.schema.similarity =>
                        {
                            // FieldInfo.verifySameVectorOptions
                            return Err(format!(
                                "cannot change field \"{}\" from vector dimension={}, vector encoding={}, vector similarity function={} \
                                 to inconsistent vector dimension={}, vector encoding={}, vector similarity function={}",
                                f.name,
                                had.dims,
                                had.encoding_name(),
                                had.similarity_name(),
                                v.schema.dims,
                                v.schema.encoding_name(),
                                v.schema.similarity_name()
                            ));
                        }
                        Some(_) => {}
                    }
                    if st.vector.is_some() {
                        return Err(format!(
                            "VectorValuesField \"{}\" appears more than once in this document (only one value is allowed per field)",
                            f.name
                        ));
                    }
                    st.vector = Some(v.data.clone());
                }
                if let Some(s) = &f.stored {
                    stored.push((self.fields[fi].number, s.clone()));
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            // roll back fields first seen in this document
            // (Lucene keeps such fields in its hash; a failed document
            // consumes no docID here, so they are dropped entirely)
            for f in self.fields.drain(fields_before..) {
                self.by_name.remove(&f.name);
            }
            for chain in &mut self.field_hash {
                chain.retain(|&fi| fi < fields_before);
            }
            return Err(e);
        }

        // commit: schema, postings, norms, doc values, points, stored fields
        for (fi, store_tv) in tv_schema {
            self.fields[fi].store_term_vector = store_tv;
        }
        for (fi, (opts, omit_norms, dv, pb, pd, skip)) in schema {
            let fd = &mut self.fields[fi];
            fd.index_options = opts;
            fd.omit_norms = omit_norms;
            fd.dv_kind = dv;
            fd.dv_skip_index = skip;
            fd.point_bytes = pb;
            fd.point_dims = pd;
        }
        // VectorValuesConsumer.addField as each vector field is first met
        for fi in vector_new {
            let fd = &mut self.fields[fi];
            self.vector_order.push(fd.number);
            fd.vector = vector_schema.remove(&fi);
        }
        // TermVectorsConsumer: a field with term vectors indexed for the first
        // time in the buffer starts the writer, which fills in the earlier
        // documents empty
        if self.term_vectors.is_none()
            && order.iter().any(|fi| states[fi].indexed && self.fields[*fi].store_term_vector)
        {
            self.term_vectors = Some(vec![Vec::new(); doc_id as usize]);
            self.term_vectors_after = self.vector_order.len();
        }
        let mut added = 0usize;
        if self.term_vectors.is_some() {
            let doc_tv = document_term_vectors(&self.fields, &order, &states);
            added += size_of::<crate::term_vectors::TvDoc>() + doc_tv.len() * size_of::<crate::term_vectors::TvField>();
            self.term_vectors.as_mut().expect("started").push(doc_tv);
        }
        for fi in order {
            let st = states.remove(&fi).expect("state");
            let fd = &mut self.fields[fi];
            if st.indexed {
                if st.saw_payloads {
                    fd.store_payloads = true;
                }
                let norm_value = if fd.omit_norms {
                    1
                } else if st.invert.length == 0 {
                    0 // the field exists in this document but had no indexed tokens
                } else {
                    norm(&fd.name, fd.index_options, &st.invert)
                };
                if !fd.omit_norms {
                    fd.norms.push((doc_id, norm_value));
                    added += size_of::<(i32, i64)>();
                }
                let posting_norm = if fd.omit_norms { 1 } else { norm_value };
                for term in st.term_order {
                    let positions = &st.terms[&term];
                    let with_pos = fd.index_options >= IndexOptions::DocsAndFreqsAndPositions;
                    let offsets = match fd.index_options {
                        IndexOptions::DocsAndFreqsAndPositionsAndOffsets => st.offsets.get(&term).cloned().unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    let mut payloads = if with_pos { st.payloads.get(&term).cloned().unwrap_or_default() } else { Vec::new() };
                    if !payloads.is_empty() {
                        payloads.resize(positions.len(), Vec::new());
                    }
                    let freq = st.custom_freqs.get(&term).map_or(positions.len() as i32, |&f| f as i32);
                    let positions = if with_pos { positions.clone() } else { Vec::new() };
                    added += size_of::<Posting>()
                        + positions.len() * size_of::<i32>()
                        + offsets.len() * size_of::<(i32, i32)>()
                        + payloads.iter().map(|p| size_of::<Vec<u8>>() + p.len()).sum::<usize>();
                    let postings = match fd.postings.get_mut(&term) {
                        Some(postings) => postings,
                        None => {
                            // a term new to the buffer: its bytes and its entry
                            added += term.len() + size_of::<(Vec<u8>, Vec<Posting>)>();
                            fd.postings.entry(term.clone()).or_default()
                        }
                    };
                    postings.push(Posting { doc: doc_id, freq, positions, offsets, norm: posting_norm, payloads });
                }
            }
            if !st.dv_numbers.is_empty() {
                let mut vs = st.dv_numbers;
                vs.sort_unstable(); // SortedNumericDocValuesWriter sorts each doc's values
                added += size_of::<i32>() + size_of::<usize>() + vs.len() * size_of::<i64>();
                fd.dv_numbers.push(doc_id, &vs);
            }
            if let Some(b) = st.dv_binary {
                added += size_of::<(i32, Vec<u8>)>() + b.len();
                fd.dv_binary.push((doc_id, b));
            }
            if !st.dv_terms.is_empty() {
                let mut ts = st.dv_terms;
                ts.sort();
                ts.dedup(); // SortedSetDocValuesWriter keeps each term once per doc
                added += size_of::<(i32, Vec<Vec<u8>>)>() + ts.iter().map(|t| size_of::<Vec<u8>>() + t.len()).sum::<usize>();
                fd.dv_terms.push((doc_id, ts));
            }
            if let Some(v) = st.vector {
                added += size_of::<(i32, Vec<u8>)>() + v.len();
                fd.vectors.push((doc_id, v));
            }
        }
        for f in doc {
            if let Some(p) = &f.point {
                let fi = self.by_name[&f.name];
                added += size_of::<(Vec<u8>, i32)>() + p.len();
                self.fields[fi].points.push((p.clone(), doc_id));
            }
        }
        let blob = crate::segment_writer::encode_stored_doc(&stored);
        added += size_of::<(Vec<u8>, u32)>() + blob.len();
        self.stored.push((blob, stored.len() as u32));
        self.bytes_used += added as i64;
        self.max_doc += 1;
        Ok(())
    }

    pub fn finish(self) -> InvertedSegment {
        self.into_parts().0
    }

    /// The flushed segment (fields in field-number order, as FieldInfos
    /// iterates them) and the global field numbers for the next buffer.
    /// A field in the hash without a number (the parent field of a buffer
    /// without a block end) has no FieldInfo and is left out.
    pub fn into_parts(self) -> (InvertedSegment, FieldNumbers) {
        let flush_order = self
            .field_hash
            .iter()
            .flatten()
            .map(|&fi| self.fields[fi].number)
            .filter(|n| *n >= 0)
            .collect();
        let mut fields: Vec<FieldData> = self.fields.into_iter().filter(|f| f.number >= 0).collect();
        fields.sort_by_key(|f| f.number);
        (
            InvertedSegment {
                max_doc: self.max_doc,
                fields,
                flush_order,
                stored: self.stored,
                vector_order: self.vector_order,
                has_blocks: self.has_blocks,
                index_sort: Vec::new(),
                term_vectors: self.term_vectors,
                term_vectors_after: self.term_vectors_after,
            },
            self.numbers,
        )
    }
}

/// TermVectorsConsumer.finishDocument: the document's fields that store
/// term vectors and got terms, by name, each term with its occurrences
/// (TermVectorsConsumerPerField.finishDocument: the terms sorted).
fn document_term_vectors(
    fields: &[FieldData],
    order: &[usize],
    states: &HashMap<usize, DocFieldState>,
) -> crate::term_vectors::TvDoc {
    use crate::term_vectors::{TvField, TvOccurrence, TvTerm};
    let mut with_terms: Vec<usize> = order
        .iter()
        .copied()
        .filter(|fi| {
            let st = &states[fi];
            st.indexed && st.tv.store && !st.terms.is_empty()
        })
        .collect();
    with_terms.sort_by(|a, b| fields[*a].name.cmp(&fields[*b].name));
    with_terms
        .into_iter()
        .map(|fi| {
            let st = &states[&fi];
            // TermVectorsConsumerPerField.doVectorPayloads
            let vector_payloads = st.tv.positions && st.tv.payloads;
            let mut terms: Vec<&Vec<u8>> = st.terms.keys().collect();
            terms.sort();
            let term = |term: &Vec<u8>| {
                let positions = &st.terms[term];
                let offsets = st.tv_offsets.get(term);
                let occurrences = if st.tv.positions || st.tv.offsets {
                    (0..positions.len())
                        .map(|k| {
                            let (start, end) = offsets.map_or((-1, -1), |o| o[k]);
                            TvOccurrence {
                                position: if st.tv.positions { positions[k] } else { -1 },
                                start_offset: start,
                                end_offset: end,
                                payload: if vector_payloads {
                                    st.payloads.get(term).and_then(|p| p.get(k)).cloned().unwrap_or_default()
                                } else {
                                    Vec::new()
                                },
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                // TermVectorsConsumerPerField.newTerm / addTerm: the
                // tokens' frequencies
                let freq = st.custom_freqs.get(term).map_or(positions.len() as u32, |&f| f as u32);
                TvTerm { term: term.clone(), freq, occurrences }
            };
            TvField {
                number: fields[fi].number,
                positions: st.tv.positions,
                offsets: st.tv.offsets,
                // hasPayloads: enabled, and a payload seen in the field
                payloads: vector_payloads && st.payloads.values().flatten().any(|p| !p.is_empty()),
                terms: terms.into_iter().map(term).collect(),
            }
        })
        .collect()
}

/// PerField.invert for one value.
fn invert(field: &str, opts: IndexOptions, value: &InvertValue, st: &mut DocFieldState) -> Result<(), String> {
    let add_term = |st: &mut DocFieldState, term: &[u8], position: i64| {
        match st.terms.get_mut(term) {
            Some(p) => p.push(position as i32),
            None => {
                st.invert.unique_term_count += 1;
                st.terms.insert(term.to_vec(), vec![position as i32]);
                st.term_order.push(term.to_vec());
            }
        }
    };
    match value {
        InvertValue::Failing(e) => return Err(e.clone()),
        InvertValue::Feature { term, freq } => {
            // IndexingChain.invertTokenStream: a custom frequency needs
            // frequencies and no positions
            if *freq != 1 && opts == IndexOptions::Docs {
                return Err(format!("field \"{field}\": must index term freq while using custom TermFrequencyAttribute"));
            }
            if *freq != 1 && opts >= IndexOptions::DocsAndFreqsAndPositions {
                return Err(format!("field \"{field}\": cannot index positions while using custom TermFrequencyAttribute"));
            }
            if term.len() > MAX_TERM_LENGTH {
                return Err(immense_term(field, term, true));
            }
            st.invert.position += 1;
            st.invert.last_position = st.invert.position;
            st.invert.length += *freq as i64;
            let pos = st.invert.position;
            add_term(st, term, pos);
            *st.custom_freqs.entry(term.clone()).or_insert(0) += *freq as i64;
        }
        InvertValue::Term(term) => {
            if opts >= IndexOptions::DocsAndFreqsAndPositions {
                return Err(format!(
                    "Fields that are tokenized or index proximity data must produce a non-null TokenStream, but {field} did not"
                ));
            }
            if term.len() > MAX_TERM_LENGTH {
                return Err(immense_term(field, term, false));
            }
            st.invert.position += 1;
            st.invert.length += 1;
            st.invert.length += 1; // invertTerm counts the term twice (Lucene 10.5.2 as written)
            let pos = st.invert.position;
            add_term(st, term, pos);
        }
        InvertValue::Tokens { tokens, final_offset, final_position_increment, position_increment_gap, offset_gap } => {
            for t in tokens {
                let pos_incr = t.position_increment as i64;
                st.invert.position += pos_incr;
                if st.invert.position < st.invert.last_position {
                    return Err(if pos_incr == 0 {
                        format!("first position increment must be > 0 (got 0) for field '{field}'")
                    } else {
                        format!(
                            "position overflowed Integer.MAX_VALUE (got posIncr={pos_incr} lastPosition={} position={}) for field '{field}'",
                            st.invert.last_position, st.invert.position
                        )
                    });
                } else if st.invert.position > MAX_POSITION {
                    return Err(format!(
                        "position {} is too large for field '{field}': max allowed position is {MAX_POSITION}",
                        st.invert.position
                    ));
                }
                st.invert.last_position = st.invert.position;
                if pos_incr == 0 {
                    st.invert.num_overlap += 1;
                }
                let start = st.invert.offset + t.start_offset as i64;
                let end = st.invert.offset + t.end_offset as i64;
                if st.tv.store && st.tv.offsets {
                    st.tv_offsets.entry(t.term.clone()).or_default().push((start as i32, end as i32));
                }
                if opts == IndexOptions::DocsAndFreqsAndPositionsAndOffsets {
                    st.offsets.entry(t.term.clone()).or_default().push((start as i32, end as i32));
                }
                if start < st.invert.last_start_offset || end < start {
                    return Err(format!(
                        "startOffset must be non-negative, and endOffset must be >= startOffset, and offsets must not go backwards startOffset={start},endOffset={end},lastStartOffset={} for field '{field}'",
                        st.invert.last_start_offset
                    ));
                }
                st.invert.last_start_offset = start;
                st.invert.length += 1;
                if t.term.len() > MAX_TERM_LENGTH {
                    return Err(immense_term(field, &t.term, true));
                }
                let pos = st.invert.position;
                add_term(st, &t.term, pos);
                // FreqProxTermsWriterPerField.writeProx (positions indexed)
                // and TermVectorsConsumerPerField.writeProx (vector
                // positions and payloads stored) keep the payloads
                let vector_payloads = st.tv.store && st.tv.positions && st.tv.payloads;
                if opts >= IndexOptions::DocsAndFreqsAndPositions || vector_payloads {
                    // an empty payload is none
                    let payload = t.payload.as_deref().filter(|p| !p.is_empty());
                    let occurrences = st.terms[&t.term].len();
                    match (payload, st.payloads.get_mut(&t.term)) {
                        (Some(p), Some(list)) => list.push(p.to_vec()),
                        (Some(p), None) => {
                            let mut list = vec![Vec::new(); occurrences - 1];
                            list.push(p.to_vec());
                            st.payloads.insert(t.term.clone(), list);
                        }
                        (None, Some(list)) => list.push(Vec::new()),
                        (None, None) => {}
                    }
                    // FieldInfo.setStorePayloads: payloads in the postings
                    if payload.is_some() && opts >= IndexOptions::DocsAndFreqsAndPositions {
                        st.saw_payloads = true;
                    }
                }
            }
            st.invert.position += *final_position_increment as i64;
            st.invert.offset += *final_offset as i64;
            st.invert.position += *position_increment_gap as i64;
            st.invert.offset += *offset_gap as i64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str, terms: &[&str]) -> DocField {
        let mut f = DocField::new(name);
        let tokens = terms
            .iter()
            .map(|t| InvertToken { term: t.as_bytes().to_vec(), position_increment: 1, start_offset: 0, end_offset: 0, payload: None })
            .collect();
        f.invert = Some((
            IndexOptions::DocsAndFreqsAndPositions,
            false,
            InvertValue::Tokens { tokens, final_offset: 0, final_position_increment: 0, position_increment_gap: 100, offset_gap: 1 },
        ));
        f
    }

    fn length_norm(_: &str, _: IndexOptions, s: &InvertState) -> i64 {
        s.length - s.num_overlap
    }

    #[test]
    fn positions_gap_and_norms() {
        let mut chain = IndexingChain::new();
        chain.add_document(&[text("t", &["a", "b"]), text("t", &["a"])], &length_norm).unwrap();
        chain.add_document(&[text("t", &["b"])], &length_norm).unwrap();
        let seg = chain.finish();
        let t = &seg.fields[0];
        let a = &t.postings[&b"a".to_vec()];
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].freq, a[0].positions.clone()), (2, vec![0, 102]));
        assert_eq!(t.norms, vec![(0, 3), (1, 1)]);
        assert_eq!(t.postings[&b"b".to_vec()].iter().map(|p| p.doc).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn single_valued_doc_values_reject_repeats_and_roll_back() {
        let mut chain = IndexingChain::new();
        let mut a = DocField::new("n");
        a.doc_value = Some(DocValue::Numeric(1));
        let mut new_field = DocField::new("fresh");
        new_field.doc_value = Some(DocValue::SortedNumeric(5));
        let err = chain.add_document(&[new_field, a.clone(), a.clone()], &length_norm).unwrap_err();
        assert!(err.contains("appears more than once"), "{err}");
        assert_eq!(chain.max_doc(), 0);
        chain.add_document(&[a], &length_norm).unwrap();
        let seg = chain.finish();
        assert_eq!(seg.fields.len(), 1);
        assert_eq!(seg.fields[0].name, "n");
    }

    #[test]
    fn sorted_set_dedups_and_sorted_numeric_sorts() {
        let mut chain = IndexingChain::new();
        let mut fs = Vec::new();
        for v in ["b", "a", "b"] {
            let mut f = DocField::new("k");
            f.doc_value = Some(DocValue::SortedSet(v.as_bytes().to_vec()));
            fs.push(f);
        }
        for v in [3, 1, 3] {
            let mut f = DocField::new("n");
            f.doc_value = Some(DocValue::SortedNumeric(v));
            fs.push(f);
        }
        chain.add_document(&fs, &length_norm).unwrap();
        let seg = chain.finish();
        assert_eq!(seg.fields[0].dv_terms, vec![(0, vec![b"a".to_vec(), b"b".to_vec()])]);
        let n: Vec<(i32, Vec<i64>)> = seg.fields[1].dv_numbers.iter().map(|(d, v)| (d, v.to_vec())).collect();
        assert_eq!(n, vec![(0, vec![1, 3, 3])]);
    }
}
