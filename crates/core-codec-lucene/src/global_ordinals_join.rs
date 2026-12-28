// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/join/src/java/org/apache/lucene/search/join/JoinUtil.java
//     (createJoinQuery over global ordinals: the collector by score mode,
//     GlobalOrdinalsQuery for ScoreMode.None without min or max)
//   lucene/join/src/java/org/apache/lucene/search/join/GlobalOrdinalsCollector.java
//   lucene/join/src/java/org/apache/lucene/search/join/GlobalOrdinalsWithScoreCollector.java
//     (Min, Max, Sum, Avg, NoScore: the scores and occurrences per join
//     value, match with min and max)
//   lucene/join/src/java/org/apache/lucene/search/join/GlobalOrdinalsQuery.java
//   lucene/join/src/java/org/apache/lucene/search/join/GlobalOrdinalsWithScoreQuery.java
//   lucene/join/src/java/org/apache/lucene/search/join/BaseGlobalOrdinalScorer.java
//
// A query-time join over a SORTED doc values field: the documents of the
// "from" query give the join values they hold (with their scores), and
// the documents of the "to" query match when they hold one of those
// values, scored by the score mode. JVM artifact: Lucene keys the values
// by global ordinals (an OrdinalMap over the segments' ordinals, so that
// a bit set and arrays can hold them); here they are keyed by the value
// itself, which identifies the same global ordinal, and the scores are
// accumulated in the same collection order (leaf after leaf, documents
// ascending), so the float arithmetic is the same.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::reader::{BoxErr, IndexReader};
use crate::search::{live_matches_by_leaf, Query, ScoreMode, Similarity};

/// The per-value state of GlobalOrdinalsWithScoreCollector: the score
/// (its unset value by mode) and the occurrences.
struct Collected {
    score: f32,
    occurrences: i32,
}

impl Collected {
    /// The unset score of a mode (GlobalOrdinalsWithScoreCollector's
    /// Min and Max start from the infinities)
    fn new(score_mode: ScoreMode) -> Collected {
        let score = match score_mode {
            ScoreMode::Min => f32::INFINITY,
            ScoreMode::Max => f32::NEG_INFINITY,
            _ => 0.0,
        };
        Collected { score, occurrences: 0 }
    }

    /// GlobalOrdinalsWithScoreCollector.collect: one more matching `from`
    /// document holding the value
    fn add(&mut self, score_mode: ScoreMode, score: f32) {
        self.score = match score_mode {
            ScoreMode::Min => self.score.min(score),
            ScoreMode::Max => self.score.max(score),
            ScoreMode::Total | ScoreMode::Avg => self.score + score,
            ScoreMode::None => self.score,
        };
        self.occurrences += 1;
    }

    /// GlobalOrdinalsWithScoreQuery's scorer: the score of a `to`
    /// document holding the value, None when the occurrences fall outside
    /// min..max (checked only with a bound given)
    fn joined(&self, score_mode: ScoreMode, min: i32, max: i32) -> Option<f32> {
        let do_min_max = min > 1 || max < i32::MAX;
        if do_min_max && (self.occurrences < min || self.occurrences > max) {
            return None;
        }
        Some(match score_mode {
            ScoreMode::None => 1.0,
            ScoreMode::Avg => self.score / self.occurrences as f32,
            _ => self.score,
        })
    }
}

/// JoinUtil.createJoinQuery(joinField, fromQuery, toQuery, searcher,
/// scoreMode, ordinalMap, min, max), rewritten against `reader`: the
/// documents of `to` that join, with their scores before any boost (the
/// query around them applies it). No segment, or a single segment
/// without the field's doc values: no document.
#[allow(clippy::too_many_arguments)]
pub fn create_join_query(
    reader: &mut IndexReader,
    join_field: &str,
    from: &Query,
    to: &Query,
    sim: Similarity,
    score_mode: ScoreMode,
    min: i32,
    max: i32,
) -> Result<Query, BoxErr> {
    create_join_query_shaped(reader, join_field, from, to, sim, score_mode, min, max).map(|(q, _)| q)
}

/// The query JoinUtil.createJoinQuery returns, as its class and
/// Query.toString tell it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinShape {
    /// MatchNoDocsQuery("JoinUtil.createJoinQuery with no segments")
    NoSegments,
    /// MatchNoDocsQuery("JoinUtil.createJoinQuery: no join values")
    NoJoinValues,
    /// GlobalOrdinalsQuery: ScoreMode.None without min or max
    Constant,
    /// GlobalOrdinalsWithScoreQuery
    Scored,
}

impl JoinShape {
    /// MatchNoDocsQuery's reason, for the shapes that match nothing
    pub fn no_match_reason(self) -> Option<&'static str> {
        match self {
            JoinShape::NoSegments => Some("JoinUtil.createJoinQuery with no segments"),
            JoinShape::NoJoinValues => Some("JoinUtil.createJoinQuery: no join values"),
            JoinShape::Constant | JoinShape::Scored => None,
        }
    }
}

/// create_join_query, with the shape of the query it returns
#[allow(clippy::too_many_arguments)]
pub fn create_join_query_shaped(
    reader: &mut IndexReader,
    join_field: &str,
    from: &Query,
    to: &Query,
    sim: Similarity,
    score_mode: ScoreMode,
    min: i32,
    max: i32,
) -> Result<(Query, JoinShape), BoxErr> {
    if reader.leaves.is_empty() {
        return Ok((Query::MatchNone, JoinShape::NoSegments));
    }
    if reader.leaves.len() == 1 && reader.leaves[0].seg.ordinal_dv_by_doc(join_field)?.is_none() {
        return Ok((Query::MatchNone, JoinShape::NoJoinValues));
    }
    let shape = match score_mode == ScoreMode::None && min <= 1 && max == i32::MAX {
        true => JoinShape::Constant,
        false => JoinShape::Scored,
    };
    // ScoreMode.None without min or max: GlobalOrdinalsCollector and
    // GlobalOrdinalsQuery, a constant score; else
    // GlobalOrdinalsWithScoreCollector (NoScore scores 1)
    let mut collected: HashMap<Vec<u8>, Collected> = HashMap::new();
    let from_matches = live_matches_by_leaf(reader, from, sim)?;
    for (leaf, matches) in reader.leaves.iter().zip(&from_matches) {
        // DocValues.getSorted: no values in a segment without the field
        let Some((ords, terms)) = leaf.seg.ordinal_dv_by_doc(join_field)? else { continue };
        for &(doc, score) in matches {
            let Some(&ord) = ords.get(doc as usize).and_then(|o| o.first()) else { continue };
            collected.entry(terms[ord as usize].clone()).or_insert_with(|| Collected::new(score_mode)).add(score_mode, score);
        }
    }
    let to_matches = live_matches_by_leaf(reader, to, sim)?;
    let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
    for (leaf, matches) in reader.leaves.iter().zip(&to_matches) {
        let Some((ords, terms)) = leaf.seg.ordinal_dv_by_doc(join_field)? else { continue };
        let mut docs = Vec::new();
        for &(doc, _) in matches {
            let Some(&ord) = ords.get(doc as usize).and_then(|o| o.first()) else { continue };
            let Some(c) = collected.get(&terms[ord as usize]) else { continue };
            if let Some(score) = c.joined(score_mode, min, max) {
                docs.push((doc, score));
            }
        }
        if !docs.is_empty() {
            by_segment.insert(leaf.seg.seg_name.clone(), docs);
        }
    }
    Ok((Query::DocScores(Arc::new(by_segment)), shape))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(mode: ScoreMode, scores: &[f32]) -> Collected {
        let mut c = Collected::new(mode);
        for &s in scores {
            c.add(mode, s);
        }
        c
    }

    #[test]
    fn scores_by_mode() {
        let scores = [1.0, 3.0, 2.0];
        assert_eq!(collect(ScoreMode::Min, &scores).joined(ScoreMode::Min, 1, i32::MAX), Some(1.0));
        assert_eq!(collect(ScoreMode::Max, &scores).joined(ScoreMode::Max, 1, i32::MAX), Some(3.0));
        assert_eq!(collect(ScoreMode::Total, &scores).joined(ScoreMode::Total, 1, i32::MAX), Some(6.0));
        assert_eq!(collect(ScoreMode::Avg, &scores).joined(ScoreMode::Avg, 1, i32::MAX), Some(2.0));
        assert_eq!(collect(ScoreMode::None, &scores).joined(ScoreMode::None, 1, i32::MAX), Some(1.0));
    }

    #[test]
    fn occurrences_bound_the_join_only_when_given() {
        let c = collect(ScoreMode::Total, &[1.0, 1.0]);
        assert_eq!(c.joined(ScoreMode::Total, 3, i32::MAX), None);
        assert_eq!(c.joined(ScoreMode::Total, 1, 1), None);
        assert_eq!(c.joined(ScoreMode::Total, 2, 2), Some(2.0));
        // no bound: a value collected once still joins
        assert_eq!(collect(ScoreMode::Total, &[0.5]).joined(ScoreMode::Total, 1, i32::MAX), Some(0.5));
    }
}
