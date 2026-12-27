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
    if reader.leaves.is_empty() {
        return Ok(Query::MatchNone);
    }
    if reader.leaves.len() == 1 && reader.leaves[0].seg.ordinal_dv_by_doc(join_field)?.is_none() {
        return Ok(Query::MatchNone);
    }
    // ScoreMode.None without min or max: GlobalOrdinalsCollector and
    // GlobalOrdinalsQuery, a constant score; else
    // GlobalOrdinalsWithScoreCollector (NoScore scores 1)
    let do_min_max = min > 1 || max < i32::MAX;
    let unset = match score_mode {
        ScoreMode::Min => f32::INFINITY,
        ScoreMode::Max => f32::NEG_INFINITY,
        _ => 0.0,
    };
    let mut collected: HashMap<Vec<u8>, Collected> = HashMap::new();
    let from_matches = live_matches_by_leaf(reader, from, sim)?;
    for (leaf, matches) in reader.leaves.iter().zip(&from_matches) {
        // DocValues.getSorted: no values in a segment without the field
        let Some((ords, terms)) = leaf.seg.ordinal_dv_by_doc(join_field)? else { continue };
        for &(doc, score) in matches {
            let Some(&ord) = ords.get(doc as usize).and_then(|o| o.first()) else { continue };
            let entry = collected.entry(terms[ord as usize].clone()).or_insert(Collected { score: unset, occurrences: 0 });
            entry.score = match score_mode {
                ScoreMode::Min => entry.score.min(score),
                ScoreMode::Max => entry.score.max(score),
                ScoreMode::Total | ScoreMode::Avg => entry.score + score,
                ScoreMode::None => entry.score,
            };
            entry.occurrences += 1;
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
            // GlobalOrdinalsWithScoreCollector.match
            if do_min_max && (c.occurrences < min || c.occurrences > max) {
                continue;
            }
            let score = match score_mode {
                ScoreMode::None => 1.0,
                ScoreMode::Avg => c.score / c.occurrences as f32,
                _ => c.score,
            };
            docs.push((doc, score));
        }
        if !docs.is_empty() {
            by_segment.insert(leaf.seg.seg_name.clone(), docs);
        }
    }
    Ok(Query::DocScores(Arc::new(by_segment)))
}
