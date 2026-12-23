// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/util/hnsw/IncrementalHnswGraphMerger.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/MergingHnswGraphBuilder.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/InitializedHnswGraphBuilder.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/UpdateGraphsUtils.java (computeJoinSet)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsWriter.java
//     (buildAndWriteGraph, createGraphMerger)
//
// The HNSW graph of a merged segment, built from the graphs of the merged
// segments as IncrementalHnswGraphMerger builds it on one thread (the
// merger an Elasticsearch release node uses: intra-merge parallelism is
// off unless index.merge.intra_merge_parallelism_enabled is set, and the
// merge scheduler runs intra-merge tasks on the merge thread). The largest
// graph with at most 40% of its vectors deleted is copied into the merged
// ordinals; a copy that lost vectors has the nodes that lost too many
// neighbors relinked and its upper levels refilled. The other graphs
// without deletions join it: a join set of each (computeJoinSet) is
// inserted as new nodes, then each other node with the neighbors it
// already has in the merged graph as level-0 entry points. Vectors of
// readers without a usable graph are inserted last, in ordinal order.
// Without any usable graph the merged graph is built from scratch, as a
// flush builds one.
//
// The scorer is the one the format's merge hands the builder (over the
// merged segment's vectors); every score and every random draw of the
// builder (SplittableRandom seeded 42) shapes the graph as in Lucene.
// One exception: InitializedHnswGraphBuilder.rebalanceGraph promotes
// nodes with an unseeded SplittableRandom, so the graph Lucene merges from
// a largest graph with deletions differs between runs; here that random
// is seeded with the builder's seed (DIVERGENCES D-0079).
//
// JVM artifacts not carried over: the hash sets of entry points and join
// nodes (only membership and the sorted join order are contract), the
// abort check, info stream and RAM accounting.

use std::cmp::Reverse;
use std::collections::HashSet;

use crate::hnsw::ReadHnswGraph;
use crate::hnsw_graph::{
    pop_to_scratch, GraphBuilderKnnCollector, HnswGraphBuilder, HnswGraphView, HnswScorer, NeighborArray, OnHeapHnswGraph,
    SplittableRandom, TernaryLongHeap, DEFAULT_RAND_SEED,
};

/// IncrementalHnswGraphMerger.DELETE_PCT_THRESHOLD
const DELETE_PCT_THRESHOLD: i64 = 40;
/// InitializedHnswGraphBuilder.DISCONNECTED_NODE_FACTOR
const DISCONNECTED_NODE_FACTOR: f64 = 0.85;
/// InitializedHnswGraphBuilder.CUMULATIVE_DEGREE_FLOOR_FACTOR
const CUMULATIVE_DEGREE_FLOOR_FACTOR: f64 = 0.5;

/// One merged segment that holds vectors of the field, as the merger sees
/// it (IncrementalHnswGraphMerger.addReader).
#[derive(Debug, Clone)]
pub struct GraphMergeReader {
    /// the field's graph in that segment; None when its format has none
    /// (not an HnswGraphProvider) or the segment wrote none
    pub graph: Option<ReadHnswGraph>,
    /// each of its vectors' document in the merged segment, by its
    /// ordinals (-1: deleted)
    pub new_docs: Vec<i32>,
}

/// IncrementalHnswGraphMerger.merge: the graph over the merged vectors,
/// whose documents `merged_docs` gives by merged ordinal (ascending).
pub fn merge_graph(
    readers: &[GraphMergeReader],
    merged_docs: &[i32],
    m: usize,
    beam_width: usize,
    scorer: &mut dyn HnswScorer,
) -> OnHeapHnswGraph {
    let max_ord = merged_docs.len();
    // addReader
    let mut graph_readers: Vec<usize> = Vec::new();
    let mut largest: Option<usize> = None;
    let graph_size = |i: usize| readers[i].graph.as_ref().map_or(0, |g| g.size());
    for (i, reader) in readers.iter().enumerate() {
        let size = graph_size(i);
        if size == 0 {
            continue;
        }
        let candidate_vector_count = reader.new_docs.iter().filter(|&&d| d >= 0).count();
        let delete_pct = (size as i64 - candidate_vector_count as i64) * 100 / size as i64;
        if delete_pct <= DELETE_PCT_THRESHOLD && largest.is_none_or(|l| candidate_vector_count > graph_size(l)) {
            largest = Some(i);
        }
        if candidate_vector_count == size {
            graph_readers.push(i);
        }
    }
    // createBuilder
    let Some(largest) = largest else {
        let mut builder = HnswGraphBuilder::new(m, beam_width, DEFAULT_RAND_SEED);
        for node in 0..max_ord as i32 {
            builder.add_graph_node(node, scorer);
        }
        return builder.into_graph();
    };
    if !graph_readers.contains(&largest) {
        graph_readers.insert(0, largest);
    } else {
        // List.sort: stable
        graph_readers.sort_by_key(|&i| Reverse(graph_size(i)));
    }
    let mut initialized: Option<Vec<bool>> =
        if graph_readers.len() == readers.len() { None } else { Some(vec![false; max_ord]) };
    // getNewOrdMapping: a vector's merged ordinal is the rank of its
    // document among the merged vectors' documents
    let ord_maps: Vec<Vec<i32>> = graph_readers
        .iter()
        .map(|&i| {
            let mut map = vec![-1i32; graph_size(i)];
            for (old, &doc) in readers[i].new_docs.iter().enumerate() {
                if doc < 0 || old >= map.len() {
                    continue;
                }
                if let Ok(new) = merged_docs.binary_search(&doc) {
                    map[old] = new as i32;
                    if let Some(init) = initialized.as_mut() {
                        init[new] = true;
                    }
                }
            }
            map
        })
        .collect();
    let graphs: Vec<&ReadHnswGraph> =
        graph_readers.iter().map(|&i| readers[i].graph.as_ref().expect("a reader with a graph")).collect();
    // MergingHnswGraphBuilder.fromGraphs, build
    let initial = init_graph(graphs[0], &ord_maps[0], beam_width, scorer);
    let mut builder = HnswGraphBuilder::with_graph(m, beam_width, DEFAULT_RAND_SEED, initial);
    for (graph, map) in graphs.iter().zip(&ord_maps).skip(1) {
        update_graph(&mut builder, graph, map, scorer);
    }
    if let Some(init) = initialized.take() {
        for node in 0..max_ord {
            if !init[node] {
                builder.add_graph_node(node as i32, scorer);
            }
        }
    }
    builder.into_graph()
}

/// MergingHnswGraphBuilder.updateGraph: one more graph without deletions
/// joins the merged one.
fn update_graph(builder: &mut HnswGraphBuilder, graph: &ReadHnswGraph, ord_map: &[i32], scorer: &mut dyn HnswScorer) {
    let join_set = compute_join_set(graph);
    let mut nodes: Vec<i32> = join_set.iter().copied().collect();
    nodes.sort_unstable();
    for node in nodes {
        builder.add_graph_node(ord_map[node as usize], scorer);
    }
    for u in 0..graph.size() as i32 {
        if join_set.contains(&u) {
            continue;
        }
        let mut eps: Vec<i32> = Vec::new();
        let mut seen: HashSet<i32> = HashSet::new();
        for &v in graph.neighbors_of(0, u) {
            if v < u || join_set.contains(&v) {
                let new_v = ord_map[v as usize];
                if seen.insert(new_v) {
                    eps.push(new_v);
                }
                for &friend in builder.hnsw.neighbors(0, new_v).nodes() {
                    if seen.insert(friend) {
                        eps.push(friend);
                    }
                }
            }
        }
        builder.add_graph_node_with_eps(ord_map[u as usize], &eps, scorer);
    }
}

/// UpdateGraphsUtils.computeJoinSet: a set of nodes that covers the
/// graph's level 0, chosen greedily by gain.
fn compute_join_set(graph: &ReadHnswGraph) -> HashSet<i32> {
    let size = graph.size();
    let k_of = |degree: usize| if degree < 9 { 2 } else { degree.div_ceil(4) as i32 };
    let encode = |gain: i32, v: i32| ((-(gain as i64)) << 32) | (v as u32 as i64);
    let mut heap = TernaryLongHeap::new(size);
    let mut j: HashSet<i32> = HashSet::new();
    let mut stale = vec![false; size];
    let mut counts = vec![0i32; size];
    let mut g_exit: i64 = 0;
    for v in 0..size as i32 {
        let degree = graph.neighbors_of(0, v).len();
        let k = k_of(degree);
        g_exit += k as i64;
        heap.push(encode(k + degree as i32, v));
    }
    let mut g_tot: i64 = 0;
    while g_tot < g_exit && heap.size() > 0 {
        let el = heap.pop();
        let gain = -((el >> 32) as i32);
        let v = (el & 0xFFFF_FFFF) as i32;
        let ns = graph.neighbors_of(0, v);
        let k = k_of(ns.len());
        if stale[v as usize] {
            let mut new_gain = (k - counts[v as usize]).max(0);
            for &u in ns {
                if counts[u as usize] < k && !j.contains(&u) {
                    new_gain += 1;
                }
            }
            if new_gain > 0 {
                heap.push(encode(new_gain, v));
                stale[v as usize] = false;
            }
        } else {
            j.insert(v);
            g_tot += gain as i64;
            let mark_neighbours_stale = counts[v as usize] < k;
            for &u in ns {
                if mark_neighbours_stale {
                    stale[u as usize] = true;
                }
                if counts[u as usize] < k - 1 {
                    for &uu in graph.neighbors_of(0, u) {
                        stale[uu as usize] = true;
                    }
                }
                counts[u as usize] += 1;
            }
        }
    }
    j
}

/// InitializedHnswGraphBuilder.initGraph: `graph` copied into the merged
/// ordinals (`new_ord_map`, -1: deleted), repaired when it lost vectors.
fn init_graph(graph: &ReadHnswGraph, new_ord_map: &[i32], beam_width: usize, scorer: &mut dyn HnswScorer) -> OnHeapHnswGraph {
    let m = graph.max_conn();
    let mut b = HnswGraphBuilder::with_graph(m, beam_width, DEFAULT_RAND_SEED, OnHeapHnswGraph::new(m));
    // copyGraphStructure
    let num_levels = graph.num_levels();
    let mut level_to_nodes: Vec<Vec<i32>> = vec![Vec::new(); num_levels];
    let mut disconnected_by_level: Vec<Vec<i32>> = vec![Vec::new(); num_levels];
    let mut has_deletes = false;
    for level in (0..num_levels).rev() {
        for old_ord in graph.nodes_on_level(level) {
            let new_ord = new_ord_map[old_ord as usize];
            if new_ord == -1 {
                has_deletes = true;
                continue;
            }
            b.hnsw.add_node(level, new_ord);
            level_to_nodes[level].push(new_ord);
            b.hnsw.try_set_new_entry_node(new_ord, level);
            let old_neighbors = graph.neighbors_of(level, old_ord);
            let new_neighbors = b.hnsw.neighbors_mut(level, new_ord);
            for &old_neighbor in old_neighbors {
                let new_neighbor = new_ord_map[old_neighbor as usize];
                if new_neighbor != -1 {
                    new_neighbors.add_out_of_order(new_neighbor, f32::NAN);
                }
            }
            // M on upper levels, 2 * M on level 0
            let max_conn_on_level = new_neighbors.max_size() - 1;
            let size = new_neighbors.size();
            let old_count = old_neighbors.len();
            if (size as f64) < old_count as f64 * DISCONNECTED_NODE_FACTOR
                || (size < old_count && (size as f64) < max_conn_on_level as f64 * CUMULATIVE_DEGREE_FLOOR_FACTOR)
            {
                disconnected_by_level[level].push(new_ord);
            }
        }
    }
    if has_deletes {
        for level in (0..num_levels).rev() {
            fix_disconnected_nodes(&mut b, &disconnected_by_level[level], level, scorer);
        }
        rebalance_graph(&mut b, &mut level_to_nodes, scorer);
    }
    b.into_graph()
}

/// fixDisconnectedNodes: each node that lost too many neighbors searches
/// the level from the neighbors it kept (or from the top, without any)
/// and links to diverse new ones.
fn fix_disconnected_nodes(b: &mut HnswGraphBuilder, nodes: &[i32], level: usize, scorer: &mut dyn HnswScorer) {
    if nodes.is_empty() {
        return;
    }
    let beam_width = b.beam_candidates.k;
    let mut candidates = GraphBuilderKnnCollector::new(beam_width);
    let mut scratch = NeighborArray::new(beam_width, false);
    for &node in nodes {
        scorer.set_scoring_ordinal(node);
        let entry_points = b.hnsw.neighbors(level, node).nodes().to_vec();
        if !entry_points.is_empty() {
            b.graph_searcher.search_level(&mut candidates, scorer, level, &entry_points, &b.hnsw, None);
            pop_to_scratch(&mut candidates, &mut scratch);
            b.add_diverse_neighbors(level, node, &scratch, scorer, true);
        } else {
            add_connections(b, node, level, scorer);
        }
        scratch.clear();
        candidates.clear();
    }
}

/// rebalanceGraph: each upper level refilled towards size / M^level nodes
/// by promoting nodes of the level below with probability 1 / M.
fn rebalance_graph(b: &mut HnswGraphBuilder, level_to_nodes: &mut Vec<Vec<i32>>, scorer: &mut dyn HnswScorer) {
    // Lucene draws from an unseeded SplittableRandom (D-0079)
    let mut random = SplittableRandom::new(DEFAULT_RAND_SEED);
    let size = b.hnsw.size();
    let inv_max_conn = 1.0 / b.m as f64;
    let mut level = 1usize;
    loop {
        let max_nodes_at_level = (size as f64 * inv_max_conn.powf(level as f64)) as i32 as usize;
        if max_nodes_at_level == 0 {
            break;
        }
        let mut current_nodes_at_level = 0;
        if level >= level_to_nodes.len() {
            level_to_nodes.push(Vec::new());
        } else {
            current_nodes_at_level = level_to_nodes[level].len();
        }
        if current_nodes_at_level < max_nodes_at_level {
            let below = level_to_nodes[level - 1].clone();
            for node in below {
                if current_nodes_at_level >= max_nodes_at_level {
                    break;
                }
                if random.next_double() < inv_max_conn && !b.hnsw.node_exists_at_level(level, node) {
                    scorer.set_scoring_ordinal(node);
                    b.hnsw.add_node(level, node);
                    if current_nodes_at_level == 0 {
                        let top = b.hnsw.num_levels() - 1;
                        b.hnsw.try_promote_new_entry_node(node, level, top);
                    } else {
                        add_connections(b, node, level, scorer);
                    }
                    level_to_nodes[level].push(node);
                    current_nodes_at_level += 1;
                }
            }
        }
        level += 1;
    }
}

/// addConnections: the node's neighbors on `target_level` found from the
/// entry node down (each upper level hands on the node its beam pops
/// first, the worst of the beam).
fn add_connections(b: &mut HnswGraphBuilder, node: i32, target_level: usize, scorer: &mut dyn HnswScorer) {
    let beam_width = b.beam_candidates.k;
    let mut candidates = GraphBuilderKnnCollector::new(beam_width);
    let mut eps = vec![b.hnsw.entry_node()];
    let mut level = b.hnsw.num_levels() - 1;
    while level > target_level {
        b.graph_searcher.search_level(&mut candidates, scorer, level, &eps, &b.hnsw, None);
        eps[0] = candidates.pop_node();
        candidates.clear();
        level -= 1;
    }
    b.graph_searcher.search_level(&mut candidates, scorer, target_level, &eps, &b.hnsw, None);
    let mut scratch = NeighborArray::new(beam_width, false);
    pop_to_scratch(&mut candidates, &mut scratch);
    b.add_diverse_neighbors(target_level, node, &scratch, scorer, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hnsw_graph::GraphScorer;

    /// points in the plane, scored 1 / (1 + squared distance)
    struct PlaneScorer {
        points: Vec<(f32, f32)>,
        ord: usize,
    }

    impl GraphScorer for PlaneScorer {
        fn score(&mut self, node: i32) -> f32 {
            let (a, b) = (self.points[self.ord], self.points[node as usize]);
            1.0 / (1.0 + (a.0 - b.0) * (a.0 - b.0) + (a.1 - b.1) * (a.1 - b.1))
        }
    }

    impl HnswScorer for PlaneScorer {
        fn set_scoring_ordinal(&mut self, node: i32) {
            self.ord = node as usize;
        }
    }

    fn plane(n: usize) -> Vec<(f32, f32)> {
        let mut r = SplittableRandom::new(7);
        (0..n).map(|_| ((r.next_double() * 100.0) as f32, (r.next_double() * 100.0) as f32)).collect()
    }

    fn built(points: &[(f32, f32)]) -> OnHeapHnswGraph {
        let mut scorer = PlaneScorer { points: points.to_vec(), ord: 0 };
        let mut b = HnswGraphBuilder::new(4, 20, DEFAULT_RAND_SEED);
        for n in 0..points.len() as i32 {
            b.add_graph_node(n, &mut scorer);
        }
        b.into_graph()
    }

    fn reachable(graph: &OnHeapHnswGraph) -> usize {
        let mut seen = vec![false; graph.size()];
        let mut stack = vec![graph.entry_node()];
        seen[graph.entry_node() as usize] = true;
        while let Some(n) = stack.pop() {
            for &f in graph.neighbors(0, n).nodes() {
                if !std::mem::replace(&mut seen[f as usize], true) {
                    stack.push(f);
                }
            }
        }
        seen.iter().filter(|&&s| s).count()
    }

    #[test]
    fn readers_without_graphs_build_from_scratch() {
        let points = plane(50);
        let readers = vec![GraphMergeReader { graph: None, new_docs: (0..50).collect() }];
        let docs: Vec<i32> = (0..50).collect();
        let mut scorer = PlaneScorer { points: points.clone(), ord: 0 };
        let merged = merge_graph(&readers, &docs, 4, 20, &mut scorer);
        // the same as a flush's graph over the same vectors
        let mut flushed = built(&points);
        let mut a = crate::output::Output::new();
        let mut b = crate::output::Output::new();
        let mut merged = merged;
        crate::hnsw_graph::write_graph(&mut merged, &mut a);
        crate::hnsw_graph::write_graph(&mut flushed, &mut b);
        assert_eq!(a.buf, b.buf);
    }

    #[test]
    fn two_graphs_merge_into_one_connected_graph() {
        let points = plane(120);
        let to_read = |g: &OnHeapHnswGraph| ReadHnswGraph::from_graph(g);
        let first = built(&points[..80]);
        let second = built(&points[80..]);
        let readers = vec![
            GraphMergeReader { graph: Some(to_read(&first)), new_docs: (0..80).collect() },
            GraphMergeReader { graph: Some(to_read(&second)), new_docs: (80..120).collect() },
        ];
        let docs: Vec<i32> = (0..120).collect();
        let mut scorer = PlaneScorer { points: points.clone(), ord: 0 };
        let merged = merge_graph(&readers, &docs, 4, 20, &mut scorer);
        assert_eq!(merged.size(), 120);
        assert_eq!(reachable(&merged), 120);
    }

    #[test]
    fn a_graph_with_deletions_is_repaired() {
        let points = plane(100);
        let graph = built(&points);
        // every third vector deleted
        let mut next = 0;
        let new_docs: Vec<i32> = (0..100)
            .map(|i| {
                if i % 3 == 0 {
                    -1
                } else {
                    next += 1;
                    next - 1
                }
            })
            .collect();
        let live: Vec<(f32, f32)> = (0..100).filter(|i| i % 3 != 0).map(|i| points[i]).collect();
        let readers = vec![GraphMergeReader { graph: Some(ReadHnswGraph::from_graph(&graph)), new_docs }];
        let docs: Vec<i32> = (0..live.len() as i32).collect();
        let mut scorer = PlaneScorer { points: live.clone(), ord: 0 };
        let merged = merge_graph(&readers, &docs, 4, 20, &mut scorer);
        assert_eq!(merged.size(), live.len());
        assert_eq!(reachable(&merged), live.len());
    }
}
