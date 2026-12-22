// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/query/:
//   QueryPhaseCollector.java (min_score, terminate_after: TopDocsLeafCollector,
//     CompositeLeafCollector, GlobalTerminateAfterChecker)
//   QueryPhaseCollectorManager.java (createQueryPhaseCollectorManager, EmptyHits,
//     WithHits, shortcutTotalHitCount, hasInfMaxScore)
//   PartialHitCountCollector.java
//   QueryPhase.java (addCollectorsAndSearch: hasFilterCollector, terminatedEarly)
//
// A shard's query phase hands the matches of each leaf, leaf after leaf
// and in docID order, to one collector (QueryPhaseCollector), which feeds
// the top-docs collector and the aggregations. Without min_score and
// terminate_after it only passes the documents on (search.rs runs that
// path directly). min_score drops the documents scoring below it, from the
// hits, the total and the aggregations alike. terminate_after counts the
// documents collected (those min_score keeps) and stops the shard's
// collection at the first document beyond the limit, or at the start of
// the next leaf once the limit is reached: either marks the shard
// terminated early (`terminated_early`), and its hits, total and
// aggregations are those of the documents collected.
//
// The collector is handed every match only while no scorer skips any.
// Lucene's top-docs collectors let the scorers skip non-competitive
// documents once they have counted more hits than their threshold, and
// the documents skipped are not counted toward terminate_after; which ones
// are skipped follows the scorers' block structure, which is not modeled.
// The threshold (WithHits) is Integer.MAX_VALUE when the hits are sorted
// by score and a scoring path of the query holds a nested query with a
// score mode (hasInfMaxScore); else 1 when total hits are not tracked, or
// when the total comes from the shortcut (shortcutTotalHitCount: a
// match_all, or a term query on a shard without deletions, unless
// min_score filters); else the request's track_total_hits. A
// terminate_after above the threshold is refused as not supported, and so
// is an exists query on a shard without deletions (whether its shortcut
// applies depends on the field's index structures).
//
// A search of size 0 (and _count) counts with a PartialHitCountCollector:
// without min_score it takes a leaf's count from the query's Weight.count
// when the weight has one, skipping the leaf's documents, which
// terminate_after then does not count. Weight.count is not modeled, so
// terminate_after on a search of size 0 without min_score is refused. With
// min_score the count stops at track_total_hits (none collected when hits
// are not tracked), unless aggregations keep collecting.
//
// Elasticsearch collects a shard's slices concurrently, sharing the
// terminate_after count, only when a slice would hold 50,000 documents or
// more; this port collects sequentially, which is one outcome of that race.

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::rewrite::rewrite;
use core_codec_lucene::search::{live_matches_by_leaf, Query, ScoreMode, Similarity};
use core_codec_lucene::spans::SpanQuery;
use es_index::errors::EsException;

use crate::search_params::{TRACK_TOTAL_HITS_ACCURATE, TRACK_TOTAL_HITS_DISABLED};

/// SearchContext.DEFAULT_TERMINATE_AFTER
pub(crate) const DEFAULT_TERMINATE_AFTER: i32 = 0;

/// The request's collection limits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Limits {
    pub min_score: Option<f32>,
    /// DEFAULT_TERMINATE_AFTER: none
    pub terminate_after: i32,
}

impl Limits {
    /// Neither limit is set: the collector passes every match on.
    pub fn none(&self) -> bool {
        self.min_score.is_none() && self.terminate_after == DEFAULT_TERMINATE_AFTER
    }
}

/// What the shard collects besides the limits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    /// size 0: no top docs (EmptyHits)
    pub size_zero: bool,
    /// trackTotalHitsUpTo
    pub up_to: i32,
    pub aggs: bool,
    /// no sort, or one whose first field is the score
    pub by_score: bool,
    /// the top-docs collector needs every doc (a collapse's
    /// SinglePassGroupingCollector: ScoreMode.COMPLETE, no pruning)
    pub complete: bool,
}

/// A shard's collection.
pub(crate) struct Collected {
    /// per leaf, the documents collected (local docIDs) with their scores
    pub leaves: Vec<Vec<(i32, f32)>>,
    /// the total hit count the shortcut gives in place of the documents
    /// collected
    pub shortcut_total: Option<usize>,
    /// QuerySearchResult.terminatedEarly (set with terminate_after)
    pub terminated_early: Option<bool>,
}

impl Collected {
    pub fn total(&self) -> usize {
        self.shortcut_total.unwrap_or_else(|| self.leaves.iter().map(Vec::len).sum())
    }
}

fn not_served(reason: String) -> EsException {
    EsException::not_supported(reason)
}

/// QueryPhaseCollectorManager.shortcutTotalHitCount, as far as it matters
/// here: Some(true) when it gives a count, Some(false) when not, None when
/// that depends on index structures not modeled (an exists query).
fn shortcut_applies(query: &Query, reader: &IndexReader) -> Option<bool> {
    let mut q = query;
    // the wrappers that do not change a count
    loop {
        match q {
            Query::ConstantScore(inner) => q = inner,
            Query::Boost { query, .. } => q = query,
            _ => break,
        }
    }
    let has_deletions = reader.leaves.iter().any(|l| l.live.as_ref().is_some_and(|bits| bits.iter().any(|live| !live)));
    match q {
        Query::MatchAll => Some(true),
        Query::Term { .. } => Some(!has_deletions),
        Query::FieldExists { .. } if !has_deletions => None,
        _ => Some(false),
    }
}

/// QueryPhaseCollectorManager.hasInfMaxScore: a nested query with a score
/// mode, or a span query that hands a MUST sub-visitor out, on a path of
/// MUST clauses (MaxScoreQueryVisitor), or a function score query, which
/// hands one out (script_score queries are not built here). SpanTermQuery only consumes its term and
/// SpanOrQuery visits its clauses as SHOULD; the other span queries visit
/// theirs as MUST, which checks the span query itself.
fn has_inf_max_score(query: &Query) -> bool {
    match query {
        Query::Span { query } => !matches!(**query, SpanQuery::Term { .. } | SpanQuery::Or { .. }),
        Query::ToParentBlockJoin { child, score_mode, .. } => *score_mode != ScoreMode::None || has_inf_max_score(child),
        Query::Bool { must, .. } => must.iter().any(has_inf_max_score),
        Query::Boost { query, .. } => has_inf_max_score(query),
        Query::FunctionScore { .. } => true,
        _ => false,
    }
}

/// createQueryPhaseCollectorManager, then IndexSearcher.search over the
/// leaves with the QueryPhaseCollector of the limits.
pub(crate) fn collect(
    reader: &mut IndexReader,
    query: &Query,
    sim: Similarity,
    limits: Limits,
    shape: Shape,
) -> Result<Collected, EsException> {
    let n = limits.terminate_after;
    if n < 0 {
        // QueryPhaseCollector.resolveTerminateAfterChecker (the builder
        // refuses a negative value before any shard)
        return Err(EsException::illegal_argument("terminateAfter must be greater than or equal to 0"));
    }
    let mut shortcut = false;
    if n > 0 {
        if shape.size_zero {
            if limits.min_score.is_none() {
                return Err(not_served(
                    "[terminate_after] on a search of size 0 (or a count) without [min_score] is not supported yet".into(),
                ));
            }
            // PartialHitCountCollector's threshold
            let threshold = if shape.up_to == TRACK_TOTAL_HITS_DISABLED { 0 } else { shape.up_to };
            if !shape.aggs {
                if threshold == 0 {
                    // the count ends before the first leaf: nothing is
                    // collected, nothing counted
                    let leaves = vec![Vec::new(); reader.leaves.len()];
                    return Ok(Collected { leaves, shortcut_total: None, terminated_early: Some(false) });
                }
                if threshold != TRACK_TOTAL_HITS_ACCURATE && n > threshold {
                    return Err(not_served(format!(
                        "[terminate_after] of [{n}] above [track_total_hits] of [{threshold}] on a search of size 0 is not supported yet"
                    )));
                }
            }
        } else {
            // IndexSearcher.rewrite, multi-term queries expanded over the
            // reader (a failure fails the search that follows)
            let rewritten = core_codec_lucene::search::searcher_rewrite(reader, query).unwrap_or_else(|_| rewrite(query));
            let threshold = if shape.complete || (shape.by_score && has_inf_max_score(&rewritten)) {
                TRACK_TOTAL_HITS_ACCURATE
            } else if shape.up_to == TRACK_TOTAL_HITS_DISABLED {
                1
            } else if limits.min_score.is_some() {
                shape.up_to
            } else {
                match shortcut_applies(&rewritten, reader) {
                    Some(true) => {
                        shortcut = true;
                        1
                    }
                    Some(false) => shape.up_to,
                    None => {
                        return Err(not_served(
                            "[terminate_after] with an [exists] query on a shard without deleted documents is not supported yet"
                                .into(),
                        ))
                    }
                }
            };
            if n > threshold {
                return Err(not_served(format!(
                    "[terminate_after] of [{n}] where the shard's top-docs collector may skip documents after [{threshold}] hits is not supported yet"
                )));
            }
        }
    }
    let matches = live_matches_by_leaf(reader, query, sim).map_err(|e| {
        crate::search::runtime_failure(e.as_ref(), query)
            .unwrap_or_else(|| EsException::new("exception", e.to_string(), 500))
    })?;
    let shortcut_total = shortcut.then(|| matches.iter().map(Vec::len).sum());
    let mut leaves = Vec::with_capacity(matches.len());
    let mut collected: i64 = 0;
    let mut terminated = false;
    for leaf in matches {
        let mut kept = Vec::new();
        // getLeafCollector: the limit reached ends the collection here
        if n > 0 && collected >= n as i64 {
            terminated = true;
            leaves.push(kept);
            continue;
        }
        for (doc, score) in leaf {
            // isDocWithinMinScore
            if limits.min_score.is_some_and(|min| !(score >= min)) {
                continue;
            }
            if n > 0 {
                // incrementHitCountAndCheckThreshold
                collected += 1;
                if collected > n as i64 {
                    terminated = true;
                    break;
                }
            }
            kept.push((doc, score));
        }
        leaves.push(kept);
    }
    Ok(Collected { leaves, shortcut_total, terminated_early: (n > 0).then_some(terminated) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inf_max_score_follows_must_paths() {
        let nested = |mode| Query::ToParentBlockJoin {
            child: Box::new(Query::MatchAll),
            parents: Box::new(Query::MatchAll),
            score_mode: mode,
        };
        assert!(has_inf_max_score(&nested(ScoreMode::Avg)));
        assert!(!has_inf_max_score(&nested(ScoreMode::None)));
        let should = Query::Bool { must: vec![], should: vec![nested(ScoreMode::Avg)], must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert!(!has_inf_max_score(&should));
        let must = Query::Bool { must: vec![nested(ScoreMode::Max)], should: vec![], must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert!(has_inf_max_score(&must));
        assert!(!has_inf_max_score(&Query::ConstantScore(Box::new(must))));
    }
}
