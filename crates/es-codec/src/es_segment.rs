// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/Elasticsearch96Codec.java
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES87BloomFilterPostingsFormat.java
//   (field/service-field layout observed from real 9.6.0 segments)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Assembles a complete Elasticsearch96-codec segment + commit from documents:
// _id (bloom-wrapped Lucene104 postings + stored binary), _source (stored
// binary), _version/_seq_no/_primary_term (dense NUMERIC doc values) and
// user keyword fields (DOCS postings + single-valued SORTED_SET doc values).
// _seq_no carries its BKD points index (1D longs, sortable-bytes), matching
// real ES segments.

use std::collections::BTreeMap;

use core_codec_lucene::output::Output;
use core_codec_lucene::postings_writer::{IndexOpts, Posting};
use core_codec_lucene::segment_writer::{
    build_fnm, build_postings_group, build_segments_n, build_si, build_stored_files,
    encode_stored_doc, long_to_sortable_bytes, sort_by_field_name, to_base36, CommitParams, CommitSegment,
    FieldPostingsIn, FieldSpec, SiParams, StoredW,
};
use core_codec_lucene::{dv_writer, output};

use crate::bloom_filter;
use crate::uid;

pub struct EsDoc {
    pub id: String,
    /// _source JSON bytes
    pub source: Vec<u8>,
    /// single-valued keyword fields: (name, value); every doc must carry
    /// every keyword field (dense doc values only for now)
    pub keywords: Vec<(String, String)>,
    pub seq_no: i64,
    pub primary_term: i64,
    pub version: i64,
}

pub struct CommitInfo {
    pub generation: u64,
    pub sis_version: i64,
    pub counter: u64,
    pub user_data: Vec<(String, String)>,
}

/// Build all files of one Elasticsearch96 segment plus its segments_N.
pub fn build_es_segment(docs: &[EsDoc], commit: &CommitInfo) -> Vec<(String, Vec<u8>)> {
    assert!(docs.len() > 1 && docs.len() < 256, "es spike writer: 2..255 docs");
    let seg = format!("_{}", to_base36(commit.counter));
    let seg_id = core_codec_lucene::segment_writer::new_segment_id(0);
    let commit_id = core_codec_lucene::segment_writer::new_segment_id(0x5A);
    let max_doc = docs.len() as i32;

    // ---- field numbering: _id=0, _source=1, _version=2, keywords.., _seq_no, _primary_term
    let mut keyword_names: Vec<String> = Vec::new();
    for d in docs {
        for (name, _) in &d.keywords {
            if !keyword_names.contains(name) {
                keyword_names.push(name.clone());
            }
        }
    }
    let kw_base = 3;
    let seq_no_num = kw_base + keyword_names.len() as i32;
    let primary_term_num = seq_no_num + 1;

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    // ---- _id postings: delegate Lucene104 group under suffix "0" ----
    let mut id_terms: BTreeMap<Vec<u8>, Vec<i32>> = BTreeMap::new();
    for (doc, d) in docs.iter().enumerate() {
        let encoded = uid::encode_id(&d.id);
        assert!(
            id_terms.insert(encoded, vec![doc as i32]).is_none(),
            "duplicate _id {}",
            d.id
        );
    }
    let to_docs_input = |terms: &BTreeMap<Vec<u8>, Vec<i32>>| -> BTreeMap<Vec<u8>, Vec<Posting>> {
        terms
            .iter()
            .map(|(t, docs)| {
                (
                    t.clone(),
                    docs.iter()
                        .map(|d| Posting { doc: *d, freq: 1, positions: vec![], offsets: Vec::new(), norm: 1, payloads: Vec::new() })
                        .collect(),
                )
            })
            .collect()
    };
    let id_postings = vec![(0, FieldPostingsIn { opts: IndexOpts::Docs, payloads: false, terms: to_docs_input(&id_terms) })];
    let delegate = build_postings_group(&seg_id, "0", &id_postings, false, false);
    files.push((format!("{seg}_0.doc"), delegate.doc));
    files.push((format!("{seg}_0.psm"), delegate.psm));
    files.push((format!("{seg}_0.tim"), delegate.tim));
    files.push((format!("{seg}_0.tip"), delegate.tip));
    files.push((format!("{seg}_0.tmd"), delegate.tmd));

    // ---- _id bloom filter ----
    let all_id_terms: Vec<Vec<u8>> = id_terms.keys().cloned().collect();
    let (bfm, bfi) = bloom_filter::build_bloom_files(
        &seg_id,
        "ES87BloomFilter_0",
        &[("Lucene104", "0", vec![0])],
        &[(0, &all_id_terms)],
        max_doc,
    );
    files.push((format!("{seg}_ES87BloomFilter_0.bfm"), bfm));
    files.push((format!("{seg}_ES87BloomFilter_0.bfi"), bfi));

    // ---- user keyword postings under "Lucene104_0" ----
    let mut kw_postings: BTreeMap<i32, BTreeMap<Vec<u8>, Vec<i32>>> = BTreeMap::new();
    for (doc, d) in docs.iter().enumerate() {
        for (name, value) in &d.keywords {
            let num = kw_base + keyword_names.iter().position(|n| n == name).expect("known") as i32;
            kw_postings
                .entry(num)
                .or_default()
                .entry(value.as_bytes().to_vec())
                .or_default()
                .push(doc as i32);
        }
    }
    // keyword fields are numbered in first-appearance order; the group is
    // written in field-name order (PerFieldPostingsFormat's TreeSet)
    let mut kw_input: Vec<(i32, FieldPostingsIn)> = kw_postings
        .iter()
        .map(|(f, terms)| (*f, FieldPostingsIn { opts: IndexOpts::Docs, payloads: false, terms: to_docs_input(terms) }))
        .collect();
    sort_by_field_name(&mut kw_input, |num| keyword_names[(num - kw_base) as usize].clone());
    let group = build_postings_group(&seg_id, "Lucene104_0", &kw_input, false, false);
    files.push((format!("{seg}_Lucene104_0.doc"), group.doc));
    files.push((format!("{seg}_Lucene104_0.psm"), group.psm));
    files.push((format!("{seg}_Lucene104_0.tim"), group.tim));
    files.push((format!("{seg}_Lucene104_0.tip"), group.tip));
    files.push((format!("{seg}_Lucene104_0.tmd"), group.tmd));

    // ---- stored fields: _id (binary) + _source (binary) per doc ----
    let doc_blobs: Vec<Vec<u8>> = docs
        .iter()
        .map(|d| {
            encode_stored_doc(&[
                (0, StoredW::Bin(uid::encode_id(&d.id))),
                (1, StoredW::Bin(d.source.clone())),
            ])
        })
        .collect();
    let num_fields: Vec<u32> = docs.iter().map(|_| 2u32).collect();
    let (fdt, fdx, fdm) =
        build_stored_files(&seg_id, &doc_blobs, &num_fields, &core_codec_lucene::stored_fields::LUCENE_BEST_SPEED);
    files.push((format!("{seg}.fdt"), fdt));
    files.push((format!("{seg}.fdx"), fdx));
    files.push((format!("{seg}.fdm"), fdm));

    // ---- doc values: _version, keywords (SORTED_SET), _seq_no, _primary_term ----
    let dv_suffix = "Lucene90_0";
    let mut dv = dv_writer::DvOutputs::new(&seg_id, dv_suffix);
    let (mut dvm, mut dvd) = (std::mem::take(&mut dv.meta), std::mem::take(&mut dv.data));

    let write_numeric = |dvm: &mut Output, dvd: &mut Output, field: i32, values: Vec<i64>| {
        dv_writer::add_numeric(dvm, dvd, field, max_doc, &dv_writer::DvColumn::dense(&values));
    };
    write_numeric(&mut dvm, &mut dvd, 2, docs.iter().map(|d| d.version).collect());
    for (idx, name) in keyword_names.iter().enumerate() {
        let field = kw_base + idx as i32;
        let raw: Vec<&str> = docs
            .iter()
            .map(|d| {
                d.keywords
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or_else(|| panic!("dense keyword {name} missing in a doc"))
            })
            .collect();
        let mut terms: Vec<Vec<u8>> = raw.iter().map(|s| s.as_bytes().to_vec()).collect();
        terms.sort();
        terms.dedup();
        let ords: Vec<i64> = raw
            .iter()
            .map(|s| {
                terms
                    .binary_search_by(|t| t.as_slice().cmp(s.as_bytes()))
                    .expect("present") as i64
            })
            .collect();
        dv_writer::add_sorted_set(&mut dvm, &mut dvd, field, max_doc, &dv_writer::DvColumn::dense(&ords), &terms);
    }
    write_numeric(&mut dvm, &mut dvd, seq_no_num, docs.iter().map(|d| d.seq_no).collect());
    write_numeric(&mut dvm, &mut dvd, primary_term_num, docs.iter().map(|d| d.primary_term).collect());
    dv.meta = dvm;
    dv.data = dvd;
    let (dvm, dvd, dvs) = dv.finish();
    files.push((format!("{seg}_{dv_suffix}.dvm"), dvm));
    files.push((format!("{seg}_{dv_suffix}.dvd"), dvd));
    files.push((format!("{seg}_{dv_suffix}.dvs"), dvs));

    // ---- _seq_no BKD points ----
    {
        let mut pts: Vec<(Vec<u8>, i32)> = docs
            .iter()
            .enumerate()
            .map(|(doc, d)| (long_to_sortable_bytes(d.seq_no), doc as i32))
            .collect();
        pts.sort();
        let (kdm, kdi, kdd) = core_codec_lucene::points_writer::build_points_files(
            &seg_id,
            "",
            &[core_codec_lucene::points_writer::PointsFieldIn {
                field_number: seq_no_num,
                num_dims: 1,
                bytes_per_dim: 8,
                points: pts,
            }],
            max_doc,
        );
        files.push((format!("{seg}.kdm"), kdm));
        files.push((format!("{seg}.kdi"), kdi));
        files.push((format!("{seg}.kdd"), kdd));
    }

    // ---- .fnm ----
    let mut specs: Vec<FieldSpec> = vec![
        FieldSpec {
            name: "_id".into(),
            number: 0,
            index_options: 1, // DOCS
            bits: 0x02,       // OMIT_NORMS
            dv_type: 0,
            dv_skip_index: 0,
            points: None,
            attrs: vec![
                ("PerFieldPostingsFormat.format".into(), "ES87BloomFilter".into()),
                ("PerFieldPostingsFormat.suffix".into(), "0".into()),
            ],
            dv_gen: -1,
            vector: None,
        },
        FieldSpec {
            name: "_source".into(),
            number: 1,
            index_options: 0,
            bits: 0,
            dv_type: 0,
            dv_skip_index: 0,
            points: None,
            attrs: vec![],
            dv_gen: -1,
            vector: None,
        },
        FieldSpec {
            name: "_version".into(),
            number: 2,
            index_options: 0,
            bits: 0,
            dv_type: 1, // NUMERIC
            dv_skip_index: 0,
            points: None,
            attrs: vec![
                ("PerFieldDocValuesFormat.format".into(), "Lucene90".into()),
                ("PerFieldDocValuesFormat.suffix".into(), "0".into()),
            ],
            dv_gen: -1,
            vector: None,
        },
    ];
    for (idx, name) in keyword_names.iter().enumerate() {
        specs.push(FieldSpec {
            name: name.clone(),
            number: kw_base + idx as i32,
            index_options: 1,
            bits: 0x02,
            dv_type: 4, // SORTED_SET
            dv_skip_index: 0,
            points: None,
            attrs: vec![
                ("PerFieldDocValuesFormat.format".into(), "Lucene90".into()),
                ("PerFieldDocValuesFormat.suffix".into(), "0".into()),
                ("PerFieldPostingsFormat.format".into(), "Lucene104".into()),
                ("PerFieldPostingsFormat.suffix".into(), "0".into()),
            ],
            dv_gen: -1,
            vector: None,
        });
    }
    for (name, number, points) in [
        ("_seq_no", seq_no_num, Some((1u32, 1u32, 8u32))),
        ("_primary_term", primary_term_num, None),
    ] {
        specs.push(FieldSpec {
            name: name.into(),
            number,
            index_options: 0,
            bits: 0,
            dv_type: 1,
            dv_skip_index: 0,
            points,
            attrs: vec![
                ("PerFieldDocValuesFormat.format".into(), "Lucene90".into()),
                ("PerFieldDocValuesFormat.suffix".into(), "0".into()),
            ],
            dv_gen: -1,
            vector: None,
        });
    }
    files.push((format!("{seg}.fnm"), build_fnm(&specs, &seg_id)));

    // ---- .si ----
    let created: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    let mut file_set = core_codec_lucene::segment_writer::segment_file_set(&created);
    let si_name = format!("{seg}.si");
    file_set.insert(&si_name);
    let all_files: Vec<String> = file_set.iter().map(str::to_string).collect();
    let si = build_si(&SiParams {
        seg_id: &seg_id,
        max_doc,
        files: all_files,
        compound: false,
        has_blocks: false,
        index_sort: &[],
        attributes: vec![
            ("Lucene90StoredFieldsFormat.mode".into(), "BEST_SPEED".into()),
            ("es.stored_fields.mode".into(), "LUCENE".into()),
        ],
        diagnostics: vec![
            ("lucene.version".into(), "10.5.2".into()),
            ("source".into(), "flush".into()),
        ],
    });
    files.push((format!("{seg}.si"), si));

    // ---- segments_N ----
    let segments = [CommitSegment {
        name: seg.clone(),
        id: seg_id,
        sci_id: core_codec_lucene::segment_writer::new_segment_id(0x33),
        codec: "Elasticsearch96".into(),
        ..Default::default()
    }];
    let (sis_name, sis) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation: commit.generation,
        sis_version: commit.sis_version,
        counter: commit.counter + 1,
        segments: &segments,
        user_data: commit.user_data.clone(),
    });
    files.push((sis_name, sis));

    let _ = output::round_bits; // keep the output module linked for doc purposes
    files
}
