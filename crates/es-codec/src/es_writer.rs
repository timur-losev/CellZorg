// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/Elasticsearch96Codec.java
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesFormatSelector.java
//   server/src/main/java/org/elasticsearch/index/codec/CodecService.java (default, best_compression)
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES87BloomFilterPostingsFormat.java
//   (per-field format attributes observed from real 9.6.0 segments)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (getKnnVectorsFormatForField: a new format instance per field)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Writes one Elasticsearch96-codec segment from an in-memory inverted
// segment (core_codec_lucene::indexing_chain): `_id` postings go through the
// ES87BloomFilter wrapper over Lucene104 (suffix "0"), every other indexed
// field through Lucene104 (suffix "Lucene104_0"); doc values are Lucene90
// ("Lucene90_0"), or ES8193TSDB ("ES8193TSDB_0") for the fields
// PerFieldFormatSupplier routes there when the index uses the time series
// doc-values format; norms Lucene90, points Lucene90 (1D BKD), vectors the
// formats of their dense_vector mappings (flat_vectors), stored fields
// Lucene90 BEST_SPEED in ES's LUCENE stored-fields mode, or Zstd814
// BEST_COMPRESSION for the best_compression codec. Returns the segment
// files (compound .cfs/.cfe or loose) and the .si; the commit point
// (segments_N) is written separately.
//
// A merged segment (core_codec_lucene::merge) goes through the same
// writers, with what a merge does differently: the stored fields follow
// the per-reader merge strategy (chunks copied, or documents re-buffered),
// the postings format receives every field a reader had postings for, every
// norms field gets an entry, and the files are created in SegmentMerger's
// order (stored fields, norms, postings, doc values, points, vectors, field
// infos); the .si carries the merge's diagnostics.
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

use crate::bloom_filter;
use crate::flat_vectors;
use crate::hnsw_vectors;
use crate::quantized_vectors;
use crate::tsdb_dv_writer;
use crate::zstd_stored_fields;

/// Lucene field that holds the document id (bloom-filtered postings).
pub const ID_FIELD: &str = "_id";

const POSTINGS_SUFFIX: &str = "Lucene104_0";
const ID_POSTINGS_SUFFIX: &str = "0";
const DV_SUFFIX: &str = "Lucene90_0";
const TSDB_DV_SUFFIX: &str = "ES8193TSDB_0";

/// What an index's settings choose inside the Elasticsearch96 codec: the
/// stored-fields mode of its index.codec (CodecService) and the doc-values
/// format of PerFieldFormatSupplier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodecOptions {
    /// the time series doc-values format's options when the index uses it
    /// (TSDBDocValuesFormatSelector), None: Lucene90 only
    pub tsdb_doc_values: Option<tsdb_dv_writer::TsdbFormat>,
    /// ElasticsearchStoredFieldsFormat.Mode ZSTD_BEST_COMPRESSION (the
    /// best_compression codec), else LUCENE (default)
    pub zstd_stored_fields: bool,
}

impl CodecOptions {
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
        IndexOptions::None => unreachable!("not indexed"),
    }
}

/// Whether the field reaches the postings format in this segment: indexed
/// and with at least one term.
fn has_terms(f: &FieldData) -> bool {
    f.index_options != IndexOptions::None && !f.postings.is_empty()
}

fn postings_input(f: &FieldData) -> FieldPostingsIn {
    FieldPostingsIn { opts: opts(f.index_options), terms: f.postings.clone() }
}

fn push_group(
    files: &mut Vec<(String, Vec<u8>)>,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[(i32, FieldPostingsIn)],
    has_prox: bool,
) {
    let g = build_postings_group(seg_id, suffix, fields, has_prox);
    files.push((format!("{seg}_{suffix}.doc"), g.doc));
    if let Some(pos) = g.pos {
        files.push((format!("{seg}_{suffix}.pos"), pos));
    }
    files.push((format!("{seg}_{suffix}.psm"), g.psm));
    files.push((format!("{seg}_{suffix}.tim"), g.tim));
    files.push((format!("{seg}_{suffix}.tip"), g.tip));
    files.push((format!("{seg}_{suffix}.tmd"), g.tmd));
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
) -> Vec<(String, Vec<u8>)> {
    write_segment(seg_data, None, seg, seg_id, &|_| compound, options, flush_diagnostics())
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
) -> Vec<(String, Vec<u8>)> {
    write_segment(&merged.segment, Some(merged), seg, seg_id, compound, options, merge_diagnostics(details))
}

/// The merged segments this codec does not write yet: vector fields that
/// would need an HNSW graph (no graph is built here), and scalar-quantized
/// fields (their merge may carry the inputs' quantiles over instead of
/// computing them anew; not ported yet).
pub fn check_merged_segment(merged: &MergedSegment) -> Result<(), String> {
    for f in &merged.segment.fields {
        let Some(schema) = &f.vector else { continue };
        let threshold = schema.format_options.iter().find(|(k, _)| k == "graph_threshold");
        if let Some((_, t)) = threshold {
            let t: i32 = t.parse().map_err(|_| format!("graph threshold [{t}] of field [{}]", f.name))?;
            let count = f.vectors.len() as i32;
            if core_codec_lucene::hnsw::should_create_graph(t, count) {
                return Err(format!(
                    "a merged segment of {count} vectors of dense_vector field [{}] needs an HNSW graph, which is not supported yet",
                    f.name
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
    diagnostics: Vec<(String, String)>,
) -> Vec<(String, Vec<u8>)> {
    let tsdb_doc_values = options.tsdb_doc_values;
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

    // ---- postings: _id through the bloom filter, the rest plain Lucene104.
    // Only fields with terms reach PerFieldPostingsFormat (FreqProxTermsWriter
    // drops the others): a field whose values produced no tokens gets no
    // group, no format attributes, and no files when it is alone (as 9.6.0
    // writes it: tools/diff_disk.py scenario `empty`)
    let mut id_group: Vec<(i32, FieldPostingsIn)> = Vec::new();
    let mut group: Vec<(i32, FieldPostingsIn)> = Vec::new();
    for f in fields.iter().filter(|f| in_postings(f)) {
        if f.name == ID_FIELD {
            id_group.push((f.number, postings_input(f)));
        } else {
            group.push((f.number, postings_input(f)));
        }
    }
    sort_by_field_name(&mut group, |n| by_number[&n].name.clone());
    if let Some((id_number, id_in)) = id_group.first() {
        let id_number = *id_number;
        push_group(&mut files, seg, seg_id, ID_POSTINGS_SUFFIX, &id_group, has_prox);
        let id_terms: Vec<Vec<u8>> = id_in.terms.keys().cloned().collect();
        let (bfm, bfi) = bloom_filter::build_bloom_files(
            seg_id,
            "ES87BloomFilter_0",
            &[("Lucene104", ID_POSTINGS_SUFFIX, vec![id_number])],
            &[(id_number, &id_terms)],
            max_doc,
        );
        files.push((format!("{seg}_ES87BloomFilter_0.bfm"), bfm));
        files.push((format!("{seg}_ES87BloomFilter_0.bfi"), bfi));
    }
    if !group.is_empty() {
        push_group(&mut files, seg, seg_id, POSTINGS_SUFFIX, &group, has_prox);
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

    // ---- doc values: PerFieldDocValuesFormat gives each format one consumer
    // (suffix 0 per format name), whose files are created when the flush, or
    // the merge in field-number order, first meets one of its fields
    let tsdb_field = |f: &FieldData| tsdb_doc_values.is_some() && uses_tsdb_doc_values(&f.name);
    let dv_fields: Vec<&FieldData> =
        seg_data.flush_order.iter().map(|n| by_number[n]).filter(|f| f.dv_kind != DocValuesKind::None).collect();
    let tsdb_first = dv_fields.first().is_some_and(|f| tsdb_field(f));
    if dv_fields.iter().any(|f| !tsdb_field(f)) {
        let mut dv = dv_writer::DvOutputs::new(seg_id, DV_SUFFIX);
        let (dvm, dvd) = (&mut dv.meta, &mut dv.data);
        for f in dv_fields.iter().filter(|f| !tsdb_field(f)) {
            match f.dv_kind {
                DocValuesKind::None => {}
                DocValuesKind::Numeric => dv_writer::add_numeric(dvm, dvd, f.number, max_doc, &f.dv_numbers),
                DocValuesKind::Binary => dv_writer::add_binary(dvm, dvd, f.number, max_doc, &f.dv_binary),
                DocValuesKind::SortedNumeric => dv_writer::add_sorted_numeric(dvm, dvd, f.number, max_doc, &f.dv_numbers),
                DocValuesKind::Sorted => {
                    let (ords, terms) = f.ordinals();
                    dv_writer::add_sorted(dvm, dvd, f.number, max_doc, &ords, &terms)
                }
                DocValuesKind::SortedSet => {
                    let (ords, terms) = f.ordinals();
                    dv_writer::add_sorted_set(dvm, dvd, f.number, max_doc, &ords, &terms)
                }
            }
        }
        let (dvm, dvd, dvs) = dv.finish();
        files.push((format!("{seg}_{DV_SUFFIX}.dvm"), dvm));
        files.push((format!("{seg}_{DV_SUFFIX}.dvd"), dvd));
        files.push((format!("{seg}_{DV_SUFFIX}.dvs"), dvs));
    }
    if let Some(format) = tsdb_doc_values.filter(|_| dv_fields.iter().any(|f| tsdb_field(f))) {
        let primary_sort = primary_sort_field_number(seg_data);
        let mut dv = tsdb_dv_writer::TsdbDvOutputs::new(seg_id, TSDB_DV_SUFFIX, max_doc, format, primary_sort);
        for f in dv_fields.iter().filter(|f| tsdb_field(f)) {
            match f.dv_kind {
                DocValuesKind::None => {}
                DocValuesKind::Numeric => dv.add_numeric(f.number, &f.dv_numbers),
                DocValuesKind::SortedNumeric => dv.add_sorted_numeric(f.number, &f.dv_numbers),
                DocValuesKind::Sorted => {
                    let (ords, terms) = f.ordinals();
                    dv.add_sorted(f.number, &ords, &terms)
                }
                DocValuesKind::SortedSet => {
                    let (ords, terms) = f.ordinals();
                    dv.add_sorted_set(f.number, &ords, &terms)
                }
                DocValuesKind::Binary => dv.add_binary(f.number, &f.dv_binary),
            }
        }
        let (dvm, dvd, dvs) = dv.finish();
        files.push((format!("{seg}_{TSDB_DV_SUFFIX}.dvm"), dvm));
        files.push((format!("{seg}_{TSDB_DV_SUFFIX}.dvd"), dvd));
        files.push((format!("{seg}_{TSDB_DV_SUFFIX}.dvs"), dvs));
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
        let format_files = match schema.format.as_str() {
            flat_vectors::FLAT_FORMAT_NAME => {
                flat_vectors::build_flat_format_files(seg_id, &suffix, &field, raw, false, on_disk_merge, max_doc)
            }
            hnsw_vectors::HNSW_FORMAT_NAME => {
                let m = option("m").and_then(|v| v.parse().ok()).expect("an HNSW field carries its maxConn");
                hnsw_vectors::build_hnsw_format_files(seg_id, &suffix, &field, raw, on_disk_merge, m, max_doc)
            }
            quantized_vectors::SQ_FORMAT_NAME | quantized_vectors::HNSW_SQ_FORMAT_NAME => {
                let bits = option("bits").and_then(|v| v.parse().ok()).expect("a quantized field carries its bit count");
                let direct_io = option("direct_io") == Some("true");
                // a merge quantizes against mergeAndRecalculateCentroids' centroid
                let merged_centroid =
                    f.centroid_merge.as_ref().map(|st| scalar_quantized::merged_centroid(st, schema.dims as usize));
                let centroid = merged_centroid.as_deref();
                let built = if schema.format == quantized_vectors::SQ_FORMAT_NAME {
                    quantized_vectors::build_sq_format_files(
                        seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, max_doc, centroid,
                    )
                } else {
                    let m = option("m").and_then(|v| v.parse().ok()).expect("an HNSW field carries its maxConn");
                    quantized_vectors::build_hnsw_sq_format_files(
                        seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, m, max_doc, centroid,
                    )
                };
                // the mapping admits only float vectors under the dot
                // product, euclidean and inner product functions here
                built.unwrap_or_else(|e| panic!("quantized vectors of field {}: {e}", f.name))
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
            if f.dv_kind != DocValuesKind::None {
                let format = if tsdb_field(f) { tsdb_dv_writer::FORMAT_NAME } else { "Lucene90" };
                attrs.push(("PerFieldDocValuesFormat.format".into(), format.into()));
                attrs.push(("PerFieldDocValuesFormat.suffix".into(), "0".into()));
            }
            if in_postings(f) {
                let format = if f.name == ID_FIELD { "ES87BloomFilter" } else { "Lucene104" };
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
                points: (f.point_bytes > 0).then_some((f.point_dims as u32, f.point_dims as u32, f.point_bytes as u32)),
                attrs,
                dv_gen: -1,
                vector: f.vector.as_ref().map(|v| (v.dims, v.encoding, v.similarity)),
            }
        })
        .collect();
    files.push((format!("{seg}.fnm"), build_fnm(&specs, seg_id)));

    // ---- seal: creation order, compound file, .si
    let rank_name = |name: &str| dv_creation_alias(&name[seg.len()..], tsdb_first);
    if merge.is_some() {
        files.sort_by_key(|(name, _)| merge_creation_rank(&rank_name(name), &vector_files));
    } else {
        let sorted = !seg_data.index_sort.is_empty();
        files.sort_by_key(|(name, _)| flush_creation_rank(&rank_name(name), &vector_files, sorted));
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

/// The creation ranks list the Lucene90 doc-values files before the
/// ES8193TSDB ones; when the TSDB format met its first field before Lucene90
/// did, its files take the first place (the two names are swapped).
fn dv_creation_alias(file_suffix: &str, tsdb_first: bool) -> String {
    if tsdb_first {
        if let Some(ext) = file_suffix.strip_prefix("_ES8193TSDB_0") {
            return format!("_Lucene90_0{ext}");
        }
        if let Some(ext) = file_suffix.strip_prefix("_Lucene90_0") {
            return format!("_ES8193TSDB_0{ext}");
        }
    }
    file_suffix.to_string()
}

/// The order SegmentMerger.merge creates segment files in: stored fields
/// (.fdx when they finish), norms, postings (as at a flush), doc values,
/// points, the vector formats' files (`vector_files`, field number
/// order), field infos.
fn merge_creation_rank(file_suffix: &str, vector_files: &[String]) -> usize {
    const ORDER: [&str; 29] = [
        ".fdm",
        ".fdt",
        ".fdx",
        ".nvd",
        ".nvm",
        "_Lucene104_0.psm",
        "_Lucene104_0.doc",
        "_Lucene104_0.pos",
        "_Lucene104_0.tim",
        "_Lucene104_0.tip",
        "_Lucene104_0.tmd",
        "_ES87BloomFilter_0.bfi",
        "_0.psm",
        "_0.doc",
        "_0.pos",
        "_0.tim",
        "_0.tip",
        "_0.tmd",
        "_ES87BloomFilter_0.bfm",
        "_Lucene90_0.dvd",
        "_Lucene90_0.dvm",
        "_Lucene90_0.dvs",
        "_ES8193TSDB_0.dvd",
        "_ES8193TSDB_0.dvm",
        "_ES8193TSDB_0.dvs",
        ".kdd",
        ".kdm",
        ".kdi",
        ".fnm",
    ];
    let vectors_at = ORDER.iter().position(|s| *s == ".fnm").expect("listed");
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
/// PerFieldPostingsFormat, which differs between JVM runs; Lucene104 is
/// placed first here. Within the bloom format: .bfi, the delegate's files,
/// then .bfm on close. The vector formats' files are created while the
/// documents are indexed, as each vector field is first met: after the
/// stored fields' .fdm/.fdt (`vector_files`, in that order).
fn flush_creation_rank(file_suffix: &str, vector_files: &[String], sorted: bool) -> usize {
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
        const SORTED_ORDER: [&str; 29] = [
            ".nvd",
            ".nvm",
            "_Lucene90_0.dvd",
            "_Lucene90_0.dvm",
            "_Lucene90_0.dvs",
            "_ES8193TSDB_0.dvd",
            "_ES8193TSDB_0.dvm",
            "_ES8193TSDB_0.dvs",
            ".kdd",
            ".kdm",
            ".kdi",
            ".fdm",
            ".fdt",
            ".fdx",
            "_Lucene104_0.psm",
            "_Lucene104_0.doc",
            "_Lucene104_0.pos",
            "_Lucene104_0.tim",
            "_Lucene104_0.tip",
            "_Lucene104_0.tmd",
            "_ES87BloomFilter_0.bfi",
            "_0.psm",
            "_0.doc",
            "_0.pos",
            "_0.tim",
            "_0.tip",
            "_0.tmd",
            "_ES87BloomFilter_0.bfm",
            ".fnm",
        ];
        return vector_files.len()
            + SORTED_ORDER
                .iter()
                .position(|s| *s == file_suffix)
                .unwrap_or_else(|| panic!("unexpected segment file {file_suffix}"));
    }
    if let Some(i) = vector_files.iter().position(|v| v == file_suffix) {
        return 2 + i;
    }
    let skip = |rank: usize| if rank >= 2 { rank + vector_files.len() } else { rank };
    const ORDER: [&str; 29] = [
        ".fdm",
        ".fdt",
        ".nvd",
        ".nvm",
        "_Lucene90_0.dvd",
        "_Lucene90_0.dvm",
        "_Lucene90_0.dvs",
        "_ES8193TSDB_0.dvd",
        "_ES8193TSDB_0.dvm",
        "_ES8193TSDB_0.dvs",
        ".kdd",
        ".kdm",
        ".kdi",
        ".fdx",
        "_Lucene104_0.psm",
        "_Lucene104_0.doc",
        "_Lucene104_0.pos",
        "_Lucene104_0.tim",
        "_Lucene104_0.tip",
        "_Lucene104_0.tmd",
        "_ES87BloomFilter_0.bfi",
        "_0.psm",
        "_0.doc",
        "_0.pos",
        "_0.tim",
        "_0.tip",
        "_0.tmd",
        "_ES87BloomFilter_0.bfm",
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