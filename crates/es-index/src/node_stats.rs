// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   indices/IndicesService.java (stats, statsByIndex, statsByShard, OldShardsStats)
//   indices/NodeIndicesStats.java (the constructor: the node's totals)
//   index/IndexService.java (getNodeMappingStats)
//   index/mapper/MappingLookup.java (fromMapping, getTotalMapperCount)
//   indices/IndicesModule.java (initBuiltInMetadataMappers)
//
// The statistics of the indices on this node, as the node stats API
// reports them: each shard copy's, each index's mappings, and the
// cumulative counters of the copies this node no longer holds, so that a
// node's totals do not drop when an index is deleted, closed or reopened.

use crate::stats::{
    BulkStats, CommonStats, CommonStatsFlags, Flag, FlushStats, GetStats, IndexingStats, MergeStats, NodeMappingStats,
    RecoveryStats, RefreshStats, SearchStats, ShardStats,
};

/// The metadata mappers every mapping of a standard, logsdb or lookup index
/// holds: IndicesModule.initBuiltInMetadataMappers less the two time-series
/// ones (their parsers build none outside time_series), the slice key's
/// (built only when index slicing is on, which no index of this node is)
/// and the unmapped-fields sink (behind a feature flag that is off). The
/// metadata mappers of modules and plugins are not counted: none is
/// registered here (DIVERGENCES D-0030).
pub const BUILT_IN_METADATA_MAPPERS: i64 = 13;

/// The metadata mappers only a time_series index has (_tsid,
/// _ts_routing_hash).
pub const TIME_SERIES_METADATA_MAPPERS: i64 = 2;

/// IndexService.getNodeMappingStats: the mappers of the index's mapping
/// (1KiB estimated for each), and its copies' segments in their last
/// commits, every one assumed to hold every field.
pub fn node_mapping_stats(num_fields: i64, num_leaves: i64) -> NodeMappingStats {
    NodeMappingStats {
        total_count: num_fields,
        total_estimated_overhead: num_fields * 1024,
        total_segments: num_leaves,
        total_segment_fields: num_leaves * num_fields,
    }
}

/// IndicesService.OldShardsStats: the counters of the shard copies closed
/// on this node, kept in the node's totals.
#[derive(Debug, Default)]
pub struct OldShardsStats {
    search: SearchStats,
    get: GetStats,
    indexing: IndexingStats,
    merge: MergeStats,
    refresh: RefreshStats,
    flush: FlushStats,
    recovery: RecoveryStats,
    bulk: BulkStats,
}

impl OldShardsStats {
    /// The statistics beforeIndexShardClosed reads off a closing copy.
    pub fn flags() -> CommonStatsFlags {
        CommonStatsFlags::from_flags(&[
            Flag::Get,
            Flag::Indexing,
            Flag::Search,
            Flag::Merge,
            Flag::Refresh,
            Flag::Flush,
            Flag::Recovery,
            Flag::Bulk,
        ])
    }

    /// beforeIndexShardClosed, given the closing copy's statistics (those
    /// of `flags()`): the totals only; a closing copy's current searches
    /// (its open scrolls) no longer count.
    pub fn before_index_shard_closed(&mut self, shard: &CommonStats) {
        if let Some(s) = &shard.get {
            self.get.add_totals(s);
        }
        if let Some(s) = &shard.indexing {
            self.indexing.add_totals(s);
        }
        if let Some(s) = &shard.search {
            self.search.add_totals_for_closing_shard(s);
        }
        if let Some(s) = &shard.merge {
            self.merge.add_totals(s);
        }
        if let Some(s) = &shard.refresh {
            self.refresh.add_totals(s);
        }
        if let Some(s) = &shard.flush {
            self.flush.add_totals(s);
        }
        if let Some(s) = &shard.recovery_stats {
            self.recovery.add_totals(s);
        }
        if let Some(s) = &shard.bulk {
            self.bulk.add_totals(s);
        }
    }

    /// IndicesService.stats: the cumulative counters added to the node's
    /// `new CommonStats(flags)`, for each flag set.
    pub fn add_to(&self, stats: &mut CommonStats, flags: &CommonStatsFlags) {
        for flag in flags.get_flags() {
            match flag {
                Flag::Get => stats.get.get_or_insert_with(Default::default).add(&self.get),
                Flag::Indexing => stats.indexing.get_or_insert_with(Default::default).add(&self.indexing),
                Flag::Search => stats.search.get_or_insert_with(Default::default).add(&self.search),
                Flag::Merge => stats.merge.get_or_insert_with(Default::default).add(&self.merge),
                Flag::Refresh => stats.refresh.get_or_insert_with(Default::default).add(&self.refresh),
                Flag::Recovery => stats.recovery_stats.get_or_insert_with(Default::default).add(&self.recovery),
                Flag::Flush => stats.flush.get_or_insert_with(Default::default).add(&self.flush),
                Flag::Bulk => stats.bulk.get_or_insert_with(Default::default).add(&self.bulk),
                _ => {}
            }
        }
    }
}

/// One index's copies on this node, with their statistics by shard id
/// (IndexShardStats, one copy each).
#[derive(Debug)]
pub struct IndexShards {
    pub name: String,
    pub uuid: String,
    pub shards: Vec<(u32, ShardStats)>,
}

/// NodeIndicesStats
#[derive(Debug)]
pub struct NodeIndicesStats {
    /// The node's totals.
    pub stats: CommonStats,
    /// statsByShard: the indices with a copy here, in this node's order.
    pub by_shard: Vec<IndexShards>,
    /// statsByIndex: (name, uuid, the index-level statistics), the mapping
    /// statistics when asked for.
    pub by_index: Vec<(String, String, CommonStats)>,
}

impl NodeIndicesStats {
    /// The constructor: the old shards' counters, then every copy's and
    /// every index's statistics added.
    pub fn new(old_stats: CommonStats, by_index: Vec<(String, String, CommonStats)>, by_shard: Vec<IndexShards>) -> Self {
        let mut stats = old_stats;
        for index in &by_shard {
            for (_, shard) in &index.shards {
                stats.add(&shard.common_stats);
            }
        }
        for (_, _, index_stats) in &by_index {
            stats.add(index_stats);
        }
        NodeIndicesStats { stats, by_shard, by_index }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{IndexingStatsTotals, SearchStatsTotals};

    #[test]
    fn closed_copies_keep_their_totals() {
        let mut old = OldShardsStats::default();
        let mut shard = CommonStats::new(&OldShardsStats::flags());
        shard.get.as_mut().unwrap().exists_count = 3;
        shard.get.as_mut().unwrap().current = 1;
        shard.indexing.as_mut().unwrap().total = IndexingStatsTotals { index_count: 5, ..Default::default() };
        shard.search.as_mut().unwrap().total = SearchStatsTotals { query_count: 2, ..Default::default() };
        shard.search.as_mut().unwrap().open_contexts = 4;
        old.before_index_shard_closed(&shard);
        old.before_index_shard_closed(&shard);

        // the node asks for docs and get only: the other counters stay out
        let flags = CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Get]);
        let mut node = CommonStats::new(&flags);
        old.add_to(&mut node, &flags);
        let get = node.get.as_ref().unwrap();
        assert_eq!(get.exists_count, 6);
        // GetStats.addTotals keeps the in-flight gets, and add counts them
        // again (as Elasticsearch does)
        assert_eq!(get.current, 4);
        assert!(node.indexing.is_none() && node.search.is_none());

        let mut all = CommonStats::new(&CommonStatsFlags::all());
        old.add_to(&mut all, &CommonStatsFlags::all());
        assert_eq!(all.indexing.as_ref().unwrap().total.index_count, 10);
        assert_eq!(all.search.as_ref().unwrap().total.query_count, 4);
        assert_eq!(all.search.as_ref().unwrap().open_contexts, 0);
    }

    #[test]
    fn mapping_stats_estimate_a_kib_per_mapper() {
        let stats = node_mapping_stats(21, 3);
        assert_eq!(stats.total_estimated_overhead, 21 * 1024);
        assert_eq!(stats.total_segment_fields, 63);
    }
}
