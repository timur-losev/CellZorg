// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/routing/RoutingTable.java, cluster/routing/GlobalRoutingTable.java,
//   cluster/routing/IndexRoutingTable.java (readFrom, writeTo)
//   cluster/routing/IndexShardRoutingTable.java (Builder.readFromThin, writeToThin)
//   cluster/routing/ShardRouting.java (ShardRouting(ShardId, StreamInput),
//     writeToThin, RecoveryPriority, Role)
//   cluster/routing/ShardRoutingState.java (values)
//   cluster/routing/RecoverySource.java (readFrom, writeTo, Type and the
//     sources' additional fields)
//   cluster/routing/UnassignedInfo.java (fromStreamInput, writeTo, Reason,
//     AllocationStatus)
//   cluster/routing/RelocationFailureInfo.java, cluster/routing/AllocationId.java
//   index/Index.java, index/shard/ShardId.java, repositories/IndexId.java,
//   snapshots/Snapshot.java, snapshots/SnapshotId.java (writeTo)
//
// The routing table as the transport protocol carries it inside a cluster
// state: per project, the routed indices; per index, its shards in id
// order; per shard, its copies (the primary first, as
// IndexShardRoutingTable keeps them).
//
// JVM artifact: UnassignedInfo's unassignedTimeNanos is System.nanoTime()
// of the reading JVM, never on the wire, and so not part of this model.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::exception::{read_full_exception, FullException};
use crate::version::TransportVersion;

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(StreamError(message.into()))
}

/// Index.writeTo: its name and UUID
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub uuid: String,
}

impl Index {
    pub fn read(input: &mut StreamIn<'_>) -> Result<Index> {
        Ok(Index { name: input.read_string()?, uuid: input.read_string()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_string(&self.uuid);
    }
}

/// ShardRoutingState and its wire values
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShardState {
    Unassigned,
    Initializing,
    Started,
    Relocating,
}

impl ShardState {
    /// ShardRoutingState's name
    pub fn name(self) -> &'static str {
        match self {
            ShardState::Unassigned => "UNASSIGNED",
            ShardState::Initializing => "INITIALIZING",
            ShardState::Started => "STARTED",
            ShardState::Relocating => "RELOCATING",
        }
    }

    fn value(self) -> u8 {
        match self {
            ShardState::Unassigned => 1,
            ShardState::Initializing => 2,
            ShardState::Started => 3,
            ShardState::Relocating => 4,
        }
    }

    fn from_value(v: u8) -> Result<ShardState> {
        Ok(match v {
            1 => ShardState::Unassigned,
            2 => ShardState::Initializing,
            3 => ShardState::Started,
            4 => ShardState::Relocating,
            _ => return err(format!("No routing state mapped for [{v}]")),
        })
    }
}

/// RecoverySource: where a copy that is not yet started recovers from
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverySource {
    EmptyStore,
    ExistingStore {
        bootstrap_new_history_uuid: bool,
    },
    Peer,
    Snapshot {
        restore_uuid: String,
        /// the snapshot's project, its repository, name and UUID
        project: String,
        repository: String,
        snapshot_name: String,
        snapshot_uuid: String,
        /// the index version of the snapshot's index
        version: i32,
        /// IndexId: the index's name and its id in the repository
        index_name: String,
        index_id: String,
    },
    LocalShards,
    ReshardSplit {
        source_index: Index,
        source_shard: i32,
    },
}

fn project_id_in_snapshot() -> TransportVersion {
    TransportVersion::from_name("project_id_in_snapshot")
}

impl RecoverySource {
    /// RecoverySource.readFrom: the Type ordinal, then its fields
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<RecoverySource> {
        Ok(match input.read_byte()? {
            0 => RecoverySource::EmptyStore,
            1 => RecoverySource::ExistingStore { bootstrap_new_history_uuid: input.read_bool()? },
            2 => RecoverySource::Peer,
            3 => {
                let restore_uuid = input.read_string()?;
                let project = if version.supports(project_id_in_snapshot()) { input.read_string()? } else { "default".to_string() };
                RecoverySource::Snapshot {
                    restore_uuid,
                    project,
                    repository: input.read_string()?,
                    snapshot_name: input.read_string()?,
                    snapshot_uuid: input.read_string()?,
                    version: input.read_vint()?,
                    index_name: input.read_string()?,
                    index_id: input.read_string()?,
                }
            }
            4 => RecoverySource::LocalShards,
            5 => RecoverySource::ReshardSplit { source_index: Index::read(input)?, source_shard: input.read_vint()? },
            t => return err(format!("Index {t} out of bounds for length 6")),
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        match self {
            RecoverySource::EmptyStore => out.write_byte(0),
            RecoverySource::ExistingStore { bootstrap_new_history_uuid } => {
                out.write_byte(1);
                out.write_bool(*bootstrap_new_history_uuid);
            }
            RecoverySource::Peer => out.write_byte(2),
            RecoverySource::Snapshot {
                restore_uuid,
                project,
                repository,
                snapshot_name,
                snapshot_uuid,
                version: index_version,
                index_name,
                index_id,
            } => {
                out.write_byte(3);
                out.write_string(restore_uuid);
                if version.supports(project_id_in_snapshot()) {
                    out.write_string(project);
                } else if project != "default" {
                    return err(format!(
                        "Cannot write instance with non-default project id {project} to version before project_id_in_snapshot"
                    ));
                }
                out.write_string(repository);
                out.write_string(snapshot_name);
                out.write_string(snapshot_uuid);
                out.write_vint(*index_version);
                out.write_string(index_name);
                out.write_string(index_id);
            }
            RecoverySource::LocalShards => out.write_byte(4),
            RecoverySource::ReshardSplit { source_index, source_shard } => {
                out.write_byte(5);
                source_index.write(out);
                out.write_vint(*source_shard);
            }
        }
        Ok(())
    }
}

/// ShardRouting.RecoveryPriority, in declaration order
pub const RECOVERY_PRIORITIES: [&str; 7] = [
    "UNASSIGNED_NEW_PRIMARY",
    "UNASSIGNED_UNEXPECTED",
    "UNASSIGNED_EXPECTED",
    "RELOCATION_CAN_REMAIN_NO",
    "RELOCATION_CAN_REMAIN_NOT_PREFERRED",
    "RELOCATE_REBALANCING",
    "UNKNOWN",
];

fn recovery_priority_in_shard_routing() -> TransportVersion {
    TransportVersion::from_name("recovery_priority_in_shard_routing")
}

fn recovery_priority_unknown_and_unassigned_new_primary() -> TransportVersion {
    TransportVersion::from_name("recovery_priority_unknown_and_unassigned_new_primary")
}

/// RecoveryPriority.readFrom: the ordinal, or before the two newer values
/// the legacy ordinals.
pub(crate) fn read_priority(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<&'static str> {
    if version.supports(recovery_priority_unknown_and_unassigned_new_primary()) {
        let o = input.read_enum(RECOVERY_PRIORITIES.len())?;
        Ok(RECOVERY_PRIORITIES[o])
    } else {
        Ok(match input.read_vint()? {
            0 => "UNASSIGNED_UNEXPECTED",
            1 => "UNASSIGNED_EXPECTED",
            2 => "RELOCATION_CAN_REMAIN_NO",
            3 => "RELOCATION_CAN_REMAIN_NOT_PREFERRED",
            4 => "RELOCATE_REBALANCING",
            o => return err(format!("Unexpected value for legacy RecoveryPriority ordinal: {o}")),
        })
    }
}

pub(crate) fn write_priority(priority: &str, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    let Some(o) = RECOVERY_PRIORITIES.iter().position(|p| *p == priority) else {
        return err(format!("unknown recovery priority [{priority}]"));
    };
    if version.supports(recovery_priority_unknown_and_unassigned_new_primary()) {
        out.write_enum(o);
    } else {
        out.write_vint(match priority {
            "UNASSIGNED_NEW_PRIMARY" | "UNASSIGNED_UNEXPECTED" => 0,
            "UNASSIGNED_EXPECTED" => 1,
            "RELOCATION_CAN_REMAIN_NO" => 2,
            "RELOCATION_CAN_REMAIN_NOT_PREFERRED" => 3,
            _ => 4,
        });
    }
    Ok(())
}

/// UnassignedInfo.Reason, in declaration order (written as the ordinal)
pub const UNASSIGNED_REASONS: [&str; 20] = [
    "INDEX_CREATED",
    "CLUSTER_RECOVERED",
    "INDEX_REOPENED",
    "DANGLING_INDEX_IMPORTED",
    "NEW_INDEX_RESTORED",
    "EXISTING_INDEX_RESTORED",
    "REPLICA_ADDED",
    "ALLOCATION_FAILED",
    "NODE_LEFT",
    "REROUTE_CANCELLED",
    "REINITIALIZED",
    "REALLOCATED_REPLICA",
    "PRIMARY_FAILED",
    "FORCED_EMPTY_PRIMARY",
    "MANUAL_ALLOCATION",
    "INDEX_CLOSED",
    "NODE_RESTARTING",
    "UNPROMOTABLE_REPLICA",
    "RESHARD_ADDED",
    "RECOVERY_CANCELLED",
];

/// UnassignedInfo.AllocationStatus by id, as its value() names them
pub const ALLOCATION_STATUSES: [&str; 6] =
    ["deciders_no", "no_valid_shard_copy", "deciders_throttled", "fetching_shard_data", "delayed_allocation", "no_attempt"];

/// UnassignedInfo as the wire carries it
#[derive(Debug, Clone, PartialEq)]
pub struct UnassignedInfo {
    /// one of UNASSIGNED_REASONS
    pub reason: &'static str,
    pub at_millis: i64,
    pub delayed: bool,
    pub message: Option<String>,
    /// the failure as read from another node; this node never writes one
    pub failure: Option<FullException>,
    pub failed_allocations: i32,
    /// one of ALLOCATION_STATUSES
    pub last_allocation_status: &'static str,
    pub failed_node_ids: Vec<String>,
    pub last_allocated_node_id: Option<String>,
}

fn unassignedinfo_reshard_added() -> TransportVersion {
    TransportVersion::from_name("unassignedinfo_reshard_added")
}

fn unassignedinfo_recovery_cancelled() -> TransportVersion {
    TransportVersion::from_name("unassignedinfo_recovery_cancelled")
}

impl UnassignedInfo {
    /// UnassignedInfo.fromStreamInput
    pub fn read(input: &mut StreamIn<'_>) -> Result<UnassignedInfo> {
        let r = input.read_byte()? as usize;
        let Some(reason) = UNASSIGNED_REASONS.get(r) else {
            return err(format!("Index {r} out of bounds for length {}", UNASSIGNED_REASONS.len()));
        };
        let at_millis = input.read_long()?;
        let delayed = input.read_bool()?;
        let message = input.read_optional_string()?;
        let failure = read_full_exception(input)?;
        let failed_allocations = input.read_vint()?;
        let s = input.read_byte()? as usize;
        let Some(last_allocation_status) = ALLOCATION_STATUSES.get(s) else {
            return err(format!("Unknown AllocationStatus value [{s}]"));
        };
        let failed_node_ids = input.read_string_collection()?;
        let last_allocated_node_id = input.read_optional_string()?;
        Ok(UnassignedInfo {
            reason,
            at_millis,
            delayed,
            message,
            failure,
            failed_allocations,
            last_allocation_status,
            failed_node_ids,
            last_allocated_node_id,
        })
    }

    /// UnassignedInfo.writeTo: a reason the receiver's version does not know
    /// falls back as Elasticsearch falls back.
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        let reason = if self.reason == "RESHARD_ADDED" && !version.supports(unassignedinfo_reshard_added()) {
            "FORCED_EMPTY_PRIMARY"
        } else if self.reason == "RECOVERY_CANCELLED" && !version.supports(unassignedinfo_recovery_cancelled()) {
            if self.failed_allocations > 0 {
                "ALLOCATION_FAILED"
            } else {
                "MANUAL_ALLOCATION"
            }
        } else {
            self.reason
        };
        let Some(r) = UNASSIGNED_REASONS.iter().position(|x| *x == reason) else {
            return err(format!("unknown unassigned reason [{reason}]"));
        };
        out.write_byte(r as u8);
        out.write_long(self.at_millis);
        out.write_bool(self.delayed);
        out.write_optional_string(self.message.as_deref());
        if self.failure.is_some() {
            return err("writing an unassigned shard's failure read from another node is not supported yet");
        }
        // writeException(null)
        out.write_bool(false);
        out.write_vint(self.failed_allocations);
        let Some(s) = ALLOCATION_STATUSES.iter().position(|x| *x == self.last_allocation_status) else {
            return err(format!("unknown allocation status [{}]", self.last_allocation_status));
        };
        out.write_byte(s as u8);
        out.write_string_collection(&self.failed_node_ids);
        out.write_optional_string(self.last_allocated_node_id.as_deref());
        Ok(())
    }
}

/// ShardRouting.Role and its codes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Default,
    IndexOnly,
    SearchOnly,
}

/// One copy of a shard (ShardRouting without its ShardId, which the
/// shard's table holds)
#[derive(Debug, Clone, PartialEq)]
pub struct ShardRouting {
    pub current_node_id: Option<String>,
    pub relocating_node_id: Option<String>,
    pub primary: bool,
    pub state: ShardState,
    /// present exactly when UNASSIGNED or INITIALIZING
    pub recovery_source: Option<RecoverySource>,
    /// one of RECOVERY_PRIORITIES, present unless STARTED
    pub recovery_priority: Option<&'static str>,
    pub unassigned_info: Option<UnassignedInfo>,
    /// RelocationFailureInfo: the failed relocations
    pub failed_relocations: i32,
    /// AllocationId: its id and relocation id
    pub allocation_id: Option<(String, Option<String>)>,
    /// written when RELOCATING, INITIALIZING or STARTED (else -1,
    /// UNAVAILABLE_EXPECTED_SHARD_SIZE)
    pub expected_shard_size: i64,
    pub role: Role,
}

fn initialize_from_unassigned_xor_relocation() -> TransportVersion {
    TransportVersion::from_name("shard_routing_initialize_from_unassigned_xor_relocation")
}

impl ShardRouting {
    /// new ShardRouting(shardId, in)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardRouting> {
        let current_node_id = input.read_optional_string()?;
        let relocating_node_id = input.read_optional_string()?;
        let primary = input.read_bool()?;
        let state = ShardState::from_value(input.read_byte()?)?;
        let recovery_source = match state {
            ShardState::Unassigned | ShardState::Initializing => Some(RecoverySource::read(input, version)?),
            _ => None,
        };
        let recovery_priority = if version.supports(recovery_priority_in_shard_routing()) {
            if state != ShardState::Started {
                Some(read_priority(input, version)?)
            } else {
                None
            }
        } else {
            // an arbitrary value valid for the state, as Elasticsearch picks it
            match state {
                ShardState::Unassigned => Some("UNASSIGNED_UNEXPECTED"),
                ShardState::Initializing if relocating_node_id.is_some() => Some("RELOCATION_CAN_REMAIN_NO"),
                ShardState::Initializing => Some("UNASSIGNED_UNEXPECTED"),
                ShardState::Relocating => Some("RELOCATION_CAN_REMAIN_NO"),
                ShardState::Started => None,
            }
        };
        let remote_unassigned_info = if input.read_bool()? { Some(UnassignedInfo::read(input)?) } else { None };
        let unassigned_info = if !version.supports(initialize_from_unassigned_xor_relocation())
            && state == ShardState::Initializing
            && remote_unassigned_info.is_none()
            && relocating_node_id.is_none()
        {
            // new UnassignedInfo(REINITIALIZED, null): now, not delayed
            Some(UnassignedInfo {
                reason: "REINITIALIZED",
                at_millis: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
                delayed: false,
                message: None,
                failure: None,
                failed_allocations: 0,
                last_allocation_status: "no_attempt",
                failed_node_ids: Vec::new(),
                last_allocated_node_id: None,
            })
        } else {
            remote_unassigned_info
        };
        let failed_relocations = input.read_vint()?;
        let allocation_id = if input.read_bool()? { Some((input.read_string()?, input.read_optional_string()?)) } else { None };
        let expected_shard_size = match state {
            ShardState::Relocating | ShardState::Initializing | ShardState::Started => input.read_long()?,
            ShardState::Unassigned => -1,
        };
        let role = match input.read_byte()? {
            0 => Role::Default,
            1 => Role::IndexOnly,
            2 => Role::SearchOnly,
            c => return err(format!("unknown role [{c}]")),
        };
        Ok(ShardRouting {
            current_node_id,
            relocating_node_id,
            primary,
            state,
            recovery_source,
            recovery_priority,
            unassigned_info,
            failed_relocations,
            allocation_id,
            expected_shard_size,
            role,
        })
    }

    /// ShardRouting.writeToThin
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        out.write_optional_string(self.current_node_id.as_deref());
        out.write_optional_string(self.relocating_node_id.as_deref());
        out.write_bool(self.primary);
        out.write_byte(self.state.value());
        if matches!(self.state, ShardState::Unassigned | ShardState::Initializing) {
            match &self.recovery_source {
                Some(source) => source.write(out, version)?,
                None => return err("an unassigned or initializing shard copy needs a recovery source"),
            }
        }
        if self.state != ShardState::Started && version.supports(recovery_priority_in_shard_routing()) {
            match self.recovery_priority {
                Some(p) => write_priority(p, out, version)?,
                None => return err("a shard copy that is not started needs a recovery priority"),
            }
        }
        match &self.unassigned_info {
            Some(info) => {
                out.write_bool(true);
                info.write(out, version)?;
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.failed_relocations);
        match &self.allocation_id {
            Some((id, relocation_id)) => {
                out.write_bool(true);
                out.write_string(id);
                out.write_optional_string(relocation_id.as_deref());
            }
            None => out.write_bool(false),
        }
        if matches!(self.state, ShardState::Relocating | ShardState::Initializing | ShardState::Started) {
            out.write_long(self.expected_shard_size);
        }
        out.write_byte(match self.role {
            Role::Default => 0,
            Role::IndexOnly => 1,
            Role::SearchOnly => 2,
        });
        Ok(())
    }
}

/// IndexRoutingTable: the index and, by shard id, the shard's copies
#[derive(Debug, Clone, PartialEq)]
pub struct IndexRoutingTable {
    pub index: Index,
    pub shards: Vec<Vec<ShardRouting>>,
}

impl IndexRoutingTable {
    /// IndexRoutingTable.readFrom
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndexRoutingTable> {
        let index = Index::read(input)?;
        let n = input.read_count()?;
        let mut shards = Vec::with_capacity(n);
        for expected in 0..n {
            // IndexShardRoutingTable.Builder.readFromThin
            let id = input.read_vint()?;
            if id as usize != expected {
                return err(format!("index [{}] sends shard [{id}] in the place of shard [{expected}]", index.name));
            }
            let copies = input.read_count()?;
            let mut table = Vec::with_capacity(copies);
            for _ in 0..copies {
                table.push(ShardRouting::read(input, version)?);
            }
            shards.push(table);
        }
        Ok(IndexRoutingTable { index, shards })
    }

    /// IndexRoutingTable.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        self.index.write(out);
        out.write_vint(self.shards.len() as i32);
        for (id, copies) in self.shards.iter().enumerate() {
            out.write_vint(id as i32);
            out.write_vint(copies.len() as i32);
            for copy in copies {
                copy.write(out, version)?;
            }
        }
        Ok(())
    }
}

/// RoutingTable.readFrom: the routed indices
pub fn read_routing_table(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<IndexRoutingTable>> {
    let n = input.read_count()?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(IndexRoutingTable::read(input, version)?);
    }
    Ok(out)
}

/// RoutingTable.writeTo
pub fn write_routing_table(indices: &[IndexRoutingTable], out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    out.write_vint(indices.len() as i32);
    for index in indices {
        index.write(out, version)?;
    }
    Ok(())
}
