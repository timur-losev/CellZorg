// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90DocValuesProducer.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/Lucene90DocValuesFormat.java
//   lucene/core/src/java/org/apache/lucene/codecs/lucene90/IndexedDISI.java
//   lucene/core/src/java/org/apache/lucene/util/packed/DirectMonotonicReader.java
//   lucene/core/src/java/org/apache/lucene/util/packed/DirectReader.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Doc values (.dvm meta / .dvd data): NUMERIC, BINARY, SORTED, SORTED_SET,
// SORTED_NUMERIC, with IndexedDISI doc sets, DirectReader bit-packing,
// DirectMonotonic addresses, varying-BPV numeric blocks and the LZ4
// prefix-compressed terms dictionary (64-term blocks).

use std::collections::BTreeMap;

use crate::codec_util::{self, ID_LENGTH};
use crate::field_infos::FieldInfo;
use crate::input::ByteSliceInput;
use crate::{CorruptIndex, Result};

pub const DATA_CODEC: &str = "Lucene90DocValuesData";
pub const META_CODEC: &str = "Lucene90DocValuesMetadata";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 2; // VERSION_SKIPPER_MAX_VALUE_COUNT
const TERMS_DICT_BLOCK_LZ4_SHIFT: u64 = 6;

// ---------- DirectReader: little-endian bit-packed values ----------

pub fn direct_read(data: &[u8], offset: u64, bpv: u8, index: u64) -> Result<u64> {
    let bitpos = index * bpv as u64;
    let byte = offset + (bitpos >> 3);
    let shift = (bitpos & 7) as u32;
    let mut v: u128 = 0;
    let need = ((shift as usize + bpv as usize) + 7) / 8;
    for k in 0..need {
        let b = *data
            .get(byte as usize + k)
            .ok_or_else(|| CorruptIndex::msg(byte as usize + k, "DirectReader out of range"))?;
        v |= (b as u128) << (8 * k);
    }
    crate::input::observe::read(&data[byte as usize..byte as usize + need]);
    let mask: u128 = if bpv >= 64 { u64::MAX as u128 } else { (1u128 << bpv) - 1 };
    Ok(((v >> shift) & mask) as u64)
}

// ---------- DirectMonotonicReader ----------

#[derive(Debug, Clone)]
pub struct MonotonicMeta {
    block_shift: u32,
    mins: Vec<i64>,
    avgs: Vec<f32>,
    offsets: Vec<u64>,
    bpvs: Vec<u8>,
}

pub fn load_monotonic_meta(
    meta: &mut ByteSliceInput,
    num_values: u64,
    block_shift: u32,
) -> Result<MonotonicMeta> {
    let num_blocks = if num_values == 0 {
        0
    } else {
        ((num_values - 1) >> block_shift) + 1
    } as usize;
    let mut m = MonotonicMeta {
        block_shift,
        mins: Vec::with_capacity(num_blocks),
        avgs: Vec::with_capacity(num_blocks),
        offsets: Vec::with_capacity(num_blocks),
        bpvs: Vec::with_capacity(num_blocks),
    };
    for _ in 0..num_blocks {
        m.mins.push(meta.read_le_i64()?);
        m.avgs.push(f32::from_bits(meta.read_le_u32()?));
        m.offsets.push(meta.read_le_i64()? as u64);
        m.bpvs.push(meta.read_u8()?);
    }
    Ok(m)
}

pub fn monotonic_get(meta: &MonotonicMeta, data: &[u8], index: u64) -> Result<i64> {
    let block = (index >> meta.block_shift) as usize;
    let block_index = index & ((1u64 << meta.block_shift) - 1);
    let delta = if meta.bpvs[block] == 0 {
        0
    } else {
        direct_read(data, meta.offsets[block], meta.bpvs[block], block_index)? as i64
    };
    // Java: mins[block] + (long) (avgs[block] * blockIndex) + delta
    Ok(meta.mins[block] + (meta.avgs[block] * block_index as f32) as i64 + delta)
}

// ---------- IndexedDISI (sequential iteration) ----------

/// Enumerate all docIDs of a DISI slice in order (ALL / DENSE / SPARSE blocks).
pub fn disi_all_docs(
    data: &[u8],
    offset: u64,
    _length: u64,
    dense_rank_power: i8,
    cardinality: u64,
) -> Result<Vec<i32>> {
    let mut input = ByteSliceInput::new(data);
    input.seek(offset as usize)?;
    let mut docs = Vec::with_capacity(cardinality as usize);
    while (docs.len() as u64) < cardinality {
        let block = (input.read_le_i16()? as u16 as u32) << 16;
        let num_values = 1 + input.read_le_i16()? as u16 as u32;
        if num_values <= 4095 {
            // SPARSE: 16-bit low parts
            for _ in 0..num_values {
                let low = input.read_le_i16()? as u16 as u32;
                docs.push((block | low) as i32);
            }
        } else if num_values == 65536 {
            // ALL
            for d in 0..65536u32 {
                docs.push((block | d) as i32);
            }
        } else {
            // DENSE: optional rank table then 8192-byte bitmap
            if dense_rank_power != -1 {
                let rank_bytes = (65536usize >> dense_rank_power) * 2;
                input.read_bytes(rank_bytes)?;
            }
            for w in 0..1024u32 {
                let mut word = input.read_le_i64()? as u64;
                while word != 0 {
                    let bit = word.trailing_zeros();
                    docs.push((block | (w * 64 + bit)) as i32);
                    word &= word - 1;
                }
            }
        }
    }
    if docs.len() as u64 != cardinality {
        return Err(CorruptIndex::msg(
            input.position(),
            format!("DISI produced {} docs, expected {cardinality}", docs.len()),
        ));
    }
    Ok(docs)
}

// ---------- meta entries ----------

#[derive(Debug, Default, Clone)]
pub struct NumericEntry {
    pub docs_with_field_offset: i64,
    pub docs_with_field_length: i64,
    pub jump_table_entry_count: i16,
    pub dense_rank_power: i8,
    pub num_values: u64,
    pub table: Option<Vec<i64>>,
    pub block_shift: i32,
    pub bits_per_value: u8,
    pub min_value: i64,
    pub gcd: i64,
    pub values_offset: u64,
    pub values_length: u64,
    pub value_jump_table_offset: i64,
}

#[derive(Debug, Clone)]
pub struct SortedNumericEntry {
    pub numeric: NumericEntry,
    pub num_docs_with_field: i32,
    pub addresses: Option<(u64, MonotonicMeta)>, // (addressesOffset, meta)
}

#[derive(Debug, Clone)]
pub struct TermsDictEntry {
    pub terms_dict_size: u64,
    pub terms_addresses_meta: MonotonicMeta,
    pub max_term_length: i32,
    pub max_block_length: i32,
    pub terms_data_offset: u64,
    pub terms_data_length: u64,
    pub terms_addresses_offset: u64,
}

#[derive(Debug, Clone)]
pub struct SortedEntry {
    pub ords: NumericEntry,
    pub terms: TermsDictEntry,
}

#[derive(Debug, Clone)]
pub struct SortedSetEntry {
    pub single: Option<SortedEntry>,
    pub multi: Option<(SortedNumericEntry, TermsDictEntry)>,
}

#[derive(Debug, Clone)]
pub struct BinaryEntry {
    pub data_offset: u64,
    pub data_length: u64,
    pub docs_with_field_offset: i64,
    pub docs_with_field_length: i64,
    pub dense_rank_power: i8,
    pub num_docs_with_field: i32,
    pub min_length: i32,
    pub max_length: i32,
    pub addresses: Option<(u64, MonotonicMeta)>,
}

#[derive(Debug)]
pub enum DvEntry {
    Numeric(NumericEntry),
    Binary(BinaryEntry),
    Sorted(SortedEntry),
    SortedSet(SortedSetEntry),
    SortedNumeric(SortedNumericEntry),
}

fn read_numeric(meta: &mut ByteSliceInput) -> Result<NumericEntry> {
    let mut e = NumericEntry {
        docs_with_field_offset: meta.read_le_i64()?,
        docs_with_field_length: meta.read_le_i64()?,
        jump_table_entry_count: meta.read_le_i16()?,
        dense_rank_power: meta.read_u8()? as i8,
        num_values: meta.read_le_i64()? as u64,
        ..Default::default()
    };
    let table_size = meta.read_le_i32()?;
    if table_size > 256 {
        return Err(CorruptIndex::msg(meta.position(), "invalid dv table size"));
    }
    if table_size >= 0 {
        let mut t = Vec::with_capacity(table_size as usize);
        for _ in 0..table_size {
            t.push(meta.read_le_i64()?);
        }
        e.table = Some(t);
    }
    e.block_shift = if table_size < -1 { -2 - table_size } else { -1 };
    e.bits_per_value = meta.read_u8()?;
    e.min_value = meta.read_le_i64()?;
    e.gcd = meta.read_le_i64()?;
    e.values_offset = meta.read_le_i64()? as u64;
    e.values_length = meta.read_le_i64()? as u64;
    e.value_jump_table_offset = meta.read_le_i64()?;
    Ok(e)
}

fn read_sorted_numeric(meta: &mut ByteSliceInput) -> Result<SortedNumericEntry> {
    let numeric = read_numeric(meta)?;
    let num_docs_with_field = meta.read_le_i32()?;
    let addresses = if num_docs_with_field as u64 != numeric.num_values {
        let addresses_offset = meta.read_le_i64()? as u64;
        let block_shift = meta.read_vint()? as u32;
        let m = load_monotonic_meta(meta, num_docs_with_field as u64 + 1, block_shift)?;
        let _addresses_length = meta.read_le_i64()?;
        Some((addresses_offset, m))
    } else {
        None
    };
    Ok(SortedNumericEntry { numeric, num_docs_with_field, addresses })
}

pub fn read_term_dict(meta: &mut ByteSliceInput) -> Result<TermsDictEntry> {
    let terms_dict_size = meta.read_vlong()? as u64;
    let block_shift = meta.read_le_i32()? as u32;
    let addresses_size =
        (terms_dict_size + (1 << TERMS_DICT_BLOCK_LZ4_SHIFT) - 1) >> TERMS_DICT_BLOCK_LZ4_SHIFT;
    let terms_addresses_meta = load_monotonic_meta(meta, addresses_size, block_shift)?;
    let max_term_length = meta.read_le_i32()?;
    let max_block_length = meta.read_le_i32()?;
    let terms_data_offset = meta.read_le_i64()? as u64;
    let terms_data_length = meta.read_le_i64()? as u64;
    let terms_addresses_offset = meta.read_le_i64()? as u64;
    let _terms_addresses_length = meta.read_le_i64()?;
    let terms_dict_index_shift = meta.read_le_i32()? as u32;
    let index_size = (terms_dict_size + (1 << terms_dict_index_shift) - 1) >> terms_dict_index_shift;
    let _terms_index_addresses_meta = load_monotonic_meta(meta, 1 + index_size, block_shift)?;
    let _terms_index_offset = meta.read_le_i64()?;
    let _terms_index_length = meta.read_le_i64()?;
    let _terms_index_addresses_offset = meta.read_le_i64()?;
    let _terms_index_addresses_length = meta.read_le_i64()?;
    Ok(TermsDictEntry {
        terms_dict_size,
        terms_addresses_meta,
        max_term_length,
        max_block_length,
        terms_data_offset,
        terms_data_length,
        terms_addresses_offset,
    })
}

fn read_sorted(meta: &mut ByteSliceInput) -> Result<SortedEntry> {
    let ords = read_numeric(meta)?;
    let terms = read_term_dict(meta)?;
    Ok(SortedEntry { ords, terms })
}

fn read_sorted_set(meta: &mut ByteSliceInput) -> Result<SortedSetEntry> {
    match meta.read_u8()? {
        0 => Ok(SortedSetEntry { single: Some(read_sorted(meta)?), multi: None }),
        1 => {
            let ords = read_sorted_numeric(meta)?;
            let terms = read_term_dict(meta)?;
            Ok(SortedSetEntry { single: None, multi: Some((ords, terms)) })
        }
        b => Err(CorruptIndex::msg(meta.position(), format!("invalid multiValued flag {b}"))),
    }
}

fn read_binary(meta: &mut ByteSliceInput) -> Result<BinaryEntry> {
    let data_offset = meta.read_le_i64()? as u64;
    let data_length = meta.read_le_i64()? as u64;
    let docs_with_field_offset = meta.read_le_i64()?;
    let docs_with_field_length = meta.read_le_i64()?;
    let _jump_table_entry_count = meta.read_le_i16()?;
    let dense_rank_power = meta.read_u8()? as i8;
    let num_docs_with_field = meta.read_le_i32()?;
    let min_length = meta.read_le_i32()?;
    let max_length = meta.read_le_i32()?;
    let addresses = if min_length < max_length {
        let addresses_offset = meta.read_le_i64()? as u64;
        let block_shift = meta.read_vint()? as u32;
        let m = load_monotonic_meta(meta, num_docs_with_field as u64 + 1, block_shift)?;
        let _addresses_length = meta.read_le_i64()?;
        Some((addresses_offset, m))
    } else {
        None
    };
    Ok(BinaryEntry {
        data_offset,
        data_length,
        docs_with_field_offset,
        docs_with_field_length,
        dense_rank_power,
        num_docs_with_field,
        min_length,
        max_length,
        addresses,
    })
}

/// DocValuesSkipperEntry: where a field's skip index lies and its global
/// statistics (the DocValuesSkipper's minValue, maxValue, docCount).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkipperEntry {
    pub offset: i64,
    pub length: i64,
    pub max_value: i64,
    pub min_value: i64,
    pub doc_count: i32,
    pub max_doc_id: i32,
}

/// readDocValueSkipperMeta: offset, length, maxValue, minValue, docCount,
/// maxDocID, then (formats that record it) the max value count, unused
/// here.
pub fn read_skipper_entry(meta: &mut ByteSliceInput, with_max_value_count: bool) -> Result<SkipperEntry> {
    let e = SkipperEntry {
        offset: meta.read_le_i64()?,
        length: meta.read_le_i64()?,
        max_value: meta.read_le_i64()?,
        min_value: meta.read_le_i64()?,
        doc_count: meta.read_le_i32()?,
        max_doc_id: meta.read_le_i32()?,
    };
    if with_max_value_count {
        meta.read_le_i32()?;
    }
    Ok(e)
}

/// Parse .dvm: field entries until fieldNumber == -1.
pub fn read_meta(
    dvm: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FieldInfo],
) -> Result<BTreeMap<i32, DvEntry>> {
    Ok(read_meta_and_skippers(dvm, seg_id, suffix, fields)?.0)
}

/// read_meta, with the skipper entries of the fields that have a skip
/// index.
#[allow(clippy::type_complexity)]
pub fn read_meta_and_skippers(
    dvm: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FieldInfo],
) -> Result<(BTreeMap<i32, DvEntry>, BTreeMap<i32, SkipperEntry>)> {
    codec_util::check_footer(dvm)?;
    let mut meta = ByteSliceInput::new(dvm);
    let version = codec_util::check_index_header(
        &mut meta,
        META_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    let mut entries = BTreeMap::new();
    let mut skippers = BTreeMap::new();
    loop {
        let field_number = meta.read_le_i32()?;
        if field_number == -1 {
            break;
        }
        let info = fields
            .iter()
            .find(|f| f.number == field_number)
            .ok_or_else(|| CorruptIndex::msg(meta.position(), "unknown dv field number"))?;
        let dv_type = meta.read_u8()?;
        if info.doc_values_skip_index != 0 {
            // the max value count from VERSION_SKIPPER_MAX_VALUE_COUNT (2)
            skippers.insert(field_number, read_skipper_entry(&mut meta, version >= 2)?);
        }
        let entry = match dv_type {
            0 => DvEntry::Numeric(read_numeric(&mut meta)?),
            1 => DvEntry::Binary(read_binary(&mut meta)?),
            2 => DvEntry::Sorted(read_sorted(&mut meta)?),
            3 => DvEntry::SortedSet(read_sorted_set(&mut meta)?),
            4 => DvEntry::SortedNumeric(read_sorted_numeric(&mut meta)?),
            t => return Err(CorruptIndex::msg(meta.position(), format!("invalid dv type {t}"))),
        };
        entries.insert(field_number, entry);
    }
    Ok((entries, skippers))
}

/// Validate .dvd header; returns the buffer (all offsets are absolute... NOT:
/// they are relative to the data file payload? No — Lucene uses absolute file
/// offsets within .dvd).
pub fn check_data_file<'a>(
    dvd: &'a [u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
) -> Result<&'a [u8]> {
    codec_util::check_footer(dvd)?;
    let mut input = ByteSliceInput::new(dvd);
    codec_util::check_index_header(
        &mut input,
        DATA_CODEC,
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    Ok(dvd)
}

// ---------- value materialization ----------

/// Per-index numeric value reader (index = position among values, not docID).
pub struct NumericValues<'a> {
    data: &'a [u8],
    entry: &'a NumericEntry,
    // varying-bpv block cache
    vbpv_block: i64,
    vbpv_delta: i64,
    vbpv_offset: u64,
    vbpv_end: u64,
    vbpv_bpv: u8,
}

impl<'a> NumericValues<'a> {
    pub fn new(data: &'a [u8], entry: &'a NumericEntry) -> Self {
        // VaryingBPVReader reads a slice starting at valuesOffset, where its
        // first block begins; `data` here is the whole .dvd file
        Self { data, entry, vbpv_block: -1, vbpv_delta: 0, vbpv_offset: 0, vbpv_end: entry.values_offset, vbpv_bpv: 0 }
    }

    pub fn get(&mut self, index: u64) -> Result<i64> {
        let e = self.entry;
        if e.bits_per_value == 0 {
            return Ok(e.min_value);
        }
        if e.block_shift >= 0 {
            // varying bpv blocks, sequential-friendly
            let shift = e.block_shift as u32;
            let block = (index >> shift) as i64;
            if self.vbpv_block != block {
                if self.vbpv_block > block {
                    // restart from the beginning of the values slice
                    self.vbpv_block = -1;
                    self.vbpv_end = e.values_offset;
                }
                let mut input = ByteSliceInput::new(self.data);
                while self.vbpv_block != block {
                    input.seek(self.vbpv_end as usize)?;
                    let bpv = input.read_u8()?;
                    let delta = input.read_le_i64()?;
                    let offset;
                    if bpv == 0 {
                        offset = input.position() as u64;
                        self.vbpv_end = offset;
                    } else {
                        let length = input.read_le_i32()? as u64;
                        offset = input.position() as u64;
                        self.vbpv_end = offset + length;
                    }
                    self.vbpv_bpv = bpv;
                    self.vbpv_delta = delta;
                    self.vbpv_offset = offset;
                    self.vbpv_block += 1;
                }
            }
            let mask = (1u64 << e.block_shift) - 1;
            let packed = if self.vbpv_bpv == 0 {
                0
            } else {
                direct_read(self.data, self.vbpv_offset, self.vbpv_bpv, index & mask)? as i64
            };
            // Java long arithmetic: wraps
            return Ok(e.gcd.wrapping_mul(packed).wrapping_add(self.vbpv_delta));
        }
        let v = direct_read(self.data, e.values_offset, e.bits_per_value, index)? as i64;
        if let Some(table) = &e.table {
            Ok(table[v as usize])
        } else {
            Ok(v.wrapping_mul(e.gcd).wrapping_add(e.min_value))
        }
    }
}

/// The docs that carry a value: None = dense (every doc), empty vec = no docs.
pub fn docs_with_field(
    data: &[u8],
    offset: i64,
    length: i64,
    dense_rank_power: i8,
    cardinality: u64,
) -> Result<Option<Vec<i32>>> {
    match offset {
        -2 => Ok(Some(Vec::new())),
        -1 => Ok(None),
        o => Ok(Some(disi_all_docs(data, o as u64, length as u64, dense_rank_power, cardinality)?)),
    }
}

/// Enumerate the whole terms dictionary (ord -> term bytes).
pub fn all_terms(data: &[u8], e: &TermsDictEntry) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::with_capacity(e.terms_dict_size as usize);
    let mut input = ByteSliceInput::new(data);
    input.seek(e.terms_data_offset as usize)?;
    let data_end = (e.terms_data_offset + e.terms_data_length) as usize;
    let mut term: Vec<u8> = Vec::new();
    let mut block: Vec<u8> = Vec::new();
    let block_in = ByteSliceInput::new(&[]);
    let mut block_pos = 0usize; // manual cursor into `block`
    for ord in 0..e.terms_dict_size {
        if ord & ((1 << TERMS_DICT_BLOCK_LZ4_SHIFT) - 1) == 0 {
            // block start: first term uncompressed, rest LZ4 with first term as dict
            let len = input.read_vint()? as usize;
            term = input.read_bytes(len)?.to_vec();
            if (input.position() as usize) < data_end - 1 {
                let decompressed_len = input.read_vint()? as usize;
                block = vec![0u8; len + decompressed_len];
                block[..len].copy_from_slice(&term);
                crate::lz4::decompress(&mut input, decompressed_len, &mut block, len)?;
                block_pos = len;
            }
            let _ = &block_in; // silence unused in case of single-block dicts
        } else {
            let token = block[block_pos] as usize;
            block_pos += 1;
            let mut prefix_len = token & 0x0F;
            let mut suffix_len = 1 + (token >> 4);
            if prefix_len == 15 {
                let (v, np) = read_vint_at(&block, block_pos)?;
                prefix_len += v as usize;
                block_pos = np;
            }
            if suffix_len == 16 {
                let (v, np) = read_vint_at(&block, block_pos)?;
                suffix_len += v as usize;
                block_pos = np;
            }
            term.truncate(prefix_len);
            term.extend_from_slice(&block[block_pos..block_pos + suffix_len]);
            block_pos += suffix_len;
        }
        out.push(term.clone());
    }
    Ok(out)
}

fn read_vint_at(buf: &[u8], mut pos: usize) -> Result<(i32, usize)> {
    let mut b = buf[pos];
    pos += 1;
    let mut i = (b & 0x7f) as i32;
    let mut shift = 7;
    while b & 0x80 != 0 {
        b = buf[pos];
        pos += 1;
        i |= ((b & 0x7f) as i32) << shift;
        shift += 7;
    }
    Ok((i, pos))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::dv_writer::{add_numeric, DvColumn, DvOutputs, NUMERIC};

    /// Lucene90DocValuesFormat.NUMERIC_BLOCK_SHIFT
    const NUMERIC_BLOCK_SHIFT: i32 = 14;

    /// Values spread over varying-bits-per-value blocks (too many unique
    /// values for a table, a much smaller range per block) are read back
    /// sequentially and out of order (the first block starts at
    /// valuesOffset, not at the start of the .dvd file).
    #[test]
    fn varying_bpv_blocks_read_back() {
        let n = 40_000usize;
        let values: Vec<i64> = (0..n)
            .map(|i| match i >> NUMERIC_BLOCK_SHIFT {
                0 => i as i64,
                1 => 5_000_000_000_000,
                _ => -(i as i64) - 1_000_000_000_000,
            })
            .collect();
        let id = [7u8; ID_LENGTH];
        let mut out = DvOutputs::new(&id, "Lucene90_0");
        add_numeric(&mut out.meta, &mut out.data, 0, n as i32, &DvColumn::dense(&values));
        let (dvm, dvd, _) = out.finish();

        let mut meta = ByteSliceInput::new(&dvm);
        codec_util::check_index_header(&mut meta, META_CODEC, VERSION_START, VERSION_CURRENT, Some(&id), "Lucene90_0").unwrap();
        assert_eq!(meta.read_le_i32().unwrap(), 0);
        assert_eq!(meta.read_u8().unwrap(), NUMERIC);
        let entry = read_numeric(&mut meta).unwrap();
        assert_eq!(entry.block_shift, NUMERIC_BLOCK_SHIFT, "expected the multi-block encoding");
        let data = check_data_file(&dvd, &id, "Lucene90_0").unwrap();

        let mut reader = NumericValues::new(data, &entry);
        let read: Vec<i64> = (0..n as u64).map(|i| reader.get(i).unwrap()).collect();
        assert_eq!(read, values);
        for i in (0..n).rev().step_by(997) {
            assert_eq!(reader.get(i as u64).unwrap(), values[i], "value {i}");
        }
    }
}
