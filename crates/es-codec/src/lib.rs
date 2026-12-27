// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (per-module provenance in each file)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch-specific codec family on top of core-codec-lucene:
// ES87BloomFilter postings wrapper, Uid encoding, and Elasticsearch96
// segment assembly (service fields, commit user data).

pub mod bbq_vectors;
pub mod bfloat16_vectors;
pub mod binary_sort_field;
pub mod bloom_filter;
pub mod cluster_state;
pub mod columnar_format;
pub mod columnar_numeric;
pub mod columnar_reader;
pub mod columnar_string;
pub mod columnar_substrate;
pub mod es812_postings;
pub mod es94_bloom_dv;
pub mod es_for_util;
pub mod es_segment;
pub mod es_writer;
pub mod flat_vectors;
pub mod hnsw_scorer;
pub mod hnsw_vectors;
pub mod knn_scorer;
pub mod lucene90_terms_writer;
pub mod osq_query;
pub mod quantized_vectors;
pub mod simdvec;
pub mod index_metadata;
pub mod settings_tree;
pub mod smile;
pub mod smile_gen;
pub mod state_format;
pub mod stream;
pub mod synthetic_id;
pub mod translog;
pub mod translog_ops;
pub mod tsdb_binary;
pub mod tsdb_dv_reader;
pub mod tsdb_dv_writer;
pub mod tsdb_encoder;
pub mod tsdb_pipeline;
pub mod zstd_stored_fields;

/// Register the formats this codec family writes beside Lucene's with the
/// segment reader (the format SPIs; once per process, idempotent).
pub fn register_formats() {
    core_codec_lucene::reader::register_dv_resolver(dv_resolver);
    core_codec_lucene::reader::register_dv_merge_state_resolver(es94_bloom_dv::dv_merge_state);
    tsdb_dv_reader::register();
    binary_sort_field::register();
    zstd_stored_fields::register();
}

/// The doc-values formats beside Lucene90 (PerFieldDocValuesFormat's
/// lookup by name): the TSDB formats, ColumNAR and the synthetic _id's
/// bloom filter.
fn dv_resolver(
    seg: &core_codec_lucene::reader::SegmentHandle,
    info: &core_codec_lucene::field_infos::FieldInfo,
) -> Result<Option<core_codec_lucene::reader::ResolvedDocValues>, core_codec_lucene::reader::BoxErr> {
    if let Some(values) = tsdb_dv_reader::dv_resolver(seg, info)? {
        return Ok(Some(values));
    }
    if let Some(values) = columnar_reader::dv_resolver(seg, info)? {
        return Ok(Some(values));
    }
    es94_bloom_dv::dv_resolver(seg, info)
}
pub mod uid;
