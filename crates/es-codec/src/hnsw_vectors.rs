// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93HnswVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/AbstractHnswVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es94/ES94HnswScalarQuantizedVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93HnswBinaryQuantizedVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93GenericFlatVectorsFormat.java
//     (the bit format's scorer)
//
// The `hnsw` index type of a dense_vector field, and the format of byte and
// bit fields without index_options: ES93HnswVectorsFormat, Lucene's HNSW
// vector index over ES93GenericFlatVectorsFormat (the flat files of
// flat_vectors, under the same suffix). A field below the graph threshold
// gets no graph; above it, the flush builds the field's graph over its
// vectors in ordinal order with the format's maxConn and beam width
// (Lucene99HnswVectorsWriter.FieldWriter: once the threshold is crossed
// the buffered vectors are replayed into the builder, which is the same
// graph), scored as ES93GenericFlatVectorScorer scores buffered vectors
// (hnsw_scorer). The quantized HNSW formats build the same graph: their
// flat writers hand the builder the raw buffered vectors, which their
// scorers pass to the generic one (ES94HnswScalarQuantizedVectorsFormat,
// ES93HnswBinaryQuantizedVectorsFormat); bit vectors score by Hamming
// similarity. A flush with an index sort builds the graph in the order the
// vectors were added and renumbers it into the sorted ordinals
// (Lucene99HnswVectorsWriter.writeSortingField). A merged segment builds
// its graph from the merged segments' graphs (Lucene99HnswVectorsWriter
// mergeOneField, core_codec_lucene::hnsw_merge) with the scores of the
// merged vectors read back (hnsw_scorer::MergeGraphScorer; bfloat16
// vectors read back widened); the quantized formats score their merged
// graph on their quantized vectors (quantized_vectors, bbq_vectors).

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::hnsw::{build_hnsw, should_create_graph, GraphlessField, META_EXTENSION, VECTOR_INDEX_EXTENSION};
use core_codec_lucene::hnsw_graph::{HnswGraphBuilder, OnHeapHnswGraph, DEFAULT_RAND_SEED};
use core_codec_lucene::hnsw_merge::{merge_graph, GraphMergeReader};
use core_codec_lucene::vectors::FlatVectorField;

use crate::flat_vectors::{build_flat_format_files, RAW_BIT_FORMAT};
use crate::hnsw_scorer::{FlushGraphScorer, MergeGraphScorer};

/// ES93HnswVectorsFormat.NAME: the PerFieldKnnVectorsFormat name.
pub const HNSW_FORMAT_NAME: &str = "ES93HnswVectorsFormat";
/// ES93HnswVectorsFormat.HNSW_GRAPH_THRESHOLD: the expected search cost
/// below which a segment gets no graph, when the mapping sets no
/// flat_index_threshold.
pub const HNSW_GRAPH_THRESHOLD: i32 = 150;

/// AbstractHnswVectorsFormat.resolveThreshold: a negative threshold (not
/// set) takes the format's default.
pub fn resolve_threshold(threshold: i32, default_threshold: i32) -> i32 {
    if threshold >= 0 {
        threshold
    } else {
        default_threshold
    }
}

/// A field's HNSW parameters as its format holds them, and, for a flush
/// with an index sort, its vectors' ordinals before the sort by their
/// ordinals after it; for a merge, the merged segments holding its
/// vectors.
pub struct HnswGraphParams<'a> {
    pub m: i32,
    pub beam_width: i32,
    pub threshold: i32,
    pub unsorted_ords: Option<&'a [i32]>,
    pub merge_readers: Option<&'a [GraphMergeReader]>,
}

/// The field's graph in the segment being written, none below the graph
/// threshold: Lucene99HnswVectorsWriter.FieldWriter.getGraph for a flush,
/// mergeOneField's buildAndWriteGraph for a merge.
pub fn field_graph(field: &FlatVectorField, raw_format: &str, params: &HnswGraphParams) -> Option<OnHeapHnswGraph> {
    let count = field.vectors.len() as i32;
    if let Some(readers) = params.merge_readers {
        return (count > 0 && should_create_graph(params.threshold, count))
            .then(|| build_merge_graph(field, raw_format, readers, params.m, params.beam_width));
    }
    should_create_graph(params.threshold, count)
        .then(|| build_flush_graph(field, raw_format, params.unsorted_ords, params.m, params.beam_width))
}

/// The graph a merge builds over a field's merged vectors (in merged
/// ordinal order) from the merged segments' graphs (IncrementalHnswGraphMerger).
pub fn build_merge_graph(
    field: &FlatVectorField,
    raw_format: &str,
    readers: &[GraphMergeReader],
    m: i32,
    beam_width: i32,
) -> OnHeapHnswGraph {
    let mut scorer = if raw_format == RAW_BIT_FORMAT {
        MergeGraphScorer::hamming(field.vectors)
    } else {
        MergeGraphScorer::new(field.encoding, field.similarity, field.dims as usize, field.vectors)
    };
    let docs: Vec<i32> = field.vectors.iter().map(|(d, _)| *d).collect();
    merge_graph(readers, &docs, m as usize, beam_width as usize, &mut scorer)
}

/// One field's files as ES93HnswVectorsFormat writes them for a flushed
/// segment, in creation order: the flat format's .vemf, .vec and .vfi (the
/// flat writer is made first and handed to the HNSW writer), then the HNSW
/// writer's .vem and .vex, with the field's graph when its vector count
/// reaches `graph_threshold`.
#[allow(clippy::too_many_arguments)]
pub fn build_hnsw_format_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    field: &FlatVectorField,
    raw_format: &str,
    on_disk_merge: bool,
    params: &HnswGraphParams,
    max_doc: i32,
) -> Vec<(&'static str, Vec<u8>)> {
    let mut files = build_flat_format_files(seg_id, suffix, field, raw_format, false, on_disk_merge, max_doc);
    let graph = field_graph(field, raw_format, params);
    let entry = GraphlessField {
        number: field.number,
        encoding: field.encoding,
        similarity: field.similarity,
        dims: field.dims,
        count: field.vectors.len() as i32,
        m: params.m,
    };
    let (vem, vex) = build_hnsw(seg_id, suffix, std::slice::from_ref(&entry), &mut [graph]);
    files.push((META_EXTENSION, vem));
    files.push((VECTOR_INDEX_EXTENSION, vex));
    files
}

/// The graph a flush builds over a field's vectors: HnswGraphBuilder with
/// the default seed, every ordinal added in the order the vectors were
/// added; renumbered into the sorted ordinals when `unsorted_ords` gives
/// each sorted ordinal's original one.
pub fn build_flush_graph(
    field: &FlatVectorField,
    raw_format: &str,
    unsorted_ords: Option<&[i32]>,
    m: i32,
    beam_width: i32,
) -> OnHeapHnswGraph {
    let added: Vec<(i32, Vec<u8>)>;
    let vectors = match unsorted_ords {
        Some(new_to_old) => {
            let mut old: Vec<(i32, Vec<u8>)> = vec![(0, Vec::new()); new_to_old.len()];
            for (new, &o) in new_to_old.iter().enumerate() {
                old[o as usize] = field.vectors[new].clone();
            }
            added = old;
            &added[..]
        }
        None => field.vectors,
    };
    let mut scorer = if raw_format == RAW_BIT_FORMAT {
        FlushGraphScorer::hamming(vectors)
    } else {
        FlushGraphScorer::new(field.encoding, field.similarity, vectors)
    };
    let mut builder = HnswGraphBuilder::new(m as usize, beam_width as usize, DEFAULT_RAND_SEED);
    for node in 0..vectors.len() as i32 {
        builder.add_graph_node(node, &mut scorer);
    }
    let graph = builder.into_graph();
    match unsorted_ords {
        Some(new_to_old) => {
            let mut old_to_new = vec![0i32; new_to_old.len()];
            for (new, &o) in new_to_old.iter().enumerate() {
                old_to_new[o as usize] = new as i32;
            }
            graph.renumbered(&old_to_new)
        }
        None => graph,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat_vectors::RAW_FLOAT_BYTE_FORMAT;
    use core_codec_lucene::hnsw::read_graphless_hnsw;
    use std::collections::HashMap;

    #[test]
    fn a_field_at_its_threshold_gets_a_graph() {
        use core_codec_lucene::hnsw_graph::HnswGraphView;
        let id = [5u8; ID_LENGTH];
        let vectors: Vec<(i32, Vec<u8>)> = (0..6).map(|i| (i, vec![i as u8, 2, 3])).collect();
        let field = FlatVectorField { number: 3, encoding: 0, similarity: 0, dims: 3, vectors: &vectors };
        // a threshold of 0 always builds the graph; a sorted flush builds it
        // in the order the vectors were added, then renumbers it
        for unsorted_ords in [None, Some(&[5, 4, 3, 2, 1, 0][..])] {
            let params = HnswGraphParams { m: 4, beam_width: 8, threshold: 0, unsorted_ords, merge_readers: None };
            let files = build_hnsw_format_files(&id, "ES93HnswVectorsFormat_0", &field, RAW_FLOAT_BYTE_FORMAT, false, &params, 6);
            let by_ext: HashMap<&str, Vec<u8>> = files.into_iter().collect();
            let read =
                core_codec_lucene::hnsw::read_hnsw(&by_ext["vem"], &by_ext["vex"], &id, "ES93HnswVectorsFormat_0").unwrap();
            let graph = read[&3].1.as_ref().expect("a graph");
            assert_eq!(graph.size(), 6);
        }
    }

    #[test]
    fn writes_flat_files_then_the_graphless_index() {
        let id = [5u8; ID_LENGTH];
        let vectors = vec![(0, vec![1u8, 2, 3]), (2, vec![4u8, 5, 6])];
        let field = FlatVectorField { number: 3, encoding: 0, similarity: 0, dims: 3, vectors: &vectors };
        let params = HnswGraphParams { m: 16, beam_width: 100, threshold: 150, unsorted_ords: None, merge_readers: None };
        let files =
            build_hnsw_format_files(&id, "ES93HnswVectorsFormat_0", &field, RAW_FLOAT_BYTE_FORMAT, false, &params, 3);
        let names: Vec<&str> = files.iter().map(|(e, _)| *e).collect();
        assert_eq!(names, ["vemf", "vec", "vfi", "vem", "vex"]);
        let by_ext: HashMap<&str, Vec<u8>> = files.into_iter().collect();
        let entries = read_graphless_hnsw(&by_ext["vem"], &by_ext["vex"], &id, "ES93HnswVectorsFormat_0").unwrap();
        assert_eq!(entries[&3].count, 2);
        assert_eq!(entries[&3].m, 16);
    }
}
