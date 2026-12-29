// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   indices/recovery/PeerRecoverySourceService.java (Actions)
//   indices/recovery/PeerRecoveryTargetService.java (Actions)
//   indices/recovery/StartRecoveryRequest.java, RecoveryTransportRequest.java,
//     RecoveryFilesInfoRequest.java, RecoveryFileChunkRequest.java,
//     RecoveryCleanFilesRequest.java,
//     RecoveryPrepareForTranslogOperationsRequest.java,
//     RecoveryTranslogOperationsRequest.java,
//     RecoveryTranslogOperationsResponse.java,
//     RecoveryFinalizeRecoveryRequest.java, RecoveryResponse.java
//     (StreamInput constructors, writeTo)
//   index/store/Store.java (MetadataSnapshot.readFrom, writeTo)
//   index/store/StoreFileMetadata.java (StreamInput constructor, writeTo)
//   index/translog/Translog.java (readOperations, writeOperations,
//     writeOperationNoSize)
//   index/seqno/RetentionLeases.java, RetentionLease.java (writeTo)
//
// The wire forms of a peer recovery: the target's request to the primary
// to recover a shard copy (start_recovery), and what the primary then
// sends the target (the files it will send, their chunks, the commit to
// clean up to, the translog preparation, the history operations and the
// finalization), with the answers each gets.
//
// A recovery's history operations travel as their translog bodies, each
// followed by the CRC32 of its bytes and no size (writeOperationNoSize):
// the translog record without its length prefix (es-codec translog_ops).

use es_codec::state_format::{RetentionLease, RetentionLeases};
use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_codec::translog_ops::{read_operation_without_size, serialize_without_size, Operation};
use es_index::store_metadata::StoreFileMetadata;

use crate::discovery::DiscoveryNode;
use crate::get::ShardId;
use crate::search::ParentTask;

pub const START_RECOVERY: &str = "internal:index/shard/recovery/start_recovery";
pub const REESTABLISH_RECOVERY: &str = "internal:index/shard/recovery/reestablish_recovery";
pub const FILES_INFO: &str = "internal:index/shard/recovery/filesInfo";
pub const FILE_CHUNK: &str = "internal:index/shard/recovery/file_chunk";
pub const CLEAN_FILES: &str = "internal:index/shard/recovery/clean_files";
pub const TRANSLOG_OPS: &str = "internal:index/shard/recovery/translog_ops";
pub const PREPARE_TRANSLOG: &str = "internal:index/shard/recovery/prepare_translog";
pub const FINALIZE: &str = "internal:index/shard/recovery/finalize";
pub const HANDOFF_PRIMARY_CONTEXT: &str = "internal:index/shard/recovery/handoff_primary_context";

/// TaskId(StreamInput): the node id, then the id unless the node id is
/// empty (no parent task)
fn read_parent_task(input: &mut StreamIn<'_>) -> Result<ParentTask> {
    let node = input.read_string()?;
    if node.is_empty() {
        return Ok(None);
    }
    Ok(Some((node, input.read_long()?)))
}

fn write_parent_task(parent: &ParentTask, out: &mut StreamOut) {
    match parent {
        Some((node, id)) => {
            out.write_string(node);
            out.write_long(*id);
        }
        None => out.write_string(""),
    }
}

/// ShardId(StreamInput)
fn read_shard_id(input: &mut StreamIn<'_>) -> Result<ShardId> {
    Ok(ShardId { index: input.read_string()?, index_uuid: input.read_string()?, shard: input.read_vint()? })
}

fn expect_end(input: &StreamIn<'_>, what: &str) -> Result<()> {
    if input.remaining() > 0 {
        return Err(StreamError(format!("the {what} has {} bytes left after its end", input.remaining())));
    }
    Ok(())
}

/// StoreFileMetadata(StreamInput)
pub fn read_file_metadata(input: &mut StreamIn<'_>) -> Result<StoreFileMetadata> {
    Ok(StoreFileMetadata {
        name: input.read_string()?,
        length: input.read_vlong()?,
        checksum: input.read_string()?,
        written_by: input.read_string()?,
        hash: input.read_byte_array()?,
        writer_uuid: input.read_byte_array()?,
    })
}

/// StoreFileMetadata.writeTo
pub fn write_file_metadata(f: &StoreFileMetadata, out: &mut StreamOut) {
    out.write_string(&f.name);
    out.write_vlong(f.length);
    out.write_string(&f.checksum);
    out.write_string(&f.written_by);
    out.write_byte_array(&f.hash);
    out.write_byte_array(&f.writer_uuid);
}

/// Store.MetadataSnapshot: a commit's files, its user data and its
/// document count (EMPTY: none of the three)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MetadataSnapshot {
    pub files: Vec<StoreFileMetadata>,
    pub commit_user_data: Vec<(String, String)>,
    pub num_docs: i64,
}

impl MetadataSnapshot {
    pub fn read(input: &mut StreamIn<'_>) -> Result<MetadataSnapshot> {
        let n = input.read_count()?;
        let files = (0..n).map(|_| read_file_metadata(input)).collect::<Result<Vec<_>>>()?;
        let n = input.read_count()?;
        let commit_user_data = (0..n).map(|_| Ok((input.read_string()?, input.read_string()?))).collect::<Result<Vec<_>>>()?;
        Ok(MetadataSnapshot { files, commit_user_data, num_docs: input.read_long()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.files.len() as i32);
        for f in &self.files {
            write_file_metadata(f, out);
        }
        out.write_vint(self.commit_user_data.len() as i32);
        for (k, v) in &self.commit_user_data {
            out.write_string(k);
            out.write_string(v);
        }
        out.write_long(self.num_docs);
    }

    /// A user data entry of the commit
    pub fn user_data(&self, key: &str) -> Option<&str> {
        self.commit_user_data.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// StartRecoveryRequest: what the target sends the primary
#[derive(Debug, Clone, PartialEq)]
pub struct StartRecoveryRequest {
    pub parent_task: ParentTask,
    pub recovery_id: i64,
    pub shard_id: ShardId,
    pub target_allocation_id: String,
    pub source_node: DiscoveryNode,
    pub target_node: DiscoveryNode,
    pub cluster_state_version: i64,
    pub metadata_snapshot: MetadataSnapshot,
    pub primary_relocation: bool,
    pub starting_seq_no: i64,
    pub can_download_snapshot_files: bool,
}

impl StartRecoveryRequest {
    pub fn read(body: &[u8]) -> Result<StartRecoveryRequest> {
        let mut input = StreamIn::new(body);
        let r = StartRecoveryRequest {
            parent_task: read_parent_task(&mut input)?,
            recovery_id: input.read_long()?,
            shard_id: read_shard_id(&mut input)?,
            target_allocation_id: input.read_string()?,
            source_node: DiscoveryNode::read(&mut input)?,
            target_node: DiscoveryNode::read(&mut input)?,
            cluster_state_version: input.read_vlong()?,
            metadata_snapshot: MetadataSnapshot::read(&mut input)?,
            primary_relocation: input.read_bool()?,
            starting_seq_no: input.read_long()?,
            can_download_snapshot_files: input.read_bool()?,
        };
        expect_end(&input, "start recovery request")?;
        Ok(r)
    }

    pub fn write(&self, out: &mut StreamOut) {
        write_parent_task(&self.parent_task, out);
        out.write_long(self.recovery_id);
        self.shard_id.write(out);
        out.write_string(&self.target_allocation_id);
        self.source_node.write_to(out);
        self.target_node.write_to(out);
        out.write_vlong(self.cluster_state_version);
        self.metadata_snapshot.write(out);
        out.write_bool(self.primary_relocation);
        out.write_long(self.starting_seq_no);
        out.write_bool(self.can_download_snapshot_files);
    }
}

/// RecoveryTransportRequest: what each request the primary sends the
/// target starts with (the request's sequence number in the recovery,
/// for retries)
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryHeader {
    pub parent_task: ParentTask,
    pub request_seq_no: i64,
    pub recovery_id: i64,
    pub shard_id: ShardId,
}

impl RecoveryHeader {
    pub fn read(input: &mut StreamIn<'_>) -> Result<RecoveryHeader> {
        Ok(RecoveryHeader {
            parent_task: read_parent_task(input)?,
            request_seq_no: input.read_long()?,
            recovery_id: input.read_long()?,
            shard_id: read_shard_id(input)?,
        })
    }

    pub fn write(&self, out: &mut StreamOut) {
        write_parent_task(&self.parent_task, out);
        out.write_long(self.request_seq_no);
        out.write_long(self.recovery_id);
        self.shard_id.write(out);
    }
}

/// The requests the primary sends the target during a recovery
#[derive(Debug, Clone, PartialEq)]
pub enum RecoveryRequest {
    /// RecoveryFilesInfoRequest: the files to recover and those the target
    /// keeps, with their sizes, and the operations the translog phase will
    /// replay
    FilesInfo {
        file_names: Vec<String>,
        file_sizes: Vec<i64>,
        existing_file_names: Vec<String>,
        existing_file_sizes: Vec<i64>,
        total_translog_ops: i32,
    },
    /// RecoveryFileChunkRequest: a chunk of a file at its position
    FileChunk {
        metadata: StoreFileMetadata,
        position: i64,
        content: Vec<u8>,
        last_chunk: bool,
        total_translog_ops: i32,
        source_throttle_time_nanos: i64,
    },
    /// RecoveryCleanFilesRequest: the commit the target keeps, every other
    /// file removed
    CleanFiles { snapshot: MetadataSnapshot, total_translog_ops: i32, global_checkpoint: i64 },
    /// RecoveryPrepareForTranslogOperationsRequest
    PrepareTranslog { total_translog_ops: i32 },
    /// RecoveryTranslogOperationsRequest: history operations and the
    /// primary's figures
    TranslogOps {
        operations: Vec<Operation>,
        total_translog_ops: i32,
        max_seen_auto_id_timestamp: i64,
        max_seq_no_of_updates_or_deletes: i64,
        retention_leases: RetentionLeases,
        mapping_version: i64,
    },
    /// RecoveryFinalizeRecoveryRequest
    Finalize { global_checkpoint: i64, trim_above_seq_no: i64 },
}

/// RetentionLeases.writeTo
pub fn write_retention_leases(leases: &RetentionLeases, out: &mut StreamOut) {
    out.write_vlong(leases.primary_term);
    out.write_vlong(leases.version);
    out.write_vint(leases.leases.len() as i32);
    for l in &leases.leases {
        out.write_string(&l.id);
        out.write_zlong(l.retaining_sequence_number);
        out.write_vlong(l.timestamp);
        out.write_string(&l.source);
    }
}

/// RetentionLeases(StreamInput)
pub fn read_retention_leases(input: &mut StreamIn<'_>) -> Result<RetentionLeases> {
    let primary_term = input.read_vlong()?;
    let version = input.read_vlong()?;
    let n = input.read_count()?;
    let leases = (0..n)
        .map(|_| {
            Ok(RetentionLease {
                id: input.read_string()?,
                retaining_sequence_number: input.read_zlong()?,
                timestamp: input.read_vlong()?,
                source: input.read_string()?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RetentionLeases { primary_term, version, leases })
}

impl RecoveryRequest {
    /// The action the request is sent as
    pub fn action(&self) -> &'static str {
        match self {
            RecoveryRequest::FilesInfo { .. } => FILES_INFO,
            RecoveryRequest::FileChunk { .. } => FILE_CHUNK,
            RecoveryRequest::CleanFiles { .. } => CLEAN_FILES,
            RecoveryRequest::PrepareTranslog { .. } => PREPARE_TRANSLOG,
            RecoveryRequest::TranslogOps { .. } => TRANSLOG_OPS,
            RecoveryRequest::Finalize { .. } => FINALIZE,
        }
    }

    pub fn write(&self, header: &RecoveryHeader, out: &mut StreamOut) {
        header.write(out);
        match self {
            RecoveryRequest::FilesInfo { file_names, file_sizes, existing_file_names, existing_file_sizes, total_translog_ops } => {
                out.write_string_collection(file_names);
                out.write_vint(file_sizes.len() as i32);
                for s in file_sizes {
                    out.write_vlong(*s);
                }
                out.write_string_collection(existing_file_names);
                out.write_vint(existing_file_sizes.len() as i32);
                for s in existing_file_sizes {
                    out.write_vlong(*s);
                }
                out.write_vint(*total_translog_ops);
            }
            RecoveryRequest::FileChunk {
                metadata,
                position,
                content,
                last_chunk,
                total_translog_ops,
                source_throttle_time_nanos,
            } => {
                out.write_string(&metadata.name);
                out.write_vlong(*position);
                out.write_vlong(metadata.length);
                out.write_string(&metadata.checksum);
                out.write_byte_array(content);
                out.write_string(&metadata.written_by);
                out.write_bool(*last_chunk);
                out.write_vint(*total_translog_ops);
                out.write_long(*source_throttle_time_nanos);
            }
            RecoveryRequest::CleanFiles { snapshot, total_translog_ops, global_checkpoint } => {
                snapshot.write(out);
                out.write_vint(*total_translog_ops);
                out.write_zlong(*global_checkpoint);
            }
            RecoveryRequest::PrepareTranslog { total_translog_ops } => out.write_vint(*total_translog_ops),
            RecoveryRequest::TranslogOps {
                operations,
                total_translog_ops,
                max_seen_auto_id_timestamp,
                max_seq_no_of_updates_or_deletes,
                retention_leases,
                mapping_version,
            } => {
                // Translog.writeOperations: the count, then each operation
                // followed by its checksum
                out.write_int(operations.len() as i32);
                for op in operations {
                    out.write_bytes(&serialize_without_size(op));
                }
                out.write_vint(*total_translog_ops);
                out.write_zlong(*max_seen_auto_id_timestamp);
                out.write_zlong(*max_seq_no_of_updates_or_deletes);
                write_retention_leases(retention_leases, out);
                out.write_vlong(*mapping_version);
            }
            RecoveryRequest::Finalize { global_checkpoint, trim_above_seq_no } => {
                out.write_zlong(*global_checkpoint);
                out.write_zlong(*trim_above_seq_no);
            }
        }
    }

    /// Read a request of `action`
    pub fn read(action: &str, body: &[u8]) -> Result<(RecoveryHeader, RecoveryRequest)> {
        let mut input = StreamIn::new(body);
        let header = RecoveryHeader::read(&mut input)?;
        let request = match action {
            FILES_INFO => {
                let file_names = input.read_string_collection()?;
                let n = input.read_count()?;
                let file_sizes = (0..n).map(|_| input.read_vlong()).collect::<Result<Vec<_>>>()?;
                let existing_file_names = input.read_string_collection()?;
                let n = input.read_count()?;
                let existing_file_sizes = (0..n).map(|_| input.read_vlong()).collect::<Result<Vec<_>>>()?;
                RecoveryRequest::FilesInfo {
                    file_names,
                    file_sizes,
                    existing_file_names,
                    existing_file_sizes,
                    total_translog_ops: input.read_vint()?,
                }
            }
            FILE_CHUNK => {
                let name = input.read_string()?;
                let position = input.read_vlong()?;
                let length = input.read_vlong()?;
                let checksum = input.read_string()?;
                let content = input.read_byte_array()?;
                let written_by = input.read_string()?;
                RecoveryRequest::FileChunk {
                    metadata: StoreFileMetadata { name, length, checksum, written_by, hash: Vec::new(), writer_uuid: Vec::new() },
                    position,
                    content,
                    last_chunk: input.read_bool()?,
                    total_translog_ops: input.read_vint()?,
                    source_throttle_time_nanos: input.read_long()?,
                }
            }
            CLEAN_FILES => RecoveryRequest::CleanFiles {
                snapshot: MetadataSnapshot::read(&mut input)?,
                total_translog_ops: input.read_vint()?,
                global_checkpoint: input.read_zlong()?,
            },
            PREPARE_TRANSLOG => RecoveryRequest::PrepareTranslog { total_translog_ops: input.read_vint()? },
            TRANSLOG_OPS => {
                let n = input.read_int()?;
                if n < 0 {
                    return Err(StreamError(format!("negative operation count [{n}]")));
                }
                let mut operations = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    let (op, len) = read_operation_without_size(input.rest()).map_err(|e| StreamError(e.to_string()))?;
                    input.read_bytes(len)?;
                    operations.push(op);
                }
                RecoveryRequest::TranslogOps {
                    operations,
                    total_translog_ops: input.read_vint()?,
                    max_seen_auto_id_timestamp: input.read_zlong()?,
                    max_seq_no_of_updates_or_deletes: input.read_zlong()?,
                    retention_leases: read_retention_leases(&mut input)?,
                    mapping_version: input.read_vlong()?,
                }
            }
            FINALIZE => {
                RecoveryRequest::Finalize { global_checkpoint: input.read_zlong()?, trim_above_seq_no: input.read_zlong()? }
            }
            other => return Err(StreamError(format!("[{other}] is not a recovery request the primary sends"))),
        };
        expect_end(&input, "recovery request")?;
        Ok((header, request))
    }
}

/// RecoveryTranslogOperationsResponse: the target's local checkpoint
pub fn read_translog_ops_response(body: &[u8]) -> Result<i64> {
    let mut input = StreamIn::new(body);
    let checkpoint = input.read_zlong()?;
    expect_end(&input, "translog operations response")?;
    Ok(checkpoint)
}

pub fn write_translog_ops_response(local_checkpoint: i64, out: &mut StreamOut) {
    out.write_zlong(local_checkpoint);
}

/// RecoveryResponse: what the primary answers the target's start
/// recovery request with, once the recovery is finalized
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecoveryResponse {
    pub file_names: Vec<String>,
    pub file_sizes: Vec<i64>,
    pub existing_file_names: Vec<String>,
    pub existing_file_sizes: Vec<i64>,
    pub total_size: i64,
    pub existing_total_size: i64,
    pub phase1_time: i64,
    pub phase1_throttling_wait_time: i64,
    pub start_time: i64,
    pub phase2_operations: i32,
    pub phase2_time: i64,
}

impl RecoveryResponse {
    pub fn read(body: &[u8]) -> Result<RecoveryResponse> {
        let mut input = StreamIn::new(body);
        let file_names = input.read_string_collection()?;
        let n = input.read_count()?;
        let file_sizes = (0..n).map(|_| input.read_vlong()).collect::<Result<Vec<_>>>()?;
        let existing_file_names = input.read_string_collection()?;
        let n = input.read_count()?;
        let existing_file_sizes = (0..n).map(|_| input.read_vlong()).collect::<Result<Vec<_>>>()?;
        let r = RecoveryResponse {
            file_names,
            file_sizes,
            existing_file_names,
            existing_file_sizes,
            total_size: input.read_vlong()?,
            existing_total_size: input.read_vlong()?,
            phase1_time: input.read_vlong()?,
            phase1_throttling_wait_time: input.read_vlong()?,
            start_time: input.read_vlong()?,
            phase2_operations: input.read_vint()?,
            phase2_time: input.read_vlong()?,
        };
        expect_end(&input, "recovery response")?;
        Ok(r)
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string_collection(&self.file_names);
        out.write_vint(self.file_sizes.len() as i32);
        for s in &self.file_sizes {
            out.write_vlong(*s);
        }
        out.write_string_collection(&self.existing_file_names);
        out.write_vint(self.existing_file_sizes.len() as i32);
        for s in &self.existing_file_sizes {
            out.write_vlong(*s);
        }
        out.write_vlong(self.total_size);
        out.write_vlong(self.existing_total_size);
        out.write_vlong(self.phase1_time);
        out.write_vlong(self.phase1_throttling_wait_time);
        out.write_vlong(self.start_time);
        out.write_vint(self.phase2_operations);
        out.write_vlong(self.phase2_time);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // An Elasticsearch 9.6.0 peer recovery of a one-shard index to a data
    // node that joined the cluster: 4 live documents of 6 at the last
    // flush (a delete among them), then 3 more and an update (seq_no 0-9;
    // the safe commit holds 0-5, the translog phase replays 6-9). The
    // node attributes, the extension roles and the operating system and
    // JVM vendor names in the segment info's bytes were replaced, through
    // this module's reader and writer, which read the captures back byte
    // for byte before.
    fn round_trip(action: &str, body: &[u8]) -> (RecoveryHeader, RecoveryRequest) {
        let (h, r) = RecoveryRequest::read(action, body).unwrap();
        assert_eq!(r.action(), action);
        let mut out = StreamOut::new();
        r.write(&h, &mut out);
        assert_eq!(out.into_bytes(), body, "{action}");
        assert_eq!((h.recovery_id, h.shard_id.index.as_str(), h.shard_id.shard), (3, "zz-rc", 0));
        (h, r)
    }

    #[test]
    fn a_start_recovery_request_reads_and_writes_back() {
        let body = include_bytes!("../testdata/recovery_start_request.bin");
        let r = StartRecoveryRequest::read(body).unwrap();
        assert_eq!((r.source_node.name.as_str(), r.target_node.name.as_str()), ("es3", "es7"));
        assert_eq!(r.target_node.roles, ["data", "ingest"]);
        assert_eq!(r.target_allocation_id, "ErSJPhbMRradq8GknO8OkQ");
        // an empty store: no files, no starting seq_no (UNASSIGNED_SEQ_NO)
        assert!(r.metadata_snapshot.files.is_empty());
        assert_eq!((r.starting_seq_no, r.primary_relocation, r.can_download_snapshot_files), (-2, false, true));
        let mut out = StreamOut::new();
        r.write(&mut out);
        assert_eq!(out.into_bytes(), body);
    }

    #[test]
    fn the_recovery_response_reads_and_writes_back() {
        let body = include_bytes!("../testdata/recovery_response.bin");
        let r = RecoveryResponse::read(body).unwrap();
        assert_eq!(r.file_names.len(), 8);
        assert_eq!((r.total_size, r.file_sizes.iter().sum::<i64>(), r.phase2_operations), (7545, 7545, 4));
        let mut out = StreamOut::new();
        r.write(&mut out);
        assert_eq!(out.into_bytes(), body);
    }

    #[test]
    fn the_phase_one_requests_read_and_write_back() {
        let (h, r) = round_trip(FILES_INFO, include_bytes!("../testdata/recovery_files_info.bin"));
        assert_eq!(h.request_seq_no, 0);
        let RecoveryRequest::FilesInfo { file_names, total_translog_ops, .. } = r else { panic!() };
        assert_eq!((file_names.len(), file_names.last().map(String::as_str), total_translog_ops), (8, Some("segments_3"), 4));
        // the smallest file first, whole in one chunk
        let (_, r) = round_trip(FILE_CHUNK, include_bytes!("../testdata/recovery_file_chunk.bin"));
        let RecoveryRequest::FileChunk { metadata, position, content, last_chunk, .. } = r else { panic!() };
        assert_eq!((metadata.name.as_str(), metadata.length, position, last_chunk), ("_0_1_Lucene90_0.dvs", 80, 0, true));
        assert_eq!(content.len(), 80);
        assert_eq!(base36_footer(&content), metadata.checksum);
        let (_, r) = round_trip(CLEAN_FILES, include_bytes!("../testdata/recovery_clean_files.bin"));
        let RecoveryRequest::CleanFiles { snapshot, global_checkpoint, .. } = r else { panic!() };
        assert_eq!((snapshot.files.len(), snapshot.num_docs, global_checkpoint), (8, 4, 9));
        assert_eq!(snapshot.user_data("local_checkpoint"), Some("5"));
    }

    #[test]
    fn the_translog_phase_reads_and_writes_back() {
        let (_, r) = round_trip(PREPARE_TRANSLOG, include_bytes!("../testdata/recovery_prepare_translog.bin"));
        assert_eq!(r, RecoveryRequest::PrepareTranslog { total_translog_ops: 4 });
        // compressed on the wire (transport.compress: indexing_data)
        let body = crate::compression::decompress(include_bytes!("../testdata/recovery_translog_ops_lz4.bin")).unwrap();
        let (_, r) = round_trip(TRANSLOG_OPS, &body);
        let RecoveryRequest::TranslogOps { operations, total_translog_ops, .. } = r else { panic!() };
        let seq_nos: Vec<i64> = operations.iter().map(|o| o.seq_no()).collect();
        assert_eq!((seq_nos, total_translog_ops), (vec![6, 7, 8, 9], 4));
        let response = crate::compression::decompress(include_bytes!("../testdata/recovery_translog_ops_response_lz4.bin")).unwrap();
        assert_eq!(read_translog_ops_response(&response).unwrap(), 9);
        let mut out = StreamOut::new();
        write_translog_ops_response(9, &mut out);
        assert_eq!(out.into_bytes(), response);
        // trim_above_seq_no: the starting seq_no less one
        let (_, r) = round_trip(FINALIZE, include_bytes!("../testdata/recovery_finalize.bin"));
        assert_eq!(r, RecoveryRequest::Finalize { global_checkpoint: 9, trim_above_seq_no: 5 });
    }

    /// CodecUtil.retrieveChecksum in base 36
    fn base36_footer(file: &[u8]) -> String {
        let v = i64::from_be_bytes(file[file.len() - 8..].try_into().unwrap());
        es_index::shard_snapshot::to_base36(v)
    }
}
