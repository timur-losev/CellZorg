// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/vectors/es93/ES93HnswVectorsFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/vectors/AbstractHnswVectorsFormat.java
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
// (hnsw_scorer). Graphs are built for float and byte vectors; the engine
// refuses the vectors of other element types that would need one.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::hnsw::{build_hnsw, should_create_graph, GraphlessField, META_EXTENSION, VECTOR_INDEX_EXTENSION};
use core_codec_lucene::hnsw_graph::{HnswGraphBuilder, OnHeapHnswGraph, DEFAULT_RAND_SEED};
use core_codec_lucene::vectors::FlatVectorField;

use crate::flat_vectors::{build_flat_format_files, RAW_FLOAT_BYTE_FORMAT};
use crate::hnsw_scorer::FlushGraphScorer;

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
    m: i32,
    beam_width: i32,
    graph_threshold: i32,
    max_doc: i32,
) -> Vec<(&'static str, Vec<u8>)> {
    let mut files = build_flat_format_files(seg_id, suffix, field, raw_format, false, on_disk_merge, max_doc);
    let graph = should_create_graph(graph_threshold, field.vectors.len() as i32).then(|| {
        assert_eq!(raw_format, RAW_FLOAT_BYTE_FORMAT, "graphs are built for float and byte vectors only");
        build_flush_graph(field, m, beam_width)
    });
    let entry = GraphlessField {
        number: field.number,
        encoding: field.encoding,
        similarity: field.similarity,
        dims: field.dims,
        count: field.vectors.len() as i32,
        m,
    };
    let (vem, vex) = build_hnsw(seg_id, suffix, std::slice::from_ref(&entry), &mut [graph]);
    files.push((META_EXTENSION, vem));
    files.push((VECTOR_INDEX_EXTENSION, vex));
    files
}

/// The graph a flush builds over a field's vectors: HnswGraphBuilder with
/// the default seed, every ordinal added in order.
pub fn build_flush_graph(field: &FlatVectorField, m: i32, beam_width: i32) -> OnHeapHnswGraph {
    let mut scorer = FlushGraphScorer::new(field.encoding, field.similarity, field.vectors);
    let mut builder = HnswGraphBuilder::new(m as usize, beam_width as usize, DEFAULT_RAND_SEED);
    for node in 0..field.vectors.len() as i32 {
        builder.add_graph_node(node, &mut scorer);
    }
    builder.into_graph()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::hnsw::read_graphless_hnsw;
    use std::collections::HashMap;

    #[test]
    fn writes_flat_files_then_the_graphless_index() {
        let id = [5u8; ID_LENGTH];
        let vectors = vec![(0, vec![1u8, 2, 3]), (2, vec![4u8, 5, 6])];
        let field = FlatVectorField { number: 3, encoding: 0, similarity: 0, dims: 3, vectors: &vectors };
        let files =
            build_hnsw_format_files(&id, "ES93HnswVectorsFormat_0", &field, RAW_FLOAT_BYTE_FORMAT, false, 16, 100, 150, 3);
        let names: Vec<&str> = files.iter().map(|(e, _)| *e).collect();
        assert_eq!(names, ["vemf", "vec", "vfi", "vem", "vex"]);
        let by_ext: HashMap<&str, Vec<u8>> = files.into_iter().collect();
        let entries = read_graphless_hnsw(&by_ext["vem"], &by_ext["vex"], &id, "ES93HnswVectorsFormat_0").unwrap();
        assert_eq!(entries[&3].count, 2);
        assert_eq!(entries[&3].m, 16);
    }
}
