// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/ES94BloomFilterDocValuesFormat.java
//     (Writer: addBinaryField, addToBloomFilter, merge, mergeOptimized, orRegion, close;
//      BitSetBuffer; BloomFilterMetadata; Reader; BloomFilterFieldReader.mayContainValue;
//      bloomFilterSizeInBytesForNewSegment, bloomFilterSizeInBytesForMergedSegment,
//      closestPowerOfTwoBloomFilterSizeInBytes)
//   server/src/main/java/org/elasticsearch/index/codec/bloomfilter/BloomFilterHashFunctions.java
//     (MurmurHash3.hash64, shared with bloom_filter.rs)
//
// ES94BloomFilterDocValuesFormat: the doc-values format a time_series
// index's synthetic _id field gets. It keeps no values: the binary values
// added for the field (the synthetic ids) only set bits of one bloom filter
// per segment, read back to skip segments that cannot hold an id. Files:
// .sfbfm (meta: the filter's offset, size in bits and hash count) and .sfbf
// (the filter's bytes), each with an index header and a footer.
//
// JVM artifact: BigArrays pages and the page-sized scratch buffers of the
// merge exist to keep large filters off the Java heap; the filter is one
// byte vector here, and the merge ORs whole regions.

use core_codec_lucene::codec_util::{self, ID_LENGTH};
use core_codec_lucene::input::ByteSliceInput;
use core_codec_lucene::output::Output;
use core_codec_lucene::{CorruptIndex, Result};

use crate::bloom_filter::murmur3_hash64;

pub const FORMAT_NAME: &str = "ES94BloomFilterDocValuesFormat";
/// STORED_FIELDS_BLOOM_FILTER_EXTENSION
pub const DATA_EXTENSION: &str = "sfbf";
/// STORED_FIELDS_METADATA_BLOOM_FILTER_EXTENSION
pub const META_EXTENSION: &str = "sfbfm";
pub const VERSION_START: i32 = 0;
pub const VERSION_CURRENT: i32 = 1;
const PRIMES: [i32; 11] = [2, 5, 11, 17, 23, 29, 41, 47, 53, 59, 71];

/// The format's sizing parameters (the defaults, or the index's
/// index.mapping.synthetic_id.bloom_filter.* settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomParams {
    pub num_hash_functions: usize,
    pub small_segment_max_docs: i64,
    pub large_segment_min_docs: i64,
    pub high_bits_per_doc: f64,
    pub low_bits_per_doc: f64,
    pub max_size_in_bytes: i64,
    /// the fold/expand merge of the inputs' filters
    pub optimized_merge: bool,
}

impl Default for BloomParams {
    fn default() -> Self {
        BloomParams {
            num_hash_functions: 4,
            small_segment_max_docs: 160_000,
            large_segment_min_docs: 320_000,
            high_bits_per_doc: 128.0,
            low_bits_per_doc: 24.0,
            max_size_in_bytes: 8 * 1024 * 1024,
            optimized_merge: true,
        }
    }
}

impl BloomParams {
    /// bloomFilterSizeInBytesForNewSegment: bits per document by the
    /// segment's size (high up to the small-segment bound, low from the
    /// large-segment bound, tapering linearly between), bounded and rounded
    /// up to a power of two.
    pub fn size_for_new_segment(&self, num_docs: i64) -> Result<usize> {
        let bits_per_doc = if num_docs <= self.small_segment_max_docs {
            self.high_bits_per_doc
        } else if num_docs >= self.large_segment_min_docs {
            self.low_bits_per_doc
        } else {
            let taper = (num_docs - self.small_segment_max_docs) as f64
                / (self.large_segment_min_docs - self.small_segment_max_docs) as f64;
            self.high_bits_per_doc + taper * (self.low_bits_per_doc - self.high_bits_per_doc)
        };
        // (long) (numDocs * bitsPerDoc) / Byte.SIZE
        let size = 1.max(((num_docs as f64 * bits_per_doc) as i64) / 8);
        self.bound_and_round(size)
    }

    /// bloomFilterSizeInBytesForMergedSegment: the largest input's size.
    pub fn size_for_merged_segment(&self, sizes: &[usize]) -> Result<usize> {
        let max = sizes.iter().copied().max().expect("at least one segment size");
        self.bound_and_round(max as i64)
    }

    fn bound_and_round(&self, ideal: i64) -> Result<usize> {
        closest_power_of_two(self.max_size_in_bytes.min(ideal))
    }
}

/// closestPowerOfTwoBloomFilterSizeInBytes: rounded up to a power of two,
/// at most MAX_BLOOM_FILTER_SIZE (8mb).
fn closest_power_of_two(size: i64) -> Result<usize> {
    let size = size as i32;
    let highest = if size <= 0 { 0 } else { 1i32 << (31 - size.leading_zeros()) };
    let mut rounded = highest as i64;
    if rounded < size as i64 {
        rounded <<= 1;
    }
    if rounded > 8 * 1024 * 1024 {
        return Err(CorruptIndex::msg(0, format!("bloom filter size [{size}b] is too large; must be 8mb or less")));
    }
    Ok(rounded as usize)
}

/// The bit positions of a value (output splitting of one 64-bit hash, then
/// Kirsch-Mitzenmacher with prime multipliers), for a filter of
/// `size_in_bits` (a power of two).
fn bit_positions(value: &[u8], num_hash_functions: usize, size_in_bits: usize) -> impl Iterator<Item = usize> {
    let hash64 = murmur3_hash64(value) as i64;
    let upper = (hash64 >> 32) as i32;
    let lower = hash64 as i32;
    (0..num_hash_functions).map(move |i| {
        let hash = lower.wrapping_add(PRIMES[i].wrapping_mul(upper)) & 0x7FFF_FFFF;
        (hash as usize) & (size_in_bits - 1)
    })
}

/// A segment's bloom filter being built (BitSetBuffer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BloomBits {
    pub bytes: Vec<u8>,
}

impl BloomBits {
    pub fn new(size_in_bytes: usize) -> BloomBits {
        assert!(size_in_bytes.is_power_of_two(), "a power of two size");
        BloomBits { bytes: vec![0; size_in_bytes] }
    }

    /// addToBloomFilter
    pub fn add(&mut self, value: &[u8], num_hash_functions: usize) {
        let bits = self.bytes.len() * 8;
        for pos in bit_positions(value, num_hash_functions, bits) {
            self.bytes[pos >> 3] |= 1 << (pos & 7);
        }
    }

    /// mergeOptimized: the inputs' filters ORed into one of the largest
    /// input's size, a larger input folded onto it, a smaller one repeated
    /// across it (for powers of two, hash mod target mod source = hash mod
    /// source, so no bit an input set is lost).
    pub fn merge(params: &BloomParams, inputs: &[&[u8]]) -> Result<BloomBits> {
        let sizes: Vec<usize> = inputs.iter().map(|b| b.len()).collect();
        let mut out = BloomBits::new(params.size_for_merged_segment(&sizes)?);
        let target = out.bytes.len();
        for input in inputs {
            if input.len() >= target {
                for chunk in input.chunks(target) {
                    or_into(&mut out.bytes, chunk);
                }
            } else {
                for slot in out.bytes.chunks_mut(input.len()) {
                    or_into(slot, input);
                }
            }
        }
        Ok(out)
    }
}

fn or_into(target: &mut [u8], source: &[u8]) {
    for (t, s) in target.iter_mut().zip(source) {
        *t |= s;
    }
}

/// Writer.close: the .sfbfm and .sfbf files of a segment, the filter
/// absent when the segment has no such field (both files are still
/// written, the metadata naming a filter of 0 bits at the data's end).
pub fn write_files(
    seg_id: &[u8; ID_LENGTH],
    suffix: &str,
    bits: Option<&BloomBits>,
    num_hash_functions: usize,
) -> (Vec<u8>, Vec<u8>) {
    let mut meta = Output::new();
    meta.write_index_header(FORMAT_NAME, VERSION_CURRENT, seg_id, suffix);
    let mut data = Output::new();
    data.write_index_header(FORMAT_NAME, VERSION_CURRENT, seg_id, suffix);
    let offset = data.len();
    if let Some(b) = bits {
        data.write_bytes(&b.bytes);
    }
    data.write_footer();
    // BloomFilterMetadata.writeTo
    meta.write_vlong(offset);
    meta.write_vint(bits.map_or(0, |b| b.bytes.len() as u32 * 8));
    meta.write_vint(num_hash_functions as u32);
    meta.write_footer();
    (meta.buf, data.buf)
}

/// Reader.getBinary for the doc-values resolver: the field's
/// BinaryDocValues is the filter (BloomFilterFieldReader), which iterates
/// no document, so a reader of the field's values finds none.
pub fn dv_resolver(
    seg: &core_codec_lucene::reader::SegmentHandle,
    info: &core_codec_lucene::field_infos::FieldInfo,
) -> std::result::Result<Option<core_codec_lucene::reader::ResolvedDocValues>, core_codec_lucene::reader::BoxErr> {
    if info.attributes.get("PerFieldDocValuesFormat.format").map(String::as_str) != Some(FORMAT_NAME) {
        return Ok(None);
    }
    if info.dv_gen != -1 {
        return Err(format!("doc-values updates of field [{}] of format {FORMAT_NAME} are not supported yet", info.name).into());
    }
    Ok(Some(core_codec_lucene::reader::ResolvedDocValues::Binary(vec![None; seg.max_doc as usize])))
}

/// The state ES94BloomFilterDocValuesFormat.Writer.merge reads from an input
/// (BloomFilterReaders): the filter's bitset when Reader.getBinary returns
/// a BloomFilterFieldReader, None for a field of another format and for a
/// VERSION_START filter of zeroes only (an AlwaysMatchingBloomFilter, with
/// which the merge rebuilds the filter from the _id terms instead).
/// checkIntegrity: the footers are verified as the files are read.
pub fn dv_merge_state(
    seg: &core_codec_lucene::reader::SegmentHandle,
    info: &core_codec_lucene::field_infos::FieldInfo,
) -> std::result::Result<Option<Vec<u8>>, core_codec_lucene::reader::BoxErr> {
    if info.attributes.get("PerFieldDocValuesFormat.format").map(String::as_str) != Some(FORMAT_NAME) {
        return Ok(None);
    }
    let suffix = format!(
        "{FORMAT_NAME}_{}",
        info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no doc-values format suffix")?
    );
    let meta = seg.load(&format!("_{suffix}.{META_EXTENSION}"))?;
    let data = seg.load(&format!("_{suffix}.{DATA_EXTENSION}"))?;
    let reader = BloomReader::read(&meta, &data, &seg.seg_id, &suffix)?;
    Ok((!reader.always_matches && !reader.bytes.is_empty()).then_some(reader.bytes))
}

/// BloomFilter.sizeInBytes of a field's binary doc values: the filter's
/// bitset size (BloomFilterFieldReader, and AlwaysMatchingBloomFilter with
/// the size its metadata records), None for a field of another format.
pub fn filter_size_in_bytes(
    seg: &core_codec_lucene::reader::SegmentHandle,
    info: &core_codec_lucene::field_infos::FieldInfo,
) -> std::result::Result<Option<u64>, core_codec_lucene::reader::BoxErr> {
    if info.attributes.get("PerFieldDocValuesFormat.format").map(String::as_str) != Some(FORMAT_NAME) {
        return Ok(None);
    }
    let suffix = format!(
        "{FORMAT_NAME}_{}",
        info.attributes.get("PerFieldDocValuesFormat.suffix").ok_or("no doc-values format suffix")?
    );
    let meta = seg.load(&format!("_{suffix}.{META_EXTENSION}"))?;
    let data = seg.load(&format!("_{suffix}.{DATA_EXTENSION}"))?;
    Ok(Some(BloomReader::read(&meta, &data, &seg.seg_id, &suffix)?.bytes.len() as u64))
}

/// The merged filter (Writer.merge): mergeOptimized over the inputs'
/// filters when every input offers one, None when one does not (the merge
/// would rebuild the filter from the merged _id terms: not ported).
pub fn merged_bits(params: &BloomParams, states: Option<&[Option<Vec<u8>>]>) -> Option<Result<BloomBits>> {
    let states = states?;
    let inputs: Option<Vec<&[u8]>> = states.iter().map(|s| s.as_deref()).collect();
    let inputs = inputs?;
    (!inputs.is_empty()).then(|| BloomBits::merge(params, &inputs))
}

/// A segment's filter as Reader and BloomFilterFieldReader read it.
#[derive(Clone, Debug)]
pub struct BloomReader {
    pub bytes: Vec<u8>,
    pub num_hash_functions: usize,
    /// a VERSION_START filter of zeroes only (written by a bug) matches
    /// every value
    pub always_matches: bool,
}

impl BloomReader {
    pub fn read(meta: &[u8], data: &[u8], seg_id: &[u8; ID_LENGTH], suffix: &str) -> Result<BloomReader> {
        let mut m = ByteSliceInput::new(meta);
        let meta_version = codec_util::check_index_header(&mut m, FORMAT_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
        let offset = m.read_vlong()? as usize;
        let size_in_bits = m.read_vint()? as usize;
        let num_hash_functions = m.read_vint()? as usize;
        codec_util::check_footer(meta)?;
        let mut d = ByteSliceInput::new(data);
        let data_version = codec_util::check_index_header(&mut d, FORMAT_NAME, VERSION_START, VERSION_CURRENT, Some(seg_id), suffix)?;
        if meta_version != data_version {
            return Err(CorruptIndex::msg(
                d.position(),
                format!("Format versions mismatch: meta={meta_version}, data={data_version}"),
            ));
        }
        codec_util::check_footer(data)?;
        let bytes = data
            .get(offset..offset + size_in_bits / 8)
            .ok_or_else(|| CorruptIndex::msg(offset, "bloom filter past the end of the data"))?
            .to_vec();
        let always_matches = data_version == VERSION_START && bytes.iter().all(|b| *b == 0);
        Ok(BloomReader { bytes, num_hash_functions, always_matches })
    }

    /// mayContainValue
    pub fn may_contain(&self, value: &[u8]) -> bool {
        if self.always_matches || self.bytes.is_empty() {
            return self.always_matches;
        }
        let bits = self.bytes.len() * 8;
        bit_positions(value, self.num_hash_functions, bits).all(|pos| self.bytes[pos >> 3] & (1 << (pos & 7)) != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_segment_size() {
        let p = BloomParams::default();
        // 1 doc: 128 bits = 16 bytes
        assert_eq!(p.size_for_new_segment(1).unwrap(), 16);
        // 3 docs: 48 bytes, rounded up to 64
        assert_eq!(p.size_for_new_segment(3).unwrap(), 64);
        // the taper and the 8mb cap
        assert_eq!(p.size_for_new_segment(240_000).unwrap(), 4 * 1024 * 1024);
        assert_eq!(p.size_for_new_segment(10_000_000).unwrap(), 8 * 1024 * 1024);
        assert_eq!(p.size_for_merged_segment(&[16, 64, 32]).unwrap(), 64);
    }

    #[test]
    fn a_merge_folds_only_when_every_input_has_a_filter() {
        let p = BloomParams::default();
        let mut a = BloomBits::new(16);
        a.add(b"x", 4);
        let b = BloomBits::new(64);
        let states = vec![Some(a.bytes.clone()), Some(b.bytes.clone())];
        let merged = merged_bits(&p, Some(&states)).unwrap().unwrap();
        // the largest input's size, the smaller filter repeated across it
        assert_eq!(merged.bytes.len(), 64);
        assert!(merged.bytes.chunks(16).all(|c| c == a.bytes.as_slice()));
        // an input without a filter (or no merge state at all): the filter
        // would be rebuilt from the _id terms, which is not ported
        assert!(merged_bits(&p, Some(&[Some(a.bytes.clone()), None])).is_none());
        assert!(merged_bits(&p, None).is_none());
    }

    #[test]
    fn values_added_are_found_and_survive_merges() {
        let p = BloomParams::default();
        let ids: Vec<Vec<u8>> = (0..50u32).map(|i| format!("id-{i}").into_bytes()).collect();
        let mut small = BloomBits::new(16);
        let mut large = BloomBits::new(1024);
        for (i, id) in ids.iter().enumerate() {
            if i % 2 == 0 { small.add(id, 4) } else { large.add(id, 4) }
        }
        let merged = BloomBits::merge(&p, &[&small.bytes, &large.bytes]).unwrap();
        assert_eq!(merged.bytes.len(), 1024);
        let id = [7u8; ID_LENGTH];
        let (meta, data) = write_files(&id, "", Some(&merged), 4);
        let reader = BloomReader::read(&meta, &data, &id, "").unwrap();
        assert!(ids.iter().all(|v| reader.may_contain(v)));
        let misses = (0..1000u32).filter(|i| reader.may_contain(format!("other-{i}").as_bytes())).count();
        assert!(misses < 200, "{misses} false positives");
        // folding a larger filter keeps its values
        let folded = BloomBits::merge(&BloomParams { max_size_in_bytes: 16, ..p }, &[&large.bytes]).unwrap();
        let r = BloomReader { bytes: folded.bytes, num_hash_functions: 4, always_matches: false };
        assert!(ids.iter().skip(1).step_by(2).all(|v| r.may_contain(v)));
    }
}
