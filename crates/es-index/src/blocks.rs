// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/block/ClusterBlock.java
//   server/src/main/java/org/elasticsearch/cluster/block/ClusterBlockLevel.java
//   server/src/main/java/org/elasticsearch/cluster/block/ClusterBlocks.java
//     (Builder.addBlocks, indicesBlockedException, indicesAllowReleaseResources)
//   server/src/main/java/org/elasticsearch/cluster/block/ClusterBlockException.java
//     (buildMessageForIndexBlocks, status)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java
//     (APIBlock and its blocks)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataIndexStateService.java
//     (INDEX_CLOSED_BLOCK, createIndexClosingBlock)
//   server/src/main/java/org/elasticsearch/common/ReferenceDocs.java (FLOOD_STAGE_WATERMARK
//     as a 9.6 release renders it)
//
// Index-level cluster blocks. Elasticsearch keeps them in ClusterBlocks,
// rebuilt from each index's metadata (its state and its index.blocks.*
// settings) when the state is recovered and kept in step by every update
// that changes those; this node derives them from the metadata whenever a
// request checks them, which gives the same set. There are no global blocks
// here (no state-not-recovered or no-master window on a single node).

use core_codec_lucene::java_hash::hash_code_order;

use crate::errors::EsException;

/// ClusterBlockLevel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockLevel {
    Read,
    Write,
    MetadataRead,
    MetadataWrite,
    Refresh,
}

/// ClusterBlock, as far as index blocks use it.
#[derive(Debug, PartialEq, Eq)]
pub struct ClusterBlock {
    pub id: i32,
    pub description: &'static str,
    /// RestStatus name and code
    pub status: (&'static str, u16),
    /// isAllowReleaseResources: deleting the index stays allowed
    pub allow_release_resources: bool,
    levels: &'static [BlockLevel],
}

impl ClusterBlock {
    pub fn contains(&self, level: BlockLevel) -> bool {
        self.levels.contains(&level)
    }

    /// ClusterBlock.hashCode: 31 * Integer.hashCode(id) + Objects.hashCode(uuid);
    /// index blocks carry no uuid
    fn hash_code(&self) -> i32 {
        self.id.wrapping_mul(31)
    }
}

const FORBIDDEN: (&str, u16) = ("FORBIDDEN", 403);
const TOO_MANY_REQUESTS: (&str, u16) = ("TOO_MANY_REQUESTS", 429);

/// MetadataIndexStateService.INDEX_CLOSED_BLOCK
pub static INDEX_CLOSED_BLOCK: ClusterBlock = ClusterBlock {
    id: 4,
    description: "index closed",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::Read, BlockLevel::Write],
};
/// MetadataIndexStateService.createIndexClosingBlock: the temporary block
/// of an index being closed (its UUID, random per closing, kept apart)
pub static INDEX_CLOSING_BLOCK: ClusterBlock = ClusterBlock {
    id: 4,
    description: "index preparing to close. Reopen the index to allow writes again or retry closing the index to fully close the index.",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::Write],
};
/// IndexMetadata.INDEX_READ_ONLY_BLOCK
pub static INDEX_READ_ONLY_BLOCK: ClusterBlock = ClusterBlock {
    id: 5,
    description: "index read-only (api)",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::Write, BlockLevel::MetadataWrite],
};
/// IndexMetadata.INDEX_READ_BLOCK
pub static INDEX_READ_BLOCK: ClusterBlock = ClusterBlock {
    id: 7,
    description: "index read (api)",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::Read],
};
/// IndexMetadata.INDEX_WRITE_BLOCK
pub static INDEX_WRITE_BLOCK: ClusterBlock = ClusterBlock {
    id: 8,
    description: "index write (api)",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::Write],
};
/// IndexMetadata.INDEX_METADATA_BLOCK
pub static INDEX_METADATA_BLOCK: ClusterBlock = ClusterBlock {
    id: 9,
    description: "index metadata (api)",
    status: FORBIDDEN,
    allow_release_resources: false,
    levels: &[BlockLevel::MetadataWrite, BlockLevel::MetadataRead],
};
/// IndexMetadata.INDEX_READ_ONLY_ALLOW_DELETE_BLOCK
pub static INDEX_READ_ONLY_ALLOW_DELETE_BLOCK: ClusterBlock = ClusterBlock {
    id: 12,
    description: "disk usage exceeded flood-stage watermark, index has read-only-allow-delete block; for more information, see \
                  https://www.elastic.co/docs/troubleshoot/elasticsearch/fix-watermark-errors?version=9.6",
    status: TOO_MANY_REQUESTS,
    allow_release_resources: true,
    levels: &[BlockLevel::Write],
};

/// IndexMetadata.APIBlock: name, setting and block, in declaration order.
pub const API_BLOCKS: [(&str, &str, &ClusterBlock); 5] = [
    ("read_only", "index.blocks.read_only", &INDEX_READ_ONLY_BLOCK),
    ("read", "index.blocks.read", &INDEX_READ_BLOCK),
    ("write", "index.blocks.write", &INDEX_WRITE_BLOCK),
    ("metadata", "index.blocks.metadata", &INDEX_METADATA_BLOCK),
    ("read_only_allow_delete", "index.blocks.read_only_allow_delete", &INDEX_READ_ONLY_ALLOW_DELETE_BLOCK),
];

/// ClusterBlocks.Builder.addBlocks: the blocks an index's metadata gives
/// it, from its state and its (validated) index.blocks.* settings.
pub fn index_blocks<'a>(closed: bool, setting: impl Fn(&str) -> Option<&'a str>) -> Vec<&'static ClusterBlock> {
    let mut out: Vec<&'static ClusterBlock> = Vec::new();
    if closed {
        out.push(&INDEX_CLOSED_BLOCK);
    }
    for (_, key, block) in API_BLOCKS {
        if setting(key) == Some("true") {
            out.push(block);
        }
    }
    out
}

/// An index's blocks at one level.
pub fn at_level(blocks: &[&'static ClusterBlock], level: BlockLevel) -> Vec<&'static ClusterBlock> {
    blocks.iter().copied().filter(|b| b.contains(level)).collect()
}

/// ClusterBlocks.indicesBlockedException: `indices` (name and all its
/// blocks) as the request names them; None when none is blocked at `level`.
pub fn indices_blocked_exception(level: BlockLevel, indices: &[(&str, &[&'static ClusterBlock])]) -> Option<EsException> {
    let blocked: Vec<(&str, Vec<&'static ClusterBlock>)> =
        indices.iter().map(|(name, blocks)| (*name, at_level(blocks, level))).filter(|(_, b)| !b.is_empty()).collect();
    exception(blocked)
}

/// ClusterBlocks.indexBlockedException for one index.
pub fn index_blocked_exception(level: BlockLevel, index: &str, blocks: &[&'static ClusterBlock]) -> Option<EsException> {
    indices_blocked_exception(level, &[(index, blocks)])
}

/// ClusterBlocks.indicesAllowReleaseResources: the METADATA_WRITE blocks
/// that do not let an index's resources be released (deleted).
pub fn indices_allow_release_resources(indices: &[(&str, &[&'static ClusterBlock])]) -> Option<EsException> {
    let blocked: Vec<(&str, Vec<&'static ClusterBlock>)> = indices
        .iter()
        .map(|(name, blocks)| {
            let b = at_level(blocks, BlockLevel::MetadataWrite).into_iter().filter(|b| !b.allow_release_resources).collect();
            (*name, b)
        })
        .filter(|(_, b): &(&str, Vec<_>)| !b.is_empty())
        .collect();
    exception(blocked)
}

/// new ClusterBlockException(Map<String, Set<ClusterBlock>>): the indices
/// in the iteration order of the HashMap they were put into, each one's
/// blocks in that of the HashSet Sets.union built.
fn exception(blocked: Vec<(&str, Vec<&'static ClusterBlock>)>) -> Option<EsException> {
    // a name named twice is put once (its first place)
    let mut entries: Vec<(&str, Vec<&'static ClusterBlock>)> = Vec::new();
    for (name, blocks) in blocked {
        if !entries.iter().any(|(n, _)| *n == name) {
            entries.push((name, blocks));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let names: Vec<&str> = entries.iter().map(|(n, _)| *n).collect();
    let mut reason = String::new();
    let mut all: Vec<&'static ClusterBlock> = Vec::new();
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        let (name, blocks) = &entries[i];
        let hashes: Vec<i32> = blocks.iter().map(|b| b.hash_code()).collect();
        let ordered: Vec<String> = hash_code_order(&hashes)
            .into_iter()
            .map(|j| {
                let b = blocks[j];
                format!("{}/{}/{}", b.status.0, b.id, b.description)
            })
            .collect();
        reason.push_str(&format!("index [{name}] blocked by: [{}];", ordered.join(", ")));
        all.extend(blocks.iter().copied());
    }
    Some(EsException::new("cluster_block_exception", reason, status(&all)))
}

/// ClusterBlockException.status: the highest status of the blocks that are
/// not TOO_MANY_REQUESTS, else TOO_MANY_REQUESTS.
fn status(blocks: &[&'static ClusterBlock]) -> u16 {
    blocks.iter().map(|b| b.status.1).filter(|&s| s != TOO_MANY_REQUESTS.1).max().unwrap_or(TOO_MANY_REQUESTS.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_blocks_follow_the_metadata() {
        let settings = [("index.blocks.read_only", "true"), ("index.blocks.read", "false"), ("index.blocks.metadata", "true")];
        let get = |k: &str| settings.iter().find(|(s, _)| *s == k).map(|(_, v)| *v);
        let blocks = index_blocks(false, get);
        assert_eq!(blocks.iter().map(|b| b.id).collect::<Vec<_>>(), vec![5, 9]);
        assert_eq!(index_blocks(true, |_| None).iter().map(|b| b.id).collect::<Vec<_>>(), vec![4]);
    }

    #[test]
    fn exceptions_read_as_elasticsearch_writes_them() {
        let all = [&INDEX_READ_ONLY_BLOCK, &INDEX_READ_BLOCK, &INDEX_METADATA_BLOCK];
        let e = index_blocked_exception(BlockLevel::MetadataWrite, "zz-bl-all", &all).unwrap();
        assert_eq!(e.reason, "index [zz-bl-all] blocked by: [FORBIDDEN/9/index metadata (api), FORBIDDEN/5/index read-only (api)];");
        assert_eq!(e.status, 403);
        assert!(index_blocked_exception(BlockLevel::Write, "x", &[&INDEX_METADATA_BLOCK]).is_none());
        // a HashMap over the names (the probe's order)
        let m = [&INDEX_METADATA_BLOCK];
        let ro = [&INDEX_READ_ONLY_BLOCK];
        let e = indices_blocked_exception(
            BlockLevel::MetadataWrite,
            &[("zz-bl-ro", &ro), ("zz-bl-w", &[&INDEX_WRITE_BLOCK]), ("zz-bl-m", &m), ("zz-bl-all", &all)],
        )
        .unwrap();
        assert_eq!(
            e.reason,
            "index [zz-bl-m] blocked by: [FORBIDDEN/9/index metadata (api)];index [zz-bl-ro] blocked by: [FORBIDDEN/5/index \
             read-only (api)];index [zz-bl-all] blocked by: [FORBIDDEN/9/index metadata (api), FORBIDDEN/5/index read-only (api)];"
        );
        // only retryable statuses: 429; mixed: the other one
        let d = [&INDEX_READ_ONLY_ALLOW_DELETE_BLOCK];
        assert_eq!(index_blocked_exception(BlockLevel::Write, "d", &d).unwrap().status, 429);
        assert_eq!(indices_blocked_exception(BlockLevel::Write, &[("d", &d), ("w", &[&INDEX_WRITE_BLOCK])]).unwrap().status, 403);
        // read_only_allow_delete lets a delete through, read_only does not
        assert!(indices_allow_release_resources(&[("d", &d)]).is_none());
        assert_eq!(indices_allow_release_resources(&[("ro", &ro)]).unwrap().reason, "index [ro] blocked by: [FORBIDDEN/5/index read-only (api)];");
    }
}
