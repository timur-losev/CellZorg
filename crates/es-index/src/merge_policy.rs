// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/MergePolicyConfig.java
//   server/src/main/java/org/elasticsearch/index/engine/ShuffleForcedMergePolicy.java
//   server/src/main/java/org/elasticsearch/index/engine/PrunePostingsMergePolicy.java
//   server/src/main/java/org/elasticsearch/index/engine/PruningMergePolicy.java
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java
//     (getIndexWriterConfig: the merge policy chain)
//   server/src/main/java/org/elasticsearch/index/shard/IndexShard.java
//     (newEngineConfig: isTimeBasedIndex)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (getTimestampFieldType)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (TIMESERIES_LEAF_READERS_SORTER)
//
// The merge policy an Elasticsearch shard's IndexWriter runs with:
// ShuffleForcedMergePolicy(PruningMergePolicy(SoftDeletesRetentionMergePolicy(
// PrunePostingsMergePolicy(the policy MergePolicyConfig picks)))).
//
// * MergePolicyConfig (index.merge.policy.type unset): the tiered policy
//   with Elasticsearch's defaults (floor 16mb, max_merge_at_once 16,
//   max_merged_segment 5gb, 8 segments per tier, deletes_pct_allowed 20,
//   expunge_deletes_allowed 10), or for a time-based index (an indexed
//   `@timestamp` date field when the shard's engine was configured)
//   LogByteSizeMergePolicy (merge_factor 32, min merge size the 16mb floor,
//   max merge size 100gb), which only merges adjacent segments; both with
//   index.compound_format "1gb" (noCFSRatio 1.0, max CFS segment size 1gb).
// * PrunePostingsMergePolicy: a merge keeps the `_id` postings of the
//   documents live in each input only (the writer applies it).
// * SoftDeletesRetentionMergePolicy: applied by the writer
//   (WriterConfig.retention_field).
// * PruningMergePolicy: a merge keeps the recovery source of the documents
//   the retention query matches only (the writer applies it): with
//   synthetic recovery source the `_recovery_source_size` doc values, else
//   the `_recovery_source` stored field and its doc values marker.
// * ShuffleForcedMergePolicy: the segments of a forced merge (and of a
//   forced-deletes merge) are sorted by name and interleaved oldest/newest,
//   the smaller of each pair first; the merged segment records
//   es.shuffle_merge in its diagnostics.

use std::collections::{HashMap, HashSet};

use core_codec_lucene::index_writer::{MergePolicy, PolicyMerge};
use core_codec_lucene::log_merge_policy::LogByteSizeMergePolicy;
use core_codec_lucene::merge_policy::{mb_to_bytes, OneMerge, SegmentStat, TieredMergePolicy};
use es_data::mapping::{LeafKind, Mapping};

/// MergePolicyConfig.DEFAULT_MAX_MERGE_AT_ONCE
pub const DEFAULT_MAX_MERGE_AT_ONCE: i32 = 16;
/// MergePolicyConfig.DEFAULT_FLOOR_SEGMENT (16mb)
pub const DEFAULT_FLOOR_SEGMENT_MB: f64 = 16.0;
/// MergePolicyConfig.DEFAULT_MAX_MERGED_SEGMENT (5gb)
pub const DEFAULT_MAX_MERGED_SEGMENT_MB: f64 = 5.0 * 1024.0;
pub const DEFAULT_SEGMENTS_PER_TIER: f64 = 8.0;
pub const DEFAULT_DELETES_PCT_ALLOWED: f64 = 20.0;
pub const DEFAULT_EXPUNGE_DELETES_ALLOWED: f64 = 10.0;
/// index.compound_format's default ("1gb")
pub const DEFAULT_COMPOUND_FORMAT_MB: f64 = 1024.0;
/// MergePolicyConfig.DEFAULT_MERGE_FACTOR (the time-based policy's)
pub const DEFAULT_MERGE_FACTOR: i32 = 32;
/// MergePolicyConfig.DEFAULT_MAX_TIME_BASED_MERGED_SEGMENT (100gb)
pub const DEFAULT_MAX_TIME_BASED_MERGED_SEGMENT_MB: f64 = 100.0 * 1024.0;
/// DataStream.TIMESTAMP_FIELD_NAME
const TIMESTAMP_FIELD: &str = "@timestamp";

const SHUFFLE_MERGE_KEY: &str = "es.shuffle_merge";
const ID_FIELD: &str = "_id";

/// IndexShard's isTimeBasedIndex: MappingLookup.getTimestampFieldType is
/// set, i.e. `@timestamp` is a date field with points or a doc values
/// skipper.
pub fn is_time_based(mapping: &Mapping) -> bool {
    mapping.lookup(TIMESTAMP_FIELD).is_some_and(|f| {
        matches!(f.kind, LeafKind::Date { .. }) && (mapping.indexes_terms_or_points(f) || mapping.doc_values_skip_index(f))
    })
}

/// DataStream.TIMESERIES_LEAF_READERS_SORTER, the leaf sorter of a
/// time-based index's readers: a segment's `@timestamp` maximum, from its
/// doc values skipper (a RANGE skip index) or else its points; a segment
/// with neither sorts last. The readers sort in descending order of it.
pub fn timeseries_leaf_key(seg: &core_codec_lucene::reader::SegmentHandle) -> Result<std::cmp::Reverse<i64>, core_codec_lucene::reader::BoxErr> {
    if seg.field(TIMESTAMP_FIELD).is_some_and(|f| f.doc_values_skip_index == 1) {
        if let Some(skipper) = seg.dv_skipper(TIMESTAMP_FIELD)? {
            return Ok(std::cmp::Reverse(skipper.max_value));
        }
    }
    Ok(std::cmp::Reverse(match seg.point_bounds(TIMESTAMP_FIELD)? {
        // LongPoint.decodeDimension of the max packed value
        Some((_, max)) => core_codec_lucene::segment_writer::sortable_bytes_to_long(&max),
        None => i64::MIN,
    }))
}

/// The policy MergePolicyConfig picks.
#[derive(Debug, Clone)]
enum Base {
    Tiered(TieredMergePolicy),
    TimeBased(LogByteSizeMergePolicy),
}

/// The shard's merge policy chain.
#[derive(Debug, Clone)]
pub struct EsMergePolicy {
    base: Base,
    /// the numeric doc-values field PruningMergePolicy prunes
    /// (SourceFieldMapper.RECOVERY_SOURCE_SIZE_NAME under synthetic
    /// recovery source, else RECOVERY_SOURCE_NAME)
    prune_numeric_dv: &'static str,
    /// the stored field it prunes (RECOVERY_SOURCE_NAME without synthetic
    /// recovery source)
    prune_stored: Option<&'static str>,
    /// pruneSeqNo: _seq_no's doc values are pruned too (sequence numbers
    /// disabled, which takes DOC_VALUES_ONLY)
    prune_seq_no: bool,
}

impl Default for EsMergePolicy {
    fn default() -> Self {
        EsMergePolicy::new(false)
    }
}

impl EsMergePolicy {
    /// MergePolicyConfig.getMergePolicy(isTimeBasedIndex) with every
    /// index.merge.policy.* setting and index.compound_format at its default.
    pub fn new(time_based: bool) -> Self {
        if time_based {
            let log = LogByteSizeMergePolicy {
                merge_factor: DEFAULT_MERGE_FACTOR,
                min_merge_size: mb_to_bytes(DEFAULT_FLOOR_SEGMENT_MB),
                max_merge_size: mb_to_bytes(DEFAULT_MAX_TIME_BASED_MERGED_SEGMENT_MB),
                no_cfs_ratio: 1.0,
                max_cfs_segment_size: mb_to_bytes(DEFAULT_COMPOUND_FORMAT_MB),
                ..LogByteSizeMergePolicy::default()
            };
            return EsMergePolicy { base: Base::TimeBased(log), ..EsMergePolicy::pruning(false) };
        }
        let tiered = TieredMergePolicy {
            max_merge_at_once: DEFAULT_MAX_MERGE_AT_ONCE,
            max_merged_segment_bytes: mb_to_bytes(DEFAULT_MAX_MERGED_SEGMENT_MB),
            floor_segment_bytes: mb_to_bytes(DEFAULT_FLOOR_SEGMENT_MB),
            segs_per_tier: DEFAULT_SEGMENTS_PER_TIER,
            force_merge_deletes_pct_allowed: DEFAULT_EXPUNGE_DELETES_ALLOWED,
            deletes_pct_allowed: DEFAULT_DELETES_PCT_ALLOWED,
            // CompoundFileThreshold.configure for a byte size
            no_cfs_ratio: 1.0,
            max_cfs_segment_size: mb_to_bytes(DEFAULT_COMPOUND_FORMAT_MB),
            ..TieredMergePolicy::default()
        };
        EsMergePolicy { base: Base::Tiered(tiered), ..EsMergePolicy::pruning(false) }
    }

    /// The fields PruningMergePolicy prunes, with or without synthetic
    /// recovery source (InternalEngine.getIndexWriterConfig).
    fn pruning(synthetic: bool) -> EsMergePolicy {
        let (prune_numeric_dv, prune_stored) = match synthetic {
            true => (es_data::synthetic::RECOVERY_SOURCE_SIZE, None),
            false => (es_data::document::RECOVERY_SOURCE, Some(es_data::document::RECOVERY_SOURCE)),
        };
        EsMergePolicy { base: Base::Tiered(TieredMergePolicy::default()), prune_numeric_dv, prune_stored, prune_seq_no: false }
    }

    /// InternalEngine.getIndexWriterConfig: PruningMergePolicy prunes
    /// _seq_no where sequence numbers are disabled and _seq_no has doc
    /// values only.
    pub fn with_seq_no_pruning(self, prune_seq_no: bool) -> Self {
        EsMergePolicy { prune_seq_no, ..self }
    }

    /// InternalEngine.getIndexWriterConfig: PruningMergePolicy prunes the
    /// recovery source size of an index with synthetic recovery source.
    pub fn with_synthetic_recovery_source(self, synthetic: bool) -> Self {
        EsMergePolicy { base: self.base, ..EsMergePolicy::pruning(synthetic) }
    }
}

/// ShuffleForcedMergePolicy.interleaveList: sorted by name (older
/// first), then the oldest and the newest remaining, the smaller first.
fn interleave(mut names: OneMerge, size_of: &HashMap<&str, i64>) -> OneMerge {
    names.sort();
    let mut out = Vec::with_capacity(names.len());
    let (mut left, mut right) = (0usize, names.len());
    while left < right {
        right -= 1;
        if left == right {
            out.push(names[left].clone());
        } else {
            let (l, r) = (&names[left], &names[right]);
            if size_of[l.as_str()] < size_of[r.as_str()] {
                out.push(l.clone());
                out.push(r.clone());
            } else {
                out.push(r.clone());
                out.push(l.clone());
            }
        }
        left += 1;
    }
    out
}

impl EsMergePolicy {
    /// ShuffleForcedMergePolicy.wrap
    fn shuffle(merges: Vec<OneMerge>, infos: &[SegmentStat]) -> Vec<PolicyMerge> {
        let size_of: HashMap<&str, i64> = infos.iter().map(|i| (i.name.as_str(), i.size_in_bytes)).collect();
        merges
            .into_iter()
            .map(|m| PolicyMerge {
                segments: interleave(m, &size_of),
                diagnostics: vec![(SHUFFLE_MERGE_KEY.to_string(), String::new())],
            })
            .collect()
    }

    /// findForcedDeletesMerges, shuffled
    pub fn find_forced_deletes_merges(&self, infos: &[SegmentStat]) -> Vec<PolicyMerge> {
        let merges = match &self.base {
            Base::Tiered(t) => t.find_forced_deletes_merges(infos, &HashSet::new()),
            Base::TimeBased(l) => l.find_forced_deletes_merges(infos),
        };
        Self::shuffle(merges, infos)
    }
}

impl MergePolicy for EsMergePolicy {
    fn find_merges(&self, infos: &[SegmentStat], merging: &HashSet<String>) -> Vec<PolicyMerge> {
        let merges = match &self.base {
            Base::Tiered(t) => t.find_merges(infos, merging),
            Base::TimeBased(l) => l.find_merges(infos, merging),
        };
        merges.into_iter().map(|segments| PolicyMerge { segments, diagnostics: Vec::new() }).collect()
    }

    fn find_forced_merges(
        &self,
        infos: &[SegmentStat],
        max_segment_count: i32,
        segments_to_merge: &HashMap<String, bool>,
    ) -> Vec<PolicyMerge> {
        let merges = match &self.base {
            Base::Tiered(t) => t.find_forced_merges(infos, max_segment_count, segments_to_merge, &HashSet::new()),
            Base::TimeBased(l) => l.find_forced_merges(infos, max_segment_count, segments_to_merge),
        };
        Self::shuffle(merges, infos)
    }

    fn find_forced_deletes_merges(&self, infos: &[SegmentStat]) -> Vec<PolicyMerge> {
        EsMergePolicy::find_forced_deletes_merges(self, infos)
    }

    fn use_compound_file(&self, infos: &[SegmentStat], merged: &SegmentStat) -> bool {
        match &self.base {
            Base::Tiered(t) => t.use_compound_file(infos, merged),
            Base::TimeBased(l) => l.use_compound_file(infos, merged),
        }
    }

    fn prune_postings_field(&self) -> Option<&str> {
        Some(ID_FIELD)
    }

    fn prune_numeric_dv_fields(&self) -> Vec<&str> {
        let mut fields = vec![self.prune_numeric_dv];
        if self.prune_seq_no {
            fields.push("_seq_no");
        }
        fields
    }

    fn prune_stored_field(&self) -> Option<&str> {
        self.prune_stored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_interleaves_oldest_and_newest() {
        let sizes: HashMap<&str, i64> = [("_0", 10), ("_1", 20), ("_2", 5), ("_3", 30), ("_4", 7)].into();
        let names: OneMerge = ["_3", "_1", "_0", "_4", "_2"].iter().map(|s| s.to_string()).collect();
        // pairs (_0,_4): _4 smaller; (_1,_3): _1 smaller; then _2
        assert_eq!(interleave(names, &sizes), vec!["_4", "_0", "_1", "_3", "_2"]);
        // equal sizes: the right one first
        let sizes: HashMap<&str, i64> = [("_0", 10), ("_1", 10)].into();
        assert_eq!(interleave(vec!["_0".into(), "_1".into()], &sizes), vec!["_1", "_0"]);
    }

    #[test]
    fn names_sort_as_strings() {
        // "_a" (10) sorts after "_9"; "_10" (36) between "_1" and "_2"
        let sizes: HashMap<&str, i64> = [("_9", 1), ("_a", 2), ("_10", 3)].into();
        let out = interleave(vec!["_a".into(), "_9".into(), "_10".into()], &sizes);
        // sorted: _10, _9, _a -> pair (_10, _a): _a smaller; then _9
        assert_eq!(out, vec!["_a", "_10", "_9"]);
    }
}
