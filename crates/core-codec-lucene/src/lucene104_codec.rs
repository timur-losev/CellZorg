// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene104/Lucene104Codec.java
//   lucene/core/src/java/org/apache/lucene/codecs/perfield/PerFieldPostingsFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/perfield/PerFieldDocValuesFormat.java
//   lucene/core/src/java/org/apache/lucene/index/IndexWriter.java (setDiagnostics)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The default codec of Lucene 10.5 ("Lucene104") as an IndexWriter segment
// codec: every indexed field through Lucene104 postings (per-field suffix
// "Lucene104_0"), doc values through Lucene90 ("Lucene90_0"), Lucene90 norms
// and 1D points, Lucene90 stored fields in BEST_SPEED mode. A flushed
// segment is packed into a compound file when `compound` is set
// (IndexWriterConfig.useCompoundFile, true by default).
//
// JVM artifact not carried over: the per-field format maps are identity
// HashMaps of lazily created format instances; with one postings and one
// doc-values format the routing is fixed.

use std::collections::HashMap;

use crate::codec_util::ID_LENGTH;
use crate::dv_writer;
use crate::index_writer::SegmentCodec;
use crate::indexing_chain::{DocValuesKind, FieldData, IndexOptions, InvertedSegment};
use crate::points_writer::{build_points_files, PointsFieldIn};
use crate::postings_writer::IndexOpts;
use crate::term_vectors::{build_term_vector_files, TvItem};
use crate::segment_writer::{
    build_fnm, build_postings_group, build_stored_files, seal_flushed_segment, sort_by_field_name, FieldPostingsIn,
    FieldSpec,
};

/// Codec.getName()
pub const CODEC_NAME: &str = "Lucene104";
const POSTINGS_SUFFIX: &str = "Lucene104_0";
const DV_SUFFIX: &str = "Lucene90_0";

pub struct Lucene104Codec {
    pub compound: bool,
}

impl SegmentCodec for Lucene104Codec {
    fn name(&self) -> &str {
        CODEC_NAME
    }

    fn write_segment(&self, seg: &InvertedSegment, name: &str, id: &[u8; ID_LENGTH]) -> Vec<(String, Vec<u8>)> {
        write_segment(seg, name, id, self.compound)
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

/// All files of one Lucene104 segment named `seg` (e.g. "_0").
pub fn write_segment(
    seg_data: &InvertedSegment,
    seg: &str,
    seg_id: &[u8; ID_LENGTH],
    compound: bool,
) -> Vec<(String, Vec<u8>)> {
    let max_doc = seg_data.max_doc;
    let fields = &seg_data.fields;
    // field numbers are global to the writer: a segment may have gaps
    let by_number: HashMap<i32, &FieldData> = fields.iter().map(|f| (f.number, f)).collect();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    // ---- postings: one PerFieldPostingsFormat group, fields by name; only
    // fields with terms reach it (FreqProxTermsWriter.flush)
    let mut group: Vec<(i32, FieldPostingsIn)> = fields
        .iter()
        .filter(|f| f.index_options != IndexOptions::None && !f.postings.is_empty())
        .map(|f| (f.number, FieldPostingsIn { opts: opts(f.index_options), payloads: f.store_payloads, terms: f.postings.clone() }))
        .collect();
    sort_by_field_name(&mut group, |n| by_number[&n].name.clone());
    if !group.is_empty() {
        let has_prox = fields.iter().any(|f| f.index_options >= IndexOptions::DocsAndFreqsAndPositions);
        let has_offsets = fields.iter().any(|f| f.index_options == IndexOptions::DocsAndFreqsAndPositionsAndOffsets || f.store_payloads);
        let g = build_postings_group(seg_id, POSTINGS_SUFFIX, &group, has_prox, has_offsets);
        files.push((format!("{seg}_{POSTINGS_SUFFIX}.doc"), g.doc));
        if let Some(pos) = g.pos {
            files.push((format!("{seg}_{POSTINGS_SUFFIX}.pos"), pos));
        }
        if let Some(pay) = g.pay {
            files.push((format!("{seg}_{POSTINGS_SUFFIX}.pay"), pay));
        }
        files.push((format!("{seg}_{POSTINGS_SUFFIX}.psm"), g.psm));
        files.push((format!("{seg}_{POSTINGS_SUFFIX}.tim"), g.tim));
        files.push((format!("{seg}_{POSTINGS_SUFFIX}.tip"), g.tip));
        files.push((format!("{seg}_{POSTINGS_SUFFIX}.tmd"), g.tmd));
    }

    // ---- stored fields
    let blobs: Vec<Vec<u8>> = seg_data.stored.iter().map(|(b, _)| b.clone()).collect();
    let counts: Vec<u32> = seg_data.stored.iter().map(|(_, n)| *n).collect();
    let (fdt, fdx, fdm) = build_stored_files(seg_id, &blobs, &counts, &crate::stored_fields::LUCENE_BEST_SPEED);
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- term vectors, once a field storing them was indexed
    if let Some(docs) = &seg_data.term_vectors {
        let items: Vec<TvItem> = docs.iter().map(TvItem::Doc).collect();
        let (tvd, tvx, tvm) = build_term_vector_files(seg_id, &items);
        files.push((format!("{seg}.tvd"), tvd));
        files.push((format!("{seg}.tvx"), tvx));
        files.push((format!("{seg}.tvm"), tvm));
    }

    // ---- doc values
    if fields.iter().any(|f| f.dv_kind != DocValuesKind::None) {
        let mut dv = dv_writer::DvOutputs::new(seg_id, DV_SUFFIX);
        for f in seg_data.flush_order.iter().map(|n| by_number[n]) {
            dv.add_field(f, max_doc);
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
        let (nvm, nvd) = crate::norms::build_norms_files(seg_id, &norm_fields, max_doc);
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

    // ---- field infos: the per-field formats record themselves as attributes
    let specs: Vec<FieldSpec> = fields
        .iter()
        .map(|f| {
            let mut attrs: Vec<(String, String)> = Vec::new();
            if f.dv_kind != DocValuesKind::None {
                attrs.push(("PerFieldDocValuesFormat.format".into(), "Lucene90".into()));
                attrs.push(("PerFieldDocValuesFormat.suffix".into(), "0".into()));
            }
            if f.index_options != IndexOptions::None && !f.postings.is_empty() {
                attrs.push(("PerFieldPostingsFormat.format".into(), "Lucene104".into()));
                attrs.push(("PerFieldPostingsFormat.suffix".into(), "0".into()));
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
                vector: None,
            }
        })
        .collect();
    files.push((format!("{seg}.fnm"), build_fnm(&specs, seg_id)));

    // ---- seal: creation order, compound file, .si
    let sorted = !seg_data.index_sort.is_empty();
    files.sort_by_key(|(name, _)| flush_creation_rank(&name[seg.len()..], sorted));
    seal_flushed_segment(
        seg,
        seg_id,
        max_doc,
        files,
        compound,
        seg_data.has_blocks,
        &seg_data.index_sort,
        vec![("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into())],
        flush_diagnostics(),
    )
}

/// The order a flush creates segment files in (it decides the HashSet
/// insertion order behind SegmentInfo.files()): stored-fields .fdm/.fdt with
/// the first document; then IndexingChain.flush writes norms, doc values,
/// points, finishes stored fields (.fdx), term vectors (.tvx; their
/// .tvm/.tvd come with the first document indexing a field that stores
/// them, or at the flush with an index sort), postings, field infos.
fn flush_creation_rank(file_suffix: &str, sorted: bool) -> usize {
    // SortingStoredFieldsConsumer (an index sort): the documents' stored
    // fields go to temporary files while they are buffered, and the
    // segment's .fdm/.fdt/.fdx are created when the flush copies them in
    // their new order, after the vectors and before the postings. The
    // temporary files never outlive the flush; the segment's file set (a
    // HashSet) depends on their number only through its capacity, which
    // the postings files that follow always decide.
    const SORTED_ORDER: [&str; 21] = [
        ".nvd",
        ".nvm",
        "_Lucene90_0.dvd",
        "_Lucene90_0.dvm",
        "_Lucene90_0.dvs",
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
    ];
    const ORDER: [&str; 21] = [
        ".fdm",
        ".fdt",
        ".tvm",
        ".tvd",
        ".nvd",
        ".nvm",
        "_Lucene90_0.dvd",
        "_Lucene90_0.dvm",
        "_Lucene90_0.dvs",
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
    ];
    let order: &[&str] = if sorted { &SORTED_ORDER } else { &ORDER };
    if file_suffix == ".fnm" {
        return order.len();
    }
    order.iter().position(|s| *s == file_suffix).unwrap_or_else(|| panic!("unexpected segment file {file_suffix}"))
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
