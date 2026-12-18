// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsWriter.java
//     (constructor, flush, writeField, writeMeta, finish, shouldCreateGraph)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsReader.java
//     (readFields, FieldEntry: the metadata)
//   lucene/core/src/java/org/apache/lucene/util/hnsw/HnswGraphSearcher.java
//     (expectedVisitedNodes)
//
// The HNSW vector index of a segment: .vem metadata and .vex graph next to
// the flat vectors the format delegates to. A field gets a graph only once
// its vector count makes a graph search cheaper than visiting every vector
// (the format's tiny-segments threshold); below that its metadata records
// no graph levels and the field is searched by scoring every vector. Only
// that graph-less form is written here.

use std::collections::HashMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::input::ByteSliceInput;
use crate::output::Output;
use crate::{CorruptIndex, Result};

pub const META_CODEC_NAME: &str = "Lucene99HnswVectorsFormatMeta";
pub const VECTOR_INDEX_CODEC_NAME: &str = "Lucene99HnswVectorsFormatIndex";
pub const META_EXTENSION: &str = "vem";
pub const VECTOR_INDEX_EXTENSION: &str = "vex";
pub const VERSION_START: i32 = 0;
/// VERSION_GROUPVARINT
pub const VERSION_CURRENT: i32 = 1;

/// HnswGraphSearcher.expectedVisitedNodes: (int) (ln(graphSize) * k)
pub fn expected_visited_nodes(k: i32, graph_size: i32) -> i32 {
    ((graph_size as f64).ln() * k as f64) as i32
}

/// Lucene99HnswVectorsWriter.shouldCreateGraph: whether a field of
/// `num_nodes` vectors gets a graph under the tiny-segments threshold `k`
/// (k <= 0: always).
pub fn should_create_graph(k: i32, num_nodes: i32) -> bool {
    if k <= 0 {
        return true;
    }
    let expected = expected_visited_nodes(k, num_nodes);
    num_nodes > expected && expected > 0
}

/// One field of the vector index without a graph.
pub struct GraphlessField {
    pub number: i32,
    pub encoding: u8,
    pub similarity: u8,
    pub dims: u32,
    /// the documents with a vector
    pub count: i32,
    /// the format's maxConn
    pub m: i32,
}

/// The .vem and .vex of a flushed segment's vector index under `suffix`
/// (the per-field format suffix), every field without a graph: the
/// writer's constructor writes both headers, flush writes each field's
/// metadata (the graph offset is where .vex stands, its length 0, no
/// levels), finish the end-of-fields marker and the footers.
pub fn build_graphless_hnsw(seg_id: &[u8; ID_LENGTH], suffix: &str, fields: &[GraphlessField]) -> (Vec<u8>, Vec<u8>) {
    let mut meta = Output::new();
    let mut index = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    index.write_index_header(VECTOR_INDEX_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    for f in fields {
        meta.write_le_i32(f.number);
        meta.write_le_i32(f.encoding as i32);
        meta.write_le_i32(f.similarity as i32);
        meta.write_vlong(index.buf.len() as u64);
        meta.write_vlong(0);
        meta.write_vint(f.dims);
        meta.write_le_i32(f.count);
        meta.write_vint(f.m as u32);
        meta.write_vint(0); // no graph levels
    }
    meta.write_le_i32(-1);
    meta.write_footer();
    index.write_footer();
    (meta.buf, index.buf)
}

/// A field's entry in the vector index metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct HnswFieldEntry {
    pub encoding: u8,
    pub similarity: u8,
    pub dims: u32,
    pub count: i32,
    pub m: i32,
    pub num_levels: u32,
}

/// Lucene99HnswVectorsReader.readFields over a .vem whose fields have no
/// graph (a field with graph levels is refused: reading graphs is not
/// ported); the .vex is checked for its header and footer.
pub fn read_graphless_hnsw(vem: &[u8], vex: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<HashMap<i32, HnswFieldEntry>> {
    let (entries, graph) = read_hnsw_entries(vem, vex, seg_id, suffix)?;
    if let Some(number) = graph {
        return Err(CorruptIndex::msg(0, format!("field {number}: reading HNSW graphs is not supported yet")));
    }
    Ok(entries)
}

/// Lucene99HnswVectorsReader.readFields up to the first field that has a
/// graph, whose levels are not read here: the entries of the fields before
/// it, and that field's number (None when no field has a graph).
pub fn read_hnsw_entries(
    vem: &[u8],
    vex: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<(HashMap<i32, HnswFieldEntry>, Option<i32>)> {
    codec_util::check_footer(vem)?;
    codec_util::check_footer(vex)?;
    let mut idx = ByteSliceInput::new(vex);
    codec_util::check_index_header(&mut idx, VECTOR_INDEX_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut input = ByteSliceInput::new(vem);
    codec_util::check_index_header(&mut input, META_CODEC_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let mut out = HashMap::new();
    loop {
        let number = input.read_le_i32()?;
        if number == -1 {
            break;
        }
        let encoding = input.read_le_i32()? as u8;
        let similarity = input.read_le_i32()? as u8;
        let _offset = input.read_vlong()?;
        let _length = input.read_vlong()?;
        let dims = input.read_vint()? as u32;
        let count = input.read_le_i32()?;
        let m = input.read_vint()? as i32;
        let num_levels = input.read_vint()? as u32;
        if num_levels != 0 {
            return Ok((out, Some(number)));
        }
        out.insert(number, HnswFieldEntry { encoding, similarity, dims, count, m, num_levels });
    }
    Ok((out, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_threshold() {
        // ES's threshold of 150: no graph until ln(n) * 150 < n
        assert!(!should_create_graph(150, 1));
        assert!(!should_create_graph(150, 1042));
        assert!(should_create_graph(150, 1200));
        let first = (1..5000).find(|&n| should_create_graph(150, n)).unwrap();
        assert_eq!(first, 1043);
        assert!(should_create_graph(0, 1));
        assert!(should_create_graph(-1, 1));
    }

    #[test]
    fn graphless_round_trip() {
        let id = [7u8; ID_LENGTH];
        let fields = [GraphlessField { number: 4, encoding: 1, similarity: 2, dims: 3, count: 9, m: 16 }];
        let (vem, vex) = build_graphless_hnsw(&id, "ES93HnswVectorsFormat_0", &fields);
        let read = read_graphless_hnsw(&vem, &vex, &id, "ES93HnswVectorsFormat_0").unwrap();
        assert_eq!(read[&4], HnswFieldEntry { encoding: 1, similarity: 2, dims: 3, count: 9, m: 16, num_levels: 0 });
    }
}
