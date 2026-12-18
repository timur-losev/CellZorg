// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexStateService.java
//     (addIndexBlock, AddBlocksExecutor, WaitForBlocksApplied, finalizeBlock,
//     removeIndexBlock, VERIFIED_READ_ONLY_SETTING)
//   server/src/main/java/org/elasticsearch/action/admin/indices/readonly/TransportVerifyShardIndexBlockAction.java
//     (executeShardOperation: phase 1 syncs, phase 2 force-flushes under a write-level block)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ProjectMetadata.java (Builder.put bumps the version)
//   server/src/main/java/org/elasticsearch/cluster/service/MasterService.java (patchVersions)
//
// Adding and removing an index block over concrete indices this node
// manages. The index's cluster blocks follow its index.blocks.* settings
// here (IndexService::blocks), so the block and its setting change in the
// same cluster state. Elasticsearch first installs a temporary UUID-based
// copy of the block ("moving to block ..."), verifies every shard under it
// and then swaps in the final block: one node holding the cluster state
// lock for the whole operation needs no temporary block (JVM/cluster
// artifact: the UUID only tells concurrent block operations apart), but the
// two cluster states are still published, as the versions on disk count
// them.

use super::*;
use crate::blocks::BlockLevel;

/// MetadataIndexStateService.VERIFIED_READ_ONLY_SETTING (private index
/// setting): the index was verified (synced and flushed) under a write-level
/// block added by the add index block API.
pub const VERIFIED_READ_ONLY: &str = "index.verified_read_only";

/// One index of an add index block request: the shards that failed their
/// verification, none when the block was added.
#[derive(Debug)]
pub struct AddBlockResult {
    pub index: String,
    /// (shard id, failure) in shard order
    pub failed_shards: Vec<(u32, EsException)>,
}

/// A boolean setting read as Setting.boolSetting does (absent: false).
fn is_true(meta: &IndexMetadata, key: &str) -> bool {
    meta.setting(key) == Some("true")
}

/// The iteration order of `new HashMap<>(source)` over keys with these
/// hashCodes: JDK 19+ pre-sizes the copy's table to
/// tableSizeFor(ceil(n / 0.75)) before inserting.
fn hash_map_copy_order(hashes: &[i32]) -> Vec<usize> {
    let capacity = ((hashes.len() as f64 / 0.75).ceil() as usize).max(1).next_power_of_two();
    let bucket = |h: i32| {
        let h = h as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    };
    let mut idx: Vec<usize> = (0..hashes.len()).collect();
    idx.sort_by_key(|&i| (bucket(hashes[i]), i));
    idx
}

impl IndicesService {
    /// MetadataIndexStateService.addIndexBlock over concrete indices (the
    /// caller refused data stream write indices and indices this node does
    /// not manage): the per-index results in the order the response lists
    /// them, none when no index needed the block (AddIndexBlockResponse.EMPTY).
    pub fn add_index_block(
        &self,
        names: &[String],
        block: &'static ClusterBlock,
        setting: &str,
        mark_verified: bool,
    ) -> Result<Vec<AddBlockResult>, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let services: Vec<Arc<IndexService>> =
            names.iter().map(|n| self.get(n).ok_or_else(|| EsException::index_not_found(n))).collect::<Result<_, _>>()?;
        let write_level = block.contains(BlockLevel::Write);

        // AddBlocksExecutor: an index that has the block keeps it as it is
        // when the block is write-level and the index verified; otherwise the
        // block is (re)applied and verified
        let mut targets: Vec<Arc<IndexService>> = Vec::new();
        for svc in services {
            if targets.iter().any(|t| t.name() == svc.name()) {
                continue;
            }
            let meta = svc.metadata();
            if is_true(&meta, setting) && write_level && is_true(&meta, VERIFIED_READ_ONLY) {
                continue;
            }
            targets.push(svc);
        }
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        // the block's setting follows it (settings version + 1, version + 1)
        let added: Vec<IndexMetadata> = targets
            .iter()
            .map(|svc| svc.metadata())
            .filter(|meta| !is_true(meta, setting))
            .map(|mut meta| {
                meta.settings.insert(setting.to_string(), SettingValue::Str("true".into()));
                meta.settings_version += 1;
                meta.version += 1;
                meta
            })
            .collect();
        gateway.publish(&self.owned_with(&added), &[]).map_err(publish_failed)?;
        for meta in added {
            self.record_and_apply(&targets, meta)?;
        }

        // WaitForBlocksApplied: TransportVerifyShardIndexBlockAction on every
        // shard of an open index, holding all its operations: phase 1 syncs
        // the translog, phase 2 force-flushes when the block is write-level.
        // A closed index has no shards to verify.
        let mut results: Vec<AddBlockResult> = Vec::with_capacity(targets.len());
        for svc in &targets {
            let mut failed_shards = Vec::new();
            if !svc.is_closed() {
                for (id, cell) in svc.shards.iter().enumerate() {
                    let mut guard = cell.shard.lock().unwrap();
                    let verified = match guard.as_mut() {
                        Some(shard) => shard
                            .engine
                            .sync_translog()
                            .and_then(|()| if write_level { shard.engine.flush(true).map(|_| ()) } else { Ok(()) })
                            .map_err(|e| svc.engine_error(id as u32, e)),
                        None => Err(EsException::index_not_found(svc.name())),
                    };
                    if let Err(e) = verified {
                        failed_shards.push((id as u32, e));
                    }
                }
            }
            results.push(AddBlockResult { index: svc.name().to_string(), failed_shards });
        }

        // finalizeBlock: the verified indices keep the block (the temporary
        // block a failed verification leaves behind is the final one here);
        // a write-level block marks them verified (settings version + 1,
        // version + 1)
        let verified: Vec<IndexMetadata> = if write_level && mark_verified {
            targets
                .iter()
                .zip(&results)
                .filter(|(_, r)| r.failed_shards.is_empty())
                .map(|(svc, _)| svc.metadata())
                .filter(|meta| !is_true(meta, VERIFIED_READ_ONLY))
                .map(|mut meta| {
                    meta.settings.insert(VERIFIED_READ_ONLY.to_string(), SettingValue::Str("true".into()));
                    meta.settings_version += 1;
                    meta.version += 1;
                    meta
                })
                .collect()
        } else {
            Vec::new()
        };
        gateway.publish(&self.owned_with(&verified), &[]).map_err(publish_failed)?;
        for meta in verified {
            self.record_and_apply(&targets, meta)?;
        }

        // the results: a HashMap<Index, AddBlockResult> copied from the
        // verification's (Index.hashCode: 31 * name + uuid)
        let hashes: Vec<i32> = targets
            .iter()
            .map(|s| string_hash_code(s.name()).wrapping_mul(31).wrapping_add(string_hash_code(s.uuid())))
            .collect();
        let order = hash_map_copy_order(&hashes);
        let mut slots: Vec<Option<AddBlockResult>> = results.into_iter().map(Some).collect();
        Ok(order.into_iter().map(|i| slots[i].take().expect("each result once")).collect())
    }

    /// MetadataIndexStateService.removeIndexBlock over concrete indices this
    /// node manages: each index's result (a closed index fails with
    /// index_closed_exception) in the order the response lists them. The
    /// block's setting is removed, with index.verified_read_only once no
    /// write-level block is left.
    pub fn remove_index_block(
        &self,
        names: &[String],
        block: &'static ClusterBlock,
        setting: &str,
    ) -> Result<Vec<(String, Option<EsException>)>, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let services: Vec<Arc<IndexService>> =
            names.iter().map(|n| self.get(n).ok_or_else(|| EsException::index_not_found(n))).collect::<Result<_, _>>()?;
        let mut results: Vec<(String, Option<EsException>)> = Vec::new();
        let mut changed: Vec<IndexMetadata> = Vec::new();
        for svc in &services {
            if results.iter().any(|(n, _)| n == svc.name()) {
                continue;
            }
            if svc.is_closed() {
                results.push((svc.name().to_string(), Some(EsException::index_closed(svc.name(), svc.uuid()))));
                continue;
            }
            let mut meta = svc.metadata();
            // the block and its setting go together here
            if is_true(&meta, setting) {
                meta.settings.remove(setting);
                if block.contains(BlockLevel::Write) {
                    let left = crate::blocks::index_blocks(false, |k| meta.setting(k));
                    if !left.iter().any(|b| b.contains(BlockLevel::Write)) {
                        meta.settings.remove(VERIFIED_READ_ONLY);
                    }
                }
                meta.settings_version += 1;
                meta.version += 1;
                changed.push(meta);
            }
            results.push((svc.name().to_string(), None));
        }
        // the task's cluster state is new even when nothing changed
        gateway.publish(&self.owned_with(&changed), &[]).map_err(publish_failed)?;
        for meta in changed {
            self.record_and_apply(&services, meta)?;
        }
        // a HashMap<String, RemoveBlockResult>
        let keys: Vec<&str> = results.iter().map(|(n, _)| n.as_str()).collect();
        let order = core_codec_lucene::java_hash::hash_map_order(&keys);
        let mut slots: Vec<Option<(String, Option<EsException>)>> = results.into_iter().map(Some).collect();
        Ok(order.into_iter().map(|i| slots[i].take().expect("each result once")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_size_the_table_down() {
        // a default map has 16 buckets; the copy of three keys only 4
        assert_eq!(hash_map_copy_order(&[4, 1, 2]), vec![0, 1, 2]);
        assert_eq!(hash_code_order(&[4, 1, 2]), vec![1, 2, 0]);
        assert_eq!(hash_map_copy_order(&[5, 2]), vec![0, 1]);
        assert_eq!(hash_code_order(&[5, 2]), vec![1, 0]);
        assert_eq!(hash_map_copy_order(&[]), Vec::<usize>::new());
    }
}
