// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/recovery/RecoveryAction.java (NAME)
//   action/admin/indices/recovery/RecoveryRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/indices/recovery/ShardRecoveryInfo.java (StreamInput
//     constructor, writeTo, blockedByGate)
//   indices/recovery/RecoveryState.java (Stage, the StreamInput
//     constructor and writeTo of the state, Timer, Index,
//     RecoveryFilesDetails, FileDetail, Translog, VerifyIndex)
//   common/io/stream/StreamInput.java (readMapValues)
//
// The recovery action's node level forms: the request, and the recovery
// state of each shard copy a node answers with. A state read here is the
// copy's state as its node last saw it: its timers carry the elapsed time
// at the moment the node wrote them.

use es_codec::stream::{StreamError, StreamIn, StreamOut};

use core_codec_lucene::java_hash::expected_size_map_order;
use es_index::recovery_state::{translog_recovered_percent, FileDetail, FileFigures};

use crate::broadcast_by_node::BroadcastRequest;
use crate::discovery::DiscoveryNode;
use crate::get::ShardId;
use crate::routing_table::{read_priority, write_priority, RecoverySource};
use crate::search::WireError;
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// RecoveryAction.NAME
pub const RECOVERY_ACTION_NAME: &str = "indices:monitor/recovery";

fn recovery_priority_in_recovery_state() -> TransportVersion {
    TransportVersion::from_name("recovery_priority_in_recovery_state")
}

fn recovery_stage_created() -> TransportVersion {
    TransportVersion::from_name("recovery_stage_created")
}

fn recovery_local_retry_count_in_recovery_state() -> TransportVersion {
    TransportVersion::from_name("recovery_local_retry_count_in_recovery_state")
}

fn gate_in_recovery_response() -> TransportVersion {
    TransportVersion::from_name("gate_in_recovery_response")
}

/// RecoveryRequest: the broadcast request, then whether the files'
/// details are asked for and whether only the recoveries not done are
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryRequest {
    pub broadcast: BroadcastRequest,
    pub detailed: bool,
    pub active_only: bool,
}

impl RecoveryRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<RecoveryRequest> {
        let broadcast = BroadcastRequest::read(input, version)?;
        Ok(RecoveryRequest { broadcast, detailed: input.read_bool()?, active_only: input.read_bool()? })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.broadcast.write(out, version);
        out.write_bool(self.detailed);
        out.write_bool(self.active_only);
    }
}

/// RecoveryState.Stage, with its id
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Created,
    Init,
    Index,
    VerifyIndex,
    Translog,
    Finalize,
    Done,
}

impl Stage {
    pub fn id(self) -> u8 {
        match self {
            Stage::Init => 0,
            Stage::Index => 1,
            Stage::VerifyIndex => 2,
            Stage::Translog => 3,
            Stage::Finalize => 4,
            Stage::Done => 5,
            Stage::Created => 6,
        }
    }

    /// Stage.fromId
    pub fn from_id(id: u8) -> Result<Stage> {
        Ok(match id {
            0 => Stage::Init,
            1 => Stage::Index,
            2 => Stage::VerifyIndex,
            3 => Stage::Translog,
            4 => Stage::Finalize,
            5 => Stage::Done,
            6 => Stage::Created,
            _ => return Err(StreamError(format!("No mapping for id [{}]", id as i8)).into()),
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Stage::Created => "CREATED",
            Stage::Init => "INIT",
            Stage::Index => "INDEX",
            Stage::VerifyIndex => "VERIFY_INDEX",
            Stage::Translog => "TRANSLOG",
            Stage::Finalize => "FINALIZE",
            Stage::Done => "DONE",
        }
    }
}

/// RecoveryState.Timer as written: the wall-clock start and stop, the
/// start on the node's monotonic clock (0 when never started), and the
/// elapsed millis when written
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timer {
    pub start_time: i64,
    pub start_nano_time: i64,
    pub stop_time: i64,
    pub time: i64,
}

impl Timer {
    fn read(input: &mut StreamIn<'_>) -> Result<Timer> {
        Ok(Timer {
            start_time: input.read_vlong()?,
            start_nano_time: input.read_vlong()?,
            stop_time: input.read_vlong()?,
            time: input.read_vlong()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_vlong(self.start_time);
        out.write_vlong(self.start_nano_time);
        out.write_vlong(self.stop_time);
        out.write_vlong(self.time);
    }

    /// Timer.time() of a state read: 0 when never started, else the
    /// elapsed millis written
    pub fn elapsed(&self) -> i64 {
        if self.start_nano_time == 0 {
            0
        } else {
            self.time
        }
    }
}

/// FileDetail(StreamInput)
fn read_file_detail(input: &mut StreamIn<'_>) -> Result<FileDetail> {
    Ok(FileDetail {
        name: input.read_string()?,
        length: input.read_vlong()?,
        recovered: input.read_vlong()?,
        reused: input.read_bool()?,
        recovered_from_snapshot: input.read_long()?,
    })
}

/// FileDetail.writeTo
fn write_file_detail(f: &FileDetail, out: &mut StreamOut) {
    out.write_string(&f.name);
    out.write_vlong(f.length);
    out.write_vlong(f.recovered);
    out.write_bool(f.reused);
    out.write_long(f.recovered_from_snapshot);
}

/// RecoveryState.Index: its timer, the files (RecoveryFilesDetails, in
/// the order the map of their names iterates) and the throttling, in
/// nanos (-1 when unknown)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRecovery {
    pub timer: Timer,
    pub files: Vec<FileDetail>,
    pub complete: bool,
    pub source_throttling_nanos: i64,
    pub target_throttle_nanos: i64,
}

impl IndexRecovery {
    /// the figures of its files
    pub fn figures(&self) -> FileFigures<'_> {
        FileFigures(&self.files)
    }

    fn read(input: &mut StreamIn<'_>) -> Result<IndexRecovery> {
        let timer = Timer::read(input)?;
        // readMapValues: a map of the names, sized for them
        let n = input.read_count()?;
        let mut read = Vec::with_capacity(n);
        for _ in 0..n {
            read.push(read_file_detail(input)?);
        }
        let names: Vec<&str> = read.iter().map(|f| f.name.as_str()).collect();
        let order = expected_size_map_order(&names);
        let mut slots: Vec<Option<FileDetail>> = read.into_iter().map(Some).collect();
        let files = order.into_iter().filter_map(|i| slots[i].take()).collect();
        Ok(IndexRecovery {
            timer,
            files,
            complete: input.read_bool()?,
            source_throttling_nanos: input.read_long()?,
            target_throttle_nanos: input.read_long()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.timer.write(out);
        out.write_vint(self.files.len() as i32);
        for f in &self.files {
            write_file_detail(f, out);
        }
        out.write_bool(self.complete);
        out.write_long(self.source_throttling_nanos);
        out.write_long(self.target_throttle_nanos);
    }
}

/// RecoveryState.Translog: its timer and the operation counts (-1 when
/// unknown)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslogRecovery {
    pub timer: Timer,
    pub recovered: i32,
    pub total: i32,
    pub total_on_start: i32,
    pub total_local: i32,
}

impl TranslogRecovery {
    /// recoveredPercent
    pub fn recovered_percent(&self) -> f32 {
        translog_recovered_percent(self.recovered, self.total)
    }

    fn read(input: &mut StreamIn<'_>) -> Result<TranslogRecovery> {
        Ok(TranslogRecovery {
            timer: Timer::read(input)?,
            recovered: input.read_vint()?,
            total: input.read_vint()?,
            total_on_start: input.read_vint()?,
            total_local: input.read_vint()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        self.timer.write(out);
        out.write_vint(self.recovered);
        out.write_vint(self.total);
        out.write_vint(self.total_on_start);
        out.write_vint(self.total_local);
    }
}

/// RecoveryState: a shard copy's recovery, as its node holds it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryState {
    pub timer: Timer,
    pub stage: Stage,
    pub local_retries: i32,
    pub shard_id: ShardId,
    pub recovery_source: RecoverySource,
    /// ShardRouting.RecoveryPriority
    pub priority: &'static str,
    pub target_node: DiscoveryNode,
    pub source_node: Option<DiscoveryNode>,
    pub index: IndexRecovery,
    pub translog: TranslogRecovery,
    pub verify_index: Timer,
    pub check_index_time: i64,
    pub primary: bool,
}

impl RecoveryState {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<RecoveryState> {
        let timer = Timer::read(input)?;
        let stage = Stage::from_id(input.read_byte()?)?;
        // a node too old to send the count does no local retries
        let local_retries = if version.supports(recovery_local_retry_count_in_recovery_state()) { input.read_vint()? } else { 0 };
        let shard_id = ShardId::read(input)?;
        let recovery_source = RecoverySource::read(input, version)?;
        let priority =
            if version.supports(recovery_priority_in_recovery_state()) { read_priority(input, version)? } else { "UNKNOWN" };
        let target_node = DiscoveryNode::read(input)?;
        let source_node = if input.read_bool()? { Some(DiscoveryNode::read(input)?) } else { None };
        let index = IndexRecovery::read(input)?;
        let translog = TranslogRecovery::read(input)?;
        let verify_index = Timer::read(input)?;
        let check_index_time = input.read_vlong()?;
        Ok(RecoveryState {
            timer,
            stage,
            local_retries,
            shard_id,
            recovery_source,
            priority,
            target_node,
            source_node,
            index,
            translog,
            verify_index,
            check_index_time,
            primary: input.read_bool()?,
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        self.timer.write(out);
        // a node that does not know CREATED reads it as INIT
        if self.stage == Stage::Created && !version.supports(recovery_stage_created()) {
            out.write_byte(Stage::Init.id());
        } else {
            out.write_byte(self.stage.id());
        }
        if version.supports(recovery_local_retry_count_in_recovery_state()) {
            out.write_vint(self.local_retries);
        }
        self.shard_id.write(out);
        self.recovery_source.write(out, version)?;
        if version.supports(recovery_priority_in_recovery_state()) {
            write_priority(self.priority, out, version)?;
        }
        self.target_node.write_to(out);
        match &self.source_node {
            Some(n) => {
                out.write_bool(true);
                n.write_to(out);
            }
            None => out.write_bool(false),
        }
        self.index.write(out);
        self.translog.write(out);
        self.verify_index.write(out);
        out.write_vlong(self.check_index_time);
        out.write_bool(self.primary);
        Ok(())
    }
}

/// ShardRecoveryInfo: a copy's recovery state and the recovery gate it
/// waits behind, if any, with how long it has
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardRecoveryInfo {
    pub state: RecoveryState,
    pub gate: Option<String>,
    /// -1 (NOT_BLOCKED_MILLIS) without a gate
    pub blocked_for_millis: i64,
}

impl ShardRecoveryInfo {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardRecoveryInfo> {
        let state = RecoveryState::read(input, version)?;
        let (gate, blocked_for_millis) = if version.supports(gate_in_recovery_response()) {
            match input.read_optional_string()? {
                Some(g) => (Some(g), input.read_vlong()?),
                None => (None, -1),
            }
        } else {
            (None, -1)
        };
        Ok(ShardRecoveryInfo { state, gate, blocked_for_millis })
    }

    /// blockedByGate: the gate only while the recovery is still queued
    pub fn blocked_by_gate(&self) -> Option<&str> {
        self.gate.as_deref().filter(|_| self.state.stage == Stage::Created)
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        self.state.write(out, version)?;
        if version.supports(gate_in_recovery_response()) {
            let gate = self.blocked_by_gate();
            out.write_optional_string(gate);
            if gate.is_some() {
                out.write_vlong(self.blocked_for_millis);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::TransportAddress;

    fn node(id: &str, port: u16) -> DiscoveryNode {
        DiscoveryNode {
            name: format!("n-{id}"),
            id: id.into(),
            ephemeral_id: "e".into(),
            host_name: "127.0.0.1".into(),
            host_address: "127.0.0.1".into(),
            address: TransportAddress::of(&format!("127.0.0.1:{port}").parse().unwrap()),
            attributes: vec![],
            roles: vec!["data".into()],
            version: 9_06_00_99,
            min_index_version: 1,
            min_read_only_index_version: 1,
            max_index_version: 1,
            external_id: format!("n-{id}"),
        }
    }

    fn timer(start: i64) -> Timer {
        Timer { start_time: start, start_nano_time: 7, stop_time: start + 5, time: 5 }
    }

    fn peer_state(stage: Stage) -> RecoveryState {
        let file = |name: &str, length| FileDetail { name: name.into(), length, recovered: length, reused: false, recovered_from_snapshot: 0 };
        // in the order a map sized for them iterates
        let mut files = vec![file("segments_4", 300), file("_0.cfs", 4000), file("_0.si", 350), file("_0.cfe", 400)];
        let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let order = expected_size_map_order(&refs);
        files = order.into_iter().map(|i| files[i].clone()).collect();
        RecoveryState {
            timer: timer(1000),
            stage,
            local_retries: 0,
            shard_id: ShardId { index: "zz-cq1".into(), index_uuid: "u1".into(), shard: 0 },
            recovery_source: RecoverySource::Peer,
            priority: "UNASSIGNED_NEW_PRIMARY",
            target_node: node("t", 9371),
            source_node: Some(node("s", 9415)),
            index: IndexRecovery { timer: timer(1001), files, complete: true, source_throttling_nanos: -1, target_throttle_nanos: 12 },
            translog: TranslogRecovery { timer: timer(1002), recovered: 10, total: 10, total_on_start: 10, total_local: 0 },
            verify_index: timer(1003),
            check_index_time: 0,
            primary: false,
        }
    }

    #[test]
    fn a_copys_recovery_reads_back_as_written() {
        let version = TransportVersion::current();
        for (stage, gate) in [(Stage::Done, None), (Stage::Created, Some("g"))] {
            let info = ShardRecoveryInfo { state: peer_state(stage), gate: gate.map(str::to_string), blocked_for_millis: if gate.is_some() { 3 } else { -1 } };
            let mut out = StreamOut::new();
            info.write(&mut out, version).unwrap();
            let bytes = out.into_bytes();
            let mut input = StreamIn::new(&bytes);
            assert_eq!(ShardRecoveryInfo::read(&mut input, version).unwrap(), info);
            assert_eq!(input.remaining(), 0);
        }
        let f = peer_state(Stage::Done);
        assert_eq!(f.index.figures().total_recover_bytes(), 5050);
        assert_eq!(f.index.figures().recovered_files_percent(), 100.0);
        assert_eq!(f.translog.recovered_percent(), 100.0);
    }

    #[test]
    fn a_gate_is_written_only_while_the_recovery_is_queued() {
        let version = TransportVersion::current();
        let info = ShardRecoveryInfo { state: peer_state(Stage::Index), gate: Some("g".into()), blocked_for_millis: 3 };
        let mut out = StreamOut::new();
        info.write(&mut out, version).unwrap();
        let bytes = out.into_bytes();
        let read = ShardRecoveryInfo::read(&mut StreamIn::new(&bytes), version).unwrap();
        assert_eq!((read.gate, read.blocked_for_millis), (None, -1));
    }

    #[test]
    fn a_request_reads_back_as_written() {
        let version = TransportVersion::current();
        let request = RecoveryRequest {
            broadcast: BroadcastRequest {
                parent_task: None,
                indices: vec!["zz-*".into()],
                indices_options: crate::search::IndicesOptions {
                    ignore_unavailable: false,
                    allow_no_indices: true,
                    match_open: true,
                    match_closed: true,
                    include_hidden: false,
                    allow_alias_to_multiple_indices: true,
                    allow_closed_indices: true,
                    allow_selectors: true,
                    include_failure_indices: false,
                    ignore_throttled: false,
                    ignore_aliases: false,
                    resolve_views: false,
                    resolve_datasets: false,
                    resolve_cross_project: false,
                },
                timeout: None,
            },
            detailed: true,
            active_only: false,
        };
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        assert_eq!(RecoveryRequest::read(&mut StreamIn::new(&bytes), version).unwrap(), request);
    }
}
