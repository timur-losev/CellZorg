// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsWriter.java
//     (constructor, flush, writeField, writeMeta, finish, shouldCreateGraph)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsReader.java
//     (readFields, FieldEntry: the metadata; OffHeapHnswGraph: the graph;
//     getOffHeapByteSize)
//   lucene/core/src/java/org/apache/lucene/util/hnsw/HnswGraphSearcher.java
//     (expectedVisitedNodes)
//
// The HNSW vector index of a segment: .vem metadata and .vex graph next to
// the flat vectors the format delegates to. A field gets a graph only once
// its vector count makes a graph search cheaper than visiting every vector
// (the format's tiny-segments threshold); below that its metadata records
// no graph levels and the field is searched by scoring every vector. A
// graph (hnsw_graph) is written after it: each level's nodes, each node's
// neighbors as a count and delta-coded group vints, the upper levels'
// node lists in the metadata, and every node's offset in the .vex as a
// DirectMonotonic sequence. A reader decodes the whole graph.

use std::collections::HashMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::doc_values::{load_monotonic_meta, monotonic_get};
use crate::hnsw_graph::{write_graph, write_graph_meta, HnswGraphView, OnHeapHnswGraph};
use crate::input::ByteSliceInput;
use crate::output::Output;
use crate::postings::read_group_vints;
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
    let mut none: Vec<Option<OnHeapHnswGraph>> = fields.iter().map(|_| None).collect();
    build_hnsw(seg_id, suffix, fields, &mut none)
}

/// The .vem and .vex of a flushed segment's vector index, each field with
/// its graph when it has one (Lucene99HnswVectorsWriter.writeField: the
/// graph into the .vex, then the metadata with the graph's levels and
/// offsets; writing sorts each node's neighbors in place).
pub fn build_hnsw(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[GraphlessField],
    graphs: &mut [Option<OnHeapHnswGraph>],
) -> (Vec<u8>, Vec<u8>) {
    let mut meta = Output::new();
    let mut index = Output::new();
    meta.write_index_header(META_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    index.write_index_header(VECTOR_INDEX_CODEC_NAME, VERSION_CURRENT, seg_id, suffix);
    for (f, graph) in fields.iter().zip(graphs.iter_mut()) {
        let offset = index.len();
        let offsets = graph.as_mut().map(|g| write_graph(g, &mut index));
        let length = index.len() - offset;
        meta.write_le_i32(f.number);
        meta.write_le_i32(f.encoding as i32);
        meta.write_le_i32(f.similarity as i32);
        meta.write_vlong(offset);
        meta.write_vlong(length);
        meta.write_vint(f.dims);
        meta.write_le_i32(f.count);
        meta.write_vint(f.m as u32);
        match (graph.as_ref(), offsets) {
            (Some(g), Some(offsets)) => write_graph_meta(g, &offsets, &mut meta, &mut index),
            _ => meta.write_vint(0), // no graph levels
        }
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
    /// vectorIndexLength: the bytes of the field's graph in the .vex
    pub index_length: u64,
}

impl HnswFieldEntry {
    /// Lucene99HnswVectorsReader.getOffHeapByteSize: the flat format's
    /// sizes and the graph's vectorIndexLength in the .vex (0 without a
    /// graph)
    pub fn off_heap_byte_size(&self, flat: crate::vectors::OffHeapSizes) -> crate::vectors::OffHeapSizes {
        let graph = crate::vectors::OffHeapSizes::from([("vex".to_string(), self.index_length as i64)]);
        crate::vectors::merge_off_heap_sizes(flat, graph)
    }
}

/// Lucene99HnswVectorsReader.readFields over a .vem whose fields have no
/// graph (a field with graph levels is refused); the .vex is checked for
/// its header and footer.
pub fn read_graphless_hnsw(vem: &[u8], vex: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<HashMap<i32, HnswFieldEntry>> {
    let fields = read_hnsw(vem, vex, seg_id, suffix)?;
    let mut out = HashMap::new();
    for (number, (entry, graph)) in fields {
        if graph.is_some() {
            return Err(CorruptIndex::msg(0, format!("field {number} has an HNSW graph")));
        }
        out.insert(number, entry);
    }
    Ok(out)
}

/// A field's graph as a segment holds it (OffHeapHnswGraph), decoded:
/// each level's nodes and their neighbors, ascending.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadHnswGraph {
    size: usize,
    m: usize,
    entry_node: i32,
    /// the nodes of each level above 0, ascending (level 0: every node)
    nodes_by_level: Vec<Vec<i32>>,
    /// [level][index of the node on its level]
    neighbors: Vec<Vec<Vec<i32>>>,
}

impl ReadHnswGraph {
    /// The graph a segment would hold for `graph` (its neighbors sorted).
    #[cfg(test)]
    pub(crate) fn from_graph(graph: &crate::hnsw_graph::OnHeapHnswGraph) -> Self {
        let num_levels = graph.num_levels();
        let nodes_by_level: Vec<Vec<i32>> = (0..num_levels).map(|l| graph.nodes_on_level(l)).collect();
        let neighbors = nodes_by_level
            .iter()
            .enumerate()
            .map(|(level, nodes)| {
                nodes
                    .iter()
                    .map(|&n| {
                        let mut ns = graph.neighbors(level, n).nodes().to_vec();
                        ns.sort_unstable();
                        ns.dedup();
                        ns
                    })
                    .collect()
            })
            .collect();
        ReadHnswGraph {
            size: graph.size(),
            m: graph.max_conn(),
            entry_node: graph.entry_node(),
            nodes_by_level: nodes_by_level.into_iter().enumerate().map(|(l, n)| if l == 0 { Vec::new() } else { n }).collect(),
            neighbors,
        }
    }

    /// getNodesOnLevel
    pub fn nodes_on_level(&self, level: usize) -> Vec<i32> {
        if level == 0 {
            (0..self.size as i32).collect()
        } else {
            self.nodes_by_level[level].clone()
        }
    }
}

impl HnswGraphView for ReadHnswGraph {
    fn size(&self) -> usize {
        self.size
    }
    /// HnswGraph.maxNodeId: size() - 1
    fn max_node_id(&self) -> i32 {
        self.size as i32 - 1
    }
    fn max_conn(&self) -> usize {
        self.m
    }
    fn num_levels(&self) -> usize {
        self.neighbors.len()
    }
    fn entry_node(&self) -> i32 {
        self.entry_node
    }
    fn neighbors_of(&self, level: usize, node: i32) -> &[i32] {
        let index = if level == 0 {
            node as usize
        } else {
            self.nodes_by_level[level].binary_search(&node).expect("a node of the level")
        };
        &self.neighbors[level][index]
    }
}

/// Lucene99HnswVectorsReader.readFields: every field's entry and, for a
/// field with graph levels, its graph read from the .vex.
pub fn read_hnsw(
    vem: &[u8],
    vex: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<HashMap<i32, (HnswFieldEntry, Option<ReadHnswGraph>)>> {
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
        let offset = input.read_vlong()? as usize;
        let length = input.read_vlong()? as usize;
        let dims = input.read_vint()? as u32;
        let count = input.read_le_i32()?;
        let m = input.read_vint()? as i32;
        let num_levels = input.read_vint()? as u32;
        let mut nodes_by_level: Vec<Vec<i32>> = vec![Vec::new(); num_levels as usize];
        let mut number_of_offsets: u64 = 0;
        for (level, nodes) in nodes_by_level.iter_mut().enumerate() {
            if level > 0 {
                let n = input.read_vint()? as usize;
                number_of_offsets += n as u64;
                let mut prev = 0;
                for i in 0..n {
                    let v = input.read_vint()?;
                    prev = if i == 0 { v } else { prev + v };
                    nodes.push(prev);
                }
            } else {
                number_of_offsets += count as u64;
            }
        }
        let graph = if number_of_offsets > 0 {
            let offsets_offset = input.read_le_i64()? as usize;
            let block_shift = input.read_vint()? as u32;
            let offsets_meta = load_monotonic_meta(&mut input, number_of_offsets, block_shift)?;
            let offsets_length = input.read_le_i64()? as usize;
            let addresses = vex
                .get(offsets_offset..offsets_offset + offsets_length)
                .ok_or_else(|| CorruptIndex::msg(offsets_offset, "graph offsets past the .vex".to_string()))?;
            let data = vex
                .get(offset..offset + length)
                .ok_or_else(|| CorruptIndex::msg(offset, "graph past the .vex".to_string()))?;
            let mut neighbors = Vec::with_capacity(num_levels as usize);
            let mut base: u64 = 0;
            for (level, nodes) in nodes_by_level.iter().enumerate() {
                let level_size = if level == 0 { count as usize } else { nodes.len() };
                let mut level_neighbors = Vec::with_capacity(level_size);
                for i in 0..level_size {
                    let at = monotonic_get(&offsets_meta, addresses, base + i as u64)? as usize;
                    let mut node_in = ByteSliceInput::new(data);
                    node_in.seek(at)?;
                    let arc_count = node_in.read_vint()? as usize;
                    let mut arcs = vec![0i32; arc_count];
                    read_group_vints(&mut node_in, &mut arcs)?;
                    let mut sum = 0;
                    for a in arcs.iter_mut() {
                        sum += *a;
                        *a = sum;
                    }
                    level_neighbors.push(arcs);
                }
                base += level_size as u64;
                neighbors.push(level_neighbors);
            }
            let entry_node = if num_levels > 1 { nodes_by_level[num_levels as usize - 1][0] } else { 0 };
            Some(ReadHnswGraph { size: count as usize, m: m as usize, entry_node, nodes_by_level, neighbors })
        } else {
            None
        };
        out.insert(number, (HnswFieldEntry { encoding, similarity, dims, count, m, num_levels, index_length: length as u64 }, graph));
    }
    Ok(out)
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
    fn graph_round_trip() {
        use crate::hnsw_graph::{GraphScorer, HnswGraphBuilder, HnswScorer, DEFAULT_RAND_SEED};
        struct Line(usize);
        impl GraphScorer for Line {
            fn score(&mut self, node: i32) -> f32 {
                1.0 / (1.0 + (self.0 as f32 - node as f32).abs())
            }
        }
        impl HnswScorer for Line {
            fn set_scoring_ordinal(&mut self, node: i32) {
                self.0 = node as usize;
            }
        }
        let mut b = HnswGraphBuilder::new(4, 10, DEFAULT_RAND_SEED);
        for n in 0..200 {
            b.add_graph_node(n, &mut Line(0));
        }
        let mut graph = b.into_graph();
        let id = [7u8; ID_LENGTH];
        let fields = [GraphlessField { number: 2, encoding: 1, similarity: 0, dims: 1, count: 200, m: 4 }];
        let mut graphs = vec![Some(graph.clone())];
        let (vem, vex) = build_hnsw(&id, "s", &fields, &mut graphs);
        let read = read_hnsw(&vem, &vex, &id, "s").unwrap();
        let (entry, read_graph) = &read[&2];
        let read_graph = read_graph.as_ref().unwrap();
        assert_eq!(entry.num_levels as usize, graph.num_levels());
        for level in 0..graph.num_levels() {
            for node in graph.nodes_on_level(level) {
                let mut want = graph.neighbors_mut(level, node).nodes().to_vec();
                want.sort_unstable();
                want.dedup();
                assert_eq!(read_graph.neighbors_of(level, node), want.as_slice());
            }
        }
        assert_eq!(read_graph.entry_node(), graph.entry_node());
    }

    #[test]
    fn renumbered_graph_round_trip() {
        use crate::hnsw_graph::{GraphScorer, HnswGraphBuilder, HnswScorer, DEFAULT_RAND_SEED};
        struct Line(usize);
        impl GraphScorer for Line {
            fn score(&mut self, node: i32) -> f32 {
                1.0 / (1.0 + (self.0 as f32 - node as f32).abs())
            }
        }
        impl HnswScorer for Line {
            fn set_scoring_ordinal(&mut self, node: i32) {
                self.0 = node as usize;
            }
        }
        let mut b = HnswGraphBuilder::new(4, 10, DEFAULT_RAND_SEED);
        for n in 0..120 {
            b.add_graph_node(n, &mut Line(0));
        }
        let graph = b.into_graph();
        // a sort that reverses the ordinals
        let old_to_new: Vec<i32> = (0..120).rev().collect();
        let renumbered = graph.renumbered(&old_to_new);
        let id = [7u8; ID_LENGTH];
        let fields = [GraphlessField { number: 1, encoding: 1, similarity: 0, dims: 1, count: 120, m: 4 }];
        let (vem, vex) = build_hnsw(&id, "s", &fields, &mut [Some(renumbered)]);
        let read = read_hnsw(&vem, &vex, &id, "s").unwrap();
        let (entry, read_graph) = &read[&1];
        let read_graph = read_graph.as_ref().unwrap();
        for level in 0..graph.num_levels() {
            for old in graph.nodes_on_level(level) {
                let mut want: Vec<i32> =
                    graph.neighbors(level, old).nodes().iter().map(|&n| old_to_new[n as usize]).collect();
                want.sort_unstable();
                want.dedup();
                assert_eq!(read_graph.neighbors_of(level, old_to_new[old as usize]), want.as_slice());
            }
        }
        // the reader enters at the first node of the top level
        let top = graph.nodes_on_level(graph.num_levels() - 1);
        assert_eq!(read_graph.entry_node(), top.iter().map(|&o| old_to_new[o as usize]).min().unwrap());
        // getOffHeapByteSize: the flat sizes and the graph's bytes
        assert!(entry.index_length > 0);
        let flat = crate::vectors::OffHeapSizes::from([("vec".to_string(), 480)]);
        let sizes = entry.off_heap_byte_size(flat);
        assert_eq!(sizes["vec"], 480);
        assert_eq!(sizes["vex"], entry.index_length as i64);
    }

    #[test]
    fn graphless_round_trip() {
        let id = [7u8; ID_LENGTH];
        let fields = [GraphlessField { number: 4, encoding: 1, similarity: 2, dims: 3, count: 9, m: 16 }];
        let (vem, vex) = build_graphless_hnsw(&id, "ES93HnswVectorsFormat_0", &fields);
        let read = read_graphless_hnsw(&vem, &vex, &id, "ES93HnswVectorsFormat_0").unwrap();
        assert_eq!(read[&4], HnswFieldEntry { encoding: 1, similarity: 2, dims: 3, count: 9, m: 16, num_levels: 0, index_length: 0 });
    }
}
