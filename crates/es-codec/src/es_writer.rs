// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/Elasticsearch96Codec.java
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java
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
// ("Lucene90_0"), norms Lucene90, points Lucene90 (1D BKD), vectors the
// formats of their dense_vector mappings (flat_vectors), stored fields
// Lucene90 BEST_SPEED in ES's LUCENE stored-fields mode. Returns the segment
// files (compound .cfs/.cfe or loose) and the .si; the commit point
// (segments_N) is written separately.
//
// JVM artifact not carried over: the per-field format supplier's lazy
// format instances and caching; the routing is a pure function of the field.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::dv_writer;
use core_codec_lucene::indexing_chain::{DocValuesKind, FieldData, IndexOptions, InvertedSegment};
use core_codec_lucene::points_writer::{build_points_files, PointsFieldIn};
use core_codec_lucene::postings_writer::IndexOpts;
use core_codec_lucene::vectors::{per_field_suffixes, FlatVectorField};
use core_codec_lucene::segment_writer::{
    build_fnm, build_postings_group, build_stored_files, seal_flushed_segment, sort_by_field_name, FieldPostingsIn,
    FieldSpec,
};

use crate::bloom_filter;
use crate::flat_vectors;
use crate::hnsw_vectors;
use crate::quantized_vectors;

/// Lucene field that holds the document id (bloom-filtered postings).
pub const ID_FIELD: &str = "_id";

const POSTINGS_SUFFIX: &str = "Lucene104_0";
const ID_POSTINGS_SUFFIX: &str = "0";
const DV_SUFFIX: &str = "Lucene90_0";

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
/// segments are packed into .cfs/.cfe).
pub fn write_es96_segment(
    seg_data: &InvertedSegment,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    compound: bool,
) -> Vec<(String, Vec<u8>)> {
    let max_doc = seg_data.max_doc;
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
    for f in fields.iter().filter(|f| has_terms(f)) {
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
    let blobs: Vec<Vec<u8>> = seg_data.stored.iter().map(|(b, _)| b.clone()).collect();
    let counts: Vec<u32> = seg_data.stored.iter().map(|(_, n)| *n).collect();
    let (fdt, fdx, fdm) = build_stored_files(seg_id, &blobs, &counts);
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- doc values
    if fields.iter().any(|f| f.dv_kind != DocValuesKind::None) {
        let mut dv = dv_writer::DvOutputs::new(seg_id, DV_SUFFIX);
        let (dvm, dvd) = (&mut dv.meta, &mut dv.data);
        for f in seg_data.flush_order.iter().map(|n| by_number[n]) {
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

    // ---- norms
    let norm_fields: Vec<(i32, Option<Vec<i32>>, Vec<i64>)> = fields
        .iter()
        .filter(|f| f.has_norms() && !f.norms.is_empty())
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
        .filter(|f| f.point_bytes > 0)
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
                let built = if schema.format == quantized_vectors::SQ_FORMAT_NAME {
                    quantized_vectors::build_sq_format_files(seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, max_doc)
                } else {
                    let m = option("m").and_then(|v| v.parse().ok()).expect("an HNSW field carries its maxConn");
                    quantized_vectors::build_hnsw_sq_format_files(seg_id, &suffix, &field, raw, bits, direct_io, on_disk_merge, m, max_doc)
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
    let specs: Vec<FieldSpec> = fields
        .iter()
        .map(|f| {
            let mut attrs: Vec<(String, String)> = Vec::new();
            if f.dv_kind != DocValuesKind::None {
                attrs.push(("PerFieldDocValuesFormat.format".into(), "Lucene90".into()));
                attrs.push(("PerFieldDocValuesFormat.suffix".into(), "0".into()));
            }
            if has_terms(f) {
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
    files.sort_by_key(|(name, _)| flush_creation_rank(&name[seg.len()..], &vector_files));
    seal_flushed_segment(
        seg,
        seg_id,
        max_doc,
        files,
        compound,
        vec![
            ("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into()),
            ("es.stored_fields.mode".into(), "LUCENE".into()),
        ],
        flush_diagnostics(),
    )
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
fn flush_creation_rank(file_suffix: &str, vector_files: &[String]) -> usize {
    if let Some(i) = vector_files.iter().position(|v| v == file_suffix) {
        return 2 + i;
    }
    let skip = |rank: usize| if rank >= 2 { rank + vector_files.len() } else { rank };
    const ORDER: [&str; 26] = [
        ".fdm",
        ".fdt",
        ".nvd",
        ".nvm",
        "_Lucene90_0.dvd",
        "_Lucene90_0.dvm",
        "_Lucene90_0.dvs",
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