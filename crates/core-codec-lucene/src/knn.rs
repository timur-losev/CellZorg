// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/VectorScorer.java
//     (DEFAULT_BULK_BATCH_SIZE, Bulk.fromRandomScorerDense / fromRandomScorerSparse)
//   lucene/core/src/java/org/apache/lucene/codecs/lucene99/Lucene99HnswVectorsReader.java
//     (search: the exhaustive branch, EXHAUSTIVE_BULK_SCORE_ORDS)
//   lucene/core/src/java/org/apache/lucene/search/AbstractKnnVectorQuery.java (rewrite,
//     getLeafResults, perLeafTopKCalculation, OptimisticKnnCollectorManager)
//   lucene/core/src/java/org/apache/lucene/search/TopKnnCollector.java
//   lucene/core/src/java/org/apache/lucene/search/TopDocs.java (merge, DEFAULT_TIE_BREAKER)
//
// The vector searches below the query layer. A segment's vectors are
// scored one at a time or in batches; batches are what change the last
// bits of a float score (the scorer's batched kernel sums differently), so
// the batches are formed exactly as Lucene forms them: up to 64 accepted
// documents, in document order, below the scoring window's bound.
//
// A field without an HNSW graph is searched by scoring every accepted
// vector in batches of 64 ordinals and keeping the best k. Lucene's
// optimistic per-leaf collection (a smaller k per leaf, then a second pass
// over the leaves whose results reach the merged k-th score) visits a
// leaf's vectors again with the full k whenever the leaf could hold more of
// the top k; on segments without a graph both passes are exhaustive, so the
// outcome is the exact best k of the index by score, then leaf, then doc
// (TopDocs.merge), which is what is computed here.

use std::cmp::Ordering;

/// VectorScorer.DEFAULT_BULK_BATCH_SIZE
pub const DEFAULT_BULK_BATCH_SIZE: usize = 64;

/// Lucene99HnswVectorsReader.EXHAUSTIVE_BULK_SCORE_ORDS
pub const EXHAUSTIVE_BULK_SCORE_ORDS: usize = 64;

/// A RandomVectorScorer over one segment's vectors of a field.
pub trait OrdScorer {
    /// maxOrd: the number of vectors
    fn max_ord(&self) -> usize;
    /// ordToDoc
    fn ord_to_doc(&self, ord: usize) -> i32;
    /// score: one vector
    fn score(&self, ord: usize) -> f32;
    /// bulkScore: the scores of `ords`, in their order
    fn bulk_score(&self, ords: &[usize]) -> Vec<f32>;
}

/// Bulk.fromRandomScorerDense / fromRandomScorerSparse.nextDocsAndScores:
/// from `*pos` in `docs` (the matching documents with a vector, ascending,
/// each with its ordinal), the next batch: up to 64 live documents below
/// `up_to`. Deleted documents are passed over without counting; `*pos` is
/// left on the first document not taken.
pub fn next_bulk_batch(docs: &[(i32, usize)], live: Option<&[bool]>, pos: &mut usize, up_to: i32) -> Vec<(i32, usize)> {
    let mut batch = Vec::with_capacity(DEFAULT_BULK_BATCH_SIZE);
    while *pos < docs.len() && docs[*pos].0 < up_to && batch.len() < DEFAULT_BULK_BATCH_SIZE {
        let (doc, ord) = docs[*pos];
        if live.is_none_or(|bits| bits[doc as usize]) {
            batch.push((doc, ord));
        }
        *pos += 1;
    }
    batch
}

/// AbstractKnnVectorQuery.LAMBDA
const LAMBDA: i32 = 16;

/// AbstractKnnVectorQuery.perLeafTopKCalculation: the expected share of
/// the k hits in a leaf holding `leaf_proportion` of the documents, plus
/// three standard deviations of a binomial distribution.
pub fn per_leaf_top_k(k: usize, leaf_proportion: f32) -> usize {
    let share = k as f32 * leaf_proportion;
    let variance = k as f32 * leaf_proportion * (1.0 - leaf_proportion);
    let v = (share as f64 + LAMBDA as f64 * (variance as f64).sqrt()).max(1.0);
    v as usize
}

/// How a leaf of a kNN search is searched (AbstractKnnVectorQuery).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LeafSearch {
    /// approximateSearch with a collector of this k (on a segment without
    /// a graph: every accepted vector scored in batches)
    Approximate(usize),
    /// exactSearch: the best k of the accepted documents
    Exact(usize),
}

/// AbstractKnnVectorQuery.rewrite over segments without a graph, with the
/// query's (Lucene) `k` and the k its mergeLeafResults keeps (`merge_k`):
/// each leaf's results, best first, as the last pass left them.
/// `filter_costs`: the accepted documents of each leaf when the query is
/// filtered (filter, field and live documents: AcceptDocs.cost). Each leaf
/// is searched by getLeafResults with an optimistic collector of the
/// leaf's share of k; when there is more than one leaf, the leaves whose
/// last hit reaches the merged k-th score are searched again with k.
pub fn knn_leaf_results(
    max_docs: &[i32],
    filter_costs: Option<&[usize]>,
    k: usize,
    merge_k: usize,
    search: &mut dyn FnMut(usize, LeafSearch) -> Vec<(i32, f32)>,
) -> Vec<Vec<(i32, f32)>> {
    let total: i32 = max_docs.iter().sum();
    let leaf_k = |leaf: usize| per_leaf_top_k(k, max_docs[leaf] as f32 / total as f32);
    // getLeafResults: unfiltered, the approximate search; filtered, the
    // exact search when no more documents are accepted than the leaf's
    // share, else the approximate search, falling back to the exact one
    // when it finds fewer than the share
    let leaf_results = |leaf: usize, collector_k: usize, search: &mut dyn FnMut(usize, LeafSearch) -> Vec<(i32, f32)>| {
        match filter_costs {
            None => search(leaf, LeafSearch::Approximate(collector_k)),
            Some(costs) => {
                let share = leaf_k(leaf);
                if costs[leaf] <= share {
                    return search(leaf, LeafSearch::Exact(k));
                }
                let results = search(leaf, LeafSearch::Approximate(collector_k));
                if results.len() >= share {
                    results
                } else {
                    search(leaf, LeafSearch::Exact(k))
                }
            }
        }
    };
    let mut per_leaf: Vec<Vec<(i32, f32)>> = (0..max_docs.len()).map(|leaf| leaf_results(leaf, leaf_k(leaf), search)).collect();
    let top = merge_top_docs(&per_leaf, merge_k);
    if let (Some(&(_, _, min_top_score)), true) = (top.last(), per_leaf.len() > 1) {
        for leaf in 0..per_leaf.len() {
            if per_leaf[leaf].last().is_some_and(|&(_, score)| score >= min_top_score) {
                per_leaf[leaf] = leaf_results(leaf, k, search);
            }
        }
    }
    per_leaf
}

/// The order of TopDocs.merge and of the kNN collectors: score descending,
/// then the tie breaker (shard index, then doc).
fn by_score_then(a: &(f32, usize, i32), b: &(f32, usize, i32)) -> Ordering {
    b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
}

/// Lucene99HnswVectorsReader.search on a field without a graph, before any
/// collector: every accepted ordinal in order, scored in batches of 64, as
/// (doc, score) in ordinal order (a collector of the caller's own keeps
/// what it keeps of them).
pub fn exhaustive_scores(scorer: &dyn OrdScorer, accepted: &dyn Fn(usize) -> bool) -> Vec<(i32, f32)> {
    let mut out = Vec::new();
    let mut ords: Vec<usize> = Vec::with_capacity(EXHAUSTIVE_BULK_SCORE_ORDS);
    let mut flush = |ords: &mut Vec<usize>| {
        for (&ord, score) in ords.iter().zip(scorer.bulk_score(ords)) {
            out.push((scorer.ord_to_doc(ord), score));
        }
        ords.clear();
    };
    for ord in 0..scorer.max_ord() {
        if accepted(ord) {
            ords.push(ord);
            if ords.len() == EXHAUSTIVE_BULK_SCORE_ORDS {
                flush(&mut ords);
            }
        }
    }
    if !ords.is_empty() {
        flush(&mut ords);
    }
    out
}

/// Lucene99HnswVectorsReader.search on a field without a graph, collected
/// by a TopKnnCollector of `k`: the accepted ordinals in order, scored in
/// batches of 64, the best k as (doc, score) by score, then doc. (A batch
/// whose best score does not beat the collector's minimum is not offered;
/// none of its documents could enter the top k.)
pub fn exhaustive_top_k(scorer: &dyn OrdScorer, accepted: &dyn Fn(usize) -> bool, k: usize) -> Vec<(i32, f32)> {
    if scorer.max_ord() == 0 || k == 0 {
        return Vec::new();
    }
    let mut hits: Vec<(f32, usize, i32)> = Vec::new();
    let mut ords: Vec<usize> = Vec::with_capacity(EXHAUSTIVE_BULK_SCORE_ORDS);
    let flush = |ords: &mut Vec<usize>, hits: &mut Vec<(f32, usize, i32)>| {
        let scores = scorer.bulk_score(ords);
        for (&ord, score) in ords.iter().zip(scores) {
            hits.push((score, 0, scorer.ord_to_doc(ord)));
        }
        ords.clear();
    };
    for ord in 0..scorer.max_ord() {
        if accepted(ord) {
            ords.push(ord);
            if ords.len() == EXHAUSTIVE_BULK_SCORE_ORDS {
                flush(&mut ords, &mut hits);
            }
        }
    }
    if !ords.is_empty() {
        flush(&mut ords, &mut hits);
    }
    hits.sort_by(by_score_then);
    hits.truncate(k);
    hits.into_iter().map(|(score, _, doc)| (doc, score)).collect()
}

/// TopDocs.merge(topN, shardHits) with shard indices set from the array
/// order: each list's (doc, score) hits, merged by score descending, then
/// list index, then doc; the first `top_n` as (list index, doc, score).
pub fn merge_top_docs(lists: &[Vec<(i32, f32)>], top_n: usize) -> Vec<(usize, i32, f32)> {
    let mut all: Vec<(f32, usize, i32)> =
        lists.iter().enumerate().flat_map(|(i, l)| l.iter().map(move |&(doc, score)| (score, i, doc))).collect();
    all.sort_by(by_score_then);
    all.truncate(top_n);
    all.into_iter().map(|(score, i, doc)| (i, doc, score)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_leaf_share_of_k() {
        assert_eq!(per_leaf_top_k(10, 1.0), 10);
        assert_eq!(per_leaf_top_k(10, 0.5), 30); // 5 + 16 * sqrt(2.5)
        assert_eq!(per_leaf_top_k(1, 0.0), 1);
    }

    struct Fixed(Vec<f32>);

    impl OrdScorer for Fixed {
        fn max_ord(&self) -> usize {
            self.0.len()
        }
        fn ord_to_doc(&self, ord: usize) -> i32 {
            ord as i32 * 2
        }
        fn score(&self, ord: usize) -> f32 {
            self.0[ord]
        }
        fn bulk_score(&self, ords: &[usize]) -> Vec<f32> {
            ords.iter().map(|&o| self.0[o]).collect()
        }
    }

    #[test]
    fn batches_stop_at_the_bound_and_skip_deleted_docs() {
        let docs: Vec<(i32, usize)> = (0..200).map(|d| (d, d as usize)).collect();
        let mut live = vec![true; 200];
        live[3] = false;
        let mut pos = 0;
        let first = next_bulk_batch(&docs, Some(&live), &mut pos, 100);
        assert_eq!(first.len(), 64);
        assert_eq!(first[63].0, 64);
        assert_eq!(pos, 65);
        let second = next_bulk_batch(&docs, Some(&live), &mut pos, 100);
        assert_eq!((second.len(), second[0].0, pos), (35, 65, 100));
        assert!(next_bulk_batch(&docs, Some(&live), &mut pos, 100).is_empty());
    }

    #[test]
    fn exhaustive_keeps_the_best_by_score_then_doc() {
        let s = Fixed(vec![0.5, 0.9, 0.9, 0.1]);
        assert_eq!(exhaustive_top_k(&s, &|_| true, 2), vec![(2, 0.9), (4, 0.9)]);
        assert_eq!(exhaustive_top_k(&s, &|o| o != 1, 2), vec![(4, 0.9), (0, 0.5)]);
        let merged = merge_top_docs(&[vec![(7, 0.5)], vec![(1, 0.5), (2, 0.7)]], 2);
        assert_eq!(merged, vec![(1, 2, 0.7), (0, 7, 0.5)]);
    }
}
