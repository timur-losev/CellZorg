// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90DocValuesConsumer.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/IndexedDISI.java (writeBitSet)
//   lucene/core/src/java/org/apache/lucene/util/MathUtil.java (gcd)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Doc values writing (Lucene90, format version 2 = VERSION_SKIPPER_MAX_VALUE_COUNT,
// which always creates the .dvs skip-index file): NUMERIC, BINARY, SORTED, SORTED_SET and
// SORTED_NUMERIC entries, dense or sparse (IndexedDISI), single- or
// multi-valued (DirectMonotonic addresses). writeValues is ported in full —
// GCD compression, the <=256-entry value table, and 16384-value blocks when
// they save >=10% — so columns encode as Lucene encodes them. Terms
// dictionary blocks are LZ4-compressed exactly as Lucene does (lz4.rs).

use std::collections::{HashMap, HashSet};

use crate::output::{self, Output};

pub const DIRECT_MONOTONIC_BLOCK_SHIFT: u32 = 16;
/// Lucene90DocValuesFormat.VERSION_CURRENT (VERSION_SKIPPER_MAX_VALUE_COUNT)
pub const VERSION_CURRENT: i32 = 2;

/// The three outputs of a Lucene90DocValuesConsumer (.dvm, .dvd and the
/// .dvs skip index), index headers written as its constructor writes them.
pub struct DvOutputs {
    pub meta: Output,
    pub data: Output,
    pub skip: Output,
}

impl DvOutputs {
    pub fn new(seg_id: &[u8; crate::codec_util::ID_LENGTH], suffix: &str) -> Self {
        let mut meta = Output::new();
        meta.write_index_header("Lucene90DocValuesMetadata", VERSION_CURRENT, seg_id, suffix);
        let mut data = Output::new();
        data.write_index_header("Lucene90DocValuesData", VERSION_CURRENT, seg_id, suffix);
        let mut skip = Output::new();
        skip.write_index_header("Lucene90DocValuesSkipIndex", VERSION_CURRENT, seg_id, suffix);
        DvOutputs { meta, data, skip }
    }

    /// close(): EOF marker in the metadata, then the footers.
    /// Returns (dvm, dvd, dvs).
    pub fn finish(mut self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        self.meta.write_le_i32(-1);
        self.meta.write_footer();
        self.data.write_footer();
        self.skip.write_footer();
        (self.meta.buf, self.data.buf, self.skip.buf)
    }
}
const NUMERIC_BLOCK_SHIFT: i32 = 14;
const NUMERIC_BLOCK_SIZE: i64 = 1 << NUMERIC_BLOCK_SHIFT;
const TERMS_DICT_BLOCK_SHIFT: u64 = 6; // 64-term blocks
const REVERSE_INDEX_SHIFT: u64 = 10; // every 1024 terms
const DEFAULT_DENSE_RANK_POWER: i8 = 9;

/// Lucene90DocValuesFormat entry type bytes.
pub const NUMERIC: u8 = 0;
pub const BINARY: u8 = 1;
pub const SORTED: u8 = 2;
pub const SORTED_SET: u8 = 3;
pub const SORTED_NUMERIC: u8 = 4;

/// One doc-values field in docID order: each doc with values and its values
/// in iteration order (sorted for SORTED_NUMERIC; sorted unique ordinals for
/// SORTED_SET).
#[derive(Clone, Debug, Default)]
pub struct DvColumn {
    docs: Vec<i32>,
    ends: Vec<usize>,
    values: Vec<i64>,
}

impl DvColumn {
    pub fn new() -> Self {
        Self::default()
    }

    /// Single-valued column from parallel docs/values.
    pub fn single(docs: &[i32], values: &[i64]) -> Self {
        assert_eq!(docs.len(), values.len());
        let mut c = Self::new();
        for (d, v) in docs.iter().zip(values) {
            c.push(*d, &[*v]);
        }
        c
    }

    /// Dense single-valued column: one value for each doc 0..values.len().
    pub fn dense(values: &[i64]) -> Self {
        let docs: Vec<i32> = (0..values.len() as i32).collect();
        Self::single(&docs, values)
    }

    /// Append a doc (ascending docIDs) and its non-empty values.
    pub fn push(&mut self, doc: i32, values: &[i64]) {
        assert!(!values.is_empty(), "a doc in a DV column has at least one value");
        assert!(self.docs.last().is_none_or(|d| *d < doc), "docs must ascend");
        self.docs.push(doc);
        self.values.extend_from_slice(values);
        self.ends.push(self.values.len());
    }

    pub fn num_docs(&self) -> usize {
        self.docs.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (i32, &[i64])> + '_ {
        self.docs.iter().enumerate().map(move |(i, d)| {
            let start = if i == 0 { 0 } else { self.ends[i - 1] };
            (*d, &self.values[start..self.ends[i]])
        })
    }

    fn is_single_valued(&self) -> bool {
        self.values.len() == self.docs.len()
    }

    /// The column with each doc renumbered by `old_to_new` (the
    /// Sorting*DocValues views a sorted flush or merge writes from).
    pub fn remapped(&self, old_to_new: &[i32]) -> DvColumn {
        let mut docs: Vec<(i32, &[i64])> = self.iter().map(|(d, vs)| (old_to_new[d as usize], vs)).collect();
        docs.sort_by_key(|(d, _)| *d);
        let mut out = DvColumn::new();
        for (d, vs) in docs {
            out.push(d, vs);
        }
        out
    }
}

/// MathUtil.gcd (binary GCD; Long.MIN_VALUE is treated as 2^64).
pub fn gcd(a: i64, b: i64) -> i64 {
    let mut a = a.unsigned_abs();
    let mut b = b.unsigned_abs();
    if a == 0 {
        return b as i64;
    } else if b == 0 {
        return a as i64;
    }
    let common_trailing_zeros = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    loop {
        b >>= b.trailing_zeros();
        if a == b {
            break;
        } else if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        if a == 1 {
            break;
        }
        b -= a;
    }
    (a << common_trailing_zeros) as i64
}

/// DirectWriter.unsignedBitsRequired over a Java long (negative = 64 bits).
fn bits_required(v: i64) -> u32 {
    output::unsigned_bits_required(v as u64)
}

struct MinMaxTracker {
    min: i64,
    max: i64,
    num_values: i64,
    space_in_bits: i64,
}

impl MinMaxTracker {
    fn new() -> Self {
        MinMaxTracker { min: i64::MAX, max: i64::MIN, num_values: 0, space_in_bits: 0 }
    }
    fn reset(&mut self) {
        self.min = i64::MAX;
        self.max = i64::MIN;
        self.num_values = 0;
    }
    fn update(&mut self, v: i64) {
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.num_values += 1;
    }
    fn update_from(&mut self, other: &MinMaxTracker) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        self.num_values += other.num_values;
    }
    fn finish(&mut self) {
        if self.max > self.min {
            self.space_in_bits += bits_required(self.max.wrapping_sub(self.min)) as i64 * self.num_values;
        }
    }
    fn next_block(&mut self) {
        self.finish();
        self.reset();
    }
}

/// Docs-with-field header of an entry: none / all / IndexedDISI.
fn write_docs_with_field(meta: &mut Output, data: &mut Output, max_doc: i32, docs: &[i32]) {
    if docs.is_empty() {
        meta.write_le_i64(-2); // docsWithFieldOffset: no documents with values
        meta.write_le_i64(0);
        meta.write_le_i16(-1);
        meta.write_u8(0xFF);
    } else if docs.len() == max_doc as usize {
        meta.write_le_i64(-1); // all documents have values
        meta.write_le_i64(0);
        meta.write_le_i16(-1);
        meta.write_u8(0xFF);
    } else {
        let offset = data.len();
        meta.write_le_i64(offset as i64);
        let jump_table_entry_count = write_disi(data, docs, DEFAULT_DENSE_RANK_POWER);
        meta.write_le_i64((data.len() - offset) as i64);
        meta.write_le_i16(jump_table_entry_count);
        meta.write_u8(DEFAULT_DENSE_RANK_POWER as u8);
    }
}

/// writeValues: returns (numDocsWithValue, numValues).
fn write_values(meta: &mut Output, data: &mut Output, max_doc: i32, col: &DvColumn, ords: bool) -> (i32, i64) {
    let first_value = col.values.first().copied().unwrap_or(0);
    let mut min_max = MinMaxTracker::new();
    let mut block_min_max = MinMaxTracker::new();
    let mut gcd_v: i64 = 0;
    let mut unique: Option<HashSet<i64>> = if ords { None } else { Some(HashSet::new()) };
    for &v in &col.values {
        if gcd_v != 1 {
            if !(i64::MIN / 2..=i64::MAX / 2).contains(&v) {
                // v - firstValue might overflow: give up on GCD for extreme values
                gcd_v = 1;
            } else {
                gcd_v = gcd(gcd_v, v.wrapping_sub(first_value));
            }
        }
        block_min_max.update(v);
        if block_min_max.num_values == NUMERIC_BLOCK_SIZE {
            min_max.update_from(&block_min_max);
            block_min_max.next_block();
        }
        if let Some(u) = unique.as_mut() {
            if u.insert(v) && u.len() > 256 {
                unique = None;
            }
        }
    }
    let num_docs_with_value = col.num_docs() as i32;
    min_max.update_from(&block_min_max);
    min_max.finish();
    block_min_max.finish();

    if ords && min_max.num_values > 0 {
        assert_eq!(min_max.min, 0, "the min value for ordinals should always be 0");
        assert!(min_max.max == 0 || gcd_v == 1, "GCD compression should never be used on ordinals");
    }

    let num_values = min_max.num_values;
    let mut min = min_max.min;
    let max = min_max.max;

    write_docs_with_field(meta, data, max_doc, &col.docs);
    meta.write_le_i64(num_values);

    let num_bits_per_value: u32;
    let mut do_blocks = false;
    let mut encode: Option<HashMap<i64, i64>> = None;
    if min >= max {
        num_bits_per_value = 0; // all values are equal
        meta.write_le_i32(-1); // tablesize
    } else {
        let range_bits = bits_required(max.wrapping_sub(min) / gcd_v);
        let table = unique.filter(|u| u.len() > 1 && bits_required(u.len() as i64 - 1) < range_bits);
        if let Some(u) = table {
            num_bits_per_value = bits_required(u.len() as i64 - 1);
            let mut sorted: Vec<i64> = u.into_iter().collect();
            sorted.sort_unstable();
            meta.write_le_i32(sorted.len() as i32); // tablesize
            for v in &sorted {
                meta.write_le_i64(*v);
            }
            encode = Some(sorted.iter().enumerate().map(|(i, v)| (*v, i as i64)).collect());
            min = 0;
            gcd_v = 1;
        } else {
            // blocks if that appears to save 10+% storage
            do_blocks = min_max.space_in_bits > 0
                && block_min_max.space_in_bits as f64 / min_max.space_in_bits as f64 <= 0.9;
            if do_blocks {
                num_bits_per_value = 0xFF;
                meta.write_le_i32(-2 - NUMERIC_BLOCK_SHIFT); // tablesize
            } else {
                num_bits_per_value = range_bits;
                if gcd_v == 1 && min > 0 && bits_required(max) == bits_required(max - min) {
                    min = 0;
                }
                meta.write_le_i32(-1); // tablesize
            }
        }
    }

    meta.write_u8(num_bits_per_value as u8);
    meta.write_le_i64(min);
    meta.write_le_i64(gcd_v);
    let start_offset = data.len();
    meta.write_le_i64(start_offset as i64); // valueOffset
    let mut jump_table_offset: i64 = -1;
    if do_blocks {
        jump_table_offset = write_values_multiple_blocks(data, col, gcd_v);
    } else if num_bits_per_value != 0 {
        let packed: Vec<u64> = col
            .values
            .iter()
            .map(|v| match &encode {
                None => (v.wrapping_sub(min) / gcd_v) as u64,
                Some(e) => e[v] as u64,
            })
            .collect();
        output::direct_write(data, &packed, num_bits_per_value);
    }
    meta.write_le_i64((data.len() - start_offset) as i64); // valuesLength
    meta.write_le_i64(jump_table_offset);
    (num_docs_with_value, num_values)
}

/// writeValuesMultipleBlocks: returns the offset of the block jump table.
fn write_values_multiple_blocks(data: &mut Output, col: &DvColumn, gcd_v: i64) -> i64 {
    let mut offsets: Vec<i64> = Vec::new();
    for block in col.values.chunks(NUMERIC_BLOCK_SIZE as usize) {
        offsets.push(data.len() as i64);
        let min = *block.iter().min().expect("non-empty block");
        let max = *block.iter().max().expect("non-empty block");
        if min == max {
            data.write_u8(0);
            data.write_le_i64(min);
        } else {
            let bpv = bits_required(max.wrapping_sub(min) / gcd_v);
            let mut buffer = Output::new();
            let packed: Vec<u64> = block.iter().map(|v| (v.wrapping_sub(min) / gcd_v) as u64).collect();
            output::direct_write(&mut buffer, &packed, bpv);
            data.write_u8(bpv as u8);
            data.write_le_i64(min);
            data.write_le_i32(buffer.len() as i32);
            data.write_bytes(&buffer.buf);
        }
    }
    let offsets_origo = data.len() as i64;
    for o in &offsets {
        data.write_le_i64(*o);
    }
    data.write_le_i64(offsets_origo);
    offsets_origo
}

/// addNumericField (single-valued column).
pub fn add_numeric(meta: &mut Output, data: &mut Output, field: i32, max_doc: i32, col: &DvColumn) {
    assert!(col.is_single_valued(), "NUMERIC doc values allow one value per doc");
    meta.write_le_i32(field);
    meta.write_u8(NUMERIC);
    write_values(meta, data, max_doc, col, false);
}

/// addBinaryField: each doc's value in docID order, back to back; the
/// value addresses as DirectMonotonic when the lengths differ.
pub fn add_binary(meta: &mut Output, data: &mut Output, field: i32, max_doc: i32, values: &[(i32, Vec<u8>)]) {
    meta.write_le_i32(field);
    meta.write_u8(BINARY);
    let start = data.len();
    meta.write_le_i64(start as i64); // dataOffset
    let mut min_length = i32::MAX;
    let mut max_length = 0i32;
    for (_, v) in values {
        data.write_bytes(v);
        min_length = min_length.min(v.len() as i32);
        max_length = max_length.max(v.len() as i32);
    }
    meta.write_le_i64((data.len() - start) as i64); // dataLength
    let docs: Vec<i32> = values.iter().map(|(d, _)| *d).collect();
    write_docs_with_field(meta, data, max_doc, &docs);
    meta.write_le_i32(values.len() as i32);
    meta.write_le_i32(min_length);
    meta.write_le_i32(max_length);
    if max_length > min_length {
        let start = data.len();
        meta.write_le_i64(start as i64);
        meta.write_vint(DIRECT_MONOTONIC_BLOCK_SHIFT);
        let mut addresses: Vec<i64> = Vec::with_capacity(values.len() + 1);
        let mut addr = 0i64;
        addresses.push(addr);
        for (_, v) in values {
            addr += v.len() as i64;
            addresses.push(addr);
        }
        output::direct_monotonic_write(meta, data, start as u64, &addresses, DIRECT_MONOTONIC_BLOCK_SHIFT);
        meta.write_le_i64((data.len() - start) as i64);
    }
}

/// doAddSortedNumericField body (after the type byte).
fn do_add_sorted_numeric(meta: &mut Output, data: &mut Output, max_doc: i32, col: &DvColumn, ords: bool) {
    if ords {
        meta.write_u8(1); // multiValued
    }
    let (num_docs_with_field, num_values) = write_values(meta, data, max_doc, col, ords);
    meta.write_le_i32(num_docs_with_field);
    if num_values > num_docs_with_field as i64 {
        let start = data.len();
        meta.write_le_i64(start as i64);
        meta.write_vint(DIRECT_MONOTONIC_BLOCK_SHIFT);
        let mut addresses: Vec<i64> = Vec::with_capacity(col.num_docs() + 1);
        let mut addr = 0i64;
        addresses.push(addr);
        for (_, vs) in col.iter() {
            addr += vs.len() as i64;
            addresses.push(addr);
        }
        output::direct_monotonic_write(meta, data, start as u64, &addresses, DIRECT_MONOTONIC_BLOCK_SHIFT);
        meta.write_le_i64((data.len() - start) as i64);
    }
}

/// addSortedNumericField: per-doc values sorted ascending (duplicates kept).
pub fn add_sorted_numeric(meta: &mut Output, data: &mut Output, field: i32, max_doc: i32, col: &DvColumn) {
    meta.write_le_i32(field);
    meta.write_u8(SORTED_NUMERIC);
    do_add_sorted_numeric(meta, data, max_doc, col, false);
}

/// addSortedField: one ordinal per doc into `terms` (sorted, unique).
pub fn add_sorted(meta: &mut Output, data: &mut Output, field: i32, max_doc: i32, ords: &DvColumn, terms: &[Vec<u8>]) {
    assert!(ords.is_single_valued(), "SORTED doc values allow one value per doc");
    meta.write_le_i32(field);
    meta.write_u8(SORTED);
    write_values(meta, data, max_doc, ords, true);
    write_terms_dict_pub(meta, data, terms);
    write_terms_index_pub(meta, data, terms);
}

/// addSortedSetField: per-doc ordinals sorted ascending and unique. A field
/// whose docs all hold one value is written as a SORTED entry.
pub fn add_sorted_set(meta: &mut Output, data: &mut Output, field: i32, max_doc: i32, ords: &DvColumn, terms: &[Vec<u8>]) {
    meta.write_le_i32(field);
    meta.write_u8(SORTED_SET);
    if ords.is_single_valued() {
        meta.write_u8(0); // multiValued = 0
        write_values(meta, data, max_doc, ords, true);
    } else {
        do_add_sorted_numeric(meta, data, max_doc, ords, true);
    }
    write_terms_dict_pub(meta, data, terms);
    write_terms_index_pub(meta, data, terms);
}

/// addTermsDict: 64-term blocks — first term raw (vint len + bytes), the rest
/// prefix-coded (token = min(prefix,15) | min(suffix-1,15)<<4, escape vints)
/// and stored as vint(uncompressedLen) + LZ4 stream compressed with the
/// block's first term as preset dictionary (one FastCompressionHashTable per
/// field, as in Lucene; its carried-over state shapes the output).
pub fn write_terms_dict_pub(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
    meta.write_vlong(terms.len() as u64);
    meta.write_le_i32(DIRECT_MONOTONIC_BLOCK_SHIFT as i32);

    let num_blocks = (terms.len() as u64 + ((1 << TERMS_DICT_BLOCK_SHIFT) - 1)) >> TERMS_DICT_BLOCK_SHIFT;
    let mut address_values: Vec<i64> = Vec::with_capacity(num_blocks as usize);

    let start = data.len();
    let mut max_length = 0usize;
    let mut max_block_length = 0usize;
    // first term of the block (the LZ4 dictionary) followed by the block
    let mut block: Vec<u8> = Vec::new();
    let mut dict_len = 0usize;
    let block_mask = (1u64 << TERMS_DICT_BLOCK_SHIFT) - 1;
    let mut ht = crate::lz4::FastHashTable::new();

    let mut flush_block = |data: &mut Output, block: &mut Vec<u8>, dict_len: usize, max_block_length: &mut usize| {
        if block.len() > dict_len {
            let uncompressed = block.len() - dict_len;
            *max_block_length = (*max_block_length).max(uncompressed);
            data.write_vint(uncompressed as u32);
            crate::lz4::compress_with_dictionary(block, 0, dict_len, uncompressed, data, &mut ht);
        }
        block.clear();
    };

    for (ord, term) in terms.iter().enumerate() {
        if ord as u64 & block_mask == 0 {
            flush_block(data, &mut block, dict_len, &mut max_block_length);
            address_values.push((data.len() - start) as i64);
            data.write_vint(term.len() as u32);
            data.write_bytes(term);
            block.extend_from_slice(term);
            dict_len = term.len();
        } else {
            let prev = &terms[ord - 1];
            let prefix = prev.iter().zip(term.iter()).take_while(|(a, b)| a == b).count();
            let suffix = term.len() - prefix;
            debug_assert!(suffix > 0, "terms must be unique and sorted");
            block.push((prefix.min(15) | ((suffix - 1).min(15) << 4)) as u8);
            if prefix >= 15 {
                let mut t = Output::new();
                t.write_vint((prefix - 15) as u32);
                block.extend_from_slice(&t.buf);
            }
            if suffix >= 16 {
                let mut t = Output::new();
                t.write_vint((suffix - 16) as u32);
                block.extend_from_slice(&t.buf);
            }
            block.extend_from_slice(&term[prefix..]);
        }
        max_length = max_length.max(term.len());
    }
    flush_block(data, &mut block, dict_len, &mut max_block_length);

    // block addresses: DirectMonotonic meta into .dvm, data appended to .dvd
    let mut addr_data = Output::new();
    output::direct_monotonic_write(meta, &mut addr_data, 0, &address_values, DIRECT_MONOTONIC_BLOCK_SHIFT);

    meta.write_le_i32(max_length as i32);
    meta.write_le_i32(max_block_length as i32);
    meta.write_le_i64(start as i64); // termsDataOffset
    meta.write_le_i64((data.len() - start) as i64); // termsDataLength
    let addr_start = data.len();
    data.write_bytes(&addr_data.buf);
    meta.write_le_i64(addr_start as i64); // termsAddressesOffset
    meta.write_le_i64((data.len() - addr_start) as i64); // termsAddressesLength
}

/// writeTermsIndex: every 1024th term stores its sort key (shared prefix with
/// the previous block's last term + 1 byte); offsets via DirectMonotonic.
pub fn write_terms_index_pub(meta: &mut Output, data: &mut Output, terms: &[Vec<u8>]) {
    meta.write_le_i32(REVERSE_INDEX_SHIFT as i32);
    let start = data.len();
    let mask = (1u64 << REVERSE_INDEX_SHIFT) - 1;
    let num_values = 1 + ((terms.len() as u64 + mask) >> REVERSE_INDEX_SHIFT);
    let mut offsets: Vec<i64> = Vec::with_capacity(num_values as usize);
    let mut offset = 0i64;
    let mut previous: &[u8] = &[];
    for (ord, term) in terms.iter().enumerate() {
        let o = ord as u64;
        if o & mask == 0 {
            offsets.push(offset);
            let sort_key_len = if ord == 0 {
                0
            } else {
                // sortKeyLength: shared prefix + 1
                previous.iter().zip(term.iter()).take_while(|(a, b)| a == b).count() + 1
            };
            offset += sort_key_len as i64;
            data.write_bytes(&term[..sort_key_len]);
        } else if o & mask == mask {
            previous = term;
        }
    }
    offsets.push(offset);
    debug_assert_eq!(offsets.len() as u64, num_values);

    let mut addr_data = Output::new();
    output::direct_monotonic_write(meta, &mut addr_data, 0, &offsets, DIRECT_MONOTONIC_BLOCK_SHIFT);

    meta.write_le_i64(start as i64); // termsIndexOffset
    meta.write_le_i64((data.len() - start) as i64); // termsIndexLength
    let addr_start = data.len();
    data.write_bytes(&addr_data.buf);
    meta.write_le_i64(addr_start as i64); // termsIndexAddressesOffset
    meta.write_le_i64((data.len() - addr_start) as i64); // termsIndexAddressesLength
}

// ---------------- IndexedDISI writing ----------------

/// IndexedDISI.writeBitSet: per populated 65536-doc block — SPARSE (u16 low
/// bits, cardinality <= 4095), DENSE (rank table + 1024 LE longs) or ALL;
/// then the 0x7FFF terminator block and the block jump table.
/// Returns jumpTableEntryCount.
pub fn write_disi(out: &mut Output, docs: &[i32], dense_rank_power: i8) -> i16 {
    assert!(!docs.is_empty(), "DISI needs at least one doc");
    let origo = out.len();
    let mut jumps: Vec<(i32, i32)> = Vec::new();
    let mut last_block = 0i32;
    let mut total_cardinality = 0i32;

    let add_jumps = |jumps: &mut Vec<(i32, i32)>, offset: i64, index: i32, start: i32, end: i32| {
        for _ in start..end {
            jumps.push((index, offset as i32));
        }
    };

    let mut i = 0usize;
    while i < docs.len() {
        let block = docs[i] >> 16;
        let mut j = i;
        while j < docs.len() && docs[j] >> 16 == block {
            j += 1;
        }
        let block_docs = &docs[i..j];
        let cardinality = block_docs.len() as i32;
        add_jumps(&mut jumps, (out.len() - origo) as i64, total_cardinality, last_block, block + 1);
        last_block = block + 1;
        flush_disi_block(out, block, block_docs, dense_rank_power);
        total_cardinality += cardinality;
        i = j;
    }
    add_jumps(&mut jumps, (out.len() - origo) as i64, total_cardinality, last_block, last_block + 1);
    // terminator: block 0x7FFF with the single bit 0xFFFF
    flush_disi_block(out, 0x7FFF, &[0x7FFF_FFFF], dense_rank_power);

    let mut block_count = last_block + 1;
    if block_count == 2 {
        block_count = 0;
    }
    for (index, offset) in jumps.iter().take(block_count as usize) {
        out.write_le_i32(*index);
        out.write_le_i32(*offset);
    }
    block_count as i16
}

fn flush_disi_block(out: &mut Output, block: i32, block_docs: &[i32], dense_rank_power: i8) {
    let cardinality = block_docs.len() as i32;
    out.write_le_i16(block as i16);
    out.write_le_i16((cardinality - 1) as i16);
    if cardinality > 4095 {
        if cardinality != 65536 {
            // DENSE: bitmap of 1024 longs (+ optional rank)
            let mut bits = [0u64; 1024];
            for d in block_docs {
                let low = (*d & 0xFFFF) as usize;
                bits[low >> 6] |= 1u64 << (low & 63);
            }
            if dense_rank_power != -1 {
                let longs_per_rank = 1usize << (dense_rank_power - 6);
                let rank_index_shift = dense_rank_power - 7;
                let mut rank = vec![0u8; 1024 >> rank_index_shift];
                let mut bit_count = 0u32;
                for (word, w) in bits.iter().enumerate() {
                    if word & (longs_per_rank - 1) == 0 {
                        let idx = word >> rank_index_shift;
                        rank[idx] = (bit_count >> 8) as u8;
                        rank[idx + 1] = (bit_count & 0xFF) as u8;
                    }
                    bit_count += w.count_ones();
                }
                out.write_bytes(&rank);
            }
            for w in bits {
                out.write_le_i64(w as i64);
            }
        }
        // ALL: nothing
    } else {
        for d in block_docs {
            out.write_le_i16((*d & 0xFFFF) as i16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gcd_matches_math_util() {
        assert_eq!(gcd(0, 0), 0);
        assert_eq!(gcd(0, 12), 12);
        assert_eq!(gcd(-12, 18), 6);
        assert_eq!(gcd(1000, 86_400_000), 1000);
        assert_eq!(gcd(7, 13), 1);
    }

    #[test]
    fn column_iteration() {
        let mut c = DvColumn::new();
        c.push(0, &[1, 2]);
        c.push(3, &[5]);
        let v: Vec<(i32, Vec<i64>)> = c.iter().map(|(d, vs)| (d, vs.to_vec())).collect();
        assert_eq!(v, vec![(0, vec![1, 2]), (3, vec![5])]);
        assert!(!c.is_single_valued());
    }
}
