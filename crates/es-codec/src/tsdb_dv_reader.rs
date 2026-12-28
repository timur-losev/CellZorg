// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/AbstractTSDBDocValuesProducer.java
//     (constructor header checks, readFields, readNumeric, readBinary (tsdb_binary), readSorted, readSortedSet,
//      readSortedNumeric, readSortedOrdinal, readTermDict, getValues, the range-encoded
//      ordinals, primarySortFieldNumber)
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/TSDBDocValuesBlockReader.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es819/ES819TSDBDocValuesProducer.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es95/ES95TSDBDocValuesProducer.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es95/ES95NumericFieldReader.java
//   server/src/main/java/org/elasticsearch/index/codec/tsdb/es95/ES95OrdinalFieldReader.java
//
// Reads the TSDB doc-values files of a segment (the per-field formats
// "ES8193TSDB", its sibling "ES819TSDB" and "ES95TSDB") into whole-column
// views: the metadata entries in field order, then for one field the
// values of every document (ES819 numeric blocks decoded with
// TsdbDocValuesEncoder, ES95 ones with the pipeline their field descriptor
// names (tsdb_pipeline), ordinal blocks with TsdbDocValuesEncoder's
// ordinal layouts in both, single-ordinal and ordinal-range fields), its
// docs (IndexedDISI) and, for sorted fields, the terms.
//
// Binary entries are read by tsdb_binary. The tsid prefix partitions of
// the primary sort field are parsed (a search reading whole columns does
// not need them). Fields with a doc-values skip index have their skipper
// metadata parsed; the skip list is not needed for whole-column reads.
// JVM artifact: the producer's lazily opened slices, block caches and
// random-access iterators; a search here reads a column at once.

use std::collections::BTreeMap;

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::doc_values::{self, MonotonicMeta, TermsDictEntry};
use core_codec_lucene::field_infos::{DocValuesType, FieldInfo};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::reader::{BoxErr, ResolvedDocValues, SegmentHandle};
use core_codec_lucene::{CorruptIndex, Result};

use crate::tsdb_binary::{self, BinaryEntry};
use crate::tsdb_dv_writer::{TsdbVariant, VERSION_CURRENT};
use crate::tsdb_encoder::TsdbDocValuesEncoder;
use crate::tsdb_pipeline::{NumericBlockDecoder, PipelineDescriptor};

/// The per-field format names this reader serves (ES819TSDBDocValuesFormat
/// and ES819Version3TSDBDocValuesFormat share the producer; ES95 has its
/// own codec names).
pub const FORMAT_NAMES: [&str; 3] = ["ES819TSDB", "ES8193TSDB", "ES95TSDB"];

/// The format variant of a per-field doc-values suffix ("<format>_<n>").
fn variant_of(suffix: &str) -> TsdbVariant {
    if suffix.starts_with("ES95TSDB_") {
        TsdbVariant::Es95
    } else {
        TsdbVariant::Es819
    }
}
/// TSDBDocValuesFormatConfig.VERSION_START
const VERSION_START: i32 = 0;
/// TSDBDocValuesFormatConfig.VERSION_PREFIX_PARTITIONS
const VERSION_PREFIX_PARTITIONS: i32 = 4;
/// TSDBDocValuesFormatConfig.VERSION_SKIPPER_MAX_VALUE_COUNT
const VERSION_SKIPPER_MAX_VALUE_COUNT: i32 = 7;

const NUMERIC: u8 = 0;
const BINARY: u8 = 1;
const SORTED: u8 = 2;
const SORTED_SET: u8 = 3;
const SORTED_NUMERIC: u8 = 4;
const INDEX_SINGLE_ORDINAL: i32 = -1;
const INDEX_ORDINAL_RANGE: i32 = -2;

/// How a numeric entry stores its values.
#[derive(Debug, Clone)]
enum Layout {
    /// every value is ordinal 0
    SingleOrdinal,
    /// the first doc of each ordinal (DirectMonotonic over the values slice)
    OrdinalRange(MonotonicMeta),
    /// blocks of blockSize values, their offsets indexed by a DirectMonotonic list
    Blocks(MonotonicMeta),
}

/// AbstractTSDBDocValuesProducer.NumericEntry
#[derive(Debug, Clone)]
struct NumericEntry {
    num_values: i64,
    num_docs_with_field: i32,
    block_size: usize,
    layout: Option<Layout>,
    index_offset: u64,
    index_length: u64,
    values_offset: u64,
    values_length: u64,
    docs_with_field_offset: i64,
    docs_with_field_length: i64,
    dense_rank_power: i8,
    /// ES95 numeric entries: the pipeline their blocks were encoded with
    pipeline: Option<PipelineDescriptor>,
}

/// The per-doc address list of a multi-valued entry: (offset, length, meta).
type Addresses = Option<(u64, u64, MonotonicMeta)>;

#[derive(Debug, Clone)]
enum Entry {
    Numeric(NumericEntry),
    SortedNumeric(NumericEntry, Addresses),
    Sorted(NumericEntry, TermsDictEntry),
    SortedSetMulti(NumericEntry, Addresses, TermsDictEntry),
    Binary(BinaryEntry),
}

/// primarySortFieldNumber: the field of the first index-sort key when it
/// sorts ascending, else -1.
fn primary_sort_field_number(seg: &SegmentHandle) -> i32 {
    match seg.index_sort.first() {
        Some(sort) if !sort.reverse() => {
            seg.fields.iter().find(|f| f.name == sort.field()).map(|f| f.number).unwrap_or(-1)
        }
        _ => -1,
    }
}

fn read_entry_tail(meta: &mut ByteSliceInput, e: &mut NumericEntry) -> Result<()> {
    e.docs_with_field_offset = meta.read_le_i64()?;
    e.docs_with_field_length = meta.read_le_i64()?;
    let _jump_table_entry_count = meta.read_le_i16()?;
    e.dense_rank_power = meta.read_u8()? as i8;
    Ok(())
}

/// TSDBDocValuesBlockReader.readFieldEntry; `with_descriptor`: an ES95
/// numeric field (ES95NumericFieldReader), whose block layout carries its
/// pipeline's field descriptor (and block size)
fn read_numeric_entry(meta: &mut ByteSliceInput, numeric_block_shift: u32, with_descriptor: bool) -> Result<NumericEntry> {
    let mut e = NumericEntry {
        num_values: meta.read_le_i64()?,
        num_docs_with_field: meta.read_le_i32()?,
        block_size: 1 << numeric_block_shift,
        layout: None,
        index_offset: 0,
        index_length: 0,
        values_offset: 0,
        values_length: 0,
        docs_with_field_offset: 0,
        docs_with_field_length: 0,
        dense_rank_power: 0,
        pipeline: None,
    };
    if e.num_values > 0 {
        let index_block_shift = meta.read_le_i32()?;
        e.layout = Some(if index_block_shift == INDEX_SINGLE_ORDINAL {
            Layout::SingleOrdinal
        } else if index_block_shift == INDEX_ORDINAL_RANGE {
            let num_ords = meta.read_vint()? as u64;
            let block_shift = meta.read_u8()? as u32;
            Layout::OrdinalRange(doc_values::load_monotonic_meta(meta, num_ords + 1, block_shift)?)
        } else {
            if with_descriptor {
                let descriptor = PipelineDescriptor::read_field_descriptor(meta)?;
                e.block_size = descriptor.block_size();
                e.pipeline = Some(descriptor);
            }
            let block_shift = e.block_size.trailing_zeros();
            let blocks = 1 + ((e.num_values as u64 - 1) >> block_shift);
            Layout::Blocks(doc_values::load_monotonic_meta(meta, blocks, index_block_shift as u32)?)
        });
        e.index_offset = meta.read_le_i64()? as u64;
        e.index_length = meta.read_le_i64()? as u64;
        e.values_offset = meta.read_le_i64()? as u64;
        e.values_length = meta.read_le_i64()? as u64;
    }
    read_entry_tail(meta, &mut e)?;
    Ok(e)
}

fn read_addresses(meta: &mut ByteSliceInput, e: &NumericEntry) -> Result<Addresses> {
    if e.num_docs_with_field as i64 == e.num_values {
        return Ok(None);
    }
    let offset = meta.read_le_i64()? as u64;
    let block_shift = meta.read_vint()? as u32;
    let m = doc_values::load_monotonic_meta(meta, e.num_docs_with_field as u64 + 1, block_shift)?;
    let length = meta.read_le_i64()? as u64;
    Ok(Some((offset, length, m)))
}

/// readSorted (VERSION_PREFIX_PARTITIONS and later: terms first)
fn read_sorted(meta: &mut ByteSliceInput, version: i32, numeric_block_shift: u32, primary_sorted: bool) -> Result<Entry> {
    if version < VERSION_PREFIX_PARTITIONS {
        let ords = read_numeric_entry(meta, numeric_block_shift, false)?;
        let terms = doc_values::read_term_dict(meta)?;
        return Ok(Entry::Sorted(ords, terms));
    }
    let terms = doc_values::read_term_dict(meta)?;
    let ords = read_numeric_entry(meta, numeric_block_shift, false)?;
    if primary_sorted && meta.read_u8()? == 1 {
        // PrefixPartitionedEntry: the prefix bits, then the partitions'
        // slice of the data file (the prefixes and their first docs)
        let _partition_num_bits = meta.read_u8()?;
        let _partition_start_pointer = meta.read_le_i64()?;
        let _partition_data_length = meta.read_vlong()?;
    }
    Ok(Entry::Sorted(ords, terms))
}

/// readFields over the metadata file (the skipper entries into
/// `skippers` when given).
fn read_entries(
    dvm: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FieldInfo],
    primary_sort: i32,
    mut skippers: Option<&mut BTreeMap<i32, doc_values::SkipperEntry>>,
) -> Result<BTreeMap<i32, Entry>> {
    codec_util::check_footer(dvm)?;
    let variant = variant_of(suffix);
    let es95 = variant == TsdbVariant::Es95;
    let mut meta = ByteSliceInput::new(dvm);
    let version =
        codec_util::check_index_header(&mut meta, variant.meta_codec(), VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
    let numeric_block_shift = meta.read_u8()? as u32;
    if !(7..=9).contains(&numeric_block_shift) {
        return Err(CorruptIndex::msg(meta.position(), format!("invalid numeric block shift {numeric_block_shift}")));
    }
    let mut entries = BTreeMap::new();
    loop {
        let field_number = meta.read_le_i32()?;
        if field_number == -1 {
            break;
        }
        let info = fields
            .iter()
            .find(|f| f.number == field_number)
            .ok_or_else(|| CorruptIndex::msg(meta.position(), format!("Invalid field number: {field_number}")))?;
        let kind = meta.read_u8()?;
        if info.doc_values_skip_index != 0 {
            // readDocValueSkipperMeta (the max value count from version 7)
            let skipper = doc_values::read_skipper_entry(&mut meta, version >= VERSION_SKIPPER_MAX_VALUE_COUNT)?;
            if let Some(out) = skippers.as_deref_mut() {
                out.insert(field_number, skipper);
            }
        }
        let entry = match kind {
            NUMERIC => Entry::Numeric(read_numeric_entry(&mut meta, numeric_block_shift, es95)?),
            SORTED_NUMERIC => {
                let e = read_numeric_entry(&mut meta, numeric_block_shift, es95)?;
                let addresses = read_addresses(&mut meta, &e)?;
                Entry::SortedNumeric(e, addresses)
            }
            SORTED => read_sorted(&mut meta, version, numeric_block_shift, info.number == primary_sort)?,
            SORTED_SET => match meta.read_u8()? {
                0 => read_sorted(&mut meta, version, numeric_block_shift, info.number == primary_sort)?,
                1 => {
                    let e = read_numeric_entry(&mut meta, numeric_block_shift, false)?;
                    let addresses = read_addresses(&mut meta, &e)?;
                    let terms = doc_values::read_term_dict(&mut meta)?;
                    Entry::SortedSetMulti(e, addresses, terms)
                }
                other => return Err(CorruptIndex::msg(meta.position(), format!("Invalid multiValued flag: {other}"))),
            },
            BINARY => Entry::Binary(tsdb_binary::read_binary_entry(&mut meta, version)?),
            other => return Err(CorruptIndex::msg(meta.position(), format!("invalid type: {other}"))),
        };
        entries.insert(field_number, entry);
    }
    Ok(entries)
}

/// PackedInts.bitsRequired for a non-negative value
fn bits_required(v: i64) -> u32 {
    (64 - (v as u64).leading_zeros()).max(1)
}

/// Every value of a numeric entry in value order (getValues over all
/// indices); `max_ord` None for numbers, the ordinal count for ordinals.
fn decode_values(dvd: &[u8], e: &NumericEntry, max_ord: Option<u64>, max_doc: i32) -> Result<Vec<i64>> {
    let n = e.num_values as usize;
    let Some(layout) = &e.layout else {
        return Ok(Vec::new());
    };
    let slice = |offset: u64, length: u64| -> Result<&[u8]> {
        dvd.get(offset as usize..(offset + length) as usize)
            .ok_or_else(|| CorruptIndex::msg(offset as usize, "doc values slice out of range"))
    };
    match layout {
        Layout::SingleOrdinal => Ok(vec![0; n]),
        Layout::OrdinalRange(starts) => {
            // the value of the k-th doc with a value is the ordinal whose
            // range of docs holds it; docs come from the DISI
            let docs = docs_of(dvd, e, max_doc)?;
            let data = slice(e.values_offset, e.values_length)?;
            let num_ords = max_ord.unwrap_or(0);
            let mut out = Vec::with_capacity(n);
            let mut ord = 0u64;
            let mut next_start = doc_values::monotonic_get(starts, data, 1)?;
            for doc in docs {
                while (doc as i64) >= next_start && ord + 1 < num_ords {
                    ord += 1;
                    next_start = doc_values::monotonic_get(starts, data, ord + 1)?;
                }
                out.push(ord as i64);
            }
            Ok(out)
        }
        Layout::Blocks(index) => {
            let index_data = slice(e.index_offset, e.index_length)?;
            let values = slice(e.values_offset, e.values_length)?;
            let encoder = TsdbDocValuesEncoder::new(e.block_size);
            let pipeline = e.pipeline.as_ref().map(NumericBlockDecoder::new).transpose()?;
            let bits_per_ord = max_ord.map(|m| bits_required(m as i64 - 1));
            let blocks = 1 + (n - 1) / e.block_size;
            let mut out = Vec::with_capacity(blocks * e.block_size);
            let mut block = vec![0i64; e.block_size];
            for b in 0..blocks {
                let offset = doc_values::monotonic_get(index, index_data, b as u64)?;
                let mut input = ByteSliceInput::new(values);
                input.seek(offset as usize)?;
                match (bits_per_ord, &pipeline) {
                    (Some(bits), _) => encoder.decode_ordinals(&mut input, &mut block, bits)?,
                    (None, Some(p)) => p.decode(&mut input, &mut block, e.block_size)?,
                    (None, None) => encoder.decode(&mut input, &mut block)?,
                }
                out.extend_from_slice(&block);
            }
            out.truncate(n);
            Ok(out)
        }
    }
}

/// The docs of an entry that carry a value.
fn docs_of(dvd: &[u8], e: &NumericEntry, max_doc: i32) -> Result<Vec<i32>> {
    Ok(doc_values::docs_with_field(
        dvd,
        e.docs_with_field_offset,
        e.docs_with_field_length,
        e.dense_rank_power,
        e.num_docs_with_field as u64,
    )?
    .unwrap_or_else(|| (0..max_doc).collect()))
}

/// Spread the values over the docs: one each, or by the address list.
fn per_doc(dvd: &[u8], e: &NumericEntry, addresses: &Addresses, values: Vec<i64>, max_doc: i32) -> Result<Vec<Vec<i64>>> {
    let docs = docs_of(dvd, e, max_doc)?;
    let mut out = vec![Vec::new(); max_doc as usize];
    match addresses {
        None => {
            if docs.len() != values.len() {
                return Err(CorruptIndex::msg(0, format!("{} docs for {} values", docs.len(), values.len())));
            }
            for (doc, v) in docs.into_iter().zip(values) {
                out[doc as usize].push(v);
            }
        }
        Some((offset, length, m)) => {
            let data = dvd
                .get(*offset as usize..(*offset + *length) as usize)
                .ok_or_else(|| CorruptIndex::msg(*offset as usize, "addresses slice out of range"))?;
            for (i, doc) in docs.into_iter().enumerate() {
                let start = doc_values::monotonic_get(m, data, i as u64)? as usize;
                let end = doc_values::monotonic_get(m, data, i as u64 + 1)? as usize;
                let vs = values
                    .get(start..end)
                    .ok_or_else(|| CorruptIndex::msg(start, "value address out of range"))?;
                out[doc as usize].extend_from_slice(vs);
            }
        }
    }
    Ok(out)
}

/// A field's doc values from the segment's TSDB doc-values files.
pub fn read_field(seg: &SegmentHandle, info: &FieldInfo, suffix: &str) -> std::result::Result<ResolvedDocValues, BoxErr> {
    let dvm = seg.load(&format!("_{suffix}.dvm"))?;
    let dvd = seg.load(&format!("_{suffix}.dvd"))?;
    let primary_sort = primary_sort_field_number(seg);
    Ok(read_field_from(&dvm, &dvd, &seg.seg_id, suffix, &seg.fields, primary_sort, seg.max_doc, info)?)
}

/// read_field over the files' bytes.
#[allow(clippy::too_many_arguments)]
fn read_field_from(
    dvm: &[u8],
    dvd: &[u8],
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    fields: &[FieldInfo],
    primary_sort: i32,
    max_doc: i32,
    info: &FieldInfo,
) -> Result<ResolvedDocValues> {
    codec_util::check_footer(dvd)?;
    codec_util::check_index_header(
        &mut ByteSliceInput::new(dvd),
        variant_of(suffix).data_codec(),
        VERSION_START,
        VERSION_CURRENT,
        Some(seg_id),
        suffix,
    )?;
    let mut entries = read_entries(dvm, seg_id, suffix, fields, primary_sort, None)?;
    let Some(entry) = entries.remove(&info.number) else {
        // a field without an entry holds no values in this segment
        return Ok(match info.doc_values {
            DocValuesType::Sorted | DocValuesType::SortedSet => {
                ResolvedDocValues::Ordinals(vec![Vec::new(); max_doc as usize], Vec::new())
            }
            DocValuesType::Binary => ResolvedDocValues::Binary(vec![None; max_doc as usize]),
            _ => ResolvedDocValues::Numeric(vec![Vec::new(); max_doc as usize]),
        });
    };
    Ok(match entry {
        Entry::Numeric(e) => {
            let values = decode_values(dvd, &e, None, max_doc)?;
            ResolvedDocValues::Numeric(per_doc(dvd, &e, &None, values, max_doc)?)
        }
        Entry::SortedNumeric(e, addresses) => {
            let values = decode_values(dvd, &e, None, max_doc)?;
            ResolvedDocValues::Numeric(per_doc(dvd, &e, &addresses, values, max_doc)?)
        }
        Entry::Sorted(e, terms_entry) => {
            let terms = doc_values::all_terms(dvd, &terms_entry)?;
            let values = decode_values(dvd, &e, Some(terms.len() as u64), max_doc)?;
            let ords = per_doc(dvd, &e, &None, values, max_doc)?;
            ResolvedDocValues::Ordinals(ords.into_iter().map(|vs| vs.into_iter().map(|o| o as u64).collect()).collect(), terms)
        }
        Entry::SortedSetMulti(e, addresses, terms_entry) => {
            let terms = doc_values::all_terms(dvd, &terms_entry)?;
            let values = decode_values(dvd, &e, Some(terms.len() as u64), max_doc)?;
            let ords = per_doc(dvd, &e, &addresses, values, max_doc)?;
            ResolvedDocValues::Ordinals(ords.into_iter().map(|vs| vs.into_iter().map(|o| o as u64).collect()).collect(), terms)
        }
        // ES819 version 2 ("ES819TSDB") writes GROUPED_VINT doc offsets
        Entry::Binary(e) => {
            ResolvedDocValues::Binary(tsdb_binary::read_binary_values(dvd, &e, max_doc, suffix.starts_with("ES819TSDB_"))?)
        }
    })
}

/// Register the TSDB doc-values formats' skippers with the segment reader
/// (once per process; their values are read through crate::register_formats'
/// doc-values resolver, which asks dv_resolver).
pub fn register() {
    core_codec_lucene::reader::register_skipper_resolver(skipper_resolver);
}

/// The SkipperResolver for the TSDB doc-values formats
/// (AbstractTSDBDocValuesProducer.getSkipper): the field's skipper entry.
pub fn skipper_resolver(
    seg: &SegmentHandle,
    info: &FieldInfo,
) -> std::result::Result<Option<doc_values::SkipperEntry>, BoxErr> {
    let Some(format) = info.attributes.get("PerFieldDocValuesFormat.format") else {
        return Ok(None);
    };
    if !FORMAT_NAMES.contains(&format.as_str()) {
        return Ok(None);
    }
    let sfx = info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no dv suffix")?;
    if info.dv_gen != -1 {
        return Err("doc-values updates of the TSDB doc-values format are not supported yet".into());
    }
    let suffix = format!("{format}_{sfx}");
    let dvm = seg.load(&format!("_{suffix}.dvm"))?;
    let mut skippers = BTreeMap::new();
    read_entries(&dvm, &seg.seg_id, &suffix, &seg.fields, primary_sort_field_number(seg), Some(&mut skippers))?;
    Ok(skippers.remove(&info.number))
}

/// The DocValuesResolver for the TSDB doc-values formats: Some for a field
/// whose per-field format is one of them, None for any other.
pub fn dv_resolver(seg: &SegmentHandle, info: &FieldInfo) -> std::result::Result<Option<ResolvedDocValues>, BoxErr> {
    let Some(format) = info.attributes.get("PerFieldDocValuesFormat.format") else {
        return Ok(None);
    };
    if !FORMAT_NAMES.contains(&format.as_str()) {
        return Ok(None);
    }
    let sfx = info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no dv suffix")?;
    if info.dv_gen != -1 {
        return Err("doc-values updates of the TSDB doc-values format are not supported yet".into());
    }
    read_field(seg, info, &format!("{format}_{sfx}")).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tsdb_dv_writer::{TsdbDvOutputs, TsdbFormat, NUMERIC_BLOCK_SHIFT, NUMERIC_LARGE_BLOCK_SHIFT};
    use core_codec_lucene::dv_writer::DvColumn;
    use core_codec_lucene::field_infos::IndexOptions;

    fn field(name: &str, number: i32, dv: DocValuesType) -> FieldInfo {
        FieldInfo {
            name: name.into(),
            number,
            store_term_vector: false,
            omit_norms: true,
            store_payloads: false,
            soft_deletes: false,
            parent_field: false,
            index_options: IndexOptions::None,
            doc_values: dv,
            doc_values_skip_index: 0,
            dv_gen: -1,
            attributes: BTreeMap::new(),
            point_data_dims: 0,
            point_index_dims: 0,
            point_num_bytes: 0,
            vector_dimension: 0,
            vector_encoding: 0,
            vector_similarity: 0,
        }
    }

    fn numbers(r: ResolvedDocValues) -> Vec<Vec<i64>> {
        match r {
            ResolvedDocValues::Numeric(v) => v,
            _ => panic!("not numeric"),
        }
    }

    fn ordinals(r: ResolvedDocValues) -> (Vec<Vec<u64>>, Vec<Vec<u8>>) {
        match r {
            ResolvedDocValues::Ordinals(o, t) => (o, t),
            _ => panic!("not ordinals"),
        }
    }

    #[test]
    fn written_columns_read_back() {
        for shift in [NUMERIC_BLOCK_SHIFT, NUMERIC_LARGE_BLOCK_SHIFT] {
            let id = [3u8; ID_LENGTH];
            let suffix = "ES8193TSDB_0";
            let max_doc = 1000;
            let fields = vec![
                field("n", 0, DocValuesType::Numeric),
                field("sn", 1, DocValuesType::SortedNumeric),
                field("s", 2, DocValuesType::Sorted),
                field("ss", 3, DocValuesType::SortedSet),
                field("one", 4, DocValuesType::Sorted),
                field("empty", 5, DocValuesType::SortedNumeric),
            ];
            // sparse numeric: every third doc, timestamps
            let n_docs: Vec<i32> = (0..max_doc).filter(|d| d % 3 == 0).collect();
            let n_vals: Vec<i64> = n_docs.iter().map(|d| 1_700_000_000_000 + *d as i64 * 250).collect();
            let n = DvColumn::single(&n_docs, &n_vals);
            // dense multi-valued sorted numeric
            let mut sn = DvColumn::new();
            let mut sn_expected = vec![Vec::new(); max_doc as usize];
            for d in 0..max_doc {
                let vs: Vec<i64> = (0..(d % 4 + 1) as i64).map(|i| i * 10 - (d as i64 % 7)).collect();
                let mut sorted = vs.clone();
                sorted.sort();
                sn.push(d, &sorted);
                sn_expected[d as usize] = sorted;
            }
            // sorted: 50 terms, sparse
            let terms: Vec<Vec<u8>> = (0..50).map(|i| format!("term-{i:03}").into_bytes()).collect();
            let s_docs: Vec<i32> = (0..max_doc).filter(|d| d % 5 != 1).collect();
            let s_ords: Vec<i64> = s_docs.iter().map(|d| (*d as i64 * 7) % 50).collect();
            let s = DvColumn::single(&s_docs, &s_ords);
            // sorted set: up to 3 ordinals per doc
            let mut ss = DvColumn::new();
            for d in (0..max_doc).filter(|d| d % 2 == 0) {
                let mut os: Vec<i64> = vec![(d as i64) % 50, (d as i64 * 3) % 50, 49];
                os.sort();
                os.dedup();
                ss.push(d, &os);
            }
            let one = DvColumn::single(&[1, 2, 3], &[0, 0, 0]);

            let format = TsdbFormat::es819(shift, true);
            let mut w = TsdbDvOutputs::new(&id, suffix, max_doc, format, -1);
            w.add_numeric(0, &n);
            w.add_sorted_numeric(1, &sn);
            w.add_sorted(2, &s, &terms);
            w.add_sorted_set(3, &ss, &terms);
            w.add_sorted(4, &one, &[b"only".to_vec()]);
            let (dvm, dvd, _dvs) = w.finish();

            let read = |f: &FieldInfo| read_field_from(&dvm, &dvd, &id, suffix, &fields, -1, max_doc, f).unwrap();
            let got = numbers(read(&fields[0]));
            for d in 0..max_doc as usize {
                let expected: Vec<i64> = if d % 3 == 0 { vec![1_700_000_000_000 + d as i64 * 250] } else { vec![] };
                assert_eq!(got[d], expected, "n doc {d} shift {shift}");
            }
            assert_eq!(numbers(read(&fields[1])), sn_expected);
            let (ords, t) = ordinals(read(&fields[2]));
            assert_eq!(t, terms);
            for (d, o) in s_docs.iter().zip(&s_ords) {
                assert_eq!(ords[*d as usize], vec![*o as u64]);
            }
            let (ords, _) = ordinals(read(&fields[3]));
            for (d, vs) in ss.iter() {
                assert_eq!(ords[d as usize], vs.iter().map(|v| *v as u64).collect::<Vec<_>>());
            }
            let (ords, t) = ordinals(read(&fields[4]));
            assert_eq!(t, vec![b"only".to_vec()]);
            assert_eq!(ords[2], vec![0]);
            assert!(ords[0].is_empty());
            assert!(numbers(read(&fields[5])).iter().all(|v| v.is_empty()));
        }
    }

    #[test]
    fn ordinal_range_of_the_primary_sort_field() {
        let id = [5u8; ID_LENGTH];
        let suffix = "ES8193TSDB_0";
        let max_doc = 2048;
        let fields = vec![field("host", 0, DocValuesType::Sorted)];
        // 2 ordinals over 2048 sorted docs: 1024 docs per ordinal >= 512
        let ords: Vec<i64> = (0..max_doc).map(|d| if d < 700 { 0 } else { 1 }).collect();
        let col = DvColumn::dense(&ords);
        let terms = vec![b"a".to_vec(), b"b".to_vec()];
        let format = TsdbFormat::es819(NUMERIC_BLOCK_SHIFT, true);
        let mut w = TsdbDvOutputs::new(&id, suffix, max_doc, format, 0);
        w.add_sorted(0, &col, &terms);
        let (dvm, dvd, _) = w.finish();
        let entries = read_entries(&dvm, &id, suffix, &fields, 0, None).unwrap();
        let Some(Entry::Sorted(e, _)) = entries.get(&0) else { panic!("sorted entry") };
        assert!(matches!(e.layout, Some(Layout::OrdinalRange(_))));
        let (got, _) = ordinals(read_field_from(&dvm, &dvd, &id, suffix, &fields, 0, max_doc, &fields[0]).unwrap());
        for d in 0..max_doc as usize {
            assert_eq!(got[d], vec![ords[d] as u64]);
        }
    }

    #[test]
    fn es95_fields_round_trip_through_their_pipelines() {
        use crate::tsdb_dv_writer::{TsdbVariant, PARTITION_PREFIX_BITS};
        use crate::tsdb_pipeline::{DataType, FieldContext, MetricRole};
        use core_codec_lucene::indexing_chain::{DocValuesKind, FieldData};
        let id = [9u8; ID_LENGTH];
        let suffix = "ES95TSDB_0";
        let max_doc = 1300;
        let skipped = |mut f: FieldInfo| {
            f.doc_values_skip_index = 1;
            f
        };
        let infos = vec![
            skipped(field("_tsid", 0, DocValuesType::Sorted)),
            skipped(field("@timestamp", 1, DocValuesType::SortedNumeric)),
            field("cpu", 2, DocValuesType::SortedNumeric),
            field("bytes", 3, DocValuesType::SortedNumeric),
            field("_seq_no", 4, DocValuesType::Numeric),
        ];
        let sortable = |d: f64| {
            let bits = d.to_bits() as i64;
            bits ^ ((bits >> 63) & 0x7FFF_FFFF_FFFF_FFFF)
        };
        // 4 series of 325 docs: _tsid ascending, @timestamp descending in each
        let tsid_terms: Vec<Vec<u8>> = (0..4u8).map(|i| vec![0x24, i * 70, 7, 1, i]).collect();
        let mut tsid = FieldData::new("_tsid", 0);
        tsid.dv_kind = DocValuesKind::Sorted;
        tsid.dv_skip_index = true;
        let mut ts = FieldData::new("@timestamp", 1);
        ts.dv_kind = DocValuesKind::SortedNumeric;
        ts.dv_skip_index = true;
        let mut cpu = FieldData::new("cpu", 2);
        cpu.dv_kind = DocValuesKind::SortedNumeric;
        let mut bytes = FieldData::new("bytes", 3);
        bytes.dv_kind = DocValuesKind::SortedNumeric;
        let mut seq = FieldData::new("_seq_no", 4);
        seq.dv_kind = DocValuesKind::Numeric;
        let mut expected: Vec<[i64; 4]> = Vec::new();
        for d in 0..max_doc {
            let series = (d / 325) as usize;
            let i = (d % 325) as i64;
            let t = 1_619_568_000_000 + (325 - i) * 10_000;
            let c = sortable(((d * 37) % 1000) as f64 / 100.0);
            let b = 1_000_000 + i * 4096 + (d as i64 % 3);
            tsid.dv_terms.push((d, vec![tsid_terms[series].clone()]));
            ts.dv_numbers.push(d, &[t]);
            cpu.dv_numbers.push(d, &[c]);
            bytes.dv_numbers.push(d, &[b]);
            seq.dv_numbers.push(d, &[max_doc as i64 - d as i64]);
            expected.push([t, c, b, max_doc as i64 - d as i64]);
        }
        let format = TsdbFormat { variant: TsdbVariant::Es95, numeric_block_shift: 9, large_binary_block: true, prefix_partitions: true, random_access: false };
        let mut w = TsdbDvOutputs::new(&id, suffix, max_doc, format, 0);
        let gauge = FieldContext { data_type: Some(DataType::Double), metric_role: Some(MetricRole::Gauge), ..FieldContext::default() };
        let counter = FieldContext { data_type: Some(DataType::Long), metric_role: Some(MetricRole::Counter), ..FieldContext::default() };
        w.add_field(&seq, FieldContext::default());
        w.add_field(&tsid, FieldContext::default());
        w.add_field(&ts, FieldContext { data_type: Some(DataType::Long), metric_role: None, ..FieldContext::default() });
        w.add_field(&cpu, gauge);
        w.add_field(&bytes, counter);
        let (dvm, dvd, dvs) = w.finish();
        assert!(dvs.len() > 32, "the skip indices");
        let entries = read_entries(&dvm, &id, suffix, &infos, 0, None).unwrap();
        let pipeline = |n: i32| match entries.get(&n) {
            Some(Entry::SortedNumeric(e, _)) | Some(Entry::Numeric(e)) => e.pipeline.as_ref().unwrap().to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(pipeline(1), "PipelineDescriptor{stages=[splitDelta, delta, offset, gcd, bitPack], blockSize=512, dataType=LONG}");
        assert_eq!(pipeline(2), "PipelineDescriptor{stages=[alpDouble, delta, offset, gcd, bitPack], blockSize=512, dataType=DOUBLE}");
        assert_eq!(pipeline(3), "PipelineDescriptor{stages=[splitDelta, delta, offset, gcd, bitPack], blockSize=512, dataType=LONG}");
        assert_eq!(pipeline(4), "PipelineDescriptor{stages=[delta, offset, gcd, bitPack], blockSize=512, dataType=LONG}");
        let read = |f: &FieldInfo| read_field_from(&dvm, &dvd, &id, suffix, &infos, 0, max_doc, f).unwrap();
        for (k, info) in infos[1..].iter().enumerate() {
            let got = numbers(read(info));
            for d in 0..max_doc as usize {
                assert_eq!(got[d], vec![expected[d][k]], "{} doc {d}", info.name);
            }
        }
        let (ords, terms) = ordinals(read(&infos[0]));
        assert_eq!(terms, tsid_terms);
        assert_eq!(ords[700], vec![2]);
        // the partitions: one per 18-bit prefix (the first three terms
        // share none), starting at each series' first doc
        assert_eq!(crate::tsdb_dv_writer::partition_prefix(&tsid_terms[1]), (0x24 << 10) | (70 << 2));
        let mut expected_tail = core_codec_lucene::output::Output::new();
        expected_tail.write_vint(4);
        let prefixes: Vec<u32> = tsid_terms.iter().map(|t| crate::tsdb_dv_writer::partition_prefix(t)).collect();
        let mut last = 0;
        for p in &prefixes {
            expected_tail.write_vint(p - last);
            last = *p;
        }
        for d in [0u32, 325, 325, 325] {
            expected_tail.write_vint(d);
        }
        assert_eq!(PARTITION_PREFIX_BITS, 18);
        // in the data file, right after the _tsid entry
        assert!(dvd.windows(expected_tail.buf.len()).any(|w| w == expected_tail.buf), "the partitions");
    }
}
