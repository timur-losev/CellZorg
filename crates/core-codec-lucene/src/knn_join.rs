// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/join/src/java/org/apache/lucene/search/join/DiversifyingNearestChildrenKnnCollector.java
//   lucene/join/src/java/org/apache/lucene/search/join/DiversifyingNearestChildrenKnnCollectorManager.java
//     (newCollector, newOptimisticCollector: the collector of either pass)
//
// The kNN collector of a vector inside block-joined child documents: the
// nearest child vectors, at most one per parent (the parent being the
// next set bit of the parent filter at or after the child). A parent's
// entry keeps its best child; ties between entries prefer the lower child.
//
// JVM artifacts not carried over: the record objects of the heap (plain
// tuples) and IntIntHashMap (a HashMap); the parent bit set is the sorted
// parent documents, nextSetBit a binary search.

use std::collections::HashMap;

use crate::hnsw_graph::KnnCollector;

/// A heap entry: (child doc, parent doc, score).
#[derive(Debug, Clone, Copy)]
struct ParentChildScore {
    child: i32,
    parent: i32,
    score: f32,
}

impl ParentChildScore {
    /// compareTo: by score (Float.compare), then the higher child first
    /// (lower ids are preferred, so they sort as greater)
    fn less(&self, o: &ParentChildScore) -> bool {
        match java_float_compare(self.score, o.score) {
            std::cmp::Ordering::Equal => o.child < self.child,
            ord => ord == std::cmp::Ordering::Less,
        }
    }
}

/// Float.compare: -0.0 below 0.0, NaN above everything.
fn java_float_compare(a: f32, b: f32) -> std::cmp::Ordering {
    let key = |f: f32| {
        let bits = if f.is_nan() { 0x7fc0_0000u32 as i32 } else { f.to_bits() as i32 };
        bits ^ (((bits >> 31) as u32) >> 1) as i32
    };
    key(a).cmp(&key(b))
}

/// NodeIdCachingHeap: a 1-based min heap of the parents' best children,
/// with each parent's heap position.
struct NodeIdCachingHeap {
    max_size: usize,
    nodes: Vec<ParentChildScore>,
    size: usize,
    index: HashMap<i32, usize>,
    closed: bool,
}

impl NodeIdCachingHeap {
    fn new(max_size: usize) -> Self {
        assert!(max_size >= 1, "maxSize must be > 0");
        NodeIdCachingHeap {
            max_size,
            nodes: vec![ParentChildScore { child: 0, parent: 0, score: 0.0 }; max_size + 1],
            size: 0,
            index: HashMap::with_capacity(max_size),
            closed: false,
        }
    }

    fn top_node(&self) -> i32 {
        self.nodes[1].child
    }

    fn top_score(&self) -> f32 {
        self.nodes[1].score
    }

    fn push_in(&mut self, node: i32, parent: i32, score: f32) {
        self.size += 1;
        if self.size == self.nodes.len() {
            self.nodes.push(ParentChildScore { child: 0, parent: 0, score: 0.0 });
        }
        self.nodes[self.size] = ParentChildScore { child: node, parent, score };
        self.up_heap(self.size);
    }

    fn update_element(&mut self, at: usize, node: i32, parent: i32, score: f32) {
        let old = self.nodes[at].score;
        self.nodes[at] = ParentChildScore { child: node, parent, score };
        if score < old {
            self.up_heap(at);
        } else {
            self.down_heap(at);
        }
    }

    /// insertWithOverflow: whether the value was added or updated
    fn insert_with_overflow(&mut self, node: i32, parent: i32, score: f32) -> bool {
        assert!(!self.closed, "the heap is drained");
        if let Some(&at) = self.index.get(&parent) {
            if self.nodes[at].score < score {
                self.update_element(at, node, parent, score);
                return true;
            }
            return false;
        }
        if self.size >= self.max_size {
            if score < self.nodes[1].score || (score == self.nodes[1].score && node > self.nodes[1].child) {
                return false;
            }
            self.update_top(node, parent, score);
            return true;
        }
        self.push_in(node, parent, score);
        true
    }

    fn pop_to_drain(&mut self) {
        self.closed = true;
        assert!(self.size > 0, "The heap is empty");
        self.nodes[1] = self.nodes[self.size];
        self.size -= 1;
        self.down_heap_without_cache_update(1);
    }

    fn update_top(&mut self, node: i32, parent: i32, score: f32) {
        self.index.remove(&self.nodes[1].parent);
        self.nodes[1] = ParentChildScore { child: node, parent, score };
        self.down_heap(1);
    }

    fn up_heap(&mut self, orig: usize) {
        let mut i = orig;
        let bottom = self.nodes[i];
        let mut j = i >> 1;
        while j > 0 && bottom.less(&self.nodes[j]) {
            self.nodes[i] = self.nodes[j];
            self.index.insert(self.nodes[i].parent, i);
            i = j;
            j >>= 1;
        }
        self.index.insert(bottom.parent, i);
        self.nodes[i] = bottom;
    }

    /// the smaller child of `i`, if any
    fn smaller_child(&self, i: usize) -> usize {
        let j = i << 1;
        let k = j + 1;
        if k <= self.size && self.nodes[k].less(&self.nodes[j]) {
            k
        } else {
            j
        }
    }

    fn down_heap(&mut self, mut i: usize) {
        let node = self.nodes[i];
        let mut j = self.smaller_child(i);
        while j <= self.size && self.nodes[j].less(&node) {
            self.nodes[i] = self.nodes[j];
            self.index.insert(self.nodes[i].parent, i);
            i = j;
            j = self.smaller_child(i);
        }
        self.index.insert(node.parent, i);
        self.nodes[i] = node;
    }

    fn down_heap_without_cache_update(&mut self, mut i: usize) {
        let node = self.nodes[i];
        let mut j = self.smaller_child(i);
        while j <= self.size && self.nodes[j].less(&node) {
            self.nodes[i] = self.nodes[j];
            i = j;
            j = self.smaller_child(i);
        }
        self.nodes[i] = node;
    }
}

/// DiversifyingNearestChildrenKnnCollector over a searched field's
/// ordinals: `ord_to_doc` translates them (OrdinalTranslatedKnnCollector),
/// `parents` holds the parent documents, ascending.
pub struct DiversifyingNearestChildrenKnnCollector<'a> {
    parents: &'a [i32],
    heap: NodeIdCachingHeap,
    k: usize,
    visit_limit: i64,
    visited: i64,
    ord_to_doc: &'a dyn Fn(i32) -> i32,
}

impl<'a> DiversifyingNearestChildrenKnnCollector<'a> {
    pub fn new(k: usize, visit_limit: i64, parents: &'a [i32], ord_to_doc: &'a dyn Fn(i32) -> i32) -> Self {
        DiversifyingNearestChildrenKnnCollector {
            parents,
            heap: NodeIdCachingHeap::new(k),
            k,
            visit_limit,
            visited: 0,
            ord_to_doc,
        }
    }

    /// topDocs: (child doc, score), best first; whether the visit limit cut
    /// the search short; the visited count
    pub fn top_docs(mut self) -> (Vec<(i32, f32)>, bool, i64) {
        let early = self.early_terminated();
        while self.heap.size > self.k {
            self.heap.pop_to_drain();
        }
        let n = self.heap.size;
        let mut out = vec![(0, 0.0); n];
        for i in 1..=n {
            out[n - i] = (self.heap.top_node(), self.heap.top_score());
            self.heap.pop_to_drain();
        }
        (out, early, self.visited)
    }
}

impl KnnCollector for DiversifyingNearestChildrenKnnCollector<'_> {
    fn k(&self) -> usize {
        self.k
    }
    fn collect(&mut self, node: i32, similarity: f32) -> bool {
        let doc = (self.ord_to_doc)(node);
        // BitSet.nextSetBit, NO_MORE_DOCS past the last parent
        let parent = self.parents.get(self.parents.partition_point(|&p| p < doc)).copied().unwrap_or(i32::MAX);
        self.heap.insert_with_overflow(doc, parent, similarity)
    }
    fn min_competitive_similarity(&self) -> f32 {
        if self.heap.size >= self.k {
            self.heap.top_score()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_parents_best_child() {
        // parents 3 and 7: children 0..3 and 4..7
        let parents = [3, 7];
        let id = |o: i32| o;
        let mut c = DiversifyingNearestChildrenKnnCollector::new(2, i64::MAX, &parents, &id);
        assert!(c.collect(1, 0.5));
        assert!(c.collect(5, 0.4));
        assert!(c.collect(0, 0.9)); // parent 3 improves
        assert!(!c.collect(2, 0.6)); // worse than parent 3's best
        assert!(c.collect(6, 0.45)); // parent 7 improves
        assert_eq!(c.min_competitive_similarity(), 0.45);
        assert_eq!(c.top_docs().0, vec![(0, 0.9), (6, 0.45)]);
    }

    #[test]
    fn a_full_heap_prefers_the_lower_child_on_ties() {
        let parents = [1, 3, 5];
        let id = |o: i32| o;
        let mut c = DiversifyingNearestChildrenKnnCollector::new(1, i64::MAX, &parents, &id);
        assert!(c.collect(2, 0.5));
        assert!(!c.collect(4, 0.5));
        assert!(c.collect(0, 0.5));
        assert_eq!(c.top_docs().0, vec![(0, 0.5)]);
    }
}
