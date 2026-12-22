// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/columnar/src/main/java/org/elasticsearch/columnar/substrate/:
//   ColumnarCodecUtil.java, ChunkBounds.java, ChunkCodec.java, ZstdChunkCodec.java,
//   IdentityChunkCodec.java, BlockBytesCodec.java, ZstdBlockBytesCodec.java,
//   IdentityBlockBytesCodec.java, MonotonicWriter.java, ChunkedBytesWriter.java,
//   ChunkIndexMetadata.java, ColumnIteratorWriter.java, ColumnIteratorMetadata.java,
//   ColumnOutputs.java
//
// The storage layer of the ColumNAR doc-values format, the write side:
// - chunked byte streams: bytes appended one after another, cut into chunks
//   at a byte bound (and closed early at a value bound), each chunk
//   compressed on its own (one ZSTD frame at level 1, or stored as is), with
//   a monotonic table of where each chunk starts uncompressed and one of
//   where it starts in the file;
// - block-bytes codecs: a block encoded into a buffer, then stored as is
//   (identity) or behind a flag byte, compressed only when that saves more
//   than the vint of its length (zstd);
// - monotonic tables: Lucene's DirectMonotonicWriter layout (blocks of 2^16
//   values, min, average increment, offset and bit width per block) written
//   straight into a shared file, with the block metadata kept apart for the
//   column metadata; a table's offsets count from where the file stood when
//   the table was opened, even when another table wrote there since;
// - presence: dense and empty columns store nothing, a sparse one Lucene's
//   IndexedDISI.
//
// JVM artifacts: scratch buffers kept against reallocation, the per-codec
// instances and the closure reuse become plain values and owned buffers.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::dv_writer::write_disi;
use core_codec_lucene::output::{direct_write, unsigned_bits_required, Output};

use crate::zstd_stored_fields::compress_frame;

/// FormatVersion.CURRENT (BASELINE).
pub const FORMAT_VERSION_CURRENT: i32 = 0;

/// ColumnarCodecUtil.writeHeader.
pub fn write_header(out: &mut Output, codec: &str, segment_id: &[u8; ID_LENGTH], suffix: &str) {
    out.write_index_header(codec, FORMAT_VERSION_CURRENT, segment_id, suffix);
}

/// ChunkBounds: a chunk closes at `target_bytes` and before it would hold
/// more than `max_values` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkBounds {
    pub target_bytes: usize,
    pub max_values: usize,
}

impl ChunkBounds {
    pub const fn new(target_bytes: usize, max_values: usize) -> Self {
        ChunkBounds { target_bytes, max_values }
    }

    /// ChunkBounds.ofBytes
    pub const fn of_bytes(target_bytes: usize) -> Self {
        ChunkBounds { target_bytes, max_values: i32::MAX as usize }
    }
}

/// ZstdChunkCodec.LEVEL
const ZSTD_LEVEL: i32 = 1;

/// ChunkCodec: how a chunk's bytes are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkCodec {
    Identity,
    Zstd,
}

impl ChunkCodec {
    pub fn id(self) -> u8 {
        match self {
            ChunkCodec::Identity => 0,
            ChunkCodec::Zstd => 1,
        }
    }

    /// ChunkCompressor.write: the stored bytes of `src`, appended to `out`;
    /// their count.
    pub fn compress(self, src: &[u8], out: &mut Output) -> usize {
        match self {
            ChunkCodec::Identity => {
                out.write_bytes(src);
                src.len()
            }
            ChunkCodec::Zstd => {
                let frame = compress_frame(src, ZSTD_LEVEL);
                out.write_bytes(&frame);
                frame.len()
            }
        }
    }
}

/// BlockBytesCodec ids.
pub const BLOCK_BYTES_IDENTITY_ID: u8 = 0;
pub const BLOCK_BYTES_ZSTD_ID: u8 = 1;

/// ZstdBlockBytesCodec's flag bytes.
const STORED_PLAIN: u8 = 0;
const STORED_COMPRESSED: u8 = 1;

/// BlockBytesCodec: how an encoded block's bytes are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockBytesCodec {
    Identity,
    Zstd,
}

impl BlockBytesCodec {
    pub fn for_id(id: u8) -> Option<BlockBytesCodec> {
        match id {
            BLOCK_BYTES_IDENTITY_ID => Some(BlockBytesCodec::Identity),
            BLOCK_BYTES_ZSTD_ID => Some(BlockBytesCodec::Zstd),
            _ => None,
        }
    }

    pub fn id(self) -> u8 {
        match self {
            BlockBytesCodec::Identity => BLOCK_BYTES_IDENTITY_ID,
            BlockBytesCodec::Zstd => BLOCK_BYTES_ZSTD_ID,
        }
    }

    /// BlockBytesCodec.write: the block `encode` writes, stored into `out`.
    pub fn write(self, encode: impl FnOnce(&mut Output), out: &mut Output) {
        match self {
            BlockBytesCodec::Identity => encode(out),
            BlockBytesCodec::Zstd => {
                let mut block = Output::new();
                encode(&mut block);
                let block = block.buf;
                let compressed = compress_frame(&block, ZSTD_LEVEL);
                if vint_bytes(block.len() as u32) + compressed.len() >= block.len() {
                    out.write_u8(STORED_PLAIN);
                    out.write_bytes(&block);
                } else {
                    out.write_u8(STORED_COMPRESSED);
                    out.write_vint(block.len() as u32);
                    out.write_bytes(&compressed);
                }
            }
        }
    }
}

/// ZstdBlockBytesCodec.vIntBytes and its copies: the bytes of a vint.
pub fn vint_bytes(value: u32) -> usize {
    ((31 - (value | 1).leading_zeros()) / 7 + 1) as usize
}

/// MonotonicWriter.BLOCK_SHIFT
const MONOTONIC_BLOCK_SHIFT: u32 = 16;
const MONOTONIC_BLOCK_SIZE: usize = 1 << MONOTONIC_BLOCK_SHIFT;

/// MonotonicWriter.Table: where a table's data lies in its file, and the
/// metadata of its blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub data_offset: u64,
    pub data_length: u64,
    pub meta: Vec<u8>,
}

impl Table {
    /// Table.NONE
    pub fn none() -> Table {
        Table::default()
    }

    /// The (offset, length, meta) form the column metadata writes.
    pub fn write_to(&self, out: &mut Output) {
        out.write_vlong(self.data_offset);
        out.write_vlong(self.data_length);
        out.write_vint(self.meta.len() as u32);
        out.write_bytes(&self.meta);
    }
}

/// MonotonicWriter: a table of non-decreasing longs written into `out` a
/// block at a time as the values arrive.
pub struct MonotonicWriter {
    start: u64,
    meta: Output,
    buffer: Vec<i64>,
    previous: i64,
    finished: bool,
}

impl MonotonicWriter {
    /// Opened at `out`'s current end: the table's offsets count from there.
    pub fn new(out: &Output) -> MonotonicWriter {
        MonotonicWriter { start: out.len(), meta: Output::new(), buffer: Vec::new(), previous: i64::MIN, finished: false }
    }

    pub fn add(&mut self, value: i64, out: &mut Output) {
        debug_assert!(!self.finished, "already finished");
        // checked rather than asserted: a table is on the wire
        assert!(value >= self.previous, "values do not come in order: [{}], [{value}]", self.previous);
        self.previous = value;
        self.buffer.push(value);
        if self.buffer.len() == MONOTONIC_BLOCK_SIZE {
            self.flush(out);
        }
    }

    pub fn finish(mut self, out: &mut Output) -> Table {
        debug_assert!(!self.finished, "already finished");
        self.finished = true;
        if !self.buffer.is_empty() {
            self.flush(out);
        }
        Table { data_offset: self.start, data_length: out.len() - self.start, meta: std::mem::take(&mut self.meta.buf) }
    }

    fn flush(&mut self, out: &mut Output) {
        let buffered = self.buffer.len();
        let buffer = &mut self.buffer;
        let avg_inc =
            ((buffer[buffered - 1].wrapping_sub(buffer[0])) as f64 / (1.max(buffered - 1)) as f64) as f32;
        let mut min = i64::MAX;
        for (i, v) in buffer.iter_mut().enumerate() {
            *v = v.wrapping_sub((avg_inc * (i as i64) as f32) as i64);
            min = min.min(*v);
        }
        let mut max_delta = 0i64;
        for v in buffer.iter_mut() {
            *v = v.wrapping_sub(min);
            max_delta |= *v;
        }
        self.meta.write_le_i64(min);
        self.meta.write_le_u32(avg_inc.to_bits());
        self.meta.write_le_i64((out.len() - self.start) as i64);
        if max_delta == 0 {
            self.meta.write_u8(0);
        } else {
            let bits = unsigned_bits_required(max_delta as u64);
            let values: Vec<u64> = buffer.iter().map(|v| *v as u64).collect();
            direct_write(out, &values, bits);
            self.meta.write_u8(bits as u8);
        }
        buffer.clear();
    }
}

/// ColumnOutputs: values to the data, per-document tables to the
/// addressing, a plain column's length codes to the lengths, per-block and
/// per-chunk tables to the navigation.
#[derive(Default)]
pub struct ColumnOutputs {
    pub data: Output,
    pub addressing: Output,
    pub lengths: Output,
    pub navigation: Output,
}

/// ChunkedBytesWriter.Chunks
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunks {
    pub codec_id: u8,
    pub num_chunks: u32,
    pub uncompressed_length: u64,
    pub data_offset: u64,
    pub starts: Table,
    pub file_offsets: Table,
}

/// ChunkedBytesWriter: bytes appended to the data in chunks, with the two
/// chunk tables in the navigation.
pub struct ChunkedBytesWriter {
    codec: ChunkCodec,
    bounds: ChunkBounds,
    data_offset: u64,
    starts: MonotonicWriter,
    file_offsets: MonotonicWriter,
    pending: Vec<u8>,
    pending_values: usize,
    uncompressed_length: u64,
    num_chunks: u32,
}

impl ChunkedBytesWriter {
    pub fn new(codec: ChunkCodec, bounds: ChunkBounds, outputs: &ColumnOutputs) -> ChunkedBytesWriter {
        ChunkedBytesWriter {
            codec,
            bounds,
            data_offset: outputs.data.len(),
            starts: MonotonicWriter::new(&outputs.navigation),
            file_offsets: MonotonicWriter::new(&outputs.navigation),
            pending: Vec::new(),
            pending_values: 0,
            uncompressed_length: 0,
            num_chunks: 0,
        }
    }

    pub fn uncompressed_length(&self) -> u64 {
        self.uncompressed_length
    }

    /// boundary: `values` values are about to be appended; a chunk holding
    /// something closes first when they would take it past its value bound.
    pub fn boundary(&mut self, values: usize, outputs: &mut ColumnOutputs) {
        if !self.pending.is_empty() && self.pending_values + values > self.bounds.max_values {
            self.flush_chunk(outputs);
        }
        self.pending_values += values;
    }

    pub fn append(&mut self, bytes: &[u8], outputs: &mut ColumnOutputs) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let take = (self.bounds.target_bytes - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            self.uncompressed_length += take as u64;
            rest = &rest[take..];
            if self.pending.len() == self.bounds.target_bytes {
                self.flush_chunk(outputs);
            }
        }
    }

    pub fn finish(mut self, outputs: &mut ColumnOutputs) -> Chunks {
        if !self.pending.is_empty() {
            self.flush_chunk(outputs);
        }
        if self.num_chunks == 0 {
            return Chunks {
                codec_id: self.codec.id(),
                num_chunks: 0,
                uncompressed_length: 0,
                data_offset: self.data_offset,
                starts: Table::none(),
                file_offsets: Table::none(),
            };
        }
        // past-the-end markers, so a chunk's extent is the gap to the next entry
        let end = outputs.data.len() - self.data_offset;
        self.record(self.uncompressed_length, end, outputs);
        Chunks {
            codec_id: self.codec.id(),
            num_chunks: self.num_chunks,
            uncompressed_length: self.uncompressed_length,
            data_offset: self.data_offset,
            starts: self.starts.finish(&mut outputs.navigation),
            file_offsets: self.file_offsets.finish(&mut outputs.navigation),
        }
    }

    fn flush_chunk(&mut self, outputs: &mut ColumnOutputs) {
        let start = self.uncompressed_length - self.pending.len() as u64;
        let at = outputs.data.len() - self.data_offset;
        self.record(start, at, outputs);
        self.codec.compress(&self.pending, &mut outputs.data);
        self.pending.clear();
        self.pending_values = 0;
        self.num_chunks += 1;
    }

    fn record(&mut self, start: u64, file_offset: u64, outputs: &mut ColumnOutputs) {
        self.starts.add(start as i64, &mut outputs.navigation);
        self.file_offsets.add(file_offset as i64, &mut outputs.navigation);
    }
}

/// ChunkIndexMetadata.writeTo, from the chunks a writer finished.
pub fn write_chunk_index(chunks: &Chunks, out: &mut Output) {
    out.write_u8(chunks.codec_id);
    out.write_vint(chunks.num_chunks);
    if chunks.num_chunks == 0 {
        return;
    }
    out.write_vlong(chunks.uncompressed_length);
    out.write_vlong(chunks.data_offset);
    chunks.starts.write_to(out);
    chunks.file_offsets.write_to(out);
}

/// ChunkIndexMetadata.empty, as written.
pub fn empty_chunks() -> Chunks {
    Chunks {
        codec_id: ChunkCodec::Identity.id(),
        num_chunks: 0,
        uncompressed_length: 0,
        data_offset: 0,
        starts: Table::none(),
        file_offsets: Table::none(),
    }
}

/// ColumnIteratorMetadata.OFFSET_EMPTY / OFFSET_DENSE
pub const OFFSET_EMPTY: i64 = -2;
pub const OFFSET_DENSE: i64 = -1;
/// IndexedDISI.DEFAULT_DENSE_RANK_POWER
const DEFAULT_DENSE_RANK_POWER: i8 = 9;

/// ColumnIteratorMetadata: which documents hold a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnIteratorMetadata {
    pub offset: i64,
    pub length: i64,
    pub jump_table_entry_count: i16,
    pub dense_rank_power: i8,
    pub num_docs_with_field: u32,
    pub max_doc: u32,
}

impl ColumnIteratorMetadata {
    pub fn empty(max_doc: u32) -> Self {
        ColumnIteratorMetadata {
            offset: OFFSET_EMPTY,
            length: 0,
            jump_table_entry_count: -1,
            dense_rank_power: -1,
            num_docs_with_field: 0,
            max_doc,
        }
    }

    pub fn dense(max_doc: u32) -> Self {
        ColumnIteratorMetadata {
            offset: OFFSET_DENSE,
            length: 0,
            jump_table_entry_count: -1,
            dense_rank_power: -1,
            num_docs_with_field: max_doc,
            max_doc,
        }
    }

    pub fn write_to(&self, out: &mut Output) {
        out.write_le_i64(self.offset);
        out.write_le_i64(self.length);
        out.write_le_i16(self.jump_table_entry_count);
        out.write_u8(self.dense_rank_power as u8);
        out.write_vint(self.num_docs_with_field);
    }
}

/// ColumnIteratorWriter.write: the presence of `docs` (ascending) among
/// `max_doc` documents, an IndexedDISI in `addressing` when sparse.
pub fn write_column_iterator(docs: &[i32], max_doc: u32, addressing: &mut Output) -> ColumnIteratorMetadata {
    if docs.is_empty() {
        return ColumnIteratorMetadata::empty(max_doc);
    }
    if docs.len() as u32 == max_doc {
        return ColumnIteratorMetadata::dense(max_doc);
    }
    let offset = addressing.len();
    let jump_table_entry_count = write_disi(addressing, docs, DEFAULT_DENSE_RANK_POWER);
    ColumnIteratorMetadata {
        offset: offset as i64,
        length: (addressing.len() - offset) as i64,
        jump_table_entry_count,
        dense_rank_power: DEFAULT_DENSE_RANK_POWER,
        num_docs_with_field: docs.len() as u32,
        max_doc,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vint_bytes_counts_groups_of_seven_bits() {
        assert_eq!(vint_bytes(0), 1);
        assert_eq!(vint_bytes(127), 1);
        assert_eq!(vint_bytes(128), 2);
        assert_eq!(vint_bytes(u32::MAX), 5);
    }

    #[test]
    fn chunks_close_at_the_byte_bound_and_record_past_the_end() {
        let mut outputs = ColumnOutputs::default();
        let mut writer = ChunkedBytesWriter::new(ChunkCodec::Identity, ChunkBounds::new(4, 100), &outputs);
        writer.boundary(1, &mut outputs);
        writer.append(b"abcdef", &mut outputs);
        let chunks = writer.finish(&mut outputs);
        assert_eq!(chunks.num_chunks, 2);
        assert_eq!(chunks.uncompressed_length, 6);
        assert_eq!(outputs.data.buf, b"abcdef");
        assert!(!chunks.starts.meta.is_empty());
    }

    #[test]
    fn monotonic_table_counts_from_where_it_was_opened() {
        let mut out = Output::new();
        out.write_bytes(&[9, 9]);
        let mut a = MonotonicWriter::new(&out);
        let mut b = MonotonicWriter::new(&out);
        for v in [0, 3, 7] {
            a.add(v, &mut out);
            b.add(v * 2, &mut out);
        }
        let ta = a.finish(&mut out);
        let tb = b.finish(&mut out);
        assert_eq!(ta.data_offset, 2);
        assert_eq!(tb.data_offset, 2);
        // b's block lies after a's data, so its offset in the meta is a's length
        assert_eq!(&tb.meta[12..20], &(ta.data_length as i64).to_le_bytes());
    }
}
