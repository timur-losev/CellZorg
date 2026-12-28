// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/routing/Murmur3HashFunction.java (hash(String))
//   server/src/main/java/org/elasticsearch/cluster/routing/RoutingFunction.java
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java
//     (fromIndexMetadata, create, shouldUseShardCountModRouting, Unpartitioned, Partitioned;
//     ExtractFromSource: getShard, deleteShard, checkNoRouting, idToHash)
//   server/src/main/java/org/elasticsearch/index/mapper/TsidExtractingIdFieldMapper.java
//     (extractRoutingHashFromSyntheticId)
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
// A partitioned index (index.routing_partition_size above 1) spreads one
// routing value over that many consecutive shards: the document's id
// picks the offset. A time_series index routes its
// documents by their dimensions (ExtractFromSource): the coordinating
// node hashes the routing path fields of the source, and an id carries
// that hash for the operations that name a document by id.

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

/// IndexRouting.Unpartitioned or Partitioned: routing by _id or _routing
/// only; or IndexRouting.ExtractFromSource for an index in the
/// time_series mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexRouting {
    function: RoutingFunction,
    /// IndexMetadata.getRoutingPartitionSize (1: unpartitioned)
    partition_size: i32,
    /// ExtractFromSource: documents route by their dimensions, or by
    /// their routing path's fields
    extract_from_source: bool,
    /// IndexMetadata.useTimeSeriesSyntheticId: the routing hash ends the id
    synthetic_id: bool,
    /// ExtractFromSource.addIdWithRoutingHash: a logsdb or logsdb_columnar
    /// index routed by its routing path; the routing hash sits nine bytes
    /// before the end of the K-ordered id
    id_with_routing_hash: bool,
    /// the index mode ExtractFromSource's errors name
    mode_name: &'static str,
}

impl IndexRouting {
    /// IndexRouting.fromIndexMetadata; the strategies this port does not
    /// implement are an error naming the setting that selects them.
    pub fn from_metadata(meta: &IndexMetadata) -> Result<IndexRouting, String> {
        let partition_size = partition_size(meta)?;
        // a time-series index routes by its dimensions or routing path,
        // an index of another mode with a routing path by that path
        // (ExtractFromSource.ForRoutingPath: a logsdb or logsdb_columnar
        // index routed on its sort fields)
        let mode = meta.setting("index.mode").map(str::to_ascii_lowercase);
        let time_series = mode.as_deref() == Some("time_series");
        let routing_paths = !crate::indices::meta_routing_paths(meta).is_empty();
        let extract_from_source = time_series || routing_paths;
        let (id_with_routing_hash, mode_name) = match mode.as_deref() {
            Some("time_series") => (false, "time_series"),
            Some("logsdb") => (true, "logsdb"),
            Some("logsdb_columnar") => (true, "logsdb_columnar"),
            Some("columnar") => (true, "columnar"),
            _ if extract_from_source => {
                return Err("index setting [index.routing_path] is not supported yet outside the time_series, logsdb and logsdb_columnar index modes".into())
            }
            _ => (false, "standard"),
        };
        let shards = meta.number_of_shards() as i32;
        let created = meta.setting("index.version.created").and_then(|s| s.parse().ok()).unwrap_or(0);
        let function = if created >= MOD_ROUTING_FUNCTION {
            RoutingFunction::Modulo { number_of_shards: shards }
        } else {
            let routing_num_shards = if meta.routing_num_shards > 0 { meta.routing_num_shards } else { shards };
            RoutingFunction::Legacy { routing_num_shards, routing_factor: routing_num_shards / shards }
        };
        let synthetic_id = extract_from_source
            && crate::settings::synthetic_id(&|k| meta.setting(k).map(str::to_string)).map_err(|e| e.reason)?.is_some();
        if extract_from_source && partition_size != 1 {
            return Err("routing_partition_size is incompatible with routing_path".into());
        }
        Ok(IndexRouting { function, partition_size, extract_from_source, synthetic_id, id_with_routing_hash, mode_name })
    }

    /// The routing of a new index created by this node (current version).
    pub fn for_new_index(number_of_shards: u32) -> IndexRouting {
        IndexRouting {
            function: RoutingFunction::Modulo { number_of_shards: number_of_shards as i32 },
            partition_size: 1,
            extract_from_source: false,
            synthetic_id: false,
            id_with_routing_hash: false,
            mode_name: "standard",
        }
    }

    /// IndexRouting.ExtractFromSource: the index is in the time_series
    /// mode, or routes by its routing path.
    pub fn is_extract_from_source(&self) -> bool {
        self.extract_from_source
    }

    /// ExtractFromSource.addIdWithRoutingHash: documents get a K-ordered
    /// id carrying their routing hash (postProcess) rather than a routing.
    pub fn id_with_routing_hash(&self) -> bool {
        self.extract_from_source && self.id_with_routing_hash
    }

    /// The index mode ExtractFromSource's errors name.
    pub fn mode_name(&self) -> &'static str {
        self.mode_name
    }

    /// Whether one routing value spreads over several shards
    /// (IndexMetadata.isRoutingPartitionedIndex).
    pub fn is_partitioned(&self) -> bool {
        self.partition_size != 1
    }

    /// IdAndRoutingOnly.shardId: the shard of a document with this id and
    /// routing; a partitioned index needs the routing (its offset within
    /// the routing's shards is the id's hash modulo the partition size).
    pub fn shard_id(&self, id: &str, routing: Option<&str>) -> Result<u32, crate::errors::EsException> {
        if !self.is_partitioned() {
            return Ok(self.function.shard_num(murmur3_hash(routing.unwrap_or(id))));
        }
        let Some(routing) = routing else {
            return Err(crate::errors::EsException::illegal_argument(
                "A routing value is required for gets from a partitioned index",
            ));
        };
        let offset = murmur3_hash(id).rem_euclid(self.partition_size);
        Ok(self.function.shard_num(murmur3_hash(routing).wrapping_add(offset)))
    }

    /// RoutingFunction.shardNum of a routing hash (ExtractFromSource
    /// .indexShard, from the hash of the source's routing fields).
    pub fn shard_num(&self, hash: i32) -> u32 {
        self.function.shard_num(hash)
    }

    /// ExtractFromSource.getShard / deleteShard for the index `index`: no
    /// routing value, and the shard of the routing hash the id carries
    /// (idToHash: the last four bytes of a synthetic id, big-endian; the
    /// first four of another, little-endian). An id that is no URL-safe
    /// base64 of at least four bytes names no document.
    pub fn id_shard(&self, index: &str, id: &str, routing: Option<&str>) -> Result<u32, crate::errors::EsException> {
        if !self.extract_from_source {
            return self.shard_id(id, routing);
        }
        if routing.is_some() {
            return Err(crate::time_series::routing_error(index, self.mode_name, "specifying routing"));
        }
        let mode = self.mode_name;
        let invalid = || {
            crate::errors::EsException::new("resource_not_found_exception", format!("invalid id [{id}] for index [{index}] in {mode} mode"), 404)
        };
        // Base64.getUrlDecoder().decode(String): the id's chars as ISO-8859-1
        let bytes = es_data::java_codec::base64_url_decode(&es_data::java_codec::latin1(id)).map_err(|_| invalid())?;
        let n = bytes.len();
        if n < 4 {
            return Err(invalid());
        }
        let hash = if self.id_with_routing_hash {
            // IndexRequest.autoGenerateTimeBasedId: the hash in the bytes
            // [len - 9, len - 5), little-endian. A shorter id reads out of
            // bounds: ByteUtils.readIntLE's int view of the array checks
            // the index against the length less three
            // (ArrayIndexOutOfBoundsException, as Elasticsearch answers)
            if n < 9 {
                return Err(crate::errors::EsException::new(
                    "array_index_out_of_bounds_exception",
                    format!("Index {} out of bounds for length {}", n as i64 - 9, n - 3),
                    500,
                ));
            }
            i32::from_le_bytes(bytes[n - 9..n - 5].try_into().expect("4 bytes"))
        } else if self.synthetic_id {
            i32::from_be_bytes(bytes[n - 4..].try_into().expect("4 bytes"))
        } else {
            i32::from_le_bytes(bytes[..4].try_into().expect("4 bytes"))
        };
        Ok(self.function.shard_num(hash))
    }

    /// collectSearchShards: the shards one search routing value selects
    /// (Partitioned: the partition's consecutive hashes, in order).
    pub fn search_shards(&self, routing: &str) -> Vec<u32> {
        let hash = murmur3_hash(routing);
        (0..self.partition_size).map(|i| self.function.shard_num(hash.wrapping_add(i))).collect()
    }
}

/// IndexMetadata.INDEX_ROUTING_PARTITION_SIZE_SETTING of an index (an int
/// of at least 1, validated when the index was created).
pub fn partition_size(meta: &IndexMetadata) -> Result<i32, String> {
    match meta.setting("index.routing_partition_size") {
        None => Ok(1),
        Some(v) => v.parse::<i32>().ok().filter(|p| *p >= 1).ok_or_else(|| format!("invalid index.routing_partition_size [{v}]")),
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
                assert_eq!(r.shard_id("ignored", Some(v)).unwrap(), *expected, "{v} over {shards} shards");
                assert_eq!(r.shard_id(v, None).unwrap(), *expected, "id {v} over {shards} shards");
                assert_eq!(r.search_shards(v), vec![*expected]);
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

    #[test]
    fn logsdb_ids_route_by_the_hash_they_carry() {
        // ExtractFromSource.idToHash of a logsdb index routed on its sort
        // fields: the little-endian int nine bytes before the id's end
        let r = IndexRouting {
            function: RoutingFunction::Modulo { number_of_shards: 5 },
            partition_size: 1,
            extract_from_source: true,
            synthetic_id: false,
            id_with_routing_hash: true,
            mode_name: "logsdb",
        };
        assert!(r.id_with_routing_hash());
        for hash in [0, 3, -7, i32::MAX] {
            let id = crate::uuids::base64_k_ordered_uuid_with_hash(hash);
            assert_eq!(r.id_shard("logs", &id, None).unwrap(), hash.rem_euclid(5) as u32);
        }
        let e = r.id_shard("logs", "AAAAAAA", None).unwrap_err();
        assert_eq!(e.status, 500);
        let e = r.id_shard("logs", "AQ", None).unwrap_err();
        assert_eq!(e.reason, "invalid id [AQ] for index [logs] in logsdb mode");
        let e = r.id_shard("logs", "x", Some("r")).unwrap_err();
        assert_eq!(e.reason, "specifying routing is not supported because the destination index [logs] is in logsdb mode");
    }

    #[test]
    fn partitioned_documents_route_like_elasticsearch() {
        // 5 shards, index.routing_partition_size 3: ids 0..40 routed by
        // a, b, c, x9 in turn land as the shards' doc counts on ES show
        let r = IndexRouting {
            function: RoutingFunction::Modulo { number_of_shards: 5 },
            partition_size: 3,
            extract_from_source: false,
            synthetic_id: false,
            id_with_routing_hash: false,
            mode_name: "standard",
        };
        let mut counts = [0; 5];
        for i in 0..40 {
            let routing = ["a", "b", "c", "x9"][i % 4];
            counts[r.shard_id(&i.to_string(), Some(routing)).unwrap() as usize] += 1;
        }
        assert_eq!(counts, [7, 4, 9, 4, 16]);
        assert_eq!(r.search_shards("a").len(), 3);
        assert_eq!(
            r.shard_id("1", None).unwrap_err().reason,
            "A routing value is required for gets from a partitioned index"
        );
    }
}
