// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/routing/Murmur3HashFunction.java (hash(String))
//   server/src/main/java/org/elasticsearch/cluster/routing/RoutingFunction.java
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java
//     (fromIndexMetadata, create, shouldUseShardCountModRouting, Unpartitioned)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateIndexService.java
//     (calculateNumRoutingShards)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java (routingFactor)
//   server/src/main/java/org/elasticsearch/index/IndexVersions.java (V_7_0_0, MOD_ROUTING_FUNCTION)
//
// Which shard of an index holds a document. The routing value (the
// document's _routing, else its _id) is hashed as UTF-16 code units in
// little-endian byte order with Murmur3 (seed 0); indices created from
// index version 9.064 on take the hash modulo the shard count, older ones
// go through routing_num_shards and its routing factor. The shard a
// document lands on is a disk contract (other nodes look it up there), so
// both functions are kept exactly, including Math.floorMod's sign rules.
//
// Scope: unpartitioned indices. Routing by source fields (index.routing_path,
// time-series dimensions) and partitioned routing (index.routing_partition_size)
// are refused when the index is opened, never routed approximately.

use core_codec_lucene::string_helper::murmurhash3_x86_32;
use es_codec::index_metadata::IndexMetadata;

/// IndexVersions.V_7_0_0
const V_7_0_0: i32 = 7_000_099;
/// IndexVersions.MOD_ROUTING_FUNCTION
const MOD_ROUTING_FUNCTION: i32 = 9_064_000;

/// Murmur3HashFunction.hash(String): each char as two little-endian bytes.
pub fn murmur3_hash(routing: &str) -> i32 {
    let mut bytes = Vec::with_capacity(routing.len() * 2);
    for unit in routing.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    murmurhash3_x86_32(&bytes, 0)
}

/// MetadataCreateIndexService.calculateNumRoutingShards: the largest
/// numShards * 2^x up to 1024 (at least one split), for indices created on
/// or after 7.0.
pub fn calculate_num_routing_shards(num_shards: i32, index_version_created: i32) -> i32 {
    if index_version_created >= V_7_0_0 {
        let log2_max_num_shards = 10;
        let log2_num_shards = 32 - ((num_shards - 1) as u32).leading_zeros() as i32;
        let num_splits = (log2_max_num_shards - log2_num_shards).max(1);
        num_shards << num_splits
    } else {
        num_shards
    }
}

/// RoutingFunction: a routing hash to a shard number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingFunction {
    /// Math.floorMod(hash, numberOfShards)
    Modulo { number_of_shards: i32 },
    /// Math.floorMod(hash, routingNumShards) / routingFactor
    Legacy { routing_num_shards: i32, routing_factor: i32 },
}

impl RoutingFunction {
    pub fn shard_num(self, hash: i32) -> u32 {
        match self {
            RoutingFunction::Modulo { number_of_shards } => hash.rem_euclid(number_of_shards) as u32,
            RoutingFunction::Legacy { routing_num_shards, routing_factor } => {
                (hash.rem_euclid(routing_num_shards) / routing_factor) as u32
            }
        }
    }
}

/// IndexRouting.Unpartitioned: routing by _id or _routing only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexRouting {
    function: RoutingFunction,
}

impl IndexRouting {
    /// IndexRouting.fromIndexMetadata; the strategies this port does not
    /// implement are an error naming the setting that selects them.
    pub fn from_metadata(meta: &IndexMetadata) -> Result<IndexRouting, String> {
        for key in ["index.routing_path", "index.routing_partition_size"] {
            if meta.settings.contains_key(key) {
                return Err(format!("index setting [{key}] is not supported yet"));
            }
        }
        // a time-series index routes by its dimensions (ExtractFromSource)
        if meta.setting("index.mode") == Some("time_series") {
            return Err("index setting [index.mode] = [time_series] is not supported yet".into());
        }
        let shards = meta.number_of_shards() as i32;
        let created = meta.setting("index.version.created").and_then(|s| s.parse().ok()).unwrap_or(0);
        let function = if created >= MOD_ROUTING_FUNCTION {
            RoutingFunction::Modulo { number_of_shards: shards }
        } else {
            let routing_num_shards = if meta.routing_num_shards > 0 { meta.routing_num_shards } else { shards };
            RoutingFunction::Legacy { routing_num_shards, routing_factor: routing_num_shards / shards }
        };
        Ok(IndexRouting { function })
    }

    /// The routing of a new index created by this node (current version).
    pub fn for_new_index(number_of_shards: u32) -> IndexRouting {
        IndexRouting { function: RoutingFunction::Modulo { number_of_shards: number_of_shards as i32 } }
    }

    /// IdAndRoutingOnly.indexShard / deleteShard / getShard: the shard of a
    /// document with this id and routing.
    pub fn shard_id(&self, id: &str, routing: Option<&str>) -> u32 {
        self.function.shard_num(murmur3_hash(routing.unwrap_or(id)))
    }

    /// Unpartitioned.collectSearchShards: the shard one search routing
    /// value selects.
    pub fn search_shard(&self, routing: &str) -> u32 {
        self.function.shard_num(murmur3_hash(routing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_shards_follow_create_index_service() {
        assert_eq!(calculate_num_routing_shards(1, 9_127_000), 1024);
        assert_eq!(calculate_num_routing_shards(2, 9_127_000), 1024);
        assert_eq!(calculate_num_routing_shards(3, 9_127_000), 768);
        assert_eq!(calculate_num_routing_shards(5, 9_127_000), 640);
        assert_eq!(calculate_num_routing_shards(7, 9_127_000), 896);
        assert_eq!(calculate_num_routing_shards(1024, 9_127_000), 2048);
        assert_eq!(calculate_num_routing_shards(600, 9_127_000), 1200);
        assert_eq!(calculate_num_routing_shards(5, 6_080_099), 5);
    }

    #[test]
    fn documents_route_like_elasticsearch() {
        // GET /{index}/_search_shards?routing=v on ES 9.6.0 (the shard of each
        // value for indices of 2, 3, 5, 7 and 16 shards)
        let cases: &[(u32, &[(&str, u32)])] = &[
            (2, &[("0", 0), ("1", 1), ("2", 1), ("3", 0), ("13", 1), ("29", 1), ("abc", 1), ("user_42", 0), ("\u{fc}n\u{ef}c\u{f8}d\u{e9}", 0), ("\u{1F600}", 1)]),
            (3, &[("0", 0), ("1", 2), ("8", 1), ("9", 2), ("19", 2), ("29", 1), ("abc", 0), ("user_42", 1), ("\u{fc}n\u{ef}c\u{f8}d\u{e9}", 2), ("\u{1F600}", 0)]),
            (5, &[("0", 0), ("1", 3), ("2", 2), ("3", 4), ("5", 1), ("17", 4), ("abc", 4), ("user_42", 2), ("\u{fc}n\u{ef}c\u{f8}d\u{e9}", 2), ("\u{1F600}", 3)]),
            (7, &[("0", 0), ("1", 2), ("2", 5), ("3", 1), ("7", 6), ("11", 4), ("14", 3), ("abc", 1)]),
        ];
        for (shards, values) in cases {
            let r = IndexRouting::for_new_index(*shards);
            for (v, expected) in *values {
                assert_eq!(r.shard_id("ignored", Some(v)), *expected, "{v} over {shards} shards");
                assert_eq!(r.shard_id(v, None), *expected, "id {v} over {shards} shards");
                assert_eq!(r.search_shard(v), *expected);
            }
        }
    }

    #[test]
    fn legacy_function_uses_the_routing_factor() {
        let f = RoutingFunction::Legacy { routing_num_shards: 768, routing_factor: 256 };
        assert_eq!(f.shard_num(-1), 2); // floorMod(-1, 768) = 767; 767 / 256 = 2
        assert_eq!(f.shard_num(255), 0);
        assert_eq!(f.shard_num(256), 1);
        let m = RoutingFunction::Modulo { number_of_shards: 3 };
        assert_eq!(m.shard_num(-1), 2);
        assert_eq!(m.shard_num(i32::MIN), (i32::MIN as i64).rem_euclid(3) as u32);
    }
}
