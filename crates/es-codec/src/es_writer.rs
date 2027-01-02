// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/Elasticsearch96Codec.java
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java (incl. useBloomFilter;
//     a completion field's postings go to Completion104; VECTORDB_COLUMNAR's random-access `_id`
//     format and resolveStringColumnOptions)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819Version3TSDBDocValuesFormat.java
//     (forRandomAccessColumn)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesFormatSelector.java
//   server/src/main/java/org/elasticsearch/index/codec/CodecService.java (default, best_compression)
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES87BloomFilterPostingsFormat.java
//   (per-field format attributes observed from real 9.6.0 segments)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (getKnnVectorsFormatForField: a new format instance per field)
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES94BloomFilterDocValuesFormat.java
//     (Writer: addBinaryField, close)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBSyntheticIdPostingsFormat.java (fieldsConsumer)
//   server/src/main/java/org/elasticsearch/index/mapper/SyntheticIdField.java (its field type's attributes)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (columnarStringOptions)
//
// Writes one Elasticsearch96-codec segment from an in-memory inverted
// segment (core_codec_lucene::indexing_chain): `_id` postings go through the
// ES87BloomFilter wrapper over the default postings format (suffix "0"),
// every other indexed field through the default format itself: Lucene104
// (suffix "Lucene104_0"), or ES812Postings ("ES812Postings_0") when the
// index uses the legacy postings format; doc values are Lucene90
// ("Lucene90_0"), or the time series doc-values format (ES8193TSDB, or
// ES95TSDB for time_series indices; suffix "<format>_0") for the fields
// PerFieldFormatSupplier routes there when the index uses it, and the
// synthetic `_id` of a time_series index (CodecOptions.synthetic_id) has
// no postings (TSDBSyntheticId writes none) and its doc values in
// ES94BloomFilterDocValuesFormat ("ES94BloomFilterDocValuesFormat_0",
// a bloom filter of the ids: .sfbfm and .sfbf) (an ES95
// numeric field's pipeline follows from what its mapping says of it:
// `field_context`); norms Lucene90, points Lucene90 (1D BKD), vectors the
// formats of their dense_vector mappings (flat_vectors), stored fields
// Lucene90 BEST_SPEED in ES's LUCENE stored-fields mode, or Zstd814
// BEST_COMPRESSION for the best_compression codec, term vectors the
// codec's default (Lucene90TermVectorsFormat). Returns the segment
// files (compound .cfs/.cfe or loose) and the .si; the commit point
// (segments_N) is written separately.
//
// A merged segment (core_codec_lucene::merge) goes through the same
// writers, with what a merge does differently: the stored fields follow
// the per-reader merge strategy (chunks copied, or documents re-buffered),
// the postings format receives every field a reader had postings for, every
// norms field gets an entry, and the files are created in SegmentMerger's
// order (stored fields, norms, postings, doc values, points, vectors, term
// vectors, field infos); the .si carries the merge's diagnostics.
//
// JVM artifact not carried over: the per-field format supplier's lazy
// format instances and caching; the routing is a pure function of the field.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::dv_writer;
use core_codec_lucene::indexing_chain::{DocValuesKind, FieldData, IndexOptions, InvertedSegment};
use core_codec_lucene::merge::MergedSegment;
use core_codec_lucene::points_writer::{build_points_files, PointsFieldIn};
use core_codec_lucene::scalar_quantized;
use core_codec_lucene::postings_writer::IndexOpts;
use core_codec_lucene::vectors::{per_field_suffixes, FlatVectorField};
use core_codec_lucene::segment_writer::{
    build_fnm, build_postings_group, build_stored_files, build_stored_files_from, seal_flushed_segment,
    sort_by_field_name, FieldPostingsIn, FieldSpec,
};
use core_codec_lucene::stored_fields::{StoredFieldsMode, LUCENE_BEST_SPEED};
use core_codec_lucene::term_vectors::{build_term_vector_files, TvItem};

use crate::bloom_filter;
use crate::flat_vectors;
use crate::hnsw_vectors;
use crate::quantized_vectors;
use crate::tsdb_dv_writer;
use crate::tsdb_pipeline::FieldContext;
use crate::zstd_stored_fields;

/// Lucene field that holds the document id (bloom-filtered postings).
pub const ID_FIELD: &str = "_id";

const ID_POSTINGS_SUFFIX: &str = "0";
const DV_SUFFIX: &str = "Lucene90_0";

/// What an index's settings choose inside the Elasticsearch96 codec: the
/// stored-fields mode of its index.codec (CodecService) and the doc-values
/// format of PerFieldFormatSupplier.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodecOptions {
    /// the time series doc-values format's options when the index uses it
    /// (TSDBDocValuesFormatSelector), None: Lucene90 only
    pub tsdb_doc_values: Option<tsdb_dv_writer::TsdbFormat>,
    /// ElasticsearchStoredFieldsFormat.Mode ZSTD_BEST_COMPRESSION (the
    /// best_compression codec), else LUCENE (default)
    pub zstd_stored_fields: bool,
    /// IndexSettings.useTimeSeriesSyntheticId: the `_id` field is a
    /// SyntheticIdField, its doc values go to ES94BloomFilterDocValuesFormat
    /// sized by these parameters (index.mapping.synthetic_id.bloom_filter.*)
    pub synthetic_id: Option<crate::es94_bloom_dv::BloomParams>,
    /// PerFieldFormatSupplier.getDefaultPostingsFormat: ES812Postings
    /// (index.use_legacy_postings_format), else Lucene104
    pub es812_postings: bool,
    /// PerFieldFormatSupplier.useBloomFilter false: `_id` goes to the
    /// default postings format with the other fields, without the
    /// ES87BloomFilter (a mapping with _data_stream_timestamp enabled
    /// outside time_series: the mapping at the time of the write decides)
    pub plain_id_postings: bool,
    /// IndexMode.VECTORDB_COLUMNAR (PerFieldFormatSupplier): `_id` goes to
    /// a second ES8193TSDB instance made for reads at random
    /// (ES819Version3TSDBDocValuesFormat.forRandomAccessColumn), and string
    /// columns are written in the mode's smaller chunks
    /// (resolveStringColumnOptions)
    pub vectordb_columnar: bool,
}

impl CodecOptions {
    /// The default postings format's name (its fields' attribute).
    fn postings_format(&self) -> &'static str {
        if self.es812_postings {
            crate::es812_postings::CODEC_NAME
        } else {
            "Lucene104"
        }
    }

    /// The stored-fields mode segments are written with.
    pub fn stored_fields_mode(&self) -> StoredFieldsMode {
        if self.zstd_stored_fields {
            zstd_stored_fields::BEST_COMPRESSION
        } else {
            LUCENE_BEST_SPEED
        }
    }

    /// The segment attributes the stored-fields formats put
    /// (ElasticsearchStoredFieldsFormat's mode, then the delegate's).
    fn stored_fields_attributes(&self) -> Vec<(String, String)> {
        if self.zstd_stored_fields {
            vec![
                (zstd_stored_fields::ES_MODE_KEY.into(), "ZSTD_BEST_COMPRESSION".into()),
                (zstd_stored_fields::MODE_KEY.into(), "BEST_COMPRESSION".into()),
            ]
        } else {
            vec![
                ("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into()),
                (zstd_stored_fields::ES_MODE_KEY.into(), "LUCENE".into()),
            ]
        }
    }
}

/// PerFieldFormatSupplier.useTSDBDocValuesFormat's test of the field (the
/// index's conditions aside): the meta fields stay on Lucene90 except those
/// of INCLUDE_META_FIELDS, and the `_unmapped` sink and its subfields count
/// as user data. Its EXCLUDE_MAPPER_TYPES (geo_shape) name a type this node
/// does not map.
pub fn uses_tsdb_doc_values(field: &str) -> bool {
    const INCLUDE_META_FIELDS: [&str; 5] = ["_tsid", "_ts_routing_hash", "_seq_no", "_ignored_source", "_id"];
    !field.starts_with('_') || INCLUDE_META_FIELDS.contains(&field) || field.starts_with("_unmapped")
}

/// AbstractTSDBDocValuesProducer.primarySortFieldNumber: the field of the
/// index sort's first key when that key sorts ascending, else -1.
fn primary_sort_field_number(seg_data: &InvertedSegment) -> i32 {
    match seg_data.index_sort.first() {
        Some(sort) if !sort.reverse() => {
            seg_data.fields.iter().find(|f| f.name == sort.field()).map_or(-1, |f| f.number)
        }
        _ => -1,
    }
}

fn opts(o: IndexOptions) -> IndexOpts {
    match o {
        IndexOptions::Docs => IndexOpts::Docs,
        IndexOptions::DocsAndFreqs => IndexOpts::Freqs,
        IndexOptions::DocsAndFreqsAndPositions => IndexOpts::Positions,
        IndexOptions::DocsAndFreqsAndPositionsAndOffsets => IndexOpts::Offsets,
        IndexOptions::None => unreachable!("not indexed"),
    }
}

/// Whether the field reaches the postings format in this segment: indexed
/// and with at least one term.
fn has_terms(f: &FieldData) -> bool {
    f.index_options != IndexOptions::None && !f.postings.is_empty()
}

fn postings_input(f: &FieldData) -> FieldPostingsIn {
    FieldPostingsIn { opts: opts(f.index_options), payloads: f.store_payloads, terms: f.postings.clone() }
}

/// The files of one postings group of `format` (Lucene104 or
/// ES812Postings).
#[allow(clippy::too_many_arguments)]
fn push_group(
    files: &mut Vec<(String, Vec<u8>)>,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    format: &str,
    suffix: &str,
    fields: &[(i32, FieldPostingsIn)],
    has_prox: bool,
    has_offsets: bool,
    max_doc: i32,
) {
    if format == crate::es812_postings::CODEC_NAME {
        let g = crate::es812_postings::write_group(seg_id, suffix, max_doc, fields, has_prox, has_offsets);
        files.push((format!("{seg}_{suffix}.doc"), g.doc));
        if let Some(pos) = g.pos {
            files.push((format!("{seg}_{suffix}.pos"), pos));
        }
        if let Some(pay) = g.pay {
            files.push((format!("{seg}_{suffix}.pay"), pay));
        }
        files.push((format!("{seg}_{suffix}.tim"), g.tim));
        files.push((format!("{seg}_{suffix}.tip"), g.tip));
        files.push((format!("{seg}_{suffix}.tmd"), g.tmd));
        return;
    }
    let g = build_postings_group(seg_id, suffix, fields, has_prox, has_offsets);
    files.push((format!("{seg}_{suffix}.doc"), g.doc));
    if let Some(pos) = g.pos {
        files.push((format!("{seg}_{suffix}.pos"), pos));
    }
    if let Some(pay) = g.pay {
        files.push((format!("{seg}_{suffix}.pay"), pay));
    }
    files.push((format!("{seg}_{suffix}.psm"), g.psm));
    files.push((format!("{seg}_{suffix}.tim"), g.tim));
    files.push((format!("{seg}_{suffix}.tip"), g.tip));
    files.push((format!("{seg}_{suffix}.tmd"), g.tmd));
}

/// The doc-values format instances PerFieldFormatSupplier routes fields
/// to; two of them may share a format name, each then with a suffix of
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DvInstance {
    BloomId,
    Columnar,
    Tsdb,
    RandomAccessId,
    Lucene90,
}

/// PerFieldFormatSupplier.VECTORDB_MAX_VALUES_PER_CHUNK
const VECTORDB_MAX_VALUES_PER_CHUNK: usize = 128;

/// PerFieldFormatSupplier.resolveStringColumnOptions in the
/// vectordb_columnar mode: the plain and escape chunks bounded by the
/// mode's (VECTORDB_PLAIN_CHUNKS, VECTORDB_ESCAPE_CHUNKS, each bound only
/// ever shrinking) and the compressed ordinal blocks by
/// VECTORDB_COMPRESSED_ORDINAL_BLOCK_SIZE: top-k reads decompress fewer
/// values.
fn vectordb_string_options(
    options: crate::columnar_string::StringColumnOptions,
) -> crate::columnar_string::StringColumnOptions {
    use crate::columnar_substrate::ChunkBounds;
    let smaller = |field: ChunkBounds, mode: ChunkBounds| {
        ChunkBounds::new(field.target_bytes.min(mode.target_bytes), field.max_values.min(mode.max_values))
    };
    let mut sizes = options.sizes;
    sizes.plain_chunks = smaller(sizes.plain_chunks, ChunkBounds::new(128 * 1024, VECTORDB_MAX_VALUES_PER_CHUNK));
    sizes.escape_chunks = smaller(sizes.escape_chunks, ChunkBounds::new(32 * 1024, VECTORDB_MAX_VALUES_PER_CHUNK));
    sizes.compressed_ordinal_block_size = sizes.compressed_ordinal_block_size.min(512);
    crate::columnar_string::StringColumnOptions { sizes, ..options }
}

/// All files of one Elasticsearch96 segment named `seg` (e.g. "_0").
/// `compound` mirrors index.use_compound_file (default true: flushed
/// segments are packed into .cfs/.cfe). `options`: the formats the index's
/// settings choose.
pub fn write_es96_segment(
    seg_data: &InvertedSegment,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    compound: bool,
    options: CodecOptions,
    field_context: &dyn Fn(&str) -> FieldContext,
) -> Vec<(String, Vec<u8>)> {
    write_segment(seg_data, None, seg, seg_id, &|_| compound, options, field_context, flush_diagnostics())
}

/// All files of a merged segment. `details`: the diagnostics of the merge
/// (IndexWriter.mergeInit's and what the merge policy adds); `compound`:
/// the merge policy's useCompoundFile, asked with the size of the merged
/// files before packing (IndexWriter.mergeMiddle).
pub fn write_es96_merged_segment(
    merged: &MergedSegment,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    details: &[(String, String)],
    compound: &dyn Fn(i64) -> bool,
    options: CodecOptions,
    field_context: &dyn Fn(&str) -> FieldContext,
) -> Vec<(String, Vec<u8>)> {
    write_segment(&merged.segment, Some(merged), seg, seg_id, compound, options, field_context, merge_diagnostics(details))
}

/// The centroid of a quantized field's sorted flush (see
/// bbq_vectors::insertion_order_centroid); None for any other write and
/// for a field without vectors.
fn sorted_flush_centroid(field: &FlatVectorField, unsorted_ords: Option<&[i32]>) -> Option<Vec<f32>> {
    unsorted_ords
        .filter(|ords| !ords.is_empty())
        .map(|new_to_old| crate::bbq_vectors::insertion_order_centroid(field, new_to_old))
}

/// The merged segments this codec does not write yet: a vector field of an
/// HNSW format or raw format this codec does not know that would need a
/// graph (every format it writes gets its graph), and a synthetic _id whose
/// bloom filters cannot be folded.
pub fn check_merged_segment(merged: &MergedSegment, options: CodecOptions) -> Result<(), String> {
    // a synthetic _id: its bloom filters merge by folding
    // (ES94BloomFilterDocValuesFormat.Writer.merge, mergeOptimized) when
    // every input has one; otherwise the filter is rebuilt from the merged
    // _id terms, which are not ported (a columnar _id's binary doc values
    // merge as any others)
    let synthetic_id = options.synthetic_id.is_some();
    if let Some(id) = merged.segment.fields.iter().find(|f| synthetic_id && f.name == ID_FIELD && f.dv_kind == DocValuesKind::Binary) {
        let every_input = id.dv_merge_states.as_ref().is_some_and(|s| s.iter().all(Option::is_some));
        if !every_input {
            return Err(
                "merging segments that hold a synthetic _id, some of them without its bloom filter, is not supported yet".into()
            );
        }
    }
    for f in &merged.segment.fields {
        let Some(schema) = &f.vector else { continue };
        let option = |key: &str| schema.format_options.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        if let Some(t) = option("graph_threshold") {
            let t: i32 = t.parse().map_err(|_| format!("graph threshold [{t}] of field [{}]", f.name))?;
            let count = f.vectors.len() as i32;
            let raw = option("raw_format").unwrap_or(flat_vectors::RAW_FLOAT_BYTE_FORMAT);
            // the graphs merges build: the generic format's float, byte,
            // bit and bfloat16 vectors, and the quantized formats' (scored
            // on their quantized vectors, whatever the raw format)
            let known = (schema.format == hnsw_vectors::HNSW_FORMAT_NAME
                && [flat_vectors::RAW_FLOAT_BYTE_FORMAT, flat_vectors::RAW_BIT_FORMAT, crate::bfloat16_vectors::RAW_BFLOAT16_FORMAT]
                    .contains(&raw))
                || schema.format == quantized_vectors::HNSW_SQ_FORMAT_NAME
                || schema.format == crate::bbq_vectors::HNSW_BQ_FORMAT_NAME;
            if count > 0 && core_codec_lucene::hnsw::should_create_graph(t, count) && !known {
                return Err(format!(
                    "a merged segment of {count} vectors of dense_vector field [{}] needs an HNSW graph of the format \
                     [{}] over raw vectors [{raw}], which is not supported yet",
                    f.name, schema.format
                ));
            }
        }
    }
    Ok(())
}

fn write_segment(
    seg_data: &InvertedSegment,
    merge: Option<&MergedSegment>,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    compound: &dyn Fn(i64) -> bool,
    options: CodecOptions,
    field_context: &dyn Fn(&str) -> FieldContext,
    diagnostics: Vec<(String, String)>,
) -> Vec<(String, Vec<u8>)> {
    let tsdb_doc_values = options.tsdb_doc_values;
    let vectordb_columnar = options.vectordb_columnar;
    let stored_mode = options.stored_fields_mode();
    let max_doc = seg_data.max_doc;
    // the fields the postings format receives: at a flush those with terms,
    // at a merge those any reader had postings for
    let in_postings = |f: &FieldData| match merge {
        Some(m) => f.index_options != IndexOptions::None && m.postings_fields.contains(&f.number),
        None => has_terms(f),
    };
    let fields = &seg_data.fields;
    // field numbers are global to the writer: a segment may have gaps
    let by_number: std::collections::HashMap<i32, &FieldData> = fields.iter().map(|f| (f.number, f)).collect();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let has_prox = fields.iter().any(|f| f.index_options >= IndexOptions::DocsAndFreqsAndPositions);
    // fieldInfos.hasOffsets() || hasPayloads(): the .pay file
    let has_offsets = fields.iter().any(|f| f.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets || f.store_payloads);

    // ---- postings: _id through the bloom filter, the rest the default
    // format (Lucene104 or ES812Postings).
    // Only fields with terms reach PerFieldPostingsFormat (FreqProxTermsWriter
    // drops the others): a field whose values produced no tokens gets no
    // group, no format attributes, and no files when it is alone (as 9.6.0
    // writes it: tools/diff_disk.py scenario `empty`)
    let mut id_group: Vec<(i32, FieldPostingsIn)> = Vec::new();
    let mut group: Vec<(i32, FieldPostingsIn)> = Vec::new();
    // Completion104: Lucene104 postings under the format's suffix, then
    // the suggesters (CompletionFieldsConsumer)
    let mut completion_group: Vec<(i32, FieldPostingsIn)> = Vec::new();
    let completion_field = |f: &FieldData| field_context(&f.name).completion;
    // PerFieldFormatSupplier.useTSDBSyntheticId: TSDBSyntheticId's
    // consumer writes nothing
    let synthetic_id = |f: &FieldData| options.synthetic_id.is_some() && f.name == ID_FIELD;
    for f in fields.iter().filter(|f| in_postings(f) && !synthetic_id(f)) {
        if f.name == ID_FIELD && !options.plain_id_postings {
            id_group.push((f.number, postings_input(f)));
        } else if completion_field(f) {
            completion_group.push((f.number, postings_input(f)));
        } else {
            group.push((f.number, postings_input(f)));
        }
    }
    sort_by_field_name(&mut group, |n| by_number[&n].name.clone());
    let postings_format = options.postings_format();
    if let Some((id_number, id_in)) = id_group.first() {
        let id_number = *id_number;
        push_group(&mut files, seg, seg_id, postings_format, ID_POSTINGS_SUFFIX, &id_group, has_prox, has_offsets, max_doc);
        let id_terms: Vec<Vec<u8>> = id_in.terms.keys().cloned().collect();
        let (bfm, bfi) = bloom_filter::build_bloom_files(
            seg_id,
            "ES87BloomFilter_0",
            &[(postings_format, ID_POSTINGS_SUFFIX, vec![id_number])],
            &[(id_number, &id_terms)],
            max_doc,
        );
        files.push((format!("{seg}_ES87BloomFilter_0.bfm"), bfm));
        files.push((format!("{seg}_ES87BloomFilter_0.bfi"), bfi));
    }
    if !group.is_empty() {
        let suffix = format!("{postings_format}_0");
        push_group(&mut files, seg, seg_id, postings_format, &suffix, &group, has_prox, has_offsets, max_doc);
    }
    if !completion_group.is_empty() {
        use core_codec_lucene::completion;
        sort_by_field_name(&mut completion_group, |n| by_number[&n].name.clone());
        let suffix = format!("{}_0", completion::FORMAT_NAME);
        let delegate = completion::DELEGATE_FORMAT_NAME;
        push_group(&mut files, seg, seg_id, delegate, &suffix, &completion_group, has_prox, has_offsets, max_doc);
        let inputs: Vec<completion::CompletionFieldIn> = completion_group
            .iter()
            .map(|(number, input)| completion::CompletionFieldIn { number: *number, name: &by_number[number].name, terms: &input.terms })
            .collect();
        // the suggester's suffix table outgrowing what Lucene would keep
        // is refused when it is built (see completion::write_files)
        let (cmp, lkp) = completion::write_files(seg_id, &suffix, &inputs).expect("a completion suggester");
        files.push((format!("{seg}_{suffix}.cmp"), cmp));
        files.push((format!("{seg}_{suffix}.lkp"), lkp));
    }

    // ---- stored fields
    let (fdt, fdx, fdm) = match merge {
        Some(m) => build_stored_files_from(seg_id, &m.stored_items(), &stored_mode),
        None => {
            let blobs: Vec<Vec<u8>> = seg_data.stored.iter().map(|(b, _)| b.clone()).collect();
            let counts: Vec<u32> = seg_data.stored.iter().map(|(_, n)| *n).collect();
            build_stored_files(seg_id, &blobs, &counts, &stored_mode)
        }
    };
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- term vectors (Lucene90TermVectorsFormat, the codec's default):
    // at a flush once a field storing them was indexed, at a merge when the
    // merged field infos have them
    let term_vectors = match merge {
        Some(m) => m.term_vectors.as_ref().map(|t| build_term_vector_files(seg_id, &t.items())),
        None => seg_data
            .term_vectors
            .as_ref()
            .map(|docs| build_term_vector_files(seg_id, &docs.iter().map(TvItem::Doc).collect::<Vec<_>>())),
    };
    let tv_after = term_vectors.as_ref().map(|_| seg_data.term_vectors_after);
    if let Some((tvd, tvx, tvm)) = term_vectors {
        files.push((format!("{seg}.tvd"), tvd));
        files.push((format!("{seg}.tvx"), tvx));
        files.push((format!("{seg}.tvm"), tvm));
    }

    // ---- doc values: PerFieldDocValuesFormat gives each format one consumer
    // (suffix 0 per format name), whose files are created when the flush, or
    // the merge in field-number order, first meets one of its fields
    // PerFieldFormatSupplier.getDocValuesFormatForField: a field with
    // columnar string options to ColumNAR, before the TSDB formats
    let columnar_field = |f: &FieldData| {
        !synthetic_id(f) && f.dv_kind == DocValuesKind::Binary && field_context(&f.name).columnar_string.is_some()
    };
    let tsdb_field =
        |f: &FieldData| !synthetic_id(f) && !columnar_field(f) && tsdb_doc_values.is_some() && uses_tsdb_doc_values(&f.name);
    let lucene90_field = |f: &FieldData| !synthetic_id(f) && !columnar_field(f) && !tsdb_field(f);
    // the vectordb_columnar `_id` column: an ES8193TSDB instance of its own
    let random_access_id = |f: &FieldData| options.vectordb_columnar && f.name == ID_FIELD && tsdb_field(f);
    let tsdb_main_field = |f: &FieldData| tsdb_field(f) && !random_access_id(f);
    // the format instance a field goes to and that format's name
    let dv_instance = |f: &FieldData| -> (DvInstance, &'static str) {
        match tsdb_doc_values {
            _ if synthetic_id(f) => (DvInstance::BloomId, crate::es94_bloom_dv::FORMAT_NAME),
            _ if columnar_field(f) => (DvInstance::Columnar, crate::columnar_format::FORMAT_NAME),
            _ if random_access_id(f) => (DvInstance::RandomAccessId, tsdb_dv_writer::FORMAT_NAME),
            Some(t) if tsdb_field(f) => (DvInstance::Tsdb, t.variant.format_name()),
            _ => (DvInstance::Lucene90, "Lucene90"),
        }
    };
    let dv_fields: Vec<&FieldData> =
        seg_data.flush_order.iter().map(|n| by_number[n]).filter(|f| f.dv_kind != DocValuesKind::None).collect();
    // PerFieldDocValuesFormat: a format instance's consumer is created when
    // the flush (or merge) first meets one of its fields, and takes the
    // next suffix of its format's name
    let mut dv_instances: Vec<(DvInstance, String)> = Vec::new();
    for f in &dv_fields {
        let (instance, name) = dv_instance(f);
        if !dv_instances.iter().any(|(i, _)| *i == instance) {
            let suffix = dv_instances.iter().filter(|(_, p)| p.rsplit_once('_').is_some_and(|(n, _)| n == name)).count();
            dv_instances.push((instance, format!("{name}_{suffix}")));
        }
    }
    let dv_prefix = |instance: DvInstance| -> String {
        dv_instances.iter().find(|(i, _)| *i == instance).map_or_else(|| "unused".to_string(), |(_, p)| p.clone())
    };
    // the formats' file prefixes in creation order
    let dv_formats: Vec<String> = dv_instances.iter().map(|(_, p)| p.clone()).collect();
    if dv_fields.iter().any(|f| lucene90_field(f)) {
        let mut dv = dv_writer::DvOutputs::new(seg_id, DV_SUFFIX);
        for f in dv_fields.iter().filter(|f| lucene90_field(f)) {
            dv.add_field(f, max_doc);
        }
        let (dvm, dvd, dvs) = dv.finish();
        files.push((format!("{seg}_{DV_SUFFIX}.dvm"), dvm));
        files.push((format!("{seg}_{DV_SUFFIX}.dvd"), dvd));
        files.push((format!("{seg}_{DV_SUFFIX}.dvs"), dvs));
    }
    let tsdb_instances = [
        (DvInstance::Tsdb, tsdb_doc_values, &tsdb_main_field as &dyn Fn(&FieldData) -> bool),
        (DvInstance::RandomAccessId, Some(tsdb_dv_writer::TsdbFormat::random_access_column()), &random_access_id),
    ];
    for (instance, format, routed) in tsdb_instances {
        let Some(format) = format.filter(|_| dv_fields.iter().any(|f| routed(f))) else {
            continue;
        };
        let primary_sort = primary_sort_field_number(seg_data);
        let suffix = dv_prefix(instance);
        let mut dv = tsdb_dv_writer::TsdbDvOutputs::new(seg_id, &suffix, max_doc, format, primary_sort);
        for f in dv_fields.iter().filter(|f| routed(f)) {
            dv.add_field(f, field_context(&f.name));
        }
        let (dvm, dvd, dvs) = dv.finish();
        files.push((format!("{seg}_{suffix}.dvm"), dvm));
        files.push((format!("{seg}_{suffix}.dvd"), dvd));
        files.push((format!("{seg}_{suffix}.dvs"), dvs));
    }
    let columnar_fields: Vec<&&FieldData> = dv_fields.iter().filter(|f| columnar_field(f)).collect();
    if !columnar_fields.is_empty() {
        let suffix = format!("{}_0", crate::columnar_format::FORMAT_NAME);
        // ColumNARDocValuesConsumer.addBinaryField: a payload's slots, or
        // the one raw value of a single-valued column
        let docs: Vec<Vec<crate::columnar_string::StringDoc>> = columnar_fields
            .iter()
            .map(|f| {
                let single_valued = field_context(&f.name).columnar_string == Some(true);
                f.dv_binary
                    .iter()
                    .map(|(doc, value)| crate::columnar_string::StringDoc {
                        doc: *doc,
                        slots: if single_valued {
                            vec![Some(value.clone())]
                        } else {
                            crate::columnar_string::decode_payload(value)
                                .unwrap_or_else(|e| panic!("the payload of field {} in doc {doc}: {e}", f.name))
                        },
                    })
                    .collect()
            })
            .collect();
        let string_fields: Vec<crate::columnar_format::StringField> = columnar_fields
            .iter()
            .zip(&docs)
            .map(|(f, docs)| {
                use crate::columnar_string::{DictionaryPolicy, StringColumnOptions, SummaryPolicy};
                let context = field_context(&f.name);
                let options = match (context.columnar_text, context.columnar_binary) {
                    (true, _) => StringColumnOptions::DEFAULT.with_policies(DictionaryPolicy::NONE, SummaryPolicy::NONE),
                    (false, true) => StringColumnOptions::PAYLOADS.with_single_valued(context.columnar_string == Some(true)),
                    (false, false) => StringColumnOptions::DEFAULT.with_single_valued(context.columnar_string == Some(true)),
                };
                let options = if vectordb_columnar { vectordb_string_options(options) } else { options };
                crate::columnar_format::StringField { number: f.number, options, docs }
            })
            .collect();
        for (ext, bytes) in crate::columnar_format::write_files(seg_id, &suffix, max_doc as u32, &string_fields) {
            files.push((format!("{seg}_{suffix}.{ext}"), bytes));
        }
    }
    if let (Some(params), Some(id)) = (options.synthetic_id, dv_fields.iter().find(|f| synthetic_id(f))) {
        let bits = match merge {
            // Writer.merge: the inputs' filters folded (check_merged_segment
            // made sure every input has one)
            Some(_) => crate::es94_bloom_dv::merged_bits(&params, id.dv_merge_states.as_deref())
                .expect("checked by check_merged_segment")
                .expect("the size is bounded by max_size_in_bytes"),
            // Writer.addBinaryField: a filter sized by the segment's maxDoc,
            // every id added
            None => {
                let mut bits = crate::es94_bloom_dv::BloomBits::new(
                    params.size_for_new_segment(max_doc as i64).expect("the size is bounded by max_size_in_bytes"),
                );
                for (_, value) in &id.dv_binary {
                    bits.add(value, params.num_hash_functions);
                }
                bits
            }
        };
        let suffix = format!("{}_0", crate::es94_bloom_dv::FORMAT_NAME);
        let (meta, data) = crate::es94_bloom_dv::write_files(seg_id, &suffix, Some(&bits), params.num_hash_functions);
        files.push((format!("{seg}_{suffix}.{}", crate::es94_bloom_dv::META_EXTENSION), meta));
        files.push((format!("{seg}_{suffix}.{}", crate::es94_bloom_dv::DATA_EXTENSION), data));
    }

    // ---- norms
    let norm_fields: Vec<(i32, Option<Vec<i32>>, Vec<i64>)> = fields
        .iter()
        // NormsConsumer.merge writes every norms field of the merged
        // field infos, a flush those that saw a value
        .filter(|f| f.has_norms() && (merge.is_some() || !f.norms.is_empty()))
        .map(|f| {
            let docs: Vec<i32> = f.norms.iter().map(|(d, _)| *d).collect();
            let values: Vec<i64> = f.norms.iter().map(|(_, v)| *v).collect();
            let docs = if docs.len() == max_doc as usize { None } else { Some(docs) };
            (f.number, docs, values)
        })
        .collect();
    if !norm_fields.is_empty() {
        let (nvm, nvd) = core_codec_lucene::norms::build_norms_files(seg_id, &norm_fields, max_doc);
        files.push((format!("{seg}.nvm"), nvm));
        files.push((format!("{seg}.nvd"), nvd));
    }

    // ---- points: 1D sorted by (value, doc), N-dim in insertion order
    let point_fields: Vec<PointsFieldIn> = seg_data
        .flush_order
        .iter()
        .map(|n| by_number[n])
        // a merge writes no entry for a field left without points
        .filter(|f| f.point_bytes > 0 && !f.points.is_empty())
        .map(|f| {
            let mut points = f.points.clone();
            if f.point_dims == 1 {
                points.sort();
            }
            PointsFieldIn { field_number: f.number, num_dims: f.point_dims, bytes_per_dim: f.point_bytes, points }
        })
        .collect();
    if !point_fields.is_empty() {
        let (kdm, kdi, kdd) = build_points_files(seg_id, "", &point_fields, max_doc);
        files.push((format!("{seg}.kdm"), kdm));
        files.push((format!("{seg}.kdi"), kdi));
        files.push((format!("{seg}.kdd"), kdd));
    }

    // ---- vectors: PerFieldKnnVectorsFormat gives each field its own format
    // instance (ES builds one per field), hence its own suffix and files,
    // created as the buffer first met the field (VectorValuesConsumer.addField)
    let vector_fields: Vec<&FieldData> = seg_data.vector_order.iter().map(|n| by_number[n]).filter(|f| f.vector.is_some()).collect();
    let names: Vec<&str> = vector_fields.iter().filter_map(|f| f.vector.as_ref()).map(|v| v.format.as_str()).collect();
    let vector_suffixes: std::collections::HashMap<i32, u32> =
        vector_fields.iter().map(|f| f.number).zip(per_field_suffixes(&names)).collect();
    let mut vector_files: Vec<String> = Vec::new();
    for f in &vector_fields {
        let Some(schema) = &f.vector else { continue };
        let suffix = format!("{}_{}", schema.format, vector_suffixes[&f.number]);
        let option = |key: &str| schema.format_options.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let field = FlatVectorField {
            number: f.number,
            encoding: schema.encoding,
            similarity: schema.similarity,
            dims: schema.dims,
            vectors: &f.vectors,
        };
        let raw = option("raw_format").unwrap_or(flat_vectors::RAW_FLOAT_BYTE_FORMAT);
        let on_disk_merge = option("on_disk_merge") == Some("true");
        // the HNSW formats' parameters; `merging`: a merge that builds its
        // graph from the merged segments' graphs (the quantized formats'
        // merges needing a graph were refused by check_merged_segment)
        let graph_params = |merging: bool| hnsw_vectors::HnswGraphParams {
            m: option("m").and_then(|v| v.parse().ok()).expect("an HNSW field carries its maxConn"),
            beam_width: option("beam_width").and_then(|v| v.parse().ok()).expect("an HNSW field carries its beam width"),
            threshold: option("graph_threshold")
                .and_then(|v| v.parse().ok())
                .expect("an HNSW field carries its graph threshold"),
            unsorted_ords: f.vector_unsorted_ords.as_deref(),
            merge_readers: merging.then(|| f.graph_merge.as_deref().unwrap_or(&[])),
        };
        let format_files = match schema.format.as_str() {
            flat_vectors::FLAT_FORMAT_NAME => {
                flat_vectors::build_flat_format_files(seg_id, &suffix, &field, raw, false, on_disk_merge, max_doc)
            }
            hnsw_vectors::HNSW_FORMAT_NAME => {
                hnsw_vectors::build_hnsw_format_files(seg_id, &suffix, &field, raw, on_disk_merge, &graph_params(merge.is_some()), max_doc)
            }
            quantized_vectors::SQ_FORMAT_NAME | quantized_vectors::HNSW_SQ_FORMAT_NAME => {
                let bits = option("bits").and_then(|v| v.parse().ok()).expect("a quantized field carries its bit count");
                let direct_io = option("direct_io") == Some("true");
                // a merge quantizes against mergeAndRecalculateCentroids'
                // centroid, a sorted flush against the mean of the vectors
                // in the order they were added
                let merged_centroid =
                    f.centroid_merge.as_ref().map(|st| scalar_quantized::merged_centroid(st, schema.dims as usize));
                let sorted_centroid = sorted_flush_centroid(&field, f.vector_unsorted_ords.as_deref());
                let centroid = merged_centroid.as_deref().or(sorted_centroid.as_deref());
                let built = if schema.format == quantized_vectors::SQ_FORMAT_NAME {
                    quantized_vectors::build_sq_format_files(
                        seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, max_doc, centroid,
                    )
                } else {
                    quantized_vectors::build_hnsw_sq_format_files(
                        seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, &graph_params(merge.is_some()), max_doc, centroid,
                    )
                };
                // the mapping admits only float vectors under the dot
                // product, euclidean and inner product functions here
                built.unwrap_or_else(|e| panic!("quantized vectors of field {}: {e}", f.name))
            }
            crate::bbq_vectors::BQ_FORMAT_NAME | crate::bbq_vectors::HNSW_BQ_FORMAT_NAME => {
                let direct_io = option("direct_io") == Some("true");
                // a merge binarizes against mergeAndRecalculateCentroids'
                // centroid, a sorted flush as the scalar-quantized formats
                let merged_centroid =
                    f.centroid_merge.as_ref().map(|st| scalar_quantized::merged_centroid(st, schema.dims as usize));
                let sorted_centroid = sorted_flush_centroid(&field, f.vector_unsorted_ords.as_deref());
                let centroid = merged_centroid.as_deref().or(sorted_centroid.as_deref());
                let built = if schema.format == crate::bbq_vectors::BQ_FORMAT_NAME {
                    crate::bbq_vectors::build_bq_format_files(
                        seg_id, &suffix, &field, raw, direct_io, on_disk_merge, max_doc, centroid,
                    )
                } else {
                    crate::bbq_vectors::build_hnsw_bq_format_files(
                        seg_id, &suffix, &field, raw, direct_io, on_disk_merge, &graph_params(merge.is_some()), max_doc, centroid,
                    )
                };
                // the mapping admits only float vectors under the dot
                // product, euclidean and inner product functions here
                built.unwrap_or_else(|e| panic!("binarized vectors of field {}: {e}", f.name))
            }
            other => panic!("vector format {other} is not written by this codec"),
        };
        for (ext, bytes) in format_files {
            let name = format!("{seg}_{suffix}.{ext}");
            vector_files.push(name[seg.len()..].to_string());
            files.push((name, bytes));
        }
    }

    // ---- field infos
    // A merge starts a field's attribute map from a copy of the map read from
    // its first input (FieldInfos.Builder.add) and the per-field formats put
    // theirs again. Plain Lucene reads 2..10 attributes into a TreeMap, so two
    // keys sharing a HashMap bucket keep key order: the order build_fnm gives
    // these format/suffix pairs. Elasticsearch interns read maps with
    // Map.copyOf (CachingFieldInfosFormat), whose iteration order follows a
    // per-JVM salt: its merged segments carry such pairs in either order,
    // varying with each node start (tools/diff_disk.py compares them as maps).
    let specs: Vec<FieldSpec> = fields
        .iter()
        .map(|f| {
            let mut attrs: Vec<(String, String)> = Vec::new();
            if synthetic_id(f) {
                // put by the field's type as its FieldInfo is created
                attrs.extend(crate::synthetic_id::FIELD_TYPE_ATTRIBUTES.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            }
            if f.dv_kind != DocValuesKind::None {
                let (instance, format) = dv_instance(f);
                let prefix = dv_prefix(instance);
                let suffix = prefix.rsplit_once('_').map_or("0", |(_, s)| s);
                attrs.push(("PerFieldDocValuesFormat.format".into(), format.into()));
                attrs.push(("PerFieldDocValuesFormat.suffix".into(), suffix.into()));
            }
            if in_postings(f) && !synthetic_id(f) {
                let format = if f.name == ID_FIELD && !options.plain_id_postings {
                    "ES87BloomFilter"
                } else if completion_field(f) {
                    core_codec_lucene::completion::FORMAT_NAME
                } else {
                    options.postings_format()
                };
                attrs.push(("PerFieldPostingsFormat.format".into(), format.into()));
                attrs.push(("PerFieldPostingsFormat.suffix".into(), "0".into()));
            }
            if let (Some(schema), Some(n)) = (&f.vector, vector_suffixes.get(&f.number)) {
                attrs.push(("PerFieldKnnVectorsFormat.format".into(), schema.format.clone()));
                attrs.push(("PerFieldKnnVectorsFormat.suffix".into(), n.to_string()));
            }
            FieldSpec {
                name: f.name.clone(),
                number: f.number,
                index_options: f.index_options.to_byte(),
                bits: f.bits(),
                dv_type: f.dv_kind.to_byte(),
                dv_skip_index: f.dv_skip_index as u8,
                points: (f.point_bytes > 0).then_some((f.point_dims as u32, f.point_dims as u32, f.point_bytes as u32)),
                attrs,
                dv_gen: -1,
                vector: f.vector.as_ref().map(|v| (v.dims, v.encoding, v.similarity)),
            }
        })
        .collect();
    files.push((format!("{seg}.fnm"), build_fnm(&specs, seg_id)));

    // ---- seal: creation order, compound file, .si
    let rank_name = |name: &str| dv_creation_alias(&name[seg.len()..], &dv_formats);
    if merge.is_some() {
        files.sort_by_key(|(name, _)| merge_creation_rank(&rank_name(name), &vector_files));
    } else {
        let sorted = !seg_data.index_sort.is_empty();
        files.sort_by_key(|(name, _)| flush_creation_rank(&rank_name(name), &vector_files, tv_after, sorted));
    }
    // SegmentCommitInfo.sizeInBytes() of the segment's files so far
    let compound = compound(files.iter().map(|(_, b)| b.len() as i64).sum());
    seal_flushed_segment(
        seg,
        seg_id,
        max_doc,
        files,
        compound,
        seg_data.has_blocks,
        &seg_data.index_sort,
        options.stored_fields_attributes(),
        diagnostics,
    )
}

/// The creation ranks list the doc-values files by format slot: a
/// format's consumer, hence its files, is created when the flush (or the
/// merge) first meets one of its fields, so its files take the slot of its
/// place among `formats` (the formats' file prefixes in that order):
/// `_DV<slot>.<n>`, n being the file's place in its consumer's creation
/// order (data, meta, skipper for Lucene90 and the TSDB formats; meta,
/// data for the bloom filter; data, addressing, lengths, navigation, skip
/// index, meta for ColumNAR).
fn dv_creation_alias(file_suffix: &str, formats: &[String]) -> String {
    for (slot, format) in formats.iter().enumerate() {
        let Some(ext) = file_suffix.strip_prefix('_').and_then(|s| s.strip_prefix(format.as_str())) else {
            continue;
        };
        let n = match ext {
            ".dvd" | ".sfbfm" => 0,
            ".dvm" | ".sfbf" => 1,
            ".dvs" => 2,
            // ColumNARDocValuesConsumer opens its six files in this order
            ".cnd" => 0,
            ".cna" => 1,
            ".cnl" => 2,
            ".cnn" => 3,
            ".cns" => 4,
            ".cnm" => 5,
            other => panic!("unexpected doc-values file {format}{other}"),
        };
        return format!("_DV{slot}.{n}");
    }
    file_suffix.to_string()
}

/// The order SegmentMerger.merge creates segment files in: stored fields
/// (.fdx when they finish), norms, postings (as at a flush), doc values,
/// points, the vector formats' files (`vector_files`, field number
/// order), term vectors (.tvx when they finish), field infos.
fn merge_creation_rank(file_suffix: &str, vector_files: &[String]) -> usize {
    const ORDER: [&str; 67] = [
        ".fdm",
        ".fdt",
        ".fdx",
        ".nvd",
        ".nvm",
        "_Lucene104_0.psm",
        "_Lucene104_0.doc",
        "_Lucene104_0.pos",
        "_Lucene104_0.pay",
        "_Lucene104_0.tim",
        "_Lucene104_0.tip",
        "_Lucene104_0.tmd",
        "_ES812Postings_0.doc",
        "_ES812Postings_0.pos",
        "_ES812Postings_0.pay",
        "_ES812Postings_0.tim",
        "_ES812Postings_0.tip",
        "_ES812Postings_0.tmd",
        "_ES87BloomFilter_0.bfi",
        "_0.psm",
        "_0.doc",
        "_0.pos",
        "_0.pay",
        "_0.tim",
        "_0.tip",
        "_0.tmd",
        "_ES87BloomFilter_0.bfm",
        "_Completion104_0.psm",
        "_Completion104_0.doc",
        "_Completion104_0.pos",
        "_Completion104_0.pay",
        "_Completion104_0.tim",
        "_Completion104_0.tip",
        "_Completion104_0.tmd",
        "_Completion104_0.lkp",
        "_Completion104_0.cmp",
        "_DV0.0",
        "_DV0.1",
        "_DV0.2",
        "_DV0.3",
        "_DV0.4",
        "_DV0.5",
        "_DV1.0",
        "_DV1.1",
        "_DV1.2",
        "_DV1.3",
        "_DV1.4",
        "_DV1.5",
        "_DV2.0",
        "_DV2.1",
        "_DV2.2",
        "_DV2.3",
        "_DV2.4",
        "_DV2.5",
        "_DV3.0",
        "_DV3.1",
        "_DV3.2",
        "_DV3.3",
        "_DV3.4",
        "_DV3.5",
        ".kdd",
        ".kdm",
        ".kdi",
        ".tvm",
        ".tvd",
        ".tvx",
        ".fnm",
    ];
    let vectors_at = ORDER.iter().position(|s| *s == ".tvm").expect("listed");
    if let Some(i) = vector_files.iter().position(|v| v == file_suffix) {
        return vectors_at + i;
    }
    let rank = ORDER.iter().position(|s| *s == file_suffix).unwrap_or_else(|| panic!("unexpected segment file {file_suffix}"));
    if rank >= vectors_at {
        rank + vector_files.len()
    } else {
        rank
    }
}

/// IndexWriter.setDiagnostics for a merge (source "merge") plus
/// `details` (mergeInit's mergeMaxNumSegments and mergeFactor, then what
/// the merge policy adds, e.g. ES's es.shuffle_merge); the java.* keys
/// describe the JVM (DIVERGENCES D-0002).
fn merge_diagnostics(details: &[(String, String)]) -> Vec<(String, String)> {
    let mut d = flush_diagnostics();
    d[0].1 = "merge".into();
    d.extend(details.iter().cloned());
    d
}

/// The order a Lucene flush of this codec creates segment files in (it
/// decides the HashSet insertion order behind SegmentInfo.files(), hence
/// the order of names that share a bucket): stored-fields .fdm/.fdt when the
/// first document arrives; then IndexingChain.flush writes norms, doc values,
/// points, finishes stored fields (.fdx), postings, field infos. Postings
/// formats are flushed in the order of an identity-keyed HashMap in
/// PerFieldPostingsFormat, which differs between JVM runs; the default
/// format (Lucene104 or ES812Postings) is placed first here, Completion104
/// last. Within the bloom format: .bfi, the delegate's files, then .bfm on
/// close; within Completion104: the delegate's files, the .lkp its consumer
/// opens, then the .cmp on close. The vector formats' files are created while the
/// documents are indexed, as each vector field is first met: after the
/// stored fields' .fdm/.fdt (`vector_files`, in that order). The term
/// vectors writer creates its .tvm/.tvd with the first document that
/// indexes a field storing them, after the files of the `tv_after` vector
/// fields met by then, and its .tvx when the flush finishes it, after the
/// stored fields' .fdx and before the postings. With an index sort
/// (SortingTermVectorsConsumer) all three are created at that point.
fn flush_creation_rank(file_suffix: &str, vector_files: &[String], tv_after: Option<usize>, sorted: bool) -> usize {
    // SortingStoredFieldsConsumer (an index sort): the documents' stored
    // fields go to temporary files while they are buffered, and the
    // segment's .fdm/.fdt/.fdx are created when the flush copies them in
    // their new order, after the vectors and before the postings. The
    // temporary files never outlive the flush; the segment's file set (a
    // HashSet) depends on their number only through its capacity, which
    // the postings files that follow always decide.
    if sorted {
        if let Some(i) = vector_files.iter().position(|v| v == file_suffix) {
            return i;
        }
        const SORTED_ORDER: [&str; 67] = [
            ".nvd",
            ".nvm",
            "_DV0.0",
            "_DV0.1",
            "_DV0.2",
            "_DV0.3",
            "_DV0.4",
            "_DV0.5",
            "_DV1.0",
            "_DV1.1",
            "_DV1.2",
            "_DV1.3",
            "_DV1.4",
            "_DV1.5",
            "_DV2.0",
            "_DV2.1",
            "_DV2.2",
            "_DV2.3",
            "_DV2.4",
            "_DV2.5",
            "_DV3.0",
            "_DV3.1",
            "_DV3.2",
            "_DV3.3",
            "_DV3.4",
            "_DV3.5",
            ".kdd",
            ".kdm",
            ".kdi",
            ".fdm",
            ".fdt",
            ".fdx",
            ".tvm",
            ".tvd",
            ".tvx",
            "_Lucene104_0.psm",
            "_Lucene104_0.doc",
            "_Lucene104_0.pos",
            "_Lucene104_0.pay",
            "_Lucene104_0.tim",
            "_Lucene104_0.tip",
            "_Lucene104_0.tmd",
            "_ES812Postings_0.doc",
            "_ES812Postings_0.pos",
            "_ES812Postings_0.pay",
            "_ES812Postings_0.tim",
            "_ES812Postings_0.tip",
            "_ES812Postings_0.tmd",
            "_ES87BloomFilter_0.bfi",
            "_0.psm",
            "_0.doc",
            "_0.pos",
            "_0.pay",
            "_0.tim",
            "_0.tip",
            "_0.tmd",
            "_ES87BloomFilter_0.bfm",
            "_Completion104_0.psm",
            "_Completion104_0.doc",
            "_Completion104_0.pos",
            "_Completion104_0.pay",
            "_Completion104_0.tim",
            "_Completion104_0.tip",
            "_Completion104_0.tmd",
            "_Completion104_0.lkp",
            "_Completion104_0.cmp",
            ".fnm",
        ];
        return vector_files.len()
            + SORTED_ORDER
                .iter()
                .position(|s| *s == file_suffix)
                .unwrap_or_else(|| panic!("unexpected segment file {file_suffix}"));
    }
    // the files created while the documents were indexed
    let mut indexing: Vec<&str> = vec![".fdm", ".fdt"];
    let tv_at = tv_after.unwrap_or(vector_files.len()).min(vector_files.len());
    indexing.extend(vector_files[..tv_at].iter().map(String::as_str));
    if tv_after.is_some() {
        indexing.extend([".tvm", ".tvd"]);
    }
    indexing.extend(vector_files[tv_at..].iter().map(String::as_str));
    if let Some(i) = indexing.iter().position(|v| *v == file_suffix) {
        return i;
    }
    let skip = |rank: usize| rank + indexing.len();
    // then those the flush writes
    const ORDER: [&str; 63] = [
        ".nvd",
        ".nvm",
        "_DV0.0",
        "_DV0.1",
        "_DV0.2",
        "_DV0.3",
        "_DV0.4",
        "_DV0.5",
        "_DV1.0",
        "_DV1.1",
        "_DV1.2",
        "_DV1.3",
        "_DV1.4",
        "_DV1.5",
        "_DV2.0",
        "_DV2.1",
        "_DV2.2",
        "_DV2.3",
        "_DV2.4",
        "_DV2.5",
        "_DV3.0",
        "_DV3.1",
        "_DV3.2",
        "_DV3.3",
        "_DV3.4",
        "_DV3.5",
        ".kdd",
        ".kdm",
        ".kdi",
        ".fdx",
        ".tvx",
        "_Lucene104_0.psm",
        "_Lucene104_0.doc",
        "_Lucene104_0.pos",
        "_Lucene104_0.pay",
        "_Lucene104_0.tim",
        "_Lucene104_0.tip",
        "_Lucene104_0.tmd",
        "_ES812Postings_0.doc",
        "_ES812Postings_0.pos",
        "_ES812Postings_0.pay",
        "_ES812Postings_0.tim",
        "_ES812Postings_0.tip",
        "_ES812Postings_0.tmd",
        "_ES87BloomFilter_0.bfi",
        "_0.psm",
        "_0.doc",
        "_0.pos",
        "_0.pay",
        "_0.tim",
        "_0.tip",
        "_0.tmd",
        "_ES87BloomFilter_0.bfm",
        "_Completion104_0.psm",
        "_Completion104_0.doc",
        "_Completion104_0.pos",
        "_Completion104_0.pay",
        "_Completion104_0.tim",
        "_Completion104_0.tip",
        "_Completion104_0.tmd",
        "_Completion104_0.lkp",
        "_Completion104_0.cmp",
        ".fnm",
    ];
    skip(ORDER.iter().position(|s| *s == file_suffix).unwrap_or_else(|| panic!("unexpected segment file {file_suffix}")))
}

/// IndexWriter.setDiagnostics for a flush. The java.* keys describe the JVM
/// and have no counterpart here; os/arch come from this process.
fn flush_diagnostics() -> Vec<(String, String)> {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    vec![
        ("source".into(), "flush".into()),
        ("lucene.version".into(), "10.5.2".into()),
        ("os".into(), std::env::consts::OS.into()),
        ("os.arch".into(), std::env::consts::ARCH.into()),
        ("timestamp".into(), timestamp.to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::indexing_chain::{DocField, DocValue, IndexingChain, InvertValue};

    /// A time_series index's synthetic _id: indexed with no tokens, its ids
    /// only in the bloom filter, its attributes as a 9.6.0 node writes them.
    #[test]
    fn synthetic_ids_go_to_the_bloom_filter_only() {
        let ids: Vec<Vec<u8>> = (0..3u8).map(|i| vec![b't', b's', i, 0xff]).collect();
        let mut chain = IndexingChain::new();
        for id in &ids {
            let mut field = DocField::new(ID_FIELD);
            let empty = InvertValue::Tokens {
                tokens: Vec::new(),
                final_offset: 0,
                final_position_increment: 0,
                position_increment_gap: 0,
                offset_gap: 0,
            };
            field.invert = Some((IndexOptions::Docs, true, empty));
            field.doc_value = Some(DocValue::Binary(id.clone()));
            chain.add_document(&[field], &|_, _, _| 1).unwrap();
        }
        let segment = chain.finish();
        let options = CodecOptions { synthetic_id: Some(Default::default()), ..Default::default() };
        let seg_id = [7u8; ID_LENGTH];
        let files = write_es96_segment(&segment, "_0", &seg_id, false, options, &|_| Default::default());
        let file = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, b)| b.as_slice());
        // no postings (TSDBSyntheticId writes none), no other doc values
        assert!(!files.iter().any(|(n, _)| n.ends_with(".tim") || n.ends_with(".bfm") || n.ends_with(".dvd")));
        let suffix = "ES94BloomFilterDocValuesFormat_0";
        let bloom = crate::es94_bloom_dv::BloomReader::read(
            file(&format!("_0_{suffix}.sfbfm")).unwrap(),
            file(&format!("_0_{suffix}.sfbf")).unwrap(),
            &seg_id,
            suffix,
        )
        .unwrap();
        // 3 docs at 128 bits each, rounded up to a power of two
        assert_eq!(bloom.bytes.len(), 64);
        assert!(ids.iter().all(|id| bloom.may_contain(id)));
        // the field type's attributes, then the doc-values format's, in the
        // order of the field infos of a segment a 9.6.0 node flushed
        let fnm = file("_0.fnm").unwrap();
        let attrs: &[u8] = b"\x1dPerFieldPostingsFormat.format\x0fTSDBSyntheticId\x1ePerFieldDocValuesFormat.format\
            \x1eES94BloomFilterDocValuesFormat\x1dPerFieldPostingsFormat.suffix\x010\x1ePerFieldDocValuesFormat.suffix\x010\
            \x18SyntheticIdField.enabled\x04true";
        assert!(fnm.windows(attrs.len()).any(|w| w == attrs));
    }

    #[test]
    fn plain_id_postings_skip_the_bloom_filter() {
        let mut chain = IndexingChain::new();
        for i in 0..3u8 {
            let mut id = DocField::new(ID_FIELD);
            id.invert = Some((IndexOptions::Docs, true, InvertValue::Term(vec![b'a' + i])));
            let mut k = DocField::new("k");
            k.invert = Some((IndexOptions::Docs, true, InvertValue::Term(b"v".to_vec())));
            chain.add_document(&[id, k], &|_, _, _| 1).unwrap();
        }
        let segment = chain.finish();
        let names = |plain: bool| -> Vec<String> {
            let options = CodecOptions { es812_postings: true, plain_id_postings: plain, ..Default::default() };
            let files = write_es96_segment(&segment, "_0", &[3u8; ID_LENGTH], false, options, &|_| Default::default());
            let fnm = files.iter().find(|(n, _)| n == "_0.fnm").unwrap().1.clone();
            let id_format: &[u8] = b"\x1dPerFieldPostingsFormat.format\x0fES87BloomFilter";
            let mut names: Vec<String> = files.into_iter().map(|(n, _)| n).filter(|n| n.ends_with(".tim") || n.starts_with("_0_ES87")).collect();
            if fnm.windows(id_format.len()).any(|w| w == id_format) {
                names.push("bloom attribute".into());
            }
            names.sort();
            names
        };
        // PerFieldFormatSupplier.useBloomFilter: _id behind the bloom filter
        // in a postings group of its own, or with the other fields
        assert_eq!(
            names(false),
            ["_0_0.tim", "_0_ES812Postings_0.tim", "_0_ES87BloomFilter_0.bfi", "_0_ES87BloomFilter_0.bfm", "bloom attribute"]
        );
        assert_eq!(names(true), ["_0_ES812Postings_0.tim"]);
    }

    /// PerFieldFormatSupplier in the vectordb_columnar mode: `_id` goes to
    /// a random-access ES8193TSDB instance, which takes the name's next
    /// suffix after the instance of the field the flush met first.
    #[test]
    fn vectordb_columnar_ids_take_a_tsdb_instance_of_their_own() {
        let mut chain = IndexingChain::new();
        for i in 0..3u8 {
            let mut n = DocField::new("n");
            n.doc_value = Some(DocValue::SortedNumeric(i as i64));
            let mut id = DocField::new(ID_FIELD);
            id.invert = Some((IndexOptions::Docs, true, InvertValue::Term(vec![b'a' + i])));
            id.doc_value = Some(DocValue::Binary(vec![b'a' + i]));
            chain.add_document(&[n, id], &|_, _, _| 1).unwrap();
        }
        let segment = chain.finish();
        let files = |vectordb_columnar: bool| {
            let options = CodecOptions {
                tsdb_doc_values: Some(tsdb_dv_writer::TsdbFormat::es819(tsdb_dv_writer::NUMERIC_BLOCK_SHIFT, false)),
                vectordb_columnar,
                ..Default::default()
            };
            write_es96_segment(&segment, "_0", &[5u8; ID_LENGTH], false, options, &|_| Default::default())
        };
        let dvm = |files: &[(String, Vec<u8>)]| -> Vec<String> {
            files.iter().map(|(n, _)| n.clone()).filter(|n| n.ends_with(".dvm")).collect()
        };
        let suffix_one: &[u8] = b"\x1ePerFieldDocValuesFormat.suffix\x011";
        let has_suffix_one = |files: &[(String, Vec<u8>)]| {
            let fnm = &files.iter().find(|(n, _)| n == "_0.fnm").unwrap().1;
            fnm.windows(suffix_one.len()).any(|w| w == suffix_one)
        };
        let vectordb = files(true);
        assert_eq!(dvm(&vectordb), ["_0_ES8193TSDB_0.dvm", "_0_ES8193TSDB_1.dvm"]);
        assert!(has_suffix_one(&vectordb));
        let plain = files(false);
        assert_eq!(dvm(&plain), ["_0_ES8193TSDB_0.dvm"]);
        assert!(!has_suffix_one(&plain));
    }
}
