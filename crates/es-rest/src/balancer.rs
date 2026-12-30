// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/routing/allocation/allocator/WeightFunction.java,
//   cluster/routing/allocation/allocator/BalancedShardsAllocator.java
//     (the setting defaults, Balancer: its averages, buildModelFromAssigned,
//     getShardDiskUsageInBytes, maxShardSizeBytes, lessThan, absDelta;
//     ModelNode, NodeSorter)
//   cluster/routing/allocation/allocator/GlobalBalancingWeightsFactory.java
//   (and Lucene's org.apache.lucene.util.IntroSorter / Sorter.binarySort,
//   the NodeSorter's sort below its threshold)
//
// The balancer's model of the cluster as the allocation explanation weighs
// it: each data node's shards, their disk usage, and each node's weight for
// an index. No write load forecaster runs (the server's default forecasts
// none) and no index forecasts a shard size, so those terms are zero.

use std::collections::BTreeMap;

/// The balance settings (BalancedShardsAllocator's defaults; this node
/// models none of them as settable)
pub(crate) const SHARD_BALANCE: f32 = 0.45;
pub(crate) const INDEX_BALANCE: f32 = 0.55;
pub(crate) const WRITE_LOAD_BALANCE: f32 = 10.0;
pub(crate) const DISK_USAGE_BALANCE: f32 = 2e-11;
pub(crate) const THRESHOLD: f32 = 1.0;

/// WeightFunction
#[derive(Debug, Clone, Copy)]
pub(crate) struct WeightFunction {
    theta0: f32,
    theta1: f32,
    theta2: f32,
    theta3: f32,
}

impl WeightFunction {
    pub(crate) fn new(shard: f32, index: f32, write_load: f32, disk_usage: f32) -> WeightFunction {
        let sum = shard + index + write_load + disk_usage;
        WeightFunction { theta0: shard / sum, theta1: index / sum, theta2: write_load / sum, theta3: disk_usage / sum }
    }

    pub(crate) fn default_function() -> WeightFunction {
        WeightFunction::new(SHARD_BALANCE, INDEX_BALANCE, WRITE_LOAD_BALANCE, DISK_USAGE_BALANCE)
    }

    /// calculateNodeWeight (no write load: both terms zero)
    fn node_weight(&self, num_shards: i32, avg_shards: f32, disk_usage: f64, avg_disk_usage: f64) -> f32 {
        let weight_shard = num_shards as f32 - avg_shards;
        let ingest_load = (0.0f64 - 0.0f64) as f32;
        let disk = (disk_usage - avg_disk_usage) as f32;
        self.theta0 * weight_shard + self.theta2 * ingest_load + self.theta3 * disk
    }

    /// minWeightDelta(shardWriteLoad, shardSizeBytes)
    fn min_weight_delta(&self, shard_write_load: f32, shard_size_bytes: f32) -> f32 {
        self.theta0 * 1.0 + self.theta1 * 1.0 + self.theta2 * shard_write_load + self.theta3 * shard_size_bytes
    }
}

/// A shard copy assigned to a node, as the model counts it
#[derive(Debug, Clone)]
pub(crate) struct ModelShard {
    pub(crate) index: String,
    pub(crate) shard: u32,
    pub(crate) primary: bool,
    /// getShardDiskUsageInBytes: ClusterInfo's size of the copy, else 0
    pub(crate) disk_usage: i64,
}

/// ModelNode
#[derive(Debug, Clone)]
pub(crate) struct ModelNode {
    pub(crate) id: String,
    num_shards: i32,
    disk_usage: f64,
    /// by index: its shards here
    indices: BTreeMap<String, Vec<(u32, bool)>>,
}

impl ModelNode {
    pub(crate) fn num_shards_of(&self, index: &str) -> i32 {
        self.indices.get(index).map_or(0, |s| s.len() as i32)
    }
}

/// What the model reads of an index
#[derive(Debug, Clone)]
pub(crate) struct ModelIndexMetadata {
    pub(crate) name: String,
    pub(crate) number_of_shards: u32,
    pub(crate) number_of_replicas: u32,
    /// ClusterInfo.getShardSize of each shard's primary and replica
    /// (None: unknown)
    pub(crate) primary_sizes: Vec<Option<i64>>,
    pub(crate) replica_sizes: Vec<Option<i64>>,
}

impl ModelIndexMetadata {
    /// IndexMetadata.getTotalNumberOfShards
    fn total_shards(&self) -> i64 {
        self.number_of_shards as i64 * (1 + self.number_of_replicas as i64)
    }

    /// WeightFunction.getIndexDiskUsageInBytes (no forecast)
    fn disk_usage(&self) -> i64 {
        let copies = self.total_shards();
        let mut total = 0i64;
        let mut count = 0i64;
        for shard in 0..self.number_of_shards as usize {
            if let Some(size) = self.primary_sizes.get(shard).copied().flatten() {
                total += size;
                count += 1;
            }
            if let Some(size) = self.replica_sizes.get(shard).copied().flatten() {
                total += size * self.number_of_replicas as i64;
                count += self.number_of_replicas as i64;
            }
        }
        if count == copies {
            total
        } else if count == 0 {
            0
        } else {
            (total / count) * copies
        }
    }

    /// Balancer.maxShardSizeBytes
    fn max_shard_size(&self) -> f32 {
        let mut max = 0i64;
        for size in self.primary_sizes.iter().chain(&self.replica_sizes).flatten() {
            max = max.max(*size);
        }
        max as f32
    }
}

/// Balancer: the model nodes, in the order of its node map (a HashMap of
/// the node ids), and the cluster's averages
pub(crate) struct Balancer {
    pub(crate) nodes: Vec<ModelNode>,
    indices: BTreeMap<String, ModelIndexMetadata>,
    avg_shards_per_node: f32,
    avg_disk_usage_per_node: f64,
    function: WeightFunction,
}

impl Balancer {
    /// Balancer(...): `node_ids` are the routing nodes in the node map's
    /// order, `shards` the copies assigned to each (relocating ones left
    /// out), `indices` every index of the metadata.
    pub(crate) fn new(node_ids: &[String], shards: &[(String, ModelShard)], indices: Vec<ModelIndexMetadata>) -> Balancer {
        let n = node_ids.len().max(1);
        let total_shards: i64 = indices.iter().map(ModelIndexMetadata::total_shards).sum();
        let total_disk: i64 = indices.iter().map(ModelIndexMetadata::disk_usage).sum();
        let mut nodes: Vec<ModelNode> = node_ids
            .iter()
            .map(|id| ModelNode { id: id.clone(), num_shards: 0, disk_usage: 0.0, indices: BTreeMap::new() })
            .collect();
        for (node_id, shard) in shards {
            if let Some(node) = nodes.iter_mut().find(|m| &m.id == node_id) {
                node.indices.entry(shard.index.clone()).or_default().push((shard.shard, shard.primary));
                node.disk_usage += shard.disk_usage.max(0) as f64;
                node.num_shards += 1;
            }
        }
        Balancer {
            nodes,
            avg_shards_per_node: total_shards as f32 / n as f32,
            avg_disk_usage_per_node: total_disk as f64 / n as f64,
            indices: indices.into_iter().map(|i| (i.name.clone(), i)).collect(),
            function: WeightFunction::default_function(),
        }
    }

    /// collectAndRecordNodeWeightStats: each model node's
    /// calculateNodeWeight, in the node map's order
    pub(crate) fn node_weights(&self) -> Vec<(&str, f32)> {
        self.nodes
            .iter()
            .map(|n| {
                let w = self.function.node_weight(n.num_shards, self.avg_shards_per_node, n.disk_usage, self.avg_disk_usage_per_node);
                (n.id.as_str(), w)
            })
            .collect()
    }

    /// avgShardsPerNode(index)
    fn avg_shards_of(&self, index: &str) -> f32 {
        let total = self.indices.get(index).map_or(0, ModelIndexMetadata::total_shards);
        total as f32 / self.nodes.len().max(1) as f32
    }

    /// WeightFunction.calculateNodeWeightWithIndex
    pub(crate) fn weight(&self, node: &ModelNode, index: &str) -> f32 {
        let weight_index = node.num_shards_of(index) as f32 - self.avg_shards_of(index);
        let node_weight =
            self.function.node_weight(node.num_shards, self.avg_shards_per_node, node.disk_usage, self.avg_disk_usage_per_node);
        node_weight + self.function.theta1 * weight_index
    }

    /// NodeSorter.minWeightDelta for the index
    pub(crate) fn min_weight_delta(&self, index: &str) -> f32 {
        let max_size = self.indices.get(index).map_or(0.0, ModelIndexMetadata::max_shard_size);
        self.function.min_weight_delta(0.0, max_size)
    }

    /// NodeSorter.reset(index): the nodes sorted by weight, ascending, an
    /// invalid weight counted as Float.MAX_VALUE (IntroSorter's binary
    /// insertion sort below its threshold, stable). The node positions and
    /// their weights, and how many weights are valid.
    pub(crate) fn sorted(&self, index: &str) -> (Vec<(usize, f32)>, usize) {
        let mut sorted: Vec<(usize, f32)> = Vec::with_capacity(self.nodes.len());
        let mut invalid = 0;
        for (i, node) in self.nodes.iter().enumerate() {
            let mut w = self.weight(node, index);
            if weight_is_invalid(w) {
                w = f32::MAX;
                invalid += 1;
            }
            sorted.push((i, w));
        }
        binary_sort(&mut sorted);
        let valid = sorted.len() - invalid;
        (sorted, valid)
    }
}

/// Balancer.nodeWeightIsInvalid
pub(crate) fn weight_is_invalid(w: f32) -> bool {
    w.is_nan() || w.is_infinite()
}

/// Balancer.lessThan
pub(crate) fn less_than(delta: f32, threshold: f32) -> bool {
    delta <= threshold + 0.001f32
}

/// Float.compare
fn float_compare(a: f32, b: f32) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// Sorter.binarySort: each element inserted after the equal ones before it
fn binary_sort(v: &mut [(usize, f32)]) {
    for i in 1..v.len() {
        let pivot = v[i];
        let (mut l, mut h) = (0usize, i);
        while l < h {
            let mid = (l + h) / 2;
            if float_compare(pivot.1, v[mid].1) == std::cmp::Ordering::Less {
                h = mid;
            } else {
                l = mid + 1;
            }
        }
        v.copy_within(l..i, l + 1);
        v[l] = pivot;
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn index(name: &str, shards: u32, replicas: u32) -> ModelIndexMetadata {
        ModelIndexMetadata {
            name: name.into(),
            number_of_shards: shards,
            number_of_replicas: replicas,
            primary_sizes: vec![Some(227); shards as usize],
            replica_sizes: vec![Some(227); shards as usize],
        }
    }

    fn copy(index: &str, primary: bool) -> ModelShard {
        ModelShard { index: index.into(), shard: 0, primary, disk_usage: 227 }
    }

    #[test]
    fn equal_nodes_weigh_the_same_and_keep_their_order() {
        let ids = vec!["b".to_string(), "a".to_string()];
        let shards = vec![("a".to_string(), copy("x", true)), ("b".to_string(), copy("x", false))];
        let balancer = Balancer::new(&ids, &shards, vec![index("x", 1, 1)]);
        let (sorted, valid) = balancer.sorted("x");
        assert_eq!(valid, 2);
        assert_eq!(sorted.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(sorted[0].1, sorted[1].1);
        assert_eq!(balancer.nodes[1].num_shards_of("x"), 1);
    }

    #[test]
    fn the_lighter_node_sorts_first() {
        let ids = vec!["a".to_string(), "b".to_string()];
        let shards = vec![("a".to_string(), copy("x", true)), ("a".to_string(), copy("y", true))];
        let balancer = Balancer::new(&ids, &shards, vec![index("x", 1, 0), index("y", 1, 0)]);
        let (sorted, _) = balancer.sorted("x");
        assert_eq!(sorted[0].0, 1);
        assert!(sorted[0].1 < sorted[1].1);
        // the shard and index terms: 0.45/11 and 0.55/11 each
        assert!((balancer.min_weight_delta("x") - 1.0 / 11.0).abs() < 1e-6);
    }

    #[test]
    fn node_weight_matches_the_float_math() {
        // 3 copies on the one node, 5 in the metadata, no sizes
        // (Elasticsearch's answer)
        let ids = vec!["a".to_string()];
        let sized = |name: &str, replicas: u32| ModelIndexMetadata {
            name: name.into(),
            number_of_shards: 1,
            number_of_replicas: replicas,
            primary_sizes: vec![None],
            replica_sizes: vec![None],
        };
        let empty = |index: &str| ModelShard { index: index.into(), shard: 0, primary: true, disk_usage: 0 };
        let shards: Vec<(String, ModelShard)> = ["x", "y", "z"].iter().map(|i| ("a".to_string(), empty(i))).collect();
        let balancer = Balancer::new(&ids, &shards, vec![sized("x", 2), sized("y", 0), sized("z", 0)]);
        assert_eq!(balancer.node_weights()[0].1 as f64, -0.08181817829608917);
    }
}
