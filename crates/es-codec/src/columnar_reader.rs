// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/columnar/src/main/java/org/elasticsearch/columnar/:
//   ColumNARDocValuesProducer.java, string/StringColumnMetadata.java (readFrom),
//   string/StringColumnReader.java, string/PlainStringColumnReader.java,
//   string/DictionaryStringColumnReader.java, string/ColumnarStringBinaryDocValues.java
//   (binaryValue), string/ValueStream.java (Reader), string/PlainValues.java (Reader),
//   string/SlotAddressReader.java, numeric/NumericColumnMetadata.java (readFrom),
//   numeric/LongBlocks.java (Reader), numeric/NumericBlockEncoder.java (decode),
//   numeric/ForTerminal.java, numeric/{Delta,Offset,Gcd,Run,Patched}Transform.java
//   (decode), substrate/ChunkIndexMetadata.java, substrate/ChunkedBytesReader.java,
//   substrate/MonotonicReader.java, substrate/ZstdBlockBytesCodec.java (read),
//   substrate/ColumnIteratorMetadata.java, substrate/ColumnIterator.java
//
// The ColumNAR doc-values format, the read side of a string column. The
// metadata file is read column by column in the order it was written, and a
// column is decoded whole: which documents hold it (the iterator), how many
// slots each holds (the addressing), then its slots in order, from the plain
// values (chunks of bytes and a length code a slot) or from the dictionary
// (a term ordinal a slot, escapes for the values the dictionary left out).
// A document's binary value is the payload framing of its slots, or the raw
// bytes of its one value when the column was written single-valued.
//
// JVM artifacts: the random-access cursors, the one-block caches, the
// retained-span bookkeeping and the large-payload path only serve readers
// that visit a document at a time; a whole column decoded into owned
// vectors gives the same bytes.

use std::collections::BTreeMap;

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::doc_values::{disi_all_docs, load_monotonic_meta, monotonic_get};
use core_codec_lucene::field_infos::FieldInfo;
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::reader::{BoxErr, ResolvedDocValues, SegmentHandle};
use core_codec_lucene::{CorruptIndex, Result};

use crate::columnar_format::{
    ADDRESSING_CODEC, ADDRESSING_EXTENSION, COLUMNAR_PAYLOAD, DATA_CODEC, DATA_EXTENSION, FORMAT_NAME, LENGTHS_CODEC,
    LENGTHS_EXTENSION, META_CODEC, META_EXTENSION, NAVIGATION_CODEC, NAVIGATION_EXTENSION, PLAIN, SKIP_CODEC,
    SKIP_EXTENSION, TYPE_DOUBLE, TYPE_LONG, TYPE_STRING,
};
use crate::columnar_numeric::{DELTA_ID, FOR_TERMINAL_ID, GCD_ID, OFFSET_ID, PATCHED_ID, RUN_ID};
use crate::columnar_string::{encode_payload, StringDoc, FIRST_TERM_ORDINAL, NULL_ORDINAL};
use crate::columnar_substrate::{BLOCK_BYTES_IDENTITY_ID, BLOCK_BYTES_ZSTD_ID, FORMAT_VERSION_CURRENT, OFFSET_DENSE, OFFSET_EMPTY};
use crate::tsdb_encoder::DocValuesForUtil;
use crate::zstd_stored_fields::decompress_frame;

/// MonotonicWriter.BLOCK_SHIFT
const MONOTONIC_BLOCK_SHIFT: u32 = 16;
/// ChunkCodec ids
const CHUNK_IDENTITY_ID: u8 = 0;
const CHUNK_ZSTD_ID: u8 = 1;
/// ZstdBlockBytesCodec's flag bytes
const STORED_PLAIN: u8 = 0;
const STORED_COMPRESSED: u8 = 1;
/// ValueStream block layouts
const LAYOUT_INLINE: u8 = 0;
const LAYOUT_PACKED: u8 = 1;
const LAYOUT_RUNS: u8 = 2;
/// PlainValues codes
const NULL_CODE: i64 = 0;
const REPEAT_CODE: i64 = 1;
const LENGTH_BASE: i64 = 2;

fn corrupt(input: &ByteSliceInput, message: impl Into<String>) -> CorruptIndex {
    CorruptIndex::msg(input.position(), message)
}

/// DataInput.readVLong over all ten bytes a negative value takes.
fn read_vlong_any(input: &mut ByteSliceInput) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let b = input.read_u8()?;
        value |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            return Err(corrupt(input, "a malformed vlong"));
        }
    }
}

/// DataInput.readZLong
fn read_zlong(input: &mut ByteSliceInput) -> Result<i64> {
    let v = read_vlong_any(input)?;
    Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
}

fn read_vint_u(input: &mut ByteSliceInput) -> Result<u32> {
    Ok(input.read_vint()? as u32)
}

fn read_vlong_u(input: &mut ByteSliceInput) -> Result<u64> {
    Ok(input.read_vlong()? as u64)
}

/// MonotonicWriter.Table as read: where the table lies in its file, its
/// block metadata.
#[derive(Clone, Debug, Default)]
struct Table {
    data_offset: u64,
    meta: Vec<u8>,
}

fn read_table(input: &mut ByteSliceInput) -> Result<Table> {
    let data_offset = read_vlong_u(input)?;
    let _data_length = read_vlong_u(input)?;
    let meta_length = read_vint_u(input)? as usize;
    let meta = input.read_bytes(meta_length)?.to_vec();
    Ok(Table { data_offset, meta })
}

/// MonotonicReader: the first `count` values of a table in `file`.
fn table_values(table: &Table, file: &[u8], count: u64) -> Result<Vec<i64>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let meta = load_monotonic_meta(&mut ByteSliceInput::new(&table.meta), count, MONOTONIC_BLOCK_SHIFT)?;
    let data = file
        .get(table.data_offset as usize..)
        .ok_or_else(|| CorruptIndex::msg(table.data_offset as usize, "a table past the end of its file"))?;
    (0..count).map(|i| monotonic_get(&meta, data, i)).collect()
}

/// ChunkIndexMetadata
#[derive(Clone, Debug)]
struct ChunkIndex {
    codec_id: u8,
    num_chunks: u32,
    data_offset: u64,
    starts: Table,
    file_offsets: Table,
}

fn read_chunk_index(input: &mut ByteSliceInput) -> Result<ChunkIndex> {
    let codec_id = input.read_u8()?;
    if codec_id != CHUNK_IDENTITY_ID && codec_id != CHUNK_ZSTD_ID {
        return Err(corrupt(input, format!("unknown chunk codec [{codec_id}]")));
    }
    let num_chunks = read_vint_u(input)?;
    if num_chunks == 0 {
        return Ok(ChunkIndex { codec_id, num_chunks, data_offset: 0, starts: Table::default(), file_offsets: Table::default() });
    }
    let _uncompressed_length = read_vlong_u(input)?;
    let data_offset = read_vlong_u(input)?;
    let starts = read_table(input)?;
    let file_offsets = read_table(input)?;
    Ok(ChunkIndex { codec_id, num_chunks, data_offset, starts, file_offsets })
}

/// ChunkedBytesReader over every chunk: the bytes as appended.
fn chunk_bytes(chunks: &ChunkIndex, data: &[u8], navigation: &[u8]) -> Result<Vec<u8>> {
    if chunks.num_chunks == 0 {
        return Ok(Vec::new());
    }
    let count = chunks.num_chunks as u64 + 1;
    let starts = table_values(&chunks.starts, navigation, count)?;
    let offsets = table_values(&chunks.file_offsets, navigation, count)?;
    let mut bytes = Vec::with_capacity(*starts.last().unwrap_or(&0) as usize);
    for i in 0..chunks.num_chunks as usize {
        let from = chunks.data_offset as usize + offsets[i] as usize;
        let to = chunks.data_offset as usize + offsets[i + 1] as usize;
        let stored = data.get(from..to).ok_or_else(|| CorruptIndex::msg(from, "a chunk past the end of the data"))?;
        let length = (starts[i + 1] - starts[i]) as usize;
        if chunks.codec_id == CHUNK_IDENTITY_ID {
            if stored.len() != length {
                return Err(CorruptIndex::msg(from, format!("a stored chunk of {} bytes counted at {length}", stored.len())));
            }
            bytes.extend_from_slice(stored);
        } else {
            bytes.extend_from_slice(&decompress_frame(stored, length).map_err(|e| CorruptIndex::msg(from, e))?);
        }
    }
    Ok(bytes)
}

/// LongBlocks.Metadata
#[derive(Clone, Debug)]
struct LongBlocks {
    num_values: u64,
    block_size: u32,
    block_bytes_codec_id: u8,
    terminal_id: u8,
    transform_ids: Vec<u8>,
    values_offset: u64,
    block_offsets: Table,
}

fn read_long_blocks_body(input: &mut ByteSliceInput, num_values: u64) -> Result<LongBlocks> {
    let block_size = read_vint_u(input)?;
    let block_bytes_codec_id = input.read_u8()?;
    let terminal_id = input.read_u8()?;
    let transforms = read_vint_u(input)? as usize;
    let transform_ids = input.read_bytes(transforms)?.to_vec();
    let values_offset = read_vlong_u(input)?;
    let block_offsets = read_table(input)?;
    if block_size == 0 || block_size % 128 != 0 {
        return Err(corrupt(input, format!("a numeric block of {block_size} values")));
    }
    Ok(LongBlocks { num_values, block_size, block_bytes_codec_id, terminal_id, transform_ids, values_offset, block_offsets })
}

fn read_long_blocks(input: &mut ByteSliceInput) -> Result<LongBlocks> {
    let num_values = read_vlong_u(input)?;
    read_long_blocks_body(input, num_values)
}

/// LongBlocks.Reader over every block: the values in order.
fn decode_long_blocks(blocks: &LongBlocks, file: &[u8], navigation: &[u8]) -> Result<Vec<i64>> {
    let block_size = blocks.block_size as u64;
    let num_blocks = blocks.num_values.div_ceil(block_size);
    let offsets = table_values(&blocks.block_offsets, navigation, num_blocks + 1)?;
    let for_util = DocValuesForUtil::new(blocks.block_size as usize);
    let mut values = Vec::with_capacity(blocks.num_values as usize);
    for b in 0..num_blocks as usize {
        let from = (blocks.values_offset + offsets[b] as u64) as usize;
        let to = (blocks.values_offset + offsets[b + 1] as u64) as usize;
        let stored = file.get(from..to).ok_or_else(|| CorruptIndex::msg(from, "a numeric block past the end of its file"))?;
        let value_count = (blocks.num_values - b as u64 * block_size).min(block_size) as usize;
        let decompressed;
        let block_bytes: &[u8] = match blocks.block_bytes_codec_id {
            BLOCK_BYTES_IDENTITY_ID => stored,
            BLOCK_BYTES_ZSTD_ID => {
                let mut input = ByteSliceInput::new(stored);
                match input.read_u8()? {
                    STORED_PLAIN => &stored[1..],
                    STORED_COMPRESSED => {
                        let uncompressed = read_vint_u(&mut input)? as usize;
                        let rest = &stored[input.position()..];
                        decompressed = decompress_frame(rest, uncompressed).map_err(|e| CorruptIndex::msg(from, e))?;
                        &decompressed
                    }
                    flag => return Err(CorruptIndex::msg(from, format!("unknown block flag [{flag}]"))),
                }
            }
            id => return Err(CorruptIndex::msg(from, format!("unknown block bytes codec [{id}]"))),
        };
        let mut input = ByteSliceInput::new(block_bytes);
        let block = decode_block(blocks, &for_util, &mut input, value_count)?;
        values.extend_from_slice(&block[..value_count]);
    }
    Ok(values)
}

/// NumericBlockEncoder.decode: the terminal's values, then the fired
/// transforms undone, the last first.
fn decode_block(blocks: &LongBlocks, for_util: &DocValuesForUtil, input: &mut ByteSliceInput, value_count: usize) -> Result<Vec<i64>> {
    if blocks.terminal_id != FOR_TERMINAL_ID {
        return Err(corrupt(input, format!("unknown block terminal [{}]", blocks.terminal_id)));
    }
    let fire_bitmask = read_vint_u(input)?;
    let block_size = blocks.block_size as usize;
    let bits_per_value = read_vint_u(input)?;
    let mut block = vec![0i64; block_size];
    if bits_per_value != 0 {
        let mut packed = vec![0u64; block_size];
        for_util.decode(bits_per_value, input, &mut packed)?;
        for (v, p) in block.iter_mut().zip(&packed) {
            *v = *p as i64;
        }
    }
    for (i, &id) in blocks.transform_ids.iter().enumerate().rev() {
        if fire_bitmask & (1 << i) == 0 {
            continue;
        }
        match id {
            DELTA_ID => {
                block[0] = block[0].wrapping_add(read_zlong(input)?);
                let mut sum = 0i64;
                for v in &mut block[..value_count] {
                    sum = sum.wrapping_add(*v);
                    *v = sum;
                }
            }
            OFFSET_ID => {
                let min = read_zlong(input)?;
                for v in &mut block[..value_count] {
                    *v = v.wrapping_add(min);
                }
            }
            GCD_ID => {
                let gcd = 2u64.wrapping_add(read_vlong_any(input)?) as i64;
                if gcd & (gcd - 1) == 0 {
                    let shift = gcd.trailing_zeros();
                    for v in &mut block[..value_count] {
                        *v <<= shift;
                    }
                } else {
                    for v in &mut block[..value_count] {
                        *v = v.wrapping_mul(gcd);
                    }
                }
            }
            RUN_ID => {
                let mut at = 0usize;
                let mut previous = 0i64;
                while at < value_count {
                    let length = read_vint_u(input)? as usize;
                    let value = previous.wrapping_add(read_zlong(input)?);
                    let end = at.checked_add(length).filter(|e| *e <= block_size).ok_or_else(|| corrupt(input, "a run past its block"))?;
                    block[at..end].fill(value);
                    at = end;
                    previous = value;
                }
            }
            PATCHED_ID => {
                let exceptions = read_vint_u(input)?;
                for _ in 0..exceptions {
                    let position = read_vint_u(input)? as usize;
                    let value = read_vlong_any(input)? as i64;
                    *block.get_mut(position).ok_or_else(|| corrupt(input, "a patch past its block"))? = value;
                }
            }
            other => return Err(corrupt(input, format!("unknown block transform [{other}]"))),
        }
    }
    Ok(block)
}

/// ColumnIteratorMetadata
#[derive(Clone, Copy, Debug)]
struct Iterator {
    offset: i64,
    length: i64,
    dense_rank_power: i8,
    num_docs_with_field: u32,
}

fn read_iterator(input: &mut ByteSliceInput) -> Result<Iterator> {
    let offset = input.read_le_i64()?;
    let length = input.read_le_i64()?;
    let _jump_table_entry_count = input.read_le_i16()?;
    let dense_rank_power = input.read_u8()? as i8;
    let num_docs_with_field = read_vint_u(input)?;
    Ok(Iterator { offset, length, dense_rank_power, num_docs_with_field })
}

/// ColumnIterator over every document: those holding the column.
fn iterator_docs(iterator: &Iterator, max_doc: u32, addressing: &[u8]) -> Result<Vec<i32>> {
    match iterator.offset {
        OFFSET_EMPTY => Ok(Vec::new()),
        OFFSET_DENSE => Ok((0..max_doc as i32).collect()),
        offset if offset >= 0 => disi_all_docs(
            addressing,
            offset as u64,
            iterator.length as u64,
            iterator.dense_rank_power,
            iterator.num_docs_with_field as u64,
        ),
        offset => Err(CorruptIndex::msg(0, format!("an iterator at offset [{offset}]"))),
    }
}

/// NumericColumnMetadata as read; only what a dictionary's ordinals need.
#[derive(Clone, Debug)]
struct NumericColumn {
    num_docs_with_field: u32,
    blocks: Option<LongBlocks>,
}

fn read_numeric_column(input: &mut ByteSliceInput) -> Result<NumericColumn> {
    let _iterator = read_iterator(input)?;
    let num_docs_with_field = read_vint_u(input)?;
    if num_docs_with_field == 0 {
        return Ok(NumericColumn { num_docs_with_field, blocks: None });
    }
    let blocks = read_long_blocks(input)?;
    if input.read_u8()? != 0 {
        read_table(input)?;
    }
    if input.read_u8()? != 0 {
        // the skipper: data offset and length, min, max, doc count, max doc,
        // max value count, codec
        read_vlong_u(input)?;
        read_vlong_u(input)?;
        input.read_le_i64()?;
        input.read_le_i64()?;
        read_vint_u(input)?;
        read_vint_u(input)?;
        read_vint_u(input)?;
        input.read_u8()?;
    }
    Ok(NumericColumn { num_docs_with_field, blocks: Some(blocks) })
}

/// ValueStream.Metadata
#[derive(Clone, Debug)]
struct ValueStream {
    num_values: u64,
    values_per_block: u32,
    chunks: Option<ChunkIndex>,
}

fn read_value_stream(input: &mut ByteSliceInput) -> Result<ValueStream> {
    let num_values = read_vlong_u(input)?;
    if num_values == 0 {
        return Ok(ValueStream { num_values, values_per_block: 0, chunks: None });
    }
    let _value_bytes = read_vlong_u(input)?;
    let values_per_block = read_vint_u(input)?;
    let chunks = read_chunk_index(input)?;
    let _offsets = read_table(input)?;
    if values_per_block == 0 {
        return Err(corrupt(input, "a value stream of empty blocks"));
    }
    Ok(ValueStream { num_values, values_per_block, chunks: Some(chunks) })
}

/// ByteArrayInts.readVInt over a slice
fn slice_vint(bytes: &[u8], at: &mut usize) -> Result<usize> {
    let mut value = 0u32;
    let mut shift = 0;
    loop {
        let b = *bytes.get(*at).ok_or_else(|| CorruptIndex::msg(*at, "a truncated value stream"))?;
        *at += 1;
        value |= ((b & 0x7F) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(value as usize);
        }
        shift += 7;
        if shift > 28 {
            return Err(CorruptIndex::msg(*at, "a malformed vint in a value stream"));
        }
    }
}

fn slice_take<'a>(bytes: &'a [u8], at: &mut usize, length: usize) -> Result<&'a [u8]> {
    let value = bytes.get(*at..*at + length).ok_or_else(|| CorruptIndex::msg(*at, "a value past its stream"))?;
    *at += length;
    Ok(value)
}

/// ValueStream.Reader over every block: the values in order.
fn decode_value_stream(stream: &ValueStream, data: &[u8], navigation: &[u8]) -> Result<Vec<Vec<u8>>> {
    let Some(chunks) = &stream.chunks else { return Ok(Vec::new()) };
    let bytes = chunk_bytes(chunks, data, navigation)?;
    let mut values = Vec::with_capacity(stream.num_values as usize);
    let mut at = 0usize;
    while (values.len() as u64) < stream.num_values {
        let count = (stream.num_values - values.len() as u64).min(stream.values_per_block as u64) as usize;
        let layout = *bytes.get(at).ok_or_else(|| CorruptIndex::msg(at, "a truncated value stream"))?;
        at += 1;
        match layout {
            LAYOUT_RUNS => {
                let run_count = slice_vint(&bytes, &mut at)?;
                let mut runs = Vec::with_capacity(run_count);
                for _ in 0..run_count {
                    runs.push((slice_vint(&bytes, &mut at)?, slice_vint(&bytes, &mut at)?));
                }
                let mut held = 0usize;
                for (length, repeats) in runs {
                    let value = slice_take(&bytes, &mut at, length)?;
                    for _ in 0..repeats {
                        values.push(value.to_vec());
                    }
                    held += repeats;
                }
                if held != count {
                    return Err(CorruptIndex::msg(at, format!("a block of runs holding {held} values, not {count}")));
                }
            }
            LAYOUT_INLINE => {
                for _ in 0..count {
                    let length = slice_vint(&bytes, &mut at)?;
                    values.push(slice_take(&bytes, &mut at, length)?.to_vec());
                }
            }
            LAYOUT_PACKED => {
                let bits = *bytes.get(at).ok_or_else(|| CorruptIndex::msg(at, "a truncated value stream"))? as u32;
                at += 1;
                if bits > 32 {
                    return Err(CorruptIndex::msg(at, format!("lengths packed at {bits} bits")));
                }
                let header = (count * bits as usize).div_ceil(8);
                let packed = slice_take(&bytes, &mut at, header)?;
                let lengths = read_bit_packed(packed, count, bits);
                for length in lengths {
                    values.push(slice_take(&bytes, &mut at, length)?.to_vec());
                }
            }
            other => return Err(CorruptIndex::msg(at, format!("unknown block layout [{other}]"))),
        }
    }
    Ok(values)
}

/// ByteArrayInts.readBitPacked: MSB first.
fn read_bit_packed(bytes: &[u8], count: usize, bits: u32) -> Vec<usize> {
    if bits == 0 {
        return vec![0; count];
    }
    let mut values = Vec::with_capacity(count);
    let mut bit = 0usize;
    for _ in 0..count {
        let mut value = 0usize;
        for _ in 0..bits {
            let b = (bytes[bit / 8] >> (7 - bit % 8)) & 1;
            value = (value << 1) | b as usize;
            bit += 1;
        }
        values.push(value);
    }
    values
}

/// PlainValues.Metadata
#[derive(Clone, Debug)]
struct PlainValues {
    num_values: u64,
    constant_length: i32,
    chunks: ChunkIndex,
    lengths: Option<LongBlocks>,
}

fn read_plain_values(input: &mut ByteSliceInput) -> Result<PlainValues> {
    let _values_per_block = read_vint_u(input)?;
    let num_values = read_vlong_u(input)?;
    let constant_length = read_vint_u(input)? as i32 - 1;
    let _chunk_target_bytes = read_vint_u(input)?;
    let chunks = read_chunk_index(input)?;
    let lengths = if constant_length < 0 {
        let _starts = read_table(input)?;
        Some(read_long_blocks(input)?)
    } else {
        None
    };
    Ok(PlainValues { num_values, constant_length, chunks, lengths })
}

/// The layout-specific part of a string column.
#[derive(Clone, Debug)]
enum Body {
    Plain(PlainValues),
    Dictionary { dictionary_size: u32, dictionary: ValueStream, ordinals: NumericColumn, escapes: ValueStream },
}

/// StringColumnMetadata as read.
#[derive(Clone, Debug)]
struct StringColumn {
    iterator: Iterator,
    num_values: u64,
    counts: Option<LongBlocks>,
    body: Option<Body>,
}

fn read_string_column(input: &mut ByteSliceInput) -> Result<StringColumn> {
    let iterator = read_iterator(input)?;
    let num_docs_with_field = read_vint_u(input)?;
    if num_docs_with_field == 0 {
        return Ok(StringColumn { iterator, num_values: 0, counts: None, body: None });
    }
    let num_values = read_vlong_u(input)?;
    let _num_null_slots = read_vlong_u(input)?;
    let _value_bytes = read_vlong_u(input)?;
    let _min_length = read_vint_u(input)?;
    let _max_length = read_vint_u(input)?;
    let _values_sorted = input.read_u8()?;
    let counts = if input.read_u8()? != 0 {
        let _some_document_holds_several = input.read_u8()?;
        let counts = read_long_blocks(input)?;
        let _bases = read_table(input)?;
        Some(counts)
    } else {
        None
    };
    let body = match input.read_u8()? {
        0 => {
            let values = read_plain_values(input)?;
            let _values_worth_naming = input.read_u8()?;
            Body::Plain(values)
        }
        1 => {
            let dictionary_size = read_vint_u(input)?;
            let dictionary = read_value_stream(input)?;
            let ordinals = read_numeric_column(input)?;
            let escapes = read_value_stream(input)?;
            if escapes.num_values > 0 {
                let _escape_rank_block_size = read_vint_u(input)?;
                let _escape_ranks = read_table(input)?;
            }
            Body::Dictionary { dictionary_size, dictionary, ordinals, escapes }
        }
        layout => return Err(corrupt(input, format!("unknown string column layout [{layout}]"))),
    };
    if input.read_u8()? != 0 {
        // the summary a merge reads: its terms, their counts, its totals
        if input.read_u8()? != 0 {
            read_value_stream(input)?;
        }
        for _ in 0..5 {
            read_vlong_u(input)?;
        }
    }
    Ok(StringColumn { iterator, num_values, counts, body: Some(body) })
}

/// The files of a segment's ColumNAR columns, each whole, by role.
pub struct ColumnFiles<'a> {
    pub meta: &'a [u8],
    pub data: &'a [u8],
    pub addressing: &'a [u8],
    pub lengths: &'a [u8],
    pub navigation: &'a [u8],
    pub skip_index: &'a [u8],
}

/// A string column decoded: whether it was written single-valued, and its
/// documents in doc order with their slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedColumn {
    pub single_valued: bool,
    pub docs: Vec<StringDoc>,
}

/// A column the metadata names, as read.
enum Column {
    String { single_valued: bool, column: StringColumn },
    Numeric,
}

/// ColumNARDocValuesProducer's open: every file's header and footer checked,
/// the metadata read column by column.
fn open(files: &ColumnFiles<'_>, segment_id: &[u8; ID_LENGTH], suffix: &str) -> Result<BTreeMap<i32, Column>> {
    for (bytes, codec) in [
        (files.meta, META_CODEC),
        (files.data, DATA_CODEC),
        (files.addressing, ADDRESSING_CODEC),
        (files.lengths, LENGTHS_CODEC),
        (files.navigation, NAVIGATION_CODEC),
        (files.skip_index, SKIP_CODEC),
    ] {
        codec_util::check_footer(bytes)?;
        codec_util::check_index_header(
            &mut ByteSliceInput::new(bytes),
            codec,
            FORMAT_VERSION_CURRENT,
            FORMAT_VERSION_CURRENT,
            Some(segment_id),
            suffix,
        )?;
    }
    let mut meta = ByteSliceInput::new(files.meta);
    codec_util::check_index_header(&mut meta, META_CODEC, FORMAT_VERSION_CURRENT, FORMAT_VERSION_CURRENT, Some(segment_id), suffix)?;
    let mut columns = BTreeMap::new();
    loop {
        let number = meta.read_le_i32()?;
        if number == -1 {
            break;
        }
        let column = match meta.read_u8()? {
            TYPE_STRING => {
                let single_valued = match meta.read_u8()? {
                    COLUMNAR_PAYLOAD => false,
                    PLAIN => true,
                    framing => return Err(corrupt(&meta, format!("unknown string column framing [{framing}]"))),
                };
                Column::String { single_valued, column: read_string_column(&mut meta)? }
            }
            TYPE_LONG | TYPE_DOUBLE => {
                read_numeric_column(&mut meta)?;
                Column::Numeric
            }
            other => return Err(corrupt(&meta, format!("unknown column type [{other}]"))),
        };
        columns.insert(number, column);
    }
    Ok(columns)
}

/// The slots of a string column, in order.
fn decode_slots(column: &StringColumn, files: &ColumnFiles<'_>) -> Result<Vec<Option<Vec<u8>>>> {
    let Some(body) = &column.body else { return Ok(Vec::new()) };
    let slots = match body {
        Body::Plain(values) => {
            let bytes = chunk_bytes(&values.chunks, files.data, files.navigation)?;
            let mut at = 0usize;
            let mut slots: Vec<Option<Vec<u8>>> = Vec::with_capacity(values.num_values as usize);
            match &values.lengths {
                None => {
                    let length = values.constant_length as usize;
                    for _ in 0..values.num_values {
                        slots.push(Some(slice_take(&bytes, &mut at, length)?.to_vec()));
                    }
                }
                Some(lengths) => {
                    let codes = decode_long_blocks(lengths, files.lengths, files.navigation)?;
                    let mut previous: Option<Vec<u8>> = None;
                    for code in codes {
                        let slot = match code {
                            NULL_CODE => None,
                            REPEAT_CODE => Some(previous.clone().ok_or_else(|| CorruptIndex::msg(at, "a repeat of no value"))?),
                            code if code >= LENGTH_BASE => Some(slice_take(&bytes, &mut at, (code - LENGTH_BASE) as usize)?.to_vec()),
                            code => return Err(CorruptIndex::msg(at, format!("a length code [{code}]"))),
                        };
                        if slot.is_some() {
                            previous = slot.clone();
                        }
                        slots.push(slot);
                    }
                }
            }
            if at != bytes.len() {
                return Err(CorruptIndex::msg(at, format!("{} bytes of plain values past the last slot", bytes.len() - at)));
            }
            slots
        }
        Body::Dictionary { dictionary_size, dictionary, ordinals, escapes } => {
            let terms = decode_value_stream(dictionary, files.data, files.navigation)?;
            if terms.len() != *dictionary_size as usize {
                return Err(CorruptIndex::msg(0, format!("a dictionary of {} terms counted at {dictionary_size}", terms.len())));
            }
            let escaped = decode_value_stream(escapes, files.data, files.navigation)?;
            let ordinals = match (&ordinals.blocks, ordinals.num_docs_with_field) {
                (Some(blocks), _) => decode_long_blocks(blocks, files.data, files.navigation)?,
                (None, _) => Vec::new(),
            };
            let escape_ordinal = *dictionary_size as i64 + FIRST_TERM_ORDINAL;
            let mut next_escape = escaped.into_iter();
            let mut slots = Vec::with_capacity(ordinals.len());
            for ordinal in ordinals {
                slots.push(if ordinal == NULL_ORDINAL {
                    None
                } else if ordinal == escape_ordinal {
                    Some(next_escape.next().ok_or_else(|| CorruptIndex::msg(0, "more escaped slots than escapes"))?)
                } else if (FIRST_TERM_ORDINAL..escape_ordinal).contains(&ordinal) {
                    Some(terms[(ordinal - FIRST_TERM_ORDINAL) as usize].clone())
                } else {
                    return Err(CorruptIndex::msg(0, format!("an ordinal [{ordinal}] past the dictionary")));
                });
            }
            if next_escape.next().is_some() {
                return Err(CorruptIndex::msg(0, "escapes past the last escaped slot"));
            }
            slots
        }
    };
    if slots.len() as u64 != column.num_values {
        return Err(CorruptIndex::msg(0, format!("{} slots read against {} counted", slots.len(), column.num_values)));
    }
    Ok(slots)
}

fn decode_column(column: &StringColumn, single_valued: bool, max_doc: u32, files: &ColumnFiles<'_>) -> Result<DecodedColumn> {
    let doc_ids = iterator_docs(&column.iterator, max_doc, files.addressing)?;
    let counts = match &column.counts {
        Some(counts) => decode_long_blocks(counts, files.addressing, files.navigation)?,
        None => vec![1; doc_ids.len()],
    };
    if counts.len() != doc_ids.len() {
        return Err(CorruptIndex::msg(0, format!("{} slot counts for {} documents", counts.len(), doc_ids.len())));
    }
    let mut slots = decode_slots(column, files)?.into_iter();
    let mut docs = Vec::with_capacity(doc_ids.len());
    for (doc, count) in doc_ids.into_iter().zip(counts) {
        if count < 0 {
            return Err(CorruptIndex::msg(0, format!("a document of {count} slots")));
        }
        let held: Vec<_> = slots.by_ref().take(count as usize).collect();
        if held.len() != count as usize {
            return Err(CorruptIndex::msg(0, "documents holding more slots than the column"));
        }
        docs.push(StringDoc { doc, slots: held });
    }
    if slots.next().is_some() {
        return Err(CorruptIndex::msg(0, "slots past the last document"));
    }
    Ok(DecodedColumn { single_valued, docs })
}

/// Every string column of a segment's ColumNAR files, decoded, by field
/// number; a numeric column (which the server never writes) is an error
/// when asked for and otherwise skipped.
pub fn read_string_columns(
    files: &ColumnFiles<'_>,
    segment_id: &[u8; ID_LENGTH],
    suffix: &str,
    max_doc: u32,
) -> Result<BTreeMap<i32, DecodedColumn>> {
    let mut decoded = BTreeMap::new();
    for (number, column) in open(files, segment_id, suffix)? {
        if let Column::String { single_valued, column } = column {
            decoded.insert(number, decode_column(&column, single_valued, max_doc, files)?);
        }
    }
    Ok(decoded)
}

/// One field's column, decoded.
fn read_field_column(
    files: &ColumnFiles<'_>,
    segment_id: &[u8; ID_LENGTH],
    suffix: &str,
    max_doc: u32,
    number: i32,
) -> Result<Option<DecodedColumn>> {
    match open(files, segment_id, suffix)?.remove(&number) {
        None => Ok(None),
        Some(Column::Numeric) => Err(CorruptIndex::msg(0, format!("field [{number}] is a numeric column, which a server never writes"))),
        Some(Column::String { single_valued, column }) => Ok(Some(decode_column(&column, single_valued, max_doc, files)?)),
    }
}

/// ColumnarStringBinaryDocValues.binaryValue for every document: the
/// payload of its slots, or its one value's bytes when single-valued (a
/// null slot reads as no value).
pub fn binary_values(column: &DecodedColumn, max_doc: u32) -> Vec<Option<Vec<u8>>> {
    let mut values = vec![None; max_doc as usize];
    for doc in &column.docs {
        let value = if column.single_valued {
            doc.slots.first().cloned().flatten()
        } else {
            let slots: Vec<Option<&[u8]>> = doc.slots.iter().map(|s| s.as_deref()).collect();
            Some(encode_payload(&slots))
        };
        values[doc.doc as usize] = value;
    }
    values
}

/// The DocValuesResolver for the ColumNAR format: Some for a field whose
/// per-field format is ColumNAR, None for any other.
pub fn dv_resolver(seg: &SegmentHandle, info: &FieldInfo) -> std::result::Result<Option<ResolvedDocValues>, BoxErr> {
    let Some(format) = info.attributes.get("PerFieldDocValuesFormat.format") else {
        return Ok(None);
    };
    if format != FORMAT_NAME {
        return Ok(None);
    }
    let sfx = info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no dv suffix")?;
    if info.dv_gen != -1 {
        return Err("doc-values updates of the ColumNAR doc-values format are not supported yet".into());
    }
    let suffix = format!("{format}_{sfx}");
    let load = |ext: &str| seg.load(&format!("_{suffix}.{ext}"));
    let (meta, data, addressing) = (load(META_EXTENSION)?, load(DATA_EXTENSION)?, load(ADDRESSING_EXTENSION)?);
    let (lengths, navigation, skip_index) = (load(LENGTHS_EXTENSION)?, load(NAVIGATION_EXTENSION)?, load(SKIP_EXTENSION)?);
    let files = ColumnFiles {
        meta: &meta,
        data: &data,
        addressing: &addressing,
        lengths: &lengths,
        navigation: &navigation,
        skip_index: &skip_index,
    };
    let max_doc = seg.max_doc as u32;
    let values = match read_field_column(&files, &seg.seg_id, &suffix, max_doc, info.number)? {
        Some(column) => binary_values(&column, max_doc),
        None => vec![None; max_doc as usize],
    };
    Ok(Some(ResolvedDocValues::Binary(values)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::columnar_format::{write_files, StringField};
    use crate::columnar_string::StringColumnOptions;

    fn round_trip(max_doc: u32, docs: &[StringDoc], options: StringColumnOptions) {
        let fields = [StringField { number: 5, options, docs }];
        let id = [3u8; 16];
        let files = write_files(&id, "0", max_doc, &fields);
        let get = |ext: &str| files.iter().find(|(e, _)| *e == ext).map(|(_, b)| b.as_slice()).expect("a file");
        let column_files = ColumnFiles {
            meta: get(META_EXTENSION),
            data: get(DATA_EXTENSION),
            addressing: get(ADDRESSING_EXTENSION),
            lengths: get(LENGTHS_EXTENSION),
            navigation: get(NAVIGATION_EXTENSION),
            skip_index: get(SKIP_EXTENSION),
        };
        let columns = read_string_columns(&column_files, &id, "0", max_doc).expect("readable columns");
        let column = &columns[&5];
        assert_eq!(column.single_valued, options.single_valued);
        assert_eq!(column.docs, docs);
    }

    fn value(i: usize) -> Vec<u8> {
        format!("value-{i}").into_bytes()
    }

    #[test]
    fn plain_columns_read_back() {
        // every value distinct: no dictionary, varying lengths, nulls, several slots
        let docs: Vec<StringDoc> = (0..700)
            .map(|i| StringDoc {
                doc: i as i32 * 2,
                slots: match i % 5 {
                    0 => vec![Some(value(i)), None, Some(value(i + 100_000))],
                    1 => vec![],
                    2 => vec![Some(value(i)), Some(value(i))],
                    _ => vec![Some(value(i))],
                },
            })
            .collect();
        round_trip(1400, &docs, StringColumnOptions::DEFAULT);
        round_trip(1400, &docs, StringColumnOptions::PAYLOADS);
    }

    #[test]
    fn constant_length_single_valued_columns_read_back() {
        let docs: Vec<StringDoc> = (0..300).map(|i| StringDoc { doc: i, slots: vec![Some(format!("{i:06}").into_bytes())] }).collect();
        round_trip(300, &docs, StringColumnOptions::DEFAULT.with_single_valued(true));
    }

    #[test]
    fn dictionary_columns_read_back() {
        // a few frequent terms and rare escapes, sparse, with nulls
        let docs: Vec<StringDoc> = (0..5000)
            .filter(|i| i % 7 != 3)
            .map(|i| StringDoc {
                doc: i,
                slots: if i % 997 == 0 {
                    vec![Some(format!("rare-{i}").into_bytes())]
                } else if i % 13 == 0 {
                    vec![None, Some(b"host-b".to_vec())]
                } else {
                    vec![Some(format!("host-{}", (b'a' + (i % 4) as u8) as char).into_bytes())]
                },
            })
            .collect();
        round_trip(5000, &docs, StringColumnOptions::DEFAULT);
        // long runs of one term: the ordinals compress
        let runs: Vec<StringDoc> =
            (0..10_000).map(|i| StringDoc { doc: i, slots: vec![Some(format!("t{}", i / 1000).into_bytes())] }).collect();
        round_trip(10_000, &runs, StringColumnOptions::DEFAULT);
    }

    #[test]
    fn binary_values_frame_payloads_or_raw_bytes() {
        let column = DecodedColumn {
            single_valued: false,
            docs: vec![StringDoc { doc: 1, slots: vec![Some(b"a".to_vec()), None] }],
        };
        assert_eq!(binary_values(&column, 3), vec![None, Some(vec![2, 2, b'a', 0]), None]);
        let single = DecodedColumn { single_valued: true, docs: vec![StringDoc { doc: 0, slots: vec![Some(b"xy".to_vec())] }] };
        assert_eq!(binary_values(&single, 1), vec![Some(b"xy".to_vec())]);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
    }

    /// The reference node's columns, captured by
    /// test-oracles/columnar_string_probe.py into $CZ_COLUMNAR_CASES, read
    /// back to the documents they were written from.
    #[test]
    #[ignore]
    fn columnar_oracle_reads() {
        let root = std::env::var("CZ_COLUMNAR_CASES").expect("CZ_COLUMNAR_CASES names the captured cases");
        let mut cases: Vec<_> = std::fs::read_dir(&root).expect("cases").map(|e| e.expect("entry").path()).collect();
        cases.sort();
        for case in cases {
            let name = case.file_name().unwrap().to_string_lossy().into_owned();
            let read = |ext: &str| std::fs::read(case.join(format!("es.{ext}"))).expect("a reference file");
            let (meta, data, addressing) = (read(META_EXTENSION), read(DATA_EXTENSION), read(ADDRESSING_EXTENSION));
            let (lengths, navigation, skip_index) = (read(LENGTHS_EXTENSION), read(NAVIGATION_EXTENSION), read(SKIP_EXTENSION));
            // the index header: magic, codec, version, segment id, suffix
            let mut input = ByteSliceInput::new(&meta);
            input.read_bytes(4).unwrap();
            let codec_len = input.read_vint().unwrap() as usize;
            input.read_bytes(codec_len + 4).unwrap();
            let segment_id: [u8; 16] = input.read_bytes(16).unwrap().try_into().unwrap();
            let suffix_len = input.read_u8().unwrap() as usize;
            let suffix = std::str::from_utf8(input.read_bytes(suffix_len).unwrap()).unwrap().to_string();
            let text = std::fs::read_to_string(case.join("docs.txt")).expect("docs.txt");
            let mut lines = text.lines();
            let max_doc: u32 = lines.next().unwrap().split('\t').nth(1).unwrap().parse().unwrap();
            let docs: Vec<StringDoc> = lines
                .map(|line| {
                    let mut cells = line.split('\t');
                    let doc = cells.next().unwrap().parse().unwrap();
                    let slots = cells.map(|c| if c == "~" { None } else { Some(hex(c)) }).collect();
                    StringDoc { doc, slots }
                })
                .collect();
            let files = ColumnFiles {
                meta: &meta,
                data: &data,
                addressing: &addressing,
                lengths: &lengths,
                navigation: &navigation,
                skip_index: &skip_index,
            };
            let columns = read_string_columns(&files, &segment_id, &suffix, max_doc).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(columns.len(), 1, "{name}: one column");
            let column = columns.values().next().unwrap();
            assert_eq!(column.docs, docs, "{name}: the documents read back");
            eprintln!("{name}: read back");
        }
    }
}
