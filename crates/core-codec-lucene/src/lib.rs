// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (per-module provenance in each file)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port (java_hash.rs and java_random.rs are original)
//
// M0 spike: read index METADATA written by Lucene 10.5.2 / Elasticsearch 9.6.0:
// segments_N commit, per-segment .si, .fnm field infos, .cfe compound entries.
// Postings/stored-fields/doc-values readers are the next increment.

pub mod array_util;
pub mod automaton;
pub mod bit_mixer;
pub mod classic_query_parser;
pub mod codec_util;
pub mod combined_field;
pub mod covering;
pub mod completion;
pub mod compound;
pub mod doc_values;
pub mod explain;
pub mod dv_updates;
pub mod dv_writer;
pub mod distance_feature;
pub mod expressions;
pub mod feature_field;
pub mod field_infos;
pub mod field_numbers;
pub mod for_util;
pub mod fst;
pub mod geo_encoding;
pub mod global_ordinals_join;
pub mod half_float;
pub mod hdr_histogram;
pub mod impacts;
pub mod index_sort;
pub mod index_writer;
pub mod indexing_chain;
pub mod input;
pub mod intervals;
pub mod java_char;
pub mod java_hash;
pub mod java_random;
pub mod levenshtein;
pub mod knn_join;
pub mod lucene104_codec;
pub mod lucene90_terms;
pub mod lz4;
pub mod break_iterator;
pub mod matches;
pub mod plain_highlight;
pub mod uhighlight;
pub mod uh_terms;
pub mod vector_highlight;
pub mod weight_explain;
pub mod weight_tree;
pub mod similarities;
pub mod scripted_similarity;
pub mod statistics;
pub mod term_collector;
pub mod memory_index;
pub mod more_like_this;
pub mod multi_term;
pub mod ordinal_map;
pub mod packed_ram;
pub mod merge;
pub mod multi_level_skip;
pub mod log_merge_policy;
pub mod merge_policy;
pub mod norms;
pub mod numeric_points;
pub mod points;
pub mod points_writer;
pub mod priority_queue;
pub mod range_field;
mod points_writer_nd;
pub mod output;
pub mod positions;
pub mod postings;
pub mod postings_writer;
pub mod reader;
pub mod reader_calls;
pub mod regexp;
pub mod rewrite;
pub mod search;
pub mod sloppy_phrase;
pub mod sloppy_math;
pub mod fast_math;
pub mod spans;
pub mod spell;
pub mod segment_info;
pub mod simple_query_parser;
pub mod stored_fields;
pub mod string_helper;
pub mod segment_infos;
pub mod segment_writer;
pub mod sorter;
pub mod tdigest;
pub mod terms;
pub mod terms_writer;
pub mod term_vectors;
pub mod unicode_util;
pub mod vectors;
pub mod hnsw;
pub mod hnsw_graph;
pub mod hnsw_merge;
pub mod java_math;
pub mod knn;
pub mod lat_lon_geometry;
pub mod lat_lon_query;
pub mod scalar_quantized;
pub mod vector_util;
pub mod suggest_lookup;

use input::ByteSliceInput;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuceneVersion {
    pub major: i32,
    pub minor: i32,
    pub bugfix: i32,
}

impl LuceneVersion {
    pub fn from_vints(input: &mut ByteSliceInput) -> Result<Self> {
        Ok(Self {
            major: input.read_vint()?,
            minor: input.read_vint()?,
            bugfix: input.read_vint()?,
        })
    }
}

impl std::fmt::Display for LuceneVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.bugfix)
    }
}

#[derive(Debug)]
pub struct CorruptIndex {
    pub position: usize,
    pub message: String,
}

impl CorruptIndex {
    pub fn msg(position: usize, message: impl Into<String>) -> Self {
        Self { position, message: message.into() }
    }
    pub fn eof(position: usize, wanted: usize, len: usize) -> Self {
        Self::msg(position, format!("unexpected EOF: need {wanted} bytes at {position}, file len {len}"))
    }
}

impl std::fmt::Display for CorruptIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "corrupt index at byte {}: {}", self.position, self.message)
    }
}

impl std::error::Error for CorruptIndex {}

pub type Result<T> = std::result::Result<T, CorruptIndex>;

/// Small helper so modules without a direct Output import can vint-encode.
pub fn output_vec() -> output::Output {
    output::Output::new()
}
