// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/IndexingPressure.java (the settings, the coordinating, primary and
//     replica accounting, the rejections, stats)
//   index/stats/IndexingPressureStats.java (toXContent)
//
// The memory a node's in-flight writes hold: their bytes as the requests
// estimate them, at the coordinating stage (the whole request), the
// primary stage (each shard request, and the memory its operations may
// expand to) and the replica stage. A write that would take the bytes past
// a limit is rejected (es_rejected_execution_exception, 429), unless it is
// forced (writes to system indices).
//
// JVM artifact: the Releasables, wrapped so a second close is logged, are
// guards here; a guard releases once, when dropped.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;

use crate::breaker::parse_memory_size;
use crate::errors::EsException;
use crate::stats::XContentBuilder;

/// IndexingPressure.MAX_INDEXING_BYTES
pub const MAX_INDEXING_BYTES: &str = "indexing_pressure.memory.limit";
/// SPLIT_BULK_THRESHOLD
pub const SPLIT_BULK_THRESHOLD: &str = "indexing_pressure.memory.split_bulk_threshold";
/// MAX_COORDINATING_BYTES
pub const MAX_COORDINATING_BYTES: &str = "indexing_pressure.memory.coordinating.limit";
/// MAX_PRIMARY_BYTES
pub const MAX_PRIMARY_BYTES: &str = "indexing_pressure.memory.primary.limit";
/// MAX_REPLICA_BYTES
pub const MAX_REPLICA_BYTES: &str = "indexing_pressure.memory.replica.limit";
/// SPLIT_BULK_HIGH_WATERMARK
pub const SPLIT_BULK_HIGH_WATERMARK: &str = "indexing_pressure.memory.split_bulk.watermark.high";
/// SPLIT_BULK_HIGH_WATERMARK_SIZE
pub const SPLIT_BULK_HIGH_WATERMARK_SIZE: &str = "indexing_pressure.memory.split_bulk.watermark.high.bulk_size";
/// SPLIT_BULK_LOW_WATERMARK
pub const SPLIT_BULK_LOW_WATERMARK: &str = "indexing_pressure.memory.split_bulk.watermark.low";
/// SPLIT_BULK_LOW_WATERMARK_SIZE
pub const SPLIT_BULK_LOW_WATERMARK_SIZE: &str = "indexing_pressure.memory.split_bulk.watermark.low.bulk_size";
/// MAX_OPERATION_SIZE
pub const MAX_OPERATION_SIZE: &str = "indexing_pressure.memory.max_operation_size";

/// The node settings IndexingPressure reads.
pub const SETTINGS: [&str; 10] = [
    MAX_INDEXING_BYTES,
    SPLIT_BULK_THRESHOLD,
    MAX_COORDINATING_BYTES,
    MAX_PRIMARY_BYTES,
    MAX_REPLICA_BYTES,
    SPLIT_BULK_HIGH_WATERMARK,
    SPLIT_BULK_HIGH_WATERMARK_SIZE,
    SPLIT_BULK_LOW_WATERMARK,
    SPLIT_BULK_LOW_WATERMARK_SIZE,
    MAX_OPERATION_SIZE,
];

/// The limits the settings give, against a heap of `memory` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub coordinating: i64,
    pub primary: i64,
    pub replica: i64,
    pub operation: i64,
    /// the split watermarks of a streamed bulk: (bytes in use, bulk size)
    pub low_watermark: (i64, i64),
    pub high_watermark: (i64, i64),
}

impl Limits {
    /// Setting.get of each setting over the node settings `get` gives.
    pub fn parse(get: &dyn Fn(&str) -> Option<String>, memory: i64) -> Result<Limits, EsException> {
        let memory_size = |key: &str, default: &str| parse_memory_size(&get(key).unwrap_or_else(|| default.into()), key, memory);
        let byte_size = |key: &str, default: &str| -> Result<i64, EsException> {
            let text = get(key).unwrap_or_else(|| default.into());
            crate::byte_size::parse_bytes_size_value(&text, key).map(|v| v.bytes).map_err(|e| {
                if e.error_type == "parse_exception" {
                    EsException::illegal_argument(e.reason.clone()).with_cause(e)
                } else {
                    e
                }
            })
        };
        let indexing = memory_size(MAX_INDEXING_BYTES, "10%")?;
        // the coordinating and primary limits default to the indexing limit
        let fallback = |key: &str| -> Result<i64, EsException> {
            match get(key) {
                Some(text) => parse_memory_size(&text, key, memory),
                None => Ok(indexing),
            }
        };
        let coordinating = fallback(MAX_COORDINATING_BYTES)?;
        let primary = fallback(MAX_PRIMARY_BYTES)?;
        // one and a half times the primary limit
        let replica = match get(MAX_REPLICA_BYTES) {
            Some(text) => parse_memory_size(&text, MAX_REPLICA_BYTES, memory)?,
            None => (primary as f64 * 1.5) as i64,
        };
        memory_size(SPLIT_BULK_THRESHOLD, "8.5%")?;
        Ok(Limits {
            coordinating,
            primary,
            replica,
            operation: memory_size(MAX_OPERATION_SIZE, "10%")?,
            low_watermark: (memory_size(SPLIT_BULK_LOW_WATERMARK, "5.0%")?, byte_size(SPLIT_BULK_LOW_WATERMARK_SIZE, "4mb")?),
            high_watermark: (memory_size(SPLIT_BULK_HIGH_WATERMARK, "7.5%")?, byte_size(SPLIT_BULK_HIGH_WATERMARK_SIZE, "1mb")?),
        })
    }
}

fn rejected(message: String) -> EsException {
    EsException::new("es_rejected_execution_exception", message, 429)
}

/// The node's indexing pressure.
#[derive(Debug)]
pub struct IndexingPressure {
    limits: Limits,
    current_combined_coordinating_and_primary_bytes: AtomicI64,
    current_coordinating_bytes: AtomicI64,
    current_primary_bytes: AtomicI64,
    current_replica_bytes: AtomicI64,
    current_coordinating_ops: AtomicI64,
    current_primary_ops: AtomicI64,
    current_replica_ops: AtomicI64,
    total_combined_coordinating_and_primary_bytes: AtomicI64,
    total_coordinating_bytes: AtomicI64,
    total_primary_bytes: AtomicI64,
    total_replica_bytes: AtomicI64,
    total_coordinating_ops: AtomicI64,
    total_coordinating_requests: AtomicI64,
    total_primary_ops: AtomicI64,
    total_replica_ops: AtomicI64,
    coordinating_rejections: AtomicI64,
    primary_rejections: AtomicI64,
    replica_rejections: AtomicI64,
    primary_document_rejections: AtomicI64,
    large_ops_rejections: AtomicI64,
    total_rejected_large_ops_bytes: AtomicI64,
}

static SERVICE: OnceLock<IndexingPressure> = OnceLock::new();

/// Make the node's indexing pressure with these limits (once, at start).
pub fn install(limits: Limits) -> &'static IndexingPressure {
    SERVICE.get_or_init(|| IndexingPressure::new(limits))
}

/// The node's indexing pressure. A process that installed none (a unit
/// test) gets the default limits of a 1 TiB heap, which no test reaches.
pub fn service() -> &'static IndexingPressure {
    SERVICE.get_or_init(|| IndexingPressure::new(Limits::parse(&|_| None, 1 << 40).expect("the defaults parse")))
}

fn add(a: &AtomicI64, v: i64) -> i64 {
    a.fetch_add(v, Ordering::SeqCst) + v
}

fn get(a: &AtomicI64) -> i64 {
    a.load(Ordering::SeqCst)
}

impl IndexingPressure {
    pub fn new(limits: Limits) -> IndexingPressure {
        let zero = || AtomicI64::new(0);
        IndexingPressure {
            limits,
            current_combined_coordinating_and_primary_bytes: zero(),
            current_coordinating_bytes: zero(),
            current_primary_bytes: zero(),
            current_replica_bytes: zero(),
            current_coordinating_ops: zero(),
            current_primary_ops: zero(),
            current_replica_ops: zero(),
            total_combined_coordinating_and_primary_bytes: zero(),
            total_coordinating_bytes: zero(),
            total_primary_bytes: zero(),
            total_replica_bytes: zero(),
            total_coordinating_ops: zero(),
            total_coordinating_requests: zero(),
            total_primary_ops: zero(),
            total_replica_ops: zero(),
            coordinating_rejections: zero(),
            primary_rejections: zero(),
            replica_rejections: zero(),
            primary_document_rejections: zero(),
            large_ops_rejections: zero(),
            total_rejected_large_ops_bytes: zero(),
        }
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// markCoordinatingOperationStarted: the coordinating stage of a write
    /// request of `operations` operations and `bytes` bytes.
    pub fn mark_coordinating_operation_started(
        &self,
        operations: i64,
        bytes: i64,
        force_execution: bool,
    ) -> Result<Coordinating<'_>, EsException> {
        // Coordinating.increment
        let combined = add(&self.current_combined_coordinating_and_primary_bytes, bytes);
        let replica = get(&self.current_replica_bytes);
        let total = combined + replica;
        if !force_execution && total > self.limits.coordinating {
            add(&self.current_combined_coordinating_and_primary_bytes, -bytes);
            add(&self.coordinating_rejections, 1);
            return Err(rejected(format!(
                "rejected execution of coordinating operation [coordinating_and_primary_bytes={}, replica_bytes={replica}, all_bytes={}, coordinating_operation_bytes={bytes}, max_coordinating_bytes={}]",
                combined - bytes,
                total - bytes,
                self.limits.coordinating
            )));
        }
        add(&self.current_coordinating_bytes, bytes);
        add(&self.current_coordinating_ops, operations);
        add(&self.total_combined_coordinating_and_primary_bytes, bytes);
        add(&self.total_coordinating_bytes, bytes);
        add(&self.total_coordinating_ops, operations);
        add(&self.total_coordinating_requests, 1);
        Ok(Coordinating { pressure: self, operations, bytes })
    }

    /// checkLargestPrimaryOperationIsWithinLimits
    fn check_largest_primary_operation(
        &self,
        operations: i64,
        largest_operation_bytes: i64,
        allows_operations_beyond_size_limit: bool,
    ) -> Result<(), EsException> {
        if largest_operation_bytes > self.limits.operation {
            add(&self.large_ops_rejections, 1);
            add(&self.total_rejected_large_ops_bytes, largest_operation_bytes);
            if !allows_operations_beyond_size_limit {
                add(&self.primary_rejections, 1);
                add(&self.primary_document_rejections, operations);
                // EsRejectedExecutionException(message): not an executor
                // shutdown
                return Err(rejected(format!(
                    "Request contains an operation of size [{largest_operation_bytes}] bytes, which exceeds the maximum allowed limit of [{}] bytes",
                    self.limits.operation
                )));
            }
        }
        Ok(())
    }

    /// validateAndMarkPrimaryOperationLocalToCoordinatingNodeStarted: a
    /// shard request whose bytes the coordinating stage of this node
    /// already holds: counted as primary bytes, against no limit but the
    /// operation size.
    pub fn mark_primary_operation_local_to_coordinating_node_started(
        &self,
        operations: i64,
        bytes: i64,
        largest_operation_bytes: i64,
        allows_operations_beyond_size_limit: bool,
    ) -> Result<PrimaryLocal<'_>, EsException> {
        self.check_largest_primary_operation(operations, largest_operation_bytes, allows_operations_beyond_size_limit)?;
        add(&self.current_primary_bytes, bytes);
        add(&self.current_primary_ops, operations);
        add(&self.total_primary_bytes, bytes);
        add(&self.total_primary_ops, operations);
        Ok(PrimaryLocal { pressure: self, operations, bytes })
    }

    /// updatePrimaryOperationsAndBytes
    fn update_primary_operations_and_bytes(
        &self,
        operations: i64,
        bytes: i64,
        force_execution: bool,
        expansion_tracking: bool,
    ) -> Result<(), EsException> {
        let combined = add(&self.current_combined_coordinating_and_primary_bytes, bytes);
        let replica = get(&self.current_replica_bytes);
        let total = combined + replica;
        if !force_execution && total > self.limits.primary {
            add(&self.current_combined_coordinating_and_primary_bytes, -bytes);
            add(&self.primary_rejections, 1);
            add(&self.primary_document_rejections, operations);
            return Err(rejected(format!(
                "rejected execution of primary operation [coordinating_and_primary_bytes={}, replica_bytes={replica}, all_bytes={}, primary_operation_bytes={bytes}, max_primary_bytes={}]",
                combined - bytes,
                total - bytes,
                self.limits.primary
            )));
        }
        add(&self.current_primary_bytes, bytes);
        add(&self.total_combined_coordinating_and_primary_bytes, bytes);
        add(&self.total_primary_bytes, bytes);
        // an expansion counts no operations: the request's were counted
        if !expansion_tracking {
            add(&self.current_primary_ops, operations);
            add(&self.total_primary_ops, operations);
        }
        Ok(())
    }

    /// trackPrimaryOperationExpansion: the memory a shard request's
    /// operations may expand to while they run on the primary.
    pub fn track_primary_operation_expansion(
        &self,
        operations: i64,
        expanded_bytes: i64,
        force_execution: bool,
    ) -> Result<PrimaryExpansion<'_>, EsException> {
        self.update_primary_operations_and_bytes(operations, expanded_bytes, force_execution, true)?;
        Ok(PrimaryExpansion { pressure: self, bytes: expanded_bytes })
    }

    /// markReplicaOperationStarted
    pub fn mark_replica_operation_started(
        &self,
        operations: i64,
        bytes: i64,
        force_execution: bool,
    ) -> Result<Replica<'_>, EsException> {
        let replica = add(&self.current_replica_bytes, bytes);
        if !force_execution && replica > self.limits.replica {
            add(&self.current_replica_bytes, -bytes);
            add(&self.replica_rejections, 1);
            return Err(rejected(format!(
                "rejected execution of replica operation [replica_bytes={}, replica_operation_bytes={bytes}, max_replica_bytes={}]",
                replica - bytes,
                self.limits.replica
            )));
        }
        add(&self.current_replica_ops, operations);
        add(&self.total_replica_bytes, bytes);
        add(&self.total_replica_ops, operations);
        Ok(Replica { pressure: self, operations, bytes })
    }

    pub fn stats(&self) -> IndexingPressureStats {
        IndexingPressureStats {
            total_combined_coordinating_and_primary_bytes: get(&self.total_combined_coordinating_and_primary_bytes),
            total_coordinating_bytes: get(&self.total_coordinating_bytes),
            total_primary_bytes: get(&self.total_primary_bytes),
            total_replica_bytes: get(&self.total_replica_bytes),
            current_combined_coordinating_and_primary_bytes: get(&self.current_combined_coordinating_and_primary_bytes),
            current_coordinating_bytes: get(&self.current_coordinating_bytes),
            current_primary_bytes: get(&self.current_primary_bytes),
            current_replica_bytes: get(&self.current_replica_bytes),
            coordinating_rejections: get(&self.coordinating_rejections),
            primary_rejections: get(&self.primary_rejections),
            replica_rejections: get(&self.replica_rejections),
            memory_limit: self.limits.coordinating,
            total_coordinating_ops: get(&self.total_coordinating_ops),
            total_primary_ops: get(&self.total_primary_ops),
            total_replica_ops: get(&self.total_replica_ops),
            current_coordinating_ops: get(&self.current_coordinating_ops),
            current_primary_ops: get(&self.current_primary_ops),
            current_replica_ops: get(&self.current_replica_ops),
            primary_document_rejections: get(&self.primary_document_rejections),
            total_coordinating_requests: get(&self.total_coordinating_requests),
            large_operation_rejections: get(&self.large_ops_rejections),
            total_rejected_large_operation_bytes: get(&self.total_rejected_large_ops_bytes),
        }
    }
}

/// IndexingPressure.Coordinating: released when dropped.
#[derive(Debug)]
pub struct Coordinating<'a> {
    pressure: &'a IndexingPressure,
    operations: i64,
    bytes: i64,
}

impl Drop for Coordinating<'_> {
    fn drop(&mut self) {
        let p = self.pressure;
        add(&p.current_combined_coordinating_and_primary_bytes, -self.bytes);
        add(&p.current_coordinating_bytes, -self.bytes);
        add(&p.current_coordinating_ops, -self.operations);
    }
}

/// The primary bytes of a shard request local to its coordinating node.
#[derive(Debug)]
pub struct PrimaryLocal<'a> {
    pressure: &'a IndexingPressure,
    operations: i64,
    bytes: i64,
}

impl Drop for PrimaryLocal<'_> {
    fn drop(&mut self) {
        add(&self.pressure.current_primary_bytes, -self.bytes);
        add(&self.pressure.current_primary_ops, -self.operations);
    }
}

/// PrimaryExpansionTracker (the operations it was opened for are not
/// counted again, nor released)
#[derive(Debug)]
pub struct PrimaryExpansion<'a> {
    pressure: &'a IndexingPressure,
    bytes: i64,
}

impl Drop for PrimaryExpansion<'_> {
    fn drop(&mut self) {
        // releasePrimaryOperationsAndBytes(operations, bytes, true)
        add(&self.pressure.current_combined_coordinating_and_primary_bytes, -self.bytes);
        add(&self.pressure.current_primary_bytes, -self.bytes);
    }
}

/// The bytes of a replica operation.
#[derive(Debug)]
pub struct Replica<'a> {
    pressure: &'a IndexingPressure,
    operations: i64,
    bytes: i64,
}

impl Drop for Replica<'_> {
    fn drop(&mut self) {
        add(&self.pressure.current_replica_bytes, -self.bytes);
        add(&self.pressure.current_replica_ops, -self.operations);
    }
}

/// IndexingPressureStats
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexingPressureStats {
    pub total_combined_coordinating_and_primary_bytes: i64,
    pub total_coordinating_bytes: i64,
    pub total_primary_bytes: i64,
    pub total_replica_bytes: i64,
    pub current_combined_coordinating_and_primary_bytes: i64,
    pub current_coordinating_bytes: i64,
    pub current_primary_bytes: i64,
    pub current_replica_bytes: i64,
    pub coordinating_rejections: i64,
    pub primary_rejections: i64,
    pub replica_rejections: i64,
    pub memory_limit: i64,
    pub total_coordinating_ops: i64,
    pub total_primary_ops: i64,
    pub total_replica_ops: i64,
    pub current_coordinating_ops: i64,
    pub current_primary_ops: i64,
    pub current_replica_ops: i64,
    pub primary_document_rejections: i64,
    pub total_coordinating_requests: i64,
    pub large_operation_rejections: i64,
    pub total_rejected_large_operation_bytes: i64,
}

impl IndexingPressureStats {
    /// IndexingPressureStats.toXContent
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        let bytes = |b: &mut XContentBuilder, combined: i64, coordinating: i64, primary: i64, replica: i64| {
            b.human_readable_bytes("combined_coordinating_and_primary_in_bytes", "combined_coordinating_and_primary", combined);
            b.human_readable_bytes("coordinating_in_bytes", "coordinating", coordinating);
            b.human_readable_bytes("primary_in_bytes", "primary", primary);
            b.human_readable_bytes("replica_in_bytes", "replica", replica);
            b.human_readable_bytes("all_in_bytes", "all", replica + combined);
        };
        b.start_object(Some("indexing_pressure"));
        b.start_object(Some("memory"));
        b.start_object(Some("current"));
        bytes(
            b,
            self.current_combined_coordinating_and_primary_bytes,
            self.current_coordinating_bytes,
            self.current_primary_bytes,
            self.current_replica_bytes,
        );
        b.end_object();
        b.start_object(Some("total"));
        bytes(
            b,
            self.total_combined_coordinating_and_primary_bytes,
            self.total_coordinating_bytes,
            self.total_primary_bytes,
            self.total_replica_bytes,
        );
        b.field_i64("coordinating_rejections", self.coordinating_rejections);
        b.field_i64("primary_rejections", self.primary_rejections);
        b.field_i64("replica_rejections", self.replica_rejections);
        b.field_i64("primary_document_rejections", self.primary_document_rejections);
        b.field_i64("large_operation_rejections", self.large_operation_rejections);
        b.end_object();
        b.human_readable_bytes("limit_in_bytes", "limit", self.memory_limit);
        b.end_object();
        b.end_object();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressure(settings: &[(&str, &str)]) -> IndexingPressure {
        let get = |k: &str| settings.iter().find(|(key, _)| *key == k).map(|(_, v)| v.to_string());
        IndexingPressure::new(Limits::parse(&get, 1000).unwrap())
    }

    #[test]
    fn limits_default_to_shares_of_the_heap() {
        let l = Limits::parse(&|_| None, 1000).unwrap();
        assert_eq!((l.coordinating, l.primary, l.replica, l.operation), (100, 100, 150, 100));
        let get = |k: &str| (k == MAX_INDEXING_BYTES).then(|| "200b".to_string());
        let l = Limits::parse(&get, 1000).unwrap();
        assert_eq!((l.coordinating, l.primary, l.replica), (200, 200, 300));
        let get = |k: &str| (k == MAX_INDEXING_BYTES).then(|| "abc".to_string());
        assert_eq!(Limits::parse(&get, 1000).unwrap_err().error_type, "illegal_argument_exception");
    }

    #[test]
    fn coordinating_and_primary_bytes() {
        let p = pressure(&[]);
        {
            let _c = p.mark_coordinating_operation_started(1, 60, false).unwrap();
            let _l = p.mark_primary_operation_local_to_coordinating_node_started(1, 68, 30, false).unwrap();
            let _e = p.track_primary_operation_expansion(1, 28, false).unwrap();
            let s = p.stats();
            assert_eq!((s.current_combined_coordinating_and_primary_bytes, s.current_coordinating_bytes, s.current_primary_bytes), (88, 60, 96));
            let e = p.mark_coordinating_operation_started(1, 20, false).unwrap_err();
            assert_eq!(e.status, 429);
            assert_eq!(
                e.reason,
                "rejected execution of coordinating operation [coordinating_and_primary_bytes=88, replica_bytes=0, all_bytes=88, coordinating_operation_bytes=20, max_coordinating_bytes=100]"
            );
            // a forced write is never rejected
            drop(p.mark_coordinating_operation_started(1, 20, true).unwrap());
        }
        let s = p.stats();
        assert_eq!((s.current_combined_coordinating_and_primary_bytes, s.current_coordinating_bytes, s.current_primary_bytes), (0, 0, 0));
        assert_eq!((s.total_combined_coordinating_and_primary_bytes, s.total_coordinating_bytes, s.total_primary_bytes), (108, 80, 96));
        assert_eq!(s.coordinating_rejections, 1);
        let e = p.mark_primary_operation_local_to_coordinating_node_started(2, 300, 101, false).unwrap_err();
        assert_eq!(e.reason, "Request contains an operation of size [101] bytes, which exceeds the maximum allowed limit of [100] bytes");
        let s = p.stats();
        assert_eq!((s.primary_rejections, s.primary_document_rejections, s.large_operation_rejections), (1, 2, 1));
    }
}
