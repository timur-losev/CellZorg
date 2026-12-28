// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/AbstractTSDBDocValuesConsumer.java
//     (addBinaryField, CompressedBinaryBlockWriter)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/AbstractTSDBDocValuesProducer.java
//     (readBinary, getBinary, getUncompressedBinary, BinaryDecoder)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/BinaryDVCompressionMode.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/DocOffsetsCodec.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/BlockMetadataAccumulator.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819TSDBDocValuesFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819Version3TSDBDocValuesFormat.java
//
// BINARY doc values of the ES819 TSDB doc-values format. The ES8193TSDB
// writer compresses them (COMPRESSED_ZSTD_LEVEL_1, per-block compression
// on): the values go back to back into blocks, closed once a block holds
// blockBytesThreshold bytes or blockCountThreshold docs; a value at or
// above the byte threshold first closes the pending block, so it lands in
// a block of its own. A block is a header byte (IS_COMPRESSED), the vint
// uncompressed length, the doc offsets (BITPACKING: the deltas packed at
// the widest delta's width, big-endian bit order) and the ZSTD level-1
// payload (vint length and frame, as ZstdCompressionMode writes it). After
// the docs with a value, two DirectMonotonic lists index the blocks: their
// file addresses and their cumulative doc counts.
//
// The reader also takes the uncompressed layout (NO_COMPRESS, older format
// versions) and ES819 version 2's GROUPED_VINT doc offsets.
// JVM artifact: BlockMetadataAccumulator's and DISIAccumulator's temp files
// (deleted after use, never part of the segment) are in-memory lists here;
// the decoder's reused buffers become per-block slices. The merge's
// verbatim copy of a single-doc block writes the bytes re-compressing that
// value writes (ZSTD is deterministic, the offsets are re-encoded), and the
// optimized merge's min/max lengths (from the source entries, with no
// deletions) are those of the merged docs: merges use this same writer.

use core_codec_lucene::doc_values::{self, MonotonicMeta};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::{direct_monotonic_write, Output};
use core_codec_lucene::postings::read_group_vints;
use core_codec_lucene::{CorruptIndex, Result};

use crate::zstd_stored_fields;

/// BinaryDVCompressionMode.NO_COMPRESS.code
pub const NO_COMPRESS: u8 = 0;
/// BinaryDVCompressionMode.COMPRESSED_ZSTD_LEVEL_1.code
pub const COMPRESSED_ZSTD_LEVEL_1: u8 = 1;
/// the ZstdCompressionMode level of COMPRESSED_ZSTD_LEVEL_1
const ZSTD_LEVEL: i32 = 1;
/// BinaryDVCompressionMode.BlockHeader.IS_COMPRESSED
const IS_COMPRESSED: u8 = 0x1;
/// ES819TSDBDocValuesFormat.BINARY_DV_BLOCK_BYTES_THRESHOLD_DEFAULT
const BLOCK_BYTES_THRESHOLD: usize = 128 * 1024;
/// ES819TSDBDocValuesFormat.BINARY_DV_BLOCK_COUNT_THRESHOLD_DEFAULT
const BLOCK_COUNT_THRESHOLD: usize = 1024;
/// ES819Version3TSDBDocValuesFormat.BINARY_DV_BLOCK_BYTES_THRESHOLD_DEFAULT
/// (index.use_time_series_doc_values_format_large_binary_block_size)
const LARGE_BLOCK_BYTES_THRESHOLD: usize = 512 * 1024;
/// ES819Version3TSDBDocValuesFormat.BINARY_DV_BLOCK_COUNT_THRESHOLD_DEFAULT
const LARGE_BLOCK_COUNT_THRESHOLD: usize = 8096;
/// ES819Version3TSDBDocValuesFormat.BINARY_DV_RANDOM_ACCESS_BLOCK_COUNT:
/// the documents a block holds in a column read at random
/// (forRandomAccessColumn, with the default byte threshold)
const RANDOM_ACCESS_BLOCK_COUNT_THRESHOLD: usize = 128;

/// The bytes and documents that close a block: the large binary blocks
/// (index.use_time_series_doc_values_format_large_binary_block_size), a
/// random-access column's, else the ES819 defaults.
pub fn block_thresholds(large_block: bool, random_access: bool) -> (usize, usize) {
    match (random_access, large_block) {
        (true, _) => (BLOCK_BYTES_THRESHOLD, RANDOM_ACCESS_BLOCK_COUNT_THRESHOLD),
        (false, true) => (LARGE_BLOCK_BYTES_THRESHOLD, LARGE_BLOCK_COUNT_THRESHOLD),
        (false, false) => (BLOCK_BYTES_THRESHOLD, BLOCK_COUNT_THRESHOLD),
    }
}

/// CompressedBinaryBlockWriter: the blocks of one field's values.
pub struct CompressedBinaryBlockWriter {
    bytes_threshold: usize,
    count_threshold: usize,
    /// the pending block's values, back to back
    block: Vec<u8>,
    /// docOffsets: 0, then the end of each pending value in the block
    doc_offsets: Vec<i32>,
    max_uncompressed_block_length: usize,
    max_num_docs_in_any_block: usize,
    /// BlockMetadataAccumulator: per block, its doc count and its length
    /// in the data file
    blocks: Vec<(i64, i64)>,
    /// the data file pointer the first block starts at
    addresses_start: u64,
    direct_monotonic_block_shift: u32,
}

impl CompressedBinaryBlockWriter {
    pub fn new(thresholds: (usize, usize), addresses_start: u64, direct_monotonic_block_shift: u32) -> Self {
        let (bytes_threshold, count_threshold) = thresholds;
        CompressedBinaryBlockWriter {
            bytes_threshold,
            count_threshold,
            block: Vec::new(),
            doc_offsets: vec![0],
            max_uncompressed_block_length: 0,
            max_num_docs_in_any_block: 0,
            blocks: Vec::new(),
            addresses_start,
            direct_monotonic_block_shift,
        }
    }

    fn num_docs_in_current_block(&self) -> usize {
        self.doc_offsets.len() - 1
    }

    /// addDoc
    pub fn add_doc(&mut self, data: &mut Output, v: &[u8]) {
        if self.num_docs_in_current_block() > 0 && v.len() >= self.bytes_threshold {
            self.flush_data(data);
        }
        self.block.extend_from_slice(v);
        self.doc_offsets.push(self.block.len() as i32);
        if self.block.len() >= self.bytes_threshold || self.num_docs_in_current_block() >= self.count_threshold {
            self.flush_data(data);
        }
    }

    /// flushData: the pending block, if it holds a doc
    pub fn flush_data(&mut self, data: &mut Output) {
        let num_docs = self.num_docs_in_current_block();
        if num_docs == 0 {
            return;
        }
        let start = data.len();
        data.write_u8(IS_COMPRESSED);
        data.write_vint(self.block.len() as u32);
        self.max_uncompressed_block_length = self.max_uncompressed_block_length.max(self.block.len());
        self.max_num_docs_in_any_block = self.max_num_docs_in_any_block.max(num_docs);
        encode_bitpacking(&self.doc_offsets, data);
        zstd_stored_fields::compress(&self.block, ZSTD_LEVEL, data);
        self.blocks.push((num_docs as i64, (data.len() - start) as i64));
        self.block.clear();
        self.doc_offsets.truncate(1);
    }

    /// writeAddressMetadata, after the field's other metadata: nothing for
    /// a field without blocks
    pub fn write_address_metadata(&self, meta: &mut Output, data: &mut Output) {
        if self.blocks.is_empty() {
            return;
        }
        let shift = self.direct_monotonic_block_shift;
        meta.write_le_i64(data.len() as i64);
        meta.write_vint(self.blocks.len() as u32);
        meta.write_vint(self.max_uncompressed_block_length as u32);
        meta.write_vint(self.max_num_docs_in_any_block as u32);
        meta.write_vint(shift);
        // BlockMetadataAccumulator.build: the block addresses, then the
        // cumulative doc counts, each with its length (and the second's start)
        let running = |start: i64, step: fn(&(i64, i64)) -> i64| -> Vec<i64> {
            let mut out = Vec::with_capacity(self.blocks.len() + 1);
            let mut at = start;
            out.push(at);
            for b in &self.blocks {
                at += step(b);
                out.push(at);
            }
            out
        };
        let addresses_start = data.len();
        direct_monotonic_write(meta, data, addresses_start, &running(self.addresses_start as i64, |b| b.1), shift);
        let doc_ranges_start = data.len();
        meta.write_le_i64((doc_ranges_start - addresses_start) as i64);
        meta.write_le_i64(doc_ranges_start as i64);
        direct_monotonic_write(meta, data, doc_ranges_start, &running(0, |b| b.0), shift);
        meta.write_le_i64((data.len() - doc_ranges_start) as i64);
    }
}

/// PackedInts.bitsRequired for a non-negative value
fn bits_required(v: i32) -> u32 {
    (32 - (v as u32).leading_zeros()).max(1)
}

/// DocOffsetsCodec.BITPACKING's encoder over a block's offsets (0, then
/// each value's end): a byte with the deltas' bit width, then the deltas
/// (the leading 0 included) packed most significant bit first.
fn encode_bitpacking(offsets: &[i32], out: &mut Output) {
    let mut deltas = offsets.to_vec();
    let mut max_delta = 0;
    for i in (1..deltas.len()).rev() {
        deltas[i] -= deltas[i - 1];
        max_delta = max_delta.max(deltas[i]);
    }
    let bits_per_value = if max_delta == 0 { 0 } else { bits_required(max_delta) };
    out.write_u8(bits_per_value as u8);
    if bits_per_value == 0 {
        return;
    }
    let mut accumulator: u64 = 0;
    let mut bits_in_accumulator = 0;
    for d in deltas {
        accumulator = (accumulator << bits_per_value) | d as u32 as u64;
        bits_in_accumulator += bits_per_value;
        while bits_in_accumulator >= 8 {
            bits_in_accumulator -= 8;
            out.write_u8((accumulator >> bits_in_accumulator) as u8);
        }
    }
    if bits_in_accumulator > 0 {
        out.write_u8((accumulator << (8 - bits_in_accumulator)) as u8);
    }
}

/// DocOffsetsCodec's decoders: the offsets (0, then each value's end) of a
/// block of `num_docs` values.
fn decode_doc_offsets(input: &mut ByteSliceInput, num_docs: usize, grouped_vint: bool) -> Result<Vec<i32>> {
    let num_offsets = num_docs + 1;
    let mut offsets = vec![0i32; num_offsets];
    if grouped_vint {
        read_group_vints(input, &mut offsets)?;
    } else {
        let bits_per_value = input.read_u8()? as u32;
        if bits_per_value > 32 {
            return Err(CorruptIndex::msg(input.position(), format!("invalid doc offsets width {bits_per_value}")));
        }
        if bits_per_value > 0 {
            let total_bytes = (num_offsets * bits_per_value as usize).div_ceil(8);
            let mask = (1u64 << bits_per_value) - 1;
            let mut accumulator: u64 = 0;
            let mut bits_in_accumulator = 0;
            let mut index = 0;
            for _ in 0..total_bytes {
                if index >= num_offsets {
                    break;
                }
                accumulator = (accumulator << 8) | input.read_u8()? as u64;
                bits_in_accumulator += 8;
                while bits_in_accumulator >= bits_per_value && index < num_offsets {
                    bits_in_accumulator -= bits_per_value;
                    offsets[index] = ((accumulator >> bits_in_accumulator) & mask) as i32;
                    index += 1;
                }
            }
        }
    }
    let mut sum = 0i32;
    for o in offsets.iter_mut() {
        sum = sum.wrapping_add(*o);
        *o = sum;
    }
    Ok(offsets)
}

/// A slice of the data file: (offset, length).
type Slice = (u64, u64);

/// The block index of a compressed entry.
#[derive(Debug, Clone)]
struct Blocks {
    count: u64,
    addresses: (Slice, MonotonicMeta),
    doc_ranges: (Slice, MonotonicMeta),
}

/// AbstractTSDBDocValuesProducer.BinaryEntry
#[derive(Debug, Clone)]
pub struct BinaryEntry {
    compression: u8,
    data: Slice,
    docs_with_field_offset: i64,
    docs_with_field_length: i64,
    dense_rank_power: i8,
    num_docs_with_field: i32,
    min_length: i32,
    max_length: i32,
    /// NO_COMPRESS with lengths that differ: the per-value addresses
    addresses: Option<(Slice, MonotonicMeta)>,
    /// compressed, with a value
    blocks: Option<Blocks>,
}

/// readBinary, after the field number and type byte; `version` is the
/// metadata file's (the compression byte comes with
/// VERSION_BINARY_DV_COMPRESSION).
pub fn read_binary_entry(meta: &mut ByteSliceInput, version: i32) -> Result<BinaryEntry> {
    /// TSDBDocValuesFormatConfig.VERSION_BINARY_DV_COMPRESSION
    const VERSION_BINARY_DV_COMPRESSION: i32 = 1;
    let compression = if version >= VERSION_BINARY_DV_COMPRESSION { meta.read_u8()? } else { NO_COMPRESS };
    if compression > COMPRESSED_ZSTD_LEVEL_1 {
        return Err(CorruptIndex::msg(meta.position(), format!("unknown compression mode [{compression}]")));
    }
    let mut e = BinaryEntry {
        compression,
        data: (meta.read_le_i64()? as u64, meta.read_le_i64()? as u64),
        docs_with_field_offset: meta.read_le_i64()?,
        docs_with_field_length: meta.read_le_i64()?,
        dense_rank_power: 0,
        num_docs_with_field: 0,
        min_length: 0,
        max_length: 0,
        addresses: None,
        blocks: None,
    };
    let _jump_table_entry_count = meta.read_le_i16()?;
    e.dense_rank_power = meta.read_u8()? as i8;
    e.num_docs_with_field = meta.read_le_i32()?;
    e.min_length = meta.read_le_i32()?;
    e.max_length = meta.read_le_i32()?;
    if compression == NO_COMPRESS {
        if e.min_length < e.max_length {
            let offset = meta.read_le_i64()? as u64;
            let block_shift = meta.read_vint()? as u32;
            let m = doc_values::load_monotonic_meta(meta, e.num_docs_with_field as u64 + 1, block_shift)?;
            e.addresses = Some(((offset, meta.read_le_i64()? as u64), m));
        }
    } else if e.num_docs_with_field > 0 {
        let addresses_offset = meta.read_le_i64()? as u64;
        let count = meta.read_vint()? as u64;
        let _max_uncompressed_chunk_size = meta.read_vint()?;
        let _max_num_docs_in_any_block = meta.read_vint()?;
        let block_shift = meta.read_vint()? as u32;
        let addresses_meta = doc_values::load_monotonic_meta(meta, count + 1, block_shift)?;
        let addresses_length = meta.read_le_i64()? as u64;
        let doc_ranges_offset = meta.read_le_i64()? as u64;
        let doc_ranges_meta = doc_values::load_monotonic_meta(meta, count + 1, block_shift)?;
        let doc_ranges_length = meta.read_le_i64()? as u64;
        e.blocks = Some(Blocks {
            count,
            addresses: ((addresses_offset, addresses_length), addresses_meta),
            doc_ranges: ((doc_ranges_offset, doc_ranges_length), doc_ranges_meta),
        });
    }
    Ok(e)
}

fn slice(dvd: &[u8], (offset, length): Slice) -> Result<&[u8]> {
    dvd.get(offset as usize..(offset + length) as usize)
        .ok_or_else(|| CorruptIndex::msg(offset as usize, "doc values slice out of range"))
}

/// getBinary over every document: each doc's value (None: no value).
/// `grouped_vint_offsets` for ES819 version 2 ("ES819TSDB"), whose blocks
/// carry GROUPED_VINT doc offsets.
pub fn read_binary_values(dvd: &[u8], e: &BinaryEntry, max_doc: i32, grouped_vint_offsets: bool) -> Result<Vec<Option<Vec<u8>>>> {
    let mut out = vec![None; max_doc as usize];
    if e.docs_with_field_offset == -2 {
        return Ok(out);
    }
    let docs = doc_values::docs_with_field(
        dvd,
        e.docs_with_field_offset,
        e.docs_with_field_length,
        e.dense_rank_power,
        e.num_docs_with_field as u64,
    )?
    .unwrap_or_else(|| (0..max_doc).collect());
    let values = if e.compression == NO_COMPRESS {
        uncompressed_values(dvd, e)?
    } else {
        compressed_values(dvd, e, grouped_vint_offsets)?
    };
    if values.len() != docs.len() {
        return Err(CorruptIndex::msg(0, format!("{} docs for {} binary values", docs.len(), values.len())));
    }
    for (doc, v) in docs.into_iter().zip(values) {
        out[doc as usize] = Some(v);
    }
    Ok(out)
}

/// getUncompressedBinary: fixed-length values, or values by address
fn uncompressed_values(dvd: &[u8], e: &BinaryEntry) -> Result<Vec<Vec<u8>>> {
    let bytes = slice(dvd, e.data)?;
    let n = e.num_docs_with_field as usize;
    let mut values = Vec::with_capacity(n);
    match &e.addresses {
        None => {
            let length = e.max_length as usize;
            for i in 0..n {
                let v = bytes.get(i * length..(i + 1) * length).ok_or_else(|| CorruptIndex::msg(i * length, "binary value out of range"))?;
                values.push(v.to_vec());
            }
        }
        Some((s, m)) => {
            let addresses = slice(dvd, *s)?;
            for i in 0..n as u64 {
                let start = doc_values::monotonic_get(m, addresses, i)? as usize;
                let end = doc_values::monotonic_get(m, addresses, i + 1)? as usize;
                let v = bytes.get(start..end).ok_or_else(|| CorruptIndex::msg(start, "binary value out of range"))?;
                values.push(v.to_vec());
            }
        }
    }
    Ok(values)
}

/// BinaryDecoder over every block in order
fn compressed_values(dvd: &[u8], e: &BinaryEntry, grouped_vint_offsets: bool) -> Result<Vec<Vec<u8>>> {
    let Some(blocks) = &e.blocks else {
        return Ok(Vec::new());
    };
    let addresses = slice(dvd, blocks.addresses.0)?;
    let doc_ranges = slice(dvd, blocks.doc_ranges.0)?;
    let mut values = Vec::with_capacity(e.num_docs_with_field as usize);
    for b in 0..blocks.count {
        let address = doc_values::monotonic_get(&blocks.addresses.1, addresses, b)?;
        let first = doc_values::monotonic_get(&blocks.doc_ranges.1, doc_ranges, b)?;
        let limit = doc_values::monotonic_get(&blocks.doc_ranges.1, doc_ranges, b + 1)?;
        let num_docs = (limit - first) as usize;
        let mut input = ByteSliceInput::new(dvd);
        input.seek(address as usize)?;
        let header = input.read_u8()?;
        let uncompressed_length = input.read_vint()? as usize;
        if uncompressed_length == 0 {
            values.extend((0..num_docs).map(|_| Vec::new()));
            continue;
        }
        let offsets = decode_doc_offsets(&mut input, num_docs, grouped_vint_offsets)?;
        if offsets[num_docs] as usize != uncompressed_length {
            return Err(CorruptIndex::msg(input.position(), "binary block offsets do not end at the block length"));
        }
        let block = if header & IS_COMPRESSED != 0 {
            let mut out = Vec::with_capacity(uncompressed_length);
            zstd_stored_fields::decompress(&mut input, uncompressed_length, &mut out)?;
            out
        } else {
            input.read_bytes(uncompressed_length)?.to_vec()
        };
        for w in offsets.windows(2) {
            let v = block.get(w[0] as usize..w[1] as usize).ok_or_else(|| CorruptIndex::msg(0, "binary doc offset out of range"))?;
            values.push(v.to_vec());
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitpacking_round_trips_and_matches_the_layout() {
        let offsets = vec![0, 3, 3, 10, 11];
        let mut out = Output::new();
        encode_bitpacking(&offsets, &mut out);
        // deltas 0,3,0,7,1: width 3, 15 bits -> 000 011 000 111 001 + pad
        assert_eq!(out.buf, vec![3, 0b0000_1100, 0b0111_0010]);
        let mut input = ByteSliceInput::new(&out.buf);
        assert_eq!(decode_doc_offsets(&mut input, 4, false).unwrap(), offsets);
        // all-empty values: width 0, nothing else
        let mut out = Output::new();
        encode_bitpacking(&[0, 0, 0], &mut out);
        assert_eq!(out.buf, vec![0]);
    }

    #[test]
    fn oversized_values_take_a_block_of_their_own() {
        let mut data = Output::new();
        let mut w = CompressedBinaryBlockWriter::new(block_thresholds(false, false), 0, 16);
        w.add_doc(&mut data, b"ab");
        w.add_doc(&mut data, &vec![7u8; BLOCK_BYTES_THRESHOLD]);
        w.add_doc(&mut data, b"c");
        w.flush_data(&mut data);
        let docs: Vec<i64> = w.blocks.iter().map(|b| b.0).collect();
        assert_eq!(docs, vec![1, 1, 1]);
        assert_eq!(w.max_uncompressed_block_length, BLOCK_BYTES_THRESHOLD);
    }

    #[test]
    fn blocks_close_at_the_doc_count() {
        let mut data = Output::new();
        let mut w = CompressedBinaryBlockWriter::new(block_thresholds(false, false), 0, 16);
        for i in 0..BLOCK_COUNT_THRESHOLD + 5 {
            w.add_doc(&mut data, format!("v{i}").as_bytes());
        }
        w.flush_data(&mut data);
        let docs: Vec<i64> = w.blocks.iter().map(|b| b.0).collect();
        assert_eq!(docs, vec![BLOCK_COUNT_THRESHOLD as i64, 5]);
    }

    /// forRandomAccessColumn: blocks of at most 128 documents
    #[test]
    fn random_access_blocks_hold_fewer_docs() {
        let mut data = Output::new();
        let mut w = CompressedBinaryBlockWriter::new(block_thresholds(true, true), 0, 16);
        for i in 0..300 {
            w.add_doc(&mut data, format!("v{i}").as_bytes());
        }
        w.flush_data(&mut data);
        let docs: Vec<i64> = w.blocks.iter().map(|b| b.0).collect();
        assert_eq!(docs, vec![128, 128, 44]);
    }
}
