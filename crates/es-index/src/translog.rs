// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/translog/Translog.java (getLastSyncedGlobalCheckpoint)
//   server/src/main/java/org/elasticsearch/index/translog/TranslogWriter.java
//   server/src/main/java/org/elasticsearch/index/translog/TranslogReader.java
//   server/src/main/java/org/elasticsearch/index/translog/TranslogDeletionPolicy.java
//
// The shard's write-ahead log in Elasticsearch's on-disk layout:
// translog-<gen>.tlog files, translog.ckp for the current generation and
// translog-<gen>.ckp copies for closed generations. Operations are appended
// to the current generation; sync() fsyncs it and rewrites translog.ckp
// (offset, op count, seq_no range, global checkpoint, minimum generation).
// A flush rolls to a new generation; generations whose operations are all
// covered by the safe commit's local checkpoint are deleted.
//
// JVM artifacts not carried over: the in-memory write buffer with its
// 1 MiB flush threshold, reader reference counting and the read/write lock
// pair (the engine serialises access), ChannelFactory indirection.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use es_codec::translog::{self as ckp_codec, Checkpoint};
use es_codec::translog_ops::{
    self, commit_checkpoint_file_name, empty_checkpoint, header_bytes, translog_file_name, Operation,
    CHECKPOINT_FILE_NAME, UNASSIGNED_SEQ_NO,
};

pub type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// A closed generation.
struct Reader {
    generation: i64,
    checkpoint: Checkpoint,
}

impl Reader {
    /// Checkpoint.maxEffectiveSeqNo
    fn max_effective_seq_no(&self) -> i64 {
        let c = &self.checkpoint;
        if c.trimmed_above_seq_no == UNASSIGNED_SEQ_NO {
            c.max_seq_no
        } else {
            c.trimmed_above_seq_no.min(c.max_seq_no)
        }
    }
}

struct Writer {
    generation: i64,
    primary_term: i64,
    file: File,
    offset: i64,
    num_ops: i32,
    min_seq_no: i64,
    max_seq_no: i64,
    last_synced: Checkpoint,
}

pub struct Translog {
    dir: PathBuf,
    uuid: String,
    readers: Vec<Reader>,
    current: Writer,
    global_checkpoint: i64,
    /// local checkpoint of the safe commit (TranslogDeletionPolicy)
    local_checkpoint_of_safe_commit: i64,
}

/// TranslogStats' figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslogFigures {
    pub operations: i64,
    pub size_in_bytes: i64,
    pub uncommitted_operations: i64,
    pub uncommitted_size_in_bytes: i64,
    pub earliest_last_modified_age: i64,
}

/// Location of an appended operation (generation, offset, size).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub generation: i64,
    pub offset: i64,
    pub size: i32,
}

fn write_checkpoint(path: &Path, c: &Checkpoint) -> std::io::Result<()> {
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    f.write_all(&ckp_codec::write(c))?;
    f.sync_all()
}

impl Translog {
    /// Translog.createEmptyTranslog: wipe `dir`, write generation 1 (header
    /// only) and its checkpoint. Returns the new translog UUID.
    pub fn create_empty(dir: &Path, initial_global_checkpoint: i64, primary_term: i64) -> Result<String, BoxErr> {
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        std::fs::create_dir_all(dir)?;
        let uuid = crate::uuids::random_base64_uuid();
        let header = header_bytes(&uuid, primary_term);
        let mut f = OpenOptions::new().write(true).create_new(true).open(dir.join(translog_file_name(1)))?;
        f.write_all(&header)?;
        f.sync_all()?;
        let ckp = empty_checkpoint(header.len() as i64, 1, initial_global_checkpoint, 1);
        write_checkpoint(&dir.join(CHECKPOINT_FILE_NAME), &ckp)?;
        es_codec::state_format::fsync_dir(dir)?;
        Ok(uuid)
    }

    /// Open an existing translog (Translog constructor with recovery): the
    /// generations from the checkpoint's minimum up to its generation become
    /// readers, and a new generation is started for writing.
    pub fn open(
        dir: &Path,
        expected_uuid: &str,
        primary_term: i64,
        local_checkpoint_of_safe_commit: i64,
    ) -> Result<Translog, BoxErr> {
        let checkpoint = ckp_codec::read(&std::fs::read(dir.join(CHECKPOINT_FILE_NAME))?)?;
        let mut readers = Vec::new();
        for generation in checkpoint.min_translog_generation..=checkpoint.generation {
            let ckp = if generation == checkpoint.generation {
                checkpoint.clone()
            } else {
                ckp_codec::read(&std::fs::read(dir.join(commit_checkpoint_file_name(generation)))?)?
            };
            let file = std::fs::read(dir.join(translog_file_name(generation)))?;
            translog_ops::read_header(&file, Some(expected_uuid))?;
            if (file.len() as i64) < ckp.offset {
                return Err(format!("translog generation {generation} is shorter than its checkpoint").into());
            }
            readers.push(Reader { generation, checkpoint: ckp });
        }
        let commit_ckp = dir.join(commit_checkpoint_file_name(checkpoint.generation));
        if commit_ckp.exists() {
            let existing = ckp_codec::read(&std::fs::read(&commit_ckp)?)?;
            if existing.offset != checkpoint.offset || existing.num_ops != checkpoint.num_ops {
                return Err(format!("checkpoint file {} already exists but has corrupted content", commit_ckp.display()).into());
            }
        } else {
            write_checkpoint(&commit_ckp, &checkpoint)?;
        }
        let min_gen = readers.first().map(|r| r.generation).unwrap_or(checkpoint.generation + 1);
        let current = Self::create_writer(dir, expected_uuid, checkpoint.generation + 1, primary_term, checkpoint.global_checkpoint, min_gen)?;
        Ok(Translog {
            dir: dir.to_path_buf(),
            uuid: expected_uuid.to_string(),
            readers,
            current,
            global_checkpoint: checkpoint.global_checkpoint,
            local_checkpoint_of_safe_commit,
        })
    }

    /// TranslogWriter.create: header, then translog.ckp pointing at it.
    fn create_writer(
        dir: &Path,
        uuid: &str,
        generation: i64,
        primary_term: i64,
        global_checkpoint: i64,
        min_translog_generation: i64,
    ) -> Result<Writer, BoxErr> {
        let header = header_bytes(uuid, primary_term);
        let path = dir.join(translog_file_name(generation));
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(&path)?;
        file.write_all(&header)?;
        file.sync_all()?;
        let ckp = empty_checkpoint(header.len() as i64, generation, global_checkpoint, min_translog_generation);
        write_checkpoint(&dir.join(CHECKPOINT_FILE_NAME), &ckp)?;
        es_codec::state_format::fsync_dir(dir)?;
        Ok(Writer {
            generation,
            primary_term,
            file,
            offset: header.len() as i64,
            num_ops: 0,
            min_seq_no: translog_ops::NO_OPS_PERFORMED,
            max_seq_no: translog_ops::NO_OPS_PERFORMED,
            last_synced: ckp,
        })
    }

    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn current_generation(&self) -> i64 {
        self.current.generation
    }

    pub fn set_global_checkpoint(&mut self, gcp: i64) {
        self.global_checkpoint = gcp;
    }

    /// Translog.getLastSyncedGlobalCheckpoint: the global checkpoint the
    /// current generation's checkpoint file holds.
    pub fn last_synced_global_checkpoint(&self) -> i64 {
        self.current.last_synced.global_checkpoint
    }

    /// Translog.add (the write is buffered by the OS until sync()).
    pub fn add(&mut self, op: &Operation) -> Result<Location, BoxErr> {
        if op.primary_term() > self.current.primary_term {
            return Err(format!(
                "Operation term is newer than the current term; current term[{}], operation term[{op:?}]",
                self.current.primary_term
            )
            .into());
        }
        let bytes = translog_ops::serialize(op);
        self.current.file.write_all(&bytes)?;
        let loc = Location { generation: self.current.generation, offset: self.current.offset, size: bytes.len() as i32 };
        self.current.offset += bytes.len() as i64;
        self.current.num_ops += 1;
        let seq_no = op.seq_no();
        self.current.min_seq_no = if self.current.min_seq_no == translog_ops::NO_OPS_PERFORMED {
            seq_no
        } else {
            self.current.min_seq_no.min(seq_no)
        };
        self.current.max_seq_no = self.current.max_seq_no.max(seq_no);
        Ok(loc)
    }

    /// Translog.readOperation: the operation at `location`, or None once its
    /// generation is gone.
    pub fn read_operation(&self, location: Location) -> Result<Option<Operation>, BoxErr> {
        let known = location.generation == self.current.generation
            || self.readers.iter().any(|r| r.generation == location.generation);
        if location.generation < self.min_file_generation() || !known {
            return Ok(None);
        }
        let mut f = File::open(self.dir.join(translog_file_name(location.generation)))?;
        f.seek(SeekFrom::Start(location.offset as u64))?;
        let mut bytes = vec![0u8; location.size as usize];
        f.read_exact(&mut bytes)?;
        let (op, _) = translog_ops::read_operation(&bytes, 0)?;
        Ok(Some(op))
    }

    fn min_file_generation(&self) -> i64 {
        self.readers.first().map(|r| r.generation).unwrap_or(self.current.generation)
    }

    fn current_checkpoint(&self) -> Checkpoint {
        Checkpoint {
            offset: self.current.offset,
            num_ops: self.current.num_ops,
            generation: self.current.generation,
            min_seq_no: self.current.min_seq_no,
            max_seq_no: self.current.max_seq_no,
            global_checkpoint: self.global_checkpoint,
            min_translog_generation: self.min_file_generation(),
            trimmed_above_seq_no: UNASSIGNED_SEQ_NO,
        }
    }

    /// TranslogWriter.syncNeeded
    pub fn sync_needed(&self) -> bool {
        let s = &self.current.last_synced;
        s.offset != self.current.offset
            || s.global_checkpoint != self.global_checkpoint
            || s.min_translog_generation != self.min_file_generation()
    }

    /// TranslogWriter.sync: fsync the data, then persist the checkpoint.
    pub fn sync(&mut self) -> Result<(), BoxErr> {
        if !self.sync_needed() {
            return Ok(());
        }
        self.current.file.sync_data()?;
        let ckp = self.current_checkpoint();
        write_checkpoint(&self.dir.join(CHECKPOINT_FILE_NAME), &ckp)?;
        self.current.last_synced = ckp;
        Ok(())
    }

    /// Translog.rollGeneration: no-op on an empty generation with an
    /// unchanged term; otherwise close it (keeping its checkpoint as
    /// translog-<gen>.ckp) and start the next one.
    pub fn roll_generation(&mut self, primary_term: i64) -> Result<(), BoxErr> {
        self.sync()?;
        if self.current.num_ops == 0 && primary_term == self.current.primary_term {
            return Ok(());
        }
        let ckp = self.current.last_synced.clone();
        write_checkpoint(&self.dir.join(commit_checkpoint_file_name(self.current.generation)), &ckp)?;
        self.readers.push(Reader { generation: self.current.generation, checkpoint: ckp });
        let min_gen = self.min_file_generation();
        self.current = Self::create_writer(
            &self.dir,
            &self.uuid,
            self.current.generation + 1,
            primary_term,
            self.global_checkpoint,
            min_gen,
        )?;
        Ok(())
    }

    /// Translog.getMinGenerationForSeqNo
    pub fn min_generation_for_seq_no(&self, seq_no: i64) -> i64 {
        let mut min_gen = self.current.generation;
        for r in &self.readers {
            if seq_no <= r.max_effective_seq_no() {
                min_gen = min_gen.min(r.generation);
            }
        }
        min_gen
    }

    /// TranslogDeletionPolicy: called after a commit becomes the safe commit.
    pub fn set_local_checkpoint_of_safe_commit(&mut self, local_checkpoint: i64) {
        self.local_checkpoint_of_safe_commit = local_checkpoint;
    }

    /// Translog.trimUnreferencedReaders: drop generations no longer needed
    /// to recover from the safe commit. The checkpoint is synced before each
    /// file deletion so that at most one unreferenced generation survives a
    /// crash.
    pub fn trim_unreferenced_readers(&mut self) -> Result<(), BoxErr> {
        let min_referenced = self.min_generation_for_seq_no(self.local_checkpoint_of_safe_commit + 1);
        while let Some(first) = self.readers.first() {
            if first.generation >= min_referenced {
                break;
            }
            let reader = self.readers.remove(0);
            self.sync()?;
            let _ = std::fs::remove_file(self.dir.join(translog_file_name(reader.generation)));
            let _ = std::fs::remove_file(self.dir.join(commit_checkpoint_file_name(reader.generation)));
        }
        Ok(())
    }

    /// Bytes of all generations from `min_gen` on (Translog.sizeInBytesByMinGen).
    pub fn size_in_bytes_by_min_gen(&self, min_gen: i64) -> i64 {
        let mut size: i64 = self.readers.iter().filter(|r| r.generation >= min_gen).map(|r| r.checkpoint.offset).sum();
        if self.current.generation >= min_gen {
            size += self.current.offset;
        }
        size
    }

    pub fn current_size_in_bytes(&self) -> i64 {
        self.current.offset
    }

    pub fn uncommitted_size_in_bytes(&self) -> i64 {
        self.size_in_bytes_by_min_gen(self.min_generation_for_seq_no(self.local_checkpoint_of_safe_commit + 1))
    }

    pub fn total_operations(&self) -> i64 {
        self.total_operations_by_min_gen(-1)
    }

    /// Translog.totalOperationsByMinGen
    pub fn total_operations_by_min_gen(&self, min_gen: i64) -> i64 {
        let mut ops: i64 = self.readers.iter().filter(|r| r.generation >= min_gen).map(|r| r.checkpoint.num_ops as i64).sum();
        if self.current.generation >= min_gen {
            ops += self.current.num_ops as i64;
        }
        ops
    }

    /// Translog.stats: operations and bytes in all, and from the
    /// generation recovery from the safe commit needs on (uncommitted), and
    /// the age of the oldest file.
    pub fn stats(&self) -> TranslogFigures {
        let uncommitted_gen = self.min_generation_for_seq_no(self.local_checkpoint_of_safe_commit + 1);
        TranslogFigures {
            operations: self.total_operations_by_min_gen(-1),
            size_in_bytes: self.size_in_bytes_by_min_gen(-1),
            uncommitted_operations: self.total_operations_by_min_gen(uncommitted_gen),
            uncommitted_size_in_bytes: self.size_in_bytes_by_min_gen(uncommitted_gen),
            earliest_last_modified_age: self.earliest_last_modified_age(),
        }
    }

    /// Translog.findEarliestLastModifiedAge: now less the earliest
    /// modification time of the generation files, never negative.
    fn earliest_last_modified_age(&self) -> i64 {
        let now = crate::shard::now_millis();
        let modified = |generation: i64| -> i64 {
            std::fs::metadata(self.dir.join(translog_file_name(generation)))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(now, |d| d.as_millis() as i64)
        };
        let mut earliest = now;
        for r in &self.readers {
            earliest = earliest.min(modified(r.generation));
        }
        (now - earliest.min(modified(self.current.generation))).max(0)
    }

    /// Operations with seq_no in [from, to], newest generation's copy of a
    /// seq_no winning (MultiSnapshot), in seq_no order. Only the synced part
    /// of the current generation is visible, as with a reader snapshot.
    /// Translog.newSnapshot(from, to).totalOperations(): every operation
    /// of the generations that may hold one in [from, to] (a generation's
    /// checkpoint range overlaps it), those outside it and those a later
    /// generation overrides included.
    pub fn snapshot_total_operations(&mut self, from_seq_no: i64, to_seq_no: i64) -> Result<i32, BoxErr> {
        self.sync()?;
        let overlaps = |min: i64, max_effective: i64| min <= to_seq_no && from_seq_no <= max_effective;
        let mut total = 0i32;
        for r in &self.readers {
            if overlaps(r.checkpoint.min_seq_no, r.max_effective_seq_no()) {
                total += r.checkpoint.num_ops;
            }
        }
        // the writer's last synced checkpoint, never trimmed
        let current = &self.current.last_synced;
        if overlaps(current.min_seq_no, current.max_seq_no) {
            total += current.num_ops;
        }
        Ok(total)
    }

    pub fn snapshot(&mut self, from_seq_no: i64, to_seq_no: i64) -> Result<Vec<Operation>, BoxErr> {
        self.sync()?;
        let mut gens: Vec<(i64, Checkpoint)> =
            self.readers.iter().map(|r| (r.generation, r.checkpoint.clone())).collect();
        gens.push((self.current.generation, self.current.last_synced.clone()));
        let mut seen = std::collections::BTreeMap::new();
        for (generation, ckp) in gens.iter().rev() {
            let file = std::fs::read(self.dir.join(translog_file_name(*generation)))?;
            for op in translog_ops::read_operations(&file, ckp, Some(&self.uuid))? {
                let s = op.seq_no();
                if s >= from_seq_no && s <= to_seq_no {
                    seen.entry(s).or_insert(op);
                }
            }
        }
        Ok(seen.into_values().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cz-translog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    fn op(seq_no: i64) -> Operation {
        Operation::Index {
            uid: es_codec::uid::encode_id(&seq_no.to_string()),
            seq_no,
            primary_term: 1,
            version: 1,
            source: br#"{"a":1}"#.to_vec(),
            routing: None,
            auto_generated_id_timestamp: -1,
        }
    }

    #[test]
    fn lifecycle_matches_elasticsearch_layout() {
        let dir = temp_dir("life");
        let uuid = Translog::create_empty(&dir, -1, 1).unwrap();
        assert_eq!(files(&dir), ["translog-1.tlog", "translog.ckp"]);
        // engine open: generation 2 starts, generation 1 is trimmed (no ops)
        let mut t = Translog::open(&dir, &uuid, 1, -1).unwrap();
        t.trim_unreferenced_readers().unwrap();
        assert_eq!(files(&dir), ["translog-2.tlog", "translog.ckp"]);
        let c = ckp_codec::read(&std::fs::read(dir.join("translog.ckp")).unwrap()).unwrap();
        assert_eq!((c.offset, c.generation, c.min_translog_generation, c.global_checkpoint), (55, 2, 2, -1));

        for s in 0..3 {
            t.add(&op(s)).unwrap();
        }
        t.set_global_checkpoint(2);
        t.sync().unwrap();
        let c = ckp_codec::read(&std::fs::read(dir.join("translog.ckp")).unwrap()).unwrap();
        assert_eq!((c.num_ops, c.min_seq_no, c.max_seq_no, c.global_checkpoint), (3, 0, 2, 2));

        // flush: roll, commit at local checkpoint 2, trim
        t.roll_generation(1).unwrap();
        t.set_local_checkpoint_of_safe_commit(2);
        t.trim_unreferenced_readers().unwrap();
        assert_eq!(files(&dir), ["translog-3.tlog", "translog.ckp"]);

        // crash recovery: ops above the commit survive a reopen
        t.add(&op(3)).unwrap();
        t.sync().unwrap();
        drop(t);
        let mut t = Translog::open(&dir, &uuid, 1, 2).unwrap();
        let ops = t.snapshot(3, i64::MAX).unwrap();
        assert_eq!(ops, vec![op(3)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
