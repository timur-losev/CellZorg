// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/util/TernaryLongHeap.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/NeighborQueue.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/NeighborArray.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/OnHeapHnswGraph.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/HnswGraphBuilder.java
//     (addGraphNode, addDiverseNeighbors, selectAndLinkDiverse, diversityCheck,
//     popToScratch, getRandomGraphLevel, GraphBuilderKnnCollector)
//   lucene/core/src/java/org/apache/lucene/util/hnsw/HnswGraphSearcher.java (search,
//     searchLevel, findBestEntryPoint)
//   lucene/core/src/java/org/apache/lucene/util/hnsw/AbstractHnswGraphSearcher.java
//     (search, scoreEntryPoints)
//   lucene/core/src/java/org/apache/lucene/util/hnsw/FilteredHnswGraphSearcher.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/SeededHnswGraphSearcher.java
//   lucene/core/src/java/org/apache/lucene/search/TopKnnCollector.java
//   lucene/core/src/java/org/apache/lucene/search/knn/KnnSearchStrategy.java (Hnsw.useFilteredSearch,
//     nextVectorsBlock)
//   lucene/core/src/java/org/apache/lucene/search/AbstractKnnCollector.java
//   lucene/core/src/java/org/apache/lucene/util/hnsw/RandomVectorScorer.java (bulkScore)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsWriter.java
//     (writeGraph, writeMeta: the graph part; reconstructAndWriteGraph: a
//     sorted flush's renumbering)
//
// The HNSW graph of a flushed segment and the search of a graph, built as Lucene99HnswVectorsWriter
// builds it while documents are added (one builder per field, nodes added
// in ordinal order, levels drawn from a SplittableRandom seeded with
// HnswGraphBuilder's default 42), and its .vex and .vem encoding. The
// graph's shape depends on every score and on the order heaps hand nodes
// back, so the heaps, the neighbor arrays' diversity pruning and the
// search of a level are ported as they are; the scores come from the
// scorer the format gives the builder (`HnswScorer`). A search walks the
// graph the same way, from the entry node down the upper levels to the
// best entry point, then over level 0 (or, when a filter accepts few
// enough vectors, the filtered searcher's two-hop exploration), into a
// collector of the best k.
//
// JVM artifacts not carried over: the HnswLock and atomic entry node of
// concurrent merges (a flush builds on one thread), RAM accounting
// listeners, the frozen flag and info stream, and array growth policies
// (Vec grows; only order and contents are contract).

use crate::numeric_points::float_to_sortable_int;
use crate::output::{direct_monotonic_write, write_group_vints, Output};

/// HnswGraphBuilder.DEFAULT_RAND_SEED (HnswGraphBuilder.randSeed)
pub const DEFAULT_RAND_SEED: i64 = 42;
/// Lucene99HnswVectorsFormat.DIRECT_MONOTONIC_BLOCK_SHIFT
pub const DIRECT_MONOTONIC_BLOCK_SHIFT: u32 = 16;
/// HnswGraphBuilder.MAX_BULK_SCORE_NODES
const MAX_BULK_SCORE_NODES: usize = 8;

/// A query's (or a node's) scores against the graph's vectors
/// (RandomVectorScorer).
pub trait GraphScorer {
    /// score: against `node`'s vector
    fn score(&mut self, node: i32) -> f32;
    /// bulkScore: each node's score into `scores`, the largest returned
    /// (RandomVectorScorer's default scores one by one)
    fn bulk_score(&mut self, nodes: &[i32], scores: &mut [f32]) -> f32 {
        let mut max = f32::NEG_INFINITY;
        for (i, &n) in nodes.iter().enumerate() {
            scores[i] = self.score(n);
            max = java_max(max, scores[i]);
        }
        max
    }
}

/// The scores a graph is built with: one vector (the scoring ordinal)
/// against others (UpdateableRandomVectorScorer).
pub trait HnswScorer: GraphScorer {
    /// setScoringOrdinal
    fn set_scoring_ordinal(&mut self, node: i32);
}

/// What a search reads of a graph (HnswGraph): the built graph, or one
/// read from a segment.
pub trait HnswGraphView {
    /// size(): the nodes of level 0
    fn size(&self) -> usize;
    /// maxNodeId()
    fn max_node_id(&self) -> i32;
    /// maxConn(): M
    fn max_conn(&self) -> usize;
    fn num_levels(&self) -> usize;
    /// entryNode(), -1 in an empty graph
    fn entry_node(&self) -> i32;
    /// seek(level, node) and its neighbors in order
    fn neighbors_of(&self, level: usize, node: i32) -> &[i32];
}

/// What a search fills (KnnCollector): the best nodes, and the count of
/// vectors visited against the limit.
pub trait KnnCollector {
    fn k(&self) -> usize;
    /// collect: whether the node entered the results
    fn collect(&mut self, node: i32, similarity: f32) -> bool;
    fn min_competitive_similarity(&self) -> f32;
    fn visited_count(&self) -> i64;
    fn visit_limit(&self) -> i64;
    fn inc_visited_count(&mut self, count: usize);
    /// earlyTerminated: the visit limit reached
    fn early_terminated(&self) -> bool {
        self.visited_count() >= self.visit_limit()
    }
    /// getSearchStrategy().nextVectorsBlock(): a candidate's neighbors
    /// are done (a patience strategy counts them; others ignore it)
    fn next_vectors_block(&mut self) {}
}

/// Math.max(float, float): NaN wins, then +0.0 over -0.0.
pub fn java_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        return f32::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// java.util.SplittableRandom(seed) as far as nextDouble: the SplitMix64
/// generator its documentation describes (the golden gamma, the mix64
/// finalizer, the top 53 bits of nextLong scaled by 2^-53). Black-box
/// checked against the reference JDK (see the test).
pub struct SplittableRandom {
    seed: u64,
}

impl SplittableRandom {
    const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

    pub fn new(seed: i64) -> Self {
        SplittableRandom { seed: seed as u64 }
    }

    fn mix64(z: u64) -> u64 {
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn next_long(&mut self) -> i64 {
        self.seed = self.seed.wrapping_add(Self::GOLDEN_GAMMA);
        Self::mix64(self.seed) as i64
    }

    pub fn next_double(&mut self) -> f64 {
        ((self.next_long() as u64) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

// ---------------- TernaryLongHeap ----------------

/// TernaryLongHeap: a min-heap of longs with three children per node,
/// 1-based; `insert_with_overflow` keeps at most `initial_capacity`.
#[derive(Clone, Debug)]
pub struct TernaryLongHeap {
    initial_capacity: usize,
    heap: Vec<i64>,
    size: usize,
}

const ARITY: usize = 3;

impl TernaryLongHeap {
    pub fn new(initial_capacity: usize) -> Self {
        assert!(initial_capacity >= 1, "initialCapacity must be > 0");
        TernaryLongHeap { initial_capacity, heap: vec![0; initial_capacity + 1], size: 0 }
    }

    pub fn push(&mut self, element: i64) -> i64 {
        self.size += 1;
        if self.size == self.heap.len() {
            self.heap.resize((self.size * 3 + 1) / 2 + 1, 0);
        }
        self.heap[self.size] = element;
        Self::up_heap(&mut self.heap, self.size);
        self.heap[1]
    }

    pub fn insert_with_overflow(&mut self, value: i64) -> bool {
        if self.size >= self.initial_capacity {
            if value < self.heap[1] {
                return false;
            }
            self.update_top(value);
            return true;
        }
        self.push(value);
        true
    }

    pub fn top(&self) -> i64 {
        self.heap[1]
    }

    pub fn pop(&mut self) -> i64 {
        assert!(self.size > 0, "The heap is empty");
        let result = self.heap[1];
        self.heap[1] = self.heap[self.size];
        self.size -= 1;
        Self::down_heap(&mut self.heap, 1, self.size);
        result
    }

    pub fn update_top(&mut self, value: i64) -> i64 {
        self.heap[1] = value;
        Self::down_heap(&mut self.heap, 1, self.size);
        self.heap[1]
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn clear(&mut self) {
        self.size = 0;
    }

    /// heap[i], 1-based
    pub fn get(&self, i: usize) -> i64 {
        self.heap[i]
    }

    fn up_heap(heap: &mut [i64], mut i: usize) {
        let value = heap[i];
        while i > 1 {
            let parent = ((i - 2) / ARITY) + 1;
            let parent_val = heap[parent];
            if value >= parent_val {
                break;
            }
            heap[i] = parent_val;
            i = parent;
        }
        heap[i] = value;
    }

    fn down_heap(heap: &mut [i64], mut i: usize, size: usize) {
        let value = heap[i];
        loop {
            let first_child = ARITY * (i - 1) + 2;
            if first_child > size {
                break;
            }
            let last_child = (first_child + ARITY - 1).min(size);
            let mut best = first_child;
            let mut best_val = heap[first_child];
            for (c, &v) in heap.iter().enumerate().take(last_child + 1).skip(first_child + 1) {
                if v < best_val {
                    best_val = v;
                    best = c;
                }
            }
            if best_val >= value {
                break;
            }
            heap[i] = best_val;
            i = best;
        }
        heap[i] = value;
    }
}

// ---------------- NeighborQueue ----------------

fn sortable_int_to_float(i: i32) -> f32 {
    f32::from_bits((i ^ ((i >> 31) & 0x7fff_ffff)) as u32)
}

/// NeighborQueue: nodes with scores in a TernaryLongHeap, the score in the
/// high word (sortable) and the complemented node in the low word, so ties
/// order by node; a max-heap negates the encoding.
#[derive(Clone, Debug)]
pub struct NeighborQueue {
    heap: TernaryLongHeap,
    max_heap: bool,
}

impl NeighborQueue {
    pub fn new(initial_size: usize, max_heap: bool) -> Self {
        NeighborQueue { heap: TernaryLongHeap::new(initial_size.max(1)), max_heap }
    }

    fn apply(&self, v: i64) -> i64 {
        if self.max_heap {
            -1 - v
        } else {
            v
        }
    }

    fn encode(&self, node: i32, score: f32) -> i64 {
        self.apply(((float_to_sortable_int(score) as i64) << 32) | (0xFFFF_FFFFi64 & !(node as i64)))
    }

    fn decode_score(&self, v: i64) -> f32 {
        sortable_int_to_float((self.apply(v) >> 32) as i32)
    }

    fn decode_node(&self, v: i64) -> i32 {
        (!self.apply(v)) as i32
    }

    pub fn size(&self) -> usize {
        self.heap.size()
    }

    pub fn add(&mut self, node: i32, score: f32) {
        let e = self.encode(node, score);
        self.heap.push(e);
    }

    pub fn insert_with_overflow(&mut self, node: i32, score: f32) -> bool {
        let e = self.encode(node, score);
        self.heap.insert_with_overflow(e)
    }

    pub fn pop(&mut self) -> i32 {
        let v = self.heap.pop();
        self.decode_node(v)
    }

    /// nodes(): the heap's array order
    pub fn nodes(&self) -> Vec<i32> {
        (0..self.size()).map(|i| self.decode_node(self.heap.get(i + 1))).collect()
    }

    pub fn top_node(&self) -> i32 {
        self.decode_node(self.heap.top())
    }

    pub fn top_score(&self) -> f32 {
        self.decode_score(self.heap.top())
    }

    pub fn clear(&mut self) {
        self.heap.clear();
    }
}

// ---------------- NeighborArray ----------------

/// NeighborArray: a node's neighbors with their scores, kept in score
/// order up to `sorted_node_size` (descending for a graph's arrays); later
/// additions are unsorted until a diversity check sorts them in.
#[derive(Clone, Debug)]
pub struct NeighborArray {
    desc: bool,
    max_size: usize,
    nodes: Vec<i32>,
    scores: Vec<f32>,
    sorted_node_size: usize,
}

impl NeighborArray {
    pub fn new(max_size: usize, desc: bool) -> Self {
        NeighborArray { desc, max_size, nodes: Vec::with_capacity(max_size), scores: Vec::with_capacity(max_size), sorted_node_size: 0 }
    }

    pub fn size(&self) -> usize {
        self.nodes.len()
    }

    pub fn max_size(&self) -> usize {
        self.max_size
    }

    pub fn nodes(&self) -> &[i32] {
        &self.nodes
    }

    pub fn score(&self, i: usize) -> f32 {
        self.scores[i]
    }

    pub fn add_in_order(&mut self, node: i32, score: f32) {
        assert_eq!(self.size(), self.sorted_node_size, "cannot call addInOrder after addOutOfOrder");
        assert!(self.size() < self.max_size, "No growth is allowed");
        self.nodes.push(node);
        self.scores.push(score);
        self.sorted_node_size += 1;
    }

    pub fn add_out_of_order(&mut self, node: i32, score: f32) {
        assert!(self.size() < self.max_size, "No growth is allowed");
        self.nodes.push(node);
        self.scores.push(score);
    }

    /// addAndEnsureDiversity: added; a full array drops its worst
    /// non-diverse neighbor (scored from `node_id`'s point of view)
    pub fn add_and_ensure_diversity(&mut self, new_node: i32, new_score: f32, node_id: i32, scorer: &mut dyn HnswScorer) {
        self.add_out_of_order(new_node, new_score);
        if self.size() < self.max_size {
            return;
        }
        scorer.set_scoring_ordinal(node_id);
        let worst = self.find_worst_non_diverse(scorer);
        self.remove_index(worst);
    }

    /// sort: the unsorted tail inserted into the sorted head; the indexes
    /// they landed at, ascending (None when all was sorted)
    fn sort(&mut self, scorer: &mut dyn HnswScorer) -> Option<Vec<usize>> {
        if self.size() == self.sorted_node_size {
            return None;
        }
        let mut unchecked = vec![0usize; self.size() - self.sorted_node_size];
        let mut count = 0;
        while self.sorted_node_size != self.size() {
            unchecked[count] = self.insert_sorted_internal(scorer);
            for i in 0..count {
                if unchecked[i] >= unchecked[count] {
                    unchecked[i] += 1;
                }
            }
            count += 1;
        }
        unchecked.sort_unstable();
        Some(unchecked)
    }

    fn insert_sorted_internal(&mut self, scorer: &mut dyn HnswScorer) -> usize {
        let at = self.sorted_node_size;
        let tmp_node = self.nodes[at];
        let mut tmp_score = self.scores[at];
        if tmp_score.is_nan() {
            tmp_score = scorer.score(tmp_node);
        }
        let ip = if self.desc {
            self.desc_insertion_point(tmp_score, at)
        } else {
            self.asc_insertion_point(tmp_score, at)
        };
        self.nodes.copy_within(ip..at, ip + 1);
        self.scores.copy_within(ip..at, ip + 1);
        self.nodes[ip] = tmp_node;
        self.scores[ip] = tmp_score;
        self.sorted_node_size += 1;
        ip
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.scores.clear();
        self.sorted_node_size = 0;
    }

    fn remove_last(&mut self) {
        self.nodes.pop();
        self.scores.pop();
        self.sorted_node_size = self.sorted_node_size.min(self.size());
    }

    fn remove_index(&mut self, idx: usize) {
        if idx == self.size() - 1 {
            self.remove_last();
            return;
        }
        self.nodes.remove(idx);
        self.scores.remove(idx);
        if idx < self.sorted_node_size {
            self.sorted_node_size -= 1;
        }
    }

    /// ascSortFindRightMostInsertionPoint: after the last score equal to
    /// the new one, else where it belongs
    fn asc_insertion_point(&self, new_score: f32, bound: usize) -> usize {
        self.scores[..bound].partition_point(|&s| s <= new_score)
    }

    fn desc_insertion_point(&self, new_score: f32, bound: usize) -> usize {
        let (mut start, mut end) = (0i64, bound as i64 - 1);
        while start <= end {
            let mid = (start + end) / 2;
            if self.scores[mid as usize] < new_score {
                end = mid - 1;
            } else {
                start = mid + 1;
            }
        }
        start as usize
    }

    fn find_worst_non_diverse(&mut self, scorer: &mut dyn HnswScorer) -> usize {
        let unchecked = self.sort(scorer).expect("We will always have something unchecked");
        let mut cursor = unchecked.len() as i64 - 1;
        let mut i = self.size() - 1;
        while i > 0 {
            if cursor < 0 {
                break;
            }
            scorer.set_scoring_ordinal(self.nodes[i]);
            if self.is_worst_non_diverse(i, &unchecked, cursor as usize, scorer) {
                return i;
            }
            if i == unchecked[cursor as usize] {
                cursor -= 1;
            }
            i -= 1;
        }
        self.size() - 1
    }

    fn is_worst_non_diverse(&self, candidate: usize, unchecked: &[usize], cursor: usize, scorer: &mut dyn HnswScorer) -> bool {
        let min_accepted = self.scores[candidate];
        if candidate == unchecked[cursor] {
            for i in (0..candidate).rev() {
                if scorer.score(self.nodes[i]) >= min_accepted {
                    return true;
                }
            }
        } else {
            for i in (0..=cursor).rev() {
                if scorer.score(self.nodes[unchecked[i]]) >= min_accepted {
                    return true;
                }
            }
        }
        false
    }

    /// writeGraph sorts each array's nodes in place before encoding them
    pub fn sort_nodes(&mut self) {
        self.nodes.sort_unstable();
    }
}

// ---------------- OnHeapHnswGraph ----------------

/// OnHeapHnswGraph, growable (a flush gives no size): each node's
/// neighbor arrays by level, the entry node and its level.
#[derive(Clone, Debug)]
pub struct OnHeapHnswGraph {
    graph: Vec<Option<Vec<NeighborArray>>>,
    entry_node: i32,
    entry_level: usize,
    size: usize,
    max_node_id: i32,
    /// M + 1
    nsize: usize,
    /// M * 2 + 1
    nsize0: usize,
}

impl OnHeapHnswGraph {
    pub fn new(m: usize) -> Self {
        OnHeapHnswGraph { graph: Vec::new(), entry_node: -1, entry_level: 0, size: 0, max_node_id: -1, nsize: m + 1, nsize0: m * 2 + 1 }
    }

    pub fn neighbors(&self, level: usize, node: i32) -> &NeighborArray {
        &self.graph[node as usize].as_ref().expect("a node of the graph")[level]
    }

    pub fn neighbors_mut(&mut self, level: usize, node: i32) -> &mut NeighborArray {
        &mut self.graph[node as usize].as_mut().expect("a node of the graph")[level]
    }

    /// size(): the nodes of level 0
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn max_node_id(&self) -> i32 {
        self.max_node_id
    }

    pub fn add_node(&mut self, level: usize, node: i32) {
        let n = node as usize;
        if n >= self.graph.len() {
            self.graph.resize(n + 1, None);
        }
        let slot = &mut self.graph[n];
        match slot {
            None => {
                *slot = Some(Vec::new());
                self.size += 1;
            }
            Some(_) => {}
        }
        let levels = slot.as_mut().expect("just set");
        while levels.len() <= level {
            levels.push(NeighborArray::new(0, true));
        }
        levels[level] = NeighborArray::new(if level == 0 { self.nsize0 } else { self.nsize }, true);
        self.max_node_id = self.max_node_id.max(node);
    }

    pub fn num_levels(&self) -> usize {
        self.entry_level + 1
    }

    /// nodeExistAtLevel
    pub fn node_exists_at_level(&self, level: usize, node: i32) -> bool {
        self.graph.get(node as usize).and_then(Option::as_ref).is_some_and(|l| l.len() > level)
    }

    pub fn entry_node(&self) -> i32 {
        self.entry_node
    }

    /// maxConn(): M
    pub fn max_conn(&self) -> usize {
        self.nsize - 1
    }

    pub fn try_set_new_entry_node(&mut self, node: i32, level: usize) -> bool {
        if self.entry_node == -1 {
            self.entry_node = node;
            self.entry_level = level;
            return true;
        }
        false
    }

    pub fn try_promote_new_entry_node(&mut self, node: i32, level: usize, expect_old_level: usize) -> bool {
        if self.entry_level == expect_old_level {
            self.entry_node = node;
            self.entry_level = level;
            return true;
        }
        false
    }

    /// Lucene99HnswVectorsWriter.reconstructAndWriteGraph's renumbering,
    /// for a flush with an index sort: the graph built in the order the
    /// vectors were added, each node and neighbor taking its ordinal in the
    /// sorted segment (`old_to_new`). Writing it sorts each node's
    /// neighbors and each upper level's nodes, as the reconstruction does;
    /// the neighbors keep their scores, which no writer reads.
    pub fn renumbered(&self, old_to_new: &[i32]) -> OnHeapHnswGraph {
        let mut graph: Vec<Option<Vec<NeighborArray>>> = vec![None; self.graph.len()];
        for (old, levels) in self.graph.iter().enumerate() {
            let Some(levels) = levels else { continue };
            let levels = levels
                .iter()
                .map(|a| {
                    let mut a = a.clone();
                    for n in a.nodes.iter_mut() {
                        *n = old_to_new[*n as usize];
                    }
                    a
                })
                .collect();
            graph[old_to_new[old] as usize] = Some(levels);
        }
        OnHeapHnswGraph {
            graph,
            entry_node: if self.entry_node < 0 { self.entry_node } else { old_to_new[self.entry_node as usize] },
            entry_level: self.entry_level,
            size: self.size,
            // a permutation of the ordinals
            max_node_id: self.max_node_id,
            nsize: self.nsize,
            nsize0: self.nsize0,
        }
    }

    /// getNodesOnLevel (and getSortedNodes): every node on level 0, the
    /// nodes reaching a higher level in node order
    pub fn nodes_on_level(&self, level: usize) -> Vec<i32> {
        if level == 0 {
            return (0..self.size as i32).collect();
        }
        self.graph
            .iter()
            .enumerate()
            .filter(|(_, l)| l.as_ref().is_some_and(|l| l.len() > level))
            .map(|(n, _)| n as i32)
            .collect()
    }
}

impl HnswGraphView for OnHeapHnswGraph {
    fn size(&self) -> usize {
        self.size
    }
    fn max_node_id(&self) -> i32 {
        self.max_node_id
    }
    fn max_conn(&self) -> usize {
        self.nsize - 1
    }
    fn num_levels(&self) -> usize {
        self.entry_level + 1
    }
    fn entry_node(&self) -> i32 {
        self.entry_node
    }
    fn neighbors_of(&self, level: usize, node: i32) -> &[i32] {
        self.neighbors(level, node).nodes()
    }
}

// ---------------- searching ----------------

/// HnswGraphBuilder.GraphBuilderKnnCollector: the best `k` nodes found.
pub struct GraphBuilderKnnCollector {
    queue: NeighborQueue,
    pub(crate) k: usize,
    visited: i64,
}

impl GraphBuilderKnnCollector {
    pub fn new(k: usize) -> Self {
        GraphBuilderKnnCollector { queue: NeighborQueue::new(k, false), k, visited: 0 }
    }

    pub fn size(&self) -> usize {
        self.queue.size()
    }

    pub fn pop_node(&mut self) -> i32 {
        self.queue.pop()
    }

    pub fn pop_until_nearest_k_nodes(&mut self) -> Vec<i32> {
        while self.size() > self.k {
            self.queue.pop();
        }
        self.queue.nodes()
    }

    fn minimum_score(&self) -> f32 {
        self.queue.top_score()
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.visited = 0;
    }
}

impl KnnCollector for GraphBuilderKnnCollector {
    fn k(&self) -> usize {
        self.k
    }
    fn collect(&mut self, node: i32, similarity: f32) -> bool {
        self.queue.insert_with_overflow(node, similarity)
    }
    fn min_competitive_similarity(&self) -> f32 {
        if self.queue.size() >= self.k {
            self.queue.top_score()
        } else {
            f32::NEG_INFINITY
        }
    }
    fn visited_count(&self) -> i64 {
        self.visited
    }
    fn visit_limit(&self) -> i64 {
        i32::MAX as i64
    }
    fn inc_visited_count(&mut self, count: usize) {
        self.visited += count as i64;
    }
}

/// TopKnnCollector behind OrdinalTranslatedKnnCollector: the best k
/// documents of a segment's search (ordinals translated to documents as
/// they are collected, so ties order by document), up to a visit limit.
pub struct TopKnnCollector<'a> {
    queue: NeighborQueue,
    k: usize,
    visit_limit: i64,
    visited: i64,
    ord_to_doc: &'a dyn Fn(i32) -> i32,
}

impl<'a> TopKnnCollector<'a> {
    pub fn new(k: usize, visit_limit: i64, ord_to_doc: &'a dyn Fn(i32) -> i32) -> Self {
        TopKnnCollector { queue: NeighborQueue::new(k, false), k, visit_limit, visited: 0, ord_to_doc }
    }

    /// topDocs: (doc, score), best first; whether the visit limit cut the
    /// search short (relation GREATER_THAN_OR_EQUAL_TO); the visited count
    pub fn top_docs(mut self) -> (Vec<(i32, f32)>, bool, i64) {
        let early = self.early_terminated();
        let n = self.queue.size();
        let mut out = vec![(0, 0.0); n];
        for i in 1..=n {
            out[n - i] = (self.queue.top_node(), self.queue.top_score());
            self.queue.pop();
        }
        (out, early, self.visited)
    }
}

impl KnnCollector for TopKnnCollector<'_> {
    fn k(&self) -> usize {
        self.k
    }
    fn collect(&mut self, node: i32, similarity: f32) -> bool {
        let doc = (self.ord_to_doc)(node);
        self.queue.insert_with_overflow(doc, similarity)
    }
    fn min_competitive_similarity(&self) -> f32 {
        if self.queue.size() >= self.k {
            self.queue.top_score()
        } else {
            f32::NEG_INFINITY
        }
    }
    fn visited_count(&self) -> i64 {
        self.visited
    }
    fn visit_limit(&self) -> i64 {
        self.visit_limit
    }
    fn inc_visited_count(&mut self, count: usize) {
        self.visited += count as i64;
    }
}

/// Math.nextUp(float)
fn next_up(f: f32) -> f32 {
    if f.is_nan() || f == f32::INFINITY {
        return f;
    }
    if f == 0.0 {
        return f32::from_bits(1);
    }
    let bits = f.to_bits();
    f32::from_bits(if f > 0.0 { bits + 1 } else { bits - 1 })
}

/// HnswGraphSearcher over an on-heap graph: the candidates (a max-heap of
/// beamWidth), the visited nodes and the bulk scoring scratch.
pub struct HnswGraphSearcher {
    candidates: NeighborQueue,
    visited: Vec<bool>,
    bulk_nodes: Vec<i32>,
    bulk_scores: Vec<f32>,
}

impl HnswGraphSearcher {
    pub fn new(beam_width: usize) -> Self {
        HnswGraphSearcher { candidates: NeighborQueue::new(beam_width, true), visited: Vec::new(), bulk_nodes: Vec::new(), bulk_scores: Vec::new() }
    }

    fn prepare_scratch_state(&mut self, capacity: usize, bulk_score_size: usize) {
        self.candidates.clear();
        self.visited.clear();
        self.visited.resize(capacity, false);
        if self.bulk_nodes.len() < bulk_score_size {
            self.bulk_nodes = vec![0; bulk_score_size];
            self.bulk_scores = vec![0.0; bulk_score_size];
        }
    }

    /// searchLevel: from the entry points, the best nodes of one level
    /// into `results`; only accepted nodes are collected (all are walked)
    pub fn search_level(
        &mut self,
        results: &mut dyn KnnCollector,
        scorer: &mut dyn GraphScorer,
        level: usize,
        eps: &[i32],
        graph: &dyn HnswGraphView,
        accept: Option<&dyn Fn(i32) -> bool>,
    ) {
        let size = (graph.max_node_id() + 1) as usize;
        self.prepare_scratch_state(size, graph.max_conn() * 2);
        if results.early_terminated() {
            return;
        }
        score_entry_points(results, scorer, &mut self.visited, eps, accept, &mut self.candidates);
        if results.early_terminated() {
            return;
        }
        let accepted = |n: i32| accept.is_none_or(|a| a(n));
        let mut min_accepted = next_up(results.min_competitive_similarity());
        let mut should_explore_min_sim = true;
        while self.candidates.size() > 0 && !results.early_terminated() {
            let top_similarity = self.candidates.top_score();
            if top_similarity < min_accepted {
                if should_explore_min_sim && next_up(top_similarity) == min_accepted {
                    should_explore_min_sim = false;
                } else {
                    break;
                }
            }
            let top_node = self.candidates.pop();
            let mut num_nodes = 0;
            for &friend in graph.neighbors_of(level, top_node) {
                if std::mem::replace(&mut self.visited[friend as usize], true) {
                    continue;
                }
                if results.early_terminated() {
                    break;
                }
                self.bulk_nodes[num_nodes] = friend;
                num_nodes += 1;
            }
            num_nodes = num_nodes.min((results.visit_limit() - results.visited_count()).max(0) as usize);
            results.inc_visited_count(num_nodes);
            if num_nodes > 0
                && scorer.bulk_score(&self.bulk_nodes[..num_nodes], &mut self.bulk_scores[..num_nodes])
                    > results.min_competitive_similarity()
            {
                for i in 0..num_nodes {
                    let node = self.bulk_nodes[i];
                    let score = self.bulk_scores[i];
                    if score >= min_accepted {
                        self.candidates.add(node, score);
                        if accepted(node) && results.collect(node, score) {
                            let old = min_accepted;
                            min_accepted = next_up(results.min_competitive_similarity());
                            if min_accepted > old {
                                should_explore_min_sim = true;
                            }
                        }
                    }
                }
            }
            results.next_vectors_block();
        }
    }

    /// findBestEntryPoint: greedy descent from the entry node through the
    /// upper levels; UNK_EP (-1) when the visit limit ran out
    fn find_best_entry_point(&mut self, scorer: &mut dyn GraphScorer, graph: &dyn HnswGraphView, collector: &mut dyn KnnCollector) -> i32 {
        let mut current_ep = graph.entry_node();
        if current_ep == -1 || graph.num_levels() == 1 {
            return current_ep;
        }
        let size = (graph.max_node_id() + 1) as usize;
        self.prepare_scratch_state(size, graph.max_conn() * 2);
        let mut current_score = scorer.score(current_ep);
        collector.inc_visited_count(1);
        for level in (1..graph.num_levels()).rev() {
            let mut found_better = true;
            self.visited[current_ep as usize] = true;
            while found_better {
                found_better = false;
                let mut num_nodes = 0;
                for &friend in graph.neighbors_of(level, current_ep) {
                    if std::mem::replace(&mut self.visited[friend as usize], true) {
                        continue;
                    }
                    if collector.early_terminated() {
                        return UNK_EP;
                    }
                    self.bulk_nodes[num_nodes] = friend;
                    num_nodes += 1;
                }
                let max_score = if num_nodes > 0 {
                    scorer.bulk_score(&self.bulk_nodes[..num_nodes], &mut self.bulk_scores[..num_nodes])
                } else {
                    f32::NEG_INFINITY
                };
                collector.inc_visited_count(num_nodes);
                if max_score > current_score {
                    for i in 0..num_nodes {
                        let score = self.bulk_scores[i];
                        if score > current_score {
                            current_score = score;
                            current_ep = self.bulk_nodes[i];
                            found_better = true;
                        }
                    }
                }
            }
        }
        if collector.early_terminated() {
            UNK_EP
        } else {
            current_ep
        }
    }
}

/// AbstractHnswGraphSearcher.UNK_EP
const UNK_EP: i32 = -1;

/// scoreEntryPoints: the entry points scored together, visited, made
/// candidates, and collected when accepted
fn score_entry_points(
    results: &mut dyn KnnCollector,
    scorer: &mut dyn GraphScorer,
    visited: &mut [bool],
    eps: &[i32],
    accept: Option<&dyn Fn(i32) -> bool>,
    candidates: &mut NeighborQueue,
) {
    let mut scores = vec![0f32; eps.len()];
    scorer.bulk_score(eps, &mut scores);
    results.inc_visited_count(eps.len());
    for (i, &ep) in eps.iter().enumerate() {
        visited[ep as usize] = true;
        candidates.add(ep, scores[i]);
        if accept.is_none_or(|a| a(ep)) {
            results.collect(ep, scores[i]);
        }
    }
}

/// FilteredHnswGraphSearcher.EXPANDED_EXPLORATION_LAMBDA
const EXPANDED_EXPLORATION_LAMBDA: f32 = 0.10;

/// FilteredHnswGraphSearcher's level-0 search: the accepted neighbors
/// of each candidate are scored, and when too many of them are filtered
/// out, accepted neighbors of the rejected ones too, up to a budget that
/// grows as the filter narrows.
struct FilteredSearch {
    max_exploration_multiplier: usize,
    min_to_score: usize,
}

/// Math.min(float, float): NaN wins
fn java_min(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a <= b {
        a
    } else {
        b
    }
}

impl FilteredSearch {
    fn new(filter_size: usize, graph: &dyn HnswGraphView) -> Self {
        let filter_ratio = filter_size as f32 / graph.size() as f32;
        let max_conn = graph.max_conn() as f64;
        let max_exploration_multiplier = ((1.0 / filter_ratio) as f64).min(max_conn / 2.0).round() as usize;
        let min_to_score = (1.0 / filter_ratio as f64 - 2.0 * max_conn).max(0.0).min(max_conn).round() as usize;
        FilteredSearch { max_exploration_multiplier, min_to_score }
    }

    #[allow(clippy::too_many_arguments)]
    fn search_level(
        &self,
        searcher: &mut HnswGraphSearcher,
        results: &mut dyn KnnCollector,
        scorer: &mut dyn GraphScorer,
        eps: &[i32],
        graph: &dyn HnswGraphView,
        accept: &dyn Fn(i32) -> bool,
    ) {
        let size = (graph.max_node_id() + 1) as usize;
        searcher.candidates.clear();
        searcher.visited.clear();
        searcher.visited.resize(size, false);
        if results.early_terminated() {
            return;
        }
        score_entry_points(results, scorer, &mut searcher.visited, eps, Some(accept), &mut searcher.candidates);
        if results.early_terminated() {
            return;
        }
        let capacity = graph.max_conn() * 2 * self.max_exploration_multiplier;
        let mut to_score: Vec<i32> = Vec::with_capacity(capacity);
        // toExplore: polled from `explore_upto`
        let mut to_explore: Vec<i32> = Vec::with_capacity(capacity);
        let mut min_accepted = next_up(results.min_competitive_similarity());
        while searcher.candidates.size() > 0 && !results.early_terminated() {
            let top_similarity = searcher.candidates.top_score();
            if min_accepted > top_similarity {
                break;
            }
            let top_node = searcher.candidates.pop();
            let neighbors = graph.neighbors_of(0, top_node);
            let neighbor_count = neighbors.len();
            to_score.clear();
            to_explore.clear();
            let mut explore_upto = 0usize;
            for &friend in neighbors {
                if to_score.len() == capacity {
                    break;
                }
                if std::mem::replace(&mut searcher.visited[friend as usize], true) {
                    continue;
                }
                if accept(friend) {
                    to_score.push(friend);
                } else {
                    assert!(to_explore.len() < capacity, "Initial capacity should remain unchanged");
                    to_explore.push(friend);
                }
            }
            let filtered_amount = to_explore.len() as f32 / neighbor_count as f32;
            let max_to_score_count = (neighbor_count as f32
                * java_min(self.max_exploration_multiplier as f32, 1.0 / (1.0 - filtered_amount)))
                as i32 as usize;
            let max_additional_to_explore_count = capacity as i64 - 1;
            let mut total_explored = (to_score.len() + to_explore.len()) as i64;
            if to_score.len() < max_to_score_count && filtered_amount > EXPANDED_EXPLORATION_LAMBDA {
                loop {
                    if explore_upto == to_explore.len() {
                        break;
                    }
                    let explore_friend = to_explore[explore_upto];
                    explore_upto += 1;
                    if !(total_explored < max_additional_to_explore_count && to_score.len() < max_to_score_count) {
                        break;
                    }
                    for &fof in graph.neighbors_of(0, explore_friend) {
                        if to_score.len() >= max_to_score_count {
                            break;
                        }
                        if std::mem::replace(&mut searcher.visited[fof as usize], true) {
                            continue;
                        }
                        total_explored += 1;
                        if accept(fof) {
                            assert!(to_score.len() < capacity, "Initial capacity should remain unchanged");
                            to_score.push(fof);
                        } else if total_explored < max_additional_to_explore_count && to_score.len() < self.min_to_score {
                            assert!(to_explore.len() < capacity, "Initial capacity should remain unchanged");
                            to_explore.push(fof);
                        }
                    }
                }
            }
            let mut scores = vec![0f32; to_score.len()];
            let max_score =
                if !to_score.is_empty() { scorer.bulk_score(&to_score, &mut scores) } else { f32::NEG_INFINITY };
            results.inc_visited_count(to_score.len());
            if max_score > min_accepted {
                for (i, &ord) in to_score.iter().enumerate() {
                    let friend_similarity = scores[i];
                    if friend_similarity > min_accepted {
                        searcher.candidates.add(ord, friend_similarity);
                        if results.collect(ord, friend_similarity) {
                            min_accepted = next_up(results.min_competitive_similarity());
                        }
                    }
                }
            }
            results.next_vectors_block();
        }
    }
}

/// HnswGraphSearcher.search with KnnSearchStrategy.Hnsw (or Seeded
/// around it): the best `results.k()` accepted nodes. `filtered_doc_count`
/// is the accepted share's size (the accepted documents' cost, at most the
/// graph's size); below `filtered_search_threshold` percent of the graph
/// the filtered searcher walks level 0. `seeds`, when given, replace the
/// descent through the upper levels as level 0's entry points.
pub fn search_graph(
    scorer: &mut dyn GraphScorer,
    results: &mut dyn KnnCollector,
    graph: &dyn HnswGraphView,
    accept: Option<&dyn Fn(i32) -> bool>,
    filtered_doc_count: usize,
    filtered_search_threshold: i32,
    seeds: Option<&[i32]>,
) {
    let filtered = match accept {
        Some(a)
            if filtered_doc_count > 0
                && (filtered_doc_count as f32 / graph.size() as f32) * 100.0 < filtered_search_threshold as f32 =>
        {
            assert!(filtered_doc_count < graph.max_node_id() as usize + 1, "filterSize must be > 0 and < graph size");
            Some((FilteredSearch::new(filtered_doc_count, graph), a))
        }
        _ => None,
    };
    let mut searcher = HnswGraphSearcher::new(results.k());
    let eps: Vec<i32> = match seeds {
        Some(s) if !s.is_empty() => s.to_vec(),
        _ => vec![searcher.find_best_entry_point(scorer, graph, results)],
    };
    if eps[0] == UNK_EP {
        return;
    }
    match filtered {
        Some((f, a)) => f.search_level(&mut searcher, results, scorer, &eps, graph, a),
        None => searcher.search_level(results, scorer, 0, &eps, graph, accept),
    }
}

// ---------------- building ----------------

/// HnswGraphBuilder for a flush: nodes added one by one in ordinal order.
pub struct HnswGraphBuilder {
    pub(crate) m: usize,
    ml: f64,
    random: SplittableRandom,
    pub(crate) graph_searcher: HnswGraphSearcher,
    entry_candidates: GraphBuilderKnnCollector,
    pub(crate) beam_candidates: GraphBuilderKnnCollector,
    /// the level-0 search from given entry points (min(beamWidth / 2, M * 3))
    beam_candidates0: GraphBuilderKnnCollector,
    pub(crate) hnsw: OnHeapHnswGraph,
}

impl HnswGraphBuilder {
    pub fn new(m: usize, beam_width: usize, seed: i64) -> Self {
        Self::with_graph(m, beam_width, seed, OnHeapHnswGraph::new(m))
    }

    /// A builder that adds nodes to a graph built (or initialized) before.
    pub fn with_graph(m: usize, beam_width: usize, seed: i64, hnsw: OnHeapHnswGraph) -> Self {
        assert!(m > 0, "M (max connections) must be positive");
        assert!(beam_width > 0, "beamWidth must be positive");
        HnswGraphBuilder {
            m,
            ml: if m == 1 { 1.0 } else { 1.0 / (m as f64).ln() },
            random: SplittableRandom::new(seed),
            graph_searcher: HnswGraphSearcher::new(beam_width),
            entry_candidates: GraphBuilderKnnCollector::new(1),
            beam_candidates: GraphBuilderKnnCollector::new(beam_width),
            beam_candidates0: GraphBuilderKnnCollector::new((beam_width / 2).min(m * 3)),
            hnsw,
        }
    }

    pub fn graph(&self) -> &OnHeapHnswGraph {
        &self.hnsw
    }

    pub fn into_graph(self) -> OnHeapHnswGraph {
        self.hnsw
    }

    fn random_graph_level(&mut self) -> usize {
        let mut r;
        loop {
            r = self.random.next_double();
            if r != 0.0 {
                break;
            }
        }
        (-r.ln() * self.ml) as i32 as usize
    }

    /// addGraphNode
    pub fn add_graph_node(&mut self, node: i32, scorer: &mut dyn HnswScorer) {
        scorer.set_scoring_ordinal(node);
        self.add_graph_node_internal(node, scorer, None);
    }

    /// addGraphNode(node, eps0): level 0 searched from the given entry
    /// points (in any order: the search's queues order nodes by score,
    /// then node) with the smaller beam
    pub fn add_graph_node_with_eps(&mut self, node: i32, eps0: &[i32], scorer: &mut dyn HnswScorer) {
        scorer.set_scoring_ordinal(node);
        self.add_graph_node_internal(node, scorer, Some(eps0));
    }

    fn add_graph_node_internal(&mut self, node: i32, scorer: &mut dyn HnswScorer, eps0: Option<&[i32]>) {
        let node_level = self.random_graph_level();
        for level in (0..=node_level).rev() {
            self.hnsw.add_node(level, node);
        }
        if self.hnsw.try_set_new_entry_node(node, node_level) {
            return;
        }
        let mut lowest_unset_level = 0usize;
        loop {
            let cur_max_level = self.hnsw.num_levels() - 1;
            let mut eps = vec![self.hnsw.entry_node()];
            let mut level = cur_max_level;
            while level > node_level {
                self.entry_candidates.clear();
                self.graph_searcher.search_level(&mut self.entry_candidates, scorer, level, &eps, &self.hnsw, None);
                eps[0] = self.entry_candidates.pop_node();
                level -= 1;
            }
            let n = node_level.min(cur_max_level) + 1 - lowest_unset_level;
            let mut scratch: Vec<NeighborArray> = Vec::with_capacity(n);
            for i in (0..n).rev() {
                let level = i + lowest_unset_level;
                self.beam_candidates.clear();
                // the beam collector is cleared; the level-0 one is left
                // empty by its last popToScratch
                let candidates = match eps0 {
                    Some(e) if level == 0 && !e.is_empty() => {
                        eps = e.to_vec();
                        &mut self.beam_candidates0
                    }
                    _ => &mut self.beam_candidates,
                };
                self.graph_searcher.search_level(candidates, scorer, level, &eps, &self.hnsw, None);
                eps = candidates.pop_until_nearest_k_nodes();
                let mut s = NeighborArray::new(candidates.k.max(self.m + 1), false);
                pop_to_scratch(candidates, &mut s);
                scratch.push(s);
            }
            // filled from the top level down
            scratch.reverse();
            for (i, s) in scratch.iter().enumerate() {
                self.add_diverse_neighbors(i + lowest_unset_level, node, s, scorer, false);
            }
            lowest_unset_level += n;
            if lowest_unset_level == node_level + 1 {
                return;
            }
            if self.hnsw.try_promote_new_entry_node(node, node_level, cur_max_level) {
                return;
            }
            panic!("We're not able to promote node {node} at level {node_level} as entry node");
        }
    }

    /// addDiverseNeighbors; `is_link_repair`: the node keeps the neighbors
    /// it has, new ones are added out of order, and a neighbor that links
    /// to the node already is not linked again (InitializedHnswGraphBuilder)
    pub(crate) fn add_diverse_neighbors(
        &mut self,
        level: usize,
        node: i32,
        candidates: &NeighborArray,
        scorer: &mut dyn HnswScorer,
        is_link_repair: bool,
    ) {
        let max_conn_on_level = if level == 0 { self.m * 2 } else { self.m };
        let mask = self.select_and_link_diverse(level, node, candidates, max_conn_on_level, scorer, is_link_repair);
        for i in 0..candidates.size() {
            if !mask[i] {
                continue;
            }
            let nbr = candidates.nodes()[i];
            let nbrs_of_nbr = self.hnsw.neighbors_mut(level, nbr);
            // updateNeighbor
            if is_link_repair && nbrs_of_nbr.nodes().contains(&node) {
                continue;
            }
            nbrs_of_nbr.add_and_ensure_diversity(node, candidates.score(i), nbr, scorer);
        }
    }

    fn select_and_link_diverse(
        &mut self,
        level: usize,
        node: i32,
        candidates: &NeighborArray,
        max_conn_on_level: usize,
        scorer: &mut dyn HnswScorer,
        is_link_repair: bool,
    ) -> Vec<bool> {
        let mut mask = vec![false; candidates.size()];
        let mut neighbors = std::mem::replace(self.hnsw.neighbors_mut(level, node), NeighborArray::new(0, true));
        let mut i = candidates.size() as i64 - 1;
        while neighbors.size() < max_conn_on_level && i >= 0 {
            let c_node = candidates.nodes()[i as usize];
            if node != c_node {
                let c_score = candidates.score(i as usize);
                scorer.set_scoring_ordinal(c_node);
                if diversity_check(c_score, &neighbors, scorer) {
                    mask[i as usize] = true;
                    if is_link_repair {
                        neighbors.add_out_of_order(c_node, c_score);
                    } else {
                        neighbors.add_in_order(c_node, c_score);
                    }
                }
            }
            i -= 1;
        }
        *self.hnsw.neighbors_mut(level, node) = neighbors;
        mask
    }
}

/// popToScratch: the collector's nodes, worst first
pub(crate) fn pop_to_scratch(candidates: &mut GraphBuilderKnnCollector, scratch: &mut NeighborArray) {
    scratch.clear();
    let count = candidates.size();
    for _ in 0..count {
        let max_similarity = candidates.minimum_score();
        let node = candidates.pop_node();
        scratch.add_in_order(node, max_similarity);
    }
}

/// diversityCheck: a candidate is diverse when it is closer to the node
/// than to every neighbor already kept (scored in bulk chunks)
fn diversity_check(score: f32, neighbors: &NeighborArray, scorer: &mut dyn HnswScorer) -> bool {
    let size = neighbors.size();
    let chunk = ((size + 1) / 2).min(MAX_BULK_SCORE_NODES);
    let mut scores = [0f32; MAX_BULK_SCORE_NODES];
    let mut scored = 0;
    while scored < size {
        let n = chunk.min(size - scored);
        if scorer.bulk_score(&neighbors.nodes()[scored..scored + n], &mut scores[..n]) >= score {
            return false;
        }
        scored += chunk;
    }
    true
}

// ---------------- writing ----------------

/// Lucene99HnswVectorsWriter.writeGraph: each level's nodes in order, each
/// node's neighbors sorted, deduplicated and delta-coded (a vint count,
/// then group vints); the byte length of each node's entry, by level.
pub fn write_graph(graph: &mut OnHeapHnswGraph, vector_index: &mut Output) -> Vec<Vec<i32>> {
    let mut offsets = Vec::with_capacity(graph.num_levels());
    for level in 0..graph.num_levels() {
        let nodes = graph.nodes_on_level(level);
        let mut level_offsets = Vec::with_capacity(nodes.len());
        for node in nodes {
            let neighbors = graph.neighbors_mut(level, node);
            neighbors.sort_nodes();
            let nnodes = neighbors.nodes();
            let start = vector_index.len();
            let mut scratch: Vec<u32> = Vec::with_capacity(nnodes.len());
            if let Some(&first) = nnodes.first() {
                scratch.push(first as u32);
            }
            for i in 1..nnodes.len() {
                if nnodes[i - 1] == nnodes[i] {
                    continue;
                }
                scratch.push((nnodes[i] - nnodes[i - 1]) as u32);
            }
            vector_index.write_vint(scratch.len() as u32);
            write_group_vints(vector_index, &scratch);
            level_offsets.push((vector_index.len() - start) as i32);
        }
        offsets.push(level_offsets);
    }
    offsets
}

/// Lucene99HnswVectorsWriter.writeMeta's graph part, after the field's
/// count and M: the levels, each upper level's nodes delta-coded, then the
/// DirectMonotonic offsets of every node's neighbors in the .vex.
pub fn write_graph_meta(graph: &OnHeapHnswGraph, offsets: &[Vec<i32>], meta: &mut Output, vector_index: &mut Output) {
    meta.write_vint(graph.num_levels() as u32);
    for level in 1..graph.num_levels() {
        let mut nol = graph.nodes_on_level(level);
        nol.sort_unstable();
        meta.write_vint(nol.len() as u32);
        for i in (1..nol.len()).rev() {
            nol[i] -= nol[i - 1];
        }
        for n in nol {
            meta.write_vint(n as u32);
        }
    }
    let start = vector_index.len();
    meta.write_le_i64(start as i64);
    meta.write_vint(DIRECT_MONOTONIC_BLOCK_SHIFT);
    let mut cumulative = 0i64;
    let mut values = Vec::new();
    for level in offsets {
        for &v in level {
            values.push(cumulative);
            cumulative += v as i64;
        }
    }
    direct_monotonic_write(meta, vector_index, start as u64, &values, DIRECT_MONOTONIC_BLOCK_SHIFT);
    meta.write_le_i64((vector_index.len() - start) as i64);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splittable_random_matches_the_reference_jdk() {
        // new SplittableRandom(42).nextDouble(), five times, as raw bits
        let mut r = SplittableRandom::new(42);
        let expected: [u64; 5] =
            [4604854642168692077, 4594929399376720760, 4598690451703514086, 4599872008648626872, 4585641545927528512];
        for e in expected {
            assert_eq!(r.next_double().to_bits(), e);
        }
        // 1 / Math.log(16.0)
        assert_eq!((1.0 / 16f64.ln()).to_bits(), 4600168940766462718);
    }

    #[test]
    fn neighbor_queue_orders_by_score_then_node() {
        let mut q = NeighborQueue::new(4, false);
        q.add(3, 0.5);
        q.add(1, 0.5);
        q.add(2, 0.25);
        assert_eq!(q.top_node(), 2);
        assert_eq!(q.top_score(), 0.25);
        q.pop();
        // equal scores: the higher node is the smaller encoding
        assert_eq!(q.pop(), 3);
        assert_eq!(q.pop(), 1);
        let mut mx = NeighborQueue::new(4, true);
        mx.add(3, 0.5);
        mx.add(1, 0.75);
        assert_eq!(mx.top_node(), 1);
    }

    struct Dot(Vec<Vec<f32>>, usize);
    impl HnswScorer for Dot {
        fn set_scoring_ordinal(&mut self, node: i32) {
            self.1 = node as usize;
        }
    }
    impl GraphScorer for Dot {
        fn score(&mut self, node: i32) -> f32 {
            let (a, b) = (&self.0[self.1], &self.0[node as usize]);
            1.0 / (1.0 + a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>())
        }
    }

    #[test]
    fn a_graph_links_every_node() {
        let vectors: Vec<Vec<f32>> = (0..300).map(|i| vec![(i % 17) as f32, (i / 17) as f32]).collect();
        let mut scorer = Dot(vectors, 0);
        let mut b = HnswGraphBuilder::new(4, 20, DEFAULT_RAND_SEED);
        for n in 0..300 {
            b.add_graph_node(n, &mut scorer);
        }
        let g = b.into_graph();
        assert_eq!(g.size(), 300);
        assert!(g.num_levels() > 1);
        for n in 0..300 {
            let nb = g.neighbors(0, n);
            assert!(nb.size() > 0 && nb.size() <= 8, "node {n}: {}", nb.size());
        }
    }
}
