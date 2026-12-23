// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/:
//   index/SegmentMerger.java, index/MergeState.java (buildDeletionDocMaps)
//   index/FieldInfos.java (Builder.add), index/MappedMultiFields.java
//   codecs/FieldsConsumer.java, codecs/NormsConsumer.java, codecs/DocValuesConsumer.java,
//   codecs/PointsWriter.java, codecs/KnnVectorsWriter.java (merge)
//   codecs/lucene90/Lucene90PointsWriter.java (merge), util/bkd/BKDWriter.java (merge)
//   codecs/lucene90/compressing/Lucene90CompressingStoredFieldsWriter.java (merge,
//     getMergeStrategy, tooDirty), codecs/StoredFieldsWriter.java (MergeVisitor),
//     index/FilterCodecReader.java (a wrapped reader's stored fields are never bulk-copied)
//   codecs/perfield/PerFieldKnnVectorsFormat.java (FieldsWriter.merge)
//   index/MergeState.java (verifyIndexSort, buildDocMaps), index/MultiSorter.java,
//   index/OrdinalMap.java (global ordinals of the string sorts), index/DocIDMerger.java
//     (sorted), Lucene90CompressingStoredFieldsWriter.java (copyChunks, isLoaded)
//   codecs/lucene90/compressing/Lucene90CompressingTermVectorsWriter.java (merge,
//     canPerformBulkMerge, copyChunks), codecs/TermVectorsWriter.java (addAllDocVectors)
//
// The content of a merged segment: the merge readers' live documents (the
// merge policy's wrapForMerge decides which; a retained soft-deleted
// document counts as live) renumbered in reader order, each format's data
// remapped onto the new doc ids — the in-memory form the segment writers
// take at a flush, so a merged segment goes through the same writers. Where
// a merge visits fields differently from a flush, the result records it:
// doc values, points and vectors in field number order (the merged
// FieldInfos, numbered by the writer's global field numbers: a field takes
// its index-wide number, not the one a reader's segment gave it), every field of the merged field infos present (an entry with
// no documents left is still written), and the postings format receiving
// every field one of the readers has postings for. Stored fields follow
// the writer's merge strategy per reader: BULK (no deletions, same chunk
// size, not too dirty) copies the reader's chunks as they are, DOC copies
// its live documents' serialized bytes into the buffer.
//
// With an index sort, the segments (each sorted already) are interleaved
// by MultiSorter's doc maps when their documents overlap (needsIndexSort):
// every format then writes in the merged order, and the stored fields copy
// each run of consecutive documents of one reader as copyChunks does —
// documents of the chunk the reader has loaded one by one, the whole
// chunks that follow as they are, the rest one by one again. Segments that
// follow one another unchanged merge as without a sort.
//
// Term vectors follow the term vectors writer's merge: a reader without
// deletions written in the same format has its chunks copied, the others
// their live documents' vectors added again.
//
// Not merged here, each an explicit error: payloads, offsets,
// custom term frequencies, points of more than one dimension (the merge
// rebuilds their BKD tree through BKDWriter.add/finish, not ported yet).
//
// JVM artifacts not carried over: the merge instances of the producers,
// DocIDMerger's priority queue (the merged order is known from the doc
// maps), PackedLongValues doc maps and OrdinalMap's packed deltas (plain
// vectors).

use std::collections::BTreeMap;

use crate::field_infos::{DocValuesType, FieldInfo, IndexOptions as FiOptions};
use crate::field_numbers::FieldNumbers;
use crate::index_sort::{is_congruent_sort, merge_doc_maps, sort_to_string, MergeSortInput, SortField};
use crate::indexing_chain::{DocValuesKind, FieldData, IndexOptions, InvertedSegment, VectorSchema};
use crate::postings_writer::Posting;
use crate::reader::{BoxErr, SegmentHandle};
use crate::segment_writer::StoredItem;
use crate::stored_fields::{MergeView, StoredFieldsMode};
use crate::term_vectors::{TvItem, TvView};

/// A merge this port cannot write; callers answer it as an unsupported
/// feature.
#[derive(Debug)]
pub struct NotSupported(pub String);

impl std::fmt::Display for NotSupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotSupported {}

fn not_supported(what: impl Into<String>) -> BoxErr {
    Box::new(NotSupported(what.into()))
}

/// One segment of a merge as the merge policy hands it over.
pub struct MergeInput<'a> {
    pub seg: &'a mut SegmentHandle,
    /// the merge reader's live documents; None: every document
    pub live: Option<Vec<bool>>,
    /// a field whose postings keep only these documents (ES's
    /// PrunePostingsMergePolicy: `_id` postings of live documents only)
    pub postings_filter: Option<(String, Vec<bool>)>,
    /// numeric doc-values fields whose values only these documents keep
    /// (ES's PruningMergePolicy pruning `_recovery_source_size`, and
    /// `_seq_no` where sequence numbers are disabled)
    pub numeric_dv_filter: Option<(Vec<String>, Vec<bool>)>,
    /// a stored field only these documents keep (ES's PruningMergePolicy
    /// pruning `_recovery_source`): the reader is then a filtering one,
    /// which the stored-fields writer never copies in bulk
    pub stored_filter: Option<(String, Vec<bool>)>,
}

impl MergeInput<'_> {
    fn is_live(&self, doc: i32) -> bool {
        self.live.as_ref().is_none_or(|l| l[doc as usize])
    }

    /// The reader's stored fields as the merge reads them, and whether the
    /// writer may copy them in bulk: a stored-fields filter drops its
    /// field from the documents it does not keep (the visitor path writes
    /// every other field as it was serialized).
    fn stored_view(&self, mode: &StoredFieldsMode) -> Result<(MergeView, bool), BoxErr> {
        let mut view = self.seg.stored_merge_view()?;
        let Some((field, keep)) = &self.stored_filter else {
            let bulk = self.live.is_none() && view.bulk_copyable_into(mode);
            return Ok((view, bulk));
        };
        if let Some(number) = self.seg.field(field).map(|f| f.number) {
            for (doc, (blob, count)) in view.docs.iter_mut().enumerate() {
                if !keep[doc] {
                    let (kept, n) = crate::stored_fields::without_field(blob, *count, number)?;
                    *blob = kept;
                    *count = n;
                }
            }
        }
        Ok((view, false))
    }
}

/// How one reader's stored fields reach the merged segment.
pub enum StoredSource {
    /// MergeStrategy.BULK: every chunk copied
    Bulk(MergeView),
    /// MergeStrategy.DOC: the live documents' serialized fields
    Docs(Vec<(Vec<u8>, u32)>),
}

/// A merged segment ready for the codec's writers.
pub struct MergedSegment {
    /// the fields (merged field infos, number order) and their data;
    /// `stored` is left empty, see `stored`
    pub segment: InvertedSegment,
    pub stored: Vec<StoredSource>,
    /// numbers of the fields the postings format receives
    pub postings_fields: Vec<i32>,
    /// per reader: old doc id -> new doc id (-1: dropped)
    pub doc_maps: Vec<Vec<i32>>,
    /// a sorted merge's stored fields: the readers' stored fields and what
    /// the writer copies from them, in the merged order (`stored` is then
    /// empty)
    pub sorted_stored: Option<(Vec<MergeView>, Vec<SortedStored>)>,
    /// the term vectors (when the merged field infos have any)
    pub term_vectors: Option<TermVectorsMerge>,
}

/// The readers' term vectors (None: a reader without) and what the term
/// vectors writer takes from them, in the merged order.
pub struct TermVectorsMerge {
    pub views: Vec<Option<TvView>>,
    pub steps: Vec<SortedStored>,
}

impl TermVectorsMerge {
    /// The term vectors writer's input.
    pub fn items(&self) -> Vec<TvItem<'_>> {
        self.steps
            .iter()
            .map(|s| match *s {
                SortedStored::Doc { reader, doc } => match &self.views[reader] {
                    Some(view) => TvItem::Doc(&view.docs[doc]),
                    None => TvItem::Empty,
                },
                SortedStored::Chunk { reader, chunk } => {
                    TvItem::Chunk(&self.views[reader].as_ref().expect("a bulk reader has term vectors").chunks[chunk])
                }
            })
            .collect()
    }
}

/// One step of a sorted merge's stored fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortedStored {
    /// copyOneDoc: a document of reader `reader`
    Doc { reader: usize, doc: usize },
    /// copyChunks: chunk `chunk` of reader `reader` as it is
    Chunk { reader: usize, chunk: usize },
}

impl MergedSegment {
    /// The stored-fields writer's input, reader after reader (in the merged
    /// order for a sorted merge).
    pub fn stored_items(&self) -> Vec<StoredItem<'_>> {
        if let Some((views, steps)) = &self.sorted_stored {
            return steps
                .iter()
                .map(|s| match *s {
                    SortedStored::Doc { reader, doc } => {
                        let (blob, n) = &views[reader].docs[doc];
                        StoredItem::Doc { blob, num_fields: *n }
                    }
                    SortedStored::Chunk { reader, chunk } => StoredItem::Chunk(&views[reader].chunks[chunk]),
                })
                .collect();
        }
        let mut items = Vec::new();
        for source in &self.stored {
            match source {
                StoredSource::Bulk(view) => items.extend(view.chunks.iter().map(StoredItem::Chunk)),
                StoredSource::Docs(docs) => {
                    items.extend(docs.iter().map(|(b, n)| StoredItem::Doc { blob: b, num_fields: *n }))
                }
            }
        }
        items
    }
}

fn index_options(o: FiOptions, field: &str) -> Result<IndexOptions, BoxErr> {
    Ok(match o {
        FiOptions::None => IndexOptions::None,
        FiOptions::Docs => IndexOptions::Docs,
        FiOptions::DocsAndFreqs => IndexOptions::DocsAndFreqs,
        FiOptions::DocsAndFreqsAndPositions => IndexOptions::DocsAndFreqsAndPositions,
        FiOptions::DocsAndFreqsAndPositionsAndOffsets => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
        other => return Err(not_supported(format!("merging field [{field}] indexed with {other:?}"))),
    })
}

fn dv_kind(t: DocValuesType) -> DocValuesKind {
    match t {
        DocValuesType::None => DocValuesKind::None,
        DocValuesType::Numeric => DocValuesKind::Numeric,
        DocValuesType::Binary => DocValuesKind::Binary,
        DocValuesType::Sorted => DocValuesKind::Sorted,
        DocValuesType::SortedSet => DocValuesKind::SortedSet,
        DocValuesType::SortedNumeric => DocValuesKind::SortedNumeric,
    }
}

/// FieldInfo.verifySameSchema, as far as the merged formats depend on it.
fn verify_same_schema(a: &FieldInfo, b: &FieldInfo) -> Result<(), BoxErr> {
    let same = a.index_options == b.index_options
        && a.doc_values == b.doc_values
        && a.omit_norms == b.omit_norms
        && a.point_data_dims == b.point_data_dims
        && a.point_index_dims == b.point_index_dims
        && a.point_num_bytes == b.point_num_bytes
        && a.vector_dimension == b.vector_dimension
        && a.vector_encoding == b.vector_encoding
        && a.vector_similarity == b.vector_similarity
        && a.soft_deletes == b.soft_deletes;
    if same {
        Ok(())
    } else {
        Err(format!("cannot merge field [{}]: its schema differs between segments", a.name).into())
    }
}

/// SegmentMerger.merge over `inputs` (in merge order). `vector_schema`
/// gives the vectors format the codec writes a vector field with (the
/// field's current mapping); `stored_mode` the stored-fields mode it writes
/// (which readers it may copy chunks from).
pub fn merge(
    inputs: &mut [MergeInput],
    vector_schema: &dyn Fn(&str) -> Option<VectorSchema>,
    index_sort: &[SortField],
    stored_mode: &StoredFieldsMode,
    numbers: &mut FieldNumbers,
) -> Result<MergedSegment, BoxErr> {
    // MergeState.buildDeletionDocMaps
    let mut doc_maps = Vec::with_capacity(inputs.len());
    let mut total = 0i32;
    for input in inputs.iter() {
        let mut map = vec![-1i32; input.seg.max_doc as usize];
        for (doc, slot) in map.iter_mut().enumerate() {
            if input.is_live(doc as i32) {
                *slot = total;
                total += 1;
            }
        }
        doc_maps.push(map);
    }
    // MergeState.verifyIndexSort, buildDocMaps
    let mut sorted = false;
    if !index_sort.is_empty() {
        for input in inputs.iter() {
            if !is_congruent_sort(index_sort, &input.seg.index_sort) {
                return Err(format!(
                    "index sort mismatch: merged segment has sort={} but to-be-merged segment has sort={}",
                    sort_to_string(index_sort),
                    if input.seg.index_sort.is_empty() { "null".to_string() } else { sort_to_string(&input.seg.index_sort) }
                )
                .into());
            }
        }
        if let Some(maps) = sort_doc_maps(inputs, index_sort)? {
            doc_maps = maps;
            sorted = true;
        }
    }

    // SegmentMerger.mergeFieldInfos: each reader's field infos in turn,
    // through a FieldInfos.Builder over the writer's global field numbers
    // (Builder.add: a name met first takes globalFieldNumbers.addOrGet,
    // the number the index gave the field, which a segment written before
    // the field got it may not carry: a doc-values update generation
    // numbers a field new to its segment after the segment's own)
    let mut merged: Vec<FieldInfo> = Vec::new();
    for input in inputs.iter() {
        for fi in &input.seg.fields {
            match merged.iter_mut().find(|m| m.name == fi.name) {
                Some(m) => {
                    verify_same_schema(m, fi)?;
                    // FieldInfo.setStorePayloads: any input's payloads
                    m.store_payloads |= fi.store_payloads;
                }
                None => {
                    let mut fi = fi.clone();
                    fi.number = numbers.add_or_get(&fi.name, fi.number);
                    merged.push(fi);
                }
            }
        }
    }
    merged.sort_by_key(|f| f.number);

    let mut fields: Vec<FieldData> = Vec::with_capacity(merged.len());
    let mut postings_fields = Vec::new();
    for fi in &merged {
        let mut fd = FieldData::new(&fi.name, fi.number);
        fd.index_options = index_options(fi.index_options, &fi.name)?;
        fd.omit_norms = fi.omit_norms;
        fd.store_term_vector = fi.store_term_vector;
        fd.store_payloads = fi.store_payloads;
        fd.soft_deletes = fi.soft_deletes;
        fd.parent_field = fi.parent_field;
        fd.dv_kind = dv_kind(fi.doc_values);
        fd.dv_skip_index = fi.doc_values_skip_index != 0;
        if fi.point_data_dims > 0 {
            if fi.point_data_dims != 1 || fi.point_index_dims != 1 {
                return Err(not_supported(format!(
                    "merging the {}-dimensional points of field [{}]",
                    fi.point_data_dims, fi.name
                )));
            }
            fd.point_dims = 1;
            fd.point_bytes = fi.point_num_bytes as usize;
        }
        if fi.vector_dimension > 0 {
            let schema = vector_schema(&fi.name)
                .ok_or_else(|| not_supported(format!("merging the vectors of field [{}] without its mapping", fi.name)))?;
            if schema.dims != fi.vector_dimension as u32
                || schema.encoding != fi.vector_encoding
                || schema.similarity != fi.vector_similarity
            {
                return Err(format!("the vectors of field [{}] differ from its mapping", fi.name).into());
            }
            fd.vector = Some(schema);
        }
        merge_field(inputs, &doc_maps, fi, &mut fd, &mut postings_fields, sorted)?;
        fields.push(fd);
    }

    // Lucene90CompressingStoredFieldsWriter.merge: a strategy per reader
    let mut stored = Vec::with_capacity(inputs.len());
    let sorted_stored = if sorted { Some(sorted_stored_fields(inputs, &doc_maps, stored_mode)?) } else { None };
    for input in inputs.iter().filter(|_| !sorted) {
        let (view, bulk) = input.stored_view(stored_mode)?;
        stored.push(if bulk {
            StoredSource::Bulk(view)
        } else {
            let docs = view.docs.into_iter().enumerate().filter(|(d, _)| input.is_live(*d as i32)).map(|(_, x)| x).collect();
            StoredSource::Docs(docs)
        });
    }

    // SegmentMerger.mergeTermVectors when the merged field infos have any
    let term_vectors =
        if merged.iter().any(|f| f.store_term_vector) { Some(merge_term_vectors(inputs, &doc_maps, sorted)?) } else { None };

    let numbers: Vec<i32> = fields.iter().map(|f| f.number).collect();
    let vector_order: Vec<i32> = fields.iter().filter(|f| f.vector.is_some()).map(|f| f.number).collect();
    // IndexWriter._mergeInit: the merged segment has blocks when any of the
    // merged segments has them, whatever their deletions
    let has_blocks = inputs.iter().any(|i| i.seg.has_blocks);
    Ok(MergedSegment {
        segment: InvertedSegment {
            max_doc: total,
            fields,
            flush_order: numbers,
            stored: Vec::new(),
            vector_order,
            has_blocks,
            index_sort: index_sort.to_vec(),
            // the merged segment's term vectors come from `term_vectors`
            term_vectors: None,
            term_vectors_after: 0,
        },
        stored,
        postings_fields,
        doc_maps,
        sorted_stored,
        term_vectors,
    })
}

/// MultiSorter.sort over the merge's readers: the keys of each sort field
/// read from the readers' doc values (string sorts through global
/// ordinals, OrdinalMap), the parents of their blocks, their live docs.
fn sort_doc_maps(inputs: &mut [MergeInput], sort: &[SortField]) -> Result<Option<Vec<Vec<i32>>>, BoxErr> {
    let mut keys: Vec<Vec<Vec<i64>>> = vec![Vec::new(); inputs.len()];
    for field in sort {
        let name = field.field();
        if matches!(field, SortField::Binary { .. }) {
            // BinarySorter.getComparableValues: each reader's keys from its
            // binary doc values (and the subclass's companion), compared
            // across readers in unsigned byte order
            let companion = field.binary_companion();
            let mut per_reader: Vec<Vec<Option<Vec<u8>>>> = Vec::with_capacity(inputs.len());
            for input in inputs.iter_mut() {
                let max_doc = input.seg.max_doc as usize;
                let mut doc_keys = vec![None; max_doc];
                match input.seg.field(name).map(|f| f.doc_values) {
                    None | Some(DocValuesType::None) => {}
                    Some(t) if !field.doc_values_types().contains(&t.name()) => {
                        return Err(field.unexpected_doc_values(t.name()).into())
                    }
                    Some(_) => {
                        let blobs = input.seg.binary_dv_by_doc(name)?.unwrap_or_default();
                        let counts = match &companion {
                            Some(c) if input.seg.field(c).is_some_and(|f| f.doc_values != DocValuesType::None) => {
                                Some(input.seg.numeric_dv_by_doc(c)?.unwrap_or_default())
                            }
                            _ => None,
                        };
                        for (doc, blob) in blobs.iter().enumerate() {
                            let Some(blob) = blob else { continue };
                            let count =
                                counts.as_ref().map(|c| c.get(doc).and_then(|v| v.first().copied()).unwrap_or(0));
                            doc_keys[doc] = field.binary_key(blob, count)?;
                        }
                    }
                }
                per_reader.push(doc_keys);
            }
            for (r, ranks) in field.binary_ranks(&per_reader).into_iter().enumerate() {
                keys[r].push(ranks);
            }
            continue;
        }
        // per reader: the values of each document (numbers, or segment
        // ordinals with the segment's dictionary)
        let mut per_reader: Vec<Vec<Vec<i64>>> = Vec::with_capacity(inputs.len());
        let mut dicts: Vec<Vec<Vec<u8>>> = Vec::with_capacity(inputs.len());
        for input in inputs.iter_mut() {
            let kind = input.seg.field(name).map(|f| f.doc_values);
            match kind {
                None | Some(DocValuesType::None) => {
                    per_reader.push(Vec::new());
                    dicts.push(Vec::new());
                }
                // DocValues.checkField
                Some(t) if !field.doc_values_types().contains(&t.name()) => {
                    return Err(field.unexpected_doc_values(t.name()).into())
                }
                Some(_) if field.reads_ordinals() => {
                    let (ords, dict) = input.seg.ordinal_dv_by_doc(name)?.unwrap_or_default();
                    per_reader.push(ords.into_iter().map(|os| os.into_iter().map(|o| o as i64).collect()).collect());
                    dicts.push(dict);
                }
                Some(_) => {
                    per_reader.push(input.seg.numeric_dv_by_doc(name)?.unwrap_or_default());
                    dicts.push(Vec::new());
                }
            }
        }
        if field.reads_ordinals() {
            // OrdinalMap: segment ordinals onto the ordinals of the union
            // of the segments' terms
            let mut global: Vec<&Vec<u8>> = dicts.iter().flatten().collect();
            global.sort();
            global.dedup();
            for (values, dict) in per_reader.iter_mut().zip(&dicts) {
                let to_global: Vec<i64> =
                    dict.iter().map(|t| global.binary_search(&t).expect("term in the union") as i64).collect();
                for ords in values.iter_mut() {
                    for o in ords.iter_mut() {
                        *o = to_global[*o as usize];
                    }
                }
            }
        }
        for (r, input) in inputs.iter().enumerate() {
            let values = &per_reader[r];
            let docs = values.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(d, v)| (d as i32, v.as_slice()));
            keys[r].push(field.keys(input.seg.max_doc as usize, docs, true));
        }
    }
    let mut parents: Vec<Option<Vec<bool>>> = Vec::with_capacity(inputs.len());
    for input in inputs.iter_mut() {
        if !input.seg.has_blocks {
            parents.push(None);
            continue;
        }
        let Some(parent) = input.seg.fields.iter().find(|f| f.parent_field).map(|f| f.name.clone()) else {
            return Err("parent field is not set but the index has blocks and uses index sorting. indexCreatedVersionMajor: 10".into());
        };
        let values = input.seg.numeric_dv_by_doc(&parent)?.unwrap_or_default();
        let mut bits = vec![false; input.seg.max_doc as usize];
        for (d, v) in values.iter().enumerate() {
            bits[d] = !v.is_empty();
        }
        parents.push(Some(bits));
    }
    let sort_inputs: Vec<MergeSortInput> = inputs
        .iter()
        .zip(keys)
        .zip(parents)
        .map(|((input, keys), parents)| MergeSortInput {
            keys,
            live: input.live.as_deref(),
            parents,
            max_doc: input.seg.max_doc as usize,
        })
        .collect();
    let reverse: Vec<bool> = sort.iter().map(SortField::reverse).collect();
    Ok(merge_doc_maps(&reverse, &sort_inputs))
}

/// Lucene90CompressingStoredFieldsWriter.merge with needsIndexSort: the
/// DocIDMerger visits the documents in merged order; a run of consecutive
/// documents of a BULK reader goes through copyChunks, a document of a DOC
/// reader through copyOneDoc.
fn sorted_stored_fields(
    inputs: &mut [MergeInput],
    doc_maps: &[Vec<i32>],
    stored_mode: &StoredFieldsMode,
) -> Result<(Vec<MergeView>, Vec<SortedStored>), BoxErr> {
    let mut views = Vec::with_capacity(inputs.len());
    let mut bulk = Vec::with_capacity(inputs.len());
    for input in inputs.iter() {
        let (view, copyable) = input.stored_view(stored_mode)?;
        bulk.push(copyable);
        views.push(view);
    }
    let chunk_docs: Vec<Vec<u32>> = views.iter().map(|v| v.chunks.iter().map(|c| c.docs).collect()).collect();
    let max_docs: Vec<usize> = views.iter().map(|v| v.docs.len()).collect();
    let steps = sorted_copy_plan(doc_maps, &bulk, &chunk_docs, &max_docs)?;
    Ok((views, steps))
}

/// The steps of a compressing writer's merge with needsIndexSort (stored
/// fields and term vectors alike): the documents in merged order, a run of
/// consecutive documents of a reader it may copy chunks from (`bulk`, with
/// those chunks' document counts) through copyChunks, the others one by
/// one.
fn sorted_copy_plan(
    doc_maps: &[Vec<i32>],
    bulk: &[bool],
    chunk_docs: &[Vec<u32>],
    max_docs: &[usize],
) -> Result<Vec<SortedStored>, BoxErr> {
    // the merged order: (reader, doc) by new doc id
    let total = doc_maps.iter().flatten().filter(|d| **d >= 0).count();
    let mut order: Vec<(usize, usize)> = vec![(0, 0); total];
    for (r, map) in doc_maps.iter().enumerate() {
        for (doc, &new) in map.iter().enumerate() {
            if new >= 0 {
                order[new as usize] = (r, doc);
            }
        }
    }
    // each reader's chunk starts (docBase of each chunk)
    let bases: Vec<Vec<usize>> = chunk_docs
        .iter()
        .map(|chunks| {
            let mut b = Vec::with_capacity(chunks.len() + 1);
            let mut at = 0usize;
            for docs in chunks {
                b.push(at);
                at += *docs as usize;
            }
            b.push(at);
            b
        })
        .collect();
    let chunk_of = |r: usize, doc: usize| -> usize { bases[r].partition_point(|&b| b <= doc) - 1 };
    // Lucene90CompressingStoredFieldsReader's loaded block (BlockState)
    let mut loaded: Vec<Option<usize>> = vec![None; bulk.len()];
    let mut steps = Vec::new();
    let mut i = 0;
    while i < order.len() {
        let (r, from) = order[i];
        if !bulk[r] {
            steps.push(SortedStored::Doc { reader: r, doc: from });
            loaded[r] = Some(chunk_of(r, from));
            i += 1;
            continue;
        }
        // the run of consecutive documents of this reader
        let mut to = from + 1;
        i += 1;
        while i < order.len() && order[i] == (r, to) {
            to += 1;
            i += 1;
        }
        // copyChunks(from, to)
        let max_doc = max_docs[r];
        let mut doc = from;
        while doc < to && loaded[r] == Some(chunk_of(r, doc)) {
            steps.push(SortedStored::Doc { reader: r, doc });
            doc += 1;
        }
        if doc >= to {
            continue;
        }
        let from_chunk = chunk_of(r, doc);
        let to_chunk = if to == max_doc { chunk_docs[r].len() } else { chunk_of(r, to) };
        if from_chunk < to_chunk {
            if bases[r][from_chunk] != doc {
                return Err(format!("invalid state: base={}, docID={doc}", bases[r][from_chunk]).into());
            }
            for chunk in from_chunk..to_chunk {
                steps.push(SortedStored::Chunk { reader: r, chunk });
            }
            doc = bases[r][to_chunk];
        }
        // copy leftover docs that don't form a complete chunk
        while doc < to {
            steps.push(SortedStored::Doc { reader: r, doc });
            loaded[r] = Some(chunk_of(r, doc));
            doc += 1;
        }
    }
    Ok(steps)
}

/// Lucene90CompressingTermVectorsWriter.merge, when the merged field infos
/// have term vectors: per reader, its chunks as they are when it has no
/// deletions and the writer's format (canPerformBulkMerge), else its live
/// documents' vectors (none for a reader without term vectors); with
/// needsIndexSort in merged order as for the stored fields.
fn merge_term_vectors(inputs: &mut [MergeInput], doc_maps: &[Vec<i32>], sorted: bool) -> Result<TermVectorsMerge, BoxErr> {
    let mut views = Vec::with_capacity(inputs.len());
    let mut bulk = Vec::with_capacity(inputs.len());
    for input in inputs.iter() {
        let view = if input.seg.fields.iter().any(|f| f.store_term_vector) { input.seg.term_vectors_view()? } else { None };
        bulk.push(input.live.is_none() && view.as_ref().is_some_and(|v| v.bulk_copyable()));
        views.push(view);
    }
    let steps = if sorted {
        let chunk_docs: Vec<Vec<u32>> =
            views.iter().map(|v| v.as_ref().map_or_else(Vec::new, |v| v.chunks.iter().map(|c| c.docs).collect())).collect();
        let max_docs: Vec<usize> = inputs.iter().map(|i| i.seg.max_doc as usize).collect();
        sorted_copy_plan(doc_maps, &bulk, &chunk_docs, &max_docs)?
    } else {
        let mut steps = Vec::new();
        for (r, input) in inputs.iter().enumerate() {
            match &views[r] {
                Some(view) if bulk[r] => steps.extend((0..view.chunks.len()).map(|chunk| SortedStored::Chunk { reader: r, chunk })),
                _ => steps.extend(
                    (0..input.seg.max_doc as usize)
                        .filter(|d| input.is_live(*d as i32))
                        .map(|doc| SortedStored::Doc { reader: r, doc }),
                ),
            }
        }
        steps
    };
    Ok(TermVectorsMerge { views, steps })
}

/// One field's data over all readers, remapped (each reader's documents
/// keep their order, readers follow one another).
fn merge_field(
    inputs: &mut [MergeInput],
    doc_maps: &[Vec<i32>],
    fi: &FieldInfo,
    fd: &mut FieldData,
    postings_fields: &mut Vec<i32>,
    sorted: bool,
) -> Result<(), BoxErr> {
    let name = fi.name.as_str();
    let mut in_postings = false;
    let mut postings: BTreeMap<Vec<u8>, Vec<Posting>> = BTreeMap::new();
    // doc values numbers in visiting order (sorted by new doc at the end)
    let mut numbers: Vec<(i32, Vec<i64>)> = Vec::new();
    if fd.dv_kind != DocValuesKind::None {
        // the producers a DocValuesConsumer.merge is handed, one per reader
        let mut states = Vec::with_capacity(inputs.len());
        for input in inputs.iter() {
            states.push(match input.seg.field(name) {
                Some(info) => input.seg.dv_merge_state(info)?,
                None => None,
            });
        }
        if states.iter().any(Option::is_some) {
            fd.dv_merge_states = Some(states);
        }
    }
    for (i, input) in inputs.iter_mut().enumerate() {
        let map = &doc_maps[i];
        if input.seg.field(name).is_none() {
            continue;
        }
        let norms = input.seg.norms(name)?;
        if fd.index_options != IndexOptions::None {
            if let Some(terms) = input.seg.all_postings_full(name)? {
                in_postings = true;
                let mut norm_of = vec![1i64; map.len()];
                for (d, v) in norms.iter().flatten() {
                    norm_of[*d as usize] = *v;
                }
                let filter = input.postings_filter.as_ref().filter(|(f, _)| f == name).map(|(_, live)| live);
                for (term, plist) in terms {
                    let kept: Vec<Posting> = plist
                        .into_iter()
                        .filter(|p| map[p.doc as usize] >= 0 && filter.is_none_or(|l| l[p.doc as usize]))
                        .map(|p| Posting { doc: map[p.doc as usize], norm: norm_of[p.doc as usize], ..p })
                        .collect();
                    if !kept.is_empty() {
                        postings.entry(term).or_default().extend(kept);
                    }
                }
            }
        }
        if fd.has_norms() {
            for (d, v) in norms.into_iter().flatten() {
                if map[d as usize] >= 0 {
                    fd.norms.push((map[d as usize], v));
                }
            }
        }
        match fd.dv_kind {
            DocValuesKind::None => {}
            DocValuesKind::Numeric | DocValuesKind::SortedNumeric => {
                let keep = input.numeric_dv_filter.as_ref().filter(|(f, _)| f.iter().any(|f| f == name)).map(|(_, keep)| keep);
                for (d, values) in input.seg.numeric_dv_by_doc(name)?.into_iter().flatten().enumerate() {
                    if map[d] >= 0 && !values.is_empty() && keep.is_none_or(|k| k[d]) {
                        numbers.push((map[d], values));
                    }
                }
            }
            DocValuesKind::Binary => {
                for (d, value) in input.seg.binary_dv_by_doc(name)?.into_iter().flatten().enumerate() {
                    if let (true, Some(v)) = (map[d] >= 0, value) {
                        fd.dv_binary.push((map[d], v));
                    }
                }
            }
            DocValuesKind::Sorted | DocValuesKind::SortedSet => {
                if let Some((ords, dict)) = input.seg.ordinal_dv_by_doc(name)? {
                    for (d, doc_ords) in ords.into_iter().enumerate() {
                        if map[d] >= 0 && !doc_ords.is_empty() {
                            fd.dv_terms.push((map[d], doc_ords.iter().map(|&o| dict[o as usize].clone()).collect()));
                        }
                    }
                }
            }
        }
        if fd.point_bytes > 0 {
            for (value, d) in input.seg.points(name)?.into_iter().flatten() {
                if map[d as usize] >= 0 {
                    fd.points.push((value, map[d as usize]));
                }
            }
        }
        if fd.vector.is_some() {
            let info = input.seg.field(name).cloned().expect("checked above");
            if info.vector_dimension > 0 {
                let vectors = input.seg.knn_vectors(&info)?;
                let width = if vectors.docs.is_empty() { 0 } else { vectors.data.len() / vectors.docs.len() };
                if info.vector_encoding == crate::vectors::ENCODING_FLOAT32 {
                    // the quantized writer's mergeAndRecalculateCentroids
                    let centroid = input.seg.merge_centroid(&info)?;
                    fd.centroid_merge.get_or_insert_with(Default::default).add_input(
                        info.vector_dimension as usize,
                        &vectors.data,
                        input.live.is_some(),
                        centroid,
                    );
                }
                for (ord, d) in vectors.docs.iter().enumerate() {
                    if map[*d as usize] >= 0 {
                        fd.vectors.push((map[*d as usize], vectors.data[ord * width..(ord + 1) * width].to_vec()));
                    }
                }
                // Lucene99HnswVectorsWriter.buildAndWriteGraph: every reader
                // with vectors of the field is offered to the graph merger
                fd.graph_merge.get_or_insert_with(Vec::new).push(crate::hnsw_merge::GraphMergeReader {
                    graph: input.seg.knn_graph(&info)?,
                    new_docs: vectors.docs.iter().map(|&d| map[d as usize]).collect(),
                });
            }
        }
    }
    if in_postings {
        postings_fields.push(fi.number);
    }
    if sorted {
        // DocIDMerger (sorted): every format in the merged order
        for plist in postings.values_mut() {
            plist.sort_by_key(|p| p.doc);
        }
        fd.norms.sort_by_key(|n| n.0);
        numbers.sort_by_key(|n| n.0);
        fd.dv_binary.sort_by_key(|b| b.0);
        fd.dv_terms.sort_by_key(|t| t.0);
        // MergedVectorValues over a sorted DocIDMerger: the merged
        // ordinals follow the merged documents (the graph merger maps the
        // readers' ordinals through their doc maps, either way)
        fd.vectors.sort_by_key(|v| v.0);
    }
    for (doc, values) in numbers {
        fd.dv_numbers.push(doc, &values);
    }
    fd.postings = postings;
    Ok(())
}
