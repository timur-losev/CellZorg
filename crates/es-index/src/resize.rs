// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/shrink/ResizeType.java
//   action/admin/indices/shrink/ResizeNumberOfShardsCalculator.java (Shrink, Split and Clone
//     calculators, calculateAcceptableNumberOfShards)
//   cluster/metadata/IndexMetadata.java (getRoutingFactor, selectSplitShard, selectShrinkShards,
//     selectCloneShard, selectRecoverFromShards, assertSplitMetadata)
//   cluster/metadata/MetadataCreateIndexService.java (getIndexNumberOfRoutingShards for a resize)
//
// Which source shards each shard of a resized index recovers from, and how
// many shards the target gets. Indices created by this node use the
// modulo routing function (IndexRouting.shouldUseShardCountModRouting:
// created on or after MOD_ROUTING_FUNCTION), which decides the selection.

use crate::errors::EsException;

/// ResizeType
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeType {
    Shrink,
    Split,
    Clone,
}

impl ResizeType {
    /// the lowercase name ("shrink_index" is the creation's cause)
    pub fn name(self) -> &'static str {
        match self {
            ResizeType::Shrink => "shrink",
            ResizeType::Split => "split",
            ResizeType::Clone => "clone",
        }
    }
}

/// IndexMetadata.getRoutingFactor
pub fn routing_factor(source_shards: i32, target_shards: i32) -> Result<i32, EsException> {
    if source_shards < target_shards {
        let factor = target_shards / source_shards;
        if factor * source_shards != target_shards || factor <= 1 {
            return Err(EsException::illegal_argument(format!(
                "the number of source shards [{source_shards}] must be a factor of [{target_shards}]"
            )));
        }
        Ok(factor)
    } else if source_shards > target_shards {
        let factor = source_shards / target_shards;
        if factor * target_shards != source_shards || factor <= 1 {
            return Err(EsException::illegal_argument(format!(
                "the number of source shards [{source_shards}] must be a multiple of [{target_shards}]"
            )));
        }
        Ok(factor)
    } else {
        Ok(1)
    }
}

/// IllegalStateException (500)
pub(crate) fn illegal_state(reason: String) -> EsException {
    EsException { status: 500, ..EsException::java("illegal_state_exception", reason) }
}

/// IndexMetadata.assertSplitMetadata
fn assert_split_metadata(source_shards: i32, target_shards: i32, source_routing_shards: i32) -> Result<(), EsException> {
    if source_shards > target_shards {
        return Err(EsException::illegal_argument(format!(
            "the number of source shards [{source_shards}] must be less that the number of target shards [{target_shards}]"
        )));
    }
    let routing_shards = if source_shards == 1 { target_shards } else { source_routing_shards };
    if routing_shards % target_shards != 0 {
        return Err(illegal_state(format!(
            "the number of routing shards [{routing_shards}] must be a multiple of the target shards [{target_shards}]"
        )));
    }
    Ok(())
}

fn check_shard_id(shard: i32, target_shards: i32) -> Result<(), EsException> {
    if shard >= target_shards {
        return Err(EsException::illegal_argument(format!(
            "the number of target shards ({target_shards}) must be greater than the shard id: {shard}"
        )));
    }
    Ok(())
}

/// IndexMetadata.selectSplitShard (modulo routing)
pub fn select_split_shard(shard: i32, source_shards: i32, source_routing_shards: i32, target_shards: i32) -> Result<i32, EsException> {
    check_shard_id(shard, target_shards)?;
    routing_factor(source_shards, target_shards)?;
    assert_split_metadata(source_shards, target_shards, source_routing_shards)?;
    Ok(shard.rem_euclid(source_shards))
}

/// IndexMetadata.selectShrinkShards (modulo routing), in shard order
pub fn select_shrink_shards(shard: i32, source_shards: i32, target_shards: i32) -> Result<Vec<i32>, EsException> {
    check_shard_id(shard, target_shards)?;
    if source_shards < target_shards {
        return Err(EsException::illegal_argument(format!(
            "the number of target shards [{target_shards}] must be less that the number of source shards [{source_shards}]"
        )));
    }
    routing_factor(source_shards, target_shards)?;
    Ok((shard..source_shards).step_by(target_shards as usize).collect())
}

/// IndexMetadata.selectCloneShard
pub fn select_clone_shard(shard: i32, source_shards: i32, target_shards: i32) -> Result<i32, EsException> {
    if source_shards != target_shards {
        return Err(EsException::illegal_argument(format!(
            "the number of target shards ({target_shards}) must be the same as the number of  source shards ( {source_shards})"
        )));
    }
    Ok(shard)
}

/// IndexMetadata.selectRecoverFromShards
pub fn select_recover_from_shards(
    shard: i32,
    source_shards: i32,
    source_routing_shards: i32,
    target_shards: i32,
) -> Result<Vec<i32>, EsException> {
    if source_shards > target_shards {
        select_shrink_shards(shard, source_shards, target_shards)
    } else if source_shards < target_shards {
        Ok(vec![select_split_shard(shard, source_shards, source_routing_shards, target_shards)?])
    } else {
        Ok(vec![select_clone_shard(shard, source_shards, target_shards)?])
    }
}

/// ResizeNumberOfShardsCalculator.calculate. `store_bytes`: the source's
/// primaries' store size (shrink with max_primary_shard_size).
pub fn calculate_shards(
    ty: ResizeType,
    requested: Option<i32>,
    max_primary_shard_size: Option<i64>,
    source_shards: i32,
    store_bytes: i64,
) -> Result<i32, EsException> {
    match ty {
        ResizeType::Shrink => match (requested, max_primary_shard_size) {
            (Some(_), Some(_)) => Err(EsException::illegal_argument(
                "Cannot set both index.number_of_shards and max_primary_shard_size for the target index",
            )),
            (Some(n), None) => Ok(n),
            (None, Some(max)) => {
                let mut min_shards = store_bytes / max;
                if min_shards * max < store_bytes {
                    min_shards += 1;
                }
                if min_shards > source_shards as i64 {
                    Ok(source_shards)
                } else {
                    Ok(acceptable_number_of_shards(source_shards, min_shards as i32))
                }
            }
            (None, None) => Ok(1),
        },
        ResizeType::Clone => Ok(requested.unwrap_or(source_shards)),
        ResizeType::Split => Ok(requested.expect("a split names its number of shards")),
    }
}

/// ShrinkShardsCalculator.calculateAcceptableNumberOfShards: the smallest
/// factor of the source's shard count that reaches `min_shards`
pub fn acceptable_number_of_shards(source_shards: i32, min_shards: i32) -> i32 {
    if source_shards <= 0 || min_shards <= 0 {
        return 1;
    }
    if source_shards % min_shards == 0 {
        return min_shards;
    }
    let num = (source_shards as f64).sqrt().floor() as i32;
    if min_shards >= num {
        for i in (1..=num).rev() {
            if source_shards % i == 0 && min_shards <= source_shards / i {
                return source_shards / i;
            }
        }
    } else {
        for i in 1..=num {
            if source_shards % i == 0 && min_shards <= i {
                return i;
            }
        }
    }
    source_shards
}

/// ResizeNumberOfShardsCalculator.validate: every target shard selects
/// its sources (the shrink's document limit: `shard_docs` per source shard)
pub fn validate_shards(
    ty: ResizeType,
    target_shards: i32,
    source_shards: i32,
    source_routing_shards: i32,
    shard_docs: &dyn Fn(i32) -> i64,
) -> Result<(), EsException> {
    const MAX_DOCS: i64 = 2_147_483_519;
    for i in 0..target_shards {
        match ty {
            ResizeType::Shrink => {
                let shards = select_shrink_shards(i, source_shards, target_shards)?;
                let mut count = 0;
                for s in &shards {
                    count += shard_docs(*s);
                    if count > MAX_DOCS {
                        let ids: Vec<String> = shards.iter().map(|s| format!("[{s}]")).collect();
                        return Err(illegal_state(format!(
                            "Can't merge index with more than [{MAX_DOCS}] docs - too many documents in shards [{}]",
                            ids.join(", ")
                        )));
                    }
                }
            }
            ResizeType::Split => {
                select_split_shard(i, source_shards, source_routing_shards, target_shards)?;
            }
            ResizeType::Clone => {
                select_clone_shard(i, source_shards, target_shards)?;
            }
        }
    }
    Ok(())
}

/// MetadataCreateIndexService.getIndexNumberOfRoutingShards for a resize:
/// a one-shard source takes the setting given, else the default for the
/// target; any other source keeps its own.
pub fn routing_shards(target_shards: i32, explicit: Option<i32>, source_shards: i32, source_routing_shards: i32) -> i32 {
    if source_shards == 1 {
        match explicit {
            Some(n) => n,
            None => crate::routing::calculate_num_routing_shards(target_shards, es_codec::index_metadata::INDEX_VERSION_CURRENT),
        }
    } else {
        source_routing_shards
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shard_selection_follows_the_modulo_routing() {
        assert_eq!(select_split_shard(3, 2, 1024, 4).unwrap(), 1);
        assert_eq!(select_shrink_shards(1, 6, 2).unwrap(), vec![1, 3, 5]);
        assert_eq!(select_clone_shard(2, 3, 3).unwrap(), 2);
        assert_eq!(
            routing_factor(2, 5).unwrap_err().reason,
            "the number of source shards [2] must be a factor of [5]"
        );
        assert_eq!(
            routing_factor(6, 4).unwrap_err().reason,
            "the number of source shards [6] must be a multiple of [4]"
        );
        let e = select_split_shard(0, 2, 6, 4).unwrap_err();
        assert_eq!((e.status, e.reason.as_str()), (500, "the number of routing shards [6] must be a multiple of the target shards [4]"));
        assert_eq!(
            select_clone_shard(0, 2, 3).unwrap_err().reason,
            "the number of target shards (3) must be the same as the number of  source shards ( 2)"
        );
    }

    #[test]
    fn shrink_shard_counts() {
        assert_eq!(calculate_shards(ResizeType::Shrink, None, None, 8, 0).unwrap(), 1);
        assert_eq!(calculate_shards(ResizeType::Shrink, None, Some(100), 8, 250).unwrap(), 4);
        assert_eq!(calculate_shards(ResizeType::Shrink, None, Some(10), 8, 1000).unwrap(), 8);
        assert_eq!(acceptable_number_of_shards(12, 5), 6);
        assert_eq!(acceptable_number_of_shards(12, 2), 2);
        assert_eq!(calculate_shards(ResizeType::Clone, None, None, 3, 0).unwrap(), 3);
    }
}
