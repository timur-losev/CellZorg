// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/util/PriorityQueue.java (add, top, pop,
//   updateTop, upHeap, downHeap)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene's PriorityQueue: a binary heap ordered by `less_than`, whose
// arrangement decides the order in which equal elements leave it (a new
// element moves up only past strictly greater parents; a moved top moves
// down only past strictly smaller children, the right child taken when
// strictly smaller than the left). Callers that must reproduce that order
// (Elasticsearch's merge of sorted bucket lists) use this queue.
//
// JVM artifact: the pre-sized Object[] with its unused slot 0 and the
// sentinel-filling constructor; here a Vec indexed from 0 (slot i of
// Lucene's 1-based heap is index i - 1), which moves elements by swaps to
// the same positions as Lucene's shifts.

pub struct PriorityQueue<T, F: Fn(&T, &T) -> bool> {
    heap: Vec<T>,
    less_than: F,
}

impl<T, F: Fn(&T, &T) -> bool> PriorityQueue<T, F> {
    pub fn new(less_than: F) -> Self {
        PriorityQueue { heap: Vec::new(), less_than }
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }

    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    /// add: the element goes to the last slot, then up the heap.
    pub fn add(&mut self, element: T) {
        self.heap.push(element);
        self.up_heap(self.heap.len());
    }

    /// top: the least element
    pub fn top(&self) -> Option<&T> {
        self.heap.first()
    }

    /// The least element, to change in place before update_top.
    pub fn top_mut(&mut self) -> Option<&mut T> {
        self.heap.first_mut()
    }

    /// updateTop: the top moves down after it changed.
    pub fn update_top(&mut self) {
        self.down_heap(1);
    }

    /// pop: the top leaves, the last slot's element takes its place and
    /// moves down.
    pub fn pop(&mut self) -> Option<T> {
        let last = self.heap.pop()?;
        if self.heap.is_empty() {
            return Some(last);
        }
        let top = std::mem::replace(&mut self.heap[0], last);
        self.down_heap(1);
        Some(top)
    }

    /// upHeap from 1-based slot `i`
    fn up_heap(&mut self, mut i: usize) {
        let mut j = i >> 1;
        while j > 0 && (self.less_than)(&self.heap[i - 1], &self.heap[j - 1]) {
            self.heap.swap(i - 1, j - 1);
            i = j;
            j >>= 1;
        }
    }

    /// downHeap from 1-based slot `i`
    fn down_heap(&mut self, mut i: usize) {
        let less = &self.less_than;
        let heap = &mut self.heap;
        let size = heap.len();
        // the left child, or the right one when strictly smaller
        let smaller_child = |heap: &[T], i: usize| {
            let j = i << 1;
            if j < size && less(&heap[j], &heap[j - 1]) {
                j + 1
            } else {
                j
            }
        };
        let mut j = smaller_child(heap, i);
        while j <= size && less(&heap[j - 1], &heap[i - 1]) {
            heap.swap(i - 1, j - 1);
            i = j;
            j = smaller_child(heap, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PriorityQueue;

    #[test]
    fn pops_in_order() {
        let mut pq = PriorityQueue::new(|a: &i32, b: &i32| a < b);
        for v in [5, 3, 9, 1, 7, 3] {
            pq.add(v);
        }
        let mut out = Vec::new();
        while let Some(v) = pq.pop() {
            out.push(v);
        }
        assert_eq!(out, [1, 3, 3, 5, 7, 9]);
    }

    #[test]
    fn equal_elements_leave_in_heap_order() {
        // (key, id), ordered by key alone
        let mut pq = PriorityQueue::new(|a: &(i32, usize), b: &(i32, usize)| a.0 < b.0);
        for id in 0..4 {
            pq.add((1, id));
        }
        let mut out = Vec::new();
        while let Some((_, id)) = pq.pop() {
            out.push(id);
        }
        // the last slot moves to the top at each pop
        assert_eq!(out, [0, 3, 2, 1]);
        // updateTop: a top that stays equal keeps its place
        let mut pq = PriorityQueue::new(|a: &(i32, usize), b: &(i32, usize)| a.0 < b.0);
        pq.add((1, 0));
        pq.add((1, 1));
        pq.top_mut().expect("top").1 = 9;
        pq.update_top();
        assert_eq!(pq.top(), Some(&(1, 9)));
    }
}
