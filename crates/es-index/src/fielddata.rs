// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/fielddata/plain/PagedBytesIndexFieldData.java (loadDirect, PagedBytesEstimator.filter, FrequencyFilter)
//   index/fielddata/plain/PagedBytesLeafFieldData.java (ramBytesUsed)
//   index/fielddata/plain/AbstractIndexOrdinalsFieldData.java (load: a segment without the field)
//   index/fielddata/plain/AbstractLeafOrdinalsFieldData.java (empty)
//   index/fielddata/ordinals/{OrdinalsBuilder, MultiOrdinals, SinglePackedOrdinals}.java
//   indices/fielddata/cache/IndicesFieldDataCache.java (IndexFieldCache.load, onClose, clear, clear(field),
//     the expire-after-access setting's default)
//   index/fielddata/ShardFieldData.java (onCache, onRemoval, stats)
//   index/fielddata/IndexFieldDataService.java (clear, clearField)
//
// Field data of text fields with `fielddata: true`, built by uninverting
// the inverted index of a segment: every term in order gets the next
// ordinal and every document of its postings (deleted ones too) that
// ordinal. Each segment's field data is cached per shard until the
// segment goes away (its core closes), the cache is cleared, or it sits
// unused for the cache's expiry; the shard's field data statistics follow
// the loads and the removals.
//
// The paged byte blocks and packed ordinal arrays Elasticsearch keeps on
// the heap are a JVM artifact: here the terms and each document's
// ordinals are plain vectors. Their reported size is a contract (the
// stats APIs show it): it is computed with the Lucene structures' layouts
// (core_codec_lucene::packed_ram).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_codec_lucene::packed_ram::{self, PackedKind, PackedLongValues, PagedBytes};
use core_codec_lucene::reader::SegmentHandle;
use es_data::glob::simple_match_any;

use crate::stats::{FieldDataStats, FieldDataStatsGlobalOrdinalsStats, FieldMemoryStats, JavaHashMap};

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// TextFieldMapper's fielddata_frequency_filter: the terms loaded are
/// those whose document frequency is within [min, max] (fractions of the
/// segment's documents with the field when at most 1), in segments of at
/// least `min_segment_size` such documents.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrequencyFilter {
    pub min: f64,
    pub max: f64,
    pub min_segment_size: i32,
}

impl Default for FrequencyFilter {
    /// TextFieldMapper.Defaults: FIELDDATA_MIN_FREQUENCY, FIELDDATA_MAX_FREQUENCY,
    /// FIELDDATA_MIN_SEGMENT_SIZE
    fn default() -> Self {
        FrequencyFilter { min: 0.0, max: i32::MAX as f64, min_segment_size: 0 }
    }
}

impl FrequencyFilter {
    /// PagedBytesEstimator.filter: the document frequency bounds, when the
    /// filter excludes anything in a segment of `doc_count` documents with
    /// the field.
    fn bounds(&self, doc_count: i32) -> Option<(i32, i32)> {
        if doc_count < self.min_segment_size {
            return None;
        }
        let bound = |f: f64| if f > 1.0 { f as i32 } else { (doc_count as f64 * f) as i32 };
        let (min_freq, max_freq) = (bound(self.min), bound(self.max));
        (min_freq > 1 || max_freq < doc_count).then_some((min_freq, max_freq))
    }
}

/// The field data of one segment: PagedBytesLeafFieldData (or the empty
/// AbstractLeafOrdinalsFieldData).
#[derive(Debug, Clone, Default)]
pub struct LeafOrdinals {
    /// each document's ordinals, ascending
    pub ords: Vec<Vec<u64>>,
    /// the terms, by ordinal
    pub terms: Vec<Vec<u8>>,
    /// Accountable.ramBytesUsed
    pub ram_bytes_used: i64,
}

impl LeafOrdinals {
    /// AbstractLeafOrdinalsFieldData.empty: no values, nothing used.
    pub fn empty(max_doc: usize) -> Self {
        LeafOrdinals { ords: vec![Vec::new(); max_doc], terms: Vec::new(), ram_bytes_used: 0 }
    }
}

/// PagedBytesIndexFieldData.loadDirect: the segment's terms of the field
/// in order, each with its postings.
pub fn load_direct(seg: &mut SegmentHandle, field: &str, filter: FrequencyFilter) -> Result<LeafOrdinals, BoxErr> {
    let max_doc = seg.max_doc as usize;
    let Some(data) = seg.field_data(field)? else {
        return Ok(LeafOrdinals::empty(max_doc));
    };
    let doc_count = data.doc_count as i32;
    let terms: Vec<_> = data.terms.iter().map(|(t, s)| (t.clone(), s.clone())).collect();
    let bounds = filter.bounds(doc_count);
    // PagedBytes(15), the term offsets in a monotonic COMPACT builder, the
    // ordinals in an OrdinalsBuilder
    let mut bytes = PagedBytes::new(15);
    let mut term_ord_to_bytes_offset = PackedLongValues::builder(PackedKind::Monotonic, PackedLongValues::DEFAULT_PAGE_SIZE, packed_ram::COMPACT);
    let mut builder = OrdinalsBuilder::new(max_doc);
    let mut loaded = Vec::new();
    for (term, state) in terms {
        if let Some((min_freq, max_freq)) = bounds {
            if state.doc_freq < min_freq || state.doc_freq > max_freq {
                continue;
            }
        }
        let ord = builder.next_ordinal();
        term_ord_to_bytes_offset.add(bytes.copy_using_length_prefix(term.len())?);
        for (doc, _) in seg.postings(field, &state)? {
            builder.add_doc(doc as usize, ord);
        }
        loaded.push(term);
    }
    let bytes_ram = bytes.freeze_ram_bytes_used(true);
    let ordinals_ram = builder.ordinals_ram_bytes_used();
    Ok(LeafOrdinals {
        ram_bytes_used: ordinals_ram + bytes_ram + term_ord_to_bytes_offset.build_ram_bytes_used(),
        ords: builder.ords,
        terms: loaded,
    })
}

/// OrdinalsBuilder: each document's ordinals as they are added (in term
/// order, so ascending), with the counts build() decides on.
struct OrdinalsBuilder {
    ords: Vec<Vec<u64>>,
    current_ord: i64,
    num_docs_with_value: i32,
    num_multi_valued_docs: i32,
}

impl OrdinalsBuilder {
    /// The page of MultiOrdinals' offsets.
    const OFFSETS_PAGE_SIZE: usize = 1024;

    fn new(max_doc: usize) -> Self {
        OrdinalsBuilder { ords: vec![Vec::new(); max_doc], current_ord: -1, num_docs_with_value: 0, num_multi_valued_docs: 0 }
    }

    fn next_ordinal(&mut self) -> u64 {
        self.current_ord += 1;
        self.current_ord as u64
    }

    fn add_doc(&mut self, doc: usize, ord: u64) {
        let doc_ords = &mut self.ords[doc];
        doc_ords.push(ord);
        match doc_ords.len() {
            1 => self.num_docs_with_value += 1,
            2 => self.num_multi_valued_docs += 1,
            _ => {}
        }
    }

    fn value_count(&self) -> i64 {
        self.current_ord + 1
    }

    /// build().ramBytesUsed(): MultiOrdinals when a document has several
    /// values or when they would take significantly less memory, else
    /// SinglePackedOrdinals; both with PackedInts.DEFAULT.
    fn ordinals_ram_bytes_used(&self) -> i64 {
        let ratio = packed_ram::DEFAULT;
        let max_doc = self.ords.len();
        if self.num_multi_valued_docs > 0
            || significantly_smaller_than_single_packed_ordinals(max_doc as i32, self.num_docs_with_value, self.value_count(), ratio)
        {
            // MultiOrdinals: the end offsets (monotonic) and the ordinals
            let mut end_offsets = PackedLongValues::builder(PackedKind::Monotonic, Self::OFFSETS_PAGE_SIZE, ratio);
            let mut ords = PackedLongValues::builder(PackedKind::Packed, Self::OFFSETS_PAGE_SIZE, ratio);
            let mut last_end_offset = 0i64;
            for doc_ords in &self.ords {
                last_end_offset += doc_ords.len() as i64;
                end_offsets.add(last_end_offset);
                for &o in doc_ords {
                    ords.add(o as i64);
                }
            }
            end_offsets.build_ram_bytes_used() + ords.build_ram_bytes_used()
        } else {
            // SinglePackedOrdinals: a reference and each document's first
            // ordinal plus one (0 for none)
            let bits = packed_ram::bits_required(self.value_count() as u64);
            packed_ram::NUM_BYTES_OBJECT_REF + packed_ram::mutable_ram_bytes_used(max_doc, bits, ratio)
        }
    }
}

/// MultiOrdinals.significantlySmallerThanSinglePackedOrdinals: the worst
/// case of the offsets' bits against a single ordinal per document.
fn significantly_smaller_than_single_packed_ordinals(max_doc: i32, num_docs_with_value: i32, num_ords: i64, ratio: f32) -> bool {
    let bits_per_ord = packed_ram::fastest_bits_per_value(packed_ram::bits_required(num_ords as u64), ratio);
    let avg_values_per_doc = num_docs_with_value as f32 / max_doc as f32;
    let max_delta = (OrdinalsBuilder::OFFSETS_PAGE_SIZE as f32 * (1.0 - avg_values_per_doc) * avg_values_per_doc).ceil() as i32;
    // +1 because of the sign
    let bits_per_offset = packed_ram::fastest_bits_per_value(packed_ram::bits_required(max_delta as u64) + 1, ratio);
    let expected_multi = num_docs_with_value as i64 * bits_per_ord as i64 + max_doc as i64 * bits_per_offset as i64;
    let expected_single = max_doc as i64 * bits_per_ord as i64;
    (expected_multi as f32) < 0.8f32 * expected_single as f32
}

// ------------------------------------------------------------------ the cache

/// indices.fielddata.cache.expire's default: an entry unused for an hour
/// is evicted.
const EXPIRE_AFTER_ACCESS: Duration = Duration::from_secs(3600);

/// The field data cache of one shard (IndicesFieldDataCache's entries of
/// the shard, keyed by segment and field) and its listener's counters
/// (ShardFieldData).
#[derive(Debug, Default)]
pub struct FieldDataCache {
    state: Mutex<CacheState>,
}

#[derive(Debug, Default)]
struct CacheState {
    entries: Vec<CacheEntry>,
    total: i64,
    evictions: i64,
    /// perFieldTotals: created on a field's first load, kept after removals
    per_field: JavaHashMap<i64>,
}

#[derive(Debug)]
struct CacheEntry {
    segment: String,
    field: String,
    data: Arc<LeafOrdinals>,
    last_access: Instant,
}

impl CacheState {
    /// ShardFieldData.onRemoval
    fn on_removal(&mut self, entry: &CacheEntry, evicted: bool) {
        if evicted {
            self.evictions += 1;
        }
        self.total -= entry.data.ram_bytes_used;
        if let Some(v) = self.per_field.get_mut(&entry.field) {
            *v -= entry.data.ram_bytes_used;
        }
    }

    /// Remove the entries `drop` selects, as invalidated or evicted.
    fn remove_where(&mut self, evicted: bool, mut drop: impl FnMut(&CacheEntry) -> bool) {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.entries).into_iter().partition(|e| drop(e));
        self.entries = kept;
        for e in &gone {
            self.on_removal(e, evicted);
        }
    }
}

impl FieldDataCache {
    /// AbstractIndexOrdinalsFieldData.load through IndexFieldCache.load: a
    /// segment without the field gets empty field data, not cached; else
    /// the cached field data of the segment, loaded on its first use.
    pub fn load(&self, seg: &mut SegmentHandle, field: &str, filter: FrequencyFilter) -> Result<Arc<LeafOrdinals>, BoxErr> {
        if seg.field(field).is_none() {
            return Ok(Arc::new(LeafOrdinals::empty(seg.max_doc as usize)));
        }
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        // Cache: entries past their expiry are evicted on access
        state.remove_where(true, |e| now.duration_since(e.last_access) >= EXPIRE_AFTER_ACCESS);
        if let Some(e) = state.entries.iter_mut().find(|e| e.segment == seg.seg_name && e.field == field) {
            e.last_access = now;
            return Ok(e.data.clone());
        }
        let data = Arc::new(load_direct(seg, field, filter)?);
        // ShardFieldData.onCache
        state.total += data.ram_bytes_used;
        state.per_field.merge(field, data.ram_bytes_used, i64::wrapping_add);
        state.entries.push(CacheEntry { segment: seg.seg_name.clone(), field: field.to_string(), data: data.clone(), last_access: now });
        Ok(data)
    }

    /// IndexFieldCache.onClose: the entries of segments no longer open.
    pub fn retain_segments(&self, open: &HashSet<String>) {
        self.state.lock().unwrap().remove_where(false, |e| !open.contains(&e.segment));
    }

    /// IndexFieldDataService.clear: every entry invalidated.
    pub fn clear(&self) {
        self.state.lock().unwrap().remove_where(false, |_| true);
    }

    /// IndexFieldDataService.clearField: the entries of one field.
    pub fn clear_field(&self, field: &str) {
        self.state.lock().unwrap().remove_where(false, |e| e.field == field);
    }

    /// ShardFieldData.stats: the totals, and the fields matching the
    /// requested patterns (a HashMap) when some were named.
    pub fn stats(&self, fields: &[String]) -> FieldDataStats {
        let state = self.state.lock().unwrap();
        let fields = (!fields.is_empty()).then(|| {
            let mut totals: JavaHashMap<i64> = JavaHashMap::new();
            for (name, value) in state.per_field.iter() {
                if simple_match_any(fields, name) {
                    totals.put(name, *value);
                }
            }
            FieldMemoryStats { stats: totals }
        });
        FieldDataStats {
            memory_size: state.total,
            evictions: state.evictions,
            fields,
            global_ordinals_stats: FieldDataStatsGlobalOrdinalsStats::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_filter_bounds() {
        assert_eq!(FrequencyFilter::default().bounds(10), None);
        let f = FrequencyFilter { min: 0.2, max: 0.5, min_segment_size: 0 };
        assert_eq!(f.bounds(10), Some((2, 5)));
        let f = FrequencyFilter { min: 2.0, max: 1000.0, min_segment_size: 0 };
        assert_eq!(f.bounds(10), Some((2, 1000)));
        let f = FrequencyFilter { min: 0.2, max: 0.5, min_segment_size: 11 };
        assert_eq!(f.bounds(10), None);
    }

    #[test]
    fn ordinals_layouts() {
        // two documents with one value each: SinglePackedOrdinals of 2
        // values in 8 bits
        let mut b = OrdinalsBuilder::new(2);
        let o = b.next_ordinal();
        b.add_doc(0, o);
        let o = b.next_ordinal();
        b.add_doc(1, o);
        assert_eq!(b.ordinals_ram_bytes_used(), 4 + 40 + 24);
        // a multi-valued document: MultiOrdinals
        b.add_doc(0, o);
        let multi = b.ordinals_ram_bytes_used();
        // offsets 2, 3: a monotonic page; ordinals 0, 1, 1: a packed page
        assert_eq!(multi, (48 + 24 + 16 + 24 + 24) + (40 + 24 + 40 + 24));
        // sparse values favour MultiOrdinals
        assert!(significantly_smaller_than_single_packed_ordinals(10000, 10, 10, packed_ram::DEFAULT));
        assert!(!significantly_smaller_than_single_packed_ordinals(2, 2, 2, packed_ram::DEFAULT));
    }
}
