// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/action/shard/ShardStateAction.java (SHARD_STARTED_ACTION_NAME,
//     SHARD_FAILED_ACTION_NAME)
//   cluster/action/shard/StartedShardEntry.java, FailedShardEntry.java
//     (StreamInput constructors, writeTo)
//   index/shard/ShardLongFieldRange.java (readFrom, writeTo)
//
// What a data node tells the master about a shard copy it holds: that the
// copy started (after its recovery), or that it failed.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};

use crate::exception::ReadException;
use crate::get::ShardId;
use crate::search::{read_parent_task, write_parent_task, ParentTask, WireError};

pub const SHARD_STARTED_ACTION_NAME: &str = "internal:cluster/shard/started";
pub const SHARD_FAILED_ACTION_NAME: &str = "internal:cluster/shard/failure";

/// ShardLongFieldRange: the range of a long field over a shard's
/// documents, as far as the copy knows it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongFieldRange {
    Unknown,
    Empty,
    Of { min: i64, max: i64 },
}

impl LongFieldRange {
    pub fn read(input: &mut StreamIn<'_>) -> Result<LongFieldRange> {
        Ok(match input.read_byte()? {
            1 => LongFieldRange::Unknown,
            2 => LongFieldRange::Empty,
            0 => LongFieldRange::Of { min: input.read_zlong()?, max: input.read_zlong()? },
            t => return Err(StreamError(format!("type [{t}] not known"))),
        })
    }

    pub fn write(&self, out: &mut StreamOut) {
        match self {
            LongFieldRange::Unknown => out.write_byte(1),
            LongFieldRange::Empty => out.write_byte(2),
            LongFieldRange::Of { min, max } => {
                out.write_byte(0);
                out.write_zlong(*min);
                out.write_zlong(*max);
            }
        }
    }
}

/// StartedShardEntry
#[derive(Debug, Clone, PartialEq)]
pub struct StartedShardEntry {
    pub parent_task: ParentTask,
    pub shard_id: ShardId,
    pub allocation_id: String,
    pub primary_term: i64,
    pub message: String,
    pub timestamp_range: LongFieldRange,
    pub event_ingested_range: LongFieldRange,
}

impl StartedShardEntry {
    pub fn read(body: &[u8]) -> Result<StartedShardEntry> {
        let mut input = StreamIn::new(body);
        let entry = StartedShardEntry {
            parent_task: read_parent_task(&mut input).map_err(stream)?,
            shard_id: ShardId::read(&mut input).map_err(stream)?,
            allocation_id: input.read_string()?,
            primary_term: input.read_vlong()?,
            message: input.read_string()?,
            timestamp_range: LongFieldRange::read(&mut input)?,
            event_ingested_range: LongFieldRange::read(&mut input)?,
        };
        expect_end(&input, "shard started entry")?;
        Ok(entry)
    }

    pub fn write(&self, out: &mut StreamOut) {
        write_parent_task(&self.parent_task, out);
        self.shard_id.write(out);
        out.write_string(&self.allocation_id);
        out.write_vlong(self.primary_term);
        out.write_string(&self.message);
        self.timestamp_range.write(out);
        self.event_ingested_range.write(out);
    }
}

/// FailedShardEntry, its failure as far as its chain of classes and
/// messages
#[derive(Debug, Clone, PartialEq)]
pub struct FailedShardEntry {
    pub parent_task: ParentTask,
    pub shard_id: ShardId,
    pub allocation_id: String,
    pub primary_term: i64,
    pub message: String,
    pub failure: Option<ReadException>,
    pub mark_as_stale: bool,
}

impl FailedShardEntry {
    /// The entry; its last field follows the failure, which is read in
    /// full (a failure with a class whose fields this node cannot read is
    /// an error)
    pub fn read(body: &[u8]) -> Result<FailedShardEntry> {
        let mut input = StreamIn::new(body);
        let parent_task = read_parent_task(&mut input).map_err(stream)?;
        let shard_id = ShardId::read(&mut input).map_err(stream)?;
        let allocation_id = input.read_string()?;
        let primary_term = input.read_vlong()?;
        let message = input.read_string()?;
        let failure = crate::exception::read_full_exception(&mut input)
            .map_err(|e| {
                StreamError(format!("the failure of the shard failed entry of [{}][{}] could not be read: {}", shard_id.index, shard_id.shard, e.0))
            })?
            .map(ReadException::of_full);
        let mark_as_stale = input.read_bool()?;
        expect_end(&input, "shard failed entry")?;
        Ok(FailedShardEntry { parent_task, shard_id, allocation_id, primary_term, message, failure, mark_as_stale })
    }
}

fn stream(e: WireError) -> StreamError {
    match e {
        WireError::Stream(e) => e,
        WireError::NotSupported(m) => StreamError(m),
    }
}

fn expect_end(input: &StreamIn<'_>, what: &str) -> Result<()> {
    if input.remaining() > 0 {
        return Err(StreamError(format!("the {what} has {} bytes left after its end", input.remaining())));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_shard_started_entry_reads_and_writes_back() {
        // captured from an Elasticsearch 9.6.0 data node to its master
        // after a peer recovery
        let body = include_bytes!("../testdata/shard_started_entry.bin");
        let entry = StartedShardEntry::read(body).unwrap();
        assert_eq!((entry.shard_id.index.as_str(), entry.shard_id.shard), ("zz-rc", 0));
        assert_eq!((entry.allocation_id.as_str(), entry.primary_term), ("ErSJPhbMRradq8GknO8OkQ", 1));
        assert_eq!(entry.message, "after peer recovery");
        assert_eq!((entry.timestamp_range, entry.event_ingested_range), (LongFieldRange::Unknown, LongFieldRange::Unknown));
        let mut out = StreamOut::new();
        entry.write(&mut out);
        assert_eq!(out.into_bytes(), body);
    }

    #[test]
    fn a_shard_failed_entry_reads_its_failure_in_full_and_what_follows() {
        // a recovery's failure from a remote node: RemoteTransportException
        // (103) caused by RecoveryFailedException (44), each with its
        // message, no stack frames, headers or metadata
        let es = |out: &mut StreamOut, id: i32, message: &str, cause: &dyn Fn(&mut StreamOut)| {
            out.write_bool(true);
            out.write_vint(0);
            out.write_vint(id);
            out.write_optional_string(Some(message));
            cause(out);
            for _ in 0..4 {
                out.write_vint(0);
            }
        };
        let mut out = StreamOut::new();
        write_parent_task(&None, &mut out);
        ShardId { index: "zz-cq5".into(), index_uuid: "u".into(), shard: 1 }.write(&mut out);
        out.write_string("alloc");
        out.write_vlong(0);
        out.write_string("failed recovery");
        es(&mut out, 103, "[n][a][internal:index/shard/recovery/start_recovery]", &|out: &mut StreamOut| {
            es(out, 44, "recovery failed", &|out: &mut StreamOut| out.write_bool(false))
        });
        out.write_bool(true);
        let entry = FailedShardEntry::read(&out.into_bytes()).unwrap();
        assert!(entry.mark_as_stale);
        let failure = entry.failure.unwrap();
        assert_eq!(
            failure.describe(),
            "RemoteTransportException: [n][a][internal:index/shard/recovery/start_recovery]; nested: RecoveryFailedException: recovery failed"
        );
        assert!(failure.full.is_some());
    }

    #[test]
    fn a_range_round_trips() {
        for r in [LongFieldRange::Empty, LongFieldRange::Of { min: -5, max: 1_700_000_000_000 }] {
            let mut out = StreamOut::new();
            r.write(&mut out);
            let bytes = out.into_bytes();
            assert_eq!(LongFieldRange::read(&mut StreamIn::new(&bytes)).unwrap(), r);
        }
    }
}
