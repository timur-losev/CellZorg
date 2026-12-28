// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/block/ClusterBlocks.java (readFrom, writeTo, ProjectBlocks
//     readFrom/writeTo, writeBlockSet, readBlockSet)
//   cluster/block/ClusterBlock.java (ClusterBlock(StreamInput), writeTo)
//   cluster/block/ClusterBlockLevel.java (declaration order)
//   rest/RestStatus.java (readFrom, writeTo: the constant's name)
//   common/io/stream/StreamOutput.java (writeEnumSet)
//
// The cluster blocks as a cluster state carries them on a multi-project
// stream: the global blocks, then per project the blocks of each index
// and the project's global blocks. Sets are written in their iteration
// order; a level set (an EnumSet) in declaration order.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::blocks::{BlockLevel, ClusterBlock};

use crate::version::TransportVersion;

/// ClusterBlockLevel, in declaration order
const LEVELS: [BlockLevel; 5] = [BlockLevel::Read, BlockLevel::Write, BlockLevel::MetadataRead, BlockLevel::MetadataWrite, BlockLevel::Refresh];

/// A cluster block as the wire carries it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireBlock {
    pub id: i32,
    pub uuid: Option<String>,
    pub description: String,
    /// ClusterBlockLevel ordinals, ascending
    pub levels: Vec<u8>,
    pub retryable: bool,
    pub disable_state_persistence: bool,
    /// the RestStatus constant's name
    pub status: String,
    pub allow_release_resources: bool,
}

impl WireBlock {
    /// An index block of this node: none is retryable or keeps the state
    /// from being persisted, none has a UUID.
    pub fn of_index_block(b: &ClusterBlock) -> WireBlock {
        WireBlock {
            id: b.id,
            uuid: None,
            description: b.description.to_string(),
            levels: LEVELS.iter().enumerate().filter(|(_, l)| b.contains(**l)).map(|(i, _)| i as u8).collect(),
            retryable: false,
            disable_state_persistence: false,
            status: b.status.0.to_string(),
            allow_release_resources: b.allow_release_resources,
        }
    }

    /// new ClusterBlock(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> Result<WireBlock> {
        let id = input.read_vint()?;
        let uuid = input.read_optional_string()?;
        let description = input.read_string()?;
        let n = input.read_count()?;
        let mut levels = Vec::with_capacity(n);
        for _ in 0..n {
            levels.push(input.read_enum(LEVELS.len())? as u8);
        }
        levels.sort_unstable();
        levels.dedup();
        let retryable = input.read_bool()?;
        let disable_state_persistence = input.read_bool()?;
        let status = input.read_string()?;
        let allow_release_resources = input.read_bool()?;
        Ok(WireBlock { id, uuid, description, levels, retryable, disable_state_persistence, status, allow_release_resources })
    }

    /// ClusterBlock.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.id);
        out.write_optional_string(self.uuid.as_deref());
        out.write_string(&self.description);
        out.write_vint(self.levels.len() as i32);
        for l in &self.levels {
            out.write_enum(*l as usize);
        }
        out.write_bool(self.retryable);
        out.write_bool(self.disable_state_persistence);
        out.write_string(&self.status);
        out.write_bool(self.allow_release_resources);
    }
}

/// ClusterBlocks.ProjectBlocks
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectBlocks {
    /// index name -> its blocks
    pub indices: Vec<(String, Vec<WireBlock>)>,
    pub project_global: Vec<WireBlock>,
}

/// ClusterBlocks on a multi-project stream
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClusterBlocks {
    pub global: Vec<WireBlock>,
    /// project id -> its blocks (never empty ones)
    pub projects: Vec<(String, ProjectBlocks)>,
}

fn multi_project() -> TransportVersion {
    TransportVersion::from_name("multi_project")
}

fn project_deletion_global_block() -> TransportVersion {
    TransportVersion::from_name("project_deletion_global_block")
}

fn read_set(input: &mut StreamIn<'_>) -> Result<Vec<WireBlock>> {
    let n = input.read_count()?;
    (0..n).map(|_| WireBlock::read(input)).collect()
}

fn write_set(blocks: &[WireBlock], out: &mut StreamOut) {
    out.write_vint(blocks.len() as i32);
    for b in blocks {
        b.write(out);
    }
}

impl ClusterBlocks {
    /// ClusterBlocks.readFrom
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ClusterBlocks> {
        if !version.supports(multi_project()) {
            return Err(StreamError(format!("reading the cluster blocks of transport version [{version}] is not supported yet")));
        }
        let global = read_set(input)?;
        let n = input.read_count()?;
        let mut projects = Vec::with_capacity(n);
        for _ in 0..n {
            let project = input.read_string()?;
            let m = input.read_count()?;
            let mut indices = Vec::with_capacity(m);
            for _ in 0..m {
                let index = input.read_string()?;
                indices.push((index, read_set(input)?));
            }
            let project_global = if version.supports(project_deletion_global_block()) { read_set(input)? } else { Vec::new() };
            projects.push((project, ProjectBlocks { indices, project_global }));
        }
        Ok(ClusterBlocks { global, projects })
    }

    /// ClusterBlocks.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        if !version.supports(multi_project()) {
            return Err(StreamError(format!("writing the cluster blocks for transport version [{version}] is not supported yet")));
        }
        write_set(&self.global, out);
        out.write_vint(self.projects.len() as i32);
        for (project, blocks) in &self.projects {
            out.write_string(project);
            out.write_vint(blocks.indices.len() as i32);
            for (index, set) in &blocks.indices {
                out.write_string(index);
                write_set(set, out);
            }
            if version.supports(project_deletion_global_block()) {
                write_set(&blocks.project_global, out);
            } else if !blocks.project_global.is_empty() {
                return Err(StreamError("project global blocks for a version before project_deletion_global_block".into()));
            }
        }
        Ok(())
    }
}
