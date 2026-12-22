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
//   index/fielddata/plain/AbstractIndexOrdinalsFieldData.java (loadGlobal, loadGlobalInternal)
//   index/fielddata/ordinals/GlobalOrdinalsBuilder.java (build: the ordinal map, its size and build time)
//   index/fielddata/ordinals/GlobalOrdinalsIndexFieldData.java (ramBytesUsed, getValueCount)
//   index/fielddata/plain/PagedBytesIndexFieldData.java (PagedBytesEstimator),
//   index/fielddata/RamAccountingTermsEnum.java, indices/IndicesService.java (the
//     field data cache's removal listener): the fielddata circuit breaker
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

use std::any::Any;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use core_codec_lucene::ordinal_map;
use core_codec_lucene::packed_ram::{self, PackedKind, PackedLongValues, PagedBytes};
use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use es_data::glob::simple_match_any;

use crate::stats::{
    FieldDataStats, FieldDataStatsGlobalOrdinalFieldStats, FieldDataStatsGlobalOrdinalsStats, FieldMemoryStats, JavaHashMap,
    SharedFieldOrdinalStats,
};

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
/// in order, each with its postings. Field data loaded outside a cache (a
/// read-only index, which keeps none) is not counted on the fielddata
/// breaker: nothing would release it.
pub fn load_direct(seg: &mut SegmentHandle, field: &str, filter: FrequencyFilter) -> Result<LeafOrdinals, BoxErr> {
    load_direct_counted(seg, field, filter, false)
}

/// RamAccountingTermsEnum.FLUSH_BUFFER_SIZE: the estimates are reserved
/// every 5 MB
const FLUSH_BUFFER_SIZE: i64 = 1024 * 1024 * 5;

/// PagedBytesEstimator.bytesPerValue: the term's length plus 64 bytes of
/// overhead, over a 1.5 compression, plus one
fn bytes_per_value(term: &[u8]) -> i64 {
    let bytes = term.len() as i64 + 64;
    (bytes as f64 / 1.5) as i64 + 1
}

/// loadDirect through a PagedBytesEstimator when `counted`: each loaded
/// term's estimate is reserved on the fielddata breaker (every 5 MB and
/// at the end, labelled with the field), which may refuse it; once loaded
/// the reservation becomes the field data's size (afterLoad), and a
/// failed load gives it back.
fn load_direct_counted(seg: &mut SegmentHandle, field: &str, filter: FrequencyFilter, counted: bool) -> Result<LeafOrdinals, BoxErr> {
    let breakers = crate::breaker::service();
    let mut estimated = 0i64;
    let result = load_direct_inner(seg, field, filter, &mut |bytes| {
        if counted {
            breakers.add_estimate_bytes_and_maybe_break(crate::breaker::FIELDDATA, bytes, field)?;
            estimated += bytes;
        }
        Ok(())
    });
    if counted {
        let actual = result.as_ref().map_or(0, |d| d.ram_bytes_used);
        breakers.add_without_breaking(crate::breaker::FIELDDATA, -(estimated - actual));
    }
    result
}

fn load_direct_inner(
    seg: &mut SegmentHandle,
    field: &str,
    filter: FrequencyFilter,
    reserve: &mut dyn FnMut(i64) -> Result<(), crate::errors::EsException>,
) -> Result<LeafOrdinals, BoxErr> {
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
    let mut flush_buffer = 0i64;
    for (term, state) in terms {
        if let Some((min_freq, max_freq)) = bounds {
            if state.doc_freq < min_freq || state.doc_freq > max_freq {
                continue;
            }
        }
        // RamAccountingTermsEnum.next over the filtered terms
        flush_buffer += bytes_per_value(&term);
        if flush_buffer >= FLUSH_BUFFER_SIZE {
            reserve(std::mem::take(&mut flush_buffer))?;
        }
        let ord = builder.next_ordinal();
        term_ord_to_bytes_offset.add(bytes.copy_using_length_prefix(term.len())?);
        for (doc, _) in seg.postings(field, &state)? {
            builder.add_doc(doc as usize, ord);
        }
        loaded.push(term);
    }
    // the end of the terms: the rest of the estimate
    if flush_buffer != 0 {
        reserve(flush_buffer)?;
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
    /// buildTime: the build times of all global ordinals cached, in millis
    global_build_time: i64,
    /// perFieldGlobalOrdinalStats: per field, the build times summed and
    /// the largest value count
    per_field_global: JavaHashMap<FieldDataStatsGlobalOrdinalFieldStats>,
}

/// What a cache entry is the field data of (IndicesFieldDataCache.Key's
/// reader key): a segment's core, or a whole reader for global ordinals.
#[derive(Debug)]
enum EntryKey {
    Segment(String),
    Reader(Weak<dyn Any + Send + Sync>),
}

#[derive(Debug)]
struct CacheEntry {
    key: EntryKey,
    field: String,
    /// the segment's field data; none for global ordinals, whose ordinal
    /// map is not kept (only what the statistics show of it)
    data: Option<Arc<LeafOrdinals>>,
    ram_bytes_used: i64,
    last_access: Instant,
}

impl CacheEntry {
    fn is_segment(&self, name: &str) -> bool {
        matches!(&self.key, EntryKey::Segment(s) if s == name)
    }

    fn is_reader(&self, key: &Arc<dyn Any + Send + Sync>) -> bool {
        matches!(&self.key, EntryKey::Reader(w) if std::ptr::addr_eq(w.as_ptr(), Arc::as_ptr(key)))
    }
}

/// What loading global ordinals needs to know of a reader up front: its
/// cache key (the view it was opened on; none for a reader not over a
/// view, a static index, which supports no caching), its leaf count, and
/// whether any leaf has the field.
pub struct GlobalSource {
    key: Option<Arc<dyn Any + Send + Sync>>,
    leaves: usize,
    has_field: bool,
}

impl GlobalSource {
    pub fn of(reader: &IndexReader, field: &str) -> GlobalSource {
        GlobalSource {
            key: reader.keep_alive.clone(),
            leaves: reader.leaves.len(),
            has_field: reader.leaves.iter().any(|l| l.seg.field(field).is_some()),
        }
    }
}

impl CacheState {
    /// ShardFieldData.onRemoval, and IndicesService's listener, which
    /// gives the entry's bytes back to the fielddata breaker
    fn on_removal(&mut self, entry: &CacheEntry, evicted: bool) {
        crate::breaker::service().add_without_breaking(crate::breaker::FIELDDATA, -entry.ram_bytes_used);
        if evicted {
            self.evictions += 1;
        }
        self.total -= entry.ram_bytes_used;
        if let Some(v) = self.per_field.get_mut(&entry.field) {
            *v -= entry.ram_bytes_used;
        }
    }

    /// ShardFieldData.onCache(Accountable): the field's counter, created
    /// with ConcurrentHashMap.putIfAbsent (a new key goes to the tail of
    /// its bucket, which decides the order the stats list the fields in)
    fn on_cache(&mut self, field: &str, ram_bytes_used: i64) {
        self.total += ram_bytes_used;
        match self.per_field.get_mut(field) {
            Some(total) => *total += ram_bytes_used,
            None => self.per_field.put_if_absent(field, ram_bytes_used),
        }
    }

    /// Cache: entries past their expiry are evicted on access.
    fn expire(&mut self, now: Instant) {
        self.remove_where(true, |e| now.duration_since(e.last_access) >= EXPIRE_AFTER_ACCESS);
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

/// IndexFieldCache.clear when the shard's index closes: what the cache
/// still holds goes back to the fielddata breaker.
impl Drop for FieldDataCache {
    fn drop(&mut self) {
        let total = self.state.get_mut().map_or(0, |s| s.total);
        crate::breaker::service().add_without_breaking(crate::breaker::FIELDDATA, -total);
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
        state.expire(now);
        if let Some(e) = state.entries.iter_mut().find(|e| e.is_segment(&seg.seg_name) && e.field == field) {
            e.last_access = now;
            return Ok(e.data.clone().expect("a segment entry holds its field data"));
        }
        let data = Arc::new(load_direct_counted(seg, field, filter, true)?);
        state.on_cache(field, data.ram_bytes_used);
        state.entries.push(CacheEntry {
            key: EntryKey::Segment(seg.seg_name.clone()),
            field: field.to_string(),
            data: Some(data.clone()),
            ram_bytes_used: data.ram_bytes_used,
            last_access: now,
        });
        Ok(data)
    }

    /// AbstractIndexOrdinalsFieldData.loadGlobal: the global ordinals of
    /// `field` over the reader's leaves, given each leaf's sorted distinct
    /// terms of the field (`leaf_terms`: None for a leaf without the
    /// field). With at most one leaf the segment ordinals serve as they
    /// are; when no leaf has the field they are empty and not cached; else
    /// they are built once per reader (GlobalOrdinalsBuilder.build) and
    /// cached until the reader closes, which the statistics follow. Returns
    /// whether they were built (and cached) or found cached.
    pub fn load_global(
        &self,
        source: GlobalSource,
        field: &str,
        mut leaf_terms: impl FnMut(usize) -> Result<Option<Vec<Vec<u8>>>, BoxErr>,
    ) -> Result<bool, BoxErr> {
        if source.leaves <= 1 || !source.has_field {
            // the segment's own ordinals, or GlobalOrdinalsBuilder.buildEmpty
            return Ok(false);
        }
        let Some(key) = source.key.as_ref() else {
            return Err(format!("Reader for [{field}] does not support caching").into());
        };
        let now = Instant::now();
        {
            let mut state = self.state.lock().unwrap();
            state.expire(now);
            if let Some(e) = state.entries.iter_mut().find(|e| e.is_reader(key) && e.field == field) {
                e.last_access = now;
                return Ok(true);
            }
        }
        // built without the lock: building loads the leaves' field data,
        // which may itself be cached
        let started = Instant::now();
        let mut subs = Vec::with_capacity(source.leaves);
        for i in 0..source.leaves {
            subs.push(leaf_terms(i)?.unwrap_or_default());
        }
        let weights: Vec<i64> = subs.iter().map(|t| t.len() as i64).collect();
        let refs: Vec<&[Vec<u8>]> = subs.iter().map(Vec::as_slice).collect();
        let map = ordinal_map::build(&refs, &weights, packed_ram::DEFAULT);
        let took_millis = started.elapsed().as_millis() as i64;
        let mut state = self.state.lock().unwrap();
        if state.entries.iter().any(|e| e.is_reader(key) && e.field == field) {
            return Ok(true);
        }
        // GlobalOrdinalsBuilder.build: the ordinal map's size is reserved
        // on the fielddata breaker, which may refuse it
        crate::breaker::service().add_estimate_bytes_and_maybe_break(crate::breaker::FIELDDATA, map.ram_bytes_used, "Global Ordinals")?;
        // ShardFieldData.onCache(Accountable), then
        // onCache(GlobalOrdinalsAccounting)
        state.on_cache(field, map.ram_bytes_used);
        state.global_build_time += took_millis;
        let mut stats = state.per_field_global.get(field).cloned().unwrap_or_default();
        stats.total_building_time += took_millis;
        stats.value_count = stats.value_count.max(map.value_count);
        state.per_field_global.put(field, stats);
        state.entries.push(CacheEntry {
            key: EntryKey::Reader(Arc::downgrade(key)),
            field: field.to_string(),
            data: None,
            ram_bytes_used: map.ram_bytes_used,
            last_access: now,
        });
        Ok(true)
    }

    /// IndexFieldCache.onClose: the entries of segments no longer open,
    /// and the global ordinals of readers other than `open_reader` (the
    /// reader searches use: an older one closed when it was replaced).
    pub fn retain_open(&self, open: &HashSet<String>, open_reader: &Arc<dyn Any + Send + Sync>) {
        self.state.lock().unwrap().remove_where(false, |e| match &e.key {
            EntryKey::Segment(s) => !open.contains(s),
            EntryKey::Reader(_) => !e.is_reader(open_reader),
        });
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
        let requested = fields;
        let fields = (!requested.is_empty()).then(|| {
            let mut totals: JavaHashMap<i64> = JavaHashMap::new();
            for (name, value) in state.per_field.iter() {
                if simple_match_any(requested, name) {
                    totals.put(name, *value);
                }
            }
            FieldMemoryStats { stats: totals }
        });
        // the per-field global ordinals stats only when fields were named
        // and one of them matched
        let mut field_global = None;
        if !fields.is_none() {
            for (name, value) in state.per_field_global.iter() {
                if simple_match_any(requested, name) {
                    field_global.get_or_insert_with(JavaHashMap::new).put(name, value.clone());
                }
            }
        }
        FieldDataStats {
            memory_size: state.total,
            evictions: state.evictions,
            fields,
            global_ordinals_stats: FieldDataStatsGlobalOrdinalsStats {
                build_time_millis: state.global_build_time,
                field_global_ordinals_stats: field_global.map(SharedFieldOrdinalStats::new),
            },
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
