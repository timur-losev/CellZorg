// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   repositories/blobstore/BlobStoreRepository.java (SnapshotsDeletion:
//     runWithUniqueShardMetadataNaming, runCleanup,
//     IndexSnapshotsDeletionLauncher, IndexSnapshotsDeletion,
//     ShardSnapshotsDeletion, unusedBlobs, cleanupUnlinkedShardLevelBlobs,
//     cleanupUnlinkedRootAndIndicesBlobs, staleRootBlobs; BlobsToDelete;
//     INDEX_SHARD_COUNT_FORMAT)
//   repositories/RepositoryData.java (removeSnapshots)
//   repositories/IndexMetaDataGenerations.java (indexMetaBlobId,
//     withRemovedSnapshots)
//   repositories/ShardGenerations.java (DELETED_SHARD_GEN,
//     retainIndicesAndPruneDeletes)
//   index/snapshots/blobstore/BlobStoreIndexShardSnapshots.java
//     (withRetainedSnapshots)
//   common/blobstore/fs/FsBlobContainer.java (isTempBlobName, delete)
//
// Deleting snapshots from a shared file system repository, and the
// repository cleanup: each shard that keeps some of its snapshots gets a
// new shard generation without the deleted ones, the repository data is
// rewritten without them, then the blobs nothing references any more are
// removed (shard data and metadata, index metadata, whole index containers
// and stale root blobs). Failures while removing blobs are only logged in
// Elasticsearch, so they are ignored here: a later deletion or cleanup
// removes what was left.
//
// JVM artifact: the throttled iterators, ref-counting listeners and the
// stale blob delete runner spread the work over the SNAPSHOT pool; here it
// runs in order on the request's thread.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use es_index::blob_store_format::{deserialize, serialize, INDEX_METADATA_CODEC, INDEX_SHARD_SNAPSHOTS_CODEC};
use es_index::errors::{repository, EsException};
use es_index::repository_data::{RepositoryData, SnapshotId};
use es_index::shard_snapshot::{canonical_name, ShardSnapshots, UPLOADED_DATA_BLOB_PREFIX};
use es_index::uuids::random_base64_uuid;

use crate::action::Node;
use crate::repositories::FsRepository;
use crate::snapshot_create::{blob_io, write_index_gen};

/// FsBlobContainer.TEMP_FILE_PREFIX
const TEMP_FILE_PREFIX: &str = "pending-";

/// The regular files of a directory with their lengths (none when it does
/// not exist).
fn list_blobs(dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (e.file_name().to_string_lossy().into_owned(), m.len()))
        })
        .collect()
}

/// The index containers (indices/<id>) of the repository.
fn index_containers(repo: &FsRepository) -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(repo.root.join("indices")) else { return BTreeSet::new() };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.metadata().is_ok_and(|m| m.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// FsBlobContainer.delete: the container and everything below it, counted.
fn delete_container(dir: &Path) -> (i64, i64) {
    fn count(dir: &Path, blobs: &mut i64, bytes: &mut i64) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for e in entries.filter_map(Result::ok) {
            match e.metadata() {
                Ok(m) if m.is_dir() => count(&e.path(), blobs, bytes),
                Ok(m) => {
                    *blobs += 1;
                    *bytes += m.len() as i64;
                }
                Err(_) => {}
            }
        }
    }
    let (mut blobs, mut bytes) = (0, 0);
    count(dir, &mut blobs, &mut bytes);
    if fs::remove_dir_all(dir).is_err() {
        return (0, 0);
    }
    (blobs, bytes)
}

/// staleRootBlobs: temporary blobs, the snapshot info and global metadata
/// blobs of snapshots the data does not list, and the index-N blobs before
/// its generation.
fn stale_root_blobs(data: &RepositoryData, root_blobs: &[(String, u64)]) -> Vec<(String, u64)> {
    let uuids: HashSet<&str> = data.snapshots.iter().map(|s| s.uuid.as_str()).collect();
    root_blobs
        .iter()
        .filter(|(blob, _)| {
            if blob.starts_with(TEMP_FILE_PREFIX) {
                return true;
            }
            if let Some(rest) = blob.strip_suffix(".dat") {
                return match rest.strip_prefix("snap-").or_else(|| rest.strip_prefix("meta-")) {
                    Some(uuid) => !uuids.contains(uuid),
                    None => false,
                };
            }
            if let Some(n) = blob.strip_prefix("index-") {
                return n.parse::<i64>().is_ok_and(|n| data.gen_id > n);
            }
            false
        })
        .cloned()
        .collect()
}

/// cleanupUnlinkedRootAndIndicesBlobs: the stale root blobs, then the
/// index containers no index of `data` uses. Returns the blobs and bytes
/// removed.
fn cleanup_unlinked_root_and_indices_blobs(
    repo: &FsRepository,
    data: &RepositoryData,
    root_blobs: &[(String, u64)],
    containers: &BTreeSet<String>,
) -> (i64, i64) {
    let (mut blobs, mut bytes) = (0i64, 0i64);
    let stale = stale_root_blobs(data, root_blobs);
    if !stale.is_empty() {
        // deleteFromContainer: a failure leaves the counts untouched
        let removed = stale.iter().all(|(b, _)| fs::remove_file(repo.root.join(b)).is_ok());
        if removed {
            bytes += stale.iter().map(|(_, n)| *n as i64).sum::<i64>();
            blobs += stale.len() as i64;
        }
    }
    let surviving: HashSet<&str> = data.indices.iter().map(|i| i.id.as_str()).collect();
    for id in containers {
        if !surviving.contains(id.as_str()) {
            let (b, n) = delete_container(&repo.root.join("indices").join(id));
            blobs += b;
            bytes += n;
        }
    }
    (blobs, bytes)
}

/// IndexMetaDataGenerations.indexMetaBlobId: the index metadata blob a
/// snapshot uses for an index.
fn index_meta_blob_id(data: &RepositoryData, snapshot_uuid: &str, index_id: &str) -> Option<String> {
    let identifier = data.index_metadata_lookup.get(snapshot_uuid)?.iter().find(|(i, _)| i == index_id).map(|(_, k)| k)?;
    data.index_metadata_identifiers.iter().find(|(k, _)| k == identifier).map(|(_, v)| v.clone())
}

/// INDEX_SHARD_COUNT_FORMAT: the shard count an index metadata blob holds.
fn shard_count(dir: &Path, blob_id: &str) -> Option<usize> {
    let blob = fs::read(dir.join(format!("meta-{blob_id}.dat"))).ok()?;
    let body = deserialize(INDEX_METADATA_CODEC, &blob).ok()?;
    let (_, meta) = body.as_object()?.iter().next()?;
    let settings = meta.get("settings")?;
    let n = settings.get("index.number_of_shards").or_else(|| settings.get("index").and_then(|i| i.get("number_of_shards")))?;
    match n {
        serde_json::Value::String(s) => s.parse().ok(),
        serde_json::Value::Number(n) => n.as_u64().map(|n| n as usize),
        _ => None,
    }
}

/// What deleting the snapshots changes in each shard: the new generations
/// (None: no snapshot of the shard is left, DELETED_SHARD_GEN) and the
/// blobs to remove once the root blob is written.
#[derive(Default)]
struct BlobsToDelete {
    /// index id -> shard -> new generation
    generations: BTreeMap<String, BTreeMap<usize, Option<String>>>,
    /// paths under the repository root
    paths: Vec<String>,
}

/// ShardSnapshotsDeletion over one shard: its snapshots without the deleted
/// ones written as a new generation, and its blobs nothing uses any more.
fn delete_from_shard(
    repo: &FsRepository,
    index_id: &str,
    shard: usize,
    generation: &str,
    surviving: &[&SnapshotId],
    out: &mut BlobsToDelete,
) -> Result<(), EsException> {
    let dir = repo.root.join("indices").join(index_id).join(shard.to_string());
    let original: Vec<String> = list_blobs(&dir).into_iter().map(|(n, _)| n).collect();
    let blob = fs::read(dir.join(format!("index-{generation}"))).map_err(blob_io(repo, "failed to read shard generation"))?;
    let body = deserialize(INDEX_SHARD_SNAPSHOTS_CODEC, &blob)
        .map_err(|e| repository(Some(&repo.name), &format!("failed to read shard generation [{generation}]: {e:?}"), None))?;
    let names: Vec<&str> = surviving.iter().map(|s| s.name.as_str()).collect();
    let updated = ShardSnapshots::from_xcontent(&body)?.with_retained(&names);
    let prefix = format!("indices/{index_id}/{shard}/");
    if updated.snapshots.is_empty() {
        out.generations.entry(index_id.to_string()).or_default().insert(shard, None);
        out.paths.extend(original.iter().map(|b| format!("{prefix}{b}")));
        return Ok(());
    }
    let new_generation = random_base64_uuid();
    FsRepository::write_blob(&dir, &format!("index-{new_generation}"), &serialize(INDEX_SHARD_SNAPSHOTS_CODEC, &updated.to_smile(), repo.compress))
        .map_err(blob_io(repo, "Failed to finalize snapshot deletion"))?;
    out.generations.entry(index_id.to_string()).or_default().insert(shard, Some(new_generation));
    // unusedBlobs
    let surviving_uuids: HashSet<&str> = surviving.iter().map(|s| s.uuid.as_str()).collect();
    for b in &original {
        let unused = b.starts_with("index-")
            || b.strip_prefix("snap-").and_then(|r| r.strip_suffix(".dat")).is_some_and(|u| !surviving_uuids.contains(u))
            || (b.starts_with(UPLOADED_DATA_BLOB_PREFIX) && updated.file(canonical_name(b)).is_none())
            || b.starts_with(TEMP_FILE_PREFIX);
        if unused {
            out.paths.push(format!("{prefix}{b}"));
        }
    }
    Ok(())
}

/// SnapshotsDeletion.runDelete with shard generations: the snapshots
/// `ids` (all listed in `data`) removed from the repository.
pub(crate) fn delete_snapshots(node: &Node, repo: &FsRepository, data: &RepositoryData, ids: &[SnapshotId]) -> Result<(), EsException> {
    let root_blobs = list_blobs(&repo.root);
    let containers = index_containers(repo);
    let deleting: HashSet<&str> = ids.iter().map(|s| s.uuid.as_str()).collect();
    let by_uuid: BTreeMap<&str, &SnapshotId> = data.snapshots.iter().map(|s| (s.uuid.as_str(), s)).collect();
    let mut out = BlobsToDelete::default();
    // writeUpdatedShardMetadataAndComputeDeletes
    for index in &data.indices {
        // requiresProcessing: some of its snapshots go, others stay
        let (gone, kept): (Vec<&String>, Vec<&String>) = index.snapshots.iter().partition(|u| deleting.contains(u.as_str()));
        if gone.is_empty() || kept.is_empty() {
            continue;
        }
        let surviving: Vec<&SnapshotId> = kept.iter().filter_map(|u| by_uuid.get(u.as_str()).copied()).collect();
        let affected: BTreeSet<String> = gone.iter().filter_map(|u| index_meta_blob_id(data, u, &index.id)).collect();
        let kept_blobs: BTreeSet<String> = kept.iter().filter_map(|u| index_meta_blob_id(data, u, &index.id)).collect();
        // deleteUnreferencedMetaBlobs
        for blob in affected.difference(&kept_blobs) {
            out.paths.push(format!("indices/{}/meta-{blob}.dat", index.id));
        }
        // determineShardCount: from the affected metadata blobs (a blob that
        // cannot be read is skipped)
        let index_dir = repo.root.join("indices").join(&index.id);
        let count = affected.iter().filter_map(|b| shard_count(&index_dir, b)).max().unwrap_or(0);
        for shard in 0..count {
            let generation = match index.shard_generations.get(shard) {
                Some(Some(g)) => g.clone(),
                _ => {
                    return Err(EsException::not_supported(format!(
                        "[{}] deleting snapshots from a repository without shard generations is not supported yet",
                        repo.name
                    )))
                }
            };
            // a shard that fails is only logged in Elasticsearch
            let _ = delete_from_shard(repo, &index.id, shard, &generation, &surviving, &mut out);
        }
    }
    // RepositoryData.removeSnapshots
    let mut next = data.clone();
    next.snapshots.retain(|s| !deleting.contains(s.uuid.as_str()));
    next.details.retain(|u, _| !deleting.contains(u.as_str()));
    for index in &mut next.indices {
        index.snapshots.retain(|u| !deleting.contains(u.as_str()));
        if let Some(updated) = out.generations.get(&index.id) {
            for (&shard, g) in updated {
                if index.shard_generations.len() <= shard {
                    index.shard_generations.resize(shard + 1, None);
                }
                index.shard_generations[shard] = g.clone();
            }
        }
        // ShardGenerations.Builder.build: up to the highest shard left
        while index.shard_generations.last().is_some_and(Option::is_none) {
            index.shard_generations.pop();
        }
    }
    next.indices.retain(|i| !i.snapshots.is_empty());
    // IndexMetaDataGenerations.withRemovedSnapshots
    next.index_metadata_lookup.retain(|u, _| !deleting.contains(u.as_str()));
    let retained: HashSet<String> = next.index_metadata_lookup.values().flatten().map(|(_, k)| k.clone()).collect();
    next.index_metadata_identifiers.retain(|(k, _)| retained.contains(k));
    write_index_gen(node, repo, &mut next, data.gen_id)?;
    // the unreferenced blobs, root and indices then shards
    cleanup_unlinked_root_and_indices_blobs(repo, &next, &root_blobs, &containers);
    for path in &out.paths {
        let _ = fs::remove_file(repo.root.join(path));
    }
    Ok(())
}

/// SnapshotsDeletion.runCleanup: with nothing stale, nothing happens;
/// otherwise the same repository data is written again, then the stale
/// root blobs and index containers are removed. Returns the blobs and bytes
/// removed (DeleteResult).
pub(crate) fn cleanup(node: &Node, repo: &FsRepository, data: &RepositoryData) -> Result<(i64, i64), EsException> {
    let root_blobs = list_blobs(&repo.root);
    let containers = index_containers(repo);
    let surviving: BTreeSet<String> = data.indices.iter().map(|i| i.id.clone()).collect();
    if surviving == containers && stale_root_blobs(data, &root_blobs).is_empty() {
        return Ok((0, 0));
    }
    let mut next = data.clone();
    write_index_gen(node, repo, &mut next, data.gen_id)?;
    // the cleanup runs over the original data (its generation's root blob
    // stays)
    Ok(cleanup_unlinked_root_and_indices_blobs(repo, data, &root_blobs, &containers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_root_blobs_are_temporary_unlisted_and_older_generations() {
        let mut data = RepositoryData::empty();
        data.gen_id = 3;
        data.snapshots.push(SnapshotId { name: "s".into(), uuid: "u1".into() });
        let blobs: Vec<(String, u64)> = ["index-2", "index-3", "index.latest", "snap-u1.dat", "meta-u2.dat", "pending-x", "other"]
            .iter()
            .map(|b| (b.to_string(), 1))
            .collect();
        let stale: Vec<String> = stale_root_blobs(&data, &blobs).into_iter().map(|(b, _)| b).collect();
        assert_eq!(stale, ["index-2", "meta-u2.dat", "pending-x"]);
    }
}
