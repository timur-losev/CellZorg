// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/AbstractTSDBDocValuesConsumer.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesBlockWriter.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBNumericFieldWriter.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBOrdinalFieldWriter.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesFormatConfig.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819TSDBDocValuesFormat.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819Version3TSDBDocValuesFormat.java
//
// Flush-time writer of the ES819 TSDB doc-values format ("ES8193TSDB", the
// one 9.6.0 picks for indices it creates): .dvm / .dvd / .dvs with the
// ES819TSDBDocValues{Metadata,Data,Skip} headers at VERSION_CURRENT (8), the
// numeric block shift as the metadata's first byte, then per field its
// number, type byte and entry, and -1 at the end.
//
// A numeric entry (also the ordinals of SORTED / SORTED_SET) holds the value
// and doc counts, then either nothing more (one ordinal), an ordinal range
// (the primary index-sort field with at least 512 docs per ordinal: the
// first doc of each ordinal) or blocks of numericBlockSize values encoded
// by TsdbDocValuesEncoder, indexed by a DirectMonotonic list of block
// offsets written after them; then the docs with a value (IndexedDISI, or
// -1/-2 markers for all/none). Multi-valued fields add their per-doc
// address list; sorted fields carry the Lucene90 terms dictionary and
// reverse index (core_codec_lucene::dv_writer), single-valued before the
// ordinals, multi-valued after them.
//
// Binary fields take ZSTD-compressed blocks (tsdb_binary). A field with a
// doc-values skip index has it written to .dvs right after its type byte
// (writeSkipIndex, the same layout and interval as Lucene90's:
// core_codec_lucene::dv_writer::write_skip_index). Not covered here: the
// tsid prefix partitions of time_series indices. Merges write through the
// flush path: the optimized merge's accumulators write the same bytes.
// JVM artifact: the consumer's DocValuesProducer views, temp ByteBuffers
// outputs and the terms-dict scratch buffer growth; the in-memory column is
// read directly and the block index buffered in a local Output.

use core_codec_lucene::codec_util::ID_LENGTH;
use core_codec_lucene::dv_writer::{write_disi, write_skip_index, write_terms_dict_pub, write_terms_index_pub, DvColumn};
use core_codec_lucene::indexing_chain::{DocValuesKind, FieldData};
use core_codec_lucene::output::{direct_monotonic_write, Output};

use crate::tsdb_binary::{self, CompressedBinaryBlockWriter};
use crate::tsdb_encoder::TsdbDocValuesEncoder;

/// ES819Version3TSDBDocValuesFormat.CODEC_NAME: the per-field format name.
pub const FORMAT_NAME: &str = "ES8193TSDB";
pub const DATA_CODEC: &str = "ES819TSDBDocValuesData";
pub const META_CODEC: &str = "ES819TSDBDocValuesMetadata";
pub const SKIP_CODEC: &str = "ES819TSDBDocValuesSkip";
/// TSDBDocValuesFormatConfig.VERSION_CURRENT (VERSION_REMOVE_ORDINAL_BLOCK_SHIFT)
pub const VERSION_CURRENT: i32 = 8;
pub const NUMERIC_BLOCK_SHIFT: u32 = 7;
pub const NUMERIC_LARGE_BLOCK_SHIFT: u32 = 9;
const DIRECT_MONOTONIC_BLOCK_SHIFT: u32 = 16;
const ORDINAL_RANGE_ENCODING_MIN_DOC_PER_ORDINAL: i64 = 512;
const ORDINAL_RANGE_ENCODING_BLOCK_SHIFT: u32 = 12;
/// IndexedDISI.DEFAULT_DENSE_RANK_POWER
const DENSE_RANK_POWER: i8 = 9;

const NUMERIC: u8 = 0;
const BINARY: u8 = 1;
const SORTED: u8 = 2;
const SORTED_SET: u8 = 3;
const SORTED_NUMERIC: u8 = 4;
const INDEX_SINGLE_ORDINAL: i32 = -1;
const INDEX_ORDINAL_RANGE: i32 = -2;
/// AbstractTSDBDocValuesConsumer.NO_MAX_ORD
const NO_MAX_ORD: i64 = -1;

/// The ES819Version3TSDBDocValuesFormat options that change the bytes on
/// disk (ES819TSDBDocValuesFormatFactory.createDocValuesFormat's choice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsdbFormat {
    /// NUMERIC_BLOCK_SHIFT, or NUMERIC_LARGE_BLOCK_SHIFT
    /// (index.use_time_series_doc_values_format_large_block_size)
    pub numeric_block_shift: u32,
    /// index.use_time_series_doc_values_format_large_binary_block_size
    pub large_binary_block: bool,
}

/// The ES819 doc-values files of one segment being written.
pub struct TsdbDvOutputs {
    meta: Output,
    data: Output,
    skip: Output,
    max_doc: i32,
    encoder: TsdbDocValuesEncoder,
    large_binary_block: bool,
    /// AbstractTSDBDocValuesProducer.primarySortFieldNumber: the field of the
    /// first, ascending index-sort key, else -1
    primary_sort_field: i32,
}

impl TsdbDvOutputs {
    pub fn new(seg_id: &[u8; ID_LENGTH], suffix: &str, max_doc: i32, format: TsdbFormat, primary_sort_field: i32) -> Self {
        let numeric_block_shift = format.numeric_block_shift;
        let mut data = Output::new();
        data.write_index_header(DATA_CODEC, VERSION_CURRENT, seg_id, suffix);
        let mut meta = Output::new();
        meta.write_index_header(META_CODEC, VERSION_CURRENT, seg_id, suffix);
        meta.write_u8(numeric_block_shift as u8);
        let mut skip = Output::new();
        skip.write_index_header(SKIP_CODEC, VERSION_CURRENT, seg_id, suffix);
        TsdbDvOutputs {
            meta,
            data,
            skip,
            max_doc,
            encoder: TsdbDocValuesEncoder::new(1 << numeric_block_shift),
            large_binary_block: format.large_binary_block,
            primary_sort_field,
        }
    }

    /// One field's doc values (add*Field by its type), with its skip index
    /// when it has one.
    pub fn add_field(&mut self, f: &FieldData) {
        let skip = f.dv_skip_index;
        match f.dv_kind {
            DocValuesKind::None => {}
            DocValuesKind::Numeric => self.numeric(f.number, &f.dv_numbers, skip),
            DocValuesKind::SortedNumeric => self.sorted_numeric(f.number, &f.dv_numbers, skip),
            DocValuesKind::Sorted => {
                let (ords, terms) = f.ordinals();
                self.sorted(f.number, &ords, &terms, skip)
            }
            DocValuesKind::SortedSet => {
                let (ords, terms) = f.ordinals();
                self.sorted_set(f.number, &ords, &terms, skip)
            }
            DocValuesKind::Binary => self.add_binary(f.number, &f.dv_binary),
        }
    }

    /// writeSkipIndex, for a field with a skip index
    fn skip_index(&mut self, skip: bool, col: &DvColumn) {
        if skip {
            write_skip_index(&mut self.meta, &mut self.skip, col);
        }
    }

    /// addNumericField
    pub fn add_numeric(&mut self, field: i32, col: &DvColumn) {
        self.numeric(field, col, false)
    }

    fn numeric(&mut self, field: i32, col: &DvColumn, skip: bool) {
        self.meta.write_le_i32(field);
        self.meta.write_u8(NUMERIC);
        self.skip_index(skip, col);
        self.write_field_entry(field, col, NO_MAX_ORD);
    }

    /// addSortedNumericField: the values entry, then per-doc addresses when a
    /// doc holds more than one value
    pub fn add_sorted_numeric(&mut self, field: i32, col: &DvColumn) {
        self.sorted_numeric(field, col, false)
    }

    fn sorted_numeric(&mut self, field: i32, col: &DvColumn, skip: bool) {
        self.meta.write_le_i32(field);
        self.meta.write_u8(SORTED_NUMERIC);
        self.skip_index(skip, col);
        self.write_field_entry(field, col, NO_MAX_ORD);
        self.write_addresses(col);
    }

    /// addBinaryField with COMPRESSED_ZSTD_LEVEL_1: the blocks, the docs
    /// with a value, the counts and lengths, then the block index
    pub fn add_binary(&mut self, field: i32, values: &[(i32, Vec<u8>)]) {
        self.meta.write_le_i32(field);
        self.meta.write_u8(BINARY);
        self.meta.write_u8(tsdb_binary::COMPRESSED_ZSTD_LEVEL_1);
        let start = self.data.len();
        self.meta.write_le_i64(start as i64); // dataOffset
        let mut blocks = CompressedBinaryBlockWriter::new(self.large_binary_block, start, DIRECT_MONOTONIC_BLOCK_SHIFT);
        let (mut min_length, mut max_length) = (i32::MAX, 0i32);
        for (_, v) in values {
            blocks.add_doc(&mut self.data, v);
            min_length = min_length.min(v.len() as i32);
            max_length = max_length.max(v.len() as i32);
        }
        blocks.flush_data(&mut self.data);
        self.meta.write_le_i64((self.data.len() - start) as i64); // dataLength
        let docs: Vec<i32> = values.iter().map(|(d, _)| *d).collect();
        self.write_docs_with_field(&docs);
        self.meta.write_le_i32(values.len() as i32);
        self.meta.write_le_i32(min_length);
        self.meta.write_le_i32(max_length);
        blocks.write_address_metadata(&mut self.meta, &mut self.data);
    }

    /// addSortedField
    pub fn add_sorted(&mut self, field: i32, ords: &DvColumn, terms: &[Vec<u8>]) {
        self.sorted(field, ords, terms, false)
    }

    fn sorted(&mut self, field: i32, ords: &DvColumn, terms: &[Vec<u8>], skip: bool) {
        self.meta.write_le_i32(field);
        self.meta.write_u8(SORTED);
        self.add_single_sorted(field, ords, terms, false, skip);
    }

    /// addSortedSetField: a field whose docs all hold one ordinal is written
    /// as a sorted field behind a multiValued byte 0
    pub fn add_sorted_set(&mut self, field: i32, ords: &DvColumn, terms: &[Vec<u8>]) {
        self.sorted_set(field, ords, terms, false)
    }

    fn sorted_set(&mut self, field: i32, ords: &DvColumn, terms: &[Vec<u8>], skip: bool) {
        self.meta.write_le_i32(field);
        self.meta.write_u8(SORTED_SET);
        if is_single_valued(ords) {
            self.add_single_sorted(field, ords, terms, true, skip);
            return;
        }
        // writeSortedSetMultiValueField
        self.skip_index(skip, ords);
        self.meta.write_u8(1); // multiValued
        self.write_field_entry(field, ords, terms.len() as i64);
        self.write_addresses(ords);
        write_terms_dict_pub(&mut self.meta, &mut self.data, terms);
        write_terms_index_pub(&mut self.meta, &mut self.data, terms);
    }

    /// doAddSortedField (the sorted-field observer is the no-op one: prefix
    /// partitions are only written for time_series indices)
    fn add_single_sorted(&mut self, field: i32, ords: &DvColumn, terms: &[Vec<u8>], add_type_byte: bool, skip: bool) {
        self.skip_index(skip, ords);
        if add_type_byte {
            self.meta.write_u8(0); // multiValued = 0
        }
        write_terms_dict_pub(&mut self.meta, &mut self.data, terms);
        write_terms_index_pub(&mut self.meta, &mut self.data, terms);
        self.write_field_entry(field, ords, terms.len() as i64);
        if field == self.primary_sort_field {
            self.meta.write_u8(0); // no prefix partitions
        }
    }

    /// TSDBDocValuesBlockWriter.writeFieldEntry; `max_ord` is NO_MAX_ORD for
    /// numeric values, the ordinal count for ordinals
    fn write_field_entry(&mut self, field: i32, col: &DvColumn, max_ord: i64) {
        let num_docs_with_value = col.num_docs() as i32;
        let num_values: i64 = col.iter().map(|(_, vs)| vs.len() as i64).sum();
        self.meta.write_le_i64(num_values);
        self.meta.write_le_i32(num_docs_with_value);
        if num_values > 0 {
            let values_data_offset = self.data.len();
            let mut index_out = Output::new();
            if max_ord == 1 {
                self.meta.write_le_i32(INDEX_SINGLE_ORDINAL);
            } else if self.should_encode_ordinal_range(field, max_ord, num_docs_with_value, num_values) {
                self.meta.write_le_i32(INDEX_ORDINAL_RANGE);
                self.meta.write_vint(max_ord as u32);
                self.meta.write_u8(ORDINAL_RANGE_ENCODING_BLOCK_SHIFT as u8);
                // the first doc of each ordinal, then maxDoc
                let mut start_docs = vec![0i64];
                let mut last_ord = 0i64;
                for (doc, vs) in col.iter() {
                    let next_ord = vs[0];
                    if next_ord != last_ord {
                        last_ord = next_ord;
                        start_docs.push(doc as i64);
                    }
                }
                start_docs.push(self.max_doc as i64);
                let base = self.data.len();
                direct_monotonic_write(&mut self.meta, &mut self.data, base, &start_docs, ORDINAL_RANGE_ENCODING_BLOCK_SHIFT);
            } else {
                self.meta.write_le_i32(DIRECT_MONOTONIC_BLOCK_SHIFT as i32);
                let block_size = self.encoder.block_size();
                let bits_per_ord = if max_ord == NO_MAX_ORD { 0 } else { bits_required((max_ord - 1).max(0)) };
                let mut buffer: Vec<i64> = Vec::with_capacity(block_size);
                let mut block_offsets: Vec<i64> = Vec::new();
                for v in col.iter().flat_map(|(_, vs)| vs.iter().copied()) {
                    buffer.push(v);
                    if buffer.len() == block_size {
                        block_offsets.push((self.data.len() - values_data_offset) as i64);
                        self.encode_block(&mut buffer, max_ord, bits_per_ord);
                        buffer.clear();
                    }
                }
                if !buffer.is_empty() {
                    block_offsets.push((self.data.len() - values_data_offset) as i64);
                    buffer.resize(block_size, 0);
                    self.encode_block(&mut buffer, max_ord, bits_per_ord);
                }
                direct_monotonic_write(&mut self.meta, &mut index_out, 0, &block_offsets, DIRECT_MONOTONIC_BLOCK_SHIFT);
            }
            let values_data_length = self.data.len() - values_data_offset;
            let index_data_offset = self.data.len();
            self.data.write_bytes(&index_out.buf);
            self.meta.write_le_i64(index_data_offset as i64);
            self.meta.write_le_i64((self.data.len() - index_data_offset) as i64);
            self.meta.write_le_i64(values_data_offset as i64);
            self.meta.write_le_i64(values_data_length as i64);
        }
        self.write_disi(col, num_docs_with_value);
    }

    fn encode_block(&mut self, buffer: &mut [i64], max_ord: i64, bits_per_ord: u32) {
        if max_ord == NO_MAX_ORD {
            self.encoder.encode(buffer, &mut self.data);
        } else {
            self.encoder.encode_ordinals(buffer, &mut self.data, bits_per_ord);
        }
    }

    fn should_encode_ordinal_range(&self, field: i32, max_ord: i64, num_docs_with_value: i32, num_values: i64) -> bool {
        max_ord > 0
            && self.max_doc > 1
            && field == self.primary_sort_field
            && num_docs_with_value as i64 == num_values
            && (num_docs_with_value as i64 / max_ord) >= ORDINAL_RANGE_ENCODING_MIN_DOC_PER_ORDINAL
    }

    /// TSDBDocValuesBlockWriter.writeDISI
    fn write_disi(&mut self, col: &DvColumn, num_docs_with_value: i32) {
        let docs: Vec<i32> = col.iter().map(|(d, _)| d).collect();
        debug_assert_eq!(docs.len(), num_docs_with_value as usize);
        self.write_docs_with_field(&docs);
    }

    /// The docs with a value: -2 (none) or -1 (all) markers, else an
    /// IndexedDISI in the data file
    fn write_docs_with_field(&mut self, docs: &[i32]) {
        let num_docs_with_value = docs.len() as i32;
        if num_docs_with_value == 0 || num_docs_with_value == self.max_doc {
            self.meta.write_le_i64(if num_docs_with_value == 0 { -2 } else { -1 });
            self.meta.write_le_i64(0);
            self.meta.write_le_i16(-1);
            self.meta.write_u8(0xFF);
        } else {
            let offset = self.data.len();
            self.meta.write_le_i64(offset as i64);
            let jump_table_entry_count = write_disi(&mut self.data, docs, DENSE_RANK_POWER);
            self.meta.write_le_i64((self.data.len() - offset) as i64);
            self.meta.write_le_i16(jump_table_entry_count);
            self.meta.write_u8(DENSE_RANK_POWER as u8);
        }
    }

    /// writeEntry, flush path: per-doc value addresses (DirectMonotonic over
    /// numDocsWithField + 1 running counts) when a doc holds several values
    fn write_addresses(&mut self, col: &DvColumn) {
        if is_single_valued(col) {
            return;
        }
        let start = self.data.len();
        self.meta.write_le_i64(start as i64);
        self.meta.write_vint(DIRECT_MONOTONIC_BLOCK_SHIFT);
        let mut addresses = Vec::with_capacity(col.num_docs() + 1);
        let mut addr = 0i64;
        addresses.push(addr);
        for (_, vs) in col.iter() {
            addr += vs.len() as i64;
            addresses.push(addr);
        }
        direct_monotonic_write(&mut self.meta, &mut self.data, start, &addresses, DIRECT_MONOTONIC_BLOCK_SHIFT);
        self.meta.write_le_i64((self.data.len() - start) as i64);
    }

    /// close(): the -1 end marker in the metadata, then the footers.
    /// Returns (dvm, dvd, dvs).
    pub fn finish(mut self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.meta.write_le_i32(-1);
        self.meta.write_footer();
        self.data.write_footer();
        self.skip.write_footer();
        (self.meta.buf, self.data.buf, self.skip.buf)
    }
}

fn is_single_valued(col: &DvColumn) -> bool {
    col.iter().all(|(_, vs)| vs.len() == 1)
}

/// PackedInts.bitsRequired for a non-negative value
fn bits_required(v: i64) -> u32 {
    (64 - (v as u64).leading_zeros()).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_numeric_entry_layout() {
        let id = [7u8; ID_LENGTH];
        let mut w = TsdbDvOutputs::new(&id, "ES8193TSDB_0", 3, TsdbFormat { numeric_block_shift: NUMERIC_BLOCK_SHIFT, large_binary_block: true }, -1);
        let col = DvColumn::dense(&[5, 5, 5]);
        w.add_numeric(0, &col);
        let (dvm, dvd, dvs) = w.finish();
        // header: magic(4) + codec string + version + id + suffix
        let header = 4 + 1 + META_CODEC.len() + 4 + ID_LENGTH + 1 + "ES8193TSDB_0".len();
        let mut m = &dvm[header..];
        assert_eq!(m[0], NUMERIC_BLOCK_SHIFT as u8);
        m = &m[1..];
        assert_eq!(i32::from_le_bytes(m[..4].try_into().unwrap()), 0); // field
        assert_eq!(m[4], NUMERIC);
        assert_eq!(i64::from_le_bytes(m[5..13].try_into().unwrap()), 3); // numValues
        assert_eq!(i32::from_le_bytes(m[13..17].try_into().unwrap()), 3); // docs
        assert_eq!(i32::from_le_bytes(m[17..21].try_into().unwrap()), 16); // monotonic shift
        // one block: the constant 5 as an offset (token 0b010, zlong 10),
        // padded with zeros, which keeps the block non-constant: the block
        // {5,5,5,0,...} has no delta (lts 1), no offset (min 0), gcd 5
        let data_header = 4 + 1 + DATA_CODEC.len() + 4 + ID_LENGTH + 1 + "ES8193TSDB_0".len();
        let token = dvd[data_header];
        assert_eq!(token & 0x07, 0b001);
        assert!(dvs.len() > 16 && dvm.len() > header);
    }

    #[test]
    fn single_ordinal_writes_no_blocks() {
        let id = [1u8; ID_LENGTH];
        let mut w = TsdbDvOutputs::new(&id, "s", 4, TsdbFormat { numeric_block_shift: NUMERIC_BLOCK_SHIFT, large_binary_block: true }, -1);
        let ords = DvColumn::single(&[0, 2], &[0, 0]);
        let data_before = w.data.len();
        w.write_field_entry(3, &ords, 1);
        // only the DISI goes to the data file (2 of 4 docs)
        assert!(w.data.len() > data_before);
        let meta = &w.meta.buf;
        let entry = &meta[meta.len() - (8 + 4 + 4 + 8 * 4 + 8 + 8 + 2 + 1)..];
        assert_eq!(i32::from_le_bytes(entry[12..16].try_into().unwrap()), INDEX_SINGLE_ORDINAL);
    }
}
