// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/indices/recovery/RecoveryState.java
//   server/src/main/java/org/elasticsearch/index/shard/StoreRecovery.java (internalRecoverFromStore, addRecoveredFileDetails,
//     StatsDirectoryWrapper)
//   server/src/main/java/org/elasticsearch/common/lucene/Lucene.java (files)
//   server/src/main/java/org/elasticsearch/cluster/routing/RecoverySource.java (Snapshot, LocalShards)
//   server/src/main/java/org/elasticsearch/repositories/blobstore/FileRestoreContext.java (restore)
// and apache/lucene 10.5.2
//   lucene/core/src/java/org/apache/lucene/index/SegmentCommitInfo.java (files)
// Origin license: AGPL-3.0-only (elected from triple license); Lucene: Apache-2.0
// Method: direct-port
//
// The recovery a shard copy went through when this node started it: from
// an empty store (a new index), from its existing store (a node restart,
// an index closed or opened) or from a snapshot (a restore, whose INDEX
// stage records the files copied from the repository, none reused). Elasticsearch keeps one RecoveryState per
// shard copy and reports it through the recovery APIs; the stages, timers
// and figures here are the ones a store recovery sets, in its order:
// INIT, INDEX (the commit's files, all of them reused), VERIFY_INDEX,
// TRANSLOG (the replayed operations), FINALIZE, DONE. A store recovery
// runs on the thread that starts the copy here, so a state is complete
// (DONE) once the copy can be seen.

use std::path::Path;
use std::time::Instant;

use core_codec_lucene::java_hash::JavaHashSet;

use crate::engine::BoxErr;
use crate::shard::now_millis;

/// RecoverySource.Type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoverySourceType {
    EmptyStore,
    ExistingStore,
    Snapshot,
    LocalShards,
}

impl RecoverySourceType {
    pub fn name(self) -> &'static str {
        match self {
            RecoverySourceType::EmptyStore => "EMPTY_STORE",
            RecoverySourceType::ExistingStore => "EXISTING_STORE",
            RecoverySourceType::Snapshot => "SNAPSHOT",
            RecoverySourceType::LocalShards => "LOCAL_SHARDS",
        }
    }
}

/// RecoverySource.SnapshotRecoverySource: where a restored copy's files
/// came from (its additional fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotSource {
    pub restore_uuid: String,
    pub repository: String,
    pub snapshot: String,
    /// the snapshot's version, as a release version
    pub version: String,
    /// the same version, its IndexVersion id (the wire form)
    pub version_id: i32,
    /// the snapshot's uuid
    pub snapshot_uuid: String,
    /// the index's name in the snapshot
    pub index: String,
    /// the index's id in the repository (IndexId.getId)
    pub index_id: String,
}

/// RecoveryState.Stage
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Init,
    Index,
    VerifyIndex,
    Translog,
    Finalize,
    Done,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Init => "INIT",
            Stage::Index => "INDEX",
            Stage::VerifyIndex => "VERIFY_INDEX",
            Stage::Translog => "TRANSLOG",
            Stage::Finalize => "FINALIZE",
            Stage::Done => "DONE",
        }
    }
}

/// RecoveryState.Timer: wall-clock start and stop, and the elapsed time
/// from a monotonic clock.
#[derive(Debug, Clone, Default)]
pub struct Timer {
    start_time: i64,
    start_instant: Option<Instant>,
    /// the start on the process's monotonic clock (System.nanoTime), never
    /// 0 once started
    start_nano_time: i64,
    /// the elapsed millis once stopped
    time: Option<i64>,
    stop_time: i64,
}

impl Timer {
    fn start(&mut self) {
        static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let origin = *ORIGIN.get_or_init(Instant::now);
        self.start_time = now_millis();
        let now = Instant::now();
        self.start_instant = Some(now);
        self.start_nano_time = now.duration_since(origin).as_nanos().min(i64::MAX as u128 - 1) as i64 + 1;
    }

    fn stop(&mut self) {
        self.stop_time = now_millis().max(self.start_time);
        self.time = Some(self.elapsed());
    }

    fn elapsed(&self) -> i64 {
        self.start_instant.map_or(0, |i| i.elapsed().as_millis() as i64)
    }

    /// start time in millis since the epoch; 0 when not started
    pub fn start_time(&self) -> i64 {
        self.start_time
    }

    /// start on the monotonic clock in nanos; 0 when not started
    pub fn start_nano_time(&self) -> i64 {
        self.start_nano_time
    }

    /// stop time in millis since the epoch; 0 while running
    pub fn stop_time(&self) -> i64 {
        self.stop_time
    }

    /// elapsed millis: up to the stop, or up to now while running; 0 when
    /// not started
    pub fn time(&self) -> i64 {
        match (self.start_instant, self.time) {
            (None, _) => 0,
            (_, Some(t)) => t,
            (Some(_), None) => self.elapsed().max(0),
        }
    }
}

/// RecoveryState.FileDetail
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDetail {
    pub name: String,
    pub length: i64,
    pub reused: bool,
    pub recovered: i64,
    pub recovered_from_snapshot: i64,
}

impl FileDetail {
    fn fully_recovered(&self) -> bool {
        !self.reused && self.length == self.recovered
    }
}

/// RecoveryState.Index: the Lucene files of the recovery.
#[derive(Debug, Clone, Default)]
pub struct IndexRecovery {
    pub timer: Timer,
    /// RecoveryFilesDetails.fileDetails (a HashMap), in its iteration order
    files: Vec<FileDetail>,
}

impl IndexRecovery {
    /// fileDetails.values(), in the map's iteration order
    pub fn file_details(&self) -> &[FileDetail] {
        &self.files
    }

    /// the figures of its files
    pub fn figures(&self) -> FileFigures<'_> {
        FileFigures(&self.files)
    }
}

/// The figures RecoveryState.Index computes over its files (in the map's
/// iteration order)
#[derive(Debug, Clone, Copy)]
pub struct FileFigures<'a>(pub &'a [FileDetail]);

impl FileFigures<'_> {
    pub fn total_file_count(&self) -> i32 {
        self.0.len() as i32
    }

    pub fn reused_file_count(&self) -> i32 {
        self.0.iter().filter(|f| f.reused).count() as i32
    }

    pub fn recovered_file_count(&self) -> i32 {
        self.0.iter().filter(|f| f.fully_recovered()).count() as i32
    }

    /// totalRecoverFiles: the files not reused
    pub fn total_recover_files(&self) -> i32 {
        self.0.iter().filter(|f| !f.reused).count() as i32
    }

    /// recoveredFilesPercent
    pub fn recovered_files_percent(&self) -> f32 {
        let total = self.total_recover_files();
        let recovered = self.0.iter().filter(|f| !f.reused && f.fully_recovered()).count() as i32;
        if total == 0 && self.0.is_empty() {
            // still in the init phase
            return 0.0;
        }
        if total == recovered {
            100.0
        } else {
            100.0f32 * (recovered as f32 / total as f32)
        }
    }

    pub fn total_bytes(&self) -> i64 {
        self.0.iter().map(|f| f.length).sum()
    }

    pub fn reused_bytes(&self) -> i64 {
        self.0.iter().filter(|f| f.reused).map(|f| f.length).sum()
    }

    pub fn recovered_bytes(&self) -> i64 {
        self.0.iter().map(|f| f.recovered).sum()
    }

    pub fn recovered_from_snapshot_bytes(&self) -> i64 {
        self.0.iter().map(|f| f.recovered_from_snapshot).sum()
    }

    /// totalRecoverBytes: the length of the files not reused
    pub fn total_recover_bytes(&self) -> i64 {
        self.0.iter().filter(|f| !f.reused).map(|f| f.length).sum()
    }

    /// recoveredBytesPercent
    pub fn recovered_bytes_percent(&self) -> f32 {
        let total = self.total_recover_bytes();
        let recovered: i64 = self.0.iter().filter(|f| !f.reused).map(|f| f.recovered).sum();
        if total == 0 && self.0.is_empty() {
            return 0.0;
        }
        if total == recovered {
            100.0
        } else {
            100.0f32 * recovered as f32 / total as f32
        }
    }
}

/// Index.UNKNOWN: no throttling was recorded (a store recovery throttles
/// neither side)
pub const UNKNOWN_THROTTLE_NANOS: i64 = -1;

/// Translog.UNKNOWN
pub const UNKNOWN_OPERATIONS: i32 = -1;

/// RecoveryState.Translog: the operations the recovery replayed.
#[derive(Debug, Clone)]
pub struct TranslogRecovery {
    pub timer: Timer,
    pub recovered: i32,
    pub total: i32,
    pub total_on_start: i32,
}

impl Default for TranslogRecovery {
    fn default() -> Self {
        TranslogRecovery { timer: Timer::default(), recovered: 0, total: UNKNOWN_OPERATIONS, total_on_start: UNKNOWN_OPERATIONS }
    }
}

impl TranslogRecovery {
    /// recoveredPercent
    pub fn recovered_percent(&self) -> f32 {
        translog_recovered_percent(self.recovered, self.total)
    }
}

/// Translog.recoveredPercent of the operations recovered out of the total
pub fn translog_recovered_percent(recovered: i32, total: i32) -> f32 {
    if total == UNKNOWN_OPERATIONS {
        return -1.0;
    }
    if total == 0 {
        return 100.0;
    }
    recovered as f32 * 100.0f32 / total as f32
}

/// RecoveryState.VerifyIndex
#[derive(Debug, Clone, Default)]
pub struct VerifyIndex {
    pub timer: Timer,
    /// millis CheckIndex took: index.shard.check_on_startup is not
    /// supported here, so it never runs
    pub check_index_time: i64,
}

/// RecoveryState of a primary copy recovered from its store on this node.
#[derive(Debug, Clone)]
pub struct RecoveryState {
    pub source: RecoverySourceType,
    /// a SNAPSHOT recovery's source
    pub snapshot: Option<SnapshotSource>,
    pub stage: Stage,
    pub local_retries: i32,
    pub primary: bool,
    /// ShardRouting.RecoveryPriority of the copy's routing
    pub priority: &'static str,
    pub timer: Timer,
    pub index: IndexRecovery,
    pub translog: TranslogRecovery,
    pub verify_index: VerifyIndex,
}

impl RecoveryState {
    /// new RecoveryState(...) then setStage(INIT), which starts the timer.
    pub fn start(source: RecoverySourceType, priority: &'static str) -> RecoveryState {
        let mut timer = Timer::default();
        timer.start();
        RecoveryState {
            source,
            snapshot: None,
            stage: Stage::Init,
            local_retries: 0,
            primary: true,
            priority,
            timer,
            index: IndexRecovery::default(),
            translog: TranslogRecovery::default(),
            verify_index: VerifyIndex::default(),
        }
    }

    /// RecoveryState.setStage, for the transitions of a store recovery.
    pub fn set_stage(&mut self, stage: Stage) {
        let expected = match stage {
            Stage::Init => unreachable!("a recovery starts at INIT"),
            Stage::Index => Stage::Init,
            Stage::VerifyIndex => Stage::Index,
            Stage::Translog => Stage::VerifyIndex,
            Stage::Finalize => Stage::Translog,
            Stage::Done => Stage::Finalize,
        };
        assert_eq!(self.stage, expected, "can't move recovery to stage [{}]", stage.name());
        self.stage = stage;
        match stage {
            Stage::Index => self.index.timer.start(),
            Stage::VerifyIndex => {
                self.index.timer.stop();
                self.verify_index.timer.start();
            }
            Stage::Translog => {
                self.verify_index.timer.stop();
                self.translog.timer.start();
            }
            Stage::Finalize => self.translog.timer.stop(),
            Stage::Done => self.timer.stop(),
            Stage::Init => {}
        }
    }

    /// StoreRecovery.addRecoveredFileDetails: every file of the last
    /// commit, reused, in the order RecoveryFilesDetails' HashMap iterates
    /// them as Lucene.files(segmentInfos) adds them.
    pub fn add_commit_files(&mut self, index_dir: &Path) -> Result<(), BoxErr> {
        let names = commit_files(index_dir)?;
        let mut map = JavaHashSet::new();
        for name in &names {
            map.insert(name);
        }
        for name in map.iter() {
            let length = std::fs::metadata(index_dir.join(name))?.len() as i64;
            self.index.files.push(FileDetail {
                name: name.to_string(),
                length,
                reused: true,
                recovered: 0,
                recovered_from_snapshot: 0,
            });
        }
        Ok(())
    }

    /// StoreRecovery.addIndices: the files the source shards' segments
    /// were copied or linked into, reused, in the order
    /// RecoveryFilesDetails' HashMap iterates them.
    pub fn add_reused_files(&mut self, files: &[(String, i64)]) {
        let mut map = JavaHashSet::new();
        for (name, _) in files {
            map.insert(name);
        }
        for name in map.iter() {
            let length = files.iter().find(|(n, _)| n.as_str() == name).map_or(0, |(_, l)| *l);
            self.index.files.push(FileDetail {
                name: name.to_string(),
                length,
                reused: true,
                recovered: 0,
                recovered_from_snapshot: 0,
            });
        }
    }

    /// FileRestoreContext.restore into an empty store: every file of the
    /// snapshot (physical name, length) recovered from the repository, in
    /// the order RecoveryFilesDetails' HashMap iterates them.
    pub fn add_restored_files(&mut self, files: &[(String, i64)]) {
        let mut map = JavaHashSet::new();
        for (name, _) in files {
            map.insert(name);
        }
        for name in map.iter() {
            let length = files.iter().find(|(n, _)| n.as_str() == name).map_or(0, |(_, l)| *l);
            self.index.files.push(FileDetail {
                name: name.to_string(),
                length,
                reused: false,
                recovered: length,
                recovered_from_snapshot: 0,
            });
        }
    }

    /// Translog.totalOperations / totalOperationsOnStart and the replayed
    /// operations (totalLocal is UNKNOWN in a store recovery).
    pub fn set_translog(&mut self, total: i32, recovered: i32) {
        self.translog.total = total;
        self.translog.total_on_start = total;
        self.translog.recovered = recovered;
    }
}

/// Lucene.files(SegmentInfos) of the latest commit: its segments file, then
/// each segment's SegmentCommitInfo.files() (a HashSet) in iteration order;
/// a name two segments share comes once.
pub(crate) fn commit_files(index_dir: &Path) -> Result<Vec<String>, BoxErr> {
    use core_codec_lucene::segment_infos;
    let names: Vec<String> =
        std::fs::read_dir(index_dir)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let (segments_file, generation) =
        segment_infos::latest_segments_file(&names).ok_or_else(|| format!("no commit in {}", index_dir.display()))?;
    let mut files = vec![segments_file.to_string()];
    let infos = segment_infos::read_commit(&std::fs::read(index_dir.join(&files[0]))?, generation)?;
    for s in &infos.segments {
        let si = std::fs::read(index_dir.join(format!("{}.si", s.name)))?;
        let info = core_codec_lucene::segment_info::read(&si, &s.id, &s.name)?;
        // new HashSet<>(info.files()), then the live docs, the doc values
        // updates' and the field infos' files
        let mut set = JavaHashSet::from_collection(info.files.iter().map(String::as_str));
        if s.del_gen != -1 {
            set.insert(&format!("{}_{}.liv", s.name, core_codec_lucene::segment_writer::to_base36(s.del_gen as u64)));
        }
        for fs in s.dv_update_files.values() {
            for f in fs {
                set.insert(f);
            }
        }
        for f in &s.field_infos_files {
            set.insert(f);
        }
        files.extend(set.iter().map(str::to_string));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_run_their_timers_in_order() {
        let mut rs = RecoveryState::start(RecoverySourceType::EmptyStore, "UNASSIGNED_NEW_PRIMARY");
        assert!(rs.timer.start_time() > 0);
        assert_eq!(rs.timer.stop_time(), 0);
        for stage in [Stage::Index, Stage::VerifyIndex, Stage::Translog] {
            rs.set_stage(stage);
        }
        rs.set_translog(0, 0);
        rs.set_stage(Stage::Finalize);
        rs.set_stage(Stage::Done);
        assert_eq!(rs.stage, Stage::Done);
        assert!(rs.timer.stop_time() >= rs.timer.start_time());
        assert_eq!(rs.translog.recovered_percent(), 100.0);
        // no files: the init-phase figures
        assert_eq!(rs.index.figures().recovered_files_percent(), 0.0);
        assert_eq!(rs.index.figures().recovered_bytes_percent(), 0.0);
    }

    #[test]
    fn reused_files_are_fully_recovered_percentages() {
        let mut index = IndexRecovery::default();
        for (name, length) in [("segments_3", 339), ("_0.si", 357)] {
            index.files.push(FileDetail { name: name.into(), length, reused: true, recovered: 0, recovered_from_snapshot: 0 });
        }
        let f = index.figures();
        assert_eq!(f.recovered_files_percent(), 100.0);
        assert_eq!(f.recovered_bytes_percent(), 100.0);
        assert_eq!((f.total_bytes(), f.reused_bytes(), f.recovered_bytes()), (696, 696, 0));
        assert_eq!((f.total_file_count(), f.reused_file_count(), f.recovered_file_count()), (2, 2, 0));
    }

    #[test]
    fn unknown_translog_totals_report_minus_one_percent() {
        assert_eq!(TranslogRecovery::default().recovered_percent(), -1.0);
    }
}
