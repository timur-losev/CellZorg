// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/index/LogMergePolicy.java
//   lucene/core/src/java/org/apache/lucene/index/LogByteSizeMergePolicy.java
//   lucene/core/src/java/org/apache/lucene/index/MergePolicy.java (size, isMerged, useCompoundFile)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// LogByteSizeMergePolicy: segments are grouped into levels by the log of
// their byte size (base mergeFactor); within a level, runs of mergeFactor
// adjacent segments merge. Unlike TieredMergePolicy it only ever merges
// adjacent segments, so segments of data indexed in time order keep
// disjoint time ranges (why Elasticsearch picks it for time-based indices).
// Sizes are byte sizes pro-rated by the deletes a merge would reclaim
// (calibrateSizeByDeletes). The snapshot types are merge_policy's.
//
// JVM artifacts not carried over: MergeContext callbacks (the snapshot
// carries what they return), MergeSpecification/OneMerge objects, the
// infoStream messages, toString.

use std::collections::{HashMap, HashSet};

use crate::merge_policy::{OneMerge, SegmentStat};

/// LogMergePolicy.LEVEL_LOG_SPAN
const LEVEL_LOG_SPAN: f64 = 0.75;

/// LogByteSizeMergePolicy with its settings (the defaults are Lucene's).
#[derive(Debug, Clone)]
pub struct LogByteSizeMergePolicy {
    pub merge_factor: i32,
    /// minMergeSize: segments below it share the lowest level
    pub min_merge_size: i64,
    /// maxMergeSize: natural merges stay below it
    pub max_merge_size: i64,
    pub max_merge_size_for_forced_merge: i64,
    pub max_merge_docs: i32,
    pub calibrate_size_by_deletes: bool,
    pub target_search_concurrency: i32,
    /// MergePolicy.noCFSRatio
    pub no_cfs_ratio: f64,
    /// MergePolicy.maxCFSSegmentSize
    pub max_cfs_segment_size: i64,
}

impl Default for LogByteSizeMergePolicy {
    fn default() -> Self {
        LogByteSizeMergePolicy {
            merge_factor: 10,
            // DEFAULT_MIN_MERGE_MB 16, DEFAULT_MAX_MERGE_MB 2048
            min_merge_size: 16 * 1024 * 1024,
            max_merge_size: 2048 * 1024 * 1024,
            // (long) (Long.MAX_VALUE * 1024 * 1024) saturates
            max_merge_size_for_forced_merge: i64::MAX,
            max_merge_docs: i32::MAX,
            calibrate_size_by_deletes: true,
            target_search_concurrency: 1,
            no_cfs_ratio: 0.1,
            max_cfs_segment_size: i64::MAX,
        }
    }
}

/// Math.ceilDiv for ints
fn ceil_div(n: i32, d: i32) -> i32 {
    let q = n / d;
    if (n % d != 0) && ((n ^ d) >= 0) {
        q + 1
    } else {
        q
    }
}

impl LogByteSizeMergePolicy {
    /// LogByteSizeMergePolicy.size = sizeBytes: MergePolicy.size (pro-rated
    /// by the deletes to merge) when calibrating by deletes.
    pub fn size(&self, s: &SegmentStat) -> i64 {
        if !self.calibrate_size_by_deletes || s.max_doc <= 0 {
            return s.size_in_bytes;
        }
        let del_ratio = s.del_to_merge as f64 / s.max_doc as f64;
        (s.size_in_bytes as f64 * (1.0 - del_ratio)) as i64
    }

    /// LogMergePolicy.sizeDocs
    fn size_docs(&self, s: &SegmentStat) -> i64 {
        if self.calibrate_size_by_deletes {
            s.max_doc as i64 - s.del_to_merge as i64
        } else {
            s.max_doc as i64
        }
    }

    /// MergePolicy.useCompoundFile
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

    /// MergePolicy.isMerged(infos, info)
    fn is_merged_info(&self, infos: &[SegmentStat], info: &SegmentStat) -> bool {
        info.del_to_merge <= 0 && self.use_compound_file(infos, info) == info.compound
    }

    /// LogMergePolicy.isMerged(infos, maxNumSegments, segmentsToMerge)
    fn is_merged(&self, infos: &[SegmentStat], max_num_segments: i32, segments_to_merge: &HashMap<String, bool>) -> bool {
        let mut num_to_merge = 0;
        let mut merge_info: Option<&SegmentStat> = None;
        let mut segment_is_original = false;
        let mut i = 0;
        while i < infos.len() && num_to_merge <= max_num_segments {
            if let Some(&original) = segments_to_merge.get(&infos[i].name) {
                segment_is_original = original;
                num_to_merge += 1;
                merge_info = Some(&infos[i]);
            }
            i += 1;
        }
        num_to_merge <= max_num_segments
            && (num_to_merge != 1 || !segment_is_original || self.is_merged_info(infos, merge_info.expect("one to merge")))
    }

    fn names(infos: &[SegmentStat], from: usize, to: usize) -> OneMerge {
        infos[from..to].iter().map(|s| s.name.clone()).collect()
    }

    /// findForcedMergesSizeLimit: some segment is too large; merge the runs
    /// between too-large segments, mergeFactor at a time from the end.
    fn find_forced_merges_size_limit(&self, infos: &[SegmentStat], mut last: usize) -> Vec<OneMerge> {
        let mut spec = Vec::new();
        let mut start = last as isize - 1;
        while start >= 0 {
            let info = &infos[start as usize];
            if self.size(info) > self.max_merge_size_for_forced_merge || self.size_docs(info) > self.max_merge_docs as i64 {
                // the segments after it, unless a single one already merged
                if last as isize - start - 1 > 1
                    || (start != last as isize - 1 && !self.is_merged_info(infos, &infos[start as usize + 1]))
                {
                    spec.push(Self::names(infos, start as usize + 1, last));
                }
                last = start as usize;
            } else if last as isize - start == self.merge_factor as isize {
                spec.push(Self::names(infos, start as usize, last));
                last = start as usize;
            }
            start -= 1;
        }
        // the remaining run
        if last > 0 {
            start += 1;
            if start + 1 < last as isize || !self.is_merged_info(infos, &infos[start as usize]) {
                spec.push(Self::names(infos, start as usize, last));
            }
        }
        spec
    }

    /// findForcedMergesMaxNumSegments: mergeFactor at a time from the end,
    /// then one last merge down to the count (the cheapest window that is
    /// not much larger than the segment before it).
    fn find_forced_merges_max_num_segments(&self, infos: &[SegmentStat], max_num_segments: i32, mut last: usize) -> Vec<OneMerge> {
        let mut spec = Vec::new();
        let factor = self.merge_factor as usize;
        while last as i64 - max_num_segments as i64 + 1 >= factor as i64 {
            spec.push(Self::names(infos, last - factor, last));
            last -= factor;
        }
        if spec.is_empty() {
            if max_num_segments == 1 {
                if last > 1 || !self.is_merged_info(infos, &infos[0]) {
                    spec.push(Self::names(infos, 0, last));
                }
            } else if last as i64 > max_num_segments as i64 {
                let final_merge_size = last - max_num_segments as usize + 1;
                let mut best_size = 0i64;
                let mut best_start = 0usize;
                for i in 0..(last - final_merge_size + 1) {
                    let sum_size: i64 = (0..final_merge_size).map(|j| self.size(&infos[j + i])).sum();
                    if i == 0 || (sum_size < 2 * self.size(&infos[i - 1]) && sum_size < best_size) {
                        best_start = i;
                        best_size = sum_size;
                    }
                }
                spec.push(Self::names(infos, best_start, best_start + final_merge_size));
            }
        }
        spec
    }

    /// LogMergePolicy.findForcedMerges
    pub fn find_forced_merges(
        &self,
        infos: &[SegmentStat],
        max_num_segments: i32,
        segments_to_merge: &HashMap<String, bool>,
    ) -> Vec<OneMerge> {
        if self.is_merged(infos, max_num_segments, segments_to_merge) {
            return Vec::new();
        }
        // the last segment to merge (segments flushed since stay out)
        let mut last = infos.len();
        while last > 0 {
            last -= 1;
            if segments_to_merge.contains_key(&infos[last].name) {
                last += 1;
                break;
            }
        }
        if last == 0 {
            return Vec::new();
        }
        if max_num_segments == 1 && last == 1 && self.is_merged_info(infos, &infos[0]) {
            return Vec::new();
        }
        let any_too_large = infos[..last].iter().any(|info| {
            self.size(info) > self.max_merge_size_for_forced_merge || self.size_docs(info) > self.max_merge_docs as i64
        });
        if any_too_large {
            self.find_forced_merges_size_limit(infos, last)
        } else {
            self.find_forced_merges_max_num_segments(infos, max_num_segments, last)
        }
    }

    /// LogMergePolicy.findForcedDeletesMerges: runs of adjacent segments
    /// with deletes, at most mergeFactor long.
    pub fn find_forced_deletes_merges(&self, infos: &[SegmentStat]) -> Vec<OneMerge> {
        let mut spec = Vec::new();
        let mut first: Option<usize> = None;
        for (i, info) in infos.iter().enumerate() {
            if info.del_to_merge > 0 {
                match first {
                    None => first = Some(i),
                    Some(f) if i - f == self.merge_factor as usize => {
                        spec.push(Self::names(infos, f, i));
                        first = Some(i);
                    }
                    Some(_) => {}
                }
            } else if let Some(f) = first {
                spec.push(Self::names(infos, f, i));
                first = None;
            }
        }
        if let Some(f) = first {
            spec.push(Self::names(infos, f, infos.len()));
        }
        spec
    }

    /// LogMergePolicy.findMerges. `merging`: segments a running merge holds.
    pub fn find_merges(&self, infos: &[SegmentStat], merging: &HashSet<String>) -> Vec<OneMerge> {
        let n = infos.len();
        // float arithmetic as in Java: level = (float) log(size) / norm
        let norm = (self.merge_factor as f64).ln() as f32;
        let mut levels: Vec<f32> = Vec::with_capacity(n);
        let mut total_doc_count: i32 = 0;
        for info in infos {
            // int += long narrows
            total_doc_count = (total_doc_count as i64 + self.size_docs(info)) as i32;
            let size = self.size(info).max(1);
            levels.push(((size as f64).ln() as f32) / norm);
        }
        let level_floor: f32 =
            if self.min_merge_size <= 0 { 0.0 } else { ((self.min_merge_size as f64).ln() / norm as f64) as f32 };

        let mut spec: Vec<OneMerge> = Vec::new();
        // the highest level at or after each position
        let mut max_levels = vec![-1.0f32; n + 1];
        for i in (0..n).rev() {
            max_levels[i] = levels[i].max(max_levels[i + 1]);
        }
        let max_merge_docs = self.max_merge_docs.min(ceil_div(total_doc_count, self.target_search_concurrency)) as i64;
        let mut start = 0usize;
        while start < n {
            let max_level = max_levels[start];
            let level_bottom: f32 = if max_level > level_floor {
                (max_level as f64 - LEVEL_LOG_SPAN) as f32
            } else {
                // all segments below the floor share one level
                (max_level as f64 - 2.0 * LEVEL_LOG_SPAN) as f32
            };
            // the last segment of this level
            let mut upto = n as isize - 1;
            while upto >= start as isize {
                if levels[upto as usize] >= level_bottom {
                    break;
                }
                upto -= 1;
            }
            let mut end = start + self.merge_factor as usize;
            while end as isize <= 1 + upto {
                let mut any_merging = false;
                let mut merge_size = 0i64;
                let mut merge_docs = 0i64;
                let mut i = start;
                while i < end {
                    let info = &infos[i];
                    if merging.contains(&info.name) {
                        any_merging = true;
                        break;
                    }
                    let segment_size = self.size(info);
                    let segment_docs = self.size_docs(info);
                    if merge_size + segment_size > self.max_merge_size || merge_docs + segment_docs > max_merge_docs {
                        // a segment too large alone is passed over
                        end = if i == start { i + 1 } else { i };
                        break;
                    }
                    merge_size += segment_size;
                    merge_docs += segment_docs;
                    i += 1;
                }
                if end - start >= self.merge_factor as usize
                    && self.min_merge_size < self.max_merge_size
                    && merge_size < self.min_merge_size
                    && !any_merging
                {
                    // a merge of small segments takes in more of them, up
                    // to the minimum merge size
                    while (end as isize) < 1 + upto {
                        let info = &infos[end];
                        if merging.contains(&info.name) {
                            any_merging = true;
                            break;
                        }
                        let segment_size = self.size(info);
                        let segment_docs = self.size_docs(info);
                        if merge_size + segment_size > self.min_merge_size || merge_docs + segment_docs > max_merge_docs {
                            break;
                        }
                        merge_size += segment_size;
                        merge_docs += segment_docs;
                        end += 1;
                    }
                }
                if !(any_merging || end - start <= 1) {
                    spec.push(Self::names(infos, start, end));
                }
                start = end;
                end = start + self.merge_factor as usize;
            }
            start = (1 + upto) as usize;
        }
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(name: &str, size: i64) -> SegmentStat {
        SegmentStat { name: name.into(), size_in_bytes: size, max_doc: 1, del_to_merge: 0, compound: true }
    }

    #[test]
    fn merges_adjacent_runs_of_merge_factor() {
        let p = LogByteSizeMergePolicy { merge_factor: 3, ..Default::default() };
        let infos: Vec<SegmentStat> = (0..7).map(|i| seg(&format!("_{i}"), 1000)).collect();
        // all below the floor: one level; runs of three, small merges take in
        // more segments up to the minimum merge size
        let merges = p.find_merges(&infos, &HashSet::new());
        assert_eq!(merges, vec![(0..7).map(|i| format!("_{i}")).collect::<Vec<_>>()]);
        // too few segments
        assert!(p.find_merges(&infos[..2], &HashSet::new()).is_empty());
        // a running merge holds the first segment: that window is skipped
        let merging: HashSet<String> = ["_0".to_string()].into();
        assert_eq!(p.find_merges(&infos, &merging), vec![vec!["_3", "_4", "_5", "_6"]]);
    }

    #[test]
    fn forced_merge_keeps_order() {
        let p = LogByteSizeMergePolicy { merge_factor: 3, no_cfs_ratio: 1.0, ..Default::default() };
        let infos: Vec<SegmentStat> = (0..5).map(|i| seg(&format!("_{i}"), 1000 * (i + 1))).collect();
        let all: HashMap<String, bool> = infos.iter().map(|s| (s.name.clone(), true)).collect();
        // mergeFactor at a time from the end, then down to one
        assert_eq!(p.find_forced_merges(&infos, 1, &all), vec![vec!["_2", "_3", "_4"]]);
        assert_eq!(p.find_forced_merges(&infos[..1], 1, &all), Vec::<OneMerge>::new());
        assert_eq!(p.find_forced_merges(&infos[..2], 1, &all), vec![vec!["_0", "_1"]]);
    }

    #[test]
    fn forced_deletes_merges_take_runs_with_deletes() {
        let p = LogByteSizeMergePolicy::default();
        let mut infos: Vec<SegmentStat> = (0..5).map(|i| seg(&format!("_{i}"), 1000)).collect();
        infos[1].del_to_merge = 1;
        infos[2].del_to_merge = 1;
        infos[4].del_to_merge = 1;
        assert_eq!(p.find_forced_deletes_merges(&infos), vec![vec!["_1", "_2"], vec!["_4"]]);
    }
}
