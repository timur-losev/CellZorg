// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/TieredMergePolicy.java
//   lucene/core/src/java/org/apache/lucene/index/MergePolicy.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// TieredMergePolicy's merge selection over a snapshot of the segments
// (natural merges, forced merges, forced-deletes merges) and MergePolicy's
// compound-file decision. A segment is described by what the policy reads
// of it: its name, SegmentCommitInfo.sizeInBytes() (every file, update
// generations included), maxDoc, the deletes the merge would reclaim
// (IndexWriter.numDeletesToMerge, which a soft-deletes retention policy
// lowers by the deleted documents it keeps) and whether it is a compound
// segment. Segments are named by their segment name; a merge lists them in
// the policy's order.
//
// JVM artifacts not carried over: the MergeContext/IndexWriter callbacks
// (the snapshot carries what they return), MergeSpecification/OneMerge
// objects (plain lists of names), infoStream messages.

use std::collections::{HashMap, HashSet};

/// What the merge policy reads of a segment.
#[derive(Debug, Clone)]
pub struct SegmentStat {
    pub name: String,
    /// SegmentCommitInfo.sizeInBytes()
    pub size_in_bytes: i64,
    pub max_doc: i32,
    /// MergeContext.numDeletesToMerge
    pub del_to_merge: i32,
    pub compound: bool,
}

/// One merge: segment names, in the order their documents are merged.
pub type OneMerge = Vec<String>;

/// TieredMergePolicy with its settings (the defaults are Lucene's).
#[derive(Debug, Clone)]
pub struct TieredMergePolicy {
    pub max_merge_at_once: i32,
    pub max_merged_segment_bytes: i64,
    pub floor_segment_bytes: i64,
    pub segs_per_tier: f64,
    pub force_merge_deletes_pct_allowed: f64,
    pub deletes_pct_allowed: f64,
    pub target_search_concurrency: i32,
    /// MergePolicy.noCFSRatio
    pub no_cfs_ratio: f64,
    /// MergePolicy.maxCFSSegmentSize
    pub max_cfs_segment_size: i64,
}

impl Default for TieredMergePolicy {
    fn default() -> Self {
        TieredMergePolicy {
            max_merge_at_once: 10,
            max_merged_segment_bytes: 5 * 1024 * 1024 * 1024,
            floor_segment_bytes: 16 * 1024 * 1024,
            segs_per_tier: 8.0,
            force_merge_deletes_pct_allowed: 10.0,
            deletes_pct_allowed: 20.0,
            target_search_concurrency: 1,
            no_cfs_ratio: 0.1,
            max_cfs_segment_size: i64::MAX,
        }
    }
}

/// setMaxMergedSegmentMB/setFloorSegmentMB/setMaxCFSSegmentSizeMB: MB as a
/// double, capped at Long.MAX_VALUE.
pub fn mb_to_bytes(mb: f64) -> i64 {
    let v = mb * 1024.0 * 1024.0;
    if v > i64::MAX as f64 {
        i64::MAX
    } else {
        v as i64
    }
}

#[derive(Debug, Clone)]
struct SizeAndDocs {
    name: String,
    /// size pro-rated by the live documents
    size: i64,
    /// SegmentCommitInfo.sizeInBytes()
    raw: i64,
    del_count: i32,
    max_doc: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergeType {
    Natural,
    ForceMergeDeletes,
}

impl TieredMergePolicy {
    /// MergePolicy.size: the byte size pro-rated by the deletes to merge.
    pub fn size(&self, s: &SegmentStat) -> i64 {
        if s.max_doc <= 0 {
            return s.size_in_bytes;
        }
        let del_ratio = s.del_to_merge as f64 / s.max_doc as f64;
        (s.size_in_bytes as f64 * (1.0 - del_ratio)) as i64
    }

    /// MergePolicy.useCompoundFile for a merged segment `merged` (its
    /// files before any compound packing) among `infos`.
    pub fn use_compound_file(&self, infos: &[SegmentStat], merged: &SegmentStat) -> bool {
        if self.no_cfs_ratio == 0.0 {
            return false;
        }
        let merged_size = self.size(merged);
        if merged_size > self.max_cfs_segment_size {
            return false;
        }
        if self.no_cfs_ratio >= 1.0 {
            return true;
        }
        let total: i64 = infos.iter().map(|i| self.size(i)).sum();
        merged_size as f64 <= self.no_cfs_ratio * total as f64
    }

    /// MergePolicy.isMerged
    fn is_merged(&self, infos: &[SegmentStat], info: &SegmentStat) -> bool {
        info.del_to_merge == 0 && self.use_compound_file(infos, info) == info.compound
    }

    fn floor_size(&self, bytes: i64) -> i64 {
        self.floor_segment_bytes.max(bytes)
    }

    fn max_allowed_docs(&self, total_max_doc: i32, total_del_docs: i32) -> i32 {
        let n = total_max_doc - total_del_docs;
        let d = self.target_search_concurrency;
        // Math.ceilDiv
        let q = n / d;
        if (n % d != 0) && ((n ^ d) >= 0) {
            q + 1
        } else {
            q
        }
    }

    /// getSortedBySegmentSize: largest first, ties by name.
    fn sorted_by_size(&self, infos: &[SegmentStat]) -> Vec<SizeAndDocs> {
        let mut v: Vec<SizeAndDocs> = infos
            .iter()
            .map(|i| SizeAndDocs {
                name: i.name.clone(),
                size: self.size(i),
                raw: i.size_in_bytes,
                del_count: i.del_to_merge,
                max_doc: i.max_doc,
            })
            .collect();
        v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        v
    }

    /// findMerges (natural merges). `merging`: segments already being
    /// merged.
    pub fn find_merges(&self, infos: &[SegmentStat], merging: &HashSet<String>) -> Vec<OneMerge> {
        let mut tot_index_bytes: i64 = 0;
        let mut min_segment_bytes = i64::MAX;
        let mut total_del_docs: i32 = 0;
        let mut total_max_doc: i32 = 0;
        let mut merging_bytes: i64 = 0;

        let mut sorted = self.sorted_by_size(infos);
        sorted.retain(|s| {
            if merging.contains(&s.name) {
                merging_bytes += s.size;
                // its deletes are being reclaimed already
                total_max_doc += s.max_doc - s.del_count;
                min_segment_bytes = min_segment_bytes.min(s.size);
                tot_index_bytes += s.size;
                false
            } else {
                total_del_docs += s.del_count;
                total_max_doc += s.max_doc;
                min_segment_bytes = min_segment_bytes.min(s.size);
                tot_index_bytes += s.size;
                true
            }
        });

        let total_del_pct = 100.0 * total_del_docs as f64 / total_max_doc as f64;
        let mut allowed_del_count = (self.deletes_pct_allowed * total_max_doc as f64 / 100.0) as i32;

        let mut too_big_count = 0;
        let mut concurrency_count = 0;
        let mut allowed_seg_count: f64 = 0.0;
        sorted.retain(|s| {
            let seg_del_pct = 100.0 * s.del_count as f64 / s.max_doc as f64;
            if s.size > self.max_merged_segment_bytes / 2
                && (total_del_pct <= self.deletes_pct_allowed || seg_del_pct <= self.deletes_pct_allowed)
            {
                too_big_count += 1;
                tot_index_bytes -= s.size;
                allowed_del_count -= s.del_count;
                false
            } else {
                if concurrency_count + too_big_count < self.target_search_concurrency - 1 {
                    concurrency_count += 1;
                    allowed_seg_count += 1.0;
                    tot_index_bytes -= s.size;
                }
                true
            }
        });
        allowed_del_count = allowed_del_count.max(0);

        let merge_factor = (self.max_merge_at_once as f64).min(self.segs_per_tier) as i32;
        let mut level_size = min_segment_bytes.max(self.floor_segment_bytes);
        let mut bytes_left = tot_index_bytes;
        loop {
            let seg_count_level = bytes_left as f64 / level_size as f64;
            if seg_count_level < self.segs_per_tier || level_size == self.max_merged_segment_bytes {
                allowed_seg_count += seg_count_level.ceil();
                break;
            }
            allowed_seg_count += self.segs_per_tier;
            bytes_left -= (self.segs_per_tier * level_size as f64) as i64;
            level_size = self.max_merged_segment_bytes.min(level_size.saturating_mul(merge_factor as i64));
        }
        allowed_seg_count = allowed_seg_count.max(self.segs_per_tier);
        allowed_seg_count = allowed_seg_count.max((self.target_search_concurrency - too_big_count) as f64);
        let allowed_doc_count = self.max_allowed_docs(total_max_doc, total_del_docs);

        self.do_find_merges(
            sorted,
            self.max_merged_segment_bytes,
            merge_factor,
            allowed_seg_count as i32,
            allowed_del_count,
            allowed_doc_count,
            MergeType::Natural,
            merging_bytes >= self.max_merged_segment_bytes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn do_find_merges(
        &self,
        sorted_eligible_infos: Vec<SizeAndDocs>,
        max_merged_segment_bytes: i64,
        merge_factor: i32,
        allowed_seg_count: i32,
        allowed_del_count: i32,
        allowed_doc_count: i32,
        merge_type: MergeType,
        max_merge_is_running: bool,
    ) -> Vec<OneMerge> {
        let mut sorted_eligible = sorted_eligible_infos;
        let sizes: HashMap<String, SizeAndDocs> = sorted_eligible.iter().map(|s| (s.name.clone(), s.clone())).collect();
        let mut spec: Vec<OneMerge> = Vec::new();
        if sorted_eligible.is_empty() {
            return spec;
        }
        let mut to_be_merged: HashSet<String> = HashSet::new();
        let mut have_one_large_merge = false;

        loop {
            sorted_eligible.retain(|s| !to_be_merged.contains(&s.name));
            if sorted_eligible.is_empty() {
                return spec;
            }
            let remaining_del_count: i32 = sorted_eligible.iter().map(|c| c.del_count).sum();
            if merge_type == MergeType::Natural
                && sorted_eligible.len() as i32 <= allowed_seg_count
                && remaining_del_count <= allowed_del_count
            {
                return spec;
            }

            let mut best_score: Option<f64> = None;
            let mut best: Option<Vec<String>> = None;
            let mut best_too_large = false;

            for start_idx in 0..sorted_eligible.len() {
                let mut candidate: Vec<String> = Vec::new();
                let mut hit_too_large = false;
                let mut bytes_this_merge: i64 = 0;
                let mut doc_count_this_merge: i64 = 0;
                let mut idx = start_idx;
                while idx < sorted_eligible.len()
                    && (candidate.len() as i32) < self.max_merge_at_once
                    && ((candidate.len() as i32) < merge_factor || bytes_this_merge < self.floor_segment_bytes)
                    && bytes_this_merge < max_merged_segment_bytes
                    && (bytes_this_merge < self.floor_segment_bytes || doc_count_this_merge <= allowed_doc_count as i64)
                {
                    let s = &sorted_eligible[idx];
                    idx += 1;
                    let seg_bytes = s.size;
                    let seg_doc_count = (s.max_doc - s.del_count) as i64;
                    if bytes_this_merge + seg_bytes > max_merged_segment_bytes
                        || (bytes_this_merge > self.floor_segment_bytes
                            && doc_count_this_merge + seg_doc_count > allowed_doc_count as i64)
                    {
                        hit_too_large |= bytes_this_merge + seg_bytes > max_merged_segment_bytes;
                        if !candidate.is_empty() {
                            continue;
                        }
                    }
                    candidate.push(s.name.clone());
                    bytes_this_merge += seg_bytes;
                    doc_count_this_merge += seg_doc_count;
                }

                let max_candidate = &sizes[&candidate[0]];
                if !hit_too_large
                    && merge_type == MergeType::Natural
                    && (bytes_this_merge as f64) < max_candidate.size as f64 * 1.5
                    && (max_candidate.del_count as f64) < max_candidate.max_doc as f64 * self.deletes_pct_allowed / 100.0
                {
                    continue;
                }
                if candidate.len() == 1 && max_candidate.del_count == 0 {
                    continue;
                }
                if best_score.is_some() && !hit_too_large && (candidate.len() as i32) < merge_factor {
                    break;
                }
                let score = self.score(&candidate, hit_too_large, &sizes);
                if best_score.is_none_or(|b| score < b) && (!hit_too_large || !max_merge_is_running) {
                    best = Some(candidate);
                    best_score = Some(score);
                    best_too_large = hit_too_large;
                }
            }

            let Some(best) = best else {
                return spec;
            };
            if !have_one_large_merge || !best_too_large || merge_type == MergeType::ForceMergeDeletes {
                have_one_large_merge |= best_too_large;
                spec.push(best.clone());
            }
            to_be_merged.extend(best);
        }
    }

    /// score: lower is better.
    fn score(
        &self,
        candidate: &[String],
        hit_too_large: bool,
        sizes: &HashMap<String, SizeAndDocs>,
    ) -> f64 {
        let mut tot_before: i64 = 0;
        let mut tot_after: i64 = 0;
        let mut tot_after_floored: i64 = 0;
        for name in candidate {
            let seg_bytes = sizes[name].size;
            tot_after += seg_bytes;
            tot_after_floored += self.floor_size(seg_bytes);
            tot_before += sizes[name].raw;
        }
        let skew = if hit_too_large {
            let merge_factor = (self.max_merge_at_once as f64).min(self.segs_per_tier) as i32;
            1.0 / merge_factor as f64
        } else {
            self.floor_size(sizes[&candidate[0]].size) as f64 / tot_after_floored as f64
        };
        let mut merge_score = skew;
        merge_score *= (tot_after as f64).powf(0.05);
        let non_del_ratio = tot_after as f64 / tot_before as f64;
        merge_score *= non_del_ratio.powi(2);
        merge_score
    }

    /// findForcedMerges. `segments_to_merge`: name -> whether the segment
    /// was in the index when the forced merge started (false: produced by
    /// it); segments missing from it are not merged.
    pub fn find_forced_merges(
        &self,
        infos: &[SegmentStat],
        max_segment_count: i32,
        segments_to_merge: &HashMap<String, bool>,
        merging: &HashSet<String>,
    ) -> Vec<OneMerge> {
        let mut sorted = self.sorted_by_size(infos);
        let mut total_merge_bytes: i64 = 0;
        let mut force_merge_running = false;
        sorted.retain(|s| match segments_to_merge.get(&s.name) {
            None => false,
            Some(_) if merging.contains(&s.name) => {
                force_merge_running = true;
                false
            }
            Some(_) => {
                total_merge_bytes += s.size;
                true
            }
        });

        let mut max_merge_bytes = self.max_merged_segment_bytes;
        if max_segment_count == 1 {
            max_merge_bytes = i64::MAX;
        } else if max_segment_count != i32::MAX {
            max_merge_bytes =
                ((total_merge_bytes as f64 / max_segment_count as f64) as i64).max(self.max_merged_segment_bytes);
            max_merge_bytes = (max_merge_bytes as f64 * 1.25) as i64;
        }

        let mut found_deletes = false;
        sorted.retain(|s| {
            let is_original = segments_to_merge.get(&s.name).copied();
            if s.del_count != 0 {
                if is_original == Some(true) {
                    found_deletes = true;
                }
                return true;
            }
            let mut keep = true;
            if max_segment_count == i32::MAX && is_original == Some(false) {
                keep = false;
            }
            if max_segment_count != i32::MAX && s.size >= max_merge_bytes {
                keep = false;
            }
            keep
        });

        if sorted.is_empty() {
            return Vec::new();
        }

        if !found_deletes {
            let info_zero = &sorted[0].name;
            let info_zero_stat = infos.iter().find(|i| &i.name == info_zero).expect("listed");
            if (max_segment_count != i32::MAX && max_segment_count > 1 && sorted.len() as i32 <= max_segment_count)
                || (max_segment_count == 1
                    && sorted.len() == 1
                    && (segments_to_merge.contains_key(info_zero) || self.is_merged(infos, info_zero_stat)))
            {
                return Vec::new();
            }
        }

        let starting_segment_count = sorted.len();
        if force_merge_running {
            return Vec::new();
        }

        if max_segment_count == 1 && total_merge_bytes < max_merge_bytes {
            return vec![sorted.iter().map(|s| s.name.clone()).collect()];
        }

        let mut spec: Vec<OneMerge> = Vec::new();
        let mut index = starting_segment_count as isize - 1;
        let mut resulting_segments = starting_segment_count as i32;
        loop {
            let mut candidate: Vec<String> = Vec::new();
            let mut current_candidate_bytes: i64 = 0;
            while index >= 0 && resulting_segments > max_segment_count {
                let current = &sorted[index as usize];
                let initial_candidate_size = candidate.len();
                // SegmentCommitInfo.sizeInBytes(), not pro-rated
                let current_segment_size = current.raw;
                if current_candidate_bytes + current_segment_size <= max_merge_bytes || initial_candidate_size < 2 {
                    candidate.push(current.name.clone());
                    index -= 1;
                    current_candidate_bytes += current_segment_size;
                    if initial_candidate_size > 0 {
                        resulting_segments -= 1;
                    }
                } else {
                    break;
                }
            }
            if candidate.len() > 1 && (!force_merge_running || current_candidate_bytes as f64 > 0.7 * max_merge_bytes as f64) {
                spec.push(candidate);
            } else {
                return spec;
            }
        }
    }

    /// findForcedDeletesMerges
    pub fn find_forced_deletes_merges(&self, infos: &[SegmentStat], merging: &HashSet<String>) -> Vec<OneMerge> {
        let mut have_work = false;
        let mut total_del_count = 0;
        for info in infos {
            total_del_count += info.del_to_merge;
            let pct_deletes = 100.0 * info.del_to_merge as f64 / info.max_doc as f64;
            have_work = have_work || (pct_deletes > self.force_merge_deletes_pct_allowed && !merging.contains(&info.name));
        }
        if !have_work {
            return Vec::new();
        }
        let mut sorted = self.sorted_by_size(infos);
        sorted.retain(|s| {
            let pct_deletes = 100.0 * (s.del_count as f64 / s.max_doc as f64);
            !(merging.contains(&s.name) || pct_deletes <= self.force_merge_deletes_pct_allowed)
        });
        let total_max_doc: i32 = infos.iter().map(|i| i.max_doc).sum();
        self.do_find_merges(
            sorted,
            self.max_merged_segment_bytes,
            i32::MAX,
            i32::MAX,
            0,
            self.max_allowed_docs(total_max_doc, total_del_count),
            MergeType::ForceMergeDeletes,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(name: &str, size: i64, max_doc: i32, del: i32) -> SegmentStat {
        SegmentStat { name: name.into(), size_in_bytes: size, max_doc, del_to_merge: del, compound: true }
    }

    fn es_policy() -> TieredMergePolicy {
        TieredMergePolicy {
            max_merge_at_once: 16,
            no_cfs_ratio: 1.0,
            max_cfs_segment_size: mb_to_bytes(1024.0),
            ..TieredMergePolicy::default()
        }
    }

    #[test]
    fn forced_merge_to_one() {
        let p = es_policy();
        let infos = vec![seg("_0", 4000, 3, 0), seg("_1", 3000, 2, 0)];
        let all: HashMap<String, bool> = infos.iter().map(|i| (i.name.clone(), true)).collect();
        // largest first
        assert_eq!(p.find_forced_merges(&infos, 1, &all, &HashSet::new()), vec![vec!["_0", "_1"]]);
        // a single segment without deletes is already merged
        let one = vec![seg("_2", 5000, 5, 0)];
        let all1: HashMap<String, bool> = [("_2".to_string(), true)].into();
        assert!(p.find_forced_merges(&one, 1, &all1, &HashSet::new()).is_empty());
        // with deletes it is rewritten
        let one = vec![seg("_2", 5000, 5, 1)];
        assert_eq!(p.find_forced_merges(&one, 1, &all1, &HashSet::new()), vec![vec!["_2"]]);
    }

    #[test]
    fn few_small_segments_need_no_natural_merge() {
        let p = es_policy();
        let infos: Vec<SegmentStat> = (0..8).map(|i| seg(&format!("_{i}"), 3000, 2, 0)).collect();
        assert!(p.find_merges(&infos, &HashSet::new()).is_empty());
        let infos: Vec<SegmentStat> = (0..9).map(|i| seg(&format!("_{i}"), 3000 + i, 2, 0)).collect();
        // over budget: below the floor size every segment merges at once
        let merges = p.find_merges(&infos, &HashSet::new());
        assert_eq!(merges.len(), 1);
        assert_eq!(merges[0].len(), 9);
    }

    #[test]
    fn compound_decision() {
        let p = es_policy();
        assert!(p.use_compound_file(&[], &seg("_0", 1000, 1, 0)));
        assert!(!p.use_compound_file(&[], &seg("_0", mb_to_bytes(1024.0) + 1, 1, 0)));
    }
}
